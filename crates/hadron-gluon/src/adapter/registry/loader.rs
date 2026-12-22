use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;

use crate::adapter::registry::AcpTarget;

const REGISTRY_URL: &str = "https://cdn.agentclientprotocol.com/registry/v1/latest/registry.json";

/// A snapshot of [`REGISTRY_URL`] compiled into the binary.
///
/// Without it the catalogue is empty on any machine that has neither a fetched cache
/// nor Zed installed — a fresh clone, a CI box, an offline laptop — and the wizard
/// falls back to the bare-binary-name guesses this whole module exists to replace.
/// Same trick every other must-survive-a-clone asset here uses. Refresh with:
/// `curl -sSL <REGISTRY_URL> > crates/hadron-gluon/src/adapter/registry/acp_registry.json`
const BUNDLED_REGISTRY: &str = include_str!("acp_registry.json");

/// The bundled snapshot, parsed. The last resort behind the fetched cache and Zed's copy.
pub fn bundled_registry() -> Option<AcpRegistryData> {
    parse_registry_json(BUNDLED_REGISTRY).ok()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AcpRegistryData {
    pub version: String,
    #[serde(default)]
    pub agents: Vec<AcpRegistryAgent>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AcpRegistryAgent {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub version: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub repository: Option<String>,
    #[serde(default)]
    pub website: Option<String>,
    #[serde(default)]
    pub authors: Vec<String>,
    #[serde(default)]
    pub license: Option<String>,
    #[serde(default)]
    pub icon: Option<String>,
    pub distribution: AcpRegistryDistribution,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AcpRegistryDistribution {
    #[serde(default)]
    pub npx: Option<NpxDistribution>,
    #[serde(default)]
    pub uvx: Option<UvxDistribution>,
    #[serde(default)]
    pub binary: Option<serde_json::Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NpxDistribution {
    pub package: String,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub env: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UvxDistribution {
    pub package: String,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub env: BTreeMap<String, String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RegistryError {
    BinaryNotSupported,
    NoSupportedDistribution(String),
    AgentNotFound(String),
}

impl std::fmt::Display for RegistryError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            RegistryError::BinaryNotSupported => {
                write!(
                    f,
                    "Agent binary distribution not supported yet (requires manual command configuration)"
                )
            }
            RegistryError::NoSupportedDistribution(id) => {
                write!(
                    f,
                    "No supported distribution mechanism (npx or uvx) found for agent '{id}'"
                )
            }
            RegistryError::AgentNotFound(id) => {
                write!(f, "Agent '{id}' not found in registry")
            }
        }
    }
}

impl std::error::Error for RegistryError {}

/// Pure function: parse a JSON string into `AcpRegistryData`.
pub fn parse_registry_json(json_str: &str) -> Result<AcpRegistryData, serde_json::Error> {
    serde_json::from_str(json_str)
}

/// Pure function: resolve a `AcpRegistryAgent`'s distribution into an `AcpTarget`.
/// Scoped to `npx` + `uvx` only. `binary` returns `Err(RegistryError::BinaryNotSupported)`.
pub fn resolve_agent_command(agent: &AcpRegistryAgent) -> Result<AcpTarget, RegistryError> {
    if let Some(npx) = &agent.distribution.npx {
        let mut args = vec!["-y".to_string(), npx.package.clone()];
        args.extend(npx.args.clone());
        let env = npx.env.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
        Ok(AcpTarget {
            program: "npx".to_string(),
            args,
            env,
        })
    } else if let Some(uvx) = &agent.distribution.uvx {
        let mut args = vec![uvx.package.clone()];
        args.extend(uvx.args.clone());
        let env = uvx.env.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
        Ok(AcpTarget {
            program: "uvx".to_string(),
            args,
            env,
        })
    } else if agent.distribution.binary.is_some() {
        Err(RegistryError::BinaryNotSupported)
    } else {
        Err(RegistryError::NoSupportedDistribution(agent.id.clone()))
    }
}

/// This platform's key in a `binary` distribution map (`linux-x86_64`,
/// `darwin-aarch64`, `windows-x86_64`, …) — the registry's own naming, which is
/// `<os>-<arch>` with macOS spelled `darwin`.
fn platform_key() -> String {
    let os = match std::env::consts::OS {
        "macos" => "darwin",
        other => other,
    };
    format!("{os}-{}", std::env::consts::ARCH)
}

/// The **argv** a `binary`-distribution agent documents for ACP mode, without
/// downloading anything: `goose` publishes `{"cmd": "./goose", "args": ["acp"]}`, so
/// the subcommand is knowable even though the archive is not something Hadron will
/// fetch and execute.
///
/// This exists because the alternative was worse in both directions. Offering a bare
/// `goose` is a row that CONNECTS AND HANGS — an agent launched without its ACP flag
/// starts its interactive TUI and never answers `initialize` (documented on the
/// `copilot` preset, which was fixed the same way). Offering nothing greys out eight
/// agents the human may well have installed themselves. Taking the publisher's args
/// and keeping our own program name — the CLI on `PATH` — is the only option that is
/// both honest and useful.
///
/// This platform's entry when present, else any entry: the args are the agent's own
/// ACP subcommand and are identical across platforms in every row of the snapshot,
/// while `cmd` (which we deliberately ignore — it points inside the archive) is not.
pub fn binary_acp_args(agent: &AcpRegistryAgent) -> Option<Vec<String>> {
    let map = agent.distribution.binary.as_ref()?.as_object()?;
    let entry = map.get(&platform_key()).or_else(|| map.values().next())?;
    let args = entry.get("args")?.as_array()?;
    Some(args.iter().filter_map(|a| a.as_str().map(str::to_string)).collect())
}

/// Pure function: find and resolve an agent by id or vendor from `AcpRegistryData`.
pub fn resolve_from_registry_data(
    data: &AcpRegistryData,
    id: &str,
) -> Result<AcpTarget, RegistryError> {
    // `super::vendor_for` is the ONE place that maps a published registry id onto our
    // vendor key. Re-spelling its `-acp`-stripping rule here is what let the two drift:
    // `available_agents` and this lookup disagreed about `github-copilot-cli`, so the
    // wizard listed Copilot twice and `for_vendor("copilot")` still found nothing.
    let agent = data
        .agents
        .iter()
        .find(|a| a.id == id || super::vendor_for(&a.id) == id)
        .ok_or_else(|| RegistryError::AgentNotFound(id.to_string()))?;
    resolve_agent_command(agent)
}

/// Path to the cached ACP registry file: `~/.hadron/acp_registry.json`.
pub fn cache_path() -> Option<PathBuf> {
    hadron_lattice::user_hadron_dir().map(|d| d.join("acp_registry.json"))
}

/// Commit epoch of the bundled `acp_registry.json` snapshot emitted by `build.rs`.
/// Returns `None` when unset or `0` (e.g., built outside a git checkout).
pub fn bundled_registry_epoch() -> Option<std::time::SystemTime> {
    let secs = option_env!("HADRON_BUNDLED_ACP_REGISTRY_EPOCH")
        .and_then(|s| s.parse::<u64>().ok())
        .filter(|&s| s > 0)?;
    Some(std::time::UNIX_EPOCH + std::time::Duration::from_secs(secs))
}

/// Resolve the Zed offline fallback registry path for the given platform and env dirs.
pub(crate) fn fallback_path_for(
    home: Option<PathBuf>,
    local_app_data: Option<PathBuf>,
    target_os: &str,
) -> Option<PathBuf> {
    match target_os {
        "macos" => Some(
            home?.join("Library")
                .join("Application Support")
                .join("Zed")
                .join("external_agents")
                .join("registry")
                .join("registry.json"),
        ),
        "windows" => {
            let base = local_app_data
                .filter(|p| !p.as_os_str().is_empty())
                .or_else(|| home.map(|h| h.join("AppData").join("Local")))?;
            Some(
                base.join("Zed")
                    .join("external_agents")
                    .join("registry")
                    .join("registry.json"),
            )
        }
        _ => Some(
            home?.join(".local")
                .join("share")
                .join("zed")
                .join("external_agents")
                .join("registry")
                .join("registry.json"),
        ),
    }
}

/// Offline fallback path to Zed's copy of the ACP registry (cross-platform).
pub fn fallback_path() -> Option<PathBuf> {
    fallback_path_for(
        hadron_lattice::user_home_dir(),
        std::env::var_os("LOCALAPPDATA").map(PathBuf::from),
        std::env::consts::OS,
    )
}

/// Maximum age (24 hours) before a background CDN refresh of `acp_registry.json` is triggered.
const REGISTRY_CACHE_TTL: std::time::Duration = std::time::Duration::from_secs(24 * 60 * 60);

/// Minimum cooldown (10 minutes) between background CDN refresh attempts so transient
/// offline errors do not spam `curl`, while avoiding a permanent one-shot latch.
const REFRESH_RETRY_COOLDOWN: std::time::Duration = std::time::Duration::from_secs(10 * 60);

/// Which ACP registry source wins precedence at load time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RegistrySource {
    Cache,
    ZedFallback,
    Bundled,
}

/// Pure precedence selector for ACP registry sources:
/// - On-disk `~/.hadron/acp_registry.json` (`Cache`) wins over `Bundled` only when
///   its `mtime >= bundled_epoch` (or when `bundled_epoch` is unknown).
/// - Zed's `fallback_path()` (`ZedFallback`) wins over `Bundled` only when its
///   `mtime > bundled_epoch` (or when `bundled_epoch` is unknown).
/// - Otherwise falls back to `Bundled`.
pub(crate) fn select_registry_source(
    cache_mtime: Option<std::time::SystemTime>,
    cache_valid: bool,
    fallback_mtime: Option<std::time::SystemTime>,
    fallback_valid: bool,
    bundled_epoch: Option<std::time::SystemTime>,
) -> RegistrySource {
    if cache_valid {
        let cache_is_current = match (cache_mtime, bundled_epoch) {
            (Some(mtime), Some(epoch)) => mtime >= epoch,
            (_, None) => true,
            (None, Some(_)) => false,
        };
        if cache_is_current {
            return RegistrySource::Cache;
        }
    }
    if fallback_valid {
        let fallback_is_newer = match (fallback_mtime, bundled_epoch) {
            (Some(mtime), Some(epoch)) => mtime > epoch,
            (_, None) => true,
            (None, Some(_)) => false,
        };
        if fallback_is_newer {
            return RegistrySource::ZedFallback;
        }
    }
    RegistrySource::Bundled
}

/// Pure freshness predicate for the cached registry file's modified timestamp.
/// Marks the cache stale when missing, older than the bundled snapshot epoch, or
/// at least [`REGISTRY_CACHE_TTL`] old.
pub(crate) fn is_registry_cache_stale(
    modified: Option<std::time::SystemTime>,
    now: std::time::SystemTime,
    bundled_epoch: Option<std::time::SystemTime>,
) -> bool {
    let Some(mtime) = modified else {
        return true;
    };
    if let Some(epoch) = bundled_epoch {
        if mtime < epoch {
            return true;
        }
    }
    now.duration_since(mtime)
        .map(|age| age >= REGISTRY_CACHE_TTL)
        .unwrap_or(false)
}

#[derive(Debug, Default)]
pub(crate) struct RefreshState {
    pub(crate) in_flight: bool,
    pub(crate) last_attempt: Option<std::time::Instant>,
}

/// Pure gate deciding whether a background registry refresh should start right now.
pub(crate) fn should_start_refresh(
    state: &RefreshState,
    now: std::time::Instant,
    cooldown: std::time::Duration,
) -> bool {
    if state.in_flight {
        return false;
    }
    match state.last_attempt {
        Some(last) => now.saturating_duration_since(last) >= cooldown,
        None => true,
    }
}

#[cfg(not(test))]
fn trigger_background_registry_refresh_if_stale() {
    use std::sync::Mutex;
    static REFRESH_STATE: Mutex<RefreshState> = Mutex::new(RefreshState {
        in_flight: false,
        last_attempt: None,
    });

    let modified = cache_path()
        .and_then(|cp| fs::metadata(cp).ok())
        .and_then(|m| m.modified().ok());
    if !is_registry_cache_stale(
        modified,
        std::time::SystemTime::now(),
        bundled_registry_epoch(),
    ) {
        return;
    }

    let now = std::time::Instant::now();
    {
        let mut state = REFRESH_STATE.lock().unwrap_or_else(|e| e.into_inner());
        if !should_start_refresh(&state, now, REFRESH_RETRY_COOLDOWN) {
            return;
        }
        state.in_flight = true;
        state.last_attempt = Some(now);
    }

    struct InFlightGuard(&'static Mutex<RefreshState>);
    impl Drop for InFlightGuard {
        fn drop(&mut self) {
            let mut state = self.0.lock().unwrap_or_else(|e| e.into_inner());
            state.in_flight = false;
        }
    }

    let guard = InFlightGuard(&REFRESH_STATE);
    let _ = std::thread::Builder::new()
        .name("hadron-acp-registry-refresh".to_string())
        .spawn(move || {
            let _guard = guard;
            let _ = fetch_and_cache_registry();
        });
}

const MAX_REGISTRY_FILE_BYTES: usize = 8 * 1024 * 1024;

fn read_registry_file_bounded(
    path: &std::path::Path,
    max_bytes: usize,
) -> Option<(AcpRegistryData, Option<std::time::SystemTime>)> {
    let contents = match hadron_lattice::json_store::read_bounded_utf8(path, max_bytes) {
        Ok(contents) => contents,
        Err(err) if err.is_too_large() => {
            eprintln!(
                "[hadron-gluon] skipping oversized ACP registry {} (>{max_bytes} bytes)",
                path.display()
            );
            return None;
        }
        Err(_) => return None,
    };
    let data = parse_registry_json(&contents).ok()?;
    let mtime = fs::metadata(path).ok().and_then(|m| m.modified().ok());
    Some((data, mtime))
}

fn read_registry_file(
    path: &std::path::Path,
) -> Option<(AcpRegistryData, Option<std::time::SystemTime>)> {
    read_registry_file_bounded(path, MAX_REGISTRY_FILE_BYTES)
}

/// Read cached registry data from disk (`~/.hadron/acp_registry.json`, Zed fallback,
/// or bundled snapshot) without triggering a background CDN refresh.
pub fn load_cached_registry_without_refresh() -> Option<AcpRegistryData> {
    let cache = cache_path().and_then(|cp| read_registry_file(&cp));
    let fallback = fallback_path().and_then(|fp| read_registry_file(&fp));
    let source = select_registry_source(
        cache.as_ref().and_then(|(_, m)| *m),
        cache.is_some(),
        fallback.as_ref().and_then(|(_, m)| *m),
        fallback.is_some(),
        bundled_registry_epoch(),
    );
    match source {
        RegistrySource::Cache => cache.map(|(data, _)| data),
        RegistrySource::ZedFallback => fallback.map(|(data, _)| data),
        // Zed's copy is a convenience, not a dependency — a box without it still has a
        // catalogue, and a pre-upgrade stale cache must not shadow newer bundled drops.
        RegistrySource::Bundled => bundled_registry(),
    }
}

/// Read cached registry data from disk (`~/.hadron/acp_registry.json` or fallback),
/// triggering a bounded background CDN refresh when stale.
pub fn load_cached_registry() -> Option<AcpRegistryData> {
    #[cfg(not(test))]
    trigger_background_registry_refresh_if_stale();
    load_cached_registry_without_refresh()
}

/// Save registry data to `~/.hadron/acp_registry.json`.
pub fn save_cached_registry(data: &AcpRegistryData) -> Result<(), std::io::Error> {
    let cp = cache_path().ok_or_else(|| std::io::Error::new(std::io::ErrorKind::NotFound, "No home dir"))?;
    hadron_lattice::json_store::write_json_atomic(&cp, data).map_err(std::io::Error::other)
}

fn build_registry_curl_command() -> std::process::Command {
    let mut cmd = std::process::Command::new("curl");
    cmd.args(["-fsSL", "--connect-timeout", "5", "--max-time", "5", REGISTRY_URL])
        .stdin(std::process::Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd
}

const REGISTRY_FETCH_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);

/// Fetch latest registry from CDN via `curl` subprocess, cache to `~/.hadron/acp_registry.json`,
/// falling back to cached disk data (without re-entering background refresh) if offline or fetch fails.
pub fn fetch_and_cache_registry() -> Option<AcpRegistryData> {
    let output = hadron_lattice::sys::process::run_bounded(
        build_registry_curl_command(),
        REGISTRY_FETCH_TIMEOUT,
        "curl acp registry",
    );

    if let Ok(out) = output {
        if out.success() {
            if let Ok(text) = std::str::from_utf8(&out.stdout) {
                if let Ok(data) = parse_registry_json(text) {
                    if let Err(e) = save_cached_registry(&data) {
                        hadron_lattice::term::warn(
                            hadron_lattice::term::Source::Acp,
                            &format!("saving cached ACP registry failed (non-fatal): {e}"),
                        );
                    }
                    return Some(data);
                }
            }
        }
    }
    load_cached_registry_without_refresh()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant, SystemTime};

    #[test]
    fn registry_curl_command_sets_connect_and_max_timeouts() {
        let cmd = build_registry_curl_command();
        assert_eq!(cmd.get_program(), "curl");
        let args: Vec<&str> = cmd.get_args().filter_map(|a| a.to_str()).collect();
        assert_eq!(
            args,
            vec!["-fsSL", "--connect-timeout", "5", "--max-time", "5", REGISTRY_URL]
        );
    }

    #[test]
    fn select_registry_source_enforces_bundle_epoch_precedence() {
        let epoch = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000);
        let older = epoch - Duration::from_secs(1);
        let newer = epoch + Duration::from_secs(1);

        // Pre-upgrade stale cache loses to bundled snapshot.
        assert_eq!(
            select_registry_source(Some(older), true, None, false, Some(epoch)),
            RegistrySource::Bundled
        );
        // Undated cache loses to bundled snapshot when bundle epoch is known.
        assert_eq!(
            select_registry_source(None, true, None, false, Some(epoch)),
            RegistrySource::Bundled
        );
        // Equal-or-newer cache wins over bundled snapshot.
        assert_eq!(
            select_registry_source(Some(epoch), true, Some(newer), true, Some(epoch)),
            RegistrySource::Cache
        );
        assert_eq!(
            select_registry_source(Some(newer), true, None, false, Some(epoch)),
            RegistrySource::Cache
        );
        // Old or equal Zed fallback loses to bundled snapshot.
        assert_eq!(
            select_registry_source(Some(older), true, Some(older), true, Some(epoch)),
            RegistrySource::Bundled
        );
        assert_eq!(
            select_registry_source(None, false, Some(epoch), true, Some(epoch)),
            RegistrySource::Bundled
        );
        // Strictly newer Zed fallback beats bundled snapshot when cache is stale/absent.
        assert_eq!(
            select_registry_source(Some(older), true, Some(newer), true, Some(epoch)),
            RegistrySource::ZedFallback
        );
        // Unknown bundle epoch preserves disk-first behavior.
        assert_eq!(
            select_registry_source(Some(older), true, None, false, None),
            RegistrySource::Cache
        );
        assert_eq!(
            select_registry_source(None, false, Some(older), true, None),
            RegistrySource::ZedFallback
        );
        assert_eq!(
            select_registry_source(None, false, None, false, None),
            RegistrySource::Bundled
        );
    }

    #[test]
    fn refresh_state_machine_enforces_in_flight_and_cooldown() {
        let t0 = Instant::now();
        let cooldown = REFRESH_RETRY_COOLDOWN;
        let mut state = RefreshState::default();

        assert!(should_start_refresh(&state, t0, cooldown));

        state.in_flight = true;
        state.last_attempt = Some(t0);
        assert!(!should_start_refresh(&state, t0 + cooldown * 2, cooldown));

        // After attempt finishes, retry is blocked until cooldown elapses.
        state.in_flight = false;
        assert!(!should_start_refresh(&state, t0 + cooldown - Duration::from_secs(1), cooldown));
        assert!(should_start_refresh(&state, t0 + cooldown, cooldown));
    }

    #[test]
    fn fallback_path_for_handles_linux_macos_and_windows() {
        let home = Some(PathBuf::from("/home/alice"));
        let linux = fallback_path_for(home.clone(), None, "linux").unwrap();
        assert!(linux.ends_with(".local/share/zed/external_agents/registry/registry.json"));

        let macos = fallback_path_for(home.clone(), None, "macos").unwrap();
        assert!(macos.ends_with("Library/Application Support/Zed/external_agents/registry/registry.json"));

        let win_local = fallback_path_for(
            home.clone(),
            Some(PathBuf::from("C:/Users/alice/AppData/Local")),
            "windows",
        )
        .unwrap();
        assert_eq!(
            win_local,
            PathBuf::from("C:/Users/alice/AppData/Local")
                .join("Zed")
                .join("external_agents")
                .join("registry")
                .join("registry.json")
        );

        let win_empty = fallback_path_for(home, Some(PathBuf::new()), "windows").unwrap();
        assert!(win_empty.ends_with("AppData/Local/Zed/external_agents/registry/registry.json"));

        assert_eq!(fallback_path_for(None, None, "linux"), None);
        assert_eq!(fallback_path_for(None, None, "macos"), None);
        assert_eq!(fallback_path_for(None, None, "windows"), None);
    }

    #[test]
    fn read_registry_file_bounded_rejects_oversized_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("registry.json");
        let payload = r#"{"version":"1.0","agents":[]}"#;
        fs::write(&path, payload).unwrap();

        assert!(read_registry_file_bounded(&path, payload.len()).is_some());
        assert!(read_registry_file_bounded(&path, payload.len() - 1).is_none());
    }
}
