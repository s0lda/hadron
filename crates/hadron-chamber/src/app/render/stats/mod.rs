mod eval;

use super::*;

impl super::Chamber {
    /// The most recent context reading published by `qid` in the live field: the last
    /// message that actually carries `usage.context`, not merely the last message. A
    /// quark's trailing rows are usually turn-less status pings with no usage, so a plain
    /// `rfind(last row)` lands on one of those and reports "no context" even when a
    /// reading exists earlier this window — which is why the Current gauge showed for
    /// some quarks and not others.
    pub(super) fn latest_context(&self, qid: &str) -> Option<&hadron_lattice::ContextUsage> {
        latest_context(&self.view.messages, qid)
    }

    /// The most recent *live* quota buckets `qid` published in the live field. Like
    /// [`Self::latest_context`], this is a live gauge, not a window-summed quantity —
    /// a bucket only changes when the provider sends a fresh reading, which may predate
    /// the window's cutoff (in particular [`StatsWindow::Current`]'s "since the last
    /// human message" truncation), so it reads identically regardless of which stats
    /// window tab is selected rather than going missing on some of them. A bucket whose
    /// `reset_time` has already passed is spent history, not current state, and is
    /// dropped — see [`hadron_lattice::quota::is_bucket_live`].
    fn latest_quota(&self, qid: &str) -> Vec<hadron_lattice::QuotaBucket> {
        latest_quota(&self.view.messages, qid, chrono::Utc::now())
    }

    /// [`Self::latest_quota`], but when `qid` has none of its own, falls back to the
    /// newest live reading from a same-`vendor` peer: a subscription quota is billed
    /// per account, not per seat (`acp-claude` and `acp-claude-2` both draw on one
    /// claude.ai plan), so a seat that never reported quota itself can still show the
    /// account's real number instead of nothing. The returned `bool` marks a fallback
    /// reading so the renderer can label it "account-shared" rather than implying
    /// `qid` reported it. **Must run after `latest_quota`'s staleness filter** — a peer
    /// fallback shipped before that filter would copy a stale reading onto every seat.
    fn quota_for_display(&self, qid: &str) -> (Vec<hadron_lattice::QuotaBucket>, bool) {
        let vendor = self
            .view
            .roster
            .iter()
            .find(|r| r.id == qid)
            .map(|r| r.vendor.clone())
            .filter(|v| !v.is_empty());
        let Some(vendor) = vendor else {
            return (self.latest_quota(qid), false);
        };
        let roster = &self.view.roster;
        quota_with_fallback(
            &self.view.messages,
            |from| roster.iter().any(|r| r.id == from && r.vendor == vendor),
            qid,
            chrono::Utc::now(),
        )
    }

    pub(super) fn info_panel_overlay(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let Some(qid) = self.info_panel.clone() else {
            return gpui::div().into_any_element();
        };
        let Some(roster_row) = self.view.roster.iter().find(|r| r.id == qid).cloned() else {
            self.info_panel = None;
            return gpui::div().into_any_element();
        };
        let q_color = self.color_for(&qid);
        let resolved = self.resolve_identity(&qid);

        let stats = if let Some(cached) = self.cached_stats.borrow().get(&self.stats_window) {
            if cached.messages_len == self.view.messages.len()
                && cached.archived_len == self.archived_messages.len()
                && cached.roster_len == self.view.roster.len()
            {
                cached.stats.clone()
            } else {
                self.view
                    .stats_for(&self.archived_messages, self.stats_window, chrono::Utc::now())
            }
        } else {
            self.view
                .stats_for(&self.archived_messages, self.stats_window, chrono::Utc::now())
        };
        let q_stats = stats
            .per_quark
            .iter()
            .find(|(id, _)| id == &qid)
            .map(|(_, s)| s.clone())
            .unwrap_or_default();
        let leaderboard = self.build_swarm_leaderboard_entries(&stats.per_quark);

        // Effort + session mode live on the resolved seat, not the roster row.
        let seat = resolve_team(&self.team, &self.global)
            .quarks
            .into_iter()
            .find(|s| s.id.as_str() == qid);
        let effort = seat.as_ref().and_then(|s| s.effort.clone());

        let flavor_str = match &roster_row.flavor {
            Some(hadron_lattice::Flavor::Orchestrator) => "Orchestrator",
            Some(hadron_lattice::Flavor::Worker) => "Worker",
            None => "—",
        };
        // For ACP the "Agent" is the boot command the daemon runs (genuinely more info
        // than repeating the provider); an absent command means "resolve the default from
        // the provider". CLI seats are driven by the in-process adapter.
        let agent_str = match roster_row.transport {
            hadron_lattice::Transport::Acp => seat
                .as_ref()
                .and_then(|s| s.command.as_ref())
                .map(|c| {
                    if c.args.is_empty() {
                        c.program.clone()
                    } else {
                        format!("{} {}", c.program, c.args.join(" "))
                    }
                })
                .unwrap_or_else(|| format!("default ({})", roster_row.vendor)),
            hadron_lattice::Transport::Cli => "hadron-adapter".to_string(),
            hadron_lattice::Transport::Sdk => "unsupported — use ACP or CLI".to_string(),
            hadron_lattice::Transport::Http => seat
                .as_ref()
                .and_then(|s| s.http_base_url.clone())
                .unwrap_or_else(|| format!("default ({})", roster_row.vendor)),
        };
        let model_str = match roster_row.model_label() {
            label if label.is_empty() => "—".to_string(),
            label => label,
        };
        let transport_str = match roster_row.transport {
            hadron_lattice::Transport::Cli => "CLI (one-shot)",
            hadron_lattice::Transport::Acp => "ACP (resident)",
            hadron_lattice::Transport::Sdk => "SDK (unsupported)",
            hadron_lattice::Transport::Http => "HTTP (local server)",
        };

        // Presence: a live (adopted + enabled) quark shows its state colour, overridden
        // to Excited while it has fresh live activity — matching the roster row and rail
        // strip so the dot never disagrees with what the quark is actually doing.
        let activity = self.last_live_activities.get(&qid).and_then(|a| a.clone());
        let effective_state = effective_presence_state(
            roster_row.state,
            roster_row.adopted,
            roster_row.enabled,
            activity.is_some(),
        );
        let live = roster_row.adopted && roster_row.enabled;
        let (dot_color, presence_txt) = if live {
            (
                theme::presence(effective_state),
                theme::presence_label(effective_state).to_string(),
            )
        } else if !roster_row.adopted {
            (theme::presence_disabled(), "available — not adopted here".to_string())
        } else {
            (theme::presence_disabled(), "disabled".to_string())
        };

        // Header: avatar + display name + a live presence line.
        let header = h_flex()
            .gap_3()
            .items_center()
            .child(identity_avatar(&resolved, 46.0))
            .child(
                v_flex()
                    .gap_1()
                    .child(
                        div()
                            .text_lg()
                            .font_weight(gpui::FontWeight::BOLD)
                            .text_color(q_color)
                            .child(resolved.name.clone()),
                    )
                    .child(
                        h_flex()
                            .gap_1p5()
                            .items_center()
                            .child(div().size(px(8.0)).rounded_full().bg(dot_color))
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(theme::text_muted())
                                    .child(presence_txt),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(theme::text_muted())
                                    .child(format!("· {qid}")),
                            ),
                    ),
            );

        // A coloured permission chip (always shown, unlike the roster's override-only tag).
        let pm = roster_row.mode;
        let perm_chip = h_flex()
            .gap_2()
            .items_center()
            .child(
                div()
                    .px_2()
                    .py_0p5()
                    .rounded_md()
                    .text_xs()
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .bg(mode_color(pm).opacity(0.18))
                    .border_1()
                    .border_color(mode_color(pm).opacity(0.5))
                    .text_color(mode_color(pm))
                    .child(mode_label(pm)),
            )
            .child(div().text_xs().text_color(theme::text_muted()).child(
                if roster_row.mode_is_override { "override" } else { "global default" },
            ));

        // Force-restart action — only for a resident (ACP) seat, which is the only kind
        // that holds a live subprocess to reap; a one-shot CLI seat has nothing between
        // turns. Reaps the session (aborting any in-flight turn); it re-boots fresh on
        // its next mention. This is the human's manual override for a wedged agent. Lives
        // in the Identity tab (it acts on *this* quark, not on its wiring).
        let restart_action: Option<gpui::AnyElement> =
            matches!(roster_row.transport, hadron_lattice::Transport::Acp).then(|| {
                let rid = qid.clone();
                h_flex()
                    .w_full()
                    .justify_between()
                    .gap_4()
                    .items_center()
                    .text_sm()
                    .child(div().flex_none().text_color(theme::text_muted()).child("Session"))
                    .child(
                        widgets::chip_button("info-restart")
                            .px_2p5()
                            .py_1()
                            .text_sm()
                            .text_color(theme::text())
                            .child(Icon::new(IconName::Redo).xsmall())
                            .child("Restart agent")
                            .on_click(
                                cx.listener(move |this, _, _, cx| this.reboot_quark(&rid, cx)),
                            ),
                    )
                    .into_any_element()
            });

        let current_model = seat
            .as_ref()
            .map(|s| s.model.trim().to_string())
            .unwrap_or_else(|| {
                if model_str == "—" {
                    String::new()
                } else {
                    model_str.clone()
                }
            });
        let available_models = self.models_for_quark(&qid, &roster_row.vendor);
        let model_key = (qid.clone(), current_model.clone(), available_models.clone());
        if self.info_model_select_key.as_ref() != Some(&model_key) {
            self.info_model_select_key = Some(model_key);
            let delegate = create_model_delegate("Inherit", &available_models, Some(&current_model));
            self.info_model_select_state.update(cx, |s, cx| {
                s.set_items(delegate, window, cx);
                if !current_model.is_empty() {
                    s.set_selected_value(&current_model.clone().into(), window, cx);
                } else {
                    s.set_selected_value(&"".into(), window, cx);
                }
            });
        }

        let current_effort = effort.clone().unwrap_or_default();
        let available_efforts = self.efforts_for_quark(&qid);
        let effort_key = (qid.clone(), current_effort.clone(), available_efforts.clone());
        if self.info_effort_select_key.as_ref() != Some(&effort_key) {
            self.info_effort_select_key = Some(effort_key);
            let delegate = create_model_delegate("Inherit", &available_efforts, Some(&current_effort));
            self.info_effort_select_state.update(cx, |s, cx| {
                s.set_items(delegate, window, cx);
                if !current_effort.is_empty() {
                    s.set_selected_value(&current_effort.clone().into(), window, cx);
                } else {
                    s.set_selected_value(&"".into(), window, cx);
                }
            });
        }

        let make_model_row = |select_state: &Entity<SelectState<ModelSelectDelegate>>| {
            h_flex()
                .w_full()
                .justify_between()
                .gap_4()
                .items_center()
                .text_sm()
                .child(div().flex_none().text_color(theme::text_muted()).child("Model"))
                .child(
                    div().w(px(260.0)).child(
                        Select::new(select_state)
                            .w_full()
                            .placeholder("Select model...")
                            .search_placeholder("Search models..."),
                    ),
                )
        };

        let make_effort_row = |select_state: &Entity<SelectState<ModelSelectDelegate>>| {
            h_flex()
                .w_full()
                .justify_between()
                .gap_4()
                .items_center()
                .text_sm()
                .child(div().flex_none().text_color(theme::text_muted()).child("Effort"))
                .child(
                    div().w(px(260.0)).child(
                        Select::new(select_state)
                            .w_full()
                            .placeholder("Select reasoning effort..."),
                    ),
                )
        };

        let mut config_section = v_flex()
            .gap_1p5()
            .child(panel_eyebrow("CONFIGURATION"))
            .child(kv_row("Vendor", roster_row.vendor.clone()))
            .child(kv_row("Agent", agent_str))
            .child(make_model_row(&self.info_model_select_state))
            .child(kv_row("Transport", transport_str))
            .when(!available_efforts.is_empty(), |this| {
                this.child(make_effort_row(&self.info_effort_select_state))
            });
        // The Permission chip below is the single authority control (it replaced the
        // Claude-specific ACP `mode_config`), so `mode_config` is deliberately not shown
        // here — showing both would just relocate the duplication it was meant to remove.
        config_section = config_section.child(
            h_flex()
                .w_full()
                .justify_between()
                .gap_4()
                .items_center()
                .text_sm()
                .child(div().flex_none().text_color(theme::text_muted()).child("Permission"))
                .child(perm_chip),
        );

        // --- Home section (Identity + Personal Telemetry + Notebook/Mood) ---
        let home_snap =
            crate::app::render::quark_home::QuarkTelemetrySnapshot::from_stats_messages_and_notebook(
                &qid,
                &q_stats,
                &self.view.messages,
                self.quark_notebooks.get(&qid),
                seat.as_ref().and_then(|s| s.motto.as_deref()),
            );
        let mut home_section = v_flex()
            .gap_1p5()
            .child(panel_eyebrow("IDENTITY"))
            .child(kv_row("Role", flavor_str))
            .child(kv_row(
                "State",
                if roster_row.enabled { "enabled" } else { "disabled" },
            ))
            .child(kv_row(
                "Adoption",
                if roster_row.adopted { "adopted in this repo" } else { "available (catalogue)" },
            ))
            .when_some(home_snap.mood.clone(), |this, mood| {
                this.child(kv_row("Mood", mood))
            })
            .when_some(home_snap.motto.clone(), |this, motto| {
                this.child(
                    h_flex()
                        .w_full()
                        .min_w_0()
                        .justify_between()
                        .gap_4()
                        .text_sm()
                        .child(div().flex_none().text_color(theme::text_muted()).child("Motto"))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_right()
                                .italic()
                                .text_color(theme::text_secondary())
                                .child(format!("“{motto}”")),
                        ),
                )
            })
            // Restart lives here on Home alongside Identity status; ACP-only, else None.
            .children(restart_action)
            .child(div().mt_2().child(panel_eyebrow("PERSONAL TELEMETRY & PERFORMANCE")))
            .child(kv_row("Total turns", home_snap.total_turns.to_string()))
            .child(kv_row("Landed commits", home_snap.landed_commits.to_string()))
            .child(kv_row(
                "Gate pass rate",
                format_quark_gate_pass_rate(
                    home_snap.gate_pass_rate_pct,
                    home_snap.gate_passes,
                    home_snap.gate_attempts,
                ),
            ))
            .child(kv_row(
                "Green streak",
                format_quark_green_streak(home_snap.green_streak),
            ))
            .child(kv_row("Best streak", home_snap.best_green_streak.to_string()))
            .child(kv_row(
                "Kudos received",
                format_kudos_value(home_snap.kudos_received),
            ))
            .child(kv_row("Fresh spent", format!("{} tokens", format_num(q_stats.fresh))))
            .child(kv_row(
                "Cache efficiency",
                format!("{:.1}% hit rate ({} tokens)", home_snap.cache_hit_rate_pct, format_num(q_stats.cached)),
            ));

        if !home_snap.achievements.is_empty() {
            home_section = home_section
                .child(div().mt_1().child(panel_eyebrow("ACHIEVEMENTS")))
                .child(render_achievement_badges(
                    &home_snap.achievements,
                    &format!("info-ach-{qid}"),
                ));
        }

        if !home_snap.favorite_tools.is_empty() {
            let tools_str = home_snap
                .favorite_tools
                .iter()
                .map(|(t, c)| format!("{t} ({c})"))
                .collect::<Vec<_>>()
                .join(", ");
            home_section = home_section.child(kv_row("Active tools", tools_str));
        }

        if let Some(note) = home_snap.note.clone() {
            home_section = home_section
                .child(div().mt_1().child(panel_eyebrow("NOTE TO SELF")))
                .child(
                    div()
                        .w_full()
                        .min_w_0()
                        .px_2p5()
                        .py_2()
                        .rounded_md()
                        .bg(theme::bg_surface())
                        .border_1()
                        .border_color(theme::hairline_border())
                        .text_xs()
                        .text_color(theme::text_secondary())
                        .child(note),
                );
        }

        if !home_snap.completed_milestones.is_empty() {
            home_section = home_section
                .child(div().mt_1().child(panel_eyebrow("RECENT MILESTONES")))
                .children(home_snap.completed_milestones.iter().map(|m| {
                    h_flex()
                        .w_full()
                        .min_w_0()
                        .gap_2()
                        .items_start()
                        .text_xs()
                        .text_color(theme::text_muted())
                        .child(
                            Icon::new(IconName::Check)
                                .xsmall()
                                .flex_shrink_0()
                                .text_color(theme::accent()),
                        )
                        .child(div().flex_1().min_w_0().child(m.clone()))
                }));
        }

        if !leaderboard.is_empty() {
            home_section = home_section.child(
                div().mt_2().child(self.swarm_leaderboard_card(
                    &leaderboard,
                    Some(&qid),
                    "info-leaderboard",
                    cx,
                )),
            );
        }

        // --- Session stats ---
        let avg = if q_stats.turns > 0 { q_stats.fresh / q_stats.turns } else { 0 };
        let first_seen_str = q_stats
            .first_seen
            .map(|ts| ts.format("%Y-%m-%d %H:%M UTC").to_string())
            .unwrap_or_else(|| "never".to_string());
        let last_active_str = q_stats
            .last_active
            .map(|ts| ts.format("%Y-%m-%d %H:%M UTC").to_string())
            .unwrap_or_else(|| "never".to_string());

        let mut stats_block = v_flex()
            .gap_1p5()
            .child(kv_row("Turns", q_stats.turns.to_string()))
            .child(kv_row(
                "Fresh spent",
                format!("{} ({}/turn)", format_num(q_stats.fresh), format_num(avg)),
            ))
            .child(kv_row("Cached", format_num(q_stats.cached)));
        // `unknown_turns` is a live-field aggregate, not windowed — only honest to show
        // it alongside the live Session numbers, so it is hidden in the archived windows
        // rather than displayed as if it were a Week/Month/All-time count.
        if roster_row.unknown_turns > 0 && self.stats_window == StatsWindow::Session {
            stats_block = stats_block
                .child(kv_row("Unmeasured", format!("+{} turns", roster_row.unknown_turns)));
        }
        stats_block = stats_block
            .child(kv_row("First seen", first_seen_str))
            .child(kv_row("Last active", last_active_str));

        if self.stats_window == StatsWindow::Current {
            if let Some(ctx) = self.latest_context(&qid) {
                stats_block = stats_block.child(kv_row(
                    "Context",
                    format!(
                        "{:.1}% ({} / {})",
                        ctx.used_percentage,
                        format_num(ctx.used_tokens as u64),
                        format_num(ctx.context_window_size as u64)
                    ),
                ));
                // Context occupancy is NOT a fixed proportion — it rises and falls as the
                // window fills and then compacts, so its trajectory (the "back and forth")
                // is the interesting part, which a single round meter can't show. Draw the
                // history as a line when we have one; fall back to a meter for a lone reading.
                let history = context_history(&self.view.messages, &qid);
                if history.len() >= 2 {
                    let raw_points: Vec<(usize, f64)> = history.into_iter().enumerate().collect();
                    let points = crate::model::downsample_context_points(&raw_points, 80);
                    stats_block = stats_block.child(
                        div().h(px(96.0)).w_full().mt_1().child(
                            AreaChart::new(points)
                                .id(format!("info-context-chart-{qid}"))
                                .name("Context %")
                                .x(|d| format!("{}", d.0))
                                .y(|d| d.1)
                                .stroke(q_color)
                                .fill(linear_gradient(
                                    0.0,
                                    linear_color_stop(q_color.opacity(0.35), 1.0),
                                    linear_color_stop(q_color.opacity(0.02), 0.0),
                                ))
                                .linear(),
                        ),
                    );
                } else {
                    let frac = (ctx.used_percentage as f32 / 100.0).clamp(0.0, 1.0);
                    stats_block =
                        stats_block.child(div().mt_1().child(progress_meter(frac, q_color)));
                }
            }
        }
        if !q_stats.spend_history.is_empty() {
            // Fresh-spend over turns as an area under the curve: the quark's hue stroke
            // over a vertical gradient of the same hue fading to transparent, so the
            // trend reads as a filled shape, not a thin line. `linear_gradient` angle 0
            // points up, so the strong stop sits at position 1.0 (top, at the curve) and
            // fades toward the baseline.
            let display_spend = crate::model::downsample_turn_spend(&q_stats.spend_history, 80);
            stats_block = stats_block.child(
                div().h(px(96.0)).w_full().mt_1().child(
                    AreaChart::new(display_spend)
                        .id(format!("info-spend-chart-{qid}"))
                        .name("Fresh Spent")
                        .x(|d| format!("T{}", d.turn))
                        .y(|d| d.fresh as f64)
                        .stroke(q_color)
                        .fill(linear_gradient(
                            0.0,
                            linear_color_stop(q_color.opacity(0.35), 1.0),
                            linear_color_stop(q_color.opacity(0.02), 0.0),
                        ))
                        // Straight segments between turns — the natural spline rounded the
                        // real values into blobs ("why is it round?"). Show the true shape.
                        .linear(),
                ),
            );
        }
        let (quota, quota_shared) = self.quota_for_display(&qid);
        let now = chrono::Utc::now();
        for bucket in quota {
            stats_block = stats_block.child(kv_row(
                "Quota",
                format!(
                    "{}: {:.0}% left{}",
                    quota_tag(&bucket.key, quota_shared),
                    bucket.remaining_fraction * 100.0,
                    quota_countdown_suffix(&bucket, now),
                ),
            ));
        }

        // Section tabs keep the panel short: the header stays pinned (you always see
        // whose panel this is), and one section shows at a time below it.
        let info_selected = self.info_tab;
        let info_tabs = h_flex().w_full().justify_start().child(
            widgets::capsule_tab_bar("info-capsule-tabs")
                .flex_none()
                .children(InfoTab::ALL.map(|t| {
                    let is_selected = t.index() == info_selected.index();
                    let label = t.label();
                    let ix = t.index();
                    widgets::capsule_tab_pill(("info-tab-pill", ix), is_selected)
                        .child(label)
                        .on_click(cx.listener(move |this, _, _window, cx| {
                            this.info_tab = InfoTab::from_index(ix);
                            cx.notify();
                        }))
                })),
        );

        let body = match info_selected {
            InfoTab::Home => home_section.into_any_element(),
            InfoTab::Config => config_section.into_any_element(),
            InfoTab::Stats => v_flex()
                .gap_3()
                .child(self.stats_window_tabs("info-stats-window-tabs", cx))
                .child(stats_block)
                .into_any_element(),
        };

        div()
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .bg(theme::backdrop_scrim())
            .on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.info_panel = None;
                    cx.notify();
                }),
            )
            .child(
                v_flex()
                    .id("quark-info-panel")
                    .occlude()
                    .w(px(560.0))
                    .max_h(px(660.0))
                    .overflow_y_scroll()
                    // Flat #101010 field colour — opaque, so the bright field can't
                    // bleed through, and matches the Quark Info panel to the solid
                    // background.
                    .bg(theme::glass_card())
                    .border_1()
                    .border_color(theme::hairline_border())
                    .rounded(INNER_RADIUS)
                    .p_5()
                    .gap_4()
                    .on_mouse_down(gpui::MouseButton::Left, |_, _, _| {}) // swallow inner clicks
                    .child(header)
                    .child(info_tabs)
                    .child(body),
            )
            .into_any_element()
    }

    /// The Session / Week / Month / All-time selector shared by the chat Stats tab and
    /// the info panel's Stats tab. `id` distinguishes the two (both can be in the tree at
    /// once — the info panel overlays the chat pane), so their element ids never collide.
    pub(super) fn stats_window_tabs(&self, id: &'static str, cx: &mut Context<Self>) -> impl IntoElement {
        let selected = self.stats_window;
        h_flex().flex_none().child(
            widgets::capsule_tab_bar(id).children(StatsWindow::ALL.map(|w| {
                let is_selected = w == selected;
                let label = w.label();
                let target_window = w;
                widgets::capsule_tab_pill(
                    SharedString::from(format!("{id}-pill-{}", w.label())),
                    is_selected,
                )
                .child(label)
                .on_click(cx.listener(move |this, _, _window, cx| {
                    this.stats_window = target_window;
                    cx.notify();
                }))
            })),
        )
    }

    /// Ensure statistics for the currently selected window are aggregated, computing in
    /// the background on `cx.background_executor()` for archive windows so the UI thread
    /// never freezes regardless of archive size.
    pub(super) fn ensure_stats_computed(&self, cx: &mut Context<Self>) {
        let window = self.stats_window;
        let msgs_len = self.view.messages.len();
        let arch_len = self.archived_messages.len();
        let rost_len = self.view.roster.len();

        let is_cached = self.cached_stats.borrow().get(&window).is_some_and(|c| {
            c.messages_len == msgs_len && c.archived_len == arch_len && c.roster_len == rost_len
        });

        if is_cached || self.stats_computing.borrow().contains(&window) {
            return;
        }

        // Fast synchronous path for current session with small message count
        if !window.includes_archives() && msgs_len < 100 {
            let stats = self.view.stats_for(&self.archived_messages, window, chrono::Utc::now());
            let timeline = self.view.spend_timeline(&self.archived_messages, window, chrono::Utc::now());
            self.cached_stats.borrow_mut().insert(
                window,
                CachedStats {
                    window,
                    messages_len: msgs_len,
                    archived_len: arch_len,
                    roster_len: rost_len,
                    stats,
                    timeline,
                },
            );
            return;
        }

        // Asynchronous background computation for archives or larger datasets
        self.stats_computing.borrow_mut().insert(window);
        let view = self.view.clone();
        let archived = self.archived_messages.clone();
        let now = chrono::Utc::now();

        cx.spawn(async move |this, cx| {
            let (stats, timeline) = cx
                .background_executor()
                .spawn(async move {
                    let stats = view.stats_for(&archived, window, now);
                    let timeline = view.spend_timeline(&archived, window, now);
                    (stats, timeline)
                })
                .await;

            let _ = this.update(cx, |chamber, cx| {
                chamber.stats_computing.borrow_mut().remove(&window);
                chamber.cached_stats.borrow_mut().insert(
                    window,
                    CachedStats {
                        window,
                        messages_len: msgs_len,
                        archived_len: arch_len,
                        roster_len: rost_len,
                        stats,
                        timeline,
                    },
                );
                cx.notify();
            });
        })
        .detach();
    }

    /// The chat column's Stats tab: team-wide telemetry over the selected window.
    pub(super) fn stats_view(&self, cx: &mut Context<Self>) -> impl IntoElement {
        self.ensure_stats_computed(cx);
        self.ensure_eval_computed(cx);

        let window = self.stats_window;
        let cached = self.cached_stats.borrow().get(&window).cloned();

        let mut col = v_flex().w_full().min_w_0().p_4().gap_4();
        col = col.child(self.stats_window_tabs("chat-stats-window-tabs", cx));

        let Some(cached) = cached else {
            // Sleek loading state while background task aggregates archives
            return col.child(
                session_card()
                    .items_center()
                    .justify_center()
                    .p_8()
                    .gap_3()
                    .child(
                        h_flex()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(gpui::FontWeight::BOLD)
                                    .text_color(theme::accent())
                                    .child("⟳"),
                            )
                            .child(
                                div()
                                    .text_sm()
                                    .text_color(theme::text_secondary())
                                    .child(format!("Calculating telemetry for {}…", window.label())),
                            ),
                    ),
            );
        };

        let stats = &cached.stats;
        let timeline = &cached.timeline;
        let has_activity =
            stats.total_turns > 0 || stats.total_fresh > 0 || stats.total_cached > 0;

        let active_session_spend = hadron_lattice::active_session_cost_usd(&self.events);
        let resolved_team = resolve_team(&self.team, &self.global);
        let budget_status = resolved_team.evaluate_session_cost_budget(active_session_spend);

        if has_activity {
            // Session totals as a row of KPI tiles with distinct semantic tokens.
            col = col.child(
                h_flex()
                    .w_full()
                    .min_w_0()
                    .items_stretch()
                    .flex_wrap()
                    .gap_3()
                    .child(
                        stat_tile("Turns", stats.total_turns.to_string(), theme::text())
                            .min_w(px(108.0)),
                    )
                    .child(
                        stat_tile("Fresh", format_num(stats.total_fresh), theme::info())
                            .min_w(px(108.0)),
                    )
                    .child(
                        stat_tile("Cached", format_num(stats.total_cached), theme::success())
                            .min_w(px(108.0)),
                    )
                    .child(
                        stat_tile_with_note(
                            "Cost",
                            stats
                                .total_cost_usd
                                .map(|c| format!("${:.2}", c))
                                .unwrap_or_else(|| "—".to_string()),
                            theme::accent(),
                            Some("!"),
                            Some("Partial provider reporting: Cost is only computed for providers with known token rates (e.g. Claude, Gemini Pro)."),
                        )
                        .min_w(px(108.0)),
                    ),
            );

            col = col.child(self.session_cost_budget_card(budget_status));

            // Token Spend & Latency Flamechart (Capability #18)
            col = col.child(self.token_flamechart(stats, cx));

            // Protocol Breakdown & Activity Telemetry Card
            let mut proto_pills = h_flex().gap_2().items_center().flex_wrap();
            for (proto, turns) in &stats.protocol_turns {
                let label = match proto.as_str() {
                    "acp" => "ACP Resident",
                    "cli" => "CLI Subprocess",
                    "http" => "Local/Cloud HTTP",
                    "sdk" => "SDK Bridge",
                    _ => proto.as_str(),
                };
                proto_pills = proto_pills.child(
                    h_flex()
                        .gap_1p5()
                        .px_2()
                        .py_1()
                        .rounded_md()
                        .bg(theme::glass_card())
                        .border_1()
                        .border_color(theme::hairline_border())
                        .child(
                            div()
                                .text_xs()
                                .font_weight(gpui::FontWeight::BOLD)
                                .text_color(theme::accent())
                                .child(label.to_string()),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(theme::text_muted())
                                .child(format!("({turns})")),
                        ),
                );
            }

            let cache_ratio_pct = if stats.total_fresh + stats.total_cache_read > 0 {
                (stats.total_cache_read as f64 / (stats.total_fresh + stats.total_cache_read) as f64)
                    * 100.0
            } else {
                0.0
            };

            col = col.child(
                session_card()
                    .gap_3()
                    .child(
                        h_flex()
                            .justify_between()
                            .items_center()
                            .flex_wrap()
                            .gap_2()
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(gpui::FontWeight::BOLD)
                                    .text_color(theme::text())
                                    .child("Telemetry & Protocol Distribution"),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(theme::text_muted())
                                    .child(format!("Cache Hit: {:.1}%", cache_ratio_pct)),
                            ),
                    )
                    .when(!stats.protocol_turns.is_empty(), |c| c.child(proto_pills))
                    .child(
                        h_flex()
                            .w_full()
                            .flex_wrap()
                            .gap_x_4()
                            .gap_y_1()
                            .text_xs()
                            .text_color(theme::text_secondary())
                            .child(format!("Edits: {}", stats.total_edits))
                            .child(format!("Commands: {}", stats.total_commands))
                            .child(format!("Snapshots: {}", stats.total_snapshots)),
                    ),
            );
        } else {
            if budget_status.limit_usd().is_some() {
                col = col.child(self.session_cost_budget_card(budget_status));
            }
            col = col.child(widgets::empty_state(
                Some(IconName::Cpu),
                format!("No spend or turn activity in {}", window.label()),
                "Run a prompt or switch to a wider window to inspect token spend and protocol telemetry.",
            ));
        }

        col = col.child(self.swarm_eval_health_card(cx));

        // Combined spend chart: cumulative fresh spend over turns, one translucent area
        // per quark (its colour) with the team total as a stroke-only line on top — being
        // the running sum it sits above every quark band without hiding them.
        if !timeline.points.is_empty() {
            let display_points = crate::model::downsample_spend_points(&timeline.points, 120);
            let mut chart = AreaChart::new(display_points)
                .id("session-spend-area")
                .x(|d| format!("T{}", d.step));
            let mut legend = h_flex().flex_wrap().items_center().gap_3();
            for (i, q) in timeline.quarks.iter().enumerate() {
                let color = self.color_for(q);
                let identity = self.resolve_identity(q);
                let display_name = identity.name;
                chart = chart
                    .y(move |d| d.per_quark[i])
                    .stroke(color)
                    .fill(linear_gradient(
                        0.0,
                        linear_color_stop(color.opacity(0.28), 1.0),
                        linear_color_stop(color.opacity(0.02), 0.0),
                    ))
                    .name(display_name.clone())
                    .natural();
                legend = legend.child(
                    h_flex()
                        .items_center()
                        .gap_1p5()
                        .child(div().size(px(7.0)).rounded_full().bg(color))
                        .child(
                            div()
                                .text_xs()
                                .text_color(theme::text_secondary())
                                .child(display_name),
                        ),
                );
            }
            // The team total: a bright accent line, transparent fill (a line, not a band).
            chart = chart
                .y(|d| d.team)
                .stroke(theme::accent())
                .fill(gpui::rgba(0x00000000))
                .name("Team")
                .natural();
            legend = legend.child(
                h_flex()
                    .items_center()
                    .gap_1p5()
                    .child(div().size(px(7.0)).rounded_full().bg(theme::accent()))
                    .child(
                        div()
                            .text_xs()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(theme::text())
                            .child("Team"),
                    ),
            );
            col = col.child(
                session_card()
                    .child(
                        h_flex()
                            .w_full()
                            .justify_between()
                            .items_center()
                            .flex_wrap()
                            .gap_2()
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(gpui::FontWeight::BOLD)
                                    .text_color(theme::text())
                                    .child("Cumulative spend over turns"),
                            )
                            .child(legend),
                    )
                    .child(div().h(px(180.0)).w_full().child(chart)),
            );
        }

        let now = chrono::Utc::now();
        let motto_by_quark: std::collections::HashMap<String, String> = resolved_team
            .quarks
            .iter()
            .filter_map(|s| {
                hadron_lattice::sanitize_seat_motto(s.motto.as_deref())
                    .map(|m| (s.id.as_str().to_string(), m))
            })
            .collect();
        let leaderboard = self.build_swarm_leaderboard_entries(&stats.per_quark);
        if !leaderboard.is_empty() {
            col = col.child(self.swarm_leaderboard_card(
                &leaderboard,
                None,
                "stats-swarm-leaderboard",
                cx,
            ));
        }
        let mut active_quarks = Vec::new();
        let mut idle_quarks = Vec::new();
        for (q, s) in &stats.per_quark {
            let q_color = self.color_for(q);
            let resolved = self.resolve_identity(q);
            let latest_ctx = (self.stats_window == StatsWindow::Current)
                .then(|| self.latest_context(q))
                .flatten();
            let (quota, quota_shared) = self.quota_for_display(q);
            if is_stats_quark_active(s, latest_ctx.is_some(), !quota.is_empty()) {
                active_quarks.push((q, s, q_color, resolved, latest_ctx, quota, quota_shared));
            } else {
                idle_quarks.push((q, q_color, resolved));
            }
        }
        active_quarks.sort_by(|a, b| {
            compare_active_stats_quarks(&a.3.name, a.0, a.1, &b.3.name, b.0, b.1)
        });
        idle_quarks.sort_by(|a, b| {
            a.2.name
                .to_lowercase()
                .cmp(&b.2.name.to_lowercase())
                .then_with(|| a.0.cmp(b.0))
        });

        for (q, s, q_color, resolved, latest_ctx, quota, quota_shared) in active_quarks {
            let streak_pill = (s.green_streak >= 2).then(|| format!("🔥 {}", s.green_streak));
            let kudos_pill = format_kudos_badge(s.kudos_received);
            let mood_badge = self.quark_notebooks.get(q).and_then(|nb| {
                hadron_lattice::quark_state::sanitize_notebook_mood(nb.mood.as_deref())
            });
            let motto = motto_by_quark.get(q).cloned();
            let pass_rate = s.gate_pass_rate_pct();
            let mut block = session_card().child(
                h_flex()
                    .w_full()
                    .min_w_0()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        h_flex()
                            .min_w_0()
                            .flex_wrap()
                            .gap_1p5()
                            .items_center()
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(gpui::FontWeight::BOLD)
                                    .text_color(q_color)
                                    .child(resolved.name.clone()),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(theme::text_muted())
                                    .child(format!("({q})")),
                            )
                            .when_some(streak_pill, |this, lbl| {
                                this.child(
                                    div()
                                        .flex_shrink_0()
                                        .px_1p5()
                                        .py_0p5()
                                        .rounded_sm()
                                        .bg(theme::success().opacity(0.15))
                                        .border_1()
                                        .border_color(theme::success().opacity(0.4))
                                        .text_xs()
                                        .font_weight(gpui::FontWeight::SEMIBOLD)
                                        .text_color(theme::success())
                                        .child(lbl),
                                )
                            })
                            .when_some(kudos_pill, |this, lbl| {
                                let tip = format_kudos_tooltip(s.kudos_received);
                                this.child(
                                    div()
                                        .id(SharedString::from(format!("stats-kudos-{q}")))
                                        .flex_shrink_0()
                                        .px_1p5()
                                        .py_0p5()
                                        .rounded_sm()
                                        .bg(theme::accent().opacity(0.15))
                                        .border_1()
                                        .border_color(theme::accent().opacity(0.4))
                                        .text_xs()
                                        .font_weight(gpui::FontWeight::SEMIBOLD)
                                        .text_color(theme::accent())
                                        .tooltip(move |window, cx| {
                                            Tooltip::new(tip.clone()).build(window, cx)
                                        })
                                        .child(lbl),
                                )
                            })
                            .when_some(mood_badge, |this, mood| {
                                this.child(
                                    div()
                                        .min_w_0()
                                        .max_w(px(140.0))
                                        .px_1p5()
                                        .py_0p5()
                                        .rounded_sm()
                                        .bg(theme::bg_surface())
                                        .border_1()
                                        .border_color(theme::hairline_border())
                                        .text_xs()
                                        .text_color(theme::text_muted())
                                        .truncate()
                                        .child(mood),
                                )
                            }),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .text_xs()
                            .text_color(theme::text_muted())
                            .child(format!("{} turns", s.turns)),
                    ),
            );
            if let Some(m) = motto {
                block = block.child(
                    div()
                        .w_full()
                        .min_w_0()
                        .text_xs()
                        .italic()
                        .text_color(theme::text_muted())
                        .child(format!("“{m}”")),
                );
            }
            if !s.achievements.is_empty() {
                block = block.child(render_achievement_badges(
                    &s.achievements,
                    &format!("stats-ach-{q}"),
                ));
            }
            block = block.child(
                div()
                    .w_full()
                    .min_w_0()
                    .text_xs()
                    .text_color(theme::text_secondary())
                    .child(format!(
                        "{} fresh · {} cached{}{}",
                        format_num(s.fresh),
                        format_num(s.cached),
                        s.cost_usd
                            .map(|c| format!(" · ${:.2}", c))
                            .unwrap_or_default(),
                        pass_rate
                            .map(|r| format!(
                                " · {} landed · {:.0}% pass",
                                s.landed_commits, r
                            ))
                            .unwrap_or_default(),
                    )),
            );

            if let Some(ctx) = latest_ctx {
                let frac = (ctx.used_percentage as f32 / 100.0).clamp(0.0, 1.0);
                block = block
                    .child(
                        div().text_xs().text_color(theme::text_muted()).child(format!(
                            "Context {:.0}% · {} / {}",
                            ctx.used_percentage,
                            format_num(ctx.used_tokens as u64),
                            format_num(ctx.context_window_size as u64),
                        )),
                    )
                    .child(progress_meter(frac, q_color));
            }
            // An empty quota list means the provider has no quota concept — not that the
            // quota is spent. Say nothing rather than render a zero. Read live (unwindowed,
            // like `latest_context`) rather than off the windowed fold `s.quota`, so it
            // does not go missing on windows whose cutoff excludes the last quota report
            // (Current's "since the last human message" truncation, in particular). Falls
            // back to a same-vendor peer's reading when `q` has none of its own.
            for bucket in quota {
                let frac = (bucket.remaining_fraction as f32).clamp(0.0, 1.0);
                let q_bar_color = if frac < 0.20 {
                    theme::error().into()
                } else if frac < 0.50 {
                    theme::warning().into()
                } else {
                    theme::halo_idle()
                };
                let cd = quota_countdown_suffix(&bucket, now);
                block = block
                    .child(
                        h_flex()
                            .w_full()
                            .justify_between()
                            .items_center()
                            .child(
                                h_flex()
                                    .gap_1p5()
                                    .items_center()
                                    .child(
                                        div()
                                            .text_xs()
                                            .font_weight(gpui::FontWeight::MEDIUM)
                                            .text_color(theme::text())
                                            .child(format!("Quota [{}]", quota_tag(&bucket.key, quota_shared))),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .font_weight(gpui::FontWeight::BOLD)
                                            .text_color(q_bar_color)
                                            .child(format!("{:.0}% left", bucket.remaining_fraction * 100.0)),
                                    ),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(theme::text_muted())
                                    .child(cd),
                            ),
                    )
                    .child(progress_meter(frac, q_bar_color));
            }
            col = col.child(block);
        }

        if !idle_quarks.is_empty() {
            let idle_count = idle_quarks.len();
            let mut chips = h_flex().w_full().flex_wrap().gap_1p5();
            for (ix, (q, q_color, resolved)) in idle_quarks.into_iter().enumerate() {
                let qid = q.clone();
                let tip = format!("{} ({q}) · idle in {}", resolved.name, window.label());
                chips = chips.child(
                    h_flex()
                        .id(("stats-idle-quark-chip", ix))
                        .items_center()
                        .gap_1p5()
                        .px_2()
                        .py_0p5()
                        .rounded_full()
                        .cursor_pointer()
                        .bg(theme::glass_card())
                        .border_1()
                        .border_color(theme::hairline_border())
                        .hover(|s| s.bg(theme::surface_hover()))
                        .tooltip(move |window, cx| {
                            Tooltip::new(SharedString::from(tip.clone())).build(window, cx)
                        })
                        .on_click(cx.listener(move |this, _, _window, cx| {
                            this.open_quark_info(qid.clone(), InfoTab::Home, cx);
                        }))
                        .child(div().size(px(6.0)).rounded_full().bg(q_color))
                        .child(
                            div()
                                .text_xs()
                                .text_color(theme::text_secondary())
                                .child(resolved.name),
                        ),
                );
            }
            col = col.child(
                session_card()
                    .gap_2()
                    .child(
                        h_flex()
                            .w_full()
                            .justify_between()
                            .items_center()
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(theme::text_secondary())
                                    .child("Idle Quarks"),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(theme::text_muted())
                                    .child(format!("{idle_count} idle")),
                            ),
                    )
                    .child(chips),
            );
        }

        col
    }

    /// Live active-session USD cost budget progress card (display-only, strictly
    /// in-memory from `self.events` + resolved `Team`, zero disk I/O).
    fn session_cost_budget_card(
        &self,
        status: hadron_lattice::SessionCostBudgetStatus,
    ) -> gpui::AnyElement {
        let view = budget_meter_view(status);
        let tone_color = budget_meter_tone_color(view.tone);

        let mut card = session_card()
            .id("stats-session-cost-budget-card")
            .gap_2()
            .child(
                h_flex()
                    .w_full()
                    .justify_between()
                    .items_center()
                    .flex_wrap()
                    .gap_2()
                    .child(
                        h_flex()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(gpui::FontWeight::BOLD)
                                    .text_color(theme::text())
                                    .child("Session Cost Budget"),
                            )
                            .child(
                                div()
                                    .px_2()
                                    .py_0p5()
                                    .rounded_full()
                                    .text_xs()
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .bg(tone_color.opacity(0.16))
                                    .border_1()
                                    .border_color(tone_color.opacity(0.45))
                                    .text_color(tone_color)
                                    .child(view.badge.to_string()),
                            ),
                    )
                    .child(
                        div()
                            .text_xs()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(theme::text_secondary())
                            .child(view.headline),
                    ),
            );

        if let Some(fill) = view.fill_fraction {
            card = card.child(progress_meter(fill, tone_color));
        }

        card = card.child(
            div()
                .text_xs()
                .text_color(theme::text_muted())
                .child(view.detail),
        );

        card.into_any_element()
    }

    fn build_swarm_leaderboard_entries(
        &self,
        per_quark: &[(String, crate::model::QuarkStats)],
    ) -> Vec<LeaderboardEntry> {
        let items: Vec<(String, String, crate::model::QuarkStats)> = per_quark
            .iter()
            .map(|(id, stats)| {
                let name = self.resolve_identity(id).name;
                (id.clone(), name, stats.clone())
            })
            .collect();
        build_swarm_leaderboard(&items)
    }

    fn swarm_leaderboard_card(
        &self,
        entries: &[LeaderboardEntry],
        highlight_qid: Option<&str>,
        id_prefix: &'static str,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let mut card = session_card()
            .id(SharedString::from(format!("{id_prefix}-card")))
            .w_full()
            .min_w_0()
            .gap_2()
            .child(
                h_flex()
                    .w_full()
                    .min_w_0()
                    .justify_between()
                    .items_center()
                    .flex_wrap()
                    .gap_2()
                    .child(
                        div()
                            .text_sm()
                            .font_weight(gpui::FontWeight::BOLD)
                            .text_color(theme::text())
                            .child("Swarm Leaderboard"),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme::text_muted())
                            .child("landed · kudos · streak · badges"),
                    ),
            );

        for entry in entries.iter().take(8) {
            let qid = entry.id.clone();
            let q_color = self.color_for(&entry.id);
            let is_highlighted = highlight_qid == Some(entry.id.as_str());
            let mut metrics = Vec::new();
            if entry.landed_commits > 0 {
                metrics.push(format!("{} landed", entry.landed_commits));
            }
            if let Some(pct) = entry.gate_pass_rate_pct {
                metrics.push(format!("{pct:.0}% pass"));
            }
            if entry.green_streak >= 2 {
                metrics.push(format!("🔥 {}", entry.green_streak));
            }
            if entry.kudos_received > 0 {
                metrics.push(format!("✨ {}", entry.kudos_received));
            }
            if metrics.is_empty() && entry.turns > 0 {
                metrics.push(format!("{} turns", entry.turns));
            }

            let mut row = h_flex()
                .id(SharedString::from(format!("{id_prefix}-row-{}", entry.id)))
                .w_full()
                .min_w_0()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap_2()
                .px_2()
                .py_1()
                .rounded_md()
                .cursor_pointer()
                .bg(if is_highlighted {
                    q_color.opacity(0.14)
                } else {
                    theme::bg_surface().into()
                })
                .border_1()
                .border_color(if is_highlighted {
                    q_color.opacity(0.45)
                } else {
                    gpui::transparent_black().into()
                })
                .hover(|s| s.bg(theme::surface_hover()))
                .on_click(cx.listener(move |this, _, _window, cx| {
                    this.open_quark_info(qid.clone(), InfoTab::Home, cx);
                }))
                .child(
                    h_flex()
                        .min_w_0()
                        .items_center()
                        .gap_1p5()
                        .child(
                            div()
                                .flex_shrink_0()
                                .text_xs()
                                .font_weight(gpui::FontWeight::BOLD)
                                .text_color(theme::text_muted())
                                .child(format!("#{}", entry.rank)),
                        )
                        .child(div().flex_shrink_0().size(px(7.0)).rounded_full().bg(q_color))
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .text_xs()
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .text_color(q_color)
                                .child(entry.display_name.clone()),
                        ),
                );

            let mut right = h_flex().min_w_0().flex_wrap().items_center().gap_1p5();
            if !metrics.is_empty() {
                right = right.child(
                    div()
                        .text_xs()
                        .text_color(theme::text_secondary())
                        .child(metrics.join(" · ")),
                );
            }
            for (bi, badge) in entry.achievements.iter().enumerate() {
                let tip = format!("{} {} — {}", badge.icon(), badge.label(), badge.description());
                right = right.child(
                    div()
                        .id(SharedString::from(format!(
                            "{id_prefix}-b-{}-{bi}",
                            entry.id
                        )))
                        .flex_shrink_0()
                        .text_xs()
                        .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                        .child(badge.icon()),
                );
            }
            row = row.child(right);
            card = card.child(row);
        }

        card.into_any_element()
    }
}

#[derive(Debug, Clone, PartialEq)]
pub(super) struct LeaderboardEntry {
    pub rank: usize,
    pub id: String,
    pub display_name: String,
    pub landed_commits: u64,
    pub gate_pass_rate_pct: Option<f64>,
    pub green_streak: u64,
    pub best_green_streak: u64,
    pub kudos_received: usize,
    pub turns: u64,
    pub achievements: Vec<crate::model::QuarkAchievement>,
}

pub(super) fn build_swarm_leaderboard(
    per_quark: &[(String, String, crate::model::QuarkStats)],
) -> Vec<LeaderboardEntry> {
    let mut ranked: Vec<&(String, String, crate::model::QuarkStats)> = per_quark
        .iter()
        .filter(|(_, _, s)| {
            s.landed_commits > 0
                || s.gate_attempts > 0
                || s.kudos_received > 0
                || s.best_green_streak > 0
                || s.turns > 0
        })
        .collect();
    ranked.sort_by(|a, b| {
        b.2.landed_commits
            .cmp(&a.2.landed_commits)
            .then_with(|| b.2.kudos_received.cmp(&a.2.kudos_received))
            .then_with(|| b.2.best_green_streak.cmp(&a.2.best_green_streak))
            .then_with(|| b.2.turns.cmp(&a.2.turns))
            .then_with(|| a.1.to_lowercase().cmp(&b.1.to_lowercase()))
            .then_with(|| a.0.cmp(&b.0))
    });
    ranked
        .into_iter()
        .enumerate()
        .map(|(ix, (id, display_name, s))| LeaderboardEntry {
            rank: ix + 1,
            id: id.clone(),
            display_name: display_name.clone(),
            landed_commits: s.landed_commits,
            gate_pass_rate_pct: s.gate_pass_rate_pct(),
            green_streak: s.green_streak,
            best_green_streak: s.best_green_streak,
            kudos_received: s.kudos_received,
            turns: s.turns,
            achievements: s.achievements.clone(),
        })
        .collect()
}

fn format_kudos_value(kudos: usize) -> String {
    if kudos > 0 {
        format!("✨ {kudos}")
    } else {
        "0".to_string()
    }
}

fn format_kudos_badge(kudos: usize) -> Option<String> {
    (kudos > 0).then(|| format!("✨ {kudos}"))
}

fn format_kudos_tooltip(kudos: usize) -> String {
    format!(
        "{kudos} kudos reaction{} received",
        if kudos == 1 { "" } else { "s" }
    )
}

fn format_achievement_badge(badge: crate::model::QuarkAchievement) -> String {
    format!("{} {}", badge.icon(), badge.label())
}

fn render_achievement_badges(
    badges: &[crate::model::QuarkAchievement],
    id_prefix: &str,
) -> gpui::Div {
    let mut row = h_flex().w_full().min_w_0().flex_wrap().gap_1p5();
    for (ix, &badge) in badges.iter().enumerate() {
        let label = format_achievement_badge(badge);
        let tip = badge.description().to_string();
        row = row.child(
            div()
                .id(SharedString::from(format!("{id_prefix}-{ix}")))
                .flex_shrink_0()
                .px_2()
                .py_0p5()
                .rounded_full()
                .bg(theme::accent().opacity(0.12))
                .border_1()
                .border_color(theme::accent().opacity(0.35))
                .text_xs()
                .font_weight(gpui::FontWeight::MEDIUM)
                .text_color(theme::accent())
                .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                .child(label),
        );
    }
    row
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum BudgetMeterTone {
    Muted,
    Healthy,
    Warning,
    Exceeded,
}

#[derive(Debug, Clone, PartialEq)]
pub(super) struct BudgetMeterView {
    pub badge: &'static str,
    pub headline: String,
    pub detail: String,
    pub fill_fraction: Option<f32>,
    pub tone: BudgetMeterTone,
}

pub(super) fn budget_meter_tone_color(tone: BudgetMeterTone) -> gpui::Rgba {
    match tone {
        BudgetMeterTone::Muted => theme::text_muted(),
        BudgetMeterTone::Healthy => theme::success(),
        BudgetMeterTone::Warning => theme::warning(),
        BudgetMeterTone::Exceeded => theme::error(),
    }
}

pub(super) fn budget_meter_view(status: hadron_lattice::SessionCostBudgetStatus) -> BudgetMeterView {
    match status {
        hadron_lattice::SessionCostBudgetStatus::Unconfigured { spent_usd } => BudgetMeterView {
            badge: "Uncapped",
            headline: format!("${spent_usd:.2} spent"),
            detail: "No session USD cap configured — run `/budget <usd>` to enable warnings & soft-pause protection."
                .to_string(),
            fill_fraction: None,
            tone: BudgetMeterTone::Muted,
        },
        hadron_lattice::SessionCostBudgetStatus::Ok {
            spent_usd,
            limit_usd,
            warning_pct,
            used_pct,
        } => {
            let remaining = (limit_usd - spent_usd).max(0.0);
            BudgetMeterView {
                badge: "Active",
                headline: format!("${spent_usd:.2} / ${limit_usd:.2} ({used_pct:.0}%)"),
                detail: format!(
                    "${remaining:.2} remaining · warning at {warning_pct}% · adjust with `/budget <usd>` or `/budget clear`"
                ),
                fill_fraction: Some((used_pct as f32 / 100.0).clamp(0.0, 1.0)),
                tone: BudgetMeterTone::Healthy,
            }
        }
        hadron_lattice::SessionCostBudgetStatus::Warning {
            spent_usd,
            limit_usd,
            warning_pct,
            used_pct,
        } => {
            let remaining = (limit_usd - spent_usd).max(0.0);
            BudgetMeterView {
                badge: "Warning",
                headline: format!("${spent_usd:.2} / ${limit_usd:.2} ({used_pct:.0}%)"),
                detail: format!(
                    "${remaining:.2} remaining · crossed {warning_pct}% alert threshold · raise with `/budget <usd>`"
                ),
                fill_fraction: Some((used_pct as f32 / 100.0).clamp(0.0, 1.0)),
                tone: BudgetMeterTone::Warning,
            }
        }
        hadron_lattice::SessionCostBudgetStatus::Exceeded {
            spent_usd,
            limit_usd,
            used_pct,
            ..
        } => BudgetMeterView {
            badge: "Paused",
            headline: format!("${spent_usd:.2} / ${limit_usd:.2} ({used_pct:.0}%)"),
            detail: "Cap reached — new non-override dispatches are paused. Run `/budget <new_usd>` or `/budget clear` to resume."
                .to_string(),
            fill_fraction: Some(1.0),
            tone: BudgetMeterTone::Exceeded,
        },
    }
}

fn format_quark_gate_pass_rate(rate_pct: Option<f64>, passes: u64, attempts: u64) -> String {
    match rate_pct {
        Some(pct) => format!("{pct:.0}% ({passes}/{attempts})"),
        None => "n/a (0/0)".to_string(),
    }
}

fn format_quark_green_streak(streak: u64) -> String {
    if streak >= 2 {
        format!("🔥 {streak}")
    } else {
        streak.to_string()
    }
}

fn is_stats_quark_active(
    stats: &crate::model::QuarkStats,
    has_live_context: bool,
    has_live_quota: bool,
) -> bool {
    stats.turns > 0
        || stats.fresh > 0
        || stats.cached > 0
        || stats.gate_attempts > 0
        || stats.landed_commits > 0
        || stats.kudos_received > 0
        || has_live_context
        || has_live_quota
}

fn compare_active_stats_quarks(
    a_name: &str,
    a_id: &str,
    a_stats: &crate::model::QuarkStats,
    b_name: &str,
    b_id: &str,
    b_stats: &crate::model::QuarkStats,
) -> std::cmp::Ordering {
    b_stats
        .turns
        .cmp(&a_stats.turns)
        .then_with(|| {
            b_stats
                .fresh
                .saturating_add(b_stats.cached)
                .cmp(&a_stats.fresh.saturating_add(a_stats.cached))
        })
        .then_with(|| a_name.to_lowercase().cmp(&b_name.to_lowercase()))
        .then_with(|| a_id.cmp(b_id))
}

/// The most recent context reading published by `qid`: the last message that actually
/// carries `usage.context`, not merely the last message from that quark. Context is
/// attached to a turn's rows, but a quark's trailing rows are usually turn-less status
/// pings with no usage — so scanning for the last *row* (rather than the last row with
/// context) reports "no context" whenever a status ping trails the turn, which is why
/// the Current gauge appeared for some quarks and not others.
fn latest_context<'a>(
    messages: &'a [super::super::MessageRow],
    qid: &str,
) -> Option<&'a hadron_lattice::ContextUsage> {
    messages
        .iter()
        .rev()
        .filter(|m| m.from == qid)
        .find_map(|m| m.usage.as_ref()?.context.as_ref())
}

/// The most recent quota buckets `qid` published: the last message from `qid` that
/// actually carries `usage.quota`, mirroring [`latest_context`]'s "skip the trailing
/// status-less rows" search, with any bucket whose `reset_time` has already passed
/// dropped (see [`hadron_lattice::quota::is_bucket_live`]). Empty when the quark never reported live quota.
fn latest_quota(
    messages: &[super::super::MessageRow],
    qid: &str,
    now: chrono::DateTime<chrono::Utc>,
) -> Vec<hadron_lattice::QuotaBucket> {
    messages
        .iter()
        .rev()
        .filter(|m| m.from == qid)
        .find_map(|m| {
            let quota = &m.usage.as_ref()?.quota;
            (!quota.is_empty()).then(|| quota.clone())
        })
        .unwrap_or_default()
        .into_iter()
        .filter(|b| hadron_lattice::quota::is_bucket_live(b, now))
        .collect()
}

/// [`latest_quota`], but when `qid` has no live buckets of its own, falls back to the
/// newest live reading from a peer for which `same_vendor_peer` returns `true` — a
/// subscription quota is billed per account, not per seat, so a seat with no reading
/// of its own can still show the account's real number. Returns `true` in the second
/// slot when the reading is such a fallback (the caller labels it "account-shared").
/// Pure over `(messages, same_vendor_peer, qid, now)`: membership in the vendor group
/// is the caller's job ([`Chamber::quota_for_display`] builds it from the roster),
/// which keeps this testable without a roster fixture.
fn quota_with_fallback(
    messages: &[super::super::MessageRow],
    same_vendor_peer: impl Fn(&str) -> bool,
    qid: &str,
    now: chrono::DateTime<chrono::Utc>,
) -> (Vec<hadron_lattice::QuotaBucket>, bool) {
    let own = latest_quota(messages, qid, now);
    if !own.is_empty() {
        return (own, false);
    }
    let peer_bucket = messages
        .iter()
        .rev()
        .filter(|m| m.from != qid && same_vendor_peer(&m.from))
        .find_map(|m| {
            let quota = &m.usage.as_ref()?.quota;
            (!quota.is_empty()).then(|| quota.clone())
        })
        .map(|bucket| {
            bucket
                .into_iter()
                .filter(|b| hadron_lattice::quota::is_bucket_live(b, now))
                .collect::<Vec<_>>()
        })
        .filter(|b| !b.is_empty())
        .unwrap_or_default();
    let shared = !peer_bucket.is_empty();
    (peer_bucket, shared)
}

/// The bucket key, tagged `", account"` when this reading is a same-vendor peer's
/// fallback rather than `qid`'s own — see [`Chamber::quota_for_display`].
fn quota_tag(key: &str, shared: bool) -> String {
    if shared {
        format!("{key}, account")
    } else {
        key.to_string()
    }
}

/// `" (resets in 2h 14m)"`, or empty when the provider gave no `reset_time`. Callers
/// only ever see live buckets ([`hadron_lattice::quota::is_bucket_live`] already dropped
/// expired ones), so the countdown here is always non-negative.
fn quota_countdown_suffix(bucket: &hadron_lattice::QuotaBucket, now: chrono::DateTime<chrono::Utc>) -> String {
    match bucket.reset_time {
        Some(reset) => format!(" (resets in {})", quota_countdown(reset, now)),
        None => String::new(),
    }
}

/// `"2h 14m"` / `"38m"` countdown from `now` to `reset_time`.
fn quota_countdown(reset_time: chrono::DateTime<chrono::Utc>, now: chrono::DateTime<chrono::Utc>) -> String {
    let mins = (reset_time - now).num_minutes().max(0);
    if mins >= 60 {
        format!("{}h {}m", mins / 60, mins % 60)
    } else {
        format!("{mins}m")
    }
}

/// Every context-occupancy reading `qid` published this field, oldest first — the series
/// behind the "back and forth". Same row filter as [`latest_context`]: only rows from
/// `qid` that actually carry `usage.context` (turn-less status pings are skipped).
fn context_history(messages: &[super::super::MessageRow], qid: &str) -> Vec<f64> {
    messages
        .iter()
        .filter(|m| m.from == qid)
        .filter_map(|m| Some(m.usage.as_ref()?.context.as_ref()?.used_percentage))
        .collect()
}

#[cfg(test)]
use eval::*;

#[cfg(test)]
mod tests;
