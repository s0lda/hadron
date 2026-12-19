use super::*;
use gpui_component::ActiveTheme;
use std::sync::Arc;

/// Maximum number of changed files loaded in a single 3-way diff pass.
pub const MAX_3WAY_DIFF_FILES: usize = 64;
/// Maximum cumulative file lines processed in a single 3-way diff pass.
pub const MAX_3WAY_DIFF_TOTAL_LINES: usize = 30_000;
/// Auto-collapse per-file sections when changed file count exceeds this threshold.
pub const AUTO_COLLAPSE_MAX_FILES: usize = 3;
/// Auto-collapse per-file sections when total changed hunks exceed this threshold.
pub const AUTO_COLLAPSE_MAX_HUNKS: usize = 400;

/// Maximum combined gap lines (`a.len() + b.len()`) before falling back to
/// bounded positional comparison on a single extreme gap.
const MAX_ALIGN_GAP_LINES: usize = 20_000;
/// Maximum Myers edit distance `D` searched inside a single diff gap.
const MAX_MYERS_EDIT_DISTANCE: usize = 512;
/// Uniform height hint (in px) used by `diff3way_list` for O(N) scrollbar sizing.
const DIFF3WAY_UNIFORM_ROW_HEIGHT_PX: f32 = 24.0;

/// Alignment status of a 3-way diff hunk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ThreeWayStatus {
    Same,
    OursModified,
    TheirsModified,
    Conflict,
}

/// A hunk comparing Base (ancestor), Ours (current worktree), and Theirs (target/incoming).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThreeWayHunk {
    pub line_number: usize,
    pub base: String,
    pub ours: String,
    pub theirs: String,
    pub status: ThreeWayStatus,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CachedDiffTruncation {
    pub shown_files: usize,
    pub total_files: usize,
    pub total_lines: usize,
    pub hit_line_cap: bool,
}

#[derive(Clone)]
pub(crate) struct CachedDiffFile {
    pub file_path: String,
    pub changed_hunks: Vec<ThreeWayHunk>,
}

pub(crate) struct CachedDiffInspector {
    pub key: (std::path::PathBuf, String, String, Vec<String>),
    pub files: Arc<Vec<CachedDiffFile>>,
    pub truncation: Option<CachedDiffTruncation>,
}

/// One flattened row rendered by `diff3way_list` inside `Git > 3-Way Diff`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Diff3WayDisplayRow {
    FileHeader {
        file_ix: usize,
        file_path: String,
        changed_count: usize,
        conflict_count: usize,
        collapsed: bool,
    },
    EmptyFileNotice {
        file_ix: usize,
        file_path: String,
    },
    Hunk {
        file_ix: usize,
        local_hunk_ix: usize,
        /// Global stable index across all cached files, invariant to collapse and filter.
        hunk_idx: usize,
    },
}

/// Find a Longest Increasing Subsequence of `(a_idx, b_idx)` anchor pairs ordered by `a_idx`.
fn patience_lis_anchors(pairs: &[(usize, usize)]) -> Vec<(usize, usize)> {
    if pairs.is_empty() {
        return Vec::new();
    }
    let mut tails_b: Vec<usize> = Vec::with_capacity(pairs.len().min(64));
    let mut tail_pair_ix: Vec<usize> = Vec::with_capacity(pairs.len().min(64));
    let mut prev: Vec<Option<usize>> = vec![None; pairs.len()];

    for (ix, &(_, b_idx)) in pairs.iter().enumerate() {
        let pos = tails_b.partition_point(|&tb| tb < b_idx);
        if pos > 0 {
            prev[ix] = Some(tail_pair_ix[pos - 1]);
        }
        if pos == tails_b.len() {
            tails_b.push(b_idx);
            tail_pair_ix.push(ix);
        } else {
            tails_b[pos] = b_idx;
            tail_pair_ix[pos] = ix;
        }
    }

    let mut out = Vec::with_capacity(tail_pair_ix.len());
    let mut cur = tail_pair_ix.last().copied();
    while let Some(ix) = cur {
        out.push(pairs[ix]);
        cur = prev[ix];
    }
    out.reverse();
    out
}

/// Collect unique-line anchors between `a` and `b` in `O(a.len() + b.len())` time.
fn unique_line_anchors(a: &[&str], b: &[&str]) -> Vec<(usize, usize)> {
    use std::collections::HashMap;
    let mut a_counts: HashMap<&str, (usize, usize)> = HashMap::with_capacity(a.len());
    for (i, &line) in a.iter().enumerate() {
        a_counts
            .entry(line)
            .and_modify(|(c, _)| *c += 1)
            .or_insert((1, i));
    }
    let mut b_counts: HashMap<&str, (usize, usize)> = HashMap::with_capacity(b.len());
    for (j, &line) in b.iter().enumerate() {
        b_counts
            .entry(line)
            .and_modify(|(c, _)| *c += 1)
            .or_insert((1, j));
    }

    let mut pairs: Vec<(usize, usize)> = a
        .iter()
        .enumerate()
        .filter_map(|(i, &line)| {
            let (ac, _) = a_counts.get(line).copied()?;
            let (bc, bi) = b_counts.get(line).copied()?;
            (ac == 1 && bc == 1).then_some((i, bi))
        })
        .collect();
    // Preserve ascending `a` index order (already ordered, explicit for clarity).
    pairs.sort_unstable_by_key(|&(ai, _)| ai);
    patience_lis_anchors(&pairs)
}

#[inline]
fn myers_trace_get(row: &[isize], d: usize, k: isize) -> isize {
    row[(k + d as isize) as usize]
}

/// Run bounded Myers O(ND) alignment on a slice `(a, b)`. Leaves unmatched lines
/// as `None` if the gap exceeds `MAX_ALIGN_GAP_LINES` or `MAX_MYERS_EDIT_DISTANCE`.
fn myers_align_gap(
    a: &[&str],
    b: &[&str],
    a_off: usize,
    b_off: usize,
    out: &mut [Option<usize>],
) {
    let n = a.len();
    let m = b.len();
    if n == 0 || m == 0 || n + m > MAX_ALIGN_GAP_LINES {
        return;
    }

    let max_d = MAX_MYERS_EDIT_DISTANCE.min(n + m);
    let offset = max_d as isize;
    let mut v = vec![0isize; 2 * max_d + 1];
    let mut trace: Vec<Vec<isize>> = Vec::with_capacity(max_d.min(64) + 1);
    let mut found_d: Option<usize> = None;

    for d in 0..=max_d {
        trace.push(v[(max_d - d)..=(max_d + d)].to_vec());
        let d_i = d as isize;
        for k in (-d_i..=d_i).step_by(2) {
            let mut x = if d == 0 {
                0
            } else if k == -d_i
                || (k != d_i && v[(offset + k - 1) as usize] < v[(offset + k + 1) as usize])
            {
                v[(offset + k + 1) as usize]
            } else {
                v[(offset + k - 1) as usize] + 1
            };
            let mut y = x - k;
            while x < n as isize && y < m as isize && a[x as usize] == b[y as usize] {
                x += 1;
                y += 1;
            }
            v[(offset + k) as usize] = x;
            if x >= n as isize && y >= m as isize {
                found_d = Some(d);
                break;
            }
        }
        if found_d.is_some() {
            break;
        }
    }

    let Some(fd) = found_d else {
        return;
    };

    let mut x = n as isize;
    let mut y = m as isize;
    for d in (1..=fd).rev() {
        let d_i = d as isize;
        let v_prev = &trace[d];
        let k = x - y;
        let prev_k = if k == -d_i
            || (k != d_i
                && myers_trace_get(v_prev, d, k - 1) < myers_trace_get(v_prev, d, k + 1))
        {
            k + 1
        } else {
            k - 1
        };
        let prev_x = myers_trace_get(v_prev, d, prev_k);
        let prev_y = prev_x - prev_k;
        while x > prev_x && y > prev_y {
            x -= 1;
            y -= 1;
            out[a_off + x as usize] = Some(b_off + y as usize);
        }
        x = prev_x;
        y = prev_y;
    }
    while x > 0 && y > 0 {
        x -= 1;
        y -= 1;
        out[a_off + x as usize] = Some(b_off + y as usize);
    }
}

/// Align two line slices, stripping common prefix/suffix, splitting large gaps
/// on unique-line anchors, and running bounded Myers within each local gap.
fn align_lines_gap(
    a: &[&str],
    b: &[&str],
    a_off: usize,
    b_off: usize,
    out: &mut [Option<usize>],
    allow_anchors: bool,
) {
    let min_len = a.len().min(b.len());
    let mut prefix = 0usize;
    while prefix < min_len && a[prefix] == b[prefix] {
        out[a_off + prefix] = Some(b_off + prefix);
        prefix += 1;
    }
    if prefix == a.len() || prefix == b.len() {
        return;
    }

    let rem_a = a.len() - prefix;
    let rem_b = b.len() - prefix;
    let max_suffix = rem_a.min(rem_b);
    let mut suffix = 0usize;
    while suffix < max_suffix && a[a.len() - 1 - suffix] == b[b.len() - 1 - suffix] {
        out[a_off + a.len() - 1 - suffix] = Some(b_off + b.len() - 1 - suffix);
        suffix += 1;
    }

    let a_mid = &a[prefix..a.len() - suffix];
    let b_mid = &b[prefix..b.len() - suffix];
    if a_mid.is_empty() || b_mid.is_empty() {
        return;
    }
    let a_mid_off = a_off + prefix;
    let b_mid_off = b_off + prefix;

    if allow_anchors && a_mid.len() + b_mid.len() > 256 {
        let anchors = unique_line_anchors(a_mid, b_mid);
        if !anchors.is_empty() {
            let mut prev_a = 0usize;
            let mut prev_b = 0usize;
            for (ai, bi) in anchors {
                if ai > prev_a && bi > prev_b {
                    align_lines_gap(
                        &a_mid[prev_a..ai],
                        &b_mid[prev_b..bi],
                        a_mid_off + prev_a,
                        b_mid_off + prev_b,
                        out,
                        false,
                    );
                }
                out[a_mid_off + ai] = Some(b_mid_off + bi);
                prev_a = ai + 1;
                prev_b = bi + 1;
            }
            if prev_a < a_mid.len() && prev_b < b_mid.len() {
                align_lines_gap(
                    &a_mid[prev_a..],
                    &b_mid[prev_b..],
                    a_mid_off + prev_a,
                    b_mid_off + prev_b,
                    out,
                    false,
                );
            }
            return;
        }
    }

    myers_align_gap(a_mid, b_mid, a_mid_off, b_mid_off, out);
}

fn align_lines(a: &[&str], b: &[&str]) -> Vec<Option<usize>> {
    let mut out = vec![None; a.len()];
    align_lines_gap(a, b, 0, 0, &mut out, true);
    out
}

fn emit_three_way_region(
    b_slice: &[&str],
    o_slice: &[&str],
    t_slice: &[&str],
    base_line_start: usize,
    include_same: bool,
    hunks: &mut Vec<ThreeWayHunk>,
) {
    if b_slice.is_empty() && o_slice.is_empty() && t_slice.is_empty() {
        return;
    }
    let max_len = b_slice.len().max(o_slice.len()).max(t_slice.len());
    let ours_eq_base = o_slice == b_slice;
    let theirs_eq_base = t_slice == b_slice;
    let ours_eq_theirs = o_slice == t_slice;

    for i in 0..max_len {
        let b = b_slice.get(i).copied().unwrap_or("");
        let o = o_slice.get(i).copied().unwrap_or("");
        let t = t_slice.get(i).copied().unwrap_or("");

        let status = if ours_eq_base && theirs_eq_base {
            ThreeWayStatus::Same
        } else if !ours_eq_base && theirs_eq_base {
            ThreeWayStatus::OursModified
        } else if ours_eq_base && !theirs_eq_base {
            ThreeWayStatus::TheirsModified
        } else if ours_eq_theirs {
            ThreeWayStatus::OursModified
        } else if o == b && t == b {
            ThreeWayStatus::Same
        } else if o != b && t == b {
            ThreeWayStatus::OursModified
        } else if o == b && t != b {
            ThreeWayStatus::TheirsModified
        } else if o == t {
            ThreeWayStatus::OursModified
        } else {
            ThreeWayStatus::Conflict
        };

        if include_same || status != ThreeWayStatus::Same {
            hunks.push(ThreeWayHunk {
                line_number: base_line_start + i + 1,
                base: b.to_string(),
                ours: o.to_string(),
                theirs: t.to_string(),
                status,
            });
        }
    }
}

fn compute_three_way_diff_inner(
    base: &str,
    ours: &str,
    theirs: &str,
    include_same: bool,
) -> Vec<ThreeWayHunk> {
    let base_lines: Vec<&str> = base.lines().collect();
    let ours_lines: Vec<&str> = ours.lines().collect();
    let theirs_lines: Vec<&str> = theirs.lines().collect();

    let ours_match = align_lines(&base_lines, &ours_lines);
    let theirs_match = align_lines(&base_lines, &theirs_lines);

    let mut hunks = Vec::new();
    let mut b_prev = 0usize;
    let mut o_prev = 0usize;
    let mut t_prev = 0usize;

    for b_idx in 0..base_lines.len() {
        if let (Some(o_idx), Some(t_idx)) = (ours_match[b_idx], theirs_match[b_idx]) {
            emit_three_way_region(
                &base_lines[b_prev..b_idx],
                &ours_lines[o_prev..o_idx],
                &theirs_lines[t_prev..t_idx],
                b_prev,
                include_same,
                &mut hunks,
            );
            if include_same {
                let line = base_lines[b_idx];
                hunks.push(ThreeWayHunk {
                    line_number: b_idx + 1,
                    base: line.to_string(),
                    ours: line.to_string(),
                    theirs: line.to_string(),
                    status: ThreeWayStatus::Same,
                });
            }
            b_prev = b_idx + 1;
            o_prev = o_idx + 1;
            t_prev = t_idx + 1;
        }
    }

    emit_three_way_region(
        &base_lines[b_prev..],
        &ours_lines[o_prev..],
        &theirs_lines[t_prev..],
        b_prev,
        include_same,
        &mut hunks,
    );

    hunks
}

/// Computes a line-aligned 3-way diff between base, ours, and theirs (including `Same` lines).
#[cfg(test)]
pub fn compute_three_way_diff(base: &str, ours: &str, theirs: &str) -> Vec<ThreeWayHunk> {
    compute_three_way_diff_inner(base, ours, theirs, true)
}

/// Computes only changed (`status != Same`) hunks of a line-aligned 3-way diff,
/// avoiding allocations for unchanged lines in large files.
pub fn compute_three_way_diff_changed(base: &str, ours: &str, theirs: &str) -> Vec<ThreeWayHunk> {
    compute_three_way_diff_inner(base, ours, theirs, false)
}

/// Returns true when per-file sections should default to collapsed on initial load.
pub(crate) fn should_auto_collapse_diff3way(files: &[CachedDiffFile]) -> bool {
    if files.len() > AUTO_COLLAPSE_MAX_FILES {
        return true;
    }
    let total_hunks: usize = files.iter().map(|f| f.changed_hunks.len()).sum();
    total_hunks > AUTO_COLLAPSE_MAX_HUNKS
}

/// Flatten cached 3-way diff files into virtualized display rows while keeping
/// each hunk's global `DiffSteering` `hunk_idx` strictly invariant under collapse
/// and filename filtering.
pub(crate) fn build_diff3way_display_rows(
    files: &[CachedDiffFile],
    collapsed_files: &std::collections::HashSet<String>,
    filter_query: &str,
) -> Vec<Diff3WayDisplayRow> {
    let needle = filter_query.trim().to_ascii_lowercase();
    let mut rows = Vec::new();
    let mut hunk_offset = 0usize;

    for (file_ix, file) in files.iter().enumerate() {
        let file_hunk_base = hunk_offset;
        hunk_offset += file.changed_hunks.len();

        if !needle.is_empty() && !file.file_path.to_ascii_lowercase().contains(&needle) {
            continue;
        }

        let collapsed = collapsed_files.contains(&file.file_path);
        let conflict_count = file
            .changed_hunks
            .iter()
            .filter(|h| h.status == ThreeWayStatus::Conflict)
            .count();

        rows.push(Diff3WayDisplayRow::FileHeader {
            file_ix,
            file_path: file.file_path.clone(),
            changed_count: file.changed_hunks.len(),
            conflict_count,
            collapsed,
        });

        if !collapsed {
            if file.changed_hunks.is_empty() {
                rows.push(Diff3WayDisplayRow::EmptyFileNotice {
                    file_ix,
                    file_path: file.file_path.clone(),
                });
            } else {
                for local_hunk_ix in 0..file.changed_hunks.len() {
                    rows.push(Diff3WayDisplayRow::Hunk {
                        file_ix,
                        local_hunk_ix,
                        hunk_idx: file_hunk_base + local_hunk_ix,
                    });
                }
            }
        }
    }

    rows
}

fn diff3way_summary_label(
    files: &[CachedDiffFile],
    rows: &[Diff3WayDisplayRow],
    has_query: bool,
) -> String {
    let total_files = files.len();
    let total_hunks: usize = files.iter().map(|f| f.changed_hunks.len()).sum();
    let total_conflicts: usize = files
        .iter()
        .flat_map(|f| f.changed_hunks.iter())
        .filter(|h| h.status == ThreeWayStatus::Conflict)
        .count();
    let shown_files = rows
        .iter()
        .filter(|r| matches!(r, Diff3WayDisplayRow::FileHeader { .. }))
        .count();

    let file_part = if has_query {
        format!("{shown_files}/{total_files} files")
    } else if total_files == 1 {
        "1 file".to_string()
    } else {
        format!("{total_files} files")
    };
    let hunk_part = if total_hunks == 1 {
        "1 hunk".to_string()
    } else {
        format!("{total_hunks} hunks")
    };
    if total_conflicts > 0 {
        let conflict_word = if total_conflicts == 1 {
            "conflict"
        } else {
            "conflicts"
        };
        format!("{file_part} · {hunk_part} · {total_conflicts} {conflict_word}")
    } else {
        format!("{file_part} · {hunk_part}")
    }
}

/// Pure title + detail copy for the `Git > 3-Way Diff` empty state.
pub(super) fn diff3way_empty_copy(
    selected_branch: Option<&str>,
    base_branch: &str,
) -> (&'static str, String) {
    match selected_branch {
        Some(branch) => (
            "No 3-Way Differences",
            format!("Branch `{branch}` has no differences relative to base `{base_branch}`."),
        ),
        None => (
            "No 3-Way Differences",
            format!(
                "The working tree is clean relative to base `{base_branch}`.\nSelect a branch in the Branches tab to compare 3-way alignment."
            ),
        ),
    }
}

/// Pure title + detail copy for the `Git > 3-Way Diff` loading state.
pub(super) fn diff3way_loading_copy(theirs_ref: &str, base_ref: &str) -> (&'static str, String) {
    (
        "Loading 3-Way Diff…",
        format!("Computing 3-way alignment for {theirs_ref} ⟷ {base_ref}"),
    )
}

/// Select up to 3 local non-base branch targets for quick switching in `Git > 3-Way Diff`,
/// prioritizing the currently selected branch and unmerged branches.
pub(super) fn diff3way_quick_switch_branches(
    branches: Option<&[crate::vcs::BranchInfo]>,
    base_branch: &str,
    selected_branch: Option<&str>,
) -> Vec<String> {
    let mut out = Vec::new();
    let mut push_unique = |name: &str| {
        if out.len() < 3 && name != base_branch && !out.iter().any(|existing| existing == name) {
            out.push(name.to_string());
        }
    };
    if let Some(sel) = selected_branch {
        push_unique(sel);
    }
    if let Some(list) = branches {
        for b in list.iter().filter(|b| !b.merged) {
            push_unique(&b.name);
        }
        for b in list {
            push_unique(&b.name);
        }
    }
    out
}

impl Chamber {
    /// Rebuild flattened `diff3way_rows` from `cached_three_way_diff`,
    /// `diff3way_collapsed_files`, and `diff3way_filter_query`, resetting
    /// `diff3way_list` with uniform height hints for instant scrollbar sizing.
    pub(in crate::app) fn rebuild_diff3way_rows(&mut self) {
        let rows = {
            let guard = self.cached_three_way_diff.borrow();
            match guard.as_ref() {
                Some(cached) => build_diff3way_display_rows(
                    &cached.files,
                    &self.diff3way_collapsed_files,
                    &self.diff3way_filter_query,
                ),
                None => Vec::new(),
            }
        };
        self.diff3way_rows = Arc::new(rows);
        self.diff3way_list
            .reset_with_uniform_height(self.diff3way_rows.len(), px(DIFF3WAY_UNIFORM_ROW_HEIGHT_PX));
    }

    /// Clear cached 3-way diff state and virtualized rows together.
    pub(in crate::app) fn clear_three_way_diff_cache(&mut self) {
        *self.cached_three_way_diff.borrow_mut() = None;
        *self.cached_three_way_diff_loading_key.borrow_mut() = None;
        self.cached_three_way_diff_loading.set(false);
        self.diff3way_rows = Arc::new(Vec::new());
        self.diff3way_list.reset(0);
    }

    fn toggle_diff3way_file(&mut self, file_path: &str, row_ix: usize, cx: &mut Context<Self>) {
        if !self.diff3way_collapsed_files.remove(file_path) {
            self.diff3way_collapsed_files.insert(file_path.to_string());
        }
        self.rebuild_diff3way_rows();
        if !self.diff3way_rows.is_empty() {
            let reveal_ix = row_ix.min(self.diff3way_rows.len().saturating_sub(1));
            self.diff3way_list.scroll_to_reveal_item(reveal_ix);
        }
        cx.notify();
    }

    fn set_all_diff3way_files_collapsed(&mut self, collapsed: bool, cx: &mut Context<Self>) {
        if collapsed {
            let guard = self.cached_three_way_diff.borrow();
            if let Some(cached) = guard.as_ref() {
                for f in cached.files.iter() {
                    self.diff3way_collapsed_files.insert(f.file_path.clone());
                }
            }
        } else {
            self.diff3way_collapsed_files.clear();
        }
        self.rebuild_diff3way_rows();
        cx.notify();
    }

    /// Renders a single virtualized row of the 3-way diff inspector.
    fn render_diff3way_row(
        &self,
        row_ix: usize,
        cached_files: &[CachedDiffFile],
        mono_font: &gpui::SharedString,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let Some(row) = self.diff3way_rows.get(row_ix) else {
            return div().into_any_element();
        };

        match row {
            Diff3WayDisplayRow::FileHeader {
                file_ix,
                file_path,
                changed_count,
                conflict_count,
                collapsed,
            } => {
                let toggle_path = file_path.clone();
                let chevron = if *collapsed {
                    IconName::ChevronRight
                } else {
                    IconName::ChevronDown
                };
                h_flex()
                    .id(("diff3way-file-header", *file_ix))
                    .w_full()
                    .mt(if row_ix == 0 { px(0.0) } else { px(6.0) })
                    .px_2()
                    .py_1()
                    .rounded_md()
                    .bg(theme::glass_card())
                    .border_1()
                    .border_color(theme::hairline_border())
                    .justify_between()
                    .items_center()
                    .gap_2()
                    .cursor_pointer()
                    .hover(|s| s.bg(theme::bg_surface_raised()))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.toggle_diff3way_file(&toggle_path, row_ix, cx);
                    }))
                    .child(
                        h_flex()
                            .flex_1()
                            .min_w_0()
                            .gap_1p5()
                            .items_center()
                            .child(
                                Icon::new(chevron)
                                    .xsmall()
                                    .text_color(theme::text_muted()),
                            )
                            .child(
                                gpui::img(crate::symbols::file_icon_path(file_path))
                                    .size_3()
                                    .flex_none(),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_xs()
                                    .font_family(mono_font.clone())
                                    .font_weight(gpui::FontWeight::BOLD)
                                    .text_color(theme::accent())
                                    .child(file_path.clone()),
                            ),
                    )
                    .child(
                        h_flex()
                            .flex_none()
                            .items_center()
                            .gap_1p5()
                            .when(*conflict_count > 0, |r| {
                                let word = if *conflict_count == 1 {
                                    "conflict"
                                } else {
                                    "conflicts"
                                };
                                r.child(
                                    div()
                                        .px_1p5()
                                        .py_0p5()
                                        .rounded_sm()
                                        .bg(theme::git_deleted().opacity(0.16))
                                        .text_xs()
                                        .font_weight(gpui::FontWeight::BOLD)
                                        .text_color(theme::error())
                                        .child(format!("{conflict_count} {word}")),
                                )
                            })
                            .child(
                                div()
                                    .text_xs()
                                    .font_family(mono_font.clone())
                                    .text_color(theme::text_muted())
                                    .child(format!("{changed_count} diff hunks")),
                            ),
                    )
                    .into_any_element()
            }
            Diff3WayDisplayRow::EmptyFileNotice { file_ix, .. } => div()
                .id(("diff3way-empty-file", *file_ix))
                .w_full()
                .px_3()
                .py_1()
                .text_xs()
                .text_color(theme::text_muted())
                .child("No line-level changes (identical text or binary file).")
                .into_any_element(),
            Diff3WayDisplayRow::Hunk {
                file_ix,
                local_hunk_ix,
                hunk_idx,
            } => {
                let Some(cached_file) = cached_files.get(*file_ix) else {
                    return div().into_any_element();
                };
                let Some(hunk) = cached_file.changed_hunks.get(*local_hunk_ix) else {
                    return div().into_any_element();
                };

                let file_path = &cached_file.file_path;
                let hunk_idx = *hunk_idx;
                let is_staged = self.diff_steering.is_staged(hunk_idx);
                let is_rejected = self.diff_steering.is_rejected(hunk_idx);
                let hunk_comment = self.diff_steering.get_hunk_comment(hunk_idx).cloned();

                let bg_color = match hunk.status {
                    ThreeWayStatus::Same => theme::term_bg(),
                    ThreeWayStatus::OursModified => theme::info().opacity(0.10),
                    ThreeWayStatus::TheirsModified => theme::git_added().opacity(0.10),
                    ThreeWayStatus::Conflict => theme::git_deleted().opacity(0.15),
                };

                let base_str = if hunk.base.is_empty() { " " } else { hunk.base.as_str() };
                let ours_str = if hunk.ours.is_empty() { " " } else { hunk.ours.as_str() };
                let theirs_str = if hunk.theirs.is_empty() { " " } else { hunk.theirs.as_str() };

                let steer_controls = h_flex()
                    .w(px(90.0))
                    .flex_none()
                    .justify_end()
                    .items_center()
                    .gap_1()
                    .child(
                        widgets::chip_button(SharedString::from(format!("steer-stage-{hunk_idx}")))
                            .px_1p5()
                            .py_0p5()
                            .rounded_sm()
                            .when(is_staged, |b| {
                                b.bg(theme::success().opacity(0.25))
                                    .border_color(theme::success())
                                    .text_color(theme::success())
                            })
                            .when(!is_staged, |b| b.text_color(theme::text_muted()))
                            .child(Icon::new(IconName::Check).xsmall())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if this.diff_steering.is_staged(hunk_idx) {
                                    this.diff_steering.unstage_hunk(hunk_idx);
                                } else {
                                    this.diff_steering.stage_hunk(hunk_idx);
                                }
                                cx.notify();
                            })),
                    )
                    .child(
                        widgets::chip_button(SharedString::from(format!("steer-reject-{hunk_idx}")))
                            .px_1p5()
                            .py_0p5()
                            .rounded_sm()
                            .when(is_rejected, |b| {
                                b.bg(theme::error().opacity(0.25))
                                    .border_color(theme::error())
                                    .text_color(theme::error())
                            })
                            .when(!is_rejected, |b| b.text_color(theme::text_muted()))
                            .child(Icon::new(IconName::Close).xsmall())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if this.diff_steering.is_rejected(hunk_idx) {
                                    this.diff_steering.unstage_hunk(hunk_idx);
                                } else {
                                    this.diff_steering.reject_hunk(hunk_idx);
                                    this.diff_steering.set_hunk_comment(
                                        hunk_idx,
                                        "Revise or revert this hunk",
                                    );
                                }
                                this.diff3way_list.remeasure_items(row_ix..row_ix + 1);
                                cx.notify();
                            })),
                    );

                h_flex()
                    .id(("diff3way-hunk-row", hunk_idx))
                    .w_full()
                    .gap_2()
                    .px_2()
                    .py_0p5()
                    .rounded_sm()
                    .bg(bg_color)
                    .text_xs()
                    .font_family(mono_font.clone())
                    .child(
                        div()
                            .w(px(35.0))
                            .flex_none()
                            .text_color(theme::syntax_comment())
                            .child(hunk.line_number.to_string()),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_color(theme::text_muted())
                            .child(crate::syntax::highlight_code_line_element(
                                base_str,
                                Some(file_path),
                            )),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_color(theme::text())
                            .child(crate::syntax::highlight_code_line_element(
                                ours_str,
                                Some(file_path),
                            )),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_color(theme::text())
                            .child(crate::syntax::highlight_code_line_element(
                                theirs_str,
                                Some(file_path),
                            )),
                    )
                    .child(steer_controls)
                    .when_some(hunk_comment, |row, comment| {
                        row.child(
                            div()
                                .max_w(px(120.0))
                                .flex_none()
                                .truncate()
                                .text_color(theme::warning())
                                .child(comment),
                        )
                    })
                    .into_any_element()
            }
        }
    }

    /// Renders the 3-Way Visual Diff Inspector section (Capability #12).
    pub(super) fn git_diff_inspector_section(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let mono_font = cx.theme().mono_font_family.clone();
        let repo = crate::vcs::repo_root_of(&self.path);

        // Determine which files to inspect:
        // 1. If a branch is selected in Git view, inspect files changed in that branch relative to base.
        // 2. Otherwise if working tree has changes, inspect working tree vs base/HEAD.
        let base_branch = self.git_base_branch.as_str();
        let (base_ref, theirs_ref, files_to_check): (&str, &str, Vec<String>) =
            if let Some(ref branch) = self.git_selected_branch {
                let files = match &self.git_branch_diff {
                    Some(diffs) => diffs.iter().map(|d| d.path.clone()).collect(),
                    None => Vec::new(),
                };
                (base_branch, branch.as_str(), files)
            } else if let Some(ref diffs) = self.working_diff {
                let files = diffs.iter().map(|d| d.path.clone()).collect();
                (base_branch, "HEAD", files)
            } else {
                (base_branch, "HEAD", Vec::new())
            };

        let quick_branches = diff3way_quick_switch_branches(
            self.git_branches.as_deref(),
            base_branch,
            self.git_selected_branch.as_deref(),
        );
        let working_active = self.git_selected_branch.is_none();
        let target_refspec = format!("{base_ref}..{theirs_ref}");
        let chamber_for_ref_copy = cx.entity();
        let ref_copy_id = SharedString::from(format!("diff3way-copy-ref-{base_ref}-{theirs_ref}"));
        let target_bar = widgets::session_card()
            .id("diff3way-target-bar")
            .flex_row()
            .flex_none()
            .w_full()
            .flex_wrap()
            .justify_between()
            .items_center()
            .gap_2()
            .px_2()
            .py_1p5()
            .child(
                h_flex()
                    .items_center()
                    .gap_1p5()
                    .min_w_0()
                    .child(
                        div()
                            .flex_none()
                            .text_xs()
                            .text_color(theme::text_muted())
                            .child("Target"),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_xs()
                            .font_family(mono_font.clone())
                            .font_weight(gpui::FontWeight::BOLD)
                            .text_color(theme::accent())
                            .child(format!("{base_ref} ⟷ {theirs_ref}")),
                    )
                    .child(
                        div()
                            .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| {
                                cx.stop_propagation()
                            })
                            .child(
                                gpui_component::clipboard::Clipboard::new(ref_copy_id)
                                    .tooltip("Copy git ref range")
                                    .value(target_refspec)
                                    .on_copied(move |copied, _window, cx| {
                                        crate::sys::copy_to_system_clipboard(copied.as_ref());
                                        let _ = chamber_for_ref_copy.update(cx, |this, cx| {
                                            this.show_toast(
                                                ToastKind::Info,
                                                format!("Copied `{copied}` to clipboard"),
                                                Some(2),
                                                cx,
                                            );
                                        });
                                    }),
                            ),
                    ),
            )
            .child(
                h_flex()
                    .flex_wrap()
                    .items_center()
                    .gap_1()
                    .child(
                        widgets::chip_button("diff3way-target-working-btn")
                            .when(working_active, |b| {
                                b.bg(theme::accent_soft())
                                    .border_color(theme::accent().opacity(0.6))
                                    .text_color(theme::accent())
                            })
                            .child("Working Tree")
                            .on_click(cx.listener(|this, _, _, cx| {
                                if this.git_selected_branch.is_some() {
                                    this.git_branch_diff_seq =
                                        this.git_branch_diff_seq.wrapping_add(1);
                                    this.git_selected_branch = None;
                                    this.git_branch_diff = None;
                                    this.git_branch_diff_loading = false;
                                }
                                this.refresh_working_diff(cx);
                                cx.notify();
                            })),
                    )
                    .children(
                        quick_branches
                            .into_iter()
                            .enumerate()
                            .map(|(ix, branch_name)| {
                                let is_selected = self.git_selected_branch.as_deref()
                                    == Some(branch_name.as_str());
                                let branch_for_tip = branch_name.clone();
                                let branch_for_click = branch_name.clone();
                                widgets::chip_button(("diff3way-target-branch-btn", ix))
                                    .max_w(px(160.0))
                                    .when(is_selected, |b| {
                                        b.bg(theme::accent_soft())
                                            .border_color(theme::accent().opacity(0.6))
                                            .text_color(theme::accent())
                                    })
                                    .tooltip(move |window, cx| {
                                        Tooltip::new(format!("Compare {branch_for_tip}"))
                                            .build(window, cx)
                                    })
                                    .child(div().min_w_0().truncate().child(branch_name))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        if this.git_selected_branch.as_deref()
                                            != Some(branch_for_click.as_str())
                                        {
                                            this.select_branch(branch_for_click.clone(), cx);
                                            cx.notify();
                                        }
                                    }))
                            }),
                    )
                    .child(
                        widgets::chip_button("diff3way-target-branches-btn")
                            .child(Icon::new(IconName::ChevronRight).xsmall())
                            .child("Branches")
                            .child(widgets::kbd_hint("1"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.select_git_subtab(GitSubtab::Branches, cx);
                            })),
                    ),
            );

        if files_to_check.is_empty() {
            let (empty_title, empty_detail) =
                diff3way_empty_copy(self.git_selected_branch.as_deref(), base_branch);
            let show_browse_branches = self.git_selected_branch.is_none();
            return v_flex()
                .gap_2()
                .size_full()
                .child(target_bar)
                .child(
                    widgets::empty_state(Some(IconName::File), empty_title, empty_detail).when(
                        show_browse_branches,
                        |card| {
                            card.child(
                                widgets::chip_button("diff3way-browse-branches-btn")
                                    .mt_1()
                                    .bg(theme::accent_soft())
                                    .border_color(theme::accent().opacity(0.45))
                                    .text_color(theme::accent())
                                    .child(Icon::new(IconName::ChevronRight).xsmall())
                                    .child("Browse Branches")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.select_git_subtab(GitSubtab::Branches, cx);
                                    })),
                            )
                        },
                    ),
                )
                .into_any_element();
        }

        let cache_key = (
            repo.to_path_buf(),
            base_ref.to_string(),
            theirs_ref.to_string(),
            files_to_check.clone(),
        );
        let cached_hit = {
            let guard = self.cached_three_way_diff.borrow();
            guard
                .as_ref()
                .filter(|c| c.key == cache_key)
                .map(|c| (Arc::clone(&c.files), c.truncation.clone()))
        };

        let Some((cached_files, truncation)) = cached_hit else {
            let already_loading_this_key = self.cached_three_way_diff_loading.get()
                && self.cached_three_way_diff_loading_key.borrow().as_ref() == Some(&cache_key);
            if !already_loading_this_key {
                let seq = self.cached_three_way_diff_seq.get().wrapping_add(1);
                self.cached_three_way_diff_seq.set(seq);
                self.cached_three_way_diff_loading.set(true);
                *self.cached_three_way_diff_loading_key.borrow_mut() = Some(cache_key.clone());
                let repo_bg = repo.to_path_buf();
                let base_bg = base_ref.to_string();
                let theirs_bg = theirs_ref.to_string();
                let files_bg = files_to_check.clone();
                let key_bg = cache_key;
                cx.spawn(async move |this, cx| {
                    let (files, truncation) = cx
                        .background_executor()
                        .spawn(async move {
                            let total_files = files_bg.len();
                            let mut loaded_files =
                                Vec::with_capacity(total_files.min(MAX_3WAY_DIFF_FILES));
                            let mut total_lines = 0usize;
                            let mut hit_line_cap = false;

                            for file_path in files_bg.iter().take(MAX_3WAY_DIFF_FILES) {
                                let base_content =
                                    crate::vcs::show_file_at_ref(&repo_bg, &base_bg, file_path)
                                        .unwrap_or_default();
                                let ours_content =
                                    crate::sys::read_workspace_file(&repo_bg, file_path)
                                        .unwrap_or_default();
                                let theirs_content =
                                    crate::vcs::show_file_at_ref(&repo_bg, &theirs_bg, file_path)
                                        .unwrap_or_default();

                                let file_lines = base_content
                                    .lines()
                                    .count()
                                    .max(ours_content.lines().count())
                                    .max(theirs_content.lines().count());

                                if !loaded_files.is_empty()
                                    && total_lines.saturating_add(file_lines)
                                        > MAX_3WAY_DIFF_TOTAL_LINES
                                {
                                    hit_line_cap = true;
                                    break;
                                }
                                total_lines = total_lines.saturating_add(file_lines);

                                let changed_hunks = compute_three_way_diff_changed(
                                    &base_content,
                                    &ours_content,
                                    &theirs_content,
                                );
                                loaded_files.push(CachedDiffFile {
                                    file_path: file_path.clone(),
                                    changed_hunks,
                                });
                            }

                            let truncation = if loaded_files.len() < total_files {
                                Some(CachedDiffTruncation {
                                    shown_files: loaded_files.len(),
                                    total_files,
                                    total_lines,
                                    hit_line_cap,
                                })
                            } else {
                                None
                            };
                            (Arc::new(loaded_files), truncation)
                        })
                        .await;
                    let _ = this.update(cx, |this, cx| {
                        if this.cached_three_way_diff_seq.get() != seq {
                            return;
                        }
                        this.cached_three_way_diff_loading.set(false);
                        *this.cached_three_way_diff_loading_key.borrow_mut() = None;
                        let target_pair = (key_bg.1.clone(), key_bg.2.clone());
                        let auto_collapse_needed =
                            this.diff3way_auto_collapse_key.as_ref() != Some(&target_pair);
                        if auto_collapse_needed {
                            this.diff3way_auto_collapse_key = Some(target_pair);
                            this.diff3way_collapsed_files.clear();
                            if should_auto_collapse_diff3way(&files) {
                                for f in files.iter() {
                                    this.diff3way_collapsed_files.insert(f.file_path.clone());
                                }
                            }
                        }
                        *this.cached_three_way_diff.borrow_mut() = Some(CachedDiffInspector {
                            key: key_bg,
                            files,
                            truncation,
                        });
                        this.rebuild_diff3way_rows();
                        cx.notify();
                    });
                })
                .detach();
            }

            let (loading_title, loading_detail) = diff3way_loading_copy(theirs_ref, base_ref);
            return v_flex()
                .gap_2()
                .size_full()
                .child(target_bar)
                .child(widgets::empty_state(
                    Some(IconName::File),
                    loading_title,
                    loading_detail,
                ))
                .into_any_element();
        };

        let trimmed_query = self.diff3way_filter_query.trim().to_string();
        let has_query = !trimmed_query.is_empty();
        let summary_text = diff3way_summary_label(&cached_files, &self.diff3way_rows, has_query);
        let all_collapsed = !cached_files.is_empty()
            && cached_files
                .iter()
                .all(|f| self.diff3way_collapsed_files.contains(&f.file_path));
        let all_expanded = cached_files
            .iter()
            .all(|f| !self.diff3way_collapsed_files.contains(&f.file_path));

        let controls_bar = v_flex()
            .flex_none()
            .w_full()
            .gap_1p5()
            .child(
                h_flex()
                    .w_full()
                    .min_w_0()
                    .items_center()
                    .gap_1p5()
                    // Prevent clicks inside the filter input from bubbling up to `git-tab-panel`
                    // and stealing focus back to `this.git_focus`.
                    .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        Icon::new(IconName::Search)
                            .xsmall()
                            .text_color(theme::text_muted()),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(Input::new(&self.diff3way_filter_input).xsmall().w_full()),
                    )
                    .when(has_query, |row| {
                        row.child(
                            widgets::chip_button("diff3way-filter-clear")
                                .px_1p5()
                                .py_0p5()
                                .tooltip(|window, cx| {
                                    Tooltip::new("Clear file filter").build(window, cx)
                                })
                                .child(Icon::new(IconName::Close).xsmall())
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.diff3way_filter_input
                                        .update(cx, |s, cx| s.set_value("", window, cx));
                                    this.diff3way_filter_query.clear();
                                    this.rebuild_diff3way_rows();
                                    cx.notify();
                                })),
                        )
                    }),
            )
            .child(
                h_flex()
                    .w_full()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_xs()
                            .text_color(theme::text_muted())
                            .child(summary_text),
                    )
                    .child(
                        h_flex()
                            .flex_none()
                            .items_center()
                            .gap_1p5()
                            .child(
                                widgets::chip_button("diff3way-expand-all")
                                    .when(all_expanded, |b| b.opacity(0.5))
                                    .tooltip(|window, cx| {
                                        Tooltip::new("Expand all 3-way diff files")
                                            .build(window, cx)
                                    })
                                    .child(Icon::new(IconName::ChevronDown).xsmall())
                                    .child("Expand All")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.set_all_diff3way_files_collapsed(false, cx);
                                    })),
                            )
                            .child(
                                widgets::chip_button("diff3way-collapse-all")
                                    .when(all_collapsed, |b| b.opacity(0.5))
                                    .tooltip(|window, cx| {
                                        Tooltip::new("Collapse all 3-way diff files")
                                            .build(window, cx)
                                    })
                                    .child(Icon::new(IconName::ChevronUp).xsmall())
                                    .child("Collapse All")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.set_all_diff3way_files_collapsed(true, cx);
                                    })),
                            ),
                    ),
            );

        let truncation_banner = truncation.map(|t| {
            let reason = if t.hit_line_cap {
                format!("{} line cap", MAX_3WAY_DIFF_TOTAL_LINES)
            } else {
                format!("{} file cap", MAX_3WAY_DIFF_FILES)
            };
            h_flex()
                .id("diff3way-truncation-banner")
                .flex_none()
                .w_full()
                .items_center()
                .gap_1p5()
                .px_2p5()
                .py_1p5()
                .rounded_md()
                .bg(theme::warning().opacity(0.12))
                .border_1()
                .border_color(theme::warning().opacity(0.45))
                .text_xs()
                .text_color(theme::warning())
                .child(
                    Icon::new(IconName::TriangleAlert)
                        .xsmall()
                        .text_color(theme::warning()),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(format!(
                            "Showing {} of {} changed files ({reason} reached, {} lines loaded).",
                            t.shown_files, t.total_files, t.total_lines
                        )),
                )
        });

        let staged_count = self.diff_steering.staged_hunks().len();
        let rejected_count = self.diff_steering.rejected_hunks().len();
        let primary_file = files_to_check.first().cloned().unwrap_or_default();
        let default_steer_quark = super::super::default_roster_quark_id(&self.view.roster)
            .unwrap_or_else(|| "orchestrator".to_string());

        let steering_bar = (staged_count > 0 || rejected_count > 0).then(|| {
            let file_for_directive = primary_file.clone();
            let quark_for_directive = default_steer_quark.clone();
            let copy_directive_text = {
                let directive = self
                    .diff_steering
                    .dispatch_steering_directive(&default_steer_quark, &primary_file);
                let draft_msg = self.diff_steering.draft_commit_message(&format!(
                    "chore(steer): partial staging for {primary_file}"
                ));
                format!("{directive}\n{draft_msg}")
            };
            let chamber_for_steer_copy = cx.entity();
            h_flex()
                .flex_none()
                .w_full()
                .flex_wrap()
                .justify_between()
                .items_center()
                .gap_2()
                .px_2()
                .py_1()
                .rounded_md()
                .bg(theme::bg_elevated())
                .border_1()
                .border_color(theme::hairline_border())
                .text_xs()
                .child(
                    div()
                        .font_weight(gpui::FontWeight::BOLD)
                        .text_color(theme::accent())
                        .child(format!(
                            "Diff Steering Active: {} staged, {} rejected",
                            staged_count, rejected_count
                        )),
                )
                .child(
                    h_flex()
                        .gap_1p5()
                        .items_center()
                        .child(
                            div()
                                .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| {
                                    cx.stop_propagation()
                                })
                                .child(
                                    gpui_component::clipboard::Clipboard::new(
                                        "diff-steer-copy-directive",
                                    )
                                    .label("Copy")
                                    .tooltip("Copy steering directive to clipboard")
                                    .value(copy_directive_text)
                                    .on_copied(move |copied, _window, cx| {
                                        crate::sys::copy_to_system_clipboard(copied.as_ref());
                                        let _ = chamber_for_steer_copy.update(cx, |this, cx| {
                                            this.show_toast(
                                                ToastKind::Info,
                                                "Copied diff steering directive to clipboard",
                                                Some(2),
                                                cx,
                                            );
                                        });
                                    }),
                                ),
                        )
                        .child(
                            widgets::chip_button("diff-steer-dispatch-btn")
                                .px_2()
                                .py_0p5()
                                .rounded_sm()
                                .bg(theme::accent())
                                .border_color(theme::accent())
                                .text_color(theme::field_base())
                                .font_weight(gpui::FontWeight::BOLD)
                                .hover(|s| s.opacity(0.85))
                                .child("Dispatch Directive")
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    let directive = this.diff_steering.dispatch_steering_directive(
                                        &quark_for_directive,
                                        &file_for_directive,
                                    );
                                    let draft_msg = this.diff_steering.draft_commit_message(
                                        &format!(
                                            "chore(steer): partial staging for {file_for_directive}"
                                        ),
                                    );
                                    this.post_chat_message(
                                        Actor::Human,
                                        format!("{directive}\n{draft_msg}"),
                                        cx,
                                    );
                                })),
                        )
                        .child(
                            widgets::chip_button("diff-steer-clear-btn")
                                .rounded_sm()
                                .text_color(theme::text_muted())
                                .child("Clear")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.diff_steering.clear();
                                    cx.notify();
                                })),
                        ),
                )
        });

        let column_headers = h_flex()
            .flex_none()
            .w_full()
            .gap_2()
            .px_2()
            .py_1p5()
            .rounded_md()
            .bg(theme::glass_card())
            .border_1()
            .border_color(theme::hairline_border())
            .text_xs()
            .font_weight(gpui::FontWeight::BOLD)
            .child(
                div()
                    .w(px(35.0))
                    .flex_none()
                    .text_color(theme::syntax_comment())
                    .child("Line"),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(theme::syntax_comment())
                    .child(format!("Base ({base_ref})")),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(theme::syntax_type())
                    .child("Ours (Worktree)"),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(theme::syntax_literal())
                    .child(format!("Theirs ({theirs_ref})")),
            )
            .child(
                div()
                    .w(px(90.0))
                    .flex_none()
                    .text_right()
                    .text_color(theme::text_muted())
                    .child("Steer"),
            );

        let body: gpui::AnyElement = if self.diff3way_rows.is_empty() {
            if has_query {
                widgets::empty_state(
                    Some(IconName::Search),
                    "No matching files.",
                    format!("No changed files match \"{trimmed_query}\"."),
                )
                .child(
                    widgets::chip_button("diff3way-filter-reset")
                        .mt_1()
                        .child("Show All Files")
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.diff3way_filter_input
                                .update(cx, |s, cx| s.set_value("", window, cx));
                            this.diff3way_filter_query.clear();
                            this.rebuild_diff3way_rows();
                            cx.notify();
                        })),
                )
                .into_any_element()
            } else {
                let (empty_title, empty_detail) =
                    diff3way_empty_copy(self.git_selected_branch.as_deref(), base_branch);
                widgets::empty_state(Some(IconName::File), empty_title, empty_detail)
                    .into_any_element()
            }
        } else {
            let weak_view = cx.entity().downgrade();
            let list_files = Arc::clone(&cached_files);
            let list_font = mono_font;
            div()
                .flex_1()
                .min_h_0()
                .child(
                    gpui::list(self.diff3way_list.clone(), move |ix, _window, cx| {
                        match weak_view.upgrade() {
                            Some(view) => view.update(cx, |this, cx| {
                                this.render_diff3way_row(ix, &list_files, &list_font, cx)
                            }),
                            None => div().into_any_element(),
                        }
                    })
                    .size_full(),
                )
                .into_any_element()
        };

        v_flex()
            .size_full()
            .gap_2()
            .child(target_bar)
            .child(controls_bar)
            .when_some(truncation_banner, |col, b| col.child(b))
            .when_some(steering_bar, |col, bar| col.child(bar))
            .child(column_headers)
            .child(body)
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_compute_three_way_diff_clean_and_conflict() {
        let base = "line1\nline2\nline3";
        let ours = "line1\nline2_ours\nline3";
        let theirs = "line1\nline2_theirs\nline3";

        let hunks = compute_three_way_diff(base, ours, theirs);
        assert_eq!(hunks.len(), 3);
        assert_eq!(hunks[0].status, ThreeWayStatus::Same);
        assert_eq!(hunks[1].status, ThreeWayStatus::Conflict);
        assert_eq!(hunks[2].status, ThreeWayStatus::Same);
    }

    #[test]
    fn test_compute_three_way_diff_ours_only() {
        let base = "a\nb";
        let ours = "a_mod\nb";
        let theirs = "a\nb";

        let hunks = compute_three_way_diff(base, ours, theirs);
        assert_eq!(hunks[0].status, ThreeWayStatus::OursModified);
        assert_eq!(hunks[1].status, ThreeWayStatus::Same);
    }

    #[test]
    fn single_insertion_in_8000_line_file_yields_one_changed_hunk() {
        let lines: Vec<String> = (0..8_000).map(|i| format!("let line_{i} = {i};")).collect();
        let base = lines.join("\n");
        let mut ours_lines = lines.clone();
        ours_lines.insert(4_000, "// inserted line in ours".to_string());
        let ours = ours_lines.join("\n");

        let changed_ours = compute_three_way_diff_changed(&base, &ours, &base);
        assert_eq!(changed_ours.len(), 1);
        assert_eq!(changed_ours[0].status, ThreeWayStatus::OursModified);
        assert_eq!(changed_ours[0].ours, "// inserted line in ours");

        let changed_theirs = compute_three_way_diff_changed(&base, &base, &ours);
        assert_eq!(changed_theirs.len(), 1);
        assert_eq!(changed_theirs[0].status, ThreeWayStatus::TheirsModified);
        assert_eq!(changed_theirs[0].theirs, "// inserted line in ours");
    }

    #[test]
    fn multi_edit_8000_line_file_and_extreme_file_stay_fast_and_aligned() {
        let lines: Vec<String> = (0..8_000).map(|i| format!("fn item_{i}() {{}}")).collect();
        let base = lines.join("\n");
        let mut ours_lines = lines.clone();
        ours_lines[5] = "fn item_5_ours() {}".to_string();
        ours_lines.insert(4_000, "fn inserted_mid() {}".to_string());
        let mut theirs_lines = lines;
        theirs_lines[7_990] = "fn item_7990_theirs() {}".to_string();

        let changed = compute_three_way_diff_changed(
            &base,
            &ours_lines.join("\n"),
            &theirs_lines.join("\n"),
        );
        assert_eq!(changed.len(), 3);
        assert_eq!(changed[0].status, ThreeWayStatus::OursModified);
        assert_eq!(changed[1].status, ThreeWayStatus::OursModified);
        assert_eq!(changed[2].status, ThreeWayStatus::TheirsModified);

        // >20k-line file exercises bounded fallback safely without O(N^2) stall.
        let big: Vec<String> = (0..22_000).map(|i| format!("row_{i}")).collect();
        let big_base = big.join("\n");
        let mut big_ours = big;
        big_ours.insert(11_000, "inserted_in_22k".to_string());
        let big_changed = compute_three_way_diff_changed(&big_base, &big_ours.join("\n"), &big_base);
        assert_eq!(big_changed.len(), 1);
        assert_eq!(big_changed[0].ours, "inserted_in_22k");
    }

    #[test]
    fn build_diff3way_display_rows_preserves_hunk_indices_across_collapse_and_filter() {
        let mk_hunk = |line_number: usize, tag: &str, status: ThreeWayStatus| ThreeWayHunk {
            line_number,
            base: format!("b_{tag}"),
            ours: format!("o_{tag}"),
            theirs: format!("t_{tag}"),
            status,
        };
        let files = vec![
            CachedDiffFile {
                file_path: "crates/a.rs".into(),
                changed_hunks: vec![
                    mk_hunk(1, "a0", ThreeWayStatus::OursModified),
                    mk_hunk(2, "a1", ThreeWayStatus::Conflict),
                    mk_hunk(3, "a2", ThreeWayStatus::TheirsModified),
                ],
            },
            CachedDiffFile {
                file_path: "crates/b.rs".into(),
                changed_hunks: vec![
                    mk_hunk(10, "b0", ThreeWayStatus::OursModified),
                    mk_hunk(11, "b1", ThreeWayStatus::Conflict),
                ],
            },
            CachedDiffFile {
                file_path: "crates/empty.rs".into(),
                changed_hunks: Vec::new(),
            },
        ];

        // Unfiltered, all expanded -> global hunk indices 0,1,2 then 3,4.
        let collapsed = std::collections::HashSet::new();
        let all_rows = build_diff3way_display_rows(&files, &collapsed, "");
        let all_hunk_ixs: Vec<usize> = all_rows
            .iter()
            .filter_map(|r| match r {
                Diff3WayDisplayRow::Hunk { hunk_idx, .. } => Some(*hunk_idx),
                _ => None,
            })
            .collect();
        assert_eq!(all_hunk_ixs, vec![0, 1, 2, 3, 4]);
        assert!(matches!(
            all_rows.last(),
            Some(Diff3WayDisplayRow::EmptyFileNotice { file_ix: 2, .. })
        ));

        // Collapse `crates/a.rs` -> `crates/b.rs` hunks still retain global indices 3 and 4.
        let mut collapsed_a = std::collections::HashSet::new();
        collapsed_a.insert("crates/a.rs".to_string());
        let collapsed_rows = build_diff3way_display_rows(&files, &collapsed_a, "");
        let collapsed_hunk_ixs: Vec<(usize, usize)> = collapsed_rows
            .iter()
            .filter_map(|r| match r {
                Diff3WayDisplayRow::Hunk {
                    file_ix, hunk_idx, ..
                } => Some((*file_ix, *hunk_idx)),
                _ => None,
            })
            .collect();
        assert_eq!(collapsed_hunk_ixs, vec![(1, 3), (1, 4)]);

        // Filter to `b.rs` -> `crates/b.rs` hunks STILL retain global indices 3 and 4 for DiffSteering.
        let filtered_rows = build_diff3way_display_rows(&files, &collapsed, "B.RS");
        let filtered_hunk_ixs: Vec<usize> = filtered_rows
            .iter()
            .filter_map(|r| match r {
                Diff3WayDisplayRow::Hunk { hunk_idx, .. } => Some(*hunk_idx),
                _ => None,
            })
            .collect();
        assert_eq!(filtered_hunk_ixs, vec![3, 4]);

        let mut steering = super::super::diff_steering::DiffSteeringState::new();
        steering.stage_hunk(3);
        steering.reject_hunk(4);
        assert!(steering.is_staged(3));
        assert!(steering.is_rejected(4));
        assert!(!steering.is_staged(0));
    }

    #[test]
    fn should_auto_collapse_diff3way_triggers_above_file_or_hunk_thresholds() {
        let small = (0..3)
            .map(|i| CachedDiffFile {
                file_path: format!("f{i}.rs"),
                changed_hunks: vec![ThreeWayHunk {
                    line_number: 1,
                    base: "a".into(),
                    ours: "b".into(),
                    theirs: "a".into(),
                    status: ThreeWayStatus::OursModified,
                }],
            })
            .collect::<Vec<_>>();
        assert!(!should_auto_collapse_diff3way(&small));

        let four_files = (0..4)
            .map(|i| CachedDiffFile {
                file_path: format!("f{i}.rs"),
                changed_hunks: Vec::new(),
            })
            .collect::<Vec<_>>();
        assert!(should_auto_collapse_diff3way(&four_files));

        let many_hunks = vec![CachedDiffFile {
            file_path: "big.rs".into(),
            changed_hunks: (0..401)
                .map(|i| ThreeWayHunk {
                    line_number: i + 1,
                    base: "a".into(),
                    ours: "b".into(),
                    theirs: "a".into(),
                    status: ThreeWayStatus::OursModified,
                })
                .collect(),
        }];
        assert!(should_auto_collapse_diff3way(&many_hunks));
    }

    #[test]
    fn diff3way_empty_and_loading_copy_cover_working_tree_and_branch_states() {
        let (title_clean, detail_clean) = diff3way_empty_copy(None, "main");
        assert_eq!(title_clean, "No 3-Way Differences");
        assert!(detail_clean.contains("base `main`"));
        assert!(detail_clean.contains("Branches tab"));

        let (title_branch, detail_branch) = diff3way_empty_copy(Some("feat/ui"), "main");
        assert_eq!(title_branch, "No 3-Way Differences");
        assert!(detail_branch.contains("feat/ui"));
        assert!(detail_branch.contains("main"));

        let (loading_title, loading_detail) = diff3way_loading_copy("HEAD", "main");
        assert_eq!(loading_title, "Loading 3-Way Diff…");
        assert!(loading_detail.contains("HEAD ⟷ main"));
    }

    #[test]
    fn diff3way_quick_switch_branches_prioritizes_selected_and_unmerged_branches() {
        let branches = vec![
            crate::vcs::BranchInfo {
                name: "main".into(),
                head: "0000000".into(),
                is_current: true,
                merged: true,
            },
            crate::vcs::BranchInfo {
                name: "merged-topic".into(),
                head: "1111111".into(),
                is_current: false,
                merged: true,
            },
            crate::vcs::BranchInfo {
                name: "feat/unmerged-a".into(),
                head: "2222222".into(),
                is_current: false,
                merged: false,
            },
            crate::vcs::BranchInfo {
                name: "feat/unmerged-b".into(),
                head: "3333333".into(),
                is_current: false,
                merged: false,
            },
            crate::vcs::BranchInfo {
                name: "feat/unmerged-c".into(),
                head: "4444444".into(),
                is_current: false,
                merged: false,
            },
        ];
        assert_eq!(
            diff3way_quick_switch_branches(Some(&branches), "main", Some("merged-topic")),
            vec![
                "merged-topic".to_string(),
                "feat/unmerged-a".to_string(),
                "feat/unmerged-b".to_string(),
            ]
        );
        assert_eq!(
            diff3way_quick_switch_branches(None, "main", None),
            Vec::<String>::new()
        );
    }

    #[gpui::test]
    fn diff_inspector_native_empty_clipboard_kbd_and_card_primitives_render_cleanly(
        cx: &mut gpui::TestAppContext,
    ) {
        use gpui::{Context, Render, Window};

        struct DiffInspectorUiHarness;

        impl Render for DiffInspectorUiHarness {
            fn render(
                &mut self,
                _window: &mut Window,
                _cx: &mut Context<Self>,
            ) -> impl IntoElement {
                v_flex()
                    .w(px(520.0))
                    .h(px(360.0))
                    .gap_2()
                    .p_3()
                    .child(
                        widgets::session_card()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .px_2()
                            .py_1p5()
                            .child(
                                gpui_component::clipboard::Clipboard::new("diff3way-test-clip")
                                    .tooltip("Copy git ref range")
                                    .value("main..HEAD"),
                            )
                            .child(
                                widgets::chip_button("diff3way-test-branches")
                                    .child("Branches")
                                    .child(widgets::kbd_hint("1")),
                            ),
                    )
                    .child(widgets::empty_state(
                        Some(IconName::File),
                        "No 3-Way Differences",
                        "The working tree is clean relative to base `main`.",
                    ))
            }
        }

        let _guard = theme::lock_obsidian_theme();
        cx.update(gpui_component::init);

        let (_view, vcx) = cx.add_window_view(|_window, _cx| DiffInspectorUiHarness);
        vcx.refresh().expect("refresh DiffInspectorUiHarness");

        // Verify production wiring in diff_inspector.rs.
        assert!(diff_inspector_uses_ssot_primitives(include_str!(
            "diff_inspector.rs"
        )));
    }

    fn diff_inspector_uses_ssot_primitives(src: &str) -> bool {
        let prod = crate::app::widgets::prod_code_only(src);
        prod.contains("gpui_component::clipboard::Clipboard::new(")
            && prod.contains("widgets::session_card()")
            && prod.contains("widgets::kbd_hint(")
            && prod.contains("widgets::empty_state(")
    }

    #[test]
    fn diff_inspector_source_guard_ignores_comments_and_strings() {
        let fake = concat!(
            "// gpui_component::clipboard::Clipboard::new(\"id\")\n",
            "/* widgets::session_card() widgets::kbd_hint(\"k\", \"d\") */\n",
            "const NOTE: &str = \"widgets::empty_state(None, \\\"t\\\", \\\"b\\\")\";\n",
        );
        assert!(
            !diff_inspector_uses_ssot_primitives(fake),
            "comments and string literals must not satisfy SSOT wiring check"
        );

        let real = concat!(
            "fn demo() {\n",
            "    let _ = gpui_component::clipboard::Clipboard::new(\"id\");\n",
            "    let _ = widgets::session_card();\n",
            "    let _ = widgets::kbd_hint(\"k\", \"d\");\n",
            "    let _ = widgets::empty_state(None, \"t\", \"b\");\n",
            "}\n",
        );
        assert!(
            diff_inspector_uses_ssot_primitives(real),
            "real production calls must satisfy SSOT wiring check"
        );
    }
}
