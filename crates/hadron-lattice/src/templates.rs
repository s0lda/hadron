//! Reusable prompt templates & workflow macros stored under
//! `<repo>/.hadron/templates/<slug>.md` and `~/.hadron/templates/<slug>.md`.
//!
//! Repo-local templates override global templates with the same slug. Optional
//! leading YAML front-matter supports `description`, `target`, and `vars`.
//! Writes go through [`crate::json_store::write_text_atomic`] so readers never
//! observe partial template files.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// Subdirectory name under `.hadron/` and `~/.hadron/`.
pub const TEMPLATES_DIR_NAME: &str = "templates";

/// Maximum accepted template size in bytes (256 KiB).
pub const MAX_TEMPLATE_BYTES: usize = 256 * 1024;

/// Maximum template slug length in ASCII bytes.
pub const MAX_TEMPLATE_SLUG_LEN: usize = 64;

/// Where a template was loaded from or saved to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TemplateScope {
    Repo,
    Global,
}

impl TemplateScope {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Repo => "repo",
            Self::Global => "global",
        }
    }
}

/// Optional YAML front-matter metadata for a prompt template.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TemplateMeta {
    pub description: Option<String>,
    pub target: Option<String>,
    pub vars: Vec<String>,
}

/// A parsed prompt template loaded from disk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PromptTemplate {
    pub slug: String,
    pub scope: TemplateScope,
    pub path: PathBuf,
    pub meta: TemplateMeta,
    pub body: String,
    pub raw: String,
}

/// Result of substituting variables into a template.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RenderedTemplate {
    pub slug: String,
    pub target: Option<String>,
    pub body: String,
}

/// Error returned when rendering a template fails due to missing required variables.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MissingVarsError {
    pub slug: String,
    pub missing: Vec<String>,
}

impl std::fmt::Display for MissingVarsError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "template `{}` is missing required variable(s): {}",
            self.slug,
            self.missing.join(", ")
        )
    }
}

impl std::error::Error for MissingVarsError {}

/// Resolve the repo-local templates directory (`<repo>/.hadron/templates`).
pub fn repo_templates_dir(repo_or_hadron: &Path) -> PathBuf {
    crate::clipboard::resolve_shared_hadron_dir(repo_or_hadron).join(TEMPLATES_DIR_NAME)
}

/// Resolve the user-global templates directory (`~/.hadron/templates`).
pub fn global_templates_dir() -> Option<PathBuf> {
    crate::user_hadron_dir().map(|d| d.join(TEMPLATES_DIR_NAME))
}

/// Validate a single-segment template slug: non-empty, `<= 64` bytes,
/// strictly ASCII `[a-z0-9_-]`. Rejects path separators, `..`, dots, whitespace,
/// and uppercase characters.
pub fn validate_template_slug(slug: &str) -> Result<&str, String> {
    if slug.is_empty() {
        return Err("template slug must not be empty".to_string());
    }
    if slug.len() > MAX_TEMPLATE_SLUG_LEN {
        return Err(format!(
            "template slug `{slug}` exceeds maximum length of {MAX_TEMPLATE_SLUG_LEN} characters"
        ));
    }
    if slug.contains('/') || slug.contains('\\') || slug.contains("..") {
        return Err(format!(
            "template slug `{slug}` must be a single segment without path separators or `..`"
        ));
    }
    if !slug
        .bytes()
        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-')
    {
        return Err(format!(
            "template slug `{slug}` must contain only lowercase ASCII letters, digits, `_`, or `-`"
        ));
    }
    Ok(slug)
}

fn template_file_path(dir: &Path, slug: &str) -> Result<PathBuf, String> {
    let valid = validate_template_slug(slug)?;
    Ok(dir.join(format!("{valid}.md")))
}

fn is_valid_var_name(name: &str) -> bool {
    !name.is_empty()
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

fn unquote_yaml_scalar(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.len() >= 2 {
        if let (Some(first), Some(last)) = (trimmed.chars().next(), trimmed.chars().last()) {
            if (first == '"' && last == '"') || (first == '\'' && last == '\'') {
                return trimmed[1..trimmed.len() - 1].trim().to_string();
            }
        }
    }
    trimmed.to_string()
}

fn parse_inline_list(raw: &str) -> Vec<String> {
    let trimmed = raw.trim();
    let inner = trimmed
        .strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
        .unwrap_or(trimmed);
    inner
        .split(',')
        .map(unquote_yaml_scalar)
        .filter(|s| !s.is_empty())
        .collect()
}

/// Split optional leading `---` YAML front-matter from markdown body (LF or CRLF).
pub fn split_front_matter(raw: &str) -> (Option<&str>, &str) {
    let after_open = if let Some(rest) = raw.strip_prefix("---\r\n") {
        rest
    } else if let Some(rest) = raw.strip_prefix("---\n") {
        rest
    } else {
        return (None, raw);
    };

    let mut offset = 0usize;
    for chunk in after_open.split_inclusive('\n') {
        let line = chunk.trim_end_matches(['\r', '\n']);
        if line == "---" {
            let front = &after_open[..offset];
            let body = after_open[offset + chunk.len()..].trim_start_matches(['\r', '\n']);
            return (Some(front), body);
        }
        offset += chunk.len();
    }
    // Check final line without trailing newline.
    let tail = after_open[offset..].trim_end_matches('\r');
    if tail == "---" {
        return (Some(&after_open[..offset]), "");
    }
    (None, raw)
}

/// Parse template metadata (`description`, `target`, `vars`) and body from markdown.
pub fn parse_template_markdown(raw: &str) -> (TemplateMeta, String) {
    let (Some(front), body) = split_front_matter(raw) else {
        return (TemplateMeta::default(), raw.to_string());
    };

    let mut meta = TemplateMeta::default();
    let mut in_vars_list = false;

    for raw_line in front.lines() {
        let line = raw_line.trim_end_matches('\r');
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if in_vars_list {
            if let Some(item) = trimmed.strip_prefix("- ") {
                let name = unquote_yaml_scalar(item);
                if is_valid_var_name(&name) && !meta.vars.contains(&name) {
                    meta.vars.push(name);
                }
                continue;
            }
            if trimmed == "-" {
                continue;
            }
            in_vars_list = false;
        }
        if let Some(val) = trimmed.strip_prefix("description:") {
            let desc = unquote_yaml_scalar(val);
            if !desc.is_empty() {
                meta.description = Some(desc);
            }
        } else if let Some(val) = trimmed.strip_prefix("target:") {
            let cleaned = unquote_yaml_scalar(val);
            let normalized = cleaned.trim_start_matches('@').trim();
            if !normalized.is_empty() && !normalized.chars().any(char::is_whitespace) {
                meta.target = Some(normalized.to_string());
            }
        } else if let Some(val) = trimmed.strip_prefix("vars:") {
            let v = val.trim();
            if v.is_empty() {
                in_vars_list = true;
            } else {
                for item in parse_inline_list(v) {
                    if is_valid_var_name(&item) && !meta.vars.contains(&item) {
                        meta.vars.push(item);
                    }
                }
            }
        }
    }

    (meta, body.to_string())
}

/// Discover placeholder variable names (`{{var}}` / `{{var|default}}`) in `body`,
/// preserving first-seen order without duplicates.
pub fn discover_vars(body: &str) -> Vec<(String, Option<String>)> {
    let mut found: Vec<(String, Option<String>)> = Vec::new();
    let mut rest = body;
    while let Some(start) = rest.find("{{") {
        let after_open = &rest[start + 2..];
        let Some(end) = after_open.find("}}") else {
            break;
        };
        let token = &after_open[..end];
        let (name_raw, default_opt) = match token.split_once('|') {
            Some((n, d)) => (n.trim(), Some(d.trim().to_string())),
            None => (token.trim(), None),
        };
        if is_valid_var_name(name_raw) {
            if let Some(existing) = found.iter_mut().find(|(n, _)| n == name_raw) {
                if existing.1.is_none() && default_opt.is_some() {
                    existing.1 = default_opt;
                }
            } else {
                found.push((name_raw.to_string(), default_opt));
            }
        }
        rest = &after_open[end + 2..];
    }
    found
}

/// Substitute `{{var}}` and `{{var|default}}` placeholders in a single pass.
/// Non-variable `{{...}}` sequences are preserved verbatim.
/// Returns `Err(missing_var_names)` (deduplicated, in order of appearance) when
/// one or more required variables have neither a supplied value nor a default.
pub fn substitute_vars(
    body: &str,
    vars: &BTreeMap<String, String>,
) -> Result<String, Vec<String>> {
    let mut out = String::with_capacity(body.len());
    let mut missing: Vec<String> = Vec::new();
    let mut rest = body;

    while let Some(start) = rest.find("{{") {
        out.push_str(&rest[..start]);
        let after_open = &rest[start + 2..];
        let Some(end) = after_open.find("}}") else {
            out.push_str("{{");
            out.push_str(after_open);
            return if missing.is_empty() {
                Ok(out)
            } else {
                Err(missing)
            };
        };
        let token = &after_open[..end];
        let (name_raw, default_opt) = match token.split_once('|') {
            Some((n, d)) => (n.trim(), Some(d.trim())),
            None => (token.trim(), None),
        };
        if is_valid_var_name(name_raw) {
            if let Some(val) = vars.get(name_raw) {
                out.push_str(val);
            } else if let Some(default_val) = default_opt {
                out.push_str(default_val);
            } else {
                if !missing.iter().any(|m| m == name_raw) {
                    missing.push(name_raw.to_string());
                }
                out.push_str("{{");
                out.push_str(token);
                out.push_str("}}");
            }
        } else {
            out.push_str("{{");
            out.push_str(token);
            out.push_str("}}");
        }
        rest = &after_open[end + 2..];
    }
    out.push_str(rest);

    if missing.is_empty() {
        Ok(out)
    } else {
        Err(missing)
    }
}

/// Render a [`PromptTemplate`] using the provided variable map.
pub fn render_template(
    template: &PromptTemplate,
    vars: &BTreeMap<String, String>,
) -> Result<RenderedTemplate, MissingVarsError> {
    let body = substitute_vars(&template.body, vars).map_err(|missing| MissingVarsError {
        slug: template.slug.clone(),
        missing,
    })?;
    Ok(RenderedTemplate {
        slug: template.slug.clone(),
        target: template.meta.target.clone(),
        body,
    })
}

/// Format a rendered template for posting as a human chat turn.
/// Prepends `@<target> ` when front-matter specifies a `target` and the body
/// does not already begin with `@`.
pub fn format_rendered_message(rendered: &RenderedTemplate) -> String {
    if let Some(target) = rendered.target.as_deref() {
        let clean = target.trim().trim_start_matches('@');
        if !clean.is_empty() && !rendered.body.trim_start().starts_with('@') {
            return format!("@{clean} {}", rendered.body);
        }
    }
    rendered.body.clone()
}

fn read_template_file(
    path: &Path,
    slug: &str,
    scope: TemplateScope,
) -> Result<Option<PromptTemplate>, String> {
    let meta = match std::fs::symlink_metadata(path) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("stat {}: {e}", path.display())),
    };
    if meta.file_type().is_symlink() || !meta.is_file() {
        return Ok(None);
    }
    if meta.len() > MAX_TEMPLATE_BYTES as u64 {
        return Err(format!(
            "template `{slug}` exceeds maximum size of {MAX_TEMPLATE_BYTES} bytes"
        ));
    }
    let raw = std::fs::read_to_string(path).map_err(|e| format!("read {}: {e}", path.display()))?;
    if raw.len() > MAX_TEMPLATE_BYTES {
        return Err(format!(
            "template `{slug}` exceeds maximum size of {MAX_TEMPLATE_BYTES} bytes"
        ));
    }
    let (tmpl_meta, body) = parse_template_markdown(&raw);
    Ok(Some(PromptTemplate {
        slug: slug.to_string(),
        scope,
        path: path.to_path_buf(),
        meta: tmpl_meta,
        body,
        raw,
    }))
}

fn collect_templates_from_dir(
    dir: &Path,
    scope: TemplateScope,
    out: &mut BTreeMap<String, PromptTemplate>,
) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("md") {
            continue;
        }
        let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
            continue;
        };
        if validate_template_slug(stem).is_err() {
            continue;
        }
        if let Ok(Some(tmpl)) = read_template_file(&path, stem, scope) {
            out.insert(stem.to_string(), tmpl);
        }
    }
}

/// List all templates from `global_dir` and `repo_dir`, with `repo_dir` overriding
/// `global_dir` when both define the same slug. Sorted alphabetically by slug.
pub fn list_templates_in(repo_dir: &Path, global_dir: Option<&Path>) -> Vec<PromptTemplate> {
    let mut map: BTreeMap<String, PromptTemplate> = BTreeMap::new();
    if let Some(global) = global_dir {
        collect_templates_from_dir(global, TemplateScope::Global, &mut map);
    }
    collect_templates_from_dir(repo_dir, TemplateScope::Repo, &mut map);
    map.into_values().collect()
}

/// Load a single template by slug from `repo_dir` (preferred) or `global_dir`.
pub fn load_template_in(
    repo_dir: &Path,
    global_dir: Option<&Path>,
    slug: &str,
) -> Result<Option<PromptTemplate>, String> {
    let valid = validate_template_slug(slug)?;
    let repo_path = repo_dir.join(format!("{valid}.md"));
    if let Some(tmpl) = read_template_file(&repo_path, valid, TemplateScope::Repo)? {
        return Ok(Some(tmpl));
    }
    if let Some(global) = global_dir {
        let global_path = global.join(format!("{valid}.md"));
        if let Some(tmpl) = read_template_file(&global_path, valid, TemplateScope::Global)? {
            return Ok(Some(tmpl));
        }
    }
    Ok(None)
}

/// Atomically save a template markdown file into `dir/<slug>.md`.
pub fn save_template_in(
    dir: &Path,
    scope: TemplateScope,
    slug: &str,
    raw: &str,
) -> Result<PromptTemplate, String> {
    let path = template_file_path(dir, slug)?;
    if raw.len() > MAX_TEMPLATE_BYTES {
        return Err(format!(
            "template `{slug}` exceeds maximum size of {MAX_TEMPLATE_BYTES} bytes"
        ));
    }
    if raw.trim().is_empty() {
        return Err("template body must not be empty".to_string());
    }
    if let Ok(meta) = std::fs::symlink_metadata(&path) {
        if meta.file_type().is_symlink() {
            return Err(format!(
                "refusing to overwrite symlink at template path `{}`",
                path.display()
            ));
        }
    }
    crate::json_store::write_text_atomic(&path, raw)?;
    let (tmpl_meta, body) = parse_template_markdown(raw);
    Ok(PromptTemplate {
        slug: slug.to_string(),
        scope,
        path,
        meta: tmpl_meta,
        body,
        raw: raw.to_string(),
    })
}

/// Delete a template file from `dir/<slug>.md`. Returns `Ok(true)` if deleted,
/// `Ok(false)` if not found. Refuses to remove symlinks.
pub fn delete_template_in(dir: &Path, slug: &str) -> Result<bool, String> {
    let path = template_file_path(dir, slug)?;
    let meta = match std::fs::symlink_metadata(&path) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(format!("stat {}: {e}", path.display())),
    };
    if meta.file_type().is_symlink() || !meta.is_file() {
        return Err(format!(
            "refusing to delete non-regular template path `{}`",
            path.display()
        ));
    }
    std::fs::remove_file(&path).map_err(|e| format!("remove {}: {e}", path.display()))?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validate_slug_accepts_safe_identifiers_and_rejects_traversal() {
        assert_eq!(validate_template_slug("review"), Ok("review"));
        assert_eq!(validate_template_slug("bug-triage_v2"), Ok("bug-triage_v2"));
        assert_eq!(validate_template_slug("0"), Ok("0"));

        for bad in [
            "",
            ".",
            "..",
            "../secret",
            "a/b",
            "a\\b",
            "foo.md",
            "Foo",
            "has space",
            "café",
            "semi;colon",
        ] {
            assert!(
                validate_template_slug(bad).is_err(),
                "expected slug `{bad}` to be rejected"
            );
        }
        let too_long = "a".repeat(MAX_TEMPLATE_SLUG_LEN + 1);
        assert!(validate_template_slug(&too_long).is_err());
    }

    #[test]
    fn parse_front_matter_supports_lf_crlf_inline_and_block_vars() {
        let md = "---\ndescription: \"Focused review\"\ntarget: @reviewer\nvars: [branch, scope]\n---\n\nCheck {{branch}} for {{scope|correctness}}.\n";
        let (meta, body) = parse_template_markdown(md);
        assert_eq!(meta.description.as_deref(), Some("Focused review"));
        assert_eq!(meta.target.as_deref(), Some("reviewer"));
        assert_eq!(meta.vars, vec!["branch", "scope"]);
        assert_eq!(body, "Check {{branch}} for {{scope|correctness}}.\n");

        let crlf = "---\r\ndescription: Win template\r\ntarget: orchestrator\r\nvars:\r\n  - area\r\n  - goal\r\n---\r\nPlan {{area}}: {{goal}}";
        let (meta2, body2) = parse_template_markdown(crlf);
        assert_eq!(meta2.description.as_deref(), Some("Win template"));
        assert_eq!(meta2.target.as_deref(), Some("orchestrator"));
        assert_eq!(meta2.vars, vec!["area", "goal"]);
        assert_eq!(body2, "Plan {{area}}: {{goal}}");

        // Unclosed fence preserves full raw body.
        let unclosed = "---\ndescription: oops\nno close";
        let (meta3, body3) = parse_template_markdown(unclosed);
        assert_eq!(meta3, TemplateMeta::default());
        assert_eq!(body3, unclosed);
    }

    #[test]
    fn substitute_vars_handles_defaults_missing_and_non_recursive_values() {
        let body = "Inspect {{branch}} focusing on {{focus|security}} and {{owner}} ({{owner}}). Keep {{ \"json\": 1 }}.";
        let mut vars = BTreeMap::new();
        vars.insert("branch".to_string(), "main".to_string());
        vars.insert("owner".to_string(), "{{focus}}".to_string());

        let rendered = substitute_vars(body, &vars).expect("all required vars supplied");
        assert_eq!(
            rendered,
            "Inspect main focusing on security and {{focus}} ({{focus}}). Keep {{ \"json\": 1 }}."
        );

        let err = substitute_vars(body, &BTreeMap::new()).expect_err("missing branch and owner");
        assert_eq!(err, vec!["branch", "owner"]);
    }

    #[test]
    fn substitute_vars_handles_multibyte_utf8_and_unclosed_braces() {
        let body = "é🚀 {{item|日本語}} and {{open";
        let rendered = substitute_vars(body, &BTreeMap::new()).unwrap();
        assert_eq!(rendered, "é🚀 日本語 and {{open");

        let err = substitute_vars("héllo {{名前}} {{req}}", &BTreeMap::new()).unwrap_err();
        assert_eq!(err, vec!["req"]);
    }

    #[test]
    fn format_rendered_message_prepends_target_unless_body_starts_with_at() {
        let r1 = RenderedTemplate {
            slug: "sec".to_string(),
            target: Some("reviewer".to_string()),
            body: "Audit auth paths".to_string(),
        };
        assert_eq!(format_rendered_message(&r1), "@reviewer Audit auth paths");

        let r2 = RenderedTemplate {
            slug: "sec".to_string(),
            target: Some("reviewer".to_string()),
            body: "@orchestrator override target".to_string(),
        };
        assert_eq!(format_rendered_message(&r2), "@orchestrator override target");

        let r3 = RenderedTemplate {
            slug: "plain".to_string(),
            target: None,
            body: "Just text".to_string(),
        };
        assert_eq!(format_rendered_message(&r3), "Just text");
    }

    #[test]
    fn save_list_load_precedence_and_delete_round_trip() {
        let tmp = tempfile::tempdir().unwrap();
        let repo_dir = tmp.path().join("repo").join(".hadron").join("templates");
        let global_dir = tmp.path().join("home").join(".hadron").join("templates");

        save_template_in(
            &global_dir,
            TemplateScope::Global,
            "shared",
            "---\ndescription: Global shared\n---\nGlobal {{x}}",
        )
        .unwrap();
        save_template_in(
            &global_dir,
            TemplateScope::Global,
            "global-only",
            "Global only body",
        )
        .unwrap();
        save_template_in(
            &repo_dir,
            TemplateScope::Repo,
            "shared",
            "---\ndescription: Repo shared\ntarget: orchestrator\n---\nRepo {{x}}",
        )
        .unwrap();

        let listed = list_templates_in(&repo_dir, Some(&global_dir));
        assert_eq!(listed.len(), 2);
        assert_eq!(listed[0].slug, "global-only");
        assert_eq!(listed[0].scope, TemplateScope::Global);
        assert_eq!(listed[1].slug, "shared");
        assert_eq!(listed[1].scope, TemplateScope::Repo);
        assert_eq!(listed[1].meta.description.as_deref(), Some("Repo shared"));

        // Confirm no stray .tmp files remain after atomic write.
        let has_tmp = std::fs::read_dir(&repo_dir)
            .unwrap()
            .flatten()
            .any(|e| e.path().extension().and_then(|s| s.to_str()) == Some("tmp"));
        assert!(!has_tmp);

        let loaded = load_template_in(&repo_dir, Some(&global_dir), "shared")
            .unwrap()
            .unwrap();
        assert_eq!(loaded.scope, TemplateScope::Repo);
        let rendered = render_template(
            &loaded,
            &BTreeMap::from([("x".to_string(), "value".to_string())]),
        )
        .unwrap();
        assert_eq!(format_rendered_message(&rendered), "@orchestrator Repo value");

        assert!(delete_template_in(&repo_dir, "shared").unwrap());
        assert!(!delete_template_in(&repo_dir, "shared").unwrap());

        // After repo override deleted, global template is visible again.
        let fallback = load_template_in(&repo_dir, Some(&global_dir), "shared")
            .unwrap()
            .unwrap();
        assert_eq!(fallback.scope, TemplateScope::Global);
    }

    #[cfg(unix)]
    #[test]
    fn symlink_templates_are_ignored_and_refused_for_overwrite_or_delete() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("templates");
        std::fs::create_dir_all(&dir).unwrap();
        let outside = tmp.path().join("outside.md");
        std::fs::write(&outside, "secret").unwrap();
        let link = dir.join("escape.md");
        std::os::unix::fs::symlink(&outside, &link).unwrap();

        assert!(load_template_in(&dir, None, "escape").unwrap().is_none());
        assert!(list_templates_in(&dir, None).is_empty());
        assert!(save_template_in(&dir, TemplateScope::Repo, "escape", "body").is_err());
        assert!(delete_template_in(&dir, "escape").is_err());
        assert_eq!(std::fs::read_to_string(&outside).unwrap(), "secret");
    }

    #[test]
    fn repo_templates_dir_resolves_from_worktree_to_shared_hadron() {
        let wt = Path::new("/repo/.hadron/trees/worker-1");
        assert_eq!(
            repo_templates_dir(wt),
            PathBuf::from("/repo/.hadron/templates")
        );
    }
}
