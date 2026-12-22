//! Pure append-only reaction folding, kudos tallying, and receipt-backed quark
//! achievement/pride summaries.
//!
//! Single source of truth (Standard Model Rule 3) shared by `hadron-gluon` (prompt
//! projections) and `hadron-chamber` (chat reaction pills, Stats, Quark Home, Roster).
//! Strictly pure and zero-I/O so it runs in GUI, headless, and daemon contexts alike.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use crate::{sanitize_reaction_emoji, Actor, Event, GateVerdict, Kind, Ulid};

/// One aggregated reaction pill on a target chat message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReactionChip {
    pub emoji: String,
    pub count: usize,
    /// Active reactor IDs (`"human"`, `"gluon"`, or quark id) in first-react order.
    pub actors: Vec<String>,
    /// Whether `Actor::Human` currently has an active reaction for this chip.
    pub human_reacted: bool,
}

/// Earned milestone badge derived purely from landed receipts and kudos.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QuarkAchievement {
    /// Landed at least 1 commit through the merge gate.
    FirstLand,
    /// Reached a consecutive green-gate streak of 3 or more.
    HotStreak,
    /// 100% merge-gate pass rate across 5 or more gate attempts.
    IronGate,
    /// Received 3 or more active non-self kudos reactions from peers or the human.
    CrowdFavorite,
}

impl QuarkAchievement {
    pub fn icon(self) -> &'static str {
        match self {
            Self::FirstLand => "🚀",
            Self::HotStreak => "🔥",
            Self::IronGate => "🛡️",
            Self::CrowdFavorite => "✨",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::FirstLand => "First Land",
            Self::HotStreak => "Hot Streak",
            Self::IronGate => "Iron Gate",
            Self::CrowdFavorite => "Crowd Favorite",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            Self::FirstLand => "Landed at least 1 commit through the merge gate",
            Self::HotStreak => "3+ consecutive green merge-gate landings",
            Self::IronGate => "100% merge-gate pass rate across 5+ attempts",
            Self::CrowdFavorite => "Received 3+ kudos reactions from teammates or the human",
        }
    }
}

/// Receipt- and reaction-backed pride summary for one quark.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct QuarkPrideSummary {
    pub landed_commits: u64,
    pub gate_attempts: u64,
    pub gate_passes: u64,
    pub green_streak: u64,
    pub best_green_streak: u64,
    pub kudos_received: usize,
    pub achievements: Vec<QuarkAchievement>,
}

impl QuarkPrideSummary {
    /// Fold a single receipt [`GateVerdict`] into receipt/streak counters.
    pub fn apply_verdict(&mut self, verdict: &GateVerdict) {
        match verdict {
            GateVerdict::Passed => {
                self.landed_commits = self.landed_commits.saturating_add(1);
                self.gate_attempts = self.gate_attempts.saturating_add(1);
                self.gate_passes = self.gate_passes.saturating_add(1);
                self.green_streak = self.green_streak.saturating_add(1);
                self.best_green_streak = self.best_green_streak.max(self.green_streak);
            }
            GateVerdict::Red | GateVerdict::Rejected { .. } | GateVerdict::Conflicted => {
                self.gate_attempts = self.gate_attempts.saturating_add(1);
                self.green_streak = 0;
            }
            GateVerdict::NoCommits
            | GateVerdict::AlreadyOnBase
            | GateVerdict::Skipped
            | GateVerdict::Other(_) => {}
        }
    }

    /// Recompute [`Self::achievements`] from the current counters.
    pub fn refresh_achievements(&mut self) {
        self.achievements = compute_quark_achievements(
            self.landed_commits,
            self.gate_attempts,
            self.gate_passes,
            self.best_green_streak,
            self.kudos_received,
        );
    }
}

fn actor_id(actor: &Actor) -> &str {
    match actor {
        Actor::Human => "human",
        Actor::Gluon => "gluon",
        Actor::Quark(q) => q.as_str(),
    }
}

/// Fold append-only `Kind::Reaction` events into active [`ReactionChip`]s keyed by
/// target event ULID.
///
/// Repeating the same `(target, actor, emoji)` toggles that actor's reaction by parity
/// (odd count = active, even count = toggled off). Chips preserve the first-seen order
/// of each emoji per target, and emojis whose active actor list drops to zero are omitted.
pub fn fold_reactions(events: &[Event]) -> HashMap<Ulid, Vec<ReactionChip>> {
    // Per target: (first-seen emoji order, emoji -> active actors in order).
    let mut per_target: HashMap<Ulid, (Vec<String>, HashMap<String, Vec<String>>)> =
        HashMap::new();

    for ev in events {
        let Kind::Reaction { target, emoji } = &ev.kind else {
            continue;
        };
        let Some(clean_emoji) = sanitize_reaction_emoji(emoji) else {
            continue;
        };
        let actor = actor_id(&ev.from);
        let (order, by_emoji) = per_target.entry(*target).or_default();
        if !order.iter().any(|e| e == &clean_emoji) {
            order.push(clean_emoji.clone());
        }
        let actors = by_emoji.entry(clean_emoji).or_default();
        if let Some(pos) = actors.iter().position(|a| a == actor) {
            actors.remove(pos);
        } else {
            actors.push(actor.to_string());
        }
    }

    let mut out = HashMap::new();
    for (target, (order, mut by_emoji)) in per_target {
        let mut chips = Vec::new();
        for emoji in order {
            if let Some(actors) = by_emoji.remove(&emoji) {
                if actors.is_empty() {
                    continue;
                }
                let human_reacted = actors.iter().any(|a| a == "human");
                let count = actors.len();
                chips.push(ReactionChip {
                    emoji,
                    count,
                    actors,
                    human_reacted,
                });
            }
        }
        if !chips.is_empty() {
            out.insert(target, chips);
        }
    }
    out
}

/// Human-readable tooltip for one reaction pill, resolving raw actor IDs via `resolve_name`.
pub fn format_reaction_tooltip<F>(chip: &ReactionChip, mut resolve_name: F) -> String
where
    F: FnMut(&str) -> String,
{
    let names: Vec<String> = chip
        .actors
        .iter()
        .map(|actor| {
            let resolved = resolve_name(actor);
            let clean = resolved.trim().trim_start_matches('@');
            if clean.is_empty() {
                actor.clone()
            } else {
                clean.to_string()
            }
        })
        .collect();
    let action = if chip.human_reacted {
        "click to remove"
    } else {
        "click to react"
    };
    format!("{} {} · {action}", chip.emoji, names.join(", "))
}

/// Format active reactions on a single field message as a compact inline suffix
/// (e.g. `[reactions: 🔥×2, ✨×1]`) for prompt projections. Returns `None` when empty.
pub fn format_inline_reactions(chips: &[ReactionChip]) -> Option<String> {
    if chips.is_empty() {
        return None;
    }
    let parts: Vec<String> = chips
        .iter()
        .take(6)
        .map(|c| format!("{}×{}", c.emoji, c.count))
        .collect();
    Some(format!("[reactions: {}]", parts.join(", ")))
}

/// Count active non-self kudos reactions received on each quark's messages.
pub fn kudos_received_by_quark(events: &[Event]) -> HashMap<String, usize> {
    let mut message_authors: HashMap<Ulid, &str> = HashMap::new();
    for ev in events {
        if let (Actor::Quark(q), Kind::Message { .. }) = (&ev.from, &ev.kind) {
            message_authors.insert(ev.id, q.as_str());
        }
    }
    let folded = fold_reactions(events);
    let mut kudos: HashMap<String, usize> = HashMap::new();
    for (target_id, chips) in folded {
        let Some(&author) = message_authors.get(&target_id) else {
            continue;
        };
        let non_self: usize = chips
            .iter()
            .flat_map(|c| c.actors.iter())
            .filter(|actor| actor.as_str() != author)
            .count();
        if non_self > 0 {
            *kudos.entry(author.to_string()).or_insert(0) += non_self;
        }
    }
    kudos
}

/// Derive earned [`QuarkAchievement`] badges from receipt and kudos counters.
pub fn compute_quark_achievements(
    landed_commits: u64,
    gate_attempts: u64,
    gate_passes: u64,
    best_green_streak: u64,
    kudos_received: usize,
) -> Vec<QuarkAchievement> {
    let mut badges = Vec::new();
    if landed_commits >= 1 {
        badges.push(QuarkAchievement::FirstLand);
    }
    if best_green_streak >= 3 {
        badges.push(QuarkAchievement::HotStreak);
    }
    if gate_attempts >= 5 && gate_passes == gate_attempts {
        badges.push(QuarkAchievement::IronGate);
    }
    if kudos_received >= 3 {
        badges.push(QuarkAchievement::CrowdFavorite);
    }
    badges
}

/// Compute per-quark receipt streaks, kudos received, and earned achievements across `events`.
pub fn compute_quark_pride_map(events: &[Event]) -> HashMap<String, QuarkPrideSummary> {
    let mut map: HashMap<String, QuarkPrideSummary> = HashMap::new();
    for ev in events {
        if let (Actor::Quark(q), Some(receipt)) = (&ev.from, ev.receipt.as_ref()) {
            map.entry(q.as_str().to_string())
                .or_default()
                .apply_verdict(&receipt.gate);
        }
    }
    for (quark_id, kudos) in kudos_received_by_quark(events) {
        map.entry(quark_id).or_default().kudos_received = kudos;
    }
    for summary in map.values_mut() {
        summary.refresh_achievements();
    }
    map
}

/// Format a compact, bounded `# Swarm Pulse` prompt block surfacing this quark's own
/// streak/kudos/badges/motto and active peer moods/mottos. Returns `None` when empty so
/// prompts incur zero token cost when no pride/vibe metadata is active.
///
/// `peer_vibes` entries are `(display_name, mood, motto)`.
pub fn format_swarm_pulse_prompt(
    self_motto: Option<&str>,
    pride: Option<&QuarkPrideSummary>,
    peer_vibes: &[(String, Option<String>, Option<String>)],
) -> Option<String> {
    let mut lines: Vec<String> = Vec::new();

    let mut own_parts: Vec<String> = Vec::new();
    if let Some(p) = pride {
        if p.landed_commits > 0 {
            own_parts.push(format!("{} landed", p.landed_commits));
        }
        if p.green_streak > 0 {
            own_parts.push(format!("🔥 {} streak", p.green_streak));
        }
        if p.kudos_received > 0 {
            own_parts.push(format!("✨ {} kudos", p.kudos_received));
        }
        if !p.achievements.is_empty() {
            let badges: Vec<String> = p
                .achievements
                .iter()
                .map(|b| format!("{} {}", b.icon(), b.label()))
                .collect();
            own_parts.push(format!("badges: {}", badges.join(", ")));
        }
    }
    if let Some(motto) = self_motto.map(str::trim).filter(|m| !m.is_empty()) {
        own_parts.push(format!("motto: \"{motto}\""));
    }
    if !own_parts.is_empty() {
        lines.push(format!("- **Your pulse**: {}", own_parts.join(" · ")));
    }

    let peer_parts: Vec<String> = peer_vibes
        .iter()
        .filter_map(|(name, mood, motto)| {
            let mut details = Vec::new();
            if let Some(m) = mood.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                details.push(format!("mood: {m}"));
            }
            if let Some(mt) = motto.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                details.push(format!("\"{mt}\""));
            }
            if details.is_empty() {
                None
            } else {
                Some(format!("@{name} ({})", details.join(", ")))
            }
        })
        .take(6)
        .collect();
    if !peer_parts.is_empty() {
        lines.push(format!("- **Peer vibes**: {}", peer_parts.join(" · ")));
    }

    if lines.is_empty() {
        None
    } else {
        Some(format!("# Swarm Pulse\n{}", lines.join("\n")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{QuarkId, WorkerReceipt};

    fn react(from: Actor, target: Ulid, emoji: &str) -> Event {
        Event::new(
            from,
            None,
            Kind::Reaction {
                target,
                emoji: emoji.to_string(),
            },
        )
    }

    fn quark_msg(id: &str, body: &str, gate: Option<GateVerdict>) -> Event {
        let mut ev = Event::new(
            Actor::Quark(QuarkId::new(id)),
            None,
            Kind::Message {
                body: body.to_string(),
            },
        );
        if let Some(g) = gate {
            ev = ev.with_receipt(WorkerReceipt {
                branch: format!("quark/{id}/test"),
                head: Some("deadbeef".to_string()),
                files: vec!["src/lib.rs".to_string()],
                extra_files: 0,
                gate: g,
                gate_secs: Some(1.0),
            });
        }
        ev
    }

    #[test]
    fn fold_reactions_toggle_parity_and_order() {
        let msg = Event::new(Actor::Human, None, Kind::Message { body: "hi".into() });
        let target = msg.id;
        let chips = fold_reactions(&[
            msg.clone(),
            react(Actor::Human, target, "🔥"),
            react(Actor::Quark(QuarkId::new("a")), target, "✨"),
            react(Actor::Quark(QuarkId::new("a")), target, "🔥"),
            react(Actor::Human, target, "🔥"), // toggles off human's 🔥
        ]);
        let list = chips.get(&target).unwrap();
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].emoji, "🔥");
        assert_eq!(list[0].count, 1);
        assert!(!list[0].human_reacted);
        assert_eq!(list[1].emoji, "✨");
        assert_eq!(list[1].count, 1);
    }

    #[test]
    fn format_inline_reactions_handles_empty_and_active() {
        assert_eq!(format_inline_reactions(&[]), None);
        let chips = vec![
            ReactionChip {
                emoji: "🔥".into(),
                count: 2,
                actors: vec!["human".into(), "a".into()],
                human_reacted: true,
            },
            ReactionChip {
                emoji: "✨".into(),
                count: 1,
                actors: vec!["b".into()],
                human_reacted: false,
            },
        ];
        assert_eq!(
            format_inline_reactions(&chips).as_deref(),
            Some("[reactions: 🔥×2, ✨×1]")
        );
    }

    #[test]
    fn kudos_received_excludes_self_and_toggled_off_reactions() {
        let m1 = quark_msg("cli-agy", "landed", Some(GateVerdict::Passed));
        let m2 = quark_msg("acp-agy", "reviewed", None);
        let events = vec![
            m1.clone(),
            m2.clone(),
            react(Actor::Human, m1.id, "🔥"),
            react(Actor::Quark(QuarkId::new("acp-agy")), m1.id, "✨"),
            react(Actor::Quark(QuarkId::new("cli-agy")), m1.id, "🎯"), // self-reaction ignored
            react(Actor::Human, m2.id, "❤️"),
            react(Actor::Human, m2.id, "❤️"), // toggled off
        ];
        let kudos = kudos_received_by_quark(&events);
        assert_eq!(kudos.get("cli-agy").copied(), Some(2));
        assert_eq!(kudos.get("acp-agy"), None);
    }

    #[test]
    fn compute_quark_pride_map_and_achievements_track_streaks_and_kudos() {
        let mut events = Vec::new();
        let mut target_ids = Vec::new();
        for i in 0..5 {
            let m = quark_msg("cli-agy", &format!("land {i}"), Some(GateVerdict::Passed));
            target_ids.push(m.id);
            events.push(m);
        }
        // Non-commit turn preserves streak.
        events.push(quark_msg("cli-agy", "research", Some(GateVerdict::NoCommits)));
        // 3 non-self kudos earn CrowdFavorite.
        events.push(react(Actor::Human, target_ids[0], "🔥"));
        events.push(react(Actor::Human, target_ids[1], "✨"));
        events.push(react(Actor::Quark(QuarkId::new("acp-agy")), target_ids[2], "🎯"));

        let pride = compute_quark_pride_map(&events);
        let agy = pride.get("cli-agy").unwrap();
        assert_eq!(agy.landed_commits, 5);
        assert_eq!(agy.gate_attempts, 5);
        assert_eq!(agy.gate_passes, 5);
        assert_eq!(agy.green_streak, 5);
        assert_eq!(agy.best_green_streak, 5);
        assert_eq!(agy.kudos_received, 3);
        assert_eq!(
            agy.achievements,
            vec![
                QuarkAchievement::FirstLand,
                QuarkAchievement::HotStreak,
                QuarkAchievement::IronGate,
                QuarkAchievement::CrowdFavorite,
            ]
        );
    }

    #[test]
    fn format_swarm_pulse_prompt_omits_when_empty_and_formats_compactly() {
        assert_eq!(format_swarm_pulse_prompt(None, None, &[]), None);
        let mut pride = QuarkPrideSummary {
            landed_commits: 3,
            gate_attempts: 3,
            gate_passes: 3,
            green_streak: 3,
            best_green_streak: 3,
            kudos_received: 2,
            achievements: vec![],
        };
        pride.refresh_achievements();
        let rendered = format_swarm_pulse_prompt(
            Some("Ship clean diffs"),
            Some(&pride),
            &[("Antigravity".into(), Some("focused".into()), None)],
        )
        .unwrap();
        assert!(rendered.starts_with("# Swarm Pulse\n"));
        assert!(rendered.contains("3 landed"));
        assert!(rendered.contains("🔥 3 streak"));
        assert!(rendered.contains("✨ 2 kudos"));
        assert!(rendered.contains("🚀 First Land, 🔥 Hot Streak"));
        assert!(rendered.contains("motto: \"Ship clean diffs\""));
        assert!(rendered.contains("@Antigravity (mood: focused)"));
    }
}
