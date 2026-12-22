//! Command dispatch and state-mutation handlers for the chamber: chat `/commands`,
//! tab/window cycling, roster selection, context-menu actions, per-quark and global
//! permission-mode changes, reboot/enable/adopt/remove, permission answers, and the
//! team-file persistence behind them. The `&mut self` verbs the UI invokes, split from
//! the view code that calls them.

use super::*;
use super::command_helpers::*;


mod commands;
mod eval_cmd;
mod git_hooks;
mod sessions;
mod team;
mod templates_cmd;
#[cfg(test)]
mod tests;

pub(super) use commands::{parse_schedule_add_args, resolve_skill_corpus_for_field};
#[cfg(test)]
pub(super) use commands::{is_fast_rejected_command, resolve_skill_command_trigger};
pub(super) use git_hooks::GitHookUiAction;
#[cfg(test)]
pub(super) use sessions::{
    build_post_clear_events, clear_session_in_order, perform_clear_field,
    perform_clear_field_with_events,
};
pub(super) use team::{apply_orchestrator_exclusivity, roster_cards_from_team};
#[cfg(test)]
pub(super) use team::{
    build_onboarding_seats, collect_seat_secret_env, delete_seat_secrets,
    remove_quark_from_teams, toggle_or_adopt_quark_in_team,
};
#[cfg(test)]
use team::{TeamSaveCoordinator, TeamSaveLane};

/// Build a chat `Kind::Message` event, defaulting `Actor::Gluon` notices to
/// `Severity::Info` so Chamber-generated system replies always render with the
/// semantic info card background.
pub(super) fn build_chat_message_event(from: Actor, body: String) -> Event {
    let is_gluon = from == Actor::Gluon;
    let event = Event::new(from, None, Kind::Message { body });
    if is_gluon {
        event.with_severity(hadron_lattice::Severity::Info)
    } else {
        event
    }
}

/// Execute an async gluon future on a shared chamber Tokio runtime from a background
/// thread, avoiding per-command runtime construction/teardown.
pub(super) fn block_on_shared_tokio<F, T>(fut: F) -> std::io::Result<T>
where
    F: std::future::Future<Output = T>,
{
    static RT: std::sync::OnceLock<Result<tokio::runtime::Runtime, String>> =
        std::sync::OnceLock::new();
    match RT.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("chamber-tokio")
            .enable_all()
            .build()
            .map_err(|e| e.to_string())
    }) {
        Ok(rt) => Ok(rt.block_on(fut)),
        Err(msg) => Err(std::io::Error::other(msg.clone())),
    }
}

/// Monotonic generation-sequenced save lane that coalesces superseded snapshots,
/// serializes disk writes (and read-modify-write commands), and tracks an epoch +
/// in-flight counter so stale background scans never revert optimistic UI state.
pub(super) struct SaveLane {
    latest_gen: std::sync::atomic::AtomicU64,
    snapshot_epoch: std::sync::atomic::AtomicU64,
    in_flight: std::sync::atomic::AtomicUsize,
    write_lock: std::sync::Mutex<u64>,
}

pub(super) struct SaveFlightGuard<'a>(&'a SaveLane);

impl Drop for SaveFlightGuard<'_> {
    fn drop(&mut self) {
        self.0
            .snapshot_epoch
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        self.0
            .in_flight
            .fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
    }
}

impl SaveLane {
    pub(super) const fn new() -> Self {
        Self {
            latest_gen: std::sync::atomic::AtomicU64::new(0),
            snapshot_epoch: std::sync::atomic::AtomicU64::new(0),
            in_flight: std::sync::atomic::AtomicUsize::new(0),
            write_lock: std::sync::Mutex::new(0),
        }
    }

    pub(super) fn next_generation(&self) -> u64 {
        self.latest_gen
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst)
            + 1
    }

    pub(super) fn snapshot_epoch(&self) -> u64 {
        self.snapshot_epoch
            .load(std::sync::atomic::Ordering::SeqCst)
    }

    pub(super) fn has_in_flight(&self) -> bool {
        self.in_flight.load(std::sync::atomic::Ordering::SeqCst) > 0
    }

    /// True iff no save is currently in flight and no save started/completed since `captured_epoch`.
    pub(super) fn should_apply_snapshot(&self, captured_epoch: u64) -> bool {
        self.in_flight.load(std::sync::atomic::Ordering::SeqCst) == 0
            && self
                .snapshot_epoch
                .load(std::sync::atomic::Ordering::SeqCst)
                == captured_epoch
    }

    pub(super) fn begin_optimistic_save(&self) -> (u64, SaveFlightGuard<'_>) {
        use std::sync::atomic::Ordering;
        self.in_flight.fetch_add(1, Ordering::SeqCst);
        self.snapshot_epoch.fetch_add(1, Ordering::SeqCst);
        let generation = self.next_generation();
        (generation, SaveFlightGuard(self))
    }

    pub(super) fn save_if_latest<F>(&self, generation: u64, write_fn: F) -> std::io::Result<bool>
    where
        F: FnOnce() -> std::io::Result<()>,
    {
        use std::sync::atomic::Ordering;
        if generation < self.latest_gen.load(Ordering::SeqCst) {
            return Ok(false);
        }
        let mut last_written = self.write_lock.lock().unwrap_or_else(|e| e.into_inner());
        let latest = self.latest_gen.load(Ordering::SeqCst);
        if generation < latest || generation <= *last_written {
            return Ok(false);
        }
        write_fn()?;
        *last_written = generation;
        Ok(true)
    }

    /// Serialize a read-modify-write mutation under `write_lock` so concurrent commands
    /// never lose edits and any older queued snapshot save is superseded.
    /// Returns `(post_write_epoch, result)`.
    pub(super) fn mutate_serialized<T, F>(&self, mutate_fn: F) -> (u64, T)
    where
        F: FnOnce() -> T,
    {
        use std::sync::atomic::Ordering;
        let mut last_written = self.write_lock.lock().unwrap_or_else(|e| e.into_inner());
        let generation = self.next_generation();
        self.in_flight.fetch_add(1, Ordering::SeqCst);
        self.snapshot_epoch.fetch_add(1, Ordering::SeqCst);
        let guard = SaveFlightGuard(self);
        let result = mutate_fn();
        *last_written = generation;
        drop(guard);
        let post_epoch = self.snapshot_epoch.load(Ordering::SeqCst);
        (post_epoch, result)
    }
}

type PrefsSaveCoordinator = SaveLane;

static PREFS_SAVE_COORDINATOR: PrefsSaveCoordinator = PrefsSaveCoordinator::new();

pub(super) static RULES_SAVE_COORDINATOR: SaveLane = SaveLane::new();

/// Insert or update a custom theme in the in-memory UI cache, keeping entries sorted by name.
/// Returns `true` when the cache contents changed.
pub(super) fn upsert_custom_theme_in_cache(
    cache: &mut Vec<config::ThemeDefinition>,
    theme_def: config::ThemeDefinition,
) -> bool {
    if let Some(slot) = cache.iter_mut().find(|t| t.id == theme_def.id) {
        if *slot == theme_def {
            return false;
        }
        *slot = theme_def;
    } else {
        cache.push(theme_def);
    }
    cache.sort_by(|a, b| a.name.cmp(&b.name));
    true
}

/// Format an evaluated Quick REPL result for display inside the scratchpad overlay.
#[cfg_attr(not(feature = "gui"), allow(dead_code))]
fn format_repl_result(res: crate::model::ReplResult) -> Option<String> {
    match res {
        crate::model::ReplResult::SlashCommand(s) => Some(s),
        crate::model::ReplResult::NucleusQuery(notes) => {
            if notes.is_empty() {
                Some("No matching nucleus notes found.".to_string())
            } else {
                Some(format!("Matching notes ({}):\n{}", notes.len(), notes.join("\n")))
            }
        }
        crate::model::ReplResult::ToolCall { tool, output } => Some(format!("[{tool}]: {output}")),
        crate::model::ReplResult::Unknown(msg) => Some(msg),
        crate::model::ReplResult::Empty => None,
    }
}

impl Chamber {
    /// Resync every list cache to the current projection after the field was **replaced
    /// wholesale** (`/clear`, `/resume`) rather than appended to.
    ///
    /// The chat and log are virtualized `gpui::list`s: each holds a `ListState` whose
    /// item count is a cache of `self.view`, and the chat additionally holds
    /// `chat_message_ixs`. The incremental paths (`post_chat_message`, the reload tick)
    /// keep them in step with a `splice`, which only ever describes rows *appended* — a
    /// swap invalidates all of it, so those caches have to be rebuilt outright.
    ///
    /// `/resume` did not: it reprojected a whole archived session and then `clear()`ed
    /// the index list and `reset(0)`d the chat state, so the chat rendered empty while
    /// the Log tab (which indexes `view.messages` directly) was correct. It did not
    /// self-heal either — the reload tick only rebuilds when `events.len()` disagrees
    /// with `view.messages.len()`, and after a reproject they agree. It took the next
    /// message to rebuild the index, which is when the whole history appeared at once.
    pub(super) fn resync_lists_to_projection(&mut self) {
        self.list_caches.resync(&self.view.messages);
        self.clear_projection_caches();
    }

    fn clear_projection_caches(&self) {
        self.parsed_markdown.borrow_mut().clear();
        self.log_resolved_mentions.borrow_mut().clear();
        self.turn_summaries.borrow_mut().clear();
        self.cached_stats.borrow_mut().clear();
        *self.cached_eval_report.borrow_mut() = None;
        *self.cached_swarm_timeline.borrow_mut() = None;
    }

    /// Change the live chat filter (`/find`). In memory only: nothing reaches the
    /// field. A no-op when the query is unchanged, so every composer keystroke can
    /// call it without resetting the list's scroll.
    pub(super) fn set_chat_filter(&mut self, query: &str, cx: &mut Context<Self>) {
        if self.list_caches.set_chat_filter(query, &self.view.messages) {
            cx.notify();
        }
    }

    /// Change the Chat tab's role/severity quick-filter pill (`All` / `Human` / `Quarks` / `Errors`).
    pub(super) fn set_chat_role_filter(
        &mut self,
        role: crate::model::ChatRoleFilter,
        cx: &mut Context<Self>,
    ) {
        if self.list_caches.set_chat_role(role, &self.view.messages) {
            cx.notify();
        }
    }

    /// Change the Log tab's text query and/or kind pill. In memory only.
    pub(super) fn set_log_filter(
        &mut self,
        query: String,
        kind: crate::model::LogKindFilter,
        cx: &mut Context<Self>,
    ) {
        if self.list_caches.set_log_filter(query, kind, &self.view.messages) {
            cx.notify();
        }
    }

    /// Clear the Log tab's query (input box included) and kind pill.
    pub(super) fn clear_log_filter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.set_log_filter(String::new(), crate::model::LogKindFilter::All, cx);
        // Its `Change` re-enters `set_log_filter` with the same empty query: a no-op.
        self.log_search_input.update(cx, |s, cx| s.set_value("", window, cx));
    }

    /// Ctrl+F: context-aware find across Chat, Event Log, and the active Inspector
    /// rail (`Files`, `Git` subtabs, `Mission > Artifacts`, and `Visualizer` modes).
    /// Inside the terminal PTY the chord belongs to the shell.
    pub(super) fn find_in_view(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let terminal_focused = self.terminal_focus.is_focused(window);
        let inspector_focused = self.inspector_focus.contains_focused(window, cx)
            || self.git_focus.contains_focused(window, cx);
        let target = resolve_find_target(
            terminal_focused,
            self.prefs.inspector_collapsed,
            inspector_focused,
            self.chat_tab,
            self.right_rail_tab,
            self.git_subtab,
            self.mission_subtab,
            self.visualizer_mode,
            self.file_tree_open.is_some(),
        );
        match target {
            FindTarget::TerminalPassthrough => {
                cx.propagate();
            }
            FindTarget::InspectorFileTree => {
                match self.file_tree_mode {
                    FileTreeMode::Files => {
                        window.focus(&self.file_tree_filter_input.focus_handle(cx), cx);
                    }
                    FileTreeMode::Search => {
                        window.focus(&self.workspace_search_input.focus_handle(cx), cx);
                    }
                }
                cx.notify();
            }
            FindTarget::InspectorGitBranches => {
                window.focus(&self.git_branch_filter_input.focus_handle(cx), cx);
                cx.notify();
            }
            FindTarget::InspectorGitChanges => {
                window.focus(&self.git_diff_filter_input.focus_handle(cx), cx);
                cx.notify();
            }
            FindTarget::InspectorGitGraph => {
                window.focus(&self.git_graph_filter_input.focus_handle(cx), cx);
                cx.notify();
            }
            FindTarget::InspectorGitDiff3Way => {
                window.focus(&self.diff3way_filter_input.focus_handle(cx), cx);
                cx.notify();
            }
            FindTarget::InspectorArtifacts => {
                window.focus(&self.artifact_filter_input.focus_handle(cx), cx);
                cx.notify();
            }
            FindTarget::InspectorVisualizerDependencies => {
                window.focus(&self.visualizer_crate_filter_input.focus_handle(cx), cx);
                cx.notify();
            }
            FindTarget::InspectorVisualizerFeatures => {
                window.focus(&self.visualizer_features_filter_input.focus_handle(cx), cx);
                cx.notify();
            }
            FindTarget::InspectorVisualizerNucleus => {
                window.focus(&self.nucleus_search_input.focus_handle(cx), cx);
                cx.notify();
            }
            FindTarget::Log => {
                window.focus(&self.log_search_input.focus_handle(cx), cx);
                cx.notify();
            }
            FindTarget::Chat => {
                self.chat_tab = ChatTab::Chat;
                let is_focused = self.chat_search_input.focus_handle(cx).is_focused(window);
                match chat_search_toggle_action(self.chat_search_open, is_focused) {
                    ChatSearchToggleAction::OpenAndFocus => {
                        self.chat_search_open = true;
                        let existing_query = self.list_caches.chat_query().to_string();
                        if !existing_query.is_empty()
                            && self.chat_search_input.read(cx).value().is_empty()
                        {
                            self.chat_search_input
                                .update(cx, |s, cx| s.set_value(existing_query, window, cx));
                        }
                        window.focus(&self.chat_search_input.focus_handle(cx), cx);
                        cx.notify();
                    }
                    ChatSearchToggleAction::FocusExisting => {
                        window.focus(&self.chat_search_input.focus_handle(cx), cx);
                        cx.notify();
                    }
                    ChatSearchToggleAction::CloseAndRestoreComposer => {
                        self.clear_chat_filter(window, cx);
                        window.focus(&self.input.focus_handle(cx), cx);
                        cx.notify();
                    }
                }
            }
        }
    }

    /// If focus is currently inside any right-rail Inspector filter/search input,
    /// clear its active query (when non-empty) and return focus to the enclosing
    /// Inspector/Git rail handle instead of yanking focus back to Chat.
    pub(super) fn dismiss_focused_inspector_search(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.file_tree_filter_input.focus_handle(cx).is_focused(window) {
            if !self.file_tree_filter_input.read(cx).value().is_empty() {
                self.file_tree_filter_input
                    .update(cx, |s, cx| s.set_value("", window, cx));
            }
            window.focus(&self.inspector_focus, cx);
            cx.notify();
            return true;
        }
        if self.workspace_search_input.focus_handle(cx).is_focused(window) {
            if !self.workspace_search_input.read(cx).value().is_empty()
                || self.workspace_search_report.is_some()
                || self.workspace_search_loading
            {
                self.workspace_search_input
                    .update(cx, |s, cx| s.set_value("", window, cx));
                self.run_workspace_search_in_background(cx);
            }
            window.focus(&self.inspector_focus, cx);
            cx.notify();
            return true;
        }
        if self
            .workspace_search_path_input
            .focus_handle(cx)
            .is_focused(window)
        {
            if !self.workspace_search_path_input.read(cx).value().is_empty() {
                self.workspace_search_path_input
                    .update(cx, |s, cx| s.set_value("", window, cx));
                self.run_workspace_search_in_background(cx);
            }
            window.focus(&self.inspector_focus, cx);
            cx.notify();
            return true;
        }
        if self.git_branch_filter_input.focus_handle(cx).is_focused(window) {
            if !self.git_branch_filter_input.read(cx).value().is_empty()
                || !self.git_branch_filter_query.is_empty()
            {
                self.git_branch_filter_query.clear();
                self.git_cursor_branch = None;
                self.git_branch_filter_input
                    .update(cx, |s, cx| s.set_value("", window, cx));
            }
            window.focus(&self.git_focus, cx);
            cx.notify();
            return true;
        }
        if self.git_diff_filter_input.focus_handle(cx).is_focused(window) {
            if !self.git_diff_filter_input.read(cx).value().is_empty()
                || !self.git_diff_filter_query.is_empty()
            {
                self.git_diff_filter_query.clear();
                self.git_diff_filter_input
                    .update(cx, |s, cx| s.set_value("", window, cx));
            }
            window.focus(&self.git_focus, cx);
            cx.notify();
            return true;
        }
        if self.git_graph_filter_input.focus_handle(cx).is_focused(window) {
            if !self.git_graph_filter_input.read(cx).value().is_empty()
                || !self.git_graph_filter_query.is_empty()
            {
                self.git_graph_filter_query.clear();
                self.git_cursor_graph = None;
                self.git_graph_filter_input
                    .update(cx, |s, cx| s.set_value("", window, cx));
                self.rebuild_graph_rows();
            }
            window.focus(&self.git_focus, cx);
            cx.notify();
            return true;
        }
        if self.diff3way_filter_input.focus_handle(cx).is_focused(window) {
            if !self.diff3way_filter_input.read(cx).value().is_empty()
                || !self.diff3way_filter_query.is_empty()
            {
                self.diff3way_filter_query.clear();
                self.diff3way_filter_input
                    .update(cx, |s, cx| s.set_value("", window, cx));
                self.rebuild_diff3way_rows();
            }
            window.focus(&self.git_focus, cx);
            cx.notify();
            return true;
        }
        if self.artifact_filter_input.focus_handle(cx).is_focused(window) {
            if !self.artifact_filter_input.read(cx).value().is_empty()
                || !self.artifact_filter_query.is_empty()
            {
                self.artifact_filter_query.clear();
                self.artifact_filter_input
                    .update(cx, |s, cx| s.set_value("", window, cx));
            }
            window.focus(&self.inspector_focus, cx);
            cx.notify();
            return true;
        }
        if self.visualizer_crate_filter_input.focus_handle(cx).is_focused(window) {
            if !self.visualizer_crate_filter_input.read(cx).value().is_empty()
                || !self.visualizer_crate_filter_query.is_empty()
            {
                self.visualizer_crate_filter_query.clear();
                self.visualizer_crate_filter_input
                    .update(cx, |s, cx| s.set_value("", window, cx));
            }
            window.focus(&self.inspector_focus, cx);
            cx.notify();
            return true;
        }
        if self.visualizer_features_filter_input.focus_handle(cx).is_focused(window) {
            if !self.visualizer_features_filter_input.read(cx).value().is_empty()
                || !self.visualizer_features_query.is_empty()
            {
                self.visualizer_features_query.clear();
                self.visualizer_features_filter_input
                    .update(cx, |s, cx| s.set_value("", window, cx));
            }
            window.focus(&self.inspector_focus, cx);
            cx.notify();
            return true;
        }
        if self.nucleus_search_input.focus_handle(cx).is_focused(window) {
            if !self.nucleus_search_input.read(cx).value().is_empty()
                || !self.visualizer_nucleus_query.is_empty()
            {
                self.visualizer_nucleus_query.clear();
                self.nucleus_search_input
                    .update(cx, |s, cx| s.set_value("", window, cx));
            }
            window.focus(&self.inspector_focus, cx);
            cx.notify();
            return true;
        }
        false
    }

    /// Whether a chat search is active — the inline Chat Find bar is open, a non-empty
    /// chat query or role filter is applied, or a legacy `/find`/`/search` prefix sits in the composer.
    pub(super) fn has_active_chat_find(&self, cx: &App) -> bool {
        self.chat_search_open
            || self.list_caches.has_chat_filter()
            || !self.chat_search_input.read(cx).value().is_empty()
            || should_clear_composer_on_chat_find_dismiss(&self.input.read(cx).value())
    }

    /// Whether the Event Log has an active text query, kind pill, or non-empty search box.
    pub(super) fn has_active_log_filter(&self, cx: &App) -> bool {
        self.list_caches.has_log_filter()
            || !self.log_search_input.read(cx).value().is_empty()
    }

    /// Esc / close button: drop the chat filter and close the inline search bar.
    /// Never clobbers an unsent draft in `self.input` (only clears `self.input`
    /// if it literally contains a legacy `/find` or `/search` command).
    pub(super) fn clear_chat_filter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let was_open = self.chat_search_open;
        self.chat_search_open = false;
        let had_search_value = !self.chat_search_input.read(cx).value().is_empty();
        if had_search_value {
            self.chat_search_input
                .update(cx, |s, cx| s.set_value("", window, cx));
        }
        let current = self.input.read(cx).value().to_string();
        let cleared_prefix = should_clear_composer_on_chat_find_dismiss(&current);
        if cleared_prefix {
            self.input.update(cx, |s, cx| s.set_value("", window, cx));
        }
        self.set_chat_filter("", cx);
        self.set_chat_role_filter(crate::model::ChatRoleFilter::All, cx);
        if was_open || had_search_value || cleared_prefix {
            cx.notify();
        }
    }

    /// Clear the inline Chat Find query & role filter while keeping the search bar open and focused.
    pub(super) fn clear_chat_search_query_keep_open(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.chat_search_input
            .update(cx, |s, cx| s.set_value("", window, cx));
        self.set_chat_filter("", cx);
        self.set_chat_role_filter(crate::model::ChatRoleFilter::All, cx);
        window.focus(&self.chat_search_input.focus_handle(cx), cx);
        cx.notify();
    }

    /// One-click titlebar light/dark toggle: switches from any dark theme into
    /// `ThemePreset::Daylight` (`Daylight Paper`), or restores `self.last_dark_preset`
    /// when currently in a light theme.
    pub(super) fn toggle_theme_polarity(&mut self, cx: &mut Context<Self>) {
        let currently_dark = theme::is_dark();
        if currently_dark && self.prefs.custom_theme.is_none() {
            if let Some(active) = self.prefs.theme_preset.filter(|p| p.is_dark()) {
                self.last_dark_preset = active;
            }
        }
        let next = next_theme_polarity_preset(currently_dark, self.last_dark_preset);
        self.prefs.theme_preset = Some(next);
        self.prefs.custom_theme = None;
        Self::apply_theme_and_typography(cx, &self.prefs);
        self.save_prefs_in_background(cx);
        self.show_toast(
            toasts::ToastKind::Success,
            format!("Theme set to {}", next.label()),
            Some(3),
            cx,
        );
        cx.refresh_windows();
        cx.notify();
    }

    /// Scroll the Chat list cleanly back to the bottom tail (used by the floating
    /// "Jump to latest" pill).
    pub(super) fn scroll_chat_to_latest(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.list_caches.chat_state().scroll_to_end();
        let (chat_state, _last) = self.list_caches.deferred_chat_scroll_end();
        window.on_next_frame(move |_, _| {
            chat_state.scroll_to_end();
        });
        cx.notify();
    }

    /// Scroll the Event Log list cleanly back to the bottom tail (used by the
    /// floating "Jump to latest" pill).
    pub(super) fn scroll_log_to_latest(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.list_caches.log_state().scroll_to_end();
        let log_state = self.list_caches.log_state().clone();
        window.on_next_frame(move |_, _| {
            log_state.scroll_to_end();
        });
        cx.notify();
    }

    /// Re-project the field and bring `chat_list_state`/`log_list_state`/
    /// `chat_message_ixs` back into agreement with the new `view.messages` — the one
    /// path every mutation that reprojects must call, so those three caches cannot
    /// drift the way `/rename`'s `reproject()`-only call left `log_list_state`
    /// under-counting (`sync-view-log-list-state-ssot`).
    ///
    /// A pure append (the common case: a command or the reload tick appending N
    /// events) is spliced — cheap, and keeps scroll position. Anything else — a
    /// wholesale field swap (`/clear`, `/resume`, or a swap this window only
    /// observes through the reload tick) or a shrink — falls back to an
    /// unconditional [`Self::resync_lists_to_projection`]. See [`is_pure_append`]
    /// for why row count alone cannot tell "grew" from "replaced".
    pub(super) fn sync_view(&mut self, events: &[Event]) {
        let old_first_ts = self.view.messages.first().map(|m| m.ts);
        let old_log_count = self.view.messages.len();

        self.reproject(events);

        match self
            .list_caches
            .splice_or_resync(old_first_ts, old_log_count, &self.view.messages)
        {
            super::list_caches::ListSyncMode::SplicedAppend => {
                // Cue on any new chat row, not on filtered growth: an active `/find`
                // must not silence a quark asking for approval or an error notice
                // followed by a trailing `status` row.
                if let Some(last_chat) = newest_new_chat_row(&self.view.messages, old_log_count) {
                    if let Some(alert) = classify_chat_alert(
                        last_chat,
                        self.view.pending_permission.is_some(),
                        &self.view.roster,
                    ) {
                        match alert {
                            ChatAlert::Error { title } => {
                                self.audio_manager
                                    .trigger_cue(crate::app::audio::AudioCue::BlockedOnHuman);
                                if self.prefs.desktop_notifications
                                    && (self.prefs.notify_on_blocked
                                        || self.prefs.notify_on_turn_finish)
                                {
                                    crate::sys::send_desktop_notification(
                                        &title,
                                        &last_chat.body,
                                        self.prefs.audio.enabled,
                                    );
                                }
                            }
                            ChatAlert::Blocked { title } => {
                                self.audio_manager
                                    .trigger_cue(crate::app::audio::AudioCue::BlockedOnHuman);
                                if self.prefs.desktop_notifications && self.prefs.notify_on_blocked {
                                    crate::sys::send_desktop_notification(
                                        &title,
                                        &last_chat.body,
                                        self.prefs.audio.enabled,
                                    );
                                }
                            }
                            ChatAlert::TurnFinish { title } => {
                                self.audio_manager
                                    .trigger_cue(crate::app::audio::AudioCue::MessageReceived);
                                self.audio_manager
                                    .trigger_cue(crate::app::audio::AudioCue::TurnFinish);
                                if self.prefs.desktop_notifications && self.prefs.notify_on_turn_finish {
                                    crate::sys::send_desktop_notification(
                                        &title,
                                        &last_chat.body,
                                        self.prefs.audio.enabled,
                                    );
                                }
                            }
                        }
                    }
                }
                if self.view.messages.len() > old_log_count {
                    self.cached_stats.borrow_mut().clear();
                    *self.cached_eval_report.borrow_mut() = None;
                }
            }
            super::list_caches::ListSyncMode::FullResync => {
                self.clear_projection_caches();
            }
        }
    }

    /// Pick a folder and open it as a workspace **in a second chamber**, leaving this
    /// one running.
    ///
    /// This is the whole reason "Open Workspace" was absent for so long: a daemon binds
    /// to one workspace at boot, so a chamber cannot repoint the running swarm at another
    /// repo. It does not have to — a chamber launched with a directory argument resolves
    /// `<dir>/.hadron/field.jsonl` itself and auto-spawns that workspace's own gluon
    /// (guarded by its own `gluon.lock`), which is exactly what an editor's "Open Folder
    /// in New Window" does. Nothing here touches the current workspace's field, roster or
    /// daemon, so the failure mode `team_for_field-misses-repo-root` warns about — a
    /// silently-empty roster — cannot be inflicted on the session already open.
    pub(super) fn open_workspace(&mut self, cx: &mut Context<Self>) {
        let is_selector = self.workspace_mode == WorkspaceMode::Selector;
        let show_console = self.prefs.show_console_window;
        let rx = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Open workspace".into()),
        });
        cx.spawn(async move |this, cx| {
            // Same two-step as `pick_avatar_image`: gpui's portal-backed picker first,
            // then a subprocess dialog for WSL, where there is usually no portal. Only
            // `NoPicker` earns that second dialog — treating a cancel as "no picker" is
            // what made Cancel pop a second folder browser.
            let picked = match widgets::classify_pick(rx.await.ok().and_then(|r| r.ok())) {
                widgets::Picked::Path(p) => Some(p),
                widgets::Picked::Cancelled => return,
                widgets::Picked::NoPicker => {
                    cx.background_spawn(async { widgets::fallback_pick_directory() }).await
                }
            };
            let Some(dir) = picked else {
                eprintln!("chamber: no folder chosen (or no picker available)");
                return;
            };
            match std::env::current_exe() {
                Ok(exe) => {
                    if let Err(e) = crate::sys::spawn_with_console_pref(&exe, [&dir], show_console) {
                        eprintln!("chamber: failed to open a chamber for {dir}: {e}");
                    } else if is_selector {
                        let _ = this.update(cx, |_chamber, cx| cx.quit());
                    }
                }
                Err(e) => eprintln!("chamber: cannot locate our own binary to relaunch: {e}"),
            }
        })
        .detach();
    }

    /// Open a folder picker rooted at a WSL distribution's `$HOME` directory
    /// (`\\wsl.localhost\<distro>\home\<user>`) and launch the selected folder in Hadron.
    pub(super) fn open_wsl_distro_picker(&mut self, distro: String, cx: &mut Context<Self>) {
        let is_selector = self.workspace_mode == WorkspaceMode::Selector;
        let show_console = self.prefs.show_console_window;
        cx.spawn(async move |this, cx| {
            let picked = cx
                .background_spawn(async move {
                    let unc_home = crate::wsl::resolve_wsl_home_unc_path(&distro);
                    widgets::pick_directory_at(Some(&unc_home))
                })
                .await;
            let Some(dir) = picked else {
                return;
            };
            match std::env::current_exe() {
                Ok(exe) => {
                    if let Err(e) = crate::sys::spawn_with_console_pref(&exe, [&dir], show_console) {
                        let _ = this.update(cx, |chamber, cx| {
                            chamber.toast_manager.push(
                                ToastKind::Error,
                                format!("Failed to open {dir}: {e}"),
                                Some(3),
                            );
                            cx.notify();
                        });
                    } else if is_selector {
                        let _ = this.update(cx, |_chamber, cx| cx.quit());
                    } else {
                        let _ = this.update(cx, |chamber, cx| {
                            chamber.project_switcher_open = false;
                            chamber.toast_manager.push(
                                ToastKind::Success,
                                format!("Opened {dir} in new chamber window"),
                                Some(3),
                            );
                            cx.notify();
                        });
                    }
                }
                Err(e) => eprintln!("chamber: cannot locate our own binary to relaunch: {e}"),
            }
        })
        .detach();
    }

    pub(super) fn next_github_refresh_seq(&mut self) -> u64 {
        self.github_refresh_seq = self.github_refresh_seq.wrapping_add(1);
        self.github_refresh_seq
    }

    /// Clears all cached remote/GitHub monitor state and invalidates any in-flight refresh.
    pub(super) fn reset_github_monitor_state(&mut self) {
        self.next_github_refresh_seq();
        clear_github_monitor_fields(
            &mut self.git_remote_info,
            &mut self.github_issues,
            &mut self.github_prs,
            &mut self.github_actions,
            &mut self.github_security_alerts,
            &mut self.github_status_msg,
            &mut self.github_refresh_in_flight_seq,
            &mut self.last_github_refresh,
        );
    }

    /// Asynchronously refresh local repository health, git remote tracking, GitHub Actions, Security Alerts, and Issues/PRs.
    pub(super) fn refresh_remote_and_github(&mut self, cx: &mut Context<Self>) {
        let repo_root = crate::vcs::repo_root_of(&self.path).to_path_buf();
        let seq = self.next_github_refresh_seq();
        self.github_refresh_in_flight_seq = Some(seq);
        self.last_github_refresh = Some(std::time::Instant::now());
        self.github_status_msg = Some("Refreshing remote & GitHub...".to_string());
        let repo_bg = repo_root.clone();
        cx.spawn(async move |this, cx| {
            let (health, remote_info, issues_res, prs_res, actions_res, alerts_res) = cx
                .background_executor()
                .spawn(async move {
                    let health = hadron_gatekeeper::RepoMonitor::check_repo(&repo_bg);
                    let remote_info = crate::vcs::get_remote_tracking_info(&repo_bg);
                    let issues_res = crate::vcs::fetch_github_issues(&repo_bg);
                    let prs_res = crate::vcs::fetch_github_prs(&repo_bg);
                    let actions_res = crate::vcs::fetch_github_actions(&repo_bg);
                    let alerts_res = crate::vcs::fetch_github_security_alerts(
                        &repo_bg,
                        remote_info.repo_slug.as_deref(),
                    );
                    (health, remote_info, issues_res, prs_res, actions_res, alerts_res)
                })
                .await;

            let _ = this.update(cx, |chamber, cx| {
                if chamber.github_refresh_in_flight_seq == Some(seq) {
                    chamber.github_refresh_in_flight_seq = None;
                }
                let current_root = crate::vcs::repo_root_of(&chamber.path);
                if !should_apply_github_refresh(
                    chamber.github_refresh_seq,
                    seq,
                    current_root,
                    &repo_root,
                ) {
                    return;
                }
                chamber.last_github_refresh = Some(std::time::Instant::now());
                chamber.repo_health_report = Some(health);
                chamber.git_remote_info = Some(remote_info);
                apply_github_refresh_results(
                    &mut chamber.github_issues,
                    &mut chamber.github_prs,
                    &mut chamber.github_actions,
                    &mut chamber.github_security_alerts,
                    &mut chamber.github_status_msg,
                    issues_res,
                    prs_res,
                    actions_res,
                    alerts_res,
                );
                cx.notify();
            });
        })
        .detach();
    }

    /// Fetch full GitHub issue details off-thread via `gh` and dispatch `@orchestrator`.
    pub(super) fn dispatch_github_issue(
        &mut self,
        number: u64,
        title: String,
        cx: &mut Context<Self>,
    ) {
        let repo_root = crate::vcs::repo_root_of(&self.path).to_path_buf();
        self.github_status_msg = Some(format!("Fetching issue #{number} details..."));
        cx.notify();
        cx.spawn(async move |this, cx| {
            let title_bg = title.clone();
            let detail = cx
                .background_executor()
                .spawn(async move {
                    crate::vcs::fetch_github_issue_detail(&repo_root, number).unwrap_or_else(|_| {
                        crate::vcs::GitHubIssueDetail {
                            number,
                            title: title_bg,
                            body: String::new(),
                            url: String::new(),
                            labels: Vec::new(),
                        }
                    })
                })
                .await;

            let _ = this.update(cx, |chamber, cx| {
                chamber.github_status_msg = None;
                chamber.chat_tab = ChatTab::Chat;
                let prompt = crate::vcs::format_issue_dispatch_prompt(&detail);
                chamber.post_chat_message(Actor::Human, prompt, cx);
            });
        })
        .detach();
    }

    /// Fetch GitHub PR review comments & failing checks off-thread via `gh` and dispatch `@orchestrator`.
    pub(super) fn dispatch_github_pr_review(
        &mut self,
        number: u64,
        title: String,
        cx: &mut Context<Self>,
    ) {
        let repo_root = crate::vcs::repo_root_of(&self.path).to_path_buf();
        self.github_status_msg = Some(format!("Fetching PR #{number} review context..."));
        cx.notify();
        cx.spawn(async move |this, cx| {
            let title_bg = title.clone();
            let ctx = cx
                .background_executor()
                .spawn(async move {
                    crate::vcs::fetch_github_pr_review_context(&repo_root, number).unwrap_or_else(
                        |_| crate::vcs::GitHubPrReviewContext {
                            number,
                            title: title_bg,
                            body: String::new(),
                            url: String::new(),
                            head_ref: String::new(),
                            review_comments: Vec::new(),
                            failing_checks: Vec::new(),
                        },
                    )
                })
                .await;

            let _ = this.update(cx, |chamber, cx| {
                chamber.github_status_msg = None;
                chamber.chat_tab = ChatTab::Chat;
                let prompt = crate::vcs::format_pr_review_dispatch_prompt(&ctx);
                chamber.post_chat_message(Actor::Human, prompt, cx);
            });
        })
        .detach();
    }

    /// Post a chat message from `from` and reveal it. The shared tail of every
    /// command that *speaks*, so the chat-list bookkeeping has one home rather than
    /// one copy per command.
    ///
    /// **`from` is the whole safety story.** `Actor::Human` requests turns:
    /// `router::next_pending` skips `to: None` events, so an unaddressed human
    /// message reaches quarks only through `engine::unaddressed_message_targets`,
    /// which resolves `@mentions` in the body — which is exactly what the skill
    /// commands want. `Actor::Gluon` with no `@mention` in the body reaches nobody
    /// at all, and that is the channel `/help` and `/skills` print on: visible in
    /// the chat, no seat woken, no tokens spent.
    ///
    /// The append itself goes through [`Self::append_and_reload`] rather than
    /// calling `io::append_event` again here — one write path into the field, which
    /// (via [`Self::sync_view`]) is also the one place that keeps
    /// `chat_message_ixs`/`chat_list_state` in step with it.
    pub(super) fn post_chat_message(&mut self, from: Actor, body: String, cx: &mut Context<Self>) {
        self.post_chat_event(build_chat_message_event(from, body), cx);
    }

    /// A human message posted by a skill slash command, carrying the skill id as data
    /// (`Event::skill`) so the engine runs the procedure the human chose rather than
    /// whichever trigger word it finds first in the prose.
    pub(super) fn post_skill_command_message(&mut self, skill: &str, body: String, cx: &mut Context<Self>) {
        self.post_chat_event(
            Event::new(Actor::Human, None, Kind::Message { body }).with_skill(skill),
            cx,
        );
    }

    fn post_chat_event(&mut self, event: Event, cx: &mut Context<Self>) {
        self.append_and_reload(event, cx);
        self.list_caches.scroll_both_to_end();
        cx.notify();
    }

    /// Persist user preferences on GPUI's background executor so UI interactions never block on disk.
    ///
    /// Monotonic generation sequencing and mutex serialization coalesce superseded snapshots and
    /// prevent an older background write from finishing last and overwriting newer preferences.
    pub(super) fn save_prefs_in_background(&self, cx: &mut Context<Self>) {
        let prefs = self.prefs.clone();
        let generation = PREFS_SAVE_COORDINATOR.next_generation();
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    PREFS_SAVE_COORDINATOR.save_if_latest(generation, || config::save(&prefs))
                })
                .await;
            if let Err(e) = res {
                let _ = this.update(cx, |chamber, cx| {
                    chamber.post_chat_message(
                        Actor::Gluon,
                        format!("Failed to save preferences: {e}"),
                        cx,
                    );
                });
            }
        })
        .detach();
    }

    pub(super) fn apply_cached_custom_themes(
        &mut self,
        themes: Vec<config::ThemeDefinition>,
    ) -> bool {
        if self.cached_custom_themes == themes {
            return false;
        }
        self.cached_custom_themes = themes;
        self.theme_preset_select_key = None;
        true
    }

    pub(super) fn upsert_cached_custom_theme(&mut self, theme_def: config::ThemeDefinition) {
        if upsert_custom_theme_in_cache(&mut self.cached_custom_themes, theme_def) {
            self.theme_preset_select_key = None;
        }
    }

    pub(super) fn refresh_custom_themes_in_background(&self, cx: &mut Context<Self>) {
        let field_path = self.path.clone();
        cx.spawn(async move |this, cx| {
            let themes = cx
                .background_executor()
                .spawn(async move { theme::load_custom_themes_for_field(Some(&field_path)) })
                .await;
            let _ = this.update(cx, |chamber, cx| {
                if chamber.apply_cached_custom_themes(themes) {
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub(super) fn save_custom_theme_in_background(
        &self,
        theme_def: config::ThemeDefinition,
        cx: &mut Context<Self>,
    ) {
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move { theme::save_custom_theme(&theme_def) })
                .await;
            if let Err(e) = res {
                let _ = this.update(cx, |chamber, cx| {
                    chamber.post_chat_message(
                        Actor::Gluon,
                        format!("Failed to save custom theme: {e}"),
                        cx,
                    );
                });
            }
        })
        .detach();
    }

    pub(super) fn create_custom_theme_from(
        &mut self,
        mut new_theme: config::ThemeDefinition,
        base_name: &str,
        cx: &mut Context<Self>,
    ) -> config::ThemeDefinition {
        new_theme.id = format!("custom-{}", chrono::Utc::now().timestamp());
        new_theme.name = theme::next_available_theme_name(base_name, &self.cached_custom_themes);
        self.upsert_cached_custom_theme(new_theme.clone());
        self.save_custom_theme_in_background(new_theme.clone(), cx);
        self.prefs.custom_theme = Some(new_theme.clone());
        self.prefs.theme_preset = None;
        new_theme
    }


    /// Cycle the chat column's tab (Chat/Log/Stats) by `delta`, wrapping.
    pub(super) fn cycle_chat_tab(&mut self, delta: isize, cx: &mut Context<Self>) {
        let n = ChatTab::ALL.len() as isize;
        let cur = self.chat_tab.index() as isize;
        self.chat_tab = ChatTab::from_index((cur + delta).rem_euclid(n) as usize);
        cx.notify();
    }

    /// Cycle the roster rail's filter tab (Active/All) by `delta`, wrapping.
    pub(super) fn cycle_roster_tab(&mut self, delta: isize, cx: &mut Context<Self>) {
        let n = RosterTab::ALL.len() as isize;
        let cur = self.roster_tab.index() as isize;
        self.roster_tab = RosterTab::from_index((cur + delta).rem_euclid(n) as usize);
        cx.notify();
    }

    /// Select a specific roster filter tab.
    pub(super) fn select_roster_tab(&mut self, tab: RosterTab, cx: &mut Context<Self>) {
        self.roster_tab = tab;
        cx.notify();
    }

    /// Cycle the right rail's tab (Terminal/Files/Changes/Plan/Tasks) by `delta`, wrapping.
    pub(super) fn cycle_inspector_tab(&mut self, delta: isize, cx: &mut Context<Self>) {
        let n = RightRailTab::ALL.len() as isize;
        let cur = self.right_rail_tab.index() as isize;
        self.right_rail_tab = RightRailTab::from_index((cur + delta).rem_euclid(n) as usize);
        cx.notify();
    }

    /// Cycle the Git rail's subtab (Branches/Worktrees/Graph/Delegation) by `delta`, wrapping.
    pub(super) fn cycle_git_subtab(&mut self, delta: isize, cx: &mut Context<Self>) {
        if self.right_rail_tab != RightRailTab::Git {
            self.right_rail_tab = RightRailTab::Git;
        }
        let n = GitSubtab::ALL.len() as isize;
        let cur = self.git_subtab.index() as isize;
        self.git_subtab = GitSubtab::from_index((cur + delta).rem_euclid(n) as usize);
        cx.notify();
    }

    /// Select a specific Git rail subtab.
    pub(super) fn select_git_subtab(&mut self, subtab: GitSubtab, cx: &mut Context<Self>) {
        if self.right_rail_tab != RightRailTab::Git {
            self.right_rail_tab = RightRailTab::Git;
        }
        self.git_subtab = subtab;
        if matches!(subtab, GitSubtab::Worktrees | GitSubtab::Branches) {
            self.refresh_git_worktrees(cx);
        }
        cx.notify();
    }

    /// Triage card's "Inspect 3-Way Diff": open `Git → 3-Way` and select `quark`'s
    /// newest `quark/<id>/<ulid>` branch (falling back to a background `list_branches`
    /// scan if the Git rail has not populated `git_branches` yet). The branch diff is
    /// computed off the UI thread (unlike `select_branch`, a click path).
    pub(super) fn inspect_gate_branch(&mut self, quark: &str, cx: &mut Context<Self>) {
        self.prefs.inspector_collapsed = false;
        self.select_git_subtab(GitSubtab::Diff3Way, cx);
        let prefix = format!("quark/{quark}/");
        let cached_branch = self
            .git_branches
            .as_deref()
            .unwrap_or(&[])
            .iter()
            .filter(|b| b.name.starts_with(&prefix))
            .max_by(|a, b| a.name.cmp(&b.name))
            .map(|b| b.name.clone());
        if let Some(ref branch) = cached_branch {
            if self.git_selected_branch.as_deref() == Some(branch.as_str()) {
                return;
            }
        }
        let root = crate::vcs::repo_root_of(&self.path).to_path_buf();
        cx.spawn(async move |this, cx| {
            let resolved = cx
                .background_executor()
                .spawn(async move {
                    let base = hadron_gluon::worktree::default_branch(&root);
                    let branch = match cached_branch {
                        Some(b) => Some(b),
                        None => crate::vcs::list_branches(&root, &base)
                            .into_iter()
                            .filter(|b| b.name.starts_with(&prefix))
                            .max_by(|a, b| a.name.cmp(&b.name))
                            .map(|b| b.name),
                    };
                    let branch = branch?;
                    let diff = crate::vcs::branch_diff(&root, &base, &branch);
                    Some((base, branch, diff))
                })
                .await;
            let Some((base, branch, diff)) = resolved else {
                return;
            };
            let _ = this.update(cx, |chamber, cx| {
                chamber.git_base_branch = base;
                if chamber.git_selected_branch.as_deref() != Some(branch.as_str()) {
                    chamber.git_branch_diff = diff;
                    chamber.git_branch_open_ixs.clear();
                    chamber.git_selected_branch = Some(branch);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Move cursor selection in the active Git rail subtab.
    pub(super) fn move_git_selection(&mut self, delta: isize, cx: &mut Context<Self>) {
        if self.right_rail_tab != RightRailTab::Git {
            self.right_rail_tab = RightRailTab::Git;
        }
        match self.git_subtab {
            GitSubtab::Branches => {
                let len = self.visible_branches().len();
                if len == 0 {
                    self.git_cursor_branch = None;
                    return;
                }
                let next = match self.git_cursor_branch {
                    None if delta >= 0 => 0,
                    None => len - 1,
                    Some(cur) => (cur as isize + delta).rem_euclid(len as isize) as usize,
                };
                self.git_cursor_branch = Some(next);
            }
            GitSubtab::Worktrees => {
                let len = self.git_worktrees.as_ref().map(|w| w.len()).unwrap_or(0);
                if len == 0 {
                    self.git_cursor_worktree = None;
                    return;
                }
                let next = match self.git_cursor_worktree {
                    None if delta >= 0 => 0,
                    None => len - 1,
                    Some(cur) => (cur as isize + delta).rem_euclid(len as isize) as usize,
                };
                self.git_cursor_worktree = Some(next);
            }
            GitSubtab::Graph => {
                let len = self.git_graph_rows.len();
                if len == 0 {
                    self.git_cursor_graph = None;
                    return;
                }
                let next = match self.git_cursor_graph {
                    None if delta >= 0 => 0,
                    None => len - 1,
                    Some(cur) => (cur as isize + delta).rem_euclid(len as isize) as usize,
                };
                self.git_cursor_graph = Some(next);
                self.git_graph_list.scroll_to_reveal_item(next);
            }
            GitSubtab::Changes | GitSubtab::Diff3Way | GitSubtab::Remote => {}
        }
        cx.notify();
    }

    /// Open or inspect the currently highlighted Git item (equivalent to clicking it).
    pub(super) fn open_git_selection(&mut self, cx: &mut Context<Self>) {
        if self.right_rail_tab != RightRailTab::Git {
            self.right_rail_tab = RightRailTab::Git;
        }
        match self.git_subtab {
            GitSubtab::Branches => {
                if let Some(ix) = self.git_cursor_branch {
                    if let Some(name) = self
                        .visible_branches()
                        .get(ix)
                        .map(|branch| branch.name.clone())
                    {
                        self.select_branch(name, cx);
                        cx.notify();
                    }
                }
            }
            GitSubtab::Worktrees => {
                if let Some(ix) = self.git_cursor_worktree {
                    if let Some(wt) = self.git_worktrees.as_ref().and_then(|w| w.get(ix)) {
                        if let Some(name) = Self::worktree_selects_branch(wt) {
                            self.select_branch(name, cx);
                            cx.notify();
                        }
                    }
                }
            }
            GitSubtab::Graph => {
                if let Some(ix) = self.git_cursor_graph {
                    if let Some(row) = self.git_graph_rows.get(ix).map(|d| &d.row) {
                        if let Some(hash) = &row.hash {
                            let full_hash = row.full_hash.clone().unwrap_or_else(|| hash.clone());
                            self.select_commit(full_hash, cx);
                            cx.notify();
                        }
                    }
                }
            }
            GitSubtab::Changes | GitSubtab::Diff3Way | GitSubtab::Remote => {}
        }
    }

    /// Add a new terminal tab and focus it.
    pub(super) fn add_terminal(&mut self, cx: &mut Context<Self>) {
        let dims = self
            .terminal_px
            .get()
            .map(|(_, _, w, h)| term_dims((w, h)))
            .unwrap_or((80, 24));
        let root = crate::vcs::repo_root_of(&self.path).to_path_buf();
        let custom_shell = self.prefs.terminal_shell.as_deref();
        let scrollback = self.prefs.terminal_scrollback;
        let title = crate::pty::terminal_tab_title(&root, custom_shell, self.terminals.len() + 1);
        match crate::pty::PtyTerminal::new_with_options(&root, dims.0, dims.1, custom_shell, scrollback) {
            Ok(mut term) => {
                term.title = title.clone();
                self.terminals.push(TerminalTab {
                    title,
                    term: Some(term),
                    error: None,
                });
            }
            Err(err) => {
                self.terminals.push(TerminalTab {
                    title,
                    term: None,
                    error: Some(err),
                });
            }
        }
        self.active_terminal_index = self.terminals.len().saturating_sub(1);
        self.terminal_warmup = 20;
        self.right_rail_tab = RightRailTab::Terminal;
        cx.notify();
    }

    /// Select the terminal tab at `index`.
    pub(super) fn select_terminal(&mut self, index: usize, cx: &mut Context<Self>) {
        if self.terminals.is_empty() {
            self.active_terminal_index = 0;
        } else {
            self.active_terminal_index = index.min(self.terminals.len() - 1);
        }
        cx.notify();
    }

    /// Close the terminal tab at `index` with safe fallback index clamping.
    pub(super) fn close_terminal(&mut self, index: usize, cx: &mut Context<Self>) {
        if index < self.terminals.len() {
            self.terminals.remove(index);
        }

        if self.terminals.is_empty() {
            self.add_terminal(cx);
            return;
        } else {
            if index < self.active_terminal_index {
                self.active_terminal_index = self.active_terminal_index.saturating_sub(1);
            } else if self.active_terminal_index >= self.terminals.len() {
                self.active_terminal_index = self.terminals.len() - 1;
            }
        }
        cx.notify();
    }

    /// Switch to the next terminal tab.
    pub(super) fn next_terminal_tab(&mut self, cx: &mut Context<Self>) {
        if !self.terminals.is_empty() {
            let next = (self.active_terminal_index + 1) % self.terminals.len();
            self.select_terminal(next, cx);
        }
    }

    /// Switch to the previous terminal tab.
    pub(super) fn prev_terminal_tab(&mut self, cx: &mut Context<Self>) {
        if !self.terminals.is_empty() {
            let prev = if self.active_terminal_index == 0 {
                self.terminals.len() - 1
            } else {
                self.active_terminal_index - 1
            };
            self.select_terminal(prev, cx);
        }
    }

    /// `ToggleFocus`: move keyboard focus between the chat input and the
    /// terminal. If the terminal already has focus, this returns focus to chat —
    /// that direction reads live focus state (`FocusHandle::is_focused`), which a
    /// pure function of `right_rail_tab` alone cannot see. Otherwise it moves
    /// *toward* the terminal, using [`toggle_focus_target`] to decide whether the
    /// right rail needs to switch to the Terminal tab first — so one press
    /// always reaches the terminal, and a second press always returns to chat.
    pub(super) fn toggle_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let is_terminal_focused = self.terminal_focus.is_focused(window)
            || (self.right_rail_tab == RightRailTab::Terminal && !self.input.focus_handle(cx).is_focused(window));
        let target = if is_terminal_focused {
            FocusTarget::Chat
        } else {
            let (target, switch_rail_to_terminal) = toggle_focus_target(self.right_rail_tab);
            if switch_rail_to_terminal {
                self.right_rail_tab = RightRailTab::Terminal;
            }
            target
        };
        match target {
            FocusTarget::Terminal => window.focus(&self.terminal_focus, cx),
            FocusTarget::Chat => window.focus(&self.input.focus_handle(cx), cx),
        }
        cx.notify();
    }

    /// Focus the chat input prompt from anywhere in the application (Cmd+L / Ctrl+L).
    /// Switches to the Chat tab if currently on Log or Stats.
    pub(super) fn focus_chat_input(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.chat_tab != ChatTab::Chat {
            self.chat_tab = ChatTab::Chat;
        }
        window.focus(&self.input.focus_handle(cx), cx);
        cx.notify();
    }

    /// Toggle the quick project switcher overlay (Ctrl+O / Cmd+O / /projects).
    pub(super) fn toggle_project_switcher(&mut self, cx: &mut Context<Self>) {
        self.project_switcher_open = !self.project_switcher_open;
        if self.project_switcher_open {
            self.refresh_wsl_distros_in_background(cx);
        }
        cx.notify();
    }

    /// Toggle the Keyboard Shortcuts legend overlay (Ctrl+/ / Cmd+/).
    pub(super) fn toggle_shortcuts(&mut self, cx: &mut Context<Self>) {
        self.shortcuts_open = toggle_shortcuts_open(self.shortcuts_open);
        cx.notify();
    }

    /// Returns true if any full-window modal/overlay is currently open.
    pub(super) fn has_open_modal_overlay(&self) -> bool {
        self.settings_open
            || self.info_panel.is_some()
            || self.about_open
            || self.changelog_open
            || self.app_menu_open
            || self.process_manager_open
            || self.repl_overlay_open
            || self.project_switcher_open
            || self.shortcuts_open
    }

    /// Closes all open full-window modals/overlays, returning `true` if any was open.
    pub(super) fn close_open_modal_overlays(&mut self) -> bool {
        if !self.has_open_modal_overlay() {
            return false;
        }
        self.settings_open = false;
        self.info_panel = None;
        self.about_open = false;
        self.changelog_open = false;
        self.app_menu_open = false;
        self.process_manager_open = false;
        self.repl_overlay_open = false;
        self.project_switcher_open = false;
        dismiss_shortcuts_overlay(&mut self.shortcuts_open);
        true
    }

    /// Global keyboard dismiss (Escape): drops active completions, closes open modals
    /// and overlays, closes file previews, or restores focus to the main chat input.
    pub(super) fn handle_escape_dismiss(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.completion.take().is_some() {
            cx.notify();
            return;
        }
        if self.close_open_modal_overlays() {
            cx.notify();
            return;
        }
        if self.file_tree_pending_op.take().is_some() {
            cx.notify();
            return;
        }
        if self.file_tree_open.is_some() {
            self.close_open_file(cx);
            return;
        }
        if self.terminal_focus.is_focused(window) {
            return;
        }
        if self.dismiss_focused_inspector_search(window, cx) {
            return;
        }
        if self.chat_tab == ChatTab::Chat && self.has_active_chat_find(cx) {
            self.clear_chat_filter(window, cx);
        } else if self.chat_tab == ChatTab::Log && self.has_active_log_filter(cx) {
            self.clear_log_filter(window, cx);
            return;
        }
        window.focus(&self.input.focus_handle(cx), cx);
        cx.notify();
    }

    /// Open Right Rail -> File Tree -> Workspace Search (`Ctrl+Shift+F` / `Cmd+Shift+F`)
    /// and focus the code search input.
    pub(super) fn focus_workspace_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.prefs.inspector_collapsed {
            self.prefs.inspector_collapsed = false;
            self.save_prefs_in_background(cx);
        }
        if self.file_tree_open.is_some() {
            let _ = self.next_file_tree_open_seq();
            self.parsed_markdown.borrow_mut().remove(&usize::MAX);
            self.file_tree_open = None;
            self.file_tree_open_highlight_line = None;
            self.file_tree_previous_tab = None;
        }
        self.right_rail_tab = RightRailTab::FileTree;
        self.file_tree_mode = FileTreeMode::Search;
        window.focus(&self.workspace_search_input.focus_handle(cx), cx);
        if !self.workspace_search_input.read(cx).value().trim().is_empty()
            && self.workspace_search_report.is_none()
        {
            self.run_workspace_search_in_background(cx);
        } else {
            cx.notify();
        }
    }

    pub(super) fn next_workspace_search_seq(&mut self) -> u64 {
        self.workspace_search_seq = self.workspace_search_seq.wrapping_add(1);
        self.workspace_search_cancel_seq
            .store(self.workspace_search_seq, std::sync::atomic::Ordering::Release);
        self.workspace_search_seq
    }

    /// Debounced variant used on `InputEvent::Change` so rapid typing (`p` -> `pl` -> `pla` -> `plan`)
    /// cancels intermediate keystrokes before starting a filesystem walk.
    pub(super) fn run_workspace_search_debounced(&mut self, cx: &mut Context<Self>) {
        self.run_workspace_search_with_delay(workspace_search_delay(false), cx);
    }

    /// Immediate variant used on `PressEnter`, option toggles (`Aa` / `.*`), and Clear buttons.
    pub(super) fn run_workspace_search_in_background(&mut self, cx: &mut Context<Self>) {
        self.run_workspace_search_with_delay(workspace_search_delay(true), cx);
    }

    /// Execute a jailed, bounded, cooperatively cancellable full-text/regex code search
    /// strictly off the GPUI UI thread via `cx.background_executor()`, discarding stale
    /// in-flight completions.
    fn run_workspace_search_with_delay(
        &mut self,
        delay: std::time::Duration,
        cx: &mut Context<Self>,
    ) {
        let query = self.workspace_search_input.read(cx).value().trim().to_string();
        let path_filter = self
            .workspace_search_path_input
            .read(cx)
            .value()
            .trim()
            .to_string();
        let seq = self.next_workspace_search_seq();
        if query.is_empty() {
            self.workspace_search_loading = false;
            self.workspace_search_report = None;
            self.workspace_search_collapsed_files.clear();
            cx.notify();
            return;
        }

        let repo_root = crate::vcs::repo_root_of(&self.path).to_path_buf();
        let opts = crate::workspace_io::WorkspaceSearchOptions {
            query,
            case_sensitive: self.workspace_search_case_sensitive,
            use_regex: self.workspace_search_use_regex,
            path_filter,
            max_matches: crate::workspace_io::WORKSPACE_SEARCH_DEFAULT_MAX_MATCHES,
        };
        self.workspace_search_loading = true;
        cx.notify();

        let repo_bg = repo_root.clone();
        let cancel_bg = self.workspace_search_cancel_seq.clone();
        cx.spawn(async move |this, cx| {
            if !delay.is_zero() {
                cx.background_executor().timer(delay).await;
                if cancel_bg.load(std::sync::atomic::Ordering::Acquire) != seq {
                    return;
                }
            }
            let maybe_report = cx
                .background_executor()
                .spawn(async move {
                    crate::workspace_io::search_workspace_files_cancellable(
                        &repo_bg,
                        &opts,
                        &cancel_bg,
                        seq,
                    )
                })
                .await;
            let Some(report) = maybe_report else {
                return;
            };
            let _ = this.update(cx, |chamber, cx| {
                let current_root = crate::vcs::repo_root_of(&chamber.path);
                if !should_apply_workspace_search(
                    chamber.workspace_search_seq,
                    seq,
                    current_root,
                    &repo_root,
                ) {
                    return;
                }
                if chamber
                    .workspace_search_report
                    .as_ref()
                    .map(|prev| prev.query.as_str())
                    != Some(report.query.as_str())
                {
                    chamber.workspace_search_collapsed_files.clear();
                }
                chamber.workspace_search_loading = false;
                chamber.workspace_search_report = Some(report);
                chamber
                    .workspace_search_scroll
                    .set_offset(gpui::point(px(0.0), px(0.0)));
                cx.notify();
            });
        })
        .detach();
    }

    /// Close the currently open file preview in the File Tree inspector tab,
    /// returning to the previously active tab (e.g. Plans, Changes) if recorded.
    pub(super) fn close_open_file(&mut self, cx: &mut Context<Self>) {
        let _ = self.next_file_tree_open_seq();
        self.parsed_markdown.borrow_mut().remove(&usize::MAX);
        self.file_tree_open = None;
        self.file_tree_open_highlight_line = None;
        if let Some(prev) = self.file_tree_previous_tab.take() {
            self.right_rail_tab = prev;
        }
        cx.notify();
    }

    /// Cycle the Stats time window by `delta`. Only meaningful on the Stats chat tab,
    /// so it is a deliberate no-op elsewhere (the key is never surprising).
    pub(super) fn cycle_stats_window(&mut self, delta: isize, cx: &mut Context<Self>) {
        if self.chat_tab != ChatTab::Stats {
            return;
        }
        let n = StatsWindow::ALL.len() as isize;
        let cur = StatsWindow::ALL
            .iter()
            .position(|w| *w == self.stats_window)
            .unwrap_or(0) as isize;
        self.stats_window = StatsWindow::ALL[(cur + delta).rem_euclid(n) as usize];
        cx.notify();
    }

    /// Move the roster keyboard cursor by `delta`, wrapping. A first press with no
    /// current selection lands on the top row (down) or bottom row (up).
    pub(super) fn move_quark_selection(&mut self, delta: isize, cx: &mut Context<Self>) {
        let len = self.view.roster.len();
        if len == 0 {
            self.selected_quark_ix = None;
            return;
        }
        let next = match self.selected_quark_ix {
            None if delta >= 0 => 0,
            None => len - 1,
            Some(cur) => (cur as isize + delta).rem_euclid(len as isize) as usize,
        };
        self.selected_quark_ix = Some(next);
        cx.notify();
    }

    /// Open the info panel for the keyboard-selected quark — the keyboard equivalent
    /// of clicking a roster row.
    pub(super) fn open_selected_quark(&mut self, cx: &mut Context<Self>) {
        if let Some(id) = self.selected_quark_ix.and_then(|ix| self.view.roster.get(ix)).map(|r| r.id.clone()) {
            self.open_quark_info(id, InfoTab::Home, cx);
        }
    }

    pub(super) fn handle_context_menu_action(&mut self, action: ContextMenuAction, cx: &mut Context<Self>) {
        match action {
            ContextMenuAction::QuarkInfo(id) => {
                // Each open starts at the top section, not wherever the last panel left off.
                self.open_quark_info(id, InfoTab::Home, cx);
            }
            ContextMenuAction::ToggleQuark(id) => {
                self.toggle_quark_enabled(&id, cx);
            }
            ContextMenuAction::AdoptQuark(id) => {
                self.adopt_quark(&id, cx);
            }
            ContextMenuAction::RemoveQuark(id) => {
                self.remove_quark(&id, cx);
            }
            ContextMenuAction::RestartQuark(id) => {
                self.reboot_quark(&id, cx);
            }
            ContextMenuAction::SetFlavor(id, flavor) => {
                let qid = QuarkId::new(&id);
                // Apply to a legacy seat if present, else record the role as a per-repo
                // override (a catalogue quark keeps its definition; only its role here
                // changes). Trial on a clone so the "≥1 orchestrator" guard is checked
                // against the RESOLVED team before committing.
                let mut trial = self.team.clone();
                if flavor == hadron_lattice::Flavor::Orchestrator {
                    apply_orchestrator_exclusivity(&mut trial, &self.global, &qid);
                }
                if let Some(seat) = trial.quarks.iter_mut().find(|s| s.id == qid) {
                    seat.flavor = flavor.clone();
                } else if let Some(ov) = trial.roster.iter_mut().find(|o| o.id == qid) {
                    ov.flavor = Some(flavor.clone());
                } else {
                    trial.roster.push(SeatOverride {
                        enabled: Some(true),
                        flavor: Some(flavor.clone()),
                        ..SeatOverride::role(qid.clone())
                    });
                }
                let orchestrators = resolve_team(&trial, &self.global)
                    .quarks
                    .iter()
                    .filter(|s| s.flavor == hadron_lattice::Flavor::Orchestrator)
                    .count();
                if orchestrators > 0 {
                    self.team = trial;
                    self.save_repo_team(cx);
                } else {
                    eprintln!(
                        "Refusing to change flavor of {id}: cannot have zero orchestrators."
                    );
                }
            }
            ContextMenuAction::OpenFile(path) => {
                self.open_workspace_file_in_background(path, true, cx);
            }
            ContextMenuAction::CopyPath(path) => {
                crate::sys::copy_to_system_clipboard(&path);
                cx.write_to_clipboard(gpui::ClipboardItem::new_string(path));
                self.toast_manager.push(
                    ToastKind::Success,
                    "Copied path to clipboard".to_string(),
                    Some(2),
                );
            }
            ContextMenuAction::CopyText(text) => {
                crate::sys::copy_to_system_clipboard(&text);
                cx.write_to_clipboard(gpui::ClipboardItem::new_string(text));
                self.toast_manager.push(
                    ToastKind::Success,
                    "Copied to clipboard".to_string(),
                    Some(2),
                );
            }
            ContextMenuAction::PromoteToNucleus { slug, fact, description } => {
                let repo = crate::vcs::repo_root_of(&self.path).to_path_buf();
                let req = hadron_lattice::promoter::PromotionRequest {
                    slug,
                    description,
                    fact,
                    note_type: Some("project".to_string()),
                };
                cx.spawn(async move |this, cx| {
                    let res = cx
                        .background_executor()
                        .spawn(async move { hadron_lattice::promoter::promote_to_note(&repo, &req) })
                        .await;
                    let _ = this.update(cx, |chamber, cx| {
                        match res {
                            Ok(path) => {
                                chamber.toast_manager.push(
                                    ToastKind::Success,
                                    format!("Promoted lesson note to {}", path.display()),
                                    Some(4),
                                );
                            }
                            Err(e) => {
                                chamber.toast_manager.push(
                                    ToastKind::Error,
                                    format!("Failed to promote note: {e}"),
                                    Some(6),
                                );
                            }
                        }
                        cx.notify();
                    });
                })
                .detach();
            }
            ContextMenuAction::OpenInEditor(path) => {
                let repo_root = crate::vcs::repo_root_of(&self.path).to_path_buf();
                self.open_in_editor(&repo_root.join(path), None, cx);
            }
            ContextMenuAction::OpenInFolder(path) => {
                let repo_root = crate::vcs::repo_root_of(&self.path).to_path_buf();
                let full_path = resolve_open_in_folder_target(&repo_root, &path);
                cx.background_executor()
                    .spawn(async move {
                        let target = if full_path.is_file() {
                            full_path.parent().unwrap_or(&full_path).to_path_buf()
                        } else {
                            full_path
                        };
                        crate::sys::open_path_or_url(&target.display().to_string());
                    })
                    .detach();
            }
            ContextMenuAction::CopyRelativePath(path) => {
                let rel = path.trim_matches('/').to_string();
                crate::sys::copy_to_system_clipboard(&rel);
                cx.write_to_clipboard(gpui::ClipboardItem::new_string(rel));
                self.toast_manager.push(
                    ToastKind::Success,
                    "Copied relative path to clipboard".to_string(),
                    Some(2),
                );
            }
            ContextMenuAction::CopyFileItem(path) => {
                let clean = path.trim_matches('/').to_string();
                self.file_tree_clipboard = Some(FileTreeClipboard {
                    rel_path: clean.clone(),
                    is_cut: false,
                });
                self.toast_manager.push(
                    ToastKind::Info,
                    format!("Copied '{clean}'"),
                    Some(2),
                );
            }
            ContextMenuAction::CutFileItem(path) => {
                let clean = path.trim_matches('/').to_string();
                self.file_tree_clipboard = Some(FileTreeClipboard {
                    rel_path: clean.clone(),
                    is_cut: true,
                });
                self.toast_manager.push(
                    ToastKind::Info,
                    format!("Cut '{clean}'"),
                    Some(2),
                );
            }
            ContextMenuAction::PasteFileItem(dest_dir) => {
                let Some(clip) = self.file_tree_clipboard.clone() else {
                    return;
                };
                let seq = self.next_file_tree_refresh_seq();
                let repo_root = crate::vcs::repo_root_of(&self.path).to_path_buf();
                let dest_clean = dest_dir.trim_matches('/').to_string();
                let mut expanded = self.file_tree_expanded.clone();
                if !dest_clean.is_empty() {
                    expanded.insert(dest_clean.clone());
                }
                cx.spawn(async move |this, cx| {
                    let clip_rel_bg = clip.rel_path.clone();
                    let clip_is_cut = clip.is_cut;
                    let res = cx
                        .background_executor()
                        .spawn(async move {
                            let new_rel = crate::sys::copy_or_move_workspace_item(
                                &repo_root,
                                &clip_rel_bg,
                                &dest_dir,
                                clip_is_cut,
                            )?;
                            let (paths, statuses) = scan_file_tree_snapshot(&repo_root, &expanded);
                            Ok::<_, String>((new_rel, paths, statuses))
                        })
                        .await;
                    let _ = this.update(cx, |chamber, cx| {
                        match res {
                            Ok((new_rel, paths, statuses)) => {
                                if clip.is_cut
                                    && chamber.file_tree_clipboard.as_ref().is_some_and(|c| {
                                        c.rel_path == clip.rel_path && c.is_cut
                                    })
                                {
                                    chamber.file_tree_clipboard = None;
                                }
                                if !dest_clean.is_empty() {
                                    chamber.file_tree_expanded.insert(dest_clean);
                                }
                                chamber.apply_file_tree_snapshot(seq, paths, statuses, true, cx);
                                chamber.toast_manager.push(
                                    ToastKind::Success,
                                    format!(
                                        "{} to '{new_rel}'",
                                        if clip.is_cut { "Moved" } else { "Pasted" }
                                    ),
                                    Some(3),
                                );
                            }
                            Err(e) => {
                                chamber.toast_manager.push(ToastKind::Error, e, Some(4));
                            }
                        }
                        cx.notify();
                    });
                })
                .detach();
            }
            ContextMenuAction::DuplicateFileItem(path) => {
                let seq = self.next_file_tree_refresh_seq();
                let repo_root = crate::vcs::repo_root_of(&self.path).to_path_buf();
                let expanded = self.file_tree_expanded.clone();
                cx.spawn(async move |this, cx| {
                    let res = cx
                        .background_executor()
                        .spawn(async move {
                            let new_rel = crate::sys::duplicate_workspace_item(&repo_root, &path)?;
                            let (paths, statuses) = scan_file_tree_snapshot(&repo_root, &expanded);
                            Ok::<_, String>((new_rel, paths, statuses))
                        })
                        .await;
                    let _ = this.update(cx, |chamber, cx| {
                        match res {
                            Ok((new_rel, paths, statuses)) => {
                                chamber.apply_file_tree_snapshot(seq, paths, statuses, true, cx);
                                chamber.toast_manager.push(
                                    ToastKind::Success,
                                    format!("Duplicated as '{new_rel}'"),
                                    Some(3),
                                );
                            }
                            Err(e) => {
                                chamber.toast_manager.push(ToastKind::Error, e, Some(4));
                            }
                        }
                        cx.notify();
                    });
                })
                .detach();
            }
            ContextMenuAction::DeleteFileItem(path) => {
                let clean = path.trim_matches('/').to_string();
                let seq = self.next_file_tree_refresh_seq();
                let repo_root = crate::vcs::repo_root_of(&self.path).to_path_buf();
                let mut expanded = self.file_tree_expanded.clone();
                expanded.remove(&clean);
                cx.spawn(async move |this, cx| {
                    let clean_bg = clean.clone();
                    let res = cx
                        .background_executor()
                        .spawn(async move {
                            crate::sys::delete_workspace_item(&repo_root, &clean_bg)?;
                            let (paths, statuses) = scan_file_tree_snapshot(&repo_root, &expanded);
                            Ok::<_, String>((paths, statuses))
                        })
                        .await;
                    let _ = this.update(cx, |chamber, cx| {
                        match res {
                            Ok((paths, statuses)) => {
                                if chamber.file_tree_open.as_ref().is_some_and(|open| {
                                    open.rel_path == clean
                                        || open.rel_path.starts_with(&format!("{clean}/"))
                                }) {
                                    let _ = chamber.next_file_tree_open_seq();
                                    chamber.file_tree_open = None;
                                }
                                chamber.file_tree_expanded.remove(&clean);
                                chamber.apply_file_tree_snapshot(seq, paths, statuses, true, cx);
                                chamber.toast_manager.push(
                                    ToastKind::Success,
                                    format!("Deleted '{clean}'"),
                                    Some(3),
                                );
                            }
                            Err(e) => {
                                chamber.toast_manager.push(ToastKind::Error, e, Some(4));
                            }
                        }
                        cx.notify();
                    });
                })
                .detach();
            }
            ContextMenuAction::NewFileIn(dir) => {
                self.file_tree_pending_op = Some(FileTreePendingOp::NewFile {
                    parent_dir: dir.trim_matches('/').to_string(),
                });
            }
            ContextMenuAction::NewFolderIn(dir) => {
                self.file_tree_pending_op = Some(FileTreePendingOp::NewFolder {
                    parent_dir: dir.trim_matches('/').to_string(),
                });
            }
            ContextMenuAction::RenameFileItem(path) => {
                self.file_tree_pending_op = Some(FileTreePendingOp::Rename {
                    target_path: path.trim_matches('/').to_string(),
                });
            }
            ContextMenuAction::InsertFileMention(path) => {
                let mention = format!("@{}", path.trim_matches('/'));
                crate::sys::copy_to_system_clipboard(&mention);
                cx.write_to_clipboard(gpui::ClipboardItem::new_string(mention.clone()));
                self.toast_manager.push(
                    ToastKind::Success,
                    format!("Copied {mention} to clipboard"),
                    Some(2),
                );
            }
        }
        cx.notify();
    }

    fn next_file_tree_refresh_seq(&mut self) -> u64 {
        self.file_tree_refresh_seq = self.file_tree_refresh_seq.wrapping_add(1);
        self.file_tree_refresh_seq
    }

    pub(super) fn next_file_tree_open_seq(&mut self) -> u64 {
        self.file_tree_open_seq = self.file_tree_open_seq.wrapping_add(1);
        self.file_tree_open_seq
    }

    /// Read a workspace file off the GPUI UI thread and apply the preview only if no
    /// newer open/close/delete or project switch occurred while the read was in flight.
    pub(super) fn open_workspace_file_in_background(
        &mut self,
        raw_path: String,
        switch_to_file_tree: bool,
        cx: &mut Context<Self>,
    ) {
        self.open_workspace_file_at_line_in_background(raw_path, None, switch_to_file_tree, cx);
    }

    /// Read a workspace file off-thread and optionally highlight a 1-indexed target line
    /// (used when jumping from Workspace Code Search matches).
    pub(super) fn open_workspace_file_at_line_in_background(
        &mut self,
        raw_path: String,
        highlight_line: Option<usize>,
        switch_to_file_tree: bool,
        cx: &mut Context<Self>,
    ) {
        let repo_root = crate::vcs::repo_root_of(&self.path).to_path_buf();
        let clean_path = normalize_open_file_path(&raw_path);
        let seq = self.next_file_tree_open_seq();
        let repo_bg = repo_root.clone();
        let file_bg = clean_path.clone();
        cx.spawn(async move |this, cx| {
            let loaded = cx
                .background_executor()
                .spawn(async move { crate::sys::load_workspace_file_preview(&repo_bg, &file_bg) })
                .await;
            let _ = this.update(cx, |chamber, cx| {
                let current_root = crate::vcs::repo_root_of(&chamber.path);
                if !should_apply_file_tree_open(
                    chamber.file_tree_open_seq,
                    seq,
                    current_root,
                    &repo_root,
                ) {
                    return;
                }
                if let Some(preview) = loaded {
                    chamber.parsed_markdown.borrow_mut().remove(&usize::MAX);
                    chamber
                        .file_tree_open_scroll
                        .set_offset(gpui::point(px(0.0), px(0.0)));
                    if switch_to_file_tree {
                        if chamber.right_rail_tab != RightRailTab::FileTree {
                            chamber.file_tree_previous_tab = Some(chamber.right_rail_tab);
                        }
                        chamber.right_rail_tab = RightRailTab::FileTree;
                        chamber.prefs.inspector_collapsed = false;
                        chamber.save_prefs_in_background(cx);
                    }
                    chamber.file_tree_open = Some(preview);
                    chamber.file_tree_open_highlight_line = highlight_line;
                    cx.notify();
                } else {
                    eprintln!(
                        "chamber: could not open workspace file at {clean_path:?} (repo_root: {})",
                        repo_root.display()
                    );
                    chamber.toast_manager.push(
                        ToastKind::Error,
                        format!("Could not open workspace file `{clean_path}`"),
                        Some(4),
                    );
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn apply_file_tree_snapshot(
        &mut self,
        seq: u64,
        paths: Vec<(String, bool)>,
        statuses: std::collections::HashMap<String, crate::vcs::GitStatus>,
        rescan_if_superseded: bool,
        cx: &mut Context<Self>,
    ) {
        if self.file_tree_refresh_seq == seq {
            self.file_tree_paths = paths;
            self.git_statuses = statuses;
            *self.completion_files.borrow_mut() = self.file_tree_paths.clone();
            self.parsed_markdown.borrow_mut().clear();
            self.log_resolved_mentions.borrow_mut().clear();
        } else if rescan_if_superseded {
            self.refresh_file_tree(cx);
        }
    }

    /// Re-scan the workspace file tree and git statuses off the UI thread and sync
    /// `@`-mention completion candidates with sequence-guarded state updates.
    pub(super) fn refresh_file_tree(&mut self, cx: &mut Context<Self>) {
        let seq = self.next_file_tree_refresh_seq();
        let repo_root = crate::vcs::repo_root_of(&self.path).to_path_buf();
        let expanded = self.file_tree_expanded.clone();
        cx.spawn(async move |this, cx| {
            let (paths, statuses) = cx
                .background_executor()
                .spawn(async move { scan_file_tree_snapshot(&repo_root, &expanded) })
                .await;
            let _ = this.update(cx, |chamber, cx| {
                chamber.apply_file_tree_snapshot(seq, paths, statuses, false, cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// Begin an inline File Tree operation (`New File…`, `New Folder…`, or `Rename…`),
    /// pre-filling and focusing `file_tree_op_input`.
    pub(super) fn start_file_tree_pending_op(
        &mut self,
        op: FileTreePendingOp,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let initial = match &op {
            FileTreePendingOp::NewFile { parent_dir }
            | FileTreePendingOp::NewFolder { parent_dir } => {
                if !parent_dir.is_empty() {
                    self.file_tree_expanded.insert(parent_dir.clone());
                }
                String::new()
            }
            FileTreePendingOp::Rename { target_path } => std::path::Path::new(target_path)
                .file_name()
                .and_then(|f| f.to_str())
                .unwrap_or(target_path)
                .to_string(),
        };
        self.file_tree_op_input.update(cx, |input, cx| {
            input.set_value(initial, window, cx);
            input.focus(window, cx);
        });
        self.file_tree_pending_op = Some(op);
        cx.notify();
    }

    /// Commit the active inline File Tree operation (`NewFile`, `NewFolder`, or `Rename`).
    pub(super) fn commit_file_tree_pending_op(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(op) = self.file_tree_pending_op.take() else {
            return;
        };
        let typed = self
            .file_tree_op_input
            .read(cx)
            .value()
            .trim()
            .trim_matches('/')
            .to_string();
        self.file_tree_op_input
            .update(cx, |s, cx| s.set_value(String::new(), window, cx));
        if typed.is_empty() {
            cx.notify();
            return;
        }
        let repo_root = crate::vcs::repo_root_of(&self.path).to_path_buf();
        match op {
            FileTreePendingOp::NewFile { parent_dir } => {
                let rel = if parent_dir.is_empty() {
                    typed
                } else {
                    format!("{}/{typed}", parent_dir.trim_end_matches('/'))
                };
                let seq = self.next_file_tree_refresh_seq();
                let mut expanded = self.file_tree_expanded.clone();
                if !parent_dir.is_empty() {
                    expanded.insert(parent_dir.clone());
                }
                cx.spawn(async move |this, cx| {
                    let rel_bg = rel.clone();
                    let res = cx
                        .background_executor()
                        .spawn(async move {
                            crate::sys::create_workspace_file(&repo_root, &rel_bg)?;
                            let (paths, statuses) = scan_file_tree_snapshot(&repo_root, &expanded);
                            Ok::<_, String>((paths, statuses))
                        })
                        .await;
                    let _ = this.update(cx, |chamber, cx| {
                        match res {
                            Ok((paths, statuses)) => {
                                if !parent_dir.is_empty() {
                                    chamber.file_tree_expanded.insert(parent_dir);
                                }
                                chamber.apply_file_tree_snapshot(seq, paths, statuses, true, cx);
                                chamber.toast_manager.push(
                                    ToastKind::Success,
                                    format!("Created file '{rel}'"),
                                    Some(3),
                                );
                            }
                            Err(e) => {
                                chamber.toast_manager.push(ToastKind::Error, e, Some(4));
                            }
                        }
                        cx.notify();
                    });
                })
                .detach();
            }
            FileTreePendingOp::NewFolder { parent_dir } => {
                let rel = if parent_dir.is_empty() {
                    typed
                } else {
                    format!("{}/{typed}", parent_dir.trim_end_matches('/'))
                };
                let seq = self.next_file_tree_refresh_seq();
                let mut expanded = self.file_tree_expanded.clone();
                if !parent_dir.is_empty() {
                    expanded.insert(parent_dir.clone());
                }
                expanded.insert(rel.clone());
                cx.spawn(async move |this, cx| {
                    let rel_bg = rel.clone();
                    let res = cx
                        .background_executor()
                        .spawn(async move {
                            crate::sys::create_workspace_dir(&repo_root, &rel_bg)?;
                            let (paths, statuses) = scan_file_tree_snapshot(&repo_root, &expanded);
                            Ok::<_, String>((paths, statuses))
                        })
                        .await;
                    let _ = this.update(cx, |chamber, cx| {
                        match res {
                            Ok((paths, statuses)) => {
                                if !parent_dir.is_empty() {
                                    chamber.file_tree_expanded.insert(parent_dir);
                                }
                                chamber.file_tree_expanded.insert(rel.clone());
                                chamber.apply_file_tree_snapshot(seq, paths, statuses, true, cx);
                                chamber.toast_manager.push(
                                    ToastKind::Success,
                                    format!("Created folder '{rel}'"),
                                    Some(3),
                                );
                            }
                            Err(e) => {
                                chamber.toast_manager.push(ToastKind::Error, e, Some(4));
                            }
                        }
                        cx.notify();
                    });
                })
                .detach();
            }
            FileTreePendingOp::Rename { target_path } => {
                let clean_target = target_path.trim_end_matches('/').to_string();
                let dst_rel = if typed.contains('/') {
                    typed
                } else if let Some(parent) = std::path::Path::new(&clean_target)
                    .parent()
                    .filter(|p| !p.as_os_str().is_empty())
                {
                    format!("{}/{typed}", parent.to_string_lossy().replace('\\', "/"))
                } else {
                    typed
                };
                if dst_rel != clean_target {
                    let seq = self.next_file_tree_refresh_seq();
                    let open_seq_at_start = self.next_file_tree_open_seq();
                    let mut expanded = self.file_tree_expanded.clone();
                    if expanded.remove(&clean_target) {
                        expanded.insert(dst_rel.clone());
                    }
                    let repo_bg = repo_root.clone();
                    cx.spawn(async move |this, cx| {
                        let src_bg = clean_target.clone();
                        let dst_bg = dst_rel.clone();
                        let res = cx
                            .background_executor()
                            .spawn(async move {
                                crate::sys::rename_workspace_item(&repo_bg, &src_bg, &dst_bg)?;
                                let (paths, statuses) =
                                    scan_file_tree_snapshot(&repo_bg, &expanded);
                                Ok::<_, String>((paths, statuses))
                            })
                            .await;
                        let _ = this.update(cx, |chamber, cx| {
                            let same_repo = crate::vcs::repo_root_of(&chamber.path) == repo_root;
                            match res {
                                Ok((paths, statuses)) => {
                                    let current_root = crate::vcs::repo_root_of(&chamber.path);
                                    if should_apply_file_tree_rename(
                                        chamber.file_tree_open_seq,
                                        open_seq_at_start,
                                        current_root,
                                        &repo_root,
                                    ) {
                                        if let Some(mut preview) = chamber.file_tree_open.take() {
                                            if preview.rebind_renamed_path(
                                                &clean_target,
                                                &dst_rel,
                                                &repo_root,
                                            ) {
                                                let _ = chamber.next_file_tree_open_seq();
                                            }
                                            chamber.file_tree_open = Some(preview);
                                        }
                                    }
                                    if same_repo {
                                        if chamber.file_tree_expanded.remove(&clean_target) {
                                            chamber.file_tree_expanded.insert(dst_rel.clone());
                                        }
                                        chamber.apply_file_tree_snapshot(
                                            seq, paths, statuses, true, cx,
                                        );
                                        chamber.toast_manager.push(
                                            ToastKind::Success,
                                            format!("Renamed '{clean_target}' to '{dst_rel}'"),
                                            Some(3),
                                        );
                                    }
                                }
                                Err(e) => {
                                    if same_repo {
                                        chamber.toast_manager.push(ToastKind::Error, e, Some(4));
                                    }
                                }
                            }
                            cx.notify();
                        });
                    })
                    .detach();
                }
            }
        }
        cx.notify();
    }

    /// Dispatch a File Tree context menu action that has access to `Window` (allowing
    /// inline input focus or direct insertion into the chat composer).
    pub(super) fn handle_file_tree_context_action(
        &mut self,
        action: ContextMenuAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match action {
            ContextMenuAction::NewFileIn(dir) => {
                self.start_file_tree_pending_op(
                    FileTreePendingOp::NewFile {
                        parent_dir: dir.trim_matches('/').to_string(),
                    },
                    window,
                    cx,
                );
            }
            ContextMenuAction::NewFolderIn(dir) => {
                self.start_file_tree_pending_op(
                    FileTreePendingOp::NewFolder {
                        parent_dir: dir.trim_matches('/').to_string(),
                    },
                    window,
                    cx,
                );
            }
            ContextMenuAction::RenameFileItem(path) => {
                self.start_file_tree_pending_op(
                    FileTreePendingOp::Rename {
                        target_path: path.trim_matches('/').to_string(),
                    },
                    window,
                    cx,
                );
            }
            ContextMenuAction::InsertFileMention(path) => {
                let clean = path.trim_matches('/');
                let cur = self.input.read(cx).value().to_string();
                let sep = if cur.is_empty() || cur.ends_with(char::is_whitespace) {
                    ""
                } else {
                    " "
                };
                let next = format!("{cur}{sep}@{clean} ");
                if self.chat_tab != ChatTab::Chat {
                    self.chat_tab = ChatTab::Chat;
                }
                self.input.update(cx, |s, cx| {
                    s.set_value(next, window, cx);
                    s.focus(window, cx);
                });
                cx.notify();
            }
            other => self.handle_context_menu_action(other, cx),
        }
    }

    /// Open `path` (optionally at `line`) in the editor the human picked in Settings.
    ///
    /// The single home of "which program opens a source file": the file tree's
    /// context menu and a clicked `file://` link in a chat message both land here, so
    /// the setting cannot mean two different things on the two surfaces. An unset
    /// choice — or a `Custom` command that is blank — resolves to `None` from
    /// [`crate::sys::editor_argv`] and falls through to the platform opener, which is
    /// exactly the behaviour that existed before the setting did.
    pub(super) fn open_in_editor(
        &mut self,
        path: &std::path::Path,
        line: Option<u32>,
        cx: &mut Context<Self>,
    ) {
        let resolved = crate::sys::resolve_file_url_for_workspace(
            &format!("file://{}", path.display()),
            Some(&self.path),
        )
        .map(|(p, _)| p)
        .unwrap_or_else(|| path.to_path_buf());
        // Rule 8: an editor that is configured but not installed is the likeliest
        // failure here, and silently doing nothing reads to the human as a dead click.
        if let Err(e) = crate::sys::spawn_editor(&self.prefs.editor, &resolved, line) {
            let msg = format!("Could not open {}: {e}", resolved.display());
            eprintln!("chamber: {msg}");
            self.show_toast(ToastKind::Error, msg, Some(5), cx);
        }
    }


    /// Start or restart the `hadron-gluon` daemon for the current workspace on a
    /// background thread so the UI never blocks waiting for an exiting process.
    pub(super) fn restart_gluon_daemon(&mut self, cx: &mut Context<Self>) {
        let field_path = self.path.clone();
        let show_console = self.prefs.show_console_window;
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_spawn(async move {
                    crate::sys::restart_gluon_daemon(&field_path, show_console)
                })
                .await;
            let _ = this.update(cx, |chamber, cx| {
                match res {
                    Ok(pid) => {
                        chamber.last_gluon_running = true;
                        chamber.last_gluon_pid = Some(pid);
                        chamber.gluon_stopped_notice = false;
                        chamber.toast_manager.push(
                            ToastKind::Success,
                            format!("Started hadron-gluon daemon (PID {pid})"),
                            Some(3),
                        );
                        chamber.refresh_hadron_processes(cx);
                    }
                    Err(e) => {
                        chamber.toast_manager.push(
                            ToastKind::Error,
                            format!("Failed to start hadron-gluon: {e}"),
                            Some(5),
                        );
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Stop the `hadron-gluon` daemon for the current workspace on a background thread.
    pub(super) fn stop_gluon_daemon(&mut self, cx: &mut Context<Self>) {
        let field_path = self.path.clone();
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_spawn(async move { crate::sys::stop_gluon_daemon(&field_path) })
                .await;
            let _ = this.update(cx, |chamber, cx| {
                match res {
                    Ok(true) => {
                        chamber.last_gluon_running = false;
                        chamber.last_gluon_pid = None;
                        chamber.toast_manager.push(
                            ToastKind::Info,
                            "Stopped hadron-gluon daemon".to_string(),
                            Some(3),
                        );
                        chamber.refresh_hadron_processes(cx);
                    }
                    Ok(false) => {
                        chamber.last_gluon_running = false;
                        chamber.last_gluon_pid = None;
                    }
                    Err(e) => {
                        chamber.toast_manager.push(
                            ToastKind::Error,
                            format!("Failed to stop hadron-gluon: {e}"),
                            Some(5),
                        );
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Terminate a Hadron child subprocess tree (`pid`) on a background thread and refresh
    /// the Process Manager snapshot.
    pub(super) fn kill_hadron_subprocess(&mut self, pid: u32, label: String, cx: &mut Context<Self>) {
        if pid == std::process::id() {
            return;
        }
        self.last_hadron_processes.retain(|p| p.pid != pid);
        cx.notify();
        cx.spawn(async move |this, cx| {
            cx.background_spawn(async move {
                hadron_lattice::sys::process::kill_process_group(pid);
            })
            .await;
            let _ = this.update(cx, |chamber, cx| {
                chamber.toast_manager.push(
                    ToastKind::Info,
                    format!("Terminated process {label} (PID {pid})"),
                    Some(3),
                );
                chamber.refresh_hadron_processes(cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// Focus a PTY terminal tab in the right inspector rail from the Process Manager.
    pub(super) fn focus_terminal_from_processes(&mut self, index: usize, cx: &mut Context<Self>) {
        self.process_manager_open = false;
        self.prefs.inspector_collapsed = false;
        self.right_rail_tab = RightRailTab::Terminal;
        self.select_terminal(index, cx);
    }

    /// Terminate and remove the PTY terminal tab at `index` from the Process Manager.
    pub(super) fn close_terminal_from_processes(&mut self, index: usize, cx: &mut Context<Self>) {
        if index < self.terminals.len() {
            let removed = self.terminals.remove(index);
            if let Some(pid) = removed.term.as_ref().and_then(|pty| pty.process_id()) {
                self.last_hadron_processes.retain(|p| p.pid != pid);
            }
        }
        if self.terminals.is_empty() {
            self.active_terminal_index = 0;
        } else if index < self.active_terminal_index {
            self.active_terminal_index = self.active_terminal_index.saturating_sub(1);
        } else if self.active_terminal_index >= self.terminals.len() {
            self.active_terminal_index = self.terminals.len() - 1;
        }
        self.refresh_hadron_processes(cx);
        cx.notify();
    }

    /// Refresh `last_gluon_pid` and `last_hadron_processes` asynchronously on the
    /// background executor (never on the UI thread).
    pub(super) fn refresh_hadron_processes(&mut self, cx: &mut Context<Self>) {
        let field_path = self.path.clone();
        let terminal_pids: Vec<u32> = self
            .terminals
            .iter()
            .filter_map(|t| t.term.as_ref().and_then(|pty| pty.process_id()))
            .collect();
        cx.spawn(async move |this, cx| {
            let (gluon_pid, procs) = cx
                .background_executor()
                .spawn(async move {
                    let gpid = crate::sys::probe_gluon_pid(&field_path);
                    let mut roots = vec![std::process::id()];
                    if let Some(gp) = gpid {
                        roots.push(gp);
                    }
                    roots.extend(terminal_pids);
                    let field_dir = hadron_lattice::hadron_dir_of(&field_path);
                    let tree =
                        hadron_lattice::sys::inspect::collect_process_tree(&roots, &field_dir);
                    (gpid, tree)
                })
                .await;
            let _ = this.update(cx, |chamber, cx| {
                chamber.last_gluon_pid = gluon_pid;
                if gluon_pid.is_some() {
                    chamber.last_gluon_running = true;
                }
                chamber.last_hadron_processes = procs;
                cx.notify();
            });
        })
        .detach();
    }

    /// The colour to paint a quark's name / chart series with: its **custom** colour if
    /// one is set in the stored identity (`ChamberPrefs`), else the stable auto hue. Thin
    /// wrapper over [`Self::resolve_identity`] — the one colour-resolution path — so a
    /// custom colour shows everywhere the quark appears (log author, charts, roster, info
    /// panel), not just where an identity was already being resolved.
    pub(super) fn color_for(&self, name: &str) -> Hsla {
        self.resolve_identity(name).color
    }

    /// Append an event to the field and sync every view cache to it (the shared
    /// write path for chat messages, permission grants and mode changes — the same
    /// bus the quarks use).
    pub(super) fn append_and_reload(&mut self, ev: Event, cx: &mut Context<Self>) {
        let path = self.path.clone();
        let ev_bg = ev.clone();
        self.field_write_queue.enqueue(cx, move || {
            io::append_event(&path, &ev_bg)
                .map_err(|e| format!("Failed to persist chat event: {e}"))?;
            crate::rpc_client::notify_daemon_wake(&path);
            Ok(())
        });
        let mut next = self.events.clone();
        next.push(ev);
        self.sync_view(&next);
        cx.notify();
    }

    /// Optimistically append a strictly non-waking [`Kind::Reaction`] event from the
    /// human targeting `target_event_id` with `emoji`, serialized through
    /// [`FieldWriteQueue`]. Repeating the same `(target, emoji)` toggles the chip off
    /// by parity in [`ChamberView::reactions`].
    pub(super) fn toggle_reaction(
        &mut self,
        target_event_id: hadron_lattice::Ulid,
        emoji: &str,
        cx: &mut Context<Self>,
    ) {
        let Some(ev) = build_human_reaction_event(target_event_id, emoji) else {
            return;
        };
        self.append_and_reload(ev, cx);
    }

    /// Batch-append multiple events to the field on the background executor and
    /// immediately project them into the UI view.
    pub(super) fn append_events_and_reload(&mut self, evs: Vec<Event>, cx: &mut Context<Self>) {
        if evs.is_empty() {
            return;
        }
        let path = self.path.clone();
        let evs_bg = evs.clone();
        self.field_write_queue.enqueue(cx, move || {
            io::append_events(&path, &evs_bg)
                .map_err(|e| format!("Failed to persist chat events: {e}"))?;
            crate::rpc_client::notify_daemon_wake(&path);
            Ok(())
        });
        let mut next = self.events.clone();
        next.extend(evs);
        self.sync_view(&next);
        cx.notify();
    }

    /// Execute a blocking slash-command computation on GPUI's background executor and
    /// post the resulting `Actor::Gluon` notice back on the UI thread when finished.
    pub(super) fn spawn_background_command_notice<F>(&mut self, work: F, cx: &mut Context<Self>)
    where
        F: FnOnce() -> String + Send + 'static,
    {
        cx.spawn(async move |this, cx| {
            let body = cx.background_executor().spawn(async move { work() }).await;
            let _ = this.update(cx, |chamber, cx| {
                chamber.post_chat_message(Actor::Gluon, body, cx);
            });
        })
        .detach();
    }

    /// Collapse or expand a rail. Just flips the persisted flag — the layout
    /// follows (an expanded rail is a resizable panel; a collapsed one is a fixed
    /// strip), so there's no sizing state to drive by hand.
    pub(super) fn toggle_rail(&mut self, rail: Rail, _window: &mut Window, cx: &mut Context<Self>) {
        match rail {
            Rail::Roster => self.prefs.roster_collapsed = !self.prefs.roster_collapsed,
            Rail::Inspector => self.prefs.inspector_collapsed = !self.prefs.inspector_collapsed,
        }
        self.save_prefs_in_background(cx);
        cx.notify();
    }

    /// Toggle the Process Manager overlay (pinned Roster rail button, above Settings).
    pub(super) fn toggle_process_manager(&mut self, cx: &mut Context<Self>) {
        self.process_manager_open = toggle_process_manager_open(self.process_manager_open);
        if self.process_manager_open {
            self.refresh_hadron_processes(cx);
        }
        cx.notify();
    }

    /// Toggle the Quick REPL & Tool Scratchpad Overlay (Capability #16).
    pub(super) fn toggle_repl_overlay(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.repl_overlay_open = !self.repl_overlay_open;
        if self.repl_overlay_open {
            self.repl_input.update(cx, |input, cx| {
                input.focus(window, cx);
            });
        }
        cx.notify();
    }

    /// Evaluate input in the Quick REPL scratchpad without writing to the persistent field.
    ///
    /// `?query` / `note:` scans `.hadron/nucleus/notes/` on GPUI's background executor and
    /// verifies both the monotonic query sequence and active workspace root before updating UI state.
    pub(super) fn execute_repl_query(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        let query = self.repl_input.read(cx).value().to_string();
        let trimmed = query.trim();
        if trimmed.is_empty() {
            self.repl_query_seq = self.repl_query_seq.wrapping_add(1);
            self.repl_output = None;
            cx.notify();
            return;
        }
        let repo = crate::vcs::repo_root_of(&self.path).to_path_buf();
        if trimmed.starts_with('?') || trimmed.starts_with("note:") {
            self.repl_query_seq = self.repl_query_seq.wrapping_add(1);
            let seq = self.repl_query_seq;
            let expected_root = repo.clone();
            self.repl_output = Some("Searching nucleus notes…".to_string());
            cx.notify();
            cx.spawn(async move |this, cx| {
                let res = cx
                    .background_executor()
                    .spawn(async move { crate::model::evaluate_repl_input(&query, &repo) })
                    .await;
                let formatted = format_repl_result(res);
                let _ = this.update(cx, |chamber, cx| {
                    if chamber.repl_query_seq != seq
                        || crate::vcs::repo_root_of(&chamber.path) != expected_root.as_path()
                    {
                        return;
                    }
                    chamber.repl_output = formatted;
                    cx.notify();
                });
            })
            .detach();
            return;
        }
        self.repl_query_seq = self.repl_query_seq.wrapping_add(1);
        let res = crate::model::evaluate_repl_input(&query, &repo);
        self.repl_output = format_repl_result(res);
        cx.notify();
    }

    /// Initialize Git repository + `.gitignore` + initial commit from the NUX Onboarding Card
    /// without blocking the GPUI UI thread (offloaded to `background_executor`).
    pub(super) fn init_git_from_onboarding(&mut self, cx: &mut Context<Self>) {
        if self.git_initializing {
            return;
        }
        self.git_initializing = true;
        let repo_root = crate::vcs::repo_root_of(&self.path).to_path_buf();
        let expected_root = repo_root.clone();
        let graph_ticket = self.current_graph_load_ticket();
        cx.spawn(async move |this, cx| {
            let outcome = cx
                .background_executor()
                .spawn(async move {
                    let msg = crate::vcs::init_repository(&repo_root).map_err(|e| e.to_string())?;
                    let base = hadron_gluon::worktree::default_branch(&repo_root);
                    let branches = crate::vcs::list_branches(&repo_root, &base);
                    let remote_branches = crate::vcs::list_remote_branches(&repo_root, &base);
                    let worktrees = crate::vcs::list_worktrees(&repo_root);
                    let graph = graph_ticket.load(&repo_root);
                    Ok::<_, String>((msg, base, branches, remote_branches, worktrees, graph))
                })
                .await;
            let _ = this.update(cx, |chamber, cx| {
                chamber.git_initializing = false;
                if crate::vcs::repo_root_of(&chamber.path) != expected_root.as_path() {
                    cx.notify();
                    return;
                }
                match outcome {
                    Ok((msg, base, branches, remote_branches, worktrees, graph)) => {
                        chamber.git_ready = true;
                        chamber.git_ready_verified = true;
                        chamber.git_base_branch = base;
                        chamber.git_branches = Some(branches);
                        chamber.git_remote_branches = Some(remote_branches);
                        chamber.git_worktrees = Some(worktrees);
                        chamber.apply_graph_load(graph_ticket, graph);
                        chamber.show_toast(ToastKind::Success, msg, Some(4), cx);
                    }
                    Err(e) => {
                        chamber.show_toast(
                            ToastKind::Error,
                            format!("Failed to initialize Git repository: {e}"),
                            Some(5),
                            cx,
                        );
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// Open the Settings overlay directly on the Providers tab with the preset picker open.
    pub(super) fn open_provider_wizard(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.settings_open = true;
        self.set_settings_target_and_reset_scroll(SettingsTarget::Providers);
        self.wizard_state = WizardState::PickPreset;
        self.load_settings_inputs(window, cx);
        self.refresh_available_agents_in_background(cx);
        cx.notify();
    }

    /// Populate the chat composer with a starter prompt from the NUX Onboarding Card and focus it.
    pub(super) fn fill_starter_prompt(
        &mut self,
        prompt: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let text = prompt.to_string();
        self.input.update(cx, |s, cx| {
            s.set_value(text, window, cx);
            s.focus(window, cx);
        });
        cx.notify();
    }
}

/// Pure decision half of `toggle_process_manager`: the next `process_manager_open`
/// value, extracted so it's testable without a live `Chamber`/window (mirrors
/// [`toggle_focus_target`] below).
pub(super) fn toggle_process_manager_open(current: bool) -> bool {
    !current
}

/// Pure decision half of `toggle_shortcuts`: flips `shortcuts_open`.
pub(super) fn toggle_shortcuts_open(current: bool) -> bool {
    !current
}

/// Pure Escape-dismiss transition for the shortcuts overlay, returning `true` if
/// the overlay was open and closed.
pub(super) fn dismiss_shortcuts_overlay(shortcuts_open: &mut bool) -> bool {
    if *shortcuts_open {
        *shortcuts_open = false;
        true
    } else {
        false
    }
}

/// Pure decision half of [`Chamber::sync_view`]: whether reprojecting into
/// `new_messages` is a pure append — safe to splice — rather than a wholesale field
/// swap or a shrink, which must fall back to a full resync.
///
/// Row count alone cannot tell "grew" from "replaced": a same-length swap (two
/// sessions with the same message count) looks like zero growth, and even a
/// larger swap can look like ordinary growth by coincidence. Comparing the
/// *leading* row's timestamp catches "the front of the list moved out from under
/// us" in both cases — a real append never changes what event ended up first.
pub(super) fn is_pure_append(
    old_first_ts: Option<chrono::DateTime<chrono::Utc>>,
    old_len: usize,
    new_messages: &[MessageRow],
) -> bool {
    // Nothing existed before, so there is no leading row to contradict — growing
    // from empty is unambiguously an append, not a swap.
    if old_len == 0 {
        return true;
    }
    new_messages.len() >= old_len && new_messages.first().map(|m| m.ts) == old_first_ts
}

/// Where `ToggleFocus` sends focus when moving *toward* the terminal — always
/// [`FocusTarget::Terminal`], since this is a pure function of the right rail's
/// active tab alone. `FocusTarget::Chat` exists so [`Chamber::toggle_focus`]'s
/// live-focus branch (terminal-focused → chat) can be expressed with the same
/// type; this function never returns it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum FocusTarget {
    Chat,
    Terminal,
}

/// Pure decision half of `ToggleFocus`'s "move toward the terminal" branch:
/// given the right rail's currently active tab, decide the focus target (always
/// terminal) and whether the rail needs to switch to the Terminal tab first. The
/// other direction of the toggle — terminal-focused back to chat — depends on
/// live window focus state, not just `active_rail_tab`, so it isn't representable
/// as a pure function and is decided in [`Chamber::toggle_focus`] instead.
pub(super) fn toggle_focus_target(active_rail_tab: RightRailTab) -> (FocusTarget, bool) {
    (FocusTarget::Terminal, active_rail_tab != RightRailTab::Terminal)
}

pub(super) fn normalize_open_file_path(path: &str) -> String {
    let clean = path.trim().trim_matches('`').trim();
    let clean = clean.split('#').next().unwrap_or(clean);
    let clean = match clean.find(':') {
        Some(1) if clean.as_bytes().first().is_some_and(u8::is_ascii_alphabetic) => {
            match clean[2..].find(':') {
                Some(idx) => &clean[..2 + idx],
                None => clean,
            }
        }
        Some(idx) => &clean[..idx],
        None => clean,
    };
    clean.trim().to_string()
}

pub(super) fn should_apply_file_tree_open(
    current_seq: u64,
    request_seq: u64,
    current_repo_root: &std::path::Path,
    request_repo_root: &std::path::Path,
) -> bool {
    current_seq == request_seq && current_repo_root == request_repo_root
}

/// Debounce interval for `InputEvent::Change` on Workspace Code Search inputs.
pub(super) const WORKSPACE_SEARCH_DEBOUNCE_MS: u64 = 160;

/// Pure delay helper separating debounced typing (`false`) from immediate triggers (`true`:
/// `PressEnter`, `Aa`, `.*`, Clear).
pub(super) fn workspace_search_delay(immediate: bool) -> std::time::Duration {
    if immediate {
        std::time::Duration::ZERO
    } else {
        std::time::Duration::from_millis(WORKSPACE_SEARCH_DEBOUNCE_MS)
    }
}

pub(super) fn should_apply_workspace_search(
    current_seq: u64,
    request_seq: u64,
    current_repo_root: &std::path::Path,
    request_repo_root: &std::path::Path,
) -> bool {
    current_seq == request_seq && current_repo_root == request_repo_root
}

pub(super) fn should_apply_file_tree_rename(
    current_open_seq: u64,
    open_seq_at_start: u64,
    current_repo_root: &std::path::Path,
    request_repo_root: &std::path::Path,
) -> bool {
    current_open_seq == open_seq_at_start && current_repo_root == request_repo_root
}

pub(super) fn should_apply_github_refresh(
    current_seq: u64,
    request_seq: u64,
    current_repo_root: &std::path::Path,
    request_repo_root: &std::path::Path,
) -> bool {
    current_seq == request_seq && current_repo_root == request_repo_root
}

/// Pure decision predicate for startup and periodic background GitHub/remote refreshes.
///
/// Triggers on initial launch once `git_remote_info` identifies a GitHub repository
/// (`last_refresh.is_none()`), then repeats on `interval_secs.max(10)` without spin-looping
/// on `gh` errors or spawning overlapping refreshes while one is already in flight.
pub(super) fn should_auto_refresh_github(
    repo_monitor: bool,
    workspace_mode: super::WorkspaceMode,
    git_remote_info: Option<&crate::vcs::RemoteTrackingInfo>,
    in_flight_seq: Option<u64>,
    last_refresh: Option<std::time::Instant>,
    interval_secs: u64,
    now: std::time::Instant,
) -> bool {
    if !repo_monitor || workspace_mode == super::WorkspaceMode::Selector {
        return false;
    }
    if in_flight_seq.is_some() {
        return false;
    }
    let Some(info) = git_remote_info else {
        return false;
    };
    if !info.is_github {
        return false;
    }
    match last_refresh {
        None => true,
        Some(last) => {
            let min_interval = std::time::Duration::from_secs(interval_secs.max(10));
            now.saturating_duration_since(last) >= min_interval
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn clear_github_monitor_fields(
    git_remote_info: &mut Option<crate::vcs::RemoteTrackingInfo>,
    github_issues: &mut Option<Vec<crate::vcs::GitHubIssueInfo>>,
    github_prs: &mut Option<Vec<crate::vcs::GitHubPrInfo>>,
    github_actions: &mut Option<Vec<crate::vcs::GitHubWorkflowRunInfo>>,
    github_security_alerts: &mut Option<Vec<crate::vcs::GitHubSecurityAlertInfo>>,
    github_status_msg: &mut Option<String>,
    github_refresh_in_flight_seq: &mut Option<u64>,
    last_github_refresh: &mut Option<std::time::Instant>,
) {
    *git_remote_info = None;
    *github_issues = None;
    *github_prs = None;
    *github_actions = None;
    *github_security_alerts = None;
    *github_status_msg = None;
    *github_refresh_in_flight_seq = None;
    *last_github_refresh = None;
}

#[allow(clippy::too_many_arguments)]
pub(super) fn apply_github_refresh_results(
    github_issues: &mut Option<Vec<crate::vcs::GitHubIssueInfo>>,
    github_prs: &mut Option<Vec<crate::vcs::GitHubPrInfo>>,
    github_actions: &mut Option<Vec<crate::vcs::GitHubWorkflowRunInfo>>,
    github_security_alerts: &mut Option<Vec<crate::vcs::GitHubSecurityAlertInfo>>,
    github_status_msg: &mut Option<String>,
    issues_res: Result<Vec<crate::vcs::GitHubIssueInfo>, String>,
    prs_res: Result<Vec<crate::vcs::GitHubPrInfo>, String>,
    actions_res: Result<Vec<crate::vcs::GitHubWorkflowRunInfo>, String>,
    alerts_res: Result<Vec<crate::vcs::GitHubSecurityAlertInfo>, String>,
) {
    let mut errors = Vec::new();
    match issues_res {
        Ok(issues) => *github_issues = Some(issues),
        Err(e) => errors.push(format!("Issues: {e}")),
    }
    match prs_res {
        Ok(prs) => *github_prs = Some(prs),
        Err(e) => errors.push(format!("PRs: {e}")),
    }
    match actions_res {
        Ok(runs) => *github_actions = Some(runs),
        Err(e) => errors.push(format!("Actions: {e}")),
    }
    match alerts_res {
        Ok(alerts) => *github_security_alerts = Some(alerts),
        Err(e) => errors.push(format!("Security alerts: {e}")),
    }
    *github_status_msg = if errors.is_empty() {
        None
    } else {
        Some(errors.join(" | "))
    };
}

/// Pure target resolution for `Ctrl+F` / `Cmd+F` (`FindInView`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum FindTarget {
    /// Terminal PTY has focus — pass `Ctrl+F` through to the shell.
    TerminalPassthrough,
    /// Center Event Log search input.
    Log,
    /// Center Chat inline Find bar.
    Chat,
    /// Inspector: File Tree filter input.
    InspectorFileTree,
    /// Inspector: Git -> Branches filter input.
    InspectorGitBranches,
    /// Inspector: Git -> Changes (working diff) filter input.
    InspectorGitChanges,
    /// Inspector: Git -> Graph filter input.
    InspectorGitGraph,
    /// Inspector: Git -> 3-Way Diff filter input.
    InspectorGitDiff3Way,
    /// Inspector: Mission -> Artifacts filter input.
    InspectorArtifacts,
    /// Inspector: Visualizer -> Dependencies (Crates & Modules) filter input.
    InspectorVisualizerDependencies,
    /// Inspector: Visualizer -> Features filter input.
    InspectorVisualizerFeatures,
    /// Inspector: Visualizer -> Nucleus Graph search input.
    InspectorVisualizerNucleus,
}

#[allow(clippy::too_many_arguments)]
pub(super) fn resolve_find_target(
    terminal_focused: bool,
    inspector_collapsed: bool,
    inspector_focused: bool,
    chat_tab: ChatTab,
    right_rail_tab: RightRailTab,
    git_subtab: GitSubtab,
    mission_subtab: MissionSubtab,
    visualizer_mode: VisualizerMode,
    file_preview_open: bool,
) -> FindTarget {
    if terminal_focused {
        return FindTarget::TerminalPassthrough;
    }

    if !inspector_collapsed && inspector_focused {
        let inspector_target = match right_rail_tab {
            RightRailTab::FileTree if !file_preview_open => Some(FindTarget::InspectorFileTree),
            RightRailTab::Git => match git_subtab {
                GitSubtab::Branches => Some(FindTarget::InspectorGitBranches),
                GitSubtab::Changes => Some(FindTarget::InspectorGitChanges),
                GitSubtab::Graph => Some(FindTarget::InspectorGitGraph),
                GitSubtab::Diff3Way => Some(FindTarget::InspectorGitDiff3Way),
                GitSubtab::Worktrees | GitSubtab::Remote => None,
            },
            RightRailTab::Mission => match mission_subtab {
                MissionSubtab::Artifacts => Some(FindTarget::InspectorArtifacts),
                MissionSubtab::Plan
                | MissionSubtab::Timeline
                | MissionSubtab::Schedules
                | MissionSubtab::Gate => None,
            },
            RightRailTab::Visualizer => match visualizer_mode {
                VisualizerMode::CratesAndModules => Some(FindTarget::InspectorVisualizerDependencies),
                VisualizerMode::Features => Some(FindTarget::InspectorVisualizerFeatures),
                VisualizerMode::NucleusGraph => Some(FindTarget::InspectorVisualizerNucleus),
                VisualizerMode::Swarm3D => None,
            },
            RightRailTab::Terminal | RightRailTab::FileTree => None,
        };
        if let Some(target) = inspector_target {
            return target;
        }
    }

    match chat_tab {
        ChatTab::Log => FindTarget::Log,
        ChatTab::Chat | ChatTab::Stats => FindTarget::Chat,
    }
}

/// Pure state transition for `Ctrl+F` in the Chat tab.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ChatSearchToggleAction {
    /// Inline Chat Find bar is closed: open and focus it without mutating `self.input`.
    OpenAndFocus,
    /// Inline Chat Find bar is already open, but focus is elsewhere: focus the search box.
    FocusExisting,
    /// Inline Chat Find bar is open and already focused: close, clear filter, and restore focus to composer.
    CloseAndRestoreComposer,
}

pub(super) fn chat_search_toggle_action(
    is_open: bool,
    is_focused: bool,
) -> ChatSearchToggleAction {
    if !is_open {
        ChatSearchToggleAction::OpenAndFocus
    } else if is_focused {
        ChatSearchToggleAction::CloseAndRestoreComposer
    } else {
        ChatSearchToggleAction::FocusExisting
    }
}

/// Returns `true` only when the composer holds a legacy `/find` or `/search` command,
/// ensuring dismissing Chat Find never clobbers an unsent user draft in `self.input`.
pub(super) fn should_clear_composer_on_chat_find_dismiss(composer_text: &str) -> bool {
    crate::text::find_query(composer_text).is_some()
}

/// Resolve a relative, absolute, or WSL-Linux path for `ContextMenuAction::OpenInFolder`.
pub(super) fn resolve_open_in_folder_target(repo_root: &std::path::Path, path: &str) -> PathBuf {
    let trimmed = path.trim();
    if trimmed.starts_with('/') {
        if let Some((distro, _)) = hadron_lattice::wsl::parse_wsl_unc_path(repo_root) {
            return hadron_lattice::wsl::format_wsl_unc_path(&distro, std::path::Path::new(trimmed));
        }
    }
    repo_root.join(trimmed)
}

/// Pure polarity toggle target: dark -> `Daylight`, light -> remembered dark preset
/// (falling back to `Obsidian` if `last_dark_preset` was somehow non-dark).
pub(super) fn next_theme_polarity_preset(
    is_currently_dark: bool,
    last_dark_preset: crate::config::ThemePreset,
) -> crate::config::ThemePreset {
    if is_currently_dark {
        crate::config::ThemePreset::Daylight
    } else if last_dark_preset.is_dark() {
        last_dark_preset
    } else {
        crate::config::ThemePreset::Obsidian
    }
}

/// Build a validated, strictly non-waking [`Kind::Reaction`] event authored by
/// [`Actor::Human`]. Returns `None` if `emoji` fails [`hadron_lattice::sanitize_reaction_emoji`].
pub(super) fn build_human_reaction_event(
    target_event_id: hadron_lattice::Ulid,
    emoji: &str,
) -> Option<Event> {
    Event::new_reaction(Actor::Human, &target_event_id.to_string(), emoji).ok()
}

#[cfg(test)]
mod workspace_search_tests {
    use super::*;

    #[test]
    fn build_human_reaction_event_constructs_non_waking_validated_reaction() {
        let target = hadron_lattice::Ulid::new();
        let ev = build_human_reaction_event(target, " ✨ ").expect("valid emoji");
        assert_eq!(ev.from, Actor::Human);
        assert_eq!(ev.to, None);
        assert_eq!(
            hadron_lattice::Channel::classify(&ev),
            hadron_lattice::Channel::Ephemeral
        );
        assert_eq!(
            ev.kind,
            Kind::Reaction {
                target,
                emoji: "✨".to_string(),
            }
        );
        assert!(build_human_reaction_event(target, "   ").is_none());
        assert!(build_human_reaction_event(target, "bad\nline").is_none());
    }

    #[test]
    fn workspace_search_delay_distinguishes_debounced_typing_from_immediate_triggers() {
        assert_eq!(
            workspace_search_delay(false),
            std::time::Duration::from_millis(WORKSPACE_SEARCH_DEBOUNCE_MS)
        );
        assert_eq!(workspace_search_delay(true), std::time::Duration::ZERO);
    }

    #[test]
    fn dismiss_focused_inspector_search_handles_workspace_search_inputs() {
        let src = crate::app::widgets::prod_code_only(include_str!("mod.rs"));
        let dismiss_fn = src
            .split("fn dismiss_focused_inspector_search(")
            .nth(1)
            .and_then(|rest| rest.split("pub(super) fn has_active_chat_find(").next())
            .expect("dismiss_focused_inspector_search in actions/mod.rs");
        assert!(
            dismiss_fn.contains("workspace_search_input"),
            "Escape dismiss must clear/defocus workspace_search_input"
        );
        assert!(
            dismiss_fn.contains("workspace_search_path_input"),
            "Escape dismiss must clear/defocus workspace_search_path_input"
        );
    }
}

