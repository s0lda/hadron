use std::collections::HashSet;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ToolCategory {
    Core,
    Diagnostics,
    Debugger,
    Swarm,
    Nucleus,
    Profiling,
    Web,
    Experimental,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolFilter {
    pub categories: HashSet<ToolCategory>,
}

impl ToolFilter {
    /// Standard tool surface covering all 7 production categories while omitting
    /// stateless/experimental stub routers.
    pub fn default_profile() -> Self {
        let mut categories = HashSet::new();
        categories.insert(ToolCategory::Core);
        categories.insert(ToolCategory::Diagnostics);
        categories.insert(ToolCategory::Debugger);
        categories.insert(ToolCategory::Swarm);
        categories.insert(ToolCategory::Nucleus);
        categories.insert(ToolCategory::Profiling);
        categories.insert(ToolCategory::Web);
        Self { categories }
    }

    /// Full tool surface including [`ToolCategory::Experimental`] for explicit opt-in.
    pub fn all() -> Self {
        let mut filter = Self::default_profile();
        filter.categories.insert(ToolCategory::Experimental);
        filter
    }

    pub fn from_skill(skill: &str) -> Self {
        let mut categories = HashSet::new();
        categories.insert(ToolCategory::Core);
        match skill {
            "writing-plans" | "brainstorming" | "writing-skills" => {
                categories.insert(ToolCategory::Nucleus);
                categories.insert(ToolCategory::Diagnostics);
            }
            "systematic-debugging" | "test-driven-development" => {
                categories.insert(ToolCategory::Debugger);
                categories.insert(ToolCategory::Diagnostics);
            }
            "performance-audit" => {
                categories.insert(ToolCategory::Profiling);
                categories.insert(ToolCategory::Diagnostics);
            }
            "dispatching-parallel-agents" | "executing-plans" => {
                categories.insert(ToolCategory::Swarm);
                categories.insert(ToolCategory::Nucleus);
            }
            _ => return Self::default_profile(),
        }
        Self { categories }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tools::ForgeMcpServer;

    const EXPERIMENTAL_TOOLS: &[&str] = &[
        "hadron_forge_pty_pairing",
        "hadron_forge_tool_breakpoints",
        "hadron_forge_swarm_mesh",
        "hadron_forge_time_travel",
        "hadron_forge_mutation_gate",
        "hadron_forge_preon_evolution",
        "hadron_forge_prompt_distiller",
        "hadron_forge_fuzz_harness",
        "hadron_forge_wiretap",
    ];

    const STANDARD_SAMPLE_TOOLS: &[&str] = &[
        // Base unconditional tools
        "hadron_forge_edit",
        "hadron_forge_exec",
        "hadron_forge_read_file",
        "hadron_forge_git_diff",
        "hadron_forge_scratch_write",
        "hadron_forge_clip_put",
        // Core
        "hadron_forge_process_start",
        "hadron_forge_pty_start",
        "hadron_forge_ast_rewrite",
        "hadron_forge_tree_checkpoint",
        // Diagnostics
        "hadron_forge_diagnostics",
        "hadron_forge_blast_radius",
        "hadron_forge_security_audit",
        "hadron_forge_secret_vault",
        // Nucleus
        "hadron_forge_query_nucleus",
        "hadron_forge_research_write",
        "hadron_forge_sqlite_query",
        // Swarm
        "hadron_forge_peer_inspect",
        "hadron_forge_spec_compile",
        "hadron_forge_scaffold",
        "hadron_forge_service_watchdog",
        "hadron_forge_release_sync",
        // Debugger
        "hadron_forge_vcr",
        "hadron_forge_mock_start",
        "hadron_forge_git_bisect",
        // Profiling
        "hadron_forge_flamegraph",
        // Web
        "hadron_forge_browser_navigate",
    ];

    #[test]
    fn default_profile_excludes_experimental_and_keeps_standard_tools() {
        let dir = tempfile::tempdir().unwrap();
        let new_server = ForgeMcpServer::new(dir.path());
        let default_server = ForgeMcpServer::with_filter(
            dir.path(),
            dir.path().join(".hadron/nucleus"),
            ToolFilter::default_profile(),
        );

        for server in [&new_server, &default_server] {
            for tool in EXPERIMENTAL_TOOLS {
                assert!(
                    !server.tool_router.has_route(tool),
                    "default_profile must exclude experimental stub `{tool}`"
                );
            }
            for tool in STANDARD_SAMPLE_TOOLS {
                assert!(
                    server.tool_router.has_route(tool),
                    "default_profile must include standard tool `{tool}`"
                );
            }
        }
    }

    #[test]
    fn all_profile_includes_experimental_and_standard_tools() {
        let dir = tempfile::tempdir().unwrap();
        let server = ForgeMcpServer::with_filter(
            dir.path(),
            dir.path().join(".hadron/nucleus"),
            ToolFilter::all(),
        );

        for tool in EXPERIMENTAL_TOOLS {
            assert!(
                server.tool_router.has_route(tool),
                "ToolFilter::all() must include experimental tool `{tool}`"
            );
        }
        for tool in STANDARD_SAMPLE_TOOLS {
            assert!(
                server.tool_router.has_route(tool),
                "ToolFilter::all() must include standard tool `{tool}`"
            );
        }
    }

    #[test]
    fn from_skill_gates_categories_and_excludes_experimental() {
        let dir = tempfile::tempdir().unwrap();
        let nucleus = dir.path().join(".hadron/nucleus");

        let plan_server = ForgeMcpServer::with_skill(dir.path(), &nucleus, "writing-plans");
        assert!(plan_server.tool_router.has_route("hadron_forge_process_start"));
        assert!(plan_server.tool_router.has_route("hadron_forge_query_nucleus"));
        assert!(plan_server.tool_router.has_route("hadron_forge_research_write"));
        assert!(plan_server.tool_router.has_route("hadron_forge_sqlite_query"));
        assert!(plan_server.tool_router.has_route("hadron_forge_blast_radius"));
        assert!(plan_server.tool_router.has_route("hadron_forge_security_audit"));
        assert!(plan_server.tool_router.has_route("hadron_forge_secret_vault"));
        assert!(!plan_server.tool_router.has_route("hadron_forge_vcr"));
        assert!(!plan_server.tool_router.has_route("hadron_forge_mock_start"));
        assert!(!plan_server.tool_router.has_route("hadron_forge_git_bisect"));
        assert!(!plan_server.tool_router.has_route("hadron_forge_flamegraph"));
        assert!(!plan_server.tool_router.has_route("hadron_forge_spec_compile"));
        assert!(!plan_server.tool_router.has_route("hadron_forge_browser_navigate"));
        for tool in EXPERIMENTAL_TOOLS {
            assert!(!plan_server.tool_router.has_route(tool));
        }

        let debug_server = ForgeMcpServer::with_skill(dir.path(), &nucleus, "systematic-debugging");
        assert!(debug_server.tool_router.has_route("hadron_forge_ast_rewrite"));
        assert!(debug_server.tool_router.has_route("hadron_forge_vcr"));
        assert!(debug_server.tool_router.has_route("hadron_forge_mock_start"));
        assert!(debug_server.tool_router.has_route("hadron_forge_git_bisect"));
        assert!(debug_server.tool_router.has_route("hadron_forge_diagnostics"));
        assert!(!debug_server.tool_router.has_route("hadron_forge_query_nucleus"));
        assert!(!debug_server.tool_router.has_route("hadron_forge_tool_breakpoints"));
        assert!(!debug_server.tool_router.has_route("hadron_forge_spec_compile"));

        let swarm_server =
            ForgeMcpServer::with_skill(dir.path(), &nucleus, "dispatching-parallel-agents");
        assert!(swarm_server.tool_router.has_route("hadron_forge_peer_inspect"));
        assert!(swarm_server.tool_router.has_route("hadron_forge_spec_compile"));
        assert!(swarm_server.tool_router.has_route("hadron_forge_scaffold"));
        assert!(swarm_server.tool_router.has_route("hadron_forge_service_watchdog"));
        assert!(swarm_server.tool_router.has_route("hadron_forge_release_sync"));
        assert!(swarm_server.tool_router.has_route("hadron_forge_sqlite_query"));
        assert!(!swarm_server.tool_router.has_route("hadron_forge_swarm_mesh"));
        assert!(!swarm_server.tool_router.has_route("hadron_forge_mock_start"));

        let perf_server = ForgeMcpServer::with_skill(dir.path(), &nucleus, "performance-audit");
        assert!(perf_server.tool_router.has_route("hadron_forge_flamegraph"));
        assert!(perf_server.tool_router.has_route("hadron_forge_diagnostics"));
        assert!(perf_server.tool_router.has_route("hadron_forge_blast_radius"));
        assert!(!perf_server.tool_router.has_route("hadron_forge_vcr"));
        assert!(!perf_server.tool_router.has_route("hadron_forge_spec_compile"));
        assert!(!perf_server.tool_router.has_route("hadron_forge_query_nucleus"));
        for tool in EXPERIMENTAL_TOOLS {
            assert!(!perf_server.tool_router.has_route(tool));
        }

        let fallback_server = ForgeMcpServer::with_skill(dir.path(), &nucleus, "unknown-skill");
        for tool in STANDARD_SAMPLE_TOOLS {
            assert!(fallback_server.tool_router.has_route(tool));
        }
        for tool in EXPERIMENTAL_TOOLS {
            assert!(!fallback_server.tool_router.has_route(tool));
        }
    }
}
