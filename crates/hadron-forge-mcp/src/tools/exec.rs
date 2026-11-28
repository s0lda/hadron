//! The **exec** family: run a build, a test suite or a git query in the worktree.
//!
//! The one tool here that spawns a process. It takes a program **name** and an
//! argument **list** — never a command line — so there is no shell to interpret a
//! `;`, a pipe or a redirect, and both the name and every argument are checked
//! before anything runs.

use super::{ForgeMcpServer, ToolResponse};
use hadron_forge::exec::{exec, Program, EXEC_DEADLINE};
use rmcp::handler::server::wrapper::{Json, Parameters};
use rmcp::schemars::JsonSchema;
use rmcp::{tool, tool_router};
use serde::Deserialize;

#[derive(Debug, Deserialize, JsonSchema)]
pub struct ExecArgs {
    /// The program to run. Only `cargo` and `git` are allowed.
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
        description = "Run `cargo` or `git` inside the worktree. Arguments are a list, not a \
                       shell command line: no pipes, redirects or globbing, and no argument \
                       may name a path outside the worktree. Bounded by a deadline; the \
                       output is the tail, capped, and a cut is always announced."
    )]
    pub async fn exec(&self, Parameters(args): Parameters<ExecArgs>) -> Json<ToolResponse> {
        let Some(program) = Program::parse(&args.program) else {
            return Json(ToolResponse::error(format!(
                "{:?} is not a program a quark may run — only `cargo` and `git`",
                args.program
            )));
        };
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
        assert!(res.0.reason.as_ref().unwrap().contains("only `cargo` and `git`"));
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
}
