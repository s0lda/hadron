use super::*;

/// Cached CLI binary version check and update status for a [`Transport::Cli`] seat.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(in crate::app) enum CliVersionProbeState {
    #[default]
    Idle,
    Probing,
    Ready(hadron_gluon::adapter::cli_version::CliVersionReport),
    Updating,
    Error(String),
}

/// Resolve the effective [`hadron_lattice::CliSpec`] for a `Transport::Cli` seat,
/// delegating to [`hadron_gluon::adapter::cli_version::effective_cli_spec_for_seat`].
pub(in crate::app) fn effective_cli_spec_for_seat(seat: &Seat) -> Option<hadron_lattice::CliSpec> {
    hadron_gluon::adapter::cli_version::effective_cli_spec_for_seat(seat)
}

/// Resolve the effective [`hadron_lattice::CliSpec`] for `seat_id`, checking the
/// repo-resolved team first and falling back to the global catalogue so un-adopted
/// catalogue CLI quarks also surface version status and updates in Settings and `/cli`.
pub(in crate::app) fn effective_cli_spec_for_id(
    team: &Team,
    global: &Team,
    seat_id: &str,
) -> Option<hadron_lattice::CliSpec> {
    let qid = QuarkId::new(seat_id);
    let resolved = resolve_team(team, global);
    resolved
        .get(&qid)
        .or_else(|| global.get(&qid))
        .and_then(effective_cli_spec_for_seat)
}

/// Collect every `Transport::Cli` seat across the repo-resolved team and global
/// catalogue with a non-empty executable, sorted deterministically by seat ID
/// (repo overrides take precedence over global catalogue definitions).
pub(in crate::app) fn collect_cli_version_targets(
    team: &Team,
    global: &Team,
) -> Vec<(String, hadron_lattice::CliSpec)> {
    let mut by_id = std::collections::BTreeMap::new();
    let resolved = resolve_team(team, global);
    for seat in &resolved.quarks {
        if let Some(spec) = effective_cli_spec_for_seat(seat) {
            by_id.insert(seat.id.as_str().to_string(), spec);
        }
    }
    for seat in &global.quarks {
        if !by_id.contains_key(seat.id.as_str()) {
            if let Some(spec) = effective_cli_spec_for_seat(seat) {
                by_id.insert(seat.id.as_str().to_string(), spec);
            }
        }
    }
    by_id.into_iter().collect()
}

/// True when `seat_id`'s cached CLI version probe reports `CliVersionStatus::UpdateAvailable`.
pub(in crate::app) fn cli_seat_has_update_available(
    probes: &std::collections::HashMap<String, CliVersionProbeState>,
    seat_id: &str,
) -> bool {
    matches!(
        probes.get(seat_id),
        Some(CliVersionProbeState::Ready(report))
            if report.status == hadron_gluon::adapter::cli_version::CliVersionStatus::UpdateAvailable
    )
}

/// Count how many CLI seats in `targets` currently have `UpdateAvailable` cached.
pub(in crate::app) fn count_cli_updates_available(
    probes: &std::collections::HashMap<String, CliVersionProbeState>,
    targets: &[(String, hadron_lattice::CliSpec)],
) -> usize {
    targets
        .iter()
        .filter(|(id, _)| cli_seat_has_update_available(probes, id))
        .count()
}

/// True when any CLI seat in `targets` currently has a version probe or update in flight.
pub(in crate::app) fn any_cli_probe_in_flight(
    probes: &std::collections::HashMap<String, CliVersionProbeState>,
    targets: &[(String, hadron_lattice::CliSpec)],
) -> bool {
    targets.iter().any(|(id, _)| {
        matches!(
            probes.get(id),
            Some(CliVersionProbeState::Probing | CliVersionProbeState::Updating)
        )
    })
}

/// Whether opening Settings for `seat_id` should automatically trigger a CLI version probe.
/// Skips when a probe/update is already in flight or when a `Ready` report for the same
/// executable is already cached.
pub(in crate::app) fn should_auto_probe_cli_version(
    probes: &std::collections::HashMap<String, CliVersionProbeState>,
    seat_id: &str,
    program: &str,
) -> bool {
    match probes.get(seat_id) {
        None | Some(CliVersionProbeState::Idle) | Some(CliVersionProbeState::Error(_)) => true,
        Some(CliVersionProbeState::Probing) | Some(CliVersionProbeState::Updating) => false,
        Some(CliVersionProbeState::Ready(report)) => report.program != program,
    }
}

/// Transition `seat_id` into `Probing` if no probe or update is already in flight.
pub(in crate::app) fn begin_cli_version_probe(
    probes: &mut std::collections::HashMap<String, CliVersionProbeState>,
    seat_id: &str,
) -> bool {
    if matches!(
        probes.get(seat_id),
        Some(CliVersionProbeState::Probing | CliVersionProbeState::Updating)
    ) {
        return false;
    }
    probes.insert(seat_id.to_string(), CliVersionProbeState::Probing);
    true
}

/// Store a completed `CliVersionReport` for `seat_id`.
pub(in crate::app) fn finish_cli_version_probe(
    probes: &mut std::collections::HashMap<String, CliVersionProbeState>,
    seat_id: &str,
    report: hadron_gluon::adapter::cli_version::CliVersionReport,
) {
    probes.insert(seat_id.to_string(), CliVersionProbeState::Ready(report));
}

/// Transition every idle/ready/errored CLI seat in `targets` into `Probing` and
/// return the `(seat_id, spec)` pairs to probe in deterministic batch order.
pub(in crate::app) fn begin_batch_cli_version_probes(
    probes: &mut std::collections::HashMap<String, CliVersionProbeState>,
    targets: Vec<(String, hadron_lattice::CliSpec)>,
) -> Vec<(String, hadron_lattice::CliSpec)> {
    let mut pending = Vec::new();
    for (seat_id, spec) in targets {
        if begin_cli_version_probe(probes, &seat_id) {
            pending.push((seat_id, spec));
        }
    }
    pending
}

/// Transition `seat_id` into `Updating` if no probe or update is already in flight.
pub(in crate::app) fn begin_cli_update(
    probes: &mut std::collections::HashMap<String, CliVersionProbeState>,
    seat_id: &str,
) -> bool {
    if matches!(
        probes.get(seat_id),
        Some(CliVersionProbeState::Probing | CliVersionProbeState::Updating)
    ) {
        return false;
    }
    probes.insert(seat_id.to_string(), CliVersionProbeState::Updating);
    true
}

/// Apply the result of a user-triggered CLI update for `seat_id`.
pub(in crate::app) fn finish_cli_update(
    probes: &mut std::collections::HashMap<String, CliVersionProbeState>,
    seat_id: &str,
    result: &hadron_gluon::adapter::cli_version::CliUpdateResult,
) {
    let next = if result.ok {
        CliVersionProbeState::Ready(result.report_after.clone())
    } else {
        CliVersionProbeState::Error(result.summary.clone())
    };
    probes.insert(seat_id.to_string(), next);
}

impl super::Chamber {
    /// Whether the settings target `id` resolves to an ACP seat or a probing CLI seat —
    /// the seats whose Model field is a live dropdown rather than a free-text box.
    pub(super) fn is_acp_quark(&self, id: &str) -> bool {
        let seat = resolve_team(&self.team, &self.global)
            .get(&QuarkId::new(id))
            .cloned();
        let Some(seat) = seat else { return false };
        if seat.transport == hadron_lattice::Transport::Acp {
            return true;
        }
        effective_cli_spec_for_seat(&seat).is_some_and(|spec| spec.model_probe.is_some())
    }

    /// Re-probe the ACP agent or CLI binary backing `id` for every config selector it offers,
    /// parking the result in `acp_model_probe` for the Settings dropdowns.
    pub(in crate::app) fn start_acp_model_probe(&mut self, id: &str, cx: &mut Context<Self>) {
        self.acp_probe_seq = self.acp_probe_seq.wrapping_add(1);
        let seq = self.acp_probe_seq;
        let seat_opt = resolve_team(&self.team, &self.global)
            .get(&QuarkId::new(id))
            .cloned();
        let Some(seat) = seat_opt else {
            self.acp_model_probe = None;
            return;
        };

        let id_str = id.to_string();
        if seat.transport == hadron_lattice::Transport::Acp {
            let target = hadron_gluon::adapter::registry::AcpTarget::for_seat_with_env(&seat, self.secret_store.as_ref());
            let Some(target) = target else {
                self.acp_model_probe = None;
                return;
            };
            let work_dir = hadron_lattice::repo_root_of(&self.path).to_path_buf();
            let seat_model = (!seat.model.trim().is_empty()).then(|| seat.model.clone());
            self.acp_model_probe = Some(AcpModelProbe { id: id_str.clone(), seq, state: AcpModelState::Probing });
            cx.spawn(move |this: gpui::WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                let mut cx = cx.clone();
                async move {
                    let result = cx
                        .background_spawn(async move {
                            hadron_gluon::adapter::acp::probe_selectors_for_seat(
                                &target,
                                Some(&work_dir),
                                seat_model.as_deref(),
                            )
                        })
                        .await;
                    this.update(&mut cx, |this, cx| {
                        if !matches!(&this.acp_model_probe, Some(p) if p.id == id_str && p.seq == seq) {
                            return;
                        }
                        let state = match result {
                            Ok(sel) if sel.model.is_none() && sel.effort.is_none() => {
                                AcpModelState::Unavailable("this agent offers no model picker".into())
                            }
                            Ok(sel) => AcpModelState::Ready { selectors: sel },
                            Err(e) => AcpModelState::Unavailable(format!("couldn't detect models: {e}")),
                        };
                        this.acp_model_probe = Some(AcpModelProbe { id: id_str, seq, state });
                        cx.notify();
                    })
                    .ok();
                }
            })
            .detach();
        } else if seat.transport == hadron_lattice::Transport::Cli {
            if let Some(cli_spec) = effective_cli_spec_for_seat(&seat).filter(|s| s.model_probe.is_some()) {
                self.acp_model_probe = Some(AcpModelProbe { id: id_str.clone(), seq, state: AcpModelState::Probing });
                cx.spawn(move |this: gpui::WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                    let mut cx = cx.clone();
                    async move {
                        let result = cx
                            .background_spawn(async move {
                                hadron_gluon::adapter::cli::probe_cli_models(&cli_spec)
                            })
                            .await;
                        this.update(&mut cx, |this, cx| {
                            if !matches!(&this.acp_model_probe, Some(p) if p.id == id_str && p.seq == seq) {
                                return;
                            }
                            let state = match result {
                                Ok(selector) => AcpModelState::Ready {
                                    selectors: hadron_gluon::adapter::acp::AcpSelectors {
                                        model: Some(selector),
                                        ..Default::default()
                                    },
                                },
                                Err(e) => AcpModelState::Unavailable(format!("couldn't detect models: {e}")),
                            };
                            this.acp_model_probe = Some(AcpModelProbe { id: id_str, seq, state });
                            cx.notify();
                        })
                        .ok();
                    }
                })
                .detach();
            } else {
                self.acp_model_probe = None;
            }
        } else {
            self.acp_model_probe = None;
        }
    }

    /// Provision the `agy` ACP bridge's venv for `id`, off the UI thread — a no-op
    /// 1c in `.hadron/docs/plans/2026-07-28-shippable-bridge-and-self-update.md`.
    /// Mirrors [`Self::start_acp_model_probe`]'s shape: a probe that resolves after the
    /// human has moved to another quark is dropped rather than mis-applied.
    pub(super) fn start_agy_bridge_provision(&mut self, id: &str, cx: &mut Context<Self>) {
        let is_agy_acp = resolve_team(&self.team, &self.global)
            .get(&QuarkId::new(id))
            .map(|s| s.transport == hadron_lattice::Transport::Acp && s.vendor == "agy")
            .unwrap_or(false);
        if !is_agy_acp {
            self.agy_bridge_probe = None;
            return;
        }
        let id = id.to_string();
        self.agy_bridge_probe = None;
        cx.spawn(|this: gpui::WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
            let mut cx = cx.clone();
            async move {
                // Run disk materialisation and health check off the UI thread first.
                let preflight = cx
                    .background_spawn(async move {
                        hadron_gluon::adapter::bridge::materialize_script()
                            .map(|_| hadron_gluon::adapter::bridge::check_bridge_health())
                    })
                    .await;
                let (is_upgrade, initial_state) = match preflight {
                    Ok(hadron_gluon::adapter::bridge::BridgeHealth::UpToDate { .. }) => {
                        let _ = this.update(&mut cx, |this, cx| {
                            if this.agy_bridge_probe.as_ref().is_some_and(|p| p.id == id) {
                                this.agy_bridge_probe = None;
                                cx.notify();
                            }
                        });
                        return;
                    }
                    Ok(hadron_gluon::adapter::bridge::BridgeHealth::Unprovisioned) => {
                        (false, AgyBridgeState::Provisioning)
                    }
                    Ok(hadron_gluon::adapter::bridge::BridgeHealth::Outdated { .. }) => {
                        (true, AgyBridgeState::Updating)
                    }
                    Err(e) => {
                        let _ = this.update(&mut cx, |this, cx| {
                            this.agy_bridge_probe = Some(AgyBridgeProbe {
                                id,
                                state: AgyBridgeState::Failed(e.to_string()),
                            });
                            cx.notify();
                        });
                        return;
                    }
                };
                let _ = this.update(&mut cx, |this, cx| {
                    this.agy_bridge_probe =
                        Some(AgyBridgeProbe { id: id.clone(), state: initial_state });
                    cx.notify();
                });
                let result = cx
                    .background_spawn(async move {
                        hadron_gluon::adapter::bridge::materialize_script()?;
                        if is_upgrade {
                            hadron_gluon::adapter::bridge::upgrade_venv().map(|_| ())
                        } else {
                            hadron_gluon::adapter::bridge::provision_venv().map(|_| ())
                        }
                    })
                    .await;
                this.update(&mut cx, |this, cx| {
                    if !matches!(&this.agy_bridge_probe, Some(p) if p.id == id) {
                        return;
                    }
                    let state = match result {
                        Ok(_) => AgyBridgeState::Ready,
                        Err(e) => AgyBridgeState::Failed(e.to_string()),
                    };
                    this.agy_bridge_probe = Some(AgyBridgeProbe { id, state });
                    cx.notify();
                })
                .ok();
            }
        })
        .detach();
    }

    /// Render a probe error note with an adjacent native `Clipboard` button
    /// (preserving WSL host clipboard sync + toast feedback).
    pub(super) fn probe_error_copy_row(
        row_id: &'static str,
        copy_id: &'static str,
        msg: String,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let chamber = cx.entity();
        h_flex()
            .id(row_id)
            .w_full()
            .min_w_0()
            .items_start()
            .gap_1p5()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_xs()
                    .text_color(theme::text_muted())
                    .child(msg.clone()),
            )
            .child(
                gpui_component::clipboard::Clipboard::new(copy_id)
                    .tooltip("Copy error to clipboard")
                    .value(msg)
                    .on_copied(move |copied, _window, cx| {
                        crate::sys::copy_to_system_clipboard(copied.as_ref());
                        let _ = chamber.update(cx, |this, cx| {
                            this.show_toast(
                                ToastKind::Success,
                                "Copied error to clipboard",
                                Some(2),
                                cx,
                            );
                        });
                    }),
            )
            .into_any_element()
    }

    /// A small status note for an in-progress/failed `agy` bridge venv provisioning —
    /// `None` when there is nothing worth saying (no probe open, or it already
    /// succeeded — a working bridge needs no announcement).
    pub(super) fn agy_bridge_status_row(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let probe = self.agy_bridge_probe.as_ref()?;
        let (msg, is_error) = match &probe.state {
            AgyBridgeState::Provisioning => {
                ("Setting up the Antigravity bridge (python venv)…".to_string(), false)
            }
            AgyBridgeState::Updating => {
                ("Updating Antigravity bridge dependencies…".to_string(), false)
            }
            AgyBridgeState::Ready => return None,
            AgyBridgeState::Failed(reason) => (format!("Bridge setup failed: {reason}"), true),
        };
        Some(if is_error {
            Self::probe_error_copy_row("agy-bridge-note", "agy-bridge-note-copy", msg, cx)
        } else {
            div()
                .text_xs()
                .text_color(theme::text_muted())
                .child(msg)
                .into_any_element()
        })
    }

    /// The status note shared by every probed selector row (model, effort, …) — they
    /// all come from the one boot in `start_acp_model_probe`, so "detecting" and "the
    /// probe failed" mean the same thing regardless of which field is being rendered.
    fn probe_note(&self) -> Option<(String, bool)> {
        match self.acp_model_probe.as_ref().map(|p| &p.state) {
            Some(AcpModelState::Probing) => Some(("Detecting…".into(), false)),
            Some(AcpModelState::Unavailable(msg)) => Some((msg.clone(), true)),
            _ => None,
        }
    }


    /// The ACP Model **select**: the agent's offered models in the shared searchable
    /// dropdown list component, with an "Inherit" row (blank → catalogue default).
    pub(super) fn acp_model_select(&mut self, window: &mut Window, cx: &mut Context<Self>) -> gpui::AnyElement {
        let target_key = self.settings_target.key().to_string();
        let vendor = self
            .view
            .roster
            .iter()
            .find(|r| r.id == target_key)
            .map(|r| r.vendor.clone())
            .unwrap_or_default();
        let models = self.models_for_quark(&target_key, &vendor);
        let selected = self.settings_model.read(cx).value().trim().to_string();
        let key = (selected.clone(), models.clone());
        if self.acp_model_select_key.as_ref() != Some(&key) {
            self.acp_model_select_key = Some(key);
            let delegate = create_model_delegate("Inherit", &models, Some(&selected));
            self.acp_model_select_state.update(cx, |s, cx| {
                s.set_items(delegate, window, cx);
                if !selected.is_empty() {
                    s.set_selected_value(&selected.into(), window, cx);
                } else {
                    s.set_selected_value(&"".into(), window, cx);
                }
            });
        }

        let mut col = v_flex().gap_1p5().child(
            Select::new(&self.acp_model_select_state)
                .w_full()
                .min_w(px(280.0))
                .placeholder("Select model...")
                .search_placeholder("Search models..."),
        );
        if let Some((msg, is_error)) = self.probe_note() {
            let note_el = if is_error {
                Self::probe_error_copy_row("acp-model-note", "acp-model-note-copy", msg, cx)
            } else {
                div()
                    .text_xs()
                    .text_color(theme::text_muted())
                    .child(msg)
                    .into_any_element()
            };
            col = col.child(note_el);
        }
        col.into_any_element()
    }

    /// The ACP Effort dropdown component — over the agent's advertised `ThoughtLevel` options.
    pub(super) fn acp_effort_select(&mut self, window: &mut Window, cx: &mut Context<Self>) -> gpui::AnyElement {
        let target_key = self.settings_target.key().to_string();
        let available = self.efforts_for_quark(&target_key);
        let current_value = self.settings_effort.read(cx).value().trim().to_string();
        let key = (current_value.clone(), available.clone());
        if self.effort_select_key.as_ref() != Some(&key) {
            self.effort_select_key = Some(key);
            let delegate = create_model_delegate("Inherit", &available, Some(&current_value));
            self.effort_select_state.update(cx, |s, cx| {
                s.set_items(delegate, window, cx);
                if !current_value.is_empty() {
                    s.set_selected_value(&current_value.into(), window, cx);
                } else {
                    s.set_selected_value(&"".into(), window, cx);
                }
            });
        }

        Select::new(&self.effort_select_state)
            .placeholder("Select reasoning effort...")
            .into_any_element()
    }

    /// General Reasoning Effort dropdown for non-ACP quarks.
    pub(super) fn general_effort_select(&mut self, window: &mut Window, cx: &mut Context<Self>) -> gpui::AnyElement {
        let target_key = self.settings_target.key().to_string();
        let available = self.efforts_for_quark(&target_key);
        let current_value = self.settings_effort.read(cx).value().trim().to_string();
        let key = (current_value.clone(), available.clone());
        if self.effort_select_key.as_ref() != Some(&key) {
            self.effort_select_key = Some(key);
            let delegate = create_model_delegate("Inherit", &available, Some(&current_value));
            self.effort_select_state.update(cx, |s, cx| {
                s.set_items(delegate, window, cx);
                if !current_value.is_empty() {
                    s.set_selected_value(&current_value.into(), window, cx);
                } else {
                    s.set_selected_value(&"".into(), window, cx);
                }
            });
        }

        Select::new(&self.effort_select_state)
            .placeholder("Select reasoning effort...")
            .into_any_element()
    }

    /// Automatically probe CLI binary version when selecting a `Transport::Cli` quark in
    /// Settings, skipping if already cached for the same executable or in flight.
    pub(super) fn maybe_start_cli_version_probe(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(spec) = effective_cli_spec_for_id(&self.team, &self.global, id) else {
            return;
        };
        if !should_auto_probe_cli_version(&self.cli_version_probes, id, &spec.program) {
            return;
        }
        self.start_cli_version_probe(id, spec, cx);
    }

    /// Probe a CLI quark's installed and latest versions strictly off the UI thread.
    pub(in crate::app) fn start_cli_version_probe(
        &mut self,
        seat_id: &str,
        spec: hadron_lattice::CliSpec,
        cx: &mut Context<Self>,
    ) {
        if !begin_cli_version_probe(&mut self.cli_version_probes, seat_id) {
            return;
        }
        let seat_id_owned = seat_id.to_string();
        let work_dir = hadron_lattice::repo_root_of(&self.path).to_path_buf();
        cx.notify();
        cx.spawn(move |this: gpui::WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
            let mut cx = cx.clone();
            async move {
                let report = cx
                    .background_spawn(async move {
                        hadron_gluon::adapter::cli_version::probe_cli_version(&spec, &work_dir)
                    })
                    .await;
                this.update(&mut cx, |this, cx| {
                    finish_cli_version_probe(&mut this.cli_version_probes, &seat_id_owned, report);
                    cx.notify();
                })
                .ok();
            }
        })
        .detach();
    }

    /// Probe all configured CLI quarks (repo-adopted and catalogue) in a single bounded
    /// off-thread batch (`probe_cli_versions_concurrent`), notifying once on start and
    /// once on completion. Skips seats already probing/updating and returns the count started.
    pub(in crate::app) fn start_all_cli_version_probes(&mut self, cx: &mut Context<Self>) -> usize {
        let targets = collect_cli_version_targets(&self.team, &self.global);
        let pending = begin_batch_cli_version_probes(&mut self.cli_version_probes, targets);
        let started = pending.len();
        if started == 0 {
            return 0;
        }
        let (seat_ids, specs): (Vec<String>, Vec<hadron_lattice::CliSpec>) =
            pending.into_iter().unzip();
        let work_dir = hadron_lattice::repo_root_of(&self.path).to_path_buf();
        cx.notify();
        cx.spawn(move |this: gpui::WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
            let mut cx = cx.clone();
            async move {
                let reports = cx
                    .background_spawn(async move {
                        hadron_gluon::adapter::cli_version::probe_cli_versions_concurrent(
                            &specs,
                            &work_dir,
                        )
                    })
                    .await;
                this.update(&mut cx, |this, cx| {
                    for (seat_id, report) in seat_ids.into_iter().zip(reports) {
                        finish_cli_version_probe(&mut this.cli_version_probes, &seat_id, report);
                    }
                    cx.notify();
                })
                .ok();
            }
        })
        .detach();
        started
    }

    /// Run a user-triggered CLI binary update strictly off the UI thread, update the cached
    /// version report, surface a toast, and re-probe CLI models on success.
    pub(in crate::app) fn start_cli_update(
        &mut self,
        seat_id: &str,
        spec: hadron_lattice::CliSpec,
        cx: &mut Context<Self>,
    ) {
        if !begin_cli_update(&mut self.cli_version_probes, seat_id) {
            return;
        }
        let seat_id_owned = seat_id.to_string();
        let work_dir = hadron_lattice::repo_root_of(&self.path).to_path_buf();
        cx.notify();
        cx.spawn(move |this: gpui::WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
            let mut cx = cx.clone();
            async move {
                let result = cx
                    .background_spawn(async move {
                        hadron_gluon::adapter::cli_version::run_cli_update(&spec, &work_dir)
                    })
                    .await;
                this.update(&mut cx, |this, cx| {
                    finish_cli_update(&mut this.cli_version_probes, &seat_id_owned, &result);
                    if result.ok {
                        this.show_toast(
                            ToastKind::Success,
                            result.summary.clone(),
                            Some(4),
                            cx,
                        );
                        if matches!(&this.settings_target, SettingsTarget::Quark(id) if id == &seat_id_owned)
                            || this.info_panel.as_deref() == Some(seat_id_owned.as_str())
                        {
                            this.start_acp_model_probe(&seat_id_owned, cx);
                        }
                    } else {
                        this.show_toast(
                            ToastKind::Error,
                            result.summary.clone(),
                            Some(6),
                            cx,
                        );
                    }
                    cx.notify();
                })
                .ok();
            }
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    #[test]
    fn batch_cli_version_probes_skips_inflight_and_uses_concurrent_ssot() {
        let mut probes = HashMap::new();
        probes.insert("cli-busy".to_string(), CliVersionProbeState::Updating);
        let targets = vec![
            (
                "cli-agy".to_string(),
                hadron_lattice::CliSpec::generic("agy".into(), vec![]),
            ),
            (
                "cli-busy".to_string(),
                hadron_lattice::CliSpec::generic("claude".into(), vec![]),
            ),
            (
                "cli-codex".to_string(),
                hadron_lattice::CliSpec::generic("codex".into(), vec![]),
            ),
        ];

        let pending = begin_batch_cli_version_probes(&mut probes, targets);
        let pending_ids: Vec<&str> = pending.iter().map(|(id, _)| id.as_str()).collect();
        assert_eq!(pending_ids, vec!["cli-agy", "cli-codex"]);
        assert_eq!(probes.get("cli-agy"), Some(&CliVersionProbeState::Probing));
        assert_eq!(probes.get("cli-busy"), Some(&CliVersionProbeState::Updating));
        assert_eq!(probes.get("cli-codex"), Some(&CliVersionProbeState::Probing));

        // Source-wiring guard: acp_probe delegates effective_cli_spec_for_seat and batch probes to cli_version SSOT.
        let src = include_str!("acp_probe.rs");
        let prod = src.split("\n#[cfg(test)]").next().unwrap_or(src);
        assert!(prod.contains("hadron_gluon::adapter::cli_version::effective_cli_spec_for_seat("));
        assert!(prod.contains("hadron_gluon::adapter::cli_version::probe_cli_versions_concurrent("));
    }
}
