use std::path::{Component, Path, PathBuf};

/// Strip a leading `file://` scheme (case-insensitive) after trimming ASCII whitespace.
pub fn strip_file_url_prefix(url: &str) -> Option<&str> {
    let trimmed = url.trim();
    if trimmed
        .get(..7)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("file://"))
    {
        trimmed.get(7..)
    } else {
        None
    }
}

/// Canonical SSOT check for whether a target URL or address is an allowed local origin.
///
/// Permits only `file://` URLs (whose path must still be jailed by the caller via
/// `strip_file_url_prefix` + `resolve_jailed_path`) and `http://`/`https://` (or bare)
/// local loopback/bind hosts (`localhost`, `127.0.0.1`, `[::1]`, `0.0.0.0`) with an
/// optional valid `u16` port. Rejects userinfo (`@`), backslashes, control characters,
/// non-HTTP(S)/file schemes, and external hosts to prevent SSRF bypasses.
pub fn is_allowed_local_origin(url: &str) -> bool {
    let trimmed = url.trim();
    if trimmed.is_empty() || trimmed.chars().any(|c| c.is_control()) {
        return false;
    }
    if strip_file_url_prefix(trimmed).is_some() {
        return true;
    }

    let without_proto = if let Some(scheme_end) = trimmed.find("://") {
        let scheme = &trimmed[..scheme_end];
        if !scheme.eq_ignore_ascii_case("http") && !scheme.eq_ignore_ascii_case("https") {
            return false;
        }
        &trimmed[scheme_end + 3..]
    } else {
        trimmed
    };

    let authority_end = without_proto
        .find(['/', '?', '#'])
        .unwrap_or(without_proto.len());
    let authority = &without_proto[..authority_end];
    if authority.is_empty() || authority.contains('@') || authority.contains('\\') {
        return false;
    }

    let (host, port_opt) = if let Some(rest) = authority.strip_prefix('[') {
        let Some(close_idx) = rest.find(']') else {
            return false;
        };
        let host = &authority[..=close_idx + 1];
        let tail = &rest[close_idx + 1..];
        let port_opt = if tail.is_empty() {
            None
        } else if let Some(port_str) = tail.strip_prefix(':') {
            Some(port_str)
        } else {
            return false;
        };
        (host, port_opt)
    } else if let Some((host, port_str)) = authority.split_once(':') {
        (host, Some(port_str))
    } else {
        (authority, None)
    };

    if let Some(port_str) = port_opt {
        if port_str.is_empty() || !port_str.bytes().all(|b| b.is_ascii_digit()) {
            return false;
        }
        if port_str.parse::<u16>().is_err() {
            return false;
        }
    }

    host.eq_ignore_ascii_case("localhost")
        || host == "127.0.0.1"
        || host == "[::1]"
        || host == "0.0.0.0"
}

fn normalize_no_parent_traversal(path: &Path) -> Option<PathBuf> {
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::ParentDir => return None,
            Component::CurDir => {}
            other => out.push(other.as_os_str()),
        }
    }
    Some(out)
}

fn canonicalize_deepest_ancestor(path: &Path) -> Option<PathBuf> {
    let norm = normalize_no_parent_traversal(path)?;
    let mut cur = norm.as_path();
    let mut tail = Vec::new();
    while cur.symlink_metadata().is_err() {
        let name = cur.file_name()?;
        tail.push(name.to_os_string());
        match cur.parent() {
            Some(parent) if !parent.as_os_str().is_empty() => cur = parent,
            _ => return Some(norm),
        }
    }
    let mut base = hadron_lattice::sys::paths::canonicalize(cur).ok()?;
    for seg in tail.into_iter().rev() {
        base.push(seg);
    }
    Some(base)
}

pub fn is_jailed_screenshot_path(repo_root: &Path, candidate: &Path) -> bool {
    let Some(canon_root) = canonicalize_deepest_ancestor(repo_root) else {
        return false;
    };
    let allowed_dir = repo_root.join(".hadron/screenshots");
    let Some(canon_allowed) = canonicalize_deepest_ancestor(&allowed_dir) else {
        return false;
    };
    if !canon_allowed.starts_with(&canon_root) {
        return false;
    }
    let Some(canon_cand) = canonicalize_deepest_ancestor(candidate) else {
        return false;
    };
    canon_cand.starts_with(&canon_allowed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_screenshot_jail_enforcement() {
        let repo_root = PathBuf::from("/home/user/project");
        let valid_path = repo_root.join(".hadron/screenshots/view.png");
        let invalid_path = PathBuf::from("/tmp/view.png");
        let nonexistent_traversal =
            repo_root.join(".hadron/screenshots/nonexistent/../../../evil.png");

        assert!(is_jailed_screenshot_path(&repo_root, &valid_path));
        assert!(!is_jailed_screenshot_path(&repo_root, &invalid_path));
        assert!(!is_jailed_screenshot_path(&repo_root, &nonexistent_traversal));
    }

    #[test]
    fn test_screenshot_jail_blocks_nonexistent_parent_traversal_in_real_dir() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        std::fs::create_dir_all(root.join(".hadron/screenshots")).unwrap();

        let valid = root.join(".hadron/screenshots/nested/view.png");
        let escape = root.join(".hadron/screenshots/nonexistent/../../../evil.png");
        let sibling_prefix = root.join(".hadron/screenshots_evil/view.png");

        assert!(is_jailed_screenshot_path(root, &valid));
        assert!(!is_jailed_screenshot_path(root, &escape));
        assert!(!is_jailed_screenshot_path(root, &sibling_prefix));
    }

    #[cfg(unix)]
    #[test]
    fn test_screenshot_jail_rejects_symlinked_screenshots_dir_escaping_repo() {
        let repo = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(repo.path().join(".hadron")).unwrap();
        std::os::unix::fs::symlink(outside.path(), repo.path().join(".hadron/screenshots"))
            .unwrap();

        let escaped = repo.path().join(".hadron/screenshots/leak.png");
        assert!(
            !is_jailed_screenshot_path(repo.path(), &escaped),
            "symlinked .hadron/screenshots escaping repo_root must be rejected"
        );
    }

    #[test]
    fn test_local_origin_ssrf_and_ipv6_boundaries() {
        // Allowed local origins
        assert!(is_allowed_local_origin("http://localhost:3000/app"));
        assert!(is_allowed_local_origin("https://LOCALHOST/status"));
        assert!(is_allowed_local_origin("http://127.0.0.1:8080/health?x=1#y"));
        assert!(is_allowed_local_origin("http://[::1]:8080/api"));
        assert!(is_allowed_local_origin("http://[::1]/"));
        assert!(is_allowed_local_origin("http://0.0.0.0:4000"));
        assert!(is_allowed_local_origin("file:///index.html"));
        assert!(is_allowed_local_origin("  FILE:///index.html"));

        // Rejected SSRF bypasses and external origins
        assert!(!is_allowed_local_origin("http://localhost:80@evil.com/"));
        assert!(!is_allowed_local_origin("http://127.0.0.1:80@evil.com/"));
        assert!(!is_allowed_local_origin("http://[::1]:80@evil.com/"));
        assert!(!is_allowed_local_origin("http://localhost.evil.com/"));
        assert!(!is_allowed_local_origin("http://localhost\\@evil.com/"));
        assert!(!is_allowed_local_origin("http://localhost:notaport/"));
        assert!(!is_allowed_local_origin("ftp://localhost/secret"));
        assert!(!is_allowed_local_origin("javascript:localhost"));
        assert!(!is_allowed_local_origin("https://example.com"));
        assert!(!is_allowed_local_origin(""));

        // Leading whitespace trimming on file://
        assert_eq!(
            strip_file_url_prefix("  file:///etc/passwd"),
            Some("/etc/passwd")
        );
        assert_eq!(
            strip_file_url_prefix("FILE://index.html"),
            Some("index.html")
        );
        assert_eq!(strip_file_url_prefix("http://localhost:3000"), None);

        // Multi-byte UTF-8 characters spanning byte index 7 must never panic.
        assert_eq!(strip_file_url_prefix("localhö"), None);
        assert_eq!(strip_file_url_prefix("http:/é"), None);
        assert_eq!(strip_file_url_prefix("héllo🚀"), None);
        assert!(!is_allowed_local_origin("localhö"));
        assert!(!is_allowed_local_origin("http:/é"));
        assert!(!is_allowed_local_origin("http://localhö:8080/"));
    }
}
