# Hadron Architecture Deep-Dive and Standalone Wedges

This document describes three self-contained mechanisms in Hadron, citing the exact crates, modules, flags, and config schemas in this repository:

1. Content-addressed AST editing via `blake3` and `tree-sitter` (`hadron-forge`).
2. Git worktree isolation, native OS process sandboxing, and the fail-closed merge gate (`hadron-gluon` and `hadron-gatekeeper`).
3. How to adopt `hadron-forge-mcp` and `hadron audit-diff` / `hadron rules` / `hadron eval` / `hadron mcp` (also exposed on `hadron-gluon`) inside existing editors, git hooks, or CI without switching desktop workspaces.

---

## 1. AST Edit-by-Hash (`blake3` + `tree-sitter`)

Traditional line-based patches (`old_line..new_line`) break when concurrent edits shift line offsets, and whole-file rewrites silently clobber changes made by another developer or agent. `hadron-forge` replaces line targeting with compare-and-swap (CAS) edits keyed on content hashes of parsed AST items.

### Parsing and Block Hashing

* **Language dispatch** (`crates/hadron-forge/src/lang.rs`, `lang_for_path` / `Lang`): maps extensions to 13 `tree-sitter`-indexed languages (`Rust`, `Python`, `TypeScript`, `Go`, `C`, `Cpp`, `Java`, `CSharp`, `JavaScript`, `Ruby`, `Php`, `Html`, `Css`), plus `Sql` and `Opaque` (`.toml`, `.json`, `.yaml`, `.md`, and other text files).
* **Top-level block extraction** (`crates/hadron-forge/src/block.rs`, `parse_blocks_lang`):
  * For the 13 `tree-sitter` languages, `parse_blocks_lang` walks the root node's children and maps top-level declarations (`Function`, `Struct`, `Enum`, `Impl`, `Trait`, `Class`, `Element`, `Rule`) into `Block` records containing `kind`, `name`, 1-based `start_line`/`end_line`, byte range (`byte_start..byte_end`), and `hash`.
  * For `Lang::Sql` and `Lang::Opaque`, `parse_opaque_chunks` splits content on blank lines into `BlockKind::Chunk` spans (`lines A-B`).
  * `short_hash` computes the `blake3` digest of the exact block text and truncates it to `HASH_LEN = 8` hex characters (32 bits). `annotate_lang` renders these as `[Hash: <8-hex>] <kind> <name> (lines A–B)`.

### Compare-and-Swap Enforcement and Transactions

* **Block-level CAS** (`crates/hadron-forge/src/edit.rs`, `apply_edit_lang`): takes a `HashedEdit { target_hash, new_text }`, re-parses the current file on disk, and filters blocks matching `target_hash`:
  * **1 match**: splices `new_text` at `[byte_start..byte_end]` and returns `EditOutcome::Applied`.
  * **0 matches**: returns `EditOutcome::Rejected` (`"stale hash ...: no current block matches (modified or removed) — pull and retry"`).
  * **>1 matches** (e.g. byte-identical blocks): returns `EditOutcome::Rejected` (`"ambiguous hash ..."`), refusing to guess which copy to rewrite.
* **Path-jailed execution** (`crates/hadron-forge/src/file.rs`, `apply_block_edit`): resolves every target path through `resolve_jailed_path_for_write`, which rejects `..` components, canonicalizes the longest existing ancestor to defeat symlink escapes outside `Root` (or explicitly granted `ExternalRoot`s), rejects `Lang::Opaque` with `ForgeError::NotHashable` for AST block edits, and writes via `hadron_lattice::json_store::write_text_atomic`.
* **Whole-file CAS and multi-file atomic batches**:
  * `write_file_cas` and `delete_file_cas` (`crates/hadron-forge/src/file.rs`) verify `expected_hash` via SSOT `cas_hash_matches` (`crates/hadron-forge/src/block.rs`), accepting either the canonical 8-hex `short_hash` or the full 64-hex `blake3` digest (and rejecting empty strings or partial prefixes) before writing or removing.
  * `hadron_forge_batch_edit` (`crates/hadron-forge-mcp/src/tools/edit.rs`) combines `TreeGuard::watch_file` (`crates/hadron-forge/src/tree_guard.rs`) and `BatchEditTransaction::validate_and_apply` (`crates/hadron-forge/src/transaction.rs`) using the same SSOT `cas_digest_matches` matcher across all operations before writing and rolling back prior backups if any file fails validation or I/O.

---

## 2. Isolated Worktrees, Native OS Sandboxing, and Fail-Closed Merge Gate

### Per-Agent Git Worktrees

`crates/hadron-gluon/src/worktree.rs` isolates concurrent agents at the git worktree level so neither the user's primary checkout nor sibling agents share a working tree:

* Worktrees live under `<repo>/.hadron/trees/<quark_id>` (gitignored so they never dirty `git status`), keeping one stable path per agent seat.
* Each assignment checks out a fresh ULID-named branch `quark/<id>/<assignment-ulid>` from `default_branch(repo_root)`.
* Hadron never runs `git reset --hard` across assignments; unlanded commits remain on their branch refs, and `reclaim` inspects surviving dirty worktrees on startup without deleting uncommitted work.

### Cross-Platform Process Sandboxing

`crates/hadron-gatekeeper/src/sandbox.rs` and `crates/hadron-gatekeeper/src/windows.rs` wrap agent command execution according to `SandboxPlatform` (detected via `detect_sandbox_platform_for_path`, including Windows WSL UNC paths targeting Linux inside the distro):

* **Linux and WSL (`SandboxPlatform::LinuxBwrap`)**: invokes `/usr/bin/bwrap` with read-only binds for system directories (`/usr`, `/bin`, `/sbin`, `/lib`, `/lib64`, `/lib32`, `/run`, `/etc`, `/opt`) and language toolchains, read-only bind for `<repo>/.hadron`, read-write binds restricted to the agent's worktree, `<repo>/.git`, `<repo>/target`, and `SANDBOX_RW_HADRON_SUBDIRS` (`nucleus`, `docs`, `skills`, `preons`, `live`, `evidence`, `clipboard`, `cache`, `screenshots`), `--die-with-parent`, and `--unshare-net` when `unshare_net` is requested or `SandboxMode::Strict` is active.
* **macOS (`SandboxPlatform::MacOsSeatbelt`)**: invokes `sandbox-exec -p <profile>` generated by `build_macos_sandbox_profile`, starting from `(deny default)`, permitting reads, confining `file-write*` to the worktree, `.git`, `SANDBOX_RW_HADRON_SUBDIRS`, `target`, temp paths, and device nodes, and adding `(deny network*)` in strict/unshared mode.
* **Windows (`SandboxPlatform::WindowsHarness`)**: invokes `powershell.exe -NoProfile -NonInteractive -ExecutionPolicy Bypass -Command <script>` (`build_windows_sandbox_script`, escaping native arguments with `escape_powershell_native_arg`) to lock `Set-Location` to the worktree, scrub sensitive environment variable prefixes (`AWS_`, `GITHUB_`, `ANTHROPIC_`, `OPENAI_`, `SSH_`, `TOKEN`, `SECRET`, `PASSWORD`), null-route proxy variables in strict mode, and support Win32 Job Objects (`create_confined_job_object` in `windows.rs` with `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE` and optional `JOB_OBJECT_LIMIT_JOB_MEMORY`).

### Fail-Closed Merge Gate Pipeline

The gate splits pure policy (`hadron-gatekeeper`) from git and Cargo execution (`hadron-gluon`):

1. **Pure decision table** (`crates/hadron-gatekeeper/src/merge.rs`, `merge_decision`): rejects landing with `BlockReason` if the branch is the default branch (`BranchIsDefault`), has zero commits ahead (`NoCommits`), has uncommitted changes (`DirtyWorktree`), failed tests (`TestsFailed`), or lacks approval (`NotApproved`).
2. **Pre-gate sync and static diff audit** (`crates/hadron-gluon/src/engine/merge.rs`, `Engine::run_pre_gate`):
   * Acquires a concurrency permit (`gate_semaphore`) and rebases the worktree branch onto `base` (`runner.sync`, invoking `ast_healer::heal_rebase_conflicts` on conflict before aborting cleanly with `git rebase --abort`).
   * Before invoking Cargo, runs `audit_branch_diff` (`crates/hadron-gluon/src/merge.rs`) -> `hadron_gatekeeper::audit_diff_text_for_repo`, which fails closed (`DiffAudit::Unavailable`) if `base` or `head` fails `is_safe_git_ref` or if `git diff` errors:
     * **Declarative project rules** (`crates/hadron-lattice/src/gate_rules.rs`): loads `<repo>/.hadron/rules.json` (`ProjectRulesFile`, `schema_version: 1`), compiling regex rules (`RegexBuilder` size-bounded in `InvariantLinter::add_project_rules`). Malformed rules or empty patterns fail closed.
     * **`RedTeamAuditor`** (`crates/hadron-gatekeeper/src/red_team.rs`): scans added lines in `git diff <base>...HEAD --`; `Critical` or `High` findings (credential leaks, command injection, path traversal, unsafe patterns, error suppression) reject the gate (`AuditVerdict::Rejected`).
     * **`InvariantLinter`** (`crates/hadron-gatekeeper/src/invariant_linter.rs`): checks built-in structural invariants and `.hadron/rules.json` patterns (`RuleSeverity::Block` rejects; `RuleSeverity::Warn` attaches non-blocking advisories).
3. **Transitive affected-crate test slicing** (`crates/hadron-gluon/src/merge.rs`, `detect_affected_runner` -> `crates/hadron-forge/src/ast_blast_radius.rs`, `resolve_affected_workspace_crates`):
   * Parses `[workspace] members` and each member's `Cargo.toml` dependencies in memory without spawning `cargo`.
   * Computes `direct ∪ downstream` transitive dependents for changed files and runs `cargo test -p <crate>...` when a strict subset of workspace members is affected.
   * Fails closed to `cargo test --workspace` on any `Cargo.toml`, `Cargo.lock`, `.cargo/`, `.github/`, non-member file, unreadable manifest, or full-workspace closure.
4. **Landing** (`crates/hadron-gluon/src/merge.rs`, `land`): re-runs `audit_pre_land_diff` (in case `base` moved during tests), rebases in the worktree if needed, clears `Cargo.lock`-only working-tree drift on the parent repo (`discard_local_lockfile_drift`), and lands with `git merge --ff-only` in the default `MergeStrategy::FastForward` mode (`Squash` and `GitHubPr` are also implemented).

---

## 3. Standalone Drop-In Wedges (Zero Workspace Switch)

Installing the `hadron` package puts all three sibling binaries (`hadron`, `hadron-gluon`, `hadron-forge-mcp`) into `~/.local/bin` (Linux/macOS via `install.sh`) or `$env:LOCALAPPDATA\Programs\Hadron` (Windows via `install.ps1`), or into Cargo's bin directory:

```bash
# Prebuilt binaries (Linux / macOS)
curl -fsSL https://raw.githubusercontent.com/s0lda/hadron/main/install.sh | sh

# Or build from source (requires Rust 1.100+)
cargo install --locked --git https://github.com/s0lda/hadron.git hadron
```

You can use the MCP server and the diff auditor independently in any repository without opening the desktop app.

### Wedge A: `hadron-forge-mcp` in Claude Code, Cursor, or Any MCP Client

`hadron-forge-mcp` is a stdio MCP server (`crates/hadron-forge-mcp/src/lib.rs`):

```text
hadron-forge-mcp [<project_root>] [<nucleus_dir>] [--external-root <dir>] [--external-root-rw <dir>] [--skill <name>]
```

* `<project_root>`: defaults to the current working directory; all file/AST/exec tools are jailed here.
* `<nucleus_dir>`: optional second positional overriding the knowledge directory.
* `--external-root <dir>` / `--external-root-rw <dir>`: grant read-only or read-write access to one extra directory outside `<project_root>` (missing directories are dropped and fail closed).
* `--skill <name>`: optional `ToolFilter::from_skill` profile filter.

Key AST/CAS tools exposed by default (`crates/hadron-forge-mcp/src/tools/edit.rs`): `hadron_forge_read_blocks`, `hadron_forge_edit`, `hadron_forge_write_file`, `hadron_forge_batch_edit`, `hadron_forge_create_file`, and `hadron_forge_delete_file`.

**Claude Code (`.mcp.json` in repo root) or Cursor (`.cursor/mcp.json`):**

```json
{
  "mcpServers": {
    "hadron-forge": {
      "command": "hadron-forge-mcp",
      "args": ["."]
    }
  }
}
```

Or register via Claude Code CLI:

```bash
claude mcp add hadron-forge -- hadron-forge-mcp "$(pwd)"
```

### Wedge B: `hadron hook` / `hadron audit-diff` / `hadron rules` / `hadron eval` / `hadron mcp` (and `hadron-gluon`) in Git Hooks and CI

`hadron` (`crates/hadron-chamber/src/launcher.rs`) forwards `hook`, `audit-diff`, `rules`, `eval`, and `mcp` directly to `hadron_gluon::cli::{run_hook_cli, run_audit_diff_cli, run_rules_cli, run_eval_cli}` and `hadron_gluon::mcp_bridge::run_stdio` (`crates/hadron-gluon/src/{cli,hooks,mcp_bridge}.rs`), so both `hadron` and `hadron-gluon` execute the exact same parser, `RedTeamAuditor` + `InvariantLinter` + `.hadron/rules.json` + optional Rule 1 `liveness` engine (`hadron_gatekeeper::audit_diff_report_for_repo`), managed git hook installer, stdio MCP bridge, and exit codes:

```text
usage: hadron audit-diff [[--base <ref>] [--head <ref>] | --staged | --cached | --working-tree | --commit <rev>]
                         [--format <markdown|json|github|sarif>] [--json] [--strict]
                         [--liveness] [--repo <path>]
# (equivalently: `hadron-gluon audit-diff ...`)
```

* `--base <ref>`: base ref to diff against via `<base>...HEAD` (or `<base>...<head>` when `--head <ref>` is supplied; defaults to the repository default branch via `default_branch`). Must satisfy `is_safe_git_ref` (no leading `-`/`/`/`\`, no `..`, no `:`, no whitespace or control characters). Mutually exclusive with `--staged`/`--cached`, `--working-tree`, and `--commit`.
* `--head <ref>`: audit `<base>...<ref>` (`DiffScope::Range`) instead of `<base>...HEAD` (used by managed `pre-push` hooks to audit each pushed ref without relying on `HEAD`). Must satisfy `is_safe_git_ref` and is mutually exclusive with `--staged`/`--cached`, `--working-tree`, and `--commit`.
* `--staged` / `--cached`: audit only staged changes (`git diff --cached --`) for `pre-commit` hooks.
* `--working-tree`: audit uncommitted tracked changes (`git diff HEAD --`, or `git diff --` on an unborn `HEAD`) and untracked non-ignored files (`git ls-files --others --exclude-standard -z`, skipping symlinks, binaries, and oversized files).
* `--commit <rev>`: audit a single commit (`git show --format= --patch --first-parent <rev> --`). Must satisfy `is_safe_git_ref` and is mutually exclusive with `--base`, `--staged`/`--cached`, and `--working-tree`.
* `--format <markdown|json|github|sarif>` (and `--json` shorthand): emit human-readable Markdown (default), structured JSON (`DiffAuditReport`), GitHub Actions `::error`/`::warning` workflow annotations, or SARIF 2.1.0 JSON (`hadron` driver, `error`/`warning` levels, redacted finding descriptions).
* `--strict`: fail with exit code `1` when non-blocking `warn` rules or `--liveness` advisories trigger.
* `--liveness`: opt-in Rule 1 liveness scan (`hadron_gatekeeper::liveness::audit_diff_liveness`, mirrored by `include_liveness: true` in `hadron_forge_audit_diff`), resolving git `--show-toplevel` to detect newly added unwired or re-export-only symbols across the whole repository.
* `--repo <path>`: repository or worktree path (defaults to current directory).
* **Exit codes**:
  * `0` — clean, or clean with non-blocking `warn` advisories when `--strict` is not set.
  * `1` — rejected by `RedTeamAuditor`, `InvariantLinter`, a blocking `.hadron/rules.json` rule, or warnings under `--strict`.
  * `2` — CLI usage error, conflicting scope flags, or unsafe `--base`/`--head`/`--commit` ref.
  * `3` — diff could not be computed (fail-closed).

**Manage and dry-run `.hadron/rules.json` and trajectory evaluation from the CLI (`crates/hadron-lattice/src/gate_rules.rs`, `crates/hadron-gluon/src/eval/mod.rs`):**

```bash
hadron rules init rust                                  # seed starter preset: rust | typescript | python | general (--force to overwrite)
hadron rules list                                       # inspect active rules (--json for machine output)
hadron rules validate                                   # validate schema_version, rule IDs, and compiled regexes fail-closed
hadron rules test --path src/lib.rs --line "todo!()"    # dry-run rules against a sample added line (--strict, --json supported)
hadron rules test --file src/app.ts --strict            # dry-run rules against a file on disk (optional --path override)
hadron eval --recent 5                                  # evaluate field.jsonl trajectory metrics (`--baseline`, `--json`)
hadron eval --trend 5                                   # compare latest N sessions with per-session summary & latest-vs-previous deltas (`--json`)
# Also available as `hadron-gluon rules ...` and `hadron-gluon eval ...`
```

**Managed git hooks (`crates/hadron-gluon/src/hooks.rs` — preserves existing user hooks via marker-delimited post-shebang blocks; `pre-push` audits every non-delete stdin ref and restores stdin via POSIX here-doc for downstream hooks; also manageable from Chamber `Settings > Gate Rules` or `/hook`):**

```bash
hadron hook install --all --strict   # install managed pre-commit & pre-push audit hooks (--force for non-shell hooks)
hadron hook status --json            # inspect installed hook state, mode, and path
hadron hook uninstall --all          # strip Hadron's managed block and restore user hooks byte-for-byte
# Also available as `hadron-gluon hook ...`
```

**GitHub Actions step with inline PR annotations or SARIF 2.1.0 upload (requires full history or `fetch-depth: 0` so `<base>...HEAD` resolves):**

```yaml
- name: Audit branch diff (PR annotations)
  run: hadron audit-diff --base origin/main --format github --strict

- name: Audit commit and export SARIF 2.1.0
  run: hadron audit-diff --commit "${{ github.sha }}" --format sarif > hadron.sarif
```

**Custom `.hadron/rules.json` schema (`crates/hadron-lattice/src/gate_rules.rs`):**

```json
{
  "schema_version": 1,
  "rules": [
    {
      "id": "no-dbg-macro",
      "name": "No leftover dbg! macro",
      "enabled": true,
      "pattern": "\\bdbg!\\(",
      "path_globs": ["crates/**/*.rs"],
      "skip_tests": true,
      "severity": "block",
      "message": "Remove dbg!() before merging"
    }
  ]
}
```
