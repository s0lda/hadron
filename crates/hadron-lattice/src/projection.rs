use serde::{Deserialize, Serialize};

use crate::{Event, Mode, QuarkCard, Risk};

/// The shipped default nucleus index budget, in bytes — 32 KiB. The one and only
/// definition: `hadron_gluon::nucleus_status::BUDGET_BYTES` re-exports this
/// constant rather than declaring its own (the same pattern
/// `engine::nucleus::NUCLEUS_INDEX_BUDGET` already uses), because `hadron-gluon`
/// depends on `hadron-lattice` and not the other way around — this is the only
/// direction a shared constant can live in.
pub const DEFAULT_NUCLEUS_INDEX_BUDGET_BYTES: usize = 32 * 1024;

fn default_nucleus_index_budget_bytes() -> usize {
    DEFAULT_NUCLEUS_INDEX_BUDGET_BYTES
}

/// The curated context handed to a quark on excitation. The single chokepoint
/// where cost-control (what context), invariants (methodology), nucleus (project
/// SSOT), and roster (who to delegate to) converge.
// `PartialEq` but not `Eq` — contains `Vec<Event>`, and `Event` is not `Eq`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Projection {
    /// The assignment this quark is being asked to act on.
    pub task: String,
    /// Enforced working protocol, injected as a Markdown preamble. v1: static.
    pub invariants: String,
    /// Available invariants loaded from the nucleus.
    #[serde(default)]
    pub available_invariants: Vec<String>,
    /// Relevant slice of the project SSOT (nucleus). v1: may be empty.
    pub nucleus_digest: String,
    /// **What the swarm has learned**, carried across turns and sessions — the
    /// nucleus lessons INDEX, and the only part of it loaded every turn.
    ///
    /// The difference between a quark that repeats yesterday's mistake and one that
    /// doesn't is not the model — it is whether anything persisted. A quark with no
    /// memory re-derives the same wrong conclusion every session, forever. It is one
    /// file for the whole swarm, not one per quark: a lesson agy paid for is a lesson
    /// opus should not have to pay for again.
    ///
    /// It is an INDEX: one short line per lesson, each optionally naming a note that
    /// holds the long version. The index is always in the prompt, so it must stay
    /// small; the notes are read on demand, by the quark, only when the line it just
    /// read turns out to matter.
    #[serde(default)]
    pub nucleus_index: String,
    /// Whether the index was cut to fit the budget. A lesson silently dropped for size
    /// is the failure mode we keep killing everywhere else: the quark cannot tell
    /// "never learned" from "not shown".
    ///
    /// Set by the prompt fitter (`hadron_gluon::adapter::cli::fit_projection_to_budget`)
    /// when it re-ranks or sheds the index (the index reader currently always reports
    /// `false`). `true` with an empty `nucleus_index` means the whole index was
    /// omitted for budget — rendered as such, never as "nothing recorded yet".
    #[serde(default)]
    pub nucleus_index_truncated: bool,
    /// The resolved budget (bytes) `nucleus_index` may occupy before the prompt
    /// substitutes counts for it — repo policy (`Team::nucleus_index_budget_kb`),
    /// resolved ONCE by whoever builds this projection and carried here rather than
    /// re-resolved by each reader. `prompt::build` is the sole consumer today; a
    /// serde default keeps a pre-existing snapshot (no such key on disk) reading as
    /// the shipped default rather than `0`, which would make every prompt read as
    /// permanently over budget.
    #[serde(default = "default_nucleus_index_budget_bytes")]
    pub nucleus_index_budget_bytes: usize,
    /// Where to WRITE the index. Non-optional and always populated: telling a quark to
    /// "remember this" without telling it the path is an instruction it cannot obey,
    /// and it will either invent a path or silently do nothing.
    #[serde(default)]
    pub nucleus_index_path: std::path::PathBuf,
    /// Where the long-form notes live. The index points into this directory; the quark
    /// opens a note with its own tools when it needs the detail.
    #[serde(default)]
    pub nucleus_notes_dir: std::path::PathBuf,
    /// Who exists, their flavor and energy — enables orchestration.
    pub roster: Vec<QuarkCard>,
    /// What other quarks are doing right now, if they are currently mid-turn.
    #[serde(default)]
    pub live_activities: Vec<crate::live::Activity>,
    /// Recent relevant events. v1: a dumb recent window.
    pub field_window: Vec<Event>,
    /// Whether older events were dropped to fit the window's byte budget. The
    /// truncation used to be silent, so a quark whose earlier instruction had
    /// aged out could not tell the difference between "the human never said it"
    /// and "I can no longer see it" — and confidently acted on the partial
    /// picture. Same class as the merge-gate fiction: say what is missing.
    #[serde(default)]
    pub field_truncated: bool,
    /// Current working diff, not whole files. v1: may be empty.
    pub git_diff: String,
    /// **Where this quark works.** The directory every tool the adapter spawns
    /// runs in — the quark's own `git worktree` when worktree discipline is on,
    /// else the workspace root. Non-optional on purpose: an `Option` defaulting
    /// to `None` would let a forgetful adapter silently inherit the *daemon's*
    /// cwd, which is precisely the shared-tree hazard this field exists to close.
    #[serde(default)]
    pub cwd: std::path::PathBuf,
    /// Whether `cwd` is a worktree of this quark's own, or the workspace root it
    /// shares with the human and every other quark. The prompt used to assert
    /// isolation unconditionally — so a quark in the shared tree was told its
    /// commits could only reach `main` "through the merge gate", refused to
    /// commit at all, and left its work to be lost. Say which world it is in.
    #[serde(default)]
    pub isolated: bool,
    /// The permission authority this quark runs under this turn. The engine
    /// resolves it from the field (`resolve_mode`) before excitation; real
    /// adapters translate it into the CLI's permission posture. Defaults to the
    /// most restrictive rung.
    #[serde(default)]
    pub mode: Mode,
    /// Matched skill body and handoff text if this turn matched a skill.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_skill: Option<String>,
    /// Whether the target quark of this projection has Hadron Forge MCP tools attached.
    #[serde(default)]
    pub has_forge_tools: bool,
    /// Whether the driving task names THIS quark specifically — by `@id` or
    /// display name (`router::task_names_card_specifically`, which
    /// deliberately does not count a `@team` broadcast). A worker reached only
    /// by broadcast was handed the identical "go implement this" prompt as one
    /// explicitly assigned, so a `@team` brainstorm read as a work order and
    /// every worker independently implemented the same thing. `false` means
    /// "reached by broadcast" — the prompt turns that into a think-and-report
    /// directive instead of a work directive.
    #[serde(default)]
    pub named_specifically: bool,
    /// Whether the triggering assignment was authored directly by `Actor::Human`
    /// (rather than delegated by `@orchestrator` or a peer quark).
    #[serde(default)]
    pub from_human_directly: bool,
    /// Cached merge-gate baseline summary line for `base` HEAD when available.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gate_baseline_summary: Option<String>,
    /// One-line summary of this quark's previous turn outcome (landed, gate failed, …).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_turn_outcome: Option<String>,
    /// One-shot `# Rotation Handoff` section injected once after a context rotation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rotation_handoff: Option<String>,
    /// Persistent `# Note to Self` personal notebook section for this quark.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quark_notebook: Option<String>,
    /// Compact `# Swarm Pulse` section showing this quark's own streak/kudos/badges/motto
    /// and active peer moods/mottos (omitted when empty; shed under tight argv budgets).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quark_pride: Option<String>,
    /// Active modified/ahead files across sibling quark worktrees `(peer_id, files)`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub peer_touched_files: Vec<(String, Vec<String>)>,
    /// Declarative project gate rules formatted for prompt injection.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub project_gate_rules: Vec<String>,
}

/// Returns `true` when a human-authored message is a casual greeting, sign-off,
/// or acknowledgement (e.g. `"goodnight"`, `"@team goodnight"`, `"@agy thanks!"`)
/// rather than a technical task, slash command, or multi-quark synthesis prompt.
pub fn is_conversational_human_turn(task: &str) -> bool {
    let trimmed = task.trim();
    if trimmed.is_empty() || trimmed.len() > 160 || trimmed.lines().count() > 2 {
        return false;
    }
    if trimmed.contains("```") || trimmed.contains("docs/plans/") {
        return false;
    }
    // Strip leading @mention tokens.
    let mut rest = trimmed;
    while let Some(after_at) = rest.strip_prefix('@') {
        let end = after_at
            .find(|c: char| c.is_whitespace() || c == ',' || c == ':')
            .unwrap_or(after_at.len());
        rest = after_at[end..].trim_start_matches([',', ':', ' ', '\t']);
    }
    if rest.is_empty() || rest.starts_with('/') {
        return false;
    }
    let lower = rest.to_ascii_lowercase();
    if lower.starts_with("let's brainstorm")
        || lower.starts_with("let's debate")
        || lower.contains("execute task")
    {
        return false;
    }
    let cleaned: String = lower
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c.is_ascii_whitespace() { c } else { ' ' })
        .collect();
    let words: Vec<&str> = cleaned.split_whitespace().collect();
    if words.is_empty() || words.len() > 12 {
        return false;
    }
    const TASK_VERBS: &[&str] = &[
        "fix", "implement", "build", "add", "remove", "delete", "create", "update", "refactor",
        "test", "debug", "check", "investigate", "audit", "plan", "write", "run", "deploy",
        "merge", "commit", "review", "explain", "why", "how", "where", "what",
    ];
    if words.iter().any(|w| TASK_VERBS.contains(w)) {
        return false;
    }
    const CONVERSATIONAL_PHRASES: &[&str] = &[
        "goodnight",
        "good night",
        "gn",
        "good morning",
        "gm",
        "good evening",
        "good afternoon",
        "hello",
        "hi",
        "hey",
        "thanks",
        "thank you",
        "thx",
        "ty",
        "cheers",
        "bye",
        "goodbye",
        "see you",
        "see ya",
        "cya",
        "sleep well",
        "have a good night",
        "great job",
        "nice work",
        "well done",
    ];
    let normalized = words.join(" ");
    CONVERSATIONAL_PHRASES
        .iter()
        .any(|p| normalized == *p || normalized.starts_with(&format!("{p} ")) || normalized.ends_with(&format!(" {p}")))
}

/// What an adapter returns after a turn. File mutations are NOT reported here —
/// the gluon derives them from git diff (Plan 2). A `None` message means the
/// quark produced no field message this turn.
/// A quark's self-declared request to perform a risky operation, surfaced on its
/// `TurnOutcome`. The engine turns this into a `Kind::PermissionReq` and consults
/// the god-mode policy. Mirror of gatekeeper's `PendingPermission` (lattice can't
/// depend on gatekeeper, so the shape is duplicated deliberately).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PermissionAsk {
    pub risk: Risk,
    pub description: String,
}

/// What one turn produced. `PartialEq` but no longer `Eq`: `usage` carries floats.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct TurnOutcome {
    pub message: Option<String>,
    #[serde(default)]
    pub permission: Option<PermissionAsk>,
    /// Spend + context + quota the provider reported for this turn. Empty when the
    /// provider reports nothing (a mock) or has no quota concept (claude reports
    /// context only).
    ///
    /// There is deliberately **no `used_tokens: u32`** here any more. An adapter
    /// cannot report a bare number, because a bare number meant a different thing for
    /// every transport and we printed all of them in the same column. It reports
    /// components on [`crate::TokenSpend`]; the engine calls
    /// [`crate::TokenSpend::fresh`] — the single totaller — to get a figure.
    #[serde(default, skip_serializing_if = "crate::Usage::is_empty")]
    pub usage: crate::Usage,
    /// Whether this turn ended because it was asked to stop mid-work (a graceful
    /// cancel), rather than because it finished. **The one fact `finish_turn` must
    /// not infer from `message.is_none()`**: a quark can legitimately produce no
    /// reply on a turn nobody interrupted, and treating that the same as "cut off
    /// mid-sentence" is what let an interrupted turn read as a completed
    /// assignment and reach the merge gate. `false` by default — every transport
    /// that never overrides [`crate::Quark::attach_cancel_slot`] (a CLI seat) can
    /// never produce `true`, since nothing ever asks it to stop early.
    #[serde(default)]
    pub cancelled: bool,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Actor, EnergyState, Flavor, Kind, QuarkId};

    #[test]
    fn projection_holds_events_and_roster() {
        let proj = Projection {
            task: "Build auth".into(),
            invariants: "Snapshot before editing.".into(),
            available_invariants: vec![],
            nucleus_digest: String::new(),
            roster: vec![QuarkCard {
                id: QuarkId::new("agy"),
                display_name: None,
                motto: None,
                flavor: Flavor::Worker,
                energy: EnergyState::Available,
                provider: String::new(),
                model: String::new(),
                commands: crate::team::SeatCommands::default(),
                energy_limit: None,
                deny_skills: vec![],
                has_forge_tools: false,
            }],
            field_window: vec![Event::new(
                Actor::Human,
                Some(QuarkId::new("claude")),
                Kind::Message { body: "go".into() },
            )],
            field_truncated: false,
            nucleus_index: String::new(),
            nucleus_index_path: std::path::PathBuf::new(),
            nucleus_index_truncated: false,
            nucleus_index_budget_bytes: DEFAULT_NUCLEUS_INDEX_BUDGET_BYTES,
            nucleus_notes_dir: std::path::PathBuf::new(),
            live_activities: vec![],
            git_diff: String::new(),
            isolated: true,
            cwd: std::path::PathBuf::from("/tmp/wt"),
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
        assert_eq!(proj.cwd, std::path::Path::new("/tmp/wt"));
        assert_eq!(proj.roster.len(), 1);
        assert_eq!(proj.field_window.len(), 1);
        assert_eq!(proj.mode, Mode::Bypass);
    }

    #[test]
    fn conversational_human_turn_detection() {
        assert!(is_conversational_human_turn("goodnight"));
        assert!(is_conversational_human_turn("@team goodnight!"));
        assert!(is_conversational_human_turn("@Antigravity thanks for all the help!"));
        assert!(is_conversational_human_turn("Good morning team"));
        assert!(!is_conversational_human_turn("@team Let's brainstorm: new UI features"));
        assert!(!is_conversational_human_turn("@Antigravity fix the login bug"));
        assert!(!is_conversational_human_turn("/clear"));
    }

    #[test]
    fn projection_mode_defaults_to_ask_when_absent() {
        // A pre-mode field snapshot (no `mode` key) deserializes to the most
        // restrictive rung, not an accidental Bypass.
        let json = r#"{
            "task":"x","invariants":"","available_invariants":[],
            "nucleus_digest":"","roster":[],"field_window":[],"git_diff":""
        }"#;
        let proj: Projection = serde_json::from_str(json).unwrap();
        assert_eq!(proj.mode, Mode::Ask);
    }

    #[test]
    fn named_specifically_defaults_to_false_when_absent() {
        // A pre-broadcast-scope field snapshot (no `named_specifically` key)
        // must default to "not named" — the safe reading is "reached by
        // broadcast", never an accidental "go implement this."
        let json = r#"{
            "task":"x","invariants":"","available_invariants":[],
            "nucleus_digest":"","roster":[],"field_window":[],"git_diff":""
        }"#;
        let proj: Projection = serde_json::from_str(json).unwrap();
        assert!(!proj.named_specifically);
    }

    #[test]
    fn nucleus_index_budget_bytes_defaults_to_the_shipped_constant_when_absent() {
        // A pre-configurable-budget field snapshot (no `nucleus_index_budget_bytes`
        // key) must read as the shipped 32 KiB default, not `0` — a `0` budget would
        // make every prompt believe its index is permanently over budget.
        let json = r#"{
            "task":"x","invariants":"","available_invariants":[],
            "nucleus_digest":"","roster":[],"field_window":[],"git_diff":""
        }"#;
        let proj: Projection = serde_json::from_str(json).unwrap();
        assert_eq!(proj.nucleus_index_budget_bytes, DEFAULT_NUCLEUS_INDEX_BUDGET_BYTES);
    }

    #[test]
    fn turn_outcome_default_is_empty() {
        assert_eq!(
            TurnOutcome::default(),
            TurnOutcome { message: None, permission: None, usage: Default::default() , ..Default::default()}
        );
    }
}
