use super::*;

const EVAL_TREND_UI_SESSIONS: usize = 8;

#[derive(Clone, Debug, PartialEq)]
pub(super) struct CachedEvalTrend {
    pub(super) field_path: std::path::PathBuf,
    pub(super) sessions_fingerprint: u64,
    pub(super) roster_fingerprint: u64,
    pub(super) trend: Option<hadron_gluon::eval::TrajectoryTrendReport>,
}

impl CachedEvalTrend {
    pub(super) fn matches(
        &self,
        field_path: &std::path::Path,
        sessions_fp: u64,
        roster_fp: u64,
    ) -> bool {
        self.field_path == field_path
            && self.sessions_fingerprint == sessions_fp
            && self.roster_fingerprint == roster_fp
    }
}

thread_local! {
    /// Cached multi-session trend report stored inside `stats/eval.rs` so `app/mod.rs`
    /// remains untouched. Keyed by `gpui::EntityId` (UI-thread-only GPUI state).
    static CACHED_EVAL_TREND: std::cell::RefCell<
        std::collections::HashMap<gpui::EntityId, CachedEvalTrend>,
    > = std::cell::RefCell::new(std::collections::HashMap::new());
    static EVAL_TREND_COMPUTING: std::cell::RefCell<std::collections::HashSet<gpui::EntityId>> =
        std::cell::RefCell::new(std::collections::HashSet::new());
}

fn cached_trend_for(
    entity_id: gpui::EntityId,
    field_path: &std::path::Path,
) -> Option<hadron_gluon::eval::TrajectoryTrendReport> {
    CACHED_EVAL_TREND.with(|cell| {
        cell.borrow()
            .get(&entity_id)
            .filter(|c| c.field_path == field_path)
            .and_then(|c| c.trend.clone())
    })
}

fn is_trend_cached(
    entity_id: gpui::EntityId,
    field_path: &std::path::Path,
    sessions_fp: u64,
    roster_fp: u64,
) -> bool {
    CACHED_EVAL_TREND.with(|cell| {
        cell.borrow()
            .get(&entity_id)
            .is_some_and(|c| c.matches(field_path, sessions_fp, roster_fp))
    })
}

fn is_trend_computing(entity_id: gpui::EntityId) -> bool {
    EVAL_TREND_COMPUTING.with(|cell| cell.borrow().contains(&entity_id))
}

fn set_trend_computing(entity_id: gpui::EntityId, active: bool) {
    EVAL_TREND_COMPUTING.with(|cell| {
        let mut set = cell.borrow_mut();
        if active {
            set.insert(entity_id);
        } else {
            set.remove(&entity_id);
        }
    });
}

fn store_cached_trend(entity_id: gpui::EntityId, entry: CachedEvalTrend) {
    CACHED_EVAL_TREND.with(|cell| {
        let mut map = cell.borrow_mut();
        if map.len() >= 16 && !map.contains_key(&entity_id) {
            map.clear();
        }
        map.insert(entity_id, entry);
    });
}

impl Chamber {
    /// Compact scope filter pills (`Current` / `Last 5` / `Last 10`) for Swarm Eval & Health.
    fn eval_scope_tabs(&self, id: &'static str, cx: &mut Context<Self>) -> impl IntoElement {
        let selected = self.eval_scope;
        widgets::capsule_tab_bar(id)
            .gap_0p5()
            .p_0p5()
            .children(EvalScope::ALL.map(|scope| {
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
    pub(in crate::app::render) fn ensure_eval_computed(&self, cx: &mut Context<Self>) {
        let scope = self.eval_scope;
        let events_fp = eval_scope_fingerprint(
            &self.events,
            &self.sessions,
            self.archived_messages.len(),
            scope,
        );
        let resolved_team = resolve_team(&self.team, &self.global);
        let roster_fp = eval_roster_fingerprint(&resolved_team);

        let entity_id = cx.entity_id();
        let sessions_fp = eval_scope_fingerprint(
            &self.events,
            &self.sessions,
            self.archived_messages.len(),
            EvalScope::Recent10,
        );
        let is_cached = self
            .cached_eval_report
            .borrow()
            .as_ref()
            .is_some_and(|c| c.matches(scope, events_fp, roster_fp));
        let need_report = !is_cached && !self.eval_computing.borrow().contains(&scope);
        let need_trend = !is_trend_cached(entity_id, &self.path, sessions_fp, roster_fp)
            && !is_trend_computing(entity_id);
        if !need_report && !need_trend {
            return;
        }

        if need_report {
            self.eval_computing.borrow_mut().insert(scope);
        }
        if need_trend {
            set_trend_computing(entity_id, true);
        }
        let events = self.events.clone();
        let field_path = self.path.clone();

        cx.spawn(async move |this, cx| {
            let trend_field_path = field_path.clone();
            let (report_result, trend_result) = cx
                .background_executor()
                .spawn(async move {
                    let report_pair = if need_report {
                        let recent = scope.recent_archives();
                        if recent == 0 {
                            let skills = actions::resolve_skill_corpus_for_field(&field_path);
                            let roster = actions::roster_cards_from_team(&resolved_team);
                            let report =
                                hadron_gluon::eval::evaluate_field_events(&events, &roster, &skills);
                            let baseline_delta = if report.total_turns > 0 {
                                hadron_gluon::eval::evaluate_recent_archives_only(
                                    &field_path,
                                    None,
                                    EvalScope::Recent5.recent_archives(),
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
                            Some((report, baseline_delta))
                        } else {
                            let report = match hadron_gluon::eval::evaluate_field_with_recent(
                                &field_path,
                                None,
                                recent,
                            ) {
                                Ok(report) => report,
                                Err(_) => {
                                    let skills =
                                        actions::resolve_skill_corpus_for_field(&field_path);
                                    let roster =
                                        actions::roster_cards_from_team(&resolved_team);
                                    hadron_gluon::eval::evaluate_field_events(
                                        &events, &roster, &skills,
                                    )
                                }
                            };
                            Some((report, None))
                        }
                    } else {
                        None
                    };

                    let trend_opt = if need_trend {
                        Some(
                            hadron_gluon::eval::evaluate_field_trend(
                                &trend_field_path,
                                None,
                                EVAL_TREND_UI_SESSIONS,
                            )
                            .ok(),
                        )
                    } else {
                        None
                    };

                    (report_pair, trend_opt)
                })
                .await;

            if need_trend {
                set_trend_computing(entity_id, false);
            }
            let _ = this.update(cx, |chamber, cx| {
                if need_report {
                    chamber.eval_computing.borrow_mut().remove(&scope);
                    if let Some((report, baseline_delta)) = report_result {
                        if chamber.eval_scope == scope {
                            *chamber.cached_eval_report.borrow_mut() = Some(CachedEvalReport {
                                scope,
                                events_fingerprint: events_fp,
                                roster_fingerprint: roster_fp,
                                report,
                                baseline_delta,
                            });
                        }
                    }
                }
                if need_trend {
                    if let Some(trend) = trend_result {
                        store_cached_trend(
                            entity_id,
                            CachedEvalTrend {
                                field_path: chamber.path.clone(),
                                sessions_fingerprint: sessions_fp,
                                roster_fingerprint: roster_fp,
                                trend,
                            },
                        );
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Compact **Swarm Eval & Health** card in `ChatTab::Stats` reading strictly from
    /// in-memory `cached_eval_report` and `cached_dream_summary`.
    pub(super) fn swarm_eval_health_card(&self, cx: &mut Context<Self>) -> impl IntoElement {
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

            if scope == EvalScope::Current {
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
                EvalScope::Current => "Evaluating live field trajectory off-thread…",
                EvalScope::Recent5 => {
                    "Evaluating active + last 5 archived sessions off-thread…"
                }
                EvalScope::Recent10 => {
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

        let entity_id = cx.entity_id();
        let trend_report = cached_trend_for(entity_id, &self.path);
        let trend_loading = is_trend_computing(entity_id);
        card.child(swarm_eval_trend_box(trend_report.as_ref(), trend_loading))
            .child(swarm_eval_dream_box(dream_summary))
    }
}

/// Seven KPI tiles for `Swarm Eval & Health` with `px(140.0)` minimum tile width so
/// multi-word badges and compound values wrap cleanly within their cards.
pub(super) fn swarm_eval_kpi_grid(report: &hadron_gluon::eval::TrajectoryEvalReport) -> gpui::Div {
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
pub(super) fn swarm_eval_per_quark_row(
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
pub(super) fn swarm_eval_reliability_box(incident_lines: Vec<(EvalHealthLevel, String)>) -> gpui::Div {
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

/// Compact multi-session trend history table + gate pass-rate sparkline bar strip.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct TrendSparkBar {
    pub(super) session_id: String,
    pub(super) short_label: String,
    pub(super) pass_rate: Option<f64>,
    pub(super) bar_height_px: f32,
    pub(super) tone: EvalTrendTone,
    pub(super) tooltip: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct TrendTableRow {
    pub(super) session_id: String,
    pub(super) is_active: bool,
    pub(super) turns: usize,
    pub(super) turn_errors: usize,
    pub(super) turn_p50_label: String,
    pub(super) gate_label: String,
    pub(super) gate_p50_label: String,
    pub(super) double_wakes: usize,
    pub(super) misfires: usize,
    pub(super) advisories: usize,
    pub(super) gate_tone: EvalTrendTone,
}

pub(super) fn eval_trend_short_label(session_id: &str, is_active: bool) -> String {
    if is_active || session_id == "active" {
        return "active".to_string();
    }
    let bytes = session_id.as_bytes();
    if bytes.len() >= 13
        && bytes[8] == b'_'
        && bytes[..8].iter().all(u8::is_ascii_digit)
        && bytes[9..13].iter().all(u8::is_ascii_digit)
    {
        return format!(
            "{}-{} {}:{}",
            &session_id[4..6],
            &session_id[6..8],
            &session_id[9..11],
            &session_id[11..13]
        );
    }
    let char_count = session_id.chars().count();
    if char_count <= 12 {
        session_id.to_string()
    } else {
        session_id.chars().take(11).collect::<String>() + "…"
    }
}

pub(super) fn eval_trend_gate_tone(pass_rate: Option<f64>) -> EvalTrendTone {
    match pass_rate {
        Some(r) if r.is_finite() => {
            if r >= 0.90 {
                EvalTrendTone::Improved
            } else if r >= 0.60 {
                EvalTrendTone::Warning
            } else {
                EvalTrendTone::Regressed
            }
        }
        _ => EvalTrendTone::Neutral,
    }
}

pub(super) fn eval_trend_spark_bars(
    trend: &hadron_gluon::eval::TrajectoryTrendReport,
) -> Vec<TrendSparkBar> {
    trend
        .sessions
        .iter()
        .map(|entry| {
            let r = &entry.report;
            let pass_rate = r.gate.pass_rate.filter(|v| v.is_finite()).map(|v| v.clamp(0.0, 1.0));
            let bar_height_px = match pass_rate {
                Some(rate) => 4.0 + (rate as f32 * 24.0),
                None => 3.0,
            };
            let tone = eval_trend_gate_tone(pass_rate);
            let total_gate = r.gate.passed + r.gate.blocked;
            let rate_str = pass_rate
                .map(|v| format!("{:.0}%", v * 100.0))
                .unwrap_or_else(|| "n/a".to_string());
            let short_label = eval_trend_short_label(&entry.session_id, entry.is_active);
            let tooltip = format!(
                "{} — gate {}/{} ({rate_str}), {} turn(s), {} err",
                entry.session_id, r.gate.passed, total_gate, r.total_turns, r.reliability.turn_errors
            );
            TrendSparkBar {
                session_id: entry.session_id.clone(),
                short_label,
                pass_rate,
                bar_height_px,
                tone,
                tooltip,
            }
        })
        .collect()
}

/// Newest-first history rows for the compact `Multi-Session Trend` table.
pub(super) fn eval_trend_table_rows(
    trend: &hadron_gluon::eval::TrajectoryTrendReport,
) -> Vec<TrendTableRow> {
    trend
        .sessions
        .iter()
        .rev()
        .map(|entry| {
            let r = &entry.report;
            let pass_rate = r.gate.pass_rate.filter(|v| v.is_finite()).map(|v| v.clamp(0.0, 1.0));
            let gate_label = eval_gate_pass_rate_label(&r.gate);
            TrendTableRow {
                session_id: entry.session_id.clone(),
                is_active: entry.is_active,
                turns: r.total_turns,
                turn_errors: r.reliability.turn_errors,
                turn_p50_label: eval_latency_p50_label(&r.turn_latency),
                gate_label,
                gate_p50_label: eval_latency_p50_label(&r.gate_latency),
                double_wakes: r.double_wake_incidents.len(),
                misfires: r.skill_misfires.len(),
                advisories: r.reliability.liveness_advisories
                    + r.reliability.evidence_claim_advisories,
                gate_tone: eval_trend_gate_tone(pass_rate),
            }
        })
        .collect()
}

pub(super) fn eval_trend_delta_summary_pills(
    delta: &hadron_gluon::eval::TrendDelta,
) -> Vec<EvalTrendPill> {
    let mut pills = Vec::with_capacity(3);
    if let Some(rate_d) = delta.gate_pass_rate_delta {
        if let Some(pill) = format_rate_trend_pill("Gate", rate_d) {
            pills.push(pill);
        }
    }
    if let Some(lat_d) = delta.gate_latency_p50_delta {
        if let Some(pill) = format_latency_trend_pill("Gate p50", lat_d) {
            pills.push(pill);
        }
    }
    if delta.turn_errors_delta != 0 {
        pills.push(EvalTrendPill {
            label: format!("Err {:+}", delta.turn_errors_delta),
            tone: if delta.turn_errors_delta < 0 {
                EvalTrendTone::Improved
            } else {
                EvalTrendTone::Regressed
            },
        });
    }
    pills
}

pub(super) fn swarm_eval_trend_box(
    trend: Option<&hadron_gluon::eval::TrajectoryTrendReport>,
    is_loading: bool,
) -> gpui::Div {
    let mut box_el = v_flex()
        .w_full()
        .min_w_0()
        .p_2p5()
        .gap_2()
        .rounded_md()
        .bg(theme::glass_card())
        .border_1()
        .border_color(theme::hairline_border())
        .when(cfg!(test), |this| {
            this.debug_selector(|| "swarm-eval-trend-box".into())
        });

    let header_count = trend.map_or(0, |t| t.sessions.len());
    let mut header_right = h_flex().min_w_0().items_center().flex_wrap().gap_1p5();
    if let Some(delta) = trend.and_then(|t| t.latest_vs_previous.as_ref()) {
        for pill in eval_trend_delta_summary_pills(delta) {
            let color = eval_trend_tone_color(pill.tone);
            header_right = header_right.child(
                div()
                    .px_1p5()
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
    }
    header_right = header_right.child(
        div()
            .text_xs()
            .text_color(theme::text_muted())
            .child(format!("{header_count} session(s)")),
    );

    box_el = box_el.child(
        h_flex()
            .w_full()
            .min_w_0()
            .justify_between()
            .items_center()
            .flex_wrap()
            .gap_1p5()
            .child(
                div()
                    .text_xs()
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(theme::text_secondary())
                    .child("Multi-Session Trend"),
            )
            .child(header_right),
    );

    let Some(trend) = trend else {
        let msg = if is_loading {
            "Loading multi-session trend history off-thread…"
        } else {
            "No archived session history yet — complete a session to populate trends."
        };
        return box_el.child(
            div()
                .w_full()
                .min_w_0()
                .text_xs()
                .text_color(theme::text_muted())
                .child(msg),
        );
    };

    let bars = eval_trend_spark_bars(trend);
    if bars.is_empty() {
        return box_el.child(
            div()
                .w_full()
                .min_w_0()
                .text_xs()
                .text_color(theme::text_muted())
                .child("No sessions available for trend history."),
        );
    }

    // Gate pass-rate sparkline bar strip (oldest -> newest).
    let first_label = bars.first().map(|b| b.short_label.clone()).unwrap_or_default();
    let last_label = bars.last().map(|b| b.short_label.clone()).unwrap_or_default();
    let mut strip = h_flex()
        .w_full()
        .min_w_0()
        .h(px(36.0))
        .px_1p5()
        .pt_1()
        .pb_0p5()
        .gap_1()
        .items_end()
        .rounded_sm()
        .bg(theme::bg_elevated())
        .border_1()
        .border_color(theme::hairline_border());
    for (ix, bar) in bars.into_iter().enumerate() {
        let bar_color = eval_trend_tone_color(bar.tone);
        let tip = bar.tooltip;
        let fill_opacity = if bar.pass_rate.is_some() { 0.82 } else { 0.35 };
        strip = strip.child(
            div()
                .id(("stats-eval-trend-bar", ix))
                .flex_1()
                .min_w(px(6.0))
                .h(px(bar.bar_height_px))
                .rounded_t_sm()
                .bg(bar_color.opacity(fill_opacity))
                .border_1()
                .border_color(bar_color.opacity(0.45))
                .tooltip(move |window, cx| {
                    Tooltip::new(SharedString::from(tip.clone())).build(window, cx)
                }),
        );
    }

    box_el = box_el.child(
        v_flex()
            .w_full()
            .min_w_0()
            .gap_1()
            .child(
                h_flex()
                    .w_full()
                    .min_w_0()
                    .justify_between()
                    .items_center()
                    .text_xs()
                    .text_color(theme::text_muted())
                    .child("Gate pass-rate sparkline (oldest -> newest)")
                    .child(format!("{first_label}  …  {last_label}")),
            )
            .child(strip),
    );

    // Compact history table (newest first).
    let rows = eval_trend_table_rows(trend);
    let mut table = v_flex()
        .w_full()
        .min_w_0()
        .gap_1()
        .overflow_hidden()
        .child(
            h_flex()
                .w_full()
                .min_w_0()
                .items_center()
                .gap_2()
                .px_2()
                .text_xs()
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(theme::text_muted())
                .child(div().flex_1().min_w_0().child("Session"))
                .child(div().w(px(40.0)).flex_shrink_0().text_right().child("Turns"))
                .child(div().w(px(32.0)).flex_shrink_0().text_right().child("Err"))
                .child(div().w(px(86.0)).flex_shrink_0().child("Gate"))
                .child(
                    div()
                        .w(px(54.0))
                        .flex_shrink_0()
                        .text_right()
                        .child("Gate p50"),
                )
                .child(
                    div()
                        .w(px(68.0))
                        .flex_shrink_0()
                        .text_right()
                        .child("DW/Mis/Adv"),
                ),
        );

    for (ix, row) in rows.into_iter().enumerate() {
        let gate_color = eval_trend_tone_color(row.gate_tone);
        let err_color = if row.turn_errors > 0 {
            theme::error()
        } else {
            theme::text_muted()
        };
        let session_label = eval_trend_short_label(&row.session_id, row.is_active);
        let full_session_tip = row.session_id.clone();
        let adv_color = if row.double_wakes > 0 {
            theme::error()
        } else if row.misfires > 0 || row.advisories > 0 {
            theme::warning()
        } else {
            theme::text_muted()
        };
        table = table.child(
            h_flex()
                .id(("stats-eval-trend-row", ix))
                .w_full()
                .min_w_0()
                .items_center()
                .gap_2()
                .px_2()
                .py_0p5()
                .rounded_sm()
                .bg(theme::bg_elevated())
                .border_1()
                .border_color(if row.is_active {
                    theme::accent().opacity(0.35).into()
                } else {
                    theme::hairline_border()
                })
                .hover(|s| s.bg(theme::surface_hover()).border_color(theme::border()))
                .text_xs()
                .child(
                    div()
                        .id(("stats-eval-trend-session", ix))
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .font_weight(if row.is_active {
                            gpui::FontWeight::SEMIBOLD
                        } else {
                            gpui::FontWeight::NORMAL
                        })
                        .text_color(if row.is_active {
                            theme::accent()
                        } else {
                            theme::text()
                        })
                        .tooltip(move |window, cx| {
                            Tooltip::new(SharedString::from(full_session_tip.clone()))
                                .build(window, cx)
                        })
                        .child(session_label),
                )
                .child(
                    div()
                        .w(px(40.0))
                        .flex_shrink_0()
                        .text_right()
                        .text_color(theme::text_secondary())
                        .child(row.turns.to_string()),
                )
                .child(
                    div()
                        .w(px(32.0))
                        .flex_shrink_0()
                        .text_right()
                        .text_color(err_color)
                        .child(row.turn_errors.to_string()),
                )
                .child(
                    div()
                        .w(px(86.0))
                        .flex_shrink_0()
                        .truncate()
                        .text_color(gate_color)
                        .child(row.gate_label),
                )
                .child(
                    div()
                        .w(px(54.0))
                        .flex_shrink_0()
                        .text_right()
                        .text_color(theme::text_secondary())
                        .child(row.gate_p50_label),
                )
                .child(
                    div()
                        .w(px(68.0))
                        .flex_shrink_0()
                        .text_right()
                        .text_color(adv_color)
                        .child(format!(
                            "{}/{}/{}",
                            row.double_wakes, row.misfires, row.advisories
                        )),
                ),
        );
    }

    box_el.child(table)
}

/// Nucleus / Dream health summary box inside `Swarm Eval & Health`.
pub(super) fn swarm_eval_dream_box(dream_summary: Option<&hadron_lattice::dream::DreamSummary>) -> gpui::Div {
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum EvalHealthLevel {
    Evaluating,
    Healthy,
    Warning,
    Alert,
}

pub(super) fn eval_health_level_color(level: EvalHealthLevel) -> gpui::Rgba {
    match level {
        EvalHealthLevel::Evaluating => theme::text_muted(),
        EvalHealthLevel::Healthy => theme::success(),
        EvalHealthLevel::Warning => theme::warning(),
        EvalHealthLevel::Alert => theme::error(),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum EvalTrendTone {
    Neutral,
    Improved,
    Warning,
    Regressed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct EvalTrendPill {
    pub(super) label: String,
    pub(super) tone: EvalTrendTone,
}

pub(super) fn eval_trend_tone_color(tone: EvalTrendTone) -> gpui::Rgba {
    match tone {
        EvalTrendTone::Neutral => theme::text_muted(),
        EvalTrendTone::Improved => theme::success(),
        EvalTrendTone::Warning => theme::warning(),
        EvalTrendTone::Regressed => theme::error(),
    }
}

/// Compute `Current` vs. strictly-archived baseline comparison only when the current
/// session has recorded turns and at least one non-empty archived session exists.
pub(super) fn eval_current_vs_archive_baseline(
    archived_sessions: std::num::NonZeroUsize,
    archives_report: &hadron_gluon::eval::TrajectoryEvalReport,
    current: &hadron_gluon::eval::TrajectoryEvalReport,
) -> Option<EvalBaselineComparison> {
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
    Some(EvalBaselineComparison {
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
pub(super) fn eval_trend_pills(baseline: &EvalBaselineComparison) -> Vec<EvalTrendPill> {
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

pub(super) fn eval_latency_p50_label(lat: &hadron_gluon::eval::LatencySummary) -> String {
    match lat.p50_secs {
        Some(p50) if lat.samples > 0 && p50.is_finite() && p50 >= 0.0 => format!("{p50:.1}s"),
        _ => "n/a".to_string(),
    }
}

pub(super) fn eval_latency_note_and_tooltip(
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
pub(super) struct PerQuarkEvalRow {
    pub(super) quark_id: String,
    pub(super) turns: usize,
    pub(super) turn_errors: usize,
    pub(super) gate_passed: usize,
    pub(super) gate_blocked: usize,
    pub(super) cache_hit_label: String,
    pub(super) turn_p50_label: String,
}

pub(super) fn per_quark_eval_rows(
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
pub(super) struct DreamHealthDisplay {
    pub(super) header: String,
    pub(super) lines: Vec<(bool, String)>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ReliabilityHealthDisplay {
    pub(super) summary: String,
    pub(super) items: Vec<(EvalHealthLevel, String)>,
}

fn severe_reliability_error_count(r: &hadron_gluon::eval::RuntimeReliabilitySummary) -> usize {
    r.turn_errors + r.worktree_errors + r.orchestrator_halts
}

pub(super) fn reliability_warning_count(r: &hadron_gluon::eval::RuntimeReliabilitySummary) -> usize {
    r.stream_error_retries
        + r.quota_depleted_skips
        + r.liveness_advisories
        + r.evidence_claim_advisories
        + r.orchestrator_recoveries
}

pub(super) fn reliability_issue_count(r: &hadron_gluon::eval::RuntimeReliabilitySummary) -> usize {
    severe_reliability_error_count(r) + reliability_warning_count(r)
}

pub(super) fn has_severe_reliability_error(r: &hadron_gluon::eval::RuntimeReliabilitySummary) -> bool {
    severe_reliability_error_count(r) > 0
}

const RELIABILITY_BREAKDOWN_LIMIT: usize = 6;

/// Format a descending-by-count (tie-breaking alphabetically) breakdown map for UI display.
pub(super) fn format_reliability_breakdown(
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

pub(super) fn eval_reliability_display(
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

pub(super) fn eval_scope_fingerprint(
    events: &[hadron_lattice::Event],
    sessions: &[crate::model::SessionInfo],
    archived_messages_len: usize,
    scope: EvalScope,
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

pub(super) fn eval_events_fingerprint(events: &[hadron_lattice::Event]) -> u64 {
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

pub(super) fn eval_roster_fingerprint(team: &hadron_lattice::Team) -> u64 {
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

pub(super) fn eval_gate_pass_rate_label(gate: &hadron_gluon::eval::GateSummary) -> String {
    let total = gate.passed + gate.blocked;
    match gate.pass_rate {
        Some(rate) => format!("{:.0}% ({}/{})", rate * 100.0, gate.passed, total),
        None => format!("n/a ({}/{})", gate.passed, total),
    }
}

pub(super) fn eval_cache_hit_label(ratio: Option<f64>) -> String {
    ratio
        .map(|r| format!("{:.1}%", r * 100.0))
        .unwrap_or_else(|| "n/a".to_string())
}

pub(super) fn actionable_dream_issue_count(d: &hadron_lattice::dream::DreamSummary) -> usize {
    d.dead_index_links.len()
        + d.duplicate_index_slugs.len()
        + d.orphan_notes.len()
        + d.oversized_feature_rows.len()
        + d.stale_worktrees_found
}

pub(super) fn eval_health_badge(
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

pub(super) fn dream_health_advisories(dream: Option<&hadron_lattice::dream::DreamSummary>) -> DreamHealthDisplay {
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
