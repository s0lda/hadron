use std::collections::HashSet;
use std::path::PathBuf;

use hadron_lattice::{
    Actor, EnergyState, Event, Flavor, Kind, Projection, QuarkId,
};

use crate::router::{human_mentions, next_pending, parse_all_addressees};
use crate::skills;

use super::*;
use super::nucleus::{
    bounded_window, build_invariants_for_task, filter_nucleus_digest_for_task, nucleus_index_path,
    nucleus_notes_dir, read_nucleus_index_with_fallback, FIELD_WINDOW_BUDGET_BYTES,
};

/// Owned result of [`super::Engine::turn_facts`]; borrow it as a
/// [`skills::TurnPosture`] with [`TurnFacts::posture`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct TurnFacts {
    pub(super) from_human_directly: bool,
    pub(super) explicit_skill: Option<String>,
    pub(super) broadcast_fan_in: bool,
    pub(super) from_worker_reply: bool,
}

impl TurnFacts {
    pub(super) fn posture(&self) -> skills::TurnPosture<'_> {
        skills::TurnPosture {
            from_human_directly: self.from_human_directly,
            explicit_skill: self.explicit_skill.as_deref(),
            broadcast_fan_in: self.broadcast_fan_in,
            from_worker_reply: self.from_worker_reply,
        }
    }
}

impl super::Engine {
    /// Whether `id` holds the orchestrator seat — the SSOT this module uses
    /// everywhere a permission-gate call site needs to know (worker clamping,
    /// deny-absolute is unaffected by this, and the No-Human-Mode auto-scheduler
    /// below all key off the same lookup rather than re-deriving it).
    pub(super) fn is_orchestrator(&self, id: &QuarkId) -> bool {
        self.roster.iter().any(|c| &c.id == id && c.flavor == Flavor::Orchestrator)
    }

    /// The seat holding the orchestrator role, if any — reuses the exact
    /// `Flavor::Orchestrator` lookup `human_addressees` already relies on.
    pub(super) fn orchestrator_id(&self) -> Option<QuarkId> {
        self.roster.iter().find(|c| c.flavor == Flavor::Orchestrator).map(|c| c.id.clone())
    }

    /// Whether a finished turn's reply ENDS `target`'s assignment — the signal the merge
    /// gate keys on (`engine/turn.rs`). Complete = handed back to the human (`addressee`
    /// `None`) OR a worker reporting up to the orchestrator. A worker handing to a peer,
    /// or the orchestrator dispatching down to a worker, is a mid-chain hand-off: NOT
    /// complete, so the branch stays open. Before this, the gate fired only on the
    /// no-`@mention` hand-back, so a worker's `@orchestrator`-addressed completion never
    /// landed and its branch stranded every turn
    /// (`merge-gate-fires-only-on-no-mention-handback`).
    pub(super) fn assignment_complete(&self, target: &QuarkId, addressee: Option<&QuarkId>) -> bool {
        match addressee {
            None => true,
            Some(a) => !self.is_orchestrator(target) && self.orchestrator_id().as_ref() == Some(a),
        }
    }

    /// The command allow/deny lists carried on `id`'s roster card, if seated —
    /// the SSOT `decide()`'s three call sites fold into their `AllowRules`/
    /// `DenyRules` under No-Human-Mode. Mirrors `is_orchestrator`/`orchestrator_id`'s
    /// pattern of reading straight off the roster rather than re-deriving from
    /// `team.json`.
    pub(super) fn commands_for(&self, id: &QuarkId) -> Option<&hadron_lattice::SeatCommands> {
        self.roster.iter().find(|c| &c.id == id).map(|c| &c.commands)
    }

    /// Who a human message addresses: every quark it `@mentions` (anywhere, in
    /// order — the multi-dispatch case, "@opus X and @agy Y"), or, if it mentions
    /// no one, the orchestrator (default-routing, so the human can "just type").
    /// An empty result means no one can field it (e.g. no orchestrator on the
    /// roster and no valid mention).
    pub(super) fn human_addressees(&self, body: &str) -> Vec<QuarkId> {
        let preons = self.loaded_preons();
        let mut addressees = human_mentions(body, &self.roster, &preons);
        if addressees.is_empty() {
            if let Some(orch) = self.roster.iter().find(|c| c.flavor == Flavor::Orchestrator) {
                addressees.push(orch.id.clone());
            }
        }

        addressees
    }

    /// Route the human's UNADDRESSED (`to == None`) messages. The chamber writes human
    /// messages with the mentions left in the body (not stripped into `to`), so one
    /// message can name several quarks, and it fans out *in parallel*: every addressee
    /// that hasn't answered yet is returned, each handed its message, and the dispatch
    /// loop excites them all at once. Addressed messages and quark hand-offs are
    /// `next_pending`'s job. An empty result means every pending message is served.
    ///
    /// **Every unserved message, not just the newest.** The old version looked only at
    /// the single latest human message (`rposition`). So a human who fired "@Claude do X"
    /// and then, before Claude was even dispatched, typed anything else — a "@Claude ?"
    /// follow-up, or a "@orchestrator ..." aside — saw the "@Claude" request silently
    /// abandoned: the newer message became "the latest" and the older one was never
    /// looked at again. Claude answered nothing while the orchestrator churned. Now each
    /// quark is dispatched for its MOST RECENT unserved mention.
    ///
    /// Walking newest-first with a per-quark `seen` set gives each quark exactly one
    /// target (its latest mention) and lets `has_answered` suppress anything already
    /// handled or in flight: "answered" means the quark authored *any* event since the
    /// message — including the `Status{Excited}` appended before a turn, and the
    /// `Status{Blocked}` a `reroute_blocked` leaves behind — so a dispatched, in-flight,
    /// or un-dispatchable quark is not re-selected. The walk stops once every seat is
    /// accounted for, because an older message can add no addressee a newer one hasn't.
    pub(super) fn unaddressed_message_targets(&self, events: &[Event]) -> Vec<(QuarkId, HumanTask)> {
        let mut out: Vec<(QuarkId, HumanTask)> = Vec::new();
        let mut seen: HashSet<QuarkId> = HashSet::new();
        let preons = self.loaded_preons();
        let latest_human = self.latest_unaddressed_human(events);
        for idx in (0..events.len()).rev() {
            if seen.len() >= self.roster.len() {
                break; // every seat already has its most-recent status; older msgs add none
            }
            let e = &events[idx];
            let Kind::Message { body } = &e.kind else { continue };
            if e.to.is_some() {
                continue; // only unaddressed messages
            }
            let msg_id = e.id;
            let addressees = match &e.from {
                Actor::Human => self.human_addressees(body),
                Actor::Quark(sender) => {
                    parse_all_addressees(body, &self.roster, Some(sender), &preons)
                }
                Actor::Gluon => {
                    parse_all_addressees(body, &self.roster, None, &preons)
                }
            };
            for addressee in addressees {
                // A newer message already claimed this quark → this older mention is stale.
                if !seen.insert(addressee.clone()) {
                    continue;
                }
                if !Self::has_answered(&events[idx + 1..], &addressee, msg_id)
                    && !self.answered_broadcast_via_fan_in(events, idx, &addressee)
                    && !Self::answered_via_coalesced_assign(events, idx, &addressee)
                {
                    // Mentions decide WHO; the human's latest mention-less message
                    // decides WHAT — but it is APPENDED, never substituted. Only a
                    // human naming message is extended at all: a quark→quark
                    // delegation carries instructions the human's last line knows
                    // nothing about.
                    //
                    // For the orchestrator, coalesce ALL unanswered `to: None` human
                    // messages addressed to it in chronological order so rapid-fire
                    // follow-ups (with or without `@mention`) are never dropped.
                    let task = if e.from == Actor::Human && self.is_orchestrator(&addressee) {
                        let pending_human = self.unanswered_human_messages_for(events, &addressee);
                        if pending_human.len() > 1 {
                            pending_human
                                .into_iter()
                                .filter_map(|(_, ev)| match &ev.kind {
                                    Kind::Message { body } => Some(body.as_str()),
                                    _ => None,
                                })
                                .collect::<Vec<_>>()
                                .join("\n\n---\n\n")
                        } else {
                            match latest_human {
                                Some((newest_idx, newest_body)) if newest_idx > idx => {
                                    format!("{body}\n\n{newest_body}")
                                }
                                _ => body.clone(),
                            }
                        }
                    } else {
                        match (&e.from, latest_human) {
                            (Actor::Human, Some((newest_idx, newest_body))) if newest_idx > idx => {
                                format!("{body}\n\n{newest_body}")
                            }
                            _ => body.clone(),
                        }
                    };
                    out.push((addressee, HumanTask { task }));
                }
            }
        }
        out
    }

    /// The newest `to: None` human `Message` that **names nobody**, as `(index, body)`.
    ///
    /// This is the "what" half of the dispatch rule. A human who names the seats they
    /// want in one message and then types the actual ask in the next used to have that
    /// ask reach only the orchestrator — default-routing claims a mention-less message —
    /// while every named worker was dispatched on the older naming message. Newest-first
    /// with a per-quark `seen` set is what makes that happen, and it is otherwise right,
    /// so the fix keeps WHO the walk resolves and replaces WHAT it hands over.
    ///
    /// **Mention-less is the whole condition, and it is not a body-shape heuristic.** A
    /// message that names seats is the human steering *those* seats: `"@agy do Y"` then
    /// `"@claude do Z"` must still fan out as two distinct tasks, and substituting the
    /// newer body would hand agy an instruction addressed to claude. A mention-less
    /// message names no one, so it is the human's latest word to the conversation as a
    /// whole — the only kind that can stand in for someone else's task.
    ///
    /// **The newer body is appended, not substituted** — the caller concatenates, and
    /// that is what makes the human's caveat ("`@mention prompt` sends as we do now")
    /// literally true. Substituting looks right for a correction (`"@sonnet fix the
    /// router"` → `"actually do the README first"`) and destroys the instruction for the
    /// far commoner aside (`"@sonnet fix the router"` → `"thanks"`), and no heuristic
    /// tells the two apart. Appending is right for both, and it is the same silent-drop
    /// family as [`Self::has_answered`]'s own comment: the newer message must be added to
    /// the field's account of the turn, never allowed to erase an older one.
    fn latest_unaddressed_human<'a>(&self, events: &'a [Event]) -> Option<(usize, &'a str)> {
        let preons = self.loaded_preons();
        events.iter().enumerate().rev().find_map(|(idx, e)| match &e.kind {
            Kind::Message { body }
                if e.from == Actor::Human
                    && e.to.is_none()
                    && human_mentions(body, &self.roster, &preons).is_empty() =>
            {
                Some((idx, body.as_str()))
            }
            _ => None,
        })
    }

    /// Has `addressee` answered the human message `msg_id`?
    ///
    /// The obvious reading — *"has it authored anything since?"* — is **wrong the moment
    /// the human speaks while the quark is already working.** The quark finishes the turn
    /// it was on, its reply lands after the newer message, and that reply gets counted as
    /// an answer to a message it could not possibly have seen. The newer message is then
    /// dropped, silently and permanently when a user types twice in quick succession.
    ///
    /// So an event answers a message only if it **says** it does: the engine stamps
    /// `answers` with the assignment the turn was dispatched for.
    ///
    /// The `answers.is_none()` arm is not a loophole, it is the legacy reading, and it
    /// has to stay: every event written before this field existed carries `None`, and
    /// treating those as "has not answered" would re-excite a quark for every historical
    /// message in the field the next time the daemon starts. Absent is unknown, and for
    /// unknown we keep the old, order-based answer. New events are precise.
    ///
    /// **What counts as answering is [`is_turn_completion`]** — a reply or a terminal
    /// status, NOT the `Excited` "I started" the engine writes at dispatch. That status
    /// carries no `answers` stamp, so before the shared predicate it hit the legacy arm
    /// and stranded a quark whose turn was interrupted after it went Excited. `next_pending`
    /// already used this reading; sharing it is what keeps the two from disagreeing.
    fn has_answered(after: &[Event], addressee: &QuarkId, msg_id: ulid::Ulid) -> bool {
        crate::router::has_answered(after, addressee, msg_id)
    }

    /// True when the `to: None` message at `events[idx]` was already absorbed into a
    /// coalesced `Kind::Assign` dispatch for `addressee` (`Assign` appended after
    /// `events[idx]`) that `addressee` subsequently completed.
    fn answered_via_coalesced_assign(events: &[Event], idx: usize, addressee: &QuarkId) -> bool {
        let after = &events[idx + 1..];
        after.iter().enumerate().any(|(a_idx, assign)| {
            assign.from == Actor::Gluon
                && assign.to.as_ref() == Some(addressee)
                && matches!(assign.kind, Kind::Assign { .. })
                && assign.answers.is_some_and(|asgn| {
                    crate::router::has_answered(&after[a_idx + 1..], addressee, asgn)
                })
        })
    }

    /// Unanswered unaddressed (`to: None`) human `Message` events routed to `target`,
    /// returned in chronological `(event_index, &Event)` order.
    ///
    /// Excludes `@team` broadcasts that already have worker fan-in replies in `events`
    /// so merging human follow-ups with queued worker replies does not inject the parent
    /// broadcast back as a direct human prompt (which would mask `broadcast_fan_in`).
    fn unanswered_human_messages_for<'a>(
        &self,
        events: &'a [Event],
        target: &QuarkId,
    ) -> Vec<(usize, &'a Event)> {
        let is_orch = self.is_orchestrator(target);
        events
            .iter()
            .enumerate()
            .filter_map(|(idx, e)| {
                let Kind::Message { body } = &e.kind else {
                    return None;
                };
                if e.from != Actor::Human || e.to.is_some() {
                    return None;
                }
                if !self.human_addressees(body).contains(target) {
                    return None;
                }
                if Self::has_answered(&events[idx + 1..], target, e.id)
                    || self.answered_broadcast_via_fan_in(events, idx, target)
                    || Self::answered_via_coalesced_assign(events, idx, target)
                {
                    return None;
                }
                if is_orch
                    && crate::router::is_broadcast_turn(body)
                    && events[idx + 1..].iter().any(|r| {
                        r.answers == Some(e.id)
                            && matches!(r.kind, Kind::Message { .. })
                            && matches!(&r.from, Actor::Quark(s) if s != target)
                    })
                {
                    return None;
                }
                Some((idx, e))
            })
            .collect()
    }

    /// Unanswered unaddressed (`to: None`) `Actor::Gluon` `Message` events that explicitly
    /// mention `target` (such as scheduled tasks, panics, or legacy worker error alerts),
    /// returned in chronological `(event_index, &Event)` order.
    fn unanswered_gluon_alerts_for<'a>(
        &self,
        events: &'a [Event],
        target: &QuarkId,
    ) -> Vec<(usize, &'a Event)> {
        let preons = self.loaded_preons();
        events
            .iter()
            .enumerate()
            .filter_map(|(idx, e)| {
                let Kind::Message { body } = &e.kind else {
                    return None;
                };
                if e.from != Actor::Gluon || e.to.is_some() {
                    return None;
                }
                if !parse_all_addressees(body, &self.roster, None, &preons).contains(target) {
                    return None;
                }
                if Self::has_answered(&events[idx + 1..], target, e.id)
                    || Self::answered_via_coalesced_assign(events, idx, target)
                {
                    return None;
                }
                Some((idx, e))
            })
            .collect()
    }

    /// Has the orchestrator `addressee` already answered the human `@team` broadcast at
    /// `events[idx]` by synthesizing the workers' replies to it?
    ///
    /// Workers report with `to: Some(orchestrator)`, so the orchestrator is woken on those
    /// replies (`next_pending`) and its reply `answers` a worker's report — never the
    /// broadcast itself. Read by [`Self::has_answered`] alone, the broadcast then stayed
    /// unserved for the orchestrator and woke it a second time on the original message
    /// once the fan-in turn finished. A reply by the orchestrator to any worker message
    /// that itself answers this broadcast is an answer to the broadcast.
    fn answered_broadcast_via_fan_in(&self, events: &[Event], idx: usize, addressee: &QuarkId) -> bool {
        let broadcast = &events[idx];
        let Kind::Message { body } = &broadcast.kind else { return false };
        if broadcast.from != Actor::Human
            || !self.is_orchestrator(addressee)
            || !crate::router::is_broadcast_turn(body)
        {
            return false;
        }
        let me = Actor::Quark(addressee.clone());
        let after = &events[idx + 1..];
        let worker_replies: HashSet<ulid::Ulid> = after
            .iter()
            .filter(|r| {
                r.answers == Some(broadcast.id)
                    && matches!(r.kind, Kind::Message { .. })
                    && matches!(r.from, Actor::Quark(_))
                    && r.from != me
            })
            .map(|r| r.id)
            .collect();
        !worker_replies.is_empty()
            && after.iter().any(|o| {
                o.from == me
                    && matches!(o.kind, Kind::Message { .. })
                    && o.answers.is_some_and(|a| worker_replies.contains(&a))
            })
    }

    /// The facts about `target`'s turn, read off the field, that decide which skill it
    /// may run (see [`skills::TurnPosture`]). Shared by the projection and the dispatch
    /// gate in `run.rs`, so the skill a quark is shown and the skill its mode/deny
    /// checks are run against can never be two different answers.
    pub(super) fn turn_facts(&self, events: &[Event], target: &QuarkId, driver: Option<&Driver>) -> TurnFacts {
        let driving = driver.and_then(|d| events.iter().find(|e| e.id == d.assignment));
        let from_human_directly = driving.is_some_and(|e| e.from == Actor::Human);
        let from_worker_reply = self.is_orchestrator(target)
            && driving.is_some_and(|e| matches!(&e.from, Actor::Quark(sender) if sender != target));
        // A worker's reply to a human `@team` broadcast, driving the orchestrator.
        let parent_broadcast = driving
            .filter(|_| self.is_orchestrator(target))
            .filter(|e| matches!(e.from, Actor::Quark(_)))
            .and_then(|e| e.answers)
            .and_then(|p| events.iter().find(|e| e.id == p))
            .filter(|p| {
                p.from == Actor::Human
                    && matches!(&p.kind, Kind::Message { body } if crate::router::is_broadcast_turn(body))
            });
        TurnFacts {
            from_human_directly,
            explicit_skill: driving
                .and_then(|e| e.skill.clone())
                .or_else(|| parent_broadcast.and_then(|p| p.skill.clone())),
            broadcast_fan_in: parent_broadcast.is_some(),
            from_worker_reply,
        }
    }

    /// Whether a genuinely new `Message` addressed to or mentioning `target` has
    /// landed in `events[since_len..]` — Task 4's answer to "is this in-flight turn
    /// still just running, or does something new want this seat's attention?"
    ///
    /// **Why not just re-check `pending_targets`.** A turn's own dispatch record
    /// (`Kind::Assign`, `to: Some(target)`) is itself unanswered for as long as the
    /// turn runs — that is what makes `next_pending` correctly keep calling the seat
    /// "pending" every single pass, and a plain `in_flight` skip has always absorbed
    /// that as a no-op. Reusing `pending_targets`'s resolution for the cancel
    /// decision would treat that same self-reference as "someone wants to interrupt
    /// this," firing a cancel on every poll tick of every turn, forever.
    ///
    /// `Kind::Message` only, not `is_turn_request`'s full set: `Assign` and
    /// `PermissionGrant` are dispatch machinery the engine writes about a turn
    /// already running, never a fresh human or peer ask. Excludes the target's own
    /// messages (a quark does not interrupt itself) and, for an addressed event,
    /// requires `to == target` exactly — an event addressed elsewhere is not this
    /// seat's business even if its body happens to name it.
    pub(super) fn message_arrived_since(&self, events: &[Event], target: &QuarkId, since_len: usize) -> bool {
        let preons = self.loaded_preons();
        events.get(since_len..).unwrap_or_default().iter().any(|e| {
            let Kind::Message { body } = &e.kind else { return false };
            if e.from == Actor::Quark(target.clone()) {
                return false;
            }
            if let Some(to) = &e.to {
                return to == target;
            }
            match &e.from {
                Actor::Human => self.human_addressees(body).contains(target),
                Actor::Quark(sender) => {
                    parse_all_addressees(body, &self.roster, Some(sender), &preons).contains(target)
                }
                Actor::Gluon => parse_all_addressees(body, &self.roster, None, &preons).contains(target),
            }
        })
    }

    /// True when a **human** `Message` addressed to `target` arrived after `since_len`.
    /// Used by orchestrator fan-in batching so human messages ALWAYS interrupt immediately,
    /// while intermediate worker replies wait for sibling workers in flight to settle.
    pub(super) fn human_message_arrived_since(
        &self,
        events: &[Event],
        target: &QuarkId,
        since_len: usize,
    ) -> bool {
        events.get(since_len..).unwrap_or_default().iter().any(|e| {
            if e.from != Actor::Human {
                return false;
            }
            let Kind::Message { body } = &e.kind else {
                return false;
            };
            if let Some(to) = &e.to {
                return to == target;
            }
            self.human_addressees(body).contains(target)
        })
    }

    /// True when a worker `Message` asking a question or escalating for a decision
    /// (with no landed/committed files) arrived for `target` after `since_len`.
    /// Prevents worker escalations from starving behind slow sibling workers in `defer_interrupt`.
    pub(super) fn worker_escalation_arrived_since(
        &self,
        events: &[Event],
        target: &QuarkId,
        since_len: usize,
    ) -> bool {
        if !self.is_orchestrator(target) {
            return false;
        }
        let preons = self.loaded_preons();
        events.get(since_len..).unwrap_or_default().iter().any(|e| {
            if !super::run::is_worker_escalation_or_question(e, target) {
                return false;
            }
            if let Some(to) = &e.to {
                return to == target;
            }
            if let Kind::Message { body } = &e.kind {
                if let Actor::Quark(sender) = &e.from {
                    return parse_all_addressees(body, &self.roster, Some(sender), &preons)
                        .contains(target);
                }
            }
            false
        })
    }

    /// Everyone the field is currently waiting on, in dispatch order: the explicit
    /// addressee / hand-off first (`next_pending`), then every unserved addressee of
    /// the latest unaddressed human message. The `String` is the `fallback_task` —
    /// the human message body, carried along because it is `to: None` and so cannot
    /// be found by the `to == target` trigger-finder.
    pub(super) fn pending_targets(&self, events: &[Event]) -> Vec<(QuarkId, Option<HumanTask>)> {
        let mut targets: Vec<(QuarkId, Option<HumanTask>)> = Vec::new();
        if let Some(q) = next_pending(events) {
            targets.push((q, None));
        }
        for (q, task) in self.unaddressed_message_targets(events) {
            if !targets.iter().any(|(id, _)| id == &q) {
                targets.push((q, Some(task)));
            }
        }
        targets
    }

    /// Which lane a dispatch to `target` belongs on (Task 6, Step 5). A seat with
    /// no chat lane — every non-orchestrator seat, and an orchestrator seat that
    /// has not been given one via [`Engine::seat_chat_lane`] — always resolves to
    /// `Work`, which is what keeps this a no-op for every seat outside Task 6's
    /// scope. For a seat that HAS a chat lane, a message whose driving event is
    /// human-authored routes to `Chat`; everything else (a quark hand-off, a
    /// worker's report) routes to `Work`.
    pub(super) fn lane_for(&self, events: &[Event], target: &QuarkId, driver: Option<&Driver>) -> Lane {
        let has_chat_lane = self.quarks.get(target).is_some_and(|lanes| lanes.chat.is_some());
        if !has_chat_lane {
            return Lane::Work;
        }
        let from_human = driver
            .and_then(|d| events.iter().find(|e| e.id == d.assignment))
            .is_some_and(|e| e.from == Actor::Human);
        if from_human { Lane::Chat } else { Lane::Work }
    }

    /// The event that drives this turn — the *assignment*. Its `Ulid` names the
    /// quark's branch, so every turn of one assignment (including a turn resumed
    /// after a permission pause) resolves the **same** ULID and lands back in the
    /// same worktree on the same branch. A resumed quark that cut a fresh branch
    /// would orphan the uncommitted work it paused with; that is the exact inverse
    /// of the intent, and this function is what prevents it.
    ///
    /// The resolution order is the one `projection_for` has always used, now with
    /// the driving event's identity kept instead of thrown away. `None` = no
    /// task-bearing driver at all.
    fn undispatched_addressed_messages(
        events: &[Event],
        target: &QuarkId,
        unanswered_triggers: &[(usize, &Event)],
    ) -> Vec<(usize, String)> {
        unanswered_triggers
            .iter()
            .filter_map(|&(idx, e)| match &e.kind {
                Kind::Message { body } => {
                    let already_dispatched = events.iter().any(|a| {
                        a.to.as_ref() == Some(target)
                            && matches!(a.kind, Kind::Assign { .. })
                            && a.answers == Some(e.id)
                    });
                    (!already_dispatched).then(|| {
                        (
                            idx,
                            crate::adapter::prompt::append_structured_receipt(
                                body,
                                e.receipt.as_ref(),
                            )
                            .into_owned(),
                        )
                    })
                }
                _ => None,
            })
            .collect()
    }

    fn inherited_invariants(events: &[Event], target: &QuarkId) -> Vec<String> {
        events
            .iter()
            .rev()
            .find_map(|e| match (&e.to, &e.kind) {
                (Some(to), Kind::Assign { invariants, .. }) if to == target => {
                    Some(invariants.clone())
                }
                _ => None,
            })
            .unwrap_or_default()
    }

    pub(super) fn driver_for(
        &self,
        events: &[Event],
        target: &QuarkId,
        fallback_task: Option<&str>,
    ) -> Option<Driver> {
        let is_orch = self.is_orchestrator(target);
        let unanswered_triggers: Vec<(usize, &Event)> = events
            .iter()
            .enumerate()
            .filter_map(|(idx, e)| {
                (e.to.as_ref() == Some(target)
                    && matches!(e.kind, Kind::Assign { .. } | Kind::Message { .. })
                    && !crate::router::is_request_answered(&events[idx + 1..], e, target))
                .then_some((idx, e))
            })
            .collect();

        if is_orch {
            let unanswered_human = self.unanswered_human_messages_for(events, target);
            let unanswered_gluon_alerts = self.unanswered_gluon_alerts_for(events, target);
            let undispatched_addressed =
                Self::undispatched_addressed_messages(events, target, &unanswered_triggers);

            let has_unanswered_human = !unanswered_human.is_empty();
            let has_unanswered_gluon = !unanswered_gluon_alerts.is_empty();

            if (has_unanswered_human
                && (!undispatched_addressed.is_empty()
                    || unanswered_human.len() > 1
                    || has_unanswered_gluon
                    || fallback_task.is_none()))
                || (has_unanswered_gluon
                    && (!undispatched_addressed.is_empty()
                        || unanswered_gluon_alerts.len() > 1
                        || fallback_task.is_none()))
            {
                let mut merged: Vec<(usize, String)> = undispatched_addressed;
                for &(idx, ev) in &unanswered_human {
                    if let Kind::Message { body } = &ev.kind {
                        merged.push((idx, body.clone()));
                    }
                }
                for &(idx, ev) in &unanswered_gluon_alerts {
                    if let Kind::Message { body } = &ev.kind {
                        merged.push((idx, body.clone()));
                    }
                }
                merged.sort_by_key(|(idx, _)| *idx);
                let task = merged
                    .into_iter()
                    .map(|(_, text)| text)
                    .collect::<Vec<_>>()
                    .join("\n\n---\n\n");
                let invariants = Self::inherited_invariants(events, target);
                let assignment = unanswered_human
                    .last()
                    .map(|(_, ev)| ev.id)
                    .or_else(|| {
                        unanswered_triggers
                            .last()
                            .map(|(_, ev)| Self::continued_assignment(ev).unwrap_or(ev.id))
                    })
                    .unwrap_or_else(|| {
                        unanswered_gluon_alerts
                            .last()
                            .expect("at least one human or gluon alert")
                            .1
                            .id
                    });
                return Some(Driver { assignment, task, invariants });
            }
        }

        // 1. An unaddressed human message (single- or multi-mention, or default
        //    routing): the task is that message itself — there is no `to == target`
        //    event to recover it from.
        if let Some(task) = fallback_task {
            let preons = self.loaded_preons();
            let ev = events.iter().rev().find(|e| {
                let Kind::Message { body } = &e.kind else { return false; };
                if e.to.is_some() {
                    return false;
                }
                match &e.from {
                    Actor::Human => {
                        self.human_addressees(body).contains(target)
                    }
                    Actor::Quark(sender) => {
                        parse_all_addressees(body, &self.roster, Some(sender), &preons).contains(target)
                    }
                    Actor::Gluon => {
                        parse_all_addressees(body, &self.roster, None, &preons).contains(target)
                    }
                }
            })?;
            return Some(Driver {
                assignment: ev.id,
                task: task.to_string(),
                invariants: vec![],
            });
        }

        // 2. The most recent *task-bearing* event addressed to this quark, preferring
        //    the newest unanswered one (so `driver_for` and `next_pending` never
        //    disagree on which event drives the turn) and falling back to the newest
        //    overall when resuming after a `PermissionGrant` (where the task-bearing
        //    event was paused by `Status{Waiting}`). Skip non-task events like a
        //    PermissionGrant — otherwise a resumed quark would get an empty task, and
        //    a branch named for the grant rather than the assignment.
        let unanswered_trigger = if is_orch {
            unanswered_triggers
                .iter()
                .rev()
                .find(|(_, e)| e.from == Actor::Human)
                .or_else(|| unanswered_triggers.last())
                .map(|(_, e)| *e)
        } else {
            unanswered_triggers.last().map(|(_, e)| *e)
        };
        let latest_trigger = events.iter().rev().find(|e| {
            e.to.as_ref() == Some(target)
                && matches!(e.kind, Kind::Assign { .. } | Kind::Message { .. })
        });
        if let Some(trigger) = unanswered_trigger.or(latest_trigger) {
            let assignment = Self::continued_assignment(trigger).unwrap_or(trigger.id);
            return Some(match &trigger.kind {
                Kind::Assign { task, invariants } => Driver {
                    assignment,
                    task: task.clone(),
                    invariants: invariants.clone(),
                },
                Kind::Message { body } => {
                    let invariants = Self::inherited_invariants(events, target);
                    let undispatched_messages: Vec<String> =
                        Self::undispatched_addressed_messages(events, target, &unanswered_triggers)
                            .into_iter()
                            .map(|(_, text)| text)
                            .collect();
                    let task = if undispatched_messages.len() > 1 {
                        undispatched_messages.join("\n\n---\n\n")
                    } else {
                        crate::adapter::prompt::append_structured_receipt(
                            body,
                            trigger.receipt.as_ref(),
                        )
                        .into_owned()
                    };
                    Driver { assignment, task, invariants }
                }
                _ => unreachable!("the find matched Assign | Message"),
            });
        }

        // 3. No event is addressed `to == target` — this is a quark resuming after a
        //    permission grant whose DRIVING message is an unaddressed (`to: None`)
        //    human message that named this quark in its body (a mention, or an
        //    unmentioned message the quark orchestrates). Recover the task from that
        //    message so the resumed turn isn't handed "". Resolution matches
        //    `human_message_targets` exactly, so both agree which message drives it.
        let driving = events.iter().rev().find(|e| {
            matches!(&e.kind, Kind::Message { body } if e.from == Actor::Human && self.human_addressees(body).contains(target))
        })?;
        let Kind::Message { body } = &driving.kind else {
            return None;
        };
        Some(Driver { assignment: driving.id, task: body.clone(), invariants: vec![] })
    }

    /// The assignment a Gluon-authored trigger **continues**, if it continues one.
    ///
    /// `Driver::assignment` names the quark's branch, so by default a new event
    /// addressed to a quark cuts a new branch. That is right for every task a human
    /// or a peer hands over, and WRONG for the one case the gluon itself re-drives a
    /// quark: the merge-gate hand-back (`engine/merge.rs`). There the whole point is
    /// that the quark goes back into the SAME worktree, on the SAME branch, to repair
    /// the branch that just failed to land — a fresh branch would cut it off from the
    /// commits it was asked to fix, and (worse) leave the failed branch to be re-gated
    /// by the superseded-branch check in `run.rs` on every later pass, which is the
    /// frozen-quark shape this exists to prevent.
    ///
    /// `answers` already means exactly "this event belongs to that assignment", so the
    /// hand-back stamps it and this reads it back. Restricted to [`Actor::Gluon`] on
    /// purpose: a quark→quark hand-off `Message` also carries `answers` (the SENDER's
    /// assignment, stamped in `finish_turn`), and honouring that would put the receiver
    /// on the sender's branch. No gluon-authored event carried `answers` before the
    /// hand-back, so this discriminator is unambiguous.
    fn continued_assignment(trigger: &Event) -> Option<ulid::Ulid> {
        (trigger.from == Actor::Gluon).then_some(trigger.answers).flatten()
    }

    /// Refresh roster energy from `<hadron_dir>/quota/` and build the projection
    /// handed to `target` for this turn.
    pub(super) fn build_projection(
        &mut self,
        events: &[Event],
        target: &QuarkId,
        driver: Option<&Driver>,
        git_diff: String,
        cwd: Option<PathBuf>,
    ) -> Projection {
        self.refresh_roster_energy();
        for card in &mut self.roster {
            if let Some(lanes) = self.quarks.get(&card.id) {
                if let Ok(q) = lanes.work.try_lock() {
                    card.has_forge_tools = q.has_forge_tools();
                }
            }
        }
        self.projection_for(events, target, driver, git_diff, cwd)
    }

    /// Build the projection handed to `target` for this turn, from the field as read
    /// at dispatch time and the already-resolved [`Driver`] (so the projection's task
    /// and the quark's branch name cannot disagree — they come from one event).
    ///
    /// `cwd` is where the quark works: its own worktree when worktree discipline is
    /// on, else the workspace root.
    pub(super) fn projection_for(
        &self,
        events: &[Event],
        target: &QuarkId,
        driver: Option<&Driver>,
        git_diff: String,
        cwd: Option<PathBuf>,
    ) -> Projection {
        let task_desc = driver.map(|d| d.task.clone()).unwrap_or_default();
        let requested_invariants = driver.map(|d| d.invariants.clone()).unwrap_or_default();

        // Whether the task names THIS quark specifically (by `@id`, display name, or
        // role) rather than reaching it only via a `@team` broadcast — deliberately
        // reusing `task_names_card_specifically`, the exact predicate the exclusive-seat
        // filter already relies on to exclude `@team`, rather than writing a second
        // matcher that could drift from it.
        let preons = self.loaded_preons();
        let named_specifically = self
            .roster
            .iter()
            .find(|c| &c.id == target)
            .is_some_and(|card| crate::router::task_names_card_specifically(&task_desc, card, &preons));

        // Resolved against the daemon's cwd: a *relative* field path (`.hadron/field.jsonl`,
        // exactly how the daemon is launched) used to bottom out on the empty ancestor —
        // `"".join(".hadron")` exists, so the search "succeeded" with a root of "". That
        // empty root became the CLI's `cwd`, and `current_dir("")` is ENOENT, which the
        // spawn error then blamed on the program: `failed to spawn claude`.
        let base = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
        let workspace_root = workspace_root_of(&self.field_path, &base);

        let turn_facts = self.turn_facts(events, target, driver);
        let from_human_directly = turn_facts.from_human_directly;
        let slim_turn = (from_human_directly
            && hadron_lattice::is_conversational_human_turn(&task_desc))
            || crate::router::is_broadcast_turn(&task_desc);

        let (mut invariants_text, available_invariants) =
            build_invariants_for_task(&workspace_root, &requested_invariants, &task_desc, slim_turn);

        // The skill for THIS turn, appended after the static tiers so the long,
        // byte-stable prefix (Standard Model → global → repo) keeps its prompt cache
        // and only the tail varies per task.
        //
        // The engine picks it, and the engine computes who could take the next step —
        // both on purpose. A model asked to decide whether to follow a process skips it
        // under pressure, and a model asked who is available guesses; a disabled seat
        // keeps its roster card (`disable-is-not-unseat`), so naming it as a reviewer
        // routes the work into a void. Here, "available" is checked at dispatch.
        // The always-on skill index — the "you have these procedures, invoke the right
        // one as the work crosses phases" discipline, injected every turn. This is
        // hadron's analog of the Superpowers using-superpowers bootstrap, which rides a
        // SessionStart hook that does not exist over ACP.
        //
        // The corpus is built-ins merged with whatever custom `.md` skills a human has
        // dropped in `~/.hadron/skills` (global) and `<workspace>/.hadron/skills`
        // (repo) — `load_skills` degrades to exactly `builtins()` when neither
        // directory exists, so a machine with no custom skills installed sees
        // byte-for-byte the same corpus as before this wiring landed.
        //
        // Loaded fresh per projection rather than cached on the engine: this mirrors
        // how `team.json` is already re-read every turn (see the roster live-reload),
        // keeps a skill edit picked up on the very next turn with no reload/restart
        // path to wire, and the cost is a handful of small file reads — not a hot loop.
        //
        // The global directory is `self.global_skills_dir` — injected (see
        // `with_global_skills_dir`), NOT resolved inline via `user_hadron_dir()` here.
        // Resolving it inline would make every engine test read the real `$HOME`,
        // whatever custom skills happen to be sitting in the machine's actual
        // `~/.hadron/skills` — `Engine::new` defaults this to `None` for exactly that
        // reason. The repo directory stays derived from `workspace_root`, which every
        // test already controls via its own tempdir field.
        let repo_skills_dir = workspace_root.join(".hadron").join("skills");
        let skill_corpus = skills::load_skills(self.global_skills_dir.as_deref(), Some(&repo_skills_dir));
        let card_deny_skills = self
            .roster
            .iter()
            .find(|c| &c.id == target)
            .map(|c| c.deny_skills.as_slice())
            .unwrap_or(&[]);
        let allowed_skills: Vec<skills::ResolvedSkill> = skill_corpus
            .into_iter()
            .filter(|s| !card_deny_skills.iter().any(|d| d.eq_ignore_ascii_case(&s.id)))
            .collect();
        if !slim_turn {
            invariants_text.push_str(&skills::index(&allowed_skills));
        }

        let mut active_skill = None;
        if let Some(m) = skills::select_for_turn_with_explicit(
            &task_desc,
            target,
            &self.roster,
            &allowed_skills,
            named_specifically,
            turn_facts.posture(),
        ) {
            let peers = self
                .roster
                .iter()
                .filter(|c| &c.id != target)
                .filter(|c| c.energy != EnergyState::Depleted)
                .filter(|c| self.is_enabled(&c.id))
                .filter(|c| !c.deny_skills.iter().any(|d| d.eq_ignore_ascii_case(&m.id)))
                .map(|c| {
                    QuarkId::new(crate::adapter::prompt::display_for(&self.roster, &c.id))
                })
                .collect();

            // Provenance read off DISK, not taken from the turn's word for it: this is
            // the one part of separation-of-duties the engine can actually prove.
            let plan_author = skills::plan_ref(&task_desc)
                .map(|rel| workspace_root.join(rel))
                .and_then(|path| {
                    hadron_lattice::json_store::read_bounded_utf8(
                        &path,
                        hadron_gatekeeper::nucleus_linter::MAX_NUCLEUS_LINT_DOC_BYTES,
                    )
                    .ok()
                })
                .and_then(|md| skills::plan_author(&md));

            // Hub-and-spoke: a worker with a live orchestrator reports to it and only
            // *recommends* a peer, matching the prompt's worker addressing rules.
            let report_via_orchestrator = !self.is_orchestrator(target)
                && self.orchestrator_id().is_some_and(|o| self.is_enabled(&o));

            // Every quark — resident (ACP) or one-shot (CLI) — gets the SAME shape now:
            // the always-on index above (the full menu, so it can still invoke a skill
            // this task didn't start in) plus the active skill's full body here. A
            // resident quark used to also get the whole library dumped into its
            // cache-stable prefix every turn (`skills::corpus()`, ~70-80k tokens); that
            // is gone — composition still works off the index, and the one skill this
            // turn actually needs arrives in full, same as it always has for CLI.
            active_skill = Some(skills::render(
                &m,
                target,
                &skills::Handoff { peers, plan_author, report_via_orchestrator },
                true,
            ));
        }

        // Resolve the quark's effective mode from the field before the turn:
        // real adapters translate it into the CLI's permission posture, so the
        // mode must ride along on the projection (not just gate a post-turn ask).
        // `effective_mode` degrades to `resolve_mode` byte-for-byte when
        // `no_human` is off (the default) — see `env_no_human_mode`.
        let turn_mode =
            hadron_gatekeeper::effective_mode(events, target, self.no_human, self.is_orchestrator(target));

        // Truncation must be *observable*, not just performed: a quark that cannot
        // see an earlier instruction, and is not told so, acts on a partial field
        // as confidently as on a whole one.
        let filtered_events = hadron_lattice::field_channel::filter_field_events(events, true);
        let window = bounded_window(&filtered_events, FIELD_WINDOW_BUDGET_BYTES);
        let truncated = window.len() < events.len();

        let nucleus_index_path = nucleus_index_path(&workspace_root);
        let (nucleus_index, nucleus_index_truncated) = read_nucleus_index_with_fallback(&workspace_root);

        let live_dir = hadron_lattice::live::live_dir(&self.field_path);
        let hadron_dir = hadron_lattice::hadron_dir_of(&self.field_path);
        let peer_touched_files: Vec<(String, Vec<String>)> = self
            .repo_root
            .as_deref()
            .map(|root| {
                let base_branch = crate::worktree::default_branch(root);
                crate::worktree::collect_sibling_touched_files(root, target, &base_branch)
            })
            .unwrap_or_default();
        let sibling_touched: std::collections::HashMap<String, Vec<String>> =
            peer_touched_files.iter().cloned().collect();
        let mut live_activities = Vec::new();
        let now = chrono::Utc::now();
        for c in &self.roster {
            if c.id != *target {
                if let Some(mut act) = hadron_lattice::live::read(&live_dir, &c.id, now) {
                    let is_setup_placeholder = act.detail == "building context…"
                        || act.detail == "provisioning worktree…";
                    let touched = sibling_touched
                        .get(c.id.as_str())
                        .filter(|files| !files.is_empty());
                    if let Some(files) = touched {
                        act.detail = if is_setup_placeholder {
                            format!("touching: {}", files.join(", "))
                        } else {
                            format!("{} [touching: {}]", act.detail, files.join(", "))
                        };
                        live_activities.push(act);
                    } else if !is_setup_placeholder {
                        live_activities.push(act);
                    }
                } else if let Some(files) = sibling_touched.get(c.id.as_str()) {
                    if !files.is_empty() {
                        live_activities.push(hadron_lattice::live::Activity::new(
                            c.id.clone(),
                            hadron_lattice::live::Doing::Working,
                            &format!("unmerged edits: {}", files.join(", ")),
                        ));
                    }
                }
            }
        }

        let gate_baseline_summary = if slim_turn {
            None
        } else {
            self.repo_root
                .as_deref()
                .and_then(|root| crate::worktree::head(root))
                .and_then(|head_sha| {
                    match hadron_lattice::gate_baseline::lookup_gate_baseline(&hadron_dir, &head_sha) {
                        Ok(Some(entry)) => {
                            Some(hadron_lattice::gate_baseline::format_baseline_prompt_line(&entry))
                        }
                        Ok(None) => None,
                        Err(e) => {
                            super::merge::warn_state_io_failure_sync(
                                &self.field_path,
                                &format!("loading cached gate baseline failed (non-fatal): {e}"),
                            );
                            None
                        }
                    }
                })
        };

        let last_turn_outcome = if slim_turn {
            None
        } else {
            match hadron_lattice::quark_state::load_turn_outcome(&hadron_dir, target.as_str()) {
                Ok(Some(record)) => {
                    Some(hadron_lattice::quark_state::format_outcome_prompt_line(&record))
                }
                Ok(None) => None,
                Err(e) => {
                    super::merge::warn_state_io_failure_sync(
                        &self.field_path,
                        &format!(
                            "loading last turn outcome for {} failed (non-fatal): {e}",
                            target.as_str()
                        ),
                    );
                    None
                }
            }
        };

        let rotation_handoff =
            match hadron_lattice::quark_state::take_rotation_handoff(&hadron_dir, target.as_str()) {
                Ok(Some(handoff)) => {
                    Some(hadron_lattice::quark_state::format_handoff_prompt_section(&handoff))
                }
                Ok(None) => None,
                Err(e) => {
                    super::merge::warn_state_io_failure_sync(
                        &self.field_path,
                        &format!(
                            "taking rotation handoff for {} failed (non-fatal): {e}",
                            target.as_str()
                        ),
                    );
                    None
                }
            };

        let all_notebooks = if slim_turn {
            std::collections::HashMap::new()
        } else {
            hadron_lattice::quark_state::load_all_quark_notebooks(&hadron_dir)
        };
        let quark_notebook = if slim_turn {
            None
        } else {
            all_notebooks
                .get(target.as_str())
                .and_then(hadron_lattice::quark_state::format_notebook_prompt_section)
        };

        let quark_pride = if slim_turn {
            None
        } else {
            let pride_map = hadron_lattice::reactions::compute_quark_pride_map(events);
            let self_motto = self
                .roster
                .iter()
                .find(|c| &c.id == target)
                .and_then(|c| c.motto.as_deref());
            let mut peer_vibes: Vec<(String, Option<String>, Option<String>)> = self
                .roster
                .iter()
                .filter(|c| &c.id != target && self.is_enabled(&c.id))
                .map(|c| {
                    let display = c
                        .display_name
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .unwrap_or_else(|| c.id.as_str())
                        .to_string();
                    let mood = all_notebooks
                        .get(c.id.as_str())
                        .and_then(|nb| nb.mood.clone());
                    (display, mood, c.motto.clone())
                })
                .collect();
            peer_vibes.sort_by(|a, b| a.0.cmp(&b.0));
            hadron_lattice::reactions::format_swarm_pulse_prompt(
                self_motto,
                pride_map.get(target.as_str()),
                &peer_vibes,
            )
        };

        let has_forge_tools = self
            .quarks
            .get(target)
            .and_then(|lanes| lanes.work.try_lock().ok().map(|q| q.has_forge_tools()))
            .or_else(|| {
                self.roster
                    .iter()
                    .find(|c| &c.id == target)
                    .map(|c| c.has_forge_tools)
            })
            .unwrap_or(false);
        let nucleus_digest =
            filter_nucleus_digest_for_task(&self.nucleus_digest, &task_desc, slim_turn);

        let project_gate_rules = if slim_turn {
            Vec::new()
        } else {
            match hadron_lattice::gate_rules::load_project_rules(&hadron_dir) {
                Ok(rules_file) => hadron_lattice::gate_rules::format_rules_for_prompt(&rules_file, 20),
                Err(e) => {
                    super::merge::warn_state_io_failure_sync(
                        &self.field_path,
                        &format!(
                            "loading project gate rules failed (non-fatal for prompt; merge gate remains fail-closed): {e}"
                        ),
                    );
                    Vec::new()
                }
            }
        };

        let enabled_roster: Vec<QuarkCard> = self
            .roster
            .iter()
            .filter(|c| &c.id == target || self.is_enabled(&c.id))
            .cloned()
            .collect();

        Projection {
            nucleus_index,
            nucleus_index_truncated,
            nucleus_index_budget_bytes: self.nucleus_index_budget_bytes,
            nucleus_index_path,
            nucleus_notes_dir: nucleus_notes_dir(&workspace_root),
            task: task_desc,
            invariants: invariants_text,
            available_invariants,
            nucleus_digest,
            roster: enabled_roster,
            live_activities,
            // NOT `events.to_vec()`. The whole field is unbounded; it grew past the
            // kernel's 128 KiB single-argv limit and killed every agy turn with
            // E2BIG. Keep the most recent events that fit the byte budget.
            field_window: window,
            field_truncated: truncated,
            git_diff,
            // The quark's own worktree when worktree discipline is on. Without it,
            // the workspace root — the pre-worktree behaviour, kept for the mock
            // daemon and every test that doesn't opt into git.
            isolated: cwd.is_some(),
            cwd: cwd.unwrap_or(workspace_root),
            mode: turn_mode,
            active_skill,
            named_specifically,
            from_human_directly,
            has_forge_tools,
            gate_baseline_summary,
            last_turn_outcome,
            rotation_handoff,
            quark_notebook,
            quark_pride,
            peer_touched_files,
            project_gate_rules,
        }
    }
}

#[cfg(test)]
mod live_forge_tools_tests {
    use super::*;
    use crate::quark::Quark;
    use async_trait::async_trait;
    use hadron_lattice::{EnergyState, Flavor, Projection, QuarkId, TurnOutcome};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;

    struct DynamicForgeQuark {
        id: QuarkId,
        forge: Arc<AtomicBool>,
    }

    #[async_trait]
    impl Quark for DynamicForgeQuark {
        fn id(&self) -> QuarkId {
            self.id.clone()
        }
        fn flavor(&self) -> Flavor {
            Flavor::Worker
        }
        fn energy(&self) -> EnergyState {
            EnergyState::Available
        }
        fn has_forge_tools(&self) -> bool {
            self.forge.load(Ordering::Relaxed)
        }
        async fn excite(&mut self, _turn: Projection) -> anyhow::Result<TurnOutcome> {
            Ok(TurnOutcome {
                message: Some("ok".into()),
                usage: hadron_lattice::Usage::default(),
                permission: None,
                cancelled: false,
            })
        }
    }

    #[test]
    fn projection_reads_live_quark_has_forge_tools_over_stale_pre_boot_card() {
        let dir = tempfile::tempdir().unwrap();
        let field = dir.path().join(".hadron").join("field.jsonl");
        let forge = Arc::new(AtomicBool::new(false));
        let q = Box::new(DynamicForgeQuark {
            id: QuarkId::new("acp-worker"),
            forge: Arc::clone(&forge),
        });
        let mut engine = Engine::new(field, vec![q], 10);
        let target = QuarkId::new("acp-worker");

        // Pre-boot: false.
        let p0 = engine.build_projection(&[], &target, None, String::new(), None);
        assert!(!p0.has_forge_tools);
        assert!(!p0.roster.iter().find(|c| c.id == target).unwrap().has_forge_tools);

        // Post-boot flip on the live quark without reseating: projection & roster must reflect true.
        forge.store(true, Ordering::Relaxed);
        let p1 = engine.build_projection(&[], &target, None, String::new(), None);
        assert!(p1.has_forge_tools);
        assert!(p1.roster.iter().find(|c| c.id == target).unwrap().has_forge_tools);

        // Flip back to false (e.g. session rotated / fallback without MCP): must reflect false.
        forge.store(false, Ordering::Relaxed);
        let p2 = engine.projection_for(&[], &target, None, String::new(), None);
        assert!(!p2.has_forge_tools);
    }

    #[test]
    fn projection_loads_project_gate_rules_and_degrades_safely_on_corrupt_rules_file() {
        use hadron_lattice::gate_rules::{
            save_project_rules, ProjectGateRule, ProjectRulesFile, RuleSeverity, RULES_SCHEMA_VERSION,
        };

        let dir = tempfile::tempdir().unwrap();
        let field = dir.path().join(".hadron").join("field.jsonl");
        let target = QuarkId::new("acp-worker");
        let q = Box::new(DynamicForgeQuark {
            id: target.clone(),
            forge: Arc::new(AtomicBool::new(false)),
        });
        let engine = Engine::new(field.clone(), vec![q], 10);

        // Absent rules.json -> empty vec, zero token tax.
        let p_absent = engine.projection_for(&[], &target, None, String::new(), None);
        assert!(p_absent.project_gate_rules.is_empty());

        // Valid rules.json -> formatted lines injected.
        save_project_rules(
            dir.path(),
            &ProjectRulesFile {
                schema_version: RULES_SCHEMA_VERSION,
                rules: vec![ProjectGateRule {
                    id: "no-todo".into(),
                    name: "No todo!".into(),
                    enabled: true,
                    pattern: r"\btodo!\(".into(),
                    path_globs: vec!["**/*.rs".into()],
                    exclude_globs: vec![],
                    skip_tests: true,
                    severity: RuleSeverity::Block,
                    message: "Finish implementation".into(),
                }],
            },
        )
        .unwrap();
        let p_loaded = engine.projection_for(&[], &target, None, String::new(), None);
        assert_eq!(p_loaded.project_gate_rules.len(), 1);
        assert!(p_loaded.project_gate_rules[0].contains("no-todo"));
        let rendered = crate::adapter::prompt::build(&p_loaded, &target);
        assert!(rendered.contains("# Project Gate Rules"));
        assert!(rendered.contains("Finish implementation"));

        // Corrupt rules.json -> non-fatal empty projection + warning event (never panics).
        std::fs::write(dir.path().join(".hadron").join("rules.json"), "{corrupt").unwrap();
        let p_corrupt = engine.projection_for(&[], &target, None, String::new(), None);
        assert!(p_corrupt.project_gate_rules.is_empty());
        let events = crate::field::read_events(&field).unwrap();
        assert!(events.iter().any(|e| {
            e.severity == Some(hadron_lattice::Severity::Warning)
                && matches!(&e.kind, Kind::Message { body } if body.contains("loading project gate rules failed"))
        }));
    }
}
