//! Session archive, `/clear`, `/resume`, `/sessions`, `/clear-history`, and
//! `/fork-field` lifecycle handlers for the Chamber.

use super::*;

/// Build the post-`/clear` seed events (the `/clear` command notice, optional active-plan
/// preservation notice, default permission mode seed, and resident ACP reboots).
pub(in crate::app) fn build_post_clear_events(
    session_id: &str,
    default_mode: hadron_lattice::Mode,
    roster: &[crate::model::RosterRow],
    keep_context_plan: Option<String>,
) -> Vec<Event> {
    let mut post_events = Vec::with_capacity(3 + roster.len());

    // Record post-clear command event into the fresh field.
    post_events.push(Event::new(
        Actor::Human,
        None,
        Kind::Command {
            cmd: "/clear".to_string(),
            exit: 0,
            out_summary: format!("Session reset (archived {session_id})"),
        },
    ));

    if let Some(plan_name) = keep_context_plan {
        post_events.push(
            Event::new(
                Actor::Gluon,
                None,
                Kind::Message {
                    body: format!("Mission context preserved for active plan: {}", plan_name),
                },
            )
            .with_severity(hadron_lattice::Severity::Info),
        );
    }

    if let Some(seed) = crate::model::default_mode_seed(default_mode) {
        post_events.push(seed);
    }

    post_events.extend(crate::model::post_clear_reboots(roster));
    post_events
}

/// Persist a `/clear` operation to disk: archive `field_path` into `session_dir/field.jsonl`
/// (including a pre-clear audit event) and atomically replace `field_path` with `post_events`.
pub(in crate::app) fn perform_clear_field_with_events(
    field_path: &std::path::Path,
    session_dir: &std::path::Path,
    session_id: &str,
    post_events: &[Event],
) -> Result<(), std::io::Error> {
    std::fs::create_dir_all(session_dir)?;

    // Stamp or refine an inferred session name before archiving (never overwriting a
    // manual human `/rename`), so archived `field.jsonl` files carry a durable title.
    if let Ok(existing_events) = io::read_events(field_path) {
        if let Some(inferred) = hadron_lattice::should_emit_auto_session_name(&existing_events) {
            let name_ev = Event::new(
                Actor::Gluon,
                None,
                Kind::SessionName { name: inferred },
            );
            if let Err(e) = io::append_event(field_path, &name_ev) {
                eprintln!("chamber: failed to append inferred session name before clear: {e}");
                return Err(e);
            }
        }
    }

    // Record pre-clear command event into the field before archiving.
    let pre_clear_ev = Event::new(
        Actor::Human,
        None,
        Kind::Command {
            cmd: "/clear".to_string(),
            exit: 0,
            out_summary: format!("Archiving session to {session_id}"),
        },
    );
    if let Err(e) = io::append_event(field_path, &pre_clear_ev) {
        eprintln!("chamber: failed to append pre-clear event: {e}");
        return Err(e);
    }

    let archive_path = session_dir.join("field.jsonl");
    std::fs::copy(field_path, &archive_path)?;

    if let Err(e) = io::replace_events(field_path, post_events) {
        eprintln!("chamber: failed to write post-clear seed events: {e}");
        return Err(e);
    }

    Ok(())
}

/// Remove all personal quark notebooks under `<hadron_dir>/notebooks/` during a full
/// `/clear` (`keep_context == false`). Preserves notebooks when `/clear --keep-context`
/// is used.
pub(in crate::app) fn clear_notebooks_for_full_clear(
    field_path: &std::path::Path,
    keep_context: bool,
) -> Result<usize, String> {
    if keep_context {
        return Ok(0);
    }
    hadron_lattice::quark_state::clear_all_quark_notebooks(&hadron_lattice::hadron_dir_of(
        field_path,
    ))
}

/// Execute a full `/clear` disk transition in strict causal order:
/// 1. Reset/detach worktrees first so no stale `quark/*` branch lingers when Gluon wakes.
/// 2. Archive and replace `field_path` with `post_events`.
/// 3. Notify the daemon only after both worktree reset and field replacement succeed.
pub(in crate::app) fn clear_session_in_order<R, N>(
    field_path: &std::path::Path,
    session_dir: &std::path::Path,
    session_id: &str,
    post_events: &[Event],
    reset_worktrees: R,
    wake_daemon: N,
) -> Result<(), String>
where
    R: FnOnce(),
    N: FnOnce(&std::path::Path),
{
    reset_worktrees();
    match perform_clear_field_with_events(field_path, session_dir, session_id, post_events) {
        Err(e) => {
            let msg = format!("Failed to archive and clear field on disk: {e}");
            eprintln!("chamber: {msg}");
            Err(msg)
        }
        Ok(()) => {
            wake_daemon(field_path);
            Ok(())
        }
    }
}

/// Archive the current field to `session_dir`, reset `field_path`, and seed the new field
/// with a post-clear `/clear` command event, the default mode seed, and resident reboots.
///
/// Both pre-clear and post-clear command events are recorded to make `/clear` observable
/// in the Event Log (preserving auditability in both the archived and newly active fields).
#[cfg(test)]
pub(in crate::app) fn perform_clear_field(
    field_path: &std::path::Path,
    session_dir: &std::path::Path,
    session_id: &str,
    default_mode: hadron_lattice::Mode,
    roster: &[crate::model::RosterRow],
    keep_context_plan: Option<String>,
) -> Result<Vec<Event>, std::io::Error> {
    let post_events = build_post_clear_events(session_id, default_mode, roster, keep_context_plan);
    perform_clear_field_with_events(field_path, session_dir, session_id, &post_events)?;
    Ok(post_events)
}

impl Chamber {
    /// Where `/clear` and `/resume` park archived sessions. Derived from the field path
    /// so nothing has to be told twice.
    pub(in crate::app) fn sessions_dir(&self) -> std::path::PathBuf {
        self.path
            .parent()
            .unwrap_or_else(|| std::path::Path::new(".hadron"))
            .join("sessions")
    }

    /// Asynchronously rebuild `archived_messages` and `sessions` in a single pass on the
    /// background executor, then update the view caches without blocking the UI thread.
    /// Called at startup (on WSL) and after `/clear` or `/resume`, the only writers of an archive.
    pub(in crate::app) fn reload_archives_in_background(&mut self, cx: &mut Context<Self>) {
        let dir = self.sessions_dir();
        cx.spawn(async move |this, cx| {
            let (archived_messages, sessions) = cx
                .background_executor()
                .spawn(async move { crate::model::load_archives_and_sessions(&dir) })
                .await;
            let _ = this.update(cx, |chamber, cx| {
                chamber.archived_messages = archived_messages;
                chamber.sessions = sessions;
                chamber.cached_stats.borrow_mut().clear();
                *chamber.cached_eval_report.borrow_mut() = None;
                cx.notify();
            });
        })
        .detach();
    }

    /// Handle `/clear` (`soft` / `--keep-context` / full archive-and-reset).
    pub(super) fn handle_clear_command(&mut self, args: &str, cx: &mut Context<Self>) {
        let clear_mode = match parse_clear_mode(args) {
            Ok(mode) => mode,
            Err(usage) => {
                self.post_chat_message(Actor::Gluon, usage, cx);
                return;
            }
        };
        if clear_mode == ClearMode::Soft {
            // Soft clear: reset field and in-memory chat view projection without resetting worktrees or archiving
            let post_events = build_post_clear_events(
                "soft",
                self.prefs.default_mode,
                &self.view.roster,
                None,
            );
            let field_path = self.path.clone();
            let post_events_bg = post_events.clone();
            self.sync_view(&post_events);
            self.resync_lists_to_projection();
            cx.notify();
            self.field_write_queue.enqueue(cx, move || {
                io::replace_events(&field_path, &post_events_bg)
                    .map_err(|e| format!("Failed to soft-clear session: {e}"))?;
                crate::rpc_client::notify_daemon_wake(&field_path);
                Ok(())
            });
            return;
        }

        let keep_context = clear_mode == ClearMode::KeepContext;
        let plan_info = if keep_context {
            self.last_plan_path
                .as_ref()
                .map(|p| std::path::Path::new(p).file_name().unwrap_or_default().to_string_lossy().to_string())
                .or_else(|| Some("active plan".to_string()))
        } else {
            self.last_plan_path = None;
            let _ = self.next_mission_plan_refresh_seq();
            *self.cached_plan_dag.borrow_mut() = None;
            self.quark_notebooks.clear();
            None
        };

        let session_id = chrono::Local::now().format("%Y%m%d_%H%M%S").to_string();
        let session_dir = self.sessions_dir().join(&session_id);
        let default_mode = self.prefs.default_mode;
        let roster = self.view.roster.clone();
        let field_path = self.path.clone();
        let repo_root = crate::vcs::repo_root_of(&self.path).to_path_buf();

        let post_events = build_post_clear_events(
            &session_id,
            default_mode,
            &roster,
            plan_info,
        );
        self.sync_view(&post_events);
        self.resync_lists_to_projection();
        cx.notify();

        let (done_tx, done_rx) = std::sync::mpsc::channel::<Result<(), String>>();
        let notebooks_field_path = field_path.clone();
        self.field_write_queue.enqueue(cx, move || {
            let res = clear_session_in_order(
                &field_path,
                &session_dir,
                &session_id,
                &post_events,
                || {
                    if let Err(e) =
                        hadron_gluon::worktree::reset_worktrees_on_clear(&repo_root)
                    {
                        eprintln!("chamber: failed to reset worktrees on /clear: {e}");
                    }
                    if let Err(e) =
                        clear_notebooks_for_full_clear(&notebooks_field_path, keep_context)
                    {
                        eprintln!("chamber: failed to clear quark notebooks on /clear: {e}");
                    }
                },
                |path| {
                    crate::rpc_client::notify_daemon_wake(path);
                },
            );
            let _ = done_tx.send(res);
            Ok(())
        });

        let sessions_dir = self.sessions_dir();
        cx.spawn(async move |this, cx| {
            let archived_and_sessions = cx
                .background_executor()
                .spawn(async move {
                    match done_rx.recv() {
                        Ok(Ok(())) => Ok(crate::model::load_archives_and_sessions(&sessions_dir)),
                        Ok(Err(msg)) => Err(msg),
                        Err(_) => Err("Failed to archive and clear field on disk".to_string()),
                    }
                })
                .await;
            let _ = this.update(cx, |chamber, cx| {
                match archived_and_sessions {
                    Ok((archived_messages, sessions)) => {
                        chamber.archived_messages = archived_messages;
                        chamber.sessions = sessions;
                        chamber.cached_stats.borrow_mut().clear();
                    }
                    Err(msg) => {
                        chamber.show_toast(
                            toasts::ToastKind::Error,
                            msg,
                            Some(6),
                            cx,
                        );
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// `/clear` run backwards: archive the current live field, then reopen the
    /// chosen session as the new live one (not a read-only viewer — new
    /// messages append to it, same as any other live session).
    pub(super) fn handle_resume_command(&mut self, args: &str, cx: &mut Context<Self>) {
        let target = args.trim();
        if target.is_empty() {
            eprintln!("chamber: `/resume` needs a session name or id (e.g. `/resume bugfix-router`)");
            self.post_chat_message(
                Actor::Gluon,
                "Usage: `/resume <session-name-or-id>` (run `/sessions` to list archived sessions)".to_string(),
                cx,
            );
            return;
        }
        if crate::model::any_quark_mid_turn(&self.view.roster) {
            eprintln!(
                "chamber: `/resume` refused — a quark is mid-turn; wait for it to finish first"
            );
            self.post_chat_message(
                Actor::Gluon,
                "`/resume` refused — a quark is currently mid-turn; wait for it to finish first.".to_string(),
                cx,
            );
            return;
        }
        let field_path = self.path.clone();
        let sessions_dir = self.sessions_dir();
        let roster = self.view.roster.clone();
        let target_owned = target.to_string();
        let archive_id = chrono::Local::now().format("%Y%m%d_%H%M%S").to_string();

        let (done_tx, done_rx) =
            std::sync::mpsc::channel::<Result<ResumeOutcome, String>>();
        let enqueue_field_path = field_path.clone();
        self.field_write_queue.enqueue(cx, move || {
            let result = resume_archived_session(
                &enqueue_field_path,
                &sessions_dir,
                &target_owned,
                &roster,
                &archive_id,
            );
            if result.is_ok() {
                crate::rpc_client::notify_daemon_wake(&enqueue_field_path);
            }
            let _ = done_tx.send(result);
            Ok(())
        });

        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    done_rx.recv().unwrap_or_else(|_| {
                        Err("Failed to resume session: write queue closed".to_string())
                    })
                })
                .await;
            let _ = this.update(cx, |chamber, cx| match result {
                Ok(outcome) => {
                    if chamber.path == field_path {
                        chamber.sync_view(&outcome.resumed_events);
                        // `/resume` is a KNOWN wholesale swap — same reasoning as `/clear` above,
                        // force the unconditional resync rather than trust the append heuristic.
                        chamber.resync_lists_to_projection();
                        chamber.reload_archives_in_background(cx);
                        if let Some(warning) = outcome.warning {
                            chamber.post_chat_message(Actor::Gluon, warning, cx);
                        }
                        cx.notify();
                    }
                }
                Err(err) => {
                    chamber.post_chat_message(Actor::Gluon, err, cx);
                }
            });
        })
        .detach();
    }

    /// List archived sessions in chat without waking the swarm.
    pub(super) fn handle_sessions_command(&mut self, cx: &mut Context<Self>) {
        if !self.sessions.is_empty() {
            let body = crate::text::sessions_body(&self.sessions);
            self.post_chat_message(Actor::Gluon, body, cx);
        } else {
            let sessions_dir = self.sessions_dir();
            cx.spawn(async move |this, cx| {
                let dir_for_bg = sessions_dir.clone();
                let sessions = cx
                    .background_executor()
                    .spawn(async move { crate::model::list_sessions(&dir_for_bg) })
                    .await;
                let _ = this.update(cx, |chamber, cx| {
                    if chamber.sessions.is_empty() && chamber.sessions_dir() == sessions_dir {
                        chamber.sessions = sessions.clone();
                    }
                    let body = crate::text::sessions_body(&sessions);
                    chamber.post_chat_message(Actor::Gluon, body, cx);
                });
            })
            .detach();
        }
    }

    /// Delete archived session directories while preserving the token usage ledger.
    pub(super) fn handle_clear_history_command(&mut self, cx: &mut Context<Self>) {
        let sessions_dir = self.sessions_dir();
        cx.spawn(async move |this, cx| {
            let body = cx
                .background_executor()
                .spawn(async move {
                    match clear_archived_sessions(&sessions_dir) {
                        Ok(cleared) => format!(
                            "Cleared {cleared} archived session(s). Token usage ledger was preserved."
                        ),
                        Err(err) => err,
                    }
                })
                .await;
            let _ = this.update(cx, |chamber, cx| {
                chamber.reload_archives_in_background(cx);
                chamber.post_chat_message(Actor::Gluon, body, cx);
            });
        })
        .detach();
    }

    /// Branch a new archived session from a historical event via `/fork-field`.
    pub(in crate::app) fn handle_fork_field_command(&mut self, args: &str, cx: &mut Context<Self>) {
        let target_event = args.trim().to_string();
        if target_event.is_empty() {
            self.post_chat_message(
                Actor::Gluon,
                "Usage: `/fork-field <event_id>` to branch a new session from a historical event.".to_string(),
                cx,
            );
        } else {
            let events = self.events.clone();
            let sessions_dir = self.sessions_dir();
            let field_path = self.path.clone();
            cx.spawn(async move |this, cx| {
                let target_for_msg = target_event.clone();
                let res = cx
                    .background_executor()
                    .spawn(async move {
                        fork_field_session(&sessions_dir, &events, &target_event)
                    })
                    .await;
                let _ = this.update(cx, |chamber, cx| match res {
                    Ok(fork_meta) => {
                        if chamber.path == field_path {
                            chamber.reload_archives_in_background(cx);
                        }
                        chamber.post_chat_message(
                            Actor::Gluon,
                            format!(
                                "**Session Forked**: Created archived session `{}` ({} event(s)) from `{}`. Run `/resume {}` to switch to it.",
                                fork_meta.fork_id,
                                fork_meta.event_count,
                                target_for_msg,
                                fork_meta.fork_id
                            ),
                            cx,
                        );
                    }
                    Err(err) => {
                        chamber.post_chat_message(Actor::Gluon, err, cx);
                    }
                });
            })
            .detach();
        }
    }
}

#[cfg(test)]
mod notebook_clear_tests {
    use super::clear_notebooks_for_full_clear;
    use hadron_lattice::quark_state::{
        load_all_quark_notebooks, save_quark_notebook, QuarkNotebook,
    };

    #[test]
    fn full_clear_removes_notebooks_while_keep_context_preserves_them() {
        let dir = tempfile::tempdir().unwrap();
        let hadron_dir = dir.path().join(".hadron");
        let field_path = hadron_dir.join("field.jsonl");
        std::fs::create_dir_all(&hadron_dir).unwrap();
        save_quark_notebook(
            &hadron_dir,
            &QuarkNotebook::new("cli-agy", "remember edge case", Some("focused".into())),
        )
        .unwrap();

        // `/clear --keep-context` preserves notebooks.
        assert_eq!(clear_notebooks_for_full_clear(&field_path, true).unwrap(), 0);
        assert_eq!(load_all_quark_notebooks(&hadron_dir).len(), 1);

        // Full `/clear` deletes all notebooks cleanly.
        assert_eq!(clear_notebooks_for_full_clear(&field_path, false).unwrap(), 1);
        assert!(load_all_quark_notebooks(&hadron_dir).is_empty());
    }
}
