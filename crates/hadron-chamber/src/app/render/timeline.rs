//! Interactive, display-only Swarm Execution Timeline (Parallel Swimlane Gantt,
//! Chronological Handoff Tasks Feed, and Time-Travel Scrubber) rendered inside
//! `Mission > Timeline`.
//!
//! Reads strictly from in-memory `Chamber` fields (`self.events`, `self.view.messages`,
//! `self.last_gate_activities`, `self.cached_active_plan_content`,
//! `self.cached_research_titles`) — zero disk I/O, zero subprocesses, zero static state.

use super::*;
use crate::model::timeline::{
    compute_list_window, project_swarm_timeline, GateRunOutcome, SwarmTimeline, TimelineGateSpan,
    TimelineSelection, TimelineSpan, TimelineSpanStatus, TimelineStatusFilter, TimelineViewMode,
    TimelineViewport, TimelineZoom, TIMELINE_LIST_WINDOW_SIZE,
};
use gpui_component::ActiveTheme;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};

/// Fixed width of the left swimlane label column (shared by axis row, quark lanes, and gate lane).
const LANE_LABEL_WIDTH_PX: f32 = 140.0;

/// Uniform height (px) for action buttons in the Timeline inspector header
/// (`Jump to Message`, `Fork Here`, and the square `×` close button) so the
/// icon-only close chip matches its text-labeled siblings while leaving the
/// compact `<`, `>`, `+`, `-` time-filter buttons untouched.
pub(crate) const TIMELINE_INSPECTOR_ACTION_H: f32 = 22.0;

/// Content-fitted height bounds for the upper Timeline pane while `timeline-inspector-card` is open.
const TIMELINE_SWIMLANES_MIN_H: f32 = 140.0;
const TIMELINE_SWIMLANES_MAX_H: f32 = 340.0;
const TIMELINE_TASKS_MIN_H: f32 = 140.0;
const TIMELINE_TASKS_MAX_H: f32 = 320.0;

/// Compute the compact upper-pane max height (px) when `timeline-inspector-card` is open so
/// small sessions never waste blank vertical space inside Swimlanes/Tasks while larger sessions
/// stay scrollable and leave the remaining bottom space for the flexing inspector description.
pub(crate) fn timeline_body_max_h(
    view_mode: TimelineViewMode,
    lane_count: usize,
    has_gates: bool,
    visible_task_rows: usize,
) -> f32 {
    match view_mode {
        TimelineViewMode::Swimlanes => {
            let axis_h = 30.0;
            let lanes_h = (lane_count as f32) * 50.0;
            let gate_h = if has_gates { 44.0 } else { 0.0 };
            let chrome_h = 26.0;
            (chrome_h + axis_h + lanes_h + gate_h)
                .clamp(TIMELINE_SWIMLANES_MIN_H, TIMELINE_SWIMLANES_MAX_H)
        }
        TimelineViewMode::Tasks => {
            let rows_h = (visible_task_rows as f32) * 68.0;
            let chrome_h = 26.0;
            (chrome_h + rows_h).clamp(TIMELINE_TASKS_MIN_H, TIMELINE_TASKS_MAX_H)
        }
    }
}

pub(crate) fn compute_timeline_cache_key(
    events: &[hadron_lattice::Event],
    messages_len: usize,
    gate_activities: &[hadron_lattice::live::Activity],
    active_plan_content: Option<&(String, String)>,
    research_titles: &std::collections::HashMap<String, Option<String>>,
) -> TimelineCacheKey {
    let mut gate_hasher = DefaultHasher::new();
    gate_activities.len().hash(&mut gate_hasher);
    for act in gate_activities {
        act.quark.as_str().hash(&mut gate_hasher);
        act.started
            .map(|t| t.timestamp_millis())
            .hash(&mut gate_hasher);
        act.at.timestamp_millis().hash(&mut gate_hasher);
        act.detail.hash(&mut gate_hasher);
    }

    let mut plan_hasher = DefaultHasher::new();
    if let Some((path, content)) = active_plan_content {
        1u8.hash(&mut plan_hasher);
        path.hash(&mut plan_hasher);
        content.len().hash(&mut plan_hasher);
        content.hash(&mut plan_hasher);
    } else {
        0u8.hash(&mut plan_hasher);
    }

    // Order-independent XOR fold so HashMap iteration order never causes spurious cache misses.
    let mut research_xor = 0u64;
    for (k, v) in research_titles {
        let mut h = DefaultHasher::new();
        k.hash(&mut h);
        v.hash(&mut h);
        research_xor ^= h.finish();
    }

    TimelineCacheKey {
        events_len: events.len(),
        last_event_id: events.last().map(|e| e.id),
        messages_len,
        gate_activities_hash: gate_hasher.finish(),
        active_plan_hash: plan_hasher.finish(),
        research_titles_len: research_titles.len(),
        research_titles_hash: research_xor,
    }
}

/// Advance live running turn & gate end timestamps on a cached `SwarmTimeline` without
/// re-projecting history or re-parsing plan Markdown.
pub(crate) fn refresh_live_end_timestamps(
    timeline: &mut SwarmTimeline,
    now: chrono::DateTime<chrono::Utc>,
) {
    if timeline.running_turns == 0 && timeline.gate_running == 0 {
        return;
    }

    let mut terminal_count = 0usize;
    let mut all_dur_sum = 0.0f64;
    let mut total_turns = 0usize;

    for lane in &mut timeline.lanes {
        let mut lane_dur = 0.0f64;
        for span in &mut lane.spans {
            if span.status == TimelineSpanStatus::Running {
                span.end = now.max(span.start);
            } else {
                terminal_count += 1;
            }
            let d = span.duration_secs();
            lane_dur += d;
            all_dur_sum += d;
            total_turns += 1;
        }
        if lane.active_turns > 0 {
            lane.total_duration_secs = lane_dur;
        }
    }

    for gate in &mut timeline.gate_spans {
        if gate.outcome == GateRunOutcome::Running {
            gate.end = now.max(gate.start);
        }
    }

    if terminal_count == 0 && total_turns > 0 {
        timeline.avg_turn_duration_secs = Some(all_dur_sum / total_turns as f64);
    }

    timeline.session_end = Some(timeline.session_end.map_or(now, |end| end.max(now)));
}

/// Fixed number of clickable activity buckets rendered in the full-session minimap track
/// so minimap cost stays O(1) regardless of session length.
pub(crate) const MINIMAP_SEGMENTS: usize = 16;

/// Composite a translucent semantic bar fill over its track background so contrast
/// resolution matches the rendered pixel color across dark and `Daylight Paper` themes.
pub(crate) fn blend_rgba(fg: gpui::Rgba, bg: gpui::Rgba, alpha: f32) -> gpui::Rgba {
    let a = alpha.clamp(0.0, 1.0);
    let inv = 1.0 - a;
    gpui::Rgba {
        r: fg.r * a + bg.r * inv,
        g: fg.g * a + bg.g * inv,
        b: fg.b * a + bg.b * inv,
        a: 1.0,
    }
}

/// Format a human-readable handoff route such as `@Agy → @Antigravity ↪ @Agy`
/// or `@human → @Agy`.
pub(crate) fn format_handoff_route(
    from_name: &str,
    quark_name: &str,
    reply_to_name: Option<&str>,
) -> String {
    let fmt = |name: &str| {
        if name.starts_with('@') {
            name.to_string()
        } else {
            format!("@{name}")
        }
    };
    match reply_to_name.filter(|r| !r.is_empty()) {
        Some(reply) => format!("{} → {} ↪ {}", fmt(from_name), fmt(quark_name), fmt(reply)),
        None => format!("{} → {}", fmt(from_name), fmt(quark_name)),
    }
}

/// Compact per-lane metadata subtitle (e.g., `3t · 4m 12s · 84.2k tok`).
pub(crate) fn format_lane_subtitle(
    total_turns: usize,
    active_turns: usize,
    total_duration_secs: f64,
    total_fresh_tokens: u64,
) -> String {
    let turns = if active_turns > 0 {
        format!("{total_turns}t ({active_turns} live)")
    } else {
        format!("{total_turns}t")
    };
    let dur = format_span_duration(total_duration_secs);
    if total_fresh_tokens > 0 {
        format!("{turns} · {dur} · {} tok", format_num(total_fresh_tokens))
    } else {
        format!("{turns} · {dur}")
    }
}

/// Choose the concise in-bar label for a turn span, surfacing a `→ Target` handoff cue
/// when the bar is wide enough and the turn replied to another quark.
pub(crate) fn turn_bar_label(
    duration_secs: f64,
    reply_to_name: Option<&str>,
    width_frac: f32,
) -> Option<String> {
    if width_frac < 0.09 {
        return None;
    }
    let dur = format_span_duration(duration_secs);
    if width_frac >= 0.16 {
        if let Some(target) = reply_to_name.filter(|t| !t.is_empty()) {
            let clean = target.trim_start_matches('@');
            return Some(format!("{dur} → {clean}"));
        }
    }
    Some(dur)
}

/// Build a rich multiline tooltip for any turn bar (including narrow sub-second slivers).
pub(crate) fn format_turn_tooltip(
    from_name: &str,
    quark_name: &str,
    reply_to_name: Option<&str>,
    span: &TimelineSpan,
) -> String {
    let mut header = format!(
        "{quark_name} · {} · {}",
        span.status.label(),
        format_span_duration(span.duration_secs())
    );
    if let Some(tok) = span.fresh_tokens {
        header.push_str(&format!(" · {} fresh tok", format_num(tok)));
    }
    let mut lines = vec![
        header,
        format!(
            "Handoff: {}",
            format_handoff_route(from_name, quark_name, reply_to_name)
        ),
    ];
    if !span.title.is_empty() {
        lines.push(span.title.clone());
    }
    if let Some(gate) = &span.gate {
        let head = gate
            .head
            .as_deref()
            .map(|h| format!(" @{h}"))
            .unwrap_or_default();
        let dur = gate
            .duration_secs
            .map(|s| format!(" ({})", format_span_duration(s)))
            .unwrap_or_default();
        lines.push(format!("{}: {}{head}{dur}", gate.outcome.label(), gate.label));
    }
    lines.join("\n")
}

/// Build a rich multiline tooltip for any merge-gate bar.
pub(crate) fn format_gate_tooltip(quark_name: &str, gate: &TimelineGateSpan) -> String {
    let header = format!(
        "{} · {quark_name} · {}",
        gate.outcome.label(),
        format_span_duration(gate.duration_secs())
    );
    let mut detail = gate.label.clone();
    if let Some(head) = gate.head.as_deref() {
        detail.push_str(&format!(" · @{head}"));
    }
    if gate.files_changed > 0 {
        detail.push_str(&format!(" · {} file(s)", gate.files_changed));
    }
    format!("{header}\n{detail}")
}

/// Choose the concise in-bar label for a merge-gate span (`width >= 0.12`).
pub(crate) fn gate_bar_label(
    quark_name: &str,
    duration_secs: f64,
    width_frac: f32,
) -> Option<String> {
    if width_frac < 0.12 {
        return None;
    }
    let dur = format_span_duration(duration_secs);
    if width_frac >= 0.24 {
        Some(format!("{quark_name} · {dur}"))
    } else {
        Some(dur)
    }
}

/// Format token telemetry for the Selected-Item Inspector, preserving `Usage`
/// (`In / Out / Cache`, omitting absent ACP spend fields rather than rendering
/// zeros), span fresh-token counts, and legacy token totals.
pub(crate) fn format_usage_telemetry(
    msg: Option<&crate::model::MessageRow>,
    fresh_tokens: Option<u64>,
) -> Option<String> {
    if let Some(m) = msg {
        if let Some(ref u) = m.usage {
            let mut parts = Vec::with_capacity(3);
            if let Some(in_tok) = u.spend.input {
                parts.push(format!("In: {}", format_num(u64::from(in_tok))));
            }
            if let Some(out_tok) = u.spend.output {
                parts.push(format!("Out: {}", format_num(u64::from(out_tok))));
            }
            if let Some(cache_tok) = u.spend.cache_read {
                parts.push(format!("Cache: {}", format_num(u64::from(cache_tok))));
            }
            if !parts.is_empty() {
                return Some(parts.join(" · "));
            }
        }
        if let Some(tok) = fresh_tokens {
            return Some(format!("{} fresh tok", format_num(tok)));
        }
        if let Some(tok) = m.legacy_used_tokens {
            return Some(format!("{} tok", format_num(u64::from(tok))));
        }
    }
    fresh_tokens.map(|tok| format!("{} fresh tok", format_num(tok)))
}

/// Bucket span activity into `buckets` fixed bins across `[sess_start, sess_end]`
/// so the full-session minimap renders density bars in O(1) DOM nodes.
pub(crate) fn minimap_bucket_counts(
    timeline: &SwarmTimeline,
    now: chrono::DateTime<chrono::Utc>,
    buckets: usize,
) -> Vec<usize> {
    if buckets == 0 {
        return Vec::new();
    }
    let mut counts = vec![0usize; buckets];
    let Some((sess_start, sess_end)) = timeline.session_bounds(now) else {
        return counts;
    };
    let full = TimelineViewport {
        start: sess_start,
        end: sess_end,
    };
    for lane in &timeline.lanes {
        for span in &lane.spans {
            if let Some((left, width)) = full.bar_fraction(span.start, span.end) {
                let start_bin = ((left * buckets as f32).floor() as usize).min(buckets - 1);
                let end_bin =
                    (((left + width) * buckets as f32).floor() as usize).min(buckets - 1);
                for count in counts.iter_mut().take(end_bin + 1).skip(start_bin) {
                    *count += 1;
                }
            }
        }
    }
    counts
}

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

/// Concise scope tooltip describing whether KPI cards reflect a zoomed or panned window.
/// Returns `None` for the full-session unpanned `All` view.
pub(crate) fn format_kpi_scope_tooltip(
    zoom: TimelineZoom,
    is_panned: bool,
    viewport: &TimelineViewport,
) -> Option<String> {
    if zoom == TimelineZoom::All && !is_panned {
        return None;
    }
    let range = format!(
        "{} – {}",
        viewport.start.with_timezone(&chrono::Local).format("%H:%M:%S"),
        viewport.end.with_timezone(&chrono::Local).format("%H:%M:%S"),
    );
    let scope = if is_panned {
        format!("Panned {} window", zoom.label())
    } else {
        format!("Last {} window", zoom.label())
    };
    Some(format!("Scoped to {scope} ({range})"))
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
    /// Project the timeline strictly from in-memory Chamber state and apply
    /// active plan / research retitling (zero disk I/O), reusing `cached_swarm_timeline`
    /// across steady-state render ticks.
    fn build_enriched_timeline(&self, now: chrono::DateTime<chrono::Utc>) -> SwarmTimeline {
        let key = compute_timeline_cache_key(
            &self.events,
            self.view.messages.len(),
            &self.last_gate_activities,
            self.cached_active_plan_content.as_ref(),
            &self.cached_research_titles,
        );

        if let Some(cached) = self.cached_swarm_timeline.borrow().as_ref() {
            if cached.key == key {
                let mut timeline = cached.timeline.clone();
                refresh_live_end_timestamps(&mut timeline, now);
                return timeline;
            }
        }

        let mut timeline = project_swarm_timeline(
            &self.events,
            &self.view.messages,
            &self.last_gate_activities,
            now,
        );
        if let Some((plan_path, content)) = &self.cached_active_plan_content {
            let headings: Vec<String> = crate::app::mentions::parse_plan_tasks(content)
                .into_iter()
                .map(|(name, _)| name)
                .collect();
            timeline.retitle_from_plan(plan_path, &headings);
        }
        for (named, title_opt) in &self.cached_research_titles {
            if let Some(title) = title_opt {
                timeline.retitle_from_research(named, title);
            }
        }
        *self.cached_swarm_timeline.borrow_mut() = Some(CachedSwarmTimeline {
            key,
            timeline: timeline.clone(),
        });
        timeline
    }

    /// Update `timeline_selected` + `timeline_scrub`, resetting the inspector preview scroll
    /// back to the top whenever the user selects a different item.
    pub(in crate::app) fn set_timeline_selection(
        &mut self,
        selection: TimelineSelection,
        ts: chrono::DateTime<chrono::Utc>,
    ) {
        if self.timeline_selected != Some(selection) {
            self.timeline_inspector_scroll
                .set_offset(gpui::point(px(0.0), px(0.0)));
        }
        self.timeline_selected = Some(selection);
        self.timeline_scrub = Some(ts);
    }

    /// Select a timeline item, place the scrub cursor at `ts`, and center a zoomed viewport on `ts`.
    fn focus_timeline_selection(
        &mut self,
        selection: TimelineSelection,
        ts: chrono::DateTime<chrono::Utc>,
        now: chrono::DateTime<chrono::Utc>,
        cx: &mut Context<Self>,
    ) {
        let timeline = self.build_enriched_timeline(now);
        self.set_timeline_selection(selection, ts);
        self.timeline_pan_end = timeline.center_on_ts(self.timeline_zoom, ts, now);
        cx.notify();
    }

    /// Jump from a selected timeline span, merge-gate run, or historical event directly
    /// to its underlying message in Chat (or Event Log for non-chat status/assign rows).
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

    /// Render the unified `Mission > Timeline` view (Swimlanes Gantt + Tasks Handoff Feed + Time Travel).
    pub(super) fn render_swarm_timeline(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let now = chrono::Utc::now();
        let timeline = self.build_enriched_timeline(now);
        let zoom = self.timeline_zoom;
        let view_mode = self.timeline_view_mode;
        let status_filter = self.timeline_status_filter;
        let is_live = timeline.running_turns > 0 || timeline.gate_running > 0;

        let viewport = timeline
            .viewport_at(zoom, self.timeline_pan_end, now)
            .unwrap_or(TimelineViewport {
                start: now,
                end: now,
            });
        let header = self.timeline_command_deck(
            &timeline,
            view_mode,
            zoom,
            status_filter,
            &viewport,
            cx,
        );
        let kpi_strip = self.timeline_kpi_strip(&timeline, &viewport, zoom);
        let inspector = self.timeline_inspector_card(&timeline, cx);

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
                                    "Dispatch quarks to visualize parallel waves, @from → @to handoffs, merge gates, and time travel.",
                                ),
                        ),
                )
                .when_some(inspector, |this, card| this.child(card))
                .into_any_element();
        }

        let filtered_lanes: Vec<(&crate::model::timeline::TimelineLane, Vec<TimelineSpan>)> =
            timeline
                .lanes
                .iter()
                .filter_map(|lane| {
                    let spans: Vec<TimelineSpan> = lane
                        .spans
                        .iter()
                        .filter(|s| status_filter.matches_span(s.status))
                        .cloned()
                        .collect();
                    (!spans.is_empty()).then_some((lane, spans))
                })
                .collect();
        let filtered_gates: Vec<TimelineGateSpan> = timeline
            .gate_spans
            .iter()
            .filter(|g| status_filter.matches_gate(g.outcome))
            .cloned()
            .collect();

        if filtered_lanes.is_empty() && filtered_gates.is_empty() {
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
                        .gap_2()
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
                                .child(format!("No {} spans in this session", status_filter.label())),
                        )
                        .child(
                            widgets::chip_button("timeline-reset-filter")
                                .child("Show All")
                                .on_click(cx.listener(|this, _, _window, cx| {
                                    this.timeline_status_filter = TimelineStatusFilter::All;
                                    cx.notify();
                                })),
                        ),
                )
                .when_some(inspector, |this, card| this.child(card))
                .into_any_element();
        }

        let show_minimap = zoom != TimelineZoom::All || self.timeline_scrub.is_some();
        let minimap = show_minimap.then(|| self.timeline_minimap(&timeline, &viewport, now, cx));

        let (linked_upstream, linked_downstream) = match self.timeline_selected {
            Some(TimelineSelection::Turn(sel_id)) => timeline
                .turn_by_id(sel_id)
                .map(|s| (s.upstream_span_id, s.downstream_span_id))
                .unwrap_or((None, None)),
            _ => (None, None),
        };

        let inspector_open = inspector.is_some();
        let body: gpui::AnyElement = match view_mode {
            TimelineViewMode::Swimlanes => {
                let ticks = viewport.tick_labels(4, &chrono::Local);
                let grid_fracs: Vec<f32> = ticks
                    .iter()
                    .map(|(f, _)| *f)
                    .filter(|f| *f > 0.01 && *f < 0.99)
                    .collect();
                let now_frac = is_live.then(|| viewport.now_fraction(now)).flatten();
                let scrub_frac = self
                    .timeline_scrub
                    .and_then(|ts| viewport.ts_fraction(ts));
                let axis_row = self.timeline_axis_row(&ticks, now_frac, scrub_frac);

                let mut lanes_col = v_flex().w_full().gap_1p5().pr_2();
                for (lane_ix, (lane, spans)) in filtered_lanes.iter().enumerate() {
                    lanes_col = lanes_col.child(self.timeline_quark_lane(
                        lane_ix,
                        &lane.quark,
                        lane.total_turns,
                        lane.active_turns,
                        lane.total_duration_secs,
                        lane.total_fresh_tokens,
                        spans,
                        &viewport,
                        &grid_fracs,
                        now_frac,
                        scrub_frac,
                        linked_upstream,
                        linked_downstream,
                        cx,
                    ));
                }

                if !filtered_gates.is_empty() {
                    lanes_col = lanes_col.child(self.timeline_gate_lane(
                        &filtered_gates,
                        &viewport,
                        &grid_fracs,
                        now_frac,
                        scrub_frac,
                        cx,
                    ));
                }

                let mut body_box = div()
                    .relative()
                    .flex_1()
                    .w_full()
                    .rounded_lg()
                    .bg(theme::bg_surface())
                    .border_1()
                    .border_color(theme::border())
                    .p_2();
                if inspector_open {
                    let cap = timeline_body_max_h(
                        TimelineViewMode::Swimlanes,
                        filtered_lanes.len(),
                        !filtered_gates.is_empty(),
                        0,
                    );
                    body_box = body_box.min_h(px(120.0)).max_h(px(cap));
                } else {
                    body_box = body_box.min_h_0();
                }

                body_box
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
                    )
                    .into_any_element()
            }
            TimelineViewMode::Tasks => self
                .timeline_tasks_feed(
                    &filtered_lanes,
                    linked_upstream,
                    linked_downstream,
                    inspector_open,
                    cx,
                )
                .into_any_element(),
        };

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
            .when_some(minimap, |this, bar| this.child(bar))
            .child(body)
            .when_some(inspector, |this, card| this.child(card))
            .into_any_element()
    }

    /// Two-row compact command deck:
    /// - Row 1: `Swimlanes | Tasks` mode toggle + `LIVE`/`REWOUND` status pill (+ `Jump to Live`) + `All | Live | Issues` filters
    /// - Row 2: Event stepper (`First` / `Prev` / `Next`) + Pan (`←`/`→`) + Zoom (`−`, presets, `+`) + `Live` snap + viewport clock range
    fn timeline_command_deck(
        &self,
        timeline: &SwarmTimeline,
        view_mode: TimelineViewMode,
        zoom: TimelineZoom,
        status_filter: TimelineStatusFilter,
        viewport: &TimelineViewport,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let is_rewound = self.timeline_pan_end.is_some() || self.timeline_scrub.is_some();
        let active_count = timeline.running_turns + timeline.gate_running;

        let mode_bar = widgets::capsule_tab_bar("timeline-mode-bar").children(
            TimelineViewMode::ALL
                .into_iter()
                .enumerate()
                .map(|(ix, mode)| {
                    let selected = mode == view_mode;
                    widgets::capsule_tab_pill(("timeline-mode-pill", ix), selected)
                        .child(mode.label())
                        .on_click(cx.listener(move |this, _, _window, cx| {
                            this.timeline_view_mode = mode;
                            cx.notify();
                        }))
                }),
        );

        let status_pill = if is_rewound {
            let label = match self.timeline_scrub {
                Some(ts) => format!(
                    "REWOUND · {}",
                    ts.with_timezone(&chrono::Local).format("%H:%M:%S")
                ),
                None => "PANNED".to_string(),
            };
            h_flex()
                .gap_1()
                .items_center()
                .px_2()
                .py_0p5()
                .rounded_full()
                .bg(theme::bg_elevated())
                .border_1()
                .border_color(theme::halo_reasoning())
                .child(
                    div()
                        .size(px(6.0))
                        .rounded_full()
                        .bg(theme::halo_reasoning()),
                )
                .child(
                    div()
                        .text_xs()
                        .font_weight(gpui::FontWeight::BOLD)
                        .text_color(theme::halo_reasoning())
                        .child(label),
                )
        } else {
            let label = if active_count > 0 {
                format!("LIVE · {active_count} active")
            } else {
                "LIVE".to_string()
            };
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
                        .child(label),
                )
        };

        let jump_live_btn = is_rewound.then(|| {
            let accent = theme::accent();
            let fg = theme::contrast_foreground_for_bg(accent);
            widgets::chip_button("timeline-jump-live")
                .bg(accent)
                .border_color(accent)
                .font_weight(gpui::FontWeight::BOLD)
                .text_color(fg)
                .hover(|s| {
                    let hover_bg = theme::accent_secondary();
                    s.bg(hover_bg)
                        .border_color(hover_bg)
                        .text_color(theme::contrast_foreground_for_bg(hover_bg))
                })
                .child("Jump to Live")
                .child(Icon::new(IconName::Play).xsmall())
                .on_click(cx.listener(|this, _, _window, cx| {
                    this.timeline_pan_end = None;
                    this.timeline_scrub = None;
                    this.timeline_selected = None;
                    cx.notify();
                }))
        });

        let filter_bar = widgets::capsule_tab_bar("timeline-filter-bar").children(
            TimelineStatusFilter::ALL
                .into_iter()
                .enumerate()
                .map(|(ix, preset)| {
                    let selected = preset == status_filter;
                    widgets::capsule_tab_pill(("timeline-filter-pill", ix), selected)
                        .child(preset.label())
                        .on_click(cx.listener(move |this, _, _window, cx| {
                            this.timeline_status_filter = preset;
                            cx.notify();
                        }))
                }),
        );

        let row_1 = h_flex()
            .w_full()
            .items_center()
            .justify_between()
            .gap_2()
            .flex_wrap()
            .child(
                h_flex()
                    .items_center()
                    .gap_1p5()
                    .flex_wrap()
                    .child(mode_bar)
                    .child(status_pill)
                    .when_some(jump_live_btn, |row, btn| row.child(btn)),
            )
            .child(filter_bar);

        // Row 2: Time-travel stepper + Pan + Zoom + Viewport clock range
        let has_items = !timeline.is_empty();
        let stepper = h_flex()
            .items_center()
            .gap_1()
            .child(
                widgets::chip_button("timeline-nav-first")
                    .when(!has_items, |b| b.opacity(0.45))
                    .tooltip(|window, cx| Tooltip::new("Jump to first span").build(window, cx))
                    .child(Icon::new(IconName::ArrowLeft).xsmall())
                    .child("First")
                    .on_click(cx.listener(|this, _, _window, cx| {
                        let now = chrono::Utc::now();
                        let tl = this.build_enriched_timeline(now);
                        if let Some((sel, ts)) = tl.first_selection() {
                            this.focus_timeline_selection(sel, ts, now, cx);
                        }
                    })),
            )
            .child(
                widgets::chip_button("timeline-nav-prev")
                    .when(!has_items, |b| b.opacity(0.45))
                    .tooltip(|window, cx| Tooltip::new("Previous span").build(window, cx))
                    .child(Icon::new(IconName::ChevronLeft).xsmall())
                    .child("Prev")
                    .on_click(cx.listener(|this, _, _window, cx| {
                        let now = chrono::Utc::now();
                        let tl = this.build_enriched_timeline(now);
                        if let Some((sel, ts)) = tl.step_selection(this.timeline_selected, -1) {
                            this.focus_timeline_selection(sel, ts, now, cx);
                        }
                    })),
            )
            .child(
                widgets::chip_button("timeline-nav-next")
                    .when(!has_items, |b| b.opacity(0.45))
                    .tooltip(|window, cx| Tooltip::new("Next span").build(window, cx))
                    .child("Next")
                    .child(Icon::new(IconName::ChevronRight).xsmall())
                    .on_click(cx.listener(|this, _, _window, cx| {
                        let now = chrono::Utc::now();
                        let tl = this.build_enriched_timeline(now);
                        let at_last = tl
                            .last_selection()
                            .is_some_and(|(last, _)| this.timeline_selected == Some(last));
                        if at_last {
                            this.timeline_pan_end = None;
                            this.timeline_scrub = None;
                            cx.notify();
                        } else if let Some((sel, ts)) = tl.step_selection(this.timeline_selected, 1)
                        {
                            this.focus_timeline_selection(sel, ts, now, cx);
                        }
                    })),
            );

        let can_pan_right = self.timeline_pan_end.is_some();
        let zoom_bar = widgets::capsule_tab_bar("timeline-zoom-bar").children(
            TimelineZoom::ALL
                .into_iter()
                .enumerate()
                .map(|(ix, preset)| {
                    let selected = preset == zoom;
                    widgets::capsule_tab_pill(("timeline-zoom-pill", ix), selected)
                        .child(preset.label())
                        .on_click(cx.listener(move |this, _, _window, cx| {
                            let now = chrono::Utc::now();
                            this.timeline_zoom = preset;
                            if preset == TimelineZoom::All {
                                this.timeline_pan_end = None;
                            } else if let Some(scrub) = this.timeline_scrub {
                                let tl = this.build_enriched_timeline(now);
                                this.timeline_pan_end = tl.center_on_ts(preset, scrub, now);
                            }
                            cx.notify();
                        }))
                }),
        );

        let pan_zoom = h_flex()
            .items_center()
            .gap_1()
            .flex_wrap()
            .child(
                widgets::chip_button("timeline-pan-left")
                    .when(!has_items, |b| b.opacity(0.45))
                    .tooltip(|window, cx| Tooltip::new("Pan earlier in time").build(window, cx))
                    .child(Icon::new(IconName::ChevronLeft).xsmall())
                    .on_click(cx.listener(|this, _, _window, cx| {
                        let now = chrono::Utc::now();
                        let tl = this.build_enriched_timeline(now);
                        let (next_zoom, next_end) =
                            tl.pan_step(this.timeline_zoom, this.timeline_pan_end, -1, now);
                        this.timeline_zoom = next_zoom;
                        this.timeline_pan_end = next_end;
                        cx.notify();
                    })),
            )
            .child(
                widgets::chip_button("timeline-pan-right")
                    .when(!can_pan_right, |b| b.opacity(0.45))
                    .tooltip(|window, cx| Tooltip::new("Pan later in time").build(window, cx))
                    .child(Icon::new(IconName::ChevronRight).xsmall())
                    .on_click(cx.listener(|this, _, _window, cx| {
                        let now = chrono::Utc::now();
                        let tl = this.build_enriched_timeline(now);
                        let (next_zoom, next_end) =
                            tl.pan_step(this.timeline_zoom, this.timeline_pan_end, 1, now);
                        this.timeline_zoom = next_zoom;
                        this.timeline_pan_end = next_end;
                        cx.notify();
                    })),
            )
            .child(
                widgets::chip_button("timeline-zoom-out")
                    .when(!zoom.can_zoom_out(), |b| b.opacity(0.45))
                    .tooltip(|window, cx| Tooltip::new("Zoom out").build(window, cx))
                    .child(Icon::new(IconName::Minus).xsmall())
                    .on_click(cx.listener(|this, _, _window, cx| {
                        if !this.timeline_zoom.can_zoom_out() {
                            return;
                        }
                        let now = chrono::Utc::now();
                        let next_zoom = this.timeline_zoom.zoom_out();
                        this.timeline_zoom = next_zoom;
                        if next_zoom == TimelineZoom::All {
                            this.timeline_pan_end = None;
                        } else if let Some(scrub) = this.timeline_scrub {
                            let tl = this.build_enriched_timeline(now);
                            this.timeline_pan_end = tl.center_on_ts(next_zoom, scrub, now);
                        }
                        cx.notify();
                    })),
            )
            .child(zoom_bar)
            .child(
                widgets::chip_button("timeline-zoom-in")
                    .when(!zoom.can_zoom_in(), |b| b.opacity(0.45))
                    .tooltip(|window, cx| Tooltip::new("Zoom in").build(window, cx))
                    .child(Icon::new(IconName::Plus).xsmall())
                    .on_click(cx.listener(|this, _, _window, cx| {
                        if !this.timeline_zoom.can_zoom_in() {
                            return;
                        }
                        let now = chrono::Utc::now();
                        let next_zoom = this.timeline_zoom.zoom_in();
                        this.timeline_zoom = next_zoom;
                        if let Some(scrub) = this.timeline_scrub {
                            let tl = this.build_enriched_timeline(now);
                            this.timeline_pan_end = tl.center_on_ts(next_zoom, scrub, now);
                        }
                        cx.notify();
                    })),
            )
            .child(
                widgets::chip_button("timeline-snap-live")
                    .when(!is_rewound, |b| b.opacity(0.55))
                    .tooltip(|window, cx| Tooltip::new("Snap viewport to Live").build(window, cx))
                    .child(Icon::new(IconName::Play).xsmall())
                    .child("Live")
                    .on_click(cx.listener(|this, _, _window, cx| {
                        this.timeline_pan_end = None;
                        this.timeline_scrub = None;
                        cx.notify();
                    })),
            );

        let range_label = format!(
            "{} – {}",
            viewport.start.with_timezone(&chrono::Local).format("%H:%M:%S"),
            viewport.end.with_timezone(&chrono::Local).format("%H:%M:%S"),
        );

        let row_2 = h_flex()
            .w_full()
            .items_center()
            .justify_between()
            .gap_1p5()
            .flex_wrap()
            .child(
                h_flex()
                    .items_center()
                    .gap_1p5()
                    .flex_wrap()
                    .child(stepper)
                    .child(div().w(px(1.0)).h(px(14.0)).bg(theme::border()))
                    .child(pan_zoom),
            )
            .child(
                div()
                    .text_xs()
                    .font_family(cx.theme().mono_font_family.clone())
                    .text_color(theme::text_muted())
                    .child(range_label),
            );

        v_flex()
            .flex_none()
            .w_full()
            .gap_1p5()
            .child(row_1)
            .child(row_2)
    }

    /// Full-session viewport minimap & clickable scrubber track shown when zoomed or scrubbed.
    fn timeline_minimap(
        &self,
        timeline: &SwarmTimeline,
        viewport: &TimelineViewport,
        now: chrono::DateTime<chrono::Utc>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let Some((sess_start, sess_end)) = timeline.session_bounds(now) else {
            return div().into_any_element();
        };
        let full_vp = TimelineViewport {
            start: sess_start,
            end: sess_end,
        };
        let slice = timeline
            .window_slice_fractions(viewport, now)
            .unwrap_or((0.0, 1.0));
        let scrub_frac = self.timeline_scrub.and_then(|ts| full_vp.ts_fraction(ts));
        let buckets = minimap_bucket_counts(timeline, now, MINIMAP_SEGMENTS);
        let max_bucket = buckets.iter().copied().max().unwrap_or(0).max(1);

        let start_str = sess_start
            .with_timezone(&chrono::Local)
            .format("%H:%M:%S")
            .to_string();
        let end_str = if timeline.running_turns > 0 || timeline.gate_running > 0 {
            "Now".to_string()
        } else {
            sess_end
                .with_timezone(&chrono::Local)
                .format("%H:%M:%S")
                .to_string()
        };

        // Background activity density bars (O(1) fixed MINIMAP_SEGMENTS count)
        let density_row = h_flex()
            .absolute()
            .inset_0()
            .items_end()
            .gap_0p5()
            .px_0p5()
            .py_0p5()
            .children(buckets.iter().map(|&count| {
                let height_frac = if count == 0 {
                    0.0
                } else {
                    (count as f32 / max_bucket as f32).clamp(0.22, 1.0)
                };
                div().flex_1().h_full().flex().items_end().child(
                    div()
                        .w_full()
                        .h(gpui::relative(height_frac))
                        .rounded_xs()
                        .bg(theme::text_muted().opacity(0.32)),
                )
            }));

        // Active viewport window thumb
        let viewport_thumb = div()
            .absolute()
            .top_0()
            .bottom_0()
            .left(gpui::relative(slice.0))
            .w(gpui::relative(slice.1))
            .rounded_sm()
            .bg(theme::accent().opacity(0.22))
            .border_1()
            .border_color(theme::accent());

        // Clickable jump overlay segments (on top for pointer hit-testing)
        let jump_segments = h_flex()
            .absolute()
            .inset_0()
            .children((0..MINIMAP_SEGMENTS).map(|ix| {
                let frac = (ix as f32 + 0.5) / MINIMAP_SEGMENTS as f32;
                let seg_ts = timeline.ts_at_session_fraction(frac, now);
                let tip = seg_ts
                    .map(|ts| {
                        format!(
                            "Jump to {}",
                            ts.with_timezone(&chrono::Local).format("%H:%M:%S")
                        )
                    })
                    .unwrap_or_else(|| "Jump in session".to_string());
                div()
                    .id(("timeline-minimap-seg", ix))
                    .flex_1()
                    .h_full()
                    .cursor_pointer()
                    .hover(|s| s.bg(theme::accent().opacity(0.14)))
                    .tooltip(move |window, cx| {
                        Tooltip::new(SharedString::from(tip.clone())).build(window, cx)
                    })
                    .on_click(cx.listener(move |this, _, _window, cx| {
                        let click_now = chrono::Utc::now();
                        let tl = this.build_enriched_timeline(click_now);
                        if let Some(target_ts) = tl.ts_at_session_fraction(frac, click_now) {
                            this.timeline_pan_end =
                                tl.center_on_ts(this.timeline_zoom, target_ts, click_now);
                            if let Some((sel, _)) =
                                tl.resolve_event_selection(&this.events, target_ts)
                            {
                                this.set_timeline_selection(sel, target_ts);
                            } else {
                                this.timeline_scrub = Some(target_ts);
                            }
                            cx.notify();
                        }
                    }))
            }));

        h_flex()
            .id("timeline-minimap-bar")
            .flex_none()
            .w_full()
            .items_center()
            .gap_2()
            .px_2()
            .py_1()
            .rounded_md()
            .bg(theme::bg_surface())
            .border_1()
            .border_color(theme::border())
            .child(
                div()
                    .text_xs()
                    .font_family(cx.theme().mono_font_family.clone())
                    .text_color(theme::text_muted())
                    .child(start_str),
            )
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_w_0()
                    .h(px(18.0))
                    .rounded_sm()
                    .bg(theme::bg_surface_raised())
                    .border_1()
                    .border_color(theme::hairline_border())
                    .overflow_hidden()
                    .child(density_row)
                    .child(viewport_thumb)
                    .when_some(scrub_frac, |track, frac| {
                        track.child(
                            div()
                                .absolute()
                                .top_0()
                                .bottom_0()
                                .left(gpui::relative(frac.min(0.992)))
                                .w(px(2.0))
                                .bg(theme::halo_reasoning()),
                        )
                    })
                    .child(jump_segments),
            )
            .child(
                div()
                    .text_xs()
                    .font_family(cx.theme().mono_font_family.clone())
                    .text_color(theme::text_muted())
                    .child(end_str),
            )
            .into_any_element()
    }

    fn timeline_kpi_strip(
        &self,
        timeline: &SwarmTimeline,
        viewport: &TimelineViewport,
        zoom: TimelineZoom,
    ) -> impl IntoElement {
        let metrics = timeline.metrics_for_viewport(viewport);
        let scope_tip = format_kpi_scope_tooltip(zoom, self.timeline_pan_end.is_some(), viewport);
        let overlap_pct = (metrics.parallel_overlap_ratio * 100.0).round() as u32;
        let avg_dur = metrics
            .avg_turn_duration_secs
            .map(format_span_duration)
            .unwrap_or_else(|| "—".to_string());
        let gate_rate = match metrics.gate_pass_rate_pct() {
            Some(pct) => format!(
                "{pct:.0}% ({}/{})",
                metrics.gate_passed,
                metrics.gate_passed + metrics.gate_failed
            ),
            None if metrics.gate_running > 0 => format!("{} running", metrics.gate_running),
            None => "—".to_string(),
        };

        let kpi = |ix: usize, label: &'static str, value: String, tone: gpui::Rgba| {
            let tip = scope_tip.clone();
            v_flex()
                .id(("timeline-kpi", ix))
                .flex_1()
                .min_w(px(88.0))
                .px_2p5()
                .py_1p5()
                .rounded_md()
                .bg(theme::bg_surface())
                .border_1()
                .border_color(theme::border())
                .gap_0p5()
                .when_some(tip, |card, text| {
                    card.tooltip(move |window, cx| {
                        Tooltip::new(SharedString::from(text.clone())).build(window, cx)
                    })
                })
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

        let gate_tone = if metrics.gate_failed > 0 {
            theme::warning()
        } else if metrics.gate_passed > 0 {
            theme::success()
        } else {
            theme::text()
        };

        h_flex()
            .flex_none()
            .w_full()
            .gap_1p5()
            .flex_wrap()
            .child(kpi(0, "Turns", metrics.total_turns.to_string(), theme::text()))
            .child(kpi(
                1,
                "Peak Parallel",
                format!("{}× ({overlap_pct}%)", metrics.peak_concurrency),
                if metrics.peak_concurrency >= 2 {
                    theme::accent()
                } else {
                    theme::text()
                },
            ))
            .child(kpi(2, "Avg Turn", avg_dur, theme::text()))
            .child(kpi(3, "Gate Pass", gate_rate, gate_tone))
    }

    fn timeline_axis_row(
        &self,
        ticks: &[(f32, String)],
        now_frac: Option<f32>,
        scrub_frac: Option<f32>,
    ) -> impl IntoElement {
        h_flex()
            .w_full()
            .items_center()
            .gap_2()
            .pb_1()
            .border_b_1()
            .border_color(theme::border())
            .child(
                div()
                    .w(px(LANE_LABEL_WIDTH_PX))
                    .flex_shrink_0()
                    .text_xs()
                    .text_color(theme::text_muted())
                    .child("Lane"),
            )
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_w_0()
                    .child(
                        h_flex()
                            .w_full()
                            .justify_between()
                            .children(ticks.iter().map(|(_, label)| {
                                div()
                                    .text_xs()
                                    .text_color(theme::text_muted())
                                    .child(label.clone())
                            })),
                    )
                    .when_some(now_frac, |axis, frac| {
                        axis.child(
                            div()
                                .absolute()
                                .bottom(px(-5.0))
                                .left(gpui::relative(frac.min(0.994)))
                                .w(px(6.0))
                                .h(px(6.0))
                                .ml(px(-2.0))
                                .rounded_full()
                                .bg(theme::accent()),
                        )
                    })
                    .when_some(scrub_frac, |axis, frac| {
                        axis.child(
                            div()
                                .absolute()
                                .bottom(px(-6.0))
                                .left(gpui::relative(frac.min(0.992)))
                                .w(px(7.0))
                                .h(px(7.0))
                                .ml(px(-3.0))
                                .rounded_xs()
                                .bg(theme::halo_reasoning()),
                        )
                    }),
            )
    }

    fn decor_track_lines(
        mut track: gpui::Div,
        grid_fracs: &[f32],
        now_frac: Option<f32>,
        scrub_frac: Option<f32>,
    ) -> gpui::Div {
        for &frac in grid_fracs {
            track = track.child(
                div()
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .left(gpui::relative(frac))
                    .w(px(1.0))
                    .bg(theme::hairline_border()),
            );
        }
        if let Some(frac) = now_frac {
            track = track.child(
                div()
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .left(gpui::relative(frac.min(0.994)))
                    .w(px(1.5))
                    .bg(theme::accent().opacity(0.85)),
            );
        }
        if let Some(frac) = scrub_frac {
            track = track.child(
                div()
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .left(gpui::relative(frac.min(0.992)))
                    .w(px(2.0))
                    .bg(theme::halo_reasoning()),
            );
        }
        track
    }

    #[allow(clippy::too_many_arguments)]
    fn timeline_quark_lane(
        &self,
        lane_ix: usize,
        quark: &str,
        total_turns: usize,
        active_turns: usize,
        total_duration_secs: f64,
        total_fresh_tokens: u64,
        spans: &[TimelineSpan],
        viewport: &TimelineViewport,
        grid_fracs: &[f32],
        now_frac: Option<f32>,
        scrub_frac: Option<f32>,
        linked_upstream: Option<usize>,
        linked_downstream: Option<usize>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let ident = self.resolve_identity(quark);
        let quark_color: gpui::Rgba = ident.color.into();
        let track_bg = theme::bg_surface_raised();
        let is_dark = theme::is_dark();

        let mut track = Self::decor_track_lines(
            div()
                .relative()
                .flex_1()
                .min_w_0()
                .h(px(28.0))
                .rounded_md()
                .bg(track_bg)
                .border_1()
                .border_color(theme::border())
                .overflow_hidden(),
            grid_fracs,
            now_frac,
            scrub_frac,
        );

        for span in spans {
            let Some((left, width)) = viewport.bar_fraction(span.start, span.end) else {
                continue;
            };
            let is_selected = self.timeline_selected == Some(TimelineSelection::Turn(span.id));
            let is_linked = linked_upstream == Some(span.id) || linked_downstream == Some(span.id);
            let base_fill = match span.status {
                TimelineSpanStatus::Error => theme::error(),
                TimelineSpanStatus::Blocked => theme::warning(),
                TimelineSpanStatus::Running | TimelineSpanStatus::Completed => quark_color,
            };
            let fill_alpha = if is_selected {
                if is_dark { 0.94 } else { 0.90 }
            } else if is_linked {
                if is_dark { 0.88 } else { 0.84 }
            } else if span.status == TimelineSpanStatus::Running {
                if is_dark { 0.82 } else { 0.78 }
            } else if is_dark {
                0.72
            } else {
                0.68
            };
            let border_col = if is_selected {
                theme::text()
            } else if is_linked {
                theme::info()
            } else if span.status == TimelineSpanStatus::Running {
                theme::accent()
            } else {
                base_fill
            };
            let label_fg =
                theme::contrast_foreground_for_bg(blend_rgba(base_fill, track_bg, fill_alpha));

            let from_ident = self.resolve_identity(&span.from);
            let reply_ident = span
                .reply_to
                .as_deref()
                .map(|r| self.resolve_identity(r).name);
            let gate_dot = span.gate.as_ref().map(|g| {
                div()
                    .size(px(6.0))
                    .flex_shrink_0()
                    .rounded_full()
                    .bg(gate_outcome_color(g.outcome))
            });
            let bar_label = turn_bar_label(
                span.duration_secs(),
                reply_ident.as_deref(),
                width,
            );
            let tip = format_turn_tooltip(
                &from_ident.name,
                &ident.name,
                reply_ident.as_deref(),
                span,
            );
            let span_id = span.id;
            let span_start = span.start;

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
                    .tooltip(move |window, cx| {
                        Tooltip::new(SharedString::from(tip.clone())).build(window, cx)
                    })
                    .when_some(gate_dot, |bar, dot| bar.child(dot))
                    .when_some(bar_label, |bar, text| {
                        bar.child(
                            div()
                                .text_xs()
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .text_color(label_fg)
                                .whitespace_nowrap()
                                .truncate()
                                .child(text),
                        )
                    })
                    .on_click(cx.listener(move |this, _, _window, cx| {
                        this.set_timeline_selection(TimelineSelection::Turn(span_id), span_start);
                        cx.notify();
                    })),
            );
        }

        let subtitle = format_lane_subtitle(
            total_turns,
            active_turns,
            total_duration_secs,
            total_fresh_tokens,
        );

        h_flex()
            .id(("timeline-lane-row", lane_ix))
            .w_full()
            .items_center()
            .gap_2()
            .child(
                h_flex()
                    .w(px(LANE_LABEL_WIDTH_PX))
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
                                    .truncate()
                                    .child(ident.name),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(theme::text_muted())
                                    .truncate()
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
        grid_fracs: &[f32],
        now_frac: Option<f32>,
        scrub_frac: Option<f32>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let track_bg = theme::bg_surface_raised();
        let mut track = Self::decor_track_lines(
            div()
                .relative()
                .flex_1()
                .min_w_0()
                .h(px(24.0))
                .rounded_md()
                .bg(track_bg)
                .border_1()
                .border_color(theme::border())
                .overflow_hidden(),
            grid_fracs,
            now_frac,
            scrub_frac,
        );

        for gate in gate_spans {
            let Some((left, width)) = viewport.bar_fraction(gate.start, gate.end) else {
                continue;
            };
            let is_selected = self.timeline_selected == Some(TimelineSelection::Gate(gate.id));
            let col = gate_outcome_color(gate.outcome);
            let fill_alpha = if is_selected { 0.92 } else { 0.76 };
            let ident = self.resolve_identity(&gate.quark);
            let label_opt = gate_bar_label(&ident.name, gate.duration_secs(), width);
            let label_fg =
                theme::contrast_foreground_for_bg(blend_rgba(col, track_bg, fill_alpha));
            let tip = format_gate_tooltip(&ident.name, gate);
            let gate_id = gate.id;
            let gate_start = gate.start;

            track = track.child(
                div()
                    .id(("timeline-gate-bar", gate_id))
                    .absolute()
                    .top(px(3.0))
                    .bottom(px(3.0))
                    .left(gpui::relative(left))
                    .w(gpui::relative(width))
                    .rounded_sm()
                    .bg(col.opacity(fill_alpha))
                    .border_1()
                    .border_color(if is_selected { theme::text() } else { col })
                    .cursor_pointer()
                    .overflow_hidden()
                    .px_1()
                    .flex()
                    .items_center()
                    .hover(|s| s.opacity(0.95))
                    .tooltip(move |window, cx| {
                        Tooltip::new(SharedString::from(tip.clone())).build(window, cx)
                    })
                    .when_some(label_opt, |bar, text| {
                        bar.child(
                            div()
                                .text_xs()
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .text_color(label_fg)
                                .whitespace_nowrap()
                                .child(text),
                        )
                    })
                    .on_click(cx.listener(move |this, _, _window, cx| {
                        this.set_timeline_selection(TimelineSelection::Gate(gate_id), gate_start);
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
                    .w(px(LANE_LABEL_WIDTH_PX))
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
                            .truncate()
                            .child(format!("Merge Gate ({})", gate_spans.len())),
                    ),
            )
            .child(track)
    }

    /// Integrated O(1) bounded chronological `Tasks` handoff feed (`TimelineViewMode::Tasks`),
    /// surfacing `@from → @to` (and `↪ @reply_to`) handoffs, plan-retitled task titles,
    /// status & gate badges, and click-to-inspect sync with the shared Inspector.
    fn timeline_tasks_feed(
        &self,
        filtered_lanes: &[(&crate::model::timeline::TimelineLane, Vec<TimelineSpan>)],
        linked_upstream: Option<usize>,
        linked_downstream: Option<usize>,
        inspector_open: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let mut flat: Vec<TimelineSpan> = filtered_lanes
            .iter()
            .flat_map(|(_, spans)| spans.iter().cloned())
            .collect();
        flat.sort_by_key(|s| (s.start, s.id));
        let total = flat.len();

        let active_ix = match self.timeline_selected {
            Some(TimelineSelection::Turn(sel_id)) => flat
                .iter()
                .position(|s| s.id == sel_id)
                .unwrap_or_else(|| total.saturating_sub(1)),
            _ => match self.timeline_scrub {
                Some(ts) => flat
                    .iter()
                    .rposition(|s| s.start <= ts)
                    .unwrap_or(0),
                None => total.saturating_sub(1),
            },
        };

        let window = compute_list_window(total, active_ix, TIMELINE_LIST_WINDOW_SIZE);
        let mut rows_col = v_flex().w_full().gap_1p5().pr_2();

        if window.start > 0 {
            let earlier_target = flat.get(window.start.saturating_sub(1)).map(|s| (s.id, s.start));
            let hidden_earlier = window.start;
            rows_col = rows_col.child(
                h_flex()
                    .w_full()
                    .justify_between()
                    .items_center()
                    .px_2p5()
                    .py_1()
                    .rounded_md()
                    .bg(theme::bg_elevated())
                    .border_1()
                    .border_color(theme::border())
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme::text_muted())
                            .child(format!(
                                "Showing #{}–#{} of {total} ({hidden_earlier} earlier)",
                                window.start + 1,
                                window.end
                            )),
                    )
                    .child(
                        widgets::chip_button("timeline-tasks-earlier")
                            .child(Icon::new(IconName::ChevronLeft).xsmall())
                            .child("Earlier")
                            .on_click(cx.listener(move |this, _, _window, cx| {
                                if let Some((id, ts)) = earlier_target {
                                    let now = chrono::Utc::now();
                                    this.focus_timeline_selection(
                                        TimelineSelection::Turn(id),
                                        ts,
                                        now,
                                        cx,
                                    );
                                }
                            })),
                    ),
            );
        }

        for (offset, span) in flat[window.clone()].iter().enumerate() {
            let seq_ix = window.start + offset;
            let is_selected = self.timeline_selected == Some(TimelineSelection::Turn(span.id));
            let is_linked = linked_upstream == Some(span.id) || linked_downstream == Some(span.id);
            let from_ident = self.resolve_identity(&span.from);
            let to_ident = self.resolve_identity(&span.quark);
            let reply_ident = span.reply_to.as_deref().map(|r| self.resolve_identity(r));
            let status_col = status_accent(span.status);
            let time_str = span
                .start
                .with_timezone(&chrono::Local)
                .format("%H:%M:%S")
                .to_string();
            let span_id = span.id;
            let span_start = span.start;

            let border_col = if is_selected {
                theme::accent()
            } else if is_linked {
                theme::info()
            } else {
                theme::border()
            };

            let row = v_flex()
                .id(("timeline-task-row", span_id))
                .w_full()
                .px_2p5()
                .py_1p5()
                .gap_1()
                .rounded_md()
                .bg(if is_selected {
                    theme::bg_elevated()
                } else {
                    theme::bg_surface_raised()
                })
                .border_1()
                .border_color(border_col)
                .cursor_pointer()
                .hover(|s| s.bg(theme::bg_elevated()))
                .on_click(cx.listener(move |this, _, _window, cx| {
                    let now = chrono::Utc::now();
                    this.focus_timeline_selection(
                        TimelineSelection::Turn(span_id),
                        span_start,
                        now,
                        cx,
                    );
                }))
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
                                .overflow_hidden()
                                .child(
                                    div()
                                        .text_xs()
                                        .font_family(cx.theme().mono_font_family.clone())
                                        .text_color(theme::text_muted())
                                        .child(format!("#{:02}", seq_ix + 1)),
                                )
                                .child(
                                    div()
                                        .size(px(7.0))
                                        .flex_shrink_0()
                                        .rounded_full()
                                        .bg(status_col),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .font_weight(gpui::FontWeight::SEMIBOLD)
                                        .text_color(from_ident.color)
                                        .child(from_ident.name),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(theme::text_muted())
                                        .child("→"),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .font_weight(gpui::FontWeight::BOLD)
                                        .text_color(to_ident.color)
                                        .child(to_ident.name),
                                )
                                .when_some(reply_ident, |row, rep| {
                                    row.child(
                                        h_flex()
                                            .items_center()
                                            .gap_0p5()
                                            .px_1p5()
                                            .py_0p5()
                                            .rounded_sm()
                                            .bg(theme::bg_surface())
                                            .border_1()
                                            .border_color(theme::hairline_border())
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .text_color(theme::text_muted())
                                                    .child("↪"),
                                            )
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                                    .text_color(rep.color)
                                                    .child(rep.name),
                                            ),
                                    )
                                }),
                        )
                        .child(
                            h_flex()
                                .items_center()
                                .gap_1p5()
                                .flex_shrink_0()
                                .when_some(span.gate.as_ref(), |row, gate| {
                                    let gc = gate_outcome_color(gate.outcome);
                                    row.child(
                                        div()
                                            .px_1p5()
                                            .py_0p5()
                                            .rounded_sm()
                                            .bg(gc.opacity(0.18))
                                            .text_xs()
                                            .font_weight(gpui::FontWeight::SEMIBOLD)
                                            .text_color(gc)
                                            .child(gate.outcome.label()),
                                    )
                                })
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
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .font_family(cx.theme().mono_font_family.clone())
                                        .text_color(theme::text_muted())
                                        .child(format!(
                                            "{} · {time_str}",
                                            format_span_duration(span.duration_secs())
                                        )),
                                ),
                        ),
                )
                .child(
                    div()
                        .w_full()
                        .min_w_0()
                        .text_xs()
                        .text_color(if is_selected {
                            theme::text()
                        } else {
                            theme::text_secondary()
                        })
                        .truncate()
                        .child(span.title.clone()),
                );

            rows_col = rows_col.child(row);
        }

        if window.end < total {
            let later_target = flat
                .get(window.end.min(total.saturating_sub(1)))
                .map(|s| (s.id, s.start));
            let hidden_later = total - window.end;
            rows_col = rows_col.child(
                h_flex()
                    .w_full()
                    .justify_between()
                    .items_center()
                    .px_2p5()
                    .py_1()
                    .rounded_md()
                    .bg(theme::bg_elevated())
                    .border_1()
                    .border_color(theme::border())
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme::text_muted())
                            .child(format!("{hidden_later} later task(s)")),
                    )
                    .child(
                        h_flex()
                            .items_center()
                            .gap_1()
                            .child(
                                widgets::chip_button("timeline-tasks-later")
                                    .child("Later")
                                    .child(Icon::new(IconName::ChevronRight).xsmall())
                                    .on_click(cx.listener(move |this, _, _window, cx| {
                                        if let Some((id, ts)) = later_target {
                                            let now = chrono::Utc::now();
                                            this.focus_timeline_selection(
                                                TimelineSelection::Turn(id),
                                                ts,
                                                now,
                                                cx,
                                            );
                                        }
                                    })),
                            )
                            .child(
                                widgets::chip_button("timeline-tasks-latest")
                                    .child("Latest")
                                    .on_click(cx.listener(|this, _, _window, cx| {
                                        this.timeline_pan_end = None;
                                        this.timeline_scrub = None;
                                        this.timeline_selected = None;
                                        cx.notify();
                                    })),
                            ),
                    ),
            );
        }

        let visible_rows = window.end.saturating_sub(window.start);
        let mut feed_box = div()
            .relative()
            .flex_1()
            .w_full()
            .rounded_lg()
            .bg(theme::bg_surface())
            .border_1()
            .border_color(theme::border())
            .p_2();
        if inspector_open {
            let cap = timeline_body_max_h(TimelineViewMode::Tasks, 0, false, visible_rows);
            feed_box = feed_box.min_h(px(120.0)).max_h(px(cap));
        } else {
            feed_box = feed_box.min_h_0();
        }

        feed_box
            .child(
                div()
                    .id("swarm-timeline-tasks-scroll")
                    .size_full()
                    .overflow_y_scroll()
                    .track_scroll(&self.timeline_list_scroll)
                    .child(rows_col),
            )
            .child(
                div().absolute().top_0().bottom_0().right_0().child(
                    Scrollbar::vertical(&self.timeline_list_scroll).mode(ScrollbarMode::Always),
                ),
            )
    }

    fn inspector_actions(
        &self,
        jump_id: &'static str,
        msg_ix: Option<usize>,
        fork_event_id: Option<String>,
        copy_payload: Option<(String, String)>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let copy_btn = copy_payload.map(|(copy_key, text)| {
            let chamber = cx.entity();
            div()
                .h(px(TIMELINE_INSPECTOR_ACTION_H))
                .flex()
                .items_center()
                .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(
                    gpui_component::clipboard::Clipboard::new(SharedString::from(format!(
                        "timeline-copy-{copy_key}"
                    )))
                    .label("Copy")
                    .tooltip("Copy full description to clipboard")
                    .value(text)
                    .on_copied(move |copied, _window, cx| {
                        crate::sys::copy_to_system_clipboard(copied.as_ref());
                        let _ = chamber.update(cx, |this, cx| {
                            this.show_toast(
                                ToastKind::Info,
                                "Copied timeline description to clipboard",
                                Some(2),
                                cx,
                            );
                        });
                    }),
                )
        });

        h_flex()
            .items_center()
            .gap_1()
            .flex_wrap()
            .when_some(copy_btn, |row, btn| row.child(btn))
            .when_some(msg_ix, |row, ix| {
                row.child(
                    widgets::chip_button(jump_id)
                        .h(px(TIMELINE_INSPECTOR_ACTION_H))
                        .child("Jump to Message")
                        .on_click(cx.listener(move |this, _, _window, cx| {
                            this.jump_to_timeline_message(ix, cx);
                        })),
                )
            })
            .when_some(fork_event_id, |row, ev_id| {
                row.child(
                    widgets::chip_button("timeline-fork-here")
                        .h(px(TIMELINE_INSPECTOR_ACTION_H))
                        .tooltip(|window, cx| {
                            Tooltip::new("Fork a new archived session up to this event")
                                .build(window, cx)
                        })
                        .child(Icon::new(IconName::Redo).xsmall())
                        .child("Fork Here")
                        .on_click(cx.listener(move |this, _, _window, cx| {
                            this.handle_fork_field_command(&ev_id, cx);
                        })),
                )
            })
            .child(
                widgets::chip_button("timeline-close-inspector")
                    .h(px(TIMELINE_INSPECTOR_ACTION_H))
                    .w(px(TIMELINE_INSPECTOR_ACTION_H))
                    .px_0()
                    .justify_center()
                    .tooltip(|window, cx| Tooltip::new("Close inspector").build(window, cx))
                    .child(Icon::new(IconName::Close).xsmall())
                    .on_click(cx.listener(|this, _, _window, cx| {
                        this.timeline_selected = None;
                        cx.notify();
                    })),
            )
    }

    fn inspector_markdown_preview(
        &self,
        scope: &'static str,
        ix: usize,
        body: &str,
    ) -> impl IntoElement {
        div()
            .relative()
            .flex_1()
            .min_h(px(96.0))
            .w_full()
            .rounded_md()
            .bg(theme::term_bg())
            .border_1()
            .border_color(theme::hairline_border())
            .child(
                div()
                    .id("timeline-inspector-preview-scroll")
                    .size_full()
                    .overflow_y_scroll()
                    .track_scroll(&self.timeline_inspector_scroll)
                    .p_2()
                    .pr_3()
                    .text_xs()
                    .text_color(theme::text())
                    .child(self.markdown_body(scope, ix, body, &self.view.roster)),
            )
            .child(
                div().absolute().top_0().bottom_0().right_0().child(
                    Scrollbar::vertical(&self.timeline_inspector_scroll)
                        .mode(ScrollbarMode::Always),
                ),
            )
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
                let from_ident = self.resolve_identity(&span.from);
                let reply_ident = span.reply_to.as_deref().map(|r| self.resolve_identity(r));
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
                let msg_row = msg_ix.and_then(|ix| self.view.messages.get(ix));
                let fork_event_id = span.event_id.clone().or_else(|| {
                    msg_ix
                        .and_then(|ix| self.events.get(ix))
                        .map(|e| e.id.to_string())
                });
                let telemetry = format_usage_telemetry(msg_row, span.fresh_tokens);

                let upstream_btn = span.upstream_span_id.and_then(|up_id| {
                    let up = timeline.turn_by_id(up_id)?;
                    let up_name = self.resolve_identity(&up.quark).name;
                    let up_start = up.start;
                    Some(
                        widgets::chip_button("timeline-handoff-upstream")
                            .child(Icon::new(IconName::ArrowLeft).xsmall())
                            .child(format!("From {up_name}"))
                            .on_click(cx.listener(move |this, _, _window, cx| {
                                let now = chrono::Utc::now();
                                this.focus_timeline_selection(
                                    TimelineSelection::Turn(up_id),
                                    up_start,
                                    now,
                                    cx,
                                );
                            })),
                    )
                });

                let downstream_btn = span.downstream_span_id.and_then(|down_id| {
                    let down = timeline.turn_by_id(down_id)?;
                    let down_name = self.resolve_identity(&down.quark).name;
                    let down_start = down.start;
                    Some(
                        widgets::chip_button("timeline-handoff-downstream")
                            .child(format!("Next {down_name}"))
                            .child(Icon::new(IconName::ChevronRight).xsmall())
                            .on_click(cx.listener(move |this, _, _window, cx| {
                                let now = chrono::Utc::now();
                                this.focus_timeline_selection(
                                    TimelineSelection::Turn(down_id),
                                    down_start,
                                    now,
                                    cx,
                                );
                            })),
                    )
                });

                let handoff_route = format_handoff_route(
                    &from_ident.name,
                    &ident.name,
                    reply_ident.as_ref().map(|r| r.name.as_str()),
                );

                let mut meta = h_flex()
                    .gap_2()
                    .items_center()
                    .flex_wrap()
                    .child(
                        div()
                            .text_xs()
                            .font_family(cx.theme().mono_font_family.clone())
                            .text_color(theme::text_muted())
                            .child(format!(
                                "{start_str} → {end_str} ({})",
                                format_span_duration(span.duration_secs())
                            )),
                    );

                if let Some(tok_str) = telemetry {
                    meta = meta.child(
                        div()
                            .text_xs()
                            .font_family(cx.theme().mono_font_family.clone())
                            .text_color(theme::accent())
                            .child(format!("· {tok_str}")),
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

                let preview_body = msg_row
                    .map(|m| m.body.as_str())
                    .filter(|b| !b.trim().is_empty())
                    .unwrap_or(span.title.as_str());
                let preview_ix = msg_ix.unwrap_or(span.id);

                let copy_payload = (!preview_body.trim().is_empty())
                    .then(|| (format!("turn-{}", span.id), preview_body.to_string()));

                Some(
                    widgets::session_card()
                        .id("timeline-inspector-card")
                        .flex_1()
                        .min_h(px(160.0))
                        .w_full()
                        .overflow_hidden()
                        .gap_1p5()
                        .child(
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
                                .child(self.inspector_actions(
                                    "timeline-jump-msg",
                                    msg_ix,
                                    fork_event_id,
                                    copy_payload,
                                    cx,
                                )),
                        )
                        .child(
                            h_flex()
                                .flex_none()
                                .w_full()
                                .items_center()
                                .justify_between()
                                .gap_1p5()
                                .flex_wrap()
                                .child(
                                    div()
                                        .text_xs()
                                        .font_weight(gpui::FontWeight::MEDIUM)
                                        .text_color(theme::text_secondary())
                                        .child(handoff_route),
                                )
                                .child(
                                    h_flex()
                                        .items_center()
                                        .gap_1()
                                        .when_some(upstream_btn, |row, btn| row.child(btn))
                                        .when_some(downstream_btn, |row, btn| row.child(btn)),
                                ),
                        )
                        .child(meta.flex_none())
                        .child(self.inspector_markdown_preview(
                            "timeline-turn-preview",
                            preview_ix,
                            preview_body,
                        ))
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
                let msg_row = msg_ix.and_then(|ix| self.view.messages.get(ix));
                let fork_event_id = msg_ix
                    .and_then(|ix| self.events.get(ix))
                    .map(|e| e.id.to_string());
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

                let gate_body = msg_row.filter(|m| !m.body.trim().is_empty());
                let copy_payload =
                    gate_body.map(|m| (format!("gate-{}", gate.id), m.body.clone()));

                let mut card = widgets::session_card()
                    .id("timeline-inspector-card")
                    .w_full()
                    .overflow_hidden()
                    .gap_1p5();
                card = if gate_body.is_some() {
                    card.flex_1().min_h(px(160.0))
                } else {
                    card.flex_none()
                };

                Some(
                    card.child(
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
                            .child(self.inspector_actions(
                                "timeline-jump-gate-msg",
                                msg_ix,
                                fork_event_id,
                                copy_payload,
                                cx,
                            )),
                    )
                    .child(
                        div()
                            .flex_none()
                            .text_xs()
                            .text_color(theme::text_secondary())
                            .child(format!(
                                "{start_str} → {end_str} ({}) · {}{head_info}{files_info}",
                                format_span_duration(gate.duration_secs()),
                                gate.label
                            )),
                    )
                    .when_some(gate_body, |card, m| {
                        card.child(self.inspector_markdown_preview(
                            "timeline-gate-preview",
                            msg_ix.unwrap_or(gate.id),
                            &m.body,
                        ))
                    })
                    .into_any_element(),
                )
            }
            TimelineSelection::Event(ev_ix) => {
                let m = self.view.messages.get(ev_ix)?;
                let author = self.resolve_identity(&m.from);
                let time_full = m
                    .ts
                    .with_timezone(&chrono::Local)
                    .format("%Y-%m-%d %H:%M:%S")
                    .to_string();
                let fork_event_id = self.events.get(ev_ix).map(|e| e.id.to_string());
                let telemetry = format_usage_telemetry(Some(m), None);

                let copy_payload = (!m.body.trim().is_empty())
                    .then(|| (format!("event-{ev_ix}"), m.body.clone()));

                Some(
                    widgets::session_card()
                        .id("timeline-inspector-card")
                        .flex_1()
                        .min_h(px(160.0))
                        .w_full()
                        .overflow_hidden()
                        .gap_1p5()
                        .child(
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
                                        .gap_1p5()
                                        .child(
                                            div()
                                                .size(px(8.0))
                                                .rounded_full()
                                                .bg(author.color),
                                        )
                                        .child(
                                            div()
                                                .text_xs()
                                                .font_weight(gpui::FontWeight::BOLD)
                                                .text_color(theme::text())
                                                .child(format!(
                                                    "Event #{:02} · {}",
                                                    ev_ix + 1,
                                                    author.name
                                                )),
                                        )
                                        .child(
                                            div()
                                                .px_1p5()
                                                .py_0p5()
                                                .rounded_sm()
                                                .bg(theme::bg_elevated())
                                                .text_xs()
                                                .text_color(theme::text_muted())
                                                .child(m.kind_label),
                                        ),
                                )
                                .child(self.inspector_actions(
                                    "timeline-jump-msg",
                                    Some(ev_ix),
                                    fork_event_id,
                                    copy_payload,
                                    cx,
                                )),
                        )
                        .child(
                            h_flex()
                                .flex_none()
                                .items_center()
                                .gap_2()
                                .flex_wrap()
                                .child(
                                    div()
                                        .text_xs()
                                        .font_family(cx.theme().mono_font_family.clone())
                                        .text_color(theme::text_muted())
                                        .child(time_full),
                                )
                                .when_some(telemetry, |row, tok| {
                                    row.child(
                                        div()
                                            .text_xs()
                                            .font_family(cx.theme().mono_font_family.clone())
                                            .text_color(theme::accent())
                                            .child(format!("· {tok}")),
                                    )
                                }),
                        )
                        .child(self.inspector_markdown_preview(
                            "timeline-event-preview",
                            ev_ix,
                            &m.body,
                        ))
                        .into_any_element(),
                )
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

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
    fn timeline_renderer_is_display_only_and_uses_ssot_widgets() {
        let src = include_str!("timeline.rs");
        let prod = widgets::prod_code_only(src);
        let prod_with_strings = widgets::prod_code_with_strings(src);

        for banned in [
            "std::fs",
            "Command::new",
            "git_command",
            "read_workspace_file",
            "theme::field_base",
            "overflow_y_scrollbar",
            "max_h(px(120.0))",
            "max_h(px(420.0))",
            "IconName::Copy",
        ] {
            assert!(
                !prod.contains(banned),
                "render/timeline.rs must remain display-only, contrast-adaptive, and flex-bounded; found banned token `{banned}`"
            );
        }
        assert!(
            !prod_with_strings.contains(".child(\"×\")"),
            "render/timeline.rs must use vector IconName::Close rather than raw `×` glyph"
        );
        for required in [
            "theme::contrast_foreground_for_bg",
            "IconName::Close",
            "IconName::Play",
            "IconName::ArrowLeft",
            "IconName::ChevronLeft",
            "IconName::ChevronRight",
            "IconName::Minus",
            "IconName::Plus",
            "IconName::Redo",
            "handle_fork_field_command",
            "widgets::chip_button",
            "widgets::capsule_tab_bar",
            "widgets::capsule_tab_pill",
            "timeline_inspector_scroll",
            "Clipboard::new",
        ] {
            assert!(
                prod.contains(required),
                "render/timeline.rs must wire SSOT widget/icon/action `{required}`"
            );
        }
    }

    #[test]
    fn timeline_body_max_h_fits_content_and_clamps_for_inspector_flex() {
        // 1 lane, no gate -> clamped to minimum 140px
        assert_eq!(
            timeline_body_max_h(TimelineViewMode::Swimlanes, 1, false, 0),
            TIMELINE_SWIMLANES_MIN_H
        );
        // 2 lanes + gate -> compact 200px so inspector claims remaining bottom space
        assert_eq!(
            timeline_body_max_h(TimelineViewMode::Swimlanes, 2, true, 0),
            200.0
        );
        // Many lanes -> capped at 340px so Swimlanes scrolls and inspector stays roomy
        assert_eq!(
            timeline_body_max_h(TimelineViewMode::Swimlanes, 10, true, 0),
            TIMELINE_SWIMLANES_MAX_H
        );
        // Tasks feed: 1 row clamps to 140px, 3 rows fits ~230px, 20 rows caps at 320px
        assert_eq!(
            timeline_body_max_h(TimelineViewMode::Tasks, 0, false, 1),
            TIMELINE_TASKS_MIN_H
        );
        assert_eq!(
            timeline_body_max_h(TimelineViewMode::Tasks, 0, false, 3),
            230.0
        );
        assert_eq!(
            timeline_body_max_h(TimelineViewMode::Tasks, 0, false, 20),
            TIMELINE_TASKS_MAX_H
        );
    }

    #[test]
    fn timeline_cache_key_invalidates_on_inputs_and_refreshes_live_spans() {
        let t0 = chrono::Utc.timestamp_opt(1_700_000_000, 0).unwrap();
        let t1 = t0 + chrono::Duration::seconds(30);
        let t2 = t0 + chrono::Duration::seconds(75);

        let mut titles_a = std::collections::HashMap::new();
        titles_a.insert("a.md".to_string(), Some("Alpha".to_string()));
        titles_a.insert("b.md".to_string(), Some("Beta".to_string()));
        let mut titles_b = std::collections::HashMap::new();
        titles_b.insert("b.md".to_string(), Some("Beta".to_string()));
        titles_b.insert("a.md".to_string(), Some("Alpha".to_string()));

        let plan_v1 = ("plan.md".to_string(), "- [ ] Task 1".to_string());
        let plan_v2 = ("plan.md".to_string(), "- [x] Task 1".to_string());

        let k1 = compute_timeline_cache_key(&[], 0, &[], Some(&plan_v1), &titles_a);
        let k2 = compute_timeline_cache_key(&[], 0, &[], Some(&plan_v1), &titles_b);
        let k3 = compute_timeline_cache_key(&[], 0, &[], Some(&plan_v2), &titles_a);
        assert_eq!(k1, k2, "research title map insertion order must not bust cache");
        assert_ne!(k1, k3, "plan content update must invalidate cached timeline");

        let mut tl = SwarmTimeline {
            session_start: Some(t0),
            session_end: Some(t1),
            total_turns: 1,
            running_turns: 1,
            gate_running: 1,
            lanes: vec![crate::model::timeline::TimelineLane {
                quark: "alpha".into(),
                spans: vec![TimelineSpan {
                    id: 0,
                    quark: "alpha".into(),
                    from: "human".into(),
                    reply_to: None,
                    title: "Live work".into(),
                    raw_body: "Live work".into(),
                    start: t0,
                    end: t1,
                    status: TimelineSpanStatus::Running,
                    fresh_tokens: None,
                    message_ix: None,
                    dispatch_msg_ix: None,
                    event_id: None,
                    upstream_span_id: None,
                    downstream_span_id: None,
                    gate: None,
                }],
                total_turns: 1,
                active_turns: 1,
                total_duration_secs: 30.0,
                total_fresh_tokens: 0,
            }],
            gate_spans: vec![TimelineGateSpan {
                id: 0,
                quark: "alpha".into(),
                start: t0,
                end: t1,
                outcome: GateRunOutcome::Running,
                label: "gating".into(),
                head: None,
                files_changed: 0,
                message_ix: None,
            }],
            ..SwarmTimeline::default()
        };

        refresh_live_end_timestamps(&mut tl, t2);
        assert_eq!(tl.lanes[0].spans[0].end, t2);
        assert!((tl.lanes[0].total_duration_secs - 75.0).abs() < 1e-6);
        assert_eq!(tl.gate_spans[0].end, t2);
        assert_eq!(tl.session_end, Some(t2));
        assert!((tl.avg_turn_duration_secs.unwrap() - 75.0).abs() < 1e-6);
    }

    #[test]
    fn handoff_route_bar_labels_and_tooltips_surface_peer_replies() {
        assert_eq!(
            format_handoff_route("Agy", "Antigravity", Some("Agy")),
            "@Agy → @Antigravity ↪ @Agy"
        );
        assert_eq!(
            format_handoff_route("@human", "@Agy", None),
            "@human → @Agy"
        );

        assert_eq!(turn_bar_label(45.0, Some("Agy"), 0.05), None);
        assert_eq!(
            turn_bar_label(45.0, Some("Agy"), 0.12).as_deref(),
            Some("45s")
        );
        assert_eq!(
            turn_bar_label(45.0, Some("@Agy"), 0.20).as_deref(),
            Some("45s → Agy")
        );
        assert_eq!(turn_bar_label(45.0, None, 0.20).as_deref(), Some("45s"));

        assert_eq!(
            format_lane_subtitle(3, 0, 252.0, 84_200),
            "3t · 4m 12s · 84.2k tok"
        );
        assert_eq!(format_lane_subtitle(2, 1, 65.0, 0), "2t (1 live) · 1m 05s");

        assert_eq!(gate_bar_label("alpha", 12.0, 0.08), None);
        assert_eq!(gate_bar_label("alpha", 12.0, 0.15).as_deref(), Some("12s"));
        assert_eq!(
            gate_bar_label("alpha", 12.0, 0.30).as_deref(),
            Some("alpha · 12s")
        );

        let span = TimelineSpan {
            id: 1,
            quark: "antigravity".into(),
            from: "agy".into(),
            reply_to: Some("agy".into()),
            title: "Ship timeline consolidation".into(),
            raw_body: "Ship timeline consolidation".into(),
            start: chrono::Utc.timestamp_opt(1_700_000_000, 0).unwrap(),
            end: chrono::Utc.timestamp_opt(1_700_000_045, 0).unwrap(),
            status: TimelineSpanStatus::Completed,
            fresh_tokens: Some(12_500),
            message_ix: Some(2),
            dispatch_msg_ix: Some(1),
            event_id: Some("01TESTEVENT".into()),
            upstream_span_id: Some(0),
            downstream_span_id: Some(2),
            gate: Some(crate::model::timeline::GateBadge {
                outcome: GateRunOutcome::Passed,
                label: "passed".into(),
                duration_secs: Some(9.0),
                head: Some("deadbeef".into()),
                files_changed: 2,
            }),
        };
        let tip = format_turn_tooltip("Agy", "Antigravity", Some("Agy"), &span);
        assert!(tip.contains("Antigravity · Completed · 45s · 12.5k fresh tok"));
        assert!(tip.contains("Handoff: @Agy → @Antigravity ↪ @Agy"));
        assert!(tip.contains("Ship timeline consolidation"));
        assert!(tip.contains("Gate Passed: passed @deadbeef (9s)"));

        let gate = TimelineGateSpan {
            id: 0,
            quark: "alpha".into(),
            start: span.start,
            end: span.end,
            outcome: GateRunOutcome::Failed,
            label: "blocked".into(),
            head: Some("cafebabe".into()),
            files_changed: 3,
            message_ix: Some(2),
        };
        let gtip = format_gate_tooltip("Alpha", &gate);
        assert!(gtip.contains("Gate Failed · Alpha · 45s"));
        assert!(gtip.contains("blocked · @cafebabe · 3 file(s)"));

        // Ensure blended contrast resolves cleanly against actual track-composited colors
        // in both dark and Daylight Paper themes.
        let _guard = theme::lock_obsidian_theme();
        let dark_bg = theme::bg_surface_raised();
        assert_eq!(
            theme::contrast_foreground_for_bg(dark_bg),
            gpui::rgb(0xffffff).into()
        );
        assert_eq!(
            theme::contrast_foreground_for_bg(blend_rgba(theme::warning(), dark_bg, 0.72)),
            gpui::rgb(0x0f0f0f).into()
        );

        theme::set_active_preset(crate::config::ThemePreset::Daylight);
        let light_bg = theme::bg_surface_raised();
        assert_eq!(
            theme::contrast_foreground_for_bg(blend_rgba(theme::error(), light_bg, 0.68)),
            gpui::rgb(0x0f0f0f).into()
        );
        assert_eq!(
            theme::contrast_foreground_for_bg(theme::error()),
            gpui::rgb(0xffffff).into()
        );
    }

    #[test]
    fn minimap_bucketing_and_usage_telemetry_handle_edge_cases() {
        let t0 = chrono::Utc.timestamp_opt(1_700_000_000, 0).unwrap();
        let t1 = t0 + chrono::Duration::seconds(60);
        let t2 = t0 + chrono::Duration::seconds(120);

        let empty = SwarmTimeline::default();
        assert_eq!(minimap_bucket_counts(&empty, t2, 8), vec![0; 8]);
        assert_eq!(minimap_bucket_counts(&empty, t2, 0), Vec::<usize>::new());

        let timeline = SwarmTimeline {
            session_start: Some(t0),
            session_end: Some(t2),
            lanes: vec![crate::model::timeline::TimelineLane {
                quark: "alpha".into(),
                spans: vec![TimelineSpan {
                    id: 0,
                    quark: "alpha".into(),
                    from: "human".into(),
                    reply_to: None,
                    title: "Work".into(),
                    raw_body: "Work".into(),
                    start: t0,
                    end: t1,
                    status: TimelineSpanStatus::Completed,
                    fresh_tokens: Some(4_500),
                    message_ix: None,
                    dispatch_msg_ix: None,
                    event_id: None,
                    upstream_span_id: None,
                    downstream_span_id: None,
                    gate: None,
                }],
                total_turns: 1,
                active_turns: 0,
                total_duration_secs: 60.0,
                total_fresh_tokens: 4_500,
            }],
            ..SwarmTimeline::default()
        };

        let counts = minimap_bucket_counts(&timeline, t2, 8);
        assert_eq!(counts.len(), 8);
        assert!(counts[0] >= 1 && counts[3] >= 1);
        assert_eq!(counts[7], 0);

        assert_eq!(
            format_usage_telemetry(None, Some(12_500)).as_deref(),
            Some("12.5k fresh tok")
        );
        assert_eq!(format_usage_telemetry(None, None), None);

        let absent_usage_msg = crate::model::MessageRow {
            from: "alpha".into(),
            to: None,
            body: String::new(),
            kind_label: "message",
            usage: Some(hadron_lattice::Usage {
                context: None,
                spend: hadron_lattice::TokenSpend {
                    input: None,
                    output: None,
                    cache_read: None,
                    cache_write: None,
                },
                model: None,
                quota: Vec::new(),
            }),
            ts: t0,
            legacy_used_tokens: None,
            turn: None,
            severity: None,
            receipt: None,
        };
        assert_eq!(
            format_usage_telemetry(Some(&absent_usage_msg), None),
            None,
            "absent ACP spend fields must not render fabricated zeros"
        );
        assert_eq!(
            format_usage_telemetry(Some(&absent_usage_msg), Some(2_400)).as_deref(),
            Some("2.4k fresh tok")
        );

        let partial_usage_msg = crate::model::MessageRow {
            usage: Some(hadron_lattice::Usage {
                context: None,
                spend: hadron_lattice::TokenSpend {
                    input: Some(1_200),
                    output: None,
                    cache_read: Some(500),
                    cache_write: None,
                },
                model: None,
                quota: Vec::new(),
            }),
            ..absent_usage_msg
        };
        assert_eq!(
            format_usage_telemetry(Some(&partial_usage_msg), Some(9_999)).as_deref(),
            Some("In: 1.2k · Cache: 500")
        );
    }

    #[test]
    fn kpi_scope_tooltip_and_inspector_action_height_parity_preserve_compact_time_controls() {
        let vp = TimelineViewport {
            start: chrono::Utc.timestamp_opt(1_700_000_000, 0).unwrap(),
            end: chrono::Utc.timestamp_opt(1_700_000_120, 0).unwrap(),
        };
        assert_eq!(format_kpi_scope_tooltip(TimelineZoom::All, false, &vp), None);
        let tip_2m = format_kpi_scope_tooltip(TimelineZoom::Last2m, false, &vp).unwrap();
        assert!(tip_2m.starts_with("Scoped to Last 2m window ("));
        let tip_panned = format_kpi_scope_tooltip(TimelineZoom::Last30m, true, &vp).unwrap();
        assert!(tip_panned.starts_with("Scoped to Panned 30m window ("));

        // Verify KPI strip routes through viewport metrics, inspector action buttons share
        // TIMELINE_INSPECTOR_ACTION_H (22.0), and pan/zoom time-filter buttons remain compact.
        assert_eq!(TIMELINE_INSPECTOR_ACTION_H, 22.0);
        let src = include_str!("timeline.rs");
        let prod = widgets::prod_code_with_strings(src);

        let kpi_start = prod
            .find("fn timeline_kpi_strip(")
            .expect("timeline_kpi_strip must exist");
        let kpi_end = prod[kpi_start..]
            .find("fn timeline_axis_row(")
            .expect("timeline_axis_row must follow timeline_kpi_strip");
        let kpi_body = &prod[kpi_start..kpi_start + kpi_end];
        assert!(
            kpi_body.contains("timeline.metrics_for_viewport(viewport)"),
            "timeline_kpi_strip must compute KPIs from metrics_for_viewport"
        );
        assert!(
            !kpi_body.contains("timeline.total_turns")
                && !kpi_body.contains("timeline.peak_concurrency")
                && !kpi_body.contains("timeline.avg_turn_duration_secs")
                && !kpi_body.contains("timeline.gate_pass_rate_pct"),
            "timeline_kpi_strip must not read global session-wide KPI fields directly"
        );

        let actions_start = prod
            .find("fn inspector_actions(")
            .expect("inspector_actions must exist");
        let actions_end = prod[actions_start..]
            .find("fn inspector_markdown_preview(")
            .expect("inspector_markdown_preview must follow inspector_actions");
        let actions_body = &prod[actions_start..actions_start + actions_end];
        let close_pos = actions_body
            .find("\"timeline-close-inspector\"")
            .expect("timeline-close-inspector must exist");
        let close_block = &actions_body[close_pos..];
        assert!(
            close_block.contains(".h(px(TIMELINE_INSPECTOR_ACTION_H))")
                && close_block.contains(".w(px(TIMELINE_INSPECTOR_ACTION_H))")
                && close_block.contains(".justify_center()"),
            "timeline-close-inspector must match sibling TIMELINE_INSPECTOR_ACTION_H as a centered square"
        );
        assert!(
            actions_body.matches(".h(px(TIMELINE_INSPECTOR_ACTION_H))").count() >= 4,
            "Copy wrapper, Jump to Message, Fork Here, and Close must all share TIMELINE_INSPECTOR_ACTION_H"
        );

        let deck_start = prod
            .find("fn timeline_command_deck(")
            .expect("timeline_command_deck must exist");
        let deck_end = prod[deck_start..]
            .find("fn timeline_minimap(")
            .expect("timeline_minimap must follow timeline_command_deck");
        let deck_body = &prod[deck_start..deck_start + deck_end];
        for compact_id in [
            "\"timeline-pan-left\"",
            "\"timeline-pan-right\"",
            "\"timeline-zoom-out\"",
            "\"timeline-zoom-in\"",
        ] {
            assert!(
                deck_body.contains(compact_id),
                "timeline_command_deck must retain compact control {compact_id}"
            );
        }
        assert!(
            !deck_body.contains("TIMELINE_INSPECTOR_ACTION_H"),
            "time-filter pan/zoom buttons (<, >, +, -) must stay compact and not use TIMELINE_INSPECTOR_ACTION_H"
        );
    }
}
