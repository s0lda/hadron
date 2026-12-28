//! Pure logic for the `blast_radius` tool family.
//! Analyzes modified files and workspace dependency graphs to calculate
//! directly modified crates, downstream dependents, affected symbols, and impacted test suites.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use serde::{Deserialize, Serialize};

use crate::cargo_tree::{get_cargo_tree, CargoPackageInfo};
use crate::exec::{exec, Program, EXEC_DEADLINE};
use crate::file::{ForgeError, Root};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct BlastRadiusReport {
    pub changed_files: Vec<String>,
    pub direct_crates: Vec<String>,
    pub downstream_crates: Vec<String>,
    pub impacted_test_targets: Vec<String>,
    pub summary: String,
}

/// Compute affected crates and their reverse dependencies.
pub fn compute_impact(
    packages: &[CargoPackageInfo],
    changed_files: &[String],
    root_path: &Path,
) -> (BTreeSet<String>, BTreeSet<String>) {
    let mut direct_crates = BTreeSet::new();
    // Member dirs read from the manifests, so `crates/hadron-chamber` maps to its
    // declared package `hadron` rather than to a non-existent `hadron-chamber`.
    let member_dirs = crate::ast_blast_radius::member_packages_by_dir(root_path);

    // Map changed files to crates based on path heuristic
    for file in changed_files {
        let normalized = file.replace('\\', "/");
        for (dir, package) in &member_dirs {
            if normalized.starts_with(&format!("{dir}/"))
                && packages.iter().any(|p| p.is_workspace_member && &p.name == package)
            {
                direct_crates.insert(package.clone());
            }
        }
        for pkg in packages {
            if !pkg.is_workspace_member {
                continue;
            }
            // Check if file starts with crate name or crates/<name>
            let crate_dir = format!("crates/{}", pkg.name);
            if file.starts_with(&crate_dir) || file.starts_with(&pkg.name) {
                direct_crates.insert(pkg.name.clone());
            } else if file.starts_with("src/") && packages.len() == 1 {
                direct_crates.insert(pkg.name.clone());
            }
        }
    }

    // If direct_crates is empty but files are in root, assume all workspace members or primary
    if direct_crates.is_empty() && !changed_files.is_empty() {
        for file in changed_files {
            if file.ends_with("Cargo.toml") || file.ends_with("Cargo.lock") {
                for pkg in packages {
                    if pkg.is_workspace_member {
                        direct_crates.insert(pkg.name.clone());
                    }
                }
                break;
            }
        }
    }

    // Build reverse dependency graph
    // pkg_name -> list of packages that depend on pkg_name
    let mut reverse_deps: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for pkg in packages {
        for dep in &pkg.dependencies {
            reverse_deps
                .entry(dep.name.clone())
                .or_default()
                .push(pkg.name.clone());
        }
    }

    // BFS to find all downstream crates
    let mut downstream = BTreeSet::new();
    let mut queue: Vec<String> = direct_crates.iter().cloned().collect();

    while let Some(current) = queue.pop() {
        if let Some(dependents) = reverse_deps.get(&current) {
            for dep in dependents {
                if !direct_crates.contains(dep) && downstream.insert(dep.clone()) {
                    queue.push(dep.clone());
                }
            }
        }
    }

    (direct_crates, downstream)
}

/// Parse `git status --porcelain` lines into workspace-relative paths without stripping
/// leading status columns (`" M foo.rs"`) or slicing across UTF-8 character boundaries.
fn parse_porcelain_changed_files(stdout: &str) -> Vec<String> {
    let mut files = Vec::new();
    for line in stdout.lines() {
        if line.as_bytes().get(2) != Some(&b' ') {
            continue;
        }
        let (Some(code), Some(raw_path)) = (line.get(..2), line.get(3..)) else {
            continue;
        };
        let path = if code.starts_with('R') || code.starts_with('C') {
            raw_path
                .split_once(" -> ")
                .map(|(_, dest)| dest)
                .unwrap_or(raw_path)
        } else {
            raw_path
        };
        let cleaned = path.trim_end().trim_matches('"');
        if !cleaned.is_empty() {
            files.push(cleaned.to_string());
        }
    }
    files
}

/// Query git for modified files since a given ref (defaults to HEAD~1 or HEAD).
pub fn get_changed_files(
    root: &Root,
    since_ref: Option<&str>,
) -> Result<Vec<String>, ForgeError> {
    let base_ref = since_ref.unwrap_or("HEAD~1");
    let args = vec![
        "diff".to_string(),
        "--name-only".to_string(),
        base_ref.to_string(),
    ];
    let exec_res = exec(root, Program::Git, &args, EXEC_DEADLINE);
    match exec_res {
        Ok(out) => {
            let files: Vec<String> = out
                .stdout
                .lines()
                .map(|l| l.trim().to_string())
                .filter(|l| !l.is_empty())
                .collect();
            Ok(files)
        }
        Err(_) => {
            // Fallback to git status --porcelain
            let status_args = vec!["status".to_string(), "--porcelain".to_string()];
            let status_res = exec(root, Program::Git, &status_args, EXEC_DEADLINE)?;
            Ok(parse_porcelain_changed_files(&status_res.stdout))
        }
    }
}

/// Analyze blast radius for given files or git diff.
pub fn analyze_blast_radius(
    root: &Root,
    since_ref: Option<&str>,
    explicit_files: Option<Vec<String>>,
) -> Result<BlastRadiusReport, ForgeError> {
    let changed_files = match explicit_files {
        Some(files) if !files.is_empty() => files,
        _ => get_changed_files(root, since_ref)?,
    };

    let packages = get_cargo_tree(root, None).unwrap_or_default();
    let (direct_set, downstream_set) = compute_impact(&packages, &changed_files, root.path());

    let direct_crates: Vec<String> = direct_set.into_iter().collect();
    let downstream_crates: Vec<String> = downstream_set.into_iter().collect();

    let mut impacted_test_targets = Vec::new();
    for c in &direct_crates {
        impacted_test_targets.push(format!("cargo test -p {}", c));
    }
    for c in &downstream_crates {
        impacted_test_targets.push(format!("cargo test -p {}", c));
    }

    let summary = format!(
        "Blast Radius: {} modified files impacting {} direct crate(s) and {} downstream dependent(s). Recommended gate checks: {}",
        changed_files.len(),
        direct_crates.len(),
        downstream_crates.len(),
        if impacted_test_targets.is_empty() {
            "cargo test --workspace".to_string()
        } else {
            impacted_test_targets.join(", ")
        }
    );

    Ok(BlastRadiusReport {
        changed_files,
        direct_crates,
        downstream_crates,
        impacted_test_targets,
        summary,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cargo_tree::CargoDependencyInfo;

    #[test]
    fn compute_impact_identifies_direct_and_downstream() {
        let pkgs = vec![
            CargoPackageInfo {
                name: "core".to_string(),
                version: "0.1.0".to_string(),
                is_workspace_member: true,
                dependencies: vec![],
                features: vec![],
            },
            CargoPackageInfo {
                name: "service".to_string(),
                version: "0.1.0".to_string(),
                is_workspace_member: true,
                dependencies: vec![CargoDependencyInfo {
                    name: "core".to_string(),
                    req: "0.1.0".to_string(),
                    kind: None,
                    optional: false,
                }],
                features: vec![],
            },
            CargoPackageInfo {
                name: "app".to_string(),
                version: "0.1.0".to_string(),
                is_workspace_member: true,
                dependencies: vec![CargoDependencyInfo {
                    name: "service".to_string(),
                    req: "0.1.0".to_string(),
                    kind: None,
                    optional: false,
                }],
                features: vec![],
            },
        ];

        let changed = vec!["crates/core/src/lib.rs".to_string()];
        let (direct, downstream) = compute_impact(&pkgs, &changed, Path::new("/dummy"));

        assert_eq!(direct.into_iter().collect::<Vec<_>>(), vec!["core"]);
        let down_vec: Vec<String> = downstream.into_iter().collect();
        assert!(down_vec.contains(&"service".to_string()));
        assert!(down_vec.contains(&"app".to_string()));
    }

    #[test]
    fn compute_impact_maps_member_dir_to_declared_package_name() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("Cargo.toml"), "[workspace]\nmembers = [\"crates/hadron-chamber\"]\n").unwrap();
        std::fs::create_dir_all(dir.path().join("crates/hadron-chamber")).unwrap();
        std::fs::write(dir.path().join("crates/hadron-chamber/Cargo.toml"), "[package]\nname = \"hadron\"\n").unwrap();
        let pkgs = vec![CargoPackageInfo {
            name: "hadron".to_string(),
            version: "0.1.0".to_string(),
            is_workspace_member: true,
            dependencies: vec![],
            features: vec![],
        }];
        let changed = vec!["crates/hadron-chamber/src/main.rs".to_string()];
        let (direct, _) = compute_impact(&pkgs, &changed, dir.path());
        assert_eq!(direct.into_iter().collect::<Vec<_>>(), vec!["hadron"]);
    }

    #[test]
    fn parse_porcelain_preserves_leading_space_renames_and_utf8_paths() {
        let porcelain = concat!(
            " M foo.rs\n",
            "M  bar.rs\n",
            " M é.rs\n",
            "R  old.rs -> new_é.rs\n",
            "C  src/a.rs -> \"src/with space.rs\"\n",
            "?? untracked.rs\n",
            "🎉malformed\n",
            "short\n",
        );
        let files = parse_porcelain_changed_files(porcelain);
        assert_eq!(
            files,
            vec![
                "foo.rs",
                "bar.rs",
                "é.rs",
                "new_é.rs",
                "src/with space.rs",
                "untracked.rs",
            ]
        );
    }
}
