//! Commit graph execution and ASCII rail/decoration parsing.

use std::path::Path;

use super::run_git_stdout_bounded;

/// A short ASCII commit graph (`git log --graph --oneline --decorate`) — rendered
/// verbatim in a monospace font rather than parsed, since git already draws the
/// graph characters and decorations (branch/tag labels) correctly.
/// A short ASCII commit graph — rendered verbatim or parsed for UI representation.
///
/// **No `-n` cap**: the Graph tab walks every commit on every ref. That is only
/// affordable because the tab parses this string *once* (on load / on the snapshot
/// toggle) and renders the rows through a virtualized `gpui::list`, so the cost is
/// one subprocess plus one parse — not one element per commit. Re-introducing a
/// limit here would silently hide history again; cap what is *rendered*, never what
/// is walked.
pub fn commit_graph(repo_root: &Path) -> Option<String> {
    run_git_stdout_bounded(
        repo_root,
        &[
            "log",
            "--graph",
            "--all",
            "--pretty=format:%h|%H|%p|%an|%ar|%D|%s",
        ],
    )
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LaneSeg {
    pub from_col: usize,
    pub to_col: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RefKind {
    Head,
    LocalBranch,
    RemoteBranch,
    Tag,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RefDecoration {
    pub name: String,
    pub kind: RefKind,
}

/// One rendered line of `git log --graph`. Git already computes the lane layout and
/// draws the ASCII rails; we only re-style it. A *commit* row carries commit metadata
/// (`hash`, `full_hash`, `parents`, `author`, `relative_date`, `decorations`, `subject`);
/// a *connector* row (`|/`, `| |`) carries only `rail` and joins commits across lanes.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct GraphRow {
    /// The leading graph-character prefix, up to and including this row's `*` marker
    /// on a commit row (e.g. `"* "`, `"| * "`), or the whole run on a connector row.
    pub rail: String,
    /// 7-char abbreviated sha — `None` on a connector row.
    pub hash: Option<String>,
    pub full_hash: Option<String>,
    pub parents: Vec<String>,
    pub author: Option<String>,
    pub relative_date: Option<String>,
    pub subject: String,
    pub decorations: Vec<RefDecoration>,
    pub lanes: Vec<LaneSeg>,
    pub node_col: Option<usize>,
}

/// Parse a rail string into lane segment connections and commit node column.
pub fn parse_rail_lanes(rail: &str) -> (Vec<LaneSeg>, Option<usize>) {
    let mut lanes = Vec::new();
    let mut node_col = None;
    for (i, ch) in rail.chars().enumerate() {
        match ch {
            '*' | 'o' => {
                let col = i / 2;
                node_col = Some(col);
                lanes.push(LaneSeg { from_col: col, to_col: col });
            }
            '|' => {
                let col = i / 2;
                lanes.push(LaneSeg { from_col: col, to_col: col });
            }
            '/' => {
                let from_col = (i + 1) / 2;
                let to_col = from_col.saturating_sub(1);
                lanes.push(LaneSeg { from_col, to_col });
            }
            '\\' => {
                let from_col = i / 2;
                let to_col = from_col + 1;
                lanes.push(LaneSeg { from_col, to_col });
            }
            '_' | '-' => {
                let from_col = i / 2;
                let to_col = from_col;
                lanes.push(LaneSeg { from_col, to_col });
            }
            _ => {}
        }
    }
    (lanes, node_col)
}

/// Parse `git log --graph --pretty=format:%h|%H|%p|%an|%ar|%D|%s` output into structured
/// rows so the chamber can style the rails, dots, hashes, metadata and ref decorations.
pub fn parse_graph(raw: &str) -> Vec<GraphRow> {
    raw.lines()
        .filter(|l| !l.trim().is_empty())
        .map(|line| {
            let Some(star) = line.find('*') else {
                let rail = line.trim_end().to_string();
                let (lanes, node_col) = parse_rail_lanes(&rail);
                return GraphRow {
                    rail,
                    lanes,
                    node_col,
                    ..Default::default()
                };
            };
            // The rail runs past the `*` whenever other lanes continue to its right
            // (`* | | abc1234 …`); cutting at the `*` would read the next `|` as the sha.
            let end = line[star..]
                .find(|c: char| !matches!(c, '*' | '|' | '/' | '\\' | '_' | ' '))
                .map_or(line.len(), |off| star + off);
            let rail = line[..end].trim_end().to_string();
            let (lanes, node_col) = parse_rail_lanes(&rail);
            let rest = line[end..].trim_start();

            let parts: Vec<&str> = rest.splitn(7, '|').collect();
            let hash = parts.first().copied().filter(|s| !s.is_empty()).map(|s| s.to_string());
            let full_hash = parts.get(1).copied().filter(|s| !s.is_empty()).map(|s| s.to_string());
            let parents = parts
                .get(2)
                .map_or(Vec::new(), |s| s.split_whitespace().map(|p| p.to_string()).collect());
            let author = parts.get(3).copied().filter(|s| !s.is_empty()).map(|s| s.to_string());
            let relative_date = parts.get(4).copied().filter(|s| !s.is_empty()).map(|s| s.to_string());
            let raw_decorations = parts.get(5).copied().unwrap_or("");
            let subject = parts.get(6).copied().unwrap_or("").to_string();

            let mut decorations = Vec::new();
            if !raw_decorations.trim().is_empty() {
                for item in raw_decorations.split(", ") {
                    let item = item.trim();
                    if item.is_empty() {
                        continue;
                    }
                    let (kind, name) = if let Some(target) = item.strip_prefix("HEAD -> ") {
                        (RefKind::Head, target.to_string())
                    } else if item == "HEAD" {
                        (RefKind::Head, "HEAD".to_string())
                    } else if let Some(tag_name) = item.strip_prefix("tag: ") {
                        (RefKind::Tag, tag_name.to_string())
                    } else if item.starts_with("origin/") || item.starts_with("upstream/") {
                        (RefKind::RemoteBranch, item.to_string())
                    } else {
                        (RefKind::LocalBranch, item.to_string())
                    };
                    decorations.push(RefDecoration { name, kind });
                }
            }

            GraphRow {
                rail,
                hash,
                full_hash,
                parents,
                author,
                relative_date,
                subject,
                decorations,
                lanes,
                node_col,
            }
        })
        .collect()
}
