use super::*;
use super::releases::{Release, RELEASES};
use gpui_component::ActiveTheme;

/// Formats `PID` and optional non-zero `PPID` for the Process Manager metadata strip.
pub(super) fn format_pid_ppid_badge(pid: u32, ppid: Option<u32>) -> String {
    match ppid.filter(|&p| p > 0) {
        Some(ppid) => format!("PID {pid} · PPID {ppid}"),
        None => format!("PID {pid}"),
    }
}

/// Returns whether a child subprocess row has a visible parent PID in the active list
/// so it can be visually indented beneath its parent.
pub(super) fn is_child_subprocess_row(
    row: &crate::model::ProcessRow,
    visible_pids: &std::collections::HashSet<u32>,
) -> bool {
    row.kind == crate::model::ProcessKind::Subprocess
        && row
            .ppid
            .is_some_and(|ppid| ppid > 0 && row.pid != Some(ppid) && visible_pids.contains(&ppid))
}

/// Semantic `(bg, border, fg)` colors for a Process Manager row's status pill.
pub(super) fn process_status_palette(
    kind: crate::model::ProcessKind,
    status: &str,
    quark_state: Option<(QuarkState, bool, bool, bool)>,
) -> (gpui::Hsla, gpui::Hsla, gpui::Hsla) {
    use crate::model::ProcessKind;
    let accent = |base: gpui::Rgba| {
        (
            gpui::Hsla::from(base.opacity(0.14)),
            gpui::Hsla::from(base.opacity(0.42)),
            gpui::Hsla::from(base),
        )
    };
    let neutral = || {
        (
            gpui::Hsla::from(theme::bg_base()),
            theme::hairline_border(),
            gpui::Hsla::from(theme::text_muted()),
        )
    };

    match kind {
        ProcessKind::Chamber | ProcessKind::Subprocess => accent(theme::success()),
        ProcessKind::Gluon | ProcessKind::Terminal => {
            if status == "Running" {
                accent(theme::success())
            } else {
                accent(theme::error())
            }
        }
        ProcessKind::Quark => match quark_state {
            Some((state, adopted, enabled, has_activity)) => {
                if !enabled {
                    let _ = adopted;
                    neutral()
                } else {
                    let effective = effective_presence_state(state, adopted, enabled, has_activity);
                    match effective {
                        QuarkState::Excited | QuarkState::Thinking => accent(theme::accent()),
                        QuarkState::Waiting => accent(theme::info()),
                        QuarkState::Blocked => accent(theme::warning()),
                        QuarkState::Error => accent(theme::error()),
                        QuarkState::Ground => accent(theme::success()),
                    }
                }
            }
            None => neutral(),
        },
    }
}

fn process_chip_with_tooltip(
    id: impl Into<gpui::ElementId>,
    label: &'static str,
    tip: &'static str,
) -> gpui::Stateful<gpui::Div> {
    widgets::chip_button(id)
        .child(label)
        .tooltip(move |window, cx| Tooltip::new(tip).build(window, cx))
}

fn process_primary_chip_with_tooltip(
    id: impl Into<gpui::ElementId>,
    label: &'static str,
    tip: &'static str,
) -> gpui::Stateful<gpui::Div> {
    process_chip_with_tooltip(id, label, tip)
        .bg(theme::accent_soft())
        .border_color(theme::accent().opacity(0.45))
        .text_color(theme::accent())
        .hover(|s| s.bg(theme::accent().opacity(0.22)).text_color(theme::accent()))
}

fn process_destructive_chip_with_tooltip(
    id: impl Into<gpui::ElementId>,
    label: &'static str,
    tip: &'static str,
) -> gpui::Stateful<gpui::Div> {
    process_chip_with_tooltip(id, label, tip)
        .bg(theme::danger_soft())
        .border_color(theme::error().opacity(0.45))
        .text_color(theme::error())
        .hover(|s| s.bg(theme::error().opacity(0.22)).text_color(theme::error()))
}

fn summary_metric_chip(
    text: String,
    fg: gpui::Hsla,
    bg: gpui::Hsla,
    border: gpui::Hsla,
) -> gpui::Div {
    div()
        .px_2p5()
        .py_1()
        .rounded_full()
        .bg(bg)
        .border_1()
        .border_color(border)
        .text_xs()
        .font_weight(gpui::FontWeight::MEDIUM)
        .text_color(fg)
        .child(text)
}

impl super::Chamber {
    /// The completion card: rows floating just above the message box, spanning the
    /// input's full width. It is a normal render-tree descendant — `.absolute()`
    /// with `.bottom(100%)` inside the input area's `.relative()` wrapper — so it
    /// draws *upward* and stays inside the window, unlike the fork's `deferred()`
    /// menu that painted off the bottom edge (`completion-menu-draws-out-of-bounds`).
    pub(super) fn completion_card_overlay(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let card = self.completion.as_ref();
        let mut list = v_flex()
            .id("completion-card-list")
            .flex_1()
            .min_h_0()
            .max_h(px(280.0))
            .overflow_y_scroll()
            .track_scroll(&self.completion_scroll)
            .p_1()
            .gap_1();

        if let Some(card) = card {
            let sel = card.selected.min(card.candidates.len().saturating_sub(1));
            for (i, cand) in card.candidates.iter().enumerate() {
                let selected = i == sel;
                let label = cand.label.clone();
                let detail = cand.detail.clone();
                let is_ignored = cand.is_ignored;
                let label_color = if is_ignored {
                    theme::text_muted()
                } else {
                    theme::text()
                };

                let left_content = if let Some(stripped) = label.strip_prefix("📄 ") {
                    h_flex()
                        .items_center()
                        .gap_1p5()
                        .child(
                            gpui::img(crate::symbols::file_icon_path(stripped))
                                .size_3p5()
                                .flex_none()
                                .when(is_ignored, |img| img.opacity(0.55)),
                        )
                        .child(
                            div()
                                .text_sm()
                                .text_color(label_color)
                                .when(is_ignored, |d| d.italic())
                                .child(stripped.to_string()),
                        )
                } else if let Some(stripped) = label.strip_prefix("📁 ") {
                    h_flex()
                        .items_center()
                        .gap_1p5()
                        .child(
                            gpui::img(crate::symbols::folder_icon_path(stripped, false))
                                .size_3p5()
                                .flex_none()
                                .when(is_ignored, |img| img.opacity(0.55)),
                        )
                        .child(
                            div()
                                .text_sm()
                                .text_color(label_color)
                                .when(is_ignored, |d| d.italic())
                                .child(stripped.to_string()),
                        )
                } else if label.starts_with('@') {
                    h_flex()
                        .items_center()
                        .gap_1p5()
                        .child(Icon::new(IconName::Bot).small().text_color(theme::accent()))
                        .child(div().text_sm().text_color(theme::text()).child(label))
                } else if label.starts_with('/') {
                    h_flex()
                        .items_center()
                        .gap_1p5()
                        .child(Icon::new(IconName::SquareTerminal).small().text_color(theme::text_muted()))
                        .child(div().text_sm().text_color(theme::text()).child(label))
                } else if cand.detail == "Session" {
                    h_flex()
                        .items_center()
                        .gap_1p5()
                        .child(Icon::new(IconName::Inbox).small().text_color(theme::text_muted()))
                        .child(div().text_sm().text_color(theme::text()).child(label))
                } else {
                    h_flex()
                        .items_center()
                        .gap_1p5()
                        .child(div().text_sm().text_color(theme::text()).child(label))
                };

                list = list.child(
                    div()
                        .id(("completion-row", i))
                        .flex()
                        .justify_between()
                        .items_center()
                        .px_2()
                        .py_1()
                        .rounded_md()
                        .when(selected, |s| s.bg(theme::glass_highlight()))
                        .hover(|s| s.bg(theme::glass_highlight()))
                        .child(left_content)
                        .child(
                            div()
                                .text_xs()
                                .text_color(theme::text_muted())
                                .when(is_ignored, |d| d.italic())
                                .child(detail),
                        )
                        .on_click(cx.listener(move |this, _, window, cx| {
                            if let Some(c) = this.completion.as_mut() {
                                c.selected = i;
                            }
                            this.accept_completion(window, cx);
                        })),
                );
            }
        }

        h_flex()
            .id("completion-card")
            .absolute()
            .bottom(gpui::relative(1.0))
            .left_0()
            .right_0()
            .mb_2()
            .occlude()
            .max_h(px(280.0))
            .bg(theme::bg_elevated())
            .border_1()
            .border_color(theme::glass_highlight())
            .rounded_xl()
            .overflow_hidden()
            .child(list)
            .vertical_scrollbar(&self.completion_scroll)
    }

    /// The non-blocking permission toast: when a quark is waiting on the human,
    /// a banner drops in with Approve / Deny. `None` when nothing is pending.
    pub(super) fn permission_toast(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let pending = self.view.pending_permission.as_ref()?;
        let text = format!(
            "{} wants to: {} ({:?})",
            pending.quark.as_str(),
            pending.description,
            pending.risk,
        );
        Some(
            v_flex()
                .flex_none()
                .mx_4()
                .mt_2()
                .px_3()
                .py_2()
                .gap_2()
                .rounded_lg()
                .bg(theme::bg_surface_raised())
                .child(
                    h_flex()
                        .items_center()
                        .gap_2()
                        .child(
                            Icon::new(IconName::TriangleAlert)
                                .small()
                                .text_color(theme::warning()),
                        )
                        .child(div().text_sm().text_color(theme::text()).child(text)),
                )
                // Buttons on their own row, right-aligned — the question and the
                // choices no longer fight for the same line.
                // Outline variants carry the answer's severity: green to approve,
                // amber for the remembered/always-on choice, red to deny.
                .child(
                    h_flex()
                        .justify_end()
                        .gap_2()
                        .child(
                            Button::new("perm-approve")
                                .outline()
                                .success()
                                .label("Approve")
                                .on_click(
                                    cx.listener(|this, _, _, cx| this.answer_permission(true, cx)),
                                ),
                        )
                        // "Always allow" remembers this (quark, op) so Auto mode won't ask again.
                        .child(
                            Button::new("perm-always")
                                .outline()
                                .warning()
                                .label("Always allow")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.answer_permission_remember(cx)
                                })),
                        )
                        .child(
                            Button::new("perm-deny")
                                .outline()
                                .danger()
                                .label("Deny")
                                .on_click(
                                    cx.listener(|this, _, _, cx| this.answer_permission(false, cx)),
                                ),
                        ),
                ),
        )
    }

    /// The "gluon stopped" banner: the swarm daemon holds `gluon.lock` exclusively,
    /// so no quark can take a turn while it's down — a critical, easy-to-miss event
    /// (a human staring at an idle chat has no other signal). Set on the
    /// running→stopped edge by the 400ms reload tick (`app::reload::reload_if_changed`),
    /// cleared on stopped→running or manual dismiss. Same non-blocking toast pattern
    /// as [`Self::permission_toast`], just a distinct (red) severity color.
    pub(super) fn gluon_stopped_toast(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        if !self.gluon_stopped_notice {
            return None;
        }
        Some(
            v_flex()
                .flex_none()
                .mx_4()
                .mt_2()
                .px_3()
                .py_2()
                .gap_2()
                .rounded_lg()
                .bg(theme::bg_surface_raised())
                .border_1()
                .border_color(theme::error())
                .child(
                    h_flex()
                        .justify_between()
                        .items_center()
                        .gap_2()
                        .child(
                            h_flex()
                                .items_center()
                                .gap_2()
                                .child(
                                    Icon::new(IconName::TriangleAlert)
                                        .small()
                                        .text_color(theme::error()),
                                )
                                .child(
                                    div()
                                        .text_sm()
                                        .text_color(theme::text())
                                        .child("Gluon stopped — no quark can take a turn until it's restarted."),
                                ),
                        )
                        .child(
                            h_flex()
                                .items_center()
                                .gap_1p5()
                                .child(
                                    text_button("gluon-stopped-restart", "Restart").on_click(
                                        cx.listener(|this, _, _, cx| {
                                            this.restart_gluon_daemon(cx);
                                        }),
                                    ),
                                )
                                .child(
                                    text_button("gluon-stopped-dismiss", "Dismiss").on_click(
                                        cx.listener(|this, _, _, cx| {
                                            this.gluon_stopped_notice = false;
                                            cx.notify();
                                        }),
                                    ),
                                ),
                        ),
                ),
        )
    }

    /// Floating non-blocking toast notification stack.
    pub(super) fn render_toasts(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        if self.toast_manager.is_empty() {
            return None;
        }

        let toasts: Vec<_> = self.toast_manager.iter().cloned().collect();

        Some(
            v_flex()
                .absolute()
                .top_12()
                .right_6()
                .gap_2()
                .items_end()
                .max_w(px(380.0))
                .children(toasts.into_iter().map(|t| {
                    let toast_id = t.id;
                    let (icon, border_color, icon_color) = match t.kind {
                        toasts::ToastKind::Success => (IconName::CircleCheck, theme::success(), theme::success()),
                        toasts::ToastKind::Info => (IconName::Info, theme::info(), theme::info()),
                        toasts::ToastKind::Warning => (IconName::Info, theme::warning(), theme::warning()),
                        toasts::ToastKind::Error => (IconName::WindowClose, theme::error(), theme::error()),
                    };

                    h_flex()
                        .id(("toast", toast_id))
                        .max_w_full()
                        .overflow_hidden()
                        .items_center()
                        .justify_between()
                        .gap_3()
                        .px_3()
                        .py_2()
                        .rounded_lg()
                        .bg(theme::bg_surface_raised())
                        .border_1()
                        .border_color(border_color.opacity(0.4))
                        .child(
                            h_flex()
                                .flex_1()
                                .min_w_0()
                                .items_center()
                                .gap_2()
                                .child(
                                    Icon::new(icon)
                                        .size(px(14.0))
                                        .flex_shrink_0()
                                        .text_color(icon_color),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .text_xs()
                                        .line_height(gpui::relative(1.35))
                                        .text_color(theme::text())
                                        .child(t.message),
                                ),
                        )
                        .child(
                            div()
                                .id(("toast-dismiss", toast_id))
                                .flex_shrink_0()
                                .cursor_pointer()
                                .p_1()
                                .rounded_md()
                                .hover(|h| h.bg(theme::bg_elevated()))
                                .child(
                                    Icon::new(IconName::WindowClose)
                                        .size(px(11.0))
                                        .text_color(theme::text_muted()),
                                )
                                .on_click(cx.listener(move |this, _, _window, cx| {
                                    this.dismiss_toast(toast_id, cx);
                                })),
                        )
                })),
        )
    }

    /// The About dialog. Every value here is read from the build, not typed in: the
    /// version comes from the crate's own manifest, so it cannot drift from what
    /// shipped.
    pub(super) fn about_overlay(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let close = cx.listener(|this, _, _, cx| {
            this.about_open = false;
            cx.notify();
        });

        let adopted = self.view.roster.iter().filter(|r| r.adopted).count();
        let available = self.view.roster.len().saturating_sub(adopted);
        let workspace = crate::vcs::repo_root_of(&self.path)
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| crate::vcs::repo_root_of(&self.path).to_string_lossy().to_string());

        // Signature brand motif: the four quark energies as a small constellation of dots,
        // echoing the field's corner glows.
        let quark_dots = h_flex().gap_1p5().items_center().children(
            theme::quark_constellation_colors()
                .into_iter()
                .map(|c| div().size(px(9.0)).rounded_full().bg(c).into_any_element()),
        );

        div()
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .bg(theme::backdrop_scrim())
            .on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.about_open = false;
                    cx.notify();
                }),
            )
            .child(
                v_flex()
                    .occlude()
                    .w(px(420.0))
                    .p_5()
                    .gap_4()
                    .rounded(INNER_RADIUS)
                    .bg(theme::glass_card())
                    .border_1()
                    .border_color(theme::glass_highlight())
                    .on_mouse_down(gpui::MouseButton::Left, |_, _, _| {}) // swallow inner clicks
                    .child(
                        h_flex()
                            .items_center()
                            .gap_3()
                            .child(quark_dots)
                            .child(
                                div()
                                    .text_xl()
                                    .font_weight(gpui::FontWeight::BOLD)
                                    .text_color(theme::text())
                                    .child("Hadron"),
                            ),
                    )
                    .child(
                        div()
                            .text_sm()
                            .text_color(theme::text_secondary())
                            .child("A multi-agent operating system. Quarks take turns in one shared workspace, on one shared field."),
                    )
                    .child(
                        v_flex()
                            .gap_1p5()
                            .child(panel_eyebrow("BUILD"))
                            .child(kv_row("Version", env!("CARGO_PKG_VERSION")))
                            .child(kv_row("Licence", "Apache-2.0"))
                            .child(kv_row("Workspace", workspace))
                            .child(kv_row(
                                "Quarks",
                                format!("{adopted} adopted · {available} available"),
                            )),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme::text_muted())
                            .child("Built on GPUI (Zed) and gpui-component (Longbridge), and speaks the Agent Client Protocol."),
                    )
                    .child(
                        widgets::chip_button("about-close")
                            .self_end()
                            .px_3()
                            .py_1()
                            .child("Close")
                            .on_click(close),
                    ),
            )
    }

    /// True while the running build is newer than the last Changelog the human opened.
    /// Pure over in-memory prefs, so it is safe to call from render.
    pub(in crate::app) fn has_unread_changelog(&self) -> bool {
        crate::config::has_unread_changelog_version(
            self.prefs.last_seen_changelog_version.as_deref(),
            env!("CARGO_PKG_VERSION"),
        )
    }

    /// Open the Changelog overlay and mark the running version as seen. The single entry
    /// point for every "Changelog" affordance (app menu, F10 menu, selector version chip);
    /// the prefs write goes through [`Self::save_prefs_in_background`], never the UI thread.
    pub(in crate::app) fn open_changelog(&mut self, cx: &mut Context<Self>) {
        self.changelog_open = true;
        if self.has_unread_changelog() {
            self.prefs.last_seen_changelog_version = crate::config::merge_max_version(
                self.prefs.last_seen_changelog_version.as_deref(),
                Some(env!("CARGO_PKG_VERSION")),
            );
            self.save_prefs_in_background(cx);
        }
        cx.notify();
    }

    /// The Changelog overlay modal displaying release history back to v0.1.0.
    pub(super) fn changelog_overlay(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let render_section = |release: &'static Release| {
            let mut sec = v_flex().w_full().gap_2().pb_4().border_b_1().border_color(theme::border());

            let mut header = h_flex().w_full().items_center().gap_2();
            header = header.child(
                div()
                    .text_base()
                    .font_weight(gpui::FontWeight::BOLD)
                    .text_color(theme::text())
                    .child(format!("v{}", release.version)),
            );
            header = header.child(match release.date {
                Some(date) => div()
                    .text_xs()
                    .text_color(theme::text_muted())
                    .child(date),
                None => div()
                    .px_2()
                    .py_0p5()
                    .rounded_full()
                    .bg(theme::accent_soft())
                    .text_xs()
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(theme::accent())
                    .child("Unreleased"),
            });
            sec = sec.child(header);

            let render_group = |title: &'static str, items: &[&'static str]| {
                if items.is_empty() {
                    return None;
                }
                let mut grp = v_flex().w_full().gap_1();
                grp = grp.child(
                    div()
                        .text_xs()
                        .font_weight(gpui::FontWeight::BOLD)
                        .text_color(theme::text_secondary())
                        .child(title),
                );
                for item in items {
                    grp = grp.child(
                        h_flex()
                            .w_full()
                            .gap_2()
                            .items_start()
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .text_xs()
                                    .line_height(gpui::relative(1.4))
                                    .text_color(theme::text_muted())
                                    .child("•"),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_xs()
                                    .line_height(gpui::relative(1.4))
                                    .text_color(theme::text())
                                    .child(*item),
                            ),
                    );
                }
                Some(grp)
            };

            if let Some(grp) = render_group("Added", release.added) {
                sec = sec.child(grp);
            }
            if let Some(grp) = render_group("Changed", release.changed) {
                sec = sec.child(grp);
            }
            if let Some(grp) = render_group("Fixed", release.fixed) {
                sec = sec.child(grp);
            }

            sec
        };

        div()
            .id("changelog-backdrop")
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .bg(theme::backdrop_scrim())
            .on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.changelog_open = false;
                    cx.notify();
                }),
            )
            .child(
                v_flex()
                    .occlude()
                    .w(px(580.0))
                    .max_w(gpui::relative(0.9))
                    .max_h(px(620.0))
                    .p_5()
                    .gap_4()
                    .rounded(INNER_RADIUS)
                    .bg(theme::glass_card())
                    .border_1()
                    .border_color(theme::glass_highlight())
                    .on_mouse_down(gpui::MouseButton::Left, |_, _, _| {})
                    .child(
                        h_flex()
                            .items_center()
                            .justify_between()
                            .child(
                                h_flex()
                                    .items_center()
                                    .gap_2p5()
                                    .child(
                                        div()
                                            .text_xl()
                                            .font_weight(gpui::FontWeight::BOLD)
                                            .text_color(theme::text())
                                            .child("Changelog"),
                                    )
                                    .child(
                                        div()
                                            .px_2()
                                            .py_0p5()
                                            .rounded_full()
                                            .bg(theme::bg_surface_raised())
                                            .text_xs()
                                            .font_weight(gpui::FontWeight::MEDIUM)
                                            .text_color(theme::text_muted())
                                            .child(format!("v{}", env!("CARGO_PKG_VERSION"))),
                                    ),
                            )
                            .child(
                                widgets::chip_button("changelog-close-icon")
                                    .justify_center()
                                    .size(px(24.0))
                                    .px_0()
                                    .py_0()
                                    .rounded_full()
                                    .tooltip(|window, cx| {
                                        Tooltip::new("Close (Esc)").build(window, cx)
                                    })
                                    .child(Icon::new(IconName::Close).xsmall())
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.changelog_open = false;
                                        cx.notify();
                                    })),
                            ),
                    )
                    .child(modal_scroll_viewport(
                        "changelog-list",
                        px(460.0),
                        None,
                        v_flex()
                            .w_full()
                            .gap_4()
                            .children(RELEASES.iter().map(render_section)),
                    ))
                    .child(
                        h_flex()
                            .justify_end()
                            .child(
                                widgets::chip_button("changelog-close")
                                    .px_3()
                                    .py_1()
                                    .child("Close")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.changelog_open = false;
                                        cx.notify();
                                    })),
                            ),
                    ),
            )
    }

    /// Scrollable Keyboard Shortcuts legend modal (`Ctrl+/` / `Cmd+/`), rendered from
    /// the SSOT [`crate::app::SHORTCUT_GROUPS`] catalogue.
    pub(super) fn shortcuts_overlay(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let mono_font = cx.theme().mono_font_family.clone();

        let render_group = |group: &'static crate::app::ShortcutGroup| {
            let mut rows = v_flex()
                .w_full()
                .rounded_lg()
                .bg(theme::bg_surface())
                .border_1()
                .border_color(theme::hairline_border())
                .overflow_hidden();

            for (ix, entry) in group.entries.iter().enumerate() {
                let row = h_flex()
                    .w_full()
                    .items_center()
                    .justify_between()
                    .gap_3()
                    .px_3()
                    .py_2()
                    .when(ix > 0, |d| d.border_t_1().border_color(theme::hairline_border()))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_sm()
                            .text_color(theme::text())
                            .child(entry.description),
                    )
                    .child(
                        gpui_component::kbd::Kbd::label(entry.keys)
                            .outline()
                            .px_2()
                            .py_0p5()
                            .rounded_md()
                            .bg(theme::bg_surface_raised())
                            .border_color(theme::hairline_border())
                            .font_family(mono_font.clone())
                            .text_color(theme::text_secondary()),
                    );
                rows = rows.child(row);
            }

            v_flex()
                .w_full()
                .gap_1p5()
                .child(panel_eyebrow(group.title))
                .child(rows)
        };

        div()
            .id("shortcuts-backdrop")
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .bg(theme::backdrop_scrim())
            .on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.shortcuts_open = false;
                    cx.notify();
                }),
            )
            .child(
                v_flex()
                    .occlude()
                    .w(px(620.0))
                    .max_w(gpui::relative(0.9))
                    .max_h(px(620.0))
                    .p_5()
                    .gap_4()
                    .rounded(INNER_RADIUS)
                    .bg(theme::glass_card())
                    .border_1()
                    .border_color(theme::hairline_border())
                    .on_mouse_down(gpui::MouseButton::Left, |_, _, _| {})
                    .child(
                        h_flex()
                            .items_center()
                            .justify_between()
                            .child(
                                h_flex()
                                    .items_center()
                                    .gap_2p5()
                                    .child(
                                        div()
                                            .text_xl()
                                            .font_weight(gpui::FontWeight::BOLD)
                                            .text_color(theme::text())
                                            .child("Keyboard Shortcuts"),
                                    )
                                    .child(
                                        gpui_component::kbd::Kbd::label("Ctrl+/")
                                            .outline()
                                            .px_2()
                                            .py_0p5()
                                            .rounded_md()
                                            .bg(theme::bg_surface_raised())
                                            .border_color(theme::hairline_border())
                                            .font_family(mono_font.clone())
                                            .text_color(theme::text_secondary()),
                                    ),
                            )
                            .child(
                                widgets::chip_button("shortcuts-close-icon")
                                    .justify_center()
                                    .size(px(24.0))
                                    .px_0()
                                    .py_0()
                                    .rounded_full()
                                    .tooltip(|window, cx| {
                                        Tooltip::new("Close (Esc)").build(window, cx)
                                    })
                                    .child(Icon::new(IconName::Close).xsmall())
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.shortcuts_open = false;
                                        cx.notify();
                                    })),
                            ),
                    )
                    .child(modal_scroll_viewport(
                        "shortcuts-list",
                        px(460.0),
                        None,
                        v_flex()
                            .w_full()
                            .gap_4()
                            .children(crate::app::SHORTCUT_GROUPS.iter().map(render_group)),
                    ))
                    .child(
                        h_flex()
                            .items_center()
                            .justify_between()
                            .child(
                                h_flex()
                                    .items_center()
                                    .gap_1p5()
                                    .text_xs()
                                    .text_color(theme::text_muted())
                                    .child("Press")
                                    .child(
                                        gpui_component::kbd::Kbd::label("Esc")
                                            .outline()
                                            .px_1p5()
                                            .py_0p5()
                                            .rounded_md()
                                            .bg(theme::bg_surface_raised())
                                            .border_color(theme::hairline_border())
                                            .font_family(mono_font.clone())
                                            .text_color(theme::text_secondary()),
                                    )
                                    .child("or")
                                    .child(
                                        gpui_component::kbd::Kbd::label("Ctrl+/")
                                            .outline()
                                            .px_1p5()
                                            .py_0p5()
                                            .rounded_md()
                                            .bg(theme::bg_surface_raised())
                                            .border_color(theme::hairline_border())
                                            .font_family(mono_font.clone())
                                            .text_color(theme::text_secondary()),
                                    )
                                    .child("to close"),
                            )
                            .child(
                                widgets::chip_button("shortcuts-close")
                                    .px_3()
                                    .py_1()
                                    .child("Close")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.shortcuts_open = false;
                                        cx.notify();
                                    })),
                            ),
                    ),
            )
    }

    /// Live rows for the Process Manager overlay: Chamber UI, Gluon daemon,
    /// adopted quark seats, active PTY terminals, and child subprocesses.
    pub(super) fn resolve_running_processes(&self) -> Vec<crate::model::ProcessRow> {
        let terminals: Vec<(usize, String, Option<u32>)> = self
            .terminals
            .iter()
            .enumerate()
            .map(|(ix, t)| {
                let pid = t.term.as_ref().and_then(|pty| pty.process_id());
                (ix, t.title.clone(), pid)
            })
            .collect();
        crate::model::build_full_process_rows(
            std::process::id(),
            self.last_gluon_running,
            self.last_gluon_pid,
            &self.view.roster,
            &terminals,
            &self.last_hadron_processes,
        )
    }

    /// The Process Manager overlay: a dim backdrop (click to dismiss) behind a card
    /// listing the Chamber UI, Gluon daemon, adopted quark seats, PTY terminals, and
    /// child subprocesses with live OS PID/PPID/RSS telemetry and lifecycle controls.
    pub(super) fn process_overlay(&self, cx: &mut Context<Self>) -> impl IntoElement {
        use crate::model::{ProcessKind, ProcessSection};

        let mono_font = cx.theme().mono_font_family.clone();
        let all_rows = self.resolve_running_processes();
        let now = chrono::Utc::now();

        let live_total_count = all_rows
            .iter()
            .filter(|r| r.section == ProcessSection::LiveProcess)
            .count();
        let standby_total_count = all_rows.len().saturating_sub(live_total_count);
        let active_seats_count = self
            .view
            .roster
            .iter()
            .filter(|r| r.adopted && r.enabled)
            .count();
        let excited_count = self
            .view
            .roster
            .iter()
            .filter(|r| {
                r.adopted
                    && r.enabled
                    && (matches!(r.state, QuarkState::Excited | QuarkState::Thinking)
                        || self
                            .last_live_activities
                            .get(&r.id)
                            .and_then(|a| a.as_ref())
                            .is_some())
            })
            .count();
        let subprocess_count = all_rows
            .iter()
            .filter(|r| matches!(r.kind, ProcessKind::Terminal | ProcessKind::Subprocess))
            .count();
        let total_rss_bytes: u64 = all_rows.iter().filter_map(|r| r.rss_bytes).sum();
        let restartable_acp_ids: Vec<String> = all_rows
            .iter()
            .filter(|r| r.kind == ProcessKind::Quark && r.can_restart)
            .map(|r| r.id.clone())
            .collect();

        let filter_bar = widgets::capsule_tab_bar("processes-filter-bar").children(
            ProcessFilter::ALL.into_iter().enumerate().map(|(ix, filter)| {
                let is_selected = self.process_filter == filter;
                let count = filter.count(&all_rows);
                widgets::capsule_tab_pill(("processes-filter-pill", ix), is_selected)
                    .px_2p5()
                    .py_0p5()
                    .child(format!("{} ({count})", filter.label()))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.process_filter = filter;
                        cx.notify();
                    }))
            }),
        );

        let filtered_rows: Vec<_> = all_rows
            .into_iter()
            .filter(|r| self.process_filter.matches(r))
            .collect();

        let visible_pids: std::collections::HashSet<u32> =
            filtered_rows.iter().filter_map(|r| r.pid).collect();

        let (live_rows, standby_rows): (Vec<_>, Vec<_>) = filtered_rows
            .into_iter()
            .partition(|r| r.section == ProcessSection::LiveProcess);

        let sections = [
            (
                format!("LIVE OS PROCESSES ({})", live_rows.len()),
                live_rows,
            ),
            (
                format!(
                    "STANDBY QUARK SEATS ({}) — NO ACTIVE OS PROCESS",
                    standby_rows.len()
                ),
                standby_rows,
            ),
        ];

        let mut list = v_flex().gap_2().w_full();
        let mut rendered_any = false;
        for (section_title, section_rows) in sections {
            if section_rows.is_empty() {
                continue;
            }
            rendered_any = true;
            list = list.child(
                div()
                    .pt_1()
                    .px_1()
                    .text_size(px(10.0))
                    .font_weight(gpui::FontWeight::BOLD)
                    .text_color(theme::text_muted())
                    .child(section_title),
            );
            for row in section_rows {
                let is_child_subproc = is_child_subprocess_row(&row, &visible_pids);
                let roster_row = (row.kind == ProcessKind::Quark)
                    .then(|| self.view.roster.iter().find(|r| r.id == row.id))
                    .flatten();
                let activity = self.last_live_activities.get(&row.id).and_then(|a| a.as_ref());
                let is_gating = row.kind == ProcessKind::Quark
                    && self
                        .last_gate_activities
                        .iter()
                        .any(|g| g.quark.as_str() == row.id);

                let (dot, status_label) = match row.kind {
                    ProcessKind::Chamber | ProcessKind::Subprocess => {
                        (theme::halo_idle(), row.status.clone())
                    }
                    ProcessKind::Gluon | ProcessKind::Terminal => {
                        if row.status == "Running" {
                            (theme::halo_idle(), "Running".to_string())
                        } else {
                            (theme::halo_error(), "Stopped".to_string())
                        }
                    }
                    ProcessKind::Quark => {
                        if let Some(r) = roster_row {
                            let effective_state = effective_presence_state(
                                r.state,
                                r.adopted,
                                r.enabled,
                                activity.is_some(),
                            );
                            if r.enabled {
                                (
                                    theme::halo_dot(effective_state),
                                    theme::presence_label(effective_state).to_string(),
                                )
                            } else if !r.adopted {
                                (theme::presence_disabled().into(), "available".to_string())
                            } else {
                                (theme::presence_disabled().into(), "disabled".to_string())
                            }
                        } else {
                            (theme::presence_disabled().into(), row.status.clone())
                        }
                    }
                };
                let (status_bg, status_border, status_fg) = process_status_palette(
                    row.kind,
                    &row.status,
                    roster_row.map(|r| (r.state, r.adopted, r.enabled, activity.is_some())),
                );

                let avatar_or_icon = match row.kind {
                    ProcessKind::Chamber => div()
                        .flex()
                        .flex_shrink_0()
                        .items_center()
                        .justify_center()
                        .size(px(28.0))
                        .rounded_full()
                        .bg(theme::bg_surface_raised())
                        .border_1()
                        .border_color(theme::hairline_border())
                        .text_color(theme::accent())
                        .child(Icon::new(IconName::WindowMaximize).small())
                        .into_any_element(),
                    ProcessKind::Gluon => div()
                        .flex()
                        .flex_shrink_0()
                        .items_center()
                        .justify_center()
                        .size(px(28.0))
                        .rounded_full()
                        .bg(theme::bg_surface_raised())
                        .border_1()
                        .border_color(theme::hairline_border())
                        .text_color(theme::accent())
                        .child(Icon::new(IconName::Cpu).small())
                        .into_any_element(),
                    ProcessKind::Terminal => div()
                        .flex()
                        .flex_shrink_0()
                        .items_center()
                        .justify_center()
                        .size(px(28.0))
                        .rounded_full()
                        .bg(theme::bg_surface_raised())
                        .border_1()
                        .border_color(theme::hairline_border())
                        .text_color(theme::text_secondary())
                        .child(Icon::new(IconName::SquareTerminal).small())
                        .into_any_element(),
                    ProcessKind::Subprocess => div()
                        .flex()
                        .flex_shrink_0()
                        .items_center()
                        .justify_center()
                        .size(px(28.0))
                        .rounded_full()
                        .bg(theme::bg_surface_raised())
                        .border_1()
                        .border_color(theme::hairline_border())
                        .text_color(theme::text_muted())
                        .child(Icon::new(IconName::Network).small())
                        .into_any_element(),
                    ProcessKind::Quark => {
                        let resolved = self.resolve_identity(&row.id);
                        identity_avatar(&resolved, 28.0).into_any_element()
                    }
                };

                let transport_code = match row.kind {
                    ProcessKind::Chamber => "UI",
                    ProcessKind::Gluon => "DAEMON",
                    ProcessKind::Terminal => "PTY",
                    ProcessKind::Subprocess => "CHILD",
                    ProcessKind::Quark => roster_row.map(|r| r.transport.code()).unwrap_or("SEAT"),
                };

                let model_label = roster_row
                    .map(|r| r.model_label())
                    .filter(|m| !m.is_empty());

                let is_orchestrator = roster_row
                    .is_some_and(|r| r.adopted && r.flavor == Some(hadron_lattice::Flavor::Orchestrator));

                let pid_badge = row.pid.map(|pid| format_pid_ppid_badge(pid, row.ppid));
                let rss_badge = row
                    .rss_bytes
                    .filter(|&b| b > 0)
                    .map(hadron_lattice::sys::format_rss);

                let subtitle = match row.kind {
                    ProcessKind::Chamber => row
                        .command
                        .clone()
                        .filter(|s| !s.is_empty())
                        .or_else(|| Some("Hadron Chamber GPUI desktop host".to_string())),
                    ProcessKind::Gluon => activity
                        .map(|a| a.detail.trim().to_string())
                        .filter(|s| !s.is_empty())
                        .or_else(|| row.command.clone().filter(|s| !s.is_empty()))
                        .or_else(|| {
                            Some(if row.enabled {
                                "Swarm Engine, Router & Merge Gate".to_string()
                            } else {
                                "Daemon process not running".to_string()
                            })
                        }),
                    ProcessKind::Terminal | ProcessKind::Subprocess => {
                        row.command.clone().filter(|s| !s.is_empty())
                    }
                    ProcessKind::Quark => {
                        if is_gating {
                            Some("Running Merge Gate verification...".to_string())
                        } else if let Some(act) = activity {
                            let elapsed = act
                                .started
                                .or(Some(act.at))
                                .map(|st| (now - st).num_seconds().max(0))
                                .unwrap_or(0);
                            let detail = act.detail.trim();
                            let label = if detail.is_empty() { "thinking" } else { detail };
                            Some(format!("{label} ({elapsed}s)"))
                        } else {
                            row.command.clone().filter(|s| !s.is_empty())
                        }
                    }
                };

                let mut row_actions = h_flex().items_center().flex_shrink_0().gap_1p5();
                match row.kind {
                    ProcessKind::Chamber => {}
                    ProcessKind::Gluon => {
                        let start_btn = if row.enabled {
                            process_chip_with_tooltip(
                                "proc-restart-gluon",
                                "Restart",
                                "Restart the hadron-gluon daemon",
                            )
                        } else {
                            process_primary_chip_with_tooltip(
                                "proc-restart-gluon",
                                "Start",
                                "Start the hadron-gluon daemon",
                            )
                        };
                        row_actions = row_actions.child(
                            start_btn.on_click(cx.listener(|this, _, _, cx| {
                                this.restart_gluon_daemon(cx);
                            })),
                        );
                        if row.can_stop_or_kill {
                            row_actions = row_actions.child(
                                process_destructive_chip_with_tooltip(
                                    "proc-stop-gluon",
                                    "Stop",
                                    "Stop the hadron-gluon daemon",
                                )
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.stop_gluon_daemon(cx);
                                })),
                            );
                        }
                    }
                    ProcessKind::Quark => {
                        if row.can_stop_or_kill {
                            let id = row.id.clone();
                            row_actions = row_actions.child(
                                process_destructive_chip_with_tooltip(
                                    SharedString::from(format!("proc-stop-{}", row.id)),
                                    "Stop",
                                    "Interrupt and reboot active quark turn",
                                )
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.reboot_quark(&id, cx);
                                })),
                            );
                        }
                        if row.can_restart {
                            let id = row.id.clone();
                            row_actions = row_actions.child(
                                process_chip_with_tooltip(
                                    SharedString::from(format!("proc-restart-{}", row.id)),
                                    "Restart",
                                    "Restart resident ACP quark session",
                                )
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.reboot_quark(&id, cx);
                                })),
                            );
                        }
                        if row.can_toggle {
                            let id = row.id.clone();
                            let (label, tip) = if row.enabled {
                                ("Disable", "Disable quark seat participation")
                            } else {
                                ("Enable", "Enable quark seat participation")
                            };
                            let toggle_btn = if row.enabled {
                                process_chip_with_tooltip(
                                    SharedString::from(format!("proc-toggle-{}", row.id)),
                                    label,
                                    tip,
                                )
                            } else {
                                process_primary_chip_with_tooltip(
                                    SharedString::from(format!("proc-toggle-{}", row.id)),
                                    label,
                                    tip,
                                )
                            };
                            row_actions = row_actions.child(toggle_btn.on_click(cx.listener(
                                move |this, _, _, cx| {
                                    this.toggle_quark_enabled(&id, cx);
                                },
                            )));
                        }
                        let id_for_settings = row.id.clone();
                        row_actions = row_actions.child(
                            div()
                                .id(SharedString::from(format!("proc-settings-{}", row.id)))
                                .flex()
                                .items_center()
                                .justify_center()
                                .size(px(24.0))
                                .rounded_md()
                                .border_1()
                                .border_color(theme::hairline_border())
                                .bg(theme::bg_elevated())
                                .text_color(theme::text_secondary())
                                .hover(|s| {
                                    s.bg(theme::surface_hover()).text_color(theme::text())
                                })
                                .cursor_pointer()
                                .tooltip(|window, cx| {
                                    Tooltip::new("Open quark settings").build(window, cx)
                                })
                                .child(Icon::new(IconName::Settings).xsmall())
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.process_manager_open = false;
                                    this.settings_open = true;
                                    this.select_settings_target(
                                        SettingsTarget::Quark(id_for_settings.clone()),
                                        window,
                                        cx,
                                    );
                                })),
                        );
                    }
                    ProcessKind::Terminal => {
                        if let Some(ix) = row.id.strip_prefix("pty-").and_then(|s| s.parse::<usize>().ok()) {
                            row_actions = row_actions
                                .child(
                                    process_chip_with_tooltip(
                                        SharedString::from(format!("proc-focus-{}", row.id)),
                                        "Focus",
                                        "Focus terminal tab in Inspector rail",
                                    )
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.focus_terminal_from_processes(ix, cx);
                                    })),
                                )
                                .child(
                                    process_destructive_chip_with_tooltip(
                                        SharedString::from(format!("proc-kill-{}", row.id)),
                                        "Kill",
                                        "Close terminal and terminate shell",
                                    )
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.close_terminal_from_processes(ix, cx);
                                    })),
                                );
                        }
                    }
                    ProcessKind::Subprocess => {
                        if let Some(pid) = row.pid {
                            let label = row.label.clone();
                            row_actions = row_actions.child(
                                process_destructive_chip_with_tooltip(
                                    SharedString::from(format!("proc-kill-{}", row.id)),
                                    "Kill",
                                    "Terminate child process group",
                                )
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.kill_hadron_subprocess(pid, label.clone(), cx);
                                })),
                            );
                        }
                    }
                }

                let proc_orch_badge_id = format!("process-orch-badge-{}", row.id);
                let mut meta_strip = h_flex()
                    .items_center()
                    .gap_1()
                    .flex_wrap()
                    .min_w_0()
                    .child(
                        div()
                            .px_1p5()
                            .py_0p5()
                            .rounded_sm()
                            .bg(theme::bg_surface_raised())
                            .border_1()
                            .border_color(theme::hairline_border())
                            .font_family(mono_font.clone())
                            .text_size(px(10.0))
                            .text_color(theme::text_muted())
                            .child(transport_code),
                    );
                if let Some(model) = model_label {
                    meta_strip = meta_strip.child(
                        div()
                            .px_1p5()
                            .py_0p5()
                            .rounded_sm()
                            .bg(theme::bg_base())
                            .border_1()
                            .border_color(theme::hairline_border())
                            .font_family(mono_font.clone())
                            .text_size(px(10.0))
                            .text_color(theme::text_secondary())
                            .truncate()
                            .max_w(px(170.0))
                            .child(model),
                    );
                }
                if let Some(pid_str) = pid_badge.or(row.backing_badge) {
                    meta_strip = meta_strip.child(
                        div()
                            .px_1p5()
                            .py_0p5()
                            .rounded_sm()
                            .bg(theme::bg_base())
                            .border_1()
                            .border_color(theme::hairline_border())
                            .font_family(mono_font.clone())
                            .text_size(px(10.0))
                            .text_color(theme::text_muted())
                            .child(pid_str),
                    );
                }
                if let Some(rss_str) = rss_badge {
                    meta_strip = meta_strip.child(
                        div()
                            .px_1p5()
                            .py_0p5()
                            .rounded_sm()
                            .bg(theme::bg_base())
                            .border_1()
                            .border_color(theme::hairline_border())
                            .font_family(mono_font.clone())
                            .text_size(px(10.0))
                            .text_color(theme::text_secondary())
                            .child(rss_str),
                    );
                }

                let row_id = row.id.clone();
                let row_card = h_flex()
                    .id(SharedString::from(format!("proc-row-{}", row.id)))
                    .w_full()
                    .items_center()
                    .justify_between()
                    .gap_3()
                    .px_3()
                    .py_2p5()
                    .rounded_lg()
                    .border_1()
                    .border_color(theme::hairline_border())
                    .bg(theme::bg_surface())
                    .hover(|s| s.bg(theme::bg_elevated()))
                    .child(
                        h_flex()
                            .items_center()
                            .gap_2p5()
                            .flex_1()
                            .min_w_0()
                            .child(avatar_or_icon)
                            .child(
                                v_flex()
                                    .gap_1()
                                    .flex_1()
                                    .min_w_0()
                                    .child(
                                        h_flex()
                                            .items_center()
                                            .gap_1p5()
                                            .min_w_0()
                                            .child(
                                                div()
                                                    .size(px(7.0))
                                                    .rounded_full()
                                                    .flex_shrink_0()
                                                    .bg(dot),
                                            )
                                            .child(
                                                div()
                                                    .text_sm()
                                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                                    .text_color(theme::text())
                                                    .truncate()
                                                    .child(row.label),
                                            )
                                            .when(is_orchestrator, |this| {
                                                this.child(widgets::orchestrator_badge(
                                                    proc_orch_badge_id,
                                                ))
                                            })
                                            .child(
                                                div()
                                                    .flex_shrink_0()
                                                    .px_2()
                                                    .py_0p5()
                                                    .rounded_full()
                                                    .bg(status_bg)
                                                    .border_1()
                                                    .border_color(status_border)
                                                    .text_size(px(10.0))
                                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                                    .text_color(status_fg)
                                                    .child(status_label),
                                            ),
                                    )
                                    .child(meta_strip)
                                    .when_some(subtitle, |this, sub| {
                                        let tip_text = sub.clone();
                                        this.child(
                                            div()
                                                .id(SharedString::from(format!("proc-sub-{row_id}")))
                                                .text_xs()
                                                .font_family(mono_font.clone())
                                                .text_color(theme::text_muted())
                                                .truncate()
                                                .tooltip(move |window, cx| {
                                                    Tooltip::new(tip_text.clone()).build(window, cx)
                                                })
                                                .child(sub),
                                        )
                                    }),
                            ),
                    )
                    .child(row_actions);

                let row_el = if is_child_subproc {
                    div()
                        .w_full()
                        .pl_5()
                        .child(
                            div()
                                .w_full()
                                .pl_2p5()
                                .border_l_2()
                                .border_color(theme::hairline_border())
                                .child(row_card),
                        )
                        .into_any_element()
                } else {
                    row_card.into_any_element()
                };
                list = list.child(row_el);
            }
        }

        if !rendered_any {
            let (empty_title, empty_detail) = self.process_filter.empty_copy();
            let mut empty = widgets::empty_state(Some(IconName::Network), empty_title, empty_detail);
            if self.process_filter != ProcessFilter::All {
                empty = empty.child(
                    widgets::chip_button("processes-filter-reset")
                        .mt_1()
                        .bg(theme::accent_soft())
                        .border_color(theme::accent().opacity(0.45))
                        .text_color(theme::accent())
                        .child("Reset filter")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.process_filter = ProcessFilter::All;
                            cx.notify();
                        })),
                );
            }
            list = list.child(empty);
        }

        let summary_strip = h_flex()
            .items_center()
            .justify_between()
            .gap_2()
            .flex_wrap()
            .child(
                h_flex()
                    .items_center()
                    .gap_1p5()
                    .flex_wrap()
                    .child(summary_metric_chip(
                        if self.last_gluon_running {
                            "Daemon Online".to_string()
                        } else {
                            "Daemon Stopped".to_string()
                        },
                        if self.last_gluon_running {
                            theme::success().into()
                        } else {
                            theme::error().into()
                        },
                        theme::bg_surface().into(),
                        theme::hairline_border(),
                    ))
                    .child(summary_metric_chip(
                        format!("{live_total_count} Live OS"),
                        theme::text_secondary().into(),
                        theme::bg_surface().into(),
                        theme::hairline_border(),
                    ))
                    .when(standby_total_count > 0, |this| {
                        this.child(summary_metric_chip(
                            format!("{standby_total_count} Standby"),
                            theme::text_muted().into(),
                            theme::bg_surface().into(),
                            theme::hairline_border(),
                        ))
                    })
                    .child(summary_metric_chip(
                        format!("{active_seats_count} Active Seats"),
                        theme::text_secondary().into(),
                        theme::bg_surface().into(),
                        theme::hairline_border(),
                    ))
                    .when(subprocess_count > 0, |this| {
                        this.child(summary_metric_chip(
                            format!("{subprocess_count} Subprocesses"),
                            theme::text_secondary().into(),
                            theme::bg_surface().into(),
                            theme::hairline_border(),
                        ))
                    })
                    .when(total_rss_bytes > 0, |this| {
                        this.child(summary_metric_chip(
                            format!(
                                "Total RSS: {}",
                                hadron_lattice::sys::format_rss(total_rss_bytes)
                            ),
                            theme::text_secondary().into(),
                            theme::bg_surface().into(),
                            theme::hairline_border(),
                        ))
                    })
                    .when(excited_count > 0, |this| {
                        this.child(summary_metric_chip(
                            format!("{excited_count} Excited"),
                            theme::accent().into(),
                            theme::accent_soft().into(),
                            theme::accent().opacity(0.4).into(),
                        ))
                    }),
            )
            .child(
                h_flex()
                    .items_center()
                    .gap_1p5()
                    .child(
                        widgets::chip_button("proc-refresh")
                            .child(Icon::new(IconName::Redo).xsmall())
                            .child("Refresh")
                            .tooltip(|window, cx| {
                                Tooltip::new("Refresh live OS process tree").build(window, cx)
                            })
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.refresh_hadron_processes(cx);
                            })),
                    )
                    .when(!restartable_acp_ids.is_empty(), |this| {
                        let ids = restartable_acp_ids.clone();
                        this.child(
                            process_chip_with_tooltip(
                                "proc-restart-all-acp",
                                "Restart All ACP",
                                "Restart all enabled resident ACP quark processes",
                            )
                            .on_click(cx.listener(move |this, _, _, cx| {
                                for id in &ids {
                                    this.reboot_quark(id, cx);
                                }
                            })),
                        )
                    }),
            );

        let card = v_flex()
            .occlude()
            .w(px(680.0))
            .max_w(gpui::relative(0.92))
            .max_h(px(640.0))
            .p_5()
            .gap_3()
            .rounded(INNER_RADIUS)
            .bg(theme::glass_card())
            .border_1()
            .border_color(theme::hairline_border())
            .on_mouse_down(gpui::MouseButton::Left, |_, _, _| {}) // swallow inner clicks
            .child(
                h_flex()
                    .items_center()
                    .justify_between()
                    .child(
                        v_flex()
                            .gap_0p5()
                            .child(
                                div()
                                    .text_lg()
                                    .font_weight(gpui::FontWeight::BOLD)
                                    .text_color(theme::text())
                                    .child("Processes"),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(theme::text_muted())
                                    .child("Chamber, Daemon, Quark Seats, Terminals & Subprocess Tree"),
                            ),
                    )
                    .child(
                        widgets::chip_button("processes-close")
                            .justify_center()
                            .size(px(24.0))
                            .px_0()
                            .py_0()
                            .rounded_full()
                            .tooltip(|window, cx| Tooltip::new("Close (Esc)").build(window, cx))
                            .child(Icon::new(IconName::Close).xsmall())
                            .on_click(cx.listener(|this, _, _, cx| this.toggle_process_manager(cx))),
                    ),
            )
            .child(summary_strip)
            .child(filter_bar)
            .child(process_scroll_viewport(&self.processes_scroll, list))
            .child(
                h_flex()
                    .items_center()
                    .justify_between()
                    .pt_1()
                    .border_t_1()
                    .border_color(theme::hairline_border())
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme::text_muted())
                            .child("Press Esc to close"),
                    )
                    .child(
                        widgets::chip_button("processes-close-footer")
                            .px_3()
                            .py_1()
                            .child("Close")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.toggle_process_manager(cx);
                            })),
                    ),
            );

        div()
            .id("processes-backdrop")
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .bg(theme::backdrop_scrim())
            .on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(|this, _, _, cx| this.toggle_process_manager(cx)),
            )
            .child(card)
    }

    /// The per-quark permission ladder (Ask / Write / Auto / Bypass) as an explicit
    /// segmented picker for Settings. Unlike the roster's cycle-on-click tag, each rung is
    /// directly selectable, the current resolved mode is highlighted on its risk colour,
    /// and a gloss explains what the choice delegates. The leading **Default** rung clears
    /// any override (`ModeClear`) so the quark follows the global default; the four posture
    /// rungs each pin a per-quark `ModeSet` override. The daemon honours it next tick.
    pub(crate) fn mode_select(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) -> gpui::AnyElement {
        use gpui_component::select::Select;

        let (current, is_override) = self
            .view
            .roster
            .iter()
            .find(|r| r.id == id)
            .map(|r| (r.mode, r.mode_is_override))
            .unwrap_or((self.view.global_mode, false));

        let current_val = if is_override {
            format!("{:?}", current)
        } else {
            String::new()
        };

        let key = (id.to_string(), current_val.clone());
        if self.mode_select_key.as_ref() != Some(&key) {
            self.mode_select_key = Some(key);
            let modes = vec![
                "Ask".to_string(),
                "Write".to_string(),
                "Auto".to_string(),
                "Bypass".to_string(),
            ];
            let delegate = create_model_delegate("Default", &modes, Some(&current_val));
            self.mode_select_state.update(cx, |s, cx| {
                s.set_items(delegate, window, cx);
                if !current_val.is_empty() {
                    s.set_selected_value(&current_val.into(), window, cx);
                } else {
                    s.set_selected_value(&"".into(), window, cx);
                }
            });
        }

        v_flex()
            .gap_1p5()
            .child(
                h_flex()
                    .gap_2()
                    .items_center()
                    .w_full()
                    .child(
                        div()
                            .flex_1()
                            .child(
                                Select::new(&self.mode_select_state)
                                    .w_full()
                                    .placeholder("Select permission mode..."),
                            ),
                    )
                    .child(mode_tag(current, !is_override)),
            )
            .child(div().text_xs().text_color(theme::text_muted()).child(if is_override {
                format!("Pinned for this quark ({}) — global setting is overridden.", mode_label(current))
            } else {
                format!("Default — following global setting ({}).", mode_label(current))
            }))
            .into_any_element()
    }

    /// The Settings overlay: a dim backdrop (click to dismiss) behind a card
    /// that edits one identity — an avatar switcher, a live preview, a display
    /// name, a color swatch row, and an image path (image wins over color).
    /// The keyboard-triggered app menu (F10): the same actions as the hamburger
    /// dropdown, but reachable without the mouse. A full-bleed backdrop dismisses on
    /// any outside click (and swallows it); the panel sits under the top-left button.
    pub(super) fn app_menu_overlay(&self, cx: &mut Context<Self>) -> impl IntoElement {
        fn item(
            id: &'static str,
            label: impl IntoElement,
            on_click: impl Fn(&mut Chamber, &mut Window, &mut Context<Chamber>) + 'static,
            cx: &mut Context<Chamber>,
        ) -> gpui::AnyElement {
            div()
                .id(id)
                .w_full()
                .px_2()
                .py_1p5()
                .rounded(px(6.0))
                .cursor_pointer()
                .text_sm()
                .text_color(theme::text())
                .hover(|s| s.bg(theme::bg_surface_raised()))
                .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.app_menu_open = false;
                    on_click(this, window, cx);
                    cx.notify();
                }))
                .child(label)
                .into_any_element()
        }

        let sep = || div().h(px(1.0)).w_full().bg(theme::border());

        div()
            .absolute()
            .inset_0()
            .on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.app_menu_open = false;
                    cx.notify();
                }),
            )
            .child(
                v_flex()
                    .occlude()
                    .absolute()
                    .top(px(44.0))
                    .left(px(12.0))
                    .w(px(280.0))
                    .p_2()
                    .gap_0p5()
                    .rounded(INNER_RADIUS)
                    .bg(theme::glass_card())
                    .border_1()
                    .border_color(theme::glass_highlight())
                    // Swallow clicks inside the panel so they don't hit the dismiss backdrop.
                    .on_mouse_down(gpui::MouseButton::Left, |_, _, _| {})
                    .child(item(
                        "menu-open-workspace",
                        "Open Workspace (Ctrl+O)",
                        |this, _w, cx| this.toggle_project_switcher(cx),
                        cx,
                    ))
                    .child(sep())
                    .child(item(
                        "menu-settings",
                        "Settings",
                        |this, window, cx| this.open_settings(window, cx),
                        cx,
                    ))
                    .child(sep())
                    .child(item(
                        "menu-reveal",
                        "Reveal Workspace in File Manager",
                        |this, _w, cx| {
                            this.handle_context_menu_action(
                                ContextMenuAction::OpenInFolder(String::from(".")),
                                cx,
                            );
                        },
                        cx,
                    ))
                    .child(sep())
                    .child(item(
                        "menu-changelog",
                        crate::app::widgets::label_with_unread_dot(
                            "Changelog",
                            self.has_unread_changelog(),
                        ),
                        |this, _w, cx| this.open_changelog(cx),
                        cx,
                    ))
                    .child(item(
                        "menu-shortcuts",
                        "Keyboard Shortcuts (Ctrl+/)",
                        |this, _w, cx| this.toggle_shortcuts(cx),
                        cx,
                    ))
                    .child(item(
                        "menu-about",
                        "About Hadron",
                        |this, _w, _cx| this.about_open = true,
                        cx,
                    ))
                    .child(sep())
                    .child(item("menu-quit", "Quit Hadron", |_t, _w, cx| cx.quit(), cx)),
            )
    }

    pub(super) fn project_switcher_overlay(
        &self,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let current_root = crate::vcs::repo_root_of(&self.path).to_string_lossy().to_string();
        let search_text = self.selector_search.read(cx).value().to_lowercase();
        let recent_projects = self.prefs.recent_projects.clone();
        let filtered_projects: Vec<_> = recent_projects
            .into_iter()
            .filter(|p| {
                if search_text.is_empty() {
                    true
                } else {
                    p.display_name.to_lowercase().contains(&search_text)
                        || p.path.to_lowercase().contains(&search_text)
                }
            })
            .collect();

        let wsl_distros = self.cached_wsl_distros.clone();

        div()
            .id("project-switcher-backdrop")
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .bg(theme::backdrop_scrim())
            .on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.project_switcher_open = false;
                    cx.notify();
                }),
            )
            .child(
                v_flex()
                    .occlude()
                    .w(px(580.0))
                    .max_h(px(520.0))
                    .p_5()
                    .gap_3()
                    .rounded(INNER_RADIUS)
                    .bg(theme::glass_card())
                    .border_1()
                    .border_color(theme::glass_highlight())
                    .on_mouse_down(gpui::MouseButton::Left, |_, _, _| {})
                    .child(
                        h_flex()
                            .items_center()
                            .justify_between()
                            .child(
                                h_flex()
                                    .items_center()
                                    .gap_2()
                                    .child(Icon::new(IconName::Folder).small())
                                    .child(
                                        div()
                                            .text_base()
                                            .font_weight(gpui::FontWeight::BOLD)
                                            .text_color(theme::text())
                                            .child("Quick Project Switcher"),
                                    )
                                    .child(
                                        gpui_component::kbd::Kbd::label("Ctrl+O")
                                            .outline()
                                            .px_1p5()
                                            .py_0p5()
                                            .rounded_md()
                                            .bg(theme::glass_surface())
                                            .border_color(theme::hairline_border())
                                            .text_color(theme::text_muted()),
                                    ),
                            )
                            .child(
                                h_flex()
                                    .gap_2()
                                    .items_center()
                                    .child(
                                        Button::new("switcher-open-folder")
                                            .small()
                                            .icon(IconName::Folder)
                                            .label("Open Folder…")
                                            .on_click(cx.listener(|this, _, _window, cx| {
                                                this.project_switcher_open = false;
                                                this.open_workspace(cx);
                                            })),
                                    )
                                    .child(
                                        div()
                                            .p_1()
                                            .rounded_sm()
                                            .hover(|s| s.bg(theme::bg_surface_raised()))
                                            .cursor_pointer()
                                            .on_mouse_down(gpui::MouseButton::Left, cx.listener(|this, _, _, cx| {
                                                this.project_switcher_open = false;
                                                cx.notify();
                                            }))
                                            .child(Icon::new(IconName::WindowClose).small().text_color(theme::text_muted())),
                                    ),
                            ),
                    )
                    .child(
                        h_flex()
                            .w_full()
                            .child(self.selector_search.clone()),
                    )
                    .child(modal_scroll_viewport(
                        "switcher-projects-list",
                        px(320.0),
                        None,
                        v_flex()
                            .w_full()
                            .gap_1p5()
                            .children(if filtered_projects.is_empty() {
                                vec![
                                    gpui_component::empty::Empty::new()
                                        .py_6()
                                        .px_4()
                                        .header(
                                            gpui_component::empty::EmptyHeader::new()
                                                .media(
                                                    gpui_component::empty::EmptyMedia::new()
                                                        .with_variant(
                                                            gpui_component::empty::EmptyMediaVariant::Icon,
                                                        )
                                                        .bg(theme::glass_surface())
                                                        .text_color(theme::text_muted())
                                                        .child(Icon::new(IconName::Folder).small()),
                                                )
                                                .title(
                                                    gpui_component::empty::EmptyTitle::new()
                                                        .text_color(theme::text())
                                                        .child("No matching projects"),
                                                )
                                                .description(
                                                    gpui_component::empty::EmptyDescription::new()
                                                        .text_xs()
                                                        .text_color(theme::text_muted())
                                                        .child("Try another filter or click 'Open Folder…'."),
                                                ),
                                        )
                                        .into_any_element(),
                                ]
                            } else {
                                filtered_projects
                                    .into_iter()
                                    .map(|proj| {
                                        let path = proj.path.clone();
                                        let path_for_delete = proj.path.clone();
                                        let is_current = path == current_root;
                                        let is_wsl = proj.remote.as_ref().and_then(|r| match r {
                                            config::ProjectRemote::Wsl { distro, .. } => Some(distro.clone()),
                                            _ => None,
                                        });

                                        h_flex()
                                            .id(gpui::ElementId::from(gpui::SharedString::from(format!("switcher-proj-{}", path))))
                                            .w_full()
                                            .items_center()
                                            .justify_between()
                                            .p_2p5()
                                            .rounded(INNER_RADIUS)
                                            .border_1()
                                            .when(is_current, |s| s.bg(theme::bg_surface_raised()).border_color(theme::accent()))
                                            .when(!is_current, |s| s.bg(theme::glass_surface()).border_color(theme::glass_highlight()))
                                            .hover(|s| s.bg(theme::bg_surface_raised()))
                                            .cursor_pointer()
                                            .on_click(cx.listener({
                                                let path = path.clone();
                                                move |this, _, window, cx| {
                                                    this.open_project_path(&path, window, cx);
                                                }
                                            }))
                                            .child(
                                                v_flex()
                                                    .gap_0p5()
                                                    .child(
                                                        h_flex()
                                                            .items_center()
                                                            .gap_2()
                                                            .child(
                                                                div()
                                                                    .text_sm()
                                                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                                                    .text_color(theme::text())
                                                                    .child(proj.display_name),
                                                            )
                                                            .children(is_current.then(|| {
                                                                div()
                                                                    .text_xs()
                                                                    .px_1p5()
                                                                    .py_0p5()
                                                                    .rounded_sm()
                                                                    .bg(theme::accent_soft())
                                                                    .text_color(theme::accent())
                                                                    .child("Current")
                                                                    .into_any_element()
                                                            }))
                                                            .children(is_wsl.map(|distro| {
                                                                div()
                                                                    .text_xs()
                                                                    .px_1p5()
                                                                    .py_0p5()
                                                                    .rounded_sm()
                                                                    .bg(theme::accent_secondary().opacity(0.20))
                                                                    .text_color(theme::accent_secondary())
                                                                    .child(format!("WSL: {distro}"))
                                                                    .into_any_element()
                                                            })),
                                                    )
                                                    .child(
                                                        div()
                                                            .text_xs()
                                                            .text_color(theme::text_muted())
                                                            .child(path),
                                                    ),
                                            )
                                            .child(
                                                div()
                                                    .id(gpui::ElementId::from(gpui::SharedString::from(format!("switcher-del-{}", path_for_delete))))
                                                    .p_1()
                                                    .rounded_sm()
                                                    .cursor_pointer()
                                                    .hover(|s| s.bg(theme::danger_soft()))
                                                    .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                                    .on_click(cx.listener({
                                                        let path_to_del = path_for_delete.clone();
                                                        move |this, _, _window, cx| {
                                                            cx.stop_propagation();
                                                            this.prefs.remove_project(&path_to_del);
                                                            this.save_prefs_in_background(cx);
                                                            cx.notify();
                                                        }
                                                    }))
                                                    .child(
                                                        Icon::new(IconName::WindowClose)
                                                            .small()
                                                            .text_color(theme::text_muted()),
                                                    ),
                                            )
                                            .into_any_element()
                                    })
                                    .collect()
                            }),
                    ))
                    .children((!wsl_distros.is_empty()).then(|| {
                        v_flex()
                            .pt_2()
                            .border_t_1()
                            .border_color(theme::glass_highlight())
                            .gap_1()
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(theme::text_muted())
                                    .child("WSL Distros:"),
                            )
                            .child(
                                h_flex()
                                    .gap_2()
                                    .children(
                                        wsl_distros
                                            .into_iter()
                                            .map(|d| {
                                                let distro = d.clone();
                                                Button::new(gpui::ElementId::from(gpui::SharedString::from(format!("switcher-wsl-{}", d))))
                                                    .small()
                                                    .icon(IconName::Globe)
                                                    .label(d)
                                                    .on_click(cx.listener(move |this, _, _window, cx| {
                                                        this.open_wsl_distro_picker(distro.clone(), cx);
                                                    }))
                                                    .into_any_element()
                                            }),
                                    ),
                            )
                    })),
            )
    }
}

/// Bounded scrollable viewport container for auto-height `max_h` modals.
///
/// The outer `h_flex()` avoids `flex_1()` (`flex-basis: 0%`) on the vertical axis
/// inside auto-height modal cards, and the inner scroll area omits `size_full()`
/// (`height: 100%`) so Taffy sizes the viewport to its content up to `max_height`
/// instead of collapsing to `0px` height. When no persistent [`ScrollHandle`] is
/// supplied, a keyed handle is persisted across renders via `window.use_keyed_state`.
#[derive(gpui::IntoElement)]
struct ModalScrollViewport {
    id: gpui::ElementId,
    max_height: gpui::Pixels,
    scroll_handle: Option<gpui::ScrollHandle>,
    content: gpui::AnyElement,
}

impl gpui::RenderOnce for ModalScrollViewport {
    fn render(self, window: &mut Window, cx: &mut gpui::App) -> impl IntoElement {
        let scroll_handle = self.scroll_handle.unwrap_or_else(|| {
            let state_key = (self.id.clone(), "modal-scroll-handle");
            window
                .use_keyed_state(state_key, cx, |_, _| gpui::ScrollHandle::new())
                .read(cx)
                .clone()
        });
        h_flex()
            .w_full()
            .min_h_0()
            .max_h(self.max_height)
            .relative()
            .child(
                v_flex()
                    .id(self.id)
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .max_h(self.max_height)
                    .overflow_y_scroll()
                    .track_scroll(&scroll_handle)
                    .pr_2()
                    .child(self.content),
            )
            .vertical_scrollbar(&scroll_handle)
    }
}

fn modal_scroll_viewport(
    id: impl Into<gpui::ElementId>,
    max_height: gpui::Pixels,
    scroll_handle: Option<&gpui::ScrollHandle>,
    content: impl IntoElement,
) -> ModalScrollViewport {
    ModalScrollViewport {
        id: id.into(),
        max_height,
        scroll_handle: scroll_handle.cloned(),
        content: content.into_any_element(),
    }
}

/// Scrollable viewport container for the Process Manager rows.
fn process_scroll_viewport(
    scroll_handle: &gpui::ScrollHandle,
    list: impl IntoElement,
) -> impl IntoElement {
    modal_scroll_viewport("processes-scroll", px(400.0), Some(scroll_handle), list)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{ProcessKind, ProcessRow, ProcessSection};

    fn sample_row(id: &str, kind: ProcessKind, section: ProcessSection, pid: Option<u32>, ppid: Option<u32>) -> ProcessRow {
        ProcessRow {
            id: id.to_string(),
            label: id.to_string(),
            status: "Running".to_string(),
            kind,
            section,
            pid,
            ppid,
            rss_bytes: None,
            command: None,
            backing_badge: None,
            can_restart: false,
            can_toggle: false,
            enabled: true,
            can_stop_or_kill: false,
        }
    }

    #[test]
    fn process_filter_matches_and_counts_categories() {
        let rows = vec![
            sample_row("chamber", ProcessKind::Chamber, ProcessSection::LiveProcess, Some(100), Some(1)),
            sample_row("gluon", ProcessKind::Gluon, ProcessSection::LiveProcess, Some(200), Some(100)),
            sample_row("acp-claude", ProcessKind::Quark, ProcessSection::StandbyQuark, None, None),
            sample_row("cli-agy", ProcessKind::Quark, ProcessSection::LiveProcess, Some(300), Some(200)),
            sample_row("pty-0", ProcessKind::Terminal, ProcessSection::LiveProcess, Some(400), Some(100)),
            sample_row("pid-401", ProcessKind::Subprocess, ProcessSection::LiveProcess, Some(401), Some(400)),
        ];

        assert_eq!(ProcessFilter::All.count(&rows), 6);
        assert_eq!(ProcessFilter::LiveOs.count(&rows), 5);
        assert_eq!(ProcessFilter::Quarks.count(&rows), 2);
        assert_eq!(ProcessFilter::PtyAndChild.count(&rows), 2);

        for f in ProcessFilter::ALL {
            let (title, detail) = f.empty_copy();
            assert!(!title.is_empty());
            assert!(!detail.is_empty());
        }
    }

    #[test]
    fn child_subprocess_indents_only_when_parent_pid_is_visible() {
        let visible: std::collections::HashSet<u32> = [100, 200, 400].into_iter().collect();
        let child = sample_row("pid-401", ProcessKind::Subprocess, ProcessSection::LiveProcess, Some(401), Some(400));
        let orphan = sample_row("pid-999", ProcessKind::Subprocess, ProcessSection::LiveProcess, Some(999), Some(888));
        let self_parent = sample_row("pid-400", ProcessKind::Subprocess, ProcessSection::LiveProcess, Some(400), Some(400));
        let terminal = sample_row("pty-0", ProcessKind::Terminal, ProcessSection::LiveProcess, Some(400), Some(100));

        assert!(is_child_subprocess_row(&child, &visible));
        assert!(!is_child_subprocess_row(&orphan, &visible));
        assert!(!is_child_subprocess_row(&self_parent, &visible));
        assert!(!is_child_subprocess_row(&terminal, &visible));
    }

    #[test]
    fn pid_ppid_badge_and_status_palette_reflect_states() {
        let _guard = theme::lock_obsidian_theme();

        assert_eq!(format_pid_ppid_badge(123, Some(45)), "PID 123 · PPID 45");
        assert_eq!(format_pid_ppid_badge(123, Some(0)), "PID 123");
        assert_eq!(format_pid_ppid_badge(123, None), "PID 123");

        let (_, _, ok_fg) = process_status_palette(ProcessKind::Gluon, "Running", None);
        let (_, _, err_fg) = process_status_palette(ProcessKind::Gluon, "Stopped", None);
        assert_ne!(ok_fg, err_fg);

        let (_, _, excited_fg) =
            process_status_palette(ProcessKind::Quark, "Excited", Some((QuarkState::Excited, true, true, true)));
        let (_, _, blocked_fg) =
            process_status_palette(ProcessKind::Quark, "Blocked", Some((QuarkState::Blocked, true, true, false)));
        let (_, _, disabled_fg) =
            process_status_palette(ProcessKind::Quark, "Disabled", Some((QuarkState::Ground, true, false, false)));
        assert_ne!(excited_fg, blocked_fg);
        assert_ne!(excited_fg, disabled_fg);
    }

    #[test]
    fn process_scroll_viewport_lays_out_with_visible_height_in_auto_height_modal() {
        use gpui::{Render, ScrollHandle, TestAppContext};

        struct ProcessModalHarness {
            scroll: ScrollHandle,
            row_count: usize,
        }

        impl Render for ProcessModalHarness {
            fn render(
                &mut self,
                _window: &mut gpui::Window,
                _cx: &mut gpui::Context<Self>,
            ) -> impl IntoElement {
                let mut list = v_flex().gap_2().w_full();
                for i in 0..self.row_count {
                    list = list.child(div().w_full().h(px(64.0)).child(format!("proc-{i}")));
                }

                let card = v_flex()
                    .occlude()
                    .w(px(680.0))
                    .max_w(gpui::relative(0.92))
                    .max_h(px(640.0))
                    .p_5()
                    .gap_3()
                    .child(div().h(px(40.0)).child("Header"))
                    .child(div().h(px(28.0)).child("Summary"))
                    .child(div().h(px(32.0)).child("Filter"))
                    .child(process_scroll_viewport(&self.scroll, list))
                    .child(div().h(px(36.0)).child("Footer"));

                div()
                    .size_full()
                    .relative()
                    .child(
                        div()
                            .id("processes-backdrop")
                            .absolute()
                            .inset_0()
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(card),
                    )
            }
        }

        let mut cx = TestAppContext::single();
        cx.update(gpui_component::init);

        // Overflowing case: 8 rows x 64px (> 400px) should clamp viewport to ~400px and scroll.
        let scroll_many = ScrollHandle::new();
        let scroll_many_check = scroll_many.clone();
        let (_view, vcx) = cx.add_window_view(|_window, _cx| ProcessModalHarness {
            scroll: scroll_many,
            row_count: 8,
        });
        vcx.refresh().expect("refresh overflowing modal window");

        let bounds = scroll_many_check.bounds();
        let max_offset = scroll_many_check.max_offset();
        assert!(
            bounds.size.height >= px(350.0) && bounds.size.height <= px(400.0),
            "overflowing process list viewport unexpected height! bounds={bounds:?}, max_offset={max_offset:?}"
        );
        assert!(
            max_offset.y > px(0.0),
            "expected scrollable overflow for 8 rows; bounds={bounds:?}, max_offset={max_offset:?}"
        );

        // Compact case: 2 rows x 64px + 8px gap = 136px should show both rows without scrolling.
        let scroll_few = ScrollHandle::new();
        let scroll_few_check = scroll_few.clone();
        let (_view2, vcx2) = cx.add_window_view(|_window, _cx| ProcessModalHarness {
            scroll: scroll_few,
            row_count: 2,
        });
        vcx2.refresh().expect("refresh compact modal window");

        let compact_bounds = scroll_few_check.bounds();
        let compact_max_offset = scroll_few_check.max_offset();
        assert!(
            compact_bounds.size.height >= px(120.0) && compact_bounds.size.height <= px(160.0),
            "compact process list viewport unexpected height! bounds={compact_bounds:?}, max_offset={compact_max_offset:?}"
        );
        assert_eq!(
            compact_max_offset.y,
            px(0.0),
            "2 rows should fit without vertical scroll; bounds={compact_bounds:?}"
        );
    }

    #[test]
    fn changelog_and_switcher_modal_scroll_viewports_bound_height_without_collapse() {
        use gpui::{Render, ScrollHandle, TestAppContext};

        struct ModalViewportHarness {
            id: &'static str,
            card_max_h: f32,
            viewport_max_h: f32,
            scroll: Option<ScrollHandle>,
            row_count: usize,
        }

        impl Render for ModalViewportHarness {
            fn render(
                &mut self,
                _window: &mut gpui::Window,
                _cx: &mut gpui::Context<Self>,
            ) -> impl IntoElement {
                let mut list = v_flex().gap_2().w_full();
                for i in 0..self.row_count {
                    list = list.child(div().w_full().h(px(64.0)).child(format!("row-{i}")));
                }

                let card = v_flex()
                    .occlude()
                    .w(px(580.0))
                    .max_w(gpui::relative(0.9))
                    .max_h(px(self.card_max_h))
                    .p_5()
                    .gap_3()
                    .child(div().h(px(36.0)).child("Header"))
                    .child(modal_scroll_viewport(
                        self.id,
                        px(self.viewport_max_h),
                        self.scroll.as_ref(),
                        list,
                    ))
                    .child(div().h(px(36.0)).child("Footer"));

                div().size_full().relative().child(
                    div()
                        .id("modal-test-backdrop")
                        .absolute()
                        .inset_0()
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(card),
                )
            }
        }

        let mut cx = TestAppContext::single();
        cx.update(gpui_component::init);

        for (id, card_max_h, viewport_max_h) in [
            ("changelog-list", 620.0_f32, 460.0_f32),
            ("shortcuts-list", 620.0_f32, 460.0_f32),
            ("switcher-projects-list", 520.0_f32, 320.0_f32),
        ] {
            // Overflowing case: 10 rows x 64px (> 460px / 320px) clamps to viewport_max_h and scrolls.
            let scroll_many = ScrollHandle::new();
            let scroll_many_check = scroll_many.clone();
            let (_view, vcx) = cx.add_window_view(|_window, _cx| ModalViewportHarness {
                id,
                card_max_h,
                viewport_max_h,
                scroll: Some(scroll_many),
                row_count: 10,
            });
            vcx.refresh().expect("refresh overflowing modal viewport");
            let bounds = scroll_many_check.bounds();
            let max_offset = scroll_many_check.max_offset();
            assert!(
                bounds.size.height >= px(viewport_max_h - 40.0)
                    && bounds.size.height <= px(viewport_max_h),
                "{id} overflowing viewport height collapsed or exceeded max_h: bounds={bounds:?}"
            );
            assert!(
                max_offset.y > px(0.0),
                "{id} expected vertical overflow; bounds={bounds:?}, max_offset={max_offset:?}"
            );

            // Compact case: 1 row (64px) fits without scrolling.
            let scroll_few = ScrollHandle::new();
            let scroll_few_check = scroll_few.clone();
            let (_view2, vcx2) = cx.add_window_view(|_window, _cx| ModalViewportHarness {
                id,
                card_max_h,
                viewport_max_h,
                scroll: Some(scroll_few),
                row_count: 1,
            });
            vcx2.refresh().expect("refresh compact modal viewport");
            let compact_bounds = scroll_few_check.bounds();
            let compact_max_offset = scroll_few_check.max_offset();
            assert!(
                compact_bounds.size.height >= px(60.0) && compact_bounds.size.height <= px(80.0),
                "{id} compact viewport unexpected height: bounds={compact_bounds:?}"
            );
            assert_eq!(compact_max_offset.y, px(0.0));
        }

        // Keyed-state path (`scroll_handle: None`, used by changelog_overlay & project_switcher_overlay)
        // must lay out and refresh cleanly without panicking.
        let (_view3, vcx3) = cx.add_window_view(|_window, _cx| ModalViewportHarness {
            id: "changelog-list",
            card_max_h: 620.0,
            viewport_max_h: 460.0,
            scroll: None,
            row_count: 8,
        });
        vcx3.refresh().expect("refresh keyed-state modal viewport");
    }

    #[test]
    fn changelog_and_switcher_overlays_use_modal_scroll_viewport_helper() {
        let src = include_str!("overlays.rs");
        let prod = src.split("\n#[cfg(test)]").next().unwrap_or(src);
        let compact: String = prod.chars().filter(|c| !c.is_whitespace()).collect();
        assert!(
            compact.contains("modal_scroll_viewport(\"changelog-list\","),
            "changelog_overlay must use modal_scroll_viewport"
        );
        assert!(
            compact.contains("modal_scroll_viewport(\"shortcuts-list\","),
            "shortcuts_overlay must use modal_scroll_viewport"
        );
        assert!(
            compact.contains("modal_scroll_viewport(\"switcher-projects-list\","),
            "project_switcher_overlay must use modal_scroll_viewport"
        );
        assert!(
            compact.contains("modal_scroll_viewport(\"processes-scroll\","),
            "process_scroll_viewport must use modal_scroll_viewport"
        );
    }

    #[test]
    fn gpui_component_kbd_empty_and_clipboard_render_and_wire_cleanly() {
        use gpui::{Context, Render, TestAppContext, Window};
        use std::sync::{Arc, Mutex};

        struct ChromeWidgetsHarness {
            copied: Arc<Mutex<Option<String>>>,
        }

        impl Render for ChromeWidgetsHarness {
            fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
                let copied = self.copied.clone();
                v_flex()
                    .w(px(480.0))
                    .h(px(360.0))
                    .gap_3()
                    .p_4()
                    .child(
                        h_flex()
                            .gap_2()
                            .child(gpui_component::kbd::Kbd::label("Ctrl+/").outline())
                            .child(gpui_component::kbd::Kbd::label("Esc").outline())
                            .child(
                                gpui_component::clipboard::Clipboard::new("test-copy-btn")
                                    .label("Copy")
                                    .tooltip("Copy test payload")
                                    .value("hadron-payload")
                                    .on_copied(move |val, _, _| {
                                        if let Ok(mut guard) = copied.lock() {
                                            *guard = Some(val.to_string());
                                        }
                                    }),
                            ),
                    )
                    .child(
                        gpui_component::empty::Empty::new().header(
                            gpui_component::empty::EmptyHeader::new()
                                .media(
                                    gpui_component::empty::EmptyMedia::new()
                                        .with_variant(
                                            gpui_component::empty::EmptyMediaVariant::Icon,
                                        )
                                        .child(Icon::new(IconName::Folder).small()),
                                )
                                .title(
                                    gpui_component::empty::EmptyTitle::new()
                                        .child("No recent projects"),
                                )
                                .description(
                                    gpui_component::empty::EmptyDescription::new()
                                        .child("Open a folder to begin."),
                                ),
                        ),
                    )
            }
        }

        let _guard = theme::lock_obsidian_theme();
        let mut cx = TestAppContext::single();
        cx.update(gpui_component::init);

        let copied = Arc::new(Mutex::new(None));
        let (_view, vcx) = cx.add_window_view(|_window, _cx| ChromeWidgetsHarness {
            copied: copied.clone(),
        });
        vcx.refresh().expect("refresh ChromeWidgetsHarness");

        // Verify production wiring across upgraded chrome sites.
        let overlays_prod = include_str!("overlays.rs")
            .split("\n#[cfg(test)]")
            .next()
            .unwrap_or("");
        assert!(overlays_prod.contains("gpui_component::kbd::Kbd::label("));
        assert!(overlays_prod.contains("gpui_component::empty::Empty::new()"));

        let roster_prod = include_str!("roster.rs")
            .split("\n#[cfg(test)]")
            .next()
            .unwrap_or("");
        assert!(roster_prod.contains("gpui_component::empty::Empty::new()"));

        let selector_prod = include_str!("selector.rs")
            .split("\n#[cfg(test)]")
            .next()
            .unwrap_or("");
        assert!(selector_prod.contains("gpui_component::empty::Empty::new()"));

        let crates_prod = include_str!("crates_graph.rs")
            .split("#[cfg(test)]\nmod tests")
            .next()
            .unwrap_or("");
        assert!(crates_prod.contains("gpui_component::clipboard::Clipboard::new("));
    }
}

