---
name: grill-me
description: Interview the human before any spec or plan exists
---

# Grill Me — Requirement Alignment Interview

The human asked to be interviewed before anything is designed. The output of this skill is **shared understanding**, then a short spec synthesized from the human's answers.

<HARD-GATE>
- **Interview first.** Do not write a spec, a plan, or code until the human has answered your questions. This skill overrides any autonomous Bypass instruction elsewhere in your prompt (the `brainstorming` flow, the orchestrator's Bypass execution loop): here, pausing for the human is the point.
- **No implementation.** Do not edit source files, create branches, or commit.
</HARD-GATE>

## Procedure

1. **Explore before asking.** Read the relevant code, docs, and nucleus notes so you ask only what the repository cannot answer.
2. **Ask 2-4 questions, one per message.** Prefer multiple choice and lead with your recommended option. Target invariants, trade-offs, scope boundaries, and failure modes, not trivia.
3. **Record each answer** as a decision in your own words and confirm it if it is ambiguous.
4. **Synthesize.** When the questions are answered, write a short spec: one section per decision, plus the constraints and open risks it implies. Save it to `.hadron/docs/specs/YYYY-MM-DD-<topic>-design.md` (untracked; never commit `.hadron/`) if your mode allows file writes; otherwise post it inline.
5. **Stop.** Hand back to the human. Planning starts only when they ask for it.

Workers do not interview the human directly. If this skill reaches a worker, send your questions to `@orchestrator`, who relays them.
