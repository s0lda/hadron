//! Pure in-memory Swarm Execution Timeline projection (parallel swimlane Gantt).
//!
//! Derived strictly from `&[Event]`, `&[MessageRow]`, and in-memory live gate
//! heartbeats — zero GPUI dependencies and zero disk I/O so it compiles cleanly
//! in both headless and GUI builds and is exhaustively unit-tested.

use std::collections::{BTreeMap, HashMap};

use chrono::{DateTime, Duration, TimeZone, Utc};
use hadron_lattice::{Actor, Event, Kind, QuarkId, QuarkState};

use super::MessageRow;

/// Minimum visual bar width as a fraction of the viewport so sub-second turns
/// remain clickable and legible on long sessions.
pub const MIN_BAR_FRAC: f32 = 0.014;

/// Maximum characters kept in a single-line span title (UTF-8 char boundary safe).
const SPAN_TITLE_MAX_CHARS: usize = 96;

/// Maximum number of task/event rows rendered simultaneously in `TimelineViewMode::Tasks`
/// so multi-thousand-event sessions stay O(1) under Lavapipe.
pub const TIMELINE_LIST_WINDOW_SIZE: usize = 80;

/// Computes a bounded `[start, end)` window of at most `max_rows` items centered
/// around `active_ix` so `active_ix` always stays inside the rendered slice.
pub fn compute_list_window(
    total: usize,
    active_ix: usize,
    max_rows: usize,
) -> std::ops::Range<usize> {
    if total == 0 || max_rows == 0 {
        return 0..0;
    }
    if total <= max_rows {
        return 0..total;
    }
    let clamped_active = active_ix.min(total - 1);
    let half = max_rows / 2;
    let mut start = clamped_active.saturating_sub(half);
    let mut end = start.saturating_add(max_rows);
    if end > total {
        end = total;
        start = total.saturating_sub(max_rows);
    }
    start..end
}

/// View sub-mode inside `Mission > Timeline` (`Swimlanes` Gantt vs chronological `Tasks` handoff feed).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TimelineViewMode {
    #[default]
    Swimlanes,
    Tasks,
}

impl TimelineViewMode {
    pub const ALL: [Self; 2] = [Self::Swimlanes, Self::Tasks];

    pub fn label(self) -> &'static str {
        match self {
            Self::Swimlanes => "Swimlanes",
            Self::Tasks => "Tasks",
        }
    }
}

/// Zoom presets for the horizontal timeline axis (`All` | `30m` | `10m` | `5m` | `2m`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TimelineZoom {
    #[default]
    All,
    Last30m,
    Last10m,
    Last5m,
    Last2m,
}

impl TimelineZoom {
    pub const ALL: [TimelineZoom; 5] = [
        TimelineZoom::All,
        TimelineZoom::Last30m,
        TimelineZoom::Last10m,
        TimelineZoom::Last5m,
        TimelineZoom::Last2m,
    ];

    pub fn label(self) -> &'static str {
        match self {
            TimelineZoom::All => "All",
            TimelineZoom::Last30m => "30m",
            TimelineZoom::Last10m => "10m",
            TimelineZoom::Last5m => "5m",
            TimelineZoom::Last2m => "2m",
        }
    }

    pub fn window_secs(self) -> Option<i64> {
        match self {
            TimelineZoom::All => None,
            TimelineZoom::Last30m => Some(30 * 60),
            TimelineZoom::Last10m => Some(10 * 60),
            TimelineZoom::Last5m => Some(5 * 60),
            TimelineZoom::Last2m => Some(2 * 60),
        }
    }

    pub fn zoom_in(self) -> Self {
        match self {
            Self::All => Self::Last30m,
            Self::Last30m => Self::Last10m,
            Self::Last10m => Self::Last5m,
            Self::Last5m | Self::Last2m => Self::Last2m,
        }
    }

    pub fn zoom_out(self) -> Self {
        match self {
            Self::Last2m => Self::Last5m,
            Self::Last5m => Self::Last10m,
            Self::Last10m => Self::Last30m,
            Self::Last30m | Self::All => Self::All,
        }
    }

    pub fn can_zoom_in(self) -> bool {
        !matches!(self, Self::Last2m)
    }

    pub fn can_zoom_out(self) -> bool {
        !matches!(self, Self::All)
    }
}

/// Status filter presets for narrowing visible swimlanes and bars.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TimelineStatusFilter {
    #[default]
    All,
    Live,
    Issues,
}

impl TimelineStatusFilter {
    pub const ALL: [TimelineStatusFilter; 3] = [Self::All, Self::Live, Self::Issues];

    pub fn label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::Live => "Live",
            Self::Issues => "Issues",
        }
    }

    pub fn matches_span(self, status: TimelineSpanStatus) -> bool {
        match self {
            Self::All => true,
            Self::Live => status == TimelineSpanStatus::Running,
            Self::Issues => matches!(
                status,
                TimelineSpanStatus::Blocked | TimelineSpanStatus::Error
            ),
        }
    }

    pub fn matches_gate(self, outcome: GateRunOutcome) -> bool {
        match self {
            Self::All => true,
            Self::Live => outcome == GateRunOutcome::Running,
            Self::Issues => outcome == GateRunOutcome::Failed,
        }
    }
}

/// Terminal or in-flight status of a quark turn span.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TimelineSpanStatus {
    Running,
    Completed,
    Blocked,
    Error,
}

impl TimelineSpanStatus {
    pub fn label(self) -> &'static str {
        match self {
            Self::Running => "Running",
            Self::Completed => "Completed",
            Self::Blocked => "Blocked",
            Self::Error => "Error",
        }
    }

    pub fn is_terminal(self) -> bool {
        !matches!(self, Self::Running)
    }
}

/// Outcome of a merge-gate execution associated with a turn or live heartbeat.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GateRunOutcome {
    Passed,
    Failed,
    Running,
}

impl GateRunOutcome {
    pub fn label(self) -> &'static str {
        match self {
            Self::Passed => "Gate Passed",
            Self::Failed => "Gate Failed",
            Self::Running => "Gate Running",
        }
    }
}

/// Inline merge-gate summary attached to a completed turn span.
#[derive(Debug, Clone, PartialEq)]
pub struct GateBadge {
    pub outcome: GateRunOutcome,
    pub label: String,
    pub duration_secs: Option<f64>,
    pub head: Option<String>,
    pub files_changed: usize,
}

/// A single quark execution span plotted on its swimlane.
#[derive(Debug, Clone, PartialEq)]
pub struct TimelineSpan {
    pub id: usize,
    pub quark: String,
    pub from: String,
    /// Target quark addressed by the completing message (e.g., `@Antigravity` replying to `@Agy`).
    pub reply_to: Option<String>,
    pub title: String,
    /// Verbatim dispatch body retained for active plan/research retitling.
    pub raw_body: String,
    pub start: DateTime<Utc>,
    pub end: DateTime<Utc>,
    pub status: TimelineSpanStatus,
    pub fresh_tokens: Option<u64>,
    /// Index into `ChamberView::messages` (completion reply when finished, or
    /// the opening dispatch event while still running).
    pub message_ix: Option<usize>,
    /// Index into `ChamberView::messages` for the dispatch event that opened this turn.
    pub dispatch_msg_ix: Option<usize>,
    /// Event ULID string of `message_ix` for direct `/fork-field` / `Fork Here` invocation.
    pub event_id: Option<String>,
    /// Upstream span whose completion triggered this turn (e.g., peer reply or orchestrator dispatch).
    pub upstream_span_id: Option<usize>,
    /// First downstream span triggered by this turn's completion.
    pub downstream_span_id: Option<usize>,
    pub gate: Option<GateBadge>,
}

impl TimelineSpan {
    pub fn duration_secs(&self) -> f64 {
        (self.end - self.start).num_milliseconds().max(0) as f64 / 1000.0
    }
}

/// A merge-gate execution span rendered on the dedicated Merge Gate swimlane.
#[derive(Debug, Clone, PartialEq)]
pub struct TimelineGateSpan {
    pub id: usize,
    pub quark: String,
    pub start: DateTime<Utc>,
    pub end: DateTime<Utc>,
    pub outcome: GateRunOutcome,
    pub label: String,
    pub head: Option<String>,
    pub files_changed: usize,
    pub message_ix: Option<usize>,
}

impl TimelineGateSpan {
    pub fn duration_secs(&self) -> f64 {
        (self.end - self.start).num_milliseconds().max(0) as f64 / 1000.0
    }
}

/// One quark's horizontal swimlane containing chronologically ordered turn spans.
#[derive(Debug, Clone, PartialEq)]
pub struct TimelineLane {
    pub quark: String,
    pub spans: Vec<TimelineSpan>,
    pub total_turns: usize,
    pub active_turns: usize,
    pub total_duration_secs: f64,
    pub total_fresh_tokens: u64,
}

/// Which bar or historical event (if any) the user selected to inspect.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TimelineSelection {
    Turn(usize),
    Gate(usize),
    Event(usize),
}

/// Clamped horizontal time window for a given [`TimelineZoom`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TimelineViewport {
    pub start: DateTime<Utc>,
    pub end: DateTime<Utc>,
}

impl TimelineViewport {
    pub fn duration_ms(&self) -> i64 {
        (self.end - self.start).num_milliseconds().max(1)
    }

    /// True when `[span_start, span_end]` overlaps this viewport `[self.start, self.end]`.
    /// Single source of truth shared by `bar_fraction` and `SwarmTimeline::metrics_for_viewport`.
    pub fn overlaps(&self, span_start: DateTime<Utc>, span_end: DateTime<Utc>) -> bool {
        let clamped_end = span_end.max(span_start);
        clamped_end >= self.start && span_start <= self.end
    }

    /// Project `[span_start, span_end]` onto `(left_fraction, width_fraction)` within `[0.0, 1.0]`.
    /// Returns `None` when the span falls completely outside the zoomed viewport.
    pub fn bar_fraction(
        &self,
        span_start: DateTime<Utc>,
        span_end: DateTime<Utc>,
    ) -> Option<(f32, f32)> {
        if !self.overlaps(span_start, span_end) {
            return None;
        }
        let clamped_end = span_end.max(span_start);
        let total = self.duration_ms() as f64;
        let vis_start = span_start.max(self.start);
        let vis_end = clamped_end.min(self.end);
        let raw_left = ((vis_start - self.start).num_milliseconds().max(0) as f64 / total) as f32;
        let raw_width = ((vis_end - vis_start).num_milliseconds().max(0) as f64 / total) as f32;
        let width = raw_width.clamp(MIN_BAR_FRAC, 1.0);
        let left = raw_left.clamp(0.0, (1.0 - width).max(0.0));
        Some((left, width))
    }

    /// Project any timestamp onto `[0.0, 1.0]` when it falls within the visible viewport.
    pub fn ts_fraction(&self, ts: DateTime<Utc>) -> Option<f32> {
        if ts < self.start || ts > self.end {
            return None;
        }
        let frac = (ts - self.start).num_milliseconds().max(0) as f64 / self.duration_ms() as f64;
        Some((frac as f32).clamp(0.0, 1.0))
    }

    /// Project `now` onto `[0.0, 1.0]` when it falls within the visible viewport.
    pub fn now_fraction(&self, now: DateTime<Utc>) -> Option<f32> {
        self.ts_fraction(now)
    }

    /// Produce `count` evenly spaced `(fraction, formatted_clock)` axis ticks.
    pub fn tick_labels<Tz: TimeZone>(&self, count: usize, tz: &Tz) -> Vec<(f32, String)>
    where
        Tz::Offset: std::fmt::Display,
    {
        if count == 0 {
            return Vec::new();
        }
        if count == 1 {
            return vec![(0.0, self.start.with_timezone(tz).format("%H:%M:%S").to_string())];
        }
        let total_ms = self.duration_ms();
        let denom = (count - 1) as f64;
        (0..count)
            .map(|i| {
                let frac = i as f64 / denom;
                let offset_ms = (total_ms as f64 * frac).round() as i64;
                let ts = self.start + Duration::milliseconds(offset_ms);
                (
                    frac as f32,
                    ts.with_timezone(tz).format("%H:%M:%S").to_string(),
                )
            })
            .collect()
    }
}

/// Aggregate execution KPIs scoped to a specific [`TimelineViewport`] window.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TimelineWindowMetrics {
    pub total_turns: usize,
    pub running_turns: usize,
    pub completed_turns: usize,
    pub blocked_turns: usize,
    pub failed_turns: usize,
    pub peak_concurrency: usize,
    /// Fraction `[0.0, 1.0]` of active wall-clock time within the viewport where `>= 2` turns ran in parallel.
    pub parallel_overlap_ratio: f64,
    pub avg_turn_duration_secs: Option<f64>,
    pub gate_passed: usize,
    pub gate_failed: usize,
    pub gate_running: usize,
}

impl TimelineWindowMetrics {
    /// Gate pass percentage across finished gate runs overlapping the window (`passed / (passed + failed) * 100`).
    pub fn gate_pass_rate_pct(&self) -> Option<f64> {
        gate_pass_rate(self.gate_passed, self.gate_failed)
    }
}

fn gate_pass_rate(passed: usize, failed: usize) -> Option<f64> {
    let finished = passed + failed;
    if finished == 0 {
        None
    } else {
        Some((passed as f64 / finished as f64) * 100.0)
    }
}

/// Complete Swarm Execution Timeline projection ready for display-only rendering.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SwarmTimeline {
    pub lanes: Vec<TimelineLane>,
    pub gate_spans: Vec<TimelineGateSpan>,
    pub session_start: Option<DateTime<Utc>>,
    pub session_end: Option<DateTime<Utc>>,
    pub total_turns: usize,
    pub running_turns: usize,
    pub completed_turns: usize,
    pub blocked_turns: usize,
    pub failed_turns: usize,
    pub peak_concurrency: usize,
    /// Fraction `[0.0, 1.0]` of active wall-clock time where `>= 2` quark turns ran in parallel.
    pub parallel_overlap_ratio: f64,
    pub avg_turn_duration_secs: Option<f64>,
    pub gate_passed: usize,
    pub gate_failed: usize,
    pub gate_running: usize,
}

impl SwarmTimeline {
    /// Gate pass percentage across finished gate runs (`passed / (passed + failed) * 100`).
    pub fn gate_pass_rate_pct(&self) -> Option<f64> {
        gate_pass_rate(self.gate_passed, self.gate_failed)
    }

    /// Compute KPI metrics scoped strictly to turn and gate spans overlapping `viewport`.
    ///
    /// Concurrency (`peak_concurrency`, `parallel_overlap_ratio`) is computed on spans clipped
    /// to `[viewport.start, viewport.end]`, while `avg_turn_duration_secs` averages the actual
    /// durations of overlapping turns (preferring terminal turns when any exist in the window,
    /// falling back to running turns otherwise). For the full-session viewport (`TimelineZoom::All`),
    /// this matches the global [`SwarmTimeline`] aggregates.
    pub fn metrics_for_viewport(&self, viewport: &TimelineViewport) -> TimelineWindowMetrics {
        let mut clipped_intervals: Vec<(DateTime<Utc>, DateTime<Utc>)> = Vec::new();
        let mut total_turns = 0usize;
        let mut running_turns = 0usize;
        let mut completed_turns = 0usize;
        let mut blocked_turns = 0usize;
        let mut failed_turns = 0usize;
        let mut terminal_dur_sum = 0.0f64;
        let mut terminal_dur_count = 0usize;
        let mut all_dur_sum = 0.0f64;

        for lane in &self.lanes {
            for span in &lane.spans {
                if !viewport.overlaps(span.start, span.end) {
                    continue;
                }
                total_turns += 1;
                let dur = span.duration_secs();
                all_dur_sum += dur;
                match span.status {
                    TimelineSpanStatus::Running => running_turns += 1,
                    TimelineSpanStatus::Completed => {
                        completed_turns += 1;
                        terminal_dur_sum += dur;
                        terminal_dur_count += 1;
                    }
                    TimelineSpanStatus::Blocked => {
                        blocked_turns += 1;
                        terminal_dur_sum += dur;
                        terminal_dur_count += 1;
                    }
                    TimelineSpanStatus::Error => {
                        failed_turns += 1;
                        terminal_dur_sum += dur;
                        terminal_dur_count += 1;
                    }
                }
                let clamped_end = span.end.max(span.start);
                let clip_start = span.start.max(viewport.start);
                let clip_end = clamped_end.min(viewport.end);
                // Avoid widening a non-zero span that only grazes a viewport boundary
                // (`clip_start == clip_end`) into a synthetic 1ms interval that could
                // spuriously overlap a sequential neighbor starting/ending at that edge.
                if clip_end > clip_start || clamped_end == span.start {
                    clipped_intervals.push((clip_start, clip_end));
                }
            }
        }

        let (raw_peak_concurrency, parallel_overlap_ratio) =
            compute_concurrency_intervals(&clipped_intervals);
        let peak_concurrency = if total_turns > 0 {
            raw_peak_concurrency.max(1)
        } else {
            raw_peak_concurrency
        };

        let avg_turn_duration_secs = if terminal_dur_count > 0 {
            Some(terminal_dur_sum / terminal_dur_count as f64)
        } else if total_turns > 0 {
            Some(all_dur_sum / total_turns as f64)
        } else {
            None
        };

        let mut gate_passed = 0usize;
        let mut gate_failed = 0usize;
        let mut gate_running = 0usize;
        for gate in &self.gate_spans {
            if !viewport.overlaps(gate.start, gate.end) {
                continue;
            }
            match gate.outcome {
                GateRunOutcome::Passed => gate_passed += 1,
                GateRunOutcome::Failed => gate_failed += 1,
                GateRunOutcome::Running => gate_running += 1,
            }
        }

        TimelineWindowMetrics {
            total_turns,
            running_turns,
            completed_turns,
            blocked_turns,
            failed_turns,
            peak_concurrency,
            parallel_overlap_ratio,
            avg_turn_duration_secs,
            gate_passed,
            gate_failed,
            gate_running,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.lanes.is_empty() && self.gate_spans.is_empty()
    }

    pub fn turn_by_id(&self, id: usize) -> Option<&TimelineSpan> {
        self.lanes
            .iter()
            .flat_map(|lane| lane.spans.iter())
            .find(|span| span.id == id)
    }

    pub fn gate_by_id(&self, id: usize) -> Option<&TimelineGateSpan> {
        self.gate_spans.iter().find(|gate| gate.id == id)
    }

    /// Retitle any turn span whose dispatch names a task in `plan_path`, reusing
    /// [`super::tasks::plan_heading_for`] as the single source of truth.
    pub fn retitle_from_plan(&mut self, plan_path: &str, plan_headings: &[String]) {
        for lane in &mut self.lanes {
            for span in &mut lane.spans {
                if let Some(heading) =
                    super::tasks::plan_heading_for(&span.raw_body, plan_path, plan_headings)
                {
                    span.title = super::tasks::trim_title(heading);
                }
            }
        }
    }

    /// Retitle any turn span whose dispatch names `research_path`.
    pub fn retitle_from_research(&mut self, research_path: &str, research_title: &str) {
        let clean_title = super::tasks::trim_title(research_title);
        if clean_title.is_empty() {
            return;
        }
        for lane in &mut self.lanes {
            for span in &mut lane.spans {
                if let Some(named) = hadron_gluon::skills::research_ref(&span.raw_body) {
                    if super::tasks::file_name_of(&named)
                        == super::tasks::file_name_of(research_path)
                    {
                        span.title = clean_title.clone();
                    }
                }
            }
        }
    }

    /// Clamped `[session_start, session_end]` bounds (guaranteed `>= 10s` wide).
    pub fn session_bounds(&self, now: DateTime<Utc>) -> Option<(DateTime<Utc>, DateTime<Utc>)> {
        let sess_start = self.session_start?;
        let mut sess_end = self.session_end?;
        if self.running_turns > 0 || self.gate_running > 0 {
            sess_end = sess_end.max(now);
        }
        if sess_end <= sess_start {
            sess_end = sess_start + Duration::seconds(10);
        }
        Some((sess_start, sess_end))
    }

    /// Compute the clamped horizontal viewport for `zoom` anchored at `pan_end`
    /// (`None` = pinned to live `session_end`).
    pub fn viewport_at(
        &self,
        zoom: TimelineZoom,
        pan_end: Option<DateTime<Utc>>,
        now: DateTime<Utc>,
    ) -> Option<TimelineViewport> {
        let (sess_start, sess_end) = self.session_bounds(now)?;
        let (start, end) = match zoom.window_secs() {
            None => (sess_start, sess_end),
            Some(secs) => {
                let win_dur = Duration::seconds(secs);
                if sess_end - sess_start <= win_dur {
                    (sess_start, sess_end)
                } else {
                    let min_end = sess_start + win_dur;
                    let clamped_end = pan_end.unwrap_or(sess_end).clamp(min_end, sess_end);
                    let win_start = (clamped_end - win_dur).max(sess_start);
                    (win_start, clamped_end)
                }
            }
        };
        Some(TimelineViewport { start, end })
    }

    /// Compute the live-anchored horizontal viewport for `zoom`.
    pub fn viewport(&self, zoom: TimelineZoom, now: DateTime<Utc>) -> Option<TimelineViewport> {
        self.viewport_at(zoom, None, now)
    }

    /// Pan the zoomed viewport backward (`direction < 0`) or forward (`direction > 0`)
    /// by half of the active window width. Stepping backward from `All` automatically
    /// zooms into the widest preset smaller than the session; stepping past `sess_end`
    /// snaps cleanly back to Live (`None`).
    pub fn pan_step(
        &self,
        zoom: TimelineZoom,
        pan_end: Option<DateTime<Utc>>,
        direction: i8,
        now: DateTime<Utc>,
    ) -> (TimelineZoom, Option<DateTime<Utc>>) {
        let Some((sess_start, sess_end)) = self.session_bounds(now) else {
            return (zoom, None);
        };
        let eff_zoom = if zoom == TimelineZoom::All {
            if direction >= 0 {
                return (TimelineZoom::All, None);
            }
            let total_secs = (sess_end - sess_start).num_seconds();
            TimelineZoom::ALL
                .into_iter()
                .skip(1)
                .find(|z| z.window_secs().is_some_and(|w| w < total_secs))
                .unwrap_or(TimelineZoom::Last2m)
        } else {
            zoom
        };
        let Some(secs) = eff_zoom.window_secs() else {
            return (eff_zoom, None);
        };
        let win_dur = Duration::seconds(secs);
        if sess_end - sess_start <= win_dur {
            return (eff_zoom, None);
        }
        let min_end = sess_start + win_dur;
        let cur_end = pan_end.unwrap_or(sess_end).clamp(min_end, sess_end);
        let step_ms = ((secs * 1000) / 2).max(1_000);
        let delta = if direction < 0 {
            -Duration::milliseconds(step_ms)
        } else {
            Duration::milliseconds(step_ms)
        };
        let target_end = cur_end + delta;
        if target_end >= sess_end {
            (eff_zoom, None)
        } else {
            (eff_zoom, Some(target_end.max(min_end)))
        }
    }

    /// Center a zoomed viewport around `target`, returning `None` when the centered
    /// window reaches `session_end` (Live) or when `zoom == TimelineZoom::All`.
    pub fn center_on_ts(
        &self,
        zoom: TimelineZoom,
        target: DateTime<Utc>,
        now: DateTime<Utc>,
    ) -> Option<DateTime<Utc>> {
        let (sess_start, sess_end) = self.session_bounds(now)?;
        let secs = zoom.window_secs()?;
        let win_dur = Duration::seconds(secs);
        if sess_end - sess_start <= win_dur {
            return None;
        }
        let desired_end = target + Duration::seconds(secs / 2);
        if desired_end >= sess_end {
            None
        } else {
            Some(desired_end.max(sess_start + win_dur))
        }
    }

    /// Project the active viewport `[vp.start, vp.end]` onto `(left, width)` in `[0.0, 1.0]`
    /// of the full session bounds for the minimap scrubber bar.
    pub fn window_slice_fractions(
        &self,
        vp: &TimelineViewport,
        now: DateTime<Utc>,
    ) -> Option<(f32, f32)> {
        let (sess_start, sess_end) = self.session_bounds(now)?;
        let full = TimelineViewport {
            start: sess_start,
            end: sess_end,
        };
        full.bar_fraction(vp.start, vp.end)
    }

    /// Convert a `[0.0, 1.0]` minimap click fraction back into a session timestamp.
    pub fn ts_at_session_fraction(&self, frac: f32, now: DateTime<Utc>) -> Option<DateTime<Utc>> {
        let (sess_start, sess_end) = self.session_bounds(now)?;
        let total_ms = (sess_end - sess_start).num_milliseconds().max(1);
        let clamped = frac.clamp(0.0, 1.0) as f64;
        Some(sess_start + Duration::milliseconds((total_ms as f64 * clamped).round() as i64))
    }

    /// All turn and gate items ordered chronologically for time-travel stepping.
    pub fn ordered_items(&self) -> Vec<(DateTime<Utc>, TimelineSelection)> {
        let mut items: Vec<(DateTime<Utc>, u8, usize, TimelineSelection)> = Vec::new();
        for lane in &self.lanes {
            for span in &lane.spans {
                items.push((span.start, 0, span.id, TimelineSelection::Turn(span.id)));
            }
        }
        for gate in &self.gate_spans {
            items.push((gate.start, 1, gate.id, TimelineSelection::Gate(gate.id)));
        }
        items.sort_by_key(|(ts, kind_rank, id, _)| (*ts, *kind_rank, *id));
        items.into_iter().map(|(ts, _, _, sel)| (ts, sel)).collect()
    }

    pub fn first_selection(&self) -> Option<(TimelineSelection, DateTime<Utc>)> {
        self.ordered_items().first().map(|(ts, sel)| (*sel, *ts))
    }

    pub fn last_selection(&self) -> Option<(TimelineSelection, DateTime<Utc>)> {
        self.ordered_items().last().map(|(ts, sel)| (*sel, *ts))
    }

    /// Step backward (`delta < 0`) or forward (`delta > 0`) through chronological
    /// turns and merge-gate runs.
    pub fn step_selection(
        &self,
        current: Option<TimelineSelection>,
        delta: i32,
    ) -> Option<(TimelineSelection, DateTime<Utc>)> {
        let items = self.ordered_items();
        if items.is_empty() {
            return None;
        }
        let target_ix = match current.and_then(|sel| items.iter().position(|(_, s)| *s == sel)) {
            Some(ix) => {
                let next = (ix as isize + delta as isize).clamp(0, (items.len() - 1) as isize);
                next as usize
            }
            None => {
                if delta < 0 {
                    items.len() - 1
                } else {
                    0
                }
            }
        };
        let (ts, sel) = items[target_ix];
        Some((sel, ts))
    }

    /// Resolve a historical event timestamp (e.g. from `/replay <id>`) to the matching
    /// [`TimelineSelection`] — preferring the owning turn or gate bar and falling back
    /// to [`TimelineSelection::Event`] when the event is a non-turn message or status.
    pub fn resolve_event_selection(
        &self,
        events: &[Event],
        target_ts: DateTime<Utc>,
    ) -> Option<(TimelineSelection, DateTime<Utc>)> {
        let ev_ix = events
            .iter()
            .rposition(|e| e.ts == target_ts)
            .or_else(|| events.iter().rposition(|e| e.ts <= target_ts))?;
        let ts = events[ev_ix].ts;
        if let Some(span) = self.lanes.iter().flat_map(|l| l.spans.iter()).find(|s| {
            s.message_ix == Some(ev_ix) || s.dispatch_msg_ix == Some(ev_ix)
        }) {
            return Some((TimelineSelection::Turn(span.id), ts));
        }
        if let Some(gate) = self.gate_spans.iter().find(|g| g.message_ix == Some(ev_ix)) {
            return Some((TimelineSelection::Gate(gate.id), ts));
        }
        Some((TimelineSelection::Event(ev_ix), ts))
    }
}

struct PendingTurn {
    quark: String,
    from: String,
    title: String,
    raw_body: String,
    start: DateTime<Utc>,
    req_ix: usize,
    dispatch_msg_ix: usize,
    trigger_event_ids: Vec<String>,
}

/// Project in-memory field events, projected message rows, and active gate heartbeats
/// into a [`SwarmTimeline`].
pub fn project_swarm_timeline(
    events: &[Event],
    messages: &[MessageRow],
    live_gates: &[hadron_lattice::live::Activity],
    now: DateTime<Utc>,
) -> SwarmTimeline {
    let mut pending: Vec<PendingTurn> = Vec::new();
    // Map `(event_id, target_quark)` -> index in `pending` so a multi-mention message
    // fanning out to `@alpha` and `@beta` never collides their `Kind::Assign` records.
    let mut by_event_and_quark: HashMap<(String, String), usize> = HashMap::new();

    for (ev_ix, e) in events.iter().enumerate() {
        if !hadron_gluon::router::is_turn_request(e) {
            continue;
        }
        let Some(to) = &e.to else {
            continue;
        };
        let to_str = to.as_str().to_string();

        if let Kind::Assign { task, .. } = &e.kind {
            if let Some(ans) = &e.answers {
                if let Some(&ix) = by_event_and_quark.get(&(ans.to_string(), to_str.clone())) {
                    pending[ix].title = extract_span_title(task);
                    pending[ix].raw_body = task.clone();
                    pending[ix].start = pending[ix].start.max(e.ts);
                    pending[ix].req_ix = ev_ix;
                    pending[ix].trigger_event_ids.push(e.id.to_string());
                    by_event_and_quark.insert((e.id.to_string(), to_str), ix);
                    continue;
                }
            }
        }

        let Some(raw) = raw_request_text(&e.kind) else {
            continue;
        };
        let title = extract_span_title(raw);
        if title.is_empty() {
            continue;
        }

        let ix = pending.len();
        by_event_and_quark.insert((e.id.to_string(), to_str.clone()), ix);
        let mut trigger_event_ids = vec![e.id.to_string()];
        if matches!(e.kind, Kind::Assign { .. }) {
            if let Some(ans) = &e.answers {
                let ans_str = ans.to_string();
                by_event_and_quark.insert((ans_str.clone(), to_str.clone()), ix);
                trigger_event_ids.push(ans_str);
            }
        }

        pending.push(PendingTurn {
            quark: to_str,
            from: actor_label(&e.from),
            title,
            raw_body: raw.to_string(),
            start: e.ts,
            req_ix: ev_ix,
            dispatch_msg_ix: ev_ix,
            trigger_event_ids,
        });
    }

    struct BuiltSpan {
        span: TimelineSpan,
        trigger_event_ids: Vec<String>,
        completion_event_id: Option<String>,
    }

    let mut built_spans: Vec<BuiltSpan> = Vec::with_capacity(pending.len());
    let mut gate_spans: Vec<TimelineGateSpan> = Vec::new();
    let mut covered_completions: std::collections::HashSet<usize> = std::collections::HashSet::new();

    for turn in pending {
        let req = &events[turn.req_ix];
        let target = QuarkId::new(&turn.quark);
        let completion = find_completion_with_index(&events[turn.req_ix + 1..], req, &target)
            .map(|(rel_ix, ev)| (turn.req_ix + 1 + rel_ix, ev));

        let (end, status, fresh_tokens, message_ix, reply_to, event_id, completion_event_id, gate_badge) =
            match completion {
                Some((comp_ix, comp_ev)) => {
                    covered_completions.insert(comp_ix);
                    let end = comp_ev.ts.max(turn.start);
                    let status = completion_status(&comp_ev.kind);
                    let fresh_tokens =
                        resolve_turn_fresh_tokens(events, messages, turn.req_ix, comp_ix, &turn.quark);
                    let reply_to = comp_ev.to.as_ref().map(|q| q.as_str().to_string());
                    let comp_id = comp_ev.id.to_string();
                    let gate_badge = extract_gate_badge(
                        messages.get(comp_ix),
                        comp_ev,
                        &turn.quark,
                        turn.start,
                        end,
                        comp_ix,
                        &mut gate_spans,
                    );
                    (
                        end,
                        status,
                        fresh_tokens,
                        Some(comp_ix),
                        reply_to,
                        Some(comp_id.clone()),
                        Some(comp_id),
                        gate_badge,
                    )
                }
                None => (
                    now.max(turn.start),
                    TimelineSpanStatus::Running,
                    None,
                    Some(turn.dispatch_msg_ix),
                    None,
                    events.get(turn.dispatch_msg_ix).map(|e| e.id.to_string()),
                    None,
                    None,
                ),
            };

        let id = built_spans.len();
        built_spans.push(BuiltSpan {
            span: TimelineSpan {
                id,
                quark: turn.quark,
                from: turn.from,
                reply_to,
                title: turn.title,
                raw_body: turn.raw_body,
                start: turn.start,
                end,
                status,
                fresh_tokens,
                message_ix,
                dispatch_msg_ix: Some(turn.dispatch_msg_ix),
                event_id,
                upstream_span_id: None,
                downstream_span_id: None,
                gate: gate_badge,
            },
            trigger_event_ids: turn.trigger_event_ids,
            completion_event_id,
        });
    }

    // Fallback: capture `Status(Excited)` turns that had no preceding `is_turn_request`
    // (e.g. minimal logs or synthetic replays) without duplicating already-paired turns.
    for (ev_ix, e) in events.iter().enumerate() {
        let (Actor::Quark(q), Kind::Status { state: QuarkState::Excited }) = (&e.from, &e.kind)
        else {
            continue;
        };
        let q_str = q.as_str();
        let already_covered = built_spans
            .iter()
            .any(|b| b.span.quark == q_str && b.span.start <= e.ts && e.ts <= b.span.end);
        if already_covered {
            continue;
        }
        let target = QuarkId::new(q_str);
        let completion = events[ev_ix + 1..]
            .iter()
            .enumerate()
            .find(|(rel_ix, cand)| {
                let abs_ix = ev_ix + 1 + *rel_ix;
                !covered_completions.contains(&abs_ix)
                    && hadron_gluon::router::is_turn_completion(cand, &target)
            })
            .map(|(rel_ix, ev)| (ev_ix + 1 + rel_ix, ev));

        let (end, status, fresh_tokens, message_ix, reply_to, event_id, completion_event_id, title, gate_badge) =
            match completion {
                Some((comp_ix, comp_ev)) => {
                    covered_completions.insert(comp_ix);
                    let end = comp_ev.ts.max(e.ts);
                    let status = completion_status(&comp_ev.kind);
                    let fresh_tokens =
                        resolve_turn_fresh_tokens(events, messages, ev_ix, comp_ix, q_str);
                    let reply_to = comp_ev.to.as_ref().map(|t| t.as_str().to_string());
                    let comp_id = comp_ev.id.to_string();
                    let title = match &comp_ev.kind {
                        Kind::Message { body } => extract_span_title(body),
                        _ => format!("Turn ({})", status.label()),
                    };
                    let gate_badge = extract_gate_badge(
                        messages.get(comp_ix),
                        comp_ev,
                        q_str,
                        e.ts,
                        end,
                        comp_ix,
                        &mut gate_spans,
                    );
                    (
                        end,
                        status,
                        fresh_tokens,
                        Some(comp_ix),
                        reply_to,
                        Some(comp_id.clone()),
                        Some(comp_id),
                        title,
                        gate_badge,
                    )
                }
                None => (
                    now.max(e.ts),
                    TimelineSpanStatus::Running,
                    None,
                    Some(ev_ix),
                    None,
                    Some(e.id.to_string()),
                    None,
                    "Active turn".to_string(),
                    None,
                ),
            };

        let id = built_spans.len();
        built_spans.push(BuiltSpan {
            span: TimelineSpan {
                id,
                quark: q_str.to_string(),
                from: "gluon".to_string(),
                reply_to,
                title,
                raw_body: String::new(),
                start: e.ts,
                end,
                status,
                fresh_tokens,
                message_ix,
                dispatch_msg_ix: Some(ev_ix),
                event_id,
                upstream_span_id: None,
                downstream_span_id: None,
                gate: gate_badge,
            },
            trigger_event_ids: vec![e.id.to_string()],
            completion_event_id,
        });
    }

    // Add currently running live merge-gate heartbeats (pure over in-memory slice).
    for act in live_gates {
        let start = act.started.unwrap_or(act.at);
        let end = now.max(start);
        let id = gate_spans.len();
        gate_spans.push(TimelineGateSpan {
            id,
            quark: act.quark.as_str().to_string(),
            start,
            end,
            outcome: GateRunOutcome::Running,
            label: extract_span_title(&act.detail),
            head: None,
            files_changed: 0,
            message_ix: None,
        });
    }

    // Sort spans chronologically and assign stable sequential IDs.
    built_spans.sort_by_key(|b| (b.span.start, b.span.end, b.span.quark.clone()));
    for (ix, built) in built_spans.iter_mut().enumerate() {
        built.span.id = ix;
    }

    // Link handoff chains (`@Antigravity` reply -> `@Agy` turn, `@Agy` dispatch -> `@Antigravity` turn).
    let mut comp_id_to_span: HashMap<String, usize> = HashMap::new();
    for built in &built_spans {
        if let Some(cid) = &built.completion_event_id {
            comp_id_to_span.insert(cid.clone(), built.span.id);
        }
    }
    let mut link_pairs: Vec<(usize, usize)> = Vec::new();
    for (child_ix, built) in built_spans.iter().enumerate() {
        let parent_ix = built
            .trigger_event_ids
            .iter()
            .find_map(|tid| comp_id_to_span.get(tid).copied())
            .filter(|&pid| pid != child_ix)
            .or_else(|| {
                let from = &built.span.from;
                if from == "human" || from == "gluon" {
                    return None;
                }
                built_spans[..child_ix].iter().rev().find_map(|cand| {
                    let delta = (built.span.start - cand.span.end).num_seconds();
                    if cand.span.quark == *from
                        && cand.span.reply_to.as_deref() == Some(built.span.quark.as_str())
                        && (0..=60).contains(&delta)
                    {
                        Some(cand.span.id)
                    } else {
                        None
                    }
                })
            });
        if let Some(pid) = parent_ix {
            link_pairs.push((pid, child_ix));
        }
    }
    for (parent_ix, child_ix) in link_pairs {
        built_spans[child_ix].span.upstream_span_id = Some(parent_ix);
        if built_spans[parent_ix].span.downstream_span_id.is_none() {
            built_spans[parent_ix].span.downstream_span_id = Some(child_ix);
        }
    }

    let raw_spans: Vec<TimelineSpan> = built_spans.into_iter().map(|b| b.span).collect();
    gate_spans.sort_by_key(|g| (g.start, g.end, g.quark.clone()));
    for (ix, gate) in gate_spans.iter_mut().enumerate() {
        gate.id = ix;
    }

    // Compute concurrency & parallel overlap via exact sweep-line over turn spans.
    let (peak_concurrency, parallel_overlap_ratio) = compute_concurrency_metrics(&raw_spans);

    // Compute session bounds and aggregate counters.
    let mut session_start: Option<DateTime<Utc>> = None;
    let mut session_end: Option<DateTime<Utc>> = None;
    let mut running_turns = 0usize;
    let mut completed_turns = 0usize;
    let mut blocked_turns = 0usize;
    let mut failed_turns = 0usize;
    let mut terminal_dur_sum = 0.0f64;
    let mut terminal_dur_count = 0usize;
    let mut all_dur_sum = 0.0f64;

    // Preserve deterministic first-appearance order for lanes.
    let mut lane_order: Vec<String> = Vec::new();
    let mut lane_map: BTreeMap<String, Vec<TimelineSpan>> = BTreeMap::new();

    for span in &raw_spans {
        session_start = Some(session_start.map_or(span.start, |s| s.min(span.start)));
        session_end = Some(session_end.map_or(span.end, |e| e.max(span.end)));
        let dur = span.duration_secs();
        all_dur_sum += dur;
        match span.status {
            TimelineSpanStatus::Running => running_turns += 1,
            TimelineSpanStatus::Completed => {
                completed_turns += 1;
                terminal_dur_sum += dur;
                terminal_dur_count += 1;
            }
            TimelineSpanStatus::Blocked => {
                blocked_turns += 1;
                terminal_dur_sum += dur;
                terminal_dur_count += 1;
            }
            TimelineSpanStatus::Error => {
                failed_turns += 1;
                terminal_dur_sum += dur;
                terminal_dur_count += 1;
            }
        }
        if !lane_map.contains_key(&span.quark) {
            lane_order.push(span.quark.clone());
        }
        lane_map.entry(span.quark.clone()).or_default().push(span.clone());
    }

    let mut gate_passed = 0usize;
    let mut gate_failed = 0usize;
    let mut gate_running = 0usize;
    for gate in &gate_spans {
        session_start = Some(session_start.map_or(gate.start, |s| s.min(gate.start)));
        session_end = Some(session_end.map_or(gate.end, |e| e.max(gate.end)));
        match gate.outcome {
            GateRunOutcome::Passed => gate_passed += 1,
            GateRunOutcome::Failed => gate_failed += 1,
            GateRunOutcome::Running => gate_running += 1,
        }
    }

    let total_turns = raw_spans.len();
    let avg_turn_duration_secs = if terminal_dur_count > 0 {
        Some(terminal_dur_sum / terminal_dur_count as f64)
    } else if total_turns > 0 {
        Some(all_dur_sum / total_turns as f64)
    } else {
        None
    };

    let lanes = lane_order
        .into_iter()
        .filter_map(|quark| {
            let spans = lane_map.remove(&quark)?;
            let total_turns = spans.len();
            let active_turns = spans
                .iter()
                .filter(|s| s.status == TimelineSpanStatus::Running)
                .count();
            let total_duration_secs = spans.iter().map(TimelineSpan::duration_secs).sum();
            let total_fresh_tokens = spans.iter().filter_map(|s| s.fresh_tokens).sum();
            Some(TimelineLane {
                quark,
                spans,
                total_turns,
                active_turns,
                total_duration_secs,
                total_fresh_tokens,
            })
        })
        .collect();

    SwarmTimeline {
        lanes,
        gate_spans,
        session_start,
        session_end,
        total_turns,
        running_turns,
        completed_turns,
        blocked_turns,
        failed_turns,
        peak_concurrency,
        parallel_overlap_ratio,
        avg_turn_duration_secs,
        gate_passed,
        gate_failed,
        gate_running,
    }
}

/// Exact sweep-line over turn spans computing `(peak_concurrency, parallel_overlap_ratio)`.
/// End events sort BEFORE start events at the exact same timestamp (`-1 < +1`) so
/// sequential back-to-back turns sharing a boundary timestamp do not inflate concurrency.
fn compute_concurrency_metrics(spans: &[TimelineSpan]) -> (usize, f64) {
    let intervals: Vec<(DateTime<Utc>, DateTime<Utc>)> =
        spans.iter().map(|span| (span.start, span.end)).collect();
    compute_concurrency_intervals(&intervals)
}

fn compute_concurrency_intervals(intervals: &[(DateTime<Utc>, DateTime<Utc>)]) -> (usize, f64) {
    if intervals.is_empty() {
        return (0, 0.0);
    }

    let mut edges: Vec<(DateTime<Utc>, i32)> = Vec::with_capacity(intervals.len() * 2);
    for &(start, raw_end) in intervals {
        let end = raw_end.max(start);
        // Zero-duration completed turns still represent 1 unit of peak concurrency,
        // so give them at least 1ms for sweep-line ordering without altering display.
        let eff_end = if end == start {
            start + Duration::milliseconds(1)
        } else {
            end
        };
        edges.push((start, 1));
        edges.push((eff_end, -1));
    }
    edges.sort_by_key(|(ts, delta)| (*ts, *delta));

    let mut active: i32 = 0;
    let mut peak: usize = 0;
    let mut any_active_ms: i64 = 0;
    let mut multi_active_ms: i64 = 0;
    let mut prev_ts: Option<DateTime<Utc>> = None;

    for (ts, delta) in edges {
        if let Some(prev) = prev_ts {
            let dt = (ts - prev).num_milliseconds().max(0);
            if dt > 0 {
                if active >= 1 {
                    any_active_ms += dt;
                }
                if active >= 2 {
                    multi_active_ms += dt;
                }
            }
        }
        active += delta;
        if active > 0 {
            peak = peak.max(active as usize);
        }
        prev_ts = Some(ts);
    }

    let overlap_ratio = if any_active_ms > 0 {
        (multi_active_ms as f64 / any_active_ms as f64).clamp(0.0, 1.0)
    } else {
        0.0
    };
    (peak, overlap_ratio)
}

/// Mirror `hadron_gluon::router::request_completion` while also returning the relative
/// index inside `tail` so callers can link directly to `ChamberView::messages[ix]`.
fn find_completion_with_index<'a>(
    tail: &'a [Event],
    request: &Event,
    target: &QuarkId,
) -> Option<(usize, &'a Event)> {
    let matched = hadron_gluon::router::request_completion(tail, request, target)?;
    let matched_ptr = matched as *const Event;
    tail.iter()
        .enumerate()
        .find(|(_, e)| std::ptr::eq(*e, matched_ptr))
}

fn completion_status(kind: &Kind) -> TimelineSpanStatus {
    match kind {
        Kind::Status { state: QuarkState::Error } => TimelineSpanStatus::Error,
        Kind::Status { state: QuarkState::Blocked | QuarkState::Waiting } => {
            TimelineSpanStatus::Blocked
        }
        _ => TimelineSpanStatus::Completed,
    }
}

fn resolve_turn_fresh_tokens(
    events: &[Event],
    messages: &[MessageRow],
    req_ix: usize,
    comp_ix: usize,
    quark: &str,
) -> Option<u64> {
    if let Some(row) = messages.get(comp_ix) {
        if let Some(fresh) = row.usage.as_ref().and_then(|u| u.spend.fresh()) {
            return Some(fresh as u64);
        }
        if let Some(legacy) = row.legacy_used_tokens {
            return Some(legacy as u64);
        }
    }
    let comp_turn = events.get(comp_ix).and_then(|e| e.turn);
    for e in events[req_ix..=comp_ix].iter().rev() {
        if !matches!(&e.from, Actor::Quark(q) if q.as_str() == quark) {
            continue;
        }
        if let (Some(ct), Some(et)) = (comp_turn, e.turn) {
            if ct != et {
                continue;
            }
        }
        if let Some(fresh) = e.usage.as_ref().and_then(|u| u.spend.fresh()) {
            return Some(fresh as u64);
        }
        if let Kind::EnergyReport { used_tokens } = e.kind {
            return Some(used_tokens as u64);
        }
    }
    None
}

fn extract_gate_badge(
    msg_row: Option<&MessageRow>,
    comp_ev: &Event,
    quark: &str,
    turn_start: DateTime<Utc>,
    turn_end: DateTime<Utc>,
    comp_ix: usize,
    gate_spans: &mut Vec<TimelineGateSpan>,
) -> Option<GateBadge> {
    let receipt = msg_row
        .and_then(|r| r.receipt.as_ref())
        .or(comp_ev.receipt.as_ref())?;
    let outcome = if receipt.gate.is_passed() {
        GateRunOutcome::Passed
    } else if receipt.gate.is_blocked() {
        GateRunOutcome::Failed
    } else {
        return None;
    };

    let label = receipt.gate.display_label().into_owned();
    let files_changed = receipt.files.len() + receipt.extra_files;
    let dur_secs = receipt.gate_secs.filter(|s| s.is_finite() && *s > 0.0);
    let span_secs = dur_secs.unwrap_or(1.0).max(0.5);
    let gate_start = (turn_end - Duration::milliseconds((span_secs * 1000.0).round() as i64))
        .max(turn_start);
    let id = gate_spans.len();
    gate_spans.push(TimelineGateSpan {
        id,
        quark: quark.to_string(),
        start: gate_start,
        end: turn_end,
        outcome,
        label: label.clone(),
        head: receipt.head.clone(),
        files_changed,
        message_ix: Some(comp_ix),
    });

    Some(GateBadge {
        outcome,
        label,
        duration_secs: dur_secs,
        head: receipt.head.clone(),
        files_changed,
    })
}

fn raw_request_text(kind: &Kind) -> Option<&str> {
    match kind {
        Kind::Message { body } => Some(body.as_str()),
        Kind::Assign { task, .. } => Some(task.as_str()),
        _ => None,
    }
}

fn actor_label(a: &Actor) -> String {
    match a {
        Actor::Human => "human".to_string(),
        Actor::Gluon => "gluon".to_string(),
        Actor::Quark(q) => q.as_str().to_string(),
    }
}

fn extract_span_title(raw: &str) -> String {
    let stripped = super::tasks::strip_dispatch_scaffolding(raw);
    let source = if stripped.is_empty() { raw } else { &stripped };
    let first_non_empty = source
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or("");
    let collapsed = first_non_empty.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut chars = collapsed.chars();
    let clipped: String = chars.by_ref().take(SPAN_TITLE_MAX_CHARS).collect();
    if chars.next().is_some() {
        format!("{clipped}…")
    } else {
        clipped
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::project;
    use hadron_lattice::{GateVerdict, TokenSpend, Usage, WorkerReceipt};

    fn ts(secs: i64) -> DateTime<Utc> {
        Utc.timestamp_opt(1_700_000_000 + secs, 0).unwrap()
    }

    fn ev_at(
        secs: i64,
        from: Actor,
        to: Option<&str>,
        kind: Kind,
    ) -> Event {
        let mut e = Event::new(from, to.map(QuarkId::new), kind);
        e.ts = ts(secs);
        e
    }

    #[test]
    fn pairs_concurrent_waves_and_computes_peak_concurrency_and_overlap() {
        // Wave: human dispatches alpha and beta at t=0; alpha runs [0, 60], beta runs [10, 40].
        // Active total: 60s; parallel (>=2): [10, 40] = 30s -> overlap_ratio = 0.5, peak = 2.
        let mut req_a = ev_at(
            0,
            Actor::Human,
            Some("alpha"),
            Kind::Assign {
                task: "Implement timeline projection".into(),
                invariants: vec![],
            },
        );
        let mut req_b = ev_at(
            10,
            Actor::Human,
            Some("beta"),
            Kind::Assign {
                task: "Implement templates".into(),
                invariants: vec![],
            },
        );
        let req_a_id = req_a.id;
        let req_b_id = req_b.id;

        let mut reply_b = ev_at(
            40,
            Actor::Quark(QuarkId::new("beta")),
            None,
            Kind::Message {
                body: "Templates done".into(),
            },
        );
        reply_b.answers = Some(req_b_id);
        reply_b.usage = Some(Usage {
            spend: TokenSpend {
                input: Some(1200),
                output: Some(300),
                ..Default::default()
            },
            ..Default::default()
        });
        reply_b.receipt = Some(WorkerReceipt::from_parts(
            "quark/beta/1",
            Some("abcdef123456"),
            &["crates/a.rs".into()],
            GateVerdict::Passed,
            Some(12.5),
        ));

        let mut reply_a = ev_at(
            60,
            Actor::Quark(QuarkId::new("alpha")),
            None,
            Kind::Message {
                body: "Timeline done".into(),
            },
        );
        reply_a.answers = Some(req_a_id);
        reply_a.receipt = Some(WorkerReceipt::from_parts(
            "quark/alpha/1",
            Some("99998888"),
            &["crates/b.rs".into(), "crates/c.rs".into()],
            GateVerdict::Red,
            Some(20.0),
        ));

        // Keep req_a/req_b mutability warnings quiet while preserving timestamps.
        req_a.ts = ts(0);
        req_b.ts = ts(10);

        let events = vec![req_a, req_b, reply_b, reply_a];
        let view = project(&events);
        let tl = project_swarm_timeline(&events, &view.messages, &[], ts(100));

        assert_eq!(tl.total_turns, 2);
        assert_eq!(tl.completed_turns, 2);
        assert_eq!(tl.running_turns, 0);
        assert_eq!(tl.peak_concurrency, 2);
        assert!(
            (tl.parallel_overlap_ratio - 0.5).abs() < 1e-6,
            "expected 0.5 overlap ratio, got {}",
            tl.parallel_overlap_ratio
        );
        assert_eq!(tl.lanes.len(), 2);
        assert_eq!(tl.lanes[0].quark, "alpha");
        assert_eq!(tl.lanes[1].quark, "beta");
        assert_eq!(tl.lanes[1].total_fresh_tokens, 1500);
        assert_eq!(tl.lanes[1].spans[0].message_ix, Some(2));
        assert_eq!(tl.lanes[0].spans[0].message_ix, Some(3));
        assert_eq!(tl.gate_spans.len(), 2);
        assert_eq!(tl.gate_passed, 1);
        assert_eq!(tl.gate_failed, 1);
        assert!((tl.gate_pass_rate_pct().unwrap() - 50.0).abs() < 1e-6);
        assert!((tl.avg_turn_duration_secs.unwrap() - 45.0).abs() < 1e-6);
    }

    #[test]
    fn open_in_flight_turn_extends_to_now_and_error_and_blocked_classify_distinctly() {
        let req_err = ev_at(
            0,
            Actor::Human,
            Some("alpha"),
            Kind::Message {
                body: "@alpha run broken test".into(),
            },
        );
        let mut comp_err = ev_at(
            15,
            Actor::Quark(QuarkId::new("alpha")),
            None,
            Kind::Status {
                state: QuarkState::Error,
            },
        );
        comp_err.answers = Some(req_err.id);

        let req_blk = ev_at(
            20,
            Actor::Human,
            Some("beta"),
            Kind::Message {
                body: "@beta merge branch".into(),
            },
        );
        let mut comp_blk = ev_at(
            35,
            Actor::Quark(QuarkId::new("beta")),
            None,
            Kind::Status {
                state: QuarkState::Blocked,
            },
        );
        comp_blk.answers = Some(req_blk.id);

        let req_open = ev_at(
            40,
            Actor::Human,
            Some("gamma"),
            Kind::Message {
                body: "@gamma long running task".into(),
            },
        );

        let events = vec![req_err, comp_err, req_blk, comp_blk, req_open];
        let view = project(&events);
        let tl = project_swarm_timeline(&events, &view.messages, &[], ts(100));

        assert_eq!(tl.total_turns, 3);
        assert_eq!(tl.failed_turns, 1);
        assert_eq!(tl.blocked_turns, 1);
        assert_eq!(tl.running_turns, 1);
        assert_eq!(tl.peak_concurrency, 1);
        assert_eq!(tl.parallel_overlap_ratio, 0.0);

        let gamma_span = tl
            .lanes
            .iter()
            .find(|l| l.quark == "gamma")
            .unwrap()
            .spans
            .first()
            .unwrap();
        assert_eq!(gamma_span.status, TimelineSpanStatus::Running);
        assert_eq!(gamma_span.end, ts(100));
        assert!((gamma_span.duration_secs() - 60.0).abs() < 1e-6);
        assert_eq!(gamma_span.message_ix, Some(4));
    }

    #[test]
    fn multi_mention_assigns_sharing_answers_ulid_stay_distinct_per_quark() {
        let human = ev_at(
            0,
            Actor::Human,
            None,
            Kind::Message {
                body: "@alpha task A\n@beta task B".into(),
            },
        );
        let mut a_assign = ev_at(
            2,
            Actor::Gluon,
            Some("alpha"),
            Kind::Assign {
                task: "Task A".into(),
                invariants: vec![],
            },
        );
        a_assign.answers = Some(human.id);
        let mut b_assign = ev_at(
            3,
            Actor::Gluon,
            Some("beta"),
            Kind::Assign {
                task: "Task B".into(),
                invariants: vec![],
            },
        );
        b_assign.answers = Some(human.id);

        let events = vec![human, a_assign, b_assign];
        let view = project(&events);
        let tl = project_swarm_timeline(&events, &view.messages, &[], ts(20));

        assert_eq!(tl.lanes.len(), 2);
        assert_eq!(tl.total_turns, 2);
        assert_eq!(tl.peak_concurrency, 2);
    }

    #[test]
    fn viewport_zoom_clamping_and_bar_fraction_bounds() {
        let req_early = ev_at(
            0,
            Actor::Human,
            Some("alpha"),
            Kind::Assign {
                task: "Early wave".into(),
                invariants: vec![],
            },
        );
        let mut done_early = ev_at(
            120,
            Actor::Quark(QuarkId::new("alpha")),
            None,
            Kind::Message {
                body: "done early".into(),
            },
        );
        done_early.answers = Some(req_early.id);

        let req_late = ev_at(
            2400,
            Actor::Human,
            Some("alpha"),
            Kind::Assign {
                task: "Late wave".into(),
                invariants: vec![],
            },
        );
        let mut done_late = ev_at(
            2520,
            Actor::Quark(QuarkId::new("alpha")),
            None,
            Kind::Message {
                body: "done late".into(),
            },
        );
        done_late.answers = Some(req_late.id);

        let events = vec![req_early, done_early, req_late, done_late];
        let view = project(&events);
        let tl = project_swarm_timeline(&events, &view.messages, &[], ts(2600));

        let vp_all = tl.viewport(TimelineZoom::All, ts(2600)).unwrap();
        assert_eq!(vp_all.start, ts(0));
        assert_eq!(vp_all.end, ts(2520));

        let vp_10m = tl.viewport(TimelineZoom::Last10m, ts(2600)).unwrap();
        assert_eq!(vp_10m.start, ts(2520 - 600));
        assert_eq!(vp_10m.end, ts(2520));

        // Early span [0, 120] lies outside the 10m window [1920, 2520].
        assert!(vp_10m.bar_fraction(ts(0), ts(120)).is_none());

        // Late span [2400, 2520] sits at the trailing 20% of the 10m window.
        let (left, width) = vp_10m.bar_fraction(ts(2400), ts(2520)).unwrap();
        assert!((left - 0.8).abs() < 1e-4, "left={left}");
        assert!((width - 0.2).abs() < 1e-4, "width={width}");
        assert!(left + width <= 1.0 + 1e-6);

        // Zero-duration spike at the right edge still clamps within [0, 1].
        let (edge_left, edge_width) = vp_10m.bar_fraction(ts(2520), ts(2520)).unwrap();
        assert!(edge_width >= MIN_BAR_FRAC);
        assert!(edge_left + edge_width <= 1.0 + 1e-6);

        let ticks = vp_10m.tick_labels(5, &Utc);
        assert_eq!(ticks.len(), 5);
        assert_eq!(ticks[0].0, 0.0);
        assert!((ticks[4].0 - 1.0).abs() < 1e-6);
    }

    #[test]
    fn extract_span_title_is_utf8_char_boundary_safe() {
        let emojis = "🚀".repeat(SPAN_TITLE_MAX_CHARS + 10);
        let clipped = extract_span_title(&emojis);
        assert!(clipped.ends_with('…'));
        assert_eq!(clipped.chars().count(), SPAN_TITLE_MAX_CHARS + 1);
    }

    #[test]
    fn status_filter_and_now_fraction_behave_accurately() {
        assert!(TimelineStatusFilter::All.matches_span(TimelineSpanStatus::Completed));
        assert!(TimelineStatusFilter::All.matches_span(TimelineSpanStatus::Running));
        assert!(TimelineStatusFilter::All.matches_span(TimelineSpanStatus::Blocked));
        assert!(TimelineStatusFilter::All.matches_span(TimelineSpanStatus::Error));
        assert!(TimelineStatusFilter::All.matches_gate(GateRunOutcome::Passed));
        assert!(TimelineStatusFilter::All.matches_gate(GateRunOutcome::Running));
        assert!(TimelineStatusFilter::All.matches_gate(GateRunOutcome::Failed));

        assert!(TimelineStatusFilter::Live.matches_span(TimelineSpanStatus::Running));
        assert!(!TimelineStatusFilter::Live.matches_span(TimelineSpanStatus::Completed));
        assert!(!TimelineStatusFilter::Live.matches_span(TimelineSpanStatus::Error));
        assert!(TimelineStatusFilter::Live.matches_gate(GateRunOutcome::Running));
        assert!(!TimelineStatusFilter::Live.matches_gate(GateRunOutcome::Passed));
        assert!(!TimelineStatusFilter::Live.matches_gate(GateRunOutcome::Failed));

        assert!(TimelineStatusFilter::Issues.matches_span(TimelineSpanStatus::Blocked));
        assert!(TimelineStatusFilter::Issues.matches_span(TimelineSpanStatus::Error));
        assert!(!TimelineStatusFilter::Issues.matches_span(TimelineSpanStatus::Completed));
        assert!(!TimelineStatusFilter::Issues.matches_span(TimelineSpanStatus::Running));
        assert!(TimelineStatusFilter::Issues.matches_gate(GateRunOutcome::Failed));
        assert!(!TimelineStatusFilter::Issues.matches_gate(GateRunOutcome::Passed));
        assert!(!TimelineStatusFilter::Issues.matches_gate(GateRunOutcome::Running));

        let vp = TimelineViewport {
            start: ts(0),
            end: ts(100),
        };
        assert_eq!(vp.now_fraction(ts(0)), Some(0.0));
        assert_eq!(vp.now_fraction(ts(50)), Some(0.5));
        assert_eq!(vp.now_fraction(ts(100)), Some(1.0));
        assert_eq!(vp.now_fraction(ts(-1)), None);
        assert_eq!(vp.now_fraction(ts(101)), None);
        assert_eq!(vp.ts_fraction(ts(25)), Some(0.25));
    }

    #[test]
    fn links_peer_handoffs_and_retitles_from_plan() {
        let plan = ".hadron/docs/plans/2026-12-19-timeline.md";
        let req_worker = ev_at(
            0,
            Actor::Quark(QuarkId::new("cli-agy")),
            Some("acp-agy"),
            Kind::Message {
                body: format!("@Antigravity Execute **Task 2** of `{plan}` — build schedules"),
            },
        );
        let mut reply_to_orch = ev_at(
            45,
            Actor::Quark(QuarkId::new("acp-agy")),
            Some("cli-agy"),
            Kind::Message {
                body: "@Agy Task 2 complete and committed.".into(),
            },
        );
        reply_to_orch.answers = Some(req_worker.id);
        let mut orch_done = ev_at(
            75,
            Actor::Quark(QuarkId::new("cli-agy")),
            None,
            Kind::Message {
                body: "Reviewed and dispatched Wave 2.".into(),
            },
        );
        orch_done.answers = Some(reply_to_orch.id);

        let events = vec![req_worker, reply_to_orch.clone(), orch_done];
        let view = project(&events);
        let mut tl = project_swarm_timeline(&events, &view.messages, &[], ts(100));
        tl.retitle_from_plan(plan, &["Task 2: Dedicated Schedules View".to_string()]);

        let worker_span = tl.turn_by_id(0).unwrap();
        let orch_span = tl.turn_by_id(1).unwrap();
        assert_eq!(worker_span.from, "cli-agy");
        assert_eq!(worker_span.quark, "acp-agy");
        assert_eq!(worker_span.reply_to.as_deref(), Some("cli-agy"));
        assert_eq!(worker_span.title, "Task 2: Dedicated Schedules View");
        assert_eq!(worker_span.downstream_span_id, Some(orch_span.id));
        assert_eq!(worker_span.event_id.as_deref(), Some(reply_to_orch.id.to_string().as_str()));

        assert_eq!(orch_span.from, "acp-agy");
        assert_eq!(orch_span.quark, "cli-agy");
        assert_eq!(orch_span.upstream_span_id, Some(worker_span.id));
    }

    #[test]
    fn zoom_pan_center_minimap_and_stepping_work_across_long_session() {
        assert_eq!(TimelineZoom::All.zoom_in(), TimelineZoom::Last30m);
        assert_eq!(TimelineZoom::Last30m.zoom_in(), TimelineZoom::Last10m);
        assert_eq!(TimelineZoom::Last10m.zoom_in(), TimelineZoom::Last5m);
        assert_eq!(TimelineZoom::Last5m.zoom_in(), TimelineZoom::Last2m);
        assert_eq!(TimelineZoom::Last2m.zoom_out(), TimelineZoom::Last5m);
        assert_eq!(TimelineZoom::Last30m.zoom_out(), TimelineZoom::All);

        let req_a = ev_at(
            0,
            Actor::Human,
            Some("alpha"),
            Kind::Assign {
                task: "First turn".into(),
                invariants: vec![],
            },
        );
        let mut done_a = ev_at(
            60,
            Actor::Quark(QuarkId::new("alpha")),
            None,
            Kind::Message { body: "A done".into() },
        );
        done_a.answers = Some(req_a.id);

        let req_b = ev_at(
            1800,
            Actor::Human,
            Some("beta"),
            Kind::Assign {
                task: "Second turn".into(),
                invariants: vec![],
            },
        );
        let mut done_b = ev_at(
            2400,
            Actor::Quark(QuarkId::new("beta")),
            None,
            Kind::Message { body: "B done".into() },
        );
        done_b.answers = Some(req_b.id);

        let events = vec![req_a, done_a.clone(), req_b, done_b];
        let view = project(&events);
        let tl = project_swarm_timeline(&events, &view.messages, &[], ts(2500));

        // Panning backward from All zooms in automatically and moves end earlier than 2400.
        let (zoomed, pan_end) = tl.pan_step(TimelineZoom::All, None, -1, ts(2500));
        assert_eq!(zoomed, TimelineZoom::Last30m);
        assert!(pan_end.is_some());
        let vp = tl.viewport_at(zoomed, pan_end, ts(2500)).unwrap();
        assert_eq!((vp.end - vp.start).num_seconds(), 1800);

        // Panning forward past session end snaps back to Live (None).
        let (_, snapped) = tl.pan_step(TimelineZoom::Last10m, Some(ts(2300)), 1, ts(2500));
        assert_eq!(snapped, None);

        // Centering on early timestamp clamps cleanly to [0, 600].
        let centered_end = tl.center_on_ts(TimelineZoom::Last10m, ts(60), ts(2500));
        assert_eq!(centered_end, Some(ts(600)));

        // Minimap slice for [0, 600] over [0, 2400] is (0.0, 0.25).
        let vp_early = tl.viewport_at(TimelineZoom::Last10m, centered_end, ts(2500)).unwrap();
        let (m_left, m_width) = tl.window_slice_fractions(&vp_early, ts(2500)).unwrap();
        assert!(m_left.abs() < 1e-4);
        assert!((m_width - 0.25).abs() < 1e-4);
        assert_eq!(tl.ts_at_session_fraction(0.5, ts(2500)), Some(ts(1200)));

        // Stepping & event resolution.
        let (first_sel, first_ts) = tl.first_selection().unwrap();
        assert_eq!(first_sel, TimelineSelection::Turn(0));
        assert_eq!(first_ts, ts(0));
        let (next_sel, _) = tl.step_selection(Some(first_sel), 1).unwrap();
        assert_eq!(next_sel, TimelineSelection::Turn(1));
        let (prev_sel, _) = tl.step_selection(Some(next_sel), -1).unwrap();
        assert_eq!(prev_sel, TimelineSelection::Turn(0));

        // `/replay` targeting done_a resolves to Turn(0).
        let (resolved, r_ts) = tl.resolve_event_selection(&events, done_a.ts).unwrap();
        assert_eq!(resolved, TimelineSelection::Turn(0));
        assert_eq!(r_ts, ts(60));

        // Bounded list windowing clamps safely around active_ix.
        assert_eq!(compute_list_window(200, 100, TIMELINE_LIST_WINDOW_SIZE), 60..140);
        assert_eq!(compute_list_window(200, 5, TIMELINE_LIST_WINDOW_SIZE), 0..80);
        assert_eq!(compute_list_window(200, 199, TIMELINE_LIST_WINDOW_SIZE), 120..200);
        assert_eq!(compute_list_window(10, 3, TIMELINE_LIST_WINDOW_SIZE), 0..10);
    }

    #[test]
    fn metrics_for_viewport_scopes_all_kpis_across_zoom_pan_clip_and_empty_windows() {
        // Early parallel wave [0, 60] & [10, 40] (avg 45s, peak 2, overlap 50%, 1 failed gate at [40, 60])
        let req_a = ev_at(
            0,
            Actor::Human,
            Some("alpha"),
            Kind::Assign {
                task: "Early alpha".into(),
                invariants: vec![],
            },
        );
        let req_b = ev_at(
            10,
            Actor::Human,
            Some("beta"),
            Kind::Assign {
                task: "Early beta".into(),
                invariants: vec![],
            },
        );
        let mut done_b = ev_at(
            40,
            Actor::Quark(QuarkId::new("beta")),
            None,
            Kind::Message { body: "b done".into() },
        );
        done_b.answers = Some(req_b.id);
        let mut done_a = ev_at(
            60,
            Actor::Quark(QuarkId::new("alpha")),
            None,
            Kind::Message { body: "a done".into() },
        );
        done_a.answers = Some(req_a.id);
        done_a.receipt = Some(WorkerReceipt::from_parts(
            "quark/alpha/1",
            Some("11111111"),
            &["a.rs".into()],
            GateVerdict::Red,
            Some(20.0),
        ));

        // Mid single turn [1500, 1600] (dur 100s, passed gate [1590, 1600])
        let req_mid = ev_at(
            1500,
            Actor::Human,
            Some("gamma"),
            Kind::Assign {
                task: "Mid gamma".into(),
                invariants: vec![],
            },
        );
        let mut done_mid = ev_at(
            1600,
            Actor::Quark(QuarkId::new("gamma")),
            None,
            Kind::Message { body: "mid done".into() },
        );
        done_mid.answers = Some(req_mid.id);
        done_mid.receipt = Some(WorkerReceipt::from_parts(
            "quark/gamma/1",
            Some("22222222"),
            &["g.rs".into()],
            GateVerdict::Passed,
            Some(10.0),
        ));

        // Late single turn [2450, 2500] (dur 50s, passed gate [2490, 2500])
        let req_late = ev_at(
            2450,
            Actor::Human,
            Some("alpha"),
            Kind::Assign {
                task: "Late alpha".into(),
                invariants: vec![],
            },
        );
        let mut done_late = ev_at(
            2500,
            Actor::Quark(QuarkId::new("alpha")),
            None,
            Kind::Message { body: "late done".into() },
        );
        done_late.answers = Some(req_late.id);
        done_late.receipt = Some(WorkerReceipt::from_parts(
            "quark/alpha/2",
            Some("33333333"),
            &["z.rs".into()],
            GateVerdict::Passed,
            Some(10.0),
        ));

        let events = vec![req_a, req_b, done_b, done_a, req_mid, done_mid, req_late, done_late];
        let view = project(&events);
        let tl = project_swarm_timeline(&events, &view.messages, &[], ts(2550));

        // 1) All viewport matches global SwarmTimeline aggregates exactly.
        let vp_all = tl.viewport(TimelineZoom::All, ts(2550)).unwrap();
        let m_all = tl.metrics_for_viewport(&vp_all);
        assert_eq!(m_all.total_turns, tl.total_turns);
        assert_eq!(m_all.completed_turns, tl.completed_turns);
        assert_eq!(m_all.peak_concurrency, tl.peak_concurrency);
        assert!((m_all.parallel_overlap_ratio - tl.parallel_overlap_ratio).abs() < 1e-9);
        assert_eq!(m_all.avg_turn_duration_secs, tl.avg_turn_duration_secs);
        assert_eq!(m_all.gate_passed, tl.gate_passed);
        assert_eq!(m_all.gate_failed, tl.gate_failed);
        assert_eq!(m_all.gate_running, tl.gate_running);
        assert_eq!(m_all.gate_pass_rate_pct(), tl.gate_pass_rate_pct());

        // 2) 30m window [700, 2500]: includes mid (100s) + late (50s), excludes early parallel wave.
        let vp_30m = tl.viewport(TimelineZoom::Last30m, ts(2550)).unwrap();
        assert_eq!(vp_30m.start, ts(700));
        assert_eq!(vp_30m.end, ts(2500));
        let m_30m = tl.metrics_for_viewport(&vp_30m);
        assert_eq!(m_30m.total_turns, 2);
        assert_eq!(m_30m.peak_concurrency, 1);
        assert_eq!(m_30m.parallel_overlap_ratio, 0.0);
        assert!((m_30m.avg_turn_duration_secs.unwrap() - 75.0).abs() < 1e-6);
        assert_eq!(m_30m.gate_passed, 2);
        assert_eq!(m_30m.gate_failed, 0);
        assert!((m_30m.gate_pass_rate_pct().unwrap() - 100.0).abs() < 1e-6);

        // 3) 2m window [2380, 2500]: only late turn (50s, 1 passed gate).
        let vp_2m = tl.viewport(TimelineZoom::Last2m, ts(2550)).unwrap();
        let m_2m = tl.metrics_for_viewport(&vp_2m);
        assert_eq!(m_2m.total_turns, 1);
        assert_eq!(m_2m.peak_concurrency, 1);
        assert!((m_2m.avg_turn_duration_secs.unwrap() - 50.0).abs() < 1e-6);
        assert_eq!(m_2m.gate_passed, 1);
        assert_eq!(m_2m.gate_failed, 0);

        // 4) Panned window over early wave [0, 120]: peak 2, overlap 50%, 1 failed gate (0%).
        let vp_early = TimelineViewport {
            start: ts(0),
            end: ts(120),
        };
        let m_early = tl.metrics_for_viewport(&vp_early);
        assert_eq!(m_early.total_turns, 2);
        assert_eq!(m_early.peak_concurrency, 2);
        assert!((m_early.parallel_overlap_ratio - 0.5).abs() < 1e-6);
        assert!((m_early.avg_turn_duration_secs.unwrap() - 45.0).abs() < 1e-6);
        assert_eq!(m_early.gate_passed, 0);
        assert_eq!(m_early.gate_failed, 1);
        assert!((m_early.gate_pass_rate_pct().unwrap() - 0.0).abs() < 1e-6);

        // 5) Clipped concurrency inside partial window [30, 120]:
        // alpha clipped to [30, 60] (30s), beta clipped to [30, 40] (10s) -> overlap = 10/30 = 1/3,
        // while avg_turn_duration_secs still uses actual turn durations ((60 + 30) / 2 = 45s).
        let vp_clip = TimelineViewport {
            start: ts(30),
            end: ts(120),
        };
        let m_clip = tl.metrics_for_viewport(&vp_clip);
        assert_eq!(m_clip.total_turns, 2);
        assert_eq!(m_clip.peak_concurrency, 2);
        assert!((m_clip.parallel_overlap_ratio - (1.0 / 3.0)).abs() < 1e-6);
        assert!((m_clip.avg_turn_duration_secs.unwrap() - 45.0).abs() < 1e-6);

        // 6) Empty gap [500, 1000]: zero turns, zero concurrency, no avg duration, no gate pass rate.
        let vp_empty = TimelineViewport {
            start: ts(500),
            end: ts(1000),
        };
        let m_empty = tl.metrics_for_viewport(&vp_empty);
        assert_eq!(m_empty.total_turns, 0);
        assert_eq!(m_empty.peak_concurrency, 0);
        assert_eq!(m_empty.parallel_overlap_ratio, 0.0);
        assert_eq!(m_empty.avg_turn_duration_secs, None);
        assert_eq!(m_empty.gate_pass_rate_pct(), None);

        // 7) Running-only window falls back to running turn duration; mixed window prefers terminal turns.
        let req_run = ev_at(
            2600,
            Actor::Human,
            Some("delta"),
            Kind::Assign {
                task: "Running delta".into(),
                invariants: vec![],
            },
        );
        let mut events_live = events;
        events_live.push(req_run);
        let view_live = project(&events_live);
        let tl_live = project_swarm_timeline(&events_live, &view_live.messages, &[], ts(2640));

        let m_run_only = tl_live.metrics_for_viewport(&TimelineViewport {
            start: ts(2550),
            end: ts(2640),
        });
        assert_eq!(m_run_only.total_turns, 1);
        assert_eq!(m_run_only.running_turns, 1);
        assert!((m_run_only.avg_turn_duration_secs.unwrap() - 40.0).abs() < 1e-6);

        let m_mixed = tl_live.metrics_for_viewport(&TimelineViewport {
            start: ts(2440),
            end: ts(2640),
        });
        assert_eq!(m_mixed.total_turns, 2);
        assert_eq!(m_mixed.completed_turns, 1);
        assert_eq!(m_mixed.running_turns, 1);
        // Terminal turn (50s) is preferred over running turn (40s).
        assert!((m_mixed.avg_turn_duration_secs.unwrap() - 50.0).abs() < 1e-6);

        // 8) Sequential turns touching a viewport edge ([0, 100] and [100, 200] with viewport [100, 200]):
        // edge-grazing non-zero span must NOT inflate peak_concurrency to 2 or add fake 1ms overlap.
        let edge_a = ev_at(
            0,
            Actor::Human,
            Some("alpha"),
            Kind::Assign {
                task: "Edge A".into(),
                invariants: vec![],
            },
        );
        let mut edge_a_done = ev_at(
            100,
            Actor::Quark(QuarkId::new("alpha")),
            None,
            Kind::Message { body: "done a".into() },
        );
        edge_a_done.answers = Some(edge_a.id);
        let edge_b = ev_at(
            100,
            Actor::Human,
            Some("beta"),
            Kind::Assign {
                task: "Edge B".into(),
                invariants: vec![],
            },
        );
        let mut edge_b_done = ev_at(
            200,
            Actor::Quark(QuarkId::new("beta")),
            None,
            Kind::Message { body: "done b".into() },
        );
        edge_b_done.answers = Some(edge_b.id);
        let edge_events = vec![edge_a, edge_a_done, edge_b, edge_b_done];
        let edge_view = project(&edge_events);
        let edge_tl = project_swarm_timeline(&edge_events, &edge_view.messages, &[], ts(200));
        let m_edge = edge_tl.metrics_for_viewport(&TimelineViewport {
            start: ts(100),
            end: ts(200),
        });
        assert_eq!(m_edge.total_turns, 2);
        assert_eq!(m_edge.peak_concurrency, 1);
        assert_eq!(m_edge.parallel_overlap_ratio, 0.0);
    }
}
