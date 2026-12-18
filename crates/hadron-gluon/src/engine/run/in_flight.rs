//! The dispatch loop's single in-flight table.
//!
//! One entry per running `(quark, lane)` slot, holding everything the loop knows
//! about it. This replaces six maps (`in_flight`, `abort_handles`,
//! `cancel_requested`, `dispatched_at_len`, `dispatched_assignment`, `in_gate`)
//! that had to be kept "in lockstep" by hand at every insert and removal site:
//! a slot's abort handle, cancel stamp and dispatch record now live and die
//! together, and cancel/dispatch bookkeeping exists only while the turn itself
//! (not its post-turn merge gate) is running.

use std::collections::HashMap;
use std::time::Instant;

use hadron_lattice::QuarkId;
use tokio::task::{AbortHandle, Id as TaskId};

use crate::engine::Lane;

pub(in crate::engine) type SlotKey = (QuarkId, Lane);

/// What a slot's spawned task is doing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::engine) enum Phase {
    /// The quark's turn is running.
    Turn {
        /// Field length when the turn was dispatched (or re-baselined) — the
        /// boundary `message_arrived_since` measures "new" against.
        dispatched_at_len: usize,
        /// The assignment and task text the turn carries, so an abandoned turn's
        /// work can be resumed and its `Ground` stamped.
        assignment: Option<(ulid::Ulid, String)>,
        /// When a graceful cancel was requested, so it is requested once and
        /// bounded against `cancel_deadline`.
        cancel_requested_at: Option<Instant>,
    },
    /// The turn returned and its async merge gate is running.
    Gate,
}

#[derive(Debug)]
pub(in crate::engine) struct Slot {
    pub(in crate::engine) abort: AbortHandle,
    pub(in crate::engine) phase: Phase,
}

impl Slot {
    /// The dispatched assignment, if this slot was still in its turn phase.
    pub(in crate::engine) fn into_assignment(self) -> Option<(ulid::Ulid, String)> {
        match self.phase {
            Phase::Turn { assignment, .. } => assignment,
            Phase::Gate => None,
        }
    }
}

#[derive(Debug, Default)]
pub(in crate::engine) struct InFlight {
    slots: HashMap<SlotKey, Slot>,
}

impl InFlight {
    /// Record a freshly spawned turn.
    pub(in crate::engine) fn start_turn(
        &mut self,
        key: SlotKey,
        abort: AbortHandle,
        dispatched_at_len: usize,
        assignment: Option<(ulid::Ulid, String)>,
    ) {
        self.slots.insert(
            key,
            Slot {
                abort,
                phase: Phase::Turn { dispatched_at_len, assignment, cancel_requested_at: None },
            },
        );
    }

    /// Move a joined turn's slot into its merge-gate phase with the gate task's handle.
    pub(in crate::engine) fn enter_gate(&mut self, key: SlotKey, abort: AbortHandle) {
        self.slots.insert(key, Slot { abort, phase: Phase::Gate });
    }

    pub(in crate::engine) fn contains(&self, key: &SlotKey) -> bool {
        self.slots.contains_key(key)
    }

    pub(in crate::engine) fn is_in_gate(&self, key: &SlotKey) -> bool {
        matches!(self.slots.get(key), Some(Slot { phase: Phase::Gate, .. }))
    }

    pub(in crate::engine) fn has_quark(&self, quark: &QuarkId) -> bool {
        self.slots.keys().any(|(id, _)| id == quark)
    }

    pub(in crate::engine) fn keys(&self) -> impl Iterator<Item = &SlotKey> {
        self.slots.keys()
    }

    pub(in crate::engine) fn len(&self) -> usize {
        self.slots.len()
    }

    fn turn(&self, key: &SlotKey) -> Option<(&usize, &Option<(ulid::Ulid, String)>, &Option<Instant>)> {
        match self.slots.get(key) {
            Some(Slot {
                phase: Phase::Turn { dispatched_at_len, assignment, cancel_requested_at },
                ..
            }) => Some((dispatched_at_len, assignment, cancel_requested_at)),
            _ => None,
        }
    }

    pub(in crate::engine) fn dispatched_at_len(&self, key: &SlotKey) -> Option<usize> {
        self.turn(key).map(|(len, _, _)| *len)
    }

    pub(in crate::engine) fn assignment(&self, key: &SlotKey) -> Option<(ulid::Ulid, String)> {
        self.turn(key).and_then(|(_, a, _)| a.clone())
    }

    pub(in crate::engine) fn cancel_requested_at(&self, key: &SlotKey) -> Option<Instant> {
        self.turn(key).and_then(|(_, _, at)| *at)
    }

    fn turn_mut(&mut self, key: &SlotKey) -> Option<(&mut usize, &mut Option<Instant>)> {
        match self.slots.get_mut(key) {
            Some(Slot { phase: Phase::Turn { dispatched_at_len, cancel_requested_at, .. }, .. }) => {
                Some((dispatched_at_len, cancel_requested_at))
            }
            _ => None,
        }
    }

    /// Stamp a graceful cancel request on a running turn. No-op for gate/absent slots.
    pub(in crate::engine) fn mark_cancel_requested(&mut self, key: &SlotKey, at: Instant) {
        if let Some((_, cancel)) = self.turn_mut(key) {
            *cancel = Some(at);
        }
    }

    /// Move a running turn's "new message" boundary forward. No-op for gate/absent slots.
    pub(in crate::engine) fn rebaseline(&mut self, key: &SlotKey, len: usize) {
        if let Some((at_len, _)) = self.turn_mut(key) {
            *at_len = len;
        }
    }

    /// Forget a slot without aborting it (its task already joined).
    pub(in crate::engine) fn remove(&mut self, key: &SlotKey) -> Option<Slot> {
        self.slots.remove(key)
    }

    /// Remove a slot and abort its task. Returns whether it was in flight.
    pub(in crate::engine) fn abort(&mut self, key: &SlotKey) -> bool {
        match self.slots.remove(key) {
            Some(slot) => {
                slot.abort.abort();
                true
            }
            None => false,
        }
    }

    /// The slot whose turn or gate task has tokio id `id` — how a panicking task
    /// (a `JoinError` carries only its id) is attributed to exactly one quark.
    pub(in crate::engine) fn key_for_task(&self, id: TaskId) -> Option<SlotKey> {
        self.slots.iter().find(|(_, slot)| slot.abort.id() == id).map(|(key, _)| key.clone())
    }

    /// Empty the table, returning every key that was in flight.
    pub(in crate::engine) fn drain_keys(&mut self) -> Vec<SlotKey> {
        self.slots.drain().map(|(key, _)| key).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(id: &str) -> SlotKey {
        (QuarkId::new(id), Lane::Work)
    }

    async fn handle() -> AbortHandle {
        tokio::spawn(std::future::pending::<()>()).abort_handle()
    }

    #[tokio::test]
    async fn turn_bookkeeping_lives_and_dies_with_the_slot() {
        let mut t = InFlight::default();
        let k = key("a");
        let a = ulid::Ulid::new();
        t.start_turn(k.clone(), handle().await, 7, Some((a, "task".into())));
        assert!(t.contains(&k) && !t.is_in_gate(&k));
        assert_eq!(t.dispatched_at_len(&k), Some(7));
        assert_eq!(t.assignment(&k), Some((a, "task".into())));
        assert_eq!(t.cancel_requested_at(&k), None);

        let now = Instant::now();
        t.mark_cancel_requested(&k, now);
        t.rebaseline(&k, 9);
        assert_eq!(t.cancel_requested_at(&k), Some(now));
        assert_eq!(t.dispatched_at_len(&k), Some(9));

        // Turn joined: removing the slot drops every piece of turn bookkeeping at once.
        let slot = t.remove(&k).expect("slot");
        assert_eq!(slot.into_assignment(), Some((a, "task".into())));
        assert!(!t.contains(&k));
        assert_eq!(t.dispatched_at_len(&k), None);
        assert_eq!(t.cancel_requested_at(&k), None);
        assert_eq!(t.len(), 0);
    }

    #[tokio::test]
    async fn gate_phase_carries_no_cancel_or_dispatch_state() {
        let mut t = InFlight::default();
        let k = key("a");
        t.start_turn(k.clone(), handle().await, 3, None);
        t.mark_cancel_requested(&k, Instant::now());
        t.enter_gate(k.clone(), handle().await);
        assert!(t.contains(&k) && t.is_in_gate(&k));
        assert_eq!(t.cancel_requested_at(&k), None);
        assert_eq!(t.dispatched_at_len(&k), None);
        // Cancel/rebaseline are no-ops on a gate slot.
        t.mark_cancel_requested(&k, Instant::now());
        t.rebaseline(&k, 99);
        assert_eq!(t.cancel_requested_at(&k), None);
        assert!(t.has_quark(&QuarkId::new("a")));
    }

    #[tokio::test]
    async fn abort_removes_and_aborts_and_reports_presence() {
        let mut t = InFlight::default();
        let k = key("a");
        let task = tokio::spawn(std::future::pending::<()>());
        t.start_turn(k.clone(), task.abort_handle(), 0, None);
        assert!(t.abort(&k));
        assert!(!t.abort(&k), "second abort finds nothing");
        assert!(task.await.unwrap_err().is_cancelled());
    }

    #[tokio::test]
    async fn key_for_task_attributes_a_task_id_to_exactly_one_slot() {
        let mut t = InFlight::default();
        let ha = handle().await;
        let hb = handle().await;
        let id_b = hb.id();
        t.start_turn(key("a"), ha, 0, None);
        t.enter_gate(key("b"), hb);
        assert_eq!(t.key_for_task(id_b), Some(key("b")));
        let stray = handle().await;
        assert_eq!(t.key_for_task(stray.id()), None);
        let mut drained = t.drain_keys();
        drained.sort_by(|x, y| x.0.as_str().cmp(y.0.as_str()));
        assert_eq!(drained, vec![key("a"), key("b")]);
        assert_eq!(t.len(), 0);
    }
}
