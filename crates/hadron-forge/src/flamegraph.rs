//! Pure logic for the `flamegraph` tool family.
//! Analyzes folded stack traces, identifies CPU hotspots, and generates flamegraph SVG visualizations.

use std::collections::BTreeMap;
use std::fs;
use serde::{Deserialize, Serialize};

use crate::file::{resolve_jailed_path, resolve_jailed_path_for_write, ForgeError, Root};

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum FlamegraphAction {
    AnalyzeFolded,
    TopHotspots,
    RenderSvg,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct HotspotFrame {
    pub name: String,
    pub self_samples: u64,
    pub total_samples: u64,
    pub self_percentage: f64,
    pub total_percentage: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct FlamegraphReport {
    pub total_samples: u64,
    pub total_stacks: usize,
    pub top_hotspots: Vec<HotspotFrame>,
    pub svg_path: Option<String>,
    pub summary: String,
}

/// Parse folded stack format lines: `frame1;frame2;frame3 count`
pub fn parse_folded_stacks(input: &str) -> (BTreeMap<Vec<String>, u64>, u64) {
    let mut stacks = BTreeMap::new();
    let mut total_samples = 0;

    for line in input.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }

        if let Some((stack_str, count_str)) = trimmed.rsplit_once(' ') {
            if let Ok(count) = count_str.parse::<u64>() {
                let frames: Vec<String> = stack_str
                    .split(';')
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
                    .collect();
                if !frames.is_empty() {
                    *stacks.entry(frames).or_insert(0) += count;
                    total_samples += count;
                }
            }
        }
    }

    (stacks, total_samples)
}

/// Calculate top hotspot frames from folded stacks.
pub fn calculate_hotspots(
    stacks: &BTreeMap<Vec<String>, u64>,
    total_samples: u64,
    top_limit: usize,
) -> Vec<HotspotFrame> {
    if total_samples == 0 {
        return Vec::new();
    }

    let mut self_counts: BTreeMap<String, u64> = BTreeMap::new();
    let mut total_counts: BTreeMap<String, u64> = BTreeMap::new();

    for (frames, count) in stacks {
        if let Some(leaf) = frames.last() {
            *self_counts.entry(leaf.clone()).or_insert(0) += count;
        }

        let mut seen_in_stack = std::collections::HashSet::new();
        for frame in frames {
            if seen_in_stack.insert(frame) {
                *total_counts.entry(frame.clone()).or_insert(0) += count;
            }
        }
    }

    let mut hotspots = Vec::new();
    for (name, total) in total_counts {
        let self_s = *self_counts.get(&name).unwrap_or(&0);
        let self_pct = (self_s as f64 / total_samples as f64) * 100.0;
        let total_pct = (total as f64 / total_samples as f64) * 100.0;

        hotspots.push(HotspotFrame {
            name,
            self_samples: self_s,
            total_samples: total,
            self_percentage: self_pct,
            total_percentage: total_pct,
        });
    }

    // Sort by self percentage descending, then total percentage
    hotspots.sort_by(|a, b| {
        b.self_percentage
            .partial_cmp(&a.self_percentage)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| b.total_percentage.partial_cmp(&a.total_percentage).unwrap_or(std::cmp::Ordering::Equal))
    });

    hotspots.truncate(top_limit);
    hotspots
}

/// Escape XML special characters before embedding untrusted text in SVG elements.
fn escape_xml(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            _ => out.push(ch),
        }
    }
    out
}

/// Render lightweight standalone SVG flamegraph.
pub fn generate_flamegraph_svg(
    stacks: &BTreeMap<Vec<String>, u64>,
    total_samples: u64,
    title: &str,
) -> String {
    let width = 1200;
    let row_height = 20;
    let mut max_depth = 1;

    for frames in stacks.keys() {
        max_depth = max_depth.max(frames.len());
    }

    let height = (max_depth + 3) * row_height + 40;

    let mut svg = String::new();
    svg.push_str(&format!(
        "<svg version=\"1.1\" width=\"{}\" height=\"{}\" xmlns=\"http://www.w3.org/2000/svg\">\n",
        width, height
    ));
    svg.push_str("<style>\n");
    svg.push_str("  text { font-family: -apple-system, BlinkMacSystemFont, \"Segoe UI\", Roboto, sans-serif; font-size: 11px; fill: #111827; }\n");
    svg.push_str("  rect { stroke: #ffffff; stroke-width: 0.5; }\n");
    svg.push_str("  rect:hover { opacity: 0.8; cursor: pointer; }\n");
    svg.push_str("</style>\n");
    svg.push_str("<rect width=\"100%\" height=\"100%\" fill=\"#f9fafb\"/>\n");
    let escaped_title = escape_xml(title);
    svg.push_str(&format!(
        "<text x=\"20\" y=\"25\" font-weight=\"bold\" font-size=\"14px\">{} (Total Samples: {})</text>\n",
        escaped_title, total_samples
    ));

    // Simple flame visualizer
    let colors = ["#f87171", "#fb923c", "#fbbf24", "#34d399", "#60a5fa", "#a78bfa", "#f472b6"];
    let mut color_idx = 0;

    let mut x_offset = 20.0;
    let usable_width = (width - 40) as f64;

    for (frames, count) in stacks {
        let stack_width = (usable_width * (*count as f64 / total_samples.max(1) as f64)).max(2.0);
        for (depth, frame) in frames.iter().enumerate() {
            let y = height as f64 - ((depth + 2) * row_height) as f64;
            let color = colors[color_idx % colors.len()];
            color_idx += 1;

            let label = if stack_width > 40.0 {
                let max_chars = (stack_width / 7.0) as usize;
                if max_chars > 3 && frame.chars().count() > max_chars {
                    let prefix: String = frame.chars().take(max_chars - 1).collect();
                    format!("{prefix}…")
                } else {
                    frame.clone()
                }
            } else {
                String::new()
            };
            let escaped_frame = escape_xml(frame);
            let escaped_label = escape_xml(&label);

            svg.push_str(&format!(
                r#"<rect x="{x_offset:.1}" y="{y:.1}" width="{stack_width:.1}" height="{row_height}" fill="{color}"><title>{escaped_frame} ({count} samples)</title></rect>
<text x="{:.1}" y="{:.1}">{escaped_label}</text>
"#,
                x_offset + 3.0,
                y + 14.0
            ));
        }
        x_offset += stack_width;
    }

    svg.push_str("</svg>\n");
    svg
}

pub fn run_flamegraph(
    root: &Root,
    action: FlamegraphAction,
    folded_content: Option<&str>,
    folded_file: Option<&str>,
    output_svg_rel: Option<&str>,
    title: Option<&str>,
) -> Result<FlamegraphReport, ForgeError> {
    let content = match (folded_file, folded_content) {
        (Some(file), _) => {
            let abs_path = resolve_jailed_path(root, file)?;
            crate::file::read_bounded_text(&abs_path, crate::file::MAX_FORGE_FILE_BYTES)
                .map_err(|e| ForgeError::Io(format!("Failed reading folded stack file {file}: {e}")))?
        }
        (None, Some(text)) => text.to_string(),
        (None, None) => {
            return Err(ForgeError::Rejected(
                "Either folded_file or folded_content must be provided to flamegraph".to_string(),
            ))
        }
    };

    let (stacks, total_samples) = parse_folded_stacks(&content);
    let top_hotspots = calculate_hotspots(&stacks, total_samples, 10);

    let mut svg_path = None;
    if action == FlamegraphAction::RenderSvg || output_svg_rel.is_some() {
        let svg_title = title.unwrap_or("CPU Flamegraph Profile");
        let svg = generate_flamegraph_svg(&stacks, total_samples, svg_title);
        let target_rel = output_svg_rel.unwrap_or(".hadron/screenshots/flamegraph.svg");
        let abs_svg = resolve_jailed_path_for_write(root, target_rel)?;
        if let Some(parent) = abs_svg.parent() {
            fs::create_dir_all(parent).map_err(|e| ForgeError::Io(e.to_string()))?;
        }
        hadron_lattice::json_store::write_text_atomic(&abs_svg, &svg)
            .map_err(ForgeError::Io)?;
        svg_path = Some(target_rel.to_string());
    }

    let summary = format!(
        "Flamegraph Profile: {} total samples across {} unique stack traces. Top bottleneck: {}",
        total_samples,
        stacks.len(),
        top_hotspots.first().map(|h| format!("'{}' ({:.1}% self, {:.1}% total)", h.name, h.self_percentage, h.total_percentage)).unwrap_or_else(|| "None".to_string())
    );

    Ok(FlamegraphReport {
        total_samples,
        total_stacks: stacks.len(),
        top_hotspots,
        svg_path,
        summary,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_folded_and_calculate_hotspots() {
        let input = "main;render;rasterize 70\nmain;render;flush 30\nmain;idle 100\n";
        let (stacks, total) = parse_folded_stacks(input);
        assert_eq!(total, 200);
        assert_eq!(stacks.len(), 3);

        let hotspots = calculate_hotspots(&stacks, total, 5);
        assert_eq!(hotspots[0].name, "idle");
        assert_eq!(hotspots[0].self_samples, 100);
        assert_eq!(hotspots[0].self_percentage, 50.0);

        assert_eq!(hotspots[1].name, "rasterize");
        assert_eq!(hotspots[1].self_samples, 70);
        assert_eq!(hotspots[1].self_percentage, 35.0);
    }

    #[test]
    fn run_flamegraph_renders_svg_atomically_without_stray_tmp() {
        let dir = tempfile::tempdir().unwrap();
        let root = Root::new(dir.path());

        let report = run_flamegraph(
            &root,
            FlamegraphAction::RenderSvg,
            Some("main;work 10\n"),
            None,
            Some(".hadron/screenshots/cpu.svg"),
            Some("Test Profile"),
        )
        .unwrap();

        assert_eq!(report.svg_path.as_deref(), Some(".hadron/screenshots/cpu.svg"));
        let svg_path = dir.path().join(".hadron/screenshots/cpu.svg");
        assert!(fs::read_to_string(&svg_path).unwrap().contains("Test Profile"));
        let has_tmp = fs::read_dir(svg_path.parent().unwrap())
            .unwrap()
            .flatten()
            .any(|e| e.path().extension().and_then(|s| s.to_str()) == Some("tmp"));
        assert!(!has_tmp, "no .tmp files should remain after flamegraph render");
    }

    #[test]
    fn generate_flamegraph_svg_truncates_utf8_safely_and_escapes_xml() {
        let mut stacks = BTreeMap::new();
        // Narrow bar (~58px -> max_chars == 8) with multi-byte UTF-8 and XML metacharacters.
        stacks.insert(vec!["main".to_string()], 95);
        stacks.insert(
            vec!["<script>alert('x\"&éééééééééé')</script>".to_string()],
            5,
        );
        let svg = generate_flamegraph_svg(&stacks, 100, "CPU <script>&\"' Profile");

        assert!(svg.contains("CPU &lt;script&gt;&amp;&quot;&apos; Profile"));
        assert!(svg.contains("&lt;script&gt;alert(&apos;x&quot;&amp;éééééééééé&apos;)&lt;/script&gt;"));
        assert!(!svg.contains("<script>"), "raw XML tags must be escaped in SVG output");
        assert!(svg.contains("…"), "long UTF-8 frame label should be truncated with ellipsis");
    }

    #[test]
    fn run_flamegraph_allows_reading_readonly_external_root_but_blocks_svg_write() {
        let ext_dir = tempfile::tempdir().unwrap();
        let folded = ext_dir.path().join("stacks.folded");
        fs::write(&folded, "main;work 42\n").unwrap();
        let out_svg = ext_dir.path().join("out.svg");

        let repo = tempfile::tempdir().unwrap();
        let ext = crate::file::ExternalRoot::new(ext_dir.path(), crate::file::ExternalAccess::ReadOnly).unwrap();
        let root = Root::new(repo.path()).allowing(ext);

        // Reading folded file from ReadOnly external root works.
        let report = run_flamegraph(
            &root,
            FlamegraphAction::TopHotspots,
            None,
            Some(folded.to_str().unwrap()),
            None,
            None,
        )
        .unwrap();
        assert_eq!(report.total_samples, 42);

        // Writing SVG into ReadOnly external root is blocked.
        let err = run_flamegraph(
            &root,
            FlamegraphAction::RenderSvg,
            Some("main;work 42\n"),
            None,
            Some(out_svg.to_str().unwrap()),
            None,
        )
        .unwrap_err();
        assert_eq!(err, ForgeError::OutsideRoot);
        assert!(!out_svg.exists());
    }
}
