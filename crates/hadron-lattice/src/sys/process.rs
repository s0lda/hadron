use std::process::Command;
use std::time::Duration;

/// Output of a deadline-bounded subprocess execution.
///
/// Separate from `std::process::Output` so timeouts and signal kills are explicit
/// (`code: None`, `timed_out: true`) rather than misreported as normal exits.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BoundedOutput {
    /// `None` when the process was killed by a signal — including our own
    /// deadline kill — rather than exiting on its own.
    pub code: Option<i32>,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
    pub timed_out: bool,
}

impl BoundedOutput {
    pub fn success(&self) -> bool {
        self.code == Some(0) && !self.timed_out
    }

    pub fn stderr_lossy(&self) -> std::borrow::Cow<'_, str> {
        String::from_utf8_lossy(&self.stderr)
    }
}

/// Parse a `HADRON_TEST_LOW_PRIORITY` environment flag string (defaults to `true` when absent).
pub fn parse_low_priority_flag(val: Option<&str>) -> bool {
    match val.map(|s| s.trim()) {
        Some("0") | Some("false") | Some("FALSE") | Some("no") | Some("off") => false,
        _ => true,
    }
}

/// Whether bounded subprocesses should run at lowered OS scheduling priority.
pub fn low_priority_enabled() -> bool {
    parse_low_priority_flag(std::env::var("HADRON_TEST_LOW_PRIORITY").ok().as_deref())
}

/// Run `cmd` under a wall-clock `deadline`, killing its entire process group on expiry.
///
/// Single source of truth for bounded subprocess execution across `hadron-lattice`,
/// `hadron-forge`, `hadron-gatekeeper`, `hadron-gluon`, and `hadron-chamber`.
/// Always pins stdin to `Stdio::null()` and drains stdout/stderr on a worker thread
/// via `wait_with_output` to avoid pipe-fill deadlocks.
pub fn run_bounded(
    cmd: Command,
    deadline: Duration,
    label: &str,
) -> std::io::Result<BoundedOutput> {
    run_bounded_inner(cmd, None, deadline, label)
}

/// Run `cmd` with `stdin_bytes` piped to its standard input under a wall-clock `deadline`,
/// killing its entire process group on expiry.
///
/// Shares process-group setup, low-priority scheduling, stdout/stderr draining, and
/// deadline enforcement with [`run_bounded`], writing `stdin_bytes` on a dedicated
/// thread and dropping the pipe so the child observes EOF.
pub fn run_bounded_with_stdin(
    cmd: Command,
    stdin_bytes: &[u8],
    deadline: Duration,
    label: &str,
) -> std::io::Result<BoundedOutput> {
    run_bounded_inner(cmd, Some(stdin_bytes), deadline, label)
}

/// Maximum bytes captured per stdout/stderr pipe in [`run_bounded`] (`16 MiB`).
/// Excess bytes are drained and discarded so children never block on full OS pipes.
pub const MAX_BOUNDED_OUTPUT_BYTES: usize = 16 * 1024 * 1024;

fn read_pipe_capped_and_drain<R: std::io::Read>(mut reader: R, cap: usize) -> Vec<u8> {
    use std::io::Read;
    let mut buf = Vec::new();
    let _ = (&mut reader).take(cap as u64).read_to_end(&mut buf);
    // Drain excess bytes so the child never blocks on a full OS pipe.
    let mut sink = [0u8; 8192];
    loop {
        match reader.read(&mut sink) {
            Ok(0) | Err(_) => break,
            Ok(_) => {}
        }
    }
    buf
}

fn run_bounded_inner(
    cmd: Command,
    stdin_bytes: Option<&[u8]>,
    deadline: Duration,
    label: &str,
) -> std::io::Result<BoundedOutput> {
    run_bounded_inner_with_cap(cmd, stdin_bytes, deadline, MAX_BOUNDED_OUTPUT_BYTES, label)
}

fn run_bounded_inner_with_cap(
    mut cmd: Command,
    stdin_bytes: Option<&[u8]>,
    deadline: Duration,
    max_output_bytes: usize,
    label: &str,
) -> std::io::Result<BoundedOutput> {
    let low_priority = low_priority_enabled();
    cmd.set_process_group_with_priority(low_priority);

    cmd.stdin(if stdin_bytes.is_some() {
        std::process::Stdio::piped()
    } else {
        std::process::Stdio::null()
    })
    .stdout(std::process::Stdio::piped())
    .stderr(std::process::Stdio::piped());
    let mut child = cmd.spawn()?;
    let pid = child.id();

    if low_priority {
        lower_process_group_priority(pid);
    }

    if let Some(bytes) = stdin_bytes {
        if let Some(mut stdin) = child.stdin.take() {
            let payload = bytes.to_vec();
            std::thread::spawn(move || {
                use std::io::Write;
                let _ = stdin.write_all(&payload);
            });
        }
    }

    let stdout_handle = child.stdout.take().map(|pipe| {
        std::thread::spawn(move || read_pipe_capped_and_drain(pipe, max_output_bytes))
    });
    let stderr_handle = child.stderr.take().map(|pipe| {
        std::thread::spawn(move || read_pipe_capped_and_drain(pipe, max_output_bytes))
    });

    let start = std::time::Instant::now();
    let mut poll_sleep = Duration::from_millis(2);
    let exit_status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) => {
                let elapsed = start.elapsed();
                if elapsed >= deadline {
                    break None;
                }
                std::thread::sleep(poll_sleep.min(deadline - elapsed));
                poll_sleep = (poll_sleep * 2).min(Duration::from_millis(20));
            }
            Err(e) => {
                kill_process_group(pid);
                let _ = reap_child_bounded(&mut child, Duration::from_secs(2), label);
                return Err(e);
            }
        }
    };

    match exit_status {
        Some(status) => {
            let stdout = stdout_handle
                .and_then(|h| h.join().ok())
                .unwrap_or_default();
            let stderr = stderr_handle
                .and_then(|h| h.join().ok())
                .unwrap_or_default();
            Ok(BoundedOutput {
                code: status.code(),
                stdout,
                stderr,
                timed_out: false,
            })
        }
        None => {
            kill_process_group(pid);
            let _ = reap_child_bounded(&mut child, Duration::from_secs(2), label);
            // A timeout is a RESULT, not an error: the caller wants to know the run
            // was cut, not an exception to unwind through. Do not join reader threads
            // here because an escaped grandchild could still hold the pipe open.
            Ok(BoundedOutput {
                code: None,
                stdout: Vec::new(),
                stderr: format!(
                    "{label} timed out after {deadline:?} and its process group was killed"
                )
                .into_bytes(),
                timed_out: true,
            })
        }
    }
}

/// Wall-clock deadline for `taskkill /F /T /PID` inside [`kill_process_group`].
#[cfg(any(windows, test))]
const TASKKILL_DEADLINE: Duration = Duration::from_secs(3);

/// Kill and reap `child` by polling `try_wait()` up to `timeout`, never blocking
/// indefinitely on `Child::wait()`.
///
/// Returns `true` if the child exited and was reaped within `timeout`, or `false`
/// if `try_wait()` errored or the child remained un-reaped after `timeout`.
pub fn reap_child_bounded(child: &mut std::process::Child, timeout: Duration, label: &str) -> bool {
    let _ = label;
    match child.try_wait() {
        Ok(Some(_)) => return true,
        Ok(None) => {}
        Err(_) => return false,
    }
    let _ = child.kill();
    let start = std::time::Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(_)) => return true,
            Ok(None) => {
                let elapsed = start.elapsed();
                if elapsed >= timeout {
                    return false;
                }
                std::thread::sleep(Duration::from_millis(20).min(timeout - elapsed));
            }
            Err(_) => return false,
        }
    }
}

/// Poll a spawned child with `try_wait()` until it exits or `deadline` expires,
/// killing and reaping the child on timeout via [`reap_child_bounded`].
///
/// Used by [`kill_process_group`] and Chamber subprocess helpers so child waits cannot
/// hang indefinitely without recursing back through [`run_bounded`].
pub fn wait_child_until_deadline(child: &mut std::process::Child, deadline: Duration) -> bool {
    let start = std::time::Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return status.success(),
            Ok(None) => {
                if start.elapsed() >= deadline {
                    let _ = reap_child_bounded(child, Duration::from_secs(2), "wait-child-timeout");
                    return false;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(_) => {
                let _ = child.kill();
                let _ = reap_child_bounded(child, Duration::from_secs(2), "wait-child-err");
                return false;
            }
        }
    }
}

/// Signal/terminate a child process and all its subprocesses (process group).
pub fn kill_process_group(pid: u32) {
    #[cfg(unix)]
    {
        unsafe {
            libc::kill(-(pid as i32), libc::SIGKILL);
        }
    }

    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        use windows_sys::Win32::Foundation::CloseHandle;
        use windows_sys::Win32::System::Threading::{OpenProcess, TerminateProcess, PROCESS_TERMINATE};

        let mut cmd = Command::new("taskkill");
        cmd.args(["/F", "/T", "/PID", &pid.to_string()])
            .creation_flags(0x08000000) // CREATE_NO_WINDOW
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        if let Ok(mut child) = cmd.spawn() {
            let _ = wait_child_until_deadline(&mut child, TASKKILL_DEADLINE);
        }

        unsafe {
            let handle = OpenProcess(PROCESS_TERMINATE, 0, pid);
            if !handle.is_null() {
                TerminateProcess(handle, 1);
                CloseHandle(handle);
            }
        }
    }

    #[cfg(not(any(unix, windows)))]
    {
        let _ = pid;
    }
}

/// Wall-clock deadline for `wsl.exe --exec kill` probes and signals on Windows.
#[cfg(windows)]
pub(crate) const WSL_KILL_DEADLINE: Duration = Duration::from_secs(5);

/// Gracefully terminate a `hadron-gluon` process identified by `pid` in `field_dir`,
/// escalating to process-group force kill if it does not exit within 1.5s.
///
/// Supports both host-spawned `hadron-gluon` processes and WSL-native Linux `hadron-gluon`
/// processes when `field_dir` is a Windows WSL UNC path (`\\wsl.localhost\<distro>\...`).
pub fn terminate_gluon_in_dir(pid: u32, field_dir: &std::path::Path) {
    #[cfg(unix)]
    {
        unsafe {
            let _ = libc::kill(pid as i32, libc::SIGTERM);
        }
        for _ in 0..30 {
            if !crate::sys::inspect::is_process_alive_in_dir(pid, field_dir) {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
    }
    #[cfg(windows)]
    {
        if !crate::sys::inspect::is_process_alive(pid, "hadron-gluon")
            && crate::wsl::is_wsl_unc_path(field_dir)
        {
            let mut term_cmd = crate::wsl::wsl_aware_command(field_dir, "kill");
            term_cmd.args(["-TERM", &pid.to_string()]);
            let _ = run_bounded(term_cmd, WSL_KILL_DEADLINE, "wsl-kill-term");
            for _ in 0..30 {
                if !crate::sys::inspect::is_process_alive_in_dir(pid, field_dir) {
                    return;
                }
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
            let mut kill_cmd = crate::wsl::wsl_aware_command(field_dir, "kill");
            kill_cmd.args(["-KILL", "--", &format!("-{pid}"), &pid.to_string()]);
            let _ = run_bounded(kill_cmd, WSL_KILL_DEADLINE, "wsl-kill-force");
            for _ in 0..20 {
                if !crate::sys::inspect::is_process_alive_in_dir(pid, field_dir) {
                    return;
                }
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
            return;
        }
    }
    if crate::sys::inspect::is_process_alive_in_dir(pid, field_dir) {
        kill_process_group(pid);
        for _ in 0..20 {
            if !crate::sys::inspect::is_process_alive_in_dir(pid, field_dir) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
    }
}

/// Lower the OS scheduling priority of a spawned child process and its process group.
///
/// On Unix, sets `nice` to `+10` (`PRIO_PGRP` and `PRIO_PROCESS`) for `pid`.
/// On Windows, priority lowering is applied at spawn time via `BELOW_NORMAL_PRIORITY_CLASS`
/// in [`ConfigureProcessGroup::set_process_group_with_priority`].
pub fn lower_process_group_priority(pid: u32) {
    #[cfg(unix)]
    if pid > 0 {
        unsafe {
            let _ = libc::setpriority(libc::PRIO_PGRP, pid as libc::id_t, 10);
            let _ = libc::setpriority(libc::PRIO_PROCESS, pid as libc::id_t, 10);
        }
    }
    #[cfg(not(unix))]
    let _ = pid;
}

/// Push the team's test/build resource limits onto a spawn env: `HADRON_TEST_LOW_PRIORITY`
/// (`"1"`/`"0"`) always, and `CARGO_BUILD_JOBS` / `RUST_TEST_THREADS` /
/// `RAYON_NUM_THREADS` whenever [`crate::Team::effective_test_max_threads`] is capped.
/// The one home for this, shared by the merge gate, quark runners, and `/baseline`.
pub fn apply_team_resource_limits(team: &crate::Team, env: &mut Vec<(String, String)>) {
    let low_prio = if team.effective_test_low_priority() { "1" } else { "0" };
    env.push(("HADRON_TEST_LOW_PRIORITY".to_string(), low_prio.to_string()));
    if let Some(threads) = team.effective_test_max_threads() {
        let val = threads.to_string();
        for key in ["CARGO_BUILD_JOBS", "RUST_TEST_THREADS", "RAYON_NUM_THREADS"] {
            env.push((key.to_string(), val.clone()));
        }
    }
}

/// Extension trait to configure process group creation cross-platform.
pub trait ConfigureProcessGroup {
    fn set_process_group(&mut self) -> &mut Self;
    fn set_process_group_with_priority(&mut self, low_priority: bool) -> &mut Self;
}

impl ConfigureProcessGroup for Command {
    fn set_process_group(&mut self) -> &mut Self {
        self.set_process_group_with_priority(false)
    }

    fn set_process_group_with_priority(&mut self, low_priority: bool) -> &mut Self {
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            let _ = low_priority;
            self.process_group(0);
        }
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            // CREATE_NEW_PROCESS_GROUP (0x00000200) | CREATE_NO_WINDOW (0x08000000)
            // Optionally OR BELOW_NORMAL_PRIORITY_CLASS (0x00004000).
            let mut flags = 0x00000200 | 0x08000000;
            if low_priority {
                flags |= 0x00004000;
            }
            self.creation_flags(flags);
        }
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn get<'a>(env: &'a [(String, String)], key: &str) -> Option<&'a str> {
        env.iter().find(|(k, _)| k == key).map(|(_, v)| v.as_str())
    }

    #[test]
    fn apply_team_resource_limits_auto_explicit_and_uncapped() {
        let mut team = crate::Team::default();
        let mut env = Vec::new();
        apply_team_resource_limits(&team, &mut env);
        assert_eq!(get(&env, "HADRON_TEST_LOW_PRIORITY"), Some("1"));
        let auto = crate::default_auto_test_max_threads().to_string();
        for key in ["CARGO_BUILD_JOBS", "RUST_TEST_THREADS", "RAYON_NUM_THREADS"] {
            assert_eq!(get(&env, key), Some(auto.as_str()), "Auto caps {key}");
        }

        team.test_low_priority = Some(false);
        team.test_max_threads = Some(3);
        let mut env = Vec::new();
        apply_team_resource_limits(&team, &mut env);
        assert_eq!(get(&env, "HADRON_TEST_LOW_PRIORITY"), Some("0"));
        assert_eq!(get(&env, "CARGO_BUILD_JOBS"), Some("3"));
        assert_eq!(get(&env, "RAYON_NUM_THREADS"), Some("3"));

        team.test_max_threads = Some(0);
        let mut env = Vec::new();
        apply_team_resource_limits(&team, &mut env);
        assert_eq!(env.len(), 1, "Some(0) is explicitly uncapped: {env:?}");
    }

    #[test]
    fn run_bounded_captures_output_and_enforces_timeout() {
        #[cfg(unix)]
        {
            let mut ok_cmd = Command::new("sh");
            ok_cmd.args(["-c", "printf hello"]);
            let ok = run_bounded(ok_cmd, Duration::from_secs(5), "test-ok").unwrap();
            assert!(ok.success());
            assert!(!ok.timed_out);
            assert_eq!(String::from_utf8_lossy(&ok.stdout), "hello");

            let mut slow_cmd = Command::new("sleep");
            slow_cmd.arg("10");
            let slow = run_bounded(slow_cmd, Duration::from_millis(500), "test-slow").unwrap();
            assert!(slow.timed_out);
            assert!(!slow.success());
            assert_eq!(slow.code, None);
            assert!(slow.stderr_lossy().contains("test-slow timed out"));
        }
    }

    #[test]
    fn run_bounded_with_stdin_pipes_input_and_enforces_timeout() {
        #[cfg(unix)]
        {
            let cat_cmd = Command::new("cat");
            let out = run_bounded_with_stdin(
                cat_cmd,
                b"hello-bounded-stdin",
                Duration::from_secs(5),
                "test-stdin-cat",
            )
            .unwrap();
            assert!(out.success());
            assert!(!out.timed_out);
            assert_eq!(String::from_utf8_lossy(&out.stdout), "hello-bounded-stdin");

            // Empty stdin closes cleanly so `cat` gets EOF immediately.
            let empty_cmd = Command::new("cat");
            let empty =
                run_bounded_with_stdin(empty_cmd, b"", Duration::from_secs(5), "test-stdin-empty")
                    .unwrap();
            assert!(empty.success());
            assert!(empty.stdout.is_empty());

            // Child exiting without reading stdin must not hang or fail.
            let true_cmd = Command::new("true");
            let early = run_bounded_with_stdin(
                true_cmd,
                b"ignored-input",
                Duration::from_secs(5),
                "test-stdin-true",
            )
            .unwrap();
            assert!(early.success());

            let mut slow_cmd = Command::new("sleep");
            slow_cmd.arg("10");
            let slow = run_bounded_with_stdin(
                slow_cmd,
                b"{}",
                Duration::from_millis(500),
                "test-stdin-slow",
            )
            .unwrap();
            assert!(slow.timed_out);
            assert!(!slow.success());
            assert_eq!(slow.code, None);
            assert!(slow.stderr_lossy().contains("test-stdin-slow timed out"));
        }
    }

    #[test]
    fn wait_child_until_deadline_covers_exit_failure_and_timeout_reap() {
        assert_eq!(TASKKILL_DEADLINE, Duration::from_secs(3));
        #[cfg(unix)]
        {
            let mut ok_child = Command::new("true").spawn().unwrap();
            assert!(wait_child_until_deadline(&mut ok_child, Duration::from_secs(2)));

            let mut fail_child = Command::new("false").spawn().unwrap();
            assert!(!wait_child_until_deadline(&mut fail_child, Duration::from_secs(2)));

            let mut slow_child = Command::new("sleep").arg("10").spawn().unwrap();
            assert!(!wait_child_until_deadline(&mut slow_child, Duration::from_millis(250)));
            assert!(
                slow_child.try_wait().unwrap().is_some(),
                "timed out child must be killed and reaped"
            );
        }
    }

    #[test]
    fn reap_child_bounded_handles_exited_and_running_children() {
        #[cfg(unix)]
        {
            let mut done_child = Command::new("true").spawn().unwrap();
            let start = std::time::Instant::now();
            while done_child.try_wait().unwrap().is_none() {
                assert!(start.elapsed() < Duration::from_secs(2));
                std::thread::sleep(Duration::from_millis(5));
            }
            assert!(reap_child_bounded(&mut done_child, Duration::from_millis(10), "done-child"));

            let mut slow_child = Command::new("sleep").arg("10").spawn().unwrap();
            assert!(reap_child_bounded(&mut slow_child, Duration::from_secs(2), "slow-child"));
            assert!(
                slow_child.try_wait().unwrap().is_some(),
                "reap_child_bounded must kill and reap running child"
            );
        }
    }

    #[test]
    fn run_bounded_inner_with_cap_limits_output_and_drains_without_deadlock() {
        assert_eq!(MAX_BOUNDED_OUTPUT_BYTES, 16 * 1024 * 1024);
        #[cfg(unix)]
        {
            // Write far more than a typical pipe buffer (256 KiB) to both stdout and stderr
            // with a 64-byte capture cap; draining prevents pipe-fill deadlock.
            let mut cmd = Command::new("sh");
            cmd.args([
                "-c",
                "head -c 262144 /dev/zero | tr '\\0' 'A'; head -c 262144 /dev/zero | tr '\\0' 'B' >&2",
            ]);
            let out = run_bounded_inner_with_cap(
                cmd,
                None,
                Duration::from_secs(5),
                64,
                "test-pipe-cap",
            )
            .unwrap();
            assert!(out.success(), "child must exit cleanly without pipe deadlock");
            assert!(!out.timed_out);
            assert_eq!(out.stdout.len(), 64);
            assert_eq!(out.stderr.len(), 64);
            assert!(out.stdout.iter().all(|&b| b == b'A'));
            assert!(out.stderr.iter().all(|&b| b == b'B'));
        }
    }
}
