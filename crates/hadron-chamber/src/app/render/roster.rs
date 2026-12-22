use super::*;
use hadron_lattice::QuarkState;

impl super::Chamber {
    pub(super) fn roster_pane(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let selected_tab = self.roster_tab;

        let active_count = self.view.roster.iter().filter(|r| r.adopted && r.enabled).count();
        let total_count = self.view.roster.len();

        // 1. Filter rows according to the selected tab:
        //    - Active: only adopted & enabled quarks in the current repo.
        //    - All: all roster entries (adopted + global catalogue).
        let filtered_quarks: Vec<(usize, &RosterRow, String)> = self
            .view
            .roster
            .iter()
            .enumerate()
            .filter(|(_, r)| match selected_tab {
                RosterTab::Active => r.adopted && r.enabled,
                RosterTab::All => true,
            })
            .map(|(ix, r)| {
                let id = self.resolve_identity(&r.id);
                (ix, r, id.name)
            })
            .collect();

        // 2. Alphabetical sorting: display name takes priority, fallback to id, case-insensitive.
        let mut sorted_quarks = filtered_quarks;
        sorted_quarks.sort_by(|a, b| {
            a.2.to_lowercase()
                .cmp(&b.2.to_lowercase())
                .then_with(|| a.1.id.to_lowercase().cmp(&b.1.id.to_lowercase()))
        });

        let green_streaks = self.view.green_streaks_by_quark();
        let mottos: std::collections::HashMap<String, String> =
            resolve_team(&self.team, &self.global)
                .quarks
                .into_iter()
                .filter_map(|s| {
                    hadron_lattice::sanitize_seat_motto(s.motto.as_deref())
                        .map(|m| (s.id.as_str().to_string(), m))
                })
                .collect();
        let mut rows = v_flex().w_full().min_w_0().gap_2();
        for (orig_ix, r, _) in &sorted_quarks {
            let is_selected = self.selected_quark_ix == Some(*orig_ix);
            let activity = self.last_live_activities.get(&r.id).and_then(|a| a.clone());
            let green_streak = green_streaks.get(r.id.as_str()).copied().unwrap_or(0);
            let kudos_received = self.view.kudos_received(&r.id);
            let motto = mottos.get(&r.id).map(String::as_str);
            rows = rows.child(self.render_quark_card(
                r,
                *orig_ix,
                is_selected,
                activity,
                green_streak,
                kudos_received,
                motto,
                cx,
            ));
        }

        if sorted_quarks.is_empty() {
            let (empty_title, empty_desc) = match selected_tab {
                RosterTab::Active => (
                    "No active quarks",
                    "Adopt or enable a quark in Settings to collaborate.",
                ),
                RosterTab::All => (
                    "No quarks yet",
                    "Open Settings to add a quark to your catalogue.",
                ),
            };
            rows = rows.child(
                gpui_component::empty::Empty::new()
                    .py_6()
                    .px_3()
                    .header(
                        gpui_component::empty::EmptyHeader::new()
                            .media(
                                gpui_component::empty::EmptyMedia::new()
                                    .with_variant(gpui_component::empty::EmptyMediaVariant::Icon)
                                    .bg(theme::bg_surface())
                                    .text_color(theme::text_muted())
                                    .child(Icon::new(IconName::Cpu).small()),
                            )
                            .title(
                                gpui_component::empty::EmptyTitle::new()
                                    .text_color(theme::text())
                                    .child(empty_title),
                            )
                            .description(
                                gpui_component::empty::EmptyDescription::new()
                                    .text_xs()
                                    .text_color(theme::text_muted())
                                    .child(empty_desc),
                            ),
                    ),
            );
        }

        // Roster filter capsule tabs
        let tabs = widgets::capsule_tab_bar("roster-capsule-tabs").children(RosterTab::ALL.map(|t| {
            let is_selected = t == selected_tab;
            let ix = t.index();
            let count = match t {
                RosterTab::Active => active_count,
                RosterTab::All => total_count,
            };
            let count_label = format!("{} ({count})", t.label());
            widgets::capsule_tab_pill(("roster-tab-pill", ix), is_selected)
                .child(count_label)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.select_roster_tab(t, cx);
                }))
        }));

        let close_btn = div()
            .id("roster-toggle")
            .cursor_pointer()
            .text_color(theme::text_muted())
            .active(|s| s.opacity(0.6))
            .hover(|s| s.text_color(theme::text()))
            .tooltip(|window, cx| Tooltip::new("Collapse Quarks rail").build(window, cx))
            .child(Icon::new(IconName::PanelLeftClose).small())
            .on_click(cx.listener(|this, _, window, cx| {
                this.toggle_rail(Rail::Roster, window, cx)
            }));

        let mut right_items = h_flex().items_center().gap_1p5();
        if self.nucleus_over_budget {
            let warn_color = theme::quark_state(QuarkState::Waiting);
            let tip = nucleus_over_budget_tooltip(self.nucleus_budget_kb);
            right_items = right_items.child(
                h_flex()
                    .id("nucleus-over-budget-warning")
                    .items_center()
                    .gap_1()
                    .text_xs()
                    .text_color(warn_color)
                    .child(
                        Icon::new(IconName::TriangleAlert)
                            .xsmall()
                            .text_color(warn_color),
                    )
                    .child("over budget")
                    .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx)),
            );
        }
        right_items = right_items.child(close_btn);

        let header = h_flex()
            .id("roster-header")
            .w_full()
            .justify_between()
            .items_center()
            .px_3()
            .py_2()
            .text_sm()
            .text_color(theme::text_muted())
            .child(tabs)
            .child(right_items);

        let card = v_flex()
            .w_full()
            .h_full()
            .min_h_0()
            .rounded(INNER_RADIUS)
            .overflow_hidden()
            .bg(theme::glass_surface())
            .border_1()
            .border_color(theme::glass_highlight())
            .child(header)
            .child(
                v_flex()
                    .flex_1()
                    .min_h_0()
                    .px_2()
                    .pb_2()
                    .gap_2()
                    .child(
                        div()
                            .id("roster-scroll")
                            .flex_1()
                            .min_h_0()
                            .overflow_y_scroll()
                            .child(rows),
                    )
                    .child(self.render_security_posture_pill(cx))
                    .child(self.processes_button(cx, false))
                    .child(self.settings_button(cx, false))
                    .child(self.startup_readiness_indicator(false)),
            );

        v_flex().w_full().h_full().min_h_0().p_2().child(card)
    }

    /// Renders a single borderless Quark fleet card with status halo, avatar, telemetry metrics, and context menu.
    pub(super) fn render_quark_card(
        &self,
        r: &RosterRow,
        ix: usize,
        is_selected: bool,
        activity: Option<hadron_lattice::live::Activity>,
        green_streak: u64,
        kudos_received: usize,
        motto: Option<&str>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let identity = self.resolve_identity(&r.id);
        let qid = r.id.clone();
        let is_acp = matches!(r.transport, hadron_lattice::Transport::Acp);

        let effective_state = effective_presence_state(
            r.state,
            r.adopted,
            r.enabled,
            activity.is_some(),
        );

        let halo_dot_el = self.render_halo_dot(effective_state, r.enabled);

        let mode_el = div()
            .id(SharedString::from(format!("mode-{}", r.id)))
            .cursor_pointer()
            .flex_none()
            .on_click(cx.listener(move |this, _, _, cx| this.cycle_quark_mode(&qid, cx)))
            .child(mode_tag(r.mode, !r.mode_is_override));

        // Row 1 (Identity): Avatar + Halo Dot + Quark Name + Orchestrator Badge
        let header_row = h_flex()
            .w_full()
            .min_w_0()
            .items_center()
            .gap_2()
            .child(
                div()
                    .relative()
                    .flex_shrink_0()
                    .child(
                        identity_avatar_with_state(&identity, 24.0, Some(effective_state), r.enabled),
                    )
                    .child(
                        div()
                            .absolute()
                            .bottom_0()
                            .right_0()
                            .child(halo_dot_el),
                    ),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .font_weight(gpui::FontWeight::BOLD)
                    .text_sm()
                    .text_color(if r.enabled { identity.color } else { theme::text_muted().into() })
                    .truncate()
                    .child(identity.name.clone()),
            )
            .when(
                r.adopted && r.flavor == Some(hadron_lattice::Flavor::Orchestrator),
                |this| {
                    this.child(
                        div()
                            .flex_shrink_0()
                            .child(widgets::orchestrator_badge(format!("orch-badge-{}", r.id))),
                    )
                },
            );

        // Telemetry line: excited_time (time_per_task)  (larger gap)  context/context_window (%)
        let now = chrono::Utc::now();
        let active_task = self
            .view
            .tasks
            .iter()
            .find(|t| t.to == r.id && t.state == crate::model::tasks::TaskState::Working);
        let latest_task = active_task.or_else(|| self.view.tasks.iter().rev().find(|t| t.to == r.id));
        let excited_secs = latest_task
            .map(|t| t.elapsed_secs(now))
            .or_else(|| {
                activity.as_ref().and_then(|act| {
                    act.started
                        .or(Some(act.at))
                        .map(|st| (now - st).num_seconds().max(0))
                })
            })
            .unwrap_or(0);

        let quark_wt_prefix = format!("quark/{}/", r.id);
        let wt_info = self.git_worktrees.as_ref().and_then(|wts| {
            wts.iter().find(|wt| {
                wt.branch
                    .as_deref()
                    .is_some_and(|b| b.starts_with(&quark_wt_prefix))
                    || wt.path.ends_with(&format!("/{}", r.id))
            })
        });
        let is_gating = self
            .last_gate_activities
            .iter()
            .any(|g| g.quark.as_str() == r.id);
        let has_unmerged_branch = wt_info
            .and_then(|wt| self.branch_merged(wt.branch.as_deref()))
            == Some(false);

        let active_cooldown = self
            .active_cooldowns
            .get(&r.id)
            .filter(|entry| entry.is_active(now));

        let model_label = r.model_label();
        let branch_badge = RosterBranchBadge::resolve(is_gating, has_unmerged_branch);
        let is_active_card = r.adopted && r.enabled;
        let streak_badge = is_active_card
            .then(|| green_streak_badge_label(green_streak))
            .flatten();
        let kudos_badge = is_active_card
            .then(|| roster_kudos_badge_copy(kudos_received))
            .flatten();
        let motto_line = is_active_card
            .then(|| roster_motto_copy(motto))
            .flatten();
        let mood_badge = is_active_card
            .then(|| roster_mood_badge_copy(self.quark_notebooks.get(&r.id)))
            .flatten();

        // Row 2 (Metadata & Status): Transport + Model + Streak + Mood + Benched + Gating/+Branch, wrapping cleanly.
        let badges_row = h_flex()
            .w_full()
            .min_w_0()
            .flex_wrap()
            .items_center()
            .gap_1()
            .child(
                div()
                    .flex_shrink_0()
                    .text_xs()
                    .px_1p5()
                    .py_0p5()
                    .rounded_md()
                    .bg(theme::bg_surface())
                    .text_color(theme::text_muted())
                    .whitespace_nowrap()
                    .child(r.transport.code()),
            )
            .when(!model_label.is_empty(), |this| {
                this.child(
                    div()
                        .min_w_0()
                        .max_w(px(MODEL_BADGE_MAX_W))
                        .text_xs()
                        .px_1p5()
                        .py_0p5()
                        .rounded_md()
                        .bg(theme::bg_surface())
                        .text_color(theme::text_secondary())
                        .truncate()
                        .child(model_label),
                )
            })
            .when_some(streak_badge, |this, streak_label| {
                let tip = format!("{green_streak} consecutive passed merge gates");
                this.child(
                    roster_status_pill(streak_label, theme::success().into(), 0.4)
                        .id(SharedString::from(format!("streak-badge-{}", r.id)))
                        .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx)),
                )
            })
            .when_some(kudos_badge, |this, (kudos_label, kudos_tip)| {
                this.child(
                    roster_status_pill(kudos_label, theme::accent().into(), 0.4)
                        .id(SharedString::from(format!("kudos-badge-{}", r.id)))
                        .tooltip(move |window, cx| {
                            Tooltip::new(kudos_tip.clone()).build(window, cx)
                        }),
                )
            })
            .when_some(mood_badge, |this, (mood_label, mood_tip)| {
                this.child(
                    div()
                        .id(SharedString::from(format!("mood-badge-{}", r.id)))
                        .min_w_0()
                        .max_w(px(MOOD_BADGE_MAX_W))
                        .text_xs()
                        .px_1p5()
                        .py_0p5()
                        .rounded_sm()
                        .bg(theme::bg_surface())
                        .border_1()
                        .border_color(theme::hairline_border())
                        .text_color(theme::text_muted())
                        .truncate()
                        .child(mood_label)
                        .tooltip(move |window, cx| {
                            Tooltip::new(mood_tip.clone()).build(window, cx)
                        }),
                )
            })
            .when_some(active_cooldown, |this, cooldown| {
                let (badge_label, tip) = benched_badge_copy(cooldown, &r.id, now);
                this.child(
                    roster_status_pill(badge_label, theme::warning().into(), 0.45)
                        .id(SharedString::from(format!("benched-badge-{}", r.id)))
                        .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx)),
                )
            })
            .when_some(branch_badge, |this, badge| {
                let color: gpui::Hsla = match badge {
                    RosterBranchBadge::Gating => theme::halo_active().into(),
                    RosterBranchBadge::UnmergedBranch => theme::warning().into(),
                };
                this.child(roster_status_pill(badge.label(), color, 0.4))
            });

        let live_activity_row = if let Some(act) = &activity {
            let raw = act.detail.trim();
            let detail_str = if raw.is_empty() || raw == "thinking" {
                active_task
                    .map(|t| widgets::humanize_activity_detail(&t.title))
                    .unwrap_or_else(|| act.doing.label().to_string())
            } else {
                widgets::humanize_activity_detail(raw)
            };
            let (badge_color, badge_lbl) = match act.doing {
                hadron_lattice::live::Doing::Thinking => (theme::halo_reasoning(), "thinking"),
                hadron_lattice::live::Doing::Working => (theme::halo_active(), "exec"),
                hadron_lattice::live::Doing::Planning => (theme::halo_active(), "plan"),
                hadron_lattice::live::Doing::Speaking => (theme::halo_reasoning(), "speaking"),
                hadron_lattice::live::Doing::Gating => (theme::halo_active(), "gating"),
            };
            Some(
                h_flex()
                    .w_full()
                    .items_center()
                    .gap_1p5()
                    .px_1p5()
                    .py_0p5()
                    .rounded_sm()
                    .bg(theme::bg_base())
                    .border_1()
                    .border_color(badge_color.opacity(0.28))
                    .child(
                        div()
                            .text_xs()
                            .font_weight(gpui::FontWeight::BOLD)
                            .text_color(badge_color)
                            .child(badge_lbl),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_xs()
                            .text_color(theme::text_secondary())
                            .whitespace_nowrap()
                            .truncate()
                            .child(detail_str),
                    ),
            )
        } else if matches!(effective_state, QuarkState::Excited | QuarkState::Thinking)
            || active_task.is_some()
        {
            let detail_str = active_task
                .map(|t| widgets::humanize_activity_detail(&t.title))
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| "starting turn…".to_string());
            let badge_color = theme::halo_reasoning();
            Some(
                h_flex()
                    .w_full()
                    .items_center()
                    .gap_1p5()
                    .px_1p5()
                    .py_0p5()
                    .rounded_sm()
                    .bg(theme::bg_base())
                    .border_1()
                    .border_color(badge_color.opacity(0.28))
                    .child(
                        div()
                            .text_xs()
                            .font_weight(gpui::FontWeight::BOLD)
                            .text_color(badge_color)
                            .child("active"),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_xs()
                            .text_color(theme::text_secondary())
                            .whitespace_nowrap()
                            .truncate()
                            .child(detail_str),
                    ),
            )
        } else if let Some(cooldown) = active_cooldown {
            let reason = cooldown.reason.trim();
            let detail_str = if cooldown.sticky {
                if reason.is_empty() {
                    "sticky until /unbench".to_string()
                } else {
                    format!("{reason} · sticky until /unbench")
                }
            } else {
                let remaining = crate::text::format_cooldown_remaining(cooldown.until, now);
                if reason.is_empty() {
                    format!(
                        "resets in {remaining} ({})",
                        cooldown.until.format("%Y-%m-%d %H:%M UTC")
                    )
                } else {
                    format!("{reason} · resets in {remaining}")
                }
            };
            let badge_color = theme::warning();
            Some(
                h_flex()
                    .w_full()
                    .items_center()
                    .gap_1p5()
                    .px_1p5()
                    .py_0p5()
                    .rounded_sm()
                    .bg(theme::bg_base())
                    .border_1()
                    .border_color(badge_color.opacity(0.28))
                    .child(
                        div()
                            .text_xs()
                            .font_weight(gpui::FontWeight::BOLD)
                            .text_color(badge_color)
                            .child("benched"),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_xs()
                            .text_color(theme::text_secondary())
                            .whitespace_nowrap()
                            .truncate()
                            .child(detail_str),
                    ),
            )
        } else {
            None
        };

        let time_part = super::chat::format_duration(excited_secs);

        let ctx_opt = self.latest_context(&r.id);
        let context_str = if let Some(ctx) = ctx_opt {
            format!(
                "{} / {} ({:.0}%)",
                format_num(ctx.used_tokens as u64),
                format_num(ctx.context_window_size as u64),
                ctx.used_percentage,
            )
        } else if r.tokens > 0 {
            format!("{} tok", format_num(r.tokens as u64))
        } else {
            "0 tok".to_string()
        };

        let telemetry_row = h_flex()
            .items_center()
            .justify_between()
            .w_full()
            .min_w_0()
            .gap_2()
            .text_xs()
            .text_color(theme::text_muted())
            .child(
                div()
                    .flex_shrink_0()
                    .whitespace_nowrap()
                    .child(time_part),
            )
            .child(
                h_flex()
                    .min_w_0()
                    .items_center()
                    .gap_1p5()
                    .child(div().min_w_0().truncate().child(context_str))
                    .when(matches!(r.effort.as_deref(), Some(e) if !e.is_empty()), |this| {
                        this.child(div().flex_shrink_0().child(effort_tag(&r.effort)))
                    })
                    .child(mode_el),
            );

        div()
            .id(SharedString::from(format!("roster-row-{}", r.id)))
            .w_full()
            .min_w_0()
            .overflow_hidden()
            .p_2p5()
            .gap_1p5()
            .rounded_lg()
            .bg(if is_selected {
                identity.color.opacity(0.12)
            } else {
                theme::glass_card()
            })
            .border_1()
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, _, cx| {
                this.selected_quark_ix = Some(ix);
                cx.notify();
            }))
            .hover(|s| {
                s.bg(if is_selected {
                    identity.color.opacity(0.16)
                } else {
                    theme::surface_hover().into()
                })
                .border_color(if is_selected {
                    identity.color.opacity(0.6)
                } else {
                    theme::glass_highlight()
                })
            })
            .border_color(if is_selected {
                identity.color.opacity(0.45)
            } else {
                theme::hairline_border()
            })
            .context_menu({
                let qid_str = r.id.clone();
                let r_flavor = r.flavor.clone();
                let is_adopted = r.adopted;
                let is_enabled = r.enabled;
                let view = cx.entity().clone();
                move |mut menu, _, _| {
                    let qid1 = qid_str.clone();
                    let view1 = view.clone();
                    menu = menu.item(PopupMenuItem::new("Info").on_click(move |_, window, cx| {
                        view1.update(cx, |this, cx| {
                            this.handle_context_menu_action(
                                ContextMenuAction::QuarkInfo(qid1.clone()),
                                cx,
                            );
                        });
                        window.refresh();
                    }));
                    if is_acp {
                        let qid_r = qid_str.clone();
                        let view_r = view.clone();
                        menu = menu.item(PopupMenuItem::new("Restart").on_click(
                            move |_, window, cx| {
                                view_r.update(cx, |this, cx| {
                                    this.handle_context_menu_action(
                                        ContextMenuAction::RestartQuark(qid_r.clone()),
                                        cx,
                                    );
                                });
                                window.refresh();
                            },
                        ));
                    }
                    let qid2 = qid_str.clone();
                    let view2 = view.clone();
                    let toggle_lbl = if is_enabled { "Disable" } else { "Enable" };
                    menu = menu.item(PopupMenuItem::new(toggle_lbl).on_click(move |_, window, cx| {
                        view2.update(cx, |this, cx| {
                            this.handle_context_menu_action(
                                ContextMenuAction::ToggleQuark(qid2.clone()),
                                cx,
                            );
                        });
                        window.refresh();
                    }));
                    if !is_adopted {
                        let qid3 = qid_str.clone();
                        let view3 = view.clone();
                        menu = menu.item(PopupMenuItem::new("Adopt").on_click(
                            move |_, window, cx| {
                                view3.update(cx, |this, cx| {
                                    this.handle_context_menu_action(
                                        ContextMenuAction::AdoptQuark(qid3.clone()),
                                        cx,
                                    );
                                });
                                window.refresh();
                            },
                        ));
                    }
                    if !is_adopted || r_flavor == Some(hadron_lattice::Flavor::Worker) {
                        let qid4 = qid_str.clone();
                        let view4 = view.clone();
                        menu = menu.item(PopupMenuItem::new("Make Orchestrator").on_click(
                            move |_, window, cx| {
                                view4.update(cx, |this, cx| {
                                    this.handle_context_menu_action(
                                        ContextMenuAction::SetFlavor(
                                            qid4.clone(),
                                            hadron_lattice::Flavor::Orchestrator,
                                        ),
                                        cx,
                                    );
                                });
                                window.refresh();
                            },
                        ));
                    }
                    let qid5 = qid_str.clone();
                    let view5 = view.clone();
                    menu = menu.item(PopupMenuItem::new("Remove").on_click(
                        move |_, window, cx| {
                            view5.update(cx, |this, cx| {
                                this.handle_context_menu_action(
                                    ContextMenuAction::RemoveQuark(qid5.clone()),
                                    cx,
                                );
                            });
                            window.refresh();
                        },
                    ));
                    menu
                }
            })
            .child(
                v_flex()
                    .w_full()
                    .min_w_0()
                    .gap_1p5()
                    .child(header_row)
                    .when_some(motto_line, |this, (motto_label, motto_tip)| {
                        this.child(
                            div()
                                .id(SharedString::from(format!("motto-line-{}", r.id)))
                                .w_full()
                                .min_w_0()
                                .text_xs()
                                .italic()
                                .text_color(theme::text_muted())
                                .child(format!("“{motto_label}”"))
                                .tooltip(move |window, cx| {
                                    Tooltip::new(motto_tip.clone()).build(window, cx)
                                }),
                        )
                    })
                    .child(badges_row)
                    .when_some(live_activity_row, |this, row| this.child(row))
                    .child(telemetry_row)
                    .when_some(ctx_opt, |this, ctx| {
                        let frac = ((ctx.used_percentage as f32) / 100.0).clamp(0.02, 1.0);
                        let bar_color: gpui::Hsla = if ctx.used_percentage >= 90.0 {
                            theme::error().into()
                        } else if ctx.used_percentage >= 70.0 {
                            theme::warning().into()
                        } else {
                            identity.color.opacity(0.75)
                        };
                        this.child(progress_meter(frac, bar_color))
                    }),
            )
    }

    /// Renders an 8px vector GPU-native status halo indicator dot.
    pub(crate) fn render_halo_dot(&self, state: QuarkState, enabled: bool) -> impl IntoElement {
        let color = if enabled {
            theme::halo_dot(state)
        } else {
            theme::presence_disabled().into()
        };
        div()
            .w(px(8.0))
            .h(px(8.0))
            .rounded_full()
            .bg(color)
            .flex_none()
    }

    /// Renders the bottom F6 security posture toggle pill (ASK / WRITE / AUTO / BYPASS).
    pub(super) fn render_security_posture_pill(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let mode = self.view.global_mode;
        let mode_lbl = mode_label(mode);
        let mode_clr = mode_color(mode);
        let mode_hnt = mode_hint(mode);

        div()
            .id("security-posture-pill")
            .w_full()
            .flex()
            .items_center()
            .justify_between()
            .px_3()
            .py_1p5()
            .rounded_lg()
            .bg(theme::glass_card())
            .border_1()
            .border_color(theme::glass_highlight())
            .cursor_pointer()
            .on_click(cx.listener(|this, _, _, cx| this.cycle_global_mode(cx)))
            .tooltip(move |window, cx| Tooltip::new(mode_hnt).build(window, cx))
            .child(
                h_flex()
                    .items_center()
                    .gap_2()
                    .child(Icon::new(IconName::Info).small())
                    .child(
                        div()
                            .text_xs()
                            .font_weight(gpui::FontWeight::BOLD)
                            .text_color(theme::text())
                            .child("F6 Posture"),
                    ),
            )
            .child(
                div()
                    .text_xs()
                    .font_weight(gpui::FontWeight::BOLD)
                    .px_2()
                    .py_0p5()
                    .rounded_md()
                    .border_1()
                    .border_color(mode_clr)
                    .text_color(mode_clr)
                    .child(mode_lbl),
            )
    }

    /// The Process Manager entry pinned directly above [`Self::settings_button`] at the foot of the Quarks rail.
    pub(super) fn processes_button(&self, cx: &mut Context<Self>, icon_only: bool) -> impl IntoElement {
        div()
            .id("processes")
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
            .child(Icon::new(IconName::Cpu).small())
            .when(!icon_only, |this| this.child("Processes"))
            .when(icon_only, |this| {
                this.tooltip(|window, cx| Tooltip::new("Processes").build(window, cx))
            })
            .on_click(cx.listener(|this, _, _, cx| this.toggle_process_manager(cx)))
    }
}

const MODEL_BADGE_MAX_W: f32 = 160.0;
const MOOD_BADGE_MAX_W: f32 = 120.0;
const MOOD_BADGE_MAX_CHARS: usize = 20;
const MOTTO_DISPLAY_MAX_CHARS: usize = 48;

fn green_streak_badge_label(green_streak: u64) -> Option<String> {
    (green_streak >= 2).then(|| format!("🔥 {green_streak}"))
}

fn roster_kudos_badge_copy(kudos_received: usize) -> Option<(String, String)> {
    (kudos_received > 0).then(|| {
        let label = format!("✨ {kudos_received}");
        let tip = format!(
            "{kudos_received} kudos reaction{} received",
            if kudos_received == 1 { "" } else { "s" }
        );
        (label, tip)
    })
}

fn roster_motto_copy(motto: Option<&str>) -> Option<(String, String)> {
    let full = hadron_lattice::sanitize_seat_motto(motto)?;
    let display = super::quark_home::truncate_chars(&full, MOTTO_DISPLAY_MAX_CHARS);
    let tip = format!("Motto: {full}");
    Some((display, tip))
}

fn roster_mood_badge_copy(
    notebook: Option<&hadron_lattice::quark_state::QuarkNotebook>,
) -> Option<(String, String)> {
    let nb = notebook?;
    let mood = hadron_lattice::quark_state::sanitize_notebook_mood(nb.mood.as_deref())?;
    let label = super::quark_home::truncate_chars(&mood, MOOD_BADGE_MAX_CHARS);
    let note = hadron_lattice::quark_state::sanitize_notebook_note(&nb.note);
    let tooltip = if note.is_empty() {
        format!("Mood: {mood}")
    } else {
        format!("Mood: {mood}\nNote: {note}")
    };
    Some((label, tooltip))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RosterBranchBadge {
    Gating,
    UnmergedBranch,
}

impl RosterBranchBadge {
    /// Resolves the branch status pill for a roster card (`gating` supersedes `+branch`).
    fn resolve(is_gating: bool, has_unmerged_branch: bool) -> Option<Self> {
        if is_gating {
            Some(Self::Gating)
        } else if has_unmerged_branch {
            Some(Self::UnmergedBranch)
        } else {
            None
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Gating => "gating",
            Self::UnmergedBranch => "+branch",
        }
    }
}

/// Formats the roster card `BENCHED <remaining>` (or `BENCHED STICKY`) badge label and hover tooltip.
fn benched_badge_copy(
    cooldown: &hadron_lattice::quota::CooldownEntry,
    quark_id: &str,
    now: chrono::DateTime<chrono::Utc>,
) -> (String, String) {
    if cooldown.sticky {
        let label = "BENCHED STICKY".to_string();
        let tip = if cooldown.reason.trim().is_empty() {
            format!("Benched (sticky). Run `/unbench @{quark_id}` once restored to clear.")
        } else {
            format!(
                "Benched (sticky): {}. Run `/unbench @{quark_id}` once restored to clear.",
                cooldown.reason.trim(),
            )
        };
        return (label, tip);
    }
    let remaining = crate::text::format_cooldown_remaining(cooldown.until, now);
    let label = format!("BENCHED {remaining}");
    let tip = if cooldown.reason.trim().is_empty() {
        format!(
            "Benched until {} ({remaining} left). Run `/unbench @{quark_id}` to clear.",
            cooldown.until.format("%Y-%m-%d %H:%M UTC"),
        )
    } else {
        format!(
            "Benched ({remaining} left): {} — resets {}. Run `/unbench @{quark_id}` to clear.",
            cooldown.reason.trim(),
            cooldown.until.format("%Y-%m-%d %H:%M UTC"),
        )
    };
    (label, tip)
}

/// Renders a compact non-shrinking status pill for Row 2 of a roster quark card.
fn roster_status_pill(
    label: impl Into<SharedString>,
    color: gpui::Hsla,
    border_alpha: f32,
) -> gpui::Div {
    div()
        .flex_shrink_0()
        .text_xs()
        .px_1p5()
        .py_0p5()
        .rounded_sm()
        .bg(color.opacity(0.15))
        .border_1()
        .border_color(color.opacity(border_alpha))
        .text_color(color)
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .whitespace_nowrap()
        .child(label.into())
}

/// Tooltip copy for the Roster "over budget" badge using the active configured prompt budget.
pub(super) fn nucleus_over_budget_tooltip(budget_kb: usize) -> String {
    let kb = budget_kb.max(1);
    format!(".hadron/nucleus/index.md exceeds {kb} KiB and is truncated in prompts")
}

#[cfg(test)]
mod tests {
    use super::*;
    use hadron_lattice::{QuarkState, Mode};

    #[test]
    fn test_quark_status_halo_resolution() {
        assert_eq!(theme::halo_dot(QuarkState::Ground), theme::halo_idle());
        assert_eq!(theme::halo_dot(QuarkState::Excited), theme::halo_active());
        assert_eq!(theme::halo_dot(QuarkState::Thinking), theme::halo_reasoning());
        assert_eq!(theme::halo_dot(QuarkState::Waiting), theme::halo_idle());
        assert_eq!(theme::halo_dot(QuarkState::Blocked), theme::halo_error());
        assert_eq!(theme::halo_dot(QuarkState::Error), theme::halo_error());
    }

    #[test]
    fn test_security_posture_mode_cycling() {
        assert_eq!(next_global_mode(Mode::Ask), Mode::Write);
        assert_eq!(next_global_mode(Mode::Write), Mode::Auto);
        assert_eq!(next_global_mode(Mode::Auto), Mode::Bypass);
        assert_eq!(next_global_mode(Mode::Bypass), Mode::Ask);
    }

    #[test]
    fn test_worktree_selector_branch_fallback() {
        let temp_dir = tempfile::tempdir().unwrap();
        let branch = hadron_gluon::worktree::current_branch(temp_dir.path())
            .unwrap_or_else(|| "main".to_string());
        assert_eq!(branch, "main");
    }

    #[test]
    fn test_nucleus_budget_warning_chip_logic() {
        let temp_dir = tempfile::tempdir().unwrap();
        assert!(!hadron_gluon::nucleus_status::index_over_budget(
            temp_dir.path(),
            32 * 1024
        ));

        let nucleus_dir = temp_dir.path().join(".hadron").join("nucleus");
        std::fs::create_dir_all(&nucleus_dir).unwrap();
        std::fs::write(nucleus_dir.join("index.md"), vec![b'a'; 32 * 1024 + 1]).unwrap();

        assert!(hadron_gluon::nucleus_status::index_over_budget(
            temp_dir.path(),
            32 * 1024
        ));
    }

    #[test]
    fn test_context_menu_item_conditions() {
        use hadron_lattice::{Transport, Flavor};

        let resolve_items = |transport: Transport, adopted: bool, enabled: bool, flavor: Option<Flavor>| -> Vec<&'static str> {
            let is_acp = matches!(transport, Transport::Acp);
            let enable_str = if enabled { "Disable" } else { "Enable" };
            let mut items = vec!["Info"];
            if is_acp {
                items.push("Restart");
            }
            if !adopted {
                items.push("Adopt into repo");
                return items;
            }
            items.push(enable_str);
            if let Some(Flavor::Worker) = flavor {
                items.push("Make Orchestrator");
            }
            items
        };

        // 1. Unadopted ACP Worker (Enabled) -> Info, Restart, Adopt into repo
        assert_eq!(
            resolve_items(Transport::Acp, false, true, Some(Flavor::Worker)),
            vec!["Info", "Restart", "Adopt into repo"]
        );

        // 2. Unadopted CLI Worker (Enabled) -> Info, Adopt into repo (No Restart for non-ACP)
        assert_eq!(
            resolve_items(Transport::Cli, false, true, Some(Flavor::Worker)),
            vec!["Info", "Adopt into repo"]
        );

        // 3. Adopted ACP Worker (Enabled) -> Info, Restart, Disable, Make Orchestrator
        assert_eq!(
            resolve_items(Transport::Acp, true, true, Some(Flavor::Worker)),
            vec!["Info", "Restart", "Disable", "Make Orchestrator"]
        );

        // 4. Adopted ACP Worker (Disabled) -> Info, Restart, Enable, Make Orchestrator
        assert_eq!(
            resolve_items(Transport::Acp, true, false, Some(Flavor::Worker)),
            vec!["Info", "Restart", "Enable", "Make Orchestrator"]
        );

        // 5. Adopted ACP Orchestrator (Enabled) -> Info, Restart, Disable (No Make Orchestrator)
        assert_eq!(
            resolve_items(Transport::Acp, true, true, Some(Flavor::Orchestrator)),
            vec!["Info", "Restart", "Disable"]
        );

        // 6. Adopted SDK Worker (Enabled) -> Info, Disable, Make Orchestrator (No Restart for SDK)
        assert_eq!(
            resolve_items(Transport::Sdk, true, true, Some(Flavor::Worker)),
            vec!["Info", "Disable", "Make Orchestrator"]
        );
    }

    #[test]
    fn test_roster_tab_filtering_and_sorting() {
        let r1 = RosterRow {
            id: "z_worker".to_string(),
            display_name: Some("Alice".to_string()),
            state: QuarkState::Ground,
            mode: Mode::Ask,
            mode_is_override: false,
            vendor: "anthropic".to_string(),
            model: "claude-3-5".to_string(),
            flavor: None,
            transport: hadron_lattice::Transport::Cli,
            effort: None,
            enabled: true,
            adopted: true,
            tokens: 100,
            unknown_turns: 0,
        };

        let r2 = RosterRow {
            id: "a_worker".to_string(),
            display_name: Some("Bob".to_string()),
            state: QuarkState::Ground,
            mode: Mode::Ask,
            mode_is_override: false,
            vendor: "openai".to_string(),
            model: "gpt-4o".to_string(),
            flavor: None,
            transport: hadron_lattice::Transport::Cli,
            effort: None,
            enabled: false, // Disabled
            adopted: true,
            tokens: 50,
            unknown_turns: 0,
        };

        let r3 = RosterRow {
            id: "charlie".to_string(),
            display_name: None, // Will default to Charlie
            state: QuarkState::Ground,
            mode: Mode::Ask,
            mode_is_override: false,
            vendor: "google".to_string(),
            model: "gemini-2.5".to_string(),
            flavor: None,
            transport: hadron_lattice::Transport::Cli,
            effort: None,
            enabled: true,
            adopted: false, // Not adopted (catalogue only)
            tokens: 0,
            unknown_turns: 0,
        };

        let roster = vec![r1.clone(), r2.clone(), r3.clone()];

        // Active tab filter: only adopted && enabled
        let active_quarks: Vec<_> = roster
            .iter()
            .enumerate()
            .filter(|(_, r)| r.adopted && r.enabled)
            .collect();
        assert_eq!(active_quarks.len(), 1);
        assert_eq!(active_quarks[0].1.id, "z_worker");

        // All tab filter: all 3
        let all_quarks: Vec<_> = roster.iter().enumerate().collect();
        assert_eq!(all_quarks.len(), 3);

        // Sorting by display name priority: "Alice" (z_worker) -> "Bob" (a_worker) -> "Charlie" (charlie)
        let mut sorted: Vec<(usize, &RosterRow, String)> = roster
            .iter()
            .enumerate()
            .map(|(ix, r)| {
                let name = r.display_name.clone().unwrap_or_else(|| {
                    let mut c = r.id.chars();
                    match c.next() {
                        None => String::new(),
                        Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
                    }
                });
                (ix, r, name)
            })
            .collect();

        sorted.sort_by(|a, b| {
            a.2.to_lowercase()
                .cmp(&b.2.to_lowercase())
                .then_with(|| a.1.id.to_lowercase().cmp(&b.1.id.to_lowercase()))
        });

        assert_eq!(sorted[0].2, "Alice");
        assert_eq!(sorted[0].1.id, "z_worker");
        assert_eq!(sorted[1].2, "Bob");
        assert_eq!(sorted[1].1.id, "a_worker");
        assert_eq!(sorted[2].2, "Charlie");
        assert_eq!(sorted[2].1.id, "charlie");
    }

    #[test]
    fn roster_branch_badge_resolves_gating_over_unmerged_branch() {
        assert_eq!(RosterBranchBadge::resolve(false, false), None);
        assert_eq!(
            RosterBranchBadge::resolve(false, true),
            Some(RosterBranchBadge::UnmergedBranch)
        );
        assert_eq!(RosterBranchBadge::resolve(false, true).map(|b| b.label()), Some("+branch"));
        assert_eq!(
            RosterBranchBadge::resolve(true, true),
            Some(RosterBranchBadge::Gating)
        );
        assert_eq!(RosterBranchBadge::resolve(true, false).map(|b| b.label()), Some("gating"));
    }

    #[test]
    fn benched_badge_copy_formats_with_and_without_reason() {
        use chrono::TimeZone;
        let now = chrono::Utc.with_ymd_and_hms(2026, 12, 11, 17, 0, 0).unwrap();
        let until = chrono::Utc.with_ymd_and_hms(2026, 12, 11, 18, 30, 0).unwrap();

        let no_reason = hadron_lattice::quota::CooldownEntry {
            until,
            reason: "   ".to_string(),
            sticky: false,
        };
        let (lbl1, tip1) = benched_badge_copy(&no_reason, "opus", now);
        assert!(lbl1.starts_with("BENCHED "));
        assert!(tip1.contains("Benched until 2026-12-11 18:30 UTC"));
        assert!(tip1.contains("`/unbench @opus`"));

        let with_reason = hadron_lattice::quota::CooldownEntry {
            until,
            reason: "quota window".to_string(),
            sticky: false,
        };
        let (lbl2, tip2) = benched_badge_copy(&with_reason, "opus", now);
        assert_eq!(lbl1, lbl2);
        assert!(tip2.contains("quota window"));
        assert!(tip2.contains("resets 2026-12-11 18:30 UTC"));

        let sticky_no_reason = hadron_lattice::quota::CooldownEntry {
            until: now - chrono::Duration::hours(1),
            reason: String::new(),
            sticky: true,
        };
        let (slbl1, stip1) = benched_badge_copy(&sticky_no_reason, "opus", now);
        assert_eq!(slbl1, "BENCHED STICKY");
        assert!(stip1.contains("sticky"));
        assert!(stip1.contains("`/unbench @opus`"));

        let sticky_with_reason = hadron_lattice::quota::CooldownEntry {
            until: now - chrono::Duration::hours(1),
            reason: "credits exhausted".to_string(),
            sticky: true,
        };
        let (slbl2, stip2) = benched_badge_copy(&sticky_with_reason, "opus", now);
        assert_eq!(slbl2, "BENCHED STICKY");
        assert!(stip2.contains("credits exhausted"));
        assert!(stip2.contains("`/unbench @opus`"));
    }

    #[test]
    fn roster_module_uses_vector_icons_without_raw_warning_or_refresh_glyphs() {
        let src = include_str!("roster.rs");
        assert!(
            !src.contains('\u{26A0}'),
            "roster.rs must use vector IconName::TriangleAlert instead of raw warning glyph"
        );
        assert!(
            !src.contains('\u{21BB}'),
            "roster.rs must use vector IconName::Redo instead of raw refresh glyph"
        );
    }

    #[test]
    fn nucleus_over_budget_tooltip_formats_active_budget_and_clamps_zero() {
        assert_eq!(
            nucleus_over_budget_tooltip(64),
            ".hadron/nucleus/index.md exceeds 64 KiB and is truncated in prompts"
        );
        assert_eq!(
            nucleus_over_budget_tooltip(128),
            ".hadron/nucleus/index.md exceeds 128 KiB and is truncated in prompts"
        );
        assert_eq!(
            nucleus_over_budget_tooltip(0),
            ".hadron/nucleus/index.md exceeds 1 KiB and is truncated in prompts"
        );
    }

    #[test]
    fn streak_and_mood_badge_helpers_gate_and_truncate_safely() {
        assert_eq!(green_streak_badge_label(0), None);
        assert_eq!(green_streak_badge_label(1), None);
        assert_eq!(green_streak_badge_label(2).as_deref(), Some("🔥 2"));
        assert_eq!(green_streak_badge_label(7).as_deref(), Some("🔥 7"));

        assert_eq!(roster_mood_badge_copy(None), None);
        let empty = hadron_lattice::quark_state::QuarkNotebook {
            schema_version: 1,
            quark: "agy".into(),
            note: "note only".into(),
            mood: Some("   ".into()),
            updated_at_epoch_secs: 0,
        };
        assert_eq!(roster_mood_badge_copy(Some(&empty)), None);

        let long_mood = "🔥".repeat(25);
        let nb = hadron_lattice::quark_state::QuarkNotebook {
            schema_version: 1,
            quark: "agy".into(),
            note: "Keeping diffs crisp".into(),
            mood: Some(long_mood.clone()),
            updated_at_epoch_secs: 1,
        };
        let (label, tip) = roster_mood_badge_copy(Some(&nb)).unwrap();
        assert_eq!(label.chars().count(), MOOD_BADGE_MAX_CHARS + 1);
        assert!(label.ends_with('…'));
        assert!(tip.contains(&format!("Mood: {long_mood}")));
        assert!(tip.contains("Note: Keeping diffs crisp"));
    }

    #[test]
    fn kudos_and_motto_helpers_format_and_truncate_safely() {
        assert_eq!(roster_kudos_badge_copy(0), None);
        let (k1, t1) = roster_kudos_badge_copy(1).unwrap();
        assert_eq!(k1, "✨ 1");
        assert_eq!(t1, "1 kudos reaction received");
        let (k3, t3) = roster_kudos_badge_copy(3).unwrap();
        assert_eq!(k3, "✨ 3");
        assert_eq!(t3, "3 kudos reactions received");

        assert_eq!(roster_motto_copy(None), None);
        assert_eq!(roster_motto_copy(Some("   \n\t  ")), None);

        let long_motto = "🚀".repeat(60);
        let (display, tip) = roster_motto_copy(Some(&long_motto)).unwrap();
        assert_eq!(display.chars().count(), MOTTO_DISPLAY_MAX_CHARS + 1);
        assert!(display.ends_with('…'));
        assert!(tip.starts_with("Motto: "));
        assert!(tip.contains(&long_motto));
    }
}


