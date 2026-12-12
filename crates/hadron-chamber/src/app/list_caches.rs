//! Type-safe container for the Chamber's virtualized Chat and Event Log list caches.
//!
//! Standard Model Rule 8 (make invalid states unrepresentable): `chat_list_state`
//! and `log_list_state` must ALWAYS agree in length with `chat_message_ixs` and
//! `log_message_ixs`. Keeping all four coupled caches and their filter parameters
//! private inside [`FieldListCaches`] ensures every field projection update,
//! append splice, field swap, or filter change updates both index vectors and
//! `gpui::ListState` counts atomically.

use gpui::{px, ListAlignment, ListState};

use crate::model::{
    filter_chat_message_indices_with_role, filter_log_message_indices, ChatRoleFilter,
    LogKindFilter, MessageRow,
};

/// Outcome of syncing [`FieldListCaches`] against a newly projected `messages` slice.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ListSyncMode {
    /// Pure tail append: existing rows were preserved and new rows were spliced in.
    SplicedAppend,
    /// Wholesale field swap, shrink, or non-append rebuild: both list states were reset.
    FullResync,
}

/// Encapsulates the Chat and Log virtual list indices, `gpui::ListState` handles,
/// and in-memory filter queries so list counts can never drift from index vectors.
pub(super) struct FieldListCaches {
    chat_state: ListState,
    log_state: ListState,
    chat_ixs: Vec<usize>,
    log_ixs: Vec<usize>,
    chat_query: String,
    chat_role: ChatRoleFilter,
    log_query: String,
    log_kind: LogKindFilter,
}

impl FieldListCaches {
    /// Build initial unfiltered Chat and Log list caches from an initial projection.
    pub(super) fn new(messages: &[MessageRow]) -> Self {
        let chat_ixs = filter_chat_message_indices_with_role(messages, "", ChatRoleFilter::All);
        let chat_state = ListState::new(chat_ixs.len(), ListAlignment::Bottom, px(1000.));
        let log_ixs = filter_log_message_indices(messages, "", LogKindFilter::All);
        let log_state = ListState::new(log_ixs.len(), ListAlignment::Bottom, px(1000.));
        Self {
            chat_state,
            log_state,
            chat_ixs,
            log_ixs,
            chat_query: String::new(),
            chat_role: ChatRoleFilter::All,
            log_query: String::new(),
            log_kind: LogKindFilter::All,
        }
    }

    /// Rebuild both index vectors from `messages` under the active filters and
    /// `reset` both `ListState`s to match.
    pub(super) fn resync(&mut self, messages: &[MessageRow]) {
        self.chat_ixs =
            filter_chat_message_indices_with_role(messages, &self.chat_query, self.chat_role);
        self.chat_state.reset(self.chat_ixs.len());
        self.log_ixs = filter_log_message_indices(messages, &self.log_query, self.log_kind);
        self.log_state.reset(self.log_ixs.len());
    }

    /// Synchronize both list caches after `messages` was reprojected.
    ///
    /// Pure tail appends splice only the newly matched tail (preserving scroll
    /// position); wholesale field swaps or shrinks fall back to [`Self::resync`].
    pub(super) fn splice_or_resync(
        &mut self,
        old_first_ts: Option<chrono::DateTime<chrono::Utc>>,
        old_log_count: usize,
        messages: &[MessageRow],
    ) -> ListSyncMode {
        if !super::actions::is_pure_append(old_first_ts, old_log_count, messages) {
            self.resync(messages);
            return ListSyncMode::FullResync;
        }

        let old_chat_count = self.chat_ixs.len();
        self.chat_ixs =
            filter_chat_message_indices_with_role(messages, &self.chat_query, self.chat_role);
        let new_chat_count = self.chat_ixs.len();
        if new_chat_count > old_chat_count {
            self.chat_state
                .splice(old_chat_count..old_chat_count, new_chat_count - old_chat_count);
        } else if new_chat_count != old_chat_count {
            self.chat_state.reset(new_chat_count);
        }

        let old_log_ix_count = self.log_ixs.len();
        self.log_ixs = filter_log_message_indices(messages, &self.log_query, self.log_kind);
        let new_log_ix_count = self.log_ixs.len();
        if new_log_ix_count > old_log_ix_count {
            self.log_state
                .splice(old_log_ix_count..old_log_ix_count, new_log_ix_count - old_log_ix_count);
        } else if new_log_ix_count != old_log_ix_count {
            self.log_state.reset(new_log_ix_count);
        }

        ListSyncMode::SplicedAppend
    }

    /// Update the live Chat filter (`/find`). Returns `true` when changed.
    pub(super) fn set_chat_filter(&mut self, query: &str, messages: &[MessageRow]) -> bool {
        let query = query.trim();
        if self.chat_query == query {
            return false;
        }
        self.chat_query = query.to_string();
        self.chat_ixs =
            filter_chat_message_indices_with_role(messages, &self.chat_query, self.chat_role);
        self.chat_state.reset(self.chat_ixs.len());
        self.scroll_chat_to_end();
        true
    }

    /// Update the Chat tab's role/severity filter pill (`All` / `Human` / `Quarks` / `Errors`).
    /// Returns `true` when changed.
    pub(super) fn set_chat_role(&mut self, role: ChatRoleFilter, messages: &[MessageRow]) -> bool {
        if self.chat_role == role {
            return false;
        }
        self.chat_role = role;
        self.chat_ixs =
            filter_chat_message_indices_with_role(messages, &self.chat_query, self.chat_role);
        self.chat_state.reset(self.chat_ixs.len());
        self.scroll_chat_to_end();
        true
    }

    /// Update the Event Log text query and/or kind pill. Returns `true` when changed.
    pub(super) fn set_log_filter(
        &mut self,
        query: String,
        kind: LogKindFilter,
        messages: &[MessageRow],
    ) -> bool {
        if self.log_query == query && self.log_kind == kind {
            return false;
        }
        self.log_query = query;
        self.log_kind = kind;
        self.log_ixs = filter_log_message_indices(messages, &self.log_query, self.log_kind);
        self.log_state.reset(self.log_ixs.len());
        self.scroll_log_to_end();
        true
    }

    pub(super) fn scroll_chat_to_end(&self) {
        self.chat_state
            .scroll_to_reveal_item(self.chat_ixs.len().saturating_sub(1));
    }

    pub(super) fn scroll_log_to_end(&self) {
        self.log_state
            .scroll_to_reveal_item(self.log_ixs.len().saturating_sub(1));
    }

    pub(super) fn scroll_both_to_end(&self) {
        self.scroll_chat_to_end();
        self.scroll_log_to_end();
    }

    /// Snapshot the Chat list handle and current last index for deferred
    /// `window.on_next_frame` scroll adjustments.
    pub(super) fn deferred_chat_scroll_end(&self) -> (ListState, usize) {
        (self.chat_state.clone(), self.chat_ixs.len().saturating_sub(1))
    }

    pub(super) fn chat_state(&self) -> &ListState {
        &self.chat_state
    }

    pub(super) fn log_state(&self) -> &ListState {
        &self.log_state
    }

    pub(super) fn chat_ixs(&self) -> &[usize] {
        &self.chat_ixs
    }

    pub(super) fn log_ixs(&self) -> &[usize] {
        &self.log_ixs
    }

    pub(super) fn chat_query(&self) -> &str {
        &self.chat_query
    }

    pub(super) fn chat_role(&self) -> ChatRoleFilter {
        self.chat_role
    }

    pub(super) fn has_chat_filter(&self) -> bool {
        !self.chat_query.is_empty() || self.chat_role != ChatRoleFilter::All
    }

    pub(super) fn log_query(&self) -> &str {
        &self.log_query
    }

    pub(super) fn log_kind(&self) -> LogKindFilter {
        self.log_kind
    }

    pub(super) fn has_log_filter(&self) -> bool {
        !self.log_query.is_empty() || self.log_kind != LogKindFilter::All
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    fn make_row(ts_secs: i64, from: &str, kind_label: &'static str, body: &str) -> MessageRow {
        MessageRow {
            from: from.to_string(),
            to: None,
            body: body.to_string(),
            kind_label,
            usage: None,
            ts: chrono::Utc.timestamp_opt(ts_secs, 0).unwrap(),
            legacy_used_tokens: None,
            turn: None,
            severity: None,
            receipt: None,
        }
    }

    fn assert_invariants(caches: &FieldListCaches) {
        assert_eq!(
            caches.chat_ixs().len(),
            caches.chat_state().item_count(),
            "chat_state item_count drifted from chat_ixs"
        );
        assert_eq!(
            caches.log_ixs().len(),
            caches.log_state().item_count(),
            "log_state item_count drifted from log_ixs"
        );
    }

    #[test]
    fn new_and_resync_keep_list_state_counts_equal_to_index_lengths() {
        let initial = vec![
            make_row(100, "human", "message", "hello swarm"),
            make_row(101, "gluon", "status", "thinking"),
            make_row(102, "alpha", "message", "working on it"),
        ];
        let mut caches = FieldListCaches::new(&initial);
        assert_invariants(&caches);
        assert_eq!(caches.chat_ixs(), &[0, 2]);
        assert_eq!(caches.log_ixs(), &[0, 1, 2]);

        let swapped = vec![make_row(900, "beta", "message", "fresh session")];
        caches.resync(&swapped);
        assert_invariants(&caches);
        assert_eq!(caches.chat_ixs(), &[0]);
        assert_eq!(caches.log_ixs(), &[0]);
    }

    #[test]
    fn splice_or_resync_splices_pure_append_and_preserves_invariants() {
        let mut rows = vec![make_row(100, "human", "message", "first")];
        let mut caches = FieldListCaches::new(&rows);
        assert_invariants(&caches);

        let old_first = rows.first().map(|m| m.ts);
        let old_len = rows.len();
        rows.push(make_row(101, "alpha", "status", "running"));
        rows.push(make_row(102, "alpha", "message", "second"));

        let mode = caches.splice_or_resync(old_first, old_len, &rows);
        assert_eq!(mode, ListSyncMode::SplicedAppend);
        assert_invariants(&caches);
        assert_eq!(caches.chat_ixs(), &[0, 2]);
        assert_eq!(caches.log_ixs(), &[0, 1, 2]);
    }

    #[test]
    fn splice_or_resync_resets_on_same_length_swap_and_shrink() {
        let old = vec![
            make_row(100, "human", "message", "session A"),
            make_row(101, "gluon", "status", "ok"),
        ];
        let mut caches = FieldListCaches::new(&old);
        assert_invariants(&caches);

        // Same-length wholesale swap (/resume into another 2-row session).
        let swapped = vec![
            make_row(500, "human", "message", "session B 1"),
            make_row(501, "alpha", "message", "session B 2"),
        ];
        let mode = caches.splice_or_resync(old.first().map(|m| m.ts), old.len(), &swapped);
        assert_eq!(mode, ListSyncMode::FullResync);
        assert_invariants(&caches);
        assert_eq!(caches.chat_ixs(), &[0, 1]);
        assert_eq!(caches.log_ixs(), &[0, 1]);

        // Shrink (/clear).
        let cleared: Vec<MessageRow> = Vec::new();
        let mode =
            caches.splice_or_resync(swapped.first().map(|m| m.ts), swapped.len(), &cleared);
        assert_eq!(mode, ListSyncMode::FullResync);
        assert_invariants(&caches);
        assert!(caches.chat_ixs().is_empty());
        assert!(caches.log_ixs().is_empty());
    }

    #[test]
    fn filters_and_filtered_appends_preserve_invariants() {
        let mut rows = vec![
            make_row(100, "human", "message", "deploy needle"),
            make_row(101, "gluon", "status", "needle status"),
            make_row(102, "alpha", "message", "other text"),
        ];
        let mut caches = FieldListCaches::new(&rows);

        assert!(!caches.set_chat_filter("   ", &rows));
        assert!(caches.set_chat_filter(" needle ", &rows));
        assert_eq!(caches.chat_query(), "needle");
        assert_eq!(caches.chat_ixs(), &[0]);
        assert_invariants(&caches);

        assert!(caches.set_log_filter("needle".to_string(), LogKindFilter::Status, &rows));
        assert!(caches.has_log_filter());
        assert_eq!(caches.log_ixs(), &[1]);
        assert_invariants(&caches);

        // Pure append while filters are active.
        let old_first = rows.first().map(|m| m.ts);
        let old_len = rows.len();
        rows.push(make_row(103, "beta", "message", "another needle"));
        rows.push(make_row(104, "gluon", "status", "another needle status"));
        let mode = caches.splice_or_resync(old_first, old_len, &rows);
        assert_eq!(mode, ListSyncMode::SplicedAppend);
        assert_eq!(caches.chat_ixs(), &[0, 3]);
        assert_eq!(caches.log_ixs(), &[1, 4]);
        assert_invariants(&caches);

        // Clearing filters restores full counts.
        assert!(caches.set_chat_filter("", &rows));
        assert!(caches.set_log_filter(String::new(), LogKindFilter::All, &rows));
        assert!(!caches.has_log_filter());
        assert_eq!(caches.chat_ixs().len(), 3);
        assert_eq!(caches.log_ixs().len(), 5);
        assert_invariants(&caches);

        // Chat role filter updates chat_ixs and chat_state atomically.
        assert!(!caches.has_chat_filter());
        assert!(caches.set_chat_role(ChatRoleFilter::Human, &rows));
        assert!(caches.has_chat_filter());
        assert_eq!(caches.chat_role(), ChatRoleFilter::Human);
        assert_eq!(caches.chat_ixs(), &[0]);
        assert_invariants(&caches);

        assert!(caches.set_chat_role(ChatRoleFilter::Quarks, &rows));
        assert_eq!(caches.chat_ixs(), &[2, 3]);
        assert_invariants(&caches);

        assert!(caches.set_chat_role(ChatRoleFilter::All, &rows));
        assert!(!caches.has_chat_filter());
        assert_eq!(caches.chat_ixs().len(), 3);
        assert_invariants(&caches);
    }
}
