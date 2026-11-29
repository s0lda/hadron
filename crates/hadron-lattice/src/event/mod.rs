use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
pub use ulid::Ulid;

use crate::QuarkId;

/// Who authored an event. Serializes as a bare string: "human", "gluon",
/// or the quark's id. `human` and `gluon` are reserved names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Actor {
    Human,
    Gluon,
    Quark(QuarkId),
}

impl Serialize for Actor {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let text = match self {
            Actor::Human => "human",
            Actor::Gluon => "gluon",
            Actor::Quark(q) => q.as_str(),
        };
        s.serialize_str(text)
    }
}

impl<'de> Deserialize<'de> for Actor {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        Ok(match s.as_str() {
            "human" => Actor::Human,
            "gluon" => Actor::Gluon,
            _ => Actor::Quark(QuarkId(s)),
        })
    }
}

/// Lifecycle state of a quark, used to drive the chamber roster.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QuarkState {
    Ground,
    Excited,
    Thinking,
    Waiting,
    Blocked,
    Error,
}

/// The category of a proposed operation, carried on a `PermissionReq`. Matched
/// against the effective mode by `hadron_gatekeeper::decide`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Risk {
    /// Writing, editing, or deleting files inside the workspace.
    WorkspaceEdit,
    /// Executing a shell command (includes publish-class ops like `cargo publish`).
    BashExec,
}

/// How much permission authority the human delegates to the orchestrator for a
/// quark (or, globally, for the whole swarm). An autonomy ladder carried on a
/// `Kind::ModeSet` event — the field is the source of truth, so a running daemon
/// honours a change on its next tick and re-opening a field restores the setting.
///
/// - `Ask`: every op asks the human (pure conversation).
/// - `Write`: edits auto-approve; every command asks the human.
/// - `Auto`: edits auto-approve; a command asks the human once, then is
///   remembered (trust-on-first-use) per quark; off-list commands still ask.
/// - `Bypass`: the orchestrator owns it — the gluon auto-approves and the human
///   is never asked (the request + grant are still recorded for audit).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    #[default]
    Ask,
    Write,
    Auto,
    Bypass,
}

impl Mode {
    pub fn as_str(&self) -> &'static str {
        match self {
            Mode::Ask => "ask",
            Mode::Write => "write",
            Mode::Auto => "auto",
            Mode::Bypass => "bypass",
        }
    }

    pub fn from_str_loose(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "ask" => Some(Mode::Ask),
            "write" => Some(Mode::Write),
            "auto" => Some(Mode::Auto),
            "bypass" => Some(Mode::Bypass),
            _ => None,
        }
    }
}

/// Message severity for system/gluon/quark notifications.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Severity {
    Info,
    Warning,
    Error,
}

/// Urgency level for an attention required field event.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AttentionUrgency {
    High,
    Blocker,
    Critical,
}

/// The payload of an event. Known variants flatten into the envelope under a
/// `"kind"` tag. Unknown kinds are preserved verbatim for forward-compat.
///
/// NOTE: derives `PartialEq` but not `Eq` — `Kind::Unknown` holds a
/// `serde_json::Value`, which is not `Eq` (JSON numbers may be floats).
#[derive(Debug, Clone, PartialEq)]
pub enum Kind {
    Message { body: String },
    Status { state: QuarkState },
    Edit { paths: Vec<String>, git: String, summary: String },
    Command { cmd: String, exit: i32, out_summary: String },
    Snapshot { git: String, label: String },
    EnergyReport { used_tokens: u32 },
    Assign { task: String, invariants: Vec<String> },
    PermissionReq { risk: Risk, description: String },
    PermissionGrant { approved: bool, remember: bool },
    /// High-priority attention signal requesting human or orchestrator intervention.
    AttentionRequired {
        urgency: AttentionUrgency,
        summary: String,
        action_needed: Option<String>,
    },
    /// Set the permission mode. The envelope's `to` field is the target:
    /// `Some(quark)` = a per-quark override, `None` = the global default.
    ModeSet { mode: Mode },
    /// Clear a **per-quark** permission override so the quark reverts to inheriting
    /// the global default (the "Default" rung in the UI). The envelope's `to` names
    /// the quark. This is how an append-only field expresses "un-set": the latest
    /// per-quark mode event wins, so a `ModeClear` after a `ModeSet` means inherit.
    ModeClear,
    /// Force-restart a **resident** quark: reap its live agent subprocess now and let
    /// it re-boot on its next turn. The envelope's `to` names the quark. A human-issued
    /// recovery for a wedged ACP agent; the daemon services it immediately (aborting an
    /// in-flight turn if one is running). A no-op for a quark that holds nothing resident
    /// (the CLI transports spawn per turn).
    Reboot,
    /// Name the current session. Appended to the LIVE field by `/rename` (`to: None` —
    /// a session has no per-quark target); because `/clear` archives by copying the
    /// live field before truncating it, this event rides along into the archive for
    /// free. The latest one in a field wins, so renaming twice is not an error.
    SessionName { name: String },
    /// Any kind this version does not understand. `raw` holds the full set of
    /// non-envelope fields so the event can be re-serialized and displayed.
    Unknown { kind: String, raw: Value },
}

/// Frozen schema version for `field.jsonl` event lines.
pub const FIELD_SCHEMA_VERSION: u32 = 1;

/// One line in the field. The envelope (`v/id/ts/from/to`) plus a flattened kind,
/// plus optional telemetry.
/// `PartialEq` but not `Eq` (contains `Kind`, which is not `Eq`).
#[derive(Debug, Clone, PartialEq)]
pub struct Event {
    pub v: u32,
    pub id: Ulid,
    pub ts: DateTime<Utc>,
    pub from: Actor,
    pub to: Option<QuarkId>,
    pub kind: Kind,
    pub usage: Option<crate::Usage>,
    pub turn: Option<Ulid>,
    pub answers: Option<Ulid>,
    pub full: Option<String>,
    /// Optional notification classification (Info, Warning, Error) for system/gluon events.
    pub severity: Option<Severity>,
    /// Machine-generated engine receipt (branch, head, files, gate) for a worker report.
    /// Kept out of the message body so the chat shows it as a badge, not prose.
    pub receipt: Option<String>,
    /// The skill the human explicitly asked for (a skill slash command such as
    /// `/team-brainstorm`). Carried as data so the engine selects the procedure from
    /// what was typed, not by scraping the prose for a trigger word.
    pub skill: Option<String>,
}

impl Event {
    /// Construct a fresh event, stamping [`FIELD_SCHEMA_VERSION`], a new ULID, and now().
    pub fn new(from: Actor, to: Option<QuarkId>, kind: Kind) -> Self {
        Event {
            v: FIELD_SCHEMA_VERSION,
            id: Ulid::new(),
            ts: Utc::now(),
            from,
            to,
            kind,
            usage: None,
            turn: None,
            answers: None,
            full: None,
            severity: None,
            receipt: None,
            skill: None,
        }
    }

    /// Parse a `field.jsonl` line with explicit schema versioning and v0-to-v1 migration:
    /// - Missing `"v"` or `"v": 0` (legacy `v0`) is upgraded to [`FIELD_SCHEMA_VERSION`] (`1`)
    ///   and returns `Ok((event, true))` (`migrated = true`).
    /// - `"v": 1` returns `Ok((event, false))` (`migrated = false`).
    /// - `"v" > FIELD_SCHEMA_VERSION` is rejected unless the event payload is preserved as
    ///   [`Kind::Unknown`] for forward-compatible append-only log replay.
    pub fn from_versioned_json(line: &str) -> Result<(Self, bool), String> {
        let value: Value =
            serde_json::from_str(line).map_err(|e| format!("invalid event JSON: {e}"))?;
        let obj = value
            .as_object()
            .ok_or_else(|| "event JSON line must be an object".to_string())?;
        let (raw_v, migrated) = match obj.get("v") {
            None | Some(Value::Null) => (0u32, true),
            Some(v) => {
                let ver = v
                    .as_u64()
                    .and_then(|n| u32::try_from(n).ok())
                    .ok_or_else(|| "event `v` must be a non-negative integer".to_string())?;
                (ver, ver == 0)
            }
        };
        let mut ev: Self =
            serde_json::from_value(value).map_err(|e| format!("invalid event schema: {e}"))?;
        if raw_v > FIELD_SCHEMA_VERSION && !matches!(ev.kind, Kind::Unknown { .. }) {
            return Err(format!(
                "unsupported event schema version {raw_v} (max supported is {FIELD_SCHEMA_VERSION})"
            ));
        }
        if migrated {
            ev.v = FIELD_SCHEMA_VERSION;
        }
        Ok((ev, migrated))
    }

    /// Returns `true` if this event's schema version is supported by this build
    /// (`v <= FIELD_SCHEMA_VERSION` or preserved as [`Kind::Unknown`]).
    pub fn is_supported_schema_version(&self) -> bool {
        self.v <= FIELD_SCHEMA_VERSION || matches!(self.kind, Kind::Unknown { .. })
    }

    /// Attach a severity rating (Info, Warning, Error) to the event.
    pub fn with_severity(mut self, severity: Severity) -> Self {
        self.severity = Some(severity);
        self
    }

    /// Attach the engine's verification receipt for this report.
    pub fn with_receipt(mut self, receipt: String) -> Self {
        self.receipt = Some(receipt);
        self
    }

    /// Record the skill the human explicitly requested (see [`Event::skill`]).
    pub fn with_skill(mut self, skill: impl Into<String>) -> Self {
        self.skill = Some(skill.into());
        self
    }

    /// Keep the untrimmed reply alongside the trimmed one. Called by the engine when —
    /// and only when — [`crate::Event::full`] would differ from the body it is shipping.
    pub fn with_full(mut self, full: String) -> Self {
        self.full = Some(full);
        self
    }

    /// Record which assignment this event answers. The engine stamps it on every event
    /// a turn emits, so "the human is still waiting" is a fact in the log rather than a
    /// guess about what came after what.
    pub fn with_answers(mut self, assignment: Ulid) -> Self {
        self.answers = Some(assignment);
        self
    }

    /// [`Event::with_answers`] for a caller that may or may not have an assignment —
    /// a turn with no task-bearing driver answers nothing, and must not claim to.
    pub fn answering(mut self, assignment: Option<Ulid>) -> Self {
        self.answers = assignment;
        self
    }

    /// Stamp this event with the turn that produced it. The engine calls it on every
    /// event a single turn emits, so a reader can join a reply to its own telemetry
    /// instead of guessing by adjacency.
    pub fn with_turn(mut self, turn: Ulid) -> Self {
        self.turn = Some(turn);
        self
    }

    /// Attach telemetry to an event. Empty usage attaches nothing, so a provider with
    /// no numbers to report (a mock, a silent turn) never writes a hollow `usage: {}`
    /// into the field.
    pub fn with_usage(mut self, usage: crate::Usage) -> Self {
        if !usage.is_empty() {
            self.usage = Some(usage);
        }
        self
    }
}

impl Serialize for Event {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap;
        let mut m = s.serialize_map(None)?;
        m.serialize_entry("v", &self.v)?;
        m.serialize_entry("id", &self.id)?;
        m.serialize_entry("ts", &self.ts)?;
        m.serialize_entry("from", &self.from)?;
        m.serialize_entry("to", &self.to)?;
        if let Some(usage) = &self.usage {
            m.serialize_entry("usage", usage)?;
        }
        if let Some(turn) = &self.turn {
            m.serialize_entry("turn", turn)?;
        }
        if let Some(answers) = &self.answers {
            m.serialize_entry("answers", answers)?;
        }
        if let Some(full) = &self.full {
            m.serialize_entry("full", full)?;
        }
        if let Some(severity) = &self.severity {
            m.serialize_entry("severity", severity)?;
        }
        if let Some(receipt) = &self.receipt {
            m.serialize_entry("receipt", receipt)?;
        }
        if let Some(skill) = &self.skill {
            m.serialize_entry("skill", skill)?;
        }
        match &self.kind {
            Kind::Message { body } => {
                m.serialize_entry("kind", "message")?;
                m.serialize_entry("body", body)?;
            }
            Kind::Status { state } => {
                m.serialize_entry("kind", "status")?;
                m.serialize_entry("state", state)?;
            }
            Kind::Edit { paths, git, summary } => {
                m.serialize_entry("kind", "edit")?;
                m.serialize_entry("paths", paths)?;
                m.serialize_entry("git", git)?;
                m.serialize_entry("summary", summary)?;
            }
            Kind::Command { cmd, exit, out_summary } => {
                m.serialize_entry("kind", "command")?;
                m.serialize_entry("cmd", cmd)?;
                m.serialize_entry("exit", exit)?;
                m.serialize_entry("out_summary", out_summary)?;
            }
            Kind::Snapshot { git, label } => {
                m.serialize_entry("kind", "snapshot")?;
                m.serialize_entry("git", git)?;
                m.serialize_entry("label", label)?;
            }
            Kind::EnergyReport { used_tokens } => {
                m.serialize_entry("kind", "energy_report")?;
                m.serialize_entry("used_tokens", used_tokens)?;
            }
            Kind::Assign { task, invariants } => {
                m.serialize_entry("kind", "assign")?;
                m.serialize_entry("task", task)?;
                m.serialize_entry("invariants", invariants)?;
            }
            Kind::PermissionReq { risk, description } => {
                m.serialize_entry("kind", "permission_req")?;
                m.serialize_entry("risk", risk)?;
                m.serialize_entry("description", description)?;
            }
            Kind::PermissionGrant { approved, remember } => {
                m.serialize_entry("kind", "permission_grant")?;
                m.serialize_entry("approved", approved)?;
                m.serialize_entry("remember", remember)?;
            }
            Kind::AttentionRequired { urgency, summary, action_needed } => {
                m.serialize_entry("kind", "attention_required")?;
                m.serialize_entry("urgency", urgency)?;
                m.serialize_entry("summary", summary)?;
                if let Some(action) = action_needed {
                    m.serialize_entry("action_needed", action)?;
                }
            }
            Kind::ModeSet { mode } => {
                m.serialize_entry("kind", "mode_set")?;
                m.serialize_entry("mode", mode)?;
            }
            Kind::ModeClear => {
                m.serialize_entry("kind", "mode_clear")?;
            }
            Kind::Reboot => {
                m.serialize_entry("kind", "reboot")?;
            }
            Kind::SessionName { name } => {
                m.serialize_entry("kind", "session_name")?;
                m.serialize_entry("name", name)?;
            }
            Kind::Unknown { kind, raw } => {
                m.serialize_entry("kind", kind)?;
                if let Value::Object(obj) = raw {
                    for (k, val) in obj {
                        m.serialize_entry(k, val)?;
                    }
                }
            }
        }
        m.end()
    }
}

fn take_field<T, E>(map: &mut serde_json::Map<String, Value>, key: &str) -> Result<T, E>
where
    T: serde::de::DeserializeOwned,
    E: serde::de::Error,
{
    let val = map
        .remove(key)
        .ok_or_else(|| E::custom(format!("missing field `{key}`")))?;
    serde_json::from_value(val).map_err(E::custom)
}

impl<'de> Deserialize<'de> for Event {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        use serde::de::Error as _;
        let mut map = serde_json::Map::<String, Value>::deserialize(d)?;
        let v: u32 = match map.remove("v") {
            None | Some(Value::Null) => FIELD_SCHEMA_VERSION,
            Some(val) => {
                let raw: u32 = serde_json::from_value(val).map_err(D::Error::custom)?;
                if raw == 0 { FIELD_SCHEMA_VERSION } else { raw }
            }
        };
        let id: Ulid = take_field(&mut map, "id")?;
        let ts: DateTime<Utc> = take_field(&mut map, "ts")?;
        let from: Actor = take_field(&mut map, "from")?;
        let to: Option<QuarkId> = match map.remove("to") {
            None | Some(Value::Null) => None,
            Some(val) => Some(serde_json::from_value(val).map_err(D::Error::custom)?),
        };
        // Additive: every event written before telemetry existed simply has no `usage`.
        // Taken BEFORE the kind tag so it never leaks into `Kind::Unknown`'s `raw`.
        let usage: Option<crate::Usage> = match map.remove("usage") {
            None | Some(Value::Null) => None,
            Some(val) => Some(serde_json::from_value(val).map_err(D::Error::custom)?),
        };
        // Additive, and taken BEFORE the kind tag so it never leaks into
        // `Kind::Unknown`'s `raw`. Absent on every line written before turn ids existed.
        let turn: Option<Ulid> = match map.remove("turn") {
            None | Some(Value::Null) => None,
            Some(val) => Some(serde_json::from_value(val).map_err(D::Error::custom)?),
        };
        // Same treatment, same reason. Absent on every line written before an event
        // could say WHICH message it answers — and `None` there means "unknown", which
        // is exactly why the legacy reading has to be kept alongside the new one.
        let answers: Option<Ulid> = match map.remove("answers") {
            None | Some(Value::Null) => None,
            Some(val) => Some(serde_json::from_value(val).map_err(D::Error::custom)?),
        };
        // The untrimmed reply, when the engine capped one. Taken before the kind tag for
        // the same reason as the others: otherwise it lands in `Kind::Unknown`'s `raw`.
        let full: Option<String> = match map.remove("full") {
            None | Some(Value::Null) => None,
            Some(val) => Some(serde_json::from_value(val).map_err(D::Error::custom)?),
        };
        let severity: Option<Severity> = match map.remove("severity") {
            None | Some(Value::Null) => None,
            Some(val) => Some(serde_json::from_value(val).map_err(D::Error::custom)?),
        };
        // Additive, taken before the kind tag like the others.
        let receipt: Option<String> = match map.remove("receipt") {
            None | Some(Value::Null) => None,
            Some(val) => Some(serde_json::from_value(val).map_err(D::Error::custom)?),
        };
        // Additive, taken before the kind tag like the others.
        let skill: Option<String> = match map.remove("skill") {
            None | Some(Value::Null) => None,
            Some(val) => Some(serde_json::from_value(val).map_err(D::Error::custom)?),
        };
        let kind_tag: String = take_field(&mut map, "kind")?;
        let kind = match kind_tag.as_str() {
            "message" => Kind::Message {
                body: take_field(&mut map, "body")?,
            },
            "status" => Kind::Status {
                state: take_field(&mut map, "state")?,
            },
            "edit" => Kind::Edit {
                paths: take_field(&mut map, "paths")?,
                git: take_field(&mut map, "git")?,
                summary: take_field(&mut map, "summary")?,
            },
            "command" => Kind::Command {
                cmd: take_field(&mut map, "cmd")?,
                exit: take_field(&mut map, "exit")?,
                out_summary: take_field(&mut map, "out_summary")?,
            },
            "snapshot" => Kind::Snapshot {
                git: take_field(&mut map, "git")?,
                label: take_field(&mut map, "label")?,
            },
            "energy_report" => Kind::EnergyReport {
                used_tokens: take_field(&mut map, "used_tokens")?,
            },
            "assign" => Kind::Assign {
                task: take_field(&mut map, "task")?,
                invariants: take_field(&mut map, "invariants")?,
            },
            "permission_req" => Kind::PermissionReq {
                risk: take_field(&mut map, "risk")?,
                description: take_field(&mut map, "description")?,
            },
            "permission_grant" => Kind::PermissionGrant {
                approved: take_field(&mut map, "approved")?,
                // Additive field: legacy grants (pre-mode-ladder) omit it → false.
                remember: match map.remove("remember") {
                    None | Some(Value::Null) => false,
                    Some(val) => serde_json::from_value(val).map_err(D::Error::custom)?,
                },
            },
            "attention_required" => {
                let urgency = match map.remove("urgency") {
                    Some(v) => serde_json::from_value(v).map_err(D::Error::custom)?,
                    None => AttentionUrgency::High,
                };
                let summary = take_field(&mut map, "summary")?;
                let action_needed = match map.remove("action_needed") {
                    Some(Value::String(s)) => Some(s),
                    _ => None,
                };
                Kind::AttentionRequired {
                    urgency,
                    summary,
                    action_needed,
                }
            },
            "mode_set" => Kind::ModeSet {
                mode: take_field(&mut map, "mode")?,
            },
            "mode_clear" => Kind::ModeClear,
            "reboot" => Kind::Reboot,
            "session_name" => Kind::SessionName {
                name: take_field(&mut map, "name")?,
            },
            other => Kind::Unknown {
                kind: other.to_string(),
                raw: Value::Object(map.clone()),
            },
        };
        Ok(Event { v, id, ts, from, to, kind, usage, turn, answers, full, severity, receipt, skill })
    }
}

/// Marker that opens the legacy receipt footer the engine used to append to message
/// bodies (`\n\n---\n**[Engine Receipt]** <summary>`), before [`Event::receipt`] existed.
const LEGACY_RECEIPT_FOOTER: &str = "---\n**[Engine Receipt]**";

/// Split a legacy trailing engine-receipt footer off a message body.
///
/// Returns `(body, receipt)`: `body` without the footer (trailing whitespace trimmed)
/// and the single-line receipt summary. Only a footer that ends the body counts, so prose
/// that merely mentions the marker mid-message is left untouched.
pub fn split_legacy_engine_receipt(body: &str) -> (&str, Option<&str>) {
    let Some(at) = body.rfind(LEGACY_RECEIPT_FOOTER) else {
        return (body, None);
    };
    let before = &body[..at];
    if !(before.is_empty() || before.ends_with('\n')) {
        return (body, None);
    }
    let summary = body[at + LEGACY_RECEIPT_FOOTER.len()..].trim();
    if summary.is_empty() || summary.contains('\n') {
        return (body, None);
    }
    (before.trim_end(), Some(summary))
}

#[cfg(test)]
mod tests;
