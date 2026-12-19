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

/// Zoom presets for the horizontal timeline axis (`All` | `30m` | `10m`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TimelineZoom {
    #[default]
    All,
    Last30m,
    Last10m,
}

impl TimelineZoom {
    pub const ALL: [TimelineZoom; 3] = [
        TimelineZoom::All,
        TimelineZoom::Last30m,
        TimelineZoom::Last10m,
    ];

    pub fn label(self) -> &'static str {
        match self {
            TimelineZoom::All => "All",
            TimelineZoom::Last30m => "30m",
            TimelineZoom::Last10m => "10m",
        }
    }

    pub fn window_secs(self) -> Option<i64> {
        match self {
            TimelineZoom::All => None,
            TimelineZoom::Last30m => Some(30 * 60),
            TimelineZoom::Last10m => Some(10 * 60),
        }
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
    pub title: String,
    pub start: DateTime<Utc>,
    pub end: DateTime<Utc>,
    pub status: TimelineSpanStatus,
    pub fresh_tokens: Option<u64>,
    /// Index into `ChamberView::messages` (completion reply when finished, or
    /// the opening dispatch event while still running).
    pub message_ix: Option<usize>,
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

/// Which bar (if any) the user clicked to inspect.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TimelineSelection {
    Turn(usize),
    Gate(usize),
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

    /// Project `[span_start, span_end]` onto `(left_fraction, width_fraction)` within `[0.0, 1.0]`.
    /// Returns `None` when the span falls completely outside the zoomed viewport.
    pub fn bar_fraction(
        &self,
        span_start: DateTime<Utc>,
        span_end: DateTime<Utc>,
    ) -> Option<(f32, f32)> {
        let clamped_end = span_end.max(span_start);
        if clamped_end < self.start || span_start > self.end {
            return None;
        }
        let total = self.duration_ms() as f64;
        let vis_start = span_start.max(self.start);
        let vis_end = clamped_end.min(self.end);
        let raw_left = ((vis_start - self.start).num_milliseconds().max(0) as f64 / total) as f32;
        let raw_width = ((vis_end - vis_start).num_milliseconds().max(0) as f64 / total) as f32;
        let width = raw_width.clamp(MIN_BAR_FRAC, 1.0);
        let left = raw_left.clamp(0.0, (1.0 - width).max(0.0));
        Some((left, width))
    }

    /// Project `now` onto `[0.0, 1.0]` when it falls within the visible viewport.
    pub fn now_fraction(&self, now: DateTime<Utc>) -> Option<f32> {
        if now < self.start || now > self.end {
            return None;
        }
        let frac = (now - self.start).num_milliseconds().max(0) as f64 / self.duration_ms() as f64;
        Some((frac as f32).clamp(0.0, 1.0))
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
        let finished = self.gate_passed + self.gate_failed;
        if finished == 0 {
            None
        } else {
            Some((self.gate_passed as f64 / finished as f64) * 100.0)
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

    /// Compute the clamped horizontal viewport for `zoom`.
    pub fn viewport(&self, zoom: TimelineZoom, now: DateTime<Utc>) -> Option<TimelineViewport> {
        let sess_start = self.session_start?;
        let mut sess_end = self.session_end?;
        if self.running_turns > 0 || self.gate_running > 0 {
            sess_end = sess_end.max(now);
        }
        // Guarantee at least a 10s span so single-instant events have clean geometry.
        if sess_end <= sess_start {
            sess_end = sess_start + Duration::seconds(10);
        }
        let (start, end) = match zoom.window_secs() {
            None => (sess_start, sess_end),
            Some(secs) => {
                let win_start = (sess_end - Duration::seconds(secs)).max(sess_start);
                let win_end = if sess_end <= win_start {
                    win_start + Duration::seconds(1)
                } else {
                    sess_end
                };
                (win_start, win_end)
            }
        };
        Some(TimelineViewport { start, end })
    }
}

struct PendingTurn {
    quark: String,
    from: String,
    title: String,
    start: DateTime<Utc>,
    req_ix: usize,
    dispatch_msg_ix: usize,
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
                    pending[ix].start = pending[ix].start.max(e.ts);
                    pending[ix].req_ix = ev_ix;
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
        if matches!(e.kind, Kind::Assign { .. }) {
            if let Some(ans) = &e.answers {
                by_event_and_quark.insert((ans.to_string(), to_str.clone()), ix);
            }
        }

        pending.push(PendingTurn {
            quark: to_str,
            from: actor_label(&e.from),
            title,
            start: e.ts,
            req_ix: ev_ix,
            dispatch_msg_ix: ev_ix,
        });
    }

    let mut raw_spans: Vec<TimelineSpan> = Vec::with_capacity(pending.len());
    let mut gate_spans: Vec<TimelineGateSpan> = Vec::new();
    let mut covered_completions: std::collections::HashSet<usize> = std::collections::HashSet::new();

    for turn in pending {
        let req = &events[turn.req_ix];
        let target = QuarkId::new(&turn.quark);
        let completion = find_completion_with_index(&events[turn.req_ix + 1..], req, &target)
            .map(|(rel_ix, ev)| (turn.req_ix + 1 + rel_ix, ev));

        let (end, status, fresh_tokens, message_ix, gate_badge) = match completion {
            Some((comp_ix, comp_ev)) => {
                covered_completions.insert(comp_ix);
                let end = comp_ev.ts.max(turn.start);
                let status = completion_status(&comp_ev.kind);
                let fresh_tokens = resolve_turn_fresh_tokens(events, messages, turn.req_ix, comp_ix, &turn.quark);
                let gate_badge = extract_gate_badge(
                    messages.get(comp_ix),
                    comp_ev,
                    &turn.quark,
                    turn.start,
                    end,
                    comp_ix,
                    &mut gate_spans,
                );
                (end, status, fresh_tokens, Some(comp_ix), gate_badge)
            }
            None => (
                now.max(turn.start),
                TimelineSpanStatus::Running,
                None,
                Some(turn.dispatch_msg_ix),
                None,
            ),
        };

        let id = raw_spans.len();
        raw_spans.push(TimelineSpan {
            id,
            quark: turn.quark,
            from: turn.from,
            title: turn.title,
            start: turn.start,
            end,
            status,
            fresh_tokens,
            message_ix,
            gate: gate_badge,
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
        let already_covered = raw_spans
            .iter()
            .any(|s| s.quark == q_str && s.start <= e.ts && e.ts <= s.end);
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

        let (end, status, fresh_tokens, message_ix, title, gate_badge) = match completion {
            Some((comp_ix, comp_ev)) => {
                covered_completions.insert(comp_ix);
                let end = comp_ev.ts.max(e.ts);
                let status = completion_status(&comp_ev.kind);
                let fresh_tokens = resolve_turn_fresh_tokens(events, messages, ev_ix, comp_ix, q_str);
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
                (end, status, fresh_tokens, Some(comp_ix), title, gate_badge)
            }
            None => (
                now.max(e.ts),
                TimelineSpanStatus::Running,
                None,
                Some(ev_ix),
                "Active turn".to_string(),
                None,
            ),
        };

        let id = raw_spans.len();
        raw_spans.push(TimelineSpan {
            id,
            quark: q_str.to_string(),
            from: "gluon".to_string(),
            title,
            start: e.ts,
            end,
            status,
            fresh_tokens,
            message_ix,
            gate: gate_badge,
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
    raw_spans.sort_by_key(|s| (s.start, s.end, s.quark.clone()));
    for (ix, span) in raw_spans.iter_mut().enumerate() {
        span.id = ix;
    }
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
    if spans.is_empty() {
        return (0, 0.0);
    }

    let mut edges: Vec<(DateTime<Utc>, i32)> = Vec::with_capacity(spans.len() * 2);
    for span in spans {
        let end = span.end.max(span.start);
        // Zero-duration completed turns still represent 1 unit of peak concurrency,
        // so give them at least 1ms for sweep-line ordering without altering display.
        let eff_end = if end == span.start {
            span.start + Duration::milliseconds(1)
        } else {
            end
        };
        edges.push((span.start, 1));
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
    let first_non_empty = raw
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
    }
}
