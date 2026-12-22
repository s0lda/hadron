use super::*;
use std::path::Path;

use hadron_lattice::QuarkId;

use super::parse::{parse_list_value, parse_skill_file};

fn skill_with_tools(tools: &[&str]) -> ResolvedSkill {
    ResolvedSkill {
        id: "s".into(),
        triggers: vec![],
        body: String::new(),
        description: None,
        tools: tools.iter().map(|t| t.to_string()).collect(),
        min_mode: hadron_lattice::Mode::Ask,
    }
}

#[test]
fn no_tools_list_allows_everything() {
    let s = skill_with_tools(&[]);
    assert!(is_tool_allowed("read_file", &s));
    assert!(is_tool_allowed("run_bash", &s));
    assert!(is_tool_allowed("anything", &s));
}

#[test]
fn a_tools_list_allows_only_listed_tools() {
    let s = skill_with_tools(&["read_file", "grep_search"]);
    assert!(is_tool_allowed("read_file", &s));
    assert!(is_tool_allowed("grep_search", &s));
    assert!(!is_tool_allowed("run_bash", &s), "a tool not on the allow-list is denied");
    assert!(!is_tool_allowed("write_file", &s));
}

#[test]
fn tool_match_is_case_insensitive() {
    let s = skill_with_tools(&["Read_File"]);
    assert!(is_tool_allowed("read_file", &s));
    assert!(is_tool_allowed("READ_FILE", &s));
    assert!(!is_tool_allowed("read_files", &s), "no partial/substring match");
}

/// A skill whose `include_str!` points at the wrong path would compile only if the
/// file existed, but an EMPTY file compiles fine and injects nothing — a rule the
/// quark is silently never given.
#[test]
fn every_listed_skill_has_a_body() {
    assert!(!SKILLS.is_empty());
    for s in SKILLS {
        assert!(
            s.body.len() > 200,
            "skill `{}` has an empty or stub body ({} bytes) — it would inject nothing",
            s.id,
            s.body.len()
        );
        assert!(!s.triggers.is_empty(), "skill `{}` can never be selected", s.id);
    }
}

/// The always-on index names every skill with the description from its front-matter
/// — the "here are your procedures" list a quark gets every turn.
#[test]
fn the_index_lists_every_skill_with_its_description() {
    let idx = index(&builtins());
    for s in SKILLS {
        assert!(idx.contains(s.id), "index is missing skill `{}`", s.id);
    }
    assert!(
        description(SKILLS[0].body).is_some(),
        "a skill must carry a `description:` line for the index to quote"
    );
}

/// **The self-contained invariant.** No skill body may point at a companion file the
/// quark cannot open — every quark now gets only the index (a one-line summary) plus
/// the single active skill's body, so a body that leans on a sibling file or another
/// skill's prose has nothing to resolve against. "in this directory" and
/// "references/" are the Superpowers dangling-reference shapes; if one creeps back
/// with the next skill sync, this fails instead of shipping a dead end.
#[test]
fn no_skill_body_dangles_a_reference_the_quark_cannot_follow() {
    for s in SKILLS {
        let b = s.body.to_lowercase();
        assert!(!b.contains("in this directory"), "`{}` still says 'in this directory'", s.id);
        assert!(!b.contains("references/"), "`{}` still points at 'references/'", s.id);
    }
}

/// `render`'s `include_body` toggle: `true` inlines the procedure (what every quark
/// gets now, resident or one-shot alike); `false` only names the skill and points back
/// at the always-on index, without repeating the body.
#[test]
fn render_include_body_toggles_the_procedure_text() {
    let m = select("write a plan for X", &builtins()).unwrap();
    let me = QuarkId::new("opus");

    let full = render(&m, &me, &Handoff::default(), true);
    assert!(full.contains("author: <your quark id>"), "include_body=true must carry the body");

    let pointer = render(&m, &me, &Handoff::default(), false);
    assert!(pointer.contains("writing-plans"), "the skill is still named");
    assert!(
        !pointer.contains("author: <your quark id>"),
        "include_body=false must NOT repeat the body"
    );
    assert!(pointer.contains("skill index above"), "and must point back at the index, not a corpus");
}

#[test]
fn a_task_with_no_trigger_selects_nothing() {
    // The no-match path must be a true no-op: unchanged behaviour for every turn
    // that isn't plan work.
    assert!(select("fix the completion popup so it stops being clipped", &builtins()).is_none());
    assert!(select("", &builtins()).is_none());
}

#[test]
fn writing_a_plan_selects_the_writing_skill() {
    let m = select("Write a plan for the ACP auth work", &builtins()).expect("should match");
    assert_eq!(m.id, "writing-plans");
    assert_eq!(m.trigger, "write a plan");
}

#[test]
fn release_skill_selects_and_is_builtin() {
    let builtins = builtins();
    let m = select("execute project release procedure", &builtins).expect("release skill matches");
    assert_eq!(m.id, "release");
    assert!(m.body.contains("release procedure"));
}

#[test]
fn executing_a_plan_selects_the_executing_skill() {
    let m = select("Execute the plan at docs/plans/2026-07-14-acp-auth.md", &builtins()).expect("match");
    assert_eq!(m.id, "executing-plans");
}

#[test]
fn a_bare_plan_path_is_enough_to_select_executing() {
    let m = select("take docs/plans/2026-07-14-acp-auth.md and get it done", &builtins()).expect("match");
    assert_eq!(m.id, "executing-plans");
}

#[test]
fn reviewing_selects_the_review_skill() {
    let m = select("Review the plan agy wrote and tell me if it holds", &builtins()).expect("match");
    assert_eq!(m.id, "reviewing-work");
}

/// The turn has ONE phase. "Write a plan, then someone reviews it" is a writing
/// turn — the review is the next quark's job, and handing this quark both
/// procedures at once is how it ends up doing neither.
#[test]
fn the_earliest_mentioned_action_wins() {
    let m = select("Write a plan for X, then have someone code review it", &builtins()).expect("match");
    assert_eq!(m.id, "writing-plans", "the verb aimed at THIS quark comes first");

    let m = select("Review the plan, do not write a plan yourself", &builtins()).expect("match");
    assert_eq!(m.id, "reviewing-work");
}

/// A MISSED trigger is silent — the turn simply gets no procedure and nobody can
/// tell — so the phrasings a tired human actually types must all land.
#[test]
fn the_phrasings_a_human_actually_types_all_land() {
    let skills = builtins();
    for task in [
        "write up a plan for the auth work",
        "draft the plan first",
        "put together a plan for #34",
        "come up with a plan",
        "plan out the ACP auth work",
    ] {
        assert_eq!(
            select(task, &skills).map(|m| m.id),
            Some("writing-plans".to_string()),
            "missed: {task:?}"
        );
    }

    for task in ["implement this plan", "pick up the plan", "run the plan and commit"] {
        assert_eq!(
            select(task, &skills).map(|m| m.id),
            Some("executing-plans".to_string()),
            "missed: {task:?}"
        );
    }

    for task in ["review my work", "check the plan agy wrote", "verify the plan"] {
        assert_eq!(
            select(task, &skills).map(|m| m.id),
            Some("reviewing-work".to_string()),
            "missed: {task:?}"
        );
    }

    for task in ["absorb memories from .agents", "migrate assistant configs", "import skills from claude", "absorb", "Let's absorb: scan all folders"] {
        assert_eq!(
            select(task, &skills).map(|m| m.id),
            Some("absorb".to_string()),
            "missed: {task:?}"
        );
    }

    for task in ["please do a security review", "security audit of the endpoint", "check security for auth tokens"] {
        assert_eq!(
            select(task, &skills).map(|m| m.id),
            Some("security-review".to_string()),
            "missed: {task:?}"
        );
    }

    for task in ["run an architecture audit", "check architecture for coupling", "ssot audit on config"] {
        assert_eq!(
            select(task, &skills).map(|m| m.id),
            Some("architecture-audit".to_string()),
            "missed: {task:?}"
        );
    }

    for task in ["run chaos test on daemon", "stress testing under load", "concurrency test on locks"] {
        assert_eq!(
            select(task, &skills).map(|m| m.id),
            Some("chaos-testing".to_string()),
            "missed: {task:?}"
        );
    }

    for task in ["conduct a performance audit", "profile cpu allocations", "optimize performance of render loop"] {
        assert_eq!(
            select(task, &skills).map(|m| m.id),
            Some("performance-audit".to_string()),
            "missed: {task:?}"
        );
    }

    for task in ["simplify code in router", "code simplification on engine", "prune code in utils"] {
        assert_eq!(
            select(task, &skills).map(|m| m.id),
            Some("code-simplification".to_string()),
            "missed: {task:?}"
        );
    }

    for task in ["draft the api design", "design api for telemetry", "wire format specification"] {
        assert_eq!(
            select(task, &skills).map(|m| m.id),
            Some("api-design".to_string()),
            "missed: {task:?}"
        );
    }

    for task in ["incident investigation for hang", "triage failure on main", "root cause analysis of deadlock"] {
        assert_eq!(
            select(task, &skills).map(|m| m.id),
            Some("incident-investigation".to_string()),
            "missed: {task:?}"
        );
    }

    for task in ["curate memory in nucleus", "distill lessons into notes", "prune memory index"] {
        assert_eq!(
            select(task, &skills).map(|m| m.id),
            Some("memory-curation".to_string()),
            "missed: {task:?}"
        );
    }

    for task in ["let's debate this approach", "team debate on database architecture", "devil's advocate on redis"] {
        assert_eq!(
            select(task, &skills).map(|m| m.id),
            Some("debate".to_string()),
            "missed: {task:?}"
        );
    }

    for task in ["migrate api to new traits", "phased cutover of router", "deprecate old session format"] {
        assert_eq!(
            select(task, &skills).map(|m| m.id),
            Some("migration-deprecation".to_string()),
            "missed: {task:?}"
        );
    }

    for task in ["run benchmark on parser", "perf benchmark on locks", "measure latency of dispatch"] {
        assert_eq!(
            select(task, &skills).map(|m| m.id),
            Some("benchmarking".to_string()),
            "missed: {task:?}"
        );
    }

    for task in ["audit docs for outdated commands", "sync features.md with code", "check doc drift in commands"] {
        assert_eq!(
            select(task, &skills).map(|m| m.id),
            Some("doc-drift-audit".to_string()),
            "missed: {task:?}"
        );
    }

    for task in [
        "/upgrade --check",
        "please upgrade dependencies safely",
        "check outdated deps in workspace",
        "audit dependencies for CVEs",
    ] {
        assert_eq!(
            select(task, &skills).map(|m| m.id),
            Some("upgrade".to_string()),
            "missed: {task:?}"
        );
    }

    // Bare "upgrade" in casual prose must NOT hijack an unrelated turn into Write-mode upgrade.
    assert_ne!(
        select("let's upgrade the button hover feel", &skills).map(|m| m.id),
        Some("upgrade".to_string())
    );
}

#[test]
fn selection_is_case_insensitive() {
    assert_eq!(select("WRITE A PLAN for X", &builtins()).unwrap().id, "writing-plans");
}

#[test]
fn plan_ref_finds_a_path_through_human_punctuation() {
    assert_eq!(
        plan_ref("execute `docs/plans/2026-07-14-foo.md`, please."),
        Some("docs/plans/2026-07-14-foo.md".to_string())
    );
    assert_eq!(
        plan_ref("see [Plan](.hadron/docs/plans/2026-08-14-plan.md) for details"),
        Some(".hadron/docs/plans/2026-08-14-plan.md".to_string())
    );
    assert_eq!(
        plan_ref("check <docs/plans/2026-08-14-plan.md>"),
        Some("docs/plans/2026-08-14-plan.md".to_string())
    );
    assert_eq!(
        plan_ref("see [Master Plan](file:///home/user/project/.hadron/docs/plans/2026-08-21-swarm/master.md)"),
        Some("/home/user/project/.hadron/docs/plans/2026-08-21-swarm/master.md".to_string())
    );
    assert_eq!(
        plan_ref("referencing @.hadron/docs/plans/2026-08-21-swarm/master.md in chat"),
        Some(".hadron/docs/plans/2026-08-21-swarm/master.md".to_string())
    );
    assert_eq!(plan_ref("no plan here"), None);
    // A directory is not a plan, and a non-markdown file is not one either.
    assert_eq!(plan_ref("look in docs/plans/ for it"), None);
    assert_eq!(plan_ref("see docs/plans/foo.txt"), None);
}

#[test]
fn test_subfolder_plan_ref() {
    // Nested subfolder markdown plan files
    assert_eq!(
        plan_ref("execute .hadron/docs/plans/2026-08-19-twenty-capabilities/master.md"),
        Some(".hadron/docs/plans/2026-08-19-twenty-capabilities/master.md".to_string())
    );
    assert_eq!(
        plan_ref("take docs/plans/2026-08-19-twenty-capabilities/01-phase-1-nucleus-quick-dx.md"),
        Some("docs/plans/2026-08-19-twenty-capabilities/01-phase-1-nucleus-quick-dx.md".to_string())
    );
    assert_eq!(
        plan_ref("run `plans/twenty-caps/index.md`"),
        Some("plans/twenty-caps/index.md".to_string())
    );
    // Subfolder directory references defaulting to master.md
    assert_eq!(
        plan_ref("execute `.hadron/docs/plans/2026-08-19-twenty-capabilities/`"),
        Some(".hadron/docs/plans/2026-08-19-twenty-capabilities/master.md".to_string())
    );
    assert_eq!(
        plan_ref("follow `docs/plans/subfolder-feature`"),
        Some("docs/plans/subfolder-feature/master.md".to_string())
    );
}

#[test]
fn plan_author_reads_the_front_matter() {
    let md = "---\nauthor: opus\nstatus: draft\n---\n\n# A plan\n";
    assert_eq!(plan_author(md), Some(QuarkId::new("opus")));
}

/// Provenance is what the engine *checks*, so it must not be forgeable by prose:
/// a plan that merely discusses an author has no author.
#[test]
fn an_author_in_the_prose_is_not_provenance() {
    let md = "# A plan\n\nauthor: opus\n";
    assert_eq!(plan_author(md), None);

    let md = "---\nstatus: draft\n---\n\nauthor: agy\n";
    assert_eq!(plan_author(md), None);
}

#[test]
fn a_quark_handed_its_own_plan_is_told_to_hand_off() {
    let me = QuarkId::new("opus");
    let m = select("execute the plan", &builtins()).unwrap();
    let handoff = Handoff {
        peers: vec![QuarkId::new("agy")],
        plan_author: Some(QuarkId::new("opus")),
        ..Default::default()
    };

    let out = render(&m, &me, &handoff, true);
    assert!(out.contains("you wrote this plan"), "must refuse self-verification:\n{out}");
    assert!(out.contains("`@agy`"), "must name the peer who can take it:\n{out}");
}

/// The inverse, and the one that must NOT fire: a plan written by someone else is
/// exactly the case we want executed, not bounced.
#[test]
fn a_plan_written_by_a_peer_is_not_a_conflict() {
    let me = QuarkId::new("opus");
    let m = select("execute the plan", &builtins()).unwrap();
    let handoff = Handoff {
        peers: vec![QuarkId::new("agy")],
        plan_author: Some(QuarkId::new("agy")),
        ..Default::default()
    };

    let out = render(&m, &me, &handoff, true);
    assert!(!out.contains("you wrote this plan"));
    assert!(out.contains("independent pair of eyes"));
}

/// Hub-and-spoke: a worker under a live orchestrator omits the peer-delegation
/// `## Who can take the next step` listing while keeping plan-author separation of duties
/// and recommending the eligible peer via `@orchestrator`.
#[test]
fn a_worker_under_an_orchestrator_recommends_a_peer_via_the_orchestrator() {
    let me = QuarkId::new("opus");
    let m = select("execute the plan", &builtins()).unwrap();
    let handoff = Handoff {
        peers: vec![QuarkId::new("agy")],
        plan_author: Some(QuarkId::new("opus")),
        report_via_orchestrator: true,
    };

    let out = render(&m, &me, &handoff, true);
    assert!(
        !out.contains("## Who can take the next step"),
        "Hub-and-Spoke worker must not receive peer-delegation listing:\n{out}"
    );
    assert!(out.contains("you wrote this plan"), "must keep separation of duties:\n{out}");
    assert!(out.contains("`@agy`"), "still names the eligible peer:\n{out}");
    assert!(out.contains("Ask `@orchestrator` to hand the verification"));

    // Without an orchestrator the direct handoff wording is unchanged.
    let direct = render(&m, &me, &Handoff { report_via_orchestrator: false, ..handoff }, true);
    assert!(direct.contains("## Who can take the next step"));
    assert!(direct.contains("a line starting with one of these names will actually reach them"));
    assert!(!direct.contains("Ask `@orchestrator`"));
}

/// Live state, not a hypothetical: opus is disabled and acp-agy cannot boot, so a
/// lone quark is a real Saturday-night roster. It must not be told to hand work to
/// nobody.
#[test]
fn a_lone_quark_is_told_it_is_alone_rather_than_routed_into_the_void() {
    let me = QuarkId::new("opus");
    let m = select("write a plan for X", &builtins()).unwrap();
    let out = render(&m, &me, &Handoff::default(), true);

    assert!(out.contains("only quark"), "must say it is alone:\n{out}");
    assert!(out.contains("NOT been independently reviewed"));
}

/// Not an assertion — an affordance. `--ignored --nocapture` prints exactly what a
/// quark is handed for a given task, so a misfiring trigger is something you can
/// LOOK at instead of guess about.
#[test]
#[ignore = "prints the rendered skill; run with --ignored --nocapture"]
fn show_me_what_a_quark_actually_receives() {
    let task = "execute the plan at docs/plans/2026-07-14-acp-auth.md";
    let m = select(task, &builtins()).expect("should select a skill");
    let out = render(
        &m,
        &QuarkId::new("opus"),
        &Handoff {
            peers: vec![QuarkId::new("agy"), QuarkId::new("acp-claude")],
            plan_author: Some(QuarkId::new("opus")),
            ..Default::default()
        },
        true,
    );
    println!("=== task: {task}\n{out}");
}

#[test]
fn the_selected_body_is_actually_injected() {
    let m = select("write a plan for X", &builtins()).unwrap();
    let out = render(&m, &QuarkId::new("opus"), &Handoff::default(), true);
    assert!(out.contains("Skill for this turn: writing-plans"));
    assert!(out.contains("author: <your quark id>"), "the real body must be present");
    assert!(out.contains("\"write a plan\""), "the trigger must be quoted back");
}

// --- Additive back-compat proof --------------------------------------------
//
// These pin the EXACT text `index`/`render` produce for a controlled, made-up
// skill set — not just "contains" assertions — so a change to the format
// strings (as opposed to a change to some real skill's prose, which is not
// this refactor's concern) fails these tests. Using a synthetic skill set
// rather than `builtins()` keeps the pin independent of the actual invariant
// files' wording, which is free to change for unrelated reasons.

#[test]
#[ignore = "temp: regenerate the real-builtins() index fixture"]
fn zzz_dump_real_index_fixture() {
    std::fs::write(
        concat!(env!("CARGO_MANIFEST_DIR"), "/testdata/builtins_index_snapshot.txt"),
        index(&builtins()),
    )
    .unwrap();
}

/// **The actual back-compat pin.** Unlike the synthetic-skill test below (which
/// pins the format independent of any real skill's prose), this pins `index`'s
/// output for the REAL `builtins()` — the whole reason this refactor exists is
/// that the engine's byte-stable prompt prefix (and its cache) must not move.
/// The fixture is checked in; regenerate it deliberately (via
/// `zzz_dump_real_index_fixture`, `--ignored`) when a skill's `name`/
/// `description`/`SKILLS` order actually changes — never to silence this test.
#[test]
fn index_over_builtins_matches_the_pinned_fixture() {
    let fixture = include_str!("../../testdata/builtins_index_snapshot.txt").replace("\r\n", "\n");
    assert_eq!(index(&builtins()), fixture, "index(&builtins()) output moved — was that intentional?");
}

#[test]
fn index_snapshot_pins_the_exact_line_format() {
    let skills = vec![
        ResolvedSkill {
            id: "alpha".to_string(),
            triggers: vec!["do alpha".to_string()],
            body: "alpha body".to_string(),
            description: Some("does alpha things".to_string()),
            tools: vec![],
            min_mode: hadron_lattice::Mode::Ask,
        },
        ResolvedSkill {
            id: "beta".to_string(),
            triggers: vec!["do beta".to_string()],
            body: "beta body".to_string(),
            description: None,
            tools: vec![],
            min_mode: hadron_lattice::Mode::Ask,
        },
    ];

    let expected = "\n# Your skills\n\nThese are your built-in procedures. If this prompt has a `# Skill for this turn` section, that is your starting one; if it has none, the engine selected none — pick the one that fits from this index. Invoke any of the others yourself as the work crosses into its kind (a bug while you execute → systematic-debugging; work done → requesting-code-review).\n\n- **alpha** — does alpha things\n- **beta** — \n";

    assert_eq!(index(&skills), expected);
}

#[test]
fn render_snapshot_pins_the_exact_wrapper_text() {
    let m = Match {
        id: "alpha".to_string(),
        body: "  alpha procedure body  \n".to_string(),
        trigger: "do alpha".to_string(),
        min_mode: hadron_lattice::Mode::Ask,
    };
    let out = render(&m, &QuarkId::new("opus"), &Handoff::default(), true);

    let expected = "\n# Skill for this turn: alpha\n\nThe engine selected this procedure because your task says \"do alpha\". It is part of your working protocol for this turn — not a suggestion, and not optional. If it is the wrong procedure for what you were actually asked, say so in your report instead of half-following it.\n\n\nalpha procedure body\n\n## Who can take the next step\n\n**Nobody. You are the only quark that can take a turn right now** — every other seat is disabled, depleted, or absent. Do the work, and say plainly in your report that it has NOT been independently reviewed and by whom it still should be. Do not invent a reviewer: a line addressed to a disabled quark excites nobody and the work stops dead in the field.\n";

    assert_eq!(out, expected);
}

// --- load_skills / ResolvedSkill (Task 1) ------------------------------------

fn write_skill(dir: &Path, filename: &str, contents: &str) {
    std::fs::write(dir.join(filename), contents).unwrap();
}

#[test]
fn load_skills_with_no_dirs_equals_builtins() {
    let loaded = load_skills(None, None);
    let built = builtins();

    assert_eq!(loaded.len(), built.len());
    assert_eq!(
        loaded.iter().map(|s| s.id.as_str()).collect::<Vec<_>>(),
        built.iter().map(|s| s.id.as_str()).collect::<Vec<_>>(),
    );
    assert_eq!(loaded, built, "no custom dirs must yield exactly the built-ins");
}

#[test]
fn repo_skill_overrides_builtin_by_name() {
    let repo = tempfile::tempdir().unwrap();
    write_skill(
        repo.path(),
        "writing-plans.md",
        "---\nname: writing-plans\ndescription: overridden\ntriggers: write a plan\n---\n\nTHE REPO VERSION OF THE BODY.\n",
    );

    let loaded = load_skills(None, Some(repo.path()));
    assert_eq!(loaded.len(), builtins().len(), "override replaces in place, does not add");

    let m = select("write a plan for X", &loaded).expect("trigger still matches");
    assert_eq!(m.id, "writing-plans");
    assert!(
        m.body.contains("THE REPO VERSION OF THE BODY."),
        "the repo body must win over the built-in:\n{}",
        m.body
    );
}

#[test]
fn global_then_repo_precedence() {
    let global = tempfile::tempdir().unwrap();
    let repo = tempfile::tempdir().unwrap();
    write_skill(
        global.path(),
        "custom.md",
        "---\nname: custom\ndescription: from global\ntriggers: do custom thing\n---\n\nGLOBAL BODY.\n",
    );
    write_skill(
        repo.path(),
        "custom.md",
        "---\nname: custom\ndescription: from repo\ntriggers: do custom thing\n---\n\nREPO BODY.\n",
    );

    let loaded = load_skills(Some(global.path()), Some(repo.path()));
    let custom = loaded.iter().find(|s| s.id == "custom").expect("custom skill present");
    assert!(custom.body.contains("REPO BODY."), "repo must win over global:\n{}", custom.body);
    assert!(!custom.body.contains("GLOBAL BODY."));
}

#[test]
fn custom_skill_is_selectable_by_its_triggers() {
    let repo = tempfile::tempdir().unwrap();
    write_skill(
        repo.path(),
        "foo-doer.md",
        "---\nname: foo-doer\ndescription: does foo\ntriggers: [foo, do the foo thing]\n---\n\nFOO PROCEDURE.\n",
    );

    let loaded = load_skills(None, Some(repo.path()));
    let m = select("please do foo now", &loaded).expect("custom trigger must match");
    assert_eq!(m.id, "foo-doer");
    assert!(m.body.contains("FOO PROCEDURE."));
}

/// A custom skill authored with an uppercase trigger (`triggers: [Foo]`) must
/// still be found by a lowercase task: `select` lowercases the task text before
/// matching, so an un-lowercased trigger would silently never match.
#[test]
fn custom_trigger_matches_case_insensitively() {
    let repo = tempfile::tempdir().unwrap();
    write_skill(
        repo.path(),
        "shouty.md",
        "---\nname: shouty\ndescription: shouts\ntriggers: [Frobnicate]\n---\n\nSHOUT PROCEDURE.\n",
    );

    let loaded = load_skills(None, Some(repo.path()));
    let m = select("please frobnicate the widget", &loaded).expect("uppercase trigger must still match");
    assert_eq!(m.id, "shouty");
    assert!(m.body.contains("SHOUT PROCEDURE."));
}

#[test]
fn front_matter_tools_parsed() {
    let repo = tempfile::tempdir().unwrap();
    write_skill(
        repo.path(),
        "restricted.md",
        "---\nname: restricted\ndescription: bounded tools\ntriggers: do restricted work\ntools: [read_file, grep_search]\n---\n\nBODY.\n",
    );

    let loaded = load_skills(None, Some(repo.path()));
    let s = loaded.iter().find(|s| s.id == "restricted").expect("present");
    assert_eq!(s.tools, vec!["read_file".to_string(), "grep_search".to_string()]);

    // The comma-separated form (no brackets) is accepted too.
    let repo2 = tempfile::tempdir().unwrap();
    write_skill(
        repo2.path(),
        "restricted2.md",
        "---\nname: restricted2\ndescription: bounded tools\ntriggers: do other work\ntools: read_file, write_file\n---\n\nBODY.\n",
    );
    let loaded2 = load_skills(None, Some(repo2.path()));
    let s2 = loaded2.iter().find(|s| s.id == "restricted2").expect("present");
    assert_eq!(s2.tools, vec!["read_file".to_string(), "write_file".to_string()]);
}

#[test]
fn index_lists_loaded_skills() {
    let repo = tempfile::tempdir().unwrap();
    write_skill(
        repo.path(),
        "foo-doer.md",
        "---\nname: foo-doer\ndescription: does foo things\ntriggers: foo\n---\n\nFOO.\n",
    );

    let loaded = load_skills(None, Some(repo.path()));
    let idx = index(&loaded);
    assert!(idx.contains("foo-doer"), "index must list the custom skill:\n{idx}");
    assert!(idx.contains("does foo things"));
    // The built-ins are still present too — this is a merge, not a replacement.
    assert!(idx.contains("writing-plans"));
}

#[test]
fn a_skill_file_with_no_name_is_skipped_not_guessed() {
    let repo = tempfile::tempdir().unwrap();
    write_skill(repo.path(), "nameless.md", "---\ndescription: no name here\n---\n\nBODY.\n");
    write_skill(repo.path(), "no-front-matter.md", "# just a heading\n\nno front matter at all.\n");

    let loaded = load_skills(None, Some(repo.path()));
    // Skipped, not guessed from the filename: neither the filename-derived id
    // nor any spurious entry shows up.
    assert!(!loaded.iter().any(|s| s.id == "nameless"));
    assert!(!loaded.iter().any(|s| s.id == "no-front-matter"));
    assert_eq!(loaded.len(), builtins().len(), "both bad files are skipped, not merged");
}

#[test]
fn a_missing_directory_yields_no_extra_skills() {
    let missing = Path::new("/nonexistent/hadron-skills-dir-that-does-not-exist");
    let loaded = load_skills(Some(missing), Some(missing));
    assert_eq!(loaded, builtins());
}

#[test]
fn parse_list_value_accepts_bracketed_and_bare_forms() {
    assert_eq!(parse_list_value("[a, b, c]"), vec!["a", "b", "c"]);
    assert_eq!(parse_list_value("a, b, c"), vec!["a", "b", "c"]);
    assert_eq!(parse_list_value("[\"a\", 'b']"), vec!["a", "b"]);
    assert_eq!(parse_list_value(""), Vec::<String>::new());
}

#[test]
fn skills_pair_with_expected_min_mode_and_select_for_target_isolates_segments() {
    use hadron_lattice::{EnergyState, Flavor, Mode, QuarkCard};

    let builtins = builtins();
    let mode_of = |id: &str| builtins.iter().find(|s| s.id == id).unwrap().min_mode;
    assert_eq!(mode_of("brainstorming"), Mode::Ask);
    assert_eq!(mode_of("reviewing-work"), Mode::Ask);
    assert_eq!(mode_of("security-review"), Mode::Ask);
    assert_eq!(mode_of("writing-plans"), Mode::Write);
    assert_eq!(mode_of("executing-plans"), Mode::Write);
    assert_eq!(mode_of("test-driven-development"), Mode::Write);
    assert_eq!(mode_of("release"), Mode::Auto);
    assert_eq!(mode_of("chaos-testing"), Mode::Auto);
    assert_eq!(mode_of("benchmarking"), Mode::Auto);

    let custom_raw = "---\nname: auto-custom\ndescription: needs auto\nmin_mode: auto\n---\n\nBODY.\n";
    let custom = parse_skill_file(custom_raw).expect("parsed");
    assert_eq!(custom.min_mode, Mode::Auto);

    let roster = vec![
        QuarkCard {
            id: QuarkId::new("opus"),
            display_name: Some("Claude".into()),
            motto: None,
            flavor: Flavor::Orchestrator,
            energy: EnergyState::Available,
            provider: String::new(),
            model: String::new(),
            commands: Default::default(),
            energy_limit: None,
            deny_skills: vec![],
            has_forge_tools: false,
        },
        QuarkCard {
            id: QuarkId::new("agy"),
            display_name: Some("Antigravity".into()),
            motto: None,
            flavor: Flavor::Worker,
            energy: EnergyState::Available,
            provider: String::new(),
            model: String::new(),
            commands: Default::default(),
            energy_limit: None,
            deny_skills: vec![],
            has_forge_tools: false,
        },
    ];

    let prompt = "@Claude write a plan for auth\n@Antigravity conduct a security review of auth";
    let m_opus = select_for_target(prompt, &QuarkId::new("opus"), &roster, &builtins).unwrap();
    let m_agy = select_for_target(prompt, &QuarkId::new("agy"), &roster, &builtins).unwrap();
    assert_eq!(m_opus.id, "writing-plans");
    assert_eq!(m_opus.min_mode, Mode::Write);
    assert_eq!(m_agy.id, "security-review");
    assert_eq!(m_agy.min_mode, Mode::Ask);
}

#[test]
fn custom_skill_omitting_triggers_defaults_to_name_and_slash_command() {
    let raw = "---\nname: joke\ndescription: Tell a joke\n---\n\nJOKE PROCEDURE BODY.\n";
    let skill = parse_skill_file(raw).expect("parsed skill");
    assert_eq!(skill.triggers, vec!["joke".to_string(), "/joke".to_string()]);

    let matched = select("/joke", &[skill.clone()]).expect("selects by slash trigger");
    assert_eq!(matched.id, "joke");
    assert_eq!(matched.trigger, "/joke");

    let matched_plain = select("tell a joke", &[skill]).expect("selects by name trigger");
    assert_eq!(matched_plain.id, "joke");
    assert_eq!(matched_plain.trigger, "joke");
}

#[test]
fn select_for_turn_maps_broadcast_brainstorm_to_team_brainstorm_while_honoring_explicit_debate() {
    use hadron_lattice::{EnergyState, Flavor, QuarkCard};
    let builtins = builtins();
    let roster = vec![
        QuarkCard {
            id: QuarkId::new("agy"),
            display_name: Some("Agy".to_string()),
            motto: None,
            flavor: Flavor::Orchestrator,
            energy: EnergyState::Available,
            provider: String::new(),
            model: String::new(),
            commands: Default::default(),
            energy_limit: None,
            deny_skills: vec![],
            has_forge_tools: false,
        },
        QuarkCard {
            id: QuarkId::new("opus"),
            display_name: Some("Opus".to_string()),
            motto: None,
            flavor: Flavor::Worker,
            energy: EnergyState::Available,
            provider: String::new(),
            model: String::new(),
            commands: Default::default(),
            energy_limit: None,
            deny_skills: vec![],
            has_forge_tools: false,
        },
    ];

    // `@team brainstorm` never gets `brainstorming`'s spec-and-plan hard gate (nor
    // `debate`'s ADR gate): it gets the read-only `team-brainstorm` procedure.
    for seat in ["opus", "agy"] {
        let m = select_for_turn(
            "@team Let's brainstorm what you need",
            &QuarkId::new(seat),
            &roster,
            &builtins,
            false,
            true,
        )
        .expect("broadcast brainstorm selects the read-only team procedure");
        assert_eq!(m.id, "team-brainstorm", "seat {seat}");
        assert_eq!(m.min_mode, hadron_lattice::Mode::Ask);
    }
    // Other implementation-gated skills are still suppressed outright on a broadcast.
    assert!(select_for_turn(
        "@team write a plan for the poller",
        &QuarkId::new("opus"),
        &roster,
        &builtins,
        false,
        true,
    )
    .is_none());

    // Explicit `/debate` or `team debate` on `@team` still selects `debate`.
    let m_debate = select_for_turn(
        "@team team debate on database architecture",
        &QuarkId::new("opus"),
        &roster,
        &builtins,
        false,
        true,
    )
    .expect("explicit debate broadcast must select debate");
    assert_eq!(m_debate.id, "debate");

    // Direct non-broadcast orchestrator request still selects `brainstorming`.
    let m_direct = select_for_turn(
        "Let's brainstorm a design for X",
        &QuarkId::new("agy"),
        &roster,
        &builtins,
        false,
        true,
    )
    .expect("direct non-broadcast request selects brainstorming");
    assert_eq!(m_direct.id, "brainstorming");

    // Casual human greeting gets no skill.
    assert!(select_for_turn(
        "thanks!",
        &QuarkId::new("agy"),
        &roster,
        &builtins,
        false,
        true,
    )
    .is_none());
}

#[test]
fn select_matches_whole_words_and_ignores_code_and_gate_handbacks() {
    let builtins = builtins();
    // "released" must not trigger "release".
    assert!(
        select("the lock was not released before timeout", &builtins).is_none(),
        "substring inside 'released' must not match 'release'"
    );
    // Code-fenced or backtick-wrapped triggers must not fire.
    assert!(
        select("fix `release` flag parsing in ```\nwrite a plan\n```", &builtins).is_none(),
        "code-wrapped triggers must not fire"
    );
    // Merge-gate handbacks with pasted test logs must not trigger unrelated skills.
    let handback = format!(
        "@worker {} Nothing was merged.\n\npanicked at: lock was not released; execute project release",
        crate::engine::GATE_HANDBACK_MARKER
    );
    assert!(
        select(&handback, &builtins).is_none(),
        "merge-gate handback must not trigger skills from pasted output"
    );
    // Real whole-word trigger still matches.
    assert_eq!(select("please run release now", &builtins).unwrap().id, "release");
}


#[test]
fn hair_trigger_words_no_longer_select_a_skill() {
    let builtins = builtins();
    for task in [
        "check the update button: it does not show the new release until restart",
        "the debug build is slow on WSL",
        "think about some new AI technology for Hadron",
        "the database migration ran fine",
        "the benchmark numbers look good",
    ] {
        assert_eq!(select(task, &builtins).map(|m| m.id), None, "{task}");
    }
    // The deliberate phrasings still select.
    for (task, id) in [
        ("please run the release now", "release"),
        ("/release v0.34.0", "release"),
        ("debug this panic in the router", "systematic-debugging"),
        ("plan the api migration for sessions", "migration-deprecation"),
        ("run benchmarks on the parser", "benchmarking"),
        ("/using-git-worktrees isolate feature X", "using-git-worktrees"),
        ("create a worktree for the refactor", "using-git-worktrees"),
        ("set up an isolated worktree before coding", "using-git-worktrees"),
    ] {
        assert_eq!(select(task, &builtins).map(|m| m.id).as_deref(), Some(id), "{task}");
    }

    // Bare "git worktree" prose (e.g. Risks/reports) must not hijack executing-plans,
    // and `@self` segment isolation keeps sibling slices from bleeding across targets.
    assert_eq!(
        select("Risks: git worktree is managed by the engine", &builtins).map(|m| m.id),
        None
    );
    let multi_slice_roster = vec![
        hadron_lattice::QuarkCard {
            id: QuarkId::new("cli-agy"),
            display_name: Some("Agy".into()),
            motto: None,
            flavor: hadron_lattice::Flavor::Orchestrator,
            energy: hadron_lattice::EnergyState::Available,
            provider: String::new(),
            model: String::new(),
            commands: Default::default(),
            energy_limit: None,
            deny_skills: vec![],
            has_forge_tools: false,
        },
        hadron_lattice::QuarkCard {
            id: QuarkId::new("acp-agy"),
            display_name: Some("Antigravity".into()),
            motto: None,
            flavor: hadron_lattice::Flavor::Worker,
            energy: hadron_lattice::EnergyState::Available,
            provider: String::new(),
            model: String::new(),
            commands: Default::default(),
            energy_limit: None,
            deny_skills: vec![],
            has_forge_tools: false,
        },
    ];
    let multi_slice = "@Antigravity execute plan .hadron/docs/plans/x.md\n@self create a worktree for spike\nRisks: git worktree already exists";
    assert_eq!(
        select_for_target(multi_slice, &QuarkId::new("acp-agy"), &multi_slice_roster, &builtins)
            .map(|m| m.id)
            .as_deref(),
        Some("executing-plans")
    );
    assert_eq!(
        select_for_target(multi_slice, &QuarkId::new("cli-agy"), &multi_slice_roster, &builtins)
            .map(|m| m.id)
            .as_deref(),
        Some("using-git-worktrees")
    );
}

#[test]
fn an_explicit_skill_beats_prose_and_quotes_the_command() {
    let builtins = builtins();
    let me = QuarkId::new("opus");
    let posture = TurnPosture {
        from_human_directly: true,
        explicit_skill: Some("security-review"),
        ..TurnPosture::default()
    };
    // The prose says "write a plan", which alone selects writing-plans.
    let m = select_for_turn_with_explicit("write a plan for the login form", &me, &[], &builtins, true, posture)
        .expect("explicit skill selected");
    assert_eq!(m.id, "security-review");
    assert_eq!(m.trigger, "/security-review");

    // Even a message that is otherwise a casual greeting runs the command typed.
    let m = select_for_turn_with_explicit("thanks", &me, &[], &builtins, true, posture).unwrap();
    assert_eq!(m.id, "security-review");

    // An unknown explicit id falls back to the prose.
    let unknown = TurnPosture { explicit_skill: Some("no-such-skill"), ..posture };
    let m = select_for_turn_with_explicit("write a plan for X", &me, &[], &builtins, true, unknown).unwrap();
    assert_eq!(m.id, "writing-plans");

    // On a broadcast, an explicit implementation-gated skill is still think-not-do.
    let gated = TurnPosture { explicit_skill: Some("writing-plans"), ..posture };
    assert!(select_for_turn_with_explicit("@team the poller", &me, &[], &builtins, false, gated).is_none());
    let brainstorm = TurnPosture { explicit_skill: Some("brainstorming"), ..posture };
    let m = select_for_turn_with_explicit("@team the poller", &me, &[], &builtins, false, brainstorm).unwrap();
    assert_eq!(m.id, "team-brainstorm");
}

#[test]
fn worker_reply_posture_blocks_prose_triggers_but_preserves_explicit_skill() {
    let builtins = builtins();
    let me = QuarkId::new("orch");
    let worker_reply = TurnPosture {
        from_worker_reply: true,
        ..TurnPosture::default()
    };
    assert!(
        select_for_turn_with_explicit(
            "@orchestrator Done. Fixed security audit and ready for reviewing work or write a plan.",
            &me,
            &[],
            &builtins,
            false,
            worker_reply,
        )
        .is_none()
    );
    let with_explicit = TurnPosture {
        explicit_skill: Some("team-brainstorm"),
        broadcast_fan_in: true,
        from_worker_reply: true,
        ..TurnPosture::default()
    };
    let m = select_for_turn_with_explicit(
        "@orchestrator Done. Fixed security audit.",
        &me,
        &[],
        &builtins,
        false,
        with_explicit,
    )
    .expect("explicit skill still applies on worker reply");
    assert_eq!(m.id, "team-brainstorm");
}

#[test]
fn team_brainstorm_and_grill_me_are_read_only_built_ins() {
    let builtins = builtins();
    for id in ["team-brainstorm", "grill-me"] {
        let s = builtins.iter().find(|s| s.id == id).unwrap_or_else(|| panic!("{id} is built in"));
        assert_eq!(s.min_mode, hadron_lattice::Mode::Ask, "{id}");
        assert!(!is_implementation_gated_skill(id), "{id}");
        assert!(s.body.contains("<HARD-GATE>"), "{id} states its gate");
    }
}

/// Phrases that contradict the Standard Model or the swarm's protocol wherever they
/// appear in a built-in skill: `.hadron/` is untracked, review bases are recorded
/// (not `HEAD~1`), skill selection is engine-driven, and the human is "the human".
#[test]
fn no_built_in_skill_carries_a_known_contradiction() {
    const BANNED: &[&str] = &[
        "Commit design doc to git",
        "Spec written and committed",
        "rev-parse HEAD~1",
        "Before Plan Mode",
        "human partner",
        "Human Partner",
        "Commit skill to git repository",
    ];
    for skill in SKILLS {
        for banned in BANNED {
            assert!(!skill.body.contains(banned), "skill `{}` contains {banned:?}", skill.id);
        }
    }
}

#[test]
fn non_worktree_turn_suppresses_using_git_worktrees_unless_explicit() {
    let builtins = builtins();
    let me = QuarkId::new("opus");
    let default_posture = TurnPosture::default();

    // 1. Overly broad "isolated workspace" trigger removed and suppressed on non-worktree turns.
    assert_eq!(
        select_for_turn_with_explicit(
            "@opus execute Task 1 of .hadron/docs/plans/plan.md (executing-plans) in isolated workspace",
            &me,
            &[],
            &builtins,
            true,
            default_posture,
        )
        .map(|m| m.id)
        .as_deref(),
        Some("executing-plans")
    );

    // 2. Even with "isolated worktree" early in the task, a conflicting workflow suppresses
    //    `using-git-worktrees` and falls through to `executing-plans`.
    assert_eq!(
        select_for_turn_with_explicit(
            "@opus in isolated worktree, execute Task 1 of .hadron/docs/plans/plan.md",
            &me,
            &[],
            &builtins,
            true,
            default_posture,
        )
        .map(|m| m.id)
        .as_deref(),
        Some("executing-plans")
    );

    // 3. Bare "isolated workspace" and worktree negations select no worktree skill.
    assert!(
        select_for_turn_with_explicit(
            "@opus work in your isolated workspace on the parser",
            &me,
            &[],
            &builtins,
            true,
            default_posture,
        )
        .is_none()
    );
    assert!(
        select_for_turn_with_explicit(
            "@opus do not use worktree for this refactor",
            &me,
            &[],
            &builtins,
            true,
            default_posture,
        )
        .is_none()
    );

    // 4. Explicit worktree-creation prompts still select `using-git-worktrees`.
    for prompt in [
        "@opus create a worktree for spike",
        "@opus set up an isolated worktree before coding",
    ] {
        assert_eq!(
            select_for_turn_with_explicit(prompt, &me, &[], &builtins, true, default_posture)
                .map(|m| m.id)
                .as_deref(),
            Some("using-git-worktrees"),
            "{prompt}"
        );
    }

    // 5. Explicit `/using-git-worktrees` (via prose command or `explicit_skill`) overrides non-worktree suppression.
    assert_eq!(
        select_for_turn_with_explicit(
            "@opus /using-git-worktrees on .hadron/docs/plans/plan.md",
            &me,
            &[],
            &builtins,
            true,
            default_posture,
        )
        .map(|m| m.id)
        .as_deref(),
        Some("using-git-worktrees")
    );
    let explicit_posture = TurnPosture {
        explicit_skill: Some("using-git-worktrees"),
        ..TurnPosture::default()
    };
    assert_eq!(
        select_for_turn_with_explicit(
            "@opus execute Task 1 of .hadron/docs/plans/plan.md",
            &me,
            &[],
            &builtins,
            true,
            explicit_posture,
        )
        .map(|m| m.id)
        .as_deref(),
        Some("using-git-worktrees")
    );
}

/// The index must be true on both kinds of turn: it rides the cache-stable prefix, so
/// it cannot change with the selection — instead it names the section a selected skill
/// arrives in (`render`'s header) and says what its absence means.
#[test]
fn index_header_is_truthful_whether_or_not_a_skill_is_selected() {
    let skills = builtins();
    let idx = index(&skills);
    assert!(!idx.contains("hands you a starting one below"), "{idx}");
    assert!(idx.contains("if it has none, the engine selected none"), "{idx}");

    // None: a task with no trigger selects nothing, so no section appears.
    assert!(select("say hello to the team", &skills).is_none());

    // Some: the selected skill arrives under exactly the heading the index names.
    let m = select("write a plan for the parser", &skills).expect("writing-plans triggers");
    let rendered = render(&m, &QuarkId::new("me"), &Handoff::default(), false);
    assert!(idx.contains("`# Skill for this turn`"));
    assert!(rendered.contains(&format!("# Skill for this turn: {}", m.id)), "{rendered}");
}

#[test]
fn slash_triggers_do_not_misfire_inside_paths_or_compound_words() {
    let mut skills = builtins();
    skills.push(ResolvedSkill {
        id: "evolve".into(),
        triggers: vec!["/evolve".into()],
        body: "Evolve body".into(),
        description: Some("Autonomous evolution".into()),
        tools: vec![],
        min_mode: Mode::Write,
    });
    let me = QuarkId::new("cli-agy");

    // Path / slash-joined / file-extension / hyphenated tokens must NEVER misfire slash triggers.
    for non_trigger in [
        "check recent commits/release tags and open tasks",
        "inspect docs/release notes and .github/workflows/release.yml",
        "compare src/release/mod.rs and /release-notes",
        "open ./debate or a-b/debate or /debate.md",
        "check ~/evolve and docs/evolve/history.md",
        "see foo/using-git-worktrees and /using-git-worktrees.md",
    ] {
        assert_eq!(
            select(non_trigger, &skills).map(|m| m.id),
            None,
            "path/compound prose must not select a skill: {non_trigger}"
        );
    }

    assert!(
        !has_explicit_worktree_skill("see foo/using-git-worktrees and /using-git-worktrees.md", None, None),
        "path-embedded /using-git-worktrees must not count as explicit"
    );
    assert!(
        has_explicit_worktree_skill("please run /using-git-worktrees for this spike", None, None),
        "standalone /using-git-worktrees must still count as explicit"
    );

    // Settled debate mentioning path-like `./debate` or `/debate.md` must keep suppressing debate.
    assert_eq!(
        select_for_turn_with_explicit(
            "Debate settled: see ./debate and /debate.md for background, now implement parser",
            &me,
            &[],
            &skills,
            true,
            TurnPosture::default(),
        )
        .map(|m| m.id),
        None
    );

    // Standalone slash invocations (with punctuation, parens, sentence-ending period, or args) still match.
    for (task, expected) in [
        ("/release v0.34.0", "release"),
        ("Please run /release.", "release"),
        ("Ready (/release) now", "release"),
        ("Let's /evolve: run for 2h", "evolve"),
        ("/debate revisit architecture", "debate"),
    ] {
        assert_eq!(
            select(task, &skills).map(|m| m.id).as_deref(),
            Some(expected),
            "standalone slash command should match: {task}"
        );
    }
}
