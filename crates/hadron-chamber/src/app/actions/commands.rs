//! Chat `/command` dispatch, skill trigger resolution, and schedule/rules
//! command handlers for the Chamber.

use super::*;

/// Fast-reject slash tokens that are filesystem paths or empty before skill/command lookup.
pub(in crate::app) fn is_fast_rejected_command(cmd: &str) -> bool {
    cmd.is_empty() || cmd.contains('/') || cmd.contains('\\')
}

/// Resolve a slash command name to `(skill_id, canonical_trigger)` using only in-memory
/// cached skill metadata (zero filesystem walks).
pub(in crate::app) fn resolve_skill_command_trigger(
    cmd: &str,
    corpus: &[hadron_gluon::skills::ResolvedSkill],
    cached_skill_ids: &[String],
) -> Option<(String, String)> {
    if is_fast_rejected_command(cmd) {
        return None;
    }
    let aliased = match cmd {
        "brainstorm" => Some("brainstorming"),
        "team-debate" | "debate" => Some("debate"),
        "security" => Some("security-review"),
        "arch" => Some("architecture-audit"),
        "code-review" => Some("reviewing-work"),
        "chaos-test" | "test-engineering" => Some("chaos-testing"),
        "perf-audit" | "optimize" => Some("performance-audit"),
        "simplify" | "refactor" => Some("code-simplification"),
        "contract" => Some("api-design"),
        "triage" | "investigate" => Some("incident-investigation"),
        "curate-memory" => Some("memory-curation"),
        "deprecate" => Some("migration-deprecation"),
        "benchmark" => Some("benchmarking"),
        "team-brainstorm" => Some("team-brainstorm"),
        _ => None,
    };
    let is_known = aliased.is_some()
        || corpus.iter().any(|s| s.id == cmd)
        || crate::text::is_custom_skill_in_list(cmd, cached_skill_ids);
    if !is_known {
        return None;
    }
    let skill_id = aliased.unwrap_or(cmd);
    let trigger = corpus
        .iter()
        .find(|s| s.id == skill_id)
        .and_then(|s| s.triggers.first().cloned())
        .or_else(|| hadron_gluon::skills::canonical_trigger(skill_id).map(String::from))
        .unwrap_or_else(|| skill_id.to_string());
    Some((skill_id.to_string(), trigger))
}

/// Resolve the skill corpus for a field path (built-ins, `~/.hadron/skills`, WSL home
/// skills when applicable, and `<repo>/.hadron/skills`, last wins by id). Safe to call
/// from background threads.
pub(in crate::app) fn resolve_skill_corpus_for_field(
    field_path: &std::path::Path,
) -> Vec<hadron_gluon::skills::ResolvedSkill> {
    let repo_dir = crate::vcs::repo_root_of(field_path)
        .join(".hadron")
        .join("skills");
    let global_dir = hadron_lattice::user_hadron_dir().map(|d| d.join("skills"));
    let wsl_dir = hadron_lattice::wsl::wsl_skills_dir_for_field(field_path);

    match (global_dir, wsl_dir) {
        (Some(g), Some(w)) if g != w => {
            let mut base = hadron_gluon::skills::load_skills(Some(&g), Some(&w));
            let mut repo_skill_names = std::collections::HashSet::new();
            if let Ok(entries) = std::fs::read_dir(&repo_dir) {
                for entry in entries.flatten() {
                    let p = entry.path();
                    if p.is_file() && p.extension().and_then(|ext| ext.to_str()) == Some("md") {
                        if let Ok(content) = hadron_lattice::json_store::read_bounded_utf8(
                            &p,
                            crate::workspace_io::MAX_NUCLEUS_DOC_BYTES,
                        ) {
                            let (front, _) = hadron_gluon::skills::split_front_matter(&content);
                            if let Some(id) =
                                front.and_then(|f| hadron_gluon::skills::front_matter_value(f, "name"))
                            {
                                repo_skill_names.insert(id.to_string());
                            }
                        }
                    }
                }
            }
            let repo_skills = hadron_gluon::skills::load_skills(None, Some(&repo_dir));
            for s in repo_skills {
                if repo_skill_names.contains(&s.id) {
                    if let Some(pos) = base.iter().position(|existing| existing.id == s.id) {
                        base[pos] = s;
                    } else {
                        base.push(s);
                    }
                }
            }
            base
        }
        (Some(g), _) => hadron_gluon::skills::load_skills(Some(&g), Some(&repo_dir)),
        (None, Some(w)) => hadron_gluon::skills::load_skills(Some(&w), Some(&repo_dir)),
        (None, None) => hadron_gluon::skills::load_skills(None, Some(&repo_dir)),
    }
}

/// Parses arguments to `/schedule add <id> <cron> [prompt...]`.
/// Supports `@hourly`/`@daily`/`@weekly`/`@monthly` macros, quoted cron strings (`"0 9 * * 1-5"`),
/// or unquoted 5-field cron expressions (`0 9 * * 1-5`).
pub(in crate::app) fn parse_schedule_add_args(rest: &str) -> Result<(String, String, String), String> {
    let usage = "Usage: `/schedule add <id> <@daily | \"min hour dom mon dow\"> <prompt...>`".to_string();
    let trimmed = rest.trim();
    if trimmed.is_empty() {
        return Err(usage);
    }

    let Some((id_tok, after_id)) = trimmed.split_once(char::is_whitespace) else {
        return Err(usage);
    };
    let id = id_tok.trim().to_string();
    let after_id = after_id.trim();
    if after_id.is_empty() {
        return Err(usage);
    }

    if let Some(quote) = after_id.chars().next().filter(|&c| c == '"' || c == '\'') {
        let inner = &after_id[quote.len_utf8()..];
        let Some(end_idx) = inner.find(quote) else {
            return Err(usage);
        };
        let cron = inner[..end_idx].trim().to_string();
        let prompt = inner[end_idx + quote.len_utf8()..].trim().to_string();
        return Ok((id, cron, prompt));
    }

    if after_id.starts_with('@') {
        let (cron, prompt) = match after_id.split_once(char::is_whitespace) {
            Some((c, p)) => (c.trim().to_string(), p.trim().to_string()),
            None => (after_id.to_string(), String::new()),
        };
        return Ok((id, cron, prompt));
    }

    let mut tokens = after_id.split_whitespace();
    let mut cron_fields = Vec::with_capacity(5);
    for _ in 0..5 {
        match tokens.next() {
            Some(tok) => cron_fields.push(tok),
            None => return Err(usage),
        }
    }
    let cron = cron_fields.join(" ");
    let prompt: Vec<&str> = tokens.collect();
    Ok((id, cron, prompt.join(" ")))
}

/// Probe a batch of `(seat_id, display_name, CliSpec)` targets concurrently via
/// [`hadron_gluon::adapter::cli_version::probe_cli_versions_concurrent`], preserving
/// input order.
pub(in crate::app) fn probe_cli_targets_concurrent(
    targets: Vec<(String, String, hadron_lattice::CliSpec)>,
    work_dir: &std::path::Path,
) -> Vec<(String, String, hadron_gluon::adapter::cli_version::CliVersionReport)> {
    let specs: Vec<hadron_lattice::CliSpec> =
        targets.iter().map(|(_, _, spec)| spec.clone()).collect();
    let reports =
        hadron_gluon::adapter::cli_version::probe_cli_versions_concurrent(&specs, work_dir);
    targets
        .into_iter()
        .zip(reports)
        .map(|((id, name, _), report)| (id, name, report))
        .collect()
}

impl Chamber {
    /// Return the cached skill corpus for this workspace without hitting disk on the UI thread.
    fn skill_corpus(&self) -> &[hadron_gluon::skills::ResolvedSkill] {
        &self.cached_skill_corpus
    }

    pub(in crate::app) fn handle_chat_command(
        &mut self,
        cmd: &str,
        args: &str,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if is_fast_rejected_command(cmd) {
            return false;
        }
        match cmd {
            "exit" | "quit" => {
                cx.quit();
                true
            }
            "toggle-roster" => {
                self.toggle_rail(Rail::Roster, _window, cx);
                true
            }
            "toggle-inspector" => {
                self.toggle_rail(Rail::Inspector, _window, cx);
                true
            }
            "projects" => {
                self.project_switcher_open = true;
                self.refresh_wsl_distros_in_background(cx);
                cx.notify();
                true
            }
            "open" => {
                let trimmed = args.trim();
                if trimmed.is_empty() {
                    self.toggle_project_switcher(cx);
                } else {
                    self.open_project_path(trimmed, _window, cx);
                }
                true
            }
            "clear" => {
                self.handle_clear_command(args, cx);
                true
            }
            // The skill commands. Each posts an ordinary human message whose text
            // carries the skill's own canonical trigger, because the engine selects
            // the procedure by matching that text (`skills::select` is a pure
            // function of the task text) — there is no separate "load a skill"
            // channel to use. `/team-brainstorm` addresses the whole roster; the
            // other three address the named quark, or the orchestrator when the
            // human names nobody.
            "commands" | "help" => {
                self.post_chat_message(
                    Actor::Gluon,
                    crate::text::help_body_with_skill_ids(&self.cached_skill_ids),
                    cx,
                );
                true
            }
            "schedule" => {
                let repo_root = crate::vcs::repo_root_of(&self.path).to_path_buf();
                self.handle_schedule_command(args, &repo_root, cx);
                true
            }
            "rules" => {
                let repo_root = crate::vcs::repo_root_of(&self.path).to_path_buf();
                self.handle_rules_command(args, &repo_root, cx);
                true
            }
            "goal" => {
                let trimmed = args.trim();
                if trimmed.is_empty() {
                    self.post_chat_message(
                        Actor::Gluon,
                        "Usage: `/goal <objective>`\nLaunch an end-to-end autonomous swarm mission: research, spec, plan, and dispatch across Quarks to 100% completion.\n\n*Tip: Works best when the orchestrator/swarm is in Bypass mode (`/mode bypass`), or Auto mode if you prefer interactive permission prompts.*".to_string(),
                        cx,
                    );
                } else {
                    let msg = format!(
                        "@orchestrator /writing-plans Objective: {trimmed}\n\nExecute this end-to-end goal autonomously across the swarm: research context, write design spec in `.hadron/docs/specs/`, create actionable plan in `.hadron/docs/plans/`, dispatch tasks across available worker quarks (`@<quark>`), verify each task, and drive to 100% completion."
                    );
                    self.post_skill_command_message("writing-plans", msg, cx);
                }
                true
            }
            "loop" => {
                let trimmed = args.trim();
                if trimmed.is_empty() {
                    self.post_chat_message(
                        Actor::Gluon,
                        "Usage: `/loop [count] <task>`\nExecute an iterative autonomous execution loop until complete or test suite passes.\n\n*Tip: Works best in Bypass mode (`/mode bypass`).*".to_string(),
                        cx,
                    );
                } else {
                    let (named, rest) = crate::text::split_target(trimmed);
                    let target = named.unwrap_or(hadron_gluon::router::ORCHESTRATOR_ALIAS);
                    let msg = format!(
                        "@{target} /loop {rest}\n\nIterate autonomously on this task until complete or verification passes, checking progress and fixing any errors in a continuous execution loop."
                    );
                    self.post_chat_message(Actor::Human, msg, cx);
                }
                true
            }
            "team-review" => {
                let trimmed = args.trim();
                let (named, target_branch) = crate::text::split_target(trimmed);
                let target = named.unwrap_or(hadron_gluon::router::TEAM_ALIAS);
                let branch_info = if target_branch.is_empty() {
                    "active branch".to_string()
                } else {
                    format!("branch `{target_branch}`")
                };
                let msg = format!(
                    "@{target} /reviewing-work\n\nRun multi-quark peer review board on {branch_info}. Inspect code changes across Security (Rule 7), Architecture & SSOT (Rules 3, 8), and Code Simplicity (Rule 10), and provide line annotations with synthesized verdict."
                );
                self.post_skill_command_message("reviewing-work", msg, cx);
                true
            }
            "bakeoff" => {
                let trimmed = args.trim();
                if trimmed.is_empty() {
                    self.post_chat_message(
                        Actor::Gluon,
                        "Usage: `/bakeoff <task_description>`\nSpawn a speculative tournament bake-off across competing solutions and fast-forward the winning branch.".to_string(),
                        cx,
                    );
                } else {
                    let hadron_dir = hadron_lattice::hadron_dir_of(&self.path);
                    let spec_id = format!("bakeoff-{}", chrono::Utc::now().timestamp_millis());
                    let task_desc = trimmed.to_string();
                    let tracked_quarks: Vec<String> = resolve_team(&self.team, &self.global)
                        .quarks
                        .iter()
                        .filter(|s| s.enabled && s.flavor == hadron_lattice::Flavor::Worker)
                        .map(|s| s.id.as_str().to_string())
                        .collect();
                    let msg = format!(
                        "@orchestrator /dispatching-parallel-agents Task: {trimmed}\n\nExecute speculative tournament bake-off: spawn 2-3 candidate quarks with isolated worktree branches exploring alternative implementations, benchmark via Merge Gate, evaluate WinnerReport, and fast-forward winning solution."
                    );
                    cx.spawn(async move |this, cx| {
                        let save_res = cx
                            .background_executor()
                            .spawn(async move {
                                hadron_gluon::BakeOffManager::new(&spec_id, &task_desc)
                                    .with_tracked_quarks(tracked_quarks)
                                    .save_active(&hadron_dir)
                            })
                            .await;
                        let _ = this.update(cx, |this, cx| {
                            if let Err(e) = save_res {
                                this.post_chat_message(
                                    Actor::Gluon,
                                    format!("Bake-off manifest write failed: {e}"),
                                    cx,
                                );
                            } else {
                                this.post_skill_command_message("dispatching-parallel-agents", msg, cx);
                            }
                        });
                    })
                    .detach();
                }
                true
            }
            "grill-me" => {
                let trimmed = args.trim();
                if trimmed.is_empty() {
                    self.post_chat_message(
                        Actor::Gluon,
                        "Usage: `/grill-me <feature_topic>`\nInitiate an interactive requirement grilling interview before authoring specs and plans.".to_string(),
                        cx,
                    );
                } else {
                    let msg = format!(
                        "@orchestrator /grill-me Topic: {trimmed}\n\nInitiate interactive requirement alignment interview for `{trimmed}`. Ask 2-4 clarifying questions covering invariants, trade-offs, and non-obvious constraints before synthesizing specification."
                    );
                    self.post_skill_command_message("grill-me", msg, cx);
                }
                true
            }
            "research" => {
                let trimmed = args.trim();
                if trimmed.is_empty() {
                    self.post_chat_message(
                        Actor::Gluon,
                        "Usage: `/research <topic>`\nInitiate an exploratory research investigation and persist structured findings to `.hadron/docs/research/`.".to_string(),
                        cx,
                    );
                } else {
                    let (named, topic) = crate::text::split_target(trimmed);
                    let target = named.unwrap_or(hadron_gluon::router::ORCHESTRATOR_ALIAS);
                    let msg = format!(
                        "@{target} /research Topic: {topic}\n\nConduct thorough architectural and technical research on `{topic}`: analyze current codebase mechanisms, evaluate trade-offs and constraints, persist structured findings to `.hadron/docs/research/`, and recommend actionable next steps."
                    );
                    self.post_chat_message(Actor::Human, msg, cx);
                }
                true
            }
            "home" => {
                let trimmed = args.trim();
                let (named, _) = crate::text::split_target(trimmed);
                let target_name = named.or_else(|| {
                    let first_word = trimmed.split_whitespace().next()?;
                    (!first_word.is_empty()).then_some(first_word)
                });

                let default_quark = crate::app::default_roster_quark_id(&self.view.roster);

                let target_id = if let Some(target) = target_name {
                    let cleaned = target.trim_start_matches('@');
                    Some(
                        self.view
                            .roster
                            .iter()
                            .find(|r| {
                                r.id.eq_ignore_ascii_case(cleaned)
                                    || self.resolve_identity(&r.id).name.eq_ignore_ascii_case(cleaned)
                            })
                            .map(|r| r.id.clone())
                            .unwrap_or_else(|| cleaned.to_string()),
                    )
                } else if let Some(sel_ix) = self.selected_quark_ix {
                    self.view
                        .roster
                        .get(sel_ix)
                        .map(|r| r.id.clone())
                        .or(default_quark)
                } else {
                    default_quark
                };

                if let Some(target_id) = target_id {
                    self.open_quark_info(target_id, InfoTab::Home, cx);
                } else {
                    self.post_chat_message(
                        Actor::Gluon,
                        "No quark is seated in the roster yet.".to_string(),
                        cx,
                    );
                }
                true
            }
            "note" => {
                self.handle_quark_notebook_command(NotebookFieldKind::Note, args, cx);
                true
            }
            "mood" => {
                self.handle_quark_notebook_command(NotebookFieldKind::Mood, args, cx);
                true
            }
            "canvas" => {
                for row in self.view.roster.iter().filter(|r| r.enabled && r.adopted) {
                    self.split_canvas.add_quark(&row.id);
                }
                self.split_canvas.cycle_focus();
                let columns = self.split_canvas.calculate_columns();
                if self.interactive_canvas.elements.is_empty() {
                    self.interactive_canvas.add_element(render::canvas::CanvasElement::new(
                        "header", 0.0, 0.0, 800.0, 60.0, "Hadron Chamber Header", "#1f2430",
                    ));
                    self.interactive_canvas.add_element(render::canvas::CanvasElement::new(
                        "roster", 0.0, 60.0, 240.0, 540.0, "Swarm Roster", "#242936",
                    ));
                    self.interactive_canvas.add_element(render::canvas::CanvasElement::new(
                        "chat", 240.0, 60.0, 560.0, 540.0, "Field Chat", "#1b1d24",
                    ));
                }
                self.right_rail_tab = RightRailTab::Visualizer;
                self.prefs.inspector_collapsed = false;
                self.post_chat_message(
                    Actor::Gluon,
                    format!(
                        "Interactive Canvas & Split Grid: Active elements: {}, Active tiles: {}, Split columns: {}, Viewport: 800x600.",
                        self.interactive_canvas.elements.len(),
                        self.split_canvas.active_tiles().len(),
                        columns
                    ),
                    cx,
                );
                true
            }
            "intercom" => {
                let next_status = match self.audio_intercom.status() {
                    audio_intercom::IntercomStatus::Idle => audio_intercom::IntercomStatus::Listening,
                    audio_intercom::IntercomStatus::Listening => {
                        let speaker = args
                            .trim()
                            .split_whitespace()
                            .next()
                            .map(|t| t.trim_start_matches('@').to_string())
                            .filter(|s| !s.is_empty())
                            .unwrap_or_else(|| "operator".to_string());
                        self.audio_intercom.enqueue_audio(audio_intercom::AudioPacket {
                            quark_id: speaker.clone(),
                            timestamp_ms: chrono::Utc::now().timestamp_millis().max(0) as u64,
                            sample_rate: 16_000,
                            samples: Vec::new(),
                        });
                        audio_intercom::IntercomStatus::Speaking(speaker)
                    }
                    audio_intercom::IntercomStatus::Speaking(_) => {
                        let _ = self.audio_intercom.pop_audio();
                        audio_intercom::IntercomStatus::Muted
                    }
                    audio_intercom::IntercomStatus::Muted => {
                        self.audio_intercom.clear_queue();
                        audio_intercom::IntercomStatus::Idle
                    }
                };
                self.audio_intercom.set_status(next_status.clone());
                let speaking_flag = self.audio_intercom.is_speaking();
                self.post_chat_message(
                    Actor::Gluon,
                    format!(
                        "Audio Intercom (local software queue — no OS audio I/O bridge connected): Status `{:?}` (Speaking: {}, Queued markers: {}).",
                        next_status,
                        speaking_flag,
                        self.audio_intercom.queue_len()
                    ),
                    cx,
                );
                true
            }
            "dream" => {
                let repo_root = crate::vcs::repo_root_of(&self.path).to_path_buf();
                self.spawn_background_command_notice(
                    move || {
                        let summary = hadron_gluon::dream_daemon::DreamDaemon::run_cycle(&repo_root);
                        let preview = |label: &str, items: &[String]| -> Option<String> {
                            if items.is_empty() {
                                return None;
                            }
                            let shown: Vec<&str> = items.iter().take(6).map(String::as_str).collect();
                            let extra = if items.len() > 6 {
                                format!(" (+{} more)", items.len() - 6)
                            } else {
                                String::new()
                            };
                            Some(format!("- {label} ({}): `{}`{extra}", items.len(), shown.join("`, `")))
                        };
                        let mut lines = vec![format!(
                            "Sleep & Dream Maintenance: scanned {} notes, cleaned {} empty notes, {} orphan(s), {} dead link(s), {} duplicate slug(s), {} cold note(s), {} stale worktree(s).",
                            summary.notes_scanned,
                            summary.notes_cleaned,
                            summary.orphan_notes.len(),
                            summary.dead_index_links.len(),
                            summary.duplicate_index_slugs.len(),
                            summary.cold_notes.len(),
                            summary.stale_worktrees_found,
                        )];
                        for detail in [
                            preview("Orphan notes", &summary.orphan_notes),
                            preview("Dead index links", &summary.dead_index_links),
                            preview("Duplicate index slugs", &summary.duplicate_index_slugs),
                            preview("Cold notes (>=30d, 0 opens)", &summary.cold_notes),
                        ]
                        .into_iter()
                        .flatten()
                        {
                            lines.push(detail);
                        }
                        lines.join("\n")
                    },
                    cx,
                );
                true
            }
            "timelapse" => {
                let repo_root = crate::vcs::repo_root_of(&self.path).to_path_buf();
                self.spawn_background_command_notice(
                    move || {
                        let mut cmd = hadron_lattice::wsl::git_command(&repo_root);
                        cmd.args([
                            "log",
                            "-n",
                            "5",
                            "--numstat",
                            "--pretty=format:HADRON_COMMIT%x09%h%x09%an%x09%s",
                        ]);
                        let out = hadron_forge::exec::run_bounded(
                            cmd,
                            std::time::Duration::from_secs(15),
                            "git log timelapse",
                        );
                        let frames = match out {
                            Ok(res) if !res.timed_out && res.success() => {
                                let stdout = hadron_lattice::wsl::strip_wsl_noise(
                                    &String::from_utf8_lossy(&res.stdout),
                                );
                                let entries = parse_timelapse_git_log(&stdout);
                                let author_slices: Vec<[&str; 1]> =
                                    entries.iter().map(|(_, _, _, author)| [author.as_str()]).collect();
                                let commit_refs: Vec<(&str, &str, usize, &[&str])> = entries
                                    .iter()
                                    .zip(author_slices.iter())
                                    .map(|((h, s, n, _), authors)| {
                                        (h.as_str(), s.as_str(), *n, authors.as_slice())
                                    })
                                    .collect();
                                hadron_forge::timelapse::TimelapseGenerator::generate_frames(&commit_refs)
                            }
                            _ => Vec::new(),
                        };

                        if frames.is_empty() {
                            "Feature Time-Lapse: No recent git commits found to generate architectural replay.".to_string()
                        } else {
                            hadron_forge::timelapse::TimelapseGenerator::render_markdown_timeline(&frames)
                        }
                    },
                    cx,
                );
                true
            }
            "radar" => {
                let (target, _) = crate::text::split_target(args);
                let default_quark = crate::app::default_roster_quark_id(&self.view.roster);

                let quark_id = if let Some(target) = target {
                    let cleaned = target.trim_start_matches('@');
                    Some(
                        self.view
                            .roster
                            .iter()
                            .find(|r| {
                                r.id.eq_ignore_ascii_case(cleaned)
                                    || self.resolve_identity(&r.id).name.eq_ignore_ascii_case(cleaned)
                            })
                            .map(|r| r.id.clone())
                            .unwrap_or_else(|| cleaned.to_string()),
                    )
                } else if let Some(sel_ix) = self.selected_quark_ix {
                    self.view
                        .roster
                        .get(sel_ix)
                        .map(|r| r.id.clone())
                        .or(default_quark)
                } else {
                    default_quark
                };

                let Some(quark_id) = quark_id else {
                    self.post_chat_message(
                        Actor::Gluon,
                        "Intent Drift Radar: no quark seated in the roster.".to_string(),
                        cx,
                    );
                    return true;
                };

                let repo_root = crate::vcs::repo_root_of(&self.path).to_path_buf();
                let last_prompt = self
                    .view
                    .messages
                    .iter()
                    .rev()
                    .find_map(|m| {
                        if m.from.eq_ignore_ascii_case("human") {
                            Some(m.body.clone())
                        } else {
                            None
                        }
                    })
                    .unwrap_or_else(|| "Default workspace intent".to_string());

                self.spawn_background_command_notice(
                    move || {
                        let check_path = match resolve_radar_check_path(&repo_root, &quark_id) {
                            Ok(path) => path,
                            Err(err) => {
                                return format!("**Intent Drift Radar**: {err}");
                            }
                        };

                        let base = hadron_gluon::worktree::default_branch(&repo_root);
                        let diff_output = match collect_drift_diff_for_radar(&check_path, &base) {
                            Ok(diff) => diff,
                            Err(err) => {
                                return format!("**Intent Drift Radar (@{quark_id})**: {err}");
                            }
                        };

                        let report = hadron_gatekeeper::intent_radar::IntentDriftRadar::evaluate(&last_prompt, &diff_output);
                        let pct = (report.score * 100.0).round() as u32;
                        let status_icon = if report.drift_detected { "⚠️ DRIFT DETECTED" } else { "✅ ALIGNED" };
                        format!(
                            "**Intent Drift Radar (@{})**: {} (Alignment: {}%)\n- **Matched Keywords**: {}\n- **Prompt Keywords**: {}",
                            quark_id,
                            status_icon,
                            pct,
                            if report.matched_keywords.is_empty() { "none".to_string() } else { report.matched_keywords.join(", ") },
                            report.prompt_keywords.join(", ")
                        )
                    },
                    cx,
                );
                true
            }
            "baseline" => {
                let repo_root = crate::vcs::repo_root_of(&self.path).to_path_buf();
                let team = self.team.clone();
                self.spawn_background_command_notice(
                    move || {
                        let outcome = run_baseline_tests(&repo_root, &team);
                        format_baseline_outcome(outcome)
                    },
                    cx,
                );
                true
            }
            "scout" => {
                let repo_root = crate::vcs::repo_root_of(&self.path).to_path_buf();
                let query = if args.trim().is_empty() {
                    "inspect codebase structure".to_string()
                } else {
                    args.trim().to_string()
                };
                self.spawn_background_command_notice(
                    move || {
                        let invocation = hadron_gluon::scout::ScoutInvocation::new(&query);
                        match block_on_shared_tokio(hadron_gluon::scout::spawn_ephemeral_scout(
                            &repo_root,
                            &invocation,
                        )) {
                            Ok(Ok(res)) => format!(
                                "Ephemeral Scout Results: {}\nFindings:\n{}",
                                res.summary,
                                res.findings.join("\n")
                            ),
                            Ok(Err(e)) => format!("Ephemeral Scout failed: {e}"),
                            Err(e) => format!("Ephemeral Scout runtime error: {e}"),
                        }
                    },
                    cx,
                );
                true
            }
            cmd if resolve_skill_command_trigger(cmd, self.skill_corpus(), &self.cached_skill_ids)
                .is_some() =>
            {
                let Some((skill_id, trigger)) =
                    resolve_skill_command_trigger(cmd, self.skill_corpus(), &self.cached_skill_ids)
                else {
                    return false;
                };

                let (target, task) = if cmd == "team-brainstorm" || cmd == "team-debate" {
                    (hadron_gluon::router::TEAM_ALIAS, args.trim())
                } else {
                    let (named, task) = crate::text::split_target(args);
                    (named.unwrap_or(hadron_gluon::router::ORCHESTRATOR_ALIAS), task)
                };
                // The human's own words after the skill's trigger, with the skill id
                // stamped as data so the engine selects it deterministically.
                let body = crate::text::skill_command_body(&trigger, target, task);
                self.post_skill_command_message(&skill_id, body, cx);
                true
            }
            // Renders the nucleus file verbatim rather than a table built here.
            // The definitions have one home; a copy in `text.rs` would be a second
            // source that drifts the first time someone edits only one of them.
            "vocabulary" => {
                let path = self
                    .path
                    .parent()
                    .unwrap_or(std::path::Path::new(".hadron"))
                    .join("nucleus")
                    .join("vocabulary.md");
                self.spawn_background_command_notice(
                    move || match hadron_lattice::json_store::read_bounded_utf8(
                        &path,
                        crate::workspace_io::MAX_NUCLEUS_DOC_BYTES,
                    ) {
                        Ok(text) => text,
                        // Say which file is missing or unreadable. "no vocabulary" with no path is
                        // indistinguishable from a broken command.
                        Err(e) => format!("No vocabulary at `{}` — {e}", path.display()),
                    },
                    cx,
                );
                true
            }
            "skills" => {
                let corpus = self.skill_corpus();
                let rows: Vec<(&str, Option<&str>, Option<&str>)> = corpus
                    .iter()
                    .map(|s| {
                        (
                            s.id.as_str(),
                            s.description.as_deref(),
                            // The canonical trigger is the first one, and that
                            // rule lives in the engine — not restated here.
                            s.triggers.first().map(String::as_str),
                        )
                    })
                    .collect();
                self.post_chat_message(Actor::Gluon, crate::text::skills_body(&rows), cx);
                true
            }
            "settle" | "adr" => {
                let verdict = args.trim();
                if verdict.is_empty() {
                    self.post_chat_message(
                        Actor::Gluon,
                        "Usage: `/settle <verdict>` (e.g. `/settle Adopt SQLite for metadata`). This records an Architectural Decision Record (ADR) in `.hadron/docs/adr/` and settles the debate.".to_string(),
                        cx,
                    );
                } else {
                    let today = chrono::Local::now().format("%Y-%m-%d").to_string();
                    let verdict_owned = verdict.to_string();
                    let repo_root = crate::vcs::repo_root_of(&self.path).to_path_buf();
                    cx.spawn(async move |this, cx| {
                        let (actor, msg) = cx
                            .background_executor()
                            .spawn(async move {
                                write_settle_adr(&repo_root, &today, &verdict_owned)
                            })
                            .await;
                        let _ = this.update(cx, |chamber, cx| {
                            chamber.post_chat_message(actor, msg, cx);
                        });
                    })
                    .detach();
                }
                true
            }
            // Park an expensive seat without unseating it: the seat, its config and its
            // resident session survive, the daemon just refuses to excite it (and says
            // so when a mention reaches it). Same flip the roster context menu does —
            // `toggle_quark_enabled` — reached by name from the chat box.
            "toggle" => {
                let target = args.trim();
                let Some(row) = crate::app::mentions::seat_by_mention(&self.view.roster, target) else {
                    eprintln!(
                        "chamber: `/toggle` needs a quark (e.g. `/toggle @Quark`); no roster seat matches {target:?}"
                    );
                    self.post_chat_message(
                        Actor::Gluon,
                        format!("Usage: `/toggle @Quark` (no roster seat matches `{target}`)."),
                        cx,
                    );
                    return true;
                };
                let (id, was_adopted, was_enabled) = (row.id.clone(), row.adopted, row.enabled);
                self.toggle_quark_enabled(&id, cx);
                let state_desc = if !was_adopted {
                    "adopted and enabled"
                } else if was_enabled {
                    "disabled — it will not take a turn"
                } else {
                    "enabled"
                };
                eprintln!("chamber: {id} is now {state_desc}");
                self.post_chat_message(Actor::Gluon, format!("Seat `{id}` is now {state_desc}."), cx);
                cx.notify();
                true
            }
            "bench" => {
                let parsed = match crate::text::parse_bench_args(args) {
                    Ok(parsed) => parsed,
                    Err(usage) => {
                        self.post_chat_message(Actor::Gluon, usage, cx);
                        return true;
                    }
                };
                let Some(row) = crate::app::mentions::seat_by_mention(&self.view.roster, &parsed.target) else {
                    self.post_chat_message(
                        Actor::Gluon,
                        format!(
                            "Usage: `/bench @Quark [duration] [reason]` (no roster seat matches `{}`).",
                            parsed.target
                        ),
                        cx,
                    );
                    return true;
                };
                let now = chrono::Utc::now();
                let until = match hadron_lattice::quota::parse_cooldown_duration(
                    &parsed.duration_spec,
                    now,
                ) {
                    Ok(until) => until,
                    Err(err) => {
                        self.post_chat_message(
                            Actor::Gluon,
                            format!(
                                "Invalid `/bench` duration `{}`: {err}. Use `<N>m|h|d|w` or a future RFC3339 timestamp.",
                                parsed.duration_spec
                            ),
                            cx,
                        );
                        return true;
                    }
                };
                let quota_dir = hadron_lattice::quota::quota_dir(&self.path);
                let id = row.id.clone();
                let display_name = row.display_name.clone().unwrap_or_else(|| row.id.clone());
                let reason = parsed.reason;
                self.spawn_background_command_notice(
                    move || {
                        let qid = QuarkId::new(&id);
                        match hadron_lattice::quota::set_cooldown(
                            &quota_dir,
                            &qid,
                            until,
                            reason.clone(),
                        ) {
                            Ok(()) => {
                                let remaining = crate::text::format_cooldown_remaining(
                                    until,
                                    chrono::Utc::now(),
                                );
                                let until_str = until.format("%Y-%m-%d %H:%M UTC");
                                if reason.is_empty() {
                                    format!(
                                        "Benched **{display_name}** (`{id}`) for {remaining} (until {until_str}). Run `/unbench @{id}` to clear early."
                                    )
                                } else {
                                    format!(
                                        "Benched **{display_name}** (`{id}`) for {remaining} (until {until_str}) — {reason}. Run `/unbench @{id}` to clear early."
                                    )
                                }
                            }
                            Err(err) => format!("Failed to bench `{id}`: {err}"),
                        }
                    },
                    cx,
                );
                true
            }
            "unbench" => {
                let target = args.trim();
                if target.is_empty() {
                    self.post_chat_message(
                        Actor::Gluon,
                        "Usage: `/unbench @Quark` (clears an active cooldown/bench).".to_string(),
                        cx,
                    );
                    return true;
                }
                let Some(row) = crate::app::mentions::seat_by_mention(&self.view.roster, target) else {
                    self.post_chat_message(
                        Actor::Gluon,
                        format!("Usage: `/unbench @Quark` (no roster seat matches `{target}`)."),
                        cx,
                    );
                    return true;
                };
                let quota_dir = hadron_lattice::quota::quota_dir(&self.path);
                let id = row.id.clone();
                let display_name = row.display_name.clone().unwrap_or_else(|| row.id.clone());
                self.spawn_background_command_notice(
                    move || {
                        let qid = QuarkId::new(&id);
                        match hadron_lattice::quota::clear_cooldown(&quota_dir, &qid) {
                            Ok(true) => {
                                format!("Unbenched **{display_name}** (`{id}`); cooldown cleared.")
                            }
                            Ok(false) => {
                                format!("**{display_name}** (`{id}`) had no active cooldown.")
                            }
                            Err(err) => format!("Failed to unbench `{id}`: {err}"),
                        }
                    },
                    cx,
                );
                true
            }
            // Name the current (live) session. Appended to the live field, not a
            // sidecar — because `/clear` archives by copying the live field before
            // truncating it, this rides into the archive for free.
            "rename" => {
                let name = args.trim();
                if name.is_empty() {
                    eprintln!("chamber: `/rename` needs a name (e.g. `/rename bugfix-router`)");
                    self.post_chat_message(
                        Actor::Gluon,
                        "Usage: `/rename <session-name>` (e.g. `/rename bugfix-router`)".to_string(),
                        cx,
                    );
                    return true;
                }
                let ev = Event::new(Actor::Human, None, Kind::SessionName { name: name.to_string() });
                self.append_and_reload(ev, cx);
                true
            }
            "resume" => {
                self.handle_resume_command(args, cx);
                true
            }
            "reboot" | "stop" | "kill" => {
                let target = args.trim().trim_start_matches('@');
                if target.is_empty() {
                    eprintln!("chamber: `/{cmd}` requires a target (e.g. `/{cmd} @Quark` or `/{cmd} all`)");
                    self.post_chat_message(
                        Actor::Gluon,
                        format!("Usage: `/{cmd} @Quark` or `/{cmd} all`"),
                        cx,
                    );
                    return true;
                }
                
                let reboots = if target.eq_ignore_ascii_case("all") {
                    crate::model::post_clear_reboots(&self.view.roster)
                } else {
                    // One resolution, shared with `/toggle` (`seat_by_mention`): the old
                    // `.any()`-then-`.find()`-then-`.unwrap()` pair here restated the same
                    // match twice and could only stay correct by accident.
                    match crate::app::mentions::seat_by_mention(&self.view.roster, target) {
                        Some(row) => {
                            vec![Event::new(Actor::Human, Some(QuarkId::new(&row.id)), Kind::Reboot)]
                        }
                        None => {
                            eprintln!("chamber: `/{cmd}` target not found: {target}");
                            self.post_chat_message(
                                Actor::Gluon,
                                format!("chamber: `/{cmd}` target not found: `{target}`"),
                                cx,
                            );
                            vec![]
                        }
                    }
                };

                self.append_events_and_reload(reboots, cx);
                true
            }
            // Re-reads the field rather than asking the daemon directly — the
            // chamber has no live channel into engine state, only the field it
            // both read and just posted the gate's own notice into. See
            // `text::gate_status_body`.
            "gate-status" => {
                let body = crate::text::gate_status_body(
                    &self.events,
                    chrono::Utc::now(),
                    hadron_gluon::merge::GATE_TEST_DEADLINE,
                );
                self.post_chat_message(Actor::Gluon, body, cx);
                true
            }
            // Discard a quark's pending assignment branch instead of waiting minutes
            // for the merge gate. Archive-tags it first (so nothing is ever truly
            // lost), then `git branch -d` — refusing an unmerged branch exactly as
            // `-d` always does. `confirm` is the human's explicit in-chat
            // authorisation the `Branch Deletion Uses -d` invariant asks for before
            // a retry escalates to `-D`. See `vcs::abandon_branch`.
            "abandon" => {
                let (target, rest) = crate::text::split_target(args);
                let confirm = rest.trim().eq_ignore_ascii_case("confirm");
                let Some(target) = target else {
                    eprintln!(
                        "chamber: `/abandon` needs a quark (e.g. `/abandon @Quark`, then \
                         `/abandon @Quark confirm` to force)"
                    );
                    self.post_chat_message(
                        Actor::Gluon,
                        "Usage: `/abandon @Quark` (or `/abandon @Quark confirm` to force-discard unmerged commits)".to_string(),
                        cx,
                    );
                    return true;
                };
                let Some(row) = crate::app::mentions::seat_by_mention(&self.view.roster, target) else {
                    eprintln!("chamber: `/abandon` target not found: {target}");
                    self.post_chat_message(
                        Actor::Gluon,
                        format!("chamber: `/abandon` target not found: `{target}`"),
                        cx,
                    );
                    return true;
                };
                let quark_id = row.id.clone();
                let repo_root = crate::vcs::repo_root_of(&self.path).to_path_buf();
                let wt_path = hadron_gluon::worktree::trees_dir(&repo_root).join(&quark_id);
                self.spawn_background_command_notice(
                    move || {
                        if !wt_path.exists() {
                            return format!("`{quark_id}` has no worktree — nothing to abandon.");
                        }
                        let base = hadron_gluon::worktree::default_branch(&repo_root);
                        match crate::vcs::quark_branch_to_abandon(&repo_root, &wt_path, &quark_id) {
                            Err(msg) => msg,
                            Ok(branch) if branch == base => {
                                format!("`{quark_id}` is sitting on `{base}` itself — refusing to touch the default branch.")
                            }
                            Ok(branch) => crate::vcs::abandon_branch(&repo_root, &wt_path, &branch, confirm),
                        }
                    },
                    cx,
                );
                true
            }
            "preview-rebase" => {
                let (target, _) = crate::text::split_target(args);
                let Some(target) = target else {
                    self.post_chat_message(
                        Actor::Gluon,
                        "Usage: `/preview-rebase @Quark`".to_string(),
                        cx,
                    );
                    return true;
                };
                let Some(row) = crate::app::mentions::seat_by_mention(&self.view.roster, target) else {
                    self.post_chat_message(
                        Actor::Gluon,
                        format!("chamber: `/preview-rebase` target not found: {target}"),
                        cx,
                    );
                    return true;
                };

                let quark_id = row.id.clone();
                let repo_root = crate::vcs::repo_root_of(&self.path).to_path_buf();
                let wt_path = hadron_gluon::worktree::trees_dir(&repo_root).join(&quark_id);

                self.spawn_background_command_notice(
                    move || {
                        if !wt_path.exists() {
                            return format!("`{quark_id}` has no worktree at {}", wt_path.display());
                        }
                        let base = hadron_gluon::worktree::default_branch(&repo_root);
                        let preview = hadron_gluon::merge::preview_rebase(&wt_path, &base);

                        match preview {
                            hadron_gluon::merge::RebasePreview::AlreadyUpToDate => {
                                format!("**Preview Rebase (@{})**: Branch is already up-to-date with `{}` (zero commits behind).", quark_id, base)
                            }
                            hadron_gluon::merge::RebasePreview::Clean { commits_ahead, commits_behind } => {
                                format!("**Preview Rebase (@{})**: Clean rebase onto `{}`! ({} commits ahead, {} commits behind, 0 conflicts)", quark_id, base, commits_ahead, commits_behind)
                            }
                            hadron_gluon::merge::RebasePreview::Conflicts { conflicting_files, .. } => {
                                format!("**Preview Rebase (@{})**: Conflicts detected when rebasing onto `{}`:\n{}", quark_id, base, conflicting_files.iter().map(|f| format!("- `{f}`")).collect::<Vec<_>>().join("\n"))
                            }
                        }
                    },
                    cx,
                );
                true
            }
            "approve" | "deny" => {
                let target = args.trim().trim_start_matches('@');
                let parts: Vec<&str> = target.split_whitespace().collect();
                if parts.is_empty() {
                    let msg = format!("Usage: `/{cmd} @worker`{}", if cmd == "approve" { " or `/approve @worker remember`" } else { "" });
                    eprintln!("chamber: `/approve` or `/deny` requires a worker target");
                    self.post_chat_message(Actor::Gluon, msg, cx);
                    return true;
                }
                let worker_name = parts[0];
                let remember = parts.get(1).map(|s| s.eq_ignore_ascii_case("remember")).unwrap_or(false);
                let approved = cmd == "approve";
                
                let real_id = crate::app::mentions::seat_by_mention(&self.view.roster, worker_name)
                    .map(|r| r.id.clone());
                
                if let Some(worker_id) = real_id {
                    let ev = Event::new(
                        Actor::Human,
                        Some(QuarkId::new(worker_id)),
                        Kind::PermissionGrant { approved, remember },
                    );
                    self.append_and_reload(ev, cx);
                } else {
                    eprintln!("chamber: target worker not found on roster: {worker_name}");
                    self.post_chat_message(
                        Actor::Gluon,
                        format!("chamber: `/{cmd}` target worker not found on roster: `{worker_name}`"),
                        cx,
                    );
                }
                true
            }
            "limit" => {
                let parts: Vec<&str> = args.trim().split_whitespace().collect();
                if parts.is_empty() {
                    eprintln!("chamber: `/limit` usage: `/limit @target 1000000` or `/limit 1000000`");
                    self.post_chat_message(
                        Actor::Gluon,
                        "Usage: `/limit @Quark <tokens>` or `/limit <max_exchanges>`".to_string(),
                        cx,
                    );
                    return true;
                }
                let (target_str, val_str) = if parts.len() == 1 {
                    (None, parts[0])
                } else {
                    (Some(parts[0].trim_start_matches('@')), parts[1])
                };
                let limit_val: u32 = match val_str.parse() {
                    Ok(n) => n,
                    Err(_) => {
                        eprintln!("chamber: invalid limit number: {val_str}");
                        self.post_chat_message(
                            Actor::Gluon,
                            format!("Invalid limit number `{val_str}`. Usage: `/limit @Quark 1000000`"),
                            cx,
                        );
                        return true;
                    }
                };

                if let Some(t) = target_str {
                    let Some(real_id) = crate::app::mentions::seat_by_mention(&self.view.roster, t)
                        .map(|r| r.id.clone())
                    else {
                        eprintln!("chamber: `/limit` target quark not found: {t}");
                        self.post_chat_message(
                            Actor::Gluon,
                            format!("chamber: `/limit` target quark not found: `{t}`"),
                            cx,
                        );
                        return true;
                    };
                    let qid = QuarkId::new(&real_id);
                    let resolved = resolve_team(&self.team, &self.global);
                    if let Some(base) = resolved.get(&qid) {
                        let mut desired = base.clone();
                        desired.energy_limit = Some(limit_val);
                        self.update_seat_config(&qid, &desired, cx);
                    }
                    self.post_chat_message(
                        Actor::Gluon,
                        format!("Energy token limit for `{real_id}` set to `{limit_val}`."),
                        cx,
                    );
                } else {
                    self.team.max_exchanges = Some(limit_val as usize);
                    self.save_repo_team(cx);
                    self.post_chat_message(
                        Actor::Gluon,
                        format!("Team max exchanges limit set to `{limit_val}`."),
                        cx,
                    );
                }
                true
            }
            "reset-energy" => {
                let target = args.trim().trim_start_matches('@');
                let hadron_dir = match self.path.parent() {
                    Some(p) => p.to_path_buf(),
                    None => std::path::PathBuf::from(".hadron"),
                };
                let ledger_path = hadron_lattice::ledger::resolve_sqlite_db_path(&hadron_dir.join("ledger.db"));
                let (reset_label, target_quark_id) = if target.is_empty() || target.eq_ignore_ascii_case("all") {
                    ("all seats".to_string(), None)
                } else {
                    let real_id = crate::app::mentions::seat_by_mention(&self.view.roster, target)
                        .map(|r| r.id.clone())
                        .unwrap_or_else(|| target.to_string());
                    (format!("`{real_id}`"), Some(real_id))
                };
                self.spawn_background_command_notice(
                    move || {
                        reset_energy_ledger(&ledger_path, target_quark_id.as_deref(), &reset_label)
                            .unwrap_or_else(|e| e)
                    },
                    cx,
                );
                true
            }
            // The human has already typed the full lesson — nothing left to interpret,
            // so this writes straight to disk rather than spending a billable turn on
            // it (same reasoning as `/clear`, above). Repo-scoped by default; only the
            // explicit `-global` suffix writes to `~/.hadron` instead of this repo's
            // `.hadron` — never the other way around, per the spec's security boundary.
            "learn" | "learn-global" | "learn-std-model" | "learn-std-model-global" => {
                let text = args.trim();
                if text.is_empty() {
                    eprintln!("chamber: `/{cmd}` needs text (e.g. `/{cmd} always run cargo fmt first`)");
                    self.post_chat_message(
                        Actor::Gluon,
                        format!("Usage: `/{cmd} <lesson text>` (e.g. `/{cmd} always run cargo fmt first`)"),
                        cx,
                    );
                    return true;
                }
                let hadron_dir = if cmd.ends_with("global") {
                    hadron_lattice::user_hadron_dir()
                } else {
                    self.path.parent().map(std::path::Path::to_path_buf)
                };
                let Some(hadron_dir) = hadron_dir else {
                    eprintln!("chamber: `/{cmd}` failed — could not resolve a target directory");
                    self.post_chat_message(
                        Actor::Gluon,
                        format!("`/{cmd}` failed — could not resolve target nucleus directory."),
                        cx,
                    );
                    return true;
                };
                let cmd_owned = cmd.to_string();
                let text_owned = text.to_string();
                let budget_bytes = hadron_gluon::nucleus_status::resolve_budget_bytes(&self.team);
                self.spawn_background_command_notice(
                    move || {
                        learn_into_nucleus(&hadron_dir, &cmd_owned, &text_owned, budget_bytes)
                            .unwrap_or_else(|e| e)
                    },
                    cx,
                );
                true
            }
            "status" => {
                let repo_root = crate::vcs::repo_root_of(&self.path).to_path_buf();
                let target = if args.trim().is_empty() {
                    None
                } else {
                    Some(args.trim().to_string())
                };
                let roster = self.view.roster.clone();
                let global_mode = self.view.global_mode;
                self.spawn_background_command_notice(
                    move || {
                        crate::text::status_body(
                            &roster,
                            global_mode,
                            target.as_deref(),
                            &repo_root,
                        )
                    },
                    cx,
                );
                true
            }
            "mode" => {
                let Some((mode, seat_target)) = crate::text::parse_mode_arg(args) else {
                    eprintln!("chamber: `/mode` usage: `/mode <ask|write|auto|bypass> [@seat]`");
                    self.post_chat_message(
                        Actor::Gluon,
                        format!(
                            "Current global mode: `{:?}`.\nUsage: `/mode <ask|write|auto|bypass> [@seat]`",
                            self.view.global_mode
                        ),
                        cx,
                    );
                    return true;
                };
                if let Some(target) = seat_target {
                    let target_id = crate::app::mentions::seat_by_mention(&self.view.roster, target).map(|r| r.id.clone());
                    if let Some(id) = target_id {
                        self.set_quark_mode(&id, mode, cx);
                    } else {
                        eprintln!("chamber: `/mode` target quark not found: {target}");
                        self.post_chat_message(
                            Actor::Gluon,
                            format!("chamber: `/mode` target quark not found: `{target}`"),
                            cx,
                        );
                    }
                } else {
                    self.append_and_reload(
                        Event::new(Actor::Human, None, Kind::ModeSet { mode }),
                        cx,
                    );
                }
                true
            }
            "whoami" => {
                let repo_root = crate::vcs::repo_root_of(&self.path).to_path_buf();
                let body = crate::text::whoami_body(&self.view.roster, &repo_root, &self.path);
                self.post_chat_message(Actor::Gluon, body, cx);
                true
            }
            "theme" => {
                let current = self.prefs.theme_preset.unwrap_or_default();
                let active_custom = self.prefs.custom_theme.clone();
                let trimmed = args.trim();
                if trimmed.is_empty() {
                    self.spawn_background_command_notice(
                        move || {
                            let custom_themes = theme::load_custom_themes();
                            crate::text::theme_body_with_custom_themes(
                                "",
                                current,
                                active_custom.as_ref().map(|c| (c.id.as_str(), c.name.as_str())),
                                &custom_themes,
                            )
                        },
                        cx,
                    );
                } else if let Some(preset) = crate::config::ThemePreset::from_str(trimmed) {
                    if preset.is_dark() {
                        self.last_dark_preset = preset;
                    }
                    self.prefs.theme_preset = Some(preset);
                    self.prefs.custom_theme = None;
                    Self::apply_theme_and_typography(cx, &self.prefs);
                    self.save_prefs_in_background(cx);
                    self.show_toast(
                        toasts::ToastKind::Success,
                        format!("Theme set to {}", preset.label()),
                        Some(3),
                        cx,
                    );
                    cx.refresh_windows();
                    cx.notify();
                    let body = crate::text::theme_body_with_custom_themes(trimmed, preset, None, &[]);
                    self.post_chat_message(Actor::Gluon, body, cx);
                } else {
                    let trimmed_owned = trimmed.to_string();
                    cx.spawn(async move |this, cx| {
                        let query = trimmed_owned.clone();
                        let (matched, custom_themes) = cx
                            .background_executor()
                            .spawn(async move {
                                let all = theme::load_custom_themes();
                                let matched = all
                                    .iter()
                                    .find(|t| {
                                        t.id.eq_ignore_ascii_case(&query)
                                            || t.name.eq_ignore_ascii_case(&query)
                                    })
                                    .cloned();
                                (matched, all)
                            })
                            .await;
                        let _ = this.update(cx, |chamber, cx| {
                            if let Some(custom) = matched {
                                let name = custom.name.clone();
                                chamber.prefs.custom_theme = Some(custom);
                                chamber.prefs.theme_preset = None;
                                Self::apply_theme_and_typography(cx, &chamber.prefs);
                                chamber.save_prefs_in_background(cx);
                                chamber.show_toast(
                                    toasts::ToastKind::Success,
                                    format!("Custom theme set to {name}"),
                                    Some(3),
                                    cx,
                                );
                                cx.refresh_windows();
                                cx.notify();
                                let body = format!("Theme set to custom **{name}**.");
                                chamber.post_chat_message(Actor::Gluon, body, cx);
                            } else {
                                let body = crate::text::theme_body_with_custom_themes(
                                    &trimmed_owned,
                                    current,
                                    chamber
                                        .prefs
                                        .custom_theme
                                        .as_ref()
                                        .map(|c| (c.id.as_str(), c.name.as_str())),
                                    &custom_themes,
                                );
                                chamber.post_chat_message(Actor::Gluon, body, cx);
                            }
                        });
                    })
                    .detach();
                }
                true
            }
            "stats" => {
                self.chat_tab = ChatTab::Stats;
                cx.notify();
                true
            }
            "eval" => {
                self.handle_eval_command(args, cx);
                true
            }
            "team" => {
                let trimmed = args.trim();
                if trimmed.is_empty() {
                    let body = crate::text::team_body(&self.view.roster);
                    self.post_chat_message(Actor::Gluon, body, cx);
                } else {
                    let msg = format!("@{} {trimmed}", hadron_gluon::router::TEAM_ALIAS);
                    self.post_chat_message(Actor::Human, msg, cx);
                }
                true
            }
            "nucleus" => {
                let repo_root = crate::vcs::repo_root_of(&self.path).to_path_buf();
                let trimmed = args.trim().to_string();
                let budget_bytes = hadron_gluon::nucleus_status::resolve_budget_bytes(&self.team);
                self.spawn_background_command_notice(
                    move || {
                        if trimmed == "sync" {
                            let local_notes_dir =
                                repo_root.join(".hadron").join("nucleus").join("notes");
                            let Some(global_notes_dir) = hadron_lattice::user_hadron_dir()
                                .map(|h| h.join("nucleus").join("notes"))
                            else {
                                return "**Nucleus Global Sync**\n\n- **Error**: Could not resolve user hadron directory (`~/.hadron`).\n".to_string();
                            };
                            let outcome = sync_nucleus_notes(&local_notes_dir, &global_notes_dir);
                            return format_nucleus_sync_report(&outcome);
                        }
                        if let Some(query) = trimmed.strip_prefix("search ") {
                            let query = query.trim();
                            let notes_dir = repo_root.join(".hadron").join("nucleus").join("notes");
                            let scored = search_nucleus_notes(
                                &notes_dir,
                                query,
                                crate::workspace_io::MAX_NUCLEUS_DOC_BYTES,
                            );
                            let mut out = format!("**Nucleus Search for `{query}`**:\n\n");
                            if scored.is_empty() {
                                out.push_str("_No matching nucleus notes found._\n");
                            } else {
                                for (score, slug, desc) in scored.into_iter().take(5) {
                                    out.push_str(&format_nucleus_search_hit(&slug, &desc, score));
                                }
                            }
                            return out;
                        }
                        if let Some(slug) = trimmed.strip_prefix("note ") {
                            let slug = slug.trim();
                            return read_nucleus_note_for_command(&repo_root, slug);
                        }
                        crate::text::nucleus_body(&repo_root, budget_bytes)
                    },
                    cx,
                );
                true
            }
            "health" => {
                let field_path = self.path.clone();
                let repo_root = crate::vcs::repo_root_of(&self.path).to_path_buf();
                self.spawn_background_command_notice(
                    move || gather_health_summary(&field_path, &repo_root),
                    cx,
                );
                true
            }
            "sessions" => {
                self.handle_sessions_command(cx);
                true
            }
            "clear-history" => {
                self.handle_clear_history_command(cx);
                true
            }
            "spend" => {
                let (seat, window) = crate::text::parse_spend_arg(args);
                let resolved_seat = seat.map(|s| {
                    crate::app::mentions::seat_by_mention(&self.view.roster, s)
                        .map(|r| r.id.clone())
                        .unwrap_or_else(|| s.to_string())
                });
                let stats = self.view.stats_for(&self.archived_messages, window, chrono::Utc::now());
                let body = crate::text::spend_body(&stats, window.label(), resolved_seat.as_deref());
                self.post_chat_message(Actor::Gluon, body, cx);
                true
            }
            "budget" => {
                let sub = match crate::text::parse_budget_subcommand(args) {
                    Ok(sub) => sub,
                    Err(msg) => {
                        self.post_chat_message(Actor::Gluon, msg, cx);
                        return true;
                    }
                };
                let spent_usd = hadron_lattice::active_session_cost_usd(&self.events);
                match sub {
                    crate::text::BudgetSubcommand::Status => {
                        let resolved = resolve_team(&self.team, &self.global);
                        let body = crate::text::format_budget_status_notice(
                            resolved.evaluate_session_cost_budget(spent_usd),
                        );
                        self.post_chat_message(Actor::Gluon, body, cx);
                    }
                    crate::text::BudgetSubcommand::SetLimit(usd) => {
                        self.team.max_session_cost_usd = Some(usd);
                        self.save_repo_team(cx);
                        let resolved = resolve_team(&self.team, &self.global);
                        let status = resolved.evaluate_session_cost_budget(spent_usd);
                        let body = format!(
                            "Session cost budget cap set to `${usd:.2}`.\n{}",
                            crate::text::format_budget_status_notice(status)
                        );
                        self.post_chat_message(Actor::Gluon, body, cx);
                        cx.notify();
                    }
                    crate::text::BudgetSubcommand::SetWarningPct(pct) => {
                        self.team.cost_warning_pct = Some(pct);
                        self.save_repo_team(cx);
                        let resolved = resolve_team(&self.team, &self.global);
                        let status = resolved.evaluate_session_cost_budget(spent_usd);
                        let body = format!(
                            "Session cost budget warning threshold set to `{pct}%`.\n{}",
                            crate::text::format_budget_status_notice(status)
                        );
                        self.post_chat_message(Actor::Gluon, body, cx);
                        cx.notify();
                    }
                    crate::text::BudgetSubcommand::Clear => {
                        self.team.max_session_cost_usd = None;
                        self.save_repo_team(cx);
                        let resolved = resolve_team(&self.team, &self.global);
                        let body = if let Some(global_cap) = resolved.effective_max_session_cost_usd() {
                            format!(
                                "Repo session cost budget cap cleared (inherited global `~/.hadron/team.json` cap of `${global_cap:.2}` still applies).\n{}",
                                crate::text::format_budget_status_notice(
                                    resolved.evaluate_session_cost_budget(spent_usd)
                                )
                            )
                        } else {
                            format!(
                                "Session cost budget cap cleared (active session spend: `${spent_usd:.2}`)."
                            )
                        };
                        self.post_chat_message(Actor::Gluon, body, cx);
                        cx.notify();
                    }
                }
                true
            }
            "find" | "search" => {
                // Local only: narrows the Chat list in memory, posts nothing. An empty
                // query clears the filter.
                self.set_chat_filter(args, cx);
                true
            }
            "diff" => {
                let repo_root = crate::vcs::repo_root_of(&self.path).to_path_buf();
                let target = args.trim().trim_start_matches('@').to_string();
                let resolved_id = if target.is_empty() {
                    None
                } else {
                    Some(
                        crate::app::mentions::seat_by_mention(&self.view.roster, &target)
                            .map(|r| r.id.clone())
                            .unwrap_or_else(|| target.clone()),
                    )
                };
                self.spawn_background_command_notice(
                    move || {
                        let (label, diffs) = match resolved_id {
                            None => ("working tree".to_string(), crate::vcs::working_diff(&repo_root)),
                            Some(resolved_id) => {
                                let wt_path = hadron_gluon::worktree::trees_dir(&repo_root).join(&resolved_id);
                                match hadron_gluon::worktree::current_branch(&wt_path) {
                                    Some(branch) => {
                                        let base = hadron_gluon::worktree::default_branch(&repo_root);
                                        let diffs = crate::vcs::branch_diff(&repo_root, &base, &branch);
                                        (branch, diffs)
                                    }
                                    None => {
                                        eprintln!("chamber: `/diff {target}` — no worktree/branch found for that seat");
                                        return format!("No worktree or active branch found for `{resolved_id}`.");
                                    }
                                }
                            }
                        };
                        crate::text::diff_body(&label, diffs.as_deref())
                    },
                    cx,
                );
                true
            }
            "export" => {
                let session_arg = args.trim();
                if !crate::text::is_safe_session_arg(session_arg) {
                    eprintln!("chamber: `/export {session_arg}` — session argument must not contain path separators or `..`");
                    self.post_chat_message(
                        Actor::Gluon,
                        format!("`/export {session_arg}` refused — session argument must not contain path separators or `..`."),
                        cx,
                    );
                    return true;
                }
                let current_messages = if session_arg.is_empty() {
                    Some(self.view.messages.clone())
                } else {
                    None
                };
                if let Some(ref msgs) = current_messages {
                    if msgs.iter().filter(|m| m.is_chat()).count() == 0 {
                        eprintln!("chamber: `/export {session_arg}` — no messages found for `current`");
                        self.post_chat_message(
                            Actor::Gluon,
                            "No chat messages found to export for `current`.".to_string(),
                            cx,
                        );
                        return true;
                    }
                }
                let session_arg = session_arg.to_string();
                let sessions_dir = self.sessions_dir();
                let hadron_dir = self
                    .path
                    .parent()
                    .map(std::path::Path::to_path_buf)
                    .unwrap_or_else(|| std::path::PathBuf::from(".hadron"));
                let timestamp = chrono::Utc::now().format("%Y%m%d%H%M%S").to_string();
                self.spawn_background_command_notice(
                    move || {
                        export_session_markdown(
                            &hadron_dir,
                            &sessions_dir,
                            &session_arg,
                            current_messages.as_deref(),
                            &timestamp,
                        )
                        .unwrap_or_else(|e| e)
                    },
                    cx,
                );
                true
            }
            // `load_skills` globs `*.md` from `.hadron/skills` — writing one
            // validated file there is the entire feature, no registry edit. The
            // WRITE destination is always the sanitized basename inside that
            // directory (`add_skill_filename` for the inline form,
            // `Path::file_name` for the copy form — neither can contain `/` or
            // `..`), regardless of what the human typed or what path they read
            // from, so this cannot write outside `.hadron/skills/`. The READ side
            // (an arbitrary local path in the `@path` form) is intentionally
            // unrestricted — this is the human's own chat box on their own
            // machine, reading a file they could already `cat`.
            "add-skill" => {
                let Some(source) = crate::text::parse_add_skill_args(args) else {
                    eprintln!(
                        "chamber: `/add-skill` needs `@path/to/file.md`, or a name followed by \
                         the file content on the next lines"
                    );
                    self.post_chat_message(
                        Actor::Gluon,
                        "Usage: `/add-skill @path/to/file.md` or `/add-skill <name>` followed by the skill content on the next lines.".to_string(),
                        cx,
                    );
                    return true;
                };
                let repo_root = crate::vcs::repo_root_of(&self.path).to_path_buf();
                self.spawn_background_command_notice(
                    move || add_skill_to_repo(&repo_root, source).unwrap_or_else(|e| e),
                    cx,
                );
                true
            }
            "retry" => {
                let target = args.trim().trim_start_matches('@');
                let found = if target.is_empty() {
                    crate::text::find_retryable_message(&self.view.messages, None)
                } else if let Some(row) = crate::app::mentions::seat_by_mention(&self.view.roster, target) {
                    let mut candidates = vec![row.id.as_str()];
                    if let Some(dn) = row.display_name.as_deref() {
                        candidates.push(dn);
                    }
                    crate::text::find_retryable_message_for_targets(&self.view.messages, &candidates)
                } else {
                    crate::text::find_retryable_message(&self.view.messages, Some(target))
                };
                if let Some(body) = found {
                    self.post_chat_message(Actor::Human, body, cx);
                } else {
                    self.post_chat_message(Actor::Gluon, "No retryable message found.".to_string(), cx);
                }
                true
            }
            "doctor" => {
                let repo_root = crate::vcs::repo_root_of(&self.path).to_path_buf();
                let roster = self.view.roster.clone();
                let ui_font = self
                    .prefs
                    .ui_font_family
                    .as_deref()
                    .unwrap_or(crate::fonts::UI_FAMILY)
                    .to_string();
                let mono_font = self
                    .prefs
                    .mono_font_family
                    .as_deref()
                    .unwrap_or(crate::fonts::MONO_FAMILY)
                    .to_string();
                self.spawn_background_command_notice(
                    move || crate::text::doctor_body_with_fonts(&repo_root, &roster, &ui_font, &mono_font),
                    cx,
                );
                true
            }
            "bridge" => {
                let trimmed = args.trim();
                let is_update = trimmed.eq_ignore_ascii_case("update") || trimmed.eq_ignore_ascii_case("upgrade");
                if is_update {
                    self.post_chat_message(
                        Actor::Gluon,
                        "Starting Antigravity Python bridge dependencies upgrade…".to_string(),
                        cx,
                    );
                    cx.spawn(|this: gpui::WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                        let mut cx = cx.clone();
                        async move {
                            let result = cx
                                .background_spawn(async move {
                                    hadron_gluon::adapter::bridge::materialize_script()?;
                                    hadron_gluon::adapter::bridge::upgrade_venv()
                                })
                                .await;
                            this.update(&mut cx, |this, cx| {
                                let msg = match result {
                                    Ok(m) => {
                                        format!(
                                            "Antigravity bridge dependencies updated successfully (spec v{}):\n- {}",
                                            m.spec_version,
                                            m.installed_packages.join("\n- ")
                                        )
                                    }
                                    Err(e) => {
                                        format!("Antigravity bridge update failed: {e:#}")
                                    }
                                };
                                this.post_chat_message(Actor::Gluon, msg, cx);
                            })
                            .ok();
                        }
                    })
                    .detach();
                } else {
                    self.spawn_background_command_notice(bridge_status_report, cx);
                }
                true
            }
            "cli" => {
                self.handle_cli_command(args, cx);
                true
            }
            "prune" => {
                let mode = match crate::vcs::parse_prune_args(args) {
                    Ok(m) => m,
                    Err(usage) => {
                        self.post_chat_message(Actor::Gluon, usage, cx);
                        return true;
                    }
                };
                let repo_root = crate::vcs::repo_root_of(&self.path).to_path_buf();
                self.spawn_background_command_notice(
                    move || crate::vcs::prune_worktrees_and_branches(&repo_root, mode),
                    cx,
                );
                true
            }
            "git-init" => {
                let repo_root = crate::vcs::repo_root_of(&self.path).to_path_buf();
                let graph_ticket = self.current_graph_load_ticket();
                cx.spawn(async move |this, cx| {
                    let bg_repo = repo_root.clone();
                    let outcome = cx
                        .background_executor()
                        .spawn(async move {
                            match crate::vcs::init_repository(&bg_repo) {
                                Ok(msg) => {
                                    let base = hadron_gluon::worktree::default_branch(&bg_repo);
                                    let branches = crate::vcs::list_branches(&bg_repo, &base);
                                    let remote_branches =
                                        crate::vcs::list_remote_branches(&bg_repo, &base);
                                    let worktrees = crate::vcs::list_worktrees(&bg_repo);
                                    let graph = graph_ticket.load(&bg_repo);
                                    Ok((msg, base, branches, remote_branches, worktrees, graph))
                                }
                                Err(e) => Err(format!("Failed to initialize git repository: {e}")),
                            }
                        })
                        .await;
                    let _ = this.update(cx, |chamber, cx| match outcome {
                        Ok((msg, base, branches, remote_branches, worktrees, graph)) => {
                            if crate::vcs::repo_root_of(&chamber.path) == repo_root {
                                chamber.git_base_branch = base;
                                chamber.git_branches = Some(branches);
                                chamber.git_remote_branches = Some(remote_branches);
                                chamber.git_worktrees = Some(worktrees);
                                chamber.apply_graph_load(graph_ticket, graph);
                            }
                            chamber.post_chat_message(Actor::Gluon, msg, cx);
                        }
                        Err(err_msg) => {
                            chamber.post_chat_message(Actor::Gluon, err_msg, cx);
                        }
                    });
                })
                .detach();
                true
            }
            "git-status" => {
                let repo_root = crate::vcs::repo_root_of(&self.path).to_path_buf();
                self.spawn_background_command_notice(
                    move || {
                        let output = hadron_gluon::snapshot::git(&repo_root, &["status", "--short", "--branch"]);
                        match output {
                            Ok(out) => format!("```text\n{}\n```", out.trim()),
                            Err(e) => format!("Failed to get git status: {e}"),
                        }
                    },
                    cx,
                );
                true
            }
            "git-log" => {
                let repo_root = crate::vcs::repo_root_of(&self.path).to_path_buf();
                let count: usize = args.trim().parse().unwrap_or(5).min(50);
                self.spawn_background_command_notice(
                    move || {
                        let count_str = count.to_string();
                        let output = hadron_gluon::snapshot::git(&repo_root, &["log", "-n", &count_str, "--oneline"]);
                        match output {
                            Ok(out) => format!("### Git Log (Last {count})\n```text\n{}\n```", out.trim()),
                            Err(e) => format!("Failed to get git log: {e}"),
                        }
                    },
                    cx,
                );
                true
            }
            "push" => {
                let repo_root = crate::vcs::repo_root_of(&self.path).to_path_buf();
                let target_arg = args.trim().to_string();
                self.spawn_background_command_notice(
                    move || {
                        let git_args = if target_arg.is_empty() {
                            vec!["push", "origin", "HEAD"]
                        } else {
                            let parts: Vec<&str> = target_arg.split_whitespace().collect();
                            let mut a = vec!["push"];
                            a.extend(parts);
                            a
                        };
                        let output = hadron_gluon::snapshot::git(&repo_root, &git_args);
                        match output {
                            Ok(out) => {
                                let trimmed = out.trim();
                                if trimmed.is_empty() {
                                    "### Git Push Output\nEverything up-to-date".to_string()
                                } else {
                                    format!("### Git Push Output\n```text\n{trimmed}\n```")
                                }
                            }
                            Err(e) => format!("Git push failed: {e}"),
                        }
                    },
                    cx,
                );
                true
            }
            "pr" => {
                let repo_root = crate::vcs::repo_root_of(&self.path).to_path_buf();
                let title_arg = args.trim().to_string();
                self.spawn_background_command_notice(
                    move || {
                        let pr_args = if title_arg.is_empty() {
                            vec!["pr", "create", "--fill"]
                        } else {
                            vec!["pr", "create", "--title", title_arg.as_str(), "--fill"]
                        };
                        let mut cmd = hadron_lattice::wsl::wsl_aware_command(&repo_root, "gh");
                        cmd.args(&pr_args);
                        match hadron_forge::exec::run_bounded(
                            cmd,
                            std::time::Duration::from_secs(30),
                            "gh pr create",
                        ) {
                            Ok(out) => {
                                let stdout = hadron_lattice::wsl::strip_wsl_noise(
                                    &String::from_utf8_lossy(&out.stdout),
                                );
                                let stderr = hadron_lattice::wsl::strip_wsl_noise(
                                    &String::from_utf8_lossy(&out.stderr),
                                );
                                if out.timed_out {
                                    format!("GitHub PR creation timed out:\n```text\n{}\n```", stderr.trim())
                                } else if out.code == Some(0) {
                                    format!("### GitHub PR Created\n{}", stdout.trim())
                                } else {
                                    format!("GitHub PR creation failed:\n```text\n{}\n```", stderr.trim())
                                }
                            }
                            Err(e) => format!("Failed to execute `gh` CLI: {e}. Is `gh` installed?"),
                        }
                    },
                    cx,
                );
                true
            }
            "compact-nucleus" => {
                let repo_root = crate::vcs::repo_root_of(&self.path).to_path_buf();
                let target_arg = args.trim().to_string();
                self.spawn_background_command_notice(
                    move || crate::text::compact_nucleus_index(&repo_root, &target_arg),
                    cx,
                );
                true
            }
            "gate-cancel" => {
                let body = crate::text::gate_cancel_body(&self.events);
                self.post_chat_message(Actor::Gluon, body, cx);
                true
            }
            "revert" => {
                let repo_root = crate::vcs::repo_root_of(&self.path).to_path_buf();
                self.spawn_background_command_notice(
                    move || crate::vcs::revert_last_landed_commit(&repo_root),
                    cx,
                );
                true
            }
            "unabandon" => {
                let repo_root = crate::vcs::repo_root_of(&self.path).to_path_buf();
                let arg = args.trim().to_string();
                self.spawn_background_command_notice(
                    move || crate::vcs::unabandon_branch(&repo_root, &arg),
                    cx,
                );
                true
            }
            "review" => {
                let (named, task) = crate::text::split_target(args);
                let target = named.unwrap_or(hadron_gluon::router::ORCHESTRATOR_ALIAS);
                let body = if task.is_empty() {
                    format!("@{target} /reviewing-work please review the active branch and record verdict.")
                } else {
                    format!("@{target} /reviewing-work please review the active branch: {task}")
                };
                self.post_skill_command_message("reviewing-work", body, cx);
                true
            }
            "replay" => {
                let body = match resolve_replay_target(&self.events, args) {
                    Ok(None) => {
                        self.timeline_scrub = None;
                        self.timeline_pan_end = None;
                        self.timeline_selected = None;
                        self.timeline_inspector_scroll
                            .set_offset(gpui::point(gpui::px(0.0), gpui::px(0.0)));
                        self.right_rail_tab = RightRailTab::Mission;
                        self.mission_subtab = MissionSubtab::Timeline;
                        self.prefs.inspector_collapsed = false;
                        "**Timeline**: jumped to live stream in Mission > Timeline.".to_string()
                    }
                    Ok(Some((matched_id, ts))) => {
                        let now = chrono::Utc::now();
                        let timeline = crate::model::timeline::project_swarm_timeline(
                            &self.events,
                            &self.view.messages,
                            &self.last_gate_activities,
                            now,
                        );
                        if let Some((sel, _)) =
                            timeline.resolve_event_selection(&self.events, ts)
                        {
                            self.set_timeline_selection(sel, ts);
                        } else {
                            self.timeline_selected = None;
                            self.timeline_scrub = Some(ts);
                            self.timeline_inspector_scroll
                                .set_offset(gpui::point(gpui::px(0.0), gpui::px(0.0)));
                        }
                        self.timeline_pan_end = timeline.center_on_ts(self.timeline_zoom, ts, now);
                        self.right_rail_tab = RightRailTab::Mission;
                        self.mission_subtab = MissionSubtab::Timeline;
                        self.prefs.inspector_collapsed = false;
                        format!(
                            "**Timeline**: scrubbed to event `{}` ({}) in Mission > Timeline.",
                            matched_id,
                            ts.format("%Y-%m-%d %H:%M:%S UTC")
                        )
                    }
                    Err(err) => err,
                };
                self.post_chat_message(Actor::Gluon, body, cx);
                true
            }
            "fork-field" => {
                self.handle_fork_field_command(args, cx);
                true
            }
            "clip" => {
                let repo_root = crate::vcs::repo_root_of(&self.path).to_path_buf();
                let args_owned = args.to_string();
                self.spawn_background_command_notice(
                    move || execute_clip_command(&repo_root, &args_owned),
                    cx,
                );
                true
            }
            "template" => {
                self.handle_template_command(args, cx);
                true
            }
            _ => {
                // If it contains a slash, it's probably a path. 
                // Return false to let it pass through as a normal message.
                if cmd.contains('/') {
                    return false;
                }
                // Later we could show a local error message for unknown commands.
                false
            }
        }
    }

    /// Manage scheduled tasks defined in `.hadron/schedules/schedules.json`.
    pub(in crate::app) fn handle_schedule_command(
        &mut self,
        args: &str,
        repo_root: &std::path::Path,
        cx: &mut Context<Self>,
    ) {
        let parts: Vec<&str> = args.split_whitespace().collect();
        let sub = parts.first().copied().unwrap_or("list");
        match sub {
            "settings" | "manage" | "ui" => {
                self.settings_open = true;
                self.set_settings_target_and_reset_scroll(
                    crate::app::providers::SettingsTarget::Schedules,
                );
                cx.notify();
            }
            "run" => match parts.get(1) {
                Some(id) => self.run_scheduled_job(id, repo_root, cx),
                None => self.post_chat_message(Actor::Gluon, "Usage: `/schedule run <id>`".to_string(), cx),
            },
            "skip" => match parts.get(1) {
                Some(id) => self.skip_scheduled_job(id, repo_root, cx),
                None => self.post_chat_message(Actor::Gluon, "Usage: `/schedule skip <id>`".to_string(), cx),
            },
            "list" | "add" | "remove" | "delete" | "rm" | "enable" | "disable" => {
                let repo_owned = repo_root.to_path_buf();
                let args_owned = args.to_string();
                self.spawn_background_command_notice(
                    move || execute_schedule_command(&repo_owned, &args_owned),
                    cx,
                );
            }
            _ => {
                self.post_chat_message(
                    Actor::Gluon,
                    "Usage: `/schedule [list | add <id> <cron> <prompt> | remove <id> | run <id> | skip <id> | enable <id> | disable <id> | settings]`".to_string(),
                    cx,
                );
            }
        }
    }

    /// Optimistically update in-memory project gate rules and persist `.hadron/rules.json`
    /// atomically off the UI thread, serialized through [`RULES_SAVE_COORDINATOR`].
    pub(in crate::app) fn save_project_rules_in_background(
        &mut self,
        next: hadron_lattice::gate_rules::ProjectRulesFile,
        status_ok: Option<String>,
        cx: &mut Context<Self>,
    ) {
        self.cached_project_rules = next.clone();
        self.cached_project_rules_error = None;
        if let Some(ref msg) = status_ok {
            self.settings_rule_status_msg = Some((true, msg.clone()));
        }
        cx.notify();

        let root = crate::vcs::repo_root_of(&self.path).to_path_buf();
        let (generation, flight_guard) = RULES_SAVE_COORDINATOR.begin_optimistic_save();
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    let _guard = flight_guard;
                    RULES_SAVE_COORDINATOR.save_if_latest(generation, || {
                        hadron_lattice::gate_rules::save_project_rules(&root, &next)
                            .map_err(std::io::Error::other)
                    })
                })
                .await;
            match res {
                Ok(true) => {}
                Ok(false) => {
                    // Superseded by a newer save (e.g. a concurrent `/rules` command): if no
                    // newer optimistic save is still in flight, reconcile UI state from disk.
                    if !RULES_SAVE_COORDINATOR.has_in_flight() {
                        let _ = this.update(cx, |chamber, cx| {
                            chamber.refresh_project_rules_in_background(cx);
                        });
                    }
                }
                Err(e) => {
                    let _ = this.update(cx, |chamber, cx| {
                        let msg = format!("Failed to save .hadron/rules.json: {e}");
                        chamber.settings_rule_status_msg = Some((false, msg.clone()));
                        chamber.show_toast(toasts::ToastKind::Error, msg, Some(6), cx);
                        chamber.refresh_project_rules_in_background(cx);
                        cx.notify();
                    });
                }
            }
        })
        .detach();
    }

    /// Manage declarative merge-gate rules defined in `.hadron/rules.json` from the Chat Input Area.
    pub(in crate::app) fn handle_rules_command(
        &mut self,
        args: &str,
        repo_root: &std::path::Path,
        cx: &mut Context<Self>,
    ) {
        match crate::text::parse_rules_subcommand(args) {
            Err(err) => {
                self.post_chat_message(Actor::Gluon, err, cx);
            }
            Ok(crate::text::RulesSubcommand::Settings) => {
                self.settings_open = true;
                self.set_settings_target_and_reset_scroll(
                    crate::app::providers::SettingsTarget::GateRules,
                );
                self.refresh_project_rules_in_background(cx);
                self.refresh_git_hooks_in_background(cx);
                cx.notify();
            }
            Ok(_) => {
                let repo_owned = repo_root.to_path_buf();
                let args_owned = args.to_string();
                cx.spawn(async move |this, cx| {
                    let (msg, updated) = cx
                        .background_executor()
                        .spawn(async move {
                            execute_rules_command_with_lane(
                                &repo_owned,
                                &args_owned,
                                &RULES_SAVE_COORDINATOR,
                            )
                        })
                        .await;
                    let _ = this.update(cx, |chamber, cx| {
                        if let Some((applied_epoch, file)) = updated {
                            if RULES_SAVE_COORDINATOR.should_apply_snapshot(applied_epoch) {
                                chamber.cached_project_rules = file;
                                chamber.cached_project_rules_error = None;
                            }
                        }
                        chamber.post_chat_message(Actor::Gluon, msg, cx);
                        cx.notify();
                    });
                })
                .detach();
            }
        }
    }

    fn handle_quark_notebook_command(
        &mut self,
        field: NotebookFieldKind,
        args: &str,
        cx: &mut Context<Self>,
    ) {
        let parsed = match field {
            NotebookFieldKind::Note => crate::text::parse_note_command(args),
            NotebookFieldKind::Mood => crate::text::parse_mood_command(args),
        };
        let parsed = match parsed {
            Ok(parsed) => parsed,
            Err(usage) => {
                self.post_chat_message(Actor::Gluon, usage, cx);
                return;
            }
        };

        let Some(row) = crate::app::mentions::seat_by_mention(&self.view.roster, &parsed.target)
        else {
            let safe_target = crate::text::sanitize_cli_code_token(&parsed.target);
            let usage = match field {
                NotebookFieldKind::Note => "`/note @Quark [text | clear]`",
                NotebookFieldKind::Mood => "`/mood @Quark [mood | clear]`",
            };
            self.post_chat_message(
                Actor::Gluon,
                format!("Usage: {usage} (no roster seat matches `{safe_target}`)."),
                cx,
            );
            return;
        };

        let quark_id = row.id.clone();
        let display_name = self.resolve_identity(&quark_id).name;

        if matches!(parsed.action, crate::text::QuarkNotebookAction::Show) {
            let notice = format_notebook_show_notice(
                field,
                &display_name,
                &quark_id,
                self.quark_notebooks.get(&quark_id),
            );
            self.post_chat_message(Actor::Gluon, notice, cx);
            return;
        }

        if let Err(err) = hadron_lattice::quark_state::sanitize_state_key(&quark_id) {
            self.post_chat_message(
                Actor::Gluon,
                format!("Cannot update notebook for invalid seat id: {err}"),
                cx,
            );
            return;
        }

        let previous = self.quark_notebooks.get(&quark_id).cloned();
        let next = apply_notebook_update(previous.as_ref(), &quark_id, field, &parsed.action);

        // Optimistically update in-memory notebook map on the UI thread (zero disk I/O).
        match &next {
            Some(nb) => {
                self.quark_notebooks.insert(quark_id.clone(), nb.clone());
            }
            None => {
                self.quark_notebooks.remove(&quark_id);
            }
        }
        cx.notify();

        let hadron_dir = hadron_lattice::hadron_dir_of(&self.path);
        let bg_quark_id = quark_id.clone();
        let bg_next = next.clone();
        let notice_text = format_notebook_mutation_notice(
            field,
            &display_name,
            &quark_id,
            &parsed.action,
            next.as_ref(),
        );
        let action_label = match field {
            NotebookFieldKind::Note => "notebook",
            NotebookFieldKind::Mood => "mood",
        };

        cx.spawn(async move |this, cx| {
            let persist_res = cx
                .background_executor()
                .spawn(async move {
                    match bg_next {
                        Some(nb) => {
                            hadron_lattice::quark_state::save_quark_notebook(&hadron_dir, &nb)
                        }
                        None => hadron_lattice::quark_state::clear_quark_notebook(
                            &hadron_dir,
                            &bg_quark_id,
                        ),
                    }
                })
                .await;
            let _ = this.update(cx, |chamber, cx| match persist_res {
                Ok(()) => {
                    chamber.post_chat_message(Actor::Gluon, notice_text, cx);
                }
                Err(err) => {
                    match previous {
                        Some(prev) => {
                            chamber.quark_notebooks.insert(quark_id.clone(), prev);
                        }
                        None => {
                            chamber.quark_notebooks.remove(&quark_id);
                        }
                    }
                    chamber.show_toast(
                        ToastKind::Error,
                        format!("Failed to save {action_label}: {err}"),
                        Some(4),
                        cx,
                    );
                    chamber.post_chat_message(
                        Actor::Gluon,
                        format!("Failed to persist {action_label} for `{quark_id}`: {err}"),
                        cx,
                    );
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Run a scheduled job immediately by ID on the background executor.
    pub(in crate::app) fn run_scheduled_job(&mut self, id: &str, repo_root: &std::path::Path, cx: &mut Context<Self>) {
        let id_owned = id.to_string();
        let repo_owned = repo_root.to_path_buf();
        cx.spawn(async move |this, cx| {
            let outcome = cx
                .background_executor()
                .spawn(async move { execute_run_scheduled_job(&repo_owned, &id_owned) })
                .await;
            let _ = this.update(cx, |chamber, cx| {
                if let Some(ref ran_id) = outcome.cleared_overdue_id {
                    chamber.overdue_schedule_jobs.retain(|(jid, _, _, _)| jid != ran_id);
                }
                chamber.post_chat_message(Actor::Gluon, outcome.message, cx);
            });
        })
        .detach();
    }

    /// Skip an overdue scheduled job for the current window on the background executor.
    pub(in crate::app) fn skip_scheduled_job(&mut self, id: &str, repo_root: &std::path::Path, cx: &mut Context<Self>) {
        let id_owned = id.to_string();
        let repo_owned = repo_root.to_path_buf();
        cx.spawn(async move |this, cx| {
            let outcome = cx
                .background_executor()
                .spawn(async move { execute_skip_scheduled_job(&repo_owned, &id_owned) })
                .await;
            let _ = this.update(cx, |chamber, cx| {
                if let Some(ref skipped_id) = outcome.cleared_overdue_id {
                    chamber.overdue_schedule_jobs.retain(|(jid, _, _, _)| jid != skipped_id);
                }
                chamber.post_chat_message(Actor::Gluon, outcome.message, cx);
            });
        })
        .detach();
    }

    fn resolve_cli_command_targets(
        &mut self,
        target: Option<&str>,
        require_adopted_for_all: bool,
        cx: &mut Context<Self>,
    ) -> Option<Vec<(String, String, hadron_lattice::CliSpec)>> {
        let resolved = resolve_team(&self.team, &self.global);
        if let Some(raw_target) = target {
            let Some(row) = crate::app::mentions::seat_by_mention(&self.view.roster, raw_target)
            else {
                let safe = crate::text::sanitize_cli_code_token(raw_target);
                self.post_chat_message(
                    Actor::Gluon,
                    format!("CLI Quark check: quark `{safe}` not found in the roster."),
                    cx,
                );
                return None;
            };
            let display_name = self.resolve_identity(&row.id).name;
            let qid = QuarkId::new(&row.id);
            let spec_opt = resolved
                .get(&qid)
                .or_else(|| self.global.get(&qid))
                .and_then(crate::app::settings::effective_cli_spec_for_seat);
            let Some(spec) = spec_opt else {
                let safe_name = crate::text::sanitize_cli_code_token(&display_name);
                let safe_id = crate::text::sanitize_cli_code_token(&row.id);
                self.post_chat_message(
                    Actor::Gluon,
                    format!("`{safe_name}` (`{safe_id}`) does not use a CLI transport."),
                    cx,
                );
                return None;
            };
            return Some(vec![(row.id.clone(), display_name, spec)]);
        }

        let collect = |only_adopted: bool| -> Vec<(String, String, hadron_lattice::CliSpec)> {
            let mut out = Vec::new();
            for row in &self.view.roster {
                if only_adopted && !row.adopted {
                    continue;
                }
                let qid = QuarkId::new(&row.id);
                if let Some(spec) = resolved
                    .get(&qid)
                    .or_else(|| self.global.get(&qid))
                    .and_then(crate::app::settings::effective_cli_spec_for_seat)
                {
                    let display_name = self.resolve_identity(&row.id).name;
                    out.push((row.id.clone(), display_name, spec));
                }
            }
            out.sort_by(|a, b| {
                a.1.to_lowercase()
                    .cmp(&b.1.to_lowercase())
                    .then_with(|| a.0.to_lowercase().cmp(&b.0.to_lowercase()))
            });
            out
        };

        let mut targets = collect(true);
        if targets.is_empty() && !require_adopted_for_all {
            targets = collect(false);
        }
        if targets.is_empty() {
            let msg = if require_adopted_for_all {
                "CLI Quark Binary Updates: no adopted CLI quarks found (pass `@Quark` explicitly to update a catalogue entry).".to_string()
            } else {
                "CLI Quark Binary Versions: no CLI quarks configured in the roster.".to_string()
            };
            self.post_chat_message(Actor::Gluon, msg, cx);
            return None;
        }
        Some(targets)
    }

    pub(in crate::app) fn handle_cli_command(&mut self, args: &str, cx: &mut Context<Self>) {
        let sub = match crate::text::parse_cli_subcommand(args) {
            Ok(parsed) => parsed,
            Err(usage) => {
                self.post_chat_message(Actor::Gluon, usage, cx);
                return;
            }
        };

        let work_dir = hadron_lattice::repo_root_of(&self.path).to_path_buf();
        match sub {
            crate::text::CliSubcommand::Status { target } => {
                let Some(targets) = self.resolve_cli_command_targets(target.as_deref(), false, cx)
                else {
                    return;
                };
                let mut to_probe = Vec::new();
                let mut skipped = Vec::new();
                for (id, name, spec) in targets {
                    if crate::app::settings::begin_cli_version_probe(&mut self.cli_version_probes, &id) {
                        to_probe.push((id, name, spec));
                    } else {
                        skipped.push((id, name));
                    }
                }
                if to_probe.is_empty() {
                    let labels: Vec<String> = skipped
                        .iter()
                        .map(|(id, name)| {
                            format!(
                                "`{}` (`{}`)",
                                crate::text::sanitize_cli_code_token(name),
                                crate::text::sanitize_cli_code_token(id)
                            )
                        })
                        .collect();
                    self.post_chat_message(
                        Actor::Gluon,
                        format!(
                            "CLI version check or update is already in progress for {}.",
                            labels.join(", ")
                        ),
                        cx,
                    );
                    return;
                }
                cx.notify();
                cx.spawn(async move |this, cx| {
                    let results = cx
                        .background_executor()
                        .spawn(async move { probe_cli_targets_concurrent(to_probe, &work_dir) })
                        .await;
                    let _ = this.update(cx, |chamber, cx| {
                        for (id, _, report) in &results {
                            crate::app::settings::finish_cli_version_probe(
                                &mut chamber.cli_version_probes,
                                id,
                                report.clone(),
                            );
                        }
                        let rows: Vec<crate::text::CliStatusNoticeRow<'_>> = results
                            .iter()
                            .map(|(id, name, report)| crate::text::CliStatusNoticeRow {
                                display_name: name.as_str(),
                                seat_id: id.as_str(),
                                report,
                            })
                            .collect();
                        let mut body = crate::text::format_cli_status_notice(&rows);
                        if !skipped.is_empty() {
                            let labels: Vec<String> = skipped
                                .iter()
                                .map(|(id, name)| {
                                    format!(
                                        "`{}` (`{}`)",
                                        crate::text::sanitize_cli_code_token(name),
                                        crate::text::sanitize_cli_code_token(id)
                                    )
                                })
                                .collect();
                            body.push_str(&format!(
                                "\nSkipped (probe/update already in progress): {}",
                                labels.join(", ")
                            ));
                        }
                        chamber.post_chat_message(Actor::Gluon, body, cx);
                    });
                })
                .detach();
            }
            crate::text::CliSubcommand::Update { target, .. } => {
                let Some(targets) = self.resolve_cli_command_targets(target.as_deref(), true, cx)
                else {
                    return;
                };
                let mut to_update = Vec::new();
                let mut skipped = Vec::new();
                for (id, name, spec) in targets {
                    if crate::app::settings::begin_cli_update(&mut self.cli_version_probes, &id) {
                        to_update.push((id, name, spec));
                    } else {
                        skipped.push((id, name));
                    }
                }
                if to_update.is_empty() {
                    self.post_chat_message(
                        Actor::Gluon,
                        "CLI update or version check is already in progress for the requested quark(s).".to_string(),
                        cx,
                    );
                    return;
                }
                let starting_labels: Vec<String> = to_update
                    .iter()
                    .map(|(id, name, _)| {
                        format!(
                            "`{}` (`{}`)",
                            crate::text::sanitize_cli_code_token(name),
                            crate::text::sanitize_cli_code_token(id)
                        )
                    })
                    .collect();
                self.post_chat_message(
                    Actor::Gluon,
                    format!("Starting CLI binary update for {}…", starting_labels.join(", ")),
                    cx,
                );
                cx.spawn(async move |this, cx| {
                    let results = cx
                        .background_executor()
                        .spawn(async move {
                            to_update
                                .into_iter()
                                .map(|(id, name, spec)| {
                                    let res = hadron_gluon::adapter::cli_version::run_cli_update(
                                        &spec,
                                        &work_dir,
                                    );
                                    (id, name, res)
                                })
                                .collect::<Vec<_>>()
                        })
                        .await;
                    let _ = this.update(cx, |chamber, cx| {
                        for (id, _, res) in &results {
                            crate::app::settings::finish_cli_update(
                                &mut chamber.cli_version_probes,
                                id,
                                res,
                            );
                            if res.ok
                                && (matches!(&chamber.settings_target, crate::app::providers::SettingsTarget::Quark(s) if s == id)
                                    || chamber.info_panel.as_deref() == Some(id.as_str()))
                            {
                                chamber.start_acp_model_probe(id, cx);
                            }
                        }
                        let rows: Vec<crate::text::CliUpdateNoticeRow<'_>> = results
                            .iter()
                            .map(|(id, name, result)| crate::text::CliUpdateNoticeRow {
                                display_name: name.as_str(),
                                seat_id: id.as_str(),
                                result,
                            })
                            .collect();
                        let mut body = crate::text::format_cli_update_notice(&rows);
                        if !skipped.is_empty() {
                            let labels: Vec<String> = skipped
                                .iter()
                                .map(|(id, name)| {
                                    format!(
                                        "`{}` (`{}`)",
                                        crate::text::sanitize_cli_code_token(name),
                                        crate::text::sanitize_cli_code_token(id)
                                    )
                                })
                                .collect();
                            body.push_str(&format!(
                                "\nSkipped (probe/update already in progress): {}",
                                labels.join(", ")
                            ));
                        }
                        chamber.post_chat_message(Actor::Gluon, body, cx);
                    });
                })
                .detach();
            }
        }
    }
}

/// Score markdown notes in `notes_dir` against `query`, bounding every note read to
/// `max_note_bytes` via SSOT `read_bounded_utf8` so oversized files are skipped cleanly.
fn search_nucleus_notes(
    notes_dir: &std::path::Path,
    query: &str,
    max_note_bytes: usize,
) -> Vec<(f32, String, String)> {
    let terms: Vec<String> = query
        .split(|c: char| !c.is_alphanumeric() && c != '-' && c != '_')
        .filter(|t| t.len() >= 2)
        .map(|t| t.to_ascii_lowercase())
        .collect();
    let mut scored: Vec<(f32, String, String)> = Vec::new();
    if !terms.is_empty() {
        if let Ok(rd) = std::fs::read_dir(notes_dir) {
            for e in rd.flatten() {
                let path = e.path();
                if path.extension().and_then(|s| s.to_str()) != Some("md") {
                    continue;
                }
                let slug = path
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or_default()
                    .to_string();
                let Ok(content) =
                    hadron_lattice::json_store::read_bounded_utf8(&path, max_note_bytes)
                else {
                    continue;
                };
                let desc = content
                    .lines()
                    .find_map(|l| l.trim().strip_prefix("description:"))
                    .map(|d| d.trim().trim_matches('"').trim_matches('\'').to_string())
                    .unwrap_or_else(|| slug.clone());
                let slug_l = slug.to_ascii_lowercase();
                let desc_l = desc.to_ascii_lowercase();
                let body_l = content.to_ascii_lowercase();
                let mut score = 0.0f32;
                for term in &terms {
                    if slug_l.contains(term) {
                        score += 3.0;
                    }
                    if desc_l.contains(term) {
                        score += 2.0;
                    }
                    let body_hits = body_l.matches(term.as_str()).count();
                    if body_hits > 0 {
                        score += (body_hits.min(5) as f32) * 0.5;
                    }
                }
                if score > 0.0 {
                    scored.push((score, slug, desc));
                }
            }
        }
    }
    scored.sort_by(|a, b| {
        b.0.partial_cmp(&a.0)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| a.1.cmp(&b.1))
    });
    scored
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NotebookFieldKind {
    Note,
    Mood,
}

/// Pure in-memory transition for `/note` and `/mood` mutations. Returns `None` when
/// the resulting notebook has neither note nor mood content so the caller deletes the file.
fn apply_notebook_update(
    existing: Option<&hadron_lattice::quark_state::QuarkNotebook>,
    quark_id: &str,
    field: NotebookFieldKind,
    action: &crate::text::QuarkNotebookAction,
) -> Option<hadron_lattice::quark_state::QuarkNotebook> {
    let mut note = existing.map(|nb| nb.note.clone()).unwrap_or_default();
    let mut mood = existing.and_then(|nb| nb.mood.clone());

    match (field, action) {
        (_, crate::text::QuarkNotebookAction::Show) => {}
        (NotebookFieldKind::Note, crate::text::QuarkNotebookAction::Clear) => {
            note.clear();
        }
        (NotebookFieldKind::Note, crate::text::QuarkNotebookAction::Set(val)) => {
            note = hadron_lattice::quark_state::sanitize_notebook_note(val);
        }
        (NotebookFieldKind::Mood, crate::text::QuarkNotebookAction::Clear) => {
            mood = None;
        }
        (NotebookFieldKind::Mood, crate::text::QuarkNotebookAction::Set(val)) => {
            mood = hadron_lattice::quark_state::sanitize_notebook_mood(Some(val));
        }
    }

    let candidate = hadron_lattice::quark_state::QuarkNotebook::new(quark_id, note, mood);
    if candidate.is_empty() {
        None
    } else {
        Some(candidate)
    }
}

/// Wrap arbitrary notebook text inside a markdown text fence wider than any backtick run
/// in `body`, preventing fence breakout and ensuring no line outside a fence begins with `@`
/// (preserving the "Printing Without Waking the Swarm" invariant).
fn markdown_text_fence(body: &str) -> String {
    let mut max_run = 0usize;
    let mut current = 0usize;
    for ch in body.chars() {
        if ch == '`' {
            current += 1;
            max_run = max_run.max(current);
        } else {
            current = 0;
        }
    }
    let fence = "`".repeat(max_run.max(2) + 1);
    format!("{fence}text\n{body}\n{fence}")
}

fn format_notebook_show_notice(
    field: NotebookFieldKind,
    display_name: &str,
    quark_id: &str,
    notebook: Option<&hadron_lattice::quark_state::QuarkNotebook>,
) -> String {
    let safe_name = crate::text::sanitize_cli_code_token(display_name);
    let safe_id = crate::text::sanitize_cli_code_token(quark_id);
    match field {
        NotebookFieldKind::Note => {
            let note = notebook
                .map(|nb| nb.note.trim())
                .filter(|s| !s.is_empty());
            let mood_suffix = notebook
                .and_then(|nb| nb.mood.as_deref())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|m| format!(" (mood: `{}`)", crate::text::sanitize_cli_code_token(m)))
                .unwrap_or_default();
            match note {
                Some(text) => format!(
                    "Notebook for `{safe_name}` (`{safe_id}`){mood_suffix}:\n{}",
                    markdown_text_fence(text)
                ),
                None => format!("Notebook for `{safe_name}` (`{safe_id}`){mood_suffix}: _(empty)_"),
            }
        }
        NotebookFieldKind::Mood => {
            let mood = notebook
                .and_then(|nb| nb.mood.as_deref())
                .map(str::trim)
                .filter(|s| !s.is_empty());
            match mood {
                Some(m) => format!(
                    "Mood for `{safe_name}` (`{safe_id}`): `{}`",
                    crate::text::sanitize_cli_code_token(m)
                ),
                None => format!("Mood for `{safe_name}` (`{safe_id}`): _(none)_"),
            }
        }
    }
}

fn format_notebook_mutation_notice(
    field: NotebookFieldKind,
    display_name: &str,
    quark_id: &str,
    action: &crate::text::QuarkNotebookAction,
    next: Option<&hadron_lattice::quark_state::QuarkNotebook>,
) -> String {
    let safe_name = crate::text::sanitize_cli_code_token(display_name);
    let safe_id = crate::text::sanitize_cli_code_token(quark_id);
    match (field, action) {
        (NotebookFieldKind::Note, crate::text::QuarkNotebookAction::Clear) => {
            format!("Cleared notebook for `{safe_name}` (`{safe_id}`).")
        }
        (NotebookFieldKind::Note, crate::text::QuarkNotebookAction::Set(_)) => {
            match next.map(|nb| nb.note.trim()).filter(|s| !s.is_empty()) {
                Some(text) => format!(
                    "Updated notebook for `{safe_name}` (`{safe_id}`):\n{}",
                    markdown_text_fence(text)
                ),
                None => format!("Cleared notebook for `{safe_name}` (`{safe_id}`)."),
            }
        }
        (NotebookFieldKind::Mood, crate::text::QuarkNotebookAction::Clear) => {
            format!("Cleared mood for `{safe_name}` (`{safe_id}`).")
        }
        (NotebookFieldKind::Mood, crate::text::QuarkNotebookAction::Set(_)) => {
            match next
                .and_then(|nb| nb.mood.as_deref())
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                Some(mood) => format!(
                    "Updated mood for `{safe_name}` (`{safe_id}`) to `{}`.",
                    crate::text::sanitize_cli_code_token(mood)
                ),
                None => format!("Cleared mood for `{safe_name}` (`{safe_id}`)."),
            }
        }
        (_, crate::text::QuarkNotebookAction::Show) => {
            format_notebook_show_notice(field, display_name, quark_id, next)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn apply_notebook_update_preserves_other_field_and_deletes_when_both_empty() {
        let initial = apply_notebook_update(
            None,
            "worker",
            NotebookFieldKind::Note,
            &crate::text::QuarkNotebookAction::Set("focus on tests".to_string()),
        )
        .expect("note set creates notebook");
        assert_eq!(initial.note, "focus on tests");
        assert_eq!(initial.mood, None);

        let with_mood = apply_notebook_update(
            Some(&initial),
            "worker",
            NotebookFieldKind::Mood,
            &crate::text::QuarkNotebookAction::Set("energized".to_string()),
        )
        .expect("mood set preserves existing note");
        assert_eq!(with_mood.note, "focus on tests");
        assert_eq!(with_mood.mood.as_deref(), Some("energized"));

        let note_cleared = apply_notebook_update(
            Some(&with_mood),
            "worker",
            NotebookFieldKind::Note,
            &crate::text::QuarkNotebookAction::Clear,
        )
        .expect("clearing note preserves mood");
        assert!(note_cleared.note.is_empty());
        assert_eq!(note_cleared.mood.as_deref(), Some("energized"));

        let both_cleared = apply_notebook_update(
            Some(&note_cleared),
            "worker",
            NotebookFieldKind::Mood,
            &crate::text::QuarkNotebookAction::Clear,
        );
        assert!(both_cleared.is_none(), "clearing last field deletes notebook");
    }

    #[test]
    fn notebook_notices_never_emit_unquoted_line_start_mentions() {
        let nb = hadron_lattice::quark_state::QuarkNotebook::new(
            "worker",
            "@orchestrator do not wake\n```rust\n@worker\n```",
            Some("@peer hyped".to_string()),
        );
        let note_notice = format_notebook_show_notice(
            NotebookFieldKind::Note,
            "@Worker",
            "worker",
            Some(&nb),
        );
        assert!(
            crate::text::line_start_mentions(&note_notice).is_empty(),
            "note notice must never wake the swarm: {note_notice}"
        );
        let mood_notice = format_notebook_mutation_notice(
            NotebookFieldKind::Mood,
            "@Worker",
            "worker",
            &crate::text::QuarkNotebookAction::Set("@peer hyped".to_string()),
            Some(&nb),
        );
        assert!(
            crate::text::line_start_mentions(&mood_notice).is_empty(),
            "mood notice must never wake the swarm: {mood_notice}"
        );
    }

    #[test]
    fn search_nucleus_notes_skips_oversized_notes_and_matches_bounded_notes() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("valid-note.md"),
            "---\ndescription: bounded reader lesson\n---\nAlways bound reads.\n",
        )
        .unwrap();
        let huge = format!("---\ndescription: bounded reader huge\n---\n{}", "a".repeat(256));
        std::fs::write(dir.path().join("oversized-note.md"), huge).unwrap();

        let hits = search_nucleus_notes(dir.path(), "bounded reader", 128);
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].1, "valid-note");
        assert_eq!(hits[0].2, "bounded reader lesson");
    }
}
