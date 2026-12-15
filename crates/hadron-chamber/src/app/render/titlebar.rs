use super::*;

impl super::Chamber {
    pub(super) fn titlebar(&self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let controls = h_flex()
            .items_center()
            .gap_1()
            .pr(px(8.0))
            .flex_shrink_0()
            .child(control_button("min", IconName::WindowMinimize, false))
            .child(control_button(
                "max",
                if window.is_maximized() {
                    IconName::WindowRestore
                } else {
                    IconName::WindowMaximize
                },
                false,
            ))
            .child(control_button("close", IconName::WindowClose, true));

        let is_dark = theme::is_dark();
        let theme_toggle_icon = if is_dark {
            IconName::Sun
        } else {
            IconName::Moon
        };
        let theme_toggle_tip = theme_polarity_toggle_tooltip(is_dark, self.last_dark_preset);
        let theme_toggle = div()
            .id("titlebar-theme-toggle")
            .flex()
            .items_center()
            .justify_center()
            .size(px(26.0))
            .rounded_md()
            .cursor_pointer()
            .text_color(theme::text_muted())
            .hover(|s| s.bg(theme::bg_surface()).text_color(theme::text()))
            .active(|s| s.opacity(0.65))
            .tooltip(move |window, cx| {
                Tooltip::new(SharedString::from(theme_toggle_tip.clone())).build(window, cx)
            })
            .on_click(cx.listener(|this, _, _window, cx| {
                this.toggle_theme_polarity(cx);
            }))
            .child(Icon::new(theme_toggle_icon).xsmall());

        let shortcuts_btn = div()
            .id("titlebar-shortcuts-btn")
            .flex()
            .items_center()
            .justify_center()
            .size(px(26.0))
            .rounded_md()
            .cursor_pointer()
            .text_xs()
            .font_weight(gpui::FontWeight::SEMIBOLD)
            .text_color(if self.shortcuts_open {
                theme::accent()
            } else {
                theme::text_muted()
            })
            .when(self.shortcuts_open, |s| s.bg(theme::bg_surface()))
            .hover(|s| s.bg(theme::bg_surface()).text_color(theme::text()))
            .active(|s| s.opacity(0.65))
            .tooltip(|window, cx| Tooltip::new("Keyboard shortcuts (Ctrl+/)").build(window, cx))
            .on_click(cx.listener(|this, _, _window, cx| {
                this.toggle_shortcuts(cx);
            }))
            .child("?");

        let workspace_pill = (self.workspace_mode != WorkspaceMode::Selector)
            .then(|| self.workspace_context_pill(cx));

        h_flex()
            .id("titlebar")
            .h(px(40.0))
            .w_full()
            .flex_none()
            .items_center()
            // Clicking the titlebar (drag region, controls, or pills) must never start a
            // window-level TextView selection — especially on Windows where `WM_NCLBUTTONDOWN`
            // on `HTCAPTION` hands mouse-up to `DefWindowProcW`. Do NOT stop propagation here
            // so Windows native `WindowControlArea` hit-testing keeps working.
            .on_mouse_down(MouseButton::Left, |_, _, cx| {
                gpui_component::GlobalState::suppress_text_selection(cx);
            })
            // Transparent: the content behind (theme::sidebar) shows through, and
            // its rounded top corners own the frame's arc — an opaque strip here
            // would paint square nubs past it.
            // App/options menu (the 3-line menu; options land later) in the far
            // left corner.
            .child(
                h_flex()
                    .flex_shrink_0()
                    .items_center()
                    .pl(px(8.0))
                    .gap_2()
                    .child(menu_button(&cx.entity()))
                    .children(workspace_pill)
                    .children(self.update_pill(cx))
                    .children(self.repo_monitor_pill(cx))
                    .children(self.github_monitor_pill(cx)),
            )
            .child(drag_region("drag-c"))
            .child(
                h_flex()
                    .flex_shrink_0()
                    .h_full()
                    .items_center()
                    .justify_end()
                    .gap_1()
                    .child(shortcuts_btn)
                    .child(theme_toggle)
                    .child(controls),
            )
    }

    /// Compact in-memory workspace/branch & active-working-quark pill in the titlebar.
    /// Reads exclusively from cached `Chamber` fields (zero render-thread disk/git I/O).
    fn workspace_context_pill(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let workspace_name = crate::vcs::repo_root_of(&self.path)
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("workspace");
        let current_branch = self
            .git_branches
            .as_ref()
            .and_then(|bs| bs.iter().find(|b| b.is_current).map(|b| b.name.as_str()))
            .or_else(|| {
                (!self.git_base_branch.is_empty()).then_some(self.git_base_branch.as_str())
            });
        let active_quarks = self
            .view
            .roster
            .iter()
            .filter(|r| r.adopted && r.enabled)
            .filter(|r| {
                let live = self
                    .last_live_activities
                    .get(&r.id)
                    .and_then(|a| a.as_ref())
                    .is_some();
                matches!(
                    effective_presence_state(r.state, r.adopted, r.enabled, live),
                    QuarkState::Excited | QuarkState::Thinking
                )
            })
            .count();

        let (label, active_badge) =
            titlebar_workspace_pill_parts(workspace_name, current_branch, active_quarks);
        let working_color = theme::presence(QuarkState::Excited);

        titlebar_pill_base("titlebar-workspace-pill")
            .max_w(px(260.0))
            .bg(theme::bg_surface())
            .text_color(theme::text_secondary())
            .hover(|s| s.bg(theme::surface_hover()).text_color(theme::text()))
            .active(|s| s.opacity(0.75))
            .tooltip(|window, cx| Tooltip::new("Switch project (Ctrl+O)").build(window, cx))
            .on_click(cx.listener(|this, _, _window, cx| {
                this.toggle_project_switcher(cx);
            }))
            .child(
                Icon::new(IconName::Folder)
                    .small()
                    .text_color(theme::text_muted()),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .child(label),
            )
            .when_some(active_badge, |el, badge| {
                el.child(
                    h_flex()
                        .flex_none()
                        .items_center()
                        .gap_1()
                        .pl_1()
                        .border_l_1()
                        .border_color(theme::hairline_border())
                        .text_color(working_color)
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .child(div().size(px(6.0)).rounded_full().bg(working_color))
                        .child(badge),
                )
            })
    }

    /// A collapsed rail: a fixed vertical strip with just the expand affordance
    /// (and, on the Quarks rail, the pinned Settings button).
    pub(super) fn rail_strip(&self, rail: Rail, cx: &mut Context<Self>) -> impl IntoElement {
        let (id, icon, expand_tip) = match rail {
            Rail::Roster => ("roster-strip", IconName::PanelLeftOpen, "Expand Quarks rail"),
            Rail::Inspector => (
                "inspector-strip",
                IconName::PanelRightOpen,
                "Expand Inspector rail",
            ),
        };
        // A folded rail is a rounded smoked-glass pill, matching the expanded panels — a
        // square bar here broke the window's rounded corners at the edge. It fills a p_2
        // gutter (added at the return) so it floats with the same edge gap and the same
        // height as an expanded panel, rather than sticking to the edge and running taller.
        let mut col = v_flex()
            .id(id)
            .h_full()
            .w_full()
            .py_2()
            .items_center()
            .gap_2()
            .rounded(INNER_RADIUS)
            .bg(theme::glass_surface())
            .border_1()
            .border_color(theme::glass_highlight())
            .child(
                div()
                    .id("expand")
                    .cursor_pointer()
                    .text_color(theme::text_muted())
                    .hover(|s| s.text_color(theme::text()))
                    .child(Icon::new(icon).small())
                    .active(|s| s.opacity(0.6))
                    .tooltip(move |window, cx| Tooltip::new(expand_tip).build(window, cx))
                    .on_click(
                        cx.listener(move |this, _, window, cx| this.toggle_rail(rail, window, cx)),
                    ),
            );
        if let Rail::Roster = rail {
            // Folded state still needs to answer "who's here and what are they
            // doing" — a per-quark avatar + status dot, reusing the exact
            // composition `roster_row` uses (`identity_avatar` + the presence
            // dot), just smaller. Scrolls within the strip (mirrors the expanded
            // roster's own `overflow_y_scroll` rows) so a long roster doesn't
            // push the pinned Settings button off the bottom.
            // A touch of horizontal padding + a smaller (20px) avatar so the folded
            // avatars keep a clear gutter from the strip edges instead of touching them.
            let mut avatars = v_flex().w_full().gap_2p5().items_center().px_1();
            let selected_tab = self.roster_tab;
            let mut sorted_roster: Vec<_> = self
                .view
                .roster
                .iter()
                .filter(|r| match selected_tab {
                    RosterTab::Active => r.adopted && r.enabled,
                    RosterTab::All => true,
                })
                .map(|r| {
                    let id = self.resolve_identity(&r.id);
                    (r, id)
                })
                .collect();
            sorted_roster.sort_by(|a, b| {
                a.1.name
                    .to_lowercase()
                    .cmp(&b.1.name.to_lowercase())
                    .then_with(|| a.0.id.to_lowercase().cmp(&b.0.id.to_lowercase()))
            });
            for (r, id) in sorted_roster {
                let activity = self.last_live_activities.get(&r.id).and_then(|a| a.as_ref());
                let effective_state =
                    effective_presence_state(r.state, r.adopted, r.enabled, activity.is_some());
                let dot_color = if r.adopted && r.enabled {
                    theme::presence(effective_state)
                } else {
                    theme::presence_disabled()
                };
                let dot = div()
                    .absolute()
                    .bottom_0()
                    .right_0()
                    .size(px(7.0))
                    .rounded_full()
                    .bg(dot_color)
                    .border_2()
                    .border_color(theme::bg_elevated());
                let avatar_tip = folded_rail_avatar_tooltip(
                    &id.name,
                    effective_state,
                    r.adopted,
                    r.enabled,
                );
                let quark_id_click = r.id.clone();
                avatars = avatars.child(
                    div()
                        .id(SharedString::from(format!("rail-avatar-{}", r.id)))
                        .relative()
                        .cursor_pointer()
                        .rounded_full()
                        .hover(|s| s.opacity(0.85))
                        .tooltip(move |window, cx| {
                            Tooltip::new(SharedString::from(avatar_tip.clone())).build(window, cx)
                        })
                        .on_click(cx.listener(move |this, _, _window, cx| {
                            this.open_quark_info(quark_id_click.clone(), InfoTab::Home, cx);
                        }))
                        .child(
                            identity_avatar_with_state(&id, 20.0, Some(effective_state), r.enabled),
                        )
                        .child(dot),
                );
            }
            col = col
                .child(
                    div()
                        .id("rail-roster-scroll")
                        .w_full()
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scroll()
                        .child(avatars),
                )
                .child(self.processes_button(cx, true))
                .child(self.settings_button(cx, true))
                .child(self.startup_readiness_indicator(true));
        }
        // The p_2 gutter: same inset as the expanded panels, so collapsing a rail keeps the
        // edge gap and the height instead of snapping flush and taller.
        v_flex()
            .flex_none()
            .w(px(RAIL_STRIP))
            .h_full()
            .min_h_0()
            .p_2()
            .child(col)
    }

    /// The Settings entry pinned to the foot of the Quarks rail. Placeholder for
    /// now — content lands here as it's built out.
    pub(super) fn settings_button(&self, cx: &mut Context<Self>, icon_only: bool) -> impl IntoElement {
        div()
            .id("settings")
            .flex()
            .items_center()
            .gap_2()
            .px_2()
            .py_1p5()
            .rounded_md()
            .text_sm()
            .text_color(theme::text_muted())
            .hover(|s| s.bg(theme::bg_surface()))
            .active(|s| s.opacity(0.7))
            .child(Icon::new(IconName::Settings).small())
            .when(!icon_only, |this| this.child("Settings"))
            .when(icon_only, |this| {
                this.tooltip(|window, cx| Tooltip::new("Settings").build(window, cx))
            })
            .on_click(cx.listener(|this, _, window, cx| this.open_settings(window, cx)))
    }

    pub(super) fn startup_readiness_indicator(&self, icon_only: bool) -> impl IntoElement {
        let readiness = self.startup_readiness();
        let tip = self.startup_readiness_tooltip();
        let (dot_color, icon, label) = match readiness {
            StartupReadiness::Ready => (
                theme::success(),
                IconName::CircleCheck,
                "Ready".to_string(),
            ),
            StartupReadiness::Loading {
                completed,
                total,
                stage,
            } => (
                theme::warning(),
                IconName::Asterisk,
                format!("{stage} {completed}/{total}"),
            ),
        };
        if icon_only {
            div()
                .id("startup-readiness")
                .flex()
                .items_center()
                .justify_center()
                .px_2()
                .py_1()
                .rounded_md()
                .text_color(dot_color)
                .child(Icon::new(icon).small())
                .tooltip(move |window, cx| {
                    Tooltip::new(SharedString::from(tip.clone())).build(window, cx)
                })
                .into_any_element()
        } else {
            h_flex()
                .id("startup-readiness")
                .w_full()
                .items_center()
                .gap_2()
                .px_2()
                .py_1()
                .rounded_md()
                .text_xs()
                .text_color(theme::text_muted())
                .child(
                    div()
                        .size(px(7.0))
                        .rounded_full()
                        .bg(dot_color)
                        .flex_none(),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .child(label),
                )
                .tooltip(move |window, cx| {
                    Tooltip::new(SharedString::from(tip.clone())).build(window, cx)
                })
                .into_any_element()
        }
    }

    pub(super) fn update_pill(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let (label, tip, bg_color, text_color, icon) = update_pill_spec(&self.update_state)?;

        Some(
            titlebar_pill_base("update-pill")
                .bg(bg_color)
                .text_color(text_color)
                .hover(|s| s.opacity(0.85))
                .active(|s| s.opacity(0.7))
                .on_click(cx.listener(|this, _, window, cx| {
                    this.trigger_update_flow(window, cx);
                }))
                .child(Icon::new(icon).small())
                .child(label)
                .tooltip(move |window, cx| Tooltip::new(SharedString::from(tip.clone())).build(window, cx)),
        )
    }


    pub(super) fn repo_monitor_pill(&self, _cx: &mut Context<Self>) -> Option<impl IntoElement> {
        if !self.prefs.repo_monitor {
            return None;
        }
        let report = self.repo_health_report.as_ref()?;
        let (label, tip, bg_color, text_color, icon) = if report.is_healthy() {
            (
                "Repo: Clean".to_string(),
                "Repository is healthy: no Cargo.lock drift, no stale worktrees, nucleus intact. Click to inspect.".to_string(),
                theme::bg_surface_raised(),
                theme::text_muted(),
                IconName::CircleCheck,
            )
        } else {
            let mut alerts = Vec::new();
            if report.has_cargo_lock_drift {
                alerts.push("drift");
            }
            if !report.stale_worktrees.is_empty() {
                alerts.push("stale trees");
            }
            if report.nucleus_issues > 0 {
                alerts.push("nucleus issues");
            }
            (
                format!("Repo: {}", alerts.join(", ")),
                format!("Repository health alerts: {}. Click to view details and repair.", alerts.join(", ")),
                theme::accent_soft(),
                theme::accent(),
                IconName::Info,
            )
        };

        Some(
            titlebar_pill_base("repo-monitor-pill")
                .bg(bg_color)
                .text_color(text_color)
                .hover(|s| s.opacity(0.85))
                .on_click(_cx.listener(|this, _, window, cx| {
                    this.prefs.inspector_collapsed = false;
                    this.select_git_subtab(GitSubtab::Remote, cx);
                    window.focus(&this.git_focus, cx);
                    cx.notify();
                }))
                .child(Icon::new(icon).small())
                .child(label)
                .tooltip(move |window, cx| Tooltip::new(SharedString::from(tip.clone())).build(window, cx)),
        )
    }

    pub(super) fn github_monitor_pill(&self, _cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let (label, tip, tone, pill_icon) = github_monitor_pill_spec(
            self.prefs.repo_monitor,
            self.git_remote_info.as_ref(),
            self.github_issues.as_deref(),
            self.github_prs.as_deref(),
            self.github_actions.as_deref(),
            self.github_security_alerts.as_deref(),
        )?;
        let (bg_color, text_color) = match tone {
            GithubPillTone::Error => (theme::accent_soft(), theme::error()),
            GithubPillTone::Accent => (theme::accent_soft(), theme::accent()),
            GithubPillTone::AheadBehind => (theme::bg_surface_raised(), theme::accent()),
            GithubPillTone::Muted => (theme::bg_surface_raised(), theme::text_muted()),
        };
        let icon = match pill_icon {
            GithubPillIcon::TriangleAlert => IconName::TriangleAlert,
            GithubPillIcon::Inbox => IconName::Inbox,
            GithubPillIcon::Globe => IconName::Globe,
            GithubPillIcon::CircleCheck => IconName::CircleCheck,
        };

        Some(
            titlebar_pill_base("github-monitor-pill")
                .bg(bg_color)
                .text_color(text_color)
                .hover(|s| s.opacity(0.85))
                .on_click(_cx.listener(|this, _, window, cx| {
                    this.prefs.inspector_collapsed = false;
                    this.select_git_subtab(GitSubtab::Remote, cx);
                    window.focus(&this.git_focus, cx);
                    cx.notify();
                }))
                .child(Icon::new(icon).small())
                .child(label)
                .tooltip(move |window, cx| Tooltip::new(SharedString::from(tip.clone())).build(window, cx)),
        )
    }
}

/// Shared titlebar pill chrome: consistent 22px height, padding, 1px hairline border, and typography.
fn titlebar_pill_base(id: impl Into<gpui::ElementId>) -> gpui::Stateful<gpui::Div> {
    h_flex()
        .id(id)
        .h(px(22.0))
        .items_center()
        .gap_1()
        .px_2()
        .rounded_full()
        .border_1()
        .border_color(theme::hairline_border())
        .text_xs()
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .cursor_pointer()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum GithubPillTone {
    Error,
    Accent,
    AheadBehind,
    Muted,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum GithubPillIcon {
    TriangleAlert,
    Inbox,
    Globe,
    CircleCheck,
}

pub(super) fn github_monitor_pill_spec(
    repo_monitor: bool,
    git_remote_info: Option<&crate::vcs::RemoteTrackingInfo>,
    github_issues: Option<&[crate::vcs::GitHubIssueInfo]>,
    github_prs: Option<&[crate::vcs::GitHubPrInfo]>,
    github_actions: Option<&[crate::vcs::GitHubWorkflowRunInfo]>,
    github_security_alerts: Option<&[crate::vcs::GitHubSecurityAlertInfo]>,
) -> Option<(String, String, GithubPillTone, GithubPillIcon)> {
    if !repo_monitor {
        return None;
    }
    let info = git_remote_info?;
    if info.remote_url.is_empty() {
        return None;
    }

    if !info.is_github {
        let name = if info.remote_name.is_empty() {
            "Remote"
        } else {
            &info.remote_name
        };
        return Some(if info.ahead > 0 || info.behind > 0 {
            (
                format!("{name}: {}↑ {}↓", info.ahead, info.behind),
                format!(
                    "{name} is {} commits ahead, {} behind origin. Click to inspect.",
                    info.ahead, info.behind
                ),
                GithubPillTone::AheadBehind,
                GithubPillIcon::Globe,
            )
        } else {
            (
                format!("{name}: Synced"),
                format!("{name} is up to date. Click to inspect."),
                GithubPillTone::Muted,
                GithubPillIcon::CircleCheck,
            )
        });
    }

    let slug = info.repo_slug.as_deref().unwrap_or("GitHub");
    let sec_alerts = github_security_alerts.map(|a| a.len()).unwrap_or(0);
    let failed_runs = github_actions
        .map(|r| r.iter().filter(|run| run.is_failed()).count())
        .unwrap_or(0);
    let open_issues = github_issues.map(|i| i.len()).unwrap_or(0);
    let open_prs = github_prs.map(|p| p.len()).unwrap_or(0);
    let has_github_data = github_issues.is_some()
        || github_prs.is_some()
        || github_actions.is_some()
        || github_security_alerts.is_some();

    Some(if sec_alerts > 0 {
        (
            format!("GH: {sec_alerts} alert{}", if sec_alerts == 1 { "" } else { "s" }),
            format!("{slug} has {sec_alerts} open security warning(s). Click to inspect."),
            GithubPillTone::Error,
            GithubPillIcon::TriangleAlert,
        )
    } else if failed_runs > 0 {
        (
            format!("GH: {failed_runs} failed"),
            format!("{slug} has {failed_runs} failed GitHub Actions run(s). Click to inspect."),
            GithubPillTone::Error,
            GithubPillIcon::TriangleAlert,
        )
    } else if open_issues > 0 && open_prs > 0 {
        let issue_word = if open_issues == 1 { "issue" } else { "issues" };
        let pr_word = if open_prs == 1 { "PR" } else { "PRs" };
        (
            format!("GH: {open_issues} {issue_word} · {open_prs} {pr_word}"),
            format!("{slug} has {open_issues} open issue(s) and {open_prs} open PR(s). Click to inspect."),
            GithubPillTone::Accent,
            GithubPillIcon::Inbox,
        )
    } else if open_issues > 0 {
        let issue_word = if open_issues == 1 { "issue" } else { "issues" };
        (
            format!("GH: {open_issues} {issue_word}"),
            format!("{slug} has {open_issues} open issue(s). Click to inspect."),
            GithubPillTone::Accent,
            GithubPillIcon::Inbox,
        )
    } else if open_prs > 0 {
        let pr_word = if open_prs == 1 { "PR" } else { "PRs" };
        (
            format!("GH: {open_prs} {pr_word}"),
            format!("{slug} has {open_prs} open PR(s). Click to inspect."),
            GithubPillTone::Accent,
            GithubPillIcon::Inbox,
        )
    } else if info.ahead > 0 || info.behind > 0 {
        (
            format!("GH: {}↑ {}↓", info.ahead, info.behind),
            format!(
                "{slug} is {} commits ahead, {} behind origin. Click to inspect.",
                info.ahead, info.behind
            ),
            GithubPillTone::AheadBehind,
            GithubPillIcon::Globe,
        )
    } else if has_github_data {
        (
            "GH: Synced".to_string(),
            format!("{slug} is up to date. Click to view GitHub activity."),
            GithubPillTone::Muted,
            GithubPillIcon::CircleCheck,
        )
    } else {
        (
            "GitHub: Connected".to_string(),
            format!("{slug} connected. Click to view GitHub activity."),
            GithubPillTone::Muted,
            GithubPillIcon::Globe,
        )
    })
}

fn update_pill_spec(
    state: &UpdateState,
) -> Option<(String, String, gpui::Rgba, gpui::Rgba, IconName)> {
    Some(match state {
        UpdateState::Available { version, .. } => (
            format!("v{} Available", version),
            format!("Hadron v{} is available. Click to install update.", version),
            theme::bg_surface_raised(),
            theme::accent(),
            IconName::ArrowUp,
        ),
        UpdateState::PendingBuild { version } => (
            format!("Building v{}…", version),
            format!(
                "Hadron v{} has been tagged and CI is building release binaries. \
                 Checking again automatically every 60s — click to check now.",
                version
            ),
            theme::bg_surface_raised(),
            theme::info(),
            IconName::ArrowUp,
        ),
        UpdateState::Installing { version } => (
            format!("Installing v{}...", version),
            // A cold build of the workspace is minutes long, and a pill that says
            // only "in background" for that long reads as hung — it was killed and
            // retried four times on 2026-07-30. Naming the log gives it somewhere
            // to be watched from.
            match crate::app::update::update_log_path() {
                Some(p) => format!(
                    "Installing Hadron v{} in background (a few minutes). Log: {}",
                    version,
                    p.display()
                ),
                None => format!("Installing Hadron v{} in background...", version),
            },
            theme::accent_soft(),
            theme::text(),
            IconName::ArrowUp,
        ),
        UpdateState::Installed { version } => (
            format!("v{} installed — restarting…", version),
            format!(
                "Hadron v{} is installed. The chamber is stopping the daemon and \
                 relaunching itself on the new build — this window will reappear in \
                 a moment.",
                version
            ),
            theme::accent_soft(),
            theme::accent(),
            IconName::CircleCheck,
        ),
        UpdateState::Checking => (
            "Checking...".to_string(),
            "Checking for updates...".to_string(),
            theme::bg_surface_raised(),
            theme::text_muted(),
            IconName::ArrowUp,
        ),
        UpdateState::UpToDate => (
            format!("v{} (Up to date)", env!("CARGO_PKG_VERSION")),
            format!("Hadron v{} is up to date.", env!("CARGO_PKG_VERSION")),
            theme::bg_surface_raised(),
            theme::text_muted(),
            IconName::CircleCheck,
        ),
        UpdateState::Failed(msg) => (
            "Update Failed".to_string(),
            format!("Could not update: {}", msg),
            theme::bg_surface_raised(),
            theme::error(),
            IconName::Info,
        ),
        UpdateState::Idle => return None,
    })
}

/// Tooltip copy for the titlebar one-click light/dark theme polarity toggle.
pub(super) fn theme_polarity_toggle_tooltip(
    is_dark: bool,
    last_dark_preset: config::ThemePreset,
) -> String {
    if is_dark {
        format!(
            "Switch to {} (light theme · Ctrl+Shift+L)",
            config::ThemePreset::Daylight.label()
        )
    } else {
        let dark = if last_dark_preset.is_dark() {
            last_dark_preset
        } else {
            config::ThemePreset::Obsidian
        };
        format!("Switch to {} (dark theme · Ctrl+Shift+L)", dark.label())
    }
}

/// Formats the titlebar workspace/branch label and optional active-working badge.
pub(super) fn titlebar_workspace_pill_parts(
    workspace_name: &str,
    branch: Option<&str>,
    active_quarks: usize,
) -> (String, Option<String>) {
    let name = workspace_name.trim();
    let ws = if name.is_empty() { "workspace" } else { name };
    let branch_clean = branch.map(str::trim).filter(|b| !b.is_empty());
    let label = match branch_clean {
        Some(b) => format!("{ws} · {b}"),
        None => ws.to_string(),
    };
    let active_badge = (active_quarks > 0).then(|| format!("{active_quarks} active"));
    (label, active_badge)
}

/// Tooltip copy for folded Roster rail quark avatars (`<Name> · <Status>`).
pub(super) fn folded_rail_avatar_tooltip(
    display_name: &str,
    state: QuarkState,
    adopted: bool,
    enabled: bool,
) -> String {
    let status = if !adopted {
        "Catalogue"
    } else if !enabled {
        "Disabled"
    } else {
        match state {
            QuarkState::Ground => "Available",
            QuarkState::Excited => "Working",
            QuarkState::Thinking => "Thinking",
            QuarkState::Waiting => "Waiting",
            QuarkState::Blocked => "Blocked",
            QuarkState::Error => "Error",
        }
    };
    format!("{display_name} · {status} (click for details)")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn update_pill_spec_renders_pending_build_clearly_instead_of_up_to_date() {
        let (label, tip, _, _, _) = update_pill_spec(&UpdateState::PendingBuild {
            version: "0.33.59".into(),
        })
        .expect("PendingBuild must render a titlebar pill");
        assert_eq!(label, "Building v0.33.59…");
        assert!(tip.contains("0.33.59"));
        assert!(tip.contains("building"));
        assert!(update_pill_spec(&UpdateState::Idle).is_none());
    }

    #[test]
    fn theme_polarity_toggle_tooltip_names_destination_preset() {
        let to_light = theme_polarity_toggle_tooltip(true, config::ThemePreset::Nord);
        assert!(to_light.contains("Daylight Paper"));
        assert!(to_light.contains("light"));
        assert!(to_light.contains("Ctrl+Shift+L"));

        let to_dark = theme_polarity_toggle_tooltip(false, config::ThemePreset::Nord);
        assert!(to_dark.contains("Nord Frost"));
        assert!(to_dark.contains("dark"));
        assert!(to_dark.contains("Ctrl+Shift+L"));

        let fallback = theme_polarity_toggle_tooltip(false, config::ThemePreset::Daylight);
        assert!(fallback.contains("Obsidian Neutral"));
    }

    #[test]
    fn folded_rail_avatar_tooltip_surfaces_name_and_state() {
        assert_eq!(
            folded_rail_avatar_tooltip("Agy", QuarkState::Excited, true, true),
            "Agy · Working (click for details)"
        );
        assert_eq!(
            folded_rail_avatar_tooltip("Opus", QuarkState::Ground, true, false),
            "Opus · Disabled (click for details)"
        );
        assert_eq!(
            folded_rail_avatar_tooltip("Codex", QuarkState::Ground, false, true),
            "Codex · Catalogue (click for details)"
        );
    }

    #[test]
    fn titlebar_workspace_pill_parts_formats_workspace_branch_and_active_badge() {
        assert_eq!(
            titlebar_workspace_pill_parts("hadron", Some("main"), 0),
            ("hadron · main".to_string(), None)
        );
        assert_eq!(
            titlebar_workspace_pill_parts("hadron", Some("feat/ui"), 2),
            ("hadron · feat/ui".to_string(), Some("2 active".to_string()))
        );
        assert_eq!(
            titlebar_workspace_pill_parts("  ", Some("   "), 1),
            ("workspace".to_string(), Some("1 active".to_string()))
        );
    }

    #[test]
    fn github_monitor_pill_spec_surfaces_alerts_failed_runs_issues_prs_and_sync_state() {
        let remote = crate::vcs::RemoteTrackingInfo {
            remote_name: "origin".into(),
            remote_url: "https://github.com/org/repo.git".into(),
            repo_slug: Some("org/repo".into()),
            current_branch: "main".into(),
            tracking_branch: Some("origin/main".into()),
            ahead: 0,
            behind: 0,
            is_github: true,
        };
        let issue = crate::vcs::GitHubIssueInfo {
            number: 1,
            title: "Bug".into(),
            author: "alice".into(),
            state: "OPEN".into(),
            url: "https://example.invalid/issues/1".into(),
            created_at: "2026-12-14".into(),
        };
        let pr = crate::vcs::GitHubPrInfo {
            number: 2,
            title: "Fix".into(),
            author: "bob".into(),
            state: "OPEN".into(),
            url: "https://example.invalid/pull/2".into(),
            head_branch: "fix/bug".into(),
        };
        let failed_run = crate::vcs::GitHubWorkflowRunInfo {
            id: 3,
            title: "CI".into(),
            workflow_name: "CI".into(),
            head_branch: "main".into(),
            status: "completed".into(),
            conclusion: Some("failure".into()),
            event: "push".into(),
            url: "https://example.invalid/actions/runs/3".into(),
            created_at: "2026-12-14".into(),
        };
        let alert = crate::vcs::GitHubSecurityAlertInfo {
            number: 4,
            source: "Dependabot".into(),
            rule_id: "RUSTSEC-1".into(),
            severity: "high".into(),
            summary: "Vuln".into(),
            location: Some("Cargo.lock".into()),
            state: "open".into(),
            url: "https://example.invalid/security/4".into(),
            created_at: "2026-12-14".into(),
        };

        assert!(github_monitor_pill_spec(false, Some(&remote), None, None, None, None).is_none());
        assert!(github_monitor_pill_spec(true, None, None, None, None, None).is_none());

        // Before initial GitHub fetch completes -> Connected.
        let (label, _, tone, _) =
            github_monitor_pill_spec(true, Some(&remote), None, None, None, None).unwrap();
        assert_eq!(label, "GitHub: Connected");
        assert_eq!(tone, GithubPillTone::Muted);

        // After startup fetch with zero issues/PRs/alerts/failures -> Synced.
        let (label, _, tone, _) =
            github_monitor_pill_spec(true, Some(&remote), Some(&[]), Some(&[]), Some(&[]), Some(&[]))
                .unwrap();
        assert_eq!(label, "GH: Synced");
        assert_eq!(tone, GithubPillTone::Muted);

        // Open PRs alone (0 issues).
        let (label, _, tone, _) =
            github_monitor_pill_spec(true, Some(&remote), Some(&[]), Some(&[pr.clone()]), None, None)
                .unwrap();
        assert_eq!(label, "GH: 1 PR");
        assert_eq!(tone, GithubPillTone::Accent);

        // Open issues alone.
        let (label, _, _, _) =
            github_monitor_pill_spec(true, Some(&remote), Some(&[issue.clone(), issue.clone()]), Some(&[]), None, None)
                .unwrap();
        assert_eq!(label, "GH: 2 issues");

        // Open issues + open PRs combined cleanly.
        let (label, _, _, _) =
            github_monitor_pill_spec(true, Some(&remote), Some(&[issue.clone()]), Some(&[pr.clone()]), None, None)
                .unwrap();
        assert_eq!(label, "GH: 1 issue · 1 PR");

        // Failed Actions overrides issues/PRs.
        let (label, _, tone, _) = github_monitor_pill_spec(
            true,
            Some(&remote),
            Some(&[issue.clone()]),
            Some(&[pr.clone()]),
            Some(&[failed_run.clone()]),
            None,
        )
        .unwrap();
        assert_eq!(label, "GH: 1 failed");
        assert_eq!(tone, GithubPillTone::Error);

        // Security alerts override failed runs, issues, and PRs.
        let (label, _, tone, _) = github_monitor_pill_spec(
            true,
            Some(&remote),
            Some(&[issue]),
            Some(&[pr]),
            Some(&[failed_run]),
            Some(&[alert]),
        )
        .unwrap();
        assert_eq!(label, "GH: 1 alert");
        assert_eq!(tone, GithubPillTone::Error);
    }

    #[test]
    fn titlebar_pills_share_base_helper_small_icons_and_preserve_workspace_surface() {
        let src = include_str!("titlebar.rs");
        let prod = src.split("\n#[cfg(test)]\nmod tests").next().unwrap_or(src);

        for pill_id in [
            "titlebar-workspace-pill",
            "update-pill",
            "repo-monitor-pill",
            "github-monitor-pill",
        ] {
            assert!(
                prod.contains(&format!("titlebar_pill_base(\"{pill_id}\")")),
                "{pill_id} must use shared titlebar_pill_base helper"
            );
        }

        assert!(
            prod.contains(".h(px(22.0))")
                && prod.contains(".px_2()")
                && prod.contains(".rounded_full()")
                && prod.contains(".border_color(theme::hairline_border())")
                && prod.contains(".font_weight(gpui::FontWeight::SEMIBOLD)")
                && prod.contains(".gap_1()"),
            "titlebar_pill_base must standardize 22px pill height, border, spacing, and semibold typography"
        );
        assert!(
            prod.contains("Icon::new(IconName::Folder)\n                    .small()"),
            "workspace_context_pill must use .small() folder icon for parity with sibling pills"
        );
        assert!(
            !prod.contains("Icon::new(IconName::Folder)\n                    .xsmall()"),
            "workspace_context_pill must not regress to .xsmall() folder icon"
        );
        assert!(
            prod.contains(".max_w(px(260.0))") && prod.contains(".bg(theme::bg_surface())"),
            "workspace_context_pill must preserve distinct bg_surface() fill and 260px max width"
        );
    }
}
