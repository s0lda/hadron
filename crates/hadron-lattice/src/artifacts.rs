use anyhow::{bail, Context, Result};
use chrono::Utc;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

/// Current on-disk schema version for typed artifact JSON records.
pub const ARTIFACT_SCHEMA_VERSION: u32 = 1;

/// Maximum serialized/raw payload size permitted per typed artifact (2 MiB).
pub const MAX_ARTIFACT_BYTES: usize = 2 * 1024 * 1024;

/// Maximum permitted length for an artifact identifier.
pub const MAX_ARTIFACT_ID_LEN: usize = 128;

/// Upper bound on raw JSON envelope file size before parsing (2x payload cap + metadata headroom).
const MAX_ENVELOPE_FILE_BYTES: u64 = (MAX_ARTIFACT_BYTES as u64) * 2 + 64 * 1024;

fn default_artifact_schema_version() -> u32 {
    0
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ArtifactPayload {
    Markdown(String),
    DiagramMermaid(String),
    OpenApiJson(serde_json::Value),
    UnifiedDiff(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArtifactMeta {
    pub id: String,
    pub author: String,
    pub kind: String,
    pub created_at: String,
    pub file_name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct StoredArtifact {
    #[serde(default = "default_artifact_schema_version")]
    pub schema_version: u32,
    pub meta: ArtifactMeta,
    pub payload: ArtifactPayload,
}

/// Validates an artifact identifier (`[a-zA-Z0-9_-]`, 1..=128 chars),
/// rejecting path traversal (`..`), separators (`/`, `\`), NUL bytes, and dots.
pub fn validate_artifact_id(id: &str) -> Result<()> {
    if id.is_empty() {
        bail!("artifact id must not be empty");
    }
    if id.len() > MAX_ARTIFACT_ID_LEN {
        bail!(
            "artifact id `{id}` exceeds maximum length of {MAX_ARTIFACT_ID_LEN} characters"
        );
    }
    if !id
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    {
        bail!(
            "invalid artifact id `{id}`: only ASCII alphanumeric, `_`, and `-` are allowed"
        );
    }
    Ok(())
}

fn payload_byte_len(payload: &ArtifactPayload) -> Result<usize> {
    match payload {
        ArtifactPayload::Markdown(s)
        | ArtifactPayload::DiagramMermaid(s)
        | ArtifactPayload::UnifiedDiff(s) => Ok(s.len()),
        ArtifactPayload::OpenApiJson(v) => {
            Ok(serde_json::to_vec(v).context("failed to measure OpenAPI JSON size")?.len())
        }
    }
}

pub fn artifacts_dir(repo_root: &Path) -> PathBuf {
    repo_root.join(".hadron").join("artifacts")
}

pub fn publish_artifact(
    repo_root: &Path,
    id: &str,
    author: &str,
    payload: ArtifactPayload,
) -> Result<PathBuf> {
    validate_artifact_id(id)?;
    let bytes = payload_byte_len(&payload)?;
    if bytes > MAX_ARTIFACT_BYTES {
        bail!(
            "artifact `{id}` payload ({bytes} bytes) exceeds MAX_ARTIFACT_BYTES ({MAX_ARTIFACT_BYTES})"
        );
    }

    let dir = artifacts_dir(repo_root);
    fs::create_dir_all(&dir)
        .with_context(|| format!("Failed to create artifacts directory at {:?}", dir))?;

    let kind = match &payload {
        ArtifactPayload::Markdown(_) => "markdown",
        ArtifactPayload::DiagramMermaid(_) => "mermaid",
        ArtifactPayload::OpenApiJson(_) => "openapi",
        ArtifactPayload::UnifiedDiff(_) => "diff",
    };

    let file_name = format!("{id}.json");
    let target_path = dir.join(&file_name);

    if let Ok(Some(existing)) = crate::json_store::read_json_if_exists::<StoredArtifact>(&target_path) {
        crate::json_store::check_schema_version(
            &target_path,
            existing.schema_version,
            ARTIFACT_SCHEMA_VERSION,
        )
        .map_err(anyhow::Error::msg)?;
    }

    let meta = ArtifactMeta {
        id: id.to_string(),
        author: author.to_string(),
        kind: kind.to_string(),
        created_at: Utc::now().to_rfc3339(),
        file_name,
    };

    let stored = StoredArtifact {
        schema_version: ARTIFACT_SCHEMA_VERSION,
        meta,
        payload,
    };
    crate::json_store::write_json_atomic(&target_path, &stored)
        .map_err(anyhow::Error::msg)?;

    Ok(target_path)
}

pub fn list_artifacts(repo_root: &Path) -> Result<Vec<ArtifactMeta>> {
    let dir = artifacts_dir(repo_root);
    if !dir.exists() {
        return Ok(Vec::new());
    }

    let mut out = Vec::new();
    for entry in fs::read_dir(&dir)? {
        let entry = entry?;
        let path = entry.path();
        if path.extension().and_then(|s| s.to_str()) == Some("json") {
            let Ok(file_meta) = fs::metadata(&path) else {
                continue;
            };
            if file_meta.len() > MAX_ENVELOPE_FILE_BYTES {
                continue;
            }
            if let Ok(content) = fs::read_to_string(&path) {
                if let Ok(stored) = serde_json::from_str::<StoredArtifact>(&content) {
                    if crate::json_store::check_schema_version(
                        &path,
                        stored.schema_version,
                        ARTIFACT_SCHEMA_VERSION,
                    )
                    .is_ok()
                        && validate_artifact_id(&stored.meta.id).is_ok()
                        && payload_byte_len(&stored.payload)
                            .is_ok_and(|n| n <= MAX_ARTIFACT_BYTES)
                    {
                        out.push(stored.meta);
                    }
                }
            }
        }
    }

    out.sort_by(|a, b| b.created_at.cmp(&a.created_at));
    Ok(out)
}

pub fn read_artifact_full(repo_root: &Path, id: &str) -> Result<(ArtifactMeta, ArtifactPayload)> {
    validate_artifact_id(id)?;
    let dir = artifacts_dir(repo_root);
    let target_path = dir.join(format!("{id}.json"));
    let file_meta = fs::metadata(&target_path)
        .with_context(|| format!("Artifact {id} not found at {:?}", target_path))?;
    if file_meta.len() > MAX_ENVELOPE_FILE_BYTES {
        bail!(
            "artifact `{id}` file ({} bytes) exceeds maximum envelope size ({MAX_ENVELOPE_FILE_BYTES})",
            file_meta.len()
        );
    }
    let content = fs::read_to_string(&target_path)
        .with_context(|| format!("Artifact {id} not found at {:?}", target_path))?;
    let stored: StoredArtifact = serde_json::from_str(&content)?;
    crate::json_store::check_schema_version(
        &target_path,
        stored.schema_version,
        ARTIFACT_SCHEMA_VERSION,
    )
    .map_err(anyhow::Error::msg)?;
    let bytes = payload_byte_len(&stored.payload)?;
    if bytes > MAX_ARTIFACT_BYTES {
        bail!(
            "artifact `{id}` payload ({bytes} bytes) exceeds MAX_ARTIFACT_BYTES ({MAX_ARTIFACT_BYTES})"
        );
    }
    Ok((stored.meta, stored.payload))
}

pub fn read_artifact(repo_root: &Path, id: &str) -> Result<ArtifactPayload> {
    read_artifact_full(repo_root, id).map(|(_, payload)| payload)
}

pub fn delete_artifact(repo_root: &Path, id: &str) -> Result<bool> {
    validate_artifact_id(id)?;
    let target_path = artifacts_dir(repo_root).join(format!("{id}.json"));
    match fs::remove_file(&target_path) {
        Ok(()) => Ok(true),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e).with_context(|| format!("Failed to delete artifact {id} at {:?}", target_path)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn test_artifact_bus_publish_list_and_read() {
        let dir = tempdir().unwrap();
        let root = dir.path();

        let payload = ArtifactPayload::DiagramMermaid("graph TD; A-->B;".to_string());
        let path = publish_artifact(root, "architecture-diag", "@orchestrator", payload.clone()).unwrap();
        assert!(path.exists());

        let list = list_artifacts(root).unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].id, "architecture-diag");
        assert_eq!(list[0].kind, "mermaid");
        assert_eq!(list[0].author, "@orchestrator");

        let read = read_artifact(root, "architecture-diag").unwrap();
        assert_eq!(read, payload);

        let (meta, full_payload) = read_artifact_full(root, "architecture-diag").unwrap();
        assert_eq!(meta.id, "architecture-diag");
        assert_eq!(full_payload, payload);

        let leftover_tmps: Vec<_> = fs::read_dir(artifacts_dir(root))
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().ends_with(".tmp"))
            .collect();
        assert!(leftover_tmps.is_empty(), "atomic write must leave no temp files");
    }

    #[test]
    fn test_validate_artifact_id_rejects_traversal_and_bad_chars() {
        assert!(validate_artifact_id("valid-id_123").is_ok());
        assert!(validate_artifact_id("A").is_ok());

        for bad in [
            "",
            ".",
            "..",
            "../secret",
            "a/b",
            "a\\b",
            "id\0nul",
            "has space",
            "dot.json",
            &"x".repeat(MAX_ARTIFACT_ID_LEN + 1),
        ] {
            let dir = tempdir().unwrap();
            assert!(validate_artifact_id(bad).is_err(), "expected id {bad:?} to be rejected");
            assert!(publish_artifact(dir.path(), bad, "@agy", ArtifactPayload::Markdown("hi".into())).is_err());
            assert!(read_artifact(dir.path(), bad).is_err());
            assert!(read_artifact_full(dir.path(), bad).is_err());
            assert!(delete_artifact(dir.path(), bad).is_err());
        }
    }

    #[test]
    fn test_schema_version_v0_read_and_forward_rejection() {
        let dir = tempdir().unwrap();
        let root = dir.path();
        let art_dir = artifacts_dir(root);
        fs::create_dir_all(&art_dir).unwrap();

        // v0 artifact (no schema_version field) reads transparently
        let v0_json = serde_json::json!({
            "meta": {
                "id": "legacy-v0",
                "author": "@agy",
                "kind": "markdown",
                "created_at": "2026-01-01T00:00:00Z",
                "file_name": "legacy-v0.json"
            },
            "payload": { "Markdown": "hello v0" }
        });
        fs::write(art_dir.join("legacy-v0.json"), serde_json::to_string_pretty(&v0_json).unwrap()).unwrap();
        let (meta, payload) = read_artifact_full(root, "legacy-v0").unwrap();
        assert_eq!(meta.id, "legacy-v0");
        assert_eq!(payload, ArtifactPayload::Markdown("hello v0".into()));

        // v99 artifact (forward schema) must be rejected on read, publish-overwrite, and skipped in list
        let v99_json = serde_json::json!({
            "schema_version": 99,
            "meta": {
                "id": "future-v99",
                "author": "@agy",
                "kind": "markdown",
                "created_at": "2026-01-01T00:00:00Z",
                "file_name": "future-v99.json"
            },
            "payload": { "Markdown": "future" }
        });
        fs::write(art_dir.join("future-v99.json"), serde_json::to_string_pretty(&v99_json).unwrap()).unwrap();
        let err = read_artifact_full(root, "future-v99").unwrap_err().to_string();
        assert!(err.contains("schema_version 99"), "unexpected error: {err}");
        assert!(publish_artifact(root, "future-v99", "@agy", ArtifactPayload::Markdown("overwrite".into())).is_err());
        let listed = list_artifacts(root).unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].id, "legacy-v0");
    }

    #[test]
    fn test_max_artifact_bytes_and_delete_artifact() {
        let dir = tempdir().unwrap();
        let root = dir.path();

        let exact = "a".repeat(MAX_ARTIFACT_BYTES);
        publish_artifact(root, "exact-2mib", "@agy", ArtifactPayload::Markdown(exact)).unwrap();
        assert!(read_artifact(root, "exact-2mib").is_ok());

        let oversized = "a".repeat(MAX_ARTIFACT_BYTES + 1);
        assert!(publish_artifact(root, "too-big", "@agy", ArtifactPayload::Markdown(oversized)).is_err());

        // Oversized artifact written directly to disk must be rejected on read
        let art_dir = artifacts_dir(root);
        let disk_big = serde_json::json!({
            "schema_version": 1,
            "meta": {
                "id": "disk-big",
                "author": "@agy",
                "kind": "markdown",
                "created_at": "2026-01-01T00:00:00Z",
                "file_name": "disk-big.json"
            },
            "payload": { "Markdown": "b".repeat(MAX_ARTIFACT_BYTES + 1) }
        });
        fs::write(art_dir.join("disk-big.json"), serde_json::to_string(&disk_big).unwrap()).unwrap();
        assert!(read_artifact_full(root, "disk-big").is_err());

        // Delete removes existing artifact and returns false when absent
        assert!(delete_artifact(root, "exact-2mib").unwrap());
        assert!(!delete_artifact(root, "exact-2mib").unwrap());
        assert!(read_artifact(root, "exact-2mib").is_err());
    }
}
