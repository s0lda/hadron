use super::*;
use gpui_component::ActiveTheme;
use gpui_component::collapsible::Collapsible;
use gpui_component::diff::{
    Diff, DiffFile, DiffHoverHighlight, DiffInlineUnit, DiffMode, DiffParseOptions, DiffState,
};
use gpui_component::kbd::Kbd;

/// Which collapsible-diff panel a toggle click targets. The Changes rail and the
/// per-branch diff share one renderer (`file_diff_rows`) but keep independent
/// open-row sets, so opening a file in one doesn't open it in the other.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum DiffPanel {
    Changes,
    Branch,
    Commit,
}

impl DiffPanel {
    const fn id_prefix(self) -> &'static str {
        match self {
            Self::Changes => "changes",
            Self::Branch => "branch",
            Self::Commit => "commit",
        }
    }

    const fn id_u8(self) -> u8 {
        match self {
            Self::Changes => 0,
            Self::Branch => 1,
            Self::Commit => 2,
        }
    }
}

/// Ensures `Chamber::git_diff_filter_input` is never mounted twice in one frame when
/// `Git > Changes` renders both `commit_diff_panel` and `working_diff` with `> 1` file.
pub(super) fn should_mount_working_diff_filter(
    commit_panel_shown: bool,
    commit_diff_len: usize,
    working_diff_len: usize,
) -> bool {
    working_diff_len > 1 && !(commit_panel_shown && commit_diff_len > 1)
}

/// Parse an in-memory `FileDiff` into `gpui_component::diff::DiffFile` entries for the
/// virtualized native diff viewer, returning a descriptive reason when fallback rendering
/// is required (binary/metadata-only or unparseable hunks).
pub(super) fn parse_file_diff_for_native_viewer(
    file: &crate::vcs::FileDiff,
) -> Result<Vec<DiffFile>, String> {
    if file.hunks.is_empty() {
        return Err("No textual hunks (binary or metadata-only change).".to_string());
    }
    let patch = Chamber::format_file_diff_patch(file);
    let parsed = DiffFile::parse(&patch)
        .or_else(|_| DiffFile::parse_with(&patch, DiffParseOptions::new().truncated_hunks(true)))
        .map_err(|err| err.to_string())?;
    if parsed.is_empty() {
        return Err("No renderable diff files parsed.".to_string());
    }
    Ok(parsed)
}

fn diff_viewport_height_px(file: &crate::vcs::FileDiff) -> f32 {
    let estimated_rows: usize = file
        .hunks
        .iter()
        .map(|h| h.lines.len().saturating_add(2))
        .sum::<usize>()
        .saturating_add(2);
    ((estimated_rows as f32) * 22.0 + 28.0).clamp(140.0, 420.0)
}

fn hash_diff_patch(patch: &str) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    patch.hash(&mut hasher);
    hasher.finish()
}

/// Parse `(old_start, new_start)` line numbers from a unified diff hunk header
/// (`@@ -old_start[,old_count] +new_start[,new_count] @@[ context]`).
pub(crate) fn parse_hunk_start_lines(header: &str) -> Option<(usize, usize)> {
    let trimmed = header.trim();
    let rest = trimmed.strip_prefix("@@")?.trim_start();
    let end_idx = rest.find("@@")?;
    let ranges = rest[..end_idx].trim();
    let mut parts = ranges.split_whitespace();
    let old_part = parts.next()?.strip_prefix('-')?;
    let new_part = parts.next()?.strip_prefix('+')?;
    if parts.next().is_some() {
        return None;
    }
    let old_start = parse_hunk_range_start(old_part)?;
    let new_start = parse_hunk_range_start(new_part)?;
    Some((old_start, new_start))
}

fn parse_hunk_range_start(part: &str) -> Option<usize> {
    let (start_str, count_opt) = match part.split_once(',') {
        Some((s, c)) => (s, Some(c)),
        None => (part, None),
    };
    let start = start_str.parse::<usize>().ok()?;
    if let Some(count_str) = count_opt {
        count_str.parse::<usize>().ok()?;
    }
    Some(start)
}

/// Compute `(old_line, new_line)` gutter pairs for each line in a hunk.
/// Returns `(None, None)` for every line when the hunk header is malformed.
pub(crate) fn compute_hunk_line_numbers(
    header: &str,
    lines: &[crate::vcs::DiffLine],
) -> Vec<(Option<usize>, Option<usize>)> {
    let mut cursor = parse_hunk_start_lines(header);
    let mut out = Vec::with_capacity(lines.len());
    for line in lines {
        let pair = match (line, cursor.as_mut()) {
            (crate::vcs::DiffLine::Context(_), Some((old_ln, new_ln))) => {
                let pair = (Some(*old_ln), Some(*new_ln));
                *old_ln = old_ln.saturating_add(1);
                *new_ln = new_ln.saturating_add(1);
                pair
            }
            (crate::vcs::DiffLine::Removed(_), Some((old_ln, _))) => {
                let pair = (Some(*old_ln), None);
                *old_ln = old_ln.saturating_add(1);
                pair
            }
            (crate::vcs::DiffLine::Added(_), Some((_, new_ln))) => {
                let pair = (None, Some(*new_ln));
                *new_ln = new_ln.saturating_add(1);
                pair
            }
            (_, None) => (None, None),
        };
        out.push(pair);
    }
    out
}

fn apply_diff_expand_collapse(
    open: &mut std::collections::HashSet<usize>,
    file_count: usize,
    expand: bool,
) {
    if expand {
        open.extend(0..file_count);
    } else {
        open.clear();
    }
}

/// Lane colours, cycled by rail column, so the commit graph reads as coloured lanes
/// rather than monochrome ASCII. Distinct on the near-black field.
const LANE_COLORS: [u32; 6] = [0x62c073, 0xc778dd, 0xe5c07b, 0xa87ffb, 0x2dd4bf, 0xe06c75];
/// High-contrast lane colours for light paper themes (`Daylight Paper`, custom light themes).
const LANE_COLORS_LIGHT: [u32; 6] = [0x15803d, 0x9333ea, 0xb45309, 0x6d28d9, 0x0f766e, 0xcf222e];

/// Resolve a commit-graph lane RGB hex colour for the active theme polarity.
pub(super) fn lane_color_rgb(index: usize, is_dark: bool) -> u32 {
    let palette = if is_dark {
        &LANE_COLORS
    } else {
        &LANE_COLORS_LIGHT
    };
    palette[index % palette.len()]
}
/// One graph rail column width in px when painting vector lanes.
const LANE_W: f32 = 16.0;
/// Cap for a `--decorate` ref chip so it cannot squeeze the subject out.
const DECO_CHIP_MAX_W: f32 = 190.0;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct CommitContextPayloads {
    pub full_hash: String,
    pub short_hash: String,
    pub subject: String,
    pub summary: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct BranchContextActions {
    pub copy_name: String,
    pub compare_target: String,
    pub checkout_target: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct WorktreeContextPayloads {
    pub path: Option<String>,
    pub branch: Option<String>,
    pub open_folder_path: Option<String>,
}

impl super::Chamber {
    /// The Git rail: local branches (with merged-into-`main` status and click-to-diff),
    /// every worktree of this repo, and a coloured commit graph — so "is it merged?",
    /// "what did this branch change?" and "who else has a checkout" are answerable
    /// without leaving the chamber.
    pub(super) fn git_tab_content(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        if !self.git_ready && self.git_branches.as_ref().is_none_or(|b| b.is_empty()) {
            return v_flex()
                .size_full()
                .items_center()
                .justify_center()
                .p_6()
                .gap_4()
                .child(
                    v_flex()
                        .max_w(px(380.0))
                        .w_full()
                        .p_4()
                        .gap_3()
                        .rounded_lg()
                        .bg(theme::glass_card())
                        .border_1()
                        .border_color(theme::hairline_border())
                        .child(
                            h_flex()
                                .gap_2()
                                .items_center()
                                .text_color(theme::accent())
                                .font_weight(gpui::FontWeight::BOLD)
                                .child(
                                    Icon::new(IconName::TriangleAlert)
                                        .small()
                                        .text_color(theme::accent()),
                                )
                                .child(div().child("Git Workspace Required")),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(theme::text_muted())
                                .child("Hadron uses Git worktrees to isolate Quark execution and track swarm progress. This workspace is not yet a Git repository."),
                        )
                        .child(
                            widgets::chip_button("init-git-btn")
                                .justify_center()
                                .px_3()
                                .py_2()
                                .bg(theme::accent())
                                .border_color(theme::accent())
                                .text_color(theme::field_base())
                                .font_weight(gpui::FontWeight::BOLD)
                                .hover(|s| s.opacity(0.85))
                                .child(if self.git_initializing {
                                    "Initializing Git Workspace…"
                                } else {
                                    "Initialize Git Workspace"
                                })
                                .on_click(cx.listener(|this, _, _, cx| {
                                    if this.git_initializing {
                                        return;
                                    }
                                    this.git_initializing = true;
                                    let root = crate::vcs::repo_root_of(&this.path).to_path_buf();
                                    cx.spawn(async move |this, cx| {
                                        let outcome = cx
                                            .background_executor()
                                            .spawn(async move {
                                                let msg = crate::vcs::init_repository(&root)
                                                    .map_err(|e| e.to_string())?;
                                                let base =
                                                    hadron_gluon::worktree::default_branch(&root);
                                                let branches =
                                                    crate::vcs::list_branches(&root, &base);
                                                let remote_branches =
                                                    crate::vcs::list_remote_branches(&root, &base);
                                                let worktrees = crate::vcs::list_worktrees(&root);
                                                let graph = crate::vcs::commit_graph(&root);
                                                Ok::<_, String>((
                                                    msg,
                                                    base,
                                                    branches,
                                                    remote_branches,
                                                    worktrees,
                                                    graph,
                                                ))
                                            })
                                            .await;
                                        let _ = this.update(cx, |chamber, cx| {
                                            chamber.git_initializing = false;
                                            match outcome {
                                                Ok((
                                                    msg,
                                                    base,
                                                    branches,
                                                    remote_branches,
                                                    worktrees,
                                                    graph,
                                                )) => {
                                                    chamber.post_chat_message(Actor::Gluon, msg, cx);
                                                    chamber.git_ready = true;
                                                    chamber.git_ready_verified = true;
                                                    chamber.git_base_branch = base;
                                                    chamber.git_branches = Some(branches);
                                                    chamber.git_remote_branches = Some(remote_branches);
                                                    chamber.git_worktrees = Some(worktrees);
                                                    chamber.git_log_graph = graph;
                                                    chamber.rebuild_graph_rows();
                                                }
                                                Err(e) => {
                                                    chamber.post_chat_message(
                                                        Actor::Gluon,
                                                        format!("Failed to initialize git repository: {e}"),
                                                        cx,
                                                    );
                                                }
                                            }
                                            cx.notify();
                                        });
                                    })
                                    .detach();
                                    cx.notify();
                                })),
                        ),
                )
                .into_any_element();
        }

        let selected = self.git_subtab;
        let subtabs = widgets::capsule_tab_bar("git-capsule-subtabs").children(
            GitSubtab::ALL.map(|t| {
                let is_selected = t.index() == selected.index();
                let label = t.label();
                let ix = t.index();
                widgets::capsule_tab_pill(("git-subtab-pill", ix), is_selected)
                    .child(label)
                    .on_click(cx.listener(move |this, _, _window, cx| {
                        this.git_subtab = GitSubtab::from_index(ix);
                        if this.git_subtab == GitSubtab::Changes {
                            this.refresh_working_diff(cx);
                        } else if matches!(this.git_subtab, GitSubtab::Worktrees | GitSubtab::Branches) {
                            this.refresh_git_worktrees(cx);
                        }
                        cx.notify();
                    }))
            }));

        // The Graph subtab virtualizes its own rows, so it owns its scrolling: a
        // `gpui::list` inside an `overflow_y_scroll` parent is unbounded in height and
        // would lay out every commit — exactly what the virtual list exists to avoid.
        let body = match selected {
            GitSubtab::Branches => div()
                .id("git-scroll")
                .size_full()
                .overflow_y_scroll()
                .track_scroll(&self.git_scroll)
                .px_3()
                .pb_3()
                .child(self.git_branches_section(cx))
                .into_any_element(),
            GitSubtab::Worktrees => div()
                .id("git-scroll")
                .size_full()
                .overflow_y_scroll()
                .track_scroll(&self.git_scroll)
                .px_3()
                .pb_3()
                .child(self.git_worktrees_section(cx))
                .into_any_element(),
            GitSubtab::Changes => {
                let selected_commit = self.git_selected_commit.clone();
                let has_commit_diff = selected_commit.is_some()
                    && self
                        .git_commit_diff
                        .as_ref()
                        .is_some_and(|d| !d.is_empty());
                let has_working_diff = self
                    .working_diff
                    .as_ref()
                    .is_some_and(|d| !d.is_empty());
                let changes_summary = Self::changes_header_summary(self.working_diff.as_deref());
                let changes_toolbar = h_flex()
                    .id("git-changes-toolbar")
                    .w_full()
                    .justify_between()
                    .items_center()
                    .gap_2()
                    .pb_2()
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_xs()
                            .text_color(theme::text_muted())
                            .child(changes_summary),
                    )
                    .child(
                        widgets::chip_button("git-changes-refresh-btn")
                            .rounded_full()
                            .px_2p5()
                            .child(Icon::new(IconName::Redo).xsmall())
                            .child("Refresh")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.refresh_working_diff(cx);
                            })),
                    );

                let diff_content = if has_commit_diff || has_working_diff {
                    let mut col = v_flex().w_full().gap_2();
                    let commit_panel_shown = selected_commit.is_some() && has_commit_diff;
                    let commit_diff_len = self.git_commit_diff.as_ref().map_or(0, Vec::len);
                    if let Some(commit_hash) = selected_commit.filter(|_| has_commit_diff) {
                        col = col.child(self.commit_diff_panel(&commit_hash, cx));
                    }
                    if let Some(diffs) = self.working_diff.as_ref().filter(|d| !d.is_empty()) {
                        let show_filter = should_mount_working_diff_filter(
                            commit_panel_shown,
                            commit_diff_len,
                            diffs.len(),
                        );
                        col = col.child(self.file_diff_rows_with_filter(
                            diffs,
                            &self.changes_open_ixs,
                            DiffPanel::Changes,
                            show_filter,
                            cx,
                        ));
                    }
                    col.into_any_element()
                } else if self.working_diff.is_some() {
                    widgets::empty_state(
                        Some(IconName::CircleCheck),
                        "Working Tree Clean",
                        "No changes in working tree.",
                    )
                    .into_any_element()
                } else {
                    widgets::empty_state(
                        Some(IconName::File),
                        "Loading Working Tree Diff…",
                        "Scanning working tree changes.",
                    )
                    .into_any_element()
                };
                div()
                    .id("changes-scroll")
                    .size_full()
                    .overflow_y_scroll()
                    .track_scroll(&self.changes_scroll)
                    .px_3()
                    .pb_3()
                    .child(
                        v_flex()
                            .w_full()
                            .gap_1()
                            .child(changes_toolbar)
                            .child(diff_content),
                    )
                    .into_any_element()
            }
            GitSubtab::Graph => div()
                .size_full()
                .px_3()
                .pb_3()
                .child(self.git_graph_section(cx))
                .into_any_element(),
            GitSubtab::Diff3Way => div()
                .size_full()
                .px_3()
                .pb_3()
                .child(self.git_diff_inspector_section(cx))
                .into_any_element(),
            GitSubtab::Remote => div()
                .id("git-scroll")
                .size_full()
                .overflow_y_scroll()
                .track_scroll(&self.git_scroll)
                .px_3()
                .pb_3()
                .child(self.git_remote_section(cx))
                .into_any_element(),
        };
        let git_pane = div()
            .flex_1()
            .min_h_0()
            .relative()
            .text_sm()
            .text_color(theme::text())
            .child(body);

        let git_pane = match selected {
            GitSubtab::Graph => git_pane.vertical_scrollbar(&self.git_graph_list),
            GitSubtab::Diff3Way => git_pane.vertical_scrollbar(&self.diff3way_list),
            GitSubtab::Changes => git_pane.vertical_scrollbar(&self.changes_scroll),
            _ => git_pane.vertical_scrollbar(&self.git_scroll),
        };

        v_flex()
            .id("git-tab-panel")
            .key_context(crate::app::GIT_KEY_CONTEXT)
            .track_focus(&self.git_focus)
            .on_action(cx.listener(|this, _: &NextGitSubtab, _, cx| this.cycle_git_subtab(1, cx)))
            .on_action(cx.listener(|this, _: &PrevGitSubtab, _, cx| this.cycle_git_subtab(-1, cx)))
            .on_action(cx.listener(|this, _: &SelectGitBranches, _, cx| this.select_git_subtab(GitSubtab::Branches, cx)))
            .on_action(cx.listener(|this, _: &SelectGitWorktrees, _, cx| this.select_git_subtab(GitSubtab::Worktrees, cx)))
            .on_action(cx.listener(|this, _: &SelectGitGraph, _, cx| this.select_git_subtab(GitSubtab::Graph, cx)))
            .on_action(cx.listener(|this, _: &SelectGitDiff3Way, _, cx| this.select_git_subtab(GitSubtab::Diff3Way, cx)))
            .on_action(cx.listener(|this, _: &SelectGitRemote, _, cx| this.select_git_subtab(GitSubtab::Remote, cx)))
            .on_action(cx.listener(|this, _: &NextGitItem, _, cx| this.move_git_selection(1, cx)))
            .on_action(cx.listener(|this, _: &PrevGitItem, _, cx| this.move_git_selection(-1, cx)))
            .on_action(cx.listener(|this, _: &OpenGitItem, _, cx| this.open_git_selection(cx)))
            .on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    window.focus(&this.git_focus, cx);
                }),
            )
            .flex_1()
            .min_h_0()
            .child(h_flex().flex_none().px_3().py_2().child(subtabs))
            .child(git_pane)
            .when(
                matches!(
                    selected,
                    GitSubtab::Branches | GitSubtab::Worktrees | GitSubtab::Graph
                ),
                |col| {
                    col.child(
                        h_flex()
                            .id("git-nav-kbd-hints")
                            .flex_none()
                            .flex_wrap()
                            .items_center()
                            .gap_1p5()
                            .px_3()
                            .py_1()
                            .border_t_1()
                            .border_color(theme::hairline_border())
                            .text_xs()
                            .text_color(theme::text_muted())
                            .child(Kbd::label("j"))
                            .child(Kbd::label("k"))
                            .child("navigate")
                            .child(div().px_1().child("·"))
                            .child(Kbd::label("Enter"))
                            .child("inspect"),
                    )
                },
            )
            .into_any_element()
    }

    fn muted(text: impl Into<gpui::SharedString>) -> impl IntoElement {
        div().text_color(theme::text_muted()).child(text.into())
    }

    /// Theme-aware commit status color: merged (`success`), unmerged (`error`), or detached (`text_muted`).
    pub(super) fn branch_status_color(merged: Option<bool>) -> gpui::Rgba {
        match merged {
            Some(true) => theme::success(),
            Some(false) => theme::error(),
            None => theme::text_muted(),
        }
    }

    /// Theme-aware diff delta colors (`(added, removed)`).
    pub(super) fn diff_stat_colors() -> (gpui::Rgba, gpui::Rgba) {
        (theme::success(), theme::error())
    }

    /// A commit marker: a filled dot plus the short hash, both in `color`. The shared
    /// motif across branches, worktrees and the graph — status lives in the colour.
    fn commit_token(head: &str, color: gpui::Rgba, mono_font: &gpui::SharedString) -> impl IntoElement {
        let short: String = head.chars().take(7).collect();
        h_flex()
            .flex_none()
            .gap_1()
            .items_center()
            .text_color(color)
            .child(div().child("●"))
            .child(div().font_family(mono_font.clone()).child(short))
    }

    /// Refresh working-tree diff off the UI thread with sequence guarding.
    pub(super) fn refresh_working_diff(&mut self, cx: &mut Context<Self>) {
        self.git_working_diff_seq = self.git_working_diff_seq.wrapping_add(1);
        let seq = self.git_working_diff_seq;
        let root = crate::vcs::repo_root_of(&self.path).to_path_buf();
        cx.spawn(async move |this, cx| {
            let diff = cx
                .background_executor()
                .spawn(async move { crate::vcs::working_diff(&root) })
                .await;
            let _ = this.update(cx, |chamber, cx| {
                if chamber.git_working_diff_seq == seq {
                    chamber.working_diff = diff;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub(super) fn changes_header_summary(working_diff: Option<&[crate::vcs::FileDiff]>) -> String {
        match working_diff {
            None => "Working tree · Scanning…".to_string(),
            Some(files) => {
                let count = files.len();
                let noun = if count == 1 { "file" } else { "files" };
                format!("{count} changed {noun}")
            }
        }
    }

    // ── Branches ───────────────────────────────────────────────────────────────

    /// Filter a branch slice by the unmerged-only toggle and case-insensitive substring query
    /// (SSOT between rendering and cursor navigation).
    pub(super) fn filter_branch_list<'a>(
        branches: &'a [crate::vcs::BranchInfo],
        unmerged_only: bool,
        query: &str,
    ) -> Vec<&'a crate::vcs::BranchInfo> {
        let needle = query.trim().to_lowercase();
        branches
            .iter()
            .filter(|b| {
                (!unmerged_only || !b.merged)
                    && (needle.is_empty() || b.name.to_lowercase().contains(&needle))
            })
            .collect()
    }

    /// Build clipboard payloads for a commit row's right-click context menu.
    pub(super) fn commit_context_payloads(
        row: &crate::vcs::GraphRow,
    ) -> Option<CommitContextPayloads> {
        let hash = row.hash.as_deref().map(str::trim).filter(|s| !s.is_empty())?;
        let full_hash = row
            .full_hash
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(hash)
            .to_string();
        let short_hash: String = if full_hash.chars().count() >= 7 {
            full_hash.chars().take(7).collect()
        } else {
            hash.to_string()
        };
        let subject = row.subject.trim().to_string();
        let summary = if subject.is_empty() {
            short_hash.clone()
        } else {
            format!("{short_hash} {subject}")
        };
        Some(CommitContextPayloads {
            full_hash,
            short_hash,
            subject,
            summary,
        })
    }

    /// Build context-menu action payloads for a branch row.
    /// `Checkout Branch` is offered only for local non-current branches so remote
    /// refs cannot inadvertently detach `HEAD`.
    pub(super) fn branch_context_actions(
        branch: &crate::vcs::BranchInfo,
        is_remote: bool,
    ) -> BranchContextActions {
        BranchContextActions {
            copy_name: branch.name.clone(),
            compare_target: branch.name.clone(),
            checkout_target: (!branch.is_current && !is_remote).then(|| branch.name.clone()),
        }
    }

    /// Build context-menu payloads for a worktree row.
    pub(super) fn worktree_context_payloads(
        wt: &crate::vcs::WorktreeInfo,
    ) -> WorktreeContextPayloads {
        let path = {
            let trimmed = wt.path.trim();
            (!trimmed.is_empty()).then(|| trimmed.to_string())
        };
        let branch = wt
            .branch
            .as_deref()
            .map(str::trim)
            .filter(|b| !b.is_empty())
            .map(str::to_string);
        WorktreeContextPayloads {
            open_folder_path: path.clone(),
            path,
            branch,
        }
    }

    /// Return the ordered list of branch entries visible under the active [`BranchScope`],
    /// unmerged filter, and search query so cursor navigation (`j`/`k` and `Enter`) and row
    /// rendering share one index space.
    pub(in crate::app) fn visible_branches(&self) -> Vec<&crate::vcs::BranchInfo> {
        let local = Self::filter_branch_list(
            self.git_branches.as_deref().unwrap_or(&[]),
            self.git_branch_unmerged_only,
            &self.git_branch_filter_query,
        );
        let remote = Self::filter_branch_list(
            self.git_remote_branches.as_deref().unwrap_or(&[]),
            self.git_branch_unmerged_only,
            &self.git_branch_filter_query,
        );
        match self.git_branch_scope {
            BranchScope::All => local.into_iter().chain(remote).collect(),
            BranchScope::Local => local,
            BranchScope::Remote => remote,
        }
    }

    fn render_branch_row(
        &self,
        branch: &crate::vcs::BranchInfo,
        is_remote: bool,
        cursor_ix: usize,
        mono_font: &gpui::SharedString,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let color = Self::branch_status_color(Some(branch.merged));
        let is_selected = self.git_selected_branch.as_deref() == Some(branch.name.as_str());
        let name = branch.name.clone();
        let actions = Self::branch_context_actions(branch, is_remote);
        let is_cursor = self.git_cursor_branch == Some(cursor_ix);
        let view = cx.entity().clone();
        let row = h_flex()
            .id(("branch-row", cursor_ix))
            .w_full()
            .gap_2()
            .items_center()
            .px_2()
            .py_1()
            .rounded_md()
            .cursor_pointer()
            .hover(|s| s.bg(theme::bg_surface_raised()))
            .border_1()
            .border_color(gpui::transparent_black())
            .when(is_cursor, |d| {
                d.bg(theme::bg_surface_raised())
                    .border_color(theme::accent())
            })
            .when(is_selected && !is_cursor, |d| d.bg(theme::bg_surface_raised()))
            .on_click(cx.listener(move |this, _, window, cx| {
                window.focus(&this.git_focus, cx);
                this.git_cursor_branch = Some(cursor_ix);
                this.select_branch(name.clone(), cx);
                cx.notify();
            }))
            .context_menu(move |mut menu, _, _| {
                let copy_name = actions.copy_name.clone();
                let view_copy = view.clone();
                menu = menu.item(PopupMenuItem::new("Copy Branch Name").on_click(
                    move |_, window, cx| {
                        view_copy.update(cx, |this, cx| {
                            this.handle_context_menu_action(
                                ContextMenuAction::CopyText(copy_name.clone()),
                                cx,
                            );
                        });
                        window.refresh();
                    },
                ));

                let compare_name = actions.compare_target.clone();
                let view_compare = view.clone();
                menu = menu.item(PopupMenuItem::new("Compare in 3-Way Diff").on_click(
                    move |_, window, cx| {
                        view_compare.update(cx, |this, cx| {
                            this.compare_branch_in_3way(compare_name.clone(), cx);
                        });
                        window.refresh();
                    },
                ));

                if let Some(checkout_name) = actions.checkout_target.clone() {
                    let view_checkout = view.clone();
                    menu = menu.item(PopupMenuItem::new("Checkout Branch").on_click(
                        move |_, window, cx| {
                            view_checkout.update(cx, |this, cx| {
                                this.checkout_git_branch(checkout_name.clone(), cx);
                            });
                            window.refresh();
                        },
                    ));
                }

                menu
            })
            .child(Self::commit_token(&branch.head, color, mono_font))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .when(branch.is_current, |d| d.text_color(theme::accent()))
                    .when(is_remote, |d| d.text_color(theme::text()))
                    .child(branch.name.clone()),
            )
            .when(branch.is_current, |d| {
                d.child(
                    div()
                        .flex_none()
                        .px_1p5()
                        .py_0p5()
                        .rounded_sm()
                        .bg(theme::accent_soft())
                        .text_xs()
                        .font_weight(gpui::FontWeight::BOLD)
                        .text_color(theme::accent())
                        .child("HEAD"),
                )
            })
            .when(is_remote, |d| {
                d.child(
                    div()
                        .flex_none()
                        .px_1p5()
                        .py_0p5()
                        .rounded_sm()
                        .bg(theme::bg_surface())
                        .border_1()
                        .border_color(theme::glass_highlight())
                        .text_xs()
                        .text_color(theme::text_muted())
                        .child("remote"),
                )
            });

        // The diff panel is an accordion under the row that was clicked.
        // Appending it after the whole list instead put it thousands of
        // pixels below the fold with 126 branches — the click looked dead.
        let mut entry = v_flex().w_full().child(row);
        if is_selected {
            entry = entry.child(self.branch_diff_panel(&branch.name, cx));
        }
        entry.into_any_element()
    }

    fn git_branches_section(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let mono_font = cx.theme().mono_font_family.clone();
        let unmerged_only = self.git_branch_unmerged_only;
        let query = self.git_branch_filter_query.as_str();
        let trimmed_query = query.trim();
        let has_query = !trimmed_query.is_empty();
        let local_all = self.git_branches.as_deref().unwrap_or(&[]);
        let remote_all = self.git_remote_branches.as_deref().unwrap_or(&[]);
        let local = Self::filter_branch_list(local_all, unmerged_only, query);
        let remote = Self::filter_branch_list(remote_all, unmerged_only, query);
        let local_count = local_all.len();
        let remote_count = remote_all.len();
        let total_count = local_count + remote_count;
        let selected_scope = self.git_branch_scope;
        let fetching = self.git_fetching_remotes;

        let scope_pills = widgets::capsule_tab_bar("git-branch-scope-pills")
            .p_0p5()
            .children(BranchScope::ALL.map(|scope| {
                let is_sel = scope == selected_scope;
                let ix = scope.index();
                let count = match scope {
                    BranchScope::All => total_count,
                    BranchScope::Local => local_count,
                    BranchScope::Remote => remote_count,
                };
                let label = format!("{} ({count})", scope.label());
                widgets::capsule_tab_pill(("branch-scope-pill", ix), is_sel)
                    .px_2p5()
                    .py_0p5()
                    .child(label)
                    .on_click(cx.listener(move |this, _, _window, cx| {
                        this.git_branch_scope = BranchScope::from_index(ix);
                        this.git_cursor_branch = None;
                        cx.notify();
                    }))
            }));

        let unmerged_pill = widgets::filter_pill("git-branches-unmerged-pill", unmerged_only)
            .child("Unmerged")
            .on_click(cx.listener(|this, _, _, cx| {
                this.git_branch_unmerged_only = !this.git_branch_unmerged_only;
                this.git_cursor_branch = None;
                cx.notify();
            }));

        let fetch_btn = widgets::chip_button("git-branches-fetch-btn")
            .text_color(if fetching {
                theme::accent()
            } else {
                theme::text_secondary()
            })
            .child(Icon::new(IconName::Redo).xsmall())
            .child(if fetching { "Fetching…" } else { "Fetch" })
            .on_click(cx.listener(|this, _, _, cx| {
                if this.git_fetching_remotes {
                    return;
                }
                this.git_fetching_remotes = true;
                this.git_worktrees_refresh_seq = this.git_worktrees_refresh_seq.wrapping_add(1);
                let worktrees_seq = this.git_worktrees_refresh_seq;
                cx.notify();
                let root = crate::vcs::repo_root_of(&this.path).to_path_buf();
                cx.spawn(async move |this, cx| {
                    let (fetch_res, fp, base, branches, remote_branches, worktrees, graph, remote_info) = cx
                        .background_executor()
                        .spawn(async move {
                            let fetch_res = crate::vcs::fetch_remotes(&root);
                            let fp = crate::vcs::branch_fingerprint(&root);
                            let base = hadron_gluon::worktree::default_branch(&root);
                            let branches = crate::vcs::list_branches(&root, &base);
                            let remote_branches = crate::vcs::list_remote_branches(&root, &base);
                            let worktrees = crate::vcs::list_worktrees(&root);
                            let graph = crate::vcs::commit_graph(&root);
                            let remote_info = crate::vcs::get_remote_tracking_info(&root);
                            (fetch_res, fp, base, branches, remote_branches, worktrees, graph, remote_info)
                        })
                        .await;
                    let _ = this.update(cx, |chamber, cx| {
                        chamber.git_fetching_remotes = false;
                        if chamber.git_worktrees_refresh_seq == worktrees_seq {
                            chamber.git_branch_fingerprint = Some(fp);
                            chamber.git_base_branch = base;
                            chamber.git_branches = Some(branches);
                            chamber.git_remote_branches = Some(remote_branches);
                            chamber.git_worktrees = Some(worktrees);
                            chamber.git_log_graph = graph;
                            chamber.git_remote_info = Some(remote_info);
                            chamber.rebuild_graph_rows();
                        }
                        match fetch_res {
                            Ok(msg) => {
                                chamber.toast_manager.push(ToastKind::Success, msg, None);
                            }
                            Err(err) => {
                                chamber.toast_manager.push(
                                    ToastKind::Warning,
                                    format!("Fetch failed: {err}"),
                                    None,
                                );
                            }
                        }
                        cx.notify();
                    });
                })
                .detach();
            }));

        let toolbar = h_flex()
            .w_full()
            .flex_wrap()
            .justify_between()
            .items_center()
            .gap_2()
            .pb_1p5()
            .child(
                h_flex()
                    .flex_wrap()
                    .items_center()
                    .gap_1p5()
                    .child(scope_pills)
                    .child(unmerged_pill),
            )
            .child(fetch_btn);

        let search_bar = h_flex()
            .w_full()
            .min_w_0()
            .items_center()
            .gap_1p5()
            .pb_2()
            // Prevent clicks inside the filter input from bubbling up to `git-tab-panel`
            // and stealing focus back to `this.git_focus`.
            .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                Icon::new(IconName::Search)
                    .xsmall()
                    .text_color(theme::text_muted()),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(Input::new(&self.git_branch_filter_input).xsmall().w_full()),
            )
            .when(has_query, |row| {
                row.child(
                    widgets::chip_button("git-branch-filter-clear")
                        .px_1p5()
                        .py_0p5()
                        .tooltip(|window, cx| Tooltip::new("Clear branch filter").build(window, cx))
                        .child(Icon::new(IconName::Close).xsmall())
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.git_branch_filter_input
                                .update(cx, |s, cx| s.set_value("", window, cx));
                            this.git_branch_filter_query.clear();
                            this.git_cursor_branch = None;
                            cx.notify();
                        })),
                )
            });

        let rows: gpui::AnyElement = if self.git_branches.is_none() && self.git_remote_branches.is_none() {
            Self::muted("Loading branches...").into_any_element()
        } else {
            let base_name = self.git_base_branch.as_str();
            match selected_scope {
                BranchScope::Local => {
                    if local.is_empty() {
                        let (title, detail) = if has_query {
                            (
                                "No Matching Local Branches",
                                format!("No local branches match \"{trimmed_query}\"."),
                            )
                        } else if unmerged_only {
                            (
                                "No Unmerged Local Branches",
                                format!("All local branches are merged into `{base_name}`."),
                            )
                        } else {
                            (
                                "No Local Branches",
                                "No local branches found.".to_string(),
                            )
                        };
                        widgets::empty_state(None, title, detail).into_any_element()
                    } else {
                        let mut list = v_flex().w_full();
                        for (ix, branch) in local.iter().enumerate() {
                            list = list.child(self.render_branch_row(
                                branch,
                                false,
                                ix,
                                &mono_font,
                                cx,
                            ));
                        }
                        list.into_any_element()
                    }
                }
                BranchScope::Remote => {
                    if remote.is_empty() {
                        let (title, detail) = if has_query {
                            (
                                "No Matching Remote Branches",
                                format!("No remote branches match \"{trimmed_query}\"."),
                            )
                        } else if unmerged_only {
                            (
                                "No Unmerged Remote Branches",
                                format!("All remote branches are merged into `{base_name}`."),
                            )
                        } else {
                            (
                                "No Remote Branches",
                                "No remote-tracking branches found.".to_string(),
                            )
                        };
                        widgets::empty_state(None, title, detail).into_any_element()
                    } else {
                        let mut list = v_flex().w_full();
                        for (ix, branch) in remote.iter().enumerate() {
                            list = list.child(self.render_branch_row(
                                branch,
                                true,
                                ix,
                                &mono_font,
                                cx,
                            ));
                        }
                        list.into_any_element()
                    }
                }
                BranchScope::All => {
                    if local.is_empty() && remote.is_empty() {
                        let (title, detail) = if has_query {
                            (
                                "No Matching Branches",
                                format!("No branches match \"{trimmed_query}\"."),
                            )
                        } else if unmerged_only {
                            (
                                "No Unmerged Branches",
                                format!("All local and remote branches are merged into `{base_name}`."),
                            )
                        } else {
                            (
                                "No Branches",
                                "No local or remote branches found.".to_string(),
                            )
                        };
                        widgets::empty_state(None, title, detail).into_any_element()
                    } else {
                        let mut list = v_flex().w_full().gap_2();
                        let mut local_sec = v_flex().w_full();
                        local_sec = local_sec.child(
                            div()
                                .px_2()
                                .py_0p5()
                                .text_xs()
                                .font_weight(gpui::FontWeight::BOLD)
                                .text_color(theme::text_muted())
                                .child(format!("LOCAL BRANCHES ({})", local.len())),
                        );
                        if local.is_empty() {
                            local_sec = local_sec.child(div().px_2().py_1().child(Self::muted(
                                if has_query {
                                    "No matching local branches."
                                } else if unmerged_only {
                                    "No unmerged local branches."
                                } else {
                                    "No local branches."
                                },
                            )));
                        } else {
                            for (ix, branch) in local.iter().enumerate() {
                                local_sec = local_sec.child(self.render_branch_row(
                                    branch,
                                    false,
                                    ix,
                                    &mono_font,
                                    cx,
                                ));
                            }
                        }
                        list = list.child(local_sec);

                        let mut remote_sec = v_flex().w_full();
                        remote_sec = remote_sec.child(
                            div()
                                .px_2()
                                .py_0p5()
                                .text_xs()
                                .font_weight(gpui::FontWeight::BOLD)
                                .text_color(theme::text_muted())
                                .child(format!("REMOTE BRANCHES ({})", remote.len())),
                        );
                        if remote.is_empty() {
                            remote_sec = remote_sec.child(div().px_2().py_1().child(Self::muted(
                                if has_query {
                                    "No matching remote-tracking branches."
                                } else if unmerged_only {
                                    "No unmerged remote-tracking branches."
                                } else {
                                    "No remote-tracking branches."
                                },
                            )));
                        } else {
                            let offset = local.len();
                            for (ix, branch) in remote.iter().enumerate() {
                                remote_sec = remote_sec.child(self.render_branch_row(
                                    branch,
                                    true,
                                    offset + ix,
                                    &mono_font,
                                    cx,
                                ));
                            }
                        }
                        list = list.child(remote_sec);
                        list.into_any_element()
                    }
                }
            }
        };

        v_flex()
            .w_full()
            .gap_1()
            .child(toolbar)
            .child(search_bar)
            .child(rows)
    }

    /// Compute (or toggle off) the diff of a branch against the repo's base branch off the UI thread.
    /// Clicking the already-selected branch clears the panel.
    pub(crate) fn select_branch(&mut self, name: String, cx: &mut Context<Self>) {
        self.git_branch_diff_seq = self.git_branch_diff_seq.wrapping_add(1);
        if self.git_selected_branch.as_deref() == Some(name.as_str()) {
            self.git_selected_branch = None;
            self.git_branch_diff = None;
            self.git_branch_diff_loading = false;
            return;
        }
        let seq = self.git_branch_diff_seq;
        let root = crate::vcs::repo_root_of(&self.path).to_path_buf();
        let name_bg = name.clone();
        let name_ui = name.clone();
        self.git_branch_diff = None;
        self.git_branch_diff_loading = true;
        self.git_branch_open_ixs.clear();
        self.git_selected_branch = Some(name);
        cx.spawn(async move |this, cx| {
            let (base, diff) = cx
                .background_executor()
                .spawn(async move {
                    let base = hadron_gluon::worktree::default_branch(&root);
                    let diff = crate::vcs::branch_diff(&root, &base, &name_bg);
                    (base, diff)
                })
                .await;
            let _ = this.update(cx, |chamber, cx| {
                chamber.git_base_branch = base;
                if chamber.git_branch_diff_seq == seq
                    && chamber.git_selected_branch.as_deref() == Some(name_ui.as_str())
                {
                    chamber.git_branch_diff = diff;
                    chamber.git_branch_diff_loading = false;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Select `branch` (without toggling off if already selected) and switch to `Git > 3-Way Diff`.
    pub(crate) fn compare_branch_in_3way(&mut self, branch: String, cx: &mut Context<Self>) {
        if self.git_selected_branch.as_deref() != Some(branch.as_str()) {
            self.select_branch(branch, cx);
        }
        self.select_git_subtab(GitSubtab::Diff3Way, cx);
    }

    /// Check out an existing local branch asynchronously off the UI thread.
    pub(crate) fn checkout_git_branch(&mut self, branch: String, cx: &mut Context<Self>) {
        let root = crate::vcs::repo_root_of(&self.path).to_path_buf();
        let branch_bg = branch.clone();
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move { crate::vcs::checkout_branch(&root, &branch_bg) })
                .await;
            let _ = this.update(cx, |chamber, cx| {
                match res {
                    Ok(msg) => {
                        chamber.show_toast(ToastKind::Success, msg, Some(3), cx);
                        chamber.refresh_git_worktrees(cx);
                        chamber.refresh_working_diff(cx);
                    }
                    Err(err) => {
                        chamber.show_toast(ToastKind::Error, err, Some(5), cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// The changed-files panel for the selected branch: a `N files  +A −R` header over
    /// the shared collapsible file-diff list.
    fn branch_diff_panel(&self, branch: &str, cx: &mut Context<Self>) -> impl IntoElement {
        let body: gpui::AnyElement = if self.git_branch_diff_loading {
            Self::muted("Loading branch diff…").into_any_element()
        } else {
            match &self.git_branch_diff {
                None => Self::muted(format!(
                    "Could not diff this branch against {}.",
                    self.git_base_branch
                ))
                .into_any_element(),
                Some(files) if files.is_empty() => Self::muted(format!(
                    "No changes relative to {}.",
                    self.git_base_branch
                ))
                .into_any_element(),
                Some(files) => {
                    let added: usize = files.iter().map(|f| f.added).sum();
                    let removed: usize = files.iter().map(|f| f.removed).sum();
                    let n = files.len();
                    let (add_color, del_color) = Self::diff_stat_colors();
                    let stats = h_flex()
                        .gap_2()
                        .items_center()
                        .text_xs()
                        .child(
                            div()
                                .text_color(theme::text_muted())
                                .child(format!("{n} file{}", if n == 1 { "" } else { "s" })),
                        )
                        .child(div().text_color(add_color).child(format!("+{added}")))
                        .child(div().text_color(del_color).child(format!("−{removed}")));
                    v_flex()
                        .w_full()
                        .gap_1()
                        .child(stats)
                        .child(self.file_diff_rows(files, &self.git_branch_open_ixs, DiffPanel::Branch, cx))
                        .into_any_element()
                }
            }
        };

        let title = branch.to_string();
        v_flex()
            .w_full()
            .gap_2()
            .mb_2()
            .ml_2()
            .mr_2()
            .pl_3()
            .pr_3()
            .py_2()
            .border_l_2()
            .border_color(theme::border())
            .child(
                h_flex()
                    .id("branch-diff-close")
                    .w_full()
                    .gap_2()
                    .justify_between()
                    .items_center()
                    .cursor_pointer()
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.git_branch_diff_seq = this.git_branch_diff_seq.wrapping_add(1);
                        this.git_selected_branch = None;
                        this.git_branch_diff = None;
                        this.git_branch_diff_loading = false;
                        cx.notify();
                    }))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_color(theme::accent())
                            .child(format!("Changes in {title}")),
                    )
                    .child(
                        widgets::chip_button("branch-diff-close-btn")
                            .px_1p5()
                            .py_0()
                            .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(cx.listener(|this, _, _, cx| {
                                cx.stop_propagation();
                                this.git_branch_diff_seq = this.git_branch_diff_seq.wrapping_add(1);
                                this.git_selected_branch = None;
                                this.git_branch_diff = None;
                                this.git_branch_diff_loading = false;
                                cx.notify();
                            }))
                            .child(Icon::new(IconName::Close).xsmall())
                            .child("Close"),
                    ),
            )
            .child(body)
    }

    /// Compute (or toggle off) the patch diff of a commit off the UI thread.
    /// Clicking the already-selected commit clears the panel.
    pub(crate) fn select_commit(&mut self, hash: String, cx: &mut Context<Self>) {
        self.git_commit_diff_seq = self.git_commit_diff_seq.wrapping_add(1);
        let previous = self.git_selected_commit.take();
        let toggled_off = previous.as_deref() == Some(hash.as_str());
        if toggled_off {
            self.git_commit_diff = None;
            self.git_commit_message = None;
            self.git_commit_diff_loading = false;
        } else {
            let seq = self.git_commit_diff_seq;
            let root = crate::vcs::repo_root_of(&self.path).to_path_buf();
            let hash_bg = hash.clone();
            let hash_ui = hash.clone();
            self.git_commit_diff = None;
            self.git_commit_message = None;
            self.git_commit_diff_loading = true;
            self.git_commit_open_ixs.clear();
            self.git_selected_commit = Some(hash.clone());
            cx.spawn(async move |this, cx| {
                let (diff, message) = cx
                    .background_executor()
                    .spawn(async move {
                        let diff = crate::vcs::commit_diff(&root, &hash_bg);
                        let message = crate::vcs::commit_message(&root, &hash_bg);
                        (diff, message)
                    })
                    .await;
                let _ = this.update(cx, |chamber, cx| {
                    if chamber.git_commit_diff_seq == seq
                        && chamber.git_selected_commit.as_deref() == Some(hash_ui.as_str())
                    {
                        chamber.git_commit_diff = diff;
                        chamber.git_commit_message = message;
                        chamber.git_commit_diff_loading = false;
                        chamber.invalidate_graph_row(&hash_ui);
                        cx.notify();
                    }
                });
            })
            .detach();
        }
        // Both the row that just closed and the one that just opened changed height.
        let changed: Vec<&str> = previous
            .as_deref()
            .into_iter()
            .chain((!toggled_off).then_some(hash.as_str()))
            .collect();
        for h in changed {
            self.invalidate_graph_row(h);
        }
    }

    /// Open `Git -> Changes` and load both the working tree diff and the turn's commit diff,
    /// auto-expanding `file_filter` (or all files when `file_filter` is `None`).
    pub(crate) fn open_turn_diff(
        &mut self,
        commit_hint: Option<String>,
        file_filter: Option<String>,
        cx: &mut Context<Self>,
    ) {
        self.prefs.inspector_collapsed = false;
        self.right_rail_tab = RightRailTab::Git;
        self.git_subtab = GitSubtab::Changes;

        let target_sha = commit_hint
            .and_then(|sha| {
                self.git_graph_rows
                    .iter()
                    .find_map(|r| {
                        r.full_hash
                            .as_ref()
                            .filter(|fh| fh.starts_with(&sha) || r.hash.as_deref() == Some(sha.as_str()))
                            .cloned()
                    })
                    .or(Some(sha))
            })
            .or_else(|| self.git_selected_commit.clone())
            .unwrap_or_else(|| "HEAD".to_string());

        self.git_working_diff_seq = self.git_working_diff_seq.wrapping_add(1);
        let working_seq = self.git_working_diff_seq;
        self.git_commit_diff_seq = self.git_commit_diff_seq.wrapping_add(1);
        let commit_seq = self.git_commit_diff_seq;
        self.git_selected_commit = Some(target_sha.clone());
        self.git_commit_diff = None;
        self.git_commit_message = None;
        self.git_commit_diff_loading = true;

        let root = crate::vcs::repo_root_of(&self.path).to_path_buf();
        cx.spawn(async move |this, cx| {
            let sha_bg = target_sha.clone();
            let (w_diff, c_diff, c_msg) = cx
                .background_executor()
                .spawn(async move {
                    let w = crate::vcs::working_diff(&root);
                    let c = crate::vcs::commit_diff(&root, &sha_bg);
                    let m = crate::vcs::commit_message(&root, &sha_bg);
                    (w, c, m)
                })
                .await;
            let _ = this.update(cx, |chamber, cx| {
                let matches_filter = |path: &str, filter: &str| -> bool {
                    path == filter
                        || path.ends_with(&format!("/{filter}"))
                        || path.ends_with(&format!("\\{filter}"))
                };
                let mut updated = false;
                if chamber.git_working_diff_seq == working_seq {
                    if let Some(ref files) = w_diff {
                        chamber.changes_open_ixs.clear();
                        for (i, d) in files.iter().enumerate() {
                            if file_filter.as_deref().is_none_or(|f| matches_filter(&d.path, f)) {
                                chamber.changes_open_ixs.insert(i);
                            }
                        }
                    }
                    chamber.working_diff = w_diff;
                    updated = true;
                }

                if chamber.git_commit_diff_seq == commit_seq {
                    if let Some(ref files) = c_diff {
                        chamber.git_commit_open_ixs.clear();
                        for (i, d) in files.iter().enumerate() {
                            if file_filter.as_deref().is_none_or(|f| matches_filter(&d.path, f)) {
                                chamber.git_commit_open_ixs.insert(i);
                            }
                        }
                        if chamber.git_commit_open_ixs.is_empty() {
                            for i in 0..files.len() {
                                chamber.git_commit_open_ixs.insert(i);
                            }
                        }
                    }
                    chamber.git_selected_commit = Some(target_sha);
                    chamber.git_commit_diff = c_diff;
                    chamber.git_commit_message = c_msg;
                    chamber.git_commit_diff_loading = false;
                    updated = true;
                }
                if updated {
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    /// Tell the Graph subtab's virtual list that one row's height changed.
    ///
    /// `gpui::list` caches the height it measured for each item and only re-measures
    /// what it is told about — a selected row grows by its diff panel, so without this
    /// the list keeps the old height and the rows below it overlap. `splice` (rather
    /// than `reset`) invalidates the single row and leaves the scroll position alone.
    fn invalidate_graph_row(&mut self, full_hash: &str) {
        if let Some(ix) = self
            .git_graph_rows
            .iter()
            .position(|r| r.full_hash.as_deref() == Some(full_hash))
        {
            self.git_graph_list.splice(ix..ix + 1, 1);
        }
    }

    /// The changed-files panel for the selected commit: a `N files  +A −R` header over
    /// the shared collapsible file-diff list.
    fn commit_diff_panel(&self, commit_hash: &str, cx: &mut Context<Self>) -> impl IntoElement {
        let body: gpui::AnyElement = if self.git_commit_diff_loading {
            Self::muted("Loading commit diff…").into_any_element()
        } else {
            match &self.git_commit_diff {
                None => Self::muted("Could not load diff for this commit.").into_any_element(),
                Some(files) if files.is_empty() => {
                    Self::muted("No changes in this commit.").into_any_element()
                }
                Some(files) => {
                    let added: usize = files.iter().map(|f| f.added).sum();
                    let removed: usize = files.iter().map(|f| f.removed).sum();
                    let n = files.len();
                    let (add_color, del_color) = Self::diff_stat_colors();
                    let stats = h_flex()
                        .gap_2()
                        .items_center()
                        .text_xs()
                        .child(
                            div()
                                .text_color(theme::text_muted())
                                .child(format!("{n} file{}", if n == 1 { "" } else { "s" })),
                        )
                        .child(div().text_color(add_color).child(format!("+{added}")))
                        .child(div().text_color(del_color).child(format!("−{removed}")));
                    v_flex()
                        .w_full()
                        .gap_1()
                        .child(stats)
                        .child(self.file_diff_rows(files, &self.git_commit_open_ixs, DiffPanel::Commit, cx))
                        .into_any_element()
                }
            }
        };

        let short_hash: String = commit_hash.chars().take(7).collect();
        v_flex()
            .w_full()
            .gap_2()
            .mb_2()
            .ml_2()
            .mr_2()
            .pl_3()
            .pr_3()
            .py_2()
            .border_l_2()
            .border_color(theme::border())
            .child(
                h_flex()
                    .id("commit-diff-close")
                    .w_full()
                    .gap_2()
                    .justify_between()
                    .items_center()
                    .cursor_pointer()
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.git_commit_diff_seq = this.git_commit_diff_seq.wrapping_add(1);
                        this.git_selected_commit = None;
                        this.git_commit_diff = None;
                        this.git_commit_message = None;
                        this.git_commit_diff_loading = false;
                        cx.notify();
                    }))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_color(theme::accent())
                            .child(format!("Changes in commit {short_hash}")),
                    )
                    .child(
                        widgets::chip_button("commit-diff-close-btn")
                            .px_1p5()
                            .py_0()
                            .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(cx.listener(|this, _, _, cx| {
                                cx.stop_propagation();
                                this.git_commit_diff_seq = this.git_commit_diff_seq.wrapping_add(1);
                                this.git_selected_commit = None;
                                this.git_commit_diff = None;
                                this.git_commit_message = None;
                                this.git_commit_diff_loading = false;
                                cx.notify();
                            }))
                            .child(Icon::new(IconName::Close).xsmall())
                            .child("Close"),
                    ),
            )
            .when_some(self.git_commit_message.as_ref(), |this, msg| {
                if msg.trim().is_empty() {
                    return this;
                }
                let mut msg_box = v_flex().gap_0p5().w_full();
                for (ix, line) in msg.lines().enumerate() {
                    let is_subject = ix == 0;
                    msg_box = msg_box.child(
                        div()
                            .text_xs()
                            .when(is_subject, |d| d.text_color(theme::text()).font_weight(gpui::FontWeight::BOLD))
                            .when(!is_subject, |d| d.text_color(theme::text_muted()))
                            .child(if line.is_empty() { " ".to_string() } else { line.to_string() }),
                    );
                }
                this.child(
                    v_flex()
                        .w_full()
                        .p_2()
                        .rounded_md()
                        .bg(theme::glass_card())
                        .border_1()
                        .border_color(theme::glass_highlight())
                        .child(msg_box),
                )
            })
            .child(body)
    }

    // ── Worktrees ────────────────────────────────────────────────────────────────

    /// The branch a worktree row selects when clicked, and the single home of
    /// "is this row clickable at all" — `None` for a detached HEAD, which has no
    /// branch to diff and must therefore stay inert rather than look live.
    pub(crate) fn worktree_selects_branch(wt: &crate::vcs::WorktreeInfo) -> Option<String> {
        wt.branch.clone()
    }

    /// Refresh worktrees, local/remote branches, and the active selected branch/worktree diff
    /// asynchronously on the background executor.
    pub(crate) fn refresh_git_worktrees(&mut self, cx: &mut Context<Self>) {
        self.git_worktrees_refresh_seq = self.git_worktrees_refresh_seq.wrapping_add(1);
        let worktrees_seq = self.git_worktrees_refresh_seq;
        let branch_seq = self.git_branch_diff_seq;
        let root = crate::vcs::repo_root_of(&self.path).to_path_buf();
        let selected_branch = self.git_selected_branch.clone();
        let selected_wt_path = self
            .git_cursor_worktree
            .and_then(|ix| self.git_worktrees.as_ref()?.get(ix))
            .map(|wt| wt.path.clone());
        cx.spawn(async move |this, cx| {
            let (fp, base, branches, remote_branches, worktrees, branch_diff_update) = cx
                .background_executor()
                .spawn(async move {
                    let fp = crate::vcs::branch_fingerprint(&root);
                    let base = hadron_gluon::worktree::default_branch(&root);
                    let branches = crate::vcs::list_branches(&root, &base);
                    let remote_branches = crate::vcs::list_remote_branches(&root, &base);
                    let worktrees = crate::vcs::list_worktrees(&root);
                    let rotated_branch = selected_wt_path.as_deref().and_then(|wt_path| {
                        worktrees
                            .iter()
                            .find(|wt| wt.path == wt_path)
                            .and_then(|wt| wt.branch.clone())
                    });
                    let active_branch = rotated_branch.or(selected_branch);
                    let branch_diff_update = active_branch.map(|b| {
                        let diff = crate::vcs::branch_diff(&root, &base, &b);
                        (b, diff)
                    });
                    (fp, base, branches, remote_branches, worktrees, branch_diff_update)
                })
                .await;
            let _ = this.update(cx, |chamber, cx| {
                let mut updated = false;
                if chamber.git_worktrees_refresh_seq == worktrees_seq {
                    chamber.git_branch_fingerprint = Some(fp);
                    chamber.git_base_branch = base;
                    chamber.git_branches = Some(branches);
                    chamber.git_remote_branches = Some(remote_branches);
                    chamber.git_worktrees = Some(worktrees);
                    updated = true;
                }
                if let Some((b, diff)) = branch_diff_update {
                    if crate::app::reload::should_apply_branch_diff_update(
                        branch_seq,
                        chamber.git_branch_diff_seq,
                        chamber.git_selected_branch.is_some(),
                        chamber.git_branch_diff_loading,
                    ) {
                        chamber.git_selected_branch = Some(b);
                        chamber.git_branch_diff = diff;
                        updated = true;
                    }
                }
                if updated {
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub(crate) fn format_worktree_collision_badge(
        collisions: &[crate::vcs::WorktreeFileCollision],
    ) -> Option<String> {
        match collisions.len() {
            0 => None,
            1 => Some("1 file overlap".to_string()),
            n => Some(format!("{n} file overlaps")),
        }
    }

    pub(crate) fn format_worktree_collision_detail(
        collision: &crate::vcs::WorktreeFileCollision,
    ) -> String {
        format!(
            "{} (with {})",
            collision.path,
            collision.peer_worktrees.join(", ")
        )
    }

    pub(crate) fn format_worktree_collision_banner(
        worktrees: &[crate::vcs::WorktreeInfo],
    ) -> Option<(String, Vec<String>)> {
        let mut unique_files = std::collections::BTreeSet::new();
        let mut affected_worktrees = 0usize;
        for wt in worktrees {
            if !wt.colliding_files.is_empty() {
                affected_worktrees += 1;
                for c in &wt.colliding_files {
                    unique_files.insert(c.path.clone());
                }
            }
        }
        if unique_files.is_empty() {
            return None;
        }
        let file_word = if unique_files.len() == 1 {
            "file"
        } else {
            "files"
        };
        let summary = format!(
            "Collision radar: {} {} touched across {} worktrees",
            unique_files.len(),
            file_word,
            affected_worktrees
        );
        Some((summary, unique_files.into_iter().collect()))
    }

    fn git_worktrees_section(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let refresh_btn = widgets::chip_button("git-worktrees-refresh-btn")
            .rounded_full()
            .px_2p5()
            .child(Icon::new(IconName::Redo).xsmall())
            .child("Refresh")
            .on_click(cx.listener(|this, _, _, cx| {
                this.refresh_git_worktrees(cx);
            }));

        let toolbar = h_flex()
            .w_full()
            .justify_end()
            .items_center()
            .pb_2()
            .child(refresh_btn);

        let rows: gpui::AnyElement = match &self.git_worktrees {
            None => Self::muted("Loading worktrees...").into_any_element(),
            Some(worktrees) if worktrees.is_empty() => {
                widgets::empty_state(None, "No Worktrees", "No active git worktrees found.")
                    .into_any_element()
            }
            Some(worktrees) => {
                let mono_font = cx.theme().mono_font_family.clone();
                let mut list = v_flex().w_full().gap_1();

                if let Some((banner_summary, colliding_paths)) =
                    Self::format_worktree_collision_banner(worktrees)
                {
                    let mut banner = v_flex()
                        .id("worktree-collision-banner")
                        .w_full()
                        .min_w_0()
                        .overflow_hidden()
                        .gap_1()
                        .px_2p5()
                        .py_1p5()
                        .mb_1()
                        .rounded_md()
                        .bg(theme::warning().opacity(0.12))
                        .border_1()
                        .border_color(theme::warning().opacity(0.45))
                        .child(
                            h_flex()
                                .items_center()
                                .gap_1p5()
                                .text_xs()
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .text_color(theme::warning())
                                .child(
                                    Icon::new(IconName::TriangleAlert)
                                        .xsmall()
                                        .text_color(theme::warning()),
                                )
                                .child(banner_summary),
                        );
                    let preview_limit = 4usize;
                    for path in colliding_paths.iter().take(preview_limit) {
                        banner = banner.child(
                            div()
                                .w_full()
                                .min_w_0()
                                .truncate()
                                .text_xs()
                                .font_family(mono_font.clone())
                                .text_color(theme::text_secondary())
                                .child(format!("• {path}")),
                        );
                    }
                    if colliding_paths.len() > preview_limit {
                        banner = banner.child(
                            div()
                                .text_xs()
                                .text_color(theme::text_muted())
                                .child(format!(
                                    "+{} more overlapping file(s)",
                                    colliding_paths.len() - preview_limit
                                )),
                        );
                    }
                    list = list.child(banner);
                }

                for (ix, wt) in worktrees.iter().enumerate() {
                    // Colour the commit token by the branch's merged status; a
                    // detached HEAD has no branch to be merged, so it stays neutral.
                    let color = Self::branch_status_color(self.branch_merged(wt.branch.as_deref()));
                    let branch_label =
                        wt.branch.clone().unwrap_or_else(|| "detached".to_string());
                    // Parity with a branch row: a worktree row selects its branch and
                    // opens the same diff panel. A detached worktree has no branch, so
                    // it keeps none of the affordances rather than becoming a dead click.
                    let selects = Self::worktree_selects_branch(wt);
                    let is_selected =
                        selects.is_some() && self.git_selected_branch == selects;
                    let is_cursor = self.git_cursor_worktree == Some(ix);
                    let collision_badge = Self::format_worktree_collision_badge(&wt.colliding_files);
                    let wt_payloads = Self::worktree_context_payloads(wt);
                    let has_wt_menu = wt_payloads.path.is_some() || wt_payloads.branch.is_some();
                    let wt_view = cx.entity().clone();
                    let mut card = v_flex()
                        .id(("worktree-row", ix))
                        .w_full()
                        .min_w_0()
                        .gap_1()
                        .py_1()
                        .px_2()
                        .rounded_md()
                        .border_1()
                        .border_color(gpui::transparent_black())
                        .when_some(selects, |d, name| {
                            d.cursor_pointer()
                                .hover(|s| s.bg(theme::bg_surface_raised()))
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    window.focus(&this.git_focus, cx);
                                    this.git_cursor_worktree = Some(ix);
                                    this.select_branch(name.clone(), cx);
                                    cx.notify();
                                }))
                        })
                        .when(is_cursor, |d| {
                            d.bg(theme::bg_surface_raised())
                                .border_color(theme::accent())
                        })
                        .when(is_selected && !is_cursor, |d| d.bg(theme::bg_surface_raised()))
                        .child(
                            h_flex()
                                .w_full()
                                .min_w_0()
                                .gap_2()
                                .justify_between()
                                .items_center()
                                .child(Self::commit_token(&wt.head, color, &mono_font))
                                .when_some(collision_badge, |row, badge| {
                                    row.child(
                                        h_flex()
                                            .flex_shrink_0()
                                            .items_center()
                                            .gap_1()
                                            .px_1p5()
                                            .py_0p5()
                                            .rounded_sm()
                                            .bg(theme::warning().opacity(0.15))
                                            .border_1()
                                            .border_color(theme::warning().opacity(0.45))
                                            .text_xs()
                                            .font_weight(gpui::FontWeight::SEMIBOLD)
                                            .text_color(theme::warning())
                                            .child(
                                                Icon::new(IconName::TriangleAlert)
                                                    .xsmall()
                                                    .text_color(theme::warning()),
                                            )
                                            .child(badge),
                                    )
                                })
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .truncate()
                                        .text_right()
                                        .text_color(theme::text_muted())
                                        .child(branch_label),
                                ),
                        )
                        .child(
                            div()
                                .w_full()
                                .min_w_0()
                                .truncate()
                                .text_xs()
                                .font_family(mono_font.clone())
                                .text_color(theme::text_muted())
                                .child(wt.path.clone()),
                        );

                    if !wt.colliding_files.is_empty() {
                        let row_preview_limit = 3usize;
                        let mut detail_box = v_flex()
                            .w_full()
                            .min_w_0()
                            .overflow_hidden()
                            .gap_0p5()
                            .pt_0p5();
                        for c in wt.colliding_files.iter().take(row_preview_limit) {
                            detail_box = detail_box.child(
                                div()
                                    .w_full()
                                    .min_w_0()
                                    .truncate()
                                    .text_xs()
                                    .font_family(mono_font.clone())
                                    .text_color(theme::warning())
                                    .child(Self::format_worktree_collision_detail(c)),
                            );
                        }
                        if wt.colliding_files.len() > row_preview_limit {
                            detail_box = detail_box.child(
                                div()
                                    .text_xs()
                                    .text_color(theme::text_muted())
                                    .child(format!(
                                        "+{} more",
                                        wt.colliding_files.len() - row_preview_limit
                                    )),
                            );
                        }
                        card = card.child(detail_box);
                    }
                    let card_el: gpui::AnyElement = if has_wt_menu {
                        let payloads = wt_payloads.clone();
                        let view = wt_view.clone();
                        card.context_menu(move |mut menu, _, _| {
                            if let Some(path) = payloads.path.clone() {
                                let view_p = view.clone();
                                menu = menu.item(PopupMenuItem::new("Copy Worktree Path").on_click(
                                    move |_, window, cx| {
                                        view_p.update(cx, |this, cx| {
                                            this.handle_context_menu_action(
                                                ContextMenuAction::CopyText(path.clone()),
                                                cx,
                                            );
                                        });
                                        window.refresh();
                                    },
                                ));
                            }
                            if let Some(branch) = payloads.branch.clone() {
                                let view_b = view.clone();
                                menu = menu.item(PopupMenuItem::new("Copy Branch Name").on_click(
                                    move |_, window, cx| {
                                        view_b.update(cx, |this, cx| {
                                            this.handle_context_menu_action(
                                                ContextMenuAction::CopyText(branch.clone()),
                                                cx,
                                            );
                                        });
                                        window.refresh();
                                    },
                                ));
                            }
                            if let Some(folder) = payloads.open_folder_path.clone() {
                                let view_o = view.clone();
                                menu = menu.item(PopupMenuItem::new("Open in File Manager").on_click(
                                    move |_, window, cx| {
                                        view_o.update(cx, |this, cx| {
                                            this.handle_context_menu_action(
                                                ContextMenuAction::OpenInFolder(folder.clone()),
                                                cx,
                                            );
                                        });
                                        window.refresh();
                                    },
                                ));
                            }
                            menu
                        })
                        .into_any_element()
                    } else {
                        card.into_any_element()
                    };
                    // The diff panel goes UNDER the row that was clicked, not after the
                    // whole list — the same accordion the branch rows use, and the same
                    // reason (a panel below 100 rows reads as a dead click).
                    let mut entry = v_flex().w_full().child(card_el);
                    if let (true, Some(name)) = (is_selected, wt.branch.as_deref()) {
                        entry = entry.child(self.branch_diff_panel(name, cx));
                    }
                    list = list.child(entry);
                }
                list.into_any_element()
            }
        };

        v_flex().w_full().gap_1().child(toolbar).child(rows)
    }

    /// Whether a branch (by name) has landed in `main` — looked up in the already-loaded
    /// branch list. `None` when the branch is unknown or absent (e.g. a detached HEAD).
    pub(super) fn branch_merged(&self, branch: Option<&str>) -> Option<bool> {
        let name = branch?;
        self.git_branches
            .as_deref()
            .unwrap_or(&[])
            .iter()
            .chain(self.git_remote_branches.as_deref().unwrap_or(&[]).iter())
            .find(|b| b.name == name)
            .map(|b| b.merged)
    }

    // ── Graph ────────────────────────────────────────────────────────────────────

    /// Match a commit `GraphRow` against a trimmed case-insensitive query across
    /// `hash`, `full_hash`, `subject`, `author`, and `decorations`. Connector-only
    /// rows (`hash.is_none()`) return `false`.
    pub(super) fn graph_row_matches_query(row: &crate::vcs::GraphRow, query: &str) -> bool {
        if row.hash.is_none() {
            return false;
        }
        let needle = query.trim().to_lowercase();
        if needle.is_empty() {
            return true;
        }
        row.hash
            .as_deref()
            .is_some_and(|h| h.to_lowercase().contains(&needle))
            || row
                .full_hash
                .as_deref()
                .is_some_and(|h| h.to_lowercase().contains(&needle))
            || row.subject.to_lowercase().contains(&needle)
            || row
                .author
                .as_deref()
                .is_some_and(|a| a.to_lowercase().contains(&needle))
            || row
                .decorations
                .iter()
                .any(|d| d.name.to_lowercase().contains(&needle))
    }

    /// Parse and filter raw `git log --graph` output into rendered rows.
    /// When `query` is empty, connector runs are collapsed cleanly; when `query`
    /// is non-empty, connector-only rows are dropped so orphaned connectors never
    /// clutter search results.
    pub(super) fn build_graph_rows(
        graph: &str,
        show_snapshots: bool,
        query: &str,
    ) -> Vec<crate::vcs::GraphRow> {
        if graph.trim().is_empty() {
            return Vec::new();
        }
        let has_query = !query.trim().is_empty();
        let kept: Vec<crate::vcs::GraphRow> = crate::vcs::parse_graph(graph)
            .into_iter()
            .filter(|r| show_snapshots || !Self::is_swarm_snapshot(r))
            .filter(|r| !has_query || Self::graph_row_matches_query(r, query))
            .collect();
        if has_query {
            kept
        } else {
            Self::collapse_connectors(kept)
        }
    }

    /// Recompute the Graph subtab's rows from the raw `git log --graph` string: parse,
    /// drop swarm snapshots unless the toggle is on, filter by the active search query,
    /// collapse orphaned connector runs when unfiltered, and size the rail gutter.
    ///
    /// Derived state on purpose. GPUI re-renders the whole window on every hover
    /// transition, and doing this work *in* the render was what made the tab lag: an
    /// uncapped `git log` re-parsed per mouse-move. Call this wherever an input changes
    /// — the graph string, snapshot toggle, or search query — and never from a render path.
    pub(in crate::app) fn rebuild_graph_rows(&mut self) {
        let show_snapshots = self.git_show_snapshots;
        let query = self.git_graph_filter_query.as_str();
        let rows = match self.git_log_graph.as_deref() {
            Some(graph) => Self::build_graph_rows(graph, show_snapshots, query),
            None => Vec::new(),
        };
        self.git_graph_max_lanes = rows
            .iter()
            .flat_map(|r| r.lanes.iter().map(|l| l.from_col.max(l.to_col)))
            .max()
            .map_or(1, |m| m + 1);
        self.git_graph_rows = rows;
        if self
            .git_cursor_graph
            .is_some_and(|ix| ix >= self.git_graph_rows.len())
        {
            self.git_cursor_graph = None;
        }
        // Every cached item height belongs to the old row set.
        self.git_graph_list.reset(self.git_graph_rows.len());
    }

    /// A `hadron`-authored `before <seat>` commit — the daemon's own pre-turn snapshot.
    /// Roughly 60% of this repo's history, and never what a human came to the graph for.
    pub(super) fn is_swarm_snapshot(row: &crate::vcs::GraphRow) -> bool {
        row.author.as_deref() == Some("hadron") && row.subject.starts_with("before ")
    }

    fn git_graph_section(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let show_snapshots = self.git_show_snapshots;
        let trimmed_query = self.git_graph_filter_query.trim().to_string();
        let has_query = !trimmed_query.is_empty();
        let commit_count = self
            .git_graph_rows
            .iter()
            .filter(|r| r.hash.is_some())
            .count();

        let header = h_flex()
            .w_full()
            .min_w_0()
            .flex_wrap()
            .justify_between()
            .items_center()
            .gap_2()
            .child(
                div()
                    .text_xs()
                    .text_color(theme::text_muted())
                    .child(if has_query {
                        let noun = if commit_count == 1 { "commit" } else { "commits" };
                        format!("{commit_count} matching {noun}")
                    } else {
                        let noun = if commit_count == 1 { "commit" } else { "commits" };
                        format!("{commit_count} {noun}")
                    }),
            )
            .child(
                widgets::filter_pill("snapshot-toggle", show_snapshots)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.git_show_snapshots = !this.git_show_snapshots;
                        this.git_cursor_graph = None;
                        this.rebuild_graph_rows();
                        cx.notify();
                    }))
                    .child(
                        h_flex()
                            .items_center()
                            .gap_1()
                            .when(show_snapshots, |d| d.child(Icon::new(IconName::Check).xsmall()))
                            .child("Swarm snapshots"),
                    ),
            );

        let search_bar = h_flex()
            .w_full()
            .min_w_0()
            .items_center()
            .gap_1p5()
            .pb_1()
            // Prevent clicks inside the filter input from bubbling up to `git-tab-panel`
            // and stealing focus back to `this.git_focus`.
            .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                Icon::new(IconName::Search)
                    .xsmall()
                    .text_color(theme::text_muted()),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(Input::new(&self.git_graph_filter_input).xsmall().w_full()),
            )
            .when(has_query, |row| {
                row.child(
                    widgets::chip_button("git-graph-filter-clear")
                        .px_1p5()
                        .py_0p5()
                        .tooltip(|window, cx| {
                            Tooltip::new("Clear commit filter").build(window, cx)
                        })
                        .child(Icon::new(IconName::Close).xsmall())
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.git_graph_filter_input
                                .update(cx, |s, cx| s.set_value("", window, cx));
                            this.git_graph_filter_query.clear();
                            this.git_cursor_graph = None;
                            this.rebuild_graph_rows();
                            cx.notify();
                        })),
                )
            });

        // Rows come from `git_graph_rows` (rebuilt on load, snapshot toggle, and search),
        // never re-parsed here: this function runs on every hover transition.
        let body: gpui::AnyElement = if self.git_log_graph.is_none() {
            Self::muted("Failed to load commit graph.").into_any_element()
        } else if self.git_graph_rows.is_empty() {
            if has_query {
                widgets::empty_state(
                    Some(IconName::Search),
                    "No matching commits.",
                    format!("No commits match \"{trimmed_query}\"."),
                )
                .into_any_element()
            } else {
                Self::muted("No commits.").into_any_element()
            }
        } else {
            let weak_view = cx.entity().downgrade();
            div()
                .flex_1()
                .min_h_0()
                .child(
                    gpui::list(self.git_graph_list.clone(), move |ix, _window, cx| {
                        match weak_view.upgrade() {
                            Some(view) => view.update(cx, |this, cx| this.graph_row(ix, cx)),
                            None => div().into_any_element(),
                        }
                    })
                    .size_full(),
                )
                .into_any_element()
        };

        v_flex()
            .size_full()
            .gap_1()
            .text_sm()
            .child(header.flex_none())
            .child(search_bar.flex_none())
            .child(body)
    }

    /// One row of the commit graph, built on demand by the virtual list — so only the
    /// rows on screen (plus overdraw) ever construct elements or paint a lane canvas.
    fn graph_row(&self, ix: usize, cx: &mut Context<Self>) -> gpui::AnyElement {
        let Some(row) = self.git_graph_rows.get(ix) else {
            return div().into_any_element();
        };
        let max_lanes = self.git_graph_max_lanes;
        let row_h = if row.hash.is_none() { 12.0 } else { 24.0 };

        let mut line = h_flex()
            .id(("graph-row", ix))
            .w_full()
            .gap_2()
            .items_center()
            .h(px(row_h))
            .px_1()
            .rounded_md()
            .overflow_hidden()
            .border_1()
            .border_color(gpui::transparent_black())
            .child(Self::render_rail_canvas(row, max_lanes, row_h));

        let Some(hash) = &row.hash else {
            return line.into_any_element();
        };

        let full_hash = row.full_hash.clone().unwrap_or_else(|| hash.clone());
        let is_selected = self.git_selected_commit.as_deref() == Some(full_hash.as_str());

        let lane = row.node_col.unwrap_or(0);
        let lane_color = lane_color_rgb(lane, theme::is_dark());
        line = line.child(
            div()
                .flex_none()
                .font_family(cx.theme().mono_font_family.clone())
                .text_color(gpui::rgb(lane_color))
                .child(hash.clone()),
        );

        // Cap displayed ref pills to max 2 + overflow count chip
        let refs = Self::distinct_refs(&row.decorations);
        let (display_decos, overflow_count) = if refs.len() > 2 {
            (&refs[..2], refs.len() - 2)
        } else {
            (&refs[..], 0)
        };
        for dec in display_decos {
            line = line.child(Self::ref_pill(dec));
        }
        if overflow_count > 0 {
            let overflow_decos: Vec<crate::vcs::RefDecoration> = refs[2..].to_vec();
            let elem_id = SharedString::from(format!("overflow-tags-{}", row.hash.as_deref().unwrap_or("")));
            line = line.child(
                div()
                    .id(elem_id)
                    .flex_none()
                    .px_1p5()
                    .py_0p5()
                    .rounded_md()
                    .text_xs()
                    .bg(theme::text_muted().opacity(0.14))
                    .text_color(theme::text_muted())
                    .tooltip(move |window, cx| {
                        let decos = overflow_decos.clone();
                        Tooltip::element(move |_window, _cx| {
                            let mut col = v_flex().gap_1().py_0p5();
                            for dec in &decos {
                                col = col.child(Self::ref_badge(dec, true));
                            }
                            col
                        })
                        .build(window, cx)
                    })
                    .child(format!("+{}", overflow_count)),
            );
        }

        line = line.child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_color(theme::text())
                .child(row.subject.clone()),
        );
        if let Some(author) = &row.author {
            line = line.child(
                div()
                    .flex_none()
                    .text_xs()
                    .text_color(theme::text_muted())
                    .child(author.clone()),
            );
        }
        if let Some(date) = &row.relative_date {
            line = line.child(
                div()
                    .flex_none()
                    .text_xs()
                    .text_color(theme::text_muted())
                    .child(date.clone()),
            );
        }

        let is_cursor = self.git_cursor_graph == Some(ix);
        let click_hash = full_hash.clone();
        let payloads = Self::commit_context_payloads(row);
        let view = cx.entity().clone();
        line = line
            .cursor_pointer()
            .hover(|s| s.bg(theme::border()))
            .when(is_cursor, |d| {
                d.bg(theme::border())
                    .border_color(theme::accent())
            })
            .when(is_selected && !is_cursor, |d| d.bg(theme::border()))
            .on_click(cx.listener(move |this, _, window, cx| {
                window.focus(&this.git_focus, cx);
                this.git_cursor_graph = Some(ix);
                this.select_commit(click_hash.clone(), cx);
                cx.notify();
            }));

        let line_el: gpui::AnyElement = if let Some(p) = payloads {
            line.context_menu(move |mut menu, _, _| {
                let full = p.full_hash.clone();
                let view_full = view.clone();
                menu = menu.item(PopupMenuItem::new("Copy Hash").on_click(
                    move |_, window, cx| {
                        view_full.update(cx, |this, cx| {
                            this.handle_context_menu_action(
                                ContextMenuAction::CopyText(full.clone()),
                                cx,
                            );
                        });
                        window.refresh();
                    },
                ));

                let short = p.short_hash.clone();
                let view_short = view.clone();
                menu = menu.item(PopupMenuItem::new("Copy Short Hash").on_click(
                    move |_, window, cx| {
                        view_short.update(cx, |this, cx| {
                            this.handle_context_menu_action(
                                ContextMenuAction::CopyText(short.clone()),
                                cx,
                            );
                        });
                        window.refresh();
                    },
                ));

                if !p.subject.is_empty() {
                    let subj = p.subject.clone();
                    let view_subj = view.clone();
                    menu = menu.item(PopupMenuItem::new("Copy Commit Subject").on_click(
                        move |_, window, cx| {
                            view_subj.update(cx, |this, cx| {
                                this.handle_context_menu_action(
                                    ContextMenuAction::CopyText(subj.clone()),
                                    cx,
                                );
                            });
                            window.refresh();
                        },
                    ));
                }

                let summary = p.summary.clone();
                let view_sum = view.clone();
                menu = menu.item(PopupMenuItem::new("Copy Commit Summary").on_click(
                    move |_, window, cx| {
                        view_sum.update(cx, |this, cx| {
                            this.handle_context_menu_action(
                                ContextMenuAction::CopyText(summary.clone()),
                                cx,
                            );
                        });
                        window.refresh();
                    },
                ));

                let inspect_hash = p.full_hash.clone();
                let view_inspect = view.clone();
                menu.item(PopupMenuItem::new("Inspect Commit").on_click(
                    move |_, window, cx| {
                        view_inspect.update(cx, |this, cx| {
                            this.git_cursor_graph = Some(ix);
                            if this.git_selected_commit.as_deref()
                                != Some(inspect_hash.as_str())
                            {
                                this.select_commit(inspect_hash.clone(), cx);
                            }
                            cx.notify();
                        });
                        window.refresh();
                    },
                ))
            })
            .into_any_element()
        } else {
            line.into_any_element()
        };

        let mut entry = v_flex().w_full().child(line_el);
        if is_selected {
            let continuation_rail = Self::render_rail_continuation_canvas(row, max_lanes);
            let expanded_panel = h_flex()
                .w_full()
                .px_1()
                .border_1()
                .border_color(gpui::transparent_black())
                .child(continuation_rail)
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(self.commit_diff_panel(&full_hash, cx)),
                );
            entry = entry.child(expanded_panel);
        }
        entry.into_any_element()
    }

    /// Render vertical continuation lanes for an expanded commit row's diff panel
    /// so the commit graph line continues uninterrupted alongside the indented changes panel.
    fn render_rail_continuation_canvas(
        row: &crate::vcs::GraphRow,
        max_lanes: usize,
    ) -> impl IntoElement {
        let gutter_w = (max_lanes.max(1) as f32) * LANE_W;
        let is_dark = theme::is_dark();
        let mut active_cols = Vec::new();
        for lane in &row.lanes {
            if !active_cols.contains(&lane.to_col) {
                active_cols.push(lane.to_col);
            }
        }

        div()
            .w(px(gutter_w))
            .h_full()
            .flex_none()
            .child(
                gpui::canvas(
                    move |bounds, _, _| bounds,
                    move |bounds, _, window, _cx| {
                        let h = bounds.size.height;
                        for &col in &active_cols {
                            let x = bounds.origin.x + px((col as f32) * LANE_W + LANE_W / 2.0);
                            let y1 = bounds.origin.y;
                            let _y2 = bounds.origin.y + h;
                            let color = gpui::rgb(lane_color_rgb(col, is_dark));

                            let line_w = px(2.0);
                            let line_bounds = gpui::Bounds {
                                origin: gpui::point(x - line_w / 2.0, y1),
                                size: gpui::size(line_w, h),
                            };
                            window.paint_quad(gpui::fill(line_bounds, color));
                        }
                    },
                )
                .size_full(),
            )
    }

    /// Render graph lanes and commit dot on a GPUI canvas.
    fn render_rail_canvas(row: &crate::vcs::GraphRow, max_lanes: usize, row_h: f32) -> impl IntoElement {
        let lanes = row.lanes.clone();
        let node_col = row.node_col;
        let gutter_w = (max_lanes.max(1) as f32) * LANE_W;
        let is_dark = theme::is_dark();

        div()
            .w(px(gutter_w))
            .h(px(row_h))
            .flex_none()
            .child(
                gpui::canvas(
                    move |bounds, _, _| bounds,
                    move |bounds, _, window, _cx| {
                    let h = bounds.size.height;
                    for lane in &lanes {
                        let x1 = bounds.origin.x + px((lane.from_col as f32) * LANE_W + LANE_W / 2.0);
                        let y1 = bounds.origin.y;
                        let x2 = bounds.origin.x + px((lane.to_col as f32) * LANE_W + LANE_W / 2.0);
                        let y2 = bounds.origin.y + h;
                        let color = gpui::rgb(lane_color_rgb(Self::lane_color_index(lane), is_dark));

                        if lane.from_col == lane.to_col {
                            let line_w = px(2.0);
                            let line_bounds = gpui::Bounds {
                                origin: gpui::point(x1 - line_w / 2.0, y1),
                                size: gpui::size(line_w, h),
                            };
                            window.paint_quad(gpui::fill(line_bounds, color));
                        } else {
                            let mut builder = gpui::PathBuilder::stroke(px(2.0));
                            builder.move_to(gpui::point(x1, y1));
                            let mid_y = y1 + (y2 - y1) / 2.0;
                            builder.cubic_bezier_to(
                                gpui::point(x2, y2),
                                gpui::point(x1, mid_y),
                                gpui::point(x2, mid_y),
                            );
                            if let Ok(path) = builder.build() {
                                window.paint_path(path, color);
                            }
                        }
                    }

                    if let Some(col) = node_col {
                        let nx = bounds.origin.x + px((col as f32) * LANE_W + LANE_W / 2.0);
                        let ny = bounds.origin.y + h / 2.0;
                        let node_color = gpui::rgb(lane_color_rgb(col, is_dark));

                        // Outer ring (background field color)
                        let ring_r = px(5.5);
                        let ring_bounds = gpui::Bounds {
                            origin: gpui::point(nx - ring_r, ny - ring_r),
                            size: gpui::size(ring_r * 2.0, ring_r * 2.0),
                        };
                        window.paint_quad(gpui::fill(ring_bounds, theme::field_base()).corner_radii(ring_r));

                        // Inner filled node dot
                        let dot_r = px(4.0);
                        let dot_bounds = gpui::Bounds {
                            origin: gpui::point(nx - dot_r, ny - dot_r),
                            size: gpui::size(dot_r * 2.0, dot_r * 2.0),
                        };
                        window.paint_quad(gpui::fill(dot_bounds, node_color).corner_radii(dot_r));
                    }
                    },
                )
                // A `canvas` styles itself: its default size is `auto`, which resolves to
                // ZERO height inside this fixed-height parent (measured: `32px × 0px`).
                // Every vertical lane quad then had height 0 and vanished, every diagonal
                // flattened to a horizontal dash, and each node dot centred on the row's
                // top edge and got clipped to a semicircle — the "graph is still dashes"
                // regression. The canvas must carry the row's size itself.
                .w(px(gutter_w))
                .h(px(row_h)),
            )
    }

    /// Determine the color lane index for a lane segment.
    /// For vertical lines (from_col == to_col), uses from_col.
    /// For diagonal connectors (merges or branch creation), uses max(from_col, to_col)
    /// so that a branch connecting to/from main (col 0) is colored with the subbranch's color
    /// (e.g. blue for col 1) rather than main's color (green for col 0).
    pub(super) fn lane_color_index(lane: &crate::vcs::LaneSeg) -> usize {
        lane.from_col.max(lane.to_col)
    }

    /// Collapse each run of consecutive connector rows into a single strip carrying the
    /// union of the run's lane segments. Hiding the swarm-snapshot commits leaves their
    /// connector rows behind, so a merge drew the same `|/` hook once per orphaned row —
    /// a ladder of repeated curves separated by blank strips. One strip per run draws one
    /// curve per merge. Approximate by construction: a lane that travels several columns
    /// across several rows is flattened into one row's worth of segments.
    fn collapse_connectors(rows: Vec<crate::vcs::GraphRow>) -> Vec<crate::vcs::GraphRow> {
        let mut out: Vec<crate::vcs::GraphRow> = Vec::with_capacity(rows.len());
        let mut pending: Option<crate::vcs::GraphRow> = None;
        for row in rows {
            if row.hash.is_none() {
                match &mut pending {
                    Some(acc) => {
                        for seg in row.lanes {
                            if !acc.lanes.contains(&seg) {
                                acc.lanes.push(seg);
                            }
                        }
                    }
                    None => pending = Some(row),
                }
            } else {
                out.extend(pending.take());
                out.push(row);
            }
        }
        out.extend(pending);
        out
    }

    /// The ref pills to render for one commit, deduplicated by the *elided* label.
    /// Eliding `quark/<seat>/<ulid>` down to `<seat>` makes two different branches of
    /// the same seat render as the same chip, so a commit carrying two `acp-claude-2`
    /// branches showed `acp-claude-2  acp-claude-2`. Keep the first of each label (git
    /// lists HEAD and local branches first) so the `+N` chip counts only what is hidden.
    fn distinct_refs(decos: &[crate::vcs::RefDecoration]) -> Vec<crate::vcs::RefDecoration> {
        let mut seen = std::collections::HashSet::new();
        decos
            .iter()
            .filter(|d| seen.insert(Self::elide_ref_name(&d.name)))
            .cloned()
            .collect()
    }

    /// Elide long branch names like `quark/cli-agy/01KY8CNJT01HHWB...` -> `cli-agy`.
    /// Non-quark refs (e.g. `origin/main`, `origin/HEAD`, `main`) are preserved as-is.
    fn elide_ref_name(name: &str) -> String {
        if let Some(clean) = name.strip_prefix("quark/") {
            if let Some((seat, _ulid)) = clean.split_once('/') {
                return seat.to_string();
            }
        }
        name.to_string()
    }

    /// A styled ref badge element with decoration kind styling (HEAD, Local, Remote, Tag).
    fn ref_badge(dec: &crate::vcs::RefDecoration, full_name: bool) -> gpui::Div {
        let (bg, text_color) = match dec.kind {
            crate::vcs::RefKind::Head => (theme::success().opacity(0.14), theme::success()),
            crate::vcs::RefKind::LocalBranch => (theme::accent().opacity(0.14), theme::accent()),
            crate::vcs::RefKind::RemoteBranch => (theme::info().opacity(0.14), theme::info()),
            crate::vcs::RefKind::Tag => (theme::warning().opacity(0.14), theme::warning()),
        };

        let name = if full_name {
            dec.name.clone()
        } else {
            Self::elide_ref_name(&dec.name)
        };

        let label_element = if dec.kind == crate::vcs::RefKind::Head {
            h_flex()
                .gap_1()
                .items_center()
                .child(div().child("●"))
                .child(div().child(name))
        } else {
            h_flex().items_center().child(name)
        };

        div()
            .flex_none()
            .px_1p5()
            .py_0p5()
            .rounded_md()
            .text_xs()
            .bg(bg)
            .text_color(text_color)
            .child(label_element)
    }

    /// A styled ref pill badge depending on decoration kind (HEAD, Local, Remote, Tag).
    fn ref_pill(dec: &crate::vcs::RefDecoration) -> impl IntoElement {
        let full_name = dec.name.clone();
        Self::ref_badge(dec, false)
            .id(SharedString::from(format!("ref-pill-{}", dec.name)))
            .max_w(px(DECO_CHIP_MAX_W))
            .truncate()
            .tooltip(move |window, cx| Tooltip::new(full_name.clone()).build(window, cx))
    }

    // ── Shared collapsible file-diff list (Changes + branch panel, SSOT) ──────────

    fn diff_open_ixs_mut(&mut self, panel: DiffPanel) -> &mut std::collections::HashSet<usize> {
        match panel {
            DiffPanel::Changes => &mut self.changes_open_ixs,
            DiffPanel::Branch => &mut self.git_branch_open_ixs,
            DiffPanel::Commit => &mut self.git_commit_open_ixs,
        }
    }

    pub(super) fn set_all_diff_files_open(
        &mut self,
        panel: DiffPanel,
        file_count: usize,
        expand: bool,
        cx: &mut Context<Self>,
    ) {
        let set = self.diff_open_ixs_mut(panel);
        apply_diff_expand_collapse(set, file_count, expand);
        // Commit diffs sit inside the Graph virtual list; invalidate the selected
        // commit row so expanding or collapsing all files updates its measured height.
        if panel == DiffPanel::Commit {
            if let Some(hash) = self.git_selected_commit.clone() {
                self.invalidate_graph_row(&hash);
            }
        }
        cx.notify();
    }

    /// Format an in-memory `FileDiff` into a unified diff patch (`git apply`-compatible).
    pub(super) fn format_file_diff_patch(file: &crate::vcs::FileDiff) -> String {
        let path = file.path.trim();
        let display_path = if path.is_empty() { "unknown" } else { path };
        let mut out = String::new();
        out.push_str(&format!("diff --git a/{display_path} b/{display_path}\n"));
        out.push_str(&format!("--- a/{display_path}\n"));
        out.push_str(&format!("+++ b/{display_path}\n"));
        for hunk in &file.hunks {
            out.push_str(&hunk.header);
            out.push('\n');
            for line in &hunk.lines {
                match line {
                    crate::vcs::DiffLine::Context(text) => {
                        out.push(' ');
                        out.push_str(text);
                        out.push('\n');
                    }
                    crate::vcs::DiffLine::Added(text) => {
                        out.push('+');
                        out.push_str(text);
                        out.push('\n');
                    }
                    crate::vcs::DiffLine::Removed(text) => {
                        out.push('-');
                        out.push_str(text);
                        out.push('\n');
                    }
                }
            }
        }
        out
    }

    /// Returns original `diffs` indices whose file path matches `query` (trimmed,
    /// case-insensitive). Preserving original indices keeps per-panel open-row sets
    /// (`changes_open_ixs`, `git_branch_open_ixs`, `git_commit_open_ixs`) aligned.
    pub(super) fn filter_diff_indices(diffs: &[crate::vcs::FileDiff], query: &str) -> Vec<usize> {
        let q = query.trim().to_lowercase();
        if q.is_empty() {
            return (0..diffs.len()).collect();
        }
        diffs
            .iter()
            .enumerate()
            .filter(|(_, file)| file.path.to_lowercase().contains(&q))
            .map(|(ix, _)| ix)
            .collect()
    }

    pub(super) fn set_git_diff_mode(&mut self, mode: DiffMode, cx: &mut Context<Self>) {
        if self.git_diff_mode == mode {
            return;
        }
        self.git_diff_mode = mode;
        for (_, state) in self.git_diff_states.borrow().values() {
            state.update(cx, |s, cx| s.set_mode(mode, cx));
        }
        cx.notify();
    }

    fn diff_mode_toggle(&self, prefix: &str, cx: &mut Context<Self>) -> impl IntoElement {
        let mode = self.git_diff_mode;
        widgets::capsule_tab_bar(SharedString::from(format!("{prefix}-diff-mode-toggle")))
            .p_0p5()
            .child(
                widgets::capsule_tab_pill(
                    SharedString::from(format!("{prefix}-diff-mode-unified")),
                    mode == DiffMode::Unified,
                )
                .px_2()
                .py_0p5()
                .text_xs()
                .child("Unified")
                .on_click(cx.listener(|this, _, _, cx| {
                    this.set_git_diff_mode(DiffMode::Unified, cx);
                })),
            )
            .child(
                widgets::capsule_tab_pill(
                    SharedString::from(format!("{prefix}-diff-mode-split")),
                    mode == DiffMode::Split,
                )
                .px_2()
                .py_0p5()
                .text_xs()
                .child("Split")
                .on_click(cx.listener(|this, _, _, cx| {
                    this.set_git_diff_mode(DiffMode::Split, cx);
                })),
            )
    }

    fn native_diff_state_for_file(
        &self,
        panel: DiffPanel,
        ix: usize,
        file: &crate::vcs::FileDiff,
        cx: &mut Context<Self>,
    ) -> Result<Entity<DiffState>, String> {
        if file.hunks.is_empty() {
            return Err("No textual hunks (binary or metadata-only change).".to_string());
        }
        let patch = Self::format_file_diff_patch(file);
        let patch_hash = hash_diff_patch(&patch);
        let key = (panel.id_u8(), ix);
        let mode = self.git_diff_mode;

        if let Some((cached_hash, cached_state)) = self.git_diff_states.borrow().get(&key) {
            if *cached_hash == patch_hash && cached_state.read(cx).mode() == mode {
                return Ok(cached_state.clone());
            }
        }

        // `Diff` resolves tree-sitter captures dynamically against `cx.theme().highlight_theme`
        // (synced to `widgets::github_syntax_theme()` in `apply_theme_and_typography`).
        let diff_files = parse_file_diff_for_native_viewer(file)?;
        let state = cx.new(|cx| {
            DiffState::new(diff_files, cx)
                .with_mode(mode)
                .with_inline_unit(Some(DiffInlineUnit::Word))
        });
        self.git_diff_states
            .borrow_mut()
            .insert(key, (patch_hash, state.clone()));
        Ok(state)
    }

    fn render_fallback_file_diff(
        file: &crate::vcs::FileDiff,
        reason: &str,
        cx: &App,
    ) -> gpui::AnyElement {
        if file.hunks.is_empty() {
            return div()
                .w_full()
                .px_3()
                .py_2()
                .my_1()
                .rounded_md()
                .bg(theme::bg_surface())
                .border_1()
                .border_color(theme::hairline_border())
                .text_xs()
                .text_color(theme::text_muted())
                .child(reason.to_string())
                .into_any_element();
        }

        let hunk_numbers: Vec<Vec<(Option<usize>, Option<usize>)>> = file
            .hunks
            .iter()
            .map(|hunk| compute_hunk_line_numbers(&hunk.header, &hunk.lines))
            .collect();
        let max_ln = hunk_numbers
            .iter()
            .flat_map(|rows| rows.iter())
            .flat_map(|(old_n, new_n)| [old_n, new_n])
            .flatten()
            .copied()
            .max()
            .unwrap_or(0);
        let digits = max_ln.max(1).to_string().len().max(3);
        let gutter_col_w = px((digits as f32) * 7.5 + 10.0);

        let mut lines = v_flex()
            .w_full()
            .text_sm()
            .pt_1()
            .pb_2()
            .font_family(cx.theme().mono_font_family.clone());
        for (hunk, line_nums) in file.hunks.iter().zip(hunk_numbers.iter()) {
            lines = lines.child(
                div()
                    .w_full()
                    .px_2()
                    .py_1()
                    .my_1()
                    .rounded_sm()
                    .bg(theme::bg_surface())
                    .border_y_1()
                    .border_color(theme::glass_highlight())
                    .text_xs()
                    .text_color(theme::text_muted())
                    .child(hunk.header.clone()),
            );
            for (line, &(old_ln, new_ln)) in hunk.lines.iter().zip(line_nums.iter()) {
                let (row_bg, sign_str, sign_color, bold_sign, content) = match line {
                    crate::vcs::DiffLine::Context(c) => {
                        (None, " ", theme::text_muted(), false, c.as_str())
                    }
                    crate::vcs::DiffLine::Added(a) => (
                        Some(theme::git_added().opacity(0.10)),
                        "+",
                        theme::success(),
                        true,
                        a.as_str(),
                    ),
                    crate::vcs::DiffLine::Removed(r) => (
                        Some(theme::git_deleted().opacity(0.10)),
                        "−",
                        theme::error(),
                        true,
                        r.as_str(),
                    ),
                };
                let old_label = old_ln.map_or_else(String::new, |n| n.to_string());
                let new_label = new_ln.map_or_else(String::new, |n| n.to_string());

                lines = lines.child(
                    h_flex()
                        .w_full()
                        .items_start()
                        .when_some(row_bg, |d, bg| d.bg(bg))
                        .child(
                            div()
                                .w(gutter_col_w)
                                .flex_none()
                                .pr_1p5()
                                .text_right()
                                .text_color(theme::text_muted())
                                .text_xs()
                                .child(old_label),
                        )
                        .child(
                            div()
                                .w(gutter_col_w)
                                .flex_none()
                                .pr_1p5()
                                .text_right()
                                .text_color(theme::text_muted())
                                .text_xs()
                                .border_r_1()
                                .border_color(theme::hairline_border())
                                .child(new_label),
                        )
                        .child(
                            div()
                                .w(px(18.0))
                                .flex_none()
                                .text_center()
                                .text_color(sign_color)
                                .text_xs()
                                .when(bold_sign, |d| d.font_weight(gpui::FontWeight::BOLD))
                                .child(sign_str),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_color(theme::text())
                                .child(crate::syntax::highlight_code_line_element(
                                    content,
                                    Some(&file.path),
                                )),
                        ),
                );
            }
        }
        lines.into_any_element()
    }

    /// One collapsible row per changed file: `path  +A −R`, expanding to a virtualized
    /// native `gpui_component::diff::Diff` viewport (with graceful fallback). Shared by
    /// the Changes rail, branch diff, and commit diff; `panel` selects which open-row set
    /// a toggle click mutates.
    pub(super) fn file_diff_rows(
        &self,
        diffs: &[crate::vcs::FileDiff],
        open: &std::collections::HashSet<usize>,
        panel: DiffPanel,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        self.file_diff_rows_with_filter(diffs, open, panel, diffs.len() > 1, cx)
    }

    pub(super) fn file_diff_rows_with_filter(
        &self,
        diffs: &[crate::vcs::FileDiff],
        open: &std::collections::HashSet<usize>,
        panel: DiffPanel,
        show_filter_input: bool,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let mut list = v_flex().w_full();
        let panel_id = panel.id_u8();
        self.git_diff_states
            .borrow_mut()
            .retain(|&(p, ix), _| p != panel_id || ix < diffs.len());

        let trimmed_query = self.git_diff_filter_query.trim().to_string();
        let has_query = !diffs.is_empty() && !trimmed_query.is_empty();
        let visible_indices = if diffs.len() > 1 || has_query {
            Self::filter_diff_indices(diffs, &trimmed_query)
        } else {
            (0..diffs.len()).collect()
        };

        let total = diffs.len();
        let open_count = (0..total).filter(|i| open.contains(i)).count();
        let all_open = open_count == total;
        let all_closed = open_count == 0;
        let prefix = panel.id_prefix();

        if total > 1 && show_filter_input {
            let filter_bar = h_flex()
                .w_full()
                .min_w_0()
                .items_center()
                .gap_1p5()
                .pb_1p5()
                // Prevent clicks inside the filter input from bubbling up to `git-tab-panel`
                // and stealing focus back to `this.git_focus`.
                .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(
                    Icon::new(IconName::Search)
                        .xsmall()
                        .text_color(theme::text_muted()),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(Input::new(&self.git_diff_filter_input).xsmall().w_full()),
                )
                .when(has_query, |row| {
                    row.child(
                        widgets::chip_button(SharedString::from(format!(
                            "{prefix}-diff-filter-clear"
                        )))
                        .px_1p5()
                        .py_0p5()
                        .tooltip(|window, cx| {
                            Tooltip::new("Clear file filter").build(window, cx)
                        })
                        .child(Icon::new(IconName::Close).xsmall())
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.git_diff_filter_input
                                .update(cx, |s, cx| s.set_value("", window, cx));
                            this.git_diff_filter_query.clear();
                            cx.notify();
                        })),
                    )
                });
            list = list.child(filter_bar);
        }

        if total > 0 {
            let status_label = if total == 1 {
                if open_count == 1 {
                    "1/1 expanded".to_string()
                } else {
                    "0/1 expanded".to_string()
                }
            } else if has_query {
                format!("{}/{total} files · {open_count} expanded", visible_indices.len())
            } else {
                format!("{open_count}/{total} expanded")
            };

            let mut right_controls = h_flex()
                .flex_none()
                .flex_wrap()
                .items_center()
                .gap_1p5()
                .child(self.diff_mode_toggle(prefix, cx));

            if total > 1 {
                let expand_btn =
                    widgets::chip_button(SharedString::from(format!("{prefix}-diff-expand-all")))
                        .when(all_open, |s| s.opacity(0.5))
                        .tooltip(|window, cx| {
                            Tooltip::new("Expand all files in this diff").build(window, cx)
                        })
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.set_all_diff_files_open(panel, total, true, cx);
                        }))
                        .child(Icon::new(IconName::ChevronDown).xsmall())
                        .child("Expand All");

                let collapse_btn = widgets::chip_button(SharedString::from(format!(
                    "{prefix}-diff-collapse-all"
                )))
                .when(all_closed, |s| s.opacity(0.5))
                .tooltip(|window, cx| {
                    Tooltip::new("Collapse all files in this diff").build(window, cx)
                })
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.set_all_diff_files_open(panel, total, false, cx);
                }))
                .child(Icon::new(IconName::ChevronUp).xsmall())
                .child("Collapse All");

                right_controls = right_controls.child(expand_btn).child(collapse_btn);
            }

            list = list.child(
                h_flex()
                    .w_full()
                    .min_w_0()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap_1p5()
                    .pb_1p5()
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme::text_muted())
                            .child(status_label),
                    )
                    .child(right_controls),
            );

            if visible_indices.is_empty() {
                list = list.child(
                    widgets::empty_state(
                        Some(IconName::Search),
                        "No matching files.",
                        format!("No changed files match \"{trimmed_query}\"."),
                    )
                    .child(
                        widgets::chip_button(SharedString::from(format!(
                            "{prefix}-diff-filter-reset"
                        )))
                        .mt_1()
                        .child("Show All Files")
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.git_diff_filter_input
                                .update(cx, |s, cx| s.set_value("", window, cx));
                            this.git_diff_filter_query.clear();
                            cx.notify();
                        })),
                    ),
                );
                return list.into_any_element();
            }
        }

        for ix in visible_indices {
            let file = &diffs[ix];
            let title = h_flex()
                .flex_1()
                .gap_1p5()
                .items_center()
                .min_w_0()
                .child(
                    gpui::img(crate::symbols::file_icon_path(&file.path))
                        .size_3()
                        .flex_none(),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .child(file.path.clone()),
                )
                .child(
                    h_flex()
                        .flex_none()
                        .gap_1()
                        .items_center()
                        .child(
                            div()
                                .px_1p5()
                                .py_0p5()
                                .rounded_sm()
                                .bg(theme::git_added().opacity(0.12))
                                .text_xs()
                                .font_weight(gpui::FontWeight::BOLD)
                                .text_color(theme::success())
                                .child(format!("+{}", file.added)),
                        )
                        .child(
                            div()
                                .px_1p5()
                                .py_0p5()
                                .rounded_sm()
                                .bg(theme::git_deleted().opacity(0.12))
                                .text_xs()
                                .font_weight(gpui::FontWeight::BOLD)
                                .text_color(theme::error())
                                .child(format!("−{}", file.removed)),
                        ),
                );

            let is_open = open.contains(&ix);
            let clean_path = file.path.trim();
            let has_path = !clean_path.is_empty();

            let mut right_actions = h_flex().flex_none().items_center().gap_1();
            if has_path {
                let copy_path = clean_path.to_string();
                let patch_path = clean_path.to_string();
                let patch_file = file.clone();
                let open_path = clean_path.to_string();

                let copy_chip = widgets::chip_button(SharedString::from(format!(
                    "{prefix}-diff-copy-path-{ix}"
                )))
                .px_1p5()
                .py_0p5()
                .tooltip(|window, cx| Tooltip::new("Copy relative file path").build(window, cx))
                .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    crate::sys::copy_to_system_clipboard(&copy_path);
                    cx.write_to_clipboard(gpui::ClipboardItem::new_string(copy_path.clone()));
                    this.show_toast(
                        ToastKind::Success,
                        format!("Copied {copy_path}"),
                        Some(2),
                        cx,
                    );
                }))
                .child(Icon::new(IconName::Copy).xsmall())
                .child("Path");

                let copy_patch_chip = widgets::chip_button(SharedString::from(format!(
                    "{prefix}-diff-copy-patch-{ix}"
                )))
                .px_1p5()
                .py_0p5()
                .tooltip(|window, cx| Tooltip::new("Copy unified diff patch").build(window, cx))
                .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    let patch = Self::format_file_diff_patch(&patch_file);
                    crate::sys::copy_to_system_clipboard(&patch);
                    cx.write_to_clipboard(gpui::ClipboardItem::new_string(patch));
                    this.show_toast(
                        ToastKind::Success,
                        format!("Copied patch for {patch_path}"),
                        Some(2),
                        cx,
                    );
                }))
                .child(Icon::new(IconName::Copy).xsmall())
                .child("Patch");

                let open_chip = widgets::chip_button(SharedString::from(format!(
                    "{prefix}-diff-open-file-{ix}"
                )))
                .px_1p5()
                .py_0p5()
                .tooltip(|window, cx| Tooltip::new("Open file in editor").build(window, cx))
                .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    let target = crate::vcs::repo_root_of(&this.path).join(&open_path);
                    this.open_in_editor(&target, None, cx);
                }))
                .child(Icon::new(IconName::File).xsmall())
                .child("Open");

                right_actions = right_actions
                    .child(copy_chip)
                    .child(copy_patch_chip)
                    .child(open_chip);
            }
            right_actions = right_actions.child(
                Icon::new(if is_open {
                    IconName::ChevronUp
                } else {
                    IconName::ChevronDown
                })
                .small()
                .text_color(theme::text_muted()),
            );

            let header = h_flex()
                .id((SharedString::from(format!("{prefix}-diff-file")), ix))
                .w_full()
                .min_w_0()
                .gap_2()
                .justify_between()
                .items_center()
                .px_2()
                .py_1p5()
                .rounded_md()
                .cursor_pointer()
                .hover(|s| s.bg(theme::bg_surface_raised()))
                .on_click(cx.listener(move |this, _, _, cx| {
                    let set = this.diff_open_ixs_mut(panel);
                    if !set.remove(&ix) {
                        set.insert(ix);
                    }
                    // This panel is nested inside the selected commit's virtual-list
                    // row, so opening a file grows that row too.
                    if panel == DiffPanel::Commit {
                        if let Some(hash) = this.git_selected_commit.clone() {
                            this.invalidate_graph_row(&hash);
                        }
                    }
                    cx.notify();
                }))
                .child(title)
                .child(right_actions);

            let mut row = v_flex().w_full().min_w_0().child(header);
            if is_open {
                let diff_body = match self.native_diff_state_for_file(panel, ix, file, cx) {
                    Ok(diff_state) => {
                        let viewport_h = diff_viewport_height_px(file);
                        div()
                            .id((SharedString::from(format!("{prefix}-native-diff")), ix))
                            .w_full()
                            .min_w_0()
                            .h(px(viewport_h))
                            .mt_1()
                            .mb_1p5()
                            .rounded_md()
                            .overflow_hidden()
                            // Prevent clicks/drags inside Diff from bubbling to `git-tab-panel`
                            // and stealing focus from `DiffState::focus_handle` (breaks Ctrl+C copy).
                            .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| {
                                cx.stop_propagation()
                            })
                            .child(
                                Diff::new(&diff_state)
                                    .sticky_header(true)
                                    .hover_highlight(DiffHoverHighlight::Both)
                                    .syntax_highlight(true)
                                    .line_number(true)
                                    .change_background(true)
                                    .bg(theme::bg_surface())
                                    .border_color(theme::hairline_border())
                                    .rounded_md()
                                    .render_header_prefix(|file, _, _| {
                                        gpui::img(crate::symbols::file_icon_path(file.path()))
                                            .size_3()
                                            .flex_none()
                                    }),
                            )
                            .into_any_element()
                    }
                    Err(reason) => Self::render_fallback_file_diff(file, &reason, cx),
                };
                row = row.child(diff_body);
            }
            list = list.child(row.border_b_1().border_color(theme::glass_highlight()));
        }
        list.into_any_element()
    }

    // ── Remote & Repository Health ─────────────────────────────────────────────

    fn git_remote_section(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let repo_root = crate::vcs::repo_root_of(&self.path);
        let repo_str = repo_root.display().to_string();

        let mut container = v_flex().w_full().gap_3().pt_1();

        // 1. Header & Actions Bar
        let header = widgets::session_card()
            .flex_row()
            .w_full()
            .items_center()
            .justify_between()
            .p_2p5()
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap_0p5()
                    .child(
                        div()
                            .text_xs()
                            .font_weight(gpui::FontWeight::BOLD)
                            .text_color(theme::text())
                            .child("Workspace Repository"),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme::text_muted())
                            .truncate()
                            .child(repo_str),
                    ),
            )
            .child(
                widgets::chip_button("refresh-remote-btn")
                    .px_2p5()
                    .py_1()
                    .text_color(theme::text())
                    .child(Icon::new(IconName::Globe).xsmall())
                    .child("Refresh")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.refresh_remote_and_github(cx);
                    })),
            );
        container = container.child(header);

        // 2. Remote Tracking & Sync Card
        let remote_card = match &self.git_remote_info {
            None => widgets::session_card()
                .child(Self::muted("Loading remote tracking info...")),
            Some(info) => {
                let mut card = widgets::session_card();

                let header_row = h_flex()
                    .w_full()
                    .items_center()
                    .justify_between()
                    .child(
                        h_flex()
                            .gap_1p5()
                            .items_center()
                            .child(Icon::new(IconName::Globe).small())
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(gpui::FontWeight::BOLD)
                                    .text_color(theme::text())
                                    .child(if info.remote_url.is_empty() {
                                        "Local Git Tracking".to_string()
                                    } else {
                                        format!("Remote: {}", info.remote_name)
                                    }),
                            ),
                    );

                let header_row = if let Some(slug) = &info.repo_slug {
                    let url_clone = info.remote_url.clone();
                    header_row.child(
                        widgets::chip_button("open-remote-url-btn")
                            .rounded_full()
                            .text_color(theme::accent())
                            .child(slug.clone())
                            .on_click(cx.listener(move |_, _, _, _| {
                                crate::sys::open_path_or_url(&url_clone);
                            })),
                    )
                } else {
                    header_row
                };

                card = card.child(header_row);

                if !info.remote_url.is_empty() {
                    card = card.child(
                        div()
                            .text_xs()
                            .text_color(theme::text_muted())
                            .truncate()
                            .child(format!("URL: {}", info.remote_url)),
                    );
                }

                let sync_row = h_flex()
                    .gap_2()
                    .items_center()
                    .text_xs()
                    .child(
                        h_flex()
                            .gap_1()
                            .child(div().text_color(theme::text_muted()).child("Branch:"))
                            .child(div().text_color(theme::accent()).font_weight(gpui::FontWeight::SEMIBOLD).child(info.current_branch.clone())),
                    )
                    .child(div().text_color(theme::text_muted()).child("•"))
                    .child(
                        h_flex()
                            .gap_1()
                            .child(div().text_color(theme::text_muted()).child("Upstream:"))
                            .child(div().text_color(theme::text()).child(info.tracking_branch.clone().unwrap_or_else(|| "None".to_string()))),
                    );
                card = card.child(sync_row);

                let status_pill = if info.ahead > 0 || info.behind > 0 {
                    h_flex()
                        .gap_2()
                        .items_center()
                        .text_xs()
                        .child(
                            div()
                                .px_2()
                                .py_0p5()
                                .rounded_md()
                                .bg(theme::bg_surface_raised())
                                .text_color(theme::success())
                                .child(format!("↑ {} ahead", info.ahead)),
                        )
                        .child(
                            div()
                                .px_2()
                                .py_0p5()
                                .rounded_md()
                                .bg(theme::bg_surface_raised())
                                .text_color(theme::error())
                                .child(format!("↓ {} behind", info.behind)),
                        )
                } else if info.tracking_branch.is_some() {
                    h_flex()
                        .gap_1()
                        .items_center()
                        .text_xs()
                        .text_color(theme::text_muted())
                        .child(Icon::new(IconName::CircleCheck).small())
                        .child("Up to date with upstream")
                } else {
                    h_flex()
                        .text_xs()
                        .text_color(theme::text_muted())
                        .child("No upstream tracking branch configured")
                };

                card = card.child(status_pill);
                card
            }
        };
        container = container.child(remote_card);

        // 3. Local Repository Health (Repo Monitor)
        let health_card = match &self.repo_health_report {
            None => widgets::session_card()
                .child(Self::muted("Running repository health check...")),
            Some(report) => {
                let mut card = widgets::session_card();

                let (badge_text, badge_bg, badge_fg) = if report.is_healthy() {
                    ("Clean", theme::bg_surface_raised(), theme::text_muted())
                } else {
                    ("Issues Detected", theme::accent_soft(), theme::accent())
                };

                let card_header = h_flex()
                    .w_full()
                    .items_center()
                    .justify_between()
                    .child(
                        h_flex()
                            .gap_1p5()
                            .items_center()
                            .child(Icon::new(IconName::CircleCheck).small())
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(gpui::FontWeight::BOLD)
                                    .text_color(theme::text())
                                    .child("Local Repository Health"),
                            ),
                    )
                    .child(
                        div()
                            .px_2()
                            .py_0p5()
                            .rounded_full()
                            .bg(badge_bg)
                            .text_xs()
                            .font_weight(gpui::FontWeight::BOLD)
                            .text_color(badge_fg)
                            .child(badge_text),
                    );
                card = card.child(card_header);

                // Drift Item
                let drift_row = h_flex()
                    .gap_2()
                    .items_center()
                    .text_xs()
                    .child(Icon::new(if report.has_cargo_lock_drift {
                        IconName::Info
                    } else {
                        IconName::CircleCheck
                    }).small())
                    .child(
                        div()
                            .text_color(if report.has_cargo_lock_drift {
                                theme::accent()
                            } else {
                                theme::text()
                            })
                            .child(if report.has_cargo_lock_drift {
                                "Cargo.lock has uncommitted drift in repository root"
                            } else {
                                "Cargo.lock clean (no drift)"
                            }),
                    );
                card = card.child(drift_row);

                // Stale trees Item
                let stale_count = report.stale_worktrees.len();
                let stale_row = h_flex()
                    .gap_2()
                    .items_center()
                    .text_xs()
                    .child(Icon::new(if stale_count > 0 {
                        IconName::Info
                    } else {
                        IconName::CircleCheck
                    }).small())
                    .child(
                        div()
                            .text_color(if stale_count > 0 {
                                theme::accent()
                            } else {
                                theme::text()
                            })
                            .child(if stale_count > 0 {
                                format!("{stale_count} stale worktree(s) marked in .hadron/trees/")
                            } else {
                                "No stale worktrees".to_string()
                            }),
                    );
                card = card.child(stale_row);

                // Nucleus Item
                let nucleus_status = h_flex()
                    .gap_2()
                    .items_center()
                    .text_xs()
                    .child(Icon::new(if report.nucleus_issues > 0 {
                        IconName::Info
                    } else {
                        IconName::CircleCheck
                    }).small())
                    .child(
                        div()
                            .text_color(if report.nucleus_issues > 0 {
                                theme::accent()
                            } else {
                                theme::text()
                            })
                            .child(if report.nucleus_issues > 0 {
                                format!("Nucleus issues: {} alert(s)", report.nucleus_issues)
                            } else {
                                "Nucleus intact (index and lessons in sync)".to_string()
                            }),
                    );

                let mut nucleus_header = h_flex()
                    .w_full()
                    .items_center()
                    .justify_between()
                    .child(nucleus_status);

                if report.nucleus_issues > 0 {
                    let orphans_count = report.nucleus_orphaned_notes.len();
                    let broken_count = report.nucleus_broken_links.len();
                    nucleus_header = nucleus_header.child(
                        widgets::chip_button("dispatch-nucleus-fix")
                            .text_color(theme::accent())
                            .hover(|s| s.bg(theme::accent_soft()))
                            .child(Icon::new(IconName::Bot).small())
                            .child("Dispatch Fix")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.chat_tab = ChatTab::Chat;
                                this.post_chat_message(
                                    Actor::Human,
                                    format!(
                                        "@orchestrator /memory-curation Repair nucleus integrity: audit .hadron/nucleus, index {} orphan note(s), prune {} broken link(s), and ensure budget constraints.",
                                        orphans_count, broken_count
                                    ),
                                    cx,
                                );
                            })),
                    );
                }

                let nucleus_row = v_flex().w_full().gap_1().child(nucleus_header);

                let mut nucleus_details = v_flex().pl_5().gap_0p5().text_xs().text_color(theme::text_muted());
                if report.nucleus_index_bytes > 0 {
                    let over_badge = if report.nucleus_budget_exceeded { " [OVER BUDGET]" } else { "" };
                    nucleus_details = nucleus_details.child(div().child(format!(
                        "Index budget: {} / {} bytes{}",
                        report.nucleus_index_bytes, report.nucleus_index_budget, over_badge
                    )));
                }
                for broken in &report.nucleus_broken_links {
                    nucleus_details = nucleus_details.child(div().text_color(theme::accent()).child(format!("Broken link: {broken}")));
                }
                if !report.nucleus_orphaned_notes.is_empty() {
                    nucleus_details = nucleus_details.child(div().child(format!(
                        "{} unindexed orphan note(s) in notes/",
                        report.nucleus_orphaned_notes.len()
                    )));
                }

                card = card.child(nucleus_row).child(nucleus_details);

                card
            }
        };
        container = container.child(health_card);

        // 4. GitHub Remote Issues & PRs
        let github_card = if let Some(info) = &self.git_remote_info {
            if !info.is_github {
                widgets::session_card()
                    .child(Self::muted("Remote is not a GitHub repository. Issues & PR tracking requires GitHub."))
            } else {
                let mut card = widgets::session_card().gap_2p5();

                let slug = info.repo_slug.as_deref().unwrap_or("GitHub");
                let gh_header = h_flex()
                    .w_full()
                    .items_center()
                    .justify_between()
                    .child(
                        h_flex()
                            .gap_1p5()
                            .items_center()
                            .child(Icon::new(IconName::Inbox).small())
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(gpui::FontWeight::BOLD)
                                    .text_color(theme::text())
                                    .child(format!("GitHub: {slug}")),
                            ),
                    );
                card = card.child(gh_header);

                if let Some(status_msg) = &self.github_status_msg {
                    card = card.child(
                        div()
                            .p_2()
                            .rounded_md()
                            .bg(theme::accent_soft())
                            .text_xs()
                            .text_color(theme::accent())
                            .child(status_msg.clone()),
                    );
                }

                // GitHub Actions workflow runs (static Collapsible — no motion_id)
                let actions_summary = match &self.github_actions {
                    Some(runs) => {
                        let failed = runs.iter().filter(|r| r.is_failed()).count();
                        let running = runs.iter().filter(|r| r.is_in_progress()).count();
                        if failed > 0 {
                            (format!("{failed} failed"), theme::error())
                        } else if running > 0 {
                            (format!("{running} running"), theme::warning())
                        } else {
                            (format!("{} recent", runs.len()), theme::success())
                        }
                    }
                    None => ("—".to_string(), theme::text_muted()),
                };
                let actions_open = self.git_remote_actions_open;
                let actions_header = h_flex()
                    .id("gh-actions-collapsible-trigger")
                    .w_full()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .cursor_pointer()
                    .text_xs()
                    .font_weight(gpui::FontWeight::BOLD)
                    .text_color(theme::text())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.git_remote_actions_open = !this.git_remote_actions_open;
                        cx.notify();
                    }))
                    .child(
                        h_flex()
                            .items_center()
                            .gap_1()
                            .child(
                                Icon::new(if actions_open {
                                    IconName::ChevronDown
                                } else {
                                    IconName::ChevronRight
                                })
                                .xsmall()
                                .text_color(theme::text_muted()),
                            )
                            .child("GitHub Actions"),
                    )
                    .child(div().text_color(actions_summary.1).child(actions_summary.0));

                let actions_body: gpui::AnyElement = if let Some(runs) = &self.github_actions {
                    if runs.is_empty() {
                        div()
                            .pl_2()
                            .child(Self::muted("No recent workflow runs."))
                            .into_any_element()
                    } else {
                        let mut run_list = v_flex().gap_1p5();
                        for (ix, run) in runs.iter().take(8).enumerate() {
                            let url_clone = run.url.clone();
                            let is_failed = run.is_failed();
                            let is_running = run.is_in_progress();
                            let (badge_label, badge_color) = if is_failed {
                                ("FAIL", theme::error())
                            } else if is_running {
                                ("RUN", theme::warning())
                            } else if run.conclusion.as_deref() == Some("success") {
                                ("PASS", theme::success())
                            } else {
                                ("SKIP", theme::text_muted())
                            };
                            let wf_label = if run.workflow_name.is_empty() {
                                run.title.clone()
                            } else {
                                format!("{} · {}", run.workflow_name, run.title)
                            };
                            let mut row = h_flex()
                                .id(("gh-action-row", ix))
                                .w_full()
                                .gap_2()
                                .items_center()
                                .p_1p5()
                                .rounded_md()
                                .bg(theme::bg_surface_raised())
                                .border_1()
                                .border_color(if is_failed {
                                    theme::error()
                                } else {
                                    theme::border()
                                })
                                .cursor_pointer()
                                .hover(|s| s.opacity(0.85))
                                .on_click(cx.listener(move |_, _, _, _| {
                                    crate::sys::open_path_or_url(&url_clone);
                                }))
                                .child(
                                    div()
                                        .px_1p5()
                                        .py_0p5()
                                        .rounded_sm()
                                        .bg(theme::bg_surface())
                                        .text_xs()
                                        .font_weight(gpui::FontWeight::BOLD)
                                        .text_color(badge_color)
                                        .child(badge_label),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .text_xs()
                                        .truncate()
                                        .text_color(theme::text())
                                        .child(wf_label),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(theme::text_muted())
                                        .child(run.head_branch.clone()),
                                );

                            if is_failed {
                                let run_id = run.id;
                                let wf_name = run.workflow_name.clone();
                                let branch = run.head_branch.clone();
                                let run_url = run.url.clone();
                                row = row.child(
                                    widgets::chip_button(("gh-action-fix", ix))
                                        .px_1p5()
                                        .py_0p5()
                                        .bg(theme::accent_soft())
                                        .text_color(theme::accent())
                                        .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| {
                                            cx.stop_propagation()
                                        })
                                        .child("Dispatch Fix")
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            cx.stop_propagation();
                                            this.chat_tab = ChatTab::Chat;
                                            this.post_chat_message(
                                                Actor::Human,
                                                format!(
                                                    "@orchestrator Investigate and fix failed GitHub Actions workflow `{wf_name}` (run #{run_id} on branch `{branch}`, {run_url}). Inspect `gh run view {run_id} --log-failed` and remediate the failure."
                                                ),
                                                cx,
                                            );
                                        })),
                                );
                            }
                            run_list = run_list.child(row);
                        }
                        run_list.into_any_element()
                    }
                } else {
                    div()
                        .pl_2()
                        .child(Self::muted("No workflow runs fetched yet."))
                        .into_any_element()
                };
                card = card.child(
                    Collapsible::new()
                        .open(actions_open)
                        .gap_1p5()
                        .child(actions_header)
                        .content(actions_body),
                );

                // Security Warnings (CodeQL & Dependabot)
                let alerts = self.github_security_alerts.as_deref().unwrap_or(&[]);
                let alert_count = alerts.len();
                let security_open = self.git_remote_security_open;
                let security_header = h_flex()
                    .id("gh-security-collapsible-trigger")
                    .w_full()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .pt_1()
                    .cursor_pointer()
                    .text_xs()
                    .font_weight(gpui::FontWeight::BOLD)
                    .text_color(theme::text())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.git_remote_security_open = !this.git_remote_security_open;
                        cx.notify();
                    }))
                    .child(
                        h_flex()
                            .flex_1()
                            .min_w_0()
                            .items_center()
                            .gap_1()
                            .child(
                                Icon::new(if security_open {
                                    IconName::ChevronDown
                                } else {
                                    IconName::ChevronRight
                                })
                                .xsmall()
                                .flex_none()
                                .text_color(theme::text_muted()),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .child("Security Warnings (CodeQL & Dependabot)"),
                            ),
                    )
                    .child(
                        h_flex()
                            .flex_shrink_0()
                            .gap_2()
                            .items_center()
                            .child(
                                div()
                                    .text_color(if alert_count > 0 {
                                        theme::error()
                                    } else {
                                        theme::success()
                                    })
                                    .child(if alert_count > 0 {
                                        format!("{alert_count} open")
                                    } else {
                                        "0 open".to_string()
                                    }),
                            )
                            .when(alert_count > 0, |actions| {
                                let alerts_for_all = alerts.to_vec();
                                let btn_label = if alert_count > 1 {
                                    "Dispatch Fix All"
                                } else {
                                    "Dispatch Fix"
                                };
                                actions.child(
                                    widgets::chip_button("gh-sec-alerts-dispatch-all")
                                        .px_1p5()
                                        .py_0p5()
                                        .bg(theme::accent_soft())
                                        .text_color(theme::accent())
                                        .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| {
                                            cx.stop_propagation()
                                        })
                                        .child(btn_label)
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            cx.stop_propagation();
                                            this.chat_tab = ChatTab::Chat;
                                            this.post_chat_message(
                                                Actor::Human,
                                                crate::vcs::format_security_alerts_remediation_message(&alerts_for_all),
                                                cx,
                                            );
                                        })),
                                )
                            }),
                    );

                let security_body: gpui::AnyElement =
                    if let Some(alerts) = &self.github_security_alerts {
                        if alerts.is_empty() {
                            div()
                                .pl_2()
                                .child(Self::muted("No open security warnings."))
                                .into_any_element()
                        } else {
                            let mut alert_list = v_flex().gap_1p5();
                            for (ix, alert) in alerts.iter().take(10).enumerate() {
                                let url_clone = alert.url.clone();
                                let sev_upper = alert.severity.to_ascii_uppercase();
                                let sev_color = match alert.severity.to_ascii_lowercase().as_str() {
                                    "critical" | "high" | "error" => theme::error(),
                                    "medium" | "warning" => theme::warning(),
                                    _ => theme::accent(),
                                };
                                let loc_suffix = alert
                                    .location
                                    .as_deref()
                                    .map(|l| format!(" ({l})"))
                                    .unwrap_or_default();
                                let alert_title = format!(
                                    "[{}] {}: {}{}",
                                    alert.source, alert.rule_id, alert.summary, loc_suffix
                                );
                                let alert_for_fix = alert.clone();
                                let alert_for_close = alert.clone();

                                let row = h_flex()
                                    .id(("gh-sec-alert-row", ix))
                                    .w_full()
                                    .gap_2()
                                    .items_center()
                                    .p_1p5()
                                    .rounded_md()
                                    .bg(theme::bg_surface_raised())
                                    .border_1()
                                    .border_color(sev_color)
                                    .cursor_pointer()
                                    .hover(|s| s.opacity(0.85))
                                    .on_click(cx.listener(move |_, _, _, _| {
                                        crate::sys::open_path_or_url(&url_clone);
                                    }))
                                    .child(
                                        div()
                                            .px_1p5()
                                            .py_0p5()
                                            .rounded_sm()
                                            .bg(theme::bg_surface())
                                            .text_xs()
                                            .font_weight(gpui::FontWeight::BOLD)
                                            .text_color(sev_color)
                                            .child(format!("#{} {}", alert.number, sev_upper)),
                                    )
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .text_xs()
                                            .truncate()
                                            .text_color(theme::text())
                                            .child(alert_title),
                                    )
                                    .child(
                                        widgets::chip_button(("gh-sec-alert-fix", ix))
                                            .px_1p5()
                                            .py_0p5()
                                            .bg(theme::accent_soft())
                                            .text_color(theme::accent())
                                            .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| {
                                                cx.stop_propagation()
                                            })
                                            .child("Dispatch Fix")
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                cx.stop_propagation();
                                                this.chat_tab = ChatTab::Chat;
                                                this.post_chat_message(
                                                    Actor::Human,
                                                    alert_for_fix.remediation_prompt(),
                                                    cx,
                                                );
                                            })),
                                    )
                                    .child(
                                        widgets::chip_button(("gh-sec-alert-close", ix))
                                            .px_1p5()
                                            .py_0p5()
                                            .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| {
                                                cx.stop_propagation()
                                            })
                                            .child("Close")
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                cx.stop_propagation();
                                                let root = crate::vcs::repo_root_of(&this.path)
                                                    .to_path_buf();
                                                let slug = this
                                                    .git_remote_info
                                                    .as_ref()
                                                    .and_then(|r| r.repo_slug.clone());
                                                let src = alert_for_close.source.clone();
                                                let num = alert_for_close.number;
                                                cx.spawn(async move |this, cx| {
                                                    let src_bg = src.clone();
                                                    let res = cx
                                                        .background_executor()
                                                        .spawn(async move {
                                                            crate::vcs::close_github_security_alert(
                                                                &root,
                                                                slug.as_deref(),
                                                                &src_bg,
                                                                num,
                                                                "Closed from Hadron Chamber Security Warnings.",
                                                            )
                                                        })
                                                        .await;
                                                    let _ = this.update(cx, |chamber, cx| {
                                                        if res.is_ok() {
                                                            if let Some(list) =
                                                                &mut chamber.github_security_alerts
                                                            {
                                                                list.retain(|a| {
                                                                    !(a.number == num
                                                                        && a.source == src)
                                                                });
                                                            }
                                                            chamber.github_status_msg = Some(
                                                                format!("Closed {src} security alert #{num} on GitHub."),
                                                            );
                                                        } else if let Err(e) = res {
                                                            chamber.github_status_msg = Some(e);
                                                        }
                                                        cx.notify();
                                                    });
                                                })
                                                .detach();
                                            })),
                                    );
                                alert_list = alert_list.child(row);
                            }
                            alert_list.into_any_element()
                        }
                    } else {
                        div()
                            .pl_2()
                            .child(Self::muted("No security alerts fetched yet."))
                            .into_any_element()
                    };
                card = card.child(
                    Collapsible::new()
                        .open(security_open)
                        .gap_1p5()
                        .child(security_header)
                        .content(security_body),
                );

                // Pull requests list
                let pr_count = self.github_prs.as_ref().map(|p| p.len()).unwrap_or(0);
                let prs_open = self.git_remote_prs_open;
                let pr_header = h_flex()
                    .id("gh-prs-collapsible-trigger")
                    .w_full()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .cursor_pointer()
                    .text_xs()
                    .font_weight(gpui::FontWeight::BOLD)
                    .text_color(theme::text())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.git_remote_prs_open = !this.git_remote_prs_open;
                        cx.notify();
                    }))
                    .child(
                        h_flex()
                            .items_center()
                            .gap_1()
                            .child(
                                Icon::new(if prs_open {
                                    IconName::ChevronDown
                                } else {
                                    IconName::ChevronRight
                                })
                                .xsmall()
                                .text_color(theme::text_muted()),
                            )
                            .child("Pull Requests"),
                    )
                    .child(div().text_color(theme::text_muted()).child(format!("{pr_count} open")));

                let pr_body: gpui::AnyElement = if let Some(prs) = &self.github_prs {
                    if prs.is_empty() {
                        div()
                            .pl_2()
                            .child(Self::muted("No open pull requests."))
                            .into_any_element()
                    } else {
                        let mut pr_list = v_flex().gap_1p5();
                        for (ix, pr) in prs.iter().take(10).enumerate() {
                            let url_clone = pr.url.clone();
                            let pr_number = pr.number;
                            let pr_title = pr.title.clone();
                            let row = h_flex()
                                .id(("gh-pr-row", ix))
                                .w_full()
                                .gap_2()
                                .items_center()
                                .p_1p5()
                                .rounded_md()
                                .bg(theme::bg_surface_raised())
                                .cursor_pointer()
                                .hover(|s| s.opacity(0.85))
                                .on_click(cx.listener(move |_, _, _, _| {
                                    crate::sys::open_path_or_url(&url_clone);
                                }))
                                .child(
                                    div()
                                        .flex_shrink_0()
                                        .text_xs()
                                        .font_weight(gpui::FontWeight::BOLD)
                                        .text_color(theme::success())
                                        .child(format!("#{}", pr.number)),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .text_xs()
                                        .truncate()
                                        .text_color(theme::text())
                                        .child(pr.title.clone()),
                                )
                                .child(
                                    div()
                                        .flex_shrink_0()
                                        .text_xs()
                                        .text_color(theme::text_muted())
                                        .child(pr.head_branch.clone()),
                                )
                                .child(
                                    widgets::chip_button(("gh-pr-dispatch", ix))
                                        .flex_shrink_0()
                                        .px_1p5()
                                        .py_0p5()
                                        .bg(theme::accent_soft())
                                        .text_color(theme::accent())
                                        .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| {
                                            cx.stop_propagation()
                                        })
                                        .child("Dispatch Fix")
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            cx.stop_propagation();
                                            this.dispatch_github_pr_review(
                                                pr_number,
                                                pr_title.clone(),
                                                cx,
                                            );
                                        })),
                                );
                            pr_list = pr_list.child(row);
                        }
                        pr_list.into_any_element()
                    }
                } else {
                    div()
                        .pl_2()
                        .child(Self::muted("No PRs fetched yet."))
                        .into_any_element()
                };
                card = card.child(
                    Collapsible::new()
                        .open(prs_open)
                        .gap_1p5()
                        .child(pr_header)
                        .content(pr_body),
                );

                // Issues list
                let issue_count = self.github_issues.as_ref().map(|i| i.len()).unwrap_or(0);
                let issues_open = self.git_remote_issues_open;
                let issue_header = h_flex()
                    .id("gh-issues-collapsible-trigger")
                    .w_full()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .pt_1()
                    .cursor_pointer()
                    .text_xs()
                    .font_weight(gpui::FontWeight::BOLD)
                    .text_color(theme::text())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.git_remote_issues_open = !this.git_remote_issues_open;
                        cx.notify();
                    }))
                    .child(
                        h_flex()
                            .items_center()
                            .gap_1()
                            .child(
                                Icon::new(if issues_open {
                                    IconName::ChevronDown
                                } else {
                                    IconName::ChevronRight
                                })
                                .xsmall()
                                .text_color(theme::text_muted()),
                            )
                            .child("Issues"),
                    )
                    .child(div().text_color(theme::text_muted()).child(format!("{issue_count} open")));

                let issue_body: gpui::AnyElement = if let Some(issues) = &self.github_issues {
                    if issues.is_empty() {
                        div()
                            .pl_2()
                            .child(Self::muted("No open issues."))
                            .into_any_element()
                    } else {
                        let mut issue_list = v_flex().gap_1p5();
                        for (ix, issue) in issues.iter().take(10).enumerate() {
                            let url_clone = issue.url.clone();
                            let issue_number = issue.number;
                            let issue_title = issue.title.clone();
                            let row = h_flex()
                                .id(("gh-issue-row", ix))
                                .w_full()
                                .gap_2()
                                .items_center()
                                .p_1p5()
                                .rounded_md()
                                .bg(theme::bg_surface_raised())
                                .cursor_pointer()
                                .hover(|s| s.opacity(0.85))
                                .on_click(cx.listener(move |_, _, _, _| {
                                    crate::sys::open_path_or_url(&url_clone);
                                }))
                                .child(
                                    div()
                                        .flex_shrink_0()
                                        .text_xs()
                                        .font_weight(gpui::FontWeight::BOLD)
                                        .text_color(theme::accent())
                                        .child(format!("#{}", issue.number)),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .text_xs()
                                        .truncate()
                                        .text_color(theme::text())
                                        .child(issue.title.clone()),
                                )
                                .child(
                                    div()
                                        .flex_shrink_0()
                                        .text_xs()
                                        .text_color(theme::text_muted())
                                        .child(issue.author.clone()),
                                )
                                .child(
                                    widgets::chip_button(("gh-issue-dispatch", ix))
                                        .flex_shrink_0()
                                        .px_1p5()
                                        .py_0p5()
                                        .bg(theme::accent_soft())
                                        .text_color(theme::accent())
                                        .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| {
                                            cx.stop_propagation()
                                        })
                                        .child("Dispatch")
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            cx.stop_propagation();
                                            this.dispatch_github_issue(
                                                issue_number,
                                                issue_title.clone(),
                                                cx,
                                            );
                                        })),
                                );
                            issue_list = issue_list.child(row);
                        }
                        issue_list.into_any_element()
                    }
                } else {
                    div()
                        .pl_2()
                        .child(Self::muted("No issues fetched yet."))
                        .into_any_element()
                };
                card = card.child(
                    Collapsible::new()
                        .open(issues_open)
                        .gap_1p5()
                        .child(issue_header)
                        .content(issue_body),
                );

                card
            }
        } else {
            widgets::session_card()
                .child(Self::muted("No remote configured for this workspace."))
        };
        container = container.child(github_card);

        container
    }
}

#[cfg(test)]
mod tests {
    use super::{
        apply_diff_expand_collapse, compute_hunk_line_numbers, lane_color_rgb,
        parse_hunk_start_lines, Chamber, LANE_COLORS, LANE_COLORS_LIGHT,
    };
    use crate::vcs::{RefDecoration, RefKind, WorktreeFileCollision, WorktreeInfo};

    fn worktree(branch: Option<&str>) -> WorktreeInfo {
        WorktreeInfo {
            path: "/tmp/wt".into(),
            head: "abc1234".into(),
            branch: branch.map(str::to_string),
            colliding_files: Vec::new(),
        }
    }

    #[test]
    fn worktree_collision_badge_and_banner_format_correctly() {
        assert_eq!(Chamber::format_worktree_collision_badge(&[]), None);
        let one = WorktreeFileCollision {
            path: "crates/hadron-chamber/src/vcs.rs".into(),
            peer_worktrees: vec!["acp-agy".into()],
        };
        assert_eq!(
            Chamber::format_worktree_collision_badge(std::slice::from_ref(&one)),
            Some("1 file overlap".to_string())
        );
        assert_eq!(
            Chamber::format_worktree_collision_detail(&one),
            "crates/hadron-chamber/src/vcs.rs (with acp-agy)"
        );

        let two = WorktreeFileCollision {
            path: "crates/hadron-chamber/src/app/render/git.rs".into(),
            peer_worktrees: vec!["acp-agy".into(), "main".into()],
        };
        assert_eq!(
            Chamber::format_worktree_collision_badge(&[one.clone(), two.clone()]),
            Some("2 file overlaps".to_string())
        );

        assert_eq!(
            Chamber::format_worktree_collision_banner(&[worktree(Some("main"))]),
            None
        );
        let mut wt1 = worktree(Some("quark/cli-agy/01A"));
        wt1.colliding_files = vec![one.clone(), two];
        let mut wt2 = worktree(Some("quark/acp-agy/01B"));
        wt2.colliding_files = vec![one];
        let (summary, paths) =
            Chamber::format_worktree_collision_banner(&[wt1, wt2]).expect("banner expected");
        assert_eq!(
            summary,
            "Collision radar: 2 files touched across 2 worktrees"
        );
        assert_eq!(
            paths,
            vec![
                "crates/hadron-chamber/src/app/render/git.rs".to_string(),
                "crates/hadron-chamber/src/vcs.rs".to_string(),
            ]
        );
    }

    /// Worktree rows used to be inert while branch rows were clickable — the same
    /// list shape with a different affordance. They select their branch now, which
    /// makes "is this row clickable" a real decision: a **detached** worktree has no
    /// branch to select, so it must stay non-interactive rather than become a row
    /// that looks live and does nothing.
    #[test]
    fn a_detached_worktree_row_is_not_clickable() {
        assert_eq!(
            Chamber::worktree_selects_branch(&worktree(Some("main"))),
            Some("main".to_string())
        );
        assert_eq!(Chamber::worktree_selects_branch(&worktree(None)), None);
    }

    fn deco(name: &str, kind: RefKind) -> RefDecoration {
        RefDecoration { name: name.into(), kind }
    }

    /// Two branches of the same seat elide to the same label; the pill row must not
    /// render that label twice (`acp-claude-2  acp-claude-2` in the Graph tab).
    #[test]
    fn distinct_refs_collapses_same_seat_branches() {
        let decos = vec![
            deco("quark/acp-claude-2/01KY8GB52K8CY8YGE8N2TYPNBD", RefKind::LocalBranch),
            deco("quark/acp-claude-2/01KY8GPXR6JG18VZCQWRNPTN62", RefKind::LocalBranch),
        ];
        let out = Chamber::distinct_refs(&decos);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].name, "quark/acp-claude-2/01KY8GB52K8CY8YGE8N2TYPNBD");
    }

    /// Distinct refs survive: HEAD, another seat, and a tag are three different pills.
    #[test]
    fn distinct_refs_keeps_different_labels() {
        let decos = vec![
            deco("main", RefKind::Head),
            deco("quark/cli-agy/01KY8CCE0YZV5X8NXMYNNNJMHF", RefKind::LocalBranch),
            deco("v1.0.0", RefKind::Tag),
        ];
        assert_eq!(Chamber::distinct_refs(&decos).len(), 3);
    }

    #[test]
    fn elide_ref_name_preserves_remote_branches() {
        assert_eq!(Chamber::elide_ref_name("origin/main"), "origin/main");
        assert_eq!(Chamber::elide_ref_name("origin/HEAD"), "origin/HEAD");
        assert_eq!(
            Chamber::elide_ref_name("quark/cli-agy/01KY8CCE0YZV5X8NXMYNNNJMHF"),
            "cli-agy"
        );
    }

    #[test]
    fn ref_badge_builds_for_all_ref_kinds() {
        let decos = vec![
            deco("main", RefKind::Head),
            deco("quark/cli-agy/01KY8CCE0YZV5X8NXMYNNNJMHF", RefKind::LocalBranch),
            deco("origin/main", RefKind::RemoteBranch),
            deco("v1.0.0", RefKind::Tag),
        ];
        for d in &decos {
            let _el_short = Chamber::ref_badge(d, false);
            let _el_full = Chamber::ref_badge(d, true);
        }
    }

    fn authored(author: &str, subject: &str) -> crate::vcs::GraphRow {
        crate::vcs::GraphRow {
            hash: Some("aaa1111".into()),
            author: Some(author.into()),
            subject: subject.into(),
            ..Default::default()
        }
    }

    /// The daemon's pre-turn snapshots are hidden by default — they are ~60% of this
    /// repo's history and nothing a human came to the graph to read.
    #[test]
    fn a_hadron_before_commit_is_a_swarm_snapshot() {
        assert!(Chamber::is_swarm_snapshot(&authored("hadron", "before acp-claude")));
    }

    /// Both halves of the rule matter: a human's commit that happens to start with
    /// "before", and a `hadron`-authored commit that is real work, must both survive.
    #[test]
    fn only_hadron_authored_before_commits_are_snapshots() {
        assert!(!Chamber::is_swarm_snapshot(&authored("Alice", "before we ship, fix this")));
        assert!(!Chamber::is_swarm_snapshot(&authored("hadron", "feat(chamber): real work")));
        assert!(!Chamber::is_swarm_snapshot(&crate::vcs::GraphRow::default()));
    }

    fn connector(lanes: Vec<crate::vcs::LaneSeg>) -> crate::vcs::GraphRow {
        crate::vcs::GraphRow { lanes, ..Default::default() }
    }

    fn commit(hash: &str) -> crate::vcs::GraphRow {
        crate::vcs::GraphRow { hash: Some(hash.into()), ..Default::default() }
    }

    /// A run of orphaned connector rows (left behind when snapshot commits are hidden)
    /// collapses to one strip, so a merge draws one curve instead of a ladder of them.
    #[test]
    fn collapse_connectors_folds_a_run_into_one_strip() {
        let seg = crate::vcs::LaneSeg { from_col: 1, to_col: 0 };
        let trunk = crate::vcs::LaneSeg { from_col: 0, to_col: 0 };
        let rows = vec![
            commit("aaa1111"),
            connector(vec![trunk.clone(), seg.clone()]),
            connector(vec![trunk.clone(), seg.clone()]),
            connector(vec![trunk.clone()]),
            commit("bbb2222"),
        ];
        let out = Chamber::collapse_connectors(rows);
        assert_eq!(out.len(), 3, "one strip between the two commits");
        assert_eq!(out[1].lanes, vec![trunk, seg]);
    }

    /// Commit rows are never merged, and a trailing run still renders.
    #[test]
    fn collapse_connectors_keeps_commits_and_a_trailing_run() {
        let trunk = crate::vcs::LaneSeg { from_col: 0, to_col: 0 };
        let rows = vec![
            commit("aaa1111"),
            commit("bbb2222"),
            connector(vec![trunk.clone()]),
            connector(vec![trunk.clone()]),
        ];
        let out = Chamber::collapse_connectors(rows);
        assert_eq!(out.len(), 3);
        assert!(out[2].hash.is_none());
    }

    #[test]
    fn lane_color_index_uses_subbranch_color_for_diagonal_connectors() {
        use crate::vcs::LaneSeg;
        // Main trunk (col 0) -> green (0)
        assert_eq!(Chamber::lane_color_index(&LaneSeg { from_col: 0, to_col: 0 }), 0);
        // Branch 1 trunk (col 1) -> blue (1)
        assert_eq!(Chamber::lane_color_index(&LaneSeg { from_col: 1, to_col: 1 }), 1);
        // Merge connector (main col 0 -> branch col 1) -> blue (1)
        assert_eq!(Chamber::lane_color_index(&LaneSeg { from_col: 0, to_col: 1 }), 1);
        // Creation connector (branch col 1 -> main col 0) -> blue (1)
        assert_eq!(Chamber::lane_color_index(&LaneSeg { from_col: 1, to_col: 0 }), 1);
    }

    #[test]
    fn render_rail_continuation_canvas_constructs_element() {
        use crate::vcs::LaneSeg;
        let row = crate::vcs::GraphRow {
            lanes: vec![
                LaneSeg { from_col: 0, to_col: 0 },
                LaneSeg { from_col: 1, to_col: 1 },
            ],
            ..Default::default()
        };
        // Verify continuation canvas helper constructs without panicking for multiple lanes
        let _elem = Chamber::render_rail_continuation_canvas(&row, 2);
    }

    #[test]
    fn render_rail_canvas_constructs_element() {
        use crate::vcs::LaneSeg;
        let row = crate::vcs::GraphRow {
            lanes: vec![
                LaneSeg { from_col: 0, to_col: 0 },
                LaneSeg { from_col: 1, to_col: 1 },
            ],
            node_col: Some(0),
            ..Default::default()
        };
        let _elem = Chamber::render_rail_canvas(&row, 2, 24.0);
    }

    #[test]
    fn select_commit_populates_message_and_diff() {
        let root = crate::vcs::repo_root_of(std::path::Path::new("."));
        let msg = crate::vcs::commit_message(root, "HEAD");
        let diff = crate::vcs::commit_diff(root, "HEAD");
        assert!(msg.is_some());
        assert!(!msg.unwrap().is_empty());
        assert!(diff.is_some());
    }

    #[test]
    fn status_and_diff_colors_use_theme_tokens_not_danger() {
        let _guard = crate::theme::lock_obsidian_theme();
        let merged = Chamber::branch_status_color(Some(true));
        let unmerged = Chamber::branch_status_color(Some(false));
        let detached = Chamber::branch_status_color(None);
        let (added, deleted) = Chamber::diff_stat_colors();

        assert_eq!(merged, crate::theme::success());
        assert_eq!(unmerged, crate::theme::error());
        assert_eq!(detached, crate::theme::text_muted());
        assert_eq!(added, crate::theme::success());
        assert_eq!(deleted, crate::theme::error());
        assert_ne!(unmerged, crate::theme::danger());
        assert_ne!(deleted, crate::theme::danger());
    }

    #[test]
    fn branch_diff_sequence_guard_rejects_stale_or_closed_selections() {
        use crate::app::reload::should_apply_branch_diff_update;
        // Matching sequence + active selected branch + not loading -> apply
        assert!(should_apply_branch_diff_update(5, 5, true, false));
        // Stale sequence (user clicked another branch and its load finished) -> reject
        assert!(!should_apply_branch_diff_update(4, 5, true, false));
        // User closed branch panel while scan was in flight -> reject
        assert!(!should_apply_branch_diff_update(5, 5, false, false));
        // Another branch diff is currently loading -> reject
        assert!(!should_apply_branch_diff_update(5, 5, true, true));
    }

    #[test]
    fn parse_hunk_start_lines_handles_standard_omitted_counts_and_malformed() {
        assert_eq!(parse_hunk_start_lines("@@ -10,5 +12,7 @@ fn foo() {"), Some((10, 12)));
        assert_eq!(parse_hunk_start_lines("@@ -1 +1,2 @@"), Some((1, 1)));
        assert_eq!(parse_hunk_start_lines("@@ -0,0 +1,4 @@"), Some((0, 1)));
        assert_eq!(parse_hunk_start_lines("@@ -3,2 +0,0 @@"), Some((3, 0)));
        assert_eq!(
            parse_hunk_start_lines("  @@ -42 +99 @@ // @@ trailing markers"),
            Some((42, 99))
        );

        assert_eq!(parse_hunk_start_lines(""), None);
        assert_eq!(parse_hunk_start_lines("not a header"), None);
        assert_eq!(parse_hunk_start_lines("@@ -1,2 +3,4"), None);
        assert_eq!(parse_hunk_start_lines("@@ -abc,2 +3,4 @@"), None);
        assert_eq!(parse_hunk_start_lines("@@ -1,2 +3,xyz @@"), None);
        assert_eq!(parse_hunk_start_lines("@@ +1,2 -3,4 @@"), None);
        assert_eq!(parse_hunk_start_lines("@@ -1,2 +3,4 extra @@"), None);
    }

    #[test]
    fn compute_hunk_line_numbers_progresses_across_context_add_remove_no_newline_and_malformed() {
        use crate::vcs::DiffLine;

        let lines = vec![
            DiffLine::Context("fn demo() {".into()),
            DiffLine::Removed("    let old = 1;".into()),
            DiffLine::Added("    let new = 2;".into()),
            DiffLine::Added("    let extra = 3;".into()),
            DiffLine::Context("}".into()),
        ];
        let nums = compute_hunk_line_numbers("@@ -10,3 +20,4 @@", &lines);
        assert_eq!(
            nums,
            vec![
                (Some(10), Some(20)),
                (Some(11), None),
                (None, Some(21)),
                (None, Some(22)),
                (Some(12), Some(23)),
            ]
        );

        // No-newline marker in raw unified diffs must not shift subsequent line numbers.
        let raw_with_no_newline = "\
diff --git a/a.rs b/a.rs
index 111..222 100644
--- a/a.rs
+++ b/a.rs
@@ -1,2 +1,3 @@
 fn a() {}
-fn b() {}
\\ No newline at end of file
+fn b2() {}
+fn c() {}
\\ No newline at end of file
";
        let parsed = crate::vcs::parse_diff(raw_with_no_newline);
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0].hunks.len(), 1);
        let parsed_nums = compute_hunk_line_numbers(
            &parsed[0].hunks[0].header,
            &parsed[0].hunks[0].lines,
        );
        assert_eq!(
            parsed_nums,
            vec![
                (Some(1), Some(1)),
                (Some(2), None),
                (None, Some(2)),
                (None, Some(3)),
            ]
        );

        // Malformed header yields `(None, None)` for every row without panicking.
        assert_eq!(
            compute_hunk_line_numbers("@@ invalid @@", &lines),
            vec![(None, None); lines.len()]
        );
    }

    #[test]
    fn diff_expand_collapse_helper_sets_and_clears_all_indices() {
        let mut open = std::collections::HashSet::new();
        apply_diff_expand_collapse(&mut open, 4, true);
        assert_eq!(open.len(), 4);
        assert!((0..4).all(|i| open.contains(&i)));

        apply_diff_expand_collapse(&mut open, 4, false);
        assert!(open.is_empty());
    }

    #[test]
    fn lane_color_rgb_selects_dark_and_light_palettes_and_wraps_indices() {
        for idx in 0..12 {
            assert_eq!(lane_color_rgb(idx, true), LANE_COLORS[idx % LANE_COLORS.len()]);
            assert_eq!(
                lane_color_rgb(idx, false),
                LANE_COLORS_LIGHT[idx % LANE_COLORS_LIGHT.len()]
            );
            assert_ne!(lane_color_rgb(idx, true), lane_color_rgb(idx, false));
        }
    }

    #[test]
    fn filter_branch_list_filters_unmerged_and_query_and_git_context_menu_payloads() {
        let branches = vec![
            crate::vcs::BranchInfo {
                name: "main".into(),
                head: "1111111".into(),
                is_current: true,
                merged: true,
            },
            crate::vcs::BranchInfo {
                name: "feat/ui".into(),
                head: "2222222".into(),
                is_current: false,
                merged: false,
            },
            crate::vcs::BranchInfo {
                name: "quark/Acp-Agy/01ABC".into(),
                head: "3333333".into(),
                is_current: false,
                merged: false,
            },
            crate::vcs::BranchInfo {
                name: "quark/cli-agy/01XYZ".into(),
                head: "4444444".into(),
                is_current: false,
                merged: true,
            },
        ];
        assert_eq!(Chamber::filter_branch_list(&branches, false, "").len(), 4);
        assert_eq!(Chamber::filter_branch_list(&branches, false, "   ").len(), 4);
        let unmerged = Chamber::filter_branch_list(&branches, true, "");
        assert_eq!(unmerged.len(), 2);
        assert_eq!(unmerged[0].name, "feat/ui");
        assert_eq!(unmerged[1].name, "quark/Acp-Agy/01ABC");

        // Case-insensitive trimmed search combined with unmerged toggle
        let agy_all = Chamber::filter_branch_list(&branches, false, "  AGY ");
        assert_eq!(agy_all.len(), 2);
        let agy_unmerged = Chamber::filter_branch_list(&branches, true, "  AGY ");
        assert_eq!(agy_unmerged.len(), 1);
        assert_eq!(agy_unmerged[0].name, "quark/Acp-Agy/01ABC");

        // Branch context actions: current local cannot checkout; non-current local can; remote cannot.
        let main_actions = Chamber::branch_context_actions(&branches[0], false);
        assert_eq!(main_actions.copy_name, "main");
        assert_eq!(main_actions.compare_target, "main");
        assert_eq!(main_actions.checkout_target, None);

        let feat_actions = Chamber::branch_context_actions(&branches[1], false);
        assert_eq!(feat_actions.copy_name, "feat/ui");
        assert_eq!(feat_actions.compare_target, "feat/ui");
        assert_eq!(feat_actions.checkout_target.as_deref(), Some("feat/ui"));

        let remote_branch = crate::vcs::BranchInfo {
            name: "origin/feat/ui".into(),
            head: "2222222".into(),
            is_current: false,
            merged: false,
        };
        let remote_actions = Chamber::branch_context_actions(&remote_branch, true);
        assert_eq!(remote_actions.copy_name, "origin/feat/ui");
        assert_eq!(remote_actions.checkout_target, None);

        // Worktree context payloads (path, branch, open_folder_path)
        let wt_full = crate::vcs::WorktreeInfo {
            path: " /repo/.hadron/trees/acp-agy ".into(),
            head: "abc1234".into(),
            branch: Some(" quark/acp-agy/01ABC ".into()),
            colliding_files: Vec::new(),
        };
        let payloads_full = Chamber::worktree_context_payloads(&wt_full);
        assert_eq!(
            payloads_full.path.as_deref(),
            Some("/repo/.hadron/trees/acp-agy")
        );
        assert_eq!(
            payloads_full.branch.as_deref(),
            Some("quark/acp-agy/01ABC")
        );
        assert_eq!(
            payloads_full.open_folder_path.as_deref(),
            Some("/repo/.hadron/trees/acp-agy")
        );

        let wt_detached = crate::vcs::WorktreeInfo {
            path: "/repo/.hadron/trees/detached".into(),
            head: "def5678".into(),
            branch: None,
            colliding_files: Vec::new(),
        };
        let payloads_detached = Chamber::worktree_context_payloads(&wt_detached);
        assert_eq!(
            payloads_detached.path.as_deref(),
            Some("/repo/.hadron/trees/detached")
        );
        assert_eq!(payloads_detached.branch, None);

        let wt_empty = crate::vcs::WorktreeInfo {
            path: String::new(),
            head: "0000000".into(),
            branch: None,
            colliding_files: Vec::new(),
        };
        let payloads_empty = Chamber::worktree_context_payloads(&wt_empty);
        assert_eq!(payloads_empty.path, None);
        assert_eq!(payloads_empty.branch, None);
        assert_eq!(payloads_empty.open_folder_path, None);

        // Commit context menu payload formatter
        let commit = crate::vcs::GraphRow {
            rail: "* ".into(),
            hash: Some("abc12345".into()),
            full_hash: Some("abc1234567890fedcba".into()),
            subject: "  feat(git): context menus  ".into(),
            ..Default::default()
        };
        let commit_p = Chamber::commit_context_payloads(&commit).expect("commit row has payloads");
        assert_eq!(commit_p.full_hash, "abc1234567890fedcba");
        assert_eq!(commit_p.short_hash, "abc1234");
        assert_eq!(commit_p.subject, "feat(git): context menus");
        assert_eq!(commit_p.summary, "abc1234 feat(git): context menus");

        let connector = crate::vcs::GraphRow {
            rail: "|/".into(),
            ..Default::default()
        };
        assert!(Chamber::commit_context_payloads(&connector).is_none());

        assert_eq!(Chamber::changes_header_summary(None), "Working tree · Scanning…");
        assert_eq!(Chamber::changes_header_summary(Some(&[])), "0 changed files");
        let one = crate::vcs::FileDiff {
            path: "src/lib.rs".into(),
            added: 1,
            removed: 0,
            hunks: Vec::new(),
        };
        assert_eq!(
            Chamber::changes_header_summary(Some(std::slice::from_ref(&one))),
            "1 changed file"
        );
    }

    #[test]
    fn graph_row_matches_query_and_build_graph_rows_drops_connectors() {
        use crate::vcs::{GraphRow, LaneSeg, RefDecoration, RefKind};

        let commit = GraphRow {
            rail: "* ".into(),
            hash: Some("abc1234".into()),
            full_hash: Some("abc1234567890fedcba".into()),
            parents: vec!["0000001".into()],
            author: Some("Alice Dev".into()),
            relative_date: Some("2h ago".into()),
            subject: "feat(chamber): add graph search".into(),
            decorations: vec![RefDecoration {
                name: "quark/acp-agy/01TEST".into(),
                kind: RefKind::LocalBranch,
            }],
            lanes: vec![LaneSeg { from_col: 0, to_col: 0 }],
            node_col: Some(0),
        };
        let connector = GraphRow {
            rail: "|/".into(),
            lanes: vec![LaneSeg { from_col: 1, to_col: 0 }],
            ..Default::default()
        };

        assert!(Chamber::graph_row_matches_query(&commit, ""));
        assert!(Chamber::graph_row_matches_query(&commit, "  ABC1234  "));
        assert!(Chamber::graph_row_matches_query(&commit, "890fed"));
        assert!(Chamber::graph_row_matches_query(&commit, "Graph Search"));
        assert!(Chamber::graph_row_matches_query(&commit, "alice"));
        assert!(Chamber::graph_row_matches_query(&commit, "acp-agy"));
        assert!(!Chamber::graph_row_matches_query(&commit, "nonexistent"));

        // Connector rows never match queries.
        assert!(!Chamber::graph_row_matches_query(&connector, ""));
        assert!(!Chamber::graph_row_matches_query(&connector, "feat"));

        let raw_graph = "\
* 1111111|1111111111111111||Alice|1h ago|HEAD -> main|feat(ui): graph search
| * 2222222|2222222222222222|1111111|hadron|2h ago||before acp-agy
|/
* 3333333|3333333333333333||Bob|3h ago|tag: v1.0|fix(gate): race guard
";
        // Unfiltered without snapshots keeps commits + collapses connector row.
        let unfiltered = Chamber::build_graph_rows(raw_graph, false, "");
        assert_eq!(unfiltered.len(), 3);
        assert!(unfiltered.iter().any(|r| r.hash.is_none()));

        // Active query drops connector-only rows and respects snapshot toggle.
        let filtered_bob = Chamber::build_graph_rows(raw_graph, false, "  BOB ");
        assert_eq!(filtered_bob.len(), 1);
        assert_eq!(filtered_bob[0].hash.as_deref(), Some("3333333"));
        assert!(filtered_bob.iter().all(|r| r.hash.is_some()));

        let filtered_tag = Chamber::build_graph_rows(raw_graph, false, "v1.0");
        assert_eq!(filtered_tag.len(), 1);
        assert_eq!(filtered_tag[0].hash.as_deref(), Some("3333333"));

        let snapshot_hidden = Chamber::build_graph_rows(raw_graph, false, "before acp");
        assert!(snapshot_hidden.is_empty());

        let snapshot_shown = Chamber::build_graph_rows(raw_graph, true, "before acp");
        assert_eq!(snapshot_shown.len(), 1);
        assert_eq!(snapshot_shown[0].hash.as_deref(), Some("2222222"));
    }

    #[test]
    fn format_file_diff_patch_produces_parseable_unified_diff() {
        use crate::vcs::{DiffLine, FileDiff, Hunk};

        let file = FileDiff {
            path: "crates/hadron-chamber/src/app/render/git.rs".into(),
            added: 2,
            removed: 1,
            hunks: vec![Hunk {
                header: "@@ -10,3 +10,4 @@ fn demo()".into(),
                lines: vec![
                    DiffLine::Context("let a = 1;".into()),
                    DiffLine::Removed("let b = 2;".into()),
                    DiffLine::Added("let b = 3;".into()),
                    DiffLine::Added("let c = 4;".into()),
                ],
            }],
        };

        let patch = Chamber::format_file_diff_patch(&file);
        assert!(patch.starts_with("diff --git a/crates/hadron-chamber/src/app/render/git.rs b/crates/hadron-chamber/src/app/render/git.rs\n"));
        assert!(patch.contains("--- a/crates/hadron-chamber/src/app/render/git.rs\n"));
        assert!(patch.contains("+++ b/crates/hadron-chamber/src/app/render/git.rs\n"));
        assert!(patch.contains("@@ -10,3 +10,4 @@ fn demo()\n"));
        assert!(patch.contains(" let a = 1;\n-let b = 2;\n+let b = 3;\n+let c = 4;\n"));

        // Round-trips cleanly through `vcs::parse_diff`.
        let reparsed = crate::vcs::parse_diff(&patch);
        assert_eq!(reparsed, vec![file]);

        // Blank path falls back safely without panicking.
        let empty_path = FileDiff {
            path: "   ".into(),
            added: 0,
            removed: 0,
            hunks: Vec::new(),
        };
        assert!(Chamber::format_file_diff_patch(&empty_path).contains("diff --git a/unknown b/unknown"));
    }

    #[test]
    fn filter_diff_indices_preserves_original_indices() {
        use crate::vcs::FileDiff;

        let diffs = vec![
            FileDiff {
                path: "crates/hadron-chamber/src/app/mod.rs".into(),
                added: 5,
                removed: 1,
                hunks: Vec::new(),
            },
            FileDiff {
                path: "crates/hadron-gluon/src/engine/run.rs".into(),
                added: 2,
                removed: 0,
                hunks: Vec::new(),
            },
            FileDiff {
                path: "crates/hadron-chamber/src/app/render/git.rs".into(),
                added: 10,
                removed: 3,
                hunks: Vec::new(),
            },
        ];

        assert_eq!(Chamber::filter_diff_indices(&diffs, ""), vec![0, 1, 2]);
        assert_eq!(Chamber::filter_diff_indices(&diffs, "   "), vec![0, 1, 2]);
        assert_eq!(Chamber::filter_diff_indices(&diffs, "CHAMBER"), vec![0, 2]);
        assert_eq!(Chamber::filter_diff_indices(&diffs, "git.rs"), vec![2]);
        assert_eq!(Chamber::filter_diff_indices(&diffs, "engine"), vec![1]);
        assert!(Chamber::filter_diff_indices(&diffs, "nonexistent").is_empty());
    }

    #[gpui::test]
    fn native_diff_state_renders_unified_and_split_modes_and_handles_fallback(
        cx: &mut gpui::TestAppContext,
    ) {
        use gpui::{div, prelude::*, px, Render};
        use gpui_component::diff::{Diff, DiffHoverHighlight, DiffInlineUnit, DiffMode, DiffState};
        use gpui_component::Root;

        let _guard = crate::theme::lock_obsidian_theme();
        cx.update(gpui_component::init);

        let file = crate::vcs::FileDiff {
            path: "crates/hadron-chamber/src/app/render/git.rs".into(),
            added: 2,
            removed: 1,
            hunks: vec![crate::vcs::Hunk {
                header: "@@ -10,3 +10,4 @@ fn demo()".into(),
                lines: vec![
                    crate::vcs::DiffLine::Context("let alpha = 1;".into()),
                    crate::vcs::DiffLine::Removed("let beta = old_value();".into()),
                    crate::vcs::DiffLine::Added("let beta = new_value();".into()),
                    crate::vcs::DiffLine::Added("let gamma = 42;".into()),
                ],
            }],
        };

        let parsed = super::parse_file_diff_for_native_viewer(&file)
            .expect("valid unified FileDiff should parse for native Diff");
        assert_eq!(parsed.len(), 1);

        struct DiffModeHarness {
            state: gpui::Entity<DiffState>,
            viewport_h: f32,
        }

        impl Render for DiffModeHarness {
            fn render(
                &mut self,
                _window: &mut gpui::Window,
                _cx: &mut gpui::Context<Self>,
            ) -> impl IntoElement {
                div()
                    .w(px(520.0))
                    .h(px(self.viewport_h))
                    .debug_selector(|| "native-diff-viewport".into())
                    .child(
                        Diff::new(&self.state)
                            .sticky_header(true)
                            .hover_highlight(DiffHoverHighlight::Both)
                            .syntax_highlight(true)
                            .line_number(true)
                            .change_background(true)
                            .bg(crate::theme::bg_surface()),
                    )
            }
        }

        let diff_state = cx.new(|cx| {
            DiffState::new(parsed, cx)
                .with_mode(DiffMode::Unified)
                .with_inline_unit(Some(DiffInlineUnit::Word))
        });
        let viewport_h = super::diff_viewport_height_px(&file);
        let state_for_view = diff_state.clone();
        let (_, vcx) = cx.add_window_view(move |window, app| {
            let prefs = crate::config::ChamberPrefs::default();
            Chamber::apply_theme_and_typography(app, &prefs);
            let view = app.new(|_| DiffModeHarness {
                state: state_for_view,
                viewport_h,
            });
            Root::new(view, window, app)
        });
        vcx.run_until_parked();
        vcx.update(|window, app| {
            let _ = window.draw(app);
        });
        vcx.run_until_parked();

        diff_state.read_with(vcx, |state, _| {
            assert_eq!(state.mode(), DiffMode::Unified);
            assert_eq!(state.inline_unit(), Some(DiffInlineUnit::Word));
        });
        let bounds = vcx
            .debug_bounds("native-diff-viewport")
            .expect("native diff viewport bounds");
        assert!(
            f32::from(bounds.size.height) <= 420.0 && f32::from(bounds.size.height) >= 140.0,
            "viewport height must stay bounded: {:?}",
            bounds.size.height
        );

        diff_state.update(vcx, |state, cx| state.set_mode(DiffMode::Split, cx));
        vcx.run_until_parked();
        vcx.update(|window, app| {
            let _ = window.draw(app);
        });
        vcx.run_until_parked();
        diff_state.read_with(vcx, |state, _| {
            assert_eq!(state.mode(), DiffMode::Split);
        });

        // Graceful fallback for binary/metadata-only (empty hunks) and unparseable hunks.
        let binary_or_empty = crate::vcs::FileDiff {
            path: "assets/logo.png".into(),
            added: 0,
            removed: 0,
            hunks: Vec::new(),
        };
        assert!(super::parse_file_diff_for_native_viewer(&binary_or_empty).is_err());

        let malformed = crate::vcs::FileDiff {
            path: "src/broken.rs".into(),
            added: 1,
            removed: 0,
            hunks: vec![crate::vcs::Hunk {
                header: "@@ invalid @@".into(),
                lines: vec![crate::vcs::DiffLine::Added("let x = 1;".into())],
            }],
        };
        assert!(super::parse_file_diff_for_native_viewer(&malformed).is_err());
        cx.update(|app| {
            let _ = Chamber::render_fallback_file_diff(&binary_or_empty, "Binary file", app);
            let _ = Chamber::render_fallback_file_diff(&malformed, "Malformed hunk", app);
        });
    }

    #[gpui::test]
    fn git_changes_mounts_diff_filter_input_at_most_once(cx: &mut gpui::TestAppContext) {
        use gpui::{div, prelude::*, px, Render};
        use gpui_component::input::{Input, InputState};
        use gpui_component::{Root, Sizable};

        let _guard = crate::theme::lock_obsidian_theme();
        cx.update(gpui_component::init);

        // Pure guard truth table across commit + working diff combinations.
        assert!(!super::should_mount_working_diff_filter(true, 2, 2));
        assert!(!super::should_mount_working_diff_filter(true, 5, 3));
        assert!(super::should_mount_working_diff_filter(true, 1, 2));
        assert!(super::should_mount_working_diff_filter(false, 3, 2));
        assert!(!super::should_mount_working_diff_filter(true, 2, 1));
        assert!(!super::should_mount_working_diff_filter(false, 0, 1));

        struct SingleFilterHarness {
            filter_input: gpui::Entity<InputState>,
            commit_files: usize,
            working_files: usize,
        }

        impl Render for SingleFilterHarness {
            fn render(
                &mut self,
                _window: &mut gpui::Window,
                _cx: &mut gpui::Context<Self>,
            ) -> impl IntoElement {
                let commit_shows_filter = self.commit_files > 1;
                let working_shows_filter = super::should_mount_working_diff_filter(
                    true,
                    self.commit_files,
                    self.working_files,
                );
                gpui_component::v_flex()
                    .w(px(460.0))
                    .gap_2()
                    .when(commit_shows_filter, |col| {
                        col.child(
                            div()
                                .debug_selector(|| "commit-filter-slot".into())
                                .child(Input::new(&self.filter_input).xsmall().w_full()),
                        )
                    })
                    .when(working_shows_filter, |col| {
                        col.child(
                            div()
                                .debug_selector(|| "working-filter-slot".into())
                                .child(Input::new(&self.filter_input).xsmall().w_full()),
                        )
                    })
            }
        }

        let (_, vcx) = cx.add_window_view(|window, app| {
            let filter_input = app.new(|cx| InputState::new(window, cx).placeholder("Filter files…"));
            let view = app.new(|_| SingleFilterHarness {
                filter_input,
                commit_files: 3,
                working_files: 4,
            });
            Root::new(view, window, app)
        });
        vcx.run_until_parked();
        vcx.update(|window, app| {
            let _ = window.draw(app);
        });
        vcx.run_until_parked();

        assert!(vcx.debug_bounds("commit-filter-slot").is_some());
        assert!(
            vcx.debug_bounds("working-filter-slot").is_none(),
            "working_diff must not mount git_diff_filter_input when commit_diff_panel already mounts it"
        );

        let git_prod = include_str!("git.rs")
            .split("\n#[cfg(test)]")
            .next()
            .unwrap_or("");
        assert!(
            git_prod.contains("should_mount_working_diff_filter("),
            "Git > Changes must guard working_diff filter mounting via should_mount_working_diff_filter"
        );
    }

    #[gpui::test]
    fn git_remote_static_collapsibles_toggle_and_zero_force_directed_graph(
        cx: &mut gpui::TestAppContext,
    ) {
        use gpui::{div, prelude::*, px, Render};
        use gpui_component::collapsible::Collapsible;
        use gpui_component::Root;

        let _guard = crate::theme::lock_obsidian_theme();
        cx.update(gpui_component::init);

        struct RemoteCollapsibleHarness {
            actions_open: bool,
            security_open: bool,
            prs_open: bool,
            issues_open: bool,
        }

        impl Render for RemoteCollapsibleHarness {
            fn render(
                &mut self,
                _window: &mut gpui::Window,
                _cx: &mut gpui::Context<Self>,
            ) -> impl IntoElement {
                gpui_component::v_flex()
                    .w(px(440.0))
                    .gap_2()
                    .child(
                        Collapsible::new()
                            .open(self.actions_open)
                            .child(div().h(px(20.0)).child("GitHub Actions"))
                            .content(
                                div()
                                    .h(px(24.0))
                                    .debug_selector(|| "gh-actions-content".into())
                                    .child("Run #1"),
                            ),
                    )
                    .child(
                        Collapsible::new()
                            .open(self.security_open)
                            .child(div().h(px(20.0)).child("Security Warnings"))
                            .content(
                                div()
                                    .h(px(24.0))
                                    .debug_selector(|| "gh-security-content".into())
                                    .child("Alert #1"),
                            ),
                    )
                    .child(
                        Collapsible::new()
                            .open(self.prs_open)
                            .child(div().h(px(20.0)).child("Pull Requests"))
                            .content(
                                div()
                                    .h(px(24.0))
                                    .debug_selector(|| "gh-prs-content".into())
                                    .child("PR #1"),
                            ),
                    )
                    .child(
                        Collapsible::new()
                            .open(self.issues_open)
                            .child(div().h(px(20.0)).child("Issues"))
                            .content(
                                div()
                                    .h(px(24.0))
                                    .debug_selector(|| "gh-issues-content".into())
                                    .child("Issue #1"),
                            ),
                    )
            }
        }

        let (root, vcx) = cx.add_window_view(|window, app| {
            let view = app.new(|_| RemoteCollapsibleHarness {
                actions_open: true,
                security_open: true,
                prs_open: true,
                issues_open: true,
            });
            Root::new(view, window, app)
        });
        let harness = root
            .read_with(vcx, |r, _| {
                r.view().clone().downcast::<RemoteCollapsibleHarness>().ok()
            })
            .expect("RemoteCollapsibleHarness root view");

        vcx.run_until_parked();
        vcx.update(|window, app| {
            let _ = window.draw(app);
        });
        vcx.run_until_parked();

        for sel in [
            "gh-actions-content",
            "gh-security-content",
            "gh-prs-content",
            "gh-issues-content",
        ] {
            assert!(
                vcx.debug_bounds(sel).is_some(),
                "{sel} must render when Collapsible::open(true)"
            );
        }

        harness.update(vcx, |h, cx| {
            h.actions_open = false;
            h.security_open = false;
            h.prs_open = false;
            h.issues_open = false;
            cx.notify();
        });
        vcx.run_until_parked();
        vcx.update(|window, app| {
            let _ = window.draw(app);
        });
        vcx.run_until_parked();

        for sel in [
            "gh-actions-content",
            "gh-security-content",
            "gh-prs-content",
            "gh-issues-content",
        ] {
            assert!(
                vcx.debug_bounds(sel).is_none(),
                "{sel} must hide when Collapsible::open(false)"
            );
        }

        let git_prod = include_str!("git.rs")
            .split("\n#[cfg(test)]")
            .next()
            .unwrap_or("");
        assert!(
            git_prod.contains("Collapsible::new()"),
            "git.rs must wrap Git > Remote sections in Collapsible::new()"
        );
        assert!(
            !git_prod.contains(".motion_id("),
            "git.rs must NOT use animated .motion_id(...) on Collapsible (Lavapipe zero-animation invariant)"
        );
        assert!(
            !git_prod.contains("ForceDirectedGraph") && !git_prod.contains("step_simulation"),
            "git.rs must not run per-frame ForceDirectedGraph::step_simulation"
        );
        assert!(
            git_prod.contains("crate::symbols::file_icon_path(") && git_prod.contains(".truncate()"),
            "git.rs file headers must use file_icon_path and .truncate()"
        );
        assert!(
            git_prod.contains("Kbd::label(\"j\")")
                && git_prod.contains("Kbd::label(\"k\")")
                && git_prod.contains("Kbd::label(\"Enter\")"),
            "git.rs must render Kbd::label hints for j/k/Enter navigation"
        );
        assert!(
            git_prod.contains("widgets::session_card()"),
            "git.rs Git > Remote must use SSOT widgets::session_card()"
        );
    }
}
