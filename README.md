<div align="center">

<img src="assets/hadron_app_icon.png" alt="Hadron" width="88" />

# Hadron

**Isolated git worktrees, OS sandboxing, and an automated Merge Gate for parallel AI coding agents.**

[![License](https://img.shields.io/badge/License-Apache_2.0-blue.svg)](LICENSE)
[![Rust](https://img.shields.io/badge/Rust-1.100%2B-orange.svg)](Cargo.toml)
[![GUI](https://img.shields.io/badge/GUI-GPUI-purple.svg)](https://zed.dev)
[![Protocol](https://img.shields.io/badge/Protocol-ACP-green.svg)](https://agentclientprotocol.com)

<br />

<img src="assets/demo.gif" alt="Hadron desktop workspace" width="900" />

</div>

---

## The Problem

Running multiple AI coding agents on the same repository usually breaks in two ways: agents overwrite each other's files in a shared working tree, and untested edits land directly on your active branch.

Hadron is a Rust workspace (`hadron` desktop GUI in GPUI, `hadron-gluon` daemon, and `hadron-forge-mcp` tool server) that coordinates multiple agents over a plain append-only log (`.hadron/field.jsonl`) while keeping every edit isolated until it passes a Merge Gate.

## How a Turn Works

1. **Isolated git worktree per agent:** Each agent works on its own branch inside `.hadron/trees/<id>`, never in your main checkout.
2. **Native OS sandboxing:** Agent processes are confined to their worktree via Bubblewrap on Linux/WSL, Apple Seatbelt on macOS, or PowerShell/Job Object containment on Windows.
3. **Hash-verified AST edits:** ACP agents use `hadron-forge-mcp`, which addresses Tree-Sitter AST blocks by `blake3` hash instead of line numbers, rejecting stale edits rather than silently clobbering changes.
4. **Fail-closed Merge Gate:** Before any commit reaches `main`, `hadron-gluon` rebases the branch onto `main`, runs static secret and invariant diff auditing (`RedTeamAuditor`, `InvariantLinter`, and optional `.hadron/rules.json`), and executes affected workspace tests. Failed gates stay off `main` with structured diagnostics.

See the [Engineering Deep-Dive](docs/architecture/engineering-deep-dive.md) for architecture details, crate boundaries, and standalone setups.

---

## Quick Start

### 1. Install Prebuilt Binaries (Recommended)

**Linux & macOS:**
```bash
curl -fsSL https://raw.githubusercontent.com/s0lda/hadron/main/install.sh | sh
```
Installs `hadron`, `hadron-gluon`, and `hadron-forge-mcp` into `~/.local/bin` after verifying SHA-256 checksums.

**Windows (PowerShell):**
```powershell
irm https://raw.githubusercontent.com/s0lda/hadron/main/install.ps1 | iex
```
Installs into `$env:LOCALAPPDATA\Programs\Hadron` with SHA-256 verification and PATH setup.

<details>
<summary>Build from source (requires Rust 1.100+)</summary>

Source builds require Rust `1.100+` (`gpui-macros 0.3.0` uses `str::trim_prefix`, stabilized in 1.100).

```bash
cargo install --locked --git https://github.com/s0lda/hadron.git hadron
```

For headless Linux servers or CI runners without Vulkan/X11/Wayland, install the CLI/daemon/MCP binaries without GPUI:

```bash
cargo install --locked --git https://github.com/s0lda/hadron.git hadron --no-default-features
```

</details>

### 2. Run in Any Git Repository

```bash
cd ~/dev/my-project
hadron init     # initializes .hadron/ and detects local CLI/ACP agents and API keys
hadron          # launches the desktop workspace and spawns hadron-gluon
```

Or run headlessly from the terminal or CI (waking a running `hadron-gluon` over RPC, with optional `--wait`, `--timeout <secs>`, `--repo <path>`, and `--json`):

```bash
hadron run --wait "Add unit tests for the request parser"
hadron ci --plan .hadron/docs/plans/<plan>.md --wait --timeout 600 --json
```

---

## Use Standalone Without Switching Workspaces

You do not need to adopt the desktop app to use Hadron's core guards.

### Diff & Invariant Auditing in CI or Git Hooks

Run fail-closed secret scanning, built-in invariant checks, and repo-specific `.hadron/rules.json` rules against any branch, staged diff, or working tree without starting a daemon or compiling your project (via either `hadron` or `hadron-gluon`):

```bash
hadron hook install --all --strict  # install managed pre-commit & pre-push audit hooks
hadron hook status --json           # inspect installed hook state without clobbering user hooks
hadron rules init rust              # seed .hadron/rules.json (rust|typescript|python|general)
hadron rules list                   # inspect active repo gate rules (--json supported)
hadron rules validate               # verify schema and regexes fail-closed
hadron rules test --path src/lib.rs --line "todo!()"  # dry-run rules against a line or --file
hadron audit-diff --staged --liveness  # pre-commit audit + Rule 1 unwired-symbol liveness check
hadron audit-diff --working-tree    # audit uncommitted tracked & untracked edits locally
hadron audit-diff --commit HEAD     # audit a single commit (--first-parent patch)
hadron audit-diff --base main --format github --strict  # GitHub Actions annotations
hadron audit-diff --base main --format sarif            # SARIF 2.1.0 for code scanning
hadron audit-diff --base main --format json             # structured JSON report
```

`hadron-gluon hook`, `hadron-gluon rules`, and `hadron-gluon audit-diff` share the exact same parser, flags, and exit codes: `0` clean (or non-blocking warnings only, unless `--strict`), `1` blocking finding (or warnings under `--strict`), `2` CLI usage error, `3` git diff or audit unavailable.

### Content-Addressed AST Editing via MCP

Attach `hadron-forge-mcp` to Claude Code, Cursor, or any stdio MCP client to give agents `blake3` edit-by-hash, Tree-Sitter/LSP caller lookup, and root-jailed file tools:

```bash
hadron-forge-mcp /path/to/repo
```

Copy-paste MCP client configurations and CI examples are in [Engineering Deep-Dive](docs/architecture/engineering-deep-dive.md).

### Headless Swarm MCP, CLI Versions & Trajectory Evaluation

```bash
hadron eval --recent 5           # compute gate pass rates and reliability stats from field.jsonl (or `hadron-gluon eval`)
hadron cli status --json         # concurrently probe installed vs. latest CLI quark binary versions (`hadron cli update <id|all>`)
hadron mcp                       # expose swarm status and dispatch over stdio MCP (or `hadron-gluon --mcp`)
```

---

## Supported Agents & Transports

Hadron mixes providers in the same workspace via pluggable adapters:

- **ACP (Agent Client Protocol):** Resident agent processes (such as Claude Code or other ACP-compatible agents) with session reuse and attached `hadron-forge-mcp` tools.
- **OpenAI-Compatible & Local HTTP:** OpenAI, Anthropic, OpenRouter, Ollama, LM Studio, and vLLM.
- **Coding CLIs & PTYs:** Local CLI agents wrapped over stdio, plus interactive PTY terminals alongside agents.

---

## Documentation

| Topic | Links |
| :--- | :--- |
| **Engineering Deep-Dive & Standalone Setup** | [Engineering Deep-Dive](docs/architecture/engineering-deep-dive.md) |
| **Architecture & Event Loop** | [Decoupled Architecture](docs/architecture/decoupled-architecture.md) · [System Diagrams](docs/architecture/system-diagrams.md) |
| **AST Edit-by-Hash & Forge Tools** | [Edit-by-Hash](docs/forge/edit-by-hash.md) · [Power Tools](docs/forge/power-tools.md) |
| **Commands & Shortcuts** | [Commands Reference](docs/commands.md) |
| **Building & Worktrees** | [Building from Source](docs/development/building-from-source.md) · [Git Worktrees](docs/development/git-worktree-usage.md) |
| **Glossary & Release History** | [Vocabulary](docs/concepts/vocabulary.md) · [Changelog](docs/CHANGELOG.md) |

---

## License & Community

- **License:** [Apache-2.0](LICENSE)
- **Contributing:** [CONTRIBUTING.md](.github/CONTRIBUTING.md)
- **Security:** [SECURITY.md](.github/SECURITY.md)
- **Code of Conduct:** [CODE_OF_CONDUCT.md](.github/CODE_OF_CONDUCT.md)
