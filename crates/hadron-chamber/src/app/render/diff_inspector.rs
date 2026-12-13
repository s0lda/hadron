use super::*;
use gpui_component::ActiveTheme;

/// Alignment status of a 3-way diff hunk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ThreeWayStatus {
    Same,
    OursModified,
    TheirsModified,
    Conflict,
}

/// A hunk comparing Base (ancestor), Ours (current worktree), and Theirs (target/incoming).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThreeWayHunk {
    pub line_number: usize,
    pub base: String,
    pub ours: String,
    pub theirs: String,
    pub status: ThreeWayStatus,
}

#[derive(Clone)]
pub(crate) struct CachedDiffFile {
    pub file_path: String,
    pub changed_hunks: Vec<ThreeWayHunk>,
}

pub(crate) struct CachedDiffInspector {
    pub key: (std::path::PathBuf, String, String, Vec<String>),
    pub files: Vec<CachedDiffFile>,
}

/// Computes a line-by-line 3-way diff between base, ours, and theirs.
pub fn compute_three_way_diff(base: &str, ours: &str, theirs: &str) -> Vec<ThreeWayHunk> {
    let base_lines: Vec<&str> = base.lines().collect();
    let ours_lines: Vec<&str> = ours.lines().collect();
    let theirs_lines: Vec<&str> = theirs.lines().collect();

    let max_len = base_lines.len().max(ours_lines.len()).max(theirs_lines.len());
    let mut hunks = Vec::with_capacity(max_len);

    for i in 0..max_len {
        let b = base_lines.get(i).copied().unwrap_or("");
        let o = ours_lines.get(i).copied().unwrap_or("");
        let t = theirs_lines.get(i).copied().unwrap_or("");

        let status = if o == b && t == b {
            ThreeWayStatus::Same
        } else if o != b && t == b {
            ThreeWayStatus::OursModified
        } else if o == b && t != b {
            ThreeWayStatus::TheirsModified
        } else if o == t {
            ThreeWayStatus::OursModified // both made identical change
        } else {
            ThreeWayStatus::Conflict
        };

        hunks.push(ThreeWayHunk {
            line_number: i + 1,
            base: b.to_string(),
            ours: o.to_string(),
            theirs: t.to_string(),
            status,
        });
    }

    hunks
}

/// Pure title + detail copy for the `Git > 3-Way Diff` empty state.
pub(super) fn diff3way_empty_copy(
    selected_branch: Option<&str>,
    base_branch: &str,
) -> (&'static str, String) {
    match selected_branch {
        Some(branch) => (
            "No 3-Way Differences",
            format!("Branch `{branch}` has no differences relative to base `{base_branch}`."),
        ),
        None => (
            "No 3-Way Differences",
            format!(
                "The working tree is clean relative to base `{base_branch}`.\nSelect a branch in the Branches tab to compare 3-way alignment."
            ),
        ),
    }
}

/// Pure title + detail copy for the `Git > 3-Way Diff` loading state.
pub(super) fn diff3way_loading_copy(theirs_ref: &str, base_ref: &str) -> (&'static str, String) {
    (
        "Loading 3-Way Diff…",
        format!("Computing 3-way alignment for {theirs_ref} ⟷ {base_ref}"),
    )
}

/// Select up to 3 local non-base branch targets for quick switching in `Git > 3-Way Diff`,
/// prioritizing the currently selected branch and unmerged branches.
pub(super) fn diff3way_quick_switch_branches(
    branches: Option<&[crate::vcs::BranchInfo]>,
    base_branch: &str,
    selected_branch: Option<&str>,
) -> Vec<String> {
    let mut out = Vec::new();
    let mut push_unique = |name: &str| {
        if out.len() < 3 && name != base_branch && !out.iter().any(|existing| existing == name) {
            out.push(name.to_string());
        }
    };
    if let Some(sel) = selected_branch {
        push_unique(sel);
    }
    if let Some(list) = branches {
        for b in list.iter().filter(|b| !b.merged) {
            push_unique(&b.name);
        }
        for b in list {
            push_unique(&b.name);
        }
    }
    out
}

impl Chamber {
    /// Renders the 3-Way Visual Diff Inspector section (Capability #12).
    pub(super) fn git_diff_inspector_section(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let mono_font = cx.theme().mono_font_family.clone();
        let repo = crate::vcs::repo_root_of(&self.path);

        // Determine which files to inspect:
        // 1. If a branch is selected in Git view, inspect files changed in that branch relative to base.
        // 2. Otherwise if working tree has changes, inspect working tree vs base/HEAD.
        let base_branch = self.git_base_branch.as_str();
        let (base_ref, theirs_ref, files_to_check): (&str, &str, Vec<String>) = if let Some(ref branch) = self.git_selected_branch {
            let files = match &self.git_branch_diff {
                Some(diffs) => diffs.iter().map(|d| d.path.clone()).collect(),
                None => Vec::new(),
            };
            (base_branch, branch.as_str(), files)
        } else if let Some(ref diffs) = self.working_diff {
            let files = diffs.iter().map(|d| d.path.clone()).collect();
            (base_branch, "HEAD", files)
        } else {
            (base_branch, "HEAD", Vec::new())
        };

        let quick_branches = diff3way_quick_switch_branches(
            self.git_branches.as_deref(),
            base_branch,
            self.git_selected_branch.as_deref(),
        );
        let working_active = self.git_selected_branch.is_none();
        let target_bar = h_flex()
            .id("diff3way-target-bar")
            .w_full()
            .flex_wrap()
            .justify_between()
            .items_center()
            .gap_2()
            .px_2()
            .py_1p5()
            .rounded_md()
            .bg(theme::glass_card())
            .border_1()
            .border_color(theme::hairline_border())
            .child(
                h_flex()
                    .items_center()
                    .gap_1p5()
                    .min_w_0()
                    .child(
                        div()
                            .flex_none()
                            .text_xs()
                            .text_color(theme::text_muted())
                            .child("Target"),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_xs()
                            .font_family(mono_font.clone())
                            .font_weight(gpui::FontWeight::BOLD)
                            .text_color(theme::accent())
                            .child(format!("{base_ref} ⟷ {theirs_ref}")),
                    ),
            )
            .child(
                h_flex()
                    .flex_wrap()
                    .items_center()
                    .gap_1()
                    .child(
                        widgets::chip_button("diff3way-target-working-btn")
                            .when(working_active, |b| {
                                b.bg(theme::accent_soft())
                                    .border_color(theme::accent().opacity(0.6))
                                    .text_color(theme::accent())
                            })
                            .child("Working Tree")
                            .on_click(cx.listener(|this, _, _, cx| {
                                if this.git_selected_branch.is_some() {
                                    this.git_branch_diff_seq = this.git_branch_diff_seq.wrapping_add(1);
                                    this.git_selected_branch = None;
                                    this.git_branch_diff = None;
                                    this.git_branch_diff_loading = false;
                                }
                                this.refresh_working_diff(cx);
                                cx.notify();
                            })),
                    )
                    .children(quick_branches.into_iter().enumerate().map(|(ix, branch_name)| {
                        let is_selected = self.git_selected_branch.as_deref() == Some(branch_name.as_str());
                        let branch_for_tip = branch_name.clone();
                        let branch_for_click = branch_name.clone();
                        widgets::chip_button(("diff3way-target-branch-btn", ix))
                            .max_w(px(160.0))
                            .when(is_selected, |b| {
                                b.bg(theme::accent_soft())
                                    .border_color(theme::accent().opacity(0.6))
                                    .text_color(theme::accent())
                            })
                            .tooltip(move |window, cx| {
                                Tooltip::new(format!("Compare {branch_for_tip}")).build(window, cx)
                            })
                            .child(div().min_w_0().truncate().child(branch_name))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if this.git_selected_branch.as_deref() != Some(branch_for_click.as_str()) {
                                    this.select_branch(branch_for_click.clone(), cx);
                                    cx.notify();
                                }
                            }))
                    }))
                    .child(
                        widgets::chip_button("diff3way-target-branches-btn")
                            .child(Icon::new(IconName::ChevronRight).xsmall())
                            .child("Branches")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.select_git_subtab(GitSubtab::Branches, cx);
                            })),
                    ),
            );

        if files_to_check.is_empty() {
            let (empty_title, empty_detail) =
                diff3way_empty_copy(self.git_selected_branch.as_deref(), base_branch);
            let show_browse_branches = self.git_selected_branch.is_none();
            return v_flex()
                .gap_2()
                .w_full()
                .child(target_bar)
                .child(
                    widgets::empty_state(Some(IconName::File), empty_title, empty_detail).when(
                        show_browse_branches,
                        |card| {
                            card.child(
                                widgets::chip_button("diff3way-browse-branches-btn")
                                    .mt_1()
                                    .bg(theme::accent_soft())
                                    .border_color(theme::accent().opacity(0.45))
                                    .text_color(theme::accent())
                                    .child(Icon::new(IconName::ChevronRight).xsmall())
                                    .child("Browse Branches")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.select_git_subtab(GitSubtab::Branches, cx);
                                    })),
                            )
                        },
                    ),
                )
                .into_any_element();
        }

        let mut list = v_flex().gap_3().w_full();

        let staged_count = self.diff_steering.staged_hunks().len();
        let rejected_count = self.diff_steering.rejected_hunks().len();
        let primary_file = files_to_check.first().cloned().unwrap_or_default();
        let default_steer_quark = super::super::default_roster_quark_id(&self.view.roster)
            .unwrap_or_else(|| "orchestrator".to_string());

        if staged_count > 0 || rejected_count > 0 {
            let file_for_directive = primary_file.clone();
            let quark_for_directive = default_steer_quark.clone();
            list = list.child(
                h_flex()
                    .w_full()
                    .justify_between()
                    .items_center()
                    .gap_2()
                    .px_2()
                    .py_1()
                    .rounded_md()
                    .bg(theme::bg_elevated())
                    .border_1()
                    .border_color(theme::hairline_border())
                    .text_xs()
                    .child(
                        div()
                            .font_weight(gpui::FontWeight::BOLD)
                            .text_color(theme::accent())
                            .child(format!(
                                "Diff Steering Active: {} staged, {} rejected",
                                staged_count, rejected_count
                            )),
                    )
                    .child(
                        h_flex()
                            .gap_1p5()
                            .items_center()
                            .child(
                                widgets::chip_button("diff-steer-dispatch-btn")
                                    .px_2()
                                    .py_0p5()
                                    .rounded_sm()
                                    .bg(theme::accent())
                                    .border_color(theme::accent())
                                    .text_color(theme::field_base())
                                    .font_weight(gpui::FontWeight::BOLD)
                                    .hover(|s| s.opacity(0.85))
                                    .child("Dispatch Directive")
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        let directive = this.diff_steering.dispatch_steering_directive(
                                            &quark_for_directive,
                                            &file_for_directive,
                                        );
                                        let draft_msg = this.diff_steering.draft_commit_message(
                                            &format!("chore(steer): partial staging for {file_for_directive}"),
                                        );
                                        this.post_chat_message(
                                            Actor::Human,
                                            format!("{directive}\n{draft_msg}"),
                                            cx,
                                        );
                                    })),
                            )
                            .child(
                                widgets::chip_button("diff-steer-clear-btn")
                                    .rounded_sm()
                                    .text_color(theme::text_muted())
                                    .child("Clear")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.diff_steering.clear();
                                        cx.notify();
                                    })),
                            ),
                    ),
            );
        }

        // 3-Way Column Headers
        list = list.child(
            h_flex()
                .w_full()
                .gap_2()
                .px_2()
                .py_1p5()
                .rounded_md()
                .bg(theme::glass_card())
                .border_1()
                .border_color(theme::hairline_border())
                .text_xs()
                .font_weight(gpui::FontWeight::BOLD)
                .child(div().w(px(35.0)).text_color(theme::syntax_comment()).child("Line"))
                .child(div().flex_1().text_color(theme::syntax_comment()).child(format!("Base ({base_ref})")))
                .child(div().flex_1().text_color(theme::syntax_type()).child("Ours (Worktree)"))
                .child(div().flex_1().text_color(theme::syntax_literal()).child(format!("Theirs ({theirs_ref})")))
                .child(div().w(px(90.0)).text_right().text_color(theme::text_muted()).child("Steer")),
        );

        let cache_key = (
            repo.to_path_buf(),
            base_ref.to_string(),
            theirs_ref.to_string(),
            files_to_check.clone(),
        );
        let cached_files = self
            .cached_three_way_diff
            .borrow()
            .as_ref()
            .filter(|c| c.key == cache_key)
            .map(|c| c.files.clone());

        let Some(cached_files) = cached_files else {
            if !self.cached_three_way_diff_loading.get() {
                self.cached_three_way_diff_loading.set(true);
                let repo_bg = repo.to_path_buf();
                let base_bg = base_ref.to_string();
                let theirs_bg = theirs_ref.to_string();
                let files_bg = files_to_check.clone();
                let key_bg = cache_key;
                cx.spawn(async move |this, cx| {
                    let files = cx
                        .background_executor()
                        .spawn(async move {
                            files_bg
                                .iter()
                                .take(5)
                                .map(|file_path| {
                                    let base_content =
                                        crate::vcs::show_file_at_ref(&repo_bg, &base_bg, file_path)
                                            .unwrap_or_default();
                                    let ours_content =
                                        crate::sys::read_workspace_file(&repo_bg, file_path)
                                            .unwrap_or_default();
                                    let theirs_content =
                                        crate::vcs::show_file_at_ref(&repo_bg, &theirs_bg, file_path)
                                            .unwrap_or_default();
                                    let all_hunks = compute_three_way_diff(
                                        &base_content,
                                        &ours_content,
                                        &theirs_content,
                                    );
                                    let changed_hunks = all_hunks
                                        .into_iter()
                                        .filter(|h| h.status != ThreeWayStatus::Same)
                                        .collect();
                                    CachedDiffFile {
                                        file_path: file_path.clone(),
                                        changed_hunks,
                                    }
                                })
                                .collect::<Vec<CachedDiffFile>>()
                        })
                        .await;
                    let _ = this.update(cx, |this, cx| {
                        this.cached_three_way_diff_loading.set(false);
                        *this.cached_three_way_diff.borrow_mut() = Some(CachedDiffInspector {
                            key: key_bg,
                            files,
                        });
                        cx.notify();
                    });
                })
                .detach();
            }

            let (loading_title, loading_detail) = diff3way_loading_copy(theirs_ref, base_ref);
            return v_flex()
                .gap_2()
                .w_full()
                .child(target_bar)
                .child(widgets::empty_state(
                    Some(IconName::File),
                    loading_title,
                    loading_detail,
                ))
                .into_any_element();
        };

        let mut global_hunk_idx = 0usize;
        for cached_file in &cached_files {
            let file_path = &cached_file.file_path;
            let changed_hunks = &cached_file.changed_hunks;
            let changed_count = changed_hunks.len();

            let mut file_card = v_flex()
                .w_full()
                .p_2()
                .rounded_lg()
                .bg(theme::glass_card())
                .border_1()
                .border_color(theme::hairline_border())
                .gap_1p5();

            file_card = file_card.child(
                h_flex()
                    .justify_between()
                    .items_center()
                    .child(
                        h_flex()
                            .gap_1p5()
                            .items_center()
                            .child(
                                gpui::img(crate::symbols::file_icon_path(file_path))
                                    .size_3()
                                    .flex_none(),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .font_family(mono_font.clone())
                                    .font_weight(gpui::FontWeight::BOLD)
                                    .text_color(theme::accent())
                                    .child(file_path.clone()),
                            ),
                    )
                    .child(
                        div()
                            .text_xs()
                            .font_family(mono_font.clone())
                            .text_color(theme::text_muted())
                            .child(format!("{} diff hunks", changed_count)),
                    ),
            );

            let mut hunks_list = v_flex().gap_0p5().w_full();
            let display_hunks: Vec<ThreeWayHunk> = changed_hunks.clone();

            for hunk in display_hunks {
                let hunk_idx = global_hunk_idx;
                global_hunk_idx += 1;
                let is_staged = self.diff_steering.is_staged(hunk_idx);
                let is_rejected = self.diff_steering.is_rejected(hunk_idx);
                let hunk_comment = self.diff_steering.get_hunk_comment(hunk_idx).cloned();

                let bg_color = match hunk.status {
                    ThreeWayStatus::Same => theme::term_bg(),
                    ThreeWayStatus::OursModified => theme::info().opacity(0.10),
                    ThreeWayStatus::TheirsModified => theme::git_added().opacity(0.10),
                    ThreeWayStatus::Conflict => theme::git_deleted().opacity(0.15),
                };

                let base_str = if hunk.base.is_empty() { " ".to_string() } else { hunk.base };
                let ours_str = if hunk.ours.is_empty() { " ".to_string() } else { hunk.ours };
                let theirs_str = if hunk.theirs.is_empty() { " ".to_string() } else { hunk.theirs };

                let steer_controls = h_flex()
                    .w(px(90.0))
                    .justify_end()
                    .items_center()
                    .gap_1()
                    .child(
                        widgets::chip_button(SharedString::from(format!("steer-stage-{hunk_idx}")))
                            .px_1p5()
                            .py_0p5()
                            .rounded_sm()
                            .when(is_staged, |b| {
                                b.bg(theme::success().opacity(0.25))
                                    .border_color(theme::success())
                                    .text_color(theme::success())
                            })
                            .when(!is_staged, |b| b.text_color(theme::text_muted()))
                            .child(Icon::new(IconName::Check).xsmall())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if this.diff_steering.is_staged(hunk_idx) {
                                    this.diff_steering.unstage_hunk(hunk_idx);
                                } else {
                                    this.diff_steering.stage_hunk(hunk_idx);
                                }
                                cx.notify();
                            })),
                    )
                    .child(
                        widgets::chip_button(SharedString::from(format!("steer-reject-{hunk_idx}")))
                            .px_1p5()
                            .py_0p5()
                            .rounded_sm()
                            .when(is_rejected, |b| {
                                b.bg(theme::error().opacity(0.25))
                                    .border_color(theme::error())
                                    .text_color(theme::error())
                            })
                            .when(!is_rejected, |b| b.text_color(theme::text_muted()))
                            .child(Icon::new(IconName::Close).xsmall())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if this.diff_steering.is_rejected(hunk_idx) {
                                    this.diff_steering.unstage_hunk(hunk_idx);
                                } else {
                                    this.diff_steering.reject_hunk(hunk_idx);
                                    this.diff_steering.set_hunk_comment(
                                        hunk_idx,
                                        "Revise or revert this hunk",
                                    );
                                }
                                cx.notify();
                            })),
                    );

                hunks_list = hunks_list.child(
                    h_flex()
                        .w_full()
                        .gap_2()
                        .px_2()
                        .py_0p5()
                        .rounded_sm()
                        .bg(bg_color)
                        .text_xs()
                        .font_family(mono_font.clone())
                        .child(
                            div()
                                .w(px(35.0))
                                .text_color(theme::syntax_comment())
                                .child(hunk.line_number.to_string()),
                        )
                        .child(
                            div()
                                .flex_1()
                                .truncate()
                                .text_color(theme::text_muted())
                                .child(crate::syntax::highlight_code_line_element(
                                    &base_str,
                                    Some(file_path),
                                )),
                        )
                        .child(
                            div()
                                .flex_1()
                                .truncate()
                                .text_color(theme::text())
                                .child(crate::syntax::highlight_code_line_element(
                                    &ours_str,
                                    Some(file_path),
                                )),
                        )
                        .child(
                            div()
                                .flex_1()
                                .truncate()
                                .text_color(theme::text())
                                .child(crate::syntax::highlight_code_line_element(
                                    &theirs_str,
                                    Some(file_path),
                                )),
                        )
                        .child(steer_controls)
                        .when_some(hunk_comment, |row, comment| {
                            row.child(
                                div()
                                    .max_w(px(120.0))
                                    .truncate()
                                    .text_color(theme::warning())
                                    .child(comment),
                            )
                        }),
                );
            }

            file_card = file_card.child(hunks_list);
            list = list.child(file_card);
        }

        v_flex()
            .gap_2()
            .w_full()
            .child(target_bar)
            .child(
                div()
                    .text_xs()
                    .font_weight(gpui::FontWeight::BOLD)
                    .text_color(theme::text())
                    .child("3-Way Visual Diff Inspector (Base · Ours · Theirs)"),
            )
            .child(list)
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_compute_three_way_diff_clean_and_conflict() {
        let base = "line1\nline2\nline3";
        let ours = "line1\nline2_ours\nline3";
        let theirs = "line1\nline2_theirs\nline3";

        let hunks = compute_three_way_diff(base, ours, theirs);
        assert_eq!(hunks.len(), 3);
        assert_eq!(hunks[0].status, ThreeWayStatus::Same);
        assert_eq!(hunks[1].status, ThreeWayStatus::Conflict);
        assert_eq!(hunks[2].status, ThreeWayStatus::Same);
    }

    #[test]
    fn test_compute_three_way_diff_ours_only() {
        let base = "a\nb";
        let ours = "a_mod\nb";
        let theirs = "a\nb";

        let hunks = compute_three_way_diff(base, ours, theirs);
        assert_eq!(hunks[0].status, ThreeWayStatus::OursModified);
        assert_eq!(hunks[1].status, ThreeWayStatus::Same);
    }

    #[test]
    fn diff3way_empty_and_loading_copy_cover_working_tree_and_branch_states() {
        let (title_clean, detail_clean) = diff3way_empty_copy(None, "main");
        assert_eq!(title_clean, "No 3-Way Differences");
        assert!(detail_clean.contains("base `main`"));
        assert!(detail_clean.contains("Branches tab"));

        let (title_branch, detail_branch) = diff3way_empty_copy(Some("feat/ui"), "main");
        assert_eq!(title_branch, "No 3-Way Differences");
        assert!(detail_branch.contains("feat/ui"));
        assert!(detail_branch.contains("main"));

        let (loading_title, loading_detail) = diff3way_loading_copy("HEAD", "main");
        assert_eq!(loading_title, "Loading 3-Way Diff…");
        assert!(loading_detail.contains("HEAD ⟷ main"));
    }

    #[test]
    fn diff3way_quick_switch_branches_prioritizes_selected_and_unmerged_branches() {
        let branches = vec![
            crate::vcs::BranchInfo {
                name: "main".into(),
                head: "0000000".into(),
                is_current: true,
                merged: true,
            },
            crate::vcs::BranchInfo {
                name: "merged-topic".into(),
                head: "1111111".into(),
                is_current: false,
                merged: true,
            },
            crate::vcs::BranchInfo {
                name: "feat/unmerged-a".into(),
                head: "2222222".into(),
                is_current: false,
                merged: false,
            },
            crate::vcs::BranchInfo {
                name: "feat/unmerged-b".into(),
                head: "3333333".into(),
                is_current: false,
                merged: false,
            },
            crate::vcs::BranchInfo {
                name: "feat/unmerged-c".into(),
                head: "4444444".into(),
                is_current: false,
                merged: false,
            },
        ];
        assert_eq!(
            diff3way_quick_switch_branches(Some(&branches), "main", Some("merged-topic")),
            vec![
                "merged-topic".to_string(),
                "feat/unmerged-a".to_string(),
                "feat/unmerged-b".to_string(),
            ]
        );
        assert_eq!(
            diff3way_quick_switch_branches(None, "main", None),
            Vec::<String>::new()
        );
    }
}
