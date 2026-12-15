use hadron_lattice::{Mode, QuarkCard, QuarkId};

use super::parse::{front_matter_value, split_front_matter};
use super::ResolvedSkill;

/// The skill a turn is in, and the phrase that decided it.
///
/// A turn is in exactly ONE phase — you are writing a plan or executing one, never
/// both — so this is an `Option<Match>`, not a `Vec`. Handing a quark the
/// plan-writing and plan-executing procedures together is how you get a plan that
/// half-implements itself.
///
/// Owns its data (rather than borrowing from the `skills` slice `select` was given)
/// so a caller can pass a freshly-built, short-lived `Vec<ResolvedSkill>` (e.g.
/// `&skills::builtins()`) without fighting the borrow checker to keep it alive
/// through a later `render` call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Match {
    pub id: String,
    pub body: String,
    /// The trigger phrase that matched, quoted back to the quark so a misfire is
    /// visible and debuggable rather than a mysterious extra section in the prompt.
    pub trigger: String,
    /// Minimum permission mode required to execute this skill.
    pub min_mode: Mode,
}

fn is_slash_left_path_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'/' | b'-' | b'~' | b'\\')
}

fn is_slash_right_path_boundary_violation(h: &[u8], end: usize) -> bool {
    if end >= h.len() {
        return false;
    }
    let next = h[end];
    next.is_ascii_alphanumeric()
        || matches!(next, b'_' | b'-' | b'/')
        || (next == b'.' && h.get(end + 1).is_some_and(|n| n.is_ascii_alphanumeric()))
}

/// Find the earliest standalone slash-command trigger occurrence (`"/release"`, `"/evolve"`,
/// `"/debate"`, `"/using-git-worktrees"`, etc.) inside `haystack` (both lowercase).
///
/// Rejects path and compound-word collisions such as `"commits/release"`, `"docs/release"`,
/// `".github/workflows/release.yml"`, `"./debate"`, `"a-b/debate"`, `"/debate.md"`, and
/// `"/release-notes"`, while preserving genuine invocations like `"/release v0.34.0"`,
/// `"Let's /evolve:"`, `"Run /release."`, and `"(/release)"`.
fn find_slash_trigger(haystack: &str, needle: &str) -> Option<usize> {
    if needle.is_empty() || !needle.starts_with('/') {
        return None;
    }
    let h = haystack.as_bytes();
    let mut start = 0;
    while let Some(rel) = haystack[start..].find(needle) {
        let pos = start + rel;
        let end = pos + needle.len();
        let left_ok = pos == 0 || !is_slash_left_path_char(h[pos - 1]);
        let right_ok = !is_slash_right_path_boundary_violation(h, end);
        if left_ok && right_ok {
            return Some(pos);
        }
        start = pos + 1;
        while start < haystack.len() && !haystack.is_char_boundary(start) {
            start += 1;
        }
    }
    None
}

/// Find the earliest whole-word occurrence of `needle` inside `haystack` (both lowercase).
///
/// Prevents substring misfires such as `"released"` matching the `"release"` skill trigger,
/// routes slash-prefixed triggers (like `"/release"` or `"/joke"`) through
/// [`find_slash_trigger`], and prevents non-path prose triggers (like `"debate"`) from
/// matching inside file paths (`"./debate"`, `"a-b/debate"`, `"/debate.md"`).
fn find_whole_word(haystack: &str, needle: &str) -> Option<usize> {
    if needle.is_empty() {
        return None;
    }
    if needle.starts_with('/') {
        return find_slash_trigger(haystack, needle);
    }
    let h = haystack.as_bytes();
    let n = needle.as_bytes();
    let is_word = |b: u8| b.is_ascii_alphanumeric() || b == b'_';
    let need_left = is_word(n[0]);
    let need_right = is_word(n[n.len() - 1]);
    let is_path_trigger = needle.contains('/');
    let mut start = 0;
    while let Some(rel) = haystack[start..].find(needle) {
        let pos = start + rel;
        let end = pos + needle.len();
        let left_ok = !need_left || pos == 0 || !is_word(h[pos - 1]);
        let right_ok = !need_right || end == h.len() || !is_word(h[end]);
        let path_segment_collision = if is_path_trigger {
            false
        } else {
            let preceded_by_path_sep = pos > 0
                && (h[pos - 1] == b'\\'
                    || (h[pos - 1] == b'/' && pos >= 2 && is_slash_left_path_char(h[pos - 2])));
            let followed_by_path_or_ext = end < h.len()
                && (matches!(h[end], b'/' | b'\\')
                    || (h[end] == b'.'
                        && h.get(end + 1).is_some_and(|b| b.is_ascii_alphanumeric())));
            preceded_by_path_sep || followed_by_path_or_ext
        };
        if left_ok && right_ok && !path_segment_collision {
            return Some(pos);
        }
        start = pos + 1;
        while start < haystack.len() && !haystack.is_char_boundary(start) {
            start += 1;
        }
    }
    None
}

/// Pick the skill for a task, or `None` — which leaves the prompt exactly as it was.
///
/// **Earliest-mentioned action wins.** "Write a plan for X, then have someone review
/// it" is a plan-writing turn: the verb aimed at *this* quark comes first, and the
/// review is what happens next, to somebody else. Ties break by declaration order in
/// `skills`, so the choice is total and deterministic.
///
/// Code blocks/backticks are stripped before matching and triggers match on whole-word
/// boundaries so pasted compiler/panic logs (e.g. `"released"`) never misfire a skill.
pub fn select(task: &str, skills: &[ResolvedSkill]) -> Option<Match> {
    // Merge-gate handbacks embed raw test/compiler logs that can mention arbitrary words
    // ("release", "plan", "benchmark"); never misfire a skill from pasted gate output.
    if task.contains(crate::engine::GATE_HANDBACK_MARKER) {
        return None;
    }
    let clean = crate::router::strip_markdown_code(task);
    let lower = clean.to_lowercase();

    let (_, skill, trigger) = skills
        .iter()
        .filter_map(|skill| {
            skill
                .triggers
                .iter()
                .filter_map(|t| find_whole_word(&lower, t.as_str()).map(|at| (at, t.clone())))
                .min()
                .map(|(at, trigger)| (at, skill, trigger))
        })
        .min_by_key(|(at, _, _)| *at)?;

    Some(Match {
        id: skill.id.clone(),
        body: skill.body.clone(),
        trigger,
        min_mode: skill.min_mode,
    })
}

/// Skills whose procedure mandates authoring specs, plans, or code changes and therefore
/// directly contradicts a read-only `@team` broadcast or casual conversational prompt.
pub fn is_implementation_gated_skill(skill_id: &str) -> bool {
    matches!(
        skill_id,
        "brainstorming"
            | "writing-plans"
            | "executing-plans"
            | "subagent-driven-development"
            | "test-driven-development"
            | "finishing-a-development-branch"
            | "using-git-worktrees"
    )
}

/// Pick the skill for `target` within `task` from its prose alone — no explicit
/// skill, not a fan-in. See [`select_for_turn_with_explicit`] for the posture rules.
pub fn select_for_turn(
    task: &str,
    target: &QuarkId,
    roster: &[QuarkCard],
    skills: &[ResolvedSkill],
    named_specifically: bool,
    from_human_directly: bool,
) -> Option<Match> {
    select_for_turn_with_explicit(
        task,
        target,
        roster,
        skills,
        named_specifically,
        TurnPosture { from_human_directly, ..TurnPosture::default() },
    )
}

/// The facts about a turn, beyond its text, that decide which skill it may run.
/// Resolved by the engine from the field (`Engine::turn_posture`), never by the model.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TurnPosture<'a> {
    /// The driving event was written by the human.
    pub from_human_directly: bool,
    /// The skill the human explicitly requested (`Event::skill`, stamped by a skill
    /// slash command). Selected deterministically, ahead of any prose trigger.
    pub explicit_skill: Option<&'a str>,
    /// The orchestrator is synthesizing worker replies to a `@team` broadcast: the
    /// turn inherits the broadcast's think-not-do posture, so the workers' audit
    /// prose ("brainstorm", "write a plan") cannot select an implementation skill.
    pub broadcast_fan_in: bool,
    /// The orchestrator is handling a reply/report from another quark (`Actor::Quark(sender)`
    /// where `sender != target`). Worker completion prose (e.g. `"security audit"`,
    /// `"reviewing work"`) must not select a skill unless `explicit_skill` is set.
    pub from_worker_reply: bool,
}

/// Whether the caller explicitly requested `/using-git-worktrees` (either via
/// `explicit_skill` or an unquoted `/using-git-worktrees` command in the task or
/// driving message body).
pub fn has_explicit_worktree_skill(
    task: &str,
    trigger_body: Option<&str>,
    explicit_skill: Option<&str>,
) -> bool {
    if explicit_skill.is_some_and(|s| s.eq_ignore_ascii_case("using-git-worktrees")) {
        return true;
    }
    let contains_cmd = |text: &str| {
        let lower = crate::router::strip_markdown_code(text).to_ascii_lowercase();
        find_slash_trigger(&lower, "/using-git-worktrees").is_some()
    };
    contains_cmd(task) || trigger_body.is_some_and(contains_cmd)
}

/// Returns `true` when `target`'s slice is a non-worktree workflow turn (plan
/// execution/writing, code review, debugging, read-only research, negation, or
/// general work without an explicit worktree-provisioning request).
///
/// SSOT shared by [`select_for_turn_with_explicit`] and `crate::eval` so
/// prose mentions of worktrees/workspaces never hijack non-worktree turns.
pub fn is_non_worktree_turn(task: &str, target: &QuarkId, roster: &[QuarkCard]) -> bool {
    let segment = crate::router::extract_target_segment(task, target, roster);
    let scope = if segment.trim().is_empty() {
        task
    } else {
        segment.as_str()
    };
    let lower = crate::router::strip_markdown_code(scope).to_ascii_lowercase();
    let conflicting_workflow = [
        "executing-plans",
        "writing-plans",
        "reviewing-work",
        "requesting-code-review",
        "systematic-debugging",
        "read-only",
        "do not edit",
        "do not use worktree",
        "do not use a worktree",
        "no worktree",
        "execute the plan",
        "execute this plan",
        "execute plan",
        "implement the plan",
    ]
    .iter()
    .any(|marker| lower.contains(marker))
        || (lower.contains("execute ")
            && lower.contains("task ")
            && lower.contains(".hadron/docs/plans/"));
    if conflicting_workflow {
        return true;
    }
    let requests_worktree = [
        "use worktree",
        "create worktree",
        "create a worktree",
        "isolated worktree",
        "new worktree",
    ]
    .iter()
    .any(|kw| lower.contains(kw));
    !requests_worktree
}

/// Whether the caller explicitly requested `/debate` or `/team-debate` (either via
/// `explicit_skill` or an unquoted slash command in the task text).
fn has_explicit_debate_skill(task: &str, explicit_skill: Option<&str>) -> bool {
    if explicit_skill.is_some_and(|s| s.eq_ignore_ascii_case("debate")) {
        return true;
    }
    let lower = crate::router::strip_markdown_code(task).to_ascii_lowercase();
    find_slash_trigger(&lower, "/debate").is_some()
        || find_slash_trigger(&lower, "/team-debate").is_some()
}

/// Returns `true` when `target`'s slice is a settled-debate handoff (e.g. Chamber's
/// `/settle` output `⚖️ **Debate Settled**: ...` or `"debate is settled"`), where
/// mentioning `"debate"` refers to the already-concluded discussion and must not
/// hijack the execution/planning turn with the read-only `debate` skill.
fn is_settled_debate_turn(task: &str, target: &QuarkId, roster: &[QuarkCard]) -> bool {
    let segment = crate::router::extract_target_segment(task, target, roster);
    let scope = if segment.trim().is_empty() {
        task
    } else {
        segment.as_str()
    };
    let lower = crate::router::strip_markdown_code(scope).to_ascii_lowercase();
    [
        "debate settled",
        "debate is settled",
        "debate has been settled",
        "debate was settled",
        "settled the debate",
        "settled debate",
    ]
    .iter()
    .any(|marker| lower.contains(marker))
}

/// [`select_for_turn`] with the engine-resolved [`TurnPosture`].
///
/// Order of precedence:
/// 1. `explicit_skill`, when it names a skill in `skills` — the human typed the command.
/// 2. Worker replies to the orchestrator (`from_worker_reply`) receive no prose-matched skill.
/// 3. Casual human greetings receive no skill.
/// 4. Prose triggers ([`select_for_target`]), suppressing `using-git-worktrees` when
///    [`is_non_worktree_turn`] is true without an explicit `/using-git-worktrees`, and
///    suppressing read-only `debate` on settled-debate handoffs (e.g. `/settle`) without
///    an explicit `/debate`.
///
/// On a broadcast or broadcast fan-in, implementation-gated skills are suppressed
/// whichever way they were reached — except that `brainstorming` becomes the read-only
/// `team-brainstorm` procedure when that skill is available, so "@team let's
/// brainstorm" gets an ideation procedure instead of none.
pub fn select_for_turn_with_explicit(
    task: &str,
    target: &QuarkId,
    roster: &[QuarkCard],
    skills: &[ResolvedSkill],
    _named_specifically: bool,
    posture: TurnPosture<'_>,
) -> Option<Match> {
    let think_not_do = posture.broadcast_fan_in || crate::router::is_broadcast_turn(task);
    let matched = match posture
        .explicit_skill
        .and_then(|id| skills.iter().find(|s| s.id.eq_ignore_ascii_case(id)))
    {
        Some(skill) => Match {
            id: skill.id.clone(),
            body: skill.body.clone(),
            trigger: format!("/{}", skill.id),
            min_mode: skill.min_mode,
        },
        None => {
            if posture.from_worker_reply {
                return None;
            }
            if posture.from_human_directly && hadron_lattice::is_conversational_human_turn(task) {
                return None;
            }
            let suppress_worktree = !has_explicit_worktree_skill(task, None, posture.explicit_skill)
                && is_non_worktree_turn(task, target, roster);
            let suppress_debate = !has_explicit_debate_skill(task, posture.explicit_skill)
                && is_settled_debate_turn(task, target, roster);
            if suppress_worktree || suppress_debate {
                let filtered: Vec<ResolvedSkill> = skills
                    .iter()
                    .filter(|s| {
                        !(suppress_worktree && s.id.eq_ignore_ascii_case("using-git-worktrees"))
                            && !(suppress_debate && s.id.eq_ignore_ascii_case("debate"))
                    })
                    .cloned()
                    .collect();
                select_for_target(task, target, roster, &filtered)?
            } else {
                select_for_target(task, target, roster, skills)?
            }
        }
    };
    if !think_not_do || !is_implementation_gated_skill(&matched.id) {
        return Some(matched);
    }
    if matched.id != "brainstorming" {
        return None;
    }
    skills.iter().find(|s| s.id == "team-brainstorm").map(|s| Match {
        id: s.id.clone(),
        body: s.body.clone(),
        trigger: matched.trigger,
        min_mode: s.min_mode,
    })
}

/// Pick the skill for `target` within `task`: when `task` addresses multiple quarks,
/// evaluates only the segment addressed to `target` (via [`crate::router::extract_target_segment`])
/// so a skill trigger aimed at `@quark1` never bleeds into `@quark2`'s turn.
pub fn select_for_target(
    task: &str,
    target: &QuarkId,
    roster: &[QuarkCard],
    skills: &[ResolvedSkill],
) -> Option<Match> {
    let segment = crate::router::extract_target_segment(task, target, roster);
    if !segment.trim().is_empty() {
        select(&segment, skills)
    } else {
        select(task, skills)
    }
}

/// Who can take the next step, computed by the engine from the live roster — not
/// guessed by the model.
///
/// The whole "another quark tests it" property rests on this being *true at dispatch
/// time*: a disabled seat keeps its roster card (`disable-is-not-unseat`), so naming
/// it as a reviewer would route the work into a void that answers with a gluon
/// warning and nothing else.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Handoff {
    /// Quarks that can actually take a turn right now: enabled, not depleted, not you.
    pub peers: Vec<QuarkId>,
    /// The `author:` recorded inside the plan file this task names, read off disk.
    /// `Some` only when the task actually points at a plan that exists.
    pub plan_author: Option<QuarkId>,
    /// Hub-and-spoke: this quark is a worker and an enabled orchestrator exists, so
    /// it reports to `@orchestrator` and *recommends* a peer rather than addressing
    /// one — the prompt's addressing rules forbid worker-to-worker dispatch.
    pub report_via_orchestrator: bool,
}

/// The path of a plan file named in the task, if any — the hook that lets the engine
/// check a *fact* (who wrote it) instead of trusting the turn to admit it.
///
pub fn plan_ref(task: &str) -> Option<String> {
    task.split(|c: char| c.is_whitespace() || c == '(' || c == ')' || c == '[' || c == ']' || c == '<' || c == '>' || c == '"' || c == '\'' || c == '`')
        .map(|tok| {
            let trimmed = tok.trim_matches(|c: char| !c.is_ascii_alphanumeric() && c != '/' && c != '.' && c != '-' && c != '_' && c != ':');
            let clean = trimmed.strip_prefix("file://").or_else(|| trimmed.strip_prefix("file:")).unwrap_or(trimmed);
            clean.trim_matches(|c: char| !c.is_ascii_alphanumeric() && c != '/' && c != '.' && c != '-' && c != '_')
        })
        .find_map(|tok| {
            if let Some(idx) = tok.find("plans/") {
                let after = &tok[idx + "plans/".len()..];
                if after.is_empty() {
                    return None;
                }
                if after.ends_with(".md") {
                    return Some(tok.to_string());
                }
                if after.contains('.') {
                    return None;
                }
                if tok.ends_with('/') {
                    Some(format!("{}master.md", tok))
                } else {
                    Some(format!("{}/master.md", tok))
                }
            } else {
                None
            }
        })
}

/// Finds a research document reference (`.hadron/docs/research/…` or `docs/research/…`) in a task string.
pub fn research_ref(task: &str) -> Option<String> {
    task.split(|c: char| c.is_whitespace() || c == '(' || c == ')' || c == '[' || c == ']' || c == '<' || c == '>' || c == '"' || c == '\'' || c == '`')
        .map(|tok| {
            let trimmed = tok.trim_matches(|c: char| !c.is_ascii_alphanumeric() && c != '/' && c != '.' && c != '-' && c != '_' && c != ':');
            let clean = trimmed.strip_prefix("file://").or_else(|| trimmed.strip_prefix("file:")).unwrap_or(trimmed);
            clean.trim_matches(|c: char| !c.is_ascii_alphanumeric() && c != '/' && c != '.' && c != '-' && c != '_')
        })
        .find_map(|tok| {
            if let Some(idx) = tok.find("research/") {
                let after = &tok[idx + "research/".len()..];
                if after.is_empty() {
                    return None;
                }
                if after.ends_with(".md") {
                    return Some(tok.to_string());
                }
                if after.contains('.') {
                    return None;
                }
                if tok.ends_with('/') {
                    Some(format!("{}index.md", tok))
                } else {
                    Some(format!("{}/index.md", tok))
                }
            } else {
                None
            }
        })
}

/// The `author:` line from a plan's YAML front-matter.
///
/// Only the leading `---` block is honoured: an `author:` mentioned in the prose of a
/// plan is discussion, not provenance, and must not be able to reassign authorship.
pub fn plan_author(markdown: &str) -> Option<QuarkId> {
    let (front, _) = split_front_matter(markdown);
    front_matter_value(front?, "author").map(QuarkId::new)
}

/// The `description:` line from a skill's YAML front-matter — the one-liner that goes in
/// the always-on index. Absent front-matter yields `None` rather than a guess.
pub fn description(body: &str) -> Option<&str> {
    let (front, _) = split_front_matter(body);
    front_matter_value(front?, "description")
}

/// The always-on skill index: one line per skill, injected every turn so a quark always
/// knows the full set of procedures available to it and can invoke the right one as the
/// work crosses phases. This is hadron's analog of the Superpowers `using-superpowers`
/// bootstrap (the SessionStart hook), which does not exist over ACP.
///
/// The header is static on purpose — it rides the cache-stable prefix, so it must not
/// vary with whether [`select`] matched. It therefore states the rule both ways
/// instead of claiming a starting skill is always handed over (most turns get none).
pub fn index(skills: &[ResolvedSkill]) -> String {
    let mut out = String::from(
        "\n# Your skills\n\n\
         These are your built-in procedures. If this prompt has a `# Skill for this turn` \
         section, that is your starting one; if it has none, the engine selected none — \
         pick the one that fits from this index. Invoke any of the others yourself as the \
         work crosses into its kind (a bug while you execute → systematic-debugging; work \
         done → requesting-code-review).\n\n",
    );
    for s in skills {
        out.push_str(&format!("- **{}** — {}\n", s.id, s.description.as_deref().unwrap_or("")));
    }
    out
}

/// Render the selected skill into the working-protocol block: the procedure, who is
/// actually available to take the next step, and — when the engine can prove it — the
/// refusal to let a quark verify its own plan.
///
/// `include_body` is `true` for every quark that actually has a matched skill this turn
/// (both resident/ACP and one-shot/CLI get the full body now, in full, right here —
/// see [`index`] for the always-on menu the rest of the library is known by). `false`
/// names the skill without inlining its body, for a caller that only wants the pointer.
///
/// Takes no `skills` slice: [`Match`] already owns the resolved id/body ([`select`]
/// cloned them out of the slice it was given), so there is nothing left to look up.
pub fn render(m: &Match, self_id: &QuarkId, handoff: &Handoff, include_body: bool) -> String {
    let mut out = String::new();

    let procedure = if include_body {
        format!("\n\n{}\n", m.body.trim())
    } else {
        "\nSee the skill index above for what this procedure covers.\n".to_string()
    };
    out.push_str(&format!(
        "\n# Skill for this turn: {id}\n\n\
         The engine selected this procedure because your task says \"{trigger}\". It is \
         part of your working protocol for this turn — not a suggestion, and not \
         optional. If it is the wrong procedure for what you were actually asked, say so \
         in your report instead of half-following it.\n{procedure}",
        id = m.id,
        trigger = m.trigger,
    ));

    // Who can take the next step. A named peer is a handoff; "@<quark-id>" is a wish.
    // Hub-and-Spoke workers (`report_via_orchestrator == true`) cannot dispatch peers directly,
    // so omit the peer-delegation listing to avoid contradicting worker addressing rules.
    if !handoff.report_via_orchestrator {
        out.push_str("\n## Who can take the next step\n\n");
        if handoff.peers.is_empty() {
            out.push_str(
                "**Nobody. You are the only quark that can take a turn right now** — every \
                 other seat is disabled, depleted, or absent. Do the work, and say plainly in \
                 your report that it has NOT been independently reviewed and by whom it still \
                 should be. Do not invent a reviewer: a line addressed to a disabled quark \
                 excites nobody and the work stops dead in the field.\n",
            );
        } else {
            let named = handoff
                .peers
                .iter()
                .map(|p| format!("`@{}`", p.as_str()))
                .collect::<Vec<_>>()
                .join(", ");
            out.push_str(&format!(
                "These quarks can take a turn right now: {named}. They are enabled and not \
                 depleted — the engine checked at dispatch, so a line starting with one of \
                 these names will actually reach them.\n\n\
                 Hand the next step to one of them **by name**, and say what you want checked. \
                 Do not carry the whole cycle yourself: the failure this swarm keeps repeating \
                 is one quark writing, executing, and grading its own work, and reporting it \
                 green.\n"
            ));
        }
    }

    // The one thing here the engine can *prove*: who wrote the plan.
    if let Some(author) = &handoff.plan_author {
        if author == self_id {
            out.push_str(&format!(
                "\n## Separation of duties — you wrote this plan\n\n\
                 **The plan you were handed records `author: {a}`, which is you.** You may \
                 not be both its author and the quark who verifies it: you would be \
                 checking it against the same assumptions that produced it, which is how a \
                 mechanism gets reported as working on the day it is written and turns out \
                 never to have been wired.\n\n",
                a = author.as_str(),
            ));
            if handoff.peers.is_empty() {
                out.push_str(
                    "No peer is available to take it, so proceed — but report explicitly \
                     that this work was written and verified by the same quark, and is \
                     therefore unreviewed.\n",
                );
            } else if handoff.report_via_orchestrator {
                let named = handoff
                    .peers
                    .iter()
                    .map(|p| format!("`@{}`", p.as_str()))
                    .collect::<Vec<_>>()
                    .join(", ");
                out.push_str(&format!(
                    "Ask `@orchestrator` to hand the verification to an eligible peer ({named}) \
                     and say what they should check.\n",
                ));
            } else {
                out.push_str(
                    "Hand the verification to one of the peers named above, by name, and \
                     tell them what to check.\n",
                );
            }
        } else {
            out.push_str(&format!(
                "\n## Provenance\n\nThis plan was written by `@{a}`, not by you — so you are \
                 an independent pair of eyes on it, which is the point. If it turns out to be \
                 wrong about the code, say so and hand it back to `@{a}` rather than quietly \
                 working around it.\n",
                a = author.as_str(),
            ));
        }
    }

    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::skills::builtins;

    #[test]
    fn settled_debate_suppresses_readonly_debate_skill_hijack() {
        let skills = builtins();
        let orch = QuarkId::new("cli-agy");
        let posture = TurnPosture {
            from_human_directly: true,
            ..TurnPosture::default()
        };

        // Exact Chamber `/settle` output must NOT inject read-only `debate`.
        let settle_msg = "@orchestrator ⚖️ **Debate Settled**: Proceed with Recommendation A (standalone CLI wedge).\n\n\
            Architectural Decision Record saved to `.hadron/docs/adr/2026-12-07-cli-wedge.md`.\n\
            Proceed with `/brainstorm` or `/writing-plans` when ready to plan implementation.";
        assert_eq!(
            select_for_turn_with_explicit(settle_msg, &orch, &[], &skills, true, posture)
                .map(|m| m.id),
            None,
            "Chamber /settle output must not trigger read-only debate skill"
        );

        // Plain prose "debate is settled" execution handoff must NOT trigger `debate`.
        assert_eq!(
            select_for_turn_with_explicit(
                "@orchestrator The debate is settled — implement the CLI flags now.",
                &orch,
                &[],
                &skills,
                true,
                posture,
            )
            .map(|m| m.id),
            None
        );

        // Settled-debate handoff that asks to write a plan should fall through to `writing-plans`.
        assert_eq!(
            select_for_turn_with_explicit(
                "⚖️ **Debate Settled**: Adopt SQLite. Please write a plan for the migration.",
                &orch,
                &[],
                &skills,
                true,
                posture,
            )
            .map(|m| m.id)
            .as_deref(),
            Some("writing-plans")
        );
    }

    #[test]
    fn genuine_and_explicit_debate_prompts_still_select_debate() {
        let skills = builtins();
        let orch = QuarkId::new("cli-agy");
        let posture = TurnPosture {
            from_human_directly: true,
            ..TurnPosture::default()
        };

        // Genuine debate prompt still selects `debate`.
        assert_eq!(
            select_for_turn_with_explicit(
                "@orchestrator Let's debate SQLite vs sled for metadata storage.",
                &orch,
                &[],
                &skills,
                true,
                posture,
            )
            .map(|m| m.id)
            .as_deref(),
            Some("debate")
        );

        // Backticked "debate settled" inside a genuine debate prompt does not suppress `debate`.
        assert_eq!(
            select_for_turn_with_explicit(
                "@orchestrator Let's debate whether the `debate settled` banner needs a timestamp.",
                &orch,
                &[],
                &skills,
                true,
                posture,
            )
            .map(|m| m.id)
            .as_deref(),
            Some("debate")
        );

        // Explicit `Event.skill = Some("debate")` always selects `debate`.
        let explicit_posture = TurnPosture {
            from_human_directly: true,
            explicit_skill: Some("debate"),
            ..TurnPosture::default()
        };
        assert_eq!(
            select_for_turn_with_explicit(
                "Revisit the debate settled yesterday",
                &orch,
                &[],
                &skills,
                true,
                explicit_posture,
            )
            .map(|m| m.id)
            .as_deref(),
            Some("debate")
        );

        // Explicit inline `/debate` command overrides settled-debate suppression.
        assert_eq!(
            select_for_turn_with_explicit(
                "/debate revisit the debate settled yesterday",
                &orch,
                &[],
                &skills,
                true,
                posture,
            )
            .map(|m| m.id)
            .as_deref(),
            Some("debate")
        );
    }
}
