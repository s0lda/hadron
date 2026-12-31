//! Pure text logic shared by the UI — no `gpui`, no feature gate.
//!
//! `extract_completion_query` lived in `completions`, which imports `gpui` and is
//! therefore `#[cfg(feature = "gui")]`. That gating was incidental to the function
//! (it is pure `&str` work) but not to its **tests**: `cargo test --workspace` does
//! not build the `gui` feature, so the regression test guarding the emoji crash
//! never ran in the gate that decides whether we ship. A crash guard invisible to
//! the gate is a crash guard that will be broken again without anyone noticing.

/// The two `@names` that are **not** roster ids but still route: `@orchestrator`
/// resolves to whoever currently holds the Orchestrator seat, and `@team` fans out
/// to every quark. The chat field is the human's, and `@team` is human-only, so
/// both belong in its completion list — they were missing, so the mention a human
/// uses most often was the one the menu would not offer.
///
/// The names come from the router's own constants rather than being retyped here:
/// they are the single source of truth for what actually routes, and a completion
/// that offers a name the router does not resolve is worse than no completion.
pub const MENTION_ALIASES: [(&str, &str); 2] = [
    (
        hadron_gluon::router::ORCHESTRATOR_ALIAS,
        "Whoever holds the Orchestrator seat",
    ),
    (hadron_gluon::router::TEAM_ALIAS, "Everyone on the roster"),
];

/// Case-insensitive substring match, the same rule the quark and file rows use.
pub fn mention_matches(name: &str, query_lower: &str) -> bool {
    query_lower.is_empty() || name.to_lowercase().contains(query_lower)
}

/// How much of its line a `/command` consumes.
///
/// An enum rather than two `&[&str]` lists, because the lists could disagree with
/// the completion menu — and did, for six commands, silently (see [`COMMANDS`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Arity {
    /// Takes no argument, so several can chain ahead of a message on one line.
    None,
    /// Consumes the rest of its line as its argument.
    Line,
    /// Consumes the rest of the *entire message*, newlines included, verbatim —
    /// nothing after it on a later line is scanned for further commands. The only
    /// arity that can carry a multi-line body (e.g. a skill file's front-matter
    /// block, whose indentation must survive).
    Body,
}

/// Where a `/command` argument gets its autocompletions from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArgSource {
    /// Takes no argument (or no completion for argument).
    None,
    /// Argument completes from roster quarks (`@name`).
    Quark,
    /// Argument completes from archived sessions (`name` or `id`).
    Session,
    /// Argument completes from project files (`@file`) — `/add-skill`'s
    /// `@path/to/file.md` form.
    File,
    /// Argument completes from theme presets.
    Theme,
}

/// One chat `/command`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Command {
    /// The name typed after the slash. The lookup key, and unique.
    pub name: &'static str,
    /// The one-line gloss shown in the completion menu.
    pub detail: &'static str,
    pub arity: Arity,
    pub arg: ArgSource,
    /// Whether the completion menu offers it. `false` marks a working **alias**
    /// we simply do not advertise (`/quit` is `/exit`) — never an unimplemented
    /// command. Nothing may sit in this table that the handler does not handle.
    pub listed: bool,
}

/// **The single source of truth for what a `/command` is.**
///
/// A command used to live in three places that could disagree: the completion
/// rows here, the `ZERO_ARG_CMDS`/`LINE_ARG_CMDS` lists in `app::input`, and the
/// `match` in `app::actions`. Six commands (`teamwork-preview`, `plan`, `goal`,
/// `grill-me`, `schedule`, `learn`) sat in the menu and in neither list, so
/// choosing one from the menu silently posted the whole line as chat. They were
/// ported from another CLI's command surface and never had handlers here.
///
/// Now the menu and the parser both read this table, so "offered but unparsed"
/// cannot be written. The `match` arm still cannot be checked by the compiler —
/// `every_listed_command_is_handled` in `app::input` is the guard that closes it.
pub const COMMANDS: &[Command] = &[
    Command { name: "help", detail: "List every chat command", arity: Arity::None, arg: ArgSource::None, listed: true },
    Command { name: "commands", detail: "List every chat command", arity: Arity::None, arg: ArgSource::None, listed: false },
    Command { name: "skills", detail: "List the skills the engine can hand a quark, and their triggers", arity: Arity::None, arg: ArgSource::None, listed: true },
    Command { name: "vocabulary", detail: "What each Hadron word means — quark, preon, field, gluon…", arity: Arity::None, arg: ArgSource::None, listed: true },
    Command { name: "clear", detail: "Archive and clear the current chat history (supports /clear, /clear --soft, /clear --keep-context)", arity: Arity::Line, arg: ArgSource::None, listed: true },
    Command { name: "exit", detail: "Exit Hadron Chamber", arity: Arity::None, arg: ArgSource::None, listed: true },
    // A working alias of `/exit`, kept so existing muscle memory does not break,
    // unlisted so the menu offers one way to do it.
    Command { name: "quit", detail: "Exit Hadron Chamber", arity: Arity::None, arg: ArgSource::None, listed: false },
    Command { name: "toggle-roster", detail: "Toggle the Roster sidebar", arity: Arity::None, arg: ArgSource::None, listed: true },
    Command { name: "toggle-inspector", detail: "Toggle the Inspector sidebar", arity: Arity::None, arg: ArgSource::None, listed: true },
    Command { name: "projects", detail: "Open the Quick Project Switcher modal", arity: Arity::None, arg: ArgSource::None, listed: true },
    Command { name: "open", detail: "Open a folder or project in a new chamber window (e.g. /open or /open /path/to/project)", arity: Arity::Line, arg: ArgSource::None, listed: true },
    Command { name: "git-init", detail: "Initialize a git repository with default .gitignore and initial commit", arity: Arity::None, arg: ArgSource::None, listed: true },
    Command { name: "git-status", detail: "Show working tree status and branch info", arity: Arity::None, arg: ArgSource::None, listed: true },
    Command { name: "git-log", detail: "Display last N commits (default 5)", arity: Arity::Line, arg: ArgSource::None, listed: true },
    Command { name: "push", detail: "Push local commits to remote origin", arity: Arity::Line, arg: ArgSource::None, listed: true },
    Command { name: "pr", detail: "Create a GitHub Pull Request for active branch", arity: Arity::Line, arg: ArgSource::None, listed: true },
    Command { name: "goal", detail: "Launch an autonomous end-to-end swarm mission (e.g. /goal Build user auth with JWT)", arity: Arity::Body, arg: ArgSource::None, listed: true },
    Command { name: "loop", detail: "Execute an iterative autonomous loop until a condition or count (e.g. /loop 5 fix compiler errors)", arity: Arity::Body, arg: ArgSource::None, listed: true },
    Command { name: "schedule", detail: "Manage scheduled tasks: /schedule [list|add|remove|run|skip|enable|disable|settings]", arity: Arity::Line, arg: ArgSource::None, listed: true },
    Command { name: "rules", detail: "Manage declarative project merge-gate rules (.hadron/rules.json): /rules [list|add|remove|enable|disable|preset|test|settings]", arity: Arity::Line, arg: ArgSource::None, listed: true },
    Command { name: "audit-diff", detail: "Run static merge-gate diff audit: /audit-diff [--working-tree|--staged|--base <ref>|--commit <rev>] [--head <ref>] [--liveness] [--strict]", arity: Arity::Line, arg: ArgSource::None, listed: true },
    Command { name: "hook", detail: "Manage Git audit hooks (pre-commit / pre-push): /hook [status|install|uninstall] [--pre-commit|--pre-push|--all] [--strict] [--force] [--json]", arity: Arity::Line, arg: ArgSource::None, listed: true },
    // The skill commands. Each posts a message carrying the skill's own canonical
    // trigger, so the engine selects the procedure — see `skill_command_body`.
    Command { name: "brainstorm", detail: "Explore a design before any code (e.g. /brainstorm @Quark the new menu)", arity: Arity::Body, arg: ArgSource::Quark, listed: true },
    Command { name: "team-brainstorm", detail: "Kick off brainstorming with the whole team", arity: Arity::Body, arg: ArgSource::None, listed: true },
    Command { name: "debate", detail: "Debate an architectural question or trade-off without code changes (e.g. /debate @Quark SQLite vs sled)", arity: Arity::Body, arg: ArgSource::Quark, listed: true },
    Command { name: "team-debate", detail: "Kick off multi-quark dialectic debate on architectural trade-offs", arity: Arity::Body, arg: ArgSource::None, listed: true },
    Command { name: "settle", detail: "Settle an ongoing debate, recording an ADR in .hadron/docs/adr/ (e.g. /settle Adopt SQLite for metadata)", arity: Arity::Body, arg: ArgSource::None, listed: true },
    Command { name: "adr", detail: "Settle an ongoing debate, recording an ADR in .hadron/docs/adr/", arity: Arity::Body, arg: ArgSource::None, listed: false },
    Command { name: "writing-plans", detail: "Turn a settled design into an implementation plan", arity: Arity::Body, arg: ArgSource::Quark, listed: true },
    Command { name: "executing-plans", detail: "Work through an existing plan, task by task", arity: Arity::Body, arg: ArgSource::Quark, listed: true },
    Command { name: "reviewing-work", detail: "Review code changes, plans, or commit diffs", arity: Arity::Body, arg: ArgSource::Quark, listed: true },
    Command { name: "dispatching-parallel-agents", detail: "Dispatch 2+ independent parallel tasks across workers", arity: Arity::Body, arg: ArgSource::Quark, listed: true },
    Command { name: "finishing-a-development-branch", detail: "Guide branch completion, PRs, merge or cleanup", arity: Arity::Body, arg: ArgSource::Quark, listed: true },
    Command { name: "receiving-code-review", detail: "Process and verify code review feedback", arity: Arity::Body, arg: ArgSource::Quark, listed: true },
    Command { name: "requesting-code-review", detail: "Request review before completing or merging work", arity: Arity::Body, arg: ArgSource::Quark, listed: true },
    Command { name: "subagent-driven-development", detail: "Execute multi-task implementation plan via subagents", arity: Arity::Body, arg: ArgSource::Quark, listed: true },
    Command { name: "systematic-debugging", detail: "Investigate bugs, test failures, and unexpected behaviors", arity: Arity::Body, arg: ArgSource::Quark, listed: true },
    Command { name: "test-driven-development", detail: "Implement feature or bugfix using test-driven development", arity: Arity::Body, arg: ArgSource::Quark, listed: true },
    Command { name: "using-git-worktrees", detail: "Isolate feature work in a dedicated git worktree", arity: Arity::Body, arg: ArgSource::Quark, listed: true },
    Command { name: "using-superpowers", detail: "Discover and activate available superpowers/skills", arity: Arity::Body, arg: ArgSource::Quark, listed: true },
    Command { name: "verification-before-completion", detail: "Run verification commands before claiming work is complete", arity: Arity::Body, arg: ArgSource::Quark, listed: true },
    Command { name: "writing-skills", detail: "Create, edit, or verify custom skill procedures", arity: Arity::Body, arg: ArgSource::Quark, listed: true },
    Command { name: "release", detail: "Execute project release procedure in .hadron/nucleus/release.md", arity: Arity::Body, arg: ArgSource::Quark, listed: true },
    Command { name: "absorb", detail: "Absorb foreign assistant skills, memories, lessons, rules, and plans into .hadron/", arity: Arity::Body, arg: ArgSource::Quark, listed: true },
    Command { name: "security-review", detail: "Audit authentication, permissions, secrets, and injection vectors", arity: Arity::Body, arg: ArgSource::Quark, listed: true },
    Command { name: "security", detail: "Audit security boundaries, secrets, and injection vectors", arity: Arity::Body, arg: ArgSource::Quark, listed: false },
    Command { name: "architecture-audit", detail: "Audit component decoupling, SSOT integrity, and type-system invariants", arity: Arity::Body, arg: ArgSource::Quark, listed: true },
    Command { name: "arch", detail: "Audit component decoupling, SSOT integrity, and type-system invariants", arity: Arity::Body, arg: ArgSource::Quark, listed: false },
    Command { name: "code-review", detail: "Review code changes, plans, or commit diffs", arity: Arity::Body, arg: ArgSource::Quark, listed: false },
    Command { name: "chaos-testing", detail: "Stress test concurrency races, timeout handling, and edge failure modes", arity: Arity::Body, arg: ArgSource::Quark, listed: true },
    Command { name: "chaos-test", detail: "Stress test concurrency races, timeout handling, and edge failure modes", arity: Arity::Body, arg: ArgSource::Quark, listed: false },
    Command { name: "test-engineering", detail: "Stress test concurrency races, timeout handling, and edge failure modes", arity: Arity::Body, arg: ArgSource::Quark, listed: false },
    Command { name: "performance-audit", detail: "Profile CPU/memory allocations, lock contention, and render-loop lag", arity: Arity::Body, arg: ArgSource::Quark, listed: true },
    Command { name: "perf-audit", detail: "Profile CPU/memory allocations, lock contention, and render-loop lag", arity: Arity::Body, arg: ArgSource::Quark, listed: false },
    Command { name: "optimize", detail: "Profile CPU/memory allocations, lock contention, and render-loop lag", arity: Arity::Body, arg: ArgSource::Quark, listed: false },
    Command { name: "code-simplification", detail: "Prune dead abstractions, unused types/imports, and reduce complexity", arity: Arity::Body, arg: ArgSource::Quark, listed: true },
    Command { name: "simplify", detail: "Prune dead abstractions, unused types/imports, and reduce complexity", arity: Arity::Body, arg: ArgSource::Quark, listed: false },
    Command { name: "refactor", detail: "Prune dead abstractions, unused types/imports, and reduce complexity", arity: Arity::Body, arg: ArgSource::Quark, listed: false },
    Command { name: "api-design", detail: "Design type-safe API contracts, wire protocols, and error schemas", arity: Arity::Body, arg: ArgSource::Quark, listed: true },
    Command { name: "contract", detail: "Design type-safe API contracts, wire protocols, and error schemas", arity: Arity::Body, arg: ArgSource::Quark, listed: false },
    Command { name: "incident-investigation", detail: "Systematic failure reproduction, log dissection, and post-mortem analysis", arity: Arity::Body, arg: ArgSource::Quark, listed: true },
    Command { name: "triage", detail: "Systematic failure reproduction, log dissection, and post-mortem analysis", arity: Arity::Body, arg: ArgSource::Quark, listed: false },
    Command { name: "investigate", detail: "Systematic failure reproduction, log dissection, and post-mortem analysis", arity: Arity::Body, arg: ArgSource::Quark, listed: false },
    Command { name: "memory-curation", detail: "Distill lessons into notes/, prune index.md, and update features.md", arity: Arity::Body, arg: ArgSource::Quark, listed: true },
    Command { name: "curate-memory", detail: "Distill lessons into notes/, prune index.md, and update features.md", arity: Arity::Body, arg: ArgSource::Quark, listed: false },
    Command { name: "migration-deprecation", detail: "Design and execute safe multi-crate API deprecations and shims", arity: Arity::Body, arg: ArgSource::Quark, listed: true },
    Command { name: "deprecate", detail: "Design and execute safe multi-crate API deprecations and shims", arity: Arity::Body, arg: ArgSource::Quark, listed: false },
    Command { name: "benchmarking", detail: "Measure empirical performance, latency, and throughput deltas", arity: Arity::Body, arg: ArgSource::Quark, listed: true },
    Command { name: "benchmark", detail: "Measure empirical performance, latency, and throughput deltas", arity: Arity::Body, arg: ArgSource::Quark, listed: false },
    Command { name: "doc-drift-audit", detail: "Audit features.md, CLI tables, and docs against live symbol call sites", arity: Arity::Body, arg: ArgSource::Quark, listed: true },
    Command { name: "upgrade", detail: "Audit and safely upgrade project dependencies by semver risk tier (/upgrade [--check | --major <pkg>])", arity: Arity::Body, arg: ArgSource::Quark, listed: true },
    Command { name: "review", detail: "Request peer review on active branch before merge gate", arity: Arity::Body, arg: ArgSource::Quark, listed: true },
    Command { name: "replay", detail: "Step backwards through historical field events", arity: Arity::Line, arg: ArgSource::None, listed: true },
    Command { name: "fork-field", detail: "Fork a new session from a historical event ID", arity: Arity::Line, arg: ArgSource::None, listed: true },
    Command { name: "reboot", detail: "Force-restart a resident quark (e.g. /reboot @Quark or /reboot all)", arity: Arity::Line, arg: ArgSource::Quark, listed: true },
    Command { name: "approve", detail: "Approve a pending permission request (e.g. /approve @worker or /approve @worker remember)", arity: Arity::Line, arg: ArgSource::Quark, listed: true },
    Command { name: "deny", detail: "Deny a pending permission request (e.g. /deny @worker)", arity: Arity::Line, arg: ArgSource::Quark, listed: true },
    Command { name: "toggle", detail: "Park or unpark a quark — keeps the seat, skips its turns (e.g. /toggle @Quark)", arity: Arity::Line, arg: ArgSource::Quark, listed: true },
    Command { name: "bench", detail: "Temporarily bench a quark for a duration (e.g. /bench @Quark 2d quota limit)", arity: Arity::Line, arg: ArgSource::Quark, listed: true },
    Command { name: "unbench", detail: "Clear an active cooldown/bench on a quark (e.g. /unbench @Quark)", arity: Arity::Line, arg: ArgSource::Quark, listed: true },
    Command { name: "rename", detail: "Name the current session (e.g. /rename bugfix-router)", arity: Arity::Line, arg: ArgSource::None, listed: true },
    Command { name: "resume", detail: "Reopen an archived session as the live one (e.g. /resume bugfix-router)", arity: Arity::Line, arg: ArgSource::Session, listed: true },
    Command { name: "limit", detail: "Set custom energy token limit for a seat (e.g. /limit @Quark 1000000)", arity: Arity::Line, arg: ArgSource::Quark, listed: true },
    Command { name: "reset-energy", detail: "Reset used token ledger for a seat or all (e.g. /reset-energy @Quark or /reset-energy all)", arity: Arity::Line, arg: ArgSource::Quark, listed: true },
    Command { name: "learn", detail: "Pin a lesson into this repo's nucleus (e.g. /learn always run cargo fmt first)", arity: Arity::Body, arg: ArgSource::None, listed: true },
    Command { name: "learn-global", detail: "Pin a lesson into your global nucleus, across every repo", arity: Arity::Body, arg: ArgSource::None, listed: true },
    Command { name: "learn-std-model", detail: "Add a standard law to this repo (appends to laws.md, never edits the Standard Model)", arity: Arity::Body, arg: ArgSource::None, listed: true },
    Command { name: "learn-std-model-global", detail: "Add a standard law across every repo you run Hadron in", arity: Arity::Body, arg: ArgSource::None, listed: true },
    Command { name: "gate-status", detail: "Show which branch the merge gate is running, since when, and time left", arity: Arity::None, arg: ArgSource::None, listed: true },
    Command { name: "abandon", detail: "Archive-tag then discard a quark's pending branch (e.g. /abandon @Quark, then /abandon @Quark confirm to force)", arity: Arity::Line, arg: ArgSource::Quark, listed: true },
    Command { name: "status", detail: "Show status (permission mode, current-field session tokens, quota, branch state) for a seat or global", arity: Arity::Line, arg: ArgSource::Quark, listed: true },
    Command { name: "mode", detail: "Set permission mode (ask, write, auto, bypass) for a seat or global default", arity: Arity::Line, arg: ArgSource::Quark, listed: true },
    Command { name: "whoami", detail: "Show active orchestrator, workspace root, and field path", arity: Arity::None, arg: ArgSource::None, listed: true },
    Command { name: "nucleus", detail: "Show nucleus index size vs resolved budget, or run subcommands (sync | search <query> | note <slug>)", arity: Arity::Line, arg: ArgSource::None, listed: true },
    Command { name: "health", detail: "Show daemon PID, daemon process state, repo root, and worktree count", arity: Arity::None, arg: ArgSource::None, listed: true },
    Command { name: "sessions", detail: "List archived sessions with labels", arity: Arity::None, arg: ArgSource::None, listed: true },
    Command { name: "clear-history", detail: "Delete all archived sessions while preserving token usage ledger", arity: Arity::None, arg: ArgSource::None, listed: true },
    Command { name: "spend", detail: "Show spend per seat over a window: today (session), week, or all (e.g. /spend @Quark week)", arity: Arity::Line, arg: ArgSource::Quark, listed: true },
    Command { name: "budget", detail: "View or configure session USD cost budget cap: /budget [status|<usd>|warn <pct>|clear]", arity: Arity::Line, arg: ArgSource::None, listed: true },
    Command { name: "find", detail: "Filter chat messages live in place (or press Ctrl+F; Esc to clear)", arity: Arity::Line, arg: ArgSource::None, listed: true },
    Command { name: "search", detail: "Alias for /find: filter chat messages live in place", arity: Arity::Line, arg: ArgSource::None, listed: false },
    Command { name: "diff", detail: "Summarize a seat's branch diff against the default branch, or the working tree if no seat is given", arity: Arity::Line, arg: ArgSource::Quark, listed: true },
    Command { name: "export", detail: "Export the current session (or a named archived session) as a Markdown transcript", arity: Arity::Line, arg: ArgSource::None, listed: true },
    Command { name: "add-skill", detail: "Add a custom skill (e.g. /add-skill @path/to/file.md, or /add-skill my-skill then paste the file content)", arity: Arity::Body, arg: ArgSource::File, listed: true },
    Command { name: "retry", detail: "Re-dispatch the last failed message or turn for a seat or global", arity: Arity::Line, arg: ArgSource::Quark, listed: true },
    Command { name: "doctor", detail: "Run automated system diagnostics on daemon, locks, nucleus, fonts, and git worktrees", arity: Arity::None, arg: ArgSource::None, listed: true },
    Command { name: "bridge", detail: "Manage Antigravity Python bridge dependencies (status | update)", arity: Arity::Line, arg: ArgSource::None, listed: true },
    Command { name: "cli", detail: "Manage CLI quark binary versions: /cli [status | update [@Quark | all]]", arity: Arity::Line, arg: ArgSource::Quark, listed: true },
    Command { name: "prune", detail: "Preview or clean up merged/patch-equivalent quark branches (/prune [confirm [--patch-equivalent]])", arity: Arity::Line, arg: ArgSource::None, listed: true },
    Command { name: "compact-nucleus", detail: "Audit and compact nucleus index against target budget limit", arity: Arity::Line, arg: ArgSource::None, listed: true },
    Command { name: "stop", detail: "Stop a quark's in-flight turn and clear its queued work (e.g. /stop @Quark or /stop all)", arity: Arity::Line, arg: ArgSource::Quark, listed: true },
    Command { name: "kill", detail: "Immediately force-kill a quark's subprocess group", arity: Arity::Line, arg: ArgSource::Quark, listed: false },
    Command { name: "gate-cancel", detail: "Check active merge-gate runs and show how to stop or abandon them", arity: Arity::None, arg: ArgSource::None, listed: true },
    Command { name: "revert", detail: "Revert the last landed commit on main via git revert", arity: Arity::Line, arg: ArgSource::None, listed: true },
    Command { name: "unabandon", detail: "Restore an archived branch from its archive tag", arity: Arity::Line, arg: ArgSource::None, listed: true },
    Command { name: "preview-rebase", detail: "Dry-run rebase inspection of a quark branch onto main to preview incoming conflicts", arity: Arity::Line, arg: ArgSource::Quark, listed: true },
    Command { name: "theme", detail: "Switch color theme preset (e.g. /theme daylight, /theme oled, /theme tokyo, /theme obsidian)", arity: Arity::Line, arg: ArgSource::Theme, listed: true },
    Command { name: "stats", detail: "Switch to telemetry and token spend statistics tab", arity: Arity::None, arg: ArgSource::None, listed: true },
    Command { name: "eval", detail: "Run offline trajectory evaluation over the current field, N recent archives, or multi-session trend (/eval [--recent <N>|--trend [N]|<N>])", arity: Arity::Line, arg: ArgSource::None, listed: true },
    Command { name: "team", detail: "Display active swarm roster, models, and seats, or broadcast a prompt to @team", arity: Arity::Body, arg: ArgSource::None, listed: true },
    Command { name: "team-review", detail: "Multi-quark peer review board across security, architecture, and simplicity", arity: Arity::Body, arg: ArgSource::Quark, listed: true },
    Command { name: "bakeoff", detail: "Spawn speculative tournament bake-off across competing solutions", arity: Arity::Body, arg: ArgSource::None, listed: true },
    Command { name: "grill-me", detail: "Interactive requirement alignment interview before plan synthesis", arity: Arity::Body, arg: ArgSource::None, listed: true },
    Command { name: "research", detail: "Research a topic or architecture and save findings to .hadron/docs/research/", arity: Arity::Body, arg: ArgSource::None, listed: true },
    Command { name: "home", detail: "Open Quark personal home & telemetry dashboard (e.g. /home @Quark)", arity: Arity::Line, arg: ArgSource::Quark, listed: true },
    Command { name: "note", detail: "View, set, or clear a quark's persistent working notebook (e.g. /note @Quark [text | clear])", arity: Arity::Body, arg: ArgSource::Quark, listed: true },
    Command { name: "mood", detail: "View, set, or clear a quark's mood/vibe badge (e.g. /mood @Quark [mood | clear])", arity: Arity::Line, arg: ArgSource::Quark, listed: true },
    Command { name: "canvas", detail: "Open interactive GPUI canvas preview", arity: Arity::None, arg: ArgSource::None, listed: true },
    Command { name: "intercom", detail: "Cycle local software intercom queue state (no OS audio I/O bridge yet; e.g. /intercom @Quark)", arity: Arity::Line, arg: ArgSource::Quark, listed: true },
    Command { name: "dream", detail: "Trigger an immediate idle workspace maintenance cycle", arity: Arity::None, arg: ArgSource::None, listed: true },
    Command { name: "timelapse", detail: "Generate visual architectural feature time-lapse", arity: Arity::None, arg: ArgSource::None, listed: true },
    Command { name: "radar", detail: "Run human intent drift radar against in-flight git diff (e.g. /radar or /radar @Quark)", arity: Arity::Line, arg: ArgSource::Quark, listed: true },
    Command { name: "baseline", detail: "Snapshot pre-turn baseline test health (Rule 5)", arity: Arity::None, arg: ArgSource::None, listed: true },
    Command { name: "scout", detail: "Spawn ephemeral read-only sub-worker for zero-footprint codebase search", arity: Arity::Body, arg: ArgSource::None, listed: true },
    Command { name: "clip", detail: "Manage shared inter-quark artifact clipboard: /clip [list|put <key> <value>|get <key>|clear]", arity: Arity::Line, arg: ArgSource::None, listed: true },
    Command { name: "template", detail: "Manage and run reusable prompt templates: /template [list|show <slug>|save [--global] <slug> <body>|delete [--global] <slug>|use <slug> [key=val ...]]", arity: Arity::Body, arg: ArgSource::None, listed: true },
];

/// A short kebab-case id for a lesson line: the first few words, lowercased,
/// stripped to alphanumerics and hyphens. Not guaranteed unique — the caller
/// appends a suffix on collision, since uniqueness needs to see the existing index.
pub(crate) fn slugify(text: &str) -> String {
    text.split_whitespace()
        .take(5)
        .collect::<Vec<_>>()
        .join("-")
        .to_lowercase()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-')
        .collect()
}

/// What a memory is FOR, which is not the same as what it says. Four fixed kinds,
/// as an enum rather than a string: the type tells a quark *how* to use the fact,
/// and a fifth spelling arriving by typo would silently mean nothing.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
// `/learn` writes `User` (the human typing a fact directly). The other three are
// the format's contract — what a quark writing a note by hand must choose from —
// so they are spelled once here rather than as free strings in a document.
#[allow(dead_code)]
pub enum MemoryType {
    /// Who the human is — role, expertise, standing preferences.
    User,
    /// Guidance on how to work, including the why behind a correction.
    Feedback,
    /// Ongoing work, goals or constraints not derivable from the code itself.
    Project,
    /// A pointer to something external — a URL, a dashboard, a ticket.
    Reference,
}

impl MemoryType {
    pub fn as_str(self) -> &'static str {
        match self {
            MemoryType::User => "user",
            MemoryType::Feedback => "feedback",
            MemoryType::Project => "project",
            MemoryType::Reference => "reference",
        }
    }
}

/// How long an index hook may be. The index is force-loaded into every prompt of
/// every turn, and `.hadron/nucleus/index.md` reached 46 KB against the engine's
/// 32 KB `NUCLEUS_INDEX_BUDGET` — past which the prompt sends a per-section COUNT
/// and no lesson text at all. An unbounded hook is that failure with extra steps,
/// so the bound lives in the writer.
pub(crate) const HOOK_MAX_CHARS: usize = 100;

/// A one-line, length-bounded hook for the index. Truncation counts CHARACTERS and
/// never bytes — a byte slice into prose lands mid-character and panics (the char
/// boundary rule this file is otherwise full of).
pub(crate) fn hook(text: &str) -> String {
    let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.chars().count() <= HOOK_MAX_CHARS {
        return flat;
    }
    flat.chars().take(HOOK_MAX_CHARS).chain(std::iter::once('…')).collect()
}

/// Flatten a multiline text or markdown string into a clean single line for compact list previews.
/// Replaces newlines and consecutive whitespace with a single space, and strips leading markdown header hashes.
pub(crate) fn flatten_to_single_line(text: &str) -> String {
    let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let trimmed = flat.trim_start_matches('#').trim_start();
    if trimmed.is_empty() {
        flat
    } else {
        trimmed.to_string()
    }
}

/// One nucleus-index line: a POINTER, never the lesson. `- [<slug>](notes/<slug>.md)
/// — <hook>`. Content in the index is a bug — the index is a routing table that every
/// quark pays for on every turn, and the fact belongs in the note the engine never
/// loads until someone opens it.
pub(crate) fn learn_line(slug: &str, hook: &str) -> String {
    format!("- [{slug}](notes/{slug}.md) — {hook}\n")
}

/// Whether appending `new_line` to an index currently `current_len` bytes would push
/// it past `budget_bytes`. Pure, so `/learn`'s write-time refusal (`app/command_helpers.rs` / `app/actions/`)
/// can be unit-tested without touching disk. The budget is checked when the prompt
/// is READ (`prompt::build`); nothing checked it when a line was APPENDED — this is
/// the write-time half, closing the gap a reader alone can only report, never prevent.
pub(crate) fn would_exceed_index_budget(current_len: usize, new_line: &str, budget_bytes: usize) -> bool {
    current_len + new_line.len() > budget_bytes
}

/// The note itself: frontmatter, then the fact. `description` is a **retrieval key**,
/// not a summary — its only job is letting a quark decide whether to open the file,
/// which is what keeps the index short enough to always send.
pub(crate) fn note_body(
    slug: &str,
    description: &str,
    kind: MemoryType,
    fact: &str,
) -> String {
    let kind = kind.as_str();
    let fact = fact.trim();
    format!(
        "---\nname: {slug}\ndescription: {description}\nmetadata:\n  type: {kind}\n---\n\n{fact}\n"
    )
}

/// Look a command up by the name typed after the slash.
#[cfg(test)]
pub fn command(name: &str) -> Option<&'static Command> {
    command_in(name, None)
}

/// Default duration for `/bench <quark>` when omitted.
pub const DEFAULT_BENCH_DURATION: &str = "24h";

/// Parsed arguments for `/bench <quark> [duration] [reason]`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BenchArgs {
    pub target: String,
    pub duration_spec: String,
    pub reason: String,
}

/// Parse `/bench <quark> [duration] [reason]` arguments.
///
/// If `[duration]` is omitted (or the token after `<quark>` does not start with a digit,
/// `-`, or `+` — e.g. `/bench @Quark quota exhausted`), defaults to [`DEFAULT_BENCH_DURATION`]
/// (`"24h"`) and treats the remainder as the bench reason. Numeric/signed tokens (e.g. `2d`,
/// `48h`, `2026-12-02T00:00:00Z`, or invalid `0h`/`-5m`) are forwarded as `duration_spec` so
/// [`hadron_lattice::quota::parse_cooldown_duration`] validates them explicitly.
pub fn parse_bench_args(args: &str) -> Result<BenchArgs, String> {
    let trimmed = args.trim();
    if trimmed.is_empty() {
        return Err(
            "Usage: `/bench @Quark [duration] [reason]` (e.g. `/bench @Quark 2d quota limit`; default `24h`)."
                .to_string(),
        );
    }
    let (target, rest) = match trimmed.find(char::is_whitespace) {
        Some(idx) => (&trimmed[..idx], trimmed[idx..].trim_start()),
        None => (trimmed, ""),
    };
    if rest.is_empty() {
        return Ok(BenchArgs {
            target: target.to_string(),
            duration_spec: DEFAULT_BENCH_DURATION.to_string(),
            reason: String::new(),
        });
    }
    let (second, tail) = match rest.find(char::is_whitespace) {
        Some(idx) => (&rest[..idx], rest[idx..].trim()),
        None => (rest, ""),
    };
    let looks_like_spec = second
        .chars()
        .next()
        .is_some_and(|c| c.is_ascii_digit() || c == '-' || c == '+');
    if looks_like_spec {
        Ok(BenchArgs {
            target: target.to_string(),
            duration_spec: second.to_string(),
            reason: tail.to_string(),
        })
    } else {
        Ok(BenchArgs {
            target: target.to_string(),
            duration_spec: DEFAULT_BENCH_DURATION.to_string(),
            reason: rest.to_string(),
        })
    }
}

/// Compact human-readable countdown from `now` until `until` (e.g. `"2d 3h"`, `"5h 12m"`, `"38m"`, `"<1m"`).
pub fn format_cooldown_remaining(
    until: chrono::DateTime<chrono::Utc>,
    now: chrono::DateTime<chrono::Utc>,
) -> String {
    let secs = (until - now).num_seconds().max(0);
    if secs < 60 {
        return "<1m".to_string();
    }
    let mins = secs / 60;
    if mins >= 24 * 60 {
        let days = mins / (24 * 60);
        let hours = (mins % (24 * 60)) / 60;
        if hours > 0 {
            format!("{days}d {hours}h")
        } else {
            format!("{days}d")
        }
    } else if mins >= 60 {
        let hours = mins / 60;
        let rem = mins % 60;
        if rem > 0 {
            format!("{hours}h {rem}m")
        } else {
            format!("{hours}h")
        }
    } else {
        format!("{mins}m")
    }
}

/// The live chat-filter query while the composer holds `/find …` or `/search …`:
/// `Some("")` for a bare `/find`, `None` for anything else (including `/finder`).
pub fn find_query(input: &str) -> Option<&str> {
    let rest = input.trim_start().strip_prefix('/')?;
    ["find", "search"].iter().find_map(|name| {
        let after = rest.strip_prefix(name)?;
        (after.is_empty() || after.starts_with(char::is_whitespace)).then(|| after.trim())
    })
}

/// Look a command up by the name typed after the slash using pre-cached custom skill names
/// (zero disk I/O on the UI thread).
pub fn command_with_skills(name: &str, custom_skills: &[String]) -> Option<&'static Command> {
    if let Some(cmd) = COMMANDS.iter().find(|c| c.name == name) {
        return Some(cmd);
    }
    if !name.is_empty()
        && !contains_path_escape(name)
        && custom_skills.iter().any(|s| s == name)
    {
        let leaked_name: &'static str = Box::leak(name.to_string().into_boxed_str());
        let cmd = Box::leak(Box::new(Command {
            name: leaked_name,
            detail: "Custom skill procedure",
            arity: Arity::Body,
            arg: ArgSource::Quark,
            listed: true,
        }));
        return Some(cmd);
    }
    None
}

/// Look a command up by the name typed after the slash, including custom skills
/// resolved from `<repo_root>/.hadron/skills/*.md` and `~/.hadron/skills/*.md`.
#[cfg(test)]
pub fn command_in(name: &str, repo_root: Option<&std::path::Path>) -> Option<&'static Command> {
    if let Some(cmd) = COMMANDS.iter().find(|c| c.name == name) {
        return Some(cmd);
    }
    if is_custom_skill_in(name, repo_root) {
        let leaked_name: &'static str = Box::leak(name.to_string().into_boxed_str());
        let cmd = Box::leak(Box::new(Command {
            name: leaked_name,
            detail: "Custom skill procedure",
            arity: Arity::Body,
            arg: ArgSource::Quark,
            listed: true,
        }));
        return Some(cmd);
    }
    None
}

fn custom_skill_dirs(repo_root: Option<&std::path::Path>) -> Vec<std::path::PathBuf> {
    let mut dirs = Vec::new();
    if let Some(root) = repo_root {
        dirs.push(root.join(".hadron").join("skills"));
    }
    if let Ok(cwd) = std::env::current_dir() {
        let cwd_skills = cwd.join(".hadron").join("skills");
        if !dirs.contains(&cwd_skills) {
            dirs.push(cwd_skills);
        }
    }
    if let Some(root) = repo_root {
        if let Some(wsl_dir) = crate::wsl::wsl_skills_dir_for_field(root) {
            if !dirs.contains(&wsl_dir) {
                dirs.push(wsl_dir);
            }
        }
    }
    if let Some(user_dir) = hadron_lattice::user_hadron_dir().map(|d| d.join("skills")) {
        if !dirs.contains(&user_dir) {
            dirs.push(user_dir);
        }
    }
    dirs
}

/// Return all discovered custom skill names (`*.md` stems and `name:` front-matter ids).
pub fn custom_skill_names(repo_root: Option<&std::path::Path>) -> Vec<String> {
    let mut seen = std::collections::HashSet::new();
    let mut names = Vec::new();
    for dir in custom_skill_dirs(repo_root) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().is_some_and(|e| e == "md") {
                if let Some(stem) = path.file_stem().and_then(|s| s.to_str()) {
                    if seen.insert(stem.to_string()) {
                        names.push(stem.to_string());
                    }
                }
                if let Ok(content) = hadron_lattice::json_store::read_bounded_utf8(
                    &path,
                    crate::sys::MAX_WORKSPACE_FILE_BYTES,
                ) {
                    let (front, _) = hadron_gluon::skills::split_front_matter(&content);
                    if let Some(id) = front.and_then(|f| hadron_gluon::skills::front_matter_value(f, "name")) {
                        if seen.insert(id.to_string()) {
                            names.push(id.to_string());
                        }
                    }
                }
            }
        }
    }
    names.sort();
    names
}

/// Pure check whether `name` is a safe custom skill identifier present in `custom_skills`.
pub fn is_custom_skill_in_list(name: &str, custom_skills: &[String]) -> bool {
    if name.is_empty() || contains_path_escape(name) {
        return false;
    }
    custom_skills.iter().any(|s| s == name)
}

#[cfg(test)]
pub fn is_custom_skill_in(name: &str, repo_root: Option<&std::path::Path>) -> bool {
    if name.is_empty() || contains_path_escape(name) {
        return false;
    }
    for dir in custom_skill_dirs(repo_root) {
        if dir.join(format!("{name}.md")).exists() {
            return true;
        }
    }
    custom_skill_names(repo_root).iter().any(|s| s == name)
}

/// The markdown `/help` prints.
///
/// Pure and here rather than in the handler so the property that makes it safe to
/// print is testable: it must contain **no line beginning with `@`**. `/help` is
/// posted by `Actor::Gluon`, and the only way such an event reaches a seat is an
/// addressee parsed out of the body — so a stray leading mention would turn the
/// help text into a dispatch.
#[cfg(test)]
pub fn help_body() -> String {
    help_body_with_skill_ids(&[])
}

/// The markdown `/help` prints using a pre-scanned list of custom skill IDs (zero disk I/O).
pub fn help_body_with_skill_ids(custom_skills: &[String]) -> String {
    let mut out = String::from("**Chat commands**\n\n");
    for c in COMMANDS.iter().filter(|c| c.listed) {
        let arg = match (c.name, c.arity) {
            (_, Arity::None) => "",
            ("add-skill", Arity::Body) => " <name> (then paste the file content on the following lines)",
            (_, Arity::Line | Arity::Body) => " <…>",
        };
        out.push_str(&format!("- `/{}{}` — {}\n", c.name, arg, c.detail));
    }
    let mut custom: Vec<&str> = custom_skills
        .iter()
        .map(String::as_str)
        .filter(|name| !COMMANDS.iter().any(|c| c.name == *name))
        .collect();
    custom.sort_unstable();
    custom.dedup();
    if !custom.is_empty() {
        out.push_str("\n**Custom Skills**\n\n");
        for name in custom {
            out.push_str(&format!("- `/{name} <…>` — Custom skill procedure\n"));
        }
    }
    out.push_str(
        "\n**Markdown, Callouts & Media**\n\n\
         - Callout cards: fenced `note`, `info`, `tip`, `warning`, `danger`, `success`, `important`, or `style-<color> [Title]` blocks, plus GitHub alerts (`> [!NOTE]`, `> [!TIP]`, `> [!IMPORTANT]`, `> [!WARNING]`, `> [!CAUTION]`).\n\
         - Images & files: paste screenshots (`Ctrl+V` / `Cmd+V`), drag-and-drop images or workspace files into chat, use the `Attach` button, or right-click files in the File Tree (`Mention @path in Chat`).\n\
         - Code blocks: 36+ tree-sitter languages, 100+ aliases, and lexical fallback highlighting with language + line-count badges.\n\
         \nA command may start any line, not just the first — so you can write a \
         paragraph and put the command underneath it. Inside a ``` fence it stays \
         plain text.\n",
    );
    out
}

/// The markdown `/help` prints, including any custom skills discovered in `repo_root`
/// or `~/.hadron/skills/`.
#[cfg(test)]
pub fn help_body_with_skills(repo_root: Option<&std::path::Path>) -> String {
    let custom = custom_skill_names(repo_root);
    help_body_with_skill_ids(&custom)
}

/// The exact prefix `engine::run.rs`'s superseded-assignment arm posts before it
/// blocks the dispatch loop on the merge gate — see the "The Gate Runs an
/// Untrusted Command on the Dispatch Path" invariant. Matched literally rather
/// than with a regex: it is one `format!` call in one place, and a change there
/// should break this parser loudly (a test pins the exact shape) rather than
/// silently stop matching.
const GATING_PREFIX: &str = "gating `";
const GATING_ASSIGNMENT_OF: &str = "assignment of `";

/// `/gate-status`'s answer, built by re-reading the field rather than asking the
/// daemon: the chamber has no live channel into the engine's in-memory state, and
/// the gate's own notice (`GATING_PREFIX`) plus every completion message it can
/// produce (landed / already-landed / conflicted / hand-back) all quote the
/// branch name in backticks — so "still running" is exactly "a gating notice with
/// no later message mentioning that branch".
///
/// `now` and `deadline` are parameters rather than read from the clock/constant
/// here so the function stays pure and testable against synthetic events.
struct GateNotice {
    ts: chrono::DateTime<chrono::Utc>,
    branch: String,
    quark: Option<String>,
}

fn parse_gate_notices(events: &[hadron_lattice::Event]) -> Vec<GateNotice> {
    use hadron_lattice::Kind;
    let mut notices = Vec::new();
    for e in events {
        let Kind::Message { body } = &e.kind else { continue };
        let Some(rest) = body.strip_prefix(GATING_PREFIX) else { continue };
        let Some(branch_end) = rest.find('`') else { continue };
        let branch = rest[..branch_end].to_string();
        let quark = rest.find(GATING_ASSIGNMENT_OF).and_then(|q_start| {
            let after = &rest[q_start + GATING_ASSIGNMENT_OF.len()..];
            let q_end = after.find('`')?;
            Some(after[..q_end].to_string())
        });
        notices.push(GateNotice {
            ts: e.ts,
            branch,
            quark,
        });
    }
    notices
}

fn is_gate_notice_active(events: &[hadron_lattice::Event], notice: &GateNotice) -> bool {
    use hadron_lattice::Kind;
    let quoted = format!("`{}`", notice.branch);
    !events.iter().any(|e| {
        e.ts > notice.ts
            && matches!(&e.kind, Kind::Message { body }
                if body.contains(&quoted) && !body.starts_with(GATING_PREFIX))
    })
}

pub fn gate_status_body(
    events: &[hadron_lattice::Event],
    now: chrono::DateTime<chrono::Utc>,
    deadline: std::time::Duration,
) -> String {
    let notices: Vec<GateNotice> = parse_gate_notices(events)
        .into_iter()
        .filter(|n| n.quark.is_some())
        .collect();

    if notices.is_empty() {
        return "No merge gate has run yet this session.".to_string();
    }

    // A notice is "still running" when no message AFTER it names its branch —
    // every terminal outcome (landed, already-landed, conflicted, handed back)
    // quotes the branch, so a mention closes it out regardless of which one fired.
    let active: Vec<&GateNotice> = notices
        .iter()
        .filter(|n| is_gate_notice_active(events, n))
        .collect();

    if active.is_empty() {
        return "No merge gate is currently running.".to_string();
    }

    let mut out = String::from("**Merge gate status**\n\n");
    for n in active {
        let quark = n.quark.as_deref().unwrap_or("quark");
        let elapsed = (now - n.ts).to_std().unwrap_or_default();
        if elapsed > deadline {
            out.push_str(&format!(
                "- `{}` (a previous assignment of `{}`) — no outcome recorded — the daemon probably restarted\n",
                n.branch,
                quark,
            ));
        } else {
            let remaining = deadline - elapsed;
            out.push_str(&format!(
                "- `{}` (a previous assignment of `{}`) — running {}s, {}s left of {}s\n",
                n.branch,
                quark,
                elapsed.as_secs(),
                remaining.as_secs(),
                deadline.as_secs(),
            ));
        }
    }
    out
}

/// Longest line `skills_body` will emit. The chat column is narrow, and a
/// reference line that has to be scrolled sideways answers nothing.
const SKILL_LINE_MAX: usize = 110;

/// Minimum character budget required before appending a clipped description to
/// a `/skills` row; avoids emitting noisy `" — …"` stubs on long id+trigger rows.
const SKILL_DESC_MIN_ROOM: usize = 8;

/// Clip to `max` CHARACTERS (not bytes) and mark the cut.
///
/// `chars().take()` cannot split a multi-byte character, which is the crash
/// class this whole file is built around — a byte-slice `&s[..max]` here would
/// panic on the first skill description containing an em dash, and most of them
/// contain one.
fn clip(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_string();
    }
    let kept: String = s.chars().take(max.saturating_sub(1)).collect();
    format!("{}…", kept.trim_end())
}

/// Format a single `/skills` row bounded to [`SKILL_LINE_MAX`] characters when
/// the skill `id` itself fits.
fn format_skill_row(id: &str, description: Option<&str>, trigger: Option<&str>) -> String {
    let base = format!("- **{id}**");
    let prefix = match trigger.map(str::trim).filter(|t| !t.is_empty()) {
        Some(t) => {
            // ` — ` (3) + two backticks (2) = 5 framing chars around the trigger.
            let trig_room = SKILL_LINE_MAX.saturating_sub(base.chars().count() + 5);
            if trig_room >= 4 {
                format!("{base} — `{}`", clip(t, trig_room))
            } else {
                base
            }
        }
        None => base,
    };
    match description.map(str::trim).filter(|d| !d.is_empty()) {
        Some(d) => {
            let room = SKILL_LINE_MAX.saturating_sub(prefix.chars().count() + 3);
            if room >= SKILL_DESC_MIN_ROOM {
                format!("{prefix} — {}\n", clip(d, room))
            } else {
                format!("{prefix}\n")
            }
        }
        None => format!("{prefix}\n"),
    }
}

/// The markdown `/skills` prints: one compact line per skill — its id, the
/// phrase that selects it, and a short gloss.
///
/// Only the **canonical** trigger is shown, not all of them, and each row is
/// clipped to [`SKILL_LINE_MAX`] characters. There is no total-output ceiling
/// so adding built-in or local custom skills never drops rows or trips an
/// arbitrary character cap.
///
/// Pure, so the line-length property is testable against the real corpus rather
/// than eyeballed — see `the_skills_list_fits_the_chat_column`.
pub fn skills_body(rows: &[(&str, Option<&str>, Option<&str>)]) -> String {
    let mut out = format!("**Skills** — {} loaded\n\n", rows.len());
    for (id, description, trigger) in rows {
        out.push_str(&format_skill_row(id, *description, *trigger));
    }
    out.push_str("\nThe engine picks the skill from your task text — the phrase above selects it.\n");
    out
}

/// Parse `/mode` arguments into `(Mode, Option<seat_name>)`.
pub fn parse_mode_arg(args: &str) -> Option<(hadron_lattice::Mode, Option<&str>)> {
    let parts: Vec<&str> = args.trim().split_whitespace().collect();
    if parts.is_empty() {
        return None;
    }
    let parse_mode = |s: &str| match s.to_lowercase().as_str() {
        "ask" => Some(hadron_lattice::Mode::Ask),
        "write" => Some(hadron_lattice::Mode::Write),
        "auto" => Some(hadron_lattice::Mode::Auto),
        "bypass" => Some(hadron_lattice::Mode::Bypass),
        _ => None,
    };

    if parts.len() == 1 {
        let mode = parse_mode(parts[0])?;
        Some((mode, None))
    } else {
        if let Some(mode) = parse_mode(parts[0]) {
            let seat = parts[1].trim_start_matches('@');
            Some((mode, if seat.is_empty() { None } else { Some(seat) }))
        } else if let Some(mode) = parse_mode(parts[1]) {
            let seat = parts[0].trim_start_matches('@');
            Some((mode, if seat.is_empty() { None } else { Some(seat) }))
        } else {
            None
        }
    }
}

/// Format status output for `/status`.
pub fn status_body(
    roster: &[crate::model::RosterRow],
    global_mode: hadron_lattice::Mode,
    target: Option<&str>,
    repo_root: &std::path::Path,
) -> String {
    let mut out = String::from("**System & Seat Status**\n\n");
    out.push_str(&format!("- **Global Permission Mode**: `{:?}`\n", global_mode));
    out.push_str("- **Token Window**: CURRENT-FIELD window (tokens in active field.jsonl)\n\n");

    let targets: Vec<&crate::model::RosterRow> = if let Some(t) = target {
        let trimmed = t.trim_start_matches('@');
        roster
            .iter()
            .filter(|r| r.id.eq_ignore_ascii_case(trimmed) || r.display_name.as_deref().map_or(false, |d| d.eq_ignore_ascii_case(trimmed)))
            .collect()
    } else {
        roster.iter().filter(|r| r.adopted).collect()
    };

    if targets.is_empty() {
        if let Some(t) = target {
            out.push_str(&format!("No seat on roster matches `{t}`.\n"));
        } else {
            out.push_str("No adopted seats on roster.\n");
        }
    } else {
        for r in targets {
            let mode_str = if r.mode_is_override {
                format!("`{:?}` (override)", r.mode)
            } else {
                format!("`{:?}` (inherited)", r.mode)
            };
            let wt_path = hadron_gluon::worktree::trees_dir(repo_root).join(&r.id);
            let branch_str = if wt_path.exists() {
                let base = hadron_gluon::worktree::default_branch(repo_root);
                match crate::vcs::commits_ahead(&wt_path, &base) {
                    Some(n) => format!("{n} commit(s) ahead of `{base}`"),
                    None => "worktree active".to_string(),
                }
            } else {
                "no worktree".to_string()
            };
            out.push_str(&format!(
                "- **@{}** ({}) — mode: {}, session tokens: {} (CURRENT-FIELD window), branch: {}\n",
                r.id,
                r.display_name.as_deref().unwrap_or(&r.id),
                mode_str,
                r.tokens,
                branch_str,
            ));
        }
    }
    out
}

/// Format `/whoami` output.
pub fn whoami_body(
    roster: &[crate::model::RosterRow],
    repo_root: &std::path::Path,
    field_path: &std::path::Path,
) -> String {
    let orchestrator = roster
        .iter()
        .find(|r| r.flavor == Some(hadron_lattice::Flavor::Orchestrator))
        .map(|r| format!("@{} ({})", r.id, r.display_name.as_deref().unwrap_or(&r.id)))
        .unwrap_or_else(|| "@orchestrator".to_string());

    format!(
        "**Whoami**\n\n\
         - **Orchestrator**: {}\n\
         - **Workspace Root**: `{}`\n\
         - **Field Path**: `{}`\n",
        orchestrator,
        repo_root.display(),
        field_path.display()
    )
}

/// Format `/team` output showing active swarm roster, models, and seats.
pub fn team_body(roster: &[crate::model::RosterRow]) -> String {
    let mut out = String::from("**Swarm Team Roster**\n\n");
    let adopted: Vec<&crate::model::RosterRow> = roster.iter().filter(|r| r.adopted).collect();
    let catalogue_count = roster.iter().filter(|r| !r.adopted).count();

    if adopted.is_empty() {
        out.push_str("No active seats adopted for this repository.\n");
    } else {
        for r in adopted {
            let role = match r.flavor {
                Some(hadron_lattice::Flavor::Orchestrator) => "orchestrator",
                Some(hadron_lattice::Flavor::Worker) => "worker",
                None => "unassigned",
            };
            let base_model = r.model_label();
            let model_str = if !base_model.is_empty() {
                match r.effort.as_deref().filter(|e| !e.is_empty()) {
                    Some(effort) => format!("{base_model} ({effort})"),
                    None => base_model,
                }
            } else if !r.vendor.is_empty() {
                r.vendor.clone()
            } else {
                "default".to_string()
            };
            let status_str = if !r.enabled {
                "parked".to_string()
            } else {
                format!("{:?}", r.state).to_lowercase()
            };
            out.push_str(&format!(
                "- **@{}** ({}) — role: `{}`, model: `{}`, transport: `{:?}`, mode: `{:?}`, status: `{}`\n",
                r.id,
                r.display_name.as_deref().unwrap_or(&r.id),
                role,
                model_str,
                r.transport,
                r.mode,
                status_str,
            ));
        }
    }

    if catalogue_count > 0 {
        out.push_str(&format!(
            "\n*Plus {} unadopted seat(s) available in global catalogue.*\n",
            catalogue_count
        ));
    }
    out
}

/// Format `/nucleus` output.
pub fn nucleus_body(workspace_root: &std::path::Path, budget_bytes: usize) -> String {
    let index_path = workspace_root.join(".hadron").join("nucleus").join("index.md");
    let notes_dir = workspace_root.join(".hadron").join("nucleus").join("notes");

    let (index_bytes, lessons_count) = if let Ok(content) =
        hadron_lattice::json_store::read_bounded_utf8(
            &index_path,
            crate::workspace_io::MAX_NUCLEUS_DOC_BYTES,
        )
    {
        let bytes = content.len();
        // The ENGINE's predicate, not a local one — `/nucleus` and the over-budget
        // summary must agree on what counts, or the command is a second opinion.
        let lessons = content
            .lines()
            .filter(|l| hadron_gluon::nucleus_status::is_lesson_line(l))
            .count();
        (bytes, lessons)
    } else {
        (0, 0)
    };

    let notes_count = std::fs::read_dir(&notes_dir)
        .map(|rd| {
            rd.filter_map(Result::ok)
                .filter(|e| e.path().extension().map_or(false, |ext| ext == "md"))
                .count()
        })
        .unwrap_or(0);

    let pct = if budget_bytes > 0 {
        (index_bytes as f64 / budget_bytes as f64) * 100.0
    } else {
        0.0
    };

    format!(
        "**Nucleus Index**\n\n\
         - **Index Path**: `{}`\n\
         - **Size**: {} B / {} B ({:.1}% of resolved budget)\n\
         - **Lessons**: {}\n\
         - **Notes**: {}\n",
        index_path.display(),
        index_bytes,
        budget_bytes,
        pct,
        lessons_count,
        notes_count
    )
}

/// Format `/health` output.
pub fn health_body(
    daemon_pid: Option<u32>,
    pid_alive: bool,
    repo_root: &std::path::Path,
    worktree_count: usize,
) -> String {
    let daemon_str = match daemon_pid {
        Some(pid) if pid_alive => format!("`{pid}` (running, `hadron-gluon`)"),
        Some(pid) => format!("`{pid}` (dead/stale PID)"),
        None => "none (stopped)".to_string(),
    };
    let build_stamp = hadron_gluon::adapter::prompt::daemon_build_stamp();

    format!(
        "**System Health**\n\n\
         - **Daemon PID**: {}\n\
         - **Build**: `{}`\n\
         - **Repo Root**: `{}`\n\
         - **Worktrees**: {}\n",
        daemon_str,
        build_stamp,
        repo_root.display(),
        worktree_count
    )
}

/// Format `/doctor` diagnostic suite output using default bundled fonts.
pub fn doctor_body(repo_root: &std::path::Path, roster: &[crate::model::RosterRow]) -> String {
    doctor_body_with_fonts(repo_root, roster, crate::fonts::UI_FAMILY, crate::fonts::MONO_FAMILY)
}

/// Format `/doctor` diagnostic suite output with the active configured UI and monospace font families.
pub fn doctor_body_with_fonts(
    repo_root: &std::path::Path,
    roster: &[crate::model::RosterRow],
    ui_font: &str,
    mono_font: &str,
) -> String {
    let mut out = String::from("**Hadron Diagnostics System Report**\n\n");

    // 1. Daemon lock check
    let lock_path = repo_root.join(".hadron").join("gluon.lock");
    let daemon_status = match crate::sys::read_lock_pid(&lock_path) {
        Some(pid) if hadron_lattice::sys::inspect::is_process_alive_in_dir(pid, repo_root) => format!("[ok] Daemon PID `{pid}` running (`gluon.lock`)"),
        Some(pid) => format!("[warn] Stale daemon PID `{pid}` in `gluon.lock` (process inactive)"),
        None => format!("[warn] No active daemon PID found in `gluon.lock`"),
    };
    out.push_str(&format!("- **Daemon**: {}\n", daemon_status));

    // 2. Nucleus index budget check
    let index_path = repo_root.join(".hadron").join("nucleus").join("index.md");
    let index_bytes = std::fs::metadata(&index_path).map(|m| m.len()).unwrap_or(0);
    let team = hadron_lattice::load_team_for_repo(repo_root);
    let budget_bytes = hadron_gluon::nucleus_status::resolve_budget_bytes(&team);
    let budget_kb = budget_bytes / 1024;
    let nucleus_status = if (index_bytes as usize) <= budget_bytes {
        format!("[ok] `index.md` size is {index_bytes} B (within {budget_kb} KB budget)")
    } else {
        format!("[fail] `index.md` size is {index_bytes} B (exceeds {budget_kb} KB budget!)")
    };
    out.push_str(&format!("- **Nucleus**: {}\n", nucleus_status));

    // 3. Configured font validation (One Font Family invariant + bundled Regular/Bold check)
    let ui_trimmed = ui_font.trim();
    let mono_trimmed = mono_font.trim();
    let font_status = if ui_trimmed.is_empty() || mono_trimmed.is_empty() {
        format!("[warn] Empty font family configured (UI: `{ui_trimmed}`, Mono: `{mono_trimmed}`)")
    } else if ui_trimmed.contains(',') || mono_trimmed.contains(',') {
        format!(
            "[warn] Comma-separated font stack violates GPUI single-family rule (UI: `{ui_trimmed}`, Mono: `{mono_trimmed}`)"
        )
    } else {
        let ui_kind = if crate::fonts::BUNDLED_UI_FAMILIES.contains(&ui_trimmed) {
            "bundled Regular+Bold"
        } else {
            "custom system font"
        };
        let mono_kind = if crate::fonts::BUNDLED_MONO_FAMILIES.contains(&mono_trimmed) {
            "bundled Regular+Bold"
        } else {
            "custom system font"
        };
        format!("[ok] UI `{ui_trimmed}` ({ui_kind}) · Mono `{mono_trimmed}` ({mono_kind})")
    };
    out.push_str(&format!("- **Fonts**: {}\n", font_status));

    // 4. Active seats
    let active_seats = roster.iter().filter(|r| r.adopted).count();
    out.push_str(&format!("- **Seats**: [ok] {} active roster seat(s) verified\n", active_seats));

    // 5. Build target directory
    let update_build = hadron_lattice::user_hadron_dir().map(|d| d.join("update").join("build"));
    let build_status = if let Some(path) = update_build {
        if path.exists() {
            format!("[warn] Build directory present at `{}`", path.display())
        } else {
            format!("[ok] Build target directory clean")
        }
    } else {
        format!("[ok] User hadron dir clean")
    };
    out.push_str(&format!("- **Build Target**: {}\n", build_status));

    out
}

/// Compacts `.hadron/nucleus/index.md` by removing orphan pointers pointing to non-existent notes.
pub fn compact_nucleus_index(workspace_root: &std::path::Path, _target_arg: &str) -> String {
    let index_path = workspace_root.join(".hadron").join("nucleus").join("index.md");
    let notes_dir = workspace_root.join(".hadron").join("nucleus").join("notes");

    let content = match hadron_lattice::json_store::read_bounded_utf8(
        &index_path,
        crate::workspace_io::MAX_NUCLEUS_DOC_BYTES,
    ) {
        Ok(c) => c,
        Err(e) => return format!("Could not read nucleus index at `{}`: {e}", index_path.display()),
    };

    let orig_bytes = content.len();
    let lines: Vec<&str> = content.lines().collect();
    let orig_lines = lines.len();
    let mut kept_lines = Vec::new();
    let mut pruned_count = 0;

    for line in lines {
        if hadron_gluon::nucleus_status::is_lesson_line(line) {
            if let Some(start) = line.find("(notes/") {
                if let Some(end) = line[start..].find(".md)") {
                    let slug = &line[start + 7..start + end];
                    let note_file = notes_dir.join(format!("{slug}.md"));
                    if !note_file.exists() {
                        pruned_count += 1;
                        continue;
                    }
                }
            }
        }
        kept_lines.push(line);
    }

    let uncompacted = if kept_lines.is_empty() {
        String::new()
    } else {
        format!("{}\n", kept_lines.join("\n"))
    };
    let new_content = hadron_lattice::NucleusCompactor::compact_index(&uncompacted);
    let team = hadron_lattice::load_team_for_repo(workspace_root);
    let budget_bytes = hadron_gluon::nucleus_status::resolve_budget_bytes(&team);
    let within_budget = hadron_lattice::NucleusCompactor::check_budget(&new_content, budget_bytes);
    let new_bytes = new_content.len();

    if let Err(e) = hadron_lattice::json_store::write_text_atomic(&index_path, &new_content) {
        return format!("Failed to write compacted index to `{}`: {e}", index_path.display());
    }

    format!(
        "**Nucleus Index Compacted**\n\n\
         - **Lines**: {} -> {}\n\
         - **Orphan Pointers Pruned**: {}\n\
         - **Size**: {} B -> {} B (saved {} B, budget: {} B, within budget: {})\n",
        orig_lines,
        kept_lines.len(),
        pruned_count,
        orig_bytes,
        new_bytes,
        orig_bytes.saturating_sub(new_bytes),
        budget_bytes,
        within_budget
    )
}

/// Format `/sessions` output.
pub fn sessions_body(sessions: &[crate::model::SessionInfo]) -> String {
    if sessions.is_empty() {
        return "No archived sessions found.".to_string();
    }
    let mut out = format!("**Archived Sessions ({})**\n\n", sessions.len());
    for s in sessions {
        if let Some(name) = &s.name {
            out.push_str(&format!("- `{}` — *{}*\n", s.id, name));
        } else {
            out.push_str(&format!("- `{}`\n", s.id));
        }
    }
    out
}

/// Parse `/spend` arguments into `(seat, window)`. Any token matching a window
/// keyword sets the window; any other token (with or without a leading `@`) names
/// the seat. `today` is accepted but is NOT a distinct calendar-day cutoff — no such
/// bucket exists in [`crate::model::StatsWindow`], and adding one would touch the
/// Stats tab's UI cycle (`StatsWindow::ALL`), out of scope for this command — so
/// `today` and `session` both resolve to [`crate::model::StatsWindow::Session`], the
/// live field since the last `/clear`. Absent a window keyword, defaults to `Session`.
pub fn parse_spend_arg(args: &str) -> (Option<&str>, crate::model::StatsWindow) {
    let mut seat = None;
    let mut window = crate::model::StatsWindow::Session;
    for tok in args.trim().split_whitespace() {
        match tok.to_lowercase().as_str() {
            "today" | "day" => window = crate::model::StatsWindow::Day,
            "session" => window = crate::model::StatsWindow::Session,
            "week" => window = crate::model::StatsWindow::Week,
            "month" => window = crate::model::StatsWindow::Month,
            "all" | "alltime" => window = crate::model::StatsWindow::AllTime,
            _ => {
                let s = tok.trim_start_matches('@');
                if !s.is_empty() {
                    seat = Some(s);
                }
            }
        }
    }
    (seat, window)
}

/// Format `/spend` output. `target` narrows to one seat; `None` shows every seat with
/// spend plus the team total. The window is the CURRENT-FIELD-or-wider window
/// [`SessionStats`](crate::model::SessionStats) was folded over — never the ledger's
/// all-time cumulative, which the chamber does not read
/// (`roster-tokens-and-depletion-are-different-windows`).
pub fn spend_body(stats: &crate::model::SessionStats, window_label: &str, target: Option<&str>) -> String {
    let mut out = format!("**Spend — {window_label} window**\n\n");
    let rows: Vec<&(String, crate::model::QuarkStats)> = match target {
        Some(t) => stats.per_quark.iter().filter(|(id, _)| id.eq_ignore_ascii_case(t)).collect(),
        None => stats.per_quark.iter().collect(),
    };
    if rows.is_empty() {
        out.push_str(&format!("No seat matches `{}`.\n", target.unwrap_or("")));
        return out;
    }
    for (id, qs) in &rows {
        let cost = qs.cost_usd.map(|c| format!("${c:.4}")).unwrap_or_else(|| "n/a".to_string());
        out.push_str(&format!(
            "- **@{id}** — {} turn(s), {} fresh token(s), cost {cost}\n",
            qs.turns, qs.fresh
        ));
    }
    if target.is_none() {
        out.push_str(&format!(
            "\n**Team total** — {} turn(s), {} fresh token(s)\n",
            stats.total_turns, stats.total_fresh
        ));
    }
    out
}

/// Format `/diff` output as a per-file summary — never the raw unified diff, which
/// would paste an unbounded blob into the field that every quark re-reads on every
/// later turn.
pub fn diff_body(label: &str, diffs: Option<&[crate::vcs::FileDiff]>) -> String {
    match diffs {
        None => format!("**Diff — {label}**\n\nNo diff available (git call failed, or nothing to diff against).\n"),
        Some(files) if files.is_empty() => format!("**Diff — {label}**\n\nNo changes.\n"),
        Some(files) => {
            let (added, removed) =
                files.iter().fold((0usize, 0usize), |(a, r), f| (a + f.added, r + f.removed));
            let mut out =
                format!("**Diff — {label}** ({} file(s), +{added} \u{2212}{removed})\n\n", files.len());
            for f in files {
                out.push_str(&format!("- `{}` (+{} \u{2212}{})\n", f.path, f.added, f.removed));
            }
            out
        }
    }
}

/// Render a session's chat messages as a standalone Markdown transcript, for `/export`.
/// Only chat rows ([`MessageRow::is_chat`](crate::model::MessageRow::is_chat)) — the
/// Log tab's internal events (status, energy reports) are not part of a human-readable
/// transcript.
pub fn render_session_markdown(messages: &[crate::model::MessageRow]) -> String {
    let mut out = String::new();
    for m in messages.iter().filter(|m| m.is_chat()) {
        let to = m.to.as_deref().unwrap_or("(broadcast)");
        out.push_str(&format!(
            "## {} — {} \u{2192} {}\n\n{}\n\n",
            m.ts.format("%Y-%m-%d %H:%M:%S"),
            m.from,
            to,
            m.body
        ));
    }
    out
}

/// Format `/export`'s confirmation.
pub fn export_body(dest: &std::path::Path, count: usize) -> String {
    format!("**Exported** {count} message(s) to `{}`\n", dest.display())
}

/// The markdown `/theme` prints, using pre-loaded custom themes (zero disk I/O).
pub fn theme_body_with_custom_themes(
    arg: &str,
    current: crate::config::ThemePreset,
    active_custom: Option<(&str, &str)>,
    custom_themes: &[crate::config::ThemeDefinition],
) -> String {
    let trimmed = arg.trim();
    if trimmed.is_empty() {
        let header = if let Some((_, name)) = active_custom {
            format!("**Current Theme:** {name} (custom)\n\n")
        } else {
            format!("**Current Theme:** {}\n\n", current.label())
        };

        let mut out = format!("{header}**Available Presets:**\n");
        for p in crate::config::ThemePreset::ALL {
            let marker = if active_custom.is_none() && p == current {
                " (active)"
            } else {
                ""
            };
            out.push_str(&format!("- `{}` — {}{}\n", p.id(), p.label(), marker));
        }

        if !custom_themes.is_empty() {
            out.push_str("\n**Custom Themes (`~/.hadron/themes/`):**\n");
            for t in custom_themes {
                let is_active = active_custom.map(|(id, _)| id == t.id).unwrap_or(false);
                let marker = if is_active { " (active)" } else { "" };
                out.push_str(&format!("- `{}` — {}{}\n", t.id, t.name, marker));
            }
        }
        out
    } else if let Some(preset) = crate::config::ThemePreset::from_str(trimmed) {
        format!("Theme set to **{}** (`{}`).", preset.label(), preset.id())
    } else if let Some(custom) = custom_themes
        .iter()
        .find(|t| t.id.eq_ignore_ascii_case(trimmed) || t.name.eq_ignore_ascii_case(trimmed))
    {
        format!("Theme set to custom **{}** (`{}`).", custom.name, custom.id)
    } else {
        let mut available: Vec<String> = crate::config::ThemePreset::ALL
            .iter()
            .map(|p| format!("`{}`", p.id()))
            .collect();
        for t in custom_themes {
            available.push(format!("`{}`", t.id));
        }
        format!(
            "Unknown theme preset `{trimmed}`. Available: {}.",
            available.join(", ")
        )
    }
}

/// Usage help for the `/rules` chat command.
pub const RULES_USAGE: &str = "Usage: `/rules [list | add <id> [--warn|--block] [--glob <pattern>] [--exclude <pattern>] [--skip-tests] <regex> [-- <message>] | remove <id> | enable <id> | disable <id> | preset <rust|typescript|python|general> | test <file_path> <sample_line> | settings]`";

/// Parsed subcommand for the `/rules` chat command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RulesSubcommand {
    List,
    Settings,
    Preset { name: String },
    Enable { id: String },
    Disable { id: String },
    Remove { id: String },
    Add(hadron_lattice::gate_rules::ProjectGateRule),
    Test { file_path: String, sample: String },
}

/// Parse arguments passed to `/rules ...` into a typed [`RulesSubcommand`].
pub fn parse_rules_subcommand(args: &str) -> Result<RulesSubcommand, String> {
    let trimmed = args.trim();
    if trimmed.is_empty() {
        return Ok(RulesSubcommand::List);
    }
    let mut split = trimmed.splitn(2, char::is_whitespace);
    let sub = split.next().unwrap_or("").trim().to_ascii_lowercase();
    let rest = split.next().unwrap_or("").trim();

    match sub.as_str() {
        "list" | "ls" => Ok(RulesSubcommand::List),
        "settings" | "manage" | "ui" => Ok(RulesSubcommand::Settings),
        "preset" => {
            let name = rest.split_whitespace().next().unwrap_or("").trim();
            if name.is_empty() {
                return Err("Usage: `/rules preset <rust|typescript|python|general>`".to_string());
            }
            Ok(RulesSubcommand::Preset {
                name: name.to_ascii_lowercase(),
            })
        }
        "enable" => {
            let id = rest.split_whitespace().next().unwrap_or("").trim();
            if id.is_empty() {
                return Err("Usage: `/rules enable <id>`".to_string());
            }
            hadron_lattice::gate_rules::validate_rule_id(id)?;
            Ok(RulesSubcommand::Enable { id: id.to_string() })
        }
        "disable" => {
            let id = rest.split_whitespace().next().unwrap_or("").trim();
            if id.is_empty() {
                return Err("Usage: `/rules disable <id>`".to_string());
            }
            hadron_lattice::gate_rules::validate_rule_id(id)?;
            Ok(RulesSubcommand::Disable { id: id.to_string() })
        }
        "remove" | "delete" | "rm" => {
            let id = rest.split_whitespace().next().unwrap_or("").trim();
            if id.is_empty() {
                return Err("Usage: `/rules remove <id>`".to_string());
            }
            hadron_lattice::gate_rules::validate_rule_id(id)?;
            Ok(RulesSubcommand::Remove { id: id.to_string() })
        }
        "test" => {
            let mut parts = rest.splitn(2, char::is_whitespace);
            let file_path = parts.next().unwrap_or("").trim();
            let sample = parts.next().unwrap_or("").trim();
            if file_path.is_empty() || sample.is_empty() {
                return Err("Usage: `/rules test <file_path> <sample_line>`".to_string());
            }
            Ok(RulesSubcommand::Test {
                file_path: file_path.to_string(),
                sample: sample.to_string(),
            })
        }
        "add" => parse_rules_add_args(rest),
        _ => Err(RULES_USAGE.to_string()),
    }
}

/// Split `/rules add` arguments respecting single and double quotes while preserving
/// regex backslash escapes (only `\"` inside double quotes is unescaped).
fn tokenize_rules_args(input: &str) -> Result<Vec<String>, String> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut in_token = false;
    let mut quote: Option<char> = None;
    let mut chars = input.chars().peekable();

    while let Some(ch) = chars.next() {
        match quote {
            Some(q) => {
                if q == '"' && ch == '\\' && matches!(chars.peek(), Some('"')) {
                    current.push('"');
                    chars.next();
                } else if ch == q {
                    quote = None;
                } else {
                    current.push(ch);
                }
            }
            None => {
                if ch == '"' || ch == '\'' {
                    quote = Some(ch);
                    in_token = true;
                } else if ch.is_whitespace() {
                    if in_token {
                        tokens.push(std::mem::take(&mut current));
                        in_token = false;
                    }
                } else {
                    current.push(ch);
                    in_token = true;
                }
            }
        }
    }

    if quote.is_some() {
        return Err("Unclosed quote in `/rules add` arguments.".to_string());
    }
    if in_token {
        tokens.push(current);
    }
    Ok(tokens)
}

fn parse_rules_add_args(rest: &str) -> Result<RulesSubcommand, String> {
    if rest.is_empty() {
        return Err(
            "Usage: `/rules add <id> [--warn|--block] [--glob <pattern>] [--exclude <pattern>] [--skip-tests] <regex> [-- <message>]`"
                .to_string(),
        );
    }

    let (head, explicit_message) = match rest.find(" -- ") {
        Some(idx) => (&rest[..idx], Some(rest[idx + 4..].trim().to_string())),
        None => (rest, None),
    };

    let tokens = tokenize_rules_args(head)?;
    let Some(id) = tokens.first().map(String::as_str) else {
        return Err("Missing rule ID for `/rules add`.".to_string());
    };
    hadron_lattice::gate_rules::validate_rule_id(id)?;

    let mut severity = hadron_lattice::gate_rules::RuleSeverity::Block;
    let mut path_globs: Vec<String> = Vec::new();
    let mut exclude_globs: Vec<String> = Vec::new();
    let mut skip_tests = false;
    let mut pattern_tokens: Vec<&str> = Vec::new();

    let mut i = 1usize;
    while i < tokens.len() {
        let tok = tokens[i].as_str();
        if pattern_tokens.is_empty() {
            if tok == "--warn" {
                severity = hadron_lattice::gate_rules::RuleSeverity::Warn;
                i += 1;
                continue;
            }
            if tok == "--block" {
                severity = hadron_lattice::gate_rules::RuleSeverity::Block;
                i += 1;
                continue;
            }
            if tok == "--skip-tests" {
                skip_tests = true;
                i += 1;
                continue;
            }
            if let Some(g) = tok.strip_prefix("--glob=") {
                if g.is_empty() {
                    return Err("Flag `--glob=` requires a non-empty glob pattern.".to_string());
                }
                path_globs.push(g.to_string());
                i += 1;
                continue;
            }
            if tok == "--glob" {
                let Some(g) = tokens.get(i + 1).map(String::as_str).filter(|s| !s.is_empty()) else {
                    return Err("Flag `--glob` requires a glob pattern argument.".to_string());
                };
                path_globs.push(g.to_string());
                i += 2;
                continue;
            }
            if let Some(g) = tok.strip_prefix("--exclude=") {
                if g.is_empty() {
                    return Err("Flag `--exclude=` requires a non-empty glob pattern.".to_string());
                }
                exclude_globs.push(g.to_string());
                i += 1;
                continue;
            }
            if tok == "--exclude" {
                let Some(g) = tokens.get(i + 1).map(String::as_str).filter(|s| !s.is_empty()) else {
                    return Err("Flag `--exclude` requires a glob pattern argument.".to_string());
                };
                exclude_globs.push(g.to_string());
                i += 2;
                continue;
            }
        }
        pattern_tokens.push(tok);
        i += 1;
    }

    let pattern = pattern_tokens.join(" ").trim().to_string();
    if pattern.is_empty() {
        return Err(
            "Missing regex pattern. Usage: `/rules add <id> [--warn|--block] [--glob <pattern>] [--exclude <pattern>] [--skip-tests] <regex> [-- <message>]`"
                .to_string(),
        );
    }

    let message = explicit_message
        .filter(|m| !m.is_empty())
        .unwrap_or_else(|| format!("Matched project gate rule `{id}`"));

    let rule = hadron_lattice::gate_rules::ProjectGateRule {
        id: id.to_string(),
        name: id.to_string(),
        enabled: true,
        pattern,
        path_globs,
        exclude_globs,
        skip_tests,
        severity,
        message,
    };
    // Validate regex compiles under gatekeeper's bounded RegexBuilder before accepting.
    hadron_gatekeeper::lint_candidate_diff_with_rules("", std::slice::from_ref(&rule))?;
    Ok(RulesSubcommand::Add(rule))
}

/// Idempotently merge starter preset rules into `file`, skipping any IDs that already exist.
/// Returns `(added_count, skipped_count)`.
pub fn merge_preset_rules(
    file: &mut hadron_lattice::gate_rules::ProjectRulesFile,
    preset_rules: Vec<hadron_lattice::gate_rules::ProjectGateRule>,
) -> (usize, usize) {
    let existing: std::collections::HashSet<String> =
        file.rules.iter().map(|r| r.id.clone()).collect();
    let mut added = 0usize;
    let mut skipped = 0usize;
    for rule in preset_rules {
        if existing.contains(&rule.id) {
            skipped += 1;
        } else {
            file.rules.push(rule);
            added += 1;
        }
    }
    (added, skipped)
}

/// Format `.hadron/rules.json` contents into concise Markdown for `/rules list`.
pub fn format_rules_list_markdown(file: &hadron_lattice::gate_rules::ProjectRulesFile) -> String {
    if file.rules.is_empty() {
        return "**Project Gate Rules (`.hadron/rules.json`)**: _No custom rules configured._\n\n\
                Quick start:\n\
                - `/rules preset rust` (or `typescript`, `python`, `general`)\n\
                - `/rules add no-console --glob src/**/*.ts console\\.log\\( -- Remove console.log`\n\
                - `/rules settings` to manage rules and open the Live Rule Tester"
            .to_string();
    }
    let enabled_count = file.rules.iter().filter(|r| r.enabled).count();
    let mut out = format!(
        "**Project Gate Rules (`.hadron/rules.json`)** — {enabled_count}/{} enabled:\n",
        file.rules.len()
    );
    for rule in &file.rules {
        let sev = match rule.severity {
            hadron_lattice::gate_rules::RuleSeverity::Block => "BLOCK",
            hadron_lattice::gate_rules::RuleSeverity::Warn => "WARN",
        };
        let state = if rule.enabled { "on" } else { "off" };
        let scope = if rule.path_globs.is_empty() {
            "*".to_string()
        } else {
            rule.path_globs.join(", ")
        };
        let tests_note = if rule.skip_tests { " · skip-tests" } else { "" };
        out.push_str(&format!(
            "- **[{sev}]** `{}` ({state} · `{scope}`{tests_note}) — `{}`",
            rule.id, rule.pattern
        ));
        if !rule.message.trim().is_empty() {
            out.push_str(&format!(" — {}", rule.message.trim()));
        }
        out.push('\n');
    }
    out.push_str("\nManage: `/rules test <path> <line>`, `/rules disable <id>`, `/rules settings`.");
    out
}

/// Evaluate a synthetic added-line diff for `file_path` + `sample` purely in memory
/// against built-in invariants and `rules` (zero disk I/O).
pub fn evaluate_live_rule_sample(
    rules: &[hadron_lattice::gate_rules::ProjectGateRule],
    file_path: &str,
    sample: &str,
) -> Result<hadron_gatekeeper::CustomRuleEvaluation, String> {
    let clean_path = file_path.trim().replace('\\', "/");
    let clean_path = clean_path.trim_start_matches("./");
    if clean_path.is_empty() {
        return Err("Provide a sample file path (e.g. `src/app.ts`).".to_string());
    }
    let lines: Vec<&str> = sample.lines().collect();
    let count = lines.len().max(1);
    let mut diff = format!(
        "diff --git a/{clean_path} b/{clean_path}\n--- a/{clean_path}\n+++ b/{clean_path}\n@@ -0,0 +1,{count} @@\n"
    );
    if lines.is_empty() {
        diff.push_str("+\n");
    } else {
        for line in lines {
            diff.push('+');
            diff.push_str(line);
            diff.push('\n');
        }
    }
    hadron_gatekeeper::lint_candidate_diff_with_rules(&diff, rules)
}

/// Format an in-memory [`evaluate_live_rule_sample`] result into concise Markdown for `/rules test`.
pub fn format_live_rule_test_markdown(
    file_path: &str,
    eval: &hadron_gatekeeper::CustomRuleEvaluation,
) -> String {
    if eval.blocks.is_empty() && eval.warnings.is_empty() {
        return format!("**Gate Rule Test (`{file_path}`):** PASS — no blocking or warning rules matched.");
    }
    let mut out = format!("**Gate Rule Test (`{file_path}`):**\n");
    for v in &eval.blocks {
        out.push_str(&format!(
            "- **[BLOCK]** `{}` (line {}): `{}`\n",
            v.rule_name, v.line_number, v.snippet
        ));
    }
    for v in &eval.warnings {
        out.push_str(&format!(
            "- **[WARN]** `{}` (line {}): `{}`\n",
            v.rule_name, v.line_number, v.snippet
        ));
    }
    out.trim_end().to_string()
}

/// Parsed subcommand for the `/cli` chat command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CliSubcommand {
    Status { target: Option<String> },
    Update { target: Option<String>, all: bool },
}

/// Parse arguments passed to `/cli ...` into a typed [`CliSubcommand`].
pub fn parse_cli_subcommand(args: &str) -> Result<CliSubcommand, String> {
    let parts: Vec<&str> = args.split_whitespace().collect();
    match parts.as_slice() {
        [] => Ok(CliSubcommand::Status { target: None }),
        [sub] if sub.eq_ignore_ascii_case("status") => Ok(CliSubcommand::Status { target: None }),
        [sub, target] if sub.eq_ignore_ascii_case("status") => {
            if target.eq_ignore_ascii_case("all") {
                Ok(CliSubcommand::Status { target: None })
            } else {
                Ok(CliSubcommand::Status {
                    target: Some((*target).to_string()),
                })
            }
        }
        [sub] if sub.eq_ignore_ascii_case("update") || sub.eq_ignore_ascii_case("upgrade") => {
            Err("Usage: `/cli update <@Quark | all>` — specify which CLI quark to update or pass `all`.".to_string())
        }
        [sub, target] if sub.eq_ignore_ascii_case("update") || sub.eq_ignore_ascii_case("upgrade") => {
            if target.eq_ignore_ascii_case("all") {
                Ok(CliSubcommand::Update {
                    target: None,
                    all: true,
                })
            } else {
                Ok(CliSubcommand::Update {
                    target: Some((*target).to_string()),
                    all: false,
                })
            }
        }
        [target] if target.starts_with('@') => Ok(CliSubcommand::Status {
            target: Some((*target).to_string()),
        }),
        _ => Err("Usage: `/cli [status [@Quark] | update <@Quark | all>]`".to_string()),
    }
}

/// Sanitize text intended to live inside Markdown inline backticks so newlines
/// or backticks cannot escape the code span and wake quarks.
pub fn sanitize_cli_code_token(raw: &str) -> String {
    raw.replace(['\r', '\n'], " ").replace('`', "'").trim().to_string()
}

/// Sanitize untrusted CLI stdout/stderr or status notes for non-waking
/// `Actor::Gluon` notices (flattens newlines, escapes backticks, and breaks
/// bare `@mention` prefixes).
pub fn sanitize_cli_inline_text(raw: &str) -> String {
    raw.replace(['\r', '\n'], " ")
        .replace('`', "'")
        .replace('@', "@\u{200B}")
        .trim()
        .to_string()
}

/// One row rendered by [`format_cli_status_notice`].
pub struct CliStatusNoticeRow<'a> {
    pub display_name: &'a str,
    pub seat_id: &'a str,
    pub report: &'a hadron_gluon::adapter::cli_version::CliVersionReport,
}

/// One row rendered by [`format_cli_update_notice`].
pub struct CliUpdateNoticeRow<'a> {
    pub display_name: &'a str,
    pub seat_id: &'a str,
    pub result: &'a hadron_gluon::adapter::cli_version::CliUpdateResult,
}

fn describe_cli_report(report: &hadron_gluon::adapter::cli_version::CliVersionReport) -> String {
    use hadron_gluon::adapter::cli_version::CliVersionStatus;

    let installed = report
        .installed
        .as_ref()
        .map(|v| format!("v{v}"))
        .or_else(|| {
            report
                .installed_raw
                .as_deref()
                .map(sanitize_cli_code_token)
                .filter(|s| !s.is_empty())
                .map(|s| format!("`{s}`"))
        })
        .unwrap_or_else(|| "not found".to_string());

    let mut summary = match report.status {
        CliVersionStatus::UpToDate => format!("{installed} (up to date)"),
        CliVersionStatus::UpdateAvailable => {
            let latest = report
                .latest
                .as_ref()
                .map(|v| format!("v{v}"))
                .unwrap_or_else(|| "newer".to_string());
            match &report.update_command_display {
                Some(cmd) => format!(
                    "{installed} -> {latest} (update available; command: `{}`)",
                    sanitize_cli_code_token(cmd)
                ),
                None => format!("{installed} -> {latest} (update available)"),
            }
        }
        CliVersionStatus::InstalledOnly => {
            if let Some(cmd) = &report.update_command_display {
                format!("{installed} (installed; update command: `{}`)", sanitize_cli_code_token(cmd))
            } else {
                format!("{installed} (installed)")
            }
        }
        CliVersionStatus::NotFound => "not found".to_string(),
    };

    if let Some(err) = &report.error {
        summary.push_str(&format!("; error: {}", sanitize_cli_inline_text(err)));
    } else if let Some(note) = &report.note {
        summary.push_str(&format!("; note: {}", sanitize_cli_inline_text(note)));
    }
    summary
}

/// Format a non-waking `Actor::Gluon` status report for `/cli` / `/cli status`.
pub fn format_cli_status_notice(rows: &[CliStatusNoticeRow<'_>]) -> String {
    if rows.is_empty() {
        return "CLI Quark Binary Versions: no CLI quarks configured in the roster.".to_string();
    }
    let mut lines = vec!["CLI Quark Binary Versions:".to_string()];
    for row in rows {
        let name = sanitize_cli_code_token(row.display_name);
        let id = sanitize_cli_code_token(row.seat_id);
        let prog = sanitize_cli_code_token(&row.report.program);
        let detail = describe_cli_report(row.report);
        lines.push(format!("- `{name}` (`{id}`, `{prog}`): {detail}"));
    }
    lines.join("\n")
}

/// Format a non-waking `Actor::Gluon` summary for `/cli update`.
pub fn format_cli_update_notice(rows: &[CliUpdateNoticeRow<'_>]) -> String {
    if rows.is_empty() {
        return "CLI Quark Binary Updates: no matching CLI quarks found.".to_string();
    }
    let mut lines = vec!["CLI Quark Binary Updates:".to_string()];
    for row in rows {
        let name = sanitize_cli_code_token(row.display_name);
        let id = sanitize_cli_code_token(row.seat_id);
        let tag = if row.result.ok { "updated" } else { "failed" };
        let summary = sanitize_cli_inline_text(&row.result.summary);
        let after = describe_cli_report(&row.result.report_after);
        lines.push(format!("- `{name}` (`{id}`) [{tag}]: {summary} — now: {after}"));
    }
    lines.join("\n")
}

/// The markdown `/theme` prints.
#[cfg(test)]
pub fn theme_body(arg: &str, current: crate::config::ThemePreset) -> String {
    #[cfg(feature = "gui")]
    {
        let active_custom = crate::theme::active_custom_theme();
        let active_pair = active_custom
            .as_ref()
            .map(|c| (c.id.as_str(), c.name.as_str()));
        let custom_themes = crate::theme::load_custom_themes();
        theme_body_with_custom_themes(arg, current, active_pair, &custom_themes)
    }
    #[cfg(not(feature = "gui"))]
    {
        theme_body_with_custom_themes(arg, current, None, &[])
    }
}

/// What `/add-skill`'s captured `Arity::Body` argument turned out to name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AddSkillSource {
    /// `/add-skill @path/to/file.md` — copy an existing file's content.
    Path(String),
    /// `/add-skill <name>` followed by the file content on later lines.
    Inline { name: String, content: String },
}

/// Parse `/add-skill`'s argument (spec §10): the first line is either an
/// `@`-prefixed path or a bare skill name, and everything after the first
/// newline — if anything — is the inline content verbatim, untouched by this
/// function. `None` when there is nothing to act on (an empty first line).
pub fn parse_add_skill_args(args: &str) -> Option<AddSkillSource> {
    let (first, rest) = args.split_once('\n').unwrap_or((args, ""));
    let first = first.trim();
    if first.is_empty() {
        return None;
    }
    match first.strip_prefix('@') {
        Some(path) => Some(AddSkillSource::Path(path.to_string())),
        None => Some(AddSkillSource::Inline { name: first.to_string(), content: rest.to_string() }),
    }
}

/// Whether `s` could escape a directory it's joined into, or a filename it's
/// interpolated into — a path separator, or a literal `..` anywhere in it.
/// Shared by every place that turns a chat-typed argument into a filesystem
/// name (`/add-skill`'s name, `/export`'s session argument): one definition,
/// not two similar checks that started identical and drifted (rule 3).
fn contains_path_escape(s: &str) -> bool {
    s.contains(['/', '\\']) || s.contains("..")
}

/// Turn a `/add-skill <name>` argument into a safe `<name>.md` filename —
/// never a path. `load_skills` keys a skill by its front-matter `name:`, not
/// its filename, so this only needs to be a filesystem-safe label; it must
/// never let the human's typed name escape `.hadron/skills/` (e.g. `../..`).
pub fn add_skill_filename(name: &str) -> Option<String> {
    let name = name.trim();
    if name.is_empty() || name == "." || contains_path_escape(name) {
        return None;
    }
    Some(format!("{name}.md"))
}

/// Format `/add-skill`'s confirmation, including the `tools:` warning when the
/// written content declared one (spec §10: `ResolvedSkill.tools` is parsed but
/// **not enforced anywhere** — see `hadron_gluon::skills::is_tool_allowed`'s own
/// doc comment — so accepting the field silently would ship a security-shaped
/// lie about what the skill restricts).
pub fn add_skill_written_body(dest: &std::path::Path, has_tools_field: bool, has_name_field: bool) -> String {
    let mut out = format!("**Wrote skill** to `{}`\n", dest.display());
    if !has_name_field {
        out.push_str(
            "\n⚠️ No `name:` front-matter found — the skill loader requires one and will \
             skip this file (silently, to its own stderr) until you add it.\n",
        );
    }
    if has_tools_field {
        out.push_str(
            "\n⚠️ This skill declares a `tools:` front-matter line. That field is parsed \
             but **not enforced anywhere** — every quark can still use every tool while \
             this skill is active. Do not rely on it to restrict tool access.\n",
        );
    }
    out
}

/// Validate whether a session argument for `/export` is safe — rejects any
/// input that could escape `.hadron/exports/` (the write path) or
/// `.hadron/sessions/` (the read path). An empty argument is safe: it means
/// "the current session", not a path component.
pub fn is_safe_session_arg(arg: &str) -> bool {
    let s = arg.trim();
    s.is_empty() || !contains_path_escape(s)
}

/// Split an optional leading `@target` off a skill command's argument.
///
/// Parsed action for `/note @Quark [text | clear]` and `/mood @Quark [mood | clear]`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum QuarkNotebookAction {
    Show,
    Clear,
    Set(String),
}

/// Parsed target and action for `/note` and `/mood` slash commands.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedQuarkNotebookCommand {
    pub target: String,
    pub action: QuarkNotebookAction,
}

fn parse_quark_notebook_command(
    args: &str,
    usage: &str,
) -> Result<ParsedQuarkNotebookCommand, String> {
    let trimmed = args.trim();
    if trimmed.is_empty() {
        return Err(usage.to_string());
    }
    let (raw_target, rest) = match trimmed.find(char::is_whitespace) {
        Some(idx) => (&trimmed[..idx], trimmed[idx..].trim()),
        None => (trimmed, ""),
    };
    let target = raw_target
        .trim_start_matches('@')
        .trim_end_matches([',', ':', ';'])
        .trim();
    if target.is_empty() {
        return Err(usage.to_string());
    }
    let action = if rest.is_empty() {
        QuarkNotebookAction::Show
    } else if rest.eq_ignore_ascii_case("clear") {
        QuarkNotebookAction::Clear
    } else {
        QuarkNotebookAction::Set(rest.to_string())
    };
    Ok(ParsedQuarkNotebookCommand {
        target: target.to_string(),
        action,
    })
}

/// Parse `/note @Quark [text | clear]`.
pub fn parse_note_command(args: &str) -> Result<ParsedQuarkNotebookCommand, String> {
    parse_quark_notebook_command(args, "Usage: `/note @Quark [text | clear]`")
}

/// Parse `/mood @Quark [mood | clear]`.
pub fn parse_mood_command(args: &str) -> Result<ParsedQuarkNotebookCommand, String> {
    parse_quark_notebook_command(args, "Usage: `/mood @Quark [mood | clear]`")
}

/// `/brainstorm @Sonnet the menu` → `(Some("Sonnet"), "the menu")`, and
/// `/brainstorm the menu` → `(None, "the menu")`. The caller substitutes the
/// orchestrator alias when there is no target, which is the default routing rule:
/// the mentioned quark, or the orchestrator when none is named.
pub fn split_target(args: &str) -> (Option<&str>, &str) {
    let args = args.trim();
    let Some(rest) = args.strip_prefix('@') else {
        return (None, args);
    };
    // `find` returns a char boundary by construction, so `split_at` cannot land
    // mid-character — the crash class this file is otherwise full of.
    let end = rest.find(char::is_whitespace).unwrap_or(rest.len());
    let (raw_target, task) = rest.split_at(end);
    let target = raw_target.trim_end_matches([',', ':', ';']);
    if target.is_empty() {
        // A bare `@` with nothing attached is not a target. Return the text AFTER
        // it, not the original argument: returning `args` leaked the stray `@`
        // into the task, so `/brainstorm @ fix the router` posted "… Let's
        // brainstorm: @ fix the router".
        (None, task.trim())
    } else {
        (Some(target), task.trim())
    }
}

/// Body for a Gluon chat notice when a human types at a busy CLI seat mid-turn.
///
/// **The seat is named WITHOUT an `@` sigil, deliberately.** This is posted as
/// `Actor::Gluon` with `to: None`, and per the "Printing Without Waking the Swarm"
/// invariant that only avoids costing a turn while no LINE of the body begins with
/// `@` — `unaddressed_message_targets` resolves addressees out of the body. An
/// opening `@agy …` would dispatch a turn to the very seat this notice exists to
/// say is busy, queued behind the human's own message, so the seat runs twice.
pub fn uninterruptible_cli_notice(target: &str) -> String {
    format!(
        "{target} is a CLI seat currently mid-turn and cannot be interrupted — your message will be picked up when its turn completes."
    )
}

/// Extract target handles from all line-start `@mentions` in `text`.
///
/// Ignores lines inside code blocks (fenced ```/~~~ or inline `...`) and bold `**@` mentions, matching the router's rule.
pub fn line_start_mentions(text: &str) -> Vec<&str> {
    let mut targets = Vec::new();
    let clean = hadron_gluon::router::strip_markdown_code(text);
    let bytes = text.as_bytes();

    let mut i = 0;
    while i < bytes.len() {
        let line_start = i;
        while i < bytes.len() && bytes[i] != b'\n' {
            i += 1;
        }
        let line_end = i;
        if i < bytes.len() && bytes[i] == b'\n' {
            i += 1;
        }

        let clean_line = &clean[line_start..line_end];
        let trimmed_clean = clean_line.trim_start();
        if let Some(rest_clean) = trimmed_clean.strip_prefix('@') {
            let offset_in_line = clean_line.len() - rest_clean.len();
            let actual_start = line_start + offset_in_line;
            let end_in_clean = rest_clean.find(char::is_whitespace).unwrap_or(rest_clean.len());
            let target = &text[actual_start..actual_start + end_in_clean];
            if !target.is_empty() {
                targets.push(target);
            }
        }
    }
    targets
}

/// The chat message a skill command posts.
///
/// `trigger` is the skill's own canonical trigger phrase, taken from
/// `hadron_gluon::skills` rather than retyped here, so the posted prose still reads
/// as the request it is. The engine no longer depends on that prose to pick the
/// procedure: the caller stamps the skill id on the event (`Event::skill`), and
/// `skills::select_for_turn_with_explicit` selects it ahead of any trigger match.
///
/// An empty `task` is allowed (`a56a6d0f`): a bare `/team-brainstorm` posts
/// `"@team Let's brainstorm together"`. Every word of the body is attributed to the
/// human on screen, so it stays the trigger plus whatever they typed — nothing more.
/// Returns `true` when `task` spans multiple lines or opens with a Markdown block
/// construct (bullet/numbered list, heading, blockquote, or fenced code block) that
/// would break if placed inline after `Let's <trigger>: `.
fn task_needs_block_break(task: &str) -> bool {
    if task.contains('\n') {
        return true;
    }
    let first = task.trim_start();
    if first.starts_with("- ")
        || first.starts_with("* ")
        || first.starts_with("+ ")
        || first.starts_with("# ")
        || first.starts_with("##")
        || first.starts_with("> ")
        || first.starts_with("```")
        || first.starts_with("~~~")
    {
        return true;
    }
    let digits_len = first.bytes().take_while(|b| b.is_ascii_digit()).count();
    if digits_len > 0 {
        let rest = &first[digits_len..];
        if rest.starts_with(". ") || rest.starts_with(") ") {
            return true;
        }
    }
    false
}

pub(crate) fn skill_command_body(trigger: &str, target: &str, task: &str) -> String {
    let task = task.trim();
    if task.is_empty() {
        format!("@{target} Let's {trigger}")
    } else if task_needs_block_break(task) {
        format!("@{target} Let's {trigger}:\n\n{task}")
    } else {
        format!("@{target} Let's {trigger}: {task}")
    }
}

/// The trigger character or command argument context.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompletionTrigger {
    Mention,
    Emoji,
    Command,
    Arg(ArgSource),
}

/// Find the `@`/`:`/`/` completion trigger immediately before the cursor or a
/// `/command` argument context.
///
/// Returns the trigger type, the query typed after it, and its byte index.
pub fn extract_completion_query(text: &str, offset: usize) -> Option<(CompletionTrigger, String, usize)> {
    extract_completion_query_with_root(text, offset, None)
}

pub fn extract_completion_query_with_root(
    text: &str,
    offset: usize,
    repo_root: Option<&std::path::Path>,
) -> Option<(CompletionTrigger, String, usize)> {
    let custom_skills = custom_skill_names(repo_root);
    extract_completion_query_with_skills(text, offset, &custom_skills)
}

pub fn extract_completion_query_with_skills(
    text: &str,
    offset: usize,
    custom_skills: &[String],
) -> Option<(CompletionTrigger, String, usize)> {
    let mut safe_offset = offset.min(text.len());
    while safe_offset > 0 && !text.is_char_boundary(safe_offset) {
        safe_offset -= 1;
    }

    let before_cursor = &text[..safe_offset];
    let line_start = before_cursor.rfind('\n').map_or(0, |i| i + 1);
    let current_line = &before_cursor[line_start..];

    // Find the last `/command` on `current_line` that is at line start or preceded by whitespace
    // and followed by whitespace before the cursor (e.g. `/resume bug`, `@Antigravity /resume bug`,
    // or `/clear /resume bug`). If the cursor is still in that command's first argument token
    // (no whitespace inside `arg_trimmed` and not starting a new `/cmd`), complete `cmd.arg`.
    let mut last_cmd_arg: Option<(ArgSource, String, usize)> = None;
    for (idx, c) in current_line.char_indices() {
        if c == '/'
            && (idx == 0
                || current_line[..idx]
                    .chars()
                    .next_back()
                    .is_some_and(char::is_whitespace))
        {
            let after_slash = &current_line[idx + 1..];
            if let Some(space_pos) = after_slash.find(char::is_whitespace) {
                let cmd_name = &after_slash[..space_pos];
                if let Some(cmd) = command_with_skills(cmd_name, custom_skills) {
                    if cmd.arg != ArgSource::None {
                        let arg_part = &after_slash[space_pos..];
                        let arg_trimmed = arg_part.trim_start();
                        let leading_spaces = arg_part.len() - arg_trimmed.len();
                        let arg_start = line_start + idx + 1 + space_pos + leading_spaces;
                        last_cmd_arg = Some((cmd.arg, arg_trimmed.to_string(), arg_start));
                    } else {
                        last_cmd_arg = None;
                    }
                }
            }
        }
    }

    if let Some((arg_src, query, arg_start)) = last_cmd_arg {
        if !query.starts_with('/') {
            if arg_src == ArgSource::File {
                return Some((CompletionTrigger::Arg(arg_src), query, arg_start));
            } else if !query.contains(char::is_whitespace) {
                return Some((CompletionTrigger::Arg(arg_src), query, arg_start));
            }
        }
    }

    for (idx, c) in before_cursor.char_indices().rev() {
        let is_slash_cmd = c == '/'
            && (idx == 0
                || before_cursor[..idx]
                    .chars()
                    .next_back()
                    .map_or(false, |ch| ch.is_whitespace() || ch == '\n'));
        if c == '@' {
            let query = before_cursor[idx + c.len_utf8()..].to_string();
            return Some((CompletionTrigger::Mention, query, idx));
        } else if c == ':' {
            let query = before_cursor[idx + c.len_utf8()..].to_string();
            return Some((CompletionTrigger::Emoji, query, idx));
        } else if is_slash_cmd {
            let query = before_cursor[idx + c.len_utf8()..].to_string();
            return Some((CompletionTrigger::Command, query, idx));
        }
        if c.is_whitespace() {
            if let Some(at_rel_pos) = current_line.rfind('@') {
                let at_idx = line_start + at_rel_pos;
                let is_boundary = at_idx == 0
                    || before_cursor[..at_idx]
                        .chars()
                        .next_back()
                        .map_or(true, |ch| !ch.is_alphanumeric());
                if is_boundary && at_idx < idx {
                    let q = &before_cursor[at_idx + 1..];
                    if (q.contains('/') || q.contains('\\') || q.starts_with('.') || q.starts_with('~'))
                        && !q.contains('\n')
                        && !q.contains('`')
                    {
                        return Some((CompletionTrigger::Mention, q.to_string(), at_idx));
                    }
                }
            }
            break;
        }
    }
    None
}

/// One row the completion card offers: what to show, a short right-hand hint, and
/// the exact text that replaces the query span when the row is accepted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Candidate {
    pub label: String,
    pub detail: String,
    pub new_text: String,
    pub is_ignored: bool,
}

/// The live completion query and the rows that answer it.
///
/// `start` is the BYTE offset of the trigger char (`@`/`:`/`/`); accepting a row
/// replaces `text[start..cursor]` with the row's `new_text`. Both offsets are
/// UTF-8 byte offsets — the same unit the editor's `cursor()`/`set_selected_range`
/// use — so the accept is a plain string splice with no UTF-16 conversion.
pub struct Completions {
    pub start: usize,
    pub candidates: Vec<Candidate>,
}

/// Cap on rows built. A bare `:` matches every emoji (thousands); without this the
/// card would be thousands of rows tall. The card scrolls, but building them all is
/// pointless — the user narrows with a query.
pub const MAX_CANDIDATES: usize = 50;

/// One file row: the bare name on the left (`📄 @chat.rs`), the path it will insert
/// on the right, so a list of same-named files is still told apart. A trailing `/`
/// marks a directory — the tree collapses a wholly-gitignored one to a single row,
/// so `📁 @target/` is a real candidate, not a stray.
///
/// The two `@`-file loops below built this inline and identically; one home for it.
fn file_candidate(file: &str, is_ignored: bool) -> Candidate {
    let is_dir = file.ends_with('/');
    let bare = file.trim_end_matches('/');
    let name = std::path::Path::new(bare)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or(bare);
    let icon = if is_dir { "📁" } else { "📄" };
    let slash = if is_dir { "/" } else { "" };
    Candidate {
        label: format!("{icon} @{name}{slash}"),
        detail: file.to_string(),
        new_text: format!("@{file} "),
        is_ignored,
    }
}

/// Build the completion rows for the trigger immediately before `cursor`, or `None`
/// when there is no live trigger (so the card closes).
///
/// This is the single source of truth for what the chat completion card offers. It
/// is pure `&str`/`&[..]` work — no `gpui` — so its behaviour is pinned by tests in
/// the workspace gate, unlike the fork's `CompletionProvider` which only compiled
/// under `--features gui`.
pub fn completion_candidates(
    text: &str,
    cursor: usize,
    quarks: &[(String, Option<String>)],
    files: &[(String, bool)],
    sessions: &[crate::model::SessionInfo],
) -> Option<Completions> {
    completion_candidates_with_root(text, cursor, quarks, files, sessions, None)
}

pub fn completion_candidates_with_root(
    text: &str,
    cursor: usize,
    quarks: &[(String, Option<String>)],
    files: &[(String, bool)],
    sessions: &[crate::model::SessionInfo],
    repo_root: Option<&std::path::Path>,
) -> Option<Completions> {
    let custom_skills = custom_skill_names(repo_root);
    completion_candidates_with_skills(text, cursor, quarks, files, sessions, &custom_skills)
}

pub fn completion_candidates_with_skills(
    text: &str,
    cursor: usize,
    quarks: &[(String, Option<String>)],
    files: &[(String, bool)],
    sessions: &[crate::model::SessionInfo],
    custom_skills: &[String],
) -> Option<Completions> {
    let (trigger, query, start) = extract_completion_query_with_skills(text, cursor, custom_skills)?;
    let query_lower = query.to_lowercase();
    let mut out: Vec<Candidate> = Vec::new();

    match trigger {
        CompletionTrigger::Mention => {
            // Routing aliases first — `@team`/`@orchestrator` are what the human
            // reaches for most, and neither is a roster id.
            for (alias, detail) in MENTION_ALIASES {
                if mention_matches(alias, &query_lower) {
                    out.push(Candidate {
                        label: format!("@{alias}"),
                        detail: detail.to_string(),
                        new_text: format!("@{alias} "),
                        is_ignored: false,
                    });
                }
            }
            for (id, display) in quarks {
                let name = display.as_ref().unwrap_or(id);
                let name_l = name.to_lowercase();
                let id_l = id.to_lowercase();
                if query_lower.is_empty()
                    || name_l.contains(&query_lower)
                    || id_l.contains(&query_lower)
                {
                    out.push(Candidate {
                        label: format!("@{name}"),
                        detail: "Quark".into(),
                        new_text: format!("@{name} "),
                        is_ignored: false,
                    });
                }
            }
            let norm_query = query_lower.strip_prefix("./").unwrap_or(&query_lower);
            for (file, is_ignored) in files {
                if out.len() >= MAX_CANDIDATES {
                    break;
                }
                if norm_query.is_empty() || file.to_lowercase().contains(norm_query) {
                    out.push(file_candidate(file, *is_ignored));
                }
            }
        }
        CompletionTrigger::Emoji => {
            if query_lower.is_empty() {
                const MODERN_EMOJIS: &[(&str, &str)] = &[
                    ("rofl", "🤣"),
                    ("skull", "💀"),
                    ("sob", "😭"),
                    ("fire", "🔥"),
                    ("100", "💯"),
                    ("sparkles", "✨"),
                    ("rocket", "🚀"),
                    ("eyes", "👀"),
                    ("thinking", "🤔"),
                    ("thumbsup", "👍"),
                    ("tada", "🎉"),
                    ("warning", "⚠️"),
                    ("white_check_mark", "✅"),
                    ("x", "❌"),
                    ("bulb", "💡"),
                    ("bug", "🪲"),
                    ("clown", "🤡"),
                    ("coffee", "☕"),
                    ("exploding_head", "🤯"),
                    ("nerd", "🤓"),
                    ("salute", "🫡"),
                    ("shrug", "🤷"),
                    ("pleading", "🥺"),
                    ("heart_hands", "🫶"),
                    ("raised_hands", "🙌"),
                    ("poop", "💩"),
                    ("handshake", "🤝"),
                    ("computer", "💻"),
                    ("hammer_and_wrench", "🛠️"),
                    ("art", "🎨"),
                    ("zap", "⚡"),
                    ("dart", "🎯"),
                    ("sweat_smile", "😅"),
                    ("heart_eyes", "😍"),
                    ("sunglasses", "😎"),
                    ("partying", "🥳"),
                    ("scream", "😱"),
                    ("roll_eyes", "🙄"),
                    ("cry", "😢"),
                    ("rage", "😡"),
                    ("sleepy", "😪"),
                    ("wave", "👋"),
                    ("clap", "👏"),
                    ("pray", "🙏"),
                    ("heart", "❤️"),
                    ("broken_heart", "💔"),
                    ("star", "⭐"),
                    ("money_bag", "💰"),
                    ("key", "🔑"),
                    ("lock", "🔒"),
                ];

                for &(shortcode, glyph) in MODERN_EMOJIS {
                    if out.len() >= MAX_CANDIDATES {
                        break;
                    }
                    out.push(Candidate {
                        label: format!(":{shortcode} {glyph}"),
                        detail: "Emoji".into(),
                        new_text: glyph.to_string(),
                        is_ignored: false,
                    });
                }
            } else {
                let mut matched_emojis = Vec::new();
                for emoji in emojis::iter() {
                    if let Some(shortcode) = emoji.shortcode() {
                        if shortcode.to_lowercase().contains(&query_lower) {
                            matched_emojis.push((shortcode, emoji.as_str()));
                        }
                    }
                }
                matched_emojis.sort_by_key(|&(shortcode, _)| (shortcode.len(), shortcode.to_string()));

                for (shortcode, glyph) in matched_emojis {
                    if out.len() >= MAX_CANDIDATES {
                        break;
                    }
                    out.push(Candidate {
                        label: format!(":{shortcode} {glyph}"),
                        detail: "Emoji".into(),
                        new_text: glyph.to_string(),
                        is_ignored: false,
                    });
                }
            }
        }
        CompletionTrigger::Command => {
            // Straight off `COMMANDS`, so the menu cannot offer a command the
            // parser does not recognise.
            let mut seen = std::collections::HashSet::new();
            for cmd in COMMANDS.iter().filter(|c| c.listed) {
                if query_lower.is_empty() || cmd.name.contains(&query_lower) {
                    seen.insert(cmd.name.to_string());
                    out.push(Candidate {
                        label: format!("/{}", cmd.name),
                        detail: cmd.detail.to_string(),
                        new_text: format!("/{} ", cmd.name),
                        is_ignored: false,
                    });
                }
            }
            for stem in custom_skills {
                if !seen.contains(stem.as_str()) && (query_lower.is_empty() || stem.to_lowercase().contains(&query_lower)) {
                    seen.insert(stem.clone());
                    out.push(Candidate {
                        label: format!("/{stem}"),
                        detail: "Custom skill procedure".into(),
                        new_text: format!("/{stem} "),
                        is_ignored: false,
                    });
                }
            }
            out.sort_by(|a, b| {
                let a_name = a.label.strip_prefix('/').unwrap_or(&a.label);
                let b_name = b.label.strip_prefix('/').unwrap_or(&b.label);
                let a_prefix = a_name.to_lowercase().starts_with(&query_lower);
                let b_prefix = b_name.to_lowercase().starts_with(&query_lower);
                match (a_prefix, b_prefix) {
                    (true, false) => std::cmp::Ordering::Less,
                    (false, true) => std::cmp::Ordering::Greater,
                    _ => a_name.to_lowercase().cmp(&b_name.to_lowercase()),
                }
            });
        }
        CompletionTrigger::Arg(ArgSource::Session) => {
            for session in sessions {
                if out.len() >= MAX_CANDIDATES {
                    break;
                }
                let label = session.label();
                let name_or_id = session.name.as_deref().unwrap_or(&session.id);
                let label_lower = label.to_lowercase();
                let id_lower = session.id.to_lowercase();
                if query_lower.is_empty()
                    || label_lower.contains(&query_lower)
                    || id_lower.contains(&query_lower)
                {
                    out.push(Candidate {
                        label,
                        detail: "Session".into(),
                        new_text: format!("{name_or_id} "),
                        is_ignored: false,
                    });
                }
            }
        }
        CompletionTrigger::Arg(ArgSource::Quark) => {
            let q_query = query_lower.strip_prefix('@').unwrap_or(&query_lower);
            for (id, display) in quarks {
                if out.len() >= MAX_CANDIDATES {
                    break;
                }
                let name = display.as_ref().unwrap_or(id);
                let name_l = name.to_lowercase();
                let id_l = id.to_lowercase();
                if q_query.is_empty()
                    || name_l.contains(q_query)
                    || id_l.contains(q_query)
                {
                    out.push(Candidate {
                        label: format!("@{name}"),
                        detail: "Quark".into(),
                        new_text: format!("@{name} "),
                        is_ignored: false,
                    });
                }
            }
        }
        CompletionTrigger::Arg(ArgSource::File) => {
            let f_query = query_lower.strip_prefix('@').unwrap_or(&query_lower);
            let norm_f_query = f_query.strip_prefix("./").unwrap_or(f_query);
            for (file, is_ignored) in files {
                if out.len() >= MAX_CANDIDATES {
                    break;
                }
                if norm_f_query.is_empty() || file.to_lowercase().contains(norm_f_query) {
                    out.push(file_candidate(file, *is_ignored));
                }
            }
        }
        CompletionTrigger::Arg(ArgSource::Theme) => {
            for preset in crate::config::ThemePreset::ALL {
                let name = preset.id();
                if query_lower.is_empty() || name.contains(&query_lower) {
                    let polarity = if preset.is_dark() { "dark" } else { "light" };
                    out.push(Candidate {
                        label: name.to_string(),
                        detail: format!("{} ({polarity})", preset.label()),
                        new_text: format!("{name} "),
                        is_ignored: false,
                    });
                }
            }
        }
        CompletionTrigger::Arg(ArgSource::None) => {}
    }

    if out.is_empty() {
        return None;
    }
    Some(Completions { start, candidates: out })
}

/// Compute an inline ghost-text suffix for `text` when `cursor` is at the end of `text`.
///
/// Sources (in priority order):
/// 1. Recent prompt history (`history` iterated newest-first) matching `text` as a prefix.
/// 2. Slash command prefix (`/br` -> `ainstorm `).
/// 3. `@mention` or `@file` prefix (`@or` -> `chestrator `).
pub fn extract_ghost_completion(
    text: &str,
    cursor: usize,
    history: &[String],
    quarks: &[(String, Option<String>)],
    files: &[(String, bool)],
    repo_root: Option<&std::path::Path>,
) -> Option<String> {
    let custom_skills = custom_skill_names(repo_root);
    extract_ghost_completion_with_skills(text, cursor, history, quarks, files, &custom_skills)
}

pub fn extract_ghost_completion_with_skills(
    text: &str,
    cursor: usize,
    history: &[String],
    quarks: &[(String, Option<String>)],
    files: &[(String, bool)],
    custom_skills: &[String],
) -> Option<String> {
    let mut safe_cursor = cursor.min(text.len());
    while safe_cursor > 0 && !text.is_char_boundary(safe_cursor) {
        safe_cursor -= 1;
    }
    if safe_cursor != text.len() || text.is_empty() {
        return None;
    }

    let text_chars = text.chars().count();
    if text_chars >= 2 && !text.contains('\n') {
        let text_lower = text.to_lowercase();
        for entry in history.iter().rev() {
            let first_line = entry.lines().next().unwrap_or("");
            if first_line.chars().count() > text_chars
                && first_line.to_lowercase().starts_with(&text_lower)
            {
                let suffix: String = first_line.chars().skip(text_chars).collect();
                if !suffix.is_empty() {
                    return Some(suffix);
                }
            }
        }
    }

    let last_tok_start = text
        .rfind(char::is_whitespace)
        .map_or(0, |i| i + text[i..].chars().next().map_or(1, char::len_utf8));
    let tok = &text[last_tok_start..];
    if let Some(prefix) = tok.strip_prefix('/') {
        if !prefix.is_empty() {
            let prefix_lower = prefix.to_lowercase();
            let prefix_chars = prefix.chars().count();
            for cmd in COMMANDS.iter().filter(|c| c.listed) {
                if cmd.name.len() > prefix.len() && cmd.name.starts_with(&prefix_lower) {
                    let suffix: String = cmd.name.chars().skip(prefix_chars).collect();
                    return Some(format!("{suffix} "));
                }
            }
            for skill in custom_skills {
                if skill.chars().count() > prefix_chars
                    && skill.to_lowercase().starts_with(&prefix_lower)
                {
                    let suffix: String = skill.chars().skip(prefix_chars).collect();
                    return Some(format!("{suffix} "));
                }
            }
        }
    } else if let Some(prefix) = tok.strip_prefix('@') {
        if !prefix.is_empty() {
            let prefix_lower = prefix.to_lowercase();
            let prefix_chars = prefix.chars().count();
            for (alias, _) in MENTION_ALIASES {
                if alias.chars().count() > prefix_chars
                    && alias.to_lowercase().starts_with(&prefix_lower)
                {
                    let suffix: String = alias.chars().skip(prefix_chars).collect();
                    return Some(format!("{suffix} "));
                }
            }
            for (id, display) in quarks {
                let name = display.as_ref().unwrap_or(id);
                if name.chars().count() > prefix_chars
                    && name.to_lowercase().starts_with(&prefix_lower)
                {
                    let suffix: String = name.chars().skip(prefix_chars).collect();
                    return Some(format!("{suffix} "));
                }
            }
            let file_prefix = prefix.strip_prefix("./").unwrap_or(prefix);
            let file_prefix_lower = file_prefix.to_lowercase();
            let file_prefix_chars = file_prefix.chars().count();
            for (file, _) in files {
                if file.chars().count() > file_prefix_chars
                    && file.to_lowercase().starts_with(&file_prefix_lower)
                {
                    let suffix: String = file.chars().skip(file_prefix_chars).collect();
                    return Some(format!("{suffix} "));
                }
            }
        }
    }

    if let Some(word_completion) = extract_word_completion(text, safe_cursor, history, files) {
        return Some(word_completion);
    }

    None
}

pub const COMMON_WORDS: &[&str] = &[
    "action", "active", "adapter", "address", "algorithm", "allocate", "always",
    "analysis", "answer", "append", "application", "archive", "argument", "artifact",
    "assert", "assignment", "asynchronous", "atomic", "attribute", "authenticate",
    "author", "autonomy", "available", "background", "baseline", "benchmark", "binary",
    "blocking", "boolean", "boundary", "branch", "broadcast", "buffer", "builder",
    "cached", "callback", "cancel", "candidate", "capacity", "capture", "ceiling",
    "chamber", "channel", "cleanup", "client", "closure", "command", "commit",
    "completion", "component", "compute", "condition", "config", "configuration",
    "connection", "constant", "constraint", "container", "context", "continue",
    "controller", "conversion", "current", "daemon", "database", "deadline", "debugging",
    "decision", "declaration", "default", "deferred", "definition", "delegate", "delete",
    "delta", "dependency", "deploy", "deprecated", "description", "destination",
    "detach", "diagnostics", "directory", "dispatch", "display", "document", "documentation",
    "duration", "element", "endpoint", "engine", "entity", "environment", "error",
    "escalate", "evaluate", "event", "evidence", "exception", "exclusive", "execute",
    "execution", "existing", "expanded", "expression", "extract", "factory", "fallback",
    "feature", "feedback", "filter", "finalize", "fingerprint", "folder", "format",
    "framework", "function", "gateway", "generator", "global", "gluon", "gradient",
    "handle", "handler", "hardware", "header", "heartbeat", "hierarchy", "history",
    "horizontal", "identity", "implement", "implementation", "import", "inbound",
    "index", "initialize", "inline", "input", "inspect", "inspector", "instance",
    "instruction", "integer", "integrate", "intercept", "interface", "intermediate",
    "interval", "invariant", "isolate", "iteration", "lattice", "layout", "leader",
    "ledger", "length", "lexicon", "lifecycle", "listener", "liveness", "loading",
    "location", "maintain", "manager", "manifest", "mapping", "markdown", "maximum",
    "measure", "medium", "member", "memory", "mention", "message", "metadata",
    "method", "metrics", "middleware", "migrate", "minimum", "mission", "mock",
    "model", "modifier", "module", "monitor", "mounted", "multiple", "mutation",
    "namespace", "native", "navigate", "network", "notification", "nullable",
    "number", "object", "observable", "operation", "operator", "optimizer", "option",
    "orchestrator", "ordering", "outbound", "output", "overflow", "overlay", "override",
    "package", "packet", "parameter", "parent", "parser", "payload", "performance",
    "permission", "pipeline", "platform", "pointer", "policy", "position", "prepaint",
    "preview", "primary", "priority", "procedure", "process", "profiler", "progress",
    "project", "projection", "prompt", "property", "protocol", "prototype", "provider",
    "prune", "public", "publish", "qualification", "quantum", "quark", "query",
    "queue", "quiesce", "quota", "rasterize", "reactive", "readiness", "receiver",
    "reconciliation", "record", "recovery", "reference", "register", "registry",
    "regular", "release", "relevant", "remote", "render", "repository", "request",
    "required", "requirement", "reserved", "reset", "resident", "resolution", "resolve",
    "resource", "response", "restore", "result", "retain", "retrieve", "review",
    "reviewer", "rollback", "roster", "router", "routine", "runner", "runtime",
    "sandbox", "schedule", "scheduler", "schema", "screen", "screenshot", "script",
    "scroll", "scrollbar", "section", "secure", "security", "segment", "selection",
    "selector", "semantic", "sender", "sentence", "sequence", "serial", "session",
    "setting", "settings", "signature", "silent", "simplify", "single", "snippet",
    "socket", "software", "source", "spec", "specialization", "specification", "split",
    "standard", "start", "state", "statement", "static", "status", "storage", "strategy",
    "stream", "streaming", "string", "struct", "structure", "subagent", "submit",
    "subprocess", "suffix", "suggestion", "summary", "support", "surface", "suspend",
    "symbol", "system", "target", "task", "telemetry", "terminal", "test", "testing",
    "theme", "thread", "threshold", "throttle", "timeout", "timer", "token",
    "tokenize", "topology", "tracking", "trailing", "trait", "transaction", "transcript",
    "transfer", "transform", "transition", "translate", "trigger", "truncate", "type",
    "unbounded", "unified", "uniform", "universal", "unknown", "unlock", "update",
    "upgrade", "upstream", "usage", "utility", "validate", "validation", "value",
    "variable", "variant", "vector", "vendor", "version", "vertical", "viewport",
    "visualizer", "warning", "watchdog", "widget", "window", "worker", "workspace",
    "wrapper", "writer",
];

/// Extract a mid-sentence word completion suffix when the cursor is at the end of a word prefix (>= 3 chars).
///
/// Sources (in priority order):
/// 1. Tokenized words from recent prompt `history` (newest first).
/// 2. Workspace file/module stems from `files`.
/// 3. Built-in common English & developer lexicon (`COMMON_WORDS`).
pub fn extract_word_completion(
    text: &str,
    cursor: usize,
    history: &[String],
    files: &[(String, bool)],
) -> Option<String> {
    let mut safe_cursor = cursor.min(text.len());
    while safe_cursor > 0 && !text.is_char_boundary(safe_cursor) {
        safe_cursor -= 1;
    }
    if safe_cursor != text.len() || text.is_empty() {
        return None;
    }

    let trailing_start = text
        .rfind(|c: char| !c.is_alphanumeric() && c != '_')
        .map_or(0, |i| i + text[i..].chars().next().map_or(1, char::len_utf8));
    let trailing = &text[trailing_start..safe_cursor];

    let trailing_char_count = trailing.chars().count();
    if trailing_char_count < 3 {
        return None;
    }
    if !trailing.chars().all(|c| c.is_alphanumeric() || c == '_') {
        return None;
    }

    let trailing_lower = trailing.to_lowercase();
    let mut candidate_word: Option<&str> = None;

    // 1. History words (newest first)
    for entry in history.iter().rev() {
        for w in entry.split(|c: char| !c.is_alphanumeric() && c != '_') {
            if w.chars().count() > trailing_char_count && w.to_lowercase().starts_with(&trailing_lower) {
                candidate_word = Some(w);
                break;
            }
        }
        if candidate_word.is_some() {
            break;
        }
    }

    // 2. Workspace file/module stem tokens
    if candidate_word.is_none() {
        for (file, _) in files {
            for part in file.split(|c: char| !c.is_alphanumeric() && c != '_') {
                if part.chars().count() > trailing_char_count && part.to_lowercase().starts_with(&trailing_lower) {
                    candidate_word = Some(part);
                    break;
                }
            }
            if candidate_word.is_some() {
                break;
            }
        }
    }

    // 3. Built-in common words
    if candidate_word.is_none() {
        for &w in COMMON_WORDS {
            if w.chars().count() > trailing_char_count && w.starts_with(&trailing_lower) {
                candidate_word = Some(w);
                break;
            }
        }
    }

    let candidate = candidate_word?;
    let matched_bytes = candidate
        .char_indices()
        .nth(trailing_char_count)
        .map(|(idx, _)| idx)
        .unwrap_or(candidate.len());

    let raw_suffix = &candidate[matched_bytes..];
    if raw_suffix.is_empty() {
        return None;
    }

    let is_all_upper = trailing.chars().all(char::is_uppercase);
    let is_all_lower = trailing.chars().all(char::is_lowercase);

    let suffix = if is_all_upper {
        raw_suffix.to_uppercase()
    } else if is_all_lower && candidate.chars().all(char::is_uppercase) {
        raw_suffix.to_lowercase()
    } else {
        raw_suffix.to_string()
    };

    Some(suffix)
}

/// Scans messages from newest to oldest for the last chat message matching an optional seat target.
pub fn find_retryable_message(messages: &[crate::model::MessageRow], target_seat: Option<&str>) -> Option<String> {
    match target_seat {
        Some(target) => find_retryable_message_for_targets(messages, &[target]),
        None => find_retryable_message_for_targets(messages, &[]),
    }
}

/// Scans messages from newest to oldest for the last retryable chat message matching any of `targets`
/// (e.g. both a seat's `id` and `display_name`), or any human message when `targets` is empty.
pub fn find_retryable_message_for_targets(
    messages: &[crate::model::MessageRow],
    targets: &[&str],
) -> Option<String> {
    let matches_target = |m: &crate::model::MessageRow| -> bool {
        let mentions = line_start_mentions(&m.body);
        targets.iter().any(|t| {
            let t = t.trim().trim_start_matches('@');
            !t.is_empty()
                && (m.to.as_deref().is_some_and(|to| to.eq_ignore_ascii_case(t))
                    || mentions.iter().any(|men| men.eq_ignore_ascii_case(t))
                    || m.from.eq_ignore_ascii_case(t))
        })
    };

    // Pass 1: prefer human messages so `/retry` re-dispatches the human's prompt
    // rather than echoing a quark's own reply or a lowercase `gluon` notice.
    for m in messages.iter().rev() {
        if m.is_chat() && m.from.eq_ignore_ascii_case("human") {
            if targets.is_empty() || matches_target(m) {
                return Some(m.body.clone());
            }
        }
    }

    // Pass 2: fallback to any non-gluon chat message matching `targets`.
    for m in messages.iter().rev() {
        if m.is_chat() && !m.from.eq_ignore_ascii_case("gluon") {
            if targets.is_empty() {
                if m.to.is_some() || !m.from.eq_ignore_ascii_case("gluon") {
                    return Some(m.body.clone());
                }
            } else if matches_target(m) {
                return Some(m.body.clone());
            }
        }
    }
    None
}

/// Format `/gate-cancel` output truthfully based on active merge-gate notices in `events`,
/// providing actionable `/stop` / `/abandon` guidance rather than claiming an unperformed kill.
/// Parsed `/budget` chat subcommand.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum BudgetSubcommand {
    /// Display current session USD spend vs configured cap.
    Status,
    /// Set a positive finite per-session USD spend ceiling.
    SetLimit(f64),
    /// Set the warning alert percentage (`1..=99`).
    SetWarningPct(u8),
    /// Clear the repo session USD cost budget cap.
    Clear,
}

/// Parse arguments to `/budget [status | <usd> | warn <pct> | clear]`.
pub fn parse_budget_subcommand(args: &str) -> Result<BudgetSubcommand, String> {
    const USAGE: &str = "Usage: `/budget [status | <usd> | warn <1-99> | clear]` (e.g. `/budget 10`, `/budget warn 80`, `/budget clear`).";
    let tokens: Vec<&str> = args.split_whitespace().collect();
    match tokens.as_slice() {
        [] => Ok(BudgetSubcommand::Status),
        [tok] if tok.eq_ignore_ascii_case("status") => Ok(BudgetSubcommand::Status),
        [tok]
            if tok.eq_ignore_ascii_case("clear")
                || tok.eq_ignore_ascii_case("off")
                || tok.eq_ignore_ascii_case("none")
                || tok.eq_ignore_ascii_case("disable") =>
        {
            Ok(BudgetSubcommand::Clear)
        }
        [tok] => {
            let cleaned = tok.trim_start_matches('$');
            let Ok(usd) = cleaned.parse::<f64>() else {
                return Err(format!("Invalid USD amount `{tok}`. {USAGE}"));
            };
            if !usd.is_finite() || usd <= 0.0 {
                return Err(format!("Budget cap must be a positive finite USD amount, got `{tok}`. {USAGE}"));
            }
            Ok(BudgetSubcommand::SetLimit(usd))
        }
        [kw, val] if kw.eq_ignore_ascii_case("warn") || kw.eq_ignore_ascii_case("warning") => {
            let cleaned = val.trim_end_matches('%');
            let Ok(pct) = cleaned.parse::<u8>() else {
                return Err(format!("Invalid warning percentage `{val}`. {USAGE}"));
            };
            if !(1..=99).contains(&pct) {
                return Err(format!("Warning percentage must be between 1 and 99, got `{val}`. {USAGE}"));
            }
            Ok(BudgetSubcommand::SetWarningPct(pct))
        }
        _ => Err(USAGE.to_string()),
    }
}

/// Format a non-waking `Actor::Gluon` status notice for a [`hadron_lattice::SessionCostBudgetStatus`].
pub fn format_budget_status_notice(status: hadron_lattice::SessionCostBudgetStatus) -> String {
    match status {
        hadron_lattice::SessionCostBudgetStatus::Unconfigured { spent_usd } => format!(
            "**Session Cost Budget**: unconfigured (active session spend: `${spent_usd:.2}`). Set a cap with `/budget <usd>` (e.g. `/budget 10.00`)."
        ),
        hadron_lattice::SessionCostBudgetStatus::Ok {
            spent_usd,
            limit_usd,
            warning_pct,
            used_pct,
        } => {
            let remaining = (limit_usd - spent_usd).max(0.0);
            format!(
                "**Session Cost Budget**: `${spent_usd:.2} / ${limit_usd:.2}` ({used_pct:.0}% used · `${remaining:.2}` remaining · warning at {warning_pct}%)."
            )
        }
        hadron_lattice::SessionCostBudgetStatus::Warning {
            spent_usd,
            limit_usd,
            warning_pct,
            used_pct,
        } => {
            let remaining = (limit_usd - spent_usd).max(0.0);
            format!(
                "**Session Cost Budget (Warning)**: `${spent_usd:.2} / ${limit_usd:.2}` ({used_pct:.0}% used · `${remaining:.2}` remaining · {warning_pct}% alert threshold reached)."
            )
        }
        hadron_lattice::SessionCostBudgetStatus::Exceeded {
            spent_usd,
            limit_usd,
            used_pct,
            ..
        } => format!(
            "**Session Cost Budget (Paused)**: `${spent_usd:.2} / ${limit_usd:.2}` ({used_pct:.0}% used · cap reached). New dispatches are paused — run `/budget <new_usd>` to raise the cap, `/budget clear` to disable it, or include `--override-budget` in a direct human message for one turn."
        ),
    }
}

pub fn gate_cancel_body(events: &[hadron_lattice::Event]) -> String {
    let notices = parse_gate_notices(events);
    let active_notice = notices
        .iter()
        .rev()
        .find(|n| is_gate_notice_active(events, n));

    if let Some(n) = active_notice {
        if let Some(ref quark) = n.quark {
            format!(
                "Active merge-gate run detected for branch `{}` (quark `{}`). Direct gate cancellation is not available from Chamber; run `/stop @{}` to interrupt the quark or `/abandon @{}` to archive and discard the pending branch.",
                n.branch, quark, quark, quark
            )
        } else {
            format!(
                "Active merge-gate run detected for branch `{}`. Direct gate cancellation is not available from Chamber; run `/stop @quark` to interrupt the quark or `/abandon @quark` to archive and discard the pending branch.",
                n.branch
            )
        }
    } else {
        "No active merge-gate run is currently in progress.".to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::MessageRow;
    use hadron_lattice::{Actor, Event, Kind};

    fn gating_notice(branch: &str, quark: &str, ts: chrono::DateTime<chrono::Utc>) -> Event {
        let mut e = Event::new(
            Actor::Gluon,
            None,
            Kind::Message {
                body: format!(
                    "gating `{branch}` (a previous assignment of `{quark}`) before its next \
                     turn — this can take minutes."
                ),
            },
        );
        e.ts = ts;
        e
    }

    fn landed_notice(branch: &str, ts: chrono::DateTime<chrono::Utc>) -> Event {
        let mut e = Event::new(
            Actor::Gluon,
            None,
            Kind::Message { body: format!("landed `{branch}` onto `main`.") },
        );
        e.ts = ts;
        e
    }

    #[test]
    fn no_notices_reads_as_no_gate_ever_run() {
        assert_eq!(
            gate_status_body(&[], chrono::Utc::now(), std::time::Duration::from_secs(900)),
            "No merge gate has run yet this session."
        );
    }

    #[test]
    fn a_notice_with_no_later_mention_is_still_running() {
        let now = chrono::Utc::now();
        let t0 = now - chrono::Duration::seconds(60);
        let events = vec![gating_notice("quark/acp-claude/01K", "acp-claude", t0)];
        let body = gate_status_body(&events, now, std::time::Duration::from_secs(900));
        assert!(body.contains("quark/acp-claude/01K"), "{body}");
        assert!(body.contains("acp-claude"), "{body}");
        assert!(body.contains("840s left of 900s"), "{body}");
    }

    #[test]
    fn a_later_mention_of_the_branch_closes_the_notice() {
        let now = chrono::Utc::now();
        let t0 = now - chrono::Duration::seconds(60);
        let t1 = now - chrono::Duration::seconds(10);
        let events = vec![
            gating_notice("quark/acp-claude/01K", "acp-claude", t0),
            landed_notice("quark/acp-claude/01K", t1),
        ];
        assert_eq!(
            gate_status_body(&events, now, std::time::Duration::from_secs(900)),
            "No merge gate is currently running."
        );
    }

    #[test]
    fn a_gate_past_its_deadline_is_reported_as_stale_no_outcome_recorded() {
        let now = chrono::Utc::now();
        let t0 = now - chrono::Duration::seconds(1000);
        let events = vec![gating_notice("quark/x/01K", "x", t0)];
        let body = gate_status_body(&events, now, std::time::Duration::from_secs(900));
        assert!(
            body.contains("no outcome recorded — the daemon probably restarted"),
            "{body}"
        );
        assert!(!body.contains("running"), "{body}");
        assert!(!body.contains("1000s"), "{body}");
        assert!(!body.contains("past its deadline"), "{body}");
    }

    /// The invariant this command exists to respect: it prints as `Actor::Gluon`
    /// with `to: None`, so no line may begin with `@` or it would route.
    #[test]
    fn gate_status_never_addresses_a_seat() {
        let now = chrono::Utc::now();
        let t0 = now - chrono::Duration::seconds(60);
        let events = vec![gating_notice("quark/acp-claude/01K", "acp-claude", t0)];
        let body = gate_status_body(&events, now, std::time::Duration::from_secs(900));
        for line in body.lines() {
            assert!(!line.trim_start().starts_with('@'), "would route: {line:?}");
        }
    }

    fn quarks() -> Vec<(String, Option<String>)> {
        vec![
            ("acp-claude".into(), None),
            ("agy".into(), Some("Agy".into())),
        ]
    }

    #[test]
    fn a_mention_query_offers_matching_quarks_and_aliases() {
        let c = completion_candidates("@ag", 3, &quarks(), &[], &[]).expect("has rows");
        assert_eq!(c.start, 0, "replace span starts at the '@'");
        let labels: Vec<&str> = c.candidates.iter().map(|c| c.label.as_str()).collect();
        assert!(labels.contains(&"@Agy"), "matched quark offered: {labels:?}");
        // The accepted text carries the sigil and a trailing space, ready to type on.
        let agy = c.candidates.iter().find(|c| c.label == "@Agy").unwrap();
        assert_eq!(agy.new_text, "@Agy ");
    }

    #[test]
    fn an_empty_mention_query_offers_the_routing_aliases_first() {
        let c = completion_candidates("@", 1, &quarks(), &[], &[]).expect("has rows");
        assert_eq!(
            c.candidates[0].label,
            format!("@{}", hadron_gluon::router::ORCHESTRATOR_ALIAS),
            "aliases lead the list"
        );
    }

    #[test]
    fn a_file_query_offers_files() {
        let files = vec![
            ("src/app.rs".to_string(), false),
            ("README.md".to_string(), false),
        ];
        let c = completion_candidates("@app", 4, &[], &files, &[]).expect("has rows");
        assert_eq!(c.candidates.len(), 1);
        assert_eq!(c.candidates[0].label, "📄 @app.rs");
        assert_eq!(c.candidates[0].detail, "src/app.rs");
        assert_eq!(c.candidates[0].new_text, "@src/app.rs ");
        assert!(!c.candidates[0].is_ignored);
    }

    #[test]
    fn file_completion_supports_gitignored_files_and_formats_label_and_detail() {
        let files = vec![
            ("target/debug/hadron".to_string(), true),
            ("node_modules/".to_string(), true),
            (".hadron/assets/screenshot.png".to_string(), true),
        ];
        let c = completion_candidates("@target", 7, &[], &files, &[]).expect("has rows");
        assert_eq!(c.candidates.len(), 1);
        assert_eq!(c.candidates[0].label, "📄 @hadron");
        assert_eq!(c.candidates[0].detail, "target/debug/hadron");
        assert_eq!(c.candidates[0].new_text, "@target/debug/hadron ");
        assert!(c.candidates[0].is_ignored);

        let c_dir = completion_candidates("@node", 5, &[], &files, &[]).expect("has rows");
        assert_eq!(c_dir.candidates.len(), 1);
        assert_eq!(c_dir.candidates[0].label, "📁 @node_modules/");
        assert_eq!(c_dir.candidates[0].detail, "node_modules/");
        assert!(c_dir.candidates[0].is_ignored);

        // Leading "./" query normalization (`@./hadron/assets` matches `.hadron/assets/screenshot.png`)
        let c_dot_slash =
            completion_candidates("@./hadron/assets", 16, &[], &files, &[]).expect("has rows");
        assert_eq!(c_dot_slash.candidates.len(), 1);
        assert_eq!(c_dot_slash.candidates[0].detail, ".hadron/assets/screenshot.png");
        assert!(c_dot_slash.candidates[0].is_ignored);
    }

    #[test]
    fn a_bare_emoji_trigger_is_capped_not_thousands() {
        let c = completion_candidates(":", 1, &[], &[], &[]).expect("has rows");
        assert!(
            c.candidates.len() <= MAX_CANDIDATES,
            "a bare ':' must not build thousands of rows: got {}",
            c.candidates.len()
        );
    }

    #[test]
    fn an_emoji_query_accepts_the_glyph_not_the_shortcode() {
        let c = completion_candidates(":rofl", 5, &[], &[], &[]).expect("has rows");
        let first = &c.candidates[0];
        assert!(first.label.starts_with(":rofl"));
        // Accepting inserts the glyph itself, not the `:rofl:` text.
        assert!(!first.new_text.starts_with(':'));
    }

    #[test]
    fn an_emoji_query_searches_the_entire_crate() {
        // "globe_with_meridians" is a real but less common emoji in the emojis crate.
        let c = completion_candidates(":globe_with_meridians", 21, &[], &[], &[]).expect("has rows");
        let labels: Vec<&str> = c.candidates.iter().map(|c| c.label.as_str()).collect();
        assert!(labels.iter().any(|l| l.starts_with(":globe_with_meridians")), "should search the whole crate: {labels:?}");
    }

    #[test]
    fn a_bare_emoji_query_returns_curated_modern_emojis() {
        let c = completion_candidates(":", 1, &[], &[], &[]).expect("has rows");
        // Verify we got the curated 50 emojis (or at least capped to MAX_CANDIDATES).
        assert_eq!(c.candidates.len(), 50);
        let labels: Vec<&str> = c.candidates.iter().map(|c| c.label.as_str()).collect();
        assert!(labels[0].starts_with(":rofl"), "first emoji should be rofl: {:?}", labels[0]);
    }

    #[test]
    fn a_resume_query_offers_archived_sessions() {
        let sessions = vec![
            crate::model::SessionInfo {
                id: "20260725_120000".into(),
                name: Some("bugfix-router".into()),
            },
            crate::model::SessionInfo {
                id: "20260724_093000".into(),
                name: None,
            },
        ];
        let c = completion_candidates("/resume ", 8, &[], &[], &sessions).expect("has rows");
        assert_eq!(c.start, 8);
        assert_eq!(c.candidates.len(), 2);
        assert_eq!(c.candidates[0].label, "bugfix-router");
        assert_eq!(c.candidates[0].new_text, "bugfix-router ");
        assert_eq!(c.candidates[1].label, "2026-07-24 09:30");
        assert_eq!(c.candidates[1].new_text, "20260724_093000 ");

        let c2 = completion_candidates("/resume bug", 11, &[], &[], &sessions).expect("has rows");
        assert_eq!(c2.start, 8);
        assert_eq!(c2.candidates.len(), 1);
        assert_eq!(c2.candidates[0].label, "bugfix-router");
        assert_eq!(c2.candidates[0].new_text, "bugfix-router ");
    }

    #[test]
    fn a_reboot_query_offers_quarks() {
        let c = completion_candidates("/reboot ", 8, &quarks(), &[], &[]).expect("has rows");
        assert_eq!(c.start, 8);
        let labels: Vec<&str> = c.candidates.iter().map(|c| c.label.as_str()).collect();
        assert!(labels.contains(&"@Agy"));
        assert!(labels.contains(&"@acp-claude"));
    }

    /// Every `/skills` line fits the narrow chat column without horizontal
    /// scrolling, and there is no artificial total-output character ceiling
    /// blocking additional built-in or local skills.
    #[test]
    fn the_skills_list_fits_the_chat_column() {
        let corpus = hadron_gluon::skills::builtins();
        assert!(!corpus.is_empty(), "no built-in skills to render");
        let rows: Vec<(&str, Option<&str>, Option<&str>)> = corpus
            .iter()
            .map(|s| {
                (
                    s.id.as_str(),
                    s.description.as_deref(),
                    s.triggers.first().map(String::as_str),
                )
            })
            .collect();
        let body = skills_body(&rows);

        for line in body.lines() {
            assert!(
                line.chars().count() <= SKILL_LINE_MAX,
                "a {}-char line would need sideways scrolling: {line:?}",
                line.chars().count()
            );
        }
        // Every skill still appears — capping must not silently drop rows.
        for s in &corpus {
            assert!(body.contains(&s.id), "{} vanished from /skills", s.id);
        }
        // And it still cannot route (same rule as `/help` — the Gluon channel).
        for line in body.lines() {
            assert!(!line.trim_start().starts_with('@'), "would route: {line:?}");
        }
    }

    #[test]
    fn skills_body_scales_past_legacy_3500_char_cap_and_bounds_long_rows() {
        let extras: Vec<(String, String, String)> = (0..45)
            .map(|i| {
                (
                    format!("custom-skill-{i:02}"),
                    format!("Detailed workflow description — step {i} with em dash and extra prose to test clipping"),
                    format!("run custom workflow {i} with a very long canonical trigger phrase that exceeds normal width"),
                )
            })
            .collect();
        let mut rows: Vec<(&str, Option<&str>, Option<&str>)> = extras
            .iter()
            .map(|(id, desc, trig)| (id.as_str(), Some(desc.as_str()), Some(trig.as_str())))
            .collect();
        // Long id + trigger leaving zero room for a description stub must not emit " — …".
        rows.push((
            "very-long-custom-skill-identifier-that-fills-almost-the-entire-row",
            Some("Should be omitted cleanly when room is below SKILL_DESC_MIN_ROOM"),
            Some("trigger-phrase-taking-remaining-space"),
        ));

        let body = skills_body(&rows);
        assert!(
            body.chars().count() > 3_500,
            "expected >3,500 chars with 46 skills, got {}",
            body.chars().count()
        );
        for (id, _, _) in &rows {
            assert!(body.contains(id), "{id} vanished from /skills");
        }
        for line in body.lines() {
            assert!(
                line.chars().count() <= SKILL_LINE_MAX,
                "line exceeded {SKILL_LINE_MAX} chars ({}): {line:?}",
                line.chars().count()
            );
            assert!(
                !line.ends_with(" — …"),
                "zero-room description stub leaked: {line:?}"
            );
        }
    }

    /// Clipping happens on character boundaries — a byte slice here would panic
    /// on the first description containing an em dash, which most of them do.
    #[test]
    fn clip_never_splits_a_character() {
        assert_eq!(clip("short", 10), "short");
        let clipped = clip("a — dash and an emoji 😀 beyond the cut", 12);
        assert!(clipped.ends_with('…'), "cut is marked: {clipped:?}");
        assert!(clipped.chars().count() <= 12);
        // The pathological case: cutting exactly where a multi-byte char sits.
        for n in 1..12 {
            let _ = clip("😀😀😀😀😀", n); // must not panic
        }
    }

    /// Found in review of `c3b978d`: a multi-byte char after `@` must not panic,
    /// and a bare `@ ` must not leak into the task text.
    #[test]
    fn split_target_handles_the_awkward_at_signs() {
        assert_eq!(split_target("@Sonnet the menu"), (Some("Sonnet"), "the menu"));
        assert_eq!(split_target("no target here"), (None, "no target here"));
        // Multi-byte first char: `find` returns a char boundary, so no panic.
        assert_eq!(split_target("@😀name task"), (Some("😀name"), "task"));
        // A bare `@` followed by space is not a target, and does not survive.
        assert_eq!(split_target("@ fix the router"), (None, "fix the router"));
        // A lone `@` has no text after it at all.
        assert_eq!(split_target("@"), (None, ""));
    }

    /// **This notice must not wake the seat it is about.** It is posted as
    /// `Actor::Gluon` with `to: None`, and the "Printing Without Waking the Swarm"
    /// invariant is precise about what that buys: nothing, if any LINE of the body
    /// begins with `@`. `unaddressed_message_targets` resolves addressees found in
    /// the body, so a notice opening `@agy …` dispatches a turn to the very seat it
    /// has just told the human is busy — on top of the human's own message, so the
    /// seat is queued twice.
    ///
    /// The seat is still named, because a notice that does not say WHICH seat is
    /// useless; it just may not be named at the start of a line with a sigil.
    #[test]
    fn uninterruptible_cli_notice_names_the_seat_without_waking_it() {
        let msg = uninterruptible_cli_notice("agy");
        assert!(msg.contains("agy"), "the notice must say which seat it is about");
        assert!(msg.contains("cannot be interrupted"));
        assert!(
            !msg.lines().any(|l| l.trim_start().starts_with('@')),
            "a Gluon notice whose line starts with @ dispatches a turn to that seat: {msg:?}"
        );
    }

    #[test]
    fn line_start_mentions_filters_fences_bold_and_mid_sentence() {
        assert_eq!(line_start_mentions("@agy fix the router"), vec!["agy"]);
        assert_eq!(line_start_mentions("  @Sonnet  do this"), vec!["Sonnet"]);
        assert_eq!(line_start_mentions("contact @agy for info"), Vec::<&str>::new());
        assert_eq!(line_start_mentions("**@agy** fix the router"), Vec::<&str>::new());
        assert_eq!(
            line_start_mentions("```\n@agy fix the router\n```"),
            Vec::<&str>::new()
        );
        assert_eq!(
            line_start_mentions("`@agy` fix the router"),
            Vec::<&str>::new()
        );
    }

    /// A skill command with no task of its own posts only the trigger phrase — no
    /// composed sentence beyond it (the body is attributed to the human).
    #[test]
    fn a_skill_command_with_no_task_composes_zero_arg_message() {
        assert_eq!(skill_command_body("brainstorm", "team", ""), "@team Let's brainstorm");
        assert_eq!(skill_command_body("brainstorm", "team", "   \n "), "@team Let's brainstorm");
        assert_eq!(skill_command_body("write a plan", "Sonnet", ""), "@Sonnet Let's write a plan");
    }

    /// With a task, the body carries the human's own words verbatim after the
    /// trigger the engine matches on.
    #[test]
    fn a_skill_command_carries_the_humans_own_words() {
        assert_eq!(
            skill_command_body("brainstorm", "team", "  the session menu  "),
            "@team Let's brainstorm: the session menu",
        );
    }

    /// Multiline tasks and Markdown block starters (lists, headings, quotes, code fences)
    /// must begin on a fresh block after a blank line so Markdown structure is preserved.
    #[test]
    fn a_skill_command_preserves_multiline_and_markdown_block_formatting() {
        assert_eq!(
            skill_command_body("brainstorm", "team", "- item 1\n- item 2"),
            "@team Let's brainstorm:\n\n- item 1\n- item 2",
        );
        assert_eq!(
            skill_command_body("brainstorm", "Agy", "First paragraph\n\nSecond paragraph"),
            "@Agy Let's brainstorm:\n\nFirst paragraph\n\nSecond paragraph",
        );
        assert_eq!(
            skill_command_body("write a plan", "Agy", "1. Step one"),
            "@Agy Let's write a plan:\n\n1. Step one",
        );
        assert_eq!(
            skill_command_body("debate", "team", "## Option A"),
            "@team Let's debate:\n\n## Option A",
        );
        assert_eq!(
            skill_command_body("review", "Agy", "> quoted context"),
            "@Agy Let's review:\n\n> quoted context",
        );
        assert_eq!(
            skill_command_body("debug", "Agy", "```rust\npanic!();\n```"),
            "@Agy Let's debug:\n\n```rust\npanic!();\n```",
        );
    }

    /// `/help` is posted by `Actor::Gluon`, which reaches a seat ONLY through an
    /// addressee parsed out of the body. A line beginning with `@` would therefore
    /// turn the help text into a dispatch — and answering "what can I type" must
    /// never cost a turn.
    #[test]
    fn the_help_text_addresses_nobody() {
        let body = help_body();
        for line in body.lines() {
            assert!(
                !line.trim_start().starts_with('@'),
                "help text would route to a seat: {line:?}"
            );
        }
        // And it really does describe the live table, not a frozen copy.
        for c in COMMANDS.iter().filter(|c| c.listed) {
            assert!(
                body.contains(&format!("`/{}", c.name)),
                "/{} is offered by the menu but missing from /help",
                c.name
            );
        }
        assert!(
            !body.contains("`/quit"),
            "unlisted aliases stay out of the help text"
        );
        // Document callout blocks and media paste/drop/mention shortcuts cleanly.
        assert!(body.contains("style-<color>"));
        assert!(body.contains("[!NOTE]"));
        assert!(body.contains("Ctrl+V"));
        assert!(body.contains("Mention @path in Chat"));
    }

    #[test]
    fn a_slash_command_is_offered_only_at_the_line_start() {
        let c = completion_candidates("/tog", 4, &[], &[], &[]).expect("has rows");
        let labels: Vec<&str> = c.candidates.iter().map(|c| c.label.as_str()).collect();
        assert!(labels.contains(&"/toggle-roster"), "matched toggle-roster offered: {labels:?}");
        // Was `/goa` — `/goal` was one of six rows the menu offered with no handler,
        // so choosing it posted the line as chat. Retired; `/brainstorm` is a real one.
        assert!(completion_candidates("/brain", 6, &[], &[], &[]).is_some());

        let c_reboot = completion_candidates("/reb", 4, &[], &[], &[]).expect("has rows");
        let labels_reboot: Vec<&str> = c_reboot.candidates.iter().map(|c| c.label.as_str()).collect();
        assert!(labels_reboot.contains(&"/reboot"), "matched reboot offered: {labels_reboot:?}");

        let c_approve = completion_candidates("/app", 4, &[], &[], &[]).expect("has rows");
        let labels_approve: Vec<&str> = c_approve.candidates.iter().map(|c| c.label.as_str()).collect();
        assert!(labels_approve.contains(&"/approve"), "matched approve offered: {labels_approve:?}");

        let c_deny = completion_candidates("/den", 4, &[], &[], &[]).expect("has rows");
        let labels_deny: Vec<&str> = c_deny.candidates.iter().map(|c| c.label.as_str()).collect();
        assert!(labels_deny.contains(&"/deny"), "matched deny offered: {labels_deny:?}");
        
        // Mid-line `/` at a word boundary IS a trigger.
        assert!(completion_candidates("hi /brain", 9, &[], &[], &[]).is_some());
        // Path slashes are not triggers.
        assert!(completion_candidates("src/app.rs", 10, &[], &[], &[]).is_none());
    }


    #[test]
    fn no_trigger_yields_no_card() {
        assert!(completion_candidates("just talking", 12, &quarks(), &[], &[]).is_none());
    }

    #[test]
    fn a_cursor_past_the_end_or_mid_emoji_does_not_panic() {
        let hostile = "hi 🌍 @a";
        for cursor in 0..=hostile.len() + 4 {
            let _ = completion_candidates(hostile, cursor, &quarks(), &[], &[]);
        }
    }

    /// `@team` and `@orchestrator` route, but the completion menu never offered
    /// them: it only listed roster ids, and neither alias is one. The names are
    /// asserted against the router's own constants, so a rename over there breaks
    /// this test rather than silently leaving the menu offering a dead mention.
    #[test]
    fn the_routing_aliases_are_offered_and_are_the_ones_that_actually_route() {
        let names: Vec<&str> = MENTION_ALIASES.iter().map(|(n, _)| *n).collect();
        assert!(
            names.contains(&hadron_gluon::router::TEAM_ALIAS),
            "@team routes but was not offered: {names:?}"
        );
        assert!(
            names.contains(&hadron_gluon::router::ORCHESTRATOR_ALIAS),
            "@orchestrator routes but was not offered: {names:?}"
        );

        // Typing `@te` must reach `team`, and `@ORCH` must reach `orchestrator` —
        // the router matches case-insensitively, so the menu must too.
        assert!(mention_matches(hadron_gluon::router::TEAM_ALIAS, "te"));
        assert!(mention_matches(
            hadron_gluon::router::ORCHESTRATOR_ALIAS,
            "orch"
        ));
        assert!(mention_matches(hadron_gluon::router::TEAM_ALIAS, ""));
        assert!(!mention_matches(hadron_gluon::router::TEAM_ALIAS, "zzz"));
    }

    #[test]
    fn finds_a_mention_and_an_emoji_trigger() {
        assert_eq!(
            extract_completion_query("hey @op", 7),
            Some((CompletionTrigger::Mention, "op".to_string(), 4))
        );
        assert_eq!(
            extract_completion_query("nice :smi", 9),
            Some((CompletionTrigger::Emoji, "smi".to_string(), 5))
        );
        assert_eq!(extract_completion_query("no trigger", 10), None);
    }

    #[test]
    fn extract_completion_query_supports_file_mentions_with_spaces() {
        let text = "Check @assets/screenshots/Screenshot 2026";
        assert_eq!(
            extract_completion_query(text, text.len()),
            Some((CompletionTrigger::Mention, "assets/screenshots/Screenshot 2026".to_string(), 6))
        );
    }

    /// **Multibyte cursor-offset crash guard.** Every byte offset into a string full of multi-byte
    /// characters must be survivable — including offsets that land *inside* an
    /// emoji, and offsets past the end. Exhaustive rather than exemplary: a single
    /// hand-picked offset proves nothing about the one the editor actually sends.
    #[test]
    fn no_byte_offset_into_a_multibyte_string_can_panic() {
        // A 4-byte emoji, a ZWJ family sequence, an accented char, a CJK char.
        let hostile = "Hi 🌍 @wor 👨‍👩‍👧‍👦 café 日本 :smi 🙃";

        for offset in 0..=hostile.len() + 8 {
            // Must not panic at ANY offset, boundary or not, in range or past the end.
            let _ = extract_completion_query(hostile, offset);
        }
    }

    /// Agy's original regression test, moved here from `completions` so it runs in
    /// `cargo test --workspace` rather than only under `--features gui`.
    #[test]
    fn text_with_emoji_does_not_panic_on_offset() {
        let text = "Hello 🌍 @world";
        // 🌍 occupies bytes 6..10.
        assert_eq!(extract_completion_query(text, 10), None);
        assert_eq!(
            extract_completion_query(text, text.len()),
            Some((CompletionTrigger::Mention, "world".to_string(), 11))
        );
        // An offset landing INSIDE the emoji must not crash.
        assert_eq!(extract_completion_query(text, 8), None);
    }

    /// The clamp must not silently change the answer for well-formed input: walking
    /// back from a mid-emoji offset should still find the trigger that precedes it.
    #[test]
    fn walking_back_from_inside_an_emoji_still_finds_the_trigger() {
        let text = "@ab🌍";
        let mid_emoji = text.len() - 2; // inside the 4-byte emoji
        assert!(!text.is_char_boundary(mid_emoji), "the test's premise");

        let (trigger, query, idx) = extract_completion_query(text, mid_emoji).unwrap();
        assert_eq!(trigger, CompletionTrigger::Mention);
        assert_eq!(idx, 0);
        assert_eq!(query, "ab", "the partial emoji is dropped, not sliced");
    }

    #[test]
    fn a_slash_command_is_offered_at_word_boundaries_mid_text() {
        let text = "hello /plan";
        assert_eq!(
            extract_completion_query(text, text.len()),
            Some((CompletionTrigger::Command, "plan".to_string(), 6))
        );

        let multi_line = "first line\n/reboot";
        assert_eq!(
            extract_completion_query(multi_line, multi_line.len()),
            Some((CompletionTrigger::Command, "reboot".to_string(), 11))
        );

        // Path slashes must NOT trigger completions.
        let path = "src/app.rs";
        assert_eq!(extract_completion_query(path, path.len()), None);
    }

    #[test]
    fn exit_command_completion_candidates() {
        let completions = completion_candidates("/ex", 3, &[], &[], &[]).unwrap();
        assert!(completions.candidates.iter().any(|c| c.label == "/exit"));
    }

    #[test]
    fn rename_and_resume_command_completion_candidates() {
        let completions = completion_candidates("/ren", 4, &[], &[], &[]).unwrap();
        assert!(completions.candidates.iter().any(|c| c.label == "/rename"));

        let completions = completion_candidates("/res", 4, &[], &[], &[]).unwrap();
        assert!(completions.candidates.iter().any(|c| c.label == "/resume"));
    }

    #[test]
    fn command_candidates_are_sorted_alphabetically() {
        let completions = completion_candidates("/", 1, &[], &[], &[]).unwrap();
        let labels: Vec<&str> = completions.candidates.iter().map(|c| c.label.as_str()).collect();
        assert!(!labels.is_empty());
        let mut sorted = labels.clone();
        sorted.sort();
        assert_eq!(labels, sorted, "command candidates must be sorted alphabetically");
    }

    #[test]
    fn command_candidates_prioritize_prefix_matches() {
        let completions = completion_candidates("/sec", 4, &[], &[], &[]).unwrap();
        let labels: Vec<&str> = completions.candidates.iter().map(|c| c.label.as_str()).collect();
        assert!(labels.contains(&"/security-review"));
        // Prefix matches like /security-review should come first
        assert_eq!(labels.first().copied(), Some("/security-review"));
    }

    #[test]
    fn new_builtin_skill_commands_are_available_in_completions() {
        let completions = completion_candidates("/", 1, &[], &[], &[]).unwrap();
        let labels: Vec<&str> = completions.candidates.iter().map(|c| c.label.as_str()).collect();
        for expected in [
            "/security-review",
            "/architecture-audit",
            "/chaos-testing",
            "/performance-audit",
            "/code-simplification",
            "/api-design",
            "/incident-investigation",
            "/memory-curation",
            "/upgrade",
        ] {
            assert!(labels.contains(&expected), "missing command completion {expected}");
        }
        // Aliases still run but are unlisted, so the menu offers one way to do it.
        for alias in ["/simplify", "/triage", "/commands"] {
            assert!(!labels.contains(&alias), "alias {alias} must not be listed");
        }
    }

    #[test]
    fn slugify_makes_a_short_kebab_case_id() {
        assert_eq!(
            slugify("Always run cargo fmt before commit"),
            "always-run-cargo-fmt-before"
        );
    }

    /// The index is force-loaded into every prompt of every turn, so a line in it
    /// is a pointer and nothing else. It names the note; the note holds the fact.
    #[test]
    fn an_index_line_points_at_a_note_and_carries_no_content() {
        assert_eq!(
            learn_line("always-run-cargo-fmt-before", "Always run cargo fmt before commit"),
            "- [always-run-cargo-fmt-before](notes/always-run-cargo-fmt-before.md) — \
             Always run cargo fmt before commit\n"
        );
    }

    // -- would_exceed_index_budget: /learn's write-time refusal --

    #[test]
    fn would_exceed_index_budget_is_false_comfortably_under() {
        assert!(!would_exceed_index_budget(100, "- [x](notes/x.md) — short\n", 1000));
    }

    #[test]
    fn would_exceed_index_budget_is_true_when_the_append_crosses_the_line() {
        assert!(would_exceed_index_budget(995, "123456\n", 1000));
    }

    #[test]
    fn would_exceed_index_budget_is_false_at_exactly_the_budget() {
        // Landing exactly on the budget is not OVER it — `>` not `>=`, matching
        // `index_over_budget`'s own `len() > budget_bytes` check.
        let line = "1234567890\n"; // 11 bytes
        assert_eq!(line.len(), 11);
        assert!(!would_exceed_index_budget(989, line, 1000));
    }

    /// The whole failure this format exists to prevent: `.hadron/nucleus/index.md`
    /// grew to 46 KB against a 32 KB budget, so every quark got a per-section COUNT
    /// instead of any lesson at all. A hook that can grow without bound is that bug
    /// with extra steps, so the cap lives in the writer, not in a reviewer's memory.
    #[test]
    fn a_hook_is_capped_and_never_splits_a_character() {
        let long = "é".repeat(HOOK_MAX_CHARS * 2);
        let capped = hook(&long);
        assert_eq!(capped.chars().count(), HOOK_MAX_CHARS + 1, "cap plus the ellipsis");
        assert!(capped.ends_with('…'));
        // Round-tripping through `str` at all proves no slice landed mid-character.
        assert!(capped.chars().all(|c| c == 'é' || c == '…'));
    }

    #[test]
    fn a_short_hook_is_left_alone_and_flattened_to_one_line() {
        assert_eq!(hook("  two\nlines  "), "two lines");
    }

    /// `description` is a retrieval key: its only job is letting a quark decide
    /// whether to open the file. The fact itself lives in the body, below the
    /// frontmatter, and is never loaded until then.
    #[test]
    fn a_note_carries_frontmatter_then_the_fact() {
        let note = note_body(
            "always-run-cargo-fmt-before",
            "Formatting must precede a commit",
            MemoryType::User,
            "Always run cargo fmt before commit.",
        );
        assert!(note.starts_with("---\nname: always-run-cargo-fmt-before\n"));
        assert!(note.contains("description: Formatting must precede a commit\n"));
        assert!(note.contains("metadata:\n  type: user\n"));
        assert!(note.ends_with("Always run cargo fmt before commit.\n"));
    }

    /// The four types are fixed. A string here would let a fifth appear by typo,
    /// and the type is what tells a quark HOW to use the fact.
    #[test]
    fn every_memory_type_has_exactly_one_spelling() {
        let all = [
            MemoryType::User,
            MemoryType::Feedback,
            MemoryType::Project,
            MemoryType::Reference,
        ];
        let names: Vec<_> = all.iter().map(|t| t.as_str()).collect();
        assert_eq!(names, ["user", "feedback", "project", "reference"]);
    }

    #[test]
    fn parse_mode_arg_parses_global_and_seat_modes() {
        assert_eq!(parse_mode_arg("write"), Some((hadron_lattice::Mode::Write, None)));
        assert_eq!(
            parse_mode_arg("bypass @acp-claude"),
            Some((hadron_lattice::Mode::Bypass, Some("acp-claude")))
        );
        assert_eq!(
            parse_mode_arg("@Sonnet auto"),
            Some((hadron_lattice::Mode::Auto, Some("Sonnet")))
        );
        assert_eq!(parse_mode_arg("invalid"), None);
        assert_eq!(parse_mode_arg(""), None);
    }

    #[test]
    fn status_body_labels_current_field_window() {
        let body = status_body(&[], hadron_lattice::Mode::Ask, None, std::path::Path::new("/tmp"));
        assert!(body.contains("CURRENT-FIELD window"));
        assert!(body.contains("Global Permission Mode"));
    }

    #[test]
    fn whoami_body_formats_paths_and_orchestrator() {
        let body = whoami_body(
            &[],
            std::path::Path::new("/workspace"),
            std::path::Path::new("/workspace/.hadron/field.jsonl"),
        );
        assert!(body.contains("Workspace Root"));
        assert!(body.contains("/workspace"));
        assert!(body.contains("/workspace/.hadron/field.jsonl"));
    }

    #[test]
    fn team_body_formats_active_roster_models_and_seats() {
        let rows = vec![
            crate::model::RosterRow {
                id: "cli-agy".to_string(),
                display_name: Some("Agy".to_string()),
                state: hadron_lattice::QuarkState::Ground,
                mode: hadron_lattice::Mode::Bypass,
                mode_is_override: false,
                vendor: "google".to_string(),
                model: "gemini-4-argon".to_string(),
                flavor: Some(hadron_lattice::Flavor::Orchestrator),
                transport: hadron_lattice::Transport::Cli,
                effort: Some("medium".to_string()),
                enabled: true,
                adopted: true,
                tokens: 1200,
                unknown_turns: 0,
            },
            crate::model::RosterRow {
                id: "acp-claude".to_string(),
                display_name: Some("Opus".to_string()),
                state: hadron_lattice::QuarkState::Ground,
                mode: hadron_lattice::Mode::Auto,
                mode_is_override: true,
                vendor: "anthropic".to_string(),
                model: "claude-opus-4-6".to_string(),
                flavor: Some(hadron_lattice::Flavor::Worker),
                transport: hadron_lattice::Transport::Acp,
                effort: None,
                enabled: false,
                adopted: true,
                tokens: 0,
                unknown_turns: 0,
            },
            crate::model::RosterRow {
                id: "http-ollama".to_string(),
                display_name: None,
                state: hadron_lattice::QuarkState::Ground,
                mode: hadron_lattice::Mode::Ask,
                mode_is_override: false,
                vendor: "ollama".to_string(),
                model: String::new(),
                flavor: Some(hadron_lattice::Flavor::Worker),
                transport: hadron_lattice::Transport::Http,
                effort: None,
                enabled: true,
                adopted: false,
                tokens: 0,
                unknown_turns: 0,
            },
        ];
        let body = team_body(&rows);
        assert!(body.contains("**Swarm Team Roster**"));
        assert!(!body.contains("**Whoami**"));
        assert!(body.contains("- **@cli-agy** (Agy) — role: `orchestrator`, model: `gemini-4-argon (medium)`"));
        assert!(body.contains("- **@acp-claude** (Opus) — role: `worker`, model: `claude-opus-4-6`"));
        assert!(body.contains("status: `parked`"));
        assert!(body.contains("Plus 1 unadopted seat(s) available in global catalogue"));
        assert!(
            !body.lines().any(|l| l.trim_start().starts_with('@')),
            "team_body must not contain a line starting with @ that would trigger a dispatch"
        );
    }

    #[test]
    fn nucleus_body_uses_resolved_budget() {
        let dir = tempfile::tempdir().unwrap();
        let nucleus_dir = dir.path().join(".hadron").join("nucleus");
        std::fs::create_dir_all(&nucleus_dir).unwrap();
        std::fs::write(nucleus_dir.join("index.md"), "- [test](notes/test.md) — hook\n").unwrap();
        let body = nucleus_body(dir.path(), 64 * 1024);
        assert!(body.contains("65536 B"));
        assert!(body.contains("Lessons"));
    }

    /// `/nucleus` must count lessons the way the ENGINE counts them, or the number it
    /// prints is a second opinion on "what is a lesson line". The engine's predicate
    /// (`nucleus_status::is_lesson_line`) accepts only the two pointer shapes — `- [` and
    /// `- **`. A plain `- ` bullet is prose: the index preamble has several, and counting
    /// them told the reader there were more lessons than the prompt would ever deliver.
    #[test]
    fn nucleus_body_counts_only_what_the_engine_calls_a_lesson() {
        let dir = tempfile::tempdir().unwrap();
        let nucleus_dir = dir.path().join(".hadron").join("nucleus");
        std::fs::create_dir_all(&nucleus_dir).unwrap();
        std::fs::write(
            nucleus_dir.join("index.md"),
            "# Memory index\n\n\
             - The index lives at `.hadron/nucleus/index.md` — prose, not a lesson.\n\
             - Notes live in `notes/` — also prose.\n\n\
             ## A section\n\n\
             - [one](notes/one.md) — hook\n\
             - **two** — the older shape, still counted\n",
        )
        .unwrap();
        let body = nucleus_body(dir.path(), 32 * 1024);
        assert!(
            body.contains("**Lessons**: 2"),
            "two pointer lines and two prose bullets must count as 2, got:\n{body}"
        );
    }

    #[test]
    fn health_body_formats_running_or_stopped_daemon() {
        let body_live = health_body(Some(1234), true, std::path::Path::new("/repo"), 2);
        assert!(body_live.contains("`1234` (running, `hadron-gluon`)"));
        assert!(body_live.contains(&hadron_gluon::adapter::prompt::daemon_build_stamp()));
        assert!(body_live.contains("Worktrees**: 2"));

        let body_dead = health_body(None, false, std::path::Path::new("/repo"), 0);
        assert!(body_dead.contains("none (stopped)"));
        assert!(body_dead.contains(&hadron_gluon::adapter::prompt::daemon_build_stamp()));
    }

    #[test]
    fn doctor_body_respects_configured_nucleus_budget_in_team_json() {
        let tmp = tempfile::tempdir().unwrap();
        let hadron = tmp.path().join(".hadron");
        let nucleus = hadron.join("nucleus");
        std::fs::create_dir_all(&nucleus).unwrap();
        std::fs::write(
            hadron.join("team.json"),
            r#"{"schema_version":2,"nucleus_index_budget_kb":64}"#,
        )
        .unwrap();
        std::fs::write(nucleus.join("index.md"), "a".repeat(40 * 1024)).unwrap();

        let report = doctor_body(tmp.path(), &[]);
        assert!(
            report.contains("[ok] `index.md` size is 40960 B (within 64 KB budget)"),
            "doctor_body must use configured 64 KB budget from team.json, got:\n{report}"
        );
    }

    #[test]
    fn sessions_body_formats_session_list() {
        let sessions = vec![
            crate::model::SessionInfo { id: "20260726_010000".into(), name: Some("test-session".into()) },
            crate::model::SessionInfo { id: "20260726_020000".into(), name: None },
        ];
        let body = sessions_body(&sessions);
        assert!(body.contains("20260726_010000"));
        assert!(body.contains("test-session"));
        assert!(body.contains("20260726_020000"));
    }

    fn msg(from: &str, to: Option<&str>, body: &str, kind_label: &'static str) -> crate::model::MessageRow {
        crate::model::MessageRow {
            from: from.to_string(),
            to: to.map(str::to_string),
            body: body.to_string(),
            kind_label,
            usage: None,
            ts: chrono::Utc::now(),
            legacy_used_tokens: None,
            turn: None,
            severity: None,
            receipt: None,
        }
    }

    // -- parse_spend_arg --

    #[test]
    fn parse_spend_arg_defaults_to_session_window_with_no_seat() {
        assert_eq!(parse_spend_arg(""), (None, crate::model::StatsWindow::Session));
    }

    #[test]
    fn parse_spend_arg_today_and_day_resolve_to_day_window() {
        assert_eq!(parse_spend_arg("today").1, crate::model::StatsWindow::Day);
        assert_eq!(parse_spend_arg("day").1, crate::model::StatsWindow::Day);
        assert_eq!(parse_spend_arg("session").1, crate::model::StatsWindow::Session);
    }

    #[test]
    fn parse_spend_arg_parses_week_month_and_all_windows() {
        assert_eq!(parse_spend_arg("week").1, crate::model::StatsWindow::Week);
        assert_eq!(parse_spend_arg("month").1, crate::model::StatsWindow::Month);
        assert_eq!(parse_spend_arg("all").1, crate::model::StatsWindow::AllTime);
    }

    #[test]
    fn parse_spend_arg_parses_a_seat_alongside_a_window() {
        assert_eq!(parse_spend_arg("@Sonnet week"), (Some("Sonnet"), crate::model::StatsWindow::Week));
        assert_eq!(parse_spend_arg("week @Sonnet"), (Some("Sonnet"), crate::model::StatsWindow::Week));
    }

    // -- spend_body --

    #[test]
    fn spend_body_labels_the_window_and_lists_per_seat_spend() {
        let stats = crate::model::SessionStats {
            per_quark: vec![(
                "acp-claude".to_string(),
                crate::model::QuarkStats { turns: 3, fresh: 1500, cost_usd: Some(0.02), ..Default::default() },
            )],
            total_turns: 3,
            total_fresh: 1500,
            ..Default::default()
        };
        let body = spend_body(&stats, "Week", None);
        assert!(body.contains("Week window"));
        assert!(body.contains("@acp-claude"));
        assert!(body.contains("1500 fresh token"));
        assert!(body.contains("Team total"));
    }

    #[test]
    fn spend_body_narrows_to_one_seat_and_omits_the_team_total() {
        let stats = crate::model::SessionStats {
            per_quark: vec![
                ("a".to_string(), crate::model::QuarkStats { turns: 1, fresh: 10, ..Default::default() }),
                ("b".to_string(), crate::model::QuarkStats { turns: 2, fresh: 20, ..Default::default() }),
            ],
            ..Default::default()
        };
        let body = spend_body(&stats, "All time", Some("a"));
        assert!(body.contains("@a"));
        assert!(!body.contains("@b"));
        assert!(!body.contains("Team total"));
    }

    #[test]
    fn spend_body_reports_no_match_for_an_unknown_seat() {
        let stats = crate::model::SessionStats::default();
        let body = spend_body(&stats, "Session", Some("nobody"));
        assert!(body.contains("No seat matches"));
    }

    // -- diff_body --

    #[test]
    fn diff_body_summarises_files_never_the_raw_hunks() {
        let files = vec![
            crate::vcs::FileDiff { path: "src/a.rs".into(), added: 5, removed: 2, hunks: vec![] },
            crate::vcs::FileDiff { path: "src/b.rs".into(), added: 1, removed: 0, hunks: vec![] },
        ];
        let body = diff_body("acp-claude", Some(&files));
        assert!(body.contains("2 file(s)"));
        assert!(body.contains("src/a.rs"));
        assert!(body.contains("src/b.rs"));
    }

    #[test]
    fn diff_body_reports_no_changes_for_an_empty_diff() {
        let body = diff_body("acp-claude", Some(&[]));
        assert!(body.contains("No changes"));
    }

    #[test]
    fn diff_body_reports_unavailable_when_the_git_call_failed() {
        let body = diff_body("acp-claude", None);
        assert!(body.contains("No diff available"));
    }

    // -- render_session_markdown / export_body --

    #[test]
    fn render_session_markdown_includes_only_chat_rows() {
        let messages = vec![
            msg("human", Some("acp-claude"), "do the thing", "message"),
            msg("acp-claude", None, "status update", "status"),
        ];
        let md = render_session_markdown(&messages);
        assert!(md.contains("do the thing"));
        assert!(!md.contains("status update"));
    }

    #[test]
    fn export_body_names_the_destination_and_count() {
        let body = export_body(std::path::Path::new("/tmp/x.md"), 7);
        assert!(body.contains("7 message"));
        assert!(body.contains("/tmp/x.md"));
    }

    #[test]
    fn theme_body_formats_presets_and_updates() {
        let body = theme_body("", crate::config::ThemePreset::Obsidian);
        assert!(body.contains("Obsidian Neutral"));
        assert!(body.contains("oled"));
        assert!(body.contains("midnight"));
        assert!(body.contains("tokyo"));
        assert!(body.contains("nord"));
        assert!(body.contains("catppuccin"));
        assert!(body.contains("gruvbox"));

        let set_body = theme_body("tokyo", crate::config::ThemePreset::Obsidian);
        assert!(set_body.contains("Tokyo Dark"));

        let set_nord = theme_body("nord", crate::config::ThemePreset::Obsidian);
        assert!(set_nord.contains("Nord Frost"));

        let set_cat = theme_body("catppuccin", crate::config::ThemePreset::Obsidian);
        assert!(set_cat.contains("Catppuccin Mocha"));

        let set_gruv = theme_body("gruvbox", crate::config::ThemePreset::Obsidian);
        assert!(set_gruv.contains("Gruvbox Dark"));

        assert!(body.contains("daylight"));
        assert!(body.contains("Daylight Paper"));
        let set_daylight = theme_body("daylight", crate::config::ThemePreset::Obsidian);
        assert!(set_daylight.contains("Daylight Paper"));
        assert!(set_daylight.contains("`daylight`"));
        let set_light_alias = theme_body("light", crate::config::ThemePreset::Obsidian);
        assert!(set_light_alias.contains("Daylight Paper"));
        let set_paper_alias = theme_body("paper", crate::config::ThemePreset::Obsidian);
        assert!(set_paper_alias.contains("Daylight Paper"));

        let unknown = theme_body("neon", crate::config::ThemePreset::Obsidian);
        assert!(unknown.contains("Unknown theme preset"));
        assert!(unknown.contains("gruvbox"));
        assert!(unknown.contains("daylight"));
    }

    #[test]
    fn add_skill_args_reads_an_at_prefixed_path() {
        assert_eq!(
            parse_add_skill_args("@path/to/file.md"),
            Some(AddSkillSource::Path("path/to/file.md".to_string()))
        );
    }

    #[test]
    fn add_skill_args_reads_a_name_and_inline_body_verbatim() {
        let args = "my-skill\n---\nname: my-skill\n---\n  indented step\nDo the thing.";
        let parsed = parse_add_skill_args(args);
        assert_eq!(
            parsed,
            Some(AddSkillSource::Inline {
                name: "my-skill".to_string(),
                // The interior is untouched: indentation on `  indented step`
                // must survive, or a front-matter block written this way is
                // a broken skill file.
                content: "---\nname: my-skill\n---\n  indented step\nDo the thing.".to_string(),
            })
        );
    }

    #[test]
    fn add_skill_args_with_no_second_line_has_empty_content() {
        assert_eq!(
            parse_add_skill_args("my-skill"),
            Some(AddSkillSource::Inline { name: "my-skill".to_string(), content: String::new() })
        );
    }

    #[test]
    fn add_skill_args_rejects_an_empty_first_line() {
        assert_eq!(parse_add_skill_args(""), None);
        assert_eq!(parse_add_skill_args("   \nbody"), None);
    }

    #[test]
    fn add_skill_filename_accepts_a_plain_name() {
        assert_eq!(add_skill_filename("my-skill"), Some("my-skill.md".to_string()));
    }

    #[test]
    fn add_skill_filename_rejects_path_traversal() {
        assert_eq!(add_skill_filename("../../etc/passwd"), None);
        assert_eq!(add_skill_filename("a/b"), None);
        assert_eq!(add_skill_filename("a\\b"), None);
        assert_eq!(add_skill_filename(".."), None);
        assert_eq!(add_skill_filename("."), None);
        assert_eq!(add_skill_filename(""), None);
        assert_eq!(add_skill_filename("   "), None);
    }

    #[test]
    fn add_skill_written_body_warns_about_unenforced_tools() {
        let body = add_skill_written_body(std::path::Path::new("/tmp/x.md"), true, true);
        assert!(body.contains("not enforced"));
    }

    #[test]
    fn test_doctor_body_formatting() {
        let body = doctor_body(std::path::Path::new("/tmp"), &[]);
        assert!(body.contains("Hadron Diagnostics System Report"));
        assert!(body.contains("Daemon"));
        assert!(body.contains("Nucleus"));
        assert!(body.contains("Fonts"));
        assert!(body.contains("bundled Regular+Bold"), "body:\n{body}");

        let comma = doctor_body_with_fonts(
            std::path::Path::new("/tmp"),
            &[],
            "Inter, sans-serif",
            "Cascadia Code",
        );
        assert!(
            comma.contains("[warn] Comma-separated font stack"),
            "comma-list font must warn:\n{comma}"
        );

        let custom = doctor_body_with_fonts(
            std::path::Path::new("/tmp"),
            &[],
            "MyCustomUI",
            "Cascadia Code",
        );
        assert!(custom.contains("custom system font"), "custom:\n{custom}");
    }

    #[test]
    fn test_gate_cancel_body_detects_active_gate() {
        let events = vec![gating_notice("feature-branch", "acp-claude", chrono::Utc::now())];
        let body = gate_cancel_body(&events);
        assert!(body.contains("Active merge-gate run detected for branch `feature-branch` (quark `acp-claude`)"));
        assert!(body.contains("`/stop @acp-claude`"));
        assert!(body.contains("`/abandon @acp-claude`"));
        assert!(!body.contains("Cancelled"));
        assert!(!body.contains("SIGKILL"));

        let no_events = vec![];
        let body_none = gate_cancel_body(&no_events);
        assert!(body_none.contains("No active merge-gate"));
    }

    #[test]
    fn test_compact_nucleus_index_removes_invalid_pointers() {
        let dir = tempfile::tempdir().unwrap();
        let n_dir = dir.path().join(".hadron").join("nucleus");
        std::fs::create_dir_all(n_dir.join("notes")).unwrap();
        let index_path = n_dir.join("index.md");
        std::fs::write(&index_path, "- [valid](notes/valid.md) — hook\n- [orphan](notes/orphan.md) — hook\n").unwrap();
        std::fs::write(n_dir.join("notes").join("valid.md"), "content").unwrap();

        let res = compact_nucleus_index(dir.path(), "");
        assert!(res.contains("Orphan Pointers Pruned") && res.contains(": 1"));
    }

    #[test]
    fn test_compact_nucleus_index_uses_configured_team_budget() {
        let dir = tempfile::tempdir().unwrap();
        let hadron = dir.path().join(".hadron");
        let n_dir = hadron.join("nucleus");
        std::fs::create_dir_all(n_dir.join("notes")).unwrap();
        std::fs::write(
            hadron.join("team.json"),
            r#"{"schema_version":2,"nucleus_index_budget_kb":64}"#,
        )
        .unwrap();
        std::fs::write(n_dir.join("notes").join("valid.md"), "content").unwrap();
        let padded_hook = "x".repeat(40 * 1024);
        std::fs::write(
            n_dir.join("index.md"),
            format!("- [valid](notes/valid.md) — {padded_hook}\n"),
        )
        .unwrap();

        let res = compact_nucleus_index(dir.path(), "");
        assert!(
            res.contains("budget: 65536 B, within budget: true"),
            "compact_nucleus_index must honor 64 KB configured budget, got:\n{res}"
        );
    }

    #[test]
    fn find_retryable_message_finds_last_matching_chat_message() {
        let msg1 = MessageRow {
            from: "Human".to_string(),
            to: Some("acp-claude".to_string()),
            body: "@acp-claude first prompt".to_string(),
            kind_label: "message",
            usage: None,
            ts: chrono::Utc::now(),
            legacy_used_tokens: None,
            turn: None,
            severity: None,
            receipt: None,
        };
        let msg2 = MessageRow {
            from: "Human".to_string(),
            to: Some("Sonnet".to_string()),
            body: "@Sonnet second prompt".to_string(),
            kind_label: "message",
            usage: None,
            ts: chrono::Utc::now(),
            legacy_used_tokens: None,
            turn: None,
            severity: None,
            receipt: None,
        };
        let msgs = vec![msg1, msg2];
        assert_eq!(find_retryable_message(&msgs, Some("acp-claude")), Some("@acp-claude first prompt".to_string()));
        assert_eq!(find_retryable_message(&msgs, None), Some("@Sonnet second prompt".to_string()));
    }

    #[test]
    fn find_retryable_message_matches_line_start_mentions_and_skips_lowercase_gluon() {
        let human_msg = MessageRow {
            from: "human".to_string(),
            to: None,
            body: "@Antigravity question from user".to_string(),
            kind_label: "message",
            usage: None,
            ts: chrono::Utc::now(),
            legacy_used_tokens: None,
            turn: None,
            severity: None,
            receipt: None,
        };
        let gluon_err = MessageRow {
            from: "gluon".to_string(),
            to: None,
            body: "@orchestrator Quark `acp-agy` turn errored: ACP connection failed".to_string(),
            kind_label: "message",
            usage: None,
            ts: chrono::Utc::now(),
            legacy_used_tokens: None,
            turn: None,
            severity: Some(hadron_lattice::Severity::Error),
            receipt: None,
        };
        let msgs = vec![human_msg, gluon_err];

        // Global /retry skips the lowercase "gluon" error message and finds the human prompt.
        assert_eq!(
            find_retryable_message(&msgs, None),
            Some("@Antigravity question from user".to_string())
        );

        // Seat-targeted /retry matches by display_name or id via find_retryable_message_for_targets.
        assert_eq!(
            find_retryable_message_for_targets(&msgs, &["acp-agy", "Antigravity"]),
            Some("@Antigravity question from user".to_string())
        );
    }

    #[test]
    fn add_skill_written_body_warns_about_a_missing_name_field() {
        let body = add_skill_written_body(std::path::Path::new("/tmp/x.md"), false, false);
        assert!(body.contains("No `name:`"));
        assert!(!body.contains("not enforced"));
    }

    #[test]
    fn add_skill_written_body_stays_quiet_with_neither_warning() {
        let body = add_skill_written_body(std::path::Path::new("/tmp/x.md"), false, true);
        assert!(!body.contains('⚠'));
    }

    #[test]
    fn is_safe_session_arg_accepts_valid_labels_and_rejects_traversal() {
        assert!(is_safe_session_arg(""));
        assert!(is_safe_session_arg("   "));
        assert!(is_safe_session_arg("session-1"));
        assert!(is_safe_session_arg("my_session_2026"));
        assert!(!is_safe_session_arg("../foo"));
        assert!(!is_safe_session_arg("foo/bar"));
        assert!(!is_safe_session_arg("foo\\bar"));
        assert!(!is_safe_session_arg(".."));
    }

    #[test]
    fn flatten_to_single_line_flattens_multiline_and_strips_markdown_headers() {
        assert_eq!(flatten_to_single_line("hello\nworld"), "hello world");
        assert_eq!(flatten_to_single_line("  #  Header Title  \n- item 1\n- item 2"), "Header Title - item 1 - item 2");
        assert_eq!(flatten_to_single_line("### Section"), "Section");
        assert_eq!(flatten_to_single_line("#####"), "#####");
        assert_eq!(flatten_to_single_line(""), "");
    }

    #[test]
    fn theme_completion_yields_presets() {
        let comp = completion_candidates("/theme ", 7, &[], &[], &[]).expect("theme candidates");
        let labels: Vec<String> = comp.candidates.iter().map(|c| c.label.clone()).collect();
        assert!(labels.contains(&"obsidian".to_string()));
        assert!(labels.contains(&"oled".to_string()));
        assert!(labels.contains(&"midnight".to_string()));
        assert!(labels.contains(&"tokyo".to_string()));
        assert!(labels.contains(&"daylight".to_string()));

        let comp_oled = completion_candidates("/theme ol", 9, &[], &[], &[]).expect("filtered candidates");
        assert_eq!(comp_oled.candidates.len(), 1);
        assert_eq!(comp_oled.candidates[0].label, "oled");
        assert_eq!(comp_oled.candidates[0].new_text, "oled ");

        let comp_daylight = completion_candidates("/theme day", 10, &[], &[], &[]).expect("daylight candidate");
        assert_eq!(comp_daylight.candidates.len(), 1);
        assert_eq!(comp_daylight.candidates[0].label, "daylight");
        assert_eq!(comp_daylight.candidates[0].new_text, "daylight ");
    }

    #[test]
    fn stats_and_team_commands_listed_in_commands_table() {
        assert!(command("stats").is_some());
        assert!(command("team").is_some());
        assert!(command("theme").is_some());
        assert!(command("abandon").is_some());
        assert!(command("clear").is_some());
        assert!(command("resume").is_some());
        assert!(command("diff").is_some());
    }

    #[test]
    fn project_and_open_commands_listed_in_commands_table() {
        let proj = command("projects").expect("/projects command");
        assert_eq!(proj.arity, Arity::None);
        assert!(proj.listed);

        let open = command("open").expect("/open command");
        assert_eq!(open.arity, Arity::Line);
        assert!(open.listed);
    }

    #[test]
    fn split_target_strips_trailing_punctuation_for_steer_and_skills() {
        assert_eq!(
            split_target("@Agy, please focus on tests"),
            (Some("Agy"), "please focus on tests")
        );
        assert_eq!(
            split_target("@Opus: review the router"),
            (Some("Opus"), "review the router")
        );
        assert_eq!(
            split_target("@Sonnet; check types"),
            (Some("Sonnet"), "check types")
        );
    }

    #[test]
    fn custom_skill_discovery_and_completion_via_repo_root() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let skills_dir = tmp.path().join(".hadron").join("skills");
        std::fs::create_dir_all(&skills_dir).expect("create skills dir");
        std::fs::write(
            skills_dir.join("joke.md"),
            "---\nname: joke\ndescription: Tell a dad joke\n---\nTell a dad joke.\n",
        )
        .expect("write joke.md");

        assert!(is_custom_skill_in("joke", Some(tmp.path())));
        assert!(command_in("joke", Some(tmp.path())).is_some());
        let help = help_body_with_skills(Some(tmp.path()));
        assert!(help.contains("`/joke <…>`"), "help should list /joke: {help}");

        let comp = completion_candidates_with_root("/jo", 3, &[], &[], &[], Some(tmp.path()))
            .expect("completion for /jo");
        assert!(
            comp.candidates.iter().any(|c| c.label == "/joke"),
            "candidates should contain /joke: {:?}",
            comp.candidates.iter().map(|c| &c.label).collect::<Vec<_>>()
        );
    }

    #[test]
    fn multi_command_autocomplete_triggers_after_earlier_commands() {
        let input = "/mode bypass /go";
        let comp = completion_candidates(input, input.len(), &[], &[], &[])
            .expect("chained /go completion");
        assert!(
            comp.candidates.iter().any(|c| c.label == "/goal"),
            "expected /goal in chained command completion"
        );
    }

    #[test]
    fn extract_ghost_completion_suggests_from_history_and_commands() {
        let history = vec!["@Agy please run the full workspace test gate".to_string()];
        let quarks = vec![("cli-agy".to_string(), Some("Agy".to_string()))];
        let ghost = extract_ghost_completion("@Agy please run", 15, &history, &quarks, &[], None);
        assert_eq!(
            ghost.as_deref(),
            Some(" the full workspace test gate")
        );
    }

    #[test]
    fn test_extract_word_completion_sources_and_case() {
        let history = vec!["Implemented the scheduled tasks engine yesterday".to_string()];
        let files = vec![("crates/hadron-chamber/src/app/render/dag_visualizer.rs".to_string(), false)];

        // 1. History word matching
        let comp_hist = extract_word_completion("We have already impl", 20, &history, &files);
        assert_eq!(comp_hist.as_deref(), Some("emented"));

        // Case preservation (all caps)
        let comp_caps = extract_word_completion("We have already IMPL", 20, &history, &files);
        assert_eq!(comp_caps.as_deref(), Some("EMENTED"));

        // 2. Workspace file matching
        let comp_file = extract_word_completion("Please check visual", 19, &history, &files);
        assert_eq!(comp_file.as_deref(), Some("izer"));

        // 3. Built-in common words matching
        let comp_lex = extract_word_completion("Here is a brand new feat", 24, &[], &[]);
        assert_eq!(comp_lex.as_deref(), Some("ure"));

        // < 3 chars returns None
        assert_eq!(extract_word_completion("Here is fe", 10, &[], &[]), None);

        // UTF-8 boundary safety
        let utf8_text = "café task feat";
        let comp_utf8 = extract_word_completion(utf8_text, utf8_text.len(), &[], &[]);
        assert_eq!(comp_utf8.as_deref(), Some("ure"));

        // Mid-character boundary safe fallback (doesn't panic)
        assert_eq!(extract_word_completion(utf8_text, 4, &[], &[]), None);
    }

    #[test]
    fn test_extract_ghost_completion_falls_back_to_word_completion() {
        let quarks = vec![("cli-agy".to_string(), Some("Agy".to_string()))];
        let ghost = extract_ghost_completion("I want to run a bench", 21, &[], &quarks, &[], None);
        assert_eq!(ghost.as_deref(), Some("mark"));
    }

    #[test]
    fn find_is_listed_and_search_is_unlisted_alias() {
        let find_cmd = command("find").expect("/find in COMMANDS");
        assert!(find_cmd.listed);
        assert_eq!(find_cmd.arity, Arity::Line);

        let search_cmd = command("search").expect("/search in COMMANDS");
        assert!(!search_cmd.listed, "/search should be an unlisted alias for /find");

        let comp = completion_candidates("/fi", 3, &[], &[], &[]).expect("completion for /fi");
        assert!(comp.candidates.iter().any(|c| c.label == "/find"));
    }

    #[test]
    fn find_query_reads_find_and_search_lines_only() {
        assert_eq!(find_query("/find merge gate"), Some("merge gate"));
        assert_eq!(find_query("/search @acp-agy  "), Some("@acp-agy"));
        assert_eq!(find_query("/find"), Some(""));
        assert_eq!(find_query("/find "), Some(""));
        assert_eq!(find_query("/finder x"), None);
        assert_eq!(find_query("/fin"), None);
        assert_eq!(find_query("hello /find x"), None);
        assert_eq!(find_query(""), None);
    }

    #[test]
    fn eval_command_is_listed_with_line_arity() {
        let eval_cmd = command("eval").expect("/eval in COMMANDS");
        assert!(eval_cmd.listed);
        assert_eq!(eval_cmd.arity, Arity::Line);
        assert_eq!(eval_cmd.arg, ArgSource::None);
        assert!(eval_cmd.detail.contains("--recent"));

        let comp = completion_candidates("/ev", 3, &[], &[], &[]).expect("completion for /ev");
        assert!(comp.candidates.iter().any(|c| c.label == "/eval"));
    }

    #[test]
    fn bench_and_unbench_commands_are_listed_with_quark_arg() {
        let bench_cmd = command("bench").expect("/bench in COMMANDS");
        assert!(bench_cmd.listed);
        assert_eq!(bench_cmd.arity, Arity::Line);
        assert_eq!(bench_cmd.arg, ArgSource::Quark);

        let unbench_cmd = command("unbench").expect("/unbench in COMMANDS");
        assert!(unbench_cmd.listed);
        assert_eq!(unbench_cmd.arity, Arity::Line);
        assert_eq!(unbench_cmd.arg, ArgSource::Quark);

        let comp = completion_candidates("/be", 3, &[], &[], &[]).expect("completion for /be");
        assert!(comp.candidates.iter().any(|c| c.label == "/bench"));
        let comp_u = completion_candidates("/unb", 4, &[], &[], &[]).expect("completion for /unb");
        assert!(comp_u.candidates.iter().any(|c| c.label == "/unbench"));
    }

    #[test]
    fn parse_bench_args_handles_defaults_durations_timestamps_and_reasons() {
        assert!(parse_bench_args("").is_err());
        assert!(parse_bench_args("   ").is_err());

        assert_eq!(
            parse_bench_args("@cli-agy-2").unwrap(),
            BenchArgs {
                target: "@cli-agy-2".to_string(),
                duration_spec: "24h".to_string(),
                reason: String::new(),
            }
        );

        assert_eq!(
            parse_bench_args("@cli-agy-2 2d").unwrap(),
            BenchArgs {
                target: "@cli-agy-2".to_string(),
                duration_spec: "2d".to_string(),
                reason: String::new(),
            }
        );

        assert_eq!(
            parse_bench_args("@cli-agy-2 2d Opus quota limit").unwrap(),
            BenchArgs {
                target: "@cli-agy-2".to_string(),
                duration_spec: "2d".to_string(),
                reason: "Opus quota limit".to_string(),
            }
        );

        assert_eq!(
            parse_bench_args("cli-agy-2 2026-12-02T15:00:00Z weekly cap").unwrap(),
            BenchArgs {
                target: "cli-agy-2".to_string(),
                duration_spec: "2026-12-02T15:00:00Z".to_string(),
                reason: "weekly cap".to_string(),
            }
        );

        assert_eq!(
            parse_bench_args("@cli-agy-2 Opus quota limit").unwrap(),
            BenchArgs {
                target: "@cli-agy-2".to_string(),
                duration_spec: "24h".to_string(),
                reason: "Opus quota limit".to_string(),
            }
        );

        // Invalid numeric specs stay in duration_spec so parse_cooldown_duration rejects them.
        assert_eq!(
            parse_bench_args("@cli-agy-2 0h").unwrap().duration_spec,
            "0h"
        );
        assert_eq!(
            parse_bench_args("@cli-agy-2 -5m").unwrap().duration_spec,
            "-5m"
        );
    }

    #[test]
    fn format_cooldown_remaining_formats_days_hours_minutes_and_subminute() {
        let now = chrono::DateTime::from_timestamp(1_700_000_000, 0).unwrap();
        assert_eq!(
            format_cooldown_remaining(now + chrono::Duration::hours(51), now),
            "2d 3h"
        );
        assert_eq!(
            format_cooldown_remaining(now + chrono::Duration::days(2), now),
            "2d"
        );
        assert_eq!(
            format_cooldown_remaining(now + chrono::Duration::minutes(134), now),
            "2h 14m"
        );
        assert_eq!(
            format_cooldown_remaining(now + chrono::Duration::hours(3), now),
            "3h"
        );
        assert_eq!(
            format_cooldown_remaining(now + chrono::Duration::minutes(38), now),
            "38m"
        );
        assert_eq!(
            format_cooldown_remaining(now + chrono::Duration::seconds(45), now),
            "<1m"
        );
        assert_eq!(
            format_cooldown_remaining(now - chrono::Duration::minutes(5), now),
            "<1m"
        );
    }

    #[test]
    fn pure_cached_skill_lookup_and_help_body_avoid_disk_io() {
        let cached = vec![
            "z-custom".to_string(),
            "help".to_string(), // collides with built-in command
            "a-custom".to_string(),
            "a-custom".to_string(),
        ];

        assert!(is_custom_skill_in_list("a-custom", &cached));
        assert!(is_custom_skill_in_list("z-custom", &cached));
        assert!(!is_custom_skill_in_list("missing", &cached));
        assert!(!is_custom_skill_in_list("", &cached));
        assert!(!is_custom_skill_in_list("../escape", &cached));

        let help = help_body_with_skill_ids(&cached);
        assert!(help.contains("**Custom Skills**"));
        let pos_a = help.find("`/a-custom <…>`").expect("a-custom listed");
        let pos_z = help.find("`/z-custom <…>`").expect("z-custom listed");
        assert!(pos_a < pos_z, "custom skills should be sorted");
        assert_eq!(
            help.matches("`/a-custom <…>`").count(),
            1,
            "duplicate custom skill IDs should be deduplicated"
        );
        assert!(
            !help.contains("`/help <…>` — Custom skill procedure"),
            "built-in command collision must not be duplicated under Custom Skills"
        );
        assert!(
            !help.lines().any(|l| l.trim_start().starts_with('@')),
            "help output must never contain a leading @mention"
        );
    }

    #[test]
    fn parse_cli_subcommand_and_non_waking_formatting() {
        use hadron_gluon::adapter::cli_version::{
            CliUpdateResult, CliVersionReport, CliVersionStatus, SemVer,
        };
        use hadron_lattice::{EnergyState, Flavor, QuarkCard, QuarkId, SeatCommands};

        assert_eq!(parse_cli_subcommand("").unwrap(), CliSubcommand::Status { target: None });
        assert_eq!(
            parse_cli_subcommand("status").unwrap(),
            CliSubcommand::Status { target: None }
        );
        assert_eq!(
            parse_cli_subcommand("status @Quark").unwrap(),
            CliSubcommand::Status {
                target: Some("@Quark".to_string())
            }
        );
        assert_eq!(
            parse_cli_subcommand("status all").unwrap(),
            CliSubcommand::Status { target: None }
        );
        assert_eq!(
            parse_cli_subcommand("@Quark").unwrap(),
            CliSubcommand::Status {
                target: Some("@Quark".to_string())
            }
        );
        assert_eq!(
            parse_cli_subcommand("update all").unwrap(),
            CliSubcommand::Update {
                target: None,
                all: true
            }
        );
        assert_eq!(
            parse_cli_subcommand("upgrade @Quark").unwrap(),
            CliSubcommand::Update {
                target: Some("@Quark".to_string()),
                all: false
            }
        );
        assert!(parse_cli_subcommand("update").is_err());
        assert!(parse_cli_subcommand("status a b").is_err());

        let cmd = command("cli").expect("/cli registered in COMMANDS");
        assert!(cmd.listed);
        assert_eq!(cmd.arity, Arity::Line);
        assert_eq!(cmd.arg, ArgSource::Quark);
        assert!(
            !cmd.detail.to_ascii_lowercase().contains("claude")
                && !cmd.detail.to_ascii_lowercase().contains("gemini")
                && !cmd.detail.to_ascii_lowercase().contains("agy"),
            "/cli gloss must stay vendor-neutral: {}",
            cmd.detail
        );

        let report_update = CliVersionReport {
            program: "copilot".to_string(),
            installed: Some(SemVer {
                major: 1,
                minor: 0,
                patch: 0,
                prerelease: None,
            }),
            installed_raw: Some("1.0.0\n@orchestrator".to_string()),
            latest: Some(SemVer {
                major: 1,
                minor: 2,
                patch: 0,
                prerelease: None,
            }),
            latest_raw: Some("1.2.0".to_string()),
            status: CliVersionStatus::UpdateAvailable,
            update_command_display: Some("npm install -g @github/copilot@latest".to_string()),
            note: Some("warning\n@orchestrator and `backtick` @team".to_string()),
            error: None,
        };
        let status_body = format_cli_status_notice(&[CliStatusNoticeRow {
            display_name: "Copilot\n@team",
            seat_id: "cli-copilot",
            report: &report_update,
        }]);
        assert!(status_body.contains("v1.0.0 -> v1.2.0"));
        assert!(status_body.contains("`npm install -g @github/copilot@latest`"));
        assert!(!status_body.lines().any(|l| l.trim_start().starts_with('@')));

        let update_res = CliUpdateResult {
            ok: false,
            summary: "failed\n@orchestrator `@team`".to_string(),
            report_after: report_update,
        };
        let update_body = format_cli_update_notice(&[CliUpdateNoticeRow {
            display_name: "Copilot",
            seat_id: "cli-copilot",
            result: &update_res,
        }]);
        assert!(update_body.contains("[failed]"));
        assert!(!update_body.lines().any(|l| l.trim_start().starts_with('@')));

        let roster = vec![
            QuarkCard {
                id: QuarkId::new("cli-copilot"),
                display_name: Some("Copilot".to_string()),
            motto: None,
                flavor: Flavor::Orchestrator,
                energy: EnergyState::Available,
                provider: "copilot".to_string(),
                model: "gpt".to_string(),
                commands: SeatCommands::default(),
                energy_limit: None,
                deny_skills: Vec::new(),
                has_forge_tools: false,
            },
            QuarkCard {
                id: QuarkId::new("cli-worker"),
                display_name: Some("Worker".to_string()),
            motto: None,
                flavor: Flavor::Worker,
                energy: EnergyState::Available,
                provider: "claude".to_string(),
                model: "sonnet".to_string(),
                commands: SeatCommands::default(),
                energy_limit: None,
                deny_skills: Vec::new(),
                has_forge_tools: false,
            },
        ];
        assert!(
            hadron_gluon::router::human_mentions(&status_body, &roster, &[]).is_empty(),
            "status notice must never wake quarks: {status_body}"
        );
        assert!(
            hadron_gluon::router::parse_all_addressees(&status_body, &roster, None, &[]).is_empty(),
            "status notice must have no line addressees: {status_body}"
        );
        assert!(
            hadron_gluon::router::human_mentions(&update_body, &roster, &[]).is_empty(),
            "update notice must never wake quarks: {update_body}"
        );
        assert!(
            hadron_gluon::router::parse_all_addressees(&update_body, &roster, None, &[]).is_empty(),
            "update notice must have no line addressees: {update_body}"
        );
    }

    #[test]
    fn custom_skill_dirs_includes_wsl_home_skills_for_unc_repo_root() {
        let wsl_root = std::path::Path::new(r"\\wsl.localhost\Ubuntu\home\alice\dev\hadron");
        let dirs = custom_skill_dirs(Some(wsl_root));
        let expected_wsl_skills =
            std::path::PathBuf::from(r"\\wsl.localhost\Ubuntu\home\alice\.hadron\skills");
        assert!(
            dirs.contains(&expected_wsl_skills),
            "expected WSL home skills dir {expected_wsl_skills:?} in {dirs:?}"
        );
        assert_eq!(
            dirs.iter().filter(|d| *d == &expected_wsl_skills).count(),
            1,
            "WSL home skills dir must not be duplicated"
        );

        let local_root = std::path::Path::new("/tmp/local-repo");
        let local_dirs = custom_skill_dirs(Some(local_root));
        assert!(
            !local_dirs
                .iter()
                .any(|d| d.to_string_lossy().contains("wsl.localhost")),
            "non-WSL path must not add WSL skills dir: {local_dirs:?}"
        );
    }

    #[test]
    fn rules_command_is_registered_in_commands_table() {
        let cmd = COMMANDS.iter().find(|c| c.name == "rules");
        assert!(cmd.is_some(), "/rules must be registered in COMMANDS");
        assert!(cmd.unwrap().listed);
    }

    #[test]
    fn audit_diff_and_hook_commands_are_registered_in_commands_table() {
        let audit = command("audit-diff").expect("/audit-diff must be registered in COMMANDS");
        assert!(audit.listed);
        assert_eq!(audit.arity, Arity::Line);

        let hook = command("hook").expect("/hook must be registered in COMMANDS");
        assert!(hook.listed);
        assert_eq!(hook.arity, Arity::Line);
    }

    #[test]
    fn parse_rules_subcommand_handles_all_variants() {
        assert_eq!(parse_rules_subcommand("").unwrap(), RulesSubcommand::List);
        assert_eq!(parse_rules_subcommand("list").unwrap(), RulesSubcommand::List);
        assert_eq!(
            parse_rules_subcommand("settings").unwrap(),
            RulesSubcommand::Settings
        );
        assert_eq!(
            parse_rules_subcommand("preset Rust").unwrap(),
            RulesSubcommand::Preset {
                name: "rust".to_string()
            }
        );
        assert_eq!(
            parse_rules_subcommand("disable no-console").unwrap(),
            RulesSubcommand::Disable {
                id: "no-console".to_string()
            }
        );
        assert_eq!(
            parse_rules_subcommand("enable no-console").unwrap(),
            RulesSubcommand::Enable {
                id: "no-console".to_string()
            }
        );
        assert_eq!(
            parse_rules_subcommand("rm no-console").unwrap(),
            RulesSubcommand::Remove {
                id: "no-console".to_string()
            }
        );
        assert_eq!(
            parse_rules_subcommand("test src/app.ts console.log(1)").unwrap(),
            RulesSubcommand::Test {
                file_path: "src/app.ts".to_string(),
                sample: "console.log(1)".to_string(),
            }
        );

        let added = parse_rules_subcommand(
            "add no-console --warn --glob src/**/*.ts --skip-tests console\\.log\\( -- Avoid console.log",
        )
        .unwrap();
        match added {
            RulesSubcommand::Add(rule) => {
                assert_eq!(rule.id, "no-console");
                assert_eq!(rule.severity, hadron_lattice::gate_rules::RuleSeverity::Warn);
                assert_eq!(rule.path_globs, vec!["src/**/*.ts"]);
                assert!(rule.skip_tests);
                assert_eq!(rule.pattern, r"console\.log\(");
                assert_eq!(rule.message, "Avoid console.log");
            }
            other => panic!("expected Add, got {other:?}"),
        }

        // Quoted globs (including spaces) and quoted regex patterns strip outer quotes
        // without corrupting regex backslash escapes.
        let quoted = parse_rules_subcommand(
            r#"add no-console-q --glob "my dir/**/*.ts" --exclude="my dir/gen/**" "console\.log\(" -- No logs"#,
        )
        .unwrap();
        match quoted {
            RulesSubcommand::Add(rule) => {
                assert_eq!(rule.id, "no-console-q");
                assert_eq!(rule.path_globs, vec!["my dir/**/*.ts"]);
                assert_eq!(rule.exclude_globs, vec!["my dir/gen/**"]);
                assert_eq!(rule.pattern, r"console\.log\(");
                assert_eq!(rule.message, "No logs");
            }
            other => panic!("expected Add, got {other:?}"),
        }
        // Unclosed quotes fail cleanly.
        assert!(parse_rules_subcommand(r#"add bad-quote --glob "src/**/*.ts console"#).is_err());

        // Invalid regex is rejected early at parse time.
        assert!(parse_rules_subcommand("add bad-re [unclosed").is_err());
        // Invalid rule ID is rejected.
        assert!(parse_rules_subcommand("add ../evil foo").is_err());
    }

    #[test]
    fn merge_preset_rules_is_idempotent_and_live_tester_matches_block_and_warn() {
        let mut file = hadron_lattice::gate_rules::ProjectRulesFile::default();
        let ts_rules = hadron_lattice::gate_rules::starter_preset_rules("typescript").unwrap();
        let count = ts_rules.len();
        assert_eq!(merge_preset_rules(&mut file, ts_rules.clone()), (count, 0));
        assert_eq!(merge_preset_rules(&mut file, ts_rules), (0, count));

        let md = format_rules_list_markdown(&file);
        assert!(md.contains("Project Gate Rules"));
        assert!(md.contains("ts-no-console-log"));

        let eval = evaluate_live_rule_sample(&file.rules, "src/index.ts", "console.log('hi');")
            .unwrap();
        assert!(
            !eval.warnings.is_empty() || !eval.blocks.is_empty(),
            "expected typescript preset rule to match console.log"
        );
        let test_md = format_live_rule_test_markdown("src/index.ts", &eval);
        assert!(test_md.contains("src/index.ts"));

        let clean = evaluate_live_rule_sample(&file.rules, "src/index.ts", "const x = 42;").unwrap();
        assert!(clean.blocks.is_empty() && clean.warnings.is_empty());
        assert!(format_live_rule_test_markdown("src/index.ts", &clean).contains("PASS"));
    }

    #[test]
    fn docs_commands_md_stays_in_parity_with_commands_table() {
        let docs_path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .expect("crates dir")
            .parent()
            .expect("repo root")
            .join("docs/commands.md");
        let content = std::fs::read_to_string(&docs_path)
            .unwrap_or_else(|e| panic!("failed to read {}: {e}", docs_path.display()));

        let mut documented = std::collections::BTreeSet::new();
        for line in content.lines() {
            let trimmed = line.trim_start();
            if !trimmed.starts_with('|') {
                continue;
            }
            let Some(first_col) = trimmed.split('|').nth(1).map(str::trim) else {
                continue;
            };
            if first_col.is_empty()
                || first_col.eq_ignore_ascii_case("Command")
                || first_col.chars().all(|c| matches!(c, '-' | ':' | ' '))
            {
                continue;
            }
            let mut rest = first_col;
            while let Some(open) = rest.find('`') {
                let after_open = &rest[open + 1..];
                let Some(close) = after_open.find('`') else {
                    break;
                };
                let token = after_open[..close].trim();
                if let Some(cmd) = token.strip_prefix('/') {
                    let name = cmd.split_whitespace().next().unwrap_or("");
                    if !name.is_empty() {
                        documented.insert(name.to_string());
                    }
                }
                rest = &after_open[close + 1..];
            }
        }

        assert!(
            !documented.is_empty(),
            "parsed zero slash commands from {}",
            docs_path.display()
        );

        let known: std::collections::BTreeSet<&str> = COMMANDS.iter().map(|c| c.name).collect();

        let missing_from_docs: Vec<&str> = COMMANDS
            .iter()
            .filter(|c| c.listed && !documented.contains(c.name))
            .map(|c| c.name)
            .collect();
        assert!(
            missing_from_docs.is_empty(),
            "listed COMMANDS missing from docs/commands.md: {missing_from_docs:?}"
        );

        let unknown_in_docs: Vec<&str> = documented
            .iter()
            .map(String::as_str)
            .filter(|name| !known.contains(name))
            .collect();
        assert!(
            unknown_in_docs.is_empty(),
            "docs/commands.md advertises slash commands/aliases not in COMMANDS: {unknown_in_docs:?}"
        );
    }

    #[test]
    fn parse_budget_subcommand_handles_status_limit_warn_clear_and_errors() {
        assert_eq!(parse_budget_subcommand(""), Ok(BudgetSubcommand::Status));
        assert_eq!(parse_budget_subcommand("status"), Ok(BudgetSubcommand::Status));
        assert_eq!(parse_budget_subcommand("12.50"), Ok(BudgetSubcommand::SetLimit(12.5)));
        assert_eq!(parse_budget_subcommand("$25"), Ok(BudgetSubcommand::SetLimit(25.0)));
        assert_eq!(parse_budget_subcommand("warn 75"), Ok(BudgetSubcommand::SetWarningPct(75)));
        assert_eq!(parse_budget_subcommand("warning 85%"), Ok(BudgetSubcommand::SetWarningPct(85)));
        assert_eq!(parse_budget_subcommand("clear"), Ok(BudgetSubcommand::Clear));
        assert_eq!(parse_budget_subcommand("off"), Ok(BudgetSubcommand::Clear));

        assert!(parse_budget_subcommand("0").is_err());
        assert!(parse_budget_subcommand("-5").is_err());
        assert!(parse_budget_subcommand("NaN").is_err());
        assert!(parse_budget_subcommand("inf").is_err());
        assert!(parse_budget_subcommand("warn 0").is_err());
        assert!(parse_budget_subcommand("warn 100").is_err());
        assert!(parse_budget_subcommand("10 extra").is_err());

        let unconf = format_budget_status_notice(
            hadron_lattice::evaluate_session_cost_budget(1.25, None, None),
        );
        assert!(unconf.contains("unconfigured"));
        assert!(unconf.contains("$1.25"));

        let ok = format_budget_status_notice(
            hadron_lattice::evaluate_session_cost_budget(2.0, Some(10.0), Some(80)),
        );
        assert!(ok.contains("$2.00 / $10.00"));
        assert!(ok.contains("$8.00"));

        let warn = format_budget_status_notice(
            hadron_lattice::evaluate_session_cost_budget(8.5, Some(10.0), Some(80)),
        );
        assert!(warn.contains("Warning"));
        assert!(warn.contains("80%"));

        let exc = format_budget_status_notice(
            hadron_lattice::evaluate_session_cost_budget(10.5, Some(10.0), Some(80)),
        );
        assert!(exc.contains("Paused"));
        assert!(exc.contains("/budget <new_usd>"));
        assert!(exc.contains("/budget clear"));
    }

    #[test]
    fn parse_note_and_mood_commands_cover_show_set_clear_and_usage_errors() {
        assert_eq!(
            parse_note_command("@Quark"),
            Ok(ParsedQuarkNotebookCommand {
                target: "Quark".to_string(),
                action: QuarkNotebookAction::Show,
            })
        );
        assert_eq!(
            parse_note_command("Quark: line 1\nline 2"),
            Ok(ParsedQuarkNotebookCommand {
                target: "Quark".to_string(),
                action: QuarkNotebookAction::Set("line 1\nline 2".to_string()),
            })
        );
        assert_eq!(
            parse_note_command("@Quark CLEAR"),
            Ok(ParsedQuarkNotebookCommand {
                target: "Quark".to_string(),
                action: QuarkNotebookAction::Clear,
            })
        );
        assert!(parse_note_command("").is_err());
        assert!(parse_note_command("@").is_err());
        assert!(parse_note_command("@,").is_err());

        assert_eq!(
            parse_mood_command("@Quark"),
            Ok(ParsedQuarkNotebookCommand {
                target: "Quark".to_string(),
                action: QuarkNotebookAction::Show,
            })
        );
        assert_eq!(
            parse_mood_command("@Quark energized"),
            Ok(ParsedQuarkNotebookCommand {
                target: "Quark".to_string(),
                action: QuarkNotebookAction::Set("energized".to_string()),
            })
        );
        assert_eq!(
            parse_mood_command("@Quark clear"),
            Ok(ParsedQuarkNotebookCommand {
                target: "Quark".to_string(),
                action: QuarkNotebookAction::Clear,
            })
        );
        assert!(parse_mood_command("   ").is_err());
        assert!(parse_mood_command("@:").is_err());
    }
}



