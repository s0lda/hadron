//! Commit graph execution, ASCII rail/decoration parsing, and per-row gutter layout.

use std::collections::VecDeque;
use std::path::Path;

use super::run_git_stdout_bounded;

/// Which history the Graph tab walks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum GraphScope {
    /// Every branch, remote and tag.
    #[default]
    All,
    /// Only `HEAD`'s ancestry.
    Current,
    /// `HEAD`'s first-parent chain — the mainline without merged-in side branches.
    FirstParent,
}

impl GraphScope {
    pub const ALL: [GraphScope; 3] = [GraphScope::All, GraphScope::Current, GraphScope::FirstParent];

    pub fn label(self) -> &'static str {
        match self {
            GraphScope::All => "All",
            GraphScope::Current => "Current",
            GraphScope::FirstParent => "First-parent",
        }
    }
}

/// The inputs that decide which `git log` the Graph tab runs. A loaded graph is only
/// applied when the query it was loaded with still matches the Chamber's, so a slow
/// walk for a previous scope can never overwrite the current one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct GraphQuery {
    pub scope: GraphScope,
    pub include_snapshots: bool,
}

impl GraphQuery {
    /// Walk the graph for this query (blocking — background executors only).
    pub fn load(self, repo_root: &Path) -> Option<String> {
        commit_graph_scoped(repo_root, self.scope, self.include_snapshots)
    }
}

/// Internal ref namespaces that pin bookkeeping commits: daemon snapshots
/// (`refs/hadron/snapshots/*`), reaped quark work (`refs/reaped/*`), and branch archive
/// tags. Walking them with `--all` laid out a lane for every one — measured on this repo:
/// 13.5k graph lines / max 6 lanes with them, 3.2k lines / max 4 lanes without.
const INTERNAL_REF_EXCLUDES: [&str; 3] = [
    "--exclude=refs/hadron/*",
    "--exclude=refs/reaped/*",
    "--exclude=refs/tags/archive/*",
];

/// `git log` arguments for a graph walk. `--exclude` only applies to the *next*
/// `--all`, so the exclusions must precede it.
pub fn build_commit_graph_args(scope: GraphScope, include_snapshots: bool) -> Vec<&'static str> {
    let mut args = vec!["log", "--graph", "--pretty=format:%h|%H|%p|%an|%ar|%D|%s"];
    match scope {
        GraphScope::All => {
            if !include_snapshots {
                args.extend(INTERNAL_REF_EXCLUDES);
            }
            args.push("--all");
        }
        GraphScope::Current => args.push("HEAD"),
        GraphScope::FirstParent => args.extend(["--first-parent", "HEAD"]),
    }
    args.push("--");
    args
}

/// The ASCII commit graph for `scope`, parsed by [`parse_graph`].
///
/// **No `-n` cap**: the Graph tab walks every commit on every ref in scope. That is only
/// affordable because the tab parses this string *once* (on load / on a scope change)
/// and renders the rows through a virtualized `gpui::list`, so the cost is one
/// subprocess plus one parse — not one element per commit. Re-introducing a limit here
/// would silently hide history again; cap what is *rendered*, never what is walked.
pub fn commit_graph_scoped(
    repo_root: &Path,
    scope: GraphScope,
    include_snapshots: bool,
) -> Option<String> {
    let graph = run_git_stdout_bounded(repo_root, &build_commit_graph_args(scope, include_snapshots));
    // Before the first commit `git log HEAD` fails (`bad revision 'HEAD'`) while `--all`
    // exits 0 with no output: report an unborn repo as an empty graph ("No commits."),
    // not a failed load. Only probed on failure, so a normal walk costs no extra git call.
    if graph.is_none() && scope != GraphScope::All && is_unborn_repo(repo_root) {
        return Some(String::new());
    }
    graph
}

/// A git work tree whose `HEAD` does not resolve to a commit yet.
fn is_unborn_repo(repo_root: &Path) -> bool {
    super::is_git_repo(repo_root) && !super::has_commits(repo_root)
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

/// How many rows either side of a row its gutter width is pooled over. About one
/// viewport: hash/subject columns stay aligned on screen, while a 10-lane fan-out
/// elsewhere in history no longer pads every row.
pub const GUTTER_WINDOW: usize = 20;

/// The width of one row's rail gutter, in lanes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GraphGutter {
    /// Lanes painted at fixed columns; `lanes` covers at least the row's own extent.
    Rails { lanes: usize },
    /// Search results are not adjacent in history, so rails would lie: draw a dot only.
    DotOnly,
}

impl GraphGutter {
    pub fn lanes(self) -> usize {
        match self {
            GraphGutter::Rails { lanes } => lanes.max(1),
            GraphGutter::DotOnly => 1,
        }
    }
}

/// A graph row paired with its gutter. Only [`layout_graph_rows`] builds one, so a
/// gutter can never be narrower than its row's lanes (the row clips with
/// `overflow_hidden`, which would cut a lane off).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GraphDisplayRow {
    pub row: GraphRow,
    gutter: GraphGutter,
}

impl GraphDisplayRow {
    pub fn gutter(&self) -> GraphGutter {
        self.gutter
    }
}

/// Lanes a row occupies on its own: rightmost column touched, plus one (min 1).
pub fn own_lanes(row: &GraphRow) -> usize {
    row.lanes
        .iter()
        .map(|l| l.from_col.max(l.to_col))
        .chain(row.node_col)
        .max()
        .map_or(1, |m| m + 1)
}

/// Pair each row with its gutter: the max [`own_lanes`] within ±[`GUTTER_WINDOW`]
/// rows, or [`GraphGutter::DotOnly`] for every row when `dot_only` (search results).
pub fn layout_graph_rows(rows: Vec<GraphRow>, dot_only: bool) -> Vec<GraphDisplayRow> {
    if dot_only {
        return rows
            .into_iter()
            .map(|row| GraphDisplayRow { row, gutter: GraphGutter::DotOnly })
            .collect();
    }
    let own: Vec<usize> = rows.iter().map(own_lanes).collect();
    let widths = sliding_window_max(&own, GUTTER_WINDOW);
    rows.into_iter()
        .zip(widths)
        .map(|(row, lanes)| GraphDisplayRow { row, gutter: GraphGutter::Rails { lanes } })
        .collect()
}

/// `out[i] = max(values[i - radius ..= i + radius])` (clamped to bounds), in O(n) via a
/// monotone deque of indices whose values decrease front to back.
fn sliding_window_max(values: &[usize], radius: usize) -> Vec<usize> {
    let n = values.len();
    let mut out = Vec::with_capacity(n);
    let mut deque: VecDeque<usize> = VecDeque::new();
    let mut next = 0;
    for i in 0..n {
        let hi = (i + radius).min(n - 1);
        while next <= hi {
            while deque.back().is_some_and(|&b| values[b] <= values[next]) {
                deque.pop_back();
            }
            deque.push_back(next);
            next += 1;
        }
        let lo = i.saturating_sub(radius);
        while deque.front().is_some_and(|&f| f < lo) {
            deque.pop_front();
        }
        out.push(deque.front().map_or(values[i], |&f| values[f]));
    }
    out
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

#[cfg(test)]
mod tests {
    use super::*;

    fn git(dir: &Path, args: &[&str]) {
        let out = std::process::Command::new("git")
            .current_dir(dir)
            .env("GIT_AUTHOR_NAME", "hadron-test")
            .env("GIT_AUTHOR_EMAIL", "hadron-test@localhost")
            .env("GIT_COMMITTER_NAME", "hadron-test")
            .env("GIT_COMMITTER_EMAIL", "hadron-test@localhost")
            .args(args)
            .output()
            .expect("spawn git");
        assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    }

    #[test]
    fn unborn_repo_walks_as_empty_graph_in_every_scope_but_non_repo_still_fails() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = tmp.path().join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        git(&repo, &["init", "-q", "-b", "main"]);
        for scope in GraphScope::ALL {
            assert_eq!(
                commit_graph_scoped(&repo, scope, false).as_deref(),
                Some(""),
                "{scope:?}: a repo with no commits must load as an empty graph, not fail"
            );
        }

        git(&repo, &["commit", "-q", "--allow-empty", "-m", "first"]);
        for scope in GraphScope::ALL {
            let graph = commit_graph_scoped(&repo, scope, false).expect("walk after first commit");
            assert_eq!(parse_graph(&graph).len(), 1, "{scope:?}: {graph:?}");
        }

        let not_a_repo = tmp.path().join("plain");
        std::fs::create_dir_all(&not_a_repo).unwrap();
        assert_eq!(
            commit_graph_scoped(&not_a_repo, GraphScope::Current, false),
            None,
            "a real git failure must still surface as a failed load"
        );
    }
}
