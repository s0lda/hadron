use super::*;
use super::diff::MERGED_CACHE;
use super::github::{fold_security_alert_responses, is_cargo_lock_alert_remediated};
use std::path::PathBuf;

#[test]
fn the_repo_root_is_the_parent_of_the_hadron_dir() {
    let field = PathBuf::from("/home/user/project/.hadron/field.jsonl");
    assert_eq!(repo_root_of(&field), Path::new("/home/user/project"));
}

#[test]
fn a_field_outside_a_hadron_dir_is_already_in_the_root() {
    let field = PathBuf::from("/tmp/scratch/field.jsonl");
    assert_eq!(repo_root_of(&field), Path::new("/tmp/scratch"));
}

#[test]
fn format_working_dir_formats_with_tilde_and_trailing_slash() {
    let field = PathBuf::from(".hadron/field.jsonl");
    let formatted = format_working_dir(&field);
    assert!(formatted.ends_with('/'));
    assert!(!formatted.contains('\\'), "no mixed slashes: {formatted}");
    if let Ok(home) = std::env::var("HOME") {
        let current = std::env::current_dir().unwrap();
        if current.starts_with(&home) {
            assert!(formatted.starts_with("~/"));
        }
    }
}

#[test]
fn format_repo_root_display_normalizes_wsl_unc_and_windows_paths() {
    let wsl_home_repo = Path::new(r"\\wsl.localhost\Ubuntu\home\user\dev\project");
    assert_eq!(
        format_repo_root_display(wsl_home_repo, Some(r"C:\Users\user")),
        "~/dev/project/"
    );

    let wsl_field = Path::new(r"\\wsl.localhost\Ubuntu\home\user\dev\project\.hadron\field.jsonl");
    assert_eq!(format_working_dir(wsl_field), "~/dev/project/");

    let wsl_opt_repo = Path::new(r"\\wsl$\Ubuntu\opt\workspace\app");
    assert_eq!(
        format_repo_root_display(wsl_opt_repo, Some(r"C:\Users\user")),
        "/opt/workspace/app/"
    );

    let win_home_repo = Path::new(r"C:\Users\user\dev\project");
    assert_eq!(
        format_repo_root_display(win_home_repo, Some(r"C:\Users\user")),
        "~/dev/project/"
    );

    let win_other_repo = Path::new(r"D:\projects\hadron");
    assert_eq!(
        format_repo_root_display(win_other_repo, Some(r"C:\Users\user")),
        "D:/projects/hadron/"
    );
}

#[test]
fn test_parse_repo_slug_from_url_various_formats() {
    assert_eq!(
        parse_repo_slug_from_url("https://github.com/s0lda/hadron.git"),
        Some("s0lda/hadron".to_string())
    );
    assert_eq!(
        parse_repo_slug_from_url("https://github.com/s0lda/hadron"),
        Some("s0lda/hadron".to_string())
    );
    assert_eq!(
        parse_repo_slug_from_url("git@github.com:s0lda/hadron.git"),
        Some("s0lda/hadron".to_string())
    );
    assert_eq!(
        parse_repo_slug_from_url("ssh://git@github.com/s0lda/hadron.git"),
        Some("s0lda/hadron".to_string())
    );
    assert_eq!(
        parse_repo_slug_from_url("https://gitlab.com/group/project.git"),
        Some("group/project".to_string())
    );
    assert_eq!(parse_repo_slug_from_url(""), None);
    assert_eq!(parse_repo_slug_from_url("   "), None);
}

#[test]
fn test_parse_ahead_behind_formatting() {
    assert_eq!(parse_ahead_behind("94\t82\n"), (94, 82));
    assert_eq!(parse_ahead_behind("0 0"), (0, 0));
    assert_eq!(parse_ahead_behind("12 0"), (12, 0));
    assert_eq!(parse_ahead_behind("invalid"), (0, 0));
}

#[test]
fn parse_branches_flags_current_and_merged() {
    let raw = "\
main abc1234
quark/acp-claude-2/01K feed00d
quark/acp-agy/01K dead000";
    let merged: std::collections::HashSet<String> =
        ["main".to_string(), "quark/acp-agy/01K".to_string()].into_iter().collect();
    let branches = parse_branches(raw, "quark/acp-claude-2/01K", &merged);

    assert_eq!(branches.len(), 3);
    assert_eq!(branches[0], BranchInfo {
        name: "main".into(), head: "abc1234".into(), is_current: false, merged: true,
    });
    assert_eq!(branches[1], BranchInfo {
        name: "quark/acp-claude-2/01K".into(), head: "feed00d".into(), is_current: true, merged: false,
    });
    assert_eq!(branches[2], BranchInfo {
        name: "quark/acp-agy/01K".into(), head: "dead000".into(), is_current: false, merged: true,
    });
}

#[test]
fn parse_remote_branches_skips_symrefs_and_flags_merged() {
    let raw = "\
origin c32c1a49 refs/remotes/origin/main
origin/HEAD c32c1a49 refs/remotes/origin/main
origin/main c32c1a49 
origin/feat/remote-view 99aabbcc 
upstream/release 11223344 ";
    let merged: std::collections::HashSet<String> =
        ["origin".to_string(), "origin/main".to_string(), "upstream/release".to_string()]
            .into_iter()
            .collect();
    let remotes = parse_remote_branches(raw, &merged);

    assert_eq!(remotes.len(), 3);
    assert_eq!(remotes[0], BranchInfo {
        name: "origin/main".into(), head: "c32c1a49".into(), is_current: false, merged: true,
    });
    assert_eq!(remotes[1], BranchInfo {
        name: "origin/feat/remote-view".into(), head: "99aabbcc".into(), is_current: false, merged: false,
    });
    assert_eq!(remotes[2], BranchInfo {
        name: "upstream/release".into(), head: "11223344".into(), is_current: false, merged: true,
    });
}

#[test]
fn clear_unmerged_commit_cache_drops_false_and_keeps_true() {
    let cache = MERGED_CACHE.get_or_init(|| std::sync::Mutex::new(std::collections::HashMap::new()));
    let k_merged = (PathBuf::from("/tmp/repo-test"), "aaa1111".to_string(), "main".to_string());
    let k_unmerged = (PathBuf::from("/tmp/repo-test"), "bbb2222".to_string(), "main".to_string());
    {
        let mut guard = cache.lock().unwrap();
        guard.insert(k_merged.clone(), (true, std::time::Instant::now()));
        guard.insert(k_unmerged.clone(), (false, std::time::Instant::now()));
    }
    clear_unmerged_commit_cache();
    let guard = cache.lock().unwrap();
    assert_eq!(guard.get(&k_merged).map(|(m, _)| *m), Some(true));
    assert!(!guard.contains_key(&k_unmerged));
}

#[test]
fn parse_worktrees_splits_blank_line_separated_blocks() {
    let raw = "\
worktree /home/user/project
HEAD f33de6e1234567890
branch refs/heads/main

worktree /home/user/project/.hadron/trees/acp-claude-2
HEAD abcdef0123456789
branch refs/heads/quark/acp-claude-2/01K

worktree /home/user/project/.hadron/trees/detached-scratch
HEAD 0011223344556677
detached
";
    let worktrees = parse_worktrees(raw);
    assert_eq!(worktrees.len(), 3);
    assert_eq!(worktrees[0], WorktreeInfo {
        path: "/home/user/project".into(),
        head: "f33de6e1".into(),
        branch: Some("main".into()),
        colliding_files: Vec::new(),
    });
    assert_eq!(worktrees[1], WorktreeInfo {
        path: "/home/user/project/.hadron/trees/acp-claude-2".into(),
        head: "abcdef01".into(),
        branch: Some("quark/acp-claude-2/01K".into()),
        colliding_files: Vec::new(),
    });
    assert_eq!(worktrees[2], WorktreeInfo {
        path: "/home/user/project/.hadron/trees/detached-scratch".into(),
        head: "00112233".into(),
        branch: None,
        colliding_files: Vec::new(),
    });
}

#[test]
fn parse_worktrees_of_empty_input_is_empty() {
    assert_eq!(parse_worktrees(""), Vec::new());
}

#[test]
fn compute_worktree_collisions_handles_empty_single_and_disjoint() {
    assert!(compute_worktree_collisions(&[]).is_empty());
    assert_eq!(
        compute_worktree_collisions(&[("main".into(), vec!["src/lib.rs".into()])]),
        vec![Vec::new()]
    );
    let disjoint = compute_worktree_collisions(&[
        ("main".into(), vec![]),
        ("quark-a".into(), vec!["src/a.rs".into(), ".hadron/field.jsonl".into()]),
        ("quark-b".into(), vec!["src/b.rs".into(), ".hadron/field.jsonl".into()]),
    ]);
    assert_eq!(disjoint, vec![Vec::new(), Vec::new(), Vec::new()]);
}

#[test]
fn compute_worktree_collisions_detects_two_way_and_three_way_overlaps() {
    let input = vec![
        (
            "main".into(),
            vec!["src/shared.rs".into(), "src/only_main.rs".into()],
        ),
        (
            "acp-agy".into(),
            vec![
                r"src\shared.rs".into(),
                "src/pair.rs".into(),
                "src/pair.rs".into(), // duplicate within same worktree
            ],
        ),
        (
            "cli-agy".into(),
            vec!["./src/shared.rs".into(), "src/pair.rs".into()],
        ),
    ];
    let out = compute_worktree_collisions(&input);
    assert_eq!(out.len(), 3);
    assert_eq!(
        out[0],
        vec![WorktreeFileCollision {
            path: "src/shared.rs".into(),
            peer_worktrees: vec!["acp-agy".into(), "cli-agy".into()],
        }]
    );
    assert_eq!(
        out[1],
        vec![
            WorktreeFileCollision {
                path: "src/pair.rs".into(),
                peer_worktrees: vec!["cli-agy".into()],
            },
            WorktreeFileCollision {
                path: "src/shared.rs".into(),
                peer_worktrees: vec!["cli-agy".into(), "main".into()],
            },
        ]
    );
    assert_eq!(
        out[2],
        vec![
            WorktreeFileCollision {
                path: "src/pair.rs".into(),
                peer_worktrees: vec!["acp-agy".into()],
            },
            WorktreeFileCollision {
                path: "src/shared.rs".into(),
                peer_worktrees: vec!["acp-agy".into(), "main".into()],
            },
        ]
    );
}

#[test]
fn worktree_display_label_elides_quark_branch_and_handles_detached() {
    let quark_wt = WorktreeInfo {
        path: "/repo/.hadron/trees/acp-agy".into(),
        head: "12345678".into(),
        branch: Some("quark/acp-agy/01M9BH".into()),
        colliding_files: Vec::new(),
    };
    assert_eq!(worktree_display_label(&quark_wt), "acp-agy");

    let detached_wt = WorktreeInfo {
        path: "/repo/.hadron/trees/scratch".into(),
        head: "12345678".into(),
        branch: None,
        colliding_files: Vec::new(),
    };
    assert_eq!(worktree_display_label(&detached_wt), "scratch");
}

/// `/abandon`'s git plumbing, run against a REAL repo — not just parsed
/// fixtures — because it drives three destructive-adjacent git subcommands
/// (`checkout --detach`, `tag`, `branch -d`/`-D`) and rule 1 asks for a caller
/// that actually executes, not just a parser that compiles.
mod abandon {
    use super::*;
    use std::process::Command;

    fn git_id(dir: &Path, args: &[&str]) -> std::process::Output {
        Command::new("git")
            .current_dir(dir)
            .env("GIT_AUTHOR_NAME", "hadron-test")
            .env("GIT_AUTHOR_EMAIL", "hadron-test@localhost")
            .env("GIT_COMMITTER_NAME", "hadron-test")
            .env("GIT_COMMITTER_EMAIL", "hadron-test@localhost")
            .args(args)
            .output()
            .expect("git must run")
    }

    /// A repo with one commit on `main` and a quark worktree one unmerged
    /// commit ahead of it on `quark/testq/01ABC` — the exact shape `/abandon`
    /// is meant to act on.
    fn repo_with_unmerged_quark_branch() -> (tempfile::TempDir, PathBuf, PathBuf, String) {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_path_buf();
        assert!(git_id(&root, &["init", "-q", "-b", "main"]).status.success());
        std::fs::write(root.join("f.txt"), "x\n").unwrap();
        assert!(git_id(&root, &["add", "."]).status.success());
        assert!(git_id(&root, &["commit", "-q", "-m", "init"]).status.success());

        let branch = "quark/testq/01ABC".to_string();
        let wt = root.join(".hadron").join("trees").join("testq");
        assert!(git_id(&root, &["worktree", "add", "-q", "--detach", wt.to_str().unwrap()])
            .status
            .success());
        assert!(git_id(&wt, &["checkout", "-q", "-b", &branch]).status.success());
        std::fs::write(wt.join("g.txt"), "y\n").unwrap();
        assert!(git_id(&wt, &["add", "."]).status.success());
        assert!(git_id(&wt, &["commit", "-q", "-m", "unmerged work"]).status.success());

        (dir, root, wt, branch)
    }

    #[test]
    fn an_unconfirmed_abandon_tags_and_refuses_to_delete() {
        let (_dir, root, wt, branch) = repo_with_unmerged_quark_branch();
        let msg = abandon_branch(&root, &wt, &branch, false);
        assert!(msg.contains("unmerged commits"), "{msg}");
        assert!(msg.contains("tagged"), "{msg}");

        let tags = run_git(&root, &["tag", "-l", "archive/testq-01ABC"]);
        assert!(tags.contains("archive/testq-01ABC"), "tag not created: {tags:?}");
        let branches = run_git(&root, &["branch", "--list", &branch]);
        assert!(branches.contains("testq"), "branch was deleted without confirm: {branches:?}");
    }

    /// The live incident this guards: `abandon_branch` used to detach the
    /// worktree and never re-attach it when `-d` was refused, so the daemon
    /// permanently refused to dispatch that quark — "all quarks stuck" from a
    /// single unconfirmed `/abandon` on an unmerged branch.
    #[test]
    fn a_refused_delete_reattaches_the_worktree_to_the_branch() {
        let (_dir, root, wt, branch) = repo_with_unmerged_quark_branch();
        let msg = abandon_branch(&root, &wt, &branch, false);
        assert!(
            !msg.contains("could not be re-attached"),
            "reattach itself should not fail here: {msg}"
        );
        assert_eq!(
            hadron_gluon::worktree::current_branch(&wt),
            Some(branch),
            "worktree must end back on the branch it started on, not detached"
        );
    }

    #[test]
    fn a_confirmed_abandon_force_deletes_and_the_tag_survives() {
        let (_dir, root, wt, branch) = repo_with_unmerged_quark_branch();
        let first = abandon_branch(&root, &wt, &branch, false);
        assert!(first.contains("unmerged"), "{first}");

        let second = abandon_branch(&root, &wt, &branch, true);
        assert!(second.contains("force-abandoned"), "{second}");

        let branches = run_git(&root, &["branch", "--list", &branch]);
        assert!(branches.trim().is_empty(), "branch should be gone: {branches:?}");
        let tags = run_git(&root, &["tag", "-l", "archive/testq-01ABC"]);
        assert!(tags.contains("archive/testq-01ABC"), "archive tag must survive -D");
    }

    #[test]
    fn an_already_merged_branch_deletes_on_the_first_call() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_path_buf();
        assert!(git_id(&root, &["init", "-q", "-b", "main"]).status.success());
        std::fs::write(root.join("f.txt"), "x\n").unwrap();
        assert!(git_id(&root, &["add", "."]).status.success());
        assert!(git_id(&root, &["commit", "-q", "-m", "init"]).status.success());

        let branch = "quark/testq/01MERGED".to_string();
        let wt = root.join(".hadron").join("trees").join("testq");
        assert!(git_id(&root, &["worktree", "add", "-q", "--detach", wt.to_str().unwrap()])
            .status
            .success());
        // Branch cut but never advanced past `main` — trivially "merged".
        assert!(git_id(&wt, &["checkout", "-q", "-b", &branch]).status.success());

        let msg = abandon_branch(&root, &wt, &branch, false);
        assert!(msg.contains("already merged"), "{msg}");
        let branches = run_git(&root, &["branch", "--list", &branch]);
        assert!(branches.trim().is_empty(), "a merged branch should go on the first call: {branches:?}");
    }

    #[test]
    fn resolution_survives_the_worktree_going_detached_between_calls() {
        let (_dir, root, wt, branch) = repo_with_unmerged_quark_branch();
        assert_eq!(quark_branch_to_abandon(&root, &wt, "testq"), Ok(branch.clone()));

        // Simulate the unconfirmed call's detach step directly, without going
        // through `abandon_branch`, to isolate the resolution fallback.
        assert!(git_id(&wt, &["checkout", "--detach", "-q"]).status.success());
        assert_eq!(
            quark_branch_to_abandon(&root, &wt, "testq"),
            Ok(branch),
            "must fall back to the surviving quark/testq/* ref once detached"
        );
    }
}

#[test]
fn parse_rail_lanes_extracts_segments_and_nodes() {
    let (lanes, node_col) = parse_rail_lanes("* | |");
    assert_eq!(node_col, Some(0));
    assert_eq!(lanes, vec![LaneSeg { from_col: 0, to_col: 0 }, LaneSeg { from_col: 1, to_col: 1 }, LaneSeg { from_col: 2, to_col: 2 }]);

    let (lanes_conn, node_col_conn) = parse_rail_lanes("|/");
    assert_eq!(node_col_conn, None);
    assert_eq!(lanes_conn, vec![LaneSeg { from_col: 0, to_col: 0 }, LaneSeg { from_col: 1, to_col: 0 }]);
}

#[test]
fn parse_graph_reads_commit_and_connector_rows() {
    let raw = "\
* 3aee5bb|3aee5bb1234567890abcdef1234567890abcdef|p1|Alice|2 hours ago|HEAD -> main, origin/main|fix the gate
| * abc1234|abc1234567890abcdef1234567890abcdef1234|p2|Alice|1 hour ago|quark/acp-claude/01K|wip on branch
|/
* def5678|def5678567890abcdef1234567890abcdef1234|p3|Bob|3 hours ago||earlier commit";
    let rows = parse_graph(raw);
    assert_eq!(rows.len(), 4);

    assert_eq!(rows[0], GraphRow {
        rail: "*".into(),
        hash: Some("3aee5bb".into()),
        full_hash: Some("3aee5bb1234567890abcdef1234567890abcdef".into()),
        parents: vec!["p1".into()],
        author: Some("Alice".into()),
        relative_date: Some("2 hours ago".into()),
        decorations: vec![
            RefDecoration { name: "main".into(), kind: RefKind::Head },
            RefDecoration { name: "origin/main".into(), kind: RefKind::RemoteBranch },
        ],
        subject: "fix the gate".into(),
        lanes: vec![LaneSeg { from_col: 0, to_col: 0 }],
        node_col: Some(0),
    });
    // Commit in a non-first lane: rail keeps the leading connectors up to the `*`.
    assert_eq!(rows[1], GraphRow {
        rail: "| *".into(),
        hash: Some("abc1234".into()),
        full_hash: Some("abc1234567890abcdef1234567890abcdef1234".into()),
        parents: vec!["p2".into()],
        author: Some("Alice".into()),
        relative_date: Some("1 hour ago".into()),
        decorations: vec![RefDecoration { name: "quark/acp-claude/01K".into(), kind: RefKind::LocalBranch }],
        subject: "wip on branch".into(),
        lanes: vec![LaneSeg { from_col: 0, to_col: 0 }, LaneSeg { from_col: 1, to_col: 1 }],
        node_col: Some(1),
    });
    // Pure connector row — rail only, no commit.
    assert_eq!(rows[2], GraphRow {
        rail: "|/".into(),
        lanes: vec![LaneSeg { from_col: 0, to_col: 0 }, LaneSeg { from_col: 1, to_col: 0 }],
        node_col: None,
        ..Default::default()
    });
    assert_eq!(rows[3].hash.as_deref(), Some("def5678"));
    assert!(rows[3].decorations.is_empty());
    assert_eq!(rows[3].subject, "earlier commit");
    assert_eq!(rows[3].node_col, Some(0));
}

#[test]
fn parse_graph_keeps_the_lanes_that_continue_past_the_commit() {
    // `* | |` — cutting the rail at the `*` would read the next `|` as the sha.
    let rows = parse_graph("* | | 1234abc|1234abc1234567890abcdef1234567890abcdef|p1 p2|Alice|1 hour ago||a merge point");
    assert_eq!(rows[0], GraphRow {
        rail: "* | |".into(),
        hash: Some("1234abc".into()),
        full_hash: Some("1234abc1234567890abcdef1234567890abcdef".into()),
        parents: vec!["p1".into(), "p2".into()],
        author: Some("Alice".into()),
        relative_date: Some("1 hour ago".into()),
        decorations: vec![],
        subject: "a merge point".into(),
        lanes: vec![LaneSeg { from_col: 0, to_col: 0 }, LaneSeg { from_col: 1, to_col: 1 }, LaneSeg { from_col: 2, to_col: 2 }],
        node_col: Some(0),
    });
}

#[test]
fn parse_graph_rich_metadata() {
    let raw = "\
* 3aee5bb|3aee5bb1234567890abcdef1234567890abcdef|abc1234 def5678|Jane Doe|2 hours ago|HEAD -> main, tag: v1.0.0, origin/main, quark/cli-agy/01KY8CCE|feat: rich graph
| * c1d2e3f|c1d2e3f4567890abcdef1234567890abcdef12|parent1|John Smith|3 days ago||fix: bug (Task 3)
|/";
    let rows = parse_graph(raw);
    assert_eq!(rows.len(), 3);

    let r0 = &rows[0];
    assert_eq!(r0.rail, "*");
    assert_eq!(r0.hash.as_deref(), Some("3aee5bb"));
    assert_eq!(
        r0.full_hash.as_deref(),
        Some("3aee5bb1234567890abcdef1234567890abcdef")
    );
    assert_eq!(r0.parents, vec!["abc1234", "def5678"]);
    assert_eq!(r0.author.as_deref(), Some("Jane Doe"));
    assert_eq!(r0.relative_date.as_deref(), Some("2 hours ago"));
    assert_eq!(r0.subject, "feat: rich graph");
    assert_eq!(
        r0.decorations,
        vec![
            RefDecoration {
                name: "main".into(),
                kind: RefKind::Head,
            },
            RefDecoration {
                name: "v1.0.0".into(),
                kind: RefKind::Tag,
            },
            RefDecoration {
                name: "origin/main".into(),
                kind: RefKind::RemoteBranch,
            },
            RefDecoration {
                name: "quark/cli-agy/01KY8CCE".into(),
                kind: RefKind::LocalBranch,
            },
        ]
    );

    let r1 = &rows[1];
    assert_eq!(r1.rail, "| *");
    assert_eq!(r1.hash.as_deref(), Some("c1d2e3f"));
    assert_eq!(
        r1.full_hash.as_deref(),
        Some("c1d2e3f4567890abcdef1234567890abcdef12")
    );
    assert_eq!(r1.parents, vec!["parent1"]);
    assert_eq!(r1.author.as_deref(), Some("John Smith"));
    assert_eq!(r1.relative_date.as_deref(), Some("3 days ago"));
    assert_eq!(r1.subject, "fix: bug (Task 3)");
    assert!(r1.decorations.is_empty());

    let r2 = &rows[2];
    assert_eq!(r2.rail, "|/");
    assert!(r2.hash.is_none());
    assert!(r2.full_hash.is_none());
    assert!(r2.parents.is_empty());
    assert!(r2.author.is_none());
    assert!(r2.relative_date.is_none());
    assert_eq!(r2.subject, "");
    assert!(r2.decorations.is_empty());
}

#[test]
fn test_parse_diff() {
    let raw = "\
diff --git a/crates/ui/src/table/table.rs b/crates/ui/src/table/table.rs
index a1b2c3d..e4f5g6h 100644
--- a/crates/ui/src/table/table.rs
+++ b/crates/ui/src/table/table.rs
@@ -10,3 +10,4 @@
 fn foo() {
-    println!(\"old\");
+    println!(\"new\");
+    println!(\"added\");
 }";
    let files = parse_diff(raw);
    assert_eq!(files.len(), 1);
    let file = &files[0];
    assert_eq!(file.path, "crates/ui/src/table/table.rs");
    assert_eq!(file.added, 2);
    assert_eq!(file.removed, 1);
    assert_eq!(file.hunks.len(), 1);

    let hunk = &file.hunks[0];
    assert_eq!(hunk.header, "@@ -10,3 +10,4 @@");
    assert_eq!(hunk.lines.len(), 5);
    assert_eq!(hunk.lines[0], DiffLine::Context("fn foo() {".to_string()));
    assert_eq!(
        hunk.lines[1],
        DiffLine::Removed("    println!(\"old\");".to_string())
    );
    assert_eq!(
        hunk.lines[2],
        DiffLine::Added("    println!(\"new\");".to_string())
    );
    assert_eq!(
        hunk.lines[3],
        DiffLine::Added("    println!(\"added\");".to_string())
    );
}

#[test]
fn commit_diff_parses_patch() {
    let raw_patch = "\
commit 3aee5bb1234567890abcdef1234567890abcdef
Author: Alice <alice@orch.dev>
Date:   Thu Jul 23 22:00:00 2026 -0400

feat: example commit

diff --git a/src/lib.rs b/src/lib.rs
index a1b2c3d..e4f5g6h 100644
--- a/src/lib.rs
+++ b/src/lib.rs
@@ -1,2 +1,3 @@
 context
-old
+new
";
    let parsed = parse_diff(raw_patch);
    assert_eq!(parsed.len(), 1);
    assert_eq!(parsed[0].path, "src/lib.rs");

    let diffs = commit_diff(Path::new("."), "HEAD");
    assert!(diffs.is_some());
}

#[test]
fn test_revert_and_unabandon() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let run_git_cmd = |args: &[&str]| {
        std::process::Command::new("git")
            .current_dir(root)
            .env("GIT_AUTHOR_NAME", "Test")
            .env("GIT_AUTHOR_EMAIL", "test@example.com")
            .env("GIT_COMMITTER_NAME", "Test")
            .env("GIT_COMMITTER_EMAIL", "test@example.com")
            .args(args)
            .output()
            .unwrap()
    };
    assert!(run_git_cmd(&["init", "-q", "-b", "main"]).status.success());
    assert!(run_git_cmd(&["config", "user.name", "Test"]).status.success());
    assert!(run_git_cmd(&["config", "user.email", "test@example.com"]).status.success());
    std::fs::write(root.join("file1.txt"), "1\n").unwrap();
    assert!(run_git_cmd(&["add", "."]).status.success());
    assert!(run_git_cmd(&["commit", "-q", "-m", "init"]).status.success());
    std::fs::write(root.join("file2.txt"), "2\n").unwrap();
    assert!(run_git_cmd(&["add", "."]).status.success());
    assert!(run_git_cmd(&["commit", "-q", "-m", "second"]).status.success());

    let res_revert = revert_last_landed_commit(root);
    assert!(res_revert.contains("Successfully created revert commit"), "res_revert: {res_revert}");

    let res_unabandon = unabandon_branch(root, "nonexistent-slug");
    assert!(res_unabandon.contains("No archive tag found"));
}

#[test]
fn test_commit_message() {
    let msg = commit_message(Path::new("."), "HEAD");
    assert!(msg.is_some());
    assert!(!msg.unwrap().is_empty());
}

#[test]
fn test_is_git_repo_and_init_repository() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();

    // Non-git directory initially
    assert!(!is_git_repo(root));
    assert!(!has_commits(root));

    // Initialize repository
    let res = init_repository(root).unwrap();
    assert!(res.contains("Initialized Git repository"), "res: {res}");
    assert!(is_git_repo(root));
    assert!(has_commits(root));

    // .gitignore created and contains .hadron/trees/
    let gitignore = std::fs::read_to_string(root.join(".gitignore")).unwrap();
    assert!(gitignore.contains(".hadron/trees/"));
    assert!(gitignore.contains(".hadron/gluon.lock"));

    // Idempotent re-initialization
    let res2 = init_repository(root).unwrap();
    assert!(res2.contains("already initialized"), "res2: {res2}");
}

#[test]
fn test_parse_github_actions_and_security_alerts_json() {
    let actions_json = br#"[
        {
            "databaseId": 24942254835,
            "displayTitle": "fix(chamber): demo models",
            "workflowName": "CodeQL",
            "headBranch": "main",
            "status": "completed",
            "conclusion": "success",
            "event": "push",
            "url": "https://github.com/s0lda/hadron/actions/runs/24942254835",
            "createdAt": "2026-10-26T16:40:00Z"
        },
        {
            "databaseId": 24942254900,
            "displayTitle": "chore(release): v0.33.14",
            "workflowName": "Release",
            "headBranch": "main",
            "status": "completed",
            "conclusion": "failure",
            "event": "push",
            "url": "https://github.com/s0lda/hadron/actions/runs/24942254900",
            "createdAt": "2026-10-26T16:45:00Z"
        }
    ]"#;
    let runs = parse_github_actions_json(actions_json).unwrap();
    assert_eq!(runs.len(), 2);
    assert!(!runs[0].is_failed());
    assert!(runs[1].is_failed());
    assert_eq!(runs[1].workflow_name, "Release");
    assert_eq!(runs[1].created_at, "2026-10-26");

    let codeql_json = br#"[
        {
            "number": 1,
            "state": "open",
            "html_url": "https://github.com/s0lda/hadron/security/code-scanning/1",
            "created_at": "2026-04-21T20:43:39Z",
            "rule": {
                "id": "rust/cleartext-logging",
                "description": "Cleartext logging of sensitive information",
                "security_severity_level": "high"
            },
            "tool": { "name": "CodeQL" },
            "most_recent_instance": {
                "location": {
                    "path": "crates/hadron-gluon/examples/acp_probe.rs",
                    "start_line": 69
                },
                "message": { "text": "This operation writes session_id to a log file." }
            }
        }
    ]"#;
    let cs_alerts = parse_code_scanning_alerts_json(codeql_json).unwrap();
    assert_eq!(cs_alerts.len(), 1);
    assert_eq!(cs_alerts[0].source, "CodeQL");
    assert_eq!(cs_alerts[0].rule_id, "rust/cleartext-logging");
    assert_eq!(cs_alerts[0].severity, "high");
    assert_eq!(
        cs_alerts[0].location.as_deref(),
        Some("crates/hadron-gluon/examples/acp_probe.rs:69")
    );

    let dependabot_json = br#"[
        {
            "number": 2,
            "state": "open",
            "html_url": "https://github.com/s0lda/hadron/security/dependabot/2",
            "created_at": "2026-10-25T10:00:00Z",
            "dependency": {
                "package": { "name": "rustls-webpki" },
                "manifest_path": "Cargo.lock"
            },
            "security_advisory": {
                "cve_id": "CVE-2026-39863",
                "summary": "URI name constraint validation bypass",
                "severity": "medium"
            }
        }
    ]"#;
    let dep_alerts = parse_dependabot_alerts_json(dependabot_json).unwrap();
    assert_eq!(dep_alerts.len(), 1);
    assert_eq!(dep_alerts[0].source, "Dependabot");
    assert_eq!(dep_alerts[0].rule_id, "CVE-2026-39863");
    assert_eq!(dep_alerts[0].location.as_deref(), Some("Cargo.lock"));
}

#[test]
fn test_format_security_alerts_remediation_message() {
    let alert1 = GitHubSecurityAlertInfo {
        number: 1,
        source: "CodeQL".to_string(),
        rule_id: "rust/cleartext-logging".to_string(),
        severity: "high".to_string(),
        summary: "Cleartext logging of sensitive information".to_string(),
        location: Some("crates/hadron-gluon/examples/acp_probe.rs:69".to_string()),
        state: "open".to_string(),
        url: "https://github.com/s0lda/hadron/security/code-scanning/1".to_string(),
        created_at: "2026-04-21T20:43:39Z".to_string(),
    };

    let alert2 = GitHubSecurityAlertInfo {
        number: 2,
        source: "Dependabot".to_string(),
        rule_id: "CVE-2026-39863".to_string(),
        severity: "medium".to_string(),
        summary: "URI name constraint validation bypass".to_string(),
        location: Some("Cargo.lock".to_string()),
        state: "open".to_string(),
        url: "https://github.com/s0lda/hadron/security/dependabot/2".to_string(),
        created_at: "2026-10-25T10:00:00Z".to_string(),
    };

    let alert_no_loc = GitHubSecurityAlertInfo {
        number: 3,
        source: "Dependabot".to_string(),
        rule_id: "GHSA-1234".to_string(),
        severity: "critical".to_string(),
        summary: "Remote code execution".to_string(),
        location: None,
        state: "open".to_string(),
        url: "https://github.com/s0lda/hadron/security/dependabot/3".to_string(),
        created_at: "2026-10-26T10:00:00Z".to_string(),
    };

    // Empty alerts fallback
    assert_eq!(
        format_security_alerts_remediation_message(&[]),
        "@orchestrator Check and remediate open security alerts."
    );

    // Single alert formatting with location
    assert_eq!(
        format_security_alerts_remediation_message(&[alert1.clone()]),
        "@orchestrator Remediate CodeQL security alert #1 (`rust/cleartext-logging`: Cleartext logging of sensitive information) at `crates/hadron-gluon/examples/acp_probe.rs:69` (https://github.com/s0lda/hadron/security/code-scanning/1). Once the fix is implemented and verified, close the alert on GitHub via `gh api --method PATCH repos/{owner}/{repo}/code-scanning/alerts/1 -f state=dismissed -f dismissed_reason=\"won't fix\" -f dismissed_comment=\"Remediated in repository\"`."
    );

    // Single alert formatting without location (defaults to "repository")
    assert_eq!(
        format_security_alerts_remediation_message(&[alert_no_loc.clone()]),
        "@orchestrator Remediate Dependabot security alert #3 (`GHSA-1234`: Remote code execution) at `repository` (https://github.com/s0lda/hadron/security/dependabot/3). Once the fix is implemented and verified, close the alert on GitHub via `gh api --method PATCH repos/{owner}/{repo}/dependabot/alerts/3 -f state=dismissed -f dismissed_reason=fix_started -f dismissed_comment=\"Remediated in repository\"`."
    );

    // Multiple alerts formatting packed into a single message
    let packed = format_security_alerts_remediation_message(&[alert1, alert2, alert_no_loc]);
    assert_eq!(
        packed,
        "@orchestrator Remediate the following 3 security alerts and close each on GitHub once fixed:\n\
        - CodeQL security alert #1 (`rust/cleartext-logging`: Cleartext logging of sensitive information) at `crates/hadron-gluon/examples/acp_probe.rs:69` (https://github.com/s0lda/hadron/security/code-scanning/1) — close once fixed via `gh api --method PATCH repos/{owner}/{repo}/code-scanning/alerts/1 -f state=dismissed -f dismissed_reason=\"won't fix\" -f dismissed_comment=\"Remediated in repository\"`\n\
        - Dependabot security alert #2 (`CVE-2026-39863`: URI name constraint validation bypass) at `Cargo.lock` (https://github.com/s0lda/hadron/security/dependabot/2) — close once fixed via `gh api --method PATCH repos/{owner}/{repo}/dependabot/alerts/2 -f state=dismissed -f dismissed_reason=fix_started -f dismissed_comment=\"Remediated in repository\"`\n\
        - Dependabot security alert #3 (`GHSA-1234`: Remote code execution) at `repository` (https://github.com/s0lda/hadron/security/dependabot/3) — close once fixed via `gh api --method PATCH repos/{owner}/{repo}/dependabot/alerts/3 -f state=dismissed -f dismissed_reason=fix_started -f dismissed_comment=\"Remediated in repository\"`"
    );
}

#[test]
fn test_parse_dependabot_alerts_reconciles_local_cargo_lock() {
    let rustls_alerts_json = br#"[
        {
            "number": 5,
            "state": "open",
            "html_url": "https://github.com/s0lda/hadron/security/dependabot/5",
            "created_at": "2026-10-27T20:12:47Z",
            "dependency": {
                "package": { "ecosystem": "rust", "name": "rustls" },
                "manifest_path": "Cargo.lock",
                "version_requirement": "= 0.23.45"
            },
            "security_advisory": {
                "ghsa_id": "GHSA-vp88-798v-h67f",
                "summary": "rustls: ECH rejection can expose buffered application data to authenticated outer server before `ech_required` alert",
                "severity": "low"
            },
            "security_vulnerability": {
                "vulnerable_version_range": ">= 0.23.44, < 0.23.46",
                "first_patched_version": { "identifier": "0.23.46" }
            }
        },
        {
            "number": 4,
            "state": "open",
            "html_url": "https://github.com/s0lda/hadron/security/dependabot/4",
            "created_at": "2026-10-27T20:12:46Z",
            "dependency": {
                "package": { "ecosystem": "rust", "name": "rustls" },
                "manifest_path": "Cargo.lock",
                "version_requirement": "= 0.23.45"
            },
            "security_advisory": {
                "ghsa_id": "GHSA-w44r-93j7-qv28",
                "summary": "rustls: An unauthenticated ServerHello poisons the per-name key-exchange record, so later ClientHellos carry only a classical X25519 share",
                "severity": "low"
            },
            "security_vulnerability": {
                "vulnerable_version_range": "< 0.23.46",
                "first_patched_version": { "identifier": "0.23.46" }
            }
        },
        {
            "number": 3,
            "state": "open",
            "html_url": "https://github.com/s0lda/hadron/security/dependabot/3",
            "created_at": "2026-10-27T20:12:46Z",
            "dependency": {
                "package": { "ecosystem": "rust", "name": "rustls" },
                "manifest_path": "Cargo.lock",
                "version_requirement": "= 0.23.45"
            },
            "security_advisory": {
                "ghsa_id": "GHSA-c8m5-c952-6cm4",
                "summary": "Rustls: Session Debug formatting exposes TLS master secrets and resumption PSKs",
                "severity": "medium"
            },
            "security_vulnerability": {
                "vulnerable_version_range": "< 0.23.46",
                "first_patched_version": { "identifier": "0.23.46" }
            }
        },
        {
            "number": 2,
            "state": "open",
            "html_url": "https://github.com/s0lda/hadron/security/dependabot/2",
            "created_at": "2026-10-27T20:12:46Z",
            "dependency": {
                "package": { "ecosystem": "rust", "name": "rustls" },
                "manifest_path": "Cargo.lock",
                "version_requirement": "= 0.23.45"
            },
            "security_advisory": {
                "ghsa_id": "GHSA-h2v8-394m-p7vv",
                "summary": "Rustls: Brotli certificate decompression can allocate an attacker-controlled amount of memory up to 1 GiB before authentication.",
                "severity": "low"
            },
            "security_vulnerability": {
                "vulnerable_version_range": "< 0.23.46",
                "first_patched_version": { "identifier": "0.23.46" }
            }
        }
    ]"#;

    let tmp = tempfile::tempdir().unwrap();
    std::fs::write(
        tmp.path().join("Cargo.lock"),
        "version = 4\n\n[[package]]\nname = \"rustls\"\nversion = \"0.23.45\"\n",
    )
    .unwrap();
    let unpatched =
        parse_dependabot_alerts_json_for_repo(rustls_alerts_json, Some(tmp.path())).unwrap();
    assert_eq!(unpatched.len(), 4);

    std::fs::write(
        tmp.path().join("Cargo.lock"),
        "version = 4\n\n[[package]]\nname = \"rustls\"\nversion = \"0.23.46\"\n",
    )
    .unwrap();
    let patched =
        parse_dependabot_alerts_json_for_repo(rustls_alerts_json, Some(tmp.path())).unwrap();
    assert!(patched.is_empty());
    assert_eq!(
        remediated_dependabot_alert_numbers(rustls_alerts_json, tmp.path()),
        vec![5, 4, 3, 2]
    );

    // Verify against the actual workspace Cargo.lock
    let workspace_root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(|p| p.parent())
        .unwrap();
    let workspace_alerts =
        parse_dependabot_alerts_json_for_repo(rustls_alerts_json, Some(workspace_root))
            .unwrap();
    assert!(
        workspace_alerts.is_empty(),
        "workspace Cargo.lock must remediate all 4 rustls Dependabot alerts (#2, #3, #4, #5)"
    );

    // Reject path traversal in manifest_path
    assert!(!is_cargo_lock_alert_remediated(
        tmp.path(),
        "../Cargo.lock",
        "rustls",
        Some("= 0.23.45"),
        Some("0.23.46"),
    ));
}

#[test]
fn branch_diff_includes_uncommitted_and_untracked_worktree_changes() {
    let tmp = tempfile::tempdir().unwrap();
    let repo = tmp.path();
    run_git(repo, &["init", "-b", "main"]);
    run_git(repo, &["config", "user.name", "Test"]);
    run_git(repo, &["config", "user.email", "test@example.com"]);
    std::fs::write(repo.join("tracked.txt"), "line1\n").unwrap();
    run_git(repo, &["add", "tracked.txt"]);
    run_git(repo, &["commit", "-m", "init"]);

    let wt_dir = repo.join(".hadron").join("trees").join("worker");
    std::fs::create_dir_all(wt_dir.parent().unwrap()).unwrap();
    let branch = "quark/worker/01TEST";
    run_git(
        repo,
        &[
            "worktree",
            "add",
            "-b",
            branch,
            &wt_dir.to_string_lossy(),
            "main",
        ],
    );

    // Make uncommitted edit + untracked file in the worktree (no commit yet)
    std::fs::write(wt_dir.join("tracked.txt"), "line1\nline2\n").unwrap();
    std::fs::write(wt_dir.join("new_file.rs"), "pub fn work() {}\n").unwrap();

    let diffs = branch_diff(repo, "main", branch).expect("branch_diff should succeed");
    let paths: Vec<&str> = diffs.iter().map(|d| d.path.as_str()).collect();
    assert!(
        paths.contains(&"tracked.txt"),
        "uncommitted tracked file edit in worktree must appear in branch_diff: {paths:?}"
    );
    assert!(
        paths.contains(&"new_file.rs"),
        "untracked file in worktree must appear in branch_diff: {paths:?}"
    );
}

#[test]
fn test_parse_github_issue_detail_and_prompt() {
    let json = br#"{
        "number": 42,
        "title": "Stream merge gate logs live",
        "body": "Users cannot see cargo test progress until 15m timeout.",
        "url": "https://github.com/s0lda/hadron/issues/42",
        "labels": [{"name": "enhancement"}, {"name": "ui"}]
    }"#;
    let detail = parse_github_issue_detail_json(json).expect("issue json parses");
    assert_eq!(detail.number, 42);
    assert_eq!(detail.labels, vec!["enhancement", "ui"]);

    let prompt = format_issue_dispatch_prompt(&detail);
    assert!(prompt.starts_with("@orchestrator Implement GitHub issue #42: Stream merge gate logs live"));
    assert!(prompt.contains("Labels: enhancement, ui"));
    assert!(prompt.contains("Users cannot see cargo test progress"));
    assert!(prompt.contains("https://github.com/s0lda/hadron/issues/42"));
}

#[test]
fn test_parse_github_pr_review_context_and_prompt() {
    let json = br#"{
        "number": 99,
        "title": "feat(gate): live output stream",
        "body": "Adds RPC gate streaming.",
        "url": "https://github.com/s0lda/hadron/pull/99",
        "headRefName": "feat/gate-stream",
        "reviews": [
            {"author": {"login": "reviewer1"}, "state": "CHANGES_REQUESTED", "body": "Handle stderr throttling"},
            {"author": {"login": "bot"}, "state": "COMMENTED", "body": ""}
        ],
        "comments": [
            {"author": {"login": "alice"}, "body": "Check windows build"}
        ],
        "statusCheckRollup": [
            {"name": "rust-tests", "conclusion": "FAILURE", "detailsUrl": "https://github.com/s0lda/hadron/runs/1"},
            {"name": "fmt", "conclusion": "SUCCESS"}
        ]
    }"#;
    let ctx = parse_github_pr_review_context_json(json).expect("pr json parses");
    assert_eq!(ctx.number, 99);
    assert_eq!(ctx.head_ref, "feat/gate-stream");
    assert_eq!(ctx.failing_checks.len(), 1);
    assert!(ctx.failing_checks[0].contains("rust-tests (FAILURE)"));
    assert_eq!(ctx.review_comments.len(), 2);

    let prompt = format_pr_review_dispatch_prompt(&ctx);
    assert!(prompt.starts_with("@orchestrator Fix review feedback and failing checks for PR #99 on branch `feat/gate-stream`: feat(gate): live output stream"));
    assert!(prompt.contains("Failing checks:"));
    assert!(prompt.contains("Review comments:"));
    assert!(prompt.contains("@reviewer1 (CHANGES_REQUESTED): Handle stderr throttling"));
    assert!(prompt.contains("@alice: Check windows build"));
}

#[test]
fn branch_diff_and_worktree_diff_reject_unsafe_git_refs() {
    let dir = tempfile::tempdir().unwrap();
    let marker = dir.path().join("pwned.txt");
    let unsafe_ref = format!("--output={}", marker.display());
    assert!(branch_diff(dir.path(), &unsafe_ref, "main").is_none());
    assert!(branch_diff(dir.path(), "main", &unsafe_ref).is_none());
    assert!(worktree_diff(dir.path(), &dir.path().to_string_lossy(), &unsafe_ref).is_none());
    assert!(commits_ahead(dir.path(), &unsafe_ref).is_none());
    assert!(commit_diff(dir.path(), &unsafe_ref).is_none());
    assert!(commit_message(dir.path(), &unsafe_ref).is_none());
    assert!(show_file_at_ref(dir.path(), &unsafe_ref, "Cargo.toml").is_none());
    assert!(!is_commit_merged(dir.path(), "abcdef0", &unsafe_ref));
    assert!(!marker.exists(), "unsafe git ref must never invoke git");
}

#[test]
fn parse_prune_args_handles_valid_and_invalid_modes() {
    assert_eq!(parse_prune_args(""), Ok(PruneMode::Preview));
    assert_eq!(parse_prune_args("  confirm "), Ok(PruneMode::ConfirmMergedOnly));
    assert_eq!(
        parse_prune_args("confirm --patch-equivalent"),
        Ok(PruneMode::ConfirmPatchEquivalent)
    );
    assert_eq!(
        parse_prune_args("--patch-equivalent CONFIRM"),
        Ok(PruneMode::ConfirmPatchEquivalent)
    );
    assert!(parse_prune_args("--force").is_err());
}

#[test]
fn prune_classifies_merged_patch_equivalent_active_and_unmerged_branches() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let git = |args: &[&str]| {
        hadron_lattice::wsl::git_command(root)
            .env("GIT_AUTHOR_NAME", "Test")
            .env("GIT_AUTHOR_EMAIL", "test@example.com")
            .env("GIT_COMMITTER_NAME", "Test")
            .env("GIT_COMMITTER_EMAIL", "test@example.com")
            .args(args)
            .output()
            .unwrap()
    };
    assert!(git(&["init", "-q", "-b", "main"]).status.success());
    std::fs::write(root.join("base.txt"), "base\n").unwrap();
    assert!(git(&["add", "."]).status.success());
    assert!(git(&["commit", "-q", "-m", "init"]).status.success());

    // 1. Merged quark branch (same commit as main)
    assert!(git(&["branch", "quark/a/01MERGED000000000000000000"]).status.success());

    // 2. Patch-equivalent quark branch (same patch cherry-picked onto main with different SHA)
    assert!(git(&["checkout", "-q", "-b", "quark/b/01PATCHEQ00000000000000000"]).status.success());
    std::fs::write(root.join("patch.txt"), "same patch\n").unwrap();
    assert!(git(&["add", "."]).status.success());
    assert!(git(&["commit", "-q", "-m", "add patch"]).status.success());
    let patch_sha = String::from_utf8_lossy(&git(&["rev-parse", "HEAD"]).stdout)
        .trim()
        .to_string();

    // 3. Unmerged stale quark branch (unique commit not on main)
    assert!(git(&["checkout", "-q", "main"]).status.success());
    assert!(git(&["checkout", "-q", "-b", "quark/c/01UNMERGED0000000000000000"]).status.success());
    std::fs::write(root.join("unique.txt"), "unique work\n").unwrap();
    assert!(git(&["add", "."]).status.success());
    assert!(git(&["commit", "-q", "-m", "unique"]).status.success());

    // Advance main with a different commit + cherry-pick of patch_sha
    assert!(git(&["checkout", "-q", "main"]).status.success());
    std::fs::write(root.join("main_only.txt"), "main\n").unwrap();
    assert!(git(&["add", "."]).status.success());
    assert!(git(&["commit", "-q", "-m", "main advance"]).status.success());
    assert!(git(&["cherry-pick", "-x", &patch_sha]).status.success());

    // 4. Active branch checked out in a live worktree
    let wt_dir = root.join(".hadron").join("trees").join("live-q");
    std::fs::create_dir_all(wt_dir.parent().unwrap()).unwrap();
    assert!(git(&[
        "worktree",
        "add",
        "-q",
        "-b",
        "quark/live-q/01ACTIVE000000000000000000",
        &wt_dir.to_string_lossy(),
        "main"
    ])
    .status
    .success());

    let preview = prune_worktrees_and_branches(root, PruneMode::Preview);
    assert!(preview.contains("1 merged"), "preview:\n{preview}");
    assert!(preview.contains("1 patch-equivalent"), "preview:\n{preview}");
    assert!(preview.contains("1 unmerged stale"), "preview:\n{preview}");
    assert!(preview.contains("1 active in worktrees"), "preview:\n{preview}");
    assert!(preview.contains("quark/a/01MERGED000000000000000000"), "preview:\n{preview}");
    assert!(preview.contains("quark/b/01PATCHEQ00000000000000000"), "preview:\n{preview}");
    assert!(preview.contains("quark/c/01UNMERGED0000000000000000"), "preview:\n{preview}");

    // Plain confirm deletes ONLY merged (`-d`), sparing patch-equivalent, unmerged, and active
    let confirm_merged = prune_worktrees_and_branches(root, PruneMode::ConfirmMergedOnly);
    assert!(confirm_merged.contains("1/1 branches cleaned"), "confirm:\n{confirm_merged}");
    assert!(confirm_merged.contains("1 patch-equivalent branch(es) remain"), "confirm:\n{confirm_merged}");
    let remaining = list_branches(root, "main");
    let names: Vec<&str> = remaining.iter().map(|b| b.name.as_str()).collect();
    assert!(!names.contains(&"quark/a/01MERGED000000000000000000"));
    assert!(names.contains(&"quark/b/01PATCHEQ00000000000000000"));
    assert!(names.contains(&"quark/c/01UNMERGED0000000000000000"));
    assert!(names.contains(&"quark/live-q/01ACTIVE000000000000000000"));

    // Explicit --patch-equivalent archives & deletes patch-equivalent, still sparing unmerged & active
    let confirm_pe = prune_worktrees_and_branches(root, PruneMode::ConfirmPatchEquivalent);
    assert!(confirm_pe.contains("1/1 branches cleaned"), "pe:\n{confirm_pe}");
    assert!(confirm_pe.contains("git cherry"), "pe:\n{confirm_pe}");
    let remaining2 = list_branches(root, "main");
    let names2: Vec<&str> = remaining2.iter().map(|b| b.name.as_str()).collect();
    assert!(!names2.contains(&"quark/b/01PATCHEQ00000000000000000"));
    assert!(names2.contains(&"quark/c/01UNMERGED0000000000000000"));
    assert!(names2.contains(&"quark/live-q/01ACTIVE000000000000000000"));

    // Archive tag was created before -D
    let tag_check = git(&["rev-parse", "--verify", "-q", "archive/b-01PATCHEQ00000000000000000"]);
    assert!(tag_check.status.success());
}

#[test]
fn unabandon_branch_restores_without_double_quark_prefix_and_rejects_unsafe_ref() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let git = |args: &[&str]| {
        hadron_lattice::wsl::git_command(root)
            .env("GIT_AUTHOR_NAME", "Test")
            .env("GIT_AUTHOR_EMAIL", "test@example.com")
            .env("GIT_COMMITTER_NAME", "Test")
            .env("GIT_COMMITTER_EMAIL", "test@example.com")
            .args(args)
            .output()
            .unwrap()
    };
    assert!(git(&["init", "-q", "-b", "main"]).status.success());
    std::fs::write(root.join("a.txt"), "hello\n").unwrap();
    assert!(git(&["add", "."]).status.success());
    assert!(git(&["commit", "-q", "-m", "init"]).status.success());

    // Tag in worktree::archive_and_prune_branch format: archive/quark-acp-agy-<26-char-ulid>
    assert!(git(&["tag", "archive/quark-acp-agy-01M90XC407H3E3A3ZS2NKKD0SY", "HEAD"]).status.success());
    let restored = unabandon_branch(root, "quark-acp-agy-01M90XC407H3E3A3ZS2NKKD0SY");
    assert!(
        restored.contains("Restored branch `quark/acp-agy/01M90XC407H3E3A3ZS2NKKD0SY`"),
        "must not double-prefix quark/quark-*: {restored}"
    );

    // Tag in vcs::archive_tag_name format: archive/cli-agy-<26-char-ulid>, invoked with full branch name
    assert!(git(&["tag", "archive/cli-agy-01M90XC407H3E3A3ZS2NKKD0SZ", "HEAD"]).status.success());
    let restored2 = unabandon_branch(root, "quark/cli-agy/01M90XC407H3E3A3ZS2NKKD0SZ");
    assert!(
        restored2.contains("Restored branch `quark/cli-agy/01M90XC407H3E3A3ZS2NKKD0SZ`"),
        "must resolve full quark/... branch input: {restored2}"
    );

    // Tag in wip rescue format: archive/quark-<seat>-wip-<26-char-ulid>
    assert!(git(&["tag", "archive/quark-cli-agy-wip-01M90XC407H3E3A3ZS2NKKD0SA", "HEAD"]).status.success());
    let restored3 = unabandon_branch(root, "archive/quark-cli-agy-wip-01M90XC407H3E3A3ZS2NKKD0SA");
    assert!(
        restored3.contains("Restored branch `quark/cli-agy/wip-01M90XC407H3E3A3ZS2NKKD0SA`"),
        "must preserve wip-<ULID> segment: {restored3}"
    );

    // Unsafe ref rejected
    let bad = unabandon_branch(root, "--delete");
    assert!(bad.contains("Refused unsafe git ref"), "bad: {bad}");
    assert!(list_branches(root, "--all").is_empty());
    assert!(list_remote_branches(root, "--all").is_empty());
}

#[test]
fn prune_patch_equivalent_refuses_delete_when_archive_tag_points_to_different_sha() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let git = |args: &[&str]| {
        hadron_lattice::wsl::git_command(root)
            .env("GIT_AUTHOR_NAME", "Test")
            .env("GIT_AUTHOR_EMAIL", "test@example.com")
            .env("GIT_COMMITTER_NAME", "Test")
            .env("GIT_COMMITTER_EMAIL", "test@example.com")
            .args(args)
            .output()
            .unwrap()
    };
    assert!(git(&["init", "-q", "-b", "main"]).status.success());
    std::fs::write(root.join("base.txt"), "base\n").unwrap();
    assert!(git(&["add", "."]).status.success());
    assert!(git(&["commit", "-q", "-m", "base"]).status.success());
    let base_sha = String::from_utf8_lossy(&git(&["rev-parse", "HEAD"]).stdout)
        .trim()
        .to_string();

    // Create patch-equivalent branch whose patch is cherry-picked onto main
    assert!(git(&["checkout", "-q", "-b", "quark/b/01COLLIDE00000000000000000"]).status.success());
    std::fs::write(root.join("pe.txt"), "pe\n").unwrap();
    assert!(git(&["add", "."]).status.success());
    assert!(git(&["commit", "-q", "-m", "pe change"]).status.success());
    let pe_sha = String::from_utf8_lossy(&git(&["rev-parse", "HEAD"]).stdout)
        .trim()
        .to_string();
    assert!(git(&["checkout", "-q", "main"]).status.success());
    // Advance main so cherry-pick creates a distinct commit hash (unmerged in git branch --merged,
    // patch-equivalent in git cherry).
    std::fs::write(root.join("other.txt"), "other\n").unwrap();
    assert!(git(&["add", "."]).status.success());
    assert!(git(&["commit", "-q", "-m", "advance main"]).status.success());
    assert!(git(&["cherry-pick", &pe_sha]).status.success());

    // Pre-create a colliding archive tag pointing to base_sha (NOT pe_sha)
    assert!(git(&["tag", "archive/b-01COLLIDE00000000000000000", &base_sha]).status.success());

    let res = prune_worktrees_and_branches(root, PruneMode::ConfirmPatchEquivalent);
    assert!(
        res.contains("0/1 branches cleaned") && res.contains("different commit"),
        "must refuse -D when archive tag points to a different commit: {res}"
    );
    let remaining = list_branches(root, "main");
    assert!(
        remaining.iter().any(|b| b.name == "quark/b/01COLLIDE00000000000000000"),
        "branch must remain intact when archive tag SHA mismatches"
    );
}

#[test]
fn interpret_bounded_vcs_output_strips_wsl_noise_and_surfaces_timeouts_and_errors() {
    let noisy_ok = hadron_forge::exec::BoundedOutput {
        code: Some(0),
        stdout: b"wsl: Failed to mount D:\\\n[{\"number\":42,\"title\":\"Fix crash\",\"author\":{\"login\":\"alice\"},\"state\":\"OPEN\",\"url\":\"https://example.com/42\",\"createdAt\":\"2026-12-05T10:00:00Z\"}]\n".to_vec(),
        stderr: Vec::new(),
        timed_out: false,
    };
    let cleaned = interpret_bounded_vcs_output(&noisy_ok, "fallback").unwrap();
    let issues = parse_github_issues_json(cleaned.as_bytes()).unwrap();
    assert_eq!(issues.len(), 1);
    assert_eq!(issues[0].number, 42);
    assert_eq!(issues[0].author, "alice");

    let noisy_prs = hadron_forge::exec::BoundedOutput {
        code: Some(0),
        stdout: b"wsl: Unknown key in /etc/wsl.conf\n[{\"number\":7,\"title\":\"Hardening\",\"author\":{\"login\":\"bob\"},\"state\":\"OPEN\",\"url\":\"https://example.com/7\",\"headRefName\":\"fix/hardening\"}]\n".to_vec(),
        stderr: Vec::new(),
        timed_out: false,
    };
    let cleaned_prs = interpret_bounded_vcs_output(&noisy_prs, "fallback").unwrap();
    let prs = parse_github_prs_json(cleaned_prs.as_bytes()).unwrap();
    assert_eq!(prs.len(), 1);
    assert_eq!(prs[0].head_branch, "fix/hardening");

    let timed_out = hadron_forge::exec::BoundedOutput {
        code: None,
        stdout: Vec::new(),
        stderr: b"gh issue list timed out after 30s and its process group was killed".to_vec(),
        timed_out: true,
    };
    let err = interpret_bounded_vcs_output(&timed_out, "default err").unwrap_err();
    assert!(err.contains("timed out"), "err: {err}");

    let empty_err = hadron_forge::exec::BoundedOutput {
        code: Some(1),
        stdout: Vec::new(),
        stderr: b"wsl: Failed to mount C:\\\n".to_vec(),
        timed_out: false,
    };
    assert_eq!(
        interpret_bounded_vcs_output(&empty_err, "default err").unwrap_err(),
        "default err"
    );
}

#[cfg(unix)]
#[test]
fn run_vcs_bounded_kills_stalled_subprocess_on_deadline() {
    let mut cmd = std::process::Command::new("sh");
    cmd.args(["-c", "sleep 5"]);
    let err = run_vcs_bounded(
        cmd,
        std::time::Duration::from_millis(50),
        "test sleep",
        "invoke failed",
        "default fail",
    )
    .unwrap_err();
    assert!(err.contains("timed out"), "expected timeout error, got: {err}");
}

#[test]
fn fetch_github_security_alerts_requires_repo_slug_and_errors_without_gh_success() {
    let dir = tempfile::tempdir().unwrap();
    // No git remote -> explicit slug error.
    let no_slug = fetch_github_security_alerts(dir.path(), None).unwrap_err();
    assert!(no_slug.contains("No GitHub repository slug"), "{no_slug}");

    // Explicit fake slug in empty dir -> `gh` fails (unauthenticated / missing / non-repo)
    // and both endpoints fail, so error is surfaced instead of silently returning Ok([]).
    let err = fetch_github_security_alerts(dir.path(), Some("nonexistent-owner/nonexistent-repo"))
        .unwrap_err();
    assert!(!err.is_empty());
}

#[test]
fn fold_security_alert_responses_sets_any_ok_only_after_json_parse_succeeds() {
    let mut closed = Vec::new();
    let err = fold_security_alert_responses(
        Ok("<html>not json</html>".to_string()),
        Err("403 forbidden".to_string()),
        None,
        |num| closed.push(num),
    )
    .unwrap_err();
    assert!(err.contains("403 forbidden"), "got: {err}");
    assert!(closed.is_empty());

    let err_both_malformed = fold_security_alert_responses(
        Ok("bad1".to_string()),
        Ok("bad2".to_string()),
        None,
        |num| closed.push(num),
    )
    .unwrap_err();
    assert!(!err_both_malformed.is_empty());

    let ok_one_parse_one_fail = fold_security_alert_responses(
        Ok("[]".to_string()),
        Err("dependabot disabled".to_string()),
        None,
        |num| closed.push(num),
    )
    .unwrap();
    assert!(ok_one_parse_one_fail.is_empty());
}

#[test]
fn list_worktrees_populates_live_collisions_for_dirty_and_ahead_worktrees() {
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path().join("repo");
    std::fs::create_dir_all(&repo).unwrap();

    let git = |cwd: &Path, args: &[&str]| {
        let out = std::process::Command::new("git")
            .current_dir(cwd)
            .env("GIT_AUTHOR_NAME", "Test")
            .env("GIT_AUTHOR_EMAIL", "test@example.com")
            .env("GIT_COMMITTER_NAME", "Test")
            .env("GIT_COMMITTER_EMAIL", "test@example.com")
            .args(args)
            .output()
            .expect("git invocation");
        assert!(
            out.status.success(),
            "git {:?} failed: {}",
            args,
            String::from_utf8_lossy(&out.stderr)
        );
    };

    git(&repo, &["init", "-b", "main"]);
    std::fs::write(repo.join("shared.txt"), "base\n").unwrap();
    std::fs::write(repo.join("only_a.txt"), "a\n").unwrap();
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-m", "init"]);

    let wt_a = dir.path().join("wt-alpha");
    let wt_b = dir.path().join("wt-beta");
    git(
        &repo,
        &[
            "worktree",
            "add",
            "-b",
            "quark/alpha/01A",
            wt_a.to_str().unwrap(),
        ],
    );
    git(
        &repo,
        &[
            "worktree",
            "add",
            "-b",
            "quark/beta/01B",
            wt_b.to_str().unwrap(),
        ],
    );

    // wt-alpha commits changes ahead of main to shared.txt and only_a.txt
    std::fs::write(wt_a.join("shared.txt"), "alpha\n").unwrap();
    std::fs::write(wt_a.join("only_a.txt"), "alpha-only\n").unwrap();
    git(&wt_a, &["add", "."]);
    git(&wt_a, &["commit", "-m", "alpha edits"]);

    // wt-beta leaves uncommitted edit on shared.txt plus an untracked disjoint file
    std::fs::write(wt_b.join("shared.txt"), "beta\n").unwrap();
    std::fs::write(wt_b.join("beta_new.txt"), "new\n").unwrap();

    let wts = list_worktrees(&repo);
    assert_eq!(wts.len(), 3);

    let main_wt = wts
        .iter()
        .find(|w| w.branch.as_deref() == Some("main"))
        .expect("main worktree");
    let alpha_wt = wts
        .iter()
        .find(|w| w.branch.as_deref() == Some("quark/alpha/01A"))
        .expect("alpha worktree");
    let beta_wt = wts
        .iter()
        .find(|w| w.branch.as_deref() == Some("quark/beta/01B"))
        .expect("beta worktree");

    assert!(main_wt.colliding_files.is_empty());
    assert_eq!(
        alpha_wt.colliding_files,
        vec![WorktreeFileCollision {
            path: "shared.txt".into(),
            peer_worktrees: vec!["beta".into()],
        }]
    );
    assert_eq!(
        beta_wt.colliding_files,
        vec![WorktreeFileCollision {
            path: "shared.txt".into(),
            peer_worktrees: vec!["alpha".into()],
        }]
    );
}

#[test]
fn checkout_branch_switches_local_branch_and_rejects_unsafe_ref() {
    let tmp = tempfile::tempdir().unwrap();
    let repo = tmp.path().to_path_buf();
    let git = |args: &[&str]| {
        let status = std::process::Command::new("git")
            .args(args)
            .current_dir(&repo)
            .status()
            .unwrap();
        assert!(status.success(), "git {args:?} failed");
    };
    git(&["init", "-b", "main"]);
    git(&["config", "user.name", "Test"]);
    git(&["config", "user.email", "test@example.com"]);
    std::fs::write(repo.join("a.txt"), "hello\n").unwrap();
    git(&["add", "."]);
    git(&["commit", "-m", "init"]);
    git(&["branch", "feat/demo"]);

    assert!(checkout_branch(&repo, "--orphan=evil").is_err());
    let msg = checkout_branch(&repo, "feat/demo").expect("checkout feat/demo");
    assert!(msg.contains("feat/demo"));
    let branches = list_branches(&repo, "main");
    assert!(branches.iter().any(|b| b.name == "feat/demo" && b.is_current));
}

#[test]
fn git_graph_args_exclude_internal_refs_before_all_unless_snapshots_shown() {
    let pretty = "--pretty=format:%h|%H|%p|%an|%ar|%D|%s";
    assert_eq!(
        build_commit_graph_args(GraphScope::All, false),
        vec![
            "log",
            "--graph",
            pretty,
            "--exclude=refs/hadron/*",
            "--exclude=refs/reaped/*",
            "--exclude=refs/tags/archive/*",
            "--all",
            "--",
        ]
    );
    assert_eq!(
        build_commit_graph_args(GraphScope::All, true),
        vec!["log", "--graph", pretty, "--all", "--"]
    );
    // `--exclude` only binds to the *next* `--all`: every exclusion must precede it.
    let args = build_commit_graph_args(GraphScope::All, false);
    let all_ix = args.iter().position(|a| *a == "--all").unwrap();
    assert!(args.iter().enumerate().all(|(i, a)| !a.starts_with("--exclude") || i < all_ix));
    // HEAD-scoped walks ignore the snapshot toggle (snapshot refs are not ancestors).
    for snapshots in [false, true] {
        assert_eq!(
            build_commit_graph_args(GraphScope::Current, snapshots),
            vec!["log", "--graph", pretty, "HEAD", "--"]
        );
        assert_eq!(
            build_commit_graph_args(GraphScope::FirstParent, snapshots),
            vec!["log", "--graph", pretty, "--first-parent", "HEAD", "--"]
        );
    }
}

fn graph_row_with_lanes(cols: usize) -> GraphRow {
    GraphRow {
        hash: Some("abc1234".into()),
        lanes: (0..cols).map(|c| LaneSeg { from_col: c, to_col: c }).collect(),
        node_col: Some(0),
        ..Default::default()
    }
}

#[test]
fn git_graph_gutter_covers_own_lanes_and_stays_narrow_far_from_a_burst() {
    // 200 rows of 1–2 lanes with one 10-lane burst at row 100.
    let rows: Vec<GraphRow> = (0..200)
        .map(|i| graph_row_with_lanes(if i == 100 { 10 } else { 1 + i % 2 }))
        .collect();
    let laid = layout_graph_rows(rows.clone(), false);
    assert_eq!(laid.len(), rows.len());
    for (i, d) in laid.iter().enumerate() {
        let GraphGutter::Rails { lanes } = d.gutter() else {
            panic!("row {i}: unfiltered rows must keep rails");
        };
        // Never narrower than the row itself (the row clips with `overflow_hidden`).
        assert!(lanes >= own_lanes(&d.row), "row {i}: {lanes} < own");
        let near_burst = i.abs_diff(100) <= GUTTER_WINDOW;
        if near_burst {
            assert_eq!(lanes, 10, "row {i} is inside the burst's window");
        } else {
            assert_eq!(lanes, 2, "row {i} must not be padded by a distant burst");
        }
    }
}

#[test]
fn git_graph_gutter_matches_brute_force_window_max_and_handles_edges() {
    assert!(layout_graph_rows(Vec::new(), false).is_empty());
    let one = layout_graph_rows(vec![GraphRow::default()], false);
    assert_eq!(one[0].gutter(), GraphGutter::Rails { lanes: 1 });

    let widths = [3usize, 1, 1, 7, 1, 2, 1, 1, 1, 4, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 5];
    let rows: Vec<GraphRow> = widths.iter().map(|&w| graph_row_with_lanes(w)).collect();
    let laid = layout_graph_rows(rows, false);
    for (i, d) in laid.iter().enumerate() {
        let lo = i.saturating_sub(GUTTER_WINDOW);
        let hi = (i + GUTTER_WINDOW).min(widths.len() - 1);
        let expected = *widths[lo..=hi].iter().max().unwrap();
        assert_eq!(d.gutter(), GraphGutter::Rails { lanes: expected }, "row {i}");
    }
}

#[test]
fn git_graph_gutter_is_dot_only_in_search_mode() {
    let rows = vec![graph_row_with_lanes(10), graph_row_with_lanes(1)];
    let laid = layout_graph_rows(rows, true);
    assert!(laid.iter().all(|d| d.gutter() == GraphGutter::DotOnly));
    assert_eq!(GraphGutter::DotOnly.lanes(), 1);
    assert_eq!(own_lanes(&laid[0].row), 10, "the row itself is untouched");
}

/// Rule 1: run the scoped walk against a REAL repo, not just the arg builder.
#[test]
fn git_graph_scoped_walk_hides_internal_refs_until_snapshots_are_shown() {
    use std::process::Command;
    let git = |dir: &Path, args: &[&str]| {
        let out = Command::new("git")
            .current_dir(dir)
            .env("GIT_AUTHOR_NAME", "hadron-test")
            .env("GIT_AUTHOR_EMAIL", "hadron-test@localhost")
            .env("GIT_COMMITTER_NAME", "hadron-test")
            .env("GIT_COMMITTER_EMAIL", "hadron-test@localhost")
            .args(args)
            .output()
            .expect("git must run");
        assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    };
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    git(root, &["init", "-q", "-b", "main"]);
    std::fs::write(root.join("f.txt"), "x\n").unwrap();
    git(root, &["add", "."]);
    git(root, &["commit", "-q", "-m", "init"]);
    // A dangling commit pinned only by a daemon snapshot ref.
    let tree = git(root, &["rev-parse", "HEAD^{tree}"]);
    let snap = git(root, &["commit-tree", &tree, "-p", "HEAD", "-m", "before acp-test"]);
    git(root, &["update-ref", "refs/hadron/snapshots/01TEST", &snap]);

    let hidden = commit_graph_scoped(root, GraphScope::All, false).expect("graph walk");
    assert!(hidden.contains("|init"), "{hidden}");
    assert!(!hidden.contains("before acp-test"), "{hidden}");

    let shown = commit_graph_scoped(root, GraphScope::All, true).expect("graph walk");
    assert!(shown.contains("before acp-test"), "{shown}");

    let current = GraphQuery { scope: GraphScope::Current, include_snapshots: true }
        .load(root)
        .expect("graph walk");
    assert!(!current.contains("before acp-test"), "{current}");
}

#[test]
fn is_cargo_lock_alert_remediated_rejects_oversized_lockfile() {
    let dir = tempfile::tempdir().unwrap();
    let normal_entry = "[[package]]\nname = \"demo-pkg\"\nversion = \"1.2.0\"\n";
    std::fs::write(dir.path().join("Cargo.lock"), normal_entry).unwrap();
    assert!(github::is_cargo_lock_alert_remediated(
        dir.path(),
        "Cargo.lock",
        "demo-pkg",
        Some("1.1.0"),
        Some("1.2.0"),
    ));

    let mut oversized = String::with_capacity(16 * 1024 * 1024 + 128);
    oversized.push_str(normal_entry);
    oversized.push_str(&"#".repeat(16 * 1024 * 1024 + 1));
    std::fs::write(dir.path().join("Cargo.lock"), oversized).unwrap();
    assert!(
        !github::is_cargo_lock_alert_remediated(
            dir.path(),
            "Cargo.lock",
            "demo-pkg",
            Some("1.1.0"),
            Some("1.2.0"),
        ),
        "oversized Cargo.lock must fail closed instead of allocating unbounded memory"
    );
}

#[test]
fn init_repository_writes_gitignore_atomically_with_no_tmp() {
    // 1. Fresh repo creates .gitignore atomically with no stray .tmp files.
    let fresh = tempfile::tempdir().unwrap();
    let msg = init_repository(fresh.path()).expect("init fresh repo");
    assert!(msg.contains("Initialized Git repository"), "{msg}");
    let gitignore = std::fs::read_to_string(fresh.path().join(".gitignore")).unwrap();
    assert!(gitignore.contains(".hadron/trees/"));
    assert!(gitignore.contains(".hadron/gluon.lock"));
    let fresh_tmps: Vec<_> = std::fs::read_dir(fresh.path())
        .unwrap()
        .filter_map(Result::ok)
        .filter(|e| e.file_name().to_string_lossy().ends_with(".tmp"))
        .collect();
    assert!(fresh_tmps.is_empty(), "fresh init must leave no stray .tmp files");

    // 2. Existing .gitignore missing hadron entries appends atomically with no stray .tmp files.
    let existing = tempfile::tempdir().unwrap();
    std::fs::write(existing.path().join(".gitignore"), "target/").unwrap();
    init_repository(existing.path()).expect("init repo with existing .gitignore");
    let updated = std::fs::read_to_string(existing.path().join(".gitignore")).unwrap();
    assert!(updated.starts_with("target/\n"));
    assert!(updated.contains(".hadron/trees/"));
    assert!(updated.contains(".hadron/gluon.lock"));
    let existing_tmps: Vec<_> = std::fs::read_dir(existing.path())
        .unwrap()
        .filter_map(Result::ok)
        .filter(|e| e.file_name().to_string_lossy().ends_with(".tmp"))
        .collect();
    assert!(existing_tmps.is_empty(), "gitignore append must leave no stray .tmp files");
}

#[test]
fn parse_git_statuses_skips_malformed_multibyte_lines_without_panicking() {
    let porcelain = concat!(
        " M src/lib.rs\n",
        "A  café.rs\n",
        "D  gone.rs\n",
        "R  old.rs -> renamed_é.rs\n",
        "?? \"quoted path.rs\"\n",
        "🎉foo\n",
        "Mébar\n",
        "éé\n",
    );
    let map = parse_git_statuses(porcelain);
    assert_eq!(map.get("src/lib.rs"), Some(&GitStatus::Modified));
    assert_eq!(map.get("café.rs"), Some(&GitStatus::Added));
    assert_eq!(map.get("gone.rs"), Some(&GitStatus::Deleted));
    assert_eq!(map.get("renamed_é.rs"), Some(&GitStatus::Modified));
    assert_eq!(map.get("quoted path.rs"), Some(&GitStatus::Added));
    assert_eq!(map.len(), 5);
}
