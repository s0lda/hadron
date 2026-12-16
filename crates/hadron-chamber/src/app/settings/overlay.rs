use super::*;

impl super::Chamber {
    // `pub(crate)`, not `pub(super)`: called from `app::render::mod` (a sibling of
    // `settings`), the same reach it had when this fn lived directly in settings.rs.
    pub(crate) fn settings_overlay(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let target = self.settings_target.clone();

        // Left nav: Settings (General: Appearance, Execution, Environment; Providers; Skills), then Roster (Human, Quarks)
        let is_general_active = matches!(
            target,
            SettingsTarget::Appearance
                | SettingsTarget::Execution
                | SettingsTarget::Environment
        );
        let general_highlighted = is_general_active && !self.settings_general_expanded;
        let mut nav = v_flex()
            .gap_0p5()
            .child(
                div()
                    .px_2()
                    .pt_2()
                    .pb_1()
                    .text_size(px(10.0))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(theme::text_muted())
                    .child("SETTINGS"),
            )
            .child(
                h_flex()
                    .id("settings-group-general")
                    .items_center()
                    .justify_between()
                    .w_full()
                    .px_2()
                    .py_1p5()
                    .rounded_md()
                    .border_1()
                    .border_color(if general_highlighted {
                        theme::hairline_border()
                    } else {
                        gpui::transparent_black()
                    })
                    .bg(if general_highlighted {
                        theme::bg_elevated()
                    } else if is_general_active {
                        theme::bg_surface()
                    } else {
                        theme::bg_base()
                    })
                    .hover(|s| {
                        s.bg(if general_highlighted {
                            theme::bg_elevated()
                        } else {
                            theme::surface_hover()
                        })
                    })
                    .cursor_pointer()
                    .child(
                        h_flex()
                            .items_center()
                            .gap_2()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .w(px(3.0))
                                    .h(px(16.0))
                                    .rounded_full()
                                    .flex_none()
                                    .bg(if general_highlighted {
                                        theme::accent().into()
                                    } else if is_general_active {
                                        theme::accent_soft().into()
                                    } else {
                                        gpui::transparent_black()
                                    }),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .flex_none()
                                    .size(px(24.0))
                                    .text_color(if is_general_active {
                                        theme::accent()
                                    } else {
                                        theme::text_muted()
                                    })
                                    .child(Icon::new(IconName::Settings).small()),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_sm()
                                    .truncate()
                                    .font_weight(if is_general_active {
                                        gpui::FontWeight::MEDIUM
                                    } else {
                                        gpui::FontWeight::NORMAL
                                    })
                                    .text_color(if is_general_active {
                                        theme::text()
                                    } else {
                                        theme::text_secondary()
                                    })
                                    .child("General"),
                            ),
                    )
                    .child(
                        Icon::new(if self.settings_general_expanded {
                            IconName::ChevronDown
                        } else {
                            IconName::ChevronRight
                        })
                        .xsmall()
                        .text_color(theme::text_muted()),
                    )
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.settings_general_expanded = !this.settings_general_expanded;
                        if this.settings_general_expanded
                            && !matches!(
                                this.settings_target,
                                SettingsTarget::Appearance
                                    | SettingsTarget::Execution
                                    | SettingsTarget::Environment
                            )
                        {
                            this.select_settings_target(SettingsTarget::Appearance, window, cx);
                        }
                        cx.notify();
                    })),
            )
            .when(self.settings_general_expanded, |nav| {
                nav.child(
                    v_flex()
                        .id("settings-general-children")
                        .ml(px(31.0))
                        .pl_2()
                        .py_0p5()
                        .gap_0p5()
                        .border_l_1()
                        .border_color(theme::hairline_border())
                        .child(self.settings_sub_nav_row(SettingsTarget::Appearance, &target, cx))
                        .child(self.settings_sub_nav_row(SettingsTarget::Execution, &target, cx))
                        .child(self.settings_sub_nav_row(SettingsTarget::Environment, &target, cx)),
                )
            })
            .child(self.settings_nav_row(SettingsTarget::Providers, &target, cx))
            .child(self.settings_nav_row(SettingsTarget::Skills, &target, cx))
            .child(self.settings_nav_row(SettingsTarget::Schedules, &target, cx))
            .child(self.settings_nav_row(SettingsTarget::GateRules, &target, cx))
            .child(
                div()
                    .px_2()
                    .pt_3()
                    .pb_1()
                    .text_size(px(10.0))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(theme::text_muted())
                    .child("ROSTER"),
            )
            .child(self.settings_nav_row(SettingsTarget::Human, &target, cx));

        let (active_quark_ids, catalogue_quark_ids) =
            partition_and_sort_settings_roster(&self.view.roster, |id| {
                self.resolve_identity(id).name
            });

        if !active_quark_ids.is_empty() {
            nav = nav.child(
                h_flex()
                    .px_2()
                    .pt_2()
                    .pb_0p5()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(10.0))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(theme::accent())
                            .child("ACTIVE"),
                    )
                    .child(
                        div()
                            .px_1p5()
                            .rounded_full()
                            .bg(theme::bg_surface_raised())
                            .text_size(px(10.0))
                            .text_color(theme::text_muted())
                            .child(format!("{}", active_quark_ids.len())),
                    ),
            );
            for qid in active_quark_ids {
                nav = nav.child(self.settings_nav_row(SettingsTarget::Quark(qid), &target, cx));
            }
        }

        if !catalogue_quark_ids.is_empty() {
            nav = nav.child(
                h_flex()
                    .px_2()
                    .pt_2()
                    .pb_0p5()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(10.0))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(theme::text_muted())
                            .child("CATALOGUE"),
                    )
                    .child(
                        div()
                            .px_1p5()
                            .rounded_full()
                            .bg(theme::bg_surface_raised())
                            .text_size(px(10.0))
                            .text_color(theme::text_muted())
                            .child(format!("{}", catalogue_quark_ids.len())),
                    ),
            );
            for qid in catalogue_quark_ids {
                nav = nav.child(self.settings_nav_row(SettingsTarget::Quark(qid), &target, cx));
            }
        }

        // Batch "Check All CLI Versions" action when CLI quarks exist
        let cli_targets = super::collect_cli_version_targets(&self.team, &self.global);
        if !cli_targets.is_empty() {
            let cli_probing_any =
                super::any_cli_probe_in_flight(&self.cli_version_probes, &cli_targets);
            let cli_updates_avail =
                super::count_cli_updates_available(&self.cli_version_probes, &cli_targets);
            let mut check_all_btn = h_flex()
                .id("settings-check-all-cli-versions")
                .items_center()
                .justify_center()
                .gap_1p5()
                .w_full()
                .px_2()
                .py_1()
                .mt_2()
                .rounded_md()
                .border_1()
                .border_color(if cli_updates_avail > 0 {
                    gpui::Hsla::from(theme::warning())
                } else {
                    theme::hairline_border()
                })
                .bg(theme::bg_surface())
                .tooltip(|window, cx| {
                    Tooltip::new("Check installed and latest versions for all CLI quarks")
                        .build(window, cx)
                })
                .child(
                    Icon::new(if cli_probing_any {
                        IconName::LoaderCircle
                    } else {
                        IconName::Redo
                    })
                    .xsmall()
                    .text_color(theme::text_secondary()),
                )
                .child(
                    div()
                        .text_xs()
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .text_color(theme::text_secondary())
                        .truncate()
                        .child(if cli_probing_any {
                            "Checking CLIs…"
                        } else {
                            "Check All CLI Versions"
                        }),
                )
                .when(cli_updates_avail > 0, |row| {
                    row.child(
                        div()
                            .px_1p5()
                            .rounded_full()
                            .bg(theme::bg_surface_raised())
                            .border_1()
                            .border_color(theme::warning())
                            .text_size(px(10.0))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(theme::warning())
                            .flex_shrink_0()
                            .child(format!("{cli_updates_avail}")),
                    )
                });
            if cli_probing_any {
                check_all_btn = check_all_btn.cursor_default().opacity(0.6);
            } else {
                check_all_btn = check_all_btn
                    .hover(|s| s.bg(theme::bg_elevated()).border_color(theme::accent()))
                    .cursor_pointer()
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.start_all_cli_version_probes(cx);
                    }));
            }
            nav = nav.child(check_all_btn);
        }

        // "+ Add Quark" quick action at the bottom of sidebar roster list
        nav = nav.child(
            h_flex()
                .id("settings-add-quark-btn")
                .items_center()
                .justify_center()
                .gap_2()
                .w_full()
                .px_2()
                .py_1p5()
                .mt_2()
                .rounded_md()
                .border_1()
                .border_color(theme::hairline_border())
                .bg(theme::bg_surface())
                .hover(|s| s.bg(theme::bg_elevated()).border_color(theme::accent()))
                .cursor_pointer()
                .child(Icon::new(IconName::Plus).small().text_color(theme::accent()))
                .child(
                    div()
                        .text_xs()
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .text_color(theme::accent())
                        .child("Add Quark"),
                )
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.select_settings_target(SettingsTarget::Providers, window, cx)
                })),
        );

        // Live preview: the target resolved, but with the in-progress name/image
        // from the inputs so it tracks typing.
        let live_name = self.settings_name.read(cx).value().to_string();
        let live_path = self.settings_path.read(cx).value().trim().to_string();
        let mut preview = self.resolve_identity(target.key());
        if !live_name.trim().is_empty() {
            preview.name = live_name;
        }
        preview.image = (!live_path.is_empty()).then_some(live_path);

        // Color swatches; the stored color (if any) gets a bright ring.
        let selected = self.settings_color();
        let mut swatches = h_flex().gap_1().items_center().justify_end();
        for hex in IDENTITY_SWATCHES {
            let is_sel = selected.as_deref() == Some(format!("#{hex:06x}").as_str());
            swatches = swatches.child(
                div()
                    .id(SharedString::from(format!("swatch-{hex:06x}")))
                    .size(px(16.0))
                    .rounded_full()
                    .bg(rgb(hex))
                    .border_2()
                    .border_color(if is_sel {
                        theme::text()
                    } else {
                        theme::border()
                    })
                    .hover(|s| s.border_color(theme::text_secondary()))
                    .on_click(cx.listener(move |this, _, _, cx| this.set_settings_color(hex, cx))),
            );
        }
        // A full picker for any colour beyond the presets; its Change event writes the
        // identity's colour (subscribed in `new`). Not value-synced to the target on
        // switch — the swatch ring already shows the current selection, and syncing would
        // re-emit Change and write the colour back on every target change.
        swatches = swatches.child(ColorPicker::new(&self.color_picker).label("Custom"));

        // Left sidebar: a recessed, scrollable nav column of identities.
        let sidebar = v_flex()
            .flex_none()
            .w(px(228.0))
            .h_full()
            .p_3()
            .gap_2()
            .bg(theme::bg_base())
            .border_r(px(1.0))
            .border_color(theme::hairline_border())
            .child(
                h_flex()
                    .items_center()
                    .gap_2()
                    .px_2()
                    .pb_2p5()
                    .border_b_1()
                    .border_color(theme::hairline_border())
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_center()
                            .size(px(24.0))
                            .rounded_md()
                            .bg(theme::bg_surface())
                            .border_1()
                            .border_color(theme::hairline_border())
                            .text_color(theme::accent())
                            .child(Icon::new(IconName::Settings).xsmall()),
                    )
                    .child(
                        div()
                            .text_sm()
                            .font_weight(gpui::FontWeight::BOLD)
                            .text_color(theme::text())
                            .child("Settings"),
                    ),
            )
            .child(
                div()
                    .id("settings-nav-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .child(nav),
            );

        // Right panel: structured header (icon/avatar + title + subtitle + close),
        // the scrollable editor fields, and a pinned footer (for Human/Quark targets).
        let (header_icon, header_title, header_subtitle) =
            settings_header_meta(&target, &preview.name);
        let header_badge = match header_icon {
            Some(ic) => div()
                .flex()
                .items_center()
                .justify_center()
                .flex_none()
                .size(px(30.0))
                .rounded_md()
                .bg(theme::bg_surface())
                .border_1()
                .border_color(theme::hairline_border())
                .text_color(theme::accent())
                .child(Icon::new(ic).small())
                .into_any_element(),
            None => identity_avatar(&preview, 30.0).into_any_element(),
        };
        let header = h_flex()
            .id("settings-panel-header")
            .flex_none()
            .items_center()
            .justify_between()
            .gap_3()
            .pb_3()
            .border_b_1()
            .border_color(theme::hairline_border())
            .child(
                h_flex()
                    .items_center()
                    .gap_2p5()
                    .flex_1()
                    .min_w_0()
                    .child(header_badge)
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap_0p5()
                            .child(
                                div()
                                    .text_base()
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(theme::text())
                                    .truncate()
                                    .child(header_title),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(theme::text_muted())
                                    .truncate()
                                    .child(header_subtitle),
                            ),
                    ),
            )
            .child(
                div()
                    .id("settings-close")
                    .flex()
                    .items_center()
                    .justify_center()
                    .flex_none()
                    .size(px(26.0))
                    .rounded_md()
                    .cursor_pointer()
                    .text_color(theme::text_secondary())
                    .hover(|s| s.bg(theme::bg_surface_raised()).text_color(theme::text()))
                    .tooltip(|window, cx| Tooltip::new("Close Settings (Esc)").build(window, cx))
                    .child(Icon::new(IconName::WindowClose).small())
                    .on_click(cx.listener(|this, _, window, cx| this.close_settings(window, cx))),
            );

        let fields = match target {
            SettingsTarget::Appearance => self.appearance_settings_view(window, cx).into_any_element(),
            SettingsTarget::Execution => self.execution_settings_view(window, cx).into_any_element(),
            SettingsTarget::Environment => self.environment_settings_view(window, cx).into_any_element(),
            SettingsTarget::Providers => self.providers_view(window, cx).into_any_element(),
            SettingsTarget::Skills => self.skills_settings_view(window, cx).into_any_element(),
            SettingsTarget::Schedules => self.schedules_settings_view(window, cx).into_any_element(),
            SettingsTarget::GateRules => self.gate_rules_settings_view(window, cx).into_any_element(),
            _ => {
                let is_quark = matches!(target, SettingsTarget::Quark(_));
                let acp_quark = matches!(&target, SettingsTarget::Quark(id) if self.is_acp_quark(id));
                let http_quark = matches!(&target, SettingsTarget::Quark(id) if self.is_http_quark(id));

                // 0. Hero Banner Header Card
                let hero_pills = {
                    let mut pills = h_flex().gap_2().items_center().flex_wrap();
                    match &target {
                        SettingsTarget::Human => {
                            pills = pills.child(
                                div()
                                    .px_2()
                                    .py_0p5()
                                    .rounded_md()
                                    .bg(theme::bg_surface_raised())
                                    .text_xs()
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .text_color(theme::text_secondary())
                                    .child("Human Operator"),
                            );
                        }
                        SettingsTarget::Quark(id) => {
                            if let Some(r) = self.view.roster.iter().find(|r| &r.id == id) {
                                let transport_str = match r.transport {
                                    hadron_lattice::Transport::Acp => "ACP Agent",
                                    hadron_lattice::Transport::Http => "HTTP Provider",
                                    hadron_lattice::Transport::Cli => "CLI Subprocess",
                                    hadron_lattice::Transport::Sdk => "SDK Agent",
                                };
                                pills = pills.child(
                                    div()
                                        .px_2()
                                        .py_0p5()
                                        .rounded_md()
                                        .bg(theme::bg_surface_raised())
                                        .text_xs()
                                        .font_weight(gpui::FontWeight::MEDIUM)
                                        .text_color(theme::text_secondary())
                                        .child(transport_str),
                                );

                                let current_model = self.settings_model.read(cx).value().to_string();
                                let display_model = if current_model.trim().is_empty() {
                                    r.model.clone()
                                } else {
                                    current_model
                                };
                                if !display_model.trim().is_empty() {
                                    pills = pills.child(
                                        div()
                                            .px_2()
                                            .py_0p5()
                                            .rounded_md()
                                            .bg(theme::bg_surface_raised())
                                            .text_xs()
                                            .font_weight(gpui::FontWeight::MEDIUM)
                                            .text_color(theme::text_secondary())
                                            .child(display_model),
                                    );
                                }

                                let mode_str = if r.mode_is_override {
                                    format!("{:?}", r.mode)
                                } else {
                                    "Default".to_string()
                                };
                                pills = pills.child(
                                    div()
                                        .px_2()
                                        .py_0p5()
                                        .rounded_md()
                                        .bg(theme::bg_surface_raised())
                                        .text_xs()
                                        .font_weight(gpui::FontWeight::MEDIUM)
                                        .text_color(theme::accent())
                                        .child(format!("Mode: {mode_str}")),
                                );
                            }
                        }
                        _ => {}
                    }
                    pills
                };

                let hero_card = v_flex()
                    .w_full()
                    .p_4()
                    .gap_3()
                    .rounded_lg()
                    .bg(theme::bg_surface())
                    .border_1()
                    .border_color(theme::border())
                    .child(
                        div()
                            .w_full()
                            .h(px(3.0))
                            .bg(preview.color)
                            .rounded_t_lg(),
                    )
                    .child(
                        h_flex()
                            .w_full()
                            .gap_4()
                            .items_center()
                            .child(identity_avatar(&preview, 56.0))
                            .child(
                                v_flex()
                                    .gap_1()
                                    .flex_1()
                                    .child(
                                        div()
                                            .text_lg()
                                            .font_weight(gpui::FontWeight::BOLD)
                                            .text_color(theme::text())
                                            .child(preview.name),
                                    )
                                    .child(hero_pills),
                            ),
                    );

                // 1. Profile & Visual Identity Card
                let name_error = self.settings_name_error.clone();
                let profile_card = settings_card_section(
                    "Profile & Appearance",
                    Some(IconName::Info),
                    v_flex()
                        .gap_3()
                        .child(settings_field(
                            "Display name",
                            Some("Shown in chat and the roster."),
                            v_flex()
                                .w_full()
                                .gap_1()
                                .child(Input::new(&self.settings_name).w_full())
                                .when_some(name_error, |v, err| {
                                    v.child(
                                        div()
                                            .text_xs()
                                            .text_color(theme::error())
                                            .child(err),
                                    )
                                })
                                .into_any_element(),
                        ))
                        .child(settings_field("Color accent", Some("Accent color for identity badges and hero banner."), swatches.into_any_element()))
                        .child(settings_field(
                            "Avatar image",
                            Some("Custom avatar image shown in the roster and chat."),
                            h_flex()
                                .gap_2()
                                .items_center()
                                .w_full()
                                .child(div().flex_1().min_w(px(140.0)).child(Input::new(&self.settings_path).w_full()))
                                .child(text_button("settings-browse-img", "Browse").on_click(
                                    cx.listener(|this, _, _, cx| this.pick_avatar_image(cx)),
                                ))
                                .child(text_button("settings-clear-img", "Clear").on_click(
                                    cx.listener(|this, _, window, cx| {
                                        this.clear_settings_image(window, cx)
                                    }),
                                ))
                                .into_any_element(),
                        )),
                );

                let mut view = v_flex().gap_4().child(hero_card).child(profile_card);

                if is_quark {
                    // 2. Model & Reasoning Card
                    let model_field = if acp_quark {
                        self.acp_model_select(window, cx)
                    } else if http_quark {
                        self.http_model_select(window, cx)
                    } else {
                        self.general_model_select(window, cx)
                    };

                    let supports_effort = !self.efforts_for_quark(target.key()).is_empty();
                    let effort_field = if supports_effort {
                        Some(if acp_quark {
                            self.acp_effort_select(window, cx)
                        } else {
                            self.general_effort_select(window, cx)
                        })
                    } else {
                        None
                    };

                    let model_card_content = v_flex()
                        .gap_3()
                        .child(settings_field(
                            "Model",
                            Some("Per-repo override; blank inherits catalogue default."),
                            model_field,
                        ))
                        .when_some(self.agy_bridge_status_row(cx), |v, row| v.child(row))
                        .when_some(effort_field, |v, field| {
                            v.child(settings_field(
                                "Effort",
                                Some("Reasoning effort spent per turn."),
                                field,
                            ))
                        })
                        .when(self.settings_model_params_applies, |v| {
                            v.child(
                                v_flex()
                                    .gap_2()
                                    .child(
                                        h_flex()
                                            .items_center()
                                            .gap_2()
                                            .cursor_pointer()
                                            .id("advanced-model-params-toggle")
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.settings_advanced_expanded = !this.settings_advanced_expanded;
                                                cx.notify();
                                            }))
                                            .child(
                                                Icon::new(if self.settings_advanced_expanded {
                                                    IconName::ChevronDown
                                                } else {
                                                    IconName::ChevronRight
                                                })
                                                .small()
                                                .text_color(theme::text_muted()),
                                            )
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .font_weight(gpui::FontWeight::MEDIUM)
                                                    .text_color(theme::text_secondary())
                                                    .child("Advanced Model Parameters"),
                                            ),
                                    )
                                    .when(self.settings_advanced_expanded, |v| {
                                        v.child(
                                            h_flex()
                                                .w_full()
                                                .gap_3()
                                                .pt_2()
                                                .child(div().flex_1().child(settings_field_stacked(
                                                    "Temperature",
                                                    Input::new(&self.settings_temperature).w_full().into_any_element(),
                                                )))
                                                .child(div().flex_1().child(settings_field_stacked(
                                                    "Top P",
                                                    Input::new(&self.settings_top_p).w_full().into_any_element(),
                                                )))
                                                .child(div().flex_1().child(settings_field_stacked(
                                                    "Max Tokens",
                                                    Input::new(&self.settings_max_tokens).w_full().into_any_element(),
                                                ))),
                                        )
                                    }),
                            )
                        });

                    view = view.child(settings_card_section(
                        "Model & Reasoning",
                        Some(IconName::Cpu),
                        model_card_content,
                    ));

                    if let SettingsTarget::Quark(qid) = &target {
                        let cli_spec_opt = super::effective_cli_spec_for_id(
                            &self.team,
                            &self.global,
                            qid.as_str(),
                        );
                        if let Some(cli_spec) = cli_spec_opt {
                            view = view.child(self.cli_version_card(qid, &cli_spec, cx));
                        }
                    }

                    // 3. Governance & Security Card
                    let gov_card_content = v_flex()
                        .gap_3()
                        .child(settings_field(
                            "Permission",
                            Some("Authority level, from asking every time to full autonomy."),
                            self.mode_select(target.key(), window, cx),
                        ))
                        .child(settings_field_stacked(
                            "Skills",
                            v_flex()
                                .gap_1p5()
                                .child(div().text_xs().text_color(theme::text_muted()).child("Skills active for this quark in the swarm. Unselect a skill to disable (deny) it."))
                                .child(self.skill_selector(cx))
                                .into_any_element(),
                        ))
                        .when(self.settings_secret_applies, |v| {
                            v.child(settings_field(
                                "API key",
                                Some("Stored in OS keychain — never written to team.json."),
                                self.secret_field(cx),
                            ))
                        })
                        .child(settings_field(
                            "Energy limit",
                            Some("Token budget before throttling. Blank = unlimited."),
                            Input::new(&self.settings_energy_limit).w_full().into_any_element(),
                        ));

                    view = view.child(settings_card_section(
                        "Governance & Security",
                        Some(IconName::Settings),
                        gov_card_content,
                    ));
                }

                view.into_any_element()
            }
        };

        // Settings auto-saves on every change (chip clicks commit immediately; free-text
        // fields commit on nav-away or on close via ✕/backdrop — see
        // `commit_settings_inputs`), so there is nothing left for a "Done" button to do
        // that closing the panel any other way doesn't already do.
        let footer = if matches!(
            target,
            SettingsTarget::Appearance
                | SettingsTarget::Execution
                | SettingsTarget::Environment
                | SettingsTarget::Providers
                | SettingsTarget::Skills
                | SettingsTarget::Schedules
                | SettingsTarget::GateRules
        ) {
            div().into_any_element()
        } else {
            let quark_id_opt = match &target {
                SettingsTarget::Quark(qid) => Some(qid.clone()),
                _ => None,
            };
            h_flex()
                .flex_none()
                .justify_end()
                .gap_3()
                .pt_3()
                .border_t_1()
                .border_color(theme::hairline_border())
                .when_some(quark_id_opt, |this, qid| {
                    let dup_id = qid.clone();
                    this.child(
                        text_button(format!("settings-duplicate-{}", qid), "Duplicate Quark").on_click(
                            cx.listener(move |this, _, _window, cx| {
                                this.duplicate_quark(&dup_id, cx);
                            }),
                        ),
                    )
                    .child(
                        text_button(format!("settings-remove-{}", qid), "Remove Quark").on_click(
                            cx.listener(move |this, _, _window, cx| {
                                this.remove_quark(&qid, cx);
                            }),
                        ),
                    )
                })
                .child(text_button("settings-reset", "Reset to default").on_click(
                    cx.listener(|this, _, window, cx| this.reset_settings_target(window, cx)),
                ))
                .into_any_element()
        };
        let panel = v_flex()
            .flex_1()
            .h_full()
            .min_w_0()
            .p_4()
            .gap_4()
            .child(header)
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .min_w_0()
                    .relative()
                    .child(
                        div()
                            .id("settings-fields-scroll")
                            .size_full()
                            .min_h_0()
                            .overflow_y_scroll()
                            .track_scroll(&self.settings_fields_scroll)
                            .pr_2()
                            .child(fields),
                    )
                    .vertical_scrollbar(&self.settings_fields_scroll),
            )
            .child(footer);

        let card = h_flex()
            .occlude()
            .w_full()
            .h_full()
            .max_w(px(1080.0))
            .max_h(px(720.0))
            .rounded(INNER_RADIUS)
            .overflow_hidden()
            // Opaque: a focused settings modal shouldn't let the bright field bleed through
            // (it read as too transparent). `glass_card()` is ~95% alpha by design (see its
            // `test_translucency_invariants`), which is exactly the readable-through-it bug
            // this comment describes — `modal_surface()` is the token built for this: fully
            // opaque, matching the quark-info/About panels, and previously unwired.
            .bg(theme::modal_surface())
            .border_1()
            .border_color(theme::glass_highlight())
            .on_mouse_down(gpui::MouseButton::Left, |_, _, _| {}) // swallow inner clicks
            .child(sidebar)
            .child(panel);

        div()
            .id("settings-backdrop")
            .absolute()
            .inset_0()
            .p_8()
            .flex()
            // Center on both axes deterministically (was relying on default
            // align + a top margin, which sank the card to the window's foot).
            .flex_col()
            .items_center()
            .justify_center()
            .bg(theme::backdrop_scrim())
            .on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(|this, _, window, cx| this.close_settings(window, cx)),
            )
            .child(card)
    }

    /// One indented sub-row under a category group (e.g. Appearance under General).
    pub(super) fn settings_sub_nav_row(
        &self,
        who: SettingsTarget,
        current: &SettingsTarget,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let selected = &who == current;
        let id = SharedString::from(format!("settings-sub-{}", who.key()));

        let (icon, label) = match &who {
            SettingsTarget::Appearance => (IconName::Palette, "Appearance"),
            SettingsTarget::Execution => (IconName::Cpu, "Execution"),
            SettingsTarget::Environment => (IconName::Settings, "Environment"),
            _ => (IconName::Info, "Details"),
        };

        h_flex()
            .id(id)
            .items_center()
            .w_full()
            .px_2()
            .py_1()
            .rounded_md()
            .border_1()
            .border_color(if selected {
                theme::hairline_border()
            } else {
                gpui::transparent_black()
            })
            .bg(if selected {
                theme::bg_elevated()
            } else {
                theme::bg_base()
            })
            .hover(|s| {
                s.bg(if selected {
                    theme::bg_elevated()
                } else {
                    theme::surface_hover()
                })
            })
            .cursor_pointer()
            .child(
                h_flex()
                    .items_center()
                    .gap_2()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_center()
                            .flex_none()
                            .size(px(16.0))
                            .text_color(if selected {
                                theme::accent()
                            } else {
                                theme::text_muted()
                            })
                            .child(Icon::new(icon).xsmall()),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_xs()
                            .font_weight(if selected {
                                gpui::FontWeight::SEMIBOLD
                            } else {
                                gpui::FontWeight::NORMAL
                            })
                            .truncate()
                            .text_color(if selected {
                                theme::text()
                            } else {
                                theme::text_secondary()
                            })
                            .child(label),
                    ),
            )
            .on_click(cx.listener(move |this, _, window, cx| {
                this.select_settings_target(who.clone(), window, cx)
            }))
    }

    /// One row in the Settings identity nav: avatar + name + optional status dot,
    /// highlighted when it's the identity currently being edited.
    pub(super) fn settings_nav_row(
        &self,
        who: SettingsTarget,
        current: &SettingsTarget,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let resolved = self.resolve_identity(who.key());
        let selected = &who == current;
        let id = SharedString::from(format!("settings-id-{}", who.key()));
        let icon_color = if selected {
            theme::accent()
        } else {
            theme::text_muted()
        };

        let (icon_or_avatar, status_dot) = match &who {
            SettingsTarget::Appearance => (
                div()
                    .flex()
                    .items_center()
                    .justify_center()
                    .flex_none()
                    .size(px(24.0))
                    .text_color(icon_color)
                    .child(Icon::new(IconName::Palette).small())
                    .into_any_element(),
                None,
            ),
            SettingsTarget::Execution => (
                div()
                    .flex()
                    .items_center()
                    .justify_center()
                    .flex_none()
                    .size(px(24.0))
                    .text_color(icon_color)
                    .child(Icon::new(IconName::Cpu).small())
                    .into_any_element(),
                None,
            ),
            SettingsTarget::Environment => (
                div()
                    .flex()
                    .items_center()
                    .justify_center()
                    .flex_none()
                    .size(px(24.0))
                    .text_color(icon_color)
                    .child(Icon::new(IconName::Settings).small())
                    .into_any_element(),
                None,
            ),
            SettingsTarget::Providers => (
                div()
                    .flex()
                    .items_center()
                    .justify_center()
                    .flex_none()
                    .size(px(24.0))
                    .text_color(icon_color)
                    .child(Icon::new(IconName::Cpu).small())
                    .into_any_element(),
                None,
            ),
            SettingsTarget::Skills => (
                div()
                    .flex()
                    .items_center()
                    .justify_center()
                    .flex_none()
                    .size(px(24.0))
                    .text_color(icon_color)
                    .child(Icon::new(IconName::Folder).small())
                    .into_any_element(),
                None,
            ),
            SettingsTarget::Schedules => (
                div()
                    .flex()
                    .items_center()
                    .justify_center()
                    .flex_none()
                    .size(px(24.0))
                    .text_color(icon_color)
                    .child(Icon::new(IconName::CircleCheck).small())
                    .into_any_element(),
                None,
            ),
            SettingsTarget::GateRules => (
                div()
                    .flex()
                    .items_center()
                    .justify_center()
                    .flex_none()
                    .size(px(24.0))
                    .text_color(icon_color)
                    .child(Icon::new(IconName::TriangleAlert).small())
                    .into_any_element(),
                None,
            ),
            SettingsTarget::Human => (
                identity_avatar(&resolved, 24.0).into_any_element(),
                None,
            ),
            SettingsTarget::Quark(qid) => {
                let dot = if let Some(r) = self.view.roster.iter().find(|r| &r.id == qid) {
                    let has_activity = self
                        .last_live_activities
                        .get(qid)
                        .and_then(|a| a.as_ref())
                        .is_some();
                    let effective_state =
                        effective_presence_state(r.state, r.adopted, r.enabled, has_activity);
                    let cli_update_avail =
                        super::cli_seat_has_update_available(&self.cli_version_probes, qid);
                    let update_dot_id =
                        SharedString::from(format!("settings-cli-update-dot-{qid}"));
                    Some(
                        h_flex()
                            .items_center()
                            .gap_1p5()
                            .flex_shrink_0()
                            .when(cli_update_avail, |row| {
                                row.child(
                                    div()
                                        .id(update_dot_id)
                                        .size(px(7.0))
                                        .rounded_full()
                                        .bg(theme::warning())
                                        .tooltip(|window, cx| {
                                            Tooltip::new("CLI binary update available")
                                                .build(window, cx)
                                        }),
                                )
                            })
                            .child(
                                div()
                                    .px_1()
                                    .rounded_sm()
                                    .bg(theme::bg_surface())
                                    .text_size(px(10.0))
                                    .text_color(theme::text_muted())
                                    .child(r.transport.code()),
                            )
                            .child(self.render_halo_dot(effective_state, r.enabled))
                            .into_any_element(),
                    )
                } else {
                    None
                };
                (identity_avatar(&resolved, 24.0).into_any_element(), dot)
            }
        };

        h_flex()
            .id(id)
            .items_center()
            .justify_between()
            .w_full()
            .px_2()
            .py_1p5()
            .rounded_md()
            .border_1()
            .border_color(if selected {
                theme::hairline_border()
            } else {
                gpui::transparent_black()
            })
            .bg(if selected {
                theme::bg_elevated()
            } else {
                theme::bg_base()
            })
            .hover(|s| {
                s.bg(if selected {
                    theme::bg_elevated()
                } else {
                    theme::surface_hover()
                })
            })
            .cursor_pointer()
            .child(
                h_flex()
                    .items_center()
                    .gap_2()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .w(px(3.0))
                            .h(px(16.0))
                            .rounded_full()
                            .flex_none()
                            .bg(if selected {
                                theme::accent().into()
                            } else {
                                gpui::transparent_black()
                            }),
                    )
                    .child(icon_or_avatar)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_sm()
                            .font_weight(if selected {
                                gpui::FontWeight::MEDIUM
                            } else {
                                gpui::FontWeight::NORMAL
                            })
                            .truncate()
                            .text_color(if selected {
                                theme::text()
                            } else {
                                theme::text_secondary()
                            })
                            .child(match &who {
                                SettingsTarget::Appearance => "Appearance".to_string(),
                                SettingsTarget::Execution => "Execution".to_string(),
                                SettingsTarget::Environment => "Environment".to_string(),
                                SettingsTarget::Providers => "Providers".to_string(),
                                SettingsTarget::Skills => "Skills".to_string(),
                                SettingsTarget::Schedules => "Schedules".to_string(),
                                SettingsTarget::GateRules => "Gate Rules".to_string(),
                                _ => resolved.name.clone(),
                            }),
                    ),
            )
            .when_some(status_dot, |this, dot| this.child(dot))
            .on_click(cx.listener(move |this, _, window, cx| {
                this.select_settings_target(who.clone(), window, cx)
            }))
    }

    /// Dedicated Skills management view: standard swarm procedures, global & repo skills (with Edit & Delete), and skill creation.
    pub(super) fn skills_settings_view(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let skills = self.loaded_skills().to_vec();

        // 1. Standard Skills Accordion Card
        let builtins = hadron_gluon::skills::builtins();
        let builtins_count = builtins.len();

        let standard_section = v_flex()
            .w_full()
            .p_4()
            .gap_3()
            .rounded_lg()
            .bg(theme::bg_surface())
            .border_1()
            .border_color(theme::border())
            .child(
                h_flex()
                    .w_full()
                    .items_center()
                    .justify_between()
                    .cursor_pointer()
                    .id("standard-skills-accordion-toggle")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.settings_standard_skills_expanded = !this.settings_standard_skills_expanded;
                        cx.notify();
                    }))
                    .child(
                        h_flex()
                            .items_center()
                            .gap_2()
                            .child(Icon::new(IconName::CircleCheck).small().text_color(theme::accent()))
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(theme::text())
                                    .child("Standard Swarm Skills"),
                            )
                            .child(
                                div()
                                    .px_2()
                                    .py_0p5()
                                    .rounded_full()
                                    .bg(theme::bg_surface_raised())
                                    .text_xs()
                                    .text_color(theme::text_muted())
                                    .child(format!("{builtins_count}")),
                            ),
                    )
                    .child(
                        Icon::new(if self.settings_standard_skills_expanded {
                            IconName::ChevronDown
                        } else {
                            IconName::ChevronRight
                        })
                        .small()
                        .text_color(theme::text_muted()),
                    ),
            )
            .when(self.settings_standard_skills_expanded, |this| {
                let mut standard_list = v_flex().gap_2().w_full();
                for b in &builtins {
                    let desc = b.description.as_deref().unwrap_or("Standard swarm procedure");
                    standard_list = standard_list.child(
                        h_flex()
                            .w_full()
                            .justify_between()
                            .items_center()
                            .p_2()
                            .rounded_lg()
                            .bg(theme::bg_surface_raised())
                            .border_1()
                            .border_color(theme::border())
                            .child(
                                h_flex()
                                    .gap_2()
                                    .items_center()
                                    .flex_1()
                                    .min_w_0()
                                    .child(
                                        div()
                                            .px_2()
                                            .py_0p5()
                                            .rounded_md()
                                            .bg(theme::glass_card())
                                            .border_1()
                                            .border_color(theme::accent())
                                            .text_xs()
                                            .font_weight(gpui::FontWeight::BOLD)
                                            .text_color(theme::accent())
                                            .flex_none()
                                            .child(b.id.clone()),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(theme::text_secondary())
                                            .truncate()
                                            .child(desc.to_string()),
                                    ),
                            ),
                    );
                }
                this.child(
                    v_flex()
                        .gap_3()
                        .w_full()
                        .pt_1()
                        .border_t_1()
                        .border_color(theme::hairline_border())
                        .child(
                            div()
                                .text_xs()
                                .text_color(theme::text_muted())
                                .child("Core procedures built into Hadron swarm orchestrator and quarks:"),
                        )
                        .child(standard_list),
                )
            });

        // 2. Installed Skills Card
        let mut skills_list = v_flex().gap_2();
        if skills.is_empty() {
            skills_list = skills_list.child(
                div()
                    .text_xs()
                    .text_color(theme::text_muted())
                    .child("No custom skills found. Create a global (~/.hadron/skills/) or per-repo (.hadron/skills/) skill below."),
            );
        } else {
            for (idx, s_item) in skills.iter().enumerate() {
                let skill_name = s_item.name.clone();
                let skill_path = s_item.path.clone();
                let is_global = s_item.is_global;
                let scope_label = if is_global {
                    "global (~/.hadron/skills/)"
                } else {
                    "repo (.hadron/skills/)"
                };

                let path_to_open = skill_path.clone();
                let path_to_del = skill_path.clone();

                skills_list = skills_list.child(
                    h_flex()
                        .justify_between()
                        .items_center()
                        .p_2()
                        .rounded_lg()
                        .bg(theme::bg_surface())
                        .border_1()
                        .border_color(theme::border())
                        .child(
                            h_flex()
                                .gap_2()
                                .items_center()
                                .child(
                                    div()
                                        .px_2()
                                        .py_0p5()
                                        .rounded_md()
                                        .bg(theme::glass_card())
                                        .border_1()
                                        .border_color(theme::accent())
                                        .text_xs()
                                        .font_weight(gpui::FontWeight::BOLD)
                                        .text_color(theme::accent())
                                        .child(skill_name.clone()),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(theme::text_muted())
                                        .child(scope_label),
                                ),
                        )
                        .child(
                            h_flex()
                                .gap_1p5()
                                .items_center()
                                .child(
                                    text_button(SharedString::from(format!("edit-skill-{idx}")), "Edit")
                                        .on_click(cx.listener(move |this, _, _window, cx| {
                                            this.open_in_editor(&path_to_open, None, cx);
                                            cx.notify();
                                        })),
                                )
                                .child(
                                    text_button(SharedString::from(format!("del-skill-{idx}")), "Delete")
                                        .on_click(cx.listener(move |this, _, _window, cx| {
                                            this.delete_skill_file_in_background(path_to_del.clone(), cx);
                                            cx.notify();
                                        })),
                                ),
                        ),
                );
            }
        }

        let skills_section = settings_card_section(
            "Installed Custom Skills",
            Some(IconName::Folder),
            skills_list,
        );

        // 3. Create New Skill Card
        let f_repo = self.settings_new_role.clone();
        let f_global = self.settings_new_role.clone();

        let create_content = v_flex()
            .gap_3()
            .w_full()
            .child(Input::new(&self.settings_new_role).w_full())
            .child(
                h_flex()
                    .gap_3()
                    .w_full()
                    .child(
                        div()
                            .id("create-repo-skill-btn")
                            .flex_1()
                            .py_2()
                            .px_3()
                            .rounded_md()
                            .border_1()
                            .border_color(theme::border())
                            .bg(theme::bg_surface_raised())
                            .hover(|s| s.bg(theme::glass_card()).border_color(theme::accent()))
                            .cursor_pointer()
                            .flex()
                            .items_center()
                            .justify_center()
                            .gap_2()
                            .child(Icon::new(IconName::Folder).small().text_color(theme::accent()))
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .text_color(theme::text())
                                    .child("Repo Skill"),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(theme::text_muted())
                                    .child("(.hadron/skills)"),
                            )
                            .on_click(cx.listener(move |this, _, _window, cx| {
                                let val = f_repo.read(cx).value().trim().to_string();
                                if !val.is_empty() {
                                    match super::identity::sanitize_skill_name(&val) {
                                        Ok(_) => {
                                            f_repo.update(cx, |s, cx| s.set_value("", _window, cx));
                                            this.create_custom_skill_in_background(val, false, cx);
                                        }
                                        Err(err) => {
                                            this.toast_manager.push(
                                                ToastKind::Error,
                                                format!("Invalid skill name: {err}"),
                                                Some(4),
                                            );
                                        }
                                    }
                                }
                                cx.notify();
                            })),
                    )
                    .child(
                        div()
                            .id("create-global-skill-btn")
                            .flex_1()
                            .py_2()
                            .px_3()
                            .rounded_md()
                            .border_1()
                            .border_color(theme::border())
                            .bg(theme::bg_surface_raised())
                            .hover(|s| s.bg(theme::glass_card()).border_color(theme::accent()))
                            .cursor_pointer()
                            .flex()
                            .items_center()
                            .justify_center()
                            .gap_2()
                            .child(Icon::new(IconName::Folder).small().text_color(theme::accent()))
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .text_color(theme::text())
                                    .child("Global Skill"),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(theme::text_muted())
                                    .child("(~/.hadron/skills)"),
                            )
                            .on_click(cx.listener(move |this, _, _window, cx| {
                                let val = f_global.read(cx).value().trim().to_string();
                                if !val.is_empty() {
                                    match super::identity::sanitize_skill_name(&val) {
                                        Ok(_) => {
                                            f_global.update(cx, |s, cx| s.set_value("", _window, cx));
                                            this.create_custom_skill_in_background(val, true, cx);
                                        }
                                        Err(err) => {
                                            this.toast_manager.push(
                                                ToastKind::Error,
                                                format!("Invalid skill name: {err}"),
                                                Some(4),
                                            );
                                        }
                                    }
                                }
                                cx.notify();
                            })),
                    ),
            );

        let create_section = settings_card_section(
            "Create New Skill",
            Some(IconName::Plus),
            create_content,
        );

        v_flex()
            .gap_4()
            .child(standard_section)
            .child(skills_section)
            .child(create_section)
    }

    /// Dedicated Scheduled Tasks management view: list configured schedules with frequency, status,
    /// missed-window policy, last run, inline Run/Enable/Disable/Edit/Remove actions, and Add Schedule form.
    pub(super) fn schedules_settings_view(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let repo_root = crate::vcs::repo_root_of(&self.path).to_path_buf();
        let registry = &self.cached_schedule_registry;

        let mut jobs_list = v_flex().gap_2().w_full();
        if registry.jobs.is_empty() {
            jobs_list = jobs_list.child(
                div()
                    .text_xs()
                    .text_color(theme::text_muted())
                    .child("No scheduled tasks configured yet. Add a recurring schedule below or run `/schedule add <id> <cron> <prompt>` in chat."),
            );
        } else {
            for (idx, job) in registry.jobs.iter().enumerate() {
                let job_id = job.id.clone();
                let job_name = job.name.clone();
                let task_id = job.task_id.clone();
                let cron_str = job.cron.clone();
                let freq_desc = hadron_lattice::describe_cron(&cron_str);
                let target_str = job.target.clone();
                let enabled = job.enabled;
                let policy = job.missed_policy;
                let due_status = self
                    .cached_schedule_due_statuses
                    .get(&job.id)
                    .cloned()
                    .unwrap_or(hadron_lattice::DueStatus::NotDue);

                let (status_label, status_color) = if !enabled {
                    ("Disabled", theme::text_muted())
                } else {
                    match &due_status {
                        hadron_lattice::DueStatus::MissingTask { .. } => ("Missing TASK.md", theme::error()),
                        hadron_lattice::DueStatus::OverdueAsk { .. } => ("Overdue", theme::warning()),
                        hadron_lattice::DueStatus::Due { .. } => ("Due Now", theme::accent()),
                        hadron_lattice::DueStatus::NotDue => ("Enabled", theme::success()),
                    }
                };

                let last_run_str = job
                    .last_run_at
                    .map(|t| format!("Last run: {} UTC", t.format("%Y-%m-%d %H:%M")))
                    .unwrap_or_else(|| "Last run: Never".to_string());
                let last_skip_str = job
                    .last_skipped_at
                    .map(|t| format!(" • Last skipped: {} UTC", t.format("%Y-%m-%d %H:%M")))
                    .unwrap_or_default();

                let id_for_run = job_id.clone();
                let root_for_run = repo_root.clone();
                let id_for_toggle = job_id.clone();
                let root_for_toggle = repo_root.clone();
                let id_for_policy = job_id.clone();
                let root_for_policy = repo_root.clone();
                let id_for_del = job_id.clone();
                let root_for_del = repo_root.clone();
                let task_for_edit = task_id.clone();
                let root_for_edit = repo_root.clone();

                jobs_list = jobs_list.child(
                    v_flex()
                        .id(("settings-schedule-row", idx))
                        .w_full()
                        .gap_1p5()
                        .p_3()
                        .rounded_lg()
                        .bg(theme::bg_surface())
                        .border_1()
                        .border_color(theme::border())
                        .child(
                            h_flex()
                                .w_full()
                                .justify_between()
                                .items_center()
                                .gap_2()
                                .child(
                                    h_flex()
                                        .gap_2()
                                        .items_center()
                                        .flex_1()
                                        .min_w_0()
                                        .child(
                                            div()
                                                .px_2()
                                                .py_0p5()
                                                .rounded_md()
                                                .bg(theme::glass_card())
                                                .border_1()
                                                .border_color(theme::accent())
                                                .text_xs()
                                                .font_weight(gpui::FontWeight::BOLD)
                                                .text_color(theme::accent())
                                                .child(job_id.clone()),
                                        )
                                        .when(job_name != job_id, |row| {
                                            row.child(
                                                div()
                                                    .text_sm()
                                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                                    .text_color(theme::text())
                                                    .truncate()
                                                    .child(job_name.clone()),
                                            )
                                        })
                                        .child(
                                            div()
                                                .px_1p5()
                                                .py_0p5()
                                                .rounded_sm()
                                                .bg(theme::bg_surface_raised())
                                                .text_xs()
                                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                                .text_color(status_color)
                                                .child(status_label),
                                        ),
                                )
                                .child(
                                    h_flex()
                                        .gap_1p5()
                                        .items_center()
                                        .child(
                                            text_button(
                                                SharedString::from(format!("run-schedule-{idx}")),
                                                "Run Now",
                                            )
                                            .on_click(cx.listener(move |this, _, _window, cx| {
                                                this.run_scheduled_job(&id_for_run, &root_for_run, cx);
                                                cx.notify();
                                            })),
                                        )
                                        .child(
                                            text_button(
                                                SharedString::from(format!("toggle-schedule-{idx}")),
                                                if enabled { "Disable" } else { "Enable" },
                                            )
                                            .on_click(cx.listener(move |this, _, _window, cx| {
                                                let root = root_for_toggle.clone();
                                                let id = id_for_toggle.clone();
                                                this.settings_schedule_status_msg = None;
                                                cx.spawn(async move |this, cx| {
                                                    let (outcome, snap) = cx
                                                        .background_executor()
                                                        .spawn(async move {
                                                            let outcome = toggle_schedule_enabled(&root, &id);
                                                            let snap = super::super::reload::gather_schedule_snapshot(&root);
                                                            (outcome, snap)
                                                        })
                                                        .await;
                                                    let _ = this.update(cx, |chamber, cx| {
                                                        chamber.apply_schedule_snapshot(snap);
                                                        if let Err(err) = outcome {
                                                            chamber.settings_schedule_status_msg = Some((false, err));
                                                        }
                                                        cx.notify();
                                                    });
                                                })
                                                .detach();
                                                cx.notify();
                                            })),
                                        )
                                        .child(
                                            text_button(
                                                SharedString::from(format!("edit-schedule-{idx}")),
                                                "Edit Prompt",
                                            )
                                            .on_click(cx.listener(move |this, _, _window, cx| {
                                                let root = root_for_edit.clone();
                                                let task = task_for_edit.clone();
                                                this.settings_schedule_status_msg = None;
                                                cx.spawn(async move |this, cx| {
                                                    let outcome = cx
                                                        .background_executor()
                                                        .spawn(async move {
                                                            ensure_schedule_task_markdown(&root, &task)
                                                        })
                                                        .await;
                                                    let _ = this.update(cx, |chamber, cx| {
                                                        match outcome {
                                                            Ok(path) => chamber.open_in_editor(&path, None, cx),
                                                            Err(err) => {
                                                                chamber.settings_schedule_status_msg =
                                                                    Some((false, err));
                                                            }
                                                        }
                                                        cx.notify();
                                                    });
                                                })
                                                .detach();
                                                cx.notify();
                                            })),
                                        )
                                        .child(
                                            text_button(
                                                SharedString::from(format!("del-schedule-{idx}")),
                                                "Remove",
                                            )
                                            .on_click(cx.listener(move |_, _, _window, cx| {
                                                let root = root_for_del.clone();
                                                let id_bg = id_for_del.clone();
                                                cx.spawn(async move |this, cx| {
                                                    let (outcome, snap) = cx
                                                        .background_executor()
                                                        .spawn(async move {
                                                            let outcome = remove_schedule_job(&root, &id_bg);
                                                            let snap = super::super::reload::gather_schedule_snapshot(&root);
                                                            (outcome, snap)
                                                        })
                                                        .await;
                                                    let _ = this.update(cx, |chamber, cx| {
                                                        chamber.apply_schedule_snapshot(snap);
                                                        chamber.settings_schedule_status_msg = Some(match outcome {
                                                            Ok(msg) => (true, msg),
                                                            Err(err) => (false, err),
                                                        });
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
                                .gap_2()
                                .items_center()
                                .text_xs()
                                .child(
                                    div()
                                        .px_1p5()
                                        .py_0p5()
                                        .rounded_sm()
                                        .bg(theme::bg_surface_raised())
                                        .text_color(theme::text())
                                        .child(format!("Frequency: {freq_desc} ({cron_str})")),
                                )
                                .child(
                                    div()
                                        .px_1p5()
                                        .py_0p5()
                                        .rounded_sm()
                                        .bg(theme::bg_surface_raised())
                                        .text_color(theme::text_secondary())
                                        .child(format!("Target: {target_str}")),
                                )
                                .child(
                                    div()
                                        .id(("cycle-schedule-policy", idx))
                                        .px_1p5()
                                        .py_0p5()
                                        .rounded_sm()
                                        .bg(theme::bg_surface_raised())
                                        .border_1()
                                        .border_color(theme::border())
                                        .text_color(theme::text_secondary())
                                        .cursor_pointer()
                                        .hover(|s| s.border_color(theme::accent()).text_color(theme::text()))
                                        .child(format!("Missed: {} (click to cycle)", policy.label()))
                                        .on_click(cx.listener(move |this, _, _window, cx| {
                                            let root = root_for_policy.clone();
                                            let id = id_for_policy.clone();
                                            this.settings_schedule_status_msg = None;
                                            cx.spawn(async move |this, cx| {
                                                let (outcome, snap) = cx
                                                    .background_executor()
                                                    .spawn(async move {
                                                        let outcome = cycle_schedule_missed_policy(&root, &id);
                                                        let snap = super::super::reload::gather_schedule_snapshot(&root);
                                                        (outcome, snap)
                                                    })
                                                    .await;
                                                let _ = this.update(cx, |chamber, cx| {
                                                    chamber.apply_schedule_snapshot(snap);
                                                    if let Err(err) = outcome {
                                                        chamber.settings_schedule_status_msg = Some((false, err));
                                                    }
                                                    cx.notify();
                                                });
                                            })
                                            .detach();
                                            cx.notify();
                                        })),
                                )
                                .child(
                                    div()
                                        .text_color(theme::text_muted())
                                        .child(format!("{last_run_str}{last_skip_str}")),
                                ),
                        ),
                );
            }
        }

        let configured_section = settings_card_section(
            "Configured Scheduled Tasks (.hadron/schedules/schedules.json)",
            Some(IconName::CircleCheck),
            jobs_list,
        );

        // 2. Add / Update Scheduled Task Card
        let presets = [
            ("@hourly", "Hourly"),
            ("@daily", "Daily"),
            ("@weekly", "Weekly"),
            ("@monthly", "Monthly"),
            ("0 9 * * 1-5", "Weekdays 09:00"),
        ];
        let current_cron = self.settings_schedule_cron.read(cx).value().trim().to_string();
        let mut preset_pills = h_flex().gap_1p5().flex_wrap().items_center();
        for (idx, (cron_expr, label)) in presets.iter().enumerate() {
            let is_active = current_cron == *cron_expr;
            let expr_owned = cron_expr.to_string();
            let cron_input = self.settings_schedule_cron.clone();
            preset_pills = preset_pills.child(
                div()
                    .id(("schedule-preset-pill", idx))
                    .px_2()
                    .py_0p5()
                    .rounded_full()
                    .border_1()
                    .border_color(if is_active { theme::accent() } else { theme::border() })
                    .bg(if is_active { theme::glass_card() } else { theme::bg_surface_raised().into() })
                    .text_xs()
                    .text_color(if is_active { theme::accent() } else { theme::text_secondary() })
                    .cursor_pointer()
                    .hover(|s| s.border_color(theme::accent()))
                    .child(format!("{label} ({cron_expr})"))
                    .on_click(cx.listener(move |_, _, window, cx| {
                        cron_input.update(cx, |s, cx| s.set_value(expr_owned.clone(), window, cx));
                        cx.notify();
                    })),
            );
        }

        let selected_policy = self.settings_schedule_missed_policy;
        let policies = [
            hadron_lattice::MissedPolicy::Ask,
            hadron_lattice::MissedPolicy::Run,
            hadron_lattice::MissedPolicy::Skip,
        ];
        let mut policy_pills = h_flex().gap_1p5().items_center();
        for (idx, pol) in policies.iter().copied().enumerate() {
            let is_sel = selected_policy == pol;
            policy_pills = policy_pills.child(
                div()
                    .id(("schedule-new-policy-pill", idx))
                    .px_2p5()
                    .py_1()
                    .rounded_md()
                    .border_1()
                    .border_color(if is_sel { theme::accent() } else { theme::border() })
                    .bg(if is_sel { theme::glass_card() } else { theme::bg_surface_raised().into() })
                    .text_xs()
                    .font_weight(if is_sel { gpui::FontWeight::BOLD } else { gpui::FontWeight::NORMAL })
                    .text_color(if is_sel { theme::accent() } else { theme::text_secondary() })
                    .cursor_pointer()
                    .child(pol.label())
                    .on_click(cx.listener(move |this, _, _window, cx| {
                        this.settings_schedule_missed_policy = pol;
                        cx.notify();
                    })),
            );
        }

        let status_banner = self.settings_schedule_status_msg.as_ref().map(|(ok, msg)| {
            let color = if *ok { theme::success() } else { theme::error() };
            div()
                .w_full()
                .p_2()
                .rounded_md()
                .bg(theme::bg_surface_raised())
                .border_1()
                .border_color(color)
                .text_xs()
                .text_color(color)
                .child(msg.clone())
        });

        let root_for_add = repo_root.clone();
        let create_content = v_flex()
            .gap_3()
            .w_full()
            .when_some(status_banner, |v, b| v.child(b))
            .child(
                h_flex()
                    .w_full()
                    .gap_3()
                    .child(
                        div().flex_1().child(settings_field_stacked(
                            "Schedule ID (slug)",
                            Input::new(&self.settings_schedule_id).w_full().into_any_element(),
                        )),
                    )
                    .child(
                        div().flex_1().child(settings_field_stacked(
                            "Target Mention",
                            Input::new(&self.settings_schedule_target).w_full().into_any_element(),
                        )),
                    ),
            )
            .child(settings_field_stacked(
                "Frequency (5-field Cron or @hourly / @daily / @weekly / @monthly)",
                v_flex()
                    .gap_1p5()
                    .w_full()
                    .child(preset_pills)
                    .child(Input::new(&self.settings_schedule_cron).w_full())
                    .into_any_element(),
            ))
            .child(settings_field(
                "Missed Window Policy",
                Some("Behavior when a scheduled window passed while Hadron was closed."),
                policy_pills.into_any_element(),
            ))
            .child(settings_field_stacked(
                "Task Prompt (.hadron/schedules/tasks/<id>/TASK.md)",
                Input::new(&self.settings_schedule_prompt).w_full().into_any_element(),
            ))
            .child(
                div()
                    .id("add-scheduled-task-btn")
                    .w_full()
                    .py_2()
                    .px_3()
                    .rounded_md()
                    .border_1()
                    .border_color(theme::accent())
                    .bg(theme::bg_surface_raised())
                    .hover(|s| s.bg(theme::glass_card()))
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .justify_center()
                    .gap_2()
                    .child(Icon::new(IconName::Plus).small().text_color(theme::accent()))
                    .child(
                        div()
                            .text_xs()
                            .font_weight(gpui::FontWeight::BOLD)
                            .text_color(theme::accent())
                            .child("Save Scheduled Task"),
                    )
                    .on_click(cx.listener(move |this, _, window, cx| {
                        let raw_id = this.settings_schedule_id.read(cx).value().trim().to_string();
                        let raw_cron = this.settings_schedule_cron.read(cx).value().trim().to_string();
                        let raw_target = this.settings_schedule_target.read(cx).value().trim().to_string();
                        let raw_prompt = this.settings_schedule_prompt.read(cx).value().trim().to_string();

                        if let Err(e) = hadron_lattice::validate_task_id(&raw_id) {
                            this.settings_schedule_status_msg = Some((false, format!("Invalid schedule ID: {e}")));
                            cx.notify();
                            return;
                        }
                        if let Err(e) = hadron_lattice::validate_cron(&raw_cron) {
                            this.settings_schedule_status_msg = Some((false, format!("Invalid cron expression: {e}")));
                            cx.notify();
                            return;
                        }

                        let prompt_body = if raw_prompt.is_empty() {
                            format!("# Scheduled Task: {raw_id}\n\nExecute recurring task `{raw_id}`.")
                        } else {
                            raw_prompt
                        };

                        let root = root_for_add.clone();
                        let missed_policy = this.settings_schedule_missed_policy;
                        let target = if raw_target.is_empty() {
                            "@orchestrator".to_string()
                        } else if raw_target.starts_with('@') {
                            raw_target
                        } else {
                            format!("@{raw_target}")
                        };
                        this.settings_schedule_id.update(cx, |s, cx| s.set_value("", window, cx));
                        this.settings_schedule_prompt.update(cx, |s, cx| s.set_value("", window, cx));
                        this.settings_schedule_status_msg = Some((
                            true,
                            format!("Saving scheduled task '{raw_id}'…"),
                        ));
                        cx.spawn(async move |this, cx| {
                            let (outcome, snap) = cx
                                .background_executor()
                                .spawn(async move {
                                    let res = upsert_schedule_job(
                                        &root,
                                        &raw_id,
                                        &raw_cron,
                                        target,
                                        missed_policy,
                                        &prompt_body,
                                    );
                                    (res, super::super::reload::gather_schedule_snapshot(&root))
                                })
                                .await;
                            let _ = this.update(cx, |chamber, cx| {
                                chamber.apply_schedule_snapshot(snap);
                                chamber.settings_schedule_status_msg = Some(match outcome {
                                    Ok(msg) => (true, msg),
                                    Err(err) => (false, err),
                                });
                                cx.notify();
                            });
                        })
                        .detach();
                        cx.notify();
                    })),
            );

        let create_section = settings_card_section(
            "Add / Update Scheduled Task",
            Some(IconName::Plus),
            create_content,
        );

        v_flex()
            .gap_4()
            .child(configured_section)
            .child(create_section)
    }

    /// Dedicated Gate Rules view (`Settings -> Gate Rules`): browse, toggle, add, delete,
    /// apply language presets, and live-test `.hadron/rules.json` purely from in-memory state.
    pub(super) fn gate_rules_settings_view(
        &mut self,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let rules = self.cached_project_rules.rules.clone();
        let load_error = self.cached_project_rules_error.clone();
        let has_load_error = load_error.is_some();

        // 1. Starter Presets row
        let presets = [
            ("rust", "Rust"),
            ("typescript", "TypeScript"),
            ("python", "Python"),
            ("general", "General"),
        ];
        let mut preset_pills = h_flex().gap_1p5().items_center().flex_wrap();
        for (idx, (preset_key, label)) in presets.iter().enumerate() {
            let key_owned = (*preset_key).to_string();
            preset_pills = preset_pills.child(
                div()
                    .id(("gate-rule-preset-btn", idx))
                    .px_2p5()
                    .py_1()
                    .rounded_md()
                    .border_1()
                    .border_color(theme::border())
                    .bg(theme::bg_surface_raised())
                    .hover(|s| s.border_color(theme::accent()).bg(theme::glass_card()))
                    .cursor_pointer()
                    .text_xs()
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .text_color(theme::text())
                    .child(format!("+ {label}"))
                    .on_click(cx.listener(move |this, _, _window, cx| {
                        if let Some(ref err) = this.cached_project_rules_error {
                            this.settings_rule_status_msg = Some((
                                false,
                                format!("Fix `.hadron/rules.json` before saving: {err}"),
                            ));
                            cx.notify();
                            return;
                        }
                        match hadron_lattice::gate_rules::starter_preset_rules(&key_owned) {
                            Ok(preset_rules) => {
                                let mut next = this.cached_project_rules.clone();
                                let (added, skipped) =
                                    crate::text::merge_preset_rules(&mut next, preset_rules);
                                if added == 0 {
                                    this.settings_rule_status_msg = Some((
                                        true,
                                        format!(
                                            "Preset `{key_owned}` already applied ({skipped} existing rule(s) kept)."
                                        ),
                                    ));
                                    cx.notify();
                                } else {
                                    this.save_project_rules_in_background(
                                        next,
                                        Some(format!(
                                            "Applied `{key_owned}` preset (+{added} rule(s), {skipped} existing)."
                                        )),
                                        cx,
                                    );
                                }
                            }
                            Err(e) => {
                                this.settings_rule_status_msg = Some((false, e));
                                cx.notify();
                            }
                        }
                    })),
            );
        }

        // 2. Active Project Rules card
        let mut configured_content = v_flex().gap_3().w_full();
        if let Some(err) = load_error {
            configured_content = configured_content.child(
                h_flex()
                    .w_full()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .p_2p5()
                    .rounded_md()
                    .bg(theme::bg_surface_raised())
                    .border_1()
                    .border_color(theme::error())
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_xs()
                            .text_color(theme::error())
                            .child(format!("Failed to load .hadron/rules.json: {err}")),
                    )
                    .child(
                        div()
                            .id("gate-rules-reload-btn")
                            .px_2()
                            .py_1()
                            .rounded_md()
                            .border_1()
                            .border_color(theme::border())
                            .bg(theme::bg_base())
                            .hover(|s| s.border_color(theme::accent()))
                            .cursor_pointer()
                            .text_xs()
                            .text_color(theme::text())
                            .child("Reload")
                            .on_click(cx.listener(|this, _, _window, cx| {
                                this.refresh_project_rules_in_background(cx);
                            })),
                    ),
            );
        }

        configured_content = configured_content.child(
            h_flex()
                .w_full()
                .items_center()
                .justify_between()
                .gap_2()
                .flex_wrap()
                .child(
                    div()
                        .text_xs()
                        .text_color(theme::text_secondary())
                        .child("Enforced by Gluon Merge Gate, `hadron-gluon audit-diff`, Forge pre-flight, and `/rules`."),
                )
                .child(preset_pills),
        );

        if rules.is_empty() {
            configured_content = configured_content.child(
                div()
                    .w_full()
                    .p_3()
                    .rounded_md()
                    .bg(theme::bg_surface_raised())
                    .border_1()
                    .border_color(theme::border())
                    .text_xs()
                    .text_color(theme::text_muted())
                    .child("No custom project rules in `.hadron/rules.json`. Apply a starter preset above, add one below, or use `/rules preset rust` in Chat."),
            );
        } else {
            for (idx, rule) in rules.iter().enumerate() {
                let rule_id = rule.id.clone();
                let rule_id_toggle = rule_id.clone();
                let rule_id_delete = rule_id.clone();
                let sev_label = match rule.severity {
                    hadron_lattice::gate_rules::RuleSeverity::Block => "BLOCK",
                    hadron_lattice::gate_rules::RuleSeverity::Warn => "WARN",
                };
                let sev_color = match rule.severity {
                    hadron_lattice::gate_rules::RuleSeverity::Block => theme::error(),
                    hadron_lattice::gate_rules::RuleSeverity::Warn => theme::warning(),
                };
                let scope_text = if rule.path_globs.is_empty() {
                    "*".to_string()
                } else {
                    rule.path_globs.join(", ")
                };

                configured_content = configured_content.child(
                    v_flex()
                        .w_full()
                        .p_2p5()
                        .gap_1p5()
                        .rounded_md()
                        .bg(theme::bg_surface_raised())
                        .border_1()
                        .border_color(theme::border())
                        .child(
                            h_flex()
                                .w_full()
                                .items_center()
                                .justify_between()
                                .gap_2()
                                .child(
                                    h_flex()
                                        .flex_1()
                                        .min_w_0()
                                        .items_center()
                                        .gap_2()
                                        .flex_wrap()
                                        .child(
                                            div()
                                                .px_1p5()
                                                .py_0p5()
                                                .rounded_sm()
                                                .border_1()
                                                .border_color(sev_color)
                                                .text_size(px(10.0))
                                                .font_weight(gpui::FontWeight::BOLD)
                                                .text_color(sev_color)
                                                .child(sev_label),
                                        )
                                        .child(
                                            div()
                                                .text_xs()
                                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                                .text_color(if rule.enabled {
                                                    theme::text()
                                                } else {
                                                    theme::text_muted()
                                                })
                                                .child(rule.name.clone()),
                                        )
                                        .child(
                                            div()
                                                .text_xs()
                                                .text_color(theme::text_muted())
                                                .child(format!("({})", rule.id)),
                                        ),
                                )
                                .child(
                                    h_flex()
                                        .items_center()
                                        .gap_1p5()
                                        .flex_shrink_0()
                                        .child(
                                            div()
                                                .id(("gate-rule-toggle-btn", idx))
                                                .px_2()
                                                .py_0p5()
                                                .rounded_md()
                                                .border_1()
                                                .border_color(if rule.enabled {
                                                    theme::success()
                                                } else {
                                                    theme::border()
                                                })
                                                .bg(theme::bg_base())
                                                .hover(|s| s.border_color(theme::accent()))
                                                .cursor_pointer()
                                                .text_xs()
                                                .text_color(if rule.enabled {
                                                    theme::success()
                                                } else {
                                                    theme::text_muted()
                                                })
                                                .child(if rule.enabled { "Enabled" } else { "Disabled" })
                                                .on_click(cx.listener(move |this, _, _window, cx| {
                                                    if this.cached_project_rules_error.is_some() {
                                                        return;
                                                    }
                                                    let mut next = this.cached_project_rules.clone();
                                                    if let Some(target) = next
                                                        .rules
                                                        .iter_mut()
                                                        .find(|r| r.id == rule_id_toggle)
                                                    {
                                                        target.enabled = !target.enabled;
                                                        let state = if target.enabled {
                                                            "Enabled"
                                                        } else {
                                                            "Disabled"
                                                        };
                                                        this.save_project_rules_in_background(
                                                            next,
                                                            Some(format!("{state} rule `{rule_id_toggle}`.")),
                                                            cx,
                                                        );
                                                    }
                                                })),
                                        )
                                        .child(
                                            div()
                                                .id(("gate-rule-delete-btn", idx))
                                                .px_2()
                                                .py_0p5()
                                                .rounded_md()
                                                .border_1()
                                                .border_color(theme::border())
                                                .bg(theme::bg_base())
                                                .hover(|s| s.border_color(theme::error()))
                                                .cursor_pointer()
                                                .text_xs()
                                                .text_color(theme::error())
                                                .child("Delete")
                                                .on_click(cx.listener(move |this, _, _window, cx| {
                                                    if this.cached_project_rules_error.is_some() {
                                                        return;
                                                    }
                                                    let mut next = this.cached_project_rules.clone();
                                                    let before = next.rules.len();
                                                    next.rules.retain(|r| r.id != rule_id_delete);
                                                    if next.rules.len() != before {
                                                        this.save_project_rules_in_background(
                                                            next,
                                                            Some(format!("Deleted rule `{rule_id_delete}`.")),
                                                            cx,
                                                        );
                                                    }
                                                })),
                                        ),
                                ),
                        )
                        .child(
                            h_flex()
                                .w_full()
                                .gap_2()
                                .flex_wrap()
                                .items_center()
                                .child(
                                    div()
                                        .px_1p5()
                                        .py_0p5()
                                        .rounded_sm()
                                        .bg(theme::bg_base())
                                        .text_xs()
                                        .text_color(theme::accent())
                                        .child(format!("/{}/", rule.pattern)),
                                )
                                .child(
                                    div()
                                        .px_1p5()
                                        .py_0p5()
                                        .rounded_sm()
                                        .bg(theme::bg_base())
                                        .text_xs()
                                        .text_color(theme::text_secondary())
                                        .child(format!("files: {scope_text}")),
                                )
                                .when(rule.skip_tests, |row| {
                                    row.child(
                                        div()
                                            .px_1p5()
                                            .py_0p5()
                                            .rounded_sm()
                                            .bg(theme::bg_base())
                                            .text_xs()
                                            .text_color(theme::text_muted())
                                            .child("skip tests"),
                                    )
                                }),
                        )
                        .when(!rule.message.trim().is_empty(), |card| {
                            card.child(
                                div()
                                    .text_xs()
                                    .text_color(theme::text_secondary())
                                    .child(rule.message.clone()),
                            )
                        }),
                );
            }
        }

        let configured_section = settings_card_section(
            "Project Gate Rules (.hadron/rules.json)",
            Some(IconName::TriangleAlert),
            configured_content,
        );

        // 2b. Git Audit Hooks card (pre-commit / pre-push, backed off-thread by `hadron_gluon::hooks`)
        let hooks_loading = self.git_hooks_loading;
        let hooks_error = self.cached_git_hooks_error.clone();
        let hooks_report = self.cached_git_hooks_status.clone();

        let mut hooks_content = v_flex().gap_3().w_full();
        let hooks_dir_caption = hooks_report
            .as_ref()
            .filter(|r| !r.hooks_dir.trim().is_empty())
            .map(|r| format!("Hooks dir: {}", r.hooks_dir));
        hooks_content = hooks_content.child(
            h_flex()
                .w_full()
                .items_center()
                .justify_between()
                .gap_2()
                .flex_wrap()
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .gap_0p5()
                        .child(
                            div()
                                .text_xs()
                                .text_color(theme::text_secondary())
                                .child("Run `hadron audit-diff` automatically on Git commit or push without overwriting existing user hooks."),
                        )
                        .when_some(hooks_dir_caption, |col, caption| {
                            col.child(
                                div()
                                    .text_xs()
                                    .text_color(theme::text_muted())
                                    .truncate()
                                    .child(caption),
                            )
                        }),
                )
                .child(
                    div()
                        .id("git-hooks-refresh-btn")
                        .flex_shrink_0()
                        .px_2p5()
                        .py_1()
                        .rounded_md()
                        .border_1()
                        .border_color(theme::border())
                        .bg(theme::bg_surface_raised())
                        .hover(|s| s.border_color(theme::accent()).bg(theme::glass_card()))
                        .cursor_pointer()
                        .text_xs()
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .text_color(theme::text())
                        .child(if hooks_loading { "Refreshing…" } else { "Refresh" })
                        .on_click(cx.listener(|this, _, _window, cx| {
                            this.refresh_git_hooks_in_background(cx);
                        })),
                ),
        );

        if let Some(err) = hooks_error {
            hooks_content = hooks_content.child(
                div()
                    .w_full()
                    .p_2p5()
                    .rounded_md()
                    .bg(theme::bg_surface_raised())
                    .border_1()
                    .border_color(theme::error())
                    .text_xs()
                    .text_color(theme::error())
                    .child(format!("Failed to inspect Git hooks: {err}")),
            );
        } else if let Some(report) = hooks_report {
            for (idx, st) in report.hooks.iter().enumerate() {
                let hook_kind = st.hook;
                let (state_label, state_tone) = hook_state_badge(st.state);
                let state_color = hook_badge_color(state_tone);
                let indicators = format_hook_indicators(st);
                let can_uninstall = st.installed
                    || st.state == hadron_gluon::hooks::HookInstallState::Malformed;

                let mut left_meta = h_flex()
                    .flex_1()
                    .min_w_0()
                    .items_center()
                    .gap_2()
                    .flex_wrap()
                    .child(
                        div()
                            .text_xs()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(theme::text())
                            .child(st.hook.filename()),
                    )
                    .child(
                        div()
                            .px_1p5()
                            .py_0p5()
                            .rounded_sm()
                            .border_1()
                            .border_color(state_color)
                            .text_size(px(10.0))
                            .font_weight(gpui::FontWeight::BOLD)
                            .text_color(state_color)
                            .child(state_label),
                    );

                for indicator in indicators {
                    let ind_color = if indicator == "Strict" {
                        theme::accent()
                    } else {
                        theme::text_secondary()
                    };
                    let ind_border = if indicator == "Strict" {
                        theme::accent()
                    } else {
                        theme::border()
                    };
                    left_meta = left_meta.child(
                        div()
                            .px_1p5()
                            .py_0p5()
                            .rounded_sm()
                            .border_1()
                            .border_color(ind_border)
                            .bg(theme::bg_base())
                            .text_size(px(10.0))
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .text_color(ind_color)
                            .child(indicator),
                    );
                }

                let action_buttons = h_flex()
                    .items_center()
                    .gap_1p5()
                    .flex_shrink_0()
                    .child(
                        div()
                            .id(("git-hook-install-btn", idx))
                            .px_2()
                            .py_0p5()
                            .rounded_md()
                            .border_1()
                            .border_color(theme::border())
                            .bg(theme::bg_base())
                            .hover(|s| s.border_color(theme::accent()))
                            .cursor_pointer()
                            .text_xs()
                            .text_color(theme::text())
                            .child("Install")
                            .on_click(cx.listener(move |this, _, _window, cx| {
                                this.run_git_hook_action_in_background(
                                    hook_kind,
                                    super::super::actions::GitHookUiAction::Install {
                                        strict: false,
                                    },
                                    cx,
                                );
                            })),
                    )
                    .child(
                        div()
                            .id(("git-hook-install-strict-btn", idx))
                            .px_2()
                            .py_0p5()
                            .rounded_md()
                            .border_1()
                            .border_color(theme::accent())
                            .bg(theme::bg_base())
                            .hover(|s| s.bg(theme::glass_card()))
                            .cursor_pointer()
                            .text_xs()
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .text_color(theme::accent())
                            .child("Install (Strict)")
                            .on_click(cx.listener(move |this, _, _window, cx| {
                                this.run_git_hook_action_in_background(
                                    hook_kind,
                                    super::super::actions::GitHookUiAction::Install {
                                        strict: true,
                                    },
                                    cx,
                                );
                            })),
                    )
                    .child(
                        div()
                            .id(("git-hook-uninstall-btn", idx))
                            .px_2()
                            .py_0p5()
                            .rounded_md()
                            .border_1()
                            .border_color(theme::border())
                            .bg(theme::bg_base())
                            .hover(move |s| {
                                if can_uninstall {
                                    s.border_color(theme::error())
                                } else {
                                    s.border_color(theme::border())
                                }
                            })
                            .cursor_pointer()
                            .text_xs()
                            .text_color(if can_uninstall {
                                theme::error()
                            } else {
                                theme::text_muted()
                            })
                            .child("Uninstall")
                            .on_click(cx.listener(move |this, _, _window, cx| {
                                this.run_git_hook_action_in_background(
                                    hook_kind,
                                    super::super::actions::GitHookUiAction::Uninstall,
                                    cx,
                                );
                            })),
                    );

                hooks_content = hooks_content.child(
                    v_flex()
                        .w_full()
                        .p_2p5()
                        .gap_1p5()
                        .rounded_md()
                        .bg(theme::bg_surface_raised())
                        .border_1()
                        .border_color(theme::border())
                        .child(
                            h_flex()
                                .w_full()
                                .items_center()
                                .justify_between()
                                .gap_2()
                                .flex_wrap()
                                .child(left_meta)
                                .child(action_buttons),
                        )
                        .child(
                            h_flex()
                                .w_full()
                                .items_center()
                                .gap_2()
                                .flex_wrap()
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(theme::text_secondary())
                                        .child(hook_kind_description(st.hook)),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .text_xs()
                                        .text_color(theme::text_muted())
                                        .truncate()
                                        .child(st.path.clone()),
                                ),
                        ),
                );
            }
        } else {
            hooks_content = hooks_content.child(
                div()
                    .w_full()
                    .p_3()
                    .rounded_md()
                    .bg(theme::bg_surface_raised())
                    .border_1()
                    .border_color(theme::border())
                    .text_xs()
                    .text_color(theme::text_muted())
                    .child(if hooks_loading {
                        "Inspecting repository Git hooks…"
                    } else {
                        "Click Refresh to inspect repository Git hooks."
                    }),
            );
        }

        let hooks_section = settings_card_section(
            "Git Audit Hooks",
            Some(IconName::CircleCheck),
            hooks_content,
        );

        // 3. Add Custom Rule form
        let selected_sev = self.settings_rule_severity;
        let skip_tests = self.settings_rule_skip_tests;
        let sev_pills = h_flex()
            .gap_1p5()
            .items_center()
            .child(
                div()
                    .id("gate-rule-sev-block")
                    .px_2p5()
                    .py_1()
                    .rounded_md()
                    .border_1()
                    .border_color(if selected_sev == hadron_lattice::gate_rules::RuleSeverity::Block {
                        theme::error()
                    } else {
                        theme::border()
                    })
                    .bg(if selected_sev == hadron_lattice::gate_rules::RuleSeverity::Block {
                        theme::glass_card()
                    } else {
                        theme::bg_surface_raised().into()
                    })
                    .cursor_pointer()
                    .text_xs()
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .text_color(if selected_sev == hadron_lattice::gate_rules::RuleSeverity::Block {
                        theme::error()
                    } else {
                        theme::text_secondary()
                    })
                    .child("Block Merge")
                    .on_click(cx.listener(|this, _, _window, cx| {
                        this.settings_rule_severity =
                            hadron_lattice::gate_rules::RuleSeverity::Block;
                        cx.notify();
                    })),
            )
            .child(
                div()
                    .id("gate-rule-sev-warn")
                    .px_2p5()
                    .py_1()
                    .rounded_md()
                    .border_1()
                    .border_color(if selected_sev == hadron_lattice::gate_rules::RuleSeverity::Warn {
                        theme::warning()
                    } else {
                        theme::border()
                    })
                    .bg(if selected_sev == hadron_lattice::gate_rules::RuleSeverity::Warn {
                        theme::glass_card()
                    } else {
                        theme::bg_surface_raised().into()
                    })
                    .cursor_pointer()
                    .text_xs()
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .text_color(if selected_sev == hadron_lattice::gate_rules::RuleSeverity::Warn {
                        theme::warning()
                    } else {
                        theme::text_secondary()
                    })
                    .child("Warn Only")
                    .on_click(cx.listener(|this, _, _window, cx| {
                        this.settings_rule_severity =
                            hadron_lattice::gate_rules::RuleSeverity::Warn;
                        cx.notify();
                    })),
            )
            .child(
                div()
                    .id("gate-rule-skip-tests-toggle")
                    .px_2p5()
                    .py_1()
                    .rounded_md()
                    .border_1()
                    .border_color(if skip_tests {
                        theme::accent()
                    } else {
                        theme::border()
                    })
                    .bg(if skip_tests {
                        theme::glass_card()
                    } else {
                        theme::bg_surface_raised().into()
                    })
                    .cursor_pointer()
                    .text_xs()
                    .text_color(if skip_tests {
                        theme::accent()
                    } else {
                        theme::text_secondary()
                    })
                    .child(if skip_tests {
                        "Skip Tests: On"
                    } else {
                        "Skip Tests: Off"
                    })
                    .on_click(cx.listener(|this, _, _window, cx| {
                        this.settings_rule_skip_tests = !this.settings_rule_skip_tests;
                        cx.notify();
                    })),
            );

        let status_banner = self.settings_rule_status_msg.as_ref().map(|(ok, msg)| {
            let color = if *ok { theme::success() } else { theme::error() };
            div()
                .w_full()
                .p_2()
                .rounded_md()
                .bg(theme::bg_surface_raised())
                .border_1()
                .border_color(color)
                .text_xs()
                .text_color(color)
                .child(msg.clone())
        });

        let create_content = v_flex()
            .gap_3()
            .w_full()
            .when_some(status_banner, |v, b| v.child(b))
            .child(
                h_flex()
                    .w_full()
                    .gap_3()
                    .child(
                        div().flex_1().child(settings_field_stacked(
                            "Rule ID (slug)",
                            Input::new(&self.settings_rule_id).w_full().into_any_element(),
                        )),
                    )
                    .child(
                        div().flex_1().child(settings_field_stacked(
                            "Display Name (optional)",
                            Input::new(&self.settings_rule_name).w_full().into_any_element(),
                        )),
                    ),
            )
            .child(settings_field_stacked(
                "Forbidden Regex Pattern (Rust linear-time regex)",
                Input::new(&self.settings_rule_pattern).w_full().into_any_element(),
            ))
            .child(
                h_flex()
                    .w_full()
                    .gap_3()
                    .child(
                        div().flex_1().child(settings_field_stacked(
                            "File Path Globs (comma-separated)",
                            Input::new(&self.settings_rule_globs).w_full().into_any_element(),
                        )),
                    )
                    .child(
                        div().flex_1().child(settings_field_stacked(
                            "Remediation Message",
                            Input::new(&self.settings_rule_message).w_full().into_any_element(),
                        )),
                    ),
            )
            .child(settings_field(
                "Enforcement & Scope",
                Some("Block rejects the merge gate; Warn emits a non-blocking advisory."),
                sev_pills.into_any_element(),
            ))
            .child(
                div()
                    .id("add-gate-rule-btn")
                    .w_full()
                    .py_2()
                    .px_3()
                    .rounded_md()
                    .border_1()
                    .border_color(if has_load_error {
                        theme::border()
                    } else {
                        theme::accent()
                    })
                    .bg(theme::bg_surface_raised())
                    .hover(|s| s.bg(theme::glass_card()))
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_xs()
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(if has_load_error {
                        theme::text_muted()
                    } else {
                        theme::accent()
                    })
                    .child("Add Gate Rule")
                    .on_click(cx.listener(|this, _, window, cx| {
                        if let Some(ref err) = this.cached_project_rules_error {
                            this.settings_rule_status_msg = Some((
                                false,
                                format!("Fix `.hadron/rules.json` before adding rules: {err}"),
                            ));
                            cx.notify();
                            return;
                        }
                        let id = this.settings_rule_id.read(cx).value().trim().to_string();
                        let name_raw = this.settings_rule_name.read(cx).value().trim().to_string();
                        let pattern = this.settings_rule_pattern.read(cx).value().trim().to_string();
                        let globs_raw = this.settings_rule_globs.read(cx).value().to_string();
                        let msg_raw = this.settings_rule_message.read(cx).value().trim().to_string();

                        if let Err(e) = hadron_lattice::gate_rules::validate_rule_id(&id) {
                            this.settings_rule_status_msg = Some((false, e));
                            cx.notify();
                            return;
                        }
                        if pattern.is_empty() {
                            this.settings_rule_status_msg =
                                Some((false, "Regex pattern cannot be empty.".to_string()));
                            cx.notify();
                            return;
                        }
                        if this.cached_project_rules.rules.iter().any(|r| r.id == id) {
                            this.settings_rule_status_msg = Some((
                                false,
                                format!("Rule `{id}` already exists. Delete it first to replace."),
                            ));
                            cx.notify();
                            return;
                        }
                        let path_globs: Vec<String> = globs_raw
                            .split(',')
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .map(str::to_string)
                            .collect();
                        let candidate = hadron_lattice::gate_rules::ProjectGateRule {
                            id: id.clone(),
                            name: if name_raw.is_empty() {
                                id.clone()
                            } else {
                                name_raw
                            },
                            enabled: true,
                            pattern,
                            path_globs,
                            exclude_globs: Vec::new(),
                            skip_tests: this.settings_rule_skip_tests,
                            severity: this.settings_rule_severity,
                            message: if msg_raw.is_empty() {
                                format!("Matched project gate rule `{id}`")
                            } else {
                                msg_raw
                            },
                        };
                        if let Err(e) = hadron_gatekeeper::lint_candidate_diff_with_rules(
                            "",
                            std::slice::from_ref(&candidate),
                        ) {
                            this.settings_rule_status_msg = Some((false, e));
                            cx.notify();
                            return;
                        }
                        let mut next = this.cached_project_rules.clone();
                        next.rules.push(candidate);
                        this.settings_rule_id.update(cx, |s, cx| s.set_value("", window, cx));
                        this.settings_rule_name.update(cx, |s, cx| s.set_value("", window, cx));
                        this.settings_rule_pattern.update(cx, |s, cx| s.set_value("", window, cx));
                        this.settings_rule_globs.update(cx, |s, cx| s.set_value("", window, cx));
                        this.settings_rule_message.update(cx, |s, cx| s.set_value("", window, cx));
                        this.save_project_rules_in_background(
                            next,
                            Some(format!("Added gate rule `{id}`.")),
                            cx,
                        );
                    })),
            );

        let create_section = settings_card_section(
            "Add Custom Rule",
            Some(IconName::Plus),
            create_content,
        );

        // 4. Pure In-Memory Live Rule Tester
        let test_path = self.settings_rule_test_path.read(cx).value().trim().to_string();
        let test_snippet = self.settings_rule_test_snippet.read(cx).value().to_string();
        let live_result = if test_snippet.trim().is_empty() {
            div()
                .text_xs()
                .text_color(theme::text_muted())
                .child("Enter a file path and sample code line to test active rules live in memory.")
                .into_any_element()
        } else {
            match crate::text::evaluate_live_rule_sample(
                &self.cached_project_rules.rules,
                &test_path,
                &test_snippet,
            ) {
                Ok(eval) if eval.blocks.is_empty() && eval.warnings.is_empty() => div()
                    .w_full()
                    .p_2()
                    .rounded_md()
                    .bg(theme::bg_surface_raised())
                    .border_1()
                    .border_color(theme::success())
                    .text_xs()
                    .text_color(theme::success())
                    .child(format!("PASS — no rules matched in `{test_path}`."))
                    .into_any_element(),
                Ok(eval) => {
                    let mut rows = v_flex().gap_1p5().w_full();
                    for v in eval.blocks {
                        rows = rows.child(
                            div()
                                .w_full()
                                .p_2()
                                .rounded_md()
                                .bg(theme::bg_surface_raised())
                                .border_1()
                                .border_color(theme::error())
                                .text_xs()
                                .text_color(theme::error())
                                .child(format!(
                                    "[BLOCK] {} (line {}): {}",
                                    v.rule_name, v.line_number, v.snippet
                                )),
                        );
                    }
                    for v in eval.warnings {
                        rows = rows.child(
                            div()
                                .w_full()
                                .p_2()
                                .rounded_md()
                                .bg(theme::bg_surface_raised())
                                .border_1()
                                .border_color(theme::warning())
                                .text_xs()
                                .text_color(theme::warning())
                                .child(format!(
                                    "[WARN] {} (line {}): {}",
                                    v.rule_name, v.line_number, v.snippet
                                )),
                        );
                    }
                    rows.into_any_element()
                }
                Err(err) => div()
                    .w_full()
                    .p_2()
                    .rounded_md()
                    .bg(theme::bg_surface_raised())
                    .border_1()
                    .border_color(theme::error())
                    .text_xs()
                    .text_color(theme::error())
                    .child(err)
                    .into_any_element(),
            }
        };

        let tester_content = v_flex()
            .gap_3()
            .w_full()
            .child(
                h_flex()
                    .w_full()
                    .gap_3()
                    .child(
                        div().flex_1().child(settings_field_stacked(
                            "Sample File Path",
                            Input::new(&self.settings_rule_test_path)
                                .w_full()
                                .into_any_element(),
                        )),
                    )
                    .child(
                        div().flex_1().child(settings_field_stacked(
                            "Sample Added Line",
                            Input::new(&self.settings_rule_test_snippet)
                                .w_full()
                                .into_any_element(),
                        )),
                    ),
            )
            .child(live_result);

        let tester_section = settings_card_section(
            "Live Rule Tester (In-Memory)",
            Some(IconName::Eye),
            tester_content,
        );

        v_flex()
            .gap_4()
            .child(configured_section)
            .child(hooks_section)
            .child(create_section)
            .child(tester_section)
    }
}

/// Pure metadata for the Settings right-panel header: optional category icon (`None` for
/// Human/Quark targets, which render their live avatar), title, and concise subtitle.
pub(super) fn settings_header_meta(
    target: &SettingsTarget,
    preview_name: &str,
) -> (Option<IconName>, String, &'static str) {
    match target {
        SettingsTarget::Appearance => (
            Some(IconName::Palette),
            "Appearance & Typography".to_string(),
            "Theme presets, accent color, fonts, and layout density",
        ),
        SettingsTarget::Execution => (
            Some(IconName::Cpu),
            "Execution & Swarm Limits".to_string(),
            "Concurrency bounds, watchdogs, merge strategy, and nucleus budget",
        ),
        SettingsTarget::Environment => (
            Some(IconName::Settings),
            "Environment & Defaults".to_string(),
            "Default mode, editor, audio cues, notifications, and sandboxing",
        ),
        SettingsTarget::Providers => (
            Some(IconName::Cpu),
            "Providers".to_string(),
            "Connect ACP agents, CLI tools, and HTTP model endpoints",
        ),
        SettingsTarget::Skills => (
            Some(IconName::Folder),
            "Skills".to_string(),
            "Standard swarm procedures and custom repository or global skills",
        ),
        SettingsTarget::Schedules => (
            Some(IconName::CircleCheck),
            "Scheduled Tasks".to_string(),
            "Recurring cron jobs and missed-run policies",
        ),
        SettingsTarget::GateRules => (
            Some(IconName::TriangleAlert),
            "Gate Rules".to_string(),
            "Declarative pre-merge audit rules and local Git hooks",
        ),
        SettingsTarget::Human => (
            None,
            format!("Editing {preview_name}"),
            "Display name, avatar, and accent color in the chamber",
        ),
        SettingsTarget::Quark(_) => (
            None,
            format!("Editing {preview_name}"),
            "Identity, model, reasoning effort, permissions, and skill policy",
        ),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum HookBadgeTone {
    Success,
    Warning,
    Error,
    Muted,
}

pub(super) fn hook_state_badge(
    state: hadron_gluon::hooks::HookInstallState,
) -> (&'static str, HookBadgeTone) {
    use hadron_gluon::hooks::HookInstallState;
    match state {
        HookInstallState::Installed => ("Installed", HookBadgeTone::Success),
        HookInstallState::InstalledNotExecutable => ("Not Executable", HookBadgeTone::Warning),
        HookInstallState::UnmanagedHookPresent => ("Unmanaged", HookBadgeTone::Warning),
        HookInstallState::Malformed => ("Malformed", HookBadgeTone::Error),
        HookInstallState::NotInstalled => ("Not Installed", HookBadgeTone::Muted),
    }
}

pub(super) fn hook_badge_color(tone: HookBadgeTone) -> gpui::Rgba {
    match tone {
        HookBadgeTone::Success => theme::success(),
        HookBadgeTone::Warning => theme::warning(),
        HookBadgeTone::Error => theme::error(),
        HookBadgeTone::Muted => theme::text_muted(),
    }
}

pub(super) fn hook_kind_description(kind: hadron_gluon::hooks::GitHookKind) -> &'static str {
    match kind {
        hadron_gluon::hooks::GitHookKind::PreCommit => "Audits staged changes (`--staged`).",
        hadron_gluon::hooks::GitHookKind::PrePush => "Audits outgoing pushed ref ranges.",
    }
}

pub(super) fn format_hook_indicators(
    status: &hadron_gluon::hooks::SingleHookStatus,
) -> Vec<&'static str> {
    let mut out = Vec::new();
    if status.strict {
        out.push("Strict");
    }
    if status.has_user_hook {
        out.push("User Hook");
    }
    out
}

pub(in crate::app) use crate::workspace_io::toggle_schedule_enabled;
use crate::workspace_io::{
    cycle_schedule_missed_policy, ensure_schedule_task_markdown, remove_schedule_job,
    upsert_schedule_job,
};

/// Splits roster quarks into `(active_ids, catalogue_ids)` where active seats are
/// `adopted && enabled`, sorting each bucket case-insensitively by resolved display
/// name then quark ID.
pub(crate) fn partition_and_sort_settings_roster<F>(
    roster: &[RosterRow],
    resolve_name: F,
) -> (Vec<String>, Vec<String>)
where
    F: Fn(&str) -> String,
{
    let mut active: Vec<(String, String)> = Vec::new();
    let mut catalogue: Vec<(String, String)> = Vec::new();

    for r in roster {
        let name = resolve_name(&r.id);
        if r.adopted && r.enabled {
            active.push((r.id.clone(), name));
        } else {
            catalogue.push((r.id.clone(), name));
        }
    }

    let cmp = |a: &(String, String), b: &(String, String)| {
        a.1.to_lowercase()
            .cmp(&b.1.to_lowercase())
            .then_with(|| a.0.to_lowercase().cmp(&b.0.to_lowercase()))
    };
    active.sort_by(cmp);
    catalogue.sort_by(cmp);

    (
        active.into_iter().map(|(id, _)| id).collect(),
        catalogue.into_iter().map(|(id, _)| id).collect(),
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum CliVersionBadgeTone {
    Success,
    Warning,
    Info,
    Error,
    Muted,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct CliVersionDisplaySummary {
    pub installed_text: String,
    pub badge_text: String,
    pub badge_tone: CliVersionBadgeTone,
    pub detail_note: Option<String>,
    pub detail_is_error: bool,
    pub is_probing: bool,
    pub is_updating: bool,
}

pub(super) fn cli_version_badge_summary(
    state: &super::CliVersionProbeState,
) -> CliVersionDisplaySummary {
    use hadron_gluon::adapter::cli_version::CliVersionStatus;
    match state {
        super::CliVersionProbeState::Idle => CliVersionDisplaySummary {
            installed_text: "Not checked".to_string(),
            badge_text: "Idle".to_string(),
            badge_tone: CliVersionBadgeTone::Muted,
            detail_note: None,
            detail_is_error: false,
            is_probing: false,
            is_updating: false,
        },
        super::CliVersionProbeState::Probing => CliVersionDisplaySummary {
            installed_text: "Checking…".to_string(),
            badge_text: "Checking…".to_string(),
            badge_tone: CliVersionBadgeTone::Info,
            detail_note: None,
            detail_is_error: false,
            is_probing: true,
            is_updating: false,
        },
        super::CliVersionProbeState::Updating => CliVersionDisplaySummary {
            installed_text: "Updating…".to_string(),
            badge_text: "Updating…".to_string(),
            badge_tone: CliVersionBadgeTone::Info,
            detail_note: None,
            detail_is_error: false,
            is_probing: false,
            is_updating: true,
        },
        super::CliVersionProbeState::Error(msg) => CliVersionDisplaySummary {
            installed_text: "Update failed".to_string(),
            badge_text: "Error".to_string(),
            badge_tone: CliVersionBadgeTone::Error,
            detail_note: Some(msg.clone()),
            detail_is_error: true,
            is_probing: false,
            is_updating: false,
        },
        super::CliVersionProbeState::Ready(report) => {
            let installed_text = report
                .installed
                .as_ref()
                .map(|v| format!("v{v}"))
                .or_else(|| report.installed_raw.clone())
                .unwrap_or_else(|| "Not found".to_string());
            let (badge_text, badge_tone) = match report.status {
                CliVersionStatus::UpToDate => (
                    "Up to date".to_string(),
                    CliVersionBadgeTone::Success,
                ),
                CliVersionStatus::UpdateAvailable => {
                    let label = match (&report.installed, &report.latest) {
                        (Some(cur), Some(lat)) => format!("v{cur} \u{2192} v{lat}"),
                        (_, Some(lat)) => format!("Update v{lat}"),
                        _ => "Update available".to_string(),
                    };
                    (label, CliVersionBadgeTone::Warning)
                }
                CliVersionStatus::InstalledOnly => {
                    ("Installed".to_string(), CliVersionBadgeTone::Info)
                }
                CliVersionStatus::NotFound => {
                    ("Not found".to_string(), CliVersionBadgeTone::Error)
                }
            };
            CliVersionDisplaySummary {
                installed_text,
                badge_text,
                badge_tone,
                detail_note: report.error.clone().or_else(|| report.note.clone()),
                detail_is_error: report.error.is_some(),
                is_probing: false,
                is_updating: false,
            }
        }
    }
}

fn cli_version_tone_color(tone: CliVersionBadgeTone) -> gpui::Rgba {
    match tone {
        CliVersionBadgeTone::Success => theme::success(),
        CliVersionBadgeTone::Warning => theme::warning(),
        CliVersionBadgeTone::Info => theme::accent(),
        CliVersionBadgeTone::Error => theme::error(),
        CliVersionBadgeTone::Muted => theme::text_muted(),
    }
}

impl super::Chamber {
    pub(super) fn cli_version_card(
        &self,
        seat_id: &str,
        spec: &hadron_lattice::CliSpec,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let state = self
            .cli_version_probes
            .get(seat_id)
            .cloned()
            .unwrap_or_default();
        let summary = cli_version_badge_summary(&state);
        let badge_color = cli_version_tone_color(summary.badge_tone);
        let update_cmd_display = spec.effective_update_command_display();
        let update_available = matches!(
            &state,
            super::CliVersionProbeState::Ready(r)
                if r.status == hadron_gluon::adapter::cli_version::CliVersionStatus::UpdateAvailable
        );
        let busy = summary.is_probing || summary.is_updating;
        let can_update = update_cmd_display.is_some() && !busy;

        let seat_id_check = seat_id.to_string();
        let spec_check = spec.clone();
        let check_btn = {
            let btn = crate::app::widgets::chip_button(gpui::SharedString::from(format!(
                "cli-version-check-{seat_id}"
            )))
            .child(
                Icon::new(if summary.is_probing {
                    IconName::LoaderCircle
                } else {
                    IconName::Redo
                })
                .xsmall(),
            )
            .child(if summary.is_probing { "Checking…" } else { "Check" })
            .tooltip(|window, cx| {
                Tooltip::new("Check installed and latest CLI version").build(window, cx)
            });
            if busy {
                btn.cursor_default().opacity(0.55)
            } else {
                btn.on_click(cx.listener(move |this, _, _, cx| {
                    this.start_cli_version_probe(&seat_id_check, spec_check.clone(), cx);
                }))
            }
        };

        let seat_id_update = seat_id.to_string();
        let spec_update = spec.clone();
        let update_tooltip = update_cmd_display
            .as_ref()
            .map(|cmd| format!("Run update command: {cmd}"))
            .unwrap_or_else(|| "No automatic update command configured for this CLI".to_string());
        let update_btn = {
            let mut btn = crate::app::widgets::chip_button(gpui::SharedString::from(format!(
                "cli-version-update-{seat_id}"
            )))
            .child(
                Icon::new(if summary.is_updating {
                    IconName::LoaderCircle
                } else {
                    IconName::ArrowUp
                })
                .xsmall(),
            )
            .child(if summary.is_updating {
                "Updating…"
            } else {
                "Update CLI"
            })
            .tooltip(move |window, cx| Tooltip::new(update_tooltip.clone()).build(window, cx));
            if update_available && can_update {
                btn = btn.border_color(theme::accent()).text_color(theme::accent());
            }
            if can_update {
                btn.on_click(cx.listener(move |this, _, _, cx| {
                    this.start_cli_update(&seat_id_update, spec_update.clone(), cx);
                }))
            } else {
                btn.cursor_default().opacity(0.55)
            }
        };

        let left_info = v_flex()
            .flex_1()
            .min_w(px(180.0))
            .gap_1()
            .child(
                h_flex()
                    .items_center()
                    .gap_2()
                    .flex_wrap()
                    .child(
                        div()
                            .px_1p5()
                            .py_0p5()
                            .rounded_sm()
                            .bg(theme::bg_surface_raised())
                            .border_1()
                            .border_color(theme::hairline_border())
                            .text_xs()
                            .text_color(theme::text_secondary())
                            .child(spec.program.clone()),
                    )
                    .child(
                        div()
                            .text_sm()
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .text_color(theme::text())
                            .child(summary.installed_text),
                    )
                    .child(
                        div()
                            .px_2()
                            .py_0p5()
                            .rounded_full()
                            .bg(theme::bg_surface_raised())
                            .border_1()
                            .border_color(badge_color)
                            .text_xs()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(badge_color)
                            .child(summary.badge_text),
                    ),
            )
            .when_some(update_cmd_display, |v, cmd_disp| {
                v.child(
                    div()
                        .text_xs()
                        .text_color(theme::text_muted())
                        .truncate()
                        .child(format!("Update command: {cmd_disp}")),
                )
            })
            .when_some(summary.detail_note, |v, note| {
                v.child(
                    div()
                        .text_xs()
                        .text_color(if summary.detail_is_error {
                            theme::error()
                        } else {
                            theme::text_muted()
                        })
                        .child(note),
                )
            });

        settings_card_section(
            "CLI Binary Version",
            Some(IconName::SquareTerminal),
            h_flex()
                .w_full()
                .items_center()
                .justify_between()
                .gap_3()
                .flex_wrap()
                .child(left_info)
                .child(
                    h_flex()
                        .items_center()
                        .gap_2()
                        .flex_shrink_0()
                        .child(check_btn)
                        .child(update_btn),
                ),
        )
    }
}

#[cfg(test)]
mod overlay_tests {
    use super::*;

    fn dummy_row(id: &str, adopted: bool, enabled: bool) -> RosterRow {
        RosterRow {
            id: id.to_string(),
            display_name: None,
            state: hadron_lattice::QuarkState::Ground,
            mode: hadron_lattice::Mode::Ask,
            mode_is_override: false,
            vendor: "agy".to_string(),
            model: "gemini".to_string(),
            flavor: None,
            transport: hadron_lattice::Transport::Acp,
            effort: None,
            enabled,
            adopted,
            tokens: 0,
            unknown_turns: 0,
        }
    }

    #[test]
    fn partition_and_sort_settings_roster_splits_active_and_catalogue_alphabetically() {
        let roster = vec![
            dummy_row("cli-zeta", true, true),
            dummy_row("acp-beta", false, false),
            dummy_row("acp-alpha", true, true),
            dummy_row("http-disabled", true, false),
        ];
        let (active, catalogue) = partition_and_sort_settings_roster(&roster, |id| match id {
            "cli-zeta" => "Zeta".to_string(),
            "acp-alpha" => "Alpha".to_string(),
            "acp-beta" => "Beta".to_string(),
            "http-disabled" => "Gamma".to_string(),
            other => other.to_string(),
        });
        assert_eq!(active, vec!["acp-alpha", "cli-zeta"]);
        assert_eq!(catalogue, vec!["acp-beta", "http-disabled"]);
    }

    #[test]
    fn schedule_mutation_helpers_persist_and_propagate_write_errors() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();

        let mut reg = hadron_lattice::ScheduleRegistry::default();
        reg.upsert_job(hadron_lattice::ScheduledJob::new(
            "nightly",
            "Nightly Audit",
            "nightly-audit",
            "0 2 * * *",
        ));
        reg.save(root).unwrap();

        // Happy path: toggle, cycle policy, ensure prompt markdown, remove.
        assert_eq!(toggle_schedule_enabled(root, "nightly").unwrap(), false);
        assert!(!hadron_lattice::ScheduleRegistry::load(root)
            .unwrap()
            .get("nightly")
            .unwrap()
            .enabled);

        let before_policy = hadron_lattice::ScheduleRegistry::load(root)
            .unwrap()
            .get("nightly")
            .unwrap()
            .missed_policy;
        let next_label = cycle_schedule_missed_policy(root, "nightly").unwrap();
        assert_eq!(next_label, before_policy.next().label());

        let md_path = ensure_schedule_task_markdown(root, "nightly-audit").unwrap();
        assert!(md_path.is_file());

        let msg = remove_schedule_job(root, "nightly").unwrap();
        assert!(msg.contains("nightly"));
        assert!(hadron_lattice::ScheduleRegistry::load(root)
            .unwrap()
            .get("nightly")
            .is_none());

        // Missing ID returns Err instead of falsely reporting success.
        assert!(remove_schedule_job(root, "nightly").is_err());

        // Write failure: pass a regular file as `root` so `.hadron/schedules/` cannot be created.
        let blocked_root = tmp.path().join("not-a-dir");
        std::fs::write(&blocked_root, "blocker").unwrap();
        assert!(ensure_schedule_task_markdown(&blocked_root, "nightly-audit").is_err());

        // Corrupt schedules.json propagates load error instead of silently succeeding or overwriting.
        let corrupt_root = tmp.path().join("corrupt");
        let sched_dir = corrupt_root.join(".hadron").join("schedules");
        std::fs::create_dir_all(&sched_dir).unwrap();
        std::fs::write(sched_dir.join("schedules.json"), "{invalid json").unwrap();
        assert!(toggle_schedule_enabled(&corrupt_root, "nightly").is_err());
        assert!(cycle_schedule_missed_policy(&corrupt_root, "nightly").is_err());
        assert!(remove_schedule_job(&corrupt_root, "nightly").is_err());
        assert!(upsert_schedule_job(
            &corrupt_root,
            "daily",
            "0 9 * * *",
            "@orchestrator".to_string(),
            hadron_lattice::MissedPolicy::default(),
            "Run daily check",
        )
        .is_err());
        assert_eq!(
            std::fs::read_to_string(sched_dir.join("schedules.json")).unwrap(),
            "{invalid json"
        );
        assert!(
            !sched_dir.join("tasks").join("daily").join("TASK.md").exists(),
            "corrupt schedules.json must abort before writing TASK.md"
        );
    }

    #[test]
    fn hook_state_badge_and_indicators_map_all_states() {
        use hadron_gluon::hooks::{GitHookKind, HookInstallState, SingleHookStatus};

        let _theme_guard = crate::theme::lock_obsidian_theme();

        assert_eq!(
            hook_state_badge(HookInstallState::Installed),
            ("Installed", HookBadgeTone::Success)
        );
        assert_eq!(
            hook_state_badge(HookInstallState::InstalledNotExecutable),
            ("Not Executable", HookBadgeTone::Warning)
        );
        assert_eq!(
            hook_state_badge(HookInstallState::UnmanagedHookPresent),
            ("Unmanaged", HookBadgeTone::Warning)
        );
        assert_eq!(
            hook_state_badge(HookInstallState::Malformed),
            ("Malformed", HookBadgeTone::Error)
        );
        assert_eq!(
            hook_state_badge(HookInstallState::NotInstalled),
            ("Not Installed", HookBadgeTone::Muted)
        );

        assert_eq!(hook_badge_color(HookBadgeTone::Success), theme::success());
        assert_eq!(hook_badge_color(HookBadgeTone::Warning), theme::warning());
        assert_eq!(hook_badge_color(HookBadgeTone::Error), theme::error());
        assert_eq!(hook_badge_color(HookBadgeTone::Muted), theme::text_muted());

        assert!(hook_kind_description(GitHookKind::PreCommit).contains("--staged"));
        assert!(hook_kind_description(GitHookKind::PrePush).contains("pushed"));

        let strict_with_user = SingleHookStatus {
            hook: GitHookKind::PrePush,
            path: "/repo/.git/hooks/pre-push".to_string(),
            installed: true,
            strict: true,
            executable: true,
            has_user_hook: true,
            state: HookInstallState::Installed,
        };
        assert_eq!(
            format_hook_indicators(&strict_with_user),
            vec!["Strict", "User Hook"]
        );

        let plain_uninstalled = SingleHookStatus {
            hook: GitHookKind::PreCommit,
            path: "/repo/.git/hooks/pre-commit".to_string(),
            installed: false,
            strict: false,
            executable: false,
            has_user_hook: false,
            state: HookInstallState::NotInstalled,
        };
        assert!(format_hook_indicators(&plain_uninstalled).is_empty());
    }

    #[test]
    fn settings_header_meta_covers_all_targets_with_icon_and_subtitle() {
        let categories = [
            SettingsTarget::Appearance,
            SettingsTarget::Execution,
            SettingsTarget::Environment,
            SettingsTarget::Providers,
            SettingsTarget::Skills,
            SettingsTarget::Schedules,
            SettingsTarget::GateRules,
        ];
        for target in &categories {
            let (icon, title, subtitle) = settings_header_meta(target, "Jake");
            assert!(icon.is_some(), "category {target:?} should expose a header icon");
            assert!(!title.is_empty(), "category {target:?} needs a non-empty title");
            assert!(
                !subtitle.is_empty(),
                "category {target:?} needs a non-empty subtitle"
            );
        }

        let (human_icon, human_title, human_sub) =
            settings_header_meta(&SettingsTarget::Human, "Jake");
        assert!(human_icon.is_none());
        assert_eq!(human_title, "Editing Jake");
        assert!(!human_sub.is_empty());

        let (quark_icon, quark_title, quark_sub) =
            settings_header_meta(&SettingsTarget::Quark("cli-agy".into()), "Agy");
        assert!(quark_icon.is_none());
        assert_eq!(quark_title, "Editing Agy");
        assert!(!quark_sub.is_empty());
    }

    #[test]
    fn settings_sidebar_general_and_nav_rows_share_aligned_axis() {
        let src = include_str!("overlay.rs");

        let gen_start = src
            .find(".id(\"settings-group-general\")")
            .expect("settings-group-general exists");
        let gen_end = src[gen_start..]
            .find(".id(\"settings-general-children\")")
            .expect("settings-general-children follows settings-group-general");
        let general_block = &src[gen_start..gen_start + gen_end];
        assert!(
            general_block.contains(".border_1()")
                && general_block.contains(".px_2()")
                && general_block.contains(".w(px(3.0))")
                && general_block.contains(".size(px(24.0))"),
            "settings-group-general must match settings_nav_row horizontal geometry"
        );

        let nav_start = src
            .find("pub(super) fn settings_nav_row(")
            .expect("settings_nav_row exists");
        let nav_end = src[nav_start..]
            .find("pub(super) fn skills_settings_view(")
            .expect("skills_settings_view follows settings_nav_row");
        let nav_block = &src[nav_start..nav_start + nav_end];
        assert!(
            nav_block.contains(".border_1()")
                && nav_block.contains(".px_2()")
                && nav_block.contains(".w(px(3.0))")
                && nav_block.contains(".cursor_pointer()"),
            "settings_nav_row must match aligned geometry and cursor_pointer"
        );
    }

    #[test]
    fn cli_version_badge_summary_formats_all_states_and_statuses() {
        use hadron_gluon::adapter::cli_version::{CliVersionReport, CliVersionStatus, SemVer};

        let idle = cli_version_badge_summary(&super::super::CliVersionProbeState::Idle);
        assert_eq!(idle.installed_text, "Not checked");
        assert_eq!(idle.badge_text, "Idle");
        assert_eq!(idle.badge_tone, CliVersionBadgeTone::Muted);

        let probing = cli_version_badge_summary(&super::super::CliVersionProbeState::Probing);
        assert!(probing.is_probing);
        assert_eq!(probing.badge_text, "Checking…");

        let updating = cli_version_badge_summary(&super::super::CliVersionProbeState::Updating);
        assert!(updating.is_updating);
        assert_eq!(updating.badge_text, "Updating…");

        let err = cli_version_badge_summary(&super::super::CliVersionProbeState::Error(
            "exit code 1".to_string(),
        ));
        assert_eq!(err.badge_tone, CliVersionBadgeTone::Error);
        assert!(err.detail_is_error);
        assert_eq!(err.detail_note.as_deref(), Some("exit code 1"));

        let up_to_date = cli_version_badge_summary(&super::super::CliVersionProbeState::Ready(
            CliVersionReport {
                program: "claude".to_string(),
                installed: Some(SemVer { major: 1, minor: 2, patch: 3, prerelease: None }),
                installed_raw: Some("1.2.3".to_string()),
                latest: Some(SemVer { major: 1, minor: 2, patch: 3, prerelease: None }),
                latest_raw: Some("1.2.3".to_string()),
                status: CliVersionStatus::UpToDate,
                update_command_display: Some("claude update".to_string()),
                note: None,
                error: None,
            },
        ));
        assert_eq!(up_to_date.installed_text, "v1.2.3");
        assert_eq!(up_to_date.badge_text, "Up to date");
        assert_eq!(up_to_date.badge_tone, CliVersionBadgeTone::Success);

        let update_avail = cli_version_badge_summary(&super::super::CliVersionProbeState::Ready(
            CliVersionReport {
                program: "claude".to_string(),
                installed: Some(SemVer { major: 1, minor: 2, patch: 3, prerelease: None }),
                installed_raw: Some("1.2.3".to_string()),
                latest: Some(SemVer { major: 1, minor: 3, patch: 0, prerelease: None }),
                latest_raw: Some("1.3.0".to_string()),
                status: CliVersionStatus::UpdateAvailable,
                update_command_display: Some("claude update".to_string()),
                note: None,
                error: None,
            },
        ));
        assert_eq!(update_avail.badge_text, "v1.2.3 \u{2192} v1.3.0");
        assert_eq!(update_avail.badge_tone, CliVersionBadgeTone::Warning);

        let installed_only = cli_version_badge_summary(&super::super::CliVersionProbeState::Ready(
            CliVersionReport {
                program: "agy".to_string(),
                installed: Some(SemVer { major: 0, minor: 9, patch: 1, prerelease: None }),
                installed_raw: Some("0.9.1".to_string()),
                latest: None,
                latest_raw: None,
                status: CliVersionStatus::InstalledOnly,
                update_command_display: Some("agy update".to_string()),
                note: None,
                error: None,
            },
        ));
        assert_eq!(installed_only.badge_text, "Installed");
        assert_eq!(installed_only.badge_tone, CliVersionBadgeTone::Info);

        let not_found = cli_version_badge_summary(&super::super::CliVersionProbeState::Ready(
            CliVersionReport {
                program: "missing".to_string(),
                installed: None,
                installed_raw: None,
                latest: None,
                latest_raw: None,
                status: CliVersionStatus::NotFound,
                update_command_display: None,
                note: None,
                error: Some("failed to run 'missing'".to_string()),
            },
        ));
        assert_eq!(not_found.installed_text, "Not found");
        assert_eq!(not_found.badge_text, "Not found");
        assert_eq!(not_found.badge_tone, CliVersionBadgeTone::Error);
        assert!(not_found.detail_is_error);
    }

    #[test]
    fn settings_batch_cli_probe_helpers_and_sidebar_update_indicator() {
        use hadron_gluon::adapter::cli_version::{CliVersionReport, CliVersionStatus, SemVer};
        use hadron_lattice::{CliSpec, Flavor, QuarkId, Seat, Team, Transport};
        use std::collections::HashMap;

        let mut repo_seat =
            Seat::cli(QuarkId::new("cli-agy"), "antigravity", "gemini-4-hydrogen", Flavor::Worker);
        repo_seat.cli = Some(CliSpec::generic("agy-repo".to_string(), vec![]));

        let mut global_override =
            Seat::cli(QuarkId::new("cli-agy"), "antigravity", "gemini-4-hydrogen", Flavor::Worker);
        global_override.cli = Some(CliSpec::generic("agy-global".to_string(), vec![]));

        let global_catalogue_cli =
            Seat::cli(QuarkId::new("cli-claude"), "claude", "claude-sonnet-4-5", Flavor::Worker);

        let mut global_acp =
            Seat::cli(QuarkId::new("acp-agy"), "antigravity", "gemini", Flavor::Worker);
        global_acp.transport = Transport::Acp;

        let team = Team {
            quarks: vec![repo_seat],
            ..Default::default()
        };
        let global = Team {
            quarks: vec![global_override, global_catalogue_cli, global_acp],
            ..Default::default()
        };

        let targets = super::super::collect_cli_version_targets(&team, &global);
        let ids: Vec<&str> = targets.iter().map(|(id, _)| id.as_str()).collect();
        assert_eq!(ids, vec!["cli-agy", "cli-claude"]);
        assert_eq!(targets[0].1.program, "agy-repo", "repo override must win over global");
        assert_eq!(targets[1].1.program, "claude", "catalogue CLI seat must be included");

        let mut probes = HashMap::new();
        assert!(!super::super::cli_seat_has_update_available(&probes, "cli-agy"));
        assert_eq!(super::super::count_cli_updates_available(&probes, &targets), 0);
        assert!(!super::super::any_cli_probe_in_flight(&probes, &targets));

        probes.insert(
            "cli-agy".to_string(),
            super::super::CliVersionProbeState::Probing,
        );
        assert!(super::super::any_cli_probe_in_flight(&probes, &targets));

        probes.insert(
            "cli-claude".to_string(),
            super::super::CliVersionProbeState::Ready(CliVersionReport {
                program: "claude".to_string(),
                installed: Some(SemVer { major: 1, minor: 0, patch: 0, prerelease: None }),
                installed_raw: Some("1.0.0".to_string()),
                latest: Some(SemVer { major: 1, minor: 1, patch: 0, prerelease: None }),
                latest_raw: Some("1.1.0".to_string()),
                status: CliVersionStatus::UpdateAvailable,
                update_command_display: Some("claude update".to_string()),
                note: None,
                error: None,
            }),
        );
        assert!(super::super::cli_seat_has_update_available(&probes, "cli-claude"));
        assert!(!super::super::cli_seat_has_update_available(&probes, "cli-agy"));
        assert_eq!(super::super::count_cli_updates_available(&probes, &targets), 1);

        // Source-wiring guard: sidebar exposes batch Check All button and per-quark update dot.
        let src = include_str!("overlay.rs");
        let prod = src.split("#[cfg(test)]").next().unwrap_or(src);
        assert!(
            prod.contains("settings-check-all-cli-versions")
                && prod.contains("start_all_cli_version_probes")
                && prod.contains("settings-cli-update-dot-")
                && prod.contains("cli_seat_has_update_available"),
            "Settings sidebar must wire batch Check All CLI Versions trigger and per-quark update dot"
        );
    }
}
