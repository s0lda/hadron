//! GPUI window for the chamber. Behind the `gui` feature.
//!
//! Built on the git gpui stack + gpui-component: a transparent, dark,
//! client-decorated window inside our own rounded, shadowed [`crate::window_frame`],
//! with a custom `TitleBar` and a 3-pane body — a Quarks rail, the field chat
//! (grows), and an Inspector rail. Expanded rails are gpui-component `Resizable`
//! panels (drag-resize); a collapsed rail is a fixed strip outside the group.
//! Widths + collapse state persist via [`crate::config`].

use std::path::PathBuf;
use std::time::Duration;

use gpui::{
    actions, div, linear_color_stop, linear_gradient, prelude::*, px, rgb, App, Context,
    Decorations, Entity,
    FocusHandle, Focusable, Hsla, KeyBinding, MouseButton, Pixels, Render, Rgba, ScrollHandle,
    SharedString, Subscription, Window, WindowBackgroundAppearance, WindowBounds,
    WindowControlArea, WindowDecorations, WindowOptions,
};
use gpui_component::avatar::Avatar;
// badge removed
use gpui_component::chart::AreaChart;
use gpui_component::color_picker::{ColorPicker, ColorPickerEvent, ColorPickerState};
use gpui_component::input::{
    Escape, IndentInline, Input, InputEvent, InputState, MoveDown, MoveRight, MoveUp, Paste,
    Textarea, TextareaState,
};
use gpui_component::button::{Button, ButtonVariants};
use gpui_component::menu::{ContextMenuExt, DropdownMenu, PopupMenuItem};
pub use gpui_component::scroll::{ScrollableElement, Scrollbar, ScrollbarMode};
use gpui_component::switch::Switch;
// tab imports removed
// tag imports removed
use gpui_component::select::{Select, SelectEvent, SelectState};
use gpui_component::tooltip::Tooltip;
use settings::{create_model_delegate, ModelSelectDelegate};

// table imports removed
use gpui_component::{
    h_flex, v_flex, Icon, IconName, Root, Sizable, Size, Theme, ThemeMode, TitleBar,
};
use hadron_lattice::{
    io, load_team, resolve_team, Actor, Event, Kind, Mode, QuarkId, QuarkState, SandboxMode, Seat, SeatOverride, Team,
};

use crate::config::{self, ChamberPrefs, Identity};
use crate::model::{self, ChamberView, MessageRow, RosterRow, StatsWindow};
use crate::theme;

#[derive(Clone, Debug, PartialEq)]
pub struct CachedStats {
    pub window: StatsWindow,
    pub messages_len: usize,
    pub archived_len: usize,
    pub roster_len: usize,
    pub stats: crate::model::SessionStats,
    pub timeline: crate::model::SpendTimeline,
}

/// Category filter tabs for the Process Manager overlay (`overlays::process_overlay`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ProcessFilter {
    #[default]
    All,
    LiveOs,
    Quarks,
    PtyAndChild,
}

impl ProcessFilter {
    pub(super) const ALL: [Self; 4] = [
        Self::All,
        Self::LiveOs,
        Self::Quarks,
        Self::PtyAndChild,
    ];

    pub(super) const fn label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::LiveOs => "Live OS",
            Self::Quarks => "Quarks",
            Self::PtyAndChild => "PTY & Child",
        }
    }

    pub(super) fn matches(self, row: &crate::model::ProcessRow) -> bool {
        use crate::model::{ProcessKind, ProcessSection};
        match self {
            Self::All => true,
            Self::LiveOs => row.section == ProcessSection::LiveProcess,
            Self::Quarks => row.kind == ProcessKind::Quark,
            Self::PtyAndChild => matches!(row.kind, ProcessKind::Terminal | ProcessKind::Subprocess),
        }
    }

    pub(super) fn count(self, rows: &[crate::model::ProcessRow]) -> usize {
        rows.iter().filter(|r| self.matches(r)).count()
    }

    pub(super) const fn empty_copy(self) -> (&'static str, &'static str) {
        match self {
            Self::All => ("No Processes", "No active Hadron processes or quark seats found."),
            Self::LiveOs => (
                "No Live OS Processes",
                "No running OS processes match the current snapshot.",
            ),
            Self::Quarks => (
                "No Adopted Quarks",
                "Adopt a quark seat in Settings to manage it here.",
            ),
            Self::PtyAndChild => (
                "No PTY or Child Subprocesses",
                "No active terminal shells or child subprocesses are running.",
            ),
        }
    }
}

/// Scope of the Swarm Eval & Health card in `ChatTab::Stats`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum EvalScope {
    Current,
    Recent5,
    Recent10,
}

impl EvalScope {
    pub const ALL: [Self; 3] = [Self::Current, Self::Recent5, Self::Recent10];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Current => "Current",
            Self::Recent5 => "Last 5",
            Self::Recent10 => "Last 10",
        }
    }

    pub const fn recent_archives(self) -> usize {
        match self {
            Self::Current => 0,
            Self::Recent5 => 5,
            Self::Recent10 => 10,
        }
    }
}

/// Uncontaminated archived-session baseline comparison for `EvalScope::Current`.
///
/// Uses `EvalDelta::diff(&archives_report, &current)` for scale-invariant Gate/Cache
/// rate deltas while normalizing Misfires and Reliability counts by `archived_sessions`
/// (`>= 1`) so 1 current session is compared apples-to-apples against the per-session
/// archive average instead of a multi-session sum.
#[derive(Clone, Debug, PartialEq)]
pub struct EvalBaselineComparison {
    pub archived_sessions: std::num::NonZeroUsize,
    pub rate_delta: hadron_gluon::eval::EvalDelta,
    pub misfires_per_session_delta: f64,
    pub reliability_per_session_delta: f64,
    pub turn_errors_per_session_delta: f64,
    pub worktree_errors_per_session_delta: f64,
    pub orchestrator_halts_per_session_delta: f64,
    pub audit_blocks_per_session_delta: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct CachedEvalReport {
    pub scope: EvalScope,
    pub events_fingerprint: u64,
    pub roster_fingerprint: u64,
    pub report: hadron_gluon::eval::TrajectoryEvalReport,
    pub baseline_delta: Option<EvalBaselineComparison>,
}

impl CachedEvalReport {
    pub fn matches(&self, scope: EvalScope, events_fp: u64, roster_fp: u64) -> bool {
        self.scope == scope
            && self.events_fingerprint == events_fp
            && self.roster_fingerprint == roster_fp
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WorkspaceMode {
    Chamber,
    Selector,
}

pub(crate) mod toasts;
use toasts::{ToastKind, ToastManager};

pub(crate) mod chat_tokens;
pub(crate) mod style_blocks;
mod mentions;
pub(crate) use mentions::StepStatus;
use mentions::{parse_plan_overview, parse_plan_tasks, resolve_mention_names_with_files};
#[cfg(test)]
use mentions::resolve_mention_names_with_human;

mod identity;
use identity::{
    hsla_to_hex, identity_avatar, identity_avatar_with_state, parse_hex, ResolvedIdentity, IDENTITY_SWATCHES,
};

mod tabs;
use tabs::{
    BranchScope, ChatTab, FileTreeMode, GitSubtab, InfoTab, MissionSubtab, Rail, RightRailTab,
    RosterTab, VisualizerMode,
};

mod providers;
use providers::{
    cli_seat_from, configured_providers, custom_cli_vendor_is_valid, migrate_legacy_ids,
    migrate_repo_to_catalogue, parse_max_exchanges, prompt_channel_from, AcpModelProbe,
    AcpModelState, AgentDescriptor, AgyBridgeProbe, AgyBridgeState, CliChannelChoice,
    ConfiguredQuark, HttpModelProbe, HttpModelState, ProviderState, SettingsTarget, WizardState,
    DEFAULT_SECRET_VAR,
};

mod widgets;
#[cfg(test)]
pub(crate) use widgets::strip_comments_and_string_literals;
use widgets::{
    control_button, drag_region, effective_presence_state, effort_tag, empty_hint,
    fallback_pick_image, format_num, frame_corner_radii, kv_row, log_row,
    markdown_style, menu_button, mode_color, mode_hint, mode_label, mode_tag, next_global_mode,
    next_mode, next_sandbox_mode, panel_eyebrow, progress_meter, sandbox_tag, session_card,
    settings_card_section, settings_field, settings_field_stacked, stat_tile, stat_tile_with_note,
    streaming_drafts, text_button,
};

mod actions;
mod command_helpers;
mod list_caches;
mod settings;
mod render;

mod input;
#[cfg(test)]
use input::split_leading_commands;

mod terminal;
mod reload;
pub mod update;
pub use update::UpdateState;
pub mod audio;
pub mod audio_intercom;

actions!(
    chamber,
    [
        CycleMode,
        CycleSandbox,
        NextChatTab,
        PrevChatTab,
        NextRosterTab,
        PrevRosterTab,
        NextInspectorTab,
        PrevInspectorTab,
        NextStatsSubTab,
        PrevStatsSubTab,
        NextQuark,
        PrevQuark,
        ToggleSelectedQuark,
        OpenMenu,
        ToggleFocus,
        FocusChat,
        FindInView,
        FocusWorkspaceSearch,
        Dismiss,
        ToggleProcessManager,
        NewTerminalTab,
        CloseTerminalTab,
        NextTerminalTab,
        PrevTerminalTab,
        NextGitSubtab,
        PrevGitSubtab,
        SelectGitBranches,
        SelectGitWorktrees,
        SelectGitChanges,
        SelectGitGraph,
        SelectGitDiff3Way,
        SelectGitRemote,
        NextGitItem,
        PrevGitItem,
        OpenGitItem,
        ToggleReplOverlay,
        ToggleProjectSwitcher,
        ToggleShortcuts,
        ToggleThemePolarity,
        TerminalCopy,
    ]
);

/// Key-dispatch context for the chamber's window-level actions.
const KEY_CONTEXT: &str = "Chamber";
pub(super) const GIT_KEY_CONTEXT: &str = "GitRail";
/// Key-binding predicate for bare-key Git rail shortcuts (`j`, `k`, `1`–`6`, `space`, etc.):
/// excludes nested `gpui_component::input::Input` focus so typing in `Git > Branches` search
/// is never hijacked by rail navigation or subtab switching.
const GIT_KEY_BINDING_CONTEXT: &str = "GitRail && !Input";

/// Width of a collapsed rail's strip (just the expand affordance).
const RAIL_STRIP: f32 = 44.0;
/// Minimum drag width for the resizable terminal rail.
const RAIL_MIN: f32 = 160.0;
/// The terminal/multitool has no meaningful upper width — cap it far past any
/// screen so the only real limit is the chat keeping its [`CHAT_MIN`].
const TERMINAL_MAX: f32 = 6000.0;
/// The chat can be squeezed but never collapsed to nothing.
const CHAT_MIN: f32 = 360.0;

/// Corner radius for floating panels/containers on the unified canvas.
const INNER_RADIUS: Pixels = px(12.0);

/// Terminal grid metrics: the render font size and one cell's width/height for
/// Cascadia Code at that size, plus the inner padding (`.p_3()` = 12px) of the
/// terminal lines container. The pump loop divides the measured screen by
/// these to pick the PTY's columns/rows, so they must track the values used in
/// the grid render. (Cascadia's advance is ~0.6em; line height ~1.3em.)
const TERM_FONT: f32 = 13.0;
const TERM_CELL_W: f32 = 7.8;
const TERM_CELL_H: f32 = 17.0;
const TERM_PAD: f32 = 12.0;

/// Translate the terminal screen's measured pixel size into a PTY column/row
/// grid. The single source of truth for the cell → grid conversion, used both to
/// spawn the PTY and to resize it. Floored, and never below a 2×2 usable grid.
fn term_dims((w, h): (f32, f32)) -> (usize, usize) {
    let inner_w = (w - 2.0 * TERM_PAD).max(0.0);
    let inner_h = (h - 2.0 * TERM_PAD).max(0.0);
    (
        ((inner_w / TERM_CELL_W).floor() as usize).max(2),
        ((inner_h / TERM_CELL_H).floor() as usize).max(2),
    )
}

/// The live completion card for the chat box: the rows it offers and which one
/// Enter accepts. Held as `Option<CompletionCard>` on the chamber — `None` is
/// "no card", so the open-flag and the rows can never disagree (there is no
/// separate bool to fall out of sync). Rebuilt on every `InputEvent::Change`.
struct CompletionCard {
    /// Byte offset of the trigger char in the input; the accept replaces
    /// `input[start..cursor]` with the chosen row's `new_text`.
    start: usize,
    candidates: Vec<crate::text::Candidate>,
    /// The highlighted row (Up/Down move it, Enter/click accept it).
    selected: usize,
}

#[derive(Debug, Clone)]
pub(super) struct CachedPlanDag {
    pub content_hash: u64,
    pub head_oid: Option<String>,
    pub graph: hadron_lattice::task_graph::TaskGraph,
    pub waves: Vec<Vec<hadron_lattice::task_graph::TaskNode>>,
    pub ready_ids: std::collections::HashSet<String>,
    pub landed_commits: std::collections::HashSet<String>,
    pub progress: (usize, usize, usize, Vec<(String, mentions::StepStatus)>),
    pub task_groups: Vec<(String, Vec<(String, mentions::StepStatus)>)>,
}

/// Fingerprint of every in-memory Chamber input to `render::timeline::build_enriched_timeline`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::app) struct TimelineCacheKey {
    pub events_len: usize,
    pub last_event_id: Option<hadron_lattice::Ulid>,
    pub messages_len: usize,
    pub gate_activities_hash: u64,
    pub active_plan_hash: u64,
    pub research_titles_len: usize,
    pub research_titles_hash: u64,
}

/// Cached enriched `SwarmTimeline` projection held in `Chamber::cached_swarm_timeline` so
/// 100ms/500ms live ticks do not re-project events or re-parse plan Markdown on steady frames.
#[derive(Debug, Clone)]
pub(in crate::app) struct CachedSwarmTimeline {
    pub key: TimelineCacheKey,
    pub timeline: crate::model::timeline::SwarmTimeline,
}

pub(super) struct TerminalTab {
    pub title: String,
    pub term: Option<crate::pty::PtyTerminal>,
    pub error: Option<String>,
}

/// One background `git log --graph` walk: the query it walks and the load id it was
/// issued under. [`Chamber::apply_graph_load`] applies it only while both still match.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
struct GraphLoadTicket {
    seq: u64,
    query: crate::vcs::GraphQuery,
}

impl GraphLoadTicket {
    /// Walk the graph for this ticket's query (blocking — background executors only).
    fn load(self, repo_root: &std::path::Path) -> Option<String> {
        self.query.load(repo_root)
    }

    /// The next ticket for `query`, superseding `self` and every ticket issued before it.
    fn superseding(self, query: crate::vcs::GraphQuery) -> Self {
        Self {
            seq: self.seq.wrapping_add(1),
            query,
        }
    }
}

struct Chamber {
    view: ChamberView,
    prefs: ChamberPrefs,
    /// The **repo** team file (`.hadron/team.json`): legacy full seats plus per-repo
    /// role/state overrides. This is what the chamber edits and writes. The roster is
    /// projected from `resolve_team(&self.team, &self.global)`, not this directly.
    team: Team,
    /// The **global catalogue** (`~/.hadron/team.json`): every quark's definition. A
    /// repo override names one of these; catalogue quarks not adopted here show greyed.
    global: Team,
    /// Cached `resolve_team(&self.team, &self.global)` updated whenever `team` or
    /// `global` changes (via `reproject` / `reload_if_changed`) so render rows never
    /// clone and re-merge teams per frame.
    pub(super) resolved_team: Team,
    /// The field file this chamber reads from and steers into.
    path: PathBuf,
    /// Where per-seat secret env-var VALUES are written/read (the Settings API-key
    /// field). Real backend: `hadron_gluon::KeyringStore` over the OS credential
    /// store, constructed once in [`Chamber::new`]. Boxed as the trait so a test
    /// can inject a `MemoryStore` instead — the chamber itself never sees which.
    secret_store: Box<dyn hadron_lattice::secrets::SecretStore>,
    /// The human's message box at the foot of the chat column.
    input: Entity<TextareaState>,
    /// The prompt history list for Up/Down arrow recall in the chat prompt.
    pub(super) prompt_history: Vec<String>,
    /// Active position in `prompt_history` when navigating with Up/Down arrows.
    pub(super) history_index: Option<usize>,
    /// In-progress prompt text saved when history navigation begins.
    pub(super) history_draft: String,
    /// The completion card floating above the message box, or `None` when no
    /// `@`/`:`/`/` query is live. Our own overlay, not the fork's LSP menu.
    completion: Option<CompletionCard>,
    /// Inline ghost-text completion suffix offered at the end of the chat input.
    pub(super) ghost_completion: Option<String>,
    /// Whether the composer is currently displaying the live Markdown preview.
    pub(super) composer_preview_mode: bool,
    /// Scroll handle for the live Markdown composer preview pane (`#composer-preview-content`).
    pub(super) composer_preview_scroll: ScrollHandle,
    /// Validated raster images staged above the composer for the next submission.
    pub(super) staged_images: Vec<crate::workspace_io::StagedChatImage>,
    /// Whether external files are currently hovered over the chat drop zone.
    pub(super) chat_drag_active: bool,
    /// Root focus target, so Ctrl+Shift+P dispatches regardless of what's focused.
    focus_handle: FocusHandle,
    /// Which view the chat column's segmented tabs are showing.
    chat_tab: ChatTab,
    /// Which section the quark info panel is showing.
    info_tab: InfoTab,
    /// The time window the Stats views (chat Stats tab + info Stats tab) aggregate over.
    /// Shared: the info panel is a modal overlay, never on-screen with the chat Stats tab.
    stats_window: StatsWindow,
    /// Projected messages of every archived session (`sessions/*/field.jsonl`), the
    /// history the wider [`StatsWindow`]s fold in. Loaded once at startup and rebuilt by
    /// [`Self::reload_archives_in_background`].
    archived_messages: Vec<MessageRow>,
    /// The archived sessions the app menu's `Sessions` submenu offers to `/resume`,
    /// newest first. Cached rather than listed on menu-open: [`crate::model::list_sessions`]
    /// reads every archive's whole `field.jsonl`, which is not something to do on the
    /// frame that paints a menu. Rebuilt alongside `archived_messages`.
    sessions: Vec<crate::model::SessionInfo>,
    /// Which view the right rail's segmented tabs are showing. The right rail is
    /// independent of the chat column: changing the chat tab must not move it.
    right_rail_tab: RightRailTab,
    /// 3D Swarm Topology visualizer camera rotation, zoom, auto-spin, and focus state.
    visualizer_yaw: f32,
    visualizer_pitch: f32,
    visualizer_zoom: f32,
    visualizer_auto_spin: bool,
    visualizer_selected_quark: Option<String>,
    pub(super) visualizer_hovered_quark: Option<String>,
    pub(super) visualizer_show_catalogue: bool,
    visualizer_last_mouse: Option<gpui::Point<gpui::Pixels>>,
    visualizer_drag_moved: bool,
    pub(super) visualizer_anim_secs: f32,
    pub(super) visualizer_crates_dock_height: f32,
    pub(super) visualizer_crates_inspector_height: f32,
    pub(super) visualizer_features_dock_height: f32,
    pub(super) visualizer_features_inspector_height: f32,
    pub(super) visualizer_nucleus_dock_height: f32,
    pub(super) visualizer_nucleus_preview_height: f32,
    pub(super) visualizer_split_drag: Option<(render::visualizer::VisualizerSplitSlot, f32, f32)>,
    pub(super) visualizer_mode: VisualizerMode,
    pub(super) visualizer_selected_crate: Option<String>,
    pub(super) visualizer_crate_filter_input: Entity<InputState>,
    pub(super) visualizer_crate_filter_query: String,
    pub(super) visualizer_crates_only_modified: bool,
    pub(super) visualizer_crates_zoom: f32,
    pub(super) visualizer_crates_pan: (f32, f32),
    pub(super) visualizer_crates_last_mouse: Option<gpui::Point<gpui::Pixels>>,
    pub(super) visualizer_crates_drag_moved: bool,
    pub(super) visualizer_crates_canvas_size: std::cell::Cell<(f32, f32)>,
    pub(super) visualizer_features_filter_input: Entity<InputState>,
    pub(super) visualizer_features_query: String,
    pub(super) visualizer_features_modified_only: bool,
    pub(super) visualizer_features_selected: Option<String>,
    pub(super) visualizer_features_hovered: Option<String>,
    pub(super) visualizer_features_zoom: f32,
    pub(super) visualizer_features_pan: (f32, f32),
    pub(super) visualizer_features_last_mouse: Option<gpui::Point<gpui::Pixels>>,
    pub(super) visualizer_features_drag_moved: bool,
    pub(super) visualizer_features_canvas_size: std::cell::Cell<(f32, f32)>,
    pub(super) features_dock_scroll: ScrollHandle,
    pub(super) features_inspector_scroll: ScrollHandle,
    pub(super) cached_feature_graph:
        std::cell::RefCell<Option<crate::workspace_io::CachedFeatureGraph>>,
    pub(super) cached_feature_graph_loading: std::cell::Cell<bool>,
    pub(super) cached_features_fingerprint: u64,
    pub(super) visualizer_selected_note: Option<String>,
    pub(super) visualizer_nucleus_filter: Option<String>,
    pub(super) nucleus_search_input: Entity<InputState>,
    pub(super) visualizer_nucleus_query: String,
    pub(super) nucleus_graph_zoom: f32,
    pub(super) nucleus_graph_pan: (f32, f32),
    pub(super) nucleus_graph_yaw: f32,
    pub(super) nucleus_graph_pitch: f32,
    pub(super) nucleus_graph_last_mouse: Option<gpui::Point<gpui::Pixels>>,
    pub(super) nucleus_graph_drag_moved: bool,
    pub(super) nucleus_graph_drag_mode: render::nucleus_graph::NucleusDragMode,
    pub(super) nucleus_graph_drag_action: Option<render::nucleus_graph::NucleusDragMode>,
    pub(super) nucleus_graph_canvas_center: std::cell::Cell<(f32, f32)>,
    pub(super) nucleus_graph_hovered_note: Option<String>,
    pub(super) nucleus_notes_scroll: ScrollHandle,
    pub(super) nucleus_inspector_scroll: ScrollHandle,
    pub(super) nucleus_preview_scroll: ScrollHandle,
    pub(super) crates_dock_scroll: ScrollHandle,
    pub(super) crate_inspector_scroll: ScrollHandle,
    pub(super) cached_crate_graph:
        std::cell::RefCell<Option<render::visualizer::CachedCrateGraph>>,
    pub(super) cached_crate_graph_loading: std::cell::Cell<bool>,
    pub(super) cached_nucleus_graph:
        std::cell::RefCell<Option<render::nucleus_graph::CachedNucleusGraph>>,
    pub(super) cached_nucleus_graph_loading: std::cell::Cell<bool>,
    /// Keyboard cursor over the roster (index into `view.roster`), moved by the
    /// quark-nav keys and drawn as a highlighted row. `None` = nothing selected.
    selected_quark_ix: Option<usize>,
    /// Which filter tab the roster rail is showing (Active vs All).
    roster_tab: RosterTab,
    /// Whether the keyboard-triggered app menu overlay is open (mirrors the click
    /// dropdown behind the hamburger button, but reachable without the mouse).
    app_menu_open: bool,
    /// Cached diff string for the Changes rail
    working_diff: Option<Vec<crate::vcs::FileDiff>>,
    changes_open_ixs: std::collections::HashSet<usize>,
    changes_scroll: ScrollHandle,
    /// Cached branches/worktrees/log-graph for the Git rail, refreshed on tab entry
    /// (like `working_diff`) rather than every render — each is its own git subprocess.
    git_branch_fingerprint: Option<String>,
    /// Cached repository base branch (`default_branch(&repo_root)`, e.g. `main` or `master`),
    /// refreshed off-thread by `WorkspaceScan::gather` and Git rail background tasks.
    pub(super) git_base_branch: String,
    git_branches: Option<Vec<crate::vcs::BranchInfo>>,
    git_remote_branches: Option<Vec<crate::vcs::BranchInfo>>,
    git_branch_scope: BranchScope,
    pub(super) git_branch_unmerged_only: bool,
    pub(super) git_branch_filter_input: Entity<InputState>,
    pub(super) git_branch_filter_query: String,
    pub(super) git_graph_filter_input: Entity<InputState>,
    pub(super) git_graph_filter_query: String,
    pub(super) git_diff_filter_input: Entity<InputState>,
    pub(super) git_diff_filter_query: String,
    git_fetching_remotes: bool,
    git_worktrees: Option<Vec<crate::vcs::WorktreeInfo>>,
    git_log_graph: Option<String>,
    git_scroll: ScrollHandle,
    git_subtab: GitSubtab,
    mission_subtab: MissionSubtab,
    pub(in crate::app) timeline_zoom: crate::model::timeline::TimelineZoom,
    pub(in crate::app) timeline_view_mode: crate::model::timeline::TimelineViewMode,
    pub(in crate::app) timeline_status_filter: crate::model::timeline::TimelineStatusFilter,
    pub(in crate::app) timeline_selected: Option<crate::model::timeline::TimelineSelection>,
    pub(in crate::app) timeline_pan_end: Option<chrono::DateTime<chrono::Utc>>,
    pub(in crate::app) timeline_scrub: Option<chrono::DateTime<chrono::Utc>>,
    pub(in crate::app) timeline_scroll: ScrollHandle,
    pub(in crate::app) timeline_list_scroll: ScrollHandle,
    pub(in crate::app) timeline_inspector_scroll: ScrollHandle,
    pub(in crate::app) cached_swarm_timeline: std::cell::RefCell<Option<CachedSwarmTimeline>>,
    pub(in crate::app) gate_streams:
        std::collections::BTreeMap<String, render::gate_explorer::QuarkGateStream>,
    pub(in crate::app) selected_gate_quark: Option<String>,
    pub(in crate::app) gate_test_filter: render::gate_explorer::GateTestFilter,
    pub(in crate::app) gate_output_scroll: ScrollHandle,
    pub(super) repo_health_report: Option<hadron_gatekeeper::RepoHealthReport>,
    pub(super) git_remote_info: Option<crate::vcs::RemoteTrackingInfo>,
    pub(super) github_issues: Option<Vec<crate::vcs::GitHubIssueInfo>>,
    pub(super) github_prs: Option<Vec<crate::vcs::GitHubPrInfo>>,
    pub(super) github_actions: Option<Vec<crate::vcs::GitHubWorkflowRunInfo>>,
    pub(super) github_security_alerts: Option<Vec<crate::vcs::GitHubSecurityAlertInfo>>,
    pub(super) github_status_msg: Option<String>,
    pub(super) github_refresh_seq: u64,
    pub(super) github_refresh_in_flight_seq: Option<u64>,
    pub(super) last_github_refresh: Option<std::time::Instant>,
    pub(super) inspector_focus: FocusHandle,
    pub(super) git_focus: FocusHandle,
    pub(super) git_cursor_branch: Option<usize>,
    pub(super) git_cursor_worktree: Option<usize>,
    pub(super) git_cursor_graph: Option<usize>,
    /// The branch whose diff-against-base (`git_base_branch`) is expanded in the Branches subtab, with
    /// its cached diff and per-file open set (like `changes_open_ixs`).
    git_selected_branch: Option<String>,
    git_branch_diff: Option<Vec<crate::vcs::FileDiff>>,
    git_branch_diff_seq: u64,
    git_branch_diff_loading: bool,
    git_branch_open_ixs: std::collections::HashSet<usize>,
    git_working_diff_seq: u64,
    git_worktrees_refresh_seq: u64,
    pub git_selected_commit: Option<String>,
    pub git_commit_message: Option<String>,
    pub git_commit_diff: Option<Vec<crate::vcs::FileDiff>>,
    git_commit_diff_seq: u64,
    git_commit_diff_loading: bool,
    pub git_commit_open_ixs: std::collections::HashSet<usize>,
    pub(super) git_diff_mode: gpui_component::diff::DiffMode,
    pub(super) git_diff_states: std::cell::RefCell<
        std::collections::HashMap<(u8, usize), (u64, Entity<gpui_component::diff::DiffState>)>,
    >,
    pub(super) git_remote_actions_open: bool,
    pub(super) git_remote_security_open: bool,
    pub(super) git_remote_prs_open: bool,
    pub(super) git_remote_issues_open: bool,
    git_initializing: bool,
    quarks_auto_detecting: bool,
    /// Scope + snapshot toggle the Graph subtab walks with. Every `git log --graph` load
    /// captures it and is applied only while it still matches
    /// ([`Chamber::apply_graph_load`]).
    pub(super) git_graph_query: crate::vcs::GraphQuery,
    /// A scope/snapshot reload is in flight.
    pub(super) git_graph_loading: bool,
    /// Monotonic id of the newest scope/snapshot graph load
    /// ([`Chamber::next_graph_load_ticket`]). A load issued under an older id never
    /// applies, so after `A → B → A` an older `A` walk can neither clear
    /// `git_graph_loading` nor overwrite the newer result.
    pub(super) git_graph_load_seq: u64,
    /// The Graph subtab's rows, already parsed, snapshot-filtered and connector-collapsed,
    /// each paired with its adaptive rail gutter. Derived state, rebuilt by
    /// [`Chamber::rebuild_graph_rows`] only when `git_log_graph`, the query, or the search
    /// filter changes — GPUI re-renders on every hover, and re-parsing the whole `git log`
    /// there is what made the tab lag.
    pub(super) git_graph_rows: Vec<crate::vcs::GraphDisplayRow>,
    /// Virtual list state for the Graph subtab: without it every commit builds an element
    /// and a lane `canvas` on every frame, so an uncapped walk would be unaffordable.
    pub(super) git_graph_list: gpui::ListState,
    /// Scroll position of the Plan tracker pane.
    plan_scroll: ScrollHandle,
    /// Scroll position of the Execution Topology & Wave DAG row.
    pub(super) dag_waves_scroll: ScrollHandle,
    /// Cached parsed Plan DAG, waves, and merged-commit status.
    pub(super) cached_plan_dag: std::cell::RefCell<Option<CachedPlanDag>>,
    /// Cached 3-way diff inspector state, computed off-thread.
    pub(super) cached_three_way_diff:
        std::cell::RefCell<Option<render::diff_inspector::CachedDiffInspector>>,
    pub(super) cached_three_way_diff_loading: std::cell::Cell<bool>,
    pub(super) cached_three_way_diff_seq: std::cell::Cell<u64>,
    pub(super) cached_three_way_diff_loading_key:
        std::cell::RefCell<Option<(PathBuf, String, String, Vec<String>)>>,
    pub(super) diff3way_filter_input: Entity<InputState>,
    pub(super) diff3way_filter_query: String,
    pub(super) diff3way_collapsed_files: std::collections::HashSet<String>,
    pub(super) diff3way_auto_collapse_key: Option<(String, String)>,
    pub(super) diff3way_rows: std::sync::Arc<Vec<render::diff_inspector::Diff3WayDisplayRow>>,
    pub(super) diff3way_list: gpui::ListState,
    /// Active drag state for the borderless Chat <-> Inspector splitter `(start_x, start_width)`.
    pub(super) inspector_resize_drag: Option<(f32, f32)>,
    /// Scroll position of the Schedules pane.
    tasks_scroll: ScrollHandle,
    pub(super) plan_collapsed_tasks: std::collections::HashSet<String>,
    pub(super) plan_dag_expanded: bool,
    pub(super) plan_context_collapsed: bool,
    pub(super) plan_overview_collapsed: bool,
    pub(super) audio_intercom: audio_intercom::AudioIntercomBridge,
    pub(super) interactive_canvas: render::canvas::InteractiveCanvasState,
    pub(super) diff_steering: render::diff_steering::DiffSteeringState,
    pub(super) split_canvas: render::split_canvas::SplitCanvasState,
    pub(super) file_tree_previous_tab: Option<RightRailTab>,
    pub(super) last_plan_path: Option<String>,
    pub(super) mission_plan_refresh_seq: u64,
    pub(super) manual_plan_override_at_message_len: Option<usize>,
    pub(super) last_incomplete_task: Option<String>,
    /// Encapsulated Chat and Event Log virtual list indices, `ListState` handles,
    /// and in-memory filter parameters so list counts can never drift from index vectors.
    list_caches: list_caches::FieldListCaches,
    /// Log rows (by message index) the user has clicked to expand to their full body.
    log_expanded: std::collections::HashSet<usize>,
    /// The Chat tab's inline search box input entity (opened by `Ctrl+F`, never clobbers `self.input`).
    chat_search_input: Entity<InputState>,
    /// Whether the inline Chat Find bar is currently open above the chat list.
    chat_search_open: bool,
    /// Last dark built-in preset selected by the user, restored when toggling out of Daylight light mode.
    pub(super) last_dark_preset: config::ThemePreset,
    /// The Log tab's search box input entity.
    log_search_input: Entity<InputState>,
    /// Scroll position for the Stats tab.
    stats_scroll: ScrollHandle,
    /// Cache of parsed Markdown to HTML, keyed by message index and invalidated
    /// automatically when roster/human display names or file-link colors change.
    parsed_markdown: std::cell::RefCell<render::chat::ParsedMarkdownCache>,
    /// Cache of resolved Event Log message bodies, keyed by message index so
    /// per-frame Event Log renders never re-scan mentions or touch disk.
    log_resolved_mentions: std::cell::RefCell<render::chat::ParsedMarkdownCache>,
    /// Memoized turn summary (thought duration, tool count) keyed by message index.
    turn_summaries: std::cell::RefCell<std::collections::HashMap<usize, Option<(i64, usize)>>>,
    /// Cached aggregated statistics and spend timeline per time window.
    cached_stats: std::cell::RefCell<std::collections::HashMap<StatsWindow, CachedStats>>,
    /// Which stats windows are currently computing in the background.
    stats_computing: std::cell::RefCell<std::collections::HashSet<StatsWindow>>,
    /// Selected scope for the Swarm Eval & Health card in `ChatTab::Stats`.
    eval_scope: EvalScope,
    /// Cached offline trajectory evaluation report keyed on `(scope, fingerprint)`, computed off-thread.
    cached_eval_report: std::cell::RefCell<Option<CachedEvalReport>>,
    /// Scopes whose off-thread trajectory evaluation computation is currently in flight.
    eval_computing: std::cell::RefCell<std::collections::HashSet<EvalScope>>,
    /// Latest `DreamDaemon` summary loaded off-thread from `.hadron/nucleus/dream_summary.json`.
    cached_dream_summary: Option<hadron_lattice::dream::DreamSummary>,
    /// Read-only `.wslconfig` host vCPU cap advisory polled off-thread in `WorkspaceScan::gather`.
    pub(super) cached_wslconfig_advisory: Option<hadron_lattice::wsl::WslConfigAdvisory>,
    /// Installed WSL distributions cached off-thread via `refresh_wsl_distros_in_background` (`app/reload.rs`).
    pub(super) cached_wsl_distros: Vec<String>,
    /// Bounded default Auto thread cap (`default_auto_test_max_threads()`) computed off-thread in `WorkspaceScan::gather`
    /// so `settings/providers.rs` never triggers Linux `/proc` & `/sys/fs/cgroup` reads on the render thread.
    pub(super) cached_auto_test_max_threads: Option<usize>,
    /// Display server / compositor diagnostic snapshot gathered off-thread in `WorkspaceScan::gather`
    /// so `settings/providers.rs` never reads `/proc/version` on the render thread.
    pub(super) cached_display_env: Option<crate::sys::DisplayEnvironment>,
    /// Active native sandbox platform detected off-thread in `WorkspaceScan::gather`
    /// so `settings/providers.rs` never spawns `wsl.exe` / `bwrap` probes on the render thread.
    pub(super) cached_sandbox_platform: Option<hadron_gatekeeper::SandboxPlatform>,
    /// A debounced window-bounds save is already in flight, so a drag (which
    /// re-renders every frame) coalesces into one write instead of one per frame.
    bounds_save_pending: bool,
    /// Whether the Process Manager overlay is showing (pinned Roster rail button,
    /// above Settings).
    process_manager_open: bool,
    /// Active category filter in the Process Manager overlay.
    process_filter: ProcessFilter,
    /// Scroll position for the Process Manager overlay list.
    processes_scroll: ScrollHandle,
    /// Whether the Settings overlay is showing, and which identity it edits.
    settings_open: bool,
    settings_target: SettingsTarget,
    /// Scroll position for the Settings detail pane (`#settings-fields-scroll`),
    /// reset to top whenever `settings_target` transitions or Settings reopens.
    pub(super) settings_fields_scroll: ScrollHandle,
    /// Settings editor fields (display name + image path for the current target).
    settings_name: Entity<InputState>,
    settings_path: Entity<InputState>,
    settings_deny_skills: Entity<InputState>,
    settings_energy_limit: Entity<InputState>,
    settings_temperature: Entity<InputState>,
    settings_top_p: Entity<InputState>,
    settings_max_tokens: Entity<InputState>,
    settings_new_role: Entity<InputState>,
    settings_model: Entity<InputState>,
    settings_effort: Entity<InputState>,
    settings_mode_config: Entity<InputState>,
    /// The team-wide "Max exchanges" field on the Providers panel (not per-identity, so
    /// it's loaded/committed unconditionally in `load_settings_inputs`/
    /// `commit_settings_inputs` rather than keyed off `settings_target`). Blank = clear
    /// the repo override; see `parse_max_exchanges`.
    settings_max_exchanges: Entity<InputState>,
    /// The per-quark secret env-var **name** to declare/set/clear (e.g.
    /// `"GEMINI_API_KEY"`), defaulted from the seat's existing `secret_env` (or
    /// [`providers::DEFAULT_SECRET_VAR`] when none is declared yet).
    settings_secret_var: Entity<InputState>,
    /// The masked secret **value** input — write-only: never populated from the
    /// store, always blank on load and cleared again after Set/Clear so the
    /// stored value is never rendered back into the UI.
    settings_secret_value: Entity<InputState>,
    /// Cached set / not-set / keychain-unavailable status for `settings_secret_var`,
    /// refreshed on load/Set/Clear (not read every render — a keychain lookup per frame
    /// would hammer the OS credential store, e.g. a D-Bus round trip to Secret Service).
    settings_secret_status: settings::SecretStatus,
    /// Whether the current Settings quark's provider needs a secret key at all —
    /// gates the API-key field so it isn't shown under every quark. Set on load.
    settings_secret_applies: bool,
    /// Whether the current Settings quark supports model parameters (temperature, top_p, max_tokens).
    settings_model_params_applies: bool,
    /// Whether the "Advanced Model Parameters" collapsible section is expanded in Settings.
    settings_advanced_expanded: bool,
    /// Whether the "General" settings group is expanded in the sidebar.
    settings_general_expanded: bool,
    /// Whether the "Standard Swarm Skills" collapsible accordion is expanded in Settings.
    settings_standard_skills_expanded: bool,
    /// Inline validation error when a Quark display name is reserved or collides with another Quark.
    pub(super) settings_name_error: Option<String>,
    /// Schedule creation form inputs in `Settings -> Schedules`.
    settings_schedule_id: Entity<InputState>,
    settings_schedule_cron: Entity<InputState>,
    settings_schedule_target: Entity<InputState>,
    settings_schedule_prompt: Entity<InputState>,
    settings_schedule_missed_policy: hadron_lattice::MissedPolicy,
    settings_schedule_status_msg: Option<(bool, String)>,
    /// Declarative gate rule form & live tester inputs in `Settings -> Gate Rules`.
    settings_rule_id: Entity<InputState>,
    settings_rule_name: Entity<InputState>,
    settings_rule_pattern: Entity<InputState>,
    settings_rule_globs: Entity<InputState>,
    settings_rule_message: Entity<InputState>,
    settings_rule_severity: hadron_lattice::gate_rules::RuleSeverity,
    settings_rule_skip_tests: bool,
    settings_rule_status_msg: Option<(bool, String)>,
    settings_rule_test_path: Entity<InputState>,
    settings_rule_test_snippet: Entity<InputState>,
    /// Live filter for the add-quark preset catalogue (~37 entries): a case-insensitive
    /// substring match on preset name + command, so the list is searchable instead of a
    /// long scroll.
    preset_filter: Entity<InputState>,
    /// The "Custom CLI" wizard form fields (`WizardState::CustomCli`): a generic
    /// `Transport::Cli` seat built by hand rather than probed from an ACP preset. Live
    /// here (not in the `WizardState` variant itself) so the enum stays a plain, cheaply
    /// `Clone + PartialEq`-able value — matching `settings_name`/`settings_model` etc.
    custom_cli_vendor: Entity<InputState>,
    custom_cli_program: Entity<InputState>,
    custom_cli_args: Entity<InputState>,
    custom_cli_model: Entity<InputState>,
    /// The argv flag when `custom_cli_channel` is `Arg` (e.g. `--prompt`); blank means a
    /// bare positional argument (`PromptChannel::Arg { flag: None }`).
    custom_cli_flag: Entity<InputState>,
    /// Which of the two prompt-delivery channels the toggle currently selects.
    custom_cli_channel: CliChannelChoice,
    /// The boot command for an ACP agent the catalogue has none for — a registry row
    /// whose only distribution is a `binary` archive Hadron will not download, or an
    /// agent nobody has written a preset for (a local model behind `opencode`, say).
    ///
    /// The wizard used to render those rows greyed with the words "Needs a manual
    /// command" and no way anywhere in the UI to supply one, which made the sentence
    /// a dead end rather than an instruction. These two fields are what it now leads
    /// to; `WizardState::Connecting` boots and probes whatever they hold, so a
    /// hand-typed command reaches the daemon down exactly the same path a preset does.
    acp_program: Entity<InputState>,
    acp_args: Entity<InputState>,
    /// The "Ollama (local)" / "LM Studio (local)" / "Cloud (OpenAI-compatible)" wizard
    /// form (`WizardState::LocalProvider`): a `Transport::Http` seat, base URL
    /// pre-filled to the vendor's default and editable (e.g. a Windows-hosted LM Studio
    /// reached from WSL on a different port, or an OpenRouter-compatible base for the
    /// cloud vendor). Connect GETs the models endpoint; the fetched ids populate
    /// `local_models` for the picker, and the chosen one lands here.
    local_base_url: Entity<InputState>,
    local_models: Vec<String>,
    local_selected_model: Option<String>,
    /// The cloud vendor's API key — read live at Connect (to probe the real endpoint)
    /// and again at Save (to write it to the keyring). Never touches `team.json`;
    /// only its VAR NAME (`CLOUD_API_KEY_VAR`) is declared onto the saved seat's
    /// `secret_env`. Masked, and empty/inert for the keyless Ollama/LM Studio rows.
    local_api_key: Entity<InputState>,
    /// Arbitrary-colour picker for the current Settings identity, beside the preset
    /// swatches. Its `Change` events write the identity's colour (see `new`).
    color_picker: Entity<ColorPickerState>,
    /// A path chosen from the native file picker (avatar image), parked here by the
    /// async picker task and drained into `settings_path` at the next `render` — the
    /// picker returns without a `Window`, but `set_value` needs one, so `render`
    /// (which has the window) applies it.
    pending_image_pick: Option<String>,
    /// Keep the input subscriptions alive for the window's lifetime. The last
    /// two repaint the Settings overlay so its live preview tracks typing.
    _input_sub: Subscription,
    _window_activation_sub: Subscription,
    _settings_subs: Vec<Subscription>,
    providers: Vec<ConfiguredQuark>,
    /// Cached merged add-quark catalogue (compiled presets + ACP registry),
    /// seeded once from `bundled_registry()` and refreshed off-thread when opening
    /// Settings or entering `WizardState::PickPreset`.
    cached_available_agents: Vec<hadron_gluon::adapter::registry::CatalogueEntry>,
    wizard_state: WizardState,
    /// Offered-model probe for the ACP quark whose Settings are open — drives the model
    /// dropdown. `None` for a non-ACP target or before the first probe. See `providers`.
    acp_model_probe: Option<AcpModelProbe>,
    /// Monotonic generation counter guarding async ACP/CLI model probes against stale overwrites.
    acp_probe_seq: u64,
    /// Per-seat cached CLI binary version probe and update state for `Transport::Cli` seats.
    cli_version_probes: std::collections::HashMap<String, settings::CliVersionProbeState>,
    /// Native SelectState dropdown for Settings Model list of an ACP quark.
    acp_model_select_state: Entity<SelectState<ModelSelectDelegate>>,
    acp_model_select_key: Option<(String, Vec<String>)>,
    /// Offered-model probe for the `Transport::Http` quark whose Settings are open —
    /// mirrors `acp_model_probe`. `None` for a non-Http target or before the first
    /// probe. See `start_http_model_probe`.
    http_model_probe: Option<HttpModelProbe>,
    /// Native SelectState dropdown for Settings Model list of an Http quark.
    http_model_select_state: Entity<SelectState<ModelSelectDelegate>>,
    http_model_select_key: Option<(String, Vec<String>)>,
    /// Native SelectState dropdown for Settings Model list of general/CLI quarks.
    general_model_select_state: Entity<SelectState<ModelSelectDelegate>>,
    general_model_select_key: Option<String>,
    /// Native SelectState dropdown for wizard's model list.
    wizard_model_select_state: Entity<SelectState<ModelSelectDelegate>>,
    wizard_model_select_key: Option<(Option<String>, Vec<String>)>,
    /// Native SelectState dropdown for Settings Permission Mode.
    mode_select_state: Entity<SelectState<ModelSelectDelegate>>,
    mode_select_key: Option<(String, String)>,
    /// Native SelectState dropdown for Settings Reasoning Effort.
    effort_select_state: Entity<SelectState<ModelSelectDelegate>>,
    effort_select_key: Option<(String, Vec<String>)>,
    /// Native SelectState dropdown for Roster > Quark > Info Model selector.
    info_model_select_state: Entity<SelectState<ModelSelectDelegate>>,
    info_model_select_key: Option<(String, String, Vec<String>)>,
    /// Native SelectState dropdown for Roster > Quark > Info Effort selector.
    info_effort_select_state: Entity<SelectState<ModelSelectDelegate>>,
    info_effort_select_key: Option<(String, String, Vec<String>)>,
    /// Native SelectState dropdown for General Settings Default Permission Mode.
    default_mode_select_state: Entity<SelectState<ModelSelectDelegate>>,
    default_mode_select_key: Option<Mode>,
    /// Native SelectState dropdown for General Settings Code Editor.
    editor_select_state: Entity<SelectState<ModelSelectDelegate>>,
    editor_select_key: Option<crate::sys::EditorChoice>,
    /// Native SelectState dropdown for General Settings Nucleus Index Budget.
    nucleus_budget_select_state: Entity<SelectState<ModelSelectDelegate>>,
    nucleus_budget_select_key: Option<usize>,
    /// Native SelectState dropdown for General Settings Merge Strategy.
    merge_strategy_select_state: Entity<SelectState<ModelSelectDelegate>>,
    merge_strategy_select_key: Option<hadron_lattice::MergeStrategy>,
    /// Native SelectState dropdown for General Settings Theme Preset.
    theme_preset_select_state: Entity<SelectState<ModelSelectDelegate>>,
    theme_preset_select_key: Option<String>,
    /// Native SelectState dropdown for General Settings Primary Accent Choice.
    accent_choice_select_state: Entity<SelectState<ModelSelectDelegate>>,
    accent_choice_select_key: Option<Option<config::AccentChoice>>,
    /// Native SelectState dropdown for General Settings UI Font Family.
    ui_font_select_state: Entity<SelectState<ModelSelectDelegate>>,
    ui_font_select_key: Option<Option<String>>,
    /// Native SelectState dropdown for General Settings UI Font Size.
    ui_font_size_select_state: Entity<SelectState<ModelSelectDelegate>>,
    ui_font_size_select_key: Option<Option<f32>>,
    /// Native SelectState dropdown for General Settings Mono Font Family.
    mono_font_select_state: Entity<SelectState<ModelSelectDelegate>>,
    mono_font_select_key: Option<Option<String>>,
    /// Native SelectState dropdown for General Settings Mono Font Size.
    mono_font_size_select_state: Entity<SelectState<ModelSelectDelegate>>,
    mono_font_size_select_key: Option<Option<f32>>,
    /// Native SelectState dropdown for Chat Row Density.
    chat_density_select_state: Entity<SelectState<ModelSelectDelegate>>,
    chat_density_select_key: Option<config::ChatDensity>,
    /// Native SelectState dropdown for Timestamp Format.
    timestamp_format_select_state: Entity<SelectState<ModelSelectDelegate>>,
    timestamp_format_select_key: Option<config::TimestampFormat>,
    /// Native SelectState dropdown for Terminal Cursor Style.
    cursor_style_select_state: Entity<SelectState<ModelSelectDelegate>>,
    cursor_style_select_key: Option<config::TerminalCursorStyle>,
    /// Native SelectState dropdown for Terminal Scrollback Depth.
    scrollback_select_state: Entity<SelectState<ModelSelectDelegate>>,
    scrollback_select_key: Option<usize>,
    /// Native SelectState dropdown for Master Audio Volume.
    volume_select_state: Entity<SelectState<ModelSelectDelegate>>,
    volume_select_key: Option<u32>,
    /// Native SelectState dropdown for Sound Theme / Profile.
    sound_theme_select_state: Entity<SelectState<ModelSelectDelegate>>,
    sound_theme_select_key: Option<config::SoundTheme>,
    /// Native SelectState dropdown for Turn Silence Deadline.
    turn_deadline_select_state: Entity<SelectState<ModelSelectDelegate>>,
    turn_deadline_select_key: Option<u64>,
    /// Native SelectState dropdown for Max Turn Wall-Clock Ceiling.
    max_turn_wall_clock_select_state: Entity<SelectState<ModelSelectDelegate>>,
    max_turn_wall_clock_select_key: Option<u64>,
    /// Native SelectState dropdown for Periodic Repository Diagnostics Interval.
    repo_monitor_interval_select_state: Entity<SelectState<ModelSelectDelegate>>,
    repo_monitor_interval_select_key: Option<u64>,
    /// Native SelectState dropdown for Sandbox Confinement Mode.
    sandbox_mode_select_state: Entity<SelectState<ModelSelectDelegate>>,
    sandbox_mode_select_key: Option<SandboxMode>,
    pub(super) settings_terminal_shell: Entity<InputState>,
    pub(super) settings_git_author_name: Entity<InputState>,
    pub(super) settings_git_author_email: Entity<InputState>,
    pub(super) theme_name_input: Entity<InputState>,
    pub(super) theme_color_hex_input: Entity<InputState>,
    pub(super) theme_selected_token: Option<settings::ThemeTokenKey>,
    pub(super) theme_category_tab: settings::ThemeCategoryTab,
    pub(super) theme_color_picker: Entity<ColorPickerState>,
    /// Active in-app toast notification queue.
    pub(super) toast_manager: ToastManager,
    /// Last surfaced `team.json` load/parse warning so polls deduplicate error toasts.
    pub(super) last_team_config_warning: Option<String>,
    /// In-progress `agy` ACP bridge venv provisioning for the seat whose Settings are
    /// open, if any. `None` for any other kind of seat, before the first attempt, or
    /// once already provisioned — see `start_agy_bridge_provision`. This runs off the
    /// seating path: seating only checks the boot command's paths are well-formed
    /// (`AcpTarget::resolved`), never that the venv actually exists on disk.
    agy_bridge_probe: Option<AgyBridgeProbe>,
    /// Every workspace entry with its ignored flag; drives the file tree. Gitignored
    /// entries are flagged `true` (rendered muted) and wholly-ignored dirs are collapsed.
    file_tree_paths: Vec<(String, bool)>,
    /// Monotonic sequence guard for asynchronous File Tree refreshes & mutations so
    /// older in-flight background scans never overwrite newer interactive updates.
    file_tree_refresh_seq: u64,
    /// Monotonic sequence guard for asynchronous workspace file preview reads so
    /// stale background reads never overwrite a newer click, close, delete, or project switch.
    file_tree_open_seq: u64,
    _lock_file: Option<std::fs::File>,
    git_statuses: std::collections::HashMap<String, crate::vcs::GitStatus>,
    completion_files: std::rc::Rc<std::cell::RefCell<Vec<(String, bool)>>>,
    pub(super) update_state: UpdateState,
    pub(super) update_poll_generation: u64,
    pub(super) last_update_check_at: Option<std::time::Instant>,
    file_tree_open: Option<crate::sys::WorkspaceFilePreview>,
    pub(super) file_tree_open_highlight_line: Option<usize>,
    pub(super) file_tree_mode: FileTreeMode,
    file_tree_expanded: std::collections::HashSet<String>,
    pub(super) file_tree_clipboard: Option<FileTreeClipboard>,
    pub(super) file_tree_pending_op: Option<FileTreePendingOp>,
    pub(super) file_tree_op_input: Entity<InputState>,
    pub(super) file_tree_filter_input: Entity<InputState>,
    pub(super) file_tree_hide_ignored: bool,
    pub(super) workspace_search_input: Entity<InputState>,
    pub(super) workspace_search_path_input: Entity<InputState>,
    pub(super) workspace_search_case_sensitive: bool,
    pub(super) workspace_search_use_regex: bool,
    pub(super) workspace_search_seq: u64,
    pub(super) workspace_search_cancel_seq: std::sync::Arc<std::sync::atomic::AtomicU64>,
    pub(super) workspace_search_loading: bool,
    pub(super) workspace_search_report: Option<crate::workspace_io::WorkspaceSearchReport>,
    pub(super) workspace_search_collapsed_files: std::collections::HashSet<String>,
    workspace_search_scroll: ScrollHandle,
    pub(super) terminals: Vec<TerminalTab>,
    pub(super) active_terminal_index: usize,
    pub(super) terminal_grid_mode: bool,
    pub(super) terminal_split_mode: render::pty_grid::PtySplitMode,
    /// Keyboard focus for the terminal grid — keystrokes flow to the PTY only
    /// while this holds focus.
    terminal_focus: FocusHandle,
    /// The terminal screen's measured pixel size, written by a paint-time canvas
    /// probe and read by the pump loop to size the PTY to fit.
    /// The terminal grid's painted screen rect in window pixels: `(x, y, w, h)`.
    /// Width/height size the PTY; the origin maps a pointer position to a cell.
    terminal_px: std::rc::Rc<std::cell::Cell<Option<(f32, f32, f32, f32)>>>,
    /// Pump ticks left in which to force a repaint so the paint-time size probe
    /// re-measures. The measured size only refreshes on paint, and an idle
    /// terminal forces none — so without this the PTY stays stuck at whatever
    /// width the first (often transient-narrow) frame measured, leaving the shell
    /// prompt wrapped until the user types. Re-armed whenever the size moves; runs
    /// down to zero once it settles, then the pump goes quiet again.
    terminal_warmup: u8,
    info_panel: Option<String>,
    /// The About dialog, opened from the app menu.
    about_open: bool,
    /// The Changelog dialog overlay.
    pub(super) changelog_open: bool,
    /// The Keyboard Shortcuts legend overlay (`Ctrl+/` / `Cmd+/`).
    pub(super) shortcuts_open: bool,
    /// Quick REPL and tool scratchpad overlay state (Capability #16).
    pub(super) repl_overlay_open: bool,
    pub(super) repl_input: Entity<InputState>,
    pub(super) repl_output: Option<String>,
    pub(super) repl_query_seq: u64,
    file_tree_scroll: ScrollHandle,
    file_tree_open_scroll: ScrollHandle,
    completion_scroll: ScrollHandle,
    terminal_grid_scroll: ScrollHandle,
    pub(super) last_live_activities: std::collections::HashMap<String, Option<hadron_lattice::live::Activity>>,
    /// The merge gate's `live/gates/` heartbeats from the previous poll, so a gate
    /// starting or finishing triggers a repaint the same way a quark's own live
    /// activity does — the Tasks tab reads `live::gates` at render time and nothing
    /// else would notice it changed (nucleus `live-activity-needs-notify-repaint`).
    pub(super) last_gate_activities: Vec<hadron_lattice::live::Activity>,
    pub(super) last_prompt_cost:
        Option<(String, hadron_lattice::prompt_cost::PromptBreakdown)>,
    pub(super) active_cooldowns:
        std::collections::BTreeMap<String, hadron_lattice::quota::CooldownEntry>,
    pub(super) quark_notebooks:
        std::collections::HashMap<String, hadron_lattice::quark_state::QuarkNotebook>,
    /// Last wall-clock second for which a live turn timer repaint was emitted while at
    /// least one quark/task/gate was active (`None` when the swarm is idle).
    pub(super) last_live_timer_sec: Option<i64>,
    /// The `gluon.lock` flock reading from the previous poll — compared against the
    /// fresh reading each tick so a toast fires only on the running→stopped edge,
    /// not on every tick gluon happens to still be down. Starts optimistic (running)
    /// since the chamber normally auto-spawns the daemon on launch.
    pub(super) last_gluon_running: bool,
    pub(super) last_gluon_pid: Option<u32>,
    pub(super) last_hadron_processes: Vec<hadron_lattice::sys::inspect::ProcessInfo>,
    pub(super) rpc_endpoint: Option<hadron_lattice::wire::RpcEndpointMetadata>,
    /// Owns the background `daemon/subscribe` TCP reader thread for the chamber's lifetime;
    /// dropping `Chamber` signals stop and joins the thread cleanly.
    _rpc_subscription: Option<crate::rpc_client::RpcSubscriptionHandle>,
    /// Whether the "gluon stopped" banner is currently shown. Set on the
    /// running→stopped edge, cleared on stopped→running or manual dismiss.
    /// Whether `.hadron/nucleus/index.md` exceeds the active configured prompt budget
    pub(super) nucleus_over_budget: bool,
    /// Active configured `.hadron/nucleus/index.md` prompt budget in KiB.
    pub(super) nucleus_budget_kb: usize,
    pub(super) gluon_stopped_notice: bool,
    pub(super) audio_manager: audio::AudioTelemetryManager,
    pub(super) workspace_mode: WorkspaceMode,
    pub(super) selector_search: Entity<InputState>,
    pub(super) project_switcher_open: bool,
    pub(super) events: Vec<Event>,
    pub(super) field_write_queue: reload::FieldWriteQueue,
    pub(super) cached_skill_ids: Vec<String>,
    pub(super) cached_skill_corpus: Vec<hadron_gluon::skills::ResolvedSkill>,
    pub(super) startup_skills_loaded: bool,
    pub(super) startup_first_poll_applied: bool,
    pub(super) startup_workspace_scan_applied: bool,
    pub(super) cached_custom_skills: Vec<settings::SkillInfo>,
    pub(super) cached_custom_themes: Vec<config::ThemeDefinition>,
    pub(super) cached_plan_paths: Vec<(std::time::SystemTime, String)>,
    pub(super) cached_active_plan_content: Option<(String, String)>,
    pub(super) cached_plan_landed_commits: std::collections::HashSet<String>,
    pub(super) cached_nucleus_docs: (Option<String>, Option<String>, Option<String>),
    pub(super) cached_nucleus_fingerprint: u64,
    pub(super) git_ready: bool,
    pub(super) git_ready_verified: bool,
    pub(super) overdue_schedule_jobs: Vec<(String, String, String, String)>,
    pub(super) cached_schedule_registry: hadron_lattice::ScheduleRegistry,
    pub(super) cached_project_rules: hadron_lattice::gate_rules::ProjectRulesFile,
    pub(super) cached_project_rules_error: Option<String>,
    pub(super) cached_git_hooks_status: Option<hadron_gluon::hooks::HookStatusReport>,
    pub(super) cached_git_hooks_error: Option<String>,
    pub(super) git_hooks_refresh_seq: u64,
    pub(super) git_hooks_loading: bool,
    pub(super) cached_schedule_due_statuses:
        std::collections::HashMap<String, hadron_lattice::DueStatus>,
    pub(super) cached_artifacts: Vec<hadron_lattice::artifacts::ArtifactMeta>,
    pub(super) selected_artifact_id: Option<String>,
    pub(super) selected_artifact_payload: Option<
        Result<
            (
                hadron_lattice::artifacts::ArtifactMeta,
                hadron_lattice::artifacts::ArtifactPayload,
            ),
            String,
        >,
    >,
    pub(super) artifact_load_seq: u64,
    pub(super) artifact_kind_filter: Option<String>,
    pub(super) artifact_filter_input: Entity<InputState>,
    pub(super) artifact_filter_query: String,
    pub(super) artifact_preview_scroll: ScrollHandle,
    pub(super) artifact_list_scroll: ScrollHandle,
    pub(super) cached_research_titles: std::collections::HashMap<String, Option<String>>,
    pub(super) pending_research_title_paths: std::collections::HashSet<String>,
    pub(super) visualizer_last_tick: Option<std::time::Instant>,
    pub(super) visualizer_hit_nodes: std::rc::Rc<std::cell::RefCell<Vec<(String, f32, f32)>>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum StartupReadiness {
    Loading {
        completed: u8,
        total: u8,
        stage: &'static str,
    },
    Ready,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct StartupReadinessInput {
    pub skills_loaded: bool,
    pub first_poll_applied: bool,
    pub workspace_scan_applied: bool,
    pub gluon_running: bool,
    pub rpc_connected: bool,
}

impl StartupReadinessInput {
    /// Initial deferred-startup readiness state shared by WSL and non-WSL launches.
    pub(super) const fn deferred_initial() -> Self {
        Self {
            skills_loaded: false,
            first_poll_applied: false,
            workspace_scan_applied: false,
            gluon_running: true,
            rpc_connected: false,
        }
    }
}

pub(super) fn compute_startup_readiness(input: StartupReadinessInput) -> StartupReadiness {
    const TOTAL: u8 = 4;
    let skills_ok = input.skills_loaded;
    let session_ok = input.first_poll_applied;
    let workspace_ok = input.workspace_scan_applied;
    let daemon_ok = input.rpc_connected || (input.first_poll_applied && input.gluon_running);
    let completed =
        u8::from(skills_ok) + u8::from(session_ok) + u8::from(workspace_ok) + u8::from(daemon_ok);
    if completed == TOTAL {
        return StartupReadiness::Ready;
    }
    let stage = if !skills_ok {
        "Loading skills…"
    } else if !session_ok {
        "Loading session…"
    } else if !workspace_ok {
        "Scanning workspace…"
    } else {
        "Waiting for daemon…"
    };
    StartupReadiness::Loading {
        completed,
        total: TOTAL,
        stage,
    }
}

pub(super) fn format_startup_readiness_tooltip(input: StartupReadinessInput) -> String {
    let header = match compute_startup_readiness(input) {
        StartupReadiness::Ready => "Hadron Ready".to_string(),
        StartupReadiness::Loading {
            completed,
            total,
            stage,
        } => format!("{stage} ({completed}/{total})"),
    };
    let skills_status = if input.skills_loaded { "loaded" } else { "loading…" };
    let session_status = if input.first_poll_applied { "synced" } else { "loading…" };
    let workspace_status = if input.workspace_scan_applied { "scanned" } else { "scanning…" };
    let daemon_status = if input.rpc_connected {
        "connected (RPC)"
    } else if !input.first_poll_applied {
        "starting…"
    } else if input.gluon_running {
        "running"
    } else {
        "not running"
    };
    format!(
        "{header}\n• Skills: {skills_status}\n• Session: {session_status}\n• Workspace: {workspace_status}\n• Daemon: {daemon_status}"
    )
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct FileTreeClipboard {
    pub rel_path: String,
    pub is_cut: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum FileTreePendingOp {
    NewFile { parent_dir: String },
    NewFolder { parent_dir: String },
    Rename { target_path: String },
}

#[derive(Clone, Debug)]
pub enum ContextMenuAction {
    OpenFile(String),
    OpenInEditor(String),
    OpenInFolder(String),
    CopyPath(String),
    CopyRelativePath(String),
    CopyFileItem(String),
    CutFileItem(String),
    PasteFileItem(String),
    DuplicateFileItem(String),
    NewFileIn(String),
    NewFolderIn(String),
    RenameFileItem(String),
    DeleteFileItem(String),
    InsertFileMention(String),
    CopyText(String),
    QuarkInfo(String),
    ToggleQuark(String),
    SetFlavor(String, hadron_lattice::Flavor),
    /// Adopt a catalogue quark into this repo (available → participating).
    AdoptQuark(String),
    /// Remove / delete a quark completely from both repo and global catalogue.
    RemoveQuark(String),
    /// Force-restart a resident quark's session (reap the subprocess, keep it seated).
    /// Offered only for `Transport::Acp` quarks — a one-shot CLI quark holds nothing
    /// resident to kill.
    RestartQuark(String),
    /// Promote message or turn to a nucleus lesson note (Capability #20).
    PromoteToNucleus {
        slug: String,
        fact: String,
        description: String,
    },
}

impl Chamber {
    fn new(
        view: ChamberView,
        events: Vec<Event>,
        prefs: ChamberPrefs,
        team: Team,
        global: Team,
        path: PathBuf,
        lock_file: Option<std::fs::File>,
        workspace_mode: WorkspaceMode,
        startup_error_toasts: Vec<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        crate::theme::set_active_workspace(Some(path.clone()));
        set_link_workspace_path(path.clone());
        set_link_editor_choice(prefs.editor.clone());
        let files = Vec::new();
        // `@`-mention autocomplete offers gitignored entries too (`d4679265`): a
        // wholly-ignored directory reaches us collapsed to one row (`target/`,
        // `.hadron/`), so the list gains ~16 entries, not the 51k files under them.
        let completion_files = std::rc::Rc::new(std::cell::RefCell::new(files.clone()));

        let selector_search = cx.new(|cx| {
            InputState::new(window, cx)
                .submit_on_enter(true)
                .placeholder("Search recent projects…")
        });

        // No `completion_provider`: the fork's LSP menu is drawn with `deferred()`
        // and paints off the bottom of the window (seven fixes could not move it —
        // see `completion-menu-draws-out-of-bounds`). The chat completions are our
        // own card instead (`completion_card_overlay`), driven from `InputEvent`.
        let input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(1, 12)
                .submit_on_enter(true)
                .placeholder("Type @quark a message…  (Enter to send · Shift+Enter for newline)")
        });
        let _input_sub = cx.subscribe_in(&input, window, Self::on_input_submit);

        let chat_search_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("Search chat…  (@actor, text)")
        });

        let log_search_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("Search events…  (@actor, to:@target, text)")
        });

        let repl_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Type /command, ?note query, or tool:name (Enter to run)…")
        });

        let file_tree_op_input = cx.new(|cx| {
            InputState::new(window, cx)
                .submit_on_enter(true)
                .placeholder("Enter file or folder name…")
        });
        let file_tree_filter_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Filter files…")
        });
        let workspace_search_input = cx.new(|cx| {
            InputState::new(window, cx)
                .submit_on_enter(true)
                .placeholder("Search code across workspace…")
        });
        let workspace_search_path_input = cx.new(|cx| {
            InputState::new(window, cx)
                .submit_on_enter(true)
                .placeholder("Path filter (e.g. crates/hadron-gluon)…")
        });
        let git_branch_filter_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Filter branches…")
        });
        let git_graph_filter_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Filter commits by hash, subject, author, ref…")
        });
        let git_diff_filter_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Filter changed files…")
        });
        let diff3way_filter_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Filter 3-way diff files…")
        });
        let visualizer_crate_filter_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Filter crates…")
        });
        let visualizer_features_filter_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Filter features by name, crate, entrypoint…")
        });
        let nucleus_search_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Filter notes by slug, title, path, content…")
        });
        let artifact_filter_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Filter artifacts by id, author, kind…")
        });

        let focus_handle = cx.focus_handle();
        window.focus(&focus_handle, cx);

        let settings_name = cx.new(|cx| InputState::new(window, cx).placeholder("Display name"));
        let settings_path = cx.new(|cx| InputState::new(window, cx).placeholder("/path/to/image.png"));
        let settings_model = cx.new(|cx| InputState::new(window, cx).placeholder("inherit catalogue default"));
        let settings_effort = cx.new(|cx| InputState::new(window, cx).placeholder("e.g. low, standard, high"));
        let settings_mode_config = cx.new(|cx| InputState::new(window, cx).placeholder("e.g. architect, code, ask"));
        let settings_new_role = cx.new(|cx| InputState::new(window, cx).placeholder("Enter skill name (e.g. security-auditor)..."));
        let settings_deny_skills = cx.new(|cx| InputState::new(window, cx).placeholder("e.g. writing-plans, brainstorming"));
        let settings_energy_limit = cx.new(|cx| InputState::new(window, cx).placeholder("e.g. 500000 (blank = default)"));
        let settings_temperature = cx.new(|cx| InputState::new(window, cx).placeholder("e.g. 0.1 for code, 0.8 for creative (blank = default)"));
        let settings_top_p = cx.new(|cx| InputState::new(window, cx).placeholder("e.g. 0.95 (blank = default)"));
        let settings_max_tokens = cx.new(|cx| InputState::new(window, cx).placeholder("e.g. 4096 (blank = default)"));
        let settings_max_exchanges = cx.new(|cx| InputState::new(window, cx).placeholder("12 (default)"));
        let settings_secret_var = cx.new(|cx| InputState::new(window, cx).placeholder(DEFAULT_SECRET_VAR));
        // `.masked(true)`: a password field — the stored value is never rendered back
        // into this input, on load or after Set/Clear (see `load_settings_inputs`).
        let settings_secret_value =
            cx.new(|cx| InputState::new(window, cx).masked(true).placeholder("value (write-only)"));
        let preset_filter = cx.new(|cx| InputState::new(window, cx).placeholder("Search providers…"));
        let custom_cli_vendor = cx.new(|cx| InputState::new(window, cx).placeholder("e.g. ollama"));
        let custom_cli_program = cx.new(|cx| InputState::new(window, cx).placeholder("e.g. ollama or /usr/local/bin/mytool"));
        let custom_cli_args = cx.new(|cx| InputState::new(window, cx).placeholder("space-separated, e.g. run llama3"));
        let acp_program = cx.new(|cx| InputState::new(window, cx).placeholder("e.g. npx, opencode, or an absolute path"));
        let acp_args = cx.new(|cx| InputState::new(window, cx).placeholder("space-separated, e.g. -y @scope/agent@latest"));
        let local_base_url = cx.new(|cx| InputState::new(window, cx).placeholder("http://localhost:11434"));
        let local_api_key = cx.new(|cx| InputState::new(window, cx).masked(true).placeholder("sk-… (write-only)"));
        let acp_model_select_state = cx.new(|cx| {
            SelectState::new(create_model_delegate("Inherit", &[], None), None, window, cx).searchable(true)
        });
        let http_model_select_state = cx.new(|cx| {
            SelectState::new(create_model_delegate("Inherit", &[], None), None, window, cx).searchable(true)
        });
        let general_model_select_state = cx.new(|cx| {
            SelectState::new(create_model_delegate("Inherit", &[], None), None, window, cx).searchable(true)
        });
        let wizard_model_select_state = cx.new(|cx| {
            SelectState::new(create_model_delegate("Default", &[], None), None, window, cx).searchable(true)
        });
        let mode_select_state = cx.new(|cx| {
            SelectState::new(create_model_delegate("Default", &[], None), None, window, cx).searchable(false)
        });
        let effort_select_state = cx.new(|cx| {
            SelectState::new(create_model_delegate("Inherit", &[], None), None, window, cx).searchable(false)
        });
        let info_model_select_state = cx.new(|cx| {
            SelectState::new(create_model_delegate("Inherit", &[], None), None, window, cx).searchable(true)
        });
        let info_effort_select_state = cx.new(|cx| {
            SelectState::new(create_model_delegate("Inherit", &[], None), None, window, cx).searchable(false)
        });
        let default_mode_select_state = cx.new(|cx| {
            SelectState::new(create_model_delegate("Ask", &["Write".into(), "Auto".into(), "Bypass".into()], None), None, window, cx).searchable(false)
        });
        let editor_select_state = cx.new(|cx| {
            SelectState::new(create_model_delegate("System", &["VS Code".into(), "Cursor".into(), "Zed".into(), "Sublime Text".into()], None), None, window, cx).searchable(false)
        });
        let nucleus_budget_select_state = cx.new(|cx| {
            SelectState::new(create_model_delegate("32 KiB", &["16 KiB".into(), "64 KiB".into(), "128 KiB".into()], None), None, window, cx).searchable(false)
        });
        let merge_strategy_select_state = cx.new(|cx| {
            SelectState::new(create_model_delegate("Fast-forward", &["Squash commit".into(), "GitHub PR mirror".into()], None), None, window, cx).searchable(false)
        });
        let theme_preset_select_state = cx.new(|cx| {
            SelectState::new(create_model_delegate("Obsidian Neutral (Default)", &[], None), None, window, cx).searchable(false)
        });
        let accent_choice_select_state = cx.new(|cx| {
            SelectState::new(create_model_delegate("Amethyst (Default)", &[], None), None, window, cx).searchable(false)
        });
        let ui_font_select_state = cx.new(|cx| {
            SelectState::new(create_model_delegate("Noto Sans (Default)", &[], None), None, window, cx).searchable(true)
        });
        let ui_font_size_select_state = cx.new(|cx| {
            SelectState::new(create_model_delegate("14px (Default)", &[], None), None, window, cx).searchable(false)
        });
        let mono_font_select_state = cx.new(|cx| {
            SelectState::new(create_model_delegate("Cascadia Code (Default)", &[], None), None, window, cx).searchable(true)
        });
        let mono_font_size_select_state = cx.new(|cx| {
            SelectState::new(create_model_delegate("13px (Default)", &[], None), None, window, cx).searchable(false)
        });
        let chat_density_select_state = cx.new(|cx| {
            SelectState::new(create_model_delegate("Comfortable (Standard Spacing)", &["Compact (Dense View)".into()], None), None, window, cx).searchable(false)
        });
        let timestamp_format_select_state = cx.new(|cx| {
            SelectState::new(create_model_delegate("24-Hour (15:04:05)", &["12-Hour (3:04:05 PM)".into(), "Relative (2m ago)".into()], None), None, window, cx).searchable(false)
        });
        let cursor_style_select_state = cx.new(|cx| {
            SelectState::new(create_model_delegate("Beam (Vertical Line)", &["Block (Full Rectangle)".into(), "Underline (Bottom Bar)".into()], None), None, window, cx).searchable(false)
        });
        let scrollback_select_state = cx.new(|cx| {
            SelectState::new(create_model_delegate("5,000 lines (Default)", &["1,000 lines".into(), "2,500 lines".into(), "10,000 lines".into(), "50,000 lines".into()], None), None, window, cx).searchable(false)
        });
        let volume_select_state = cx.new(|cx| {
            SelectState::new(create_model_delegate("50% (Default)", &["10%".into(), "25%".into(), "75%".into(), "100%".into()], None), None, window, cx).searchable(false)
        });
        let sound_theme_select_state = cx.new(|cx| {
            SelectState::new(create_model_delegate("Classic (Harmonic Chimes)", &["Synth (Electronic FM Blips)".into(), "Minimal (Soft Clicks & Pops)".into(), "Retro 8-Bit (Arcade Bleeps)".into()], None), None, window, cx).searchable(false)
        });
        let turn_deadline_select_state = cx.new(|cx| {
            SelectState::new(create_model_delegate("15 minutes (Default)", &["5 minutes".into(), "30 minutes".into(), "45 minutes".into(), "60 minutes".into()], None), None, window, cx).searchable(false)
        });
        let max_turn_wall_clock_select_state = cx.new(|cx| {
            SelectState::new(create_model_delegate("4 hours (Default)", &["1 hour".into(), "2 hours".into(), "8 hours".into()], None), None, window, cx).searchable(false)
        });
        let repo_monitor_interval_select_state = cx.new(|cx| {
            SelectState::new(create_model_delegate("5 minutes (Default)", &["1 minute".into(), "15 minutes".into(), "30 minutes".into()], None), None, window, cx).searchable(false)
        });
        let sandbox_mode_select_state = cx.new(|cx| {
            SelectState::new(create_model_delegate("Worktree Only", &["Strict (Offline)".into(), "Off (Host Direct)".into()], None), None, window, cx).searchable(false)
        });
        let settings_terminal_shell = cx.new(|cx| InputState::new(window, cx).placeholder("e.g. /bin/zsh, pwsh (blank = default)"));
        let settings_git_author_name = cx.new(|cx| InputState::new(window, cx).placeholder("e.g. Jane Doe (blank = git config)"));
        let settings_git_author_email = cx.new(|cx| InputState::new(window, cx).placeholder("e.g. jane@example.com (blank = git config)"));
        let settings_schedule_id = cx.new(|cx| InputState::new(window, cx).placeholder("e.g. weekly-security-audit"));
        let settings_schedule_cron = cx.new(|cx| {
            let mut s = InputState::new(window, cx).placeholder("e.g. @daily or 0 9 * * 1-5");
            s.set_value("@daily", window, cx);
            s
        });
        let settings_schedule_target = cx.new(|cx| {
            let mut s = InputState::new(window, cx).placeholder("@orchestrator");
            s.set_value("@orchestrator", window, cx);
            s
        });
        let settings_schedule_prompt = cx.new(|cx| InputState::new(window, cx).placeholder("Task instructions saved to .hadron/schedules/tasks/<id>/TASK.md..."));
        let settings_rule_id = cx.new(|cx| InputState::new(window, cx).placeholder("e.g. no-console-log"));
        let settings_rule_name = cx.new(|cx| InputState::new(window, cx).placeholder("e.g. Ban console.log in production"));
        let settings_rule_pattern = cx.new(|cx| InputState::new(window, cx).placeholder(r"e.g. \bconsole\.log\s*\("));
        let settings_rule_globs = cx.new(|cx| InputState::new(window, cx).placeholder("e.g. src/**/*.ts, src/**/*.tsx (blank = all)"));
        let settings_rule_message = cx.new(|cx| InputState::new(window, cx).placeholder("Remediation hint shown on gate rejection"));
        let settings_rule_test_path = cx.new(|cx| {
            let mut s = InputState::new(window, cx).placeholder("e.g. src/app.ts");
            s.set_value("src/app.ts", window, cx);
            s
        });
        let settings_rule_test_snippet = cx.new(|cx| InputState::new(window, cx).placeholder("Paste a sample added line to test rules live..."));
        let custom_cli_model = cx.new(|cx| InputState::new(window, cx).placeholder("model name (optional)"));
        let custom_cli_flag = cx.new(|cx| InputState::new(window, cx).placeholder("e.g. --prompt (blank = positional)"));
        let color_picker = cx.new(|cx| ColorPickerState::new(window, cx));
        let theme_name_input = cx.new(|cx| InputState::new(window, cx).placeholder("Theme Name"));
        let theme_color_hex_input = cx.new(|cx| InputState::new(window, cx).placeholder("#rrggbb"));
        let theme_color_picker = cx.new(|cx| ColorPickerState::new(window, cx));
        // Repaint the Settings overlay on every edit so its preview is live.
        let _settings_subs = vec![
            cx.subscribe_in(&settings_name, window, |this, _, _: &InputEvent, _, cx| {
                let key = this.settings_target.key().to_string();
                let is_quark = key != "human"
                    && key != "providers"
                    && key != "general"
                    && key != "appearance"
                    && key != "execution"
                    && key != "environment"
                    && key != "skills"
                    && key != "schedules"
                    && key != "gate_rules";
                if is_quark {
                    let typed = this.settings_name.read(cx).value().trim().to_string();
                    this.settings_name_error = this
                        .validate_current_quark_display_name(&typed, &key)
                        .err();
                } else {
                    this.settings_name_error = None;
                }
                cx.notify()
            }),
            cx.subscribe_in(&file_tree_filter_input, window, |_, _, _: &InputEvent, _, cx| {
                cx.notify()
            }),
            cx.subscribe_in(
                &workspace_search_input,
                window,
                |this, _, event: &InputEvent, _, cx| match event {
                    InputEvent::Change => this.run_workspace_search_debounced(cx),
                    InputEvent::PressEnter { .. } => this.run_workspace_search_in_background(cx),
                    _ => {}
                },
            ),
            cx.subscribe_in(
                &workspace_search_path_input,
                window,
                |this, _, event: &InputEvent, _, cx| match event {
                    InputEvent::Change => this.run_workspace_search_debounced(cx),
                    InputEvent::PressEnter { .. } => this.run_workspace_search_in_background(cx),
                    _ => {}
                },
            ),
            cx.subscribe_in(&git_branch_filter_input, window, |this, input, event: &InputEvent, _, cx| {
                if let InputEvent::Change = event {
                    this.git_branch_filter_query = input.read(cx).value().to_string();
                    this.git_cursor_branch = None;
                }
                cx.notify();
            }),
            cx.subscribe_in(&git_graph_filter_input, window, |this, input, event: &InputEvent, _, cx| {
                if let InputEvent::Change = event {
                    this.git_graph_filter_query = input.read(cx).value().to_string();
                    this.git_cursor_graph = None;
                    this.rebuild_graph_rows();
                }
                cx.notify();
            }),
            cx.subscribe_in(&git_diff_filter_input, window, |this, input, event: &InputEvent, _, cx| {
                if let InputEvent::Change = event {
                    this.git_diff_filter_query = input.read(cx).value().to_string();
                }
                cx.notify();
            }),
            cx.subscribe_in(&diff3way_filter_input, window, |this, input, event: &InputEvent, _, cx| {
                if let InputEvent::Change = event {
                    this.diff3way_filter_query = input.read(cx).value().to_string();
                    this.rebuild_diff3way_rows();
                }
                cx.notify();
            }),
            cx.subscribe_in(&visualizer_crate_filter_input, window, |this, input, event: &InputEvent, _, cx| {
                if let InputEvent::Change = event {
                    this.visualizer_crate_filter_query = input.read(cx).value().to_string();
                }
                cx.notify();
            }),
            cx.subscribe_in(&visualizer_features_filter_input, window, |this, input, event: &InputEvent, _, cx| {
                if let InputEvent::Change = event {
                    this.visualizer_features_query = input.read(cx).value().to_string();
                }
                cx.notify();
            }),
            cx.subscribe_in(&nucleus_search_input, window, |this, input, event: &InputEvent, _, cx| {
                if let InputEvent::Change = event {
                    this.visualizer_nucleus_query = input.read(cx).value().to_string();
                }
                cx.notify();
            }),
            cx.subscribe_in(&artifact_filter_input, window, |this, input, event: &InputEvent, _, cx| {
                if let InputEvent::Change = event {
                    this.artifact_filter_query = input.read(cx).value().to_string();
                }
                cx.notify();
            }),
            cx.subscribe_in(&chat_search_input, window, |this, input, event: &InputEvent, _, cx| {
                if let InputEvent::Change = event {
                    let query = input.read(cx).value().to_string();
                    this.set_chat_filter(&query, cx);
                }
            }),
            cx.subscribe_in(&log_search_input, window, |this, input, event: &InputEvent, _, cx| {
                if let InputEvent::Change = event {
                    let query = input.read(cx).value().to_string();
                    let kind = this.list_caches.log_kind();
                    this.set_log_filter(query, kind, cx);
                }
            }),
            cx.subscribe_in(&file_tree_op_input, window, |this, _, event: &InputEvent, window, cx| {
                if let InputEvent::PressEnter { .. } = event {
                    this.commit_file_tree_pending_op(window, cx);
                } else {
                    cx.notify();
                }
            }),
            cx.subscribe_in(&settings_path, window, |_, _, _: &InputEvent, _, cx| {
                cx.notify()
            }),
            // Re-render the add-quark wizard on every keystroke so the preset list
            // re-filters live as the search box is typed into.
            cx.subscribe_in(&preset_filter, window, |_, _, _: &InputEvent, _, cx| {
                cx.notify()
            }),
            cx.subscribe_in(&settings_rule_test_path, window, |_, _, _: &InputEvent, _, cx| {
                cx.notify()
            }),
            cx.subscribe_in(&settings_rule_test_snippet, window, |_, _, _: &InputEvent, _, cx| {
                cx.notify()
            }),
            cx.subscribe_in(&acp_model_select_state, window, |this, _, event: &SelectEvent<ModelSelectDelegate>, window, cx| {
                let SelectEvent::Confirm(selected) = event;
                let val = selected.as_ref().map(|v| v.as_ref()).unwrap_or("");
                this.settings_model.update(cx, |s, cx| s.set_value(val.to_string(), window, cx));
                this.commit_settings_inputs(cx);
                cx.notify();
            }),
            cx.subscribe_in(&http_model_select_state, window, |this, _, event: &SelectEvent<ModelSelectDelegate>, window, cx| {
                let SelectEvent::Confirm(selected) = event;
                let val = selected.as_ref().map(|v| v.as_ref()).unwrap_or("");
                this.settings_model.update(cx, |s, cx| s.set_value(val.to_string(), window, cx));
                this.commit_settings_inputs(cx);
                cx.notify();
            }),
            cx.subscribe_in(&general_model_select_state, window, |this, _, event: &SelectEvent<ModelSelectDelegate>, window, cx| {
                let SelectEvent::Confirm(selected) = event;
                let val = selected.as_ref().map(|v| v.as_ref()).unwrap_or("");
                this.settings_model.update(cx, |s, cx| s.set_value(val.to_string(), window, cx));
                this.commit_settings_inputs(cx);
                cx.notify();
            }),
            cx.subscribe_in(&wizard_model_select_state, window, |this, _, event: &SelectEvent<ModelSelectDelegate>, _window, cx| {
                let SelectEvent::Confirm(selected) = event;
                let val = selected.as_ref().map(|v| v.as_ref()).unwrap_or("");
                this.local_selected_model = if val.is_empty() { None } else { Some(val.to_string()) };
                cx.notify();
            }),
            cx.subscribe_in(&mode_select_state, window, |this, _, event: &SelectEvent<ModelSelectDelegate>, _window, cx| {
                let SelectEvent::Confirm(selected) = event;
                let val = selected.as_ref().map(|v| v.as_ref()).unwrap_or("");
                let target_key = this.settings_target.key().to_string();
                if target_key != "general" && target_key != "providers" {
                    if val.is_empty() {
                        this.clear_quark_mode(&target_key, cx);
                    } else if let Ok(m) = match val {
                        "Ask" => Ok(Mode::Ask),
                        "Write" => Ok(Mode::Write),
                        "Auto" => Ok(Mode::Auto),
                        "Bypass" => Ok(Mode::Bypass),
                        _ => Err(()),
                    } {
                        this.set_quark_mode(&target_key, m, cx);
                    }
                }
                cx.notify();
            }),
            cx.subscribe_in(&effort_select_state, window, |this, _, event: &SelectEvent<ModelSelectDelegate>, window, cx| {
                let SelectEvent::Confirm(selected) = event;
                let val = selected.as_ref().map(|v| v.as_ref()).unwrap_or("");
                this.settings_effort.update(cx, |s, cx| s.set_value(val.to_string(), window, cx));
                this.commit_settings_inputs(cx);
                cx.notify();
            }),
            cx.subscribe_in(&info_model_select_state, window, |this, _, event: &SelectEvent<ModelSelectDelegate>, window, cx| {
                let SelectEvent::Confirm(selected) = event;
                let val = selected.as_ref().map(|v| v.as_ref()).unwrap_or("");
                if let Some(qid) = this.info_panel.clone() {
                    this.set_quark_model(&qid, val, window, cx);
                }
            }),
            cx.subscribe_in(&info_effort_select_state, window, |this, _, event: &SelectEvent<ModelSelectDelegate>, window, cx| {
                let SelectEvent::Confirm(selected) = event;
                let val = selected.as_ref().map(|v| v.as_ref()).unwrap_or("");
                if let Some(qid) = this.info_panel.clone() {
                    this.set_quark_effort(&qid, val, window, cx);
                }
            }),
            cx.subscribe_in(&default_mode_select_state, window, |this, _, event: &SelectEvent<ModelSelectDelegate>, _window, cx| {
                let SelectEvent::Confirm(selected) = event;
                let val = selected.as_ref().map(|v| v.as_ref()).unwrap_or("");
                if let Ok(m) = match val {
                    "Ask" => Ok(Mode::Ask),
                    "Write" => Ok(Mode::Write),
                    "Auto" => Ok(Mode::Auto),
                    "Bypass" => Ok(Mode::Bypass),
                    _ => Err(()),
                } {
                    this.prefs.default_mode = m;
                    this.save_prefs_in_background(cx);
                }
                cx.notify();
            }),
            cx.subscribe_in(&editor_select_state, window, |this, _, event: &SelectEvent<ModelSelectDelegate>, _window, cx| {
                let SelectEvent::Confirm(selected) = event;
                let val = selected.as_ref().map(|v| v.as_ref()).unwrap_or("");
                if let Some(choice) = crate::sys::EDITOR_LADDER.iter().find(|e| e.label() == val) {
                    this.prefs.editor = choice.clone();
                    set_link_editor_choice(choice.clone());
                    this.save_prefs_in_background(cx);
                }
                cx.notify();
            }),
            cx.subscribe_in(&nucleus_budget_select_state, window, |this, _, event: &SelectEvent<ModelSelectDelegate>, _window, cx| {
                let SelectEvent::Confirm(selected) = event;
                let val = selected.as_ref().map(|v| v.as_ref()).unwrap_or("");
                if let Some(kb_str) = val.strip_suffix(" KiB") {
                    if let Ok(kb) = kb_str.parse::<usize>() {
                        this.team.nucleus_index_budget_kb = Some(kb);
                        this.nucleus_budget_kb = providers::nucleus_budget_kb_for(&this.team);
                        this.save_repo_team(cx);
                    }
                }
                cx.notify();
            }),
            cx.subscribe_in(&merge_strategy_select_state, window, |this, _, event: &SelectEvent<ModelSelectDelegate>, _window, cx| {
                let SelectEvent::Confirm(selected) = event;
                let val = selected.as_ref().map(|v| v.as_ref()).unwrap_or("");
                let strategy = match val {
                    "Squash commit" => hadron_lattice::MergeStrategy::Squash,
                    "GitHub PR mirror" => hadron_lattice::MergeStrategy::GitHubPr,
                    _ => hadron_lattice::MergeStrategy::FastForward,
                };
                this.team.merge_strategy = Some(strategy);
                this.save_repo_team(cx);
                cx.notify();
            }),
            cx.subscribe_in(&theme_preset_select_state, window, |this, _, event: &SelectEvent<ModelSelectDelegate>, _window, cx| {
                let SelectEvent::Confirm(selected) = event;
                let val = selected.as_ref().map(|v| v.as_ref()).unwrap_or("");
                if let Some(custom_name) = val.strip_prefix("Custom: ") {
                    if let Some(found) = this
                        .cached_custom_themes
                        .iter()
                        .find(|t| t.name == custom_name)
                        .cloned()
                    {
                        let label = format!("Custom Theme ({})", found.name);
                        this.prefs.custom_theme = Some(found);
                        this.prefs.theme_preset = None;
                        this.save_prefs_in_background(cx);
                        Self::apply_theme_and_typography(cx, &this.prefs);
                        this.show_toast(
                            toasts::ToastKind::Success,
                            format!("Theme set to {label}"),
                            Some(3),
                            cx,
                        );
                        cx.refresh_windows();
                        cx.notify();
                        return;
                    }
                    let custom_name = custom_name.to_string();
                    let field_path = this.path.clone();
                    cx.spawn(async move |this, cx| {
                        let all_themes = cx
                            .background_executor()
                            .spawn(async move { theme::load_custom_themes_for_field(Some(&field_path)) })
                            .await;
                        let found = all_themes.iter().find(|t| t.name == custom_name).cloned();
                        let _ = this.update(cx, |this, cx| {
                            this.apply_cached_custom_themes(all_themes);
                            if let Some(found) = found {
                                let label = format!("Custom Theme ({})", found.name);
                                this.prefs.custom_theme = Some(found);
                                this.prefs.theme_preset = None;
                                this.save_prefs_in_background(cx);
                                Self::apply_theme_and_typography(cx, &this.prefs);
                                this.show_toast(
                                    toasts::ToastKind::Success,
                                    format!("Theme set to {label}"),
                                    Some(3),
                                    cx,
                                );
                                cx.refresh_windows();
                            } else {
                                this.show_toast(
                                    toasts::ToastKind::Warning,
                                    "Custom theme not found on disk",
                                    Some(4),
                                    cx,
                                );
                            }
                            cx.notify();
                        });
                    })
                    .detach();
                    return;
                } else if let Some(preset) = config::ThemePreset::from_str(val) {
                    if preset.is_dark() {
                        this.last_dark_preset = preset;
                    }
                    this.prefs.theme_preset = Some(preset);
                    this.prefs.custom_theme = None;
                }
                this.save_prefs_in_background(cx);
                Self::apply_theme_and_typography(cx, &this.prefs);
                let label = if let Some(c) = &this.prefs.custom_theme {
                    format!("Custom Theme ({})", c.name)
                } else {
                    this.prefs.theme_preset.unwrap_or_default().label().to_string()
                };
                this.show_toast(
                    toasts::ToastKind::Success,
                    format!("Theme set to {label}"),
                    Some(3),
                    cx,
                );
                cx.refresh_windows();
                cx.notify();
            }),
            cx.subscribe_in(&accent_choice_select_state, window, |this, _, event: &SelectEvent<ModelSelectDelegate>, _window, cx| {
                let SelectEvent::Confirm(selected) = event;
                let val = selected.as_ref().map(|v| v.as_ref()).unwrap_or("");
                let accent = config::AccentChoice::from_str(val);
                this.prefs.accent_choice = accent;
                this.save_prefs_in_background(cx);
                Self::apply_theme_and_typography(cx, &this.prefs);
                let label = accent.unwrap_or_default().label();
                this.show_toast(
                    toasts::ToastKind::Success,
                    format!("Accent set to {label}"),
                    Some(3),
                    cx,
                );
                cx.refresh_windows();
                cx.notify();
            }),
            cx.subscribe_in(&ui_font_select_state, window, |this, _, event: &SelectEvent<ModelSelectDelegate>, _window, cx| {
                let SelectEvent::Confirm(selected) = event;
                let val = selected.as_ref().map(|v| v.as_ref()).unwrap_or("");
                if val.is_empty() || val == "Noto Sans (Default)" || val == "Noto Sans" {
                    this.prefs.ui_font_family = None;
                } else {
                    this.prefs.ui_font_family = Some(val.to_string());
                }
                this.save_prefs_in_background(cx);
                Self::apply_theme_and_typography(cx, &this.prefs);
                cx.refresh_windows();
                cx.notify();
            }),
            cx.subscribe_in(&ui_font_size_select_state, window, |this, _, event: &SelectEvent<ModelSelectDelegate>, _window, cx| {
                let SelectEvent::Confirm(selected) = event;
                let val = selected.as_ref().map(|v| v.as_ref()).unwrap_or("");
                let stripped = val.strip_suffix("px (Default)").or_else(|| val.strip_suffix("px")).unwrap_or(val);
                if let Ok(sz) = stripped.trim().parse::<f32>() {
                    if (sz - 14.0).abs() < 0.01 {
                        this.prefs.ui_font_size = None;
                    } else {
                        this.prefs.ui_font_size = Some(sz);
                    }
                    this.save_prefs_in_background(cx);
                    Self::apply_theme_and_typography(cx, &this.prefs);
                    cx.refresh_windows();
                    cx.notify();
                }
            }),
            cx.subscribe_in(&mono_font_select_state, window, |this, _, event: &SelectEvent<ModelSelectDelegate>, _window, cx| {
                let SelectEvent::Confirm(selected) = event;
                let val = selected.as_ref().map(|v| v.as_ref()).unwrap_or("");
                if val.is_empty() || val == "Cascadia Code (Default)" || val == "Cascadia Code" {
                    this.prefs.mono_font_family = None;
                } else {
                    this.prefs.mono_font_family = Some(val.to_string());
                }
                this.save_prefs_in_background(cx);
                Self::apply_theme_and_typography(cx, &this.prefs);
                cx.refresh_windows();
                cx.notify();
            }),
            cx.subscribe_in(&mono_font_size_select_state, window, |this, _, event: &SelectEvent<ModelSelectDelegate>, _window, cx| {
                let SelectEvent::Confirm(selected) = event;
                let val = selected.as_ref().map(|v| v.as_ref()).unwrap_or("");
                let stripped = val.strip_suffix("px (Default)").or_else(|| val.strip_suffix("px")).unwrap_or(val);
                if let Ok(sz) = stripped.trim().parse::<f32>() {
                    if (sz - 13.0).abs() < 0.01 {
                        this.prefs.mono_font_size = None;
                    } else {
                        this.prefs.mono_font_size = Some(sz);
                    }
                    this.save_prefs_in_background(cx);
                    Self::apply_theme_and_typography(cx, &this.prefs);
                    cx.refresh_windows();
                    cx.notify();
                }
            }),
            // Same reason: the custom-CLI form's "Save" button is only wired up once
            // vendor + program are non-empty (`can_save` in `providers_view`), so typing
            // into either must repaint the wizard for the button to light up live.
            cx.subscribe_in(&custom_cli_vendor, window, |_, _, _: &InputEvent, _, cx| {
                cx.notify()
            }),
            cx.subscribe_in(&custom_cli_program, window, |_, _, _: &InputEvent, _, cx| {
                cx.notify()
            }),
            // Same reason: "Connect" only lights up once a program has been typed.
            cx.subscribe_in(&acp_program, window, |_, _, _: &InputEvent, _, cx| {
                cx.notify()
            }),
            cx.subscribe_in(&selector_search, window, |this, _, event: &InputEvent, window, cx| {
                if let InputEvent::PressEnter { .. } = event {
                    let search_val = this.selector_search.read(cx).value().trim().to_string();
                    if !search_val.is_empty() {
                        let filtered: Vec<_> = this.prefs.recent_projects
                            .iter()
                            .filter(|p| {
                                p.display_name.eq_ignore_ascii_case(&search_val)
                                    || p.path.eq_ignore_ascii_case(&search_val)
                            })
                            .collect();
                        if let Some(first) = filtered.first() {
                            let path = first.path.clone();
                            this.open_project_path(&path, window, cx);
                        }
                        return;
                    }
                }
                cx.notify()
            }),
            // A colour chosen in the picker writes the current Settings identity's colour.
            cx.subscribe_in(
                &color_picker,
                window,
                |this, _, event: &ColorPickerEvent, _, cx| {
                    let ColorPickerEvent::Change(Some(hsla)) = event else {
                        return;
                    };
                    this.set_settings_color(hsla_to_hex(*hsla), cx);
                },
            ),
            cx.subscribe_in(&theme_name_input, window, |this, _, _: &InputEvent, _, cx| {
                let name = this.theme_name_input.read(cx).value().trim().to_string();
                if let Some(custom) = &mut this.prefs.custom_theme {
                    custom.name = if name.is_empty() { "Custom Theme".into() } else { name };
                }
                this.save_prefs_in_background(cx);
                theme::set_active_custom_theme(this.prefs.custom_theme.clone());
                cx.notify();
            }),
            cx.subscribe_in(&theme_color_hex_input, window, |this, _, _: &InputEvent, _, cx| {
                let hex_val = this.theme_color_hex_input.read(cx).value().trim().to_string();
                if let Some(token) = this.theme_selected_token {
                    if config::parse_hex_color(&hex_val).is_some() {
                        this.set_custom_theme_token_color(token, hex_val, cx);
                    }
                }
                cx.notify();
            }),
            cx.subscribe_in(
                &theme_color_picker,
                window,
                |this, _, event: &ColorPickerEvent, window, cx| {
                    let ColorPickerEvent::Change(Some(hsla)) = event else {
                        return;
                    };
                    if let Some(token) = this.theme_selected_token {
                        let hex = format!("#{:06x}", hsla_to_hex(*hsla));
                        this.set_custom_theme_token_color(token, hex.clone(), cx);
                        this.theme_color_hex_input.update(cx, |s, cx| s.set_value(hex, window, cx));
                    }
                },
            ),
            cx.subscribe_in(&chat_density_select_state, window, |this, _, event: &SelectEvent<ModelSelectDelegate>, _window, cx| {
                let SelectEvent::Confirm(selected) = event;
                let val = selected.as_ref().map(|v| v.as_ref()).unwrap_or("");
                if let Some(density) = config::ChatDensity::from_str(val) {
                    this.prefs.chat_density = density;
                    this.save_prefs_in_background(cx);
                    cx.refresh_windows();
                    cx.notify();
                }
            }),
            cx.subscribe_in(&timestamp_format_select_state, window, |this, _, event: &SelectEvent<ModelSelectDelegate>, _window, cx| {
                let SelectEvent::Confirm(selected) = event;
                let val = selected.as_ref().map(|v| v.as_ref()).unwrap_or("");
                if let Some(fmt) = config::TimestampFormat::from_str(val) {
                    this.prefs.timestamp_format = fmt;
                    this.save_prefs_in_background(cx);
                    cx.refresh_windows();
                    cx.notify();
                }
            }),
            cx.subscribe_in(&cursor_style_select_state, window, |this, _, event: &SelectEvent<ModelSelectDelegate>, _window, cx| {
                let SelectEvent::Confirm(selected) = event;
                let val = selected.as_ref().map(|v| v.as_ref()).unwrap_or("");
                if let Some(style) = config::TerminalCursorStyle::from_str(val) {
                    this.prefs.terminal_cursor_style = style;
                    this.save_prefs_in_background(cx);
                    cx.refresh_windows();
                    cx.notify();
                }
            }),
            cx.subscribe_in(&scrollback_select_state, window, |this, _, event: &SelectEvent<ModelSelectDelegate>, _window, cx| {
                let SelectEvent::Confirm(selected) = event;
                let val = selected.as_ref().map(|v| v.as_ref()).unwrap_or("");
                let num: usize = val.replace(',', "").split_whitespace().next().and_then(|s| s.parse().ok()).unwrap_or(5000);
                this.prefs.terminal_scrollback = num;
                this.save_prefs_in_background(cx);
                cx.notify();
            }),
            cx.subscribe_in(&volume_select_state, window, |this, _, event: &SelectEvent<ModelSelectDelegate>, _window, cx| {
                let SelectEvent::Confirm(selected) = event;
                let val = selected.as_ref().map(|v| v.as_ref()).unwrap_or("");
                let pct: f32 = val.trim_end_matches('%').split_whitespace().next().and_then(|s| s.parse().ok()).unwrap_or(50.0);
                let vol = pct / 100.0;
                this.prefs.audio.volume = vol;
                this.audio_manager.config.volume = vol;
                this.save_prefs_in_background(cx);
                this.audio_manager.trigger_cue(crate::app::audio::AudioCue::TurnFinish);
                cx.notify();
            }),
            cx.subscribe_in(&sound_theme_select_state, window, |this, _, event: &SelectEvent<ModelSelectDelegate>, _window, cx| {
                let SelectEvent::Confirm(selected) = event;
                let val = selected.as_ref().map(|v| v.as_ref()).unwrap_or("");
                if let Some(theme) = config::SoundTheme::from_str(val) {
                    this.prefs.audio.sound_theme = theme;
                    this.audio_manager.config.sound_theme = theme;
                    this.save_prefs_in_background(cx);
                    this.audio_manager.trigger_cue(crate::app::audio::AudioCue::MessageReceived);
                    cx.notify();
                }
            }),
            cx.subscribe_in(&turn_deadline_select_state, window, |this, _, event: &SelectEvent<ModelSelectDelegate>, _window, cx| {
                let SelectEvent::Confirm(selected) = event;
                let val = selected.as_ref().map(|v| v.as_ref()).unwrap_or("");
                let mins: u64 = val.split_whitespace().next().and_then(|s| s.parse().ok()).unwrap_or(15);
                let secs = mins * 60;
                this.team.turn_deadline_secs = Some(secs);
                this.prefs.turn_deadline_secs = Some(secs);
                this.save_repo_team(cx);
                this.save_prefs_in_background(cx);
                cx.notify();
            }),
            cx.subscribe_in(&max_turn_wall_clock_select_state, window, |this, _, event: &SelectEvent<ModelSelectDelegate>, _window, cx| {
                let SelectEvent::Confirm(selected) = event;
                let val = selected.as_ref().map(|v| v.as_ref()).unwrap_or("");
                let hours: u64 = val.split_whitespace().next().and_then(|s| s.parse().ok()).unwrap_or(4);
                let secs = hours * 3600;
                this.team.max_turn_wall_clock_secs = Some(secs);
                this.prefs.max_turn_wall_clock_secs = Some(secs);
                this.save_repo_team(cx);
                this.save_prefs_in_background(cx);
                cx.notify();
            }),
            cx.subscribe_in(&repo_monitor_interval_select_state, window, |this, _, event: &SelectEvent<ModelSelectDelegate>, _window, cx| {
                let SelectEvent::Confirm(selected) = event;
                let val = selected.as_ref().map(|v| v.as_ref()).unwrap_or("");
                let mins: u64 = val.split_whitespace().next().and_then(|s| s.parse().ok()).unwrap_or(5);
                let secs = mins * 60;
                this.prefs.repo_monitor_interval_secs = secs;
                this.save_prefs_in_background(cx);
                cx.notify();
            }),
            cx.subscribe_in(&sandbox_mode_select_state, window, |this, _, event: &SelectEvent<ModelSelectDelegate>, _window, cx| {
                let SelectEvent::Confirm(selected) = event;
                let val = selected.as_ref().map(|v| v.as_ref()).unwrap_or("");
                if let Some(m) = match val {
                    "Worktree Only" => Some(hadron_lattice::SandboxMode::WorktreeOnly),
                    "Strict (Offline)" => Some(hadron_lattice::SandboxMode::Strict),
                    "Off (Host Direct)" => Some(hadron_lattice::SandboxMode::Off),
                    _ => None,
                } {
                    this.set_sandbox_mode(m, cx);
                }
            }),
            cx.subscribe_in(&settings_terminal_shell, window, |this, _, _: &InputEvent, _, cx| {
                let val = this.settings_terminal_shell.read(cx).value().trim().to_string();
                this.prefs.terminal_shell = if val.is_empty() { None } else { Some(val) };
                this.save_prefs_in_background(cx);
                cx.notify();
            }),
            cx.subscribe_in(&settings_git_author_name, window, |this, _, _: &InputEvent, _, cx| {
                let val = this.settings_git_author_name.read(cx).value().trim().to_string();
                this.prefs.git_author_name = if val.is_empty() { None } else { Some(val.clone()) };
                this.team.git_author_name = if val.is_empty() { None } else { Some(val) };
                this.save_repo_team(cx);
                this.save_prefs_in_background(cx);
                cx.notify();
            }),
            cx.subscribe_in(&settings_git_author_email, window, |this, _, _: &InputEvent, _, cx| {
                let val = this.settings_git_author_email.read(cx).value().trim().to_string();
                this.prefs.git_author_email = if val.is_empty() { None } else { Some(val.clone()) };
                this.team.git_author_email = if val.is_empty() { None } else { Some(val) };
                this.save_repo_team(cx);
                this.save_prefs_in_background(cx);
                cx.notify();
            }),
        ];

        // Live tail: re-read the field on an interval so quark turns appended by
        // the gluon (a separate process) appear without interaction. Dumb full
        // re-read — the field is small and this matches the engine's own posture.
        // While the daemon's `daemon/subscribe` stream is up, a push wakes the loop
        // early for a light poll (field, live, gates — no workspace/process scan);
        // the timer keeps running underneath as the fallback and the heavy-scan cadence.
        // The loop ends when the entity is dropped (`update` returns `Err`).
        let rpc_subscription = (workspace_mode != WorkspaceMode::Selector)
            .then(|| crate::rpc_client::RpcSubscriptionHandle::spawn(path.clone()));
        let push_signal = rpc_subscription.as_ref().map(|s| s.signal());
        let mut last_health_scan: Option<std::time::Instant> = None;
        let mut tick_count: u64 = 0;
        let mut last_poll = std::time::Instant::now();
        let mut timer_due = if workspace_mode == WorkspaceMode::Selector {
            last_poll + reload::FIELD_POLL_INTERVAL
        } else {
            last_poll
        };
        cx.spawn(async move |this, cx| loop {
            let trigger = reload::wait_for_field_poll(
                cx.background_executor(),
                push_signal.as_ref(),
                timer_due,
                last_poll,
            )
            .await;
            last_poll = std::time::Instant::now();
            let push_tick = trigger == reload::PollTrigger::Push;
            if !push_tick {
                timer_due = last_poll + reload::FIELD_POLL_INTERVAL;
                // This poll already covers any push that landed while we slept.
                if let Some(signal) = &push_signal {
                    signal.take_dirty();
                }
            }

            let state = match this.update(cx, |chamber, _| {
                if chamber.workspace_mode == WorkspaceMode::Selector {
                    return None;
                }
                let need_health = chamber.prefs.repo_monitor
                    && (chamber.repo_health_report.is_none()
                        || last_health_scan.is_none_or(|t| {
                            t.elapsed()
                                >= Duration::from_secs(
                                    chamber.prefs.repo_monitor_interval_secs.max(10),
                                )
                        }));
                let prev_fp = if chamber.git_branches.is_some()
                    && chamber.git_remote_branches.is_some()
                {
                    chamber.git_branch_fingerprint.clone()
                } else {
                    None
                };
                let roster_ids: Vec<String> =
                    chamber.view.roster.iter().map(|r| r.id.clone()).collect();
                let terminal_pids: Vec<u32> = chamber
                    .terminals
                    .iter()
                    .filter_map(|t| t.term.as_ref().and_then(|pty| pty.process_id()))
                    .collect();
                let verified_git_ready = chamber.git_ready && chamber.git_ready_verified;
                let selected_branch = chamber.git_selected_branch.clone();
                let selected_worktree_path = chamber
                    .git_cursor_worktree
                    .and_then(|ix| chamber.git_worktrees.as_ref()?.get(ix))
                    .map(|wt| wt.path.clone());
                Some((
                    chamber.path.clone(),
                    chamber.repo_team_path(),
                    chamber.team.clone(),
                    chamber.global.clone(),
                    roster_ids,
                    chamber.file_tree_expanded.clone(),
                    chamber.right_rail_tab,
                    need_health,
                    prev_fp,
                    chamber.file_tree_paths.is_empty(),
                    chamber.last_plan_path.clone(),
                    verified_git_ready,
                    chamber.field_write_queue.clone(),
                    chamber.process_manager_open,
                    terminal_pids,
                    selected_branch,
                    selected_worktree_path,
                    chamber.file_tree_refresh_seq,
                    chamber.startup_skills_loaded,
                    chamber.git_branch_diff_seq,
                    chamber.git_working_diff_seq,
                    chamber.git_worktrees_refresh_seq,
                    chamber.mission_plan_refresh_seq,
                    chamber.current_graph_load_ticket(),
                ))
            }) {
                Ok(Some(s)) => s,
                Ok(None) => continue,
                Err(_) => break,
            };

            let is_wsl_path = crate::wsl::is_wsl_unc_path(&state.0);
            let do_workspace_scan = !push_tick
                && (!is_wsl_path
                    || state.9
                    || tick_count.is_multiple_of(5)
                    || matches!(state.6, RightRailTab::Git | RightRailTab::Mission));
            let scan_processes = !push_tick && (state.13 || tick_count.is_multiple_of(5));
            if !push_tick {
                tick_count = tick_count.wrapping_add(1);
            }
            if do_workspace_scan && state.7 {
                last_health_scan = Some(std::time::Instant::now());
            }

            let poll = cx
                .background_executor()
                .spawn(async move {
                    reload::FieldPoll::gather(
                        &state.0,
                        &state.12,
                        &state.1,
                        state.2,
                        state.3,
                        &state.4,
                        &state.5,
                        do_workspace_scan,
                        state.6 == RightRailTab::Git,
                        matches!(state.6, RightRailTab::Git | RightRailTab::Mission),
                        state.7,
                        state.11,
                        state.8.as_deref(),
                        state.10.as_deref(),
                        scan_processes,
                        &state.14,
                        state.15.as_deref(),
                        state.16.as_deref(),
                        state.17,
                        state.18,
                        state.19,
                        state.20,
                        state.21,
                        state.22,
                        state.23,
                    )
                })
                .await;

            let gate_outputs = push_signal
                .as_ref()
                .map(|s| s.take_gate_outputs())
                .unwrap_or_default();
            let gate_updates = push_signal
                .as_ref()
                .map(|s| s.take_gate_updates())
                .unwrap_or_default();
            if this
                .update(cx, |chamber, cx| {
                    let mut gate_changed = false;
                    let mut fresh_gate_output_quarks = Vec::new();
                    for out in gate_outputs {
                        let stream_str = match out.stream {
                            hadron_lattice::wire::GateStream::Stdout => "stdout",
                            hadron_lattice::wire::GateStream::Stderr => "stderr",
                        };
                        chamber.ingest_gate_output_line(&out.quark, stream_str, &out.line);
                        if !fresh_gate_output_quarks.iter().any(|q| q == &out.quark) {
                            fresh_gate_output_quarks.push(out.quark);
                        }
                        gate_changed = true;
                    }
                    for (quark, passed) in gate_updates {
                        chamber.mark_gate_finished(&quark, passed);
                        gate_changed = true;
                    }
                    chamber.reload_if_changed(poll, &fresh_gate_output_quarks, cx);
                    if gate_changed {
                        cx.notify();
                    }
                })
                .is_err()
            {
                break;
            }
        })
        .detach();


        // Terminal pump: while the Terminal tab holds a live PTY, size it to the
        // measured screen and repaint when new output arrives. Capped at ~10fps: a
        // repaint here re-renders the WHOLE window in software (llvmpipe, no GPU), so a
        // live TUI that emits every frame (an agent CLI's spinner/token counter) drove
        // a full-window raster ~30x/sec. A text terminal reads fine at 10fps, and
        // keystrokes still echo immediately (on_terminal_key notifies directly). Does
        // nothing (forces no frame) when the terminal is closed or idle.
        cx.spawn(async move |this, cx| loop {
            cx.background_executor()
                .timer(Duration::from_millis(100))
                .await;
            if this
                .update(cx, |chamber, cx| chamber.pump_terminal(cx))
                .is_err()
            {
                break;
            }
        })
        .detach();

        cx.spawn(async move |this, cx| loop {
            cx.background_executor()
                .timer(Duration::from_millis(100))
                .await;
            if this
                .update(cx, |chamber, cx| chamber.pump_visualizer(cx))
                .is_err()
            {
                break;
            }
        })
        .detach();

        // Precompute virtualized Chat & Log list caches atomically.
        let list_caches = list_caches::FieldListCaches::new(&view.messages);

        // The commit graph reads newest-first, so it anchors at the top — unlike the
        // chat/log lists, which follow the newest message at the bottom.
        // `measure_all` so the scrollbar thumb is honest: `ListState`'s content height
        // is the sum over *measured* items, and unmeasured ones count as zero — with
        // 2000+ rows and ~40 on screen the thumb would claim the list barely scrolls.
        // It measures once per `reset` (i.e. per `rebuild_graph_rows`), not per splice
        // or per frame, so the cost lands on Git-tab entry and nowhere else.
        let git_graph_list = gpui::ListState::new(0, gpui::ListAlignment::Top, px(400.))
            .measure_all();
        let diff3way_list = gpui::ListState::new(0, gpui::ListAlignment::Top, px(400.));

        let stats_scroll = ScrollHandle::new();
        // The Configured Providers list is every ADOPTED quark (resolved), so a
        // migrated repo whose seats are now overrides still lists them.
        let resolved_team = resolve_team(&team, &global);
        let providers = configured_providers(&resolved_team);
        // Resolved before `team` moves into the struct literal below.
        let nucleus_budget_kb = providers::nucleus_budget_kb_for(&team);

        // The real secret backend: the OS credential store, via the same
        // `KeyringStore` the daemon uses (`hadron_gluon::secrets`) — same service
        // name and account format, so a value set here in the chamber and a value
        // the daemon resolves at spawn are the SAME keychain entry.
        let secret_store: Box<dyn hadron_lattice::secrets::SecretStore> =
            Box::new(hadron_gluon::KeyringStore::new());

        // Defer disk, git, archive, skill, theme, and daemon scans onto the background
        // executor for both WSL and non-WSL workspaces so `open_window` paints frame 0
        // immediately (`reload_archives_in_background`, `refresh_custom_skill_ids_in_background`,
        // `refresh_custom_themes_in_background`, and the initial `FieldPoll` / `WorkspaceScan`).
        let (archived_messages, sessions) = (Vec::new(), Vec::new());
        let prompt_history: Vec<String> = view
            .messages
            .iter()
            .filter_map(|m| {
                if m.is_chat() && m.from.eq_ignore_ascii_case("human") {
                    Some(m.body.clone())
                } else {
                    None
                }
            })
            .collect();

        set_link_editor_choice(prefs.editor.clone());
        let (cached_skill_ids, cached_skill_corpus) =
            (Vec::new(), hadron_gluon::skills::builtins());
        let cached_custom_themes = Vec::new();
        let (git_ready, git_ready_verified) = if workspace_mode == WorkspaceMode::Selector {
            (false, true)
        } else {
            (true, false)
        };
        let git_base_branch = "main".to_string();
        let (
            cached_plan_paths,
            cached_active_plan_content,
            cached_plan_landed_commits,
            cached_nucleus_docs,
            cached_nucleus_fingerprint,
        ) = (
            Vec::new(),
            None,
            std::collections::HashSet::new(),
            (None, None, None),
            0,
        );
        let audio_manager = audio::AudioTelemetryManager::new(prefs.audio.clone());
        let rpc_endpoint = None;
        let last_prompt_cost = None;
        let active_cooldowns = std::collections::BTreeMap::new();
        let quark_notebooks = std::collections::HashMap::new();
        let schedule_snapshot = reload::ScheduleSnapshot::default();
        let overdue_schedule_jobs = schedule_snapshot.overdue_jobs;
        let cached_schedule_registry = schedule_snapshot.registry;
        let cached_schedule_due_statuses = schedule_snapshot.due_statuses;
        let cached_artifacts = Vec::new();
        let cached_dream_summary = None;

        let _window_activation_sub = cx.observe_window_activation(window, |this, window, cx| {
            if window.is_window_active() {
                this.recheck_updates_on_focus(cx);
            }
        });

        let initial_readiness = StartupReadinessInput::deferred_initial();
        let last_dark_preset = prefs
            .theme_preset
            .filter(|p| p.is_dark())
            .unwrap_or_default();

        let mut chamber = Chamber {
            view,
            prefs,
            team,
            global,
            resolved_team,
            path,
            secret_store,
            input,
            prompt_history,
            history_index: None,
            history_draft: String::new(),
            completion: None,
            ghost_completion: None,
            composer_preview_mode: false,
            composer_preview_scroll: ScrollHandle::new(),
            staged_images: Vec::new(),
            chat_drag_active: false,
            focus_handle,
            chat_tab: ChatTab::Chat,
            info_tab: InfoTab::Home,
            stats_window: StatsWindow::Current,
            archived_messages,
            sessions,
            right_rail_tab: RightRailTab::Terminal,
            visualizer_yaw: 0.0,
            visualizer_pitch: 0.25,
            visualizer_zoom: 1.0,
            visualizer_auto_spin: true,
            visualizer_selected_quark: None,
            visualizer_hovered_quark: None,
            visualizer_show_catalogue: true,
            visualizer_last_mouse: None,
            visualizer_drag_moved: false,
            visualizer_anim_secs: 0.0,
            visualizer_crates_dock_height: render::visualizer::CRATES_DOCK_DEFAULT_HEIGHT,
            visualizer_crates_inspector_height: render::visualizer::CRATES_INSPECTOR_DEFAULT_HEIGHT,
            visualizer_features_dock_height: render::visualizer::FEATURES_DOCK_DEFAULT_HEIGHT,
            visualizer_features_inspector_height: render::visualizer::FEATURES_INSPECTOR_DEFAULT_HEIGHT,
            visualizer_nucleus_dock_height: render::visualizer::NUCLEUS_DOCK_DEFAULT_HEIGHT,
            visualizer_nucleus_preview_height: render::visualizer::NUCLEUS_PREVIEW_DEFAULT_HEIGHT,
            visualizer_split_drag: None,
            visualizer_mode: VisualizerMode::Swarm3D,
            visualizer_selected_crate: None,
            visualizer_crate_filter_input,
            visualizer_crate_filter_query: String::new(),
            visualizer_crates_only_modified: false,
            visualizer_crates_zoom: 1.0,
            visualizer_crates_pan: (0.0, 0.0),
            visualizer_crates_last_mouse: None,
            visualizer_crates_drag_moved: false,
            visualizer_crates_canvas_size: std::cell::Cell::new((0.0, 0.0)),
            visualizer_features_filter_input,
            visualizer_features_query: String::new(),
            visualizer_features_modified_only: false,
            visualizer_features_selected: None,
            visualizer_features_hovered: None,
            visualizer_features_zoom: 1.0,
            visualizer_features_pan: (0.0, 0.0),
            visualizer_features_last_mouse: None,
            visualizer_features_drag_moved: false,
            visualizer_features_canvas_size: std::cell::Cell::new((0.0, 0.0)),
            features_dock_scroll: ScrollHandle::new(),
            features_inspector_scroll: ScrollHandle::new(),
            cached_feature_graph: std::cell::RefCell::new(None),
            cached_feature_graph_loading: std::cell::Cell::new(false),
            cached_features_fingerprint: 0,
            visualizer_selected_note: None,
            visualizer_nucleus_filter: None,
            nucleus_search_input,
            visualizer_nucleus_query: String::new(),
            nucleus_graph_zoom: 1.0,
            nucleus_graph_pan: (0.0, 0.0),
            nucleus_graph_yaw: render::nucleus_graph::NUCLEUS_DEFAULT_YAW,
            nucleus_graph_pitch: render::nucleus_graph::NUCLEUS_DEFAULT_PITCH,
            nucleus_graph_last_mouse: None,
            nucleus_graph_drag_moved: false,
            nucleus_graph_drag_mode: render::nucleus_graph::NucleusDragMode::Orbit,
            nucleus_graph_drag_action: None,
            nucleus_graph_canvas_center: std::cell::Cell::new((0.0, 0.0)),
            nucleus_graph_hovered_note: None,
            nucleus_notes_scroll: ScrollHandle::new(),
            nucleus_inspector_scroll: ScrollHandle::new(),
            nucleus_preview_scroll: ScrollHandle::new(),
            crates_dock_scroll: ScrollHandle::new(),
            crate_inspector_scroll: ScrollHandle::new(),
            cached_crate_graph: std::cell::RefCell::new(None),
            cached_crate_graph_loading: std::cell::Cell::new(false),
            cached_nucleus_graph: std::cell::RefCell::new(None),
            cached_nucleus_graph_loading: std::cell::Cell::new(false),
            selected_quark_ix: None,
            roster_tab: RosterTab::Active,
            app_menu_open: false,
            working_diff: None,
            changes_open_ixs: std::collections::HashSet::new(),
            changes_scroll: ScrollHandle::new(),
            git_branch_fingerprint: None,
            git_base_branch,
            git_branches: None,
            git_remote_branches: None,
            git_branch_scope: BranchScope::All,
            git_branch_unmerged_only: false,
            git_branch_filter_input,
            git_branch_filter_query: String::new(),
            git_graph_filter_input,
            git_graph_filter_query: String::new(),
            git_diff_filter_input,
            git_diff_filter_query: String::new(),
            git_fetching_remotes: false,
            git_worktrees: None,
            git_log_graph: None,
            git_scroll: ScrollHandle::new(),
            git_subtab: GitSubtab::Branches,
            mission_subtab: MissionSubtab::Plan,
            timeline_zoom: crate::model::timeline::TimelineZoom::All,
            timeline_view_mode: crate::model::timeline::TimelineViewMode::Swimlanes,
            timeline_status_filter: crate::model::timeline::TimelineStatusFilter::All,
            timeline_selected: None,
            timeline_pan_end: None,
            timeline_scrub: None,
            timeline_scroll: ScrollHandle::new(),
            timeline_list_scroll: ScrollHandle::new(),
            timeline_inspector_scroll: ScrollHandle::new(),
            cached_swarm_timeline: std::cell::RefCell::new(None),
            gate_streams: std::collections::BTreeMap::new(),
            selected_gate_quark: None,
            gate_test_filter: render::gate_explorer::GateTestFilter::All,
            gate_output_scroll: ScrollHandle::new(),
            repo_health_report: None,
            git_remote_info: None,
            github_issues: None,
            github_prs: None,
            github_actions: None,
            github_security_alerts: None,
            github_status_msg: None,
            github_refresh_seq: 0,
            github_refresh_in_flight_seq: None,
            last_github_refresh: None,
            inspector_focus: cx.focus_handle(),
            git_focus: cx.focus_handle(),
            git_cursor_branch: None,
            git_cursor_worktree: None,
            git_cursor_graph: None,
            git_selected_branch: None,
            git_branch_diff: None,
            git_branch_diff_seq: 0,
            git_branch_diff_loading: false,
            git_branch_open_ixs: Default::default(),
            git_working_diff_seq: 0,
            git_worktrees_refresh_seq: 0,
            git_selected_commit: None,
            git_commit_message: None,
            git_commit_diff: None,
            git_commit_diff_seq: 0,
            git_commit_diff_loading: false,
            git_commit_open_ixs: std::collections::HashSet::new(),
            git_diff_mode: gpui_component::diff::DiffMode::Unified,
            git_diff_states: std::cell::RefCell::new(std::collections::HashMap::new()),
            git_remote_actions_open: true,
            git_remote_security_open: true,
            git_remote_prs_open: true,
            git_remote_issues_open: true,
            git_initializing: false,
            quarks_auto_detecting: false,
            git_graph_query: crate::vcs::GraphQuery::default(),
            git_graph_loading: false,
            git_graph_load_seq: 0,
            git_graph_rows: Vec::new(),
            git_graph_list,
            plan_scroll: ScrollHandle::new(),
            dag_waves_scroll: ScrollHandle::new(),
            cached_plan_dag: std::cell::RefCell::new(None),
            cached_three_way_diff: std::cell::RefCell::new(None),
            cached_three_way_diff_loading: std::cell::Cell::new(false),
            cached_three_way_diff_seq: std::cell::Cell::new(0),
            cached_three_way_diff_loading_key: std::cell::RefCell::new(None),
            diff3way_filter_input,
            diff3way_filter_query: String::new(),
            diff3way_collapsed_files: std::collections::HashSet::new(),
            diff3way_auto_collapse_key: None,
            diff3way_rows: std::sync::Arc::new(Vec::new()),
            diff3way_list,
            inspector_resize_drag: None,
            tasks_scroll: ScrollHandle::new(),
            plan_collapsed_tasks: std::collections::HashSet::new(),
            plan_dag_expanded: false,
            plan_context_collapsed: true,
            plan_overview_collapsed: false,
            audio_intercom: audio_intercom::AudioIntercomBridge::new(),
            interactive_canvas: render::canvas::InteractiveCanvasState::new(),
            diff_steering: render::diff_steering::DiffSteeringState::new(),
            split_canvas: render::split_canvas::SplitCanvasState::new(),
            file_tree_previous_tab: None,
            last_plan_path: None,
            mission_plan_refresh_seq: 0,
            manual_plan_override_at_message_len: None,
            last_incomplete_task: None,
            list_caches,
            log_expanded: std::collections::HashSet::new(),
            chat_search_input,
            chat_search_open: false,
            last_dark_preset,
            log_search_input,
            stats_scroll,
            parsed_markdown: std::cell::RefCell::new(render::chat::ParsedMarkdownCache::default()),
            log_resolved_mentions: std::cell::RefCell::new(render::chat::ParsedMarkdownCache::default()),
            turn_summaries: std::cell::RefCell::new(std::collections::HashMap::new()),
            cached_stats: std::cell::RefCell::new(std::collections::HashMap::new()),
            stats_computing: std::cell::RefCell::new(std::collections::HashSet::new()),
            eval_scope: EvalScope::Current,
            cached_eval_report: std::cell::RefCell::new(None),
            eval_computing: std::cell::RefCell::new(std::collections::HashSet::new()),
            bounds_save_pending: false,
            process_manager_open: false,
            process_filter: ProcessFilter::All,
            processes_scroll: ScrollHandle::new(),
            settings_open: false,
            settings_target: SettingsTarget::Human,
            settings_fields_scroll: ScrollHandle::new(),
            settings_name,
            settings_path,
            settings_model,
            settings_effort,
            settings_mode_config,
            settings_new_role,
            settings_deny_skills,
            settings_energy_limit,
            settings_temperature,
            settings_top_p,
            settings_max_tokens,
            settings_max_exchanges,
            settings_secret_var,
            settings_secret_value,
            settings_secret_status: settings::SecretStatus::NotSet,
            settings_secret_applies: false,
            settings_model_params_applies: false,
            settings_advanced_expanded: false,
            settings_general_expanded: true,
            settings_standard_skills_expanded: false,
            settings_name_error: None,
            settings_schedule_id,
            settings_schedule_cron,
            settings_schedule_target,
            settings_schedule_prompt,
            settings_schedule_missed_policy: hadron_lattice::MissedPolicy::Ask,
            settings_schedule_status_msg: None,
            settings_rule_id,
            settings_rule_name,
            settings_rule_pattern,
            settings_rule_globs,
            settings_rule_message,
            settings_rule_severity: hadron_lattice::gate_rules::RuleSeverity::Block,
            settings_rule_skip_tests: true,
            settings_rule_status_msg: None,
            settings_rule_test_path,
            settings_rule_test_snippet,
            preset_filter,
            custom_cli_vendor,
            custom_cli_program,
            custom_cli_args,
            acp_program,
            acp_args,
            local_base_url,
            local_models: Vec::new(),
            local_selected_model: None,
            local_api_key,
            custom_cli_model,
            custom_cli_flag,
            custom_cli_channel: CliChannelChoice::default(),
            color_picker,
            pending_image_pick: None,
            _input_sub,
            _window_activation_sub,
            _settings_subs,
            providers,
            cached_available_agents:
                hadron_gluon::adapter::registry::QuarkKind::available_agents_from_registry(
                    hadron_gluon::adapter::registry::loader::bundled_registry().as_ref(),
                ),
            wizard_state: WizardState::None,
            acp_model_probe: None,
            acp_probe_seq: 0,
            cli_version_probes: std::collections::HashMap::new(),
            acp_model_select_state,
            acp_model_select_key: None,
            http_model_probe: None,
            http_model_select_state,
            http_model_select_key: None,
            general_model_select_state,
            general_model_select_key: None,
            wizard_model_select_state,
            wizard_model_select_key: None,
            mode_select_state,
            mode_select_key: None,
            effort_select_state,
            effort_select_key: None,
            info_model_select_state,
            info_model_select_key: None,
            info_effort_select_state,
            info_effort_select_key: None,
            default_mode_select_state,
            default_mode_select_key: None,
            editor_select_state,
            editor_select_key: None,
            nucleus_budget_select_state,
            nucleus_budget_select_key: None,
            merge_strategy_select_state,
            merge_strategy_select_key: None,
            theme_preset_select_state,
            theme_preset_select_key: None,
            accent_choice_select_state,
            accent_choice_select_key: None,
            ui_font_select_state,
            ui_font_select_key: None,
            ui_font_size_select_state,
            ui_font_size_select_key: None,
            mono_font_select_state,
            mono_font_select_key: None,
            mono_font_size_select_state,
            mono_font_size_select_key: None,
            chat_density_select_state,
            chat_density_select_key: None,
            timestamp_format_select_state,
            timestamp_format_select_key: None,
            cursor_style_select_state,
            cursor_style_select_key: None,
            scrollback_select_state,
            scrollback_select_key: None,
            volume_select_state,
            volume_select_key: None,
            sound_theme_select_state,
            sound_theme_select_key: None,
            turn_deadline_select_state,
            turn_deadline_select_key: None,
            max_turn_wall_clock_select_state,
            max_turn_wall_clock_select_key: None,
            repo_monitor_interval_select_state,
            repo_monitor_interval_select_key: None,
            sandbox_mode_select_state,
            sandbox_mode_select_key: None,
            settings_terminal_shell,
            settings_git_author_name,
            settings_git_author_email,
            theme_name_input,
            theme_color_hex_input,
            theme_selected_token: None,
            theme_category_tab: settings::ThemeCategoryTab::default(),
            theme_color_picker,
            toast_manager: init_toast_manager_with_startup_errors(&startup_error_toasts),
            last_team_config_warning: None,
            agy_bridge_probe: None,
            file_tree_paths: files,
            file_tree_refresh_seq: 0,
            file_tree_open_seq: 0,
            _lock_file: lock_file,
            git_statuses: std::collections::HashMap::new(),
            completion_files,
            file_tree_open: None,
            file_tree_open_highlight_line: None,
            file_tree_mode: FileTreeMode::Files,
            file_tree_expanded: std::collections::HashSet::new(),
            file_tree_clipboard: None,
            file_tree_pending_op: None,
            file_tree_op_input,
            file_tree_filter_input,
            file_tree_hide_ignored: false,
            workspace_search_input,
            workspace_search_path_input,
            workspace_search_case_sensitive: false,
            workspace_search_use_regex: false,
            workspace_search_seq: 0,
            workspace_search_cancel_seq: std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0)),
            workspace_search_loading: false,
            workspace_search_report: None,
            workspace_search_collapsed_files: std::collections::HashSet::new(),
            workspace_search_scroll: ScrollHandle::new(),
            terminals: Vec::new(),
            active_terminal_index: 0,
            terminal_grid_mode: false,
            terminal_split_mode: render::pty_grid::PtySplitMode::Single,
            terminal_focus: cx.focus_handle(),
            terminal_px: std::rc::Rc::new(std::cell::Cell::new(None)),
            terminal_warmup: 0,
            info_panel: None,
            about_open: false,
            changelog_open: false,
            shortcuts_open: false,
            repl_overlay_open: false,
            repl_input,
            repl_output: None,
            repl_query_seq: 0,
            file_tree_scroll: ScrollHandle::new(),
            file_tree_open_scroll: ScrollHandle::new(),
            completion_scroll: ScrollHandle::new(),
            terminal_grid_scroll: ScrollHandle::new(),
            last_live_activities: std::collections::HashMap::new(),
            last_gate_activities: Vec::new(),
            last_prompt_cost,
            active_cooldowns,
            quark_notebooks,
            last_live_timer_sec: None,
            last_gluon_running: initial_readiness.gluon_running,
            last_gluon_pid: None,
            last_hadron_processes: Vec::new(),
            rpc_endpoint,
            _rpc_subscription: rpc_subscription,
            nucleus_over_budget: false,
            nucleus_budget_kb,
            gluon_stopped_notice: false,
            update_state: UpdateState::default(),
            update_poll_generation: 0,
            last_update_check_at: None,
            audio_manager,
            workspace_mode,
            selector_search,
            project_switcher_open: false,
            events,
            field_write_queue: reload::FieldWriteQueue::new(),
            cached_skill_ids,
            cached_skill_corpus,
            startup_skills_loaded: initial_readiness.skills_loaded,
            startup_first_poll_applied: initial_readiness.first_poll_applied,
            startup_workspace_scan_applied: initial_readiness.workspace_scan_applied,
            cached_custom_skills: Vec::new(),
            cached_custom_themes,
            cached_plan_paths,
            cached_active_plan_content,
            cached_plan_landed_commits,
            cached_nucleus_docs,
            cached_nucleus_fingerprint,
            git_ready,
            git_ready_verified,
            overdue_schedule_jobs,
            cached_schedule_registry,
            cached_project_rules: hadron_lattice::gate_rules::ProjectRulesFile::default(),
            cached_project_rules_error: None,
            cached_git_hooks_status: None,
            cached_git_hooks_error: None,
            git_hooks_refresh_seq: 0,
            git_hooks_loading: false,
            cached_schedule_due_statuses,
            cached_artifacts,
            selected_artifact_id: None,
            selected_artifact_payload: None,
            artifact_load_seq: 0,
            artifact_kind_filter: None,
            artifact_filter_input,
            artifact_filter_query: String::new(),
            artifact_preview_scroll: ScrollHandle::new(),
            artifact_list_scroll: ScrollHandle::new(),
            cached_dream_summary,
            cached_wslconfig_advisory: None,
            cached_wsl_distros: Vec::new(),
            cached_auto_test_max_threads: None,
            cached_display_env: None,
            cached_sandbox_platform: None,
            cached_research_titles: std::collections::HashMap::new(),
            pending_research_title_paths: std::collections::HashSet::new(),
            visualizer_last_tick: None,
            visualizer_hit_nodes: std::rc::Rc::new(std::cell::RefCell::new(Vec::new())),
        };
        if workspace_mode != WorkspaceMode::Selector {
            chamber.update_active_plan();
            chamber.fetch_missing_research_titles(cx);
            if chamber.right_rail_tab == RightRailTab::Visualizer {
                chamber.warm_visualizer_graphs(cx);
            }
            chamber.reload_archives_in_background(cx);
            chamber.refresh_custom_skill_ids_in_background(cx);
        }
        chamber.refresh_custom_themes_in_background(cx);
        chamber.refresh_wsl_distros_in_background(cx);
        chamber.check_for_updates(cx);
        chamber
    }

    pub(super) fn refresh_custom_skill_ids_in_background(&self, cx: &mut Context<Self>) {
        let field_path = self.path.clone();
        let root = crate::vcs::repo_root_of(&self.path).to_path_buf();
        cx.spawn(async move |this, cx| {
            let (skills, corpus) = cx
                .background_executor()
                .spawn(async move {
                    (
                        crate::text::custom_skill_names(Some(&root)),
                        actions::resolve_skill_corpus_for_field(&field_path),
                    )
                })
                .await;
            let _ = this.update(cx, |chamber, cx| {
                let mut changed = !chamber.startup_skills_loaded;
                chamber.startup_skills_loaded = true;
                if chamber.cached_skill_ids != skills {
                    chamber.cached_skill_ids = skills;
                    changed = true;
                }
                if chamber.cached_skill_corpus != corpus {
                    chamber.cached_skill_corpus = corpus;
                    changed = true;
                }
                if changed {
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn startup_readiness_input(&self) -> StartupReadinessInput {
        StartupReadinessInput {
            skills_loaded: self.startup_skills_loaded,
            first_poll_applied: self.startup_first_poll_applied,
            workspace_scan_applied: self.startup_workspace_scan_applied,
            gluon_running: self.last_gluon_running,
            rpc_connected: self.rpc_endpoint.is_some(),
        }
    }

    pub(super) fn startup_readiness(&self) -> StartupReadiness {
        compute_startup_readiness(self.startup_readiness_input())
    }

    pub(super) fn startup_readiness_tooltip(&self) -> String {
        format_startup_readiness_tooltip(self.startup_readiness_input())
    }

    /// Resolve an actor's display identity: prefs overrides over code defaults.
    /// `actor` is `"human"` or a quark id (as it appears in [`MessageRow::from`]
    /// / [`RosterRow::id`]).
    fn resolve_identity(&self, actor: &str) -> ResolvedIdentity {
        let stored: Option<&Identity> = if actor == "human" {
            Some(&self.prefs.human)
        } else {
            self.prefs.quarks.get(actor)
        };
        let default_name = if actor == "human" {
            self.prefs
                .git_author_name
                .clone()
                .filter(|n| !n.trim().is_empty())
                .or_else(|| {
                    std::env::var("USER")
                        .or_else(|_| std::env::var("USERNAME"))
                        .ok()
                        .filter(|u| !u.trim().is_empty())
                })
                .unwrap_or_else(|| "You".to_string())
        } else {
            let mut c = actor.chars();
            match c.next() {
                None => String::new(),
                Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
            }
        };
        let roster_name = if stored.is_none() || stored.and_then(|i| i.display_name.as_deref()).is_none() {
            self.view.roster.iter().find(|r| r.id == actor).and_then(|r| r.display_name.clone())
        } else {
            None
        };
        let name = stored
            .and_then(|i| i.display_name.clone())
            .or_else(|| roster_name)
            .filter(|n| !n.trim().is_empty())
            .unwrap_or(default_name);
        let color: Hsla = stored
            .and_then(|i| i.color.as_deref())
            .and_then(parse_hex)
            .map(Into::into)
            .unwrap_or_else(|| theme::actor_hue(actor).into());
        let image = stored
            .and_then(|i| i.image_path.clone())
            .filter(|p| !p.trim().is_empty());
        ResolvedIdentity { name, color, image }
    }

    pub(super) fn active_terminal(&self) -> Option<&crate::pty::PtyTerminal> {
        self.terminals
            .get(self.active_terminal_index)
            .and_then(|tab| tab.term.as_ref())
    }

    pub(super) fn active_terminal_mut(&mut self) -> Option<&mut crate::pty::PtyTerminal> {
        let idx = self.active_terminal_index;
        self.terminals
            .get_mut(idx)
            .and_then(|tab| tab.term.as_mut())
    }

    pub(super) fn active_terminal_error(&self) -> Option<&str> {
        self.terminals
            .get(self.active_terminal_index)
            .and_then(|tab| tab.error.as_deref())
    }
}

/// Single source of truth for an entry in the Keyboard Shortcuts legend (`Ctrl+/`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct ShortcutEntry {
    pub keys: &'static str,
    pub description: &'static str,
}

/// Logical category in the Keyboard Shortcuts legend.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct ShortcutGroup {
    pub title: &'static str,
    pub entries: &'static [ShortcutEntry],
}

/// SSOT catalogue of Chamber keyboard shortcuts matching [`default_key_bindings`].
pub(super) const SHORTCUT_GROUPS: &[ShortcutGroup] = &[
    ShortcutGroup {
        title: "Navigation",
        entries: &[
            ShortcutEntry { keys: "F6", description: "Cycle global permission mode" },
            ShortcutEntry { keys: "F7", description: "Cycle sandbox confinement mode" },
            ShortcutEntry { keys: "Alt+Left / Alt+Right", description: "Switch Chat / Event Log / Stats tabs" },
            ShortcutEntry { keys: "Alt+Shift+Left / Right", description: "Switch Roster Active / All tabs" },
            ShortcutEntry { keys: "Alt+PageUp / PageDown", description: "Switch Inspector right-rail tabs" },
            ShortcutEntry { keys: "Alt+Up / Alt+Down", description: "Switch Stats time window" },
            ShortcutEntry { keys: "Ctrl+J / Ctrl+K", description: "Move Quark roster selection" },
            ShortcutEntry { keys: "Ctrl+Alt+Enter", description: "Open selected Quark info panel" },
            ShortcutEntry { keys: "Ctrl+O / Cmd+O", description: "Open Quick Project Switcher" },
            ShortcutEntry { keys: "F10 / Ctrl+M", description: "Open application menu" },
            ShortcutEntry { keys: "Ctrl+/ / Cmd+/", description: "Toggle Keyboard Shortcuts legend" },
            ShortcutEntry { keys: "Ctrl+Shift+L / Cmd+Shift+L", description: "Toggle Light / Dark theme" },
            ShortcutEntry { keys: "Escape", description: "Dismiss completions, modals, or previews" },
        ],
    },
    ShortcutGroup {
        title: "Chat & Composer",
        entries: &[
            ShortcutEntry { keys: "Ctrl+L / Cmd+L", description: "Focus chat composer input" },
            ShortcutEntry { keys: "Ctrl+Tab / Ctrl+`", description: "Toggle focus between Chat and Terminal" },
            ShortcutEntry { keys: "Ctrl+F / Cmd+F", description: "Find in Chat, Event Log, or active Inspector rail" },
            ShortcutEntry { keys: "Cmd+K / Ctrl+Shift+K", description: "Toggle Quick REPL & Nucleus scratchpad" },
            ShortcutEntry { keys: "Ctrl+C / Cmd+C", description: "Copy selected text" },
            ShortcutEntry { keys: "Enter", description: "Send message or accept completion" },
            ShortcutEntry { keys: "Shift+Enter", description: "Insert newline in composer" },
        ],
    },
    ShortcutGroup {
        title: "Inspector & Terminals",
        entries: &[
            ShortcutEntry { keys: "Ctrl+Shift+T", description: "Open new terminal tab" },
            ShortcutEntry { keys: "Ctrl+Shift+W", description: "Close active terminal tab" },
            ShortcutEntry { keys: "Ctrl+PageUp / PageDown", description: "Cycle terminal tabs (also Ctrl+Shift+[ / ])" },
            ShortcutEntry { keys: "Ctrl+Shift+C", description: "Copy terminal selection or screen" },
        ],
    },
    ShortcutGroup {
        title: "Git & Diffs",
        entries: &[
            ShortcutEntry { keys: "Alt+1 .. Alt+6", description: "Jump to Git subtab (1..6 when Git rail focused)" },
            ShortcutEntry { keys: "Alt+J / Alt+K", description: "Move Git cursor (J / K / Arrows when focused)" },
            ShortcutEntry { keys: "Alt+Enter", description: "Open selected Git item (Enter / Space when focused)" },
            ShortcutEntry { keys: "Alt+[ / Alt+]", description: "Cycle Git subtabs ([ / ] when Git rail focused)" },
        ],
    },
];

/// Every chord the chamber binds at startup. A free function (not an inline
/// array inside `run`) so a test can assert a chord is actually bound without
/// opening a window.
fn default_key_bindings() -> Vec<KeyBinding> {
    vec![
        // Verified-free (was shift-tab, dead while typing — see above).
        KeyBinding::new("f6", CycleMode, Some(KEY_CONTEXT)),
        KeyBinding::new("f7", CycleSandbox, Some(KEY_CONTEXT)),
        // Chat column tabs (Chat / Log / Stats).
        KeyBinding::new("alt-right", NextChatTab, None),
        KeyBinding::new("alt-left", PrevChatTab, None),
        // Roster filter tabs (Active / All).
        KeyBinding::new("alt-shift-right", NextRosterTab, None),
        KeyBinding::new("alt-shift-left", PrevRosterTab, None),
        // Right rail tabs (Terminal / Files / Changes / Plan).
        KeyBinding::new("alt-pagedown", NextInspectorTab, None),
        KeyBinding::new("alt-pageup", PrevInspectorTab, None),
        // Stats time window (Session / Week / Month / All time).
        KeyBinding::new("alt-down", NextStatsSubTab, None),
        KeyBinding::new("alt-up", PrevStatsSubTab, None),
        // Roster cursor (vim-style j/k) and open-selected.
        KeyBinding::new("ctrl-j", NextQuark, Some(KEY_CONTEXT)),
        KeyBinding::new("ctrl-k", PrevQuark, Some(KEY_CONTEXT)),
        KeyBinding::new("ctrl-alt-enter", ToggleSelectedQuark, Some(KEY_CONTEXT)),
        // App menu overlay — F10 (the conventional "focus the menu" key) plus
        // `ctrl-m` as a chord that reaches the menu without leaving the home row.
        // Both are scoped: the text input's key context claims neither.
        KeyBinding::new("f10", OpenMenu, Some(KEY_CONTEXT)),
        KeyBinding::new("ctrl-m", OpenMenu, Some(KEY_CONTEXT)),
        // Multi-terminal PTY shortcuts
        KeyBinding::new("ctrl-shift-t", NewTerminalTab, None),
        KeyBinding::new("ctrl-shift-w", CloseTerminalTab, None),
        KeyBinding::new("ctrl-pagedown", NextTerminalTab, None),
        KeyBinding::new("ctrl-pageup", PrevTerminalTab, None),
        KeyBinding::new("ctrl-shift-]", NextTerminalTab, None),
        KeyBinding::new("ctrl-shift-[", PrevTerminalTab, None),
        // Chat input <-> terminal focus toggle (`ctrl-tab` / `ctrl-``).
        // Global so it fires from either side.
        KeyBinding::new("ctrl-tab", ToggleFocus, None),
        KeyBinding::new("ctrl-`", ToggleFocus, None),
        // Global chat prompt focus hotkey (Cmd+L / Ctrl+L) to focus chat from anywhere.
        KeyBinding::new("cmd-l", FocusChat, None),
        KeyBinding::new("ctrl-l", FocusChat, None),
        // Find in the current view: Chat -> `/find ` in the composer, Log -> its search box.
        KeyBinding::new("cmd-f", FindInView, None),
        KeyBinding::new("ctrl-f", FindInView, None),
        KeyBinding::new("ctrl-shift-f", FocusWorkspaceSearch, None),
        KeyBinding::new("cmd-shift-f", FocusWorkspaceSearch, None),
        // Quick REPL & Tool Scratchpad overlay (Capability #16)
        KeyBinding::new("cmd-k", ToggleReplOverlay, None),
        KeyBinding::new("ctrl-shift-k", ToggleReplOverlay, None),
        // Quick Project Switcher (Ctrl+O / Cmd+O)
        KeyBinding::new("ctrl-o", ToggleProjectSwitcher, None),
        KeyBinding::new("cmd-o", ToggleProjectSwitcher, None),
        // Keyboard Shortcuts legend (Ctrl+/ / Cmd+/)
        KeyBinding::new("ctrl-/", ToggleShortcuts, None),
        KeyBinding::new("cmd-/", ToggleShortcuts, None),
        // Light / Dark theme polarity toggle (Ctrl+Shift+L / Cmd+Shift+L)
        KeyBinding::new("ctrl-shift-l", ToggleThemePolarity, None),
        KeyBinding::new("cmd-shift-l", ToggleThemePolarity, None),
        // Global keyboard dismiss (Escape) to drop completions, modals, overlays, or return focus.
        KeyBinding::new("escape", Dismiss, None),
        // Global text copy (Cmd+C / Ctrl+C / Ctrl+Shift+C) to copy selection from terminal or chat
        #[cfg(target_os = "macos")]
        KeyBinding::new("cmd-c", gpui_component::input::Copy, None),
        #[cfg(not(target_os = "macos"))]
        KeyBinding::new("ctrl-c", gpui_component::input::Copy, None),
        #[cfg(not(target_os = "macos"))]
        KeyBinding::new("ctrl-shift-c", TerminalCopy, None),
        // Git Rail scoped shortcuts (when Git panel has focus, but NOT inside nested text inputs)
        KeyBinding::new("1", SelectGitBranches, Some(GIT_KEY_BINDING_CONTEXT)),
        KeyBinding::new("2", SelectGitWorktrees, Some(GIT_KEY_BINDING_CONTEXT)),
        KeyBinding::new("3", SelectGitChanges, Some(GIT_KEY_BINDING_CONTEXT)),
        KeyBinding::new("4", SelectGitGraph, Some(GIT_KEY_BINDING_CONTEXT)),
        KeyBinding::new("5", SelectGitDiff3Way, Some(GIT_KEY_BINDING_CONTEXT)),
        KeyBinding::new("6", SelectGitRemote, Some(GIT_KEY_BINDING_CONTEXT)),
        KeyBinding::new("j", NextGitItem, Some(GIT_KEY_BINDING_CONTEXT)),
        KeyBinding::new("k", PrevGitItem, Some(GIT_KEY_BINDING_CONTEXT)),
        KeyBinding::new("down", NextGitItem, Some(GIT_KEY_BINDING_CONTEXT)),
        KeyBinding::new("up", PrevGitItem, Some(GIT_KEY_BINDING_CONTEXT)),
        KeyBinding::new("enter", OpenGitItem, Some(GIT_KEY_BINDING_CONTEXT)),
        KeyBinding::new("space", OpenGitItem, Some(GIT_KEY_BINDING_CONTEXT)),
        KeyBinding::new("]", NextGitSubtab, Some(GIT_KEY_BINDING_CONTEXT)),
        KeyBinding::new("[", PrevGitSubtab, Some(GIT_KEY_BINDING_CONTEXT)),
        // Git Rail global chords
        KeyBinding::new("alt-1", SelectGitBranches, None),
        KeyBinding::new("alt-2", SelectGitWorktrees, None),
        KeyBinding::new("alt-3", SelectGitChanges, None),
        KeyBinding::new("alt-4", SelectGitGraph, None),
        KeyBinding::new("alt-5", SelectGitDiff3Way, None),
        KeyBinding::new("alt-6", SelectGitRemote, None),
        KeyBinding::new("alt-]", NextGitSubtab, None),
        KeyBinding::new("alt-[", PrevGitSubtab, None),
        KeyBinding::new("alt-j", NextGitItem, None),
        KeyBinding::new("alt-k", PrevGitItem, None),
        KeyBinding::new("alt-enter", OpenGitItem, None),
    ]
}

/// The first UI font family whose **bold actually renders**.
///
/// GPUI has no CSS font-stack parsing. `Theme::font_family` is ONE literal family name,
/// matched exactly against the platform font database (`cosmic_text_system.rs`'s
/// `load_family` compares `*name == family.0`), so gpui-component's non-macOS default —
/// `"Inter, Segoe UI, DejaVu Sans, Liberation Sans, sans-serif"` — matches nothing at all.
///
/// The miss is **silent, and it eats bold specifically**: `TextSystem::resolve_font` falls
/// through to its own hardcoded fallback stack, and every entry in that stack is built with
/// `font(family)`, i.e. `FontWeight::default()`. Bold and regular then resolve to the SAME
/// regular face, so `**bold**` renders flat while everything else looks fine. Three fixes
/// were shipped against this symptom (`3001c67`, `59479e8`) by swapping one unresolvable
/// name for another — `.SystemUIFont` maps to "IBM Plex Sans" on Linux, which is not
/// installed on this box either.
///
/// `TextSystem::font_id` — the one that reports the miss — is private, so the probe uses
/// the observable consequence instead: resolve the family at bold and at regular and
/// compare the two `FontId`s. Different ids mean the family resolved AND has a real bold
/// face. Equal ids mean either the family missed (both landed on the same fallback) or it
/// has no bold face — both render flat, so both are rejected. This is the property we
/// actually care about, which is why it is checked rather than "is the name installed".
fn first_family_with_a_real_bold(cx: &App, candidates: &[&str]) -> SharedString {
    let text_system = cx.text_system();
    candidates
        .iter()
        .copied()
        .filter(|&name| !crate::fonts::is_emoji_or_symbol_font(name))
        .find(|&name| {
            let regular = gpui::font(name);
            text_system.resolve_font(&regular.clone().bold()) != text_system.resolve_font(&regular)
        })
        .map(SharedString::from)
        .unwrap_or_else(|| ".SystemUIFont".into())
}

fn font_family_with_a_real_bold(cx: &App, preferred: Option<&str>) -> SharedString {
    let mut candidates: Vec<&str> = Vec::new();
    if let Some(p) = preferred {
        if !p.trim().is_empty() {
            candidates.push(p);
        }
    }
    candidates.extend_from_slice(&[
        crate::fonts::UI_FAMILY,
        "Noto Sans",
        "Inter",
        "Geist",
        ".SystemUIFont", // the real system face on macOS/Windows; "IBM Plex Sans" on Linux
        "Segoe UI",
        "Ubuntu",
        "Cantarell",
        "DejaVu Sans",
    ]);
    first_family_with_a_real_bold(cx, &candidates)
}

fn mono_family_with_a_real_bold(cx: &App, preferred: Option<&str>) -> SharedString {
    let mut candidates: Vec<&str> = Vec::new();
    if let Some(p) = preferred {
        if !p.trim().is_empty() {
            candidates.push(p);
        }
    }
    candidates.extend_from_slice(&[
        crate::fonts::MONO_FAMILY,
        "Cascadia Code",
        "JetBrains Mono",
        "Fira Code",
        "DejaVu Sans Mono",
        "Liberation Mono",
        "monospace",
    ]);
    first_family_with_a_real_bold(cx, &candidates)
}

impl Chamber {
    /// Show a lightweight floating toast notification.
    pub fn show_toast(
        &mut self,
        kind: ToastKind,
        message: impl Into<String>,
        duration_secs: Option<u64>,
        cx: &mut Context<Self>,
    ) {
        self.toast_manager.push(kind, message, duration_secs);
        cx.notify();
    }

    /// Dismiss a toast notification by id.
    pub fn dismiss_toast(&mut self, id: usize, cx: &mut Context<Self>) {
        self.toast_manager.dismiss(id);
        cx.notify();
    }

    /// Select an artifact from the Artifact Bus and load its full payload off-thread.
    pub(super) fn select_artifact(&mut self, id: String, cx: &mut Context<Self>) {
        self.artifact_load_seq = self.artifact_load_seq.wrapping_add(1);
        let seq = self.artifact_load_seq;
        self.selected_artifact_id = Some(id.clone());
        self.selected_artifact_payload = None;
        self.artifact_preview_scroll
            .set_offset(gpui::point(px(0.0), px(0.0)));
        let root = crate::vcs::repo_root_of(&self.path).to_path_buf();
        let expected_id = id.clone();
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    hadron_lattice::artifacts::read_artifact_full(&root, &id)
                        .map_err(|e| format!("{e:#}"))
                })
                .await;
            let _ = this.update(cx, |chamber, cx| {
                if chamber.artifact_load_seq == seq
                    && chamber.selected_artifact_id.as_deref() == Some(expected_id.as_str())
                {
                    chamber.selected_artifact_payload = Some(res);
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    /// Delete the currently selected artifact off-thread with optimistic removal.
    pub(super) fn delete_selected_artifact(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.selected_artifact_id.clone() else {
            return;
        };
        let removed_entry = self
            .cached_artifacts
            .iter()
            .find(|a| a.id == id)
            .cloned();
        self.artifact_load_seq = self.artifact_load_seq.wrapping_add(1);
        self.cached_artifacts.retain(|a| a.id != id);
        self.selected_artifact_id = None;
        self.selected_artifact_payload = None;
        cx.notify();

        let root = crate::vcs::repo_root_of(&self.path).to_path_buf();
        let id_toast = id.clone();
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    hadron_lattice::artifacts::delete_artifact(&root, &id)
                        .map_err(|e| format!("{e:#}"))
                })
                .await;
            let _ = this.update(cx, |chamber, cx| match res {
                Ok(true) => {
                    chamber.show_toast(
                        ToastKind::Success,
                        format!("Deleted artifact `{id_toast}`"),
                        Some(3),
                        cx,
                    );
                }
                Ok(false) => {
                    chamber.show_toast(
                        ToastKind::Info,
                        format!("Artifact `{id_toast}` was already removed"),
                        Some(3),
                        cx,
                    );
                }
                Err(err) => {
                    if let Some(entry) = removed_entry {
                        if !chamber.cached_artifacts.iter().any(|a| a.id == entry.id) {
                            chamber.cached_artifacts.push(entry);
                            chamber
                                .cached_artifacts
                                .sort_by(|a, b| b.created_at.cmp(&a.created_at));
                        }
                    }
                    chamber.show_toast(
                        ToastKind::Error,
                        format!("Failed to delete artifact `{id_toast}`: {err}"),
                        Some(5),
                        cx,
                    );
                }
            });
        })
        .detach();
    }

    /// Apply typography preferences (families and font sizes) and color presets to gpui-component's Theme.
    pub(super) fn apply_theme_and_typography(cx: &mut App, prefs: &ChamberPrefs) {
        let ui_font = font_family_with_a_real_bold(cx, prefs.ui_font_family.as_deref());
        let mono_font = mono_family_with_a_real_bold(cx, prefs.mono_font_family.as_deref());
        let ui_size = prefs.ui_font_size.unwrap_or(14.0);
        let mono_size = prefs.mono_font_size.unwrap_or(13.0);

        if let Some(custom) = &prefs.custom_theme {
            theme::set_active_custom_theme(Some(custom.clone()));
        } else {
            let preset = prefs.theme_preset.unwrap_or_default();
            let accent = prefs.accent_choice.unwrap_or_default();
            theme::set_active_preset(preset);
            theme::set_active_accent(accent);
        }

        let mode = theme_mode_for_is_dark(theme::is_dark());
        Theme::change(mode, None, cx);

        let bg_base = theme::bg_base();
        let bg_surf = theme::bg_surface();
        let bg_surf_raised = theme::bg_surface_raised();
        let bg_elev = theme::bg_elevated();
        let canvas = theme::canvas_base();
        let in_bg = theme::input_bg();
        let brd = theme::border();
        let pop = theme::popover();
        let acc = theme::accent();
        let acc_sec = theme::accent_secondary();
        let txt = theme::text();
        let txt_sec = theme::text_secondary();
        let txt_muted = theme::text_muted();
        let succ = theme::success();
        let warn = theme::warning();
        let err = theme::error();
        let inf = theme::info();
        let lnk = theme::link();
        let cmd = theme::command();

        Theme::update(cx, |t| {
            t.mode = mode;
            t.background = canvas;
            t.foreground = txt.into();
            t.title_bar = bg_surf.into();
            t.title_bar_border = brd.into();
            t.window_border = theme::window_border().into();
            t.window_radius = crate::window_frame::FRAME_RADIUS;

            t.border = brd.into();
            t.input = in_bg.into();
            // Keep focused inputs slim (`1px` `t.ring` border only) instead of painting
            // gpui-component's external `3px` focus-ring halo (which creates a 4px border
            // and gets clipped by `overflow_hidden()` rail containers).
            t.focus_ring = false;
            t.ring = acc
                .opacity(if theme::is_dark() { 0.55 } else { 0.65 })
                .into();
            t.caret = theme::caret().into();
            t.drag_border = acc.into();
            t.drop_target = acc.opacity(0.2).into();
            t.selection = theme::selection_bg().into();
            t.overlay = theme::backdrop_scrim().into();

            t.popover = pop.into();
            t.popover_foreground = txt.into();
            t.accordion = bg_surf.into();
            t.group_box = bg_base.into();
            t.group_box_foreground = txt.into();
            t.description_list_label = bg_base.into();
            t.description_list_label_foreground = txt_sec.into();
            t.skeleton = bg_surf_raised.into();
            t.progress_bar = acc.into();
            t.switch = bg_surf_raised.into();
            t.switch_thumb = txt.into();
            t.slider_bar = acc.into();
            t.slider_thumb = pop.into();

            t.muted = bg_elev.into();
            t.muted_foreground = txt_muted.into();
            t.secondary = bg_surf.into();
            t.secondary_hover = bg_surf_raised.into();
            t.secondary_active = bg_elev.into();
            t.secondary_foreground = txt_sec.into();
            t.accent = theme::surface_active().into();
            t.accent_foreground = txt.into();

            t.primary = acc.into();
            t.primary_hover = acc.opacity(0.88).into();
            t.primary_active = acc.opacity(0.76).into();
            t.primary_foreground = theme::contrast_foreground_for_bg(acc);

            t.success = succ.into();
            t.success_hover = succ.opacity(0.88).into();
            t.success_active = succ.opacity(0.76).into();
            t.success_foreground = theme::contrast_foreground_for_bg(succ);

            t.warning = warn.into();
            t.warning_hover = warn.opacity(0.88).into();
            t.warning_active = warn.opacity(0.76).into();
            t.warning_foreground = theme::contrast_foreground_for_bg(warn);

            t.info = inf.into();
            t.info_hover = inf.opacity(0.88).into();
            t.info_active = inf.opacity(0.76).into();
            t.info_foreground = theme::contrast_foreground_for_bg(inf);

            t.danger = err.into();
            t.danger_hover = err.opacity(0.88).into();
            t.danger_active = err.opacity(0.76).into();
            t.danger_foreground = theme::contrast_foreground_for_bg(err);

            t.button = bg_surf.into();
            t.button_hover = bg_surf_raised.into();
            t.button_active = bg_elev.into();
            t.button_foreground = txt.into();
            t.button_primary = t.primary;
            t.button_primary_hover = t.primary_hover;
            t.button_primary_active = t.primary_active;
            t.button_primary_foreground = t.primary_foreground;
            t.button_secondary = t.secondary;
            t.button_secondary_hover = t.secondary_hover;
            t.button_secondary_active = t.secondary_active;
            t.button_secondary_foreground = t.secondary_foreground;
            t.button_danger = t.danger;
            t.button_danger_hover = t.danger_hover;
            t.button_danger_active = t.danger_active;
            t.button_danger_foreground = t.danger_foreground;
            t.button_warning = t.warning;
            t.button_warning_hover = t.warning_hover;
            t.button_warning_active = t.warning_active;
            t.button_warning_foreground = t.warning_foreground;
            t.button_success = t.success;
            t.button_success_hover = t.success_hover;
            t.button_success_active = t.success_active;
            t.button_success_foreground = t.success_foreground;
            t.button_info = t.info;
            t.button_info_hover = t.info_hover;
            t.button_info_active = t.info_active;
            t.button_info_foreground = t.info_foreground;

            t.colors.list = bg_base.into();
            t.list_even = bg_surf.into();
            t.list_head = bg_surf.into();
            t.list_hover = theme::surface_hover().into();
            t.list_active = acc.opacity(0.2).into();
            t.list_active_border = acc.into();
            t.list_highlight_foreground = acc.into();

            t.table = t.colors.list;
            t.table_even = t.list_even;
            t.table_head = t.list_head;
            t.table_head_foreground = txt_muted.into();
            t.table_foot = t.list_head;
            t.table_foot_foreground = txt_muted.into();
            t.table_hover = t.list_hover;
            t.table_active = t.list_active;
            t.table_active_border = t.list_active_border;
            t.table_row_border = theme::hairline_border();

            t.sidebar = bg_base.into();
            t.sidebar_foreground = txt.into();
            t.sidebar_border = brd.into();
            t.sidebar_accent = theme::surface_hover().into();
            t.sidebar_accent_foreground = txt.into();
            t.sidebar_primary = acc.into();
            t.sidebar_primary_foreground = t.primary_foreground;

            t.tab = gpui::rgba(0x00000000).into();
            t.tab_foreground = txt_sec.into();
            t.tab_active = bg_surf.into();
            t.tab_active_foreground = txt.into();
            t.tab_bar = bg_base.into();
            t.tab_bar_segmented = bg_surf_raised.into();

            t.link = lnk.into();
            t.link_hover = theme::link_hover().into();
            t.link_active = theme::link_active().into();

            t.scrollbar_mode = ScrollbarMode::Hover;
            t.scrollbar = gpui::rgba(0x00000000).into();
            t.scrollbar_thumb = theme::scrollbar_thumb().into();
            t.scrollbar_thumb_hover = theme::scrollbar_thumb_hover().into();

            t.green = succ.into();
            t.green_light = succ.opacity(0.65).into();
            t.red = err.into();
            t.red_light = err.opacity(0.65).into();
            t.blue = lnk.into();
            t.blue_light = lnk.opacity(0.65).into();
            t.yellow = warn.into();
            t.yellow_light = warn.opacity(0.65).into();
            t.magenta = acc_sec.into();
            t.magenta_light = acc_sec.opacity(0.65).into();
            t.cyan = cmd.into();
            t.cyan_light = cmd.opacity(0.65).into();

            // Reconcile every ThemeTokens slot to match the synced ThemeColor palette
            // so widgets reading either `cx.theme().*` or `cx.theme().tokens.*` stay
            // consistent and free of leftover upstream default-theme colors/gradients.
            t.tokens = gpui_component::ThemeTokens::from(&t.colors);

            t.highlight_theme = widgets::github_syntax_theme();
            t.font_family = ui_font;
            t.mono_font_family = mono_font;
            t.font_size = px(ui_size);
            t.mono_font_size = px(mono_size);
        });
    }
}

/// Map resolved theme dark/light polarity (`theme::is_dark()`) to `gpui_component::ThemeMode`.
pub(super) fn theme_mode_for_is_dark(is_dark: bool) -> gpui_component::ThemeMode {
    if is_dark {
        gpui_component::ThemeMode::Dark
    } else {
        gpui_component::ThemeMode::Light
    }
}

static LINK_WORKSPACE_PATH: std::sync::OnceLock<std::sync::Mutex<Option<PathBuf>>> =
    std::sync::OnceLock::new();
static LINK_EDITOR_CHOICE: std::sync::OnceLock<std::sync::Mutex<crate::sys::EditorChoice>> =
    std::sync::OnceLock::new();

pub(crate) fn set_link_workspace_path(path: PathBuf) {
    let lock = LINK_WORKSPACE_PATH.get_or_init(|| std::sync::Mutex::new(None));
    *lock.lock().unwrap_or_else(|e| e.into_inner()) = Some(path);
}

pub(crate) fn set_link_editor_choice(choice: crate::sys::EditorChoice) {
    let lock = LINK_EDITOR_CHOICE
        .get_or_init(|| std::sync::Mutex::new(crate::sys::EditorChoice::default()));
    *lock.lock().unwrap_or_else(|e| e.into_inner()) = choice;
}

fn link_editor_choice() -> crate::sys::EditorChoice {
    LINK_EDITOR_CHOICE
        .get()
        .map(|m| m.lock().unwrap_or_else(|e| e.into_inner()).clone())
        .unwrap_or_default()
}

pub(crate) fn active_workspace_repo_root() -> Option<PathBuf> {
    let field_path = crate::theme::active_workspace().or_else(|| {
        LINK_WORKSPACE_PATH
            .get()
            .and_then(|m| m.lock().ok())
            .and_then(|g| g.clone())
    })?;
    Some(crate::vcs::repo_root_of(&field_path).to_path_buf())
}

pub(crate) fn resolve_link_for_active_workspace(url: &str) -> Option<(PathBuf, Option<u32>)> {
    let workspace = LINK_WORKSPACE_PATH
        .get()
        .and_then(|m| m.lock().ok())
        .and_then(|g| g.clone())
        .or_else(crate::theme::active_workspace);
    crate::sys::resolve_file_url_for_workspace(url, workspace.as_deref())
}

/// Link click handler wired to `TextView::on_link_click` across chat and log views.
///
/// Routes `file://` URLs through [`crate::sys::resolve_file_url_for_workspace`] and opens
/// them in the cached configured editor (synced from `Chamber::prefs.editor`, avoiding
/// UI-thread `config::load()`), falling back to `open_path_or_url` with the resolved path
/// (or raw URL for web links) if editor launch fails.
pub(crate) fn handle_chat_link_click(
    url: &gpui::SharedString,
    event: &gpui::ClickEvent,
    _window: &mut gpui::Window,
    _cx: &mut gpui::App,
) {
    // `hadron://` / `hadron-mention:` / `hadron-cmd:` links are synthetic token markers; never open them.
    if event.is_right_click()
        || url.starts_with("hadron://")
        || url.starts_with(chat_tokens::MENTION_SCHEME)
        || url.starts_with(chat_tokens::COMMAND_SCHEME)
    {
        return;
    }
    if let Some((path, line)) = resolve_link_for_active_workspace(url.as_ref()) {
        let editor = link_editor_choice();
        if crate::sys::spawn_editor(&editor, &path, line).is_err() {
            crate::sys::open_path_or_url(&path.display().to_string());
        }
    } else if !crate::sys::is_file_url(url.as_ref()) {
        crate::sys::open_path_or_url(url.as_ref());
    }
}

/// Launch the chamber window against a field file path.
pub fn run(field_path: Option<String>, chamber_lock_file: Option<std::fs::File>) {
    let (field_path, workspace_mode) = match field_path {
        Some(path) => (PathBuf::from(path), WorkspaceMode::Chamber),
        None => {
            let dummy_path = hadron_lattice::team_config_path()
                .and_then(|p| p.parent().map(|d| d.join("field.jsonl")))
                .unwrap_or_else(|| PathBuf::from("field.jsonl"));
            (dummy_path, WorkspaceMode::Selector)
        }
    };
    // The repo team file (`.hadron/team.json`) and the separate global catalogue
    // (`~/.hadron/team.json`, skipped when it IS the repo file).
    let repo_path = if workspace_mode == WorkspaceMode::Selector {
        None
    } else {
        hadron_lattice::repo_team_for_field(&field_path)
    };
    let global_path = hadron_lattice::team_config_path()
        .filter(|g| Some(g.as_path()) != repo_path.as_deref());

    // Load prefs before either migration below, so the id-rename can move ChamberPrefs'
    // per-quark identity (colour/name/avatar) onto the renamed keys and persist it.
    let mut prefs = config::load();

    let mut startup_error_toasts: Vec<String> = Vec::new();
    // One-shot migration to the global-catalogue split: if the repo file still carries
    // legacy full seats and there is a separate catalogue, move each definition into the
    // catalogue and rewrite the repo file as role/state overrides. Idempotent (a repo
    // with no legacy seats is a no-op), and the resolved seats are byte-identical to the
    // originals, so the running daemon reconciles to a no-op re-seat.
    if let (Some(rp), Some(gp)) = (repo_path.as_deref(), global_path.as_deref()) {
        startup_error_toasts.extend(migrate_repo_to_catalogue(rp, gp));
        // One-shot: rename legacy ids (`agy` → `cli-agy`, `opus` → `cli-claude`) to the
        // `<transport>-<vendor>` convention in both team files, and move the chamber's own
        // per-quark identity onto the new keys so a rename doesn't reset a quark's
        // appearance. Idempotent — safe on every launch.
        startup_error_toasts.extend(migrate_legacy_ids(rp, gp, &mut prefs));
        if let Err(e) = config::save(&prefs) {
            startup_error_toasts.push(format_migration_save_error(&e));
        }
    }

    // Load the SAME repo team the daemon seated for this field, plus the catalogue.
    let team = repo_path.as_deref().map(load_team).unwrap_or_default();
    let mut global = global_path.as_deref().map(load_team).unwrap_or_default();
    if workspace_mode != WorkspaceMode::Selector {
        hadron_lattice::merge_wsl_catalogue(&mut global, &field_path);
    }
    let events = if workspace_mode == WorkspaceMode::Selector {
        Vec::new()
    } else {
        io::read_events(&field_path).unwrap_or_default()
    };
    let view = model::project_with_team(&events, &resolve_team(&team, &global), &global);

    let app = gpui_platform::application().with_assets(crate::symbols::ChamberAssets);
    app.run(move |cx: &mut App| {
        gpui_component::init(cx);
        crate::syntax::register_language_aliases();
        crate::sys::init_windows_app_icon();
        crate::sys::set_windows_console_visible(prefs.show_console_window);
        set_link_workspace_path(field_path.clone());
        set_link_editor_choice(prefs.editor.clone());
        Theme::change(ThemeMode::Dark, None, cx);
        // Registered BEFORE `font_family_with_a_real_bold` probes: the probe asks
        // the text system what it can already resolve, so a face added after it
        // runs is a face the probe never sees.
        if let Err(e) = cx.text_system().add_fonts(crate::fonts::embedded()) {
            hadron_lattice::term::warn(hadron_lattice::term::Source::Chamber, &format!("fonts: could not register bundled fonts ({e:#}); falling back to system fonts"));
        }
        // Apply initial theme palette, accent, and verified typography.
        Chamber::apply_theme_and_typography(cx, &prefs);
        // Keyboard navigation. The chords still scoped to `KEY_CONTEXT` are ones
        // the text input's own key context (`gpui_component::input::state::CONTEXT`)
        // does NOT claim, so they fall through to this Chamber context even while
        // the chat box has focus. (That claim used to be taken on faith for
        // `shift-tab`: Input binds `shift-tab` for `OutdentInline`, so `CycleMode`
        // was silently dead while typing — hence `f6`. Every scoped chord below has
        // been grepped against `crates/gpui-component/crates/ui/src/input/state.rs`
        // and confirmed unclaimed.)
        //
        // The navigation chords are bound with `None` (global) so they dispatch
        // regardless of which sub-context holds focus — `content` (which carries
        // `KEY_CONTEXT`) is always their ancestor, so a global binding still reaches
        // its handler. The navigation scheme is modifier + arrows:
        //   ctrl-tab           chat input  <-> terminal (reuses `ToggleFocus`)
        //   alt-left/right     chat column tabs   (Chat / Log / Stats)
        //   alt-pageup/pagedn  right-rail tabs     (Terminal / Files / Changes / Plan)
        //   alt-up/down        Stats time window
        cx.bind_keys(default_key_bindings());
        cx.on_window_closed(|cx, _window_id| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();

        // Build window options here (needs `&App`, not the async cx below).
        //
        // Size and origin are restored *independently*, which matters: the first
        // cut treated them as one unit, so a saved origin the compositor wouldn't
        // vouch for threw the saved size away too and the window reopened at the
        // default. Under Wayland (WSLg) that fired every launch — a client there
        // can't position itself, and `displays()` may enumerate nothing — so the
        // origin check must not be able to veto the size.
        let default_size = gpui::size(px(1440.0), px(900.0));
        let mut bounds = WindowBounds::centered(None, default_size, cx);
        if let Some(wb) = &prefs.window_bounds {
            let size = gpui::size(px(wb.width), px(wb.height));
            let origin = gpui::point(px(wb.x), px(wb.y));

            // Keep the saved size regardless — centered is the honest fallback for
            // a position we can't place.
            bounds = WindowBounds::centered(None, size, cx);

            // Only place the window at its saved origin if a display actually
            // covers it, so an unplugged monitor can't strand it offscreen.
            let displays = cx.displays();
            let on_screen = displays.iter().any(|d| d.bounds().contains(&origin));
            if on_screen {
                bounds = WindowBounds::Windowed(gpui::Bounds { origin, size });
            }
        }

        let window_options = WindowOptions {
            app_id: Some("hadron".into()),
            titlebar: Some(gpui::TitlebarOptions {
                title: Some("Hadron".into()),
                ..TitleBar::title_bar_options()
            }),
            window_decorations: Some(WindowDecorations::Client),
            // Transparent so the rounded corner cut-outs composite over the desktop
            // (see window_frame). The old fear — "transparent recomposites every repaint
            // and pegs the CPU" — was misdiagnosed: the CPU sink was *continuous repaints*
            // (a pulsing animation + a 30fps terminal pump), now fixed. Repaints are rare,
            // so the alpha channel costs almost nothing at rest.
            window_background: WindowBackgroundAppearance::Transparent,
            window_bounds: Some(bounds),
            ..Default::default()
        };

        cx.spawn(async move |cx| {
            cx.open_window(window_options, move |window, cx| {
                window.set_window_title("Hadron");
                let chamber = cx.new(|cx| {
                    Chamber::new(
                        view.clone(),
                        events.clone(),
                        prefs.clone(),
                        team.clone(),
                        global.clone(),
                        field_path.clone(),
                        chamber_lock_file,
                        workspace_mode,
                        startup_error_toasts.clone(),
                        window,
                        cx,
                    )
                });
                // `Root` fills its bounds with `tokens.background`; we need it to
                // paint nothing so `crate::window_frame`'s rounded corners show the
                // shadow through instead of a square fill. Said HERE, on the one
                // element that wants it, because `Root::render` applies its
                // `StyleRefinement` after that `.bg(..)` — the token itself has to
                // stay opaque for the fork's `Select` popups (see the palette block).
                cx.new(|cx| {
                    Root::new(chamber, window, cx)
                        .bg(gpui::transparent_black())
                })
            })
            .await
            .expect("failed to open window");
        })
        .detach();
    });
}


/// Format a startup preference-migration save failure for user-visible toast surfacing.
fn format_migration_save_error(err: &dyn std::fmt::Display) -> String {
    format!("Failed to save migrated preferences: {err}")
}

/// Seed a [`ToastManager`] with any pre-window startup error messages (such as preference
/// migration save failures) so errors are visible even on GUI subsystems without stderr.
fn init_toast_manager_with_startup_errors(errors: &[String]) -> ToastManager {
    let mut mgr = ToastManager::new();
    for msg in errors {
        mgr.push(ToastKind::Error, msg.clone(), Some(8));
    }
    mgr
}

/// Resolve the preferred default quark ID from the roster: an enabled+adopted orchestrator first,
/// then any orchestrator seat (`Flavor::Orchestrator`), then the first enabled+adopted seat, then
/// the first seat overall. Returns `None` when the roster is empty (never a vendor-hardcoded ID).
pub(super) fn default_roster_quark_id(roster: &[model::RosterRow]) -> Option<String> {
    roster
        .iter()
        .find(|r| r.enabled && r.adopted && r.flavor == Some(hadron_lattice::Flavor::Orchestrator))
        .or_else(|| {
            roster
                .iter()
                .find(|r| r.flavor == Some(hadron_lattice::Flavor::Orchestrator))
        })
        .or_else(|| roster.iter().find(|r| r.enabled && r.adopted))
        .or_else(|| roster.first())
        .map(|r| r.id.clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `self.reproject(` is the raw, un-resynced path: it leaves `chat_list_state`,
    /// `log_list_state` and `chat_message_ixs` exactly as they were, which is what let
    /// `/rename`/`/reboot`/`/approve`/`/deny`/`answer_permission` under-count the Log tab
    /// (see `sync-view-log-list-state-ssot`). `Chamber::sync_view` is the one place
    /// allowed to call it; everything else must call `sync_view` instead. A hand-written
    /// allowlist of "already fixed" call sites would not catch a *new* one added later —
    /// exactly the class of bug this guards — so this scans the comment-, string-, and
    /// `#[cfg(test)]`-stripped production source of every file that used to hold a bare
    /// call via `crate::app::widgets::prod_code_only`.
    #[test]
    fn every_reproject_call_goes_through_sync_view() {
        let files: &[(&str, &str)] = &[
            ("actions/mod.rs", include_str!("actions/mod.rs")),
            ("actions/commands.rs", include_str!("actions/commands.rs")),
            ("actions/sessions.rs", include_str!("actions/sessions.rs")),
            ("actions/team.rs", include_str!("actions/team.rs")),
            ("actions/eval_cmd.rs", include_str!("actions/eval_cmd.rs")),
            ("actions/git_hooks.rs", include_str!("actions/git_hooks.rs")),
            ("reload.rs", include_str!("reload.rs")),
            ("input.rs", include_str!("input.rs")),
        ];
        let needle = ["self", ".reproject("].concat();
        let mut total = 0usize;
        let mut actions_mod_prod = String::new();
        for (name, text) in files {
            let prod = crate::app::widgets::prod_code_only(text);
            total += prod.matches(&needle).count();
            if *name == "actions/mod.rs" {
                actions_mod_prod = prod;
            }
        }
        assert_eq!(
            total, 1,
            "expected exactly one `self.reproject(` call (inside Chamber::sync_view) \
             across production code in actions/{{mod,commands,sessions,team,eval_cmd,git_hooks}}.rs/reload.rs/input.rs, \
             found {total} — a new or migrated call site must go through `sync_view` instead"
        );
        let sync_view_fn = actions_mod_prod
            .split("pub(super) fn sync_view(")
            .nth(1)
            .and_then(|rest| rest.split("\n    pub(super) fn ").next())
            .expect("Chamber::sync_view section in actions/mod.rs");
        assert_eq!(
            sync_view_fn.matches(&needle).count(),
            1,
            "the single production `self.reproject(` call must live inside Chamber::sync_view"
        );
    }

    #[test]
    fn leading_commands_peel_and_preserve_message_newlines() {
        // No command: the whole body is returned verbatim, newlines intact.
        let (cmds, body) = split_leading_commands("line one\nline two");
        assert!(cmds.is_empty());
        assert_eq!(body.as_deref(), Some("line one\nline two"));

        // A leading command runs; the multi-line remainder keeps its newline (this is the
        // regression guard — the old tokenizer flattened it to "line one line two").
        let (cmds, body) = split_leading_commands("/toggle-roster line one\nline two");
        assert_eq!(cmds, vec![("toggle-roster".to_string(), String::new())]);
        assert_eq!(body.as_deref(), Some("line one\nline two"));

        // Chained zero-arg commands, no message left → body None (caller clears the box).
        let (cmds, body) = split_leading_commands("/toggle-roster /toggle-inspector");
        assert_eq!(
            cmds,
            vec![
                ("toggle-roster".to_string(), String::new()),
                ("toggle-inspector".to_string(), String::new()),
            ]
        );
        assert_eq!(body, None);

        // team-brainstorm swallows the rest of the line as its argument.
        let (cmds, body) = split_leading_commands("/team-brainstorm ship the release");
        assert_eq!(cmds, vec![("team-brainstorm".to_string(), "ship the release".to_string())]);
        assert_eq!(body, None);

        // reboot swallows the rest of the line as its argument.
        let (cmds, body) = split_leading_commands("/reboot @acp-claude");
        assert_eq!(cmds, vec![("reboot".to_string(), "@acp-claude".to_string())]);
        assert_eq!(body, None);

        // approve swallows the rest of the line as its argument.
        let (cmds, body) = split_leading_commands("/approve @acp-claude remember");
        assert_eq!(cmds, vec![("approve".to_string(), "@acp-claude remember".to_string())]);
        assert_eq!(body, None);

        // toggle swallows the rest of the line as its argument — and must NOT be
        // shadowed by `/toggle-roster`, which shares its prefix. A `/toggle` that the
        // parser did not know would be swept into `body` and POSTED as a chat message,
        // silently, however good the handler arm is.
        let (cmds, body) = split_leading_commands("/toggle @Sonnet");
        assert_eq!(cmds, vec![("toggle".to_string(), "@Sonnet".to_string())]);
        assert_eq!(body, None);
        let (cmds, body) = split_leading_commands("/toggle-roster hello");
        assert_eq!(cmds, vec![("toggle-roster".to_string(), String::new())]);
        assert_eq!(body.as_deref(), Some("hello"), "the longer name still wins its own arm");

        // deny swallows the rest of the line as its argument.
        let (cmds, body) = split_leading_commands("/deny @acp-claude");
        assert_eq!(cmds, vec![("deny".to_string(), "@acp-claude".to_string())]);
        assert_eq!(body, None);

        // limit swallows the rest of the line as its argument.
        let (cmds, body) = split_leading_commands("/limit @acp-claude 1000000");
        assert_eq!(cmds, vec![("limit".to_string(), "@acp-claude 1000000".to_string())]);
        assert_eq!(body, None);

        // reset-energy swallows the rest of the line as its argument.
        let (cmds, body) = split_leading_commands("/reset-energy @Claude");
        assert_eq!(cmds, vec![("reset-energy".to_string(), "@Claude".to_string())]);
        assert_eq!(body, None);

        // A "/command" that is NOT leading stays literal text in the message body.
        let (cmds, body) = split_leading_commands("please run /clear later");
        assert!(cmds.is_empty());
        assert_eq!(body.as_deref(), Some("please run /clear later"));

        // A bare slash is not a command.
        let (cmds, body) = split_leading_commands("/ and /clear");
        assert!(cmds.is_empty());
        assert_eq!(body.as_deref(), Some("/ and /clear"));
    }

    #[test]
    fn the_app_menu_answers_to_both_f10_and_ctrl_m() {
        // `KeyBinding` exposes neither its keystrokes nor its action, so Debug is
        // the only handle a headless test has on what was actually bound.
        let bound: Vec<String> = super::default_key_bindings()
            .iter()
            .map(|b| format!("{:?}", b))
            .filter(|b| b.contains("OpenMenu"))
            .collect();
        // Debug prints the *parsed* keystroke (`control: true`, `key: "m"`), never
        // the source string "ctrl-m" — asserting on the literal chord passes only
        // by accident of it never running.
        assert_eq!(bound.len(), 2, "expected exactly two OpenMenu chords: {bound:?}");
        assert!(
            bound.iter().any(|b| b.contains(r#"key: "f10""#)),
            "f10 lost: {bound:?}"
        );
        assert!(
            bound
                .iter()
                .any(|b| b.contains("control: true") && b.contains(r#"key: "m""#)),
            "ctrl-m missing: {bound:?}"
        );
    }

    #[test]
    fn the_toggle_focus_answers_to_both_ctrl_tab_and_ctrl_backtick() {
        let bound: Vec<String> = super::default_key_bindings()
            .iter()
            .map(|b| format!("{:?}", b))
            .filter(|b| b.contains("ToggleFocus"))
            .collect();
        assert_eq!(bound.len(), 2, "expected exactly two ToggleFocus chords: {bound:?}");
        assert!(
            bound
                .iter()
                .any(|b| b.contains("control: true") && b.contains(r#"key: "tab""#)),
            "ctrl-tab missing for ToggleFocus: {bound:?}"
        );
        assert!(
            bound
                .iter()
                .any(|b| b.contains("control: true") && b.contains(r#"key: "`""#)),
            "ctrl-` missing for ToggleFocus: {bound:?}"
        );
    }

    /// The point of bundling is that the probe stops depending on the machine.
    /// This asserts the mechanism, not the file: registration happened AND the
    /// registered family resolves a bold face distinct from its regular.
    #[test]
    fn the_bundled_ui_and_mono_families_each_resolve_a_real_bold() {
        let text_system = std::sync::Arc::new(gpui_renderer_wgpu::CosmicTextSystem::new("fallback"));
        let mut cx = gpui::HeadlessAppContext::new(text_system);
        cx.update(|cx| {
            cx.text_system().add_fonts(crate::fonts::embedded()).expect("register bundled fonts");
            for family in crate::fonts::BUNDLED_UI_FAMILIES
                .into_iter()
                .chain(crate::fonts::BUNDLED_MONO_FAMILIES)
            {
                let regular = gpui::font(family);
                let bold = regular.clone().bold();
                assert_ne!(
                    cx.text_system().resolve_font(&regular),
                    cx.text_system().resolve_font(&bold),
                    "{family}: bold resolved to the same face as regular"
                );
            }
        });
    }

    #[test]
    fn default_key_bindings_include_global_focus_and_dismiss_chords() {
        let bindings: Vec<String> = default_key_bindings()
            .iter()
            .map(|b| format!("{:?}", b))
            .collect();
        // Global Focus Hotkey: Cmd+L / Ctrl+L -> FocusChat
        assert!(bindings.iter().any(|b| b.contains("FocusChat") && b.contains(r#"key: "l""#)));
        // Global Keyboard Dismiss: Escape -> Dismiss
        assert!(bindings.iter().any(|b| b.contains("Dismiss") && b.contains(r#"key: "escape""#)));
        // Focus Toggle: Ctrl+Tab and Ctrl+` -> ToggleFocus
        assert!(bindings.iter().any(|b| b.contains("ToggleFocus") && b.contains(r#"key: "tab""#)));
        assert!(bindings.iter().any(|b| b.contains("ToggleFocus") && b.contains(r#"key: "`""#)));
        // Global Copy: Copy -> gpui_component::input::Copy and TerminalCopy
        assert!(bindings.iter().any(|b| b.contains("Copy") && b.contains(r#"key: "c""#)));
        #[cfg(not(target_os = "macos"))]
        assert!(bindings.iter().any(|b| b.contains("TerminalCopy") && b.contains(r#"key: "c""#)));
        // Project Switcher: Ctrl+O / Cmd+O -> ToggleProjectSwitcher
        assert!(bindings.iter().any(|b| b.contains("ToggleProjectSwitcher") && b.contains(r#"key: "o""#)));
        // Keyboard Shortcuts legend: Ctrl+/ / Cmd+/ -> ToggleShortcuts
        assert!(bindings.iter().any(|b| b.contains("ToggleShortcuts") && b.contains(r#"key: "/""#)));
        // Light / Dark theme polarity toggle: Ctrl+Shift+L / Cmd+Shift+L -> ToggleThemePolarity
        assert!(bindings.iter().any(|b| b.contains("ToggleThemePolarity") && b.contains(r#"key: "l""#)));
        // Find in view: Ctrl+F / Cmd+F -> FindInView
        assert!(bindings.iter().any(|b| b.contains("FindInView") && b.contains(r#"key: "f""#)));
        // Global workspace code search: Ctrl+Shift+F / Cmd+Shift+F -> FocusWorkspaceSearch
        assert!(bindings
            .iter()
            .any(|b| b.contains("FocusWorkspaceSearch") && b.contains(r#"key: "f""#)));
        // Git subtab shortcuts 1..6 and Alt+1..Alt+6 stay aligned with GitSubtab::ALL.
        let expected_git_subtab_actions = [
            ("1", "SelectGitBranches"),
            ("2", "SelectGitWorktrees"),
            ("3", "SelectGitChanges"),
            ("4", "SelectGitGraph"),
            ("5", "SelectGitDiff3Way"),
            ("6", "SelectGitRemote"),
        ];
        assert_eq!(expected_git_subtab_actions.len(), GitSubtab::ALL.len());
        for (digit, action) in expected_git_subtab_actions {
            let key_needle = format!(r#"key: "{digit}""#);
            assert!(
                bindings.iter().any(|b| b.contains(action) && b.contains(&key_needle) && b.contains("alt: false")),
                "missing bare Git rail key {digit} -> {action}"
            );
            assert!(
                bindings.iter().any(|b| b.contains(action) && b.contains(&key_needle) && b.contains("alt: true")),
                "missing global chord alt-{digit} -> {action}"
            );
        }
    }

    #[test]
    fn shortcut_groups_are_complete_and_unique() {
        use std::collections::HashSet;

        assert_eq!(
            SHORTCUT_GROUPS.len(),
            4,
            "expected Navigation, Chat & Composer, Inspector & Terminals, Git & Diffs"
        );
        let titles: HashSet<&str> = SHORTCUT_GROUPS.iter().map(|g| g.title).collect();
        assert_eq!(titles.len(), SHORTCUT_GROUPS.len(), "group titles must be unique");

        let mut seen_keys = HashSet::new();
        let mut seen_descs = HashSet::new();
        for group in SHORTCUT_GROUPS {
            assert!(
                !group.entries.is_empty(),
                "shortcut group {} must not be empty",
                group.title
            );
            for entry in group.entries {
                assert!(!entry.keys.trim().is_empty(), "empty keys in {}", group.title);
                assert!(
                    !entry.description.trim().is_empty(),
                    "empty description in {}",
                    group.title
                );
                assert!(
                    seen_keys.insert(entry.keys),
                    "duplicate shortcut keys: {}",
                    entry.keys
                );
                assert!(
                    seen_descs.insert(entry.description),
                    "duplicate shortcut description: {}",
                    entry.description
                );
            }
        }
    }

    #[test]
    fn terminal_grid_cell_and_dims_account_for_inner_padding() {
        let bounds = (1000.0, 200.0, 800.0, 400.0);
        // Clicking exactly at the top-left of the padded text area (ox + TERM_PAD, oy + TERM_PAD) -> (0, 0, false)
        assert_eq!(
            terminal::terminal_grid_cell((1000.0 + TERM_PAD, 200.0 + TERM_PAD), bounds),
            (0, 0, false)
        );
        // Clicking inside the top-left padding clamps to (0, 0, false)
        assert_eq!(
            terminal::terminal_grid_cell((1002.0, 202.0), bounds),
            (0, 0, false)
        );
        // Clicking 2 rows and 3.6 columns inside the padded text area
        let px_x = 1000.0 + TERM_PAD + 3.6 * TERM_CELL_W;
        let px_y = 200.0 + TERM_PAD + 2.2 * TERM_CELL_H;
        assert_eq!(terminal::terminal_grid_cell((px_x, px_y), bounds), (2, 3, true));

        // term_dims subtracts 2 * TERM_PAD from width and height
        let (cols, rows) = term_dims((2.0 * TERM_PAD + 10.0 * TERM_CELL_W, 2.0 * TERM_PAD + 5.0 * TERM_CELL_H));
        assert_eq!((cols, rows), (10, 5));
    }

    #[test]
    fn chamber_window_title_and_windows_bin_descriptions_are_distinct() {
        let opts = gpui::TitlebarOptions {
            title: Some("Hadron".into()),
            ..TitleBar::title_bar_options()
        };
        assert_eq!(opts.title.as_deref(), Some("Hadron"));

        let build_rs = include_str!("../../build.rs");
        assert!(build_rs.contains(r#"("hadron", "Hadron", "hadron.exe")"#));
        assert!(build_rs.contains(r#"("hadron-gluon", "Hadron Gluon", "hadron-gluon.exe")"#));
        assert!(build_rs.contains(r#"("hadron-forge-mcp", "Hadron Forge MCP", "hadron-forge-mcp.exe")"#));
        assert!(build_rs.contains("cargo:rustc-link-arg-bin="));
    }

    #[test]
    fn resolve_link_for_active_workspace_routes_file_urls_and_ignores_http() {
        set_link_workspace_path(PathBuf::from("/workspace/.hadron/field.jsonl"));
        let resolved = resolve_link_for_active_workspace("file:///workspace/src/main.rs#L42");
        assert_eq!(
            resolved,
            Some((PathBuf::from("/workspace/src/main.rs"), Some(42)))
        );
        assert_eq!(
            resolve_link_for_active_workspace("https://github.com/zed-industries/zed"),
            None
        );
        set_link_editor_choice(crate::sys::EditorChoice::Cursor);
        assert_eq!(link_editor_choice(), crate::sys::EditorChoice::Cursor);
        set_link_editor_choice(crate::sys::EditorChoice::System);
    }

    fn roster_row_with_flavor(
        id: &str,
        display_name: Option<&str>,
        flavor: Option<hadron_lattice::Flavor>,
        enabled: bool,
        adopted: bool,
    ) -> model::RosterRow {
        model::RosterRow {
            id: id.to_string(),
            display_name: display_name.map(str::to_string),
            state: hadron_lattice::QuarkState::Ground,
            mode: hadron_lattice::Mode::Write,
            mode_is_override: false,
            vendor: String::new(),
            model: String::new(),
            flavor,
            transport: hadron_lattice::Transport::Cli,
            effort: None,
            enabled,
            adopted,
            tokens: 0,
            unknown_turns: 0,
        }
    }

    #[test]
    fn default_roster_quark_id_prefers_active_orchestrator_and_returns_none_when_empty() {
        assert_eq!(default_roster_quark_id(&[]), None);

        let roster = vec![
            roster_row_with_flavor(
                "inactive-orch",
                None,
                Some(hadron_lattice::Flavor::Orchestrator),
                false,
                true,
            ),
            roster_row_with_flavor(
                "active-worker",
                None,
                Some(hadron_lattice::Flavor::Worker),
                true,
                true,
            ),
            roster_row_with_flavor(
                "active-orch",
                None,
                Some(hadron_lattice::Flavor::Orchestrator),
                true,
                true,
            ),
        ];
        assert_eq!(
            default_roster_quark_id(&roster).as_deref(),
            Some("active-orch")
        );

        let worker_only = vec![roster_row_with_flavor(
            "cli-codex",
            None,
            Some(hadron_lattice::Flavor::Worker),
            true,
            true,
        )];
        assert_eq!(
            default_roster_quark_id(&worker_only).as_deref(),
            Some("cli-codex")
        );
    }

    #[test]
    fn startup_readiness_transitions_through_all_stages_to_ready() {
        let mut input = StartupReadinessInput::deferred_initial();
        assert_eq!(
            compute_startup_readiness(input),
            StartupReadiness::Loading {
                completed: 0,
                total: 4,
                stage: "Loading skills…",
            }
        );

        input.skills_loaded = true;
        assert_eq!(
            compute_startup_readiness(input),
            StartupReadiness::Loading {
                completed: 1,
                total: 4,
                stage: "Loading session…",
            }
        );

        // Even if gluon is offline, first_poll_applied advances past session loading.
        input.first_poll_applied = true;
        input.gluon_running = false;
        assert_eq!(
            compute_startup_readiness(input),
            StartupReadiness::Loading {
                completed: 2,
                total: 4,
                stage: "Scanning workspace…",
            }
        );

        // Once workspace scan lands, only daemon keeps it from Ready if gluon is down.
        input.workspace_scan_applied = true;
        assert_eq!(
            compute_startup_readiness(input),
            StartupReadiness::Loading {
                completed: 3,
                total: 4,
                stage: "Waiting for daemon…",
            }
        );

        // Either gluon_running or rpc_connected satisfies the Daemon subsystem.
        input.gluon_running = true;
        assert_eq!(compute_startup_readiness(input), StartupReadiness::Ready);

        input.gluon_running = false;
        input.rpc_connected = true;
        assert_eq!(compute_startup_readiness(input), StartupReadiness::Ready);
    }

    #[test]
    fn chamber_new_source_uses_unified_deferred_startup_without_wsl_sync_branch() {
        let mod_src = crate::app::widgets::prod_code_only(include_str!("mod.rs"));
        let new_fn = mod_src
            .split("fn new(")
            .nth(1)
            .and_then(|rest| rest.split("pub(super) fn refresh_custom_skill_ids_in_background").next())
            .expect("Chamber::new section in mod.rs");
        assert!(
            new_fn.contains("StartupReadinessInput::deferred_initial()"),
            "Chamber::new must initialize readiness from StartupReadinessInput::deferred_initial()"
        );
        assert!(
            !new_fn.contains("load_archives_and_sessions")
                && !new_fn.contains("list_workspace_files")
                && !new_fn.contains("scan_all_plan_paths")
                && !new_fn.contains("gather_schedule_snapshot"),
            "Chamber::new must not run synchronous archive/workspace/plan/schedule scans on startup"
        );
    }

    #[test]
    fn startup_readiness_tooltip_lists_all_four_subsystems() {
        let loading_tip = format_startup_readiness_tooltip(StartupReadinessInput {
            skills_loaded: true,
            first_poll_applied: true,
            workspace_scan_applied: false,
            gluon_running: false,
            rpc_connected: false,
        });
        assert!(loading_tip.contains("Scanning workspace… (2/4)"));
        assert!(loading_tip.contains("Skills: loaded"));
        assert!(loading_tip.contains("Session: synced"));
        assert!(loading_tip.contains("Workspace: scanning…"));
        assert!(loading_tip.contains("Daemon: not running"));

        let ready_tip = format_startup_readiness_tooltip(StartupReadinessInput {
            skills_loaded: true,
            first_poll_applied: true,
            workspace_scan_applied: true,
            gluon_running: true,
            rpc_connected: true,
        });
        assert!(ready_tip.starts_with("Hadron Ready\n"));
        assert!(ready_tip.contains("Skills: loaded"));
        assert!(ready_tip.contains("Session: synced"));
        assert!(ready_tip.contains("Workspace: scanned"));
        assert!(ready_tip.contains("Daemon: connected (RPC)"));
    }

    #[test]
    fn theme_mode_for_is_dark_maps_both_polarities() {
        let _guard = theme::lock_obsidian_theme();
        assert_eq!(theme_mode_for_is_dark(true), ThemeMode::Dark);
        assert_eq!(theme_mode_for_is_dark(false), ThemeMode::Light);
        assert_eq!(theme_mode_for_is_dark(theme::is_dark()), ThemeMode::Dark);

        let mut light = crate::config::ThemeDefinition::preset_obsidian();
        light.id = "custom-daylight-test".to_string();
        light.name = "Daylight Test".to_string();
        light.is_dark = false;
        theme::set_active_custom_theme(Some(light));
        assert_eq!(theme_mode_for_is_dark(theme::is_dark()), ThemeMode::Light);
    }

    #[test]
    fn chat_search_toggle_and_dismiss_preserve_unsent_composer_draft() {
        use actions::{
            chat_search_toggle_action, should_clear_composer_on_chat_find_dismiss,
            ChatSearchToggleAction,
        };

        // Ctrl+F state transitions: closed -> open+focus, unfocused -> focus, focused -> close.
        assert_eq!(
            chat_search_toggle_action(false, false),
            ChatSearchToggleAction::OpenAndFocus
        );
        assert_eq!(
            chat_search_toggle_action(true, false),
            ChatSearchToggleAction::FocusExisting
        );
        assert_eq!(
            chat_search_toggle_action(true, true),
            ChatSearchToggleAction::CloseAndRestoreComposer
        );

        // Dismissing Chat Find must NEVER clobber an unsent composer draft.
        assert!(!should_clear_composer_on_chat_find_dismiss(""));
        assert!(!should_clear_composer_on_chat_find_dismiss(
            "@Antigravity please review the diff in chat.rs"
        ));
        assert!(!should_clear_composer_on_chat_find_dismiss("/plan refactor parser"));

        // Legacy `/find` or `/search` typed directly into the composer is still cleared cleanly.
        assert!(should_clear_composer_on_chat_find_dismiss("/find latency"));
        assert!(should_clear_composer_on_chat_find_dismiss("/search   "));
    }

    #[test]
    fn git_rail_keybindings_do_not_hijack_nested_input_typing() {
        let pred = gpui::KeyBindingContextPredicate::parse(GIT_KEY_BINDING_CONTEXT)
            .expect("GIT_KEY_BINDING_CONTEXT must parse");
        let mut git_ctx = gpui::KeyContext::default();
        git_ctx.add(GIT_KEY_CONTEXT);
        let mut input_ctx = gpui::KeyContext::default();
        input_ctx.add("Input");

        assert!(
            pred.depth_of(std::slice::from_ref(&git_ctx)).is_some(),
            "bare GitRail shortcuts must match when GitRail itself has focus"
        );
        assert!(
            pred.depth_of(&[git_ctx.clone(), input_ctx.clone()]).is_none(),
            "bare GitRail shortcuts (j/k/1-5/space) must NOT fire when a nested Input has focus"
        );

        let git_bindings: Vec<_> = default_key_bindings()
            .into_iter()
            .filter(|b| {
                b.predicate()
                    .is_some_and(|p| p.depth_of(std::slice::from_ref(&git_ctx)).is_some())
            })
            .collect();
        assert!(
            !git_bindings.is_empty(),
            "expected GitRail-scoped keybindings to be registered"
        );
        for binding in git_bindings {
            assert!(
                binding
                    .predicate()
                    .is_some_and(|p| p.depth_of(&[git_ctx.clone(), input_ctx.clone()]).is_none()),
                "GitRail binding {binding:?} must exclude nested Input focus"
            );
        }
    }

    #[test]
    fn default_key_bindings_has_no_duplicate_keystroke_context_pairs() {
        use std::collections::HashMap;

        let mut seen: HashMap<(String, Option<String>), String> = HashMap::new();
        let bindings = default_key_bindings();
        for binding in &bindings {
            let keystrokes = format!("{:?}", binding.keystrokes());
            let predicate = binding.predicate().map(|p| format!("{p:?}"));
            let debug = format!("{binding:?}");
            if let Some(prev) = seen.insert((keystrokes.clone(), predicate.clone()), debug.clone()) {
                panic!(
                    "duplicate (keystrokes, context) keybinding detected:\n  first:  {prev}\n  second: {debug}"
                );
            }
        }

        // Verify Roster tabs retain Alt+Shift+Left/Right and Git subtabs use global Alt+[/Alt+]
        // (plus scoped [/] inside GitRail), with zero collision.
        let debug_strings: Vec<String> = bindings.iter().map(|b| format!("{b:?}")).collect();
        assert!(debug_strings.iter().any(|b| {
            b.contains("NextRosterTab")
                && b.contains("alt: true")
                && b.contains("shift: true")
                && b.contains(r#"key: "right""#)
        }));
        assert!(debug_strings.iter().any(|b| {
            b.contains("PrevRosterTab")
                && b.contains("alt: true")
                && b.contains("shift: true")
                && b.contains(r#"key: "left""#)
        }));
        assert!(debug_strings.iter().any(|b| {
            b.contains("NextGitSubtab")
                && b.contains("alt: true")
                && b.contains(r#"key: "]""#)
        }));
        assert!(debug_strings.iter().any(|b| {
            b.contains("PrevGitSubtab")
                && b.contains("alt: true")
                && b.contains(r#"key: "[""#)
        }));
    }

    #[gpui::test]
    fn apply_theme_and_typography_syncs_full_gpui_component_tokens_dark_and_light(
        cx: &mut gpui::TestAppContext,
    ) {
        let _guard = theme::lock_obsidian_theme();
        cx.update(gpui_component::init);

        let verify_tokens = |cx: &gpui::App, expected_mode: ThemeMode| {
            let t = gpui_component::Theme::global(cx);
            assert_eq!(t.mode, expected_mode);
            assert!(
                !t.focus_ring,
                "Theme::focus_ring must stay false so focused search/filter inputs paint a slim 1px ring border"
            );
            let expected_ring_opacity = if expected_mode == ThemeMode::Dark {
                0.55
            } else {
                0.65
            };
            assert_eq!(t.ring, theme::accent().opacity(expected_ring_opacity).into());
            assert_eq!(t.background, theme::canvas_base());
            assert_eq!(t.foreground, theme::text().into());
            assert_eq!(t.muted, theme::bg_elevated().into());
            assert_eq!(t.muted_foreground, theme::text_muted().into());
            assert_eq!(t.secondary, theme::bg_surface().into());
            assert_eq!(t.secondary_hover, theme::bg_surface_raised().into());
            assert_eq!(t.secondary_foreground, theme::text_secondary().into());
            assert_eq!(t.accent, theme::surface_active().into());
            assert_eq!(t.accent_foreground, theme::text().into());
            assert_eq!(t.primary, theme::accent().into());
            assert_eq!(t.primary_foreground, theme::contrast_foreground_for_bg(theme::accent()));
            assert_eq!(t.success, theme::success().into());
            assert_eq!(t.warning, theme::warning().into());
            assert_eq!(t.info, theme::info().into());
            assert_eq!(t.danger, theme::error().into());
            assert_eq!(t.danger_foreground, theme::contrast_foreground_for_bg(theme::error()));
            assert_eq!(t.colors.list, theme::bg_base().into());
            assert_eq!(t.list_even, theme::bg_surface().into());
            assert_eq!(t.list_head, theme::bg_surface().into());
            assert_eq!(t.list_hover, theme::surface_hover().into());
            assert_eq!(t.green, theme::success().into());
            assert_eq!(t.red, theme::error().into());
            assert_eq!(t.blue, theme::link().into());
            assert_eq!(t.yellow, theme::warning().into());
            assert_eq!(t.tokens.muted.color, theme::bg_elevated().into());
            assert_eq!(t.tokens.list_hover.color, theme::surface_hover().into());
            assert_eq!(t.tokens.primary.color, theme::accent().into());
            assert_eq!(t.tokens.background.color, theme::canvas_base());

            let base = gpui_base::Theme::global(cx);
            assert_eq!(base.tokens.colors.foreground, theme::text().into());
            assert_eq!(base.tokens.colors.muted, theme::bg_elevated().into());
            assert_eq!(base.tokens.colors.primary, theme::accent().into());
        };

        cx.update(|cx| {
            let prefs = ChamberPrefs::default();
            Chamber::apply_theme_and_typography(cx, &prefs);
            verify_tokens(cx, ThemeMode::Dark);

            let mut light_prefs = ChamberPrefs::default();
            light_prefs.theme_preset = Some(crate::config::ThemePreset::Daylight);
            Chamber::apply_theme_and_typography(cx, &light_prefs);
            verify_tokens(cx, ThemeMode::Light);
        });
    }

    #[test]
    fn init_toast_manager_surfaces_migration_save_errors_as_error_toasts() {
        let empty = init_toast_manager_with_startup_errors(&[]);
        assert!(empty.is_empty());

        let msg = format_migration_save_error(&"permission denied");
        assert_eq!(msg, "Failed to save migrated preferences: permission denied");
        let mgr = init_toast_manager_with_startup_errors(&[msg.clone()]);
        assert_eq!(mgr.len(), 1);
        let toast = mgr.iter().next().expect("startup error toast");
        assert_eq!(toast.kind, ToastKind::Error);
        assert_eq!(toast.message, msg);
    }
}
