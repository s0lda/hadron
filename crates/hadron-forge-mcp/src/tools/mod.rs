//! The MCP surface hadron-forge exposes to a seated agent.
//!
//! One module per **family** of tools, each contributing its own
//! [`ToolRouter`] which [`ForgeMcpServer::tool_router`] adds together. The split
//! is not cosmetic: it is what lets separate families be written, reviewed and
//! landed independently without three branches all editing one file.

pub mod artifacts;
pub mod browser;
pub mod cargo_tree;
pub mod diagnostics;
pub mod edit;
pub mod exec;
pub mod git;
pub mod inspect;
pub mod nucleus;
pub mod process;
pub mod semantic;
pub mod symbols;
pub mod screenshot;
pub mod pty;
pub mod mock;
pub mod sqlite;
pub mod gate;
pub mod peers;
pub mod nucleus_lint;
pub mod spec;
pub mod e2e;
pub mod preview;
pub mod scaffold;
pub mod security_audit;
pub mod watchdog;
pub mod blast_radius;
pub mod git_bisect;
pub mod wiretap;
pub mod ast_rewrite;
pub mod secret_vault;
pub mod flamegraph;
pub mod fuzz_harness;
pub mod nucleus_graph;
pub mod binary_bloat;
pub mod release_sync;
pub mod time_travel;
pub mod mutation;
pub mod benchmark_guard;
pub mod topology;
pub mod task_scheduler;
pub mod preon_evolution;
pub mod prompt_distiller;
pub mod mesh;
pub mod pty_pairing;
pub mod breakpoints;
pub mod research;
pub mod trace_slicer;
pub mod tree_checkpoint;
pub mod vcr;
pub mod profile_runner;
pub mod pruning;
pub mod scratch;
pub mod clipboard;

use hadron_forge::file::Root;
use hadron_forge::mock::MockServerManager;
use hadron_forge::process::ProcessManager;
use hadron_forge::pty::PtyManager;
use hadron_forge::vcr::VcrProxyManager;
use rmcp::handler::server::router::tool::ToolRouter;
use rmcp::schemars::JsonSchema;
use rmcp::{tool_handler, ServerHandler};
use serde::Serialize;

#[tool_handler(router = self.tool_router)]
impl ServerHandler for ForgeMcpServer {}

/// Maximum number of `hadron_forge_exec` runs retained in memory per server instance.
pub const MAX_RECORDED_EXEC_EVIDENCE: usize = 64;

/// Recorded execution evidence entry for a `hadron_forge_exec` call.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, JsonSchema)]
pub struct RecordedExecEvidence {
    pub id: String,
    pub program: String,
    pub args: Vec<String>,
    pub exit_code: Option<i32>,
    pub timed_out: bool,
    pub tail_summary: String,
}

#[derive(Clone)]
pub struct ForgeMcpServer {
    tool_router: ToolRouter<Self>,
    pub root: Root,
    pub nucleus_root: Root,
    pub process_manager: ProcessManager,
    pub pty_manager: PtyManager,
    pub mock_manager: MockServerManager,
    pub vcr_manager: VcrProxyManager,
    /// The resident language server, probed once on first use; `None` inside means no
    /// server could be started and Tier-1 AST lookups answer instead.
    pub lsp_daemon: std::sync::Arc<tokio::sync::OnceCell<Option<hadron_forge::lsp_daemon::LspDaemon>>>,
    /// Bounded in-memory execution evidence log recorded by `hadron_forge_exec`.
    pub exec_evidence: std::sync::Arc<std::sync::Mutex<Vec<RecordedExecEvidence>>>,
    /// Monotonic sequence generator for `[ev-N]` evidence identifiers.
    pub exec_evidence_seq: std::sync::Arc<std::sync::atomic::AtomicU64>,
}

impl ForgeMcpServer {
    pub fn new(root_path: impl Into<std::path::PathBuf>) -> Self {
        let root_pb = root_path.into();
        // The nucleus follows the PROJECT, not this binary. A non-git project keeps the
        // plain fallback — that is the correct root there, not a degraded one.
        let nucleus = hadron_forge::nucleus::derive_nucleus_root(&root_pb)
            .unwrap_or_else(|_| Root::new(root_pb.join(".hadron").join("nucleus")));
        Self::with_nucleus(root_pb, nucleus.path())
    }

    pub fn with_nucleus(
        root_path: impl Into<std::path::PathBuf>,
        nucleus_root: impl Into<std::path::PathBuf>,
    ) -> Self {
        Self::with_filter(root_path, nucleus_root, pruning::ToolFilter::default_profile())
    }

    pub fn with_skill(
        root_path: impl Into<std::path::PathBuf>,
        nucleus_root: impl Into<std::path::PathBuf>,
        skill: &str,
    ) -> Self {
        Self::with_filter(root_path, nucleus_root, pruning::ToolFilter::from_skill(skill))
    }

    pub fn with_filter(
        root_path: impl Into<std::path::PathBuf>,
        nucleus_root: impl Into<std::path::PathBuf>,
        filter: pruning::ToolFilter,
    ) -> Self {
        let root = Root::new(root_path);
        let nucleus_root = Root::new(nucleus_root);
        let process_manager = ProcessManager::new(root.clone());
        let pty_manager = PtyManager::new(root.clone());
        let mock_manager = MockServerManager::new();
        let vcr_manager = VcrProxyManager::new();
        let lsp_daemon = std::sync::Arc::new(tokio::sync::OnceCell::new());
        let exec_evidence = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let exec_evidence_seq = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(1));

        let mut tool_router = Self::edit_router()
            + Self::exec_router()
            + Self::inspect_router()
            + Self::git_router()
            + Self::scratch_router()
            + Self::clipboard_router();

        if filter.categories.contains(&pruning::ToolCategory::Core) {
            tool_router = tool_router
                + Self::process_router()
                + Self::pty_router()
                + Self::ast_rewrite_router()
                + Self::tree_checkpoint_router();
        }
        if filter.categories.contains(&pruning::ToolCategory::Nucleus) {
            tool_router = tool_router
                + Self::artifacts_router()
                + Self::nucleus_router()
                + Self::nucleus_lint_router()
                + Self::nucleus_graph_router()
                + Self::research_router()
                + Self::sqlite_router();
        }
        if filter.categories.contains(&pruning::ToolCategory::Diagnostics) {
            tool_router = tool_router
                + Self::diagnostics_router()
                + Self::cargo_tree_router()
                + Self::semantic_router()
                + Self::symbols_router()
                + Self::trace_slicer_router()
                + Self::blast_radius_router()
                + Self::security_audit_router()
                + Self::secret_vault_router();
        }
        if filter.categories.contains(&pruning::ToolCategory::Debugger) {
            tool_router = tool_router
                + Self::vcr_router()
                + Self::mock_router()
                + Self::git_bisect_router();
        }
        if filter.categories.contains(&pruning::ToolCategory::Profiling) {
            tool_router = tool_router
                + Self::flamegraph_router()
                + Self::profile_runner_router()
                + Self::binary_bloat_router()
                + Self::benchmark_guard_router();
        }
        if filter.categories.contains(&pruning::ToolCategory::Swarm) {
            tool_router = tool_router
                + Self::peers_router()
                + Self::topology_router()
                + Self::gate_router()
                + Self::task_scheduler_router()
                + Self::spec_router()
                + Self::scaffold_router()
                + Self::watchdog_router()
                + Self::release_sync_router();
        }
        if filter.categories.contains(&pruning::ToolCategory::Web) {
            tool_router = tool_router
                + Self::browser_router()
                + Self::screenshot_router()
                + Self::preview_router()
                + Self::e2e_router();
        }
        if filter.categories.contains(&pruning::ToolCategory::Experimental) {
            tool_router = tool_router
                + Self::pty_pairing_router()
                + Self::breakpoints_router()
                + Self::mesh_router()
                + Self::time_travel_router()
                + Self::mutation_router()
                + Self::preon_evolution_router()
                + Self::prompt_distiller_router()
                + Self::fuzz_harness_router()
                + Self::wiretap_router();
        }

        Self {
            tool_router,
            root,
            nucleus_root,
            process_manager,
            pty_manager,
            mock_manager,
            vcr_manager,
            lsp_daemon,
            exec_evidence,
            exec_evidence_seq,
        }
    }

    /// Shared `.hadron` state directory for this workspace (derived from `nucleus_root`,
    /// so worktree-scoped MCP servers write to the repo's shared `.hadron/` rather than
    /// creating a nested `<worktree>/.hadron/`).
    pub fn hadron_dir(&self) -> std::path::PathBuf {
        self.nucleus_root
            .path()
            .parent()
            .map(std::path::Path::to_path_buf)
            .unwrap_or_else(|| self.root.path().join(".hadron"))
    }

    /// Record a completed `hadron_forge_exec` invocation into the SSOT
    /// `hadron-lattice::evidence` disk ledger (`<hadron_dir>/evidence/exec.json`) and
    /// mirror it in memory, returning its `[ev-N]` identifier.
    pub fn record_exec_evidence(
        &self,
        program: &str,
        args: &[String],
        exit_code: Option<i32>,
        timed_out: bool,
        tail_summary: String,
    ) -> String {
        let id = match hadron_lattice::evidence::append_evidence(
            &self.hadron_dir(),
            "exec",
            None,
            program,
            args,
            exit_code,
            timed_out,
            &tail_summary,
        ) {
            Ok(entry) => entry.id,
            Err(_) => {
                let seq = self
                    .exec_evidence_seq
                    .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                format!("ev-{seq}")
            }
        };
        let entry = RecordedExecEvidence {
            id: id.clone(),
            program: program.to_string(),
            args: args.to_vec(),
            exit_code,
            timed_out,
            tail_summary,
        };
        if let Ok(mut guard) = self.exec_evidence.lock() {
            guard.push(entry);
            if guard.len() > MAX_RECORDED_EXEC_EVIDENCE {
                let excess = guard.len() - MAX_RECORDED_EXEC_EVIDENCE;
                guard.drain(..excess);
            }
        }
        id
    }

    /// The resident language server for this workspace, started on first call via
    /// [`LspDaemon::discover_and_spawn`](hadron_forge::lsp_daemon::LspDaemon::discover_and_spawn).
    /// `None` (also cached) when no installed server matches the project.
    pub async fn get_or_init_lsp_daemon(&self) -> Option<hadron_forge::lsp_daemon::LspDaemon> {
        self.lsp_daemon
            .get_or_init(|| hadron_forge::lsp_daemon::LspDaemon::discover_and_spawn(&self.root))
            .await
            .clone()
    }

    /// Grant external roots to the **project** root only.
    ///
    /// `nucleus_root` is deliberately left alone: the nucleus jail answers a different
    /// question ("which knowledge directory") and widening it would be a second, silent
    /// escape hatch nobody asked for.
    pub fn allowing_external(
        mut self,
        roots: impl IntoIterator<Item = hadron_forge::file::ExternalRoot>,
    ) -> Self {
        for root in roots {
            self.root = self.root.allowing(root);
        }
        self.process_manager = ProcessManager::new(self.root.clone());
        self.pty_manager = PtyManager::new(self.root.clone());
        self.mock_manager = MockServerManager::new();
        self.vcr_manager = VcrProxyManager::new();
        self
    }
}

/// What every forge tool answers with: a flag, the payload, and — when it
/// refused — the reason, in the agent's own words rather than a status code.
#[derive(Debug, Serialize, JsonSchema)]
pub struct ToolResponse {
    pub ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub blocks: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

impl ToolResponse {
    pub fn success(blocks: Option<String>) -> Self {
        Self {
            ok: true,
            blocks,
            reason: None,
        }
    }
    pub fn error(reason: impl Into<String>) -> Self {
        Self {
            ok: false,
            blocks: None,
            reason: Some(reason.into()),
        }
    }
}
