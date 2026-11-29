---
name: using-superpowers
description: How skills reach you — the engine picks the first; take the next from the index
---

<SUBAGENT-STOP>
If you were dispatched as a subagent to execute a specific task, ignore this skill.
</SUBAGENT-STOP>

## How skills reach you

- **The engine picks the starting skill.** It reads the task (or the skill a slash command stamped on it) and injects that procedure under "Skill for this turn". You do not choose whether to follow it.
- **You pick up the next one.** When the work crosses into another kind (a bug mid-execution → `systematic-debugging`; work done → `requesting-code-review`), follow that skill from the skill index too.
- **Wrong skill?** Say so in your report instead of half-following it.

## Skill selection order

Process skills govern the approach and take precedence over domain skills:
- Designing a feature or spec → `brainstorming` (on a `@team` broadcast, `team-brainstorm`, which is read-only).
- Investigating a bug or failure → `systematic-debugging`.

## Red-flag rationalizations

- "This is just a simple question" → check whether a skill applies first.
- "The skill is overkill" → follow the procedure anyway.
- "I know what this skill says without reading it" → read the skill text you were given.

## Priority

`Invariants (always.md / Standard Model)` > `Human chat instructions` > `Skills` > `Default behavior`.
Skip a skill's workflow only when the human explicitly tells you to.
