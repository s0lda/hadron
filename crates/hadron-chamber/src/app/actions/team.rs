//! Team configuration persistence (`TeamSaveCoordinator`) and roster/seat
//! mutation handlers for the Chamber.

use super::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum TeamSaveLane {
    Repo,
    Global,
}

/// Two-lane (`repo` / `global`) generation-serialized coordinator for `team.json`
/// persistence so UI-thread mutations project optimistically while background disk
/// writes never interleave or allow older snapshots to overwrite newer ones.
pub(super) struct TeamSaveCoordinator {
    repo: SaveLane,
    global: SaveLane,
}

impl TeamSaveCoordinator {
    pub(super) const fn new() -> Self {
        Self {
            repo: SaveLane::new(),
            global: SaveLane::new(),
        }
    }

    fn lane(&self, lane: TeamSaveLane) -> &SaveLane {
        match lane {
            TeamSaveLane::Repo => &self.repo,
            TeamSaveLane::Global => &self.global,
        }
    }

    pub(super) fn next_generation(&self, lane: TeamSaveLane) -> u64 {
        self.lane(lane).next_generation()
    }

    pub(super) fn save_if_latest<F>(
        &self,
        lane: TeamSaveLane,
        generation: u64,
        write_fn: F,
    ) -> std::io::Result<bool>
    where
        F: FnOnce() -> std::io::Result<()>,
    {
        self.lane(lane).save_if_latest(generation, write_fn)
    }
}

static TEAM_SAVE_COORDINATOR: TeamSaveCoordinator = TeamSaveCoordinator::new();

/// Convert a resolved [`Team`] into [`hadron_lattice::QuarkCard`]s for offline evaluation.
pub(in crate::app) fn roster_cards_from_team(team: &Team) -> Vec<hadron_lattice::QuarkCard> {
    team.quarks
        .iter()
        .map(|s| hadron_lattice::QuarkCard {
            id: s.id.clone(),
            display_name: s.display_name.clone(),
            motto: s.motto.clone(),
            flavor: s.flavor.clone(),
            energy: hadron_lattice::EnergyState::Available,
            provider: s.vendor.clone(),
            model: s.model.clone(),
            commands: s.commands.clone(),
            energy_limit: s.energy_limit,
            deny_skills: s.deny_skills.clone(),
            has_forge_tools: false,
        })
        .collect()
}

/// Check whether `program` exists as an executable on `PATH` (delegates to SSOT in `headless_runner`).
pub(in crate::app) fn which_binary_exists(program: &str) -> bool {
    crate::headless_runner::which_binary_exists(program)
}

/// Pure, testable builder for zero-config NUX Quark discovery (delegates to SSOT in `headless_runner`).
pub(in crate::app) fn build_onboarding_seats(
    has_binary: &dyn Fn(&str) -> bool,
    env_vars: &[(String, String)],
    existing_has_orchestrator: bool,
) -> Vec<hadron_lattice::Seat> {
    crate::headless_runner::discover_default_seats(has_binary, env_vars, existing_has_orchestrator)
}

pub(in crate::app) fn apply_orchestrator_exclusivity(
    team: &mut hadron_lattice::Team,
    global: &hadron_lattice::Team,
    target_qid: &QuarkId,
) {
    for seat in &mut team.quarks {
        if seat.id != *target_qid {
            seat.flavor = hadron_lattice::Flavor::Worker;
        }
    }
    for ov in &mut team.roster {
        if ov.id != *target_qid {
            let base_is_orchestrator = global.get(&ov.id).map(|s| s.flavor == hadron_lattice::Flavor::Orchestrator).unwrap_or(false);
            if ov.flavor == Some(hadron_lattice::Flavor::Orchestrator) || (ov.flavor.is_none() && base_is_orchestrator) {
                ov.flavor = Some(hadron_lattice::Flavor::Worker);
            }
        }
    }
}

/// Flip an adopted quark's `enabled` state, or adopt-and-enable an unadopted catalogue
/// quark into `team` (promoting it to `Orchestrator` if the resolved team has none yet).
/// Returns the new `enabled` state (`Some(true | false)`), or `None` if `qid` is unknown
/// in both `team` and `global`.
pub(in crate::app) fn toggle_or_adopt_quark_in_team(
    team: &mut hadron_lattice::Team,
    global: &hadron_lattice::Team,
    qid: &QuarkId,
) -> Option<bool> {
    let resolved = resolve_team(team, global);
    if let Some(current) = resolved.get(qid).map(|s| s.enabled) {
        let want = !current;
        if let Some(seat) = team.quarks.iter_mut().find(|s| s.id == *qid) {
            seat.enabled = want;
        } else if let Some(ov) = team.roster.iter_mut().find(|o| o.id == *qid) {
            ov.enabled = Some(want);
        } else {
            team.roster.push(SeatOverride {
                enabled: Some(want),
                ..SeatOverride::role(qid.clone())
            });
        }
        return Some(want);
    }

    if global.get(qid).is_none() {
        return None;
    }

    let has_orchestrator = resolved
        .quarks
        .iter()
        .any(|s| s.flavor == hadron_lattice::Flavor::Orchestrator);
    let flavor_override = if !has_orchestrator {
        Some(hadron_lattice::Flavor::Orchestrator)
    } else if global
        .get(qid)
        .is_some_and(|s| s.flavor == hadron_lattice::Flavor::Orchestrator)
    {
        Some(hadron_lattice::Flavor::Worker)
    } else {
        None
    };
    if let Some(ov) = team.roster.iter_mut().find(|o| o.id == *qid) {
        ov.enabled = Some(true);
        if ov.flavor.is_none() {
            ov.flavor = flavor_override;
        }
    } else {
        team.roster.push(SeatOverride {
            enabled: Some(true),
            flavor: flavor_override,
            ..SeatOverride::role(qid.clone())
        });
    }
    Some(true)
}

/// Collect deduplicated `secret_env` var names for `qid` across `global` and `team`
/// BEFORE `remove_quark_from_teams` erases the seat from both teams.
pub(in crate::app) fn collect_seat_secret_env(
    team: &hadron_lattice::Team,
    global: &hadron_lattice::Team,
    qid: &QuarkId,
) -> Vec<String> {
    let mut vars = Vec::new();
    for seat in [global.get(qid), team.get(qid)].into_iter().flatten() {
        for var in &seat.secret_env {
            if !vars.iter().any(|existing| existing == var) {
                vars.push(var.clone());
            }
        }
    }
    vars
}

/// Delete every stored secret listed in `vars` for `qid`, returning human-readable
/// failure descriptions instead of silently discarding backend errors.
pub(in crate::app) fn delete_seat_secrets(
    store: &dyn hadron_lattice::secrets::SecretStore,
    qid: &QuarkId,
    vars: &[String],
) -> Vec<String> {
    let mut failures = Vec::new();
    for var in vars {
        if let Err(e) = store.delete(qid, var) {
            failures.push(format!("{var}: {e}"));
        }
    }
    failures
}

/// Purge a quark from both the repo team and the global catalogue.
///
/// Removes any legacy full seat in `team.quarks`, any override in `team.roster`,
/// and any definition in `global.quarks` (and `global.roster`).
/// If the removed quark was an Orchestrator, automatically promotes the first
/// remaining seated quark to Orchestrator to maintain swarm leadership invariants.
pub(in crate::app) fn remove_quark_from_teams(
    team: &mut hadron_lattice::Team,
    global: &mut hadron_lattice::Team,
    qid: &QuarkId,
) {
    team.quarks.retain(|s| &s.id != qid);
    team.roster.retain(|o| &o.id != qid);
    global.quarks.retain(|s| &s.id != qid);
    global.roster.retain(|o| &o.id != qid);

    // If no orchestrators remain in the resolved team, designate the first remaining seated quark.
    let resolved = resolve_team(team, global);
    if !resolved.quarks.is_empty()
        && !resolved
            .quarks
            .iter()
            .any(|s| s.flavor == hadron_lattice::Flavor::Orchestrator)
    {
        let first_id = resolved.quarks[0].id.clone();
        if let Some(s) = team.quarks.iter_mut().find(|s| s.id == first_id) {
            s.flavor = hadron_lattice::Flavor::Orchestrator;
        } else if let Some(ov) = team.roster.iter_mut().find(|o| o.id == first_id) {
            ov.flavor = Some(hadron_lattice::Flavor::Orchestrator);
        } else if let Some(g) = global.quarks.iter_mut().find(|s| s.id == first_id) {
            g.flavor = hadron_lattice::Flavor::Orchestrator;
        } else {
            team.roster.push(hadron_lattice::SeatOverride {
                flavor: Some(hadron_lattice::Flavor::Orchestrator),
                ..hadron_lattice::SeatOverride::role(first_id)
            });
        }
    }
}

impl Chamber {
    /// The repo `.hadron/team.json` path (the file the chamber edits), whether or not
    /// it exists yet.
    pub(in crate::app) fn repo_team_path(&self) -> PathBuf {
        let repo_root = crate::vcs::repo_root_of(&self.path).to_path_buf();
        hadron_lattice::repo_team_for_field(&self.path)
            .unwrap_or_else(|| repo_root.join(".hadron").join("team.json"))
    }

    fn reproject_team(&mut self, cx: &mut Context<Self>) {
        self.providers = configured_providers(&resolve_team(&self.team, &self.global));
        let events = self.events.clone();
        self.sync_view(&events);
        cx.notify();
    }

    fn spawn_team_saves_ordered(
        &self,
        writes: impl IntoIterator<Item = (TeamSaveLane, PathBuf, hadron_lattice::Team, &'static str)>,
        cx: &mut Context<Self>,
    ) {
        let jobs: Vec<_> = writes
            .into_iter()
            .map(|(lane, path, team, label)| {
                let generation = TEAM_SAVE_COORDINATOR.next_generation(lane);
                (lane, generation, path, team, label)
            })
            .collect();
        if jobs.is_empty() {
            return;
        }
        cx.spawn(async move |this, cx| {
            let errors = cx
                .background_executor()
                .spawn(async move {
                    let mut errs = Vec::new();
                    for (lane, generation, path, team, label) in jobs {
                        if let Err(e) = TEAM_SAVE_COORDINATOR.save_if_latest(lane, generation, || {
                            hadron_lattice::save_team(&path, &team)
                        }) {
                            errs.push(format!("Failed to save {label}: {e}"));
                        }
                    }
                    errs
                })
                .await;
            if !errors.is_empty() {
                let combined = errors.join("; ");
                eprintln!("chamber: {combined}");
                let _ = this.update(cx, |chamber, cx| {
                    chamber.show_toast(ToastKind::Error, combined, Some(6), cx);
                });
            }
        })
        .detach();
    }

    /// Persist `self.team` to the repo file and re-project. The one write path for
    /// every repo-team mutation, so save+reproject never drift.
    pub(in crate::app) fn save_repo_team(&mut self, cx: &mut Context<Self>) {
        let path = self.repo_team_path();
        self.spawn_team_saves_ordered(
            [(TeamSaveLane::Repo, path, self.team.clone(), "team.json")],
            cx,
        );
        self.reproject_team(cx);
    }

    /// Persist the **global catalogue** (`~/.hadron/team.json`). The catalogue holds the
    /// shared defaults that are the same in every repo — a quark's model default and its
    /// display name (a quark is the same quark everywhere, so its name is not a per-repo
    /// thing). Mirrors [`Self::save_repo_team`] but writes the catalogue file.
    pub(in crate::app) fn save_global_team(&mut self, cx: &mut Context<Self>) {
        let Some(path) = hadron_lattice::team_config_path() else {
            let msg = "No global catalogue path — cannot save shared defaults".to_string();
            eprintln!("chamber: {msg}");
            self.show_toast(ToastKind::Error, msg, Some(5), cx);
            return;
        };
        self.spawn_team_saves_ordered(
            [(
                TeamSaveLane::Global,
                path,
                self.global.clone(),
                "global catalogue",
            )],
            cx,
        );
        self.reproject_team(cx);
    }

    /// Toggle a quark's participation. A legacy full seat flips its own `enabled`; a
    /// catalogue-adopted quark records the flip as a per-repo override (created if it
    /// does not exist yet). When the quark is not yet adopted in this repo, toggling it
    /// ("Enable" in the Roster context menu or `/toggle`) adopts and enables it.
    pub(in crate::app) fn toggle_quark_enabled(&mut self, id: &str, cx: &mut Context<Self>) {
        let qid = QuarkId::new(id);
        if toggle_or_adopt_quark_in_team(&mut self.team, &self.global, &qid).is_some() {
            self.save_repo_team(cx);
        }
    }

    /// Remove / delete a quark: purge from the global catalogue (`~/.hadron/team.json`),
    /// repo team configuration (`.hadron/team.json`), and configured providers list.
    pub(in crate::app) fn remove_quark(&mut self, id: &str, cx: &mut Context<Self>) {
        let qid = QuarkId::new(id);
        let secret_env = collect_seat_secret_env(&self.team, &self.global, &qid);

        remove_quark_from_teams(&mut self.team, &mut self.global, &qid);
        let repo_path = self.repo_team_path();
        let global_path = hadron_lattice::team_config_path();
        let separate = global_path.as_deref().is_some_and(|g| g != repo_path);
        let failed_deletes = delete_seat_secrets(self.secret_store.as_ref(), &qid, &secret_env);
        if !failed_deletes.is_empty() {
            let summary = failed_deletes.join("; ");
            eprintln!("chamber: failed to delete secrets for {id}: {summary}");
            self.show_toast(
                ToastKind::Warning,
                format!("Removed {id}, but failed to delete stored secret(s): {summary}"),
                Some(5),
                cx,
            );
        }
        if let Some(panel_id) = &self.info_panel {
            if panel_id == id {
                self.info_panel = None;
            }
        }
        if let SettingsTarget::Quark(t_id) = &self.settings_target {
            if t_id == id {
                self.set_settings_target_and_reset_scroll(SettingsTarget::Providers);
            }
        }
        if let Some(ix) = self.selected_quark_ix {
            if self.view.roster.get(ix).map(|r| r.id == id).unwrap_or(false) {
                self.selected_quark_ix = None;
            }
        }

        if separate {
            if let Some(gp) = global_path {
                self.spawn_team_saves_ordered(
                    [
                        (TeamSaveLane::Repo, repo_path, self.team.clone(), "team.json"),
                        (
                            TeamSaveLane::Global,
                            gp,
                            self.global.clone(),
                            "global catalogue",
                        ),
                    ],
                    cx,
                );
                self.reproject_team(cx);
                return;
            }
        }
        self.save_repo_team(cx);
    }

    /// Save a newly-configured quark. Its **definition** goes to the global catalogue
    /// (`~/.hadron/team.json`) so every repo can reach it; this repo **auto-adopts** it
    /// (an enabled override), matching the "added quark joins the current repo" rule.
    /// When there is no separate catalogue (the repo file *is* the global file), fall
    /// back to a self-contained legacy seat — the pre-split behaviour.
    ///
    /// If the resolved team currently has NO orchestrator (fresh install or empty team),
    /// the first added quark is automatically designated as the Swarm Orchestrator.
    pub(in crate::app) fn add_configured_quark(&mut self, mut seat: hadron_lattice::Seat, cx: &mut Context<Self>) {
        let has_orchestrator = resolve_team(&self.team, &self.global)
            .quarks
            .iter()
            .any(|s| s.flavor == hadron_lattice::Flavor::Orchestrator);
        if !has_orchestrator {
            seat.flavor = hadron_lattice::Flavor::Orchestrator;
        }

        let repo_path = self.repo_team_path();
        let global_path = hadron_lattice::team_config_path();
        let separate = global_path.as_deref().is_some_and(|g| g != repo_path);
        let id = seat.id.clone();
        let mut wrote_global = None;
        if separate {
            // The catalogue holds the shared **default** for an id. The first add of an
            // id establishes that default; a later add of the SAME id in another repo
            // must NOT clobber it — that is the cross-repo collision. So keep any existing
            // def and record only how this repo's pick diverges (a preset chooses a model;
            // effort/mode/name it never sets, so those inherit the catalogue).
            let adopt = match self.global.quarks.iter().find(|s| s.id == id).cloned() {
                None => {
                    self.global.quarks.push(seat.clone());
                    wrote_global = global_path;
                    SeatOverride {
                        enabled: Some(true),
                        flavor: (seat.flavor == hadron_lattice::Flavor::Orchestrator)
                            .then_some(hadron_lattice::Flavor::Orchestrator),
                        ..SeatOverride::role(id.clone())
                    }
                }
                Some(def) => SeatOverride {
                    enabled: Some(true),
                    model: (seat.model != def.model).then(|| seat.model.clone()),
                    flavor: (seat.flavor == hadron_lattice::Flavor::Orchestrator)
                        .then_some(hadron_lattice::Flavor::Orchestrator),
                    ..SeatOverride::role(id.clone())
                },
            };
            // Auto-adopt here (unless already present some other way).
            if !self.team.quarks.iter().any(|s| s.id == id)
                && !self.team.roster.iter().any(|o| o.id == id)
            {
                self.team.roster.push(adopt);
            }
        } else {
            // No separate catalogue: keep it self-contained as a legacy seat.
            self.team.quarks.push(seat);
        }
        if let Some(gp) = wrote_global {
            // Write global catalogue FIRST so any daemon polling mid-update never sees
            // a repo SeatOverride referencing a seat absent from the catalogue.
            self.spawn_team_saves_ordered(
                [
                    (
                        TeamSaveLane::Global,
                        gp,
                        self.global.clone(),
                        "global catalogue",
                    ),
                    (TeamSaveLane::Repo, repo_path, self.team.clone(), "team.json"),
                ],
                cx,
            );
            self.reproject_team(cx);
        } else {
            self.save_repo_team(cx);
        }
    }

    /// **Adopt** a catalogue quark into this repo: add an enabled override so the daemon
    /// seats it. The definition stays in the global catalogue; the repo only records
    /// that it participates here (promoted to orchestrator if no orchestrator exists, else worker).
    pub(in crate::app) fn adopt_quark(&mut self, id: &str, cx: &mut Context<Self>) {
        let qid = QuarkId::new(id);
        if self.team.quarks.iter().any(|s| s.id == qid)
            || self.team.roster.iter().any(|o| o.id == qid)
        {
            return; // already adopted here
        }
        if toggle_or_adopt_quark_in_team(&mut self.team, &self.global, &qid).is_some() {
            self.save_repo_team(cx);
        }
    }

    /// Auto-detect local CLI agents / API keys (or adopt existing global catalogue seats)
    /// and seed the current repository's team, ensuring the first Quark is `@orchestrator`.
    pub(in crate::app) fn auto_detect_and_seed_quarks(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let resolved_before = resolve_team(&self.team, &self.global);
        if resolved_before.quarks.is_empty() && !self.global.quarks.is_empty() {
            let ids: Vec<QuarkId> = self.global.quarks.iter().map(|s| s.id.clone()).collect();
            for qid in ids {
                let _ = toggle_or_adopt_quark_in_team(&mut self.team, &self.global, &qid);
            }
            self.save_repo_team(cx);
            self.show_toast(
                ToastKind::Success,
                format!(
                    "Adopted {} Quark(s) from global catalogue (first seat = @orchestrator).",
                    self.global.quarks.len()
                ),
                Some(4),
                cx,
            );
            return;
        }

        if self.quarks_auto_detecting {
            return;
        }
        self.quarks_auto_detecting = true;
        let has_orchestrator = resolved_before
            .quarks
            .iter()
            .any(|s| s.flavor == hadron_lattice::Flavor::Orchestrator);
        let expected_path = self.path.clone();
        cx.spawn_in(window, async move |this, cx| {
            let discovered = cx
                .background_executor()
                .spawn(async move {
                    let env_vars: Vec<(String, String)> = std::env::vars().collect();
                    build_onboarding_seats(&which_binary_exists, &env_vars, has_orchestrator)
                })
                .await;
            let _ = this.update_in(cx, |chamber, window, cx| {
                chamber.quarks_auto_detecting = false;
                if chamber.path != expected_path {
                    return;
                }
                let mut added = 0usize;
                for seat in discovered {
                    let already_exists = chamber.global.quarks.iter().any(|s| s.id == seat.id)
                        || chamber.team.quarks.iter().any(|s| s.id == seat.id)
                        || chamber.team.roster.iter().any(|o| o.id == seat.id);
                    if !already_exists {
                        chamber.add_configured_quark(seat, cx);
                        added += 1;
                    }
                }

                if added > 0 {
                    chamber.show_toast(
                        ToastKind::Success,
                        format!(
                            "Auto-detected and seated {added} Quark(s) (first Quark set as @orchestrator)."
                        ),
                        Some(4),
                        cx,
                    );
                } else {
                    chamber.show_toast(
                        ToastKind::Info,
                        "No new local CLI agents found on PATH — opening Provider Wizard."
                            .to_string(),
                        Some(4),
                        cx,
                    );
                    chamber.open_provider_wizard(window, cx);
                }
            });
        })
        .detach();
    }

    /// Answer an outstanding permission request by appending a human
    /// `PermissionGrant` (addressed back to the asking quark, so the daemon
    /// resumes it) — the same bus the quarks use. Mirrors [`Self::on_input_submit`].
    pub(in crate::app) fn answer_permission(&mut self, approved: bool, cx: &mut Context<Self>) {
        let Some(pending) = self.view.pending_permission.clone() else {
            return;
        };
        if approved {
            self.audio_manager.trigger_cue(crate::app::audio::AudioCue::GateApproval);
        }
        self.append_and_reload(hadron_gatekeeper::grant(&pending, approved), cx);
        self.list_caches.scroll_both_to_end();
    }

    /// "Always allow" the pending op: append a *remembering* grant so the
    /// gatekeeper's allow-list auto-approves the same `(quark, op)` next time.
    pub(in crate::app) fn answer_permission_remember(&mut self, cx: &mut Context<Self>) {
        let Some(pending) = self.view.pending_permission.clone() else {
            return;
        };
        self.audio_manager.trigger_cue(crate::app::audio::AudioCue::GateApproval);
        self.append_and_reload(hadron_gatekeeper::grant_remembering(&pending), cx);
    }

    /// Cycle the global default permission mode through the FULL ladder
    /// (Ask → Write → Auto → Bypass → Ask) by appending a global `ModeSet`. The daemon
    /// honours it next tick. Unlike the per-quark chip — which clamps at `Auto` so a
    /// stray click cannot hand one worker unattended access — the global chip is the
    /// human's own posture control, so it reaches `Bypass`. `/mode bypass` with no
    /// target is the equivalent typed path (`actions/commands.rs`).
    pub(in crate::app) fn cycle_global_mode(&mut self, cx: &mut Context<Self>) {
        let next = next_global_mode(self.view.global_mode);
        self.append_and_reload(
            Event::new(Actor::Human, None, Kind::ModeSet { mode: next }),
            cx,
        );
    }

    /// Cycle the global sandbox confinement mode: WorktreeOnly -> Strict -> Off -> WorktreeOnly.
    pub(in crate::app) fn cycle_sandbox_mode(&mut self, cx: &mut Context<Self>) {
        let next = next_sandbox_mode(self.prefs.sandbox_mode);
        self.set_sandbox_mode(next, cx);
    }

    /// Set the sandbox confinement mode explicitly, updating preferences and repo team.
    pub(in crate::app) fn set_sandbox_mode(&mut self, mode: SandboxMode, cx: &mut Context<Self>) {
        self.prefs.sandbox_mode = mode;
        self.save_prefs_in_background(cx);
        self.team.sandbox_mode = Some(mode);
        self.save_repo_team(cx);
        cx.notify();
    }

    /// Cycle a single quark's permission mode by appending a per-quark `ModeSet`
    /// (addressed to it). This always creates/updates an explicit override.
    pub(in crate::app) fn cycle_quark_mode(&mut self, id: &str, cx: &mut Context<Self>) {
        let qid = QuarkId::new(id);
        let current = self
            .view
            .roster
            .iter()
            .find(|r| r.id == id)
            .map(|r| r.mode)
            .unwrap_or_default();
        let next = next_mode(current);
        self.append_and_reload(
            Event::new(Actor::Human, Some(qid), Kind::ModeSet { mode: next }),
            cx,
        );
    }

    /// Set a single quark's permission mode **explicitly** (the Settings picker) by
    /// appending a per-quark `ModeSet`. Unlike [`Self::cycle_quark_mode`] this jumps
    /// straight to `mode`; like it, it always records an explicit per-quark override.
    pub(in crate::app) fn set_quark_mode(&mut self, id: &str, mode: Mode, cx: &mut Context<Self>) {
        let qid = QuarkId::new(id);
        self.append_and_reload(
            Event::new(Actor::Human, Some(qid), Kind::ModeSet { mode }),
            cx,
        );
    }

    /// Clear a quark's per-quark override (the "Default" rung) by appending a
    /// `ModeClear`. The quark reverts to inheriting the global default; because the
    /// latest per-quark mode event wins, this cleanly un-sets an earlier `ModeSet`
    /// in the append-only field.
    pub(in crate::app) fn clear_quark_mode(&mut self, id: &str, cx: &mut Context<Self>) {
        let qid = QuarkId::new(id);
        self.append_and_reload(
            Event::new(Actor::Human, Some(qid), Kind::ModeClear),
            cx,
        );
    }

    /// Force-restart a resident quark: append a per-quark [`Kind::Reboot`]. The daemon
    /// honours it on its next tick — reaping the quark's live ACP subprocess (aborting
    /// an in-flight turn) and re-booting it fresh on its next mention. The quark stays
    /// seated throughout. A no-op for a one-shot CLI quark, which holds nothing
    /// resident between turns. Mirrors [`Self::set_quark_mode`]: the command travels as
    /// a field event, auditable in the Log tab.
    pub(in crate::app) fn reboot_quark(&mut self, id: &str, cx: &mut Context<Self>) {
        let qid = QuarkId::new(id);
        self.append_and_reload(
            Event::new(Actor::Human, Some(qid), Kind::Reboot),
            cx,
        );
    }
}
