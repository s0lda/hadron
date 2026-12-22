use std::path::Path;
use super::*;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct ScheduleSnapshot {
    pub(super) registry: hadron_lattice::ScheduleRegistry,
    pub(super) due_statuses: std::collections::HashMap<String, hadron_lattice::DueStatus>,
    pub(super) overdue_jobs: Vec<(String, String, String, String)>,
}

#[derive(Debug, Clone)]
pub(super) struct WorkspaceScan {
    pub(super) files: Vec<(String, bool)>,
    pub(super) git_ready: bool,
    pub(super) base_branch: String,
    pub(super) schedule_snapshot: ScheduleSnapshot,
    pub(super) artifacts: Vec<hadron_lattice::artifacts::ArtifactMeta>,
    pub(super) git_statuses: std::collections::HashMap<String, crate::vcs::GitStatus>,
    pub(super) working_diff: Option<Vec<crate::vcs::FileDiff>>,
    pub(super) git_branch_fingerprint: Option<String>,
    pub(super) git_branches: Option<Vec<crate::vcs::BranchInfo>>,
    pub(super) git_remote_branches: Option<Vec<crate::vcs::BranchInfo>>,
    pub(super) git_worktrees: Option<Vec<crate::vcs::WorktreeInfo>>,
    /// A fresh `git log --graph` walk, tagged with the load ticket it was walked for.
    pub(super) git_log_graph: Option<(crate::app::GraphLoadTicket, String)>,
    pub(super) selected_branch_diff: Option<(String, Option<Vec<crate::vcs::FileDiff>>)>,
    pub(super) repo_health: Option<hadron_gatekeeper::RepoHealthReport>,
    pub(super) remote_tracking: Option<crate::vcs::RemoteTrackingInfo>,
    pub(super) plan_paths: Vec<(std::time::SystemTime, String)>,
    pub(super) active_plan_content: Option<(String, String)>,
    pub(super) plan_landed_commits: std::collections::HashSet<String>,
    pub(super) nucleus_docs: (Option<String>, Option<String>, Option<String>),
    pub(super) nucleus_fingerprint: u64,
    pub(super) dream_summary: Option<hadron_lattice::dream::DreamSummary>,
    pub(super) wslconfig_advisory: Option<hadron_lattice::wsl::WslConfigAdvisory>,
    pub(super) auto_test_max_threads: usize,
    pub(super) display_env: crate::sys::DisplayEnvironment,
    pub(super) sandbox_platform: hadron_gatekeeper::SandboxPlatform,
    pub(super) project_rules_epoch: u64,
    pub(super) project_rules: Result<hadron_lattice::gate_rules::ProjectRulesFile, String>,
}

/// Resolve the repository's default base branch off the UI thread, falling back
/// to `"main"` when the workspace is not yet an initialized git repository.
pub(super) fn resolve_base_branch(repo_root: &Path, git_ready: bool) -> String {
    if git_ready {
        hadron_gluon::worktree::default_branch(repo_root)
    } else {
        "main".to_string()
    }
}

/// Resolve which commit hashes referenced by an active plan have landed in `base_branch`.
/// Runs off the UI thread (in `WorkspaceScan::gather`, `refresh_mission_plan`, or `Chamber::new`).
pub(super) fn collect_plan_landed_commits(
    repo_root: &Path,
    content: &str,
    base_branch: &str,
) -> std::collections::HashSet<String> {
    let mut candidates = crate::app::mentions::collect_plan_commit_hashes(content);
    let graph = hadron_lattice::task_graph::TaskGraph::parse_from_markdown(content);
    for task in &graph.tasks {
        if let Some(ref hash) = task.commit_hash {
            candidates.insert(hash.clone());
        }
    }
    candidates
        .into_iter()
        .filter(|hash| crate::vcs::is_commit_merged(repo_root, hash, base_branch))
        .collect()
}

pub(super) fn gather_dream_summary(
    repo_root: &Path,
) -> Option<hadron_lattice::dream::DreamSummary> {
    let nucleus_dir = repo_root.join(".hadron").join("nucleus");
    hadron_lattice::dream::load_dream_summary(&nucleus_dir)
        .ok()
        .flatten()
}

pub(super) fn gather_schedule_snapshot(repo_root: &std::path::Path) -> ScheduleSnapshot {
    if !hadron_lattice::ScheduleRegistry::schedules_file(repo_root).is_file() {
        return ScheduleSnapshot::default();
    }
    let Ok(reg) = hadron_lattice::ScheduleRegistry::load(repo_root) else {
        return ScheduleSnapshot::default();
    };
    let now = chrono::Utc::now();
    let evaluations = reg.evaluate_due_jobs(repo_root, now, 3600);
    let mut due_statuses = std::collections::HashMap::with_capacity(evaluations.len());
    let mut overdue_jobs = Vec::new();
    for (idx, status) in evaluations {
        let job = &reg.jobs[idx];
        if let hadron_lattice::DueStatus::OverdueAsk { due_at } = &status {
            overdue_jobs.push((
                job.id.clone(),
                job.name.clone(),
                job.task_id.clone(),
                due_at.format("%Y-%m-%d %H:%M").to_string(),
            ));
        }
        due_statuses.insert(job.id.clone(), status);
    }
    ScheduleSnapshot {
        registry: reg,
        due_statuses,
        overdue_jobs,
    }
}

#[cfg(test)]
pub(super) fn gather_overdue_schedule_jobs(
    repo_root: &std::path::Path,
) -> Vec<(String, String, String, String)> {
    gather_schedule_snapshot(repo_root).overdue_jobs
}

impl WorkspaceScan {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn gather(
        repo_root: &std::path::Path,
        file_tree_expanded: &std::collections::HashSet<String>,
        scan_diff: bool,
        scan_git: bool,
        scan_health: bool,
        verified_git_ready: bool,
        prev_branch_fingerprint: Option<&str>,
        active_plan_hint: Option<&str>,
        selected_branch: Option<&str>,
        selected_worktree_path: Option<&str>,
        graph_ticket: crate::app::GraphLoadTicket,
    ) -> Option<Self> {
        let files = crate::sys::list_workspace_files(repo_root, file_tree_expanded);
        let git_ready = if verified_git_ready && repo_root.join(".git").exists() {
            true
        } else {
            crate::vcs::is_git_repo(repo_root) && crate::vcs::has_commits(repo_root)
        };
        let base_branch = resolve_base_branch(repo_root, git_ready);
        let schedule_snapshot = gather_schedule_snapshot(repo_root);
        let artifacts = hadron_lattice::artifacts::list_artifacts(repo_root).unwrap_or_default();
        let git_statuses = crate::vcs::get_git_statuses(repo_root);
        let working_diff = if scan_diff {
            crate::vcs::working_diff(repo_root)
        } else {
            None
        };
        let (git_branch_fingerprint, git_branches, git_remote_branches, git_worktrees, git_log_graph) =
            if scan_git {
                let fp = crate::vcs::branch_fingerprint(repo_root);
                if prev_branch_fingerprint != Some(fp.as_str()) {
                    let branches = Some(crate::vcs::list_branches(repo_root, &base_branch));
                    let remote_branches =
                        Some(crate::vcs::list_remote_branches(repo_root, &base_branch));
                    let worktrees = Some(crate::vcs::list_worktrees(repo_root));
                    let graph = graph_ticket.load(repo_root).map(|g| (graph_ticket, g));
                    (Some(fp), branches, remote_branches, worktrees, graph)
                } else {
                    (Some(fp), None, None, None, None)
                }
            } else {
                (None, None, None, None, None)
            };
        let selected_branch_diff = if scan_diff {
            let rotated_branch = selected_worktree_path.and_then(|wt_path| {
                git_worktrees
                    .as_deref()
                    .and_then(|wts| wts.iter().find(|wt| wt.path == wt_path))
                    .and_then(|wt| wt.branch.clone())
            });
            let active_branch = rotated_branch
                .or_else(|| selected_branch.map(str::to_string));
            active_branch.map(|b| {
                let diff = crate::vcs::branch_diff(repo_root, &base_branch, &b);
                (b, diff)
            })
        } else {
            None
        };
        let repo_health = if scan_health {
            Some(hadron_gatekeeper::RepoMonitor::check_repo(repo_root))
        } else {
            None
        };
        let remote_tracking = if scan_git || scan_health {
            Some(crate::vcs::get_remote_tracking_info(repo_root))
        } else {
            None
        };
        let plan_paths = scan_all_plan_paths(repo_root);
        let target_plan_rel = active_plan_hint
            .map(str::to_string)
            .or_else(|| newest_plan_from_list_with_mtime(&plan_paths).map(|(_, p)| p));
        let active_plan_content = target_plan_rel.and_then(|rel| {
            crate::sys::read_workspace_file(repo_root, &rel).map(|body| (rel, body))
        });
        if scan_git && git_branch_fingerprint.as_deref() != prev_branch_fingerprint {
            crate::vcs::clear_unmerged_commit_cache();
        }
        let plan_landed_commits = active_plan_content
            .as_ref()
            .map(|(_, body)| collect_plan_landed_commits(repo_root, body, &base_branch))
            .unwrap_or_default();
        let nucleus_dir = repo_root.join(".hadron").join("nucleus");
        let max_doc = crate::workspace_io::MAX_NUCLEUS_DOC_BYTES;
        let nucleus_docs = (
            hadron_lattice::json_store::read_bounded_utf8(&nucleus_dir.join("features.md"), max_doc)
                .ok(),
            hadron_lattice::json_store::read_bounded_utf8(
                &nucleus_dir.join("invariants").join("always.md"),
                max_doc,
            )
            .ok(),
            hadron_lattice::json_store::read_bounded_utf8(&nucleus_dir.join("index.md"), max_doc)
                .ok(),
        );
        let nucleus_fingerprint =
            crate::app::render::visualizer::compute_nucleus_graph_fingerprint(repo_root);
        let dream_summary = gather_dream_summary(repo_root);
        let wslconfig_advisory = hadron_lattice::wsl::detect_wslconfig_advisory(repo_root);
        let auto_test_max_threads = hadron_lattice::default_auto_test_max_threads();
        let display_env = crate::sys::detect_display_environment();
        let sandbox_platform = hadron_gatekeeper::detect_sandbox_platform_for_path(repo_root);
        let project_rules_epoch = super::actions::RULES_SAVE_COORDINATOR.snapshot_epoch();
        let project_rules = hadron_lattice::gate_rules::load_project_rules(repo_root);
        Some(Self {
            files,
            git_ready,
            base_branch,
            schedule_snapshot,
            artifacts,
            git_statuses,
            working_diff,
            git_branch_fingerprint,
            git_branches,
            git_remote_branches,
            git_worktrees,
            git_log_graph,
            selected_branch_diff,
            repo_health,
            remote_tracking,
            plan_paths,
            active_plan_content,
            plan_landed_commits,
            nucleus_docs,
            nucleus_fingerprint,
            dream_summary,
            wslconfig_advisory,
            auto_test_max_threads,
            display_env,
            sandbox_platform,
            project_rules_epoch,
            project_rules,
        })
    }
}

pub(crate) fn reconcile_oversized_feature_rows_in_report(
    report: &mut hadron_gatekeeper::RepoHealthReport,
    features_md: Option<&str>,
) -> bool {
    let next = features_md
        .map(hadron_gatekeeper::nucleus_linter::find_oversized_feature_rows)
        .unwrap_or_default();
    if report.nucleus_oversized_feature_rows == next {
        return false;
    }
    let other_issues = report
        .nucleus_issues
        .saturating_sub(report.nucleus_oversized_feature_rows.len());
    report.nucleus_oversized_feature_rows = next;
    report.nucleus_issues = other_issues + report.nucleus_oversized_feature_rows.len();
    report.healthy = report.is_healthy();
    true
}

/// Apply a background `RepoHealthReport` snapshot when present, or reconcile
/// `nucleus_oversized_feature_rows` on the existing report only when `features.md`
/// changed since the previous poll.
pub(crate) fn apply_repo_health_poll(
    current: &mut Option<hadron_gatekeeper::RepoHealthReport>,
    scanned: Option<hadron_gatekeeper::RepoHealthReport>,
    features_md: Option<&str>,
    features_md_changed: bool,
) -> bool {
    if let Some(health) = scanned {
        if current.as_ref() != Some(&health) {
            *current = Some(health);
            return true;
        }
        return false;
    }
    if features_md_changed {
        if let Some(report) = current.as_mut() {
            return reconcile_oversized_feature_rows_in_report(report, features_md);
        }
    }
    false
}

type FieldWriteJob = Box<dyn FnOnce() -> Result<(), String> + Send + 'static>;

#[derive(Clone, Default)]
pub(super) struct FieldWriteQueue {
    epoch: std::sync::Arc<std::sync::atomic::AtomicU64>,
    pending: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    queue: std::sync::Arc<std::sync::Mutex<std::collections::VecDeque<FieldWriteJob>>>,
    draining: std::sync::Arc<std::sync::atomic::AtomicBool>,
    errors: std::sync::Arc<std::sync::Mutex<Vec<String>>>,
}

impl std::fmt::Debug for FieldWriteQueue {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FieldWriteQueue")
            .field("epoch", &self.current_epoch())
            .field("pending", &self.has_pending_writes())
            .finish()
    }
}

impl FieldWriteQueue {
    pub(super) fn new() -> Self {
        Self::default()
    }

    pub(super) fn current_epoch(&self) -> u64 {
        self.epoch.load(std::sync::atomic::Ordering::SeqCst)
    }

    pub(super) fn bump_epoch(&self) -> u64 {
        self.epoch.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1
    }

    pub(super) fn has_pending_writes(&self) -> bool {
        self.pending.load(std::sync::atomic::Ordering::SeqCst) > 0
    }

    fn push_job<F>(&self, op: F) -> bool
    where
        F: FnOnce() -> Result<(), String> + Send + 'static,
    {
        self.bump_epoch();
        self.pending.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        self.queue
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push_back(Box::new(op));
        self.draining
            .compare_exchange(
                false,
                true,
                std::sync::atomic::Ordering::SeqCst,
                std::sync::atomic::Ordering::SeqCst,
            )
            .is_ok()
    }

    /// Drain any background field write failures recorded since the previous poll.
    pub(super) fn drain_errors(&self) -> Vec<String> {
        let mut guard = self.errors.lock().unwrap_or_else(|e| e.into_inner());
        std::mem::take(&mut *guard)
    }

    #[cfg(test)]
    pub(super) fn run_sync_for_test<F>(&self, op: F)
    where
        F: FnOnce() -> Result<(), String> + Send + 'static,
    {
        if self.push_job(op) {
            Self::drain_loop(&self.queue, &self.pending, &self.draining, &self.errors);
        }
    }

    /// Enqueue a local field disk mutation in strict FIFO order on the background executor.
    /// Increments `epoch` immediately on the UI thread so any already-in-flight `FieldPoll`
    /// carrying an older epoch cannot overwrite the optimistic in-memory `self.events`.
    pub(super) fn enqueue<F>(&self, cx: &mut Context<super::Chamber>, op: F)
    where
        F: FnOnce() -> Result<(), String> + Send + 'static,
    {
        if self.push_job(op) {
            let queue = self.queue.clone();
            let pending = self.pending.clone();
            let draining = self.draining.clone();
            let errors = self.errors.clone();
            cx.background_executor()
                .spawn(async move {
                    Self::drain_loop(&queue, &pending, &draining, &errors);
                })
                .detach();
        }
    }

    fn drain_loop(
        queue: &std::sync::Arc<std::sync::Mutex<std::collections::VecDeque<FieldWriteJob>>>,
        pending: &std::sync::Arc<std::sync::atomic::AtomicUsize>,
        draining: &std::sync::Arc<std::sync::atomic::AtomicBool>,
        errors: &std::sync::Arc<std::sync::Mutex<Vec<String>>>,
    ) {
        loop {
            loop {
                let next = queue
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .pop_front();
                let Some(job) = next else {
                    break;
                };
                if let Err(err) = job() {
                    errors
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .push(err);
                }
                pending.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
            }
            draining.store(false, std::sync::atomic::Ordering::SeqCst);
            let still_has_items = !queue
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .is_empty();
            if !still_has_items
                || draining
                    .compare_exchange(
                        false,
                        true,
                        std::sync::atomic::Ordering::SeqCst,
                        std::sync::atomic::Ordering::SeqCst,
                    )
                    .is_err()
            {
                break;
            }
        }
    }

    /// Read `field.jsonl` for a background `FieldPoll` only when no local UI write is queued
    /// or executing, and verify the write epoch did not advance during the read.
    pub(super) fn read_events_if_quiescent(
        &self,
        path: &std::path::Path,
    ) -> (Option<Vec<Event>>, Option<u64>) {
        if self.has_pending_writes() {
            return (None, None);
        }
        let epoch_before = self.current_epoch();
        if self.has_pending_writes() {
            return (None, None);
        }
        let events = io::read_events(path)
            .ok()
            .or_else(|| crate::rpc_client::poll_field_via_rpc(path, 0, 0).map(|(evs, _)| evs));
        let epoch_after = self.current_epoch();
        if epoch_before != epoch_after || self.has_pending_writes() {
            return (None, None);
        }
        (events, Some(epoch_after))
    }

    pub(super) fn is_poll_fresh(&self, poll_epoch: Option<u64>) -> bool {
        !self.has_pending_writes() && poll_epoch == Some(self.current_epoch())
    }
}

/// Pure decision helper for [`super::Chamber::reload_if_changed`]: whether a background
/// `FieldPoll` snapshot should replace the chamber's in-memory `local_events` and `view`.
pub(super) fn should_sync_polled_events(
    local_events: &[Event],
    view_message_len: usize,
    polled_events: &[Event],
    poll_is_fresh: bool,
) -> bool {
    if !poll_is_fresh {
        return false;
    }
    let stale_behind_local_append = !polled_events.is_empty()
        && polled_events.len() < local_events.len()
        && local_events.get(polled_events.len() - 1).map(|e| e.id)
            == polled_events.last().map(|e| e.id);
    if stale_behind_local_append {
        return false;
    }
    polled_events.len() != view_message_len
        || polled_events.len() != local_events.len()
        || polled_events.first().map(|e| e.id) != local_events.first().map(|e| e.id)
        || polled_events.last().map(|e| e.id) != local_events.last().map(|e| e.id)
}

/// Cadence of the timer-driven `FieldPoll`: the whole live tail when no
/// `daemon/subscribe` stream is up, and the heavy-scan cadence when one is.
pub(super) const FIELD_POLL_INTERVAL: Duration = Duration::from_millis(400);
/// Floor between push-woken polls, so a burst of `LiveUpdated` pushes during a turn
/// collapses into one re-read per gap instead of back-to-back field reads.
pub(super) const PUSH_POLL_MIN_GAP: Duration = Duration::from_millis(100);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum PollTrigger {
    Timer,
    Push,
}

/// Wait for the next background `FieldPoll`: the timer due at `timer_due`, or — while
/// `push` holds an acknowledged `daemon/subscribe` stream — the first daemon push,
/// though no sooner than [`PUSH_POLL_MIN_GAP`] after `last_poll`. Disconnected (or no
/// subscriber at all) it is exactly the timer, so the disk poll is the fallback.
pub(super) async fn wait_for_field_poll(
    executor: &gpui::BackgroundExecutor,
    push: Option<&crate::rpc_client::PushSignal>,
    timer_due: std::time::Instant,
    last_poll: std::time::Instant,
) -> PollTrigger {
    let gap_end = (last_poll + PUSH_POLL_MIN_GAP).min(timer_due);
    let now = std::time::Instant::now();
    if now < gap_end {
        executor.timer(gap_end - now).await;
    }
    let mut timer = executor.timer(timer_due.saturating_duration_since(std::time::Instant::now()));
    let Some(push) = push else {
        timer.await;
        return PollTrigger::Timer;
    };
    std::future::poll_fn(|cx| {
        if push.poll_dirty(cx).is_ready() {
            return std::task::Poll::Ready(PollTrigger::Push);
        }
        std::future::Future::poll(std::pin::Pin::new(&mut timer), cx)
            .map(|()| PollTrigger::Timer)
    })
    .await
}

#[derive(Debug, Clone)]
pub(super) struct FieldPoll {
    pub(super) events: Option<Vec<Event>>,
    pub(super) field_epoch: Option<u64>,
    pub(super) team_before: Team,
    pub(super) global_before: Team,
    pub(super) repo_team: Option<Team>,
    pub(super) global_team: Option<Team>,
    pub(super) team_config_warning: Option<String>,
    pub(super) is_over_budget: bool,
    pub(super) nucleus_budget_kb: usize,
    pub(super) custom_skill_ids: Option<Vec<String>>,
    pub(super) skill_corpus: Option<Vec<hadron_gluon::skills::ResolvedSkill>>,
    pub(super) custom_themes: Option<Vec<crate::config::ThemeDefinition>>,
    pub(super) scan: Option<WorkspaceScan>,
    pub(super) live_activities: Vec<(String, Option<hadron_lattice::live::Activity>)>,
    pub(super) gate_activities: Vec<hadron_lattice::live::Activity>,
    pub(super) latest_prompt_cost:
        Option<(String, hadron_lattice::prompt_cost::PromptBreakdown)>,
    pub(super) active_cooldowns:
        std::collections::BTreeMap<String, hadron_lattice::quota::CooldownEntry>,
    pub(super) quark_notebooks:
        std::collections::HashMap<String, hadron_lattice::quark_state::QuarkNotebook>,
    pub(super) gluon_now_running: bool,
    pub(super) gluon_pid: Option<u32>,
    pub(super) hadron_processes: Option<Vec<hadron_lattice::sys::inspect::ProcessInfo>>,
    pub(super) rpc_endpoint: Option<hadron_lattice::wire::RpcEndpointMetadata>,
    pub(super) file_tree_refresh_seq: u64,
    pub(super) git_branch_diff_seq: u64,
    pub(super) git_working_diff_seq: u64,
    pub(super) git_worktrees_refresh_seq: u64,
    pub(super) mission_plan_refresh_seq: u64,
}

pub(super) fn should_scan_skills_on_poll(
    do_workspace_scan: bool,
    skills_loaded_yet: bool,
) -> bool {
    do_workspace_scan || !skills_loaded_yet
}

pub(super) fn gather_custom_skill_ids_for_poll(
    root: &Path,
    do_workspace_scan: bool,
    skills_loaded_yet: bool,
) -> Option<Vec<String>> {
    should_scan_skills_on_poll(do_workspace_scan, skills_loaded_yet)
        .then(|| crate::text::custom_skill_names(Some(root)))
}

pub(super) fn gather_skill_corpus_for_poll(
    field_path: &Path,
    do_workspace_scan: bool,
    skills_loaded_yet: bool,
) -> Option<Vec<hadron_gluon::skills::ResolvedSkill>> {
    should_scan_skills_on_poll(do_workspace_scan, skills_loaded_yet)
        .then(|| super::actions::resolve_skill_corpus_for_field(field_path))
}

/// Strictly load a `team.json` file off the UI thread with bounded I/O.
/// Missing files return `Ok(Team::default())`; read, size-limit, or JSON parse failures
/// return a user-facing diagnostic so Chamber can toast the error without clobbering the
/// last valid in-memory team.
pub(super) fn read_team_strict(path: &std::path::Path) -> Result<Team, String> {
    match hadron_lattice::json_store::read_bounded_utf8(
        path,
        hadron_lattice::json_store::MAX_JSON_STORE_BYTES,
    ) {
        Ok(body) => hadron_lattice::parse_team(&body)
            .map_err(|e| format!("Malformed team config `{}`: {e}", path.display())),
        Err(e) if e.is_not_found() => Ok(Team::default()),
        Err(e) if e.is_too_large() => Err(format!(
            "Team config `{}` exceeds maximum allowed size ({} MiB)",
            path.display(),
            hadron_lattice::json_store::MAX_JSON_STORE_BYTES / (1024 * 1024),
        )),
        Err(e) => Err(format!(
            "Failed to read team config `{}`: {}",
            path.display(),
            e.into_io_error()
        )),
    }
}

/// Deduplicate `team.json` load/parse warnings across background polls so a persistent
/// syntax error toasts once until it changes or recovers.
pub(super) fn reconcile_team_config_warning(
    last: &mut Option<String>,
    next: Option<String>,
) -> Option<String> {
    match next {
        Some(msg) if last.as_deref() != Some(msg.as_str()) => {
            *last = Some(msg.clone());
            Some(msg)
        }
        Some(_) => None,
        None => {
            *last = None;
            None
        }
    }
}

impl FieldPoll {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn gather(
        path: &std::path::Path,
        field_write_queue: &FieldWriteQueue,
        repo_team_path: &std::path::Path,
        team_before: Team,
        global_before: Team,
        roster_ids: &[String],
        file_tree_expanded: &std::collections::HashSet<String>,
        do_workspace_scan: bool,
        scan_diff: bool,
        scan_git: bool,
        scan_health: bool,
        verified_git_ready: bool,
        prev_branch_fingerprint: Option<&str>,
        active_plan_hint: Option<&str>,
        scan_processes: bool,
        terminal_pids: &[u32],
        selected_branch: Option<&str>,
        selected_worktree_path: Option<&str>,
        file_tree_refresh_seq: u64,
        skills_loaded_yet: bool,
        git_branch_diff_seq: u64,
        git_working_diff_seq: u64,
        git_worktrees_refresh_seq: u64,
        mission_plan_refresh_seq: u64,
        graph_ticket: crate::app::GraphLoadTicket,
    ) -> Self {
        let (events, field_epoch) = field_write_queue.read_events_if_quiescent(path);
        let mut team_warnings = Vec::new();
        let repo_team = match read_team_strict(repo_team_path) {
            Ok(t) => Some(t),
            Err(err) => {
                team_warnings.push(err);
                None
            }
        };
        let mut global_team = match hadron_lattice::team_config_path() {
            Some(p) => match read_team_strict(&p) {
                Ok(t) => Some(t),
                Err(err) => {
                    team_warnings.push(err);
                    None
                }
            },
            None => Some(Team::default()),
        };
        let team_config_warning = if team_warnings.is_empty() {
            None
        } else {
            Some(team_warnings.join(" | "))
        };
        if let Some(ref mut gt) = global_team {
            hadron_lattice::merge_wsl_catalogue(gt, path);
        }

        let root = crate::vcs::repo_root_of(path);
        let budget_team = repo_team.as_ref().unwrap_or(&team_before);
        let is_over_budget = hadron_gluon::nucleus_status::index_over_budget(
            root,
            hadron_gluon::nucleus_status::resolve_budget_bytes(budget_team),
        );
        let nucleus_budget_kb = super::providers::nucleus_budget_kb_for(budget_team);
        let custom_skill_ids =
            gather_custom_skill_ids_for_poll(root, do_workspace_scan, skills_loaded_yet);
        let skill_corpus =
            gather_skill_corpus_for_poll(path, do_workspace_scan, skills_loaded_yet);
        let custom_themes = do_workspace_scan
            .then(|| crate::theme::load_custom_themes_for_field(Some(path)));

        let scan = if do_workspace_scan {
            WorkspaceScan::gather(
                root,
                file_tree_expanded,
                scan_diff,
                scan_git,
                scan_health,
                verified_git_ready,
                prev_branch_fingerprint,
                active_plan_hint,
                selected_branch,
                selected_worktree_path,
                graph_ticket,
            )
        } else {
            None
        };

        let now = chrono::Utc::now();
        let live_dir = hadron_lattice::live::live_dir(path);
        let mut live_activities = Vec::with_capacity(roster_ids.len() + 1);
        for id in roster_ids {
            let activity =
                hadron_lattice::live::read(&live_dir, &hadron_lattice::QuarkId::new(id), now);
            live_activities.push((id.clone(), activity));
        }
        let gluon_activity =
            hadron_lattice::live::read(&live_dir, &hadron_lattice::QuarkId::new("gluon"), now);
        live_activities.push(("gluon".to_string(), gluon_activity));

        let gates_dir = hadron_lattice::live::gates_dir(path);
        let gate_activities = hadron_lattice::live::gates(&gates_dir, now);
        let prompt_cost_dir = hadron_lattice::prompt_cost::prompt_cost_dir(path);
        let latest_prompt_cost =
            hadron_lattice::prompt_cost::load_latest(&prompt_cost_dir, roster_ids);
        let quota_dir = hadron_lattice::quota::quota_dir(path);
        let active_cooldowns = hadron_lattice::quota::active_cooldowns_map(&quota_dir, now);
        let quark_notebooks = hadron_lattice::quark_state::load_all_quark_notebooks(
            &hadron_lattice::hadron_dir_of(path),
        );
        let gluon_pid = crate::sys::probe_gluon_pid(path);
        let gluon_now_running = gluon_pid.is_some() || probe_gluon_running(path);
        let hadron_processes = if scan_processes {
            let mut roots = vec![std::process::id()];
            if let Some(gpid) = gluon_pid {
                roots.push(gpid);
            }
            for &tpid in terminal_pids {
                roots.push(tpid);
            }
            let field_dir = hadron_lattice::hadron_dir_of(path);
            Some(hadron_lattice::sys::inspect::collect_process_tree(&roots, &field_dir))
        } else {
            None
        };
        let rpc_endpoint = crate::rpc_client::active_endpoint(path);

        Self {
            events,
            field_epoch,
            team_before,
            global_before,
            repo_team,
            global_team,
            team_config_warning,
            is_over_budget,
            nucleus_budget_kb,
            custom_skill_ids,
            skill_corpus,
            custom_themes,
            scan,
            live_activities,
            gate_activities,
            latest_prompt_cost,
            active_cooldowns,
            quark_notebooks,
            gluon_now_running,
            gluon_pid,
            hadron_processes,
            rpc_endpoint,
            file_tree_refresh_seq,
            git_branch_diff_seq,
            git_working_diff_seq,
            git_worktrees_refresh_seq,
            mission_plan_refresh_seq,
        }
    }
}

/// Best-effort, read-only background probe of whether `hadron-gluon` currently holds
/// `gluon.lock` — run inside `FieldPoll::gather` off the GPUI UI thread so `app/render/`
/// remains purely display-only. Any lock this acquires is released immediately; it never
/// blocks the daemon.
fn probe_gluon_running(field_path: &std::path::Path) -> bool {
    let field_dir = hadron_lattice::hadron_dir_of(field_path);
    crate::sys::probe_gluon_running(&field_dir)
}


impl super::Chamber {
    /// Re-project the field into the roster/log/session view, resolving the repo team
    /// against the global catalogue first so adopted quarks carry their full defs and
    /// available-but-not-adopted catalogue quarks show greyed. The one place the view
    /// is rebuilt, so every mutation path routes through the same resolve.
    pub(super) fn reproject(&mut self, events: &[Event]) {
        self.events = events.to_vec();
        self.resolved_team = resolve_team(&self.team, &self.global);
        self.view = model::project_with_team(events, &self.resolved_team, &self.global);
        self.update_active_plan();
    }

    pub(super) fn update_active_plan(&mut self) {
        let repo = crate::vcs::repo_root_of(&self.path).to_path_buf();
        let is_wsl = crate::wsl::is_wsl_unc_path(&repo);
        let all_plans = self.cached_plan_paths.clone();

        let new_plan_from_msg = if let Some(start_ix) = self.manual_plan_override_at_message_len {
            if start_ix < self.view.messages.len() {
                resolve_active_plan_from_messages_with_plans(
                    &repo,
                    &self.view.messages[start_ix..],
                    &all_plans,
                )
            } else {
                None
            }
        } else {
            None
        };

        let active_plan_path = if let Some(p) = new_plan_from_msg {
            self.manual_plan_override_at_message_len = None;
            Some(p)
        } else if self.manual_plan_override_at_message_len.is_some() {
            if let Some(ref manual) = self.last_plan_path {
                if all_plans.iter().any(|(_, p)| p == manual) {
                    Some(manual.clone())
                } else {
                    self.manual_plan_override_at_message_len = None;
                    resolve_active_plan_with_plans(&repo, &self.view.messages, &all_plans)
                }
            } else {
                self.manual_plan_override_at_message_len = None;
                resolve_active_plan_with_plans(&repo, &self.view.messages, &all_plans)
            }
        } else {
            resolve_active_plan_with_plans(&repo, &self.view.messages, &all_plans)
        };

        if let Some(rel_path) = active_plan_path {
            let path_str = rel_path.clone();
            let path_changed = self.last_plan_path.as_deref() != Some(&path_str);
            if path_changed {
                self.last_plan_path = Some(path_str);
            }
            let content_opt = match &self.cached_active_plan_content {
                Some((cached_rel, cached_body)) if cached_rel == &rel_path => {
                    Some(cached_body.clone())
                }
                _ => None,
            };
            if let Some(content) = content_opt {
                let tasks = parse_plan_tasks(&content);
                // The Tasks tab titles a row by the plan task its dispatch names. The
                // parse happens here, once per reload, rather than in `model` (which is
                // pure over `&[Event]` and compiled without `gui`) or in the render
                // pass (which runs on every hover — nucleus `a-render-fn-runs-on-every-hover`).
                let headings: Vec<String> = tasks.iter().map(|(name, _)| name.clone()).collect();
                crate::model::tasks::retitle_from_plan(
                    &mut self.view.tasks,
                    &rel_path,
                    &headings,
                );
                Self::calculate_collapsed_tasks(
                    &tasks,
                    &mut self.plan_collapsed_tasks,
                    &mut self.last_incomplete_task,
                    path_changed,
                );
            }
        } else {
            self.last_plan_path = None;
            self.last_incomplete_task = None;
            self.cached_active_plan_content = None;
        }

        let _ = is_wsl;
        for i in 0..self.view.tasks.len() {
            let body = self.view.tasks[i].body.clone();
            if let Some(named) = hadron_gluon::skills::research_ref(&body) {
                match self.cached_research_titles.get(&named) {
                    Some(Some(title)) => {
                        let title = title.clone();
                        crate::model::tasks::retitle_from_research(
                            &mut self.view.tasks,
                            &named,
                            &title,
                        );
                    }
                    Some(None) => {}
                    None => {
                        self.pending_research_title_paths.insert(named);
                    }
                }
            }
        }
    }

    /// Load any uncached research document titles referenced by tasks off the UI thread.
    pub(super) fn fetch_missing_research_titles(&mut self, cx: &mut Context<Self>) {
        if self.pending_research_title_paths.is_empty() {
            return;
        }
        let missing: Vec<String> = self
            .pending_research_title_paths
            .drain()
            .filter(|p| !self.cached_research_titles.contains_key(p))
            .collect();
        if missing.is_empty() {
            return;
        }
        // Mark as in-flight with None so repeated polls do not spawn duplicate reads.
        for path in &missing {
            self.cached_research_titles.insert(path.clone(), None);
        }
        let repo = crate::vcs::repo_root_of(&self.path).to_path_buf();
        cx.spawn(async move |this, cx| {
            let loaded: Vec<(String, Option<String>)> = cx
                .background_executor()
                .spawn(async move {
                    missing
                        .into_iter()
                        .map(|named| {
                            let title = crate::sys::read_workspace_file(&repo, &named)
                                .and_then(|c| hadron_lattice::nucleus::parse_research_title(&c));
                            (named, title)
                        })
                        .collect()
                })
                .await;
            let _ = this.update(cx, |chamber, cx| {
                let mut any_titled = false;
                for (named, title) in loaded {
                    if title.is_some() {
                        any_titled = true;
                    }
                    chamber.cached_research_titles.insert(named, title);
                }
                if any_titled {
                    chamber.update_active_plan();
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Reload the schedule registry and pre-evaluate job due statuses off the UI thread.
    pub(super) fn refresh_schedules_in_background(&self, cx: &mut Context<Self>) {
        let root = crate::vcs::repo_root_of(&self.path).to_path_buf();
        cx.spawn(async move |this, cx| {
            let snap = cx
                .background_executor()
                .spawn(async move { gather_schedule_snapshot(&root) })
                .await;
            let _ = this.update(cx, |chamber, cx| {
                chamber.apply_schedule_snapshot(snap);
                cx.notify();
            });
        })
        .detach();
    }

    /// Probe installed WSL distributions off the UI thread and cache them on `Chamber`.
    ///
    /// Executed strictly inside `cx.background_executor().spawn(...)` so `selector.rs`
    /// and `overlays.rs` never invoke `wsl.exe` on the GPUI render thread.
    pub(super) fn refresh_wsl_distros_in_background(&self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let distros = cx.background_executor().spawn(async move {
                crate::wsl::list_installed_wsl_distros()
            })
            .await;
            let _ = this.update(cx, |chamber, cx| {
                if chamber.cached_wsl_distros != distros {
                    chamber.cached_wsl_distros = distros;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Apply a background-gathered [`ScheduleSnapshot`] into in-memory Chamber state.
    pub(super) fn apply_schedule_snapshot(&mut self, snap: ScheduleSnapshot) -> bool {
        let mut changed = false;
        if snap.registry != self.cached_schedule_registry {
            self.cached_schedule_registry = snap.registry;
            changed = true;
        }
        if snap.due_statuses != self.cached_schedule_due_statuses {
            self.cached_schedule_due_statuses = snap.due_statuses;
            changed = true;
        }
        if snap.overdue_jobs != self.overdue_schedule_jobs {
            self.overdue_schedule_jobs = snap.overdue_jobs;
            changed = true;
        }
        changed
    }

    /// Reload `.hadron/rules.json` off the UI thread.
    pub(super) fn refresh_project_rules_in_background(&self, cx: &mut Context<Self>) {
        let root = crate::vcs::repo_root_of(&self.path).to_path_buf();
        let snapshot_epoch = super::actions::RULES_SAVE_COORDINATOR.snapshot_epoch();
        cx.spawn(async move |this, cx| {
            let snap = cx
                .background_executor()
                .spawn(async move { hadron_lattice::gate_rules::load_project_rules(&root) })
                .await;
            let _ = this.update(cx, |chamber, cx| {
                if super::actions::RULES_SAVE_COORDINATOR.should_apply_snapshot(snapshot_epoch) {
                    chamber.apply_project_rules_snapshot(snap);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Apply a background-loaded `.hadron/rules.json` result into in-memory Chamber state.
    pub(super) fn apply_project_rules_snapshot(
        &mut self,
        snap: Result<hadron_lattice::gate_rules::ProjectRulesFile, String>,
    ) -> bool {
        match snap {
            Ok(file) => {
                let mut changed = false;
                if file != self.cached_project_rules {
                    self.cached_project_rules = file;
                    changed = true;
                }
                if self.cached_project_rules_error.is_some() {
                    self.cached_project_rules_error = None;
                    changed = true;
                }
                changed
            }
            Err(err) => {
                let next = Some(err);
                if self.cached_project_rules_error != next {
                    self.cached_project_rules_error = next;
                    true
                } else {
                    false
                }
            }
        }
    }

    fn calculate_collapsed_tasks(
        tasks: &[(String, Vec<(String, bool)>)],
        plan_collapsed_tasks: &mut std::collections::HashSet<String>,
        last_incomplete_task: &mut Option<String>,
        path_changed: bool,
    ) {
        if path_changed {
            plan_collapsed_tasks.clear();
            for (task_name, _) in tasks {
                plan_collapsed_tasks.insert(task_name.clone());
            }
            if let Some((first_incomplete_task, _)) = tasks
                .iter()
                .find(|(_, steps)| steps.iter().any(|(_, done)| !*done))
            {
                plan_collapsed_tasks.remove(first_incomplete_task);
                *last_incomplete_task = Some(first_incomplete_task.clone());
            } else {
                *last_incomplete_task = None;
            }
        } else {
            if let Some((first_incomplete_task, _)) = tasks
                .iter()
                .find(|(_, steps)| steps.iter().any(|(_, done)| !*done))
            {
                if last_incomplete_task.as_ref() != Some(first_incomplete_task) {
                    if let Some(old_task) = last_incomplete_task.take() {
                        plan_collapsed_tasks.insert(old_task);
                    }
                    plan_collapsed_tasks.remove(first_incomplete_task);
                    *last_incomplete_task = Some(first_incomplete_task.clone());
                }
            }
        }
    }

    /// Re-read the field; if it grew, re-project and repaint. Comparing event
    /// count to the current row count is a cheap change check (projection emits
    /// exactly one row per event), so an unchanged field costs only a read.
    ///
    /// `scan` carries the workspace state the tick gathered **off** the render
    /// thread ([`WorkspaceScan::gather`]). It is `Option` because the scan can
    /// fail to be produced (the entity went away mid-tick); `None` leaves the
    /// file tree / git statuses exactly as they are rather than blanking them.
    pub(super) fn reload_if_changed(
        &mut self,
        poll: FieldPoll,
        fresh_gate_output_quarks: &[String],
        cx: &mut Context<Self>,
    ) {
        let mut changed = false;
        if !self.startup_first_poll_applied {
            self.startup_first_poll_applied = true;
            changed = true;
        }

        // The team files are edited out-of-band, not only through this window: the
        // daemon re-seats from team.json, and a quark is adopted/removed by writing
        // team.json (or the shared catalogue) directly. Poll them the same dumb way
        // the field is polled, so an externally added/removed quark shows in the
        // roster + Settings at once — instead of only after it first authors an
        // event (event-seeding), which is why a new quark used to "appear after
        // mention". A no-op after this window's own save: the reload matches what
        // was just written, so `!=` is false and nothing reprojects.
        let mut team_changed = false;
        if self.team == poll.team_before && self.global == poll.global_before {
            if let (Some(repo_team), Some(global_team)) = (poll.repo_team, poll.global_team) {
                if repo_team != self.team || global_team != self.global {
                    self.team = repo_team;
                    self.global = global_team;
                    self.resolved_team = resolve_team(&self.team, &self.global);
                    self.providers = configured_providers(&self.resolved_team);
                    team_changed = true;
                    changed = true;
                }
            }
        }
        if let Some(warn_msg) = reconcile_team_config_warning(
            &mut self.last_team_config_warning,
            poll.team_config_warning,
        ) {
            self.toast_manager.push(ToastKind::Error, warn_msg, Some(8));
            changed = true;
        }

        if poll.is_over_budget != self.nucleus_over_budget {
            self.nucleus_over_budget = poll.is_over_budget;
            changed = true;
        }
        if poll.nucleus_budget_kb != self.nucleus_budget_kb {
            self.nucleus_budget_kb = poll.nucleus_budget_kb;
            changed = true;
        }
        if let Some(skill_ids) = poll.custom_skill_ids {
            if !self.startup_skills_loaded {
                self.startup_skills_loaded = true;
                changed = true;
            }
            if skill_ids != self.cached_skill_ids {
                self.cached_skill_ids = skill_ids;
                changed = true;
            }
        }
        if let Some(corpus) = poll.skill_corpus {
            if corpus != self.cached_skill_corpus {
                self.cached_skill_corpus = corpus;
                changed = true;
            }
        }
        if let Some(custom_themes) = poll.custom_themes {
            if self.apply_cached_custom_themes(custom_themes) {
                changed = true;
            }
        }

        // Only reproject on a successful, fresh read — a transient read error or an
        // in-flight poll that raced with a local UI write/clear must not clobber the
        // current view.
        if let Some(events) = poll.events {
            let poll_is_fresh = self.field_write_queue.is_poll_fresh(poll.field_epoch);
            if should_sync_polled_events(
                &self.events,
                self.view.messages.len(),
                &events,
                poll_is_fresh,
            ) {
                self.sync_view(&events);
                self.list_caches.scroll_both_to_end();
                changed = true;
            } else if team_changed {
                // The message list is unchanged (same events) but the resolved team is
                // not — refresh the view so the new roster/Settings render. No
                // message-count change, so `sync_view` degenerates to a zero-delta splice.
                let local = self.events.clone();
                self.sync_view(&local);
                *self.cached_eval_report.borrow_mut() = None;
            }
        } else if team_changed {
            let local = self.events.clone();
            self.sync_view(&local);
            *self.cached_eval_report.borrow_mut() = None;
        }

        if !self.pending_research_title_paths.is_empty() {
            self.fetch_missing_research_titles(cx);
        }

        if true {
            // The file tree is a live view of the disk, not a boot-time snapshot, and
            // autocomplete mentions must stay live regardless of which rail tab is up —
            // so the scan runs every tick. It just no longer runs *here*: it is three
            // `git` subprocesses plus a `stat` per tracked file, and on the render
            // thread that blocked mouse/keyboard dispatch for the whole scan.
            if let Some(scan) = poll.scan {
                if !self.startup_workspace_scan_applied {
                    self.startup_workspace_scan_applied = true;
                    changed = true;
                }
                if poll.mission_plan_refresh_seq == self.mission_plan_refresh_seq {
                    let plan_paths_changed = scan.plan_paths != self.cached_plan_paths;
                    let plan_content_changed = scan.active_plan_content.is_some()
                        && scan.active_plan_content != self.cached_active_plan_content;
                    let plan_landed_changed = scan.plan_landed_commits != self.cached_plan_landed_commits;
                    if plan_paths_changed || plan_content_changed || plan_landed_changed {
                        if plan_paths_changed {
                            self.cached_plan_paths = scan.plan_paths;
                            self.manual_plan_override_at_message_len = None;
                        }
                        if let Some(plan_content) = scan.active_plan_content {
                            self.cached_active_plan_content = Some(plan_content);
                        } else if plan_paths_changed {
                            self.cached_active_plan_content = None;
                        }
                        self.cached_plan_landed_commits = scan.plan_landed_commits;
                        *self.cached_plan_dag.borrow_mut() = None;
                        self.update_active_plan();
                        changed = true;
                    }
                }
                let mut features_md_changed = false;
                if scan.nucleus_docs != self.cached_nucleus_docs
                    || scan.nucleus_fingerprint != self.cached_nucleus_fingerprint
                {
                    let was_initial = self.cached_nucleus_fingerprint == 0
                        && self.cached_nucleus_docs == (None, None, None);
                    features_md_changed = scan.nucleus_docs.0 != self.cached_nucleus_docs.0;
                    self.cached_nucleus_docs = scan.nucleus_docs;
                    self.cached_nucleus_fingerprint = scan.nucleus_fingerprint;
                    if !was_initial && self.right_rail_tab == RightRailTab::Visualizer {
                        self.refresh_nucleus_graph(cx);
                        self.refresh_feature_graph(cx);
                    }
                    changed = true;
                }
                let file_tree_seq_current = poll.file_tree_refresh_seq == self.file_tree_refresh_seq;
                if file_tree_seq_current && scan.files != self.file_tree_paths {
                    // Gitignored entries included, mirroring `new` — see the note there.
                    *self.completion_files.borrow_mut() = scan.files.clone();
                    self.file_tree_paths = scan.files;
                    self.parsed_markdown.borrow_mut().clear();
                    self.log_resolved_mentions.borrow_mut().clear();
                    if self.right_rail_tab == RightRailTab::Visualizer {
                        self.warm_visualizer_graphs(cx);
                    }
                    changed = true;
                }

                self.git_ready_verified = true;
                if scan.git_ready != self.git_ready {
                    self.git_ready = scan.git_ready;
                    changed = true;
                }
                if scan.base_branch != self.git_base_branch {
                    self.git_base_branch = scan.base_branch;
                    *self.cached_plan_dag.borrow_mut() = None;
                    changed = true;
                }

                if self.apply_schedule_snapshot(scan.schedule_snapshot) {
                    changed = true;
                }

                if scan.artifacts != self.cached_artifacts {
                    self.cached_artifacts = scan.artifacts;
                    changed = true;
                }

                if scan.dream_summary != self.cached_dream_summary {
                    self.cached_dream_summary = scan.dream_summary;
                    changed = true;
                }

                if scan.wslconfig_advisory != self.cached_wslconfig_advisory {
                    self.cached_wslconfig_advisory = scan.wslconfig_advisory;
                    changed = true;
                }

                if self.cached_auto_test_max_threads != Some(scan.auto_test_max_threads) {
                    self.cached_auto_test_max_threads = Some(scan.auto_test_max_threads);
                    changed = true;
                }

                if self.cached_display_env.as_ref() != Some(&scan.display_env) {
                    self.cached_display_env = Some(scan.display_env);
                    changed = true;
                }

                if self.cached_sandbox_platform != Some(scan.sandbox_platform) {
                    self.cached_sandbox_platform = Some(scan.sandbox_platform);
                    changed = true;
                }

                if super::actions::RULES_SAVE_COORDINATOR
                    .should_apply_snapshot(scan.project_rules_epoch)
                    && self.apply_project_rules_snapshot(scan.project_rules)
                {
                    changed = true;
                }

                if file_tree_seq_current && scan.git_statuses != self.git_statuses {
                    self.git_statuses = scan.git_statuses;
                    changed = true;
                }

                // Not-scanned is "the Changes pane wasn't on screen", not "there is no
                // diff" — leave the stored diff alone then, exactly as the old inline
                // `if tab == Changes` guard did.
                if poll.git_working_diff_seq == self.git_working_diff_seq
                    && scan.working_diff.is_some()
                    && scan.working_diff != self.working_diff
                {
                    let invalidate_3way = should_invalidate_three_way_on_working_diff(
                        self.git_selected_branch.as_deref(),
                        self.working_diff.as_deref(),
                        scan.working_diff.as_deref(),
                        self.git_branch_diff.as_deref(),
                    );
                    self.working_diff = scan.working_diff;
                    if invalidate_3way {
                        self.clear_three_way_diff_cache();
                    }
                    changed = true;
                }

                if poll.git_worktrees_refresh_seq == self.git_worktrees_refresh_seq
                    && scan.git_branch_fingerprint.is_some()
                    && (scan.git_branch_fingerprint != self.git_branch_fingerprint
                        || self.git_branches.is_none()
                        || self.git_remote_branches.is_none())
                {
                    let fp_changed = scan.git_branch_fingerprint != self.git_branch_fingerprint;
                    self.git_branch_fingerprint = scan.git_branch_fingerprint;
                    if fp_changed {
                        crate::vcs::clear_unmerged_commit_cache();
                        *self.cached_plan_dag.borrow_mut() = None;
                        if should_invalidate_three_way_on_branch_scan(
                            self.git_selected_branch.as_deref(),
                            &self.git_base_branch,
                            self.git_branches.as_deref(),
                            self.git_remote_branches.as_deref(),
                            scan.git_branches.as_deref(),
                            scan.git_remote_branches.as_deref(),
                        ) {
                            self.clear_three_way_diff_cache();
                        }
                    }
                    if let Some(branches) = scan.git_branches {
                        self.git_branches = Some(branches);
                    }
                    if let Some(remote_branches) = scan.git_remote_branches {
                        self.git_remote_branches = Some(remote_branches);
                    }
                    if let Some(worktrees) = scan.git_worktrees {
                        self.git_worktrees = Some(worktrees);
                    }
                    if let Some((ticket, graph)) = scan.git_log_graph {
                        self.apply_graph_load(ticket, Some(graph));
                    }
                    changed = true;
                }

                if let Some((branch, diff)) = scan.selected_branch_diff {
                    if should_apply_branch_diff_update(
                        poll.git_branch_diff_seq,
                        self.git_branch_diff_seq,
                        self.git_selected_branch.is_some(),
                        self.git_branch_diff_loading,
                    ) {
                        if self.git_selected_branch.as_deref() != Some(branch.as_str()) {
                            self.git_selected_branch = Some(branch);
                            self.clear_three_way_diff_cache();
                            changed = true;
                        }
                        if self.git_branch_diff != diff {
                            self.git_branch_diff = diff;
                            self.clear_three_way_diff_cache();
                            changed = true;
                        }
                    }
                }

                if apply_repo_health_poll(
                    &mut self.repo_health_report,
                    scan.repo_health,
                    self.cached_nucleus_docs.0.as_deref(),
                    features_md_changed,
                ) {
                    changed = true;
                }

                if let Some(remote) = scan.remote_tracking {
                    if self.git_remote_info.as_ref() != Some(&remote) {
                        let remote_identity_changed =
                            self.git_remote_info.as_ref().is_some_and(|prev| {
                                prev.remote_url != remote.remote_url
                                    || prev.is_github != remote.is_github
                            });
                        if remote_identity_changed {
                            self.reset_github_monitor_state();
                        }
                        self.git_remote_info = Some(remote);
                        changed = true;
                    }
                }
            }

            let mut live_activity_changed = false;
            for (id, activity) in poll.live_activities {
                if self.last_live_activities.get(&id) != Some(&activity) {
                    self.last_live_activities.insert(id, activity);
                    live_activity_changed = true;
                }
            }
            if live_activity_changed {
                changed = true;
            }

            // Gate heartbeats live outside the roster loop above (keyed by branch, not
            // quark id — `live::gates_dir`), so the Tasks and Gate tabs need change
            // detection and vanished-heartbeat reconciliation to repaint when a gate
            // starts, keeps running, or finishes (even if an RPC `GateUpdated` push was missed).
            if super::render::gate_explorer::reconcile_gate_activities(
                &mut self.gate_streams,
                &mut self.selected_gate_quark,
                &mut self.last_gate_activities,
                poll.gate_activities,
                fresh_gate_output_quarks,
            ) {
                changed = true;
            }
            if poll.latest_prompt_cost != self.last_prompt_cost {
                self.last_prompt_cost = poll.latest_prompt_cost;
                changed = true;
            }
            if poll.active_cooldowns != self.active_cooldowns {
                self.active_cooldowns = poll.active_cooldowns;
                changed = true;
            }
            if poll.quark_notebooks != self.quark_notebooks {
                self.quark_notebooks = poll.quark_notebooks;
                changed = true;
            }

            // Critical, must-notice event: gluon holds the daemon lock exclusively, so
            // a stopped daemon means no quark in the swarm can take a turn until it's
            // restarted. Fire the banner only on the running→stopped edge (not every
            // tick it stays down) and clear it on stopped→running.
            if let Some(went_running) = gluon_running_edge(self.last_gluon_running, poll.gluon_now_running) {
                self.last_gluon_running = poll.gluon_now_running;
                self.gluon_stopped_notice = !went_running;
                changed = true;
            }
            if poll.gluon_pid != self.last_gluon_pid {
                self.last_gluon_pid = poll.gluon_pid;
                changed = true;
            }
            if let Some(procs) = poll.hadron_processes {
                if procs != self.last_hadron_processes {
                    self.last_hadron_processes = procs;
                    if self.process_manager_open {
                        changed = true;
                    }
                }
            }
            if poll.rpc_endpoint != self.rpc_endpoint {
                self.rpc_endpoint = poll.rpc_endpoint;
                changed = true;
            }

            for err in self.field_write_queue.drain_errors() {
                self.toast_manager.push(ToastKind::Error, err, Some(6));
                changed = true;
            }

            if self.toast_manager.prune(std::time::Instant::now()) {
                changed = true;
            }

            // While any quark turn, merge gate, or working task is in flight, tick
            // the live elapsed timer once per second so the badge advances smoothly
            // even between 5s heartbeats — with zero repaints when the swarm is idle.
            let any_live_timer = !self.last_gate_activities.is_empty()
                || self.last_live_activities.values().any(|a| a.is_some())
                || self.view.roster.iter().any(|r| {
                    r.adopted
                        && r.enabled
                        && matches!(r.state, QuarkState::Excited | QuarkState::Thinking)
                })
                || self
                    .view
                    .tasks
                    .iter()
                    .any(|t| t.state == crate::model::tasks::TaskState::Working);
            if any_live_timer {
                let now_sec = chrono::Utc::now().timestamp();
                if self.last_live_timer_sec != Some(now_sec) {
                    self.last_live_timer_sec = Some(now_sec);
                    changed = true;
                }
            } else {
                self.last_live_timer_sec = None;
            }

            let now = std::time::Instant::now();
            let auto_refresh_github = super::actions::should_auto_refresh_github(
                self.prefs.repo_monitor,
                self.workspace_mode,
                self.git_remote_info.as_ref(),
                self.github_refresh_in_flight_seq,
                self.last_github_refresh,
                self.prefs.repo_monitor_interval_secs,
                now,
            );
            let remote_tab_initial_refresh = self.workspace_mode != super::WorkspaceMode::Selector
                && self.right_rail_tab == RightRailTab::Git
                && self.git_subtab == GitSubtab::Remote
                && self.github_issues.is_none()
                && self.github_status_msg.is_none()
                && self.github_refresh_in_flight_seq.is_none()
                && self.last_github_refresh.is_none();
            if auto_refresh_github || remote_tab_initial_refresh {
                self.refresh_remote_and_github(cx);
            }

            if changed {
                cx.notify();
            }
        }
    }

    pub(super) fn next_mission_plan_refresh_seq(&mut self) -> u64 {
        self.mission_plan_refresh_seq = self.mission_plan_refresh_seq.wrapping_add(1);
        self.mission_plan_refresh_seq
    }

    pub(super) fn refresh_mission_plan(&mut self, cx: &mut Context<Self>) {
        let root = crate::vcs::repo_root_of(&self.path).to_path_buf();
        let active_hint = self.last_plan_path.clone();
        let seq = self.next_mission_plan_refresh_seq();
        let root_bg = root.clone();
        let hint_bg = active_hint.clone();
        cx.spawn(async move |this, cx| {
            let (fp, base_branch, plan_paths, active_content, landed_commits) = cx
                .background_executor()
                .spawn(async move {
                    crate::vcs::clear_unmerged_commit_cache();
                    let fp = crate::vcs::branch_fingerprint(&root_bg);
                    let base_branch = hadron_gluon::worktree::default_branch(&root_bg);
                    let plan_paths = scan_all_plan_paths(&root_bg);
                    let target = hint_bg
                        .or_else(|| newest_plan_from_list_with_mtime(&plan_paths).map(|(_, p)| p));
                    let active_content = target.and_then(|rel| {
                        crate::sys::read_workspace_file(&root_bg, &rel).map(|body| (rel, body))
                    });
                    let landed_commits = active_content
                        .as_ref()
                        .map(|(_, body)| collect_plan_landed_commits(&root_bg, body, &base_branch))
                        .unwrap_or_default();
                    (fp, base_branch, plan_paths, active_content, landed_commits)
                })
                .await;
            let _ = this.update(cx, |chamber, cx| {
                let current_root = crate::vcs::repo_root_of(&chamber.path);
                if !should_apply_mission_plan_refresh(
                    chamber.mission_plan_refresh_seq,
                    seq,
                    current_root,
                    &root,
                    chamber.last_plan_path.as_deref(),
                    active_hint.as_deref(),
                ) {
                    return;
                }
                chamber.git_branch_fingerprint = Some(fp);
                chamber.git_base_branch = base_branch;
                chamber.cached_plan_paths = plan_paths;
                chamber.cached_active_plan_content = active_content;
                chamber.cached_plan_landed_commits = landed_commits;
                *chamber.cached_plan_dag.borrow_mut() = None;
                chamber.update_active_plan();
                chamber.fetch_missing_research_titles(cx);
                cx.notify();
            });
        })
        .detach();
    }
}

/// Resolve the active implementation plan for a workspace:
/// 1. Newest-first scan of messages for an explicit plan file reference (`plan_ref`) or mention that exists on disk.
/// 2. If no plan is explicitly referenced in messages, scan `.hadron/docs/plans/`, `docs/plans/`, and worktrees for the newest plan on disk.
#[cfg(test)]
pub(crate) fn resolve_active_plan(repo: &Path, messages: &[crate::model::MessageRow]) -> Option<String> {
    let all_plans = scan_all_plan_paths(repo);
    resolve_active_plan_with_plans(repo, messages, &all_plans)
}

pub(crate) fn resolve_active_plan_with_plans(
    _repo: &Path,
    messages: &[crate::model::MessageRow],
    all_plans: &[(std::time::SystemTime, String)],
) -> Option<String> {
    let newest_disk = newest_plan_from_list_with_mtime(all_plans);
    let newest_msg = resolve_active_plan_from_messages_with_plans_and_ts(messages, all_plans);

    match (newest_msg, newest_disk) {
        (Some((msg_ts, msg_plan)), Some((disk_mtime, disk_plan))) => {
            let msg_sys_time = std::time::SystemTime::from(msg_ts);
            if disk_mtime > msg_sys_time {
                Some(disk_plan)
            } else {
                Some(msg_plan)
            }
        }
        (Some((_, msg_plan)), None) => Some(msg_plan),
        (None, Some((_, disk_plan))) => Some(disk_plan),
        (None, None) => None,
    }
}

pub(crate) fn resolve_active_plan_from_messages_with_plans(
    _repo: &Path,
    messages: &[crate::model::MessageRow],
    all_plans: &[(std::time::SystemTime, String)],
) -> Option<String> {
    resolve_active_plan_from_messages_with_plans_and_ts(messages, all_plans)
        .map(|(_, plan)| plan)
}

fn resolve_active_plan_from_messages_with_plans_and_ts(
    messages: &[crate::model::MessageRow],
    all_plans: &[(std::time::SystemTime, String)],
) -> Option<(chrono::DateTime<chrono::Utc>, String)> {
    messages.iter().rev().find_map(|m| {
        find_plan_mention_in_text_with_plans(&m.body, all_plans)
            .map(|plan| (m.ts, plan))
    })
}

fn find_plan_mention_in_text_with_plans(
    text: &str,
    all_plans: &[(std::time::SystemTime, String)],
) -> Option<String> {
    if let Some(p) = hadron_gluon::skills::plan_ref(text) {
        let clean = p
            .strip_prefix("file://")
            .or_else(|| p.strip_prefix("file:"))
            .unwrap_or(&p);
        if let Some((_, rel)) = all_plans.iter().find(|(_, rel)| {
            rel == clean || rel.ends_with(&format!("/{clean}")) || clean.ends_with(rel.as_str())
        }) {
            return Some(rel.clone());
        }
    }

    if all_plans.is_empty() {
        return None;
    }

    let tokens: Vec<&str> = text
        .split(|c: char| c.is_whitespace() || c == '(' || c == ')' || c == '[' || c == ']' || c == '<' || c == '>' || c == '"' || c == '\'' || c == '`')
        .map(|t| t.trim_matches(|c: char| !c.is_ascii_alphanumeric() && c != '/' && c != '.' && c != '-' && c != '_'))
        .filter(|t| !t.is_empty())
        .collect();

    // 1. Direct path/filename match (e.g. "@master.md", "01-phase-1-reactive-orchestration-and-dag.md")
    for &tok in &tokens {
        let clean_tok = tok.strip_prefix('@').unwrap_or(tok);
        if clean_tok.ends_with(".md") {
            if let Some((_, rel)) = all_plans.iter().find(|(_, rel)| {
                rel == clean_tok || rel.ends_with(&format!("/{clean_tok}")) || rel.ends_with(clean_tok)
            }) {
                return Some(rel.clone());
            }
        }
    }

    // 2. Substring / fuzzy folder or filename match (e.g. "swarm-orchestration-and-teamwork/master.md" or typo in date "2026008-21-swarm...")
    for &tok in &tokens {
        let clean_tok = tok.strip_prefix('@').unwrap_or(tok);
        if clean_tok.contains("plan") || clean_tok.contains("swarm") || clean_tok.contains("capabilities") || clean_tok.ends_with(".md") {
            let needle = clean_tok.replace(|c: char| !c.is_ascii_alphanumeric(), "");
            if needle.len() >= 6 {
                if let Some((_, rel)) = all_plans.iter().find(|(_, rel)| {
                    let rel_clean = rel.replace(|c: char| !c.is_ascii_alphanumeric(), "");
                    rel_clean.contains(&needle) || needle.contains(&rel_clean)
                }) {
                    return Some(rel.clone());
                }
            }
        }
    }

    None
}

/// Scan all plan `.md` files across `.hadron/docs/plans/`, `docs/plans/`, and worktrees.
pub(crate) fn scan_all_plan_paths(repo: &Path) -> Vec<(std::time::SystemTime, String)> {
    let mut candidates: Vec<(std::time::SystemTime, String)> = Vec::new();

    let mut collect_plan_dir = |dir: &Path| {
        if let Ok(entries) = std::fs::read_dir(dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_file() && path.extension().and_then(|e| e.to_str()) == Some("md") {
                    let file_name = path.file_name().and_then(|f| f.to_str()).unwrap_or("");
                    if file_name.starts_with('.') {
                        continue;
                    }
                    let mtime = entry
                        .metadata()
                        .and_then(|m| m.modified())
                        .unwrap_or(std::time::SystemTime::UNIX_EPOCH);
                    if let Ok(rel) = path.strip_prefix(repo) {
                        candidates.push((mtime, rel.to_string_lossy().to_string()));
                    }
                } else if path.is_dir() {
                    if let Ok(sub_entries) = std::fs::read_dir(&path) {
                        for sub_entry in sub_entries.flatten() {
                            let sub_path = sub_entry.path();
                            if sub_path.is_file()
                                && sub_path.extension().and_then(|e| e.to_str()) == Some("md")
                            {
                                let sub_file_name =
                                    sub_path.file_name().and_then(|f| f.to_str()).unwrap_or("");
                                if sub_file_name.starts_with('.') {
                                    continue;
                                }
                                let mtime = sub_entry
                                    .metadata()
                                    .and_then(|m| m.modified())
                                    .unwrap_or(std::time::SystemTime::UNIX_EPOCH);
                                if let Ok(rel) = sub_path.strip_prefix(repo) {
                                    candidates.push((mtime, rel.to_string_lossy().to_string()));
                                }
                            }
                        }
                    }
                }
            }
        }
    };

    let check_dirs = [
        repo.join(".hadron").join("docs").join("plans"),
        repo.join("docs").join("plans"),
    ];

    for dir in &check_dirs {
        collect_plan_dir(dir);
    }

    let trees_dir = repo.join(".hadron").join("trees");
    if let Ok(tree_entries) = std::fs::read_dir(&trees_dir) {
        for tree_entry in tree_entries.flatten() {
            if tree_entry.path().is_dir() {
                let tree_path = tree_entry.path();
                let tree_plan_dirs = [
                    tree_path.join(".hadron").join("docs").join("plans"),
                    tree_path.join("docs").join("plans"),
                ];
                for dir in &tree_plan_dirs {
                    collect_plan_dir(dir);
                }
            }
        }
    }

    candidates.sort_by(|a, b| b.0.cmp(&a.0));
    candidates
}

fn extract_plan_date_prefix(name: &str) -> Option<String> {
    let bytes = name.as_bytes();
    if bytes.len() >= 10
        && bytes[0..4].iter().all(|b| b.is_ascii_digit())
        && bytes[4] == b'-'
        && bytes[5..7].iter().all(|b| b.is_ascii_digit())
        && bytes[7] == b'-'
        && bytes[8..10].iter().all(|b| b.is_ascii_digit())
    {
        Some(name[..10].to_string())
    } else {
        None
    }
}

fn plan_rel_date_prefix(rel: &str) -> Option<String> {
    let p = Path::new(rel);
    if let Some(parent) = p.parent() {
        let parent_name = parent.file_name().and_then(|f| f.to_str()).unwrap_or("");
        if parent_name != "plans" && !parent_name.is_empty() {
            if let Some(d) = extract_plan_date_prefix(parent_name) {
                return Some(d);
            }
        }
    }
    let file_name = p.file_name().and_then(|f| f.to_str()).unwrap_or("");
    extract_plan_date_prefix(file_name)
}

fn newest_plan_from_list_with_mtime(
    all_plans: &[(std::time::SystemTime, String)],
) -> Option<(std::time::SystemTime, String)> {
    let mut candidates = all_plans.to_vec();
    candidates.sort_by(|a, b| {
        let date_a = plan_rel_date_prefix(&a.1);
        let date_b = plan_rel_date_prefix(&b.1);
        let is_master_a = a.1.ends_with("master.md") || a.1.ends_with("index.md");
        let is_master_b = b.1.ends_with("master.md") || b.1.ends_with("index.md");
        match (&date_a, &date_b) {
            (Some(da), Some(db)) if da != db => db.cmp(da),
            _ => b
                .0
                .cmp(&a.0)
                .then_with(|| date_b.cmp(&date_a))
                .then_with(|| is_master_b.cmp(&is_master_a))
                .then_with(|| b.1.cmp(&a.1)),
        }
    });
    candidates.into_iter().next()
}

#[cfg(test)]
fn newest_plan_from_list(all_plans: &[(std::time::SystemTime, String)]) -> Option<String> {
    newest_plan_from_list_with_mtime(all_plans).map(|(_, rel)| rel)
}

/// Scan `.hadron/docs/plans/`, `docs/plans/`, and worktree trees for the most recently modified `.md` plan.
#[cfg(test)]
pub(crate) fn scan_newest_plan(repo: &Path) -> Option<String> {
    let candidates = scan_all_plan_paths(repo);
    newest_plan_from_list(&candidates)
}

pub(crate) fn format_plan_step_label(file_name: &str) -> String {
    if file_name == "master.md" || file_name == "index.md" {
        "Master Plan".to_string()
    } else if let Some(stripped) = file_name.strip_suffix(".md") {
        if let Some(pos) = stripped.find("-phase-") {
            let phase_part = &stripped[pos + 1..];
            let words: Vec<&str> = phase_part.split('-').collect();
            if words.len() >= 2 && words[0] == "phase" {
                if let Ok(n) = words[1].parse::<u32>() {
                    let rest = words[2..].join(" ");
                    if rest.is_empty() {
                        format!("Phase {n}")
                    } else {
                        format!("Phase {n}: {rest}")
                    }
                } else {
                    stripped.replace('-', " ")
                }
            } else {
                stripped.replace('-', " ")
            }
        } else if extract_plan_date_prefix(stripped).is_some() {
            format_suite_title(stripped)
        } else {
            stripped.replace('-', " ")
        }
    } else {
        file_name.to_string()
    }
}

pub(crate) fn format_suite_title(suite: &str) -> String {
    let parts: Vec<&str> = suite.split('-').collect();
    if parts.len() >= 4 && parts[0].len() == 4 && parts[1].len() == 2 && parts[2].len() == 2 {
        let date = format!("{}-{}-{}", parts[0], parts[1], parts[2]);
        let words: Vec<String> = parts[3..]
            .iter()
            .map(|w| {
                let mut c = w.chars();
                match c.next() {
                    None => String::new(),
                    Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
                }
            })
            .collect();
        let topic = words.join(" ");
        format!("{date} {topic}")
    } else {
        suite.replace('-', " ")
    }
}

/// An item in the Plan selector dropdown menu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum PlanDropdownItem {
    /// Section header / category (e.g. `📁 Current: 2026-08-21 Swarm Orchestration And Teamwork`)
    Header(String),
    /// Visual separator line between suites
    Separator,
    /// Selectable plan item
    Plan {
        /// Display label inside the dropdown menu (e.g. `Master Plan`, `Phase 1: Reactive Orchestration And DAG`)
        label: String,
        /// Relative path from repo root (e.g. `.hadron/docs/plans/.../master.md`)
        rel_path: String,
        /// Whether this plan is currently viewed/active
        is_active: bool,
    },
}

/// Discover and organize plans across `.hadron/docs/plans/`, `docs/plans/`, and worktrees into
/// chronological newest-first order across both multi-plan folder suites and single-file plans.
#[cfg(test)]
pub(crate) fn scan_plan_dropdown_items(repo: &Path, active_plan_rel: &str) -> Vec<PlanDropdownItem> {
    let all_paths = scan_all_plan_paths(repo);
    build_plan_dropdown_items(&all_paths, active_plan_rel)
}

pub(crate) fn build_plan_dropdown_items(
    all_paths: &[(std::time::SystemTime, String)],
    active_plan_rel: &str,
) -> Vec<PlanDropdownItem> {
    if all_paths.is_empty() {
        return Vec::new();
    }

    #[derive(Debug, Clone)]
    struct PlanEntry {
        mtime: std::time::SystemTime,
        rel: String,
        suite: Option<String>,
        file_name: String,
    }

    let mut entries: Vec<PlanEntry> = Vec::new();
    let active_p = Path::new(active_plan_rel);
    let active_suite = if let Some(parent) = active_p.parent() {
        let parent_name = parent.file_name().and_then(|f| f.to_str()).unwrap_or("");
        if parent_name != "plans" && !parent_name.is_empty() {
            Some(parent_name.to_string())
        } else {
            None
        }
    } else {
        None
    };

    for (mtime, rel) in all_paths {
        let p = Path::new(rel);
        let file_name = p.file_name().and_then(|f| f.to_str()).unwrap_or("").to_string();
        let suite = if let Some(parent) = p.parent() {
            let parent_name = parent.file_name().and_then(|f| f.to_str()).unwrap_or("");
            if parent_name != "plans" && !parent_name.is_empty() {
                Some(parent_name.to_string())
            } else {
                None
            }
        } else {
            None
        };

        entries.push(PlanEntry {
            mtime: *mtime,
            rel: rel.clone(),
            suite,
            file_name,
        });
    }

    // Group folder suites by suite name; treat each single-file root plan (`suite == None`)
    // as its own chronological bucket so single-file plans and multi-plan folder suites
    // are interleaved strictly newest-first.
    let mut suite_groups: std::collections::BTreeMap<String, Vec<PlanEntry>> =
        std::collections::BTreeMap::new();
    let mut standalone_entries: Vec<PlanEntry> = Vec::new();
    for entry in entries {
        if let Some(ref s) = entry.suite {
            suite_groups.entry(s.clone()).or_default().push(entry);
        } else {
            standalone_entries.push(entry);
        }
    }

    struct SuiteBucket {
        suite: Option<String>,
        sort_key: String,
        date_prefix: Option<String>,
        max_mtime: std::time::SystemTime,
        is_active_bucket: bool,
        entries: Vec<PlanEntry>,
    }

    let mut buckets: Vec<SuiteBucket> = Vec::new();
    for (suite_name, mut list) in suite_groups {
        let max_mtime = list
            .iter()
            .map(|e| e.mtime)
            .max()
            .unwrap_or(std::time::SystemTime::UNIX_EPOCH);
        list.sort_by(|a, b| {
            let is_master_a = a.file_name == "master.md" || a.file_name == "index.md";
            let is_master_b = b.file_name == "master.md" || b.file_name == "index.md";
            is_master_b
                .cmp(&is_master_a)
                .then_with(|| a.file_name.cmp(&b.file_name))
        });
        let is_active_bucket = active_suite.as_deref() == Some(suite_name.as_str());
        let date_prefix = extract_plan_date_prefix(&suite_name);
        buckets.push(SuiteBucket {
            suite: Some(suite_name.clone()),
            sort_key: suite_name,
            date_prefix,
            max_mtime,
            is_active_bucket,
            entries: list,
        });
    }

    for entry in standalone_entries {
        let stem = entry.file_name.strip_suffix(".md").unwrap_or(&entry.file_name).to_string();
        let date_prefix = extract_plan_date_prefix(&entry.file_name);
        let is_active_bucket = entry.rel == active_plan_rel;
        let max_mtime = entry.mtime;
        buckets.push(SuiteBucket {
            suite: None,
            sort_key: stem,
            date_prefix,
            max_mtime,
            is_active_bucket,
            entries: vec![entry],
        });
    }

    // Sort all buckets strictly chronologically (newest first), regardless of whether a plan
    // is a single-file root plan or a multi-plan folder suite:
    // 1. YYYY-MM-DD date prefix descending when both buckets carry distinct date prefixes
    // 2. Filesystem mtime descending
    // 3. Sort key descending as deterministic tie-breaker
    buckets.sort_by(|a, b| match (&a.date_prefix, &b.date_prefix) {
        (Some(da), Some(db)) if da != db => db.cmp(da),
        _ => b
            .max_mtime
            .cmp(&a.max_mtime)
            .then_with(|| b.sort_key.cmp(&a.sort_key)),
    });

    let total_buckets = buckets.len();
    let mut dropdown_items = Vec::new();

    for (i, bucket) in buckets.into_iter().enumerate() {
        if i > 0 {
            dropdown_items.push(PlanDropdownItem::Separator);
        }

        let formatted = format_suite_title(&bucket.sort_key);
        let icon = if bucket.suite.is_some() { "📁" } else { "📄" };
        let header_title = if bucket.is_active_bucket && total_buckets > 1 {
            format!("{icon} Current: {formatted}")
        } else {
            format!("{icon} {formatted}")
        };

        dropdown_items.push(PlanDropdownItem::Header(header_title));

        for entry in bucket.entries {
            let label = format_plan_step_label(&entry.file_name);
            let is_active = entry.rel == active_plan_rel;
            dropdown_items.push(PlanDropdownItem::Plan {
                label,
                rel_path: entry.rel,
                is_active,
            });
        }
    }

    dropdown_items
}

/// Pure sequence-guard predicate shared by `refresh_git_worktrees` and `WorkspaceScan`
/// so stale background branch-diff replies cannot overwrite a newer selection or closed panel.
pub(in crate::app) fn should_apply_branch_diff_update(
    expected_seq: u64,
    current_seq: u64,
    selected_branch_is_some: bool,
    branch_diff_loading: bool,
) -> bool {
    expected_seq == current_seq && selected_branch_is_some && !branch_diff_loading
}

/// Pure sequence, repo-root, and target-plan guard for `refresh_mission_plan` so rapid
/// plan dropdown switches or project switches drop stale background plan reads.
pub(in crate::app) fn should_apply_mission_plan_refresh(
    current_seq: u64,
    request_seq: u64,
    current_repo_root: &Path,
    request_repo_root: &Path,
    current_target_plan: Option<&str>,
    request_target_plan: Option<&str>,
) -> bool {
    current_seq == request_seq
        && current_repo_root == request_repo_root
        && current_target_plan == request_target_plan
}

fn gluon_running_edge(last: bool, now: bool) -> Option<bool> {
    (last != now).then_some(now)
}

pub(super) fn branch_head_oid(
    local: Option<&[crate::vcs::BranchInfo]>,
    remote: Option<&[crate::vcs::BranchInfo]>,
    target: &str,
) -> Option<String> {
    if target == "HEAD" {
        return local
            .and_then(|branches| branches.iter().find(|b| b.is_current))
            .map(|b| b.head.clone());
    }
    local
        .and_then(|branches| branches.iter().find(|b| b.name == target))
        .or_else(|| remote.and_then(|branches| branches.iter().find(|b| b.name == target)))
        .map(|b| b.head.clone())
}

/// Only invalidate `cached_three_way_diff` on a branch fingerprint change when
/// either `base_branch` or the active 3-way target ref (`selected_branch` or
/// `HEAD`) actually moved. Unrelated sibling branch commits leave the cache warm.
pub(super) fn should_invalidate_three_way_on_branch_scan(
    selected_branch: Option<&str>,
    base_branch: &str,
    old_local: Option<&[crate::vcs::BranchInfo]>,
    old_remote: Option<&[crate::vcs::BranchInfo]>,
    new_local: Option<&[crate::vcs::BranchInfo]>,
    new_remote: Option<&[crate::vcs::BranchInfo]>,
) -> bool {
    if old_local.is_none() || new_local.is_none() {
        return true;
    }
    let old_base = branch_head_oid(old_local, old_remote, base_branch);
    let new_base = branch_head_oid(new_local, new_remote, base_branch);
    if old_base != new_base {
        return true;
    }
    let target = selected_branch.unwrap_or("HEAD");
    let old_target = branch_head_oid(old_local, old_remote, target);
    let new_target = branch_head_oid(new_local, new_remote, target);
    old_target != new_target
}

/// Only invalidate `cached_three_way_diff` on a `working_diff` change when
/// comparing the working tree (`selected_branch.is_none()`) or when an inspected
/// branch file's working-tree diff changed.
pub(super) fn should_invalidate_three_way_on_working_diff(
    selected_branch: Option<&str>,
    old_working: Option<&[crate::vcs::FileDiff]>,
    new_working: Option<&[crate::vcs::FileDiff]>,
    branch_diff: Option<&[crate::vcs::FileDiff]>,
) -> bool {
    if selected_branch.is_none() {
        return true;
    }
    let Some(branch_files) = branch_diff else {
        return true;
    };
    let branch_paths: std::collections::HashSet<&str> =
        branch_files.iter().map(|f| f.path.as_str()).collect();
    let old_by_path: std::collections::HashMap<&str, &crate::vcs::FileDiff> = old_working
        .unwrap_or(&[])
        .iter()
        .filter(|f| branch_paths.contains(f.path.as_str()))
        .map(|f| (f.path.as_str(), f))
        .collect();
    let new_by_path: std::collections::HashMap<&str, &crate::vcs::FileDiff> = new_working
        .unwrap_or(&[])
        .iter()
        .filter(|f| branch_paths.contains(f.path.as_str()))
        .map(|f| (f.path.as_str(), f))
        .collect();
    old_by_path != new_by_path
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gluon_running_edge_fires_only_on_transitions() {
        assert_eq!(gluon_running_edge(true, false), Some(false)); // running → stopped
        assert_eq!(gluon_running_edge(false, true), Some(true)); // stopped → running
        assert_eq!(gluon_running_edge(true, true), None); // steady running, no re-toast
        assert_eq!(gluon_running_edge(false, false), None); // steady stopped, no re-toast
    }

    #[test]
    fn test_calculate_collapsed_tasks_path_changed() {
        let tasks = vec![
            ("Task 1".to_string(), vec![("Step 1".to_string(), true), ("Step 2".to_string(), false)]),
            ("Task 2".to_string(), vec![("Step 3".to_string(), false)]),
        ];
        let mut plan_collapsed_tasks = std::collections::HashSet::new();
        let mut last_incomplete_task = None;

        Chamber::calculate_collapsed_tasks(&tasks, &mut plan_collapsed_tasks, &mut last_incomplete_task, true);

        assert_eq!(plan_collapsed_tasks.len(), 1);
        assert!(plan_collapsed_tasks.contains("Task 2"));
        assert!(!plan_collapsed_tasks.contains("Task 1"));
        assert_eq!(last_incomplete_task, Some("Task 1".to_string()));
    }

    #[test]
    fn test_calculate_collapsed_tasks_transition() {
        let tasks = vec![
            ("Task 1".to_string(), vec![("Step 1".to_string(), true), ("Step 2".to_string(), true)]),
            ("Task 2".to_string(), vec![("Step 3".to_string(), false)]),
        ];
        let mut plan_collapsed_tasks = std::collections::HashSet::new();
        plan_collapsed_tasks.insert("Task 2".to_string());
        let mut last_incomplete_task = Some("Task 1".to_string());

        Chamber::calculate_collapsed_tasks(&tasks, &mut plan_collapsed_tasks, &mut last_incomplete_task, false);

        assert_eq!(plan_collapsed_tasks.len(), 1);
        assert!(plan_collapsed_tasks.contains("Task 1"));
        assert!(!plan_collapsed_tasks.contains("Task 2"));
        assert_eq!(last_incomplete_task, Some("Task 2".to_string()));
    }

    #[test]
    fn test_calculate_collapsed_tasks_no_change() {
        let tasks = vec![
            ("Task 1".to_string(), vec![("Step 1".to_string(), true), ("Step 2".to_string(), false)]),
            ("Task 2".to_string(), vec![("Step 3".to_string(), false)]),
        ];
        let mut plan_collapsed_tasks = std::collections::HashSet::new();
        plan_collapsed_tasks.insert("Task 2".to_string());
        let mut last_incomplete_task = Some("Task 1".to_string());

        Chamber::calculate_collapsed_tasks(&tasks, &mut plan_collapsed_tasks, &mut last_incomplete_task, false);

        assert!(plan_collapsed_tasks.contains("Task 2"));
        assert!(!plan_collapsed_tasks.contains("Task 1"));
        assert_eq!(last_incomplete_task, Some("Task 1".to_string()));
    }

    #[test]
    fn test_scan_newest_plan_finds_latest_file() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let hadron_plans = root.join(".hadron").join("docs").join("plans");
        std::fs::create_dir_all(&hadron_plans).unwrap();

        let plan1 = hadron_plans.join("2026-08-01-old-plan.md");
        std::fs::write(&plan1, "# Old Plan\n- [x] Step 1\n").unwrap();

        let plan2 = hadron_plans.join("2026-08-14-new-plan.md");
        std::fs::write(&plan2, "# New Plan\n- [ ] Step 1\n").unwrap();

        let found = scan_newest_plan(root);
        assert!(found.is_some());
        let found_str = found.unwrap();
        assert!(found_str.contains("2026-08-14-new-plan.md"), "expected new plan, got {found_str}");

        // Now test resolve_active_plan with messages referencing the older plan explicitly
        let messages = vec![
            crate::model::MessageRow {
                from: "Human".to_string(),
                to: None,
                body: "Execute `2026-08-01-old-plan.md` in .hadron/docs/plans/2026-08-01-old-plan.md".to_string(),
                kind_label: "message",
                usage: None,
                ts: chrono::Utc::now(),
                legacy_used_tokens: None,
                turn: None,
                severity: None,
                receipt: None,
            }
        ];
        let resolved = resolve_active_plan(root, &messages);
        assert!(resolved.is_some());
        assert!(resolved.unwrap().contains("2026-08-01-old-plan.md"));
    }

    #[test]
    fn test_scan_plan_dropdown_items_single_suite() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let subfolder = root.join(".hadron").join("docs").join("plans").join("2026-08-19-test-plan");
        std::fs::create_dir_all(&subfolder).unwrap();

        let master = subfolder.join("master.md");
        std::fs::write(&master, "# Master\n- [ ] Step 1\n").unwrap();

        let p1 = subfolder.join("01-phase-1-setup.md");
        std::fs::write(&p1, "# Phase 1\n- [ ] Step 1\n").unwrap();

        let p2 = subfolder.join("02-phase-2-build.md");
        std::fs::write(&p2, "# Phase 2\n- [ ] Step 1\n").unwrap();

        let active_rel = ".hadron/docs/plans/2026-08-19-test-plan/master.md";
        let items = scan_plan_dropdown_items(root, active_rel);

        let plan_items: Vec<_> = items.iter().filter_map(|item| match item {
            PlanDropdownItem::Plan { label, rel_path, is_active } => Some((label.as_str(), rel_path.as_str(), *is_active)),
            _ => None,
        }).collect();

        assert_eq!(plan_items.len(), 3);
        assert_eq!(plan_items[0], ("Master Plan", ".hadron/docs/plans/2026-08-19-test-plan/master.md", true));
        assert_eq!(plan_items[1], ("Phase 1: setup", ".hadron/docs/plans/2026-08-19-test-plan/01-phase-1-setup.md", false));
        assert_eq!(plan_items[2], ("Phase 2: build", ".hadron/docs/plans/2026-08-19-test-plan/02-phase-2-build.md", false));
    }

    #[test]
    fn test_multi_suite_plan_scanning_and_switching() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let suite1 = root.join(".hadron").join("docs").join("plans").join("2026-08-19-twenty-capabilities");
        let suite2 = root.join(".hadron").join("docs").join("plans").join("2026-08-21-swarm-orchestration");
        std::fs::create_dir_all(&suite1).unwrap();
        std::fs::create_dir_all(&suite2).unwrap();

        std::fs::write(suite1.join("master.md"), "# Twenty Caps Master\n").unwrap();
        std::fs::write(suite1.join("01-phase-1-quick-dx.md"), "# Phase 1\n").unwrap();
        std::fs::write(suite2.join("master.md"), "# Swarm Master\n").unwrap();
        std::fs::write(suite2.join("01-phase-1-reactive-dag.md"), "# Phase 1 DAG\n").unwrap();

        let active_rel = ".hadron/docs/plans/2026-08-19-twenty-capabilities/master.md";
        let items = scan_plan_dropdown_items(root, active_rel);

        let plan_items: Vec<_> = items.iter().filter_map(|item| match item {
            PlanDropdownItem::Plan { rel_path, is_active, .. } => Some((rel_path.as_str(), *is_active)),
            _ => None,
        }).collect();

        assert_eq!(plan_items.len(), 4);

        // Chronological newest-first: 2026-08-21 comes first, 2026-08-19 second (with active marker preserved)
        assert!(plan_items[0].0.contains("2026-08-21-swarm-orchestration/master.md"));
        assert!(!plan_items[0].1);
        assert!(plan_items[1].0.contains("2026-08-21-swarm-orchestration/01-phase-1-reactive-dag.md"));
        assert!(!plan_items[1].1);
        assert!(plan_items[2].0.contains("2026-08-19-twenty-capabilities/master.md"));
        assert!(plan_items[2].1);
        assert!(plan_items[3].0.contains("2026-08-19-twenty-capabilities/01-phase-1-quick-dx.md"));
        assert!(!plan_items[3].1);
    }

    #[test]
    fn test_chronological_interleaving_single_and_suite_plans_and_autoselect() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let plans_dir = root.join(".hadron").join("docs").join("plans");
        let suite_old = plans_dir.join("2026-08-19-twenty-capabilities");
        let suite_new = plans_dir.join("2026-08-21-swarm-orchestration");
        std::fs::create_dir_all(&suite_old).unwrap();
        std::fs::create_dir_all(&suite_new).unwrap();

        std::fs::write(suite_old.join("master.md"), "# Twenty Caps\n").unwrap();
        let single_mid = plans_dir.join("2026-08-20-single-file-plan.md");
        std::fs::write(&single_mid, "# Single Mid Plan\n").unwrap();
        let single_newest = plans_dir.join("2026-08-22-latest-hotfix.md");
        std::fs::write(&single_newest, "# Latest Hotfix\n").unwrap();
        std::fs::write(suite_new.join("master.md"), "# Swarm Master\n").unwrap();

        let items = scan_plan_dropdown_items(root, ".hadron/docs/plans/2026-08-20-single-file-plan.md");
        let plan_paths: Vec<_> = items
            .iter()
            .filter_map(|item| match item {
                PlanDropdownItem::Plan { rel_path, .. } => Some(rel_path.as_str()),
                _ => None,
            })
            .collect();

        assert_eq!(plan_paths.len(), 4);
        assert!(plan_paths[0].ends_with("2026-08-22-latest-hotfix.md"));
        assert!(plan_paths[1].ends_with("2026-08-21-swarm-orchestration/master.md"));
        assert!(plan_paths[2].ends_with("2026-08-20-single-file-plan.md"));
        assert!(plan_paths[3].ends_with("2026-08-19-twenty-capabilities/master.md"));

        // Verify auto-selection prefers a newly created/modified plan on disk over an older message mention
        let old_msg_ts = chrono::Utc::now() - chrono::Duration::seconds(60);
        let messages = vec![crate::model::MessageRow {
            from: "Human".to_string(),
            to: None,
            body: "Old message mentioning .hadron/docs/plans/2026-08-19-twenty-capabilities/master.md".to_string(),
            kind_label: "message",
            usage: None,
            ts: old_msg_ts,
            legacy_used_tokens: None,
            turn: None,
            severity: None,
            receipt: None,
        }];
        let resolved = resolve_active_plan(root, &messages).unwrap();
        assert!(
            resolved.ends_with("2026-08-22-latest-hotfix.md"),
            "expected newest plan created after old message, got {resolved}"
        );
    }

    #[test]
    fn test_scan_plan_dropdown_items_structure() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let suite1 = root.join(".hadron").join("docs").join("plans").join("2026-08-21-swarm-orchestration-and-teamwork");
        let suite2 = root.join(".hadron").join("docs").join("plans").join("2026-08-19-twenty-capabilities");
        std::fs::create_dir_all(&suite1).unwrap();
        std::fs::create_dir_all(&suite2).unwrap();

        std::fs::write(suite1.join("master.md"), "# Swarm Master\n").unwrap();
        std::fs::write(suite1.join("01-phase-1-reactive-dag.md"), "# Phase 1 DAG\n").unwrap();
        std::fs::write(suite2.join("master.md"), "# Twenty Caps Master\n").unwrap();

        let active_rel = ".hadron/docs/plans/2026-08-21-swarm-orchestration-and-teamwork/01-phase-1-reactive-dag.md";
        let items = scan_plan_dropdown_items(root, active_rel);

        // First item is Current header for suite 1
        match &items[0] {
            PlanDropdownItem::Header(h) => {
                assert!(h.contains("Current:"), "header should mark current suite: {h}");
                assert!(h.contains("Swarm Orchestration And Teamwork"), "header title: {h}");
            }
            other => panic!("expected Header, got {other:?}"),
        }

        // Next items are master.md and 01-phase-1
        match &items[1] {
            PlanDropdownItem::Plan { label, is_active, .. } => {
                assert_eq!(label, "Master Plan");
                assert!(!is_active);
            }
            other => panic!("expected Plan, got {other:?}"),
        }

        match &items[2] {
            PlanDropdownItem::Plan { label, is_active, .. } => {
                assert_eq!(label, "Phase 1: reactive dag");
                assert!(is_active, "01-phase-1 should be active");
            }
            other => panic!("expected Plan, got {other:?}"),
        }

        // Separator between suites
        assert_eq!(items[3], PlanDropdownItem::Separator);

        // Suite 2 header
        match &items[4] {
            PlanDropdownItem::Header(h) => {
                assert!(h.contains("Twenty Capabilities"), "header title: {h}");
            }
            other => panic!("expected Header, got {other:?}"),
        }
    }

    #[test]
    fn test_plan_resolution_from_mentions_and_urls() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let suite = root.join(".hadron").join("docs").join("plans").join("2026-08-21-swarm-orchestration-and-teamwork");
        std::fs::create_dir_all(&suite).unwrap();
        let master = suite.join("master.md");
        std::fs::write(&master, "# Swarm Master\n").unwrap();

        // 1. file:// URL resolution
        let file_url = format!("file://{}", master.display());
        let messages = vec![
            crate::model::MessageRow {
                from: "Agy".to_string(),
                to: None,
                body: format!("Check [{}]({}) for details", master.display(), file_url),
                kind_label: "message",
                usage: None,
                ts: chrono::Utc::now(),
                legacy_used_tokens: None,
                turn: None,
                severity: None,
                receipt: None,
            }
        ];
        let resolved = resolve_active_plan(root, &messages);
        assert!(resolved.is_some());
        assert!(resolved.unwrap().contains("2026-08-21-swarm-orchestration-and-teamwork/master.md"));

        // 2. @mention resolution
        let messages_mention = vec![
            crate::model::MessageRow {
                from: "Human".to_string(),
                to: None,
                body: "@.hadron/docs/plans/2026-08-21-swarm-orchestration-and-teamwork/master.md".to_string(),
                kind_label: "message",
                usage: None,
                ts: chrono::Utc::now(),
                legacy_used_tokens: None,
                turn: None,
                severity: None,
                receipt: None,
            }
        ];
        let resolved_mention = resolve_active_plan(root, &messages_mention);
        assert!(resolved_mention.is_some());
        assert!(resolved_mention.unwrap().contains("2026-08-21-swarm-orchestration-and-teamwork/master.md"));

        // 3. Typo-tolerant folder mention resolution (e.g. "2026008-21-swarm...")
        let messages_typo = vec![
            crate::model::MessageRow {
                from: "Human".to_string(),
                to: None,
                body: "@.hadron/docs/plans/2026008-21-swarm-orchestration-and-teamwork/master.md".to_string(),
                kind_label: "message",
                usage: None,
                ts: chrono::Utc::now(),
                legacy_used_tokens: None,
                turn: None,
                severity: None,
                receipt: None,
            }
        ];
        let resolved_typo = resolve_active_plan(root, &messages_typo);
        assert!(resolved_typo.is_some());
        assert!(resolved_typo.unwrap().contains("2026-08-21-swarm-orchestration-and-teamwork/master.md"));
    }

    #[test]
    fn test_scan_all_plan_paths_includes_worktree_plans() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();

        let wt_plan_dir = root.join(".hadron").join("trees").join("quark-1").join("docs").join("plans");
        std::fs::create_dir_all(&wt_plan_dir).unwrap();
        let plan_file = wt_plan_dir.join("2026-10-29-quark-plan.md");
        std::fs::write(&plan_file, "# Worktree Plan\n").unwrap();

        let plans = scan_all_plan_paths(root);
        assert!(
            plans.iter().any(|(_, path)| path.contains("2026-10-29-quark-plan.md")),
            "expected worktree plan to be scanned, got: {plans:?}"
        );
    }

    #[test]
    fn test_gather_overdue_schedule_jobs_fast_returns_empty_when_unscheduled() {
        let temp = tempfile::tempdir().unwrap();
        let jobs = gather_overdue_schedule_jobs(temp.path());
        assert!(jobs.is_empty());
    }

    #[test]
    fn test_gather_schedule_snapshot_pre_evaluates_due_statuses() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();

        let empty = gather_schedule_snapshot(root);
        assert!(empty.registry.jobs.is_empty());
        assert!(empty.due_statuses.is_empty());

        let mut reg = hadron_lattice::ScheduleRegistry::default();
        let mut job = hadron_lattice::ScheduledJob::new(
            "hourly-check",
            "Hourly Check",
            "hourly-check",
            "* * * * *",
        );
        job.last_run_at = Some(chrono::Utc::now() - chrono::Duration::hours(2));
        reg.upsert_job(job);
        reg.save(root).unwrap();

        // Without TASK.md, background snapshot pre-evaluates MissingTask.
        let snap_missing = gather_schedule_snapshot(root);
        assert_eq!(snap_missing.registry.jobs.len(), 1);
        assert!(matches!(
            snap_missing.due_statuses.get("hourly-check"),
            Some(hadron_lattice::DueStatus::MissingTask { .. })
        ));

        // With TASK.md present, background snapshot pre-evaluates OverdueAsk / Due.
        hadron_lattice::ScheduleRegistry::save_task_markdown(root, "hourly-check", "# Task")
            .unwrap();
        let snap_present = gather_schedule_snapshot(root);
        assert!(!matches!(
            snap_present.due_statuses.get("hourly-check"),
            Some(hadron_lattice::DueStatus::MissingTask { .. }) | None
        ));
    }

    #[test]
    fn should_sync_polled_events_rejects_stale_poll_after_clear() {
        let old_session: Vec<Event> = (0..10)
            .map(|i| Event::new(Actor::Human, None, Kind::Message { body: format!("msg {i}") }))
            .collect();
        let post_clear = vec![
            Event::new(
                Actor::Human,
                None,
                Kind::Command {
                    cmd: "/clear".into(),
                    exit: 0,
                    out_summary: "reset".into(),
                },
            ),
            Event::new(Actor::Human, None, Kind::ModeSet { mode: Mode::Bypass }),
        ];

        // When an in-flight FieldPoll captured `old_session` before `/clear` bumped the write
        // epoch (`poll_is_fresh == false`), `should_sync_polled_events` MUST reject it so the
        // old chat never flashes back for 1 second after `/clear`.
        assert!(!should_sync_polled_events(
            &post_clear,
            post_clear.len(),
            &old_session,
            false
        ));
    }

    #[test]
    fn should_sync_polled_events_rejects_stale_poll_behind_local_append() {
        let e1 = Event::new(Actor::Human, None, Kind::Message { body: "first".into() });
        let e2 = Event::new(Actor::Human, None, Kind::Message { body: "second".into() });
        let local = vec![e1.clone(), e2];
        let polled = vec![e1];

        assert!(!should_sync_polled_events(&local, local.len(), &polled, true));
    }

    #[test]
    fn should_sync_polled_events_syncs_when_local_events_desynced_from_view() {
        let e1 = Event::new(Actor::Human, None, Kind::Message { body: "first".into() });
        let e2 = Event::new(Actor::Human, None, Kind::Message { body: "second".into() });
        let polled = vec![e1, e2];

        // Even if `view_message_len` already equals `polled.len()`, an empty `local_events`
        // must sync so the first local append does not wipe prior chat history.
        assert!(should_sync_polled_events(&[], 2, &polled, true));
    }

    #[test]
    fn field_write_queue_epoch_and_quiescent_read_guard() {
        let temp = tempfile::tempdir().unwrap();
        let field_path = temp.path().join("field.jsonl");
        let ev = Event::new(Actor::Human, None, Kind::Message { body: "hello".into() });
        io::append_event(&field_path, &ev).unwrap();

        let q = FieldWriteQueue::new();
        assert_eq!(q.current_epoch(), 0);
        let (read_evs, epoch) = q.read_events_if_quiescent(&field_path);
        assert_eq!(epoch, Some(0));
        assert_eq!(read_evs.unwrap().len(), 1);
        assert!(q.is_poll_fresh(Some(0)));

        // Bumping epoch invalidates any poll from epoch 0.
        q.bump_epoch();
        assert!(!q.is_poll_fresh(Some(0)));
        assert!(q.is_poll_fresh(Some(1)));
    }

    #[test]
    fn gather_dream_summary_reads_persisted_summary_off_thread_path() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        assert_eq!(gather_dream_summary(root), None);

        let nucleus_dir = root.join(".hadron").join("nucleus");
        std::fs::create_dir_all(&nucleus_dir).unwrap();
        let summary = hadron_lattice::dream::DreamSummary {
            schema_version: hadron_lattice::dream::DREAM_SUMMARY_SCHEMA_VERSION,
            notes_scanned: 14,
            notes_cleaned: 2,
            stale_worktrees_found: 1,
            orphan_notes: vec!["orphan-note".to_string()],
            dead_index_links: vec!["dead-link".to_string()],
            duplicate_index_slugs: vec![],
            cold_notes: vec!["cold-note".to_string()],
            oversized_feature_rows: vec![],
            timestamp: 1_700_000_000,
        };
        hadron_lattice::dream::save_dream_summary(&nucleus_dir, &summary).unwrap();
        assert_eq!(gather_dream_summary(root), Some(summary));
    }

    #[test]
    fn probe_gluon_running_detects_missing_stale_and_flocked_lock_file() {
        let temp = tempfile::tempdir().unwrap();
        let hadron_dir = temp.path().join(".hadron");
        std::fs::create_dir_all(&hadron_dir).unwrap();
        let field_path = hadron_dir.join("field.jsonl");

        assert!(
            !probe_gluon_running(&field_path),
            "missing gluon.lock must report not running"
        );

        // Unlocked lock file containing a non-gluon PID (the test runner) must report false.
        let lock_path = hadron_dir.join("gluon.lock");
        std::fs::write(&lock_path, format!("{}\n", std::process::id())).unwrap();
        assert!(
            !probe_gluon_running(&field_path),
            "unlocked gluon.lock with non-hadron-gluon PID must report not running"
        );

        #[cfg(unix)]
        {
            use std::os::unix::io::AsRawFd;
            let lock_file = std::fs::OpenOptions::new()
                .read(true)
                .write(true)
                .open(&lock_path)
                .unwrap();
            assert_eq!(
                unsafe { libc::flock(lock_file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) },
                0,
                "test should acquire exclusive flock on gluon.lock"
            );
            assert!(
                probe_gluon_running(&field_path),
                "exclusively flocked gluon.lock must report running"
            );
            // Explicitly unlock before closing: parallel tests (e.g. PTY spawns)
            // fork() in the same process, and a pre-exec child momentarily inherits
            // a duplicate fd to this open file description, keeping flock held
            // across close(fd) until execve(). LOCK_UN releases it immediately.
            assert_eq!(
                unsafe { libc::flock(lock_file.as_raw_fd(), libc::LOCK_UN) },
                0,
                "test should release exclusive flock on gluon.lock"
            );
            drop(lock_file);
            assert!(
                !probe_gluon_running(&field_path),
                "releasing flock on gluon.lock must report not running"
            );
        }
    }

    #[test]
    fn should_scan_skills_on_poll_gates_light_polls_after_initial_load() {
        assert!(should_scan_skills_on_poll(false, false));
        assert!(!should_scan_skills_on_poll(false, true));
        assert!(should_scan_skills_on_poll(true, false));
        assert!(should_scan_skills_on_poll(true, true));
    }

    #[test]
    fn gather_custom_skill_ids_for_poll_skips_when_already_loaded_on_light_poll() {
        let temp = tempfile::tempdir().unwrap();
        let skills_dir = temp.path().join(".hadron").join("skills");
        std::fs::create_dir_all(&skills_dir).unwrap();
        std::fs::write(
            skills_dir.join("evolve.md"),
            "---\nname: evolve\ndescription: Evolve skill\n---\nBody\n",
        )
        .unwrap();

        assert_eq!(
            gather_custom_skill_ids_for_poll(temp.path(), false, true),
            None,
            "light polls must skip disk skill scan once skills are already loaded"
        );
        let initial = gather_custom_skill_ids_for_poll(temp.path(), false, false)
            .expect("initial light poll before skills loaded must scan skills");
        assert!(initial.iter().any(|s| s == "evolve"));

        let rescan = gather_custom_skill_ids_for_poll(temp.path(), true, true)
            .expect("workspace scan tick must refresh skills");
        assert!(rescan.iter().any(|s| s == "evolve"));
    }

    #[test]
    fn resolve_base_branch_falls_back_to_main_when_not_git_ready() {
        let temp = tempfile::tempdir().unwrap();
        assert_eq!(resolve_base_branch(temp.path(), false), "main");
    }

    #[test]
    fn workspace_scan_and_plan_landed_commits_support_master_base_branch() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let run_git = |args: &[&str]| {
            let out = hadron_lattice::wsl::git_command(root)
                .args(args)
                .output()
                .expect("spawn git");
            assert!(
                out.status.success(),
                "git {:?} failed: {}",
                args,
                String::from_utf8_lossy(&out.stderr)
            );
            String::from_utf8_lossy(&out.stdout).trim().to_string()
        };

        run_git(&["init", "-b", "master"]);
        run_git(&["config", "user.name", "Test"]);
        run_git(&["config", "user.email", "test@example.com"]);
        std::fs::write(root.join("README.md"), "base\n").unwrap();
        run_git(&["add", "README.md"]);
        run_git(&["commit", "-m", "init"]);
        let base_sha = run_git(&["rev-parse", "--short=8", "HEAD"]);

        run_git(&["checkout", "-b", "feat/merged"]);
        std::fs::write(root.join("merged.txt"), "merged\n").unwrap();
        run_git(&["add", "merged.txt"]);
        run_git(&["commit", "-m", "merged work"]);
        let merged_sha = run_git(&["rev-parse", "--short=8", "HEAD"]);
        run_git(&["checkout", "master"]);
        run_git(&["merge", "--ff-only", "feat/merged"]);

        run_git(&["checkout", "-b", "feat/unmerged"]);
        std::fs::write(root.join("unmerged.txt"), "wip\n").unwrap();
        run_git(&["add", "unmerged.txt"]);
        run_git(&["commit", "-m", "unmerged work"]);
        let unmerged_sha = run_git(&["rev-parse", "--short=8", "HEAD"]);
        run_git(&["checkout", "master"]);

        let plan_dir = root.join(".hadron").join("docs").join("plans");
        std::fs::create_dir_all(&plan_dir).unwrap();
        let plan_body = format!(
            "# Plan\n- [x] Task 1 (commit {merged_sha})\n- [x] Task 2 (commit {unmerged_sha})\n- [x] Base (commit {base_sha})\n"
        );
        std::fs::write(plan_dir.join("2026-12-05-test.md"), &plan_body).unwrap();

        let scan = WorkspaceScan::gather(
            root,
            &std::collections::HashSet::new(),
            true,
            true,
            false,
            false,
            None,
            None,
            Some("feat/unmerged"),
            None,
            crate::app::GraphLoadTicket::default(),
        )
        .expect("workspace scan should succeed");

        assert!(scan.git_ready);
        assert_eq!(scan.base_branch, "master");
        let branches = scan.git_branches.expect("branches should be scanned");
        let merged_info = branches
            .iter()
            .find(|b| b.name == "feat/merged")
            .expect("feat/merged present");
        let unmerged_info = branches
            .iter()
            .find(|b| b.name == "feat/unmerged")
            .expect("feat/unmerged present");
        assert!(merged_info.merged, "feat/merged must be merged into master");
        assert!(
            !unmerged_info.merged,
            "feat/unmerged must be unmerged against master"
        );

        let (diff_branch, diff_files) = scan
            .selected_branch_diff
            .expect("selected branch diff should be scanned");
        assert_eq!(diff_branch, "feat/unmerged");
        let diff_files = diff_files.expect("branch diff against master should succeed");
        assert!(
            diff_files.iter().any(|f| f.path == "unmerged.txt"),
            "branch diff against master should include unmerged.txt, got: {diff_files:?}"
        );

        assert!(scan.plan_landed_commits.contains(&merged_sha));
        assert!(scan.plan_landed_commits.contains(&base_sha));
        assert!(!scan.plan_landed_commits.contains(&unmerged_sha));
    }

    #[test]
    fn gather_skill_corpus_for_poll_caches_custom_skill_triggers_off_ui_thread() {
        let temp = tempfile::tempdir().unwrap();
        let skills_dir = temp.path().join(".hadron").join("skills");
        std::fs::create_dir_all(&skills_dir).unwrap();
        std::fs::write(
            skills_dir.join("custom-audit.md"),
            "---\nname: custom-audit\ndescription: Custom audit skill\ntriggers: run custom audit\n---\nBody\n",
        )
        .unwrap();
        let field_path = temp.path().join(".hadron").join("field.jsonl");

        assert!(
            gather_skill_corpus_for_poll(&field_path, false, true).is_none(),
            "light polls must skip disk skill corpus scan once skills are loaded"
        );
        let corpus = gather_skill_corpus_for_poll(&field_path, true, true)
            .expect("workspace scan tick must gather skill corpus");
        let custom = corpus
            .iter()
            .find(|s| s.id == "custom-audit")
            .expect("custom-audit should be in gathered skill corpus");
        assert_eq!(custom.triggers, vec!["run custom audit".to_string()]);
    }

    #[test]
    fn should_apply_mission_plan_refresh_rejects_stale_seq_target_change_or_project_switch() {
        let repo_a = Path::new("/tmp/repo-a");
        let repo_b = Path::new("/tmp/repo-b");
        assert!(should_apply_mission_plan_refresh(
            4,
            4,
            repo_a,
            repo_a,
            Some(".hadron/docs/plans/b.md"),
            Some(".hadron/docs/plans/b.md"),
        ));
        assert!(should_apply_mission_plan_refresh(
            1, 1, repo_a, repo_a, None, None
        ));
        assert!(
            !should_apply_mission_plan_refresh(
                5,
                4,
                repo_a,
                repo_a,
                Some(".hadron/docs/plans/b.md"),
                Some(".hadron/docs/plans/b.md"),
            ),
            "newer refresh_mission_plan must drop stale background result"
        );
        assert!(
            !should_apply_mission_plan_refresh(
                4,
                4,
                repo_a,
                repo_a,
                Some(".hadron/docs/plans/c.md"),
                Some(".hadron/docs/plans/b.md"),
            ),
            "target plan switch must drop stale plan read"
        );
        assert!(
            !should_apply_mission_plan_refresh(
                4,
                4,
                repo_b,
                repo_a,
                Some(".hadron/docs/plans/b.md"),
                Some(".hadron/docs/plans/b.md"),
            ),
            "project switch must drop plan read from previous repo"
        );
    }

    #[test]
    fn field_write_queue_records_and_drains_errors_poison_resiliently() {
        let q = FieldWriteQueue::new();
        q.run_sync_for_test(|| Ok(()));
        assert!(q.drain_errors().is_empty());

        q.run_sync_for_test(|| Err("disk full".to_string()));
        q.run_sync_for_test(|| Err("permission denied".to_string()));
        assert!(!q.has_pending_writes());
        assert_eq!(q.current_epoch(), 3);

        // Poison the error mutex and ensure drain/push still recover cleanly.
        let errs_arc = q.errors.clone();
        let _ = std::thread::spawn(move || {
            let _guard = errs_arc.lock().unwrap();
            panic!("intentional poison");
        })
        .join();

        let drained = q.drain_errors();
        assert_eq!(
            drained,
            vec!["disk full".to_string(), "permission denied".to_string()]
        );
        assert!(q.drain_errors().is_empty());

        q.run_sync_for_test(|| Err("after poison".to_string()));
        assert_eq!(q.drain_errors(), vec!["after poison".to_string()]);
    }

    #[test]
    fn three_way_diff_cache_survives_unrelated_branch_and_working_tree_updates() {
        use crate::vcs::{BranchInfo, FileDiff};

        let mk_branch = |name: &str, head: &str, is_current: bool| BranchInfo {
            name: name.into(),
            head: head.into(),
            is_current,
            merged: name == "main",
        };
        let old_local = vec![
            mk_branch("main", "1111111", true),
            mk_branch("feat/target", "2222222", false),
            mk_branch("quark/other/01A", "3333333", false),
        ];
        // Sibling branch moved, but `main` and `feat/target` did not -> do NOT invalidate.
        let new_local_unrelated = vec![
            mk_branch("main", "1111111", true),
            mk_branch("feat/target", "2222222", false),
            mk_branch("quark/other/01A", "4444444", false),
        ];
        assert!(!should_invalidate_three_way_on_branch_scan(
            Some("feat/target"),
            "main",
            Some(&old_local),
            None,
            Some(&new_local_unrelated),
            None,
        ));

        // Target branch moved -> invalidate.
        let new_local_target_moved = vec![
            mk_branch("main", "1111111", true),
            mk_branch("feat/target", "5555555", false),
            mk_branch("quark/other/01A", "3333333", false),
        ];
        assert!(should_invalidate_three_way_on_branch_scan(
            Some("feat/target"),
            "main",
            Some(&old_local),
            None,
            Some(&new_local_target_moved),
            None,
        ));

        // Unrelated file modified in working tree while comparing `feat/target` -> keep cache.
        let mk_fd = |path: &str, added: usize| FileDiff {
            path: path.into(),
            added,
            removed: 0,
            hunks: Vec::new(),
        };
        let branch_diff = vec![mk_fd("src/a.rs", 2)];
        let old_wt = vec![mk_fd("src/unrelated.rs", 1)];
        let new_wt = vec![mk_fd("src/unrelated.rs", 2)];
        assert!(!should_invalidate_three_way_on_working_diff(
            Some("feat/target"),
            Some(&old_wt),
            Some(&new_wt),
            Some(&branch_diff),
        ));
        // Working tree mode (`None`) or overlap with `branch_diff` -> invalidate.
        assert!(should_invalidate_three_way_on_working_diff(
            None,
            Some(&old_wt),
            Some(&new_wt),
            Some(&branch_diff),
        ));
        let new_wt_overlap = vec![mk_fd("src/a.rs", 1)];
        assert!(should_invalidate_three_way_on_working_diff(
            Some("feat/target"),
            Some(&old_wt),
            Some(&new_wt_overlap),
            Some(&branch_diff),
        ));
    }

    #[test]
    fn workspace_scan_populates_oversized_feature_rows_and_reconcile_updates_counts() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let nucleus = root.join(".hadron").join("nucleus");
        std::fs::create_dir_all(&nucleus).unwrap();
        std::fs::write(nucleus.join("index.md"), "# Memory index\n").unwrap();

        let long_desc = "x".repeat(hadron_gatekeeper::nucleus_linter::FEATURE_ROW_MAX_CHARS + 25);
        let bloated_md = format!(
            "# Feature Map\n| Feature | Description | Status | Entrypoint |\n|---|---|---|---|\n| **Oversized Feature** | {long_desc} | Active | `crates/hadron-chamber/src/lib.rs` |\n"
        );
        std::fs::write(nucleus.join("features.md"), &bloated_md).unwrap();

        let scan = WorkspaceScan::gather(
            root,
            &std::collections::HashSet::new(),
            false,
            false,
            true,
            false,
            None,
            None,
            None,
            None,
            crate::app::GraphLoadTicket::default(),
        )
        .expect("WorkspaceScan::gather should return Some");
        let mut report = scan.repo_health.expect("scan_health=true should gather RepoHealthReport");
        assert_eq!(report.nucleus_oversized_feature_rows.len(), 1);
        assert!(
            report.nucleus_oversized_feature_rows[0].starts_with("Oversized Feature ("),
            "unexpected oversized row label: {:?}",
            report.nucleus_oversized_feature_rows
        );
        assert!(!report.is_healthy());
        assert_eq!(report.nucleus_issues, 1);

        // No-op reconcile returns false.
        assert!(!reconcile_oversized_feature_rows_in_report(&mut report, Some(&bloated_md)));

        // Trimming features.md clears oversized rows and restores healthy status when no other issues exist.
        let clean_md = "# Feature Map\n| Feature | Description | Status | Entrypoint |\n|---|---|---|---|\n| **Compact Feature** | Short | Active | `crates/hadron-chamber/src/lib.rs` |\n";
        assert!(reconcile_oversized_feature_rows_in_report(&mut report, Some(clean_md)));
        assert!(report.nucleus_oversized_feature_rows.is_empty());
        assert_eq!(report.nucleus_issues, 0);
        assert!(report.healthy);

        // Re-adding an oversized row while preserving another existing nucleus issue increments cleanly.
        report.nucleus_broken_links.push("notes/missing.md".to_string());
        report.nucleus_issues = 1;
        report.healthy = false;
        assert!(reconcile_oversized_feature_rows_in_report(&mut report, Some(&bloated_md)));
        assert_eq!(report.nucleus_oversized_feature_rows.len(), 1);
        assert_eq!(report.nucleus_issues, 2);
        assert!(!report.healthy);

        // Gating in apply_repo_health_poll: when features.md did NOT change since the
        // previous poll and scan.repo_health is None, skip rescanning even if the stored
        // report differs from disk text.
        let mut stored = Some(report.clone());
        assert!(!apply_repo_health_poll(&mut stored, None, Some(clean_md), false));
        assert_eq!(stored.as_ref().unwrap().nucleus_oversized_feature_rows.len(), 1);
        assert_eq!(stored.as_ref().unwrap().nucleus_issues, 2);

        // Once features_md_changed is true, apply_repo_health_poll reconciles immediately.
        assert!(apply_repo_health_poll(&mut stored, None, Some(clean_md), true));
        assert!(stored.as_ref().unwrap().nucleus_oversized_feature_rows.is_empty());
        assert_eq!(stored.as_ref().unwrap().nucleus_issues, 1);

        // Identical scanned report is a no-op; changed scanned report replaces it.
        let same_scan = stored.clone();
        assert!(!apply_repo_health_poll(&mut stored, same_scan, Some(clean_md), false));
        let mut updated_scan = stored.clone().unwrap();
        updated_scan.has_cargo_lock_drift = true;
        updated_scan.healthy = false;
        assert!(apply_repo_health_poll(&mut stored, Some(updated_scan), Some(clean_md), false));
        assert!(stored.as_ref().unwrap().has_cargo_lock_drift);
    }

    #[test]
    fn workspace_scan_gathers_display_and_sandbox_environment_off_ui_thread() {
        let dir = tempfile::tempdir().unwrap();
        let scan = WorkspaceScan::gather(
            dir.path(),
            &std::collections::HashSet::new(),
            false,
            false,
            false,
            false,
            None,
            None,
            None,
            None,
            crate::app::GraphLoadTicket::default(),
        )
        .expect("WorkspaceScan::gather should return Some");
        assert!(!scan.display_env.server.is_empty());
        assert!(!scan.display_env.graphics_pipeline.is_empty());
        assert!(!scan.sandbox_platform.name().is_empty());
    }

    #[test]
    fn read_team_strict_reports_malformed_json_and_reconciles_deduped_warnings() {
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("missing-team.json");
        assert!(read_team_strict(&missing).is_ok());

        let malformed = dir.path().join("team.json");
        std::fs::write(&malformed, "{ not valid json").unwrap();
        let err = read_team_strict(&malformed).expect_err("malformed team.json must return Err");
        assert!(
            err.contains("Malformed team config") && err.contains("team.json"),
            "unexpected error: {err}"
        );

        let mut last = None;
        assert_eq!(
            reconcile_team_config_warning(&mut last, Some(err.clone())),
            Some(err.clone()),
            "first occurrence must surface toast"
        );
        assert_eq!(
            reconcile_team_config_warning(&mut last, Some(err.clone())),
            None,
            "identical repeat poll must not spam toasts"
        );
        assert_eq!(
            reconcile_team_config_warning(&mut last, None),
            None,
            "recovery clears cached warning"
        );
        assert_eq!(
            reconcile_team_config_warning(&mut last, Some(err.clone())),
            Some(err),
            "subsequent regression after recovery must surface toast again"
        );
    }

    #[test]
    fn workspace_scan_skips_oversized_nucleus_docs_above_cap() {
        let dir = tempfile::tempdir().unwrap();
        let nucleus = dir.path().join(".hadron").join("nucleus");
        std::fs::create_dir_all(&nucleus).unwrap();
        std::fs::write(nucleus.join("features.md"), "# Features\n").unwrap();
        let oversized = vec![b'x'; crate::workspace_io::MAX_NUCLEUS_DOC_BYTES + 1];
        std::fs::write(nucleus.join("index.md"), &oversized).unwrap();

        let scan = WorkspaceScan::gather(
            dir.path(),
            &std::collections::HashSet::new(),
            false,
            false,
            false,
            false,
            None,
            None,
            None,
            None,
            crate::app::GraphLoadTicket::default(),
        )
        .expect("WorkspaceScan::gather should return Some");
        assert_eq!(scan.nucleus_docs.0.as_deref(), Some("# Features\n"));
        assert!(
            scan.nucleus_docs.2.is_none(),
            "oversized index.md above MAX_NUCLEUS_DOC_BYTES must be skipped"
        );
    }
}
