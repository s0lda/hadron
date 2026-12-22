//! Pure append-only fold of [`Kind::Reaction`] events into compact per-message
//! reaction chips. No GPUI and no disk I/O so this runs in both GUI and headless builds.

use std::collections::HashMap;

use hadron_lattice::{sanitize_reaction_emoji, Actor, Event, Kind, Ulid};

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

#[cfg(test)]
mod tests {
    use super::*;
    use hadron_lattice::QuarkId;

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

    #[test]
    fn parity_toggle_activates_deactivates_and_reactivates_per_actor_emoji() {
        let msg = Event::new(Actor::Human, None, Kind::Message { body: "ship it".into() });
        let target = msg.id;

        // 1st click: active
        let chips = fold_reactions(&[msg.clone(), react(Actor::Human, target, "🔥")]);
        assert_eq!(
            chips.get(&target),
            Some(&vec![ReactionChip {
                emoji: "🔥".into(),
                count: 1,
                actors: vec!["human".into()],
                human_reacted: true,
            }])
        );

        // 2nd click: toggled off -> target omitted cleanly
        let chips = fold_reactions(&[
            msg.clone(),
            react(Actor::Human, target, "🔥"),
            react(Actor::Human, target, "🔥"),
        ]);
        assert!(!chips.contains_key(&target));

        // 3rd click: active again
        let chips = fold_reactions(&[
            msg,
            react(Actor::Human, target, "🔥"),
            react(Actor::Human, target, "🔥"),
            react(Actor::Human, target, "🔥"),
        ]);
        assert_eq!(chips.get(&target).map(|v| v[0].count), Some(1));
        assert_eq!(chips.get(&target).map(|v| v[0].human_reacted), Some(true));
    }

    #[test]
    fn aggregates_multiple_actors_and_preserves_first_seen_emoji_order() {
        let msg = Event::new(
            Actor::Quark(QuarkId::new("agy")),
            None,
            Kind::Message { body: "merged".into() },
        );
        let target = msg.id;
        let events = vec![
            msg,
            react(Actor::Quark(QuarkId::new("agy")), target, "🎯"),
            react(Actor::Human, target, "✨"),
            react(Actor::Human, target, "🎯"),
            react(Actor::Quark(QuarkId::new("opus")), target, "✨"),
            // agy toggles off 🎯; human stays active on 🎯
            react(Actor::Quark(QuarkId::new("agy")), target, "🎯"),
        ];

        let folded = fold_reactions(&events);
        let chips = folded.get(&target).expect("target chips");
        assert_eq!(chips.len(), 2);
        assert_eq!(chips[0].emoji, "🎯");
        assert_eq!(chips[0].count, 1);
        assert_eq!(chips[0].actors, vec!["human"]);
        assert!(chips[0].human_reacted);

        assert_eq!(chips[1].emoji, "✨");
        assert_eq!(chips[1].count, 2);
        assert_eq!(chips[1].actors, vec!["human", "opus"]);
        assert!(chips[1].human_reacted);
    }

    #[test]
    fn skips_invalid_empty_or_control_emojis() {
        let msg = Event::new(Actor::Human, None, Kind::Message { body: "hi".into() });
        let target = msg.id;
        let events = vec![
            msg,
            react(Actor::Human, target, "   "),
            react(Actor::Human, target, "bad\nemoji"),
            react(Actor::Quark(QuarkId::new("agy")), target, "🙌"),
        ];
        let folded = fold_reactions(&events);
        let chips = folded.get(&target).expect("only valid reaction kept");
        assert_eq!(chips.len(), 1);
        assert_eq!(chips[0].emoji, "🙌");
        assert!(!chips[0].human_reacted);
    }

    #[test]
    fn format_reaction_tooltip_lists_resolved_names_and_action_hint() {
        let chip = ReactionChip {
            emoji: "✨".into(),
            count: 2,
            actors: vec!["human".into(), "cli-agy".into()],
            human_reacted: true,
        };
        let tip = format_reaction_tooltip(&chip, |id| match id {
            "human" => "Jake".into(),
            "cli-agy" => "@Agy".into(),
            other => other.into(),
        });
        assert_eq!(tip, "✨ Jake, Agy · click to remove");

        let other_chip = ReactionChip {
            emoji: "🎯".into(),
            count: 1,
            actors: vec!["cli-agy".into()],
            human_reacted: false,
        };
        let tip2 = format_reaction_tooltip(&other_chip, |_| "@Agy".into());
        assert_eq!(tip2, "🎯 Agy · click to react");
    }
}
