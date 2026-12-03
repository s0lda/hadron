use std::process::Command;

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

        let _ = Command::new("taskkill")
            .args(["/F", "/T", "/PID", &pid.to_string()])
            .creation_flags(0x08000000) // CREATE_NO_WINDOW
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status();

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
            let _ = crate::wsl::wsl_aware_command(field_dir, "kill")
                .args(["-TERM", &pid.to_string()])
                .status();
            for _ in 0..30 {
                if !crate::sys::inspect::is_process_alive_in_dir(pid, field_dir) {
                    return;
                }
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
            let _ = crate::wsl::wsl_aware_command(field_dir, "kill")
                .args(["-KILL", "--", &format!("-{pid}"), &pid.to_string()])
                .status();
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
}
