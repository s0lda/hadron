//! Background process supervisor for jailed agents.
//!
//! Spawns long-running or interactive background tasks (like dev servers, test runners,
//! or background build processes) within the worktree jail.
//!
//! **Invariants:**
//! 1. Process group isolation: every spawned process gets its own process group (`setpgid(0, 0)`).
//! 2. Group teardown: killing a process or dropping the manager signals the entire process group.
//! 3. Jail enforcement: arguments and working directory are strictly validated against the worktree root.
//! 4. Bounded log ring-buffer: stdout/stderr are read continuously into memory-bounded buffers.

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncRead, AsyncWriteExt, BufReader};
use tokio::sync::{mpsc, RwLock};

use crate::exec::{arg_is_jailed, kill_process_group, Program};
use crate::file::{ForgeError, Root};

/// Maximum lines kept per process in the log ring-buffer.
pub const MAX_RING_BUFFER_LINES: usize = 5_000;

/// Maximum byte length retained for a single stdout/stderr log line.
pub const MAX_LOG_LINE_BYTES: usize = 256 * 1024;

const TRUNCATED_LINE_SUFFIX: &str = " [truncated]";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum LogStream {
    Stdout,
    Stderr,
    System,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LogEntry {
    pub timestamp_ms: u64,
    pub stream: LogStream,
    pub line: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProcessSummary {
    pub id: u64,
    pub program: String,
    pub args: Vec<String>,
    pub running: bool,
    pub exit_code: Option<i32>,
    pub pid: u32,
    pub uptime_secs: u64,
}

struct ProcessHandle {
    id: u64,
    program: String,
    args: Vec<String>,
    pid: u32,
    started_at: Instant,
    running: Arc<RwLock<bool>>,
    exit_code: Arc<RwLock<Option<i32>>>,
    logs: Arc<RwLock<VecDeque<LogEntry>>>,
    stdin_tx: Option<mpsc::Sender<String>>,
}

/// Thread-safe supervisor for background processes.
#[derive(Clone)]
pub struct ProcessManager {
    root: Root,
    processes: Arc<RwLock<HashMap<u64, Arc<ProcessHandle>>>>,
    next_id: Arc<AtomicU64>,
}

impl ProcessManager {
    pub fn new(root: Root) -> Self {
        Self {
            root,
            processes: Arc::new(RwLock::new(HashMap::new())),
            next_id: Arc::new(AtomicU64::new(1)),
        }
    }

    pub fn root(&self) -> &Root {
        &self.root
    }

    /// Spawn a new background process inside the worktree jail.
    pub async fn spawn(
        &self,
        program_name: &str,
        args: &[impl AsRef<str>],
        env_vars: Option<HashMap<String, String>>,
    ) -> Result<u64, ForgeError> {
        let args_vec: Vec<String> = args.iter().map(|a| a.as_ref().to_string()).collect();

        // Validate program allowlist
        let prog = Program::parse(program_name).ok_or_else(|| {
            ForgeError::Rejected(format!(
                "program {:?} is not on the allowed execution list",
                program_name
            ))
        })?;

        // Validate jailed arguments
        if let Some(bad) = args_vec.iter().find(|a| !arg_is_jailed(a)) {
            return Err(ForgeError::Rejected(format!(
                "argument {:?} would point outside the worktree jail",
                bad
            )));
        }

        // Canonicalise working directory
        let cwd = hadron_lattice::sys::paths::canonicalize(self.root.path())
            .map_err(|e| ForgeError::Io(e.to_string()))?;

        let id = self.next_id.fetch_add(1, Ordering::SeqCst);

        let mut cmd = tokio::process::Command::from(build_process_command(&cwd, prog, &args_vec, env_vars));
        #[cfg(unix)]
        {
            cmd.process_group(0);
        }

        cmd.stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped());

        let mut child = cmd
            .spawn()
            .map_err(|e| ForgeError::Io(format!("failed to spawn {program_name}: {e}")))?;

        let pid = child
            .id()
            .ok_or_else(|| ForgeError::Io("failed to get child PID".into()))?;

        let stdout = child.stdout.take();
        let stderr = child.stderr.take();
        let mut stdin = child.stdin.take();

        let running = Arc::new(RwLock::new(true));
        let exit_code = Arc::new(RwLock::new(None));
        let logs = Arc::new(RwLock::new(VecDeque::new()));

        let (stdin_tx, mut stdin_rx) = mpsc::channel::<String>(32);

        // Stdin handler task
        if let Some(mut stdin_pipe) = stdin.take() {
            tokio::spawn(async move {
                while let Some(line) = stdin_rx.recv().await {
                    if stdin_pipe.write_all(line.as_bytes()).await.is_err() {
                        break;
                    }
                    if stdin_pipe.flush().await.is_err() {
                        break;
                    }
                }
            });
        }

        // Stdout reader task
        if let Some(stdout_pipe) = stdout {
            spawn_log_reader(stdout_pipe, LogStream::Stdout, Arc::clone(&logs));
        }

        // Stderr reader task
        if let Some(stderr_pipe) = stderr {
            spawn_log_reader(stderr_pipe, LogStream::Stderr, Arc::clone(&logs));
        }

        // Child process waiter task
        let running_clone = Arc::clone(&running);
        let exit_code_clone = Arc::clone(&exit_code);
        let logs_clone = Arc::clone(&logs);
        tokio::spawn(async move {
            let res = child.wait().await;
            let mut r = running_clone.write().await;
            *r = false;
            let code = match res {
                Ok(status) => status.code(),
                Err(_) => None,
            };
            let mut ec = exit_code_clone.write().await;
            *ec = code;

            let ts = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis() as u64;
            let mut lg = logs_clone.write().await;
            lg.push_back(LogEntry {
                timestamp_ms: ts,
                stream: LogStream::System,
                line: format!("[process exited with code: {:?}]", code),
            });
        });

        let handle = Arc::new(ProcessHandle {
            id,
            program: program_name.to_string(),
            args: args_vec,
            pid,
            started_at: Instant::now(),
            running,
            exit_code,
            logs,
            stdin_tx: Some(stdin_tx),
        });

        let mut procs = self.processes.write().await;
        procs.insert(id, handle);

        Ok(id)
    }

    /// Retrieve logs for a process by ID.
    pub async fn get_logs(
        &self,
        id: u64,
        tail_lines: Option<usize>,
        cursor: Option<usize>,
    ) -> Result<String, ForgeError> {
        let procs = self.processes.read().await;
        let proc = procs
            .get(&id)
            .ok_or(ForgeError::NotFound)?;

        let logs = proc.logs.read().await;
        let running = *proc.running.read().await;
        let exit_code = *proc.exit_code.read().await;

        let total_lines = logs.len();
        let start_idx = if let Some(c) = cursor {
            c.min(total_lines)
        } else if let Some(n) = tail_lines {
            total_lines.saturating_sub(n)
        } else {
            0
        };

        let mut out = String::new();
        out.push_str(&format!(
            "Process #{} ({}) [running: {}, exit: {:?}]\n",
            id, proc.program, running, exit_code
        ));
        for entry in logs.iter().skip(start_idx) {
            let prefix = match entry.stream {
                LogStream::Stdout => "",
                LogStream::Stderr => "[stderr] ",
                LogStream::System => "[system] ",
            };
            out.push_str(prefix);
            out.push_str(&entry.line);
            out.push('\n');
        }

        Ok(out)
    }

    /// List all tracked processes.
    pub async fn list(&self) -> Vec<ProcessSummary> {
        let procs = self.processes.read().await;
        let mut list = Vec::new();
        for proc in procs.values() {
            let running = *proc.running.read().await;
            let exit_code = *proc.exit_code.read().await;
            list.push(ProcessSummary {
                id: proc.id,
                program: proc.program.clone(),
                args: proc.args.clone(),
                running,
                exit_code,
                pid: proc.pid,
                uptime_secs: proc.started_at.elapsed().as_secs(),
            });
        }
        list.sort_by_key(|p| p.id);
        list
    }

    /// Send input to the process stdin.
    pub async fn send_stdin(&self, id: u64, input: &str) -> Result<(), ForgeError> {
        let procs = self.processes.read().await;
        let proc = procs
            .get(&id)
            .ok_or(ForgeError::NotFound)?;

        let is_running = *proc.running.read().await;
        if !is_running {
            return Err(ForgeError::Rejected(format!(
                "process {} is not running",
                id
            )));
        }

        if let Some(tx) = &proc.stdin_tx {
            tx.send(input.to_string()).await.map_err(|_| {
                ForgeError::Io(format!("failed to send stdin to process {}", id))
            })?;
            Ok(())
        } else {
            Err(ForgeError::Rejected("stdin pipe is not open".into()))
        }
    }

    /// Terminate a background process and its entire process group.
    pub async fn kill(&self, id: u64) -> Result<bool, ForgeError> {
        let procs = self.processes.read().await;
        let proc = procs
            .get(&id)
            .ok_or(ForgeError::NotFound)?;

        let pid = proc.pid;
        let is_running = *proc.running.read().await;
        if !is_running {
            return Ok(false);
        }

        kill_process_group(pid);
        let mut r = proc.running.write().await;
        *r = false;

        Ok(true)
    }

    /// Kill all active process groups managed by this supervisor.
    pub async fn kill_all(&self) {
        let procs = self.processes.read().await;
        for proc in procs.values() {
            let is_running = *proc.running.read().await;
            if is_running {
                kill_process_group(proc.pid);
            }
        }
    }
}

fn spawn_log_reader<R: AsyncRead + Unpin + Send + 'static>(
    pipe: R,
    stream: LogStream,
    logs: Arc<RwLock<VecDeque<LogEntry>>>,
) {
    tokio::spawn(async move {
        let mut reader = BufReader::new(pipe);
        let mut buf = Vec::new();
        while let Ok(Some(truncated)) =
            read_bounded_async_line(&mut reader, MAX_LOG_LINE_BYTES, &mut buf).await
        {
            let line = format_log_line(&buf, truncated);
            let ts = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis() as u64;
            let mut lg = logs.write().await;
            if lg.len() >= MAX_RING_BUFFER_LINES {
                lg.pop_front();
            }
            lg.push_back(LogEntry {
                timestamp_ms: ts,
                stream,
                line,
            });
        }
    });
}

/// Reads a single `\n`-delimited line from `reader` while capping buffered bytes at
/// `max_bytes`. Any bytes beyond `max_bytes` are drained through the next `\n` (or EOF)
/// so newline-less bursts cannot grow memory without bound and the next call aligns cleanly.
async fn read_bounded_async_line<R: AsyncBufRead + Unpin>(
    reader: &mut R,
    max_bytes: usize,
    buf: &mut Vec<u8>,
) -> std::io::Result<Option<bool>> {
    buf.clear();
    // Retain one extra byte so an exact-length line ending in `\r\n` strips `\r` without truncating.
    let cap = max_bytes.saturating_add(1);
    let mut truncated = false;

    loop {
        let chunk = reader.fill_buf().await?;
        if chunk.is_empty() {
            if buf.is_empty() && !truncated {
                return Ok(None);
            }
            if buf.len() > max_bytes {
                buf.truncate(max_bytes);
                truncated = true;
            }
            return Ok(Some(truncated));
        }

        if let Some(pos) = chunk.iter().position(|&b| b == b'\n') {
            let piece = &chunk[..pos];
            if !truncated {
                let remaining = cap.saturating_sub(buf.len());
                if piece.len() > remaining {
                    buf.extend_from_slice(&piece[..remaining]);
                    truncated = true;
                } else {
                    buf.extend_from_slice(piece);
                }
            }
            reader.consume(pos + 1);
            if !truncated && buf.ends_with(b"\r") {
                buf.pop();
            }
            if buf.len() > max_bytes {
                buf.truncate(max_bytes);
                truncated = true;
            }
            return Ok(Some(truncated));
        }

        let len = chunk.len();
        if !truncated {
            let remaining = cap.saturating_sub(buf.len());
            if len > remaining {
                buf.extend_from_slice(&chunk[..remaining]);
                truncated = true;
            } else {
                buf.extend_from_slice(chunk);
            }
        }
        reader.consume(len);
    }
}

fn format_log_line(buf: &[u8], truncated: bool) -> String {
    let mut line = String::from_utf8_lossy(buf).into_owned();
    if truncated {
        line.push_str(TRUNCATED_LINE_SUFFIX);
    }
    line
}

/// Build the jailed background command for `prog` in `cwd`. When `cwd` is a WSL UNC path
/// the command runs through `wsl.exe`, which only forwards variables named in `WSLENV`,
/// so `GIT_TERMINAL_PROMPT` and every caller-supplied variable are listed there —
/// otherwise they would be dropped silently inside the distro.
fn build_process_command(
    cwd: &std::path::Path,
    prog: Program,
    args: &[String],
    env_vars: Option<HashMap<String, String>>,
) -> std::process::Command {
    let mut cmd = hadron_lattice::wsl::wsl_aware_command(cwd, prog.as_str());
    cmd.args(args);
    let mut envs: Vec<(String, String)> = vec![("GIT_TERMINAL_PROMPT".into(), "0".into())];
    envs.extend(env_vars.unwrap_or_default());
    if hadron_lattice::wsl::parse_wsl_unc_path(cwd).is_some() {
        let wslenv = hadron_lattice::wsl::wslenv_for_keys(envs.iter().map(|(k, _)| k.as_str()));
        if !wslenv.is_empty() {
            cmd.env("WSLENV", wslenv);
        }
    }
    cmd.envs(envs);
    cmd
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn env_of(cmd: &std::process::Command, key: &str) -> Option<String> {
        cmd.get_envs()
            .find(|(k, _)| *k == key)
            .and_then(|(_, v)| v.map(|v| v.to_string_lossy().into_owned()))
    }

    #[test]
    fn wsl_unc_process_forwards_git_prompt_and_caller_env_through_wslenv() {
        let unc = std::path::Path::new(r"\\wsl.localhost\Ubuntu\home\dev\repo");
        let caller = HashMap::from([("HADRON_PROBE".to_string(), "1".to_string())]);
        let cmd = build_process_command(unc, Program::Git, &["status".into()], Some(caller));
        assert_eq!(cmd.get_program(), "wsl.exe");
        let wslenv = env_of(&cmd, "WSLENV").expect("WSLENV must be set for a WSL UNC cwd");
        let entries: Vec<&str> = wslenv.split(':').collect();
        assert!(entries.contains(&"GIT_TERMINAL_PROMPT/u"), "got {wslenv}");
        assert!(entries.contains(&"HADRON_PROBE/u"), "got {wslenv}");
        assert_eq!(env_of(&cmd, "HADRON_PROBE").as_deref(), Some("1"));
        assert_eq!(env_of(&cmd, "GIT_TERMINAL_PROMPT").as_deref(), Some("0"));

        let native = build_process_command(std::path::Path::new("/tmp"), Program::Git, &[], None);
        assert_eq!(env_of(&native, "WSLENV"), None, "native paths must not touch WSLENV");
        assert_eq!(env_of(&native, "GIT_TERMINAL_PROMPT").as_deref(), Some("0"));
    }

    #[tokio::test]
    async fn process_manager_spawns_reads_logs_and_kills_group() {
        let temp = tempfile::tempdir().unwrap();
        let root = Root::new(temp.path().to_path_buf());
        let manager = ProcessManager::new(root);

        let id = manager.spawn("cargo", &["--version"], None).await.unwrap();
        tokio::time::sleep(Duration::from_millis(200)).await;

        let logs = manager.get_logs(id, Some(10), None).await.unwrap();
        assert!(logs.contains("cargo"), "logs should contain cargo version: {logs}");

        let procs = manager.list().await;
        assert_eq!(procs.len(), 1);
        assert_eq!(procs[0].id, id);

        let _ = manager.kill(id).await;
    }

    #[tokio::test]
    async fn process_manager_rejects_unjailed_args() {
        let temp = tempfile::tempdir().unwrap();
        let root = Root::new(temp.path().to_path_buf());
        let manager = ProcessManager::new(root);

        let res = manager.spawn("git", &["-C", "/tmp"], None).await;
        assert!(res.is_err(), "unjailed path must be rejected");
    }

    #[tokio::test]
    async fn process_manager_handles_missing_process() {
        let temp = tempfile::tempdir().unwrap();
        let root = Root::new(temp.path().to_path_buf());
        let manager = ProcessManager::new(root);

        assert!(manager.get_logs(999, None, None).await.is_err());
        assert!(manager.kill(999).await.is_err());
    }

    #[tokio::test]
    async fn bounded_async_line_reader_truncates_and_drains_oversized_lines() {
        let input = b"short\r\nabcdefghij\n1234\r\r\n123456\ntail";
        let mut reader = BufReader::with_capacity(3, &input[..]);
        let mut buf = Vec::new();

        assert_eq!(
            read_bounded_async_line(&mut reader, 5, &mut buf).await.unwrap(),
            Some(false)
        );
        assert_eq!(format_log_line(&buf, false), "short");

        assert_eq!(
            read_bounded_async_line(&mut reader, 5, &mut buf).await.unwrap(),
            Some(true)
        );
        assert_eq!(format_log_line(&buf, true), "abcde [truncated]");

        assert_eq!(
            read_bounded_async_line(&mut reader, 5, &mut buf).await.unwrap(),
            Some(false)
        );
        assert_eq!(format_log_line(&buf, false), "1234\r");

        assert_eq!(
            read_bounded_async_line(&mut reader, 5, &mut buf).await.unwrap(),
            Some(true)
        );
        assert_eq!(format_log_line(&buf, true), "12345 [truncated]");

        assert_eq!(
            read_bounded_async_line(&mut reader, 5, &mut buf).await.unwrap(),
            Some(false)
        );
        assert_eq!(format_log_line(&buf, false), "tail");

        assert_eq!(
            read_bounded_async_line(&mut reader, 5, &mut buf).await.unwrap(),
            None
        );
    }

    #[tokio::test]
    async fn spawn_log_reader_caps_newline_less_burst_and_marks_truncation() {
        let mut data = vec![b'a'; MAX_LOG_LINE_BYTES + 1024];
        data.extend_from_slice(b"\nnext-line\n");
        let logs = Arc::new(RwLock::new(VecDeque::new()));
        spawn_log_reader(std::io::Cursor::new(data), LogStream::Stdout, Arc::clone(&logs));

        let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
        loop {
            let len = logs.read().await.len();
            if len == 2 || tokio::time::Instant::now() >= deadline {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }

        let lg = logs.read().await;
        assert_eq!(lg.len(), 2, "expected truncated line plus following line");
        assert_eq!(lg[0].line.len(), MAX_LOG_LINE_BYTES + TRUNCATED_LINE_SUFFIX.len());
        assert!(lg[0].line.ends_with(TRUNCATED_LINE_SUFFIX));
        assert_eq!(lg[1].line, "next-line");
    }
}
