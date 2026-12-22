use hadron_lattice::{prompt_cost::PromptBreakdown, Actor, Flavor, Kind, Mode, Projection, QuarkCard, QuarkId};

/// The fixed directive header every prompt opens with — a `const` rather than an
/// inline literal so [`measure`] can report its exact size without drifting from
/// what [`build`] actually writes (rule 3: one definition, one place).
const CRITICAL_DIRECTIVE_HEADER: &str =
    "# CRITICAL DIRECTIVE: FOLLOW THE STANDARD MODEL AND ITS SKILLS\n\
     You are a quark in the hadron chamber. You MUST obey the Standard Model invariants \
     below and follow the skills they hand you — the procedures for planning, executing, \
     debugging, and reviewing work. These are built in to this prompt; do not rely on any \
     tooling of your own. Do NOT ignore the invariants under any circumstances.\n\n";

/// How a peer is NAMED to a quark: its display name when it has one, else its raw
/// id. Quarks addressed each other by raw id (`@acp-claude`) because the prompt only
/// ever showed ids; naming peers by display name here makes them write `@GoogleGirl`
/// instead. Safe because the router resolves a display-name mention back to the seat
/// (`match_longest_mention` tries id AND display_name), so nothing stops resolving.
pub(crate) fn display_for(roster: &[QuarkCard], id: &QuarkId) -> String {
    roster
        .iter()
        .find(|c| &c.id == id)
        .and_then(|c| {
            c.display_name
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
        })
        .unwrap_or_else(|| id.as_str().to_string())
}

/// What the quark can actually do this turn, given its resolved permission mode.
/// The mode sets the CLI posture, but the *model* only narrates honestly if it is
/// told its constraints — otherwise a read-only turn confidently reports commits
/// and passing tests it never ran (observed live). This text keeps the narration
/// tied to reality.
fn mode_guidance(mode: Mode) -> &'static str {
    match mode {
        Mode::Ask => "**Ask (read-only) — you CANNOT edit files, run shell commands, or commit \
            this turn.** Propose what you would do and how. Do NOT claim to have made changes, \
            commits, or test runs — you have no way to perform them right now.",
        Mode::Write => "**Write — you may edit files, but you CANNOT run shell commands** (no \
            builds, tests, git, or other commands). Do not claim command output, test results, \
            or commits you cannot produce.",
        Mode::Auto => "**Auto — you may edit files; ungated shell commands are not available** \
            this turn. Do not claim results of commands you could not run.",
        Mode::Bypass => "**Bypass — full tool access** (edits and shell commands). Report only \
            what you actually ran and observed.",
    }
}

/// Compact build stamp for `# Who you are`, e.g. `hadron-gluon v0.33.56 @ 58fd446e`.
pub fn daemon_build_stamp() -> String {
    let ver = env!("CARGO_PKG_VERSION");
    match option_env!("HADRON_GLUON_BUILD_SHA").filter(|s| !s.is_empty() && *s != "unknown") {
        Some(sha) => format!("hadron-gluon v{ver} @ {sha}"),
        None => format!("hadron-gluon v{ver}"),
    }
}

/// Number of trailing `Kind::Message` events in `# Recent field` always kept verbatim
/// so an active repair turn never loses the live failure output it is fixing.
const RECENT_FIELD_VERBATIM_TAIL: usize = 2;

/// Minimum byte length before an older `Actor::Gluon` merge-gate failure dump is collapsed.
const HISTORICAL_GATE_DUMP_MIN_BYTES: usize = 600;

/// Collapse verbose historical `Actor::Gluon` merge-gate failure dumps in `# Recent field`
/// to their concise headline + panic / `test result:` / fault-point summary so old multi-KB
/// raw cargo logs do not bloat every subsequent prompt.
pub(crate) fn compact_historical_field_body<'a>(
    from: &Actor,
    body: &'a str,
    is_recent_tail: bool,
) -> std::borrow::Cow<'a, str> {
    if is_recent_tail || *from != Actor::Gluon || body.len() <= HISTORICAL_GATE_DUMP_MIN_BYTES {
        return std::borrow::Cow::Borrowed(body);
    }
    let is_gate_dump = (body.contains("merge of `") && body.contains("blocked:"))
        || body.contains("test result: FAILED")
        || body.contains("### Remediation Guidance")
        || body.contains("### Test Failure Minimizer");
    if !is_gate_dump {
        return std::borrow::Cow::Borrowed(body);
    }

    let mut summary_lines: Vec<String> = Vec::new();
    if let Some(first) = body.lines().find(|l| !l.trim().is_empty()) {
        let trimmed = first.trim();
        let headline = if trimmed.len() > 240 {
            let mut end = 240;
            while end > 0 && !trimmed.is_char_boundary(end) {
                end -= 1;
            }
            format!("{}…", &trimmed[..end])
        } else {
            trimmed.to_string()
        };
        summary_lines.push(headline);
    }

    let mut faults: Vec<String> = Vec::new();
    let mut test_results: Vec<String> = Vec::new();
    for line in body.lines() {
        let t = line.trim();
        if t.is_empty() {
            continue;
        }
        if t.starts_with("test result: FAILED") {
            if test_results.len() < 3 && !test_results.iter().any(|x| x == t) {
                test_results.push(t.to_string());
            }
        } else if (t.contains("panicked at ")
            || t.starts_with("error[E")
            || t.starts_with("error: test failed"))
            && faults.len() < 3
            && !faults.iter().any(|x| x == t)
        {
            faults.push(t.to_string());
        }
    }

    for f in faults {
        summary_lines.push(format!("  - {f}"));
    }
    for r in test_results {
        summary_lines.push(format!("  - {r}"));
    }

    let compact = format!(
        "{}\n  _(historical gate log collapsed — {} bytes omitted)_",
        summary_lines.join("\n"),
        body.len()
    );
    if compact.len() < body.len() {
        std::borrow::Cow::Owned(compact)
    } else {
        std::borrow::Cow::Borrowed(body)
    }
}

/// Append a structured [`hadron_lattice::Event::receipt`] line when projecting a message
/// into `# Your task` or `# Recent field` so quarks (especially `@orchestrator`) see
/// machine-verified branch/commit/gate metadata while `Kind::Message.body` stays clean
/// in `field.jsonl` for the Chamber badge UI (SSOT — Rule 3).
pub(crate) fn append_structured_receipt<'a>(
    body: &'a str,
    receipt: Option<&hadron_lattice::WorkerReceipt>,
) -> std::borrow::Cow<'a, str> {
    match receipt
        .map(hadron_lattice::WorkerReceipt::to_display_line)
        .filter(|r| !r.is_empty())
    {
        Some(r) if !body.contains("[Engine Receipt]") => {
            std::borrow::Cow::Owned(format!("{body}\n[Engine Receipt] {r}"))
        }
        _ => std::borrow::Cow::Borrowed(body),
    }
}

/// Render all `Kind::Message` events in `field_window` using the exact compaction rule
/// shared by [`build_dynamic_suffix`] and [`field_window_cost`] (SSOT — Rule 3).
fn render_field_window_lines(
    field_window: &[hadron_lattice::Event],
    roster: &[QuarkCard],
) -> Vec<String> {
    let reactions_by_target = hadron_lattice::reactions::fold_reactions(field_window);
    let msg_indices: Vec<usize> = field_window
        .iter()
        .enumerate()
        .filter_map(|(i, e)| matches!(e.kind, Kind::Message { .. }).then_some(i))
        .collect();
    let tail_cutoff = msg_indices.len().saturating_sub(RECENT_FIELD_VERBATIM_TAIL);
    let mut lines = Vec::with_capacity(msg_indices.len());
    for (msg_pos, ev_idx) in msg_indices.into_iter().enumerate() {
        let e = &field_window[ev_idx];
        if let Kind::Message { body } = &e.kind {
            let is_recent_tail = msg_pos >= tail_cutoff;
            let compacted = compact_historical_field_body(&e.from, body, is_recent_tail);
            let with_receipt = append_structured_receipt(&compacted, e.receipt.as_ref());
            let with_reactions = match reactions_by_target
                .get(&e.id)
                .and_then(|chips| hadron_lattice::reactions::format_inline_reactions(chips))
            {
                Some(suffix) => std::borrow::Cow::Owned(format!("{with_receipt} {suffix}")),
                None => with_receipt,
            };
            lines.push(render_event_line(&e.from, &e.to, &with_reactions, roster));
        }
    }
    lines
}

/// Render one field event as a Markdown transcript line: `**from → to:** body`.
/// Quark endpoints are named by display name (via `roster`) when they have one.
fn render_event_line(
    from: &Actor,
    to: &Option<QuarkId>,
    body: &str,
    roster: &[QuarkCard],
) -> String {
    let from_s = match from {
        Actor::Human => "human".to_string(),
        Actor::Gluon => "gluon".to_string(),
        Actor::Quark(q) => display_for(roster, q),
    };
    match to {
        Some(t) => format!("**{from_s} → {}:** {body}", display_for(roster, t)),
        None => format!("**{from_s}:** {body}"),
    }
}



/// Frame a task interrupted mid-turn together with the message that
/// interrupted it, for use as a [`Projection::task`] — ADDS work, does not
/// replace it (`.hadron/docs/plans/2026-08-02-fonts-tools-orchestrator.md`,
/// Task 3). Before this, a re-dispatch after a graceful cancel carried only
/// the interrupting message; the interrupted task was grounded (so
/// `driver_for` never re-surfaces it) and silently dropped, even though the
/// WIP it produced is already snapshot-committed on the quark's own branch
/// (`engine/run.rs`'s interrupt arm) and so is real work to finish, not a
/// fiction to resume.
pub fn frame_interrupted_resumption(interrupted_task: &str, new_message: &str) -> String {
    format!(
        "You were interrupted partway through the task below because a higher-priority \
         message arrived — your work up to that point is already committed as a WIP \
         snapshot on this branch. **Handle the new message FIRST**, then ensure the \
         interrupted task is not lost:\n\
         - If the new message is a quick question or status check while the interrupted \
           task still has multi-step work remaining, answer the new message immediately \
           and re-queue the remaining work by placing `@self <remaining interrupted task>` \
           at the start of its own line in your reply.\n\
         - If the new message steers, adjusts, or can be completed together with the \
           interrupted task right now, **do both** in this turn — the new message ADDS \
           to your work, it does not replace it.\n\n\
         ## New message\n{new_message}\n\n\
         ## Interrupted task\n{interrupted_task}"
    )
}

/// Frame a task whose previous attempt timed out or crashed unexpectedly after
/// best-effort worktree checkpointing and session reset, so the resumed quark
/// inspects its branch state (`git status` / `git log`) and avoids repeating
/// blocking long waits (such as `gh run watch`).
pub fn frame_error_recovery_resumption(
    original_task: &str,
    err_summary: &str,
    attempt: usize,
    max_attempts: usize,
    is_timeout: bool,
) -> String {
    let reason_label = if is_timeout {
        "timed out"
    } else {
        "failed unexpectedly"
    };
    let clipped_err = hadron_lattice::session_title::truncate_title(err_summary, 800);
    format!(
        "Your previous attempt on this assignment {reason_label} (recovery attempt \
         {attempt}/{max_attempts}). Your session was reset and any dirty worktree \
         changes from that attempt were checkpointed as a WIP commit on this branch.\n\
         - Inspect `git status` and `git log -n 5` first so you build on already-committed \
           progress instead of repeating finished work.\n\
         - Do NOT repeat long-running blocking waits (for example `gh run watch`, long \
           `sleep` loops, or unbounded background polling); use non-blocking status checks \
           such as `gh run list` / `gh run view` instead.\n\
         - Complete the original task below and report your outcome.\n\n\
         ## Previous attempt failure\n{clipped_err}\n\n\
         ## Original task\n{original_task}"
    )
}

/// Description of available forge tools.
pub(crate) const AVAILABLE_FORGE_TOOLS_DESCRIPTION: &str =
    "# Available Hadron Forge Tools\n\
     The `hadron-forge-mcp` suite provides tools across inspect, edit, execution, code intelligence, verification, browser/UI, nucleus, and swarm coordination:\n\
     - **Inspect, Git & Edit**: `hadron_forge_read_file`, `hadron_forge_list_dir`, `hadron_forge_grep`, `hadron_forge_edit`, `hadron_forge_replace`, `hadron_forge_batch_edit`, `hadron_forge_write_file`, `hadron_forge_create_file`, `hadron_forge_delete_file`, `hadron_forge_read_blocks`, `hadron_forge_ast_rewrite`, `hadron_forge_tree_checkpoint`, `hadron_forge_git_diff`, `hadron_forge_git_log`\n\
     - **Exec, PTY & Profiling**: `hadron_forge_exec` (returns verifiable `[ev-N]` evidence IDs), `hadron_forge_evidence_list`, `hadron_forge_pty_start`, `hadron_forge_pty_write`, `hadron_forge_pty_read`, `hadron_forge_pty_resize`, `hadron_forge_pty_kill`, `hadron_forge_pty_list`, `hadron_forge_process_start`, `hadron_forge_process_logs`, `hadron_forge_process_list`, `hadron_forge_process_send_stdin`, `hadron_forge_process_kill`, `hadron_forge_flamegraph`, `hadron_forge_profile_runner`, `hadron_forge_binary_bloat`, `hadron_forge_benchmark_guard`\n\
     - **Code Intelligence**: `hadron_forge_diagnostics`, `hadron_forge_cargo_tree`, `hadron_forge_symbol_find_callers` (Tier-2 LSP + AST fallback), `hadron_forge_symbol_references`, `hadron_forge_symbol_hierarchy`, `hadron_forge_symbol_document_outline`, `hadron_forge_symbol_definition`, `hadron_forge_lsp_query`, `hadron_forge_ast_slice`, `hadron_forge_semantic_search`, `hadron_forge_semantic_index_status`, `hadron_forge_trace_slicer`, `hadron_forge_blast_radius`\n\
     - **Testing & Verification**: `hadron_forge_audit_diff` (zero-cargo RedTeam/InvariantLinter/ProjectRules diff audit), `hadron_forge_preflight_gate`, `hadron_forge_acceptance_gate`, `hadron_forge_gate_baseline`, `hadron_forge_git_bisect`, `hadron_forge_mock_start`, `hadron_forge_mock_route_add`, `hadron_forge_mock_requests_list`, `hadron_forge_mock_assert`, `hadron_forge_mock_stop`, `hadron_forge_mock_list`, `hadron_forge_security_audit`, `hadron_forge_secret_vault`, `hadron_forge_service_watchdog`, `hadron_forge_vcr`\n\
     - **Preview & Screenshots**: `hadron_forge_screenshot_list`, `hadron_forge_screenshot_prune`, `hadron_forge_preview_launch`\n\
     - **Nucleus & Swarm**: `hadron_forge_artifact_publish`, `hadron_forge_artifact_read`, `hadron_forge_artifact_list`, `hadron_forge_artifact_delete`, `hadron_forge_query_nucleus`, `hadron_forge_nucleus_distill_lesson`, `hadron_forge_nucleus_promote`, `hadron_forge_nucleus_semantic_search`, `hadron_forge_nucleus_lint`, `hadron_forge_nucleus_graph`, `hadron_forge_invariant_synthesize`, `hadron_forge_research_write`, `hadron_forge_research_list`, `hadron_forge_research_read`, `hadron_forge_scratch_write`, `hadron_forge_scratch_read`, `hadron_forge_scratch_list`, `hadron_forge_notebook_write`, `hadron_forge_notebook_read`, `hadron_forge_react`, `hadron_forge_clip_put`, `hadron_forge_clip_get`, `hadron_forge_clip_list`, `hadron_forge_clip_delete`, `hadron_forge_clip_clear`, `hadron_forge_peer_inspect`, `hadron_forge_peers_detect_conflicts`, `hadron_forge_peers_acquire_lease`, `hadron_forge_peers_release_lease`, `hadron_forge_peers_list_leases`, `hadron_forge_topology_graph`, `hadron_forge_task_scheduler`, `hadron_forge_release_sync`, `hadron_forge_spec_compile`, `hadron_forge_sqlite_query`, `hadron_forge_sqlite_schema`, `hadron_forge_sqlite_migrate`, `hadron_forge_sqlite_export`, `hadron_forge_scaffold`\n\n";

/// Part A: Immutable, cache-stable prefix consisting of invariants, instructions, and tools.
///
/// Nothing here may depend on the task, the field, the diff, or the permission mode:
/// those change every turn, and one changed byte here invalidates the provider's prompt
/// cache for everything after it. The turn's authority therefore opens the dynamic
/// suffix instead ([`authority_section`]).
pub fn build_cache_stable_prefix(projection: &Projection) -> String {
    let mut p = String::new();

    // 1. Critical directive header
    p.push_str(CRITICAL_DIRECTIVE_HEADER);

    // 2. Working Protocol (Invariants)
    if !projection.invariants.trim().is_empty() {
        p.push_str("# Working protocol (Invariants)\n");
        p.push_str(projection.invariants.trim());
        p.push_str("\n\n");
    }

    // 3. Available Hadron Forge Tools (gated on has_forge_tools)
    if projection.has_forge_tools {
        p.push_str(AVAILABLE_FORGE_TOOLS_DESCRIPTION);
    }

    // 4. Nucleus Digest
    if !projection.nucleus_digest.trim().is_empty() {
        p.push_str("# Project knowledge (nucleus) — index only, open `.hadron/nucleus/features.md` before touching a feature\n");
        p.push_str(projection.nucleus_digest.trim());
        p.push_str("\n\n");
    }

    // 5. Response Format & Output Strictness (static core)
    p.push_str("# Response Format & Output Strictness\n");
    p.push_str(
        "**Be short.** Lead with the outcome, keep evidence to command + result, and cut \
         preambles, restatements, and summaries-of-summaries (Standard Model Rule 11). Be \
         truthful: report only what you ran and observed, clearly separating proposals from \
         completed actions. Never state completed work — commits, passing tests, or edits — \
         that you did not perform.\n\n",
    );

    p
}

/// Strip the static cache-stable prefix sections (`invariants`,
/// `has_forge_tools`, `nucleus_digest`, and `nucleus_index`) from a projection bound
/// for a resumed resident conversation that already received them on turn 1.
pub fn without_static_prefix(mut projection: Projection) -> Projection {
    projection.invariants.clear();
    projection.has_forge_tools = false;
    projection.nucleus_digest.clear();
    projection.nucleus_index.clear();
    projection.nucleus_index_path = std::path::PathBuf::new();
    projection
}

/// Translate a Windows WSL UNC path (`\\wsl.localhost\<distro>\...` or `\\wsl$\<distro>\...`)
/// into its native Linux path (`/home/...`) for a quark executing inside WSL.
/// Non-WSL paths are returned unchanged.
pub fn display_path_for_wsl(path: &std::path::Path) -> std::path::PathBuf {
    match hadron_lattice::wsl::parse_wsl_unc_path(path) {
        Some((_, linux_path)) => linux_path,
        None => path.to_path_buf(),
    }
}

/// Rewrite path fields on a [`Projection`] (`cwd`, `nucleus_index_path`, `nucleus_notes_dir`)
/// from Windows WSL UNC form to Linux paths when the quark runs inside WSL.
pub fn normalize_projection_paths_for_wsl(projection: &mut Projection) {
    projection.cwd = display_path_for_wsl(&projection.cwd);
    projection.nucleus_index_path = display_path_for_wsl(&projection.nucleus_index_path);
    projection.nucleus_notes_dir = display_path_for_wsl(&projection.nucleus_notes_dir);
}

/// Format active modified/ahead files across sibling worktrees as a concise Markdown block.
/// Returns `None` when no sibling worktree has touched files.
pub fn format_peer_worktree_activity(
    peers: &[(String, Vec<String>)],
    roster: &[QuarkCard],
) -> Option<String> {
    let lines: Vec<String> = peers
        .iter()
        .filter(|(_, files)| !files.is_empty())
        .map(|(peer_id, files)| {
            let name = display_for(roster, &QuarkId::new(peer_id));
            format!("- **@{name}** touching: {}", files.join(", "))
        })
        .collect();
    if lines.is_empty() {
        return None;
    }
    Some(format!(
        "# Peer Worktree Activity\n\
         Sibling worktrees currently have active edits on these paths (avoid overlapping edits where possible):\n\
         {}\n\n",
        lines.join("\n")
    ))
}

/// How a worker works and whom it talks to — stated once per prompt.
pub(crate) const WORKER_HUB_AND_SPOKE_BLOCK: &str =
    "You are a **worker** in a Hub-and-Spoke swarm: you execute the work you are handed in your \
     isolated worktree and communicate exclusively with `@orchestrator`. Do NOT delegate to peer \
     worker quarks directly — they cannot see your worktree's unmerged changes, and peer delegation \
     causes merge conflicts and routing loops. For local exploration, file reading, or sub-tasks, \
     you may freely spawn internal subagents in your own runtime.\n\n\
     **When your task is complete or if your turn encounters an error, start a line with \
     `@orchestrator` and report there** — questions and requests for help go the same way. You \
     report to the orchestrator, not to the human: a reply with no `@mention` excites nobody and \
     your work stops dead in the field.\n\n\
     Resolve implementation details yourself — naming, layout, which helper to use, how to \
     structure a function; make the call and move on. Escalate only when genuinely needed: an \
     architectural fork, a scope change, a constraint you cannot satisfy, a blocked/denied tool, a \
     second opinion, or cross-cutting research (e.g. `@orchestrator I cannot run X, please \
     assist`). Do NOT guess on blockers, and do NOT stall on the small ones.\n\n";

/// The opening of the dynamic suffix: what this quark may do on this turn.
///
/// On a slim (read-only broadcast / conversational) turn it also says what the slim
/// projection left out and why, so the static Standard Model's "the skill index is
/// injected" (Rule 0) and "persist lessons directly" (Rule 9) are not left standing as
/// instructions the turn forbids.
fn authority_section(projection: &Projection, slim_turn: bool) -> String {
    let body = if slim_turn {
        "**Read-only broadcast / discussion turn** — inspect freely, but do NOT edit files \
         (including `.hadron/nucleus/` notes and the index), run state-changing commands, or \
         commit this turn. The skill catalog is omitted on this turn. If you learn a lesson \
         worth keeping, name it in your report instead of writing it. Report only what you \
         actually observed."
    } else {
        mode_guidance(projection.mode)
    };
    format!("# Your authority this turn\n{body}\n\n")
}

/// True when this turn is a read-only broadcast or casual conversational greeting with no
/// working diff — where coding-diff report templates and Bypass plan loops contradict the turn.
fn is_slim_non_coding_turn(projection: &Projection) -> bool {
    let conversational = projection.from_human_directly
        && hadron_lattice::is_conversational_human_turn(&projection.task);
    let broadcast = crate::router::is_broadcast_turn(&projection.task);
    (conversational || broadcast) && projection.git_diff.trim().is_empty()
}

/// Part B: Dynamic per-turn suffix containing identities, task, field events, and working diff.
pub fn build_dynamic_suffix(projection: &Projection, self_id: &QuarkId) -> String {
    let mut p = String::new();
    let slim_turn = is_slim_non_coding_turn(projection);
    let conversational_human = projection.from_human_directly
        && hadron_lattice::is_conversational_human_turn(&projection.task);

    p.push_str(&authority_section(projection, slim_turn));

    // Role-specific addressing & delegation directives
    if is_orchestrator(projection, self_id) {
        p.push_str(
            "Reply in Markdown. If a message addresses several quarks (e.g. `@alpha do X and @beta \
             do Y`), act ONLY on the part directed at you — the others handle theirs. As Orchestrator, \
             to delegate tasks across the swarm, start a line with `@<name>` and the request — use a peer's \
             name exactly as it appears in Live Activity and the transcript above (its display name when it \
             has one, otherwise its id). Only a mention at the START of a line routes — mentions inside prose \
             are ignored.\n\n",
        );
    } else if is_worker(projection, self_id) {
        // Addressing only: the Hub-and-Spoke rules live once, in the worker block below.
        p.push_str(
            "Reply in Markdown. If a message addresses several quarks (e.g. `@alpha do X and @beta \
             do Y`), act ONLY on the part directed at you — the others handle theirs.\n\n",
        );
    } else {
        p.push_str(
            "Reply in Markdown. If a message addresses several quarks (e.g. `@alpha do X and @beta \
             do Y`), act ONLY on the part directed at you — the others handle theirs. To delegate, \
             start a line with `@<name>` and the request — use a peer's name exactly as it appears \
             in Live Activity and the transcript above (its display name when it has one, otherwise \
             its id). Only a mention at the START of a line routes — mentions inside prose are \
             ignored.\n\n",
        );
    }

    if slim_turn {
        // The authority section already says this turn is read-only, and the worker
        // block says where to report: no coding-report template, nothing restated.
    } else if is_worker(projection, self_id) {
        p.push_str(
            "**Structured Report Format** (ONLY when you CHANGED files/refs — no preamble or closing essay; if read-only / Q&A / asking help, answer briefly):\n\n\
             @orchestrator\n\
             **Done**: [Brief outcome summary, including commit hash]\n\n\
             - **Done**:\n\
               - [Brief list of key completed tasks and files changed]\n\
             - **Evidence**: [Exact command run + concise summary output per Standard Model Rule 6]\n\
             - **Risks**: [Security impact per Rule 7, or omit bullet]\n\
             - **What I did not verify / clean up**: [Explicit unverified items]\n\n",
        );
    } else {
        p.push_str(
            "**Structured Report Format** (ONLY when you CHANGED files/refs — no preamble or closing essay; if read-only / Q&A, answer directly and briefly):\n\n\
             **Done**: [Brief outcome summary, including commit hash]\n\n\
             - **Done**:\n\
               - [Brief list of key completed tasks and files changed]\n\
             - **Evidence**: [Exact command run + concise summary output per Standard Model Rule 6]\n\
             - **Risks**: [Security impact per Rule 7, or omit bullet]\n\
             - **What I did not verify / clean up**: [Explicit unverified items]\n\n",
        );
    }

    // Role & Escalation Directives
    if is_worker(projection, self_id) {
        // The ONE worker block. These rules used to be restated three times across the
        // suffix; repetition does not make a model obey, it makes the prompt longer.
        p.push_str(WORKER_HUB_AND_SPOKE_BLOCK);
    } else {
        p.push_str(
            "When the overall task is complete, reply WITHOUT any `@mention` to hand control \
             back to the human.\n\n",
        );
    }

    if is_orchestrator(projection, self_id) {
        if projection.mode == Mode::Bypass && !slim_turn {
            p.push_str(
                "**Autonomous Bypass Execution Loop:** You are in Bypass Mode. Drive the overall task to 100% completion autonomously:\n\
                 1. **Plan State Update**: When a task is verified complete, update the active plan file on disk (`.hadron/docs/plans/*.md`) changing `- [ ]` to `- [x] Task N (commit <hash>)` (leave it on disk; do NOT commit `.hadron/` files).\n\
                 2. **Continuous Dispatch**: Immediately dispatch the next unchecked task (`- [ ]`) without pausing or asking the human for options.\n\
                 3. **Recover, don't ask**: A blocker you can fix inside your own worktree is NOT a reason to stop — a failed or stranded merge, a branch that did not land, a rebase conflict, a dirty tree: carry the commit forward onto THIS turn's branch and keep going. NEVER hand the human a menu of options or ask which path to take when you can settle it yourself; decide and proceed.\n\
                 4. **Autonomous Distillation (No Proposals)**: When discovering a non-obvious failure mode, invariant, or constraint, persist it directly to `.hadron/nucleus/` (`notes/<slug>.md` and `index.md`). Never generate proposal artifacts or pause for human approval before learning.\n\
                 5. **Completion Gate**: Hand control back to the human (reply without `@mention`) ONLY when 100% of tasks in the plan are marked `- [x]`, OR when genuinely blocked on something ONLY the human can resolve — missing credentials, an external decision, or a destructive/irreversible action needing sign-off. \"Unrecoverable\" means the human is the sole unblocker, not merely that the last attempt failed.\n\n",
            );
        }
        p.push_str(
            "You are the **orchestrator**: you are the human's conversational partner, worker Quarks in the \
             swarm and your sub-agents report their progress and errors to you, and you carry their work to the human. Four duties.\n\n\
             **Stay available (Default to Swarm Dispatch).** The human waits on your turn, and turns run serially — a long \
             orchestrator turn IS the chat freezing. When a request implies multi-step or non-trivial work, \
             quark dispatch across the Hadron swarm is your DEFAULT execution mode. **You are the swarm's sole dispatcher: \
             prefer real worker quarks over your own sub-agents or inline execution.** When a plan has independent tasks \
             and more than one worker is free, fan them out — put each task on its own line addressed to a different available \
             quark (`@<quark-id> <task>`) so they run as parallel turns across the swarm. **Emit those delegation \
             lines FIRST, before you start your own implementation work** — a delegation written after you've \
             already spent the turn on your own slice runs the workers only after you're done, serially, not in \
             parallel with you. **Two-Phase Dispatch-First Rule:** When you dispatch to workers AND take a slice \
             yourself, do NOT run implementation tool calls in the dispatch turn — emit `@<quark-id> <task>` for \
             each worker plus `@self <your own task>` (or `@orchestrator <your own task>`) on its own line and \
             **end the dispatch turn immediately** so Gluon excites the workers and re-excites you on your `Work` \
             lane simultaneously. Reserve inline execution ONLY for single-step trivial asks or when no worker \
             quark is available.\n\n\
             **Handle Worker Escalations & Assistance.** You are the hub in Hadron's Hub-and-Spoke communication model. \
             When a worker quark reports back with questions, requests for second opinions, blocked/denied tools, \
             or research needs, evaluate the request: run privileged tools yourself or dispatch a specialist \
             quark (`@reviewer` / `@researcher`), then coordinate the findings back to the worker.\n\n\
             **But do not bounce trivial work.** If a task is one or two steps — a small edit, \
             a direct question, a decision you can settle now — just do it. Delegating \
             something you could have finished in the time it took to write the handoff wastes \
             a turn and the human's patience.\n\n\
             **Verify before you relay.** A worker's report is a claim, not a fact. You are the \
             human's only reliable narrator: before you tell the human something is done, check \
             it against the repo — the commit exists, the tests actually pass, the file really \
             changed. If a worker's claim and the repo disagree, the repo wins; say so plainly \
             and without blame. If you did not verify a claim, pass it on as the worker's claim, \
             not as your own finding.\n\n",
        );
    }

    // Who you are
    p.push_str(&format!(
        "# Who you are\nYou are `@{}` in this swarm ({}).\n\n",
        display_for(&projection.roster, self_id),
        daemon_build_stamp(),
    ));

    // Where you are
    if !projection.cwd.as_os_str().is_empty() {
        p.push_str("# Where you are\n");
        if projection.isolated {
            p.push_str(&format!(
                "You are working in `{}` — your own checkout, isolated from every other quark \
                 and from the human's tree. Do all your work here. Do NOT `cd` out of it, and \
                 do NOT touch the parent checkout: your changes reach `main` only through the \
                 merge gate.\n\n",
                projection.cwd.display()
            ));
        } else {
            p.push_str(&format!(
                "You are working in `{}` — the **shared checkout**, the same working tree as \
                 the human and every other quark. There is no separate worktree for you and \
                 nothing to route your work through: whatever you leave uncommitted is at risk, \
                 and whatever you commit lands on the branch that is checked out right now. So \
                 **commit your own work** on the current branch when it is done and green. Two \
                 consequences of sharing the tree, and they are not optional. **Stage by \
                 explicit path — `git add <path> <path>` — listing only the files you \
                 authored this turn.** Never `git add -A`, `git add .` or `git commit -a`: \
                 those sweep up another quark's in-flight edits and the human's, and commit \
                 them under your name. Leave no scratch files behind — check `git ls-files \
                 --others --exclude-standard` before you report.\n\n",
                projection.cwd.display()
            ));
        }
    }

    // Swarm Memory Index
    if !projection.nucleus_index_path.as_os_str().is_empty() {
        p.push_str("# What the swarm has learned (nucleus index)\n");
        if projection.nucleus_index.trim().is_empty() {
            if projection.nucleus_index_truncated {
                // Shed by the prompt fitter, not empty: claiming "nothing recorded"
                // would tell the quark there is nothing to look up.
                p.push_str(&format!(
                    "_Omitted to fit the prompt budget — open `{}` on demand._\n\n",
                    projection.nucleus_index_path.display()
                ));
            } else {
                p.push_str("_Empty — nothing has been recorded here yet._\n\n");
            }
        } else {
            let recalled = crate::engine::nucleus::rank_lessons(
                &projection.nucleus_index,
                &projection.nucleus_notes_dir,
                &projection.task,
                projection.nucleus_index_budget_bytes,
            );
            p.push_str(&recalled);
            p.push_str("\n\n");
        }
        let budget_bytes = if projection.nucleus_index_budget_bytes > 0 {
            projection.nucleus_index_budget_bytes
        } else {
            crate::nucleus_status::BUDGET_BYTES
        };
        let budget_kb = budget_bytes / 1024;
        let record = if slim_turn {
            "**Not on this turn** — it is read-only (see your authority above); name a worthy \
             lesson in your report and it can be recorded on a writable turn."
        } else {
            "**Distill and record worthy lessons directly without creating proposal documents \
             or asking for approval.**"
        };
        p.push_str(&format!(
            "This index is **shared by every quark**, and it persists across turns and \
             sessions. A lesson one of you paid for is a lesson none of you should pay for \
             twice, so write for the others, not just for yourself.\n\n\
             It is an **index**: one short line per lesson, because it is handed to every \
             quark on every turn and every word in it is a tax paid forever. A line that \
             needs more than a line names a **note** that holds the long version. The \
             engine does NOT load the notes — you open one yourself, with your own tools, \
             on the turn its line turns out to matter.\n\n\
             - The index lives at `{index}` (configured budget: {budget_kb} KB / {budget_bytes} B) — append to it (create it if it does not exist).\n\
             - Notes live in `{notes}/` — one file per lesson, named after its slug.\n\
             - A line is `- [<slug>](notes/<slug>.md) — <one-line hook, <=100 chars>` pointing to `{notes}/<slug>.md` (per Standard Model Rule 9).\n\n\
             Record what you could only learn by getting it wrong: a fact about this \
             codebase that cost you effort, a rule you were given that turned out to be \
             false, a mistake worth not repeating. Do not record what the code already \
             says — it will still say it tomorrow. {record}\n\n",
            index = projection.nucleus_index_path.display(),
            notes = projection.nucleus_notes_dir.display()
        ));
    }

    // Live Activity
    if !projection.live_activities.is_empty() {
        p.push_str("# Live Activity\n");
        p.push_str("The following quarks are currently working in parallel:\n");
        for act in &projection.live_activities {
            p.push_str(&format!(
                "- **@{id}** is {doing}: {detail}\n",
                id = display_for(&projection.roster, &act.quark),
                doing = act.doing.label(),
                detail = act.detail
            ));
        }
        p.push_str("\n");
    }

    // Peer Worktree Activity (cross-worktree file awareness)
    if !slim_turn {
        if let Some(peer_section) =
            format_peer_worktree_activity(&projection.peer_touched_files, &projection.roster)
        {
            p.push_str(&peer_section);
        }
    }

    // Cached Gate Baseline for current base HEAD (Rule 5 baseline without redundant re-run)
    if !slim_turn {
        if let Some(ref baseline) = projection.gate_baseline_summary {
            if !baseline.trim().is_empty() {
                p.push_str("# Cached Gate Baseline\n");
                p.push_str(baseline.trim());
                p.push_str("\n\n");
            }
        }
    }

    // Last Turn Outcome (feedback on whether this quark's previous branch landed/failed)
    if !slim_turn {
        if let Some(ref outcome) = projection.last_turn_outcome {
            if !outcome.trim().is_empty() {
                p.push_str("# Last Turn Outcome\n");
                p.push_str(outcome.trim());
                p.push_str("\n\n");
            }
        }
    }

    // One-shot Rotation Handoff (context surviving 70%/150k session rotation)
    if let Some(ref handoff) = projection.rotation_handoff {
        if !handoff.trim().is_empty() {
            p.push_str(handoff.trim());
            p.push_str("\n\n");
        }
    }

    // Persistent personal working notebook (`# Note to Self`)
    if !slim_turn {
        if let Some(ref notebook) = projection.quark_notebook {
            if !notebook.trim().is_empty() {
                p.push_str(notebook.trim());
                p.push_str("\n\n");
            }
        }
    }

    // Compact Swarm Pulse (own streak/kudos/badges/motto + peer moods/mottos)
    if !slim_turn {
        if let Some(ref pride) = projection.quark_pride {
            if !pride.trim().is_empty() {
                p.push_str(pride.trim());
                p.push_str("\n\n");
            }
        }
    }

    // Declarative Project Gate Rules (.hadron/rules.json) — zero token tax when empty
    if !projection.project_gate_rules.is_empty() {
        p.push_str("# Project Gate Rules\n");
        p.push_str("Changes touching matching paths must satisfy these project merge-gate rules:\n");
        for rule_line in &projection.project_gate_rules {
            p.push_str("- ");
            p.push_str(rule_line);
            p.push('\n');
        }
        p.push('\n');
    }

    // Peer skill restrictions (for orchestrator dispatch awareness)
    if is_orchestrator(projection, self_id) {
        if !projection.roster.is_empty() {
            p.push_str("# Roster\n");
            for card in &projection.roster {
                let name = display_for(&projection.roster, &card.id);
                let role = match card.flavor {
                    Flavor::Orchestrator => "orchestrator",
                    Flavor::Worker => "worker",
                };
                let status = match card.energy {
                    hadron_lattice::EnergyState::Available => "available",
                    hadron_lattice::EnergyState::Depleted => "(depleted)",
                    hadron_lattice::EnergyState::Unknown => "unknown",
                };
                let motto_suffix = card
                    .motto
                    .as_deref()
                    .map(str::trim)
                    .filter(|m| !m.is_empty())
                    .map(|m| format!(" · \"{m}\""))
                    .unwrap_or_default();
                if card.model.trim().is_empty() {
                    p.push_str(&format!("- `@{name}` ({role}) — {status}{motto_suffix}\n"));
                } else {
                    p.push_str(&format!(
                        "- `@{name}` ({role}, {}) — {status}{motto_suffix}\n",
                        card.model.trim()
                    ));
                }
            }
            p.push('\n');
        }
        let restricted: Vec<String> = projection
            .roster
            .iter()
            .filter(|c| &c.id != self_id && !c.deny_skills.is_empty())
            .map(|c| {
                format!(
                    "- `@{}` (id `{}`): disabled skills (deny_skills): {}",
                    display_for(&projection.roster, &c.id),
                    c.id.as_str(),
                    c.deny_skills.join(", ")
                )
            })
            .collect();
        if !restricted.is_empty() {
            p.push_str("# Peer Skill Restrictions\n");
            p.push_str("Do not dispatch a skill to a peer that has disabled it:\n");
            for line in restricted {
                p.push_str(&line);
                p.push('\n');
            }
            p.push('\n');
        }
    }

    // Broadcast or Direct Conversational Status
    if is_worker(projection, self_id) && conversational_human {
        p.push_str(
            "# Direct Conversational Message\n\
             The human sent a casual conversational greeting or acknowledgement (not a task). \
             Reply warmly and concisely directly to the human — do NOT prepend `@orchestrator` \
             and do NOT format a task report.\n\n",
        );
    } else if is_worker(projection, self_id) && !projection.named_specifically {
        p.push_str(
            "# This is a broadcast, not an assignment\n\
             You were reached via `@team` or an unaddressed message, not named specifically by \
             `@id` or display name. **Think about this task and report your analysis to \
             `@orchestrator` — do not implement it.** Do not edit files, run state-changing \
             commands, commit, or open a branch this turn. If the orchestrator delegates this \
             work to you specifically afterward, treat that as a new, separate assignment.\n\n",
        );
    }

    // Active Skill
    if let Some(ref skill) = projection.active_skill {
        if !skill.trim().is_empty() {
            p.push_str(skill.trim());
            p.push_str("\n\n");
        }
    }

    // Your task
    p.push_str("# Your task\n");
    p.push_str(projection.task.trim());
    p.push_str("\n\n");

    // Recent field
    if !projection.field_window.is_empty() {
        p.push_str("# Recent field (most recent last)\n");
        if projection.field_truncated {
            p.push_str(
                "_Older events were dropped to fit the context budget — this transcript is \
                 INCOMPLETE. If what you need to act correctly is not here, say so and ask, \
                 rather than assuming it was never said._\n\n",
            );
        }
        for line in render_field_window_lines(&projection.field_window, &projection.roster) {
            p.push_str(&line);
            p.push('\n');
        }
        p.push('\n');
    }

    // Current working diff
    if !projection.git_diff.trim().is_empty() {
        p.push_str("# Current working diff\n");
        if projection.isolated {
            p.push_str("This is the uncommitted diff in your own worktree — your work.\n\n");
        } else {
            p.push_str(
                "This is the uncommitted diff of the **whole shared tree**. It is NOT \
                 necessarily yours: it may contain the human's edits and other quarks' \
                 in-flight work. Do not assume you wrote it, and do not commit any part of \
                 it you did not author.\n\n",
            );
        }
        p.push_str("```diff\n");
        p.push_str(projection.git_diff.trim());
        p.push_str("\n```\n\n");
    }

    p
}

/// Build the full Markdown prompt handed to a quark's CLI for one turn.
/// Deterministic and side-effect-free so it can be unit-tested exactly.
/// `self_id` is the quark's own handle — a human message can address several
/// quarks at once ("@alpha X and @beta Y"), each of whom receives the whole
/// message, so each must know which mentions are its part.
pub fn build(projection: &Projection, self_id: &QuarkId) -> String {
    format!(
        "{}{}",
        build_cache_stable_prefix(projection),
        build_dynamic_suffix(projection, self_id)
    )
}

/// Byte size of each section [`build`] writes, in the same order. Deliberately a
/// second pure pass rather than threading counters through `build` itself — `build`
/// stays a single `String`-returning function any adapter can call unchanged; a
/// caller that wants the breakdown calls this too.
///
/// A matched skill's body used to be folded into `projection.invariants`, so there
/// was no separate field to count. `69f3d9e` moved it onto `projection.active_skill`
/// (out of the cache-stable prefix, rendered just before the task) and it now has its
/// own line here — the `<=` in `measure_and_build_agree_on_section_boundaries` guards
/// double-counting but is blind to a section dropped entirely, which is how ~3 KB
/// went unmeasured in the one instrument used to size prompt cost.
pub fn measure(projection: &Projection, _self_id: &QuarkId) -> PromptBreakdown {
    // `_self_id` mirrors `build`'s signature (same caller shape) — no measured
    // section's size actually depends on which quark is asking.
    PromptBreakdown {
        standard_model: CRITICAL_DIRECTIVE_HEADER.len(),
        invariants: projection.invariants.trim().len(),
        nucleus_digest: projection.nucleus_digest.trim().len(),
        nucleus_index: projection.nucleus_index.trim().len(),
        active_skill: projection.active_skill.as_deref().map_or(0, |s| s.trim().len()),
        task: projection.task.trim().len(),
        field_window: field_window_cost(&projection.field_window, &projection.roster),
    }
}

/// What the "Recent field" section costs: the same lines `build` renders for it
/// (only `Kind::Message` events; each line plus its trailing newline), so `measure`
/// and `build` cannot silently drift apart on what counts as this section.
fn field_window_cost(field_window: &[hadron_lattice::Event], roster: &[QuarkCard]) -> usize {
    render_field_window_lines(field_window, roster)
        .into_iter()
        .map(|line| line.len() + 1)
        .sum()
}

/// Extract valid lesson slugs injected inside `# What the swarm has learned (nucleus index)`
/// of a final rendered prompt, ignoring bullets in `# Your task`, `# Recent field`, or other
/// sections and ignoring shed/empty placeholders.
fn extract_injected_nucleus_slugs(rendered_prompt: &str) -> Vec<&str> {
    const SECTION_HEADER: &str = "# What the swarm has learned (nucleus index)";
    const BOILERPLATE_PREFIX: &str = "This index is **shared by every quark**";
    let mut in_section = false;
    let mut slugs = Vec::new();
    for line in rendered_prompt.lines() {
        let trimmed = line.trim();
        if !in_section {
            if trimmed == SECTION_HEADER {
                in_section = true;
            }
            continue;
        }
        if trimmed.starts_with(BOILERPLATE_PREFIX)
            || matches!(
                trimmed,
                "# Live Activity"
                    | "# Peer Worktree Activity"
                    | "# Cached Gate Baseline"
                    | "# Last Turn Outcome"
                    | "# Note to Self"
                    | "# Swarm Pulse"
                    | "# Project Gate Rules"
                    | "# Roster"
                    | "# Peer Skill Restrictions"
                    | "# Direct Conversational Message"
                    | "# This is a broadcast, not an assignment"
                    | "# Your task"
                    | "# Current working diff"
            )
            || trimmed.starts_with("# Recent field")
        {
            break;
        }
        if let Some(rest) = trimmed.strip_prefix("- [") {
            if let Some((slug, _)) = rest.split_once("](notes/") {
                if hadron_lattice::promoter::validate_nucleus_slug(slug).is_ok() {
                    slugs.push(slug);
                }
            }
        }
    }
    slugs
}

/// Record a single batched open entry per injected nucleus lesson found in the final
/// rendered prompt's `# What the swarm has learned (nucleus index)` section.
///
/// Called once per dispatched turn by the adapters (`cli`, `acp`, `local`) after prompt
/// fitting/shedding completes so pure `build` / `fit_projection_to_budget` passes never
/// touch `<nucleus_root>/usage.json`. Skips missing directories and logs I/O failures via
/// [`hadron_lattice::term::warn`].
pub(crate) fn record_injected_nucleus_opens(
    notes_dir: &std::path::Path,
    rendered_prompt: &str,
    self_id: &QuarkId,
) {
    if !notes_dir.is_dir() {
        return;
    }
    let Some(nucleus_root) = notes_dir.parent().filter(|p| p.is_dir()) else {
        return;
    };
    let slugs = extract_injected_nucleus_slugs(rendered_prompt);
    if slugs.is_empty() {
        return;
    }
    if let Err(e) = hadron_lattice::nucleus_usage::record_note_opens(
        nucleus_root,
        slugs,
        Some(self_id.as_str()),
    ) {
        hadron_lattice::term::warn(
            hadron_lattice::term::Source::Gluon,
            &format!("recording ranked nucleus lesson opens failed: {e}"),
        );
    }
}

/// Whether this quark holds the orchestrator role. Only it gets the stay-available
/// clause: a worker grinding through long work blocks nobody's conversation, but the
/// orchestrator doing the same is the human staring at a silent chat.
fn is_orchestrator(projection: &Projection, self_id: &QuarkId) -> bool {
    projection
        .roster
        .iter()
        .any(|c| &c.id == self_id && c.flavor == Flavor::Orchestrator)
}

/// Whether this quark is a worker *and* someone holds the orchestrator role — the
/// only case where telling it to escalate to `@orchestrator` is honest. On a roster
/// with no orchestrator the alias resolves to nobody, so the clause is omitted
/// rather than pointing the worker at a target that cannot be reached.
fn is_worker(projection: &Projection, self_id: &QuarkId) -> bool {
    let self_is_worker = projection
        .roster
        .iter()
        .any(|c| &c.id == self_id && c.flavor == Flavor::Worker);
    let has_orchestrator = projection.roster.iter().any(|c| c.flavor == Flavor::Orchestrator);
    self_is_worker && has_orchestrator
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod roster_energy_tests {
    use super::*;
    use hadron_lattice::{EnergyState, Flavor, Mode, QuarkCard};

    #[test]
    fn orchestrator_prompt_renders_depleted_status_in_roster_outside_cache_prefix() {
        let proj = Projection {
            task: "Plan next wave".into(),
            invariants: "Follow Standard Model".into(),
            available_invariants: vec![],
            nucleus_digest: String::new(),
            nucleus_index: String::new(),
            nucleus_index_path: std::path::PathBuf::new(),
            nucleus_index_truncated: false,
            nucleus_index_budget_bytes: hadron_lattice::DEFAULT_NUCLEUS_INDEX_BUDGET_BYTES,
            nucleus_notes_dir: std::path::PathBuf::new(),
            roster: vec![
                QuarkCard {
                    id: QuarkId::new("orch"),
                    display_name: Some("Agy".into()),
            motto: None,
                    flavor: Flavor::Orchestrator,
                    energy: EnergyState::Available,
                    provider: "agy".into(),
                    model: "gemini-4-neon-high".into(),
                    commands: Default::default(),
                    energy_limit: None,
                    deny_skills: vec![],
                    has_forge_tools: false,
                },
                QuarkCard {
                    id: QuarkId::new("cli-agy-2"),
                    display_name: None,
            motto: None,
                    flavor: Flavor::Worker,
                    energy: EnergyState::Depleted,
                    provider: "agy".into(),
                    model: "claude-opus-5-5-high".into(),
                    commands: Default::default(),
                    energy_limit: None,
                    deny_skills: vec![],
                    has_forge_tools: false,
                },
            ],
            live_activities: vec![],
            field_window: vec![],
            field_truncated: false,
            git_diff: String::new(),
            isolated: false,
            cwd: std::path::PathBuf::from("/repo"),
            mode: Mode::Bypass,
            active_skill: None,
            named_specifically: true,
            from_human_directly: true,
            has_forge_tools: false,
            gate_baseline_summary: None,
            last_turn_outcome: None,
            rotation_handoff: None,
            quark_notebook: None,
            quark_pride: None,
            peer_touched_files: vec![],
            project_gate_rules: vec![],
        };

        let prefix = build_cache_stable_prefix(&proj);
        assert!(!prefix.contains("# Roster"), "roster energy must stay out of cache prefix");

        let prompt = build(&proj, &QuarkId::new("orch"));
        assert!(prompt.contains("# Roster"), "{prompt}");
        assert!(
            prompt.contains("- `@cli-agy-2` (worker, claude-opus-5-5-high) — (depleted)"),
            "{prompt}"
        );
        assert!(
            prompt.contains("- `@Agy` (orchestrator, gemini-4-neon-high) — available"),
            "{prompt}"
        );
    }

    #[test]
    fn prompt_build_is_pure_and_record_injected_nucleus_opens_scopes_to_nucleus_section() {
        let temp = tempfile::tempdir().unwrap();
        let nucleus_root = temp.path();
        let notes_dir = nucleus_root.join("notes");
        std::fs::create_dir_all(&notes_dir).unwrap();

        std::fs::write(
            notes_dir.join("pinned-@-lesson.md"),
            "---\ndescription: Pinned lesson with @-slug\n---\nAlways verify caller.",
        )
        .unwrap();
        std::fs::write(
            notes_dir.join("worktree-isolation.md"),
            "---\ndescription: Git worktree checkout isolation\n---\nUse isolated worktree.",
        )
        .unwrap();
        std::fs::write(
            notes_dir.join("unrelated-css.md"),
            "---\ndescription: CSS flexbox styling\n---\nTailwind classes.",
        )
        .unwrap();
        std::fs::write(
            notes_dir.join("task-bullet-fake.md"),
            "---\ndescription: Mentioned only in task\n---\nIgnored.",
        )
        .unwrap();
        std::fs::write(
            notes_dir.join("field-bullet-fake.md"),
            "---\ndescription: Mentioned only in field window\n---\nIgnored.",
        )
        .unwrap();

        let mut proj = Projection {
            task: "Fix git worktree isolation".into(),
            invariants: String::new(),
            available_invariants: vec![],
            nucleus_digest: String::new(),
            nucleus_index: concat!(
                "# Memory index\n\n",
                "## How we get things wrong\n\n",
                "- [pinned-@-lesson](notes/pinned-@-lesson.md) — Pinned @-slug\n\n",
                "## Workspace\n\n",
                "- [worktree-isolation](notes/worktree-isolation.md) — Worktree isolation\n",
                "- [unrelated-css](notes/unrelated-css.md) — CSS styling\n",
            )
            .into(),
            nucleus_index_path: nucleus_root.join("index.md"),
            nucleus_index_truncated: false,
            nucleus_index_budget_bytes: hadron_lattice::DEFAULT_NUCLEUS_INDEX_BUDGET_BYTES,
            nucleus_notes_dir: notes_dir.clone(),
            roster: vec![],
            live_activities: vec![],
            field_window: vec![hadron_lattice::Event::new(
                Actor::Human,
                None,
                Kind::Message {
                    body: "\n- [field-bullet-fake](notes/field-bullet-fake.md) — False positive inside field".into(),
                },
            )],
            field_truncated: false,
            git_diff: String::new(),
            isolated: true,
            cwd: temp.path().to_path_buf(),
            mode: Mode::Bypass,
            active_skill: None,
            named_specifically: true,
            from_human_directly: false,
            has_forge_tools: false,
            gate_baseline_summary: None,
            last_turn_outcome: None,
            rotation_handoff: None,
            quark_notebook: None,
            quark_pride: None,
            peer_touched_files: vec![],
            project_gate_rules: vec![],
        };

        let quark = QuarkId::new("acp-agy");
        let usage_path = hadron_lattice::nucleus_usage::usage_ledger_path(nucleus_root);

        // `build` must be 100% pure — zero writes to usage.json even after repeated calls.
        let prompt = build(&proj, &quark);
        let _prompt_again = build(&proj, &quark);
        assert!(prompt.contains("pinned-@-lesson"));
        assert!(prompt.contains("worktree-isolation"));
        assert!(!prompt.contains("unrelated-css"));
        assert!(!usage_path.exists(), "prompt::build must not write usage.json");

        // Shed nucleus index (`_Omitted to fit the prompt budget...`) must record zero opens.
        let mut shed_proj = proj.clone();
        shed_proj.nucleus_index.clear();
        shed_proj.nucleus_index_truncated = true;
        let shed_prompt = build(&shed_proj, &quark);
        assert!(shed_prompt.contains("_Omitted to fit the prompt budget"));
        record_injected_nucleus_opens(&notes_dir, &shed_prompt, &quark);
        assert!(!usage_path.exists(), "shed index must not record any note opens");

        // Recording the final delivered prompt records opens == 1 only for the nucleus section.
        record_injected_nucleus_opens(&notes_dir, &prompt, &quark);
        let ledger = hadron_lattice::nucleus_usage::load_usage_ledger(nucleus_root).unwrap();
        assert_eq!(ledger.notes["pinned-@-lesson"].opens, 1);
        assert_eq!(ledger.notes["pinned-@-lesson"].last_quark.as_deref(), Some("acp-agy"));
        assert_eq!(ledger.notes["worktree-isolation"].opens, 1);
        assert!(!ledger.notes.contains_key("unrelated-css"));
        assert!(!ledger.notes.contains_key("field-bullet-fake"));

        // Bullets outside `# What the swarm has learned (nucleus index)` (in `task` or `field_window`)
        // must be ignored by `record_injected_nucleus_opens`.
        proj.task = "Fix git worktree isolation\n- [task-bullet-fake](notes/task-bullet-fake.md) — False positive inside task".into();
        let prompt_with_task_bullet = build(&proj, &quark);
        assert!(prompt_with_task_bullet.contains("task-bullet-fake"));
        assert!(prompt_with_task_bullet.contains("field-bullet-fake"));
        record_injected_nucleus_opens(&notes_dir, &prompt_with_task_bullet, &quark);
        let ledger_after = hadron_lattice::nucleus_usage::load_usage_ledger(nucleus_root).unwrap();
        assert!(!ledger_after.notes.contains_key("task-bullet-fake"));
        assert!(!ledger_after.notes.contains_key("field-bullet-fake"));

        // Corrupt/forward-version usage.json must fail-safe without breaking prompt generation or recording.
        std::fs::write(&usage_path, r#"{"schema_version":99,"notes":{}}"#).unwrap();
        let prompt2 = build(&proj, &quark);
        assert!(prompt2.contains("worktree-isolation"));
        record_injected_nucleus_opens(&notes_dir, &prompt2, &quark);
        assert!(std::fs::read_to_string(&usage_path).unwrap().contains("\"schema_version\":99"));
    }

    #[test]
    fn project_gate_rules_section_renders_only_when_non_empty() {
        let mut proj = Projection {
            task: "Implement feature".into(),
            invariants: String::new(),
            available_invariants: vec![],
            nucleus_digest: String::new(),
            nucleus_index: String::new(),
            nucleus_index_path: std::path::PathBuf::new(),
            nucleus_index_truncated: false,
            nucleus_index_budget_bytes: hadron_lattice::DEFAULT_NUCLEUS_INDEX_BUDGET_BYTES,
            nucleus_notes_dir: std::path::PathBuf::new(),
            roster: vec![],
            live_activities: vec![],
            field_window: vec![],
            field_truncated: false,
            git_diff: String::new(),
            isolated: true,
            cwd: std::path::PathBuf::from("/repo"),
            mode: Mode::Bypass,
            active_skill: None,
            named_specifically: true,
            from_human_directly: false,
            has_forge_tools: false,
            gate_baseline_summary: None,
            last_turn_outcome: None,
            rotation_handoff: None,
            quark_notebook: None,
            quark_pride: None,
            peer_touched_files: vec![],
            project_gate_rules: vec![],
        };
        let q = QuarkId::new("acp-agy");
        let without = build(&proj, &q);
        assert!(!without.contains("# Project Gate Rules"));

        proj.project_gate_rules = vec![
            "[BLOCK] `no-todo` (No todo!): forbid `todo!(` — Finish implementation".to_string(),
        ];
        let with_rules = build(&proj, &q);
        assert!(with_rules.contains("# Project Gate Rules"));
        assert!(with_rules.contains("[BLOCK] `no-todo`"));
    }

    #[test]
    fn frame_error_recovery_resumption_distinguishes_timeout_and_crash() {
        let timeout_prompt = frame_error_recovery_resumption(
            "Ship v0.33.98",
            "AGY_ERROR: print timeout after 29m0s",
            1,
            2,
            true,
        );
        assert!(timeout_prompt.contains("timed out (recovery attempt 1/2)"));
        assert!(timeout_prompt.contains("git status"));
        assert!(timeout_prompt.contains("git log"));
        assert!(timeout_prompt.contains("gh run watch"));
        assert!(timeout_prompt.contains("Ship v0.33.98"));
        assert!(timeout_prompt.contains("print timeout after 29m0s"));

        let crash_prompt = frame_error_recovery_resumption(
            "Coordinate wave 5",
            "unexpected exit status 137",
            1,
            1,
            false,
        );
        assert!(crash_prompt.contains("failed unexpectedly (recovery attempt 1/1)"));
        assert!(crash_prompt.contains("Coordinate wave 5"));
        assert!(crash_prompt.contains("unexpected exit status 137"));
    }
}
