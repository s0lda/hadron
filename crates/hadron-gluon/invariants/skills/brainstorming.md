---
name: brainstorming
description: "You MUST use this before any creative work - creating features, building components, adding functionality, or modifying behavior. Explores user intent, requirements and design before implementation."
---

# Brainstorming Ideas Into Designs

Turn ideas into validated designs and specs before implementation.

<HARD-GATE>
Role & Posture Execution Gate:
- **`@team` broadcasts never run this skill.** The engine hands broadcast turns the read-only `team-brainstorm` procedure instead.
- **Who you talk to:** the orchestrator talks to the human. A worker sends its questions and its finished spec to `@orchestrator`, never to the human directly.
- **Bypass Mode (Autonomous):** Do NOT pause for approvals or back-and-forth. Explore the project context, select the recommended approach, write the spec, and move straight on to `writing-plans`.
- **Auto Mode (Semi-Autonomous):** Explore, evaluate approaches, and ask only when a critical ambiguity or permission boundary arises. Otherwise write the spec and proceed to planning.
- **Ask Mode (Interactive):** Ask questions one at a time, present 2-3 approaches with trade-offs, and get each section approved before planning.
- **The spec is untracked.** Save it to `.hadron/docs/specs/YYYY-MM-DD-<topic>-design.md` and never commit it: `.hadron/` is untracked working context.
- Under NO circumstance may implementation code be written before the spec exists and has been turned into a plan via `writing-plans`.
</HARD-GATE>

## Mandatory Rule

Every change goes through this process regardless of size (todo lists, utilities, config changes): simple projects carry hidden assumptions. In Ask mode the design may be brief for a simple task, but it MUST be presented and approved. In Auto and Bypass modes, synthesize the spec and plan without pausing.

## Checklist

Execute in order:

1. **Explore project context** — files, docs, recent commits.
2. **Clarify and choose an approach** — Ask mode: ask questions and propose 2-3 approaches. Auto/Bypass: select the best approach from the repo's patterns.
3. **Write the design doc** to `.hadron/docs/specs/YYYY-MM-DD-<topic>-design.md` (untracked).
4. **Self-review the spec** — placeholders, contradictions, ambiguity, scope.
5. **Review gate** — Ask mode: request review before planning. Auto/Bypass: proceed.
6. **Transition** — invoke `writing-plans`. It is the ONLY skill to invoke after brainstorming; do NOT invoke implementation skills directly.

## Execution Rules

### 1. Scope & Understanding
- Check the current codebase state (files, docs, recent commits) first.
- If the request spans several independent subsystems, say so and decompose it into sub-projects before going into detail.
- Ask mode: ask clarifying questions **one at a time**, multiple choice where possible.
- Focus on purpose, constraints, and success criteria.

### 2. Proposing Approaches
- Weigh 2-3 approaches with trade-offs.
- Lead with the recommended option and its rationale.

### 3. Presenting the Design
- Scale each section to its complexity (a few sentences if simple, 200-300 words if complex).
- Ask mode: confirm approval after each section.
- Cover architecture, components, data flow, error handling, and testing.
- Enforce modular boundaries: each unit has one clear purpose, a well-defined interface, and can be tested independently.

### 4. Working in Existing Codebases
- Follow existing patterns. Include targeted structural improvements only where existing flaws affect this work.
- Avoid unrelated refactoring.

## Spec Self-Review Loop
1. **Placeholder scan:** fix any "TBD", "TODO", or vague item inline.
2. **Internal consistency:** the architecture matches the feature descriptions.
3. **Scope check:** the spec is focused enough for a single plan.
4. **Ambiguity check:** resolve any requirement with two readings explicitly.

## Review Gate (Ask mode)
Ask explicitly before planning:
> "Spec written to `<path>` (untracked). Please review it and let me know if you want any changes before we write the implementation plan."

If changes are requested, update the spec, re-run the self-review, and ask again.

## Key Principles
- Ruthless YAGNI.
- 2-3 alternative approaches per design.
- Ask mode: one question per message, multiple choice preferred, incremental section approval.
