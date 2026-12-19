//! Dedicated, display-only Scheduled Tasks view rendered inside `Mission > Schedules`.
//!
//! Reads strictly from in-memory `Chamber` fields (`self.cached_schedule_registry`,
//! `self.cached_schedule_due_statuses`). All mutations (`Run Now`, `Enable`/`Disable`)
//! run off the UI thread via `background_executor` and reconcile via `ScheduleSnapshot`.

use std::collections::HashMap;

use gpui_component::ActiveTheme;
use hadron_lattice::{DueStatus, ScheduledJob};

use super::*;

/// Computes the compact badge shown on the `Mission > Schedules` capsule tab.
///
/// Returns `Some((label, is_urgent))`:
/// - `("{due} due", true)` when any enabled job is `Due`, `OverdueAsk`, or `MissingTask`
/// - `("{enabled} active", false)` when at least one job is enabled and none are due
/// - `None` when there are no jobs or all jobs are disabled
pub(crate) fn schedules_tab_badge(
    jobs: &[ScheduledJob],
    due_statuses: &HashMap<String, DueStatus>,
) -> Option<(String, bool)> {
    let mut enabled_count = 0usize;
    let mut urgent_count = 0usize;

    for job in jobs {
        if !job.enabled {
            continue;
        }
        enabled_count += 1;
        if let Some(status) = due_statuses.get(&job.id) {
            if matches!(
                status,
                DueStatus::Due { .. }
                    | DueStatus::OverdueAsk { .. }
                    | DueStatus::MissingTask { .. }
            ) {
                urgent_count += 1;
            }
        }
    }

    if urgent_count > 0 {
        Some((format!("{urgent_count} due"), true))
    } else if enabled_count > 0 {
        Some((format!("{enabled_count} active"), false))
    } else {
        None
    }
}

/// Resolves semantic status pill text, foreground color, and border tint for a job.
pub(crate) fn schedule_status_style(
    enabled: bool,
    due: &DueStatus,
) -> (&'static str, gpui::Rgba, gpui::Rgba) {
    if !enabled {
        let c = theme::text_muted();
        return ("Disabled", c, theme::hairline_border().into());
    }
    match due {
        DueStatus::MissingTask { .. } => {
            let c = theme::error();
            ("Missing TASK.md", c, c.opacity(0.45))
        }
        DueStatus::OverdueAsk { .. } => {
            let c = theme::warning();
            ("Overdue", c, c.opacity(0.45))
        }
        DueStatus::Due { .. } => {
            let c = theme::accent();
            ("Due Now", c, c.opacity(0.45))
        }
        DueStatus::NotDue => {
            let c = theme::success();
            ("Enabled", c, c.opacity(0.35))
        }
    }
}

fn format_last_run(job: &ScheduledJob) -> String {
    job.last_run_at
        .map(|t| format!("Last run: {} UTC", t.format("%Y-%m-%d %H:%M")))
        .unwrap_or_else(|| "Last run: Never".to_string())
}

impl Chamber {
    /// Full-pane scrollable `Mission > Schedules` subtab view (wired in Wave 2 Task 4).
    pub(super) fn render_schedules_tab(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let jobs = &self.cached_schedule_registry.jobs;
        let total = jobs.len();
        let enabled = jobs.iter().filter(|j| j.enabled).count();
        let due_count = jobs
            .iter()
            .filter(|j| {
                j.enabled
                    && matches!(
                        self.cached_schedule_due_statuses.get(&j.id),
                        Some(
                            DueStatus::Due { .. }
                                | DueStatus::OverdueAsk { .. }
                                | DueStatus::MissingTask { .. }
                        )
                    )
            })
            .count();

        let summary_strip = h_flex()
            .w_full()
            .flex_wrap()
            .gap_2()
            .items_center()
            .child(self.schedule_kpi_pill("Total", total.to_string(), theme::text()))
            .child(self.schedule_kpi_pill(
                "Active",
                enabled.to_string(),
                if enabled > 0 {
                    theme::success()
                } else {
                    theme::text_muted()
                },
            ))
            .child(self.schedule_kpi_pill(
                "Attention",
                due_count.to_string(),
                if due_count > 0 {
                    theme::warning()
                } else {
                    theme::text_muted()
                },
            ));

        let content = v_flex()
            .gap_2()
            .p_2()
            .w_full()
            .when(total > 0, |col| col.child(summary_strip))
            .child(self.render_schedules_card(cx));

        div()
            .flex_1()
            .min_h_0()
            .relative()
            .child(
                div()
                    .id("schedules-scroll")
                    .size_full()
                    .overflow_y_scroll()
                    .track_scroll(&self.tasks_scroll)
                    .text_sm()
                    .text_color(theme::text())
                    .child(content),
            )
            .child(
                div().absolute().top_0().bottom_0().right_0().child(
                    Scrollbar::vertical(&self.tasks_scroll).mode(ScrollbarMode::Always),
                ),
            )
    }

    fn schedule_kpi_pill(
        &self,
        label: &'static str,
        value: String,
        value_color: gpui::Rgba,
    ) -> impl IntoElement {
        h_flex()
            .px_2()
            .py_1()
            .gap_1p5()
            .items_center()
            .rounded_md()
            .bg(theme::glass_card())
            .border_1()
            .border_color(theme::hairline_border())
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
                    .text_color(value_color)
                    .child(value),
            )
    }

    /// Reusable Scheduled Tasks card displaying in-memory `.hadron/schedules/schedules.json`
    /// jobs with semantic status pills, cron details, missed-policy badges, and off-thread
    /// `Run Now` / `Enable` / `Disable` controls.
    pub(super) fn render_schedules_card(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let repo_root = crate::vcs::repo_root_of(&self.path).to_path_buf();
        let schedule_reg = &self.cached_schedule_registry;
        let enabled_schedules = schedule_reg.jobs.iter().filter(|j| j.enabled).count();
        let total_schedules = schedule_reg.jobs.len();

        let manage_btn = widgets::chip_button("mission-manage-schedules-btn")
            .flex()
            .items_center()
            .gap_1()
            .bg(theme::accent_soft())
            .border_color(theme::accent().opacity(0.45))
            .text_color(theme::accent())
            .hover(|s| s.bg(theme::accent().opacity(0.22)))
            .child(Icon::new(if total_schedules == 0 {
                IconName::Plus
            } else {
                IconName::Settings2
            }).xsmall())
            .child(if total_schedules == 0 {
                "Add Schedule"
            } else {
                "Manage"
            })
            .on_click(cx.listener(|this, _, window, cx| {
                this.settings_open = true;
                this.select_settings_target(
                    crate::app::providers::SettingsTarget::Schedules,
                    window,
                    cx,
                );
            }));

        let mut schedules_card = v_flex()
            .w_full()
            .p_2p5()
            .gap_2()
            .rounded_lg()
            .bg(theme::glass_card())
            .border_1()
            .border_color(theme::hairline_border())
            .child(
                h_flex()
                    .w_full()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        h_flex()
                            .items_center()
                            .gap_2()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(gpui::FontWeight::BOLD)
                                    .text_color(theme::text())
                                    .child("Scheduled Tasks"),
                            )
                            .child(
                                div()
                                    .px_1p5()
                                    .py_0p5()
                                    .rounded_full()
                                    .bg(theme::bg_surface_raised())
                                    .border_1()
                                    .border_color(theme::hairline_border())
                                    .text_xs()
                                    .text_color(theme::text_muted())
                                    .child(format!("{enabled_schedules}/{total_schedules} active")),
                            ),
                    )
                    .child(manage_btn),
            );

        if schedule_reg.jobs.is_empty() {
            let accent = theme::accent();
            let accent_fg = theme::contrast_foreground_for_bg(accent);
            let add_cta = widgets::chip_button("mission-add-schedule-btn")
                .flex()
                .items_center()
                .gap_1()
                .px_2p5()
                .py_1()
                .bg(accent)
                .border_color(accent)
                .text_color(accent_fg)
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .hover(|s| {
                    let h = theme::accent_secondary();
                    s.bg(h)
                        .border_color(h)
                        .text_color(theme::contrast_foreground_for_bg(h))
                })
                .child(Icon::new(IconName::Plus).xsmall())
                .child("Add Schedule")
                .on_click(cx.listener(|this, _, window, cx| {
                    this.settings_open = true;
                    this.select_settings_target(
                        crate::app::providers::SettingsTarget::Schedules,
                        window,
                        cx,
                    );
                }));

            schedules_card = schedules_card.child(
                v_flex()
                    .w_full()
                    .items_center()
                    .gap_2()
                    .py_5()
                    .px_3()
                    .rounded_md()
                    .bg(theme::bg_elevated())
                    .border_1()
                    .border_color(theme::hairline_border())
                    .child(
                        div()
                            .text_xs()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(theme::text_secondary())
                            .child("No scheduled tasks configured"),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme::text_muted())
                            .child(
                                "Automate recurring audits, summaries, or checks via .hadron/schedules/schedules.json.",
                            ),
                    )
                    .child(add_cta),
            );
            return schedules_card;
        }

        let mono_font = cx.theme().mono_font_family.clone();
        let mut sched_rows = v_flex().gap_1p5().w_full();

        for (idx, job) in schedule_reg.jobs.iter().enumerate() {
            let job_id = job.id.clone();
            let freq_str = hadron_lattice::describe_cron(&job.cron);
            let cron_str = job.cron.clone();
            let target_str = job.target.clone();
            let missed_label = job.missed_policy.label();
            let enabled = job.enabled;
            let due = self
                .cached_schedule_due_statuses
                .get(&job.id)
                .cloned()
                .unwrap_or(DueStatus::NotDue);
            let (status_text, status_color, status_border) = schedule_status_style(enabled, &due);
            let last_run = format_last_run(job);

            let run_id = job_id.clone();
            let run_root = repo_root.clone();
            let tog_id = job_id.clone();
            let tog_root = repo_root.clone();

            let row_border: gpui::Rgba = if enabled
                && matches!(
                    due,
                    DueStatus::OverdueAsk { .. } | DueStatus::MissingTask { .. }
                )
            {
                status_color.opacity(0.4)
            } else {
                theme::hairline_border().into()
            };

            sched_rows = sched_rows.child(
                v_flex()
                    .id(("mission-schedule-row", idx))
                    .w_full()
                    .gap_1p5()
                    .p_2p5()
                    .rounded_md()
                    .bg(theme::bg_elevated())
                    .border_1()
                    .border_color(row_border)
                    .hover(|s| s.bg(theme::surface_hover()))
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
                                    .flex_1()
                                    .min_w_0()
                                    .child(
                                        div()
                                            .text_xs()
                                            .font_weight(gpui::FontWeight::BOLD)
                                            .text_color(if enabled {
                                                theme::text()
                                            } else {
                                                theme::text_muted()
                                            })
                                            .truncate()
                                            .child(job.name.clone()),
                                    )
                                    .child(
                                        div()
                                            .flex_shrink_0()
                                            .px_1p5()
                                            .py_0p5()
                                            .rounded_sm()
                                            .bg(theme::bg_surface())
                                            .border_1()
                                            .border_color(status_border)
                                            .text_xs()
                                            .font_weight(gpui::FontWeight::SEMIBOLD)
                                            .text_color(status_color)
                                            .child(status_text),
                                    ),
                            )
                            .child(
                                h_flex()
                                    .flex_shrink_0()
                                    .items_center()
                                    .gap_1()
                                    .child(
                                        widgets::chip_button(("mission-sched-run", idx))
                                            .flex()
                                            .items_center()
                                            .gap_1()
                                            .bg(theme::accent_soft())
                                            .border_color(theme::accent().opacity(0.4))
                                            .text_color(theme::accent())
                                            .font_weight(gpui::FontWeight::SEMIBOLD)
                                            .hover(|s| s.bg(theme::accent().opacity(0.22)))
                                            .child(Icon::new(IconName::Play).xsmall())
                                            .child("Run Now")
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.run_scheduled_job(&run_id, &run_root, cx);
                                                this.refresh_schedules_in_background(cx);
                                                cx.notify();
                                            })),
                                    )
                                    .child(
                                        widgets::chip_button(("mission-sched-toggle", idx))
                                            .bg(theme::bg_surface())
                                            .border_color(theme::border())
                                            .text_color(theme::text_secondary())
                                            .hover(|s| s.bg(theme::surface_hover()))
                                            .child(if enabled { "Disable" } else { "Enable" })
                                            .on_click(cx.listener(move |_, _, _, cx| {
                                                let root = tog_root.clone();
                                                let id = tog_id.clone();
                                                cx.spawn(async move |this, cx| {
                                                    let (toggle_res, snap) = cx
                                                        .background_executor()
                                                        .spawn(async move {
                                                            let res = super::super::settings::overlay::toggle_schedule_enabled(&root, &id);
                                                            let snap = super::super::reload::gather_schedule_snapshot(&root);
                                                            (res, snap)
                                                        })
                                                        .await;
                                                    let _ = this.update(cx, |chamber, cx| {
                                                        chamber.apply_schedule_snapshot(snap);
                                                        if let Err(err) = toggle_res {
                                                            chamber.show_toast(
                                                                ToastKind::Error,
                                                                format!("Schedule toggle failed: {err}"),
                                                                Some(5),
                                                                cx,
                                                            );
                                                        }
                                                        cx.notify();
                                                    });
                                                })
                                                .detach();
                                            })),
                                    ),
                            ),
                    )
                    .child(
                        h_flex()
                            .w_full()
                            .flex_wrap()
                            .gap_1p5()
                            .items_center()
                            .text_xs()
                            .text_color(theme::text_muted())
                            .child(
                                div()
                                    .text_color(theme::text_secondary())
                                    .child(freq_str),
                            )
                            .child(
                                div()
                                    .px_1()
                                    .py_0p5()
                                    .rounded_sm()
                                    .bg(theme::bg_surface())
                                    .font_family(mono_font.clone())
                                    .text_color(theme::text_muted())
                                    .child(cron_str),
                            )
                            .child(
                                div()
                                    .px_1()
                                    .py_0p5()
                                    .rounded_sm()
                                    .bg(theme::bg_surface())
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(theme::accent())
                                    .child(target_str),
                            )
                            .child(
                                div()
                                    .px_1()
                                    .py_0p5()
                                    .rounded_sm()
                                    .bg(theme::bg_surface())
                                    .border_1()
                                    .border_color(theme::hairline_border())
                                    .text_color(theme::text_secondary())
                                    .child(format!("Missed: {missed_label}")),
                            )
                            .child(div().child(last_run)),
                    ),
            );
        }

        schedules_card.child(sched_rows)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Utc;
    use std::path::PathBuf;

    fn make_job(id: &str, enabled: bool) -> ScheduledJob {
        let mut job = ScheduledJob::new(id, id, id, "@daily");
        job.enabled = enabled;
        job
    }

    #[test]
    fn schedules_tab_badge_tracks_urgent_active_and_empty_states() {
        let empty: Vec<ScheduledJob> = vec![];
        let statuses: HashMap<String, DueStatus> = HashMap::new();
        assert_eq!(schedules_tab_badge(&empty, &statuses), None);

        let disabled_only = vec![make_job("a", false)];
        let mut disabled_due = HashMap::new();
        disabled_due.insert("a".to_string(), DueStatus::Due { slot: Utc::now() });
        assert_eq!(
            schedules_tab_badge(&disabled_only, &disabled_due),
            None,
            "disabled jobs must not count as active or due"
        );

        let active_not_due = vec![make_job("a", true), make_job("b", true), make_job("c", false)];
        assert_eq!(
            schedules_tab_badge(&active_not_due, &statuses),
            Some(("2 active".to_string(), false))
        );

        let mut mixed = HashMap::new();
        mixed.insert("a".to_string(), DueStatus::OverdueAsk { due_at: Utc::now() });
        mixed.insert(
            "b".to_string(),
            DueStatus::MissingTask {
                task_id: "b".to_string(),
                path: PathBuf::from("TASK.md"),
            },
        );
        mixed.insert("c".to_string(), DueStatus::Due { slot: Utc::now() });
        assert_eq!(
            schedules_tab_badge(&active_not_due, &mixed),
            Some(("2 due".to_string(), true)),
            "urgent badge counts only enabled due/overdue/missing jobs"
        );
    }

    #[test]
    fn schedules_rs_is_display_only_and_uses_ssot_widgets() {
        let raw = include_str!("schedules.rs");
        let code = crate::app::widgets::prod_code_only(raw);
        let code_str = crate::app::widgets::prod_code_with_strings(raw);
        for banned in [
            "std::fs",
            "Command::new",
            "git_command",
            "read_workspace_file",
            "ScheduleRegistry::load",
        ] {
            assert!(
                !code.contains(banned),
                "schedules.rs must remain display-only (found `{banned}`)"
            );
        }

        for id in [
            "mission-manage-schedules-btn",
            "mission-add-schedule-btn",
            "mission-sched-run",
            "mission-sched-toggle",
        ] {
            assert!(
                code_str.contains(&format!("widgets::chip_button(\"{id}\""))
                    || code_str.contains(&format!("widgets::chip_button((\"{id}\"")),
                "schedules.rs must route {id} through SSOT widgets::chip_button"
            );
        }

        assert!(
            code.contains("IconName::Play")
                && code.contains("IconName::Settings2")
                && code.contains("IconName::Plus"),
            "schedules.rs must use vector IconName::Play, IconName::Settings2, and IconName::Plus"
        );
        for raw_glyph in ['\u{25B6}', '\u{2699}', '\u{2713}', '\u{2715}', '\u{00D7}', '\u{26A0}', '\u{21BB}'] {
            assert!(
                !code_str.contains(raw_glyph),
                "schedules.rs must not contain raw glyph {raw_glyph:?}"
            );
        }
    }
}
