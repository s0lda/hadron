use super::*;

impl Chamber {
    // ── Remote & Repository Health ─────────────────────────────────────────────

    pub(super) fn git_remote_section(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let repo_root = crate::vcs::repo_root_of(&self.path);
        let repo_str = repo_root.display().to_string();

        let mut container = v_flex().w_full().gap_3().pt_1();

        // 1. Header & Actions Bar
        let header = widgets::session_card()
            .flex_row()
            .w_full()
            .items_center()
            .justify_between()
            .p_2p5()
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap_0p5()
                    .child(
                        div()
                            .text_xs()
                            .font_weight(gpui::FontWeight::BOLD)
                            .text_color(theme::text())
                            .child("Workspace Repository"),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme::text_muted())
                            .truncate()
                            .child(repo_str),
                    ),
            )
            .child(
                widgets::chip_button("refresh-remote-btn")
                    .px_2p5()
                    .py_1()
                    .text_color(theme::text())
                    .child(Icon::new(IconName::Globe).xsmall())
                    .child("Refresh")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.refresh_remote_and_github(cx);
                    })),
            );
        container = container.child(header);

        // 2. Remote Tracking & Sync Card
        let remote_card = match &self.git_remote_info {
            None => widgets::session_card()
                .child(Self::muted("Loading remote tracking info...")),
            Some(info) => {
                let mut card = widgets::session_card();

                let header_row = h_flex()
                    .w_full()
                    .items_center()
                    .justify_between()
                    .child(
                        h_flex()
                            .gap_1p5()
                            .items_center()
                            .child(Icon::new(IconName::Globe).small())
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(gpui::FontWeight::BOLD)
                                    .text_color(theme::text())
                                    .child(if info.remote_url.is_empty() {
                                        "Local Git Tracking".to_string()
                                    } else {
                                        format!("Remote: {}", info.remote_name)
                                    }),
                            ),
                    );

                let header_row = if let Some(slug) = &info.repo_slug {
                    let url_clone = info.remote_url.clone();
                    header_row.child(
                        widgets::chip_button("open-remote-url-btn")
                            .rounded_full()
                            .text_color(theme::accent())
                            .child(slug.clone())
                            .on_click(cx.listener(move |_, _, _, _| {
                                crate::sys::open_path_or_url(&url_clone);
                            })),
                    )
                } else {
                    header_row
                };

                card = card.child(header_row);

                if !info.remote_url.is_empty() {
                    card = card.child(
                        div()
                            .text_xs()
                            .text_color(theme::text_muted())
                            .truncate()
                            .child(format!("URL: {}", info.remote_url)),
                    );
                }

                let sync_row = h_flex()
                    .gap_2()
                    .items_center()
                    .text_xs()
                    .child(
                        h_flex()
                            .gap_1()
                            .child(div().text_color(theme::text_muted()).child("Branch:"))
                            .child(div().text_color(theme::accent()).font_weight(gpui::FontWeight::SEMIBOLD).child(info.current_branch.clone())),
                    )
                    .child(div().text_color(theme::text_muted()).child("•"))
                    .child(
                        h_flex()
                            .gap_1()
                            .child(div().text_color(theme::text_muted()).child("Upstream:"))
                            .child(div().text_color(theme::text()).child(info.tracking_branch.clone().unwrap_or_else(|| "None".to_string()))),
                    );
                card = card.child(sync_row);

                let status_pill = if info.ahead > 0 || info.behind > 0 {
                    h_flex()
                        .gap_2()
                        .items_center()
                        .text_xs()
                        .child(
                            div()
                                .px_2()
                                .py_0p5()
                                .rounded_md()
                                .bg(theme::bg_surface_raised())
                                .text_color(theme::success())
                                .child(format!("↑ {} ahead", info.ahead)),
                        )
                        .child(
                            div()
                                .px_2()
                                .py_0p5()
                                .rounded_md()
                                .bg(theme::bg_surface_raised())
                                .text_color(theme::error())
                                .child(format!("↓ {} behind", info.behind)),
                        )
                } else if info.tracking_branch.is_some() {
                    h_flex()
                        .gap_1()
                        .items_center()
                        .text_xs()
                        .text_color(theme::text_muted())
                        .child(Icon::new(IconName::CircleCheck).small())
                        .child("Up to date with upstream")
                } else {
                    h_flex()
                        .text_xs()
                        .text_color(theme::text_muted())
                        .child("No upstream tracking branch configured")
                };

                card = card.child(status_pill);
                card
            }
        };
        container = container.child(remote_card);

        // 3. Local Repository Health (Repo Monitor)
        let health_card = match &self.repo_health_report {
            None => widgets::session_card()
                .child(Self::muted("Running repository health check...")),
            Some(report) => {
                let mut card = widgets::session_card();

                let (badge_text, badge_bg, badge_fg) = if report.is_healthy() {
                    ("Clean", theme::bg_surface_raised(), theme::text_muted())
                } else {
                    ("Issues Detected", theme::accent_soft(), theme::accent())
                };

                let card_header = h_flex()
                    .w_full()
                    .items_center()
                    .justify_between()
                    .child(
                        h_flex()
                            .gap_1p5()
                            .items_center()
                            .child(Icon::new(IconName::CircleCheck).small())
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(gpui::FontWeight::BOLD)
                                    .text_color(theme::text())
                                    .child("Local Repository Health"),
                            ),
                    )
                    .child(
                        div()
                            .px_2()
                            .py_0p5()
                            .rounded_full()
                            .bg(badge_bg)
                            .text_xs()
                            .font_weight(gpui::FontWeight::BOLD)
                            .text_color(badge_fg)
                            .child(badge_text),
                    );
                card = card.child(card_header);

                // Drift Item
                let drift_row = h_flex()
                    .gap_2()
                    .items_center()
                    .text_xs()
                    .child(Icon::new(if report.has_cargo_lock_drift {
                        IconName::Info
                    } else {
                        IconName::CircleCheck
                    }).small())
                    .child(
                        div()
                            .text_color(if report.has_cargo_lock_drift {
                                theme::accent()
                            } else {
                                theme::text()
                            })
                            .child(if report.has_cargo_lock_drift {
                                "Cargo.lock has uncommitted drift in repository root"
                            } else {
                                "Cargo.lock clean (no drift)"
                            }),
                    );
                card = card.child(drift_row);

                // Stale trees Item
                let stale_count = report.stale_worktrees.len();
                let stale_row = h_flex()
                    .gap_2()
                    .items_center()
                    .text_xs()
                    .child(Icon::new(if stale_count > 0 {
                        IconName::Info
                    } else {
                        IconName::CircleCheck
                    }).small())
                    .child(
                        div()
                            .text_color(if stale_count > 0 {
                                theme::accent()
                            } else {
                                theme::text()
                            })
                            .child(if stale_count > 0 {
                                format!("{stale_count} stale worktree(s) marked in .hadron/trees/")
                            } else {
                                "No stale worktrees".to_string()
                            }),
                    );
                card = card.child(stale_row);

                // Nucleus Item
                let nucleus_status = h_flex()
                    .gap_2()
                    .items_center()
                    .text_xs()
                    .child(Icon::new(if report.nucleus_issues > 0 {
                        IconName::Info
                    } else {
                        IconName::CircleCheck
                    }).small())
                    .child(
                        div()
                            .text_color(if report.nucleus_issues > 0 {
                                theme::accent()
                            } else {
                                theme::text()
                            })
                            .child(if report.nucleus_issues > 0 {
                                format!("Nucleus issues: {} alert(s)", report.nucleus_issues)
                            } else {
                                "Nucleus intact (index and lessons in sync)".to_string()
                            }),
                    );

                let mut nucleus_header = h_flex()
                    .w_full()
                    .items_center()
                    .justify_between()
                    .child(nucleus_status);

                if report.nucleus_issues > 0 {
                    let orphans_count = report.nucleus_orphaned_notes.len();
                    let broken_count = report.nucleus_broken_links.len();
                    nucleus_header = nucleus_header.child(
                        widgets::chip_button("dispatch-nucleus-fix")
                            .text_color(theme::accent())
                            .hover(|s| s.bg(theme::accent_soft()))
                            .child(Icon::new(IconName::Bot).small())
                            .child("Dispatch Fix")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.chat_tab = ChatTab::Chat;
                                this.post_chat_message(
                                    Actor::Human,
                                    format!(
                                        "@orchestrator /memory-curation Repair nucleus integrity: audit .hadron/nucleus, index {} orphan note(s), prune {} broken link(s), and ensure budget constraints.",
                                        orphans_count, broken_count
                                    ),
                                    cx,
                                );
                            })),
                    );
                }

                let nucleus_row = v_flex().w_full().gap_1().child(nucleus_header);

                let mut nucleus_details = v_flex().pl_5().gap_0p5().text_xs().text_color(theme::text_muted());
                if report.nucleus_index_bytes > 0 {
                    let over_badge = if report.nucleus_budget_exceeded { " [OVER BUDGET]" } else { "" };
                    nucleus_details = nucleus_details.child(div().child(format!(
                        "Index budget: {} / {} bytes{}",
                        report.nucleus_index_bytes, report.nucleus_index_budget, over_badge
                    )));
                }
                for broken in &report.nucleus_broken_links {
                    nucleus_details = nucleus_details.child(div().text_color(theme::accent()).child(format!("Broken link: {broken}")));
                }
                if !report.nucleus_orphaned_notes.is_empty() {
                    nucleus_details = nucleus_details.child(div().child(format!(
                        "{} unindexed orphan note(s) in notes/",
                        report.nucleus_orphaned_notes.len()
                    )));
                }

                card = card.child(nucleus_row).child(nucleus_details);

                card
            }
        };
        container = container.child(health_card);

        // 4. GitHub Remote Issues & PRs
        let github_card = if let Some(info) = &self.git_remote_info {
            if !info.is_github {
                widgets::session_card()
                    .child(Self::muted("Remote is not a GitHub repository. Issues & PR tracking requires GitHub."))
            } else {
                let mut card = widgets::session_card().gap_2p5();

                let slug = info.repo_slug.as_deref().unwrap_or("GitHub");
                let gh_header = h_flex()
                    .w_full()
                    .items_center()
                    .justify_between()
                    .child(
                        h_flex()
                            .gap_1p5()
                            .items_center()
                            .child(Icon::new(IconName::Inbox).small())
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(gpui::FontWeight::BOLD)
                                    .text_color(theme::text())
                                    .child(format!("GitHub: {slug}")),
                            ),
                    );
                card = card.child(gh_header);

                if let Some(status_msg) = &self.github_status_msg {
                    card = card.child(
                        div()
                            .p_2()
                            .rounded_md()
                            .bg(theme::accent_soft())
                            .text_xs()
                            .text_color(theme::accent())
                            .child(status_msg.clone()),
                    );
                }

                // GitHub Actions workflow runs (static Collapsible — no motion_id)
                let actions_summary = match &self.github_actions {
                    Some(runs) => {
                        let failed = runs.iter().filter(|r| r.is_failed()).count();
                        let running = runs.iter().filter(|r| r.is_in_progress()).count();
                        if failed > 0 {
                            (format!("{failed} failed"), theme::error())
                        } else if running > 0 {
                            (format!("{running} running"), theme::warning())
                        } else {
                            (format!("{} recent", runs.len()), theme::success())
                        }
                    }
                    None => ("—".to_string(), theme::text_muted()),
                };
                let actions_open = self.git_remote_actions_open;
                let actions_header = h_flex()
                    .id("gh-actions-collapsible-trigger")
                    .w_full()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .cursor_pointer()
                    .text_xs()
                    .font_weight(gpui::FontWeight::BOLD)
                    .text_color(theme::text())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.git_remote_actions_open = !this.git_remote_actions_open;
                        cx.notify();
                    }))
                    .child(
                        h_flex()
                            .items_center()
                            .gap_1()
                            .child(
                                Icon::new(if actions_open {
                                    IconName::ChevronDown
                                } else {
                                    IconName::ChevronRight
                                })
                                .xsmall()
                                .text_color(theme::text_muted()),
                            )
                            .child("GitHub Actions"),
                    )
                    .child(div().text_color(actions_summary.1).child(actions_summary.0));

                let actions_body: gpui::AnyElement = if let Some(runs) = &self.github_actions {
                    if runs.is_empty() {
                        div()
                            .pl_2()
                            .child(Self::muted("No recent workflow runs."))
                            .into_any_element()
                    } else {
                        let mut run_list = v_flex().gap_1p5();
                        for (ix, run) in runs.iter().take(8).enumerate() {
                            let url_clone = run.url.clone();
                            let is_failed = run.is_failed();
                            let is_running = run.is_in_progress();
                            let (badge_label, badge_color) = if is_failed {
                                ("FAIL", theme::error())
                            } else if is_running {
                                ("RUN", theme::warning())
                            } else if run.conclusion.as_deref() == Some("success") {
                                ("PASS", theme::success())
                            } else {
                                ("SKIP", theme::text_muted())
                            };
                            let wf_label = if run.workflow_name.is_empty() {
                                run.title.clone()
                            } else {
                                format!("{} · {}", run.workflow_name, run.title)
                            };
                            let mut row = h_flex()
                                .id(("gh-action-row", ix))
                                .w_full()
                                .gap_2()
                                .items_center()
                                .p_1p5()
                                .rounded_md()
                                .bg(theme::bg_surface_raised())
                                .border_1()
                                .border_color(if is_failed {
                                    theme::error()
                                } else {
                                    theme::border()
                                })
                                .cursor_pointer()
                                .hover(|s| s.opacity(0.85))
                                .on_click(cx.listener(move |_, _, _, _| {
                                    crate::sys::open_path_or_url(&url_clone);
                                }))
                                .child(
                                    div()
                                        .px_1p5()
                                        .py_0p5()
                                        .rounded_sm()
                                        .bg(theme::bg_surface())
                                        .text_xs()
                                        .font_weight(gpui::FontWeight::BOLD)
                                        .text_color(badge_color)
                                        .child(badge_label),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .text_xs()
                                        .truncate()
                                        .text_color(theme::text())
                                        .child(wf_label),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(theme::text_muted())
                                        .child(run.head_branch.clone()),
                                );

                            if is_failed {
                                let run_id = run.id;
                                let wf_name = run.workflow_name.clone();
                                let branch = run.head_branch.clone();
                                let run_url = run.url.clone();
                                row = row.child(
                                    widgets::chip_button(("gh-action-fix", ix))
                                        .px_1p5()
                                        .py_0p5()
                                        .bg(theme::accent_soft())
                                        .text_color(theme::accent())
                                        .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| {
                                            cx.stop_propagation()
                                        })
                                        .child("Dispatch Fix")
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            cx.stop_propagation();
                                            this.chat_tab = ChatTab::Chat;
                                            this.post_chat_message(
                                                Actor::Human,
                                                format!(
                                                    "@orchestrator Investigate and fix failed GitHub Actions workflow `{wf_name}` (run #{run_id} on branch `{branch}`, {run_url}). Inspect `gh run view {run_id} --log-failed` and remediate the failure."
                                                ),
                                                cx,
                                            );
                                        })),
                                );
                            }
                            run_list = run_list.child(row);
                        }
                        run_list.into_any_element()
                    }
                } else {
                    div()
                        .pl_2()
                        .child(Self::muted("No workflow runs fetched yet."))
                        .into_any_element()
                };
                card = card.child(
                    Collapsible::new()
                        .open(actions_open)
                        .gap_1p5()
                        .child(actions_header)
                        .content(actions_body),
                );

                // Security Warnings (CodeQL & Dependabot)
                let alerts = self.github_security_alerts.as_deref().unwrap_or(&[]);
                let alert_count = alerts.len();
                let security_open = self.git_remote_security_open;
                let security_header = h_flex()
                    .id("gh-security-collapsible-trigger")
                    .w_full()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .pt_1()
                    .cursor_pointer()
                    .text_xs()
                    .font_weight(gpui::FontWeight::BOLD)
                    .text_color(theme::text())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.git_remote_security_open = !this.git_remote_security_open;
                        cx.notify();
                    }))
                    .child(
                        h_flex()
                            .flex_1()
                            .min_w_0()
                            .items_center()
                            .gap_1()
                            .child(
                                Icon::new(if security_open {
                                    IconName::ChevronDown
                                } else {
                                    IconName::ChevronRight
                                })
                                .xsmall()
                                .flex_none()
                                .text_color(theme::text_muted()),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .child("Security Warnings (CodeQL & Dependabot)"),
                            ),
                    )
                    .child(
                        h_flex()
                            .flex_shrink_0()
                            .gap_2()
                            .items_center()
                            .child(
                                div()
                                    .text_color(if alert_count > 0 {
                                        theme::error()
                                    } else {
                                        theme::success()
                                    })
                                    .child(if alert_count > 0 {
                                        format!("{alert_count} open")
                                    } else {
                                        "0 open".to_string()
                                    }),
                            )
                            .when(alert_count > 0, |actions| {
                                let alerts_for_all = alerts.to_vec();
                                let btn_label = if alert_count > 1 {
                                    "Dispatch Fix All"
                                } else {
                                    "Dispatch Fix"
                                };
                                actions.child(
                                    widgets::chip_button("gh-sec-alerts-dispatch-all")
                                        .px_1p5()
                                        .py_0p5()
                                        .bg(theme::accent_soft())
                                        .text_color(theme::accent())
                                        .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| {
                                            cx.stop_propagation()
                                        })
                                        .child(btn_label)
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            cx.stop_propagation();
                                            this.chat_tab = ChatTab::Chat;
                                            this.post_chat_message(
                                                Actor::Human,
                                                crate::vcs::format_security_alerts_remediation_message(&alerts_for_all),
                                                cx,
                                            );
                                        })),
                                )
                            }),
                    );

                let security_body: gpui::AnyElement =
                    if let Some(alerts) = &self.github_security_alerts {
                        if alerts.is_empty() {
                            div()
                                .pl_2()
                                .child(Self::muted("No open security warnings."))
                                .into_any_element()
                        } else {
                            let mut alert_list = v_flex().gap_1p5();
                            for (ix, alert) in alerts.iter().take(10).enumerate() {
                                let url_clone = alert.url.clone();
                                let sev_upper = alert.severity.to_ascii_uppercase();
                                let sev_color = match alert.severity.to_ascii_lowercase().as_str() {
                                    "critical" | "high" | "error" => theme::error(),
                                    "medium" | "warning" => theme::warning(),
                                    _ => theme::accent(),
                                };
                                let loc_suffix = alert
                                    .location
                                    .as_deref()
                                    .map(|l| format!(" ({l})"))
                                    .unwrap_or_default();
                                let alert_title = format!(
                                    "[{}] {}: {}{}",
                                    alert.source, alert.rule_id, alert.summary, loc_suffix
                                );
                                let alert_for_fix = alert.clone();
                                let alert_for_close = alert.clone();

                                let row = h_flex()
                                    .id(("gh-sec-alert-row", ix))
                                    .w_full()
                                    .gap_2()
                                    .items_center()
                                    .p_1p5()
                                    .rounded_md()
                                    .bg(theme::bg_surface_raised())
                                    .border_1()
                                    .border_color(sev_color)
                                    .cursor_pointer()
                                    .hover(|s| s.opacity(0.85))
                                    .on_click(cx.listener(move |_, _, _, _| {
                                        crate::sys::open_path_or_url(&url_clone);
                                    }))
                                    .child(
                                        div()
                                            .px_1p5()
                                            .py_0p5()
                                            .rounded_sm()
                                            .bg(theme::bg_surface())
                                            .text_xs()
                                            .font_weight(gpui::FontWeight::BOLD)
                                            .text_color(sev_color)
                                            .child(format!("#{} {}", alert.number, sev_upper)),
                                    )
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .text_xs()
                                            .truncate()
                                            .text_color(theme::text())
                                            .child(alert_title),
                                    )
                                    .child(
                                        widgets::chip_button(("gh-sec-alert-fix", ix))
                                            .px_1p5()
                                            .py_0p5()
                                            .bg(theme::accent_soft())
                                            .text_color(theme::accent())
                                            .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| {
                                                cx.stop_propagation()
                                            })
                                            .child("Dispatch Fix")
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                cx.stop_propagation();
                                                this.chat_tab = ChatTab::Chat;
                                                this.post_chat_message(
                                                    Actor::Human,
                                                    alert_for_fix.remediation_prompt(),
                                                    cx,
                                                );
                                            })),
                                    )
                                    .child(
                                        widgets::chip_button(("gh-sec-alert-close", ix))
                                            .px_1p5()
                                            .py_0p5()
                                            .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| {
                                                cx.stop_propagation()
                                            })
                                            .child("Close")
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                cx.stop_propagation();
                                                let root = crate::vcs::repo_root_of(&this.path)
                                                    .to_path_buf();
                                                let slug = this
                                                    .git_remote_info
                                                    .as_ref()
                                                    .and_then(|r| r.repo_slug.clone());
                                                let src = alert_for_close.source.clone();
                                                let num = alert_for_close.number;
                                                cx.spawn(async move |this, cx| {
                                                    let src_bg = src.clone();
                                                    let res = cx
                                                        .background_executor()
                                                        .spawn(async move {
                                                            crate::vcs::close_github_security_alert(
                                                                &root,
                                                                slug.as_deref(),
                                                                &src_bg,
                                                                num,
                                                                "Closed from Hadron Chamber Security Warnings.",
                                                            )
                                                        })
                                                        .await;
                                                    let _ = this.update(cx, |chamber, cx| {
                                                        if res.is_ok() {
                                                            if let Some(list) =
                                                                &mut chamber.github_security_alerts
                                                            {
                                                                list.retain(|a| {
                                                                    !(a.number == num
                                                                        && a.source == src)
                                                                });
                                                            }
                                                            chamber.github_status_msg = Some(
                                                                format!("Closed {src} security alert #{num} on GitHub."),
                                                            );
                                                        } else if let Err(e) = res {
                                                            chamber.github_status_msg = Some(e);
                                                        }
                                                        cx.notify();
                                                    });
                                                })
                                                .detach();
                                            })),
                                    );
                                alert_list = alert_list.child(row);
                            }
                            alert_list.into_any_element()
                        }
                    } else {
                        div()
                            .pl_2()
                            .child(Self::muted("No security alerts fetched yet."))
                            .into_any_element()
                    };
                card = card.child(
                    Collapsible::new()
                        .open(security_open)
                        .gap_1p5()
                        .child(security_header)
                        .content(security_body),
                );

                // Pull requests list
                let pr_count = self.github_prs.as_ref().map(|p| p.len()).unwrap_or(0);
                let prs_open = self.git_remote_prs_open;
                let pr_header = h_flex()
                    .id("gh-prs-collapsible-trigger")
                    .w_full()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .cursor_pointer()
                    .text_xs()
                    .font_weight(gpui::FontWeight::BOLD)
                    .text_color(theme::text())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.git_remote_prs_open = !this.git_remote_prs_open;
                        cx.notify();
                    }))
                    .child(
                        h_flex()
                            .items_center()
                            .gap_1()
                            .child(
                                Icon::new(if prs_open {
                                    IconName::ChevronDown
                                } else {
                                    IconName::ChevronRight
                                })
                                .xsmall()
                                .text_color(theme::text_muted()),
                            )
                            .child("Pull Requests"),
                    )
                    .child(div().text_color(theme::text_muted()).child(format!("{pr_count} open")));

                let pr_body: gpui::AnyElement = if let Some(prs) = &self.github_prs {
                    if prs.is_empty() {
                        div()
                            .pl_2()
                            .child(Self::muted("No open pull requests."))
                            .into_any_element()
                    } else {
                        let mut pr_list = v_flex().gap_1p5();
                        for (ix, pr) in prs.iter().take(10).enumerate() {
                            let url_clone = pr.url.clone();
                            let pr_number = pr.number;
                            let pr_title = pr.title.clone();
                            let row = h_flex()
                                .id(("gh-pr-row", ix))
                                .w_full()
                                .gap_2()
                                .items_center()
                                .p_1p5()
                                .rounded_md()
                                .bg(theme::bg_surface_raised())
                                .cursor_pointer()
                                .hover(|s| s.opacity(0.85))
                                .on_click(cx.listener(move |_, _, _, _| {
                                    crate::sys::open_path_or_url(&url_clone);
                                }))
                                .child(
                                    div()
                                        .flex_shrink_0()
                                        .text_xs()
                                        .font_weight(gpui::FontWeight::BOLD)
                                        .text_color(theme::success())
                                        .child(format!("#{}", pr.number)),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .text_xs()
                                        .truncate()
                                        .text_color(theme::text())
                                        .child(pr.title.clone()),
                                )
                                .child(
                                    div()
                                        .flex_shrink_0()
                                        .text_xs()
                                        .text_color(theme::text_muted())
                                        .child(pr.head_branch.clone()),
                                )
                                .child(
                                    widgets::chip_button(("gh-pr-dispatch", ix))
                                        .flex_shrink_0()
                                        .px_1p5()
                                        .py_0p5()
                                        .bg(theme::accent_soft())
                                        .text_color(theme::accent())
                                        .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| {
                                            cx.stop_propagation()
                                        })
                                        .child("Dispatch Fix")
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            cx.stop_propagation();
                                            this.dispatch_github_pr_review(
                                                pr_number,
                                                pr_title.clone(),
                                                cx,
                                            );
                                        })),
                                );
                            pr_list = pr_list.child(row);
                        }
                        pr_list.into_any_element()
                    }
                } else {
                    div()
                        .pl_2()
                        .child(Self::muted("No PRs fetched yet."))
                        .into_any_element()
                };
                card = card.child(
                    Collapsible::new()
                        .open(prs_open)
                        .gap_1p5()
                        .child(pr_header)
                        .content(pr_body),
                );

                // Issues list
                let issue_count = self.github_issues.as_ref().map(|i| i.len()).unwrap_or(0);
                let issues_open = self.git_remote_issues_open;
                let issue_header = h_flex()
                    .id("gh-issues-collapsible-trigger")
                    .w_full()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .pt_1()
                    .cursor_pointer()
                    .text_xs()
                    .font_weight(gpui::FontWeight::BOLD)
                    .text_color(theme::text())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.git_remote_issues_open = !this.git_remote_issues_open;
                        cx.notify();
                    }))
                    .child(
                        h_flex()
                            .items_center()
                            .gap_1()
                            .child(
                                Icon::new(if issues_open {
                                    IconName::ChevronDown
                                } else {
                                    IconName::ChevronRight
                                })
                                .xsmall()
                                .text_color(theme::text_muted()),
                            )
                            .child("Issues"),
                    )
                    .child(div().text_color(theme::text_muted()).child(format!("{issue_count} open")));

                let issue_body: gpui::AnyElement = if let Some(issues) = &self.github_issues {
                    if issues.is_empty() {
                        div()
                            .pl_2()
                            .child(Self::muted("No open issues."))
                            .into_any_element()
                    } else {
                        let mut issue_list = v_flex().gap_1p5();
                        for (ix, issue) in issues.iter().take(10).enumerate() {
                            let url_clone = issue.url.clone();
                            let issue_number = issue.number;
                            let issue_title = issue.title.clone();
                            let row = h_flex()
                                .id(("gh-issue-row", ix))
                                .w_full()
                                .gap_2()
                                .items_center()
                                .p_1p5()
                                .rounded_md()
                                .bg(theme::bg_surface_raised())
                                .cursor_pointer()
                                .hover(|s| s.opacity(0.85))
                                .on_click(cx.listener(move |_, _, _, _| {
                                    crate::sys::open_path_or_url(&url_clone);
                                }))
                                .child(
                                    div()
                                        .flex_shrink_0()
                                        .text_xs()
                                        .font_weight(gpui::FontWeight::BOLD)
                                        .text_color(theme::accent())
                                        .child(format!("#{}", issue.number)),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .text_xs()
                                        .truncate()
                                        .text_color(theme::text())
                                        .child(issue.title.clone()),
                                )
                                .child(
                                    div()
                                        .flex_shrink_0()
                                        .text_xs()
                                        .text_color(theme::text_muted())
                                        .child(issue.author.clone()),
                                )
                                .child(
                                    widgets::chip_button(("gh-issue-dispatch", ix))
                                        .flex_shrink_0()
                                        .px_1p5()
                                        .py_0p5()
                                        .bg(theme::accent_soft())
                                        .text_color(theme::accent())
                                        .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| {
                                            cx.stop_propagation()
                                        })
                                        .child("Dispatch")
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            cx.stop_propagation();
                                            this.dispatch_github_issue(
                                                issue_number,
                                                issue_title.clone(),
                                                cx,
                                            );
                                        })),
                                );
                            issue_list = issue_list.child(row);
                        }
                        issue_list.into_any_element()
                    }
                } else {
                    div()
                        .pl_2()
                        .child(Self::muted("No issues fetched yet."))
                        .into_any_element()
                };
                card = card.child(
                    Collapsible::new()
                        .open(issues_open)
                        .gap_1p5()
                        .child(issue_header)
                        .content(issue_body),
                );

                card
            }
        } else {
            widgets::session_card()
                .child(Self::muted("No remote configured for this workspace."))
        };
        container = container.child(github_card);

        container
    }
}
