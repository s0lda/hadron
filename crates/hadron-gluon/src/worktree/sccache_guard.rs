use std::collections::HashMap;
use std::path::{Path, PathBuf};

pub struct SccacheGuard {
    base_dir: PathBuf,
}

impl SccacheGuard {
    pub fn new(base_dir: &Path) -> Self {
        Self {
            base_dir: base_dir.to_path_buf(),
        }
    }

    pub fn build_env_for_quark(&self, quark_id: &str) -> HashMap<String, String> {
        let mut map = HashMap::new();
        map.insert("RUSTC_WRAPPER".to_string(), "sccache".to_string());
        let target_dir = self.base_dir.join("target").join("quarks").join(quark_id);
        map.insert("CARGO_TARGET_DIR".to_string(), target_dir.to_string_lossy().to_string());
        map
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn test_sccache_env_generation_and_target_isolation() {
        let dir = tempdir().expect("tempdir");
        let guard = SccacheGuard::new(dir.path());
        let env_vars = guard.build_env_for_quark("http-ollama");

        assert_eq!(env_vars.get("RUSTC_WRAPPER"), Some(&"sccache".to_string()));
        let target_dir = env_vars.get("CARGO_TARGET_DIR").expect("must set target dir");
        assert!(target_dir.replace('\\', "/").contains("quarks/http-ollama"));
    }
}
