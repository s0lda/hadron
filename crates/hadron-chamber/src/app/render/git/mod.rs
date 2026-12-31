use super::*;
use gpui_component::ActiveTheme;
use gpui_component::collapsible::Collapsible;
use gpui_component::diff::{
    Diff, DiffFile, DiffHoverHighlight, DiffInlineUnit, DiffMode, DiffParseOptions, DiffState,
};

/// Which collapsible-diff panel a toggle click targets. The Changes rail and the
/// per-branch diff share one renderer (`file_diff_rows`) but keep independent
/// open-row sets, so opening a file in one doesn't open it in the other.
#[derive(Clone, Copy, PartialEq)]
pub(in crate::app::render) enum DiffPanel {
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

/// One hint group displayed in the bottom-anchored `#git-nav-kbd-hints` footer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::app::render::git) struct GitFooterHint {
    pub keys: &'static [&'static str],
    pub label: &'static str,
}

/// SSOT shortcut hints rendered once in the bottom-anchored `#git-nav-kbd-hints` bar
/// for each [`GitSubtab`], eliminating duplicate inner footers inside subtab bodies.
pub(in crate::app::render::git) fn git_nav_footer_hints(
    selected: GitSubtab,
) -> &'static [GitFooterHint] {
    match selected {
        GitSubtab::Graph => &[
            GitFooterHint { keys: &["j", "k"], label: "navigate" },
            GitFooterHint { keys: &["Enter"], label: "expand" },
            GitFooterHint { keys: &["[", "]"], label: "subtab" },
            GitFooterHint { keys: &[], label: "Right-click to copy" },
        ],
        GitSubtab::Branches | GitSubtab::Worktrees => &[
            GitFooterHint { keys: &["j", "k"], label: "navigate" },
            GitFooterHint { keys: &["Enter"], label: "inspect" },
            GitFooterHint { keys: &["[", "]"], label: "subtab" },
        ],
        GitSubtab::Changes | GitSubtab::Diff3Way | GitSubtab::Remote => &[
            GitFooterHint { keys: &["[", "]"], label: "subtab" },
        ],
    }
}

/// Ensures `Chamber::git_diff_filter_input` is never mounted twice in one frame when
/// `Git > Changes` renders both `commit_diff_panel` and `working_diff` with `> 1` file.
pub(in crate::app::render) fn should_mount_working_diff_filter(
    commit_panel_shown: bool,
    commit_diff_len: usize,
    working_diff_len: usize,
) -> bool {
    working_diff_len > 1 && !(commit_panel_shown && commit_diff_len > 1)
}


mod diff;
mod graph;
mod remote;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::app::render) struct CommitContextPayloads {
    pub full_hash: String,
    pub short_hash: String,
    pub subject: String,
    pub summary: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::app::render) struct BranchContextActions {
    pub copy_name: String,
    pub compare_target: String,
    pub checkout_target: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::app::render) struct WorktreeContextPayloads {
    pub path: Option<String>,
    pub branch: Option<String>,
    pub open_folder_path: Option<String>,
}

impl Chamber {
    /// The Git rail: local branches (with merged-into-`main` status and click-to-diff),
    /// every worktree of this repo, and a coloured commit graph — so "is it merged?",
    /// "what did this branch change?" and "who else has a checkout" are answerable
    /// without leaving the chamber.
    pub(in crate::app::render) fn git_tab_content(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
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
                                    let graph_ticket = this.current_graph_load_ticket();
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
                                                let graph = graph_ticket.load(&root);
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
                                                    chamber.apply_graph_load(graph_ticket, graph);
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
                        this.select_git_subtab(GitSubtab::from_index(ix), cx);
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
            .on_action(cx.listener(|this, _: &SelectGitChanges, _, cx| this.select_git_subtab(GitSubtab::Changes, cx)))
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
            .child({
                let mut footer = h_flex()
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
                    .text_color(theme::text_muted());
                for (ix, hint) in git_nav_footer_hints(selected).iter().enumerate() {
                    if ix > 0 {
                        footer = footer.child(div().px_1().child("·"));
                    }
                    let mut group = h_flex().flex_none().items_center().gap_1();
                    for key in hint.keys {
                        group = group.child(widgets::kbd_hint(*key));
                    }
                    footer = footer.child(group.child(hint.label));
                }
                footer
            })
            .into_any_element()
    }

    pub(super) fn muted(text: impl Into<gpui::SharedString>) -> impl IntoElement {
        div().text_color(theme::text_muted()).child(text.into())
    }

    /// Theme-aware commit status color: merged (`success`), unmerged (`error`), or detached (`text_muted`).
    pub(in crate::app::render) fn branch_status_color(merged: Option<bool>) -> gpui::Rgba {
        match merged {
            Some(true) => theme::success(),
            Some(false) => theme::error(),
            None => theme::text_muted(),
        }
    }

    /// Theme-aware diff delta colors (`(added, removed)`).
    pub(in crate::app::render) fn diff_stat_colors() -> (gpui::Rgba, gpui::Rgba) {
        (theme::success(), theme::error())
    }

    /// A commit marker: a filled dot plus the short hash, both in `color`. The shared
    /// motif across branches, worktrees and the graph — status lives in the colour.
    pub(super) fn commit_token(head: &str, color: gpui::Rgba, mono_font: &gpui::SharedString) -> impl IntoElement {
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
    pub(in crate::app) fn refresh_working_diff(&mut self, cx: &mut Context<Self>) {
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

    pub(in crate::app::render) fn changes_header_summary(working_diff: Option<&[crate::vcs::FileDiff]>) -> String {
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
    pub(in crate::app::render) fn filter_branch_list<'a>(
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
    pub(in crate::app::render) fn commit_context_payloads(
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
    pub(in crate::app::render) fn branch_context_actions(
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
    pub(in crate::app::render) fn worktree_context_payloads(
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
                let graph_ticket = this.current_graph_load_ticket();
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
                            let graph = graph_ticket.load(&root);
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
                            chamber.git_remote_info = Some(remote_info);
                            chamber.apply_graph_load(graph_ticket, graph);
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

        // Prevent clicks inside the filter input from bubbling up to `git-tab-panel`
        // and stealing focus back to `this.git_focus` (handled by `compact_search_row`).
        let search_bar = widgets::compact_search_row(
            Input::new(&self.git_branch_filter_input).xsmall().w_full(),
            has_query.then(|| {
                widgets::search_clear_button("git-branch-filter-clear", "Clear branch filter")
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.git_branch_filter_input
                            .update(cx, |s, cx| s.set_value("", window, cx));
                        this.git_branch_filter_query.clear();
                        this.git_cursor_branch = None;
                        cx.notify();
                    }))
                    .into_any_element()
            }),
        )
        .w_full()
        .pb_2();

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
                    .map(|d| &d.row)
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
    pub(super) fn invalidate_graph_row(&mut self, full_hash: &str) {
        if let Some(ix) = self
            .git_graph_rows
            .iter()
            .position(|d| d.row.full_hash.as_deref() == Some(full_hash))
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
    pub(in crate::app::render) fn branch_merged(&self, branch: Option<&str>) -> Option<bool> {
        let name = branch?;
        self.git_branches
            .as_deref()
            .unwrap_or(&[])
            .iter()
            .chain(self.git_remote_branches.as_deref().unwrap_or(&[]).iter())
            .find(|b| b.name == name)
            .map(|b| b.merged)
    }

}

#[cfg(test)]
use diff::{
    apply_diff_expand_collapse, compute_hunk_line_numbers, diff_viewport_height_px,
    parse_file_diff_for_native_viewer, parse_hunk_start_lines,
};
#[cfg(test)]
use graph::{lane_color_rgb, LANE_COLORS, LANE_COLORS_LIGHT};
#[cfg(test)]
use graph::compact_relative_date;
#[cfg(test)]
mod tests;
