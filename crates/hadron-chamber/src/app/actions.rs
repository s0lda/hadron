//! Command dispatch and state-mutation handlers for the chamber: chat `/commands`,
//! tab/window cycling, roster selection, context-menu actions, per-quark and global
//! permission-mode changes, reboot/enable/adopt/remove, permission answers, and the
//! team-file persistence behind them. The `&mut self` verbs the UI invokes, split from
//! the view code that calls them.

use super::*;
use std::io::Write;

/// Append one line to a nucleus file, creating it if it doesn't exist yet. `/learn`
/// writes straight to disk (see `handle_chat_command`'s `"learn"` arm) rather than
/// riding the field, so this is a plain filesystem append, not an event.
fn append_line(path: &std::path::Path, line: &str) -> std::io::Result<()> {
    let mut f = std::fs::OpenOptions::new().create(true).append(true).open(path)?;
    f.write_all(line.as_bytes())
}

/// Execute an async gluon future on a shared chamber Tokio runtime from a background
/// thread, avoiding per-command runtime construction/teardown.
fn block_on_shared_tokio<F, T>(fut: F) -> std::io::Result<T>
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

struct SaveFlightGuard<'a>(&'a SaveLane);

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
    const fn new() -> Self {
        Self {
            latest_gen: std::sync::atomic::AtomicU64::new(0),
            snapshot_epoch: std::sync::atomic::AtomicU64::new(0),
            in_flight: std::sync::atomic::AtomicUsize::new(0),
            write_lock: std::sync::Mutex::new(0),
        }
    }

    fn next_generation(&self) -> u64 {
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

    fn begin_optimistic_save(&self) -> (u64, SaveFlightGuard<'_>) {
        use std::sync::atomic::Ordering;
        self.in_flight.fetch_add(1, Ordering::SeqCst);
        self.snapshot_epoch.fetch_add(1, Ordering::SeqCst);
        let generation = self.next_generation();
        (generation, SaveFlightGuard(self))
    }

    fn save_if_latest<F>(&self, generation: u64, write_fn: F) -> std::io::Result<bool>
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
    fn mutate_serialized<T, F>(&self, mutate_fn: F) -> (u64, T)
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TeamSaveLane {
    Repo,
    Global,
}

/// Two-lane (`repo` / `global`) generation-serialized coordinator for `team.json`
/// persistence so UI-thread mutations project optimistically while background disk
/// writes never interleave or allow older snapshots to overwrite newer ones.
struct TeamSaveCoordinator {
    repo: SaveLane,
    global: SaveLane,
}

impl TeamSaveCoordinator {
    const fn new() -> Self {
        Self {
            repo: SaveLane::new(),
            global: SaveLane::new(),
        }
    }

    fn lane(&self, lane: TeamSaveLane) -> &SaveLane {
        match lane {
            TeamSaveLane::Repo => &self.repo,
            TeamSaveLane::Global => &self.global,
        }
    }

    fn next_generation(&self, lane: TeamSaveLane) -> u64 {
        self.lane(lane).next_generation()
    }

    fn save_if_latest<F>(
        &self,
        lane: TeamSaveLane,
        generation: u64,
        write_fn: F,
    ) -> std::io::Result<bool>
    where
        F: FnOnce() -> std::io::Result<()>,
    {
        self.lane(lane).save_if_latest(generation, write_fn)
    }
}

static TEAM_SAVE_COORDINATOR: TeamSaveCoordinator = TeamSaveCoordinator::new();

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
    /// Where `/clear` and `/resume` park archived sessions. Derived from the field path
    /// so nothing has to be told twice.
    pub(super) fn sessions_dir(&self) -> std::path::PathBuf {
        self.path
            .parent()
            .unwrap_or_else(|| std::path::Path::new(".hadron"))
            .join("sessions")
    }

    /// Asynchronously rebuild `archived_messages` and `sessions` in a single pass on the
    /// background executor, then update the view caches without blocking the UI thread.
    /// Called at startup (on WSL) and after `/clear` or `/resume`, the only writers of an archive.
    pub(super) fn reload_archives_in_background(&mut self, cx: &mut Context<Self>) {
        let dir = self.sessions_dir();
        cx.spawn(async move |this, cx| {
            let (archived_messages, sessions) = cx
                .background_executor()
                .spawn(async move { crate::model::load_archives_and_sessions(&dir) })
                .await;
            let _ = this.update(cx, |chamber, cx| {
                chamber.archived_messages = archived_messages;
                chamber.sessions = sessions;
                chamber.cached_stats.borrow_mut().clear();
                *chamber.cached_eval_report.borrow_mut() = None;
                cx.notify();
            });
        })
        .detach();
    }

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
        self.chat_message_ixs = self.filtered_chat_ixs();
        self.chat_list_state.reset(self.chat_message_ixs.len());
        self.log_message_ixs = self.filtered_log_ixs();
        self.log_list_state.reset(self.log_message_ixs.len());
        self.parsed_markdown.borrow_mut().clear();
        self.log_resolved_mentions.borrow_mut().clear();
        self.turn_summaries.borrow_mut().clear();
        self.cached_stats.borrow_mut().clear();
        *self.cached_eval_report.borrow_mut() = None;
    }

    /// `chat_message_ixs` as the current projection + `chat_search_query` define it —
    /// the one formula every rebuild of that cache goes through.
    fn filtered_chat_ixs(&self) -> Vec<usize> {
        crate::model::filter_chat_message_indices(&self.view.messages, &self.chat_search_query)
    }

    /// `log_message_ixs` as the current projection + Log filters define it.
    fn filtered_log_ixs(&self) -> Vec<usize> {
        crate::model::filter_log_message_indices(
            &self.view.messages,
            &self.log_search_query,
            self.log_kind_filter,
        )
    }

    /// Change the live chat filter (`/find`). In memory only: nothing reaches the
    /// field. A no-op when the query is unchanged, so every composer keystroke can
    /// call it without resetting the list's scroll.
    pub(super) fn set_chat_filter(&mut self, query: &str, cx: &mut Context<Self>) {
        let query = query.trim();
        if self.chat_search_query == query {
            return;
        }
        self.chat_search_query = query.to_string();
        self.chat_message_ixs = self.filtered_chat_ixs();
        self.chat_list_state.reset(self.chat_message_ixs.len());
        self.chat_list_state
            .scroll_to_reveal_item(self.chat_message_ixs.len().saturating_sub(1));
        cx.notify();
    }

    /// Change the Log tab's text query and/or kind pill. In memory only.
    pub(super) fn set_log_filter(
        &mut self,
        query: String,
        kind: crate::model::LogKindFilter,
        cx: &mut Context<Self>,
    ) {
        if self.log_search_query == query && self.log_kind_filter == kind {
            return;
        }
        self.log_search_query = query;
        self.log_kind_filter = kind;
        self.log_message_ixs = self.filtered_log_ixs();
        self.log_list_state.reset(self.log_message_ixs.len());
        self.log_list_state
            .scroll_to_reveal_item(self.log_message_ixs.len().saturating_sub(1));
        cx.notify();
    }

    /// Clear the Log tab's query (input box included) and kind pill.
    pub(super) fn clear_log_filter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.set_log_filter(String::new(), crate::model::LogKindFilter::All, cx);
        // Its `Change` re-enters `set_log_filter` with the same empty query: a no-op.
        self.log_search_input.update(cx, |s, cx| s.set_value("", window, cx));
    }

    /// Ctrl+F: on Chat, focus the composer holding `/find <current query>`; on Log,
    /// focus the Log search box. Inside the terminal the chord belongs to the shell.
    pub(super) fn find_in_view(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.terminal_focus.is_focused(window) {
            cx.propagate();
            return;
        }
        match self.chat_tab {
            ChatTab::Log => {
                window.focus(&self.log_search_input.focus_handle(cx), cx);
                cx.notify();
            }
            ChatTab::Chat | ChatTab::Stats => {
                self.chat_tab = ChatTab::Chat;
                let current = self.input.read(cx).value().to_string();
                if crate::text::find_query(&current).is_some() {
                    window.focus(&self.input.focus_handle(cx), cx);
                    cx.notify();
                } else {
                    let prefill = format!("/find {}", self.chat_search_query);
                    self.prefill_chat_input(&prefill, window, cx);
                }
            }
        }
    }

    /// Whether a chat search is active — either a non-empty query or a `/find`/`/search`
    /// prefix sitting in the composer (such as right after `Ctrl+F` or backspacing the query).
    pub(super) fn has_active_chat_find(&self, cx: &App) -> bool {
        !self.chat_search_query.is_empty()
            || crate::text::find_query(&self.input.read(cx).value()).is_some()
    }

    /// Whether the Event Log has an active text query, kind pill, or non-empty search box.
    pub(super) fn has_active_log_filter(&self, cx: &App) -> bool {
        !self.log_search_query.is_empty()
            || self.log_kind_filter != crate::model::LogKindFilter::All
            || !self.log_search_input.read(cx).value().is_empty()
    }

    /// Esc / the pill's Clear: drop the chat filter, and the `/find` line with it.
    pub(super) fn clear_chat_filter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let current = self.input.read(cx).value().to_string();
        let cleared_prefix = crate::text::find_query(&current).is_some();
        if cleared_prefix {
            self.input.update(cx, |s, cx| s.set_value("", window, cx));
        }
        self.set_chat_filter("", cx);
        if cleared_prefix {
            cx.notify();
        }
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
        let old_chat_count = self.chat_message_ixs.len();
        let old_log_count = self.view.messages.len();
        let old_log_ix_count = self.log_message_ixs.len();

        self.reproject(events);

        if is_pure_append(old_first_ts, old_log_count, &self.view.messages) {
            // A pure append leaves every old row untouched, so the filtered prefix is
            // unchanged and only the appended tail can add entries: splice that tail.
            self.chat_message_ixs = self.filtered_chat_ixs();
            let new_chat_count = self.chat_message_ixs.len();
            if new_chat_count > old_chat_count {
                self.chat_list_state
                    .splice(old_chat_count..old_chat_count, new_chat_count - old_chat_count);
            }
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
            let new_log_count = self.view.messages.len();
            if new_log_count > old_log_count {
                self.cached_stats.borrow_mut().clear();
                *self.cached_eval_report.borrow_mut() = None;
            }
            self.log_message_ixs = self.filtered_log_ixs();
            let new_log_ix_count = self.log_message_ixs.len();
            if new_log_ix_count > old_log_ix_count {
                self.log_list_state
                    .splice(old_log_ix_count..old_log_ix_count, new_log_ix_count - old_log_ix_count);
            }
        } else {
            self.resync_lists_to_projection();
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

    /// Asynchronously refresh local repository health, git remote tracking, GitHub Actions, Security Alerts, and Issues/PRs.
    pub(super) fn refresh_remote_and_github(&mut self, cx: &mut Context<Self>) {
        let repo_root = crate::vcs::repo_root_of(&self.path).to_path_buf();
        self.github_status_msg = Some("Refreshing remote & GitHub...".to_string());
        cx.spawn(async move |this, cx| {
            let (health, remote_info, issues_res, prs_res, actions_res, alerts_res) = cx
                .background_executor()
                .spawn(async move {
                    let health = hadron_gatekeeper::RepoMonitor::check_repo(&repo_root);
                    let remote_info = crate::vcs::get_remote_tracking_info(&repo_root);
                    let issues_res = crate::vcs::fetch_github_issues(&repo_root);
                    let prs_res = crate::vcs::fetch_github_prs(&repo_root);
                    let actions_res = crate::vcs::fetch_github_actions(&repo_root);
                    let alerts_res = crate::vcs::fetch_github_security_alerts(
                        &repo_root,
                        remote_info.repo_slug.as_deref(),
                    );
                    (health, remote_info, issues_res, prs_res, actions_res, alerts_res)
                })
                .await;

            let _ = this.update(cx, |chamber, cx| {
                chamber.repo_health_report = Some(health);
                chamber.git_remote_info = Some(remote_info);
                match issues_res {
                    Ok(issues) => {
                        chamber.github_issues = Some(issues);
                        chamber.github_status_msg = None;
                    }
                    Err(e) => {
                        chamber.github_issues = None;
                        chamber.github_status_msg = Some(e);
                    }
                }
                match prs_res {
                    Ok(prs) => chamber.github_prs = Some(prs),
                    Err(_) => chamber.github_prs = None,
                }
                match actions_res {
                    Ok(runs) => chamber.github_actions = Some(runs),
                    Err(_) => chamber.github_actions = None,
                }
                match alerts_res {
                    Ok(alerts) => chamber.github_security_alerts = Some(alerts),
                    Err(_) => chamber.github_security_alerts = None,
                }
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
        self.post_chat_event(Event::new(from, None, Kind::Message { body }), cx);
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
        self.chat_list_state
            .scroll_to_reveal_item(self.chat_message_ixs.len().saturating_sub(1));
        self.log_list_state
            .scroll_to_reveal_item(self.log_message_ixs.len().saturating_sub(1));
        cx.notify();
    }

    /// Return the cached skill corpus for this workspace without hitting disk on the UI thread.
    fn skill_corpus(&self) -> &[hadron_gluon::skills::ResolvedSkill] {
        &self.cached_skill_corpus
    }
}

/// Fast-reject slash tokens that are filesystem paths or empty before skill/command lookup.
pub(super) fn is_fast_rejected_command(cmd: &str) -> bool {
    cmd.is_empty() || cmd.contains('/') || cmd.contains('\\')
}

/// Resolve a slash command name to `(skill_id, canonical_trigger)` using only in-memory
/// cached skill metadata (zero filesystem walks).
pub(super) fn resolve_skill_command_trigger(
    cmd: &str,
    corpus: &[hadron_gluon::skills::ResolvedSkill],
    cached_skill_ids: &[String],
) -> Option<(String, String)> {
    if is_fast_rejected_command(cmd) {
        return None;
    }
    let aliased = match cmd {
        "brainstorm" => Some("brainstorming"),
        "team-debate" | "debate" => Some("debate"),
        "security" => Some("security-review"),
        "arch" => Some("architecture-audit"),
        "code-review" => Some("reviewing-work"),
        "chaos-test" | "test-engineering" => Some("chaos-testing"),
        "perf-audit" | "optimize" => Some("performance-audit"),
        "simplify" | "refactor" => Some("code-simplification"),
        "contract" => Some("api-design"),
        "triage" | "investigate" => Some("incident-investigation"),
        "curate-memory" => Some("memory-curation"),
        "deprecate" => Some("migration-deprecation"),
        "benchmark" => Some("benchmarking"),
        "team-brainstorm" => Some("team-brainstorm"),
        _ => None,
    };
    let is_known = aliased.is_some()
        || corpus.iter().any(|s| s.id == cmd)
        || crate::text::is_custom_skill_in_list(cmd, cached_skill_ids);
    if !is_known {
        return None;
    }
    let skill_id = aliased.unwrap_or(cmd);
    let trigger = corpus
        .iter()
        .find(|s| s.id == skill_id)
        .and_then(|s| s.triggers.first().cloned())
        .or_else(|| hadron_gluon::skills::canonical_trigger(skill_id).map(String::from))
        .unwrap_or_else(|| skill_id.to_string());
    Some((skill_id.to_string(), trigger))
}

/// Resolve the skill corpus for a field path (built-ins, `~/.hadron/skills`, WSL home
/// skills when applicable, and `<repo>/.hadron/skills`, last wins by id). Safe to call
/// from background threads.
pub(super) fn resolve_skill_corpus_for_field(
    field_path: &std::path::Path,
) -> Vec<hadron_gluon::skills::ResolvedSkill> {
    let repo_dir = crate::vcs::repo_root_of(field_path)
        .join(".hadron")
        .join("skills");
    let global_dir = hadron_lattice::user_hadron_dir().map(|d| d.join("skills"));
    let wsl_dir = hadron_lattice::wsl::wsl_skills_dir_for_field(field_path);

    match (global_dir, wsl_dir) {
        (Some(g), Some(w)) if g != w => {
            let mut base = hadron_gluon::skills::load_skills(Some(&g), Some(&w));
            let mut repo_skill_names = std::collections::HashSet::new();
            if let Ok(entries) = std::fs::read_dir(&repo_dir) {
                for entry in entries.flatten() {
                    let p = entry.path();
                    if p.is_file() && p.extension().and_then(|ext| ext.to_str()) == Some("md") {
                        if let Ok(content) = std::fs::read_to_string(&p) {
                            let (front, _) = hadron_gluon::skills::split_front_matter(&content);
                            if let Some(id) =
                                front.and_then(|f| hadron_gluon::skills::front_matter_value(f, "name"))
                            {
                                repo_skill_names.insert(id.to_string());
                            }
                        }
                    }
                }
            }
            let repo_skills = hadron_gluon::skills::load_skills(None, Some(&repo_dir));
            for s in repo_skills {
                if repo_skill_names.contains(&s.id) {
                    if let Some(pos) = base.iter().position(|existing| existing.id == s.id) {
                        base[pos] = s;
                    } else {
                        base.push(s);
                    }
                }
            }
            base
        }
        (Some(g), _) => hadron_gluon::skills::load_skills(Some(&g), Some(&repo_dir)),
        (None, Some(w)) => hadron_gluon::skills::load_skills(Some(&w), Some(&repo_dir)),
        (None, None) => hadron_gluon::skills::load_skills(None, Some(&repo_dir)),
    }
}

/// Convert a resolved [`Team`] into [`hadron_lattice::QuarkCard`]s for offline evaluation.
pub(super) fn roster_cards_from_team(team: &Team) -> Vec<hadron_lattice::QuarkCard> {
    team.quarks
        .iter()
        .map(|s| hadron_lattice::QuarkCard {
            id: s.id.clone(),
            display_name: s.display_name.clone(),
            flavor: s.flavor.clone(),
            energy: hadron_lattice::EnergyState::Available,
            provider: s.vendor.clone(),
            model: s.model.clone(),
            commands: s.commands.clone(),
            energy_limit: s.energy_limit,
            deny_skills: s.deny_skills.clone(),
            has_forge_tools: false,
        })
        .collect()
}

pub(super) const EVAL_RECENT_MAX: usize = 50;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum EvalCommandArgs {
    Current,
    Recent(usize),
}

fn eval_usage_error(reason: &str) -> String {
    format!(
        "Invalid `/eval` argument: {reason}. Usage: `/eval` or `/eval --recent <1..={EVAL_RECENT_MAX}>` (or `/eval <1..={EVAL_RECENT_MAX}>`)."
    )
}

fn parse_recent_count(raw: &str) -> Result<usize, String> {
    let n = raw
        .parse::<usize>()
        .map_err(|_| eval_usage_error(&format!("expected a positive integer, got `{raw}`")))?;
    if !(1..=EVAL_RECENT_MAX).contains(&n) {
        return Err(eval_usage_error(&format!(
            "`{n}` is out of bounds (expected `1..={EVAL_RECENT_MAX}`)"
        )));
    }
    Ok(n)
}

pub(super) fn parse_eval_args(args: &str) -> Result<EvalCommandArgs, String> {
    let tokens: Vec<&str> = args.split_whitespace().collect();
    match tokens.as_slice() {
        [] => Ok(EvalCommandArgs::Current),
        [raw] => {
            if *raw == "--recent" || *raw == "-r" {
                return Err(eval_usage_error("missing value for `--recent`"));
            }
            if let Some(val) = raw.strip_prefix("--recent=") {
                return parse_recent_count(val).map(EvalCommandArgs::Recent);
            }
            if raw.starts_with('-') {
                return Err(eval_usage_error(&format!("unknown flag `{raw}`")));
            }
            parse_recent_count(raw).map(EvalCommandArgs::Recent)
        }
        ["--recent", raw] | ["-r", raw] => parse_recent_count(raw).map(EvalCommandArgs::Recent),
        _ => Err(eval_usage_error("too many or unrecognized arguments")),
    }
}

/// Format a concise, non-waking `Actor::Gluon` trajectory summary for `/eval`.
/// Never begins with `@` and keeps mention-like tokens inside backticks so posting it
/// to the field wakes no quarks.
pub(super) fn format_eval_command_summary_with_scope(
    report: &hadron_gluon::eval::TrajectoryEvalReport,
    dream: Option<&hadron_lattice::dream::DreamSummary>,
    recent_archives: Option<usize>,
) -> String {
    let gate_rate = report
        .gate
        .pass_rate
        .map(|r| format!("{:.1}%", r * 100.0))
        .unwrap_or_else(|| "n/a".to_string());
    let cache_ratio = report
        .cache_hit_ratio
        .map(|r| format!("{:.1}%", r * 100.0))
        .unwrap_or_else(|| "n/a".to_string());
    let scope_label = match recent_archives {
        Some(n) => format!(" (active + up to {n} recent archive(s))"),
        None => String::new(),
    };

    let mut lines = vec![
        format!(
            "Trajectory Evaluation{scope_label}: {} turn(s) · {} event(s) · {} human msg(s) · {} broadcast(s)",
            report.total_turns, report.total_events, report.human_messages, report.broadcast_count
        ),
        format!(
            "- **Routing & Skills**: {} double-wake(s) · {} skill misfire(s) · {} legacy misfire(s) prevented",
            report.double_wake_incidents.len(),
            report.skill_misfires.len(),
            report.legacy_misfires_prevented
        ),
        format!(
            "- **Merge Gate & Cache**: {}/{} passed ({}) · cache hit ratio {}",
            report.gate.passed,
            report.gate.passed + report.gate.blocked,
            gate_rate,
            cache_ratio
        ),
        format!(
            "- **Reliability**: {} turn error(s) · {} stream retr(ies) · {} quota skip(s) · {} worktree error(s) · {} Rule 1 / {} evidence advisor(ies)",
            report.reliability.turn_errors,
            report.reliability.stream_error_retries,
            report.reliability.quota_depleted_skips,
            report.reliability.worktree_errors,
            report.reliability.liveness_advisories,
            report.reliability.evidence_claim_advisories,
        ),
    ];

    if !report.skill_histogram.is_empty() {
        let mut sorted: Vec<(&str, usize)> = report
            .skill_histogram
            .iter()
            .map(|(k, v)| (k.as_str(), *v))
            .collect();
        sorted.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(b.0)));
        let top: Vec<String> = sorted
            .into_iter()
            .take(5)
            .map(|(id, count)| format!("`{id}` ({count})"))
            .collect();
        lines.push(format!("- **Top skills**: {}", top.join(", ")));
    }

    for inc in report.double_wake_incidents.iter().take(3) {
        lines.push(format!(
            "- **Double-wake**: `{}` — {}",
            inc.actor.as_str(),
            inc.reason
        ));
    }
    for mis in report.skill_misfires.iter().take(3) {
        lines.push(format!(
            "- **Skill misfire**: `{}` (`{}`) — {}",
            mis.actor.as_str(),
            mis.skill_id,
            mis.reason
        ));
    }

    if let Some(d) = dream {
        lines.push(format!(
            "- **DreamDaemon**: {} notes scanned · {} dead link(s) · {} duplicate slug(s) · {} stale worktree(s) · {} orphan(s)",
            d.notes_scanned,
            d.dead_index_links.len(),
            d.duplicate_index_slugs.len(),
            d.stale_worktrees_found,
            d.orphan_notes.len()
        ));
    } else {
        lines.push("- **DreamDaemon**: no persisted summary yet (run `/dream` to generate)".to_string());
    }

    lines.join("\n")
}

/// Build the post-`/clear` seed events (the `/clear` command notice, optional active-plan
/// preservation notice, default permission mode seed, and resident ACP reboots).
pub(super) fn build_post_clear_events(
    session_id: &str,
    default_mode: hadron_lattice::Mode,
    roster: &[crate::model::RosterRow],
    keep_context_plan: Option<String>,
) -> Vec<Event> {
    let mut post_events = Vec::with_capacity(3 + roster.len());

    // Record post-clear command event into the fresh field.
    post_events.push(Event::new(
        Actor::Human,
        None,
        Kind::Command {
            cmd: "/clear".to_string(),
            exit: 0,
            out_summary: format!("Session reset (archived {session_id})"),
        },
    ));

    if let Some(plan_name) = keep_context_plan {
        post_events.push(Event::new(
            Actor::Gluon,
            None,
            Kind::Message {
                body: format!("Mission context preserved for active plan: {}", plan_name),
            },
        ));
    }

    if let Some(seed) = crate::model::default_mode_seed(default_mode) {
        post_events.push(seed);
    }

    post_events.extend(crate::model::post_clear_reboots(roster));
    post_events
}

/// Persist a `/clear` operation to disk: archive `field_path` into `session_dir/field.jsonl`
/// (including a pre-clear audit event) and atomically replace `field_path` with `post_events`.
pub(super) fn perform_clear_field_with_events(
    field_path: &std::path::Path,
    session_dir: &std::path::Path,
    session_id: &str,
    post_events: &[Event],
) -> Result<(), std::io::Error> {
    std::fs::create_dir_all(session_dir)?;

    // Stamp or refine an inferred session name before archiving (never overwriting a
    // manual human `/rename`), so archived `field.jsonl` files carry a durable title.
    if let Ok(existing_events) = io::read_events(field_path) {
        if let Some(inferred) = hadron_lattice::should_emit_auto_session_name(&existing_events) {
            let name_ev = Event::new(
                Actor::Gluon,
                None,
                Kind::SessionName { name: inferred },
            );
            if let Err(e) = io::append_event(field_path, &name_ev) {
                eprintln!("chamber: failed to append inferred session name before clear: {e}");
                return Err(e);
            }
        }
    }

    // Record pre-clear command event into the field before archiving.
    let pre_clear_ev = Event::new(
        Actor::Human,
        None,
        Kind::Command {
            cmd: "/clear".to_string(),
            exit: 0,
            out_summary: format!("Archiving session to {session_id}"),
        },
    );
    if let Err(e) = io::append_event(field_path, &pre_clear_ev) {
        eprintln!("chamber: failed to append pre-clear event: {e}");
        return Err(e);
    }

    let archive_path = session_dir.join("field.jsonl");
    std::fs::copy(field_path, &archive_path)?;

    if let Err(e) = io::replace_events(field_path, post_events) {
        eprintln!("chamber: failed to write post-clear seed events: {e}");
        return Err(e);
    }

    Ok(())
}

/// Execute a full `/clear` disk transition in strict causal order:
/// 1. Reset/detach worktrees first so no stale `quark/*` branch lingers when Gluon wakes.
/// 2. Archive and replace `field_path` with `post_events`.
/// 3. Notify the daemon only after both worktree reset and field replacement succeed.
pub(super) fn clear_session_in_order<R, N>(
    field_path: &std::path::Path,
    session_dir: &std::path::Path,
    session_id: &str,
    post_events: &[Event],
    reset_worktrees: R,
    wake_daemon: N,
) -> bool
where
    R: FnOnce(),
    N: FnOnce(&std::path::Path),
{
    reset_worktrees();
    match perform_clear_field_with_events(field_path, session_dir, session_id, post_events) {
        Err(e) => {
            eprintln!("chamber: failed to clear session: {e}");
            false
        }
        Ok(()) => {
            wake_daemon(field_path);
            true
        }
    }
}

/// Archive the current field to `session_dir`, reset `field_path`, and seed the new field
/// with a post-clear `/clear` command event, the default mode seed, and resident reboots.
///
/// Both pre-clear and post-clear command events are recorded to make `/clear` observable
/// in the Event Log (preserving auditability in both the archived and newly active fields).
#[cfg(test)]
pub(super) fn perform_clear_field(
    field_path: &std::path::Path,
    session_dir: &std::path::Path,
    session_id: &str,
    default_mode: hadron_lattice::Mode,
    roster: &[crate::model::RosterRow],
    keep_context_plan: Option<String>,
) -> Result<Vec<Event>, std::io::Error> {
    let post_events = build_post_clear_events(session_id, default_mode, roster, keep_context_plan);
    perform_clear_field_with_events(field_path, session_dir, session_id, &post_events)?;
    Ok(post_events)
}

impl Chamber {
    pub(super) fn handle_chat_command(
        &mut self,
        cmd: &str,
        args: &str,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if is_fast_rejected_command(cmd) {
            return false;
        }
        match cmd {
            "exit" | "quit" => {
                cx.quit();
                true
            }
            "toggle-roster" => {
                self.toggle_rail(Rail::Roster, _window, cx);
                true
            }
            "toggle-inspector" => {
                self.toggle_rail(Rail::Inspector, _window, cx);
                true
            }
            "projects" => {
                self.project_switcher_open = true;
                cx.notify();
                true
            }
            "open" => {
                let trimmed = args.trim();
                if trimmed.is_empty() {
                    self.toggle_project_switcher(cx);
                } else {
                    self.open_project_path(trimmed, _window, cx);
                }
                true
            }
            "clear" => {
                let clear_mode = match parse_clear_mode(args) {
                    Ok(mode) => mode,
                    Err(usage) => {
                        self.post_chat_message(Actor::Gluon, usage, cx);
                        return true;
                    }
                };
                if clear_mode == ClearMode::Soft {
                    // Soft clear: reset field and in-memory chat view projection without resetting worktrees or archiving
                    let post_events = build_post_clear_events(
                        "soft",
                        self.prefs.default_mode,
                        &self.view.roster,
                        None,
                    );
                    let field_path = self.path.clone();
                    let post_events_bg = post_events.clone();
                    self.sync_view(&post_events);
                    self.resync_lists_to_projection();
                    cx.notify();
                    self.field_write_queue.enqueue(cx, move || {
                        if let Err(e) = io::replace_events(&field_path, &post_events_bg) {
                            eprintln!("chamber: failed to soft-clear session: {e}");
                        } else {
                            crate::rpc_client::notify_daemon_wake(&field_path);
                        }
                    });
                    return true;
                }

                let keep_context = clear_mode == ClearMode::KeepContext;
                let plan_info = if keep_context {
                    self.last_plan_path
                        .as_ref()
                        .map(|p| std::path::Path::new(p).file_name().unwrap_or_default().to_string_lossy().to_string())
                        .or_else(|| Some("active plan".to_string()))
                } else {
                    self.last_plan_path = None;
                    *self.cached_plan_dag.borrow_mut() = None;
                    None
                };

                let session_id = chrono::Local::now().format("%Y%m%d_%H%M%S").to_string();
                let session_dir = self.sessions_dir().join(&session_id);
                let default_mode = self.prefs.default_mode;
                let roster = self.view.roster.clone();
                let field_path = self.path.clone();
                let repo_root = crate::vcs::repo_root_of(&self.path).to_path_buf();

                let post_events = build_post_clear_events(
                    &session_id,
                    default_mode,
                    &roster,
                    plan_info,
                );
                self.sync_view(&post_events);
                self.resync_lists_to_projection();
                cx.notify();

                let (done_tx, done_rx) = std::sync::mpsc::channel::<bool>();
                self.field_write_queue.enqueue(cx, move || {
                    let ok = clear_session_in_order(
                        &field_path,
                        &session_dir,
                        &session_id,
                        &post_events,
                        || {
                            if let Err(e) =
                                hadron_gluon::worktree::reset_worktrees_on_clear(&repo_root)
                            {
                                eprintln!("chamber: failed to reset worktrees on /clear: {e}");
                            }
                        },
                        |path| {
                            crate::rpc_client::notify_daemon_wake(path);
                        },
                    );
                    let _ = done_tx.send(ok);
                });

                let sessions_dir = self.sessions_dir();
                cx.spawn(async move |this, cx| {
                    let archived_and_sessions = cx
                        .background_executor()
                        .spawn(async move {
                            let ok = done_rx.recv().unwrap_or(false);
                            ok.then(|| crate::model::load_archives_and_sessions(&sessions_dir))
                        })
                        .await;
                    let _ = this.update(cx, |chamber, cx| {
                        if let Some((archived_messages, sessions)) = archived_and_sessions {
                            chamber.archived_messages = archived_messages;
                            chamber.sessions = sessions;
                            chamber.cached_stats.borrow_mut().clear();
                        } else {
                            chamber.show_toast(
                                toasts::ToastKind::Error,
                                "Failed to archive and clear field on disk",
                                Some(5),
                                cx,
                            );
                        }
                        cx.notify();
                    });
                })
                .detach();
                true
            }
            // The skill commands. Each posts an ordinary human message whose text
            // carries the skill's own canonical trigger, because the engine selects
            // the procedure by matching that text (`skills::select` is a pure
            // function of the task text) — there is no separate "load a skill"
            // channel to use. `/team-brainstorm` addresses the whole roster; the
            // other three address the named quark, or the orchestrator when the
            // human names nobody.
            "commands" | "help" => {
                self.post_chat_message(
                    Actor::Gluon,
                    crate::text::help_body_with_skill_ids(&self.cached_skill_ids),
                    cx,
                );
                true
            }
            "schedule" => {
                let repo_root = crate::vcs::repo_root_of(&self.path).to_path_buf();
                self.handle_schedule_command(args, &repo_root, cx);
                true
            }
            "rules" => {
                let repo_root = crate::vcs::repo_root_of(&self.path).to_path_buf();
                self.handle_rules_command(args, &repo_root, cx);
                true
            }
            "goal" => {
                let trimmed = args.trim();
                if trimmed.is_empty() {
                    self.post_chat_message(
                        Actor::Gluon,
                        "Usage: `/goal <objective>`\nLaunch an end-to-end autonomous swarm mission: research, spec, plan, and dispatch across Quarks to 100% completion.\n\n*Tip: Works best when the orchestrator/swarm is in Bypass mode (`/mode bypass`), or Auto mode if you prefer interactive permission prompts.*".to_string(),
                        cx,
                    );
                } else {
                    let msg = format!(
                        "@orchestrator /writing-plans Objective: {trimmed}\n\nExecute this end-to-end goal autonomously across the swarm: research context, write design spec in `.hadron/docs/specs/`, create actionable plan in `.hadron/docs/plans/`, dispatch tasks across available worker quarks (`@<quark>`), verify each task, and drive to 100% completion."
                    );
                    self.post_skill_command_message("writing-plans", msg, cx);
                }
                true
            }
            "loop" => {
                let trimmed = args.trim();
                if trimmed.is_empty() {
                    self.post_chat_message(
                        Actor::Gluon,
                        "Usage: `/loop [count] <task>`\nExecute an iterative autonomous execution loop until complete or test suite passes.\n\n*Tip: Works best in Bypass mode (`/mode bypass`).*".to_string(),
                        cx,
                    );
                } else {
                    let (named, rest) = crate::text::split_target(trimmed);
                    let target = named.unwrap_or(hadron_gluon::router::ORCHESTRATOR_ALIAS);
                    let msg = format!(
                        "@{target} /loop {rest}\n\nIterate autonomously on this task until complete or verification passes, checking progress and fixing any errors in a continuous execution loop."
                    );
                    self.post_chat_message(Actor::Human, msg, cx);
                }
                true
            }
            "team-review" => {
                let trimmed = args.trim();
                let (named, target_branch) = crate::text::split_target(trimmed);
                let target = named.unwrap_or(hadron_gluon::router::TEAM_ALIAS);
                let branch_info = if target_branch.is_empty() {
                    "active branch".to_string()
                } else {
                    format!("branch `{target_branch}`")
                };
                let msg = format!(
                    "@{target} /reviewing-work\n\nRun multi-quark peer review board on {branch_info}. Inspect code changes across Security (Rule 7), Architecture & SSOT (Rules 3, 8), and Code Simplicity (Rule 10), and provide line annotations with synthesized verdict."
                );
                self.post_skill_command_message("reviewing-work", msg, cx);
                true
            }
            "bakeoff" => {
                let trimmed = args.trim();
                if trimmed.is_empty() {
                    self.post_chat_message(
                        Actor::Gluon,
                        "Usage: `/bakeoff <task_description>`\nSpawn a speculative tournament bake-off across competing solutions and fast-forward the winning branch.".to_string(),
                        cx,
                    );
                } else {
                    let hadron_dir = hadron_lattice::hadron_dir_of(&self.path);
                    let spec_id = format!("bakeoff-{}", chrono::Utc::now().timestamp_millis());
                    let task_desc = trimmed.to_string();
                    let tracked_quarks: Vec<String> = resolve_team(&self.team, &self.global)
                        .quarks
                        .iter()
                        .filter(|s| s.enabled && s.flavor == hadron_lattice::Flavor::Worker)
                        .map(|s| s.id.as_str().to_string())
                        .collect();
                    let msg = format!(
                        "@orchestrator /dispatching-parallel-agents Task: {trimmed}\n\nExecute speculative tournament bake-off: spawn 2-3 candidate quarks with isolated worktree branches exploring alternative implementations, benchmark via Merge Gate, evaluate WinnerReport, and fast-forward winning solution."
                    );
                    cx.spawn(async move |this, cx| {
                        let save_res = cx
                            .background_executor()
                            .spawn(async move {
                                hadron_gluon::BakeOffManager::new(&spec_id, &task_desc)
                                    .with_tracked_quarks(tracked_quarks)
                                    .save_active(&hadron_dir)
                            })
                            .await;
                        let _ = this.update(cx, |this, cx| {
                            if let Err(e) = save_res {
                                this.post_chat_message(
                                    Actor::Gluon,
                                    format!("Bake-off manifest write failed: {e}"),
                                    cx,
                                );
                            } else {
                                this.post_skill_command_message("dispatching-parallel-agents", msg, cx);
                            }
                        });
                    })
                    .detach();
                }
                true
            }
            "grill-me" => {
                let trimmed = args.trim();
                if trimmed.is_empty() {
                    self.post_chat_message(
                        Actor::Gluon,
                        "Usage: `/grill-me <feature_topic>`\nInitiate an interactive requirement grilling interview before authoring specs and plans.".to_string(),
                        cx,
                    );
                } else {
                    let msg = format!(
                        "@orchestrator /grill-me Topic: {trimmed}\n\nInitiate interactive requirement alignment interview for `{trimmed}`. Ask 2-4 clarifying questions covering invariants, trade-offs, and non-obvious constraints before synthesizing specification."
                    );
                    self.post_skill_command_message("grill-me", msg, cx);
                }
                true
            }
            "research" => {
                let trimmed = args.trim();
                if trimmed.is_empty() {
                    self.post_chat_message(
                        Actor::Gluon,
                        "Usage: `/research <topic>`\nInitiate an exploratory research investigation and persist structured findings to `.hadron/docs/research/`.".to_string(),
                        cx,
                    );
                } else {
                    let (named, topic) = crate::text::split_target(trimmed);
                    let target = named.unwrap_or(hadron_gluon::router::ORCHESTRATOR_ALIAS);
                    let msg = format!(
                        "@{target} /research Topic: {topic}\n\nConduct thorough architectural and technical research on `{topic}`: analyze current codebase mechanisms, evaluate trade-offs and constraints, persist structured findings to `.hadron/docs/research/`, and recommend actionable next steps."
                    );
                    self.post_chat_message(Actor::Human, msg, cx);
                }
                true
            }
            "home" => {
                let trimmed = args.trim();
                let (named, _) = crate::text::split_target(trimmed);
                let target_name = named.or_else(|| {
                    let first_word = trimmed.split_whitespace().next()?;
                    (!first_word.is_empty()).then_some(first_word)
                });

                let default_quark = super::default_roster_quark_id(&self.view.roster);

                let target_id = if let Some(target) = target_name {
                    let cleaned = target.trim_start_matches('@');
                    Some(
                        self.view
                            .roster
                            .iter()
                            .find(|r| {
                                r.id.eq_ignore_ascii_case(cleaned)
                                    || self.resolve_identity(&r.id).name.eq_ignore_ascii_case(cleaned)
                            })
                            .map(|r| r.id.clone())
                            .unwrap_or_else(|| cleaned.to_string()),
                    )
                } else if let Some(sel_ix) = self.selected_quark_ix {
                    self.view
                        .roster
                        .get(sel_ix)
                        .map(|r| r.id.clone())
                        .or(default_quark)
                } else {
                    default_quark
                };

                if let Some(target_id) = target_id {
                    self.open_quark_info(target_id, InfoTab::Home, cx);
                } else {
                    self.post_chat_message(
                        Actor::Gluon,
                        "No quark is seated in the roster yet.".to_string(),
                        cx,
                    );
                }
                true
            }
            "canvas" => {
                for row in self.view.roster.iter().filter(|r| r.enabled && r.adopted) {
                    self.split_canvas.add_quark(&row.id);
                }
                self.split_canvas.cycle_focus();
                let columns = self.split_canvas.calculate_columns();
                if self.interactive_canvas.elements.is_empty() {
                    self.interactive_canvas.add_element(render::canvas::CanvasElement::new(
                        "header", 0.0, 0.0, 800.0, 60.0, "Hadron Chamber Header", "#1f2430",
                    ));
                    self.interactive_canvas.add_element(render::canvas::CanvasElement::new(
                        "roster", 0.0, 60.0, 240.0, 540.0, "Swarm Roster", "#242936",
                    ));
                    self.interactive_canvas.add_element(render::canvas::CanvasElement::new(
                        "chat", 240.0, 60.0, 560.0, 540.0, "Field Chat", "#1b1d24",
                    ));
                }
                self.right_rail_tab = RightRailTab::Visualizer;
                self.prefs.inspector_collapsed = false;
                self.post_chat_message(
                    Actor::Gluon,
                    format!(
                        "Interactive Canvas & Split Grid: Active elements: {}, Active tiles: {}, Split columns: {}, Viewport: 800x600.",
                        self.interactive_canvas.elements.len(),
                        self.split_canvas.active_tiles().len(),
                        columns
                    ),
                    cx,
                );
                true
            }
            "intercom" => {
                let next_status = match self.audio_intercom.status() {
                    audio_intercom::IntercomStatus::Idle => audio_intercom::IntercomStatus::Listening,
                    audio_intercom::IntercomStatus::Listening => {
                        let speaker = args
                            .trim()
                            .split_whitespace()
                            .next()
                            .map(|t| t.trim_start_matches('@').to_string())
                            .filter(|s| !s.is_empty())
                            .unwrap_or_else(|| "operator".to_string());
                        self.audio_intercom.enqueue_audio(audio_intercom::AudioPacket {
                            quark_id: speaker.clone(),
                            timestamp_ms: chrono::Utc::now().timestamp_millis().max(0) as u64,
                            sample_rate: 16_000,
                            samples: Vec::new(),
                        });
                        audio_intercom::IntercomStatus::Speaking(speaker)
                    }
                    audio_intercom::IntercomStatus::Speaking(_) => {
                        let _ = self.audio_intercom.pop_audio();
                        audio_intercom::IntercomStatus::Muted
                    }
                    audio_intercom::IntercomStatus::Muted => {
                        self.audio_intercom.clear_queue();
                        audio_intercom::IntercomStatus::Idle
                    }
                };
                self.audio_intercom.set_status(next_status.clone());
                let speaking_flag = self.audio_intercom.is_speaking();
                self.post_chat_message(
                    Actor::Gluon,
                    format!(
                        "Audio Intercom (local software queue — no OS audio I/O bridge connected): Status `{:?}` (Speaking: {}, Queued markers: {}).",
                        next_status,
                        speaking_flag,
                        self.audio_intercom.queue_len()
                    ),
                    cx,
                );
                true
            }
            "dream" => {
                let repo_root = crate::vcs::repo_root_of(&self.path).to_path_buf();
                self.spawn_background_command_notice(
                    move || {
                        let summary = hadron_gluon::dream_daemon::DreamDaemon::run_cycle(&repo_root);
                        let preview = |label: &str, items: &[String]| -> Option<String> {
                            if items.is_empty() {
                                return None;
                            }
                            let shown: Vec<&str> = items.iter().take(6).map(String::as_str).collect();
                            let extra = if items.len() > 6 {
                                format!(" (+{} more)", items.len() - 6)
                            } else {
                                String::new()
                            };
                            Some(format!("- {label} ({}): `{}`{extra}", items.len(), shown.join("`, `")))
                        };
                        let mut lines = vec![format!(
                            "Sleep & Dream Maintenance: scanned {} notes, cleaned {} empty notes, {} orphan(s), {} dead link(s), {} duplicate slug(s), {} cold note(s), {} stale worktree(s).",
                            summary.notes_scanned,
                            summary.notes_cleaned,
                            summary.orphan_notes.len(),
                            summary.dead_index_links.len(),
                            summary.duplicate_index_slugs.len(),
                            summary.cold_notes.len(),
                            summary.stale_worktrees_found,
                        )];
                        for detail in [
                            preview("Orphan notes", &summary.orphan_notes),
                            preview("Dead index links", &summary.dead_index_links),
                            preview("Duplicate index slugs", &summary.duplicate_index_slugs),
                            preview("Cold notes (>=30d, 0 opens)", &summary.cold_notes),
                        ]
                        .into_iter()
                        .flatten()
                        {
                            lines.push(detail);
                        }
                        lines.join("\n")
                    },
                    cx,
                );
                true
            }
            "timelapse" => {
                let repo_root = crate::vcs::repo_root_of(&self.path).to_path_buf();
                self.spawn_background_command_notice(
                    move || {
                        let mut cmd = hadron_lattice::wsl::git_command(&repo_root);
                        cmd.args([
                            "log",
                            "-n",
                            "5",
                            "--numstat",
                            "--pretty=format:HADRON_COMMIT%x09%h%x09%an%x09%s",
                        ]);
                        let out = hadron_forge::exec::run_bounded(
                            cmd,
                            std::time::Duration::from_secs(15),
                            "git log timelapse",
                        );
                        let frames = match out {
                            Ok(res) if !res.timed_out && res.success() => {
                                let stdout = hadron_lattice::wsl::strip_wsl_noise(
                                    &String::from_utf8_lossy(&res.stdout),
                                );
                                let entries = parse_timelapse_git_log(&stdout);
                                let author_slices: Vec<[&str; 1]> =
                                    entries.iter().map(|(_, _, _, author)| [author.as_str()]).collect();
                                let commit_refs: Vec<(&str, &str, usize, &[&str])> = entries
                                    .iter()
                                    .zip(author_slices.iter())
                                    .map(|((h, s, n, _), authors)| {
                                        (h.as_str(), s.as_str(), *n, authors.as_slice())
                                    })
                                    .collect();
                                hadron_forge::timelapse::TimelapseGenerator::generate_frames(&commit_refs)
                            }
                            _ => Vec::new(),
                        };

                        if frames.is_empty() {
                            "Feature Time-Lapse: No recent git commits found to generate architectural replay.".to_string()
                        } else {
                            hadron_forge::timelapse::TimelapseGenerator::render_markdown_timeline(&frames)
                        }
                    },
                    cx,
                );
                true
            }
            "radar" => {
                let (target, _) = crate::text::split_target(args);
                let default_quark = super::default_roster_quark_id(&self.view.roster);

                let quark_id = if let Some(target) = target {
                    let cleaned = target.trim_start_matches('@');
                    Some(
                        self.view
                            .roster
                            .iter()
                            .find(|r| {
                                r.id.eq_ignore_ascii_case(cleaned)
                                    || self.resolve_identity(&r.id).name.eq_ignore_ascii_case(cleaned)
                            })
                            .map(|r| r.id.clone())
                            .unwrap_or_else(|| cleaned.to_string()),
                    )
                } else if let Some(sel_ix) = self.selected_quark_ix {
                    self.view
                        .roster
                        .get(sel_ix)
                        .map(|r| r.id.clone())
                        .or(default_quark)
                } else {
                    default_quark
                };

                let Some(quark_id) = quark_id else {
                    self.post_chat_message(
                        Actor::Gluon,
                        "Intent Drift Radar: no quark seated in the roster.".to_string(),
                        cx,
                    );
                    return true;
                };

                let repo_root = crate::vcs::repo_root_of(&self.path).to_path_buf();
                let last_prompt = self
                    .view
                    .messages
                    .iter()
                    .rev()
                    .find_map(|m| {
                        if m.from.eq_ignore_ascii_case("human") {
                            Some(m.body.clone())
                        } else {
                            None
                        }
                    })
                    .unwrap_or_else(|| "Default workspace intent".to_string());

                self.spawn_background_command_notice(
                    move || {
                        let check_path = match resolve_radar_check_path(&repo_root, &quark_id) {
                            Ok(path) => path,
                            Err(err) => {
                                return format!("**Intent Drift Radar**: {err}");
                            }
                        };

                        let base = hadron_gluon::worktree::default_branch(&repo_root);
                        let diff_output = match collect_drift_diff_for_radar(&check_path, &base) {
                            Ok(diff) => diff,
                            Err(err) => {
                                return format!("**Intent Drift Radar (@{quark_id})**: {err}");
                            }
                        };

                        let report = hadron_gatekeeper::intent_radar::IntentDriftRadar::evaluate(&last_prompt, &diff_output);
                        let pct = (report.score * 100.0).round() as u32;
                        let status_icon = if report.drift_detected { "⚠️ DRIFT DETECTED" } else { "✅ ALIGNED" };
                        format!(
                            "**Intent Drift Radar (@{})**: {} (Alignment: {}%)\n- **Matched Keywords**: {}\n- **Prompt Keywords**: {}",
                            quark_id,
                            status_icon,
                            pct,
                            if report.matched_keywords.is_empty() { "none".to_string() } else { report.matched_keywords.join(", ") },
                            report.prompt_keywords.join(", ")
                        )
                    },
                    cx,
                );
                true
            }
            "baseline" => {
                let repo_root = crate::vcs::repo_root_of(&self.path).to_path_buf();
                let team = self.team.clone();
                self.spawn_background_command_notice(
                    move || {
                        let outcome = run_baseline_tests(&repo_root, &team);
                        format_baseline_outcome(outcome)
                    },
                    cx,
                );
                true
            }
            "scout" => {
                let repo_root = crate::vcs::repo_root_of(&self.path).to_path_buf();
                let query = if args.trim().is_empty() {
                    "inspect codebase structure".to_string()
                } else {
                    args.trim().to_string()
                };
                self.spawn_background_command_notice(
                    move || {
                        let invocation = hadron_gluon::scout::ScoutInvocation::new(&query);
                        match block_on_shared_tokio(hadron_gluon::scout::spawn_ephemeral_scout(
                            &repo_root,
                            &invocation,
                        )) {
                            Ok(Ok(res)) => format!(
                                "Ephemeral Scout Results: {}\nFindings:\n{}",
                                res.summary,
                                res.findings.join("\n")
                            ),
                            Ok(Err(e)) => format!("Ephemeral Scout failed: {e}"),
                            Err(e) => format!("Ephemeral Scout runtime error: {e}"),
                        }
                    },
                    cx,
                );
                true
            }
            cmd if resolve_skill_command_trigger(cmd, self.skill_corpus(), &self.cached_skill_ids)
                .is_some() =>
            {
                let Some((skill_id, trigger)) =
                    resolve_skill_command_trigger(cmd, self.skill_corpus(), &self.cached_skill_ids)
                else {
                    return false;
                };

                let (target, task) = if cmd == "team-brainstorm" || cmd == "team-debate" {
                    (hadron_gluon::router::TEAM_ALIAS, args.trim())
                } else {
                    let (named, task) = crate::text::split_target(args);
                    (named.unwrap_or(hadron_gluon::router::ORCHESTRATOR_ALIAS), task)
                };
                // The human's own words after the skill's trigger, with the skill id
                // stamped as data so the engine selects it deterministically.
                let body = crate::text::skill_command_body(&trigger, target, task);
                self.post_skill_command_message(&skill_id, body, cx);
                true
            }
            // Renders the nucleus file verbatim rather than a table built here.
            // The definitions have one home; a copy in `text.rs` would be a second
            // source that drifts the first time someone edits only one of them.
            "vocabulary" => {
                let path = self
                    .path
                    .parent()
                    .unwrap_or(std::path::Path::new(".hadron"))
                    .join("nucleus")
                    .join("vocabulary.md");
                self.spawn_background_command_notice(
                    move || match std::fs::read_to_string(&path) {
                        Ok(text) => text,
                        // Say which file is missing. "no vocabulary" with no path is
                        // indistinguishable from a broken command.
                        Err(e) => format!("No vocabulary at `{}` — {e}", path.display()),
                    },
                    cx,
                );
                true
            }
            "skills" => {
                let corpus = self.skill_corpus();
                let rows: Vec<(&str, Option<&str>, Option<&str>)> = corpus
                    .iter()
                    .map(|s| {
                        (
                            s.id.as_str(),
                            s.description.as_deref(),
                            // The canonical trigger is the first one, and that
                            // rule lives in the engine — not restated here.
                            s.triggers.first().map(String::as_str),
                        )
                    })
                    .collect();
                self.post_chat_message(Actor::Gluon, crate::text::skills_body(&rows), cx);
                true
            }
            "settle" | "adr" => {
                let verdict = args.trim();
                if verdict.is_empty() {
                    self.post_chat_message(
                        Actor::Gluon,
                        "Usage: `/settle <verdict>` (e.g. `/settle Adopt SQLite for metadata`). This records an Architectural Decision Record (ADR) in `.hadron/docs/adr/` and settles the debate.".to_string(),
                        cx,
                    );
                } else {
                    let today = chrono::Local::now().format("%Y-%m-%d").to_string();
                    let verdict_owned = verdict.to_string();
                    let repo_root = crate::vcs::repo_root_of(&self.path).to_path_buf();
                    cx.spawn(async move |this, cx| {
                        let (actor, msg) = cx
                            .background_executor()
                            .spawn(async move {
                                write_settle_adr(&repo_root, &today, &verdict_owned)
                            })
                            .await;
                        let _ = this.update(cx, |chamber, cx| {
                            chamber.post_chat_message(actor, msg, cx);
                        });
                    })
                    .detach();
                }
                true
            }
            // Park an expensive seat without unseating it: the seat, its config and its
            // resident session survive, the daemon just refuses to excite it (and says
            // so when a mention reaches it). Same flip the roster context menu does —
            // `toggle_quark_enabled` — reached by name from the chat box.
            "toggle" => {
                let target = args.trim();
                let Some(row) = super::mentions::seat_by_mention(&self.view.roster, target) else {
                    eprintln!(
                        "chamber: `/toggle` needs a quark (e.g. `/toggle @Quark`); no roster seat matches {target:?}"
                    );
                    self.post_chat_message(
                        Actor::Gluon,
                        format!("Usage: `/toggle @Quark` (no roster seat matches `{target}`)."),
                        cx,
                    );
                    return true;
                };
                let (id, was_adopted, was_enabled) = (row.id.clone(), row.adopted, row.enabled);
                self.toggle_quark_enabled(&id, cx);
                let state_desc = if !was_adopted {
                    "adopted and enabled"
                } else if was_enabled {
                    "disabled — it will not take a turn"
                } else {
                    "enabled"
                };
                eprintln!("chamber: {id} is now {state_desc}");
                self.post_chat_message(Actor::Gluon, format!("Seat `{id}` is now {state_desc}."), cx);
                cx.notify();
                true
            }
            "bench" => {
                let parsed = match crate::text::parse_bench_args(args) {
                    Ok(parsed) => parsed,
                    Err(usage) => {
                        self.post_chat_message(Actor::Gluon, usage, cx);
                        return true;
                    }
                };
                let Some(row) = super::mentions::seat_by_mention(&self.view.roster, &parsed.target) else {
                    self.post_chat_message(
                        Actor::Gluon,
                        format!(
                            "Usage: `/bench @Quark [duration] [reason]` (no roster seat matches `{}`).",
                            parsed.target
                        ),
                        cx,
                    );
                    return true;
                };
                let now = chrono::Utc::now();
                let until = match hadron_lattice::quota::parse_cooldown_duration(
                    &parsed.duration_spec,
                    now,
                ) {
                    Ok(until) => until,
                    Err(err) => {
                        self.post_chat_message(
                            Actor::Gluon,
                            format!(
                                "Invalid `/bench` duration `{}`: {err}. Use `<N>m|h|d|w` or a future RFC3339 timestamp.",
                                parsed.duration_spec
                            ),
                            cx,
                        );
                        return true;
                    }
                };
                let quota_dir = hadron_lattice::quota::quota_dir(&self.path);
                let id = row.id.clone();
                let display_name = row.display_name.clone().unwrap_or_else(|| row.id.clone());
                let reason = parsed.reason;
                self.spawn_background_command_notice(
                    move || {
                        let qid = QuarkId::new(&id);
                        match hadron_lattice::quota::set_cooldown(
                            &quota_dir,
                            &qid,
                            until,
                            reason.clone(),
                        ) {
                            Ok(()) => {
                                let remaining = crate::text::format_cooldown_remaining(
                                    until,
                                    chrono::Utc::now(),
                                );
                                let until_str = until.format("%Y-%m-%d %H:%M UTC");
                                if reason.is_empty() {
                                    format!(
                                        "Benched **{display_name}** (`{id}`) for {remaining} (until {until_str}). Run `/unbench @{id}` to clear early."
                                    )
                                } else {
                                    format!(
                                        "Benched **{display_name}** (`{id}`) for {remaining} (until {until_str}) — {reason}. Run `/unbench @{id}` to clear early."
                                    )
                                }
                            }
                            Err(err) => format!("Failed to bench `{id}`: {err}"),
                        }
                    },
                    cx,
                );
                true
            }
            "unbench" => {
                let target = args.trim();
                if target.is_empty() {
                    self.post_chat_message(
                        Actor::Gluon,
                        "Usage: `/unbench @Quark` (clears an active cooldown/bench).".to_string(),
                        cx,
                    );
                    return true;
                }
                let Some(row) = super::mentions::seat_by_mention(&self.view.roster, target) else {
                    self.post_chat_message(
                        Actor::Gluon,
                        format!("Usage: `/unbench @Quark` (no roster seat matches `{target}`)."),
                        cx,
                    );
                    return true;
                };
                let quota_dir = hadron_lattice::quota::quota_dir(&self.path);
                let id = row.id.clone();
                let display_name = row.display_name.clone().unwrap_or_else(|| row.id.clone());
                self.spawn_background_command_notice(
                    move || {
                        let qid = QuarkId::new(&id);
                        match hadron_lattice::quota::clear_cooldown(&quota_dir, &qid) {
                            Ok(true) => {
                                format!("Unbenched **{display_name}** (`{id}`); cooldown cleared.")
                            }
                            Ok(false) => {
                                format!("**{display_name}** (`{id}`) had no active cooldown.")
                            }
                            Err(err) => format!("Failed to unbench `{id}`: {err}"),
                        }
                    },
                    cx,
                );
                true
            }
            // Name the current (live) session. Appended to the live field, not a
            // sidecar — because `/clear` archives by copying the live field before
            // truncating it, this rides into the archive for free.
            "rename" => {
                let name = args.trim();
                if name.is_empty() {
                    eprintln!("chamber: `/rename` needs a name (e.g. `/rename bugfix-router`)");
                    self.post_chat_message(
                        Actor::Gluon,
                        "Usage: `/rename <session-name>` (e.g. `/rename bugfix-router`)".to_string(),
                        cx,
                    );
                    return true;
                }
                let ev = Event::new(Actor::Human, None, Kind::SessionName { name: name.to_string() });
                self.append_and_reload(ev, cx);
                true
            }
            // `/clear` run backwards: archive the current live field, then reopen the
            // chosen session as the new live one (not a read-only viewer — new
            // messages append to it, same as any other live session).
            "resume" => {
                let target = args.trim();
                if target.is_empty() {
                    eprintln!("chamber: `/resume` needs a session name or id (e.g. `/resume bugfix-router`)");
                    self.post_chat_message(
                        Actor::Gluon,
                        "Usage: `/resume <session-name-or-id>` (run `/sessions` to list archived sessions)".to_string(),
                        cx,
                    );
                    return true;
                }
                if crate::model::any_quark_mid_turn(&self.view.roster) {
                    eprintln!(
                        "chamber: `/resume` refused — a quark is mid-turn; wait for it to finish first"
                    );
                    self.post_chat_message(
                        Actor::Gluon,
                        "`/resume` refused — a quark is currently mid-turn; wait for it to finish first.".to_string(),
                        cx,
                    );
                    return true;
                }
                let field_path = self.path.clone();
                let sessions_dir = self.sessions_dir();
                let roster = self.view.roster.clone();
                let target_owned = target.to_string();
                let archive_id = chrono::Local::now().format("%Y%m%d_%H%M%S").to_string();

                let (done_tx, done_rx) =
                    std::sync::mpsc::channel::<Result<ResumeOutcome, String>>();
                let enqueue_field_path = field_path.clone();
                self.field_write_queue.enqueue(cx, move || {
                    let result = resume_archived_session(
                        &enqueue_field_path,
                        &sessions_dir,
                        &target_owned,
                        &roster,
                        &archive_id,
                    );
                    if result.is_ok() {
                        crate::rpc_client::notify_daemon_wake(&enqueue_field_path);
                    }
                    let _ = done_tx.send(result);
                });

                cx.spawn(async move |this, cx| {
                    let result = cx
                        .background_executor()
                        .spawn(async move {
                            done_rx.recv().unwrap_or_else(|_| {
                                Err("Failed to resume session: write queue closed".to_string())
                            })
                        })
                        .await;
                    let _ = this.update(cx, |chamber, cx| match result {
                        Ok(outcome) => {
                            if chamber.path == field_path {
                                chamber.sync_view(&outcome.resumed_events);
                                // `/resume` is a KNOWN wholesale swap — same reasoning as `/clear` above,
                                // force the unconditional resync rather than trust the append heuristic.
                                chamber.resync_lists_to_projection();
                                chamber.reload_archives_in_background(cx);
                                if let Some(warning) = outcome.warning {
                                    chamber.post_chat_message(Actor::Gluon, warning, cx);
                                }
                                cx.notify();
                            }
                        }
                        Err(err) => {
                            chamber.post_chat_message(Actor::Gluon, err, cx);
                        }
                    });
                })
                .detach();
                true
            }
            "reboot" | "stop" | "kill" => {
                let target = args.trim().trim_start_matches('@');
                if target.is_empty() {
                    eprintln!("chamber: `/{cmd}` requires a target (e.g. `/{cmd} @Quark` or `/{cmd} all`)");
                    self.post_chat_message(
                        Actor::Gluon,
                        format!("Usage: `/{cmd} @Quark` or `/{cmd} all`"),
                        cx,
                    );
                    return true;
                }
                
                let reboots = if target.eq_ignore_ascii_case("all") {
                    crate::model::post_clear_reboots(&self.view.roster)
                } else {
                    // One resolution, shared with `/toggle` (`seat_by_mention`): the old
                    // `.any()`-then-`.find()`-then-`.unwrap()` pair here restated the same
                    // match twice and could only stay correct by accident.
                    match super::mentions::seat_by_mention(&self.view.roster, target) {
                        Some(row) => {
                            vec![Event::new(Actor::Human, Some(QuarkId::new(&row.id)), Kind::Reboot)]
                        }
                        None => {
                            eprintln!("chamber: `/{cmd}` target not found: {target}");
                            self.post_chat_message(
                                Actor::Gluon,
                                format!("chamber: `/{cmd}` target not found: `{target}`"),
                                cx,
                            );
                            vec![]
                        }
                    }
                };

                self.append_events_and_reload(reboots, cx);
                true
            }
            // Re-reads the field rather than asking the daemon directly — the
            // chamber has no live channel into engine state, only the field it
            // both read and just posted the gate's own notice into. See
            // `text::gate_status_body`.
            "gate-status" => {
                let body = crate::text::gate_status_body(
                    &self.events,
                    chrono::Utc::now(),
                    hadron_gluon::merge::GATE_TEST_DEADLINE,
                );
                self.post_chat_message(Actor::Gluon, body, cx);
                true
            }
            // Discard a quark's pending assignment branch instead of waiting minutes
            // for the merge gate. Archive-tags it first (so nothing is ever truly
            // lost), then `git branch -d` — refusing an unmerged branch exactly as
            // `-d` always does. `confirm` is the human's explicit in-chat
            // authorisation the `Branch Deletion Uses -d` invariant asks for before
            // a retry escalates to `-D`. See `vcs::abandon_branch`.
            "abandon" => {
                let (target, rest) = crate::text::split_target(args);
                let confirm = rest.trim().eq_ignore_ascii_case("confirm");
                let Some(target) = target else {
                    eprintln!(
                        "chamber: `/abandon` needs a quark (e.g. `/abandon @Quark`, then \
                         `/abandon @Quark confirm` to force)"
                    );
                    self.post_chat_message(
                        Actor::Gluon,
                        "Usage: `/abandon @Quark` (or `/abandon @Quark confirm` to force-discard unmerged commits)".to_string(),
                        cx,
                    );
                    return true;
                };
                let Some(row) = super::mentions::seat_by_mention(&self.view.roster, target) else {
                    eprintln!("chamber: `/abandon` target not found: {target}");
                    self.post_chat_message(
                        Actor::Gluon,
                        format!("chamber: `/abandon` target not found: `{target}`"),
                        cx,
                    );
                    return true;
                };
                let quark_id = row.id.clone();
                let repo_root = crate::vcs::repo_root_of(&self.path).to_path_buf();
                let wt_path = hadron_gluon::worktree::trees_dir(&repo_root).join(&quark_id);
                self.spawn_background_command_notice(
                    move || {
                        if !wt_path.exists() {
                            return format!("`{quark_id}` has no worktree — nothing to abandon.");
                        }
                        let base = hadron_gluon::worktree::default_branch(&repo_root);
                        match crate::vcs::quark_branch_to_abandon(&repo_root, &wt_path, &quark_id) {
                            Err(msg) => msg,
                            Ok(branch) if branch == base => {
                                format!("`{quark_id}` is sitting on `{base}` itself — refusing to touch the default branch.")
                            }
                            Ok(branch) => crate::vcs::abandon_branch(&repo_root, &wt_path, &branch, confirm),
                        }
                    },
                    cx,
                );
                true
            }
            "preview-rebase" => {
                let (target, _) = crate::text::split_target(args);
                let Some(target) = target else {
                    self.post_chat_message(
                        Actor::Gluon,
                        "Usage: `/preview-rebase @Quark`".to_string(),
                        cx,
                    );
                    return true;
                };
                let Some(row) = super::mentions::seat_by_mention(&self.view.roster, target) else {
                    self.post_chat_message(
                        Actor::Gluon,
                        format!("chamber: `/preview-rebase` target not found: {target}"),
                        cx,
                    );
                    return true;
                };

                let quark_id = row.id.clone();
                let repo_root = crate::vcs::repo_root_of(&self.path).to_path_buf();
                let wt_path = hadron_gluon::worktree::trees_dir(&repo_root).join(&quark_id);

                self.spawn_background_command_notice(
                    move || {
                        if !wt_path.exists() {
                            return format!("`{quark_id}` has no worktree at {}", wt_path.display());
                        }
                        let base = hadron_gluon::worktree::default_branch(&repo_root);
                        let preview = hadron_gluon::merge::preview_rebase(&wt_path, &base);

                        match preview {
                            hadron_gluon::merge::RebasePreview::AlreadyUpToDate => {
                                format!("**Preview Rebase (@{})**: Branch is already up-to-date with `{}` (zero commits behind).", quark_id, base)
                            }
                            hadron_gluon::merge::RebasePreview::Clean { commits_ahead, commits_behind } => {
                                format!("**Preview Rebase (@{})**: Clean rebase onto `{}`! ({} commits ahead, {} commits behind, 0 conflicts)", quark_id, base, commits_ahead, commits_behind)
                            }
                            hadron_gluon::merge::RebasePreview::Conflicts { conflicting_files, .. } => {
                                format!("**Preview Rebase (@{})**: Conflicts detected when rebasing onto `{}`:\n{}", quark_id, base, conflicting_files.iter().map(|f| format!("- `{f}`")).collect::<Vec<_>>().join("\n"))
                            }
                        }
                    },
                    cx,
                );
                true
            }
            "approve" | "deny" => {
                let target = args.trim().trim_start_matches('@');
                let parts: Vec<&str> = target.split_whitespace().collect();
                if parts.is_empty() {
                    let msg = format!("Usage: `/{cmd} @worker`{}", if cmd == "approve" { " or `/approve @worker remember`" } else { "" });
                    eprintln!("chamber: `/approve` or `/deny` requires a worker target");
                    self.post_chat_message(Actor::Gluon, msg, cx);
                    return true;
                }
                let worker_name = parts[0];
                let remember = parts.get(1).map(|s| s.eq_ignore_ascii_case("remember")).unwrap_or(false);
                let approved = cmd == "approve";
                
                let real_id = super::mentions::seat_by_mention(&self.view.roster, worker_name)
                    .map(|r| r.id.clone());
                
                if let Some(worker_id) = real_id {
                    let ev = Event::new(
                        Actor::Human,
                        Some(QuarkId::new(worker_id)),
                        Kind::PermissionGrant { approved, remember },
                    );
                    self.append_and_reload(ev, cx);
                } else {
                    eprintln!("chamber: target worker not found on roster: {worker_name}");
                    self.post_chat_message(
                        Actor::Gluon,
                        format!("chamber: `/{cmd}` target worker not found on roster: `{worker_name}`"),
                        cx,
                    );
                }
                true
            }
            "limit" => {
                let parts: Vec<&str> = args.trim().split_whitespace().collect();
                if parts.is_empty() {
                    eprintln!("chamber: `/limit` usage: `/limit @target 1000000` or `/limit 1000000`");
                    self.post_chat_message(
                        Actor::Gluon,
                        "Usage: `/limit @Quark <tokens>` or `/limit <max_exchanges>`".to_string(),
                        cx,
                    );
                    return true;
                }
                let (target_str, val_str) = if parts.len() == 1 {
                    (None, parts[0])
                } else {
                    (Some(parts[0].trim_start_matches('@')), parts[1])
                };
                let limit_val: u32 = match val_str.parse() {
                    Ok(n) => n,
                    Err(_) => {
                        eprintln!("chamber: invalid limit number: {val_str}");
                        self.post_chat_message(
                            Actor::Gluon,
                            format!("Invalid limit number `{val_str}`. Usage: `/limit @Quark 1000000`"),
                            cx,
                        );
                        return true;
                    }
                };

                if let Some(t) = target_str {
                    let Some(real_id) = super::mentions::seat_by_mention(&self.view.roster, t)
                        .map(|r| r.id.clone())
                    else {
                        eprintln!("chamber: `/limit` target quark not found: {t}");
                        self.post_chat_message(
                            Actor::Gluon,
                            format!("chamber: `/limit` target quark not found: `{t}`"),
                            cx,
                        );
                        return true;
                    };
                    let qid = QuarkId::new(&real_id);
                    let resolved = resolve_team(&self.team, &self.global);
                    if let Some(base) = resolved.get(&qid) {
                        let mut desired = base.clone();
                        desired.energy_limit = Some(limit_val);
                        self.update_seat_config(&qid, &desired, cx);
                    }
                    self.post_chat_message(
                        Actor::Gluon,
                        format!("Energy token limit for `{real_id}` set to `{limit_val}`."),
                        cx,
                    );
                } else {
                    self.team.max_exchanges = Some(limit_val as usize);
                    self.save_repo_team(cx);
                    self.post_chat_message(
                        Actor::Gluon,
                        format!("Team max exchanges limit set to `{limit_val}`."),
                        cx,
                    );
                }
                true
            }
            "reset-energy" => {
                let target = args.trim().trim_start_matches('@');
                let hadron_dir = match self.path.parent() {
                    Some(p) => p.to_path_buf(),
                    None => std::path::PathBuf::from(".hadron"),
                };
                let ledger_path = hadron_lattice::ledger::resolve_sqlite_db_path(&hadron_dir.join("ledger.db"));
                let (reset_label, target_quark_id) = if target.is_empty() || target.eq_ignore_ascii_case("all") {
                    ("all seats".to_string(), None)
                } else {
                    let real_id = super::mentions::seat_by_mention(&self.view.roster, target)
                        .map(|r| r.id.clone())
                        .unwrap_or_else(|| target.to_string());
                    (format!("`{real_id}`"), Some(real_id))
                };
                self.spawn_background_command_notice(
                    move || {
                        reset_energy_ledger(&ledger_path, target_quark_id.as_deref(), &reset_label)
                            .unwrap_or_else(|e| e)
                    },
                    cx,
                );
                true
            }
            // The human has already typed the full lesson — nothing left to interpret,
            // so this writes straight to disk rather than spending a billable turn on
            // it (same reasoning as `/clear`, above). Repo-scoped by default; only the
            // explicit `-global` suffix writes to `~/.hadron` instead of this repo's
            // `.hadron` — never the other way around, per the spec's security boundary.
            "learn" | "learn-global" | "learn-std-model" | "learn-std-model-global" => {
                let text = args.trim();
                if text.is_empty() {
                    eprintln!("chamber: `/{cmd}` needs text (e.g. `/{cmd} always run cargo fmt first`)");
                    self.post_chat_message(
                        Actor::Gluon,
                        format!("Usage: `/{cmd} <lesson text>` (e.g. `/{cmd} always run cargo fmt first`)"),
                        cx,
                    );
                    return true;
                }
                let hadron_dir = if cmd.ends_with("global") {
                    hadron_lattice::user_hadron_dir()
                } else {
                    self.path.parent().map(std::path::Path::to_path_buf)
                };
                let Some(hadron_dir) = hadron_dir else {
                    eprintln!("chamber: `/{cmd}` failed — could not resolve a target directory");
                    self.post_chat_message(
                        Actor::Gluon,
                        format!("`/{cmd}` failed — could not resolve target nucleus directory."),
                        cx,
                    );
                    return true;
                };
                let cmd_owned = cmd.to_string();
                let text_owned = text.to_string();
                let budget_bytes = hadron_gluon::nucleus_status::resolve_budget_bytes(&self.team);
                self.spawn_background_command_notice(
                    move || {
                        learn_into_nucleus(&hadron_dir, &cmd_owned, &text_owned, budget_bytes)
                            .unwrap_or_else(|e| e)
                    },
                    cx,
                );
                true
            }
            "status" => {
                let repo_root = crate::vcs::repo_root_of(&self.path).to_path_buf();
                let target = if args.trim().is_empty() {
                    None
                } else {
                    Some(args.trim().to_string())
                };
                let roster = self.view.roster.clone();
                let global_mode = self.view.global_mode;
                self.spawn_background_command_notice(
                    move || {
                        crate::text::status_body(
                            &roster,
                            global_mode,
                            target.as_deref(),
                            &repo_root,
                        )
                    },
                    cx,
                );
                true
            }
            "mode" => {
                let Some((mode, seat_target)) = crate::text::parse_mode_arg(args) else {
                    eprintln!("chamber: `/mode` usage: `/mode <ask|write|auto|bypass> [@seat]`");
                    self.post_chat_message(
                        Actor::Gluon,
                        format!(
                            "Current global mode: `{:?}`.\nUsage: `/mode <ask|write|auto|bypass> [@seat]`",
                            self.view.global_mode
                        ),
                        cx,
                    );
                    return true;
                };
                if let Some(target) = seat_target {
                    let target_id = super::mentions::seat_by_mention(&self.view.roster, target).map(|r| r.id.clone());
                    if let Some(id) = target_id {
                        self.set_quark_mode(&id, mode, cx);
                    } else {
                        eprintln!("chamber: `/mode` target quark not found: {target}");
                        self.post_chat_message(
                            Actor::Gluon,
                            format!("chamber: `/mode` target quark not found: `{target}`"),
                            cx,
                        );
                    }
                } else {
                    self.append_and_reload(
                        Event::new(Actor::Human, None, Kind::ModeSet { mode }),
                        cx,
                    );
                }
                true
            }
            "whoami" => {
                let repo_root = crate::vcs::repo_root_of(&self.path).to_path_buf();
                let body = crate::text::whoami_body(&self.view.roster, &repo_root, &self.path);
                self.post_chat_message(Actor::Gluon, body, cx);
                true
            }
            "theme" => {
                let current = self.prefs.theme_preset.unwrap_or_default();
                let active_custom = self.prefs.custom_theme.clone();
                let trimmed = args.trim();
                if trimmed.is_empty() {
                    self.spawn_background_command_notice(
                        move || {
                            let custom_themes = theme::load_custom_themes();
                            crate::text::theme_body_with_custom_themes(
                                "",
                                current,
                                active_custom.as_ref().map(|c| (c.id.as_str(), c.name.as_str())),
                                &custom_themes,
                            )
                        },
                        cx,
                    );
                } else if let Some(preset) = crate::config::ThemePreset::from_str(trimmed) {
                    self.prefs.theme_preset = Some(preset);
                    self.prefs.custom_theme = None;
                    Self::apply_theme_and_typography(cx, &self.prefs);
                    self.save_prefs_in_background(cx);
                    self.show_toast(
                        toasts::ToastKind::Success,
                        format!("Theme set to {}", preset.label()),
                        Some(3),
                        cx,
                    );
                    cx.refresh_windows();
                    cx.notify();
                    let body = crate::text::theme_body_with_custom_themes(trimmed, preset, None, &[]);
                    self.post_chat_message(Actor::Gluon, body, cx);
                } else {
                    let trimmed_owned = trimmed.to_string();
                    cx.spawn(async move |this, cx| {
                        let query = trimmed_owned.clone();
                        let (matched, custom_themes) = cx
                            .background_executor()
                            .spawn(async move {
                                let all = theme::load_custom_themes();
                                let matched = all
                                    .iter()
                                    .find(|t| {
                                        t.id.eq_ignore_ascii_case(&query)
                                            || t.name.eq_ignore_ascii_case(&query)
                                    })
                                    .cloned();
                                (matched, all)
                            })
                            .await;
                        let _ = this.update(cx, |chamber, cx| {
                            if let Some(custom) = matched {
                                let name = custom.name.clone();
                                chamber.prefs.custom_theme = Some(custom);
                                chamber.prefs.theme_preset = None;
                                Self::apply_theme_and_typography(cx, &chamber.prefs);
                                chamber.save_prefs_in_background(cx);
                                chamber.show_toast(
                                    toasts::ToastKind::Success,
                                    format!("Custom theme set to {name}"),
                                    Some(3),
                                    cx,
                                );
                                cx.refresh_windows();
                                cx.notify();
                                let body = format!("Theme set to custom **{name}**.");
                                chamber.post_chat_message(Actor::Gluon, body, cx);
                            } else {
                                let body = crate::text::theme_body_with_custom_themes(
                                    &trimmed_owned,
                                    current,
                                    chamber
                                        .prefs
                                        .custom_theme
                                        .as_ref()
                                        .map(|c| (c.id.as_str(), c.name.as_str())),
                                    &custom_themes,
                                );
                                chamber.post_chat_message(Actor::Gluon, body, cx);
                            }
                        });
                    })
                    .detach();
                }
                true
            }
            "stats" => {
                self.chat_tab = ChatTab::Stats;
                cx.notify();
                true
            }
            "eval" => {
                let parsed = match parse_eval_args(args) {
                    Ok(parsed) => parsed,
                    Err(usage) => {
                        self.post_chat_message(Actor::Gluon, usage, cx);
                        return true;
                    }
                };
                let events = self.events.clone();
                let field_path = self.path.clone();
                let resolved_team = resolve_team(&self.team, &self.global);
                let repo_root = crate::vcs::repo_root_of(&self.path).to_path_buf();
                self.spawn_background_command_notice(
                    move || {
                        let report_res = match parsed {
                            EvalCommandArgs::Current => {
                                let skills = resolve_skill_corpus_for_field(&field_path);
                                let roster = roster_cards_from_team(&resolved_team);
                                Ok(hadron_gluon::eval::evaluate_field_events(
                                    &events, &roster, &skills,
                                ))
                            }
                            EvalCommandArgs::Recent(recent_n) => {
                                hadron_gluon::eval::evaluate_field_with_recent(
                                    &field_path,
                                    None,
                                    recent_n,
                                )
                            }
                        };
                        match report_res {
                            Ok(report) => {
                                let dream = hadron_lattice::dream::load_dream_summary(
                                    &repo_root.join(".hadron").join("nucleus"),
                                )
                                .ok()
                                .flatten();
                                let scope_note = match parsed {
                                    EvalCommandArgs::Current => None,
                                    EvalCommandArgs::Recent(n) => Some(n),
                                };
                                format_eval_command_summary_with_scope(
                                    &report,
                                    dream.as_ref(),
                                    scope_note,
                                )
                            }
                            Err(err) => {
                                format!("Failed to evaluate field trajectory: {err}")
                            }
                        }
                    },
                    cx,
                );
                true
            }
            "team" => {
                let trimmed = args.trim();
                if trimmed.is_empty() {
                    let body = crate::text::team_body(&self.view.roster);
                    self.post_chat_message(Actor::Gluon, body, cx);
                } else {
                    let msg = format!("@{} {trimmed}", hadron_gluon::router::TEAM_ALIAS);
                    self.post_chat_message(Actor::Human, msg, cx);
                }
                true
            }
            "nucleus" => {
                let repo_root = crate::vcs::repo_root_of(&self.path).to_path_buf();
                let trimmed = args.trim().to_string();
                let budget_bytes = hadron_gluon::nucleus_status::resolve_budget_bytes(&self.team);
                self.spawn_background_command_notice(
                    move || {
                        if trimmed == "sync" {
                            let local_notes_dir =
                                repo_root.join(".hadron").join("nucleus").join("notes");
                            let Some(global_notes_dir) = hadron_lattice::user_hadron_dir()
                                .map(|h| h.join("nucleus").join("notes"))
                            else {
                                return "**Nucleus Global Sync**\n\n- **Error**: Could not resolve user hadron directory (`~/.hadron`).\n".to_string();
                            };
                            let outcome = sync_nucleus_notes(&local_notes_dir, &global_notes_dir);
                            return format_nucleus_sync_report(&outcome);
                        }
                        if let Some(query) = trimmed.strip_prefix("search ") {
                            let query = query.trim();
                            let notes_dir = repo_root.join(".hadron").join("nucleus").join("notes");
                            let terms: Vec<String> = query
                                .split(|c: char| !c.is_alphanumeric() && c != '-' && c != '_')
                                .filter(|t| t.len() >= 2)
                                .map(|t| t.to_ascii_lowercase())
                                .collect();
                            let mut scored: Vec<(f32, String, String)> = Vec::new();
                            if !terms.is_empty() {
                                if let Ok(rd) = std::fs::read_dir(&notes_dir) {
                                    for e in rd.flatten() {
                                        let path = e.path();
                                        if path.extension().and_then(|s| s.to_str()) != Some("md") {
                                            continue;
                                        }
                                        let slug = path
                                            .file_stem()
                                            .and_then(|s| s.to_str())
                                            .unwrap_or_default()
                                            .to_string();
                                        let Ok(content) = std::fs::read_to_string(&path) else {
                                            continue;
                                        };
                                        let desc = content
                                            .lines()
                                            .find_map(|l| l.trim().strip_prefix("description:"))
                                            .map(|d| d.trim().trim_matches('"').trim_matches('\'').to_string())
                                            .unwrap_or_else(|| slug.clone());
                                        let slug_l = slug.to_ascii_lowercase();
                                        let desc_l = desc.to_ascii_lowercase();
                                        let body_l = content.to_ascii_lowercase();
                                        let mut score = 0.0f32;
                                        for term in &terms {
                                            if slug_l.contains(term) {
                                                score += 3.0;
                                            }
                                            if desc_l.contains(term) {
                                                score += 2.0;
                                            }
                                            let body_hits = body_l.matches(term.as_str()).count();
                                            if body_hits > 0 {
                                                score += (body_hits.min(5) as f32) * 0.5;
                                            }
                                        }
                                        if score > 0.0 {
                                            scored.push((score, slug, desc));
                                        }
                                    }
                                }
                            }
                            scored.sort_by(|a, b| {
                                b.0.partial_cmp(&a.0)
                                    .unwrap_or(std::cmp::Ordering::Equal)
                                    .then_with(|| a.1.cmp(&b.1))
                            });
                            let mut out = format!("**Nucleus Search for `{query}`**:\n\n");
                            if scored.is_empty() {
                                out.push_str("_No matching nucleus notes found._\n");
                            } else {
                                for (score, slug, desc) in scored.into_iter().take(5) {
                                    out.push_str(&format_nucleus_search_hit(&slug, &desc, score));
                                }
                            }
                            return out;
                        }
                        if let Some(slug) = trimmed.strip_prefix("note ") {
                            let slug = slug.trim();
                            return read_nucleus_note_for_command(&repo_root, slug);
                        }
                        crate::text::nucleus_body(&repo_root, budget_bytes)
                    },
                    cx,
                );
                true
            }
            "health" => {
                let field_path = self.path.clone();
                let repo_root = crate::vcs::repo_root_of(&self.path).to_path_buf();
                self.spawn_background_command_notice(
                    move || gather_health_summary(&field_path, &repo_root),
                    cx,
                );
                true
            }
            "sessions" => {
                if !self.sessions.is_empty() {
                    let body = crate::text::sessions_body(&self.sessions);
                    self.post_chat_message(Actor::Gluon, body, cx);
                } else {
                    let sessions_dir = self.sessions_dir();
                    cx.spawn(async move |this, cx| {
                        let dir_for_bg = sessions_dir.clone();
                        let sessions = cx
                            .background_executor()
                            .spawn(async move { crate::model::list_sessions(&dir_for_bg) })
                            .await;
                        let _ = this.update(cx, |chamber, cx| {
                            if chamber.sessions.is_empty() && chamber.sessions_dir() == sessions_dir {
                                chamber.sessions = sessions.clone();
                            }
                            let body = crate::text::sessions_body(&sessions);
                            chamber.post_chat_message(Actor::Gluon, body, cx);
                        });
                    })
                    .detach();
                }
                true
            }
            "clear-history" => {
                let sessions_dir = self.sessions_dir();
                cx.spawn(async move |this, cx| {
                    let body = cx
                        .background_executor()
                        .spawn(async move {
                            match clear_archived_sessions(&sessions_dir) {
                                Ok(cleared) => format!(
                                    "Cleared {cleared} archived session(s). Token usage ledger was preserved."
                                ),
                                Err(err) => err,
                            }
                        })
                        .await;
                    let _ = this.update(cx, |chamber, cx| {
                        chamber.reload_archives_in_background(cx);
                        chamber.post_chat_message(Actor::Gluon, body, cx);
                    });
                })
                .detach();
                true
            }
            "spend" => {
                let (seat, window) = crate::text::parse_spend_arg(args);
                let resolved_seat = seat.map(|s| {
                    super::mentions::seat_by_mention(&self.view.roster, s)
                        .map(|r| r.id.clone())
                        .unwrap_or_else(|| s.to_string())
                });
                let stats = self.view.stats_for(&self.archived_messages, window, chrono::Utc::now());
                let body = crate::text::spend_body(&stats, window.label(), resolved_seat.as_deref());
                self.post_chat_message(Actor::Gluon, body, cx);
                true
            }
            "find" | "search" => {
                // Local only: narrows the Chat list in memory, posts nothing. An empty
                // query clears the filter.
                self.set_chat_filter(args, cx);
                true
            }
            "diff" => {
                let repo_root = crate::vcs::repo_root_of(&self.path).to_path_buf();
                let target = args.trim().trim_start_matches('@').to_string();
                let resolved_id = if target.is_empty() {
                    None
                } else {
                    Some(
                        super::mentions::seat_by_mention(&self.view.roster, &target)
                            .map(|r| r.id.clone())
                            .unwrap_or_else(|| target.clone()),
                    )
                };
                self.spawn_background_command_notice(
                    move || {
                        let (label, diffs) = match resolved_id {
                            None => ("working tree".to_string(), crate::vcs::working_diff(&repo_root)),
                            Some(resolved_id) => {
                                let wt_path = hadron_gluon::worktree::trees_dir(&repo_root).join(&resolved_id);
                                match hadron_gluon::worktree::current_branch(&wt_path) {
                                    Some(branch) => {
                                        let base = hadron_gluon::worktree::default_branch(&repo_root);
                                        let diffs = crate::vcs::branch_diff(&repo_root, &base, &branch);
                                        (branch, diffs)
                                    }
                                    None => {
                                        eprintln!("chamber: `/diff {target}` — no worktree/branch found for that seat");
                                        return format!("No worktree or active branch found for `{resolved_id}`.");
                                    }
                                }
                            }
                        };
                        crate::text::diff_body(&label, diffs.as_deref())
                    },
                    cx,
                );
                true
            }
            "export" => {
                let session_arg = args.trim();
                if !crate::text::is_safe_session_arg(session_arg) {
                    eprintln!("chamber: `/export {session_arg}` — session argument must not contain path separators or `..`");
                    self.post_chat_message(
                        Actor::Gluon,
                        format!("`/export {session_arg}` refused — session argument must not contain path separators or `..`."),
                        cx,
                    );
                    return true;
                }
                let current_messages = if session_arg.is_empty() {
                    Some(self.view.messages.clone())
                } else {
                    None
                };
                if let Some(ref msgs) = current_messages {
                    if msgs.iter().filter(|m| m.is_chat()).count() == 0 {
                        eprintln!("chamber: `/export {session_arg}` — no messages found for `current`");
                        self.post_chat_message(
                            Actor::Gluon,
                            "No chat messages found to export for `current`.".to_string(),
                            cx,
                        );
                        return true;
                    }
                }
                let session_arg = session_arg.to_string();
                let sessions_dir = self.sessions_dir();
                let hadron_dir = self
                    .path
                    .parent()
                    .map(std::path::Path::to_path_buf)
                    .unwrap_or_else(|| std::path::PathBuf::from(".hadron"));
                let timestamp = chrono::Utc::now().format("%Y%m%d%H%M%S").to_string();
                self.spawn_background_command_notice(
                    move || {
                        export_session_markdown(
                            &hadron_dir,
                            &sessions_dir,
                            &session_arg,
                            current_messages.as_deref(),
                            &timestamp,
                        )
                        .unwrap_or_else(|e| e)
                    },
                    cx,
                );
                true
            }
            // `load_skills` globs `*.md` from `.hadron/skills` — writing one
            // validated file there is the entire feature, no registry edit. The
            // WRITE destination is always the sanitized basename inside that
            // directory (`add_skill_filename` for the inline form,
            // `Path::file_name` for the copy form — neither can contain `/` or
            // `..`), regardless of what the human typed or what path they read
            // from, so this cannot write outside `.hadron/skills/`. The READ side
            // (an arbitrary local path in the `@path` form) is intentionally
            // unrestricted — this is the human's own chat box on their own
            // machine, reading a file they could already `cat`.
            "add-skill" => {
                let Some(source) = crate::text::parse_add_skill_args(args) else {
                    eprintln!(
                        "chamber: `/add-skill` needs `@path/to/file.md`, or a name followed by \
                         the file content on the next lines"
                    );
                    self.post_chat_message(
                        Actor::Gluon,
                        "Usage: `/add-skill @path/to/file.md` or `/add-skill <name>` followed by the skill content on the next lines.".to_string(),
                        cx,
                    );
                    return true;
                };
                let repo_root = crate::vcs::repo_root_of(&self.path).to_path_buf();
                self.spawn_background_command_notice(
                    move || add_skill_to_repo(&repo_root, source).unwrap_or_else(|e| e),
                    cx,
                );
                true
            }
            "retry" => {
                let target = args.trim().trim_start_matches('@');
                let found = if target.is_empty() {
                    crate::text::find_retryable_message(&self.view.messages, None)
                } else if let Some(row) = super::mentions::seat_by_mention(&self.view.roster, target) {
                    let mut candidates = vec![row.id.as_str()];
                    if let Some(dn) = row.display_name.as_deref() {
                        candidates.push(dn);
                    }
                    crate::text::find_retryable_message_for_targets(&self.view.messages, &candidates)
                } else {
                    crate::text::find_retryable_message(&self.view.messages, Some(target))
                };
                if let Some(body) = found {
                    self.post_chat_message(Actor::Human, body, cx);
                } else {
                    self.post_chat_message(Actor::Gluon, "No retryable message found.".to_string(), cx);
                }
                true
            }
            "doctor" => {
                let repo_root = crate::vcs::repo_root_of(&self.path).to_path_buf();
                let roster = self.view.roster.clone();
                let ui_font = self
                    .prefs
                    .ui_font_family
                    .as_deref()
                    .unwrap_or(crate::fonts::UI_FAMILY)
                    .to_string();
                let mono_font = self
                    .prefs
                    .mono_font_family
                    .as_deref()
                    .unwrap_or(crate::fonts::MONO_FAMILY)
                    .to_string();
                self.spawn_background_command_notice(
                    move || crate::text::doctor_body_with_fonts(&repo_root, &roster, &ui_font, &mono_font),
                    cx,
                );
                true
            }
            "bridge" => {
                let trimmed = args.trim();
                let is_update = trimmed.eq_ignore_ascii_case("update") || trimmed.eq_ignore_ascii_case("upgrade");
                if is_update {
                    self.post_chat_message(
                        Actor::Gluon,
                        "Starting Antigravity Python bridge dependencies upgrade…".to_string(),
                        cx,
                    );
                    cx.spawn(|this: gpui::WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                        let mut cx = cx.clone();
                        async move {
                            let result = cx
                                .background_spawn(async move {
                                    hadron_gluon::adapter::bridge::materialize_script()?;
                                    hadron_gluon::adapter::bridge::upgrade_venv()
                                })
                                .await;
                            this.update(&mut cx, |this, cx| {
                                let msg = match result {
                                    Ok(m) => {
                                        format!(
                                            "Antigravity bridge dependencies updated successfully (spec v{}):\n- {}",
                                            m.spec_version,
                                            m.installed_packages.join("\n- ")
                                        )
                                    }
                                    Err(e) => {
                                        format!("Antigravity bridge update failed: {e:#}")
                                    }
                                };
                                this.post_chat_message(Actor::Gluon, msg, cx);
                            })
                            .ok();
                        }
                    })
                    .detach();
                } else {
                    self.spawn_background_command_notice(bridge_status_report, cx);
                }
                true
            }
            "prune" => {
                let mode = match crate::vcs::parse_prune_args(args) {
                    Ok(m) => m,
                    Err(usage) => {
                        self.post_chat_message(Actor::Gluon, usage, cx);
                        return true;
                    }
                };
                let repo_root = crate::vcs::repo_root_of(&self.path).to_path_buf();
                self.spawn_background_command_notice(
                    move || crate::vcs::prune_worktrees_and_branches(&repo_root, mode),
                    cx,
                );
                true
            }
            "git-init" => {
                let repo_root = crate::vcs::repo_root_of(&self.path).to_path_buf();
                cx.spawn(async move |this, cx| {
                    let bg_repo = repo_root.clone();
                    let outcome = cx
                        .background_executor()
                        .spawn(async move {
                            match crate::vcs::init_repository(&bg_repo) {
                                Ok(msg) => {
                                    let base = hadron_gluon::worktree::default_branch(&bg_repo);
                                    let branches = crate::vcs::list_branches(&bg_repo, &base);
                                    let remote_branches =
                                        crate::vcs::list_remote_branches(&bg_repo, &base);
                                    let worktrees = crate::vcs::list_worktrees(&bg_repo);
                                    let graph = crate::vcs::commit_graph(&bg_repo);
                                    Ok((msg, base, branches, remote_branches, worktrees, graph))
                                }
                                Err(e) => Err(format!("Failed to initialize git repository: {e}")),
                            }
                        })
                        .await;
                    let _ = this.update(cx, |chamber, cx| match outcome {
                        Ok((msg, base, branches, remote_branches, worktrees, graph)) => {
                            if crate::vcs::repo_root_of(&chamber.path) == repo_root {
                                chamber.git_base_branch = base;
                                chamber.git_branches = Some(branches);
                                chamber.git_remote_branches = Some(remote_branches);
                                chamber.git_worktrees = Some(worktrees);
                                chamber.git_log_graph = graph;
                                chamber.rebuild_graph_rows();
                            }
                            chamber.post_chat_message(Actor::Gluon, msg, cx);
                        }
                        Err(err_msg) => {
                            chamber.post_chat_message(Actor::Gluon, err_msg, cx);
                        }
                    });
                })
                .detach();
                true
            }
            "git-status" => {
                let repo_root = crate::vcs::repo_root_of(&self.path).to_path_buf();
                self.spawn_background_command_notice(
                    move || {
                        let output = hadron_gluon::snapshot::git(&repo_root, &["status", "--short", "--branch"]);
                        match output {
                            Ok(out) => format!("```text\n{}\n```", out.trim()),
                            Err(e) => format!("Failed to get git status: {e}"),
                        }
                    },
                    cx,
                );
                true
            }
            "git-log" => {
                let repo_root = crate::vcs::repo_root_of(&self.path).to_path_buf();
                let count: usize = args.trim().parse().unwrap_or(5).min(50);
                self.spawn_background_command_notice(
                    move || {
                        let count_str = count.to_string();
                        let output = hadron_gluon::snapshot::git(&repo_root, &["log", "-n", &count_str, "--oneline"]);
                        match output {
                            Ok(out) => format!("### Git Log (Last {count})\n```text\n{}\n```", out.trim()),
                            Err(e) => format!("Failed to get git log: {e}"),
                        }
                    },
                    cx,
                );
                true
            }
            "push" => {
                let repo_root = crate::vcs::repo_root_of(&self.path).to_path_buf();
                let target_arg = args.trim().to_string();
                self.spawn_background_command_notice(
                    move || {
                        let git_args = if target_arg.is_empty() {
                            vec!["push", "origin", "HEAD"]
                        } else {
                            let parts: Vec<&str> = target_arg.split_whitespace().collect();
                            let mut a = vec!["push"];
                            a.extend(parts);
                            a
                        };
                        let output = hadron_gluon::snapshot::git(&repo_root, &git_args);
                        match output {
                            Ok(out) => {
                                let trimmed = out.trim();
                                if trimmed.is_empty() {
                                    "### Git Push Output\nEverything up-to-date".to_string()
                                } else {
                                    format!("### Git Push Output\n```text\n{trimmed}\n```")
                                }
                            }
                            Err(e) => format!("Git push failed: {e}"),
                        }
                    },
                    cx,
                );
                true
            }
            "pr" => {
                let repo_root = crate::vcs::repo_root_of(&self.path).to_path_buf();
                let title_arg = args.trim().to_string();
                self.spawn_background_command_notice(
                    move || {
                        let pr_args = if title_arg.is_empty() {
                            vec!["pr", "create", "--fill"]
                        } else {
                            vec!["pr", "create", "--title", title_arg.as_str(), "--fill"]
                        };
                        let mut cmd = hadron_lattice::wsl::wsl_aware_command(&repo_root, "gh");
                        cmd.args(&pr_args);
                        match hadron_forge::exec::run_bounded(
                            cmd,
                            std::time::Duration::from_secs(30),
                            "gh pr create",
                        ) {
                            Ok(out) => {
                                let stdout = hadron_lattice::wsl::strip_wsl_noise(
                                    &String::from_utf8_lossy(&out.stdout),
                                );
                                let stderr = hadron_lattice::wsl::strip_wsl_noise(
                                    &String::from_utf8_lossy(&out.stderr),
                                );
                                if out.timed_out {
                                    format!("GitHub PR creation timed out:\n```text\n{}\n```", stderr.trim())
                                } else if out.code == Some(0) {
                                    format!("### GitHub PR Created\n{}", stdout.trim())
                                } else {
                                    format!("GitHub PR creation failed:\n```text\n{}\n```", stderr.trim())
                                }
                            }
                            Err(e) => format!("Failed to execute `gh` CLI: {e}. Is `gh` installed?"),
                        }
                    },
                    cx,
                );
                true
            }
            "compact-nucleus" => {
                let repo_root = crate::vcs::repo_root_of(&self.path).to_path_buf();
                let target_arg = args.trim().to_string();
                self.spawn_background_command_notice(
                    move || crate::text::compact_nucleus_index(&repo_root, &target_arg),
                    cx,
                );
                true
            }
            "gate-cancel" => {
                let body = crate::text::gate_cancel_body(&self.events);
                self.post_chat_message(Actor::Gluon, body, cx);
                true
            }
            "revert" => {
                let repo_root = crate::vcs::repo_root_of(&self.path).to_path_buf();
                self.spawn_background_command_notice(
                    move || crate::vcs::revert_last_landed_commit(&repo_root),
                    cx,
                );
                true
            }
            "unabandon" => {
                let repo_root = crate::vcs::repo_root_of(&self.path).to_path_buf();
                let arg = args.trim().to_string();
                self.spawn_background_command_notice(
                    move || crate::vcs::unabandon_branch(&repo_root, &arg),
                    cx,
                );
                true
            }
            "review" => {
                let (named, task) = crate::text::split_target(args);
                let target = named.unwrap_or(hadron_gluon::router::ORCHESTRATOR_ALIAS);
                let body = if task.is_empty() {
                    format!("@{target} /reviewing-work please review the active branch and record verdict.")
                } else {
                    format!("@{target} /reviewing-work please review the active branch: {task}")
                };
                self.post_skill_command_message("reviewing-work", body, cx);
                true
            }
            "replay" => {
                let body = match resolve_replay_target(&self.events, args) {
                    Ok(None) => {
                        self.task_scrub = None;
                        self.right_rail_tab = RightRailTab::Mission;
                        self.mission_subtab = MissionSubtab::TimeTravel;
                        self.prefs.inspector_collapsed = false;
                        "**Time Travel**: jumped to live stream in Mission > Time Travel.".to_string()
                    }
                    Ok(Some((matched_id, ts))) => {
                        self.task_scrub = Some(ts);
                        self.right_rail_tab = RightRailTab::Mission;
                        self.mission_subtab = MissionSubtab::TimeTravel;
                        self.prefs.inspector_collapsed = false;
                        format!(
                            "**Time Travel**: scrubbed to event `{}` ({}) in Mission > Time Travel.",
                            matched_id,
                            ts.format("%Y-%m-%d %H:%M:%S UTC")
                        )
                    }
                    Err(err) => err,
                };
                self.post_chat_message(Actor::Gluon, body, cx);
                true
            }
            "fork-field" => {
                let target_event = args.trim().to_string();
                if target_event.is_empty() {
                    self.post_chat_message(
                        Actor::Gluon,
                        "Usage: `/fork-field <event_id>` to branch a new session from a historical event.".to_string(),
                        cx,
                    );
                } else {
                    let events = self.events.clone();
                    let sessions_dir = self.sessions_dir();
                    let field_path = self.path.clone();
                    cx.spawn(async move |this, cx| {
                        let target_for_msg = target_event.clone();
                        let res = cx
                            .background_executor()
                            .spawn(async move {
                                fork_field_session(&sessions_dir, &events, &target_event)
                            })
                            .await;
                        let _ = this.update(cx, |chamber, cx| match res {
                            Ok(fork_meta) => {
                                if chamber.path == field_path {
                                    chamber.reload_archives_in_background(cx);
                                }
                                chamber.post_chat_message(
                                    Actor::Gluon,
                                    format!(
                                        "**Session Forked**: Created archived session `{}` ({} event(s)) from `{}`. Run `/resume {}` to switch to it.",
                                        fork_meta.fork_id,
                                        fork_meta.event_count,
                                        target_for_msg,
                                        fork_meta.fork_id
                                    ),
                                    cx,
                                );
                            }
                            Err(err) => {
                                chamber.post_chat_message(Actor::Gluon, err, cx);
                            }
                        });
                    })
                    .detach();
                }
                true
            }
            "clip" => {
                let repo_root = crate::vcs::repo_root_of(&self.path).to_path_buf();
                let args_owned = args.to_string();
                self.spawn_background_command_notice(
                    move || execute_clip_command(&repo_root, &args_owned),
                    cx,
                );
                true
            }
            _ => {
                // If it contains a slash, it's probably a path. 
                // Return false to let it pass through as a normal message.
                if cmd.contains('/') {
                    return false;
                }
                // Later we could show a local error message for unknown commands.
                false
            }
        }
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

    /// Manage scheduled tasks defined in `.hadron/schedules/schedules.json`.
    pub(super) fn handle_schedule_command(
        &mut self,
        args: &str,
        repo_root: &std::path::Path,
        cx: &mut Context<Self>,
    ) {
        let parts: Vec<&str> = args.split_whitespace().collect();
        let sub = parts.first().copied().unwrap_or("list");
        match sub {
            "settings" | "manage" | "ui" => {
                self.settings_open = true;
                self.settings_target = crate::app::providers::SettingsTarget::Schedules;
                cx.notify();
            }
            "run" => match parts.get(1) {
                Some(id) => self.run_scheduled_job(id, repo_root, cx),
                None => self.post_chat_message(Actor::Gluon, "Usage: `/schedule run <id>`".to_string(), cx),
            },
            "skip" => match parts.get(1) {
                Some(id) => self.skip_scheduled_job(id, repo_root, cx),
                None => self.post_chat_message(Actor::Gluon, "Usage: `/schedule skip <id>`".to_string(), cx),
            },
            "list" | "add" | "remove" | "delete" | "rm" | "enable" | "disable" => {
                let repo_owned = repo_root.to_path_buf();
                let args_owned = args.to_string();
                self.spawn_background_command_notice(
                    move || execute_schedule_command(&repo_owned, &args_owned),
                    cx,
                );
            }
            _ => {
                self.post_chat_message(
                    Actor::Gluon,
                    "Usage: `/schedule [list | add <id> <cron> <prompt> | remove <id> | run <id> | skip <id> | enable <id> | disable <id> | settings]`".to_string(),
                    cx,
                );
            }
        }
    }

    /// Optimistically update in-memory project gate rules and persist `.hadron/rules.json`
    /// atomically off the UI thread, serialized through [`RULES_SAVE_COORDINATOR`].
    pub(super) fn save_project_rules_in_background(
        &mut self,
        next: hadron_lattice::gate_rules::ProjectRulesFile,
        status_ok: Option<String>,
        cx: &mut Context<Self>,
    ) {
        self.cached_project_rules = next.clone();
        self.cached_project_rules_error = None;
        if let Some(ref msg) = status_ok {
            self.settings_rule_status_msg = Some((true, msg.clone()));
        }
        cx.notify();

        let root = crate::vcs::repo_root_of(&self.path).to_path_buf();
        let (generation, flight_guard) = RULES_SAVE_COORDINATOR.begin_optimistic_save();
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    let _guard = flight_guard;
                    RULES_SAVE_COORDINATOR.save_if_latest(generation, || {
                        hadron_lattice::gate_rules::save_project_rules(&root, &next)
                            .map_err(std::io::Error::other)
                    })
                })
                .await;
            match res {
                Ok(true) => {}
                Ok(false) => {
                    // Superseded by a newer save (e.g. a concurrent `/rules` command): if no
                    // newer optimistic save is still in flight, reconcile UI state from disk.
                    if !RULES_SAVE_COORDINATOR.has_in_flight() {
                        let _ = this.update(cx, |chamber, cx| {
                            chamber.refresh_project_rules_in_background(cx);
                        });
                    }
                }
                Err(e) => {
                    let _ = this.update(cx, |chamber, cx| {
                        let msg = format!("Failed to save .hadron/rules.json: {e}");
                        chamber.settings_rule_status_msg = Some((false, msg.clone()));
                        chamber.show_toast(toasts::ToastKind::Error, msg, Some(6), cx);
                        chamber.refresh_project_rules_in_background(cx);
                        cx.notify();
                    });
                }
            }
        })
        .detach();
    }

    /// Manage declarative merge-gate rules defined in `.hadron/rules.json` from the Chat Input Area.
    pub(super) fn handle_rules_command(
        &mut self,
        args: &str,
        repo_root: &std::path::Path,
        cx: &mut Context<Self>,
    ) {
        match crate::text::parse_rules_subcommand(args) {
            Err(err) => {
                self.post_chat_message(Actor::Gluon, err, cx);
            }
            Ok(crate::text::RulesSubcommand::Settings) => {
                self.settings_open = true;
                self.settings_target = crate::app::providers::SettingsTarget::GateRules;
                self.refresh_project_rules_in_background(cx);
                cx.notify();
            }
            Ok(_) => {
                let repo_owned = repo_root.to_path_buf();
                let args_owned = args.to_string();
                cx.spawn(async move |this, cx| {
                    let (msg, updated) = cx
                        .background_executor()
                        .spawn(async move {
                            execute_rules_command_with_lane(
                                &repo_owned,
                                &args_owned,
                                &RULES_SAVE_COORDINATOR,
                            )
                        })
                        .await;
                    let _ = this.update(cx, |chamber, cx| {
                        if let Some((applied_epoch, file)) = updated {
                            if RULES_SAVE_COORDINATOR.should_apply_snapshot(applied_epoch) {
                                chamber.cached_project_rules = file;
                                chamber.cached_project_rules_error = None;
                            }
                        }
                        chamber.post_chat_message(Actor::Gluon, msg, cx);
                        cx.notify();
                    });
                })
                .detach();
            }
        }
    }

    /// Run a scheduled job immediately by ID on the background executor.
    pub(super) fn run_scheduled_job(&mut self, id: &str, repo_root: &std::path::Path, cx: &mut Context<Self>) {
        let id_owned = id.to_string();
        let repo_owned = repo_root.to_path_buf();
        cx.spawn(async move |this, cx| {
            let outcome = cx
                .background_executor()
                .spawn(async move { execute_run_scheduled_job(&repo_owned, &id_owned) })
                .await;
            let _ = this.update(cx, |chamber, cx| {
                if let Some(ref ran_id) = outcome.cleared_overdue_id {
                    chamber.overdue_schedule_jobs.retain(|(jid, _, _, _)| jid != ran_id);
                }
                chamber.post_chat_message(Actor::Gluon, outcome.message, cx);
            });
        })
        .detach();
    }

    /// Skip an overdue scheduled job for the current window on the background executor.
    pub(super) fn skip_scheduled_job(&mut self, id: &str, repo_root: &std::path::Path, cx: &mut Context<Self>) {
        let id_owned = id.to_string();
        let repo_owned = repo_root.to_path_buf();
        cx.spawn(async move |this, cx| {
            let outcome = cx
                .background_executor()
                .spawn(async move { execute_skip_scheduled_job(&repo_owned, &id_owned) })
                .await;
            let _ = this.update(cx, |chamber, cx| {
                if let Some(ref skipped_id) = outcome.cleared_overdue_id {
                    chamber.overdue_schedule_jobs.retain(|(jid, _, _, _)| jid != skipped_id);
                }
                chamber.post_chat_message(Actor::Gluon, outcome.message, cx);
            });
        })
        .detach();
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
                    if let Some(row) = self.git_graph_rows.get(ix) {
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
        cx.notify();
    }

    /// Global keyboard dismiss (Escape): drops active completions, closes open modals
    /// and overlays, closes file previews, or restores focus to the main chat input.
    pub(super) fn handle_escape_dismiss(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.completion.take().is_some() {
            cx.notify();
            return;
        }
        if self.settings_open
            || self.info_panel.is_some()
            || self.about_open
            || self.changelog_open
            || self.app_menu_open
            || self.process_manager_open
            || self.repl_overlay_open
            || self.project_switcher_open
        {
            self.settings_open = false;
            self.info_panel = None;
            self.about_open = false;
            self.changelog_open = false;
            self.app_menu_open = false;
            self.process_manager_open = false;
            self.repl_overlay_open = false;
            self.project_switcher_open = false;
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
        if self.chat_tab == ChatTab::Chat && self.has_active_chat_find(cx) {
            self.clear_chat_filter(window, cx);
        } else if self.chat_tab == ChatTab::Log && self.has_active_log_filter(cx) {
            self.clear_log_filter(window, cx);
            return;
        }
        window.focus(&self.input.focus_handle(cx), cx);
        cx.notify();
    }

    /// Close the currently open file preview in the File Tree inspector tab,
    /// returning to the previously active tab (e.g. Plans, Changes) if recorded.
    pub(super) fn close_open_file(&mut self, cx: &mut Context<Self>) {
        self.parsed_markdown.borrow_mut().remove(&usize::MAX);
        self.file_tree_open = None;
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
                let repo_root = crate::vcs::repo_root_of(&self.path).to_path_buf();
                let clean_path = path.trim_matches('`').trim();
                let clean_path = clean_path
                    .split('#')
                    .next()
                    .unwrap_or(clean_path)
                    .split(':')
                    .next()
                    .unwrap_or(clean_path)
                    .trim();
                if let Some(content) = crate::sys::read_workspace_file(&repo_root, clean_path) {
                    self.parsed_markdown.borrow_mut().remove(&usize::MAX);
                    if self.right_rail_tab != RightRailTab::FileTree {
                        self.file_tree_previous_tab = Some(self.right_rail_tab);
                    }
                    self.file_tree_open = Some((clean_path.to_string(), content));
                    self.right_rail_tab = RightRailTab::FileTree;
                    self.prefs.inspector_collapsed = false;
                    self.save_prefs_in_background(cx);
                    cx.notify();
                } else {
                    eprintln!(
                        "chamber: could not read workspace file at {clean_path:?} (repo_root: {})",
                        repo_root.display()
                    );
                }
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
                let full_path = repo_root.join(path);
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
                                if chamber.file_tree_open.as_ref().is_some_and(|(open_p, _)| {
                                    open_p == &clean || open_p.starts_with(&format!("{clean}/"))
                                }) {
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
                    let mut expanded = self.file_tree_expanded.clone();
                    if expanded.remove(&clean_target) {
                        expanded.insert(dst_rel.clone());
                    }
                    cx.spawn(async move |this, cx| {
                        let src_bg = clean_target.clone();
                        let dst_bg = dst_rel.clone();
                        let res = cx
                            .background_executor()
                            .spawn(async move {
                                crate::sys::rename_workspace_item(&repo_root, &src_bg, &dst_bg)?;
                                let (paths, statuses) =
                                    scan_file_tree_snapshot(&repo_root, &expanded);
                                Ok::<_, String>((paths, statuses))
                            })
                            .await;
                        let _ = this.update(cx, |chamber, cx| {
                            match res {
                                Ok((paths, statuses)) => {
                                    if let Some((open_p, content)) = chamber.file_tree_open.take() {
                                        if open_p == clean_target {
                                            chamber.file_tree_open =
                                                Some((dst_rel.clone(), content));
                                        } else if let Some(rest) =
                                            open_p.strip_prefix(&format!("{clean_target}/"))
                                        {
                                            chamber.file_tree_open =
                                                Some((format!("{dst_rel}/{rest}"), content));
                                        } else {
                                            chamber.file_tree_open = Some((open_p, content));
                                        }
                                    }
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
                                Err(e) => {
                                    chamber.toast_manager.push(ToastKind::Error, e, Some(4));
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

    /// Answer an outstanding permission request by appending a human
    /// `PermissionGrant` (addressed back to the asking quark, so the daemon
    /// resumes it) — the same bus the quarks use. Mirrors [`Self::on_input_submit`].
    pub(super) fn answer_permission(&mut self, approved: bool, cx: &mut Context<Self>) {
        let Some(pending) = self.view.pending_permission.clone() else {
            return;
        };
        if approved {
            self.audio_manager.trigger_cue(crate::app::audio::AudioCue::GateApproval);
        }
        self.append_and_reload(hadron_gatekeeper::grant(&pending, approved), cx);
        self.chat_list_state
            .scroll_to_reveal_item(self.chat_message_ixs.len().saturating_sub(1));
        self.log_list_state
            .scroll_to_reveal_item(self.log_message_ixs.len().saturating_sub(1));
    }

    /// "Always allow" the pending op: append a *remembering* grant so the
    /// gatekeeper's allow-list auto-approves the same `(quark, op)` next time.
    pub(super) fn answer_permission_remember(&mut self, cx: &mut Context<Self>) {
        let Some(pending) = self.view.pending_permission.clone() else {
            return;
        };
        self.audio_manager.trigger_cue(crate::app::audio::AudioCue::GateApproval);
        self.append_and_reload(hadron_gatekeeper::grant_remembering(&pending), cx);
    }

    /// Cycle the global default permission mode through the FULL ladder
    /// (Ask → Write → Auto → Bypass → Ask) by appending a global `ModeSet`. The daemon
    /// honours it next tick. Unlike the per-quark chip — which clamps at `Auto` so a
    /// stray click cannot hand one worker unattended access — the global chip is the
    /// human's own posture control, so it reaches `Bypass`. `/mode bypass` with no
    /// target is the equivalent typed path (`actions.rs:736`).
    pub(super) fn cycle_global_mode(&mut self, cx: &mut Context<Self>) {
        let next = next_global_mode(self.view.global_mode);
        self.append_and_reload(
            Event::new(Actor::Human, None, Kind::ModeSet { mode: next }),
            cx,
        );
    }

    /// Cycle the global sandbox confinement mode: WorktreeOnly -> Strict -> Off -> WorktreeOnly.
    pub(super) fn cycle_sandbox_mode(&mut self, cx: &mut Context<Self>) {
        let next = next_sandbox_mode(self.prefs.sandbox_mode);
        self.set_sandbox_mode(next, cx);
    }

    /// Set the sandbox confinement mode explicitly, updating preferences and repo team.
    pub(super) fn set_sandbox_mode(&mut self, mode: SandboxMode, cx: &mut Context<Self>) {
        self.prefs.sandbox_mode = mode;
        self.save_prefs_in_background(cx);
        self.team.sandbox_mode = Some(mode);
        self.save_repo_team(cx);
        cx.notify();
    }

    /// Cycle a single quark's permission mode by appending a per-quark `ModeSet`
    /// (addressed to it). This always creates/updates an explicit override.
    pub(super) fn cycle_quark_mode(&mut self, id: &str, cx: &mut Context<Self>) {
        let qid = QuarkId::new(id);
        let current = self
            .view
            .roster
            .iter()
            .find(|r| r.id == id)
            .map(|r| r.mode)
            .unwrap_or_default();
        let next = next_mode(current);
        self.append_and_reload(
            Event::new(Actor::Human, Some(qid), Kind::ModeSet { mode: next }),
            cx,
        );
    }

    /// Set a single quark's permission mode **explicitly** (the Settings picker) by
    /// appending a per-quark `ModeSet`. Unlike [`Self::cycle_quark_mode`] this jumps
    /// straight to `mode`; like it, it always records an explicit per-quark override.
    pub(super) fn set_quark_mode(&mut self, id: &str, mode: Mode, cx: &mut Context<Self>) {
        let qid = QuarkId::new(id);
        self.append_and_reload(
            Event::new(Actor::Human, Some(qid), Kind::ModeSet { mode }),
            cx,
        );
    }

    /// Clear a quark's per-quark override (the "Default" rung) by appending a
    /// `ModeClear`. The quark reverts to inheriting the global default; because the
    /// latest per-quark mode event wins, this cleanly un-sets an earlier `ModeSet`
    /// in the append-only field.
    pub(super) fn clear_quark_mode(&mut self, id: &str, cx: &mut Context<Self>) {
        let qid = QuarkId::new(id);
        self.append_and_reload(
            Event::new(Actor::Human, Some(qid), Kind::ModeClear),
            cx,
        );
    }

    /// Force-restart a resident quark: append a per-quark [`Kind::Reboot`]. The daemon
    /// honours it on its next tick — reaping the quark's live ACP subprocess (aborting
    /// an in-flight turn) and re-booting it fresh on its next mention. The quark stays
    /// seated throughout. A no-op for a one-shot CLI quark, which holds nothing
    /// resident between turns. Mirrors [`Self::set_quark_mode`]: the command travels as
    /// a field event, auditable in the Log tab.
    pub(super) fn reboot_quark(&mut self, id: &str, cx: &mut Context<Self>) {
        let qid = QuarkId::new(id);
        self.append_and_reload(
            Event::new(Actor::Human, Some(qid), Kind::Reboot),
            cx,
        );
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

    /// The repo `.hadron/team.json` path (the file the chamber edits), whether or not
    /// it exists yet.
    pub(super) fn repo_team_path(&self) -> PathBuf {
        let repo_root = crate::vcs::repo_root_of(&self.path).to_path_buf();
        hadron_lattice::repo_team_for_field(&self.path)
            .unwrap_or_else(|| repo_root.join(".hadron").join("team.json"))
    }

    fn reproject_team(&mut self, cx: &mut Context<Self>) {
        self.providers = configured_providers(&resolve_team(&self.team, &self.global));
        let events = self.events.clone();
        self.sync_view(&events);
        cx.notify();
    }

    fn spawn_team_saves_ordered(
        &self,
        writes: impl IntoIterator<Item = (TeamSaveLane, PathBuf, hadron_lattice::Team, &'static str)>,
        cx: &mut Context<Self>,
    ) {
        let jobs: Vec<_> = writes
            .into_iter()
            .map(|(lane, path, team, label)| {
                let generation = TEAM_SAVE_COORDINATOR.next_generation(lane);
                (lane, generation, path, team, label)
            })
            .collect();
        if jobs.is_empty() {
            return;
        }
        cx.spawn(async move |this, cx| {
            let errors = cx
                .background_executor()
                .spawn(async move {
                    let mut errs = Vec::new();
                    for (lane, generation, path, team, label) in jobs {
                        if let Err(e) = TEAM_SAVE_COORDINATOR.save_if_latest(lane, generation, || {
                            hadron_lattice::save_team(&path, &team)
                        }) {
                            errs.push(format!("Failed to save {label}: {e}"));
                        }
                    }
                    errs
                })
                .await;
            if !errors.is_empty() {
                let combined = errors.join("; ");
                eprintln!("chamber: {combined}");
                let _ = this.update(cx, |chamber, cx| {
                    chamber.show_toast(ToastKind::Error, combined, Some(6), cx);
                });
            }
        })
        .detach();
    }

    /// Persist `self.team` to the repo file and re-project. The one write path for
    /// every repo-team mutation, so save+reproject never drift.
    pub(super) fn save_repo_team(&mut self, cx: &mut Context<Self>) {
        let path = self.repo_team_path();
        self.spawn_team_saves_ordered(
            [(TeamSaveLane::Repo, path, self.team.clone(), "team.json")],
            cx,
        );
        self.reproject_team(cx);
    }

    /// Persist the **global catalogue** (`~/.hadron/team.json`). The catalogue holds the
    /// shared defaults that are the same in every repo — a quark's model default and its
    /// display name (a quark is the same quark everywhere, so its name is not a per-repo
    /// thing). Mirrors [`Self::save_repo_team`] but writes the catalogue file.
    pub(super) fn save_global_team(&mut self, cx: &mut Context<Self>) {
        let Some(path) = hadron_lattice::team_config_path() else {
            let msg = "No global catalogue path — cannot save shared defaults".to_string();
            eprintln!("chamber: {msg}");
            self.show_toast(ToastKind::Error, msg, Some(5), cx);
            return;
        };
        self.spawn_team_saves_ordered(
            [(
                TeamSaveLane::Global,
                path,
                self.global.clone(),
                "global catalogue",
            )],
            cx,
        );
        self.reproject_team(cx);
    }

    /// Toggle a quark's participation. A legacy full seat flips its own `enabled`; a
    /// catalogue-adopted quark records the flip as a per-repo override (created if it
    /// does not exist yet). When the quark is not yet adopted in this repo, toggling it
    /// ("Enable" in the Roster context menu or `/toggle`) adopts and enables it.
    pub(super) fn toggle_quark_enabled(&mut self, id: &str, cx: &mut Context<Self>) {
        let qid = QuarkId::new(id);
        if toggle_or_adopt_quark_in_team(&mut self.team, &self.global, &qid).is_some() {
            self.save_repo_team(cx);
        }
    }

    /// Append an event to the field and sync every view cache to it (the shared
    /// write path for chat messages, permission grants and mode changes — the same
    /// bus the quarks use).
    pub(super) fn append_and_reload(&mut self, ev: Event, cx: &mut Context<Self>) {
        let path = self.path.clone();
        let ev_bg = ev.clone();
        self.field_write_queue.enqueue(cx, move || {
            if let Err(e) = io::append_event(&path, &ev_bg) {
                eprintln!("chamber: failed to append event: {e}");
            } else {
                crate::rpc_client::notify_daemon_wake(&path);
            }
        });
        let mut next = self.events.clone();
        next.push(ev);
        self.sync_view(&next);
        cx.notify();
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
            if let Err(e) = io::append_events(&path, &evs_bg) {
                eprintln!("chamber: failed to append events: {e}");
            } else {
                crate::rpc_client::notify_daemon_wake(&path);
            }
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

    /// Remove / delete a quark: purge from the global catalogue (`~/.hadron/team.json`),
    /// repo team configuration (`.hadron/team.json`), and configured providers list.
    pub(super) fn remove_quark(&mut self, id: &str, cx: &mut Context<Self>) {
        let qid = QuarkId::new(id);
        let secret_env = collect_seat_secret_env(&self.team, &self.global, &qid);

        remove_quark_from_teams(&mut self.team, &mut self.global, &qid);
        let repo_path = self.repo_team_path();
        let global_path = hadron_lattice::team_config_path();
        let separate = global_path.as_deref().is_some_and(|g| g != repo_path);
        let failed_deletes = delete_seat_secrets(self.secret_store.as_ref(), &qid, &secret_env);
        if !failed_deletes.is_empty() {
            let summary = failed_deletes.join("; ");
            eprintln!("chamber: failed to delete secrets for {id}: {summary}");
            self.show_toast(
                ToastKind::Warning,
                format!("Removed {id}, but failed to delete stored secret(s): {summary}"),
                Some(5),
                cx,
            );
        }
        if let Some(panel_id) = &self.info_panel {
            if panel_id == id {
                self.info_panel = None;
            }
        }
        if let SettingsTarget::Quark(t_id) = &self.settings_target {
            if t_id == id {
                self.settings_target = SettingsTarget::Providers;
            }
        }
        if let Some(ix) = self.selected_quark_ix {
            if self.view.roster.get(ix).map(|r| r.id == id).unwrap_or(false) {
                self.selected_quark_ix = None;
            }
        }

        if separate {
            if let Some(gp) = global_path {
                self.spawn_team_saves_ordered(
                    [
                        (TeamSaveLane::Repo, repo_path, self.team.clone(), "team.json"),
                        (
                            TeamSaveLane::Global,
                            gp,
                            self.global.clone(),
                            "global catalogue",
                        ),
                    ],
                    cx,
                );
                self.reproject_team(cx);
                return;
            }
        }
        self.save_repo_team(cx);
    }

    /// Save a newly-configured quark. Its **definition** goes to the global catalogue
    /// (`~/.hadron/team.json`) so every repo can reach it; this repo **auto-adopts** it
    /// (an enabled override), matching the "added quark joins the current repo" rule.
    /// When there is no separate catalogue (the repo file *is* the global file), fall
    /// back to a self-contained legacy seat — the pre-split behaviour.
    ///
    /// If the resolved team currently has NO orchestrator (fresh install or empty team),
    /// the first added quark is automatically designated as the Swarm Orchestrator.
    pub(super) fn add_configured_quark(&mut self, mut seat: hadron_lattice::Seat, cx: &mut Context<Self>) {
        let has_orchestrator = resolve_team(&self.team, &self.global)
            .quarks
            .iter()
            .any(|s| s.flavor == hadron_lattice::Flavor::Orchestrator);
        if !has_orchestrator {
            seat.flavor = hadron_lattice::Flavor::Orchestrator;
        }

        let repo_path = self.repo_team_path();
        let global_path = hadron_lattice::team_config_path();
        let separate = global_path.as_deref().is_some_and(|g| g != repo_path);
        let id = seat.id.clone();
        let mut wrote_global = None;
        if separate {
            // The catalogue holds the shared **default** for an id. The first add of an
            // id establishes that default; a later add of the SAME id in another repo
            // must NOT clobber it — that is the cross-repo collision. So keep any existing
            // def and record only how this repo's pick diverges (a preset chooses a model;
            // effort/mode/name it never sets, so those inherit the catalogue).
            let adopt = match self.global.quarks.iter().find(|s| s.id == id).cloned() {
                None => {
                    self.global.quarks.push(seat.clone());
                    wrote_global = global_path;
                    SeatOverride {
                        enabled: Some(true),
                        flavor: (seat.flavor == hadron_lattice::Flavor::Orchestrator)
                            .then_some(hadron_lattice::Flavor::Orchestrator),
                        ..SeatOverride::role(id.clone())
                    }
                }
                Some(def) => SeatOverride {
                    enabled: Some(true),
                    model: (seat.model != def.model).then(|| seat.model.clone()),
                    flavor: (seat.flavor == hadron_lattice::Flavor::Orchestrator)
                        .then_some(hadron_lattice::Flavor::Orchestrator),
                    ..SeatOverride::role(id.clone())
                },
            };
            // Auto-adopt here (unless already present some other way).
            if !self.team.quarks.iter().any(|s| s.id == id)
                && !self.team.roster.iter().any(|o| o.id == id)
            {
                self.team.roster.push(adopt);
            }
        } else {
            // No separate catalogue: keep it self-contained as a legacy seat.
            self.team.quarks.push(seat);
        }
        if let Some(gp) = wrote_global {
            // Write global catalogue FIRST so any daemon polling mid-update never sees
            // a repo SeatOverride referencing a seat absent from the catalogue.
            self.spawn_team_saves_ordered(
                [
                    (
                        TeamSaveLane::Global,
                        gp,
                        self.global.clone(),
                        "global catalogue",
                    ),
                    (TeamSaveLane::Repo, repo_path, self.team.clone(), "team.json"),
                ],
                cx,
            );
            self.reproject_team(cx);
        } else {
            self.save_repo_team(cx);
        }
    }

    /// **Adopt** a catalogue quark into this repo: add an enabled override so the daemon
    /// seats it. The definition stays in the global catalogue; the repo only records
    /// that it participates here (promoted to orchestrator if no orchestrator exists, else worker).
    pub(super) fn adopt_quark(&mut self, id: &str, cx: &mut Context<Self>) {
        let qid = QuarkId::new(id);
        if self.team.quarks.iter().any(|s| s.id == qid)
            || self.team.roster.iter().any(|o| o.id == qid)
        {
            return; // already adopted here
        }
        if toggle_or_adopt_quark_in_team(&mut self.team, &self.global, &qid).is_some() {
            self.save_repo_team(cx);
        }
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
        cx.spawn(async move |this, cx| {
            let outcome = cx
                .background_executor()
                .spawn(async move {
                    let msg = crate::vcs::init_repository(&repo_root).map_err(|e| e.to_string())?;
                    let base = hadron_gluon::worktree::default_branch(&repo_root);
                    let branches = crate::vcs::list_branches(&repo_root, &base);
                    let remote_branches = crate::vcs::list_remote_branches(&repo_root, &base);
                    let worktrees = crate::vcs::list_worktrees(&repo_root);
                    let graph = crate::vcs::commit_graph(&repo_root);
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
                        chamber.git_log_graph = graph;
                        chamber.rebuild_graph_rows();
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
        self.settings_target = SettingsTarget::Providers;
        self.wizard_state = WizardState::PickPreset;
        self.load_settings_inputs(window, cx);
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

    /// Auto-detect local CLI agents / API keys (or adopt existing global catalogue seats)
    /// and seed the current repository's team, ensuring the first Quark is `@orchestrator`.
    pub(super) fn auto_detect_and_seed_quarks(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let resolved_before = resolve_team(&self.team, &self.global);
        if resolved_before.quarks.is_empty() && !self.global.quarks.is_empty() {
            let ids: Vec<QuarkId> = self.global.quarks.iter().map(|s| s.id.clone()).collect();
            for qid in ids {
                let _ = toggle_or_adopt_quark_in_team(&mut self.team, &self.global, &qid);
            }
            self.save_repo_team(cx);
            self.show_toast(
                ToastKind::Success,
                format!(
                    "Adopted {} Quark(s) from global catalogue (first seat = @orchestrator).",
                    self.global.quarks.len()
                ),
                Some(4),
                cx,
            );
            return;
        }

        if self.quarks_auto_detecting {
            return;
        }
        self.quarks_auto_detecting = true;
        let has_orchestrator = resolved_before
            .quarks
            .iter()
            .any(|s| s.flavor == hadron_lattice::Flavor::Orchestrator);
        let expected_path = self.path.clone();
        cx.spawn_in(window, async move |this, cx| {
            let discovered = cx
                .background_executor()
                .spawn(async move {
                    let env_vars: Vec<(String, String)> = std::env::vars().collect();
                    build_onboarding_seats(&which_binary_exists, &env_vars, has_orchestrator)
                })
                .await;
            let _ = this.update_in(cx, |chamber, window, cx| {
                chamber.quarks_auto_detecting = false;
                if chamber.path != expected_path {
                    return;
                }
                let mut added = 0usize;
                for seat in discovered {
                    let already_exists = chamber.global.quarks.iter().any(|s| s.id == seat.id)
                        || chamber.team.quarks.iter().any(|s| s.id == seat.id)
                        || chamber.team.roster.iter().any(|o| o.id == seat.id);
                    if !already_exists {
                        chamber.add_configured_quark(seat, cx);
                        added += 1;
                    }
                }

                if added > 0 {
                    chamber.show_toast(
                        ToastKind::Success,
                        format!(
                            "Auto-detected and seated {added} Quark(s) (first Quark set as @orchestrator)."
                        ),
                        Some(4),
                        cx,
                    );
                } else {
                    chamber.show_toast(
                        ToastKind::Info,
                        "No new local CLI agents found on PATH — opening Provider Wizard."
                            .to_string(),
                        Some(4),
                        cx,
                    );
                    chamber.open_provider_wizard(window, cx);
                }
            });
        })
        .detach();
    }
}

/// Check whether `program` exists as an executable on `PATH` (delegates to SSOT in `headless_runner`).
pub(super) fn which_binary_exists(program: &str) -> bool {
    crate::headless_runner::which_binary_exists(program)
}

/// Pure, testable builder for zero-config NUX Quark discovery (delegates to SSOT in `headless_runner`).
pub(super) fn build_onboarding_seats(
    has_binary: &dyn Fn(&str) -> bool,
    env_vars: &[(String, String)],
    existing_has_orchestrator: bool,
) -> Vec<hadron_lattice::Seat> {
    crate::headless_runner::discover_default_seats(has_binary, env_vars, existing_has_orchestrator)
}

/// Pure decision half of `toggle_process_manager`: the next `process_manager_open`
/// value, extracted so it's testable without a live `Chamber`/window (mirrors
/// [`toggle_focus_target`] below).
pub(super) fn toggle_process_manager_open(current: bool) -> bool {
    !current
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

pub(super) fn apply_orchestrator_exclusivity(
    team: &mut hadron_lattice::Team,
    global: &hadron_lattice::Team,
    target_qid: &QuarkId,
) {
    for seat in &mut team.quarks {
        if seat.id != *target_qid {
            seat.flavor = hadron_lattice::Flavor::Worker;
        }
    }
    for ov in &mut team.roster {
        if ov.id != *target_qid {
            let base_is_orchestrator = global.get(&ov.id).map(|s| s.flavor == hadron_lattice::Flavor::Orchestrator).unwrap_or(false);
            if ov.flavor == Some(hadron_lattice::Flavor::Orchestrator) || (ov.flavor.is_none() && base_is_orchestrator) {
                ov.flavor = Some(hadron_lattice::Flavor::Worker);
            }
        }
    }
}

/// Flip an adopted quark's `enabled` state, or adopt-and-enable an unadopted catalogue
/// quark into `team` (promoting it to `Orchestrator` if the resolved team has none yet).
/// Returns the new `enabled` state (`Some(true | false)`), or `None` if `qid` is unknown
/// in both `team` and `global`.
pub(super) fn toggle_or_adopt_quark_in_team(
    team: &mut hadron_lattice::Team,
    global: &hadron_lattice::Team,
    qid: &QuarkId,
) -> Option<bool> {
    let resolved = resolve_team(team, global);
    if let Some(current) = resolved.get(qid).map(|s| s.enabled) {
        let want = !current;
        if let Some(seat) = team.quarks.iter_mut().find(|s| s.id == *qid) {
            seat.enabled = want;
        } else if let Some(ov) = team.roster.iter_mut().find(|o| o.id == *qid) {
            ov.enabled = Some(want);
        } else {
            team.roster.push(SeatOverride {
                enabled: Some(want),
                ..SeatOverride::role(qid.clone())
            });
        }
        return Some(want);
    }

    if global.get(qid).is_none() {
        return None;
    }

    let has_orchestrator = resolved
        .quarks
        .iter()
        .any(|s| s.flavor == hadron_lattice::Flavor::Orchestrator);
    let flavor_override = if !has_orchestrator {
        Some(hadron_lattice::Flavor::Orchestrator)
    } else if global
        .get(qid)
        .is_some_and(|s| s.flavor == hadron_lattice::Flavor::Orchestrator)
    {
        Some(hadron_lattice::Flavor::Worker)
    } else {
        None
    };
    if let Some(ov) = team.roster.iter_mut().find(|o| o.id == *qid) {
        ov.enabled = Some(true);
        if ov.flavor.is_none() {
            ov.flavor = flavor_override;
        }
    } else {
        team.roster.push(SeatOverride {
            enabled: Some(true),
            flavor: flavor_override,
            ..SeatOverride::role(qid.clone())
        });
    }
    Some(true)
}

/// Collect deduplicated `secret_env` var names for `qid` across `global` and `team`
/// BEFORE `remove_quark_from_teams` erases the seat from both teams.
pub(super) fn collect_seat_secret_env(
    team: &hadron_lattice::Team,
    global: &hadron_lattice::Team,
    qid: &QuarkId,
) -> Vec<String> {
    let mut vars = Vec::new();
    for seat in [global.get(qid), team.get(qid)].into_iter().flatten() {
        for var in &seat.secret_env {
            if !vars.iter().any(|existing| existing == var) {
                vars.push(var.clone());
            }
        }
    }
    vars
}

/// Delete every stored secret listed in `vars` for `qid`, returning human-readable
/// failure descriptions instead of silently discarding backend errors.
pub(super) fn delete_seat_secrets(
    store: &dyn hadron_lattice::secrets::SecretStore,
    qid: &QuarkId,
    vars: &[String],
) -> Vec<String> {
    let mut failures = Vec::new();
    for var in vars {
        if let Err(e) = store.delete(qid, var) {
            failures.push(format!("{var}: {e}"));
        }
    }
    failures
}

/// Purge a quark from both the repo team and the global catalogue.
///
/// Removes any legacy full seat in `team.quarks`, any override in `team.roster`,
/// and any definition in `global.quarks` (and `global.roster`).
/// If the removed quark was an Orchestrator, automatically promotes the first
/// remaining seated quark to Orchestrator to maintain swarm leadership invariants.
pub(super) fn remove_quark_from_teams(
    team: &mut hadron_lattice::Team,
    global: &mut hadron_lattice::Team,
    qid: &QuarkId,
) {
    team.quarks.retain(|s| &s.id != qid);
    team.roster.retain(|o| &o.id != qid);
    global.quarks.retain(|s| &s.id != qid);
    global.roster.retain(|o| &o.id != qid);

    // If no orchestrators remain in the resolved team, designate the first remaining seated quark.
    let resolved = resolve_team(team, global);
    if !resolved.quarks.is_empty()
        && !resolved
            .quarks
            .iter()
            .any(|s| s.flavor == hadron_lattice::Flavor::Orchestrator)
    {
        let first_id = resolved.quarks[0].id.clone();
        if let Some(s) = team.quarks.iter_mut().find(|s| s.id == first_id) {
            s.flavor = hadron_lattice::Flavor::Orchestrator;
        } else if let Some(ov) = team.roster.iter_mut().find(|o| o.id == first_id) {
            ov.flavor = Some(hadron_lattice::Flavor::Orchestrator);
        } else if let Some(g) = global.quarks.iter_mut().find(|s| s.id == first_id) {
            g.flavor = hadron_lattice::Flavor::Orchestrator;
        } else {
            team.roster.push(hadron_lattice::SeatOverride {
                flavor: Some(hadron_lattice::Flavor::Orchestrator),
                ..hadron_lattice::SeatOverride::role(first_id)
            });
        }
    }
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

/// Parses arguments to `/schedule add <id> <cron> [prompt...]`.
/// Supports `@hourly`/`@daily`/`@weekly`/`@monthly` macros, quoted cron strings (`"0 9 * * 1-5"`),
/// or unquoted 5-field cron expressions (`0 9 * * 1-5`).
pub(super) fn parse_schedule_add_args(rest: &str) -> Result<(String, String, String), String> {
    let usage = "Usage: `/schedule add <id> <@daily | \"min hour dom mon dow\"> <prompt...>`".to_string();
    let trimmed = rest.trim();
    if trimmed.is_empty() {
        return Err(usage);
    }

    let Some((id_tok, after_id)) = trimmed.split_once(char::is_whitespace) else {
        return Err(usage);
    };
    let id = id_tok.trim().to_string();
    let after_id = after_id.trim();
    if after_id.is_empty() {
        return Err(usage);
    }

    if let Some(quote) = after_id.chars().next().filter(|&c| c == '"' || c == '\'') {
        let inner = &after_id[quote.len_utf8()..];
        let Some(end_idx) = inner.find(quote) else {
            return Err(usage);
        };
        let cron = inner[..end_idx].trim().to_string();
        let prompt = inner[end_idx + quote.len_utf8()..].trim().to_string();
        return Ok((id, cron, prompt));
    }

    if after_id.starts_with('@') {
        let (cron, prompt) = match after_id.split_once(char::is_whitespace) {
            Some((c, p)) => (c.trim().to_string(), p.trim().to_string()),
            None => (after_id.to_string(), String::new()),
        };
        return Ok((id, cron, prompt));
    }

    let mut tokens = after_id.split_whitespace();
    let mut cron_fields = Vec::with_capacity(5);
    for _ in 0..5 {
        match tokens.next() {
            Some(tok) => cron_fields.push(tok),
            None => return Err(usage),
        }
    }
    let cron = cron_fields.join(" ");
    let prompt: Vec<&str> = tokens.collect();
    Ok((id, cron, prompt.join(" ")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_select_chat_tab_and_inspector_tab() {
        // `set_chat_tab_index` / `set_inspector_tab_index` are thin wrappers over
        // `ChatTab::from_index` / `RightRailTab::from_index`. A `Chamber` can only be
        // built with a live `Window` + `Context`, so we assert the index→tab mapping
        // the setters delegate to rather than standing up a headless GUI app.
        assert!(ChatTab::from_index(2) == ChatTab::Stats);
        assert!(RightRailTab::from_index(1) == RightRailTab::FileTree);
        // Out-of-range clamps to the default tab, so the setters never panic.
        assert!(ChatTab::from_index(99) == ChatTab::Chat);
        assert!(RightRailTab::from_index(99) == RightRailTab::Terminal);
    }

    #[test]
    fn toggle_focus_targets_terminal_when_terminal_tab_active() {
        let (target, switch_rail) = toggle_focus_target(RightRailTab::Terminal);
        assert_eq!(target, FocusTarget::Terminal);
        assert!(!switch_rail, "already on the Terminal tab, no rail switch needed");
    }

    #[test]
    fn toggle_focus_else_case_switches_rail_to_terminal() {
        let (target, switch_rail) = toggle_focus_target(RightRailTab::FileTree);
        assert_eq!(target, FocusTarget::Terminal);
        assert!(switch_rail, "on FileTree tab, must switch rail to Terminal");
    }

    #[test]
    fn toggle_process_manager_open_flips_state() {
        assert!(toggle_process_manager_open(false));
        assert!(!toggle_process_manager_open(true));
    }

    #[test]
    fn orchestrator_exclusivity_demotes_other_orchestrators() {
        use hadron_lattice::{Flavor, QuarkId, Seat, SeatOverride, Team};

        let mut team = Team {
            quarks: vec![
                Seat::cli(
                    QuarkId::new("cli-agy"),
                    "agy",
                    "gemini",
                    Flavor::Orchestrator,
                ),
                Seat::cli(QuarkId::new("cli-opus"), "opus", "claude", Flavor::Worker),
            ],
            roster: vec![
                SeatOverride {
                    flavor: Some(Flavor::Orchestrator),
                    ..SeatOverride::role(QuarkId::new("override-one"))
                },
                SeatOverride {
                    flavor: None, // inherits Orchestrator from global default
                    ..SeatOverride::role(QuarkId::new("override-two"))
                },
            ],
            max_exchanges: None,
            nucleus_index_budget_kb: None,
            merge_strategy: None,
            ..Default::default()
        };

        let global = Team {
            quarks: vec![
                Seat::cli(
                    QuarkId::new("override-two"),
                    "two",
                    "m2",
                    Flavor::Orchestrator,
                ),
            ],
            roster: vec![],
            max_exchanges: None,
            nucleus_index_budget_kb: None,
            merge_strategy: None,
            ..Default::default()
        };

        apply_orchestrator_exclusivity(&mut team, &global, &QuarkId::new("override-one"));

        // cli-agy was Orchestrator, should be demoted to Worker
        assert_eq!(team.quarks[0].flavor, Flavor::Worker);
        // cli-opus was Worker, should stay Worker
        assert_eq!(team.quarks[1].flavor, Flavor::Worker);
        // override-two resolved to Orchestrator by default, should be overridden to Worker
        assert_eq!(team.roster[1].flavor, Some(Flavor::Worker));
    }

    #[test]
    fn remove_quark_from_teams_removes_from_both_repo_and_global() {
        use hadron_lattice::SeatOverride;
        use hadron_lattice::{resolve_team, Flavor, QuarkId, Seat, Team};

        let target_id = QuarkId::new("acp-claude-3");
        let other_id = QuarkId::new("cli-agy");

        let mut repo = Team {
            quarks: vec![],
            roster: vec![
                SeatOverride {
                    flavor: Some(Flavor::Worker),
                    ..SeatOverride::role(target_id.clone())
                },
                SeatOverride {
                    flavor: Some(Flavor::Orchestrator),
                    ..SeatOverride::role(other_id.clone())
                },
            ],
            max_exchanges: None,
            nucleus_index_budget_kb: None,
            merge_strategy: None,
            ..Default::default()
        };

        let mut global = Team {
            quarks: vec![
                Seat::cli(target_id.clone(), "claude", "opus", Flavor::Worker),
                Seat::cli(other_id.clone(), "agy", "gemini", Flavor::Orchestrator),
            ],
            roster: vec![],
            max_exchanges: None,
            nucleus_index_budget_kb: None,
            merge_strategy: None,
            ..Default::default()
        };

        // Before removal: target_id is present and resolved in the repo
        let before = resolve_team(&repo, &global);
        assert_eq!(before.quarks.len(), 2);
        assert!(before.get(&target_id).is_some());

        remove_quark_from_teams(&mut repo, &mut global, &target_id);

        // After removal: target_id is purged from repo.roster, repo.quarks, and global.quarks
        assert!(repo.roster.iter().all(|o| o.id != target_id));
        assert!(repo.quarks.iter().all(|s| s.id != target_id));
        assert!(global.quarks.iter().all(|s| s.id != target_id));

        let after = resolve_team(&repo, &global);
        assert_eq!(after.quarks.len(), 1);
        assert!(after.get(&target_id).is_none());
        assert_eq!(after.quarks[0].id, other_id);
    }

    #[test]
    fn remove_quark_secret_cleanup_captures_vars_before_erasure_and_surfaces_errors() {
        use hadron_lattice::secrets::{MemoryStore, SecretStore};
        use hadron_lattice::{Flavor, QuarkId, Seat, Team};

        struct FailingDeleteStore;
        impl SecretStore for FailingDeleteStore {
            fn get(&self, _seat: &QuarkId, _var: &str) -> anyhow::Result<Option<String>> {
                Ok(None)
            }
            fn set(&self, _seat: &QuarkId, _var: &str, _value: &str) -> anyhow::Result<()> {
                Ok(())
            }
            fn delete(&self, _seat: &QuarkId, var: &str) -> anyhow::Result<()> {
                anyhow::bail!("keyring locked for {var}")
            }
        }

        let target_id = QuarkId::new("http-cloud");
        let mut seat = Seat::cli(target_id.clone(), "claude", "opus", Flavor::Worker);
        seat.secret_env = vec!["ANTHROPIC_API_KEY".to_string(), "EXTRA_TOKEN".to_string()];

        let mut repo = Team::default();
        let mut global = Team {
            quarks: vec![seat],
            ..Default::default()
        };

        let store = MemoryStore::new();
        store.set(&target_id, "ANTHROPIC_API_KEY", "sk-secret").unwrap();
        store.set(&target_id, "EXTRA_TOKEN", "tok-123").unwrap();

        let vars = collect_seat_secret_env(&repo, &global, &target_id);
        assert_eq!(vars, vec!["ANTHROPIC_API_KEY", "EXTRA_TOKEN"]);

        remove_quark_from_teams(&mut repo, &mut global, &target_id);
        assert!(collect_seat_secret_env(&repo, &global, &target_id).is_empty());

        let errors = delete_seat_secrets(&store, &target_id, &vars);
        assert!(errors.is_empty());
        assert_eq!(store.get(&target_id, "ANTHROPIC_API_KEY").unwrap(), None);
        assert_eq!(store.get(&target_id, "EXTRA_TOKEN").unwrap(), None);

        let failing_errors = delete_seat_secrets(&FailingDeleteStore, &target_id, &vars);
        assert_eq!(failing_errors.len(), 2);
        assert!(failing_errors[0].contains("ANTHROPIC_API_KEY"));
        assert!(failing_errors[0].contains("keyring locked"));
    }

    #[test]
    fn remove_quark_from_teams_promotes_remaining_quark_when_orchestrator_removed() {
        use hadron_lattice::SeatOverride;
        use hadron_lattice::{resolve_team, Flavor, QuarkId, Seat, Team};

        let orch_id = QuarkId::new("acp-claude-3");
        let worker_id = QuarkId::new("cli-agy");

        let mut repo = Team {
            quarks: vec![],
            roster: vec![
                SeatOverride {
                    flavor: Some(Flavor::Orchestrator),
                    ..SeatOverride::role(orch_id.clone())
                },
                SeatOverride {
                    flavor: Some(Flavor::Worker),
                    ..SeatOverride::role(worker_id.clone())
                },
            ],
            max_exchanges: None,
            nucleus_index_budget_kb: None,
            merge_strategy: None,
            ..Default::default()
        };

        let mut global = Team {
            quarks: vec![
                Seat::cli(orch_id.clone(), "claude", "opus", Flavor::Orchestrator),
                Seat::cli(worker_id.clone(), "agy", "gemini", Flavor::Worker),
            ],
            roster: vec![],
            max_exchanges: None,
            nucleus_index_budget_kb: None,
            merge_strategy: None,
            ..Default::default()
        };

        remove_quark_from_teams(&mut repo, &mut global, &orch_id);

        let after = resolve_team(&repo, &global);
        assert_eq!(after.quarks.len(), 1);
        assert_eq!(after.quarks[0].id, worker_id);
        assert_eq!(
            after.quarks[0].flavor,
            Flavor::Orchestrator,
            "Remaining worker must be promoted to Orchestrator when sole orchestrator is removed"
        );
    }

    #[test]
    fn removing_quark_from_global_drops_orphan_overrides_and_not_visible() {
        use hadron_lattice::{resolve_team, Flavor, QuarkId, Seat, Team};
        use crate::model::project_with_team;

        let target_id = QuarkId::new("acp-claude-3");
        let remaining_id = QuarkId::new("cli-agy");

        let repo = Team {
            quarks: vec![],
            roster: vec![
                hadron_lattice::SeatOverride::role(target_id.clone()),
                hadron_lattice::SeatOverride::role(remaining_id.clone()),
            ],
            max_exchanges: None,
            nucleus_index_budget_kb: None,
            merge_strategy: None,
            ..Default::default()
        };

        // When target_id is removed from global catalogue:
        let global_without_target = Team {
            quarks: vec![
                Seat::cli(remaining_id.clone(), "agy", "gemini", Flavor::Orchestrator),
            ],
            roster: vec![],
            max_exchanges: None,
            nucleus_index_budget_kb: None,
            merge_strategy: None,
            ..Default::default()
        };

        // target_id is not in global catalogue so resolve_team drops both legacy seats and overrides for it
        let resolved = resolve_team(&repo, &global_without_target);
        assert_eq!(resolved.quarks.len(), 1);
        assert_eq!(resolved.quarks[0].id, remaining_id);
        assert!(resolved.get(&target_id).is_none());

        // Even with historical field events mentioning target_id
        let events = vec![
            hadron_lattice::Event::new(
                hadron_lattice::Actor::Quark(target_id.clone()),
                Some(remaining_id.clone()),
                hadron_lattice::Kind::Message { body: "hello".into() },
            )
        ];
        let view = project_with_team(&events, &resolved, &global_without_target);
        assert!(
            view.roster.iter().all(|r| r.id != target_id.as_str()),
            "Quark removed from global catalogue must NOT appear on the roster"
        );
    }

    fn row_at(ts_secs: i64, from: &str) -> MessageRow {
        use chrono::TimeZone;
        MessageRow {
            from: from.to_string(),
            to: None,
            body: String::new(),
            kind_label: "message",
            usage: None,
            ts: chrono::Utc.timestamp_opt(ts_secs, 0).unwrap(),
            legacy_used_tokens: None,
            turn: None,
            severity: None,
            receipt: None,
        }
    }

    // Test 2 (spec): a pure append — same leading row, strictly more rows — is safe
    // to splice.
    #[test]
    fn sync_view_splices_on_pure_append() {
        let old = [row_at(1, "Human"), row_at(2, "Sonnet"), row_at(3, "Human")];
        let old_first_ts = old.first().map(|m| m.ts);
        let grown = [old[0].clone(), old[1].clone(), old[2].clone(), row_at(4, "Sonnet")];
        assert!(is_pure_append(old_first_ts, old.len(), &grown));
    }

    // Test 1 (spec): a wholesale field swap that happens to keep the SAME row count
    // must NOT be read as a pure append — it needs a full resync, or row 0 renders
    // under the old field's author while `chat_message_ixs`/`view.messages` have
    // already moved on to the new one (the "your message came as mine" shape).
    #[test]
    fn sync_view_resyncs_when_the_field_is_swapped_at_equal_length() {
        let old = [row_at(1, "Human"), row_at(2, "Sonnet"), row_at(3, "Human")];
        let old_first_ts = old.first().map(|m| m.ts);
        let swapped = [row_at(10, "Human"), row_at(11, "Antigravity"), row_at(12, "Human")];
        assert_eq!(swapped.len(), old.len(), "must be equal-length to reproduce the bug");
        assert!(!is_pure_append(old_first_ts, old.len(), &swapped));
    }

    #[test]
    fn sync_view_resyncs_on_shrink() {
        let old = [row_at(1, "Human"), row_at(2, "Sonnet"), row_at(3, "Human")];
        let old_first_ts = old.first().map(|m| m.ts);
        let cleared: [crate::model::MessageRow; 0] = [];
        assert!(!is_pure_append(old_first_ts, old.len(), &cleared));
    }

    #[test]
    fn sync_view_treats_first_population_as_append() {
        // Empty → non-empty: no prior row to disagree with, so the growth branch is
        // fine (it degenerates to the same splice-from-0 a resync would do).
        let grown = [row_at(1, "Human")];
        assert!(is_pure_append(None, 0, &grown));
    }

    #[test]
    fn dismiss_does_not_steal_focus_from_active_terminal() {
        // Verify toggle_focus_target properly targets Terminal when on Terminal tab
        let (target, _) = toggle_focus_target(RightRailTab::Terminal);
        assert_eq!(target, FocusTarget::Terminal);
    }

    #[test]
    fn test_git_subtab_indexing_and_cycling() {
        assert_eq!(GitSubtab::from_index(0), GitSubtab::Branches);
        assert_eq!(GitSubtab::from_index(1), GitSubtab::Worktrees);
        assert_eq!(GitSubtab::from_index(2), GitSubtab::Changes);
        assert_eq!(GitSubtab::from_index(3), GitSubtab::Graph);
        assert_eq!(GitSubtab::from_index(4), GitSubtab::Diff3Way);
        assert_eq!(GitSubtab::from_index(5), GitSubtab::Remote);
        assert_eq!(GitSubtab::from_index(99), GitSubtab::Branches);

        let n = GitSubtab::ALL.len() as isize;
        let next = (0isize + 1).rem_euclid(n) as usize;
        assert_eq!(GitSubtab::from_index(next), GitSubtab::Worktrees);
        let prev = (0isize - 1).rem_euclid(n) as usize;
        assert_eq!(GitSubtab::from_index(prev), GitSubtab::Remote);
    }

    #[test]
    fn test_roster_tab_indexing_and_cycling() {
        assert_eq!(RosterTab::from_index(0), RosterTab::Active);
        assert_eq!(RosterTab::from_index(1), RosterTab::All);
        assert_eq!(RosterTab::from_index(99), RosterTab::Active);

        let n = RosterTab::ALL.len() as isize;
        let next = (0isize + 1).rem_euclid(n) as usize;
        assert_eq!(RosterTab::from_index(next), RosterTab::All);
        let prev = (0isize - 1).rem_euclid(n) as usize;
        assert_eq!(RosterTab::from_index(prev), RosterTab::All);
    }

    #[test]
    fn test_perform_clear_field_logs_pre_and_post_clear_events() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let field_path = tmp.path().join("field.jsonl");
        let session_dir = tmp.path().join("sessions").join("20261009_120000");

        let initial_ev = Event::new(
            Actor::Human,
            None,
            Kind::Message {
                body: "hello swarm".to_string(),
            },
        );
        io::append_event(&field_path, &initial_ev).expect("write initial event");

        let roster = vec![
            crate::model::RosterRow {
                id: "acp-agy".to_string(),
                display_name: Some("agy".to_string()),
                state: hadron_lattice::QuarkState::Ground,
                mode: hadron_lattice::Mode::Bypass,
                mode_is_override: false,
                vendor: "google".to_string(),
                model: "gemini-2.5-pro".to_string(),
                flavor: None,
                transport: hadron_lattice::Transport::Acp,
                effort: None,
                enabled: true,
                adopted: true,
                tokens: 0,
                unknown_turns: 0,
            },
        ];

        perform_clear_field(
            &field_path,
            &session_dir,
            "20261009_120000",
            hadron_lattice::Mode::Bypass,
            &roster,
            None,
        )
        .expect("perform_clear_field must succeed");

        let archive_path = session_dir.join("field.jsonl");
        let archived_events = io::read_events(&archive_path).expect("read archived events");
        assert_eq!(archived_events.len(), 3);
        assert!(matches!(archived_events[0].kind, Kind::Message { .. }));
        assert!(matches!(
            (&archived_events[1].from, &archived_events[1].to, &archived_events[1].kind),
            (Actor::Gluon, None, Kind::SessionName { name }) if name == "hello swarm"
        ));
        match &archived_events[2].kind {
            Kind::Command { cmd, exit, out_summary } => {
                assert_eq!(cmd, "/clear");
                assert_eq!(*exit, 0);
                assert_eq!(out_summary, "Archiving session to 20261009_120000");
            }
            other => panic!("expected Kind::Command, got {other:?}"),
        }

        let active_events = io::read_events(&field_path).expect("read active events");
        assert!(active_events.len() >= 3);
        match &active_events[0].kind {
            Kind::Command { cmd, exit, out_summary } => {
                assert_eq!(cmd, "/clear");
                assert_eq!(*exit, 0);
                assert_eq!(out_summary, "Session reset (archived 20261009_120000)");
            }
            other => panic!("expected Kind::Command for first event, got {other:?}"),
        }
        match &active_events[1].kind {
            Kind::ModeSet { mode } => {
                assert_eq!(*mode, hadron_lattice::Mode::Bypass);
            }
            other => panic!("expected Kind::ModeSet for second event, got {other:?}"),
        }
        match &active_events[2].kind {
            Kind::Reboot => {
                assert_eq!(active_events[2].to.as_ref().map(|q| q.as_str()), Some("acp-agy"));
            }
            other => panic!("expected Kind::Reboot for third event, got {other:?}"),
        }
    }

    #[test]
    fn toggle_or_adopt_quark_in_team_adopts_unadopted_and_flips_adopted() {
        let q1 = QuarkId::new("acp-claude");
        let q2 = QuarkId::new("cli-agy");
        let global = hadron_lattice::Team {
            quarks: vec![
                hadron_lattice::Seat::cli(
                    q1.clone(),
                    "claude",
                    "claude-opus-4-8",
                    hadron_lattice::Flavor::Worker,
                ),
                hadron_lattice::Seat::cli(
                    q2.clone(),
                    "agy",
                    "gemini-3.8-flash",
                    hadron_lattice::Flavor::Orchestrator,
                ),
            ],
            ..Default::default()
        };
        let mut repo = hadron_lattice::Team::default();

        // Clicking "Enable" on an unadopted catalogue quark in an empty repo adopts it
        // as enabled and promotes it to Orchestrator (since the repo has no orchestrator yet).
        assert_eq!(toggle_or_adopt_quark_in_team(&mut repo, &global, &q1), Some(true));
        let resolved = resolve_team(&repo, &global);
        let s1 = resolved.get(&q1).expect("q1 must be adopted");
        assert!(s1.enabled);
        assert_eq!(s1.flavor, hadron_lattice::Flavor::Orchestrator);

        // Enabling a second unadopted quark adopts it as enabled without clobbering the orchestrator.
        assert_eq!(toggle_or_adopt_quark_in_team(&mut repo, &global, &q2), Some(true));
        let resolved = resolve_team(&repo, &global);
        let s2 = resolved.get(&q2).expect("q2 must be adopted");
        assert!(s2.enabled);
        assert_eq!(s2.flavor, hadron_lattice::Flavor::Worker);

        // Toggling an already-adopted enabled quark disables it, and toggling again re-enables it.
        assert_eq!(toggle_or_adopt_quark_in_team(&mut repo, &global, &q2), Some(false));
        assert!(!resolve_team(&repo, &global).get(&q2).unwrap().enabled);
        assert_eq!(toggle_or_adopt_quark_in_team(&mut repo, &global, &q2), Some(true));
        assert!(resolve_team(&repo, &global).get(&q2).unwrap().enabled);

        // Unknown quark id returns None and leaves the repo untouched.
        assert_eq!(
            toggle_or_adopt_quark_in_team(&mut repo, &global, &QuarkId::new("ghost")),
            None
        );
    }

    #[test]
    fn test_parse_schedule_add_args_supports_macros_quotes_and_five_fields() {
        let (id, cron, prompt) =
            parse_schedule_add_args("daily-sec @daily Run security audit").unwrap();
        assert_eq!(id, "daily-sec");
        assert_eq!(cron, "@daily");
        assert_eq!(prompt, "Run security audit");

        let (id2, cron2, prompt2) =
            parse_schedule_add_args("weekday-check \"0 9 * * 1-5\" Check open PRs").unwrap();
        assert_eq!(id2, "weekday-check");
        assert_eq!(cron2, "0 9 * * 1-5");
        assert_eq!(prompt2, "Check open PRs");

        let (id3, cron3, prompt3) =
            parse_schedule_add_args("unquoted-job 30 14 * * * Run afternoon summary").unwrap();
        assert_eq!(id3, "unquoted-job");
        assert_eq!(cron3, "30 14 * * *");
        assert_eq!(prompt3, "Run afternoon summary");

        assert!(parse_schedule_add_args("").is_err());
        assert!(parse_schedule_add_args("only-id").is_err());
    }

    #[test]
    fn test_wsl_skills_dir_resolution_for_unc_path() {
        let unc_path = std::path::Path::new(r"\\wsl.localhost\Ubuntu\home\user\project\.hadron\field.jsonl");
        let wsl_skills = hadron_lattice::wsl::wsl_skills_dir_for_field(unc_path);
        assert!(wsl_skills.is_some());
        let s = wsl_skills.unwrap().to_string_lossy().to_string();
        assert!(s.contains("skills"));
        assert!(s.contains("Ubuntu"));
    }

    #[test]
    fn build_onboarding_seats_promotes_first_quark_to_orchestrator_and_rest_to_worker() {
        let seats = build_onboarding_seats(
            &|bin| bin == "claude" || bin == "agy",
            &[],
            false,
        );
        assert_eq!(seats.len(), 2);
        assert_eq!(seats[0].id.as_str(), "cli-claude");
        assert_eq!(seats[0].flavor, hadron_lattice::Flavor::Orchestrator);
        assert_eq!(seats[1].id.as_str(), "cli-agy");
        assert_eq!(seats[1].flavor, hadron_lattice::Flavor::Worker);

        // When an orchestrator already exists, all newly discovered seats are workers.
        let seats_with_existing = build_onboarding_seats(
            &|bin| bin == "claude" || bin == "agy",
            &[],
            true,
        );
        assert_eq!(seats_with_existing.len(), 2);
        assert_eq!(seats_with_existing[0].flavor, hadron_lattice::Flavor::Worker);
        assert_eq!(seats_with_existing[1].flavor, hadron_lattice::Flavor::Worker);
    }

    #[test]
    fn build_onboarding_seats_falls_back_to_env_api_key_when_no_binaries_found() {
        let env = vec![("GEMINI_API_KEY".to_string(), "AIza-test-key".to_string())];
        let seats = build_onboarding_seats(&|_| false, &env, false);
        assert_eq!(seats.len(), 1);
        assert_eq!(seats[0].id.as_str(), "cli-gemini");
        assert_eq!(seats[0].flavor, hadron_lattice::Flavor::Orchestrator);
        assert_eq!(seats[0].secret_env, vec!["GEMINI_API_KEY".to_string()]);
    }

    #[test]
    fn format_eval_command_summary_is_non_waking_and_includes_metrics_and_dream() {
        let mut skill_histogram = std::collections::BTreeMap::new();
        skill_histogram.insert("executing-plans".to_string(), 4);
        let report = hadron_gluon::eval::TrajectoryEvalReport {
            schema_version: hadron_gluon::eval::EVAL_SCHEMA_VERSION,
            total_events: 42,
            total_turns: 9,
            human_messages: 3,
            broadcast_count: 1,
            double_wake_incidents: vec![hadron_gluon::eval::DoubleWakeIncident {
                actor: QuarkId::new("acp-agy"),
                root_event_id: hadron_lattice::Event::new(
                    Actor::Human,
                    None,
                    Kind::Message { body: "hi".into() },
                )
                .id,
                reason: "woken twice".into(),
                wake_event_ids: vec![],
            }],
            skill_histogram,
            turns_without_skill: 2,
            skill_misfires: vec![],
            selector_version_drift: vec![],
            legacy_misfires_prevented: 2,
            spend: hadron_gluon::eval::SpendTotals::default(),
            cache_hit_ratio: Some(0.75),
            gate: hadron_gluon::eval::GateSummary {
                passed: 3,
                blocked: 1,
                pass_rate: Some(0.75),
                ..Default::default()
            },
            reliability: hadron_gluon::eval::RuntimeReliabilitySummary {
                turn_errors: 2,
                stream_error_retries: 4,
                quota_depleted_skips: 1,
                worktree_errors: 1,
                liveness_advisories: 3,
                evidence_claim_advisories: 5,
            },
        };

        let without_dream = format_eval_command_summary_with_scope(&report, None, None);
        assert!(!without_dream.trim_start().starts_with('@'));
        assert!(without_dream.contains("9 turn(s) · 42 event(s)"));
        assert!(without_dream.contains("1 double-wake(s) · 0 skill misfire(s) · 2 legacy misfire(s) prevented"));
        assert!(without_dream.contains("3/4 passed (75.0%) · cache hit ratio 75.0%"));
        assert!(without_dream.contains("2 turn error(s) · 4 stream retr(ies) · 1 quota skip(s) · 1 worktree error(s) · 3 Rule 1 / 5 evidence advisor(ies)"));
        assert!(without_dream.contains("`executing-plans` (4)"));
        assert!(without_dream.contains("no persisted summary yet"));

        let dream = hadron_lattice::dream::DreamSummary {
            schema_version: hadron_lattice::dream::DREAM_SUMMARY_SCHEMA_VERSION,
            notes_scanned: 18,
            notes_cleaned: 1,
            stale_worktrees_found: 2,
            orphan_notes: vec!["old-note".into()],
            dead_index_links: vec!["missing-note".into()],
            duplicate_index_slugs: vec![],
            cold_notes: vec![],
            timestamp: 1_700_000_000,
        };
        let with_dream = format_eval_command_summary_with_scope(&report, Some(&dream), None);
        assert!(!with_dream.trim_start().starts_with('@'));
        assert!(with_dream.contains("18 notes scanned · 1 dead link(s) · 0 duplicate slug(s) · 2 stale worktree(s) · 1 orphan(s)"));

        let scoped = format_eval_command_summary_with_scope(&report, None, Some(5));
        assert!(!scoped.trim_start().starts_with('@'));
        assert!(scoped.starts_with("Trajectory Evaluation (active + up to 5 recent archive(s)): 9 turn(s)"));
    }

    #[test]
    fn parse_eval_args_handles_current_recent_and_invalid_inputs() {
        assert_eq!(parse_eval_args(""), Ok(EvalCommandArgs::Current));
        assert_eq!(parse_eval_args("   "), Ok(EvalCommandArgs::Current));
        assert_eq!(parse_eval_args("1"), Ok(EvalCommandArgs::Recent(1)));
        assert_eq!(parse_eval_args("5"), Ok(EvalCommandArgs::Recent(5)));
        assert_eq!(parse_eval_args("50"), Ok(EvalCommandArgs::Recent(50)));
        assert_eq!(parse_eval_args("--recent 5"), Ok(EvalCommandArgs::Recent(5)));
        assert_eq!(parse_eval_args("--recent=10"), Ok(EvalCommandArgs::Recent(10)));
        assert_eq!(parse_eval_args("-r 3"), Ok(EvalCommandArgs::Recent(3)));

        for bad in ["0", "51", "-1", "--recent", "-r", "--recent 0", "--recent 51", "--recent=abc", "--foo 5", "abc", "5 10"] {
            let err = parse_eval_args(bad).expect_err(&format!("expected usage error for `{bad}`"));
            assert!(!err.trim_start().starts_with('@'), "usage notice must never wake quarks: {err}");
            assert!(err.contains("Usage: `/eval`"), "missing usage hint for `{bad}`: {err}");
        }
    }

    #[test]
    fn roster_cards_from_team_preserves_flavor_and_deny_skills() {
        let mut team = Team::default();
        let mut seat = Seat::cli(
            QuarkId::new("cli-agy"),
            "antigravity",
            "gemini-4-hydrogen-high",
            hadron_lattice::Flavor::Orchestrator,
        );
        seat.display_name = Some("Agy".to_string());
        seat.deny_skills = vec!["release".to_string()];
        team.quarks.push(seat);

        let cards = roster_cards_from_team(&team);
        assert_eq!(cards.len(), 1);
        assert_eq!(cards[0].id.as_str(), "cli-agy");
        assert_eq!(cards[0].display_name.as_deref(), Some("Agy"));
        assert_eq!(cards[0].flavor, hadron_lattice::Flavor::Orchestrator);
        assert_eq!(cards[0].deny_skills, vec!["release".to_string()]);
    }

    #[test]
    fn write_settle_adr_writes_file_on_success_and_reports_error_on_failure() {
        let tmp = tempfile::tempdir().unwrap();
        let (actor, msg) = write_settle_adr(tmp.path(), "2026-11-29", "Adopt SQLite for metadata");
        assert_eq!(actor, Actor::Human);
        assert!(msg.contains("Debate Settled"));
        assert!(msg.contains(".hadron/docs/adr/2026-11-29-adopt-sqlite-for-metadata.md"));
        let written = std::fs::read_to_string(
            tmp.path().join(".hadron/docs/adr/2026-11-29-adopt-sqlite-for-metadata.md"),
        )
        .expect("ADR file should be created");
        assert!(written.contains("Adopt SQLite for metadata"));

        // Block `.hadron/docs/adr` with a regular file so directory creation fails.
        let blocked = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(blocked.path().join(".hadron/docs")).unwrap();
        std::fs::write(blocked.path().join(".hadron/docs/adr"), "not a dir").unwrap();
        let (err_actor, err_msg) = write_settle_adr(blocked.path(), "2026-11-29", "Blocked Verdict");
        assert_eq!(err_actor, Actor::Gluon);
        assert!(err_msg.contains("Failed to save Architectural Decision Record"));
        assert!(!err_msg.contains("Debate Settled"));
    }

    #[test]
    fn newest_new_chat_row_ignores_trailing_status_row() {
        let now = chrono::Utc::now();
        let old_msg = crate::model::MessageRow {
            from: "human".into(),
            to: None,
            body: "do work".into(),
            kind_label: "message",
            usage: None,
            ts: now,
            legacy_used_tokens: None,
            turn: None,
            severity: None,
            receipt: None,
        };
        let gluon_err = crate::model::MessageRow {
            from: "gluon".into(),
            to: Some("orch".into()),
            body: "@orchestrator Quark `w2` turn errored: stream failed".into(),
            kind_label: "message",
            usage: None,
            ts: now,
            legacy_used_tokens: None,
            turn: None,
            severity: Some(hadron_lattice::Severity::Error),
            receipt: None,
        };
        let trailing_status = crate::model::MessageRow {
            from: "w2".into(),
            to: None,
            body: "error".into(),
            kind_label: "status",
            usage: None,
            ts: now,
            legacy_used_tokens: None,
            turn: None,
            severity: Some(hadron_lattice::Severity::Error),
            receipt: None,
        };
        let rows = vec![old_msg, gluon_err.clone(), trailing_status.clone()];
        let picked = newest_new_chat_row(&rows, 1).expect("must find newly-appended chat row");
        assert_eq!(picked, &gluon_err);

        let status_only = vec![rows[0].clone(), trailing_status];
        assert_eq!(newest_new_chat_row(&status_only, 1), None);
    }

    #[test]
    fn classify_chat_alert_treats_error_severity_as_urgent_error() {
        let now = chrono::Utc::now();
        let base_row = crate::model::MessageRow {
            from: "gluon".into(),
            to: Some("orch".into()),
            body: "@orchestrator Quark `w2` turn errored: boom".into(),
            kind_label: "message",
            usage: None,
            ts: now,
            legacy_used_tokens: None,
            turn: None,
            severity: Some(hadron_lattice::Severity::Error),
            receipt: None,
        };
        assert_eq!(
            classify_chat_alert(&base_row, false, &[]),
            Some(ChatAlert::Error {
                title: "Quark error".to_string()
            })
        );

        let mut quark_err = base_row.clone();
        quark_err.from = "opus".into();
        assert_eq!(
            classify_chat_alert(&quark_err, false, &[]),
            Some(ChatAlert::Error {
                title: "opus error".to_string()
            })
        );

        let mut normal_quark = base_row.clone();
        normal_quark.from = "opus".into();
        normal_quark.severity = None;
        normal_quark.body = "done".into();
        assert_eq!(
            classify_chat_alert(&normal_quark, false, &[]),
            Some(ChatAlert::TurnFinish {
                title: "opus finished turn".to_string()
            })
        );
        assert_eq!(
            classify_chat_alert(&normal_quark, true, &[]),
            Some(ChatAlert::Blocked {
                title: "opus needs approval".to_string()
            })
        );

        let mut human = base_row;
        human.from = "human".into();
        human.severity = None;
        assert_eq!(classify_chat_alert(&human, false, &[]), None);
    }

    #[test]
    fn gather_health_summary_counts_worktrees_and_reports_daemon_state() {
        let tmp = tempfile::tempdir().unwrap();
        let hadron_dir = tmp.path().join(".hadron");
        let field_path = hadron_dir.join("field.jsonl");
        let trees_dir = hadron_gluon::worktree::trees_dir(tmp.path());
        std::fs::create_dir_all(trees_dir.join("wt-alpha")).unwrap();
        std::fs::create_dir_all(trees_dir.join("wt-beta")).unwrap();
        std::fs::write(trees_dir.join("not-a-dir.txt"), "ignored").unwrap();
        std::fs::write(hadron_dir.join("gluon.lock"), "999999999").unwrap();

        let summary = gather_health_summary(&field_path, tmp.path());
        assert!(summary.contains("999999999"));
        assert!(summary.contains("2"));
    }

    #[test]
    fn clear_archived_sessions_handles_missing_happy_and_error_paths() {
        let tmp = tempfile::tempdir().unwrap();
        let missing = tmp.path().join("no-such-sessions");
        assert_eq!(clear_archived_sessions(&missing), Ok(0));

        let sessions_dir = tmp.path().join("sessions");
        std::fs::create_dir_all(sessions_dir.join("20261130_100000")).unwrap();
        std::fs::create_dir_all(sessions_dir.join("20261130_110000")).unwrap();
        std::fs::write(sessions_dir.join("keep-file.txt"), "not a dir").unwrap();

        assert_eq!(clear_archived_sessions(&sessions_dir), Ok(2));
        assert!(!sessions_dir.join("20261130_100000").exists());
        assert!(!sessions_dir.join("20261130_110000").exists());
        assert!(sessions_dir.join("keep-file.txt").exists());

        // Passing a regular file as sessions_dir propagates read_dir error.
        let blocked = sessions_dir.join("keep-file.txt");
        let err = clear_archived_sessions(&blocked).unwrap_err();
        assert!(err.contains("Failed to read sessions directory"));
    }

    #[test]
    fn export_session_markdown_writes_file_and_surfaces_io_errors() {
        let tmp = tempfile::tempdir().unwrap();
        let hadron_dir = tmp.path().join(".hadron");
        let sessions_dir = hadron_dir.join("sessions");
        let archived_dir = sessions_dir.join("20261130_090000");
        std::fs::create_dir_all(&archived_dir).unwrap();
        io::append_event(
            &archived_dir.join("field.jsonl"),
            &Event::new(
                Actor::Human,
                None,
                Kind::Message {
                    body: "hello export".to_string(),
                },
            ),
        )
        .unwrap();

        let ok = export_session_markdown(
            &hadron_dir,
            &sessions_dir,
            "20261130_090000",
            None,
            "20261130120000",
        )
        .expect("archived export should succeed");
        assert!(ok.contains("Exported"));
        let exported = hadron_dir
            .join("exports")
            .join("20261130_090000-20261130120000.md");
        let content = std::fs::read_to_string(&exported).unwrap();
        assert!(content.contains("hello export"));

        // Empty session surfaces clean error.
        let empty_err = export_session_markdown(
            &hadron_dir,
            &sessions_dir,
            "missing-session",
            None,
            "20261130120000",
        )
        .unwrap_err();
        assert!(empty_err.contains("No chat messages found"));

        // Blocking `exports` with a regular file surfaces create_dir_all error.
        let blocked_hadron = tmp.path().join("blocked-hadron");
        std::fs::create_dir_all(&blocked_hadron).unwrap();
        std::fs::write(blocked_hadron.join("exports"), "not a dir").unwrap();
        let row = crate::model::MessageRow {
            from: "human".into(),
            to: None,
            body: "msg".into(),
            kind_label: "message",
            usage: None,
            ts: chrono::Utc::now(),
            legacy_used_tokens: None,
            turn: None,
            severity: None,
            receipt: None,
        };
        let io_err = export_session_markdown(
            &blocked_hadron,
            &sessions_dir,
            "",
            Some(&[row]),
            "20261130120000",
        )
        .unwrap_err();
        assert!(io_err.contains("Failed to create exports directory"));
    }

    #[test]
    fn add_skill_to_repo_handles_inline_path_and_errors() {
        let tmp = tempfile::tempdir().unwrap();
        let ok = add_skill_to_repo(
            tmp.path(),
            crate::text::AddSkillSource::Inline {
                name: "quick-check".to_string(),
                content: "Always run tests first.".to_string(),
            },
        )
        .expect("inline skill write should succeed");
        assert!(ok.contains("quick-check.md"));
        let written = std::fs::read_to_string(tmp.path().join(".hadron/skills/quick-check.md")).unwrap();
        assert!(written.contains("name: quick-check"));
        assert!(written.contains("Always run tests first."));

        // Missing source file surfaces read error.
        let read_err = add_skill_to_repo(
            tmp.path(),
            crate::text::AddSkillSource::Path("nonexistent.md".to_string()),
        )
        .unwrap_err();
        assert!(read_err.contains("could not read"));

        // Blocked `.hadron/skills` surfaces create_dir_all error.
        let blocked = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(blocked.path().join(".hadron")).unwrap();
        std::fs::write(blocked.path().join(".hadron/skills"), "not a dir").unwrap();
        let dir_err = add_skill_to_repo(
            blocked.path(),
            crate::text::AddSkillSource::Inline {
                name: "my-skill".to_string(),
                content: "body".to_string(),
            },
        )
        .unwrap_err();
        assert!(dir_err.contains("Failed to create skills directory"));
    }

    #[test]
    fn learn_into_nucleus_writes_laws_notes_and_enforces_budget() {
        let tmp = tempfile::tempdir().unwrap();
        let hadron_dir = tmp.path().join(".hadron");

        let law_msg = learn_into_nucleus(
            &hadron_dir,
            "learn-std-model",
            "Always verify baseline first",
            4096,
        )
        .expect("learn-std-model should succeed");
        assert!(law_msg.contains("laws.md"));
        let laws = std::fs::read_to_string(hadron_dir.join("nucleus/laws.md")).unwrap();
        assert!(laws.contains("- Always verify baseline first"));

        let note_msg = learn_into_nucleus(
            &hadron_dir,
            "learn",
            "Keep UI render methods disk-free",
            4096,
        )
        .expect("learn should succeed");
        assert!(note_msg.contains("Pinned lesson"));
        let index = std::fs::read_to_string(hadron_dir.join("nucleus/index.md")).unwrap();
        assert!(index.contains("Keep UI render methods disk-free"));

        // Tiny budget refuses before writing note.
        let budget_err = learn_into_nucleus(
            &hadron_dir,
            "learn",
            "Another lesson that overflows budget",
            10,
        )
        .unwrap_err();
        assert!(budget_err.contains("refused"));
        assert!(budget_err.contains("10-byte budget"));
    }

    #[test]
    fn resume_archived_session_swaps_fields_and_surfaces_errors() {
        let tmp = tempfile::tempdir().unwrap();
        let hadron_dir = tmp.path().join(".hadron");
        let field_path = hadron_dir.join("field.jsonl");
        let sessions_dir = hadron_dir.join("sessions");
        let chosen_dir = sessions_dir.join("20261129_080000");
        std::fs::create_dir_all(&chosen_dir).unwrap();

        io::append_event(
            &field_path,
            &Event::new(
                Actor::Human,
                None,
                Kind::Message {
                    body: "current session message".to_string(),
                },
            ),
        )
        .unwrap();
        io::append_event(
            &chosen_dir.join("field.jsonl"),
            &Event::new(
                Actor::Human,
                None,
                Kind::Message {
                    body: "archived session message".to_string(),
                },
            ),
        )
        .unwrap();

        let roster = vec![crate::model::RosterRow {
            id: "acp-agy".to_string(),
            display_name: Some("agy".to_string()),
            state: hadron_lattice::QuarkState::Ground,
            mode: hadron_lattice::Mode::Bypass,
            mode_is_override: false,
            vendor: "google".to_string(),
            model: "gemini-2.5-pro".to_string(),
            flavor: None,
            transport: hadron_lattice::Transport::Acp,
            effort: None,
            enabled: true,
            adopted: true,
            tokens: 0,
            unknown_turns: 0,
        }];

        let outcome = resume_archived_session(
            &field_path,
            &sessions_dir,
            "20261129_080000",
            &roster,
            "20261130_180000",
        )
        .expect("resume should succeed");
        assert!(outcome.warning.is_none());
        assert!(!chosen_dir.exists(), "resumed archive dir should be removed");
        assert!(sessions_dir.join("20261130_180000/field.jsonl").exists());

        let live_events = io::read_events(&field_path).unwrap();
        assert!(live_events.iter().any(|e| matches!(
            &e.kind,
            Kind::Message { body } if body == "archived session message"
        )));
        assert!(live_events.iter().any(|e| matches!(&e.kind, Kind::Reboot)));

        // Unknown target surfaces clean error.
        let missing_err = resume_archived_session(
            &field_path,
            &sessions_dir,
            "does-not-exist",
            &roster,
            "20261130_180001",
        )
        .unwrap_err();
        assert!(missing_err.contains("No archived session matches"));
    }

    #[test]
    fn clear_session_in_order_resets_worktrees_before_field_write_and_daemon_wake() {
        let tmp = tempfile::tempdir().unwrap();
        let hadron_dir = tmp.path().join(".hadron");
        std::fs::create_dir_all(&hadron_dir).unwrap();
        let field_path = hadron_dir.join("field.jsonl");
        let session_id = "20261201_154500";
        let session_dir = hadron_dir.join("sessions").join(session_id);

        io::append_event(
            &field_path,
            &Event::new(
                Actor::Human,
                None,
                Kind::Message {
                    body: "pre-clear message".to_string(),
                },
            ),
        )
        .unwrap();

        let post_events = build_post_clear_events(session_id, hadron_lattice::Mode::Bypass, &[], None);
        let order = std::cell::RefCell::new(Vec::<&'static str>::new());

        let ok = clear_session_in_order(
            &field_path,
            &session_dir,
            session_id,
            &post_events,
            || {
                // During worktree reset, neither archive nor replacement has occurred yet.
                assert!(
                    !session_dir.join("field.jsonl").exists(),
                    "field must not be archived before worktree reset completes"
                );
                let pre = io::read_events(&field_path).unwrap();
                assert_eq!(pre.len(), 1);
                order.borrow_mut().push("reset");
            },
            |path| {
                assert_eq!(path, field_path.as_path());
                assert!(
                    session_dir.join("field.jsonl").exists(),
                    "field must be archived before daemon wake"
                );
                let live = io::read_events(&field_path).unwrap();
                assert!(live.iter().any(|e| matches!(
                    &e.kind,
                    Kind::Command { cmd, .. } if cmd == "/clear"
                )));
                order.borrow_mut().push("wake");
            },
        );

        assert!(ok);
        assert_eq!(*order.borrow(), vec!["reset", "wake"]);

        // Failure path: colliding session_dir path makes clear fail, skipping wake and returning false.
        let blocked_session_dir = hadron_dir.join("blocked-session-file");
        std::fs::write(&blocked_session_dir, "not a dir").unwrap();
        let fail_order = std::cell::RefCell::new(Vec::<&'static str>::new());
        let ok_fail = clear_session_in_order(
            &field_path,
            &blocked_session_dir,
            "20261201_154501",
            &post_events,
            || fail_order.borrow_mut().push("reset"),
            |_| fail_order.borrow_mut().push("wake"),
        );
        assert!(!ok_fail);
        assert_eq!(*fail_order.borrow(), vec!["reset"]);
    }

    #[test]
    fn sync_nucleus_notes_persists_bidirectionally_and_preserves_existing() {
        let tmp = tempfile::tempdir().unwrap();
        let local_dir = tmp.path().join("local").join("notes");
        let global_dir = tmp.path().join("global").join("notes");
        std::fs::create_dir_all(&local_dir).unwrap();
        std::fs::create_dir_all(&global_dir).unwrap();

        // Shared note exists in both with differing content — both must remain intact.
        std::fs::write(local_dir.join("shared.md"), "local shared body").unwrap();
        std::fs::write(global_dir.join("shared.md"), "global shared body").unwrap();
        // Local-only and global-only notes.
        std::fs::write(local_dir.join("local-only.md"), "from local").unwrap();
        std::fs::write(global_dir.join("global-only.md"), "from global").unwrap();
        // Subdirectories and non-.md files must be ignored.
        std::fs::create_dir_all(local_dir.join("nested.md")).unwrap();
        std::fs::write(local_dir.join("scratch.txt"), "ignore me").unwrap();
        std::fs::write(global_dir.join("stale.tmp"), "ignore tmp").unwrap();

        let outcome = sync_nucleus_notes(&local_dir, &global_dir);
        assert!(outcome.errors.is_empty(), "unexpected errors: {:?}", outcome.errors);
        assert_eq!(outcome.merged_count, 3);
        assert_eq!(outcome.new_local, 1);
        assert_eq!(outcome.new_global, 1);
        assert_eq!(outcome.written_local, 1);
        assert_eq!(outcome.written_global, 1);

        assert_eq!(
            std::fs::read_to_string(local_dir.join("global-only.md")).unwrap(),
            "from global"
        );
        assert_eq!(
            std::fs::read_to_string(global_dir.join("local-only.md")).unwrap(),
            "from local"
        );
        assert_eq!(
            std::fs::read_to_string(local_dir.join("shared.md")).unwrap(),
            "local shared body"
        );
        assert_eq!(
            std::fs::read_to_string(global_dir.join("shared.md")).unwrap(),
            "global shared body"
        );
        assert!(!global_dir.join("scratch.txt").exists());
        assert!(!global_dir.join("nested.md").exists());
        assert!(!local_dir.join("stale.tmp").exists());

        // Missing destination dir is created automatically, and zero leftover .tmp files remain.
        let fresh_global = tmp.path().join("fresh-global").join("notes");
        let second = sync_nucleus_notes(&local_dir, &fresh_global);
        assert!(second.errors.is_empty(), "unexpected errors: {:?}", second.errors);
        assert_eq!(second.written_global, 3);
        assert!(fresh_global.join("local-only.md").exists());
        for dir in [&local_dir, &global_dir, &fresh_global] {
            let tmps: Vec<_> = std::fs::read_dir(dir)
                .unwrap()
                .filter_map(Result::ok)
                .filter(|e| {
                    let name = e.file_name().to_string_lossy().to_string();
                    name.ends_with(".tmp") && name != "stale.tmp"
                })
                .collect();
            assert!(tmps.is_empty(), "leftover temp files in {}: {tmps:?}", dir.display());
        }

        // Error path: target directory is an existing regular file.
        let blocked_global = tmp.path().join("not-a-dir");
        std::fs::write(&blocked_global, "blocker").unwrap();
        let err_outcome = sync_nucleus_notes(&local_dir, &blocked_global);
        assert!(!err_outcome.errors.is_empty());
        let report = format_nucleus_sync_report(&err_outcome);
        assert!(report.contains("Errors ("));
    }

    #[test]
    fn resolve_replay_target_handles_live_full_prefix_and_missing_ids() {
        let ev1 = Event::new(Actor::Human, None, Kind::Message { body: "one".into() });
        let ev2 = Event::new(Actor::Gluon, None, Kind::Message { body: "two".into() });
        let events = vec![ev1.clone(), ev2.clone()];

        assert_eq!(resolve_replay_target(&events, "").unwrap(), None);
        assert_eq!(resolve_replay_target(&events, "live").unwrap(), None);
        assert_eq!(resolve_replay_target(&events, "LIVE").unwrap(), None);

        let full = ev1.id.to_string();
        assert_eq!(
            resolve_replay_target(&events, &full).unwrap(),
            Some((full.clone(), ev1.ts))
        );

        let prefix_len = (0..full.len())
            .find(|&n| n >= 4 && !ev2.id.to_string().starts_with(&full[..n]))
            .unwrap_or(full.len());
        let lower_prefix = full[..prefix_len].to_ascii_lowercase();
        assert_eq!(
            resolve_replay_target(&events, &lower_prefix).unwrap(),
            Some((full, ev1.ts))
        );

        let missing = resolve_replay_target(&events, "00000000000000000000000000").unwrap_err();
        assert!(missing.contains("not found"));
    }

    #[test]
    fn fork_field_session_writes_resumable_archive_and_rejects_missing_event() {
        let tmp = tempfile::tempdir().unwrap();
        let sessions_dir = tmp.path().join("sessions");
        let ev1 = Event::new(Actor::Human, None, Kind::Message { body: "first".into() });
        let ev2 = Event::new(Actor::Human, None, Kind::Message { body: "second".into() });
        let ev3 = Event::new(Actor::Human, None, Kind::Message { body: "third".into() });
        let ev3_id = ev3.id.to_string();
        let events = vec![ev1.clone(), ev2.clone(), ev3];

        let missing = fork_field_session(&sessions_dir, &events, "00000000").unwrap_err();
        assert!(missing.contains("not found"));

        let ev2_id = ev2.id.to_string();
        let unique_len = (1..=ev2_id.len())
            .find(|&n| {
                !ev1.id.to_string().starts_with(&ev2_id[..n])
                    && !ev3_id.starts_with(&ev2_id[..n])
            })
            .unwrap_or(ev2_id.len());
        let fork = fork_field_session(&sessions_dir, &events, &ev2_id[..unique_len]).unwrap();
        assert_eq!(fork.event_count, 2);
        let fork_field = sessions_dir.join(&fork.fork_id).join("field.jsonl");
        assert!(fork_field.exists());

        let persisted = io::read_events(&fork_field).unwrap();
        assert_eq!(persisted.len(), 3);
        assert_eq!(persisted[0].id, ev1.id);
        assert_eq!(persisted[1].id, ev2.id);
        assert!(matches!(
            (&persisted[2].from, &persisted[2].to, &persisted[2].kind),
            (Actor::Gluon, None, Kind::SessionName { name }) if name == &fork.name
        ));

        let listed = crate::model::list_sessions(&sessions_dir);
        assert!(listed
            .iter()
            .any(|s| s.id == fork.fork_id && s.name.as_deref() == Some(fork.name.as_str())));
    }

    #[test]
    fn execute_clip_command_round_trips_and_clears() {
        let tmp = tempfile::tempdir().unwrap();
        assert!(execute_clip_command(tmp.path(), "list").contains("empty"));
        assert!(execute_clip_command(tmp.path(), "put api_url https://example.test").contains("Stored clip `api_url`"));
        assert!(execute_clip_command(tmp.path(), "get api_url").contains("https://example.test"));
        assert!(execute_clip_command(tmp.path(), "list").contains("`api_url`"));
        assert!(execute_clip_command(tmp.path(), "clear").contains("Cleared 1 clip"));
    }

    #[test]
    fn execute_schedule_command_and_run_skip_round_trip() {
        let tmp = tempfile::tempdir().unwrap();
        let add_out = execute_schedule_command(tmp.path(), "add nightly @daily Run nightly check");
        assert!(add_out.contains("Scheduled task `nightly` saved"));

        let list_out = execute_schedule_command(tmp.path(), "list");
        assert!(list_out.contains("`nightly`"));

        let dis_out = execute_schedule_command(tmp.path(), "disable nightly");
        assert!(dis_out.contains("disabled"));

        let run_out = execute_run_scheduled_job(tmp.path(), "nightly");
        assert_eq!(run_out.cleared_overdue_id.as_deref(), Some("nightly"));
        assert!(run_out.message.contains("Run nightly check"));

        let skip_out = execute_skip_scheduled_job(tmp.path(), "nightly");
        assert_eq!(skip_out.cleared_overdue_id.as_deref(), Some("nightly"));
        assert!(skip_out.message.contains("skipped"));

        let rm_out = execute_schedule_command(tmp.path(), "remove nightly");
        assert!(rm_out.contains("removed"));
    }

    #[test]
    fn format_baseline_outcome_reports_spawn_error_as_failure() {
        let msg = format_baseline_outcome(Err("No such file or directory".to_string()));
        assert!(msg.contains("FAILED"), "spawn error must report FAILED: {msg}");
        assert!(msg.contains("No such file or directory"));
        assert!(
            !msg.contains("0 failing tests"),
            "spawn error must never report false-green 0 failing tests: {msg}"
        );
    }

    #[test]
    fn format_baseline_outcome_reports_compile_error_nonzero_exit_as_failure() {
        let stderr = "\
   Compiling hadron-chamber v0.33.65
error[E0425]: cannot find value `missing_ident` in this scope
  --> crates/hadron-chamber/src/app/actions.rs:10:5
error: could not compile `hadron` (lib test) due to 1 previous error
";
        let msg = format_baseline_outcome(Ok((false, Some(101), stderr.to_string())));
        assert!(msg.contains("FAILED"), "compile error must report FAILED: {msg}");
        assert!(msg.contains("exit 101"), "exit code should be surfaced: {msg}");
        assert!(
            msg.contains("error[E0425]"),
            "compiler diagnostic line should be surfaced: {msg}"
        );
        assert!(
            !msg.contains("Workspace baseline verified"),
            "compile error must never claim baseline verified: {msg}"
        );
    }

    #[test]
    fn format_baseline_outcome_reports_passing_and_known_failures() {
        let pass_msg = format_baseline_outcome(Ok((
            true,
            Some(0),
            "test a::ok ... ok\ntest result: ok. 1 passed; 0 failed;\n".to_string(),
        )));
        assert!(pass_msg.contains("Workspace baseline verified: 0 failing tests."));

        let fail_msg = format_baseline_outcome(Ok((
            false,
            Some(101),
            "test legacy::broken ... FAILED\ntest result: FAILED. 0 passed; 1 failed;\n"
                .to_string(),
        )));
        assert!(fail_msg.contains("Known failing tests: 1"));
        assert!(fail_msg.contains("Workspace baseline contains pre-existing failures"));
    }

    #[test]
    fn build_baseline_command_spec_applies_limits_wsl_wrapping_and_test_threads() {
        let env_val = |spec: &BaselineCommandSpec, key: &str| -> Option<String> {
            spec.env
                .iter()
                .find(|(k, _)| k == key)
                .map(|(_, v)| v.clone())
        };

        let wsl_repo = std::path::Path::new(r"\\wsl.localhost\Ubuntu\home\dev\hadron");
        let wsl_target = std::path::Path::new(r"\\wsl.localhost\Ubuntu\home\dev\hadron\target");
        let auto_team = Team::default();
        let auto_threads = hadron_lattice::default_auto_test_max_threads().to_string();
        let wsl_spec = build_baseline_command_spec(wsl_repo, Some(wsl_target), &auto_team);
        assert_eq!(wsl_spec.program, "wsl.exe");
        assert!(wsl_spec.low_priority);
        assert!(wsl_spec.args.contains(&"--exec".to_string()));
        assert!(wsl_spec.args.contains(&format!("--test-threads={auto_threads}")));
        assert_eq!(env_val(&wsl_spec, "CARGO_INCREMENTAL").as_deref(), Some("0"));
        assert_eq!(
            env_val(&wsl_spec, "HADRON_TEST_LOW_PRIORITY").as_deref(),
            Some("1")
        );
        assert_eq!(
            env_val(&wsl_spec, "CARGO_BUILD_JOBS").as_deref(),
            Some(auto_threads.as_str())
        );
        assert_eq!(
            env_val(&wsl_spec, "RUST_TEST_THREADS").as_deref(),
            Some(auto_threads.as_str())
        );
        assert_eq!(
            env_val(&wsl_spec, "RAYON_NUM_THREADS").as_deref(),
            Some(auto_threads.as_str())
        );
        assert_eq!(
            env_val(&wsl_spec, "CARGO_TARGET_DIR").as_deref(),
            Some("/home/dev/hadron/target")
        );
        let wslenv = wsl_spec
            .wslenv
            .expect("WSLENV must be set when running under WSL");
        for key in [
            "CARGO_INCREMENTAL/u",
            "HADRON_TEST_LOW_PRIORITY/u",
            "CARGO_BUILD_JOBS/u",
            "RUST_TEST_THREADS/u",
            "RAYON_NUM_THREADS/u",
            "CARGO_TARGET_DIR/u",
        ] {
            assert!(wslenv.contains(key), "WSLENV missing {key}: {wslenv}");
        }

        let native_repo = std::path::Path::new("/home/dev/hadron");
        let native_target = std::path::Path::new("/home/dev/hadron/target");
        let mut uncapped_team = Team::default();
        uncapped_team.test_low_priority = Some(false);
        uncapped_team.test_max_threads = Some(0);
        let uncapped_spec =
            build_baseline_command_spec(native_repo, Some(native_target), &uncapped_team);
        assert_eq!(uncapped_spec.program, "cargo");
        assert!(!uncapped_spec.low_priority);
        assert_eq!(uncapped_spec.wslenv, None);
        assert_eq!(uncapped_spec.args, vec!["test", "--workspace"]);
        assert_eq!(
            env_val(&uncapped_spec, "CARGO_INCREMENTAL").as_deref(),
            Some("0")
        );
        assert_eq!(
            env_val(&uncapped_spec, "HADRON_TEST_LOW_PRIORITY").as_deref(),
            Some("0")
        );
        assert_eq!(env_val(&uncapped_spec, "CARGO_BUILD_JOBS"), None);
        assert_eq!(env_val(&uncapped_spec, "RUST_TEST_THREADS"), None);
        assert_eq!(env_val(&uncapped_spec, "RAYON_NUM_THREADS"), None);
        assert_eq!(
            env_val(&uncapped_spec, "CARGO_TARGET_DIR").as_deref(),
            Some("/home/dev/hadron/target")
        );
    }

    #[test]
    fn reset_energy_ledger_clears_rows_and_surfaces_sqlite_errors() {
        let tmp = tempfile::tempdir().unwrap();
        let missing_dir_db = tmp.path().join("nonexistent-dir").join("ledger.db");
        let open_err = reset_energy_ledger(&missing_dir_db, None, "all seats").unwrap_err();
        assert!(
            open_err.contains("Failed to open token usage ledger"),
            "open failure must be surfaced: {open_err}"
        );

        let no_table_db = tmp.path().join("empty.db");
        {
            let _conn = rusqlite::Connection::open(&no_table_db).unwrap();
        }
        let exec_err = reset_energy_ledger(&no_table_db, Some("acp-agy"), "`acp-agy`").unwrap_err();
        assert!(
            exec_err.contains("Failed to reset token usage ledger"),
            "missing table error must be surfaced: {exec_err}"
        );

        let db_path = tmp.path().join("ledger.db");
        let conn = rusqlite::Connection::open(&db_path).unwrap();
        conn.execute(
            "CREATE TABLE usage (quark_id TEXT PRIMARY KEY, used_tokens INTEGER NOT NULL)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO usage (quark_id, used_tokens) VALUES (?1, ?2), (?3, ?4)",
            rusqlite::params!["acp-agy", 1000_i64, "cli-claude", 2000_i64],
        )
        .unwrap();
        drop(conn);

        let single_ok = reset_energy_ledger(&db_path, Some("acp-agy"), "`acp-agy`").unwrap();
        assert!(single_ok.contains("Reset token usage ledger for `acp-agy`"));
        assert!(single_ok.contains("1 record(s) cleared"));

        let conn = rusqlite::Connection::open(&db_path).unwrap();
        let remaining: i64 = conn
            .query_row("SELECT COUNT(*) FROM usage", [], |r| r.get(0))
            .unwrap();
        assert_eq!(remaining, 1);
        drop(conn);

        let all_ok = reset_energy_ledger(&db_path, None, "all seats").unwrap();
        assert!(all_ok.contains("Reset token usage ledger for all seats"));
        assert!(all_ok.contains("1 record(s) cleared"));

        let conn = rusqlite::Connection::open(&db_path).unwrap();
        let remaining_after: i64 = conn
            .query_row("SELECT COUNT(*) FROM usage", [], |r| r.get(0))
            .unwrap();
        assert_eq!(remaining_after, 0);
    }

    #[test]
    fn perform_clear_field_with_events_surfaces_pre_clear_append_error() {
        let tmp = tempfile::tempdir().unwrap();
        let missing_parent_field = tmp.path().join("missing").join("field.jsonl");
        let session_dir = tmp.path().join("sessions").join("20261203_000000");
        let err = perform_clear_field_with_events(
            &missing_parent_field,
            &session_dir,
            "20261203_000000",
            &[],
        )
        .unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::NotFound);
    }

    #[test]
    fn perform_clear_field_with_events_stamps_inferred_name_without_overwriting_explicit() {
        let tmp = tempfile::tempdir().unwrap();
        let hadron_dir = tmp.path().join(".hadron");
        std::fs::create_dir_all(&hadron_dir).unwrap();

        // 1. Unnamed substantive session gets an inferred Gluon SessionName stamped before archive.
        let field_unnamed = hadron_dir.join("field_unnamed.jsonl");
        io::append_event(
            &field_unnamed,
            &Event::new(
                Actor::Human,
                None,
                Kind::Message {
                    body: "@orchestrator Fix session naming across chamber archives".to_string(),
                },
            ),
        )
        .unwrap();
        let session_unnamed = hadron_dir.join("sessions").join("20261206_070000");
        perform_clear_field_with_events(&field_unnamed, &session_unnamed, "20261206_070000", &[])
            .unwrap();
        let archived = io::read_events(&session_unnamed.join("field.jsonl")).unwrap();
        let stamped: Vec<&Event> = archived
            .iter()
            .filter(|e| matches!(e.kind, Kind::SessionName { .. }))
            .collect();
        assert_eq!(stamped.len(), 1);
        assert_eq!(stamped[0].from, Actor::Gluon);
        assert_eq!(stamped[0].to, None);
        assert_eq!(
            hadron_lattice::explicit_session_name(&archived).as_deref(),
            Some("Fix session naming across chamber archives")
        );

        // 2. Explicitly named session keeps its existing SessionName with no extra event appended.
        let field_named = hadron_dir.join("field_named.jsonl");
        io::append_event(
            &field_named,
            &Event::new(
                Actor::Human,
                None,
                Kind::Message {
                    body: "@orchestrator Fix session naming across chamber archives".to_string(),
                },
            ),
        )
        .unwrap();
        io::append_event(
            &field_named,
            &Event::new(
                Actor::Human,
                None,
                Kind::SessionName {
                    name: "Manual Custom Title".to_string(),
                },
            ),
        )
        .unwrap();
        let session_named = hadron_dir.join("sessions").join("20261206_080000");
        perform_clear_field_with_events(&field_named, &session_named, "20261206_080000", &[])
            .unwrap();
        let archived_named = io::read_events(&session_named.join("field.jsonl")).unwrap();
        let named_events: Vec<&Event> = archived_named
            .iter()
            .filter(|e| matches!(e.kind, Kind::SessionName { .. }))
            .collect();
        assert_eq!(named_events.len(), 1);
        assert_eq!(
            hadron_lattice::explicit_session_name(&archived_named).as_deref(),
            Some("Manual Custom Title")
        );
    }

    #[test]
    fn read_nucleus_note_for_command_rejects_traversal_and_reads_valid_note() {
        let tmp = tempfile::tempdir().unwrap();
        let nucleus_dir = tmp.path().join(".hadron").join("nucleus");
        std::fs::create_dir_all(nucleus_dir.join("notes")).unwrap();
        std::fs::write(nucleus_dir.join("secret.md"), "TOP SECRET").unwrap();
        std::fs::write(nucleus_dir.join("notes").join("valid-note.md"), "Valid lesson body")
            .unwrap();

        for bad in ["../secret", "a/b", ".hidden", "", "foo..bar"] {
            let msg = read_nucleus_note_for_command(tmp.path(), bad);
            assert!(
                msg.contains("could not be read"),
                "expected rejection message for {bad:?}, got: {msg}"
            );
            assert!(
                !msg.contains("TOP SECRET"),
                "traversal slug {bad:?} leaked file outside notes/: {msg}"
            );
        }

        let ok = read_nucleus_note_for_command(tmp.path(), "valid-note");
        assert_eq!(ok, "Valid lesson body");
    }

    #[test]
    fn radar_helpers_reject_unsafe_git_refs_and_traversal_quark_ids() {
        let tmp = tempfile::tempdir().unwrap();
        for bad_ref in ["", "--output=/tmp/pwn", "main:HEAD", "bad ref", "a..b", "-flag", "/abs"] {
            let err = collect_drift_diff_for_radar(tmp.path(), bad_ref).unwrap_err();
            assert!(
                err.contains("unsafe base git ref"),
                "expected unsafe base git ref rejection for {bad_ref:?}, got: {err}"
            );
        }

        for bad_quark in ["", "../escape", "a/b", ".hidden", "foo..bar"] {
            let err = resolve_radar_check_path(tmp.path(), bad_quark).unwrap_err();
            assert!(
                err.contains("invalid quark id"),
                "expected invalid quark id rejection for {bad_quark:?}, got: {err}"
            );
        }

        let fallback = resolve_radar_check_path(tmp.path(), "acp-agy").unwrap();
        assert_eq!(fallback, tmp.path());
    }

    #[test]
    fn prefs_save_coordinator_skips_stale_generations_and_coalesces_concurrent_writes() {
        let tmp = tempfile::tempdir().unwrap();
        let prefs_path = tmp.path().join("chamber.json");
        let coord = PrefsSaveCoordinator::new();

        // Out-of-order execution: newer generation finishes first; older generation must skip.
        let mut stale = ChamberPrefs::default();
        stale.roster_width = 200.0;
        let mut newer = ChamberPrefs::default();
        newer.roster_width = 340.0;

        let gen1 = coord.next_generation();
        let gen2 = coord.next_generation();
        assert!(coord
            .save_if_latest(gen2, || config::save_to(&prefs_path, &newer))
            .unwrap());

        let mut stale_invoked = false;
        let stale_wrote = coord
            .save_if_latest(gen1, || {
                stale_invoked = true;
                config::save_to(&prefs_path, &stale)
            })
            .unwrap();
        assert!(!stale_wrote);
        assert!(!stale_invoked, "superseded generation must be skipped before touching disk");
        assert_eq!(config::load_from(&prefs_path).roster_width, 340.0);

        // Concurrent serialization & coalescing: gen3 holds write_lock while gen4 and gen5 arrive.
        let coord = std::sync::Arc::new(PrefsSaveCoordinator::new());
        let (entered_tx, entered_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();

        let mut p3 = ChamberPrefs::default();
        p3.roster_width = 210.0;
        let mut p4 = ChamberPrefs::default();
        p4.roster_width = 220.0;
        let mut p5 = ChamberPrefs::default();
        p5.roster_width = 390.0;

        let gen3 = coord.next_generation();
        let c3 = std::sync::Arc::clone(&coord);
        let path3 = prefs_path.clone();
        let t3 = std::thread::spawn(move || {
            c3.save_if_latest(gen3, || {
                entered_tx.send(()).unwrap();
                release_rx.recv().unwrap();
                config::save_to(&path3, &p3)
            })
            .unwrap()
        });

        entered_rx.recv().unwrap();

        let gen4 = coord.next_generation();
        let gen5 = coord.next_generation();
        let c4 = std::sync::Arc::clone(&coord);
        let path4 = prefs_path.clone();
        let t4 = std::thread::spawn(move || {
            c4.save_if_latest(gen4, || config::save_to(&path4, &p4))
                .unwrap()
        });
        let c5 = std::sync::Arc::clone(&coord);
        let path5 = prefs_path.clone();
        let t5 = std::thread::spawn(move || {
            c5.save_if_latest(gen5, || config::save_to(&path5, &p5))
                .unwrap()
        });

        release_tx.send(()).unwrap();
        assert!(t3.join().unwrap(), "gen3 was latest when it acquired the write lock");
        assert!(!t4.join().unwrap(), "gen4 was superseded by gen5 and must coalesce");
        assert!(t5.join().unwrap(), "gen5 must serialize after gen3 and persist last");
        assert_eq!(config::load_from(&prefs_path).roster_width, 390.0);
    }

    #[test]
    fn team_save_coordinator_isolates_lanes_coalesces_and_propagates_errors() {
        let tmp = tempfile::tempdir().unwrap();
        let repo_path = tmp.path().join("repo-team.json");
        let global_path = tmp.path().join("global-team.json");
        let coord = std::sync::Arc::new(TeamSaveCoordinator::new());

        let mut repo_stale = hadron_lattice::Team::default();
        repo_stale.quarks.push(hadron_lattice::Seat::cli(
            QuarkId::new("stale-worker"),
            "claude",
            "claude-sonnet-4-6",
            hadron_lattice::Flavor::Worker,
        ));
        let mut repo_newer = hadron_lattice::Team::default();
        repo_newer.quarks.push(hadron_lattice::Seat::cli(
            QuarkId::new("newer-worker"),
            "claude",
            "claude-opus-4-6",
            hadron_lattice::Flavor::Worker,
        ));
        let mut global_team = hadron_lattice::Team::default();
        global_team.quarks.push(hadron_lattice::Seat::cli(
            QuarkId::new("global-worker"),
            "agy",
            "gemini-4-carbon",
            hadron_lattice::Flavor::Worker,
        ));

        // Advancing repo lane must not skip or block global lane, and stale repo gen must skip.
        let r_gen1 = coord.next_generation(TeamSaveLane::Repo);
        let r_gen2 = coord.next_generation(TeamSaveLane::Repo);
        let g_gen1 = coord.next_generation(TeamSaveLane::Global);

        assert!(coord
            .save_if_latest(TeamSaveLane::Repo, r_gen2, || {
                hadron_lattice::save_team(&repo_path, &repo_newer)
            })
            .unwrap());
        let mut r_stale_invoked = false;
        assert!(!coord
            .save_if_latest(TeamSaveLane::Repo, r_gen1, || {
                r_stale_invoked = true;
                hadron_lattice::save_team(&repo_path, &repo_stale)
            })
            .unwrap());
        assert!(!r_stale_invoked, "superseded repo write must be skipped");
        assert!(coord
            .save_if_latest(TeamSaveLane::Global, g_gen1, || {
                hadron_lattice::save_team(&global_path, &global_team)
            })
            .unwrap());

        assert_eq!(
            hadron_lattice::load_team(&repo_path).quarks[0].id.as_str(),
            "newer-worker"
        );
        assert_eq!(
            hadron_lattice::load_team(&global_path).quarks[0].id.as_str(),
            "global-worker"
        );

        // Concurrent coalescing while repo lane write lock is held (global lane stays unblocked).
        let (entered_tx, entered_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let r_gen3 = coord.next_generation(TeamSaveLane::Repo);
        let c3 = std::sync::Arc::clone(&coord);
        let p3 = repo_path.clone();
        let t3_team = repo_stale.clone();
        let t3 = std::thread::spawn(move || {
            c3.save_if_latest(TeamSaveLane::Repo, r_gen3, || {
                entered_tx.send(()).unwrap();
                release_rx.recv().unwrap();
                hadron_lattice::save_team(&p3, &t3_team)
            })
            .unwrap()
        });
        entered_rx.recv().unwrap();

        let r_gen4 = coord.next_generation(TeamSaveLane::Repo);
        let r_gen5 = coord.next_generation(TeamSaveLane::Repo);
        let c4 = std::sync::Arc::clone(&coord);
        let p4 = repo_path.clone();
        let t4_team = repo_stale;
        let t4 = std::thread::spawn(move || {
            c4.save_if_latest(TeamSaveLane::Repo, r_gen4, || {
                hadron_lattice::save_team(&p4, &t4_team)
            })
            .unwrap()
        });
        let c5 = std::sync::Arc::clone(&coord);
        let p5 = repo_path.clone();
        let t5_team = repo_newer.clone();
        let t5 = std::thread::spawn(move || {
            c5.save_if_latest(TeamSaveLane::Repo, r_gen5, || {
                hadron_lattice::save_team(&p5, &t5_team)
            })
            .unwrap()
        });
        // Independent global lane writes immediately even while repo lane holds write_lock.
        let g_gen2 = coord.next_generation(TeamSaveLane::Global);
        assert!(coord
            .save_if_latest(TeamSaveLane::Global, g_gen2, || {
                hadron_lattice::save_team(&global_path, &global_team)
            })
            .unwrap());

        release_tx.send(()).unwrap();
        assert!(t3.join().unwrap());
        assert!(!t4.join().unwrap(), "r_gen4 superseded by r_gen5");
        assert!(t5.join().unwrap());
        assert_eq!(
            hadron_lattice::load_team(&repo_path).quarks[0].id.as_str(),
            "newer-worker"
        );

        // Error propagation: failing write returns Err and does not consume later retries.
        let err_gen = coord.next_generation(TeamSaveLane::Repo);
        let err = coord
            .save_if_latest(TeamSaveLane::Repo, err_gen, || {
                Err(std::io::Error::new(
                    std::io::ErrorKind::PermissionDenied,
                    "disk full",
                ))
            })
            .unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::PermissionDenied);

        let retry_gen = coord.next_generation(TeamSaveLane::Repo);
        assert!(coord
            .save_if_latest(TeamSaveLane::Repo, retry_gen, || {
                hadron_lattice::save_team(&repo_path, &repo_newer)
            })
            .unwrap());
    }

    #[test]
    fn schedule_add_command_refuses_to_overwrite_corrupt_schedules_json() {
        let tmp = tempfile::tempdir().unwrap();
        let sched_dir = tmp.path().join(".hadron").join("schedules");
        std::fs::create_dir_all(&sched_dir).unwrap();
        let corrupt = "{not valid json";
        let sched_file = sched_dir.join("schedules.json");
        std::fs::write(&sched_file, corrupt).unwrap();

        let msg = execute_schedule_command(
            tmp.path(),
            "add daily \"0 9 * * *\" \"Run daily audit\"",
        );
        assert!(
            msg.contains("Failed to load schedules.json"),
            "unexpected message: {msg}"
        );
        assert_eq!(std::fs::read_to_string(&sched_file).unwrap(), corrupt);
        assert!(
            !sched_dir.join("tasks").join("daily").join("TASK.md").exists(),
            "corrupt schedules.json must abort before writing TASK.md"
        );
    }

    #[test]
    fn format_repl_result_renders_each_variant_concisely() {
        assert_eq!(format_repl_result(crate::model::ReplResult::Empty), None);
        assert_eq!(
            format_repl_result(crate::model::ReplResult::NucleusQuery(vec![])),
            Some("No matching nucleus notes found.".to_string())
        );
        assert_eq!(
            format_repl_result(crate::model::ReplResult::NucleusQuery(vec![
                "a.md".into(),
                "b.md".into(),
            ])),
            Some("Matching notes (2):\na.md\nb.md".to_string())
        );
        assert_eq!(
            format_repl_result(crate::model::ReplResult::ToolCall {
                tool: "grep".into(),
                output: "OK".into(),
            }),
            Some("[grep]: OK".to_string())
        );
    }

    #[test]
    fn upsert_custom_theme_in_cache_disambiguates_and_updates_without_disk_io() {
        let mut cache = Vec::new();
        let mut t1 = config::ThemeDefinition::preset_obsidian();
        t1.id = "custom-1".to_string();
        t1.name = theme::next_available_theme_name("Custom Obsidian Neutral", &cache);
        assert_eq!(t1.name, "Custom Obsidian Neutral");
        assert!(upsert_custom_theme_in_cache(&mut cache, t1.clone()));
        assert!(!upsert_custom_theme_in_cache(&mut cache, t1.clone()));

        let mut t2 = config::ThemeDefinition::preset_obsidian();
        t2.id = "custom-2".to_string();
        t2.name = theme::next_available_theme_name("Custom Obsidian Neutral", &cache);
        assert_eq!(t2.name, "Custom Obsidian Neutral 2");
        assert!(upsert_custom_theme_in_cache(&mut cache, t2));
        assert_eq!(cache.len(), 2);

        let mut renamed = t1;
        renamed.name = "Alpha Theme".to_string();
        assert!(upsert_custom_theme_in_cache(&mut cache, renamed));
        assert_eq!(cache[0].name, "Alpha Theme");
        assert_eq!(cache[1].name, "Custom Obsidian Neutral 2");
    }
}

/// Notification classification for a newly appended chat row in [`Chamber::sync_view`].
#[derive(Debug, Clone, PartialEq, Eq)]
enum ChatAlert {
    Error { title: String },
    Blocked { title: String },
    TurnFinish { title: String },
}

/// Return the newest newly-appended chat row (`is_chat()`) after `old_log_count`,
/// ignoring trailing non-chat rows such as `status: error` emitted milliseconds later.
fn newest_new_chat_row<'a>(
    messages: &'a [crate::model::MessageRow],
    old_log_count: usize,
) -> Option<&'a crate::model::MessageRow> {
    messages.get(old_log_count..)?.iter().rfind(|m| m.is_chat())
}

/// Classify a newly-appended autonomous chat row into an urgent error, approval-blocked,
/// or normal turn-finish alert.
fn classify_chat_alert(
    msg: &crate::model::MessageRow,
    pending_permission: bool,
    roster: &[crate::model::RosterRow],
) -> Option<ChatAlert> {
    if msg.from == "human" {
        return None;
    }
    if msg.severity == Some(hadron_lattice::Severity::Error) {
        let title = if msg.from == "gluon" {
            "Quark error".to_string()
        } else {
            format!("{} error", msg.from)
        };
        return Some(ChatAlert::Error { title });
    }
    let is_ask = pending_permission
        || msg.kind_label == "gate"
        || msg.body.contains("waiting for approval")
        || msg.body.contains("Mode::Ask")
        || roster
            .iter()
            .find(|r| r.id == msg.from)
            .is_some_and(|r| r.mode == hadron_lattice::Mode::Ask);
    if is_ask {
        Some(ChatAlert::Blocked {
            title: format!("{} needs approval", msg.from),
        })
    } else {
        Some(ChatAlert::TurnFinish {
            title: format!("{} finished turn", msg.from),
        })
    }
}

/// Clear token usage rows from the SQLite energy ledger for one quark or all seats.
/// Surfacing open/execute errors prevents `/reset-energy` from reporting false success.
pub(super) fn reset_energy_ledger(
    ledger_path: &std::path::Path,
    target_quark_id: Option<&str>,
    reset_label: &str,
) -> Result<String, String> {
    let conn = rusqlite::Connection::open(ledger_path).map_err(|e| {
        format!(
            "Failed to open token usage ledger `{}` for {reset_label}: {e}",
            ledger_path.display()
        )
    })?;
    let _ = conn.busy_timeout(std::time::Duration::from_millis(2500));
    let deleted = if let Some(real_id) = target_quark_id {
        conn.execute("DELETE FROM usage WHERE quark_id = ?1", [real_id])
    } else {
        conn.execute("DELETE FROM usage", [])
    }
    .map_err(|e| format!("Failed to reset token usage ledger for {reset_label}: {e}"))?;
    Ok(format!(
        "Reset token usage ledger for {reset_label} ({deleted} record(s) cleared)."
    ))
}

/// Write an Architectural Decision Record to `<repo_root>/.hadron/docs/adr/<today>-<slug>.md`.
///
/// Returns `(Actor::Human, settled_message)` only when directory creation and file writing
/// succeed; otherwise returns `(Actor::Gluon, error_message)` so I/O failures are surfaced
/// rather than discarded (Standard Model Rule 8).
pub(super) fn write_settle_adr(
    repo_root: &std::path::Path,
    today: &str,
    verdict: &str,
) -> (Actor, String) {
    let slug = crate::text::slugify(verdict);
    let filename = format!("{today}-{slug}.md");
    let adr_dir = repo_root.join(".hadron").join("docs").join("adr");
    let filepath = adr_dir.join(&filename);
    let adr_content = format!(
        "# Architectural Decision Record: {verdict}\n\n\
         - **Date:** {today}\n\
         - **Status:** Accepted\n\
         - **Decided by:** Human Consensus\n\n\
         ## Context & Problem Statement\n\
         Debate concluded.\n\n\
         ## Decision Outcome\n\
         {verdict}\n\n\
         ## Consequences\n\
         - Architectural alignment established across participating quarks.\n\
         - Ready for spec authoring via `/brainstorm` or implementation planning via `/writing-plans`.\n"
    );
    if let Err(e) = hadron_lattice::json_store::write_text_atomic(&filepath, &adr_content) {
        return (
            Actor::Gluon,
            format!(
                "Failed to save Architectural Decision Record to `.hadron/docs/adr/{filename}`: {e}"
            ),
        );
    }
    (
        Actor::Human,
        format!(
            "⚖️ **Debate Settled**: {verdict}\n\n\
             Architectural Decision Record saved to `.hadron/docs/adr/{filename}`.\n\
             Proceed with `/brainstorm` or `/writing-plans` when ready to plan implementation."
        ),
    )
}

/// Gather daemon liveness and worktree count for `/health` off the UI thread.
fn gather_health_summary(field_path: &std::path::Path, repo_root: &std::path::Path) -> String {
    let lock_path = field_path
        .parent()
        .unwrap_or_else(|| std::path::Path::new(".hadron"))
        .join("gluon.lock");
    let daemon_pid = std::fs::read_to_string(&lock_path)
        .ok()
        .and_then(|c| c.trim().parse::<u32>().ok());
    let pid_alive = daemon_pid.map_or(false, |pid| {
        hadron_lattice::sys::is_process_alive_in_dir(pid, field_path)
    });

    let trees_dir = hadron_gluon::worktree::trees_dir(repo_root);
    let wt_count = std::fs::read_dir(&trees_dir)
        .map(|rd| rd.filter_map(Result::ok).filter(|e| e.path().is_dir()).count())
        .unwrap_or(0);
    crate::text::health_body(daemon_pid, pid_alive, repo_root, wt_count)
}

/// Delete all archived session subdirectories under `sessions_dir` for `/clear-history`.
///
/// Missing `sessions_dir` (`NotFound`) returns `Ok(0)`; unreadable directories or partial
/// removal failures return a user-facing `Err(message)` so errors reach chat.
fn clear_archived_sessions(sessions_dir: &std::path::Path) -> Result<usize, String> {
    let rd = match std::fs::read_dir(sessions_dir) {
        Ok(rd) => rd,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(0),
        Err(e) => {
            return Err(format!(
                "Failed to read sessions directory `{}`: {e}",
                sessions_dir.display()
            ));
        }
    };
    let mut cleared = 0usize;
    let mut failed = 0usize;
    let mut first_err: Option<String> = None;
    for entry in rd.flatten() {
        let path = entry.path();
        if path.is_dir() {
            match std::fs::remove_dir_all(&path) {
                Ok(()) => cleared += 1,
                Err(e) => {
                    failed += 1;
                    if first_err.is_none() {
                        first_err = Some(format!("{}: {e}", path.display()));
                    }
                }
            }
        }
    }
    if failed > 0 {
        let err_detail = first_err.unwrap_or_else(|| "unknown error".to_string());
        return Err(format!(
            "Cleared {cleared} archived session(s), but failed to remove {failed} session(s) ({err_detail}). Token usage ledger was preserved."
        ));
    }
    Ok(cleared)
}

/// Export either the current in-memory chat messages or an archived session's events to
/// `<hadron_dir>/exports/<label>-<timestamp>.md` off the UI thread.
fn export_session_markdown(
    hadron_dir: &std::path::Path,
    sessions_dir: &std::path::Path,
    session_arg: &str,
    current_messages: Option<&[MessageRow]>,
    timestamp: &str,
) -> Result<String, String> {
    let (label, owned_messages);
    let messages: &[MessageRow] = if session_arg.is_empty() {
        label = "current".to_string();
        current_messages.unwrap_or(&[])
    } else {
        label = session_arg.to_string();
        let field_path = sessions_dir.join(session_arg).join("field.jsonl");
        let events = match io::read_events(&field_path) {
            Ok(evs) => evs,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
            Err(e) => {
                return Err(format!(
                    "Failed to read session `{session_arg}` at `{}`: {e}",
                    field_path.display()
                ));
            }
        };
        owned_messages = crate::model::project(&events).messages;
        &owned_messages
    };
    let count = messages.iter().filter(|m| m.is_chat()).count();
    if count == 0 {
        return Err(format!("No chat messages found to export for `{label}`."));
    }
    let exports_dir = hadron_dir.join("exports");
    std::fs::create_dir_all(&exports_dir).map_err(|e| {
        format!(
            "Failed to create exports directory `{}`: {e}",
            exports_dir.display()
        )
    })?;
    let markdown = crate::text::render_session_markdown(messages);
    let filename = format!("{label}-{timestamp}.md");
    let dest = exports_dir.join(&filename);
    hadron_lattice::json_store::write_text_atomic(&dest, &markdown)
        .map_err(|e| format!("Failed to write export `{}`: {e}", dest.display()))?;
    Ok(crate::text::export_body(&dest, count))
}

/// Copy or write a custom skill markdown file into `<repo_root>/.hadron/skills/` off the UI thread.
fn add_skill_to_repo(
    repo_root: &std::path::Path,
    source: crate::text::AddSkillSource,
) -> Result<String, String> {
    let skills_dir = repo_root.join(".hadron").join("skills");
    let (dest, content) = match source {
        crate::text::AddSkillSource::Path(path_arg) => {
            let src = std::path::Path::new(&path_arg);
            let src = if src.is_absolute() {
                src.to_path_buf()
            } else {
                repo_root.join(src)
            };
            let Some(basename) = src.file_name().and_then(|n| n.to_str()) else {
                return Err(format!(
                    "`/add-skill @{path_arg}` — no filename to copy from `{}`.",
                    src.display()
                ));
            };
            let content = std::fs::read_to_string(&src).map_err(|e| {
                format!(
                    "`/add-skill @{path_arg}` — could not read `{}`: {e}",
                    src.display()
                )
            })?;
            (skills_dir.join(basename), content)
        }
        crate::text::AddSkillSource::Inline { name, content } => {
            let Some(filename) = crate::text::add_skill_filename(&name) else {
                return Err(format!(
                    "`/add-skill {name}` — invalid skill name (must not contain `/`, `\\`, `.`, or `..`)."
                ));
            };
            if content.trim().is_empty() {
                return Err(format!(
                    "`/add-skill {name}` — no content followed the name; paste the skill markdown on the lines after it."
                ));
            }
            (skills_dir.join(filename), content)
        }
    };
    std::fs::create_dir_all(&skills_dir).map_err(|e| {
        format!(
            "Failed to create skills directory `{}`: {e}",
            skills_dir.display()
        )
    })?;
    // Warn rather than silently accept a `tools:` line nothing
    // enforces (spec §10), and rather than silently write a file
    // the loader will skip for having no `name:` — reuses the same
    // front-matter parser `load_skills` itself uses (rule 3).
    let (front, _) = hadron_gluon::skills::split_front_matter(&content);
    let skill_name = dest
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("custom-skill");
    let content = if front
        .and_then(|f| hadron_gluon::skills::front_matter_value(f, "name"))
        .is_none()
    {
        format!(
            "---\nname: {skill_name}\ndescription: {skill_name}\ntriggers: [{skill_name}]\n---\n\n{}",
            content.trim_start()
        )
    } else {
        content
    };
    let (front, _) = hadron_gluon::skills::split_front_matter(&content);
    let has_tools =
        front.is_some_and(|f| hadron_gluon::skills::front_matter_value(f, "tools").is_some());
    let has_name =
        front.is_some_and(|f| hadron_gluon::skills::front_matter_value(f, "name").is_some());
    hadron_lattice::json_store::write_text_atomic(&dest, &content)
        .map_err(|e| format!("Failed to write skill `{}`: {e}", dest.display()))?;
    Ok(crate::text::add_skill_written_body(&dest, has_tools, has_name))
}

/// Persist a `/learn*` lesson or `/learn-std-model*` law directly into `<hadron_dir>/nucleus/`.
fn learn_into_nucleus(
    hadron_dir: &std::path::Path,
    cmd: &str,
    text: &str,
    budget_bytes: usize,
) -> Result<String, String> {
    let nucleus = hadron_dir.join("nucleus");
    std::fs::create_dir_all(&nucleus)
        .map_err(|e| format!("`/{cmd}` failed to create nucleus directory: {e}"))?;
    if cmd.starts_with("learn-std-model") {
        let laws_path = nucleus.join("laws.md");
        append_line(&laws_path, &format!("- {text}\n"))
            .map_err(|e| format!("Failed to write `{}`: {e}", laws_path.display()))?;
        Ok(format!("Pinned law to `{}`.", laws_path.display()))
    } else {
        let slug = crate::text::slugify(text);
        let hook = crate::text::hook(text);
        let index_path = nucleus.join("index.md");
        let index_line = crate::text::learn_line(&slug, &hook);
        let current_len = std::fs::metadata(&index_path)
            .map(|m| m.len() as usize)
            .unwrap_or(0);

        // The budget is checked when the prompt is READ (`prompt::build`);
        // nothing checked it when a line was APPENDED, so this is the only
        // thing standing between the swarm and a dark nucleus. Refuse BEFORE
        // writing the note — a note with no index pointer is worse than no
        // note at all, and refusing here makes the cliff unreachable rather
        // than merely reported after the fact.
        if crate::text::would_exceed_index_budget(current_len, &index_line, budget_bytes) {
            return Err(format!(
                "`/{cmd}` refused — this would push `index.md` past its \
                 {budget_bytes}-byte budget ({current_len} + {} bytes). Prune \
                 `.hadron/nucleus/index.md` first, or raise the budget in Settings.",
                index_line.len()
            ));
        }

        // Two writes, in this order: the note holds the fact, the index
        // holds a pointer to it and nothing else. An index line whose
        // note does not exist is the worse failure of the two, so the
        // note is written first and a failure there skips the pointer.
        let note = crate::text::note_body(
            &slug,
            &hook,
            // `/learn` is the human typing a fact directly — what the
            // old `[pinned]` marker meant, now carried by the type.
            crate::text::MemoryType::User,
            text,
        );
        let notes = nucleus.join("notes");
        let note_path = notes.join(format!("{slug}.md"));
        hadron_lattice::json_store::write_text_atomic(&note_path, &note)
            .map_err(|e| format!("Failed to write note `{}`: {e}", note_path.display()))?;
        append_line(&index_path, &index_line)
            .map_err(|e| format!("Failed to update `{}`: {e}", index_path.display()))?;
        Ok(format!(
            "Pinned lesson `{slug}` to `{}`.",
            note_path.display()
        ))
    }
}

#[derive(Debug)]
struct ResumeOutcome {
    resumed_events: Vec<Event>,
    warning: Option<String>,
}

/// Archive the current live field, atomically replace `field_path` with the chosen archived
/// session plus resident reboots, and remove the old archive directory.
fn resume_archived_session(
    field_path: &std::path::Path,
    sessions_dir: &std::path::Path,
    target: &str,
    roster: &[crate::model::RosterRow],
    archive_id: &str,
) -> Result<ResumeOutcome, String> {
    // Listed fresh, not from `self.sessions`: `/resume` may be typed against an
    // archive another process wrote since this chamber last rebuilt its cache.
    let sessions = crate::model::list_sessions(sessions_dir);
    let Some(session) = crate::model::find_session(&sessions, target) else {
        return Err(format!(
            "No archived session matches `{target}` (run `/sessions` to list available archives)."
        ));
    };
    let chosen_dir = sessions_dir.join(&session.id);
    let chosen_field = chosen_dir.join("field.jsonl");
    let mut resumed_events = io::read_events(&chosen_field)
        .map_err(|e| format!("Failed to read archived session `{}`: {e}", session.id))?;
    resumed_events.extend(crate::model::post_clear_reboots(roster));

    if field_path.exists() {
        // Archive the current live field first — same shape `/clear` uses.
        // Guard against same-second timestamp collision with `chosen_dir`.
        let mut archive_dir = sessions_dir.join(archive_id);
        if archive_dir == chosen_dir || archive_dir.exists() {
            archive_dir = sessions_dir.join(format!("{archive_id}-prev"));
        }
        std::fs::create_dir_all(&archive_dir).map_err(|e| {
            format!(
                "Failed to create session archive directory `{}`: {e}",
                archive_dir.display()
            )
        })?;
        std::fs::copy(field_path, archive_dir.join("field.jsonl"))
            .map_err(|e| format!("Failed to archive `{}`: {e}", field_path.display()))?;
    }

    // Reopen the chosen session as live (atomically replacing `field_path`),
    // then drop its archive directory so it is not double-counted by
    // `load_archived_messages`.
    io::replace_events(field_path, &resumed_events)
        .map_err(|e| format!("Failed to resume session `{}`: {e}", session.id))?;

    let warning = match std::fs::remove_dir_all(&chosen_dir) {
        Ok(()) => None,
        Err(e) => Some(format!(
            "Resumed session `{}`, but failed to remove archive directory `{}`: {e}",
            session.id,
            chosen_dir.display()
        )),
    };
    Ok(ResumeOutcome {
        resumed_events,
        warning,
    })
}

#[derive(Debug, Default, PartialEq, Eq)]
struct NucleusSyncOutcome {
    merged_count: usize,
    new_local: usize,
    new_global: usize,
    written_local: usize,
    written_global: usize,
    errors: Vec<String>,
}

fn bridge_status_report() -> String {
    let health = hadron_gluon::adapter::bridge::check_bridge_health();
    let manifest = hadron_gluon::adapter::bridge::read_manifest();
    let pkgs = manifest
        .as_ref()
        .map(|m| m.installed_packages.join(", "))
        .unwrap_or_else(|| "none recorded".to_string());
    let status_str = match health {
        hadron_gluon::adapter::bridge::BridgeHealth::UpToDate { spec_version } => {
            format!("Up-to-date (spec v{spec_version}, packages: {pkgs})")
        }
        hadron_gluon::adapter::bridge::BridgeHealth::Outdated {
            installed_spec,
            target_spec,
        } => {
            format!(
                "Outdated (installed: spec v{installed_spec}, target: spec v{target_spec}, packages: {pkgs}).\nRun `/bridge update` to upgrade dependencies."
            )
        }
        hadron_gluon::adapter::bridge::BridgeHealth::Unprovisioned => {
            "Unprovisioned (venv does not exist yet).\nRun `/bridge update` to create the venv and install dependencies.".to_string()
        }
    };
    format!("Antigravity Bridge Status:\n{status_str}")
}

fn resolve_event_by_id_or_prefix<'a>(
    events: &'a [Event],
    raw: &str,
    allow_turn_fallback: bool,
) -> Result<&'a Event, String> {
    let needle = raw.trim().to_ascii_uppercase();
    if needle.is_empty() {
        return Err("Event ID cannot be empty.".to_string());
    }
    if let Some(exact) = events.iter().find(|ev| ev.id.to_string() == needle) {
        return Ok(exact);
    }
    let id_matches: Vec<&Event> = events
        .iter()
        .filter(|ev| ev.id.to_string().starts_with(&needle))
        .collect();
    match id_matches.len() {
        1 => return Ok(id_matches[0]),
        n if n > 1 => {
            return Err(format!(
                "Ambiguous event prefix `{}` matches {n} events; pass a longer ULID prefix.",
                raw.trim()
            ));
        }
        _ => {}
    }
    if allow_turn_fallback {
        if let Some(exact_turn) = events
            .iter()
            .find(|ev| ev.turn.is_some_and(|t| t.to_string() == needle))
        {
            return Ok(exact_turn);
        }
        let turn_matches: Vec<&Event> = events
            .iter()
            .filter(|ev| ev.turn.is_some_and(|t| t.to_string().starts_with(&needle)))
            .collect();
        match turn_matches.len() {
            1 => return Ok(turn_matches[0]),
            n if n > 1 => {
                return Err(format!(
                    "Ambiguous event prefix `{}` matches {n} events; pass a longer ULID prefix.",
                    raw.trim()
                ));
            }
            _ => {}
        }
    }
    Err(format!("Event `{}` not found in current field.", raw.trim()))
}

fn resolve_replay_target(
    events: &[Event],
    arg: &str,
) -> Result<Option<(String, chrono::DateTime<chrono::Utc>)>, String> {
    let trimmed = arg.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("live") {
        return Ok(None);
    }
    let ev = resolve_event_by_id_or_prefix(events, trimmed, false)?;
    Ok(Some((ev.id.to_string(), ev.ts)))
}

fn fork_field_session(
    sessions_dir: &std::path::Path,
    events: &[Event],
    target_event: &str,
) -> Result<hadron_lattice::SessionFork, String> {
    let ev = resolve_event_by_id_or_prefix(events, target_event, true)?;
    let target_ulid = ev.id;
    let fork_name = format!("fork-{}", &target_ulid.to_string()[..8]);
    let (fork_meta, mut forked_events) = hadron_lattice::TimeTravelEngine::fork_session(
        "current",
        events,
        Some(target_ulid),
        &fork_name,
    );
    forked_events.push(Event::new(
        Actor::Gluon,
        None,
        Kind::SessionName {
            name: fork_name.clone(),
        },
    ));
    let mut payload = String::new();
    for item in &forked_events {
        let line = serde_json::to_string(item)
            .map_err(|e| format!("Failed to serialize forked event: {e}"))?;
        payload.push_str(&line);
        payload.push('\n');
    }
    let fork_field_path = sessions_dir.join(&fork_meta.fork_id).join("field.jsonl");
    hadron_lattice::json_store::write_text_atomic(&fork_field_path, &payload)
        .map_err(|e| format!("Failed to persist forked session `{}`: {e}", fork_meta.fork_id))?;
    Ok(fork_meta)
}

fn execute_clip_command(repo_root: &std::path::Path, args: &str) -> String {
    let trimmed = args.trim();
    let mut parts = trimmed.splitn(3, char::is_whitespace);
    let sub = parts.next().unwrap_or("list");
    match sub {
        "" | "list" => match hadron_lattice::clipboard::list_clips(repo_root) {
            Ok(clips) if clips.is_empty() => {
                "Shared clipboard is empty (`.hadron/clipboard/clips.json`). Use `/clip put <key> <value>` to store a clip.".to_string()
            }
            Ok(clips) => {
                let mut lines = vec![
                    "### Shared Inter-Quark Clipboard (`.hadron/clipboard/clips.json`)".to_string(),
                    "".to_string(),
                    "| Key | Author | Size | Updated |".to_string(),
                    "|---|---|---|---|".to_string(),
                ];
                for c in clips {
                    lines.push(format!(
                        "| `{}` | `{}` | {} B | `{}` |",
                        c.key,
                        c.author,
                        c.content.len(),
                        c.updated_at
                    ));
                }
                lines.join("\n")
            }
            Err(e) => format!("Failed to read shared clipboard: {e}"),
        },
        "put" => {
            let key = parts.next().unwrap_or("").trim();
            let val = parts.next().unwrap_or("").trim();
            if key.is_empty() || val.is_empty() {
                "Usage: `/clip put <key> <value>`".to_string()
            } else {
                match hadron_lattice::clipboard::put_clip(repo_root, key, val, "human") {
                    Ok(entry) => format!(
                        "Stored clip `{}` ({} B) in `.hadron/clipboard/clips.json`.",
                        entry.key,
                        entry.content.len()
                    ),
                    Err(e) => format!("Failed to store clip `{key}`: {e}"),
                }
            }
        }
        "get" => {
            let key = parts.next().unwrap_or("").trim();
            if key.is_empty() {
                "Usage: `/clip get <key>`".to_string()
            } else {
                match hadron_lattice::clipboard::get_clip(repo_root, key) {
                    Ok(Some(entry)) => format!(
                        "**Clip `{}`** (by `{}`, updated `{}`):\n\n```\n{}\n```",
                        entry.key, entry.author, entry.updated_at, entry.content
                    ),
                    Ok(None) => format!("Clip `{key}` not found."),
                    Err(e) => format!("Failed to read clip `{key}`: {e}"),
                }
            }
        }
        "clear" => match hadron_lattice::clipboard::clear_clips(repo_root) {
            Ok(n) => format!("Cleared {n} clip(s) from `.hadron/clipboard/clips.json`."),
            Err(e) => format!("Failed to clear clipboard: {e}"),
        },
        _ => "Usage: `/clip [list | put <key> <value> | get <key> | clear]`".to_string(),
    }
}

struct ScheduleActionOutcome {
    cleared_overdue_id: Option<String>,
    message: String,
}

fn execute_rules_command_with_lane(
    repo_root: &std::path::Path,
    args: &str,
    lane: &SaveLane,
) -> (
    String,
    Option<(u64, hadron_lattice::gate_rules::ProjectRulesFile)>,
) {
    let parsed = match crate::text::parse_rules_subcommand(args) {
        Ok(cmd) => cmd,
        Err(err) => return (err, None),
    };

    match parsed {
        crate::text::RulesSubcommand::List => {
            let epoch = lane.snapshot_epoch();
            match hadron_lattice::gate_rules::load_project_rules(repo_root) {
                Ok(file) => (
                    crate::text::format_rules_list_markdown(&file),
                    Some((epoch, file)),
                ),
                Err(e) => (format!("Failed to load `.hadron/rules.json`: {e}"), None),
            }
        }
        crate::text::RulesSubcommand::Settings => {
            let epoch = lane.snapshot_epoch();
            match hadron_lattice::gate_rules::load_project_rules(repo_root) {
                Ok(file) => ("Opened Settings → Gate Rules.".to_string(), Some((epoch, file))),
                Err(e) => (format!("Failed to load `.hadron/rules.json`: {e}"), None),
            }
        }
        crate::text::RulesSubcommand::Test { file_path, sample } => {
            let epoch = lane.snapshot_epoch();
            let file = match hadron_lattice::gate_rules::load_project_rules(repo_root) {
                Ok(f) => f,
                Err(e) => return (format!("Failed to load `.hadron/rules.json`: {e}"), None),
            };
            match crate::text::evaluate_live_rule_sample(&file.rules, &file_path, &sample) {
                Ok(eval) => (
                    crate::text::format_live_rule_test_markdown(&file_path, &eval),
                    Some((epoch, file)),
                ),
                Err(e) => (format!("Gate rule test failed: {e}"), None),
            }
        }
        mutating_cmd => {
            // Execute read-modify-write strictly inside `lane.write_lock` so concurrent
            // `/rules` commands never lose edits and older snapshot saves cannot clobber them.
            let (post_epoch, (msg, updated)) = lane.mutate_serialized(|| {
                let mut file = match hadron_lattice::gate_rules::load_project_rules(repo_root) {
                    Ok(f) => f,
                    Err(e) => {
                        return (
                            format!("Failed to load `.hadron/rules.json`: {e}"),
                            None,
                        );
                    }
                };
                match mutating_cmd {
                    crate::text::RulesSubcommand::Preset { name } => {
                        let preset_rules =
                            match hadron_lattice::gate_rules::starter_preset_rules(&name) {
                                Ok(r) => r,
                                Err(e) => return (format!("Unknown preset: {e}"), None),
                            };
                        let (added, skipped) =
                            crate::text::merge_preset_rules(&mut file, preset_rules);
                        if added == 0 {
                            return (
                                format!(
                                    "Preset `{name}` already applied ({skipped} existing rule(s) kept). Total rules: {}.",
                                    file.rules.len()
                                ),
                                Some(file),
                            );
                        }
                        match hadron_lattice::gate_rules::save_project_rules(repo_root, &file) {
                            Ok(()) => (
                                format!(
                                    "Applied `{name}` preset to `.hadron/rules.json`: added {added} rule(s), skipped {skipped} existing. Total: {}.",
                                    file.rules.len()
                                ),
                                Some(file),
                            ),
                            Err(e) => (format!("Failed to save `.hadron/rules.json`: {e}"), None),
                        }
                    }
                    crate::text::RulesSubcommand::Add(rule) => {
                        if file.rules.iter().any(|r| r.id == rule.id) {
                            return (
                                format!(
                                    "Gate rule `{}` already exists. Remove it first with `/rules remove {}`.",
                                    rule.id, rule.id
                                ),
                                None,
                            );
                        }
                        let id = rule.id.clone();
                        file.rules.push(rule);
                        match hadron_lattice::gate_rules::save_project_rules(repo_root, &file) {
                            Ok(()) => (
                                format!(
                                    "Added gate rule `{id}` to `.hadron/rules.json` ({} total).",
                                    file.rules.len()
                                ),
                                Some(file),
                            ),
                            Err(e) => (format!("Failed to save `.hadron/rules.json`: {e}"), None),
                        }
                    }
                    crate::text::RulesSubcommand::Remove { id } => {
                        let before = file.rules.len();
                        file.rules.retain(|r| r.id != id);
                        if file.rules.len() == before {
                            return (format!("No gate rule found with ID `{id}`."), None);
                        }
                        match hadron_lattice::gate_rules::save_project_rules(repo_root, &file) {
                            Ok(()) => (
                                format!(
                                    "Removed gate rule `{id}` from `.hadron/rules.json` ({} remaining).",
                                    file.rules.len()
                                ),
                                Some(file),
                            ),
                            Err(e) => (format!("Failed to save `.hadron/rules.json`: {e}"), None),
                        }
                    }
                    crate::text::RulesSubcommand::Enable { id } => {
                        let Some(rule) = file.rules.iter_mut().find(|r| r.id == id) else {
                            return (format!("No gate rule found with ID `{id}`."), None);
                        };
                        rule.enabled = true;
                        match hadron_lattice::gate_rules::save_project_rules(repo_root, &file) {
                            Ok(()) => (format!("Enabled gate rule `{id}`."), Some(file)),
                            Err(e) => (format!("Failed to save `.hadron/rules.json`: {e}"), None),
                        }
                    }
                    crate::text::RulesSubcommand::Disable { id } => {
                        let Some(rule) = file.rules.iter_mut().find(|r| r.id == id) else {
                            return (format!("No gate rule found with ID `{id}`."), None);
                        };
                        rule.enabled = false;
                        match hadron_lattice::gate_rules::save_project_rules(repo_root, &file) {
                            Ok(()) => (format!("Disabled gate rule `{id}`."), Some(file)),
                            Err(e) => (format!("Failed to save `.hadron/rules.json`: {e}"), None),
                        }
                    }
                    crate::text::RulesSubcommand::List
                    | crate::text::RulesSubcommand::Settings
                    | crate::text::RulesSubcommand::Test { .. } => unreachable!(),
                }
            });
            (msg, updated.map(|file| (post_epoch, file)))
        }
    }
}

#[cfg(test)]
fn execute_rules_command(
    repo_root: &std::path::Path,
    args: &str,
) -> (String, Option<hadron_lattice::gate_rules::ProjectRulesFile>) {
    let (msg, updated) = execute_rules_command_with_lane(repo_root, args, &RULES_SAVE_COORDINATOR);
    (msg, updated.map(|(_, file)| file))
}

fn execute_schedule_command(repo_root: &std::path::Path, args: &str) -> String {
    let parts: Vec<&str> = args.split_whitespace().collect();
    let sub = parts.first().copied().unwrap_or("list");
    match sub {
        "list" => match hadron_lattice::ScheduleRegistry::load(repo_root) {
            Ok(reg) if reg.jobs.is_empty() => {
                "No scheduled tasks defined in `.hadron/schedules/schedules.json`.".to_string()
            }
            Ok(reg) => {
                let mut lines = vec![
                    "### Scheduled Tasks (`.hadron/schedules/schedules.json`)".to_string(),
                    "".to_string(),
                    "| ID | Name | Task ID | Frequency | Cron | Target | Status | Missed | Last Run |".to_string(),
                    "|---|---|---|---|---|---|---|---|---|".to_string(),
                ];
                for job in &reg.jobs {
                    let status = if job.enabled { "🟢 Enabled" } else { "⚪ Disabled" };
                    let freq = hadron_lattice::describe_cron(&job.cron);
                    let policy = job.missed_policy.label();
                    let last_run = job
                        .last_run_at
                        .map(|t| t.format("%Y-%m-%d %H:%M").to_string())
                        .unwrap_or_else(|| "Never".to_string());
                    lines.push(format!(
                        "| `{}` | {} | `{}` | {} | `{}` | `{}` | {} | {} | {} |",
                        job.id, job.name, job.task_id, freq, job.cron, job.target, status, policy, last_run
                    ));
                }
                lines.join("\n")
            }
            Err(e) => format!("Failed to load schedules: {e:#}"),
        },
        "add" => {
            let after_add = args.trim().strip_prefix("add").unwrap_or("").trim();
            match parse_schedule_add_args(after_add) {
                Ok((id, cron, prompt)) => {
                    if let Err(e) = hadron_lattice::validate_task_id(&id) {
                        return format!("Invalid schedule ID `{id}`: {e}");
                    }
                    if let Err(e) = hadron_lattice::validate_cron(&cron) {
                        return format!("Invalid cron expression `{cron}`: {e}");
                    }
                    let mut reg = match hadron_lattice::ScheduleRegistry::load(repo_root) {
                        Ok(reg) => reg,
                        Err(e) => return format!("Failed to load schedules.json: {e:#}"),
                    };
                    let prompt_body = if prompt.trim().is_empty() {
                        format!("# Scheduled Task: {id}\n\nExecute recurring task `{id}`.")
                    } else {
                        prompt
                    };
                    if let Err(e) = hadron_lattice::ScheduleRegistry::save_task_markdown(repo_root, &id, &prompt_body) {
                        return format!("Failed to write TASK.md for `{id}`: {e:#}");
                    }
                    reg.upsert_job(hadron_lattice::ScheduledJob::new(&id, &id, &id, &cron));
                    match reg.save(repo_root) {
                        Ok(()) => {
                            let freq = hadron_lattice::describe_cron(&cron);
                            format!(
                                "Scheduled task `{id}` saved ({freq}, `{cron}`). Task prompt written to `.hadron/schedules/tasks/{id}/TASK.md`."
                            )
                        }
                        Err(e) => format!("Failed to save schedule `{id}`: {e:#}"),
                    }
                }
                Err(usage) => usage,
            }
        }
        "remove" | "delete" | "rm" => {
            let Some(id) = parts.get(1).copied() else {
                return "Usage: `/schedule remove <id>`".to_string();
            };
            match hadron_lattice::ScheduleRegistry::load(repo_root) {
                Ok(mut reg) => {
                    if reg.remove_job(id).is_some() {
                        match reg.save(repo_root) {
                            Ok(()) => format!("Scheduled task `{id}` removed."),
                            Err(e) => format!("Failed to save schedules: {e:#}"),
                        }
                    } else {
                        format!("Scheduled task `{id}` not found.")
                    }
                }
                Err(e) => format!("Failed to load schedules: {e:#}"),
            }
        }
        "enable" | "disable" => {
            let enable = sub == "enable";
            let Some(id) = parts.get(1).copied() else {
                return format!("Usage: `/schedule {sub} <id>`");
            };
            match hadron_lattice::ScheduleRegistry::load(repo_root) {
                Ok(mut reg) => {
                    if let Some(job) = reg.get_mut(id) {
                        job.enabled = enable;
                        match reg.save(repo_root) {
                            Ok(()) => format!(
                                "Scheduled task `{id}` {}.",
                                if enable { "enabled" } else { "disabled" }
                            ),
                            Err(e) => format!("Failed to save schedule: {e:#}"),
                        }
                    } else {
                        format!("Scheduled task `{id}` not found.")
                    }
                }
                Err(e) => format!("Failed to load schedules: {e:#}"),
            }
        }
        _ => "Usage: `/schedule [list | add <id> <cron> <prompt> | remove <id> | run <id> | skip <id> | enable <id> | disable <id> | settings]`".to_string(),
    }
}

fn execute_run_scheduled_job(repo_root: &std::path::Path, id: &str) -> ScheduleActionOutcome {
    let mut reg = match hadron_lattice::ScheduleRegistry::load(repo_root) {
        Ok(r) => r,
        Err(e) => {
            return ScheduleActionOutcome {
                cleared_overdue_id: None,
                message: format!("Failed to load schedules: {e:#}"),
            };
        }
    };
    let Some(job) = reg.get_mut(id) else {
        return ScheduleActionOutcome {
            cleared_overdue_id: None,
            message: format!("Scheduled task `{id}` not found."),
        };
    };
    let prompt = match hadron_lattice::ScheduleRegistry::load_task_markdown(repo_root, &job.task_id) {
        Ok(p) => p,
        Err(e) => {
            return ScheduleActionOutcome {
                cleared_overdue_id: None,
                message: format!("Failed to load prompt for `{id}` (task `{}`): {e:#}", job.task_id),
            };
        }
    };
    let target = if job.target.trim().is_empty() {
        "@orchestrator".to_string()
    } else if job.target.starts_with('@') {
        job.target.clone()
    } else {
        format!("@{}", job.target)
    };
    let task_dir_rel = format!(".hadron/schedules/tasks/{}/", job.task_id);
    let mut body = format!(
        "[Scheduled Task: {} (`{}`)]\nSchedule: `{}` | Task Dir: `{}`\n{} {}",
        job.id,
        job.task_id,
        job.cron,
        task_dir_rel,
        target,
        prompt.trim()
    );
    job.last_run_at = Some(chrono::Utc::now());
    job.overdue_warned_at = None;
    if let Err(e) = reg.save(repo_root) {
        body.push_str(&format!("\n\n_Warning: failed to persist last_run_at: {e:#}_"));
    }
    ScheduleActionOutcome {
        cleared_overdue_id: Some(id.to_string()),
        message: body,
    }
}

fn execute_skip_scheduled_job(repo_root: &std::path::Path, id: &str) -> ScheduleActionOutcome {
    let mut reg = match hadron_lattice::ScheduleRegistry::load(repo_root) {
        Ok(r) => r,
        Err(e) => {
            return ScheduleActionOutcome {
                cleared_overdue_id: None,
                message: format!("Failed to load schedules: {e:#}"),
            };
        }
    };
    let Some(job) = reg.get_mut(id) else {
        return ScheduleActionOutcome {
            cleared_overdue_id: None,
            message: format!("Scheduled task `{id}` not found."),
        };
    };
    job.last_skipped_at = Some(chrono::Utc::now());
    job.overdue_warned_at = None;
    let message = match reg.save(repo_root) {
        Ok(()) => format!("Scheduled task `{id}` skipped for current window."),
        Err(e) => format!("Scheduled task `{id}` skipped, but failed to save schedules: {e:#}"),
    };
    ScheduleActionOutcome {
        cleared_overdue_id: Some(id.to_string()),
        message,
    }
}

fn read_nucleus_notes_dir(
    dir: &std::path::Path,
    errors: &mut Vec<String>,
) -> std::collections::HashMap<String, String> {
    let mut map = std::collections::HashMap::new();
    let rd = match std::fs::read_dir(dir) {
        Ok(rd) => rd,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return map,
        Err(e) => {
            errors.push(format!("read dir `{}`: {e}", dir.display()));
            return map;
        }
    };
    for entry in rd {
        let entry = match entry {
            Ok(e) => e,
            Err(e) => {
                errors.push(format!("read dir entry in `{}`: {e}", dir.display()));
                continue;
            }
        };
        let path = entry.path();
        if !path.is_file() || path.extension().and_then(|s| s.to_str()) != Some("md") {
            continue;
        }
        let name = entry.file_name().to_string_lossy().to_string();
        match std::fs::read_to_string(&path) {
            Ok(body) => {
                map.insert(name, body);
            }
            Err(e) => {
                errors.push(format!("read `{}`: {e}", path.display()));
            }
        }
    }
    map
}

/// Bidirectionally merge and persist `.md` notes between `local_notes_dir` and
/// `global_notes_dir` using atomic temp+rename writes, leaving existing files intact.
fn sync_nucleus_notes(
    local_notes_dir: &std::path::Path,
    global_notes_dir: &std::path::Path,
) -> NucleusSyncOutcome {
    let mut errors = Vec::new();
    let local_map = read_nucleus_notes_dir(local_notes_dir, &mut errors);
    let global_map = read_nucleus_notes_dir(global_notes_dir, &mut errors);

    let (merged, report) = hadron_lattice::GlobalNucleusSync::merge_notes(&local_map, &global_map);

    let mut written_local = 0usize;
    let mut written_global = 0usize;

    let mut names: Vec<&String> = merged.keys().collect();
    names.sort();

    for name in names {
        let body = &merged[name];
        for (existing, dir, side, written) in [
            (&local_map, local_notes_dir, "local", &mut written_local),
            (&global_map, global_notes_dir, "global", &mut written_global),
        ] {
            if !existing.contains_key(name) {
                let dest = dir.join(name);
                if !dest.exists() {
                    match hadron_lattice::json_store::write_text_atomic(&dest, body) {
                        Ok(()) => *written += 1,
                        Err(e) => errors.push(format!("write {side} `{}`: {e}", dest.display())),
                    }
                }
            }
        }
    }

    NucleusSyncOutcome {
        merged_count: merged.len(),
        new_local: report.new_local,
        new_global: report.new_global,
        written_local,
        written_global,
        errors,
    }
}

fn format_nucleus_sync_report(outcome: &NucleusSyncOutcome) -> String {
    let mut out = format!(
        "**Nucleus Global Sync**\n\n\
         - **Merged Note Count**: {}\n\
         - **New Local Notes**: {} ({} written)\n\
         - **New Global Notes**: {} ({} written)\n",
        outcome.merged_count,
        outcome.new_local,
        outcome.written_local,
        outcome.new_global,
        outcome.written_global,
    );
    if !outcome.errors.is_empty() {
        out.push_str(&format!("- **Errors ({})**:\n", outcome.errors.len()));
        for err in &outcome.errors {
            out.push_str(&format!("  - {err}\n"));
        }
    }
    out
}

/// Off-thread workspace file tree & git status scan used by `refresh_file_tree` and
/// post-mutation file-tree operations.
fn scan_file_tree_snapshot(
    repo_root: &std::path::Path,
    expanded: &std::collections::HashSet<String>,
) -> (
    Vec<(String, bool)>,
    std::collections::HashMap<String, crate::vcs::GitStatus>,
) {
    let paths = crate::sys::list_workspace_files(repo_root, expanded);
    let statuses = crate::vcs::get_git_statuses(repo_root);
    (paths, statuses)
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct BaselineCommandSpec {
    program: String,
    args: Vec<String>,
    current_dir: std::path::PathBuf,
    env: Vec<(String, String)>,
    wslenv: Option<String>,
    low_priority: bool,
}

/// Build the command, arguments, working directory, and environment for `/baseline`.
/// Aligns `--test-threads` and `CARGO_BUILD_JOBS`/`RUST_TEST_THREADS`/`RAYON_NUM_THREADS`
/// with `team.effective_test_max_threads()`, sets `CARGO_INCREMENTAL=0`, forwards all env
/// keys via `WSLENV` on WSL UNC paths, and wraps WSL commands with `nice`/`ionice` when
/// `team.effective_test_low_priority()` is enabled.
fn build_baseline_command_spec(
    repo_root: &std::path::Path,
    target_dir: Option<&std::path::Path>,
    team: &Team,
) -> BaselineCommandSpec {
    let mut args = vec!["test".to_string(), "--workspace".to_string()];
    if let Some(threads) = team.effective_test_max_threads() {
        args.push("--".to_string());
        args.push(format!("--test-threads={threads}"));
    }

    let low_priority = team.effective_test_low_priority();
    let mut env = vec![("CARGO_INCREMENTAL".to_string(), "0".to_string())];
    hadron_lattice::sys::apply_team_resource_limits(team, &mut env);
    if let Some(td) = target_dir {
        env.push((
            "CARGO_TARGET_DIR".to_string(),
            td.to_string_lossy().into_owned(),
        ));
    }

    if let Some((distro, linux_cwd)) = hadron_lattice::wsl::parse_wsl_unc_path(repo_root) {
        let (program, wrapped_args) = hadron_lattice::wsl::wrap_wsl_command_with_priority(
            &distro,
            &linux_cwd,
            "cargo",
            &args,
            low_priority,
        );
        let mut keys = Vec::with_capacity(env.len());
        for (k, v) in &mut env {
            *v = hadron_lattice::wsl::translate_arg_for_wsl(&distro, v);
            keys.push(k.as_str());
        }
        let wslenv = hadron_lattice::wsl::wslenv_for_keys(keys);
        BaselineCommandSpec {
            program,
            args: wrapped_args,
            current_dir: std::env::temp_dir(),
            env,
            wslenv: (!wslenv.is_empty()).then_some(wslenv),
            low_priority,
        }
    } else {
        BaselineCommandSpec {
            program: "cargo".to_string(),
            args,
            current_dir: repo_root.to_path_buf(),
            env,
            wslenv: None,
            low_priority,
        }
    }
}

fn run_baseline_tests(
    repo_root: &std::path::Path,
    team: &Team,
) -> Result<(bool, Option<i32>, String), String> {
    use hadron_lattice::sys::ConfigureProcessGroup;

    let target_dir = repo_root.join("target");
    let spec = build_baseline_command_spec(
        repo_root,
        target_dir.is_dir().then_some(target_dir.as_path()),
        team,
    );
    let mut cmd = std::process::Command::new(&spec.program);
    cmd.args(&spec.args)
        .current_dir(&spec.current_dir)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    for (k, v) in &spec.env {
        cmd.env(k, v);
    }
    if let Some(wslenv) = &spec.wslenv {
        cmd.env("WSLENV", wslenv);
    }
    cmd.set_process_group_with_priority(spec.low_priority);

    let child = cmd.spawn().map_err(|e| e.to_string())?;
    if spec.low_priority {
        hadron_lattice::sys::lower_process_group_priority(child.id());
    }
    let output = child.wait_with_output().map_err(|e| e.to_string())?;
    Ok((
        output.status.success(),
        output.status.code(),
        format!(
            "{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        ),
    ))
}

/// Format `/baseline` command execution outcome truthfully: spawn errors and non-zero exits
/// without parsed test failures (e.g. compilation/linker errors) report explicit failure
/// instead of false-green `"0 failing tests"`.
fn format_baseline_outcome(outcome: Result<(bool, Option<i32>, String), String>) -> String {
    let (success, exit_code, raw_output) = match outcome {
        Ok(v) => v,
        Err(err) => {
            return format!(
                "Baseline Health Snapshot (Standard Model Rule 5):\n- Status: FAILED (could not run `cargo test`: {err})"
            );
        }
    };

    let output_str = hadron_lattice::wsl::strip_wsl_noise(&raw_output);
    let snapshot =
        hadron_gatekeeper::baseline::BaselineHealthSnapshotter::create_snapshot(&output_str, vec![]);
    let known_count = snapshot.known_failing_tests.len();

    if success && known_count == 0 {
        return format!(
            "Baseline Health Snapshot (Standard Model Rule 5):\n- Timestamp: {}\n- Known failing tests: 0\n- Known warnings: {}\nWorkspace baseline verified: 0 failing tests.",
            snapshot.timestamp,
            snapshot.known_warnings.len(),
        );
    }

    if !success && known_count == 0 {
        let exit_label = exit_code
            .map(|c| c.to_string())
            .unwrap_or_else(|| "signal".to_string());
        let mut diag: Vec<&str> = output_str
            .lines()
            .map(str::trim)
            .filter(|l| {
                l.starts_with("error")
                    || l.contains("error[")
                    || l.starts_with("fatal:")
                    || l.starts_with("thread ")
            })
            .take(5)
            .collect();
        if diag.is_empty() {
            let tail: Vec<&str> = output_str
                .lines()
                .map(str::trim)
                .filter(|l| !l.is_empty())
                .rev()
                .take(5)
                .collect();
            diag = tail.into_iter().rev().collect();
        }
        let detail = if diag.is_empty() {
            String::new()
        } else {
            format!("\n```\n{}\n```", diag.join("\n"))
        };
        return format!(
            "Baseline Health Snapshot (Standard Model Rule 5):\n- Timestamp: {}\n- Exit code: {}\n- Known failing tests: 0\n- Known warnings: {}\nWorkspace baseline FAILED (exit {}): `cargo test` exited non-zero (build/compile/runtime error).{}",
            snapshot.timestamp,
            exit_label,
            snapshot.known_warnings.len(),
            exit_label,
            detail,
        );
    }

    let exit_line = if success {
        String::new()
    } else {
        let code = exit_code
            .map(|c| c.to_string())
            .unwrap_or_else(|| "signal".to_string());
        format!("\n- Exit code: {code}")
    };
    format!(
        "Baseline Health Snapshot (Standard Model Rule 5):\n- Timestamp: {}{}\n- Known failing tests: {}\n- Known warnings: {}\nWorkspace baseline contains pre-existing failures; inspect before starting.",
        snapshot.timestamp,
        exit_line,
        known_count,
        snapshot.known_warnings.len(),
    )
}

/// Validates the `/nucleus note <slug>` argument before invoking `read_nucleus_lesson`
/// (defence in depth alongside `NucleusStore::read_note`).
fn read_nucleus_note_for_command(repo_root: &std::path::Path, slug: &str) -> String {
    let valid_slug = match hadron_lattice::promoter::validate_nucleus_slug(slug) {
        Ok(s) => s,
        Err(e) => return format!("Nucleus note `{slug}` could not be read: {e}"),
    };
    match block_on_shared_tokio(hadron_gluon::engine::nucleus::read_nucleus_lesson(
        repo_root,
        valid_slug,
    )) {
        Ok(Ok(content)) => content,
        Ok(Err(e)) => format!("Nucleus note `{valid_slug}` could not be read: {e}"),
        Err(e) => format!("Nucleus note `{valid_slug}` could not be read: {e}"),
    }
}

/// Validates a `/radar` target quark ID via SSOT `validate_quark_id` before resolving
/// its worktree directory under `.hadron/trees/`.
fn resolve_radar_check_path(
    repo_root: &std::path::Path,
    quark_id: &str,
) -> Result<std::path::PathBuf, String> {
    let qid = hadron_lattice::QuarkId::new(quark_id);
    hadron_gluon::adapter::registry::validate_quark_id(&qid)
        .map_err(|e| format!("invalid quark id `{quark_id}`: {e}"))?;
    let wt_path = hadron_gluon::worktree::trees_dir(repo_root).join(qid.as_str());
    if wt_path.exists() {
        Ok(wt_path)
    } else {
        Ok(repo_root.to_path_buf())
    }
}

/// Validates `base` via `hadron_gatekeeper::is_safe_git_ref` before running
/// `git diff <base>...HEAD --` for `/radar`.
fn collect_drift_diff_for_radar(
    check_path: &std::path::Path,
    base: &str,
) -> Result<String, String> {
    if !hadron_gatekeeper::is_safe_git_ref(base) {
        return Err(format!("refusing to run git diff against unsafe base git ref `{base}`"));
    }
    let mut cmd = hadron_lattice::wsl::git_command(check_path);
    cmd.args(["diff", &format!("{base}...HEAD"), "--"]);
    let out = hadron_forge::exec::run_bounded(
        cmd,
        std::time::Duration::from_secs(15),
        "radar-git-diff",
    )
    .map_err(|e| format!("failed to run git diff against `{base}`: {e}"))?;
    if !out.success() {
        let stderr = out.stderr_lossy().trim().to_string();
        return Err(format!(
            "git diff `{base}...HEAD` failed ({}): {}",
            out.code
                .map(|c| format!("exit {c}"))
                .unwrap_or_else(|| if out.timed_out { "timed out".to_string() } else { "terminated".to_string() }),
            if stderr.is_empty() { "no stderr" } else { &stderr }
        ));
    }
    Ok(String::from_utf8_lossy(&out.stdout).to_string())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ClearMode {
    Full,
    Soft,
    KeepContext,
}

fn parse_clear_mode(args: &str) -> Result<ClearMode, String> {
    match args.trim() {
        "" => Ok(ClearMode::Full),
        "--soft" => Ok(ClearMode::Soft),
        "--keep-context" => Ok(ClearMode::KeepContext),
        other => Err(format!(
            "Unknown `/clear` flag `{other}`. Supported: `/clear`, `/clear --soft`, `/clear --keep-context`."
        )),
    }
}

fn format_nucleus_search_hit(slug: &str, desc: &str, score: f32) -> String {
    format!("- [{slug}](notes/{slug}.md) — `{desc}` (score: {score:.1})\n")
}

/// Parse `git log --numstat --pretty=format:HADRON_COMMIT%x09%h%x09%an%x09%s` output
/// into `(hash, subject, files_changed, author)` tuples.
fn parse_timelapse_git_log(raw: &str) -> Vec<(String, String, usize, String)> {
    let mut entries: Vec<(String, String, usize, String)> = Vec::new();
    for line in raw.lines() {
        if let Some(rest) = line.strip_prefix("HADRON_COMMIT\t") {
            let mut parts = rest.splitn(3, '\t');
            let hash = parts.next().unwrap_or("").trim();
            let author = parts.next().unwrap_or("").trim();
            let subject = parts.next().unwrap_or("").trim();
            if !hash.is_empty() {
                let author_label = if author.is_empty() {
                    "unknown".to_string()
                } else {
                    author.to_string()
                };
                entries.push((hash.to_string(), subject.to_string(), 0, author_label));
            }
        } else if !line.trim().is_empty() && line.contains('\t') {
            if let Some(last) = entries.last_mut() {
                last.2 += 1;
            }
        }
    }
    entries
}

#[cfg(test)]
mod slash_command_audit_tests {
    use super::*;

    #[test]
    fn parse_clear_mode_rejects_unknown_flags() {
        assert_eq!(parse_clear_mode(""), Ok(ClearMode::Full));
        assert_eq!(parse_clear_mode("  --soft "), Ok(ClearMode::Soft));
        assert_eq!(parse_clear_mode("--keep-context"), Ok(ClearMode::KeepContext));
        let err = parse_clear_mode("--help").unwrap_err();
        assert!(err.contains("Unknown `/clear` flag `--help`"), "err: {err}");
        assert!(parse_clear_mode("--hard").is_err());
    }

    #[test]
    fn format_nucleus_search_hit_includes_note_markdown_link() {
        let line = format_nucleus_search_hit("my-lesson", "short desc", 5.5);
        assert_eq!(line, "- [my-lesson](notes/my-lesson.md) — `short desc` (score: 5.5)\n");
    }

    #[test]
    fn parse_timelapse_git_log_extracts_real_file_counts_and_authors() {
        let sample = "\
HADRON_COMMIT\tabc1234\tAlice\tfix(chamber): align palette
10\t2\tcrates/hadron-chamber/src/app/render/stats.rs
4\t1\tcrates/hadron-chamber/src/app/render/git.rs

HADRON_COMMIT\tdef5678\tBob\tchore: empty commit
";
        let parsed = parse_timelapse_git_log(sample);
        assert_eq!(parsed.len(), 2);
        assert_eq!(
            parsed[0],
            (
                "abc1234".to_string(),
                "fix(chamber): align palette".to_string(),
                2,
                "Alice".to_string()
            )
        );
        assert_eq!(
            parsed[1],
            (
                "def5678".to_string(),
                "chore: empty commit".to_string(),
                0,
                "Bob".to_string()
            )
        );
    }

    #[test]
    fn skill_command_fast_rejects_paths_and_resolves_cached_corpus_without_disk_io() {
        assert!(is_fast_rejected_command(""));
        assert!(is_fast_rejected_command("foo/bar"));
        assert!(is_fast_rejected_command("crates/hadron-chamber/src/lib.rs"));
        assert!(is_fast_rejected_command(r"foo\bar"));
        assert!(!is_fast_rejected_command("brainstorm"));

        let corpus = vec![hadron_gluon::skills::ResolvedSkill {
            id: "my-cached-skill".to_string(),
            triggers: vec!["cached trigger phrase".to_string()],
            body: String::new(),
            description: None,
            tools: Vec::new(),
            min_mode: hadron_lattice::Mode::Ask,
        }];
        let cached_ids = vec!["my-cached-skill".to_string()];

        assert_eq!(
            resolve_skill_command_trigger("foo/bar", &corpus, &cached_ids),
            None
        );
        assert_eq!(
            resolve_skill_command_trigger("my-cached-skill", &corpus, &cached_ids),
            Some((
                "my-cached-skill".to_string(),
                "cached trigger phrase".to_string()
            ))
        );
        assert_eq!(
            resolve_skill_command_trigger("brainstorm", &corpus, &cached_ids)
                .map(|(id, _)| id),
            Some("brainstorming".to_string())
        );
        assert_eq!(
            resolve_skill_command_trigger("nonexistent", &corpus, &cached_ids),
            None
        );
    }

    #[test]
    fn execute_rules_command_round_trip_and_fail_closed_corrupt() {
        let tmp = tempfile::tempdir().unwrap();
        let (list_empty, _) = execute_rules_command(tmp.path(), "list");
        assert!(list_empty.contains("No custom rules configured"));

        let (preset_msg, preset_file) = execute_rules_command(tmp.path(), "preset typescript");
        assert!(preset_msg.contains("Applied `typescript` preset"));
        assert!(preset_file.is_some());

        let (add_msg, _) = execute_rules_command(
            tmp.path(),
            "add no-alert --block --glob src/**/*.ts alert\\( -- Do not use alert()",
        );
        assert!(add_msg.contains("Added gate rule `no-alert`"));

        // Duplicate ID rejected cleanly.
        let (dup_msg, dup_file) = execute_rules_command(tmp.path(), "add no-alert alert\\(");
        assert!(dup_msg.contains("already exists"));
        assert!(dup_file.is_none());

        // Live test catches blocking rule.
        let (test_hit, _) = execute_rules_command(tmp.path(), "test src/ui.ts alert('boom')");
        assert!(test_hit.contains("[BLOCK]"));
        assert!(test_hit.contains("no-alert"));

        // Disable rule -> live test passes.
        let (dis_msg, _) = execute_rules_command(tmp.path(), "disable no-alert");
        assert!(dis_msg.contains("Disabled gate rule `no-alert`"));
        let (test_pass, _) = execute_rules_command(tmp.path(), "test src/ui.ts alert('boom')");
        assert!(test_pass.contains("PASS"));

        // Re-enable and remove.
        let (en_msg, _) = execute_rules_command(tmp.path(), "enable no-alert");
        assert!(en_msg.contains("Enabled gate rule `no-alert`"));
        let (rm_msg, _) = execute_rules_command(tmp.path(), "remove no-alert");
        assert!(rm_msg.contains("Removed gate rule `no-alert`"));

        // Corrupt rules.json fails closed.
        let rules_path = hadron_lattice::gate_rules::rules_file_path(tmp.path());
        std::fs::write(&rules_path, "{ not valid json").unwrap();
        let (err_msg, err_file) = execute_rules_command(tmp.path(), "list");
        assert!(err_msg.contains("Failed to load `.hadron/rules.json`"));
        assert!(err_file.is_none());
    }

    #[test]
    fn save_lane_blocks_stale_scans_mid_save_and_serializes_concurrent_rules_commands() {
        let lane = SaveLane::new();

        // Scan started before an optimistic save must be rejected both during and after save.
        let scan_before = lane.snapshot_epoch();
        let (gen1, guard1) = lane.begin_optimistic_save();
        assert!(!lane.should_apply_snapshot(scan_before));
        let scan_during = lane.snapshot_epoch();
        assert!(!lane.should_apply_snapshot(scan_during));
        drop(guard1);
        assert!(!lane.should_apply_snapshot(scan_before));
        assert!(!lane.should_apply_snapshot(scan_during));
        let scan_after = lane.snapshot_epoch();
        assert!(lane.should_apply_snapshot(scan_after));

        // Concurrent `/rules` commands serialize under write_lock and preserve every edit,
        // while superseding an older queued snapshot generation (`gen1`).
        let tmp = tempfile::tempdir().unwrap();
        let root = std::sync::Arc::new(tmp.path().to_path_buf());
        let shared_lane = std::sync::Arc::new(SaveLane::new());
        let stale_gen = shared_lane.next_generation();

        let mut handles = Vec::new();
        for idx in 0..4 {
            let root_cl = std::sync::Arc::clone(&root);
            let lane_cl = std::sync::Arc::clone(&shared_lane);
            handles.push(std::thread::spawn(move || {
                execute_rules_command_with_lane(
                    &root_cl,
                    &format!("add rule-{idx} pattern_{idx}"),
                    &lane_cl,
                )
            }));
        }
        for h in handles {
            let (msg, updated) = h.join().unwrap();
            assert!(msg.contains("Added gate rule"), "unexpected msg: {msg}");
            assert!(updated.is_some());
        }

        // The older snapshot save (`stale_gen`) is skipped cleanly rather than clobbering disk.
        let wrote_stale = shared_lane
            .save_if_latest(stale_gen, || Ok(()))
            .unwrap();
        assert!(!wrote_stale);
        assert!(gen1 > 0);

        let final_rules = hadron_lattice::gate_rules::load_project_rules(&root).unwrap();
        assert_eq!(final_rules.rules.len(), 4);
        for idx in 0..4 {
            assert!(
                final_rules.rules.iter().any(|r| r.id == format!("rule-{idx}")),
                "missing rule-{idx} in {:?}",
                final_rules.rules
            );
        }
    }
}

