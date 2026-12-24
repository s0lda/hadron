//! Markdown extension plugin for rendering ```mermaid blocks, badge pills, and images.

#[cfg(feature = "gui")]
use super::render::MermaidCard;
#[cfg(feature = "gui")]
use gpui::{
    div, prelude::FluentBuilder as _, px, App, ElementId, FontWeight, InteractiveElement as _, IntoElement,
    ParentElement as _, SharedString, StatefulInteractiveElement as _, Styled as _, Window,
};
#[cfg(feature = "gui")]
use gpui_component::text::{
    MarkdownExtensions, MarkdownNode, MarkdownParseContext, MarkdownPlugin, markdown_ast,
};
#[cfg(feature = "gui")]
use std::hash::{Hash, Hasher};

#[cfg(feature = "gui")]
#[derive(Clone, Debug, PartialEq)]
pub struct MermaidBlockData {
    pub source: String,
}

/// A MarkdownPlugin that intercepts ```mermaid fenced code blocks
/// and renders them using the native GPUI `MermaidCard`.
#[cfg(feature = "gui")]
#[derive(Clone, Default)]
pub struct MermaidPlugin;

#[cfg(feature = "gui")]
impl MarkdownPlugin for MermaidPlugin {
    fn is_block(&self) -> bool {
        true
    }

    fn name(&self) -> &str {
        "mermaid"
    }

    fn parse(&self, node: &markdown_ast::Node, cx: &MarkdownParseContext<'_>) -> Option<MarkdownNode> {
        if let markdown_ast::Node::Code(code) = node {
            if let Some(lang) = &code.lang {
                if lang.trim().eq_ignore_ascii_case("mermaid") {
                    let source = code.value.clone();
                    return Some(
                        MarkdownNode::new("mermaid", MermaidBlockData {
                            source: source.clone(),
                        })
                        .text(source.clone())
                        .markdown(cx.node_source(node).unwrap_or_default()),
                    );
                }
            }
        }
        None
    }

    fn render(&self, node: &MarkdownNode, _window: &mut Window, _cx: &mut App) -> impl IntoElement {
        if let Some(data) = node.data::<MermaidBlockData>() {
            MermaidCard::new(data.source.clone()).into_any_element()
        } else {
            MermaidCard::new(node.as_text().to_string()).into_any_element()
        }
    }
}

pub use super::format_html_wrappers;

/// Structured data for a single badge / pill item.
#[derive(Clone, Debug, PartialEq)]
pub struct BadgeItem {
    pub label: String,
    pub status: String,
    pub color_name: String,
    pub link_url: Option<String>,
}

/// Decodes percent-encoded characters and shields.io formatting in URLs.
pub fn urlencoding_decode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '%' {
            let h1 = chars.next();
            let h2 = chars.next();
            if let (Some(c1), Some(c2)) = (h1, h2) {
                let hex_str = format!("{c1}{c2}");
                if let Ok(byte) = u8::from_str_radix(&hex_str, 16) {
                    out.push(byte as char);
                    continue;
                }
                out.push('%');
                out.push(c1);
                out.push(c2);
            } else {
                out.push('%');
                if let Some(c1) = h1 {
                    out.push(c1);
                }
            }
        } else if c == '+' {
            out.push(' ');
        } else {
            out.push(c);
        }
    }
    out
}

/// Parses shields.io, badgen.net, or raster badge URLs into structured badge items.
pub fn parse_shield_badge(url: &str) -> Option<BadgeItem> {
    let trimmed = url.trim();
    if trimmed.contains("shields.io/badge/") || trimmed.contains("raster.shields.io/badge/") {
        let badge_path = if let Some(idx) = trimmed.find("/badge/") {
            &trimmed[idx + 7..]
        } else {
            return None;
        };
        // Remove query parameters if any
        let clean_path = badge_path.split('?').next().unwrap_or(badge_path);
        // Strip extensions like .svg, .png, .json
        let clean_path = clean_path
            .strip_suffix(".svg")
            .or_else(|| clean_path.strip_suffix(".png"))
            .or_else(|| clean_path.strip_suffix(".json"))
            .unwrap_or(clean_path);

        // In shields.io syntax:
        // `--` represents an escaped dash `-`
        // `_` represents a space ` `
        // Format is: <label>-<status>-<color>
        let placeholder = clean_path.replace("--", "\x01");
        let parts: Vec<&str> = placeholder.split('-').collect();
        if parts.len() >= 3 {
            let label_raw = parts[0];
            let status_raw = parts[1..parts.len() - 1].join("-");
            let color_raw = parts[parts.len() - 1];

            let unescape = |s: &str| -> String {
                let with_dashes = s.replace('\x01', "-");
                let with_spaces = with_dashes.replace('_', " ");
                let decoded = urlencoding_decode(&with_spaces);
                decoded.trim().to_string()
            };

            let label = unescape(label_raw);
            let status = unescape(&status_raw);
            let color = color_raw.replace('\x01', "-").trim().to_string();

            if !label.is_empty() && !status.is_empty() {
                return Some(BadgeItem {
                    label,
                    status,
                    color_name: color,
                    link_url: None,
                });
            }
        } else if parts.len() == 2 {
            let status = parts[0].replace('\x01', "-").replace('_', " ");
            let color = parts[1].replace('\x01', "-").trim().to_string();
            return Some(BadgeItem {
                label: String::new(),
                status: urlencoding_decode(&status).trim().to_string(),
                color_name: color,
                link_url: None,
            });
        }
    } else if trimmed.contains("shields.io/static/v1") {
        let query = trimmed.split('?').nth(1)?;
        let mut label = String::new();
        let mut message = String::new();
        let mut color = "blue".to_string();
        for pair in query.split('&') {
            if let Some((k, v)) = pair.split_once('=') {
                match k.to_ascii_lowercase().as_str() {
                    "label" => label = urlencoding_decode(v),
                    "message" => message = urlencoding_decode(v),
                    "color" => color = urlencoding_decode(v),
                    _ => {}
                }
            }
        }
        if !label.is_empty() || !message.is_empty() {
            return Some(BadgeItem {
                label,
                status: message,
                color_name: color,
                link_url: None,
            });
        }
    } else if trimmed.contains("badgen.net/badge/") {
        let badge_path = trimmed.split("/badge/").nth(1)?;
        let clean_path = badge_path.split('?').next().unwrap_or(badge_path);
        let parts: Vec<&str> = clean_path.split('/').collect();
        if parts.len() >= 3 {
            let label = urlencoding_decode(parts[0]).replace('_', " ");
            let status = urlencoding_decode(parts[1]).replace('_', " ");
            let color = parts[2].to_string();
            return Some(BadgeItem {
                label,
                status,
                color_name: color,
                link_url: None,
            });
        }
    }
    None
}

/// Resolves a badge color name or hex into GPUI `Hsla` and high-contrast text color.
#[cfg(feature = "gui")]
pub fn badge_color(color_name: &str) -> (gpui::Hsla, gpui::Rgba) {
    let lower = color_name.to_ascii_lowercase();
    let lower = lower.trim_end_matches(".svg").trim_end_matches(".png");
    match lower {
        "blue" | "informational" => (gpui::hsla(217.0 / 360.0, 0.91, 0.60, 1.0), gpui::rgb(0xffffff)),
        "brightgreen" | "success" => (gpui::hsla(142.0 / 360.0, 0.71, 0.45, 1.0), gpui::rgb(0xffffff)),
        "green" => (gpui::hsla(142.0 / 360.0, 0.65, 0.40, 1.0), gpui::rgb(0xffffff)),
        "yellowgreen" => (gpui::hsla(84.0 / 360.0, 0.70, 0.45, 1.0), gpui::rgb(0xffffff)),
        "yellow" | "warning" => (gpui::hsla(48.0 / 360.0, 0.96, 0.53, 1.0), gpui::rgb(0x1e293b)),
        "orange" => (gpui::hsla(25.0 / 360.0, 0.95, 0.53, 1.0), gpui::rgb(0xffffff)),
        "red" | "critical" | "danger" | "error" => (gpui::hsla(0.0 / 360.0, 0.84, 0.60, 1.0), gpui::rgb(0xffffff)),
        "purple" | "blueviolet" => (gpui::hsla(271.0 / 360.0, 0.91, 0.65, 1.0), gpui::rgb(0xffffff)),
        "pink" | "ff69b4" => (gpui::hsla(330.0 / 360.0, 0.81, 0.60, 1.0), gpui::rgb(0xffffff)),
        "teal" | "cyan" => (gpui::hsla(189.0 / 360.0, 0.94, 0.43, 1.0), gpui::rgb(0xffffff)),
        "gray" | "grey" | "lightgrey" | "inactive" => (gpui::hsla(215.0 / 360.0, 0.16, 0.47, 1.0), gpui::rgb(0xffffff)),
        hex => {
            let clean_hex = hex.trim_start_matches('#');
            if clean_hex.len() == 6 {
                if let Ok(num) = u32::from_str_radix(clean_hex, 16) {
                    return (gpui::rgba(num).into(), gpui::rgb(0xffffff));
                }
            }
            (gpui::hsla(217.0 / 360.0, 0.91, 0.60, 1.0), gpui::rgb(0xffffff))
        }
    }
}

#[cfg(feature = "gui")]
#[derive(Clone, Debug, PartialEq)]
pub struct BadgeRowData {
    pub badges: Vec<BadgeItem>,
}

#[cfg(feature = "gui")]
fn badge_pill_element_hash(source_range: Option<&std::ops::Range<usize>>, idx: usize) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    source_range.hash(&mut hasher);
    idx.hash(&mut hasher);
    hasher.finish()
}

/// A MarkdownPlugin that intercepts rows of badges/shields and renders them as native styled GPUI pills.
#[cfg(feature = "gui")]
#[derive(Clone, Default)]
pub struct BadgePlugin;

#[cfg(feature = "gui")]
impl MarkdownPlugin for BadgePlugin {
    fn is_block(&self) -> bool {
        true
    }

    fn name(&self) -> &str {
        "badge-row"
    }

    fn parse(&self, node: &markdown_ast::Node, cx: &MarkdownParseContext<'_>) -> Option<MarkdownNode> {
        match node {
            markdown_ast::Node::Paragraph(p) => {
                let mut badges = Vec::new();
                for child in &p.children {
                    match child {
                        markdown_ast::Node::Link(link) => {
                            for link_child in &link.children {
                                if let markdown_ast::Node::Image(img) = link_child {
                                    if let Some(mut badge) = parse_shield_badge(&img.url) {
                                        badge.link_url = Some(link.url.clone());
                                        badges.push(badge);
                                    }
                                }
                            }
                        }
                        markdown_ast::Node::Image(img) => {
                            if let Some(badge) = parse_shield_badge(&img.url) {
                                badges.push(badge);
                            }
                        }
                        _ => {}
                    }
                }
                if !badges.is_empty() {
                    return Some(
                        MarkdownNode::new("badge-row", BadgeRowData { badges })
                            .markdown(cx.node_source(node).unwrap_or_default()),
                    );
                }
            }
            markdown_ast::Node::Link(link) => {
                for link_child in &link.children {
                    if let markdown_ast::Node::Image(img) = link_child {
                        if let Some(mut badge) = parse_shield_badge(&img.url) {
                            badge.link_url = Some(link.url.clone());
                            return Some(
                                MarkdownNode::new("badge-row", BadgeRowData {
                                    badges: vec![badge],
                                })
                                .markdown(cx.node_source(node).unwrap_or_default()),
                            );
                        }
                    }
                }
            }
            markdown_ast::Node::Image(img) => {
                if let Some(badge) = parse_shield_badge(&img.url) {
                    return Some(
                        MarkdownNode::new("badge-row", BadgeRowData {
                            badges: vec![badge],
                        })
                        .markdown(cx.node_source(node).unwrap_or_default()),
                    );
                }
            }
            _ => {}
        }
        None
    }

    fn render(&self, node: &MarkdownNode, _window: &mut Window, _cx: &mut App) -> impl IntoElement {
        let Some(data) = node.data::<BadgeRowData>() else {
            return div().into_any_element();
        };

        let mut row = gpui_component::h_flex()
            .gap_2()
            .flex_wrap()
            .my_2()
            .items_center();

        let source_range = node.source_range();
        for (idx, badge) in data.badges.iter().enumerate() {
            let (bg_color, text_color) = badge_color(&badge.color_name);
            let link_url = badge.link_url.clone();
            let tooltip_text = link_url
                .clone()
                .unwrap_or_else(|| format!("{}: {}", badge.label, badge.status));
            let pill_hash = badge_pill_element_hash(source_range.as_ref(), idx);

            let pill = div()
                .id(ElementId::NamedInteger("badge-pill".into(), pill_hash))
                .debug_selector(move || format!("badge-pill-{pill_hash}"))
                .flex()
                .items_center()
                .rounded(px(4.0))
                .border_1()
                .border_color(crate::theme::border())
                .overflow_hidden()
                .text_xs()
                .font_weight(FontWeight::MEDIUM)
                .cursor_pointer()
                .tooltip(move |window, cx| {
                    gpui_component::tooltip::Tooltip::new(SharedString::from(tooltip_text.clone()))
                        .build(window, cx)
                })
                .when_some(link_url, |this, url| {
                    this.on_click(move |_, window, cx| {
                        gpui_base::TextSelection::end(window, cx);
                        cx.stop_propagation();
                        if let Some(target) = resolve_safe_badge_link_target(
                            &url,
                            crate::app::active_workspace_repo_root().as_deref(),
                        ) {
                            cx.background_executor()
                                .spawn(async move {
                                    crate::sys::open_path_or_url(&target);
                                })
                                .detach();
                        }
                    })
                })
                .when(!badge.label.is_empty(), |this| {
                    this.child(
                        div()
                            .px_2()
                            .py(px(2.0))
                            .bg(crate::theme::bg_surface())
                            .text_color(crate::theme::text())
                            .child(badge.label.clone()),
                    )
                })
                .child(
                    div()
                        .px_2()
                        .py(px(2.0))
                        .bg(bg_color)
                        .text_color(text_color)
                        .child(badge.status.clone()),
                );

            row = row.child(pill);
        }

        row.into_any_element()
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct ImageBlockData {
    pub url: String,
    pub alt: Option<String>,
    pub title: Option<String>,
    pub width: Option<f32>,
    pub height: Option<f32>,
}

/// Parses HTML `<img>` elements into structured image data.
pub fn parse_html_img(html: &str) -> Option<ImageBlockData> {
    let trimmed = html.trim();
    if !trimmed.contains("<img") {
        return None;
    }
    let extract_attr = |attr_name: &str| -> Option<String> {
        let pattern = format!("{attr_name}=\"");
        if let Some(start) = trimmed.find(&pattern) {
            let after = &trimmed[start + pattern.len()..];
            if let Some(end) = after.find('"') {
                return Some(after[..end].to_string());
            }
        }
        let pattern_single = format!("{attr_name}='");
        if let Some(start) = trimmed.find(&pattern_single) {
            let after = &trimmed[start + pattern_single.len()..];
            if let Some(end) = after.find('\'') {
                return Some(after[..end].to_string());
            }
        }
        None
    };

    let src = extract_attr("src")?;
    let alt = extract_attr("alt");
    let title = extract_attr("title");
    let width = extract_attr("width").and_then(|w| w.parse::<f32>().ok());
    let height = extract_attr("height").and_then(|h| h.parse::<f32>().ok());

    Some(ImageBlockData {
        url: src,
        alt,
        title,
        width,
        height,
    })
}

/// Formats a byte size into human readable string.
pub fn format_bytes(bytes: u64) -> String {
    if bytes >= 1024 * 1024 {
        format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
    } else if bytes >= 1024 {
        format!("{:.0} KB", bytes as f64 / 1024.0)
    } else {
        format!("{bytes} B")
    }
}

/// Maximum prefix bytes read from disk when probing raster image headers (`PNG`/`GIF`/`WebP`/`JPEG`).
const MAX_IMAGE_HEADER_PROBE_BYTES: usize = 64 * 1024;
/// Upper bound on cached off-thread `ImageCard` metadata entries to bound process memory.
const MAX_IMAGE_META_CACHE_ENTRIES: usize = 512;

/// Cached raster image metadata probed strictly off the GPUI render thread.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ImageMeta {
    pub dimensions: Option<(u32, u32)>,
    pub byte_len: Option<u64>,
}

/// Non-blocking cache lookup state for `ImageCard::render`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ImageMetaLookup {
    /// Metadata is already cached in memory.
    Ready(ImageMeta),
    /// A background probe is already in flight for this path.
    Loading,
    /// Cache miss — caller should spawn a single off-thread probe and call [`store_image_meta`].
    NeedProbe,
}

#[derive(Clone, Copy, Debug)]
enum ImageMetaCacheEntry {
    Loading,
    Ready(ImageMeta),
}

fn image_meta_cache(
) -> &'static std::sync::Mutex<std::collections::HashMap<std::path::PathBuf, ImageMetaCacheEntry>>
{
    static CACHE: std::sync::OnceLock<
        std::sync::Mutex<std::collections::HashMap<std::path::PathBuf, ImageMetaCacheEntry>>,
    > = std::sync::OnceLock::new();
    CACHE.get_or_init(|| std::sync::Mutex::new(std::collections::HashMap::new()))
}

/// Non-blocking O(1) lookup for `ImageCard::render` (zero filesystem I/O).
///
/// On first miss, marks `path` as `Loading` and returns [`ImageMetaLookup::NeedProbe`] so only
/// a single background task probes each image path.
pub fn lookup_or_mark_image_meta_loading(path: &std::path::Path) -> ImageMetaLookup {
    let mut guard = image_meta_cache()
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    match guard.get(path) {
        Some(ImageMetaCacheEntry::Ready(meta)) => ImageMetaLookup::Ready(*meta),
        Some(ImageMetaCacheEntry::Loading) => ImageMetaLookup::Loading,
        None => {
            if guard.len() >= MAX_IMAGE_META_CACHE_ENTRIES {
                guard.clear();
            }
            guard.insert(path.to_path_buf(), ImageMetaCacheEntry::Loading);
            ImageMetaLookup::NeedProbe
        }
    }
}

/// Store the completed off-thread image metadata probe result into the in-memory cache.
pub fn store_image_meta(path: std::path::PathBuf, meta: ImageMeta) {
    let mut guard = image_meta_cache()
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    if guard.len() >= MAX_IMAGE_META_CACHE_ENTRIES && !guard.contains_key(&path) {
        guard.clear();
    }
    guard.insert(path, ImageMetaCacheEntry::Ready(meta));
}

/// Probes image format dimensions and byte size using a bounded 64 KiB header read (never
/// loading full multi-megabyte files into memory). Intended strictly for off-thread callers.
pub fn probe_image_meta(path: &std::path::Path) -> (Option<(u32, u32)>, Option<u64>) {
    use std::io::Read as _;

    let Ok(mut file) = std::fs::File::open(path) else {
        return (None, None);
    };
    let file_size = file.metadata().map(|m| m.len()).ok();
    let mut buf = vec![0u8; MAX_IMAGE_HEADER_PROBE_BYTES];
    let mut filled = 0usize;
    while filled < buf.len() {
        match file.read(&mut buf[filled..]) {
            Ok(0) => break,
            Ok(n) => filled += n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => break,
        }
    }
    let dims = probe_image_dimensions_from_bytes(&buf[..filled]);
    (dims, file_size)
}

/// Probes image dimensions from raw file bytes for PNG, JPEG, GIF, and WebP formats.
///
/// Delegates to SSOT [`crate::workspace_io::probe_raster_dimensions`].
pub fn probe_image_dimensions_from_bytes(data: &[u8]) -> Option<(u32, u32)> {
    crate::workspace_io::probe_raster_dimensions(data)
}

/// Pure lexical validator for a workspace-relative path (zero filesystem I/O — safe on GPUI render thread).
///
/// Rejects empty strings, NUL bytes, backslashes, URL schemes (`http://`, `file:`, `data:`,
/// `blob:`, `javascript:`), percent-encoded dots/slashes (`%2e`, `%2f`, `%5c`), Windows drive
/// prefixes (`C:...`), leading `/`, and any non-`Component::Normal` path segments (`..`, root).
pub(crate) fn parse_jailed_relative_workspace_path(raw_uri: &str) -> Option<std::path::PathBuf> {
    let trimmed = raw_uri.trim();
    if trimmed.is_empty() || trimmed.contains('\0') || trimmed.contains('\\') {
        return None;
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower.contains("://")
        || lower.starts_with("data:")
        || lower.starts_with("blob:")
        || lower.starts_with("file:")
        || lower.starts_with("javascript:")
        || lower.contains("%2e")
        || lower.contains("%2f")
        || lower.contains("%5c")
    {
        return None;
    }
    let bytes = trimmed.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        return None;
    }
    if trimmed.starts_with('/') {
        return None;
    }

    let rel = trimmed.strip_prefix("./").unwrap_or(trimmed);
    if rel.is_empty() {
        return None;
    }
    let rel_path = std::path::Path::new(rel);
    if rel_path.is_absolute()
        || !rel_path
            .components()
            .all(|c| matches!(c, std::path::Component::Normal(_)))
    {
        return None;
    }
    Some(rel_path.to_path_buf())
}

/// Pure lexical validator for a workspace-relative safe raster image path (`png`, `jpg`, `jpeg`, `webp`, `gif`).
///
/// Single source of truth shared by both standalone `ImagePlugin` workspace paths and inline
/// `TextView::markdown` screenshot-jailed `.image_source(...)` URIs.
pub(crate) fn parse_jailed_relative_raster_path(raw_uri: &str) -> Option<std::path::PathBuf> {
    let rel_path = parse_jailed_relative_workspace_path(raw_uri)?;
    let ext = rel_path
        .extension()
        .and_then(|e| e.to_str())?
        .to_ascii_lowercase();
    if !matches!(ext.as_str(), "png" | "jpg" | "jpeg" | "webp" | "gif") {
        return None;
    }
    Some(rel_path)
}

/// Join a jailed relative workspace path onto `repo_root` with consistent platform separators
/// (avoiding mixed `\` and `/` segments on Windows / WSL UNC roots).
fn join_normalized_workspace_path(
    repo_root: &std::path::Path,
    rel: &std::path::Path,
) -> std::path::PathBuf {
    let root_str = repo_root.to_string_lossy();
    let is_windows_style = cfg!(windows)
        || root_str.starts_with(r"\\")
        || (root_str.len() >= 2
            && root_str.as_bytes()[0].is_ascii_alphabetic()
            && root_str.as_bytes()[1] == b':');
    if is_windows_style {
        let mut combined = crate::sys::normalize_windows_open_target(&root_str);
        for comp in rel.components() {
            if let std::path::Component::Normal(seg) = comp {
                if !combined.ends_with('\\') {
                    combined.push('\\');
                }
                combined.push_str(&seg.to_string_lossy());
            }
        }
        std::path::PathBuf::from(combined)
    } else {
        repo_root.join(rel)
    }
}

/// Pure lexical workspace image jail (zero filesystem I/O — safe on GPUI render thread).
///
/// Accepts ONLY relative paths inside `repo_root` with a recognized safe raster image extension
/// (`.png`, `.jpg`, `.jpeg`, `.webp`, `.gif`), rejecting remote URLs, `file:`/`data:`/`blob:` URIs,
/// percent-encoded traversal, backslashes, drive letters, absolute paths, and `..` segments.
pub fn resolve_jailed_workspace_image_path(
    url_str: &str,
    repo_root: &std::path::Path,
) -> Option<std::path::PathBuf> {
    let rel = parse_jailed_relative_raster_path(url_str)?;
    Some(join_normalized_workspace_path(repo_root, &rel))
}

/// Validates a clickable badge link URL: permits `http://` / `https://` web URLs (without
/// control characters) or strictly jailed relative workspace paths under `repo_root`.
/// Rejects `file:`, `javascript:`, `data:`, absolute paths, `..` traversal, and any
/// non-`http(s)` target when no `repo_root` is active.
pub fn resolve_safe_badge_link_target(
    url: &str,
    repo_root: Option<&std::path::Path>,
) -> Option<String> {
    let trimmed = url.trim();
    if trimmed.is_empty() || trimmed.chars().any(|c| c.is_control()) {
        return None;
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower.starts_with("http://") || lower.starts_with("https://") {
        return Some(trimmed.to_string());
    }
    let root = repo_root?;
    let rel = parse_jailed_relative_workspace_path(trimmed)?;
    Some(join_normalized_workspace_path(root, &rel).display().to_string())
}

/// Resolves a workspace-relative raster image path under `repo_root` without falling back
/// to `std::env::current_dir()` or allowing unjailed absolute/traversal paths.
pub fn resolve_image_path(url_str: &str, repo_root: &std::path::Path) -> Option<std::path::PathBuf> {
    resolve_jailed_workspace_image_path(url_str, repo_root)
}

/// A MarkdownPlugin that renders image blocks and HTML `<img>` elements with native GPUI image rasterization.
#[cfg(feature = "gui")]
#[derive(Clone, Default)]
pub struct ImagePlugin;

#[cfg(feature = "gui")]
impl MarkdownPlugin for ImagePlugin {
    fn is_block(&self) -> bool {
        true
    }

    fn name(&self) -> &str {
        "image-card"
    }

    fn parse(&self, node: &markdown_ast::Node, cx: &MarkdownParseContext<'_>) -> Option<MarkdownNode> {
        match node {
            markdown_ast::Node::Image(img) => {
                if parse_shield_badge(&img.url).is_none() {
                    return Some(
                        MarkdownNode::new("image-card", ImageBlockData {
                            url: img.url.clone(),
                            alt: if img.alt.is_empty() { None } else { Some(img.alt.clone()) },
                            title: img.title.clone(),
                            width: None,
                            height: None,
                        })
                        .markdown(cx.node_source(node).unwrap_or_default()),
                    );
                }
            }
            markdown_ast::Node::Paragraph(p) => {
                if p.children.len() == 1 {
                    if let markdown_ast::Node::Image(img) = &p.children[0] {
                        if parse_shield_badge(&img.url).is_none() {
                            return Some(
                                MarkdownNode::new("image-card", ImageBlockData {
                                    url: img.url.clone(),
                                    alt: if img.alt.is_empty() { None } else { Some(img.alt.clone()) },
                                    title: img.title.clone(),
                                    width: None,
                                    height: None,
                                })
                                .markdown(cx.node_source(node).unwrap_or_default()),
                            );
                        }
                    }
                }
            }
            markdown_ast::Node::Html(html) => {
                if let Some(data) = parse_html_img(&html.value) {
                    if parse_shield_badge(&data.url).is_none() {
                        return Some(
                            MarkdownNode::new("image-card", data)
                                .markdown(cx.node_source(node).unwrap_or_default()),
                        );
                    }
                }
            }
            _ => {}
        }
        None
    }

    fn render(&self, node: &MarkdownNode, _window: &mut Window, _cx: &mut App) -> impl IntoElement {
        let Some(data) = node.data::<ImageBlockData>() else {
            return div().into_any_element();
        };

        let resolved = crate::app::active_workspace_repo_root()
            .and_then(|repo_root| resolve_jailed_workspace_image_path(&data.url, &repo_root));

        let source_range = node.source_range();
        if let Some(abs_path) = resolved {
            super::render::ImageCard::new(data.clone(), abs_path)
                .with_source_range(source_range)
                .into_any_element()
        } else {
            let hash = super::render::image_card_element_hash(
                &data.url,
                std::path::Path::new(""),
                source_range.as_ref(),
            );
            gpui_component::v_flex()
                .id(ElementId::NamedInteger("markdown-img-fallback".into(), hash))
                .my_2()
                .p_3()
                .rounded_md()
                .bg(crate::theme::bg_surface())
                .border_1()
                .border_color(crate::theme::border())
                .gap_1()
                .child(
                    gpui_component::h_flex()
                        .items_center()
                        .gap_2()
                        .child(div().text_sm().child("🖼️"))
                        .child(
                            div()
                                .text_xs()
                                .font_weight(FontWeight::BOLD)
                                .text_color(crate::theme::text())
                                .child(data.alt.clone().unwrap_or_else(|| "Image".to_string())),
                        ),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(crate::theme::text_muted())
                        .truncate()
                        .child(data.url.clone()),
                )
                .into_any_element()
        }
    }
}

/// Returns the standard MarkdownExtensions registry configured with inline chat token colors,
/// elevated callout cards (`StyleBlockPlugin`), Mermaid diagrams, lexical fallback highlighting
/// (`LexicalCodeBlockPlugin`), Badge pills, and jailed Image rendering.
///
/// Cached in a `OnceLock` so callers keep the same internal `revision()` across frames,
/// allowing `gpui_base::TextViewState::set_markdown_extensions` to short-circuit cleanly.
#[cfg(feature = "gui")]
pub fn chamber_markdown_extensions() -> MarkdownExtensions {
    static EXTENSIONS: std::sync::OnceLock<MarkdownExtensions> = std::sync::OnceLock::new();
    EXTENSIONS
        .get_or_init(|| {
            MarkdownExtensions::default()
                .plugin(crate::app::chat_tokens::ChatTokenPlugin::default())
                .plugin(crate::app::style_blocks::StyleBlockPlugin)
                .plugin(MermaidPlugin)
                .plugin(crate::syntax::LexicalCodeBlockPlugin)
                .plugin(BadgePlugin)
                .plugin(ImagePlugin)
        })
        .clone()
}

/// Non-recursive MarkdownExtensions registry used inside [`crate::app::style_blocks::StyleBlockPlugin`]
/// bodies (identical to [`chamber_markdown_extensions`] minus `StyleBlockPlugin`).
#[cfg(feature = "gui")]
pub fn chamber_markdown_extensions_inner() -> MarkdownExtensions {
    static INNER_EXTENSIONS: std::sync::OnceLock<MarkdownExtensions> = std::sync::OnceLock::new();
    INNER_EXTENSIONS
        .get_or_init(|| {
            MarkdownExtensions::default()
                .plugin(crate::app::chat_tokens::ChatTokenPlugin::default())
                .plugin(MermaidPlugin)
                .plugin(crate::syntax::LexicalCodeBlockPlugin)
                .plugin(BadgePlugin)
                .plugin(ImagePlugin)
        })
        .clone()
}

#[cfg(test)]
mod jail_tests {
    use super::*;

    #[test]
    fn resolve_jailed_workspace_image_path_enforces_workspace_and_raster_jail() {
        let root = std::path::Path::new("/workspace");

        assert_eq!(
            resolve_jailed_workspace_image_path(".hadron/screenshots/paste-01.png", root),
            Some(root.join(".hadron/screenshots/paste-01.png"))
        );
        assert_eq!(
            resolve_jailed_workspace_image_path("./assets/demo_3.png", root),
            Some(root.join("assets/demo_3.png"))
        );

        let wsl_root = std::path::Path::new(r"\\wsl.localhost\Ubuntu\home\Jake\dev\hadron");
        assert_eq!(
            resolve_jailed_workspace_image_path(".hadron/screenshots/paste-01.png", wsl_root),
            Some(std::path::PathBuf::from(
                r"\\wsl.localhost\Ubuntu\home\Jake\dev\hadron\.hadron\screenshots\paste-01.png"
            ))
        );

        for rejected in [
            "",
            "../outside.png",
            "assets/../../etc/passwd.png",
            "/etc/passwd.png",
            "file:///workspace/assets/demo_3.png",
            "file:assets/demo_3.png",
            "blob:https://example.com/id",
            "https://evil.example/tracker.png",
            "http://127.0.0.1:8080/x.png",
            "data:image/png;base64,AAAA",
            "assets/%2e%2e/escape.png",
            "assets/a%2fb.png",
            "assets/a%5cb.png",
            "assets/a\\b.png",
            "assets/a\0.png",
            "C:/Windows/shot.png",
            "assets/diagram.svg",
            "assets/icon.ico",
            "assets/raw.bmp",
            "Cargo.toml",
        ] {
            assert_eq!(
                resolve_jailed_workspace_image_path(rejected, root),
                None,
                "expected {rejected:?} to be rejected by workspace image jail"
            );
        }
    }

    #[test]
    fn resolve_safe_badge_link_target_jails_non_http_links() {
        let root = std::path::Path::new("/workspace");

        assert_eq!(
            resolve_safe_badge_link_target("https://github.com/org/repo", Some(root)),
            Some("https://github.com/org/repo".to_string())
        );
        assert_eq!(
            resolve_safe_badge_link_target("http://example.com/status", None),
            Some("http://example.com/status".to_string())
        );
        assert_eq!(
            resolve_safe_badge_link_target("LICENSE", Some(root)),
            Some(root.join("LICENSE").display().to_string())
        );
        assert_eq!(
            resolve_safe_badge_link_target("./docs/architecture.md", Some(root)),
            Some(root.join("docs/architecture.md").display().to_string())
        );
        let wsl_root = std::path::Path::new(r"\\wsl.localhost\Ubuntu\home\Jake\dev\hadron");
        assert_eq!(
            resolve_safe_badge_link_target("./docs/architecture.md", Some(wsl_root)),
            Some(r"\\wsl.localhost\Ubuntu\home\Jake\dev\hadron\docs\architecture.md".to_string())
        );

        for rejected in [
            "",
            "   ",
            "file:///etc/passwd",
            "file:LICENSE",
            "javascript:alert(1)",
            "data:text/html,<script>alert(1)</script>",
            "../outside.txt",
            "/etc/passwd",
            "C:\\Windows\\System32\\cmd.exe",
            "docs/%2e%2e/secret.txt",
            "https://example.com/\nfoo",
        ] {
            assert_eq!(
                resolve_safe_badge_link_target(rejected, Some(root)),
                None,
                "expected badge link {rejected:?} to be rejected"
            );
        }

        // Relative links must be rejected when no workspace root is active.
        assert_eq!(resolve_safe_badge_link_target("LICENSE", None), None);
    }

    #[test]
    fn image_meta_cache_transitions_without_render_thread_disk_io() {
        let unique = std::path::PathBuf::from(format!(
            "/nonexistent-cache-test-{}.png",
            hadron_lattice::Ulid::new()
        ));
        assert_eq!(
            lookup_or_mark_image_meta_loading(&unique),
            ImageMetaLookup::NeedProbe
        );
        // Second call while in flight must deduplicate rather than re-spawning probes.
        assert_eq!(
            lookup_or_mark_image_meta_loading(&unique),
            ImageMetaLookup::Loading
        );
        let expected = ImageMeta {
            dimensions: Some((1280, 720)),
            byte_len: Some(4096),
        };
        store_image_meta(unique.clone(), expected);
        assert_eq!(
            lookup_or_mark_image_meta_loading(&unique),
            ImageMetaLookup::Ready(expected)
        );
    }

    #[cfg(feature = "gui")]
    #[gpui::test]
    fn duplicate_badge_rows_in_one_message_receive_distinct_element_ids(
        cx: &mut gpui::TestAppContext,
    ) {
        use gpui::{div, px, AppContext as _, IntoElement, Render, Styled as _, Window};
        use gpui_component::Root;

        struct BadgeTestView {
            state: gpui::Entity<gpui_component::text::TextViewState>,
        }

        impl Render for BadgeTestView {
            fn render(&mut self, _window: &mut Window, _cx: &mut gpui::Context<Self>) -> impl IntoElement {
                div()
                    .w(px(720.0))
                    .h(px(640.0))
                    .p(px(16.0))
                    .child(
                        gpui_component::text::TextView::new(&self.state)
                            .selectable(true)
                            .markdown_extensions(crate::mermaid::plugin::chamber_markdown_extensions()),
                    )
            }
        }

        let _guard = crate::theme::lock_obsidian_theme();
        cx.update(gpui_component::init);

        let badge = "![build](https://img.shields.io/static/v1?label=build&message=pass&color=green)";
        let markdown = format!("{badge}\n\n{badge}");
        let range1 = 0..badge.len();
        let range2 = (badge.len() + 2)..markdown.len();
        let hash1 = super::badge_pill_element_hash(Some(&range1), 0);
        let hash2 = super::badge_pill_element_hash(Some(&range2), 0);
        assert_ne!(hash1, hash2, "separate badge rows must produce distinct pill IDs");

        let (_root, vcx) = cx.add_window_view(|window, app| {
            let state = app.new(|cx| {
                gpui_component::text::TextViewState::markdown(&markdown, cx).hit_testable(true)
            });
            let view = app.new(|_| BadgeTestView { state });
            Root::new(view, window, app)
        });
        vcx.run_until_parked();
        vcx.update(|window, app| {
            let _ = window.draw(app);
        });
        vcx.run_until_parked();

        let sel1: &'static str = Box::leak(format!("badge-pill-{hash1}").into_boxed_str());
        let sel2: &'static str = Box::leak(format!("badge-pill-{hash2}").into_boxed_str());
        let b1 = vcx.debug_bounds(sel1).expect("first badge pill bounds");
        let b2 = vcx.debug_bounds(sel2).expect("second badge pill bounds");
        assert_ne!(
            b1.origin, b2.origin,
            "separate badge rows must render at distinct positions"
        );
    }

    #[cfg(feature = "gui")]
    #[test]
    fn image_fallback_reuses_ssot_image_card_element_hash_distinctly() {
        let empty = std::path::Path::new("");
        let r1 = 0..24;
        let r2 = 26..50;
        let h1 = crate::mermaid::render::image_card_element_hash("missing.png", empty, Some(&r1));
        let h2 = crate::mermaid::render::image_card_element_hash("missing.png", empty, Some(&r2));
        assert_ne!(
            h1, h2,
            "duplicate fallback image URLs at different source ranges must get distinct hashes"
        );
    }
}

