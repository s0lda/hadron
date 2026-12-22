//! The team roster config: the seats the human has added. A **seat** is one
//! quark instance = an id bound to a provider (backing CLI) running a model.
//! Stored as `team.json` and read by both the daemon (to instantiate adapters)
//! and the chamber (to make each roster row legible: `id · provider · model`).
//!
//! Pure and offline: this only parses the config. Spawning adapters from it is
//! the daemon's job; annotating the roster is the chamber's.

use serde::{Deserialize, Serialize};

use crate::QuarkId;

mod transport;
mod seat;
mod io;
mod migrate;
#[cfg(test)]
mod tests;

pub use transport::{
    Transport, AcpCommand, PromptChannel, ResumeMode, TimeoutArg, PostureMap, CliProbeSpec,
    CliLatestSource, CliUpdateCommand, CliSpec, StreamSpec, StreamFormat,
};
pub use seat::{is_1m_context_model, model_encodes_effort, sanitize_seat_motto, split_model_effort_suffix, ExternalRootSpec, ModelParams, SandboxMode, Seat, SeatCommands, SeatOverride, MAX_SEAT_MOTTO_CHARS};
pub use io::{is_global_team_config_path, parse_team, load_team, merge_wsl_catalogue, repo_team_for_field, save_team, team_config_path, team_for_field, team_for_repo, load_team_for_repo, user_hadron_dir, home_dir as user_home_dir};
pub use migrate::{migrate_to_catalogue, seat_override_delta, orphan_overrides, legacy_id_renames, rename_legacy_ids, id_follows_convention};

pub(crate) use seat::is_false;

/// Frozen schema version for `.hadron/team.json` and `~/.hadron/team.json`.
pub const TEAM_SCHEMA_VERSION: u32 = 2;

/// Default percentage (`80%`) of `max_session_cost_usd` at which Gluon emits a
/// non-waking warning notice before reaching the pause cap.
pub const DEFAULT_COST_WARNING_PCT: u8 = 80;

/// Evaluated status of the active session's USD spend against a configured cost budget.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum SessionCostBudgetStatus {
    /// No positive finite `max_session_cost_usd` is configured.
    Unconfigured { spent_usd: f64 },
    /// Spend is strictly below the warning threshold.
    Ok {
        spent_usd: f64,
        limit_usd: f64,
        warning_pct: u8,
        used_pct: f64,
    },
    /// Spend has reached or crossed `warning_pct` of `limit_usd` while still below `limit_usd`.
    Warning {
        spent_usd: f64,
        limit_usd: f64,
        warning_pct: u8,
        used_pct: f64,
    },
    /// Spend has reached or exceeded `limit_usd` — non-human-override dispatches must pause.
    Exceeded {
        spent_usd: f64,
        limit_usd: f64,
        warning_pct: u8,
        used_pct: f64,
    },
}

impl SessionCostBudgetStatus {
    pub fn spent_usd(&self) -> f64 {
        match *self {
            Self::Unconfigured { spent_usd }
            | Self::Ok { spent_usd, .. }
            | Self::Warning { spent_usd, .. }
            | Self::Exceeded { spent_usd, .. } => spent_usd,
        }
    }

    pub fn limit_usd(&self) -> Option<f64> {
        match *self {
            Self::Unconfigured { .. } => None,
            Self::Ok { limit_usd, .. }
            | Self::Warning { limit_usd, .. }
            | Self::Exceeded { limit_usd, .. } => Some(limit_usd),
        }
    }

    pub fn used_pct(&self) -> Option<f64> {
        match *self {
            Self::Unconfigured { .. } => None,
            Self::Ok { used_pct, .. }
            | Self::Warning { used_pct, .. }
            | Self::Exceeded { used_pct, .. } => Some(used_pct),
        }
    }

    pub fn warning_pct(&self) -> Option<u8> {
        match *self {
            Self::Unconfigured { .. } => None,
            Self::Ok { warning_pct, .. }
            | Self::Warning { warning_pct, .. }
            | Self::Exceeded { warning_pct, .. } => Some(warning_pct),
        }
    }
}

/// Slice `events` to the active session (strictly after the most recent `/clear` command).
pub fn active_session_events(events: &[crate::Event]) -> &[crate::Event] {
    match events.iter().rposition(|e| {
        matches!(
            &e.kind,
            crate::Kind::Command { cmd, .. }
                if cmd.trim() == "/clear" || cmd.trim().starts_with("/clear ")
        )
    }) {
        Some(clear_idx) => &events[clear_idx + 1..],
        None => events,
    }
}

/// Compute total estimated USD spend for the active session (after the most recent
/// `/clear` command), deduplicating multi-event turns by `event.turn` to match
/// Chamber's `SessionStats` accounting (SSOT).
pub fn active_session_cost_usd(events: &[crate::Event]) -> f64 {
    let mut counted_turns = std::collections::HashSet::new();
    let mut total = 0.0_f64;
    for e in active_session_events(events) {
        let Some(usage) = e.usage.as_ref() else {
            continue;
        };
        if let Some(tid) = e.turn {
            if !counted_turns.insert(tid) {
                continue;
            }
        }
        if let Some(c) = usage.cost_usd().filter(|c| c.is_finite() && *c > 0.0) {
            total += c;
        }
    }
    total
}

/// Evaluate `spent_usd` against optional `max_session_cost_usd` and `cost_warning_pct`
/// (`1..=99`, default [`DEFAULT_COST_WARNING_PCT`]). Non-finite, zero, or negative caps
/// are treated as unconfigured.
pub fn evaluate_session_cost_budget(
    spent_usd: f64,
    max_session_cost_usd: Option<f64>,
    cost_warning_pct: Option<u8>,
) -> SessionCostBudgetStatus {
    let spent = if spent_usd.is_finite() && spent_usd > 0.0 {
        spent_usd
    } else {
        0.0
    };
    let Some(limit_usd) = max_session_cost_usd.filter(|&v| v.is_finite() && v > 0.0) else {
        return SessionCostBudgetStatus::Unconfigured { spent_usd: spent };
    };
    let warning_pct = cost_warning_pct
        .map(|p| p.clamp(1, 99))
        .unwrap_or(DEFAULT_COST_WARNING_PCT);
    let used_pct = (spent / limit_usd) * 100.0;
    if spent + 1e-9 >= limit_usd {
        SessionCostBudgetStatus::Exceeded {
            spent_usd: spent,
            limit_usd,
            warning_pct,
            used_pct,
        }
    } else if used_pct + 1e-9 >= warning_pct as f64 {
        SessionCostBudgetStatus::Warning {
            spent_usd: spent,
            limit_usd,
            warning_pct,
            used_pct,
        }
    } else {
        SessionCostBudgetStatus::Ok {
            spent_usd: spent,
            limit_usd,
            warning_pct,
            used_pct,
        }
    }
}

fn f64_opt_eq(a: Option<f64>, b: Option<f64>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(x), Some(y)) => x.to_bits() == y.to_bits(),
        _ => false,
    }
}

fn default_team_schema_version() -> u32 {
    TEAM_SCHEMA_VERSION
}

/// Strategy used by the merge gate to land a quark's branch onto main.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum MergeStrategy {
    #[default]
    FastForward,
    Squash,
    GitHubPr,
}

/// The full team: every seat the human has added.
///
/// Two ways to name a seat, and they coexist:
/// - [`Team::quarks`] — full self-contained [`Seat`] definitions. The original,
///   and still authoritative: a team.json that only uses this array behaves
///   byte-for-byte as it always did.
/// - [`Team::roster`] — role/state-only [`SeatOverride`]s that point at the global
///   catalogue for their definition. This is what a per-repo team.json carries
///   once the quark *definitions* live globally.
///
/// [`resolve_team`] folds the two (plus the catalogue) into a plain `Vec<Seat>`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Team {
    #[serde(default = "default_team_schema_version")]
    pub schema_version: u32,
    #[serde(default)]
    pub quarks: Vec<Seat>,
    /// Per-repo role/state overrides that resolve against the global catalogue.
    /// Skipped when empty so a legacy team.json (and a catalogue file) never grow
    /// an empty `"roster": []` key.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub roster: Vec<SeatOverride>,
    #[serde(default)]
    pub max_exchanges: Option<usize>,
    /// Repo policy for [`crate::Projection::nucleus_index_budget_bytes`] — how big
    /// `.hadron/nucleus/index.md` may grow before it is over budget, in KiB. `Option`
    /// and tolerant of a hand-edited team.json the same way `max_exchanges` is;
    /// absent (or `0`) falls back to the shipped default
    /// (`nucleus_status::BUDGET_BYTES`, 32 KiB). Not a strict enum: the Settings UI
    /// offers a fixed ladder (16/32/64/128), but a hand-edited file with any other
    /// positive value is honoured, not rejected.
    #[serde(default)]
    pub nucleus_index_budget_kb: Option<usize>,
    /// Configured merge strategy for landing quark branches onto base.
    #[serde(default)]
    pub merge_strategy: Option<MergeStrategy>,
    /// Turn watchdog silence limit in seconds (default 900s / 15m).
    #[serde(default)]
    pub turn_deadline_secs: Option<u64>,
    /// Max turn wall-clock safety ceiling in seconds (default 14400s / 4h).
    #[serde(default)]
    pub max_turn_wall_clock_secs: Option<u64>,
    /// Live activity stale threshold in seconds (default 120s).
    #[serde(default)]
    pub stale_after_secs: Option<i64>,
    /// Whether to automatically prune worktrees on branch merge/abandonment (default true).
    #[serde(default)]
    pub git_auto_prune_worktrees: Option<bool>,
    /// Custom Git author name override for commits.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub git_author_name: Option<String>,
    /// Custom Git author email override for commits.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub git_author_email: Option<String>,
    /// Optional default process sandbox confinement mode for team executions.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sandbox_mode: Option<SandboxMode>,
    /// Whether Hadron Lab high-scale swarm orchestration is enabled.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hadron_lab_enabled: Option<bool>,
    /// Max concurrent active worker turns in flight (None = uncapped/default).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_concurrent_turns: Option<usize>,
    /// Max concurrent Merge Gate test runs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_concurrent_gates: Option<usize>,
    /// Merge Gate speculative/batch evaluation size.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gate_batch_size: Option<usize>,
    /// Whether documentation and asset-only changes bypass full test suite running.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fast_path_docs_only: Option<bool>,
    /// Whether test and build subprocesses run at lowered OS scheduling priority (default true).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub test_low_priority: Option<bool>,
    /// Optional cap on per-invocation test and build worker threads (`CARGO_BUILD_JOBS`,
    /// `RUST_TEST_THREADS`, `RAYON_NUM_THREADS`). `None` = Auto (bounded default, see
    /// [`default_auto_test_max_threads`]), `Some(0)` = explicitly uncapped.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub test_max_threads: Option<usize>,
    /// Optional per-session USD spend cap. Absent, non-finite, zero, or negative values
    /// disable the session cost guardrail.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_session_cost_usd: Option<f64>,
    /// Optional warning threshold percentage (`1..=99`, default `80`) of
    /// `max_session_cost_usd` at which Gluon emits a non-waking warning notice.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost_warning_pct: Option<u8>,
}

impl PartialEq for Team {
    fn eq(&self, other: &Self) -> bool {
        self.schema_version == other.schema_version
            && self.quarks == other.quarks
            && self.roster == other.roster
            && self.max_exchanges == other.max_exchanges
            && self.nucleus_index_budget_kb == other.nucleus_index_budget_kb
            && self.merge_strategy == other.merge_strategy
            && self.turn_deadline_secs == other.turn_deadline_secs
            && self.max_turn_wall_clock_secs == other.max_turn_wall_clock_secs
            && self.stale_after_secs == other.stale_after_secs
            && self.git_auto_prune_worktrees == other.git_auto_prune_worktrees
            && self.git_author_name == other.git_author_name
            && self.git_author_email == other.git_author_email
            && self.sandbox_mode == other.sandbox_mode
            && self.hadron_lab_enabled == other.hadron_lab_enabled
            && self.max_concurrent_turns == other.max_concurrent_turns
            && self.max_concurrent_gates == other.max_concurrent_gates
            && self.gate_batch_size == other.gate_batch_size
            && self.fast_path_docs_only == other.fast_path_docs_only
            && self.test_low_priority == other.test_low_priority
            && self.test_max_threads == other.test_max_threads
            && f64_opt_eq(self.max_session_cost_usd, other.max_session_cost_usd)
            && self.cost_warning_pct == other.cost_warning_pct
    }
}

impl Eq for Team {}

impl Default for Team {
    fn default() -> Self {
        Self {
            schema_version: TEAM_SCHEMA_VERSION,
            quarks: Vec::new(),
            roster: Vec::new(),
            max_exchanges: None,
            nucleus_index_budget_kb: None,
            merge_strategy: None,
            turn_deadline_secs: None,
            max_turn_wall_clock_secs: None,
            stale_after_secs: None,
            git_auto_prune_worktrees: None,
            git_author_name: None,
            git_author_email: None,
            sandbox_mode: None,
            hadron_lab_enabled: None,
            max_concurrent_turns: None,
            max_concurrent_gates: None,
            gate_batch_size: None,
            fast_path_docs_only: None,
            test_low_priority: None,
            test_max_threads: None,
            max_session_cost_usd: None,
            cost_warning_pct: None,
        }
    }
}

impl Team {
    /// Parse a `team.json` payload with explicit schema versioning and v0/v1-to-v2 migration:
    /// - Missing `"schema_version"`, `"schema_version": 0`, or `"schema_version": 1` (or any
    ///   entry still carrying legacy `"roles"` / `"exclusive"` keys) is upgraded to
    ///   [`TEAM_SCHEMA_VERSION`] (`2`) and returns `Ok((team, true))` (`migrated = true`).
    /// - `"schema_version": 2` with no legacy keys returns `Ok((team, false))` (`migrated = false`).
    /// - `"schema_version" > TEAM_SCHEMA_VERSION` is rejected with an error so newer
    ///   incompatible files are never silently misparsed or overwritten.
    pub fn from_versioned_json(text: &str) -> std::io::Result<(Self, bool)> {
        let value: serde_json::Value =
            serde_json::from_str(text).map_err(std::io::Error::other)?;
        let obj = value
            .as_object()
            .ok_or_else(|| std::io::Error::other("team.json root must be an object"))?;
        let has_legacy_role_keys = ["quarks", "roster"].iter().any(|arr_key| {
            obj.get(*arr_key)
                .and_then(|v| v.as_array())
                .is_some_and(|arr| {
                    arr.iter().any(|item| {
                        item.as_object()
                            .is_some_and(|m| m.contains_key("roles") || m.contains_key("exclusive"))
                    })
                })
        });
        let migrated = match obj.get("schema_version") {
            None | Some(serde_json::Value::Null) => true,
            Some(v) => {
                let ver = v
                    .as_u64()
                    .and_then(|n| u32::try_from(n).ok())
                    .ok_or_else(|| {
                        std::io::Error::other("team.json schema_version must be a non-negative integer")
                    })?;
                if ver < TEAM_SCHEMA_VERSION {
                    true
                } else if ver > TEAM_SCHEMA_VERSION {
                    return Err(std::io::Error::other(format!(
                        "unsupported team.json schema_version {ver} (max supported is {TEAM_SCHEMA_VERSION})"
                    )));
                } else {
                    has_legacy_role_keys
                }
            }
        };
        let mut team: Self = serde_json::from_value(value).map_err(std::io::Error::other)?;
        team.schema_version = TEAM_SCHEMA_VERSION;
        for seat in &mut team.quarks {
            seat.normalize_vendor();
        }
        Ok((team, migrated))
    }
    /// Look up a seat by quark id.
    pub fn get(&self, id: &QuarkId) -> Option<&Seat> {
        self.quarks.iter().find(|s| &s.id == id)
    }

    /// Whether the team has any seats.
    pub fn is_empty(&self) -> bool {
        self.quarks.is_empty()
    }

    /// The configured merge strategy for landing quark branches, defaulting to `FastForward`.
    pub fn merge_strategy(&self) -> MergeStrategy {
        self.merge_strategy.unwrap_or_default()
    }

    /// The configured turn silence deadline in seconds, defaulting to 900 (15m).
    pub fn turn_deadline_secs(&self) -> u64 {
        self.turn_deadline_secs.unwrap_or(15 * 60)
    }

    /// The configured max turn wall-clock ceiling in seconds, defaulting to 14400 (4h).
    pub fn max_turn_wall_clock_secs(&self) -> u64 {
        self.max_turn_wall_clock_secs.unwrap_or(4 * 3600)
    }

    /// The configured live activity stale threshold in seconds, defaulting to 120s.
    pub fn stale_after_secs(&self) -> i64 {
        self.stale_after_secs.unwrap_or(120)
    }

    /// Whether git worktrees should be automatically pruned on merge/abandonment.
    pub fn git_auto_prune_worktrees(&self) -> bool {
        self.git_auto_prune_worktrees.unwrap_or(true)
    }

    /// Resolve this project's nucleus index budget, in bytes, from repo policy
    /// (`Team::nucleus_index_budget_kb`). Absent or `0` falls back to
    /// [`crate::DEFAULT_NUCLEUS_INDEX_BUDGET_BYTES`].
    pub fn nucleus_index_budget_bytes(&self) -> usize {
        self.nucleus_index_budget_kb
            .filter(|&kb| kb > 0)
            .map(|kb| kb * 1024)
            .unwrap_or(crate::DEFAULT_NUCLEUS_INDEX_BUDGET_BYTES)
    }

    /// The configured sandbox confinement mode, defaulting to `SandboxMode::WorktreeOnly`.
    pub fn sandbox_mode(&self) -> SandboxMode {
        self.sandbox_mode.unwrap_or_default()
    }

    /// Whether Hadron Lab high-scale swarm orchestration is enabled.
    pub fn hadron_lab_enabled(&self) -> bool {
        self.hadron_lab_enabled.unwrap_or(false)
    }

    /// Effective max concurrent turns in flight (None = uncapped).
    pub fn effective_max_concurrent_turns(&self) -> Option<usize> {
        self.max_concurrent_turns
    }

    /// Effective max concurrent merge gates.
    pub fn effective_max_concurrent_gates(&self) -> usize {
        self.max_concurrent_gates.unwrap_or(if self.hadron_lab_enabled() { 8 } else { 2 })
    }

    /// Effective gate batch size.
    pub fn effective_gate_batch_size(&self) -> usize {
        self.gate_batch_size.unwrap_or(if self.hadron_lab_enabled() { 4 } else { 1 })
    }

    /// Whether fast-path docs/asset verification is enabled.
    pub fn effective_fast_path_docs_only(&self) -> bool {
        self.fast_path_docs_only.unwrap_or(self.hadron_lab_enabled())
    }

    /// Whether test and build subprocesses should run at lowered OS priority (default `true`).
    pub fn effective_test_low_priority(&self) -> bool {
        self.test_low_priority.unwrap_or(true)
    }

    /// Effective per-invocation thread cap for test and build commands (`None` = uncapped).
    pub fn effective_test_max_threads(&self) -> Option<usize> {
        effective_test_max_threads_for_cores(self.test_max_threads, logical_cpus())
    }

    /// Effective per-session USD spend cap, ignoring non-finite, zero, or negative values.
    pub fn effective_max_session_cost_usd(&self) -> Option<f64> {
        self.max_session_cost_usd
            .filter(|&usd| usd.is_finite() && usd > 0.0)
    }

    /// Effective session cost warning threshold percentage (`1..=99`, default `80`).
    pub fn effective_cost_warning_pct(&self) -> u8 {
        self.cost_warning_pct
            .map(|pct| pct.clamp(1, 99))
            .unwrap_or(DEFAULT_COST_WARNING_PCT)
    }

    /// Evaluate `spent_usd` against this team's configured session USD cost budget.
    pub fn evaluate_session_cost_budget(&self, spent_usd: f64) -> SessionCostBudgetStatus {
        evaluate_session_cost_budget(
            spent_usd,
            self.effective_max_session_cost_usd(),
            Some(self.effective_cost_warning_pct()),
        )
    }
}

pub(crate) fn logical_cpus() -> usize {
    static CPUS: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    *CPUS.get_or_init(|| std::thread::available_parallelism().map_or(1, |n| n.get()))
}

/// Resolve a configured `test_max_threads` against `cores` logical CPUs.
///
/// `None` (Auto) is a bounded default rather than uncapped: under WSL2 every build runs
/// inside the VM, whose vCPUs the host schedules at normal priority regardless of guest
/// `nice` or `BELOW_NORMAL_PRIORITY_CLASS` on `wsl.exe` — parallelism is the only lever
/// that leaves the host (and a game on it) headroom. `Some(0)` opts out explicitly.
pub fn effective_test_max_threads_for_cores(configured: Option<usize>, cores: usize) -> Option<usize> {
    match configured {
        None => Some(auto_test_max_threads_for_cores(cores)),
        Some(0) => None,
        Some(n) => Some(n),
    }
}

fn auto_test_max_threads_for_cores(cores: usize) -> usize {
    (cores / 2).clamp(1, 8)
}

/// The thread cap `test_max_threads: None` (Auto) resolves to on this machine.
pub fn default_auto_test_max_threads() -> usize {
    auto_test_max_threads_for_cores(logical_cpus())
}

/// Fold a repo team together with the global catalogue into the concrete team the
/// daemon seats and the chamber annotates: a plain `Team` whose `quarks` are fully
/// resolved [`Seat`]s and whose `roster` is empty. The result has exactly the shape
/// (`Vec<Seat>`) the reseat planner and adapters already handle, so **nothing
/// downstream of this function changes**.
///
/// **Backward compatible by construction.** A repo team that uses only the legacy
/// `quarks` array (full seats, empty `roster`) resolves to *itself* — every
/// existing `team.json` behaves byte-for-byte as before, whatever the catalogue holds.
///
/// The rules:
/// - Legacy full seats in `repo.quarks` are kept verbatim (self-contained, no
///   catalogue lookup) and take precedence: if an id appears in both a legacy seat
///   and an override, the legacy seat wins and the override is ignored.
/// - Each `repo.roster` override names a catalogue seat by id, clones its full
///   definition, and applies the role/state overrides where present.
/// - An override naming an id the catalogue does **not** define is **dropped**: a
///   role/state with no definition is not a seatable quark. Because a not-defined
///   (or not-adopted) quark can never become a [`Seat`] here, it can never reach the
///   daemon — that is the structural guarantee that a "gray-dot" available quark is
///   never booted. See [`orphan_overrides`] to surface the dropped ids for a warning.
/// - `max_exchanges` stays a **repo/team policy**, not a catalogue value: the repo's
///   setting is authoritative (absent → `None` → the daemon's default), so a repo
///   file's exchange cap is unchanged by the catalogue it now points at.
pub fn resolve_team(repo: &Team, global: &Team) -> Team {
    let mut quarks: Vec<Seat> = Vec::with_capacity(repo.quarks.len() + repo.roster.len());
    let mut seen: std::collections::HashSet<QuarkId> = std::collections::HashSet::new();
    // Legacy full seats first — self-contained, highest precedence.
    for seat in &repo.quarks {
        if seen.insert(seat.id.clone()) {
            quarks.push(seat.clone());
        }
    }
    // Overrides resolve their definition from the catalogue.
    for ov in &repo.roster {
        if seen.contains(&ov.id) {
            continue; // a legacy seat with this id already won
        }
        let Some(base) = global.get(&ov.id) else {
            continue; // orphan override: no definition to seat (see orphan_overrides)
        };
        let mut seat = base.clone();
        if let Some(flavor) = ov.flavor.clone() {
            seat.flavor = flavor;
        }
        if let Some(enabled) = ov.enabled {
            seat.enabled = enabled;
        }
        // Per-repo definition deltas, layered over the catalogue default. Absent =
        // inherit; for the already-optional knobs, `Some(None)` = cleared here.
        if let Some(model) = ov.model.clone() {
            seat.model = model;
        }
        if let Some(effort) = ov.effort.clone() {
            seat.effort = effort;
        }
        if let Some(mode_config) = ov.mode_config.clone() {
            seat.mode_config = mode_config;
        }
        if let Some(display_name) = ov.display_name.clone() {
            seat.display_name = display_name;
        }
        if let Some(commands) = ov.commands.clone() {
            seat.commands = commands;
        }
        if let Some(limit) = ov.energy_limit {
            seat.energy_limit = Some(limit);
        }
        if let Some(deny_skills) = ov.deny_skills.clone() {
            seat.deny_skills = deny_skills;
        }
        if let Some(model_params) = ov.model_params.clone() {
            seat.model_params = model_params;
        }
        if let Some(sandbox) = ov.sandbox {
            seat.sandbox = sandbox;
        }
        seen.insert(ov.id.clone());
        quarks.push(seat);
    }
    let team_sandbox = repo.sandbox_mode.or(global.sandbox_mode);
    for seat in &mut quarks {
        if seat.sandbox.is_none() {
            seat.sandbox = team_sandbox;
        }
    }
    Team {
        schema_version: TEAM_SCHEMA_VERSION,
        quarks,
        roster: Vec::new(),
        max_exchanges: repo.max_exchanges.or(global.max_exchanges),
        nucleus_index_budget_kb: repo.nucleus_index_budget_kb.or(global.nucleus_index_budget_kb),
        merge_strategy: repo.merge_strategy.or(global.merge_strategy),
        turn_deadline_secs: repo.turn_deadline_secs.or(global.turn_deadline_secs),
        max_turn_wall_clock_secs: repo.max_turn_wall_clock_secs.or(global.max_turn_wall_clock_secs),
        stale_after_secs: repo.stale_after_secs.or(global.stale_after_secs),
        git_auto_prune_worktrees: repo.git_auto_prune_worktrees.or(global.git_auto_prune_worktrees),
        git_author_name: repo.git_author_name.clone().or_else(|| global.git_author_name.clone()),
        git_author_email: repo.git_author_email.clone().or_else(|| global.git_author_email.clone()),
        sandbox_mode: repo.sandbox_mode.or(global.sandbox_mode),
        hadron_lab_enabled: repo.hadron_lab_enabled.or(global.hadron_lab_enabled),
        max_concurrent_turns: repo.max_concurrent_turns.or(global.max_concurrent_turns),
        max_concurrent_gates: repo.max_concurrent_gates.or(global.max_concurrent_gates),
        gate_batch_size: repo.gate_batch_size.or(global.gate_batch_size),
        fast_path_docs_only: repo.fast_path_docs_only.or(global.fast_path_docs_only),
        test_low_priority: repo.test_low_priority.or(global.test_low_priority),
        test_max_threads: repo.test_max_threads.or(global.test_max_threads),
        max_session_cost_usd: repo
            .effective_max_session_cost_usd()
            .or_else(|| global.effective_max_session_cost_usd()),
        cost_warning_pct: repo.cost_warning_pct.or(global.cost_warning_pct),
    }
}
