# 🕹️ Hadron Chat Commands

Hadron provides an interactive suite of `/slash` commands directly inside the Chamber chat interface. Commands can be invoked at the beginning of any line (and are ignored inside markdown code fences). All command executions (including `/clear` session resets) are recorded directly into the Event Log audit trail.

---

## 🧭 Swarm Mission & Autonomous Execution

| Command | Syntax | Description | Example |
| :--- | :--- | :--- | :--- |
| `/goal` | `/goal <objective>` | Synthesize an end-to-end swarm mission, author a structured plan in `.hadron/docs/plans/`, and fan out tasks across worker Quarks. | `/goal Build user auth with JWT` |
| `/research` | `/research <topic>` | Conduct in-depth research across the codebase or web, synthesising findings into a structured document in `.hadron/docs/research/`. | `/research memory lifecycle and compaction` |
| `/loop` | `/loop [count] <objective>` | Execute an iterative evaluation loop until completion criteria are met or count expires. | `/loop 5 fix compiler errors` |
| `/schedule` | `/schedule [list\|add\|remove\|run\|skip\|enable\|disable\|settings]` | List, add, remove, run, skip, enable, disable, or open Settings for recurring scheduled tasks (`.hadron/schedules/`). | `/schedule add daily-sec @daily Run security audit` |
| `/absorb` | `/absorb [options]` | Scan foreign assistant folders (`.agents/`, `.claude/`, `CLAUDE.md`, `.cursor/`, `.windsurf/`, `.kimi/`, `.superpowers/`) and distill memories, skills, invariants, and plans into `.hadron/`. | `/absorb` |
| `/dream` | `/dream` | Trigger an immediate idle workspace maintenance cycle (Nucleus orphan, dead-link, duplicate-slug & `usage.json` cold-note audit, plus worktree hygiene); also runs automatically hourly while idle. | `/dream` |
| `/scout` | `/scout <prompt>` | Run zero-footprint, read-only workspace keyword and path search (skipping symlinks, binaries, `.hadron`/`.git`/`target`, and files `>512 KiB`; returns top 25 scored matches). | `/scout find all references to IntentLockTable` |

---

## 🛠️ Workflow & Skill Invocations

Skill commands post a message carrying canonical triggers so the Gluon engine automatically attaches the appropriate procedural skill to the dispatched Quark turn.

| Command | Syntax | Description | Example |
| :--- | :--- | :--- | :--- |
| `/brainstorm` | `/brainstorm [@Quark] <prompt>` | Explore user intent, requirements, and design before any code. | `/brainstorm @Quark the new menu` |
| `/team-brainstorm` | `/team-brainstorm <prompt>` | Kick off multi-agent brainstorming with the whole team. | `/team-brainstorm new LSP architecture` |
| `/debate` | `/debate [@Quark] <topic>` | Debate an architectural question or trade-off without code changes (read-only discourse). | `/debate @Quark SQLite vs sled` |
| `/team-debate` | `/team-debate <topic>` | Kick off multi-quark dialectic debate on architectural trade-offs. | `/team-debate microservices vs monolith` |
| `/settle` (alias `/adr`) | `/settle <verdict>` | Settle an ongoing debate, recording an Architectural Decision Record in `.hadron/docs/adr/`. | `/settle Adopt SQLite for metadata` |
| `/writing-plans` | `/writing-plans [@Quark] <prompt>` | Turn a settled design into a detailed, bite-sized implementation plan. | `/writing-plans @Quark database schema` |
| `/executing-plans` | `/executing-plans [@Quark] <prompt>` | Work through an existing plan task-by-task with review checkpoints. | `/executing-plans @Quark task 2` |
| `/reviewing-work` | `/reviewing-work [@Quark] <prompt>` | Perform code review or plan verification on changes or commit diffs. | `/reviewing-work @Quark recent changes` |
| `/dispatching-parallel-agents` | `/dispatching-parallel-agents [@Quark] <prompt>` | Dispatch 2+ independent tasks across available worker Quarks. | `/dispatching-parallel-agents tasks 1 and 2` |
| `/finishing-a-development-branch` | `/finishing-a-development-branch [@Quark] <prompt>` | Guide branch completion, PRs, merge preparation, or cleanup. | `/finishing-a-development-branch @Quark feature-x` |
| `/receiving-code-review` | `/receiving-code-review [@Quark] <prompt>` | Process and verify code review feedback with technical rigor. | `/receiving-code-review @Quark comments` |
| `/requesting-code-review` | `/requesting-code-review [@Quark] <prompt>` | Request review before completing or merging major work. | `/requesting-code-review @Quark ready for review` |
| `/subagent-driven-development` | `/subagent-driven-development [@Quark] <prompt>` | Execute multi-task implementation plan via subagents. | `/subagent-driven-development @Quark execute plan` |
| `/systematic-debugging` | `/systematic-debugging [@Quark] <prompt>` | Investigate bugs, test failures, and unexpected behaviors before proposing fixes. | `/systematic-debugging @Quark test failure in auth` |
| `/test-driven-development` | `/test-driven-development [@Quark] <prompt>` | Implement feature or bugfix using test-driven development. | `/test-driven-development @Quark parser tests` |
| `/using-git-worktrees` | `/using-git-worktrees [@Quark] <prompt>` | Isolate feature work in a dedicated git worktree branch. | `/using-git-worktrees @Quark feature-branch` |
| `/using-superpowers` | `/using-superpowers [@Quark] <prompt>` | Discover and activate available skills/superpowers. | `/using-superpowers @Quark` |
| `/verification-before-completion` | `/verification-before-completion [@Quark] <prompt>` | Run verification commands and assert evidence before claiming work is complete. | `/verification-before-completion @Quark` |
| `/writing-skills` | `/writing-skills [@Quark] <prompt>` | Create, edit, or verify custom skill procedures. | `/writing-skills @Quark new-lint-skill` |
| `/security-review` (alias `/security`) | `/security-review [@Quark] <prompt>` | Audit authentication, permissions, secrets, and injection vectors (Rule 7). | `/security-review @Quark auth endpoints` |
| `/architecture-audit` (alias `/arch`) | `/architecture-audit [@Quark] <prompt>` | Audit component decoupling, SSOT integrity (Rule 3), and type-system invariants (Rule 8). | `/architecture-audit @Quark state machine` |
| `/code-review` | `/code-review [@Quark] <prompt>` | Review code changes, plans, or commit diffs. | `/code-review @Quark recent changes` |
| `/chaos-testing` (aliases `/chaos-test`, `/test-engineering`) | `/chaos-testing [@Quark] <prompt>` | Stress test concurrency races, timeout handling, and edge failure modes. | `/chaos-testing @Quark event channel` |
| `/performance-audit` (aliases `/perf-audit`, `/optimize`) | `/performance-audit [@Quark] <prompt>` | Profile CPU/memory allocations, lock contention, and render-loop lag. | `/performance-audit @Quark list rendering` |
| `/code-simplification` (aliases `/simplify`, `/refactor`) | `/code-simplification [@Quark] <prompt>` | Prune dead abstractions, unused types/imports, and reduce complexity (Rule 10). | `/simplify @Quark router module` |
| `/api-design` (alias `/contract`) | `/api-design [@Quark] <prompt>` | Design type-safe API contracts, wire protocols, and error schemas. | `/api-design @Quark daemon RPC` |
| `/incident-investigation` (aliases `/triage`, `/investigate`) | `/incident-investigation [@Quark] <prompt>` | Systematic failure reproduction, log dissection, and post-mortem analysis. | `/triage @Quark flaky gate test` |
| `/memory-curation` (alias `/curate-memory`) | `/memory-curation [@Quark] <prompt>` | Maintain Nucleus (Rule 9) — distill lessons into notes/, prune index.md, update features.md. | `/curate-memory @Quark` |
| `/migration-deprecation` (alias `/deprecate`) | `/migration-deprecation [@Quark] <prompt>` | Design and execute safe multi-crate API deprecations and shims. | `/deprecate @Quark legacy router API` |
| `/benchmarking` (alias `/benchmark`) | `/benchmarking [@Quark] <prompt>` | Measure empirical performance, latency, and throughput deltas against a baseline. | `/benchmark @Quark event channel throughput` |
| `/doc-drift-audit` | `/doc-drift-audit [@Quark] <prompt>` | Audit features.md, CLI tables, and docs against live symbol call sites and invariants. | `/doc-drift-audit @Quark` |
| `/upgrade` | `/upgrade [@Quark] [--check \| --major <pkg> \| <pkg>]` | Audit and safely upgrade project dependencies by semver risk tier (auto-apply non-breaking updates behind tests; plan breaking major updates before opt-in). | `/upgrade --check` |
| `/team-review` | `/team-review [@Quark] <prompt>` | Multi-quark peer review board across security, architecture, and simplicity. | `/team-review @Quark auth layer` |
| `/bakeoff` | `/bakeoff <prompt>` | Spawn speculative tournament bake-off across competing solutions. | `/bakeoff json parser vs regex` |
| `/grill-me` | `/grill-me <prompt>` | Interactive requirement alignment interview before plan synthesis. | `/grill-me session manager design` |
| `/release` | `/release` | Execute repository release workflow strictly following `.hadron/nucleus/release.md`. | `/release` |
| `/review` | `/review [@Quark]` | Request peer review on active branch before merge gate. | `/review @Quark` |
| `/add-skill` | `/add-skill <name>` | Add a custom skill from file (`@path/to/file.md`) or paste content. | `/add-skill @skills/lint.md` |
| `/template` | `/template [list\|show <slug>\|save [--global] <slug> <body>\|delete [--global] <slug>\|use <slug> [key=val ...]]` | Manage and run reusable prompt templates stored in `.hadron/templates/` (repo override) and `~/.hadron/templates/` (global), supporting YAML front-matter (`description`, `target`, `vars`) and `{{var}}`/`{{var\|default}}` substitution. | `/template use sec-audit branch=main` |

---

## 👥 Quark Governance & Control

| Command | Syntax | Description | Example |
| :--- | :--- | :--- | :--- |
| `/mode` | `/mode [@Quark] <ask\|write\|auto\|bypass>` | Set execution permission mode for a seat or global default. | `/mode @Quark bypass` |
| `/toggle` | `/toggle @Quark` | Park or unpark a Quark — retains seat configuration while skipping turns. | `/toggle @Quark` |
| `/bench` | `/bench <quark> [duration] [reason]` | Bench a Quark for a cooldown window (`<N>m\|h\|d\|w` or RFC3339 timestamp; default `24h`) until its quota resets. | `/bench @Quark 2d quota limit` |
| `/unbench` | `/unbench <quark>` | Clear an active manual, auto-benched hard-quota, or sticky credit-exhaustion cooldown for a Quark immediately. | `/unbench @Quark` |
| `/reboot` | `/reboot [@Quark \| all]` | Force-restart resident ACP / CLI agent subprocesses. | `/reboot @Quark` |
| `/bridge` | `/bridge [status \| update]` | Manage Antigravity Python bridge dependencies and evaluate virtual environment health. | `/bridge update` |
| `/cli` | `/cli [status \| update [@Quark \| all]]` | Inspect installed vs latest CLI quark binary versions and run user-requested CLI updates. | `/cli status` |
| `/stop` | `/stop [@Quark \| all]` | Stop a Quark's in-flight turn and clear its queued work. | `/stop @Quark` |
| `/kill` | `/kill @Quark` | Force-kill a Quark's subprocess group (`-pgid`). | `/kill @Quark` |
| `/retry` | `/retry [@Quark]` | Re-dispatch the last failed message or turn. | `/retry @Quark` |
| `/approve` | `/approve @Quark [remember]` | Approve a pending permission request. | `/approve @worker remember` |
| `/deny` | `/deny @Quark` | Deny a pending permission request. | `/deny @worker` |
| `/limit` | `/limit @Quark <tokens>` | Set custom energy token limit for a seat. | `/limit @Quark 1000000` |
| `/reset-energy` | `/reset-energy [@Quark \| all]` | Reset used token ledger for a seat or all. | `/reset-energy @Quark` |
| `/team` | `/team [prompt]` | Display active swarm roster, models, transports, and seats, or broadcast a prompt to `@team`. | `/team` |

---

## 🌿 Version Control & Merge Gate

| Command | Syntax | Description | Example |
| :--- | :--- | :--- | :--- |
| `/git-init` | `/git-init` | Initialize a git repository with default `.gitignore` and initial commit. | `/git-init` |
| `/git-status` | `/git-status` | Show working tree status and active branch info. | `/git-status` |
| `/git-log` | `/git-log [N]` | Display the last N commits (default 5). | `/git-log 10` |
| `/push` | `/push [args]` | Push local commits to remote origin (`git push`). | `/push origin main` |
| `/pr` | `/pr [args]` | Create a GitHub Pull Request for active branch via `gh`. | `/pr` |
| `/diff` | `/diff [@Quark]` | Summarize branch diff against base branch or working tree. | `/diff @Quark` |
| `/gate-status` | `/gate-status` | Show which branch the Merge Gate is currently testing and time remaining. | `/gate-status` |
| `/gate-cancel` | `/gate-cancel` | Check active merge-gate runs and show how to `/stop` or `/abandon` them. | `/gate-cancel` |
| `/rules` | `/rules [list\|add\|remove\|enable\|disable\|preset\|test\|settings]` | Manage declarative project merge-gate rules (`.hadron/rules.json`), apply starter presets (`rust`, `typescript`, `python`, `general`), test snippets live, or open `Settings > Gate Rules`. | `/rules preset typescript` |
| `/audit-diff` | `/audit-diff [--working-tree\|--staged\|--base <ref>\|--commit <rev>] [--head <ref>] [--liveness] [--strict]` | Run the static RedTeamAuditor, InvariantLinter, `.hadron/rules.json`, and optional Rule 1 `--liveness` audit off-thread against branch, staged, working-tree, or commit diffs (supports scoped non-secret `// hadron-allow(<rule-id>): <reason>` inline waivers). | `/audit-diff --working-tree --strict` |
| `/hook` | `/hook [status\|install\|uninstall] [--pre-commit\|--pre-push\|--all] [--strict] [--force] [--json]` | Inspect, install, or uninstall marker-delimited Hadron Git audit hooks (`pre-commit` / `pre-push`) off-thread without clobbering existing user hooks. | `/hook install --all --strict` |
| `/abandon` | `/abandon @Quark [confirm]` | Archive-tag then discard a quark's pending unmerged branch. | `/abandon @Quark confirm` |
| `/unabandon` | `/unabandon <branch\|tag>` | Restore an archived `quark/*` branch from its `archive/*` tag without double-prefixing. | `/unabandon quark/<seat>/<id>` |
| `/revert` | `/revert` | Revert the last landed commit on the base branch via `git revert`. | `/revert` |
| `/prune` | `/prune [confirm [--patch-equivalent]]` | Preview or prune merged (`-d`) and `git cherry`-verified patch-equivalent (archive + `-D`) `quark/*` branches while skipping active worktrees and sparing unmerged branches. | `/prune confirm` |
| `/radar` | `/radar [@Quark]` | Run human intent drift radar against in-flight git diff to detect goal divergence. | `/radar @Quark` |
| `/baseline` | `/baseline` | Snapshot pre-turn baseline test health via real `cargo test --workspace` with team thread caps, `CARGO_INCREMENTAL=0`, and lowered OS/WSL priority (Rule 5). | `/baseline` |
| `/preview-rebase` | `/preview-rebase [@Quark]` | Dry-run rebase inspection of a quark branch onto main to preview incoming conflicts. | `/preview-rebase @Quark` |

---

## 🧠 Nucleus & Knowledge Management

| Command | Syntax | Description | Example |
| :--- | :--- | :--- | :--- |
| `/learn` | `/learn <fact>` | Pin a post-mortem lesson into this repository's Nucleus (`.hadron/nucleus/`). | `/learn always run cargo fmt first` |
| `/learn-global` | `/learn-global <fact>` | Pin a lesson into your global nucleus across all repositories. | `/learn-global use locked dependencies` |
| `/learn-std-model` | `/learn-std-model <law>` | Add a standard law to this repo (`laws.md`). | `/learn-std-model verify caller before reporting` |
| `/learn-std-model-global`| `/learn-std-model-global <law>` | Add a standard law across every repo you run Hadron in. | `/learn-std-model-global push constraints to types` |
| `/nucleus` | `/nucleus [sync \| search <query> \| note <slug>]` | Show nucleus index size vs resolved budget, or run global sync, background lexical search (`search <query>`), or note inspection (`note <slug>`). | `/nucleus` |
| `/compact-nucleus` | `/compact-nucleus [budget_kb]` | Audit, rank, and compact nucleus index against target budget. | `/compact-nucleus 32` |
| `/doctor` | `/doctor` | Run automated system diagnostics on daemon, lockfiles, nucleus budget, fonts, and worktrees. | `/doctor` |
| `/vocabulary` | `/vocabulary` | Display the definitive Hadron particle physics mental model and glossary. | `/vocabulary` |
| `/skills` | `/skills` | List all registered procedural skills and their matching trigger phrases. | `/skills` |
| `/clip` | `/clip [list \| put <key> <value> \| get <key> \| clear]` | Read or write the shared inter-quark artifact clipboard (`.hadron/clipboard/clips.json`). | `/clip put api-schema {"v":1}` |

---

## 💬 Session & Chamber UI Management

| Command | Syntax | Description | Example |
| :--- | :--- | :--- | :--- |
| `/help` / `/commands` | `/help` | List every available chat command with gloss and usage. | `/help` |
| `/whoami` | `/whoami` | Show active orchestrator, workspace root, and field path. | `/whoami` |
| `/health` | `/health` | Show daemon PID, process state, build stamp, repo root, and active worktree count. | `/health` |
| `/status` | `/status [@Quark]` | Show status (permission mode, session tokens, quota, branch state). | `/status @Quark` |
| `/stats` | `/stats` | Switch to telemetry and token spend statistics tab. | `/stats` |
| `/eval` | `/eval [--recent <N> \| --trend [N] \| <N>]` | Run offline trajectory evaluation over the current field, active + up to `N` (`1..=50`) recent archived sessions, or a multi-session trend table + deltas (`--trend [N]`, default `5`) and post a non-waking health, latency, & reliability summary. | `/eval --trend 5` |
| `/spend` | `/spend [@Quark] [window]` | Show spend per seat over window (`today`, `week`, `all`). | `/spend @Quark week` |
| `/budget` | `/budget [status \| <usd> \| warn <pct> \| clear]` | View or configure the active session USD cost budget cap and warning alert threshold (`team.json` `max_session_cost_usd` / `cost_warning_pct`); pauses non-override Gluon dispatches when reached. | `/budget 10.00` |
| `/sessions` | `/sessions` | List archived sessions with explicit or deterministically inferred titles and timestamps. | `/sessions` |
| `/rename` | `/rename <name>` | Explicitly name or rename the active session (takes precedence over automatic session naming). | `/rename router-refactor` |
| `/resume` | `/resume [id]` | Reopen an archived session as the live active session. | `/resume router-refactor` |
| `/fork-field` | `/fork-field <event_id>` | Fork a resumable archived session from a historical event ULID (or unique prefix) under `.hadron/sessions/<fork_id>/` with an explicit session name. | `/fork-field 01J8...` |
| `/replay` | `/replay [event_id \| live]` | Scrub `Mission > Timeline` to a historical event ULID (or jump back to `live`). | `/replay 01J8...` |
| `/export` | `/export [id]` | Export the current session transcript as Markdown. | `/export` |
| `/find` (alias `/search`) | `/find <query>` | Filter chat messages live in place via the non-clobbering inline Chat Find bar (`Ctrl+F` / `Cmd+F`) with role filter chips (`All`, `Human`, `Quarks`, `Errors`) and one-click **Clear filters** recovery (`Esc` resets without writing a field event). | `/find merge gate` |
| `/clear` | `/clear [--soft \| --keep-context]` | Stamp/refine an inferred session title if not manually named, archive, and clear the current chat history (supports `--soft` and `--keep-context`). | `/clear` |
| `/clear-history` | `/clear-history` | Delete all archived sessions while preserving token usage ledger. | `/clear-history` |
| `/theme` | `/theme <preset \| custom>` | Switch color theme preset (`obsidian`, `oled`, `midnight`, `tokyo`, `nord`, `catppuccin`, `gruvbox`, `daylight`) or custom theme ID; press `Ctrl+Shift+L` / `Cmd+Shift+L` (or click the titlebar Sun/Moon toggle) to flip between `Daylight Paper` and your last dark preset. | `/theme daylight` |
| `/toggle-roster` | `/toggle-roster` | Toggle visibility of the left Roster sidebar. | `/toggle-roster` |
| `/toggle-inspector` | `/toggle-inspector` | Toggle visibility of the right Inspector sidebar. | `/toggle-inspector` |
| `/projects` | `/projects` | Open the in-app Quick Project Switcher modal (`Ctrl+O`). | `/projects` |
| `/open` | `/open [path]` | Open a project directory in a new Chamber window or invoke the project switcher if no path is given. | `/open ~/dev/my-app` |
| `/home` | `/home [@Quark]` | Open Quark personal home & telemetry dashboard. | `/home @Agy` |
| `/note` | `/note @Quark [text \| clear]` | View, set, or clear a Quark's persistent working notebook (`.hadron/notebooks/<quark>.json`) off-thread without waking the swarm. | `/note @Quark Keep merge gate fast` |
| `/mood` | `/mood @Quark [mood \| clear]` | View, set, or clear a Quark's mood/vibe badge stored in `.hadron/notebooks/<quark>.json` off-thread without waking the swarm. | `/mood @Quark energized` |
| `/canvas` | `/canvas` | Open interactive GPUI vector canvas preview. | `/canvas` |
| `/intercom` | `/intercom [@Quark]` | Toggle sub-channel audio intercom voice bridge. | `/intercom` |
| `/timelapse` | `/timelapse` | Generate visual architectural feature time-lapse from git history. | `/timelapse` |
| `/exit` (alias `/quit`) | `/exit` | Exit the Hadron Chamber desktop application. | `/exit` |

---

## 🖼️ Chat Media, Code Highlighting & Callout Cards

- **Images & Files**: Paste screenshots directly into the composer (`Ctrl+V` / `Cmd+V`, including Windows Snipping Tool `CF_DIB` BMP→PNG transcoding), drag-and-drop images or workspace files onto chat, or click **Attach** beside the composer toolbar. Images are jailed into `.hadron/screenshots/` (max `8 MiB`, `.png`/`.jpg`/`.webp`/`.gif`) and attached to ACP turns automatically; dropped workspace files and **Mention in Chat** actions (File Tree, File Preview, Workspace Search) insert `@relative/path`.
- **Quote / Reply**: Use **Quote** in a chat message's hover action bar or right-click context menu to insert a Markdown blockquote (`> **@Author**: <excerpt>`) into the composer.
- **Universal Code Highlighting**: Fenced code blocks normalize 100+ language aliases/case variants onto built-in tree-sitter grammars and fall back to themed lexical highlighting for 20+ additional languages (`dockerfile`, `powershell`, `hcl`/`terraform`, `nix`, `ini`/`env`, `dart`, `haskell`, `solidity`, `nginx`, etc.) with a language + line-count badge and Copy button.
- **Callout Cards & GFM Alerts**: Wrap highlighted blocks in semantic fences (```` ```note ````, ```` ```info ````, ```` ```tip ````, ```` ```warning Optional Title ````, ```` ```danger ````, ```` ```success ````, ```` ```important ````), prefixed `callout-*` / `style-*` fences (`style-warning`, `style-red`, `style-amber`, `style-green`, `style-blue`, `style-purple`, `style-cyan`, `style-pink`, `style-gray`, `style-accent`), or GitHub alerts (`> [!NOTE]`, `> [!TIP]`, `> [!IMPORTANT]`, `> [!WARNING]`, `> [!CAUTION]`).

---

## 📋 Event Log Observability & Context Menu

The Chamber Event Log (`ChatTab::Log`) provides dense, console-like audit records:
- **Live Search & Kind Filters**: Filter Event Log rows in place by `@actor`, `to:@target`, or text substring alongside `LogKindFilter` pills and a live `N / M` match counter (`Esc` or **Clear** resets).
- **Command Logging**: All slash commands and `/clear` lifecycle resets are persisted as `Kind::Command` events.
- **Selectable Metadata**: Timestamp, author (`@quark`), target (`➜ @quark`), status/kind tags, and body can be selected via mouse drag without triggering row expansion.
- **Context Menu Actions**:
  - `Copy Selected Text`: Copies actively highlighted text in the window.
  - `Copy Event Line`: Copies `[HH:MM:SS] @author [➜ @target] [kind] body`.
  - `Copy Log Message`: Copies the event body verbatim.
  - `Copy Event as JSON`: Copies the event row serialized as formatted JSON.

---

## ⌨️ Keyboard Shortcuts

Press `Ctrl+/` (`Cmd+/` on macOS) or click the titlebar Shortcuts quick-button to open the live in-app **Keyboard Shortcuts** legend (`SHORTCUT_GROUPS`). Key highlights include `Ctrl+F` / `Cmd+F` (context-aware Find across Chat, Event Log, and active Inspector rail search inputs), `Alt+Shift+Left/Right` (Roster tab switching), `Alt+[/]` (Git subtab switching), `Ctrl+Shift+L` / `Cmd+Shift+L` (Light/Dark theme polarity toggle), `Ctrl+O` / `Cmd+O` (Project Switcher), and `Esc` (dismiss active modal or clear focused search filter).

---

## 💻 Headless CLI Subcommands

Alongside the Chamber UI, `hadron` exposes headless CLI subcommands (compiling cleanly with `--no-default-features`):

| Subcommand | Syntax | Description | Example |
| :--- | :--- | :--- | :--- |
| `hadron init` | `hadron init` | Initialize Git repository and auto-discover Quark roster. | `hadron init` |
| `hadron run` | `hadron run [--wait] [--timeout <secs>] [--repo <path>] [--json] <prompt>` | Submit a headless swarm turn. | `hadron run --wait --json "Summarize diff"` |
| `hadron ci` | `hadron ci [--plan <path>] [--wait] [--timeout <secs>] [--repo <path>] [--json]` | Run an autonomous headless CI plan. | `hadron ci --plan .hadron/docs/plans/task.md --wait` |
| `hadron audit-diff` | `hadron audit-diff [--base <ref> \| --staged \| --working-tree \| --commit <rev>] [--format <markdown\|json\|github\|sarif>] [--strict] [--liveness] [--repo <path>]` | Run fail-closed static diff audit. | `hadron audit-diff --working-tree --liveness` |
| `hadron rules` | `hadron rules [list \| init <preset> \| validate \| test] [--strict] [--repo <path>] [--json]` | Manage and dry-run `.hadron/rules.json` gate rules. | `hadron rules list --json` |
| `hadron hook` | `hadron hook [install \| uninstall \| status] [--pre-commit \| --pre-push \| --all] [--strict] [--force] [--repo <path>] [--json]` | Manage Hadron Git audit hooks. | `hadron hook status --json` |
| `hadron eval` | `hadron eval [FIELD] [--recent <N>] [--baseline <path>] [--team <path>] [--json]` | Evaluate trajectory metrics from `field.jsonl`. | `hadron eval --recent 5 --json` |
| `hadron cli` | `hadron cli [status [<id>\|all] \| update (<id>\|all)] [--repo <path>] [--team <path>] [--json]` | Concurrently probe installed vs. latest CLI quark binary versions (`status`) or run user-requested CLI updates (`update`). | `hadron cli status --json` |
| `hadron mcp` | `hadron mcp [<field.jsonl> \| --field <path>]` | Run stdio MCP bridge to the running gluon daemon. | `hadron mcp --field .hadron/field.jsonl` |
| `hadron update` | `hadron update [--version <v>]` | Self-update Hadron to latest or specific release version. | `hadron update` |

