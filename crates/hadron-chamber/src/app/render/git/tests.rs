    use super::{
        apply_diff_expand_collapse, compact_relative_date, compute_hunk_line_numbers,
        lane_color_rgb, parse_hunk_start_lines, Chamber, LANE_COLORS, LANE_COLORS_LIGHT,
    };
    use crate::vcs::{RefDecoration, RefKind, WorktreeFileCollision, WorktreeInfo};

    fn worktree(branch: Option<&str>) -> WorktreeInfo {
        WorktreeInfo {
            path: "/tmp/wt".into(),
            head: "abc1234".into(),
            branch: branch.map(str::to_string),
            colliding_files: Vec::new(),
        }
    }

    #[test]
    fn worktree_collision_badge_and_banner_format_correctly() {
        assert_eq!(Chamber::format_worktree_collision_badge(&[]), None);
        let one = WorktreeFileCollision {
            path: "crates/hadron-chamber/src/vcs.rs".into(),
            peer_worktrees: vec!["acp-agy".into()],
        };
        assert_eq!(
            Chamber::format_worktree_collision_badge(std::slice::from_ref(&one)),
            Some("1 file overlap".to_string())
        );
        assert_eq!(
            Chamber::format_worktree_collision_detail(&one),
            "crates/hadron-chamber/src/vcs.rs (with acp-agy)"
        );

        let two = WorktreeFileCollision {
            path: "crates/hadron-chamber/src/app/render/git.rs".into(),
            peer_worktrees: vec!["acp-agy".into(), "main".into()],
        };
        assert_eq!(
            Chamber::format_worktree_collision_badge(&[one.clone(), two.clone()]),
            Some("2 file overlaps".to_string())
        );

        assert_eq!(
            Chamber::format_worktree_collision_banner(&[worktree(Some("main"))]),
            None
        );
        let mut wt1 = worktree(Some("quark/cli-agy/01A"));
        wt1.colliding_files = vec![one.clone(), two];
        let mut wt2 = worktree(Some("quark/acp-agy/01B"));
        wt2.colliding_files = vec![one];
        let (summary, paths) =
            Chamber::format_worktree_collision_banner(&[wt1, wt2]).expect("banner expected");
        assert_eq!(
            summary,
            "Collision radar: 2 files touched across 2 worktrees"
        );
        assert_eq!(
            paths,
            vec![
                "crates/hadron-chamber/src/app/render/git.rs".to_string(),
                "crates/hadron-chamber/src/vcs.rs".to_string(),
            ]
        );
    }

    /// Worktree rows used to be inert while branch rows were clickable — the same
    /// list shape with a different affordance. They select their branch now, which
    /// makes "is this row clickable" a real decision: a **detached** worktree has no
    /// branch to select, so it must stay non-interactive rather than become a row
    /// that looks live and does nothing.
    #[test]
    fn a_detached_worktree_row_is_not_clickable() {
        assert_eq!(
            Chamber::worktree_selects_branch(&worktree(Some("main"))),
            Some("main".to_string())
        );
        assert_eq!(Chamber::worktree_selects_branch(&worktree(None)), None);
    }

    fn deco(name: &str, kind: RefKind) -> RefDecoration {
        RefDecoration { name: name.into(), kind }
    }

    /// Two branches of the same seat elide to the same label; the pill row must not
    /// render that label twice (`acp-claude-2  acp-claude-2` in the Graph tab).
    #[test]
    fn distinct_refs_collapses_same_seat_branches() {
        let decos = vec![
            deco("quark/acp-claude-2/01KY8GB52K8CY8YGE8N2TYPNBD", RefKind::LocalBranch),
            deco("quark/acp-claude-2/01KY8GPXR6JG18VZCQWRNPTN62", RefKind::LocalBranch),
        ];
        let out = Chamber::distinct_refs(&decos);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].name, "quark/acp-claude-2/01KY8GB52K8CY8YGE8N2TYPNBD");
    }

    /// Distinct refs survive: HEAD, another seat, and a tag are three different pills.
    #[test]
    fn distinct_refs_keeps_different_labels() {
        let decos = vec![
            deco("main", RefKind::Head),
            deco("quark/cli-agy/01KY8CCE0YZV5X8NXMYNNNJMHF", RefKind::LocalBranch),
            deco("v1.0.0", RefKind::Tag),
        ];
        assert_eq!(Chamber::distinct_refs(&decos).len(), 3);
    }

    #[test]
    fn elide_ref_name_preserves_remote_branches() {
        assert_eq!(Chamber::elide_ref_name("origin/main"), "origin/main");
        assert_eq!(Chamber::elide_ref_name("origin/HEAD"), "origin/HEAD");
        assert_eq!(
            Chamber::elide_ref_name("quark/cli-agy/01KY8CCE0YZV5X8NXMYNNNJMHF"),
            "cli-agy"
        );
    }

    #[test]
    fn ref_badge_builds_for_all_ref_kinds() {
        let decos = vec![
            deco("main", RefKind::Head),
            deco("quark/cli-agy/01KY8CCE0YZV5X8NXMYNNNJMHF", RefKind::LocalBranch),
            deco("origin/main", RefKind::RemoteBranch),
            deco("v1.0.0", RefKind::Tag),
        ];
        for d in &decos {
            let _el_short = Chamber::ref_badge(d, false);
            let _el_full = Chamber::ref_badge(d, true);
        }
    }

    fn authored(author: &str, subject: &str) -> crate::vcs::GraphRow {
        crate::vcs::GraphRow {
            hash: Some("aaa1111".into()),
            author: Some(author.into()),
            subject: subject.into(),
            ..Default::default()
        }
    }

    /// The daemon's pre-turn snapshots are hidden by default — they are ~60% of this
    /// repo's history and nothing a human came to the graph to read.
    #[test]
    fn a_hadron_before_commit_is_a_swarm_snapshot() {
        assert!(Chamber::is_swarm_snapshot(&authored("hadron", "before acp-claude")));
    }

    /// Both halves of the rule matter: a human's commit that happens to start with
    /// "before", and a `hadron`-authored commit that is real work, must both survive.
    #[test]
    fn only_hadron_authored_before_commits_are_snapshots() {
        assert!(!Chamber::is_swarm_snapshot(&authored("Alice", "before we ship, fix this")));
        assert!(!Chamber::is_swarm_snapshot(&authored("hadron", "feat(chamber): real work")));
        assert!(!Chamber::is_swarm_snapshot(&crate::vcs::GraphRow::default()));
    }

    fn connector(lanes: Vec<crate::vcs::LaneSeg>) -> crate::vcs::GraphRow {
        crate::vcs::GraphRow { lanes, ..Default::default() }
    }

    fn commit(hash: &str) -> crate::vcs::GraphRow {
        crate::vcs::GraphRow { hash: Some(hash.into()), ..Default::default() }
    }

    /// A run of orphaned connector rows (left behind when snapshot commits are hidden)
    /// collapses to one strip, so a merge draws one curve instead of a ladder of them.
    #[test]
    fn collapse_connectors_folds_a_run_into_one_strip() {
        let seg = crate::vcs::LaneSeg { from_col: 1, to_col: 0 };
        let trunk = crate::vcs::LaneSeg { from_col: 0, to_col: 0 };
        let rows = vec![
            commit("aaa1111"),
            connector(vec![trunk.clone(), seg.clone()]),
            connector(vec![trunk.clone(), seg.clone()]),
            connector(vec![trunk.clone()]),
            commit("bbb2222"),
        ];
        let out = Chamber::collapse_connectors(rows);
        assert_eq!(out.len(), 3, "one strip between the two commits");
        assert_eq!(out[1].lanes, vec![trunk, seg]);
    }

    /// Commit rows are never merged, and a trailing run still renders.
    #[test]
    fn collapse_connectors_keeps_commits_and_a_trailing_run() {
        let trunk = crate::vcs::LaneSeg { from_col: 0, to_col: 0 };
        let rows = vec![
            commit("aaa1111"),
            commit("bbb2222"),
            connector(vec![trunk.clone()]),
            connector(vec![trunk.clone()]),
        ];
        let out = Chamber::collapse_connectors(rows);
        assert_eq!(out.len(), 3);
        assert!(out[2].hash.is_none());
    }

    #[test]
    fn lane_color_index_uses_subbranch_color_for_diagonal_connectors() {
        use crate::vcs::LaneSeg;
        // Main trunk (col 0) -> green (0)
        assert_eq!(Chamber::lane_color_index(&LaneSeg { from_col: 0, to_col: 0 }), 0);
        // Branch 1 trunk (col 1) -> blue (1)
        assert_eq!(Chamber::lane_color_index(&LaneSeg { from_col: 1, to_col: 1 }), 1);
        // Merge connector (main col 0 -> branch col 1) -> blue (1)
        assert_eq!(Chamber::lane_color_index(&LaneSeg { from_col: 0, to_col: 1 }), 1);
        // Creation connector (branch col 1 -> main col 0) -> blue (1)
        assert_eq!(Chamber::lane_color_index(&LaneSeg { from_col: 1, to_col: 0 }), 1);
    }

    #[test]
    fn render_rail_continuation_canvas_constructs_element() {
        use crate::vcs::LaneSeg;
        let row = crate::vcs::GraphRow {
            lanes: vec![
                LaneSeg { from_col: 0, to_col: 0 },
                LaneSeg { from_col: 1, to_col: 1 },
            ],
            ..Default::default()
        };
        // Verify continuation canvas helper constructs without panicking for multiple lanes
        let _elem = Chamber::render_rail_continuation_canvas(
            &row,
            crate::vcs::GraphGutter::Rails { lanes: 2 },
        );
        let _dot = Chamber::render_rail_continuation_canvas(&row, crate::vcs::GraphGutter::DotOnly);
    }

    #[test]
    fn render_rail_canvas_constructs_element() {
        use crate::vcs::LaneSeg;
        let row = crate::vcs::GraphRow {
            lanes: vec![
                LaneSeg { from_col: 0, to_col: 0 },
                LaneSeg { from_col: 1, to_col: 1 },
            ],
            node_col: Some(0),
            ..Default::default()
        };
        let _elem = Chamber::render_rail_canvas(&row, crate::vcs::GraphGutter::Rails { lanes: 2 }, 24.0);
        let _dot = Chamber::render_rail_canvas(&row, crate::vcs::GraphGutter::DotOnly, 24.0);
    }

    #[test]
    fn compact_relative_date_shortens_git_relative_dates() {
        assert_eq!(compact_relative_date("45 seconds ago"), "45s");
        assert_eq!(compact_relative_date("1 minute ago"), "1m");
        assert_eq!(compact_relative_date("2 hours ago"), "2h");
        assert_eq!(compact_relative_date("3 days ago"), "3d");
        assert_eq!(compact_relative_date("5 weeks ago"), "5w");
        assert_eq!(compact_relative_date("11 months ago"), "11mo");
        assert_eq!(compact_relative_date("1 year, 2 months ago"), "1y");
        assert_eq!(compact_relative_date("  4 years ago "), "4y");
        // Unrecognised shapes pass through (trimmed) rather than being mangled.
        assert_eq!(compact_relative_date("in the future"), "in the future");
        assert_eq!(compact_relative_date("2h ago"), "2h ago");
        assert_eq!(compact_relative_date(""), "");
    }

    #[test]
    fn rebuild_graph_rows_pairs_every_row_with_a_gutter_and_dots_search_results() {
        // `layout_graph_rows` is the pure core; this pins how `build_graph_rows` output
        // feeds it — search results go dot-only, unfiltered rows keep rails.
        let raw_graph = "\
* 1111111|1111111111111111||Alice|1h ago|HEAD -> main|feat(ui): graph search
| * 2222222|2222222222222222|1111111|Bob|2h ago||fix: side lane
|/
* 3333333|3333333333333333||Bob|3h ago|tag: v1.0|fix(gate): race guard
";
        let unfiltered = Chamber::build_graph_rows(raw_graph, false, "");
        let laid = crate::vcs::layout_graph_rows(unfiltered, false);
        assert!(laid.iter().all(|d| d.gutter() == crate::vcs::GraphGutter::Rails { lanes: 2 }));

        let searched = Chamber::build_graph_rows(raw_graph, false, "bob");
        let laid = crate::vcs::layout_graph_rows(searched, true);
        assert_eq!(laid.len(), 2);
        assert!(laid.iter().all(|d| d.gutter() == crate::vcs::GraphGutter::DotOnly));
    }

    #[test]
    fn select_commit_populates_message_and_diff() {
        let root = crate::vcs::repo_root_of(std::path::Path::new("."));
        let msg = crate::vcs::commit_message(root, "HEAD");
        let diff = crate::vcs::commit_diff(root, "HEAD");
        assert!(msg.is_some());
        assert!(!msg.unwrap().is_empty());
        assert!(diff.is_some());
    }

    #[test]
    fn status_and_diff_colors_use_theme_tokens_not_danger() {
        let _guard = crate::theme::lock_obsidian_theme();
        let merged = Chamber::branch_status_color(Some(true));
        let unmerged = Chamber::branch_status_color(Some(false));
        let detached = Chamber::branch_status_color(None);
        let (added, deleted) = Chamber::diff_stat_colors();

        assert_eq!(merged, crate::theme::success());
        assert_eq!(unmerged, crate::theme::error());
        assert_eq!(detached, crate::theme::text_muted());
        assert_eq!(added, crate::theme::success());
        assert_eq!(deleted, crate::theme::error());
        assert_ne!(unmerged, crate::theme::danger());
        assert_ne!(deleted, crate::theme::danger());
    }

    #[test]
    fn branch_diff_sequence_guard_rejects_stale_or_closed_selections() {
        use crate::app::reload::should_apply_branch_diff_update;
        // Matching sequence + active selected branch + not loading -> apply
        assert!(should_apply_branch_diff_update(5, 5, true, false));
        // Stale sequence (user clicked another branch and its load finished) -> reject
        assert!(!should_apply_branch_diff_update(4, 5, true, false));
        // User closed branch panel while scan was in flight -> reject
        assert!(!should_apply_branch_diff_update(5, 5, false, false));
        // Another branch diff is currently loading -> reject
        assert!(!should_apply_branch_diff_update(5, 5, true, true));
    }

    #[test]
    fn parse_hunk_start_lines_handles_standard_omitted_counts_and_malformed() {
        assert_eq!(parse_hunk_start_lines("@@ -10,5 +12,7 @@ fn foo() {"), Some((10, 12)));
        assert_eq!(parse_hunk_start_lines("@@ -1 +1,2 @@"), Some((1, 1)));
        assert_eq!(parse_hunk_start_lines("@@ -0,0 +1,4 @@"), Some((0, 1)));
        assert_eq!(parse_hunk_start_lines("@@ -3,2 +0,0 @@"), Some((3, 0)));
        assert_eq!(
            parse_hunk_start_lines("  @@ -42 +99 @@ // @@ trailing markers"),
            Some((42, 99))
        );

        assert_eq!(parse_hunk_start_lines(""), None);
        assert_eq!(parse_hunk_start_lines("not a header"), None);
        assert_eq!(parse_hunk_start_lines("@@ -1,2 +3,4"), None);
        assert_eq!(parse_hunk_start_lines("@@ -abc,2 +3,4 @@"), None);
        assert_eq!(parse_hunk_start_lines("@@ -1,2 +3,xyz @@"), None);
        assert_eq!(parse_hunk_start_lines("@@ +1,2 -3,4 @@"), None);
        assert_eq!(parse_hunk_start_lines("@@ -1,2 +3,4 extra @@"), None);
    }

    #[test]
    fn compute_hunk_line_numbers_progresses_across_context_add_remove_no_newline_and_malformed() {
        use crate::vcs::DiffLine;

        let lines = vec![
            DiffLine::Context("fn demo() {".into()),
            DiffLine::Removed("    let old = 1;".into()),
            DiffLine::Added("    let new = 2;".into()),
            DiffLine::Added("    let extra = 3;".into()),
            DiffLine::Context("}".into()),
        ];
        let nums = compute_hunk_line_numbers("@@ -10,3 +20,4 @@", &lines);
        assert_eq!(
            nums,
            vec![
                (Some(10), Some(20)),
                (Some(11), None),
                (None, Some(21)),
                (None, Some(22)),
                (Some(12), Some(23)),
            ]
        );

        // No-newline marker in raw unified diffs must not shift subsequent line numbers.
        let raw_with_no_newline = "\
diff --git a/a.rs b/a.rs
index 111..222 100644
--- a/a.rs
+++ b/a.rs
@@ -1,2 +1,3 @@
 fn a() {}
-fn b() {}
\\ No newline at end of file
+fn b2() {}
+fn c() {}
\\ No newline at end of file
";
        let parsed = crate::vcs::parse_diff(raw_with_no_newline);
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0].hunks.len(), 1);
        let parsed_nums = compute_hunk_line_numbers(
            &parsed[0].hunks[0].header,
            &parsed[0].hunks[0].lines,
        );
        assert_eq!(
            parsed_nums,
            vec![
                (Some(1), Some(1)),
                (Some(2), None),
                (None, Some(2)),
                (None, Some(3)),
            ]
        );

        // Malformed header yields `(None, None)` for every row without panicking.
        assert_eq!(
            compute_hunk_line_numbers("@@ invalid @@", &lines),
            vec![(None, None); lines.len()]
        );
    }

    #[test]
    fn diff_expand_collapse_helper_sets_and_clears_all_indices() {
        let mut open = std::collections::HashSet::new();
        apply_diff_expand_collapse(&mut open, 4, true);
        assert_eq!(open.len(), 4);
        assert!((0..4).all(|i| open.contains(&i)));

        apply_diff_expand_collapse(&mut open, 4, false);
        assert!(open.is_empty());
    }

    #[test]
    fn lane_color_rgb_selects_dark_and_light_palettes_and_wraps_indices() {
        for idx in 0..12 {
            assert_eq!(lane_color_rgb(idx, true), LANE_COLORS[idx % LANE_COLORS.len()]);
            assert_eq!(
                lane_color_rgb(idx, false),
                LANE_COLORS_LIGHT[idx % LANE_COLORS_LIGHT.len()]
            );
            assert_ne!(lane_color_rgb(idx, true), lane_color_rgb(idx, false));
        }
    }

    #[test]
    fn filter_branch_list_filters_unmerged_and_query_and_git_context_menu_payloads() {
        let branches = vec![
            crate::vcs::BranchInfo {
                name: "main".into(),
                head: "1111111".into(),
                is_current: true,
                merged: true,
            },
            crate::vcs::BranchInfo {
                name: "feat/ui".into(),
                head: "2222222".into(),
                is_current: false,
                merged: false,
            },
            crate::vcs::BranchInfo {
                name: "quark/Acp-Agy/01ABC".into(),
                head: "3333333".into(),
                is_current: false,
                merged: false,
            },
            crate::vcs::BranchInfo {
                name: "quark/cli-agy/01XYZ".into(),
                head: "4444444".into(),
                is_current: false,
                merged: true,
            },
        ];
        assert_eq!(Chamber::filter_branch_list(&branches, false, "").len(), 4);
        assert_eq!(Chamber::filter_branch_list(&branches, false, "   ").len(), 4);
        let unmerged = Chamber::filter_branch_list(&branches, true, "");
        assert_eq!(unmerged.len(), 2);
        assert_eq!(unmerged[0].name, "feat/ui");
        assert_eq!(unmerged[1].name, "quark/Acp-Agy/01ABC");

        // Case-insensitive trimmed search combined with unmerged toggle
        let agy_all = Chamber::filter_branch_list(&branches, false, "  AGY ");
        assert_eq!(agy_all.len(), 2);
        let agy_unmerged = Chamber::filter_branch_list(&branches, true, "  AGY ");
        assert_eq!(agy_unmerged.len(), 1);
        assert_eq!(agy_unmerged[0].name, "quark/Acp-Agy/01ABC");

        // Branch context actions: current local cannot checkout; non-current local can; remote cannot.
        let main_actions = Chamber::branch_context_actions(&branches[0], false);
        assert_eq!(main_actions.copy_name, "main");
        assert_eq!(main_actions.compare_target, "main");
        assert_eq!(main_actions.checkout_target, None);

        let feat_actions = Chamber::branch_context_actions(&branches[1], false);
        assert_eq!(feat_actions.copy_name, "feat/ui");
        assert_eq!(feat_actions.compare_target, "feat/ui");
        assert_eq!(feat_actions.checkout_target.as_deref(), Some("feat/ui"));

        let remote_branch = crate::vcs::BranchInfo {
            name: "origin/feat/ui".into(),
            head: "2222222".into(),
            is_current: false,
            merged: false,
        };
        let remote_actions = Chamber::branch_context_actions(&remote_branch, true);
        assert_eq!(remote_actions.copy_name, "origin/feat/ui");
        assert_eq!(remote_actions.checkout_target, None);

        // Worktree context payloads (path, branch, open_folder_path)
        let wt_full = crate::vcs::WorktreeInfo {
            path: " /repo/.hadron/trees/acp-agy ".into(),
            head: "abc1234".into(),
            branch: Some(" quark/acp-agy/01ABC ".into()),
            colliding_files: Vec::new(),
        };
        let payloads_full = Chamber::worktree_context_payloads(&wt_full);
        assert_eq!(
            payloads_full.path.as_deref(),
            Some("/repo/.hadron/trees/acp-agy")
        );
        assert_eq!(
            payloads_full.branch.as_deref(),
            Some("quark/acp-agy/01ABC")
        );
        assert_eq!(
            payloads_full.open_folder_path.as_deref(),
            Some("/repo/.hadron/trees/acp-agy")
        );

        let wt_detached = crate::vcs::WorktreeInfo {
            path: "/repo/.hadron/trees/detached".into(),
            head: "def5678".into(),
            branch: None,
            colliding_files: Vec::new(),
        };
        let payloads_detached = Chamber::worktree_context_payloads(&wt_detached);
        assert_eq!(
            payloads_detached.path.as_deref(),
            Some("/repo/.hadron/trees/detached")
        );
        assert_eq!(payloads_detached.branch, None);

        let wt_empty = crate::vcs::WorktreeInfo {
            path: String::new(),
            head: "0000000".into(),
            branch: None,
            colliding_files: Vec::new(),
        };
        let payloads_empty = Chamber::worktree_context_payloads(&wt_empty);
        assert_eq!(payloads_empty.path, None);
        assert_eq!(payloads_empty.branch, None);
        assert_eq!(payloads_empty.open_folder_path, None);

        // Commit context menu payload formatter
        let commit = crate::vcs::GraphRow {
            rail: "* ".into(),
            hash: Some("abc12345".into()),
            full_hash: Some("abc1234567890fedcba".into()),
            subject: "  feat(git): context menus  ".into(),
            ..Default::default()
        };
        let commit_p = Chamber::commit_context_payloads(&commit).expect("commit row has payloads");
        assert_eq!(commit_p.full_hash, "abc1234567890fedcba");
        assert_eq!(commit_p.short_hash, "abc1234");
        assert_eq!(commit_p.subject, "feat(git): context menus");
        assert_eq!(commit_p.summary, "abc1234 feat(git): context menus");

        let connector = crate::vcs::GraphRow {
            rail: "|/".into(),
            ..Default::default()
        };
        assert!(Chamber::commit_context_payloads(&connector).is_none());

        assert_eq!(Chamber::changes_header_summary(None), "Working tree · Scanning…");
        assert_eq!(Chamber::changes_header_summary(Some(&[])), "0 changed files");
        let one = crate::vcs::FileDiff {
            path: "src/lib.rs".into(),
            added: 1,
            removed: 0,
            hunks: Vec::new(),
        };
        assert_eq!(
            Chamber::changes_header_summary(Some(std::slice::from_ref(&one))),
            "1 changed file"
        );
    }

    #[test]
    fn graph_row_matches_query_and_build_graph_rows_drops_connectors() {
        use crate::vcs::{GraphRow, LaneSeg, RefDecoration, RefKind};

        let commit = GraphRow {
            rail: "* ".into(),
            hash: Some("abc1234".into()),
            full_hash: Some("abc1234567890fedcba".into()),
            parents: vec!["0000001".into()],
            author: Some("Alice Dev".into()),
            relative_date: Some("2h ago".into()),
            subject: "feat(chamber): add graph search".into(),
            decorations: vec![RefDecoration {
                name: "quark/acp-agy/01TEST".into(),
                kind: RefKind::LocalBranch,
            }],
            lanes: vec![LaneSeg { from_col: 0, to_col: 0 }],
            node_col: Some(0),
        };
        let connector = GraphRow {
            rail: "|/".into(),
            lanes: vec![LaneSeg { from_col: 1, to_col: 0 }],
            ..Default::default()
        };

        assert!(Chamber::graph_row_matches_query(&commit, ""));
        assert!(Chamber::graph_row_matches_query(&commit, "  ABC1234  "));
        assert!(Chamber::graph_row_matches_query(&commit, "890fed"));
        assert!(Chamber::graph_row_matches_query(&commit, "Graph Search"));
        assert!(Chamber::graph_row_matches_query(&commit, "alice"));
        assert!(Chamber::graph_row_matches_query(&commit, "acp-agy"));
        assert!(!Chamber::graph_row_matches_query(&commit, "nonexistent"));

        // Connector rows never match queries.
        assert!(!Chamber::graph_row_matches_query(&connector, ""));
        assert!(!Chamber::graph_row_matches_query(&connector, "feat"));

        let raw_graph = "\
* 1111111|1111111111111111||Alice|1h ago|HEAD -> main|feat(ui): graph search
| * 2222222|2222222222222222|1111111|hadron|2h ago||before acp-agy
|/
* 3333333|3333333333333333||Bob|3h ago|tag: v1.0|fix(gate): race guard
";
        // Unfiltered without snapshots keeps commits + collapses connector row.
        let unfiltered = Chamber::build_graph_rows(raw_graph, false, "");
        assert_eq!(unfiltered.len(), 3);
        assert!(unfiltered.iter().any(|r| r.hash.is_none()));

        // Active query drops connector-only rows and respects snapshot toggle.
        let filtered_bob = Chamber::build_graph_rows(raw_graph, false, "  BOB ");
        assert_eq!(filtered_bob.len(), 1);
        assert_eq!(filtered_bob[0].hash.as_deref(), Some("3333333"));
        assert!(filtered_bob.iter().all(|r| r.hash.is_some()));

        let filtered_tag = Chamber::build_graph_rows(raw_graph, false, "v1.0");
        assert_eq!(filtered_tag.len(), 1);
        assert_eq!(filtered_tag[0].hash.as_deref(), Some("3333333"));

        let snapshot_hidden = Chamber::build_graph_rows(raw_graph, false, "before acp");
        assert!(snapshot_hidden.is_empty());

        let snapshot_shown = Chamber::build_graph_rows(raw_graph, true, "before acp");
        assert_eq!(snapshot_shown.len(), 1);
        assert_eq!(snapshot_shown[0].hash.as_deref(), Some("2222222"));
    }

    #[test]
    fn format_file_diff_patch_produces_parseable_unified_diff() {
        use crate::vcs::{DiffLine, FileDiff, Hunk};

        let file = FileDiff {
            path: "crates/hadron-chamber/src/app/render/git.rs".into(),
            added: 2,
            removed: 1,
            hunks: vec![Hunk {
                header: "@@ -10,3 +10,4 @@ fn demo()".into(),
                lines: vec![
                    DiffLine::Context("let a = 1;".into()),
                    DiffLine::Removed("let b = 2;".into()),
                    DiffLine::Added("let b = 3;".into()),
                    DiffLine::Added("let c = 4;".into()),
                ],
            }],
        };

        let patch = Chamber::format_file_diff_patch(&file);
        assert!(patch.starts_with("diff --git a/crates/hadron-chamber/src/app/render/git.rs b/crates/hadron-chamber/src/app/render/git.rs\n"));
        assert!(patch.contains("--- a/crates/hadron-chamber/src/app/render/git.rs\n"));
        assert!(patch.contains("+++ b/crates/hadron-chamber/src/app/render/git.rs\n"));
        assert!(patch.contains("@@ -10,3 +10,4 @@ fn demo()\n"));
        assert!(patch.contains(" let a = 1;\n-let b = 2;\n+let b = 3;\n+let c = 4;\n"));

        // Round-trips cleanly through `vcs::parse_diff`.
        let reparsed = crate::vcs::parse_diff(&patch);
        assert_eq!(reparsed, vec![file]);

        // Blank path falls back safely without panicking.
        let empty_path = FileDiff {
            path: "   ".into(),
            added: 0,
            removed: 0,
            hunks: Vec::new(),
        };
        assert!(Chamber::format_file_diff_patch(&empty_path).contains("diff --git a/unknown b/unknown"));
    }

    #[test]
    fn filter_diff_indices_preserves_original_indices() {
        use crate::vcs::FileDiff;

        let diffs = vec![
            FileDiff {
                path: "crates/hadron-chamber/src/app/mod.rs".into(),
                added: 5,
                removed: 1,
                hunks: Vec::new(),
            },
            FileDiff {
                path: "crates/hadron-gluon/src/engine/run.rs".into(),
                added: 2,
                removed: 0,
                hunks: Vec::new(),
            },
            FileDiff {
                path: "crates/hadron-chamber/src/app/render/git.rs".into(),
                added: 10,
                removed: 3,
                hunks: Vec::new(),
            },
        ];

        assert_eq!(Chamber::filter_diff_indices(&diffs, ""), vec![0, 1, 2]);
        assert_eq!(Chamber::filter_diff_indices(&diffs, "   "), vec![0, 1, 2]);
        assert_eq!(Chamber::filter_diff_indices(&diffs, "CHAMBER"), vec![0, 2]);
        assert_eq!(Chamber::filter_diff_indices(&diffs, "git.rs"), vec![2]);
        assert_eq!(Chamber::filter_diff_indices(&diffs, "engine"), vec![1]);
        assert!(Chamber::filter_diff_indices(&diffs, "nonexistent").is_empty());
    }

    #[gpui::test]
    fn native_diff_state_renders_unified_and_split_modes_and_handles_fallback(
        cx: &mut gpui::TestAppContext,
    ) {
        use gpui::{div, prelude::*, px, Render};
        use gpui_component::diff::{Diff, DiffHoverHighlight, DiffInlineUnit, DiffMode, DiffState};
        use gpui_component::Root;

        let _guard = crate::theme::lock_obsidian_theme();
        cx.update(gpui_component::init);

        let file = crate::vcs::FileDiff {
            path: "crates/hadron-chamber/src/app/render/git.rs".into(),
            added: 2,
            removed: 1,
            hunks: vec![crate::vcs::Hunk {
                header: "@@ -10,3 +10,4 @@ fn demo()".into(),
                lines: vec![
                    crate::vcs::DiffLine::Context("let alpha = 1;".into()),
                    crate::vcs::DiffLine::Removed("let beta = old_value();".into()),
                    crate::vcs::DiffLine::Added("let beta = new_value();".into()),
                    crate::vcs::DiffLine::Added("let gamma = 42;".into()),
                ],
            }],
        };

        let parsed = super::parse_file_diff_for_native_viewer(&file)
            .expect("valid unified FileDiff should parse for native Diff");
        assert_eq!(parsed.len(), 1);

        struct DiffModeHarness {
            state: gpui::Entity<DiffState>,
            viewport_h: f32,
        }

        impl Render for DiffModeHarness {
            fn render(
                &mut self,
                _window: &mut gpui::Window,
                _cx: &mut gpui::Context<Self>,
            ) -> impl IntoElement {
                div()
                    .w(px(520.0))
                    .h(px(self.viewport_h))
                    .debug_selector(|| "native-diff-viewport".into())
                    .child(
                        Diff::new(&self.state)
                            .sticky_header(true)
                            .hover_highlight(DiffHoverHighlight::Both)
                            .syntax_highlight(true)
                            .line_number(true)
                            .change_background(true)
                            .bg(crate::theme::bg_surface()),
                    )
            }
        }

        let diff_state = cx.new(|cx| {
            DiffState::new(parsed, cx)
                .with_mode(DiffMode::Unified)
                .with_inline_unit(Some(DiffInlineUnit::Word))
        });
        let viewport_h = super::diff_viewport_height_px(&file);
        let state_for_view = diff_state.clone();
        let (_, vcx) = cx.add_window_view(move |window, app| {
            let prefs = crate::config::ChamberPrefs::default();
            Chamber::apply_theme_and_typography(app, &prefs);
            let view = app.new(|_| DiffModeHarness {
                state: state_for_view,
                viewport_h,
            });
            Root::new(view, window, app)
        });
        vcx.run_until_parked();
        vcx.update(|window, app| {
            let _ = window.draw(app);
        });
        vcx.run_until_parked();

        diff_state.read_with(vcx, |state, _| {
            assert_eq!(state.mode(), DiffMode::Unified);
            assert_eq!(state.inline_unit(), Some(DiffInlineUnit::Word));
        });
        let bounds = vcx
            .debug_bounds("native-diff-viewport")
            .expect("native diff viewport bounds");
        assert!(
            f32::from(bounds.size.height) <= 420.0 && f32::from(bounds.size.height) >= 140.0,
            "viewport height must stay bounded: {:?}",
            bounds.size.height
        );

        diff_state.update(vcx, |state, cx| state.set_mode(DiffMode::Split, cx));
        vcx.run_until_parked();
        vcx.update(|window, app| {
            let _ = window.draw(app);
        });
        vcx.run_until_parked();
        diff_state.read_with(vcx, |state, _| {
            assert_eq!(state.mode(), DiffMode::Split);
        });

        // Graceful fallback for binary/metadata-only (empty hunks) and unparseable hunks.
        let binary_or_empty = crate::vcs::FileDiff {
            path: "assets/logo.png".into(),
            added: 0,
            removed: 0,
            hunks: Vec::new(),
        };
        assert!(super::parse_file_diff_for_native_viewer(&binary_or_empty).is_err());

        let malformed = crate::vcs::FileDiff {
            path: "src/broken.rs".into(),
            added: 1,
            removed: 0,
            hunks: vec![crate::vcs::Hunk {
                header: "@@ invalid @@".into(),
                lines: vec![crate::vcs::DiffLine::Added("let x = 1;".into())],
            }],
        };
        assert!(super::parse_file_diff_for_native_viewer(&malformed).is_err());
        cx.update(|app| {
            let _ = Chamber::render_fallback_file_diff(&binary_or_empty, "Binary file", app);
            let _ = Chamber::render_fallback_file_diff(&malformed, "Malformed hunk", app);
        });
    }

    #[gpui::test]
    fn git_changes_mounts_diff_filter_input_at_most_once(cx: &mut gpui::TestAppContext) {
        use gpui::{div, prelude::*, px, Render};
        use gpui_component::input::{Input, InputState};
        use gpui_component::{Root, Sizable};

        let _guard = crate::theme::lock_obsidian_theme();
        cx.update(gpui_component::init);

        // Pure guard truth table across commit + working diff combinations.
        assert!(!super::should_mount_working_diff_filter(true, 2, 2));
        assert!(!super::should_mount_working_diff_filter(true, 5, 3));
        assert!(super::should_mount_working_diff_filter(true, 1, 2));
        assert!(super::should_mount_working_diff_filter(false, 3, 2));
        assert!(!super::should_mount_working_diff_filter(true, 2, 1));
        assert!(!super::should_mount_working_diff_filter(false, 0, 1));

        struct SingleFilterHarness {
            filter_input: gpui::Entity<InputState>,
            commit_files: usize,
            working_files: usize,
        }

        impl Render for SingleFilterHarness {
            fn render(
                &mut self,
                _window: &mut gpui::Window,
                _cx: &mut gpui::Context<Self>,
            ) -> impl IntoElement {
                let commit_shows_filter = self.commit_files > 1;
                let working_shows_filter = super::should_mount_working_diff_filter(
                    true,
                    self.commit_files,
                    self.working_files,
                );
                gpui_component::v_flex()
                    .w(px(460.0))
                    .gap_2()
                    .when(commit_shows_filter, |col| {
                        col.child(
                            div()
                                .debug_selector(|| "commit-filter-slot".into())
                                .child(Input::new(&self.filter_input).xsmall().w_full()),
                        )
                    })
                    .when(working_shows_filter, |col| {
                        col.child(
                            div()
                                .debug_selector(|| "working-filter-slot".into())
                                .child(Input::new(&self.filter_input).xsmall().w_full()),
                        )
                    })
            }
        }

        let (_, vcx) = cx.add_window_view(|window, app| {
            let filter_input = app.new(|cx| InputState::new(window, cx).placeholder("Filter files…"));
            let view = app.new(|_| SingleFilterHarness {
                filter_input,
                commit_files: 3,
                working_files: 4,
            });
            Root::new(view, window, app)
        });
        vcx.run_until_parked();
        vcx.update(|window, app| {
            let _ = window.draw(app);
        });
        vcx.run_until_parked();

        assert!(vcx.debug_bounds("commit-filter-slot").is_some());
        assert!(
            vcx.debug_bounds("working-filter-slot").is_none(),
            "working_diff must not mount git_diff_filter_input when commit_diff_panel already mounts it"
        );

        let git_prod = [
            include_str!("mod.rs"),
            include_str!("graph.rs"),
            include_str!("diff.rs"),
            include_str!("remote.rs"),
        ]
        .into_iter()
        .map(crate::app::widgets::prod_code_only)
        .collect::<Vec<_>>()
        .join("\n");
        assert!(
            git_prod.contains("should_mount_working_diff_filter("),
            "Git > Changes must guard working_diff filter mounting via should_mount_working_diff_filter"
        );
    }

    #[gpui::test]
    fn git_remote_static_collapsibles_toggle_and_zero_force_directed_graph(
        cx: &mut gpui::TestAppContext,
    ) {
        use gpui::{div, prelude::*, px, Render};
        use gpui_component::collapsible::Collapsible;
        use gpui_component::Root;

        let _guard = crate::theme::lock_obsidian_theme();
        cx.update(gpui_component::init);

        struct RemoteCollapsibleHarness {
            actions_open: bool,
            security_open: bool,
            prs_open: bool,
            issues_open: bool,
        }

        impl Render for RemoteCollapsibleHarness {
            fn render(
                &mut self,
                _window: &mut gpui::Window,
                _cx: &mut gpui::Context<Self>,
            ) -> impl IntoElement {
                gpui_component::v_flex()
                    .w(px(440.0))
                    .gap_2()
                    .child(
                        Collapsible::new()
                            .open(self.actions_open)
                            .child(div().h(px(20.0)).child("GitHub Actions"))
                            .content(
                                div()
                                    .h(px(24.0))
                                    .debug_selector(|| "gh-actions-content".into())
                                    .child("Run #1"),
                            ),
                    )
                    .child(
                        Collapsible::new()
                            .open(self.security_open)
                            .child(div().h(px(20.0)).child("Security Warnings"))
                            .content(
                                div()
                                    .h(px(24.0))
                                    .debug_selector(|| "gh-security-content".into())
                                    .child("Alert #1"),
                            ),
                    )
                    .child(
                        Collapsible::new()
                            .open(self.prs_open)
                            .child(div().h(px(20.0)).child("Pull Requests"))
                            .content(
                                div()
                                    .h(px(24.0))
                                    .debug_selector(|| "gh-prs-content".into())
                                    .child("PR #1"),
                            ),
                    )
                    .child(
                        Collapsible::new()
                            .open(self.issues_open)
                            .child(div().h(px(20.0)).child("Issues"))
                            .content(
                                div()
                                    .h(px(24.0))
                                    .debug_selector(|| "gh-issues-content".into())
                                    .child("Issue #1"),
                            ),
                    )
            }
        }

        let (root, vcx) = cx.add_window_view(|window, app| {
            let view = app.new(|_| RemoteCollapsibleHarness {
                actions_open: true,
                security_open: true,
                prs_open: true,
                issues_open: true,
            });
            Root::new(view, window, app)
        });
        let harness = root
            .read_with(vcx, |r, _| {
                r.view().clone().downcast::<RemoteCollapsibleHarness>().ok()
            })
            .expect("RemoteCollapsibleHarness root view");

        vcx.run_until_parked();
        vcx.update(|window, app| {
            let _ = window.draw(app);
        });
        vcx.run_until_parked();

        for sel in [
            "gh-actions-content",
            "gh-security-content",
            "gh-prs-content",
            "gh-issues-content",
        ] {
            assert!(
                vcx.debug_bounds(sel).is_some(),
                "{sel} must render when Collapsible::open(true)"
            );
        }

        harness.update(vcx, |h, cx| {
            h.actions_open = false;
            h.security_open = false;
            h.prs_open = false;
            h.issues_open = false;
            cx.notify();
        });
        vcx.run_until_parked();
        vcx.update(|window, app| {
            let _ = window.draw(app);
        });
        vcx.run_until_parked();

        for sel in [
            "gh-actions-content",
            "gh-security-content",
            "gh-prs-content",
            "gh-issues-content",
        ] {
            assert!(
                vcx.debug_bounds(sel).is_none(),
                "{sel} must hide when Collapsible::open(false)"
            );
        }

        let git_sources = [
            include_str!("mod.rs"),
            include_str!("graph.rs"),
            include_str!("diff.rs"),
            include_str!("remote.rs"),
        ];
        let git_prod = git_sources
            .into_iter()
            .map(crate::app::widgets::prod_code_only)
            .collect::<Vec<_>>()
            .join("\n");
        let git_with_strings = git_sources
            .into_iter()
            .map(crate::app::widgets::prod_code_with_strings)
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            git_prod.contains("Collapsible::new()"),
            "git.rs must wrap Git > Remote sections in Collapsible::new()"
        );
        assert!(
            !git_prod.contains(".motion_id("),
            "git.rs must NOT use animated .motion_id(...) on Collapsible (Lavapipe zero-animation invariant)"
        );
        assert!(
            !git_prod.contains("ForceDirectedGraph") && !git_prod.contains("step_simulation"),
            "git.rs must not run per-frame ForceDirectedGraph::step_simulation"
        );
        assert!(
            git_prod.contains("crate::symbols::file_icon_path(") && git_prod.contains(".truncate()"),
            "git.rs file headers must use file_icon_path and .truncate()"
        );
        assert!(
            git_prod.contains("widgets::kbd_hint(")
                && git_prod.contains("git_nav_footer_hints(")
                && git_with_strings.contains("\"git-nav-kbd-hints\""),
            "git/mod.rs must render bottom-anchored #git-nav-kbd-hints via SSOT widgets::kbd_hint"
        );
        assert!(
            git_prod.contains("widgets::session_card()"),
            "git.rs Git > Remote must use SSOT widgets::session_card()"
        );
    }

    #[gpui::test]
    fn clipboard_rollout_widgets_render_and_invoke_value_fn(cx: &mut gpui::TestAppContext) {
        use gpui::{div, prelude::*, px, Render};
        use gpui_component::Root;
        use std::sync::{Arc, Mutex};

        let _guard = crate::theme::lock_obsidian_theme();
        cx.update(gpui_component::init);

        let file = crate::vcs::FileDiff {
            path: "crates/hadron-chamber/src/app/render/git/diff.rs".into(),
            added: 1,
            removed: 0,
            hunks: vec![crate::vcs::Hunk {
                header: "@@ -1,1 +1,2 @@".into(),
                lines: vec![
                    crate::vcs::DiffLine::Context("use super::*;".into()),
                    crate::vcs::DiffLine::Added("// copied".into()),
                ],
            }],
        };
        let copied_log = Arc::new(Mutex::new(Vec::<String>::new()));

        struct ClipboardRolloutHarness {
            file: crate::vcs::FileDiff,
            copied_log: Arc<Mutex<Vec<String>>>,
        }

        impl Render for ClipboardRolloutHarness {
            fn render(
                &mut self,
                _window: &mut gpui::Window,
                _cx: &mut gpui::Context<Self>,
            ) -> impl IntoElement {
                let path = self.file.path.clone();
                let patch_file = self.file.clone();
                let log_path = self.copied_log.clone();
                let log_patch = self.copied_log.clone();
                gpui_component::h_flex()
                    .w(px(360.0))
                    .gap_2()
                    .child(
                        div()
                            .debug_selector(|| "clip-path-slot".into())
                            .child(
                                gpui_component::clipboard::Clipboard::new("test-diff-copy-path-0")
                                    .label("Path")
                                    .tooltip("Copy relative file path")
                                    .value(path)
                                    .on_copied(move |copied, _, _| {
                                        if let Ok(mut guard) = log_path.lock() {
                                            guard.push(copied.to_string());
                                        }
                                    }),
                            ),
                    )
                    .child(
                        div()
                            .debug_selector(|| "clip-patch-slot".into())
                            .child(
                                gpui_component::clipboard::Clipboard::new("test-diff-copy-patch-0")
                                    .label("Patch")
                                    .tooltip("Copy unified diff patch")
                                    .value_fn(move |_, _| {
                                        Chamber::format_file_diff_patch(&patch_file).into()
                                    })
                                    .on_copied(move |copied, _, _| {
                                        if let Ok(mut guard) = log_patch.lock() {
                                            guard.push(copied.to_string());
                                        }
                                    }),
                            ),
                    )
            }
        }

        let (_root, vcx) = cx.add_window_view(|window, app| {
            let file_clone = file.clone();
            let log_clone = copied_log.clone();
            let view = app.new(|_| ClipboardRolloutHarness {
                file: file_clone,
                copied_log: log_clone,
            });
            Root::new(view, window, app)
        });
        vcx.run_until_parked();
        vcx.update(|window, app| {
            let _ = window.draw(app);
        });
        vcx.run_until_parked();

        let path_bounds = vcx
            .debug_bounds("clip-path-slot")
            .expect("clip-path-slot must render");
        let patch_bounds = vcx
            .debug_bounds("clip-patch-slot")
            .expect("clip-patch-slot must render");

        vcx.simulate_mouse_down(
            path_bounds.center(),
            gpui::MouseButton::Left,
            gpui::Modifiers::default(),
        );
        vcx.simulate_mouse_up(
            path_bounds.center(),
            gpui::MouseButton::Left,
            gpui::Modifiers::default(),
        );
        vcx.run_until_parked();
        vcx.simulate_mouse_down(
            patch_bounds.center(),
            gpui::MouseButton::Left,
            gpui::Modifiers::default(),
        );
        vcx.simulate_mouse_up(
            patch_bounds.center(),
            gpui::MouseButton::Left,
            gpui::Modifiers::default(),
        );
        vcx.run_until_parked();

        let recorded = copied_log.lock().expect("lock copied_log").clone();
        assert_eq!(recorded.len(), 2, "both Clipboard widgets must fire on_copied");
        assert_eq!(recorded[0], file.path);
        assert_eq!(recorded[1], Chamber::format_file_diff_patch(&file));

        // Ensure all 7 upgraded copy sites route through Clipboard::new and dropped hand-rolled IconName::Copy.
        for (name, src) in [
            ("git/diff.rs", include_str!("diff.rs")),
            ("nucleus_graph.rs", include_str!("../nucleus_graph.rs")),
            ("features_graph.rs", include_str!("../features_graph.rs")),
            ("chat.rs", include_str!("../chat.rs")),
            ("settings/acp_probe.rs", include_str!("../../settings/acp_probe.rs")),
        ] {
            let prod = crate::app::widgets::prod_code_only(src);
            assert!(
                prod.contains("gpui_component::clipboard::Clipboard::new("),
                "{name} must use native gpui_component::clipboard::Clipboard::new"
            );
            assert!(
                !prod.contains("IconName::Copy"),
                "{name} must not retain hand-rolled IconName::Copy buttons"
            );
        }
        let http_prod = crate::app::widgets::prod_code_only(include_str!(
            "../../settings/http_probe.rs"
        ));
        assert!(
            http_prod.contains("probe_error_copy_row("),
            "settings/http_probe.rs must delegate error copy note to SSOT probe_error_copy_row"
        );
    }

    #[test]
    fn git_source_guards_strip_comments_and_string_literals() {
        let prose_and_comments = concat!(
            "// should_mount_working_diff_filter( Kbd::label(\"j\") IconName::Copy\n",
            "/* Collapsible::new() .motion_id(\"x\") ForceDirectedGraph step_simulation */\n",
            "const DOC: &str = \"gpui_component::clipboard::Clipboard::new( IconName::Copy probe_error_copy_row(\";\n",
            "const RAW: &str = r#\"should_mount_working_diff_filter( .motion_id(\"#;\n",
        );
        let stripped = crate::app::widgets::prod_code_only(prose_and_comments);
        assert!(!stripped.contains("should_mount_working_diff_filter("));
        assert!(!stripped.contains("Collapsible::new()"));
        assert!(!stripped.contains(".motion_id("));
        assert!(!stripped.contains("ForceDirectedGraph"));
        assert!(!stripped.contains("IconName::Copy"));
        assert!(!stripped.contains("gpui_component::clipboard::Clipboard::new("));
        assert!(!stripped.contains("probe_error_copy_row("));

        let with_strings = crate::app::widgets::prod_code_with_strings(prose_and_comments);
        assert!(!with_strings.contains("Kbd::label(\"j\")"));

        let real_code = concat!(
            "fn demo() { let _ = (should_mount_working_diff_filter(true, 1, 2), ",
            "Kbd::label(\"j\"), IconName::Copy, d.motion_id(\"a\")); }\n",
        );
        assert!(crate::app::widgets::prod_code_only(real_code).contains(".motion_id("));
        assert!(crate::app::widgets::prod_code_only(real_code).contains("IconName::Copy"));
        assert!(crate::app::widgets::prod_code_with_strings(real_code).contains("Kbd::label(\"j\")"));
    }

    #[test]
    fn graph_row_layout_drops_author_then_date_then_refs_before_the_subject() {
        use super::graph::{graph_row_layout, GraphMetaColumns as Meta, GraphRefPills as Refs};
        let lanes = |n: usize| n as f32 * 14.0;

        // Wide pane: every column, pills capped at the 190px chip maximum.
        let wide = graph_row_layout(900.0, lanes(3), 5);
        assert_eq!(wide.meta, Meta::AuthorAndDate);
        assert_eq!(wide.refs, Refs::Pills { count: 2, max_w: 190.0 });
        assert_eq!(wide.subject_min_w, 96.0);
        assert_eq!(graph_row_layout(900.0, lanes(3), 0).refs, Refs::Hidden);

        // 500px pane, 10-lane burst: author goes first, date and one pill stay.
        let burst = graph_row_layout(500.0, lanes(10), 1);
        assert_eq!(burst.meta, Meta::DateOnly);
        assert_eq!(burst.refs, Refs::Pills { count: 1, max_w: 106.0 });

        // 380px pane, 10 lanes: date goes too, refs collapse to the `+N` chip.
        let narrow = graph_row_layout(380.0, lanes(10), 1);
        assert_eq!(narrow.meta, Meta::None);
        assert_eq!(narrow.refs, Refs::OverflowOnly);
        assert_eq!(narrow.subject_min_w, 96.0);

        // 380px pane, 15 lanes: no room even for the chip; the subject keeps what is left.
        let worst = graph_row_layout(380.0, lanes(15), 2);
        assert_eq!(worst.meta, Meta::None);
        assert_eq!(worst.refs, Refs::Hidden);
        assert_eq!(worst.subject_min_w, 62.0);

        // Default 300px inspector, 3 lanes: one compact pill instead of none.
        assert_eq!(graph_row_layout(300.0, lanes(3), 1).refs, Refs::Pills { count: 1, max_w: 46.0 });

        // Metadata never comes back as the pane narrows (author strictly before date).
        let rank = |m: Meta| match m {
            Meta::AuthorAndDate => 2,
            Meta::DateOnly => 1,
            Meta::None => 0,
        };
        let mut last = 2;
        for w in (200..=1000).rev().step_by(5) {
            let r = rank(graph_row_layout(w as f32, lanes(4), 1).meta);
            assert!(r <= last, "metadata reappeared at {w}px");
            last = r;
        }
    }

    #[test]
    fn graph_row_layout_never_squeezes_the_subject_in_narrow_branch_heavy_panes() {
        use super::graph::{graph_row_layout, GraphMetaColumns as Meta, GraphRefPills as Refs};
        for w in (380..=500).step_by(10) {
            for lanes in 10..=15usize {
                for refs in 0..=4usize {
                    let w = w as f32;
                    let gutter = lanes as f32 * 14.0;
                    let layout = graph_row_layout(w, gutter, refs);
                    assert_ne!(layout.meta, Meta::AuthorAndDate, "{w}px/{lanes} lanes keeps author");
                    let after_hash = w - 34.0 - gutter - 66.0 - 8.0;
                    assert_eq!(layout.subject_min_w, after_hash.clamp(0.0, 96.0));
                    let meta_w = match layout.meta {
                        Meta::AuthorAndDate => 146.0,
                        Meta::DateOnly => 42.0,
                        Meta::None => 0.0,
                    };
                    let refs_w = match layout.refs {
                        Refs::Hidden => 0.0,
                        Refs::OverflowOnly => 36.0,
                        Refs::Pills { count, max_w } => {
                            assert!(max_w >= 44.0 && count <= refs);
                            count as f32 * (8.0 + max_w) + if refs > count { 36.0 } else { 0.0 }
                        }
                    };
                    assert!(
                        after_hash - meta_w - refs_w >= layout.subject_min_w - 0.01,
                        "{w}px/{lanes} lanes/{refs} refs squeezes the subject: {layout:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn graph_load_ticket_rejects_an_older_walk_after_a_to_b_to_a() {
        use crate::app::GraphLoadTicket;
        use crate::vcs::{GraphQuery, GraphScope};
        let a = GraphQuery::default();
        let b = GraphQuery { scope: GraphScope::Current, ..a };

        // Showing A; a refresh walk for A is in flight (non-superseding ticket).
        let mut current = GraphLoadTicket::default();
        let older_a = current;
        // A → B → A: each scope switch supersedes every earlier ticket.
        current = current.superseding(b);
        let load_b = current;
        current = current.superseding(a);
        let load_a = current;

        assert_eq!(older_a.query, current.query, "a query-only guard would have applied it");
        assert_ne!(older_a, current, "older A walk must not apply or clear loading");
        assert_ne!(load_b, current);
        assert_eq!(load_a, current);
        // The next scope switch supersedes the live ticket in turn.
        assert_eq!(current.superseding(a).seq, load_a.seq + 1);
    }

    #[test]
    fn graph_loads_are_ticketed_and_only_scope_switches_supersede() {
        let set_query_src = crate::app::widgets::prod_code_only(include_str!("graph.rs"));
        let loaders = [
            ("render/git/mod.rs", include_str!("mod.rs")),
            ("render/terminal.rs", include_str!("../terminal.rs")),
            ("actions/mod.rs", include_str!("../../actions/mod.rs")),
            ("actions/commands.rs", include_str!("../../actions/commands.rs")),
            ("app/mod.rs", include_str!("../../mod.rs")),
        ];
        let mut supersede_calls = set_query_src.matches("next_graph_load_ticket()").count();
        for (name, src) in loaders {
            // Not `prod_code_only`: it cuts at the first `#[cfg(test)]\nmod `, and
            // `actions/mod.rs` declares `mod tests;` on line 17, which would leave nothing.
            let prod = crate::app::widgets::strip_comments_and_string_literals(src, true);
            assert!(prod.contains("current_graph_load_ticket()"), "{name} must load with a ticket");
            assert!(!prod.contains("graph_query.load("), "{name} walks without a ticket");
            supersede_calls += prod.matches("next_graph_load_ticket()").count();
        }
        assert_eq!(supersede_calls, 1, "only set_graph_query may supersede graph loads");
        let set_query = set_query_src
            .split("fn set_graph_query(")
            .nth(1)
            .expect("set_graph_query exists");
        assert!(set_query[..set_query.find("cx.spawn").unwrap()].contains("next_graph_load_ticket()"));
    }

    #[test]
    fn expanded_commit_panel_shares_the_row_gap_so_the_diff_aligns_with_the_hash() {
        let prod = crate::app::widgets::prod_code_only(include_str!("graph.rs"));
        let start = prod.find("let expanded_panel = h_flex()").expect("expanded_panel");
        let end = start + prod[start..].find(".child(continuation_rail)").expect("rail child");
        assert!(
            prod[start..end].contains(".gap_2()"),
            "expanded_panel must use the commit line's gap_2: {}",
            &prod[start..end]
        );
    }

    #[test]
    fn git_nav_footer_hints_are_complete_and_graph_has_no_duplicate_shortcut_footer() {
        use super::{git_nav_footer_hints, GitFooterHint};
        use crate::app::tabs::GitSubtab;

        assert_eq!(
            git_nav_footer_hints(GitSubtab::Graph),
            &[
                GitFooterHint { keys: &["j", "k"], label: "navigate" },
                GitFooterHint { keys: &["Enter"], label: "expand" },
                GitFooterHint { keys: &["[", "]"], label: "subtab" },
                GitFooterHint { keys: &[], label: "Right-click to copy" },
            ]
        );
        for subtab in [GitSubtab::Branches, GitSubtab::Worktrees] {
            assert_eq!(
                git_nav_footer_hints(subtab),
                &[
                    GitFooterHint { keys: &["j", "k"], label: "navigate" },
                    GitFooterHint { keys: &["Enter"], label: "inspect" },
                    GitFooterHint { keys: &["[", "]"], label: "subtab" },
                ]
            );
        }
        for subtab in [GitSubtab::Changes, GitSubtab::Diff3Way, GitSubtab::Remote] {
            assert_eq!(
                git_nav_footer_hints(subtab),
                &[GitFooterHint { keys: &["[", "]"], label: "subtab" }]
            );
        }

        // Regression guard: `git/graph.rs` must never re-introduce a second inner shortcut bar;
        // shortcuts live solely in the bottom-anchored `#git-nav-kbd-hints` footer in `git/mod.rs`.
        let graph_prod = crate::app::widgets::prod_code_only(include_str!("graph.rs"));
        let graph_with_strings =
            crate::app::widgets::prod_code_with_strings(include_str!("graph.rs"));
        assert!(
            !graph_prod.contains("widgets::kbd_hint(") && !graph_prod.contains("Kbd::label("),
            "git/graph.rs must not render a duplicate inner keyboard-hint footer"
        );
        assert!(
            !graph_with_strings.contains("\"Right-click to copy\""),
            "Right-click to copy belongs in git/mod.rs #git-nav-kbd-hints, not git/graph.rs"
        );

        let mod_prod = crate::app::widgets::prod_code_only(include_str!("mod.rs"));
        let mod_with_strings = crate::app::widgets::prod_code_with_strings(include_str!("mod.rs"));
        assert!(
            mod_prod.contains("widgets::kbd_hint(")
                && !mod_prod.contains("Kbd::label(")
                && mod_with_strings.contains("\"git-nav-kbd-hints\"")
                && mod_with_strings.contains("\"Right-click to copy\""),
            "git/mod.rs must render the single consolidated #git-nav-kbd-hints bar via widgets::kbd_hint"
        );
    }
