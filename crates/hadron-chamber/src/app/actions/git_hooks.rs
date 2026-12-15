//! Managed Git audit hook inspection, install/uninstall background dispatch,
//! and JSON status parsing for Settings → Gate Rules.

use super::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::app) enum GitHookUiAction {
    Install { strict: bool },
    Uninstall,
}

#[derive(serde::Deserialize)]
struct RawHookStatusReport {
    ok: bool,
    repo_root: String,
    hooks_dir: String,
    #[serde(default)]
    hooks: Vec<RawSingleHookStatus>,
    error: Option<String>,
}

#[derive(serde::Deserialize)]
struct RawSingleHookStatus {
    hook: String,
    path: String,
    installed: bool,
    strict: bool,
    executable: bool,
    has_user_hook: bool,
    state: String,
}

pub(super) fn should_apply_git_hooks_refresh(
    current_seq: u64,
    request_seq: u64,
    current_repo_root: &std::path::Path,
    request_repo_root: &std::path::Path,
) -> bool {
    current_seq == request_seq && current_repo_root == request_repo_root
}

pub(super) fn parse_hook_status_report_json(
    json: &str,
) -> Result<hadron_gluon::hooks::HookStatusReport, String> {
    let raw: RawHookStatusReport =
        serde_json::from_str(json).map_err(|e| format!("invalid hook status JSON: {e}"))?;
    if !raw.ok {
        return Err(raw
            .error
            .unwrap_or_else(|| "failed to inspect git hooks".to_string()));
    }
    let mut hooks = Vec::with_capacity(raw.hooks.len());
    for entry in raw.hooks {
        let hook = match entry.hook.as_str() {
            "pre-commit" => hadron_gluon::hooks::GitHookKind::PreCommit,
            "pre-push" => hadron_gluon::hooks::GitHookKind::PrePush,
            other => return Err(format!("unknown git hook kind `{other}`")),
        };
        let state = match entry.state.as_str() {
            "installed" => hadron_gluon::hooks::HookInstallState::Installed,
            "installed_not_executable" => {
                hadron_gluon::hooks::HookInstallState::InstalledNotExecutable
            }
            "unmanaged_hook_present" => hadron_gluon::hooks::HookInstallState::UnmanagedHookPresent,
            "malformed" => hadron_gluon::hooks::HookInstallState::Malformed,
            "not_installed" => hadron_gluon::hooks::HookInstallState::NotInstalled,
            other => return Err(format!("unknown git hook state `{other}`")),
        };
        hooks.push(hadron_gluon::hooks::SingleHookStatus {
            hook,
            path: entry.path,
            installed: entry.installed,
            strict: entry.strict,
            executable: entry.executable,
            has_user_hook: entry.has_user_hook,
            state,
        });
    }
    Ok(hadron_gluon::hooks::HookStatusReport {
        ok: raw.ok,
        repo_root: raw.repo_root,
        hooks_dir: raw.hooks_dir,
        hooks,
        error: raw.error,
    })
}

pub(super) fn load_git_hooks_status_report(
    repo_root: &std::path::Path,
) -> Result<hadron_gluon::hooks::HookStatusReport, String> {
    let args = hadron_gluon::hooks::HookArgs {
        action: hadron_gluon::hooks::HookAction::Status,
        repo: Some(repo_root.to_path_buf()),
        json: true,
        help: false,
    };
    let (code, output) = hadron_gluon::hooks::execute_hook_cli(&args, repo_root);
    parse_hook_status_report_json(&output).or_else(|parse_err| {
        if code == 0 {
            Err(parse_err)
        } else if output.trim().is_empty() {
            Err(format!("hook status exited with code {code}"))
        } else {
            Err(output.trim().to_string())
        }
    })
}

pub(super) fn run_git_hook_action_with_status(
    repo_root: &std::path::Path,
    kind: hadron_gluon::hooks::GitHookKind,
    action: GitHookUiAction,
) -> (Result<String, String>, Result<hadron_gluon::hooks::HookStatusReport, String>) {
    let hook_action = match action {
        GitHookUiAction::Install { strict } => hadron_gluon::hooks::HookAction::Install {
            targets: vec![kind],
            strict,
            force: false,
        },
        GitHookUiAction::Uninstall => hadron_gluon::hooks::HookAction::Uninstall {
            targets: vec![kind],
        },
    };
    let args = hadron_gluon::hooks::HookArgs {
        action: hook_action,
        repo: Some(repo_root.to_path_buf()),
        json: false,
        help: false,
    };
    let (code, output) = hadron_gluon::hooks::execute_hook_cli(&args, repo_root);
    let action_res = if code == 0 {
        let msg = output.trim();
        Ok(if msg.is_empty() {
            format!("Updated {} hook.", kind.filename())
        } else {
            msg.to_string()
        })
    } else {
        let msg = output.trim();
        Err(if msg.is_empty() {
            format!("{} hook action failed (exit {code})", kind.filename())
        } else {
            msg.to_string()
        })
    };
    let status_res = load_git_hooks_status_report(repo_root);
    (action_res, status_res)
}

impl Chamber {
    /// Inspect managed Git audit hooks (`pre-commit` / `pre-push`) off the UI thread.
    pub(in crate::app) fn refresh_git_hooks_in_background(&mut self, cx: &mut Context<Self>) {
        self.git_hooks_refresh_seq = self.git_hooks_refresh_seq.wrapping_add(1);
        let seq = self.git_hooks_refresh_seq;
        let root = crate::vcs::repo_root_of(&self.path).to_path_buf();
        let root_bg = root.clone();
        self.git_hooks_loading = true;
        cx.notify();

        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move { load_git_hooks_status_report(&root_bg) })
                .await;
            let _ = this.update(cx, |chamber, cx| {
                let current_root = crate::vcs::repo_root_of(&chamber.path);
                if !should_apply_git_hooks_refresh(
                    chamber.git_hooks_refresh_seq,
                    seq,
                    current_root,
                    &root,
                ) {
                    return;
                }
                chamber.git_hooks_loading = false;
                match res {
                    Ok(report) => {
                        chamber.cached_git_hooks_status = Some(report);
                        chamber.cached_git_hooks_error = None;
                    }
                    Err(err) => {
                        chamber.cached_git_hooks_status = None;
                        chamber.cached_git_hooks_error = Some(err);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Install or uninstall a managed Git audit hook off the UI thread and refresh cached status.
    pub(in crate::app) fn run_git_hook_action_in_background(
        &mut self,
        kind: hadron_gluon::hooks::GitHookKind,
        action: GitHookUiAction,
        cx: &mut Context<Self>,
    ) {
        self.git_hooks_refresh_seq = self.git_hooks_refresh_seq.wrapping_add(1);
        let seq = self.git_hooks_refresh_seq;
        let root = crate::vcs::repo_root_of(&self.path).to_path_buf();
        let root_bg = root.clone();
        self.git_hooks_loading = true;
        cx.notify();

        cx.spawn(async move |this, cx| {
            let (action_res, status_res) = cx
                .background_executor()
                .spawn(async move { run_git_hook_action_with_status(&root_bg, kind, action) })
                .await;
            let _ = this.update(cx, |chamber, cx| {
                let current_root = crate::vcs::repo_root_of(&chamber.path).to_path_buf();
                let same_repo = current_root == root;
                let should_apply = should_apply_git_hooks_refresh(
                    chamber.git_hooks_refresh_seq,
                    seq,
                    &current_root,
                    &root,
                );
                if same_repo {
                    match action_res {
                        Ok(msg) => {
                            chamber.show_toast(toasts::ToastKind::Success, msg, Some(4), cx);
                        }
                        Err(err) => {
                            chamber.show_toast(toasts::ToastKind::Error, err, Some(6), cx);
                        }
                    }
                }
                if !should_apply {
                    return;
                }
                chamber.git_hooks_loading = false;
                match status_res {
                    Ok(report) => {
                        chamber.cached_git_hooks_status = Some(report);
                        chamber.cached_git_hooks_error = None;
                    }
                    Err(err) => {
                        chamber.cached_git_hooks_status = None;
                        chamber.cached_git_hooks_error = Some(err);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
}
