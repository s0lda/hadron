//! Re-export of the SSOT reaction folding helpers from [`hadron_lattice::reactions`].

pub use hadron_lattice::reactions::{
    compute_quark_achievements, compute_quark_pride_map, fold_reactions, format_inline_reactions,
    format_reaction_tooltip, kudos_received_by_quark, QuarkAchievement, QuarkPrideSummary,
    ReactionChip,
};
