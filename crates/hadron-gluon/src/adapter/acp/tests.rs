use super::*;
use super::model::{model_selector, permission_choice, resolve_model, ModelSelector};
use super::session::AcpSession;
use super::spend::{turn_spend, SpendWatermark};

use std::str::FromStr;
use std::sync::{Arc, Mutex};

use chrono::Utc;

use hadron_lattice::{live, Doing, Flavor, Mode, Projection, QuarkId};

use agent_client_protocol::schema::v1::{
    ContentBlock, InitializeRequest, NewSessionRequest, PermissionOptionKind, SessionConfigKind,
    SessionConfigOption, SessionConfigOptionCategory, SessionUpdate, StopReason, Usage as AcpUsage,
};
use agent_client_protocol::schema::ProtocolVersion;
use agent_client_protocol::{AcpAgent, Agent, ConnectionTo};

use crate::adapter::registry::AcpTarget;

fn usage(total: u64) -> AcpUsage {
    AcpUsage::new(total, total / 2, total / 2)
}

/// **The delta, and why it exists.** ACP reports token usage *cumulatively across
/// the session*, while a turn's spend is what that one turn cost. Feed the
/// cumulative number straight through and a 3-turn session bills
/// 100 + 250 + 400 for what actually cost 400 — the ledger would grow
/// quadratically in the length of the conversation.
#[test]
fn spend_is_the_delta_not_the_cumulative_total() {
    // usage(n) puts n/2 in input and n/2 in output, so fresh() == n.
    let (s1, w1) = turn_spend(SpendWatermark::default(), Some(&usage(100)));
    assert_eq!(s1.fresh(), Some(100));
    assert_eq!(w1.input, 50, "watermark follows the cumulative components");
    assert_eq!(w1.output, 50);

    // Turn 2: the agent reports 250 cumulative. This turn cost 150, not 250.
    let (s2, w2) = turn_spend(w1, Some(&usage(250)));
    assert_eq!(s2.fresh(), Some(150));

    // Turn 3: 400 cumulative → 150 this turn.
    let (s3, w3) = turn_spend(w2, Some(&usage(400)));
    assert_eq!(s3.fresh(), Some(150));
    assert_eq!(w3.input, 200);

    // The ledger sums the per-turn costs and lands on the agent's own total.
    assert_eq!(s1.fresh().unwrap() + s2.fresh().unwrap() + s3.fresh().unwrap(), 400);
}

/// **The bug this whole type exists to kill.** `total_tokens` is "sum of all token
/// types" — cache included — and cache reads dwarf everything: a turn with N tool
/// calls re-reads the whole prompt N times. The old adapter reported that total as
/// `used_tokens`, so acp-claude logged 1,307,987 for a turn whose real work was a
/// few greps, against opus's median of 5,338 for a full engineering turn.
///
/// `fresh()` must count input+output ONLY. If cache ever leaks back into it, this
/// fails.
#[test]
fn cache_reads_are_carried_but_never_counted_as_fresh() {
    let mut u = AcpUsage::new(300_000, 20, 2_400);
    u.cached_read_tokens = Some(250_000);
    u.cached_write_tokens = Some(45_000);

    let (spend, _) = turn_spend(SpendWatermark::default(), Some(&u));

    // The comparable unit: what the model actually processed anew.
    assert_eq!(spend.fresh(), Some(2_420), "input + output, and NOTHING else");
    // The cache is not discarded — it is just not confused with work.
    assert_eq!(spend.cached(), Some(295_000));
    assert_eq!(spend.cache_read, Some(250_000));
    assert_eq!(spend.cache_write, Some(45_000));
    // And the 300_000 `total_tokens` the old code used is nowhere in sight.
    assert_ne!(spend.fresh(), Some(300_000));
}

/// An agent that does not implement the (unstable) end-turn usage extension
/// reports nothing. **Absent is absent — `None`, not 0** — and the watermark must
/// NOT move, or the next real reading comes out as a bogus delta.
#[test]
fn an_agent_without_usage_reports_unknown_and_does_not_move_the_watermark() {
    let w0 = SpendWatermark { input: 250, output: 250, ..Default::default() };
    let (s, w) = turn_spend(w0, None);
    assert_eq!(s.fresh(), None, "unknown, NOT zero");
    assert!(s.is_empty());
    assert_eq!(w, w0, "watermark held");

    // and the next real reading is still a correct delta against it
    let (s2, _) = turn_spend(w, Some(&usage(560)));
    assert_eq!(s2.fresh(), Some(60));
}

/// An agent that reports tokens but no cache columns must get `None` for cache,
/// never `Some(0)` — a zero would assert a fact we do not have, and the UI could
/// not tell "no cache used" from "this agent doesn't report cache".
#[test]
fn a_missing_cache_column_is_unknown_not_zero() {
    let (spend, w) = turn_spend(SpendWatermark::default(), Some(&usage(100)));
    assert_eq!(spend.cache_read, None);
    assert_eq!(spend.cache_write, None);
    assert_eq!(spend.cached(), None, "unknown, not 0");
    assert_eq!(w.cache_read, 0, "and an unreported column does not move its watermark");
}

/// A counter that goes backwards (the agent restarted its count, or reports
/// per-turn despite the schema saying cumulative) must not silently drop the
/// turn's cost to zero.
#[test]
fn a_backwards_counter_is_read_as_an_absolute_not_as_zero() {
    let w0 = SpendWatermark { input: 500, output: 500, ..Default::default() };
    let (s, w) = turn_spend(w0, Some(&usage(42)));
    assert_eq!(s.fresh(), Some(42), "not 0");
    assert_eq!(w.input, 21, "and the watermark follows the agent");
}

#[test]
fn non_cumulative_spend_report_and_context_fallback_record_accurate_per_turn_tokens() {
    use super::spend::{turn_spend_from_report, turn_spend_with_context, SpendReport};

    // Per-turn (`cumulative: Some(false)`) reports must not subtract the previous watermark.
    let w0 = SpendWatermark { input: 1_000, output: 200, cache_read: 5_000, cache_write: 0 };
    let report = SpendReport {
        input: Some(1_500),
        output: Some(300),
        cache_read: Some(8_000),
        cache_write: None,
        cumulative: Some(false),
    };
    let (s1, w1) = turn_spend_from_report(w0, &report, None);
    assert_eq!(s1.input, Some(1_500));
    assert_eq!(s1.output, Some(300));
    assert_eq!(s1.cache_read, Some(8_000));
    assert_eq!(s1.fresh(), Some(1_800));
    assert_eq!(w1.input, 2_500);
    assert_eq!(w1.output, 500);
    assert_eq!(w1.cache_read, 13_000);

    // Via `AcpUsage` with `_meta.cumulative = false` (what `agy_acp.py` emits):
    let mut u = AcpUsage::new(9_800, 1_500, 300);
    u.cached_read_tokens = Some(8_000);
    let mut meta = serde_json::Map::new();
    meta.insert("cumulative".to_string(), serde_json::Value::Bool(false));
    u = u.meta(meta);
    let (s_meta, _) = turn_spend(w0, Some(&u));
    assert_eq!(s_meta.input, Some(1_500));
    assert_eq!(s_meta.output, Some(300));
    assert_eq!(s_meta.cache_read, Some(8_000));

    // Fallback when `PromptResponse.usage` is `None` but `usage_update` (`context`) was reported:
    let (s_ctx, w_ctx) = turn_spend_with_context(
        SpendWatermark { input: 50_000, ..Default::default() },
        None,
        Some((81_379, 2_000_000)),
    );
    assert_eq!(s_ctx.input, Some(31_379));
    assert_eq!(s_ctx.fresh(), Some(31_379));
    assert_eq!(w_ctx.input, 81_379);
}

/// Posture decides the answer to ACP's blocking permission request, and the
/// unattended postures are the only ones that *run commands*. Never fail open.
#[test]
fn permission_follows_the_turn_posture() {
    use super::model::RequestClass::Other;
    assert_eq!(permission_choice(Mode::Ask, Other), PermissionOptionKind::RejectOnce);
    assert_eq!(permission_choice(Mode::Write, Other), PermissionOptionKind::RejectOnce);
    assert_eq!(permission_choice(Mode::Auto, Other), PermissionOptionKind::AllowOnce);
    assert_eq!(permission_choice(Mode::Bypass, Other), PermissionOptionKind::AllowOnce);
}

/// **Write** means "edits auto-approve; every command asks you" — the CLI seat
/// maps it to `--mode accept-edits`. The ACP seat honoured neither half: it
/// rejected *every* permission request in Write, so the one sanctioned edit path
/// — a jailed, hash-checked `hadron_forge_*` MCP call — was refused as well, and
/// forge was reachable only in Auto/Bypass, exactly the postures where a native
/// `Write` already sails through unasked. A native edit stays refused in every
/// posture: that is what routes edits through forge in the first place.
#[test]
fn write_posture_approves_a_forge_edit_and_still_refuses_a_native_one() {
    use super::model::RequestClass::{Forge, NativeEdit, Other};
    use PermissionOptionKind::{AllowOnce, RejectOnce};

    assert_eq!(permission_choice(Mode::Write, Forge), AllowOnce, "forge IS the edit path");
    assert_eq!(permission_choice(Mode::Write, NativeEdit), RejectOnce);
    assert_eq!(permission_choice(Mode::Write, Other), RejectOnce, "a command still asks");

    // Ask never acts, whatever the tool.
    for class in [Forge, NativeEdit, Other] {
        assert_eq!(permission_choice(Mode::Ask, class), RejectOnce, "{class:?} in Ask");
    }
    // And a native edit is refused even unattended — forge or nothing.
    for mode in [Mode::Auto, Mode::Bypass] {
        assert_eq!(permission_choice(mode, NativeEdit), RejectOnce, "{mode:?}");
        assert_eq!(permission_choice(mode, Forge), AllowOnce, "{mode:?}");
    }
}

/// Build the shape the agent actually sends: a `Model` select alongside the other
/// config options it advertises (a `Mode` select, a `Fast mode` boolean), so the
/// tests below prove we pick the model out of a realistic crowd, not out of a list
/// of one.
fn advertised_options() -> Vec<SessionConfigOption> {
    use agent_client_protocol::schema::v1::{
        SessionConfigBoolean, SessionConfigSelect, SessionConfigSelectOption,
    };

    let model = SessionConfigOption::new(
        "model",
        "Model",
        SessionConfigKind::Select(SessionConfigSelect::new(
            "claude-sonnet-4-5",
            vec![
                SessionConfigSelectOption::new("claude-opus-4-8", "Opus 4.8"),
                SessionConfigSelectOption::new("claude-sonnet-4-5", "Sonnet 4.5"),
                SessionConfigSelectOption::new("claude-haiku-4-5", "Haiku 4.5"),
            ],
        )),
    )
    .category(SessionConfigOptionCategory::Model);

    // A NON-model select. If we picked by position, or by the id "model" happening
    // to sort first, this is what would catch it.
    let mode = SessionConfigOption::new(
        "mode",
        "Mode",
        SessionConfigKind::Select(SessionConfigSelect::new(
            "default",
            vec![
                SessionConfigSelectOption::new("default", "Always ask"),
                SessionConfigSelectOption::new("bypassPermissions", "Bypass"),
            ],
        )),
    )
    .category(SessionConfigOptionCategory::Mode);

    let fast = SessionConfigOption::new(
        "fast-mode",
        "Fast mode",
        SessionConfigKind::Boolean(SessionConfigBoolean::new(false)),
    );

    let effort = SessionConfigOption::new(
        "effort",
        "Thinking effort",
        SessionConfigKind::Select(SessionConfigSelect::new(
            "medium",
            vec![
                SessionConfigSelectOption::new("low", "Low"),
                SessionConfigSelectOption::new("medium", "Medium"),
                SessionConfigSelectOption::new("high", "High"),
            ],
        )),
    )
    .category(SessionConfigOptionCategory::ThoughtLevel);

    vec![mode, fast, model, effort]
}

/// The model picker is found by **category**, not by guessing the option's id — an
/// id is that agent's private business and a client that hard-codes one works for
/// exactly one agent.
#[test]
fn the_model_selector_is_found_by_category_not_by_name() {
    let s = model_selector(&advertised_options()).expect("a Model category is advertised");
    assert_eq!(s.config_id.to_string(), "model");
    assert_eq!(s.current, "claude-sonnet-4-5");
    assert_eq!(s.available.len(), 3, "the Mode select and the boolean are not models");
}

/// One boot must turn up every selector the agent advertised, not just the model —
/// so Settings can render effort and mode from the same probe instead of a second
/// one.
#[test]
fn one_probe_returns_every_selector_the_agent_advertised() {
    let opts = advertised_options();
    let sel = super::model::selectors_from(&opts);
    assert!(sel.model.is_some(), "Model category advertised");
    let effort = sel.effort.expect("ThoughtLevel category advertised");
    assert!(effort.available.iter().any(|m| m.value == "high"));
    assert!(sel.mode.is_some(), "Mode category advertised");
}

/// An agent that offers no model selector is not an error — it just cannot be
/// re-modelled. We must say "no picker", not invent one.
#[test]
fn an_agent_with_no_model_option_offers_no_picker() {
    let no_models: Vec<SessionConfigOption> = advertised_options()
        .into_iter()
        .filter(|o| o.category != Some(SessionConfigOptionCategory::Model))
        .collect();
    assert_eq!(model_selector(&no_models), None);
}

/// A seat's `model` is typed by a human, so resolution is forgiving — but it only
/// ever returns a value the **agent** offered. We never send a model we invented.
#[test]
fn a_seat_resolves_its_model_against_what_the_agent_offers() {
    let s = model_selector(&advertised_options()).unwrap();

    // Exact id.
    assert_eq!(resolve_model(&s, "claude-opus-4-8").as_deref(), Some("claude-opus-4-8"));
    // The human label.
    assert_eq!(resolve_model(&s, "Opus 4.8").as_deref(), Some("claude-opus-4-8"));
    // A bare family name — what a user actually types in `team.json`.
    assert_eq!(resolve_model(&s, "opus").as_deref(), Some("claude-opus-4-8"));
    assert_eq!(resolve_model(&s, "HAIKU").as_deref(), Some("claude-haiku-4-5"));

    // Asking for nothing changes nothing.
    assert_eq!(resolve_model(&s, ""), None);
    assert_eq!(resolve_model(&s, "   "), None);

    // Asking for what is ALREADY running is not a change — setting it again would
    // be a needless round trip and would make "we switched the model" a lie.
    assert_eq!(resolve_model(&s, "claude-sonnet-4-5"), None);
    assert_eq!(resolve_model(&s, "sonnet"), None);

    // A model this agent does not have resolves to nothing — we do NOT pass the
    // human's string through to the wire and hope.
    assert_eq!(resolve_model(&s, "gpt-5"), None);
    assert_eq!(resolve_model(&s, "gemini-3-pro"), None);
}

/// Agents may group their models by family. A group is a display affordance; for
/// *choosing*, the list is flat — and a grouped agent must be just as pickable.
#[test]
fn grouped_models_are_flattened_for_choosing() {
    use agent_client_protocol::schema::v1::{
        SessionConfigSelect, SessionConfigSelectGroup, SessionConfigSelectOption,
    };

    let grouped = SessionConfigOption::new(
        "model",
        "Model",
        SessionConfigKind::Select(SessionConfigSelect::new(
            "claude-sonnet-4-5",
            vec![
                SessionConfigSelectGroup::new(
                    "frontier",
                    "Frontier",
                    vec![SessionConfigSelectOption::new("claude-opus-4-8", "Opus 4.8")],
                ),
                SessionConfigSelectGroup::new(
                    "fast",
                    "Fast",
                    vec![
                        SessionConfigSelectOption::new("claude-sonnet-4-5", "Sonnet 4.5"),
                        SessionConfigSelectOption::new("claude-haiku-4-5", "Haiku 4.5"),
                    ],
                ),
            ],
        )),
    )
    .category(SessionConfigOptionCategory::Model);

    let s = model_selector(&[grouped]).expect("a grouped Model selector is still a selector");
    assert_eq!(s.available.len(), 3, "groups are flattened, not dropped");
    assert_eq!(resolve_model(&s, "opus").as_deref(), Some("claude-opus-4-8"));
}

/// The default boot command for `acp-claude`, and the free-form one. A seat is a
/// config row, so this is the whole "new provider without a code change" claim.
#[test]
fn a_target_renders_its_command_line() {
    assert_eq!(
        AcpTarget::claude_adapter().command_line(),
        "npx -y @agentclientprotocol/claude-agent-acp@latest"
    );
    let custom = AcpTarget { program: "goose".into(), args: vec!["acp".into()], env: Vec::new() };
    assert_eq!(custom.command_line(), "goose acp");
}

/// **The ACP carry path's pure core.** A resolved secret env must reach the
/// descriptor's `env` array in the exact shape `AcpAgent::from_str` (and the
/// underlying `McpServerStdio`/`EnvVariable` schema) expects — proven here by
/// round-tripping it through `AcpAgent::from_str` itself, not by re-implementing
/// the schema's shape as a second source of truth.
#[test]
fn acp_stdio_descriptor_includes_env() {
    let target = AcpTarget { program: "python".to_string(), args: vec!["a.py".to_string()], env: Vec::new() }
        .resolved()
        .expect("a bare program name needs no repo root");
    let json = super::session::acp_stdio_descriptor(&target, &[("GEMINI_API_KEY".to_string(), "k".to_string())]);

    let agent = AcpAgent::from_str(&json).expect("a well-formed stdio descriptor parses");
    let agent_client_protocol::schema::v1::McpServer::Stdio(stdio) = agent.into_server() else {
        panic!("expected a Stdio descriptor");
    };
    assert_eq!(stdio.command, std::path::PathBuf::from("python"));
    assert_eq!(stdio.args, vec!["a.py".to_string()]);
    assert_eq!(stdio.env.len(), 1);
    assert_eq!(stdio.env[0].name, "GEMINI_API_KEY");
    assert_eq!(stdio.env[0].value, "k");
}

/// **The no-secrets equivalence guarantee.** `boot` now ALWAYS builds a JSON
/// descriptor instead of a bare command string, so an ACP seat with no
/// `secret_env` must resolve to the exact same `command`/`args`/empty-`env` that
/// the old `AcpAgent::from_str(&target.command_line())` path produced — a seat
/// with no secrets must see no behaviour change at all.
#[test]
fn acp_stdio_descriptor_no_env_matches_bare_command() {
    let target = AcpTarget::claude_adapter();
    let json = super::session::acp_stdio_descriptor(&target.resolved().expect("no repo root needed"), &[]);

    let via_json = AcpAgent::from_str(&json).unwrap();
    let via_bare = AcpAgent::from_str(&target.command_line()).unwrap();

    let agent_client_protocol::schema::v1::McpServer::Stdio(json_stdio) = via_json.into_server() else {
        panic!("expected a Stdio descriptor");
    };
    let agent_client_protocol::schema::v1::McpServer::Stdio(bare_stdio) = via_bare.into_server() else {
        panic!("expected a Stdio descriptor");
    };

    // `name` is a cosmetic label only (`AcpAgent`'s stdio spawn never reads it —
    // see `spawn_process`), so it is deliberately excluded from this comparison;
    // only `command`/`args`/`env` affect what actually gets spawned.
    assert_eq!(json_stdio.command, bare_stdio.command);
    assert_eq!(json_stdio.args, bare_stdio.args);
    assert!(json_stdio.env.is_empty(), "no secret_env must mean an empty env array");
    assert_eq!(json_stdio.env.len(), bare_stdio.env.len());
}

#[test]
fn acp_stdio_descriptor_translates_wsl_env_and_injects_wslenv() {
    let target = AcpTarget {
        program: "agy".to_string(),
        args: vec!["acp".to_string()],
        env: Vec::new(),
    }
    .resolved()
    .expect("bare program needs no repo root");
    let work_dir = std::path::Path::new(r"\\wsl.localhost\Ubuntu\home\user\project\.hadron\trees\acp-agy");
    let env = vec![
        (
            "CARGO_TARGET_DIR".to_string(),
            r"\\wsl.localhost\Ubuntu\home\user\project\target".to_string(),
        ),
        ("CARGO_INCREMENTAL".to_string(), "0".to_string()),
    ];
    let json = super::session::acp_stdio_descriptor_sandboxed(
        &target,
        &env,
        work_dir,
        hadron_gatekeeper::SandboxMode::Off,
    );
    let agent = AcpAgent::from_str(&json).expect("valid stdio descriptor");
    let agent_client_protocol::schema::v1::McpServer::Stdio(stdio) = agent.into_server() else {
        panic!("expected Stdio descriptor");
    };
    assert_eq!(stdio.command, std::path::PathBuf::from("wsl.exe"));
    let target_dir = stdio
        .env
        .iter()
        .find(|e| e.name == "CARGO_TARGET_DIR")
        .expect("CARGO_TARGET_DIR present");
    assert_eq!(target_dir.value, "/home/user/project/target");
    let wslenv = stdio
        .env
        .iter()
        .find(|e| e.name == "WSLENV")
        .expect("WSLENV injected so wsl.exe forwards CARGO_TARGET_DIR into Linux guest");
    assert!(wslenv.value.contains("CARGO_TARGET_DIR/u"));
    assert!(wslenv.value.contains("CARGO_INCREMENTAL/u"));
}

/// A boot that cannot possibly work must FAIL the turn, not hang it. The pump
/// thread dies before `session/new`, and `boot` has to notice rather than park on
/// `ready_rx` forever. (This one is not `#[ignore]`d: it spawns a process, but a
/// nonexistent one, so it is local, free and fast.)
///
/// It also pins that a failed boot leaves **no** session behind — so the quark is
/// not wedged, and a later turn is free to try again. A resident transport that
/// cannot recover from a dead agent would be strictly worse than the one-shot CLI,
/// which gets recovery for free by spawning per turn.
#[tokio::test]
async fn a_dead_agent_fails_the_turn_instead_of_hanging() {
    let target = AcpTarget {
        program: "hadron-definitely-not-a-real-acp-agent".into(),
        args: vec![],
        env: Vec::new(),
    };
    let mut q = AcpQuark::new(QuarkId::new("dead"), Flavor::Worker, "", None, None, target)
        .with_sandbox(hadron_gatekeeper::SandboxMode::Off);

    for attempt in 1..=2 {
        let err =
            tokio::time::timeout(std::time::Duration::from_secs(30), q.excite(projection()))
                .await
                .unwrap_or_else(|_| panic!("boot must not hang (attempt {attempt})"))
                .expect_err("a nonexistent agent cannot open a session");
        eprintln!("boot error (attempt {attempt}): {err}");
        assert!(
            q.session.is_none(),
            "a failed boot must leave no session — the quark has to stay re-bootable"
        );
    }
}

/// Force-restart drops the resident session (which reaps the subprocess) and leaves
/// the quark re-bootable — the same post-condition as a failed boot, but on demand.
#[test]
fn reset_session_drops_the_session_and_stays_rebootable() {
    use crate::quark::Quark as _;
    let mut q = AcpQuark::new(
        QuarkId::new("acp-claude"),
        Flavor::Worker,
        "",
        None,
        None,
        AcpTarget::claude_adapter(),
    );
    // Stand in a live session (a dummy pump handle) without booting a real agent.
    let (turns_tx, _turns_rx) =
        tokio::sync::mpsc::channel(super::session::ACP_TURNS_CHANNEL_CAPACITY);
    let (cancels_tx, _cancels_rx) =
        tokio::sync::mpsc::channel(super::session::ACP_CANCELS_CHANNEL_CAPACITY);
    q.session = Some(AcpSession {
        turns: turns_tx,
        mode: Arc::new(Mutex::new(Mode::Ask)),
        model: Arc::new(Mutex::new(None)),
        cancels: cancels_tx,
        in_turn: Arc::new(std::sync::atomic::AtomicBool::new(false)),
        live: None,
        running_via_wsl: false,
        forge_attached: false,
    });
    assert!(q.session.is_some(), "precondition: a session is open");

    q.reset_session();
    assert!(q.session.is_none(), "reset_session must drop the resident session");

    // Idempotent: a second reset on an already-idle quark is a no-op, not a panic.
    q.reset_session();
    assert!(q.session.is_none());
}

/// **Task 3, Step 2 of the responsive-orchestrator plan.** A cancel requested
/// while no turn is in flight must report `false` and leave the session
/// completely undisturbed — no `session/cancel` signal sent for a pump that
/// isn't in the middle of anything.
#[test]
fn a_cancel_with_no_turn_in_flight_is_a_no_op() {
    let (turns_tx, _turns_rx) =
        tokio::sync::mpsc::channel(super::session::ACP_TURNS_CHANNEL_CAPACITY);
    let (cancels_tx, mut cancels_rx) =
        tokio::sync::mpsc::channel(super::session::ACP_CANCELS_CHANNEL_CAPACITY);
    let session = AcpSession {
        turns: turns_tx,
        mode: Arc::new(Mutex::new(Mode::Ask)),
        model: Arc::new(Mutex::new(None)),
        cancels: cancels_tx,
        in_turn: Arc::new(std::sync::atomic::AtomicBool::new(false)),
        live: None,
        running_via_wsl: false,
        forge_attached: false,
    };

    assert!(!session.request_cancel(), "no turn is in flight — must report false");
    assert!(
        cancels_rx.try_recv().is_err(),
        "must not send a cancel signal when nothing is in flight"
    );
}

/// The other side: a turn genuinely in flight reports `true` and the pump
/// actually receives the signal — the send half of the seam Task 4 depends on.
#[test]
fn a_cancel_with_a_turn_in_flight_signals_the_pump() {
    let (turns_tx, _turns_rx) =
        tokio::sync::mpsc::channel(super::session::ACP_TURNS_CHANNEL_CAPACITY);
    let (cancels_tx, mut cancels_rx) =
        tokio::sync::mpsc::channel(super::session::ACP_CANCELS_CHANNEL_CAPACITY);
    let session = AcpSession {
        turns: turns_tx,
        mode: Arc::new(Mutex::new(Mode::Ask)),
        model: Arc::new(Mutex::new(None)),
        cancels: cancels_tx,
        in_turn: Arc::new(std::sync::atomic::AtomicBool::new(true)),
        live: None,
        running_via_wsl: false,
        forge_attached: false,
    };

    assert!(session.request_cancel(), "a turn is in flight — must report true");
    // Second cancel while bounded(1) slot is full coalesces cleanly and returns true.
    assert!(session.request_cancel(), "coalesced cancel must report true");
    assert!(
        cancels_rx.try_recv().is_ok(),
        "the pump must receive the cancel signal"
    );
    assert!(
        cancels_rx.try_recv().is_err(),
        "bounded(1) cancel channel must coalesce duplicate signals"
    );
}

#[test]
fn streaming_transcript_buffer_caps_bytes_utf8_safely_and_throttles_drafts() {
    let mut buf = String::new();
    let mut step_break = false;
    let head = "HEAD-éé-";
    let mid = "m".repeat(200);
    let tail = "-TAIL-🚀";
    super::session::append_transcript_chunk_bounded(&mut buf, head, &mut step_break, 120);
    super::session::append_transcript_chunk_bounded(&mut buf, &mid, &mut step_break, 120);
    super::session::append_transcript_chunk_bounded(&mut buf, tail, &mut step_break, 120);
    assert!(buf.len() <= 120, "bounded len {} > 120", buf.len());
    assert!(buf.starts_with("HEAD-"), "must preserve head: {buf}");
    assert!(buf.ends_with(tail), "must preserve tail report/@mention: {buf}");
    assert!(buf.contains("truncated streaming transcript"), "missing marker: {buf}");

    let mut last = None;
    let t0 = std::time::Instant::now();
    let interval = std::time::Duration::from_millis(100);
    assert!(super::session::should_publish_draft(&mut last, t0, interval));
    assert!(!super::session::should_publish_draft(
        &mut last,
        t0 + std::time::Duration::from_millis(50),
        interval
    ));
    assert!(super::session::should_publish_draft(
        &mut last,
        t0 + std::time::Duration::from_millis(100),
        interval
    ));
}

fn projection() -> Projection {
    Projection {
        task: "Reply with exactly the word: pong".into(),
        invariants: String::new(),
        available_invariants: vec![],
        nucleus_digest: String::new(),
        nucleus_index: String::new(),
        nucleus_index_truncated: false,
        nucleus_index_budget_bytes: hadron_lattice::DEFAULT_NUCLEUS_INDEX_BUDGET_BYTES,
        nucleus_index_path: std::path::PathBuf::new(),
        nucleus_notes_dir: std::path::PathBuf::new(),
        live_activities: vec![], roster: vec![],
        field_window: vec![],
        field_truncated: false,
        git_diff: String::new(),
        cwd: std::env::temp_dir(),
        isolated: false,
        mode: Mode::Ask,
        active_skill: None,
        named_specifically: true,
        from_human_directly: false,
        has_forge_tools: true,
        gate_baseline_summary: None,
        last_turn_outcome: None,
        rotation_handoff: None,
        quark_notebook: None,
            quark_pride: None,
        peer_touched_files: vec![],
        project_gate_rules: vec![],
    }
}

/// **WHAT THE AGENT ACTUALLY ADVERTISES.** The model picker rested on a belief —
/// mine and agy's both — that it needed ACP **v2**. It does not. `config_options`
/// is on **v1**'s `NewSessionResponse`, and the agent has been sending it to us on
/// every single `session/new` while we discarded it.
///
/// This test is the receipt. It opens a real session against the real agent and
/// asserts a `Model` selector comes back with more than one model in it. If a future
/// agent stops advertising models, this is the test that says so.
///
/// Note the `env -u CLAUDECODE`: Claude Code refuses to boot inside another Claude
/// Code session, and it fails *by hanging*, not by erroring. That is what stopped
/// the previous attempt to reach this agent.
///
/// ```text
/// env -u CLAUDECODE cargo test -p hadron-gluon --lib \
///     acp::tests::the_agent_advertises_its_models -- --ignored --nocapture
/// ```
#[tokio::test]
#[ignore = "live: needs node + npx + an authenticated claude"]
async fn the_agent_advertises_its_models() {
    let command = AcpTarget::claude_adapter().command_line();
    let (tx, rx) = std::sync::mpsc::channel::<anyhow::Result<Option<ModelSelector>>>();

    std::thread::Builder::new()
        .name("hadron-acp-model-probe".to_string())
        .spawn(move || {
            let found = futures::executor::block_on(async move {
                let agent = AcpAgent::from_str(&command)
                    .map_err(|e| anyhow::anyhow!("bad command: {e}"))?;
                agent_client_protocol::Client
                    .builder()
                    .name("hadron")
                    .connect_with(agent, move |cx: ConnectionTo<Agent>| async move {
                        let init = cx
                            .send_request(InitializeRequest::new(ProtocolVersion::V1))
                            .block_task()
                            .await?;
                        eprintln!(
                            "agent: {:?} — it negotiated protocol {:?}",
                            init.agent_info.map(|i| i.name),
                            init.protocol_version,
                        );

                        let sess = cx
                            .send_request(NewSessionRequest::new(std::env::temp_dir()))
                            .block_task()
                            .await?;
                        let opts = sess.config_options.unwrap_or_default();
                        eprintln!(
                            "config_options it volunteered: {:?}",
                            opts.iter().map(|o| (&o.name, &o.category)).collect::<Vec<_>>()
                        );
                        Ok(model_selector(&opts))
                    })
                    .await
                    .map_err(|e| anyhow::anyhow!("ACP handshake failed: {e}"))
            });
            let _ = tx.send(found);
        })
        .expect("probe thread");

    let selector = rx
        .recv_timeout(std::time::Duration::from_secs(180))
        .expect("the agent must answer within 180s")
        .expect("the handshake must succeed")
        .expect("the agent MUST advertise a Model config option — that is the picker");

    eprintln!("\n=== the model picker, over ACP v1 ===");
    eprintln!("config_id : {:?}", selector.config_id);
    eprintln!("current   : {}", selector.current);
    for m in &selector.available {
        eprintln!("  - {} ({})", m.label, m.value);
    }

    assert!(
        selector.available.len() > 1,
        "a picker with one model is not a picker: {:?}",
        selector.available
    );
    // And the resolution the seat will actually do, end to end.
    assert!(
        selector.available.iter().any(|m| m.value.to_lowercase().contains("opus")
            || m.label.to_lowercase().contains("opus")),
        "expected an Opus among the offered models: {:?}",
        selector.available
    );
}

/// **THE PICKER, END TO END.** A seat says `model: "haiku"`; the agent must come up
/// running Haiku. This is the whole feature, and it is the difference between
/// "the protocol permits model selection" (a schema fact) and "Hadron selects the
/// model" (a Hadron fact).
///
/// It asks for Haiku deliberately: the agent's own default is Opus, so a pass
/// cannot be a false positive from us simply not changing anything.
///
/// ```text
/// env -u CLAUDECODE cargo test -p hadron-gluon --lib \
///     acp::tests::a_seat_gets_the_model_it_asked_for -- --ignored --nocapture
/// ```
#[tokio::test]
#[ignore = "live: needs node + npx + an authenticated claude"]
async fn a_seat_gets_the_model_it_asked_for() {
    let mut q = AcpQuark::new(
        QuarkId::new("acp"),
        Flavor::Worker,
        "haiku",
        None,
        None,
        AcpTarget::claude_adapter(),
    );

    let out = q.excite(projection()).await.expect("live ACP turn");
    eprintln!("reply: {:?}", out.message);

    let running = q.running_model().expect("the agent must report the model it is running");
    eprintln!("seat asked for : haiku");
    eprintln!("agent is running: {running}");
    assert_eq!(
        running, "haiku",
        "the seat asked for haiku and the agent's own default is opus — \
         if this says opus, the picker did not take"
    );
}

/// **THE LIVE ROUND TRIP.** Hadron speaks ACP to a real agent binary — the Claude
/// ACP adapter, booted with `npx` — and gets a real response back, over a real
/// resident session.
///
/// `#[ignore]`d by the same convention as the other live tests: it needs network
/// (npx fetches the adapter), Node, and an authenticated `claude`. Run it by hand:
///
/// ```text
/// cargo test -p hadron-gluon --lib acp:: -- --ignored --nocapture
/// ```
///
/// It asserts the things that are *structurally impossible* on the CLI transport:
/// two turns run on ONE session (the agent is booted once), and the second turn
/// can see what the first one said — which is the resident-session payoff. And it
/// prints the real token numbers, which is what `unstable_end_turn_token_usage`
/// bought us.
#[tokio::test]
#[ignore = "live: needs node + npx + an authenticated claude"]
async fn live_acp_round_trip_against_the_claude_adapter() {
    let mut q = AcpQuark::new(
        QuarkId::new("acp"),
        Flavor::Worker,
        "",
        None,
        None,
        AcpTarget::claude_adapter(),
    );

    // --- Turn 1: does a prompt cross the wire and come back?
    let mut t1 = projection();
    t1.task = "Reply with exactly the word: pong. Nothing else.".into();
    let o1 = q.excite(t1).await.expect("live ACP turn 1");
    eprintln!("\n=== TURN 1 ===");
    eprintln!("message     : {:?}", o1.message);
    eprintln!("spend       : {:?}", o1.usage.spend);
    eprintln!("usage       : {:?}", o1.usage);

    let m1 = o1.message.as_deref().unwrap_or("").to_lowercase();
    assert!(m1.contains("pong"), "a real reply came back over ACP, got {m1:?}");

    // Real, structured, per-turn tokens — the thing the agy adapter cannot do.
    assert!(o1.usage.spend.fresh().unwrap_or(0) > 0, "end-turn token usage must be real, not 0");

    // --- Turn 2: the SESSION is resident. The agent was booted once and still
    // remembers turn 1 — so we can ask it about turn 1 without re-sending it.
    let mut t2 = projection();
    t2.field_window = vec![hadron_lattice::Event::new(
        hadron_lattice::Actor::Human,
        None,
        hadron_lattice::Kind::Message { body: "Dummy message to prevent session reset".into() },
    )];
    t2.task = "What single word did you just say? Reply with only that word.".into();
    let o2 = q.excite(t2).await.expect("live ACP turn 2");
    eprintln!("\n=== TURN 2 ===");
    eprintln!("message     : {:?}", o2.message);
    eprintln!("spend       : {:?}", o2.usage.spend);
    eprintln!("usage       : {:?}", o2.usage);
    eprintln!("cumulative watermark: {:?}", q.last_spend);

    let m2 = o2.message.as_deref().unwrap_or("").to_lowercase();
    assert!(
        m2.contains("pong"),
        "the session is RESIDENT: turn 2 recalls turn 1 without us re-sending it, got {m2:?}"
    );

    // Turn 2 is billed for turn 2, not for the whole session — the delta is real.
    assert!(o2.usage.spend.fresh().is_some(), "turn 2 has its own cost");
    let cumulative = q.last_spend.input + q.last_spend.output;
    if q.last_spend.input >= o1.usage.spend.input.unwrap_or(0) as u64 {
        assert!(
            (o1.usage.spend.fresh().unwrap_or(0) as u64
                + o2.usage.spend.fresh().unwrap_or(0) as u64)
                <= cumulative.max(1),
            "per-turn deltas must not exceed the agent's own cumulative total"
        );
    }
}

/// **The Antigravity seat says WHY it cannot start.** This is the fix for the seat
/// that "responded and automatically errored": the adapter used to return its
/// failure inside `result`, which a JSON-RPC client reads as *success*, so the
/// reason never reached Hadron and the turn died with a bare `stopReason: error`.
///
/// The assertion is on the **reason**, not on the failure. Any broken seat fails;
/// only a correctly-reporting one tells you it needs a key — and it must arrive
/// through Hadron's own ACP client (`probe`, what the chamber's "Connect" runs),
/// because that is the path that was swallowing it.
///
/// No credential needed — the *absence* of one is the case under test:
///
/// ```text
/// cargo test -p hadron-gluon --lib acp::tests::the_antigravity_seat_names_the_credential_it_lacks -- --ignored --nocapture
/// ```
#[test]
#[ignore = "live: spawns the Antigravity SDK venv (crates/hadron-gluon/scripts/venv)"]
fn the_antigravity_seat_names_the_credential_it_lacks() {
    // The SDK authenticates by API key ONLY — it has no OAuth path, so it cannot
    // reuse the agy CLI's login. Guarantee the key is absent: that is the state
    // the daemon is actually in without an explicit API key.
    unsafe { std::env::remove_var("GEMINI_API_KEY") };

    // The catalogue owns the command. But it stores a path RELATIVE to the
    // workspace root, and a test runs from the crate dir — so anchor it rather
    // than restate it. (That relativity is a live hazard: the seat only spawns
    // while the daemon's cwd IS the workspace root.)
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(|p| p.parent())
        .expect("crates/hadron-gluon sits two levels under the workspace root");
    let preset = AcpTarget::for_vendor("agy").expect("agy is in the catalogue");
    let target = AcpTarget {
        program: root.join(&preset.program).display().to_string(),
        args: preset.args.iter().map(|a| root.join(a).display().to_string()).collect(),
        env: Vec::new(),
    };

    let outcome = super::model::probe(&target);

    let err = outcome.expect_err("without a key the Antigravity agent cannot start").to_string();
    eprintln!("\n=== what Hadron is told ===\n{err}\n");
    assert!(
        err.contains("GEMINI_API_KEY"),
        "the seat must name the credential it lacks, not just fail; got {err:?}"
    );
}

/// **The live-preview proof.** The agent streams its thoughts and tool calls to
/// us on every turn — we used to drop them on the floor. This asserts that a real
/// turn now *publishes* them, and that the quark goes **idle** when it ends.
///
/// It watches the live dir from a second task while the turn runs, because the
/// whole point is what is visible **mid-turn**: an assertion made after `excite`
/// returns could never tell the difference between "it streamed" and "it never
/// did", since a finished turn is idle either way.
///
/// ```text
/// cargo test -p hadron-gluon --lib acp::tests::a_live_turn_publishes_what_it_is_doing -- --ignored --nocapture
/// ```
#[tokio::test]
#[ignore = "live: needs node + npx + an authenticated claude"]
async fn a_live_turn_publishes_what_it_is_doing() {
    let dir = std::env::temp_dir().join(format!("hadron-live-test-{}", ulid::Ulid::new()));
    let id = QuarkId::new("acp");

    let mut q = AcpQuark::new(id.clone(), Flavor::Worker, "", None, None, AcpTarget::claude_adapter())
        .watching(dir.clone());

    // Watch the live dir while the turn is in flight.
    let finished = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let finished_clone = finished.clone();
    let (watch_dir, watch_id) = (dir.clone(), id.clone());
    let seen = tokio::spawn(async move {
        let mut seen: Vec<Doing> = Vec::new();
        for _ in 0..600 {
            if finished_clone.load(std::sync::atomic::Ordering::Relaxed) {
                break;
            }
            if let Some(a) = live::read(&watch_dir, &watch_id, Utc::now()) {
                if seen.last() != Some(&a.doing) {
                    eprintln!("[live] {} — {}", a.doing.label(), a.detail);
                    seen.push(a.doing);
                }
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        seen
    });

    let mut t = projection();
    t.mode = Mode::Bypass;
    // A task that forces a tool call: the agent must LOOK at the tree, so we get
    // a `ToolCall` update and not just thought chunks.
    t.task = "List the files in the current directory using your tools, then reply with the word: done.".into();
    let out = q.excite(t).await.expect("live ACP turn");
    eprintln!("reply: {:?}", out.message);

    finished.store(true, std::sync::atomic::Ordering::Relaxed);
    let seen = seen.await.unwrap_or_default();

    assert!(
        !seen.is_empty(),
        "the agent's mid-turn stream must reach the live feed — this is the \
         `acp.rs` `_ => {{}}` arm that used to throw it away"
    );

    // The turn is over, so the quark is idle. Absence IS idle: the file is gone.
    assert_eq!(
        live::read(&dir, &id, Utc::now()),
        None,
        "a finished turn must leave no activity behind"
    );
}

/// The live detail a human reads mid-turn: a kind verb + file for file tools,
/// the real command line for a shell call, the bare title only as a last resort.
#[test]
fn tool_call_detail_enriches_the_bare_title() {
    let call = |json: &str| -> agent_client_protocol::schema::v1::ToolCall {
        serde_json::from_str(json).expect("test ToolCall")
    };

    // A file tool with a location: verb + file name, not the title.
    let read = call(
        r#"{"toolCallId":"1","title":"Read","kind":"read",
            "locations":[{"path":"/repo/crates/hadron-gluon/src/lib.rs"}]}"#,
    );
    assert_eq!(session::tool_call_detail(&read), "Reading lib.rs");

    // A shell call: the actual command beats the generic "Terminal" title.
    let sh = call(
        r#"{"toolCallId":"2","title":"Terminal","kind":"execute",
            "rawInput":{"command":"cargo test --workspace"}}"#,
    );
    assert_eq!(session::tool_call_detail(&sh), "Running `cargo test --workspace`");

    // A long multi-line command is first-line-only and cut at 80 CHARS, not bytes.
    let long = format!(
        r#"{{"toolCallId":"3","title":"Terminal","kind":"execute",
            "rawInput":{{"command":"echo {}\nsecond line"}}}}"#,
        "é".repeat(100)
    );
    let detail = session::tool_call_detail(&call(&long));
    assert!(detail.starts_with("Running `echo ééé"));
    assert!(detail.ends_with("…`"));
    assert!(!detail.contains("second line"));

    // Nothing richer than the title → the title.
    let other = call(r#"{"toolCallId":"4","title":"Do a thing","kind":"other"}"#);
    assert_eq!(session::tool_call_detail(&other), "Do a thing");
}

/// `AcpLoopGuard` fires on the Nth identical tool-call START (distinct ids), exactly
/// once; a re-sent `ToolCall` with the same id (one in-flight call) never counts,
/// and a different call in between resets the streak.
#[test]
fn acp_loop_guard_fires_once_on_repeated_identical_tool_calls() {
    let call = |id: &str, cmd: &str| -> agent_client_protocol::schema::v1::ToolCall {
        serde_json::from_str(&format!(
            r#"{{"toolCallId":"{id}","title":"Terminal","kind":"execute","rawInput":{{"command":"{cmd}"}}}}"#
        ))
        .expect("test ToolCall")
    };
    let threshold = crate::watchdog::DEFAULT_LOOP_THRESHOLD;

    // The same in-flight call re-sent many times is ONE operation.
    let mut guard = session::AcpLoopGuard::default();
    for _ in 0..threshold * 3 {
        assert_eq!(guard.observe_tool_call(&call("same", "cargo test")), None);
    }
    assert!(guard.diagnostic().is_none());

    // A different call in between resets the streak.
    let mut guard = session::AcpLoopGuard::default();
    for i in 0..threshold - 1 {
        assert_eq!(guard.observe_tool_call(&call(&format!("a{i}"), "cargo test")), None);
    }
    assert_eq!(guard.observe_tool_call(&call("b", "ls")), None);
    assert!(guard.diagnostic().is_none());

    // N identical starts with distinct ids fire, once.
    let mut guard = session::AcpLoopGuard::default();
    let mut fired = Vec::new();
    for i in 0..threshold + 2 {
        if let Some(d) = guard.observe_tool_call(&call(&format!("c{i}"), "cargo test")) {
            fired.push((i, d));
        }
    }
    assert_eq!(fired.len(), 1, "must fire exactly once: {fired:?}");
    assert_eq!(fired[0].0, threshold - 1);
    assert!(fired[0].1.contains("LoopWatchdog auto-diagnostic"));
    assert_eq!(guard.diagnostic(), Some(fired[0].1.as_str()));
}

/// A running tool's own output — a shell command's stdout, a file diff — beats
/// the static verb published when the call started, so the live card can show
/// the actual stream instead of a fixed "Running `cmd`" for the whole call.
#[test]
fn tool_call_update_detail_prefers_streamed_content_over_the_title() {
    let update = |json: &str| -> agent_client_protocol::schema::v1::ToolCallUpdate {
        serde_json::from_str(json).expect("test ToolCallUpdate")
    };

    // Streamed stdout content beats a title that didn't change, and multiline stdout
    // is truncated to its first non-empty line so live cards never stretch vertically.
    let stdout = update(
        r#"{"toolCallId":"1","title":"Terminal",
            "content":[{"type":"content","content":{"type":"text","text":"\nCompiling hadron-gluon...\nFinished dev profile"}}]}"#,
    );
    assert_eq!(
        session::tool_call_update_detail(&stdout).as_deref(),
        Some("Compiling hadron-gluon...")
    );

    // A diff names the file it touched, not the raw before/after text.
    let diff = update(
        r#"{"toolCallId":"2",
            "content":[{"type":"diff","path":"/repo/src/lib.rs","newText":"fn main() {}"}]}"#,
    );
    assert_eq!(session::tool_call_update_detail(&diff).as_deref(), Some("Edited lib.rs"));

    // No content → fall back to a title update, if any.
    let title_only = update(r#"{"toolCallId":"3","title":"Completed"}"#);
    assert_eq!(session::tool_call_update_detail(&title_only).as_deref(), Some("Completed"));

    // A bare status flip with neither content nor title has nothing to show —
    // the caller must leave the previous detail alone rather than blank it.
    let status_only = update(r#"{"toolCallId":"4","status":"completed"}"#);
    assert_eq!(session::tool_call_update_detail(&status_only), None);
}

/// The regression this exists for: a worker's final `@orchestrator` report
/// arrived as a separate `AgentMessageChunk` notification right after a
/// narration sentence, with no whitespace of its own. Glued with a bare
/// `push_str`, `"...now.@orchestrator done"` is one line — `parse_all_addressees`
/// only matches a mention that STARTS a line, so the report silently routed to
/// nobody. A paragraph break between notifications restores the line start.
#[test]
fn append_message_chunk_separates_notifications_so_a_trailing_mention_starts_a_line() {
    let mut transcript = String::new();
    session::append_message_chunk(&mut transcript, "Committing now.");
    session::append_message_chunk(&mut transcript, "@orchestrator Task 2 complete.");
    assert!(
        transcript.lines().any(|l| l == "@orchestrator Task 2 complete."),
        "transcript: {transcript:?}"
    );
}

/// No spurious blank line when a chunk already carries its own leading/trailing
/// whitespace (the common case: the model's own text already has "\n\n" before
/// a fresh paragraph) — the separator is only inserted when truly needed.
#[test]
fn append_message_chunk_does_not_double_up_existing_whitespace() {
    let mut transcript = String::new();
    session::append_message_chunk(&mut transcript, "First paragraph.\n\n");
    session::append_message_chunk(&mut transcript, "@orchestrator second paragraph.");
    assert_eq!(transcript, "First paragraph.\n\n@orchestrator second paragraph.");
}

/// The first chunk never gets a leading separator.
#[test]
fn append_message_chunk_first_chunk_has_no_leading_separator() {
    let mut transcript = String::new();
    session::append_message_chunk(&mut transcript, "hello");
    assert_eq!(transcript, "hello");
}

/// **The bug that made `acp-agy` bill tokens and post nothing.** The Python SDK
/// adapter (`scripts/agy_acp.py`) hand-rolls the `session/update` JSON, and the
/// Rust client here is the only thing that ever deserializes it — the Rust tests
/// exercised Rust *types*, never the Python's actual output, so a wire mismatch
/// sailed through. `SessionUpdate` is `#[serde(tag = "sessionUpdate")]`: the
/// discriminator MUST be `sessionUpdate`, not `type`. Feed the exact object the
/// adapter emits and prove it lands as `AgentMessageChunk` with the text intact.
#[test]
fn the_python_adapters_message_update_deserializes_to_a_text_chunk() {
    let update: SessionUpdate = serde_json::from_value(serde_json::json!({
        "sessionUpdate": "agent_message_chunk",
        "content": {"type": "text", "text": "PONG"}
    }))
    .expect("the adapter's `sessionUpdate`-tagged object must deserialize");

    match update {
        SessionUpdate::AgentMessageChunk(chunk) => match chunk.content {
            ContentBlock::Text(t) => assert_eq!(t.text, "PONG"),
            other => panic!("expected a text content block, got {other:?}"),
        },
        other => panic!("expected AgentMessageChunk, got {other:?}"),
    }
}

/// The negative control: the OLD shape the adapter used to send — discriminator
/// `type` instead of `sessionUpdate` — does NOT deserialize. This is exactly why
/// every chunk was silently dropped and the turn posted an empty message.
#[test]
fn the_old_type_tagged_shape_fails_to_deserialize() {
    let result: Result<SessionUpdate, _> = serde_json::from_value(serde_json::json!({
        "type": "agent_message_chunk",
        "content": {"type": "text", "text": "PONG"}
    }));
    assert!(
        result.is_err(),
        "a `type`-tagged update must fail — if this ever passes, the wire drift is back"
    );
}

/// The usage update travels the same path and must survive the same contract.
#[test]
fn the_python_adapters_usage_update_deserializes() {
    let update: SessionUpdate = serde_json::from_value(serde_json::json!({
        "sessionUpdate": "usage_update",
        "used": 13570,
        "size": 2000000
    }))
    .expect("the adapter's usage update must deserialize");

    match update {
        SessionUpdate::UsageUpdate(u) => {
            assert_eq!(u.used, 13570);
            assert_eq!(u.size, 2000000);
        }
        other => panic!("expected UsageUpdate, got {other:?}"),
    }
}

#[test]
fn the_python_adapters_tool_call_update_deserializes() {
    let update: SessionUpdate = serde_json::from_value(serde_json::json!({
        "sessionUpdate": "tool_call",
        "toolCallId": "call-1",
        "title": "run_command: cargo test",
        "kind": "other"
    }))
    .expect("the adapter's tool_call update must deserialize");

    match update {
        SessionUpdate::ToolCall(call) => {
            assert_eq!(session::tool_call_detail(&call), "run_command: cargo test");
        }
        other => panic!("expected ToolCall, got {other:?}"),
    }
}

/// **Option C, verified against the exact wire shape.** `claude-agent-acp`'s
/// `rate_limit_event` arm sends this precise `_meta` object (see
/// `.hadron/docs/plans/2026-07-24-claude-plan-limits-in-stats.md`) — assert on that
/// JSON, not on our own structs (the `acp-agy-wire-contract-mismatch` lesson).
#[test]
fn a_claude_rate_limit_meta_deserializes_and_maps_to_a_quota_bucket() {
    let update: SessionUpdate = serde_json::from_value(serde_json::json!({
        "sessionUpdate": "usage_update",
        "used": 13570,
        "size": 2000000,
        "_meta": {
            "_claude/rateLimit": {
                "status": "allowed",
                "rateLimitType": "five_hour",
                "utilization": 0.42,
                "resetsAt": 1_800_000_000i64
            }
        }
    }))
    .expect("the agent's usage_update + _meta must deserialize");

    let meta = match update {
        SessionUpdate::UsageUpdate(u) => u.meta.expect("_meta must be present"),
        other => panic!("expected UsageUpdate, got {other:?}"),
    };

    let bucket = super::session::parse_claude_rate_limit(&meta)
        .expect("a well-formed _claude/rateLimit must yield a bucket");
    assert_eq!(bucket.key, "claude-five_hour");
    assert!((bucket.remaining_fraction - 0.58).abs() < 1e-9);
    assert_eq!(
        bucket.reset_time.expect("resetsAt must map to a timestamp").timestamp(),
        1_800_000_000
    );
}

/// No `_meta` at all (every non-Claude ACP agent, and Claude before its first
/// `rate_limit_event`) must yield no bucket — absent is not zero.
#[test]
fn no_meta_yields_no_claude_quota_bucket() {
    let update: SessionUpdate = serde_json::from_value(serde_json::json!({
        "sessionUpdate": "usage_update",
        "used": 13570,
        "size": 2000000
    }))
    .expect("a bare usage_update must still deserialize");

    match update {
        SessionUpdate::UsageUpdate(u) => assert!(u.meta.is_none()),
        other => panic!("expected UsageUpdate, got {other:?}"),
    }
}

/// A `_meta` block present but missing the Claude key (another vendor's extension,
/// or a malformed payload) must also yield no bucket rather than a garbage one.
#[test]
fn a_meta_without_the_claude_key_yields_no_bucket() {
    let update: SessionUpdate = serde_json::from_value(serde_json::json!({
        "sessionUpdate": "usage_update",
        "used": 1,
        "size": 2,
        "_meta": { "someOtherVendor/thing": {"foo": "bar"} }
    }))
    .expect("must deserialize");

    let meta = match update {
        SessionUpdate::UsageUpdate(u) => u.meta.expect("_meta must be present"),
        other => panic!("expected UsageUpdate, got {other:?}"),
    };
    assert!(super::session::parse_claude_rate_limit(&meta).is_none());
}

#[test]
fn a_claude_rate_limit_without_rate_limit_type_falls_back_to_claude_limit_key() {
    let update: SessionUpdate = serde_json::from_value(serde_json::json!({
        "sessionUpdate": "usage_update",
        "used": 100,
        "size": 1000,
        "_meta": {
            "_claude/rateLimit": {
                "status": "allowed",
                "utilization": 0.25
            }
        }
    }))
    .expect("deserializes");

    let meta = match update {
        SessionUpdate::UsageUpdate(u) => u.meta.expect("_meta present"),
        other => panic!("expected UsageUpdate, got {other:?}"),
    };

    let bucket = super::session::parse_claude_rate_limit(&meta)
        .expect("missing rateLimitType must fall back to key claude-limit");
    assert_eq!(bucket.key, "claude-limit");
    assert!((bucket.remaining_fraction - 0.75).abs() < 1e-9);
}

#[test]
fn a_claude_rate_limit_without_utilization_returns_none() {
    let update: SessionUpdate = serde_json::from_value(serde_json::json!({
        "sessionUpdate": "usage_update",
        "used": 100,
        "size": 1000,
        "_meta": {
            "_claude/rateLimit": {
                "status": "allowed",
                "rateLimitType": "five_hour"
            }
        }
    }))
    .expect("deserializes");

    let meta = match update {
        SessionUpdate::UsageUpdate(u) => u.meta.expect("_meta present"),
        other => panic!("expected UsageUpdate, got {other:?}"),
    };

    assert!(super::session::parse_claude_rate_limit(&meta).is_none());
}

#[test]
fn quota_buckets_persist_and_accumulate_across_turns() {
    use std::sync::{Arc, Mutex};
    use hadron_lattice::QuotaBucket;

    let quota = Arc::new(Mutex::new(Vec::<QuotaBucket>::new()));

    // Turn 1 receives five_hour bucket
    let meta1: serde_json::Map<String, serde_json::Value> = serde_json::from_value(serde_json::json!({
        "_claude/rateLimit": {
            "rateLimitType": "five_hour",
            "utilization": 0.10
        }
    })).unwrap();

    let bucket1 = super::session::parse_claude_rate_limit(&meta1).unwrap();
    {
        let mut q = quota.lock().unwrap();
        match q.iter_mut().find(|b| b.key == bucket1.key) {
            Some(existing) => *existing = bucket1,
            None => q.push(bucket1),
        }
    }

    // Turn 2 receives seven_day bucket (and turn start does NOT clear quota)
    let meta2: serde_json::Map<String, serde_json::Value> = serde_json::from_value(serde_json::json!({
        "_claude/rateLimit": {
            "rateLimitType": "seven_day",
            "utilization": 0.30
        }
    })).unwrap();

    let bucket2 = super::session::parse_claude_rate_limit(&meta2).unwrap();
    {
        let mut q = quota.lock().unwrap();
        match q.iter_mut().find(|b| b.key == bucket2.key) {
            Some(existing) => *existing = bucket2,
            None => q.push(bucket2),
        }
    }

    let snapshot = quota.lock().unwrap().clone();
    assert_eq!(snapshot.len(), 2);
    let keys: Vec<&str> = snapshot.iter().map(|b| b.key.as_str()).collect();
    assert!(keys.contains(&"claude-five_hour"));
    assert!(keys.contains(&"claude-seven_day"));
}

fn quota_tmp_dir() -> std::path::PathBuf {
    let p = std::env::temp_dir().join(format!("hadron-acp-quota-{}", ulid::Ulid::new()));
    std::fs::create_dir_all(&p).unwrap();
    p
}

/// **The gap this closes.** Before this, the accumulator in `AcpSession::boot`
/// lived only in an `Arc<Mutex<..>>` that died with the session — a resident
/// agent re-booting (or a `/clear`, which drops the session outright) started
/// blind to a still-valid window. `seed_quota` + `merge_and_persist_bucket` are
/// what `boot` and the `UsageUpdate` handler actually call; this proves the round
/// trip through the real production path, not just the lattice store underneath it.
#[test]
fn a_bucket_written_by_one_session_is_visible_to_a_fresh_one() {
    let dir = quota_tmp_dir();
    let quark = QuarkId::new("acp-claude");
    let bucket = hadron_lattice::QuotaBucket {
        key: "claude-five_hour".to_string(),
        remaining_fraction: 0.42,
        reset_time: None,
    };

    // "session 1" boots with nothing, sees a bucket, persists it.
    let mut session1 = super::session::seed_quota(Some(&dir), &quark);
    assert!(session1.is_empty(), "nothing persisted yet");
    super::session::merge_and_persist_bucket(&mut session1, bucket.clone(), Some(&dir), &quark);

    // "session 2" is a fresh boot — a new Mutex, seeded from what session 1 left.
    let session2 = super::session::seed_quota(Some(&dir), &quark);
    assert_eq!(session2, vec![bucket]);
}

/// **The store must not filter.** `render/stats.rs`'s `quota_is_live` is what
/// hides an expired bucket; the persistence layer's job is only to remember what
/// was last seen, so a lapsed window still comes back on a fresh seed exactly as
/// it was written.
#[test]
fn an_expired_persisted_bucket_still_round_trips() {
    let dir = quota_tmp_dir();
    let quark = QuarkId::new("acp-claude");
    let expired = hadron_lattice::QuotaBucket {
        key: "claude-five_hour".to_string(),
        remaining_fraction: 0.06,
        reset_time: Some(Utc::now() - chrono::Duration::hours(6)),
    };

    let mut quota = Vec::new();
    super::session::merge_and_persist_bucket(&mut quota, expired.clone(), Some(&dir), &quark);

    let reloaded = super::session::seed_quota(Some(&dir), &quark);
    assert_eq!(reloaded, vec![expired], "the renderer decides what to show, not the store");
}

/// A quark with no field on disk (tests, and any caller not watching) must not
/// be blocked by persistence — same convention as `LiveFeed`'s `Option`.
#[test]
fn seeding_with_no_dir_yields_an_empty_accumulator() {
    let quark = QuarkId::new("acp-claude");
    assert!(super::session::seed_quota(None, &quark).is_empty());
}

/// **The Settings model probe's boundary.** `agy_acp.py` now answers `session/new`
/// with its static model list and WITHOUT booting the SDK — so model detection no
/// longer needs the API key or a live Google connection (that dependency is why the
/// probe failed with "handshake failed …" whenever the key/keychain or Google was
/// momentarily unreachable, and it billed a connection on every Settings open). The
/// Rust client is the only thing that deserializes that response, so — per the
/// wire-contract lesson — assert the EXACT JSON the adapter emits deserializes to a
/// `NewSessionResponse` and that `model_selector` finds the model in it. This is the
/// proof the dropdown populates; the boot is deferred to the first prompt.
#[test]
fn the_python_adapters_session_new_response_yields_the_model_selector() {
    use agent_client_protocol::schema::v1::NewSessionResponse;

    // Byte-for-byte the object session/new returns (camelCase, `category: "model"`).
    let resp: NewSessionResponse = serde_json::from_value(serde_json::json!({
        "sessionId": "60a83257-f0dc-46b4-a21e-bd7076ab1bd9",
        "configOptions": [{
            "id": "model",
            "name": "Model",
            "type": "select",
            "category": "model",
            "currentValue": "gemini-3.6-flash",
            "options": [{"value": "gemini-3.6-flash", "name": "gemini-3.6-flash"}]
        }]
    }))
    .expect("the adapter's session/new response must deserialize to NewSessionResponse");

    let opts = resp.config_options.unwrap_or_default();
    let selector = model_selector(&opts).expect("the model selector must be found by category");
    assert_eq!(selector.current, "gemini-3.6-flash");
    assert_eq!(selector.available.len(), 1);
    assert_eq!(selector.available[0].value, "gemini-3.6-flash");
}

#[test]
fn the_python_adapters_set_config_option_response_deserializes() {
    use agent_client_protocol::schema::v1::SetSessionConfigOptionResponse;

    let resp: SetSessionConfigOptionResponse = serde_json::from_value(serde_json::json!({
        "configOptions": [{
            "id": "model",
            "name": "Model",
            "type": "select",
            "category": "model",
            "currentValue": "gemini-3.8-flash",
            "options": [
                {"value": "gemini-3.8-flash", "name": "Gemini 3.8 Flash"},
                {"value": "gemini-3.6-flash", "name": "Gemini 3.6 Flash"}
            ]
        }]
    }))
    .expect("the adapter's session/set_config_option response must deserialize to SetSessionConfigOptionResponse");

    let selector = model_selector(&resp.config_options).expect("model selector found in updated options");
    assert_eq!(selector.current, "gemini-3.8-flash");

    // Negative control: the empty object {} that agy_acp.py used to return MUST fail to deserialize
    let empty_res = serde_json::from_value::<SetSessionConfigOptionResponse>(serde_json::json!({}));
    assert!(empty_res.is_err(), "empty object without configOptions must fail deserialization");
}

#[test]
fn native_edit_request_is_detected_and_rejected() {
    use agent_client_protocol::schema::v1::{
        PermissionOption, PermissionOptionKind, RequestPermissionRequest, ToolCallUpdate, ToolCallUpdateFields, ToolKind,
    };

    let make_req = |kind: Option<ToolKind>, title: Option<&str>| -> RequestPermissionRequest {
        let mut fields = ToolCallUpdateFields::default();
        fields.kind = kind;
        fields.title = title.map(String::from);

        RequestPermissionRequest::new(
            "sess1",
            ToolCallUpdate::new("tc1", fields),
            vec![
                PermissionOption::new("opt_allow", "Allow", PermissionOptionKind::AllowOnce),
                PermissionOption::new("opt_reject", "Reject", PermissionOptionKind::RejectOnce),
            ],
        )
    };

    use super::model::{classify_request, RequestClass};

    assert!(model::is_native_edit_request(&make_req(Some(ToolKind::Edit), None)));
    assert!(model::is_native_edit_request(&make_req(None, Some("Edit"))));
    assert!(model::is_native_edit_request(&make_req(None, Some("Write"))));
    assert!(model::is_native_edit_request(&make_req(None, Some("MultiEdit"))));
    assert!(model::is_native_edit_request(&make_req(None, Some("fs/write_text_file"))));
    assert!(!model::is_native_edit_request(&make_req(Some(ToolKind::Read), Some("Read"))));
    assert!(!model::is_native_edit_request(&make_req(None, Some("hadron_forge_edit"))));

    // claude-agent-acp gives an MCP tool no special case: `toolInfoFromToolUse`'s
    // default arm sets `title` to the raw tool name and `kind` to `other`
    // (`dist/tools.js`), so the wire name is the only signal a forge call carries.
    assert_eq!(
        classify_request(&make_req(None, Some("mcp__hadron-forge-mcp__hadron_forge_edit"))),
        RequestClass::Forge,
    );
    assert_eq!(
        classify_request(&make_req(None, Some("hadron_forge_read_blocks"))),
        RequestClass::Forge,
    );
    assert_eq!(classify_request(&make_req(Some(ToolKind::Edit), None)), RequestClass::NativeEdit);
    assert_eq!(classify_request(&make_req(None, Some("git status"))), RequestClass::Other);

    // `Bash`'s title IS the command line (`tools.js` again), so a substring
    // search would let a shell command name itself into the forge class and
    // through the Write rung.
    assert_eq!(
        classify_request(&make_req(None, Some("echo hadron_forge_edit >/tmp/x"))),
        RequestClass::Other,
        "a command that merely mentions forge is not a forge call",
    );
}

#[test]
fn a_seat_with_no_external_roots_spawns_forge_exactly_as_before() {
    let args = super::session::forge_mcp_args(std::path::Path::new("/wt"), &[]);
    assert_eq!(args, vec!["/wt".to_string()]);
}

#[test]
fn a_granted_root_reaches_forge_as_a_flag_carrying_its_access() {
    let roots = vec![
        hadron_lattice::ExternalRootSpec { path: "/a/read".into(), writable: false },
        hadron_lattice::ExternalRootSpec { path: "/a/write".into(), writable: true },
    ];
    let args = super::session::forge_mcp_args(std::path::Path::new("/wt"), &roots);
    assert_eq!(
        args,
        vec![
            "/wt".to_string(),
            "--external-root".to_string(),
            "/a/read".to_string(),
            "--external-root-rw".to_string(),
            "/a/write".to_string(),
        ]
    );
}

/// **The bubble used to flicker.** The live file is a single overwritten slot, so a
/// tool call landing after a message chunk erased `full` and the chamber's chat draft
/// vanished until the next chunk arrived — which appeared as "the preview did
/// not land". The draft belongs to the TURN, so every activity carries it, and it is
/// dropped at both edges of the turn so a stale reply never reappears next turn.
#[test]
fn a_tool_call_after_a_message_chunk_keeps_the_draft_alive() {
    let dir = quota_tmp_dir();
    let quark = QuarkId::new("acp-claude");
    let feed = super::session::LiveFeed {
        dir: dir.clone(),
        quark: quark.clone(),
        last: std::sync::Arc::new(std::sync::Mutex::new(None)),
        active: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
        draft: std::sync::Arc::new(std::sync::Mutex::new(None)),
    };
    let read = || hadron_lattice::live::read(&dir, &quark, Utc::now()).expect("published");

    feed.set_active(true);
    feed.publish_draft("Half a sentence");
    assert_eq!(read().full.as_deref(), Some("Half a sentence"));

    // `Doing::Working` is forced past the throttle, so this is the exact overwrite
    // that used to drop the draft.
    feed.publish(Doing::Working, "Editing engine.rs");
    let after = read();
    assert_eq!(after.detail, "Editing engine.rs", "the Live card still shows the tool");
    assert_eq!(after.full.as_deref(), Some("Half a sentence"), "the bubble survives it");

    // A fresh turn starts blank, whichever edge cleared it.
    feed.set_active(false);
    feed.set_active(true);
    feed.publish(Doing::Working, "Reading mod.rs");
    assert_eq!(read().full, None, "last turn's reply must not reappear");
    let _ = std::fs::remove_dir_all(&dir);
}

/// A quark that never speaks still publishes tool activity with no draft — the
/// negative control for the test above, and the "tool use stays in the Live card"
/// half of the split (`Activity::new` sets no `full`).
#[test]
fn an_activity_with_no_reply_yet_carries_no_draft() {
    let dir = quota_tmp_dir();
    let quark = QuarkId::new("acp-claude");
    let feed = super::session::LiveFeed {
        dir: dir.clone(),
        quark: quark.clone(),
        last: std::sync::Arc::new(std::sync::Mutex::new(None)),
        active: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true)),
        draft: std::sync::Arc::new(std::sync::Mutex::new(None)),
    };
    feed.publish(Doing::Working, "Editing engine.rs");
    let act = hadron_lattice::live::read(&dir, &quark, Utc::now()).expect("published");
    assert_eq!(act.full, None);
    let _ = std::fs::remove_dir_all(&dir);
}

/// Regression test for the 2026-08-02 `acp-claude` incident: two concurrent
/// turns (Chat and Work lanes) each reported real output tokens (1873, 1924)
/// but wrote NO `Message` event — `outcome.message` was `None`. Root cause:
/// `message_for_stop` used to map `StopReason::Cancelled` to `None`
/// unconditionally, discarding whatever text the agent had already streamed
/// before the cancel landed (`append_message_chunk` accumulates every chunk
/// regardless of how the turn ends, so a cancelled turn's `text` is not
/// necessarily empty). Fixed: a cancel now preserves non-empty partial text.
#[test]
fn a_cancelled_turn_with_partial_text_should_preserve_it_not_discard_it() {
    let partial = "Here is my analysis so far: the index is at 29KB against a 32KB budget...";
    let message = super::session::message_for_stop(partial, &StopReason::Cancelled);
    assert_eq!(
        message.as_deref(),
        Some(partial),
        "a graceful cancel must not throw away text the agent already streamed"
    );
}

/// The companion positive control: a cancel with NOTHING streamed yet has
/// nothing to preserve, so `None` is correct there — this test already
/// passes and must keep passing after the fix above lands.
#[test]
fn a_cancelled_turn_with_no_partial_text_has_no_message() {
    let message = super::session::message_for_stop("", &StopReason::Cancelled);
    assert_eq!(message, None);
}

#[test]
fn test_protocol_version_variants() {
    let v1 = ProtocolVersion::V1;
    let serialized = serde_json::to_string(&v1).unwrap();
    assert!(!serialized.is_empty());
}

#[test]
fn target_uses_agy_bridge_distinguishes_sdk_bridge_from_native_agy_acp() {
    let bridge_preset = AcpTarget::for_vendor("agy").unwrap();
    assert!(crate::adapter::bridge::target_uses_agy_bridge(&bridge_preset));

    let native_preset = AcpTarget::for_vendor("antigravity").unwrap();
    assert!(!crate::adapter::bridge::target_uses_agy_bridge(&native_preset));
}

#[tokio::test]
async fn test_batched_tool_call_evaluation_runs_concurrently() {
    let calls: Vec<std::pin::Pin<Box<dyn std::future::Future<Output = i32> + Send>>> = vec![
        Box::pin(async { tokio::time::sleep(std::time::Duration::from_millis(50)).await; 1 }),
        Box::pin(async { tokio::time::sleep(std::time::Duration::from_millis(50)).await; 2 }),
    ];
    let start = std::time::Instant::now();
    let res = dispatch_batched_tool_calls(calls).await;
    let elapsed = start.elapsed();
    assert_eq!(res, vec![1, 2]);
    assert!(elapsed.as_millis() < 90, "Batched tool execution must run in parallel");
}

#[test]
fn windows_host_bridge_path_on_wsl_unc_workspace_is_never_wrapped_in_wsl_exe() {
    let target = AcpTarget {
        program: r"C:\Users\Komputer\.hadron\bridges\agy\venv\Scripts\python.exe".to_string(),
        args: vec![r"C:\Users\Komputer\.hadron\bridges\agy\agy_acp.py".to_string()],
        env: Vec::new(),
    };
    let resolved = target.resolved().expect("windows host path resolves");
    let wsl_work_dir = std::path::Path::new(r"\\wsl.localhost\Ubuntu-24.04\home\Jake\dev\hadron\.hadron\trees\acp-agy");
    let desc_json = super::session::acp_stdio_descriptor_sandboxed(
        &resolved,
        &[("GEMINI_API_KEY".to_string(), "secret".to_string())],
        wsl_work_dir,
        hadron_gatekeeper::SandboxMode::Off,
    );
    let parsed: serde_json::Value = serde_json::from_str(&desc_json).unwrap();
    assert_ne!(
        parsed["command"].as_str(),
        Some("wsl.exe"),
        "Windows host python.exe must never be wrapped inside wsl.exe --exec"
    );
    assert!(
        parsed["command"]
            .as_str()
            .is_some_and(|c| c.starts_with(r"C:\Users\Komputer\.hadron\bridges\agy")),
        "command must remain anchored to the Windows host bridge path, got: {:?}",
        parsed["command"]
    );

    assert_eq!(
        super::session::rewrite_windows_bridge_path_to_linux(
            "/home/Jake",
            r"C:\Users\Komputer\.hadron\bridges\agy\venv\Scripts\python.exe"
        ),
        Some("/home/Jake/.hadron/bridges/agy/venv/bin/python".to_string())
    );
    assert_eq!(
        super::session::rewrite_windows_bridge_path_to_linux(
            "/home/Jake",
            r"C:\Users\Komputer\.hadron\bridges\agy\agy_acp.py"
        ),
        Some("/home/Jake/.hadron/bridges/agy/agy_acp.py".to_string())
    );
}

#[test]
fn prepare_acp_turn_prompt_strips_static_prefix_on_resumed_session_and_prunes_oversized_field() {
    use hadron_lattice::{Actor, Event, Kind};

    let id = QuarkId::new("acp-agy");
    let mut turn = Projection {
        isolated: true,
        task: "Do work".to_string(),
        invariants: "STATIC-INVARIANTS-CANARY".to_string(),
        available_invariants: vec![],
        nucleus_digest: "STATIC-DIGEST-CANARY".to_string(),
        live_activities: vec![],
        roster: vec![],
        field_window: vec![Event::new(
            Actor::Human,
            None,
            Kind::Message {
                body: "First user turn".to_string(),
            },
        )],
        field_truncated: false,
        nucleus_index: "STATIC-INDEX-CANARY".to_string(),
        nucleus_index_path: std::path::PathBuf::new(),
        nucleus_index_truncated: false,
        nucleus_index_budget_bytes: hadron_lattice::DEFAULT_NUCLEUS_INDEX_BUDGET_BYTES,
        nucleus_notes_dir: std::path::PathBuf::new(),
        git_diff: String::new(),
        cwd: std::path::PathBuf::from("/tmp/hadron-test"),
        mode: Mode::Bypass,
        active_skill: None,
        named_specifically: true,
        from_human_directly: false,
        has_forge_tools: true,
        gate_baseline_summary: None,
        last_turn_outcome: None,
        rotation_handoff: None,
        quark_notebook: None,
            quark_pride: None,
        peer_touched_files: vec![],
        project_gate_rules: vec![],
    };

    let (_, initial_prompt) = super::session::prepare_acp_turn_prompt(turn.clone(), &id, false);
    assert!(
        initial_prompt.contains("STATIC-INVARIANTS-CANARY"),
        "initial turn on fresh ACP session must include static prefix"
    );

    let (resumed_turn, resumed_prompt) =
        super::session::prepare_acp_turn_prompt(turn.clone(), &id, true);
    assert!(resumed_turn.invariants.is_empty());
    assert!(!resumed_prompt.contains("STATIC-INVARIANTS-CANARY"));
    assert!(!resumed_prompt.contains("STATIC-DIGEST-CANARY"));
    assert!(!resumed_prompt.contains("STATIC-INDEX-CANARY"));
    assert!(resumed_prompt.contains("Do work"));

    // Verify oversized field window is compacted by SlidingContextPruner. 300 x 1.2 KB
    // is over the 256 KiB pipe budget ACP prompts are fitted to.
    turn.field_window = (0..300)
        .map(|i| {
            Event::new(
                Actor::Human,
                None,
                Kind::Message {
                    body: format!("turn-{i}: {}", "x".repeat(1200)),
                },
            )
        })
        .collect();
    let (_, compacted_prompt) = super::session::prepare_acp_turn_prompt(turn, &id, true);
    assert!(
        compacted_prompt.len() <= crate::adapter::cli::SAFE_PIPE_PROMPT_BYTES,
        "prepared ACP prompt must stay within SAFE_PIPE_PROMPT_BYTES budget"
    );
    assert!(
        compacted_prompt.contains("Sliding Context Pruner: compacted"),
        "oversized ACP field window must be compacted by SlidingContextPruner"
    );
}

#[test]
fn resolve_model_or_split_effort_handles_agy_acp_base_and_suffixed_models() {
    use super::model::{resolve_model_or_split_effort, AcpModel};

    let selector = ModelSelector {
        config_id: "model".into(),
        current: "gemini-4-carbon".into(),
        available: vec![
            AcpModel { value: "gemini-4-carbon".into(), label: "Gemini 4 Carbon".into() },
            AcpModel { value: "gemini-4-hydrogen".into(), label: "Gemini 4 Hydrogen".into() },
            AcpModel {
                value: "gemini-pro-orchestrator-argon".into(),
                label: "Orchestrator (Argon)".into(),
            },
            AcpModel { value: "gpt-oss-120b-medium".into(), label: "GPT-OSS 120B (Medium)".into() },
        ],
    };

    assert_eq!(
        resolve_model_or_split_effort(&selector, "gemini-4-hydrogen"),
        (Some("gemini-4-hydrogen".into()), None)
    );
    assert_eq!(
        resolve_model_or_split_effort(&selector, "gemini-4-hydrogen-xhigh"),
        (Some("gemini-4-hydrogen".into()), Some("xhigh".into()))
    );
    assert_eq!(
        resolve_model_or_split_effort(&selector, "gemini-4-carbon-high"),
        (None, Some("high".into())),
        "already-current base model extracts effort without redundant model switch"
    );
    assert_eq!(
        resolve_model_or_split_effort(&selector, "gpt-oss-120b-medium"),
        (Some("gpt-oss-120b-medium".into()), None),
        "exact offered model with baked suffix resolves directly"
    );
    assert_eq!(
        resolve_model_or_split_effort(&selector, "gemini-pro-orchestrator-argon"),
        (Some("gemini-pro-orchestrator-argon".into()), None)
    );
}

#[test]
fn resolve_session_cwd_and_forge_translates_wsl_unc_for_in_distro_acp_agents() {
    use super::session::{descriptor_runs_via_wsl, resolve_session_cwd_and_forge_with_wsl_bin};
    use std::path::Path;

    let wsl_desc = r#"{"type":"stdio","name":"wsl.exe","command":"wsl.exe","args":["-d","Ubuntu"],"env":[]}"#;
    assert!(descriptor_runs_via_wsl(wsl_desc));

    let unc_cwd = Path::new(r"\\wsl.localhost\Ubuntu\home\jake\repo\.hadron\trees\acp-agy");
    let win_forge = Path::new(r"C:\Users\Komputer\AppData\Local\Programs\Hadron\hadron-forge-mcp.exe");

    // Fallback when no Linux `hadron-forge-mcp` is installed in WSL: invoke host `.exe` via `/mnt/c/...` with UNC args.
    let (session_cwd, forge_exe, forge_args) =
        resolve_session_cwd_and_forge_with_wsl_bin(unc_cwd, &[], win_forge, true, None);
    assert_eq!(session_cwd, std::path::PathBuf::from("/home/jake/repo/.hadron/trees/acp-agy"));
    assert_eq!(
        forge_exe,
        std::path::PathBuf::from("/mnt/c/Users/Komputer/AppData/Local/Programs/Hadron/hadron-forge-mcp.exe")
    );
    assert_eq!(forge_args, vec![unc_cwd.to_string_lossy().to_string()]);

    // Preferred path when Linux `hadron-forge-mcp` exists inside WSL: invoke Linux binary with Linux args.
    let (session_cwd_linux, forge_exe_linux, forge_args_linux) =
        resolve_session_cwd_and_forge_with_wsl_bin(
            unc_cwd,
            &[],
            win_forge,
            true,
            Some("/home/jake/.cargo/bin/hadron-forge-mcp".into()),
        );
    assert_eq!(session_cwd_linux, std::path::PathBuf::from("/home/jake/repo/.hadron/trees/acp-agy"));
    assert_eq!(forge_exe_linux, std::path::PathBuf::from("/home/jake/.cargo/bin/hadron-forge-mcp"));
    assert_eq!(forge_args_linux, vec!["/home/jake/repo/.hadron/trees/acp-agy".to_string()]);
}

#[test]
#[ignore = "spawns live `agy acp` binary on host"]
fn live_agy_acp_probe_selectors_for_seat_returns_xhigh_for_hydrogen() {
    let target = AcpTarget::for_vendor("antigravity").expect("antigravity preset exists");
    let selectors = super::model::probe_selectors_for_seat(
        &target,
        Some(std::path::Path::new(".")),
        Some("gemini-4-hydrogen"),
    )
    .expect("live `agy acp` probe should succeed");
    let model = selectors.model.expect("agy acp exposes model selector");
    assert_eq!(model.current, "gemini-4-hydrogen");
    let effort = selectors.effort.expect("agy acp exposes thought_level selector");
    assert!(
        effort.available.iter().any(|m| m.value == "xhigh"),
        "thought_level after switching to gemini-4-hydrogen must offer xhigh: {:?}",
        effort.available
    );
}

#[test]
fn apply_bridge_venv_to_target_captures_venv_only_when_program_is_not_absolute() {
    let venv_py = std::env::temp_dir().join("bridge-venv").join("python");

    let relative = AcpTarget {
        program: "python3".into(),
        args: vec!["/hadron/bridges/agy/agy_acp.py".into()],
        env: vec![],
    };
    let rewritten = super::session::apply_bridge_venv_to_target(&relative, &venv_py);
    assert_eq!(rewritten.program, venv_py.to_string_lossy());
    assert_eq!(rewritten.args, relative.args);

    let abs_prog = std::env::temp_dir().join("custom").join("python");
    let absolute = AcpTarget {
        program: abs_prog.to_string_lossy().into_owned(),
        args: vec!["/hadron/bridges/agy/agy_acp.py".into()],
        env: vec![],
    };
    let kept = super::session::apply_bridge_venv_to_target(&absolute, &venv_py);
    assert_eq!(kept.program, absolute.program);
}

#[test]
fn failed_set_session_config_option_for_effort_and_mode_warns_without_setting_log() {
    use agent_client_protocol::schema::v1::SetSessionConfigOptionResponse;

    let err = agent_client_protocol::Error::invalid_params();
    let eff_err = super::session::interpret_config_option_response("effort", "xhigh", Err(err.clone()));
    assert_eq!(eff_err.level, hadron_lattice::term::Level::Warn);
    assert!(eff_err.fresh_options.is_none());
    assert!(eff_err.message.contains("agent refused effort \"xhigh\""));
    assert!(!eff_err.message.contains("effort set"));

    let mode_err = super::session::interpret_config_option_response("mode", "plan", Err(err));
    assert_eq!(mode_err.level, hadron_lattice::term::Level::Warn);
    assert!(mode_err.fresh_options.is_none());
    assert!(mode_err.message.contains("agent refused mode \"plan\""));
    assert!(!mode_err.message.contains("mode set"));

    let eff_ok = super::session::interpret_config_option_response(
        "effort",
        "high",
        Ok(SetSessionConfigOptionResponse::new(vec![])),
    );
    assert_eq!(eff_ok.level, hadron_lattice::term::Level::Info);
    assert_eq!(eff_ok.message, "effort set to \"high\"");
    assert_eq!(eff_ok.fresh_options, Some(vec![]));
}

#[test]
fn resolve_forge_mcp_attached_honestly_reflects_binary_presence() {
    let missing = std::path::Path::new("/nonexistent/path/hadron-forge-mcp");
    let temp = tempfile::NamedTempFile::new().expect("create temp host exe");
    let existing_host_exe = temp.path();

    assert!(
        !super::session::resolve_forge_mcp_attached(missing, true, None),
        "WSL session with neither in-distro nor host binary must report forge_attached = false"
    );
    assert!(
        !super::session::resolve_forge_mcp_attached(existing_host_exe, true, None),
        "WSL session with only a Windows host binary and no in-distro Linux binary must report forge_attached = false"
    );
    assert!(
        super::session::resolve_forge_mcp_attached(
            missing,
            true,
            Some("/home/user/.cargo/bin/hadron-forge-mcp")
        ),
        "WSL session with resolved in-distro binary must report forge_attached = true"
    );
    assert!(
        super::session::resolve_forge_mcp_attached(existing_host_exe, false, None),
        "non-WSL session with existing host binary must report forge_attached = true"
    );
}

#[test]
fn acp_supports_stdio_mcp_gates_on_explicit_false_capability() {
    use agent_client_protocol::schema::v1::AgentCapabilities;

    let default_caps = AgentCapabilities::default();
    assert!(super::session::acp_supports_stdio_mcp(&default_caps));

    let disabled_in_mcp_meta: AgentCapabilities = serde_json::from_value(serde_json::json!({
        "mcpCapabilities": {
            "_meta": { "stdio": false }
        }
    }))
    .expect("deserialize mcpCapabilities._meta.stdio=false");
    assert!(!super::session::acp_supports_stdio_mcp(&disabled_in_mcp_meta));

    let disabled_in_agent_meta: AgentCapabilities = serde_json::from_value(serde_json::json!({
        "_meta": { "mcpCapabilities": { "stdio": false } }
    }))
    .expect("deserialize agentCapabilities._meta.mcpCapabilities.stdio=false");
    assert!(!super::session::acp_supports_stdio_mcp(&disabled_in_agent_meta));

    let enabled_in_mcp_meta: AgentCapabilities = serde_json::from_value(serde_json::json!({
        "mcpCapabilities": {
            "_meta": { "stdio": true }
        }
    }))
    .expect("deserialize mcpCapabilities._meta.stdio=true");
    assert!(super::session::acp_supports_stdio_mcp(&enabled_in_mcp_meta));
}

#[test]
fn acp_quark_has_forge_tools_reads_live_session_flag() {
    let mut q = AcpQuark::new(
        QuarkId::new("acp-test"),
        Flavor::Worker,
        "model",
        None,
        None,
        AcpTarget::claude_adapter(),
    );
    let (turns_tx, _turns_rx) =
        tokio::sync::mpsc::channel(super::session::ACP_TURNS_CHANNEL_CAPACITY);
    let (cancels_tx, _cancels_rx) =
        tokio::sync::mpsc::channel(super::session::ACP_CANCELS_CHANNEL_CAPACITY);
    q.session = Some(AcpSession {
        turns: turns_tx.clone(),
        mode: Arc::new(Mutex::new(Mode::Ask)),
        model: Arc::new(Mutex::new(None)),
        cancels: cancels_tx.clone(),
        in_turn: Arc::new(std::sync::atomic::AtomicBool::new(false)),
        live: None,
        running_via_wsl: false,
        forge_attached: false,
    });
    assert!(!q.has_forge_tools());
    q.session.as_mut().unwrap().forge_attached = true;
    assert!(q.has_forge_tools());
}

#[test]
fn live_feed_publish_error_and_error_detail_labels_stamp_typed_is_error() {
    let dir = quota_tmp_dir();
    let quark = QuarkId::new("acp-error-parity");
    let feed = super::session::LiveFeed {
        dir: dir.clone(),
        quark: quark.clone(),
        last: std::sync::Arc::new(std::sync::Mutex::new(None)),
        active: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true)),
        draft: std::sync::Arc::new(std::sync::Mutex::new(None)),
    };
    let read = || hadron_lattice::live::read(&dir, &quark, Utc::now()).expect("published");

    // Healthy tool activity carries is_error = false.
    feed.publish(Doing::Working, "Reading eval.rs");
    let healthy = read();
    assert!(!healthy.is_error);
    assert!(!healthy.is_error_state());

    // Explicit publish_error immediately bypasses throttle (even right after Doing::Working)
    // and stamps typed is_error = true so until_silent_with_error_grace clamps grace window.
    feed.publish_error("LoopWatchdog auto-diagnostic: repeated tool calls");
    let err_act = read();
    assert!(err_act.is_error);
    assert!(err_act.is_error_state());
    assert!(err_act.detail.contains("LoopWatchdog"));

    // Legacy error detail labels published via LiveFeed::publish also stamp typed is_error = true.
    feed.publish(Doing::Working, "Searching files");
    assert!(!read().is_error);
    feed.publish(Doing::Thinking, "error message");
    let label_err = read();
    assert!(label_err.is_error);
    assert!(label_err.is_error_state());
    assert_eq!(label_err.detail, "error message");

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn acp_quark_resolved_turn_model_prefers_running_model_and_feeds_cost_usd() {
    let mut q = AcpQuark::new(
        QuarkId::new("acp-model"),
        Flavor::Worker,
        "claude-sonnet-4-5",
        None,
        None,
        AcpTarget::claude_adapter(),
    );
    let (turns_tx, _turns_rx) =
        tokio::sync::mpsc::channel(super::session::ACP_TURNS_CHANNEL_CAPACITY);
    let (cancels_tx, _cancels_rx) =
        tokio::sync::mpsc::channel(super::session::ACP_CANCELS_CHANNEL_CAPACITY);
    q.session = Some(AcpSession {
        turns: turns_tx,
        mode: Arc::new(Mutex::new(Mode::Ask)),
        model: Arc::new(Mutex::new(Some("claude-opus-4-6".to_string()))),
        cancels: cancels_tx,
        in_turn: Arc::new(std::sync::atomic::AtomicBool::new(false)),
        live: None,
        running_via_wsl: false,
        forge_attached: false,
    });

    let spend = hadron_lattice::TokenSpend {
        input: Some(1_000_000),
        output: Some(0),
        cache_read: Some(0),
        cache_write: Some(0),
    };

    // Session-reported running_model wins over configured seat model and drives cost_usd().
    let reported = q.resolved_turn_model();
    assert_eq!(reported.as_deref(), Some("claude-opus-4-6"));
    let opus_cost = hadron_lattice::Usage {
        spend: spend.clone(),
        model: reported,
        ..Default::default()
    }
    .cost_usd()
    .expect("opus model must be priceable");
    assert!((opus_cost - 15.0).abs() < 1e-6, "expected opus input cost $15.00, got {opus_cost}");

    // None or blank session model falls back to configured seat model.
    *q.session.as_ref().unwrap().model.lock().unwrap() = None;
    let fallback = q.resolved_turn_model();
    assert_eq!(fallback.as_deref(), Some("claude-sonnet-4-5"));
    let sonnet_cost = hadron_lattice::Usage {
        spend: spend.clone(),
        model: fallback,
        ..Default::default()
    }
    .cost_usd()
    .expect("fallback sonnet model must be priceable");
    assert!((sonnet_cost - 3.0).abs() < 1e-6, "expected sonnet input cost $3.00, got {sonnet_cost}");

    *q.session.as_ref().unwrap().model.lock().unwrap() = Some("   ".to_string());
    assert_eq!(q.running_model(), None);
    assert_eq!(q.resolved_turn_model().as_deref(), Some("claude-sonnet-4-5"));

    // Surrounding whitespace on live session model is trimmed consistently.
    *q.session.as_ref().unwrap().model.lock().unwrap() =
        Some("  claude-opus-4-6 \n".to_string());
    assert_eq!(q.running_model().as_deref(), Some("claude-opus-4-6"));
    assert_eq!(q.resolved_turn_model().as_deref(), Some("claude-opus-4-6"));

    // Blank configured model and absent session model yield None (never invent a model).
    q.model = "   ".to_string();
    *q.session.as_ref().unwrap().model.lock().unwrap() = None;
    assert_eq!(q.resolved_turn_model(), None);
    assert_eq!(
        hadron_lattice::Usage {
            spend,
            model: q.resolved_turn_model(),
            ..Default::default()
        }
        .cost_usd(),
        None
    );
}





