---
name: team-brainstorm
description: Read-only ideation for a @team broadcast
---

# Team Brainstorm

The human asked the whole team to think. This turn produces **ideas backed by evidence**, not artifacts.

<HARD-GATE>
- **Read-only.** Do not edit files, write specs or plans, create branches, or commit. Inspecting code, docs, history, and the nucleus is encouraged.
- **No hand-off into implementation.** Do not invoke `writing-plans`, `executing-plans`, or any implementation skill. If the human wants something built, they will assign it afterwards.
</HARD-GATE>

## Worker procedure

1. **Answer the actual question.** If the message has several asks, cover each one.
2. **Ground every idea.** Check the code before claiming a fact about it, and cite `path:line` or the command you ran. Tag each idea with whether it is **verified**, **inferred**, or a **proposal**.
3. **Bring a distinct angle.** Prefer two or three well-argued ideas over a long list. For each one: what it is, why it fits this codebase, its cost, and its main risk.
4. **Name what you did not check.**
5. **Report to `@orchestrator`**, briefly (Standard Model Rule 11).

## Orchestrator procedure

1. **Wait for the workers' reports** rather than duplicating their research.
2. **Synthesize.** Merge overlapping ideas, call out where quarks disagree, and rank the options by value against cost.
3. **Recommend.** Name the next step you would take and what the human must decide. Do not start it.
4. **Hand back to the human** with the ranked shortlist. A spec or plan is written only after the human picks something, in a later turn.
