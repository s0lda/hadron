mod event;
pub mod live;
mod projection;
pub mod quark;
pub mod prompt_cost;
pub mod quota;
pub mod secrets;
mod snapshot;
mod team;
mod telemetry;
mod workspace;

pub mod io;
// Deliberately NOT glob-re-exported: `Source`, `Level` and `Stream` are exactly the
// names that would collide with the eight modules above. Call it `term::info(...)`.
pub mod term;

pub use event::*;
pub use live::*;
pub use projection::*;
pub use quark::*;
pub use snapshot::*;
pub use team::*;
pub use telemetry::*;
pub use workspace::*;

pub mod sys;
pub mod nucleus;
pub mod nucleus_usage;
pub mod field_channel;
pub mod semantic;
pub mod time_travel;
pub mod task_graph;
pub mod locks;
pub mod promoter;
pub mod gossip;
pub mod artifacts;
pub mod nucleus_search;
pub mod nucleus_distill;

pub use nucleus::*;
pub use field_channel::*;
pub use semantic::*;
pub use time_travel::*;
pub use task_graph::*;
pub use locks::*;
pub use promoter::*;
pub use gossip::*;
pub use artifacts::*;
pub use nucleus_search::*;
pub use nucleus_distill::*;
pub mod preon;
pub use preon::*;
pub mod compaction;
pub use compaction::*;
pub mod global_sync;
pub use global_sync::*;
pub mod rpc;
pub use rpc::*;
pub mod context_governor;
pub use context_governor::*;
pub mod transport_scrubber;
pub use transport_scrubber::*;
pub mod wire;
pub mod wsl;
pub use wsl::*;

pub use wire::*;

pub mod schedules;
pub use schedules::*;

pub mod ledger;
pub use ledger::*;

pub mod clipboard;
pub use clipboard::*;

pub mod templates;

// Module-qualified on purpose (`hadron_lattice::evidence::EvidenceEntry`): no glob re-export.
pub mod json_store;
pub mod gate_baseline;
pub mod quark_state;
pub mod reactions;
pub mod evidence;
pub mod dream;
pub mod gate_rules;
pub use gate_rules::{ProjectGateRule, ProjectRulesFile, RuleSeverity, RULES_SCHEMA_VERSION};
pub mod session_title;
pub use session_title::{
    explicit_session_name, has_manual_session_name, infer_session_name, resolve_session_name,
    should_emit_auto_session_name, truncate_title, MAX_SESSION_TITLE_CHARS,
};
