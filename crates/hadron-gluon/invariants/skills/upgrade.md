---
name: upgrade
description: Audit and safely upgrade project dependencies by semver risk tier (auto-apply non-breaking updates behind tests; plan breaking major updates before opt-in)
---

# Safe Dependency & Security Upgrade (`/upgrade`)

Audit project dependencies across detected ecosystems, classify updates by semver breaking risk, safely apply non-breaking/security updates behind the repository's real verification gate, and surface breaking major upgrades as structured migration plans unless explicitly targeted.

## Invocation Modes

- **Default (`/upgrade`)**: Audit all dependencies, apply **Tier 1 (safe)** updates on the current worktree branch behind the repo's full build + test gate, and report **Tier 2 (breaking)** and **Tier 3 (pinned)** candidates without mutating them.
- **Check-Only (`/upgrade --check`)**: Strictly read-only audit; produce the 3-tier dependency & security report without editing manifests or lockfiles.
- **Targeted / Breaking Opt-In (`/upgrade <pkg>` or `/upgrade --major <pkg>`)**: Read upstream release notes and breaking changes for `<pkg>`, migrate callers safely, run the full verification gate (including cross-platform/headless checks if present), and request peer review before landing.

## Procedure

### 1. Detect Ecosystem & Record Baseline (Rule 5)
- Detect active package manifests (`Cargo.toml`, `package.json`, `pyproject.toml`/`requirements*.txt`, `go.mod`, etc.).
- Before changing any dependency, record the project's baseline build/test gate result.

### 2. Inspect Latest Versions & Security Advisories
- Check outdated versions and known CVEs/advisories using available ecosystem tooling (`cargo update --dry-run`, `cargo outdated`, `cargo audit`, `npm outdated`, `npm audit`, `pip list --outdated`, `go list -m -u all`, or official registry/GitHub release metadata).
- For git-pinned dependencies, compare the locked revision against upstream `main`/latest release tag to measure commit lag and new capabilities.

### 3. Classify into Three Risk Tiers
- **Tier 1 — Safe (Patch / Semver-Compatible Minor / Non-Breaking Security Fixes)**:
  - Apply lockfile/manifest bump on the isolated worktree branch.
  - Run the repository's **full** build and test gate (never a filtered subset).
  - If any test, lint, or cross-target check regresses and is not a trivial lockfile adjustment, **revert that bump** and reclassify it into Tier 2 with the observed failure.
- **Tier 2 — Breaking (Major Version / `0.x` Minor Bump / Transitive API Break)**:
  - **Never auto-apply** during bare `/upgrade`.
  - Read upstream release notes / `Breaking Changes`, estimate blast radius across the repo, and output a concrete upgrade plan (or execute only when explicitly invoked via `/upgrade <pkg>` / `/upgrade --major <pkg>`).
- **Tier 3 — Intentional Exact (`=`) or Git Pins**:
  - Report version/commit lag and notable upstream features or advisories without silently unpinning constraints that exist for compatibility or reproducibility.

### 4. Security & Supply-Chain Guardrails (Rule 7)
- Only resolve packages from official registries or explicitly configured upstream repositories already trusted by the project.
- Never bypass lockfile verification or ignore critical security advisories without documenting them explicitly.

### 5. Output Contract
- **Tiered Dependency Report**: Grouped table of Tier 1 (applied or ready), Tier 2 (breaking — planned/deferred), Tier 3 (pinned), and any security advisories.
- **Applied Upgrades & Evidence**: Exact manifest/lockfile changes and the real gate command + summary result (Rule 6).
- **Deferred Breaking Upgrades**: Concise next step (`/upgrade --major <pkg>`) with estimated blast radius.
