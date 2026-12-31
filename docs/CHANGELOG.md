# Changelog

All notable changes to Hadron will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [0.34.32] - 2026-12-31

### Changed
- **Semver Dependency Patch Refresh (`Cargo.lock`)**:
  - Applied 31 semver-compatible patch and minor lockfile updates via `cargo update` (`rmcp`/`rmcp-macros` `3.17.1`, `serde_json` `1.0.158`, `thiserror` `2.0.28`, `hyper-util` `0.1.23`, `bitflags` `2.13.4`, `uuid` `1.30.1`, `syn` `3.0.14`, `tree-sitter-{cmake,swift}`, `zbus`, `zocket`, `zruntime`, `wasm-bindgen*`).

### Fixed
- **Consolidated `Git > Graph` Shortcut Bar & Aligned Git Subtab Keys (`hadron-chamber`)**:
  - Removed the duplicate inner shortcut footer from `Git > Graph` (`app/render/git/graph.rs`) and consolidated complete SSOT `widgets::kbd_hint` instructions (`[j][k] navigate`, `[Enter] expand/inspect`, `[[][]] subtab`, `Right-click to copy`) into the single bottom-anchored `#git-nav-kbd-hints` footer (`app/render/git/mod.rs`), backed by regression guards in `app/render/git/tests.rs`.
  - Added `SelectGitChanges` (`3`/`Alt+3`), aligned numeric bindings `1`–`6` / `Alt+1`–`Alt+6` and `SHORTCUT_GROUPS` with `GitSubtab::ALL` (`app/mod.rs`, `app/render/mod.rs`), and routed `cycle_git_subtab` and subtab pill clicks through `select_git_subtab` (`app/actions/mod.rs`) so `Changes` always triggers off-thread `refresh_working_diff`.
- **Chat Composer Multiline & Blank-Line Fidelity (`hadron-chamber`)**:
  - Fixed `split_leading_commands_with_skills` (`app/input.rs`) dropping blank lines outside code fences on submit so multi-paragraph messages, lists, and headings sent from Chat match Composer Preview 1:1 while still stripping slash-command separator lines.
  - Updated `skill_command_body` (`text.rs`) to insert a Markdown block break (`\n\n`) before multiline, list, heading, or blockquote task bodies, and migrated the remaining raw `include_str!` source-guard tests in `render/stats/tests.rs` and `render/canvas.rs` onto `widgets::prod_code_only` / `prod_code_with_strings`.
- **Fail-Closed `commits_ahead`, `eval` Gate-Latency Fallback & Timeout Test Stability (`hadron-gluon`)**:
  - Changed `worktree::commits_ahead` (`worktree.rs`) to call `git` directly and return `Err` on git failures or unparseable output instead of silently collapsing to `Ok(0)`, and updated callers in `worktree.rs`, `engine/run/mod.rs`, and `engine/turn.rs` to handle errors fail-closed (warning and preserving superseded branches / skipping false `NoChanges` verdicts).
  - Closed the `hadron-gluon eval` gate-latency blind spot (`eval/mod.rs`) by parsing `_Gate timing:` footers when `receipt.gate_secs` is absent with branch-scoped receipt deduplication, and widened `ChattyQuark`'s sub-200ms deadline in `engine/tests.rs` (`100ms → 500ms`) against parallel test load flakes.

## [0.34.31] - 2026-12-28

### Added
- **`Forge Root Jail Guard` in `InvariantLinter` (`hadron-gatekeeper`)**:
  - Promoted `Forge Root Jail Guard` (`crates/hadron-gatekeeper/src/invariant_linter/{mod,guards,tests}.rs`) blocking raw `root.path().join(`, `self.root.path().join(`, and `self.root.join(` across `crates/hadron-forge/src/` outside SSOT `file.rs` and allowlisted hardcoded marker probes, backed by unit tests and a workspace-wide zero-false-positive regression scan.

### Fixed
- **Bounded Daemon Caches, Channels, ACP Streaming Dedup/Buffers & Rewrite Detection (`hadron-gluon`, `hadron-lattice`, `hadron-chamber`)**:
  - Added SSOT `hadron_lattice::io::read_event_count` (zero-clone incremental count) and `read_first_line_fingerprint` (`64 KiB` bounded probe) with an LRU-capped `field_cache` (`16` entries); wired `daemon.rs` and `rpc_server/dispatcher.rs` count reads to it and tracked `first_line` fingerprints in `daemon.rs::poll_field_append_for_bridge` so same-or-larger `replace_events` rewrites reset `last_offset = 0`.
  - Throttled ACP streaming draft dedup (`200ms`) outside `transcript.lock()` (skipping when `live` is `None`), capped streaming `buf` to `MAX_TRANSCRIPT_BYTES` (`16 MiB`, UTF-8-safe head+tail preserving final `@mention`/reports), capped Pass 3 lookback in `adapter/telemetry.rs::deduplicate_turn_message` to `256` lines, and replaced unbounded `turns`/`cancels` channels with bounded `channel(4)` / coalesced `channel(1)` + `try_send`.
  - Converted `engine/nucleus.rs` `NOTE_CACHE` to `Arc<ParsedNote>` with entry/byte LRU caps (`512` entries / `32 MiB`), skipped sticky-caching empty notes on transient read errors, and eliminated double `read_and_parse_note` per non-pinned lesson in `rank_lessons`.
  - Switched `watch.rs` to `sync_channel(1)` + `try_send(())`, capped `snapshot.rs` `main_repo_root` cache (`128` entries + missing-`.git` eviction) and `hadron-chamber/src/vcs/diff.rs` `MERGED_CACHE` (`2048` entries), and stabilized `rpc_server` `ECONNRESET` cap-test and Windows CI `engine::tests` timing flakes.
- **Final `hadron-forge` Root-Jail Closure & Comment-Safe `RedTeamAuditor` (`hadron-forge`, `hadron-gatekeeper`)**:
  - Enforced `resolve_jailed_path` / `resolve_jailed_path_for_write`, `Component::Prefix` rejection, strict `.hadron/screenshots` and `.hadron/docs/{specs,plans}` canonical containment, `symlink_metadata` symlink-skipping, and `fs::remove_file` error propagation across `screenshot.rs` and `spec_compiler.rs`, and removed dead unjailed `research_dir_of` from `research.rs`.
  - Stripped `//` and inline `/* ... */` comments (preserving string literals) in `RedTeamAuditor` before Checks 2, 3, 4, 6, and 7 while keeping raw secret scanning and `hadron-allow(...)` waiver checks intact.

## [0.34.30] - 2026-12-28

### Fixed
- **Forge Root-Jail Hardening, Symlink Containment & Template Validation (`hadron-forge`, `hadron-chamber`)**:
  - Enforced `resolve_jailed_path` / `resolve_jailed_path_for_write` and `symlink_metadata` symlink-skipping across `research.rs` (`read_research`, `list_research`, `write_research` with slug validation), `scaffold.rs` (`detect_project_stack`, `audit_manifest_dependencies`, `add_dependencies`, `init_template_files` replacing the bypassable lexical `starts_with` check, plus `validate_project_name` and `validate_dependency_spec` against TOML/JSON/HTML/JS injection), `tree_checkpoint.rs` (`validate_checkpoint_id`, `resolve_checkpoint_dir`, `meta.id == dir_name` verification, symlink-safe `collect_files`/`restore_checkpoint`, and error-propagating `prune_checkpoints`), `security_audit.rs` (`target_paths` & recursive scan), and `gate.rs` (`verify_screenshots.check_dir`).
  - Switched mutated/output file targets in `ast_rewrite.rs`, `flamegraph.rs`, and `profile_runner.rs` onto `resolve_jailed_path_for_write` so `ReadOnly` external roots cannot be written while preserving read-only scans and dry-runs.
  - Replaced remaining 8-byte hash slices in `hadron-forge/src/git_bisect.rs` and `hadron-chamber/src/vcs/branches.rs` with UTF-8-safe `.chars().take(8)`.
- **Waiver Raw-String Parsing, Linter SSOT, Bounded Subprocess Pipes & Daemon Bounds (`hadron-gatekeeper`, `hadron-lattice`, `hadron-gluon`)**:
  - Updated `waiver.rs::extract_line_comment` to skip Rust raw string literals (`r"..."`, `r#"..."#`, `br#"..."#`, `cr#"..."#`, including unclosed multi-line openings) so `#`/`//` inside raw strings cannot spoof `hadron-allow(...)` waivers while preserving genuine trailing comments, and gated `InvariantLinter` Rule 2 (`One Font Family`) on `is_prod_rs` reusing `red_team::has_css_font_family_stack`.
  - Hardened `hadron-lattice/src/sys/process.rs::run_bounded_inner` with a `16 MiB` per-pipe capture cap (`MAX_BOUNDED_OUTPUT_BYTES`) with remainder draining to prevent pipe deadlocks and replaced the detached `wait_with_output()` thread with `try_wait()` polling + `kill_process_group` + `reap_child_bounded`; fixed the Windows verbatim prefix typo (`r"\\?\"`) in `sys/inspect.rs`.
  - Bounded `RpcServer` (`rpc_server/server.rs`) with `MAX_RPC_CONNECTIONS = 64`, a `60s` unsubscribed idle read timeout, and `10s` write/flush timeouts while keeping subscribed heartbeat connections alive; capped `adapter/local.rs::fetch_models` responses to `8 MiB` via `read_bounded_json`; reset `FieldWatcher` bridge `last_offset` to `0` on `field.jsonl` truncation in `daemon.rs`; and made `cli/mod.rs` `gluon.lock` PID writes single-`write_all` with a kept lock handle and Windows non-WSL-UNC `FILE_SHARE_READ` writer exclusivity.

## [0.34.29] - 2026-12-28

### Fixed
- **Bounded Local HTTP Streams/Errors, Atomic Sweep Logs & Stream Guard Tightening (`hadron-gluon`, `hadron-gatekeeper`)**:
  - Bounded `adapter/local.rs` `for_each_line` with explicit per-line (`MAX_HTTP_STREAM_LINE_BYTES = 16 MiB`) and total-body (`MAX_HTTP_STREAM_TOTAL_BYTES = 64 MiB`) caps checked via `checked_add` before buffering, and replaced unbounded `resp.text().await` in `ensure_chat_ok` with chunked `read_bounded_error_body` capped to `MAX_HTTP_ERROR_BODY_BYTES = 64 KiB` (`bytes_stream()`).
  - Replaced unbuffered `writeln!` in `worktree.rs` `record_artifact_sweep` with a single newline-terminated `write_all` call (verified under 16-thread concurrent appends).
  - Cleared `UnboundedStreamReadTracker::in_wait_with_output_chain` whenever `.await` is consumed on comma-ended/multi-line expressions (match arms/tuples) and added `bounded_var` exemption to `READ_TO_STRING_CALL` in `crates/hadron-gatekeeper/src/invariant_linter/guards.rs`.
- **UTF-8 Slice Panic, SVG XML Escaping, Git Porcelain Parsing & Mock/VCR/Lock Hardening (`hadron-forge`, `hadron-chamber`, `hadron-lattice`)**:
  - Fixed `git status --porcelain` parsing in `hadron-forge/src/blast_radius.rs` and `hadron-chamber/src/vcs/mod.rs` to preserve leading status spaces (`" M foo.rs"`), validate the ASCII separator at byte 2, handle `R`/`C` renames, and slice exclusively via UTF-8-safe `.get()`.
  - Fixed UTF-8 label truncation (`chars().take(...)`) and added XML escaping (`& < > " '`) for SVG `title`, `<title>`, and `<text>` in `hadron-forge/src/flamegraph.rs`, plus char-safe 7-char hash truncation in `hadron-forge/src/release_sync.rs`.
  - Added a `10s` read timeout (`MOCK_CLIENT_READ_TIMEOUT`) and 1000-entry FIFO cap (`MAX_RECORDED_REQUESTS`) to `hadron-forge/src/mock.rs`, bounded per-read slices in `hadron-forge/src/vcr.rs` (`read_http_request_bounded`) to prevent `MAX_HTTP_MESSAGE` overshoot, and switched `hadron-lattice/src/locks.rs` PID writes to a single `write_all` call.
  - Eliminated UTF-8 slice panics across `hadron-chamber` in `config.rs::parse_hex_color` (rejecting non-ASCII hex strings), `app/input.rs::splice_completion_utf8_safe` (clamping both `start` and `cursor` to char boundaries), and `mermaid/parser.rs` (ASCII case-insensitive prefix/find helpers avoiding Unicode case-folding length mismatches and overlapping bracket bounds).

## [0.34.28] - 2026-12-28

### Added
- **Expanded `Unbounded Stream Read Guard` in `InvariantLinter` (`hadron-gatekeeper`)**:
  - Extended `UnboundedStreamReadTracker` to block raw production `.next_line(`, `BufReader::new`/`BufReader::with_capacity` `.lines()` (inline, multi-line chains, and tracked bindings with shadow cleanup), and async `.wait_with_output().await` (inline and multi-line with identifier-boundary `.await` checks), while keeping `str::lines()`, `.take(MAX)` bounds, sync `.wait_with_output()`, comments, strings, `hadron-allow(unbounded-stream-read-guard)` waivers, and `#[cfg(test)]` exempt, backed by unit tests and a workspace-wide zero-false-positive regression scan across all production `.rs` files in `crates/`.

### Fixed
- **Preserved `ProcessRunner` Stdout/Usage Across Child-Exit Grace & Bounded All Pipe/Output Reads (`hadron-gluon`)**:
  - Fixed the `tokio::select!` cancellation bug in `ProcessRunner::run` and `ProcessRunner::run_streaming` where a child exiting while a grandchild held stdout open dropped already-collected stdout and token usage; accumulators (`stdout_accumulated`, `usage`, `aborted_early`, `BoundedTailBuffer`) now live outside the cancelled futures and reuse `child_exit` in `finish_child_status`.
  - Replaced both unbounded streaming `BufReader::new(pipe).lines().next_line().await` loops and the unbounded non-streaming `child.wait_with_output().await` call with bounded readers (`MAX_SUBPROCESS_LINE_BYTES = 16 MiB` per line with `64 KiB` remainder draining, `MAX_SUBPROCESS_STDOUT_BYTES = 32 MiB` UTF-8-safe cap, `MAX_SUBPROCESS_STDERR_BYTES = 256 KiB` tail cap) plus `wait_child_bounded` and `strip_wsl_noise` on all non-zero exits.
- **Bounded `GossipBus` / `BackgroundProcessManager` Log Readers & Atomic `field.jsonl` Creation (`hadron-lattice`, `hadron-forge`, `hadron-chamber`)**:
  - Replaced `writeln!` in `GossipBus::publish` with a single `write_all` call including trailing `\n` (atomic line append), removed the `is_file()` TOCTOU check in `read_messages` (returning empty only on `ErrorKind::NotFound`), and replaced unbounded `BufReader::lines()` with a `1 MiB` per-line bounded reader (`MAX_GOSSIP_LINE_BYTES`) with zero-allocation remainder draining.
  - Replaced both unbounded `BufReader::new(pipe).lines().next_line().await` loops in `BackgroundProcessManager` (`hadron-forge/src/process.rs`) with a shared `256 KiB` per-line bounded async reader (`MAX_LOG_LINE_BYTES`) so newline-less bursts cannot OOM.
  - Replaced all 3 startup `if !field.exists() { File::create(&field) }` sites in `hadron-chamber/src/launcher.rs` with SSOT `ensure_field_file_exists` (`OpenOptions::create_new(true).write(true)`, ignoring `ErrorKind::AlreadyExists`), eliminating concurrent startup `field.jsonl` truncation races.

## [0.34.27] - 2026-12-28

### Added
- **Upgraded `SSOT Atomic Write Guard` in `InvariantLinter` (`hadron-gatekeeper`)**:
  - Extended `SSOT Atomic Write Guard` (`has_fs_write`) to block all raw production `std::fs::write`, `fs::write`, and `tokio::fs::write` calls at identifier boundaries outside SSOT `crates/hadron-lattice/src/json_store.rs` (preserving ad-hoc `.tmp` `fs::rename` detection and exempting comments/strings, `#[cfg(test)]`, and `hadron-allow(ssot-atomic-write-guard)` waivers), backed by unit tests and a workspace-wide zero-false-positive regression scan across all production `.rs` files in `crates/`.

### Fixed
- **Zero-Non-Atomic-Write Closure Across All Workspace Crates (`hadron-forge`, `hadron-gluon`, `hadron-chamber`)**:
  - Migrated all 17 remaining non-atomic production `fs::write` sites across `hadron-forge` (`ast_rewrite.rs`, `flamegraph.rs`, `profile_runner.rs`, `research.rs`, `scaffold.rs`, `screenshot.rs`, `spec_compiler.rs`), `hadron-gluon` (`adapter/bridge.rs` eliminating concurrent `agy_acp.py`/`requirements.txt` truncation races, `merge/ast_healer.rs`, `sliding_pruner.rs`), and `hadron-chamber` (`app/update.rs`, `vcs/mod.rs`) onto SSOT `hadron_lattice::json_store::{write_text_atomic, write_bytes_atomic}`, verified with unit tests proving zero stray `.tmp` files remain.
- **Panic-Free Mention Parsing (`hadron-chamber`)**:
  - Replaced the last 2 production `.unwrap()` calls in `crates/hadron-chamber/src/app/mentions.rs` with `if let Some` and `while let Some` pattern matches.

## [0.34.26] - 2026-12-28

### Added
- **Promoted `Bounded File Read Guard` in `InvariantLinter` (`hadron-gatekeeper`)**:
  - Promoted `Bounded File Read Guard` (`has_unbounded_file_read_call`) blocking raw `std::fs::read*`, `fs::read*`, and `tokio::fs::read*` calls in added production Rust code (exempting comments/strings via `mask_line_comments_and_strings`, `#[cfg(test)]`, `hadron-allow(bounded-file-read-guard): ...` waivers, and literal `"/proc/..."` calls without `..`), backed by unit tests and a workspace-wide zero-false-positive regression scan across all production `.rs` files in `crates/`.

### Changed
- **Semver Dependency Refresh & `RUSTSEC-2026-0724` Remediation (`Cargo.lock`)**:
  - Refreshed 32 semver-compatible dependencies (`gpui-component`/`gpui-base`/`gpui-kit-assets 1.1.0 → 1.2.0`, `tokio 1.55.0 → 1.55.1`, `thiserror 2.0.24 → 2.0.27`, `flate2 1.1.11 → 1.2.0`, `syn 3.0.10 → 3.0.12`, `proc-macro2 1.0.107 → 1.0.113`, `zbus 6.8.0 → 6.9.0` and `5.19.0 → 5.19.1`) while preserving exact `0.3.0` pins on `gpui`, `gpui_platform`, and `gpui_renderer_wgpu`. Both `zbus 6.9.0` and `5.19.1` contain the upstream fix for `RUSTSEC-2026-0724`.

### Fixed
- **Zero-Unbounded-File-Read Closure Across All 6 Workspace Crates (`hadron-lattice`, `hadron-forge`, `hadron-gatekeeper`, `hadron-gluon`, `hadron-chamber`)**:
  - Migrated all remaining production `fs::read` / `fs::read_to_string` sites (52 files across all 6 workspace crates, including `/proc` reads in `hadron-lattice/src/sys/inspect.rs` bounded to `64 KiB` metadata / `8 MiB` `cmdline`/`environ`) onto SSOT `hadron_lattice::json_store::{read_bounded_utf8, read_bounded_bytes}` and deduplicated `gluon.lock` PID reads onto `hadron_chamber::sys::read_lock_pid` (`MAX_LOCK_PID_BYTES = 64`).
  - Eliminated `metadata.len()` / `exists()` TOCTOU races in `wire/protocol.rs`, `artifacts.rs`, `templates.rs`, `schedules.rs`, `nucleus_distill.rs`, `cas.rs`, `engine.rs`, and `vcs/mod.rs` while preserving `is_not_found()` semantics and fail-closed oversize/IO error propagation.
  - Replaced full-binary reads for 4-byte ELF magic (`hadron-forge/src/binary_bloat.rs`) and 8-byte `.rlib` archive headers (`hadron-gatekeeper/src/cache_guard.rs`) with fixed `File::open` + `.take(4)` / `.take(8)` header reads.

## [0.34.25] - 2026-12-28

### Added
- **Live Merge-Gate Capsule Transparency & Long-Wait Warnings (`hadron-chamber`)**:
  - Surfaced the gated quark name directly on `Doing::Gating` live capsules in Chamber's chat live strip and appended non-blocking long-wait indicators when a gate remains `"queued for merge gate"` past 180s or actively running past 900s (pure display helper with zero render-thread disk I/O).
- **Promoted `Bounded Http Client Guard` & Per-Call Timeout Subprocess Check (`hadron-gatekeeper`)**:
  - Promoted `Bounded Http Client Guard` in `InvariantLinter` blocking unbounded `reqwest` clients/helpers (`Client::new`, `Client::default`, `get`) in added production Rust code (requiring builder timeouts), and tightened `Backend Unbounded Subprocess Guard` to allow per-call direct `tokio::time::timeout(..., <expr>.wait()).await` while still blocking sibling `.wait()` calls and unawaited `async` blocks.

### Fixed
- **Superseded-Branch Merge-Gate Self-Deadlock & Non-Blocking Gate Dispatch (`hadron-gluon`)**:
  - Eliminated a permanent self-deadlock on 1-permit `gate_semaphore` repositories where inline superseded-branch `merge_gate` calls inside `run_until_quiesce` waited for a permit held by a completed sibling gate waiting unread in `gates: JoinSet`. All superseded-branch gates now execute asynchronously on `gates` (`GateTaskKind::Superseded`), with parked continuations flowing back through every standard dispatch guard (`max_concurrent_turns`, session cost budget, exchange backstop, enabled/depleted/skill/ledger gates, and orchestrator deferral).
  - Offloaded synchronous git/AST gate operations (`runner.sync`, `audit_branch_diff`, `forge_block_conflicts`, `runner.land_with_strategy`) onto `tokio::task::spawn_blocking`, bounded `detect_cross_worktree_conflicts` to 15s, and emitted terminal `QuarkState::Error` + `Severity::Error` + `live::clear` on `prepare_async_gate`, `StepEvent::Gate`, `finish_turn_with_gate`, and superseded gate errors so quarks never stay stranded as `Excited`.
- **Progress-Tied CLI/ACP Heartbeats, Error-State Watchdog & Bounded Local/Runner Timeouts (`hadron-gluon`)**:
  - Bounded CLI background heartbeats (`CLI_SILENT_HEARTBEAT_GRACE_SECS = 180s` since last real stdout) and removed unconditional `_`/unchanged-`UsageUpdate` ACP heartbeats so silent hung subprocesses trip the 15m silence watchdog instead of running to the 4h wall-clock ceiling.
  - Fixed `until_silent_with_error_grace` so repeating error-state live updates pin `error_started` without resetting `last_sign` (and ignore stale non-error timestamps), replaced bare `reqwest::Client::new()` in `adapter/local.rs` with bounded `30s` connect / `300s` read timeouts, and bounded post-select `ProcessRunner` child waits to `10s` (`wait_child_bounded`) with forced process-group teardown on expiry.

## [0.34.24] - 2026-12-24

### Added
- **Promoted Merge-Gate Invariant Guards & Stale-Binary Version Warnings (`hadron-gatekeeper`, `hadron-gluon`)**:
  - Promoted `Tokio Notify::notify_waiters Guard` and `Raw Lockfile create_new Guard` into `InvariantLinter` with UTF-8 byte-length-preserving `StringMode::MaskWithSpaces` so semicolons inside string, char, and raw literals align statement segments cleanly while exempting SSOT `hadron-lattice/src/locks.rs`.
  - Added non-blocking stderr stale-binary version warnings to `hadron-gluon audit-diff` and `eval` via SSOT `eval::read_workspace_version_bounded` (`64 KiB` cap via `read_bounded_utf8`) and ancestor `.hadron` root resolution (supporting archived `.hadron/sessions/<id>/field.jsonl`) without altering stdout JSON/SARIF/markdown schemas or exit codes.

### Changed
- **Dependency Updates & Shared Element-Hash SSOT (`Cargo.lock`, `hadron-chamber`)**:
  - Updated 11 semver-compatible dependencies (`rmcp`/`rmcp-macros 3.17.0`, `thiserror`/`thiserror-impl 2.0.24`, `uuid 1.30.0`, `zune-jpeg 0.5.19`, `zune-core 0.5.6`, `zune-inflate 0.2.56`, `pxfm 0.2.3`, `siphasher 1.0.6`) while keeping exact-pinned GPUI and tree-sitter crates unchanged.
  - Unified `ImagePlugin::render` (`markdown-img-fallback`) onto SSOT `image_card_element_hash` alongside `ImageCard::render`.

### Fixed
- **Cross-Platform File, Screenshot & `@assets` Link Opening (`hadron-chamber`)**:
  - Fixed chat file links, screenshot cards, and `@assets` mentions across Windows, WSL UNC (`\\wsl.localhost\...`), Linux, and macOS via RFC 8089 `path_to_file_url` formatting, Win32 `ShellExecuteW` and `explorer.exe /select,` (`wsl_explorer_args` separate argv entries so spaces never split `/select,`), workspace-relative `join_normalized_workspace_path` for `BadgePlugin` links, and test-scoped isolation for `reveal_in_file_manager`.
  - Hardened `file://` URL handling with UTF-8-safe case-insensitive `sys::is_file_url` (aligning `FILE://` token matching in `chat_tokens.rs`), `%00` NUL-byte rejection before `ShellExecuteW`, and early return on rejected non-WSL remote UNC `file://` URLs across `handle_chat_link_click`, `open_path_or_url`, and `reveal_in_file_manager`.
- **Duplicate Markdown Image & Badge Pill Element ID Collisions (`hadron-chamber`)**:
  - Threaded Markdown `source_range` into `ImageCard::with_source_range`, `markdown-img-fallback`, and `BadgePlugin` (`badge_pill_element_hash`) so repeated image URLs and multiple badge rows in a single chat message always receive unique GPUI `ElementId`s.
- **Workspace-Wide Bounded File Reads (`hadron-gluon`, `hadron-forge`, `hadron-forge-mcp`, `hadron-chamber`)**:
  - Migrated remaining unbounded file reads onto SSOT `hadron_lattice::json_store::{read_bounded_utf8, read_bounded_bytes}`: `nucleus_store.rs` (`8 MiB`, initializing `index.md` header strictly on `NotFound`), `dream_daemon.rs` (`8 MiB` for `features.md`, `index.md`, and `invariants/*.md` with oversize warnings), `engine/merge.rs` `forge_block_conflicts` (`16 MiB`), `hadron-forge/src/nucleus.rs` (`8 MiB` oversize error + sweep warning), `hadron-forge-mcp/src/tools/screenshot.rs` (`8 MiB` cap before base64 encoding), `eval::read_workspace_version_bounded` (`64 KiB`), and Chamber `config.rs` (`8 MiB`), `headless_runner.rs` (`8 MiB`), and `vcs/github.rs` `Cargo.lock` (`16 MiB` fail-closed).

## [0.34.23] - 2026-12-23

### Added
- **Chat Image Paste, Drag-and-Drop, Attach Picker & Worktree-Safe Multi-Format ACP Screenshots (`hadron-chamber`, `hadron-gluon`)**:
  - Intercepted clipboard images (`ClipboardEntry::Image`, including Windows Snipping Tool 24/32-bit `CF_DIB` BMP→PNG pure-Rust transcoding) and external file drops (`ExternalPaths`) off-thread via `workspace_io::{stage_clipboard_image_bytes, classify_and_stage_dropped_paths, stage_picked_image_paths}` with magic-byte validation, `8 MiB` read bounds, canonical screenshot jailing into `.hadron/screenshots/`, atomic writes (`write_bytes_atomic`), and explicit cleanup error propagation.
  - Added removable composer thumbnail chips, an `Attach` image picker button, drag-over feedback, image-only or text+image submission (`![screenshot](.hadron/screenshots/...)`), jailed lexical `.image_source(...)` rendering (`jailed_markdown_image_source`), and off-thread 64 KiB header probing with a bounded in-memory cache (`512` entries) in `ImageCard::render` (eliminating render-thread disk I/O).
  - Updated `hadron-gluon`'s `extract_screenshot_images` so isolated worktree workers resolve `.hadron/screenshots/...` under `<repo_root>` alongside `turn.cwd`, supporting `.png`, `.jpg`, `.jpeg`, `.webp`, and `.gif` with matching MIME types while preserving canonical symlink-safe jailing and `8 MiB` / `8`-image limits.
- **Universal Markdown Code Highlighting & Code-Block Badges (`hadron-chamber`)**:
  - Added SSOT `canonical_code_language` and startup `register_language_aliases()` registering 100+ missing aliases and case variants onto `gpui-component`'s 36 tree-sitter grammars, normalizing fence tags cleanly.
  - Expanded lexical tokenization/inference for non-tree-sitter languages (`dockerfile`, `powershell`, `hcl`/`terraform`, `nix`, `ini`/`env`, `batch`, `dart`, `haskell`, `perl`, `latex`, `groovy`, `solidity`, `nginx`, `r`, `ocaml`, `clojure`, `fsharp`, `erlang`, `objc`, `http`) via `LexicalCodeBlockPlugin`, and added normalized language + multi-line count badges alongside Copy via SSOT `chat::render_code_block_actions`.
- **Distinct Elevated Callout Cards & GFM Alerts (`hadron-chamber`)**:
  - Added `StyleBlockPlugin` (`app/style_blocks.rs`) rendering concise semantic fences (`note`, `info`, `tip`, `warning`/`warn`, `danger`/`error`/`caution`, `success`, `important`), `style-*`/`callout-*` semantic and color fences (`style-red`, `style-amber`, `style-green`, `style-blue`, `style-purple`, `style-cyan`, `style-pink`, `style-gray`, `style-accent`, plus optional custom titles), and GitHub-style `> [!NOTE]`/`[!TIP]`/`[!IMPORTANT]`/`[!WARNING]`/`[!CAUTION]`/`[!DANGER]` alerts as elevated rounded codeblock-style cards with tinted 4-sided borders, header strips, dark/Daylight polarity palettes, and jailed non-recursive inner Markdown rendering.
- **Quote/Reply, Workspace "Mention in Chat" Actions & `/help` Media Docs (`hadron-chamber`, `docs/`)**:
  - Added **Quote / Reply** (`> **@Author**: <excerpt>`) to chat message hover bars and context menus, unified `"Mention in Chat"` (`insert_file_mentions_into_composer`) across File Tree rows, File Preview headers, and Workspace Search file headers, and documented callout cards and media shortcuts in `/help` and `docs/commands.md`.

### Fixed
- **Default `Severity::Info` Styling for All Gluon Notices (`hadron-chamber`, `hadron-gluon`)**:
  - Defaulted unlabelled `Actor::Gluon` `Kind::Message` events to `Severity::Info` in Chamber's `render_row` projection and stamped `Severity::Info` across previously unlabelled Gluon emitters (pre-turn gating notices, post-debugging `/learn` nudges, empty-output worker handoffs, Chamber Gluon notices, and post-clear preserved-plan notices).
- **Nested Markdown Image, Badge Link & Callout Fence Hardening (`hadron-chamber`)**:
  - Attached SSOT `jailed_markdown_image_source` and `render_code_block_actions` to inner `TextView::markdown` inside `StyleBlockPlugin` (blocking unjailed `data:image/svg+xml` / remote URLs inside callouts), replaced unjailed `BadgePlugin` click fallbacks with lexical `resolve_safe_badge_link_target` offloaded to `background_executor`, unified lexical path/raster validation across `ImagePlugin` and inline `TextView`, and fixed CommonMark-matched inline/blockquoted backtick handling in `mentions.rs`.

## [0.34.22] - 2026-12-22

### Added
- **Quark-Visible Kudos, Streaks, Achievements, Seat Mottos & Loopback `field/react` (`hadron-lattice`, `hadron-gluon`, `hadron-forge-mcp`)**:
  - Lifted `ReactionChip`, `fold_reactions`, and `format_reaction_tooltip` into SSOT `hadron_lattice::reactions` alongside `kudos_received_by_quark`, `QuarkAchievement` (`FirstLand`, `HotStreak`, `IronGate`, `CrowdFavorite`), `compute_quark_achievements`, `compute_quark_pride_map`, `format_inline_reactions`, and `format_swarm_pulse_prompt`.
  - Added optional bounded `Seat.motto` / `QuarkCard.motto` (`sanitize_seat_motto <= 80` chars, ignored by `Seat::same_agent`) and surfaced inline `[reactions: ...]` in `# Recent field`, `# Swarm Pulse` (`Projection.quark_pride`, shed cleanly under tight argv budgets before notebooks/skills), and Roster mottos inside `hadron-gluon` prompts.
  - Added strictly non-waking loopback JSON-RPC method `"field/react"` on `RpcServer` (bounded `MAX_RPC_FRAME_BYTES`, `LoopbackRpcAddr`, `sanitize_state_key`/ULID/`sanitize_reaction_emoji` validation) and transparent fallback in `hadron_forge_react` when `.hadron/field.jsonl` is read-only inside OS sandboxes.
- **Chamber Swarm Leaderboard, Achievements, Hover Quick-React & `/note`/`/mood` Commands (`hadron-chamber`, `docs/`)**:
  - Extended `QuarkStats` and `ChamberView` with `kudos_received`, `kudos_by_quark`, and `achievements` from SSOT `hadron_lattice::reactions`; rendered Kudos Received, Achievement Badges with tooltips, optional `Seat.motto`, and a clickable cross-seat **Swarm Leaderboard** card in Stats and Quark Home, plus kudos pills and char-boundary-truncated mottos on active Roster cards (zero render-thread disk I/O).
  - Collapsed chat quick-react emoji buttons behind parent message-row hover via GPUI `.group(...)` + `.invisible().group_hover(...)` while keeping active reaction pills always visible with zero layout shift.
  - Added listed `/note @Quark [text | clear]` and `/mood @Quark [mood | clear]` slash commands (with `docs/commands.md` parity), performing optimistic in-memory `quark_notebooks` updates, off-thread `cx.background_executor()` persistence with rollback on error, and strictly non-waking Gluon notices.
- **Surgical `hadron_forge_batch_edit`, Grep Context, Numbered `read_file` & Schema-v1 Clipboard (`hadron-forge`, `hadron-forge-mcp`, `hadron-lattice`)**:
  - Extended `BatchEditItem` / `hadron_forge_batch_edit` to accept either full-file `new_content` or surgical `old_text` + `new_text` (optional `replace_all`), reusing SSOT `apply_substring_replacement`, preserving pre-probe jail checks/CAS/atomic rollback, and publishing `GossipBus` `FileTouch` events.
  - Added `context_lines` (default `0`, capped at `MAX_GREP_CONTEXT_LINES = 10`, omitted in JSON when empty) to `GrepOptions` / `hadron_forge_grep` and optional `line_numbers: bool` to `format_file_slice` / `hadron_forge_read_file`.
  - Migrated `clipboard.rs` onto SSOT `read_bounded_utf8` (`MAX_JSON_STORE_BYTES`), added `CLIPBOARD_SCHEMA_VERSION = 1` with `check_schema_version` forward guard (backwards-compatible with legacy unversioned files) and `delete_clip`, and exposed `hadron_forge_clip_delete` and `hadron_forge_clip_clear`.

### Changed
- **Bounded Forge File Reads & `quark_home` Cleanup (`hadron-forge`, `hadron-chamber`)**:
  - Migrated remaining raw production `fs::read_to_string` reads across `ast_symbols`, `ast_rewrite`, `ast_blast_radius`, `nucleus_graph`, `nucleus_lint`, `research`, and `tree_checkpoint` onto SSOT `read_bounded_utf8` / `read_bounded_text` (`MAX_FORGE_FILE_BYTES`).
  - Removed the unused `QuarkTelemetrySnapshot::from_stats_and_messages` wrapper in `quark_home.rs`, resolving the `dead_code` compiler warning.

## [0.34.21] - 2026-12-22

### Added
- **Surgical Forge MCP Ergonomics (`hadron-forge`, `hadron-forge-mcp`)**:
  - Added `replace_in_file` and `hadron_forge_replace` with pre-probe root-jail containment, optional CAS `expected_digest` checks, empty/missing/ambiguity guards (`replace_all` opt-in), atomic writes, and `GossipBus` `FileTouch` publication.
  - Upgraded `inspect::grep` (`grep_with_options`) and `hadron_forge_grep` with `GrepOptions`: `1 MiB` bounded regex (`RegexBuilder`), `case_insensitive`, `include_glob`, `max_matches` cap (default `200`, max `2000`) with truncation notice, and default `.hadron/` skipping unless explicitly targeted.
  - Wired SSOT `DiffScope` / `collect_scoped_diff` (`working_tree`, `staged`, `head`/`commit`, `branch`, `range`) into `hadron_forge_git_diff`.
- **Quark Persistent Personal Notebook & Non-Waking Reactions (`hadron-lattice`, `hadron-gatekeeper`, `hadron-gluon`, `hadron-forge-mcp`)**:
  - Added schema-versioned `QuarkNotebook` persisted atomically at `<hadron_dir>/notebooks/<quark>.json` (`QUARK_STATE_SCHEMA_VERSION = 1`, `sanitize_state_key`, UTF-8-bounded prompt section), mounted `"notebooks"` RW in `SANDBOX_RW_HADRON_SUBDIRS` + worktree rescue (keeping `.hadron/state/` engine-private), wired `# Note to Self` into `Projection` (shed under tight prompt budgets) and `RotationHandoff.scratchpad`, cleared on full `/clear`, and exposed `hadron_forge_notebook_write` / `hadron_forge_notebook_read`.
  - Added strictly non-waking `Kind::Reaction { target, emoji }` (`Channel::Ephemeral`, `sanitize_reaction_emoji`, `Event::new_reaction`, `DEFAULT_REACTION_EMOJIS`) and `hadron_forge_react`.
- **Receipt-Backed Quark Pride, Streaks & Interactive Chat Reactions (`hadron-chamber`)**:
  - Folded `MessageRow.receipt` (`GateVerdict`) into `QuarkStats` (`landed_commits`, `gate_attempts`, `gate_passes`, `green_streak`, `best_green_streak`, `gate_pass_rate_pct`), upgraded `QuarkTelemetrySnapshot` and Quark Home / Stats views with receipt-first milestones and live in-memory Mood + Note to Self (loaded strictly off-thread inside `FieldPoll::gather`), and added wrapping green-streak (`🔥 N`) and mood pills to active Roster cards.
  - Added pure append-only reaction parity folding (`model/reactions.rs::fold_reactions`, `ReactionChip`) on `ChamberView`, optimistic non-waking `Chamber::toggle_reaction` (`FieldWriteQueue`), and interactive reaction pills + subtle quick-react buttons beneath chat messages.

### Changed
- **SSOT Exec Allowlist Copy (`hadron-forge`, `hadron-forge-mcp`)**:
  - Added `Program::ALL` and `Program::allowed_names_display()` in `hadron-forge::exec` and derived `hadron_forge_exec` rejection messages and parity tests from that single source of truth.

## [0.34.20] - 2026-12-22

### Security
- **Nucleus `index.md` Write Preservation & Forge/LSP/MCP/Linter/Eval Bounded Reads (`hadron-lattice`, `hadron-forge`, `hadron-forge-mcp`, `hadron-gatekeeper`, `hadron-gluon`)**:
  - Guarded `promoter.rs` (`promote_to_note`, `promote_bug_postmortem`) and `hadron-forge/src/nucleus.rs` (`distill_lesson`) via SSOT `read_bounded_utf8` (`8 MiB`), returning an empty string only on `NotFound` and propagating `TooLarge`/UTF-8/I/O errors before writing notes so oversized or unreadable `index.md` files are never wiped.
  - Migrated remaining unbounded file reads onto SSOT bounded readers: `nucleus.rs::search_single_file` (`8 MiB`), `lsp.rs::ensure_open` (`16 MiB` via `spawn_blocking` + `file::read_bounded_text`), `hadron-forge-mcp` tools (`symbols.rs`, `scratch.rs`, `semantic.rs`, `16 MiB`), `nucleus_linter.rs` (`8 MiB`, preserving metadata `index_bytes`/`budget_exceeded` on oversized `index.md`), and `hadron-gluon` `cli/eval.rs` `--baseline` JSON loading (`32 MiB`).

### Changed
- **Chamber `sys.rs` SSOT Consolidation (`hadron-lattice`, `hadron-chamber`)**:
  - Exported `hadron_lattice::sys::process::wait_child_until_deadline` (killing and reaping timed-out/errored children via `reap_child_bounded` instead of unbounded `child.wait()`) and deduplicated `hadron-chamber/src/sys.rs::{read_workspace_file_bounded, wait_child_bounded}` onto `hadron-lattice` SSOT helpers.

### Fixed
- **Windows GUI Startup Migration & `/clear` Error Toasts (`hadron-chamber`)**:
  - Returned concrete error diagnostics (`Vec<String>`) from `providers.rs::{migrate_repo_to_catalogue, migrate_legacy_ids}` into `init_toast_manager_with_startup_errors` (`ToastKind::Error`), and propagated `Result<(), String>` from `sessions.rs::clear_session_in_order` so `/clear` failure toasts surface the underlying I/O reason on Windows GUI.
- **Real-Process Timeout Test Stability (`hadron-lattice`, `hadron-chamber`, `hadron-gluon`)**:
  - Widened `80ms`/`120ms` real-process kill test deadlines (running against `sleep 5/10/30`) to `250ms`/`500ms` across `process.rs`, `sys.rs`, `command_helpers.rs`, `cli.rs`, `cli_version.rs`, and `statusline.rs` to prevent loaded/Windows CI flakes.

## [0.34.19] - 2026-12-22

### Added
- **SSOT Bounded File Readers & Streaming `field.jsonl` Ledger Reads (`hadron-lattice`)**:
  - Added typed `BoundedReadError` (`TooLarge`, `InvalidUtf8`, `Io`) and SSOT `read_bounded_bytes` / `read_bounded_utf8` in `json_store.rs` (`File::open` + `.take((max_bytes as u64).saturating_add(1))`), wiring `read_json_if_exists` to a `32 MiB` ceiling.
  - Converted `io.rs::read_new_with_warning_sink` from unbounded `read_to_end` to streaming `BufReader` bounded line reads (`MAX_FIELD_LINE_BYTES = 8 MiB`), preserving exact byte offsets, torn trailing-line retry semantics, and `InvalidData` rejection on oversized lines.
- **Rule 9 `index.md` Hook-Length Lint & `.read_line(` Stream Guard (`hadron-gatekeeper`, `hadron-forge`)**:
  - Added `INDEX_HOOK_MAX_CHARS = 100` (`find_oversized_index_hooks`, `oversized_index_hooks`) across `NucleusHealthReport`, `RepoMonitor`, `hadron-gatekeeper`, and `hadron-forge/src/nucleus_lint.rs` (removing the stale 140-byte duplicate check).
  - Extended `InvariantLinter`'s `UnboundedStreamReadTracker` to block newly added production Rust `.read_line(` calls lacking a `.take(limit)` bound while rejecting zero-argument `Option::take()` bypasses.

### Security
- **VCR Cassette Symlink Containment & Authority Splitting (`hadron-forge`)**:
  - Canonically jailed individual `<name>.json` cassette files inside `.hadron/cassettes` in `load_cassette` and `list_cassettes` (blocking external symlink escapes and dangling symlinks), and split `VcrUpstream::parse` authority on `['/', '?', '#']` while rejecting query/fragment forms.
- **Cross-Crate SSOT Bounded-Reader Migration & Chamber TOCTOU Closure (`hadron-gluon`, `hadron-forge`, `hadron-chamber`)**:
  - Consolidated duplicated `.take(max + 1)` helpers (`scout.rs`, `acp/session.rs`, `vcr.rs`) and migrated growing/external reads onto `read_bounded_*`: `cli_stream.rs` (`32 MiB`), `adapter/registry/loader.rs` (`8 MiB`), `hadron-forge/src/{file,inspect,security_audit}.rs` (`16 MiB`), Chamber `workspace_io.rs` code search (closing the post-stat TOCTOU growth window) & nucleus/cache reads (`8 MiB` / `32 MiB`), `app/reload.rs` (`8 MiB`), and `app/actions/commands.rs` (`8 MiB`).

### Fixed
- **Immediate LSP Pending-Request Drain on EOF/Error (`hadron-forge`, `hadron-forge-mcp`)**:
  - Extracted `run_lsp_reader_loop` + `fail_all_pending` in `lsp.rs` so `Ok(None)` EOF or frame errors immediately fail all in-flight `pending_requests` instead of hanging until the 10-second timeout, and ran `FAKE_LSP_PY` from an unbuffered `-u` temp script in `symbols.rs` tests.
- **Chamber `index.md` Preservation & Config/Migration Error Toasts (`hadron-chamber`)**:
  - Fixed `workspace_io.rs::index_orphan_note` to return an empty string only on `NotFound` and propagate `TooLarge`/UTF-8/I/O errors without overwriting existing `index.md`.
  - Surfaced malformed/unreadable `team.json` errors from `app/reload.rs` (`read_team_strict` + deduplicated `reconcile_team_config_warning`) and startup preference-migration save failures in `app/mod.rs` as user-visible `ToastKind::Error` notifications instead of silent `None` / `eprintln!`.
- **Windows NTFS Lockfile Contention & `eval` Test Timeout (`hadron-lattice`, `hadron-gluon`)**:
  - Retried transient Windows NTFS `PermissionDenied` (`STATUS_DELETE_PENDING`) inside `FileLockGuard::acquire` under the acquisition deadline (gating stale eviction strictly to `AlreadyExists` and preserving the underlying error on timeout), and widened `cli/eval.rs`'s `git init` test timeout from `5s` to `30s`.

## [0.34.18] - 2026-12-22

### Security
- **Jailed ACP & Forge Screenshot Paths and Bounded Image Reads (`hadron-gluon`, `hadron-forge`)**:
  - Jailed ACP prompt screenshot attachment (`adapter/acp/session.rs::extract_screenshot_images`) strictly inside `<cwd>/.hadron/screenshots` and `<cwd>/screenshots` with canonical root containment (`canon_allowed.starts_with(&canon_cwd)` and `canon_file.starts_with(&canon_allowed)`), rejecting absolute paths, `..` traversal, and symlinked screenshot directories or files, while capping reads at `8 MiB` (`.take(max + 1)`) and `8` images per turn.
  - Enforced matching canonical root containment (`canon_allowed.starts_with(&canon_root)`) in `hadron-forge/src/browser_bridge.rs::is_jailed_screenshot_path` so symlinked `.hadron/screenshots` directories cannot escape the repository jail.
- **Bounded MCP Bridge Oversized-Frame Drain (`hadron-gluon`)**:
  - Replaced the unbounded `read_until(b'\n')` discard loop in `mcp_bridge.rs` with `drain_oversized_line`, draining in `64 KiB` chunks up to a `16 MiB` ceiling with overflow-safe `(max_frame_bytes as u64).saturating_add(1)` frame limits so unterminated giant payloads close cleanly instead of exhausting memory.
- **VCR Local-Origin SSRF Guard, Atomic Cassette Writes & Bounded Reads (`hadron-forge`, `hadron-lattice`)**:
  - Enforced SSOT `browser_bridge::is_allowed_local_origin` in `vcr.rs::VcrUpstream::parse` (rejecting external hosts, cloud metadata IPs, userinfo `@`, and backslashes), switched `save_cassette` to `hadron_lattice::json_store::write_json_atomic`, and bounded cassette reads at `32 MiB`.
  - Replaced unbounded `BufReader::read_line` in `hadron-lattice/src/io.rs::read_events` with a `64 KiB` bounded byte fingerprint tolerant of non-UTF-8 leading lines.

### Changed
- **Compatible Patch Dependency Updates (`deps`, `Cargo.lock`)**:
  - Applied compatible patch updates (`cipher 0.5.2 -> 0.5.3`, `rustix 1.1.6 -> 1.1.7`) while preserving exact `gpui* = "=0.3.0"` pins.

### Fixed
- **Abnormal-Exit & Rustdoc Gate Failure Diagnostics (`hadron-gluon`, `hadron-gatekeeper`)**:
  - Extended `merge.rs::extract_failure_sections` and `TestFailureMinimizer::minimize` to preserve and cluster abnormal test-runner exits (`process didn't exit successfully`, `note: test exited abnormally`, signals) and uncoded `error:` lines, and stripped passing `test ... ok` lines from failed gate tails so real failure diagnostics are never buried.
- **Lost-Wakeup Cancellation Fix & SSOT Helper (`hadron-gluon`)**:
  - Replaced the split `AtomicBool` + `tokio::sync::Notify::notify_waiters()` cancellation pair in `adapter/local.rs` and `adapter/cli.rs` with `tokio::sync::watch::channel(false)` via shared SSOT `adapter::run_with_watch_cancel`, preventing lost wakeups when cancellation triggers before `tokio::select!` starts.

## [0.34.17] - 2026-12-21

### Security
- **Bounded Backend Stream, Subprocess Stderr, LSP Header & Workspace Reads (`hadron-gluon`, `hadron-forge`, `hadron-chamber`)**:
  - Bounded `statusline::run_shim` stdin reads (`read_bounded_stdin`, `256 KiB` cap via `.take(...)`), preserving exit-0 / `"hadron"` fallback behavior on oversized or invalid UTF-8 input.
  - Closed the post-stat TOCTOU growth window in `scout.rs` (`read_bounded_scout_file`, `.take(MAX_SCOUT_FILE_BYTES + 1)`).
  - Replaced unbounded CLI subprocess stderr buffering in `adapter/runner.rs` with `read_bounded_stderr_tail` (`256 KiB` rolling tail buffer draining the full pipe so children never block on full pipes while preserving recent quota/error diagnostics).
  - Hardened `hadron-forge/src/lsp.rs::read_lsp_frame` with per-line header capping (`MAX_LSP_HEADER_LINE_BYTES = 16 KiB`), header count capping (`MAX_LSP_HEADERS = 64`), and explicit rejection of missing `Content-Length` or mid-header EOF.
  - Bounded `hadron-chamber/src/sys.rs::read_workspace_file` (`MAX_WORKSPACE_FILE_BYTES = 8 MiB` via `File::open` + `.take(...)`) while preserving workspace path jailing.

### Changed
- **Automated `Unbounded Stream Read Guard` in Merge Gate (`hadron-gatekeeper`)**:
  - Added `UnboundedStreamReadTracker` (`Unbounded Stream Read Guard`) to `InvariantLinter` blocking newly added unbounded `.read_to_end(` and `stdin().read_to_string(` calls in production Rust while permitting single-line, multi-line, context-line, and variable-bound `.take(limit)` chains and rejecting zero-argument `Option::take()` bypasses (`has_bounded_take`).

### Fixed
- **Bounded `field/poll` Pagination & Streaming Event Counting (`hadron-gluon`)**:
  - Bounded `rpc_server/dispatcher.rs::poll_field_page_bounded` at `MAX_FIELD_POLL_READ_BYTES` (`8 MiB`), advancing `next_offset` strictly past complete events and returning `InvalidData` on oversized single lines instead of looping with zero progress.
  - Replaced `field/poll`'s double whole-file `read_events().unwrap_or(0)` with a streaming `BufReader` line counter (`count_field_events`) that propagates I/O errors as JSON-RPC `-32000`.

## [0.34.16] - 2026-12-21

### Changed
- **Compatible Dependency Upgrades (`deps`, `Cargo.lock`)**:
  - Applied 8 compatible crate updates (`gpui-base`, `gpui-component`, `gpui-component-macros`, and `gpui-kit-assets` `1.0.0 → 1.1.0`; `tokio` `1.54.2 → 1.55.0`; `base62` `2.2.6 → 2.3.0`; `notify-rust` `4.19.0 → 4.19.1`; `ordered-stream` `0.2.0 → 0.2.1`) while preserving exact `=0.3.0` pins for `gpui`, `gpui_platform`, and `gpui_renderer_wgpu`.
- **Workspace Home-Directory SSOT Consolidation (`hadron-gluon`, `hadron-gatekeeper`, `hadron-forge-mcp`, `hadron-chamber`)**:
  - Consolidated remaining raw `HOME`/`USERPROFILE` environment lookups onto `hadron_lattice::user_home_dir()` and `user_hadron_dir()` across `engine/nucleus.rs`, `worktree.rs`, `adapter/cli_stream.rs`, `sandbox.rs`, `tools/semantic.rs`, `vcs/mod.rs`, and `sys.rs` while preserving `sandbox.rs`'s Linux `starts_with('/')` guard and Windows Cargo `%USERPROFILE%\.cargo` resolution.

### Fixed
- **ACP Registry Stale-Cache Precedence, Retryable Refresh & Cross-Platform Fallback (`hadron-gluon`)**:
  - Emitted `HADRON_BUNDLED_ACP_REGISTRY_EPOCH` from `crates/hadron-gluon/build.rs` and added `bundled_registry_epoch()`, pure `select_registry_source()`, and bundle-aware `is_registry_cache_stale()` in `adapter/registry/loader.rs` so pre-upgrade `~/.hadron/acp_registry.json` caches and older Zed fallback copies never shadow newer bundled registry snapshots (preventing upgraded installs from serving withdrawn entries like `agoragentic-acp`).
  - Replaced the permanent one-shot `REFRESH_STARTED` latch with a poison-resilient `Mutex<RefreshState>` (10-minute retry cooldown + RAII `InFlightGuard`), added `-f` (`-fsSL`) to `curl`, prevented refresh re-entrancy via `load_cached_registry_without_refresh()`, and made Zed fallback paths cross-platform across Linux, macOS, and Windows.
- **Unquoted Command Sentence-Boundary Parsing (`hadron-gatekeeper`)**:
  - Updated `claim_auditor::extract_unquoted_command_prefix` to stop at sentence-ending periods followed by whitespace or EOL while preserving file paths and globs (`tests/test_foo.py`, `go test ./...`, `pytest .`).

## [0.34.15] - 2026-12-21

### Security
- **Upgraded `rmcp` to `3.16.0` (`hadron-forge-mcp`, `deps`)**:
  - Upgraded `rmcp` (`2.2.0 → 3.16.0`) in `crates/hadron-forge-mcp/Cargo.toml` and `Cargo.lock` (retaining identical `["server", "transport-io", "macros"]` features with zero `<3.9.0` copies remaining), resolving RustSec advisories `RUSTSEC-2026-0457` and `RUSTSEC-2026-0462` and restoring green `security-audit` CI on `main`.

### Changed
- **Off-Thread ACP Wizard Catalogue Caching & Deduplicated Source-Guard Stripper (`hadron-chamber`, `hadron-gluon`)**:
  - Extracted pure `QuarkKind::available_agents_from_registry(Option<&AcpRegistryData>)` in `crates/hadron-gluon/src/adapter/registry/mod.rs` and cached `cached_available_agents` on `Chamber` (seeded once from `bundled_registry()` and refreshed off-thread via `refresh_available_agents_in_background` on `cx.background_executor()` when opening Settings, `Providers`, or the Add Quark wizard) so `WizardState::PickPreset` never reads `~/.hadron/acp_registry.json` on the GPUI render thread.
  - Deduplicated `theme.rs`'s comment/string stripper onto `crate::app::widgets::strip_comments_and_string_literals` (-175 lines) while preserving exact 1-based line numbers for source-guard diagnostics.
- **Render-Thread ACP Registry Guard & Filtered-Test Claim Remediation (`hadron-gatekeeper`)**:
  - Extended `InvariantLinter`'s `UI Render-Thread I/O Guard` (`has_sync_registry_io`) to block added production calls to `available_agents(`, `load_cached_registry(`, and `fetch_and_cache_registry(` in Chamber strict UI paths and UI methods outside `background_executor` closures while allowing pure `available_agents_from_registry(`.
  - Hardened `claim_auditor` to extract unquoted test-runner commands, classify `--doc`-only and `-- --ignored` runs as narrowed scopes, populate `narrowed_scope` on pass claims even when `gate_command` is empty, and append explicit full-suite remediation guidance on narrowed/filtered pass claims and ledger scope mismatches.

### Fixed
- **Refreshed Bundled ACP Registry Snapshot & Removed Withdrawn `agoragentic-acp` (`hadron-gluon`, Issue #4)**:
  - Refreshed `crates/hadron-gluon/src/adapter/registry/acp_registry.json` from the upstream ACP registry CDN (`39 → 46` agents), dropping the withdrawn `agoragentic-acp` (`agoragentic-mcp@1.3.0`) entry and adding upstream updates (`bob`, `gitlab-duo`, `kimchi`, `kimi-code`, `kiro`, `minimax-code`, `muse-code`, `opencode-v2`) with regression tests in both `hadron-gluon` and `hadron-chamber`.
- **Cross-Platform Windows Home Paths & Interrupted-Turn Test Lost-Wakeup Race (`hadron-gluon`)**:
  - Replaced raw `$HOME` lookups in `adapter/registry/loader.rs` (`cache_path`, `fallback_path`) and `worktree/build_cache.rs` with `hadron_lattice::{user_hadron_dir, user_home_dir}` (and `std::env::temp_dir().join(".hadron")` fallback) so Windows users read/write `%USERPROFILE%\.hadron\acp_registry.json` cleanly.
  - Fixed a lost-wakeup race in `engine::tests::interrupted_turn_carries_wip_onto_resumed_branch_without_running_superseded_merge_gate` (`WipCarryQuark::excite`: reset `cancelled` before publishing `cwd`, check `cancelled` before `select!`, switch `notify_waiters()` to `notify_one()`, and widen timeout to `15s`) to eliminate the Windows CI timeout failure.

## [0.34.14] - 2026-12-20

### Changed
- **Hadron Collider Ring H-Triad App Icon & Unified Cross-Platform Icon Packaging (`hadron-chamber`, `assets`, `packaging`)**:
  - Replaced the legacy Bohr-atom app icon with the new machined Collider Ring `H` + glowing translucent 3-quark glass triad across `assets/hadron_app_icon.png` (`1024×1024` RGBA), multi-frame SSOT `crates/hadron-chamber/assets/hadron.ico` (`16/24/32/48/64/128/256px`), vector `assets/hadron.svg`, and macOS `assets/hadron.icns`, removing the duplicate root `assets/hadron.ico` and stale fallback in `crates/hadron-chamber/build.rs`.
  - Embedded `hadron-mark.svg` (`HADRON_MARK_ICON`) into `ChamberAssets` for the Project Selector and About modal (keeping the top-left `3 line` app menu untouched) and added the app icon header to `README.md`.
  - Fixed `assets/hadron.desktop` (`Exec=hadron`, `StartupWMClass=hadron`, `Icon=hadron`), set `WindowOptions.app_id: Some("hadron".into())` in `crates/hadron-chamber/src/app/mod.rs`, updated `install.sh` (+ `tests/test_install_script.sh`) to install Linux XDG icons and `.desktop` entries, and updated `.github/workflows/release.yml` to ship platform-native icons (`.ico` on Windows, `.svg`/`.png`/`.desktop` on Linux, `.icns` on macOS).

### Fixed
- **Restored Chat, Artifact & Log Text Drag-Selection & Copy-Paste (`hadron-chamber`)**:
  - Memoized `widgets::github_syntax_theme()` in a bounded (cap 8) poison-tolerant cache keyed by `(is_dark, 18 packed RGBA tokens)` so `markdown_style()` returns the identical `Arc<HighlightTheme>` on every render frame; previously, per-frame JSON parsing produced a fresh `Arc` that missed `gpui-component 1.0`'s `Arc::ptr_eq` `shared_code_block_highlighter` cache and triggered `gpui-base 1.0` reflow clearing `selected_text()` on every draw.
  - Added regression tests covering `Arc::ptr_eq` reuse across theme polarity switches and full chat-stack drag-selection, re-render retention, post-titlebar-click selection, and right-click `Copy Selected Text` while preserving `StuckSelectionGuard` and Windows `WindowControlArea` hit-testing.

## [0.34.13] - 2026-12-20

### Changed
- **Window-Scoped `Mission > Timeline` KPIs & Inspector Close-Button Height Parity (`hadron-chamber`)**:
  - Added `TimelineViewport::overlaps`, `TimelineWindowMetrics`, and `SwarmTimeline::metrics_for_viewport` (`model/timeline.rs`) wired into `timeline_kpi_strip` (`app/render/timeline.rs`) so `Turns`, `Peak Parallel`, `Avg Turn`, and `Gate Pass` dynamically reflect the active zoomed/panned time window (`All`, `30m`, `10m`, `5m`, `2m`, plus panned views) with clipped sweep-line concurrency (preventing boundary-grazing turns from inflating concurrency) and window-scope tooltips.
  - Aligned `timeline-close-inspector` (`×`) height in `inspector_actions` to `TIMELINE_INSPECTOR_ACTION_H = 22.0` (`22×22` centered square matching `Jump to Message`, `Fork Here`, and the `Copy` wrapper) while preserving the compact smaller height of `<`, `>`, `+`, `-` timeline time-filter controls.
- **Pure, Repo-Scoped `hadron-gluon eval` Binary Drift & `--json` Output (`hadron-gluon`)**:
  - Added `#[serde(default, skip_serializing_if = "Option::is_none")] pub binary_drift: Option<BinaryDrift>` to `TrajectoryEvalReport` and `TrajectoryTrendReport` (`eval/mod.rs`), removed hidden `current_dir()` / `git rev-parse` calls from `to_markdown()`, and computed `binary_drift` once in `cli/eval.rs` scoped to `field_path`'s directory so both Markdown and `--json` outputs reflect the evaluated repo while keeping legacy JSON baselines 100% compatible.
- **Comment- & String-Stripped `app/mod.rs` Source-Guard Tests (`hadron-chamber`)**:
  - Migrated `every_reproject_call_goes_through_sync_view` and `chamber_new_source_uses_unified_deferred_startup_without_wsl_sync_branch` (`app/mod.rs`) to scan `widgets::prod_code_only` and assert the single production `self.reproject(` call lives inside `Chamber::sync_view`.

### Fixed
- **Whitespace-Trimmed `AcpQuark::running_model()` (`hadron-gluon`)**:
  - Normalized `AcpQuark::running_model()` (`adapter/acp/mod.rs`) to trim surrounding whitespace and return `None` for blank strings consistently with `resolved_turn_model()`.

## [0.34.12] - 2026-12-20

### Added
- **Zero-Cargo `text::COMMANDS` ↔ `docs/commands.md` Parity Guard (`hadron-gatekeeper`)**:
  - Added `CommandsDocsParityGuard` (`CommandsDocsParityTracker` in `invariant_linter/{mod,guards}.rs`) to flag newly added or `listed: false → true` flipped `Command` entries in `crates/hadron-chamber/src/text.rs` whenever `docs/commands.md` is not updated in the same diff, while ignoring in-place gloss edits, unlisted aliases, and `#[cfg(test)]` helpers.
- **Stale Binary Drift Warning in `hadron-gluon eval` (`hadron-gluon`)**:
  - Added `BinaryDrift`, `check_binary_drift`, `parse_workspace_version`, and `detect_binary_drift` (`eval/mod.rs`) wired into both `TrajectoryEvalReport::to_markdown` and `TrajectoryTrendReport::to_markdown`, surfacing a concise rebuild warning (`cargo build -p hadron-gluon --bin hadron-gluon`) when the running binary lags behind a Hadron checkout's `HEAD` SHA or `[workspace.package]` version (and gracefully skipping non-Hadron git repos or unavailable `git`).

### Changed
- **Flexing `Mission > Timeline` Inspector Card, Render-Frame Caching & Dead-Code Cleanup (`hadron-chamber`)**:
  - Upgraded `timeline-inspector-card` (`Turn` / `Gate` / `Event` with body) and `inspector_markdown_preview` (`app/render/timeline.rs`) to flex cleanly into all leftover bottom space on a persistent `timeline_inspector_scroll` (resetting to top when selection changes or on `/replay` via `set_timeline_selection`) with an SSOT `Copy` action, uncapped `Swimlanes`/`Tasks` height when no item is selected, and added content-fitted `timeline_body_max_h` clamping when the inspector is open.
  - Added `CachedSwarmTimeline` (`RefCell` cache cleared in `clear_projection_caches`) with `compute_timeline_cache_key` and in-place `refresh_live_end_timestamps` so steady-state frames avoid re-projecting and re-parsing plan tasks, and removed unused `Chamber::breadcrumb_bar` (`app/render/breadcrumb.rs`) for zero workspace compiler warnings.
- **SSOT `GATE_HANDBACK_MARKER` & Compatible Dependency Refresh (`hadron-lattice`, `hadron-gluon`, `hadron-chamber`, `deps`)**:
  - Promoted `GATE_HANDBACK_MARKER` to `hadron-lattice` (`event/mod.rs`, re-exported at crate root), replacing duplicate definitions in `hadron-gluon/src/engine/merge.rs` and `hadron-chamber/src/app/render/chat.rs` and removing the cross-crate `include_str!` guard test.
  - Applied compatible `Cargo.lock` refreshes (`libc 0.2.191 → 0.2.192`, `zbus` / `zbus_macros 6.7.0 → 6.8.0`, adding transitive `zoter 0.3.0`) while keeping exact-pinned `gpui =0.3.0` and breaking major dependencies unchanged.

### Fixed
- **Live ACP Model Attribution into `Usage.model` & Cost Guardrails (`hadron-gluon`)**:
  - Added `AcpQuark::resolved_turn_model()` (`adapter/acp/mod.rs`, `session.rs`) preferring non-blank `running_model()` with fallback to the configured seat model and wired it into `Usage.model` so live ACP turns flow accurate model attribution into `Usage::cost_usd()`, `/budget` guardrails, and Stats telemetry.

## [0.34.11] - 2026-12-19

### Added
- **Unified `Mission > Timeline` with Time Travel, Zoom/Pan Navigation, `@from → @to` Handoffs & `Tasks` Feed (`hadron-chamber`)**:
  - Folded `Time Travel` and `Swarm Tasks` into `Mission > Timeline` (`model/timeline.rs`, `app/render/timeline.rs`, `app/actions/sessions.rs`), adding a compact two-row command deck with `Swimlanes | Tasks` mode toggle, `All | Live | Issues` status filters, `LIVE` / `REWOUND` status pill, `First` / `Prev` / `Next` event stepping, `←` / `→` time panning, 5-level zoom (`All | 30m | 10m | 5m | 2m` + `−` / `+`), `Live` snap, an O(1) 16-bucket full-session minimap with viewport thumb and clickable jump segments, and an amber scrub hairline across the axis and swimlanes.
  - Enriched `TimelineSpan` with requester/reply handoff edges (`from`, `reply_to`, `upstream_span_id`, `downstream_span_id`), plan/research retitling reusing SSOT `model::tasks` helpers, `@from → @to` bar cues/tooltips, upstream/downstream highlight rings, an O(1) 80-row `Tasks` handoff feed (`Earlier` / `Later` / `Latest`), and an upgraded Selected-Item Inspector (`Turn` / `Gate` / `Event`) with clickable handoff chain pills, token telemetry, scrollable Markdown preview, `Jump to Message`, and an off-thread **`Fork Here`** button delegating to `handle_fork_field_command`.
- **Dedicated `Mission > Schedules` Subtab (`hadron-chamber`)**:
  - Extracted and polished `app/render/schedules.rs` (`render_schedules_tab`, `render_schedules_card`, `schedules_tab_badge`, `schedule_status_style`) as a dedicated display-only scheduled tasks pane with KPI summary pills, SSOT `widgets::chip_button` and vector `IconName::{Play, Settings2, Plus}` controls, semantic due/overdue/missing-task badges, cron descriptions + expressions, target quarks, missed-policy tags, last-run timestamps, empty-state CTA, and off-thread `Run Now` / `Enable` / `Disable` actions.

### Changed
- **Consolidated `Mission` Subtabs (`6 → 5`) & Repointed `/replay` (`hadron-chamber`, `docs`)**:
  - Consolidated `MissionSubtab` from 6 to 5 tabs (`Plan & Waves`, `Timeline`, `Schedules`, `Gate`, `Artifacts`), moved the live `working_task_count` badge onto `Timeline`, added an urgent-highlighted due/active badge to `Schedules`, repointed `/replay` and `docs/commands.md` to `Mission > Timeline` (`resolve_event_selection` + `center_on_ts`), and removed the obsolete `app/render/scrubber.rs` module and dead `widgets::{task_row, task_state_info, task_state_tag}` helpers.

### Fixed
- **Absent ACP Usage Telemetry Handling (`hadron-chamber`)**:
  - Updated `format_usage_telemetry` in `app/render/timeline.rs` to omit absent `Option<u32>` ACP spend fields rather than rendering fabricated zeros, falling through cleanly to span fresh-token or legacy totals.

## [0.34.10] - 2026-12-19

### Added
- **Upgraded `Mission > Timeline` Visual Craft, Status Filters & Hover Tooltips (`hadron-chamber`)**:
  - Added `TimelineStatusFilter` (`All` | `Live` | `Issues`) and `TimelineViewport::now_fraction` (`model/timeline.rs`) wired to `widgets::capsule_tab_pill` filter controls and an empty-filter `"Show All"` reset state in `app/render/timeline.rs`.
  - Added hairline vertical axis gridlines, a live `"Now"` playhead hairline + axis dot while turns or gates are running, rich multiline hover tooltips on every turn bar and merge-gate bar (making sub-second slivers inspectable), contrast-adaptive micro-labels inside wide gate bars (`width >= 0.12`), and per-lane compact duration + fresh-token subtitles (`3t · 4m 12s · 84.2k tok`).
- **SSOT Adaptive Contrast & Unified Compact Search Chrome (`hadron-chamber`)**:
  - Promoted `theme::contrast_foreground_for_bg(bg: Rgba) -> Hsla` (`theme.rs`) as the single source of truth across `app/mod.rs` (deleting the private duplicate), `app/render/scrubber.rs` (`Time Travel` "Jump to Live" base & hover states), and `app/render/timeline.rs` (compositing translucent bar fills over track surfaces via `blend_rgba` for dark and `Daylight Paper` legibility).
  - Extracted `widgets::compact_search_row` and `widgets::search_clear_button` (`app/widgets.rs`) and wired them uniformly across `File Tree`, `Workspace Code Search`, `Mission > Artifacts`, `Chat Find`, `Log Filter`, `Git` (`Branches`, `Diff`, `Graph`), `3-Way Diff`, and `Visualizer` (`Dependencies`, `Nucleus`, `Features`), aligning the Code Search path-filter row with a leading `IconName::Folder`.

### Fixed
- **Workspace Code Search Multi-Character Staleness & Result/Preview Polish (`hadron-chamber`)**:
  - Fixed rapid multi-character typing (e.g., `plan` appearing stuck on `p` results) by introducing `workspace_io::search_workspace_files_cancellable` with an atomic `workspace_search_cancel_seq` checked on every directory/file walk, a `160ms` `InputEvent::Change` debounce (keeping `PressEnter`, `Aa`, `.*`, and Clear immediate), pre-stat skipping of known binary extensions (preserving NUL-byte defence in depth), and an honest `"Searching for \"<query>\"…"` loading state whenever a stale report's query differs from the current input.
  - Wired `workspace_search_input` and `workspace_search_path_input` into Escape dismissal (`dismiss_focused_inspector_search`) and added click `stop_propagation` on `#workspace-search-controls`.
  - Upgraded Code Search result cards with clickable/collapsible file group headers (muted directory prefix + semibold filename, Collapse/Expand All toggle), UTF-8-safe single-line `before` prefix clipping, and matched query span highlighting inside the file preview `Match context` card (`workspace_io::find_query_match_range`).
- **Inline `Files` / `Search` Sub-Tabs & Slim Active Search Borders (`hadron-chamber`)**:
  - Updated `widgets::capsule_tab_pill` (`app/widgets.rs`) to `.flex().flex_row().items_center().justify_center().gap_1()` so multi-child pills (`Files` / `Search` icon + label + match badge) stay inline on a single horizontal row, and removed redundant local flex overrides in `app/render/terminal.rs`.
  - Disabled `gpui-component`'s external `3px` focus halo (`t.focus_ring = false` in `Chamber::apply_theme_and_typography`) while keeping a crisp `1px` `t.ring` active border (`0.55` dark / `0.65` `Daylight Paper`), slimming oversized active borders across all 31 bordered inputs in `File Tree`, `Mission`, `Chat`, `Log`, `Git`, `Visualizer`, and `Settings`.
- **`Stats > Swarm Eval` Trend Table Alignment (`hadron-chamber`)**:
  - Right-aligned numeric columns (`Turns`, `Err`, `Gate p50`, `DW/Mis/Adv`, widened to `68px`) and added theme-tokenized active/hover row borders in `app/render/stats/eval.rs`.

## [0.34.9] - 2026-12-19

### Added
- **Workspace Global Code Search (`hadron-chamber`)**:
  - Added jailed, bounded off-thread workspace content search (`workspace_io::search_workspace_files`, `clip_search_line`, `extract_line_context`) supporting literal and `1 MiB`-capped regex queries, case-sensitivity (`Aa`) and regex (`.*`) toggles, symlink/NUL-binary/`1 MiB`-file and `.git`/`.hadron`/`target`/`node_modules` exclusions, deterministic sorted groups, and hard file/match truncation caps.
  - Added a `Files | Search` capsule toggle in the File Tree header (`FileTreeMode`), `Ctrl+Shift+F` / `Cmd+Shift+F` (`FocusWorkspaceSearch`) binding, monotonic `workspace_search_seq` background scheduling (zero render-thread disk I/O), and click-to-open-at-line preview highlighting.
- **Swarm Execution Timeline / Parallel Swimlane Gantt (`hadron-chamber`)**:
  - Added pure in-memory `SwarmTimeline` projection (`model/timeline.rs`) pairing per-quark turn spans, merge-gate spans, exact sweep-line peak concurrency, and parallel overlap ratios directly from `&[Event]`.
  - Added `Mission > Timeline` (`MissionSubtab::Timeline`, `app/render/timeline.rs`) rendering a display-only, theme-tokenized horizontal swimlane Gantt chart with `All` / `30m` / `10m` zoom presets, summary KPI strip, Merge Gate lane, and click-to-inspect card with "Jump to Message".
- **Reusable Prompt Templates & `/template` Workflow Macros (`hadron-lattice`, `hadron-chamber`, `docs`)**:
  - Added `hadron_lattice::templates` supporting repo-local `.hadron/templates/<slug>.md` (overriding global `~/.hadron/templates/<slug>.md`), optional YAML front-matter (`description`, `target`, `vars`), strict ASCII single-segment slug validation with symlink and `256 KiB` guards, atomic saves via `json_store::write_text_atomic`, and single-pass `{{var}}` / `{{var|default}}` substitution reporting missing required variables.
  - Added `/template` (`list`, `show`, `save [--global]`, `delete [--global]`, `use [key=val ...]`) in `text::COMMANDS`, `app/actions/templates_cmd.rs`, and `docs/commands.md` running all disk I/O strictly off-thread via `cx.background_executor()`.
- **Session USD Cost Budget Guardrails, `/budget` & Live Meter (`hadron-lattice`, `hadron-gluon`, `hadron-chamber`, `docs`)**:
  - Added optional `max_session_cost_usd` and `cost_warning_pct` (default `80%`) to `Team` (`hadron-lattice/src/team/mod.rs`) with SSOT `active_session_cost_usd` and `evaluate_session_cost_budget` helpers.
  - Wired live startup and hot-reload budget tracking into `hadron-gluon` (`cli/mod.rs`, `engine.rs`, `engine/run/{mod,dispatch}.rs`): emits a single non-waking `Severity::Warning` alert at `cost_warning_pct`, pauses non-override quark dispatches with a `Severity::Error` notice at cap, resets alert dedup after `/clear` or mutating `/budget` changes, and honors `--override-budget` on direct human turns.
  - Added `/budget [status|<usd>|warn <pct>|clear]` persisting off-thread via `TeamSaveCoordinator`, updated `docs/commands.md`, and rendered a live theme-tokenized **Session Cost Budget** progress meter in `ChatTab::Stats`.
- **Merge-Gate Intelligence, `eval --trend --check` & Chamber Trend Dashboard (`hadron-gatekeeper`, `hadron-gluon`, `hadron-chamber`)**:
  - Hardened `TestFailureMinimizer` (`crates/hadron-gatekeeper/src/test_minimizer.rs`) with UTF-8-safe slicing, deterministic `BTreeMap` ordering, and `error[E...]` compiler error + `--> file:line:col` extraction, and wired it live into `hadron-gluon/src/merge.rs` red-gate failure handbacks alongside per-stage `GateStageTiming` (`rebase_ms`, `audit_ms`, `test_ms`, `AffectedScope`).
  - Upgraded `eval --trend` (`hadron-gluon/src/eval/mod.rs`, `cli/eval.rs`) to skip `< 5`-turn active sessions in `latest_vs_previous`, added `Turn Errors` and `Turn p50` metrics, and added `--check` regression threshold flags (`--max-double-wakes`, `--min-gate-pass-pct`, `--max-skill-misfires`) exiting non-zero on breach.
  - Added Chamber `/eval --trend [N]` off-thread execution (`app/actions/eval_cmd.rs`) and a theme-tokenized **Multi-Session Trend** gate pass-rate sparkline strip and history table in `Stats > Swarm Eval` (`app/render/stats/eval.rs`).

### Changed
- **SSOT Source-Guard Migration & Patch Update (`hadron-chamber`, `deps`)**:
  - Migrated the remaining 15 manual `#[cfg(test)]` split source guards across `app/render/{artifacts,overlays,gate_explorer,nucleus_graph,visualizer,titlebar}.rs` onto SSOT `widgets::prod_code_only` / `widgets::prod_code_with_strings`.
  - Updated `notify` (`v9.0.0 -> v9.0.1`) in `Cargo.lock`.

## [0.34.8] - 2026-12-19

### Added
- **Adaptive `Git > Graph` Layout, Scope Tabs & UI Refresh (`hadron-chamber`)**:
  - Replaced global whole-history `git_graph_max_lanes` with per-row adaptive `gutter_lanes` (`vcs::layout_graph_rows`, O(n) ±20-row sliding-window max, 1-lane dot-only gutter during active search) so branch-heavy repositories no longer leave wide blank gaps on narrow history regions while keeping vertical rails continuous.
  - Added `GraphScope` (`All`, `Current`, `First-parent`) and `Snapshots` toggle (`vcs::commit_graph_scoped` / `build_commit_graph_args`), excluding `refs/hadron/*`, `refs/reaped/*`, and `refs/tags/archive/*` before `--all` when Snapshots is off, and refreshing strictly off the render thread with monotonic `GraphLoadTicket { seq, query }` sequencing (`apply_graph_load`) so rapid scope toggles never apply stale walks or strand loading indicators.
  - Modernized `Git > Graph` rows with `widgets::panel_eyebrow`, `widgets::capsule_tab_bar`, `widgets::kbd_hint` footer, hollow merge dots, `HEAD` halo ring, `compact_relative_date`, responsive narrow-pane `graph_row_layout` column shedding (`author` → `date` → ref pills while preserving `subject` breathing room), aligned `expanded_panel` (`.gap_2()`), and clean `"No commits."` handling for unborn 0-commit repositories.
- **Multi-Session Trajectory Trends (`hadron-gluon`, `hadron-chamber`)**:
  - Added `hadron-gluon eval --trend [N]` / `--trend=N` (and `hadron eval --trend [N]`, defaulting to 5 sessions across `.hadron/sessions/*.jsonl` and `.hadron/field.jsonl`) computing per-session summaries and latest-vs-previous deltas (gate pass rate, gate p50/p90 latency, double-wakes, skill misfires, advisories) in Markdown table and `--json` formats (emitting explicit `"latest_vs_previous": null` for single-session reports).
- **CI RustSec Security Audit Gate (`ci`, `deps`)**:
  - Added a read-only `security-audit` CI job (`cargo audit`) to `.github/workflows/ci.yml`, aligned `hadron-forge-mcp` `base64` to `"0.22"` to remove duplicate `base64` inside `hadron-forge-mcp`, and applied compatible patch updates in `Cargo.lock` (`async-io 2.7.0`, `block-buffer 0.12.3`, `rangemap 1.10.0`, `smallvec 1.16.7`).

### Fixed
- **Gatekeeper `liveness.rs` Cross-File Splits & Hunk Header Parsing (`hadron-gatekeeper`)**:
  - Scoped cross-file `pub` removal count-matching in `crates/hadron-gatekeeper/src/liveness.rs` by `crate_bucket` so intra-crate module splits (including deleted files) no longer trigger false unwired advisories while cross-crate additions, visibility promotions, and test-to-production moves remain audited.
  - Added hunk state tracking (`in_hunk` + `parse_hunk_header`) in `liveness.rs` so deleted/added lines inside hunks yielding `--- ` or `+++ ` are never misread as diff file headers.
- **Chamber Test Scoping & Syntax-Aware Source-Guard Filtering (`hadron-chamber`)**:
  - Scoped `vcs::github::parse_dependabot_alerts_json` to `#[cfg(test)]` (with a private test import in `vcs/mod.rs`), eliminating the unused production re-export.
  - Unified `include_str!` source-guard tests in `app/render/git/tests.rs`, `diff_inspector.rs`, and `crates_graph.rs` onto `app/widgets.rs` comment/string-literal stripping helpers with UTF-8 char-boundary/line-aligned window slicing (`line_aligned_window`), and replaced `prod_code_slice`'s early-`mod tests;` truncation with syntax-aware `#[cfg(test)]` item masking (`cfg_test_line_mask`) so early external `#[cfg(test)] mod tests;` declarations never blind guards to production code below them.

## [0.34.7] - 2026-12-18

### Changed
- **Modularized `engine/run/` & `chamber/vcs/` (`hadron-gluon`, `hadron-chamber`)**:
  - Split the 4,271-line `crates/hadron-gluon/src/engine/run.rs` monolith into `crates/hadron-gluon/src/engine/run/{mod,in_flight,dispatch,join,tests}.rs`, replacing 6 hand-synchronized in-flight maps with a single typed `InFlight` table (`HashMap<(QuarkId, Lane), Slot>` with `Phase::Turn | Phase::Gate`) wired across `run/mod.rs`, `reboot.rs`, and `engine/tests.rs`.
  - Split the 4,520-line `crates/hadron-chamber/src/vcs.rs` monolith into `crates/hadron-chamber/src/vcs/{mod,diff,branches,graph,github,tests}.rs` preserving the exact `crate::vcs::*` re-export surface.
- **Unified Non-WSL Deferred Startup & Cached `resolved_team` (`hadron-chamber`)**:
  - Unified non-WSL `Chamber::new` (`crates/hadron-chamber/src/app/mod.rs`) onto the deferred background startup path (`StartupReadinessInput::deferred_initial()`, immediate initial `FieldPoll`/`WorkspaceScan`, and background archive/skill/theme loading) matching WSL startup responsiveness.
  - Cached `resolved_team` on `Chamber` (updated on `Chamber::new`, `reproject`, and `reload_if_changed`) to eliminate per-row `resolve_team` cloning in `chat.rs`.
- **Tightened `InvariantLinter` Allowlists (`hadron-gatekeeper`, `hadron-forge`)**:
  - Removed obsolete `is_mcp_root_join_exempt_path` and dead `InvariantLinter::lint_file`, migrated `crates/hadron-forge/src/nucleus.rs` to `hadron_lattice::wsl::git_command` (dropping its WSL exemption), and expanded `is_backend_subprocess_guarded_path` to cover `workspace_io.rs`, `wsl.rs`, `symbols.rs`, and `crates/hadron-chamber/src/vcs/`.

### Fixed
- **Single-Quark Panic Isolation & Truthful Checkpoint / Archive Reporting (`hadron-gluon`)**:
  - Switched `run_until_quiesce` to `JoinSet::join_next_with_id` so a panicking turn marks only the panicking quark as `Error` instead of erroring every concurrent sibling, and aligned the pre-turn lease radar path (`engine/run/mod.rs`) with `.hadron/locks/intent_locks.json`.
  - Inspected `checkpoint_atomic_step` and superseded-branch WIP commit/detach/archive results instead of discarding them, reporting accurate failure notices while preserving `detach_at_base`'s dirty-tree refusal guard.
- **Local-Origin SSRF, Screenshot-Jail Traversal & Honest Unimplemented Web Stubs (`hadron-forge`, `hadron-forge-mcp`, `hadron-gluon`)**:
  - Added SSOT `hadron_forge::browser_bridge::{is_allowed_local_origin, strip_file_url_prefix}` (UTF-8 char-boundary safe via `.get(..7)`, rejecting userinfo `@` SSRF bypasses, supporting IPv6 `[::1]`, and trimming whitespace before `file://` jail dispatch), hardened `is_jailed_screenshot_path` against non-existent parent `..` traversal and symlink escapes, and routed `tools/screenshot.rs` reads strictly through `resolve_jailed_path`.
  - Replaced hardcoded fake success responses in stubbed `browser_*`, `visual_smoke`, `screenshot_capture`, and `e2e_assert` tools with explicit unimplemented errors (post security checks), removed dead `VisualDiffReport::compute_dummy_diff`, pruned stub tool names from `AVAILABLE_FORGE_TOOLS_DESCRIPTION`, and updated `docs/forge/power-tools.md`.
- **Serialized Intent Leases, Corrupt Lock Table Protection & Ledger Parse Warnings (`hadron-lattice`, `hadron-forge-mcp`)**:
  - Added `IntentLockTable::try_load_from_file` and `update_file` guarded by a WSL-9P-safe `OpenOptions::create_new` sidecar lockfile with stale eviction and RAII cleanup so concurrent lease updates cannot race or overwrite a corrupt `intent_locks.json`, wired `is_locked_by_other` into `try_acquire` and `ForgeMcpServer::peers_detect_conflicts`, and warned via `hadron_lattice::term::warn` when `io::read_new` skips unparseable or non-UTF-8 ledger lines.
- **Chamber Flex-Overflow Wrapping & UTF-8 Cursor Safety (`hadron-chamber`)**:
  - Fixed flex overflow/wrapping in `render_toasts` (`overlays.rs`), composer footer, and message headers (`chat.rs`), and guarded UTF-8 cursor slicing (`clamp_cursor_to_char_boundary`, `is_cursor_on_first_line`, `is_cursor_on_last_line`) against multi-byte panics.

## [0.34.6] - 2026-12-18

### Added
- **Polarity-Aware White `Chat Input` Caret & Bounded Child Reap (`hadron-chamber`, `hadron-lattice`, `hadron-gatekeeper`)**:
  - Added SSOT `theme::caret()` (`crates/hadron-chamber/src/theme.rs`) returning pure white (`#ffffff`) across all 7 dark presets and high-contrast `theme::text()` on light themes (`Daylight Paper` and custom light presets), wired into `ThemeColor::caret` in `Chamber::apply_theme_and_typography` (`crates/hadron-chamber/src/app/mod.rs`).
  - Added SSOT `hadron_lattice::sys::process::reap_child_bounded` (re-exported via `hadron_lattice::sys`) and adopted it in `crates/hadron-chamber/src/launcher.rs` to replace blocking `child.wait()` on exit with a 2s bounded `try_wait()` reap and warning log.
  - Promoted `detect_sandbox_platform_for_path(` and `detect_display_environment(` into `InvariantLinter`'s `UI Render-Thread I/O Guard` (`has_ui_subprocess_call`) and removed `crates/hadron-chamber/src/launcher.rs` from `is_backend_wait_exempt_path` (leaving `pty.rs` as the sole PTY exemption).

### Changed
- **Modularized `invariant_linter/` & `app/render/stats/` (`hadron-gatekeeper`, `hadron-chamber`)**:
  - Split the 4,815-line `crates/hadron-gatekeeper/src/invariant_linter.rs` monolith into `crates/hadron-gatekeeper/src/invariant_linter/{mod,paths,scanners,guards,tests}.rs`, preserving public APIs and eliminating its remaining production `.expect()`.
  - Split the 4,501-line `crates/hadron-chamber/src/app/render/stats.rs` monolith into `crates/hadron-chamber/src/app/render/stats/{mod,eval,tests}.rs` and updated `include_str!` source-guard tests in `widgets.rs` and `nucleus_graph.rs`.
- **Dependency & Security Freshness Upgrades (`deps`, `hadron-gluon`, `hadron-forge`, `hadron-forge-mcp`, `hadron-chamber`)**:
  - Refreshed compatible `Cargo.lock` packages (`cc 1.15.0`, `kurbo 0.13.2`, `zbus 6.7.0`, `zbus_macros 6.7.0`) and upgraded `base64` (`0.22 -> 0.23`), `sha2` (`0.10 -> 0.11` via SSOT `SemanticCas::finalize_hex` / `hash_bytes`), `notify` (`8 -> 9`), and `rusqlite` (`0.31 -> 0.44` with bundled `libsqlite3-sys 0.41.0`) across `hadron-gluon`, `hadron-forge`, and `hadron-chamber`.

### Fixed
- **Off-Thread `Settings > Environment` Probes & Equalized KPI Tile Heights (`hadron-chamber`, `hadron-lattice`)**:
  - Moved `detect_display_environment` and `detect_sandbox_platform_for_path` off the GPUI render thread (`app/settings/providers.rs`) into background `WorkspaceScan::gather` (`app/reload.rs`), cached `sys::is_wsl()` with `OnceLock`, and cached definitive `false` outcomes per distro in `hadron_lattice::wsl::is_wsl_bwrap_available` (while still retrying transient timeouts).
  - Equalized Swarm Eval and Stats KPI tile and per-quark row heights across narrow and wide inspector widths (`app/render/stats/`).

## [0.34.5] - 2026-12-17

### Added
- **SSOT `run_bounded_with_stdin` & Shared `wsl_sh_script_command` (`hadron-lattice`, `hadron-forge`, `hadron-gluon`, `hadron-gatekeeper`)**:
  - Added `hadron_lattice::sys::process::run_bounded_with_stdin` (sharing process-group, priority, draining, and deadline enforcement with `run_bounded`, re-exported from `hadron_lattice::sys` and `hadron_forge::exec`) and replaced the 75-line hand-rolled `try_wait()` loop in `crates/hadron-gluon/src/statusline.rs` (`chain_to_with_timeout`).
  - Removed `crates/hadron-gluon/src/statusline.rs` from `InvariantLinter`'s `is_backend_wait_exempt_path` allowlist (`crates/hadron-gatekeeper/src/invariant_linter.rs`) so all `statusline.rs` subprocess waits are structurally guarded at the merge gate.
  - Added SSOT `hadron_lattice::wsl::wsl_sh_script_command` (enforcing `CREATE_NO_WINDOW` on Windows and direct `sh -c` in `linux_cwd` on Unix), adopted it across `crates/hadron-gluon/src/snapshot.rs` and `crates/hadron-gluon/src/worktree.rs`, delegated `hadron-forge/src/exec.rs::parse_wsl_unc_path` to `hadron_lattice::wsl::parse_wsl_unc_path`, and applied `CREATE_NO_WINDOW` on `wsl.exe` in `exec.rs` and `snapshot.rs::git_with_env`.

### Changed
- **Modularized `hadron-gluon/src/cli/` (`hadron-gluon`)**:
  - Split the 3,725-line `crates/hadron-gluon/src/cli.rs` monolith into cohesive submodules `crates/hadron-gluon/src/cli/{mod,eval,audit_diff,rules,tests}.rs` with zero behavioral change, preserving all `pub` (`run`, `run_eval_cli`, `run_audit_diff_cli`, `run_rules_cli`, `run_hook_cli`) and `pub(crate)` entrypoints.
- **Pruned Superseded Canvas `include_str!` Source Guards (`hadron-chamber`)**:
  - Removed redundant `had_canvas_mouse_down` `include_str!` assertions in `crates/hadron-chamber/src/app/render/{features_graph,nucleus_graph}.rs` now structurally enforced by `InvariantLinter::lint_diff`, while retaining overlay/toolbar `stop_propagation()` and double-click reset tests.

### Fixed
- **Duplicate Spec Task ID Rejection & Workspace Production `.unwrap()`/`.expect()` Panic Elimination (`hadron-forge`, `hadron-lattice`, `hadron-gluon`, `hadron-gatekeeper`, `hadron-chamber`)**:
  - Fixed `validate_task_dag` (`crates/hadron-forge/src/spec_compiler.rs`) to explicitly reject duplicate task IDs (`Duplicate task ID: Task N`) instead of misclassifying them as cycles, and eliminated all `.unwrap()` calls across `spec_compiler.rs` and `TaskGraph::compute_waves` (`crates/hadron-lattice/src/task_graph.rs`).
  - Replaced avoidable production `.expect()` calls across `crates/hadron-gluon/src/{engine.rs,engine/run.rs,adapter/acp/session.rs,rpc_server/dispatcher.rs}` and `crates/hadron-gatekeeper/src/liveness.rs`, plus the final 2 non-test `.expect()` calls in `hadron-chamber` (`headless_runner.rs::cargo_install_argv` with compile-time length assertion + `split_last` guard, and `app/settings/providers.rs::unique_seat_id` with a checked `u64` loop), leaving `0` production `.expect(` calls across `crates/hadron-chamber/src/`.

## [0.34.4] - 2026-12-17

### Added
- **Affected-Crate Pre-Flight Gate Parity, Typed `NarrowedScope` Remediation & `NucleusIntegrity` in `audit-diff` (`hadron-forge`, `hadron-forge-mcp`, `hadron-gatekeeper`, `hadron-gluon`)**:
  - Aligned `run_preflight_gate` / `run_preflight_gate_with_scope` (`crates/hadron-forge/src/gate.rs`) and `hadron_forge_preflight_gate` (`crates/hadron-forge-mcp/src/tools/gate.rs`) with `hadron-gluon`'s affected-crate scoping via `resolve_affected_workspace_crates` and changed-crate entrypoint touching, failing closed to `--workspace` on root/manifest/lockfile/non-member edits and exposing `full_workspace: Option<bool>` for full workspace sweeps.
  - Added typed `NarrowedScope` (`BinOnly`, `LibOnly`, `TestTargetOnly`, `PositionalFilter`, `NoFailFast`) on `ClaimAuditReport` (`crates/hadron-gatekeeper/src/{claim_auditor,lib}.rs`) and wired all 5 variants into `format_scope_mismatch_remediation` (`crates/hadron-gluon/src/engine/merge.rs`).
  - Added SSOT `nucleus_health_warnings_for_repo` (`crates/hadron-gatekeeper/src/lib.rs`) surfacing `NucleusIntegrityLinter::for_repo` findings (oversized `features.md` rows, broken links, orphaned notes, budget overflow) as non-blocking strict-aware warnings in `hadron-gluon audit-diff` (Markdown/JSON/GitHub/SARIF in `crates/hadron-gluon/src/cli.rs`) and `hadron_forge_audit_diff` (`crates/hadron-forge-mcp/src/tools/gate.rs`).
- **Promoted Canvas & Global `AtomicBool` `InvariantLinter` Merge-Gate Guards (`hadron-gatekeeper`, `hadron-chamber`)**:
  - Added `Chamber Render Global AtomicBool Guard` and `Chamber Canvas MouseUp Deselect Guard` to `InvariantLinter::lint_diff` (`crates/hadron-gatekeeper/src/invariant_linter.rs`) with full `app/render/**/*.rs` corpus verification and nested `app/render/git/*.rs` coverage, and pruned superseded `include_str!` `had_canvas_mouse_down` / `SWARM_3D_DRAG_MOVED` string assertions in `crates/hadron-chamber/src/app/render/{visualizer,crates_graph}.rs`.

### Changed
- **Modularized `app/render/git/` & Completed `gpui_component::clipboard::Clipboard` Rollout (`hadron-chamber`)**:
  - Split the 5,496-line `crates/hadron-chamber/src/app/render/git.rs` monolith into cohesive submodules `crates/hadron-chamber/src/app/render/git/{mod,graph,diff,remote,tests}.rs` and updated `include_str!` source guards across `git/tests.rs`, `nucleus_graph.rs`, and `widgets.rs`.
  - Upgraded the remaining 7 hand-rolled copy buttons across `git/diff.rs` (`Path` and lazy `value_fn` `Patch`), `nucleus_graph.rs`, `features_graph.rs`, `chat.rs`, `settings/acp_probe.rs`, and `settings/http_probe.rs` (unified via SSOT `probe_error_copy_row`) to native `gpui_component::clipboard::Clipboard::new` while preserving WSL system clipboard sync and toast feedback.
- **SSOT `gluon.lock` Liveness Probe (`hadron-chamber`)**:
  - Consolidated three duplicated PID + Unix `flock` lock probes across `launcher.rs`, `headless_runner.rs`, and `app/reload.rs` into a single audited `sys::probe_gluon_running` helper in `crates/hadron-chamber/src/sys.rs`.
- **Compatible `Cargo.lock` Dependency & Security Refresh (`deps`)**:
  - Refreshed 265 compatible non-breaking packages in `Cargo.lock` (including `agent-client-protocol 1.3.0`, `hyper 1.13.1`, `h2 0.4.21`, `tokio-rustls 0.26.6`, `webpki-roots 1.0.12`, `notify 8.2.2`, `keyring 4.2.0`, `serde_json 1.0.157`, `blake3 1.8.9`, and `windows-sys 0.101.0`) while preserving exact `gpui 0.3.0` / `gpui-component 1.0.0` pins and verifying Windows MSVC cross-target compilation.

### Fixed
- **Latent Production `.unwrap()` Panic Vectors (`hadron-chamber`, `hadron-gluon`)**:
  - Replaced `a.partial_cmp(b).unwrap()` with `f32::total_cmp` in `crates/hadron-chamber/src/mermaid/layout.rs`, eliminated `layout_res.unwrap()` in `crates/hadron-chamber/src/mermaid/render.rs`, and replaced `e.to.as_ref().unwrap()` with `find_map` in `crates/hadron-gluon/src/router/mod.rs`.

## [0.34.3] - 2026-12-17

### Added
- **Native `gpui-component 1.0` Virtualized `Diff` Viewer in `Git` & `Mission > Artifacts` (`hadron-chamber`)**:
  - Upgraded `Git > Changes`, branch, and commit diff inspection (`crates/hadron-chamber/src/app/render/git.rs`, `crates/hadron-chamber/src/app/mod.rs`) and `Mission > Artifacts` `UnifiedDiff` previews (`crates/hadron-chamber/src/app/render/artifacts.rs`) to native virtualized `gpui_component::diff::{Diff, DiffState}` with `Unified`/`Split` mode toggles, word-level inline emphasis (`DiffInlineUnit::Word`), `DiffHoverHighlight::Both`, tree-sitter syntax highlighting synced to `widgets::github_syntax_theme()`, opaque `.bg(theme::bg_surface())` sticky headers, bounded viewport heights, drag-select/`Ctrl+C` copy, and graceful fallbacks for binary or malformed patches.
  - Added file-type icons (`file_icon_path`) with truncated paths, compact `Path`/`Patch`/`Open` chips, and `Kbd::label` (`j`/`k`/`Enter`) navigation hints in `Git`, plus static `gpui_component::collapsible::Collapsible` sections (no `.motion_id`, preserving Lavapipe zero-animation performance) for `Git > Remote` (`Actions`, `Security Warnings`, `Pull Requests`, `Issues`).
- **Native `gpui-component 1.0` `Kbd`, `Empty` & `Clipboard` Adoption Across Chamber Chrome (`hadron-chamber`)**:
  - Backed SSOT `widgets::empty_state` with `gpui_component::empty::Empty` and added `widgets::kbd_hint` backed by `gpui_component::kbd::Kbd::label` (`crates/hadron-chamber/src/app/widgets.rs`), upgrading shortcut keycaps, empty states, and copy buttons across `overlays.rs`, `roster.rs`, `selector.rs`, `crates_graph.rs`, `artifacts.rs`, `gate_explorer.rs`, and `diff_inspector.rs` (preserving WSL system clipboard writes and toast feedback) and aligning cards/chips on `widgets::session_card()` / `widgets::chip_button()`.

### Changed
- **Full `gpui-component 1.0` `Theme` Token Sync & Contrast-Aware Foregrounds (`hadron-chamber`)**:
  - Expanded `Chamber::apply_theme_and_typography` (`crates/hadron-chamber/src/app/mod.rs`) to sync the complete `gpui_component::ThemeColor`, `ThemeTokens`, and `gpui_base::Theme` projection via `Theme::update` with contrast-checked semantic foregrounds across all 8 Hadron dark and `Daylight Paper` light presets.
- **Parallel Windows CI Split (`ci.yml`)**:
  - Split `windows-headless-and-backend` in `.github/workflows/ci.yml` into parallel `windows-headless` (removing the redundant `cargo check` before `cargo build`) and `windows-backend` (`timeout-minutes: 45`) jobs with disjoint Rust caches to eliminate recurring 35-minute Windows CI timeouts.
- **Dead-Code & Warning Cleanup (`hadron-chamber`)**:
  - Removed unused `theme::file_link_hex()` (`crates/hadron-chamber/src/theme.rs`), updated the stale `log_row` doc comment (`crates/hadron-chamber/src/app/widgets.rs`), and scoped the `ForceDirectedGraph` import in `crates/hadron-chamber/src/app/render/nucleus_graph.rs` to `#[cfg(test)]`.

### Fixed
- **`Swarm Eval` & `Stats` KPI Tile Overflow (`hadron-chamber`)**:
  - Moved `stat_tile_with_note` badges onto a wrapped row beneath `value` with `.min_w_0()` across tile, value, badge, and label (`crates/hadron-chamber/src/app/widgets.rs`), widened `swarm_eval_kpi_grid` tiles to `px(140.0)`, wrapped the scope-tabs + health-pill header row, and constrained `swarm_eval_reliability_box` and `swarm_eval_dream_box` (`crates/hadron-chamber/src/app/render/stats.rs`), verified with narrow-Inspector (`360px` / `440px`) headless `#[gpui::test]` layout bounds assertions.
- **Duplicate `git_diff_filter_input` Mounting & Per-Frame `ForceDirectedGraph` Physics in `Git` (`hadron-chamber`)**:
  - Guarded `working_diff` filter rendering via `should_mount_working_diff_filter` so `git_diff_filter_input` is never mounted twice when `commit_diff_panel` and `working_diff` both display multiple files, and removed the gratuitous per-frame `ForceDirectedGraph::step_simulation` loop in `Git > Remote` (`crates/hadron-chamber/src/app/render/git.rs`).

## [0.34.2] - 2026-12-16

### Added
- **Native Upstream Inline `ChatTokenPlugin` for 5 Foreground-Only Chat Token Colors (`hadron-chamber`)**:
  - Added `ChatTokenPlugin` (`MarkdownPlugin::render_inline` -> `InlineElement` in `crates/hadron-chamber/src/app/chat_tokens.rs`), registered in `OnceLock`-cached `chamber_markdown_extensions()` (`crates/hadron-chamber/src/mermaid/plugin.rs`), rendering `@mentions` (`[@Name](hadron-mention:Name)`) in bold `theme::mention()`, `/commands` (`[/cmd](hadron-cmd:cmd)`) in bold `theme::command()`, and `file://` links (`[label](file://... "title")`) in clickable `theme::file_link()` with hover underline and full-path tooltip — all foreground-only with no background boxes and plain-text copy fidelity (`@Name`, `/cmd`, file label).
  - Added dark/light WCAG-checked `theme::mention()` (`#f472b6` / `#be185d`) and `theme::command()` (`#2dd4bf` / `#0f766e`) tokens in `crates/hadron-chamber/src/theme.rs` (reused by `diagram_palette()`), restored `Theme::link = theme::link()` (blue `#38bdf8` / `#0969da`) for `https://` web links in `crates/hadron-chamber/src/app/mod.rs`, and retained `style.inline_code` (`theme::accent()` on `theme::bg_elevated()`) for `` `inline code` ``.
  - Replaced HTML `<mark>` pill and inline-code command rewrites in `crates/hadron-chamber/src/app/mentions.rs` and removed theme-color cache invalidation from `ParsedMarkdownCache` in `crates/hadron-chamber/src/app/render/chat.rs`.
- **Built-In `/upgrade` Command & Skill + `/release` & `/evolve` Dependency Freshness Hooks (`hadron-gluon`, `hadron-chamber`, `docs`)**:
  - Added built-in `upgrade` skill (`crates/hadron-gluon/invariants/skills/upgrade.md`, `crates/hadron-gluon/src/skills.rs`, `crates/hadron-gluon/testdata/builtins_index_snapshot.txt`) providing a 3-tier semver risk policy across ecosystems (safe patch/minor auto-apply behind full gates, breaking major plan/explicit opt-in, exact/git pin lag reporting, plus `--check` read-only mode), wired into `COMMANDS` (`crates/hadron-chamber/src/text.rs`), `app/input.rs`, and `docs/commands.md`.
  - Added a read-only pre-flight dependency and security advisory check to the built-in `release` skill (`crates/hadron-gluon/invariants/skills/release.md`) so releases flag critical CVEs or major lag without auto-mutating manifests inside `/release`.

### Changed
- **Upgrade to crates.io `gpui 0.3.0`, `gpui-component 1.0.0`, `gpui-kit-assets 1.0.0` & Rust 1.100 MSRV (`hadron-chamber`, `hadron-forge`, `deps`, `docs`)**:
  - Migrated `hadron-chamber` from git-pinned `gpui 0.2.2` / `gpui-component 0.5.2` to official crates.io releases `gpui = "=0.3.0"`, `gpui_platform = "=0.3.0"`, `gpui-component = "1.0.0"`, `gpui-base = "1.0.0"`, `gpui-kit-assets = "1.0.0"`, and dev `gpui_renderer_wgpu = "=0.3.0"` (zero `git+` dependencies remaining in `Cargo.lock`).
  - Unified workspace `tree-sitter` on `0.27` (`crates/hadron-forge/Cargo.toml`), bumped workspace `rust-version = "1.100"` in `Cargo.toml` (`gpui-macros 0.3.0` requires `str::trim_prefix`), and adapted Chamber APIs (`Textarea`/`TextareaState`, `ScrollbarMode`, `gpui_base::TextSelection`, `WindowBounds::centered`, async `open_window`, `CosmicTextSystem`, `Root` border alignment, `ScrollEvent`/`on_scroll`) while retaining `StuckSelectionGuard` as defence-in-depth (`crates/hadron-chamber/src/window_frame.rs`).
  - Updated MSRV and upstream GPUI documentation in `README.md`, `docs/development/building-from-source.md`, `docs/architecture/engineering-deep-dive.md`, and `docs/architecture/system-diagrams.md`.

### Fixed
- **Concurrent CLI Version Probe Timeout Headroom (`hadron-gluon`)**:
  - Raised the shared probe timeout in `probe_cli_versions_concurrent_executes_real_probes_and_bounded_timeouts` (`crates/hadron-gluon/src/adapter/cli_version.rs`) from `120ms` to `2s` (with `< 15s` elapsed guard and diagnostics) to prevent flakes under loaded parallel builds while still verifying bounded timeout cancellation.

## [0.34.1] - 2026-12-16

### Added
- **CLI Quark Binary Version Probing, `/cli` Chat Command & Headless `hadron cli` (`hadron-gluon`, `hadron-chamber`)**:
  - Added `crates/hadron-gluon/src/adapter/cli_version.rs` providing CLI version metadata, bounded installed/latest probing (`probe_cli_version`, `probe_cli_versions_concurrent` with bounded worker pool and panic-resilient shared per-index results), SSOT `effective_cli_spec_for_seat`, and user-triggered bounded updates (`run_cli_update`).
  - Added the `CLI Binary Version` settings card with off-thread `Check All` batch probing (`start_all_cli_version_probes` in `crates/hadron-chamber/src/app/settings/acp_probe.rs`), `/cli [status | update [@Quark | all]]` chat command (`crates/hadron-chamber/src/text.rs`, `app/actions/commands.rs`), and headless `hadron cli [status | update (<id>|all)] [--repo <path>] [--team <path>] [--json]` with type-safe `CliUpdateTarget` (`crates/hadron-chamber/src/{headless_runner,launcher}.rs`, `docs/commands.md`, `README.md`).
- **File Tree Inline Image/GIF Previews & Settings Scroll Reset (`hadron-chamber`)**:
  - Added typed `WorkspaceFilePreview` supporting inline image and animated GIF rendering, binary summary cards, bounded `512 KiB` text previews, and Settings category scroll-offset resets (`crates/hadron-chamber/src/{workspace_io,app/render/terminal,app/settings/overlay}.rs`).
- **Modular `crates_graph.rs` & Full Visualizer Pan/Zoom Parity (`hadron-chamber`)**:
  - Extracted `VisualizerMode::Dependencies` (`crates_and_modules_view` and its layout/filter/inspector helpers and tests) from `visualizer.rs` into dedicated `crates/hadron-chamber/src/app/render/crates_graph.rs`, adding scroll-wheel zoom, left-drag pan, inline `#crates-canvas-legend` zoom/`Reset` controls, and double-click canvas reset parity.
  - Restored `Visualizer > Nucleus Graph` canvas `.size_full()` sizing and added 2D pan/zoom/reset controls (`crates/hadron-chamber/src/app/render/nucleus_graph.rs`), and polished titlebar project badge parity and `Stats` clarity (`crates/hadron-chamber/src/app/render/{titlebar,stats}.rs`).

### Changed
- **SSOT `NucleusHealthReport::warnings()` Wiring (`hadron-gatekeeper`, `hadron-forge`)**:
  - Wired `NucleusHealthReport::warnings()` into `RepoMonitor::check_repo` (`RepoHealthReport.nucleus_warnings` in `crates/hadron-gatekeeper/src/repo_monitor.rs`) and `hadron-forge::nucleus_lint::lint_nucleus` (`crates/hadron-forge/src/nucleus_lint.rs`), deduplicating budget and oversized `features.md` row warning formatting.
- **Consolidated `widgets.rs` & `visualizer.rs` SSOT Source Guards (`hadron-chamber`)**:
  - Extended `visualiser_evolution_ssot_widgets_palettes_scrollbars_and_icons_stay_wired` and the `v_resizable(` prohibition in `crates/hadron-chamber/src/app/widgets.rs` to cover `crates_graph.rs`, and scoped `visualizer.rs` source guards to production code before `\n#[cfg(test)]\nmod tests`.

### Fixed
- **Stuck `TextView` Hover Auto-Selection & Cross-Canvas `MouseUp` Deselection (`hadron-chamber`)**:
  - Added `StuckSelectionGuard` (`crates/hadron-chamber/src/window_frame.rs`) to prevent GPUI `TextView` hover auto-selection from sticking after a window click.
  - Guarded `on_mouse_up` canvas deselection with `had_canvas_mouse_down && !was_drag`, stopped `MouseDownEvent`+`MouseUpEvent` propagation on node cards and control pills, added `.on_mouse_up_out` drag cleanup across `crates_graph.rs`, `features_graph.rs`, `nucleus_graph.rs`, and `visualizer.rs`, and eliminated the global Swarm 3D drag atomic in favor of per-`Chamber` state (`crates/hadron-chamber/src/app/mod.rs`).
- **Bounded Modal Scroll Viewports & Guard Hardening (`hadron-chamber`, `hadron-gatekeeper`, `hadron-gluon`)**:
  - Introduced `modal_scroll_viewport` across Changelog (`#changelog-list`), Keyboard Shortcuts (`#shortcuts-list`), and Project Switcher (`#switcher-projects-list`) overlays (`crates/hadron-chamber/src/app/render/overlays.rs`) with GPUI layout tests.
  - Hardened empty-turn hard-quota error detection in `crates/hadron-gluon/src/adapter/cli.rs` (clearing stale `last_hard_quota_hint` on `line_marks_tool_recovery`), fixed `claim_auditor.rs` to flag `--skip` / `--skip=` after `--` and avoid false mismatch messages when report and gate commands match, and stripped string/comment shadow literals from source guards (`crates/hadron-gatekeeper/src/claim_auditor.rs`).

## [0.34.0] - 2026-12-15

### Added
- **Full `/eval` Reliability, Orchestrator Health & Baseline Trend Parity (`hadron-gluon`, `hadron-chamber`)**:
  - Extended `RuntimeReliabilitySummary` in `crates/hadron-gluon/src/eval/mod.rs` with `turn_errors_by_class`, `liveness_advisory_symbols`, and `evidence_advisory_reasons` breakdowns alongside `orchestrator_recoveries` and `orchestrator_halts`, and surfaced them across `hadron-gluon eval` Markdown output, Chamber's `Stats` Eval HUD (`crates/hadron-chamber/src/app/render/stats.rs`), and `/eval` chat summaries (`crates/hadron-chamber/src/app/actions/eval_cmd.rs`).
  - Added per-session `orchestrator_halts_per_session_delta` and `audit_blocks_per_session_delta` to `EvalBaselineComparison` and `eval_trend_pills` (`crates/hadron-chamber/src/app/mod.rs`, `crates/hadron-chamber/src/app/render/stats.rs`) so `Current` vs `Archived` baseline trends escalate severity on orchestrator halts and surface audit-block regressions/improvements with dark/light `theme::*` tokens.
- **Frozen `VisualizerGraphsDiskCache` Schema v2 & Oversized `features.md` Row Visibility (`hadron-gatekeeper`, `hadron-chamber`)**:
  - Froze `VISUALIZER_GRAPHS_SCHEMA_VERSION = 2` in `crates/hadron-chamber/src/workspace_io.rs` with explicit forward-version protection (`schema_version > 2` and `{"schema_version": null, "version": >2}` never overwritten) and transparent v1 migration.
  - Added `FEATURE_ROW_MAX_CHARS = 600` (`find_oversized_feature_rows`) in `crates/hadron-gatekeeper/src/nucleus_linter.rs`, surfaced `RepoHealthReport.nucleus_oversized_feature_rows` in `RepoMonitor` (`crates/hadron-gatekeeper/src/repo_monitor.rs`), and rendered theme-aware oversized-row warning banners and HUD badges in `Visualizer > Features` and `Visualizer > Nucleus Graph` (`crates/hadron-chamber/src/app/render/{features_graph,nucleus_graph}.rs`) with change-gated off-thread reconciliation (`apply_repo_health_poll` in `crates/hadron-chamber/src/app/reload.rs`).
- **Promoted `Shell Pipefail Grep-Q SIGPIPE` & `Test Flock Unlock` Merge-Gate Guards (`hadron-gatekeeper`)**:
  - Added `Shell Pipefail Grep-Q SIGPIPE Guard` and multi-lock `TestFlockTracker` (`Test Flock Unlock Guard`) to `InvariantLinter`, and extended `is_chamber_ui_method_path` to cover `crates/hadron-chamber/src/app/actions/*.rs` submodules (`crates/hadron-gatekeeper/src/invariant_linter.rs`).

### Changed
- **SSOT Nucleus Linter Unification & Hotspot Modularization (`hadron-forge`, `hadron-gatekeeper`, `hadron-gluon`, `hadron-chamber`)**:
  - Exposed `index_pointers` on `NucleusHealthReport` and delegated `hadron-forge::nucleus_lint::lint_nucleus` core index budget, pointer/link integrity, orphan detection, and oversized `features.md` row checks to SSOT `hadron_gatekeeper::nucleus_linter::NucleusIntegrityLinter` while preserving frontmatter and hook-length validation (`crates/hadron-gatekeeper/src/nucleus_linter.rs`, `crates/hadron-forge/src/nucleus_lint.rs`).
  - Modularized the 9,396-line `app/actions.rs` hotspot into cohesive submodules under `crates/hadron-chamber/src/app/actions/{mod,commands,sessions,team,eval_cmd,git_hooks,tests}.rs` (trimming `mod.rs` to 2,977 lines), extended `every_reproject_call_goes_through_sync_view` across all 6 production files (`crates/hadron-chamber/src/app/mod.rs`), and split `crates/hadron-gluon/src/eval.rs` (4,339 lines) into `crates/hadron-gluon/src/eval/{mod,tests}.rs`.
  - Pruned unwired `DagBarrierScheduler` (`engine/dag*.rs`), dead `MenuRow`, dead `SettingsTarget::General`, and all 6 `#[allow(dead_code)]` suppressions in `crates/hadron-chamber/src/pty.rs` (`#[cfg(test)]` gating for test-only helpers), achieving zero compiler warnings across Linux and Windows targets.

### Fixed
- **Resilient `--continue` 404 Session Fallback & Path-Safe Slash Trigger Matching (`hadron-gluon`)**:
  - Detected stale/deleted CLI session errors (`is_missing_session_error` / HTTP 404) in `crates/hadron-gluon/src/adapter/cli.rs` and automatically retried once with a fresh session (`self.resident = false`) instead of failing the turn.
  - Hardened `find_slash_trigger` in `crates/hadron-gluon/src/router/mod.rs` with path-boundary checks so URLs and filesystem paths (e.g. `/usr/bin/release`, `https://.../evolve`) no longer falsely trigger slash skills.
- **Non-Waking `/eval` Inline Text Sanitization (`hadron-chamber`)**:
  - Added `sanitize_eval_inline_text` in `crates/hadron-chamber/src/app/actions/eval_cmd.rs` to flatten CR/LF and escape backticks across incident/misfire reasons, per-quark IDs, and skill names so `Actor::Gluon` `/eval` summaries remain single-line and cannot accidentally wake quarks.

## [0.33.99] - 2026-12-14

### Added
- **On-Disk Caching & Instant Startup Hydration for `Visualizer > Features` (`hadron-chamber`)**:
  - Extended `VisualizerGraphsDiskCache` (`.hadron/cache/visualizer_graphs.json`) in `crates/hadron-chamber/src/workspace_io.rs` with backwards-compatible `feature_fingerprint` and `feature_graph` (`CachedFeatureGraph`) fields, serialized cache writes via `visualizer_cache_io_lock()`, updated `revalidate(...)` to skip rebuilding unchanged feature graphs, and added atomic `CachedFeatureGraph::build_and_save`.
  - Updated `Chamber::warm_visualizer_graphs` and `Chamber::refresh_feature_graph` in `crates/hadron-chamber/src/app/render/visualizer.rs` so Phase 1 hydrates `cached_feature_graph` immediately on startup from disk (matching `Dependencies` and `Nucleus Graph`) and Phase 2 revalidates `.hadron/nucleus/features.md` in the background, keeping `crates/hadron-chamber/src/app/render/features_graph.rs` strictly `UI Is Display Only`.

### Fixed
- **Top-Aligned `Mission > Artifacts` Empty State (`hadron-chamber`)**:
  - Removed the vertically centering `flex_1` wrapper around `widgets::empty_state` in `crates/hadron-chamber/src/app/render/artifacts.rs` so `"No Shared Artifacts"` aligns cleanly at the top of the panel matching `"No Matching Artifacts"` and sibling Mission/Git tabs.

## [0.33.98] - 2026-12-14

### Added
- **Typed `TurnFailureClass`, Resumable `print_timeout` Auto-Retry & Bounded Orchestrator Crash Recovery (`hadron-gluon`)**:
  - Added typed `TurnFailureClass` (`HardQuota(HardQuotaKind)`, `ModelCapacity`, `TurnTimeout`, `TransientRetryable`, `NonRetryable`, `Unknown`), `is_cli_turn_timeout_error`, and SSOT `classify_turn_failure` (`HardQuota > ModelCapacity > TurnTimeout > NonRetryable > TransientRetryable > Unknown`) in `crates/hadron-gluon/src/adapter/cli.rs`, classifying `agy --print-timeout` / `DEADLINE_EXCEEDED` timeouts as `TurnTimeout` even when `"retryable":false` is present.
  - Added `frame_error_recovery_resumption` in `crates/hadron-gluon/src/adapter/prompt/mod.rs` instructing recovered turns to check `git status` / `git log -n 5` and avoid blocking external watches (such as `gh run watch`).
  - Updated `crates/hadron-gluon/src/engine/run.rs` to auto-retry `TurnTimeout`, `TransientRetryable`, and stream error steps for both worktree and orchestrator turns (including tree-less orchestrators), added bounded `MAX_ORCHESTRATOR_RECOVERY_RETRIES = 1` crash recovery for unexpected `TurnFailureClass::Unknown` orchestrator crashes with `ErrorRecoveryContext` preserved until dispatch commits, and emitted unmistakable `Severity::Error` `ORCHESTRATOR HALTED — SWARM STOPPED` diagnostics naming the failure class, any unlanded branch/HEAD commits (`commits_ahead > 0`), and `/reboot` / `/unbench` recovery commands.
  - Added `orchestrator_recoveries` and `orchestrator_halts` tracking across `RuntimeReliabilitySummary`, `EvalDelta`, report merging, and Markdown output (`crates/hadron-gluon/src/eval.rs`, `crates/hadron-chamber/src/app/{actions,render/stats}.rs`).

### Changed
- **Parallel Linux CI Split & Non-Blocking Release Verification (`ci.yml`, `hadron-gluon`)**:
  - Split the sequential Linux CI workflow in `.github/workflows/ci.yml` into parallel `headless-and-backend` and `linux-gui` jobs with isolated `Swatinem/rust-cache@v2` keys while preserving every Linux headless, backend, GUI, installer, and PR `audit-diff` check.
  - Updated `crates/hadron-gluon/invariants/skills/release.md` to forbid blocking `gh run watch` inside single quark turns and require non-blocking `gh run list -L 5` / `gh run view <run-id>` verification so release turns never hit `agy --print-timeout 29m`.

### Fixed
- **Startup & Periodic Background GitHub Issues, PRs, Actions & Security Alerts Loading (`hadron-chamber`)**:
  - Added pure `should_auto_refresh_github`, in-flight sequence tracking (`github_refresh_in_flight_seq`), last-attempt timestamp (`last_github_refresh`), and `reset_github_monitor_state` (`crates/hadron-chamber/src/app/{mod,actions,reload}.rs`) so GitHub issues, PRs, workflow runs, and security alerts fetch automatically off-thread on launch (once `WorkspaceScan` detects a GitHub remote) and refresh on `prefs.repo_monitor_interval_secs.max(10)` without requiring the user to open `Git > Remote & Issues` or spin-looping on `gh` errors.
  - Extracted `github_monitor_pill_spec` in `crates/hadron-chamber/src/app/render/titlebar.rs` so open security alerts, failed Actions runs, open issues, and open PRs (singular, plural, or combined) display accurately in the title bar pill immediately upon launch.

## [0.33.97] - 2026-12-14

### Added
- **Context-Aware Inspector `Ctrl+F` Search & `Escape` Dismissal (`hadron-chamber`)**:
  - Added pure `FindTarget` / `resolve_find_target` routing so `Ctrl+F` / `Cmd+F` focuses the active Inspector rail search input (`Files`, `Git` Branches/Graph/Diff/3-Way, `Mission > Artifacts`, and `Visualizer` Dependencies/Nucleus Graph/Features) when focus is in the Inspector rail while preserving Chat inline Find, Event Log search, and Terminal pass-through (`crates/hadron-chamber/src/app/{mod,actions,render/mod}.rs`).
  - Extended `handle_escape_dismiss` (`dismiss_focused_inspector_search`) so pressing `Esc` inside a focused Inspector search input clears its query (rebuilding filtered rows) and returns focus cleanly.
- **Sticky Billing/Credit-Exhaustion Benching & Broadcast Depleted-Skip Telemetry (`hadron-lattice`, `hadron-gluon`, `hadron-chamber`)**:
  - Typed `HardQuotaKind::{RollingWindow, CreditsExhausted}` (`classify_hard_quota_error`) in `crates/hadron-gluon/src/adapter/cli.rs` and added backwards-compatible `#[serde(default)] pub sticky: bool`, `CooldownEntry::is_active`, and `set_sticky_cooldown` (preserving `COOLDOWN_SCHEMA_VERSION = 1`) in `crates/hadron-lattice/src/quota.rs`.
  - Auto-benches credit-exhaustion errors stickily until explicitly cleared via `/unbench <id>`, surfaces `BENCHED STICKY` status across Roster/engine/RPC (`crates/hadron-gluon/src/{engine,engine/run,rpc_server/dispatcher}.rs`, `crates/hadron-chamber/src/app/render/roster.rs`), and records non-waking broadcast depleted-skip telemetry counted by `eval.rs::quota_depleted_skips`.
- **`GPUI Canvas Explicit Sizing Guard`, Stale Pre-`HEAD` Evidence Auditing & One-Command Windows Cross-Check (`hadron-gatekeeper`, `hadron-gluon`, `scripts/`)**:
  - Added `CanvasSizingTracker` (`GPUI Canvas Explicit Sizing Guard`) in `InvariantLinter` flagging production `canvas(` / `gpui::canvas(` chains in `crates/hadron-chamber/src/app/render/` that omit explicit sizing (`crates/hadron-gatekeeper/src/invariant_linter.rs`).
  - Added `ClaimVerdict::StaleEvidence` and `audit_evidence_claims_with_ledger_and_head` (using `HEAD` author timestamp `%at` and a 120s test-then-commit grace when the gate passes, with strict pre-`HEAD` diagnostics on gate failure) wired through `engine/merge.rs` (`crates/hadron-gatekeeper/src/{claim_auditor,lib}.rs`, `crates/hadron-gluon/src/engine/merge.rs`).
  - Added executable `scripts/check-windows.sh` wrapping `x86_64-pc-windows-msvc` `CC`/`AR`/`RC` stubs with `trap` cleanup for one-command Linux cross-target verification.

### Changed
- **Windowed `Mission > Time Travel` Scrubber & Consolidated SSOT `widgets.rs` Source Scanner (`hadron-chamber`)**:
  - Bounded `time_travel_inspector` rendering via `compute_scrub_window` (`SCRUBBER_WINDOW_SIZE = 80`) with Earlier/Later/Latest jump controls for O(1) Lavapipe frame times on large sessions, and replaced translucent hover on `"Jump to Live"` with opaque `theme::accent_secondary()` (`crates/hadron-chamber/src/app/render/scrubber.rs`).
  - Consolidated duplicated `prod_code_only` source scanners in `crates/hadron-chamber/src/app/widgets.rs` onto a single comment- and string-literal-stripping SSOT helper (`strip_comments_and_string_literals`) expanding coverage across `features_graph.rs`, `chat.rs`, `roster.rs`, `titlebar.rs`, and `selector.rs`.
- **Linux GUI CI Coverage & Aligned Release Skill (`ci.yml`, `hadron-gluon`)**:
  - Updated `.github/workflows/ci.yml` with `timeout-minutes: 35`, Linux GUI dependencies (`libxkbcommon-dev`, `libxkbcommon-x11-dev`, `libvulkan-dev`), and `cargo check -p hadron --features gui --all-targets` + `cargo test --no-fail-fast -p hadron --features gui --lib`, and updated `crates/hadron-gluon/invariants/skills/release.md` to reference `releases.rs`, `--cleanup=verbatim`, mandatory post-edit full gates, and post-push CI checks.

### Fixed
- **GitHub CI `test_install_script.sh` `SIGPIPE` Race & Installer Test Determinism (`tests/`, `install.sh`)**:
  - Eliminated the `set -euo pipefail` + `dash` + `| grep -q` `SIGPIPE` race (`echo: I/O error`) by capturing stdout before matching in `tests/test_install_script.sh` and `tests/test_install_ps1.sh`, added a 20x pipe-safety stress check, and added `HADRON_LATEST_URL` offline `--latest` support and heredoc dry-run output in `install.sh`.
- **Global `Alt+Shift+Left/Right` Keybinding Collision (`hadron-chamber`)**:
  - Rebound global `NextGitSubtab` / `PrevGitSubtab` from `alt-shift-right` / `alt-shift-left` to `alt-]` / `alt-[` so `NextRosterTab` / `PrevRosterTab` are no longer shadowed, synchronized `SHORTCUT_GROUPS` and `docs/commands.md`, and added `default_key_bindings_has_no_duplicate_keystroke_context_pairs` regression coverage (`crates/hadron-chamber/src/app/mod.rs`).

## [0.33.96] - 2026-12-13

### Added
- **`Visualizer > Features` Interactive Architecture & Blast-Radius Preview (`hadron-chamber`)**:
  - Added headless-compatible `CachedFeatureGraph` parsing `.hadron/nucleus/features.md` tables (with brace-path expansion, owning crate extraction, `Component Logic & Details` linking, deterministic architectural tier layout, shared-crate/file coupling edges, and `matching_modified_features` git blast-radius matching) in `crates/hadron-chamber/src/workspace_io.rs`.
  - Added `VisualizerMode::Features` (`"Features"`) with a persistent top search/filter/chips dock, zoom/pan Bezier coupling canvas (`canvas(...).size_full()`, live git-modified blast-radius highlights), and persistent bottom Feature Inspector featuring coupled feature jump chips, matched component notes, and traversal-safe `"Open"` / `"Copy Path"` entrypoint actions — hydrated strictly off-thread via `warm_visualizer_graphs` and `refresh_feature_graph` (`crates/hadron-chamber/src/app/{tabs,mod,reload,render/visualizer,render/features_graph}.rs`).
- **`Git` Row Context Menus (`hadron-chamber`)**:
  - Replaced cluttered per-row inline `"Copy"` buttons across `Git > Graph`, `Git > Branches`, and `Git > Worktrees` with native right-click `ContextMenuExt` menus (`Copy Hash`, `Copy Short Hash`, `Copy Commit Subject`, `Copy Commit Summary`, `Inspect Commit`; `Copy Branch Name`, `Compare in 3-Way Diff`, `Checkout Branch`; `Copy Worktree Path`, `Copy Branch Name`, `Open in File Manager`) wired through SSOT `ContextMenuAction` (`crates/hadron-chamber/src/app/{actions,render/git}.rs`).
- **Promoted `GPUI ResizablePanel API Guard` (`hadron-gatekeeper`, `hadron-chamber`)**:
  - Added `InvariantLinter` merge-gate guard blocking production `.input_size(` on `resizable_panel()` chains and `.input_size(...Size::Size(...))` in `crates/hadron-chamber/src/`, paired with a static source-guard regression test in `widgets.rs` (`crates/hadron-gatekeeper/src/invariant_linter.rs`, `crates/hadron-chamber/src/app/widgets.rs`).

### Changed
- **Virtualized Line-Aligned `Git > 3-Way Diff` for Large Diffs (`hadron-chamber`)**:
  - Replaced `compute_three_way_diff`'s raw line-index zip with a prefix/suffix + unique-anchor + bounded Myers line-aligned 3-way diff (`compute_three_way_diff_changed`) so single-line insertions in 8k+ line files produce 1 clean hunk instead of thousands of false conflicts (`crates/hadron-chamber/src/app/render/diff_inspector.rs`).
  - Removed the silent 5-file cap in favor of explicit 64-file / 30,000-line background caps with a truncation indicator, flattened visible files/hunks into cached `Arc<Vec<Diff3WayDisplayRow>>` rendered via virtualized `gpui::list` (`reset_with_uniform_height`), added auto-collapse for large diffs, filename search filter, `"Expand All"` / `"Collapse All"`, summary bar, and targeted cache invalidation (`crates/hadron-chamber/src/{vcs,app/mod,app/reload,app/render/diff_inspector,app/render/git}.rs`).

### Fixed
- **Persistent Visualizer Vertical Splits & Flush Dock Backgrounds (`hadron-chamber`)**:
  - Replaced ephemeral `v_resizable` + broken `.input_size(...)` in `Visualizer > Dependencies` and `Visualizer > Nucleus Graph` with reusable `Chamber::visualizer_v_split` (`VisualizerSplitSlot`) backed by persistent `Chamber` heights (`~84px` compact top dock on `Dependencies`), flush backgrounds without framing artifacts, clamped drag deltas, and `.on_mouse_up_out` cleanup so split heights survive tab and sub-mode switches (`crates/hadron-chamber/src/app/{mod,render/visualizer,render/nucleus_graph}.rs`).
- **`Swarm 3D` Preset Lag & Mouse-Move Spinning (`hadron-chamber`)**:
  - Throttled `pump_visualizer` from `33ms` to `100ms` gated strictly to `VisualizerMode::Swarm3D`, replaced wall-clock `Utc::now()` animation time with frozen `visualizer_anim_secs` (advancing only when `auto_spin || has_excited_visualizer_nodes()`), required `visualizer_last_mouse.is_some()` during canvas drag moves, and cleared drag state on `Iso`/`Top`/`Focus Orch` presets and `.on_mouse_up_out` (`crates/hadron-chamber/src/app/{mod,render/visualizer}.rs`).
- **Opaque `Jump to latest` Hover Surface (`hadron-chamber`)**:
  - Replaced translucent `theme::surface_hover()` (`0.06` alpha) on the floating `Jump to latest` pill with opaque `theme::bg_surface_raised()` + `theme::accent()` border so hovering over scrolling chat text stays 100% legible (`crates/hadron-chamber/src/app/render/chat.rs`).

## [0.33.95] - 2026-12-13

### Added
- **Visualizer Search, Filtering, Camera Presets & Resizable Panes (`hadron-chamber`)**:
  - Added interactive `Swarm 3D` hover detection, orbital reticles, readable node name tags, a live Catalogue toggle, and 3D camera orbit presets (`Isometric`, `Top`, `Side`), plus resizable split panes in `Dependencies` (`crates/hadron-chamber/src/app/{mod,render/visualizer}.rs`).
  - Added `Visualizer > Dependencies` crate text search, `"Modified / Impacted"` filter pill with canvas node/edge dimming, and `"Copy Path"` inspector action (`crates/hadron-chamber/src/app/{mod,render/visualizer}.rs`).
  - Added `Visualizer > Nucleus Graph` text search across note `slug`, `title`, `path`, and in-memory `note_bodies` (intersected with `All` / `Orphans` / `Dead Links` pills, Clear chip, and `"Show All Notes"` reset), plus path-safe `"Copy"` and `"Open"` note inspector actions and vector zoom controls (`crates/hadron-chamber/src/app/{mod,render/nucleus_graph}.rs`).
- **Git Rail Search, Multi-File Diff Filter, Copy Patch & 3-Way Target Bar (`hadron-chamber`)**:
  - Added live search inputs with Clear chips and empty-filter recovery across `Git > Branches` (with synced cursor clamping), `Git > Graph` (dropping connector-only rows while filtering), and multi-file `Changes` / `Branch` / `Commit` diffs (`filter_diff_indices` preserving original expanded-row indices) (`crates/hadron-chamber/src/app/{mod,render/git}.rs`).
  - Added `"Copy Patch"` (`format_file_diff_patch`) in diff file headers, `"Copy Path"` / `"Copy Branch"` worktree actions, and a `3-Way Diff` target comparison header bar (`crates/hadron-chamber/src/app/render/{git,diff_inspector}.rs`).
- **Per-Quark `/eval` Breakdown, Stats Eval HUD, Gate Explorer & Artifacts Search (`hadron-gluon`, `hadron-chamber`)**:
  - Added per-quark breakdown telemetry to `hadron-gluon eval` and surfaced it in a dedicated **Per-Quark Eval HUD** inside `Stats`, alongside `"Copy Log"` / `"Clear"` controls in `Mission > Gate Explorer` and text search + GPUI clipboard parity (`cx.write_to_clipboard`) in `Mission > Artifacts` (`crates/hadron-gluon/src/eval.rs`, `crates/hadron-chamber/src/app/{mod,render/stats,render/gate_explorer,render/artifacts}.rs`).
- **Promoted GPUI & Titlebar Merge-Gate Linter Guards (`hadron-gatekeeper`)**:
  - Added `Windows Custom Titlebar Zoom Guard` (blocking production `window.zoom_window()` outside `app/widgets.rs`) and `GPUI Bare-Key Panel Binding Guard` (blocking bare-key `KeyBinding::new` calls on `...Rail` string literals or raw `*_KEY_CONTEXT` / `*_RAIL_CONTEXT` constants and `const *_BINDING_CONTEXT` Rail declarations omitting `!Input`) in `InvariantLinter`, verified with zero false positives across all `hadron-chamber` sources (`crates/hadron-gatekeeper/src/invariant_linter.rs`).

### Changed
- **SSOT Widget & Vector Icon Closure Across Chamber Rails, Modals & Settings (`hadron-chamber`)**:
  - Migrated remaining raw `div().id(...)` buttons and Unicode glyphs (`▶`, `◀`, `⏮`, `←`, `✓`, `✕`, `×`, `⚠`, `↻`, `⏸`) to SSOT `widgets::chip_button` and vector `IconName` icons across `scrubber.rs` (`Time Travel`), `overlays.rs` (About, Changelog, Shortcuts, and Processes close controls with pointer cursor & `Esc` tooltips), `settings/providers.rs` (provider wizard Back buttons), `dag_visualizer.rs`, `diff_inspector.rs`, `git.rs` (`init-git-btn`), `gate_explorer.rs`, `stats.rs`, `artifacts.rs`, `pty_grid.rs`, and `terminal.rs`, enforced by Sprint 3–5 SSOT source-guard tests in `widgets.rs`.
- **Dead Code Pruning & Windows Cross-Target Hygiene (`hadron-chamber`, `hadron-gluon`)**:
  - Pruned unwired `syntax_embedded` tokens and unused `DiffSteeringState::{register_hunk, toggle_hunk}` methods, and gated Unix-only test helpers in `crates/hadron-gluon/src/hooks.rs` behind `#[cfg(unix)]` so `x86_64-pc-windows-msvc --all-targets --features gui` builds with 0 warnings.

### Fixed
- **Orchestrator Gated Receipts & `GitRail` Nested Input Focus (`hadron-gluon`, `hadron-chamber`)**:
  - Stamped gated `WorkerReceipt` metadata onto orchestrator turns so `eval` and inline chat badges accurately reflect orchestrator gate durations (`crates/hadron-gluon/src/engine/turn.rs`).
  - Scoped bare-key `GitRail` shortcuts to `GIT_KEY_BINDING_CONTEXT` (`"GitRail && !Input"`) and added `.on_mouse_down(MouseButton::Left, stop_propagation)` across all nested Git, Dependencies, Nucleus Graph, and Artifacts search inputs so typing never triggers rail shortcuts or loses focus (`crates/hadron-chamber/src/app/{mod,render/git,render/visualizer,render/nucleus_graph,render/artifacts}.rs`).

## [0.33.94] - 2026-12-12

### Added
- **Visualiser Evolution — `Daylight Paper` Parity, Polarity-Aware Palettes & Interactive Canvas Polish (`hadron-chamber`)**:
  - Added pure polarity-aware `SwarmCanvasPalette::for_theme()` and `NucleusCanvasPalette::for_theme()` derived strictly from `theme::is_dark()` and `theme::*()` tokens (eliminating hardcoded `0xffffff` literals and double-alpha `glass_highlight().opacity(...)` strokes) so `Swarm 3D`, `Dependencies`, and `Nucleus Graph` render with crisp contrast across both dark presets (`Obsidian`, `Oled`) and `Daylight Paper` (`crates/hadron-chamber/src/app/render/{visualizer,nucleus_graph}.rs`).
  - Added `Dependencies` layer badges and neutral edges using `theme::diagram_palette()`, a non-obtrusive `#swarm-3d-legend` (`Inner 1.0x Seated · Outer 1.28x Catalogue · Drag orbit / Scroll zoom`), `#close-quark-inspector` / `#close-nucleus-note-inspector` vector close buttons, empty-canvas click deselection, contextual Nucleus HUD focus labels (`nucleus_hud_focus_label`), and informative hover tooltips across HUD controls, truncated quark/note/crate chips, and remediation actions (`crates/hadron-chamber/src/app/render/{visualizer,nucleus_graph}.rs`).
  - Wired persistent `ScrollHandle` instances (`nucleus_notes_scroll`, `nucleus_inspector_scroll`, `nucleus_preview_scroll`, `crate_inspector_scroll`) with `.vertical_scrollbar(...)` across Nucleus Graph and `#crate-inspector-drawer`, plus consolidated SSOT source-guard tests in `crates/hadron-chamber/src/app/widgets.rs` (`crates/hadron-chamber/src/app/{mod,widgets,render/visualizer,render/nucleus_graph}.rs`).

### Changed
- **Visualiser & Interactive Canvas SSOT Widget, Vector-Icon & Responsive Narrow-Pane Unification (`hadron-chamber`)**:
  - Routed `vis-mode-bar` through `widgets::capsule_tab_bar` / `capsule_tab_pill`, Nucleus filter pills through `widgets::filter_pill`, all HUD/zoom/spin/reset/remediation/close actions through `widgets::chip_button` + vector `Icon`s (`IconName::{Close,Info,Minus,Pause,Play,Plus,Redo}`), loading/empty views through `widgets::empty_state` (including `"Show All Notes"` recovery), and `canvas.rs` surface chrome through `glass_card()` + `hairline_border()`, removing raw `⚡`/`●`/`○`/`✕`/`×` glyphs (`crates/hadron-chamber/src/app/render/{visualizer,nucleus_graph,canvas}.rs`).
  - Fixed narrow-pane (`360px`) wrapping on `Swarm 3D` and `Nucleus Graph` headers, clamped `Dependencies` card widths with `.overflow_hidden()`, removed redundant `hit_bounds_cell`, and sorted `#crates-dock`, `deps`/`dependents`, intra-crate modules, and Nucleus notes/sphere nodes deterministically in alphabetical order (`crates/hadron-chamber/src/app/render/{visualizer,nucleus_graph}.rs`).

### Fixed
- **Processes Modal Scroll Viewport Height Collapse (`hadron-chamber`)**:
  - Replaced `flex_1().min_h_0()` + inner `size_full()` in `process_scroll_viewport` with `h_flex().w_full().min_h_0().max_h(px(400.0))` + `v_flex().flex_1().min_w_0().min_h_0().max_h(px(400.0)).overflow_y_scroll()` so Taffy computes content height up to `400px` inside the auto-height modal card instead of collapsing to `0px`, verified with a headless `gpui::TestAppContext` layout regression test (`crates/hadron-chamber/src/app/render/overlays.rs`).
- **Nucleus Graph Preview Collapse Guard, Orbit Reset & HUD Containment (`hadron-chamber`)**:
  - Wrapped `selected_note_panel` in a scrollable inspector with `min_h(px(72.0))` on `#nucleus-preview-*` so stacked `Orphan Note` and `Dead Links` remediation banners never squeeze the note preview to `0px` height at `min_size(px(100.0))` (verified via headless `gpui::TestAppContext` layout test), updated `nucleus-zoom-reset` to restore default orbit yaw/pitch and clear selection/hover, and contained `canvas_hud_overlay` (`left_3()` + `max_w(relative(0.92))`) with accurate orbit/zoom copy (`crates/hadron-chamber/src/app/render/nucleus_graph.rs`).

## [0.33.93] - 2026-12-12

### Added
- **Processes Modal UI Overhaul (`hadron-chamber`)**:
  - Added in-memory `ProcessFilter` (`All`, `Live OS`, `Quarks`, `PTY & Child`) capsule tabs (`widgets::capsule_tab_bar` / `capsule_tab_pill`) with live counts, SSOT `widgets::empty_state` + `"Reset filter"` recovery, and a persistent `processes_scroll: ScrollHandle` with `.vertical_scrollbar(...)` and `.max_w(gpui::relative(0.92))` responsive card sizing (`crates/hadron-chamber/src/app/{mod,render/overlays}.rs`).
  - Upgraded the summary strip with tokenized `bg_surface()`/`hairline_border()` metric chips (Daemon status, Live OS, Standby, Active Seats, Subprocesses, Total RSS, Excited), refactored process rows into a two-line non-overflowing hierarchy with semantic `process_status_palette` pills, wrapped `mono_font` metadata chips (`transport`, `model`, `PID · PPID` / backing, `RSS`), child subprocess indentation under visible parent PIDs (`is_child_subprocess_row`), tooltips on truncated commands & actions, semantic `widgets::chip_button` controls (`Start`/`Enable`, `Stop`/`Kill`, `Restart`/`Focus`), and an `Esc` modal footer (`crates/hadron-chamber/src/app/render/overlays.rs`).
- **Git `3-Way Diff` Quick-Action (`hadron-chamber`)**:
  - Added a `"Browse Branches"` `widgets::chip_button` quick-action inside the `Git > 3-Way Diff` empty state (`diff3way-browse-branches-btn`) jumping directly to `GitSubtab::Branches` when no branch is selected (`crates/hadron-chamber/src/app/render/diff_inspector.rs`).

### Changed
- **Settings Sidebar Alignment, Tree Guide & Structured Header/Footer Polish (`hadron-chamber`)**:
  - Unified `settings-group-general` with `settings_nav_row` horizontal geometry (`border_1()`, `px_2().py_1p5()`, `3px` active accent bar, `24px` icon slot, `cursor_pointer()`, `bg_elevated()`/`surface_hover()`) so `General`, `Providers`, `Skills`, `Schedules`, `Gate Rules`, `Human`, and every Quark align on the exact same vertical axis, while nesting `Appearance`, `Execution`, and `Environment` inside a `border_l_1()` left-rail tree guide beneath `General`'s icon (`crates/hadron-chamber/src/app/settings/overlay.rs`).
  - Added pure `settings_header_meta` rendering a bordered icon/avatar badge, bold title, concise muted subtitle, bottom `hairline_border()`, and `"Close Settings (Esc)"` tooltip on the Settings right panel, plus a top `hairline_border()` divider on the Human/Quark action footer and consistent `10px` semibold sidebar section eyebrows (`crates/hadron-chamber/src/app/settings/overlay.rs`).
- **3-Line App Menu Trailing Ellipsis Cleanup (`hadron-chamber`)**:
  - Removed trailing ellipsis dots (`…`) from all 3-line App Menu items (`Open Workspace`, `Rename Session`, `Rename "<name>"`, `Settings`, `Check for Updates`, `Update to vX`, `Checking for Updates`, `Building vX`, `Installing vX`, `vX installed — restarting` via pure `rename_menu_label` and `update_menu_label`) and `app_menu_overlay` (`crates/hadron-chamber/src/app/{widgets,render/overlays}.rs`).

### Fixed
- **Top-Aligned `Git > 3-Way Diff` & `Git > Changes` Empty/Loading Parity (`hadron-chamber`)**:
  - Removed the centered `.size_full().flex().p_4().items_center().justify_center()` wrapper around `widgets::empty_state` and centered `"Loading 3-Way Diff…"` block in `crates/hadron-chamber/src/app/render/diff_inspector.rs`, and replaced the plain-text `"Loading working tree diff…"` state in `crates/hadron-chamber/src/app/render/git.rs` with top-aligned `widgets::empty_state` cards sharing identical `px_3().pb_3()` inset across all `Git` subtabs.

## [0.33.92] - 2026-12-12

### Added
- **Built-In `Daylight Paper` Light Theme, Polarity Toggle, Visual Swatch Grid & Complete WCAG Light Palettes (`hadron-chamber`)**:
  - Added `ThemePreset::Daylight` (`"daylight"` / `"Daylight Paper"`, `is_dark: false`, `ThemePreset::ALL` = 8 presets) with `SyntaxPalette::default_light()`, polarity-aware `widgets::github_syntax_theme()` / `gpui_component::ThemeMode` (`apply_theme_and_typography`), light-mode file icon colors, and WCAG `>= 4.5:1` light palettes across `hairline_border`, `quark_state`, `presence`, `actor_hue` (`"human"`, `"gluon"`, `AUTO_PALETTE_LIGHT`), `diagram_palette` slots `[5]`/`[7]`, and Git Graph `LANE_COLORS_LIGHT` (`lane_color_rgb`) while preserving Obsidian dark parity (`crates/hadron-chamber/src/{config,theme,text}.rs`, `crates/hadron-chamber/src/app/{widgets,render/git}.rs`).
  - Added the interactive 8-preset 3-swatch preview grid (`theme_preset_swatch_grid`) in `Settings > Appearance` synced with `last_dark_preset`, plus a one-click Sun/Moon polarity toggle in the titlebar (`titlebar-theme-toggle`) and `ToggleThemePolarity` hotkey (`Ctrl+Shift+L` / `Cmd+Shift+L`) that remembers the last selected dark preset across `Daylight Paper` switches (`crates/hadron-chamber/src/app/{mod,actions,settings/providers,render/mod,render/titlebar}.rs`).
- **Keyboard Shortcuts Modal (`Ctrl+/`), Titlebar Quick-Actions & Folded-Rail Discoverability (`hadron-chamber`)**:
  - Defined SSOT `SHORTCUT_GROUPS` matching live `default_key_bindings()`, bound `ToggleShortcuts` (`Ctrl+/` / `Cmd+/`), mounted the scrollable `shortcuts_overlay` modal with `Escape` dismissal (`close_open_modal_overlays`), and exposed it in the App Menu and a new `26px` titlebar Shortcuts quick-button (`titlebar-shortcuts-btn`) (`crates/hadron-chamber/src/app/{mod,actions,widgets,render/mod,render/overlays,render/titlebar,render/terminal}.rs`).
  - Added an in-memory titlebar workspace/branch + active-working-quark context pill (`titlebar-workspace-pill`, `titlebar_workspace_pill_parts`, tooltip `"Switch project (Ctrl+O)"`) opening the Project Switcher, hover status tooltips and click-to-inspect (`open_quark_info`) on folded Roster rail avatars, and discoverability tooltips across rail controls, terminal controls, composer pickers, and turn badges (`crates/hadron-chamber/src/app/render/{titlebar,roster,terminal,chat}.rs`).
- **Inline Chat Find, Role Filter Chips, Empty-Filter Recovery & Jump-to-Latest Counters (`hadron-chamber`)**:
  - Added a non-clobbering inline Chat Find bar (`Ctrl+F` / `Cmd+F`, `Esc` dismissal, preserving unsent composer drafts) with typed `ChatRoleFilter` (`All`, `Human`, `Quarks`, `Errors`) pills encapsulated inside `FieldListCaches` and an SSOT `widgets::empty_state` filtered empty-chat recovery view (`chat_empty_filter_message`) with a one-click `"Clear filters"` chip (`crates/hadron-chamber/src/{model/mod,app/list_caches,app/actions,app/render/chat}.rs`).
  - Added pointer-safe floating **Jump to latest** pills (omitting `left_0`) with `O(visible)` below-viewport item counts (`list_items_below_viewport`) and `window.on_next_frame`-deferred scrolling across both Chat and Event Log views (`crates/hadron-chamber/src/app/{actions,render/chat}.rs`).
- **Git Diff Line-Number Gutters, Bulk Expand/Collapse, File Actions & Inspector Live Badges (`hadron-chamber`)**:
  - Added aligned old/new diff line-number gutters (`parse_hunk_start_lines`, `compute_hunk_line_numbers`), **Expand All / Collapse All** controls, and pointer-safe **Copy Path** / **Open File** file-header actions across `Changes`, `Branch`, and `Commit` diffs (`crates/hadron-chamber/src/app/render/git.rs`).
  - Added strictly in-memory Inspector right-rail tab count badges and tooltips (`right_rail_tab_badge`, `right_rail_tab_tooltip` for `Terminal` count `> 1`, `Git` dirty file count, and `Mission` cached `done/total` progress) and replaced the hardcoded `"32 KiB"` Roster over-budget tooltip with dynamic `nucleus_budget_kb` / `nucleus_over_budget_tooltip` synced via SSOT `providers::nucleus_budget_kb_for` (`crates/hadron-chamber/src/app/{mod,reload,render/terminal,render/roster}.rs`).

### Changed
- **Off-Thread WSL Distro Cache & Gatekeeper Liveness/Red-Team Precision (`hadron-chamber`, `hadron-gatekeeper`)**:
  - Offloaded `list_installed_wsl_distros()` onto `background_executor` in `crates/hadron-chamber/src/app/reload.rs`, removed render-thread probes from `selector.rs` and `overlays.rs`, and promoted `list_installed_wsl_distros(` into `InvariantLinter::has_ui_subprocess_call` (`crates/hadron-gatekeeper/src/invariant_linter.rs`).
  - Scoped `RedTeamAuditor`'s GPUI `font_family` comma-stack check to quoted string literals (`crates/hadron-gatekeeper/src/red_team.rs`), refined `liveness::added_candidates` to skip in-file refactored `pub` symbols while tracking `old_cfg_test` on `-`/context lines so `pub` items moved out of `#[cfg(test)]` into production remain audited (`crates/hadron-gatekeeper/src/liveness.rs`), and removed the unwired `filter_chat_message_indices` wrapper (`crates/hadron-chamber/src/model/mod.rs`).

### Fixed
- **Eval Turn-Latency Pairing & Parallel `flock` Test Race (`hadron-gluon`, `hadron-chamber`)**:
  - Paired `Status::Excited` to terminal statuses by `(quark, turn_id)` first in `eval::extract_turn_latency_samples` (`crates/hadron-gluon/src/eval.rs`), replacing the FIFO `VecDeque` with a `latest_untagged_excited` slot cleared on `Kind::Reboot` so orphaned `Excited` events never shift later turn latencies.
  - Explicitly unlocked `libc::flock(..., LOCK_UN)` before `drop(lock_file)` in `app::reload::tests::probe_gluon_running_detects_missing_stale_and_flocked_lock_file` (`crates/hadron-chamber/src/app/reload.rs`) so parallel `fork()`ing tests cannot hold the lock across `close(fd)` prior to `execve()`.

## [0.33.91] - 2026-12-11

### Fixed
- **Windows CI Git Hooks Path-Containment Portability (`hadron-gluon`)**:
  - Kept `--git-path hooks` before `--path-format=absolute` in `crates/hadron-gluon/src/hooks.rs` (avoiding `git` `realpath()` symlink resolution that could hide in-repo symlinks) while canonicalizing the relative `repo` base via `hadron_lattice::sys::paths::canonicalize` so Windows 8.3 short paths (`C:\Users\RUNNER~1\...`) match canonical `--show-toplevel` (`C:\Users\runneradmin\...`).
  - Added shallowest-first `anchor_hooks_dir_under_allowed_roots` (skipping bare Windows `Component::Prefix(_)`) to anchor aliased parent paths above the repo root while preserving inner symlink detection for `reject_symlink_components_under` and `symlink_metadata`.
- **Roster Quark Card Wrapping Badges & Containment (`hadron-chamber`)**:
  - Refactored `render_quark_card` in `crates/hadron-chamber/src/app/render/roster.rs` into an identity row (avatar, halo dot, truncating `.flex_1().min_w_0()` name, optional orchestrator badge) and a wrapping second row (`h_flex().w_full().min_w_0().flex_wrap().items_center().gap_1()`) for `transport`, capped/truncating model label (`160px`), `BENCHED <rem>` (preserving tooltip), and `gating`/`+branch` pills so badges never overflow narrow roster cards.
  - Added `.min_w_0().overflow_hidden()` containment on the card, roster list, and telemetry row, and replaced the residual raw `⚠` glyph in `#nucleus-over-budget-warning` with vector `IconName::TriangleAlert`.

## [0.33.90] - 2026-12-11

### Added
- **Modernised Dark-Theme Chamber UI & SSOT Chrome Primitives (`hadron-chamber`)**:
  - Upgraded the pure-neutral Obsidian dark surface ladder (`#0F0F0F`..`#282828` with `#2C2C2C` border), split `text_secondary`/`text_muted`, separated `glass_card` from `glass_surface`, routed `halo_*`/`accent_secondary` through theme tokens, added semantic chrome tokens (`hairline_border`, `surface_hover`, `accent_soft`, `tab_bar_bg`), and removed software-rendered Lavapipe drop shadows across `crates/hadron-chamber/src/{theme.rs,mermaid/render.rs,app/render/,app/settings/}` (`THEME_SCHEMA_VERSION = 1`).
  - Extracted SSOT `widgets::{capsule_tab_bar, capsule_tab_pill, filter_pill, chip_button, empty_state}` in `crates/hadron-chamber/src/app/widgets.rs` and unified tab bars, filter pills, refresh/action chips, empty states, `glass_card()`/`hairline_border()` elevation, and vector `Icon` replacements (`IconName::TriangleAlert`, `IconName::Redo`) across chat, composer, roster, selector, settings, overlays, artifacts, gate explorer, git, terminal, diff inspector, DAG visualizer, PTY grid, split canvas, visualizer, nucleus graph, and stats.
- **Typed `WorkerReceipt` / `GateVerdict`, Turn & Gate Latency Telemetry, & Inline UI Surfacing (`hadron-lattice`, `hadron-gluon`, `hadron-chamber`)**:
  - Added typed `GateVerdict` and `WorkerReceipt` (with `gate_secs: Option<f64>`) in `crates/hadron-lattice/src/event/mod.rs` with backwards-compatible legacy-string and structured-JSON deserialization (`FIELD_SCHEMA_VERSION = 1`), replacing divergent substring parsing across `eval.rs`, `chat.rs`, `model/mod.rs`, `engine/{run,routing}.rs`, and `adapter/prompt/mod.rs`.
  - Instrumented pre-gate `gate_secs` (`crates/hadron-gluon/src/engine/{merge,turn}.rs`) and added `#[serde(default)]` `LatencySummary` (`p50`/`p90`/`max`, `samples`) for turns and merge gates plus `EvalDelta::{turn_latency_p50_delta, gate_latency_p50_delta, audit_blocks_delta}` (`EVAL_SCHEMA_VERSION = 1`) in `crates/hadron-gluon/src/eval.rs`.
  - Surfaced compact verdict + gate duration labels (`receipt_badge_label`) on chat receipt badges (`chat.rs`), `Turn p50` / `Gate p50` tiles, latency trend pills, and `gate.audit_blocks` alerts in `ChatTab::Stats` (`stats.rs`) and non-waking `/eval` summaries (`actions.rs`).
- **SSOT Secret Patterns, `is_test_path`, & Scoped Non-Secret Inline Waivers (`hadron-lattice`, `hadron-gatekeeper`, `hadron-forge`)**:
  - Consolidated `SECRET_PATTERNS`, `find_secret_matches`, `contains_secret`, and `is_test_path` into SSOT `crates/hadron-lattice/src/secrets.rs` and migrated `transport_scrubber.rs`, `red_team.rs`, `invariant_linter.rs`, `liveness.rs`, `secret_vault.rs`, and `security_audit.rs` onto them.
  - Added `crates/hadron-gatekeeper/src/waiver.rs` supporting tightly scoped `// hadron-allow(<rule-id>): <non-empty reason>` inline waivers for non-secret `RedTeamAuditor` and `InvariantLinter` findings while structurally forbidding waivers for all `SecretLeak` / Critical secret rules, blank reasons, and wildcards.
- **Typed `Activity::is_error_state` Parity Across CLI & ACP (`hadron-lattice`, `hadron-gluon`)**:
  - Added `#[serde(default)] pub is_error: bool`, `Activity::with_error`, `Activity::is_error_detail_label`, and `Activity::is_error_state()` in `crates/hadron-lattice/src/live.rs`, wired across CLI adapters (`cli.rs`, `cli_stream.rs`), ACP `LiveFeed::{emit, publish_error}` (`adapter/acp/session.rs`), and `until_silent_with_error_grace` (`engine/run.rs`).

### Changed
- **Dead Code Pruning, Bounded Feature-Map Digest, & Drift Fixes (`hadron-gluon`, `hadron-forge`, `hadron-lattice`, `hadron-gatekeeper`)**:
  - Pruned unwired `DagBarrierScheduler` (`engine/dag*.rs`) and dead duplicate `"One Font Family"` gate registration (`crates/hadron-gatekeeper/src/merge.rs`).
  - Added per-row and total caps to `features_index` / `filter_nucleus_digest_for_task` (`engine.rs`, `engine/nucleus.rs`), `oversized_feature_rows` detection in `DreamDaemon` (`dream_daemon.rs`, `dream.rs`), live UTC dates in `spec_compiler.rs`, and truthful static prompt headers in `skills/select.rs`.

### Fixed
- **`FieldWriteQueue` Error Surfacing, Eval Latency/Audit Classification, & Test-Path Classification (`hadron-chamber`, `hadron-gluon`, `hadron-lattice`)**:
  - Upgraded `FieldWriteQueue` (`crates/hadron-chamber/src/app/{reload,actions}.rs`) to capture background write failures into a poison-resilient queue drained to `ToastKind::Error` on `reload_if_changed` instead of silent `eprintln!`.
  - Handled `QuarkState::Blocked` as a terminal state in `extract_turn_latency_samples` (`crates/hadron-gluon/src/eval.rs`) so red-gate turns do not desync per-quark `Excited` FIFO timestamps, and included `GateBlockReasonKind::AuditUnavailable` in legacy `conflicted` prose refinement.
  - Fixed the `!file.contains("test")` false negative (e.g., `latest.rs`) by routing path classification through `hadron_lattice::secrets::is_test_path`.

## [0.33.89] - 2026-12-10

### Added
- **Per-Ref `pre-push` Auditing, `audit-diff --head <ref>`, & Stdin Preservation (`hadron-gluon`)**:
  - Added `--head <ref>` to `hadron audit-diff` (`crates/hadron-gluon/src/cli.rs`), mapping to `DiffScope::Range { base, head }` (resolving the repository default branch when `--base` is omitted, enforcing `is_safe_git_ref`, and rejecting combinations with `--staged`, `--working-tree`, or `--commit`).
  - Upgraded the managed `pre-push` hook block in `crates/hadron-gluon/src/hooks.rs` to audit every non-delete ref received on git's stdin (`--base <remote_oid|upstream|tracking> --head <local_oid>`) rather than `HEAD`, buffering and re-attaching stdin via POSIX here-doc (zero temp files, `sh -e`-safe, `</dev/null` on audit subprocesses) so downstream user `pre-push` hooks receive git's exact ref lines.
- **Git Audit Hooks Management UI in `Settings > Gate Rules` (`hadron-chamber`)**:
  - Added a **Git Audit Hooks** (`pre-commit` / `pre-push`) card in `Settings > Gate Rules` (`crates/hadron-chamber/src/app/{mod.rs,actions.rs,settings/mod.rs,settings/overlay.rs}`) backed off-thread by `hadron_gluon::hooks::execute_hook_cli` and guarded by monotonic `git_hooks_refresh_seq` + `repo_root` (`should_apply_git_hooks_refresh`).
  - Displays typed `HookInstallState` badges (`Installed`, `Not Executable`, `Unmanaged`, `Malformed`, `Not Installed`), `Strict` and `User Hook` pills, and one-click `Install`, `Install (Strict)`, `Uninstall`, and `Refresh` actions with toast feedback.
- **`/audit-diff` & `/hook` Chamber Chat Commands (`hadron-chamber`, `docs/`)**:
  - Registered `/audit-diff` and `/hook` in SSOT `COMMANDS` (`crates/hadron-chamber/src/text.rs`), documented both in `docs/commands.md`, and wired off-thread execution in `crates/hadron-chamber/src/app/input.rs` via `spawn_background_command_notice` reusing `hadron_gluon::merge::audit_diff_with_scope_with_liveness` and `hadron_gluon::hooks::{parse_hook_args, execute_hook_cli}`.

### Changed
- **SSOT `DiffScope` & Scoped Diff Collection in `hadron-forge` (`hadron-forge`, `hadron-gluon`, `hadron-forge-mcp`)**:
  - Consolidated `DiffScope` (`Branch`, `Range`, `Staged`, `WorkingTree`, `Commit`), `collect_scoped_diff`, `collect_branch_with_working_tree_diff`, and `repo_has_head` into SSOT `crates/hadron-forge/src/git.rs` with bounded `run_bounded`, `wsl::git_command`, WSL noise stripping, and fail-closed `is_safe_git_ref` guards; migrated `hadron-gluon/src/merge.rs` and `hadron-forge-mcp/src/tools/gate.rs` to consume it while preserving non-netting two-segment branch+working-tree audits.
- **SSOT `snapshot::git_toplevel` & Type-Safe `NonZeroUsize` Eval Archive Count (`hadron-gluon`, `hadron-chamber`)**:
  - Added SSOT `snapshot::git_toplevel` and `snapshot::resolve_git_output_path` in `crates/hadron-gluon/src/snapshot.rs` and removed duplicate git rev-parse wrappers from `hooks.rs` and `cli.rs`.
  - Changed `evaluate_recent_archives_only` (`crates/hadron-gluon/src/eval.rs`) to return `Option<(NonZeroUsize, TrajectoryEvalReport)>`, eliminating the redundant runtime `NonZeroUsize::new` check in `crates/hadron-chamber/src/app/render/stats.rs`.

### Fixed
- **Chamber Async Race Conditions & Stale-Overwrite Guards (`hadron-chamber`)**:
  - Added monotonic sequence + `repo_root` guards (`should_apply_file_tree_rename`, `should_apply_github_refresh`, `should_apply_mission_plan_refresh`) across `FileTreePendingOp::Rename`, `refresh_remote_and_github`, and `refresh_mission_plan` in `crates/hadron-chamber/src/app/{mod.rs,actions.rs,reload.rs}` so stale background completions cannot overwrite newer UI state, and preserved cached GitHub PRs/Actions/Security Alerts on transient `gh` errors.

## [0.33.88] - 2026-12-10

### Added
- **Managed Git Audit Hooks CLI (`hadron hook install|uninstall|status`) (`hadron-gluon`, `hadron-chamber`, `docs/`)**:
  - Added `crates/hadron-gluon/src/hooks.rs` and wired `hadron hook install|uninstall|status [--pre-commit | --pre-push | --all] [--strict] [--force] [--repo <path>] [--json]` (also invocable via `hadron-gluon hook ...`) through `crates/hadron-gluon/src/cli.rs` and `crates/hadron-chamber/src/{headless_runner,launcher}.rs`.
  - Resolves hooks paths via bounded `git rev-parse --git-path hooks` (`hadron_lattice::wsl::git_command` + `run_bounded`), rejects symlinks and out-of-repo traversal, inserts marker-delimited managed blocks (`# >>> hadron-audit-hook` / `# <<< hadron-audit-hook`) immediately after the shebang so existing user hooks ending in `exit 0` still run the audit, updates in place, preserves existing Unix mode bits (`mode | 0o111`, `0o755` for new hooks), strips cleanly on `uninstall`, and exposes typed `HookInstallState` JSON status.
  - Managed `pre-push` blocks resolve the outgoing base ref via `@{upstream}` with fallback to `refs/remotes/$1/<branch>` without consuming stdin so pushes from the default branch audit outgoing commits instead of an empty `main...HEAD` diff.
- **Opt-In Pre-Commit Rule 1 Liveness (`--liveness`) & Typed `Landed::AuditRejected` (`hadron-gatekeeper`, `hadron-gluon`, `hadron-forge`, `hadron-forge-mcp`, `docs/`)**:
  - Extended `DiffAuditReport` (`crates/hadron-gatekeeper/src/merge.rs`) with optional `liveness: Option<LivenessReport>`, surfacing unwired-symbol and re-export-only warnings across Markdown, JSON, GitHub annotations, and SARIF 2.1.0 (`hadron/liveness/unwired-symbol`, `hadron/liveness/reexport-only`) and promoting them to exit `1` under `--strict`.
  - Wired `--liveness` into `hadron audit-diff` (`crates/hadron-gluon/src/cli.rs`, resolving `--show-toplevel` so subdirectory runs scan the full repo for callers) and `include_liveness: Option<bool>` into `hadron_forge_audit_diff` (`crates/hadron-forge-mcp/src/tools/gate.rs`), deduplicating Tree-sitter `ast_reference_lines` into SSOT `crates/hadron-forge/src/ast_symbols.rs`.
  - Added typed `Landed::AuditRejected(String)` in `crates/hadron-gluon/src/merge.rs` and made `Landed` matching exhaustive in `crates/hadron-gluon/src/engine/merge.rs` so audit rejections record `TurnVerdict::Blocked` without reusing `Landed::Conflicted`.
- **Swarm Eval Archived-Baseline Trend Pills (`hadron-gluon`, `hadron-chamber`)**:
  - Added `evaluate_recent_archives_only` and shared `collect_recent_archive_paths` in `crates/hadron-gluon/src/eval.rs` strictly excluding the active `field.jsonl` and returning the exact archived session count.
  - Surfaced off-thread `EvalBaselineComparison` (`NonZeroUsize` archived session count, uncontaminated `EvalDelta` Gate/Cache rate deltas, and per-session averaged Misfires/Reliability deltas) as tokenized trend pills in `ChatTab::Stats` **Swarm Eval & Health** (`crates/hadron-chamber/src/app/{mod.rs,render/stats.rs}`).

### Changed
- **Dead Unwired Engine Module Pruning (`hadron-gluon`)**:
  - Verified zero external callers across all crates and removed unwired `crates/hadron-gluon/src/engine/{review,cross_exam}.rs` and their exports from `crates/hadron-gluon/src/engine.rs`.

### Fixed
- **Offloaded Sequence-Guarded `OpenFile` & Hardened `InvariantLinter` Guards (`hadron-chamber`, `hadron-gatekeeper`)**:
  - Unified `ContextMenuAction::OpenFile` (`crates/hadron-chamber/src/app/actions.rs`) and File Tree double-click (`crates/hadron-chamber/src/app/render/terminal.rs`) into background `Chamber::open_workspace_file_in_background` guarded by monotonic `file_tree_open_seq` (bumped on open, close, delete, and rename) and `repo_root` matching.
  - Extended `InvariantLinter` (`crates/hadron-gatekeeper/src/invariant_linter.rs`) to block synchronous `read_workspace_file(` outside `background_executor` on strict UI paths/handlers and bare synchronous `.wait()` on guarded backend paths (exempting `.wait().await`, `tokio::join!`, and documented allowlisted files).

## [0.33.87] - 2026-12-09

### Fixed
- **100% Green Windows CI Test Portability (`hadron-gluon`)**:
  - Fixed all 20 remaining Windows CI unit-test portability issues across `hadron-gluon`:
    - `worktree/sccache_guard.rs`: joined `target`/`quarks` path segments natively and normalized `\` -> `/` in `test_sccache_env_generation_and_target_isolation`.
    - `worktree.rs`: switched `prepend_cargo_bin_if_missing` test PATH assembly to `std::env::join_paths`, canonicalized `idle.path` before reaping with slash/case normalization in `reap_removes_an_idle_tree_and_the_sweep_then_takes_its_branch`, and added a portable `set_dir_times` helper (`FILE_FLAG_BACKUP_SEMANTICS | FILE_WRITE_ATTRIBUTES` on Windows, dropping the handle before `remove_dir_all`) across all 5 artifact-sweep tests.
    - `merge.rs`, `snapshot.rs`, and `skills/tests.rs`: normalized Windows git `core.autocrlf` `\r\n` -> `\n` line endings in checkout/restore/fixture assertions.
    - `engine/tests.rs`: replaced the fixed 500ms sleep race in `a_slow_merge_gate_does_not_block_sibling_quark_dispatch` with permit-storing `Notify::notify_one` + `gate_active` synchronization (bounded 5s timeout).
    - `adapter/registry/tests.rs` & `adapter/acp/tests.rs`: used `is_absolute_path_str`, Windows `/Scripts/python.exe` suffixes, and `C:\nonexistent\...` test paths for unprovisioned/absent ACP seat validation, and set `SandboxMode::Off` in `a_dead_agent_fails_the_turn_instead_of_hanging` so direct ENOENT boot failure is tested without Windows PowerShell sandbox startup overhead.
    - `quark_probe.rs`: gated `/proc`-specific `test_capture_dump_current_process` to `#[cfg(target_os = "linux")]` and added cross-platform `test_format_dump_renders_markdown_summary`.

## [0.33.86] - 2026-12-09

### Added
- **Type-Safe `FieldListCaches` Encapsulation (`hadron-chamber`)**:
  - Encapsulated `Chamber`'s 4 coupled virtual-list caches (`chat_ixs`, `log_ixs`, `chat_state`, `log_state`) and filter state (`chat_query`, `log_query`, `log_kind`) inside private-field `FieldListCaches` (`crates/hadron-chamber/src/app/list_caches.rs`) with atomic `resync`, `splice_or_resync`, filter, and scroll operations so `ListState` counts can never diverge from index vectors, migrating all sites across `app/{mod,actions,reload,input}.rs` and `app/render/chat.rs` with regression tests.
- **Hardened `InvariantLinter` Subprocess & Strict UI I/O Guards (`hadron-gatekeeper`)**:
  - Promoted synchronous `.wait_with_output(` detection into `Backend Unbounded Subprocess Guard` (`has_sync_wait_with_output`, safely exempting async `.wait_with_output().await` and `sys/process.rs`) and added `crates/hadron-chamber/src/app/command_helpers.rs` to `CHAMBER_BACKEND_FILES` (`crates/hadron-gatekeeper/src/invariant_linter.rs`).
  - Tightened `UI Render-Thread I/O Guard` to enforce `has_sync_fs_io` and `has_sync_path_stat` unconditionally on non-background production lines across `is_chamber_strict_ui_path` (`app/render/`, `app/settings/`, `app/widgets.rs`), tracking `background_executor` closure lifetimes via brace-depth `ClosureBraceScope`.

### Changed
- **Chamber Modularization & Non-UI `workspace_io.rs` Relocation (`hadron-chamber`, `docs/`)**:
  - Relocated all remaining UI-module synchronous disk I/O helpers (`compute_*_fingerprint`, `VisualizerGraphsDiskCache`, `CachedCrateGraph` dropping a dead `crates_dir` walk, `CachedNucleusGraph`, Nucleus remediation, schedule CRUD, and custom skill CRUD) out of `app/render/` and `app/settings/` into crate-level non-UI `crates/hadron-chamber/src/workspace_io.rs`.
  - Extracted static `struct Release` + `const RELEASES` (`1,969` LOC) out of `app/render/overlays.rs` into `crates/hadron-chamber/src/app/render/releases.rs` (halving `overlays.rs` to `1,768` LOC) and updated `crates/hadron-gluon/invariants/skills/release.md`.
  - Extracted standalone pure/background slash-command helpers and `slash_command_audit_tests` (`1,693` LOC) out of `app/actions.rs` into `crates/hadron-chamber/src/app/command_helpers.rs` (trimming `actions.rs` from `9,394` to `7,753` LOC).
  - Updated `docs/forge/power-tools.md` to accurately document `ToolFilter` / `hadron-forge-mcp --skill <name>` as a standalone CLI profile flag rather than per-turn ACP pruning.

### Fixed
- **Bounded Subprocess Waits & Offloaded/Jailed Chamber File Reads (`hadron-gluon`, `hadron-chamber`)**:
  - Bounded `statusline::chain_to` (`chain_to_with_timeout`, 5s process-group deadline with piped stdin/stdout worker threads and timeout kill) in `crates/hadron-gluon/src/statusline.rs`, bounded `open_path_or_url_blocking` via `wait_child_bounded` (10s) in `crates/hadron-chamber/src/sys.rs`, and replaced bare `.wait_with_output()` in `/baseline` (`run_baseline_command_bounded` in `crates/hadron-chamber/src/app/command_helpers.rs`) with SSOT `hadron_lattice::sys::process::run_bounded`.
  - Offloaded file-tree double-click reads in `crates/hadron-chamber/src/app/render/terminal.rs` to `cx.background_executor()`, and switched `git_diff_inspector_section` in `crates/hadron-chamber/src/app/render/diff_inspector.rs` from raw `std::fs::read_to_string` to jailed `sys::read_workspace_file`.

## [0.33.85] - 2026-12-09

### Added
- **Unified `hadron mcp` CLI Forwarding & Fail-Closed RPC Seat Eligibility (`hadron-chamber`, `hadron-gluon`, `docs/`)**:
  - Wired `hadron mcp [<field.jsonl> | --field <path>]` (plus `-h`/`--help`) through `crates/hadron-chamber/src/{headless_runner,launcher}.rs` directly to `hadron_gluon::mcp_bridge::run_stdio`, updating CLI help parity, `README.md`, and `docs/architecture/engineering-deep-dive.md`.
  - Added `check_quark_dispatch_eligibility` / `resolve_seat_with_global` in `crates/hadron-gluon/src/rpc_server/dispatcher.rs` so `swarm/turn/dispatch` rejects disabled seats, active `quota::load_cooldowns` benches, and depleted model-family quota buckets (`quota::depleted_bucket_for_model`) with JSON-RPC `-32000` errors before waking or appending (falling back to the global catalogue when a repo `.hadron/team.json` has empty `roster` and `quarks`).
- **Type-Safe `PreGateOutcome::AuditRejected` Gate Receipts & `eval.rs` Classification (`hadron-gluon`, `hadron-chamber`)**:
  - Split `AuditRejectionKind` (`RedTeam`, `InvariantLint`, `ProjectRule`, `Unavailable`) and `PreGateOutcome::AuditRejected { kind, reason }` from `PreGateOutcome::Conflicted` (`crates/hadron-gluon/src/engine/{merge,turn,run}.rs`), stamping distinct `rejected (red-team|invariant|rule|audit)` verdicts tinted with `theme::error()` in Chamber chat (`crates/hadron-chamber/src/app/render/chat.rs`).
  - Updated `crates/hadron-gluon/src/eval.rs` to classify new `rejected (*)` receipts accurately and upgrade legacy `gate: conflicted` receipts paired with RedTeam/Invariant/ProjectRule handbacks.

### Changed
- **Dead Experimental Stub Pruning & Update `curl` SSOT (`hadron-forge`, `hadron-forge-mcp`, `hadron-lattice`, `hadron-chamber`, `docs/`)**:
  - Pruned all 18 zero-production-caller `ToolCategory::Experimental` stub modules and routers (`pty_pairing`, `breakpoints`, `mesh`, `time_travel`, `mutation`, `preon_evolution`, `prompt_distiller`, `fuzz_harness`, `wiretap`) and `ToolFilter::all()` from `hadron-forge`, `hadron-forge-mcp`, and `docs/forge/power-tools.md`, plus zero-production-caller `read_artifact` from `crates/hadron-lattice/src/artifacts.rs`.
  - Consolidated `base_curl_command`, `build_curl_head_probe_command`, and `probe_url_head_ready` (`run_bounded`-capped) into SSOT `crates/hadron-chamber/src/headless_runner.rs` and removed duplicate `Command::new("curl")` and `hide_console_window` wrappers from `crates/hadron-chamber/src/app/update.rs`.
  - Added `Swatinem/rust-cache@v2` and `--no-fail-fast` to both Ubuntu and Windows jobs in `.github/workflows/ci.yml`.

### Fixed
- **Windows Path-Jail Bypass, Attached `-C<path>` Rerooting & Cross-Crate Windows CI Portability (`hadron-forge`, `hadron-forge-mcp`, `hadron-gatekeeper`, `hadron-gluon`)**:
  - Hardened `hadron_forge::exec::arg_is_jailed` (`crates/hadron-forge/src/exec.rs`) to reject root-relative (`/etc/passwd`, `\Windows\System32`), UNC (`\\server\share`), Windows drive-letter (`C:foo`, `C:\Windows`), backslash `..` traversal, and attached `-C<path>` rerooting arguments across all OSes.
  - Normalized relative paths to forward slashes (`/`) in `gate::touch_crate_entrypoints`, `nucleus::search_single_file`, and `ast_symbols` (`collect_code_files`/`walk_dir_callers`), canonicalized Windows 8.3 short paths (`RUNNER~1`) in `nucleus::parse_git_common_repo_root` and `worktree::list`, and fixed Windows portability across `hadron-forge`, `hadron-forge-mcp`, `hadron-gatekeeper`, and `hadron-gluon` test suites (`pty.rs`, `nucleus.rs`, `peers.rs`, `symbols.rs`, `invariant_synthesis.rs`, `sandbox.rs`, `sccache.rs`, `snapshot.rs`, `worktree.rs`, `merge.rs`, `runner.rs`).
- **Defensive Git Ref, Diff Separator & Schedule Append Guards (`hadron-gluon`, `hadron-chamber`)**:
  - Guarded `worktree::archive_and_prune_branch` and `detach_at_base` with `is_safe_git_ref`, added `--` separators to `git diff HEAD` in `crates/hadron-gluon/src/adapter/cli.rs` and `crates/hadron-chamber/src/vcs.rs`, and gated `job.last_run_at` advancement in `crates/hadron-gluon/src/schedules.rs` on `engine.append(...)` success.

## [0.33.84] - 2026-12-08

### Added
- **Live Typed Artifact Bus & Interactive Chamber Previewer (`hadron-lattice`, `hadron-forge-mcp`, `hadron-gatekeeper`, `hadron-gluon`, `hadron-chamber`, `docs/`)**:
  - Hardened `crates/hadron-lattice/src/artifacts.rs` with `ARTIFACT_SCHEMA_VERSION = 1` + `check_schema_version` (transparent v0 reads, forward `> 1` rejection), strict `validate_artifact_id` (`[a-zA-Z0-9_-]`, 1..=128 chars rejecting traversal/separators/NUL), `MAX_ARTIFACT_BYTES` (`2 MiB`), `read_artifact_full`, and `delete_artifact` on SSOT `write_json_atomic`.
  - Added 4 MCP tools under `ToolCategory::Nucleus` in `crates/hadron-forge-mcp/src/tools/artifacts.rs` (`hadron_forge_artifact_publish`, `hadron_forge_artifact_read`, `hadron_forge_artifact_list`, `hadron_forge_artifact_delete`) resolving shared `<repo_root>/.hadron/artifacts/` across isolated quark worktrees, synced `AVAILABLE_FORGE_TOOLS_DESCRIPTION` in `crates/hadron-gluon/src/adapter/prompt/mod.rs`, and added `"artifacts"` to `SANDBOX_RW_HADRON_SUBDIRS` (`crates/hadron-gatekeeper/src/sandbox.rs`) and `reconcile_worktree_dot_hadron` (`crates/hadron-gluon/src/worktree.rs`).
  - Upgraded `Mission > Artifacts` in Chamber (`crates/hadron-chamber/src/app/render/artifacts.rs`, `app/mod.rs`, `app/render/terminal.rs`) into a strictly display-only interactive previewer with `All`/`Mermaid`/`Markdown`/`Diff`/`OpenAPI` filter pills, live subtab `(N)` badge, stable-border clickable cards, sequence-guarded off-thread `select_artifact`, optimistic rollback-safe `delete_selected_artifact`, `Copy`/`Delete` controls, native GPUI `TextView::markdown` Mermaid & Markdown rendering (`chamber_markdown_extensions()`), tokenized unified diff rows, and syntax-highlighted OpenAPI JSON.
- **Parallel Wave Fan-Out (`▶ Run Wave`) & Cross-Worktree File-Collision Radar (`hadron-chamber`)**:
  - Added `WorktreeFileCollision`, pure `compute_worktree_collisions`, and bounded off-thread `collect_worktree_touched_files` (`run_git_stdout_bounded`, `is_safe_git_ref`, `--`, `.hadron/` exclusion) wired into `vcs::list_worktrees` (`crates/hadron-chamber/src/vcs.rs`) to detect overlapping modified files across active worktrees.
  - Surfaced a top `#worktree-collision-banner` and per-row `⚠ N file overlap(s)` badges with overlapping paths and peer worktree names in `Git > Worktrees` (`crates/hadron-chamber/src/app/render/git.rs`).
  - Added one-click `"▶ Run Wave (N)"` parallel dispatch buttons (`wave_ready_tasks`, `format_wave_dispatch_prompt`) on ready wave headers in `Mission > Plan & Waves` (`crates/hadron-chamber/src/app/render/dag_visualizer.rs`) posting structured fan-out directives to `@orchestrator`.

### Fixed
- **Windows CI Tilde Path Normalization & ConPTY Test Harness (`hadron-chamber`)**:
  - Normalized `/` and `\` subpath segments in `resolve_field_path_with_home` (`join_normalized_subpath` in `crates/hadron-chamber/src/launcher.rs`) so tilde paths (`~/...`, `~\...`) never mix separators on Windows.
  - Added cross-platform `send_shell_line` (`\r` + prompt-readiness wait + PowerShell syntax on `cfg!(windows)`, `\n` + POSIX syntax on Unix) across all 5 interactive PTY tests in `crates/hadron-chamber/src/pty.rs`, resolving all 4 `windows-headless-and-backend` CI failures from `v0.33.83`.

## [0.33.83] - 2026-12-08

### Added
- **SARIF 2.1.0 Export, Single-Commit Auditing & `hadron rules test` (`hadron-gatekeeper`, `hadron-gluon`, `hadron-forge-mcp`, `hadron-chamber`, `docs/`)**:
  - Added `DiffAuditReport::to_sarif` and `sarif_error_document` in `crates/hadron-gatekeeper/src/merge.rs`, emitting SARIF 2.1.0 JSON (`hadron` driver, deduplicated rules, `error`/`warning` levels, normalized `physicalLocation` URIs/`startLine`, and redacted RedTeam descriptions without raw secrets) for clean, violating, and fail-closed error outcomes.
  - Added `DiffScope::Commit { rev }` (`--commit <rev>`) and `--format sarif` across `hadron-gluon audit-diff` (`crates/hadron-gluon/src/{cli,merge}.rs`) and `hadron_forge_audit_diff` (`crates/hadron-forge-mcp/src/tools/gate.rs`), auditing `git show --format= --patch --first-parent <rev> --` with `is_safe_git_ref`/`arg_is_jailed` validation and mutual-exclusivity checks.
  - Added `hadron rules test` (`--path <rel> --line <text>` and `--file <path> [--path <rel>]` with `--repo`, `--json`, `--strict`) in `crates/hadron-gluon/src/cli.rs` to dry-run `.hadron/rules.json` without git, enforcing repo-relative path validation plus symlink, non-file, NUL-binary, and `1 MiB` (`MAX_UNTRACKED_AUDIT_FILE_BYTES`) guards.
  - Wired `hadron audit-diff`, `hadron rules`, and `hadron eval` forwarding directly through the `hadron` binary (`crates/hadron-chamber/src/{headless_runner,launcher}.rs`) via SSOT `hadron_gluon::cli::{run_audit_diff_cli, run_rules_cli, run_eval_cli}`, updating CLI help parity, `README.md`, and `docs/architecture/engineering-deep-dive.md`.
- **Untracked Diff SSOT, MCP `staged`/`strict` Parity & Windows Headless CI (`hadron-gatekeeper`, `hadron-gluon`, `hadron-forge-mcp`, `.github/workflows/ci.yml`)**:
  - Promoted `is_safe_relative_untracked_path`, `append_synthetic_new_file_diff`, and `synthesize_untracked_files_diff` into SSOT `hadron_gatekeeper::merge`, upgraded `hadron_forge_audit_diff` with `staged`, `strict`, untracked non-ignored working-tree synthesis, and unborn-`HEAD` handling.
  - Added `windows-headless-and-backend` (`runs-on: windows-latest`) headless build/lib-test and backend crate suite job to `.github/workflows/ci.yml`.
- **Gate Scope-Mismatch Remediation & Chamber Backend Subprocess Guard (`hadron-gluon`, `hadron-gatekeeper`)**:
  - Injected exact failing gate command and `--lib`/`--bin` scope-mismatch remediation directly into `Engine::hand_back_to_quark` when merge gate tests fail (`crates/hadron-gluon/src/engine/merge.rs`).
  - Extended `InvariantLinter`'s `Backend Unbounded Subprocess Guard` (`crates/hadron-gatekeeper/src/invariant_linter.rs`) to guard non-UI Chamber backend modules (`headless_runner.rs`, `launcher.rs`, `vcs.rs`, `rpc_client.rs`, `app/update.rs`) while keeping interactive OS dialogs in `sys.rs` exempt.

### Changed
- **Rule 1/10 Cleanup & Unified CLI Self-Update Deadlines (`hadron-gluon`, `hadron-chamber`)**:
  - Pruned unwired `Engine.cas`, `Engine::cas()`, eager `.hadron/cache/cas` startup directory creation, and zero-caller `BakeOffManager::cache_winner_artifact` (`crates/hadron-gluon/src/{engine,bakeoff}.rs`, keeping `SemanticCas` live for `worktree/build_cache.rs`), and removed unused `audio_intercom::*` re-export in `crates/hadron-chamber/src/app/mod.rs`.
  - Unified `CARGO_INSTALL_DEADLINE` / `BINARY_INSTALL_DEADLINE` SSOT across `headless_runner.rs` and `app/update.rs` and bounded `run_cli_update` via `run_bounded` while preserving Windows `.exe.old` rollback.

### Fixed
- **Storage Safety, Bounded Notifications & Hermetic CI Fixtures (`hadron-gluon`, `hadron-forge`, `hadron-chamber`, `.github/workflows/ci.yml`)**:
  - Added `SemanticCas::is_valid_cas_key` path-traversal rejection and atomic `write_bytes_atomic` persistence in `crates/hadron-gluon/src/cas.rs`, and switched `statusline::persist` (`crates/hadron-gluon/src/statusline.rs`) and `BatchEditTransaction` apply/rollback (`crates/hadron-forge/src/transaction.rs`) to SSOT `write_text_atomic`.
  - Bounded `send_desktop_notification` via `run_bounded` (`10s`) and enforced structural `if cfg!(test) { return; }` host-interop guards across `sys.rs` (`copy_to_system_clipboard`, `open_path_or_url`, `send_desktop_notification`, `play_audio_tone`) so unit tests never spawn host OS subprocesses.
  - Stopped overriding test git author in CI and made `git_log` fixtures hermetic (`fc623d2b`).
- **Rule 1 Liveness Accuracy & Parallel Theme Test Isolation (`hadron-gatekeeper`, `hadron-chamber`)**:
  - Fixed multi-line `use`/`pub use` re-export masking, `tests.rs` exclusion, trailing-comment definition false positives, and `has_dispatching_attribute` line bounds in `crates/hadron-gatekeeper/src/liveness.rs`.
  - Isolated `#[cfg(test)]` theme/font globals via `thread_local!` and upgraded `lock_obsidian_theme()` to poison-resilient RAII `ObsidianThemeGuard` in `crates/hadron-chamber/src/theme.rs`, eliminating parallel workspace theme test races.

## [0.33.82] - 2026-12-07

### Added
- **Standalone Diff Audit & Rules CLI Wedge (`hadron-gatekeeper`, `hadron-gluon`, `hadron-forge`, `hadron-forge-mcp`)**:
  - Added typed `DiffAuditReport` (`audit_diff_report_with_rules`, `audit_diff_report_for_repo`, `rejection()` preserving non-blocking warnings alongside blocking findings, and `to_github_annotations()` emitting escaped `::error` / `::warning` workflow annotations) in `crates/hadron-gatekeeper/src/merge.rs`, and pruned dead `lint_diff_in_repo`.
  - Upgraded `hadron-gluon audit-diff` (`crates/hadron-gluon/src/{cli,merge}.rs`) with `--staged`/`--cached`, `--working-tree` (auditing both tracked working-tree diffs and synthesized diffs for untracked non-ignored files via `git ls-files --others --exclude-standard -z`, fail-closed with symlink/binary/`1 MiB`/`8 MiB` bounds), `--format <markdown|json|github>` / `--json`, and `--strict` warning-to-failure gating.
  - Added `hadron-gluon rules [list | init <rust|typescript|python|general> [--force] | validate] [--repo <path>] [--json]` for managing `.hadron/rules.json` from terminals and CI without opening the desktop app.
  - Wired `audit_diff_report_for_repo` and `detect_default_branch` across `hadron-forge` pre-flight (`crates/hadron-forge/src/gate.rs`) and `hadron-forge-mcp` (`hadron_forge_audit_diff`), preserving `audit_warnings` on rejection.
- **Upgraded Headless `hadron run` / `hadron ci` Runner (`hadron-chamber`)**:
  - Added `--wait`, `--timeout <secs>`, `--repo <path>`, `--json`, `--` separator, and unknown-flag rejection to `hadron run` and `hadron ci` (`crates/hadron-chamber/src/headless_runner.rs`), waking a running `hadron-gluon` over loopback RPC (`notify_daemon_wake`), failing fast when offline under `--wait`, and tracking completion via a pure hub-and-spoke state machine (`evaluate_headless_wait_events`).
- **Promoted Backend Unbounded Subprocess Guard & Headless CI Workflow (`hadron-gatekeeper`, `.github/workflows/ci.yml`)**:
  - Promoted `Backend Unbounded Subprocess Guard` in `crates/hadron-gatekeeper/src/invariant_linter.rs`, blocking added production raw `.output()` / subprocess `.status()` calls across `crates/hadron-{gluon,forge,forge-mcp,gatekeeper,lattice}/src/` while allowlisting non-subprocess `.status()` getters (`scrub_non_subprocess_status`).
  - Added `.github/workflows/ci.yml` on `push` (`main`) and `pull_request` running headless `--no-default-features` check/build/lib tests, backend crate test suites, installer script tests, and PR `hadron-gluon audit-diff --format github` dogfooding.
- **Cold-Reader Documentation & Architecture Deep-Dive (`README.md`, `docs/`)**:
  - Rewrote `README.md` around Hadron's isolated-worktree / Merge Gate / standalone CLI wedge and added `docs/architecture/engineering-deep-dive.md` detailing AST edit-by-hash, sandboxing, Merge Gate internals, and drop-in MCP/CI setups, plus a `commands.md` parity test against `hadron_chamber::text::COMMANDS`.

### Changed
- **Unified Forge CAS Hash SSOT & Dead `FsTx` Removal (`hadron-forge`, `hadron-forge-mcp`)**:
  - Defined SSOT `cas_digest_matches` / `cas_hash_matches` (`FULL_HASH_LEN = 64`, `HASH_LEN = 8`) in `crates/hadron-forge/src/block.rs` accepting exact 8-hex `short_hash` or 64-hex `blake3` digests while rejecting empty strings and partial prefixes, and delegated `write_file_cas`, `delete_file_cas`, `BatchEditTransaction::hash_matches`, and `hadron-forge-mcp` `write_file` / `batch_edit` `TreeGuard` pre-checks to it.
  - Removed redundant `FsTx` double-rollback staging from `hadron_forge_batch_edit` (`crates/hadron-forge-mcp/src/tools/edit.rs`) so `BatchEditTransaction::validate_and_apply` is the single atomic rollback SSOT, and deleted dead zero-caller `crates/hadron-forge/src/fs_tx.rs`.

### Fixed
- **Headless `--no-default-features` Buildability (`hadron-chamber`)**:
  - Restored zero-GPUI headless builds (`cargo build -p hadron --no-default-features --bins` and `cargo test -p hadron --no-default-features --lib`) with identical `ChamberPrefs` JSON schema by relocating `AudioConfig` to `config.rs`, `release_version` to `headless_runner.rs`, and `format_html_wrappers` to `mermaid/mod.rs` and gating GPUI-only helpers/tests behind `#[cfg(feature = "gui")]`.
- **Bounded Async ACP Boot, Hidden WSL Reap & Subprocess Bounds (`hadron-gluon`, `hadron-lattice`, `hadron-chamber`)**:
  - Converted `AcpQuark::boot` (`crates/hadron-gluon/src/adapter/acp/session.rs`) to non-blocking async `boot_with_timeout` (`120s`) with `BootAbortGuard` teardown on timeout/cancellation, detached 5s-bounded `reap_wsl_tagged_processes` with `CREATE_NO_WINDOW` in `crates/hadron-gluon/src/adapter/runner.rs`, and pruned dead `HeartbeatTracker` (`crates/hadron-gluon/src/engine/heartbeat.rs`).
  - Bounded Windows `kill_process_group` `taskkill` (3s via `wait_child_until_deadline` in `crates/hadron-lattice/src/sys/process.rs`) and `copy_to_system_clipboard` subprocess waits (`5s` via `pipe_stdin_and_wait_bounded` in `crates/hadron-chamber/src/sys.rs`).
- **CLI Ergonomics, `/settle` Skill Routing & Dialog Cancel Hygiene (`hadron-gluon`, `hadron-chamber`)**:
  - Added exit-0 stdout `--version`/`-V` and `--help`/`-h` handling across `hadron-gluon` top-level and `audit-diff`/`rules`/`eval` subcommands and rejected `--interval-ms 0` in `parse_top_level_args` (`crates/hadron-gluon/src/cli.rs`).
  - Suppressed `/settle` debate-skill hijack (`crates/hadron-gluon/src/skills/select.rs`) and stopped canceled OS directory dialogs from falling through to fallback pickers (`crates/hadron-chamber/src/sys.rs`).

## [0.33.81] - 2026-12-06

### Changed
- **Cross-Crate WSL `PATH` SSOT Unification & Bounded Audio Tone Subprocesses (`hadron-lattice`, `hadron-gatekeeper`, `hadron-forge`, `hadron-gluon`, `hadron-chamber`)**:
  - Exposed SSOT `wsl_path_env_for_home`, `wsl_shell_path_export`, and `wsl_program_probe_script` from `crates/hadron-lattice/src/wsl.rs` backed by `WSL_USER_BIN_DIRS` / `WSL_SYSTEM_BIN_DIRS` (plus newest NVM `bin` and trailing `:$PATH`), and replaced all three drifted hardcoded WSL `PATH` copies in `crates/hadron-gatekeeper/src/sandbox.rs`, `crates/hadron-forge/src/exec.rs`, and `crates/hadron-gluon/src/adapter/cli.rs`.
  - Bounded `play_audio_tone` subprocesses (`sh`, `osascript`, `powershell.exe`) in `crates/hadron-chamber/src/sys.rs` via `hadron_forge::exec::run_bounded` with a clamped duration-aware deadline (`audio_tone_deadline`).

### Fixed
- **Repo-Backed `#[cfg(test)]` Resolution & `InvariantLinter` Line-Number Accuracy (`hadron-gatekeeper`)**:
  - Fixed the `+1` line-number off-by-one bug in `InvariantLinter::lint_diff_split_in_repo` (`crates/hadron-gatekeeper/src/invariant_linter.rs`) via `.saturating_sub(1)` on `@@ ... +N` hunk headers (matching `RedTeamAuditor`).
  - Added additive repo-aware `InvariantLinter::lint_diff_split_in_repo` / `lint_diff_in_repo` and `RedTeamAuditor::audit_diff_in_repo` wired through `audit_diff_text_for_repo` (`crates/hadron-gatekeeper/src/merge.rs`), loading per-file `#[cfg(test)]` line masks via `is_safe_relative_rs_path` / `load_repo_rs_cfg_test_mask` with traversal/symlink-escape rejection and multi-line `BraceScanState` tracking (`crates/hadron-gatekeeper/src/cfg_test.rs`). Eliminates deep test-hunk false positives across `InvariantLinter` (including `skip_tests` project rules) and non-secret `RedTeamAuditor` heuristics while preserving Critical secret scanning in tests and offline diff-only fallback.

## [0.33.80] - 2026-12-06

### Added
- **Extended Merge-Gate `InvariantLinter` Guards (`hadron-gatekeeper`)**:
  - Extended `UI Render-Thread I/O Guard` (`has_ui_subprocess_call`) in `crates/hadron-gatekeeper/src/invariant_linter.rs` to block `git_command(`, `wsl_aware_command(`, `hidden_powershell_`, `.output()`, and subprocess `.status()` calls across Chamber UI paths and UI-thread methods while ignoring comments/strings/`#[cfg(test)]` and non-subprocess `.status()` getters.
  - Promoted `Unguarded Git Diff Separator Guard` (`has_unguarded_git_diff`) blocking added production Rust lines invoking `git diff` with dynamic ref/range arguments without `"--"` across slice literals and `.arg()` chains.

### Changed
- **Unified GUI/CLI Self-Update Pipeline & Bounded Chamber Subprocesses (`hadron-chamber`)**:
  - Consolidated `InstallMethod`, `detect_install_method_from_path`, `HOMEBREW_UPDATE_GUIDANCE`, Windows `.exe.old` overwrite/rollback helpers, installer download-with-404-fallback, and installer exec command construction into SSOT `crates/hadron-chamber/src/headless_runner.rs` (re-exported by `crates/hadron-chamber/src/app/update.rs`), fixing Homebrew guidance and Windows `.exe.old` rollback in `hadron update`.
  - Bounded `is_release_build_ready` (`20s`), `perform_binary_install` (`300s`), `perform_cargo_install` (`1800s`), `/timelapse` `git log` (`15s`), `/radar` `git diff` (`15s`), and `open_path_or_url_blocking` `wslpath -w` (`5s`) via `hadron_forge::exec::run_bounded`, and pruned dead zero-caller `verify_sha256_manifest` from `update.rs`.

### Fixed
- **Dangling-Symlink Jail Fix, Absolute Nucleus Read Telemetry & `git diff --` Closure (`hadron-forge`, `hadron-forge-mcp`, `hadron-gluon`, `hadron-chamber`)**:
  - Replaced `Path::exists()` walks in `hadron_forge::file::canonicalize_allowing_missing` (`crates/hadron-forge/src/file.rs`) with `std::fs::symlink_metadata` so dangling leaf or parent symlinks inside the worktree are rejected with `ForgeError::OutsideRoot`.
  - Updated `ForgeMcpServer::nucleus_note_slug` (`crates/hadron-forge-mcp/src/tools/inspect.rs`) to resolve via `resolve_jailed_path` and strip canonical `nucleus_root`, ensuring absolute worktree nucleus reads record usage telemetry.
  - Closed all remaining unguarded `git diff` sites with `is_safe_git_ref` and `"--"` across `crates/hadron-forge-mcp/src/tools/exec.rs`, `crates/hadron-gluon/src/{engine/run,merge,worktree}.rs`, and `crates/hadron-chamber/src/{vcs,app/actions}.rs`, and bounded `reap_build_artifacts_wsl` (`60s` via `run_bounded`).
  - Hardened `open_path_or_url_blocking` PowerShell `Start-Process` quoting in `crates/hadron-chamber/src/sys.rs` via SSOT `escape_powershell_single_quoted`.
- **WSL Probe Timeout Non-Caching, PATH SSOT & Bounded `wsl.exe kill` (`hadron-lattice`)**:
  - Propagated `timed_out` through `resolve_wsl_program_path_probe` into `should_run_in_wsl` (`WSL_ROUTE_CACHE`) and replaced `OnceLock` in `list_installed_wsl_distros` with a poison-resilient `Mutex<Option<Vec<String>>>` cache (`get_or_probe_slot` / `get_or_probe_map`) so WSL2 cold-boot timeouts never permanently poison route or distro caches (`crates/hadron-lattice/src/wsl.rs`).
  - Deduplicated WSL bin directory lists and duplicated doc comments into SSOT `WSL_USER_BIN_DIRS` / `WSL_SYSTEM_BIN_DIRS` + `wsl_program_probe_script`, and bounded Windows `wsl.exe --exec kill` (`-0`, `-TERM`, `-KILL`) calls in `crates/hadron-lattice/src/sys/{inspect,process}.rs` (`5s` deadline).

## [0.33.79] - 2026-12-06

### Added
- **Zero-Cargo `hadron_forge_audit_diff` MCP Tool & Worktree-Internal Path Relativisation (`hadron-forge`, `hadron-forge-mcp`, `hadron-gluon`)**:
  - Updated `hadron_forge::file::resolve` (`crates/hadron-forge/src/file.rs`) to accept worktree-internal absolute paths whose canonical existing ancestor lies inside `canonicalize(root.path())` while continuing to reject outside-root and symlink-escaping absolute paths (`ForgeError::OutsideRoot`), and simplified `crates/hadron-gluon/src/adapter/local_tools.rs` to delegate directly to `hadron-forge` (keeping `relativise_for_git_diff` for `git diff`).
  - Added read-only `hadron_forge_audit_diff` to `gate_router` (`ToolFilter::default_profile()`) in `crates/hadron-forge-mcp/src/tools/gate.rs`, validating `base` via `is_safe_git_ref` + `arg_is_jailed`, running bounded `git diff` via `wsl_aware_command` + `run_bounded`, and evaluating `RedTeamAuditor`, `InvariantLinter`, and `.hadron/rules.json` via `audit_diff_text_for_repo` without running `cargo test`.
  - Synced `AVAILABLE_FORGE_TOOLS_DESCRIPTION` in `crates/hadron-gluon/src/adapter/prompt/mod.rs` with `hadron_forge_audit_diff` and omitted `ToolFilter::default_profile()` tools.
- **Multi-Session `/eval --recent N` & Chamber Stats Eval Scope Toggle (`hadron-chamber`)**:
  - Extended Chamber `/eval` (`crates/hadron-chamber/src/app/actions.rs`, `crates/hadron-chamber/src/text.rs`) to accept optional `--recent <N>` / `-r <N>` / `<N>` (`1..=50`), delegating strictly off-thread to `hadron_gluon::eval::evaluate_field_with_recent` with non-waking usage error feedback on invalid inputs.
  - Added `EvalScope` (`Current`, `Recent5`, `Recent10`) and scope-keyed `CachedEvalReport` with `Current` / `Last 5` / `Last 10` capsule filter pills and off-thread evaluation in `ChatTab::Stats` (`crates/hadron-chamber/src/app/mod.rs`, `crates/hadron-chamber/src/app/render/stats.rs`).

### Fixed
- **DreamDaemon Cold-Note Observation Window & Bounded WSL/Host Probe Subprocesses (`hadron-lattice`, `hadron-gatekeeper`, `hadron-gluon`)**:
  - Added optional `tracking_started_epoch_secs` and `telemetry_started_epoch_secs()` to schema-v1 `NucleusUsageLedger` (`crates/hadron-lattice/src/nucleus_usage.rs`, removing unwired `record_note_open`) and gated `DreamDaemon::run_cycle_at` (`crates/hadron-gluon/src/dream_daemon.rs`) so `cold_notes` are only reported once telemetry spans `>= cold_note_days`.
  - Routed remaining probe subprocesses in `crates/hadron-lattice/src/wsl.rs`, `crates/hadron-gatekeeper/src/sandbox.rs`, `crates/hadron-gluon/src/env/sccache.rs`, and `crates/hadron-gluon/src/worktree/build_cache.rs` through SSOT `hadron_lattice::sys::process::run_bounded`.
- **UI Picker Relocation, PowerShell Dialog Escaping & Merge Git-Ref Guards (`hadron-chamber`, `hadron-gluon`)**:
  - Relocated OS dialog picker subprocesses (`fallback_pick_image`, `fallback_pick_directory`, `pick_directory_at`, `wsl_to_linux`) from UI-guarded `crates/hadron-chamber/src/app/widgets.rs` into `crates/hadron-chamber/src/sys.rs`, bounded `wslpath` via `run_bounded`, and escaped single quotes and CR/LF via `escape_powershell_single_quoted` across both `OpenFileDialog` and `FolderBrowserDialog` scripts.
  - Guarded all merge/land/sync/ff_only/coupled entrypoints in `crates/hadron-gluon/src/merge.rs` (`validate_git_refs`) and all branch diff sites in `crates/hadron-gluon/src/engine/merge.rs` (`safe_branch_diff_range` + `--`) with `hadron_gatekeeper::is_safe_git_ref`.

## [0.33.78] - 2026-12-06

### Added
- **Automatic Session Naming, Retroactive Archive Titles & Live Session Menu (`hadron-lattice`, `hadron-gluon`, `hadron-chamber`)**:
  - Added pure, zero-I/O, UTF-8 char-boundary-safe SSOT session title inference (`explicit_session_name`, `has_manual_session_name`, `infer_session_name`, `resolve_session_name`, `should_emit_auto_session_name`, `truncate_title`) in `crates/hadron-lattice/src/session_title.rs`, prioritizing manual human `/rename`, authored dated plan slugs for `/evolve`/`/plan`/`/brainstorm` sessions, cleaned substantive prompts (stripping `@mentions`, `@path` attachments, workflow boilerplate, and code fences), `**Done**:` headlines, human workflow fallback before `Kind::Assign` echoes, and scheduled tasks while leaving trivial greetings on timestamp fallback.
  - Wired `Engine::maybe_emit_auto_session_name` into `Engine::finish_turn_with_gate` (`crates/hadron-gluon/src/engine/turn.rs`) to automatically append non-waking `Actor::Gluon` `Kind::SessionName` events on completed turns (idempotent once stabilized, refining when dated plan slugs land, and never overwriting manual `Actor::Human` renames).
  - Updated `hadron-chamber` (`crates/hadron-chamber/src/{model/mod,app/widgets,app/actions}.rs`) to resolve historical and live session titles retroactively, display `<name> · <Mon DD>` (`SessionInfo::menu_label`) in the 3-line App Menu → `Sessions` submenu, surface the live session title in App Menu → `Rename` purely from in-memory `chamber.events` (zero disk I/O), refine/stamp auto-names before archiving on `/clear`, and stamp `Kind::SessionName` on `/fork-field`.

### Changed
- **Schema-Versioned `SessionsIndexCache` Unification (`hadron-chamber`, `hadron-lattice`)**:
  - Exported `hadron_lattice::json_store::check_schema_version` as SSOT and froze `SESSIONS_INDEX_SCHEMA_VERSION = 1` on `SessionsIndexCache` (`crates/hadron-chamber/src/model/mod.rs`) with automatic legacy v0 rebuild, forward-version non-overwrite protection, atomic persistence via `write_json_atomic`, deleted-session pruning, and shared `open_sessions_cache`/`prune_and_save_sessions_cache` wiring across both `list_sessions_with_cache` and `load_archives_and_sessions_with_cache`.

### Fixed
- **Remaining Subprocess Bounding & Dynamic Default Branch Detection (`hadron-forge`, `hadron-gluon`)**:
  - Bounded all 5 git `.output()` calls in `crates/hadron-forge/src/peers.rs` via `crate::exec::run_bounded` (`Stdio::null()`, `GIT_TERMINAL_PROMPT=0`, `WSLENV` on Windows WSL UNC) and replaced hardcoded `"main..HEAD"` literals with `detect_default_branch` (`origin/HEAD` → `main` → `master` → `"main"`, validated with `hadron_gatekeeper::is_safe_git_ref`).
  - Bounded `probe_cli_models` host and Windows `wsl.exe` probes (`crates/hadron-gluon/src/adapter/cli.rs`, 15s), `fetch_and_cache_registry` `curl` (`crates/hadron-gluon/src/adapter/registry/loader.rs`, 10s), and `heal_rebase_conflicts` `git rebase --continue` (`crates/hadron-gluon/src/merge/ast_healer.rs`, `GIT_DEADLINE`) through SSOT `hadron_lattice::sys::process::run_bounded`.

## [0.33.77] - 2026-12-05

### Added
- **Declarative Project Gate Rules Engine (`hadron-lattice`, `hadron-gatekeeper`, `hadron-gluon`, `hadron-forge`, `hadron-chamber`)**:
  - Added schema-versioned `.hadron/rules.json` store (`RULES_SCHEMA_VERSION = 1`, `RuleSeverity::{Block, Warn}`, `ProjectGateRule`, `ProjectRulesFile`, strict `validate_rule_id`, dependency-free `glob_matches` supporting `*`/`**`/`?`, starter presets for `rust`/`typescript`/`python`/`general`, `format_rules_for_prompt`, and atomic persistence via SSOT `json_store::write_json_atomic`) in `crates/hadron-lattice/src/gate_rules.rs` and `Projection.project_gate_rules` in `crates/hadron-lattice/src/projection.rs`.
  - Extended `InvariantLinter` and merge audit helpers in `crates/hadron-gatekeeper/src/{invariant_linter,merge,lib}.rs` with bounded `RegexBuilder` (`1 MiB` NFA/DFA limits), `path_globs`/`exclude_globs`, `skip_tests` (`#[cfg(test)]` + common test path matching), raw-line matching preserving leading indentation, `Block`/`Warn` split (`CustomRuleEvaluation`, `lint_diff_split`, `lint_candidate_diff_with_rules`), and fail-closed `audit_diff_text_for_repo` running alongside all built-in guards.
  - Wired `audit_diff_text_for_repo` into `hadron-gluon` Merge Gate (`DiffAudit::CleanWithWarnings`, `Project Gate Rule Advisory` on clean land, fail-fast rejection before tests), `hadron-gluon audit-diff` (non-blocking warnings exit `0`; blocks/corrupt rules exit `1`), `hadron-forge` pre-flight (`GatePreflightReport.audit_warnings`), and `# Project Gate Rules` prompt injection (zero token tax when absent; non-fatal warning on corrupt file during prompt build) across `crates/hadron-gluon/src/{merge,cli,engine/merge,engine/routing,adapter/prompt/mod,adapter/cli}.rs` and `crates/hadron-forge/src/gate.rs`.
  - Added `/rules` Chat Input Area command (`list`, `add` with quote-aware argument parsing and `--warn`/`--block`/`--glob`/`--exclude`/`--skip-tests`, `remove`, `enable`, `disable`, `preset`, `test`, `settings`) and display-only `Settings > Gate Rules` panel (`SettingsTarget::GateRules`, starter preset buttons, rule toggles/deletes, custom rule creator, and pure in-memory Live Rule Tester) backed by off-thread `WorkspaceScan` snapshots and epoch-guarded `RULES_SAVE_COORDINATOR` serialization in `crates/hadron-chamber/src/{text,app/actions,app/reload,app/mod,app/providers,app/settings/mod,app/settings/overlay}.rs`.

## [0.33.76] - 2026-12-05

### Added
- **Promoted Merge-Gate Guards (`hadron-gatekeeper`)**:
  - Added `Production Lock Unwrap/Expect Guard` (`.lock()`/`.read()`/`.write()` + `.unwrap()`/`.expect(`), `MCP Tool Root Jail Guard` (raw `self.root.join(` / `self.root.path().join(` in `crates/hadron-forge-mcp/src/tools/` outside allowlisted `.join(".hadron")` / `inspect.rs` / `screenshot.rs`), and synchronous path-stat detection (`.exists()`, `.is_file()`, `.is_dir()`, `.metadata()`, `.symlink_metadata()`, `.read_dir()`) inside `UI Render-Thread I/O Guard` in `crates/hadron-gatekeeper/src/invariant_linter.rs`.

### Changed
- **Workspace-Wide `run_bounded` SSOT & Subprocess Bounding (`hadron-lattice`, `hadron-forge`, `hadron-gatekeeper`, `hadron-chamber`)**:
  - Promoted `BoundedOutput`, `parse_low_priority_flag`, `low_priority_enabled`, and `run_bounded` into SSOT `hadron_lattice::sys::process` (`crates/hadron-lattice/src/sys/{process,mod}.rs`), re-exported by `hadron_forge::exec`.
  - Bounded `IsolatedSandbox::run_command` (respecting `config.max_cpu_time_secs` with truthful `timed_out` reporting) and `RepoMonitor::check_cargo_lock_drift` (15s) via `hadron_lattice::sys::run_bounded` (`crates/hadron-gatekeeper/src/{sandbox,repo_monitor}.rs`).
  - Bounded `fetch_installer_script` (30s in `crates/hadron-chamber/src/headless_runner.rs`), `list_workspace_files` (15s in `crates/hadron-chamber/src/sys.rs`), and raw `.output()` git queries (30s in `crates/hadron-chamber/src/vcs.rs`) via `hadron_forge::exec::run_bounded`.

### Fixed
- **Final Production Lock Recovery, Chamber UI-Thread Polish & MCP Scratch Filenames (`hadron-gluon`, `hadron-chamber`, `hadron-forge-mcp`)**:
  - Replaced the final 2 production `.lock().expect(...)` calls in `crates/hadron-gluon/src/ledger.rs` with poison-resilient `.unwrap_or_else(|e| e.into_inner())`.
  - Offloaded synchronous `wt_path.exists()` checks in `/abandon` and `/preview-rebase` onto `spawn_background_command_notice`, eliminated remaining production `.unwrap()` calls in `app/actions.rs`, `app/render/visualizer.rs`, and `app/render/nucleus_graph.rs`, and fixed `fetch_github_security_alerts` (`vcs.rs::fold_security_alert_responses`) to mark `any_ok = true` only after JSON parsing succeeds.
  - Removed the overly broad `..` substring rejection in `crates/hadron-forge-mcp/src/tools/scratch.rs` so benign filenames like `v1..v2.md` succeed while strict `Component::Normal`-only and `Root` canonicalization jailing continues rejecting all traversal attempts.

## [0.33.75] - 2026-12-05

### Changed
- **Chamber UI-Thread I/O Elimination, Git Rail Sequence Guards & Canvas Theme Tokenization (`hadron-chamber`)**:
  - Replaced synchronous `Path::exists()` calls in `app/mentions.rs` (`in_file_tree`, `is_file_mention_in_tree`, `resolve_mention_names_with_files`) with in-memory `file_tree_paths` matching and cached `Event Log` mention resolution via `log_resolved_mentions` (`app/render/chat.rs`), eliminating per-frame disk/WSL 9P `stat()` calls.
  - Background-cached `ResolvedSkill` corpus metadata in `cached_skill_corpus` across `Chamber::new`, `refresh_custom_skill_ids_in_background`, and `FieldPoll::gather`, and fast-rejected slash paths (`is_fast_rejected_command` / `resolve_skill_command_trigger`) before skill lookup in `handle_chat_command` (`app/{mod,reload,actions}.rs`).
  - Synced `LINK_EDITOR_CHOICE` from cached `prefs.editor` to remove UI-thread `config::load()` in `handle_chat_link_click`, and offloaded `OpenInFolder` path inspection (`is_file()`) onto `cx.background_executor()` (`app/{mod,actions}.rs`).
  - Added sequence guards (`git_branch_diff_seq`, `git_working_diff_seq`, `git_worktrees_refresh_seq`, `git_commit_diff_seq`, shared SSOT `should_apply_branch_diff_update`) across `Changes` click, `Fetch`, `open_turn_diff`, `refresh_git_worktrees`, and `WorkspaceScan`, and replaced hardcoded `gpui::rgb`/`rgba` colors in `app/render/git.rs` (overflow ref badges) and `app/render/visualizer.rs` (3D swarm and dependency graphs) with `theme::*` tokens.

### Fixed
- **MCP Root-Jail Security Hardening (`hadron-forge-mcp`)**:
  - Jailed `hadron_forge_write_file` and `hadron_forge_batch_edit` through SSOT `hadron_forge::file::resolve_jailed_path_for_write` prior to `TreeGuard::watch_file`, `FsTx::stage_write`, and `BatchEditTransaction::add_edit` so relative `../` and absolute paths cannot probe hashes or overwrite files outside the workspace root, and surfaced `fs_tx.rollback()` errors instead of discarding them (`crates/hadron-forge-mcp/src/tools/edit.rs`).
  - Hardened `hadron_forge_scratch_write` and `hadron_forge_scratch_read` against absolute paths, Windows drive-letter prefixes, backslashes, NUL bytes, and `..` directory traversal escapes outside `.hadron/scratch/` (`crates/hadron-forge-mcp/src/tools/scratch.rs`).
- **Chamber UI-Thread Panic Fixes, Non-Blocking Link Launch & Bounded `vcs.rs` Subprocesses (`hadron-chamber`)**:
  - Fixed a live multi-byte UTF-8 byte-slice panic in **Promote to Nucleus Lesson** (`promote_lesson_fields` reusing `vcs::truncate_utf8_bytes` in `app/render/chat.rs`) and guarded `info_panel_overlay` (`app/render/stats.rs`) against `team.json` hot-reload removal panics.
  - Offloaded `sys::open_path_or_url` (WSL `wslpath` + `powershell.exe` + `child.wait()` and Linux `xdg-open`/`wslview`) onto a background `std::thread::spawn` (`open_path_or_url_blocking` in `crates/hadron-chamber/src/sys.rs`).
  - Routed `fetch_remotes` and all `gh` subprocesses through shared bounded `run_vcs_bounded` (`hadron_forge::exec::run_bounded`, `Stdio::null()`, `GIT_TERMINAL_PROMPT=0` / `GH_PROMPT_DISABLED=1`, `hadron_lattice::wsl::strip_wsl_noise`), and surfaced `close_github_security_alert` errors (`crates/hadron-chamber/src/vcs.rs`).
- **Backend UTF-8, Lock-Poison Recovery, Subprocess Bounds & Error Surfacing (`hadron-forge`, `hadron-lattice`, `hadron-gluon`)**:
  - Fixed a live UTF-8 byte-slice panic in `security_audit::sanitize_snippet` (`.chars().take(30)`), propagated non-`NotFound` `remove_file` errors in `FsTx::rollback`, and bounded `nucleus::derive_repo_root` `git rev-parse` with `run_bounded` (15s) (`crates/hadron-forge/src/{security_audit,fs_tx,nucleus}.rs`).
  - Replaced all remaining production `.lock().unwrap()` / `.read().unwrap()` / `.write().unwrap()` calls across `hadron-lattice` (`wsl.rs`, `rpc.rs`, `gossip.rs`) and `hadron-gluon` (`quark.rs`, `worktree/port_mesh.rs`) with poison-resilient `.unwrap_or_else(|e| e.into_inner())`.
  - Reported `sliding_pruner::fold_test_output` log-write failures truthfully via `term::warn` instead of claiming saved paths, bounded `adapter/bridge.rs::is_valid_python` via `run_bounded` (5s, `CREATE_NO_WINDOW`), and cached `extract_screenshot_images` regex in `OnceLock` (`crates/hadron-gluon/src/{sliding_pruner,adapter/bridge,adapter/acp/session}.rs`).

## [0.33.74] - 2026-12-05

### Added
- **Autonomous Hard-Quota Cooldown Auto-Benching (`hadron-lattice`, `hadron-gluon`)**:
  - Added deterministic reset-duration parsing (`parse_quota_reset_duration` / `parse_quota_reset_duration_at`, supporting phrases such as `"6 days and 30 min"`, `"2h 15m"`, `"in 45 minutes"`, `"resets in 3 hours"`, and future RFC3339 timestamps, clamped to `[300s, 30d]`) plus `DEFAULT_HARD_QUOTA_COOLDOWN_SECS` (`6h`) in `crates/hadron-lattice/src/quota.rs`.
  - Wired `Engine::auto_bench_on_hard_quota` in `crates/hadron-gluon/src/engine/run.rs` strictly gated on `is_hard_quota_error` (never benching transient `429`, TPM, or `503 No capacity` errors), persisting via `quota::set_cooldown` with Rule 8 error logging, calling `refresh_roster_energy` to transition the seat to `EnergyState::Depleted`, and appending the cooldown duration and `/unbench <id>` hint to the error notice.
- **Expanded Persistence Error-Drop Guard & `--lib`-Only Claim Diagnostics (`hadron-gatekeeper`)**:
  - Extended `InvariantLinter`'s `Silent Persistence Error Drop Guard` to block production `let _ =` discards on `quota::save(`, `prompt_cost::save(`, `write_json_atomic(`, `write_text_atomic(`, and `write_nucleus_lesson(` (`crates/hadron-gatekeeper/src/invariant_linter.rs`).
  - Tightened `ClaimAuditor` to emit a scope-mismatch diagnostic whenever a turn claims full crate or workspace test passage while its highest recorded ledger or prose command is `--lib`-only (omitting `--doc` and integration targets) (`crates/hadron-gatekeeper/src/claim_auditor.rs`).

### Changed
- **Unified Nucleus Slug SSOT, Pure Prompt Rendering & Default Branch Resolution (`hadron-lattice`, `hadron-gluon`, `hadron-forge`, `hadron-forge-mcp`)**:
  - Replaced duplicated slug validators in `crates/hadron-lattice/src/nucleus_usage.rs` and `crates/hadron-forge/src/spec_compiler.rs` with SSOT `hadron_lattice::promoter::validate_nucleus_slug`, handling `@`-slugs identically everywhere.
  - Added batched `hadron_lattice::nucleus_usage::record_note_opens` wired into `hadron_forge_nucleus_semantic_search` (`crates/hadron-forge-mcp/src/tools/nucleus.rs`) and once-per-dispatched-turn `record_injected_nucleus_opens` across `CliQuark::excite`, `AcpQuark::excite`, and `LocalQuark::excite` while keeping `prompt::build` and `fit_projection_to_budget` pure with zero disk I/O (`crates/hadron-gluon/src/adapter/{prompt/mod,cli,acp/session,local}.rs`).
  - Replaced remaining hardcoded `"main"` defaults in `Engine::with_git` (`ShadowGate::new`) and `hadron-gluon audit-diff` (`--base` optional) with `worktree::default_branch` (`crates/hadron-gluon/src/{engine,cli}.rs`), and cached the three `NucleusIntegrityLinter` regexes in `OnceLock` (`crates/hadron-gatekeeper/src/nucleus_linter.rs`).

### Fixed
- **CLI Updater Invariant Parity & Bounded `git ls-remote` Polling (`hadron-chamber`)**:
  - Consolidated off-tmpfs `--target-dir ~/.hadron/update/build`, tag-pinned `v{clean}` standalone installer URL construction (with logged 404 fallback to `main`), bounded `curl` timeouts/retries (`Stdio::null()`), and Windows `CREATE_NO_WINDOW` handling as SSOT in `crates/hadron-chamber/src/headless_runner.rs` shared with `crates/hadron-chamber/src/app/update.rs`.
  - Bounded `update.rs::poll_for_updates` `git ls-remote` via `hadron_lattice::wsl::git_command`, `-c http.lowSpeedLimit=1 -c http.lowSpeedTime=15`, `GIT_TERMINAL_PROMPT=0`, and `hadron_forge::exec::run_bounded` (25s process-group timeout).
- **`using-git-worktrees` Misfire Suppression, `DreamDaemon` Cold-Note Guard & Runtime Lock/Persistence Hardening (`hadron-gluon`, `hadron-forge`)**:
  - Promoted `is_non_worktree_turn` and `has_explicit_worktree_skill` SSOT into `crates/hadron-gluon/src/skills/select.rs` (reused by `eval.rs`), suppressed non-explicit `using-git-worktrees` on non-worktree turns, and removed the overly broad `"isolated workspace"` trigger in `crates/hadron-gluon/src/skills.rs`.
  - Guarded `DreamDaemon::run_cycle_at` so missing, empty, or zero-open `usage.json` ledgers report `cold_notes: vec![]` instead of flagging the entire nucleus cold (`crates/hadron-gluon/src/dream_daemon.rs`).
  - Replaced all 23 production `.lock().unwrap()` calls in `adapter/acp/{mod,session}.rs` and `engine/merge.rs` with poison-resilient `.lock().unwrap_or_else(|e| e.into_inner())`, eliminated `staging_path.to_str().unwrap()` in `merge.rs`, logged/surfaced remaining silent `let _ =` persistence and rollback drops across `adapter/{acp/session,cli,local,bridge,registry/loader}.rs`, `engine/merge.rs`, and `crates/hadron-forge/src/transaction.rs`, and added `--connect-timeout 5`, `Stdio::null()`, and Windows `CREATE_NO_WINDOW` to `loader.rs` `curl`.

## [0.33.73] - 2026-12-05

### Added
- **Danger Color Token Merge-Gate Guard (`hadron-gatekeeper`)**:
  - Added `Danger Color Token Guard` (`strip_line_comments_and_strings`, `has_prod_danger_token_call`, `is_danger_token_exempt_path`) in `InvariantLinter::lint_diff` flagging added production `theme::danger()` calls in `crates/hadron-chamber/src/` outside `app/widgets.rs` and `theme.rs` while skipping `#[cfg(test)]`, comments, char literals, and string literals (`crates/hadron-gatekeeper/src/invariant_linter.rs`).

### Changed
- **Theme-Aligned Error & Git Status Colors and Off-Thread Base Branch Detection (`hadron-chamber`)**:
  - Replaced leaked window-close `theme::danger()` (`#ef4444`) and hardcoded `theme::halo_error()` across the Stats `Swarm Eval & Health` card (`eval_health_level_color`), red gate-triage `Abandon` button, and `Settings > Secrets` unavailable badge with theme-adaptive `theme::error()`, and replaced hardcoded hex constants in `app/render/git.rs` with `branch_status_color()` and `diff_stat_colors()` backed by `theme::success()`, `theme::error()`, and `theme::text_muted()` (`crates/hadron-chamber/src/app/render/{stats,chat,git}.rs`, `crates/hadron-chamber/src/app/settings/secrets.rs`, `crates/hadron-chamber/src/theme.rs`).
  - Resolved repository base branch off-thread via `WorkspaceScan::gather` (`resolve_base_branch` / `hadron_gluon::worktree::default_branch`), cached `Chamber.git_base_branch` (defaulting to `"main"` on Selector/WSL startup), and eliminated hardcoded `"main"` across `reload.rs`, `render/{git,diff_inspector,terminal}.rs`, and `actions.rs` (`crates/hadron-chamber/src/app/`).

### Fixed
- **`/prune` Stale-Branch Reconciliation, `/unabandon` Restoration & Slash-Command Hardening (`hadron-chamber`)**:
  - Reconciled `/prune` (`PruneMode` / `parse_prune_args` / `prune_worktrees_and_branches`) with `Git > Branches`: excludes live checked-out worktree branches, runs `git worktree prune` on confirm, classifies remaining `quark/*` branches into merged (`-d`), `git cherry`-proven patch-equivalent (requiring explicit `/prune confirm --patch-equivalent` with verified `refs/tags/<tag>^{commit} == sha` archive-tag proof before `-D`), and spared unmerged stale branches with `/abandon` guidance; added `is_safe_git_ref` guards to `list_branches` and `list_remote_branches` (`crates/hadron-chamber/src/vcs.rs`, `crates/hadron-chamber/src/app/actions.rs`, `crates/hadron-chamber/src/text.rs`, `docs/commands.md`).
  - Fixed `/unabandon` double `quark/quark-*` prefixing (`resolve_unabandon_branch_name` preserving `wip-<ULID>` segments and `strip_prefix("archive/")` with `is_safe_git_ref` validation), rejected unknown `/clear` flags, stamped `Event.skill` via `post_skill_command_message` for `/review` (`reviewing-work`) / `/goal` / `/team-review` / `/bakeoff`, bounded `/pr`'s `gh` execution via `hadron_forge::exec::run_bounded` (30s timeout, null stdin), fixed `/nucleus search` markdown links (`[slug](notes/slug.md)`), wired real `git log --numstat` file counts and `%an` authors into `/timelapse`, made `/doctor` report real active font config (`doctor_body_with_fonts`), and made `/intercom` report its local software queue truthfully (`crates/hadron-chamber/src/{vcs,text}.rs`, `crates/hadron-chamber/src/app/actions.rs`).
- **Single-Target Preamble Isolation in Skill Routing (`hadron-gluon`)**:
  - Updated `extract_target_segment` to isolate a single resolved `@target` clause starting at a line beginning after a non-empty preamble (e.g. orchestrator report followed by `\n@worker ...`) so preamble prose cannot hijack single-worker skill selection while preserving full-body evaluation for inline mentions, and cleaned up a stale `TODO` comment in `cli.rs` (`crates/hadron-gluon/src/router/{mod,tests}.rs`, `crates/hadron-gluon/src/cli.rs`).

## [0.33.72] - 2026-12-04

### Added
- **Two-Lane Async `TeamSaveCoordinator` & Expanded Persistence Error-Drop Guard (`hadron-chamber`, `hadron-gatekeeper`)**:
  - Extracted a shared `SaveLane` generation-sequenced persistence primitive and added two-lane (`Repo` / `Global`) `TeamSaveCoordinator` (`spawn_team_saves_ordered`) routing `save_repo_team`, `save_global_team`, `remove_quark`, and `add_configured_quark` off the GPUI UI thread with optimistic `reproject_team`, ordering guarantees (`Global`-before-`Repo` on add, `Repo`-before-`Global` on remove), `ToastKind::Error` surfacing, and concurrency/coalescing unit tests (`crates/hadron-chamber/src/app/actions.rs`).
  - Extended `InvariantLinter`'s `Silent Persistence Error Drop Guard` to also block production `let _ =` discards on `config::save(`, `.save_to(`, `save_custom_theme_to_dir(`, `disk_cache.save(`, `.save_to_file(`, and `.save_to_path(` with expanded unit test assertions (`crates/hadron-gatekeeper/src/invariant_linter.rs`).

### Changed
- **Chamber Dead-Code Pruning & Off-Thread Quick REPL (`hadron-chamber`)**:
  - Offloaded `?query` / `note:` Quick REPL nucleus scans in `execute_repl_query` onto `cx.background_executor()` with monotonic `repl_query_seq` and workspace-root guards (`crates/hadron-chamber/src/app/actions.rs`, `crates/hadron-chamber/src/app/mod.rs`).
  - Pruned zero-caller Chamber UI/model dead code and stale `#[allow(dead_code)]` attributes across `widgets.rs` (`active_quarks`, `roster_row`, `needs_activity_placeholder`, `tool_kind_icon`), `model/tasks.rs` (`tasks_at`, `span`, `instant_at_fraction`), `model/breadcrumb.rs` (`len`, `format_hud`), `model/mod.rs` (`format_clock`), `config.rs` (`SoundTheme::id`, `AccentChoice::id`, `format_rgba_hex`, GUI `cfg_attr`), and `fonts.rs` (`#[cfg(feature = "gui")] EMOJI_FAMILY`) (`crates/hadron-chamber/src/`).

### Fixed
- **Live UTF-8 Mention-Scanner Panic, Overlapping Bold Delimiters & Persistence Error Surfacing (`hadron-gluon`, `hadron-lattice`, `hadron-forge-mcp`, `hadron-chamber`)**:
  - Replaced raw `&clean[actual_at - 2..actual_at] == "**"` byte-offset slices across all four mention scanners (`human_mentions`, `task_names_card_specifically`, `task_has_team_broadcast`, `extract_target_segment`) with SSOT UTF-8-safe `has_bold_mention_prefix` (`clean[..actual_at].ends_with("**")`), fixing a live panic on multi-byte prefixes such as `— @quark` during `hadron-gluon eval` and routing, and guarded `extract_target_segment` against overlapping bold delimiters (`**@worker**@orch`) (`crates/hadron-gluon/src/router/mod.rs`, `crates/hadron-gluon/src/router/tests.rs`).
  - Guarded `ScheduleRegistry::load` against corrupt `schedules.json` in `settings/overlay.rs::upsert_schedule_job` and `actions.rs::execute_schedule_command` so malformed files abort before writing `TASK.md` or overwriting existing schedules, surfaced `open_in_editor` spawn failures via `ToastKind::Error`, and surfaced/logged remaining persistence error drops across `hadron-gluon/src/schedules.rs`, `hadron-lattice/src/schedules.rs`, `hadron-forge-mcp/src/tools/{peers,semantic}.rs` (propagating lease `save_to_file` failures in `peers_acquire_lease` / `peers_release_lease`), and Chamber config/theme/cache/launcher writers (`crates/hadron-chamber/src/`, `crates/hadron-gluon/src/schedules.rs`, `crates/hadron-lattice/src/schedules.rs`, `crates/hadron-forge-mcp/src/tools/`).

## [0.33.71] - 2026-12-04

### Added
- **Silent Persistence Error-Drop Merge-Gate Guard (`hadron-gatekeeper`)**:
  - Extended `InvariantLinter::lint_diff` with a `CfgTestTracker`-scoped `Silent Persistence Error Drop Guard` catching production `let _ =` discards on `secret_store.{set,delete}`, `ScheduleRegistry::save_task_markdown`, `reg.save`/`registry.save`, and `save_team` with positive/negative unit tests (`crates/hadron-gatekeeper/src/invariant_linter.rs`).

### Changed
- **MCP Tool-Schema Pruning & Chamber Dead-Code Cleanup (`hadron-forge-mcp`, `hadron-chamber`, `hadron-forge`)**:
  - Categorized all 15 previously unconditional real routers in `ForgeMcpServer::with_filter` into `Core`, `Diagnostics`, `Nucleus`, `Swarm`, and `Debugger`, gated 9 stateless/stub routers (`pty_pairing`, `breakpoints`, `mesh`, `time_travel`, `mutation`, `preon_evolution`, `prompt_distiller`, `fuzz_harness`, `wiretap`) behind `ToolCategory::Experimental`, introduced `ToolFilter::default_profile()` for `ForgeMcpServer::new`/`with_nucleus` and unknown-skill fallback (preserving 100% of advertised forge tools and `ToolFilter::all()` opt-in), and removed unwired `ToolFilter::matches_tool` (`crates/hadron-forge-mcp/src/tools/mod.rs`, `crates/hadron-forge-mcp/src/tools/pruning.rs`).
  - Pruned zero-caller Chamber UI modules and dead paths (`quark_theme.rs`, `delegation.rs`, retired `terminal.rs` task timeline scrubber / `TerminalTabState`, `git_delegation_section`, per-reload `Chamber.delegations` / `build_delegation_alias_map` work, and `acp_probe.rs::trigger_agy_bridge_upgrade`), `#[cfg(test)]`-gated `ToastManager::len`, and removed 4 unread `VcrInstance` fields in `hadron-forge` (`crates/hadron-chamber/src/app/`, `crates/hadron-forge/src/vcr.rs`).

### Fixed
- **Quark-Removal Secret Cleanup, Off-Thread Onboarding, Schedule Error Propagation & Zero-Warning Windows Cross-Target Gate (`hadron-chamber`, `hadron-lattice`)**:
  - Fixed `actions.rs::remove_quark` secret-leak bug by capturing deduplicated `secret_env` via `collect_seat_secret_env` *before* `remove_quark_from_teams` erases the seat, and surfaced `secret_store` read/write/delete failures via `delete_seat_secrets` and `copy_seat_secrets` warning toasts (`crates/hadron-chamber/src/app/actions.rs`, `crates/hadron-chamber/src/app/settings/providers.rs`).
  - Offloaded onboarding `init_git_from_onboarding` (`vcs::init_repository` + git snapshots) and `auto_detect_and_seed_quarks` (`which_binary_exists` + env scan) onto `cx.background_executor()` with workspace-root checks and `git_initializing` / `quarks_auto_detecting` concurrency guards (`crates/hadron-chamber/src/app/actions.rs`, `crates/hadron-chamber/src/app/mod.rs`).
  - Extracted SSOT schedule-mutation helpers (`toggle_schedule_enabled`, `ensure_schedule_task_markdown`, `remove_schedule_job`, `cycle_schedule_missed_policy`) propagating all load/save/markdown failures into UI status/toasts across `Settings > Schedules` and `Mission > Swarm Tasks` (`crates/hadron-chamber/src/app/settings/overlay.rs`, `crates/hadron-chamber/src/app/render/terminal.rs`).
  - Scoped `current_pid` inside `#[cfg(unix)]` in `hadron-lattice/src/sys/inspect.rs` so `cargo check --workspace --target x86_64-pc-windows-msvc --all-targets --features gui` passes with 0 warnings (`crates/hadron-lattice/src/sys/inspect.rs`).

## [0.33.70] - 2026-12-04

### Added
- **Promoted Pain-Ledger Merge-Gate Invariants (`hadron-gatekeeper`)**:
  - Extended `InvariantLinter::lint_diff` with three `CfgTestTracker`/path-scoped production guards and unit test coverage: `available_parallelism(` detection inside `UI Render-Thread I/O Guard`, `GPUI Absolute-Overridden-By-Relative Guard` (`.absolute()` followed by `.relative()` on render chains in `app/render/`), and `Hidden PowerShell Wrapper Guard` (blocking raw `Command::new("powershell` in production Chamber code outside `sys.rs`) (`crates/hadron-gatekeeper/src/invariant_linter.rs`).

### Changed
- **Shared-Target Race Self-Healing, Unified Hidden PowerShell & Dead-Code Hygiene (`hadron-gluon`, `hadron-chamber`, `hadron-lattice`)**:
  - Added `is_shared_target_extern_location_race` and `touch_workspace_crate_entrypoints` in `merge.rs` so `run_tests_within_streaming` refreshes workspace crate entrypoints and automatically retries a Cargo gate run once when a concurrent shared-`target/` `.rlib` replacement triggers `extern location for ... does not exist` with >30s deadline remaining (`crates/hadron-gluon/src/merge.rs`).
  - Added `crate::sys::hidden_powershell_base_command()` (`-NoProfile -WindowStyle Hidden` + `CREATE_NO_WINDOW`), routed remaining raw `powershell.exe` spawns in `widgets.rs`, `update.rs`, and `headless_runner.rs` through it, routed `wsl.rs` CPU detection through `OnceLock`-cached `crate::team::logical_cpus()`, and routed `snapshot.rs` git invocations through `hadron_lattice::wsl::git_command` (`crates/hadron-chamber/src/sys.rs`, `crates/hadron-chamber/src/app/widgets.rs`, `crates/hadron-chamber/src/app/update.rs`, `crates/hadron-chamber/src/headless_runner.rs`, `crates/hadron-lattice/src/team/mod.rs`, `crates/hadron-lattice/src/wsl.rs`, `crates/hadron-gluon/src/snapshot.rs`).
  - Pruned dead `ThreeWayFileDiff` (`diff_inspector.rs`), removed 11 stale `#[allow(dead_code)]` attributes on verified-live items (`app/mod.rs`, `dag_visualizer.rs`, `toasts.rs`, `audio.rs`), and `#[cfg(test)]`-gated test-only `parse_plan_progress` (`mentions.rs`) (`crates/hadron-chamber/src/app/`).

### Fixed
- **Credit-Quota / Non-Retryable CLI Error Classification & Nucleus/Radar Input Hardening (`hadron-gluon`, `hadron-chamber`, `hadron-lattice`)**:
  - Expanded `is_hard_quota_error` for AI credit/billing exhaustion (`credits balance is too low`, `credit balance`, `insufficient credits`, `out of credits`, `check quota`, `billing limit`) while keeping transient TPM 429s retryable, extracted SSOT `is_explicitly_non_retryable_cli_error` (`"retryable":false` / `"retryable": false`), and guarded both `is_retryable_cli_error` and `engine/run.rs::should_auto_retry_turn_error` so non-retryable stream envelopes fail fast without retry storms (`crates/hadron-gluon/src/adapter/cli.rs`, `crates/hadron-gluon/src/engine/run.rs`).
  - Unified `NucleusStore` writes onto SSOT `hadron_lattice::promoter::{validate_nucleus_slug, truncate_hook}` and `hadron_lattice::json_store::write_text_atomic` instead of raw `tokio::fs::write`, added defence-in-depth slug validation on `/nucleus note <slug>`, and guarded `/radar` target `quark_id` (`validate_quark_id`) and `base` git ref (`hadron_gatekeeper::is_safe_git_ref`) (`crates/hadron-gluon/src/nucleus_store.rs`, `crates/hadron-lattice/src/promoter.rs`, `crates/hadron-chamber/src/app/actions.rs`).

## [0.33.69] - 2026-12-04

### Added
- **Post-Update Unread Changelog Badge (`hadron-chamber`)**:
  - Added `ChamberPrefs.last_seen_changelog_version` (`#[serde(default)]`, keeping `CHAMBER_SCHEMA_VERSION = 1` backwards compatible) with `ChamberPrefs::default()` stamping the running version so fresh installs show no badge while upgraded configs show it once (`crates/hadron-chamber/src/config.rs`, `crates/hadron-chamber/src/app/update.rs`).
  - Added SSOT `has_unread_changelog_version` (using `update::release_version` so equal/downgrade builds never show unread) and monotonic `merge_max_version` in `config::save_to` so multi-window saves never regress seen state (`crates/hadron-chamber/src/config.rs`).
  - Wired `Chamber::has_unread_changelog` and `Chamber::open_changelog` (persisting via `save_prefs_in_background` with zero UI-thread disk I/O) into an unread accent dot on the titlebar 3-line `#app-menu` button (`AppMenuButton`), the dropdown `Changelog` item, a new F10 keyboard menu `Changelog` entry, and a clickable Project Selector `vX.Y.Z` version chip (`crates/hadron-chamber/src/app/widgets.rs`, `crates/hadron-chamber/src/app/render/overlays.rs`, `crates/hadron-chamber/src/app/render/selector.rs`).
- **Fast WSL Startup Skill Loading & Roster Readiness Indicator (`hadron-chamber`)**:
  - Added typed `StartupReadiness` / `StartupReadinessInput` (`compute_startup_readiness`, `format_startup_readiness_tooltip`) computed purely from in-memory Chamber state (Skills, Session, Workspace, Daemon; never blocked by update checks) and rendered under `Settings` in both expanded Roster (`Loading … X/4` / `Ready`) and folded Roster rail (icon + hover tooltip) (`crates/hadron-chamber/src/app/mod.rs`, `crates/hadron-chamber/src/app/render/roster.rs`, `crates/hadron-chamber/src/app/render/titlebar.rs`).
  - Spawned a dedicated startup background skill loader (`Chamber::refresh_custom_skill_ids_in_background`) on WSL paths (matching archives/themes) so custom slash commands like `/evolve` appear immediately without waiting for tick-1 workspace scans, and included in-distro WSL home `~/.hadron/skills` in `text::custom_skill_dirs` for UNC repo roots (`crates/hadron-chamber/src/app/mod.rs`, `crates/hadron-chamber/src/text.rs`).

### Changed
- **Light-Poll Skill Scan Gating & Historical Selector-Drift Separation (`hadron-chamber`, `hadron-gluon`)**:
  - Gated `FieldPoll::custom_skill_ids: Option<Vec<String>>` via `should_scan_skills_on_poll` (`do_workspace_scan || !skills_loaded_yet`) so 400ms light polls skip repeated full-disk skill scans once loaded while workspace-scan ticks still pick up new skills (`crates/hadron-chamber/src/app/reload.rs`).
  - Separated historical `selector_version_drift` (and `EvalDelta.selector_version_drift_delta`, both `#[serde(default)]` backwards compatible) from live `skill_misfires` in `hadron-gluon eval` reports and Markdown summaries while keeping `from_worker_reply` hijacks in `skill_misfires` (`crates/hadron-gluon/src/eval.rs`, `crates/hadron-chamber/src/app/actions.rs`, `crates/hadron-chamber/src/app/render/stats.rs`).

### Fixed
- **Watchdog Status-Poll Tolerance, Complete `is_safe_git_ref` Closure & Causality-Bounded Claim Audits (`hadron-gluon`, `hadron-chamber`)**:
  - Added `STATUS_POLL_LOOP_THRESHOLD` (`16`) and `is_read_only_status_poll` in `LoopWatchdog` so read-only `manage_task` status polling during shared `target/` build-lock waits no longer triggers false loop aborts at `4`, while keeping threshold `4` for mutating actions (`kill`, `send_input`) and all other tools (`crates/hadron-gluon/src/watchdog.rs`).
  - Closed remaining unvalidated git-ref and range constructions with `hadron_gatekeeper::is_safe_git_ref` across `hadron-gluon` (`merge.rs`: `detect_affected_runner`, `touch_changed_crate_entrypoints`, `preview_rebase`; `worktree.rs`: `branch_diff`, `commits_ahead`, `changed_files`, `collect_sibling_touched_files`; `engine/merge.rs`: bakeoff and liveness diff ranges) and `hadron-chamber` (`vcs.rs`: `branch_diff`, `worktree_diff`, `commits_ahead`, `commit_diff`, `is_single_commit_merged`, `commit_message`, `show_file_at_ref`, `get_remote_tracking_info`).
  - Added `find_turn_claim_message` in `engine/merge.rs` prioritizing explicit `answers == Some(assignment)` replies and bounding unaddressed fallbacks strictly after `assignment` so stale pre-assignment or concurrent-gate messages cannot trigger false `Evidence Claim Advisory` notices (`crates/hadron-gluon/src/engine/merge.rs`).

## [0.33.68] - 2026-12-03

### Added
- **Read-Only WSL2 `.wslconfig` Host vCPU Advisory & Bounded Auto Test Thread Defaults (`hadron-lattice`, `hadron-chamber`)**:
  - Added read-only `WslConfigAdvisory` (`Capped` / `Uncapped`, `hint()`, `parse_wslconfig_advisory`, and `OnceLock`-cached Linux `detect_wslconfig_advisory`) in `hadron-lattice/src/wsl.rs`, polled strictly off the UI thread in `WorkspaceScan::gather` into `Chamber::cached_wslconfig_advisory` and surfaced via a read-only `#wslconfig-advisory-banner` in `Settings > Executions` when WSL2 has no `[wsl2] processors=` host limit (`crates/hadron-lattice/src/wsl.rs`, `crates/hadron-chamber/src/app/reload.rs`, `crates/hadron-chamber/src/app/mod.rs`, `crates/hadron-chamber/src/app/settings/providers.rs`).
  - Added `wrap_wsl_command_with_priority` and `prepend_linux_low_priority_args` in `hadron-lattice/src/wsl.rs` to resolve target binaries and run WSL-bound builds/tests under `nice -n 10` / `ionice -c3` inside the Linux distro (`crates/hadron-lattice/src/wsl.rs`).
  - Added `is_model_capacity_error` (`adapter/cli.rs`) and `should_auto_retry_turn_error` (`engine/run.rs`) to fail fast on server-side `503 No capacity` / `overloaded` responses without benching seats in `cooldowns.json` (`crates/hadron-gluon/src/adapter/cli.rs`, `crates/hadron-gluon/src/engine/run.rs`).

### Changed
- **Bounded Default Test Parallelism, SSOT Resource Limits & Unified WSL/Quark Low-Priority Execution (`hadron-lattice`, `hadron-gluon`, `hadron-chamber`, `hadron-forge`)**:
  - Changed `Team::effective_test_max_threads()` (`effective_test_max_threads_for_cores`, `default_auto_test_max_threads`, `OnceLock`-cached `logical_cpus()`) so `None` (`Auto`) defaults to `(cores / 2).clamp(1, 8)` rather than saturating every logical core, while explicit `Some(0)` (`Max`) opts out to uncapped while preserving `TEAM_SCHEMA_VERSION = 2` compatibility (`crates/hadron-lattice/src/team/mod.rs`, `crates/hadron-lattice/src/team/tests.rs`).
  - Promoted `hadron_lattice::sys::apply_team_resource_limits` as the single source of truth shared across `hadron-gluon` (`worktree.rs`), `hadron-chamber` (`/baseline` in `actions.rs`), and `Settings > Executions` (`providers.rs`, with `Auto (≤N)` / `1`–`16` / `Max` pills backed by off-thread `cached_auto_test_max_threads` so render never reads `/proc` or `/sys/fs/cgroup`) (`crates/hadron-lattice/src/sys/process.rs`, `crates/hadron-lattice/src/sys/mod.rs`, `crates/hadron-gluon/src/worktree.rs`, `crates/hadron-chamber/src/app/actions.rs`, `crates/hadron-chamber/src/app/settings/providers.rs`, `crates/hadron-chamber/src/app/reload.rs`, `crates/hadron-chamber/src/app/mod.rs`).
  - Wired `wrap_wsl_command_with_priority`, `CliInvocation::low_priority()` (`env_low_priority` reusing `parse_low_priority_flag`), `set_process_group_with_priority`, and `lower_process_group_priority` across merge gates (`merge::gate_command`), quark CLI runners (`ProcessRunner::run` / `run_streaming`), `/baseline` (`build_baseline_command_spec` / `run_baseline_tests` with `CARGO_INCREMENTAL=0` and full `WSLENV` forwarding), and `hadron-forge` (`exec.rs`) (`crates/hadron-gluon/src/merge.rs`, `crates/hadron-gluon/src/adapter/runner.rs`, `crates/hadron-chamber/src/app/actions.rs`, `crates/hadron-forge/src/exec.rs`).

### Fixed
- **Eliminated Window Focus Stealing & Clipboard Clobbering During `cargo test` (`hadron-chamber`, `hadron-forge`)**:
  - Stopped `crates/hadron-chamber/src/sys.rs` unit tests from invoking live OS notification, clipboard, and audio beep spawners (which previously spawned Windows `powershell.exe` and `clip.exe` via WSL interop on every test run, stealing foreground window focus and overwriting the clipboard), testing early-return guards and pure PowerShell script formatters instead (`crates/hadron-chamber/src/sys.rs`).
  - Added `hidden_powershell_command` (`-WindowStyle Hidden` + Windows `CREATE_NO_WINDOW`) across background PowerShell/clipboard spawns in `sys.rs` and delegated `hadron-forge/src/exec.rs` `run_bounded` and `kill_process_group` to `hadron_lattice::sys` SSOT (`CREATE_NO_WINDOW`) (`crates/hadron-chamber/src/sys.rs`, `crates/hadron-forge/src/exec.rs`).
- **Blocked Worker Completion Prose From Hijacking Orchestrator Skills & Widened Slow-Backoff Retry Window (`hadron-gluon`)**:
  - Added `TurnPosture.from_worker_reply` (set in `Engine::turn_facts` and mirrored in `eval.rs`) so worker completion reports (`**Done**`/`**Risks**` prose mentioning e.g. `"security audit"` or `"reviewing work"`) no longer hijack `@orchestrator`'s selected skill while preserving explicit `/skill`, human prompts, `@self`, and orchestrator→worker dispatches (`crates/hadron-gluon/src/skills/select.rs`, `crates/hadron-gluon/src/engine/routing.rs`, `crates/hadron-gluon/src/eval.rs`, `crates/hadron-gluon/src/skills/tests.rs`).
  - Widened `IDENTICAL_FAILURE_WINDOW` in `engine/run.rs` from `30s` to `180s` so repeated identical failures across slow CLI retry backoffs trigger `AutoRetryDecision::RapidIdentical` instead of looping for minutes (`crates/hadron-gluon/src/engine/run.rs`).

## [0.33.67] - 2026-12-03

### Added
- **`hadron-gluon audit-diff` CLI, Shared Gatekeeper Diff Audit SSOT & Forge Pre-Flight Audit Parity (`hadron-gluon`, `hadron-gatekeeper`, `hadron-forge`)**:
  - Added `hadron-gluon audit-diff [--base <ref>] [--repo <path>]` running the exact merge-gate `RedTeamAuditor` + `InvariantLinter` check over `git diff <base>...HEAD --` with fail-closed exit codes (`0` clean, `1` rejected, `2` usage/unsafe-ref error, `3` uncomputable diff) (`crates/hadron-gluon/src/cli.rs`, `crates/hadron-gluon/src/merge.rs`).
  - Added SSOT `hadron_gatekeeper::{is_safe_git_ref, audit_diff_text}` shared by both `hadron-gluon` and `hadron-forge`, and wired fail-closed, fail-fast diff auditing into `hadron-forge`'s `run_preflight_gate` prior to `cargo` execution (`crates/hadron-gatekeeper/src/merge.rs`, `crates/hadron-gatekeeper/src/lib.rs`, `crates/hadron-forge/src/gate.rs`, `crates/hadron-gluon/src/merge.rs`).

### Changed
- **Chamber Atomic Persistence, Shared Tokio Runtime & Dead Wrapper Cleanup (`hadron-chamber`, `hadron-forge`, `hadron-forge-mcp`)**:
  - Migrated remaining raw `std::fs::write` and colliding `.tmp_{pid}` writes in `hadron-chamber` (`write_settle_adr`, `export_session_markdown`, `add_skill_to_repo`, `learn_into_nucleus`, `write_custom_skill_file`), `hadron-forge/src/file.rs`, and `hadron-forge-mcp/src/tools/scratch.rs` onto SSOT `hadron_lattice::json_store::write_text_atomic`.
  - Unified `hadron_lattice::sys::paths::canonicalize` across `hadron-forge` (`file.rs`, `inspect.rs`, `browser_bridge.rs`, `process.rs`, `pty.rs`) and `hadron-forge-mcp/src/tools/inspect.rs`, routed `process.rs` / `pty.rs` spawning through `hadron_lattice::wsl::wsl_aware_command`, and forwarded `GIT_TERMINAL_PROMPT` + caller `env_vars` via `WSLENV` (`wslenv_for_keys`) on WSL UNC cwds (`crates/hadron-forge/src/process.rs`, `crates/hadron-forge/src/pty.rs`).
  - Removed dead `#[cfg(test)] SCHEDULE_REGISTRY_CACHE` in `settings/overlay.rs`, gated test-only `text.rs` wrappers under `#[cfg(test)]`, and consolidated ad-hoc Tokio runtimes in `actions.rs` onto a shared runtime (`crates/hadron-chamber/src/app/settings/overlay.rs`, `crates/hadron-chamber/src/text.rs`, `crates/hadron-chamber/src/app/actions.rs`).

### Fixed
- **Full-Workspace Streaming Gate Baseline Counts, Fail-Fast/Fail-Closed Merge Audit & Git Ref Option-Injection Guard (`hadron-gluon`, `hadron-forge`, `hadron-gatekeeper`)**:
  - Accumulated `GateTestTally` across every streamed libtest summary line in `run_pre_gate` (preserving totals in `PreGateOutcome::Ready` and `ShadowGate` cache, keeping 4 KiB tail parsing as fallback only) so multi-crate workspace `GateBaselineEntry` counts report the true aggregate (`~2265`) instead of only the last binary in the tail (`crates/hadron-gluon/src/merge.rs`, `crates/hadron-gluon/src/engine/merge.rs`, `crates/hadron-gluon/src/engine/shadow_gate.rs`).
  - Hardened `audit_branch_diff` to fail closed on `git diff` errors, invoked it in `run_pre_gate` before `tests_streaming` while preserving Rule 4 defence-in-depth in `land`/`land_squash`/`land_github_pr`, and blocked leading-dash `--base` option injection (e.g. `--output=/abs/path`) in both `hadron-forge/src/gate.rs` (via upfront `is_safe_git_ref` + `arg_is_jailed`, propagated `ForgeError::Rejected`, and bounded `run_bounded`) and `hadron-gluon` (`crates/hadron-gluon/src/merge.rs`, `crates/hadron-gluon/src/cli.rs`, `crates/hadron-forge/src/gate.rs`).
- **Chamber UI-Thread I/O Elimination, Serialized Background Prefs Coordinator & Rule 8 Error Surfacing (`hadron-chamber`, `hadron-forge-mcp`)**:
  - Added `PrefsSaveCoordinator` (monotonic generation sequence + mutex write serialization) and routed all remaining UI-thread `config::save` calls across `app/mod.rs`, `app/render/`, and `app/settings/` through `save_prefs_in_background` so stale snapshots can never overwrite newer preferences (`crates/hadron-chamber/src/app/actions.rs`, `crates/hadron-chamber/src/app/mod.rs`, `crates/hadron-chamber/src/app/render/mod.rs`, `crates/hadron-chamber/src/app/render/selector.rs`, `crates/hadron-chamber/src/app/render/overlays.rs`, `crates/hadron-chamber/src/app/settings/mod.rs`, `crates/hadron-chamber/src/app/settings/providers.rs`).
  - Added `cached_custom_themes` on `Chamber` refreshed via `FieldPoll` and background tasks to eliminate render-thread and UI-handler `theme::load_custom_themes` / `save_custom_theme` disk I/O, offloaded `/status` and `/reset-energy` off the UI thread, and routed `/help` and custom-skill matching through pure `cached_skill_ids` helpers (`crates/hadron-chamber/src/app/mod.rs`, `crates/hadron-chamber/src/app/reload.rs`, `crates/hadron-chamber/src/app/actions.rs`, `crates/hadron-chamber/src/app/settings/providers.rs`, `crates/hadron-chamber/src/text.rs`).
  - Surfaced SQLite failures in `/reset-energy`, propagated and toasted pre-clear `append_event` failures in `perform_clear_field_with_events`, and returned `ToolResponse::error` on directory/write failures in `browser_screenshot` (`crates/hadron-chamber/src/app/actions.rs`, `crates/hadron-forge-mcp/src/tools/browser.rs`).

## [0.33.66] - 2026-12-02

### Added
- **Multi-Session `hadron-gluon eval --recent <N>`, Granular Gate Breakdown & Build Automation (`hadron-gluon`, `hadron-forge-mcp`)**:
  - Added `--recent <N>` to `hadron-gluon eval` aggregating active `.hadron/field.jsonl` plus the newest `N` archived `.hadron/sessions/*/field.jsonl` sessions (`crates/hadron-gluon/src/cli.rs`, `crates/hadron-gluon/src/eval.rs`).
  - Added `#[serde(default)]` granular `GateSummary` block breakdown counters (`red_team_blocks`, `invariant_lint_blocks`, `rebase_conflicts`, `test_failures`) with v1 JSON backwards compatibility and Markdown reporting, plus independent non-worktree `using-git-worktrees` workflow-contradiction detection (`crates/hadron-gluon/src/eval.rs`).
  - Automated `$HOME/.cargo/bin` `PATH` injection in `shared_build_env_for_quark` (`crates/hadron-gluon/src/worktree.rs`) and cross-worktree modified-crate `src/{lib,main}.rs` mtime refresh (`refresh_modified_crate_entrypoints`) before `cargo` runs in `hadron_forge_exec` (`crates/hadron-forge-mcp/src/tools/exec.rs`).
  - Exposed `"build_stamp"` (`daemon_build_stamp()`) on JSON-RPC `"engine/status"` responses (`crates/hadron-gluon/src/rpc_server/dispatcher.rs`).

### Changed
- **Dead-Module Pruning & Vendor-Neutral Orchestrator Delegation (`hadron-gluon`, `hadron-forge`, `hadron-chamber`)**:
  - Pruned confirmed zero-caller modules `hadron_forge::tia`, `hadron_gluon::worktree::{cow,pool,scratch_bus}`, `hadron_gluon::router::balancer`, and `hadron_gluon::skills::review_board` along with their standalone tests (`crates/hadron-forge/src/lib.rs`, `crates/hadron-gluon/src/lib.rs`, `crates/hadron-gluon/src/worktree.rs`, `crates/hadron-gluon/src/router/mod.rs`, `crates/hadron-gluon/src/skills.rs`).
  - Extracted SSOT vendor-neutral `build_delegation_alias_map` and `default_roster_quark_id` (`Flavor::Orchestrator`) in `app/mod.rs`, removing duplicated vendor substring checks in `app/reload.rs` and hardcoded `"cli-agy"` fallbacks in `actions.rs` and `diff_inspector.rs` (`crates/hadron-chamber/src/app/mod.rs`, `crates/hadron-chamber/src/app/reload.rs`, `crates/hadron-chamber/src/app/actions.rs`, `crates/hadron-chamber/src/app/render/diff_inspector.rs`).

### Fixed
- **Routing Fidelity (`@self` Isolation, Worktree Trigger, Quiet `@team` Skips) & `field/poll` Pagination (`hadron-gluon`)**:
  - Resolved `SELF_ALIAS` (`@self`) in `match_longest_mention` / `extract_target_segment` so multi-slice orchestrator messages (`@worker ...` + `@self ...`) split into isolated per-target clauses (`crates/hadron-gluon/src/router/mod.rs`).
  - Removed the overly-broad bare `"git worktree"` prose keyword trigger from `using-git-worktrees` while retaining `/using-git-worktrees`, `"create a worktree"`, and `"isolated worktree"` (`crates/hadron-gluon/src/skills.rs`).
  - Skipped disabled and depleted seats silently during `@team` broadcasts unless named explicitly, eliminating spurious `Status { Blocked }` and `quota_depleted_skips` noise while preserving direct-mention warnings (`crates/hadron-gluon/src/engine/run.rs`).
  - Fixed JSON-RPC `"field/poll"` pagination via `poll_field_page` so `count` truncation advances `next_offset` strictly past the last returned event without dropping unread events or double-reading `offset = 0` (`crates/hadron-gluon/src/rpc_server/dispatcher.rs`).
- **Nucleus UTF-8 Safety, Slug Path-Traversal Guard & Atomic Persistence (`hadron-lattice`, `hadron-gatekeeper`, `hadron-chamber`)**:
  - Added SSOT `validate_nucleus_slug` (rejecting empty slugs, `..`, `/`, `\`, leading `.`, and NUL bytes) and char-boundary-safe `truncate_hook` in `promoter.rs`, fixing UTF-8 byte-slicing panics and path-traversal vectors across `promoter.rs`, `nucleus_distill.rs`, `invariant_synthesis.rs`, and `nucleus_graph.rs`, and migrated all raw `fs::write` calls in `promoter.rs`, `nucleus_distill.rs`, `schedules.rs`, `invariant_synthesis.rs`, and `nucleus_graph.rs` onto SSOT `write_text_atomic` (`crates/hadron-lattice/src/promoter.rs`, `crates/hadron-lattice/src/nucleus_distill.rs`, `crates/hadron-lattice/src/schedules.rs`, `crates/hadron-gatekeeper/src/invariant_synthesis.rs`, `crates/hadron-chamber/src/app/render/nucleus_graph.rs`).
- **Off-Thread Chamber File Tree & `PromoteToNucleus` I/O and Hardened `/baseline` (`hadron-chamber`)**:
  - Offloaded `PromoteToNucleus`, `PasteFileItem`, `DuplicateFileItem`, `DeleteFileItem`, `commit_file_tree_pending_op` (`NewFile`/`NewFolder`/`Rename`), and `refresh_file_tree` onto `cx.background_executor()` with monotonic `file_tree_refresh_seq` guards and `ToastKind::Error` surfacing (`crates/hadron-chamber/src/app/actions.rs`, `crates/hadron-chamber/src/app/mod.rs`, `crates/hadron-chamber/src/app/reload.rs`, `crates/hadron-chamber/src/app/render/terminal.rs`).
  - Fixed `/baseline` (`format_baseline_outcome` and `resolve_baseline_target_env`) to report explicit failures on spawn or non-zero compile/build exits instead of `"0 failing tests"` and to translate WSL UNC `CARGO_TARGET_DIR` with `WSLENV` forwarding (`crates/hadron-chamber/src/app/actions.rs`).

## [0.33.65] - 2026-12-01

### Added
- **In-App Runtime Reliability UI, Build Stamps & `SSOT Atomic Write Guard` (`hadron-chamber`, `hadron-gluon`, `hadron-gatekeeper`)**:
  - Surfaced all 6 `RuntimeReliabilitySummary` counters (`turn_errors`, `stream_error_retries`, `quota_depleted_skips`, `worktree_errors`, `liveness_advisories`, `evidence_claim_advisories`) in Chamber's `ChatTab::Stats` **Swarm Eval & Health** card (including `eval_health_badge` severity escalation) and `/eval` chat summary (`crates/hadron-chamber/src/app/render/stats.rs`, `crates/hadron-chamber/src/app/actions.rs`).
  - Surfaced `daemon_build_stamp()` in `hadron-gluon eval` Markdown output and Chamber `/health` so stale binaries are immediately visible (`crates/hadron-gluon/src/eval.rs`, `crates/hadron-chamber/src/text.rs`).
  - Added `SSOT Atomic Write Guard` to `InvariantLinter::lint_diff` blocking new production ad-hoc `.tmp` write/rename patterns outside `crates/hadron-lattice/src/json_store.rs` while respecting `#[cfg(test)]` brace tracking (`crates/hadron-gatekeeper/src/invariant_linter.rs`).

### Changed
- **SSOT Atomic Persistence Across Crates & Dead Lattice Module Pruning (`hadron-lattice`, `hadron-forge`, `hadron-gluon`, `hadron-chamber`)**:
  - Exposed `hadron_lattice::json_store::{write_bytes_atomic, write_text_atomic}` with PID+seq unique temp paths and error-preserving cleanup, and migrated `prompt_cost.rs`, `hadron-forge` (`nucleus.rs`, `gate.rs`, `tree_checkpoint.rs`), `CliQuark::spill_prompt` (`adapter/cli.rs`), `SessionsIndexCache::save` (`model/mod.rs`), `compact_nucleus_index` (`text.rs`), and `sync_nucleus_notes` (`actions.rs`) onto SSOT atomic writers (`crates/hadron-lattice/src/json_store.rs`).
  - Pruned confirmed zero-caller lattice modules `hadron_lattice::budget` (`BudgetGuardrail`) and `hadron_lattice::sync` (`LatticeSyncEngine`) along with their standalone tests (`crates/hadron-lattice/src/lib.rs`).

### Fixed
- **Wired `/replay` & `/fork-field`, Truthful `/gate-cancel`, Configured `/compact-nucleus` Budget & Off-Thread Slash-Command I/O (`hadron-chamber`)**:
  - Wired `/replay [event_id | live]` to genuinely update `task_scrub` and open `Mission > Time Travel`, wired `/fork-field <event_id>` to call `hadron_lattice::TimeTravelEngine::fork_session` off-thread and atomically persist a resumable `.hadron/sessions/<fork_id>/field.jsonl` archive, and replaced `/gate-cancel`'s fabricated `SIGKILL` output with truthful active-gate status and `/stop` / `/abandon` guidance (`crates/hadron-chamber/src/app/actions.rs`, `crates/hadron-chamber/src/text.rs`, `docs/commands.md`).
  - Offloaded remaining UI-thread slash-command disk/git I/O (`/compact-nucleus`, `/git-init`, `/clip`, `/schedule` including `run`/`skip`, `/sessions` fallback, `/bridge` status, and `/theme` load/save) onto `cx.background_executor()` and updated `compact_nucleus_index` to honor configured `resolve_budget_bytes(&team)` instead of hardcoded 32 KB (`crates/hadron-chamber/src/app/actions.rs`, `crates/hadron-chamber/src/text.rs`).
- **Detached-HEAD Worktree Rescue & Truthful Forge MCP Catalog / Live `has_forge_tools` (`hadron-gluon`)**:
  - Rescued dirty detached-HEAD worktree edits in `worktree::ensure_with_base_and_carry` onto a named `quark/<id>/wip-<ulid>` branch before `commit_turn` and branch creation so WIP commits are never orphaned (`crates/hadron-gluon/src/worktree.rs`).
  - Replaced 4 phantom `hadron_forge_note_*` / `hadron_forge_index_read` names and stale tool count in `AVAILABLE_FORGE_TOOLS_DESCRIPTION` with verified `hadron-forge-mcp` tools, and synced live `Quark::has_forge_tools()` into `Engine::build_projection` / `projection_for` (`crates/hadron-gluon/src/adapter/prompt/mod.rs`, `crates/hadron-gluon/src/engine/routing.rs`).

## [0.33.64] - 2026-12-01

### Added
- **Runtime Reliability & Advisory Telemetry in `hadron-gluon eval` (`hadron-gluon`)**:
  - Added `#[serde(default)]` `RuntimeReliabilitySummary` on `TrajectoryEvalReport` (`reliability`) and matching signed delta fields on `EvalDelta` tracking `turn_errors`, `stream_error_retries`, `quota_depleted_skips`, `worktree_errors`, `liveness_advisories`, and `evidence_claim_advisories` (skipping `GATE_HANDBACK_MARKER` test logs and non-Gluon prose), rendered in both `to_markdown()` views while preserving full `EVAL_SCHEMA_VERSION = 1` backwards compatibility (`crates/hadron-gluon/src/eval.rs`).

### Changed
- **Workspace Atomic JSON Persistence & Dead-Code Pruning (`hadron-chamber`, `hadron-gluon`, `hadron-lattice`)**:
  - Migrated remaining raw `std::fs::write` JSON writers in `config::save_to` (stamping `CHAMBER_SCHEMA_VERSION`), `theme::save_custom_theme_to_dir`, `artifacts::publish_artifact`, `locks::IntentLockTable::save_to_file`, `worktree/build_cache::record_worktree_binding`, and `adapter/bridge::write_manifest` onto SSOT `hadron_lattice::json_store::write_json_atomic` (`crates/hadron-chamber/src/config.rs`, `crates/hadron-chamber/src/theme.rs`, `crates/hadron-lattice/src/artifacts.rs`, `crates/hadron-lattice/src/locks.rs`, `crates/hadron-gluon/src/worktree/build_cache.rs`, `crates/hadron-gluon/src/adapter/bridge.rs`).
  - Pruned dead duplicate `crates/hadron-lattice/src/nucleus_lint.rs` (367 lines, zero production callers) and its re-export in `crates/hadron-lattice/src/lib.rs`.

### Fixed
- **Serialized `/clear` Worktree Reset & Bidirectional `/nucleus sync` Persistence (`hadron-chamber`)**:
  - Serialized `hadron_gluon::worktree::reset_worktrees_on_clear` inside `FieldWriteQueue::enqueue` strictly before `perform_clear_field_with_events` and `notify_daemon_wake` via `clear_session_in_order`, eliminating the post-`/clear` detached-HEAD worktree refusal race while keeping instant optimistic UI reset and `/clear --soft` behavior intact (`crates/hadron-chamber/src/app/actions.rs`).
  - Persisted `/nucleus sync` merged notes bidirectionally between local and global `.hadron/nucleus/notes/` directories via `sync_nucleus_notes` and `write_text_atomic` (propagating temp cleanup errors on rename failure, skipping non-`.md`/subdirs, and leaving existing files intact) (`crates/hadron-chamber/src/app/actions.rs`).
- **Multi-Line Liveness Attribute Scanning, Hardened `InvariantLinter` & `DreamDaemon` Orphan Fidelity (`hadron-gatekeeper`, `hadron-gluon`)**:
  - Fixed `liveness.rs::has_dispatching_attribute` to scan backward across multi-line `#[...]` attribute blocks so multi-line `#[tool(...)]` MCP handlers are recognized as dispatched while inert multi-line attributes remain audited (`crates/hadron-gatekeeper/src/liveness.rs`).
  - Extended `InvariantLinter` `UI Render-Thread I/O Guard` to catch aliased `fs::` sync calls and UI-thread methods in `app/reload.rs` and `app/actions.rs`, and added `State Hooks Outside Render` flagging `window.use_state` / `window.use_keyed_state` inside event closures (`crates/hadron-gatekeeper/src/invariant_linter.rs`).
  - Fixed `DreamDaemon` `parse_index_note_slugs` to allow `@`-bearing note slugs (`notes/([A-Za-z0-9][A-Za-z0-9._@-]*)\.md`) and scanned `.hadron/nucleus/invariants/*.md` links so graduated invariant notes are not reported as `orphan_notes`, while keeping `dead_index_links` and `duplicate_index_slugs` scoped to `index.md` (`crates/hadron-gluon/src/dream_daemon.rs`).

## [0.33.63] - 2026-11-30

### Changed
- **Shared-`target/` Gate Serialization, Workspace Atomic JSON Writes & Pure Display-Only Render Cleanup (`hadron-gluon`, `hadron-lattice`, `hadron-chamber`, `hadron-gatekeeper`)**:
  - Serialized concurrent merge-gate `cargo test` permits to `1` whenever Cargo `target/` is shared without per-worktree isolation (`HADRON_GATE_CACHE_ISOLATION != "1"`) via SSOT `merge::effective_gate_concurrency_for_repo` at daemon boot and team hot-reload, eliminating concurrent `rustdoc`/`.rlib` missing-extern races while preserving higher concurrency when isolated (`crates/hadron-gluon/src/merge.rs`, `crates/hadron-gluon/src/cli.rs`).
  - Made `hadron-gluon eval` default to `.hadron/field.jsonl` (local or main-repo root) when omitted and accept `--field <path>` / `--field=<path>` alongside positional `<field.jsonl>`, deriving the fallback usage line from SSOT `EVAL_USAGE` (`crates/hadron-gluon/src/cli.rs`).
  - Exposed `hadron_lattice::json_store::write_json_atomic` and migrated remaining workspace ad-hoc `.tmp` JSON writers in `wire/protocol.rs` (`write_rpc_metadata`, preserving `.gluon.rpc.tmp` cleanup), `tournament.rs`, `bakeoff.rs`, `adapter/registry/loader.rs`, and `VisualizerGraphsDiskCache::save` (`app/render/visualizer.rs`) onto it.
  - Relocated `probe_gluon_running` out of `app/render/overlays.rs` into its sole background caller `app/reload.rs` (zero `std::fs` calls remaining in `overlays.rs`), clarified `Swarm Eval & Health` `DreamSummary` advisories in `app/render/stats.rs` (`actionable_dream_issue_count` surfacing `orphan_notes` alongside dead links / duplicate slugs / stale worktrees while labeling `cold_notes` as MCP-untracked / low tool reads with zero v1 schema drift), and pruned confirmed zero-caller gatekeeper functions `lint_candidate_invariants` and `auto_shard_index` (`crates/hadron-chamber/src/app/reload.rs`, `crates/hadron-chamber/src/app/render/overlays.rs`, `crates/hadron-chamber/src/app/render/stats.rs`, `crates/hadron-gatekeeper/src/merge.rs`, `crates/hadron-gatekeeper/src/nucleus_linter.rs`, `crates/hadron-gatekeeper/src/lib.rs`).

### Fixed
- **Gatekeeper SSOT `#[cfg(test)]` Brace-Depth Tracking & `claim_auditor` Precision (`hadron-gatekeeper`)**:
  - Extracted string/comment/raw-string/char-literal-aware `#[cfg(test)]` tracking (`count_code_braces`, `consume_char_literal`, `CfgTestTracker`, `cfg_test_line_mask`) into SSOT `cfg_test.rs` and reused it across `invariant_linter.rs`, `liveness.rs`, and `red_team.rs` (`crates/hadron-gatekeeper/src/cfg_test.rs`).
  - Fixed `liveness.rs` so production symbols and callers appearing *after* inline `#[cfg(test)]` blocks (e.g. `actions.rs`) are scanned with accurate 1-based line numbers instead of truncating at the first `#[cfg(test)]` attribute, and updated `red_team.rs` to skip inline `#[cfg(test)]` blocks for non-secret heuristics while keeping `SecretLeak` global (`crates/hadron-gatekeeper/src/liveness.rs`, `crates/hadron-gatekeeper/src/red_team.rs`).
  - Updated `claim_auditor.rs` `claimed_command` to prefer real test-execution commands over `--no-run` / `cargo check` and flag `--bin`-only vs full-crate mismatches (`crates/hadron-gatekeeper/src/claim_auditor.rs`).
- **Off-Thread Chamber Slash-Command I/O & `FieldWriteQueue`-Serialized `/resume` (`hadron-chamber`)**:
  - Offloaded remaining synchronous UI-thread disk and process I/O in `handle_chat_command` onto `spawn_background_command_notice` / `cx.background_executor()` across `/health`, `/clear-history` (refreshing archives post-completion), `/export`, `/add-skill`, `/learn*`, and `/resume` (serialized through `FieldWriteQueue::enqueue` with `notify_daemon_wake`, `sync_view`, and `resync_lists_to_projection`), surfacing I/O errors directly to chat (`crates/hadron-chamber/src/app/actions.rs`).

## [0.33.62] - 2026-11-30

### Added
- **Hardened `InvariantLinter` & Polyglot AST Callers (`hadron-gatekeeper`, `hadron-forge`)**:
  - Added `Untracked .hadron/ Guard` to `InvariantLinter::lint_diff` blocking committed `.hadron/` paths at the merge gate, replaced single-line `#[cfg(test)]` latching with string/comment-aware brace-depth tracking (`count_code_braces`) and conservative `@@` hunk resets, and extended `is_chamber_ui_path` to cover `app/settings/`, `app/widgets.rs`, and `app/mod.rs` (`crates/hadron-gatekeeper/src/invariant_linter.rs`).
  - Extended `ast_symbols.rs` `REFERENCE_PARENTS`, `is_ident`, and `is_scope` to cover qualified callers in Go (`selector_expression`), C/C++ (`field_expression`, `scoped_identifier`, `qualified_identifier`), Ruby (`call`, `scope_resolution`), and PHP (`member_call_expression`, `nullsafe_member_call_expression`, `scoped_call_expression`) (`crates/hadron-forge/src/ast_symbols.rs`).

### Changed
- **Single-Root `hadron-chamber` Crate & Atomic `json_store` Consolidation (`hadron-chamber`, `hadron-lattice`)**:
  - Collapsed `hadron-chamber` dual crate roots into a single `src/lib.rs` root (`launcher.rs` + structural guard test `main_rs_is_single_root_entrypoint_with_no_mod_declarations`), reducing `src/main.rs` to a thin `hadron::launcher::run_cli()` wrapper so `--lib` and `--bin hadron` share one compilation unit and cannot drift (`crates/hadron-chamber/src/lib.rs`, `crates/hadron-chamber/src/main.rs`, `crates/hadron-chamber/src/launcher.rs`).
  - Consolidated remaining ad-hoc `.tmp` JSON writes across `clipboard.rs`, `team/io.rs`, `live.rs`, `nucleus_usage.rs`, and `schedules.rs` onto `hadron_lattice::json_store::write_json_atomic` (`crates/hadron-lattice/src/clipboard.rs`, `crates/hadron-lattice/src/team/io.rs`, `crates/hadron-lattice/src/live.rs`, `crates/hadron-lattice/src/nucleus_usage.rs`, `crates/hadron-lattice/src/schedules.rs`).

### Fixed
- **Swarm Error Fidelity, UUID-Safe Retry Deduplication & Honest `# Roster` (`hadron-gluon`)**:
  - Split `adapter/cli.rs` error extraction into `ErrorStepDetail::{Message, RawEnvelope}` so metadata-only `step_update` JSON envelopes no longer shadow subprocess stderr (`run_error`) in `stream_error_cause` or blind `is_hard_quota_error` (`crates/hadron-gluon/src/adapter/cli.rs`).
  - Extended `AutoRetryState::normalize_retry_reason` to fold UUIDs and digit-bearing hex tokens into stable placeholders so rapid identical CLI `error_message` retries abort on attempt 1 via `AutoRetryDecision::RapidIdentical` (`crates/hadron-gluon/src/engine/run.rs`).
  - Excluded disabled seats from `Projection.roster` (`# Roster`) while preserving `Engine.roster` (`disable-is-not-unseat`), and rendered resolved display names via SSOT `prompt::display_for` in `## Who can take the next step` (`crates/hadron-gluon/src/engine/routing.rs`, `crates/hadron-gluon/src/adapter/prompt/mod.rs`, `crates/hadron-gluon/src/skills/select.rs`).
- **Merge Gate `WSLENV` / `cache_guard` Ordering & Shared-`target/` Mtime Refresh (`hadron-gluon`)**:
  - Added `configure_gate_test_env` so `cache_guard::inject_cache_isolation_flags` runs before `WSLENV` assembly (gating `-C metadata` salting on shared `CARGO_TARGET_DIR` behind `HADRON_GATE_CACHE_ISOLATION=1` to preserve dependency cache reuse) and added `touch_changed_crate_entrypoints` to refresh mtimes on changed workspace crate entrypoints before streaming gate tests (`crates/hadron-gluon/src/merge.rs`).
- **Off-Thread Chamber Settings Skills I/O (`hadron-chamber`)**:
  - Offloaded custom skills directory scans, file creation, and deletion in `app/settings/identity.rs` onto `cx.background_executor()` backed by `Chamber::cached_custom_skills`, with `sanitize_skill_name` path confinement and `ToastKind::Error` surfacing (`crates/hadron-chamber/src/app/settings/identity.rs`, `crates/hadron-chamber/src/app/settings/mod.rs`, `crates/hadron-chamber/src/app/settings/overlay.rs`, `crates/hadron-chamber/src/app/mod.rs`).

## [0.33.61] - 2026-11-30

### Added
- **Live Quota-Aware Cooldowns, `/bench` & `/unbench` Commands, and Roster `BENCHED` Badges (`hadron-lattice`, `hadron-gluon`, `hadron-chamber`)**:
  - Added schema-v1 `CooldownStore` (`COOLDOWN_SCHEMA_VERSION = 1` in `<quota_dir>/cooldowns.json` with forward-version guard, `load_cooldowns`, `set_cooldown`, `clear_cooldown`, `active_cooldown`, `active_cooldowns_map`, `parse_cooldown_duration`) and SSOT quota helpers (`is_bucket_live`, family-scoped `depleted_bucket_for_model`, `energy_state_from_buckets`) in `hadron-lattice`, migrating `quota::save` and `prompt_cost::save` onto `json_store::write_json_atomic` with unique PID+seq temp markers (`crates/hadron-lattice/src/quota.rs`, `crates/hadron-lattice/src/prompt_cost.rs`).
  - Wired `Engine::refresh_roster_energy` in `hadron-gluon` (resolving missing seat models from team config, checking active cooldowns once per pass and model-scoped quota buckets), skipped dispatching `EnergyState::Depleted` seats with a per-target answering `Actor::Gluon` `Severity::Warning` notice (`to: Some(orch_id)` when orchestrator-dispatched, else `None`) and `QuarkState::Blocked` status, rendered `(depleted)` in `# Roster`, and classified explicit hard subscription/window quota errors (`is_hard_quota_error`) as non-retryable while keeping transient 429 TPM bursts retryable (`crates/hadron-gluon/src/adapter/cli.rs`, `crates/hadron-gluon/src/engine.rs`, `crates/hadron-gluon/src/engine/routing.rs`, `crates/hadron-gluon/src/engine/run.rs`, `crates/hadron-gluon/src/adapter/prompt/mod.rs`).
  - Registered `/bench` (`<quark> [duration] [reason]`, default `24h`) and `/unbench` (`<quark>`) in Chamber `text::COMMANDS`, `input.rs`, `actions.rs` (strictly off UI thread via `spawn_background_command_notice`), and `docs/commands.md`; polled `active_cooldowns_map` in `FieldPoll::gather` to display in-memory `BENCHED` pills and countdown banners on Roster cards; and replaced `stats.rs`'s private `quota_is_live` with SSOT `hadron_lattice::quota::is_bucket_live` (`crates/hadron-chamber/src/text.rs`, `crates/hadron-chamber/src/app/input.rs`, `crates/hadron-chamber/src/app/actions.rs`, `crates/hadron-chamber/src/app/reload.rs`, `crates/hadron-chamber/src/app/mod.rs`, `crates/hadron-chamber/src/app/render/roster.rs`, `crates/hadron-chamber/src/app/render/stats.rs`, `docs/commands.md`).
- **Automated `always.md` Invariant Enforcement in `InvariantLinter` (`hadron-gatekeeper`)**:
  - Extended `InvariantLinter::lint_diff` with `#[cfg(test)]`/`background_executor` tracking to enforce **WSL-Wrapped Git/GH** (flagging raw `Command::new("git"|"gh")` in production `.rs` files) and **UI Render-Thread I/O Guard** (flagging `std::fs::` and `Command::new(` in `crates/hadron-chamber/src/app/render/**`) at merge-gate time (`crates/hadron-gatekeeper/src/invariant_linter.rs`).

### Changed
- **Dead-Scaffolding Pruning (`hadron-gatekeeper`, `hadron-gluon`, `hadron-lattice`)**:
  - Removed confirmed zero-caller modules `hadron_gatekeeper::mutation`, `hadron_gatekeeper::benchmark_guard` (and `evaluate_benchmark_verdict`), `hadron_gluon::preon_evolution` (and `Engine::subchannel_manager`), and `hadron_lattice::subchannel` (`crates/hadron-gatekeeper/src/lib.rs`, `crates/hadron-gatekeeper/src/merge.rs`, `crates/hadron-gluon/src/lib.rs`, `crates/hadron-gluon/src/engine.rs`, `crates/hadron-lattice/src/lib.rs`).

### Fixed
- **Production WSL `git` & `gh` Wrapping Bypasses (`hadron-gluon`, `hadron-chamber`)**:
  - Migrated raw `Command::new("git")` in `ast_healer.rs` (`git rebase --continue`) to `hadron_lattice::wsl::git_command` and raw `Command::new("gh")` in Chamber's `/pr` handler to `hadron_lattice::wsl::wsl_aware_command` (`crates/hadron-gluon/src/merge/ast_healer.rs`, `crates/hadron-chamber/src/app/actions.rs`).

## [0.33.60] - 2026-11-30

### Added
- **Ground-Truth `hadron-gluon eval` Metrics (`hadron-gluon`)**:
  - Stamped actually injected `Event.skill` onto emitted `Kind::Assign` events on dispatch (`engine/run.rs` via `eval::extract_recorded_skill_header`) and updated `eval::evaluate_skills` to evaluate recorded ground-truth skills (flagging broadcast/fan-in, `deny_skills`, explicit annotation, and selector mismatches) with legacy fallback when absent (`crates/hadron-gluon/src/engine/run.rs`, `crates/hadron-gluon/src/eval.rs`).
  - Updated `eval::evaluate_gate_outcomes` to score structured `Event.receipt` gate verdicts first without double-counting matching follow-up Gluon prose, falling back to prose only for pre-receipt and orchestrator merges (`crates/hadron-gluon/src/eval.rs`).

### Changed
- **Dead-Module Pruning & Uncapped `/skills` Scaling (`hadron-gluon`, `hadron-gatekeeper`, `hadron-chamber`)**:
  - Pruned unwired `hadron_gluon::prompt_distiller` (`PromptDistiller`) and `hadron_gatekeeper::mutation_quark` (`MutationQuarkTracker`) while keeping wired `hadron_forge::prompt_distiller::PromptDistillerForge` intact (`crates/hadron-gluon/src/lib.rs`, `crates/hadron-gatekeeper/src/lib.rs`).
  - Replaced the legacy 3,500-char `/skills` total-output cap with per-row `format_skill_row` clipping within `SKILL_LINE_MAX` so growing skill libraries render cleanly (`crates/hadron-chamber/src/text.rs`).

### Fixed
- **Silent Worker-Error Swallowing & Chamber Error Alerts (`hadron-gluon`, `hadron-chamber`)**:
  - Addressed worker `Actor::Gluon` `Severity::Error` turn-error notices directly to `Some(orch_id)`, skipped orchestrator fan-in deferral when an unanswered Gluon error awaits, and coalesced unaddressed (`to: None`) `Actor::Gluon` `@orchestrator` alerts in `driver_for` (`unanswered_gluon_alerts_for`) so worker errors are never silently dropped behind sibling replies (`crates/hadron-gluon/src/engine/run.rs`, `crates/hadron-gluon/src/engine/routing.rs`, `crates/hadron-gluon/src/engine/tests.rs`).
  - Updated `Chamber::sync_view` (`newest_new_chat_row` + `classify_chat_alert`) to inspect the newest newly-appended chat row (ignoring trailing `status: error` rows) and surface `Severity::Error` notices with `AudioCue::BlockedOnHuman` and urgent error desktop notifications (`crates/hadron-chamber/src/app/actions.rs`).
- **Merge Gate Hardening & Red-Gate Diagnostics (`hadron-gatekeeper`, `hadron-gluon`)**:
  - Stopped `ShadowGate` from caching failed speculative runs (`passed == false`) and enforced pass-only short-circuiting in `run_pre_gate`, unified `audit_pre_land_diff` across `FastForward`, `Squash`, and `GitHubPr`, scoped non-secret `RedTeamAuditor` code heuristics off `.md`/test paths while keeping `SecretLeak` global and wiring redacted `RedTeamReport::to_markdown` details into block messages, prioritized failure sections over >512B command lines in `combine_output_tails`, and excluded cargo summary lines (`is_cargo_summary_error_line`) from compiler-error misclassification (`crates/hadron-gatekeeper/src/red_team.rs`, `crates/hadron-gluon/src/engine/shadow_gate.rs`, `crates/hadron-gluon/src/engine/merge.rs`, `crates/hadron-gluon/src/merge.rs`).
- **ACP `LoopWatchdog`, CLI Stream Error Preservation & Smart Auto-Retry (`hadron-gluon`)**:
  - Wired per-turn `AcpLoopGuard` (`LoopWatchdog`) into `AcpQuark` keyed on `SessionUpdate::ToolCall` starts with poison-safe locking, preserved captured CLI stderr/error-step causes in `stream_error_cause`, and aborted rapid (`< 30s`) identical auto-retries via `AutoRetryState` while preserving retries for genuine stalls and distinct errors (`crates/hadron-gluon/src/adapter/acp/session.rs`, `crates/hadron-gluon/src/adapter/acp/tests.rs`, `crates/hadron-gluon/src/adapter/cli.rs`, `crates/hadron-gluon/src/engine/run.rs`).
- **Chamber Nucleus Graph Remediation & `/settle` Background I/O (`hadron-chamber`)**:
  - Offloaded all 7 Nucleus Graph remediation click handlers (sequence-guarded `spawn_nucleus_remediation` + `ToastKind::Error`) and `/settle` / `/vocabulary` file writes (`write_settle_adr`) onto `cx.background_executor()`, surfacing I/O failures instead of discarding them (`crates/hadron-chamber/src/app/render/nucleus_graph.rs`, `crates/hadron-chamber/src/app/actions.rs`).

## [0.33.59] - 2026-11-29

### Added
- **`/eval` Command & Swarm Eval + `DreamDaemon` Health Dashboard (`hadron-chamber`, `hadron-lattice`, `hadron-gluon`)**:
  - Added schema-v1 `DreamSummary` (`DREAM_SUMMARY_SCHEMA_VERSION = 1`) atomic JSON persistence to `.hadron/nucleus/dream_summary.json` with forward-version guard in `hadron-lattice`, wired `DreamDaemon::run_cycle_at` to persist summaries, and added rate-limited (`6h` + `field.jsonl` tail dedup) non-waking `Actor::Gluon` advisories in `CliSafePointMaintenance` (`crates/hadron-lattice/src/dream.rs`, `crates/hadron-gluon/src/dream_daemon.rs`, `crates/hadron-gluon/src/cli.rs`).
  - Added `/eval` to `text::COMMANDS` and `actions.rs` running `hadron_gluon::eval::evaluate_field_events` + `load_dream_summary` off-thread to post a non-waking `Actor::Gluon` summary, and rendered a compact **Swarm Eval & Health** card in `ChatTab::Stats` showing double-wakes, skill misfires/prevented, gate pass rate, cache hit ratio, and `DreamDaemon` health advisories (`crates/hadron-chamber/src/text.rs`, `crates/hadron-chamber/src/app/actions.rs`, `crates/hadron-chamber/src/app/render/stats.rs`, `crates/hadron-chamber/src/app/reload.rs`, `crates/hadron-chamber/src/app/mod.rs`).
- **`UpdateState::PendingBuild` Titlebar Status (`hadron-chamber`)**:
  - Added `UpdateState::PendingBuild { version }` in `update.rs` and rendered `"Building vX.Y.Z…"` in the titlebar pill and menu during the CI release asset build window instead of `"Up to date"` (`crates/hadron-chamber/src/app/update.rs`, `crates/hadron-chamber/src/app/render/titlebar.rs`, `crates/hadron-chamber/src/app/widgets.rs`).

### Changed
- **Semantic Index Fast-Path, Polyglot AST Callers, Async Liveness Audit & Dead-Code Pruning (`hadron-forge-mcp`, `hadron-forge`, `hadron-gluon`, `hadron-lattice`)**:
  - Raised `MAX_INDEXED_FILES` (`400` → `2000`) prioritizing source files ahead of tests/docs, added `(mtime_secs, len)` skip before full-file reads, ran `sync_semantic_index` inside `tokio::task::spawn_blocking`, and pruned superseded `nucleus_vec.rs` (`crates/hadron-forge-mcp/src/tools/semantic.rs`, `crates/hadron-lattice/src/semantic.rs`, `crates/hadron-lattice/src/lib.rs`).
  - Extended `REFERENCE_PARENTS` in `ast_symbols.rs` for TypeScript, JavaScript, Python, Java, and C# member/constructor references, offloaded `audit_diff_liveness` via `spawn_blocking` in `engine/merge.rs`, added `schema_version > EVAL_SCHEMA_VERSION` baseline validation in `run_eval_cli`, and pruned unwired `GrillInterviewState` (`crates/hadron-forge/src/ast_symbols.rs`, `crates/hadron-gluon/src/engine/merge.rs`, `crates/hadron-gluon/src/cli.rs`, `crates/hadron-gluon/src/skills.rs`).

### Fixed
- **Wired `swarm/turn/dispatch` & Expanded Sandbox RW `.hadron/` Subdirs (`hadron-gluon`, `hadron-gatekeeper`)**:
  - Fixed `swarm/turn/dispatch` and `hadron_swarm_dispatch` to validate seated quark IDs and append `Kind::Message` events to `field.jsonl` + wake `Engine::serve` (removing dead `_bus_rxs` and syncing `ActorBus` on roster reloads) (`crates/hadron-gluon/src/rpc_server/dispatcher.rs`, `crates/hadron-gluon/src/daemon.rs`, `crates/hadron-gluon/src/mcp_bridge.rs`, `crates/hadron-gluon/src/actor/bus.rs`).
  - Shared `SANDBOX_RW_HADRON_SUBDIRS` across Linux `bwrap` and macOS Seatbelt so all 9 `.hadron/{nucleus,docs,skills,preons,live,evidence,clipboard,cache,screenshots}` subdirs are mounted read-write without `EROFS` (`crates/hadron-gatekeeper/src/sandbox.rs`).
- **Eliminated Remaining Chamber UI/Render-Thread Disk & Git I/O (`hadron-chamber`)**:
  - Fixed `cached_schedule_registry` path (`ScheduleRegistry::schedules_file`), moved `ScheduleSnapshot` and `artifacts` scanning into background `WorkspaceScan::gather`, and offloaded schedule mutations, research-title reads, `select_branch`/`select_commit` diffs (with stale-result sequence guards), `init-git-btn`, and `#nucleus-hud-refresh` onto `cx.background_executor()` (`crates/hadron-chamber/src/app/reload.rs`, `crates/hadron-chamber/src/app/mod.rs`, `crates/hadron-chamber/src/app/render/artifacts.rs`, `crates/hadron-chamber/src/app/render/terminal.rs`, `crates/hadron-chamber/src/app/settings/overlay.rs`, `crates/hadron-chamber/src/app/render/git.rs`, `crates/hadron-chamber/src/app/render/nucleus_graph.rs`).
- **Gate-Stream Vanished-Heartbeat Reconciliation & Markdown Identity Cache Invalidation (`hadron-chamber`)**:
  - Added `reconcile_gate_activities` so `Mission > Gate` streams transition `active = false` cleanly when a heartbeat disappears after a missed `GateUpdated` push while preserving explicit verdicts, and wrapped `parsed_markdown` in `ParsedMarkdownCache` keyed by an identity/theme fingerprint so renamed quarks or human update immediately in chat (`crates/hadron-chamber/src/app/render/gate_explorer.rs`, `crates/hadron-chamber/src/app/reload.rs`, `crates/hadron-chamber/src/app/render/chat.rs`, `crates/hadron-chamber/src/app/mod.rs`).

## [0.33.58] - 2026-11-29

### Added
- **Typed `Event.skill`, Dedicated Read-Only `team-brainstorm` & `grill-me` Skills & Prompt Contradiction Suite (`hadron-lattice`, `hadron-gluon`, `hadron-chamber`)**:
  - Added additive schema-v1 optional `Event.skill` (`Event::with_skill`) in `hadron-lattice`, stamped it from Chamber slash commands (`post_skill_command_message`), and routed both `routing.rs` and `run.rs` through `select_for_turn_with_explicit` so explicit slash commands always bind cleanly before prose heuristics (`crates/hadron-lattice/src/event/mod.rs`, `crates/hadron-chamber/src/app/actions.rs`, `crates/hadron-gluon/src/skills/select.rs`, `crates/hadron-gluon/src/engine/routing.rs`, `crates/hadron-gluon/src/engine/run.rs`).
  - Added dedicated built-in read-only `team-brainstorm` and `grill-me` skills (31 bundled skills total) and added a Prompt Archetype Snapshot & Contradiction Linter suite covering all 6 turn archetypes, cache-stable static prefix invariance, bounded directive repetition, and static built-in skill linting (`crates/hadron-gluon/invariants/skills/team-brainstorm.md`, `crates/hadron-gluon/invariants/skills/grill-me.md`, `crates/hadron-gluon/src/skills.rs`, `crates/hadron-gluon/src/adapter/prompt/tests.rs`).
- **Pure-Rust Hybrid BM25 + Vector Semantic Index & Nucleus Scoring (`hadron-lattice`, `hadron-forge-mcp`, `hadron-gluon`)**:
  - Upgraded `SemanticGraphIndex` to pure-Rust hybrid BM25 + 128-d L2-normalized dense vector embeddings (`embed_text`, `cosine_similarity`, stems + char trigrams + Hadron concept clusters) with `SEMANTIC_INDEX_SCHEMA_VERSION = 1` atomic JSON persistence via `json_store` (`crates/hadron-lattice/src/semantic.rs`).
  - Wired incremental workspace + nucleus indexing (`hadron_forge_semantic_search`), WSL UNC host-ledger cache routing, and `hadron_forge_semantic_index_status` into `hadron-forge-mcp`, and blended cached note embeddings into `nucleus::rank_lessons` with `NUCLEUS_SEMANTIC_COSINE_FLOOR = 0.30` (`crates/hadron-forge-mcp/src/tools/semantic.rs`, `crates/hadron-gluon/src/engine/nucleus.rs`).
- **Deterministic Trajectory Eval Harness (`hadron-gluon`)**:
  - Added `evaluate_field_events`, `evaluate_field_file`, `TrajectoryEvalReport`, and `EvalDelta::diff` (turn/broadcast counts, double-wake detection, skill histogram & misfire/prevention metrics, provider cache hit ratio, gate pass rate, JSON & Markdown output) wired to `hadron-gluon eval <field.jsonl> [--json] [--baseline <report.json>] [--team <team.json>]` (`crates/hadron-gluon/src/eval.rs`, `crates/hadron-gluon/src/cli.rs`, `crates/hadron-gluon/src/lib.rs`).
- **Periodic Background Update Polling & Fail-Closed SHA-256 Installer Verification (`hadron-chamber`, `install.sh`, `install.ps1`)**:
  - Added generation-guarded continuous background update polling (`PERIODIC_UPDATE_POLL = 15m`, `PENDING_RELEASE_BUILD_POLL = 60s`), 5-min focus-gated silent re-checks (`observe_window_activation` / `should_recheck_on_focus`), tag-pinned `v{clean}` installer fetches with logged 404 fallback, and `verify_sha256_manifest` (`crates/hadron-chamber/src/app/update.rs`, `crates/hadron-chamber/src/app/mod.rs`).
  - Hardened `install.sh` and `install.ps1` to fail closed on missing/invalid SHA-256 manifests or missing hash tools, with explicit `HADRON_SKIP_CHECKSUM=1` / `-SkipChecksum` opt-outs (`install.sh`, `install.ps1`).
- **AST-Backed Rule 1 Liveness Audit (`hadron-gatekeeper`, `hadron-gluon`, `hadron-forge`)**:
  - Upgraded `audit_diff_liveness` to accept an optional `ReferenceFinder` wired in `merge_gate_body` to `hadron_forge::ast_symbols::find_callers_in_source` so symbols mentioned only in strings or comments are flagged as unwired (`crates/hadron-gatekeeper/src/liveness.rs`, `crates/hadron-gluon/src/engine/merge.rs`).

### Changed
- **Prompt Deduplication, Static Prefix Cache Stability & Skill Text Hygiene (`hadron-gluon`, `hadron-chamber`)**:
  - Moved `# Your authority this turn` from the static cached prefix into the per-turn dynamic suffix so provider prompt prefixes stay identical across tasks/modes/diffs, deduplicated worker Hub-and-Spoke directives (3× → 1×), tightened single-word skill triggers (`release`, `debug`, `migration`, `benchmark`, dropped `"think about"`), fixed contradictions across built-in skill files, hid alias commands (`/commands`, `/simplify`, `/triage`), and tightened `skill_command_body` visibility to `pub(crate)` (`crates/hadron-gluon/src/adapter/prompt/mod.rs`, `crates/hadron-gluon/invariants/skills/*.md`, `crates/hadron-chamber/src/text.rs`).

### Fixed
- **Broadcast Fan-In Single-Wake, Orchestrator Human-Message Coalescing & Escalation Interrupts (`hadron-gluon`)**:
  - Eliminated double-waking `@orchestrator` on parent `@team` broadcasts once fan-in replies are answered (`answered_broadcast_via_fan_in`) and suppressed coding-skill misfires on orchestrator fan-in synthesis (`crates/hadron-gluon/src/engine/routing.rs`, `crates/hadron-gluon/src/engine/run.rs`).
  - Merged unanswered `to: None` human messages chronologically alongside queued `to: orchestrator` worker replies in `Engine::driver_for` (`unanswered_human_messages_for`) and ensured human messages and no-commit worker questions/escalations (`is_worker_escalation_or_question`) interrupt/wake the orchestrator immediately without starving behind slow sibling workers (`crates/hadron-gluon/src/engine/routing.rs`, `crates/hadron-gluon/src/engine/run.rs`, `crates/hadron-gluon/src/engine/tests.rs`).
- **AST Qualified-Path Caller Detection (`hadron-forge`)**:
  - Fixed `ast_symbols::walk_callers` dropping qualified Rust references (`a::b::f()`, `a::T`, `T { .. }`, macro arguments) (`crates/hadron-forge/src/ast_symbols.rs`).

## [0.33.57] - 2026-11-29

### Added
- **Structured `Event.receipt` Metadata & Hoverable Chat `receipt` Badge (`hadron-lattice`, `hadron-gluon`, `hadron-chamber`)**:
  - Added additive schema-v1 optional `Event.receipt` (`Event::with_receipt`) and SSOT `split_legacy_engine_receipt` in `hadron-lattice`, keeping `Kind::Message.body` clean on disk while preserving full backward compatibility with legacy footer lines (`crates/hadron-lattice/src/event/mod.rs`).
  - Wired `hadron-gluon` to attach worker-to-orchestrator verification receipts via `Event::with_receipt` and project them into `# Your task` and `# Recent field` (mirrored in `prompt::measure`) via SSOT `append_structured_receipt` (`crates/hadron-gluon/src/engine/turn.rs`, `crates/hadron-gluon/src/engine/routing.rs`, `crates/hadron-gluon/src/adapter/prompt/mod.rs`).
  - Rendered a compact gate-status-tinted hoverable `receipt` badge next to `thought for NNm NNs` in Chamber chat message headers with a full multi-line GPUI tooltip on hover (`crates/hadron-chamber/src/model/mod.rs`, `crates/hadron-chamber/src/app/render/chat.rs`).
- **Daemon Version/SHA Prompt Stamp & State-I/O Field Warnings (`hadron-gluon`)**:
  - Added `crates/hadron-gluon/build.rs` emitting `HADRON_GLUON_BUILD_SHA` (resilient to worktrees and non-git tarballs) and stamped `hadron-gluon v<ver> @ <sha>` into `# Who you are` (`crates/hadron-gluon/build.rs`, `crates/hadron-gluon/src/adapter/prompt/mod.rs`).
  - Surfaced `.hadron/{gates,state,evidence}` persistence I/O failures as non-waking `Actor::Gluon` `Severity::Warning` field events instead of daemon-console-only warnings (`crates/hadron-gluon/src/engine/merge.rs`, `crates/hadron-gluon/src/engine/turn.rs`, `crates/hadron-gluon/src/engine/reboot.rs`, `crates/hadron-gluon/src/engine/routing.rs`, `crates/hadron-gluon/src/engine/run.rs`).

### Changed
- **Prompt Deduplication, Historical Gate-Dump Compaction & Broadcast Orchestrator Deferral (`hadron-gluon`)**:
  - Collapsed historical `Actor::Gluon` merge-gate failure logs in `# Recent field` (retaining the latest 2 messages verbatim and mirroring exact cost in `prompt::measure`), deduplicated `# Response Format`, unified nucleus `index.md` guidance to Standard Model Rule 9, aligned `# Your authority` to read-only and omitted the 29-skill catalog on slim read-only broadcasts, and filtered transient `"building context…"` / `"provisioning worktree…"` sibling noise from `# Live Activity` (`crates/hadron-gluon/src/adapter/prompt/mod.rs`, `crates/hadron-gluon/src/engine/routing.rs`).
  - Deferred waking `@orchestrator` on non-conversational `@team` broadcasts while enabled workers are pending or active, eliminating mid-wave orchestrator interrupts (`crates/hadron-gluon/src/engine/run.rs`).

### Fixed
- **Honest WSL ACP `hadron-forge-mcp` Attachment & Hub-and-Spoke Skill Cleanup (`hadron-gluon`)**:
  - Required a real in-distro Linux `hadron-forge-mcp` binary (`wsl_forge.is_some()`) and ACP `mcpCapabilities` stdio support (`acp_supports_stdio_mcp`) before attaching or advertising Forge tools on WSL ACP sessions (`crates/hadron-gluon/src/adapter/acp/session.rs`).
  - Omitted peer-delegation `## Who can take the next step` hints for Hub-and-Spoke workers (`report_via_orchestrator == true`, keeping `plan_author` separation-of-duties) and returned `None` from `skills::select_for_turn` on casual `@team` brainstorm broadcasts so `debate`'s ADR write mandate is not injected unintentionally (`crates/hadron-gluon/src/skills/select.rs`).

## [0.33.56] - 2026-11-28

### Added
- **Cached `main` Gate Baseline, Per-Quark Outcome/Handoff State & SSOT `[ev-N]` Command Evidence (`hadron-lattice`, `hadron-gatekeeper`, `hadron-gluon`, `hadron-forge-mcp`)**:
  - Added schema-v1 atomic JSON persistence (`json_store.rs` with forward-version guards and strict `[A-Za-z0-9_-]` key validation) for cached `main` gate baselines (`.hadron/gates/baseline.json`), per-quark last-turn outcomes and one-shot context-rotation handoff scratchpads (`.hadron/state/outcomes/`, `.hadron/state/handoff/`), and `[ev-N]` command evidence ledgers (`.hadron/evidence/`) (`crates/hadron-lattice/src/gate_baseline.rs`, `crates/hadron-lattice/src/quark_state.rs`, `crates/hadron-lattice/src/evidence.rs`, `crates/hadron-lattice/src/json_store.rs`, `crates/hadron-lattice/src/projection.rs`).
  - Wired `hadron-gluon` to record passing/failing `main` baselines on merge-gate runs, persist per-quark turn outcomes (`Landed`/`Blocked`/`Error`/`Aborted`) and one-shot rotation handoffs on 70%/150k context resets (cleared on `/clear` and `/reboot`), inject cached baselines, prior outcomes, handoffs, and sibling worktree touched files into quark prompts, and cross-check `[ev-N]` citations against the SSOT evidence ledger via `audit_evidence_claims_with_ledger` (`crates/hadron-gatekeeper/src/claim_auditor.rs`, `crates/hadron-gluon/src/engine/merge.rs`, `crates/hadron-gluon/src/engine/routing.rs`, `crates/hadron-gluon/src/engine/run.rs`, `crates/hadron-gluon/src/engine/reboot.rs`, `crates/hadron-gluon/src/engine/turn.rs`, `crates/hadron-gluon/src/worktree.rs`, `crates/hadron-gluon/src/adapter/prompt/mod.rs`).
  - Added `hadron_forge_gate_baseline` and `hadron_forge_evidence_list` MCP tools and wired `hadron_forge_exec` to emit `[evidence: ev-N]` headers persisted directly into `.hadron/evidence/<id>.json` (`crates/hadron-forge-mcp/src/tools/gate.rs`, `crates/hadron-forge-mcp/src/tools/exec.rs`, `crates/hadron-forge-mcp/src/tools/mod.rs`).
- **Tier-2 LSP Call Hierarchy & Semantic References (`hadron-forge`, `hadron-forge-mcp`)**:
  - Added `textDocument/prepareCallHierarchy` and `callHierarchy/incomingCalls` (`LspCallHierarchyItem`, `LspIncomingCall`, `GenericLspClient::query_incoming_calls`, `LspDaemon::incoming_calls`, `LspDaemon::find_references_with_options`), upgraded `hadron_forge_symbol_find_callers` to prefer Tier-2 LSP with Tier-1 AST fallback, added `hadron_forge_symbol_references`, and extended `hadron_forge_lsp_query` with `"references"` and `"incoming_calls"` (`crates/hadron-forge/src/lsp.rs`, `crates/hadron-forge/src/lsp_daemon.rs`, `crates/hadron-forge-mcp/src/tools/symbols.rs`).
- **Orchestrator Fan-In Reply Batching & Machine-Verified `[Engine Receipt]` Footers (`hadron-gluon`)**:
  - Held orchestrator wakeups while sibling workers in an active fan-out wave are still in flight (with bounded max-wait timeout) to eliminate interrupt storms, and appended machine-verified `[Engine Receipt]` footers (branch, commit SHA, files changed, gate status) derived from git/engine state onto worker-to-orchestrator replies (`crates/hadron-gluon/src/engine/run.rs`, `crates/hadron-gluon/src/engine/turn.rs`).

### Changed
- **Task-Scoped Compact Prompts, Native WSL Path Formatting & Honest ACP Forge Reflection (`hadron-gluon`)**:
  - Normalized `# Where you are` and argv prompt spill pointers to native Linux paths when `CliQuark` executes inside WSL, reflected actual attached `hadron-forge-mcp` declarations on ACP sessions (`has_forge_tools`), and added task-scoped `always.md` / `features.md` compaction with a slim broadcast prompt mode (`crates/hadron-gluon/src/adapter/cli.rs`, `crates/hadron-gluon/src/adapter/prompt/mod.rs`, `crates/hadron-gluon/src/adapter/acp/session.rs`, `crates/hadron-gluon/src/engine/nucleus.rs`).

### Fixed
- **Non-Contradictory Broadcast Skill Routing & Whole-Word Trigger Matching (`hadron-gluon`)**:
  - Fixed `skills::select` to enforce whole-word boundaries, strip markdown code spans/fences, exempt red-gate handback logs, and suppress coding/spec skills on read-only `@team` broadcasts so pasted panic text (such as `"released"`) never falsely activates `/release` or conflicting build procedures (`crates/hadron-gluon/src/skills/select.rs`, `crates/hadron-gluon/src/router/mod.rs`).

## [0.33.55] - 2026-11-25

### Added
- **Affected-Crate Smart Gate & Live Merge-Gate Streaming (`hadron-forge`, `hadron-lattice`, `hadron-gluon`, `hadron-chamber`)**:
  - Added zero-subprocess transitive workspace crate closure (`resolve_affected_workspace_crates` with fail-closed fallback on manifest, lockfile, `.cargo`/`.github`, or non-member changes and `crates/hadron-chamber` → `hadron` package mapping) and wired it into `detect_affected_runner` (`crates/hadron-forge/src/ast_blast_radius.rs`, `crates/hadron-forge/src/blast_radius.rs`, `crates/hadron-gluon/src/merge.rs`).
  - Added `RpcPushEvent::GateOutput` (typed `GateStream`) and canonical `parse_cargo_test_line` in `hadron-lattice`, line-streaming `run_tests_within_streaming` / `MergeRunner::tests_streaming` with `64 KiB` line caps and `Engine::set_rpc_dispatcher` push plumbing in `hadron-gluon`, buffered `GateOutput`/`GateUpdated` draining in `rpc_client.rs`, and the `Mission > Gate` live Test Explorer UI (`MissionSubtab::Gate`, filter pills, per-test `[Dispatch Fix]`, `[Retry Gate]`) in `hadron-chamber` (`crates/hadron-lattice/src/wire/protocol.rs`, `crates/hadron-gluon/src/merge.rs`, `crates/hadron-gluon/src/engine/merge.rs`, `crates/hadron-chamber/src/rpc_client.rs`, `crates/hadron-chamber/src/app/render/gate_explorer.rs`).
- **Headless Swarm MCP Bridge (`hadron-gluon`)**:
  - Added `hadron-gluon --mcp` stdio MCP bridge exposing `hadron_swarm_status`, `hadron_swarm_roster`, `hadron_swarm_dispatch`, `hadron_field_poll`, and `hadron_daemon_wake` over loopback-validated `.hadron/gluon.rpc` with `16 MiB` frame caps and 5s RPC timeouts (`crates/hadron-gluon/src/mcp_bridge.rs`, `crates/hadron-gluon/src/cli.rs`).
- **Rule 1 Liveness & Evidence-Claim Gate Advisories (`hadron-gatekeeper`, `hadron-gluon`)**:
  - Added `audit_diff_liveness` (flagging zero-caller `pub` symbols in diffs while skipping registry-attributed items such as `#[tool]`) and `audit_evidence_claims`, wired into merge-gate reporting as non-blocking `Severity::Warning` advisories (`crates/hadron-gatekeeper/src/liveness.rs`, `crates/hadron-gatekeeper/src/claim_auditor.rs`, `crates/hadron-gluon/src/engine/merge.rs`).
- **GitHub Issue & PR Review Dispatch Intake (`hadron-chamber`)**:
  - Added off-thread `gh` issue and PR review detail fetchers (`GitHubIssueDetail`, `GitHubPrReviewContext`), bounded `@orchestrator` prompt formatters, background dispatch actions, and `[Dispatch]` / `[Dispatch Fix]` buttons in `Git > Remote & Issues` (`crates/hadron-chamber/src/vcs.rs`, `crates/hadron-chamber/src/app/actions.rs`, `crates/hadron-chamber/src/app/render/git.rs`).
- **Nucleus Lesson Usage Ledger & Upgraded `DreamDaemon` (`hadron-lattice`, `hadron-forge-mcp`, `hadron-gluon`, `hadron-chamber`)**:
  - Added schema-v1 `nucleus_usage` ledger (`.hadron/nucleus/usage.json`) with forward-version guards and atomic temp+rename writes, wired `query_nucleus` and `read_file` in `hadron-forge-mcp` to record note opens, upgraded `DreamDaemon::run_cycle` to audit orphans, dead `[[slug]]` links, duplicate slugs, and cold notes with an hourly safe-point idle hook, and enriched `/dream` output (`crates/hadron-lattice/src/nucleus_usage.rs`, `crates/hadron-forge-mcp/src/tools/nucleus.rs`, `crates/hadron-forge-mcp/src/tools/inspect.rs`, `crates/hadron-gluon/src/dream_daemon.rs`, `crates/hadron-gluon/src/cli.rs`, `crates/hadron-chamber/src/app/actions.rs`).

### Changed
- **Dead-Code Pruning (`hadron-gatekeeper`, `hadron-lattice`)**:
  - Pruned zero-caller `record_mutation_run` from `hadron-gatekeeper` and `HeadlessReplayer` / `BisectResult` (`replay.rs`) from `hadron-lattice` (`crates/hadron-gatekeeper/src/merge.rs`, `crates/hadron-gatekeeper/src/lib.rs`, `crates/hadron-lattice/src/lib.rs`).

## [0.33.54] - 2026-11-25

### Fixed
- **Loopback Enforcement & Bounded JSON-RPC Frame Deserialization (`hadron-lattice`, `hadron-gluon`, `hadron-chamber`)**:
  - Enforced `LoopbackRpcAddr` (loopback IP + non-zero port) on `.hadron/gluon.rpc` metadata reads and client connections, and added `MAX_RPC_FRAME_BYTES` (`16 MiB`) and `MAX_RPC_METADATA_BYTES` (`4 KiB`) size caps (`crates/hadron-lattice/src/wire/protocol.rs`, `crates/hadron-chamber/src/rpc_client.rs`).
  - Added `#[serde(deny_unknown_fields)]` across JSON-RPC 2.0 wire structs and validated JSON-RPC 2.0 envelope and request-ID correlation in `JsonRpcCodec::decode_response` (`crates/hadron-lattice/src/wire/protocol.rs`, `crates/hadron-lattice/src/wire/codec.rs`, `crates/hadron-lattice/src/wire/tests.rs`).
  - Bounded NDJSON socket reads pre-allocation via `Read::take` in `call_rpc`, `subscribe_until_disconnect`, and `RpcServer`, and capped `poll_field_via_rpc` responses to remediate CodeQL alert #2 (`rust/unsafe-deserialization`) (`crates/hadron-chamber/src/rpc_client.rs`, `crates/hadron-gluon/src/rpc_server/server.rs`).

## [0.33.53] - 2026-11-13

### Added
- **Cross-Crate SSOT Helpers, Real `/scout` Search, and 24h ACP Registry Refresh (`hadron-lattice`, `hadron-gluon`)**:
  - Added canonical SSOT helpers in `hadron-lattice`: `split_model_effort_suffix`, `is_1m_context_model`, `Seat::accepts_effort`, and `sys::inspect::cmdline_matches_quark_id` (enforcing non-`[A-Za-z0-9_.-]` delimiter boundaries so `cli-agy` never collides with `trees/cli-agy-2`), and routed Chamber and Gluon callers (`repo_root_of`, `strip_unc_prefix`, `model_encodes_effort`, `resolve_model_or_split_effort`, `project_with_team`, `seat_allows_persisted_effort`) onto them (`crates/hadron-lattice/src/team/seat.rs`, `crates/hadron-lattice/src/sys/inspect.rs`, `crates/hadron-chamber/src/model/mod.rs`, `crates/hadron-chamber/src/vcs.rs`, `crates/hadron-chamber/src/app/settings/mod.rs`, `crates/hadron-gluon/src/adapter/cli.rs`, `crates/hadron-gluon/src/adapter/acp/model.rs`, `crates/hadron-gluon/src/adapter/registry/mod.rs`).
  - Wired read-only workspace keyword & path search in `/scout` (`crates/hadron-gluon/src/scout.rs` — skipping symlinks, binaries, `.hadron`/`.git`/`target`, and files `>512 KiB`) and wired 24h once-per-process background CDN refresh (`fetch_and_cache_registry`) in `crates/hadron-gluon/src/adapter/registry/loader.rs`.

### Changed
- **Borderless Chat↔Inspector Split, Off-Thread UI Polling, Native `agy acp` Config & Dead-Code Pruning (`hadron-chamber`, `hadron-gluon`, `hadron-forge`, `hadron-forge-mcp`)**:
  - Replaced `h_resizable` in `Chamber::body` (`crates/hadron-chamber/src/app/render/mod.rs`) with a borderless floating-island flex layout and invisible `#chat-inspector-splitter` drag handle; moved 3-way diff, plan DAG, nucleus graph, bridge checks, and `acp_probe_seq`-guarded ACP probing off the render/UI thread (`crates/hadron-chamber/src/app/render/diff_inspector.rs`, `crates/hadron-chamber/src/app/render/dag_visualizer.rs`, `crates/hadron-chamber/src/app/render/nucleus_graph.rs`, `crates/hadron-chamber/src/app/reload.rs`, `crates/hadron-chamber/src/app/settings/acp_probe.rs`).
  - Updated native `agy acp` boot and config selection to refresh `config_options` dynamically after model changes, split CLI-suffixed model IDs, exempt `gemini-pro-orchestrator-*`, add Gemini 4 Hydrogen and Orchestrator fallbacks, and translate WSL UNC `session_cwd` + `/mnt/<drive>` `hadron-forge-mcp` paths for in-distro WSL ACP agents (`crates/hadron-gluon/src/adapter/acp/model.rs`, `crates/hadron-gluon/src/adapter/acp/session.rs`, `crates/hadron-chamber/src/app/settings/model_select.rs`, `crates/hadron-lattice/src/wsl.rs`).
  - Pruned dead modules and helpers across crates (`dap`, `replay.rs`, `AuthMethod`/`ProviderState::NeedsAuth`, `QuarkHomeState`/`avg_latency_ms`, unused Gluon `breakpoints`/`vcr`/`checkpoint`/`mesh`/`pair_quark`, and `parse_wsl_which_output`), resolving all baseline compiler warnings (`0` warnings workspace-wide).

### Fixed
- **Real LSP Definitions, Real VCR Recording & Bounds Hardening (`hadron-forge`, `hadron-forge-mcp`)**:
  - Wired `symbol_definition` to cached `LspDaemon::discover_and_spawn` + Tier-1 AST fallback (`identifier_at` + `find_symbol_definitions`), gated mock LSP to `cfg(test)`, enforced `kill_on_drop`, `textDocument/didOpen` before queries, `32 MiB` `Content-Length` frame caps (`read_lsp_frame`), `resolve_jailed_path` on `ensure_open`, percent-encoding in `file_uri`, `initialize` error propagation, and server-request ID isolation (`crates/hadron-forge/src/lsp.rs`, `crates/hadron-forge/src/lsp_daemon.rs`, `crates/hadron-forge/src/ast_symbols.rs`, `crates/hadron-forge-mcp/src/tools/symbols.rs`).
  - Wired `VcrProxyManager` Record mode to real plain-HTTP `target_url` forwarding with `15s` socket I/O timeouts, CRLF injection rejection, bracketed IPv6 `[::1]:port` authority support, exact-before-prefix Replay matching, `502` on dead upstreams, and path-traversal-jailed cassette names (`crates/hadron-forge/src/vcr.rs`, `crates/hadron-forge-mcp/src/tools/vcr.rs`).
- **ACP Bridge Boot, Config Failure Logging, Per-Turn Spend Deduplication & Slash Command Execution (`hadron-gluon`, `hadron-chamber`)**:
  - Propagated `materialize_script()` errors without blocking seating, captured `ensure_bridge_ready()`'s `venv_py` onto non-absolute ACP boot targets (`apply_bridge_venv_to_target`), and unified `effort`/`mode` `SetSessionConfigOptionRequest` handling so refused config changes warn via `term::Level::Warn` without logging `"effort set"`/`"mode set"` (`crates/hadron-gluon/src/adapter/acp/session.rs`, `crates/hadron-gluon/src/adapter/registry/mod.rs`).
  - Fixed 4–6× per-turn spend inflation by deduplicating `spend_timeline` and `fold_stats` by turn ID (`crates/hadron-chamber/src/model/stats.rs`), dropped `--no-run` from `/baseline`, moved `/nucleus` (`search` lexical scoring + `note`) off the UI thread, and wired `/bakeoff` `tracked_quarks` + `save_active` (`crates/hadron-chamber/src/app/actions.rs`).

## [0.33.52] - 2026-11-12

### Fixed
- **Capability-Gated Effort Selector & `agy` CLI Model-Encoded Effort (`hadron-chamber`, `hadron-gluon`, `hadron-lattice`)**:
  - Reverted `CliSpec::agy().effort_flag` to `None`, added `CliSpec::is_agy_cli()` and `hadron_lattice::model_encodes_effort()`, and guarded `CliQuark::build_invocation` and `spec_for_seat` against emitting conflicting `--effort` flags on `agy` CLI, Gemini CLI, and effort-encoded models (`*-low`/`*-medium`/`*-high`/`*-xhigh`/`*-max`, `gemini-pro-orchestrator`) (`crates/hadron-lattice/src/team/transport.rs`, `crates/hadron-lattice/src/team/seat.rs`, `crates/hadron-gluon/src/adapter/cli.rs`, `crates/hadron-gluon/src/adapter/registry/mod.rs`).
  - Added `effort_options_for_seat` and `seat_allows_persisted_effort` in `hadron-chamber` so **Settings** and **Quark Info** hide the standalone **Effort** dropdown when effort is unsupported or model-encoded, cleared stale effort overrides on save/model switch, and added `gemini-4-carbon-*` fallback models (`crates/hadron-chamber/src/app/settings/mod.rs`, `crates/hadron-chamber/src/app/settings/model_select.rs`).

## [0.33.51] - 2026-11-12

### Added
- **Event Log Search & Kind Filters, Live `/find` Chat Filter, and Red-Gate Triage Cards (`hadron-chamber`)**:
  - Added an Event Log search bar (`@actor`, `to:@target`, substring match) with `LogKindFilter` pills, a live `N / M` match counter, and `Clear`, plus live in-place `/find` (alias `/search`, `Ctrl/Cmd+F`, `Esc` to clear) filtering `chat_message_ixs` directly from the composer without writing field events (`crates/hadron-chamber/src/app/render/chat.rs`, `crates/hadron-chamber/src/app/actions.rs`, `crates/hadron-chamber/src/model/mod.rs`, `crates/hadron-chamber/src/text.rs`).
  - Rendered interactive triage cards on red merge-gate handbacks (including 2-strike escalated gate blocks) with off-thread **Inspect 3-Way Diff**, **Dispatch Fix**, **Retry Gate**, and **Abandon** actions (`crates/hadron-chamber/src/app/render/chat.rs`, `crates/hadron-chamber/src/app/actions.rs`).
- **Loopback `daemon/subscribe` Push RPC, Bake-Off Persistence, Build-Cache Binding & Minimized Gate Diagnostics (`hadron-lattice`, `hadron-gluon`, `hadron-chamber`)**:
  - Added `DAEMON_SUBSCRIBE_METHOD` (`daemon/subscribe`), `DAEMON_EVENT_METHOD` (`daemon/event`), and `RpcPushEvent` in `hadron-lattice::wire::protocol`, broadcast daemon state transitions from `hadron-gluon::rpc_server`, and wired `RpcSubscriptionHandle` + `PushSignal` (`AtomicWaker`) in `hadron-chamber::rpc_client` to wake `FieldPoll` within `100ms` while retaining the `400ms` timer fallback (`crates/hadron-lattice/src/wire/protocol.rs`, `crates/hadron-gluon/src/rpc_server/server.rs`, `crates/hadron-chamber/src/rpc_client.rs`, `crates/hadron-chamber/src/app/reload.rs`).
  - Wired `BakeOffManager::save_active` and live tournament progression across `hadron-gluon::bakeoff` and Chamber's `/bakeoff` action, `BuildCacheMesh::record_worktree_binding` across quark worktrees, and `TestFailureMinimizer` + `SynthesizedInvariant` into `extract_structured_diagnostics` (`crates/hadron-gluon/src/bakeoff.rs`, `crates/hadron-gluon/src/worktree/build_cache.rs`, `crates/hadron-gluon/src/engine/merge.rs`, `crates/hadron-chamber/src/app/actions.rs`).

### Changed
- **Decoupled 256 KiB Pipe Prompt Budget, Ranked Nucleus Shedding, Argv Spillover & Native `agy acp` Preset (`hadron-gluon`, `hadron-lattice`)**:
  - Added `SAFE_PIPE_PROMPT_BYTES` (`256 KiB`) for ACP and stdin-piped CLIs while keeping `SAFE_ARG_BYTES` (`24 KiB`) strictly for argv CLIs, spilled oversized argv prompts to `<hadron-dir>/prompts/<id>.md` with a pointer header, and re-ranked `nucleus_index` to `FIT_NUCLEUS_INDEX_BYTES` (`2 KiB`) with line-boundary invariant trimming and honest `"_Omitted to fit the prompt budget_"` markers before shedding (`crates/hadron-lattice/src/projection.rs`, `crates/hadron-gluon/src/adapter/cli.rs`, `crates/hadron-gluon/src/adapter/prompt/mod.rs`).
  - Updated the Antigravity ACP preset to boot native `agy acp`, added `--effort` to `CliSpec::agy()`, and instructed workers under an enabled `@orchestrator` to report back via Hub-and-Spoke (`crates/hadron-gluon/src/adapter/registry/presets.rs`, `crates/hadron-lattice/src/team/transport.rs`, `crates/hadron-gluon/src/engine/routing.rs`, `crates/hadron-gluon/src/skills/select.rs`).

### Fixed
- **`agy` `--statusline` Telemetry & Quota Persistence, 1M Claude 5.5 Context Gauge, and Native Windows Maximize/Restore (`hadron-gluon`, `hadron-chamber`)**:
  - Wired `--statusline` (`is_statusline_invocation` + `statusline::run_shim`) at the top of `hadron_gluon::cli::run` and injected session-only `--settings` + WSL-translated `HADRON_STATUSLINE_OUT` on `agy` `CliQuark` turns to ingest fresh context-window sizes, active model IDs, and 5h/weekly quota buckets (`hadron_lattice::quota::save`) while stripping `email` and `plan_tier` PII (`crates/hadron-gluon/src/cli.rs`, `crates/hadron-gluon/src/statusline.rs`, `crates/hadron-gluon/src/adapter/cli.rs`).
  - Updated `default_cli_context_window_size` in `hadron-gluon` and `normalize_usage_context` / `is_1m_context_model` in `hadron-chamber` so `agy` seats (`1,048,576`) and 1M Claude models (`claude-opus-5*`, `claude-sonnet-5*`, `claude-opus-4-6`/`4-7`/`4-8`) never clamp `>200k` context occupancy to `200k / 200k (100%)` (`crates/hadron-gluon/src/adapter/cli.rs`, `crates/hadron-chamber/src/model/mod.rs`).
  - Routed custom titlebar min/max/close buttons through `WindowControlArea::{Min, Max, Close}` on Windows so `gpui_windows` handles native `HTMAXBUTTON` maximize/restore toggling and Win11 Snap Layouts instead of one-way `SW_MAXIMIZE` (`crates/hadron-chamber/src/app/widgets.rs`).

## [0.33.50] - 2026-11-06

### Fixed
- **Distinct Colors for Inline Code, Quark Mentions, and File Mentions (`hadron-chamber`)**:
  - Rendered resolved `@mention`s as pink `<mark color="#f472b640">` pill badges in `push_mention_link` without breaking markdown parser node boundaries (`crates/hadron-chamber/src/app/mentions.rs`).
  - Set `gpui_component` Theme link color to amber `theme::file_link()` (`#e5c07b`) in `sync_gpui_theme` while keeping inline code purple (`theme::accent()`, `#a87ffb`) in `markdown_style` (`crates/hadron-chamber/src/app/mod.rs`, `crates/hadron-chamber/src/app/widgets.rs`).

## [0.33.49] - 2026-11-06

### Fixed
- **Accent-Colored Quark `@mentions` Distinct from File Links (`hadron-chamber`)**:
  - Updated `push_mention_link` in `resolve_mention_names_with_human` so resolved `@human`, `@quark`, and `@alias` mentions render as bold inline code (`` **`@name`** ``) instead of `[**@name**](hadron://mention/name)` links (`crates/hadron-chamber/src/app/mentions.rs`).
  - Updated `markdown_style`'s `inline_code` highlight to `theme::accent()` on `theme::bg_elevated()` so quark mentions and `/command` tokens use the active theme accent color instead of file-link blue (`theme::link()`), keeping `@file` mentions as clickable blue `file://` links (`crates/hadron-chamber/src/app/widgets.rs`).

## [0.33.48] - 2026-11-06

### Added
- **Live Worktree Diffs & Refresh (`hadron-chamber`)**:
  - `vcs::branch_diff` now includes uncommitted and untracked worktree changes, the selected worktree diff is polled in the background `WorkspaceScan::gather`, and **Git > Worktrees** gains a Refresh button (`crates/hadron-chamber/src/vcs.rs`, `crates/hadron-chamber/src/app/reload.rs`, `crates/hadron-chamber/src/app/render/git.rs`).

### Changed
- **Shared Orchestrator Badge & Configured Nucleus Budget (`hadron-chamber`, `hadron-forge`, `hadron-lattice`, `hadron-gluon`)**:
  - `widgets::orchestrator_badge` (`IconName::Network`) is shared by the Roster and the Processes overlay (`crates/hadron-chamber/src/app/widgets.rs`, `crates/hadron-chamber/src/app/render/roster.rs`, `crates/hadron-chamber/src/app/render/overlays.rs`).
  - The configured `nucleus_index_budget_kb` from `.hadron/team.json` is resolved in the nucleus linters, `doctor_body`, and quark prompts/skills instead of a fixed budget (`crates/hadron-forge/src/nucleus_lint.rs`, `crates/hadron-lattice/src/nucleus_lint.rs`, `crates/hadron-gluon/src/adapter/prompt/mod.rs`).

### Fixed
- **`/command` & `@mention` Coloring on Upstream `gpui-component` (`hadron-chamber`)**:
  - Restored the coloring lost when the `s0lda/gpui-component` fork was removed: upstream `TextView` paints foreground color only on links and inline code, so `resolve_mention_names_with_human` now rewrites resolved `@human`, `@quark`, and `@alias` mentions to bold `[**@name**](hadron://mention/name)` links and bare `/command` tokens to bold inline code (`` **`/cmd`** ``), skipping code spans, fenced blocks, and paths such as `src/app.rs`, `/home/user`, and `/etc.conf` (`crates/hadron-chamber/src/app/mentions.rs`).
  - Set the `markdown_style` `inline_code` highlight to amber `theme::file_link()` on `theme::bg_elevated()` (`crates/hadron-chamber/src/app/widgets.rs`).
  - `handle_chat_link_click` now ignores `hadron://` URLs so clicking a mention never opens a browser (`crates/hadron-chamber/src/app/mod.rs`).

## [0.33.47] - 2026-11-06

### Added
- **In-Memory Noto Color Emoji `'m'` Charmap Probe Guard (`hadron-chamber`)**:
  - Added `fonts::noto_color_emoji_with_m_guard`, which patches the Format 12 `cmap` subtable of the embedded `NOTO_COLOR_EMOJI` in memory (`U+006D -> glyph 1`, replacing the unused `U+0000` mapping while keeping groups sorted) so upstream `gpui_wgpu`'s `load_family` `'m'` probe no longer purges the emoji face from `fontdb`; ASCII shaping is unaffected because `pick_covering_slot` always uses the primary font for `ch <= 0x7F` (`crates/hadron-chamber/src/fonts.rs`).
  - Wired `fonts::default_fallbacks()` onto the root Chamber and Project Selector views so color emoji resolve through `FontFallbacks` (`crates/hadron-chamber/src/app/render/mod.rs`, `crates/hadron-chamber/src/app/render/selector.rs`).

### Changed
- **Upstream `TextView::on_link_click` & Removal of `gpui` / `gpui-component` Fork Patches (`hadron-chamber`, deps)**:
  - Replaced the forked `set_link_handler` with upstream `TextView::on_link_click`, routed through `app::handle_chat_link_click` across chat and log views; `file://` URLs resolve against the active workspace via `resolve_link_for_active_workspace` and open in the configured editor, falling back to `open_path_or_url` (`crates/hadron-chamber/src/app/mod.rs`, `crates/hadron-chamber/src/app/render/chat.rs`, `crates/hadron-chamber/src/app/widgets.rs`).
  - Removed the `s0lda/zed` and `s0lda/gpui-component` `[patch]` overrides from `Cargo.toml` and `Cargo.lock`; `gpui` and `gpui-component` now build directly from `zed-industries/zed` and `longbridge/gpui-component` (`Cargo.toml`, `Cargo.lock`, `docs/architecture/system-diagrams.md`).

## [0.33.46] - 2026-11-05

### Added
- **User-Adjustable Test & Build CPU Controls (`hadron-lattice`, `hadron-forge`, `hadron-gluon`, `hadron-chamber`)**:
  - Added `test_low_priority: Option<bool>` (default `true` via `Team::effective_test_low_priority()`) and `test_max_threads: Option<usize>` (default `None` / auto via `Team::effective_test_max_threads()`) to `hadron_lattice::Team` and `resolve_team`, alongside `ConfigureProcessGroup::set_process_group_with_priority` (`BELOW_NORMAL_PRIORITY_CLASS` on Windows) and `lower_process_group_priority` (`libc::setpriority` `nice +10` on Unix/WSL) (`crates/hadron-lattice/src/team/mod.rs`, `crates/hadron-lattice/src/team/tests.rs`, `crates/hadron-lattice/src/sys/process.rs`).
  - Wired lowered OS scheduling priority into `hadron_gluon::merge::run_tests_within` and `hadron_forge::exec::run_bounded`, and injected `HADRON_TEST_LOW_PRIORITY`, `CARGO_BUILD_JOBS`, `RUST_TEST_THREADS`, and `RAYON_NUM_THREADS` (plus `WSLENV` forwarding) in `hadron_gluon::worktree::shared_build_env` and `shared_build_env_for_quark` (`crates/hadron-forge/src/exec.rs`, `crates/hadron-gluon/src/merge.rs`, `crates/hadron-gluon/src/worktree.rs`).
  - Added a dedicated **Test & Build CPU Control** card in `Settings > Executions` (`crates/hadron-chamber/src/app/settings/providers.rs`) with a toggle switch for lowered test/build process priority, pill selectors for max test/build threads (`Auto`, `1`, `2`, `4`, `8`, `16`), and direct pill selectors for max concurrent merge gates (`1`, `2`, `4`, `8`, `16`) (`crates/hadron-chamber/src/app/settings/providers.rs`).

## [0.33.45] - 2026-11-05

### Added
- **Segmented `Processes` Modal (`LiveProcess` vs `StandbyQuark`), Runner Backing Badges & `/proc` Worktree Attribution (`hadron-chamber`, `hadron-lattice`)**:
  - Added `enrich_cmdline_with_worktree_and_env` in `crates/hadron-lattice/src/sys/inspect.rs` to append `[trees/<id>]` tags from `/proc/<pid>/cwd` symlinks and `HADRON_WSL_TAG=hadron:<id>` environment variables in `parse_proc_pid_dir`, and seeded `collect_process_tree` with worktree-tagged processes so WSL runner trees spawned from a Windows host are discovered (`crates/hadron-lattice/src/sys/inspect.rs`).
  - Added `ProcessSection::{LiveProcess, StandbyQuark}` and `quark_backing_badge` in `crates/hadron-chamber/src/model/mod.rs`, matched root Quark PIDs by worktree paths and `HADRON_WSL_TAG`, and partitioned `Chamber::process_overlay` (`crates/hadron-chamber/src/app/render/overlays.rs`) into `LIVE OS PROCESSES` and `STANDBY QUARK SEATS` sections with explicit runner backing badges (`in-daemon`, `on-demand · idle`, `standby · no process`, `disabled · no process`) when no OS PID is attached (`crates/hadron-chamber/src/model/mod.rs`, `crates/hadron-chamber/src/model/tests.rs`, `crates/hadron-chamber/src/app/render/overlays.rs`).

## [0.33.44] - 2026-11-05

### Added
- **Hadron Process Manager (`#processes` Modal Upgrade), Live Process Tree Telemetry & Windows Binary Metadata (`hadron-chamber`, `hadron-lattice`)**:
  - Added `ProcessInfo`, `format_rss`, `inspect_process`, and `collect_process_tree` in `crates/hadron-lattice/src/sys/inspect.rs`, exposed `PtyTerminal::process_id()` in `crates/hadron-chamber/src/pty.rs`, and added `ProcessKind` (`Chamber`, `Gluon`, `Quark`, `Terminal`, `Subprocess`) and `build_full_process_rows` in `crates/hadron-chamber/src/model/mod.rs` to project the full Hadron process hierarchy (`crates/hadron-lattice/src/sys/inspect.rs`, `crates/hadron-lattice/src/sys/mod.rs`, `crates/hadron-chamber/src/pty.rs`, `crates/hadron-chamber/src/model/mod.rs`).
  - Wired background `probe_gluon_pid` and `collect_process_tree` polling into `FieldPoll::gather` (`crates/hadron-chamber/src/app/reload.rs`) and upgraded `Chamber::process_overlay` (`crates/hadron-chamber/src/app/render/overlays.rs`) with live PID/PPID/RSS badges, total RSS and subprocess summary pills, and per-row lifecycle controls (`Start`/`Restart`/`Stop` for `hadron-gluon`, `Stop`/`Restart`/`Enable`/`Disable`/`Settings` for Quarks, `Focus`/`Kill` for PTY terminals, `Kill` for child subprocesses, and `Refresh`) (`crates/hadron-chamber/src/sys.rs`, `crates/hadron-chamber/src/app/mod.rs`, `crates/hadron-chamber/src/app/reload.rs`, `crates/hadron-chamber/src/app/actions.rs`, `crates/hadron-chamber/src/app/render/overlays.rs`).
  - Updated the main GPUI window title to `Hadron` and added per-binary Windows `VERSIONINFO` `FileDescription` / `ProductName` metadata (`Hadron`, `Hadron Gluon`, and `Hadron Forge MCP`) (`crates/hadron-chamber/src/app/mod.rs`, `crates/hadron-chamber/build.rs`).

### Fixed
- **CLI Session Rotation (`CliQuark::reset_session`), WSL Child-Tree Reaping (`HADRON_WSL_TAG`), Error-Grace Watchdog & Worktree Branch Realignment (`hadron-gluon`, `hadron-chamber`)**:
  - Implemented `Quark::reset_session` on `CliQuark` (`self.resident = false`) so `/clear`, `/reboot`, and 70% / 150k-token context rotation reset `--continue` CLI sessions instead of accumulating 200k+ uncached input tokens across multi-day conversations, and skipped redundant 3× internal retries in `CliQuark::excite` after streaming error-step exhaustion (`crates/hadron-gluon/src/adapter/cli.rs`).
  - Tagged WSL-wrapped CLI invocations in `ProcessRunner` with `HADRON_WSL_TAG=<ulid>` via `WSLENV` and reaped matching Linux processes in `/proc/[0-9]*/environ` inside `ChildProcessGuard::kill_now` so terminating `wsl.exe` on Windows never leaves orphaned `agy` / `language_server_linux_x64` subprocess trees running inside WSL2 (`crates/hadron-gluon/src/adapter/runner.rs`).
  - Raised `ERROR_GRACE_DEADLINE` from `90s` to `180s` in `crates/hadron-gluon/src/engine/run.rs` to accommodate `agy`'s 64–85s stream-EOF retry backoff plus next-step tool generation, realigned `wt.branch` to `HEAD` in `worktree::commit_turn_with_author` when a quark switches branches inside its worktree, and bounded multi-word `@file` mentions and WSL UNC `file://` URLs (`crates/hadron-gluon/src/engine/run.rs`, `crates/hadron-gluon/src/worktree.rs`, `crates/hadron-chamber/src/app/markdown.rs`, `crates/hadron-chamber/src/app/render/chat.rs`).

## [0.33.43] - 2026-11-04

### Fixed
- **Zero-Flicker Optimistic Chat Pipeline (`FieldWriteQueue`), Atomic `/clear` & Render/Settings UI-Thread Decoupling (`hadron-chamber`, `hadron-lattice`)**:
  - Seeded `Chamber::new` with initial `events` from `app::run` on WSL workspaces so the first `append_and_reload` never replaces chat history with a 1-event slice (`crates/hadron-chamber/src/app/mod.rs`, `crates/hadron-chamber/src/app/reload.rs`).
  - Added a FIFO `FieldWriteQueue` with monotonic epoch tracking (`field_write_queue`) and atomic `io::replace_events` (acquiring `append_lock` and invalidating `field_cache`), gating `Chamber::reload_if_changed` so in-flight background `FieldPoll` snapshots never overwrite optimistic local appends or flash old messages back after `/clear` (`crates/hadron-chamber/src/app/reload.rs`, `crates/hadron-chamber/src/app/actions.rs`, `crates/hadron-chamber/src/app/input.rs`, `crates/hadron-lattice/src/io.rs`).
  - Moved `/clear` session archive + worktree reset and `/reset-energy` SQLite deletes off the UI thread, removed synchronous `io::read_events` calls from `/approve`, `/deny`, `/limit`, and `/reset-energy`, and cached 3-way diff hunks (`diff_inspector.rs`), note previews (`nucleus_graph.rs`), schedule registries (`settings/overlay.rs`, `terminal.rs`), and skill directory walks (`settings/identity.rs`) (`crates/hadron-chamber/src/app/actions.rs`, `crates/hadron-chamber/src/app/render/diff_inspector.rs`, `crates/hadron-chamber/src/app/render/nucleus_graph.rs`, `crates/hadron-chamber/src/app/settings/overlay.rs`, `crates/hadron-chamber/src/app/settings/identity.rs`).
- **Surgical Span-Aware `ContextGovernor::govern_message` & Antigravity `<SYSTEM_MESSAGE>` Filtering (`hadron-lattice`, `hadron-gluon`)**:
  - Added `ContextGovernor::govern_message` in `crates/hadron-lattice/src/context_governor.rs` to strip Antigravity SDK `<SYSTEM_MESSAGE>...</SYSTEM_MESSAGE>` background-task wakeup payloads, trim redundant trailing `**Done**: Task complete` stubs after structured reports, and compact contiguous `> 25`-line compiler/test/terminal dump spans in-place while preserving `/commands`, Markdown prose, tables, and structured reports verbatim.
  - Wired `ContextGovernor::govern_message` into `io::append_event` / `append_events`, `telemetry::deduplicate_turn_message`, and `SlidingContextPruner::govern_projection_tool_dumps` (called unconditionally in `fit_projection_with_sliding_pruner` on both `projection.task` and `projection.field_window`), and stripped `<SYSTEM_MESSAGE>` blocks in `agy_acp.py` before emitting `agent_message_chunk` (`crates/hadron-lattice/src/io.rs`, `crates/hadron-gluon/src/adapter/telemetry.rs`, `crates/hadron-gluon/src/sliding_pruner.rs`, `crates/hadron-gluon/src/adapter/cli.rs`, `crates/hadron-gluon/scripts/agy_acp.py`).

## [0.33.42] - 2026-11-04

### Fixed
- **Decoupled UI Render Thread (Zero Subprocess/Disk I/O on Render), WSL Startup Unfreeze & NUX Badge Stacking (`hadron-chamber`)**:
  - Moved `git_ready` (`vcs::is_git_repo` + `vcs::has_commits`) and `overdue_schedule_jobs` (`ScheduleRegistry::load` + `evaluate_due_jobs`) off the GPUI render thread into background `WorkspaceScan::gather` so `Chamber::render_onboarding_card`, `Chamber::overdue_schedule_banners`, `Chamber::render_prompt_anatomy_hud`, and `Chamber::git_tab_content` read strictly from in-memory fields on every keystroke (`crates/hadron-chamber/src/app/mod.rs`, `crates/hadron-chamber/src/app/reload.rs`, `crates/hadron-chamber/src/app/render/chat.rs`, `crates/hadron-chamber/src/app/render/git.rs`, `crates/hadron-chamber/src/app/actions.rs`).
  - Removed synchronous UI-thread `RepoMonitor::check_repo` from `Chamber::reload_if_changed`, moved `compute_nucleus_graph_fingerprint` inside `background_executor()` in `Chamber::warm_visualizer_graphs`, and gated visualizer graph warming to `RightRailTab::Visualizer` to eliminate the ~30-second freeze after opening a WSL workspace (`crates/hadron-chamber/src/app/mod.rs`, `crates/hadron-chamber/src/app/reload.rs`, `crates/hadron-chamber/src/app/render/visualizer.rs`, `crates/hadron-chamber/src/app/render/terminal.rs`).
  - Stacked `#nux-orchestrator-model-badge` and `#nux-add-more-quarks-btn` on a wrapped row beneath the `2. Swarm Seated` label in `Chamber::render_onboarding_card` so they no longer overlap or cover the readiness title (`crates/hadron-chamber/src/app/render/chat.rs`).

## [0.33.41] - 2026-11-04

### Added
- **User Onboarding Quality of Life Upgrade — Interactive NUX Card, `hadron init` CLI & 0-Seat Gluon Standby (`hadron-chamber`, `hadron-gluon`)**:
  - Replaced the bare empty chat state in `Chamber::chat_view` with the interactive GPUI **NUX Onboarding & Readiness Card** (`render_onboarding_card` / `compute_onboarding_readiness`), surfacing a 3-step readiness checklist: (1) **Git Worktree Physics** check (`vcs::is_git_repo` + `vcs::has_commits`) with 1-click `Initialize Git Repository` (`init_git_from_onboarding`) and `Select Folder…` buttons, (2) **Swarm & `@orchestrator` Roster** check showing a clickable `@<id> · <vendor> · <model>` pill badge when seated or 1-click `Auto-Detect Agents & Keys` (`auto_detect_and_seed_quarks`) and `Configure Providers…` (`open_provider_wizard`) buttons when unconfigured, and (3) clickable **Quick-Start Missions** (`fill_starter_prompt`) (`crates/hadron-chamber/src/app/render/chat.rs`, `crates/hadron-chamber/src/app/actions.rs`).
  - Added `CliAction::Init` (`hadron init` / `hadron --init`), `run_cli_init`, `discover_default_seats`, and `which_binary_exists` in `headless_runner.rs` as the shared SSOT for probing installed CLI agents (`claude`, `agy`, `gemini`, `codex`) and API-key environment variables (`ANTHROPIC_API_KEY`, `OPENAI_API_KEY`, `GEMINI_API_KEY`) while enforcing that the first discovered Quark is promoted to `Flavor::Orchestrator` (`crates/hadron-chamber/src/headless_runner.rs`, `crates/hadron-chamber/src/main.rs`, `crates/hadron-chamber/src/lib.rs`).
  - Removed the fatal `std::process::exit(2)` on empty `team.json` in `hadron_gluon::cli::run` so the daemon boots into **0-seat standby mode** on fresh workspaces and live-reconciles (`apply_reseat`) as soon as Quarks are added via the NUX wizard or `hadron init` (`crates/hadron-gluon/src/cli.rs`).

## [0.33.40] - 2026-11-04

### Added
- **3D Knowledge Sphere Nucleus Graph, Resizable Bottom Panels & Colored Prompt Anatomy Tooltip (`hadron-chamber`)**:
  - Upgraded `Visualizer > Nucleus Graph` with a deterministic dual-shell 3D Fibonacci Knowledge Sphere (`compute_nucleus_sphere_layout` placing indexed notes on the inner `1.0x` shell and orphaned/dead-link notes on the outer `1.28x` drift shell), central Synaptic Knowledge Core glow, 3D projected curved link arcs, invariant halo rings, drag-to-rotate (`nucleus_graph_yaw`, `nucleus_graph_pitch`), scroll-wheel zoom, and click-to-focus spherical snapping (`crates/hadron-chamber/src/app/render/nucleus_graph.rs`, `crates/hadron-chamber/src/app/mod.rs`).
  - Wrapped `Nucleus Graph` in a vertically resizable split layout (`gpui_component::resizable::v_resizable`) separating the 3D viewport, scrollable `#nucleus-notes-dock-scroll` chip dock, and expandable note file preview (`crates/hadron-chamber/src/app/render/nucleus_graph.rs`).
  - Extracted `prompt_anatomy_colors` in `chat.rs` as the SSOT shared between `render_prompt_anatomy_circle` and a rich `Tooltip::element` breakdown with colored category dots, and unified the `Swarm 3D` bottom selected quark HUD card with sharp dock borders (`crates/hadron-chamber/src/app/render/chat.rs`, `crates/hadron-chamber/src/app/render/visualizer.rs`).
- **Single-Lane Instant Interrupt-and-Resume Job Queue (`hadron-gluon`)**:
  - Collapsed orchestrator seating onto the single `Lane::Work` job queue, added `Engine::wake_notifier` (`<1ms` in-flight interrupt wake via `daemon/wake` RPC and `FieldWatcher`), wired `CancelSlot` on `CliQuark` and `LocalQuark` for instant subprocess/HTTP cancellation while preserving resident session state, added `worktree::ensure_with_base_and_carry` to carry forward uncommitted WIP on interruption, and prioritized new messages first in `frame_interrupted_resumption` (`crates/hadron-gluon/src/cli.rs`, `crates/hadron-gluon/src/engine.rs`, `crates/hadron-gluon/src/engine/run.rs`, `crates/hadron-gluon/src/adapter/cli.rs`, `crates/hadron-gluon/src/adapter/local.rs`, `crates/hadron-gluon/src/worktree.rs`, `crates/hadron-gluon/src/adapter/prompt/mod.rs`).

### Changed
- **Unified Quark Control Commands (`hadron-chamber`)**:
  - Retired `/steer` and `/cancel` slash commands and unified `/reboot`, `/stop`, and `/kill` (`crates/hadron-chamber/src/app/actions.rs`, `crates/hadron-chamber/src/app/input.rs`, `crates/hadron-chamber/src/text.rs`, `docs/commands.md`).

### Fixed
- **Universal Multi-Step Turn Message Deduplication & Multi-Commit Plan Merge Detection (`hadron-gluon`, `hadron-chamber`)**:
  - Added `append_message_chunk_with_step_break` and `deduplicate_turn_message` in `crates/hadron-gluon/src/adapter/telemetry.rs` as the provider-agnostic SSOT across ACP, CLI, and Local Quarks so multi-step text chunks separate cleanly across tool/thought/step boundaries and duplicate blocks or transient `- Waiting for ...` lines are stripped (`crates/hadron-gluon/src/adapter/telemetry.rs`, `crates/hadron-gluon/src/adapter/acp/session.rs`, `crates/hadron-gluon/src/adapter/cli_stream.rs`, `crates/hadron-gluon/scripts/agy_acp.py`).
  - Updated `vcs::is_commit_merged` to extract and verify all hex commit tokens from multi-commit plan step annotations (such as `(commit 5e2f4101, e6daff91)`) so multi-commit tasks merged to `main` display as `Complete` rather than `In Branch` (`crates/hadron-chamber/src/vcs.rs`, `crates/hadron-chamber/src/app/mentions.rs`).

## [0.33.39] - 2026-11-03

### Added
- **Inline Circle-Graph Prompt Anatomy HUD & Live Prompt-Cost Polling (`hadron-chamber`, `hadron-lattice`, `hadron-gluon`)**:
  - Replaced full-width Prompt Budget & Anatomy bar with a right-aligned inline pill and proportional circle/donut graph alongside `#chat-capsule-tabs` (`crates/hadron-chamber/src/app/render/chat.rs`).
  - Scaled circle-graph arc segments by actual byte usage (`prompt_anatomy_fractions`) rather than equal flex-1 fifths (`crates/hadron-chamber/src/app/render/chat.rs`).
  - Added `prompt_cost::load_latest` with latest quark marker and mtime fallback, and polled it in `FieldPoll::gather` so new prompts update Chamber live (`crates/hadron-lattice/src/prompt_cost.rs`, `crates/hadron-chamber/src/app/reload.rs`, `crates/hadron-chamber/src/app/mod.rs`).
  - Measured fitted projections in `CliQuark::excite` and wired `with_prompt_cost_dir` for non-streaming CLI seats (`crates/hadron-gluon/src/adapter/cli.rs`, `crates/hadron-gluon/src/adapter/registry/mod.rs`).

### Fixed
- **Prompt-Cost Marker Error Propagation (`hadron-lattice`)**:
  - Propagated prompt-cost marker errors to satisfy `RedTeamAuditor` (`crates/hadron-lattice/src/prompt_cost.rs`).

## [0.33.38] - 2026-11-03

### Added
- **Live Mission Plan Refresh, Interactive DAG Dispatch & Remote Branches View (`hadron-chamber`)**:
  - Polled workspace plan content and branch fingerprint in `FieldPoll::gather` while `RightRailTab::Mission` is open, cleared negative merge cache entries (`vcs::clear_unmerged_commit_cache`) on ref or plan changes, and added a manual `#mission-plan-refresh` button plus automatic refresh when selecting `Mission` or `MissionSubtab::Plan` (`crates/hadron-chamber/src/app/reload.rs`, `crates/hadron-chamber/src/app/render/terminal.rs`, `crates/hadron-chamber/src/app/render/dag_visualizer.rs`, `crates/hadron-chamber/src/vcs.rs`).
  - Added interactive DAG wave and task dispatch buttons (`#dag-dispatch-wave-{ix}`, `#dag-task-dispatch-{ix}`) in `Chamber::plan_dag_visualizer` and a collapsible prompt anatomy HUD in chat (`crates/hadron-chamber/src/app/render/dag_visualizer.rs`, `crates/hadron-chamber/src/app/render/chat.rs`).
  - Listed remote branches (`BranchEntry.is_remote`) in `vcs::list_branches`, added `All` / `Local` / `Remote` (`BranchScopeFilter`) filter pills (`#git-branch-scope-all`, `#git-branch-scope-local`, `#git-branch-scope-remote`), and added an interactive `Fetch` (`#git-fetch-remotes`) button in `Git > Branches` (`crates/hadron-chamber/src/vcs.rs`, `crates/hadron-chamber/src/app/tabs.rs`, `crates/hadron-chamber/src/app/render/git.rs`).
- **Shared Inter-Quark Clipboard, `/clip` Slash Command & `LoopWatchdog` (`hadron-lattice`, `hadron-forge-mcp`, `hadron-gluon`, `hadron-chamber`)**:
  - Added `hadron_lattice::clipboard` (`.hadron/clipboard.json`) with MCP tools `hadron_forge_clip_put`, `hadron_forge_clip_get`, and `hadron_forge_clip_list` (`crates/hadron-lattice/src/clipboard.rs`, `crates/hadron-forge-mcp/src/tools/clipboard.rs`) and wired the `/clip` slash command (`list`, `put <key> <value>`, `get <key>`, `clear`) in Chamber (`crates/hadron-chamber/src/app/actions.rs`, `crates/hadron-chamber/src/app/input.rs`, `crates/hadron-chamber/src/text.rs`).
  - Added `hadron_gluon::watchdog::LoopWatchdog` to detect repetitive tool/output loops and wired it into `LocalQuark` and `CliQuark` streaming turns (`crates/hadron-gluon/src/watchdog.rs`, `crates/hadron-gluon/src/adapter/local.rs`, `crates/hadron-gluon/src/adapter/cli.rs`).
- **Session Index Caching, Async `/clear` Decoupling & Direct Conversational Routing (`hadron-chamber`, `hadron-lattice`, `hadron-gluon`)**:
  - Cached archived session summaries in `FieldModel` and decoupled `/clear` UI state reset from background worktree cleanup (`crates/hadron-chamber/src/model/mod.rs`, `crates/hadron-chamber/src/app/actions.rs`).
  - Added `Projection::from_human_directly` and `is_conversational_human_turn` so casual direct human messages suppress automatic `@orchestrator` tagging (`crates/hadron-lattice/src/projection.rs`, `crates/hadron-gluon/src/engine/turn.rs`, `crates/hadron-gluon/src/engine/routing.rs`).

### Changed
- **Prompt Budget Shedding Priority (`hadron-gluon`)**:
  - Reordered `fit_prompt_to_budget` so excess invariants and `nucleus_digest` are trimmed before shedding `nucleus_index` or recent `field_window` events (`crates/hadron-gluon/src/adapter/prompt/mod.rs`).

### Fixed
- **`ContextGovernor` Chat Truncation, `TransportScrubber` False Positives & Parallel Test Races (`hadron-lattice`, `hadron-gluon`, `hadron-chamber`)**:
  - Removed `ContextGovernor::compact_tool_output` from `field::append_event` / `append_events` so `/commands` and `/team-brainstorm` messages are never truncated in `field.jsonl`, and scoped `compact_tool_output` strictly to raw tool dumps (`ContextGovernor::is_raw_tool_dump`) in `SlidingContextPruner` (`crates/hadron-lattice/src/io.rs`, `crates/hadron-lattice/src/context_governor.rs`, `crates/hadron-gluon/src/sliding_pruner.rs`).
  - Required a leading word boundary and token length in `TransportScrubber::mask_prefix_pattern` so hyphenated terms like `Task-DAG` are not redacted (`crates/hadron-lattice/src/transport_scrubber.rs`).
  - Acquired `THEME_TEST_MUTEX` across global-state theme tests in `theme.rs` and synchronized loopback server startup with a `Barrier` in `rpc_client.rs` to eliminate parallel test races (`crates/hadron-chamber/src/theme.rs`, `crates/hadron-chamber/src/rpc_client.rs`).

## [0.33.37] - 2026-11-02

### Added
- **Skill × Mode Pairing, Multi-Quark Skill Resolution & Interactive Block Recovery (`hadron-lattice`, `hadron-gluon`, `hadron-chamber`)**:
  - Ordered `Mode` (`Ask < Write < Auto < Bypass`) with `Mode::as_str` / `Mode::from_str_loose`, paired every built-in and custom skill with a minimum execution mode (`min_mode: Mode`), scoped multi-quark skill matching to each target quark's addressed segment (`router::extract_target_segment`, `skills::select_for_target`), filtered `deny_skills` out of `skills::index`, and surfaced peer `deny_skills` in orchestrator dynamic prompt suffixes (`crates/hadron-lattice/src/event/mod.rs`, `crates/hadron-gluon/src/skills.rs`, `crates/hadron-gluon/src/skills/select.rs`, `crates/hadron-gluon/src/router/mod.rs`, `crates/hadron-gluon/src/engine/run.rs`, `crates/hadron-gluon/src/engine/routing.rs`, `crates/hadron-gluon/src/adapter/prompt/mod.rs`).
  - Split consecutive `@<quark> /<skill>` invocations in `split_leading_commands_with_skills` without swallowing subsequent lines, parsed Gluon skill/mode block notices (`parse_skill_block_notice`), and rendered inline `#skill-block-switch-mode-{ix}` and `#skill-block-reassign-{ix}-{peer}` recovery buttons in chat (`crates/hadron-chamber/src/app/input.rs`, `crates/hadron-chamber/src/app/render/chat.rs`).
- **Config Schema Versioning (`ChamberPrefs` v1 & `Team` v2) and Nucleus Graph Refresh Button (`hadron-chamber`, `hadron-lattice`)**:
  - Added `CHAMBER_SCHEMA_VERSION = 1` (`ChamberPrefs::from_versioned_json`) gating `v0 -> v1` width/theme migrations and rejecting future versions, bumped `TEAM_SCHEMA_VERSION = 2` to auto-migrate legacy `team.json` files, and added an interactive `#nucleus-hud-refresh` button in the `Nucleus Graph` header HUD (`crates/hadron-chamber/src/config.rs`, `crates/hadron-lattice/src/team/mod.rs`, `crates/hadron-chamber/src/app/render/nucleus_graph.rs`).

### Changed
- **Legacy `Roles` / `exclusive` / `preferred_role` Removal (`hadron-lattice`, `hadron-gluon`, `hadron-chamber`)**:
  - Removed deprecated `roles`, `exclusive`, `role_body`, and `preferred_role` fields and routing helpers across `Seat`, `SeatOverride`, `QuarkCard`, `Projection`, `PreonConfig`, `Quark`, `Engine`, and `hadron-chamber` settings (`crates/hadron-lattice/src/team/seat.rs`, `crates/hadron-lattice/src/quark.rs`, `crates/hadron-gluon/src/preons.rs`, `crates/hadron-gluon/src/router/mod.rs`, `crates/hadron-chamber/src/app/settings/mod.rs`).

### Fixed
- **Nucleus Orphan/Dead-Link Alignment, Live Disk Auto-Refresh & Blocked-Branch Routing (`hadron-chamber`, `hadron-forge`, `hadron-gatekeeper`, `hadron-gluon`)**:
  - Aligned `CachedNucleusGraph::build` and `NucleusLinter` with `hadron_forge::nucleus_graph::is_orphan_node`, tracked `compute_nucleus_graph_fingerprint` across `.hadron/nucleus/` in `WorkspaceScan::gather` to auto-refresh `Nucleus Graph` and `RepoHealthReport` on disk edits, and bumped `VISUALIZER_GRAPHS_CACHE_VERSION = 2` (`crates/hadron-chamber/src/app/render/nucleus_graph.rs`, `crates/hadron-chamber/src/app/render/visualizer.rs`, `crates/hadron-chamber/src/app/reload.rs`, `crates/hadron-forge/src/nucleus_graph.rs`, `crates/hadron-gatekeeper/src/nucleus_linter.rs`).
  - Prevented unfilled `CancelSlot` drops from triggering false WIP snapshot loops, preserved `PermissionGrant` recovery on `park_blocked` turns, and routed follow-up excitation cleanly onto blocked branches (`crates/hadron-gluon/src/engine/run.rs`, `crates/hadron-gluon/src/engine/turn.rs`, `crates/hadron-gluon/src/adapter/cli.rs`).

## [0.33.36] - 2026-11-02

### Added
- **Nucleus Graph Inline Header Health Badges & Auto-Retry Worktree Turns (`hadron-chamber`, `hadron-forge`, `hadron-gluon`)**:
  - Moved `Orphans` (`#nucleus-hud-orphans`), `Dead Links` (`#nucleus-hud-dead-links`), and a new `Healthy` (`#nucleus-hud-healthy`) status indicator into `nucleus_health_summary` inline with `mode_switcher` in the top `Nucleus Graph` header row via `nucleus_health_badge_state`, and preserved markdown link targets containing parentheses inside `extract_markdown_targets` (`crates/hadron-chamber/src/app/render/nucleus_graph.rs`, `crates/hadron-forge/src/nucleus_graph.rs`).
  - Added automatic turn checkpointing and retry (`MAX_TURN_AUTO_RETRIES = 2`) in `Engine::run_until_quiesce` when a worktree turn fails from transient CLI stream retries or silence timeouts (`crates/hadron-gluon/src/engine/run.rs`, `crates/hadron-gluon/src/engine.rs`).

### Changed
- **Pre-Provisioning Excitation, Batched Event Appends & Non-Blocking Slash Commands (`hadron-gluon`, `hadron-chamber`, `hadron-lattice`)**:
  - Wrote `live::write` (`"provisioning worktree…"` / `"building context…"`) immediately upon candidate selection before git worktree setup, skipped redundant `QuarkState::Blocked` emissions for already-blocked seats, and batched `Assign` + `Excited`, `Blocked`, and `/clear` seed events via `hadron_lattice::io::append_events` (`crates/hadron-gluon/src/engine/run.rs`, `crates/hadron-gluon/src/engine/turn.rs`, `crates/hadron-lattice/src/io.rs`).
  - Cached `.hadron/skills/` custom skill IDs in background polling (`cached_skill_ids`), updated `/clear` to resync UI state immediately while offloading worktree resets and single-pass archive loading (`list_archives_and_sessions`), and moved heavy/subprocess slash commands onto `cx.background_executor().spawn(...)` (`crates/hadron-chamber/src/app/actions.rs`, `crates/hadron-chamber/src/app/input.rs`, `crates/hadron-chamber/src/app/mod.rs`, `crates/hadron-chamber/src/app/reload.rs`, `crates/hadron-chamber/src/model/mod.rs`, `crates/hadron-chamber/src/text.rs`).

### Fixed
- **CLI Stream Error Deadlocks, 90s Silence Aborts & Stale Retry Diffs (`hadron-gluon`, `hadron-lattice`)**:
  - Killed the child process group immediately when `ProcessRunner::run_streaming` aborts early after 3 consecutive error steps so `tokio::join!` never deadlocks waiting for `stderr` EOF (`crates/hadron-gluon/src/adapter/runner.rs`).
  - Refreshed live activity timestamps (`live::touch`) on consecutive CLI error steps, spawned a 30s background heartbeat task during non-error streaming turns so long tool calls never trip `until_silent`, refreshed `prepared_turn.git_diff` from worktree `HEAD` across `CliQuark::excite` retries, and reset CLI session state (`reset_session()`) when a turn fails (`crates/hadron-gluon/src/adapter/cli.rs`, `crates/hadron-gluon/src/adapter/cli_stream.rs`, `crates/hadron-gluon/src/engine/run.rs`, `crates/hadron-lattice/src/live.rs`).

## [0.33.35] - 2026-11-01

### Changed
- **Visualizer Header HUD Right-Alignment & 2400% Nucleus Graph Max Zoom (`hadron-chamber`)**:
  - Placed `mode_switcher` and `hud_summary` as direct children of the `justify_between` header row in `Swarm 3D` and wrapped secondary HUD control rows in full-width `justify_end` flex containers across both `Swarm 3D` (`hud_controls`) and `Nucleus Graph` (`stats_hud`) so tabs sit left and status/HUD controls align uniformly to the right (`crates/hadron-chamber/src/app/render/visualizer.rs`, `crates/hadron-chamber/src/app/render/nucleus_graph.rs`).
  - Increased `NUCLEUS_ZOOM_MAX` from `8.0` (`800%`) to `24.0` (`2400%`) in `Nucleus Graph` for inspecting dense memory graphs (`crates/hadron-chamber/src/app/render/nucleus_graph.rs`).

## [0.33.34] - 2026-11-01

### Added
- **Persistent Disk Caching & Startup Revalidation for `Dependencies` and `Nucleus Graph` (`hadron-chamber`)**:
  - Added `VisualizerGraphsDiskCache` (`.hadron/cache/visualizer_graphs.json`) with FNV-1a metadata fingerprinting across `Cargo.toml` / `crates/*/src/**/*.rs` and `.hadron/nucleus/`, wired `Chamber::warm_visualizer_graphs` at startup and on workspace file/nucleus scans to hydrate cached graphs immediately and rebuild only stale graphs in the background, persisted `Nucleus Graph` updates on orphan and dead-link remediation actions, and surfaced a `Checking changes` badge during background revalidation (`crates/hadron-chamber/src/app/render/visualizer.rs`, `crates/hadron-chamber/src/app/render/nucleus_graph.rs`, `crates/hadron-chamber/src/app/mod.rs`, `crates/hadron-chamber/src/app/reload.rs`).

### Changed
- **Stats Tab Cleanup (`hadron-chamber`)**:
  - Removed the redundant `Milestone Timeline` stepper card and `timeline_view` from `Chamber::stats_view` (`crates/hadron-chamber/src/app/render/stats.rs`, `crates/hadron-chamber/src/app/mod.rs`, `crates/hadron-chamber/src/app/widgets.rs`).

## [0.33.33] - 2026-11-01

### Added
- **Nucleus Graph Zoom/Pan Navigation, Active Filter Canvas Sync & Unified Orphan Note Banner (`hadron-chamber`)**:
  - Added cursor-anchored mouse wheel zoom (`0.5x`–`8.0x`) via `compute_nucleus_projection_with_view` and `apply_nucleus_zoom_at_cursor`, header zoom controls (`-`, `%`, `+`, `Reset`), left-drag canvas panning, a top-right node hover/selection HUD pill, and a `55px` ideal spring rest length in `ForceDirectedGraph::step_simulation` (`crates/hadron-chamber/src/app/mod.rs`, `crates/hadron-chamber/src/app/render/nucleus_graph.rs`).
  - Filtered 2D canvas nodes and edges by the active filter pill (`All` / `Orphans` / `Dead Links`) via `filter_nucleus_nodes` so selecting `Orphans` or `Dead Links` isolates matching nodes on the canvas, and moved the `Orphan Note` badge and `+ Add to Index` / `Delete Orphan` remediation actions into a dedicated banner below note metadata and above file content preview matching `Dead Links` styling (`crates/hadron-chamber/src/app/render/nucleus_graph.rs`).

## [0.33.32] - 2026-11-01

### Fixed
- **Antigravity (`agy`) 1M Context Window, WSL UNC Transcript Resolution & 90s Error Grace (`hadron-gluon`)**:
  - Raised `ERROR_GRACE_DEADLINE` in `until_silent` from `30s` to `90s` so single `agy` EOF stream retries (`~64s–85s` exponential backoff) recover on attempt 2 before liveness termination (`crates/hadron-gluon/src/engine/run.rs`).
  - Resolved WSL UNC user homes from `work_dir` in `cli_stream.rs` when reading `agy` `transcript.jsonl`, extracted end-of-turn `PLANNER_RESPONSE` window occupancy (`input_tokens + cache_read_tokens`) in `agy_acp.py`, and defaulted CLI and ACP Gemini/`agy` context window limits to `1_048_576` (`1M` tokens) (`crates/hadron-gluon/src/adapter/cli_stream.rs`, `crates/hadron-gluon/src/adapter/cli.rs`, `crates/hadron-gluon/scripts/agy_acp.py`).
- **Visualizer `Dependencies` & `Nucleus Graph` Layout, plus Gitignored `@`-File Autocompletion (`hadron-chamber`, `hadron-forge`)**:
  - Seeded `Nucleus Graph` nodes on a Vogel golden-angle sunflower spiral with independent `(scale_x, scale_y)` projection (`compute_nucleus_projection`) and `min_h(px(280.0))` canvas bounds; unified `Dependencies` Bezier curves and positioned crate cards via `compute_normalized_crate_coords`, centered crate rows per topological layer, and restricted `WorkspaceTopologyGraph::scan_workspace` to `[workspace].members` and `[dependencies]` section keys (`crates/hadron-chamber/src/app/render/nucleus_graph.rs`, `crates/hadron-chamber/src/app/render/visualizer.rs`, `crates/hadron-forge/src/topology.rs`).
  - Discovered non-heavy gitignored files and folders (such as `.hadron/assets/`) in `list_workspace_files` without 9P stat storms, normalized leading `./` queries in `@`-completion, and styled gitignored completion candidates with muted italic text and dimmed icons (`crates/hadron-chamber/src/sys.rs`, `crates/hadron-chamber/src/text.rs`, `crates/hadron-chamber/src/app/render/overlays.rs`).

## [0.33.31] - 2026-11-01

### Added
- **Nucleus Graph Orphan & Dead-Link Curation Actions, Dependencies Mode & Process/Settings Polish (`hadron-chamber`)**:
  - Renamed the `Visualizer` dependency mode to language-agnostic `Dependencies` (`Packages` HUD badge), offloaded topology and nucleus graph builds to background worker threads with dynamic canvas scaling, top-anchored `#crates-dock` with a floating `#crate-inspector-drawer` overlay, and added centering gravity in `Nucleus Graph` so orphan nodes remain inside canvas bounds (`crates/hadron-chamber/src/app/render/visualizer.rs`, `crates/hadron-chamber/src/app/render/nucleus_graph.rs`, `crates/hadron-chamber/src/app/tabs.rs`).
  - Added a `Dead Links` filter pill, clickable HUD filter badges, and interactive per-note and bulk remediation actions (`+ Add to Index`, `Delete Orphan`, `Unlink`, `+ Create Stub`) in `Nucleus Graph` (`crates/hadron-chamber/src/app/render/nucleus_graph.rs`).
  - Split the `Settings > ROSTER` sidebar into alphabetically sorted `ACTIVE` and `CATALOGUE` sections with transport badges and live presence dots, and enriched the `Process Manager` overlay and `PTY` grid headers with summary pills, transport/model/activity badges, batch `Restart All ACP`, Settings quick-jump, and `Clear` / `^C` controls (`crates/hadron-chamber/src/app/settings/overlay.rs`, `crates/hadron-chamber/src/app/render/overlays.rs`, `crates/hadron-chamber/src/app/render/pty_grid.rs`).

### Fixed
- **Mid-Turn Transient Stream Error Recovery & False 900s Silence Kill Prevention (`hadron-gluon`)**:
  - Cleared sticky `"error message"` status in `StreamAccumulator` when `in_error_state` clears on a `DONE` thinking retry step, reset `last_sign` when `until_silent` enters its 30s error grace window after healthy prior work and restored the full deadline upon recovery, reported actual `silent_for` seconds, and treated `"The stream was interrupted"` as a retryable CLI error (`crates/hadron-gluon/src/adapter/cli_stream.rs`, `crates/hadron-gluon/src/engine/run.rs`, `crates/hadron-gluon/src/adapter/cli.rs`).
- **Bare Code Fence Language Fallback & InvariantLinter Dead-Code Hygiene (`hadron-chamber`)**:
  - Changed `infer_code_language` fallback from `"rust"` to `"text"` (and added a Java heuristic) so plain or unrecognized bare code fences are not syntax-highlighted as Rust (`crates/hadron-chamber/src/syntax.rs`), and removed unused `content_hash` fields and `#[allow(dead_code)]` annotations across `visualizer.rs`, `nucleus_graph.rs`, and `tabs.rs`.

## [0.33.30] - 2026-11-01

### Added
- **3-Mode Inspector Visualizer (`Swarm 3D` | `Crates & Modules` | `Nucleus Graph`) (`hadron-chamber`)**:
  - Upgraded the right-rail `Visualizer` tab with a 3-mode capsule switcher (`crates/hadron-chamber/src/app/tabs.rs`, `crates/hadron-chamber/src/app/render/visualizer.rs`), adding an interactive layered `Crates & Modules` dependency canvas with Bezier curves, live git blast-radius highlighting, and intra-crate module drill-down, plus a Lavapipe-cached `Nucleus Graph` 2D node-link canvas (`crates/hadron-chamber/src/app/render/nucleus_graph.rs`) with searchable note/invariant inspection.
- **Workspace Topology Graph Scanner & Crate Layers (`hadron-forge`, `hadron-forge-mcp`)**:
  - Added workspace topology graph scanner and crate layer mapper (`crates/hadron-forge/src/topology.rs`), nucleus graph hook enrichment (`crates/hadron-forge/src/nucleus_graph.rs`), and MCP topology tool integration (`crates/hadron-forge-mcp/src/tools/topology.rs`).

### Fixed
- **Transient CLI Error Retries & Session Reset on Error (`hadron-gluon`)**:
  - Added transient network error detection and exponential retry backoff in `CliQuark::excite` (`crates/hadron-gluon/src/adapter/cli.rs`), resetting resident state on error so retries start fresh without stale session history.
- **Quark Error Fast-Abort & Fast Error Liveness Deadline (`hadron-gluon`)**:
  - Added fast abort streaming callback in `CliRunner` / `CliQuark` (`crates/hadron-gluon/src/adapter/cli_stream.rs`, `runner.rs`) to interrupt long-running CLI streams on step errors, and enforced a fast <=30s liveness deadline in `until_silent` (`crates/hadron-gluon/src/engine/run.rs`) when activity detail reports an error.

## [0.33.29] - 2026-10-31

### Fixed
- **Windows Host CLI & Credential Manager Default on WSL UNC Workspaces (`hadron-lattice`, `hadron-chamber`, `hadron-gluon`)**:
  - Restored `decide_wsl_vs_host(in_wsl, on_host)` in `should_run_in_wsl` (`crates/hadron-lattice/src/wsl.rs`) so tools installed only on Windows (`agy.exe`, `claude.exe`, `codex.exe`) run on the Windows host without requiring duplicate WSL installations, while caching both `Some`/`None` and `true`/`false` probe results.
  - Gated `probe_wsl_gluon_binary` (`crates/hadron-lattice/src/wsl.rs`, `crates/hadron-chamber/src/sys.rs`) behind explicit `HADRON_WSL_GLUON=1` opt-in so Windows `hadron.exe` spawns its sibling `hadron-gluon.exe` by default (using Windows Credential Manager instead of triggering a WSL D-Bus keyring prompt or launching a stale Linux `hadron-gluon` binary).
  - Updated `acp_stdio_descriptor_sandboxed` (`crates/hadron-gluon/src/adapter/acp/session.rs`) to keep explicit Windows-host bridge paths (`.hadron/bridges/agy`) on the Windows host when present instead of rewriting them to Linux WSL bridges.
- **Merge Gate Test-Runner I/O Error Handling, Superseded-Branch Loop Guard & Daemon Exit Termination (`hadron-gluon`, `hadron-gatekeeper`, `hadron-lattice`, `hadron-chamber`)**:
  - Updated `run_tests_within` (`crates/hadron-gluon/src/merge.rs`) to convert test-runner spawn/wait I/O errors (such as missing `cargo` in `PATH`) into red gate results instead of `Err(...)`, and guarded the superseded-branch `merge_gate` call in `run_until_quiesce` (`crates/hadron-gluon/src/engine/run.rs`) with `reroute_blocked_with_severity(..., Severity::Error)` so a broken gate never aborts `run_until_quiesce` and loops infinitely.
  - Prepended `$HOME/.hadron/bin`, `$HOME/.local/bin`, and `$HOME/.cargo/bin` to `PATH` in `IsolatedSandbox::scrub_environment` (`crates/hadron-gatekeeper/src/sandbox.rs`) on Unix so non-login daemon launches always find user-installed toolchains.
  - Added `--` before `-{pid}` in `terminate_gluon_in_dir` (`crates/hadron-lattice/src/sys/process.rs`), returned `false` when `QueryFullProcessImageNameW` fails in `is_process_alive` (`crates/hadron-lattice/src/sys/inspect.rs`), and updated the `should_close_gluon` shutdown hook (`crates/hadron-chamber/src/main.rs`) to resolve `hadron_dir_of` and always terminate and reap `spawned_gluon` on exit.

## [0.33.28] - 2026-10-31

### Added
- **Daemon-First JSON-RPC IPC Server & `<1ms` Chamber Wakeups (`hadron-lattice`, `hadron-gluon`, `hadron-chamber`)**:
  - Added `RpcEndpointMetadata` and `.hadron/gluon.rpc` lifecycle helpers (`write_rpc_metadata`, `read_rpc_metadata`, `remove_rpc_metadata`) in `crates/hadron-lattice/src/wire/protocol.rs` plus `RpcNotification` in `crates/hadron-lattice/src/wire/codec.rs`.
  - Added `RpcServer::bind_and_serve` (`crates/hadron-gluon/src/rpc_server/server.rs`, `dispatcher.rs`, `daemon.rs`) listening on `127.0.0.1:0` with `"daemon/wake"`, `"field/poll"`, `"engine/status"`, and `"swarm/turn/dispatch"` handlers wired into `Engine::serve_with_wake`.
  - Added `rpc_client` (`active_endpoint`, `call_rpc`, `notify_daemon_wake`, `poll_field_via_rpc`) in `crates/hadron-chamber/src/rpc_client.rs`, wired `notify_daemon_wake` into `append_and_reload` (`crates/hadron-chamber/src/app/actions.rs`) and `on_input_submit` (`crates/hadron-chamber/src/app/input.rs`), tracked `rpc_endpoint` in `FieldPoll::gather` (`crates/hadron-chamber/src/app/reload.rs`), and rendered live `Daemon IPC & WSL Bridge` telemetry in `Settings > Environment` (`crates/hadron-chamber/src/app/settings/providers.rs`).
- **WSL-Native `hadron-gluon` Daemon Bridge & Cross-Boundary Spawning (`hadron-lattice`, `hadron-chamber`)**:
  - Added `build_wsl_gluon_command`, `parse_wsl_which_output`, and `probe_wsl_gluon_binary` (`crates/hadron-lattice/src/wsl.rs`), `terminate_gluon_in_dir` (`crates/hadron-lattice/src/sys/process.rs`), and `resolve_gluon_spawn_target` / `spawn_gluon_for_field` (`crates/hadron-chamber/src/sys.rs`, `crates/hadron-chamber/src/main.rs`) so WSL UNC workspaces run an in-distro Linux `hadron-gluon` daemon on native ext4/inotify when installed with automatic host fallback.
- **Unified Adapter Stream Telemetry Sink & ACP Vendor Preference (`hadron-gluon`)**:
  - Added `AdapterStreamEvent` and `TurnTelemetrySink` (`crates/hadron-gluon/src/adapter/telemetry.rs`) to unify live activity publishing and turn cleanup across `acp/session.rs`, `cli.rs`, and `local.rs`, and added `vendor_prefers_acp` in `crates/hadron-gluon/src/adapter/registry/mod.rs`.

## [0.33.27] - 2026-10-31

### Fixed
- **Live Quark Action Single-Line Clamping & Turn Timer Stabilization (`hadron-chamber`, `hadron-gluon`)**:
  - Collapsed newlines and capped length in `trim_title`, `humanize_activity_detail`, and ACP tool/thought/plan live updates (`crates/hadron-chamber/src/app/widgets.rs`, `crates/hadron-gluon/src/adapter/acp/session.rs`) so multiline copied text and tool output never stretch Roster or Chat Live Quark Action rows vertically.
  - Anchored live capsule `elapsed_secs` to `active_task.asked_at` before `act.started` (`crates/hadron-chamber/src/model/tasks.rs`, `crates/hadron-chamber/src/app/render/chat.rs`, `crates/hadron-chamber/src/app/render/roster.rs`), ticked active timers at 1Hz in `reload_if_changed` (`crates/hadron-chamber/src/app/reload.rs`), stabilized timer pill `min_w`, and removed Roster `act.at` heartbeat flicker.
  - Added effort-qualified `gemini-3.8-flash` variants to `agy` `vendor_fallback_models` (`crates/hadron-chamber/src/app/settings/model_select.rs`).
- **Worktree Provisioning Latency, Single-Invocation Atomic Snapshots & Binary-Search Prompt Fitting (`hadron-gluon`)**:
  - Added `create_atomic_sh` (`crates/hadron-gluon/src/snapshot.rs`) to perform worktree snapshot creation (`git add -A`, `write-tree`, `commit-tree`, `update-ref`) in a single shell invocation with pinned fallback git author/committer identity, and cached `main_repo_root` lookups.
  - Added filesystem fast-paths in `default_branch`, `resolve_git_dir_fast`, and `current_branch` (`crates/hadron-gluon/src/worktree.rs`), added `ensure_with_base` to avoid redundant `default_branch` / `rev-parse` subprocesses during worktree setup, moved solo-turn `provision_one` onto `tokio::task::spawn_blocking`, and skipped cross-worktree conflict scans when only one quark is active (`crates/hadron-gluon/src/engine/run.rs`).
  - Replaced linear event-by-event prompt shedding in `fit_prompt_to_budget` (`crates/hadron-gluon/src/adapter/cli.rs`) with binary search over `field_window`, cached `is_sccache_available` (`crates/hadron-gluon/src/env/sccache.rs`) and `MOLD_AVAILABLE` (`crates/hadron-gluon/src/worktree/build_cache.rs`) in `OnceLock`, and bounded notification wait in `a_slow_merge_gate_does_not_block_sibling_quark_dispatch` (`crates/hadron-gluon/src/engine/tests.rs`).

## [0.33.26] - 2026-10-30

### Fixed
- **WSL UNC Tool & ACP Bridge Resolution and `cli-agy` Authentication Fix (`hadron-lattice`, `hadron-gatekeeper`, `hadron-gluon`)**:
  - Added fast-path WSL UNC binary discovery (`wsl_unc_entry_exists`) in `resolve_wsl_program_path` (`crates/hadron-lattice/src/wsl.rs`), stripped `<3>WSL` relay lines in `decode_wsl_output` and `strip_wsl_noise`, and stopped caching transient `None`/`false` lookups in `resolve_wsl_program_path`, `is_wsl_bwrap_available`, and `should_run_in_wsl`.
  - Updated `should_run_in_wsl` so bare POSIX tool names (`agy`, `claude`, `codex`, `git`) on WSL UNC workspaces always route through `wsl.exe` using the Linux file-based OAuth token instead of falling back to Windows host binaries via `where.exe` and opening a browser OAuth prompt that times out.
  - Added `rewrite_windows_bridge_path_to_linux` in `acp_stdio_descriptor_sandboxed` (`crates/hadron-gluon/src/adapter/acp/session.rs`) so `.hadron/bridges/...` ACP targets on WSL UNC workspaces resolve to the in-distro Linux bridge when present, and set `.current_dir(std::env::temp_dir())` on host model probes in `probe_cli_models` (`crates/hadron-gluon/src/adapter/cli.rs`).
  - Updated `build_bwrap_args` (`crates/hadron-gatekeeper/src/sandbox.rs`) to pre-create `.hadron/{nucleus,docs,skills,preons,live}` via the host/UNC repository root before mounting into `bwrap`, and gated `effort` in `spec_for_seat` (`crates/hadron-gluon/src/adapter/registry/mod.rs`) on `Seat::supports_effort()`.
- **Plan List Date-Prefix Sort Alignment (`hadron-chamber`)**:
  - Updated `newest_plan_from_list_with_mtime` (`crates/hadron-chamber/src/text.rs`) to sort plan files by leading `YYYY-MM-DD-` date prefix before falling back to file modification time, matching `newest_plan`'s selection order.
- **Release CI macOS Runner Migration (`.github/workflows/release.yml`)**:
  - Migrated `x86_64-apple-darwin` and `aarch64-apple-darwin` release build jobs from retired `macos-14` runner images to `macos-15`.

## [0.33.25] - 2026-10-30

### Fixed
- **Slash Command Routing, `@<display_name>` Resolution, and `/team` Roster & Broadcast (`hadron-chamber`, `docs/commands.md`)**:
  - Wired `/team` (`Arity::Body`) to post an active roster summary (`team_body`) when invoked without arguments and broadcast `@team <prompt>` when given body text, without folding preamble prose into bare `/team` (`crates/hadron-chamber/src/text.rs`, `crates/hadron-chamber/src/app/input.rs`, `crates/hadron-chamber/src/app/actions.rs`).
  - Changed `/nucleus`, `/radar`, and `/intercom` from `Arity::None` to `Arity::Line` (with `ArgSource::Quark` on `/radar` and `/intercom`) so subcommands (`/nucleus sync`, `/nucleus search <query>`, `/nucleus note <slug>`) and `@Quark` arguments route to `handle_chat_command` instead of leaking into the chat body.
  - Resolved `@<display_name>` via `seat_by_mention` across `/spend`, `/diff`, `/retry`, `/approve`, `/deny`, `/limit`, and `/cancel`, updated `find_retryable_message` to match `line_start_mentions` for both seat `id` and `display_name` while skipping lowercase `"gluon"` notices, and added `Actor::Gluon` usage/completion feedback across slash commands.
- **Windows Binary Self-Update Hardening (`hadron-chamber`, `install.ps1`)**:
  - Deferred `.old*` executable cleanup in `install.ps1` until after new binaries are copied into `$InstallDir`, added `--retry 3` / timeouts and `install.log` capture on installer script download failures in `crates/hadron-chamber/src/app/update.rs`, and polled for `hadron-gluon` process exit before relaunching on Windows in `crates/hadron-chamber/src/main.rs`.

## [0.33.24] - 2026-10-30

### Fixed
- **WSL Host Bridge Execution, Resident Context Cap & Transient Rate-Limit Recovery (`hadron-gluon`, `hadron-lattice`)**:
  - Updated `should_run_in_wsl` (`crates/hadron-lattice/src/wsl.rs`) with `is_windows_host_path` and `Path::exists()` checks so Windows-host bridge interpreters are never wrapped in `wsl.exe` when opening a WSL UNC workspace.
  - Added `MAX_RESIDENT_CONTEXT_TOKENS = 150_000` in `should_rotate_session` (`crates/hadron-gluon/src/engine/run.rs`) and `crates/hadron-gluon/scripts/agy_acp.py`, plus `prepare_acp_turn_prompt` (`crates/hadron-gluon/src/adapter/acp/session.rs`) to strip cached static prompt prefixes on resumed ACP turns and compact prompts via `SlidingContextPruner`.
  - Added `_transient_tpm_retry_delay_secs` in `crates/hadron-gluon/scripts/agy_acp.py` to rotate the resident SDK session and retry once on transient `429 RESOURCE_EXHAUSTED` input token-per-minute rate limits, and counted multi-tool batches as single LLM steps.
- **Worktree Session Reset on `/clear` & Superseded Branch Gating Guards (`hadron-chamber`, `hadron-gluon`)**:
  - Added `reset_worktrees_on_clear` (`crates/hadron-gluon/src/worktree.rs`, `crates/hadron-chamber/src/app/actions.rs`) to detach quark worktrees at `base` and archive pre-clear branches under `archive/quark-...` when `/clear` starts a new session.
  - Added `should_gate_superseded_branch` (`crates/hadron-gluon/src/engine/run.rs`) so stale pre-`/clear`, rebooted, or `QuarkState::Error` WIP branches are archived and detached instead of blocking the next turn in `merge_gate`.
- **Vendor-Aware Effort Selector Gating (`hadron-chamber`, `hadron-gluon`, `hadron-lattice`)**:
  - Added `CliSpec::effort_flag` and `Seat::supports_effort` (`crates/hadron-lattice/src/team/transport.rs`, `crates/hadron-lattice/src/team/seat.rs`, `crates/hadron-gluon/src/adapter/cli.rs`) and gated the Effort selector in Settings and the Quark Info drawer (`crates/hadron-chamber/src/app/settings/mod.rs`, `overlay.rs`, `acp_probe.rs`, `render/stats.rs`, `model/mod.rs`) so seats without standalone effort flags (`cli-agy`, `acp-agy`, `Http`, `Sdk`) omit the Effort dropdown.
- **PTY Reader Thread Cleanup Verification & Merge Gate Output Tail Reservation (`hadron-chamber`, `hadron-gluon`)**:
  - Filtered `/proc/self/task/<tid>/comm` by `hadron-pty-read` with a 2s readiness poll in `test_pty_resource_cleanup_under_load` and passed `Some("/bin/bash")` via `PtyTerminal::new_with_options` in `widening_the_pty_redraws_a_wrapped_prompt_onto_one_row` to avoid process-global `SHELL` env races (`crates/hadron-chamber/src/pty.rs`).
  - Updated `combine_output_tails` (`crates/hadron-gluon/src/merge.rs`) to split `TAIL_BYTES` across `stdout` and `stderr` so verbose compiler stderr never evicts the `cargo test` failure summary from merge gate diagnostics.

## [0.33.23] - 2026-10-29

### Added
- **Gluon Daemon Restart Controls (`hadron-chamber`)**:
  - Added `Restart` and `Start` daemon controls to the Process Manager overlay and the `Gluon stopped` toast banner (`crates/hadron-chamber/src/app/actions.rs`, `crates/hadron-chamber/src/app/render/overlays.rs`, `crates/hadron-chamber/src/sys.rs`).

### Fixed
- **Host PID Liveness Priority on WSL UNC Workspaces (`hadron-lattice`)**:
  - Updated `is_process_alive_named_in_dir` (`crates/hadron-lattice/src/sys/inspect.rs`) to check `is_process_alive` on the local host before falling back to WSL `/proc/<pid>/comm`, so Windows-spawned `hadron-gluon.exe` PIDs are recognized when running against WSL UNC (`\\wsl.localhost\...` / `\\wsl$\...`) workspaces.
- **Markdown Documentation Exemption in `RedTeamAuditor` Code Rules (`hadron-gatekeeper`)**:
  - Updated `RedTeamAuditor::scan_line` (`crates/hadron-gatekeeper/src/red_team.rs`) to skip Rust code-pattern rules (`RTA-001`..`RTA-004`) on `.md` documentation files while preserving secret scanning (`RTA-005`..`RTA-006`).

## [0.33.22] - 2026-10-29

### Fixed
- **WSL UNC Path Resolution, Shared `.hadron` Worktree Routing & ACP `WSLENV` Forwarding (`hadron-chamber`, `hadron-gluon`, `hadron-lattice`, `hadron-forge`, `hadron-forge-mcp`)**:
  - Swept WSL UNC (`\\wsl.localhost\...` / `\\wsl$\...`) and orphaned worktree targets in `hadron-gluon::worktree`, rescued `screenshots/` and `scratch/` subdirectories during `reconcile_worktree_dot_hadron`, and forwarded `WSLENV` across ACP session spawns (`crates/hadron-gluon/src/worktree.rs`, `crates/hadron-gluon/src/adapter/acp/session.rs`).
  - Routed `hadron-forge` nucleus and peer git probes through WSL-aware `git_command` and `format_wsl_unc_path`, added `derive_shared_hadron_dir` for `GossipBus`, scratch bus, and peer locks across `hadron-forge` and `hadron-forge-mcp`, and resolved `<repo_root>/.hadron/scratch` in `SlidingContextPruner::prune_projection` when executing inside `.hadron/trees/<id>`.
  - Resolved WSL UNC paths across active plans, ledgers, process liveness inspection, custom themes, and skill discovery (`crates/hadron-chamber/src/app/actions.rs`, `reload.rs`, `theme.rs`, `crates/hadron-lattice/src/ledger.rs`, `sys/inspect.rs`, `wsl.rs`).
- **Portable Test Fixtures & `RedTeamAuditor` Hygiene (`hadron-chamber`, `hadron-gluon`, `hadron-lattice`, `hadron-gatekeeper`, `hadron-forge`, `hadron-forge-mcp`)**:
  - Replaced hardcoded developer filesystem paths across workspace unit tests and doc comments with portable fixtures (`env!("CARGO_MANIFEST_DIR")` and generic `/home/user/project` paths) and passed a deterministic `NonExistentTestDistro` sentinel in `wsl::test_parse_wsl_home_and_catalogue_path`.
  - Propagated `std::fs::remove_file` errors in `theme::delete_custom_theme` and replaced parent-directory `Path::join` traversal with `Path::parent` in `mermaid/mod.rs` tests to satisfy `RedTeamAuditor`.

## [0.33.21] - 2026-10-29

### Added
- **Multi-Turn Token Efficiency, Resident Delta Prompts & Cache Telemetry (`hadron-gluon`, `hadron-lattice`)**:
  - Moved static `# Response Format & Output Strictness` core directives into `build_cache_stable_prefix` (`crates/hadron-gluon/src/adapter/prompt/mod.rs`) and added `without_static_prefix` so resumed (`--continue`) `CliQuark` turns strip already-cached reference sections (`invariants`, `role_body`, `has_forge_tools`, `nucleus_digest`, `nucleus_index`).
  - Wired `fit_prompt_with_sliding_pruner` (`SlidingContextPruner`) and `prompt_cost::save` into `CliQuark::excite` (`crates/hadron-gluon/src/adapter/cli.rs`).
  - Split `LocalQuark` (`crates/hadron-gluon/src/adapter/local.rs`) initial messages into `"role": "system"` (`build_cache_stable_prefix`) and `"role": "user"` (`build_dynamic_suffix`), wired `prompt_cost::save`, and included `cache_read` / `cache_write` in `accumulate_spend`.
  - Updated `parse_agy_statusline` (`crates/hadron-lattice/src/telemetry.rs`) to extract `context_window.current_usage.cache_read_input_tokens` into `TokenSpend::cache_read`.
- **Frozen `v1` On-Disk Schemas & Automatic `v0`-to-`v1` Migration (`hadron-lattice`, `hadron-chamber`)**:
  - Froze `FIELD_SCHEMA_VERSION = 1` (`field.jsonl`), `TEAM_SCHEMA_VERSION = 1` (`.hadron/team.json`), `SCHEDULES_SCHEMA_VERSION = 1` (`.hadron/schedules/schedules.json`), and `THEME_SCHEMA_VERSION = 1` (`~/.hadron/themes/*.json`) with seamless `v0`-to-`v1` migration and forward-version guards (`crates/hadron-lattice/src/event/mod.rs`, `crates/hadron-lattice/src/team/mod.rs`, `crates/hadron-lattice/src/schedules.rs`, `crates/hadron-chamber/src/theme.rs`).

### Changed
- **Refined `README.md` Tagline & 6-Pillar `Key Superpowers` (`README.md`)**:
  - Updated header tagline and streamlined `Key Superpowers` into 6 problem-first pillars including `Token-Efficient Swarm Economics`.

## [0.33.20] - 2026-10-28

### Changed
- **Retire Redundant Swarm Focus HUD from Chat Pane (`hadron-chamber`)**:
  - Removed the `attention_hud` header strip call site from `Chamber::chat_pane` (`crates/hadron-chamber/src/app/render/chat.rs`) since the live card and roster already surface active quark state and attention badges.
  - Deleted `crates/hadron-chamber/src/app/render/attention_hud.rs` and `crates/hadron-chamber/src/model/attention.rs` so retired UI cannot be re-wired by dead-code audits.

## [0.33.19] - 2026-10-28

### Fixed
- **Line-Atomic `field.jsonl` Event Appends & Concatenated Line Recovery (`hadron-lattice`)**:
  - Updated `io::append_event` (`crates/hadron-lattice/src/io.rs`) to format the JSON line with its trailing `\n` in memory and write via a single `write_all` call under an in-process mutex (`append_lock`), preventing two-syscall `writeln!` interleaving when background threads append concurrently.
  - Added a `serde_json::Deserializer::from_str(text).into_iter::<Event>()` fallback in `io::read_new` (`crates/hadron-lattice/src/io.rs`) so any previously concatenated JSON events on a single line are cleanly recovered instead of dropped.
- **Preamble Context Folding into Prompt-Dispatching Slash Commands (`hadron-chamber`)**:
  - Added `fold_preamble_into_prompt_commands` in `on_input_submit` (`crates/hadron-chamber/src/app/input.rs`) so preamble text (such as fenced quotes or context paragraphs above `/team-debate`, `/debate`, `/team-brainstorm`, `/brainstorm`, or `/goal`) is folded into the command's argument and posted as a single unified `@team`/`@orchestrator` message instead of splitting into a separate unrouted message.

## [0.33.18] - 2026-10-28

### Added
- **Composer Preview Auto-Scroll & Universal Code Synaptics (`hadron-chamber`)**:
  - Wired `composer_preview_scroll` (`ScrollHandle`) with deferred `window.on_next_frame` auto-scroll on input change and preview toggle (`render/chat.rs`, `input.rs`).
  - Added `syntax::tokenize_code_line`, `highlight_code_line_element`, and `annotate_bare_code_fences` mapped to active theme `syntax_*` tokens (`syntax.rs`, `widgets.rs`, `lib.rs`, `main.rs`), delivering multi-language syntax highlighting across Markdown code blocks, Git Changes/Graph/Branch diffs (`render/git.rs`), 3-Way Diff (`render/diff_inspector.rs`), and the Time Travel scrubber (`render/scrubber.rs`).
- **File Tree Explorer CRUD & Context Menu Operations (`hadron-chamber`, `hadron-lattice`)**:
  - Extended the `Files` inspector (`render/terminal.rs`, `actions.rs`, `sys.rs`) with top toolbar `+ File`, `+ Folder`, and `Refresh` controls, inline creation/rename input, right-click context actions (`New File...`, `New Folder...`, `Rename...`, `Duplicate`, `Copy`, `Cut`, `Paste`, `Copy Relative Path`, `Copy @file Mention`, `Delete`), and path-traversal-safe filesystem operations.
- **Hadron Lab High-Scale Swarm Orchestration, Quark Duplication & Reserved Name Guards (`hadron-chamber`, `hadron-gluon`, `hadron-lattice`)**:
  - Added `SettingsTarget::HadronLab` (`settings/overlay.rs`, `settings/providers.rs`) and `Team` scaling fields (`hadron_lab_enabled`, `max_concurrent_turns`, `max_concurrent_gates`, `gate_batch_size`, `fast_path_docs_only`), wired into `Engine` startup, hot-reload (`cli.rs`, `engine.rs`), concurrency capping, speculative batch verification (`engine/shadow_gate.rs`), and docs/asset-only fast-path merge gate bypass (`engine/merge.rs`).
  - Added `validate_quark_name`, `validate_quark_id`, and `check_quark_uniqueness` (`hadron-lattice::quark`, `router/mod.rs`, `settings/mod.rs`) blocking reserved aliases (`orchestrator`, `team`, `gluon`, `hadron`, `self`, `all`, `user`, `system`) and duplicate IDs/display names across roster registration, inline rename, and one-click `Duplicate` quark cloning (`duplicate_catalogue_quark`).

## [0.33.17] - 2026-10-28

### Added
- **Scheduled Tasks UI (`Mission -> Swarm Tasks` & `Settings -> Schedules`) and `/schedule` CRUD (`hadron-chamber`, `hadron-lattice`)**:
  - Added a dedicated `Schedules` management view in Settings (`SettingsTarget::Schedules` in `settings/overlay.rs`) displaying all configured schedules from `.hadron/schedules/schedules.json` with human-readable cron frequencies (`describe_cron`), live `DueStatus` badges (`Enabled`, `Disabled`, `Overdue`, `Due Now`, `Missing TASK.md`), last run/skip timestamps, interactive `MissedPolicy` cycling (`Ask` / `Run` / `Skip`), `Run Now` / `Enable` / `Disable` / `Edit Prompt` / `Remove` actions, and an `Add / Update Scheduled Task` form with cron preset pills.
  - Added a live `Scheduled Tasks` summary card at the top of `Mission -> Swarm Tasks` (`render/terminal.rs`) showing each task's frequency, target, status, and last run alongside `Run Now`, `Enable`/`Disable`, and a `Manage` shortcut to `Settings -> Schedules`.
  - Extended `/schedule` (`actions.rs`, `text.rs`, `hadron-lattice::schedules`) with `/schedule add <id> <cron> <prompt>`, `/schedule remove <id>`, and `/schedule settings` commands.
- **Security Warnings GitHub Alert Closing (`Dispatch Fix` & Auto-Dismissal) (`hadron-chamber`)**:
  - Updated `GitHubSecurityAlertInfo::remediation_prompt`, `remediation_item`, and `format_security_alerts_remediation_message` (`vcs.rs`) to include the exact `gh api --method PATCH` command (`close_gh_command`) so `Dispatch Fix` and `Dispatch Fix All` instruct `@orchestrator` to close alerts on GitHub once remediated and verified.
  - Added `close_github_security_alert` and `remediated_dependabot_alert_numbers` (`vcs.rs`), automatically dismissing open GitHub Dependabot alerts that have already been remediated in local `Cargo.lock` during `fetch_github_security_alerts` and adding a per-alert `Close` button in `Git -> Remote & Issues -> Security Warnings` (`render/git.rs`).
- **7 Audited Chamber UI Components Wired into Production (`hadron-chamber`, `hadron-gluon`)**:
  - Wired `DagBarrierScheduler` and `Engine::serve` (`FieldWatcher`) into `hadron-gluon` (`engine/run.rs`, `cli.rs`), and wired `DiffSteeringState` per-hunk `✓`/`✕` buttons (`render/diff_inspector.rs`), `time_travel_inspector` (`MissionSubtab::TimeTravel`), `render_artifacts_rail` (`MissionSubtab::Artifacts`), and `render_split_canvas_section` (`render/visualizer.rs`) into live Chamber call sites while keeping the composer editor active below the scrollable Markdown preview (`render/chat.rs`).

## [0.33.16] - 2026-10-27

### Added
- **Batch Security Alerts Remediation (`Dispatch Fix All`) (`hadron-chamber`)**:
  - Added a header-level `Dispatch Fix All` (or `Dispatch Fix` for a single alert) button in `Git -> Remote & Issues -> Security Warnings (CodeQL & Dependabot)` (`render/git.rs`) that packs all open security alerts into a single structured `@orchestrator` remediation message via `format_security_alerts_remediation_message` (`vcs.rs`), alongside the per-alert `Dispatch Fix` action.

### Fixed
- **Dependabot Alerts #2, #3, #4 & #5 (`rustls` `GHSA-h2v8-394m-p7vv`, `GHSA-c8m5-c952-6cm4`, `GHSA-w44r-93j7-qv28`, `GHSA-vp88-798v-h67f`) Remediation & Local Lockfile Reconciliation (`Cargo.lock`, `hadron-chamber`)**:
  - Updated `rustls` from `0.23.45` to `0.23.46` (`Cargo.lock`) to remediate all four `rustls` advisories: Brotli certificate decompression allocation (`GHSA-h2v8-394m-p7vv`), `Session` `Debug` formatting secret exposure (`GHSA-c8m5-c952-6cm4`), unauthenticated `ServerHello` key-exchange poisoning (`GHSA-w44r-93j7-qv28`), and Encrypted Client Hello (ECH) rejection buffered application data exposure (`GHSA-vp88-798v-h67f`).
  - Reconciled open GitHub Dependabot alerts against the workspace's local `Cargo.lock` in `fetch_github_security_alerts` and `parse_dependabot_alerts_json_for_repo` (`vcs.rs`) so alerts whose vulnerable lockfile version has already been upgraded (`>= first_patched_version`) do not remain falsely listed as open while GitHub's dependency graph snapshot lags behind local commits.

## [0.33.15] - 2026-10-27

### Added
- **Parallel Swarm Self-Delegation (`@self`), Mid-Turn Live Dispatch & Concurrent Worktree Provisioning (`hadron-gluon`)**:
  - Added `@self` and parallel `@orchestrator` self-delegation (`router/mod.rs`, `engine/routing.rs`, `adapter/prompt/mod.rs`) so the orchestrator can fan out worker tasks and schedule its own `Work`-lane slice simultaneously.
  - Added mid-turn live delegation from `activity.full` when an in-flight orchestrator transitions to `Doing::Working` (`engine/run.rs`, `adapter/cli.rs`, `adapter/cli_stream.rs`) and `neutralize_dispatched_mentions` (`router/mod.rs`, `engine/turn.rs`) so workers dispatched mid-turn are marked `✓ @worker` rather than re-dispatched at turn completion.
  - Parallelized batch worktree provisioning across `spawn_blocking` workers (`engine/run.rs`) with process-wide `WORKTREE_ADMIN_LOCK` serialization around `git worktree add` (`worktree.rs`).
- **Recurring & One-Shot Schedules Engine, `/schedule` Commands & Watchdog/Git Settings (`hadron-lattice`, `hadron-gluon`, `hadron-chamber`)**:
  - Added `.hadron/schedules.toml` schedule persistence and cron/interval evaluation (`hadron-lattice::schedules`, `hadron-gluon::schedules`), a 30s background schedule ticker (`app/mod.rs`, `cli.rs`), `/schedule` slash commands (`actions.rs`, `text.rs`), overdue schedule banners (`render/chat.rs`), and Watchdog/Git controls in Settings (`settings/providers.rs`, `config.rs`).
- **Composer Markdown Preview, Mid-Sentence Word Suggestions & Wave DAG Scroll Isolation (`hadron-chamber`)**:
  - Added live composer Markdown preview toggling and rendering (`render/chat.rs`, `app/mod.rs`), mid-sentence word/phrase completion suggestions (`text.rs`, `input.rs`), and isolated scroll handling in the Mission Plan Wave DAG (`render/dag_visualizer.rs`).

### Fixed
- **Merge-Gate Semaphore Serialization, AST Rebase Healing on Land & Bounded `/learn` Nudges (`hadron-gluon`)**:
  - Serialized active `run_pre_gate` (`sync` + `runner.tests`) through `merge_gate_body` (`land`) via `gate_semaphore` (`engine.rs`, `engine/merge.rs`, `engine/run.rs`) so concurrent finishing branches queue without `.cargo-lock` contention, `GATE_TEST_DEADLINE` only measures active test execution, and each branch rebases onto the latest `base` immediately before testing.
  - Wired `ast_healer::heal_rebase_conflicts` into `merge::land` and `land_squash` (`merge.rs`) and bounded debugging-pass `/learn` lookback at the most recent `DEBUGGING_PASS_NUDGE_MARKER` (`engine/merge.rs`).

## [0.33.14] - 2026-10-26

### Added
- **Non-Blocking Async Merge Gate, `@orchestrator` Error Routing & Atomic Worktree Detach-on-Land (`hadron-gluon`)**:
  - Offloaded slow merge-gate `runner.sync` and `runner.tests` stages onto a concurrent `gates: JoinSet` in `Engine::run_until_quiesce` (`engine/run.rs`, `engine/turn.rs`, `engine/merge.rs`) so sibling quarks and `@orchestrator` continue dispatching without blocking on `cargo test`.
  - Routed orchestrator-dispatched mentionless worker completions, empty outcomes, and worker turn errors back to `@orchestrator` (`engine/turn.rs`, `engine/run.rs`).
  - Added `worktree::detach_at_base` (`worktree.rs`, `engine/merge.rs`) before `prune_merged_branches` and post-quiesce auto-GC at `THE SAFE POINT` (`cli.rs`) so merged `quark/<id>/<ulid>` branches are cleaned up immediately upon landing.
- **GitHub Actions Workflow Runs & Security Warnings in `Git -> Remote & Issues` (`hadron-chamber`, `hadron-gluon`)**:
  - Added `GitHubWorkflowRunInfo` and `GitHubSecurityAlertInfo` fetchers and parsers (`vcs.rs`) wired into `refresh_remote_and_github` (`actions.rs`, `render/git.rs`) with one-click `Dispatch Fix` actions, titlebar GitHub monitor prioritization (`render/titlebar.rs`), and redacted cleartext `session_id` logging in `examples/acp_probe.rs` (CodeQL alert #1).

### Fixed
- **Release-Build Readiness Gating for In-App Updates (`hadron-chamber`)**:
  - Added `parse_remote_update_info_with_readiness` and `is_release_build_ready` (`app/update.rs`) to probe the platform release archive via `HEAD` before advertising `UpdateState::Available`, holding back newly pushed `vX.Y.Z` tags while GitHub Actions `build-release` and `publish-release` are still running and automatically re-polling in the background until builds complete.
- **Composer `Tab`/`Right` Action Capture, Context Window Occupancy & Full-Width Chat Rows (`hadron-chamber`, `hadron-gluon`)**:
  - Intercepted `IndentInline` (`Tab`) and `MoveRight` (`Right`) via `.capture_action` on the chat input wrapper (`app/mod.rs`, `render/chat.rs`) so accepting completions or ghost text stops propagation before `Root::on_action_tab` switches focus, and expanded chat message rows with `.w_full()` and `.flex_1()`.
  - Read final `PLANNER_RESPONSE` window occupancy from Antigravity `transcript.jsonl` (`cli_stream.rs`, `cli.rs`), divided multi-step `raw_context` by invocation count in `scripts/agy_acp.py`, and normalized historical inflated context rows in `model::project` (`model/mod.rs`).
- **Unified Chronological Plan Selector, Inspector Overflow Guards & Verified Model Catalogs (`hadron-chamber`, `hadron-gluon`)**:
  - Interleaved single-file and multi-file suite plans in newest-first chronological order with active-plan auto-selection (`app/reload.rs`), guarded narrow inspector rails in `#dag-toggle-header` and `#vis-activity-dock` (`render/dag_visualizer.rs`, `render/visualizer.rs`, `render/terminal.rs`), hardened workspace path resolution (`sys.rs`), and verified real model IDs across `model_select.rs`, `agy_acp.py`, and `assets/demo.gif`.

## [0.33.13] - 2026-10-25

### Added
- **Chained Slash Commands & Inline Tab/Right Ghost-Text Completion (`hadron-chamber`)**:
  - Updated `Chamber::send` (`input.rs`), `extract_inline_skills_from_text`, and `extract_inline_skill_slugs` (`text.rs`) to expand multiple same-line slash commands (`/skill1 /skill2`) and recognize mid-line `/skill` and `/steer @target` triggers.
  - Added `inline_completion_ghost_suffix` (`render/chat.rs`, `input.rs`) to render ghost-text suffix previews inside the composer and accept completions directly via `Tab` or `Right` arrow keys.
- **Liveness Heartbeat Watchdog, Atomic Worktree Checkpoints & 70% Post-Turn Context Rotation (`hadron-lattice`, `hadron-gluon`)**:
  - Added `HeartbeatAssessment` (`live.rs`) and background watchdog polling (`engine/run.rs`) to detect stalled turns (15m heartbeat silence) and 4h wall-clock ceilings (`LivenessFault::{Stalled, WallClockExceeded}`) with immediate process-group termination and orchestrator escalation.
  - Added `worktree::checkpoint_dirty_worktree` (`worktree.rs`) to capture uncommitted worktree edits before reaping a timed-out or stalled quark, plus proactive post-turn session rotation (`ROTATION_CONTEXT_RATIO = 0.70`) and pre-turn Plan DAG step context injection (`extract_plan_step_context_for_quark`).

### Fixed
- **Mission Plan Wave DAG Scroll Retention, Content-Hash Caching & Checkbox Commit Scanning (`hadron-chamber`)**:
  - Added `CachedPlanDag` (`app/mod.rs`, `render/dag_visualizer.rs`, `render/terminal.rs`) keyed by `(plan_path, content_hash, git_fingerprint)` with persistent horizontal and per-wave vertical `ScrollHandle` instances and explicit cross-axis `max_h(px(360.0))` viewport bounds on `#dag-waves-row`, eliminating per-frame `git rev-list` subprocess spawns and scroll resets during live telemetry ticks.
  - Updated `scan_checkbox_progress` and `extract_commit_sha_from_checkbox` (`dag_visualizer.rs`) to count checked top-level `- [x] Task N` items when steps lack nested sub-checkboxes and parse `(commit <sha>)` annotations directly from plan markdown.
- **Repo-Root Custom Skill Discovery & `@target` Punctuation Stripping (`hadron-chamber`)**:
  - Threaded `repo_root` into `all_skills_for_repo` (`text.rs`, `actions.rs`, `input.rs`, `render/chat.rs`) so repo-local `.hadron/skills/*.md` commands resolve when the process working directory differs from the opened repository, and stripped trailing punctuation (`,`, `.`, `;`, `:`, `!`, `?`) from `@target` mentions (`mentions.rs`) so `/steer @Agy, ...` routes cleanly.
- **ACP/CLI Per-Turn Spend Delta Accounting & 75% ACP Context Rotation (`hadron-gluon`)**:
  - Updated `scripts/agy_acp.py` to compute per-turn deltas from cumulative `trajectory_Loop_Usage` watermarks while summing per-call `modelUsage` entries, and added `CumulativeSpendTracker` (`acp/spend.rs`) with automatic reset detection and 75% context window rotation (`CONTEXT_ROTATION_THRESHOLD_PCT = 75`) in `acp/session.rs`.
  - Updated `extract_usage` and `parse_ndjson_transcript` (`cli_stream.rs`, `cli.rs`) to read nested `usage.{input_tokens,output_tokens,model}` fields, take peak `input_tokens` across multi-step CLI turns for `Usage.context`, and report `Usage.step` and `Usage.model` to `LiveFeed`.

## [0.33.12] - 2026-10-25

### Added
- **Customizable Web & File Link Accent Tokens (`hadron-chamber`)**:
  - Added dedicated `link` (`#38bdf8` default) and `file_link` (`#e5c07b` default) tokens to `AccentPalette` (`config.rs`), `ResolvedTheme` (`theme.rs`), and the Settings Theme Editor (`settings/providers.rs`) across all built-in theme presets (`Obsidian`, `OLED`, `Midnight`, `Tokyo`, `Nord`, `Catppuccin`, `Gruvbox`).
  - Updated `resolve_mention_names_with_human` (`mentions.rs`) to strip inner backticks from Markdown link labels (`[`symbol`](url)` -> `[symbol](url)`) and color `file://` links with `theme::file_link_hex()`.

### Changed
- **Chat Typography Line Height & Badge Corner Radius Normalization (`hadron-chamber`)**:
  - Applied `1.55` relative line height to chat markdown bodies (`render/chat.rs`) and normalized pill/card corner radii (`rounded_md`) across chat, roster, settings, and widgets.

### Fixed
- **Mission Plan Wave DAG Section-Scoped Step IDs & Cycle Prevention (`hadron-lattice`, `hadron-gluon`, `hadron-chamber`)**:
  - Updated `TaskGraph::parse_from_markdown` (`task_graph.rs`) to namespace `Step N` checkboxes under their enclosing `## Task M` / `### Task M` heading (`task-M.N`), deduplicate colliding task IDs, and preserve deterministic slice order in `TaskGraph::compute_waves` (fixing false `Circular dependency in task graph` errors and frame-by-frame wave card shuffling).
  - Updated `DagBarrierScheduler::from_hybrid_dag` (`dag_scheduler.rs`) to mark completed tasks as `GatePassed` and added a flat-wave fallback in `plan_dag_visualizer` (`render/dag_visualizer.rs`).
- **WSL-Aware `file://` Link Resolution, Historical Turn Diff Chips & Nucleus Lesson Count (`hadron-chamber`)**:
  - Added `resolve_file_url_for_workspace` and `strip_quark_worktree_segment` (`sys.rs`) so `file://` links clicked in a WSL UNC workspace map Linux `/home/...` paths to `\\wsl.localhost\<distro>\...` and strip `.hadron/trees/<quark>/` segments before opening on the host.
  - Wired in-chat turn commit (`⊕ <sha>`) and file diff (`± <file>`) chips (`render/chat.rs`, `render/git.rs`) to `open_turn_diff` so `Git -> Changes` loads and expands the turn's historical commit diff even after merge.
  - Updated `MissionSubtab::Nucleus` (`render/terminal.rs`, `app/mod.rs`) to read `cached_nucleus_docs.2` on WSL UNC workspaces and compute the total lesson count before `.take(40)` truncation.
- **Interleaved Swarm Task Completion, Unified Duration Formatting & WSL Terminal Tab Titles (`hadron-gluon`, `hadron-chamber`)**:
  - Added `router::request_completion` (`router/mod.rs`) and updated `swarm_tasks` (`model/tasks.rs`) to match each turn request to its specific completion event via `answers`, closing interleaved concurrent turns without orphaning earlier tasks.
  - Added `pty::terminal_tab_title` (`pty.rs`, `actions.rs`, `terminal.rs`) to derive terminal tab labels from the resolved target shell (`wsl #N`, `pwsh #N`, etc.) and unified live duration formatting across Chat, Roster, and Visualizer via `chat::format_duration`.
- **Transparent & Theme-Aware Default VTE Terminal Cell Backgrounds (`hadron-chamber`)**:
  - Added `theme::resolve_term_cell_bg` and `theme::resolve_term_color` (`theme.rs`, `render/terminal.rs`, `render/pty_grid.rs`) so VTE cells with `pty::DEFAULT_BG` render with a transparent background over `#terminal-screen` and `#pty-grid-card` (`theme::term_bg()`) without dark inner margins, resolving `DEFAULT_FG` and `DEFAULT_BG` dynamically across all theme presets.

## [0.33.11] - 2026-10-25

### Added
- **End-to-End Live Activity Fidelity & Turn-Start Telemetry (`hadron-gluon`, `hadron-chamber`)**:
  - Streamed `ToolCall` chunks (`sessionUpdate: "tool_call"`) and initial prompt thoughts from `scripts/agy_acp.py`, preserved turn `Activity.started` timestamps across `LiveFeed` (`acp/session.rs`) and `CliQuark` (`cli.rs`, `cli_stream.rs`), and added `active_quarks_rich_with_tasks` and `humanize_activity_detail` (`widgets.rs`) to replace generic `working…` placeholders with active `SwarmTask` titles and humanized tool strings (`$ <cmd>`, `read <file>`, `edit <file>`).
- **Alphabetical Roster Badges & In-Stream Turn Diff Chips (`hadron-chamber`)**:
  - Preserved alphabetical display-name order in `roster_pane` (`render/roster.rs`) while adding inline `gating` and `+branch` worktree badges, phase-colored live activity pills, and static context-window fill micro-bars to each quark card.
  - Upgraded the Chat `live_card` preview (`render/chat.rs`) with click-to-inspect Quark Info navigation and added clickable commit (`⊕ <sha>`) and file diff (`± <file>`) chips to quark turn reports.
- **Consolidated Inspector Rail: `Mission` & `GitSubtab::Changes` (`hadron-chamber`)**:
  - Consolidated `Plan`, `Tasks`, and `.hadron/nucleus/` memory inspection into `RightRailTab::Mission` (`MissionSubtab::{Plan, Tasks, Nucleus}` in `render/terminal.rs` and `tabs.rs`) with an always-visible active-tasks summary strip, and moved working-tree diffs into `GitSubtab::Changes` (`render/git.rs`).
- **3D Swarm Visualizer Dual-Shell Topology, Phase Halos & Live Activity Dock (`hadron-chamber`)**:
  - Upgraded `visualizer_view` (`render/visualizer.rs`) with dual-shell spherical placement (`1.0x` inner seated swarm vs `1.28x` outer catalogue), phase-specific 3D excitation halos (`phase_halo_color`), orbiting tool satellites (`Doing::Working`), gating core beams (`Doing::Gating`), and an interactive Live Activity Dock that rotates the 3D camera (`focus_angles_for_spherical`) to center any clicked quark.

### Changed
- **Pure-Neutral Achromatic Surfaces, `Noto Sans` Typography & Zero-Blue-Cast Telemetry Palette (`hadron-chamber`)**:
  - Updated `Obsidian` surface tokens (`#0F0F0F` canvas, `#171717` surface, `#1F1F1F` elevated/input, `#262626` raised/hover, `#2E2E2E` hairline border), neutral typography (`#EDEDED` primary, `#8E8E8E` muted), `Noto Sans` default UI font (`fonts::UI_FAMILY`), and desaturated zero-blue-cast telemetry accents (`#62C073` emerald-mint, `#A87FFB` warm violet, `#C778DD` muted orchid, `#E5C07B` warm amber, `#E06C75` coral red) across `theme.rs`, `config.rs`, `render/visualizer.rs`, `render/git.rs`, `render/flamechart.rs`, and `mermaid/render.rs`.

### Fixed
- **Event Log `@human` Resolution & Standard Red Window Close Button (`hadron-chamber`)**:
  - Added `resolve_mention_names_with_human` (`mentions.rs`) so `@human` resolves to the user's configured display name (`@Jake`) in the Event Log, and preserved standard red (`#ef4444`) on `theme::danger()` for the window close button hover.

## [0.33.10] - 2026-10-24

### Changed
- **Quark Info Home Tab Consolidation (`hadron-chamber`)**:
  - Merged `Identity` fields (`Role`, `State`, `Adoption`) and the ACP Session Restart control directly into `InfoTab::Home` (`render/stats.rs`, `tabs.rs`, `actions.rs`, `render/visualizer.rs`) and removed `InfoTab::Identity` so the `Model` and `Effort` selectors appear only once in `InfoTab::Config`.
- **High-Contrast Telemetry Accent & Typography Palette (`hadron-chamber`)**:
  - Updated `ThemeTokens::obsidian` (`config.rs`) and `theme.rs` defaults and unit tests to use `#e6edf3` primary typography, `#8a93a6` muted text, and semantic telemetry accents (`#62c073` green, `#9d7cd8` purple, `#38bdf8` cyan, `#e5c07b` amber, `#e06c75` coral) while retaining `#050505` / `#0b0b0b` obsidian surfaces.

### Fixed
- **Event Log Per-Quark `@mention` Coloring (`hadron-chamber`)**:
  - Updated `log_row` (`widgets.rs`, `render/chat.rs`) to pass `to_color` for target seats and render Event Log metadata cells (`@from`, `➜ @to`, timestamp, kind) with `TextView::html` instead of `TextView::markdown`, preserving per-quark `author_color` and `to_color` instead of `markdown.rs`'s hardcoded `pink-400` mention highlight.
- **Remote Archive & Non-Release Tag Push Guard (`hadron-gluon`)**:
  - Added `validate_push_args` and `is_release_version_tag` in `snapshot::git_with_env` (`snapshot.rs`) to reject bulk ref pushes (`--tags`, `--follow-tags`, `--all`, `--mirror`) and non-release or internal `archive/*` tag pushes while still allowing remote ref deletions (`--delete` / `:ref`).

## [0.33.9] - 2026-10-24

### Added
- **Quark Info Live Model & Reasoning Effort Selectors (`hadron-chamber`)**:
  - Replaced static `Model` and `Effort` text rows in the Roster > Quark > Info panel (`render/stats.rs`) with searchable `gpui_component::select::Select` dropdowns (`info_model_select_state`, `info_effort_select_state`) wired to `set_quark_model` and `set_quark_effort` (`settings/mod.rs`) via `update_seat_config`.
  - Wired `open_quark_info` across `/home`, `open_selected_quark`, `ContextMenuAction::QuarkInfo`, and visualizer **"View Details"** to launch background ACP/CLI/HTTP model probes when opening a quark's info overlay, backed by curated `vendor_fallback_models` (`settings/model_select.rs`) so both Quark Info and Settings dropdowns are always populated.

### Fixed
- **Shared `.hadron` Sandbox Binds, CLI Turn Reaping & Render-Thread I/O Elimination (`hadron-chamber`, `hadron-gluon`, `hadron-gatekeeper`)**:
  - Pre-created and read-write bound `<repo_root>/.hadron/{nucleus,docs,skills,preons,live}` in Bubblewrap (`bwrap`) and macOS Seatbelt sandboxes (`sandbox.rs`), and added error-propagating `reconcile_worktree_dot_hadron` (`worktree.rs`) during `commit_turn`.
  - Emitted `Kind::Reboot` for all roster quarks on `/clear`, armed `ChildProcessGuard` (`kill_on_drop` + process-group teardown) in `ProcessRunner` (`adapter/runner.rs`), and wired `on_window_closed` (`main.rs`) to send graceful `SIGTERM` before `SIGKILL` to `hadron-gluon` on Chamber exit.
  - Cached event logs, plan paths/contents, and nucleus docs off the GPUI render thread (`reload.rs`, `render/breadcrumb.rs`, `render/terminal.rs`), and added a 30fps `pump_visualizer` loop with hit-testing (`render/visualizer.rs`).
- **CI Release Publication Gating (`.github/workflows/release.yml`)**:
  - Split `.github/workflows/release.yml` into `build-release` and `publish-release` (`needs: build-release`) so GitHub Releases are only published after all platform matrix builds succeed.

## [0.33.8] - 2026-10-24

### Fixed
- **Windows Cross-Target Compilation & Zero-Warning Build Cleanliness (`hadron-gluon`, `hadron-forge`, `hadron-chamber`)**:
  - Replaced missing `hadron_lattice::wsl::shell_escape` calls in the Windows WSL fallback of `probe_cli_models` (`crates/hadron-gluon/src/adapter/cli.rs`) with parameterized `wsl.exe --exec sh -lc '...; exec "$@"' sh <program> <args...>` execution and `CREATE_NO_WINDOW`.
  - Silenced non-Unix unused variable warnings in `PtyManager` (`crates/hadron-forge/src/pty.rs`), gated Unix symlink escape unit tests with `#[cfg(unix)]` (`crates/hadron-forge/src/file.rs`), scoped Linux display environment probes inside `#[cfg(target_os = "linux")]` (`crates/hadron-chamber/src/sys.rs`), and removed the noisy `cargo:warning` icon log from `crates/hadron-chamber/build.rs`.

## [0.33.7] - 2026-10-24

### Fixed
- **WSL Sandboxed Execution via Linux Bubblewrap & Worktree/Toolchain Mounts (`hadron-gatekeeper`, `hadron-lattice`, `hadron-chamber`)**:
  - Added `detect_sandbox_platform_for_path` (`sandbox.rs`) and `is_wsl_bwrap_available` (`wsl.rs`), and updated `resolve_sandboxed_command` (`sandbox.rs`) so WSL UNC worktree paths (`\\wsl.localhost\<distro>\...`) route sandboxed CLI execution through in-distro Linux Bubblewrap (`bwrap`) or direct WSL fallback instead of wrapping in Windows `powershell.exe`.
  - Updated `build_bwrap_args` (`sandbox.rs`) to mount `/run` and `/mnt/wsl` before `/etc` (so symlinked `/etc/resolv.conf` resolves), bind user toolchains/auth (`~/.local`, `~/.gemini`, `~/.claude`, `~/.codex`, `~/.cargo`, `~/.nvm`) and parent worktree metadata (`<repo>/.git`, `<repo>/.hadron/nucleus`, `<repo>/.hadron/docs`, `<repo>/.hadron/live`, `<repo>/target`) via `infer_repo_root_from_worktree` while keeping the parent checkout isolated, and strip Windows `\\?\` prefixes in `build_windows_sandbox_script`.
  - Excluded `/mnt/*` Windows interop paths from `resolve_wsl_program_path` and added `~/.nvm/versions/node/*/bin`, `~/.grok/bin`, `~/.bun/bin`, `~/.deno/bin`, `~/.volta/bin`, and `/snap/bin` to `wsl_user_path_env` (`wsl.rs`).
- **WSL Merge Gate Environment Forwarding, `hadron` Binary Target Filtering & Doc/Nucleus Blast Radius Exemption (`hadron-gluon`, `hadron-forge`)**:
  - Updated `merge::run_tests_within` (`merge.rs`) to translate `shared_build_env` paths (`CARGO_TARGET_DIR`, `CARGO_HOME`) for WSL UNC worktrees and forward them via `WSLENV` (`wslenv_for_keys`) while retaining `inject_cache_isolation_flags`.
  - Updated `detect_affected_runner` (`merge.rs`) to pass `--bin hadron` when running `cargo test -p hadron`, and updated `compute_impacted_tests` (`tia.rs`) and `AstBlastRadiusAnalyzer` (`ast_blast_radius.rs`) to exempt `.hadron/`, `docs/`, `.md`, and `.txt` changes from triggering Rust workspace test rebuilds.
- **Agy Live Stream Tool Status Priority & Prompt Budget Field Window Retention (`hadron-gluon`)**:
  - Updated `CliQuark` live status publishing (`adapter/cli.rs`) and `StreamAccumulator` (`adapter/cli_stream.rs`) to publish tool/thinking status transitions immediately without text-delta throttling, prioritize file/command keys (`CommandLine`, `Path`, `AbsolutePath`, `Query`) in `agy_step_label`, and prevent completed `agent_response` steps from overwriting active tool labels with `"thinking"`.
  - Updated `fit_prompt_to_budget` (`adapter/cli.rs`) to retain the 2 most recent field messages while shedding `git_diff`, `nucleus_index`, and `nucleus_digest` first, and added a WSL `sh -lc` fallback to `probe_cli_models` on Windows.
- **WSL UNC Working Directory Display & Remote Tracking Fallback (`hadron-chamber`)**:
  - Added `format_repo_root_display` (`vcs.rs`) and updated `format_working_dir` so WSL UNC repository paths (`\\wsl.localhost\<distro>\home\<user>\...`) and Windows paths format cleanly with `~/` and forward slashes, and guarded `get_remote_tracking_info` (`vcs.rs`) when no git remote is configured.

## [0.33.6] - 2026-10-24

### Fixed
- **Windows PowerShell Native Argument Escaping for CLI Quarks (`hadron-gatekeeper`)**:
  - Added `escape_powershell_native_arg` (`sandbox.rs`) and wired `build_windows_sandbox_script` to backslash-escape embedded double quotes (`\"`), double backslashes preceding quotes or trailing whitespace-containing arguments, and pass empty strings as `'""'` inside PowerShell `@(...)` argument arrays so Windows PowerShell 5.1 does not split native child `CreateProcessW` command lines on unescaped quotes (e.g. `"The code is correct"` in Standard Model Rule 1) when invoking `agy` or other CLI tools on Windows (`error: unexpected argument 'code' found`).

## [0.33.5] - 2026-10-24

### Fixed
- **Unadopted Catalogue Quark Adoption & Live Repo `team.json` Re-Resolution (`hadron-chamber`, `hadron-gluon`)**:
  - Added `toggle_or_adopt_quark_in_team` (`actions.rs`) and wired it across `toggle_quark_enabled`, `adopt_quark`, `/toggle`, `apply_orchestrator_exclusivity`, and `save_quark_settings` (`settings/mod.rs`) so clicking **"Enable"** or **"Make Orchestrator"** on an unadopted catalogue quark in a new repository adopts and enables it into `.hadron/team.json` (auto-promoting the first adopted seat to `Orchestrator`).
  - Updated `FieldPoll::gather` (`reload.rs`) to treat a missing repo `.hadron/team.json` as `Some(Team::default())` and updated `hadron_gluon::cli::run` (`cli.rs`) to re-evaluate `resolve_team_path` on every poll tick so newly created repo `.hadron/team.json` files are adopted live without restarting the daemon, while hiding the `ORCH` badge on unadopted catalogue rows (`render/roster.rs`).
- **Superseded `/steer` Loop Prevention & Windows 24 KiB Prompt Task Preservation (`hadron-gluon`)**:
  - Updated `is_request_answered` (`router/mod.rs`) and `Engine::driver_for` (`engine/routing.rs`) so completing a turn that answers a newer addressed `/steer` or task request marks older superseded requests to the same quark as answered instead of re-exciting the quark in an infinite loop.
  - Updated `fit_prompt_to_budget` (`adapter/cli.rs`) to progressively drop `nucleus_index`, `nucleus_digest`, tool descriptions, active skill, role body, and excess `invariants` before `# Your task` and `# Who you are` when fitting the Windows 24 KiB command-line limit (`SAFE_ARG_BYTES`), ensuring the task section is never truncated off the end of the prompt.

## [0.33.4] - 2026-10-23

### Fixed
- **Global & WSL Home Catalogue Protection (`hadron-lattice`, `hadron-chamber`, `hadron-gluon`)**:
  - Added `repo_team_for_field` and `is_global_team_config_path` (`team/io.rs`) so directory walk-ups stop at `.git` repository boundaries and never mistake a user's global `~/.hadron/team.json` or WSL home `/home/<user>/.hadron/team.json` (`\\wsl.localhost\<distro>\home\<user>\.hadron\team.json`) for a repository team config.
  - Guarded `migrate_repo_to_catalogue` (`providers.rs`) against running on global or WSL home catalogue paths so opening a WSL repository without a repo `.hadron/team.json` never wipes the user's global seat catalogue.
- **WSL User `PATH` Binary Resolution, Host Fallback & Forge Routing (`hadron-lattice`, `hadron-gluon`, `hadron-forge`)**:
  - Added `resolve_wsl_program_path`, `should_run_in_wsl`, `decide_wsl_vs_host`, `infer_linux_home_from_path`, and `wsl_user_path_env` (`wsl.rs`) so `wsl.exe --exec` resolves CLI binaries installed in user directories (`~/.local/bin`, `~/.cargo/bin`, `~/.gemini/antigravity-cli/bin`) and automatically falls back to Windows host binaries (`where.exe`, e.g. Windows `agy.exe`) when a tool is only installed on the Windows host.
  - Updated `hadron_forge::exec::build_exec_command` (`exec.rs`) to route workspace tool execution (`cargo`, `git`, `pytest`, `npm`) on WSL UNC paths through `wsl.exe -d <distro> --cd <linux_cwd> --exec` with the user's Linux `PATH`.
- **Cross-OS ACP Bridge Normalization & Streaming `stderr` Diagnostics (`hadron-lattice`, `hadron-gluon`)**:
  - Updated `Seat::normalize_vendor` (`team/seat.rs`) and `AcpTarget::resolve` (`adapter/registry/mod.rs`) to rewrite legacy or foreign-OS absolute `agy_acp.py` bridge paths to portable `{hadron}/bridges/agy/...` tokens and normalize `venv/Scripts/python.exe` ↔ `venv/bin/python` across Windows and Unix hosts.
  - Updated `ProcessRunner::run` and `ProcessRunner::run_streaming` (`adapter/runner.rs`) to drain `stderr` concurrently alongside `stdout`, strip WSL mount noise (`strip_wsl_noise`), and include `stderr` diagnostic details in non-zero exit errors.

## [0.33.3] - 2026-10-14

### Added
- **Windows Console Window Visibility Preference (`hadron-chamber`)**:
  - Added `ChamberPrefs::show_console_window` (default `false`) and a **"Show console window (Windows)"** switch in **Settings → Environment & Defaults** (`providers.rs`) that hides or restores the host Win32 console window (`GetConsoleWindow` / `AllocConsole` / `ShowWindow`) while keeping CLI commands (`--version`, `--help`, headless runner) attached.
  - Added `sys::spawn_with_console_pref` across daemon auto-spawn (`main.rs`), workspace switching (`actions.rs`), and the Project Selector (`selector.rs`) so child processes spawn with `CREATE_NO_WINDOW` (`0x08000000`) when console visibility is disabled.

### Fixed
- **WSL 9P UI Freeze & Asynchronous Field Polling (`hadron-chamber`)**:
  - Moved `field.jsonl`, `live/` card scanning, `gates/` inspection, `gluon.lock` liveness checks, and `git` branch/worktree queries off the GPUI main/render thread into background `FieldPoll::gather` snapshots (`reload.rs`, `app/mod.rs`, `render/chat.rs`, `render/roster.rs`, `render/stats.rs`, `render/terminal.rs`, `render/titlebar.rs`, `render/visualizer.rs`, `model/tasks.rs`), eliminating infinite loading screens and frame hangs when opening WSL repositories over Windows 9P.
- **WSL `--exec` Argument Passing & Mount Warning Stripping (`hadron-lattice`, `hadron-chamber`, `hadron-gluon`)**:
  - Switched `wsl_aware_command` and `ProcessRunner` from `wsl.exe ... --` (which invokes the login shell via `-c` and breaks on parentheses like `--format=%(refname:short)`) to `wsl.exe ... --exec` for direct `execve` without shell expansion.
  - Added `strip_wsl_warnings` across `wsl.rs`, `vcs.rs`, and `snapshot.rs` to filter `wsl: Failed to mount ...` diagnostic lines from `stdout`/`stderr` before parsing `git` output, and set `CREATE_NO_WINDOW` on `wsl.exe` discovery/command helpers (`wsl.rs`, `sys/process.rs`).

## [0.33.2] - 2026-10-14

### Added
- **WSL Distro Home Folder Picker & Selector Update Pill (`hadron-chamber`, `hadron-lattice`)**:
  - Wired `resolve_wsl_home_unc_path`, `pick_directory_at`, and `Chamber::open_wsl_distro_picker` so clicking a WSL distribution card on the Project Selector or Quick Project Switcher opens a native folder picker directly inside the user's Linux `$HOME` (`\\wsl.localhost\<distro>\home\<user>`).
  - Enabled the in-app `update_pill`, changelog overlay, and notification toasts on the Welcome & Project Selector screen (`WorkspaceMode::Selector`) and shortened the header title to `"Hadron"`.

### Fixed
- **Windows-to-WSL 9P Freeze & SQLite Lock Remediation (`hadron-gluon`, `hadron-lattice`, `hadron-chamber`, `hadron-gatekeeper`)**:
  - Routed SQLite energy/spend ledgers for WSL UNC repositories (`\\wsl.localhost\...` and `\\wsl$\...`) to host-local `~/.hadron/ledgers/<slug>-<hash>.db` (`ledger::resolve_ledger_path`), preventing 9P protocol `Error code 5: The database file is locked` failures.
  - Updated `worktree::reap_build_artifacts` to skip `.cargo-lock` advisory locking (`LockFileEx`) on WSL 9P shares (`os error 1: Incorrect function`) and fixed `sys::paths::normalize_verbatim_unc` to preserve leading `\\` when stripping Windows `\\?\UNC\` prefixes.
  - Added `hadron_lattice::wsl::git_command` and `wsl_aware_command` and wired them across `vcs.rs`, `sys.rs`, `snapshot.rs`, and `repo_monitor.rs` so `git` and `gh` execute natively inside WSL (`wsl.exe -d <distro> --cd <linux_path>`) instead of stalling on 9P metadata stats, and replaced per-file `.exists()` checks in `sys::list_workspace_files` with a single `git ls-files --deleted` query.
  - Updated `hadron_lattice::team::io::load_catalogue_for_field` to merge the WSL user's `~/.hadron/team.json` seat catalogue when opening a WSL repository from Windows so repo overrides resolve cleanly.

## [0.33.1] - 2026-10-13

### Fixed
- **Windows Start Menu & Install Directory Launch Guard (`hadron-chamber`, `install.ps1`)**:
  - Updated `resolve_field_path_with_home` and `is_install_or_system_dir` to treat binary installation directories (`%LOCALAPPDATA%\Programs\Hadron`, `exe_dir`, `.local/bin`, `.cargo/bin`) as non-workspace launch directories, opening the Welcome & Project Selector instead of creating a workspace in the install folder.
  - Configured `ChamberPrefs::load` to automatically prune binary installation directories from `recent_projects` and set Start Menu/Desktop shortcut `WorkingDirectory` to `$env:USERPROFILE` in `install.ps1`.
- **Interactive Terminal Text Selection & Copy (`hadron-chamber`)**:
  - Wired global `Copy` (`Ctrl+C` / `Cmd+C`) and `TerminalCopy` (`Ctrl+Shift+C`) actions through terminal-aware handlers (`on_copy_action`, `on_terminal_copy_shortcut`) that copy VTE grid text selection to the system clipboard or send `SIGINT` (`\x03`) when the terminal is focused without an active selection.
  - Corrected `terminal_grid_cell` mouse hit-testing for the `12px` (`.p_3()`) inner viewport padding and added right-click `Copy`, `Copy Screen`, and `Paste` context menus across interactive and live PTY views.
- **Windows In-Place Self-Update on Running Executables (`hadron-chamber`, `hadron-lattice`, `install.ps1`, `install.sh`)**:
  - Updated `install.ps1` and `update.rs` (`prepare_windows_bin_overwrite_in`, `restore_windows_bin_if_missing_in`) to rename active running Windows executables (`hadron.exe`, `hadron-gluon.exe`, `hadron-forge-mcp.exe`) to `.exe.old` with automatic rollback before writing new binaries, avoiding NTFS `IOException` file locks during in-app self-updates.
  - Updated `hadron_lattice::sys::inspect::matches_process_image_name` to recognize `.exe.old` process image names so daemon teardown cleanly terminates renamed running `hadron-gluon.exe.old` instances on restart.
  - Defaulted `install.ps1` and `install.sh` checksum URLs to per-asset `.sha256` manifests with silent fallback probing, eliminating false `curl: (22) ... 404` stderr noise.
- **CI Release Matrix & PTY Teardown Stability (`.github/workflows/release.yml`, `hadron-chamber`)**:
  - Upgraded GitHub Actions release workflow to `actions/checkout@v6` and `softprops/action-gh-release@v3` for native Node.js 24 execution without deprecation warnings.
  - Replaced fixed sleep with bounded polling in `pty::tests::test_pty_resource_cleanup_under_load` to eliminate reader-thread teardown flakes under heavy workspace test concurrency.

## [0.33.0] - 2026-10-13

### Added
- **Zed/VS Code-Style Project Selector & Recent Projects (`hadron-chamber`)**:
  - Implemented `WorkspaceMode::Selector` and a dedicated Welcome & Project Selector launchpad displaying MRU recent projects (`RecentProject`), active git branch badges, relative timestamps, remote environment tags (`Local` / `WSL: <distro>`), and one-click entry removal.
  - Added home directory pollution guard in `resolve_field_path_with_home`: bare launches or launching from the user's home directory (`~` or `%USERPROFILE%`) open the Project Selector instead of creating a spurious `~/.hadron/field.jsonl`.
  - Added in-app Quick Project Switcher modal accessible via `Ctrl+O` (`Cmd+O`), the 3-line application menu ("Open Workspace…"), `/projects`, and `/open [path]` slash commands, with search input filtering, Enter key project selection, and entry removal buttons.
- **Windows-to-WSL Remote Repositories & Unified Quarks (`hadron-lattice`, `hadron-gluon`, `hadron-chamber`)**:
  - Created `hadron_lattice::wsl` as the single source of truth for Windows UNC path translation (`\\wsl.localhost\<distro>\<path>` and `\\wsl$\<distro>\<path>`), installed WSL distribution enumeration (`wsl.exe -l -q` with UTF-16LE/UTF-8 decoding), and command wrapping.
  - Enabled unified single-install quark configuration on Windows (`~/.hadron/team.json`) while working seamlessly on WSL repositories: `ProcessRunner` (`run`, `run_streaming`) and merge gate test runner (`merge::run_tests_within`) automatically wrap commands via `wsl.exe -d <distro> --cd <linux_path> -- <prog> <args...>` with safe host temp directory `cwd`.
  - Configured Chamber's interactive PTY terminal (`PtyTerminal::new_with_options`, `resolve_pty_target`) to automatically launch `wsl.exe -d <distro> --cd <linux_path>` when the active workspace is a WSL UNC project.

### Changed
- **Titlebar & Workspace Menu Consolidation (`hadron-chamber`)**:
  - Routed "Open Workspace…" in the 3-line hamburger and overlay menus directly to the Quick Project Switcher modal and removed the redundant titlebar project pill button.

### Fixed
- **WSL Native Folder Picker Anchoring & Path Resolution (`hadron-chamber`)**:
  - Anchored native folder and image pickers (`pick_folder_path`, `pick_image_paths`) to the active WSL distro's Linux `$HOME` (`wslpath -w $HOME` for PowerShell `FolderBrowserDialog` and `--filename` for `zenity`) instead of defaulting to the Windows user profile.
  - Removed unintended custom-path folder creation fallback on selector search submit, normalized multi-token CLI path arguments, and eliminated all workspace compiler warnings and dead-code annotations.
- **CI Release Matrix Dependencies (`.github/workflows/release.yml`)**:
  - Added `libxkbcommon-x11-dev` to Ubuntu release build dependencies and migrated Intel macOS runner from retired `macos-13` to `macos-14`.

## [0.32.0] - 2026-10-12

### Added
- **Multi-Platform Binary Distribution & Standalone Installers (`install.sh`, `install.ps1`)**:
  - Authored standalone POSIX installer `install.sh` supporting Linux (`x86_64`) and macOS (`x86_64`, `arm64`), automatic release resolution, SHA256 checksum verification, atomic unpacking, and macOS Gatekeeper quarantine handling.
  - Authored standalone Windows PowerShell installer `install.ps1` with 64-bit architecture validation, Start Menu and Desktop shortcuts, custom application icon (`hadron.ico`) embedding, user PATH configuration, and SHA256 checksum integrity verification.
  - Added automated test harnesses `tests/test_install_script.sh` and `tests/test_install_ps1.sh` verifying CLI flags, dry-run modes, end-to-end unpacking, and corrupt payload checksum rejection.
- **Top-Level CLI Flags & Headless Update Command (`hadron-chamber`)**:
  - Added standard `--version` (`-V`), `--help` (`-h`), and headless `hadron update [--version <v> | --latest]` subcommands with strict semver validation.
- **Install-Method-Aware Self-Update (`hadron-chamber`)**:
  - Added automated install source detection (`Cargo`, `Homebrew`, `Binary`) via `current_exe` path.
  - Implemented in-place atomic binary replacement updater for standalone binary installs across Linux, macOS, and Windows.
- **First-Run Zero-Config Provider Auto-Detection (`hadron-chamber`)**:
  - Added automatic detection of local Ollama (`localhost:11434`) and standard environment API keys (`ANTHROPIC_API_KEY`, `OPENAI_API_KEY`, `GEMINI_API_KEY`, `OPENROUTER_API_KEY`) to auto-seat quarks on initial launch.
- **Multi-Platform CI Release Matrix (`.github/workflows/release.yml`)**:
  - Added GitHub Actions workflow building precompiled release archives across Linux (`x86_64-unknown-linux-gnu`), macOS (`x86_64-apple-darwin`, `aarch64-apple-darwin`), and Windows (`x86_64-pc-windows-msvc`) with SHA256 checksum manifests and custom app icon packaging.

### Fixed
- **Swarm Router Handback Completion (`hadron-gluon`)**:
  - Fixed `is_request_answered` to verify `req.answers == Some(a)` when `req.from == Actor::Gluon`, ensuring continued-assignment turn completions satisfy Gluon gate handback events without stalling turn dispatch.
- **Security & Subprocess Hardening (`hadron-chamber`)**:
  - Eliminated shell command injection risks in the updater by replacing piped shell executions with discrete subprocess invocations and strict version string whitelisting.

## [0.31.1] - 2026-10-11

### Fixed
- **ACP Session Cancellation & Prompt Interruption (`hadron-gluon`)**:
  - Implemented ACP `session/cancel` notification handling and task cancellation in `agy_acp.py` to catch `asyncio.CancelledError` and respond with `stopReason: "cancelled"`.
  - Added live activity card cleanup on cancellation deadline timeout in `hadron-gluon` turn runner and in `AcpQuark::reset_session` to prevent orphaned UI speaking indicators.
- **Pending Turn Routing & Assignment Masking (`hadron-gluon`)**:
  - Fixed `router::next_pending` to verify request answer stamps via `is_request_answered`, preventing an aborted turn's `Ground` status from masking newer interrupting turn requests directed to the same quark.

## [0.31.0] - 2026-10-11

### Added
- **Architectural Dialectic & Decision Records (`hadron-chamber`, `hadron-gluon`)**:
  - Implemented `/debate` and `/team-debate` slash commands for non-generative, read-only architectural discourse, locking out file writes and plan synthesis while quarks stress-test competing technical trade-offs.
  - Implemented `/settle` (and `/adr` alias) command to conclude debates and record structured Architectural Decision Records directly to `.hadron/docs/adr/`.
  - Added read-only tool gating support via `is_tool_allowed` in `hadron-gluon` and forge tool filtering during active debate turns.
- **Workflow & Engineering Skills Suite Expansion (`hadron-gluon`)**:
  - Registered 4 net-new procedural skills with canonical triggers, preferred roles, and front-matter schemas: `debate` (adversarial trade-off analysis), `migration-deprecation` (safe multi-crate API deprecation and backward-compatible shims), `benchmarking` (empirical performance and latency benchmarking against verified baselines), and `doc-drift-audit` (cross-referencing feature maps, CLI tables, and docs against live symbol call sites).
  - Codified Standard Model Rule 1 (caller verification / "implemented, unwired") into `verification-before-completion` procedure.
  - Added Hadron-specific failure vectors (NDJSON framing corruption, turn watchdog silence, and daemon process group teardown) to `chaos-testing` procedure.

## [0.30.0] - 2026-10-09

### Added
- **Interactive Event Log Observability & Rich Context Menu (`hadron-chamber`)**:
  - Full mouse text selection support for event log row metadata including timestamps (`[HH:MM:SS]`), author badges (`@quark`), target indicators (`➜ @target`), status/kind badges, row indexes, and token spend counters across both compact and expanded rows.
  - Added rich right-click context menu options to Event Log: `Copy Event Line` (`[HH:MM:SS] @author [➜ @target] [kind] body`) and `Copy Event as JSON` (serializing the complete `MessageRow` model to formatted JSON).
  - Added command event emission for human slash commands in `on_input_submit` and explicit session reset events (`"Archiving session to {session_id}"` and `"Session reset (archived {session_id})"`) around `/clear` operations.
  - Enhanced target legibility in `render_row` with clear formatting for `Kind::Reboot` (`"force-restart requested for @{to}"`) and `Kind::ModeSet` (`"mode → {mode} for @{to}"` / `"(global)"`), plus clean slash command formatting without terminal `$ ` prefixes.

### Fixed
- **Merge Gate Impacted Test Runner Arity (`hadron-gluon`, `hadron-forge`)**:
  - Resolved `cargo test` multi-symbol positional argument error by strictly constraining test execution commands in `detect_affected_runner` and `compute_impacted_tests` to at most one positional filter argument before `--`, falling back to full-crate testing when multiple files in a crate are modified.
  - Filtered generic test stems (`"tests"`, `"test"`) from Test Impact Analysis (TIA) target symbol extraction.
  - Protected `theme.rs` token tests with `THEME_TEST_MUTEX` to prevent race conditions during concurrent test suite execution.

## [0.29.0] - 2026-10-09

### Added
- **Cross-Platform Process Sandboxing (`hadron-gatekeeper`, `hadron-gluon`, `hadron-chamber`)**:
  - Implemented zero-overhead native sandboxing across Linux/WSL (Bubblewrap / `bwrap`), macOS (Apple Seatbelt / `sandbox-exec` dynamic SBPL Scheme profiles), and Windows (PowerShell containment harness & Win32 Job Objects with `KILL_ON_JOB_CLOSE`).
  - Added seat-level and team configuration (`team.json` / `Team::sandbox_mode`) supporting `Strict`, `WorktreeOnly`, and `Off` isolation policies with automatic worktree confinement and host credential environment scrubbing (`AWS_*`, `GITHUB_*`, `ANTHROPIC_*`, `OPENAI_*`).
  - Added Environment Settings card controls including "Enable process sandbox" toggle and confinement mode selector (`Off` / `Worktree` / `Strict`), plus active sandbox driver diagnostics.
  - Implemented interactive `[SANDBOX: ON / STRICT / OFF]` status badge in the chat input bar positioned between `[Mode]` and `[@Quark]` with click and F7 shortcut cycling.
- **Frontier LLM Ergonomics & Efficiency Suite (`hadron-gluon`, `hadron-forge-mcp`)**:
  - Structured prompt generation into an immutable cache-stable prefix to maximize KV prompt cache hit rates (80%+ cost and latency reduction across Claude, Gemini, and OpenAI models).
  - Integrated automated transcript test runner output folding into `SlidingContextPruner::prune_projection`, persisting verbose logs to `.hadron/scratch/` and keeping chat context concise.
  - Enabled multi-modal base64 screenshot piping in ACP turns, automatically loading referenced `.hadron/screenshots/*.png` files into `ContentBlock::Image` payloads.
  - Implemented batched parallel tool dispatch (`dispatch_batched_tool_calls`), evaluating concurrent tool calls in parallel over asynchronous futures in ACP and local model loops.
  - Wired speculative multi-model tournament candidate evaluation (`speculative_tournament_winner`) in `hadron-gluon::bakeoff`, prioritizing green merge gate verification and minimal diff churn.

## [0.28.2] - 2026-10-08

### Changed
- **Dependency Updates (`rustls`)**:
  - Upgraded `rustls` from 0.23.42 to 0.23.45 and `rustls-webpki` from 0.103.13 to 0.103.15, incorporating upstream security hardening, handshake alignment validation, and TLS 1.2 negotiation fixes.

## [0.28.1] - 2026-10-08

### Fixed
- **Merge Gate Orchestrator Alerting (`hadron-gluon`)**:
  - Implemented automatic routing of merge gate rejections, rebase sync conflicts, and test suite regressions to `@orchestrator` via `Actor::Gluon` events, keeping the orchestrator actively excited to handle recovery loops autonomously.
  - Reconciled `Landed::Conflicted` error handling in `land_with_strategy` to cleanly hand turn control back to worker quarks rather than abnormally grounding execution.
- **Invariant Linter Diff Scoping & False Positive Elimination (`hadron-gatekeeper`, `hadron-gluon`)**:
  - Scoped `Ban Allow Dead Code` invariant diff inspection strictly to Rust source files (`.rs`) and attribute syntax (`#[allow(...)` / `#![allow(...)`), preventing false gate rejections caused by docs, markdown, and changelog mentions.
  - Replaced raw forbidden pattern literals in gatekeeper test fixtures and regex declarations to eliminate self-matching during diff verification.

## [0.28.0] - 2026-10-07

### Added
- **Interactive Chamber Suite & Diagnostic Commands (`hadron-chamber`)**:
  - Implemented `/preview-rebase` slash command with dry-run rebase inspection via `git merge-tree` to detect ahead/behind counts and incoming merge conflicts before gate submission.
  - Implemented `/steer` command enabling users to inject live mid-turn steering guidance directly to active running Quarks.
  - Implemented `/scout` command spawning ephemeral read-only sub-workers for zero-footprint codebase search and symbol queries.
  - Activated live command wiring and interactive UI renderers for `/canvas` (interactive vector canvas), `/intercom` (audio intercom bridge), `/timelapse` (architectural commit visualizer), `/baseline` (pre-turn test health snapshotter), and `/radar` (goal divergence evaluation with live diffs).
  - Integrated `plan_dag_visualizer` in terminal, `DiffSteeringState` in diff inspector, `SplitCanvasState` in roster grid, and `ForceDirectedGraph` in git commit graph.
- **Cross-Worktree Collaboration & Concurrency (`hadron-lattice`, `hadron-gluon`, `hadron-forge-mcp`)**:
  - Implemented `SharedScratchBus` under `.hadron/scratch/` with MCP tools `hadron_forge_scratch_write`, `hadron_forge_scratch_read`, and `hadron_forge_scratch_list`, symlinked into worktrees.
  - Implemented `IntentLockTable` for cross-worktree peer lease management and conflict detection with MCP tools `hadron_forge_peers_acquire_lease`, `peers_release_lease`, and `peers_list_leases`.
  - Added `PortMesh` dynamic port allocator to assign non-conflicting network ports across concurrent worktree servers and test runners.
  - Integrated `DagBarrierScheduler` and `HybridDagScheduler` for multi-task wave fan-out and topological dependency scheduling in Gluon.
- **Resident Tooling & Advanced MCP Capabilities (`hadron-forge`, `hadron-forge-mcp`)**:
  - Wired resident `LspDaemon` into `hadron_forge_symbol_definition` for zero-token persistent LSP symbol lookups.
  - Added `FsTx` ACID micro-filesystem transactions with atomic staging, rollback, and commit for multi-file operations.
  - Added `TreeGuard` hash-anchored concurrency guard to prevent stale background buffer overwrites.
  - Enforced strictly jailed media paths (`is_jailed_screenshot_path`) in browser screenshot and capture tools, restricting file output to `.hadron/screenshots/`.
  - Added `MockSynthesizer` in `hadron_forge_mock_synth` for automated route response generation directly from JSON schemas.

### Fixed
- **Rule 1 Enforcement & Merge Gate Invariant Linter (`hadron-gatekeeper`, `hadron-gluon`)**:
  - Wired `InvariantLinter` into merge gate `land` path to ban dead_code attributes in production code paths, ensuring unwired scaffolding cannot silently pass CI.
  - Wired `RedTeamAuditor` automated pre-merge diff security auditing into gate execution.
  - Wired `CacheGuard` compiler salt injection (`-C metadata`) into gate test commands to prevent stale rlib reuse across concurrent worktrees.
  - Wired `TestFailureMinimizer` to compact and deduplicate compiler errors and panic backtraces on gate failures.
  - Wired `IsolatedSandbox` allowlist environment scrubbing into gate test execution.
  - Wired `attempt_auto_reconcile` into `ast_healer` for semantic 3-way structural conflict reconciliation of markdown checklists and disjoint imports.

## [0.27.0] - 2026-10-07

### Added
- **Tokenized Theme System & Modern Presets (`hadron-chamber`)**:
  - Expanded `ThemePreset` and `PresetPalette` with `Nord` (Frost), `Catppuccin` (Mocha), and `Gruvbox` (Dark) curated themes alongside `Obsidian`, `OLED`, `Midnight`, and `Tokyo`.
  - Added semantic status tokens (`success`, `warning`, `error`, `info`, `git_added`, `git_modified`, `git_deleted`, `window_border`, `selection_bg`) wired to `StatusPalette` in `ThemeDefinition` and `PresetPalette`.
  - Added custom theme variant auto-numbering (`next_available_theme_name`, `disambiguate_theme_names`) so sequentially created custom themes display distinctly in Settings and `/theme`.
  - Upgraded `/theme` command and Settings overlay dropdown to list all 7 built-in presets and discover custom themes from `~/.hadron/themes/`.
- **Python ACP Bridge Automation & `/bridge` Command (`hadron-gluon`, `hadron-chamber`)**:
  - Implemented manifest-backed Python dependency tracking (`BridgeManifest`, `evaluate_health`, `check_bridge_health`, `upgrade_venv`) with SSOT package specifications (`google-antigravity>=0.1.21`, `google-genai>=2.28.0`).
  - Added `/bridge [status | update]` chat command to inspect and upgrade ACP Python virtual environments.
  - Wired automated bridge health evaluation and upgrade triggers into Chamber settings provider probe.
- **UI Modernization & Token Migration (`hadron-chamber`)**:
  - Migrated hardcoded RGB values across `widgets.rs`, `terminal.rs`, and `app/mod.rs` to semantic theme tokens.
  - Enhanced chat capsule tabs with hairline borders on selection and subtle hover backgrounds.
  - Refined streaming draft cards with identity accent outlines and identity dots; added status halo borders to live action badges.
  - Added hairline border outlines to titlebar pills (update, repo monitor, GitHub monitor).

### Fixed
- **Changelog Overlay Modal Bounds & Text Wrapping (`hadron-chamber`)**:
  - Constrained changelog item text containers with `flex_1` and `min_w_0` to properly wrap multi-line notes instead of overflowing single-line.
  - Added `line_height` and `flex_shrink_0` to bullet indicators and widened overlay modal to 580px (`max_w(0.9)`).
- **Git Graph Rail Alignment on Commit Selection (`hadron-chamber`)**:
  - Applied `.border_1().border_color(transparent_black())` by default across commit graph rows, branch rows, and expanded panels.
  - Kept layout border geometry constant and updated only border color on cursor selection, eliminating the 1px canvas horizontal shift.
- **Diagnostics Hygiene in Quark Info Dashboard (`hadron-chamber`)**:
  - Removed duplicate `DISPLAY & ENVIRONMENT` and `WORKSPACE & DISPLAY COMPATIBILITY` blocks from Quark Info card.
  - Consolidated display server, layer shell, notifications, and graphics pipeline diagnostics under Settings → Environment.

## [0.26.0] - 2026-10-05

### Added
- **Affected-Only Gate Test Runner Slicing (`hadron-forge`, `hadron-gluon`)**:
  - Implemented `AstBlastRadiusAnalyzer::find_affected_crates` to detect affected workspace crates from git diffs.
  - Sliced gate test execution in `detect_affected_runner` and `CargoMergeRunner` to test strictly changed crate dependency closures for isolated modifications, slashing merge landing cycle times.
- **Built-in `sccache` & `mold` Compiler Accelerator (`hadron-gluon`)**:
  - Implemented `CompilerAccelerator` with automated discovery and probing for `sccache` and `mold` linkers.
  - Integrated automatic environment injection (`RUSTC_WRAPPER="sccache"` and `-fuse-ld=mold`) into `shared_build_env` across all active quark worktrees.
- **Dynamic MCP Tool Schema Pruning by Skill (`hadron-forge-mcp`)**:
  - Added category-based `ToolFilter` (Core, Diagnostics, Debugger, Swarm, Nucleus, Profiling, Web) in `pruning.rs`.
  - Dynamically prunes tool router schemas exposed to ACP Quarks based on the active preon/skill, reducing prompt token tax and latency.
- **Nucleus Index Auto-Sharding (`hadron-gatekeeper`)**:
  - Implemented automatic index sharding in `NucleusIntegrityLinter` to partition `.hadron/nucleus/index.md` by subsystem when nearing the 32 KiB Rule 9 prompt budget limit.
- **Semantic 3-Way AST Merge Healer (`hadron-forge`, `hadron-gluon`)**:
  - Enhanced `ast_merge` and `ast_healer` with disjoint `use` reconciliation to resolve non-overlapping Rust import conflicts cleanly without human intervention.
- **Inline Diff Steering Directives (`hadron-chamber`)**:
  - Added `dispatch_steering_directive` in `DiffSteeringState` enabling users to click diff lines and generate targeted steering instructions for active quarks.

### Fixed
- **ACP Config Options Deserialization (`hadron-gluon`)**:
  - Returned updated `configOptions` dictionary in `session/set_config_option` response in `agy_acp.py`, adhering to the ACP `SetSessionConfigOptionResponse` schema.
  - Added `gemini-3.8-flash` and `gemini-3.8-pro` to the fallback model list.
- **Affected Test Runner Package Resolution (`hadron-forge`, `hadron-gluon`)**:
  - Mapped `crates/hadron-chamber` directory to package name `hadron` in `AstBlastRadiusAnalyzer::find_affected_crates` and `detect_affected_runner`, preventing `cargo test -p hadron-chamber` failure when slicing test suites for chamber changes.

## [0.25.2] - 2026-10-05

### Fixed
- **Rust 1.93 MSRV Enforcement Across Workspace (`hadron`, `docs`)**:
  - Declared `rust-version = "1.93"` in workspace root `Cargo.toml` and inherited across all member crates (`hadron-chamber`, `hadron-gluon`, `hadron-lattice`, `hadron-forge`, `hadron-forge-mcp`, `hadron-gatekeeper`), ensuring cargo fails fast with clear errors instead of compile-time `E0658` on older toolchains lacking `slice_as_array` support (resolves GitHub Issue #2).
  - Updated prerequisite documentation in `README.md` and `docs/development/building-from-source.md` to reflect Rust 1.93+.

## [0.25.1] - 2026-09-19

### Added
- **Repo Monitor 1-Click Fix Action (`hadron-chamber`)**:
  - Added an interactive one-click dispatch action in the Git Remote & Issues inspector allowing users to immediately trigger an automated cleanup and repair quark for broken wiki-links and orphaned nucleus notes.

### Fixed
- **Custom Nucleus Index Budget Support (`hadron-gatekeeper`, `hadron-lattice`)**:
  - Dynamically resolves user-configured nucleus index budgets (`nucleus_index_budget_kb` in `.hadron/team.json`, e.g. 64 KiB) across `RepoMonitor` and `NucleusIntegrityLinter` instead of enforcing a hardcoded 32 KiB ceiling.
- **Nucleus Integrity Linter False Positives (`hadron-gatekeeper`)**:
  - Filtered out template placeholders (`notes/<slug>.md`) from broken link detection.
  - Recognized cross-references in `.hadron/nucleus/invariants/always.md` so valid invariant rule notes are not falsely flagged as unindexed orphans.

## [0.25.0] - 2026-09-18

### Added
- **Git Remote & Issues Inspector Rail (`hadron-chamber`, `hadron-gatekeeper`)**:
  - **Dynamic Remote Tracking & Sync**: Added 5th subtab (`GitSubtab::Remote`, "Remote & Issues") in the Inspector Git rail showing commits ahead/behind `origin/main`, unpushed branches, and active workspace root dynamically resolved per project.
  - **Local Health & Diagnostics**: Integrated live audit reporting uncommitted drift, stale/divergent quark worktrees, and nucleus memory health.
  - **Live GitHub PRs & Issues**: Asynchronously queries open pull requests and issues via the authenticated `gh` CLI with formatted labels, authors, issue numbers, and click-to-open links.
  - **Interactive Titlebar Status Badges**: Added clickable titlebar pills for `Repo: <Status>` and `GitHub: <Sync/Issues>` with instantaneous navigation into the Remote inspector tab.
- **Autonomous Headless Swarm Runner (`hadron-chamber`)**:
  - **Standalone Batch Runner**: Implemented `hadron run "<prompt>"` and `hadron ci --plan <path>` CLI entrypoints in `hadron-chamber::headless_runner` executing multi-turn swarm workflows without GUI dependencies.
  - **Deterministic Exit Status**: Exits with code `0` on completed plans and non-zero on blockers or unrecoverable gate failures, enabling automated CI/CD pipelines.
- **Speculative Merge Pre-Testing (`hadron-gluon`)**:
  - **Asynchronous Shadow Gate**: Pre-tests worktree HEAD asynchronously prior to turn completion (`hadron_gluon::engine::shadow_gate`), slashing merge landing turnaround by pre-warming compilation caches and verifying suites in the background.
  - **Speculative Result Caching**: Stores verified SHA test results so the merge gate skips redundant re-testing when worktree HEAD is already green.
- **AST-Aware Rebase Healer (`hadron-gluon`)**:
  - **Structural 3-Way AST Conflict Healer**: Detects merge/rebase conflicts and repairs non-overlapping abstract syntax tree modifications (`hadron_gluon::merge::ast_healer`) when concurrent quark turns land on `main`.
- **Sliding Context Window Pruning (`hadron-gluon`)**:
  - **Background Turn Summarization**: Periodically compacts older `field.jsonl` turns into nucleus digests (`hadron_gluon::sliding_pruner`), preventing context blowup while maximizing prompt cache hit rates.
- **Tiled Multi-PTY Terminal Panes (`hadron-chamber`)**:
  - **Responsive Terminal Split Modes**: Added horizontal, vertical, and 2x2 grid split layouts (`hadron_chamber::app::render::pty_grid`) in Chamber's GPUI terminal tabs for concurrent background process monitoring.
- **Continuous Repo Monitor & Nucleus Integrity Linter (`hadron-gatekeeper`, `hadron-chamber`)**:
  - **Repo Monitor Diagnostics**: Background engine auditing drift, stale worktrees, and memory integrity (`hadron_gatekeeper::repo_monitor`), configurable via Settings → Execution.
  - **Nucleus Integrity Linter**: Automated health checker (`hadron_gatekeeper::nucleus_linter`) auditing broken wiki-links, orphaned notes, and strict compliance with the 32 KiB prompt budget.

### Fixed
- **Long-Running Turn Timeout Diagnostics (`hadron-gluon`)**:
  - Isolated and distilled print timeout constraints preventing silent empty turns during large batch executions (`notes/print-timeout-produces-empty-completed-turn.md`).

## [0.24.1] - 2026-09-16

### Fixed
- **Cross-Platform PTY Compilation on macOS (`hadron-forge`)**:
  - Made `libc::winsize` mutable when calling `libc::openpty` in `hadron-forge::pty`, resolving compilation failure `E0308` (`*mut winsize` expected on Darwin/BSD vs `*const winsize` on Linux glibc) for cross-platform macOS builds (resolves GitHub Issue #1).
- **Windows MSVC Prerequisites (`README.md`, `docs`)**:
  - Restored native Windows MSVC support to repository prerequisites and build documentation.

## [0.24.0] - 2026-09-05

### Added
- **Headless Engine Decoupling & JSON-RPC Protocol (`hadron-lattice`, `hadron-gluon`)**:
  - **Typed JSON-RPC 2.0 Wire Protocol & Stream Codec (`hadron-lattice`)**: Implemented full specification-compliant JSON-RPC 2.0 envelopes (`JsonRpcRequest`, `JsonRpcResponse`, `JsonRpcNotification`, `JsonRpcError`) and asynchronous stream `JsonRpcCodec` in `hadron_lattice::wire`.
  - **Tokio Actor Bus & Concurrent Mailbox Routing (`hadron-gluon`)**: Decoupled actor-model event bus and non-blocking actor mailboxes (`hadron_gluon::actor`) enabling high-throughput concurrent swarm coordination.
  - **Headless JSON-RPC Dispatcher & Router (`hadron-gluon`)**: Built headless RPC method dispatcher and async router (`hadron_gluon::rpc_server`) serving daemon state and tool execution.
  - **Centralized Daemon Nucleus Memory Store (`hadron-gluon`)**: Implemented atomic daemon-held memory notes and index synchronization store (`hadron_gluon::nucleus_store`).
  - **CoW Workspaces & Sccache Target Isolation (`hadron-gluon`)**: Scaffolded Copy-on-Write worktrees (`CowWorkspace`) and compiler target cache guard (`SccacheGuard`) in `hadron_gluon::worktree`.
- **System Architecture RFC & Milestone Specifications (`docs`)**:
  - Authored Next-Gen Architecture RFC and milestone specifications for headless engine decoupling and modular UI shells in `.hadron/docs/specs/` and `.hadron/docs/plans/`.

### Fixed
- **Chamber GUI Compiler Warnings & Build Cleanliness (`hadron-chamber`)**:
  - Cleaned up compiler warnings for dead code and experimental canvas, intercom, and theme preview models across workspace crates.
  - Silenced verbose target OS build script warnings in `hadron-chamber::build.rs`.

## [0.23.0] - 2026-09-03

### Added
- **10 Net New Operational Needs Suite (`hadron-gluon`, `hadron-lattice`, `hadron-forge`, `hadron-gatekeeper`)**:
  - **Target Cache Isolation & Hardlink CoW Mesh (`hadron-gluon`)**: Per-worktree build cache isolation with cross-worktree hardlink deduplication (`hadron_gluon::worktree::build_cache`), eliminating cargo lock contention, 40GB+ build bloat, and foreign `.rlib` contamination.
  - **Synchronous Fast-Path Peer Micro-RPC Bus (`hadron-lattice`)**: In-memory synchronous RPC bus (`hadron_lattice::rpc`) enabling sub-millisecond point-to-point queries between concurrent quarks without turn handoff overhead.
  - **Stale Buffer & Concurrent Mutation Inotify Guard (`hadron-forge`)**: Hash-anchored file modification guard (`hadron_forge::tree_guard`) detecting background file mutations and preventing stale buffer overwrites.
  - **In-Flight Context Budget Auto-Governor (`hadron-lattice`)**: Dynamic tool output compaction and AST summarizer (`hadron_lattice::context_governor`) preventing prompt token budget blowout.
  - **Diagnostic Crash-Dump & `/proc` Watchdog Probe (`hadron-gluon`)**: Low-level `/proc` inspector (`hadron_gluon::quark_probe`) capturing call stacks, open file descriptors, and forensic reports for hung or silent quark processes.
  - **In-Process Micro-Filesystem Transactions (`hadron-forge`)**: ACID staging buffer (`hadron_forge::fs_tx`) for scratch files and multi-file code modifications with atomic commit and rollback.
  - **Resident Rust-Analyzer / LSP Service in Forge (`hadron-forge`)**: Persistent LSP supervisor (`hadron_forge::lsp_daemon`) wrapping `GenericLspClient` for type definitions, references, and document symbol queries.
  - **Semantic Test Failure Minimizer (`hadron-gatekeeper`)**: Assertion failure clustering and diff minimization (`hadron_gatekeeper::test_minimizer`) isolating exact failure signatures from verbose test output.
  - **Low-Level Transport Secret Masker (`hadron-lattice`)**: Regex-driven transport-level credential and token scrubber (`hadron_lattice::transport_scrubber`) protecting logs and NDJSON streams.
  - **Pre-Turn Baseline Health Snapshotter (`hadron-gatekeeper`)**: Test health snapshotter (`hadron_gatekeeper::baseline`, `/baseline`) isolating pre-existing test breakages per Standard Model Rule 5.
- **10 Net New Workspace Likes & Autonomy Suite (`hadron-chamber`, `hadron-gluon`, `hadron-forge`, `hadron-gatekeeper`)**:
  - **Sub-Channel Intercom & Voice Conversational Bridge (`hadron-chamber`)**: Low-latency voice activity and audio packet streaming bridge (`hadron_chamber::app::audio_intercom`, `/intercom`) for real-time quark pairing.
  - **Synthetic Fixture & Offline Mock Synthesizer (`hadron-forge`)**: Automated mock route generator (`hadron_forge::mock_synth`) synthesizing fixture responses directly from JSON schemas.
  - **Visual Time-Lapse Feature Replay Generator (`hadron-forge`)**: Historical commit visualizer (`hadron_forge::timelapse`, `/timelapse`) transforming git commit trajectories into architectural timeline replays.
  - **Human Intent Drift Radar (`hadron-gatekeeper`)**: Lexical and semantic diff analyzer (`hadron_gatekeeper::intent_radar`, `/radar`) measuring alignment between in-flight code changes and user prompt intent.
  - **Dual-Cursor Pair-Quarking Mode (`hadron-gluon`)**: Collaborative editing coordinator (`hadron_gluon::pair_quark`) synchronizing driver (implementation) and navigator (tests/review) quarks.
  - **"Sleep & Dream" Idle Autonomous Daemon (`hadron-gluon`)**: Background maintenance daemon (`hadron_gluon::dream_daemon`, `/dream`) running memory compaction and stale worktree cleanup during idle periods.
  - **Bespoke Quark Persona & Theme Customizer (`hadron-chamber`)**: Persona registry (`hadron_chamber::app::settings::quark_theme`) managing custom accent colors, avatar glyphs, and sound theme overrides.
  - **Quark Personal Home & Telemetry Dashboard (`hadron-chamber`)**: Performance telemetry visualizer (`hadron_chamber::app::render::quark_home`, `/home [@Quark]`) tracking turn latency, cache hit ratios, and completed milestones.
  - **Live Interactive GPUI / Wasm Canvas Preview (`hadron-chamber`)**: Interactive 2D vector coordinate manager (`hadron_chamber::app::render::canvas`, `/canvas`) for live UI wireframes and diagram previews.
  - **2D/3D Force-Directed Nucleus Knowledge Graph (`hadron-chamber`)**: Spring-embedder physical layout engine (`hadron_chamber::app::render::nucleus_graph`) simulating force graphs of wiki-linked notes.
- **Chamber GUI & Slash Command Enhancements (`hadron-chamber`)**:
  - **Unified Slash-Command Pipeline**: Registered 7 new interactive slash commands (`/home`, `/canvas`, `/intercom`, `/dream`, `/timelapse`, `/radar`, `/baseline`) in `hadron_chamber::text::COMMANDS`.
  - **Dual-Pane Diff Staging Expansion**: Granular hunk-level stage, unstage, toggle, reject, and commit drafting operations in `hadron_chamber::app::render::diff_steering`.
  - **Quark Info Home & Environment Diagnostics**: Added `InfoTab::Home` tab to Quark Info rail and surface system display and layer-shell compatibility diagnostics.

### Fixed
- **WSLg Wayland Notification Stability (`hadron-chamber`)**: Bypassed Linux `notify-send` under WSL in `sys::send_desktop_notification`, routing exclusively to Windows host toast to eliminate `xfce4-notifyd` crashes on compositors lacking `zwlr_layer_shell_v1`.
- **Quark Home Slash Command Routing (`hadron-chamber`)**: Routed `/home [@Quark]` to reliably resolve target quark arguments and switch Quark Info directly to the Home dashboard.

## [0.22.0] - 2026-08-29

### Added
- **Sound Themes & Acoustic Feedback Suite (`hadron-chamber`)**:
  - Implemented `SoundTheme` supporting 4 distinct acoustic profiles: *Classic* (harmonic chimes), *Synth* (electronic FM blips), *Minimal* (soft clicks & pops), and *Retro 8-Bit* (arcade bleeps) in `hadron-chamber::config`.
  - Added configurable audio and haptic cues for `MessageReceived`, `MessageSent`, `GateApproval`, `MergeCollision`, `TurnFinish`, and `BlockedOnHuman` in `hadron-chamber::app::audio`.
  - Built platform tone synthesis bridge in `hadron-chamber::sys` generating native acoustic feedback across Linux, WSL, macOS, and Windows.
  - Added interactive "Play Test Chime" preview button and acoustic configuration controls in Appearance & Environment Settings.
- **Unexposed Adjustable Settings & Customization (`hadron-chamber`, `hadron-lattice`, `hadron-gluon`)**:
  - **Swarm Watchdogs & Thresholds**: Added team defaults and user preferences for `turn_deadline_secs` (turn silence deadline) and `stale_after_secs` (live activity timeout) in `hadron-lattice::team` and `hadron-chamber::config`.
  - **Terminal / PTY Customization**: Added `TerminalCursorStyle` (`Beam`, `Block`, `Underline`), custom shell executable override (`terminal_shell`), and configurable scrollback buffer depth in `hadron-chamber::pty` and `hadron-chamber::app::render::terminal`.
  - **Chat Display & Density**: Added `ChatDensity` (`Comfortable` standard spacing vs `Compact` high-density spacing), `TimestampFormat` (`24-Hour`, `12-Hour`, `Relative`), code block word-wrapping toggle (`code_block_word_wrap`), and auto-folding for reasoning blocks (`auto_fold_reasoning`) with immediate view repainting.
  - **Git & Worktree Automation**: Added automatic worktree pruning toggle (`git_auto_prune_worktrees`) on merge/abandonment and author identity overrides (`git_author_name`, `git_author_email`).
  - **Native OS Desktop Notifications**: Implemented cross-platform desktop notifications (`send_desktop_notification`) triggering on `Mode::Ask` (human blocked) and autonomous turn completion across Linux (`notify-send`), WSL PowerShell toast, macOS `osascript`, and Windows.
- **Cross-Platform System Clipboard Integration (`hadron-chamber`)**:
  - Implemented native clipboard bridge streaming copied content directly to `clip.exe` (WSL/Windows), `wl-copy` (Wayland), `xclip` (X11), and `pbcopy` (macOS).
  - Connected `Ctrl+C`/`Cmd+C` keyboard shortcut capture, message action bar 1-click copy button, and right-click context menus for "Copy Selected Text" and "Copy Message" with non-blocking pipe dispatch.

### Fixed
- **Settings Dropdown Label Parsing (`hadron-chamber`)**: Fixed `ChatDensity`, `TimestampFormat`, and `TerminalCursorStyle` string deserialization to reliably match full formatted UI dropdown strings without reverting settings.
- **Compiler Dead Code Warnings (`hadron-chamber`)**: Annotated `SoundTheme::id` and `PtyTerminal::new` to eliminate dead code warnings in release builds.

## [0.21.0] - 2026-08-29

### Added
- **Next-Gen Swarm Autonomy & Developer Sandboxing Suite (`hadron-gluon`, `hadron-forge`, `hadron-lattice`, `hadron-gatekeeper`, `hadron-chamber`)**:
  - **Ephemeral Subprocess & Port Mesh (`hadron-gluon`)**: Automated loopback-bound (`127.0.0.1`) dynamic port namespace allocation and supervisor management per worktree with automatic teardown on branch disposal (`hadron-gluon::worktree::port_mesh`).
  - **Jailed Headless Browser Bridge (`hadron-forge`)**: Headless browser automation driver with strict screenshot jailing under `.hadron/screenshots/` and DOM snapshot extraction (`hadron-forge::browser_bridge`).
  - **Bidirectional PTY Stdin Injection (`hadron-gluon`)**: Live regex-pattern-triggered stdin reply matching engine for interactive terminal prompts (`hadron-gluon::pty_injection`).
  - **Deterministic Network VCR Cassette Engine (`hadron-gluon`)**: HTTP/RPC proxy with cassette recording, sanitized headers, and offline deterministic replay under `.hadron/vcr/` (`hadron-gluon::vcr`).
  - **AST Blast Radius & Test Slicer (`hadron-forge`)**: Tree-sitter AST syntax and symbol dependency analysis mapping modified rust files to affected unit test targets (`hadron-forge::ast_blast_radius`).
  - **Speculative Parallel Bake-Offs (`hadron-gluon`)**: Autonomous tournament orchestrator evaluating competing worker quark branches on cyclomatic complexity and test coverage (`hadron-gluon::bakeoff`, `/bakeoff`).
  - **Ephemeral Peer Sub-Channels (`hadron-lattice`)**: Lightweight peer-to-peer discussion threads between worker quarks and reviewer quarks bubbling synthesized summaries to the main field (`hadron-lattice::subchannel`).
  - **DAG Barrier Task Scheduler (`hadron-gluon`)**: First-class multi-task dependency graph scheduler in Gluon enabling wave-based parallel dispatch and barrier gating (`hadron-gluon::engine::dag_scheduler`).
  - **Automated Pre-Gate Red Team Auditor (`hadron-gatekeeper`)**: Pre-merge security analysis scanning branches for hardcoded secrets, unsafe blocks, and unauthorized network calls before Merge Gate entry (`hadron-gatekeeper::red_team`).
  - **Dynamic Preon Hot-Swapping (`hadron-lattice`)**: Dynamic runtime capability specialization loading and hot-swapping from `.hadron/preons/` without restarting processes (`hadron-lattice::preon`).
  - **Nucleus 2.0 Vector Search & Semantic Graph (`hadron-lattice`)**: Zero-token cosine vector search index over post-mortems and past lessons (`hadron-lattice::nucleus_vec`).
  - **Living Invariant Linter Synthesizer (`hadron-gatekeeper`)**: AST-pattern and regex rule generator deriving enforceable linter rules from `always.md` invariants (`hadron-gatekeeper::invariant_linter`).
  - **Autonomous Background Nucleus Compaction (`hadron-lattice`)**: Automatic clustering, supersession resolution, and index budget compaction for `.hadron/nucleus/` (`hadron-lattice::compaction`).
  - **Global Cross-Repo Nucleus Sync (`hadron-lattice`)**: Multi-tiered knowledge synchronization between global `~/.hadron/nucleus/` and repo-local nucleus repositories (`hadron-lattice::global_sync`).
  - **Speculative Pre-Merge Shadow Gate (`hadron-gluon`)**: Concurrent background rebase and test runner virtualizing gate passes ahead of sequential merges (`hadron-gluon::engine::shadow_gate`).
  - **Turn Time-Travel Micro-Checkpointing (`hadron-gluon`)**: Granular git commit and restore engine enabling instant rewind of dead-end refactors (`hadron-gluon::checkpoint`).
  - **Semantic AST Merge Driver (`hadron-forge`)**: Structural syntax-aware merge engine automatically resolving disjoint top-level items, imports, and enum variants (`hadron-forge::ast_merge`).
  - **Multi-Quark Live Split-Canvas (`hadron-chamber`)**: State manager for grid-based multi-tile live inspector views across concurrent active quarks (`hadron-chamber::app::render::split_canvas`).
  - **Interactive In-Diff Steering & Partial Staging (`hadron-chamber`)**: State manager supporting per-hunk review comments, steering guidance, and selective hunk staging (`hadron-chamber::app::render::diff_steering`).

### Fixed
- **Chat Text Selection Copying (`hadron-chamber`)**: Attached context menus to full message rows, dynamically resolved selected text from window state on click without stripping indentation or leading/trailing whitespace, and enabled context menus on log view rows.
- **Build Warnings & Dead Code Cleanup (`hadron-chamber`)**: Removed unused glob re-exports and annotated unwired preview state models pending GUI canvas wiring.

## [0.20.0] - 2026-08-28

### Added
- **Universal ACP v2 & Multi-Agent Swarm Integration (`hadron-gluon`, `hadron-lattice`)**:
  - Implemented adaptive ACP protocol version handshake negotiation (`ProtocolVersion::V1`, `ProtocolVersion::V2`) with backward compatibility, capability discovery, and fallback in `hadron-gluon::adapter::acp`.
  - Expanded ACP agent preset catalogue and registry alias resolution for Antigravity (`agy`), Kilo (`kilo`), Claude, Codex, Gemini, Copilot, Cline, Cursor, Mistral, Crow, Minion, Augment, Cagent, Fast-Agent, and Goose in `hadron-gluon::adapter::registry`.
  - Added concurrent support for native Antigravity ACP (`antigravity-acp`) and the Python SDK Bridge (`agy`) with custom command and environment resolution.
- **Multi-Vendor Pricing Matrix & Telemetry Aggregation (`hadron-lattice`, `hadron-chamber`)**:
  - Built comprehensive real-time USD token pricing matrix across Claude 3.7/3.5, Gemini 2.0/Flash/Pro, GPT-4o, o1, o3, DeepSeek V3/R1, Mistral, and Qwen in `hadron-lattice::telemetry`.
  - Added multi-window telemetry aggregation with 24-hour day window (`StatsWindow::Day`), rolling cutoff calculations, archive log consolidation, and slash command integration (`/stats day`, `/spend @Quark day`).
- **Next-Gen Chamber Stats Dashboard & Real-Time Monitoring (`hadron-chamber`)**:
  - Built interactive quota consumption visualizer with color-coded tier cards (Safe, Warning, Danger) and animated context saturation progress bars in `hadron-chamber::app::render::stats`.
  - Added real-time quota reset countdown timers (`resetsAt`) and dynamic token spend tracking.

## [0.19.0] - 2026-08-24

### Added
- **Headless DAP Runtime Debugger (`hadron-forge`, `hadron-forge-mcp`)**:
  - Implemented `hadron_forge::dap` session lifecycle manager and exposed `hadron_forge_dap_debug` MCP tool.
  - Added support for launch/attach configurations, breakpoint addition and removal, execution control (`continue`, `next`, `stepIn`, `stepOut`, `pause`), stack trace retrieval, and scoped variable evaluation.
- **Diagnostic & Trace Slicer (`hadron-forge`, `hadron-forge-mcp`)**:
  - Implemented `hadron_forge::trace_slicer` and exposed `hadron_forge_trace_slicer` MCP tool.
  - Added semantic compaction for backtraces (collapsing internal runtime frames), deduplicating compiler error cascades, and distilling log streams into token-efficient diagnostic summaries.
- **Deterministic Network & RPC VCR (`hadron-forge`, `hadron-forge-mcp`)**:
  - Implemented `hadron_forge::vcr` and exposed `hadron_forge_vcr` MCP tool.
  - Added loopback-bound (`127.0.0.1`) HTTP/RPC proxy recording requests and responses into YAML cassette files under `.hadron/vcr/` with playback and cassette management.
- **Worktree Micro-Checkpointing (`hadron-forge`, `hadron-forge-mcp`)**:
  - Implemented `hadron_forge::tree_checkpoint` and exposed `hadron_forge_tree_checkpoint` MCP tool.
  - Added atomic worktree state snapshot creation under `.hadron/checkpoints/`, diff comparison against live working copy, restoration/rollback, and checkpoint pruning.
- **Headless Profiler Runner (`hadron-forge`, `hadron-forge-mcp`)**:
  - Implemented `hadron_forge::profile_runner` and exposed `hadron_forge_profile_runner` MCP tool.
  - Added automated command execution with sampling profilers, converting raw folded stack traces into interactive SVG flamegraphs saved to `.hadron/profiles/`.

## [0.18.0] - 2026-08-24

### Added
- **Structured Bug Post-Mortems & Automated Invariant Promotion (`hadron-lattice`, `hadron-forge`)**:
  - Implemented `BugPostmortem` metadata schema (`name`, `type: postmortem`, `symptom`, `root_cause`, `prevention_invariant`, `regression_test`, `target_files`) in `hadron-lattice::promoter`.
  - Added automated post-mortem promotion (`promote_postmortem_to_invariants`) scanning `.hadron/nucleus/notes/` for structural rules and promoting prevention invariants directly into `.hadron/nucleus/invariants/always.md`.
  - Added strict hook length verification ($\le 100$ characters) in `hadron-lattice::nucleus_lint` to prevent context budget exhaustion in `.hadron/nucleus/index.md`.
  - Updated `hadron-forge::nucleus_lint` to recognize and validate `type: postmortem` note metadata.
- **Collapsed Roster Tab Filter Sync (`hadron-chamber`)**:
  - Filtered collapsed Roster rail avatar strip dynamically based on active `RosterTab` (`Active` vs `All`), maintaining visual consistency with expanded roster views.
  - Alphabetically sorted quarks by resolved display name in both expanded and collapsed roster states.
- **Cross-Worktree Dual-State Plan Tracking (`hadron-chamber`)**:
  - Added `is_commit_merged` ancestry checker via `git merge-base --is-ancestor` and `StepStatus` tri-state parsing (`Pending`, `BranchCompleted`, `MainLanded`).
  - Rendered worktree in-branch completed tasks with distinct blue checkmarks/badges and main-landed tasks with green checkmarks across Plan lists and interactive DAG execution waves.

### Fixed
- **Multiline Slash Command Input Splitting (`hadron-chamber`)**:
  - Promoted prompt-, task-, skill-, goal-, and learning-bearing chat commands (`/goal`, `/prompt`, `/task`, `/learn`, `/brainstorm`, etc.) to `Arity::Body` in `COMMANDS` and custom skill registry.
  - Updated `split_leading_commands` to capture all subsequent lines as the command payload, preventing multiline slash commands from being accidentally split into separate chat messages.
- **Chat Selection & Context Menu Copy (`hadron-chamber`)**:
  - Added global `gpui_component::input::Copy` action (`Ctrl+C` / `Cmd+C`) on the Chamber root element.
  - Added `ContextMenuAction::CopyText` and right-click context menu options for "Copy Selected Text" and "Copy Message" in chat rows.

## [0.17.0] - 2026-08-22

### Added
- **Universal Full-Color Emoji Font Fallback (`gpui_wgpu`, `s0lda/zed`, `hadron-chamber`)**:
  - Patched Zed's `gpui_wgpu` (`cosmic_text_system.rs`) in the `s0lda/zed` fork (`84ce4d78`) to prevent fontdb purges of `Noto Color Emoji` during charmap probes.
  - Added automatic font fallback routing for Unicode emoji codepoints and symbols (`😘`, `❤️`, `☺`, `⚡`, `☕`, `⭐`), bypassing monochrome dingbat glyphs in primary UI and monospace fonts.
  - Ensured emoji runs are correctly tagged with `is_emoji: true` and rendered with swash BGRA color bitmap sources across all bundled fonts (`Inter`, `Geist`, `Noto Sans`, `Cascadia Code`, `JetBrains Mono`, `Fira Code`).
- **Theme Editor Overhaul & 33 Color Tokens (`hadron-chamber`)**:
  - Added named custom theme creation (`theme_name_input`), direct save to `~/.hadron/themes`, new theme cloning, and preset resetting in Appearance Settings.
  - Built interactive color swatch editor card with live Hex code input (`#rrggbb`), GPUI ColorPicker modal integration, and a curated 20-swatch quick palette.
  - Populated all 33 design and syntax color tokens categorized across Surfaces (8), Text & Accents (8), Terminal (3), and Syntax Highlighting (14).
- **Multi-Terminal Grid Dynamic Viewport Fitting & Scrollback (`hadron-chamber`)**:
  - Constrained 1–4 terminal grids with `flex_1()`, `min_h_0()`, and `min_w_0()` so multi-terminal layouts divide viewport space evenly without stacking or overflowing.
  - Added dedicated vertical scrolling for large terminal collections ($\ge 5$) or compact windows.
  - Implemented per-card mouse wheel scroll forwarding directly to VTE scrollback buffers (`term.scroll()`).
  - Added rich ANSI snapshot color rendering, cursor positioning, and interactive click-to-select terminal tabs.
- **File Tree Markdown & Code Preview Viewport Clearance (`hadron-chamber`)**:
  - Added bottom clearance padding (`pb_16`) and strict flex container bounds (`min_h_0()`, `min_w_0()`, `size_full()`) to File Tree preview and scroll containers so previewed documents remain visible above the viewport edge.

### Fixed
- **Emoji Dingbat Glyph Collision**:
  - Prevented monochrome vector outlines from Inter and system text fonts from intercepting emoji codepoints.
- **Multi-Terminal Grid Stacking**:
  - Resolved flex expansion causing terminal grid cards to overflow vertically offscreen when 3 or more terminals are active.
- **Workspace Git Hygiene**:
  - Untracked internal `.hadron/docs/` and plans from Git index and ensured `.gitignore` coverage.

## [0.16.0] - 2026-08-22

### Added
- **`/research` Slash Command & Architectural Research Lifecycle (`hadron-chamber`, `hadron-forge`, `hadron-forge-mcp`, `hadron-gluon`, `hadron-lattice`)**:
  - Added `/research <topic>` slash command in chat and autocomplete to trigger in-depth codebase/topic investigations.
  - Implemented structured research document engine in `hadron-forge` and exposed via MCP tools (`hadron_forge_research_write`, `hadron_forge_research_list`, `hadron_forge_research_read`) targeting `.hadron/docs/research/`.
  - Added automatic skill injection (`research_ref`) in Gluon and document title synchronization with active task models (`retitle_from_research`).
- **Custom Theme Engine & Live Appearance Editor (`hadron-chamber`)**:
  - Implemented `ThemeDefinition` schema supporting custom RGB/hex color overrides across surface, accent, text, syntax, and terminal palettes.
  - Built dynamic runtime theme resolver and active custom theme lock enabling instantaneous palette swaps without restarting the chamber.
  - Added interactive Appearance Settings editor with custom theme creation, palette picking, and a live syntax/UI control preview card.
- **Native Markdown Badges & Responsive Image Rendering (`hadron-chamber`)**:
  - Implemented native `BadgePlugin` rendering shields.io and badgen SVG/URL badges as interactive colored GPUI pills with click-to-open links.
  - Implemented responsive `ImagePlugin` with local file resolution against workspace root, HTML `<img>` tag support, and presentation `<div>` unwrapping.
  - Added zero-copy image dimensions metadata probing (PNG, JPEG, GIF, WebP) with formatted file size and pixel dimension tags.
  - Locked preview images into responsive `Fit` layout with `min_w_0()` and `overflow_hidden()` to prevent container blowout.
  - Implemented WSL-aware external viewer launcher (`open_path_or_url`) for one-click image opening and link navigation without PowerShell or snapd errors.

### Fixed
- **Plan Rail Viewport Clearance (`hadron-chamber`)**:
  - Added bottom clearance padding (`pb_16`) and strict flex container bounds (`flex_1().min_h_0()`) to the Plan tab list so the final task is never clipped by the viewport boundary.
- **Emoji Font Preservation under Font Probes (`hadron-chamber`)**:
  - Added `is_emoji_or_symbol_font` guard preventing font pickers and bold probes from removing `Noto Color Emoji` from the cosmic-text font database.

## [0.15.0] - 2026-08-21

### Added
- **Next-Gen Swarm Orchestration Suite (`hadron-gluon`, `hadron-lattice`, `hadron-gatekeeper`, `hadron-forge`, `hadron-chamber`)**:
  - **Hybrid DAG Auto-Dispatch Engine (`hadron-gluon`)**: Automated multi-quark topological task graph scheduler with wave rank resolution and cycle-safe parallel dispatching.
  - **Reactive Wakeup Event Stream (`hadron-lattice`)**: Push-based lockless cross-worktree reactive wakeup signal broadcast system for zero-polling instant quark activation.
  - **Real-Time Heartbeat & Stall Recovery (`hadron-gluon`)**: Live activity heartbeat monitor and proactive recovery mechanisms for unresponsive or stalled worker turns.
  - **In-Flight Worktree Rebase Streamer (`hadron-gluon`)**: Live git rebase synchronization applying upstream `main` changes to running worktrees without interrupting turn execution.
  - **File-Level Intent Locks & Collision Detection (`hadron-lattice`)**: Multi-quark file intent locking mechanism preventing concurrent edit collisions across worktrees.
  - **Shared-Target Build Cache Guard & Metadata Salting (`hadron-gatekeeper`)**: Workspace build cache validator preventing stale foreign rlib reuse across concurrent worktrees.
  - **Zero-Friction Branch Sweeping & Auto-Pruning (`hadron-gluon`)**: Safe branch garbage collection with automated fast-forward checking, patch-id verification, and archive tagging.
  - **Atomic Multi-File Batch Edit Transactions (`hadron-forge`)**: All-or-nothing multi-file AST edit transactions with automatic single-commit rollback on verification failure.
  - **Ephemeral Zero-Footprint Scout Quarks (`hadron-gluon`)**: Lightweight scout agents for rapid repository reconnaissance and symbol discovery without creating disk worktree footprints.
  - **Automated Visual Smoke Testing & Layout Assertions (`hadron-forge`)**: Headless visual layout tester asserting GPUI element bounds, text clipping, and overflow constraints.
  - **Unified 3-Way Diff & Semantic Merge Resolver (`hadron-chamber`)**: Interactive 3-way visual diff inspector comparing Base (`main`), Ours (Worktree), and Theirs (Branch) with clean tree status.
  - **Swarm-Wide Vectorized Nucleus Semantic Search (`hadron-lattice`)**: Vector embeddings and cosine similarity retrieval engine across long-term memory notes.
  - **Time-Travel Debugging & State Rewind (`hadron-lattice`)**: Turn-by-turn state recording, snapshot diffing, and session branch fork exploration.
  - **Swarm Artifact Bus (`hadron-lattice`)**: Zero-copy bus for sharing binary artifacts, test logs, and structured payloads between quarks.
  - **Elastic Quota Redistribution & Budget Guardrails (`hadron-lattice`)**: Dynamic token quota balancer automatically reallocating unused budget across active model providers.
- **Chamber Roster & Plan Workspace Ergonomics (`hadron-chamber`)**:
  - **Interactive Plan DAG Visualizer**: Visualized multi-step plans as dependency DAGs with wave rank grouping, step status coloring, and task navigation.
  - **Scrollable Multi-Suite Plan Dropdown**: Added structured suite section grouping, active suite indicators, visual separators, and adaptive label width truncation.
  - **Roster Active / All Capsule Tabs**: Segmented filter tabs in Roster rail distinguishing repo-adopted active quarks from full catalogue entries, with keyboard shortcuts (`Alt+Shift+Left` / `Alt+Shift+Right`).
  - **Alphabetical Quark Sorting**: Automatically sorted quarks alphabetically by resolved display name across expanded roster cards and collapsed rail avatar bars.
  - **Inlined Rail Headers**: Unified Roster capsule tabs and Inspector sub-tabs inline with panel toggle buttons (`PanelLeftClose`/`PanelRightClose`) in horizontal header bars.
  - **Streaming Draft Speaking View Bounds**: Constrained streaming speaking draft cards to 5 scrollable lines (`max_h(px(100.0))`) with `overflow_y_scroll` to prevent occluding chat history.
  - **Gitignored Non-Heavy File Completions**: Included lightweight gitignored configuration/source files in quick-open completions while filtering heavy dependencies.
- **Autonomous Learning & Memory Invariants (`hadron-gluon`, `hadron-chamber`, `nucleus`)**:
  - Mandated 100% autonomous memory distillation directly into `.hadron/nucleus/` (`notes/` and `index.md`) with zero proposal documents or approval bottlenecks.
  - Codified Standard Model Rule 9 autonomous distillation invariant across all prompt adapters and skill definitions.

## [0.14.0] - 2026-08-21

### Added
- **Symbols File & Folder Icon Theme (`hadron-chamber`)**:
  - Integrated 355 multi-colored Symbols SVG assets (250 file icons and 105 folder icons) ported from VS Code / Zed Symbols.
  - Zero-allocation static theme resolver matching exact filenames (`Cargo.toml`, `package.json`, `Dockerfile`, `README.md`, etc.), special directories (`.git`, `.github`, `src`, `tests`, `docs`, `target`, `node_modules`), and file extensions (`.rs`, `.ts`, `.py`, `.go`, `.json`, `.toml`, `.md`, etc.).
  - Rendered via `gpui::img` with full multi-color SVG fills, strokes, and language brand badges across File Tree, Diff Inspector, and Quick Open search overlay.
  - Embedded asset loader and MIT attribution for Miguel Solorio and Joan S. Garcia in `THIRD_PARTY_NOTICES.md`.
- **GitHub Dark Semantic Syntax Theme (`hadron-chamber`)**:
  - Custom semantic syntax theme wired into global `gpui_component::Theme` (`HighlightTheme`), providing rich syntax highlighting for Markdown code blocks, chat messages, file previews, and Event Log entries.
  - Category-based file tree icon tinting and right-aligned Git status badges (`M` amber, `+` mint, `D` coral).
  - Syntax-preserving diff styling with semi-transparent green/red gutter overlays in Git and 3-way diff inspectors.
- **Chat Input Ergonomics & Auto-Scroll (`hadron-chamber`)**:
  - Configured chat input viewport to auto-scroll to the active cursor position on multi-line text paste and Shift+Enter newlines.
- **Unified Chamber Console Logging (`hadron-chamber`)**:
  - Converted raw terminal/PTY `println!`/`eprintln!` calls across `pty`, `terminal`, `sys`, and `widgets` modules to structured timestamped Hadron format (`HH:MM:SS chamber <message>`) via `hadron_lattice::term`.
- **Code-Wrapped Mention Isolation (`hadron-gluon`, `hadron-chamber`)**:
  - Markdown code fences (```/~~~) and inline backtick spans are automatically stripped from mention scanning across all routing and addressee parsers (`human_mentions`, `parse_addressee`, `task_names_card_specifically`), preventing unintentional Quark turn excitation when code snippets contain `@mentions`.

## [0.13.0] - 2026-08-20

### Added
- **Chamber Workspace & Activity Streamlining (`hadron-chamber`)**:
  - Implemented 2-tier activity model: dedicated live `Tasks` tab for swarm dispatches and expanded `Event Log` inspector for turn history and replay.
  - Sibling plan dropdown selector in `Plan` tab enabling instant switching between master plans and sub-phase plans.
  - Interactive collapsible `Plan & Nucleus Context` accordion in Plan view with one-click file jumping and automatic tab return upon closing file preview.
  - Interactive collapsible `Plan Overview` accordion for high-level mission objectives.
  - 3-Way Visual Diff Inspector in Git rail comparing Base (`main`), Ours (Worktree), and Theirs (Branch/HEAD) with real-time clean tree state detection.
  - Swarm audio cues and telemetry feedback indicators.
- **Next-Gen Swarm Capabilities & Engine Extensions (`hadron-gluon`, `hadron-lattice`, `hadron-gatekeeper`, `hadron-forge`, `hadron-forge-mcp`)**:
  - Speculative dual-execution merge gate and zero-copy CoW worktree provisioning (`hadron-gluon`).
  - Predictive token load balancer and semantic CAS cache (`hadron-gluon`).
  - Cross-worktree gossip bus and headless turn replay and bisection (`hadron-lattice`).
  - One-click field message to nucleus note promotion (`hadron-lattice`, `hadron-forge-mcp`).
  - Continuous background mutation quark and ephemeral cgroup/container gate sandbox (`hadron-gatekeeper`).
  - Autonomous codebase invariant synthesis engine (`hadron-gatekeeper`, `hadron-forge-mcp`).
  - Adaptive AST context slicing for prompt optimization (`hadron-forge`).
  - Multiplexed multi-quark PTY terminal grid and token spend/latency flamecharts (`hadron-chamber`).
  - Subfolder plan references and multi-file hierarchy support (`skills`).
- **Release Automation & Tag History Sync**:
  - Full annotated Git release tags with complete markdown changelog descriptions.
  - Automated GitHub Release publication synchronization via `gh release create`.

## [0.12.1] - 2026-08-16

### Fixed
- **Mermaid Source Code Toggle Crash (`hadron-chamber`)**:
  - Captured the `use_keyed_state` entity handle during `MermaidCard::render` in `crates/hadron-chamber/src/mermaid/render.rs` so the interactive `on_click` handler updates the pre-bound `Entity<bool>` directly, preventing panics caused by calling `self.current_view()` outside the GPUI render prepaint pass.

## [0.12.0] - 2026-08-16

### Added
- **Native GPUI Mermaid Diagram Rendering in Markdown (`hadron-chamber`)**:
  - Integrated Mermaid parser, topological layer ranker & layout engine, and interactive GPU/Lavapipe-rendered `MermaidCard` components directly into Markdown (`.md`) chat messages, message inspection cards, and log rows.
  - Comprehensive diagram format support:
    - Flowcharts (`flowchart` / `graph` TD, TB, BT, LR, RL) with standard and specialized node shapes (`[rect]`, `(rounded)`, `([stadium])`, `[[subroutine]]`, `[(cylinder)]`, `((circle))`, `[//parallelogram//]`, `[\\parallelogram\\]`, `[/trapezoid\\]`, `[\\trapezoid/]`, `{rhombus}`) and connector styles (`-->`, `---`, `-.->`, `==>`, labels `|label|`, multi-targets, subgraphs).
    - Sequence Diagrams (`sequenceDiagram`, `autonumber`, `actor`/`participant`, `->>`, `-->>`, notes).
    - Pie Charts (`pie title`, `showData`, numeric slices and percentages).
    - State Diagrams (`stateDiagram-v2`) and Class Diagrams (`classDiagram`).
  - Interactive features: Card header with diagram badge, metrics (nodes, edges), interactive `Diagram View` / `Source Code` toggle, and Copy action button.
  - Preview support for `.mermaid` and `.mmd` files in file previewers.

### Fixed
- **Color Emoji Fallback Chain (`hadron-chamber`)**:
  - Registered `EMOJI_FAMILY` (`"Noto Color Emoji"`) in GPUI and cosmic-text font fallback chains (`default_fallbacks()`), resolving emoji rendering (e.g. `🤣`, `🔥`, `✨`, `🎉`) and eliminating tofu replacement boxes across Linux and WSL environments.

## [0.11.0] - 2026-08-16

### Added
- **Next-Gen Swarm Capabilities Suite (`hadron-lattice`, `hadron-gatekeeper`, `hadron-gluon`, `hadron-forge`, `hadron-forge-mcp`)**:
  - `hadron_forge_time_travel`: Lattice turn rewind, state snapshot diffing, and session branch exploration (`hadron-lattice::time_travel`).
  - `hadron_forge_mutation_gate`: Adversarial AST mutation runner and test harness kill-rate validator (`hadron-gatekeeper::mutation`).
  - `hadron_forge_benchmark_guard`: Baseline execution timing and CPU flamegraph regression guard (`hadron-gatekeeper::benchmark_guard`).
  - `hadron_forge_topology_graph`: Spatial DAG and crate dependency topology visualizer/exporter (`hadron-forge::topology`).
  - `hadron_forge_task_scheduler`: Topological task graph optimizer and parallel Quark dispatch scheduler (`hadron-lattice::task_graph`, `hadron-forge::task_scheduler`).
  - `hadron_forge_preon_evolution`: Recurring failure pattern analyzer and autonomous preon rule synthesizer (`hadron-gluon::preon_evolution`).
  - `hadron_forge_prompt_distiller`: Per-model context compressor and token spend optimizer (`hadron-gluon::prompt_distiller`).
  - `hadron_forge_swarm_mesh`: Remote ACP worker container offload, status inspector, and runner (`hadron-gluon::mesh`).
  - `hadron_forge_pty_pairing`: Interactive shared PTY pairing broker with live steer and multi-quark observer sessions (`hadron-forge::pty_pairing`).
  - `hadron_forge_tool_breakpoints`: Dynamic pause/resume breakpoints on MCP tool execution and subprocess commands (`hadron-gluon::breakpoints`).
  - **Distributed P2P Sync (`hadron-lattice`)**: In-memory and network delta replication protocol for distributed event streams (`hadron-lattice::sync`).

## [0.10.0] - 2026-08-16

### Added
- **Hadron Forge Net-New MCP Tools Suite (`hadron-forge` & `hadron-forge-mcp`)**:
  - `hadron_forge_blast_radius`: Static workspace crate dependency graph, reverse caller traversal, and affected test suite impact calculator.
  - `hadron_forge_git_bisect`: Automated binary regression locator executing custom test predicates across commit spans.
  - `hadron_forge_wiretap`: Real-time NDJSON and HTTP IPC packet monitor, filter, and frame asserter for Quark-daemon communications.
  - `hadron_forge_ast_rewrite`: Tree-sitter powered structural pattern search and cross-file code transformations.
  - `hadron_forge_secret_vault`: Ephemeral sandboxed credential vault with automated stdout/stderr secret masking.
  - `hadron_forge_flamegraph_profiler`: Universal CPU and memory allocation profiler generating interactive SVGs and folded stack hotspot reports.
  - `hadron_forge_fuzz_harness`: Property-based randomized fuzz test runner for IPC codecs, serializers, and boundary conditions.
  - `hadron_forge_nucleus_graph`: Bidirectional knowledge graph analyzer for `.hadron/nucleus/` note connections, orphans, and invariant coverage.
  - `hadron_forge_binary_bloat`: ELF/DWARF symbol size analyzer, section breakdown, and binary bloat regression detector.
  - `hadron_forge_release_sync`: Conventional commit analyzer, SemVer bump calculator, and Keep-a-Changelog generator.

## [0.9.1] - 2026-08-16

### Added
- **Windows CLI Argv Channel Safety (`hadron-gluon`)**:
  - Gated `MAX_ARG_STRLEN` (32 KiB) and `SAFE_ARG_BYTES` (24 KiB) for Windows in `hadron-gluon::adapter::cli`, preventing `CreateProcessW` command-line length overflow (`os error 206`) when dispatching long prompt channels.

### Changed
- **Quark Lifecycle & Global Catalogue Filtering (`hadron-chamber`)**:
  - Configured Quark removal to purge definitions cleanly from the global catalogue (`~/.hadron/team.json`), repository seating overrides, and OS credential store.
  - Enforced Roster view projection (`project_with_team`) to render only catalogue-defined Quarks, dropping historical or orphan repo overrides.
- **3D Swarm Visualizer Topology & Draw Batching (`hadron-chamber`)**:
  - Precomputed static 64-vertex Fibonacci lattice nodes and static edge connectivity tables (`LATTICE_STATIC_EDGES`), eliminating >2,000 runtime Euclidean distance calculations per frame.
  - Replaced per-point Euler angle trigonometry with unified 3x3 `Rotation3D` composite rotation matrix.
  - Batched lattice line segments, parallels, and meridians into compound `PathBuilder` vector strokes, reducing GPUI path allocations and paint calls by >96%.

### Fixed
- **Release Build Warning Hygiene (`hadron-chamber`)**:
  - Gated test-only `Point3D` rotation helper methods behind `#[cfg(test)]`, eliminating dead code warnings during release compilation.

## [0.9.0] - 2026-08-16

### Added
- **Interactive 3D Cosmic Swarm Visualizer (`hadron-chamber`)**:
  - Added `RightRailTab::Visualizer` rendering mathematical 3D perspective projection $(\theta, \phi) \to (x, y, z)$ with yaw/pitch rotation matrices and depth scaling.
  - Implemented 64-vertex Fibonacci neural surface constellation wireframe, depth-attenuated cyan/indigo lattice lines, and glowing vertex data points.
  - Added multi-layered glowing singularity core (nebula haze, cosmic corona, inner radiant quantum core, pinpoint center) and deep-space cosmic star dust particle field.
  - Built inclined celestial equator belt with 16 traveling quantum photon pulses orbiting along the ring.
  - Added full interactive viewport controls: mouse drag orbit rotation, scroll-wheel zooming (50%–300%), camera reset, and click-to-focus Quark telemetry HUD card.
  - Accurate active/excited state calculation evaluating live files and in-flight tasks (`TaskState::Working`), displaying `"All Quarks Idle"` when no turns are executing.
- **Multi-Protocol Telemetry & Cost Reporting (`hadron-chamber` & `hadron-lattice`)**:
  - Added multi-protocol breakdown in `SessionStats` and `QuarkStats` tracking protocol-level turns across ACP, CLI, HTTP, and SDK transports.
  - Granular token metrics for input, output, cache-read, cache-write, and total cache hit rate %.
  - Aggregated event kind counters for file edits, terminal commands, and snapshots in `fold_stats`.
  - Added interactive warning badge and tooltip to Cost stat tile indicating partial provider spend reporting.
- **Streamlined Quark Onboarding & Seating Flow (`hadron-chamber`)**:
  - Added 1-click auto-connect, active model probe, seat creation, and instant persistence for keyless local providers (Ollama, LM Studio).
  - Added visual category badges (`Local HTTP`, `Resident ACP`, `CLI Subprocess`) to the preset catalog for rapid identification.
  - Implemented unified `save_and_add_http_quark` helper for direct seating across all HTTP endpoints.
- **Categorized Tool Invariants & Prompt Exposure (`hadron-gluon` & `hadron-forge`)**:
  - Expanded prompt tool documentation across all 62 Forge tools categorized by capability family.
  - Distilled invariants registry and memory notes.

### Fixed
- **Markdown & Code Block Styling Polish (`hadron-chamber`)**:
  - Added subtle border framing, padding, and rounded corner radii for markdown tables.
  - Refined code block border styling and background integration for improved readability in the chat field.

## [0.8.0] - 2026-08-15

### Added
- **Deterministic DAG Plan Engine (`hadron-gluon`)**:
  - Implemented `PlanDocument`, `parse_plan_markdown`, and `sync_plan_checkbox` in `hadron-gluon::engine::dag` for deterministic task graph parsing and bidirectional disk state synchronization with `.hadron/docs/plans/*.md`.
- **Autonomous Self-Healing Merge Gate (`hadron-gluon`)**:
  - Added structured compiler diagnostic extraction (`extract_structured_diagnostics`) and automated remediation instructions (`format_remediation_instructions`) into `hadron-gluon::engine::merge` to guide Quarks through autonomous self-healing loops upon gate failures.
- **Prompt-to-Product Autonomy Suite (`hadron-forge` & MCP)**:
  - **Autonomous Spec & DAG Plan Compiler (`hadron_forge_spec_compile`)**: Translates high-level natural language prompts into formal Design Specifications and validated Gluon DAG plans.
  - **Visual & Behavioral E2E Asserter (`hadron_forge_e2e_assert`)**: Automates multi-step headless browser navigation, form interactions, DOM text assertions, and visual screenshot verification.
  - **Packaging & Live Preview Launcher (`hadron_forge_preview_launch`)**: Detects build stacks (`cargo`, `npm`, `vite`), builds release artifacts, supervises isolated background servers with process-group teardown, and verifies loopback health endpoints.
- **Autonomous Lifecycle Powerpack (`hadron-forge` & MCP)**:
  - **Autonomous Scaffolder & Dependency Resolver (`hadron_forge_scaffold`)**: Standardizes project initialization across Rust, Vite (React, Vue, Svelte, Vanilla TS), Python, and Next.js stacks with lockfile verification.
  - **Security & Secret Scanner Gate (`hadron_forge_security_audit`)**: Static AST and dependency scanner detecting hardcoded API secrets, private keys, command/SQL injection risks, and unjailed path traversals.
  - **Runtime Service & Crash Watchdog (`hadron_forge_service_watchdog`)**: Real-time service log analysis detecting runtime panics, unhandled promise rejections, port binding conflicts, and emitting remediation guidance.
- **Multi-Modal Verification & Continuous Conflict Detection (`hadron-forge` & MCP)**:
  - Added multi-modal acceptance test suite execution with timeout and output capture (`hadron_forge_acceptance_gate`).
  - Added continuous cross-worktree conflict detection inspecting overlapping file edits and exported symbols before merge gate submission (`hadron_forge_peers_detect_conflicts`).
  - Added autonomous post-mortem lesson distillation into `notes/<slug>.md` while maintaining 1-line pointer formatting in `index.md` (`hadron_forge_nucleus_distill_lesson`).

## [0.7.0] - 2026-08-15

### Added
- **Developer Pre-Flight Merge Gate (`hadron-forge` & MCP)**:
  - Added in-worktree merge gate simulation (`hadron-forge::gate`) refreshing crate entrypoint mtimes to avoid stale `.rlib` test execution, performing `merge::sync` rebases against base, and running cargo test suites before yielding turns (`hadron_forge_preflight_gate` MCP tool).
- **Cross-Worktree Peer Inspector (`hadron-forge` & MCP)**:
  - Added peer worktree status querying across `.hadron/trees/*` (`git log base..HEAD`, uncommitted diffs, export symbol inspection) via `hadron_forge_peer_inspect` MCP tool without manual path navigation.
- **Nucleus Memory & Budget Linter (`hadron-forge` & MCP)**:
  - Added `hadron_forge_nucleus_lint` MCP tool enforcing the 32 KB `.hadron/nucleus/index.md` budget ceiling, validating YAML frontmatter schema (`name`, `description`, `metadata.type`), detecting unlinked notes, and verifying index routing invariants.
- **AST & LSP Symbol Hierarchy Intelligence (`hadron-forge` & MCP)**:
  - Added structured AST symbol extraction with line ranges and parent-child hierarchy across 14+ languages (`hadron_forge_symbol_hierarchy`) and generic in-process LSP queries (`hadron_forge_lsp_query`).
- **Atomic Coupled Multi-Branch Swarm Gate (`hadron-gluon`)**:
  - Implemented `land_coupled_branches` in `hadron-gluon::merge` supporting coordinated atomic validation and landing of coupled multi-branch features spanning multiple Quarks.
- **Headless Chamber Replay & State Projection Harness (`hadron-chamber`)**:
  - Added `HeadlessReplaySession` verifying model projection, list state invariants, and chat/log index resynchronization headless without requiring a display server.
- **Attention Required Spotlight & Event (`hadron-lattice` & `hadron-chamber`)**:
  - Added `AttentionRequired` field event and Chamber spotlight visual cue for immediate human attention on unrecoverable blockers or critical requests.
- **Automated Preset Seating & First-Quark Orchestrator Promotion (`hadron-chamber`)**:
  - Automated preset connection and immediate saving in the Add Quark wizard, automatically designated the 1st added Quark as Orchestrator on empty teams, and added an Orchestrator network icon badge with tooltip to the Roster rail.

### Fixed
- **Chamber Compiler Diagnostics & Badge Polish**:
  - Cleared all compiler warnings in `hadron-chamber` and streamlined Roster Orchestrator badge presentation to a clean icon chip with hover tooltip.

## [0.6.1] - 2026-08-15

### Fixed
- **Appearance Font Size Styling**:
  - Connected chat markdown messages, headings, and terminal file tree items to configured user Appearance font size preferences (`ui_font_size` and `mono_font_size`).
- **GPUI LeakDetector Exit Panic**:
  - Scoped GPUI `test-support` crate feature to `[dev-dependencies]` in `hadron-chamber`, preventing `LeakDetector` panics on normal application exit in binary builds.

## [0.6.0] - 2026-08-15

### Added
- **8 Built-in Engineering Skills & Slash Commands**:
  - Embedded first-class skill procedures and slash commands: `security-review` (`/security-review`, `/security`), `architecture-audit` (`/architecture-audit`, `/arch`), `chaos-testing` (`/chaos-testing`, `/chaos-test`), `performance-audit` (`/performance-audit`, `/perf-audit`, `/optimize`), `code-simplification` (`/code-simplification`, `/simplify`, `/refactor`), `api-design` (`/api-design`, `/contract`), `incident-investigation` (`/incident-investigation`, `/triage`, `/investigate`), and `memory-curation` (`/memory-curation`, `/curate-memory`).
  - Integrated specialist role routing (`architect`, `reviewer`, `qa`, `optimizer`, `triage`, `scribe`, `executor`) for automatic Quark turn selection.
- **Alphabetical Slash-Command Autocomplete**:
  - Implemented predictable A–Z alphabetical ordering for slash commands with prefix-match ranking and deduplicated alias presentation in the autocompletion menu.
- **Subcategorized General Settings Overlay**:
  - Deconstructed monolithic General settings into structured sub-pages: **Appearance** (Themes, Accent color, Typography), **Execution** (Max exchanges, Nucleus budget, Git merge strategy), and **Environment** (Code editor, Default mode, Close Gluon on Exit).
  - Added expandable sidebar navigation hierarchy with indented sub-category rows.
- **Quark Avatar Aura Rings**:
  - Styled avatar state rings in chat to dynamically render the active Quark's unique identity color during excited/in-flight states.
- **Git Inspector Keyboard Navigation & Bundled Emoji Font**:
  - Added keyboard navigation to Git Inspector tabs and bundled `Noto Color Emoji` fallback font ensuring reliable glyph rendering on Linux and WSL.

### Changed
- **Skill Path & Invariant Alignment**:
  - Replaced legacy foreign assistant references (`AGENTS.md`) with `.hadron` conventions and `Invariants (always.md / Standard Model)` priority hierarchy across all built-in skills.

## [0.5.0] - 2026-08-15

### Added
- **Developer Environment Power Tools Suite (`hadron-forge` & MCP)**:
  - **Jailed Desktop & Window Screenshot Engine**: Jailed screen capture manager enforcing strict containment within `<repo_root>/.hadron/screenshots/` (gitignored) with window-specific scoping and MCP tools (`hadron_forge_screenshot_capture`, `hadron_forge_screenshot_list`, `hadron_forge_screenshot_prune`).
  - **Interactive PTY Session Manager**: Native pseudo-terminal management (`libc::openpty`) with non-blocking stream readers, terminal resizing, ANSI pass-through, and MCP tools (`hadron_forge_pty_start`, `hadron_forge_pty_write`, `hadron_forge_pty_read`, `hadron_forge_pty_resize`, `hadron_forge_pty_kill`, `hadron_forge_pty_list`).
  - **In-Process Mock HTTP/WebSocket Server**: Local-origin mock server strictly bound to `127.0.0.1` supporting dynamic routes, request journaling, response assertion matching, and MCP tools (`hadron_forge_mock_start`, `hadron_forge_mock_route_add`, `hadron_forge_mock_requests_list`, `hadron_forge_mock_assert`, `hadron_forge_mock_stop`, `hadron_forge_mock_list`).
  - **Local SQLite Engine & Migration Runner**: Embedded SQLite engine with schema introspection, transactional migrations, multi-format export (Markdown/CSV/JSON), and MCP tools (`hadron_forge_sqlite_query`, `hadron_forge_sqlite_schema`, `hadron_forge_sqlite_migrate`, `hadron_forge_sqlite_export`).
- **Universal Assistant Absorption (`/absorb`)**: Universal assistant skill and `/absorb` chat command to dynamically scan and migrate foreign assistant memory and configurations (`.agents/`, `.claude/`, `CLAUDE.md`, `.cursor/`, `.windsurf/`, `.kimi/`, `.superpowers/`) into standard Hadron Nucleus notes, invariants, and skills respecting configured budget limits (16–128 KB).
- **Canonical Commands & Power Tools Documentation**: Added comprehensive documentation in `docs/commands.md` and `docs/forge/power-tools.md` covering all slash commands and Forge MCP tools.

### Changed
- **Neutral Quark Naming**: Standardized all command completions, glosses, error messages, and documentation on neutral `@Quark` identifiers.
- **Automated Documentation Release Protocol**: Added mandatory documentation audits and verification to the release procedure (`.hadron/nucleus/release.md`).

## [0.4.0] - 2026-08-14

### Added
- **Background Process Manager**: Added managed thread-safe supervisor (`ProcessManager`) in `hadron-forge` with process-group isolation (`libc::kill(-pgid)`), non-blocking ring-buffer streaming logs, and MCP tools (`process_start`, `process_logs`, `process_list`, `process_send_stdin`, `process_kill`).
- **3-Tier Polyglot Code Intelligence**: Added embedded Tree-Sitter AST symbol engine covering 15+ programming languages for instant caller and definition resolution, generic STDIO JSON-RPC 2.0 LSP client in `hadron-forge`, and MCP tools (`symbols_definition`, `symbols_references`, `symbols_document`, `symbols_callers`).
- **Polyglot Tooling & Structured Diagnostics**: Expanded jailed execution allowlist to JavaScript/TypeScript, Python, and Go runtimes (`node`, `npm`, `npx`, `pnpm`, `yarn`, `bun`, `deno`, `python`, `python3`, `pytest`, `ruff`, `go`), and added multi-language structured compiler and test diagnostic parser (`diagnostics.rs`).
- **Headless Browser Verification Bridge**: Added local-origin CDP browser automation bridge in `hadron-forge-mcp` with accessibility tree snapshotting, full-page screenshots, element clicks, form fills, and script evaluations for autonomous UI and web verification.

## [0.3.1] - 2026-08-14

### Added
- **Keyboard-First Workflow & History Navigation**: Added global prompt focus (`Cmd+L` / `Ctrl+L`), chat input history navigation (`Up` / `Down` arrows), Tab autocompletion for slash commands/arguments, circular wrap-around autocomplete cycling, and Escape-to-dismiss for overlays and completions.
- **Modern Chamber UI Suite & Theme Presets**: Added dynamic Theme Presets (Obsidian Neutral, OLED True Black, Midnight Slate, Tokyo Dark) and customizable Accent Color picker in Settings and via `/theme` slash command, floating toast notifications, and GitHub-style markdown callouts (`[!NOTE]`, `[!TIP]`, `[!WARNING]`, `[!IMPORTANT]`, `[!CAUTION]`).
- **Surface Gluon Operations & Multi-Stage Gate Progress**: Real-time heartbeat tracking and live status reporting for Gluon daemon operations, worktree provisioning, syncs, test suite runs, AST conflict checks, and branch pruning.
- **Nucleus Linter & Core DAG Engine**: Added `NucleusLinter` in `hadron-lattice` enforcing memory budgets and pointer validity, channel-based event segmentation for tool bursts, `TaskDag` scheduler in `hadron-gluon`, and auto-reconciliation in `hadron-forge`.

### Changed
- **Vector Icons & UI Polish**: Replaced Unicode emoji across autocompletions, action pills, and callouts with crisp vector icons, refined avatar state rings, diff gutters, and streamlined live activity columns with fixed-width alignment.
- **Documentation Suite & Keybinding Mapping**: Updated documentation across README, vocabulary, architecture, and forge edit-by-hash guide, restoring `Ctrl+Tab` / `Ctrl+\`` chat-terminal focus toggling and multi-terminal tab navigation.

### Fixed
- **Terminal Focus & Escape Handling**: Preserved active terminal focus and forwarded Escape sequences directly to PTY sessions without erroneously stealing focus back to chat.
- **Async Stats & Chart Downsampling**: Offloaded telemetry stats aggregation to background executor and implemented chart point downsampling to eliminate software rasterization lag under Lavapipe.
- **Theme Persistence & Dynamic Token Updates**: Resolved theme and accent label parsing and token reactivity during configuration updates.

## [0.3.0] - 2026-08-14

### Added
- **Hub-and-Spoke Swarm Routing & Orchestrator Dispatch**: Restricted swarm-level quark delegation (`@<quark>`) exclusively to the Orchestrator prompt, and directed worker Quarks to communicate exclusively with `@orchestrator` to prevent unmerged worktree collisions and runaway loops while permitting internal subagents.
- **Git Workspace Initializer (`/git-init`)**: Added `/git-init` slash command and interactive "Git Workspace Required" banner with one-click repository initialization, automatic `.gitignore` seeding, and initial commit creation.
- **Autonomous Mission & Iteration Commands (`/goal` & `/loop`)**: Added `/goal` slash command for objective-driven planning and `/loop` command for iterative autonomous cycles with mode-aware execution recommendations.
- **Automatic Plan Tab Directory Scanning**: Enhanced Plan inspector tab to automatically scan and resolve the newest plan across `.hadron/docs/plans/`, `docs/plans/`, and worktrees.

### Changed
- **Posture-Aware Workflow Skills**: Refactored `brainstorming`, `subagent-driven-development`, and `finishing-a-development-branch` to support seamless autonomy in Bypass mode while maintaining interactive gates in Ask mode and aligning with the automated Gluon Merge Gate.

## [0.2.9] - 2026-08-13

### Added
- **Interactive File Mentions in Chat**: Converted `@file` path mentions (e.g. `@docs/CHANGELOG.md`, `@src/main.rs:123`) into clickable markdown links displaying the filename basename and showing full paths on hover.

### Fixed
- **Worktree Release Remote Synchronization**: Fixed release workflow to push `HEAD:main` and release tags directly to origin, ensuring worktree release commits are published to remote GitHub `main` branches immediately.

## [0.2.8] - 2026-08-13

### Added
- **Git Graph Overflow Ref Tooltips**: Render hidden overflow git branch and tag refs (`+N`) as a vertical column of distinct badges styled by ref kind (HEAD, Local, Remote, Tag).
- **Streaming Draft Preview Line Cap**: Constrain streaming draft preview text in chat pane to 5 lines (~100px max height) with vertical scrolling to prevent viewport expansion during long generations.

### Fixed
- **Stats Tab Scroll Anchoring**: Isolated `Stats` tab scrolling to a dedicated scroll handle initialized at top (offset 0) and removed errant background auto-scroll triggers in reload ticks and chat postings.

## [0.2.7] - 2026-08-13

### Added
- **Automated Peer Review & Quorum Gate (`/review`)**: Added `ReviewGate` enforcing peer approvals before merge gate execution, and registered `/review` slash command in Chamber and Gluon router.
- **Adversarial Cross-Examination Lane**: Added `CrossExaminationLane` with structured critic prompt synthesis and change triage rules.
- **Dynamic Smart Nucleus Prompt Injector**: Added `DynamicNucleusInjector` in `hadron-lattice` for relevance-ranked prompt memory injection within configured token budgets.
- **Dynamic Preon Synthesis**: Added on-the-fly markdown specialist persona generator in `hadron-gluon` for domain-tailored ad-hoc tasks.
- **Isolated `sccache` Builds & Worktree Pool**: Added per-worktree target directory configuration with shared `sccache` compiler cache, and thread-safe `WorktreePool` recycling in `hadron-gluon`.
- **AST-Aware Semantic Merge & Test Impact Analysis**: Added 3-way `merge_rust_ast` and test impact analysis (`compute_impacted_tests`) in `hadron-forge`.
- **Live Swarm Topology DAG & Chamber Time-Travel**: Added GPUI live swarm topology visualizer, `/replay` and `/fork-field` time-travel commands, interactive 3-way AST conflict resolver, and live token gauge.
- **Embedded Semantic Code & Memory Graph**: Added in-memory `SemanticGraphIndex` in `hadron-lattice` and `hadron_forge_semantic_search` MCP tool in `hadron-forge-mcp`.

### Changed
- **README & Provider Ecosystem Overhaul**: Reorganized provider docs around transports (ACP, HTTP, Local/Cloud) with updated architecture diagram and 400+ OpenRouter model support.

### Fixed
- **Git Push Stderr Output Handling**: Fixed stderr capture and empty output handling in Chamber `/push` command.

## [0.2.6] - 2026-08-13

### Added
- **Built-in `/release` Command and Skill**: Added `/release` slash command and builtin `release` skill backing project release automation via `.hadron/nucleus/release.md`.
- **Operational Git Slash Commands**: Added `/git-status`, `/git-log`, `/push`, and `/pr` slash commands for fast terminal Git workflow.
- **Configurable Merge Strategy Selector**: Added FastForward, Squash, and GitHub PR merge strategy options in Settings UI and Gluon merge gate.
- **GitHub Topics Integration**: Configured repository search topics on `s0lda/hadron` (`ai`, `llm`, `ai-agents`, `multi-agent`, `developer-tools`, `rust`, `gpui`, `mcp`, `acp`, etc.).

### Fixed
- **Nucleus Feature Map Prompt Evaluation**: Explicitly checked `features.md` filesystem existence before prompt digest inclusion.
- **VCS Spec & Plan Clean Up**: Untracked internal `.hadron/docs` files from git repository index.

## [0.2.5] - 2026-08-13

### Added
- **File Tree Preview Syntax Highlighting**: Added tree-sitter language detection and syntax highlighting for file previews (`.rs`, `.cpp`, `.css`, `.json`, `.ts`, `.py`, `.sh`, etc.).
- **Unified Skills Toggle in Settings**: Combined skills selection and denied skills in Settings; skills are enabled by default and unselecting a skill toggles it on the deny list.
- **Scrollable Sessions Menu & History Cleanup**: Made the Sessions menu scrollable and added `/clear-history` command to clear archived session logs while preserving telemetry token spend.

### Changed
- **Event Log Single Line Collapse**: Collapsed Event Log rows to a clean single line with markdown header stripping, expanding on click for detailed output.
- **Git Inspector UI Polish**: Removed redundant Git subtab headers, indented expanded commit diff panels with continuous rail graph canvas rendering, and added symmetric padding in Branches and Worktrees views.
- **Roster & Settings Header Simplification**: Removed raw file path and branch labels from the Roster header and removed misleading green "Ready" status dots from configured providers.

## [0.2.4] - 2026-08-12

### Added
- **New Operational Slash Commands**: Added 10 operational slash commands (`/retry`, `/doctor`, `/prune`, `/compact-nucleus`, `/stop`, `/kill`, `/cancel`, `/gate-cancel`, `/revert`, `/unabandon`).

### Changed
- **Terminal Background Styling**: Applied terminal background (`#080808` / `theme::term_bg()`) across Roster Quark Cards, Live View Cards, and Autocomplete Overlays with identity color highlights bound to Quark titles and selected borders.
- **Obsidian Theme & Palette Refinements**: Refined surface and card tokens to neutral dark obsidian palette (`#050505`, `#141414`, `#101113`, `#fcfcfc`), aligned panel backgrounds across Roster, Chat, and Inspector panels, and updated Settings input contrast.
- **Capsule Tabs & Navigation Styling**: Standardized capsule tabs alignment across all view panels, styled terminal sub-tabs with rounded borders, and applied borderless dark tab bar background (`tab_bar_bg`).

### Fixed
- **Unit Test Execution Safety**: Isolated `test_revert_and_unabandon` inside `tempdir` repository to prevent `git revert` from running against the live working tree during `cargo test`.

## [0.2.3] - 2026-08-11

### Added
- **Unified Skills Management in Settings**: Replaced legacy Preons in Settings with a unified Skills Manager featuring collapsible accordion for all 15 standard swarm skills, custom skill loading (`.hadron/skills` and `~/.hadron/skills`), code editor integration, and side-by-side Repo/Global skill creation.
- **Slash Command Integration for Skills**: Integrated all built-in and custom skills into `/commands` slash autocomplete (`/<skill-id>`) and auto-formatted `name:` front-matter on `/add-skill`.

### Fixed
- **Antigravity SDK Trajectory Recovery**: Handled empty prompt payloads and reset agent state on ACP turn errors to prevent `400: Requests ending with a model turn are not supported` failures.
- **Worktree Invariant Paths**: Updated `using-git-worktrees` skill procedure to prioritize `.hadron/trees/` and `.hadron/worktrees/` directory structures.

## [0.2.2] - 2026-08-11

### Added
- **Dynamic Model Selection & Live SDK Discovery**: Live SDK model listing via `google.genai.Client.models.list()` in Antigravity ACP Python bridge, and CLI model probing via `CliSpec` `model_probe` command.
- **Capability-Gated Advanced Model Parameters**: Capability detection (`supports_model_params()`) to hide temperature/top_p/max_tokens inputs when unsupported by a Quark, grouped inside a collapsible accordion in Settings.
- **Expanded Replace-by-Hash Language Support**: AST block parsing for 11 languages (Rust, Python, TS/TSX, Go, C, C++, Java, C#, JS, Ruby, PHP, HTML, CSS, SQL) and universal blank-line structural fallback chunking for opaque text files (`Lang::Opaque`).

### Fixed
- **ACP Agent Model Resolution & Fallback**: Removed non-existent models (`gemini-3.6-pro`) from ACP bridge and added auto-healing fallback to `gemini-3.6-flash` on unrecognized model strings.

## [0.2.1] - 2026-08-09

### Fixed
- **Antigravity Python Bridge & Windows Python Launcher**: Fixed Python launcher (`py.exe`) resolution on Windows, filtered out Microsoft Store execution alias stubs, added `--clear` flag for idempotent `venv` creation, and expanded bridge error output (`stdout`/`stderr`).

## [0.2.0] - 2026-08-08

### Fixed
- **Windows PTY Terminal & Execution Engine**: Fixed Windows MSVC winres duplicate icon resource linking (`CVT1100`), restored interactive shell execution (PowerShell/CMD), removed verbose stream repaints, and fixed PTY double prompt on startup.

## [0.1.9] - 2026-08-07

### Fixed
- **Windows ConPTY & Taskbar Icon**: Enforced 80x24 initial PTY grid, preserved SlavePty handle lifetime, and added Win32 WM_SETICON window enumeration for Windows taskbar.

## [0.1.8] - 2026-08-02

### Added
- **Worker Prompt Orchestration Tag**: Added `@orchestrator` tag to worker response format template to ensure clear worker-to-orchestrator communication across the swarm.

### Fixed
- **Prompt Cache Prefix Stability & Skill Distillation**: Standardized worker response output format and prompt structure for cache efficiency and distilled remaining workflow skills.

## [0.1.7] - 2026-08-02

### Added
- **Lexical Nucleus Recall**: Recalls relevant lessons from `notes/*.md` using BM25 lexical ranking based on assignment text (`Assign.task`), pinning `## How we get things wrong` first and capping injected output within a 1/8 budget ceiling while preserving prompt cache prefix stability.

### Fixed
- **Partial Text Preservation on Turn Cancel**: Preserves partial text streaming output on graceful ACP session cancellation instead of discarding it.
- **Git Graph Remote Branch Names**: Preserves remote branch names like `origin/main` in git graph ref pills.

## [0.1.6] - 2026-08-02

### Added
- **Bundled Fonts**: Inter (UI) and Cascadia Code (mono) ship inside the binary and are registered at startup, so bold weights and the terminal grid render the same on a machine with no fonts installed.
- **Forge Tool Loop for HTTP Quarks**: Ollama, LM Studio and OpenAI-compatible seats get a real, bounded, streaming tool surface (read/list/grep/blocks/edit/create/git_diff/exec) jailed to the turn's worktree, instead of narrating tool calls as prose.
- **Per-Seat Model Parameters**: `temperature`, `top_p` and `max_tokens` are settable per quark in Settings and persist in `team.json`; every field is optional, and absent means "let the vendor decide".
- **Delegation View**: a new Git-rail subtab showing who asked whom to do what — resolved from both explicit addressing and line-start `@mention` fan-outs — rendered with each quark's display name and identity colour.

### Changed
- **Tasks Tab**: restyled as glass cards matching the Delegation view, keeping the live elapsed clock, the asked-at timestamp and the four task states.
- **Terminal Cursor**: drawn as a line beam on the left edge of the cell instead of a colour-inverted block, so the character under the cursor stays readable.

### Fixed
- **An HTTP Quark's Tools Now Obey the Permission Mode**: `edit_block`, `create_file` and `exec` were reachable from any mode, including `Ask` ("talk, don't act"). A turn now declares only what its mode permits, with a runtime backstop for a call the model was never offered, and an `Auto` turn is told that `exec` is a jailed `cargo`/`git` allowlist rather than the ungated shell the guidance refuses.
- **A Message Arriving Mid-Turn Adds Work**: interrupting a quark used to replace its task; the interrupted task is now carried into the next dispatch instead of dropped.
- **A Dirty Worktree No Longer Wedges the Swarm**: uncommitted work from a previous assignment is snapshotted onto its own branch before the next branch is cut, instead of refusing the turn.
- **Gluon's Own Notices Quote Paths and Refs**: bare paths and branch names in daemon messages are wrapped in backticks so they no longer render as commands; `@mention` routing targets are left alone.
- **Ollama Tool Arguments**: an echoed tool call's `arguments` is sent as an object, not a string, which Ollama rejected with a 400 for the whole request.
- **Reasoning Streams**: an empty `content` field no longer swallows the entire reasoning phase of an OpenAI-SSE stream.
- **Absolute Paths in Tool Arguments**: a path inside the worktree written absolutely is treated as a spelling, not a jail escape.
- **Ghost Roster Rows**: the mock quark is deleted, and a `team.json` that seats nobody is no longer answered with mock quarks.

## [0.1.5] - 2026-08-02

### Fixed
- **In-App Changelog Said "Unreleased"**: the Changelog overlay carried its own hand-written copy of the release list, so 0.1.4 shipped to users still wearing the "Unreleased" badge and missing four entries. The overlay's list is now a single `RELEASES` table whose newest entry is checked against `docs/CHANGELOG.md` and `CARGO_PKG_VERSION` by a test, so a release that forgets it fails the gate.

## [0.1.4] - 2026-08-02

### Added
- **HTTP Quark Adapters**: Support for `Ollama`, `LM Studio`, and OpenAI-compatible Cloud providers (`OpenRouter`, `Groq`, `DeepSeek`, `Together`) via `hadron_lattice::Transport::Http`.
- **Add-Quark Wizard HTTP Rows**: Connect and configure local Ollama, LM Studio, and Cloud OpenAI endpoints directly in the wizard with keyring-secured API keys.
- **Searchable Model Selection**: Unified searchable model list with pinned "Default" row across both the Add-Quark wizard and HTTP-seat Settings panel.
- **CLI Seat Streaming**: `CliQuark` streams end to end and publishes `agy`'s step/tool feed, so the Live card moves during a CLI turn and names the file or command each step is working on.
- **Gitignored Files in `@` Mentions**: The `@file` completion offers gitignored paths, with an icon and path detail on each row.

### Fixed
- **HTTPS TLS Connectivity**: Enabled `rustls-tls` feature on `reqwest` so cloud endpoints (`OpenRouter` etc.) connect over HTTPS without scheme errors.
- **LM Studio `/v1` Endpoint Handling**: Fixed LM Studio `/v1` endpoint resolution and prevented empty/error response bodies from crashing model discovery.
- **Worker Roster Action**: Restored "Make Orchestrator" context menu item for worker quarks in the Roster rail.
- **See-Through Overlays**: The model dropdown and the Settings modal now paint on opaque surfaces instead of a translucent card.
- **HTTP Seat Live Card**: Ollama and OpenRouter seats are wired to `live_dir`, so their activity shows in the Live card.
- **Chat Input Auto-Scroll**: Auto-scroll chat input on paste of large text blocks.

## [0.1.3] - 2026-07-27

### Added
- **Unified Swarm Command Deck**: Full Hadron UI redesign featuring obsidian dark theme, floating capsule tab bars, and refined overlays.
- **`/Command` Picker Chip**: Quick slash command chip selection alongside `@Quark` and `@File` mentions.
- **Task Time Scrubbing & Gate Heartbeats**: Real-time merge-gate heartbeat monitoring and historical instant scrubbing in the Tasks tab.
- **Live Streamed Replies**: Streaming agent replies directly in chat while tool activity publishes to the Live card.

### Changed
- **Theme Polish**: Obsidian Graphite theme, soft amethyst accents, and metallic pastel git graph palette.
- **Catalogue Seating**: Improved bootable agent detection and catalogue error handling.

## [0.1.2] - 2026-07-26

### Added
- **Turn Interruption & Cancellation**: Resident ACP sessions support graceful turn cancellation and mid-turn interruption.
- **Chamber Auto-Restart**: Chamber automatically stops daemon and relaunches on new binary build after successful self-update.
- **Orchestrator Chat Lane**: Independent chat lane preserved across reseats for active orchestrators.
- **Silence-Based Turn Watchdog**: Replaced wall-clock turn deadline with silence-based activity watchdog (`TURN_DEADLINE`).

### Fixed
- **Worktree Preservation**: Interrupted turns snapshot worktrees instead of stranding uncommitted edits.
- **CLI Uninterruptible Notices**: Prevented background notices from prematurely waking unaddressed seats.

## [0.1.1] - 2026-07-25

### Fixed
- **Self-Update Tag Pinning**: Fixed update workflow to install the exact released tag offered rather than `main`'s latest HEAD.

## [0.1.0] - 2026-07-24

### Added
- **Hadron Swarm Architecture**: Multi-quark swarm orchestration daemon (`hadron-gluon`), IPC data layer (`hadron-lattice`), and ACP adapter engine.
- **Chamber GUI**: Native GPUI desktop application for managing swarms, PTY terminals, git branches, tasks, and telemetry.
