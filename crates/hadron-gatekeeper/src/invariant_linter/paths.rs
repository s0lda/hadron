//! Path classification predicates for [`super::InvariantLinter`].

pub(super) fn is_common_test_path(path: &str) -> bool {
    if hadron_lattice::secrets::is_test_path(path) {
        return true;
    }
    let norm = path.replace('\\', "/").to_ascii_lowercase();
    norm.contains("/benches/") || norm.starts_with("benches/")
}

pub(super) fn is_test_or_build_path(path: &str) -> bool {
    if hadron_lattice::secrets::is_test_path(path) {
        return true;
    }
    let norm = path.replace('\\', "/").to_ascii_lowercase();
    norm.contains("/benches/")
        || norm.starts_with("benches/")
        || norm.contains("/examples/")
        || norm.starts_with("examples/")
        || norm.ends_with("/build.rs")
        || norm == "build.rs"
}

pub(super) fn is_wsl_command_exempt_path(path: &str) -> bool {
    path.ends_with("/wsl.rs")
        || path == "wsl.rs"
        || path.ends_with("crates/hadron-gatekeeper/src/invariant_linter.rs")
        || path.contains("crates/hadron-gatekeeper/src/invariant_linter/")
}

pub(super) fn is_atomic_write_ssot_path(path: &str) -> bool {
    path.ends_with("crates/hadron-lattice/src/json_store.rs") || path == "json_store.rs"
}

pub(super) fn is_locks_ssot_path(path: &str) -> bool {
    path.ends_with("crates/hadron-lattice/src/locks.rs") || path == "locks.rs"
}

pub(super) fn is_hadron_workspace_path(path: &str) -> bool {
    path == ".hadron"
        || path.starts_with(".hadron/")
        || path.contains("/.hadron/")
        || path.ends_with("/.hadron")
}

pub(super) fn is_chamber_strict_ui_path(path: &str) -> bool {
    path.ends_with(".rs")
        && (path.contains("crates/hadron-chamber/src/app/render/")
            || path.contains("crates/hadron-chamber/src/app/settings/")
            || path.ends_with("crates/hadron-chamber/src/app/widgets.rs"))
}

pub(super) fn is_chamber_ui_path(path: &str) -> bool {
    is_chamber_strict_ui_path(path) || path.ends_with("crates/hadron-chamber/src/app/mod.rs")
}

pub(super) fn is_chamber_render_path(path: &str) -> bool {
    path.ends_with(".rs") && path.contains("crates/hadron-chamber/src/app/render/")
}

pub(super) fn is_chamber_source_path(path: &str) -> bool {
    path.ends_with(".rs") && path.contains("crates/hadron-chamber/src/")
}

pub(super) fn is_chamber_sys_path(path: &str) -> bool {
    path.ends_with("crates/hadron-chamber/src/sys.rs") || path == "sys.rs"
}

pub(super) fn is_chamber_widgets_path(path: &str) -> bool {
    path.ends_with("crates/hadron-chamber/src/app/widgets.rs") || path == "widgets.rs"
}

pub(super) fn is_danger_token_exempt_path(path: &str) -> bool {
    path.ends_with("crates/hadron-chamber/src/app/widgets.rs")
        || path.ends_with("crates/hadron-chamber/src/theme.rs")
}

pub(super) fn is_chamber_ui_method_path(path: &str) -> bool {
    is_chamber_ui_path(path)
        || path.ends_with("crates/hadron-chamber/src/app/reload.rs")
        || path.ends_with("crates/hadron-chamber/src/app/actions.rs")
        || (path.ends_with(".rs") && path.contains("crates/hadron-chamber/src/app/actions/"))
}

pub(super) fn is_mcp_tools_path(path: &str) -> bool {
    path.ends_with(".rs") && path.contains("crates/hadron-forge-mcp/src/tools/")
}

pub(super) fn is_backend_subprocess_guarded_path(path: &str) -> bool {
    let norm = path.replace('\\', "/");
    if !norm.ends_with(".rs") {
        return false;
    }
    if norm.ends_with("crates/hadron-lattice/src/sys/process.rs")
        || norm.ends_with("crates/hadron-gatekeeper/src/invariant_linter.rs")
        || norm.contains("crates/hadron-gatekeeper/src/invariant_linter/")
    {
        return false;
    }
    const BACKEND_SRC_PREFIXES: [&str; 5] = [
        "crates/hadron-gluon/src/",
        "crates/hadron-forge/src/",
        "crates/hadron-forge-mcp/src/",
        "crates/hadron-gatekeeper/src/",
        "crates/hadron-lattice/src/",
    ];
    // Non-UI Chamber backend modules must also route subprocesses through `run_bounded`,
    // while `crates/hadron-chamber/src/sys.rs` stays excluded for interactive OS file dialogs.
    const CHAMBER_BACKEND_FILES: [&str; 9] = [
        "crates/hadron-chamber/src/headless_runner.rs",
        "crates/hadron-chamber/src/launcher.rs",
        "crates/hadron-chamber/src/vcs.rs",
        "crates/hadron-chamber/src/rpc_client.rs",
        "crates/hadron-chamber/src/workspace_io.rs",
        "crates/hadron-chamber/src/wsl.rs",
        "crates/hadron-chamber/src/symbols.rs",
        "crates/hadron-chamber/src/app/update.rs",
        "crates/hadron-chamber/src/app/command_helpers.rs",
    ];
    BACKEND_SRC_PREFIXES
        .iter()
        .any(|prefix| norm.contains(prefix))
        || norm.contains("crates/hadron-chamber/src/vcs/")
        || CHAMBER_BACKEND_FILES
            .iter()
            .any(|suffix| norm.ends_with(suffix))
}

pub(super) fn is_backend_wait_exempt_path(path: &str) -> bool {
    let norm = path.replace('\\', "/");
    // Interactive PTY driver legitimately calls `.wait()`.
    norm.ends_with("crates/hadron-forge/src/pty.rs")
}

pub(super) fn is_safe_relative_sh_path(rel_path: &str) -> bool {
    if rel_path.is_empty()
        || rel_path == "/dev/null"
        || !rel_path.ends_with(".sh")
        || rel_path.starts_with(['/', '\\'])
        || rel_path.contains('\0')
    {
        return false;
    }
    let bytes = rel_path.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        return false;
    }
    rel_path
        .split(['/', '\\'])
        .all(|seg| !seg.is_empty() && seg != "." && seg != "..")
        && std::path::Path::new(rel_path)
            .components()
            .all(|c| matches!(c, std::path::Component::Normal(_)))
}
