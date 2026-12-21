use std::path::Path;
use std::process::Command;

fn git_output(args: &[&str]) -> Option<String> {
    let out = Command::new("git").args(args).output().ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8(out.stdout).ok()?;
    let trimmed = text.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

fn emit_git_rerun_hints() {
    if let Some(head_rel) = git_output(&["rev-parse", "--git-path", "HEAD"]) {
        let head_path = Path::new(&head_rel);
        if head_path.exists() {
            println!("cargo:rerun-if-changed={}", head_path.display());
            if let Ok(head_contents) = std::fs::read_to_string(head_path) {
                if let Some(symref) = head_contents.trim().strip_prefix("ref: ") {
                    if let Some(ref_rel) = git_output(&["rev-parse", "--git-path", symref.trim()]) {
                        let ref_path = Path::new(&ref_rel);
                        if ref_path.exists() {
                            println!("cargo:rerun-if-changed={}", ref_path.display());
                        }
                    }
                }
            }
        }
    }
}

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=src/adapter/registry/acp_registry.json");
    emit_git_rerun_hints();

    let sha = git_output(&["rev-parse", "--short=8", "HEAD"]).unwrap_or_else(|| "unknown".to_string());
    println!("cargo:rustc-env=HADRON_GLUON_BUILD_SHA={sha}");

    let bundled_registry_epoch = git_output(&[
        "log",
        "-1",
        "--format=%ct",
        "--",
        "src/adapter/registry/acp_registry.json",
    ])
    .and_then(|s| s.parse::<u64>().ok())
    .unwrap_or(0);
    println!("cargo:rustc-env=HADRON_BUNDLED_ACP_REGISTRY_EPOCH={bundled_registry_epoch}");
}
