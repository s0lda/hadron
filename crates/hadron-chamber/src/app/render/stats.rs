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
            .into_iter()
            .find(|(id, _)| id == &qid)
            .map(|(_, s)| s)
            .unwrap_or_default();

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

        // --- Home section (Identity + Personal Telemetry) ---
        let home_snap = crate::app::render::quark_home::QuarkTelemetrySnapshot::from_stats_and_messages(
            &qid,
            &q_stats,
            &self.view.messages,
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
            // Restart lives here on Home alongside Identity status; ACP-only, else None.
            .children(restart_action)
            .child(div().mt_2().child(panel_eyebrow("PERSONAL TELEMETRY & PERFORMANCE")))
            .child(kv_row("Total turns", home_snap.total_turns.to_string()))
            .child(kv_row("Fresh spent", format!("{} tokens", format_num(q_stats.fresh))))
            .child(kv_row(
                "Cache efficiency",
                format!("{:.1}% hit rate ({} tokens)", home_snap.cache_hit_rate_pct, format_num(q_stats.cached)),
            ));

        if !home_snap.favorite_tools.is_empty() {
            let tools_str = home_snap
                .favorite_tools
                .iter()
                .map(|(t, c)| format!("{t} ({c})"))
                .collect::<Vec<_>>()
                .join(", ");
            home_section = home_section.child(kv_row("Active tools", tools_str));
        }

        if !home_snap.completed_milestones.is_empty() {
            home_section = home_section
                .child(div().mt_1().child(panel_eyebrow("RECENT MILESTONES")))
                .children(home_snap.completed_milestones.iter().map(|m| {
                    h_flex()
                        .gap_2()
                        .items_center()
                        .text_xs()
                        .text_color(theme::text_muted())
                        .child(Icon::new(IconName::Check).xsmall().text_color(theme::accent()))
                        .child(m.clone())
                }));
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
            let mut block = session_card().child(
                h_flex()
                    .w_full()
                    .items_center()
                    .justify_between()
                    .child(
                        h_flex()
                            .gap_1p5()
                            .items_baseline()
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
                            ),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme::text_muted())
                            .child(format!("{} turns", s.turns)),
                    ),
            );
            block = block.child(
                div()
                    .text_xs()
                    .text_color(theme::text_secondary())
                    .child(format!(
                        "{} fresh · {} cached{}",
                        format_num(s.fresh),
                        format_num(s.cached),
                        s.cost_usd
                            .map(|c| format!(" · ${:.2}", c))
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

    /// Compact scope filter pills (`Current` / `Last 5` / `Last 10`) for Swarm Eval & Health.
    fn eval_scope_tabs(&self, id: &'static str, cx: &mut Context<Self>) -> impl IntoElement {
        let selected = self.eval_scope;
        widgets::capsule_tab_bar(id)
            .gap_0p5()
            .p_0p5()
            .children(super::EvalScope::ALL.map(|scope| {
                let is_selected = scope == selected;
                let label = scope.label();
                let target_scope = scope;
                widgets::capsule_tab_pill(
                    SharedString::from(format!("{id}-pill-{label}")),
                    is_selected,
                )
                .px_2()
                .py_0p5()
                .child(label)
                .on_click(cx.listener(move |this, _, _window, cx| {
                    if this.eval_scope != target_scope {
                        this.eval_scope = target_scope;
                        cx.notify();
                    }
                }))
            }))
    }

    /// Ensure the active `EvalScope`'s [`hadron_gluon::eval::TrajectoryEvalReport`] is cached,
    /// computing it strictly off-thread via `cx.background_executor()` so the GPUI render
    /// thread never loads skills or archived fields from disk synchronously.
    pub(super) fn ensure_eval_computed(&self, cx: &mut Context<Self>) {
        let scope = self.eval_scope;
        let events_fp = eval_scope_fingerprint(
            &self.events,
            &self.sessions,
            self.archived_messages.len(),
            scope,
        );
        let resolved_team = resolve_team(&self.team, &self.global);
        let roster_fp = eval_roster_fingerprint(&resolved_team);

        let is_cached = self
            .cached_eval_report
            .borrow()
            .as_ref()
            .is_some_and(|c| c.matches(scope, events_fp, roster_fp));
        if is_cached || self.eval_computing.borrow().contains(&scope) {
            return;
        }

        self.eval_computing.borrow_mut().insert(scope);
        let events = self.events.clone();
        let field_path = self.path.clone();

        cx.spawn(async move |this, cx| {
            let (report, baseline_delta) = cx
                .background_executor()
                .spawn(async move {
                    let recent = scope.recent_archives();
                    if recent == 0 {
                        let skills = super::actions::resolve_skill_corpus_for_field(&field_path);
                        let roster = super::actions::roster_cards_from_team(&resolved_team);
                        let report =
                            hadron_gluon::eval::evaluate_field_events(&events, &roster, &skills);
                        let baseline_delta = if report.total_turns > 0 {
                            hadron_gluon::eval::evaluate_recent_archives_only(
                                &field_path,
                                None,
                                super::EvalScope::Recent5.recent_archives(),
                            )
                            .ok()
                            .flatten()
                            .and_then(|(archived_sessions, archives_report)| {
                                eval_current_vs_archive_baseline(
                                    archived_sessions,
                                    &archives_report,
                                    &report,
                                )
                            })
                        } else {
                            None
                        };
                        (report, baseline_delta)
                    } else {
                        let report = match hadron_gluon::eval::evaluate_field_with_recent(
                            &field_path,
                            None,
                            recent,
                        ) {
                            Ok(report) => report,
                            Err(_) => {
                                let skills =
                                    super::actions::resolve_skill_corpus_for_field(&field_path);
                                let roster =
                                    super::actions::roster_cards_from_team(&resolved_team);
                                hadron_gluon::eval::evaluate_field_events(
                                    &events, &roster, &skills,
                                )
                            }
                        };
                        (report, None)
                    }
                })
                .await;

            let _ = this.update(cx, |chamber, cx| {
                chamber.eval_computing.borrow_mut().remove(&scope);
                if chamber.eval_scope == scope {
                    *chamber.cached_eval_report.borrow_mut() = Some(super::CachedEvalReport {
                        scope,
                        events_fingerprint: events_fp,
                        roster_fingerprint: roster_fp,
                        report,
                        baseline_delta,
                    });
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Compact **Swarm Eval & Health** card in `ChatTab::Stats` reading strictly from
    /// in-memory `cached_eval_report` and `cached_dream_summary`.
    fn swarm_eval_health_card(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let scope = self.eval_scope;
        let cached_eval = self
            .cached_eval_report
            .borrow()
            .as_ref()
            .filter(|c| c.scope == scope)
            .map(|c| (c.report.clone(), c.baseline_delta.clone()));
        let eval_report = cached_eval.as_ref().map(|(r, _)| r.clone());
        let eval_baseline_delta = cached_eval.and_then(|(_, d)| d);
        let dream_summary = self.cached_dream_summary.as_ref();
        let (badge_text, badge_level) = eval_health_badge(eval_report.as_ref(), dream_summary);
        let badge_color = eval_health_level_color(badge_level);

        let mut card = session_card()
            .w_full()
            .min_w_0()
            .gap_3()
            .when(cfg!(test), |this| this.debug_selector(|| "swarm-eval-card".into()))
            .child(
                h_flex()
                    .w_full()
                    .min_w_0()
                    .justify_between()
                    .items_center()
                    .flex_wrap()
                    .gap_2()
                    .child(
                        v_flex()
                            .min_w_0()
                            .gap_0p5()
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(gpui::FontWeight::BOLD)
                                    .text_color(theme::text())
                                    .child("Swarm Eval & Health"),
                            )
                            .when_some(eval_report.as_ref(), |el, report| {
                                el.child(
                                    div()
                                        .min_w_0()
                                        .text_xs()
                                        .text_color(theme::text_muted())
                                        .child(format!(
                                            "{} turns · {} human",
                                            report.total_turns, report.human_messages
                                        )),
                                )
                            }),
                    )
                    .child(
                        h_flex()
                            .min_w_0()
                            .items_center()
                            .flex_wrap()
                            .gap_2()
                            .when(cfg!(test), |this| {
                                this.debug_selector(|| "swarm-eval-scope-row".into())
                            })
                            .child(self.eval_scope_tabs("stats-eval-scope-tabs", cx))
                            .child(
                                div()
                                    .max_w_full()
                                    .min_w_0()
                                    .px_2()
                                    .py_0p5()
                                    .rounded_full()
                                    .bg(badge_color.opacity(0.14))
                                    .border_1()
                                    .border_color(badge_color.opacity(0.45))
                                    .text_xs()
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(badge_color)
                                    .when(cfg!(test), |this| {
                                        this.debug_selector(|| "swarm-eval-health-pill".into())
                                    })
                                    .child(badge_text),
                            ),
                    ),
            );

        if let Some(ref report) = eval_report {
            let reliability_issues = reliability_issue_count(&report.reliability);
            let reliability_display = eval_reliability_display(&report.reliability);

            card = card.child(swarm_eval_kpi_grid(report));

            if scope == super::EvalScope::Current {
                if let Some(ref baseline) = eval_baseline_delta {
                    let trend_pills = eval_trend_pills(baseline);
                    if !trend_pills.is_empty() {
                        let baseline_label = if baseline.archived_sessions.get() == 1 {
                            "vs 1 archived:".to_string()
                        } else {
                            format!("vs {} archived avg:", baseline.archived_sessions.get())
                        };
                        let mut trend_row = h_flex()
                            .w_full()
                            .min_w_0()
                            .items_center()
                            .flex_wrap()
                            .gap_1p5()
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(theme::text_muted())
                                    .child(baseline_label),
                            );
                        for pill in trend_pills {
                            let color = eval_trend_tone_color(pill.tone);
                            trend_row = trend_row.child(
                                div()
                                    .px_2()
                                    .py_0p5()
                                    .rounded_full()
                                    .bg(color.opacity(0.14))
                                    .border_1()
                                    .border_color(color.opacity(0.45))
                                    .text_xs()
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .text_color(color)
                                    .child(pill.label),
                            );
                        }
                        card = card.child(trend_row);
                    }
                }
            }

            let mut incident_lines: Vec<(EvalHealthLevel, String)> = Vec::new();
            if report.gate.audit_blocks > 0 {
                incident_lines.push((
                    EvalHealthLevel::Alert,
                    format!(
                        "• Gate audit blocks (fail-closed): {}",
                        report.gate.audit_blocks
                    ),
                ));
            }
            if reliability_issues > 0 {
                if reliability_display.items.is_empty() {
                    let level = if has_severe_reliability_error(&report.reliability) {
                        EvalHealthLevel::Alert
                    } else {
                        EvalHealthLevel::Warning
                    };
                    incident_lines.push((level, reliability_display.summary));
                } else {
                    incident_lines.extend(reliability_display.items);
                }
            }
            for inc in report.double_wake_incidents.iter().take(2) {
                incident_lines.push((
                    EvalHealthLevel::Alert,
                    format!("• Double-wake ({}): {}", inc.actor.as_str(), inc.reason),
                ));
            }
            for mis in report.skill_misfires.iter().take(2) {
                incident_lines.push((
                    EvalHealthLevel::Warning,
                    format!(
                        "• Skill misfire ({} / {}): {}",
                        mis.actor.as_str(),
                        mis.skill_id,
                        mis.reason
                    ),
                ));
            }

            if !incident_lines.is_empty() {
                card = card.child(swarm_eval_reliability_box(incident_lines));
            }

            let per_quark_rows = per_quark_eval_rows(&report.per_quark);
            if !per_quark_rows.is_empty() {
                let mut per_quark_box = v_flex()
                    .id("stats-per-quark-eval")
                    .w_full()
                    .min_w_0()
                    .p_2p5()
                    .gap_1p5()
                    .rounded_md()
                    .bg(theme::glass_card())
                    .border_1()
                    .border_color(theme::hairline_border())
                    .child(
                        h_flex()
                            .w_full()
                            .min_w_0()
                            .justify_between()
                            .items_center()
                            .flex_wrap()
                            .gap_1()
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(theme::text_secondary())
                                    .child("Per-Quark Eval"),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(theme::text_muted())
                                    .child(format!("{} quark(s)", per_quark_rows.len())),
                            ),
                    );

                for (ix, row) in per_quark_rows.iter().enumerate() {
                    let identity = self.resolve_identity(&row.quark_id);
                    let display_label = if identity.name.starts_with('@') {
                        identity.name
                    } else {
                        format!("@{}", identity.name)
                    };
                    per_quark_box = per_quark_box.child(swarm_eval_per_quark_row(
                        ix,
                        row,
                        display_label,
                        identity.color,
                    ));
                }

                card = card.child(per_quark_box);
            }
        } else {
            let evaluating_msg = match scope {
                super::EvalScope::Current => "Evaluating live field trajectory off-thread…",
                super::EvalScope::Recent5 => {
                    "Evaluating active + last 5 archived sessions off-thread…"
                }
                super::EvalScope::Recent10 => {
                    "Evaluating active + last 10 archived sessions off-thread…"
                }
            };
            card = card.child(
                div()
                    .text_xs()
                    .text_color(theme::text_muted())
                    .child(evaluating_msg),
            );
        }

        card.child(swarm_eval_dream_box(dream_summary))
    }
}

/// Seven KPI tiles for `Swarm Eval & Health` with `px(140.0)` minimum tile width so
/// multi-word badges and compound values wrap cleanly within their cards.
fn swarm_eval_kpi_grid(report: &hadron_gluon::eval::TrajectoryEvalReport) -> gpui::Div {
    let dw_count = report.double_wake_incidents.len();
    let misfire_count = report.skill_misfires.len();
    let gate_label = eval_gate_pass_rate_label(&report.gate);
    let cache_label = eval_cache_hit_label(report.cache_hit_ratio);
    let reliability_issues = reliability_issue_count(&report.reliability);
    let reliability_color = if has_severe_reliability_error(&report.reliability) {
        theme::error()
    } else if reliability_issues > 0 {
        theme::warning()
    } else {
        theme::success()
    };
    let reliability_note = if reliability_issues == 0 {
        "clean".to_string()
    } else {
        let severe = severe_reliability_error_count(&report.reliability);
        let soft = reliability_warning_count(&report.reliability);
        format!("{severe} err · {soft} adv")
    };

    let gate_audit_note =
        (report.gate.audit_blocks > 0).then(|| format!("{} audit", report.gate.audit_blocks));
    let gate_audit_tooltip = (report.gate.audit_blocks > 0).then_some(
        "Fail-closed diff audit blocks (red-team, invariant linter, project rules, or audit unavailable).",
    );
    let turn_lat_value = eval_latency_p50_label(&report.turn_latency);
    let (turn_lat_note, turn_lat_tip) =
        eval_latency_note_and_tooltip("Turn", &report.turn_latency);
    let gate_lat_value = eval_latency_p50_label(&report.gate_latency);
    let (gate_lat_note, gate_lat_tip) =
        eval_latency_note_and_tooltip("Gate", &report.gate_latency);

    h_flex()
        .w_full()
        .min_w_0()
        .items_stretch()
        .gap_2()
        .flex_wrap()
        .when(cfg!(test), |this| this.debug_selector(|| "swarm-eval-kpi-grid".into()))
        .child(
            stat_tile(
                "Double-Wakes",
                dw_count.to_string(),
                if dw_count == 0 {
                    theme::success()
                } else {
                    theme::error()
                },
            )
            .min_w(px(140.0)),
        )
        .child(
            stat_tile_with_note(
                "Skill Misfires",
                misfire_count.to_string(),
                if misfire_count == 0 {
                    theme::success()
                } else {
                    theme::warning()
                },
                Some(&format!("{} prevented", report.legacy_misfires_prevented)),
                Some("Legacy broadcast skill misfires prevented by the current router/selector."),
            )
            .min_w(px(140.0)),
        )
        .child(
            stat_tile_with_note(
                "Gate Pass Rate",
                gate_label,
                if report.gate.audit_blocks > 0 {
                    theme::error()
                } else if report.gate.blocked == 0 {
                    theme::accent()
                } else {
                    theme::warning()
                },
                gate_audit_note.as_deref(),
                gate_audit_tooltip,
            )
            .min_w(px(140.0)),
        )
        .child(
            stat_tile(
                "Eval Cache Hit",
                cache_label,
                theme::accent_secondary(),
            )
            .min_w(px(140.0)),
        )
        .child(
            stat_tile_with_note(
                "Turn p50",
                turn_lat_value,
                if report.turn_latency.samples == 0 {
                    theme::text_muted()
                } else {
                    theme::info()
                },
                turn_lat_note.as_deref(),
                turn_lat_tip.as_deref(),
            )
            .min_w(px(140.0)),
        )
        .child(
            stat_tile_with_note(
                "Gate p50",
                gate_lat_value,
                if report.gate_latency.samples == 0 {
                    theme::text_muted()
                } else {
                    theme::accent_secondary()
                },
                gate_lat_note.as_deref(),
                gate_lat_tip.as_deref(),
            )
            .min_w(px(140.0)),
        )
        .child(
            stat_tile_with_note(
                "Reliability",
                reliability_issues.to_string(),
                reliability_color,
                Some(&reliability_note),
                Some("Runtime reliability errors, orchestrator halts/recoveries, retries, quota skips, and gate advisories."),
            )
            .min_w(px(140.0)),
        )
}

/// Single row inside the `Per-Quark Eval` card. Reserves [`widgets::STAT_BADGE_SLOT_HEIGHT`]
/// minimum height on the identity/badge side so rows with an `N err` badge match rows
/// without one.
fn swarm_eval_per_quark_row(
    ix: usize,
    row: &PerQuarkEvalRow,
    display_label: String,
    identity_color: gpui::Hsla,
) -> gpui::Stateful<gpui::Div> {
    let gate_color = if row.gate_blocked > 0 {
        theme::warning()
    } else if row.gate_passed > 0 {
        theme::success()
    } else {
        theme::text_muted()
    };
    let cache_color = if row.cache_hit_label == "n/a" {
        theme::text_muted()
    } else {
        theme::accent_secondary()
    };
    let latency_color = if row.turn_p50_label == "n/a" {
        theme::text_muted()
    } else {
        theme::info()
    };

    let mut left = h_flex()
        .min_w_0()
        .min_h(widgets::STAT_BADGE_SLOT_HEIGHT)
        .items_center()
        .gap_1p5()
        .child(
            div()
                .flex_shrink_0()
                .size(px(6.0))
                .rounded_full()
                .bg(identity_color),
        )
        .child(
            div()
                .min_w_0()
                .truncate()
                .text_xs()
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(identity_color)
                .child(display_label),
        );

    if row.turn_errors > 0 {
        left = left.child(
            div()
                .flex_shrink_0()
                .px_1p5()
                .py_0p5()
                .rounded_full()
                .bg(theme::error().opacity(0.14))
                .border_1()
                .border_color(theme::error().opacity(0.45))
                .text_xs()
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(theme::error())
                .child(format!("{} err", row.turn_errors)),
        );
    }

    let right = h_flex()
        .min_w_0()
        .items_center()
        .flex_wrap()
        .gap_2()
        .text_xs()
        .child(
            div()
                .flex_shrink_0()
                .text_color(theme::text())
                .child(format!(
                    "{} {}",
                    row.turns,
                    if row.turns == 1 { "turn" } else { "turns" }
                )),
        )
        .child(
            div()
                .flex_shrink_0()
                .text_color(gate_color)
                .child(format!("gate {}P/{}B", row.gate_passed, row.gate_blocked)),
        )
        .child(
            div()
                .flex_shrink_0()
                .text_color(cache_color)
                .child(format!("cache {}", row.cache_hit_label)),
        )
        .child(
            div()
                .flex_shrink_0()
                .text_color(latency_color)
                .child(format!("p50 {}", row.turn_p50_label)),
        );

    h_flex()
        .id(("stats-per-quark-eval-row", ix))
        .w_full()
        .min_w_0()
        .items_center()
        .justify_between()
        .flex_wrap()
        .gap_2()
        .px_2()
        .py_1()
        .rounded_sm()
        .bg(theme::bg_elevated())
        .border_1()
        .border_color(theme::hairline_border())
        .when(cfg!(test), |this| {
            this.debug_selector(move || format!("swarm-eval-per-quark-row-{ix}"))
        })
        .child(left)
        .child(right)
}

/// Bordered incident and reliability breakdown box inside `Swarm Eval & Health`.
fn swarm_eval_reliability_box(incident_lines: Vec<(EvalHealthLevel, String)>) -> gpui::Div {
    let mut reliability_box = v_flex()
        .w_full()
        .min_w_0()
        .p_2p5()
        .gap_1()
        .rounded_md()
        .bg(theme::glass_card())
        .border_1()
        .border_color(theme::hairline_border())
        .when(cfg!(test), |this| {
            this.debug_selector(|| "swarm-eval-reliability-box".into())
        })
        .child(
            div()
                .w_full()
                .min_w_0()
                .text_xs()
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(theme::text_secondary())
                .child("Reliability & Incident Details"),
        );
    for (level, line) in incident_lines {
        let item_color = eval_health_level_color(level);
        reliability_box = reliability_box.child(
            div()
                .w_full()
                .min_w_0()
                .text_xs()
                .text_color(item_color)
                .child(line),
        );
    }
    reliability_box
}

/// Nucleus / Dream health summary box inside `Swarm Eval & Health`.
fn swarm_eval_dream_box(dream_summary: Option<&hadron_lattice::dream::DreamSummary>) -> gpui::Div {
    let dream_display = dream_health_advisories(dream_summary);
    let mut dream_box = v_flex()
        .w_full()
        .min_w_0()
        .p_2p5()
        .gap_1()
        .rounded_md()
        .bg(theme::glass_card())
        .border_1()
        .border_color(theme::hairline_border())
        .when(cfg!(test), |this| {
            this.debug_selector(|| "swarm-eval-dream-box".into())
        })
        .child(
            div()
                .w_full()
                .min_w_0()
                .text_xs()
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(theme::text_secondary())
                .child(dream_display.header),
        );
    for (is_actionable, line) in dream_display.lines {
        if !is_actionable && line == DREAM_HEALTHY_LINE {
            dream_box = dream_box.child(
                h_flex()
                    .w_full()
                    .min_w_0()
                    .items_center()
                    .gap_1()
                    .text_xs()
                    .text_color(theme::text_muted())
                    .child(Icon::new(IconName::Check).xsmall().text_color(theme::success()))
                    .child(div().flex_1().min_w_0().child(line)),
            );
        } else {
            let line_color = if is_actionable {
                theme::warning()
            } else {
                theme::text_muted().into()
            };
            dream_box = dream_box.child(
                div()
                    .w_full()
                    .min_w_0()
                    .text_xs()
                    .text_color(line_color)
                    .child(line),
            );
        }
    }
    dream_box
}

fn is_stats_quark_active(
    stats: &crate::model::QuarkStats,
    has_live_context: bool,
    has_live_quota: bool,
) -> bool {
    stats.turns > 0
        || stats.fresh > 0
        || stats.cached > 0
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EvalHealthLevel {
    Evaluating,
    Healthy,
    Warning,
    Alert,
}

fn eval_health_level_color(level: EvalHealthLevel) -> gpui::Rgba {
    match level {
        EvalHealthLevel::Evaluating => theme::text_muted(),
        EvalHealthLevel::Healthy => theme::success(),
        EvalHealthLevel::Warning => theme::warning(),
        EvalHealthLevel::Alert => theme::error(),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EvalTrendTone {
    Neutral,
    Improved,
    Warning,
    Regressed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct EvalTrendPill {
    label: String,
    tone: EvalTrendTone,
}

fn eval_trend_tone_color(tone: EvalTrendTone) -> gpui::Rgba {
    match tone {
        EvalTrendTone::Neutral => theme::text_muted(),
        EvalTrendTone::Improved => theme::success(),
        EvalTrendTone::Warning => theme::warning(),
        EvalTrendTone::Regressed => theme::error(),
    }
}

/// Compute `Current` vs. strictly-archived baseline comparison only when the current
/// session has recorded turns and at least one non-empty archived session exists.
fn eval_current_vs_archive_baseline(
    archived_sessions: std::num::NonZeroUsize,
    archives_report: &hadron_gluon::eval::TrajectoryEvalReport,
    current: &hadron_gluon::eval::TrajectoryEvalReport,
) -> Option<super::EvalBaselineComparison> {
    if current.total_turns == 0 || archives_report.total_events == 0 {
        return None;
    }
    let n = archived_sessions.get() as f64;
    let rate_delta = hadron_gluon::eval::EvalDelta::diff(archives_report, current);
    let misfires_per_session_delta =
        current.skill_misfires.len() as f64 - (archives_report.skill_misfires.len() as f64 / n);
    let reliability_per_session_delta = reliability_issue_count(&current.reliability) as f64
        - (reliability_issue_count(&archives_report.reliability) as f64 / n);
    let turn_errors_per_session_delta = current.reliability.turn_errors as f64
        - (archives_report.reliability.turn_errors as f64 / n);
    let worktree_errors_per_session_delta = current.reliability.worktree_errors as f64
        - (archives_report.reliability.worktree_errors as f64 / n);
    let orchestrator_halts_per_session_delta = current.reliability.orchestrator_halts as f64
        - (archives_report.reliability.orchestrator_halts as f64 / n);
    let audit_blocks_per_session_delta = current.gate.audit_blocks as f64
        - (archives_report.gate.audit_blocks as f64 / n);
    Some(super::EvalBaselineComparison {
        archived_sessions,
        rate_delta,
        misfires_per_session_delta,
        reliability_per_session_delta,
        turn_errors_per_session_delta,
        worktree_errors_per_session_delta,
        orchestrator_halts_per_session_delta,
        audit_blocks_per_session_delta,
    })
}

const COUNT_DELTA_DEADBAND: f64 = 0.05;

fn format_signed_count_delta(delta: f64) -> String {
    if !delta.is_finite() || delta.abs() < COUNT_DELTA_DEADBAND {
        return "0".to_string();
    }
    let rounded = delta.round();
    if (delta - rounded).abs() < COUNT_DELTA_DEADBAND {
        let i = rounded as isize;
        if i > 0 {
            format!("+{i}")
        } else {
            format!("{i}")
        }
    } else if delta > 0.0 {
        format!("+{delta:.1}")
    } else {
        format!("{delta:.1}")
    }
}

fn format_rate_trend_pill(metric: &str, ratio_delta: f64) -> Option<EvalTrendPill> {
    if !ratio_delta.is_finite() {
        return None;
    }
    let pp = ratio_delta * 100.0;
    if pp.abs() < 0.05 {
        return Some(EvalTrendPill {
            label: format!("{metric} 0.0 pp"),
            tone: EvalTrendTone::Neutral,
        });
    }
    if pp > 0.0 {
        Some(EvalTrendPill {
            label: format!("{metric} +{pp:.1} pp"),
            tone: EvalTrendTone::Improved,
        })
    } else if pp <= -10.0 {
        Some(EvalTrendPill {
            label: format!("{metric} {pp:.1} pp"),
            tone: EvalTrendTone::Regressed,
        })
    } else {
        Some(EvalTrendPill {
            label: format!("{metric} {pp:.1} pp"),
            tone: EvalTrendTone::Warning,
        })
    }
}

/// Build compact display-only trend delta pills for `ChatTab::Stats` from an uncontaminated
/// archived-session baseline comparison (`EvalDelta` for rates + per-session count averages).
fn eval_trend_pills(baseline: &super::EvalBaselineComparison) -> Vec<EvalTrendPill> {
    let mut pills = Vec::with_capacity(4);

    if let Some(gate_delta) = baseline.rate_delta.gate_pass_rate_delta {
        if let Some(pill) = format_rate_trend_pill("Gate", gate_delta) {
            pills.push(pill);
        }
    }

    if let Some(cache_delta) = baseline.rate_delta.cache_hit_ratio_delta {
        if let Some(pill) = format_rate_trend_pill("Cache", cache_delta) {
            pills.push(pill);
        }
    }

    let misfires_delta = baseline.misfires_per_session_delta;
    let misfires_str = format_signed_count_delta(misfires_delta);
    let misfire_pill = if !misfires_delta.is_finite() || misfires_delta.abs() < COUNT_DELTA_DEADBAND
    {
        EvalTrendPill {
            label: "Misfires 0".to_string(),
            tone: EvalTrendTone::Neutral,
        }
    } else if misfires_delta < 0.0 {
        EvalTrendPill {
            label: format!("Misfires {misfires_str}"),
            tone: EvalTrendTone::Improved,
        }
    } else {
        EvalTrendPill {
            label: format!("Misfires {misfires_str}"),
            tone: EvalTrendTone::Warning,
        }
    };
    pills.push(misfire_pill);

    let rel_delta = baseline.reliability_per_session_delta;
    let rel_str = format_signed_count_delta(rel_delta);
    let severe_increase = baseline.turn_errors_per_session_delta >= COUNT_DELTA_DEADBAND
        || baseline.worktree_errors_per_session_delta >= COUNT_DELTA_DEADBAND
        || baseline.orchestrator_halts_per_session_delta >= COUNT_DELTA_DEADBAND;
    let rel_pill = if !rel_delta.is_finite() || rel_delta.abs() < COUNT_DELTA_DEADBAND {
        EvalTrendPill {
            label: "Reliability 0".to_string(),
            tone: if severe_increase {
                EvalTrendTone::Regressed
            } else {
                EvalTrendTone::Neutral
            },
        }
    } else if rel_delta < 0.0 {
        EvalTrendPill {
            label: format!("Reliability {rel_str}"),
            tone: if severe_increase {
                EvalTrendTone::Warning
            } else {
                EvalTrendTone::Improved
            },
        }
    } else {
        EvalTrendPill {
            label: format!("Reliability {rel_str}"),
            tone: if severe_increase {
                EvalTrendTone::Regressed
            } else {
                EvalTrendTone::Warning
            },
        }
    };
    pills.push(rel_pill);

    let audit_delta = baseline.audit_blocks_per_session_delta;
    if audit_delta.is_finite() && audit_delta.abs() >= COUNT_DELTA_DEADBAND {
        let audit_str = format_signed_count_delta(audit_delta);
        pills.push(EvalTrendPill {
            label: format!("Audit {audit_str}"),
            tone: if audit_delta < 0.0 {
                EvalTrendTone::Improved
            } else {
                EvalTrendTone::Regressed
            },
        });
    }

    if let Some(turn_lat_delta) = baseline.rate_delta.turn_latency_p50_delta {
        if let Some(pill) = format_latency_trend_pill("Turn p50", turn_lat_delta) {
            pills.push(pill);
        }
    }

    if let Some(gate_lat_delta) = baseline.rate_delta.gate_latency_p50_delta {
        if let Some(pill) = format_latency_trend_pill("Gate p50", gate_lat_delta) {
            pills.push(pill);
        }
    }

    pills
}

fn format_latency_trend_pill(metric: &str, secs_delta: f64) -> Option<EvalTrendPill> {
    if !secs_delta.is_finite() {
        return None;
    }
    if secs_delta.abs() < 0.05 {
        return Some(EvalTrendPill {
            label: format!("{metric} 0.0s"),
            tone: EvalTrendTone::Neutral,
        });
    }
    if secs_delta < 0.0 {
        Some(EvalTrendPill {
            label: format!("{metric} {secs_delta:.1}s"),
            tone: EvalTrendTone::Improved,
        })
    } else if secs_delta >= 5.0 {
        Some(EvalTrendPill {
            label: format!("{metric} +{secs_delta:.1}s"),
            tone: EvalTrendTone::Regressed,
        })
    } else {
        Some(EvalTrendPill {
            label: format!("{metric} +{secs_delta:.1}s"),
            tone: EvalTrendTone::Warning,
        })
    }
}

fn eval_latency_p50_label(lat: &hadron_gluon::eval::LatencySummary) -> String {
    match lat.p50_secs {
        Some(p50) if lat.samples > 0 && p50.is_finite() && p50 >= 0.0 => format!("{p50:.1}s"),
        _ => "n/a".to_string(),
    }
}

fn eval_latency_note_and_tooltip(
    kind: &str,
    lat: &hadron_gluon::eval::LatencySummary,
) -> (Option<String>, Option<String>) {
    match (lat.p50_secs, lat.p90_secs, lat.max_secs) {
        (Some(p50), Some(p90), Some(max))
            if lat.samples > 0
                && p50.is_finite()
                && p90.is_finite()
                && max.is_finite()
                && p50 >= 0.0
                && p90 >= 0.0
                && max >= 0.0 =>
        {
            (
                Some(format!("p90 {p90:.1}s / {max:.1}s ({})", lat.samples)),
                Some(format!(
                    "{kind} latency — p50: {p50:.1}s · p90: {p90:.1}s · max: {max:.1}s (n = {})",
                    lat.samples
                )),
            )
        }
        _ => (None, None),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct PerQuarkEvalRow {
    quark_id: String,
    turns: usize,
    turn_errors: usize,
    gate_passed: usize,
    gate_blocked: usize,
    cache_hit_label: String,
    turn_p50_label: String,
}

fn per_quark_eval_rows(
    per_quark: &std::collections::BTreeMap<String, hadron_gluon::eval::QuarkEvalSummary>,
) -> Vec<PerQuarkEvalRow> {
    let mut rows: Vec<PerQuarkEvalRow> = per_quark
        .iter()
        .map(|(quark_id, summary)| PerQuarkEvalRow {
            quark_id: quark_id.clone(),
            turns: summary.turns,
            turn_errors: summary.turn_errors,
            gate_passed: summary.gate_passed,
            gate_blocked: summary.gate_blocked,
            cache_hit_label: eval_cache_hit_label(summary.cache_hit_ratio),
            turn_p50_label: eval_latency_p50_label(&summary.turn_latency),
        })
        .collect();
    rows.sort_by(|a, b| {
        b.turns
            .cmp(&a.turns)
            .then_with(|| a.quark_id.cmp(&b.quark_id))
    });
    rows
}

const DREAM_HEALTHY_LINE: &str = "Nucleus index and worktrees healthy";

#[derive(Debug, Clone, PartialEq, Eq)]
struct DreamHealthDisplay {
    header: String,
    lines: Vec<(bool, String)>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ReliabilityHealthDisplay {
    summary: String,
    items: Vec<(EvalHealthLevel, String)>,
}

fn severe_reliability_error_count(r: &hadron_gluon::eval::RuntimeReliabilitySummary) -> usize {
    r.turn_errors + r.worktree_errors + r.orchestrator_halts
}

fn reliability_warning_count(r: &hadron_gluon::eval::RuntimeReliabilitySummary) -> usize {
    r.stream_error_retries
        + r.quota_depleted_skips
        + r.liveness_advisories
        + r.evidence_claim_advisories
        + r.orchestrator_recoveries
}

fn reliability_issue_count(r: &hadron_gluon::eval::RuntimeReliabilitySummary) -> usize {
    severe_reliability_error_count(r) + reliability_warning_count(r)
}

fn has_severe_reliability_error(r: &hadron_gluon::eval::RuntimeReliabilitySummary) -> bool {
    severe_reliability_error_count(r) > 0
}

const RELIABILITY_BREAKDOWN_LIMIT: usize = 6;

/// Format a descending-by-count (tie-breaking alphabetically) breakdown map for UI display.
fn format_reliability_breakdown(
    counts: &std::collections::BTreeMap<String, usize>,
    limit: usize,
) -> Option<String> {
    if limit == 0 {
        return None;
    }
    let mut entries: Vec<(&str, usize)> = counts
        .iter()
        .filter(|(_, &v)| v > 0)
        .map(|(k, &v)| (k.as_str(), v))
        .collect();
    if entries.is_empty() {
        return None;
    }
    entries.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(b.0)));
    let shown: Vec<String> = entries
        .iter()
        .take(limit)
        .map(|(k, v)| format!("{k}: {v}"))
        .collect();
    let extra = entries.len().saturating_sub(limit);
    Some(if extra > 0 {
        format!("{} (+{extra} more)", shown.join(", "))
    } else {
        shown.join(", ")
    })
}

fn push_reliability_breakdown_item(
    items: &mut Vec<(EvalHealthLevel, String)>,
    level: EvalHealthLevel,
    label: &str,
    count: usize,
    breakdown: &std::collections::BTreeMap<String, usize>,
) {
    let breakdown_sum: usize = breakdown.values().sum();
    let total = if count > 0 { count } else { breakdown_sum };
    if total == 0 {
        return;
    }
    let line = match format_reliability_breakdown(breakdown, RELIABILITY_BREAKDOWN_LIMIT) {
        Some(detail) => format!("• {label}: {total} ({detail})"),
        None => format!("• {label}: {total}"),
    };
    items.push((level, line));
}

fn eval_reliability_display(
    r: &hadron_gluon::eval::RuntimeReliabilitySummary,
) -> ReliabilityHealthDisplay {
    let summary = format!(
        "Reliability: {} turn err · {} stream retries · {} quota skips · {} worktree err · {} liveness adv · {} evidence adv · {} orch recoveries · {} orch halts",
        r.turn_errors,
        r.stream_error_retries,
        r.quota_depleted_skips,
        r.worktree_errors,
        r.liveness_advisories,
        r.evidence_claim_advisories,
        r.orchestrator_recoveries,
        r.orchestrator_halts,
    );
    let mut items = Vec::new();
    push_reliability_breakdown_item(
        &mut items,
        EvalHealthLevel::Alert,
        "Turn errors",
        r.turn_errors,
        &r.turn_errors_by_class,
    );
    if r.worktree_errors > 0 {
        items.push((
            EvalHealthLevel::Alert,
            format!("• Worktree errors: {}", r.worktree_errors),
        ));
    }
    if r.orchestrator_halts > 0 {
        items.push((
            EvalHealthLevel::Alert,
            format!("• Orchestrator halts: {}", r.orchestrator_halts),
        ));
    }
    if r.stream_error_retries > 0 {
        items.push((
            EvalHealthLevel::Warning,
            format!("• Stream error retries: {}", r.stream_error_retries),
        ));
    }
    if r.quota_depleted_skips > 0 {
        items.push((
            EvalHealthLevel::Warning,
            format!("• Quota depleted skips: {}", r.quota_depleted_skips),
        ));
    }
    if r.orchestrator_recoveries > 0 {
        items.push((
            EvalHealthLevel::Warning,
            format!("• Orchestrator recoveries: {}", r.orchestrator_recoveries),
        ));
    }
    push_reliability_breakdown_item(
        &mut items,
        EvalHealthLevel::Warning,
        "Rule 1 liveness advisories",
        r.liveness_advisories,
        &r.liveness_advisory_symbols,
    );
    push_reliability_breakdown_item(
        &mut items,
        EvalHealthLevel::Warning,
        "Evidence claim advisories",
        r.evidence_claim_advisories,
        &r.evidence_advisory_reasons,
    );
    ReliabilityHealthDisplay { summary, items }
}

fn eval_scope_fingerprint(
    events: &[hadron_lattice::Event],
    sessions: &[crate::model::SessionInfo],
    archived_messages_len: usize,
    scope: super::EvalScope,
) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    scope.hash(&mut hasher);
    eval_events_fingerprint(events).hash(&mut hasher);
    let recent = scope.recent_archives();
    if recent > 0 {
        archived_messages_len.hash(&mut hasher);
        let taken = sessions.len().min(recent);
        taken.hash(&mut hasher);
        for session in sessions.iter().take(taken) {
            session.id.hash(&mut hasher);
            session.name.hash(&mut hasher);
        }
    }
    hasher.finish()
}

fn eval_events_fingerprint(events: &[hadron_lattice::Event]) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    events.len().hash(&mut hasher);
    if let Some(first) = events.first() {
        first.id.0.hash(&mut hasher);
    }
    if let Some(last) = events.last() {
        last.id.0.hash(&mut hasher);
        last.ts.timestamp_nanos_opt().hash(&mut hasher);
    }
    hasher.finish()
}

fn eval_roster_fingerprint(team: &hadron_lattice::Team) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    team.quarks.len().hash(&mut hasher);
    for seat in &team.quarks {
        seat.id.as_str().hash(&mut hasher);
        seat.display_name.hash(&mut hasher);
        matches!(seat.flavor, hadron_lattice::Flavor::Orchestrator).hash(&mut hasher);
        seat.deny_skills.hash(&mut hasher);
        seat.model.hash(&mut hasher);
    }
    hasher.finish()
}

fn eval_gate_pass_rate_label(gate: &hadron_gluon::eval::GateSummary) -> String {
    let total = gate.passed + gate.blocked;
    match gate.pass_rate {
        Some(rate) => format!("{:.0}% ({}/{})", rate * 100.0, gate.passed, total),
        None => format!("n/a ({}/{})", gate.passed, total),
    }
}

fn eval_cache_hit_label(ratio: Option<f64>) -> String {
    ratio
        .map(|r| format!("{:.1}%", r * 100.0))
        .unwrap_or_else(|| "n/a".to_string())
}

fn actionable_dream_issue_count(d: &hadron_lattice::dream::DreamSummary) -> usize {
    d.dead_index_links.len()
        + d.duplicate_index_slugs.len()
        + d.orphan_notes.len()
        + d.oversized_feature_rows.len()
        + d.stale_worktrees_found
}

fn eval_health_badge(
    report: Option<&hadron_gluon::eval::TrajectoryEvalReport>,
    dream: Option<&hadron_lattice::dream::DreamSummary>,
) -> (String, EvalHealthLevel) {
    let Some(report) = report else {
        return ("Evaluating…".to_string(), EvalHealthLevel::Evaluating);
    };
    let eval_alerts = report.double_wake_incidents.len() + report.skill_misfires.len();
    let reliability_issues = reliability_issue_count(&report.reliability);
    let dream_issues = dream.map_or(0, actionable_dream_issue_count);
    let total_alerts = eval_alerts + reliability_issues + dream_issues;
    if total_alerts == 0 {
        ("Healthy".to_string(), EvalHealthLevel::Healthy)
    } else if !report.double_wake_incidents.is_empty()
        || has_severe_reliability_error(&report.reliability)
    {
        (format!("{total_alerts} alert(s)"), EvalHealthLevel::Alert)
    } else {
        (format!("{total_alerts} advisory"), EvalHealthLevel::Warning)
    }
}

fn dream_health_advisories(dream: Option<&hadron_lattice::dream::DreamSummary>) -> DreamHealthDisplay {
    let Some(d) = dream else {
        return DreamHealthDisplay {
            header: "DreamDaemon: No maintenance summary yet".to_string(),
            lines: vec![(
                false,
                "Run /dream or wait for the hourly idle cycle to populate .hadron/nucleus/dream_summary.json."
                    .to_string(),
            )],
        };
    };

    let ts_label = chrono::DateTime::from_timestamp(d.timestamp as i64, 0)
        .map(|dt| dt.format("%Y-%m-%d %H:%M UTC").to_string())
        .unwrap_or_else(|| "recent".to_string());
    let actionable_count = actionable_dream_issue_count(d);
    let header = format!(
        "DreamDaemon ({ts_label}) · {} notes scanned · {} actionable · {} cleaned",
        d.notes_scanned, actionable_count, d.notes_cleaned
    );

    let preview_items = |label: &str, items: &[String]| -> String {
        let shown: Vec<&str> = items.iter().take(3).map(String::as_str).collect();
        let extra = if items.len() > 3 {
            format!(" (+{} more)", items.len() - 3)
        } else {
            String::new()
        };
        format!("• {label} ({}): {}{extra}", items.len(), shown.join(", "))
    };

    let mut lines = Vec::new();
    if !d.dead_index_links.is_empty() {
        lines.push((true, preview_items("Dead index links", &d.dead_index_links)));
    }
    if !d.duplicate_index_slugs.is_empty() {
        lines.push((
            true,
            preview_items("Duplicate index slugs", &d.duplicate_index_slugs),
        ));
    }
    if !d.orphan_notes.is_empty() {
        lines.push((
            true,
            preview_items("Orphan notes (unindexed)", &d.orphan_notes),
        ));
    }
    if !d.oversized_feature_rows.is_empty() {
        lines.push((
            true,
            preview_items("Oversized features.md rows", &d.oversized_feature_rows),
        ));
    }
    if d.stale_worktrees_found > 0 {
        lines.push((
            true,
            format!("• Stale worktrees found: {}", d.stale_worktrees_found),
        ));
    }
    if actionable_count == 0 {
        lines.push((false, DREAM_HEALTHY_LINE.to_string()));
    }
    if !d.cold_notes.is_empty() {
        lines.push((
            false,
            format!(
                "• MCP-untracked / low tool reads (>=30d): {} note(s) (direct file reads not tracked)",
                d.cold_notes.len()
            ),
        ));
    }

    DreamHealthDisplay { header, lines }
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
mod tests {
    use super::latest_context;
    use crate::model::MessageRow;
    use hadron_lattice::{ContextUsage, QuotaBucket, Usage};

    fn row(from: &str, ctx: Option<u32>) -> MessageRow {
        MessageRow {
            from: from.into(),
            to: None,
            body: String::new(),
            kind_label: "status",
            usage: ctx.map(|pct| Usage {
                context: Some(ContextUsage {
                    used_tokens: pct * 100,
                    context_window_size: 200_000,
                    used_percentage: pct as f64,
                }),
                ..Default::default()
            }),
            ts: chrono::DateTime::from_timestamp(0, 0).unwrap(),
            legacy_used_tokens: None,
            turn: None,
            severity: None,
            receipt: None,
        }
    }

    fn bucket(key: &str, remaining_fraction: f64, reset_time: Option<chrono::DateTime<chrono::Utc>>) -> QuotaBucket {
        QuotaBucket { key: key.into(), remaining_fraction, reset_time }
    }

    fn quota_row(from: &str, buckets: Vec<QuotaBucket>) -> MessageRow {
        MessageRow {
            from: from.into(),
            to: None,
            body: String::new(),
            kind_label: "status",
            usage: Some(Usage { quota: buckets, ..Default::default() }),
            ts: chrono::DateTime::from_timestamp(0, 0).unwrap(),
            legacy_used_tokens: None,
            turn: None,
            severity: None,
            receipt: None,
        }
    }

    #[test]
    fn latest_context_skips_trailing_statusless_rows() {
        // A context-bearing turn row, then trailing status pings with no usage — the
        // exact real-field shape that hid Claude's gauge. The gauge must still find the
        // earlier reading rather than the last (context-less) row.
        let msgs = vec![
            row("acp-claude", Some(16)),
            row("acp-claude", None),
            row("acp-claude", None),
        ];
        assert_eq!(latest_context(&msgs, "acp-claude").map(|c| c.used_percentage), Some(16.0));
        // Most-recent reading wins when several exist.
        let msgs = vec![row("acp-claude", Some(9)), row("acp-claude", Some(16))];
        assert_eq!(latest_context(&msgs, "acp-claude").map(|c| c.used_percentage), Some(16.0));
        // A quark that never reported context has no gauge.
        assert!(latest_context(&[row("acp-claude", None)], "acp-claude").is_none());
    }

    #[test]
    fn context_history_collects_the_oscillating_series_in_order() {
        use super::context_history;
        // Real shape: context rises and falls, interleaved with status-less pings and
        // another quark's rows. Only this quark's context-bearing rows, oldest first.
        let msgs = vec![
            row("acp-claude", Some(5)),
            row("acp-agy", Some(40)),
            row("acp-claude", None),
            row("acp-claude", Some(8)),
            row("acp-claude", Some(5)),
        ];
        assert_eq!(context_history(&msgs, "acp-claude"), vec![5.0, 8.0, 5.0]);
        // Fewer than two points cannot draw a line (caller falls back to the meter).
        assert_eq!(context_history(&[row("acp-claude", Some(7))], "acp-claude"), vec![7.0]);
    }

    #[test]
    fn quota_is_live_drops_expired_buckets_only() {
        use hadron_lattice::quota::is_bucket_live;
        let now = chrono::DateTime::from_timestamp(1000, 0).unwrap();
        assert!(is_bucket_live(&bucket("claude-five_hour", 0.06, Some(now + chrono::Duration::hours(1))), now));
        assert!(!is_bucket_live(&bucket("claude-five_hour", 0.06, Some(now - chrono::Duration::hours(1))), now));
        // No reset_time at all: the provider didn't say, so there's nothing to have expired.
        assert!(is_bucket_live(&bucket("claude-five_hour", 0.06, None), now));
    }

    #[test]
    fn quota_countdown_formats_hours_and_minutes() {
        use super::quota_countdown;
        let now = chrono::DateTime::from_timestamp(0, 0).unwrap();
        assert_eq!(quota_countdown(now + chrono::Duration::minutes(134), now), "2h 14m");
        assert_eq!(quota_countdown(now + chrono::Duration::minutes(38), now), "38m");
        // A reset time in the past never renders a negative countdown (defensive floor;
        // `latest_quota`/`quota_with_fallback` already filter these out beforehand).
        assert_eq!(quota_countdown(now - chrono::Duration::minutes(5), now), "0m");
    }

    #[test]
    fn latest_quota_drops_a_reading_whose_reset_time_has_passed() {
        use super::latest_quota;
        let now = chrono::DateTime::from_timestamp(10_000, 0).unwrap();
        // The fossil: yesterday's reset_time, asserted as current the next day.
        let msgs = vec![quota_row(
            "acp-claude-2",
            vec![bucket("claude-five_hour", 0.06, Some(now - chrono::Duration::hours(1)))],
        )];
        assert_eq!(latest_quota(&msgs, "acp-claude-2", now), Vec::<QuotaBucket>::new());
        // A live bucket survives.
        let msgs = vec![quota_row(
            "acp-claude-2",
            vec![bucket("claude-five_hour", 0.06, Some(now + chrono::Duration::hours(1)))],
        )];
        assert_eq!(latest_quota(&msgs, "acp-claude-2", now).len(), 1);
    }

    #[test]
    fn quota_with_fallback_prefers_own_reading_over_a_peers() {
        use super::quota_with_fallback;
        let now = chrono::DateTime::from_timestamp(10_000, 0).unwrap();
        let live = Some(now + chrono::Duration::hours(1));
        let msgs = vec![
            quota_row("acp-claude", vec![bucket("claude-five_hour", 0.40, live)]),
            quota_row("acp-claude-2", vec![bucket("claude-five_hour", 0.06, live)]),
        ];
        let same_vendor = |id: &str| id == "acp-claude" || id == "acp-claude-2";
        let (own, shared) = quota_with_fallback(&msgs, same_vendor, "acp-claude-2", now);
        assert_eq!(own.first().map(|b| b.remaining_fraction), Some(0.06));
        assert!(!shared);
    }

    #[test]
    fn quota_with_fallback_uses_a_same_vendor_peer_when_qid_has_none() {
        use super::quota_with_fallback;
        let now = chrono::DateTime::from_timestamp(10_000, 0).unwrap();
        let live = Some(now + chrono::Duration::hours(1));
        // Only "acp-claude" ever reported quota; "acp-claude-2" never has.
        let msgs = vec![quota_row("acp-claude", vec![bucket("claude-five_hour", 0.40, live)])];
        let same_vendor = |id: &str| id == "acp-claude" || id == "acp-claude-2";
        let (fallback, shared) = quota_with_fallback(&msgs, same_vendor, "acp-claude-2", now);
        assert_eq!(fallback.first().map(|b| b.remaining_fraction), Some(0.40));
        assert!(shared);
        // A quark with no same-vendor peers at all gets nothing, not a crash.
        let (none, shared) = quota_with_fallback(&msgs, |_| false, "acp-agy", now);
        assert!(none.is_empty());
        assert!(!shared);
    }

    #[test]
    fn quota_with_fallback_never_surfaces_a_peers_stale_reading() {
        use super::quota_with_fallback;
        let now = chrono::DateTime::from_timestamp(10_000, 0).unwrap();
        let expired = Some(now - chrono::Duration::hours(1));
        let msgs = vec![quota_row("acp-claude", vec![bucket("claude-five_hour", 0.40, expired)])];
        let same_vendor = |id: &str| id == "acp-claude" || id == "acp-claude-2";
        let (fallback, shared) = quota_with_fallback(&msgs, same_vendor, "acp-claude-2", now);
        assert!(fallback.is_empty());
        assert!(!shared);
    }

    #[test]
    fn eval_card_formatting_and_health_badge_helpers() {
        use super::{
            actionable_dream_issue_count, dream_health_advisories, eval_cache_hit_label,
            eval_events_fingerprint, eval_gate_pass_rate_label, eval_health_badge,
            eval_roster_fingerprint, EvalHealthLevel,
        };
        use hadron_gluon::eval::{GateSummary, SpendTotals, TrajectoryEvalReport, EVAL_SCHEMA_VERSION};
        use hadron_lattice::{dream::DreamSummary, Actor, Event, Flavor, Kind, QuarkId, Seat, Team};

        assert_eq!(
            eval_gate_pass_rate_label(&GateSummary {
                passed: 0,
                blocked: 0,
                pass_rate: None,
                ..Default::default()
            }),
            "n/a (0/0)"
        );
        assert_eq!(
            eval_gate_pass_rate_label(&GateSummary {
                passed: 3,
                blocked: 1,
                pass_rate: Some(0.75),
                ..Default::default()
            }),
            "75% (3/4)"
        );
        assert_eq!(eval_cache_hit_label(None), "n/a");
        assert_eq!(eval_cache_hit_label(Some(0.625)), "62.5%");

        let mut report = TrajectoryEvalReport {
            schema_version: EVAL_SCHEMA_VERSION,
            total_events: 5,
            total_turns: 2,
            human_messages: 1,
            broadcast_count: 0,
            double_wake_incidents: vec![],
            skill_histogram: std::collections::BTreeMap::new(),
            turns_without_skill: 0,
            skill_misfires: vec![],
            selector_version_drift: vec![],
            legacy_misfires_prevented: 1,
            spend: SpendTotals::default(),
            cache_hit_ratio: Some(0.5),
            gate: GateSummary::default(),
            reliability: hadron_gluon::eval::RuntimeReliabilitySummary::default(),
            turn_latency: Default::default(),
            gate_latency: Default::default(),
            per_quark: Default::default(),
        };

        assert_eq!(
            eval_health_badge(None, None),
            ("Evaluating…".to_string(), EvalHealthLevel::Evaluating)
        );
        assert_eq!(
            eval_health_badge(Some(&report), None),
            ("Healthy".to_string(), EvalHealthLevel::Healthy)
        );

        let missing_dream = dream_health_advisories(None);
        assert!(missing_dream.header.contains("No maintenance summary"));
        assert!(!missing_dream.lines.is_empty());
        assert!(!missing_dream.lines[0].0);

        let clean_dream = DreamSummary {
            schema_version: hadron_lattice::dream::DREAM_SUMMARY_SCHEMA_VERSION,
            notes_scanned: 10,
            notes_cleaned: 0,
            stale_worktrees_found: 0,
            orphan_notes: vec![],
            dead_index_links: vec![],
            duplicate_index_slugs: vec![],
            cold_notes: vec![],
            oversized_feature_rows: vec![],
            timestamp: 1_700_000_000,
        };
        let clean_display = dream_health_advisories(Some(&clean_dream));
        assert!(clean_display.header.contains("10 notes scanned"));
        assert!(clean_display.header.contains("0 actionable"));
        assert_eq!(clean_display.lines.len(), 1);
        assert!(!clean_display.lines[0].0);
        assert!(clean_display.lines[0].1.contains("healthy"));

        // Cold notes alone (MCP-untracked / direct file reads) must stay Healthy and
        // never drown out the healthy status line.
        let cold_only_dream = DreamSummary {
            cold_notes: (0..239).map(|i| format!("note-{i}")).collect(),
            ..clean_dream.clone()
        };
        assert_eq!(actionable_dream_issue_count(&cold_only_dream), 0);
        assert_eq!(
            eval_health_badge(Some(&report), Some(&cold_only_dream)),
            ("Healthy".to_string(), EvalHealthLevel::Healthy)
        );
        let cold_only_display = dream_health_advisories(Some(&cold_only_dream));
        assert!(cold_only_display.header.contains("0 actionable"));
        assert_eq!(cold_only_display.lines.len(), 2);
        assert!(
            !cold_only_display.lines[0].0 && cold_only_display.lines[0].1.contains("healthy"),
            "healthy status must remain visible when only cold_notes are present"
        );
        assert!(
            !cold_only_display.lines[1].0
                && cold_only_display.lines[1].1.contains("MCP-untracked")
                && cold_only_display.lines[1].1.contains("239 note(s)"),
            "cold_notes must be labeled truthfully as MCP-untracked / low tool reads: {:?}",
            cold_only_display.lines[1]
        );

        // Orphan notes are actionable and must be highlighted and counted in badge.
        let orphan_only_dream = DreamSummary {
            orphan_notes: vec!["unindexed-note".into()],
            ..clean_dream.clone()
        };
        assert_eq!(actionable_dream_issue_count(&orphan_only_dream), 1);
        assert_eq!(
            eval_health_badge(Some(&report), Some(&orphan_only_dream)),
            ("1 advisory".to_string(), EvalHealthLevel::Warning)
        );
        let orphan_display = dream_health_advisories(Some(&orphan_only_dream));
        assert!(orphan_display.header.contains("1 actionable"));
        assert!(orphan_display
            .lines
            .iter()
            .any(|(act, txt)| *act && txt.contains("Orphan notes (unindexed)") && txt.contains("unindexed-note")));

        let dirty_dream = DreamSummary {
            stale_worktrees_found: 2,
            dead_index_links: vec!["a".into(), "b".into(), "c".into(), "d".into()],
            duplicate_index_slugs: vec!["dup".into()],
            orphan_notes: vec!["orph".into()],
            oversized_feature_rows: vec!["Chamber GUI (12100 chars)".into()],
            cold_notes: vec!["cold".into()],
            ..clean_dream
        };
        assert_eq!(actionable_dream_issue_count(&dirty_dream), 9);
        let dirty_display = dream_health_advisories(Some(&dirty_dream));
        assert!(dirty_display.header.contains("9 actionable"));
        assert!(dirty_display.lines.iter().any(|(act, txt)| *act && txt.contains("(+1 more)")));
        assert!(dirty_display.lines.iter().any(|(act, txt)| *act && txt.contains("Duplicate index slugs")));
        assert!(dirty_display.lines.iter().any(|(act, txt)| *act && txt.contains("Orphan notes (unindexed)")));
        assert!(dirty_display
            .lines
            .iter()
            .any(|(act, txt)| *act && txt.contains("Oversized features.md rows") && txt.contains("Chamber GUI")));
        assert!(dirty_display.lines.iter().any(|(act, txt)| *act && txt.contains("Stale worktrees found: 2")));
        assert!(dirty_display
            .lines
            .last()
            .is_some_and(|(act, txt)| !*act && txt.contains("MCP-untracked")));
        assert_eq!(
            eval_health_badge(Some(&report), Some(&dirty_dream)),
            ("9 advisory".to_string(), EvalHealthLevel::Warning)
        );

        report.double_wake_incidents.push(hadron_gluon::eval::DoubleWakeIncident {
            actor: QuarkId::new("acp-agy"),
            root_event_id: Event::new(Actor::Human, None, Kind::Message { body: "hi".into() }).id,
            reason: "dup".into(),
            wake_event_ids: vec![],
        });
        assert_eq!(
            eval_health_badge(Some(&report), Some(&dirty_dream)),
            ("10 alert(s)".to_string(), EvalHealthLevel::Alert)
        );

        let e1 = Event::new(Actor::Human, None, Kind::Message { body: "hi".into() });
        let e2 = Event::new(Actor::Human, None, Kind::Message { body: "there".into() });
        assert_ne!(eval_events_fingerprint(&[e1.clone()]), eval_events_fingerprint(&[e1, e2]));

        let mut t1 = Team::default();
        t1.quarks.push(Seat::cli(
            QuarkId::new("acp-agy"),
            "antigravity",
            "gemini-4-hydrogen",
            Flavor::Worker,
        ));
        let mut t2 = t1.clone();
        t2.quarks[0].flavor = Flavor::Orchestrator;
        assert_ne!(eval_roster_fingerprint(&t1), eval_roster_fingerprint(&t2));
    }

    #[test]
    fn eval_reliability_display_and_badge_factor_in_all_six_counters() {
        use super::{
            eval_health_badge, eval_reliability_display, has_severe_reliability_error,
            reliability_issue_count, EvalHealthLevel,
        };
        use hadron_gluon::eval::{
            GateSummary, RuntimeReliabilitySummary, SpendTotals, TrajectoryEvalReport,
            EVAL_SCHEMA_VERSION,
        };

        let mut report = TrajectoryEvalReport {
            schema_version: EVAL_SCHEMA_VERSION,
            total_events: 10,
            total_turns: 4,
            human_messages: 2,
            broadcast_count: 0,
            double_wake_incidents: vec![],
            skill_histogram: std::collections::BTreeMap::new(),
            turns_without_skill: 0,
            skill_misfires: vec![],
            selector_version_drift: vec![],
            legacy_misfires_prevented: 0,
            spend: SpendTotals::default(),
            cache_hit_ratio: Some(0.9),
            gate: GateSummary::default(),
            reliability: RuntimeReliabilitySummary::default(),
            turn_latency: Default::default(),
            gate_latency: Default::default(),
            per_quark: Default::default(),
        };

        let clean = eval_reliability_display(&report.reliability);
        assert_eq!(reliability_issue_count(&report.reliability), 0);
        assert!(!has_severe_reliability_error(&report.reliability));
        assert!(clean.items.is_empty());
        assert!(clean.summary.contains("0 turn err"));
        assert!(clean.summary.contains("0 stream retries"));
        assert!(clean.summary.contains("0 quota skips"));
        assert!(clean.summary.contains("0 worktree err"));
        assert!(clean.summary.contains("0 liveness adv"));
        assert!(clean.summary.contains("0 evidence adv"));
        assert_eq!(
            eval_health_badge(Some(&report), None),
            ("Healthy".to_string(), EvalHealthLevel::Healthy)
        );

        // Non-severe reliability signals (retries, quota skips, advisories) elevate to Warning.
        report.reliability = RuntimeReliabilitySummary {
            turn_errors: 0,
            stream_error_retries: 2,
            quota_depleted_skips: 1,
            worktree_errors: 0,
            liveness_advisories: 3,
            evidence_claim_advisories: 1,
            ..Default::default()
        };
        assert_eq!(reliability_issue_count(&report.reliability), 7);
        assert!(!has_severe_reliability_error(&report.reliability));
        assert_eq!(
            eval_health_badge(Some(&report), None),
            ("7 advisory".to_string(), EvalHealthLevel::Warning)
        );
        let warn_display = eval_reliability_display(&report.reliability);
        assert_eq!(warn_display.items.len(), 4);
        assert!(warn_display.items.iter().all(|(lvl, _)| *lvl == EvalHealthLevel::Warning));

        // Severe reliability signals (turn_errors / worktree_errors) elevate to Alert.
        report.reliability.turn_errors = 2;
        report.reliability.worktree_errors = 1;
        assert_eq!(reliability_issue_count(&report.reliability), 10);
        assert!(has_severe_reliability_error(&report.reliability));
        assert_eq!(
            eval_health_badge(Some(&report), None),
            ("10 alert(s)".to_string(), EvalHealthLevel::Alert)
        );
        let alert_display = eval_reliability_display(&report.reliability);
        assert_eq!(alert_display.items.len(), 6);
        assert_eq!(
            alert_display.items[0],
            (EvalHealthLevel::Alert, "• Turn errors: 2".to_string())
        );
        assert_eq!(
            alert_display.items[1],
            (EvalHealthLevel::Alert, "• Worktree errors: 1".to_string())
        );
        assert!(alert_display.summary.contains("2 turn err"));
        assert!(alert_display.summary.contains("2 stream retries"));
        assert!(alert_display.summary.contains("1 quota skips"));
        assert!(alert_display.summary.contains("1 worktree err"));
        assert!(alert_display.summary.contains("3 liveness adv"));
        assert!(alert_display.summary.contains("1 evidence adv"));
    }

    #[test]
    fn eval_reliability_display_surfaces_breakdowns_and_uses_theme_tokens() {
        use super::{
            eval_health_level_color, eval_reliability_display, format_reliability_breakdown,
            EvalHealthLevel,
        };
        use crate::theme;
        use hadron_gluon::eval::RuntimeReliabilitySummary;
        use std::collections::BTreeMap;

        let reliability = RuntimeReliabilitySummary {
            turn_errors: 4,
            liveness_advisories: 3,
            evidence_claim_advisories: 2,
            turn_errors_by_class: BTreeMap::from([
                ("TurnTimeout".to_string(), 1),
                ("HardQuota(CreditsExhausted)".to_string(), 2),
                ("NonRetryable".to_string(), 1),
            ]),
            liveness_advisory_symbols: BTreeMap::from([
                ("zeta_fn".to_string(), 1),
                ("alpha_fn".to_string(), 2),
            ]),
            evidence_advisory_reasons: BTreeMap::from([
                ("missing_command_output".to_string(), 2),
                ("zero_count_ignored".to_string(), 0),
            ]),
            ..Default::default()
        };

        let display = eval_reliability_display(&reliability);
        assert_eq!(
            display.items,
            vec![
                (
                    EvalHealthLevel::Alert,
                    "• Turn errors: 4 (HardQuota(CreditsExhausted): 2, NonRetryable: 1, TurnTimeout: 1)".to_string(),
                ),
                (
                    EvalHealthLevel::Warning,
                    "• Rule 1 liveness advisories: 3 (alpha_fn: 2, zeta_fn: 1)".to_string(),
                ),
                (
                    EvalHealthLevel::Warning,
                    "• Evidence claim advisories: 2 (missing_command_output: 2)".to_string(),
                ),
            ]
        );

        let many = BTreeMap::from([
            ("a".to_string(), 1),
            ("b".to_string(), 2),
            ("c".to_string(), 3),
            ("d".to_string(), 4),
            ("e".to_string(), 5),
            ("f".to_string(), 6),
            ("g".to_string(), 7),
        ]);
        assert_eq!(
            format_reliability_breakdown(&many, 6).as_deref(),
            Some("g: 7, f: 6, e: 5, d: 4, c: 3, b: 2 (+1 more)")
        );
        assert_eq!(format_reliability_breakdown(&many, 0), None);

        // Verify breakdown colors resolve via theme tokens under both dark and light presets.
        let _guard = theme::lock_obsidian_theme();
        let dark_alert = eval_health_level_color(display.items[0].0);
        let dark_warn = eval_health_level_color(display.items[1].0);
        assert_eq!(dark_alert, theme::error());
        assert_eq!(dark_warn, theme::warning());

        theme::set_active_preset(crate::config::ThemePreset::Daylight);
        let light_alert = eval_health_level_color(display.items[0].0);
        let light_warn = eval_health_level_color(display.items[1].0);
        assert_eq!(light_alert, theme::error());
        assert_eq!(light_warn, theme::warning());
        assert_ne!(light_alert, dark_alert);
        assert_ne!(light_warn, dark_warn);
    }

    #[test]
    fn eval_reliability_surfaces_orchestrator_recoveries_and_halts_with_theme_tokens() {
        use super::{
            eval_health_badge, eval_health_level_color, eval_reliability_display,
            has_severe_reliability_error, reliability_issue_count, reliability_warning_count,
            EvalHealthLevel,
        };
        use crate::theme;
        use hadron_gluon::eval::{
            GateSummary, RuntimeReliabilitySummary, SpendTotals, TrajectoryEvalReport,
            EVAL_SCHEMA_VERSION,
        };

        let mut report = TrajectoryEvalReport {
            schema_version: EVAL_SCHEMA_VERSION,
            total_events: 12,
            total_turns: 4,
            human_messages: 2,
            broadcast_count: 0,
            double_wake_incidents: vec![],
            skill_histogram: std::collections::BTreeMap::new(),
            turns_without_skill: 0,
            skill_misfires: vec![],
            selector_version_drift: vec![],
            legacy_misfires_prevented: 0,
            spend: SpendTotals::default(),
            cache_hit_ratio: Some(0.85),
            gate: GateSummary::default(),
            reliability: RuntimeReliabilitySummary {
                orchestrator_recoveries: 2,
                ..Default::default()
            },
            turn_latency: Default::default(),
            gate_latency: Default::default(),
            per_quark: Default::default(),
        };

        // Recoveries alone are Warning-level advisories (never severe alerts).
        assert_eq!(reliability_warning_count(&report.reliability), 2);
        assert_eq!(reliability_issue_count(&report.reliability), 2);
        assert!(!has_severe_reliability_error(&report.reliability));
        assert_eq!(
            eval_health_badge(Some(&report), None),
            ("2 advisory".to_string(), EvalHealthLevel::Warning)
        );
        let rec_display = eval_reliability_display(&report.reliability);
        assert!(rec_display.summary.contains("2 orch recoveries"));
        assert!(rec_display.summary.contains("0 orch halts"));
        assert_eq!(
            rec_display.items,
            vec![(
                EvalHealthLevel::Warning,
                "• Orchestrator recoveries: 2".to_string(),
            )]
        );

        // Orchestrator halts elevate reliability and badge severity to Alert.
        report.reliability.orchestrator_halts = 1;
        assert_eq!(reliability_warning_count(&report.reliability), 2);
        assert_eq!(reliability_issue_count(&report.reliability), 3);
        assert!(has_severe_reliability_error(&report.reliability));
        assert_eq!(
            eval_health_badge(Some(&report), None),
            ("3 alert(s)".to_string(), EvalHealthLevel::Alert)
        );
        let halt_display = eval_reliability_display(&report.reliability);
        assert!(halt_display.summary.contains("2 orch recoveries"));
        assert!(halt_display.summary.contains("1 orch halts"));
        assert_eq!(
            halt_display.items,
            vec![
                (
                    EvalHealthLevel::Alert,
                    "• Orchestrator halts: 1".to_string(),
                ),
                (
                    EvalHealthLevel::Warning,
                    "• Orchestrator recoveries: 2".to_string(),
                ),
            ]
        );

        // Verify Alert/Warning tokens resolve via theme::error()/theme::warning() across dark & light presets.
        let _guard = theme::lock_obsidian_theme();
        let dark_halt = eval_health_level_color(halt_display.items[0].0);
        let dark_rec = eval_health_level_color(halt_display.items[1].0);
        assert_eq!(dark_halt, theme::error());
        assert_eq!(dark_rec, theme::warning());
        assert_ne!(dark_halt, theme::danger());

        theme::set_active_preset(crate::config::ThemePreset::Daylight);
        let light_halt = eval_health_level_color(halt_display.items[0].0);
        let light_rec = eval_health_level_color(halt_display.items[1].0);
        assert_eq!(light_halt, theme::error());
        assert_eq!(light_rec, theme::warning());
        assert_ne!(light_halt, dark_halt);
        assert_ne!(light_rec, dark_rec);
    }

    #[test]
    fn eval_health_level_color_uses_theme_error_not_danger() {
        use super::{eval_health_level_color, EvalHealthLevel};
        use crate::theme;

        let _guard = theme::lock_obsidian_theme();
        let evaluating = eval_health_level_color(EvalHealthLevel::Evaluating);
        let healthy = eval_health_level_color(EvalHealthLevel::Healthy);
        let warning = eval_health_level_color(EvalHealthLevel::Warning);
        let alert = eval_health_level_color(EvalHealthLevel::Alert);

        assert_eq!(evaluating, theme::text_muted());
        assert_eq!(healthy, theme::success());
        assert_eq!(warning, theme::warning());
        assert_eq!(alert, theme::error());
        assert_ne!(
            alert,
            theme::danger(),
            "Stats alerts must use theme::error(), never window-close theme::danger()"
        );
    }

    #[test]
    fn eval_scope_labels_archives_and_cache_invalidation() {
        use super::{eval_roster_fingerprint, eval_scope_fingerprint};
        use crate::app::{CachedEvalReport, EvalScope};
        use crate::model::SessionInfo;
        use hadron_gluon::eval::{
            GateSummary, RuntimeReliabilitySummary, SpendTotals, TrajectoryEvalReport,
            EVAL_SCHEMA_VERSION,
        };
        use hadron_lattice::{Actor, Event, Kind, Team};

        assert_eq!(
            EvalScope::ALL.map(EvalScope::label),
            ["Current", "Last 5", "Last 10"]
        );
        assert_eq!(
            EvalScope::ALL.map(EvalScope::recent_archives),
            [0, 5, 10]
        );

        let e1 = Event::new(Actor::Human, None, Kind::Message { body: "hi".into() });
        let e2 = Event::new(Actor::Human, None, Kind::Message { body: "next".into() });
        let s1 = SessionInfo {
            id: "20261206_100000".into(),
            name: None,
        };
        let s2 = SessionInfo {
            id: "20261206_090000".into(),
            name: Some("Sprint 1".into()),
        };

        let fp_cur = eval_scope_fingerprint(&[e1.clone()], &[s1.clone()], 10, EvalScope::Current);
        let fp_cur_with_extra_archive = eval_scope_fingerprint(
            &[e1.clone()],
            &[s1.clone(), s2.clone()],
            18,
            EvalScope::Current,
        );
        assert_eq!(
            fp_cur, fp_cur_with_extra_archive,
            "Current scope must ignore archive list changes"
        );

        let fp_r5_one = eval_scope_fingerprint(&[e1.clone()], &[s1.clone()], 10, EvalScope::Recent5);
        let fp_r5_two =
            eval_scope_fingerprint(&[e1.clone()], &[s1.clone(), s2], 18, EvalScope::Recent5);
        assert_ne!(fp_cur, fp_r5_one, "Scope must separate cache keys");
        assert_ne!(
            fp_r5_one, fp_r5_two,
            "Recent5 fingerprint must invalidate when recent archived sessions change"
        );
        assert_ne!(
            fp_r5_one,
            eval_scope_fingerprint(&[e1, e2], &[s1], 10, EvalScope::Recent5),
            "Recent5 fingerprint must invalidate when active events change"
        );

        let roster_fp = eval_roster_fingerprint(&Team::default());
        let cached = CachedEvalReport {
            scope: EvalScope::Recent5,
            events_fingerprint: fp_r5_one,
            roster_fingerprint: roster_fp,
            report: TrajectoryEvalReport {
                schema_version: EVAL_SCHEMA_VERSION,
                total_events: 1,
                total_turns: 1,
                human_messages: 1,
                broadcast_count: 0,
                double_wake_incidents: vec![],
                skill_histogram: std::collections::BTreeMap::new(),
                turns_without_skill: 0,
                skill_misfires: vec![],
                selector_version_drift: vec![],
                legacy_misfires_prevented: 0,
                spend: SpendTotals::default(),
                cache_hit_ratio: None,
                gate: GateSummary::default(),
                reliability: RuntimeReliabilitySummary::default(),
                turn_latency: Default::default(),
                gate_latency: Default::default(),
                per_quark: Default::default(),
            },
            baseline_delta: None,
        };
        assert!(cached.matches(EvalScope::Recent5, fp_r5_one, roster_fp));
        assert!(!cached.matches(EvalScope::Current, fp_r5_one, roster_fp));
        assert!(!cached.matches(EvalScope::Recent10, fp_r5_one, roster_fp));
        assert!(!cached.matches(EvalScope::Recent5, fp_r5_two, roster_fp));
        assert!(!cached.matches(EvalScope::Recent5, fp_r5_one, roster_fp.wrapping_add(1)));
    }

    #[test]
    fn eval_trend_pills_formatting_polarity_and_tokens() {
        use super::{
            eval_current_vs_archive_baseline, eval_trend_pills, eval_trend_tone_color,
            EvalTrendPill, EvalTrendTone,
        };
        use crate::theme;
        use hadron_gluon::eval::{
            GateSummary, RuntimeReliabilitySummary, SkillMisfire, SpendTotals,
            TrajectoryEvalReport, EVAL_SCHEMA_VERSION,
        };
        use hadron_lattice::{Actor, Event, Kind, QuarkId};

        let make_report = |events: usize,
                           turns: usize,
                           gate_rate: Option<f64>,
                           cache_rate: Option<f64>,
                           misfires: usize,
                           reliability: RuntimeReliabilitySummary| {
            let misfire_vec = (0..misfires)
                .map(|i| SkillMisfire {
                    actor: QuarkId::new("acp-agy"),
                    event_id: Event::new(Actor::Human, None, Kind::Message { body: format!("m{i}") })
                        .id,
                    skill_id: "brainstorming".into(),
                    reason: "misfire".into(),
                })
                .collect();
            TrajectoryEvalReport {
                schema_version: EVAL_SCHEMA_VERSION,
                total_events: events,
                total_turns: turns,
                human_messages: 1,
                broadcast_count: 0,
                double_wake_incidents: vec![],
                skill_histogram: std::collections::BTreeMap::new(),
                turns_without_skill: 0,
                skill_misfires: misfire_vec,
                selector_version_drift: vec![],
                legacy_misfires_prevented: 0,
                spend: SpendTotals::default(),
                cache_hit_ratio: cache_rate,
                gate: GateSummary {
                    passed: 0,
                    blocked: 0,
                    pass_rate: gate_rate,
                    ..Default::default()
                },
                reliability,
                turn_latency: Default::default(),
                gate_latency: Default::default(),
                per_quark: Default::default(),
            }
        };

        // Empty current turns, zero archived sessions, or empty archives -> None.
        let empty_cur = make_report(0, 0, None, None, 0, RuntimeReliabilitySummary::default());
        let empty_hist = make_report(0, 0, None, None, 0, RuntimeReliabilitySummary::default());
        let hist_1 = make_report(
            50,
            10,
            Some(0.80),
            Some(0.70),
            2,
            RuntimeReliabilitySummary {
                liveness_advisories: 3,
                ..Default::default()
            },
        );
        let nz = |n| std::num::NonZeroUsize::new(n).unwrap();
        assert!(eval_current_vs_archive_baseline(nz(1), &hist_1, &empty_cur).is_none());
        assert!(eval_current_vs_archive_baseline(nz(2), &empty_hist, &hist_1).is_none());

        // Improved current vs 1 archived session: higher rates + fewer misfires & reliability issues.
        let improved_cur = make_report(
            20,
            5,
            Some(0.95),
            Some(0.825),
            0,
            RuntimeReliabilitySummary {
                liveness_advisories: 1,
                ..Default::default()
            },
        );
        let improved_delta = eval_current_vs_archive_baseline(nz(1), &hist_1, &improved_cur)
            .expect("archived history must yield baseline comparison");
        assert_eq!(
            eval_trend_pills(&improved_delta),
            vec![
                EvalTrendPill {
                    label: "Gate +15.0 pp".into(),
                    tone: EvalTrendTone::Improved,
                },
                EvalTrendPill {
                    label: "Cache +12.5 pp".into(),
                    tone: EvalTrendTone::Improved,
                },
                EvalTrendPill {
                    label: "Misfires -2".into(),
                    tone: EvalTrendTone::Improved,
                },
                EvalTrendPill {
                    label: "Reliability -2".into(),
                    tone: EvalTrendTone::Improved,
                },
            ]
        );

        // Apples-to-apples multi-session archive average:
        // 5 archived sessions with 10 misfires total (2.0/session) and 5 turn errors (1.0/session),
        // compared against 1 current session with 3 misfires (+1 vs avg) and 2 turn errors (+1 vs avg).
        // Comparing against the raw 5-session sum would falsely show Misfires -7 / Reliability -3!
        let hist_5 = make_report(
            250,
            50,
            Some(0.80),
            Some(0.70),
            10,
            RuntimeReliabilitySummary {
                turn_errors: 5,
                liveness_advisories: 15,
                ..Default::default()
            },
        );
        let regressed_cur = make_report(
            15,
            4,
            Some(0.65),
            Some(0.66),
            3,
            RuntimeReliabilitySummary {
                turn_errors: 2,
                liveness_advisories: 3,
                ..Default::default()
            },
        );
        let regressed_delta = eval_current_vs_archive_baseline(nz(5), &hist_5, &regressed_cur)
            .expect("5 archived sessions must yield per-session comparison");
        assert_eq!(
            eval_trend_pills(&regressed_delta),
            vec![
                EvalTrendPill {
                    label: "Gate -15.0 pp".into(),
                    tone: EvalTrendTone::Regressed,
                },
                EvalTrendPill {
                    label: "Cache -4.0 pp".into(),
                    tone: EvalTrendTone::Warning,
                },
                EvalTrendPill {
                    label: "Misfires +1".into(),
                    tone: EvalTrendTone::Warning,
                },
                EvalTrendPill {
                    label: "Reliability +1".into(),
                    tone: EvalTrendTone::Regressed,
                },
            ]
        );

        // Fractional per-session average: 5 archives with 2 total misfires (0.4/session) and
        // 2 total turn errors (0.4/session) vs current with 1 misfire (+0.6) and 1 turn error (+0.6).
        let hist_5_frac = make_report(
            100,
            25,
            Some(1.0),
            None,
            2,
            RuntimeReliabilitySummary {
                turn_errors: 2,
                ..Default::default()
            },
        );
        let cur_frac = make_report(
            20,
            5,
            Some(1.0),
            None,
            1,
            RuntimeReliabilitySummary {
                turn_errors: 1,
                ..Default::default()
            },
        );
        let frac_delta = eval_current_vs_archive_baseline(nz(5), &hist_5_frac, &cur_frac).unwrap();
        assert_eq!(
            eval_trend_pills(&frac_delta),
            vec![
                EvalTrendPill {
                    label: "Gate 0.0 pp".into(),
                    tone: EvalTrendTone::Neutral,
                },
                EvalTrendPill {
                    label: "Misfires +0.6".into(),
                    tone: EvalTrendTone::Warning,
                },
                EvalTrendPill {
                    label: "Reliability +0.6".into(),
                    tone: EvalTrendTone::Regressed,
                },
            ]
        );

        // Deadband near-zero rates normalize to Neutral 0.0 pp without "-0.0 pp", non-finite rates
        // are skipped, and severe turn error rise is never masked when net reliability delta is 0.
        let mut edge_delta = eval_current_vs_archive_baseline(nz(1), &hist_1, &hist_1).unwrap();
        edge_delta.rate_delta.gate_pass_rate_delta = Some(-0.0001);
        edge_delta.rate_delta.cache_hit_ratio_delta = Some(f64::NAN);
        edge_delta.turn_errors_per_session_delta = 1.0;
        edge_delta.reliability_per_session_delta = 0.0;
        assert_eq!(
            eval_trend_pills(&edge_delta),
            vec![
                EvalTrendPill {
                    label: "Gate 0.0 pp".into(),
                    tone: EvalTrendTone::Neutral,
                },
                EvalTrendPill {
                    label: "Misfires 0".into(),
                    tone: EvalTrendTone::Neutral,
                },
                EvalTrendPill {
                    label: "Reliability 0".into(),
                    tone: EvalTrendTone::Regressed,
                },
            ]
        );

        // Soft reliability increase (advisories only) maps to Warning, not Regressed.
        let mut soft_delta = eval_current_vs_archive_baseline(nz(1), &hist_1, &hist_1).unwrap();
        soft_delta.rate_delta.gate_pass_rate_delta = None;
        soft_delta.rate_delta.cache_hit_ratio_delta = None;
        soft_delta.reliability_per_session_delta = 2.0;
        assert_eq!(
            eval_trend_pills(&soft_delta),
            vec![
                EvalTrendPill {
                    label: "Misfires 0".into(),
                    tone: EvalTrendTone::Neutral,
                },
                EvalTrendPill {
                    label: "Reliability +2".into(),
                    tone: EvalTrendTone::Warning,
                },
            ]
        );

        // Color tokens must match theme::success / warning / error / text_muted (never danger).
        let _guard = theme::lock_obsidian_theme();
        assert_eq!(eval_trend_tone_color(EvalTrendTone::Neutral), theme::text_muted());
        assert_eq!(eval_trend_tone_color(EvalTrendTone::Improved), theme::success());
        assert_eq!(eval_trend_tone_color(EvalTrendTone::Warning), theme::warning());
        assert_eq!(eval_trend_tone_color(EvalTrendTone::Regressed), theme::error());
        assert_ne!(
            eval_trend_tone_color(EvalTrendTone::Regressed),
            theme::danger(),
            "Eval trend regression pills must use theme::error(), never theme::danger()"
        );
    }

    #[test]
    fn eval_current_vs_archive_baseline_temp_repo_never_self_cancels_or_dilutes() {
        use super::{
            eval_current_vs_archive_baseline, eval_trend_pills, EvalTrendPill, EvalTrendTone,
        };
        use hadron_gluon::eval::{evaluate_field_file, evaluate_recent_archives_only};
        use hadron_lattice::{Actor, Event, Kind, QuarkId, QuarkState};

        let tmp = tempfile::tempdir().unwrap();
        let hadron_dir = tmp.path().join(".hadron");
        let sessions_dir = hadron_dir.join("sessions");
        std::fs::create_dir_all(&hadron_dir).unwrap();

        let write_session = |path: &std::path::Path, passed_gates: usize, blocked_gates: usize, turn_errors: usize| {
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            let ask = Event::new(
                Actor::Human,
                None,
                Kind::Message {
                    body: "@opus run task".into(),
                },
            );
            hadron_lattice::io::append_event(path, &ask).unwrap();
            for i in 0..passed_gates {
                let reply = Event::new(
                    Actor::Quark(QuarkId::new("opus")),
                    Some(QuarkId::new("orch")),
                    Kind::Message {
                        body: format!("@orchestrator ok {i}"),
                    },
                )
                .with_answers(ask.id)
                .with_receipt(format!(
                    "branch: `quark/opus/01PASS{i}` | head: `1111111{i}` | files (1): `a.rs` | gate: `passed`"
                ).into());
                hadron_lattice::io::append_event(path, &reply).unwrap();
            }
            for i in 0..blocked_gates {
                let reply = Event::new(
                    Actor::Quark(QuarkId::new("opus")),
                    Some(QuarkId::new("orch")),
                    Kind::Message {
                        body: format!("@orchestrator fail {i}"),
                    },
                )
                .with_answers(ask.id)
                .with_receipt(format!(
                    "branch: `quark/opus/01FAIL{i}` | head: `2222222{i}` | files (1): `b.rs` | gate: `failed`"
                ).into());
                hadron_lattice::io::append_event(path, &reply).unwrap();
            }
            for _ in 0..turn_errors {
                let err = Event::new(
                    Actor::Quark(QuarkId::new("opus")),
                    None,
                    Kind::Status {
                        state: QuarkState::Error,
                    },
                );
                hadron_lattice::io::append_event(path, &err).unwrap();
            }
        };

        // 5 archived sessions: each had 100% gate pass rate (2 passed, 0 blocked) and 1 turn error (avg 1.0/session).
        for idx in 1..=5 {
            let arch = sessions_dir
                .join(format!("2026120{idx}_100000"))
                .join("field.jsonl");
            write_session(&arch, 2, 0, 1);
        }

        // Active session regresses: 50% gate pass rate (1 passed, 1 blocked) and 3 turn errors (+2 vs archive avg).
        let active_field = hadron_dir.join("field.jsonl");
        write_session(&active_field, 1, 1, 3);

        let current = evaluate_field_file(&active_field, None).unwrap();
        assert_eq!(current.gate.pass_rate, Some(0.5));
        let (archived_count, archives) = evaluate_recent_archives_only(&active_field, None, 5)
            .unwrap()
            .expect("5 archived sessions must be discovered");
        assert_eq!(archived_count.get(), 5);
        assert_eq!(archives.gate.pass_rate, Some(1.0));
        assert_eq!(archives.reliability.turn_errors, 5);

        let baseline = eval_current_vs_archive_baseline(archived_count, &archives, &current)
            .expect("regression against 5 archived sessions must yield comparison");
        assert_eq!(
            eval_trend_pills(&baseline),
            vec![
                EvalTrendPill {
                    label: "Gate -50.0 pp".into(),
                    tone: EvalTrendTone::Regressed,
                },
                EvalTrendPill {
                    label: "Misfires 0".into(),
                    tone: EvalTrendTone::Neutral,
                },
                EvalTrendPill {
                    label: "Reliability +2".into(),
                    tone: EvalTrendTone::Regressed,
                },
            ],
            "Gate rate must not be diluted by active session, and Reliability must compare 3 against 5/5=1.0 (+2 Regressed), never 3-(5+3)=-5"
        );
    }

    #[test]
    fn eval_latency_tiles_and_trend_pills_format_correctly() {
        use super::{
            eval_latency_note_and_tooltip, eval_latency_p50_label, eval_trend_pills,
            EvalTrendPill, EvalTrendTone,
        };
        use hadron_gluon::eval::{
            EvalDelta, GateSummary, LatencySummary, RuntimeReliabilitySummary, SpendTotals,
            TrajectoryEvalReport, EVAL_SCHEMA_VERSION,
        };

        let empty = LatencySummary::default();
        assert_eq!(eval_latency_p50_label(&empty), "n/a");
        assert_eq!(eval_latency_note_and_tooltip("Turn", &empty), (None, None));

        let non_finite = LatencySummary {
            samples: 2,
            p50_secs: Some(f64::NAN),
            p90_secs: Some(1.0),
            max_secs: Some(2.0),
        };
        assert_eq!(eval_latency_p50_label(&non_finite), "n/a");
        assert_eq!(eval_latency_note_and_tooltip("Gate", &non_finite), (None, None));

        let sample = LatencySummary {
            samples: 6,
            p50_secs: Some(3.42),
            p90_secs: Some(8.25),
            max_secs: Some(12.1),
        };
        assert_eq!(eval_latency_p50_label(&sample), "3.4s");
        let (note, tip) = eval_latency_note_and_tooltip("Turn", &sample);
        assert_eq!(note.as_deref(), Some("p90 8.2s / 12.1s (6)"));
        assert_eq!(
            tip.as_deref(),
            Some("Turn latency — p50: 3.4s · p90: 8.2s · max: 12.1s (n = 6)")
        );

        let arch = TrajectoryEvalReport {
            schema_version: EVAL_SCHEMA_VERSION,
            total_events: 10,
            total_turns: 3,
            human_messages: 1,
            broadcast_count: 0,
            double_wake_incidents: vec![],
            skill_histogram: std::collections::BTreeMap::new(),
            turns_without_skill: 0,
            skill_misfires: vec![],
            selector_version_drift: vec![],
            legacy_misfires_prevented: 0,
            spend: SpendTotals::default(),
            cache_hit_ratio: None,
            gate: GateSummary::default(),
            reliability: RuntimeReliabilitySummary::default(),
            turn_latency: LatencySummary {
                samples: 4,
                p50_secs: Some(10.0),
                p90_secs: Some(15.0),
                max_secs: Some(20.0),
            },
            gate_latency: LatencySummary {
                samples: 3,
                p50_secs: Some(2.0),
                p90_secs: Some(4.0),
                max_secs: Some(6.0),
            },
            per_quark: Default::default(),
        };
        let mut cur = arch.clone();
        cur.turn_latency.p50_secs = Some(7.5); // -2.5s Improved
        cur.gate_latency.p50_secs = Some(7.5); // +5.5s Regressed
        let mut rate_delta = EvalDelta::diff(&arch, &cur);
        rate_delta.turn_latency_p50_delta = Some(-2.5);
        rate_delta.gate_latency_p50_delta = Some(5.5);

        let baseline = super::super::EvalBaselineComparison {
            archived_sessions: std::num::NonZeroUsize::new(1).unwrap(),
            rate_delta,
            misfires_per_session_delta: 0.0,
            reliability_per_session_delta: 0.0,
            turn_errors_per_session_delta: 0.0,
            worktree_errors_per_session_delta: 0.0,
            orchestrator_halts_per_session_delta: 0.0,
            audit_blocks_per_session_delta: 0.0,
        };
        let pills = eval_trend_pills(&baseline);
        assert!(pills.contains(&EvalTrendPill {
            label: "Turn p50 -2.5s".into(),
            tone: EvalTrendTone::Improved,
        }));
        assert!(pills.contains(&EvalTrendPill {
            label: "Gate p50 +5.5s".into(),
            tone: EvalTrendTone::Regressed,
        }));

        let mut deadband = baseline.clone();
        deadband.rate_delta.turn_latency_p50_delta = Some(-0.02);
        deadband.rate_delta.gate_latency_p50_delta = Some(1.4);
        let deadband_pills = eval_trend_pills(&deadband);
        assert!(deadband_pills.contains(&EvalTrendPill {
            label: "Turn p50 0.0s".into(),
            tone: EvalTrendTone::Neutral,
        }));
        assert!(deadband_pills.contains(&EvalTrendPill {
            label: "Gate p50 +1.4s".into(),
            tone: EvalTrendTone::Warning,
        }));
    }

    #[test]
    fn eval_trend_pills_escalate_orchestrator_halts_and_surface_audit_blocks_with_theme_tokens() {
        use super::{
            eval_current_vs_archive_baseline, eval_trend_pills, eval_trend_tone_color,
            EvalTrendPill, EvalTrendTone,
        };
        use crate::theme;
        use hadron_gluon::eval::{
            GateSummary, RuntimeReliabilitySummary, SpendTotals, TrajectoryEvalReport,
            EVAL_SCHEMA_VERSION,
        };

        let make_report = |audit_blocks: usize, reliability: RuntimeReliabilitySummary| {
            TrajectoryEvalReport {
                schema_version: EVAL_SCHEMA_VERSION,
                total_events: 20,
                total_turns: 4,
                human_messages: 1,
                broadcast_count: 0,
                double_wake_incidents: vec![],
                skill_histogram: std::collections::BTreeMap::new(),
                turns_without_skill: 0,
                skill_misfires: vec![],
                selector_version_drift: vec![],
                legacy_misfires_prevented: 0,
                spend: SpendTotals::default(),
                cache_hit_ratio: Some(0.8),
                gate: GateSummary {
                    passed: 2,
                    blocked: audit_blocks,
                    audit_blocks,
                    pass_rate: Some(1.0),
                    ..Default::default()
                },
                reliability,
                turn_latency: Default::default(),
                gate_latency: Default::default(),
                per_quark: Default::default(),
            }
        };

        let nz = |n| std::num::NonZeroUsize::new(n).unwrap();

        // 1. Flat total reliability count (1 soft advisory -> 1 orchestrator halt) must escalate to Regressed,
        //    and an increase in audit blocks per session must surface an Audit Regressed pill.
        let hist = make_report(
            1, // 0.5/session across 2 archives
            RuntimeReliabilitySummary {
                liveness_advisories: 2, // 1.0/session
                orchestrator_halts: 0,
                ..Default::default()
            },
        );
        let cur_halt_and_audit = make_report(
            2, // +1.5 vs 0.5/session
            RuntimeReliabilitySummary {
                liveness_advisories: 0,
                orchestrator_halts: 1, // +1.0/session, total rel delta = 0
                ..Default::default()
            },
        );
        let cmp = eval_current_vs_archive_baseline(nz(2), &hist, &cur_halt_and_audit)
            .expect("baseline must be computed");
        assert!((cmp.orchestrator_halts_per_session_delta - 1.0).abs() < 1e-6);
        assert!((cmp.audit_blocks_per_session_delta - 1.5).abs() < 1e-6);
        let pills = eval_trend_pills(&cmp);
        assert!(
            pills.contains(&EvalTrendPill {
                label: "Reliability 0".into(),
                tone: EvalTrendTone::Regressed,
            }),
            "flat reliability count with increased orchestrator_halts must be Regressed: {pills:?}"
        );
        assert!(
            pills.contains(&EvalTrendPill {
                label: "Audit +1.5".into(),
                tone: EvalTrendTone::Regressed,
            }),
            "audit block increase must surface Regressed Audit pill: {pills:?}"
        );

        // 2. Lower total reliability count (5 advisories -> 1 halt) must cap tone at Warning (never Improved),
        //    while fewer audit blocks surfaces an Improved Audit pill.
        let hist_many = make_report(
            4, // 2.0/session across 2 archives
            RuntimeReliabilitySummary {
                liveness_advisories: 10, // 5.0/session
                orchestrator_halts: 0,
                ..Default::default()
            },
        );
        let cur_fewer_rel_with_halt = make_report(
            0, // -2.0/session
            RuntimeReliabilitySummary {
                liveness_advisories: 0,
                orchestrator_halts: 1, // +1.0/session, total rel delta = -4
                ..Default::default()
            },
        );
        let cmp_mixed = eval_current_vs_archive_baseline(nz(2), &hist_many, &cur_fewer_rel_with_halt)
            .expect("baseline must be computed");
        let mixed_pills = eval_trend_pills(&cmp_mixed);
        assert!(
            mixed_pills.contains(&EvalTrendPill {
                label: "Reliability -4".into(),
                tone: EvalTrendTone::Warning,
            }),
            "lower total reliability with increased orchestrator_halts must be Warning: {mixed_pills:?}"
        );
        assert!(
            mixed_pills.contains(&EvalTrendPill {
                label: "Audit -2".into(),
                tone: EvalTrendTone::Improved,
            }),
            "fewer audit blocks must surface Improved Audit pill: {mixed_pills:?}"
        );

        // 3. Zero/deadband audit delta omits Audit pill cleanly, and dark/light theme tokens resolve properly.
        let cur_zero_audit = make_report(0, RuntimeReliabilitySummary::default());
        let hist_zero_audit = make_report(0, RuntimeReliabilitySummary::default());
        let cmp_zero = eval_current_vs_archive_baseline(nz(1), &hist_zero_audit, &cur_zero_audit)
            .expect("baseline must be computed");
        assert!(
            eval_trend_pills(&cmp_zero)
                .iter()
                .all(|p| !p.label.starts_with("Audit ")),
            "zero audit delta must omit Audit pill"
        );

        let _guard = theme::lock_obsidian_theme();
        assert!(theme::is_dark());
        let dark_regressed = eval_trend_tone_color(EvalTrendTone::Regressed);
        let dark_warning = eval_trend_tone_color(EvalTrendTone::Warning);
        let dark_improved = eval_trend_tone_color(EvalTrendTone::Improved);
        assert_eq!(dark_regressed, theme::error());
        assert_eq!(dark_warning, theme::warning());
        assert_eq!(dark_improved, theme::success());

        theme::set_active_preset(crate::config::ThemePreset::Daylight);
        assert!(!theme::is_dark());
        assert_eq!(eval_trend_tone_color(EvalTrendTone::Regressed), theme::error());
        assert_eq!(eval_trend_tone_color(EvalTrendTone::Warning), theme::warning());
        assert_eq!(eval_trend_tone_color(EvalTrendTone::Improved), theme::success());
        assert_ne!(
            dark_improved,
            eval_trend_tone_color(EvalTrendTone::Improved),
            "light mode trend colors must follow light-mode theme::* polarity"
        );
    }

    #[test]
    fn per_quark_eval_rows_sort_by_turns_desc_then_id_asc_and_format_metrics() {
        use super::per_quark_eval_rows;
        use hadron_gluon::eval::{LatencySummary, QuarkEvalSummary, SpendTotals};
        use std::collections::BTreeMap;

        let mut per_quark = BTreeMap::new();
        per_quark.insert(
            "zeta".to_string(),
            QuarkEvalSummary {
                turns: 4,
                turn_errors: 0,
                gate_passed: 2,
                gate_blocked: 0,
                spend: SpendTotals::default(),
                cache_hit_ratio: Some(0.5),
                turn_latency: LatencySummary {
                    samples: 2,
                    p50_secs: Some(9.25),
                    p90_secs: Some(12.0),
                    max_secs: Some(12.0),
                },
            },
        );
        per_quark.insert(
            "alpha".to_string(),
            QuarkEvalSummary {
                turns: 4,
                turn_errors: 2,
                gate_passed: 1,
                gate_blocked: 1,
                spend: SpendTotals::default(),
                cache_hit_ratio: None,
                turn_latency: LatencySummary::default(),
            },
        );
        per_quark.insert(
            "cli-agy".to_string(),
            QuarkEvalSummary {
                turns: 11,
                turn_errors: 0,
                gate_passed: 5,
                gate_blocked: 0,
                spend: SpendTotals::default(),
                cache_hit_ratio: Some(0.842),
                turn_latency: LatencySummary {
                    samples: 6,
                    p50_secs: Some(14.5),
                    p90_secs: Some(25.0),
                    max_secs: Some(40.0),
                },
            },
        );

        let rows = per_quark_eval_rows(&per_quark);
        assert_eq!(rows.len(), 3);
        assert_eq!(
            rows.iter().map(|r| r.quark_id.as_str()).collect::<Vec<_>>(),
            vec!["cli-agy", "alpha", "zeta"]
        );

        assert_eq!(rows[0].turns, 11);
        assert_eq!(rows[0].turn_errors, 0);
        assert_eq!(rows[0].gate_passed, 5);
        assert_eq!(rows[0].gate_blocked, 0);
        assert_eq!(rows[0].cache_hit_label, "84.2%");
        assert_eq!(rows[0].turn_p50_label, "14.5s");

        assert_eq!(rows[1].turns, 4);
        assert_eq!(rows[1].turn_errors, 2);
        assert_eq!(rows[1].gate_passed, 1);
        assert_eq!(rows[1].gate_blocked, 1);
        assert_eq!(rows[1].cache_hit_label, "n/a");
        assert_eq!(rows[1].turn_p50_label, "n/a");

        assert_eq!(rows[2].cache_hit_label, "50.0%");
        assert_eq!(rows[2].turn_p50_label, "9.2s");
    }

    #[test]
    fn stats_kpi_tokens_and_active_quark_partitioning_stay_distinct_and_sorted() {
        use super::{compare_active_stats_quarks, is_stats_quark_active};
        use crate::config::ThemePreset;
        use crate::model::QuarkStats;
        use crate::theme;

        // 1. Fresh (info), Cached (success), and Cost (accent) stay distinct across dark/light presets.
        let _guard = theme::lock_obsidian_theme();
        for preset in [ThemePreset::Obsidian, ThemePreset::Oled, ThemePreset::Daylight] {
            theme::set_active_preset(preset);
            let fresh = theme::info();
            let cached = theme::success();
            let cost = theme::accent();
            assert_ne!(fresh, cached, "{preset:?}: Fresh and Cached KPI colors must differ");
            assert_ne!(fresh, cost, "{preset:?}: Fresh and Cost KPI colors must differ");
            assert_ne!(cached, cost, "{preset:?}: Cached and Cost KPI colors must differ");
        }

        // 2. Active vs idle partitioning respects turns, spend, live context, and live quota.
        let idle = QuarkStats::default();
        assert!(!is_stats_quark_active(&idle, false, false));
        assert!(is_stats_quark_active(&idle, true, false));
        assert!(is_stats_quark_active(&idle, false, true));

        let with_turns = QuarkStats {
            turns: 3,
            fresh: 500,
            cached: 100,
            ..Default::default()
        };
        let more_turns = QuarkStats {
            turns: 5,
            fresh: 200,
            cached: 0,
            ..Default::default()
        };
        let same_turns_more_spend = QuarkStats {
            turns: 3,
            fresh: 900,
            cached: 100,
            ..Default::default()
        };
        assert!(is_stats_quark_active(&with_turns, false, false));

        let mut items = vec![
            ("Beta", "beta", &idle),
            ("Agy", "agy", &with_turns),
            ("Opus", "opus", &more_turns),
            ("Codex", "codex", &same_turns_more_spend),
        ];
        items.sort_by(|a, b| compare_active_stats_quarks(a.0, a.1, a.2, b.0, b.1, b.2));
        let ordered: Vec<_> = items.into_iter().map(|(_, id, _)| id).collect();
        assert_eq!(ordered, vec!["opus", "codex", "agy", "beta"]);
    }

    #[test]
    fn stats_and_flamechart_ssot_tokens_and_polarity_guards() {
        let stats_src = include_str!("stats.rs");
        let stats_prod = stats_src.split("\n#[cfg(test)]\nmod tests").next().unwrap_or(stats_src);
        let flame_src = include_str!("flamechart.rs");
        let flame_prod = flame_src.split("\n#[cfg(test)]\nmod tests").next().unwrap_or(flame_src);

        assert!(
            stats_prod.contains("widgets::empty_state(") && stats_prod.contains(".min_w(px(108.0))"),
            "stats.rs must use SSOT widgets::empty_state and 108px min-width on KPI tiles"
        );
        assert!(
            stats_prod.contains("\"Reliability & Incident Details\""),
            "stats.rs must render non-zero reliability details inside a bordered callout box"
        );
        assert!(
            flame_prod.contains("widgets::session_card()")
                && !flame_prod.contains("0xc778dd")
                && !flame_prod.contains("0xa87ffb")
                && !flame_prod.contains("0x62c073")
                && !flame_prod.contains("0xe5c07b"),
            "flamechart.rs must wrap in widgets::session_card() with zero hardcoded hex colors"
        );
    }

    #[gpui::test]
    fn swarm_eval_tiles_and_boxes_fit_within_narrow_inspector_bounds(
        cx: &mut gpui::TestAppContext,
    ) {
        use super::{
            PerQuarkEvalRow, swarm_eval_dream_box, swarm_eval_kpi_grid, swarm_eval_per_quark_row,
            swarm_eval_reliability_box,
        };
        use crate::app::widgets::{session_card, stat_tile, stat_tile_with_note};
        use gpui::{
            AppContext as _, Context, InteractiveElement as _, ParentElement as _, Render,
            Styled as _, Window, px,
        };
        use gpui_component::{Root, h_flex, v_flex};
        use hadron_gluon::eval::{
            EVAL_SCHEMA_VERSION, GateSummary, LatencySummary, RuntimeReliabilitySummary,
            SpendTotals, TrajectoryEvalReport,
        };
        use hadron_lattice::dream::{DREAM_SUMMARY_SCHEMA_VERSION, DreamSummary};

        struct EvalLayoutHarness {
            width: f32,
            report: TrajectoryEvalReport,
            dream: DreamSummary,
        }

        impl Render for EvalLayoutHarness {
            fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl gpui::IntoElement {
                let incident_lines = vec![
                    (
                        super::EvalHealthLevel::Alert,
                        "• Gate audit blocks (fail-closed): 2 across long worktree branch quark/acp-agy/01MA24EAJK4EV48TP81DSCZ7YK".to_string(),
                    ),
                    (
                        super::EvalHealthLevel::Warning,
                        "• Turn retries: 3 transient provider capacity errors recovered cleanly".to_string(),
                    ),
                ];

                let per_quark_clean = PerQuarkEvalRow {
                    quark_id: "quark-a".to_string(),
                    turns: 12,
                    turn_errors: 0,
                    gate_passed: 4,
                    gate_blocked: 0,
                    cache_hit_label: "94.5%".to_string(),
                    turn_p50_label: "14.2s".to_string(),
                };
                let per_quark_errored = PerQuarkEvalRow {
                    quark_id: "quark-b".to_string(),
                    turns: 9,
                    turn_errors: 2,
                    gate_passed: 2,
                    gate_blocked: 1,
                    cache_hit_label: "88.0%".to_string(),
                    turn_p50_label: "19.5s".to_string(),
                };

                v_flex()
                    .w(px(self.width))
                    .min_w_0()
                    .debug_selector(|| "eval-harness-root".into())
                    .child(
                        session_card()
                            .w_full()
                            .min_w_0()
                            .gap_3()
                            .child(swarm_eval_kpi_grid(&self.report))
                            .child(swarm_eval_reliability_box(incident_lines))
                            .child(
                                v_flex()
                                    .w_full()
                                    .min_w_0()
                                    .gap_1p5()
                                    .child(swarm_eval_per_quark_row(
                                        0,
                                        &per_quark_clean,
                                        "@Alpha".to_string(),
                                        crate::theme::info().into(),
                                    ))
                                    .child(swarm_eval_per_quark_row(
                                        1,
                                        &per_quark_errored,
                                        "@Beta".to_string(),
                                        crate::theme::warning().into(),
                                    )),
                            )
                            .child(swarm_eval_dream_box(Some(&self.dream))),
                    )
                    .child(
                        h_flex()
                            .w_full()
                            .min_w_0()
                            .items_stretch()
                            .flex_wrap()
                            .gap_3()
                            .child(
                                stat_tile("Turns", "42".to_string(), crate::theme::text())
                                    .min_w(px(108.0)),
                            )
                            .child(
                                stat_tile_with_note(
                                    "Cost",
                                    "$123.45".to_string(),
                                    crate::theme::accent(),
                                    Some("!"),
                                    Some("Partial provider reporting"),
                                )
                                .min_w(px(108.0)),
                            ),
                    )
            }
        }

        let _guard = crate::theme::lock_obsidian_theme();
        cx.update(gpui_component::init);

        let report = TrajectoryEvalReport {
            schema_version: EVAL_SCHEMA_VERSION,
            total_events: 120,
            total_turns: 42,
            human_messages: 7,
            broadcast_count: 2,
            double_wake_incidents: Vec::new(),
            skill_histogram: Default::default(),
            turns_without_skill: 0,
            skill_misfires: Vec::new(),
            selector_version_drift: Vec::new(),
            legacy_misfires_prevented: 12,
            spend: SpendTotals::default(),
            cache_hit_ratio: Some(0.945),
            gate: GateSummary {
                passed: 17,
                blocked: 1,
                pass_rate: Some(17.0 / 18.0),
                audit_blocks: 2,
                ..Default::default()
            },
            reliability: RuntimeReliabilitySummary {
                turn_errors: 3,
                liveness_advisories: 2,
                ..Default::default()
            },
            turn_latency: LatencySummary {
                samples: 18,
                p50_secs: Some(14.2),
                p90_secs: Some(38.6),
                max_secs: Some(61.0),
            },
            gate_latency: LatencySummary {
                samples: 18,
                p50_secs: Some(8.4),
                p90_secs: Some(19.1),
                max_secs: Some(27.3),
            },
            per_quark: Default::default(),
        };
        let dream = DreamSummary {
            schema_version: DREAM_SUMMARY_SCHEMA_VERSION,
            notes_scanned: 220,
            notes_cleaned: 0,
            stale_worktrees_found: 0,
            orphan_notes: Vec::new(),
            dead_index_links: Vec::new(),
            duplicate_index_slugs: Vec::new(),
            cold_notes: Vec::new(),
            oversized_feature_rows: Vec::new(),
            timestamp: 0,
        };

        for width in [360.0_f32, 440.0_f32, 760.0_f32] {
            let report = report.clone();
            let dream = dream.clone();
            let (_, vcx) = cx.add_window_view(move |window, app| {
                let prefs = crate::config::ChamberPrefs::default();
                crate::app::Chamber::apply_theme_and_typography(app, &prefs);
                let view = app.new(|_| EvalLayoutHarness {
                    width,
                    report,
                    dream,
                });
                Root::new(view, window, app)
            });
            vcx.run_until_parked();
            vcx.update(|window, app| {
                let _ = window.draw(app);
            });
            vcx.run_until_parked();

            let container = vcx
                .debug_bounds("eval-harness-root")
                .expect("eval-harness-root bounds");
            let grid = vcx
                .debug_bounds("swarm-eval-kpi-grid")
                .expect("swarm-eval-kpi-grid bounds");
            let rel_box = vcx
                .debug_bounds("swarm-eval-reliability-box")
                .expect("swarm-eval-reliability-box bounds");
            let dream_box = vcx
                .debug_bounds("swarm-eval-dream-box")
                .expect("swarm-eval-dream-box bounds");

            assert!(
                grid.right() <= container.right() && grid.left() >= container.left(),
                "width={width}: grid {grid:?} overflowed container {container:?}"
            );
            assert!(
                rel_box.right() <= container.right() && rel_box.left() >= container.left(),
                "width={width}: reliability_box {rel_box:?} overflowed container {container:?}"
            );
            assert!(
                dream_box.right() <= container.right() && dream_box.left() >= container.left(),
                "width={width}: dream_box {dream_box:?} overflowed container {container:?}"
            );

            let mut kpi_tile_heights: Vec<(&str, f32)> = Vec::new();
            for (tile_sel, val_sel, badge_sel, label_sel) in [
                (
                    "stat-tile-Double-Wakes",
                    "stat-tile-value-Double-Wakes",
                    None,
                    "stat-tile-label-Double-Wakes",
                ),
                (
                    "stat-tile-Skill Misfires",
                    "stat-tile-value-Skill Misfires",
                    Some("stat-tile-badge-Skill Misfires"),
                    "stat-tile-label-Skill Misfires",
                ),
                (
                    "stat-tile-Gate Pass Rate",
                    "stat-tile-value-Gate Pass Rate",
                    Some("stat-tile-badge-Gate Pass Rate"),
                    "stat-tile-label-Gate Pass Rate",
                ),
                (
                    "stat-tile-Eval Cache Hit",
                    "stat-tile-value-Eval Cache Hit",
                    None,
                    "stat-tile-label-Eval Cache Hit",
                ),
                (
                    "stat-tile-Turn p50",
                    "stat-tile-value-Turn p50",
                    Some("stat-tile-badge-Turn p50"),
                    "stat-tile-label-Turn p50",
                ),
                (
                    "stat-tile-Gate p50",
                    "stat-tile-value-Gate p50",
                    Some("stat-tile-badge-Gate p50"),
                    "stat-tile-label-Gate p50",
                ),
                (
                    "stat-tile-Reliability",
                    "stat-tile-value-Reliability",
                    Some("stat-tile-badge-Reliability"),
                    "stat-tile-label-Reliability",
                ),
                (
                    "stat-tile-Turns",
                    "stat-tile-value-Turns",
                    None,
                    "stat-tile-label-Turns",
                ),
                (
                    "stat-tile-Cost",
                    "stat-tile-value-Cost",
                    Some("stat-tile-badge-Cost"),
                    "stat-tile-label-Cost",
                ),
            ] {
                let tile = vcx.debug_bounds(tile_sel).unwrap_or_else(|| panic!("missing {tile_sel}"));
                let val = vcx.debug_bounds(val_sel).unwrap_or_else(|| panic!("missing {val_sel}"));
                let label = vcx.debug_bounds(label_sel).unwrap_or_else(|| panic!("missing {label_sel}"));
                kpi_tile_heights.push((tile_sel, f32::from(tile.size.height)));

                assert!(
                    tile.right() <= container.right() && tile.left() >= container.left(),
                    "width={width}: {tile_sel} {tile:?} overflowed container {container:?}"
                );
                assert!(
                    val.right() <= tile.right() && val.left() >= tile.left(),
                    "width={width}: {val_sel} {val:?} overflowed tile {tile:?}"
                );
                assert!(
                    label.right() <= tile.right() && label.left() >= tile.left(),
                    "width={width}: {label_sel} {label:?} overflowed tile {tile:?}"
                );
                if let Some(bsel) = badge_sel {
                    let badge = vcx.debug_bounds(bsel).unwrap_or_else(|| panic!("missing {bsel}"));
                    assert!(
                        badge.right() <= tile.right() && badge.left() >= tile.left(),
                        "width={width}: {bsel} {badge:?} overflowed tile {tile:?}"
                    );
                    assert!(
                        badge.top() >= val.bottom(),
                        "width={width}: {bsel} {badge:?} must sit below value {val:?}"
                    );
                    assert!(
                        label.top() >= badge.bottom(),
                        "width={width}: {label_sel} {label:?} must sit below badge {badge:?}"
                    );
                } else {
                    assert!(
                        label.top() >= val.bottom(),
                        "width={width}: {label_sel} {label:?} must sit below value {val:?}"
                    );
                }
            }

            let expected_h = kpi_tile_heights[0].1;
            for (tile_sel, h) in &kpi_tile_heights {
                assert!(
                    (*h - expected_h).abs() <= 0.5,
                    "width={width}: {tile_sel} height {h} != expected {expected_h}; all={kpi_tile_heights:?}"
                );
            }

            let pq0 = vcx
                .debug_bounds("swarm-eval-per-quark-row-0")
                .expect("swarm-eval-per-quark-row-0 bounds");
            let pq1 = vcx
                .debug_bounds("swarm-eval-per-quark-row-1")
                .expect("swarm-eval-per-quark-row-1 bounds");
            assert!(
                pq0.right() <= container.right() && pq0.left() >= container.left(),
                "width={width}: per-quark row 0 {pq0:?} overflowed container {container:?}"
            );
            assert!(
                pq1.right() <= container.right() && pq1.left() >= container.left(),
                "width={width}: per-quark row 1 {pq1:?} overflowed container {container:?}"
            );
            if width >= 760.0 {
                assert!(
                    (f32::from(pq0.size.height) - f32::from(pq1.size.height)).abs() <= 0.5,
                    "width={width}: per-quark rows should match height (clean={:?} vs err_badge={:?})",
                    pq0.size.height,
                    pq1.size.height
                );
            }
        }
    }
}
