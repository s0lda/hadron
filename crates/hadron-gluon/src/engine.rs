use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use hadron_lattice::{
    Event, Flavor, QuarkCard, QuarkId,
};
use tokio::sync::Mutex as AsyncMutex;
use ulid::Ulid;

use crate::field::append_event;
use crate::preons::{self, Preon};
use crate::quark::Quark;

// `pub(crate)`, not private: tests read `NUCLEUS_INDEX_BUDGET` — the default budget,
// re-exported from `nucleus_status` so it has ONE home. The RESOLVED (possibly
// configured) budget the prompt actually enforces travels on
// `Projection::nucleus_index_budget_bytes` instead — see
// `Engine::nucleus_index_budget_bytes`.
pub mod nucleus;
pub use nucleus::*;
pub mod speculative_gate;
pub use speculative_gate::*;
pub mod shadow_gate;
pub use shadow_gate::*;
mod routing;
mod turn;
mod merge;
pub(crate) use hadron_lattice::GATE_HANDBACK_MARKER;
mod reboot;
pub mod run;
pub use run::{excite_with_liveness_watchdog, should_rotate_session};
#[cfg(test)]
mod tests;

/// A quark, shareable across concurrent turns. The `Mutex` is what lets a single
/// quark's `&mut self` turn move into a spawned task while the dispatch loop keeps
/// running — and it is *also* the belt to the `in_flight` set's braces: a lane can
/// only ever run one turn at a time.
type SharedQuark = Arc<AsyncMutex<Box<dyn Quark>>>;

/// Which of an orchestrator seat's two turn slots a dispatch targets. Every
/// non-orchestrator seat only ever runs on `Work` — a seat with no chat lane
/// always resolves to `Work` regardless of who sent the message. See Task 6
/// Step 4 of `.hadron/docs/plans/2026-07-31-responsive-orchestrator.md` for
/// why a seat keeps ONE `QuarkId` and up to two lanes instead of two ids.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Lane {
    Work,
    Chat,
}

/// One seat's runtime instances: always a work lane, and a chat lane only for
/// an orchestrator-flavoured seat that has been given one via
/// [`Engine::seat_chat_lane`]. Two lanes, one `QuarkId` — every id-keyed
/// lookup (roster, mention parsing, the energy ledger, `live/<id>.json`)
/// stays untouched by the chat lane's existence.
///
/// **How the chat lane learns what the work lane is doing (Task 6 Step 6):**
/// it doesn't, specially — both lanes are separate `Quark` instances with
/// separate conversations/context, but they read the identical `field.jsonl`
/// through `projection_for` like every other seat, so the chat lane sees the
/// work lane's `Excited`/reply events (and everyone else's) the normal way.
/// No side-channel between the two instances exists or is planned; the field
/// is the one shared source of truth.
#[derive(Clone)]
struct Lanes {
    work: SharedQuark,
    chat: Option<SharedQuark>,
}

impl Lanes {
    fn get(&self, lane: Lane) -> Option<&SharedQuark> {
        match lane {
            Lane::Work => Some(&self.work),
            Lane::Chat => self.chat.as_ref(),
        }
    }
}

/// How often the dispatch loop re-reads the field while turns are in flight, so a
/// message arriving mid-turn reaches a free quark instead of queueing behind the
/// running one. It bounds how long a quark sits unexcited, not how long a turn takes.
const FIELD_POLL: std::time::Duration = std::time::Duration::from_millis(150);

/// How long a single turn may run before the engine declares it dead and writes a
/// terminal status for the quark itself.
///
/// This exists because a turn can end **without ever returning**. The observed
/// failure: a quark went `Excited`, its CLI process died (or orphaned its stdout
/// pipe to a grandchild, so `wait_with_output` never saw EOF), and the turn future
/// simply never resolved. `run_until_quiesce` cannot quiesce while a turn is in
/// flight, so the dispatch loop sat in `select!` for 56 minutes with no `Ground`,
/// no `Error`, and no re-dispatch. A quark whose turn dies without writing a
/// terminal status is lost forever.
///
/// **It measures SILENCE, not elapsed time.** 30 minutes of a turn producing no sign
/// of life, where a sign of life is a fresh `<field-dir>/live/<quark>.json` — the file
/// the adapter already overwrites on every thought chunk and tool call. A turn that is
/// visibly working is never reaped, however long it runs; `run::until_silent` is the
/// clock and its doc explains why.
///
/// It was a flat wall-clock cap until 2026-07-30, and the paragraph that used to sit
/// here argued 30 minutes was "comfortably past any turn we have observed" — then a
/// real `acp-claude` turn running a long comparison suite was killed at exactly 1800s
/// while still working, losing the work and reporting it as a hang. Its own next
/// sentence had already named that outcome as strictly worse than the wedge it guards.
/// Sizing a wall-clock number is the wrong lever: no value is both loose enough for
/// the longest healthy turn and tight enough to notice a dead one.
///
/// **Two things this deliberately does not do.** A quark whose transport publishes no
/// activity at all — a CLI seat whose `CliSpec.stream` is `None`, the only shape
/// `build_seat_watched` leaves unwatched — still expires at exactly this duration, identical
/// to the old behaviour; the change can only extend a turn, never shorten one. And a
/// turn that keeps publishing forever is never reaped: a quark in a visible loop is a
/// human's `/clear`, not the watchdog's business. Override per-engine with
/// [`Engine::with_turn_deadline`].
pub const TURN_DEADLINE: std::time::Duration = std::time::Duration::from_secs(30 * 60);

/// Default silence stall threshold for the liveness watchdog (15 minutes without any
/// CLI stdout line or ACP `session/update` notification).
pub const DEFAULT_STALL_DEADLINE: std::time::Duration = std::time::Duration::from_secs(15 * 60);

/// Maximum wall-clock safety ceiling for a single turn (4 hours) even when emitting
/// periodic heartbeats.
pub const DEFAULT_MAX_TURN_WALL_CLOCK: std::time::Duration =
    std::time::Duration::from_secs(4 * 60 * 60);

/// How long the dispatch loop waits for a requested graceful cancel (a filled
/// [`crate::quark::CancelSlot`]) to actually resolve a turn before giving up on
/// it and falling through to the old destructive abort-and-reset path.
///
/// Sized from the Task 2 probe: a real `session/cancel` round-trip resolved in
/// ~20ms. Five seconds is generous margin for that same round-trip under load,
/// while staying two orders of magnitude under [`TURN_DEADLINE`] — a cancel
/// that has not landed by then is not "slow", it is a transport that ignored
/// the request, and the old path (which every seat without a cancel slot
/// already relies on) is the correct fallback, not a longer wait.
pub const CANCEL_DEADLINE: std::time::Duration = std::time::Duration::from_secs(5);

/// The event that drives a turn: the *assignment*. Its ULID names the quark's
/// branch (`quark/<id>/<assignment>`), and its body is the task on the projection —
/// one event, one source of truth, so the branch a quark commits to and the task it
/// was handed can never drift apart.
#[derive(Debug, Clone)]
struct Driver {
    assignment: ulid::Ulid,
    task: String,
    invariants: Vec<String>,
}

/// What an unaddressed human/quark message hands a seat, kept as two fields because
/// the two questions have different answers: **who** was addressed and **what** the
/// work is.
///
/// They used to be one `String`, which was fine only while they were always the same
/// message. They are not: the human names the seats they want and then types the ask
/// (Bug C), so `task` is the human's latest word while `addressing` stays the message
/// that actually named this seat. Both are load-bearing — `addressing` is what the
/// exclusive-seat gate reads (`exclusive_task_names_target`), and handing it `task`
/// instead would make an exclusive seat fail a gate about text it was never given.
/// One field could not carry both meanings without one of the two call sites being
/// silently wrong.
#[derive(Debug, Clone)]
struct HumanTask {
    /// The body the quark is dispatched on.
    task: String,
}

/// The worktree a turn ran in, carried from dispatch through to `finish_turn` so the
/// turn can end on a commit in the right branch. `head_before` is HEAD at dispatch:
/// the turn's commit is detected by **comparing HEAD**, not by assuming we were the
/// ones who committed — a `Bypass`-mode CLI may have run `git commit` itself, leaving
/// a clean tree behind an advanced branch.
#[derive(Debug, Clone)]
struct TurnTree {
    wt: crate::worktree::Worktree,
    base: String,
    head_before: Option<String>,
    assignment: ulid::Ulid,
}

/// The workspace directory that owns `field_path` — the directory every quark's CLI
/// is spawned in, and the root the nucleus/invariants are read from.
///
/// `base` is the directory a *relative* `field_path` is resolved against (the
/// daemon's cwd in production). Taking it as a parameter rather than reading
/// `current_dir()` inline is what makes this testable at all: the bug it exists to
/// prevent is only reachable via a relative path, and a test cannot chdir a shared
/// process without racing every other test.
pub(crate) fn workspace_root_of(field_path: &Path, base: &Path) -> PathBuf {
    let field_path = if field_path.is_absolute() {
        field_path.to_path_buf()
    } else {
        base.join(field_path)
    };

    field_path
        .ancestors()
        .find(|p| p.join(".hadron").exists())
        .unwrap_or_else(|| field_path.parent().unwrap_or_else(|| Path::new("")))
        .to_path_buf()
}

/// The Standard Model, **compiled into the binary**.
///
/// Not read from disk, and deliberately so. The rules that stop a quark
/// confabulating a result are worthless if they can be lost by a fresh clone, a
/// `.gitignore`, or a user deleting a directory — a swarm whose invariants
/// silently vanish is a swarm that silently gets worse. This tier is handed to
/// every quark on every turn, always, with no file to go missing.
pub const STANDARD_MODEL: &str = include_str!("../invariants/standard_model.md");

/// Read `<workspace_root>/.hadron/nucleus/features.md` into the nucleus
/// digest. This is the reader Standard Model rule 9 promises — a missing
/// file is the normal first-run case (a fresh project has no feature map
/// yet), not an error.
///
/// It reads the file as an **index**, not whole: see [`features_index`].
pub fn build_nucleus_digest(workspace_root: &Path) -> String {
    let path = workspace_root.join(".hadron").join("nucleus").join("features.md");
    let raw = hadron_lattice::json_store::read_bounded_utf8(
        &path,
        hadron_gatekeeper::nucleus_linter::MAX_NUCLEUS_LINT_DOC_BYTES,
    )
    .unwrap_or_default();
    features_index(&raw)
}

/// The feature map, reduced to what is worth sending on **every** turn.
///
/// `features.md` was force-loaded whole into every prompt of every quark, and it
/// is a document that grows: our own is ~3,000 words of per-component prose, all
/// of it re-read by every seat on every turn whether the turn touches a feature
/// or not. The same argument that keeps the lessons index one line per lesson
/// applies here — an index is force-loaded, a body is opened on demand.
///
/// What survives: the map **table** (name, description, status, entrypoint files —
/// the routing information, which is the point) and one line per `###` component
/// carrying its `Status`. What is dropped: the `Logic` prose under each component.
/// Rule 9's text tells a quark to open the file before touching a feature, which
/// is where that prose is paid for.
pub fn features_index(features_md: &str) -> String {
    // A `###` section's name is emitted immediately; its `- **Status**:` line
    // arrives a line or two later, so the section stays "open" until the next
    // heading and the status is appended to the line already collected.
    let mut lines: Vec<String> = Vec::new();
    let mut open_section = false;
    for line in features_md.lines() {
        let trimmed = line.trim();
        if let Some(name) = trimmed.strip_prefix("### ") {
            lines.push(format!("- {name}"));
            open_section = true;
        } else if trimmed.starts_with('#') || trimmed.starts_with('|') {
            lines.push(trimmed.to_string());
            open_section = false;
        } else if open_section {
            if let Some(status) = trimmed
                .strip_prefix("- **Status**:")
                .or_else(|| trimmed.strip_prefix("**Status**:"))
            {
                if let Some(last) = lines.last_mut() {
                    last.push_str(&format!(" — {}", status.trim()));
                }
                open_section = false;
            }
        }
    }
    let mut out = String::new();
    for line in &lines {
        out.push_str(&cap_feature_row(line));
        out.push('\n');
    }
    out
}

/// Per-line cap (in chars) for the force-loaded feature map and row check — re-exported
/// from SSOT `hadron_gatekeeper::nucleus_linter`.
pub use hadron_gatekeeper::nucleus_linter::{is_oversized_feature_row, FEATURE_ROW_MAX_CHARS};

/// Cap one digest line at [`FEATURE_ROW_MAX_CHARS`] on a char boundary, marking the
/// cut with `…` (and re-closing a table row so the table stays a table).
fn cap_feature_row(line: &str) -> String {
    if !is_oversized_feature_row(line) {
        return line.to_string();
    }
    let capped = hadron_lattice::promoter::truncate_hook(line, FEATURE_ROW_MAX_CHARS);
    if line.trim_start().starts_with('|') {
        format!("{capped} |")
    } else {
        capped
    }
}

/// One-time, idempotent migration of the legacy `.hadron/memory/` lessons
/// ledger into `.hadron/nucleus/`, the swarm's single knowledge root.
///
/// `.hadron/` is gitignored, so this is the ONLY thing that can relocate a
/// user's real on-disk lessons — a quark-worktree `mv` would be invisible to
/// the daemon that actually reads them. Called once at daemon boot, before
/// any turn can run, so there is no race with a quark writing a fresh
/// `nucleus/index.md` before migration sees the legacy one.
pub fn migrate_legacy_memory(workspace_root: &Path) -> std::io::Result<bool> {
    let nucleus_dir = workspace_root.join(".hadron").join("nucleus");
    let legacy_dir = workspace_root.join(".hadron").join("memory");
    if nucleus_dir.join("index.md").exists() {
        return Ok(false);
    }
    if !legacy_dir.join("index.md").exists() {
        return Ok(false);
    }
    std::fs::create_dir_all(&nucleus_dir)?;
    std::fs::rename(legacy_dir.join("index.md"), nucleus_dir.join("index.md"))?;
    let legacy_notes = legacy_dir.join("notes");
    if legacy_notes.exists() {
        std::fs::rename(legacy_notes, nucleus_dir.join("notes"))?;
    }
    Ok(true)
}

#[cfg(test)]
mod nucleus_tests {
    use super::*;

    #[test]
    fn build_nucleus_digest_reads_features_md() {
        let dir = tempfile::tempdir().unwrap();
        let nucleus = dir.path().join(".hadron").join("nucleus");
        std::fs::create_dir_all(&nucleus).unwrap();
        std::fs::write(nucleus.join("features.md"), "## Widget\nstatus: shipped\n").unwrap();
        let digest = build_nucleus_digest(dir.path());
        assert!(digest.contains("Widget"));
    }

    /// The map table is the routing information — name, status and the entrypoint
    /// files a quark needs to find the feature at all — so it survives whole. The
    /// per-component `Logic` prose is the bulk, and it is dropped: rule 9 tells a
    /// quark to open `features.md` before touching a feature, which is where the
    /// detail gets paid for, on the turns that actually need it.
    #[test]
    fn the_features_index_keeps_the_map_and_drops_the_prose() {
        let md = "\
# Hadron Workspace Feature Map

| Feature | Status | Entrypoint |
|---|---|---|
| **Chamber GUI** | Active | `app/mod.rs` |

## Component Logic & Details

### PTY Terminal
- **Status**: Live
- **Files**: `pty.rs`
- **Logic**: a long paragraph nobody needs on a turn that does not touch the PTY.
";
        let index = features_index(md);
        assert!(index.contains("| **Chamber GUI** | Active | `app/mod.rs` |"), "{index}");
        assert!(index.contains("- PTY Terminal — Live"), "{index}");
        assert!(!index.contains("a long paragraph"), "{index}");
        // The property that matters is not "smaller" but "does not grow with the
        // prose" — that is what makes it safe to force-load forever.
        let with_more_prose = format!("{md}- **Logic**: {}\n", "more detail. ".repeat(500));
        assert_eq!(features_index(&with_more_prose), index);
    }

    /// A section with no `Status` line still gets its name — a feature that exists
    /// but is undocumented must not vanish from the map entirely.
    #[test]
    fn a_section_without_a_status_still_appears() {
        assert_eq!(features_index("### Orphan\n- **Files**: x.rs\n"), "- Orphan\n");
    }

    /// An oversized row is cut on a char boundary (never mid-UTF-8) with `…`, and a
    /// table row is re-closed; short rows pass through untouched.
    #[test]
    fn the_features_index_caps_oversized_rows_utf8_safely() {
        let bloated = format!("| **Gluon** | {} | `engine.rs` |", "é→".repeat(FEATURE_ROW_MAX_CHARS));
        let md = format!("| Feature | Status |\n|---|---|\n{bloated}\n| **Small** | Live |\n### Big\n- **Status**: {}\n", "ß".repeat(2 * FEATURE_ROW_MAX_CHARS));
        let index = features_index(&md);
        let rows: Vec<&str> = index.lines().collect();
        assert_eq!(rows.len(), 5, "{index}");
        let gluon = rows[2];
        assert!(gluon.starts_with("| **Gluon** |"), "{gluon}");
        assert!(gluon.ends_with("… |"), "{gluon}");
        assert_eq!(gluon.chars().count(), FEATURE_ROW_MAX_CHARS + 3);
        assert_eq!(rows[3], "| **Small** | Live |");
        let big = rows[4];
        assert!(big.starts_with("- Big — ß") && big.ends_with('…'), "{big}");
        assert_eq!(big.chars().count(), FEATURE_ROW_MAX_CHARS + 1);
        assert!(index.lines().all(|l| l.chars().count() <= FEATURE_ROW_MAX_CHARS + 3));
    }

    #[test]
    fn build_nucleus_digest_is_empty_when_no_features_file() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(build_nucleus_digest(dir.path()), "");
    }

    #[test]
    fn migrates_legacy_index_and_notes_into_nucleus() {
        let dir = tempfile::tempdir().unwrap();
        let legacy = dir.path().join(".hadron").join("memory");
        std::fs::create_dir_all(legacy.join("notes")).unwrap();
        std::fs::write(legacy.join("index.md"), "- **x** — real content\n").unwrap();
        std::fs::write(legacy.join("notes").join("x.md"), "the long version").unwrap();

        let moved = migrate_legacy_memory(dir.path()).unwrap();
        assert!(moved);
        let nucleus = dir.path().join(".hadron").join("nucleus");
        assert_eq!(
            std::fs::read_to_string(nucleus.join("index.md")).unwrap(),
            "- **x** — real content\n"
        );
        assert_eq!(
            std::fs::read_to_string(nucleus.join("notes").join("x.md")).unwrap(),
            "the long version"
        );
    }

    #[test]
    fn migration_is_idempotent() {
        let dir = tempfile::tempdir().unwrap();
        let legacy = dir.path().join(".hadron").join("memory");
        std::fs::create_dir_all(&legacy).unwrap();
        std::fs::write(legacy.join("index.md"), "old").unwrap();
        assert!(migrate_legacy_memory(dir.path()).unwrap());
        // Second boot: nucleus/index.md now exists — must not touch anything again.
        std::fs::write(legacy.join("index.md"), "should be ignored now").unwrap();
        assert!(!migrate_legacy_memory(dir.path()).unwrap());
        let nucleus = dir.path().join(".hadron").join("nucleus");
        assert_eq!(std::fs::read_to_string(nucleus.join("index.md")).unwrap(), "old");
    }

    #[test]
    fn fresh_project_has_nothing_to_migrate() {
        let dir = tempfile::tempdir().unwrap();
        assert!(!migrate_legacy_memory(dir.path()).unwrap());
    }
}

/// Drives the concurrent coordination loop over a single field file.
///
/// Turns run *in parallel*: every pending target found in one read of the field is
/// dispatched at once (one turn per quark, never two), and the engine only quiesces
/// when the field has no pending work **and** no turn is still in flight.
pub struct Engine {
    field_path: PathBuf,
    quarks: HashMap<QuarkId, Lanes>,
    roster: Vec<QuarkCard>,
    max_exchanges: usize,
    /// Resolved from repo policy (`Team::nucleus_index_budget_kb`) the same way
    /// `max_exchanges` is — read once at boot and on every live team reload, never
    /// re-resolved per turn. Defaults to `nucleus_status::BUDGET_BYTES`.
    nucleus_index_budget_bytes: usize,
    /// Opt-in git safety: target project repo to snapshot/diff. `None` = off.
    repo_root: Option<PathBuf>,
    /// Opt-in nucleus context: pre-rendered digest injected into projections.
    nucleus_digest: String,
    ledger: Option<crate::ledger::Ledger>,
    /// Swarm-wide fallback ceiling for the depletion gate. `None` = **no gate**,
    /// and that is the default: a seat is only cut off when the human set a
    /// limit on it. `Option` rather than `0`-means-off because `is_depleted`
    /// reads `used >= limit`, so a `0` ceiling depletes every quark instantly.
    default_energy_limit: Option<u32>,
    /// Opt-in merge gate. `None` = off, and off is the default *on purpose*: the
    /// production runner shells out to `cargo test --workspace`, which a unit test
    /// must never reach (it would recurse into this very suite). Engine tests inject
    /// a fake; only the daemon bin seats the real one.
    merge: Option<Arc<dyn crate::merge::MergeRunner>>,
    /// Serializes every field append the engine makes. `append_event` re-opens the
    /// file O_APPEND each call, so a single line can't tear — but two concurrent
    /// turns finishing at once could still interleave their *sequences* of events.
    /// Holding this across each append keeps the JSONL a clean, totally-ordered log.
    field_lock: Arc<AsyncMutex<()>>,
    /// The watchdog: how long an excited turn may run silent before the engine writes its
    /// terminal status *for* it. See [`TURN_DEADLINE`] and [`DEFAULT_STALL_DEADLINE`].
    turn_deadline: std::time::Duration,
    /// Maximum wall-clock safety ceiling for a turn regardless of heartbeats.
    max_turn_wall_clock: std::time::Duration,
    /// How long the dispatch loop waits for a requested graceful cancel to
    /// resolve before falling through to the destructive abort path. See
    /// [`CANCEL_DEADLINE`]; overridable the same way [`Self::turn_deadline`] is,
    /// for a test that needs the fallback to fire quickly.
    cancel_deadline: std::time::Duration,
    /// Quarks that are seated but **switched off**. They keep their instance (an ACP
    /// seat keeps its resident subprocess and its conversation); they are simply never
    /// excited. Absent from this set = participating, so a quark seated by any path
    /// that never heard of disabling is on, which is the safe default for a *reduction*
    /// of authority.
    disabled: HashSet<QuarkId>,
    /// Quarks whose transport is **resident** (an ACP session that persists across
    /// turns), captured from [`Quark::resident`] at seat time — because the quark then
    /// lives behind an async `Mutex` that a synchronous `projection_for` cannot lock.
    /// Maintained beside `roster`/`quarks` at every seating path (`new`, `seat`,
    /// `unseat`). `projection_for` no longer branches on this for skill injection —
    /// every quark, resident or one-shot, now gets the same index + active-skill-body
    /// shape (WS4 §5, prompt-bloat trim) — but the set is kept for whatever else needs
    /// to know a seat's transport shape.
    resident: HashSet<QuarkId>,
    /// Bookkeeping for [`Kind::Reboot`] servicing: the set of reboot-event **identities**
    /// (ULIDs) this engine has already acted on. `None` until the first field read
    /// baselines it — that first read stamps *every* reboot then present as already-seen,
    /// so reboots that predate the daemon's boot (no live session to kill) are
    /// stale-ignored. Thereafter every read services each `Reboot` whose id is not yet in
    /// the set — exactly once each — and adds it.
    ///
    /// A **set of identities**, deliberately not a positional watermark: `/clear` archives
    /// then truncates the field, so a marker recorded pre-clear vanishes from the file and
    /// a position-based scheme would re-baseline past the fresh post-clear reboots and
    /// service none (the very reboots `/clear` appends to restart every quark). Unique ids
    /// survive truncation: a post-clear reboot has an id not in the set, so it fires
    /// regardless of what the field length did. Growth is one entry per reboot ever
    /// serviced; reboots are human-initiated and rare, so the set stays tiny.
    serviced_reboots: Option<HashSet<Ulid>>,
    /// The **DO-NOT-ACTIVATE** No-Human-Mode toggle (spec §2 D). OFF by default
    /// (see [`env_no_human_mode`]) — when off, every gate call site below passes
    /// `no_human = false`, which `hadron_gatekeeper::decide`/`effective_mode`
    /// guarantee is byte-for-byte today's behavior: `AskOrchestrator` can never
    /// be returned and no worker is ever clamped. Only when this is `true` (env
    /// `HADRON_NO_HUMAN_MODE=1`/`true`, or [`Engine::with_no_human`]) does the
    /// suspend → adjudicate-by-orchestrator → resume loop become reachable.
    no_human: bool,
    /// The **global** custom-skills directory (`~/.hadron/skills` in production),
    /// injected rather than resolved inline — the same seam as [`merge`](Self::merge):
    /// `None` is the hermetic default so `Engine::new` (what every unit test calls)
    /// never touches the real `$HOME`, and only the daemon bin wires the real path via
    /// [`Engine::with_global_skills_dir`]. The **repo** skills dir is not stored here:
    /// it is derived from `workspace_root` fresh in `projection_for`, which is already
    /// tempdir-controlled by every test that sets up a field under a `tempdir()`.
    global_skills_dir: Option<PathBuf>,
    /// The **global** preons directory (`~/.hadron/preons` in production),
    /// injected via the identical seam as [`Engine::global_skills_dir`] just
    /// above, for the identical reason: `None` is the hermetic default, so
    /// `Engine::new` never reads the real `$HOME`, and only the daemon bin opts
    /// a running instance in via [`Engine::with_global_preons_dir`]. The
    /// **repo** preons dir is likewise not stored here — it is derived from
    /// `workspace_root` fresh at each call site that needs it
    /// ([`Engine::loaded_preons`]), same as the repo skills dir.
    global_preons_dir: Option<PathBuf>,
    /// Task 4's cancel handles, one per **seated lane** (not per in-flight turn —
    /// contrast `abort_handles` in `run.rs`, which is turn-scoped and local).
    /// Populated at seating (`new`, `seat`, `seat_chat_lane`) via
    /// `Quark::attach_cancel_slot`, removed at `unseat`. The dispatch loop reads
    /// a slot through its own clone — never the quark's `Mutex` a running turn
    /// holds for its whole duration, which is the entire reason this exists.
    cancel_slots: HashMap<(QuarkId, Lane), crate::quark::CancelSlot>,
    /// Speculative merge pre-testing cache and shadow gate execution queue.
    shadow_gate: Arc<AsyncMutex<ShadowGate>>,
    /// Serializes active merge-gate `sync -> tests -> land` pipelines across
    /// concurrent quarks so 50+ finishing branches queue cleanly without stampeding
    /// `.cargo-lock`, ticking `GATE_TEST_DEADLINE` while waiting, or testing against
    /// a stale `base` before earlier siblings have landed.
    gate_semaphore: Arc<tokio::sync::Semaphore>,
    /// Fast-path micro-RPC bus between active quarks.
    pub rpc_bus: hadron_lattice::MicroRpcBus,
    /// Per-quark depletion/cooldown reasons populated by [`Engine::refresh_roster_energy`].
    depletion_reasons: HashMap<QuarkId, String>,
    git_author_name: Option<String>,
    git_author_email: Option<String>,
    git_auto_prune_worktrees: bool,
    pub max_concurrent_turns: Option<usize>,
    pub max_concurrent_gates: usize,
    pub gate_batch_size: usize,
    pub fast_path_docs_only: bool,
    /// Optional per-session USD spend ceiling (from `Team::max_session_cost_usd`).
    max_session_cost_usd: Option<f64>,
    /// Optional warning threshold percentage (`1..=99`, default `80`) for session USD spend.
    cost_warning_pct: Option<u8>,
    /// Wakes `run_until_quiesce`'s in-flight `select!` loop immediately when a
    /// new message arrives (via `daemon/wake` RPC or `FieldWatcher`), avoiding
    /// the up-to-150ms `FIELD_POLL` sleep before an interrupt is noticed.
    wake_notify: Arc<tokio::sync::Notify>,
    /// Optional live JSON-RPC push dispatcher attached by [`Engine::serve_with_hooks`]
    /// so merge-gate runners can stream live output lines to subscribed clients.
    rpc_dispatcher: Option<Arc<crate::rpc_server::RpcDispatcher>>,
}

/// Parse the DO-NOT-ACTIVATE toggle from `HADRON_NO_HUMAN_MODE`. Read ONCE, at
/// [`Engine::new`] — nothing re-reads the environment after boot, so the toggle
/// cannot flip mid-run out from under an in-flight decision. Default OFF: unset,
/// empty, or anything other than `"1"`/`"true"` (case-insensitive) is OFF. A
/// pure function so it is testable without mutating the process environment
/// (tests that need the toggle ON use [`Engine::with_no_human`] instead, which
/// avoids the cross-test env-var race a `set_var` would create).
fn env_no_human_mode() -> bool {
    std::env::var("HADRON_NO_HUMAN_MODE")
        .map(|v| v == "1" || v.eq_ignore_ascii_case("true"))
        .unwrap_or(false)
}

impl Engine {
    pub fn new(
        field_path: PathBuf,
        quarks: Vec<Box<dyn Quark>>,
        max_exchanges: usize,
    ) -> Self {
        let roster = quarks
            .iter()
            .map(|q| QuarkCard {
                id: q.id(),
                // The @mention name the router matches. Carried on the quark (resolved
                // from the team config at build time), so a re-seat rebuilds the card
                // with the right name instead of silently dropping to id-only.
                display_name: q.display_name(),
                motto: None,
                flavor: q.flavor(),
                energy: q.energy(),
                // Populated from the team config in the daemon bin (Task 6);
                // empty here keeps the pure engine independent of seating.
                provider: String::new(),
                model: String::new(),
                // The per-seat command allow/deny lists, carried on the quark (resolved
                // from the seat at build time), so `Engine::commands_for` can fold them
                // at the `decide()` call sites without re-reading `team.json`.
                commands: q.commands().clone(),
                energy_limit: q.energy_limit(),
                deny_skills: q.deny_skills(),
                has_forge_tools: q.has_forge_tools(),
            })
            .collect();
        let resident = quarks
            .iter()
            .filter(|q| q.resident())
            .map(|q| q.id())
            .collect();
        let mut cancel_slots = HashMap::new();
        let quarks = quarks
            .into_iter()
            .map(|mut q| {
                let id = q.id();
                let slot = crate::quark::CancelSlot::default();
                q.attach_cancel_slot(slot.clone());
                cancel_slots.insert((id.clone(), Lane::Work), slot);
                (id, Lanes { work: Arc::new(AsyncMutex::new(q)) as SharedQuark, chat: None })
            })
            .collect();
        Engine {
            field_path,
            quarks,
            roster,
            max_exchanges,
            nucleus_index_budget_bytes: crate::nucleus_status::BUDGET_BYTES,
            repo_root: None,
            nucleus_digest: String::new(),
            ledger: None,
            default_energy_limit: None,
            merge: None,
            field_lock: Arc::new(AsyncMutex::new(())),
            turn_deadline: TURN_DEADLINE,
            max_turn_wall_clock: DEFAULT_MAX_TURN_WALL_CLOCK,
            cancel_deadline: CANCEL_DEADLINE,
            disabled: HashSet::new(),
            resident,
            serviced_reboots: None,
            no_human: env_no_human_mode(),
            // Hermetic default: `Engine::new` never reads the real `~/.hadron` — only
            // `with_global_skills_dir` (called by the daemon bin) opts a running
            // instance into it. See the field doc for why this mirrors `merge`.
            global_skills_dir: None,
            // Same hermetic default, same reason — see `global_preons_dir`'s field doc.
            global_preons_dir: None,
            cancel_slots,
            shadow_gate: Arc::new(AsyncMutex::new(ShadowGate::new("main"))),
            gate_semaphore: Arc::new(tokio::sync::Semaphore::new(1)),
            rpc_bus: {
                let bus = hadron_lattice::MicroRpcBus::new();
                bus.register_method("gluon", "ping", |_| Ok(serde_json::json!({"status": "pong"})));
                bus.register_method("gluon", "health", |_| Ok(serde_json::json!({"status": "healthy"})));
                bus
            },
            depletion_reasons: HashMap::new(),
            git_author_name: None,
            git_author_email: None,
            git_auto_prune_worktrees: true,
            max_concurrent_turns: None,
            max_concurrent_gates: 1,
            gate_batch_size: 1,
            fast_path_docs_only: false,
            max_session_cost_usd: None,
            cost_warning_pct: None,
            wake_notify: Arc::new(tokio::sync::Notify::new()),
            rpc_dispatcher: None,
        }
    }

    /// Attach the live loopback JSON-RPC dispatcher so merge-gate runners and
    /// engine lifecycle hooks can stream push events to subscribed clients.
    pub fn set_rpc_dispatcher(&mut self, dispatcher: Arc<crate::rpc_server::RpcDispatcher>) {
        self.rpc_dispatcher = Some(dispatcher);
    }

    /// Return a shared handle to the in-flight wake notifier so the RPC server
    /// and `FieldWatcher` can wake `run_until_quiesce` in `<1ms` while turns
    /// are active.
    pub fn wake_notifier(&self) -> Arc<tokio::sync::Notify> {
        self.wake_notify.clone()
    }

    /// Trigger an immediate wake of `run_until_quiesce`.
    pub fn notify_wake(&self) {
        self.wake_notify.notify_one();
    }

    /// Access the engine's speculative pre-testing shadow gate cache.
    pub fn shadow_gate(&self) -> Arc<AsyncMutex<ShadowGate>> {
        self.shadow_gate.clone()
    }

    /// Set an explicit shadow gate instance.
    pub fn with_shadow_gate(mut self, gate: Arc<AsyncMutex<ShadowGate>>) -> Self {
        self.shadow_gate = gate;
        self
    }

    /// Set max concurrent turns in flight (None = uncapped).
    pub fn with_max_concurrent_turns(mut self, cap: Option<usize>) -> Self {
        self.max_concurrent_turns = cap;
        self
    }

    /// Set max concurrent merge gates.
    pub fn with_max_concurrent_gates(mut self, n: usize) -> Self {
        let permits = n.max(1);
        self.max_concurrent_gates = permits;
        self.gate_semaphore = Arc::new(tokio::sync::Semaphore::new(permits));
        self
    }

    /// Set merge gate batch size.
    pub fn with_gate_batch_size(mut self, size: usize) -> Self {
        self.gate_batch_size = size.max(1);
        self
    }

    /// Set whether fast path docs-only verification is enabled.
    pub fn with_fast_path_docs_only(mut self, enabled: bool) -> Self {
        self.fast_path_docs_only = enabled;
        self
    }

    /// Configure the per-session USD cost budget cap and optional warning percentage.
    pub fn with_session_cost_budget(
        mut self,
        max_session_cost_usd: Option<f64>,
        cost_warning_pct: Option<u8>,
    ) -> Self {
        self.max_session_cost_usd = max_session_cost_usd.filter(|&v| v.is_finite() && v > 0.0);
        self.cost_warning_pct = cost_warning_pct;
        self
    }

    /// Micro-RPC bus for synchronous inter-quark communication.
    pub fn rpc_bus(&self) -> &hadron_lattice::MicroRpcBus {
        &self.rpc_bus
    }

    /// Refresh each seated quark's [`hadron_lattice::EnergyState`] from
    /// `<hadron_dir>/quota/` (`cooldowns.json` and per-quark quota bucket files),
    /// recording active depletion reasons on `self.depletion_reasons`.
    pub(crate) fn refresh_roster_energy(&mut self) {
        if self.roster.iter().any(|c| c.model.trim().is_empty()) {
            let repo_team = hadron_lattice::repo_team_for_field(&self.field_path)
                .map(|p| hadron_lattice::load_team(&p))
                .unwrap_or_default();
            let mut global_team = if self.global_skills_dir.is_some() {
                hadron_lattice::team_config_path()
                    .map(|p| hadron_lattice::load_team(&p))
                    .unwrap_or_default()
            } else {
                hadron_lattice::Team::default()
            };
            if self.global_skills_dir.is_some() {
                hadron_lattice::merge_wsl_catalogue(&mut global_team, &self.field_path);
            }
            let resolved_seats = if !repo_team.quarks.is_empty() || !repo_team.roster.is_empty() {
                hadron_lattice::resolve_team(&repo_team, &global_team).quarks
            } else {
                global_team.quarks
            };
            for card in &mut self.roster {
                if let Some(seat) = resolved_seats.iter().find(|s| s.id == card.id) {
                    if card.model.trim().is_empty() {
                        card.model = seat.model.clone();
                        if card.provider.trim().is_empty() {
                            card.provider = seat.vendor.clone();
                        }
                    }
                    if card.motto.is_none() {
                        card.motto = hadron_lattice::sanitize_seat_motto(seat.motto.as_deref());
                    }
                }
            }
        }

        let quota_dir = hadron_lattice::quota::quota_dir(&self.field_path);
        let now = chrono::Utc::now();
        let active_cooldowns = hadron_lattice::quota::active_cooldowns_map(&quota_dir, now);
        self.depletion_reasons.clear();

        for card in &mut self.roster {
            if let Some(cooldown) = active_cooldowns.get(card.id.as_str()) {
                card.energy = hadron_lattice::EnergyState::Depleted;
                let detail = if cooldown.sticky {
                    if cooldown.reason.trim().is_empty() {
                        "benched (sticky until /unbench)".to_string()
                    } else {
                        format!("benched (sticky): {}", cooldown.reason.trim())
                    }
                } else {
                    let eta = format_reset_eta(cooldown.until, now);
                    if cooldown.reason.trim().is_empty() {
                        format!("benched until {eta}")
                    } else {
                        format!("benched until {eta}: {}", cooldown.reason.trim())
                    }
                };
                self.depletion_reasons.insert(card.id.clone(), detail);
                continue;
            }

            let buckets = hadron_lattice::quota::load(&quota_dir, &card.id);
            card.energy =
                hadron_lattice::quota::energy_state_from_buckets(&buckets, &card.model, now);
            if card.energy == hadron_lattice::EnergyState::Depleted {
                if let Some(bucket) =
                    hadron_lattice::quota::depleted_bucket_for_model(&buckets, &card.model, now)
                {
                    let reset_part = bucket
                        .reset_time
                        .map(|t| format!(" (resets {})", format_reset_eta(t, now)))
                        .unwrap_or_default();
                    self.depletion_reasons.insert(
                        card.id.clone(),
                        format!("quota bucket `{}` exhausted{reset_part}", bucket.key),
                    );
                }
            }
        }
    }

    /// Explicitly set the No-Human-Mode toggle, overriding whatever
    /// [`env_no_human_mode`] read at construction. The daemon bin can wire this
    /// to a `team.json`/config field later; tests use it to exercise the ON path
    /// deterministically, without the cross-test race a shared-process
    /// `std::env::set_var` would introduce.
    pub fn with_no_human(mut self, on: bool) -> Self {
        self.no_human = on;
        self
    }

    /// Whether the No-Human-Mode toggle is on. The daemon bin uses this purely
    /// to print a loud startup warning — a SECURITY-SENSITIVE mode being on
    /// should never be silent.
    pub fn no_human(&self) -> bool {
        self.no_human
    }

    /// Seat a quark on the **live** roster, replacing any quark already holding its id.
    ///
    /// Both `quarks` and `roster` are updated here, together, because they are the
    /// textbook two-fields-that-must-never-disagree: a quark in the map but not the
    /// roster is unaddressable, and one in the roster but not the map is a name that
    /// resolves to a turn the engine cannot run. There is no way to mutate one without
    /// the other.
    ///
    /// **Only ever call this at a quiescent point.** `&mut self` is what enforces that:
    /// [`Engine::run_until_quiesce`] borrows the engine mutably for its entire duration
    /// and only returns once every spawned turn has been *joined*, so a re-seat racing
    /// a running turn does not compile.
    pub fn seat(&mut self, mut quark: Box<dyn Quark>) {
        let id = quark.id();
        let resident = quark.resident();
        let card = QuarkCard {
            id: id.clone(),
            // The @mention name, carried on the quark (see `Engine::new`) so a runtime
            // re-seat keeps the seat routable by name, not only by id.
            display_name: quark.display_name(),
            motto: None,
            flavor: quark.flavor(),
            energy: quark.energy(),
            // Left empty exactly as `new` leaves it — the daemon owns legibility, and
            // a seat added at runtime must not acquire fields a booted one lacks.
            provider: String::new(),
            model: String::new(),
            commands: quark.commands().clone(),
            energy_limit: quark.energy_limit(),
            deny_skills: quark.deny_skills(),
            has_forge_tools: quark.has_forge_tools(),
        };
        self.roster.retain(|c| c.id != id);
        self.roster.push(card);
        // Track residency beside the roster (a replacement may flip transport).
        if resident {
            self.resident.insert(id.clone());
        } else {
            self.resident.remove(&id);
        }
        // The cancel slot for this (id, Work) pair survives a replacement — reused,
        // not rebuilt, exactly like the chat lane instance just below. Handing the
        // NEW quark the SAME slot is safe: `attach_cancel_slot` re-syncs it
        // immediately, overwriting whatever the old instance last left there.
        let slot = self.cancel_slots.entry((id.clone(), Lane::Work)).or_default().clone();
        quark.attach_cancel_slot(slot);

        // A replacement's chat lane, if it has one, survives if the replacement is also an Orchestrator;
        // if the replacement is a Worker, the chat lane is cleared. A brand-new seat starts with no chat lane;
        // `seat_chat_lane` is how one is attached.
        let flavor = quark.flavor();
        let work: SharedQuark = Arc::new(AsyncMutex::new(quark));
        match self.quarks.get_mut(&id) {
            Some(lanes) => {
                lanes.work = work;
                if flavor != Flavor::Orchestrator {
                    lanes.chat = None;
                }
            }
            None => {
                self.quarks.insert(id, Lanes { work, chat: None });
            }
        }
    }

    /// Give an already-seated seat a second, **chat-only** lane instance —
    /// the ACP-orchestrator-specific half of Task 6 (Step 4). Built through
    /// the same construction path as the work lane (the caller, `cli.rs`'s
    /// seating loop, calls `registry::build_seat_watched` a second time for
    /// an `Flavor::Orchestrator` card); this method only attaches the result.
    ///
    /// Deliberately does NOT touch `roster` or `resident` — the chat lane is
    /// invisible to every id-keyed lookup by design (Task 6 Step 4's whole
    /// point). A no-op (`false`) for an id that is not seated: a chat lane
    /// with no work lane to route `Work` traffic to makes no sense.
    pub fn seat_chat_lane(&mut self, id: &QuarkId, mut quark: Box<dyn Quark>) -> bool {
        let Some(lanes) = self.quarks.get_mut(id) else {
            return false;
        };
        quark.become_chat_lane();
        let slot = self.cancel_slots.entry((id.clone(), Lane::Chat)).or_default().clone();
        quark.attach_cancel_slot(slot);
        lanes.chat = Some(Arc::new(AsyncMutex::new(quark)));
        true
    }

    /// Remove a quark from the live roster. `true` if it was seated.
    ///
    /// Dropping the last `Arc` to its `SharedQuark` drops the adapter, which for an ACP
    /// seat takes its resident subprocess down with it. That is safe only because no
    /// turn holds a clone of that `Arc` at a quiescent point — see [`Engine::seat`].
    pub fn unseat(&mut self, id: &QuarkId) -> bool {
        self.roster.retain(|c| &c.id != id);
        self.resident.remove(id);
        self.cancel_slots.remove(&(id.clone(), Lane::Work));
        self.cancel_slots.remove(&(id.clone(), Lane::Chat));
        self.quarks.remove(id).is_some()
    }

    /// Set the maximum number of exchanges allowed before triggering the backstop.
    pub fn set_max_exchanges(&mut self, max: usize) {
        self.max_exchanges = max;
    }

    /// Set the resolved nucleus index budget (bytes) that every projection from
    /// this point on carries. Same live-reload seam as [`Engine::set_max_exchanges`]:
    /// the daemon bin calls this when `team.json` changes, so a repo policy edit
    /// takes effect on the very next turn without a restart.
    pub fn set_nucleus_index_budget_bytes(&mut self, bytes: usize) {
        self.nucleus_index_budget_bytes = bytes;
    }

    /// Set the turn silence deadline. Live-reload seam called when `team.json` changes.
    pub fn set_turn_deadline(&mut self, deadline: std::time::Duration) {
        self.turn_deadline = deadline;
    }

    /// Set the maximum turn wall-clock ceiling. Live-reload seam called when `team.json` changes.
    pub fn set_max_turn_wall_clock(&mut self, ceiling: std::time::Duration) {
        self.max_turn_wall_clock = ceiling;
    }

    /// Set custom Git author name and email overrides. Live-reload seam.
    pub fn set_git_author(&mut self, name: Option<String>, email: Option<String>) {
        self.git_author_name = name;
        self.git_author_email = email;
    }

    /// Set whether git worktrees should be automatically pruned. Live-reload seam.
    pub fn set_git_auto_prune_worktrees(&mut self, auto_prune: bool) {
        self.git_auto_prune_worktrees = auto_prune;
    }

    /// Custom Git author name override for commits.
    pub fn git_author_name(&self) -> Option<&str> {
        self.git_author_name.as_deref()
    }

    /// Custom Git author email override for commits.
    pub fn git_author_email(&self) -> Option<&str> {
        self.git_author_email.as_deref()
    }

    /// Whether git worktrees should be automatically pruned.
    pub fn git_auto_prune_worktrees(&self) -> bool {
        self.git_auto_prune_worktrees
    }

    /// Set max concurrent turns in flight (None = uncapped).
    pub fn set_max_concurrent_turns(&mut self, cap: Option<usize>) {
        self.max_concurrent_turns = cap;
    }

    /// Set max concurrent merge gates.
    pub fn set_max_concurrent_gates(&mut self, n: usize) {
        let permits = n.max(1);
        self.max_concurrent_gates = permits;
        self.gate_semaphore = Arc::new(tokio::sync::Semaphore::new(permits));
    }

    /// Set merge gate batch size.
    pub fn set_gate_batch_size(&mut self, size: usize) {
        self.gate_batch_size = size.max(1);
    }

    /// Set whether fast path docs-only verification is enabled.
    pub fn set_fast_path_docs_only(&mut self, enabled: bool) {
        self.fast_path_docs_only = enabled;
    }

    /// Update the live per-session USD cost budget cap and warning threshold.
    /// Live-reload seam called when `team.json` changes (e.g. via `/budget`).
    pub fn set_session_cost_budget(
        &mut self,
        max_session_cost_usd: Option<f64>,
        cost_warning_pct: Option<u8>,
    ) {
        self.max_session_cost_usd = max_session_cost_usd.filter(|&v| v.is_finite() && v > 0.0);
        self.cost_warning_pct = cost_warning_pct;
    }

    /// Switch a seated quark's **participation** on or off.
    ///
    /// This is NOT [`Engine::unseat`], and the difference is the whole point: the quark
    /// keeps its entry in `quarks`, so its adapter — and for an ACP seat, its resident
    /// subprocess and its whole conversation — is never dropped. It keeps its row in
    /// `roster`, so `@mentions` of it still *resolve* rather than falling through to
    /// the orchestrator, which is what lets the engine say "that quark is disabled"
    /// instead of quietly answering as somebody else.
    ///
    /// All it changes is whether the dispatch loop will excite it.
    ///
    /// `&mut self` for the same reason as [`Engine::seat`]: only safe at a quiescent
    /// point, and the borrow checker is what enforces that rather than a comment.
    pub fn set_enabled(&mut self, id: &QuarkId, enabled: bool) {
        if enabled {
            self.disabled.remove(id);
        } else {
            self.disabled.insert(id.clone());
        }
    }

    /// Whether a seated quark will take turns. Unknown ids read as enabled — absence
    /// from the disabled set is what "on" means.
    pub fn is_enabled(&self, id: &QuarkId) -> bool {
        !self.disabled.contains(id)
    }

    /// Update a seated quark's `@mention` name **without rebuilding it**. A rename is pure
    /// metadata on the roster card the router reads; the quark instance — and, for an ACP
    /// seat, its live session — is untouched. Only the label the router matches changes, so
    /// `@NewName` starts resolving on the next tick. Unknown ids are a no-op.
    pub fn rename(&mut self, id: &QuarkId, display_name: Option<String>) {
        if let Some(card) = self.roster.iter_mut().find(|c| &c.id == id) {
            card.display_name = display_name;
        }
    }

    /// How many quarks are seated. The daemon refuses a re-seat that would take this
    /// to zero: a swarm with nobody in it cannot be talked to, and the human would have
    /// no way to undo it from the chamber.
    pub fn seated_count(&self) -> usize {
        self.quarks.len()
    }

    /// Override the turn watchdog's [deadline](TURN_DEADLINE). Tests use a tiny one;
    /// production takes the default. A deadline of zero is not special-cased — an
    /// engine configured that way would time every turn out immediately, which is a
    /// misconfiguration, not a feature.
    pub fn with_turn_deadline(mut self, deadline: std::time::Duration) -> Self {
        self.turn_deadline = deadline;
        self
    }

    /// Override the maximum wall-clock ceiling ([`DEFAULT_MAX_TURN_WALL_CLOCK`]) for a turn.
    pub fn with_max_turn_wall_clock(mut self, deadline: std::time::Duration) -> Self {
        self.max_turn_wall_clock = deadline;
        self
    }

    /// Override the cancel-fallback [deadline](CANCEL_DEADLINE). Tests use a tiny
    /// one to exercise the deadline-abort path without waiting out the real 5s;
    /// production takes the default.
    pub fn with_cancel_deadline(mut self, deadline: std::time::Duration) -> Self {
        self.cancel_deadline = deadline;
        self
    }

    /// Set custom Git author name and email overrides for commits.
    pub fn with_git_author(mut self, name: Option<String>, email: Option<String>) -> Self {
        self.git_author_name = name;
        self.git_author_email = email;
        self
    }

    /// Set whether git worktrees should be automatically pruned.
    pub fn with_git_auto_prune_worktrees(mut self, auto_prune: bool) -> Self {
        self.git_auto_prune_worktrees = auto_prune;
        self
    }

    /// Opt in to the merge gate: when an assignment completes, run the workspace tests
    /// in the quark's worktree and — with a human's approval, asked for over the
    /// existing permission channel — land the branch on the default branch.
    ///
    /// Requires [`with_git`](Self::with_git); without a repo root there are no branches
    /// to gate.
    pub fn with_merge_gate(mut self, runner: Arc<dyn crate::merge::MergeRunner>) -> Self {
        self.merge = Some(runner);
        self
    }

    /// Opt in to loading custom skills from a **global** directory (production:
    /// `~/.hadron/skills`, via [`hadron_lattice::user_hadron_dir`]). `None` — the
    /// default from [`Engine::new`] — means no global directory is consulted, so a
    /// test-constructed engine can never read the real `$HOME`. Only the daemon bin
    /// calls this, with the real path; every engine test either leaves it unset or
    /// passes a tempdir, exactly like [`Engine::with_merge_gate`] and
    /// [`Engine::with_no_human`] above.
    pub fn with_global_skills_dir(mut self, dir: Option<PathBuf>) -> Self {
        self.global_skills_dir = dir;
        self
    }

    /// Opt in to loading custom preons from a **global** directory (production:
    /// `~/.hadron/preons`, via [`hadron_lattice::user_hadron_dir`]). The identical
    /// seam as [`Engine::with_global_skills_dir`] just above, for the identical
    /// reason: `None` — the default from [`Engine::new`] — means no global
    /// directory is consulted, so a test-constructed engine can never read the
    /// real `$HOME`. Only the daemon bin calls this, with the real path.
    pub fn with_global_preons_dir(mut self, dir: Option<PathBuf>) -> Self {
        self.global_preons_dir = dir;
        self
    }

    /// The roster of seated quarks.
    pub fn roster(&self) -> &[hadron_lattice::QuarkCard] {
        &self.roster
    }

    /// The one way the engine writes to the field: serialized behind `field_lock`,
    /// so concurrent turns can never interleave their event sequences.
    pub async fn append(&self, event: Event) -> anyhow::Result<()> {
        let _guard = self.field_lock.lock().await;
        Ok(append_event(&self.field_path, &event)?)
    }

    pub async fn append_batch(&self, events: &[Event]) -> anyhow::Result<()> {
        let _guard = self.field_lock.lock().await;
        Ok(hadron_lattice::io::append_events(&self.field_path, events)?)
    }

    /// The field file this engine reads and appends to.
    pub(crate) fn field_path(&self) -> &std::path::Path {
        &self.field_path
    }

    /// Opt in to git safety: snapshot the target repo before each excite and feed
    /// the working diff into the projection. Additive — off by default.
    pub fn with_git(mut self, repo_root: PathBuf) -> Self {
        let base = crate::worktree::default_branch(&repo_root);
        let updated = match self.shadow_gate.try_lock() {
            Ok(mut gate) => {
                gate.base_branch = base.clone();
                true
            }
            Err(_) => false,
        };
        if !updated {
            self.shadow_gate = Arc::new(AsyncMutex::new(ShadowGate::new(&base)));
        }
        self.repo_root = Some(repo_root);
        self
    }

    /// Opt in to the energy ledger. `limit` is the swarm-wide fallback ceiling;
    /// pass `None` to record spend without ever gating on it (see
    /// [`Engine::default_energy_limit`]).
    pub fn with_ledger(mut self, ledger: crate::ledger::Ledger, limit: Option<u32>) -> Self {
        self.ledger = Some(ledger);
        self.default_energy_limit = limit;
        self
    }

    /// Opt in to nucleus context: the pre-rendered digest is injected into
    /// every projection. Build it with [`build_nucleus_digest`].
    pub fn with_nucleus(mut self, digest: String) -> Self {
        self.nucleus_digest = digest;
        self
    }

    /// Boot-time counterpart to [`Engine::set_nucleus_index_budget_bytes`] — same
    /// chained-builder shape as [`Engine::with_nucleus`], for the daemon bin's
    /// initial construction.
    pub fn with_nucleus_index_budget_bytes(mut self, bytes: usize) -> Self {
        self.nucleus_index_budget_bytes = bytes;
        self
    }

    /// The preons corpus for THIS call — global (injected, see
    /// [`Engine::global_preons_dir`]) merged with `<workspace>/.hadron/preons`
    /// (repo), loaded fresh rather than cached.
    ///
    /// Unlike the skill corpus (loaded once inside `projection_for`, because
    /// that is the one place it's used), preons are consumed at several
    /// distinct router call sites — [`Engine::human_addressees`],
    /// [`Engine::exclusive_task_names_target`], and `finish_turn`'s quark→quark
    /// hand-off resolution — none of which sit inside a projection. So this is
    /// called once per *site*, not once per projection; the cost is the same
    /// handful of small file reads as skills, well short of a hot loop. `Engine::new`
    /// defaults `global_preons_dir` to `None`, so a test-constructed engine can
    /// never read the real `~/.hadron/preons`; the repo half is derived from
    /// `workspace_root`, which every test already controls via its own tempdir
    /// field — a missing `.hadron/preons` directory degrades to `[]`, same as skills.
    fn loaded_preons(&self) -> Vec<Preon> {
        let base = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
        let workspace_root = workspace_root_of(&self.field_path, &base);
        let repo_preons_dir = workspace_root.join(".hadron").join("preons");
        preons::load_preons(self.global_preons_dir.as_deref(), Some(&repo_preons_dir))
    }

}

/// Wrap bare file/directory paths and branch/worktree refs in backticks so they
/// do not render as raw text or get mistaken for chat commands in Markdown.
///
/// Leaves already-backticked paths, code fences, URLs, and `@mention` targets untouched.
pub fn quote_paths(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut in_code_fence = false;

    for (line_idx, line) in s.lines().enumerate() {
        if line_idx > 0 {
            out.push('\n');
        }

        let trimmed = line.trim_start();
        if trimmed.starts_with("```") {
            in_code_fence = !in_code_fence;
            out.push_str(line);
            continue;
        }

        if in_code_fence {
            out.push_str(line);
            continue;
        }

        let parts: Vec<&str> = line.split('`').collect();
        for (i, part) in parts.iter().enumerate() {
            if i % 2 == 0 {
                out.push_str(&quote_plain_text_segment(part));
            } else {
                out.push('`');
                out.push_str(part);
                out.push('`');
            }
        }
    }

    if s.ends_with('\n') && !out.ends_with('\n') {
        out.push('\n');
    }

    out
}

fn quote_plain_text_segment(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let bytes = text.as_bytes();
    let mut start = 0;

    while start < bytes.len() {
        if bytes[start].is_ascii_whitespace() {
            let ws_start = start;
            while start < bytes.len() && bytes[start].is_ascii_whitespace() {
                start += 1;
            }
            out.push_str(&text[ws_start..start]);
            continue;
        }

        let token_start = start;
        while start < bytes.len() && !bytes[start].is_ascii_whitespace() {
            start += 1;
        }
        let token = &text[token_start..start];
        out.push_str(&quote_token_if_path(token));
    }

    out
}

fn quote_token_if_path(token: &str) -> String {
    let (leading, core, trailing) = split_leading_trailing_punct(token);
    if is_bare_path(core) {
        format!("{leading}`{core}`{trailing}")
    } else {
        token.to_string()
    }
}

fn split_leading_trailing_punct(s: &str) -> (&str, &str, &str) {
    let bytes = s.as_bytes();
    let mut start = 0;
    let mut end = bytes.len();

    while start < end {
        let ch = bytes[start] as char;
        if matches!(ch, '(' | '[' | '{' | '"' | '\'' | '<') {
            start += 1;
        } else {
            break;
        }
    }

    while end > start {
        let ch = bytes[end - 1] as char;
        if matches!(ch, '.' | ',' | ':' | ';' | '!' | '?' | ')' | ']' | '}' | '"' | '\'' | '>') {
            end -= 1;
        } else {
            break;
        }
    }

    (&s[..start], &s[start..end], &s[end..])
}

fn is_bare_path(core: &str) -> bool {
    if core.is_empty() || core.starts_with('@') || core.starts_with('`') {
        return false;
    }
    if core.starts_with("http://") || core.starts_with("https://") || core.starts_with("file://") {
        return false;
    }
    if is_common_slash_phrase(core) {
        return false;
    }

    if core.starts_with('/') {
        return core.len() > 1;
    }

    if core.contains('/') {
        let slash_count = core.matches('/').count();
        if slash_count >= 2 {
            return true;
        }
        if slash_count == 1 {
            return has_extension(core) || has_path_prefix(core);
        }
    }

    false
}

fn is_common_slash_phrase(s: &str) -> bool {
    let lower = s.to_ascii_lowercase();
    matches!(
        lower.as_str(),
        "and/or"
            | "or/and"
            | "yes/no"
            | "no/yes"
            | "true/false"
            | "either/or"
            | "w/o"
            | "c/o"
            | "n/a"
            | "tcp/ip"
            | "stdin/stdout"
    )
}

fn has_path_prefix(s: &str) -> bool {
    let prefixes = [
        "crates/", "quark/", ".hadron/", "src/", "target/", "assets/", "docs/", "tests/",
        "bin/", "lib/", "notes/", "invariants/", "hadron/",
    ];
    let lower = s.to_ascii_lowercase();
    prefixes.iter().any(|p| lower.starts_with(p))
}

fn has_extension(s: &str) -> bool {
    if let Some(pos) = s.rfind('.') {
        if pos > 0 && pos + 1 < s.len() {
            let ext = &s[pos + 1..];
            return ext.len() <= 5 && ext.chars().all(|c| c.is_ascii_alphanumeric());
        }
    }
    false
}

fn format_reset_eta(
    until: chrono::DateTime<chrono::Utc>,
    now: chrono::DateTime<chrono::Utc>,
) -> String {
    let mins = (until - now).num_minutes().max(1);
    if mins >= 60 * 24 {
        format!(
            "in {}d {}h ({})",
            mins / (60 * 24),
            (mins % (60 * 24)) / 60,
            until.format("%Y-%m-%d %H:%MZ")
        )
    } else if mins >= 60 {
        format!("in {}h {}m ({})", mins / 60, mins % 60, until.format("%H:%MZ"))
    } else {
        format!("in {mins}m ({})", until.format("%H:%MZ"))
    }
}

#[cfg(test)]
mod shadow_gate_default_branch_tests {
    use super::*;

    #[tokio::test]
    async fn with_git_resolves_non_main_default_branch_for_shadow_gate() {
        let dir = tempfile::tempdir().unwrap();
        let dot_git = dir.path().join(".git");
        std::fs::create_dir_all(dot_git.join("refs").join("heads")).unwrap();
        std::fs::write(dot_git.join("refs").join("heads").join("master"), "0123456789abcdef\n").unwrap();

        let field = dir.path().join(".hadron").join("field.jsonl");
        let engine = Engine::new(field, vec![], 4).with_git(dir.path().to_path_buf());
        let gate = engine.shadow_gate();
        assert_eq!(gate.lock().await.base_branch, "master");
    }
}


