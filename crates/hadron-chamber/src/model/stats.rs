use std::collections::{HashMap, HashSet};

use chrono::DateTime;

use super::{message_fresh, MessageRow, QuarkStats, SessionStats, SpendPoint, SpendTimeline, StatsWindow, TurnSpend};

impl super::QuarkStats {
    /// Fold a single receipt [`GateVerdict`] into receipt/streak counters (SSOT shared
    /// between [`super::ChamberView::fold_stats`] and Roster streak badges).
    pub fn apply_receipt_verdict(&mut self, verdict: &hadron_lattice::GateVerdict) {
        use hadron_lattice::GateVerdict;
        match verdict {
            GateVerdict::Passed => {
                self.landed_commits = self.landed_commits.saturating_add(1);
                self.gate_attempts = self.gate_attempts.saturating_add(1);
                self.gate_passes = self.gate_passes.saturating_add(1);
                self.green_streak = self.green_streak.saturating_add(1);
                self.best_green_streak = self.best_green_streak.max(self.green_streak);
            }
            GateVerdict::Red | GateVerdict::Rejected { .. } | GateVerdict::Conflicted => {
                self.gate_attempts = self.gate_attempts.saturating_add(1);
                self.green_streak = 0;
            }
            GateVerdict::NoCommits
            | GateVerdict::AlreadyOnBase
            | GateVerdict::Skipped
            | GateVerdict::Other(_) => {}
        }
    }

    /// Merge-gate pass rate percentage (`None` when zero attempts were recorded).
    pub fn gate_pass_rate_pct(&self) -> Option<f64> {
        (self.gate_attempts > 0)
            .then(|| (self.gate_passes as f64 / self.gate_attempts as f64) * 100.0)
    }
}

impl super::ChamberView {
    /// Current consecutive passed-gate streak per quark over `self.messages`,
    /// reusing [`super::QuarkStats::apply_receipt_verdict`] as the single source of truth.
    pub fn green_streaks_by_quark(&self) -> HashMap<&str, u64> {
        let mut per_quark: HashMap<&str, QuarkStats> = HashMap::new();
        for m in &self.messages {
            if let Some(receipt) = m.receipt.as_ref() {
                per_quark
                    .entry(m.from.as_str())
                    .or_default()
                    .apply_receipt_verdict(&receipt.gate);
            }
        }
        per_quark
            .into_iter()
            .filter_map(|(id, s)| (s.green_streak > 0).then_some((id, s.green_streak)))
            .collect()
    }
    /// Aggregate telemetry over a [`StatsWindow`]. `archived` is the projected
    /// messages of the archived sessions (`load_archived_messages`); it is ignored for
    /// [`StatsWindow::Session`] (live field only) and, for the wider windows, merged
    /// with the live field and filtered to the window's `cutoff(now)` by `ts`.
    ///
    /// Attribution is always against the **live** roster: an archived turn from a quark
    /// that no longer holds a seat is dropped, the same as a human/gluon message.
    pub fn stats_for(
        &self,
        archived: &[MessageRow],
        window: StatsWindow,
        now: DateTime<chrono::Utc>,
    ) -> SessionStats {
        // Merged (archives ahead of the live field), windowed, chronological — the fold
        // needs `ts` order (first_seen / spend_history depend on it).
        self.fold_stats(self.windowed_messages(archived, window, now).into_iter())
    }

    /// The window's messages (live field, plus archives for the wider windows), filtered
    /// to the cutoff and sorted chronologically. Shared by [`Self::stats_for`] and
    /// [`Self::spend_timeline`] so both read the exact same stream.
    fn windowed_messages<'a>(
        &'a self,
        archived: &'a [MessageRow],
        window: StatsWindow,
        now: DateTime<chrono::Utc>,
    ) -> Vec<&'a MessageRow> {
        let cutoff = window.cutoff(now);
        let in_window = |m: &&MessageRow| cutoff.map_or(true, |c| m.ts >= c);
        let mut msgs: Vec<&MessageRow> = if window.includes_archives() {
            archived
                .iter()
                .chain(self.messages.iter())
                .filter(in_window)
                .collect()
        } else {
            self.messages.iter().filter(in_window).collect()
        };
        if !msgs.windows(2).all(|w| w[0].ts <= w[1].ts) {
            msgs.sort_by_key(|m| m.ts);
        }
        if window == StatsWindow::Current {
            if let Some(pos) = msgs.iter().rposition(|m| m.from == "human") {
                msgs = msgs[pos..].to_vec();
            }
        }
        msgs
    }

    /// Cumulative fresh spend over turns, per quark and team, for the combined spend area
    /// chart (see [`SpendTimeline`]). Walks the same windowed, chronological, roster-
    /// attributed stream as [`Self::stats_for`], emitting one point per spend event with a
    /// snapshot of every quark's running total and the team sum. Quarks that never spend
    /// in the window are dropped, so the series count matches what actually has data.
    pub fn spend_timeline(
        &self,
        archived: &[MessageRow],
        window: StatsWindow,
        now: DateTime<chrono::Utc>,
    ) -> SpendTimeline {
        // Series order = roster order, so the chart, the cards, and the roster agree.
        let order: Vec<&str> = self.roster.iter().map(|r| r.id.as_str()).collect();
        let index: HashMap<&str, usize> =
            order.iter().enumerate().map(|(i, s)| (*s, i)).collect();

        let mut cum = vec![0f64; order.len()];
        let mut team = 0f64;
        let mut points: Vec<SpendPoint> = Vec::new();
        let mut counted_turns: HashSet<String> = HashSet::new();

        for m in self.windowed_messages(archived, window, now) {
            let Some(&qi) = index.get(m.from.as_str()) else {
                continue; // human, gluon, or an actor with no seat
            };
            let Some(f) = message_fresh(m, self.roster[qi].transport).filter(|f| *f > 0) else {
                continue;
            };
            if let Some(tid) = m.turn.as_deref() {
                if !counted_turns.insert(tid.to_string()) {
                    continue;
                }
            }
            cum[qi] += f as f64;
            team += f as f64;
            points.push(SpendPoint {
                step: points.len() as u32 + 1,
                per_quark: cum.clone(),
                team,
            });
        }

        // Drop columns for quarks that never spent, so the chart draws only live series.
        let active: Vec<usize> = (0..order.len()).filter(|&i| cum[i] > 0.0).collect();
        SpendTimeline {
            quarks: active.iter().map(|&i| order[i].to_string()).collect(),
            points: points
                .into_iter()
                .map(|p| SpendPoint {
                    step: p.step,
                    per_quark: active.iter().map(|&i| p.per_quark[i]).collect(),
                    team: p.team,
                })
                .collect(),
        }
    }

    /// The shared fold behind [`Self::stats_for`]: sum the given messages per quark
    /// (attributed via the live roster) and in total, deduplicating spend per turn id.
    fn fold_stats<'a>(&self, messages: impl Iterator<Item = &'a MessageRow>) -> SessionStats {
        let roster_map: HashMap<&str, &super::RosterRow> =
            self.roster.iter().map(|r| (r.id.as_str(), r)).collect();
        let mut stats: HashMap<&str, QuarkStats> = HashMap::new();
        let mut counted_turns: HashSet<String> = HashSet::new();
        let mut out = SessionStats::default();

        for m in messages {
            let Some(row) = roster_map.get(m.from.as_str()) else {
                continue; // human, gluon, or an actor with no seat
            };
            let s = stats.entry(row.id.as_str()).or_default();
            s.transport = Some(row.transport);

            if s.first_seen.is_none() {
                s.first_seen = Some(m.ts);
            }
            s.last_active = Some(m.ts);

            if m.is_chat() {
                s.turns = s.turns.saturating_add(1);
                out.total_turns = out.total_turns.saturating_add(1);
                let proto_key = row.transport.code().to_string();
                *out.protocol_turns.entry(proto_key).or_insert(0) += 1;
            }

            match m.kind_label {
                "edit" => {
                    s.total_edits = s.total_edits.saturating_add(1);
                    out.total_edits = out.total_edits.saturating_add(1);
                }
                "command" => {
                    s.total_commands = s.total_commands.saturating_add(1);
                    out.total_commands = out.total_commands.saturating_add(1);
                }
                "snapshot" => {
                    s.total_snapshots = s.total_snapshots.saturating_add(1);
                    out.total_snapshots = out.total_snapshots.saturating_add(1);
                }
                _ => {}
            }

            if let Some(receipt) = m.receipt.as_ref() {
                s.apply_receipt_verdict(&receipt.gate);
            }

            let has_spend_payload = m.usage.is_some() || m.legacy_used_tokens.is_some();
            let count_spend = match m.turn.as_deref() {
                Some(tid) if has_spend_payload => counted_turns.insert(tid.to_string()),
                Some(_) => false,
                None => true,
            };

            if count_spend {
                let fresh = message_fresh(m, row.transport);

                if let Some(f) = fresh {
                    s.fresh = s.fresh.saturating_add(f as u64);
                    out.total_fresh = out.total_fresh.saturating_add(f as u64);

                    let cost_usd = m.usage.as_ref().and_then(|u| u.cost_usd());
                    if let Some(c) = cost_usd {
                        s.cost_usd = Some(s.cost_usd.unwrap_or(0.0) + c);
                        out.total_cost_usd = Some(out.total_cost_usd.unwrap_or(0.0) + c);
                    }

                    s.spend_history.push(TurnSpend {
                        turn: s.turns,
                        fresh: f,
                        cost_usd,
                    });
                    out.spend_history.push(TurnSpend {
                        turn: out.total_turns,
                        fresh: f,
                        cost_usd,
                    });
                }

                if let Some(u) = &m.usage {
                    if let Some(i) = u.spend.input {
                        s.input_tokens = s.input_tokens.saturating_add(i as u64);
                        out.total_input = out.total_input.saturating_add(i as u64);
                    }
                    if let Some(o) = u.spend.output {
                        s.output_tokens = s.output_tokens.saturating_add(o as u64);
                        out.total_output = out.total_output.saturating_add(o as u64);
                    }
                    if let Some(cr) = u.spend.cache_read {
                        s.cache_read = s.cache_read.saturating_add(cr as u64);
                        out.total_cache_read = out.total_cache_read.saturating_add(cr as u64);
                    }
                    if let Some(cw) = u.spend.cache_write {
                        s.cache_write = s.cache_write.saturating_add(cw as u64);
                        out.total_cache_write = out.total_cache_write.saturating_add(cw as u64);
                    }

                    if let Some(c) = u.spend.cached() {
                        s.cached = s.cached.saturating_add(c as u64);
                        out.total_cached = out.total_cached.saturating_add(c as u64);
                    }
                }
            }

            let Some(u) = &m.usage else { continue };
            if let Some(ctx) = &u.context {
                s.context = Some(ctx.clone());
            }
            if !u.quota.is_empty() {
                s.quota = u.quota.clone();
            }
        }

        let has_unpriced = stats.values().any(|qs| qs.turns > 0 && qs.cost_usd.is_none());
        out.has_unpriced_quarks = has_unpriced;

        out.per_quark = self
            .roster
            .iter()
            .map(|r| {
                let mut qs = stats.remove(r.id.as_str()).unwrap_or_default();
                qs.kudos_received = self.kudos_received(r.id.as_str());
                qs.achievements = super::reactions::compute_quark_achievements(
                    qs.landed_commits,
                    qs.gate_attempts,
                    qs.gate_passes,
                    qs.best_green_streak,
                    qs.kudos_received,
                );
                (r.id.clone(), qs)
            })
            .collect();
        out
    }
}

/// Downsample a slice of [`SpendPoint`]s to at most `max_count` points for efficient
/// CPU software rasterized rendering in `AreaChart`. Preserves the first and last points
/// and uniformly samples intermediate steps.
pub fn downsample_spend_points(points: &[SpendPoint], max_count: usize) -> Vec<SpendPoint> {
    if points.len() <= max_count || max_count < 2 {
        return points.to_vec();
    }
    let mut res = Vec::with_capacity(max_count);
    res.push(points[0].clone());
    let step = (points.len() - 1) as f64 / (max_count - 1) as f64;
    for i in 1..(max_count - 1) {
        let idx = (i as f64 * step).round() as usize;
        if idx > 0 && idx < points.len() - 1 && res.last().map_or(true, |p: &SpendPoint| p.step != points[idx].step) {
            res.push(points[idx].clone());
        }
    }
    if let Some(last) = points.last() {
        if res.last().map_or(true, |p| p.step != last.step) {
            res.push(last.clone());
        }
    }
    res
}

/// Downsample a slice of [`TurnSpend`]s to at most `max_count` points.
pub fn downsample_turn_spend(points: &[TurnSpend], max_count: usize) -> Vec<TurnSpend> {
    if points.len() <= max_count || max_count < 2 {
        return points.to_vec();
    }
    let mut res = Vec::with_capacity(max_count);
    res.push(points[0].clone());
    let step = (points.len() - 1) as f64 / (max_count - 1) as f64;
    for i in 1..(max_count - 1) {
        let idx = (i as f64 * step).round() as usize;
        if idx > 0 && idx < points.len() - 1 && res.last().map_or(true, |p: &TurnSpend| p.turn != points[idx].turn) {
            res.push(points[idx].clone());
        }
    }
    if let Some(last) = points.last() {
        if res.last().map_or(true, |p| p.turn != last.turn) {
            res.push(last.clone());
        }
    }
    res
}

/// Downsample context points `(index, percentage)` to at most `max_count` points.
pub fn downsample_context_points(points: &[(usize, f64)], max_count: usize) -> Vec<(usize, f64)> {
    if points.len() <= max_count || max_count < 2 {
        return points.to_vec();
    }
    let mut res = Vec::with_capacity(max_count);
    res.push(points[0]);
    let step = (points.len() - 1) as f64 / (max_count - 1) as f64;
    for i in 1..(max_count - 1) {
        let idx = (i as f64 * step).round() as usize;
        if idx > 0 && idx < points.len() - 1 && res.last().map_or(true, |p| p.0 != points[idx].0) {
            res.push(points[idx]);
        }
    }
    if let Some(last) = points.last() {
        if res.last().map_or(true, |p| p.0 != last.0) {
            res.push(*last);
        }
    }
    res
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{Duration, Utc};
    use hadron_lattice::{Transport, Usage, TokenSpend, QuarkState, Mode};
    use crate::model::{ChamberView, MessageRow, RosterRow};

    fn test_roster_row(id: &str, transport: Transport) -> RosterRow {
        RosterRow {
            id: id.into(),
            display_name: Some(id.into()),
            state: QuarkState::Ground,
            mode: Mode::Bypass,
            mode_is_override: false,
            vendor: id.into(),
            model: "test-model".into(),
            flavor: None,
            transport,
            effort: None,
            enabled: true,
            adopted: true,
            tokens: 0,
            unknown_turns: 0,
        }
    }

    fn test_message_row(from: &str, ts: chrono::DateTime<Utc>, usage: Option<Usage>) -> MessageRow {
        MessageRow {
            from: from.into(),
            to: None,
            body: "test message".into(),
            kind_label: "message",
            usage,
            ts,
            legacy_used_tokens: None,
            turn: None,
            severity: None,
            receipt: None,
        }
    }

    #[test]
    fn day_window_filters_messages_within_24_hours() {
        let now = Utc::now();
        let view = ChamberView {
            roster: vec![test_roster_row("cli-agy", Transport::Cli)],
            messages: vec![
                test_message_row(
                    "cli-agy",
                    now - Duration::hours(10),
                    Some(Usage {
                        spend: TokenSpend { input: Some(100), output: Some(50), ..Default::default() },
                        ..Default::default()
                    }),
                ),
                test_message_row(
                    "cli-agy",
                    now - Duration::hours(30),
                    Some(Usage {
                        spend: TokenSpend { input: Some(500), output: Some(200), ..Default::default() },
                        ..Default::default()
                    }),
                ),
            ],
            ..Default::default()
        };

        let stats_day = view.stats_for(&[], StatsWindow::Day, now);
        assert_eq!(stats_day.total_fresh, 150);

        let stats_all = view.stats_for(&[], StatsWindow::AllTime, now);
        assert_eq!(stats_all.total_fresh, 850);
    }

    #[test]
    fn spend_timeline_computes_running_totals() {
        let now = Utc::now();
        let view = ChamberView {
            roster: vec![
                test_roster_row("agy", Transport::Cli),
                test_roster_row("claude", Transport::Cli),
            ],
            messages: vec![
                test_message_row(
                    "agy",
                    now - Duration::minutes(5),
                    Some(Usage {
                        spend: TokenSpend { input: Some(100), output: Some(100), ..Default::default() },
                        ..Default::default()
                    }),
                ),
                test_message_row(
                    "claude",
                    now - Duration::minutes(2),
                    Some(Usage {
                        spend: TokenSpend { input: Some(300), output: Some(200), ..Default::default() },
                        ..Default::default()
                    }),
                ),
            ],
            ..Default::default()
        };

        let timeline = view.spend_timeline(&[], StatsWindow::Session, now);
        assert_eq!(timeline.quarks, vec!["agy", "claude"]);
        assert_eq!(timeline.points.len(), 2);
        assert_eq!(timeline.points[0].team, 200.0);
        assert_eq!(timeline.points[1].team, 700.0);
    }

    fn receipt_row(
        from: &str,
        ts: chrono::DateTime<Utc>,
        gate: hadron_lattice::GateVerdict,
    ) -> MessageRow {
        MessageRow {
            receipt: Some(hadron_lattice::WorkerReceipt::from_parts(
                "quark/test/01X",
                Some("deadbeef"),
                &["src/lib.rs".to_string()],
                gate,
                Some(1.5),
            )),
            ..test_message_row(from, ts, None)
        }
    }

    #[test]
    fn receipt_verdicts_track_streaks_resets_and_preservation() {
        use hadron_lattice::GateVerdict;
        let t0 = Utc::now();
        let messages = vec![
            receipt_row("agy", t0, GateVerdict::Passed),
            receipt_row("agy", t0 + Duration::seconds(1), GateVerdict::NoCommits),
            receipt_row("agy", t0 + Duration::seconds(2), GateVerdict::Passed),
            receipt_row("agy", t0 + Duration::seconds(3), GateVerdict::AlreadyOnBase),
            receipt_row("agy", t0 + Duration::seconds(4), GateVerdict::Skipped),
            receipt_row("agy", t0 + Duration::seconds(5), GateVerdict::Passed),
            receipt_row("agy", t0 + Duration::seconds(6), GateVerdict::Red),
            receipt_row("agy", t0 + Duration::seconds(7), GateVerdict::Passed),
            receipt_row(
                "agy",
                t0 + Duration::seconds(8),
                GateVerdict::Rejected { reason: "lint".into() },
            ),
            receipt_row("agy", t0 + Duration::seconds(9), GateVerdict::Passed),
            receipt_row("agy", t0 + Duration::seconds(10), GateVerdict::Conflicted),
            receipt_row("agy", t0 + Duration::seconds(11), GateVerdict::Passed),
            receipt_row("agy", t0 + Duration::seconds(12), GateVerdict::Other("note".into())),
            receipt_row("agy", t0 + Duration::seconds(13), GateVerdict::Passed),
        ];

        let view = ChamberView {
            roster: vec![test_roster_row("agy", Transport::Cli)],
            messages: messages.clone(),
            ..Default::default()
        };

        let stats = view.stats_for(&[], StatsWindow::Session, t0 + Duration::seconds(20));
        let agy = &stats.per_quark.iter().find(|(id, _)| id == "agy").unwrap().1;
        assert_eq!(agy.landed_commits, 7);
        assert_eq!(agy.gate_passes, 7);
        assert_eq!(agy.gate_attempts, 10);
        assert_eq!(agy.green_streak, 2);
        assert_eq!(agy.best_green_streak, 3);
        assert_eq!(agy.gate_pass_rate_pct(), Some(70.0));
        assert_eq!(QuarkStats::default().gate_pass_rate_pct(), None);

        let streaks = view.green_streaks_by_quark();
        assert_eq!(streaks.get("agy").copied(), Some(2));
    }

    #[test]
    fn project_and_stats_populate_kudos_and_achievements_from_lattice_ssot() {
        use hadron_lattice::{Actor, Event, Flavor, GateVerdict, Kind, QuarkId, Seat, Team, WorkerReceipt};
        use crate::model::{project_with_team, QuarkAchievement};

        let mut team = Team::default();
        team.quarks.push(Seat::cli(QuarkId::new("cli-agy"), "agy", "gemini", Flavor::Worker));
        team.quarks.push(Seat::cli(QuarkId::new("acp-agy"), "agy", "gemini", Flavor::Worker));

        let mut events = Vec::new();
        let mut landed_ids = Vec::new();
        for i in 0..5 {
            let mut ev = Event::new(
                Actor::Quark(QuarkId::new("cli-agy")),
                None,
                Kind::Message { body: format!("land {i}") },
            );
            ev = ev.with_receipt(WorkerReceipt::from_parts(
                "quark/cli-agy/01X",
                Some("deadbeef"),
                &["src/lib.rs".to_string()],
                GateVerdict::Passed,
                Some(1.0),
            ));
            landed_ids.push(ev.id);
            events.push(ev);
        }
        let react = |from: Actor, target, emoji: &str| {
            Event::new(from, None, Kind::Reaction { target, emoji: emoji.to_string() })
        };
        // 3 non-self kudos on cli-agy + 1 self reaction (excluded) + 1 toggled off (excluded).
        events.push(react(Actor::Human, landed_ids[0], "🔥"));
        events.push(react(Actor::Human, landed_ids[1], "✨"));
        events.push(react(Actor::Quark(QuarkId::new("acp-agy")), landed_ids[2], "🎯"));
        events.push(react(Actor::Quark(QuarkId::new("cli-agy")), landed_ids[0], "❤️"));
        events.push(react(Actor::Human, landed_ids[3], "👏"));
        events.push(react(Actor::Human, landed_ids[3], "👏"));

        let view = project_with_team(&events, &team, &team);
        assert_eq!(view.kudos_received("cli-agy"), 3);
        assert_eq!(view.kudos_received("acp-agy"), 0);

        let stats = view.stats_for(&[], StatsWindow::Session, Utc::now());
        let cli = &stats.per_quark.iter().find(|(id, _)| id == "cli-agy").unwrap().1;
        assert_eq!(cli.kudos_received, 3);
        assert_eq!(
            cli.achievements,
            vec![
                QuarkAchievement::FirstLand,
                QuarkAchievement::HotStreak,
                QuarkAchievement::IronGate,
                QuarkAchievement::CrowdFavorite,
            ]
        );
        let acp = &stats.per_quark.iter().find(|(id, _)| id == "acp-agy").unwrap().1;
        assert_eq!(acp.kudos_received, 0);
        assert!(acp.achievements.is_empty());
    }
}
