//! Standalone pure and background command helpers extracted from `actions.rs`.
//!
//! These functions run off the GPUI render thread (inside `cx.background_executor()`
//! or pure synchronous projections) and perform workspace, nucleus, archive, rule,
//! schedule, and baseline operations without holding `&mut Chamber`.

use super::*;
use super::actions::{block_on_shared_tokio, parse_schedule_add_args, SaveLane};
#[cfg(test)]
use super::actions::RULES_SAVE_COORDINATOR;
use std::io::Write;

/// Append one line to a nucleus file, creating it if it doesn't exist yet. `/learn`
/// writes straight to disk (see `handle_chat_command`'s `"learn"` arm) rather than
/// riding the field, so this is a plain filesystem append, not an event.
fn append_line(path: &std::path::Path, line: &str) -> std::io::Result<()> {
    let mut f = std::fs::OpenOptions::new().create(true).append(true).open(path)?;
    f.write_all(line.as_bytes())
}


/// Notification classification for a newly appended chat row in [`Chamber::sync_view`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum ChatAlert {
    Error { title: String },
    Blocked { title: String },
    TurnFinish { title: String },
}

/// Return the newest newly-appended chat row (`is_chat()`) after `old_log_count`,
/// ignoring trailing non-chat rows such as `status: error` emitted milliseconds later.
pub(super) fn newest_new_chat_row<'a>(
    messages: &'a [crate::model::MessageRow],
    old_log_count: usize,
) -> Option<&'a crate::model::MessageRow> {
    messages.get(old_log_count..)?.iter().rfind(|m| m.is_chat())
}

/// Classify a newly-appended autonomous chat row into an urgent error, approval-blocked,
/// or normal turn-finish alert.
pub(super) fn classify_chat_alert(
    msg: &crate::model::MessageRow,
    pending_permission: bool,
    roster: &[crate::model::RosterRow],
) -> Option<ChatAlert> {
    if msg.from == "human" {
        return None;
    }
    if msg.severity == Some(hadron_lattice::Severity::Error) {
        let title = if msg.from == "gluon" {
            "Quark error".to_string()
        } else {
            format!("{} error", msg.from)
        };
        return Some(ChatAlert::Error { title });
    }
    let is_ask = pending_permission
        || msg.kind_label == "gate"
        || msg.body.contains("waiting for approval")
        || msg.body.contains("Mode::Ask")
        || roster
            .iter()
            .find(|r| r.id == msg.from)
            .is_some_and(|r| r.mode == hadron_lattice::Mode::Ask);
    if is_ask {
        Some(ChatAlert::Blocked {
            title: format!("{} needs approval", msg.from),
        })
    } else {
        Some(ChatAlert::TurnFinish {
            title: format!("{} finished turn", msg.from),
        })
    }
}

/// Clear token usage rows from the SQLite energy ledger for one quark or all seats.
/// Surfacing open/execute errors prevents `/reset-energy` from reporting false success.
pub(super) fn reset_energy_ledger(
    ledger_path: &std::path::Path,
    target_quark_id: Option<&str>,
    reset_label: &str,
) -> Result<String, String> {
    let conn = rusqlite::Connection::open(ledger_path).map_err(|e| {
        format!(
            "Failed to open token usage ledger `{}` for {reset_label}: {e}",
            ledger_path.display()
        )
    })?;
    let _ = conn.busy_timeout(std::time::Duration::from_millis(2500));
    let deleted = if let Some(real_id) = target_quark_id {
        conn.execute("DELETE FROM usage WHERE quark_id = ?1", [real_id])
    } else {
        conn.execute("DELETE FROM usage", [])
    }
    .map_err(|e| format!("Failed to reset token usage ledger for {reset_label}: {e}"))?;
    Ok(format!(
        "Reset token usage ledger for {reset_label} ({deleted} record(s) cleared)."
    ))
}

/// Write an Architectural Decision Record to `<repo_root>/.hadron/docs/adr/<today>-<slug>.md`.
///
/// Returns `(Actor::Human, settled_message)` only when directory creation and file writing
/// succeed; otherwise returns `(Actor::Gluon, error_message)` so I/O failures are surfaced
/// rather than discarded (Standard Model Rule 8).
pub(super) fn write_settle_adr(
    repo_root: &std::path::Path,
    today: &str,
    verdict: &str,
) -> (Actor, String) {
    let slug = crate::text::slugify(verdict);
    let filename = format!("{today}-{slug}.md");
    let adr_dir = repo_root.join(".hadron").join("docs").join("adr");
    let filepath = adr_dir.join(&filename);
    let adr_content = format!(
        "# Architectural Decision Record: {verdict}\n\n\
         - **Date:** {today}\n\
         - **Status:** Accepted\n\
         - **Decided by:** Human Consensus\n\n\
         ## Context & Problem Statement\n\
         Debate concluded.\n\n\
         ## Decision Outcome\n\
         {verdict}\n\n\
         ## Consequences\n\
         - Architectural alignment established across participating quarks.\n\
         - Ready for spec authoring via `/brainstorm` or implementation planning via `/writing-plans`.\n"
    );
    if let Err(e) = hadron_lattice::json_store::write_text_atomic(&filepath, &adr_content) {
        return (
            Actor::Gluon,
            format!(
                "Failed to save Architectural Decision Record to `.hadron/docs/adr/{filename}`: {e}"
            ),
        );
    }
    (
        Actor::Human,
        format!(
            "⚖️ **Debate Settled**: {verdict}\n\n\
             Architectural Decision Record saved to `.hadron/docs/adr/{filename}`.\n\
             Proceed with `/brainstorm` or `/writing-plans` when ready to plan implementation."
        ),
    )
}

/// Gather daemon liveness and worktree count for `/health` off the UI thread.
pub(super) fn gather_health_summary(field_path: &std::path::Path, repo_root: &std::path::Path) -> String {
    let lock_path = field_path
        .parent()
        .unwrap_or_else(|| std::path::Path::new(".hadron"))
        .join("gluon.lock");
    let daemon_pid = crate::sys::read_lock_pid(&lock_path);
    let pid_alive = daemon_pid.map_or(false, |pid| {
        hadron_lattice::sys::is_process_alive_in_dir(pid, field_path)
    });

    let trees_dir = hadron_gluon::worktree::trees_dir(repo_root);
    let wt_count = std::fs::read_dir(&trees_dir)
        .map(|rd| rd.filter_map(Result::ok).filter(|e| e.path().is_dir()).count())
        .unwrap_or(0);
    crate::text::health_body(daemon_pid, pid_alive, repo_root, wt_count)
}

/// Delete all archived session subdirectories under `sessions_dir` for `/clear-history`.
///
/// Missing `sessions_dir` (`NotFound`) returns `Ok(0)`; unreadable directories or partial
/// removal failures return a user-facing `Err(message)` so errors reach chat.
pub(super) fn clear_archived_sessions(sessions_dir: &std::path::Path) -> Result<usize, String> {
    let rd = match std::fs::read_dir(sessions_dir) {
        Ok(rd) => rd,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(0),
        Err(e) => {
            return Err(format!(
                "Failed to read sessions directory `{}`: {e}",
                sessions_dir.display()
            ));
        }
    };
    let mut cleared = 0usize;
    let mut failed = 0usize;
    let mut first_err: Option<String> = None;
    for entry in rd.flatten() {
        let path = entry.path();
        if path.is_dir() {
            match std::fs::remove_dir_all(&path) {
                Ok(()) => cleared += 1,
                Err(e) => {
                    failed += 1;
                    if first_err.is_none() {
                        first_err = Some(format!("{}: {e}", path.display()));
                    }
                }
            }
        }
    }
    if failed > 0 {
        let err_detail = first_err.unwrap_or_else(|| "unknown error".to_string());
        return Err(format!(
            "Cleared {cleared} archived session(s), but failed to remove {failed} session(s) ({err_detail}). Token usage ledger was preserved."
        ));
    }
    Ok(cleared)
}

/// Export either the current in-memory chat messages or an archived session's events to
/// `<hadron_dir>/exports/<label>-<timestamp>.md` off the UI thread.
pub(super) fn export_session_markdown(
    hadron_dir: &std::path::Path,
    sessions_dir: &std::path::Path,
    session_arg: &str,
    current_messages: Option<&[MessageRow]>,
    timestamp: &str,
) -> Result<String, String> {
    let (label, owned_messages);
    let messages: &[MessageRow] = if session_arg.is_empty() {
        label = "current".to_string();
        current_messages.unwrap_or(&[])
    } else {
        label = session_arg.to_string();
        let field_path = sessions_dir.join(session_arg).join("field.jsonl");
        let events = match io::read_events(&field_path) {
            Ok(evs) => evs,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
            Err(e) => {
                return Err(format!(
                    "Failed to read session `{session_arg}` at `{}`: {e}",
                    field_path.display()
                ));
            }
        };
        owned_messages = crate::model::project(&events).messages;
        &owned_messages
    };
    let count = messages.iter().filter(|m| m.is_chat()).count();
    if count == 0 {
        return Err(format!("No chat messages found to export for `{label}`."));
    }
    let exports_dir = hadron_dir.join("exports");
    std::fs::create_dir_all(&exports_dir).map_err(|e| {
        format!(
            "Failed to create exports directory `{}`: {e}",
            exports_dir.display()
        )
    })?;
    let markdown = crate::text::render_session_markdown(messages);
    let filename = format!("{label}-{timestamp}.md");
    let dest = exports_dir.join(&filename);
    hadron_lattice::json_store::write_text_atomic(&dest, &markdown)
        .map_err(|e| format!("Failed to write export `{}`: {e}", dest.display()))?;
    Ok(crate::text::export_body(&dest, count))
}

/// Copy or write a custom skill markdown file into `<repo_root>/.hadron/skills/` off the UI thread.
pub(super) fn add_skill_to_repo(
    repo_root: &std::path::Path,
    source: crate::text::AddSkillSource,
) -> Result<String, String> {
    let skills_dir = repo_root.join(".hadron").join("skills");
    let (dest, content) = match source {
        crate::text::AddSkillSource::Path(path_arg) => {
            let src = std::path::Path::new(&path_arg);
            let src = if src.is_absolute() {
                src.to_path_buf()
            } else {
                repo_root.join(src)
            };
            let Some(basename) = src.file_name().and_then(|n| n.to_str()) else {
                return Err(format!(
                    "`/add-skill @{path_arg}` — no filename to copy from `{}`.",
                    src.display()
                ));
            };
            let content = hadron_lattice::json_store::read_bounded_utf8(
                &src,
                crate::sys::MAX_WORKSPACE_FILE_BYTES,
            )
            .map_err(|e| {
                format!(
                    "`/add-skill @{path_arg}` — could not read `{}`: {e}",
                    src.display()
                )
            })?;
            (skills_dir.join(basename), content)
        }
        crate::text::AddSkillSource::Inline { name, content } => {
            let Some(filename) = crate::text::add_skill_filename(&name) else {
                return Err(format!(
                    "`/add-skill {name}` — invalid skill name (must not contain `/`, `\\`, `.`, or `..`)."
                ));
            };
            if content.trim().is_empty() {
                return Err(format!(
                    "`/add-skill {name}` — no content followed the name; paste the skill markdown on the lines after it."
                ));
            }
            (skills_dir.join(filename), content)
        }
    };
    std::fs::create_dir_all(&skills_dir).map_err(|e| {
        format!(
            "Failed to create skills directory `{}`: {e}",
            skills_dir.display()
        )
    })?;
    // Warn rather than silently accept a `tools:` line nothing
    // enforces (spec §10), and rather than silently write a file
    // the loader will skip for having no `name:` — reuses the same
    // front-matter parser `load_skills` itself uses (rule 3).
    let (front, _) = hadron_gluon::skills::split_front_matter(&content);
    let skill_name = dest
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("custom-skill");
    let content = if front
        .and_then(|f| hadron_gluon::skills::front_matter_value(f, "name"))
        .is_none()
    {
        format!(
            "---\nname: {skill_name}\ndescription: {skill_name}\ntriggers: [{skill_name}]\n---\n\n{}",
            content.trim_start()
        )
    } else {
        content
    };
    let (front, _) = hadron_gluon::skills::split_front_matter(&content);
    let has_tools =
        front.is_some_and(|f| hadron_gluon::skills::front_matter_value(f, "tools").is_some());
    let has_name =
        front.is_some_and(|f| hadron_gluon::skills::front_matter_value(f, "name").is_some());
    hadron_lattice::json_store::write_text_atomic(&dest, &content)
        .map_err(|e| format!("Failed to write skill `{}`: {e}", dest.display()))?;
    Ok(crate::text::add_skill_written_body(&dest, has_tools, has_name))
}

/// Persist a `/learn*` lesson or `/learn-std-model*` law directly into `<hadron_dir>/nucleus/`.
pub(super) fn learn_into_nucleus(
    hadron_dir: &std::path::Path,
    cmd: &str,
    text: &str,
    budget_bytes: usize,
) -> Result<String, String> {
    let nucleus = hadron_dir.join("nucleus");
    std::fs::create_dir_all(&nucleus)
        .map_err(|e| format!("`/{cmd}` failed to create nucleus directory: {e}"))?;
    if cmd.starts_with("learn-std-model") {
        let laws_path = nucleus.join("laws.md");
        append_line(&laws_path, &format!("- {text}\n"))
            .map_err(|e| format!("Failed to write `{}`: {e}", laws_path.display()))?;
        Ok(format!("Pinned law to `{}`.", laws_path.display()))
    } else {
        let slug = crate::text::slugify(text);
        let hook = crate::text::hook(text);
        let index_path = nucleus.join("index.md");
        let index_line = crate::text::learn_line(&slug, &hook);
        let current_len = std::fs::metadata(&index_path)
            .map(|m| m.len() as usize)
            .unwrap_or(0);

        // The budget is checked when the prompt is READ (`prompt::build`);
        // nothing checked it when a line was APPENDED, so this is the only
        // thing standing between the swarm and a dark nucleus. Refuse BEFORE
        // writing the note — a note with no index pointer is worse than no
        // note at all, and refusing here makes the cliff unreachable rather
        // than merely reported after the fact.
        if crate::text::would_exceed_index_budget(current_len, &index_line, budget_bytes) {
            return Err(format!(
                "`/{cmd}` refused — this would push `index.md` past its \
                 {budget_bytes}-byte budget ({current_len} + {} bytes). Prune \
                 `.hadron/nucleus/index.md` first, or raise the budget in Settings.",
                index_line.len()
            ));
        }

        // Two writes, in this order: the note holds the fact, the index
        // holds a pointer to it and nothing else. An index line whose
        // note does not exist is the worse failure of the two, so the
        // note is written first and a failure there skips the pointer.
        let note = crate::text::note_body(
            &slug,
            &hook,
            // `/learn` is the human typing a fact directly — what the
            // old `[pinned]` marker meant, now carried by the type.
            crate::text::MemoryType::User,
            text,
        );
        let notes = nucleus.join("notes");
        let note_path = notes.join(format!("{slug}.md"));
        hadron_lattice::json_store::write_text_atomic(&note_path, &note)
            .map_err(|e| format!("Failed to write note `{}`: {e}", note_path.display()))?;
        append_line(&index_path, &index_line)
            .map_err(|e| format!("Failed to update `{}`: {e}", index_path.display()))?;
        Ok(format!(
            "Pinned lesson `{slug}` to `{}`.",
            note_path.display()
        ))
    }
}

#[derive(Debug)]
pub(super) struct ResumeOutcome {
    pub(super) resumed_events: Vec<Event>,
    pub(super) warning: Option<String>,
}

/// Archive the current live field, atomically replace `field_path` with the chosen archived
/// session plus resident reboots, and remove the old archive directory.
pub(super) fn resume_archived_session(
    field_path: &std::path::Path,
    sessions_dir: &std::path::Path,
    target: &str,
    roster: &[crate::model::RosterRow],
    archive_id: &str,
) -> Result<ResumeOutcome, String> {
    // Listed fresh, not from `self.sessions`: `/resume` may be typed against an
    // archive another process wrote since this chamber last rebuilt its cache.
    let sessions = crate::model::list_sessions(sessions_dir);
    let Some(session) = crate::model::find_session(&sessions, target) else {
        return Err(format!(
            "No archived session matches `{target}` (run `/sessions` to list available archives)."
        ));
    };
    let chosen_dir = sessions_dir.join(&session.id);
    let chosen_field = chosen_dir.join("field.jsonl");
    let mut resumed_events = io::read_events(&chosen_field)
        .map_err(|e| format!("Failed to read archived session `{}`: {e}", session.id))?;
    resumed_events.extend(crate::model::post_clear_reboots(roster));

    if field_path.exists() {
        // Archive the current live field first — same shape `/clear` uses.
        // Guard against same-second timestamp collision with `chosen_dir`.
        let mut archive_dir = sessions_dir.join(archive_id);
        if archive_dir == chosen_dir || archive_dir.exists() {
            archive_dir = sessions_dir.join(format!("{archive_id}-prev"));
        }
        std::fs::create_dir_all(&archive_dir).map_err(|e| {
            format!(
                "Failed to create session archive directory `{}`: {e}",
                archive_dir.display()
            )
        })?;
        std::fs::copy(field_path, archive_dir.join("field.jsonl"))
            .map_err(|e| format!("Failed to archive `{}`: {e}", field_path.display()))?;
    }

    // Reopen the chosen session as live (atomically replacing `field_path`),
    // then drop its archive directory so it is not double-counted by
    // `load_archived_messages`.
    io::replace_events(field_path, &resumed_events)
        .map_err(|e| format!("Failed to resume session `{}`: {e}", session.id))?;

    let warning = match std::fs::remove_dir_all(&chosen_dir) {
        Ok(()) => None,
        Err(e) => Some(format!(
            "Resumed session `{}`, but failed to remove archive directory `{}`: {e}",
            session.id,
            chosen_dir.display()
        )),
    };
    Ok(ResumeOutcome {
        resumed_events,
        warning,
    })
}

#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct NucleusSyncOutcome {
    pub(super) merged_count: usize,
    pub(super) new_local: usize,
    pub(super) new_global: usize,
    pub(super) written_local: usize,
    pub(super) written_global: usize,
    pub(super) errors: Vec<String>,
}

pub(super) fn bridge_status_report() -> String {
    let health = hadron_gluon::adapter::bridge::check_bridge_health();
    let manifest = hadron_gluon::adapter::bridge::read_manifest();
    let pkgs = manifest
        .as_ref()
        .map(|m| m.installed_packages.join(", "))
        .unwrap_or_else(|| "none recorded".to_string());
    let status_str = match health {
        hadron_gluon::adapter::bridge::BridgeHealth::UpToDate { spec_version } => {
            format!("Up-to-date (spec v{spec_version}, packages: {pkgs})")
        }
        hadron_gluon::adapter::bridge::BridgeHealth::Outdated {
            installed_spec,
            target_spec,
        } => {
            format!(
                "Outdated (installed: spec v{installed_spec}, target: spec v{target_spec}, packages: {pkgs}).\nRun `/bridge update` to upgrade dependencies."
            )
        }
        hadron_gluon::adapter::bridge::BridgeHealth::Unprovisioned => {
            "Unprovisioned (venv does not exist yet).\nRun `/bridge update` to create the venv and install dependencies.".to_string()
        }
    };
    format!("Antigravity Bridge Status:\n{status_str}")
}

pub(super) fn resolve_event_by_id_or_prefix<'a>(
    events: &'a [Event],
    raw: &str,
    allow_turn_fallback: bool,
) -> Result<&'a Event, String> {
    let needle = raw.trim().to_ascii_uppercase();
    if needle.is_empty() {
        return Err("Event ID cannot be empty.".to_string());
    }
    if let Some(exact) = events.iter().find(|ev| ev.id.to_string() == needle) {
        return Ok(exact);
    }
    let id_matches: Vec<&Event> = events
        .iter()
        .filter(|ev| ev.id.to_string().starts_with(&needle))
        .collect();
    match id_matches.len() {
        1 => return Ok(id_matches[0]),
        n if n > 1 => {
            return Err(format!(
                "Ambiguous event prefix `{}` matches {n} events; pass a longer ULID prefix.",
                raw.trim()
            ));
        }
        _ => {}
    }
    if allow_turn_fallback {
        if let Some(exact_turn) = events
            .iter()
            .find(|ev| ev.turn.is_some_and(|t| t.to_string() == needle))
        {
            return Ok(exact_turn);
        }
        let turn_matches: Vec<&Event> = events
            .iter()
            .filter(|ev| ev.turn.is_some_and(|t| t.to_string().starts_with(&needle)))
            .collect();
        match turn_matches.len() {
            1 => return Ok(turn_matches[0]),
            n if n > 1 => {
                return Err(format!(
                    "Ambiguous event prefix `{}` matches {n} events; pass a longer ULID prefix.",
                    raw.trim()
                ));
            }
            _ => {}
        }
    }
    Err(format!("Event `{}` not found in current field.", raw.trim()))
}

pub(super) fn resolve_replay_target(
    events: &[Event],
    arg: &str,
) -> Result<Option<(String, chrono::DateTime<chrono::Utc>)>, String> {
    let trimmed = arg.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("live") {
        return Ok(None);
    }
    let ev = resolve_event_by_id_or_prefix(events, trimmed, false)?;
    Ok(Some((ev.id.to_string(), ev.ts)))
}

pub(super) fn fork_field_session(
    sessions_dir: &std::path::Path,
    events: &[Event],
    target_event: &str,
) -> Result<hadron_lattice::SessionFork, String> {
    let ev = resolve_event_by_id_or_prefix(events, target_event, true)?;
    let target_ulid = ev.id;
    let fork_name = format!("fork-{}", &target_ulid.to_string()[..8]);
    let (fork_meta, mut forked_events) = hadron_lattice::TimeTravelEngine::fork_session(
        "current",
        events,
        Some(target_ulid),
        &fork_name,
    );
    forked_events.push(Event::new(
        Actor::Gluon,
        None,
        Kind::SessionName {
            name: fork_name.clone(),
        },
    ));
    let mut payload = String::new();
    for item in &forked_events {
        let line = serde_json::to_string(item)
            .map_err(|e| format!("Failed to serialize forked event: {e}"))?;
        payload.push_str(&line);
        payload.push('\n');
    }
    let fork_field_path = sessions_dir.join(&fork_meta.fork_id).join("field.jsonl");
    hadron_lattice::json_store::write_text_atomic(&fork_field_path, &payload)
        .map_err(|e| format!("Failed to persist forked session `{}`: {e}", fork_meta.fork_id))?;
    Ok(fork_meta)
}

pub(super) fn execute_clip_command(repo_root: &std::path::Path, args: &str) -> String {
    let trimmed = args.trim();
    let mut parts = trimmed.splitn(3, char::is_whitespace);
    let sub = parts.next().unwrap_or("list");
    match sub {
        "" | "list" => match hadron_lattice::clipboard::list_clips(repo_root) {
            Ok(clips) if clips.is_empty() => {
                "Shared clipboard is empty (`.hadron/clipboard/clips.json`). Use `/clip put <key> <value>` to store a clip.".to_string()
            }
            Ok(clips) => {
                let mut lines = vec![
                    "### Shared Inter-Quark Clipboard (`.hadron/clipboard/clips.json`)".to_string(),
                    "".to_string(),
                    "| Key | Author | Size | Updated |".to_string(),
                    "|---|---|---|---|".to_string(),
                ];
                for c in clips {
                    lines.push(format!(
                        "| `{}` | `{}` | {} B | `{}` |",
                        c.key,
                        c.author,
                        c.content.len(),
                        c.updated_at
                    ));
                }
                lines.join("\n")
            }
            Err(e) => format!("Failed to read shared clipboard: {e}"),
        },
        "put" => {
            let key = parts.next().unwrap_or("").trim();
            let val = parts.next().unwrap_or("").trim();
            if key.is_empty() || val.is_empty() {
                "Usage: `/clip put <key> <value>`".to_string()
            } else {
                match hadron_lattice::clipboard::put_clip(repo_root, key, val, "human") {
                    Ok(entry) => format!(
                        "Stored clip `{}` ({} B) in `.hadron/clipboard/clips.json`.",
                        entry.key,
                        entry.content.len()
                    ),
                    Err(e) => format!("Failed to store clip `{key}`: {e}"),
                }
            }
        }
        "get" => {
            let key = parts.next().unwrap_or("").trim();
            if key.is_empty() {
                "Usage: `/clip get <key>`".to_string()
            } else {
                match hadron_lattice::clipboard::get_clip(repo_root, key) {
                    Ok(Some(entry)) => format!(
                        "**Clip `{}`** (by `{}`, updated `{}`):\n\n```\n{}\n```",
                        entry.key, entry.author, entry.updated_at, entry.content
                    ),
                    Ok(None) => format!("Clip `{key}` not found."),
                    Err(e) => format!("Failed to read clip `{key}`: {e}"),
                }
            }
        }
        "clear" => match hadron_lattice::clipboard::clear_clips(repo_root) {
            Ok(n) => format!("Cleared {n} clip(s) from `.hadron/clipboard/clips.json`."),
            Err(e) => format!("Failed to clear clipboard: {e}"),
        },
        _ => "Usage: `/clip [list | put <key> <value> | get <key> | clear]`".to_string(),
    }
}

pub(super) struct ScheduleActionOutcome {
    pub(super) cleared_overdue_id: Option<String>,
    pub(super) message: String,
}

pub(super) fn execute_rules_command_with_lane(
    repo_root: &std::path::Path,
    args: &str,
    lane: &SaveLane,
) -> (
    String,
    Option<(u64, hadron_lattice::gate_rules::ProjectRulesFile)>,
) {
    let parsed = match crate::text::parse_rules_subcommand(args) {
        Ok(cmd) => cmd,
        Err(err) => return (err, None),
    };

    match parsed {
        crate::text::RulesSubcommand::List => {
            let epoch = lane.snapshot_epoch();
            match hadron_lattice::gate_rules::load_project_rules(repo_root) {
                Ok(file) => (
                    crate::text::format_rules_list_markdown(&file),
                    Some((epoch, file)),
                ),
                Err(e) => (format!("Failed to load `.hadron/rules.json`: {e}"), None),
            }
        }
        crate::text::RulesSubcommand::Settings => {
            let epoch = lane.snapshot_epoch();
            match hadron_lattice::gate_rules::load_project_rules(repo_root) {
                Ok(file) => ("Opened Settings → Gate Rules.".to_string(), Some((epoch, file))),
                Err(e) => (format!("Failed to load `.hadron/rules.json`: {e}"), None),
            }
        }
        crate::text::RulesSubcommand::Test { file_path, sample } => {
            let epoch = lane.snapshot_epoch();
            let file = match hadron_lattice::gate_rules::load_project_rules(repo_root) {
                Ok(f) => f,
                Err(e) => return (format!("Failed to load `.hadron/rules.json`: {e}"), None),
            };
            match crate::text::evaluate_live_rule_sample(&file.rules, &file_path, &sample) {
                Ok(eval) => (
                    crate::text::format_live_rule_test_markdown(&file_path, &eval),
                    Some((epoch, file)),
                ),
                Err(e) => (format!("Gate rule test failed: {e}"), None),
            }
        }
        mutating_cmd => {
            // Execute read-modify-write strictly inside `lane.write_lock` so concurrent
            // `/rules` commands never lose edits and older snapshot saves cannot clobber them.
            let (post_epoch, (msg, updated)) = lane.mutate_serialized(|| {
                let mut file = match hadron_lattice::gate_rules::load_project_rules(repo_root) {
                    Ok(f) => f,
                    Err(e) => {
                        return (
                            format!("Failed to load `.hadron/rules.json`: {e}"),
                            None,
                        );
                    }
                };
                match mutating_cmd {
                    crate::text::RulesSubcommand::Preset { name } => {
                        let preset_rules =
                            match hadron_lattice::gate_rules::starter_preset_rules(&name) {
                                Ok(r) => r,
                                Err(e) => return (format!("Unknown preset: {e}"), None),
                            };
                        let (added, skipped) =
                            crate::text::merge_preset_rules(&mut file, preset_rules);
                        if added == 0 {
                            return (
                                format!(
                                    "Preset `{name}` already applied ({skipped} existing rule(s) kept). Total rules: {}.",
                                    file.rules.len()
                                ),
                                Some(file),
                            );
                        }
                        match hadron_lattice::gate_rules::save_project_rules(repo_root, &file) {
                            Ok(()) => (
                                format!(
                                    "Applied `{name}` preset to `.hadron/rules.json`: added {added} rule(s), skipped {skipped} existing. Total: {}.",
                                    file.rules.len()
                                ),
                                Some(file),
                            ),
                            Err(e) => (format!("Failed to save `.hadron/rules.json`: {e}"), None),
                        }
                    }
                    crate::text::RulesSubcommand::Add(rule) => {
                        if file.rules.iter().any(|r| r.id == rule.id) {
                            return (
                                format!(
                                    "Gate rule `{}` already exists. Remove it first with `/rules remove {}`.",
                                    rule.id, rule.id
                                ),
                                None,
                            );
                        }
                        let id = rule.id.clone();
                        file.rules.push(rule);
                        match hadron_lattice::gate_rules::save_project_rules(repo_root, &file) {
                            Ok(()) => (
                                format!(
                                    "Added gate rule `{id}` to `.hadron/rules.json` ({} total).",
                                    file.rules.len()
                                ),
                                Some(file),
                            ),
                            Err(e) => (format!("Failed to save `.hadron/rules.json`: {e}"), None),
                        }
                    }
                    crate::text::RulesSubcommand::Remove { id } => {
                        let before = file.rules.len();
                        file.rules.retain(|r| r.id != id);
                        if file.rules.len() == before {
                            return (format!("No gate rule found with ID `{id}`."), None);
                        }
                        match hadron_lattice::gate_rules::save_project_rules(repo_root, &file) {
                            Ok(()) => (
                                format!(
                                    "Removed gate rule `{id}` from `.hadron/rules.json` ({} remaining).",
                                    file.rules.len()
                                ),
                                Some(file),
                            ),
                            Err(e) => (format!("Failed to save `.hadron/rules.json`: {e}"), None),
                        }
                    }
                    crate::text::RulesSubcommand::Enable { id } => {
                        let Some(rule) = file.rules.iter_mut().find(|r| r.id == id) else {
                            return (format!("No gate rule found with ID `{id}`."), None);
                        };
                        rule.enabled = true;
                        match hadron_lattice::gate_rules::save_project_rules(repo_root, &file) {
                            Ok(()) => (format!("Enabled gate rule `{id}`."), Some(file)),
                            Err(e) => (format!("Failed to save `.hadron/rules.json`: {e}"), None),
                        }
                    }
                    crate::text::RulesSubcommand::Disable { id } => {
                        let Some(rule) = file.rules.iter_mut().find(|r| r.id == id) else {
                            return (format!("No gate rule found with ID `{id}`."), None);
                        };
                        rule.enabled = false;
                        match hadron_lattice::gate_rules::save_project_rules(repo_root, &file) {
                            Ok(()) => (format!("Disabled gate rule `{id}`."), Some(file)),
                            Err(e) => (format!("Failed to save `.hadron/rules.json`: {e}"), None),
                        }
                    }
                    crate::text::RulesSubcommand::List
                    | crate::text::RulesSubcommand::Settings
                    | crate::text::RulesSubcommand::Test { .. } => unreachable!(),
                }
            });
            (msg, updated.map(|file| (post_epoch, file)))
        }
    }
}

#[cfg(test)]
pub(super) fn execute_rules_command(
    repo_root: &std::path::Path,
    args: &str,
) -> (String, Option<hadron_lattice::gate_rules::ProjectRulesFile>) {
    let (msg, updated) = execute_rules_command_with_lane(repo_root, args, &RULES_SAVE_COORDINATOR);
    (msg, updated.map(|(_, file)| file))
}

pub(super) fn execute_schedule_command(repo_root: &std::path::Path, args: &str) -> String {
    let parts: Vec<&str> = args.split_whitespace().collect();
    let sub = parts.first().copied().unwrap_or("list");
    match sub {
        "list" => match hadron_lattice::ScheduleRegistry::load(repo_root) {
            Ok(reg) if reg.jobs.is_empty() => {
                "No scheduled tasks defined in `.hadron/schedules/schedules.json`.".to_string()
            }
            Ok(reg) => {
                let mut lines = vec![
                    "### Scheduled Tasks (`.hadron/schedules/schedules.json`)".to_string(),
                    "".to_string(),
                    "| ID | Name | Task ID | Frequency | Cron | Target | Status | Missed | Last Run |".to_string(),
                    "|---|---|---|---|---|---|---|---|---|".to_string(),
                ];
                for job in &reg.jobs {
                    let status = if job.enabled { "🟢 Enabled" } else { "⚪ Disabled" };
                    let freq = hadron_lattice::describe_cron(&job.cron);
                    let policy = job.missed_policy.label();
                    let last_run = job
                        .last_run_at
                        .map(|t| t.format("%Y-%m-%d %H:%M").to_string())
                        .unwrap_or_else(|| "Never".to_string());
                    lines.push(format!(
                        "| `{}` | {} | `{}` | {} | `{}` | `{}` | {} | {} | {} |",
                        job.id, job.name, job.task_id, freq, job.cron, job.target, status, policy, last_run
                    ));
                }
                lines.join("\n")
            }
            Err(e) => format!("Failed to load schedules: {e:#}"),
        },
        "add" => {
            let after_add = args.trim().strip_prefix("add").unwrap_or("").trim();
            match parse_schedule_add_args(after_add) {
                Ok((id, cron, prompt)) => {
                    if let Err(e) = hadron_lattice::validate_task_id(&id) {
                        return format!("Invalid schedule ID `{id}`: {e}");
                    }
                    if let Err(e) = hadron_lattice::validate_cron(&cron) {
                        return format!("Invalid cron expression `{cron}`: {e}");
                    }
                    let mut reg = match hadron_lattice::ScheduleRegistry::load(repo_root) {
                        Ok(reg) => reg,
                        Err(e) => return format!("Failed to load schedules.json: {e:#}"),
                    };
                    let prompt_body = if prompt.trim().is_empty() {
                        format!("# Scheduled Task: {id}\n\nExecute recurring task `{id}`.")
                    } else {
                        prompt
                    };
                    if let Err(e) = hadron_lattice::ScheduleRegistry::save_task_markdown(repo_root, &id, &prompt_body) {
                        return format!("Failed to write TASK.md for `{id}`: {e:#}");
                    }
                    reg.upsert_job(hadron_lattice::ScheduledJob::new(&id, &id, &id, &cron));
                    match reg.save(repo_root) {
                        Ok(()) => {
                            let freq = hadron_lattice::describe_cron(&cron);
                            format!(
                                "Scheduled task `{id}` saved ({freq}, `{cron}`). Task prompt written to `.hadron/schedules/tasks/{id}/TASK.md`."
                            )
                        }
                        Err(e) => format!("Failed to save schedule `{id}`: {e:#}"),
                    }
                }
                Err(usage) => usage,
            }
        }
        "remove" | "delete" | "rm" => {
            let Some(id) = parts.get(1).copied() else {
                return "Usage: `/schedule remove <id>`".to_string();
            };
            match hadron_lattice::ScheduleRegistry::load(repo_root) {
                Ok(mut reg) => {
                    if reg.remove_job(id).is_some() {
                        match reg.save(repo_root) {
                            Ok(()) => format!("Scheduled task `{id}` removed."),
                            Err(e) => format!("Failed to save schedules: {e:#}"),
                        }
                    } else {
                        format!("Scheduled task `{id}` not found.")
                    }
                }
                Err(e) => format!("Failed to load schedules: {e:#}"),
            }
        }
        "enable" | "disable" => {
            let enable = sub == "enable";
            let Some(id) = parts.get(1).copied() else {
                return format!("Usage: `/schedule {sub} <id>`");
            };
            match hadron_lattice::ScheduleRegistry::load(repo_root) {
                Ok(mut reg) => {
                    if let Some(job) = reg.get_mut(id) {
                        job.enabled = enable;
                        match reg.save(repo_root) {
                            Ok(()) => format!(
                                "Scheduled task `{id}` {}.",
                                if enable { "enabled" } else { "disabled" }
                            ),
                            Err(e) => format!("Failed to save schedule: {e:#}"),
                        }
                    } else {
                        format!("Scheduled task `{id}` not found.")
                    }
                }
                Err(e) => format!("Failed to load schedules: {e:#}"),
            }
        }
        _ => "Usage: `/schedule [list | add <id> <cron> <prompt> | remove <id> | run <id> | skip <id> | enable <id> | disable <id> | settings]`".to_string(),
    }
}

pub(super) fn execute_run_scheduled_job(repo_root: &std::path::Path, id: &str) -> ScheduleActionOutcome {
    let mut reg = match hadron_lattice::ScheduleRegistry::load(repo_root) {
        Ok(r) => r,
        Err(e) => {
            return ScheduleActionOutcome {
                cleared_overdue_id: None,
                message: format!("Failed to load schedules: {e:#}"),
            };
        }
    };
    let Some(job) = reg.get_mut(id) else {
        return ScheduleActionOutcome {
            cleared_overdue_id: None,
            message: format!("Scheduled task `{id}` not found."),
        };
    };
    let prompt = match hadron_lattice::ScheduleRegistry::load_task_markdown(repo_root, &job.task_id) {
        Ok(p) => p,
        Err(e) => {
            return ScheduleActionOutcome {
                cleared_overdue_id: None,
                message: format!("Failed to load prompt for `{id}` (task `{}`): {e:#}", job.task_id),
            };
        }
    };
    let target = if job.target.trim().is_empty() {
        "@orchestrator".to_string()
    } else if job.target.starts_with('@') {
        job.target.clone()
    } else {
        format!("@{}", job.target)
    };
    let task_dir_rel = format!(".hadron/schedules/tasks/{}/", job.task_id);
    let mut body = format!(
        "[Scheduled Task: {} (`{}`)]\nSchedule: `{}` | Task Dir: `{}`\n{} {}",
        job.id,
        job.task_id,
        job.cron,
        task_dir_rel,
        target,
        prompt.trim()
    );
    job.last_run_at = Some(chrono::Utc::now());
    job.overdue_warned_at = None;
    if let Err(e) = reg.save(repo_root) {
        body.push_str(&format!("\n\n_Warning: failed to persist last_run_at: {e:#}_"));
    }
    ScheduleActionOutcome {
        cleared_overdue_id: Some(id.to_string()),
        message: body,
    }
}

pub(super) fn execute_skip_scheduled_job(repo_root: &std::path::Path, id: &str) -> ScheduleActionOutcome {
    let mut reg = match hadron_lattice::ScheduleRegistry::load(repo_root) {
        Ok(r) => r,
        Err(e) => {
            return ScheduleActionOutcome {
                cleared_overdue_id: None,
                message: format!("Failed to load schedules: {e:#}"),
            };
        }
    };
    let Some(job) = reg.get_mut(id) else {
        return ScheduleActionOutcome {
            cleared_overdue_id: None,
            message: format!("Scheduled task `{id}` not found."),
        };
    };
    job.last_skipped_at = Some(chrono::Utc::now());
    job.overdue_warned_at = None;
    let message = match reg.save(repo_root) {
        Ok(()) => format!("Scheduled task `{id}` skipped for current window."),
        Err(e) => format!("Scheduled task `{id}` skipped, but failed to save schedules: {e:#}"),
    };
    ScheduleActionOutcome {
        cleared_overdue_id: Some(id.to_string()),
        message,
    }
}

pub(super) fn read_nucleus_notes_dir(
    dir: &std::path::Path,
    errors: &mut Vec<String>,
) -> std::collections::HashMap<String, String> {
    let mut map = std::collections::HashMap::new();
    let rd = match std::fs::read_dir(dir) {
        Ok(rd) => rd,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return map,
        Err(e) => {
            errors.push(format!("read dir `{}`: {e}", dir.display()));
            return map;
        }
    };
    for entry in rd {
        let entry = match entry {
            Ok(e) => e,
            Err(e) => {
                errors.push(format!("read dir entry in `{}`: {e}", dir.display()));
                continue;
            }
        };
        let path = entry.path();
        if !path.is_file() || path.extension().and_then(|s| s.to_str()) != Some("md") {
            continue;
        }
        let name = entry.file_name().to_string_lossy().to_string();
        match hadron_lattice::json_store::read_bounded_utf8(
            &path,
            crate::workspace_io::MAX_NUCLEUS_DOC_BYTES,
        ) {
            Ok(body) => {
                map.insert(name, body);
            }
            Err(e) => {
                errors.push(format!("read `{}`: {e}", path.display()));
            }
        }
    }
    map
}

/// Bidirectionally merge and persist `.md` notes between `local_notes_dir` and
/// `global_notes_dir` using atomic temp+rename writes, leaving existing files intact.
pub(super) fn sync_nucleus_notes(
    local_notes_dir: &std::path::Path,
    global_notes_dir: &std::path::Path,
) -> NucleusSyncOutcome {
    let mut errors = Vec::new();
    let local_map = read_nucleus_notes_dir(local_notes_dir, &mut errors);
    let global_map = read_nucleus_notes_dir(global_notes_dir, &mut errors);

    let (merged, report) = hadron_lattice::GlobalNucleusSync::merge_notes(&local_map, &global_map);

    let mut written_local = 0usize;
    let mut written_global = 0usize;

    let mut names: Vec<&String> = merged.keys().collect();
    names.sort();

    for name in names {
        let body = &merged[name];
        for (existing, dir, side, written) in [
            (&local_map, local_notes_dir, "local", &mut written_local),
            (&global_map, global_notes_dir, "global", &mut written_global),
        ] {
            if !existing.contains_key(name) {
                let dest = dir.join(name);
                if !dest.exists() {
                    match hadron_lattice::json_store::write_text_atomic(&dest, body) {
                        Ok(()) => *written += 1,
                        Err(e) => errors.push(format!("write {side} `{}`: {e}", dest.display())),
                    }
                }
            }
        }
    }

    NucleusSyncOutcome {
        merged_count: merged.len(),
        new_local: report.new_local,
        new_global: report.new_global,
        written_local,
        written_global,
        errors,
    }
}

pub(super) fn format_nucleus_sync_report(outcome: &NucleusSyncOutcome) -> String {
    let mut out = format!(
        "**Nucleus Global Sync**\n\n\
         - **Merged Note Count**: {}\n\
         - **New Local Notes**: {} ({} written)\n\
         - **New Global Notes**: {} ({} written)\n",
        outcome.merged_count,
        outcome.new_local,
        outcome.written_local,
        outcome.new_global,
        outcome.written_global,
    );
    if !outcome.errors.is_empty() {
        out.push_str(&format!("- **Errors ({})**:\n", outcome.errors.len()));
        for err in &outcome.errors {
            out.push_str(&format!("  - {err}\n"));
        }
    }
    out
}

/// Off-thread workspace file tree & git status scan used by `refresh_file_tree` and
/// post-mutation file-tree operations.
pub(super) fn scan_file_tree_snapshot(
    repo_root: &std::path::Path,
    expanded: &std::collections::HashSet<String>,
) -> (
    Vec<(String, bool)>,
    std::collections::HashMap<String, crate::vcs::GitStatus>,
) {
    let paths = crate::sys::list_workspace_files(repo_root, expanded);
    let statuses = crate::vcs::get_git_statuses(repo_root);
    (paths, statuses)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct BaselineCommandSpec {
    pub(super) program: String,
    pub(super) args: Vec<String>,
    pub(super) current_dir: std::path::PathBuf,
    pub(super) env: Vec<(String, String)>,
    pub(super) wslenv: Option<String>,
    pub(super) low_priority: bool,
}

/// Build the command, arguments, working directory, and environment for `/baseline`.
/// Aligns `--test-threads` and `CARGO_BUILD_JOBS`/`RUST_TEST_THREADS`/`RAYON_NUM_THREADS`
/// with `team.effective_test_max_threads()`, sets `CARGO_INCREMENTAL=0`, forwards all env
/// keys via `WSLENV` on WSL UNC paths, and wraps WSL commands with `nice`/`ionice` when
/// `team.effective_test_low_priority()` is enabled.
pub(super) fn build_baseline_command_spec(
    repo_root: &std::path::Path,
    target_dir: Option<&std::path::Path>,
    team: &Team,
) -> BaselineCommandSpec {
    let mut args = vec!["test".to_string(), "--workspace".to_string()];
    if let Some(threads) = team.effective_test_max_threads() {
        args.push("--".to_string());
        args.push(format!("--test-threads={threads}"));
    }

    let low_priority = team.effective_test_low_priority();
    let mut env = vec![("CARGO_INCREMENTAL".to_string(), "0".to_string())];
    hadron_lattice::sys::apply_team_resource_limits(team, &mut env);
    if let Some(td) = target_dir {
        env.push((
            "CARGO_TARGET_DIR".to_string(),
            td.to_string_lossy().into_owned(),
        ));
    }

    if let Some((distro, linux_cwd)) = hadron_lattice::wsl::parse_wsl_unc_path(repo_root) {
        let (program, wrapped_args) = hadron_lattice::wsl::wrap_wsl_command_with_priority(
            &distro,
            &linux_cwd,
            "cargo",
            &args,
            low_priority,
        );
        let mut keys = Vec::with_capacity(env.len());
        for (k, v) in &mut env {
            *v = hadron_lattice::wsl::translate_arg_for_wsl(&distro, v);
            keys.push(k.as_str());
        }
        let wslenv = hadron_lattice::wsl::wslenv_for_keys(keys);
        BaselineCommandSpec {
            program,
            args: wrapped_args,
            current_dir: std::env::temp_dir(),
            env,
            wslenv: (!wslenv.is_empty()).then_some(wslenv),
            low_priority,
        }
    } else {
        BaselineCommandSpec {
            program: "cargo".to_string(),
            args,
            current_dir: repo_root.to_path_buf(),
            env,
            wslenv: None,
            low_priority,
        }
    }
}

/// Wall-clock deadline for `/baseline` (`cargo test --workspace`) so a hung test
/// suite cannot leave an orphaned subprocess running indefinitely.
const BASELINE_TEST_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(600);

fn run_baseline_command_bounded(
    cmd: std::process::Command,
    deadline: std::time::Duration,
) -> Result<(bool, Option<i32>, String), String> {
    let output = hadron_lattice::sys::process::run_bounded(cmd, deadline, "baseline cargo test")
        .map_err(|e| e.to_string())?;
    Ok((
        output.success(),
        output.code,
        format!(
            "{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        ),
    ))
}

pub(super) fn run_baseline_tests(
    repo_root: &std::path::Path,
    team: &Team,
) -> Result<(bool, Option<i32>, String), String> {
    let target_dir = repo_root.join("target");
    let spec = build_baseline_command_spec(
        repo_root,
        target_dir.is_dir().then_some(target_dir.as_path()),
        team,
    );
    let mut cmd = std::process::Command::new(&spec.program);
    cmd.args(&spec.args).current_dir(&spec.current_dir);
    for (k, v) in &spec.env {
        cmd.env(k, v);
    }
    cmd.env(
        "HADRON_TEST_LOW_PRIORITY",
        if spec.low_priority { "1" } else { "0" },
    );
    if let Some(wslenv) = &spec.wslenv {
        cmd.env("WSLENV", wslenv);
    }
    run_baseline_command_bounded(cmd, BASELINE_TEST_TIMEOUT)
}

/// Format `/baseline` command execution outcome truthfully: spawn errors and non-zero exits
/// without parsed test failures (e.g. compilation/linker errors) report explicit failure
/// instead of false-green `"0 failing tests"`.
pub(super) fn format_baseline_outcome(outcome: Result<(bool, Option<i32>, String), String>) -> String {
    let (success, exit_code, raw_output) = match outcome {
        Ok(v) => v,
        Err(err) => {
            return format!(
                "Baseline Health Snapshot (Standard Model Rule 5):\n- Status: FAILED (could not run `cargo test`: {err})"
            );
        }
    };

    let output_str = hadron_lattice::wsl::strip_wsl_noise(&raw_output);
    let snapshot =
        hadron_gatekeeper::baseline::BaselineHealthSnapshotter::create_snapshot(&output_str, vec![]);
    let known_count = snapshot.known_failing_tests.len();

    if success && known_count == 0 {
        return format!(
            "Baseline Health Snapshot (Standard Model Rule 5):\n- Timestamp: {}\n- Known failing tests: 0\n- Known warnings: {}\nWorkspace baseline verified: 0 failing tests.",
            snapshot.timestamp,
            snapshot.known_warnings.len(),
        );
    }

    if !success && known_count == 0 {
        let exit_label = exit_code
            .map(|c| c.to_string())
            .unwrap_or_else(|| "signal".to_string());
        let mut diag: Vec<&str> = output_str
            .lines()
            .map(str::trim)
            .filter(|l| {
                l.starts_with("error")
                    || l.contains("error[")
                    || l.starts_with("fatal:")
                    || l.starts_with("thread ")
            })
            .take(5)
            .collect();
        if diag.is_empty() {
            let tail: Vec<&str> = output_str
                .lines()
                .map(str::trim)
                .filter(|l| !l.is_empty())
                .rev()
                .take(5)
                .collect();
            diag = tail.into_iter().rev().collect();
        }
        let detail = if diag.is_empty() {
            String::new()
        } else {
            format!("\n```\n{}\n```", diag.join("\n"))
        };
        return format!(
            "Baseline Health Snapshot (Standard Model Rule 5):\n- Timestamp: {}\n- Exit code: {}\n- Known failing tests: 0\n- Known warnings: {}\nWorkspace baseline FAILED (exit {}): `cargo test` exited non-zero (build/compile/runtime error).{}",
            snapshot.timestamp,
            exit_label,
            snapshot.known_warnings.len(),
            exit_label,
            detail,
        );
    }

    let exit_line = if success {
        String::new()
    } else {
        let code = exit_code
            .map(|c| c.to_string())
            .unwrap_or_else(|| "signal".to_string());
        format!("\n- Exit code: {code}")
    };
    format!(
        "Baseline Health Snapshot (Standard Model Rule 5):\n- Timestamp: {}{}\n- Known failing tests: {}\n- Known warnings: {}\nWorkspace baseline contains pre-existing failures; inspect before starting.",
        snapshot.timestamp,
        exit_line,
        known_count,
        snapshot.known_warnings.len(),
    )
}

/// Validates the `/nucleus note <slug>` argument before invoking `read_nucleus_lesson`
/// (defence in depth alongside `NucleusStore::read_note`).
pub(super) fn read_nucleus_note_for_command(repo_root: &std::path::Path, slug: &str) -> String {
    let valid_slug = match hadron_lattice::promoter::validate_nucleus_slug(slug) {
        Ok(s) => s,
        Err(e) => return format!("Nucleus note `{slug}` could not be read: {e}"),
    };
    match block_on_shared_tokio(hadron_gluon::engine::nucleus::read_nucleus_lesson(
        repo_root,
        valid_slug,
    )) {
        Ok(Ok(content)) => content,
        Ok(Err(e)) => format!("Nucleus note `{valid_slug}` could not be read: {e}"),
        Err(e) => format!("Nucleus note `{valid_slug}` could not be read: {e}"),
    }
}

/// Validates a `/radar` target quark ID via SSOT `validate_quark_id` before resolving
/// its worktree directory under `.hadron/trees/`.
pub(super) fn resolve_radar_check_path(
    repo_root: &std::path::Path,
    quark_id: &str,
) -> Result<std::path::PathBuf, String> {
    let qid = hadron_lattice::QuarkId::new(quark_id);
    hadron_gluon::adapter::registry::validate_quark_id(&qid)
        .map_err(|e| format!("invalid quark id `{quark_id}`: {e}"))?;
    let wt_path = hadron_gluon::worktree::trees_dir(repo_root).join(qid.as_str());
    if wt_path.exists() {
        Ok(wt_path)
    } else {
        Ok(repo_root.to_path_buf())
    }
}

/// Validates `base` via `hadron_gatekeeper::is_safe_git_ref` before running
/// `git diff <base>...HEAD --` for `/radar`.
pub(super) fn collect_drift_diff_for_radar(
    check_path: &std::path::Path,
    base: &str,
) -> Result<String, String> {
    if !hadron_gatekeeper::is_safe_git_ref(base) {
        return Err(format!("refusing to run git diff against unsafe base git ref `{base}`"));
    }
    let mut cmd = hadron_lattice::wsl::git_command(check_path);
    cmd.args(["diff", &format!("{base}...HEAD"), "--"]);
    let out = hadron_forge::exec::run_bounded(
        cmd,
        std::time::Duration::from_secs(15),
        "radar-git-diff",
    )
    .map_err(|e| format!("failed to run git diff against `{base}`: {e}"))?;
    if !out.success() {
        let stderr = out.stderr_lossy().trim().to_string();
        return Err(format!(
            "git diff `{base}...HEAD` failed ({}): {}",
            out.code
                .map(|c| format!("exit {c}"))
                .unwrap_or_else(|| if out.timed_out { "timed out".to_string() } else { "terminated".to_string() }),
            if stderr.is_empty() { "no stderr" } else { &stderr }
        ));
    }
    Ok(String::from_utf8_lossy(&out.stdout).to_string())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ClearMode {
    Full,
    Soft,
    KeepContext,
}

pub(super) fn parse_clear_mode(args: &str) -> Result<ClearMode, String> {
    match args.trim() {
        "" => Ok(ClearMode::Full),
        "--soft" => Ok(ClearMode::Soft),
        "--keep-context" => Ok(ClearMode::KeepContext),
        other => Err(format!(
            "Unknown `/clear` flag `{other}`. Supported: `/clear`, `/clear --soft`, `/clear --keep-context`."
        )),
    }
}

pub(super) fn format_nucleus_search_hit(slug: &str, desc: &str, score: f32) -> String {
    format!("- [{slug}](notes/{slug}.md) — `{desc}` (score: {score:.1})\n")
}

/// Parse `git log --numstat --pretty=format:HADRON_COMMIT%x09%h%x09%an%x09%s` output
/// into `(hash, subject, files_changed, author)` tuples.
pub(super) fn parse_timelapse_git_log(raw: &str) -> Vec<(String, String, usize, String)> {
    let mut entries: Vec<(String, String, usize, String)> = Vec::new();
    for line in raw.lines() {
        if let Some(rest) = line.strip_prefix("HADRON_COMMIT\t") {
            let mut parts = rest.splitn(3, '\t');
            let hash = parts.next().unwrap_or("").trim();
            let author = parts.next().unwrap_or("").trim();
            let subject = parts.next().unwrap_or("").trim();
            if !hash.is_empty() {
                let author_label = if author.is_empty() {
                    "unknown".to_string()
                } else {
                    author.to_string()
                };
                entries.push((hash.to_string(), subject.to_string(), 0, author_label));
            }
        } else if !line.trim().is_empty() && line.contains('\t') {
            if let Some(last) = entries.last_mut() {
                last.2 += 1;
            }
        }
    }
    entries
}

#[cfg(test)]
mod slash_command_audit_tests {
    use super::*;
    use crate::app::actions::{is_fast_rejected_command, resolve_skill_command_trigger};

    #[test]
    fn parse_clear_mode_rejects_unknown_flags() {
        assert_eq!(parse_clear_mode(""), Ok(ClearMode::Full));
        assert_eq!(parse_clear_mode("  --soft "), Ok(ClearMode::Soft));
        assert_eq!(parse_clear_mode("--keep-context"), Ok(ClearMode::KeepContext));
        let err = parse_clear_mode("--help").unwrap_err();
        assert!(err.contains("Unknown `/clear` flag `--help`"), "err: {err}");
        assert!(parse_clear_mode("--hard").is_err());
    }

    #[test]
    fn format_nucleus_search_hit_includes_note_markdown_link() {
        let line = format_nucleus_search_hit("my-lesson", "short desc", 5.5);
        assert_eq!(line, "- [my-lesson](notes/my-lesson.md) — `short desc` (score: 5.5)\n");
    }

    #[test]
    fn parse_timelapse_git_log_extracts_real_file_counts_and_authors() {
        let sample = "\
HADRON_COMMIT\tabc1234\tAlice\tfix(chamber): align palette
10\t2\tcrates/hadron-chamber/src/app/render/stats.rs
4\t1\tcrates/hadron-chamber/src/app/render/git.rs

HADRON_COMMIT\tdef5678\tBob\tchore: empty commit
";
        let parsed = parse_timelapse_git_log(sample);
        assert_eq!(parsed.len(), 2);
        assert_eq!(
            parsed[0],
            (
                "abc1234".to_string(),
                "fix(chamber): align palette".to_string(),
                2,
                "Alice".to_string()
            )
        );
        assert_eq!(
            parsed[1],
            (
                "def5678".to_string(),
                "chore: empty commit".to_string(),
                0,
                "Bob".to_string()
            )
        );
    }

    #[test]
    fn skill_command_fast_rejects_paths_and_resolves_cached_corpus_without_disk_io() {
        assert!(is_fast_rejected_command(""));
        assert!(is_fast_rejected_command("foo/bar"));
        assert!(is_fast_rejected_command("crates/hadron-chamber/src/lib.rs"));
        assert!(is_fast_rejected_command(r"foo\bar"));
        assert!(!is_fast_rejected_command("brainstorm"));

        let corpus = vec![hadron_gluon::skills::ResolvedSkill {
            id: "my-cached-skill".to_string(),
            triggers: vec!["cached trigger phrase".to_string()],
            body: String::new(),
            description: None,
            tools: Vec::new(),
            min_mode: hadron_lattice::Mode::Ask,
        }];
        let cached_ids = vec!["my-cached-skill".to_string()];

        assert_eq!(
            resolve_skill_command_trigger("foo/bar", &corpus, &cached_ids),
            None
        );
        assert_eq!(
            resolve_skill_command_trigger("my-cached-skill", &corpus, &cached_ids),
            Some((
                "my-cached-skill".to_string(),
                "cached trigger phrase".to_string()
            ))
        );
        assert_eq!(
            resolve_skill_command_trigger("brainstorm", &corpus, &cached_ids)
                .map(|(id, _)| id),
            Some("brainstorming".to_string())
        );
        assert_eq!(
            resolve_skill_command_trigger("nonexistent", &corpus, &cached_ids),
            None
        );
    }

    #[test]
    fn execute_rules_command_round_trip_and_fail_closed_corrupt() {
        let tmp = tempfile::tempdir().unwrap();
        let (list_empty, _) = execute_rules_command(tmp.path(), "list");
        assert!(list_empty.contains("No custom rules configured"));

        let (preset_msg, preset_file) = execute_rules_command(tmp.path(), "preset typescript");
        assert!(preset_msg.contains("Applied `typescript` preset"));
        assert!(preset_file.is_some());

        let (add_msg, _) = execute_rules_command(
            tmp.path(),
            "add no-alert --block --glob src/**/*.ts alert\\( -- Do not use alert()",
        );
        assert!(add_msg.contains("Added gate rule `no-alert`"));

        // Duplicate ID rejected cleanly.
        let (dup_msg, dup_file) = execute_rules_command(tmp.path(), "add no-alert alert\\(");
        assert!(dup_msg.contains("already exists"));
        assert!(dup_file.is_none());

        // Live test catches blocking rule.
        let (test_hit, _) = execute_rules_command(tmp.path(), "test src/ui.ts alert('boom')");
        assert!(test_hit.contains("[BLOCK]"));
        assert!(test_hit.contains("no-alert"));

        // Disable rule -> live test passes.
        let (dis_msg, _) = execute_rules_command(tmp.path(), "disable no-alert");
        assert!(dis_msg.contains("Disabled gate rule `no-alert`"));
        let (test_pass, _) = execute_rules_command(tmp.path(), "test src/ui.ts alert('boom')");
        assert!(test_pass.contains("PASS"));

        // Re-enable and remove.
        let (en_msg, _) = execute_rules_command(tmp.path(), "enable no-alert");
        assert!(en_msg.contains("Enabled gate rule `no-alert`"));
        let (rm_msg, _) = execute_rules_command(tmp.path(), "remove no-alert");
        assert!(rm_msg.contains("Removed gate rule `no-alert`"));

        // Corrupt rules.json fails closed.
        let rules_path = hadron_lattice::gate_rules::rules_file_path(tmp.path());
        std::fs::write(&rules_path, "{ not valid json").unwrap();
        let (err_msg, err_file) = execute_rules_command(tmp.path(), "list");
        assert!(err_msg.contains("Failed to load `.hadron/rules.json`"));
        assert!(err_file.is_none());
    }

    #[test]
    fn save_lane_blocks_stale_scans_mid_save_and_serializes_concurrent_rules_commands() {
        let lane = SaveLane::new();

        // Scan started before an optimistic save must be rejected both during and after save.
        let scan_before = lane.snapshot_epoch();
        let (gen1, guard1) = lane.begin_optimistic_save();
        assert!(!lane.should_apply_snapshot(scan_before));
        let scan_during = lane.snapshot_epoch();
        assert!(!lane.should_apply_snapshot(scan_during));
        drop(guard1);
        assert!(!lane.should_apply_snapshot(scan_before));
        assert!(!lane.should_apply_snapshot(scan_during));
        let scan_after = lane.snapshot_epoch();
        assert!(lane.should_apply_snapshot(scan_after));

        // Concurrent `/rules` commands serialize under write_lock and preserve every edit,
        // while superseding an older queued snapshot generation (`gen1`).
        let tmp = tempfile::tempdir().unwrap();
        let root = std::sync::Arc::new(tmp.path().to_path_buf());
        let shared_lane = std::sync::Arc::new(SaveLane::new());
        let stale_gen = shared_lane.next_generation();

        let mut handles = Vec::new();
        for idx in 0..4 {
            let root_cl = std::sync::Arc::clone(&root);
            let lane_cl = std::sync::Arc::clone(&shared_lane);
            handles.push(std::thread::spawn(move || {
                execute_rules_command_with_lane(
                    &root_cl,
                    &format!("add rule-{idx} pattern_{idx}"),
                    &lane_cl,
                )
            }));
        }
        for h in handles {
            let (msg, updated) = h.join().unwrap();
            assert!(msg.contains("Added gate rule"), "unexpected msg: {msg}");
            assert!(updated.is_some());
        }

        // The older snapshot save (`stale_gen`) is skipped cleanly rather than clobbering disk.
        let wrote_stale = shared_lane
            .save_if_latest(stale_gen, || Ok(()))
            .unwrap();
        assert!(!wrote_stale);
        assert!(gen1 > 0);

        let final_rules = hadron_lattice::gate_rules::load_project_rules(&root).unwrap();
        assert_eq!(final_rules.rules.len(), 4);
        for idx in 0..4 {
            assert!(
                final_rules.rules.iter().any(|r| r.id == format!("rule-{idx}")),
                "missing rule-{idx} in {:?}",
                final_rules.rules
            );
        }
    }

    #[test]
    fn run_baseline_command_bounded_kills_hung_subprocess_and_formats_failure() {
        #[cfg(unix)]
        let mut cmd = {
            let mut c = std::process::Command::new("sh");
            c.args(["-c", "sleep 5"]);
            c
        };
        #[cfg(windows)]
        let mut cmd = {
            let mut c = std::process::Command::new("cmd");
            c.args(["/C", "ping -n 6 127.0.0.1 >nul"]);
            c
        };
        cmd.current_dir(std::env::temp_dir());

        let outcome = run_baseline_command_bounded(cmd, std::time::Duration::from_millis(500));
        let (success, code, raw) = outcome.clone().expect("timeout returns Ok((false, None, ...))");
        assert!(!success, "timed out baseline command must not succeed");
        assert_eq!(code, None, "killed baseline command must report None exit code");
        assert!(
            raw.contains("timed out"),
            "timeout stderr must explain the kill, got: {raw}"
        );

        let formatted = format_baseline_outcome(outcome);
        assert!(
            formatted.contains("Workspace baseline FAILED (exit signal)"),
            "formatted output must report failure, got: {formatted}"
        );
        assert!(
            formatted.contains("timed out"),
            "formatted diagnostic should surface timeout reason, got: {formatted}"
        );
    }

    #[test]
    fn add_skill_to_repo_rejects_oversized_source_file() {
        let dir = tempfile::tempdir().expect("tempdir");
        let big_skill = dir.path().join("huge-skill.md");
        let oversized = vec![b'a'; crate::sys::MAX_WORKSPACE_FILE_BYTES + 1];
        std::fs::write(&big_skill, &oversized).expect("write oversized skill");

        let err = add_skill_to_repo(
            dir.path(),
            crate::text::AddSkillSource::Path("huge-skill.md".to_string()),
        )
        .expect_err("oversized /add-skill source must be rejected");
        assert!(
            err.contains("exceeds") && err.contains("byte limit"),
            "error should report byte cap, got: {err}"
        );
        assert!(
            !dir.path().join(".hadron/skills/huge-skill.md").exists(),
            "rejected oversized skill must not be written into .hadron/skills"
        );
    }
}

