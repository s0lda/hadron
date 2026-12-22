//! The **exec** family: run a build, a test suite or a git query in the worktree.
//!
//! The one tool here that spawns a process. It takes a program **name** and an
//! argument **list** — never a command line — so there is no shell to interpret a
//! `;`, a pipe or a redirect, and both the name and every argument are checked
//! before anything runs.

use std::collections::BTreeSet;
use std::path::{Component, Path, PathBuf};
use std::time::{Duration, SystemTime};

use super::{ForgeMcpServer, ToolResponse};
use hadron_forge::exec::{exec, Program, EXEC_DEADLINE};
use hadron_forge::file::Root;
use rmcp::handler::server::wrapper::{Json, Parameters};
use rmcp::schemars::JsonSchema;
use rmcp::{tool, tool_router};
use serde::Deserialize;

const GIT_PROBE_DEADLINE: Duration = Duration::from_secs(10);

fn is_hadron_worktree_path(path: &Path) -> bool {
    let comps: Vec<_> = path.components().collect();
    comps.windows(2).any(|w| {
        matches!(
            (w[0], w[1]),
            (Component::Normal(a), Component::Normal(b))
                if a == std::ffi::OsStr::new(".hadron") && b == std::ffi::OsStr::new("trees")
        )
    })
}

fn shares_target_dir_outside_worktree(wt_path: &Path) -> bool {
    match std::env::var_os("CARGO_TARGET_DIR") {
        Some(dir) if !dir.is_empty() => !Path::new(&dir).starts_with(wt_path),
        _ => true,
    }
}

fn run_git_lines(root: &Root, args: &[&str]) -> Vec<String> {
    let owned: Vec<String> = args.iter().map(|s| (*s).to_string()).collect();
    let Ok(out) = exec(root, Program::Git, &owned, GIT_PROBE_DEADLINE) else {
        return Vec::new();
    };
    if out.code != Some(0) {
        return Vec::new();
    }
    out.stdout
        .lines()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect()
}

fn detect_base_branch(root: &Root) -> Option<String> {
    if let Some(sym) = run_git_lines(root, &["symbolic-ref", "--quiet", "--short", "refs/remotes/origin/HEAD"])
        .into_iter()
        .next()
    {
        if let Some(branch) = sym.strip_prefix("origin/") {
            if !branch.is_empty() && hadron_gatekeeper::is_safe_git_ref(branch) {
                return Some(branch.to_string());
            }
        }
    }
    for candidate in ["main", "master"] {
        if let Ok(out) = exec(
            root,
            Program::Git,
            &["rev-parse".into(), "--verify".into(), "--quiet".into(), candidate.into()],
            GIT_PROBE_DEADLINE,
        ) {
            if out.code == Some(0) {
                return Some(candidate.to_string());
            }
        }
    }
    None
}

/// Refresh mtimes on `src/lib.rs` and `src/main.rs` for any workspace crate containing
/// git-modified files when running `cargo` inside a `.hadron/trees/<id>` worktree
/// sharing `CARGO_TARGET_DIR`. Leaves file contents and `git status` untouched.
pub(crate) fn refresh_modified_crate_entrypoints(root: &Root) -> usize {
    let wt_path = root.path();
    if !is_hadron_worktree_path(wt_path) || !shares_target_dir_outside_worktree(wt_path) {
        return 0;
    }

    let mut changed_files = Vec::new();
    if let Some(base) = detect_base_branch(root) {
        if hadron_gatekeeper::is_safe_git_ref(&base) {
            let range = format!("{base}...HEAD");
            changed_files.extend(run_git_lines(root, &["diff", "--name-only", &range, "--"]));
        }
    }
    changed_files.extend(run_git_lines(root, &["diff", "--name-only", "HEAD", "--"]));
    changed_files.extend(run_git_lines(
        root,
        &["ls-files", "--others", "--exclude-standard"],
    ));
    if changed_files.is_empty() {
        return 0;
    }

    let mut crate_roots: BTreeSet<PathBuf> = BTreeSet::new();
    for rel in &changed_files {
        let abs = wt_path.join(rel);
        let mut cursor = if abs.is_dir() {
            Some(abs.as_path())
        } else {
            abs.parent()
        };
        while let Some(dir) = cursor {
            if dir.join("Cargo.toml").is_file() {
                crate_roots.insert(dir.to_path_buf());
                break;
            }
            if dir == wt_path {
                break;
            }
            cursor = dir.parent();
        }
    }

    let now = SystemTime::now();
    let mut touched = 0usize;
    for crate_root in crate_roots {
        for rel_entry in ["src/lib.rs", "src/main.rs"] {
            let entry = crate_root.join(rel_entry);
            if entry.is_file() {
                if let Ok(file) = std::fs::OpenOptions::new().write(true).open(&entry) {
                    if file.set_modified(now).is_ok() {
                        touched += 1;
                    }
                }
            }
        }
    }
    touched
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct ExecArgs {
    /// The program to run. Must be on `hadron_forge::exec::Program`'s allowlist (`cargo`, `git`, `node`, `npm`, `npx`, `pnpm`, `yarn`, `bun`, `deno`, `python`, `python3`, `pytest`, `ruff`, `go`).
    pub program: String,
    /// Arguments, already split — this is not a shell command line.
    #[serde(default)]
    pub args: Vec<String>,
}

#[derive(Debug, Default, Deserialize, JsonSchema)]
pub struct EvidenceListArgs {
    /// Optional maximum number of most-recent `[ev-N]` entries to return.
    #[serde(default)]
    pub limit: Option<usize>,
}

/// Trim `text` to at most `max_bytes` from the tail on a valid UTF-8 char boundary.
fn evidence_tail_summary(stdout: &str, stderr: &str, code: Option<i32>, timed_out: bool) -> String {
    let combined = match (stdout.trim().is_empty(), stderr.trim().is_empty()) {
        (false, false) => format!("{}\n{}", stdout.trim(), stderr.trim()),
        (false, true) => stdout.trim().to_string(),
        (true, false) => stderr.trim().to_string(),
        (true, true) => {
            if timed_out {
                return "[timed out]".to_string();
            }
            return format!("exit: {code:?}");
        }
    };
    const MAX_TAIL_BYTES: usize = 512;
    if combined.len() <= MAX_TAIL_BYTES {
        return combined;
    }
    let mut start = combined.len() - MAX_TAIL_BYTES;
    while !combined.is_char_boundary(start) {
        start += 1;
    }
    format!("...{}", &combined[start..])
}

#[tool_router(router = exec_router, vis = "pub(super)")]
impl ForgeMcpServer {
    #[tool(
        name = "hadron_forge_exec",
        description = "Run an allowlisted toolchain program (`cargo`, `git`, `node`, `npm`, `npx`, `pnpm`, `yarn`, `bun`, `deno`, `python`, `python3`, `pytest`, `ruff`, `go`) inside the worktree. Arguments are a list, not a \
                       shell command line: no pipes, redirects or globbing, and no argument \
                       may name a path outside the worktree. Bounded by a deadline; the \
                       output is the tail, capped, and a cut is always announced."
    )]
    pub async fn exec(&self, Parameters(args): Parameters<ExecArgs>) -> Json<ToolResponse> {
        let Some(program) = Program::parse(&args.program) else {
            return Json(ToolResponse::error(format!(
                "{:?} is not a program a quark may run — allowed: {}",
                args.program,
                Program::allowed_names_display()
            )));
        };
        if program == Program::Cargo {
            let _ = refresh_modified_crate_entrypoints(&self.root);
        }
        match exec(&self.root, program, &args.args, EXEC_DEADLINE) {
            Ok(out) => {
                let tail_summary =
                    evidence_tail_summary(&out.stdout, &out.stderr, out.code, out.timed_out);
                let evidence_id = self.record_exec_evidence(
                    program.as_str(),
                    &args.args,
                    out.code,
                    out.timed_out,
                    tail_summary,
                );
                let mut body = format!("[evidence: {evidence_id}]\n");
                if out.timed_out {
                    body.push_str("[timed out — the process group was killed]\n");
                }
                body.push_str(&format!("exit: {:?}\n", out.code));
                if !out.stdout.is_empty() {
                    body.push_str(&format!("--- stdout ---\n{}\n", out.stdout));
                }
                if !out.stderr.is_empty() {
                    body.push_str(&format!("--- stderr ---\n{}\n", out.stderr));
                }
                // A non-zero exit is a RESULT, not a tool failure: the agent asked
                // what the command does, and "it failed, here is why" is the answer.
                Json(ToolResponse::success(Some(body)))
            }
            Err(e) => Json(ToolResponse::error(e.to_string())),
        }
    }

    #[tool(
        name = "hadron_forge_evidence_list",
        description = "List recorded [ev-N] command executions from the SSOT evidence ledger with exit codes and output summaries."
    )]
    pub async fn evidence_list(
        &self,
        Parameters(args): Parameters<EvidenceListArgs>,
    ) -> Json<ToolResponse> {
        let entries: Vec<super::RecordedExecEvidence> =
            match hadron_lattice::evidence::load_evidence_ledger(&self.hadron_dir(), "exec") {
                Ok(ledger) if !ledger.entries.is_empty() => {
                    let len = ledger.entries.len();
                    let keep = args.limit.unwrap_or(len).min(len);
                    ledger.entries[len - keep..]
                        .iter()
                        .map(|e| super::RecordedExecEvidence {
                            id: e.id.clone(),
                            program: e.program.clone(),
                            args: e.args.clone(),
                            exit_code: e.exit_code,
                            timed_out: e.timed_out,
                            tail_summary: e.tail_summary.clone(),
                        })
                        .collect()
                }
                _ => match self.exec_evidence.lock() {
                    Ok(guard) => {
                        let len = guard.len();
                        let keep = args.limit.unwrap_or(len).min(len);
                        guard[len - keep..].to_vec()
                    }
                    Err(e) => {
                        return Json(ToolResponse::error(format!(
                            "Failed to lock evidence log: {e}"
                        )));
                    }
                },
            };

        if entries.is_empty() {
            return Json(ToolResponse::success(Some(
                "No command evidence recorded yet.".to_string(),
            )));
        }

        let mut out = format!("Recorded command evidence ({} entry/entries):\n", entries.len());
        for entry in entries {
            let cmd = if entry.args.is_empty() {
                entry.program
            } else {
                format!("{} {}", entry.program, entry.args.join(" "))
            };
            let status = if entry.timed_out {
                "timed_out".to_string()
            } else {
                format!("exit={:?}", entry.exit_code)
            };
            out.push_str(&format!(
                "- [{}] `{}` ({}) — {}\n",
                entry.id,
                cmd,
                status,
                entry.tail_summary.replace('\n', " | ")
            ));
        }
        Json(ToolResponse::success(Some(out)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_program_off_the_allowlist_never_spawns() {
        let dir = tempfile::tempdir().unwrap();
        let server = ForgeMcpServer::new(dir.path());
        let res = server
            .exec(Parameters(ExecArgs {
                program: "sh".into(),
                args: vec!["-c".into(), "touch pwned".into()],
            }))
            .await;
        assert!(!res.0.ok);
        let reason = res.0.reason.as_ref().unwrap();
        assert!(reason.contains(&Program::allowed_names_display()), "{reason}");
        for prog in Program::ALL {
            assert_eq!(Program::parse(prog.as_str()), Some(*prog));
            assert!(
                reason.contains(&format!("`{}`", prog.as_str())),
                "rejection error missing `{}`: {reason}",
                prog.as_str()
            );
        }
        let route = server
            .tool_router
            .get("hadron_forge_exec")
            .expect("hadron_forge_exec route missing");
        let desc = route.description.as_deref().unwrap_or("");
        for prog in Program::ALL {
            assert!(
                desc.contains(&format!("`{}`", prog.as_str())),
                "tool description missing `{}`: {desc}",
                prog.as_str()
            );
        }
        assert!(!dir.path().join("pwned").exists(), "nothing may have run");
    }

    #[tokio::test]
    async fn a_failing_command_is_a_result_not_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let server = ForgeMcpServer::new(dir.path());
        let res = server
            .exec(Parameters(ExecArgs {
                program: "git".into(),
                args: vec!["status".into()],
            }))
            .await;
        assert!(res.0.ok, "the tool call succeeded even though git did not");
        let blocks = res.0.blocks.as_ref().unwrap();
        assert!(blocks.starts_with("[evidence: ev-1]\n"), "{blocks}");
        assert!(blocks.contains("exit:"), "{blocks}");

        let list = server
            .evidence_list(Parameters(EvidenceListArgs::default()))
            .await;
        assert!(list.0.ok);
        let list_blocks = list.0.blocks.as_ref().unwrap();
        assert!(list_blocks.contains("[ev-1]"), "{list_blocks}");
        assert!(list_blocks.contains("git status"), "{list_blocks}");
        assert!(list_blocks.contains("exit=Some("), "{list_blocks}");

        // Verify SSOT disk persistence: a fresh server instance reads the same ledger from disk.
        let fresh_server = ForgeMcpServer::new(dir.path());
        let fresh_list = fresh_server
            .evidence_list(Parameters(EvidenceListArgs::default()))
            .await;
        assert!(fresh_list.0.ok);
        assert!(
            fresh_list.0.blocks.as_deref().unwrap_or("").contains("[ev-1]"),
            "fresh server must read persisted SSOT evidence ledger from disk: {:?}",
            fresh_list.0.blocks
        );
    }

    #[test]
    fn refresh_modified_crate_entrypoints_touches_lib_and_main_in_worktree_without_dirtying_git() {
        let dir = tempfile::tempdir().unwrap();
        let wt = dir.path().join(".hadron").join("trees").join("opus");
        let crate_src = wt.join("crates").join("demo").join("src");
        std::fs::create_dir_all(&crate_src).unwrap();
        std::fs::write(
            wt.join("crates").join("demo").join("Cargo.toml"),
            "[package]\nname = \"demo\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
        )
        .unwrap();
        let lib_rs = crate_src.join("lib.rs");
        let main_rs = crate_src.join("main.rs");
        let helper_rs = crate_src.join("helper.rs");
        std::fs::write(&lib_rs, "pub mod helper;\n").unwrap();
        std::fs::write(&main_rs, "fn main() {}\n").unwrap();
        std::fs::write(&helper_rs, "pub fn answer() -> u32 { 1 }\n").unwrap();

        let git = |args: &[&str]| {
            let status = hadron_lattice::wsl::git_command(&wt)
                .args(args)
                .status()
                .unwrap();
            assert!(status.success(), "git {:?} failed", args);
        };
        git(&["init", "-b", "main"]);
        git(&["config", "user.email", "test@example.com"]);
        git(&["config", "user.name", "Test"]);
        git(&["add", "."]);
        git(&["commit", "-m", "init"]);

        // Backdate lib.rs and main.rs by 120 seconds, then modify helper.rs.
        let past = SystemTime::now() - Duration::from_secs(120);
        std::fs::OpenOptions::new()
            .write(true)
            .open(&lib_rs)
            .unwrap()
            .set_modified(past)
            .unwrap();
        std::fs::OpenOptions::new()
            .write(true)
            .open(&main_rs)
            .unwrap()
            .set_modified(past)
            .unwrap();
        let old_lib_mtime = std::fs::metadata(&lib_rs).unwrap().modified().unwrap();
        let old_main_mtime = std::fs::metadata(&main_rs).unwrap().modified().unwrap();

        std::fs::write(&helper_rs, "pub fn answer() -> u32 { 42 }\n").unwrap();

        let root = Root::new(&wt);
        let touched = refresh_modified_crate_entrypoints(&root);
        assert_eq!(touched, 2);

        let new_lib_mtime = std::fs::metadata(&lib_rs).unwrap().modified().unwrap();
        let new_main_mtime = std::fs::metadata(&main_rs).unwrap().modified().unwrap();
        assert!(new_lib_mtime > old_lib_mtime, "lib.rs mtime must advance");
        assert!(new_main_mtime > old_main_mtime, "main.rs mtime must advance");
        assert_eq!(std::fs::read_to_string(&lib_rs).unwrap(), "pub mod helper;\n");
        assert_eq!(std::fs::read_to_string(&main_rs).unwrap(), "fn main() {}\n");

        // `git status --short` should list ONLY helper.rs, never lib.rs or main.rs.
        let status_out = hadron_lattice::wsl::git_command(&wt)
            .args(["status", "--short"])
            .output()
            .unwrap();
        let status_str = String::from_utf8_lossy(&status_out.stdout);
        assert!(status_str.contains("helper.rs"), "{status_str}");
        assert!(!status_str.contains("lib.rs"), "{status_str}");
        assert!(!status_str.contains("main.rs"), "{status_str}");

        // Negative control: non-worktree checkout must not touch anything.
        let plain = dir.path().join("plain_repo");
        std::fs::create_dir_all(plain.join("src")).unwrap();
        std::fs::write(
            plain.join("Cargo.toml"),
            "[package]\nname = \"plain\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
        )
        .unwrap();
        std::fs::write(plain.join("src/lib.rs"), "").unwrap();
        let plain_root = Root::new(&plain);
        assert_eq!(refresh_modified_crate_entrypoints(&plain_root), 0);
    }
}
