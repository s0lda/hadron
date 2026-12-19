//! Interactive, display-only Swarm Execution Timeline (Parallel Swimlane Gantt)
//! rendered inside `Mission > Timeline`.
//!
//! Reads strictly from in-memory `Chamber` fields (`self.events`, `self.view.messages`,
//! `self.last_gate_activities`) — zero disk I/O, zero subprocesses, zero static state.

use super::*;
use crate::model::timeline::{
    project_swarm_timeline, GateRunOutcome, SwarmTimeline, TimelineGateSpan, TimelineSelection,
    TimelineSpan, TimelineSpanStatus, TimelineViewport, TimelineZoom,
};

/// Theme-tokenized semantic color for a turn span status.
pub(crate) fn status_accent(status: TimelineSpanStatus) -> gpui::Rgba {
    match status {
        TimelineSpanStatus::Running => theme::accent(),
        TimelineSpanStatus::Completed => theme::success(),
        TimelineSpanStatus::Blocked => theme::warning(),
        TimelineSpanStatus::Error => theme::error(),
    }
}

/// Theme-tokenized semantic color for a merge-gate outcome.
pub(crate) fn gate_outcome_color(outcome: GateRunOutcome) -> gpui::Rgba {
    match outcome {
        GateRunOutcome::Passed => theme::success(),
        GateRunOutcome::Failed => theme::error(),
        GateRunOutcome::Running => theme::info(),
    }
}

/// Compact human-readable duration (`<1s` -> `0.4s`, otherwise delegates to `chat::format_duration`).
pub(crate) fn format_span_duration(secs: f64) -> String {
    if !secs.is_finite() || secs <= 0.0 {
        return "0s".to_string();
    }
    if secs < 1.0 {
        return format!("{secs:.1}s");
    }
    chat::format_duration(secs.round() as i64)
}

impl Chamber {
    /// Jump from a selected timeline span or merge-gate run directly to its
    /// underlying message in Chat (or Event Log for non-chat status/assign rows).
    pub(super) fn jump_to_timeline_message(&mut self, msg_ix: usize, cx: &mut Context<Self>) {
        let Some(row) = self.view.messages.get(msg_ix) else {
            return;
        };
        if row.is_chat() {
            self.chat_tab = ChatTab::Chat;
            if self
                .list_caches
                .chat_ixs()
                .iter()
                .position(|&ix| ix == msg_ix)
                .is_none()
                && self.list_caches.has_chat_filter()
            {
                self.list_caches.set_chat_filter("", &self.view.messages);
                self.list_caches
                    .set_chat_role(crate::model::ChatRoleFilter::All, &self.view.messages);
            }
            if let Some(pos) = self
                .list_caches
                .chat_ixs()
                .iter()
                .position(|&ix| ix == msg_ix)
            {
                self.list_caches.chat_state().scroll_to_reveal_item(pos);
            }
        } else {
            self.chat_tab = ChatTab::Log;
            if self
                .list_caches
                .log_ixs()
                .iter()
                .position(|&ix| ix == msg_ix)
                .is_none()
                && self.list_caches.has_log_filter()
            {
                self.list_caches.set_log_filter(
                    String::new(),
                    crate::model::LogKindFilter::All,
                    &self.view.messages,
                );
            }
            if let Some(pos) = self
                .list_caches
                .log_ixs()
                .iter()
                .position(|&ix| ix == msg_ix)
            {
                self.list_caches.log_state().scroll_to_reveal_item(pos);
            }
        }
        cx.notify();
    }

    /// Render the `Mission > Timeline` horizontal swimlane Gantt view.
    pub(super) fn render_swarm_timeline(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let now = chrono::Utc::now();
        let timeline = project_swarm_timeline(
            &self.events,
            &self.view.messages,
            &self.last_gate_activities,
            now,
        );
        let zoom = self.timeline_zoom;

        let header = self.timeline_toolbar(&timeline, zoom, cx);
        let kpi_strip = self.timeline_kpi_strip(&timeline);

        if timeline.is_empty() {
            return v_flex()
                .id("swarm-timeline-root")
                .flex_1()
                .min_h_0()
                .w_full()
                .px_3()
                .pb_3()
                .gap_2()
                .child(header)
                .child(kpi_strip)
                .child(
                    v_flex()
                        .flex_1()
                        .items_center()
                        .justify_center()
                        .gap_1p5()
                        .rounded_lg()
                        .bg(theme::bg_surface())
                        .border_1()
                        .border_color(theme::border())
                        .p_4()
                        .child(
                            div()
                                .text_sm()
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .text_color(theme::text())
                                .child("No execution spans in this session yet"),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(theme::text_muted())
                                .child(
                                    "Dispatch quarks to visualize parallel waves, turn durations, and merge-gate runs.",
                                ),
                        ),
                )
                .into_any_element();
        }

        let viewport = timeline
            .viewport(zoom, now)
            .unwrap_or(TimelineViewport { start: now, end: now });
        let axis_row = self.timeline_axis_row(&viewport);

        let mut lanes_col = v_flex().w_full().gap_1p5().pr_2();
        for (lane_ix, lane) in timeline.lanes.iter().enumerate() {
            lanes_col = lanes_col.child(self.timeline_quark_lane(
                lane_ix,
                &lane.quark,
                lane.total_turns,
                lane.active_turns,
                &lane.spans,
                &viewport,
                cx,
            ));
        }

        if !timeline.gate_spans.is_empty() {
            lanes_col = lanes_col.child(self.timeline_gate_lane(&timeline.gate_spans, &viewport, cx));
        }

        let scroll_area = div()
            .relative()
            .flex_1()
            .min_h_0()
            .w_full()
            .max_h(px(420.0))
            .rounded_lg()
            .bg(theme::bg_surface())
            .border_1()
            .border_color(theme::border())
            .p_2()
            .child(
                div()
                    .id("swarm-timeline-scroll")
                    .size_full()
                    .overflow_y_scroll()
                    .track_scroll(&self.timeline_scroll)
                    .child(
                        v_flex()
                            .w_full()
                            .gap_1p5()
                            .child(axis_row)
                            .child(lanes_col),
                    ),
            )
            .child(
                div().absolute().top_0().bottom_0().right_0().child(
                    Scrollbar::vertical(&self.timeline_scroll).mode(ScrollbarMode::Always),
                ),
            );

        let inspector = self.timeline_inspector_card(&timeline, cx);

        v_flex()
            .id("swarm-timeline-root")
            .flex_1()
            .min_h_0()
            .w_full()
            .px_3()
            .pb_3()
            .gap_2()
            .child(header)
            .child(kpi_strip)
            .child(scroll_area)
            .when_some(inspector, |this, card| this.child(card))
            .into_any_element()
    }

    fn timeline_toolbar(
        &self,
        timeline: &SwarmTimeline,
        zoom: TimelineZoom,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let zoom_bar = widgets::capsule_tab_bar("timeline-zoom-bar").children(
            TimelineZoom::ALL.into_iter().enumerate().map(|(ix, preset)| {
                let selected = preset == zoom;
                widgets::capsule_tab_pill(("timeline-zoom-pill", ix), selected)
                    .child(preset.label())
                    .on_click(cx.listener(move |this, _, _window, cx| {
                        this.timeline_zoom = preset;
                        cx.notify();
                    }))
            }),
        );

        let live_badge = (timeline.running_turns > 0 || timeline.gate_running > 0).then(|| {
            h_flex()
                .gap_1()
                .items_center()
                .px_2()
                .py_0p5()
                .rounded_full()
                .bg(theme::bg_elevated())
                .border_1()
                .border_color(theme::halo_active())
                .child(div().size(px(6.0)).rounded_full().bg(theme::halo_active()))
                .child(
                    div()
                        .text_xs()
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(theme::text())
                        .child(format!("{} live", timeline.running_turns + timeline.gate_running)),
                )
        });

        h_flex()
            .flex_none()
            .w_full()
            .items_center()
            .justify_between()
            .gap_2()
            .flex_wrap()
            .child(
                h_flex()
                    .items_center()
                    .gap_2()
                    .min_w_0()
                    .child(
                        div()
                            .text_xs()
                            .font_weight(gpui::FontWeight::BOLD)
                            .text_color(theme::text())
                            .child("Swarm Execution Swimlanes"),
                    )
                    .when_some(live_badge, |row, badge| row.child(badge)),
            )
            .child(zoom_bar)
    }

    fn timeline_kpi_strip(&self, timeline: &SwarmTimeline) -> impl IntoElement {
        let overlap_pct = (timeline.parallel_overlap_ratio * 100.0).round() as u32;
        let avg_dur = timeline
            .avg_turn_duration_secs
            .map(format_span_duration)
            .unwrap_or_else(|| "—".to_string());
        let gate_rate = match timeline.gate_pass_rate_pct() {
            Some(pct) => format!(
                "{pct:.0}% ({}/{})",
                timeline.gate_passed,
                timeline.gate_passed + timeline.gate_failed
            ),
            None if timeline.gate_running > 0 => format!("{} running", timeline.gate_running),
            None => "—".to_string(),
        };

        let kpi = |label: &'static str, value: String, tone: gpui::Rgba| {
            v_flex()
                .flex_1()
                .min_w(px(88.0))
                .px_2p5()
                .py_1p5()
                .rounded_md()
                .bg(theme::bg_surface())
                .border_1()
                .border_color(theme::border())
                .gap_0p5()
                .child(
                    div()
                        .text_xs()
                        .text_color(theme::text_muted())
                        .child(label),
                )
                .child(
                    div()
                        .text_xs()
                        .font_weight(gpui::FontWeight::BOLD)
                        .text_color(tone)
                        .child(value),
                )
        };

        let gate_tone = if timeline.gate_failed > 0 {
            theme::warning()
        } else if timeline.gate_passed > 0 {
            theme::success()
        } else {
            theme::text()
        };

        h_flex()
            .flex_none()
            .w_full()
            .gap_1p5()
            .flex_wrap()
            .child(kpi("Turns", timeline.total_turns.to_string(), theme::text()))
            .child(kpi(
                "Peak Parallel",
                format!("{}× ({overlap_pct}%)", timeline.peak_concurrency),
                if timeline.peak_concurrency >= 2 {
                    theme::accent()
                } else {
                    theme::text()
                },
            ))
            .child(kpi("Avg Turn", avg_dur, theme::text()))
            .child(kpi("Gate Pass", gate_rate, gate_tone))
    }

    fn timeline_axis_row(&self, viewport: &TimelineViewport) -> impl IntoElement {
        let ticks = viewport.tick_labels(4, &chrono::Local);
        h_flex()
            .w_full()
            .items_center()
            .gap_2()
            .pb_1()
            .border_b_1()
            .border_color(theme::border())
            .child(
                div()
                    .w(px(110.0))
                    .flex_shrink_0()
                    .text_xs()
                    .text_color(theme::text_muted())
                    .child("Lane"),
            )
            .child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .justify_between()
                    .children(ticks.into_iter().map(|(_, label)| {
                        div()
                            .text_xs()
                            .text_color(theme::text_muted())
                            .child(label)
                    })),
            )
    }

    #[allow(clippy::too_many_arguments)]
    fn timeline_quark_lane(
        &self,
        lane_ix: usize,
        quark: &str,
        total_turns: usize,
        active_turns: usize,
        spans: &[TimelineSpan],
        viewport: &TimelineViewport,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let ident = self.resolve_identity(quark);
        let quark_color: gpui::Rgba = ident.color.into();
        let is_dark = theme::is_dark();

        let mut track = div()
            .relative()
            .flex_1()
            .min_w_0()
            .h(px(28.0))
            .rounded_md()
            .bg(theme::bg_surface_raised())
            .border_1()
            .border_color(theme::border())
            .overflow_hidden();

        for span in spans {
            let Some((left, width)) = viewport.bar_fraction(span.start, span.end) else {
                continue;
            };
            let is_selected = self.timeline_selected == Some(TimelineSelection::Turn(span.id));
            let base_fill = match span.status {
                TimelineSpanStatus::Error => theme::error(),
                TimelineSpanStatus::Blocked => theme::warning(),
                TimelineSpanStatus::Running | TimelineSpanStatus::Completed => quark_color,
            };
            let fill_alpha = if is_selected {
                if is_dark { 0.92 } else { 0.88 }
            } else if span.status == TimelineSpanStatus::Running {
                if is_dark { 0.80 } else { 0.76 }
            } else if is_dark {
                0.68
            } else {
                0.62
            };
            let border_col = if is_selected {
                theme::text()
            } else if span.status == TimelineSpanStatus::Running {
                theme::accent()
            } else {
                base_fill
            };

            let gate_dot = span.gate.as_ref().map(|g| {
                div()
                    .size(px(6.0))
                    .flex_shrink_0()
                    .rounded_full()
                    .bg(gate_outcome_color(g.outcome))
            });
            let show_label = width >= 0.09;
            let bar_label = format_span_duration(span.duration_secs());
            let span_id = span.id;

            track = track.child(
                div()
                    .id(("timeline-turn-bar", span_id))
                    .absolute()
                    .top(px(3.0))
                    .bottom(px(3.0))
                    .left(gpui::relative(left))
                    .w(gpui::relative(width))
                    .rounded_sm()
                    .bg(base_fill.opacity(fill_alpha))
                    .border_1()
                    .border_color(border_col)
                    .cursor_pointer()
                    .overflow_hidden()
                    .px_1()
                    .flex()
                    .items_center()
                    .gap_1()
                    .hover(|s| s.opacity(0.95))
                    .when_some(gate_dot, |bar, dot| bar.child(dot))
                    .when(show_label, |bar| {
                        bar.child(
                            div()
                                .text_xs()
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .text_color(theme::field_base())
                                .whitespace_nowrap()
                                .child(bar_label),
                        )
                    })
                    .on_click(cx.listener(move |this, _, _window, cx| {
                        this.timeline_selected = Some(TimelineSelection::Turn(span_id));
                        cx.notify();
                    })),
            );
        }

        let subtitle = if active_turns > 0 {
            format!("{total_turns}t · {active_turns} live")
        } else {
            format!("{total_turns}t")
        };

        h_flex()
            .id(("timeline-lane-row", lane_ix))
            .w_full()
            .items_center()
            .gap_2()
            .child(
                h_flex()
                    .w(px(110.0))
                    .flex_shrink_0()
                    .items_center()
                    .gap_1p5()
                    .min_w_0()
                    .overflow_hidden()
                    .child(
                        div()
                            .size(px(8.0))
                            .flex_shrink_0()
                            .rounded_full()
                            .bg(quark_color),
                    )
                    .child(
                        v_flex()
                            .min_w_0()
                            .overflow_hidden()
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(theme::text())
                                    .whitespace_nowrap()
                                    .child(ident.name),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(theme::text_muted())
                                    .whitespace_nowrap()
                                    .child(subtitle),
                            ),
                    ),
            )
            .child(track)
    }

    fn timeline_gate_lane(
        &self,
        gate_spans: &[TimelineGateSpan],
        viewport: &TimelineViewport,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let mut track = div()
            .relative()
            .flex_1()
            .min_w_0()
            .h(px(24.0))
            .rounded_md()
            .bg(theme::bg_surface_raised())
            .border_1()
            .border_color(theme::border())
            .overflow_hidden();

        for gate in gate_spans {
            let Some((left, width)) = viewport.bar_fraction(gate.start, gate.end) else {
                continue;
            };
            let is_selected = self.timeline_selected == Some(TimelineSelection::Gate(gate.id));
            let col = gate_outcome_color(gate.outcome);
            let gate_id = gate.id;

            track = track.child(
                div()
                    .id(("timeline-gate-bar", gate_id))
                    .absolute()
                    .top(px(3.0))
                    .bottom(px(3.0))
                    .left(gpui::relative(left))
                    .w(gpui::relative(width))
                    .rounded_sm()
                    .bg(col.opacity(if is_selected { 0.92 } else { 0.72 }))
                    .border_1()
                    .border_color(if is_selected { theme::text() } else { col })
                    .cursor_pointer()
                    .hover(|s| s.opacity(0.95))
                    .on_click(cx.listener(move |this, _, _window, cx| {
                        this.timeline_selected = Some(TimelineSelection::Gate(gate_id));
                        cx.notify();
                    })),
            );
        }

        h_flex()
            .id("timeline-gate-lane-row")
            .w_full()
            .items_center()
            .gap_2()
            .pt_1()
            .border_t_1()
            .border_color(theme::border())
            .child(
                h_flex()
                    .w(px(110.0))
                    .flex_shrink_0()
                    .items_center()
                    .gap_1p5()
                    .child(
                        div()
                            .size(px(8.0))
                            .flex_shrink_0()
                            .rounded_full()
                            .bg(theme::info()),
                    )
                    .child(
                        div()
                            .text_xs()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(theme::text_secondary())
                            .child(format!("Merge Gate ({})", gate_spans.len())),
                    ),
            )
            .child(track)
    }

    fn timeline_inspector_card(
        &self,
        timeline: &SwarmTimeline,
        cx: &mut Context<Self>,
    ) -> Option<gpui::AnyElement> {
        let selection = self.timeline_selected?;
        match selection {
            TimelineSelection::Turn(id) => {
                let span = timeline.turn_by_id(id)?;
                let ident = self.resolve_identity(&span.quark);
                let start_str = span.start.with_timezone(&chrono::Local).format("%H:%M:%S");
                let end_str = if span.status == TimelineSpanStatus::Running {
                    "now".to_string()
                } else {
                    span.end
                        .with_timezone(&chrono::Local)
                        .format("%H:%M:%S")
                        .to_string()
                };
                let status_col = status_accent(span.status);
                let msg_ix = span.message_ix;

                let mut meta = h_flex()
                    .gap_2()
                    .items_center()
                    .flex_wrap()
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme::text_muted())
                            .child(format!(
                                "{start_str} → {end_str} ({})",
                                format_span_duration(span.duration_secs())
                            )),
                    );

                if let Some(tokens) = span.fresh_tokens {
                    meta = meta.child(
                        div()
                            .text_xs()
                            .text_color(theme::text_muted())
                            .child(format!("· {} fresh tok", format_num(tokens))),
                    );
                }

                if let Some(gate) = &span.gate {
                    let dur = gate
                        .duration_secs
                        .map(|s| format!(" ({})", format_span_duration(s)))
                        .unwrap_or_default();
                    let head = gate
                        .head
                        .as_deref()
                        .map(|h| format!(" @{h}"))
                        .unwrap_or_default();
                    meta = meta.child(
                        div()
                            .px_1p5()
                            .py_0p5()
                            .rounded_sm()
                            .bg(gate_outcome_color(gate.outcome).opacity(0.18))
                            .text_xs()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(gate_outcome_color(gate.outcome))
                            .child(format!("gate: {}{head}{dur}", gate.label)),
                    );
                }

                Some(
                    widgets::session_card()
                        .id("timeline-inspector-card")
                        .flex_none()
                        .w_full()
                        .gap_1p5()
                        .child(
                            h_flex()
                                .w_full()
                                .items_center()
                                .justify_between()
                                .gap_2()
                                .child(
                                    h_flex()
                                        .items_center()
                                        .gap_1p5()
                                        .min_w_0()
                                        .child(
                                            div()
                                                .size(px(8.0))
                                                .rounded_full()
                                                .bg(ident.color),
                                        )
                                        .child(
                                            div()
                                                .text_xs()
                                                .font_weight(gpui::FontWeight::BOLD)
                                                .text_color(theme::text())
                                                .child(ident.name),
                                        )
                                        .child(
                                            div()
                                                .px_1p5()
                                                .py_0p5()
                                                .rounded_sm()
                                                .bg(status_col.opacity(0.18))
                                                .text_xs()
                                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                                .text_color(status_col)
                                                .child(span.status.label()),
                                        ),
                                )
                                .child(
                                    h_flex()
                                        .items_center()
                                        .gap_1()
                                        .when_some(msg_ix, |row, ix| {
                                            row.child(
                                                widgets::chip_button("timeline-jump-msg")
                                                    .child("Jump to Message")
                                                    .on_click(cx.listener(
                                                        move |this, _, _window, cx| {
                                                            this.jump_to_timeline_message(ix, cx);
                                                        },
                                                    )),
                                            )
                                        })
                                        .child(
                                            widgets::chip_button("timeline-close-inspector")
                                                .child("×")
                                                .on_click(cx.listener(|this, _, _window, cx| {
                                                    this.timeline_selected = None;
                                                    cx.notify();
                                                })),
                                        ),
                                ),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(theme::text_secondary())
                                .child(span.title.clone()),
                        )
                        .child(meta)
                        .into_any_element(),
                )
            }
            TimelineSelection::Gate(id) => {
                let gate = timeline.gate_by_id(id)?;
                let ident = self.resolve_identity(&gate.quark);
                let col = gate_outcome_color(gate.outcome);
                let start_str = gate.start.with_timezone(&chrono::Local).format("%H:%M:%S");
                let end_str = if gate.outcome == GateRunOutcome::Running {
                    "now".to_string()
                } else {
                    gate.end
                        .with_timezone(&chrono::Local)
                        .format("%H:%M:%S")
                        .to_string()
                };
                let msg_ix = gate.message_ix;
                let head_info = gate
                    .head
                    .as_deref()
                    .map(|h| format!(" · head `{h}`"))
                    .unwrap_or_default();
                let files_info = if gate.files_changed > 0 {
                    format!(" · {} file(s)", gate.files_changed)
                } else {
                    String::new()
                };

                Some(
                    widgets::session_card()
                        .id("timeline-inspector-card")
                        .flex_none()
                        .w_full()
                        .gap_1p5()
                        .child(
                            h_flex()
                                .w_full()
                                .items_center()
                                .justify_between()
                                .gap_2()
                                .child(
                                    h_flex()
                                        .items_center()
                                        .gap_1p5()
                                        .child(
                                            div()
                                                .px_1p5()
                                                .py_0p5()
                                                .rounded_sm()
                                                .bg(col.opacity(0.18))
                                                .text_xs()
                                                .font_weight(gpui::FontWeight::BOLD)
                                                .text_color(col)
                                                .child(gate.outcome.label()),
                                        )
                                        .child(
                                            div()
                                                .text_xs()
                                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                                .text_color(theme::text())
                                                .child(ident.name),
                                        ),
                                )
                                .child(
                                    h_flex()
                                        .items_center()
                                        .gap_1()
                                        .when_some(msg_ix, |row, ix| {
                                            row.child(
                                                widgets::chip_button("timeline-jump-gate-msg")
                                                    .child("Jump to Message")
                                                    .on_click(cx.listener(
                                                        move |this, _, _window, cx| {
                                                            this.jump_to_timeline_message(ix, cx);
                                                        },
                                                    )),
                                            )
                                        })
                                        .child(
                                            widgets::chip_button("timeline-close-inspector")
                                                .child("×")
                                                .on_click(cx.listener(|this, _, _window, cx| {
                                                    this.timeline_selected = None;
                                                    cx.notify();
                                                })),
                                        ),
                                ),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(theme::text_secondary())
                                .child(format!(
                                    "{start_str} → {end_str} ({}) · {}{head_info}{files_info}",
                                    format_span_duration(gate.duration_secs()),
                                    gate.label
                                )),
                        )
                        .into_any_element(),
                )
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timeline_semantic_colors_adapt_to_light_and_dark_themes() {
        let _guard = theme::lock_obsidian_theme();
        let dark = (
            status_accent(TimelineSpanStatus::Running),
            status_accent(TimelineSpanStatus::Completed),
            status_accent(TimelineSpanStatus::Blocked),
            status_accent(TimelineSpanStatus::Error),
            gate_outcome_color(GateRunOutcome::Running),
        );

        theme::set_active_preset(crate::config::ThemePreset::Daylight);
        let light = (
            status_accent(TimelineSpanStatus::Running),
            status_accent(TimelineSpanStatus::Completed),
            status_accent(TimelineSpanStatus::Blocked),
            status_accent(TimelineSpanStatus::Error),
            gate_outcome_color(GateRunOutcome::Running),
        );

        assert_ne!(
            dark, light,
            "timeline status & gate colors must resolve through active theme polarity tokens"
        );
    }

    #[test]
    fn format_span_duration_handles_subsecond_zero_and_long_runs() {
        assert_eq!(format_span_duration(0.0), "0s");
        assert_eq!(format_span_duration(-5.0), "0s");
        assert_eq!(format_span_duration(0.42), "0.4s");
        assert_eq!(format_span_duration(75.0), "1m 15s");
    }

    #[test]
    fn timeline_renderer_is_display_only_with_zero_disk_or_subprocess_calls() {
        let prod = widgets::prod_code_only(include_str!("timeline.rs"));
        for banned in ["std::fs", "Command::new", "git_command", "read_workspace_file"] {
            assert!(
                !prod.contains(banned),
                "render/timeline.rs must remain display-only; found banned token `{banned}`"
            );
        }
    }
}
