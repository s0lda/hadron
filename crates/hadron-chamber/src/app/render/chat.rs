use super::*;
use gpui_component::ActiveTheme;

/// Pure lexical check for raster image file extensions accepted by chat paste/drop/Markdown.
pub(super) fn is_supported_chat_image_extension(path: &std::path::Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| {
            matches!(
                ext.to_ascii_lowercase().as_str(),
                "png" | "jpg" | "jpeg" | "webp" | "gif" | "bmp"
            )
        })
}

/// Pure lexical validator/resolver for inline chat Markdown image URIs.
///
/// Zero synchronous filesystem calls (strictly compliant with `UI Render-Thread I/O Guard`).
/// Accepts only relative `.hadron/screenshots/<file>` or `screenshots/<file>` raster image
/// paths (`png`, `jpg`, `jpeg`, `webp`, `gif`), rejecting absolute paths, `..` traversal,
/// backslashes, percent-encoded separators/dots, URL schemes (`http://`, `file://`, `data:`),
/// and SVG/non-raster files.
pub(super) fn resolve_jailed_chat_image_uri(
    repo_root: &std::path::Path,
    raw_uri: &str,
) -> Option<std::path::PathBuf> {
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
    let prefix = if rel.starts_with(".hadron/screenshots/") {
        ".hadron/screenshots/"
    } else if rel.starts_with("screenshots/") {
        "screenshots/"
    } else {
        return None;
    };
    let rest = rel.strip_prefix(prefix)?;
    if rest.is_empty() {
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
    let is_safe_raster = rel_path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| {
            matches!(
                ext.to_ascii_lowercase().as_str(),
                "png" | "jpg" | "jpeg" | "webp" | "gif"
            )
        });
    if !is_safe_raster {
        return None;
    }
    Some(repo_root.join(rel_path))
}

fn blocked_image_source() -> gpui::ImageSource {
    gpui::ImageSource::Custom(std::sync::Arc::new(|_, _| {
        Some(Err(gpui::ImageCacheError::Other(std::sync::Arc::new(
            anyhow::anyhow!("blocked unjailed image URI"),
        ))))
    }))
}

/// Format the optional language badge and line-count badge shown beside Copy in code blocks.
///
/// Uses `code_block.lang` directly (normalized upstream in `syntax.rs`) and omits the line
/// count for single-line blocks to keep inline snippets uncluttered.
pub(super) fn format_code_block_badge(
    lang: Option<&str>,
    code: &str,
) -> (Option<String>, Option<String>) {
    let lang_badge = lang
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(str::to_string);
    let line_count = code.lines().count();
    let line_badge = (line_count > 1).then(|| format!("{line_count} lines"));
    (lang_badge, line_badge)
}

/// Format metadata subline for a staged composer image chip, reusing `mermaid::plugin::format_bytes`.
pub(super) fn format_staged_image_meta(img: &crate::workspace_io::StagedChatImage) -> String {
    let size = crate::mermaid::plugin::format_bytes(img.byte_len);
    match img.dimensions {
        Some((w, h)) if w > 0 && h > 0 => format!("{} · {w}x{h} · {size}", img.format_label),
        _ => format!("{} · {size}", img.format_label),
    }
}

///Maximum viewport height (in px, ~10 lines of rendered Markdown) for the live
/// `#composer-preview-content` pane stacked above the active composer input.
/// Keeps long drafts scrollable without starving the chat history viewport or
/// pushing the editor input off-screen.
pub(super) const COMPOSER_PREVIEW_MAX_HEIGHT_PX: f32 = 220.0;

/// Pixel distance above the bottom tail before the floating "Jump to latest" pill
/// appears in `chat_view` / `log_view`, avoiding subpixel/padding flicker at the end.
pub(super) const LIST_JUMP_TO_LATEST_THRESHOLD_PX: f32 = 32.0;

/// Pure scroll-tail helper: returns `true` when a bottom-aligned virtual list
/// overflows its viewport and sits more than [`LIST_JUMP_TO_LATEST_THRESHOLD_PX`]
/// above the bottom tail.
///
/// `max_offset_y` is `state.max_offset_for_scrollbar().y` (`>= 0.0`), and
/// `scroll_offset_y` is `state.scroll_px_offset_for_scrollbar().y` (`<= 0.0`).
pub(super) fn is_list_scrolled_up_metrics(
    item_count: usize,
    max_offset_y: f32,
    scroll_offset_y: f32,
) -> bool {
    if item_count == 0 || max_offset_y <= 0.0 {
        return false;
    }
    let distance_from_bottom = max_offset_y + scroll_offset_y;
    distance_from_bottom > LIST_JUMP_TO_LATEST_THRESHOLD_PX
}

/// Returns `true` when a bottom-aligned virtual list (`chat_state` / `log_state`)
/// is scrolled away from the bottom tail.
pub(super) fn is_list_scrolled_up(state: &gpui::ListState) -> bool {
    is_list_scrolled_up_metrics(
        state.item_count(),
        f32::from(state.max_offset_for_scrollbar().y),
        f32::from(state.scroll_px_offset_for_scrollbar().y),
    )
}

/// Returns `Some(items_below_viewport)` when a bottom-aligned virtual list is
/// scrolled away from the bottom tail, or `None` when already at the latest tail.
///
/// Walks only the currently visible rows starting at `logical_scroll_top().item_ix`
/// (`O(visible)`), avoiding full-list scans even for thousands of messages.
pub(super) fn list_items_below_viewport(state: &gpui::ListState) -> Option<usize> {
    if !is_list_scrolled_up(state) {
        return None;
    }
    let total = state.item_count();
    let viewport_bottom = state.viewport_bounds().bottom();
    let start = state.logical_scroll_top().item_ix.min(total);
    let mut last_visible: Option<usize> = None;
    for ix in start..total {
        let Some(bounds) = state.bounds_for_item(ix) else {
            break;
        };
        if bounds.top() >= viewport_bottom {
            break;
        }
        last_visible = Some(ix);
    }
    let below = last_visible
        .map(|last| total.saturating_sub(last + 1))
        .unwrap_or(0);
    Some(below)
}

/// Opaque hover background for the floating "Jump to latest" pill so hovering
/// never replaces `glass_card()` with translucent `theme::surface_hover()` over
/// scrolling chat rows underneath.
pub(super) fn jump_to_latest_hover_bg() -> gpui::Rgba {
    theme::bg_surface_raised()
}

/// Human-readable label for the floating "Jump to latest" pill.
pub(super) fn format_jump_to_latest_label(items_below: usize) -> String {
    if items_below == 0 {
        "Jump to latest".to_string()
    } else {
        format!("Jump to latest · {items_below} below")
    }
}

/// Human-readable summary for the compact chat-filter banner above the composer.
pub(super) fn format_chat_filter_summary(
    shown: usize,
    total: usize,
    query: &str,
    role: crate::model::ChatRoleFilter,
) -> String {
    match (role != crate::model::ChatRoleFilter::All, !query.is_empty()) {
        (true, true) => format!(
            "Filtering chat ({}): {shown} of {total} messages — \u{201c}{query}\u{201d}",
            role.label()
        ),
        (true, false) => format!(
            "Filtering chat ({}): {shown} of {total} messages",
            role.label()
        ),
        (false, true) => format!(
            "Filtering chat: {shown} of {total} messages — \u{201c}{query}\u{201d}"
        ),
        (false, false) => format!("Filtering chat: {shown} of {total} messages"),
    }
}

/// Detail copy for the filtered empty-chat state, naming the active query and/or role filter.
pub(super) fn chat_empty_filter_message(
    query: &str,
    role: crate::model::ChatRoleFilter,
) -> String {
    let q = query.trim();
    let noun = match role {
        crate::model::ChatRoleFilter::All => "messages",
        crate::model::ChatRoleFilter::Human => "human messages",
        crate::model::ChatRoleFilter::Quarks => "quark messages",
        crate::model::ChatRoleFilter::Errors => "error messages",
    };
    match (!q.is_empty(), role) {
        (true, _) => format!("No {noun} match \u{201c}{q}\u{201d}."),
        (false, crate::model::ChatRoleFilter::All) => {
            "No chat messages match your filter.".to_string()
        }
        (false, _) => format!("No {noun} in this session."),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum SkillBlockReason {
    ModeMismatch {
        current_mode: Mode,
        required_mode: Mode,
    },
    DeniedSkill,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct SkillBlockNotice {
    pub quark_id: String,
    pub skill_id: String,
    pub reason: SkillBlockReason,
}

/// Parses a structured Gluon skill-block notice from `body`:
/// - Mode mismatch: `"@<quark> is in <cur> mode and cannot run '<skill>' (requires <req> mode); skipping."`
/// - Denied skill: `"@<quark> does not have skill '<skill>' enabled (deny_skills); skipping."`
///   or `"@<quark> locks out '<skill>' tasks (deny_skills); skipping."`
/// Also strips an optional leading `"@orchestrator "` prefix added by `reroute_blocked`.
pub(super) fn parse_skill_block_notice(body: &str) -> Option<SkillBlockNotice> {
    let trimmed = body.trim();
    let rest = trimmed
        .strip_prefix("@orchestrator ")
        .map(str::trim_start)
        .unwrap_or(trimmed);
    let after_at = rest.strip_prefix('@')?;
    let space_idx = after_at.find(char::is_whitespace)?;
    let quark_id = after_at[..space_idx].trim().to_string();
    if quark_id.is_empty() {
        return None;
    }
    let tail = after_at[space_idx..].trim_start();

    if let Some(after_in) = tail.strip_prefix("is in ") {
        let (cur_str, after_cur) = after_in.split_once(" mode and cannot run '")?;
        let (skill_id, after_skill) = after_cur.split_once("' (requires ")?;
        let (req_str, _) = after_skill.split_once(" mode); skipping.")?;
        let current_mode = Mode::from_str_loose(cur_str.trim())?;
        let required_mode = Mode::from_str_loose(req_str.trim())?;
        return Some(SkillBlockNotice {
            quark_id,
            skill_id: skill_id.to_string(),
            reason: SkillBlockReason::ModeMismatch {
                current_mode,
                required_mode,
            },
        });
    }

    if let Some(after_not) = tail.strip_prefix("does not have skill '") {
        let (skill_id, _) = after_not.split_once("' enabled (deny_skills); skipping.")?;
        return Some(SkillBlockNotice {
            quark_id,
            skill_id: skill_id.to_string(),
            reason: SkillBlockReason::DeniedSkill,
        });
    }

    if let Some(after_locks) = tail.strip_prefix("locks out '") {
        let (skill_id, _) = after_locks.split_once("' tasks (deny_skills); skipping.")?;
        return Some(SkillBlockNotice {
            quark_id,
            skill_id: skill_id.to_string(),
            reason: SkillBlockReason::DeniedSkill,
        });
    }

    None
}

/// Re-exported from `hadron_lattice` (SSOT) so red gate triage notices stay
/// locked to the exact sentence `hadron-gluon` emits on merge-gate hand-backs.
use hadron_lattice::GATE_HANDBACK_MARKER;

/// Extract `<id>` from an inline `` `quark/<id>/<ulid>` `` branch ref in a gluon gate notice.
fn extract_quark_from_branch_ref(body: &str) -> Option<String> {
    let rest = body.split("`quark/").nth(1)?;
    let end = rest.find(['/', '`'])?;
    let id = &rest[..end];
    (!id.is_empty()).then(|| id.to_string())
}

/// The quark a red merge-gate notice is about, when `m` is one: a gluon message
/// carrying the gate's hand-back sentence, a "merge gate failed" notice, or a 2-strike
/// `"merge of \`quark/<id>/<ulid>\` blocked:"` escalation — addressed to, opening with
/// an `@mention` of, or naming `` `quark/<id>/` `` for the quark whose branch failed.
pub(super) fn red_gate_quark(m: &MessageRow) -> Option<String> {
    if m.from != "gluon" || !m.is_chat() {
        return None;
    }
    let lower = m.body.to_lowercase();
    let is_escalated_block = m.body.contains("merge of `quark/") && lower.contains("blocked:");
    let is_red = m.body.contains(GATE_HANDBACK_MARKER)
        || lower.contains("failed merge gate")
        || lower.contains("merge gate failed")
        || is_escalated_block;
    if !is_red {
        return None;
    }
    let direct_to = m
        .to
        .as_deref()
        .filter(|q| !q.is_empty() && *q != "human" && *q != "orchestrator")
        .map(str::to_string);
    direct_to
        .or_else(|| extract_quark_from_branch_ref(&m.body))
        .or_else(|| {
            m.to.clone().or_else(|| {
                crate::text::line_start_mentions(&m.body)
                    .first()
                    .map(|s| s.to_string())
            })
        })
        .filter(|q| !q.is_empty() && q != "human" && q != "orchestrator")
}

/// The gate's own explanation, without the opening sentence or the closing
/// "you are still on your own branch" / 2-strike escalation boilerplate — at most 12
/// non-empty lines, so a dispatched fix carries the failure and not a test log.
pub(super) fn gate_failure_excerpt(body: &str) -> String {
    body.lines()
        .skip(1)
        .map(str::trim_end)
        .take_while(|l| {
            !l.trim_start().starts_with("You are still on your own branch")
                && !(l.contains("has already had ") && l.contains("repair turn(s)"))
        })
        .filter(|l| !l.trim().is_empty())
        .take(12)
        .collect::<Vec<_>>()
        .join("\n")
}

/// Body of the triage card's "Dispatch Fix" message.
pub(super) fn gate_fix_message(quark: &str, body: &str) -> String {
    let excerpt = gate_failure_excerpt(body);
    let mut msg = format!(
        "@{quark} The merge gate is red on your branch. Fix it in your own worktree, \
         commit, and end your turn as you normally would; the gate retries the merge on its own."
    );
    if !excerpt.is_empty() {
        msg.push_str("\n\nWhat the gate reported:\n\n");
        msg.push_str(&excerpt);
    }
    msg
}

/// Body of the triage card's "Retry Gate" message.
pub(super) fn gate_retry_message(quark: &str) -> String {
    format!(
        "@{quark} Re-verify your branch for the merge gate: re-run the project's gate in your \
         worktree, commit anything outstanding, and end your turn as you normally would so the \
         gate retries the merge."
    )
}

/// Clamp a UTF-8 byte cursor to `text.len()` and walk backward to a valid char boundary.
pub(super) fn clamp_cursor_to_char_boundary(text: &str, cursor: usize) -> usize {
    let mut safe = cursor.min(text.len());
    while safe > 0 && !text.is_char_boundary(safe) {
        safe -= 1;
    }
    safe
}

/// Whether `cursor` lies on the first line (no `\n` before it), safely clamped to a char boundary.
pub(super) fn is_cursor_on_first_line(text: &str, cursor: usize) -> bool {
    let safe = clamp_cursor_to_char_boundary(text, cursor);
    !text[..safe].contains('\n')
}

/// Whether `cursor` lies on the last line (no `\n` at or after it), safely clamped to a char boundary.
pub(super) fn is_cursor_on_last_line(text: &str, cursor: usize) -> bool {
    let safe = clamp_cursor_to_char_boundary(text, cursor);
    !text[safe..].contains('\n')
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct OnboardingReadiness {
    pub git_ready: bool,
    pub active_quark_count: usize,
    /// `(id, vendor, model)` of the active `@orchestrator` seat, if one is seated and enabled.
    pub orchestrator_badge: Option<(String, String, String)>,
}

/// Pure evaluation of NUX onboarding readiness from Git status and resolved team seats.
pub(super) fn compute_onboarding_readiness(
    git_ready: bool,
    resolved: &hadron_lattice::Team,
) -> OnboardingReadiness {
    let enabled_seats: Vec<&hadron_lattice::Seat> =
        resolved.quarks.iter().filter(|s| s.enabled).collect();
    let active_quark_count = enabled_seats.len();
    let orch = enabled_seats
        .iter()
        .copied()
        .find(|s| s.flavor == hadron_lattice::Flavor::Orchestrator)
        .or_else(|| enabled_seats.first().copied())
        .map(|s| (s.id.as_str().to_string(), s.vendor.clone(), s.model.clone()));

    OnboardingReadiness {
        git_ready,
        active_quark_count,
        orchestrator_badge: orch,
    }
}

/// Computes `(bytes, usage_fraction_0_to_1)` for each of the 5 prompt anatomy categories:
/// `[Rules/Invariants, Nucleus Memory, Active Skill, Task/Directive, Transcript/Tools]`.
/// Fractions reflect actual byte usage (`bytes / total_bytes`) rather than equal 1/5th slices.
pub(super) fn prompt_anatomy_fractions(
    breakdown: &hadron_lattice::prompt_cost::PromptBreakdown,
) -> [(usize, f32); 5] {
    let rules = breakdown.standard_model + breakdown.invariants;
    let nucleus = breakdown.nucleus_digest + breakdown.nucleus_index;
    let skill = breakdown.active_skill;
    let task = breakdown.task;
    let transcript = breakdown.field_window;
    let total = rules + nucleus + skill + task + transcript;
    let frac = |bytes: usize| -> f32 {
        if total > 0 {
            bytes as f32 / total as f32
        } else {
            0.0
        }
    };
    [
        (rules, frac(rules)),
        (nucleus, frac(nucleus)),
        (skill, frac(skill)),
        (task, frac(task)),
        (transcript, frac(transcript)),
    ]
}

pub(super) fn prompt_anatomy_colors() -> [gpui::Hsla; 5] {
    [
        theme::info().into(),
        theme::success().into(),
        theme::accent().into(),
        theme::warning().into(),
        theme::error().into(),
    ]
}

/// Identity-aware cache for pre-resolved chat Markdown bodies.
///
/// Keyed by `(ix, raw_body)` while tracking an `identity_fingerprint` derived from
/// `(roster (id, display_name), human_name)`. Whenever a quark or the human is renamed,
/// the fingerprint changes and cached entries clear immediately so mentions never render
/// stale names. Token colors are resolved dynamically at render time by `ChatTokenPlugin`.
#[derive(Debug, Default)]
pub(in crate::app) struct ParsedMarkdownCache {
    identity_fingerprint: u64,
    entries: std::collections::HashMap<usize, (String, String)>,
}

impl ParsedMarkdownCache {
    pub(in crate::app) fn clear(&mut self) {
        self.entries.clear();
    }

    pub(in crate::app) fn remove(&mut self, ix: &usize) -> Option<(String, String)> {
        self.entries.remove(ix)
    }

    pub(in crate::app) fn get_or_resolve<F>(
        &mut self,
        ix: usize,
        body: &str,
        identity_fingerprint: u64,
        resolve: F,
    ) -> String
    where
        F: FnOnce() -> String,
    {
        if self.identity_fingerprint != identity_fingerprint {
            self.entries.clear();
            self.identity_fingerprint = identity_fingerprint;
        }
        if let Some((cached_body, cached_content)) = self.entries.get(&ix) {
            if cached_body == body {
                return cached_content.clone();
            }
        }
        let content = resolve();
        self.entries.insert(ix, (body.to_string(), content.clone()));
        content
    }
}

/// Lightweight deterministic fingerprint of every identity input read by
/// [`resolve_mention_names_with_human`].
pub(super) fn compute_markdown_identity_fingerprint(
    roster: &[crate::model::RosterRow],
    human_name: &str,
) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    human_name.hash(&mut hasher);
    roster.len().hash(&mut hasher);
    for row in roster {
        row.id.hash(&mut hasher);
        row.display_name.hash(&mut hasher);
    }
    hasher.finish()
}

impl super::Chamber {
    fn render_prompt_anatomy_circle(fractions: [(usize, f32); 5]) -> impl IntoElement {
        let colors = prompt_anatomy_colors();
        gpui::canvas(
            |_, _, _| {},
            move |bounds, _, window, _cx| {
                let w = f32::from(bounds.size.width);
                let h = f32::from(bounds.size.height);
                let cx_px = f32::from(bounds.origin.x) + w * 0.5;
                let cy_px = f32::from(bounds.origin.y) + h * 0.5;
                let radius = (w.min(h) * 0.5 - 2.0).max(4.0);
                let stroke_w = px(3.0);

                // Subtle full-circle background track ring
                let mut track = gpui::PathBuilder::stroke(stroke_w);
                let track_steps = 36usize;
                for k in 0..=track_steps {
                    let theta = (k as f32 / track_steps as f32) * std::f32::consts::TAU;
                    let pt = gpui::point(
                        px(cx_px + radius * theta.cos()),
                        px(cy_px + radius * theta.sin()),
                    );
                    if k == 0 {
                        track.move_to(pt);
                    } else {
                        track.line_to(pt);
                    }
                }
                if let Ok(path) = track.build() {
                    window.paint_path(path, theme::bg_elevated());
                }

                // Proportional arc segments starting at 12 o'clock (-PI / 2)
                let mut start_angle = -std::f32::consts::FRAC_PI_2;
                for (ix, (bytes, frac)) in fractions.iter().copied().enumerate() {
                    if bytes == 0 || frac <= 0.0 {
                        continue;
                    }
                    let sweep = frac * std::f32::consts::TAU;
                    let steps = ((sweep / std::f32::consts::TAU * 40.0).ceil() as usize).clamp(2, 40);
                    let mut arc = gpui::PathBuilder::stroke(stroke_w);
                    for k in 0..=steps {
                        let theta = start_angle + sweep * (k as f32 / steps as f32);
                        let pt = gpui::point(
                            px(cx_px + radius * theta.cos()),
                            px(cy_px + radius * theta.sin()),
                        );
                        if k == 0 {
                            arc.move_to(pt);
                        } else {
                            arc.line_to(pt);
                        }
                    }
                    if let Ok(path) = arc.build() {
                        window.paint_path(path, colors[ix]);
                    }
                    start_angle += sweep;
                }
            },
        )
        .size(px(18.0))
        .flex_none()
    }

    pub(super) fn render_prompt_anatomy_hud(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let (quark_id, breakdown) = self
            .last_prompt_cost
            .clone()
            .map(|(id, b)| (Some(id), b))
            .unwrap_or_else(|| {
                (
                    None,
                    hadron_lattice::prompt_cost::PromptBreakdown {
                        standard_model: 4_000,
                        invariants: 16_000,
                        nucleus_digest: 2_000,
                        nucleus_index: 8_000,
                        active_skill: 3_000,
                        task: 2_000,
                        field_window: 25_000,
                    },
                )
            });

        let fractions = prompt_anatomy_fractions(&breakdown);
        let (rules, rules_frac) = fractions[0];
        let (nucleus, nucleus_frac) = fractions[1];
        let (skill, skill_frac) = fractions[2];
        let (task, task_frac) = fractions[3];
        let (transcript, transcript_frac) = fractions[4];

        let total_bytes = rules + nucleus + skill + task + transcript;
        let est_tokens = total_bytes / 4;
        let total_kb = total_bytes as f32 / 1024.0;

        let rules_pct = rules_frac * 100.0;
        let nucleus_pct = nucleus_frac * 100.0;
        let skill_pct = skill_frac * 100.0;
        let task_pct = task_frac * 100.0;
        let transcript_pct = transcript_frac * 100.0;

        let header_line = match quark_id.as_deref() {
            Some(id) => format!("Prompt Context Anatomy (@{id}):"),
            None => "Prompt Context Anatomy:".to_string(),
        };

        let colors = prompt_anatomy_colors();
        let items = [
            ("Rules/Invariants", rules, rules_pct, colors[0]),
            ("Nucleus Memory", nucleus, nucleus_pct, colors[1]),
            ("Active Skill", skill, skill_pct, colors[2]),
            ("Task/Directive", task, task_pct, colors[3]),
            ("Transcript/Tools", transcript, transcript_pct, colors[4]),
        ];
        let footer_line = format!("Total: {:.1} KB (~{} tokens)", total_kb, est_tokens);

        h_flex()
            .id("prompt-anatomy-hud")
            .flex_none()
            .items_center()
            .gap_2()
            .px_2p5()
            .py_1()
            .rounded_full()
            .bg(theme::tab_bar_bg())
            .border_1()
            .border_color(theme::glass_highlight())
            .tooltip(move |window, cx| {
                let header = header_line.clone();
                let footer = footer_line.clone();
                let items_clone = items;
                gpui_component::tooltip::Tooltip::element(move |_window, _cx| {
                    v_flex()
                        .gap_1()
                        .child(
                            div()
                                .text_xs()
                                .font_weight(gpui::FontWeight::BOLD)
                                .text_color(theme::text())
                                .child(header.clone()),
                        )
                        .children(items_clone.iter().map(|(label, bytes, pct, color)| {
                            h_flex()
                                .items_center()
                                .gap_1p5()
                                .child(
                                    div()
                                        .size(px(7.0))
                                        .rounded_full()
                                        .bg(*color)
                                        .flex_none(),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(theme::text_secondary())
                                        .child(format!("{label}: {:.1} KB ({:.0}%)", *bytes as f32 / 1024.0, pct)),
                                )
                        }))
                        .child(
                            div()
                                .text_xs()
                                .text_color(theme::text_muted())
                                .child(footer.clone()),
                        )
                })
                .build(window, cx)
            })
            .child(Self::render_prompt_anatomy_circle(fractions))
            .child(
                div()
                    .text_xs()
                    .font_family(cx.theme().mono_font_family.clone())
                    .text_color(theme::text_muted())
                    .whitespace_nowrap()
                    .child(format!("{:.1} KB (~{} tok)", total_kb, est_tokens)),
            )
    }

    /// The center column: a segmented Chat / Log / Timeline tab bar over the
    /// selected view, with the human's message box pinned at the foot. The whole
    /// thing is a rounded, filled card that floats on the unified canvas.
    pub(super) fn chat_pane(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // One row per quark mid-turn, not just the first — the card and the
        // roster's blue dot must agree on who counts as "working".
        // Read from `self.last_live_activities` / `self.last_gate_activities` (polled off the render pass)
        // so hover/repaint frames never perform synchronous 9P file I/O.
        let now = chrono::Utc::now();
        let mut active = widgets::active_quarks_rich_with_tasks(
            &self.view.roster,
            &self.view.tasks,
            |id| self.last_live_activities.get(id).and_then(|a| a.clone()),
            now,
        );

        // Surface in-flight merge gates and Gluon system operations
        for gate_act in &self.last_gate_activities {
            let detail = if gate_act.detail.is_empty() {
                format!("merging `{}`", gate_act.quark.as_str())
            } else {
                widgets::humanize_activity_detail(&gate_act.detail)
            };
            let elapsed_secs = gate_act
                .started
                .or(Some(gate_act.at))
                .map(|st| (now - st).num_seconds().max(0) as u64);
            active.push(widgets::QuarkLiveCapsule {
                quark_id: "gluon".to_string(),
                doing: hadron_lattice::live::Doing::Gating,
                detail,
                elapsed_secs,
            });
        }

        if let Some(Some(gluon_act)) = self.last_live_activities.get("gluon").cloned() {
            if self.last_gate_activities.is_empty() {
                let detail = if gluon_act.detail.is_empty() {
                    gluon_act.doing.label().to_string()
                } else {
                    widgets::humanize_activity_detail(&gluon_act.detail)
                };
                let elapsed_secs = gluon_act
                    .started
                    .or(Some(gluon_act.at))
                    .map(|st| (now - st).num_seconds().max(0) as u64);
                active.push(widgets::QuarkLiveCapsule {
                    quark_id: "gluon".to_string(),
                    doing: gluon_act.doing,
                    detail,
                    elapsed_secs,
                });
            }
        }

        // The reply as it arrives. A sibling of the Live card rather than a row in the
        // message list: `chat_list_state`'s count is derived from `chat_message_ixs`
        // (see the `A Field Swap Resets Every List Cache` invariant), and a draft is
        // not a field event — inventing a list row for one would put a third,
        // untracked writer on caches that only `resync_lists_to_projection` may rebuild.
        // Pinned above the input, so it is where the human is already looking.
        let drafts = streaming_drafts(
            &self.view.roster,
            |id| self.last_live_activities.get(id).and_then(|a| a.clone()),
        );
        let draft_card = (!drafts.is_empty()).then(|| {
            v_flex()
                .id("draft-cards-list")
                .w_full()
                .gap_2()
                .mb_2()
                .max_h(px(220.0))
                .overflow_y_scroll()
                .children(drafts.into_iter().map(|(quark_id_str, text)| {
                    let identity = self.resolve_identity(&quark_id_str);
                    v_flex()
                        .w_full()
                        .overflow_hidden()
                        .gap_1()
                        .px_3()
                        .py_2()
                        .rounded_lg()
                        .bg(theme::glass_card())
                        .border_1()
                        .border_color(identity.color.opacity(0.5))
                        .child(
                            h_flex()
                                .gap_2()
                                .items_center()
                                .child(
                                    div()
                                        .size(px(6.0))
                                        .rounded_full()
                                        .bg(identity.color),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .font_weight(gpui::FontWeight::BOLD)
                                        .text_color(identity.color)
                                        .child(identity.name.clone()),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(theme::text_muted())
                                        .child("writing\u{2026}"),
                                ),
                        )
                        // Plain text, NOT markdown: this element re-renders on every
                        // publish while the reply streams, and `parsed_markdown` is keyed
                        // by message identity for rows that do not change. Re-parsing a
                        // growing document several times a second on a software renderer
                        // is the cost `a-render-fn-runs-on-every-hover` already charged
                        // this codebase once. The finished message renders as markdown a
                        // moment later, in the list, where it belongs.
                        // Capped to ~5 lines (100px) and scrollable so streaming replies
                        // do not blow up the input area and occlude the chat history.
                        .child(
                            div()
                                .id(SharedString::from(format!("draft-text-{}", quark_id_str)))
                                .text_xs()
                                .text_color(theme::text_secondary())
                                .max_h(px(100.0))
                                .overflow_y_scroll()
                                .child(text),
                        )
                }))
        });

        let live_card = (!active.is_empty()).then(|| {
            let active_items: Vec<_> = active
                .into_iter()
                .map(|cap| {
                    let identity = self.resolve_identity(&cap.quark_id);
                    (cap, identity)
                })
                .collect();

            let max_name_len = active_items
                .iter()
                .map(|(_, identity)| identity.name.chars().count())
                .max()
                .unwrap_or(0);

            // Base width: 6px dot + 6px gap + ~8px per bold char + 4px breathing room.
            // Clamped between 38px (fits 3-letter names like Agy compactly) and 130px.
            let name_col_w = (max_name_len as f32 * 8.0 + 16.0).clamp(38.0, 130.0);

            v_flex()
                .id("live-cards-list")
                .w_full()
                .overflow_hidden()
                .gap_1()
                .px_2p5()
                .py_2()
                .mb_2()
                .max_h(px(100.0))
                .overflow_y_scroll()
                .rounded_lg()
                .bg(theme::glass_card())
                .border_1()
                .border_color(theme::hairline_border())
                .children(active_items.into_iter().map(|(cap, identity)| {
                    let name = identity.name;
                    let (state_color, action_icon, action_label) = match cap.doing {
                        hadron_lattice::live::Doing::Thinking => {
                            (theme::halo_reasoning(), IconName::Bot, "thinking")
                        }
                        hadron_lattice::live::Doing::Working => {
                            let icon = if cap.quark_id == "gluon" {
                                IconName::Cpu
                            } else {
                                IconName::SquareTerminal
                            };
                            (theme::halo_active(), icon, "exec")
                        }
                        hadron_lattice::live::Doing::Planning => {
                            (theme::halo_active(), IconName::Folder, "planning")
                        }
                        hadron_lattice::live::Doing::Speaking => {
                            (theme::halo_reasoning(), IconName::Bot, "speaking")
                        }
                        hadron_lattice::live::Doing::Gating => {
                            (theme::halo_active(), IconName::CircleCheck, "gating")
                        }
                    };

                    let qid_click = cap.quark_id.clone();
                    let is_clickable = qid_click != "gluon";
                    let task_context = self
                        .view
                        .tasks
                        .iter()
                        .find(|t| t.to == cap.quark_id && t.state == crate::model::tasks::TaskState::Working)
                        .map(|t| widgets::humanize_activity_detail(&t.title))
                        .filter(|title| !title.is_empty() && title != &cap.detail);

                    h_flex()
                        .id(SharedString::from(format!("live-capsule-{}", cap.quark_id)))
                        .w_full()
                        .items_center()
                        .gap_2()
                        .px_1p5()
                        .py_1()
                        .rounded_md()
                        .when(is_clickable, |el| {
                            el.cursor_pointer()
                                .on_click(cx.listener(move |this, _, _window, cx| {
                                    this.open_quark_info(qid_click.clone(), InfoTab::Home, cx);
                                }))
                        })
                        .hover(|s| s.bg(theme::surface_hover()))
                        .child(
                            h_flex()
                                .w(px(name_col_w))
                                .flex_none()
                                .items_center()
                                .gap_1p5()
                                .child(
                                    div()
                                        .w_1p5()
                                        .h_1p5()
                                        .flex_none()
                                        .rounded_full()
                                        .bg(state_color),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .text_xs()
                                        .font_weight(gpui::FontWeight::BOLD)
                                        .text_color(identity.color)
                                        .whitespace_nowrap()
                                        .truncate()
                                        .child(name),
                                ),
                        )
                        .child(
                            h_flex()
                                .w(px(78.0))
                                .flex_none()
                                .items_center()
                                .justify_center()
                                .gap_1()
                                .px_1p5()
                                .py_0p5()
                                .rounded_sm()
                                .bg(theme::bg_elevated())
                                .border_1()
                                .border_color(state_color.opacity(0.35))
                                .child(
                                    Icon::new(action_icon)
                                        .xsmall()
                                        .text_color(state_color),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .font_weight(gpui::FontWeight::SEMIBOLD)
                                        .text_color(state_color)
                                        .child(action_label),
                                ),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_xs()
                                .text_color(theme::text_secondary())
                                .whitespace_nowrap()
                                .truncate()
                                .child(cap.detail),
                        )
                        .when_some(task_context, |el, t_title| {
                            el.child(
                                div()
                                    .max_w(px(180.0))
                                    .flex_none()
                                    .px_1p5()
                                    .py_0p5()
                                    .rounded_sm()
                                    .bg(theme::bg_elevated())
                                    .border_1()
                                    .border_color(theme::hairline_border())
                                    .text_xs()
                                    .text_color(theme::text_muted())
                                    .whitespace_nowrap()
                                    .truncate()
                                    .child(t_title),
                            )
                        })
                        .when_some(cap.elapsed_secs, |el, secs| {
                            el.child(
                                h_flex()
                                    .min_w(px(48.0))
                                    .flex_none()
                                    .items_center()
                                    .justify_center()
                                    .px_1p5()
                                    .py_0p5()
                                    .rounded_sm()
                                    .bg(theme::bg_elevated())
                                    .border_1()
                                    .border_color(theme::hairline_border())
                                    .child(
                                        div()
                                            .text_xs()
                                            .font_family(cx.theme().mono_font_family.clone())
                                            .text_color(theme::text_muted())
                                            .whitespace_nowrap()
                                            .child(format_duration(secs as i64)),
                                    ),
                            )
                        })
                }))
        });

        let selected = self.chat_tab;
        let tabs = widgets::capsule_tab_bar("chat-capsule-tabs").children(ChatTab::ALL.map(|t| {
            let is_selected = t.index() == selected.index();
            let label = t.label();
            let ix = t.index();
            widgets::capsule_tab_pill(("chat-tab-pill", ix), is_selected)
                .child(label)
                .on_click(cx.listener(move |this, _, _window, cx| {
                    this.chat_tab = ChatTab::from_index(ix);
                    cx.notify();
                }))
        }));

        let prompt_anatomy_hud = self.render_prompt_anatomy_hud(cx);
        let header = h_flex()
            .flex_none()
            .w_full()
            .items_center()
            .justify_between()
            .gap_2()
            .px_3()
            .py_2()
            .child(tabs)
            .child(prompt_anatomy_hud);

        // The scrolling viewport: the selected view stacks to its natural height
        // and scrolls *within* the card, instead of growing the card and pushing
        // the input (and the whole layout) off the bottom. The hover scrollbar is
        // an absolute sibling of the scrolled content (not a child of it, or it
        // would scroll away), reading the same handle.
        let tab_start =
            std::env::var_os("HADRON_FRAME_TIMING").is_some().then(std::time::Instant::now);
        let tab_content = match selected {
            ChatTab::Chat => self.chat_view(cx).into_any_element(),
            ChatTab::Log => self.log_view(cx).into_any_element(),
            ChatTab::Stats => div()
                .id("session-scroll")
                .size_full()
                .overflow_y_scroll()
                .track_scroll(&self.stats_scroll)
                .child(self.stats_view(cx))
                .into_any_element(),
        };
        if let Some(start) = tab_start {
            hadron_lattice::term::info(
                hadron_lattice::term::Source::Chamber,
                &format!("frame render tab {}: {:?}", selected.label(), start.elapsed()),
            );
        }

        let scroll_container = div()
            .id("chat-body-scroll")
            .size_full()
            .relative()
            .child(tab_content);

        let body = div()
            .relative()
            .flex_1()
            .min_h_0()
            .child(match selected {
                ChatTab::Chat => scroll_container.vertical_scrollbar(self.list_caches.chat_state()),
                ChatTab::Log => scroll_container.vertical_scrollbar(self.list_caches.log_state()),
                ChatTab::Stats => scroll_container.vertical_scrollbar(&self.stats_scroll),
            });

        // The message box is only meaningful in Chat — you talk to the field
        // there. Log and Timeline are read-only views, so they get no input.
        let input =
            matches!(selected, ChatTab::Chat).then(|| {
                v_flex()
                    .flex_none()
                    .mx_4()
                    .mb_3()
                    // Anchor for the completion card, which is `.absolute()` above.
                    .relative()
                    // The focused Input binds Up/Down/Escape at the deepest node, so
                    // intercept those actions in the capture phase (ancestor-first)
                    // while a card is open — move the highlight / close it instead of
                    // moving the caret. Gated on `is_some()` so normal cursor movement
                    // is untouched when there is no card (advisor's trap #1).
                    .capture_action(cx.listener(|this, _: &MoveDown, window, cx| {
                        if this.completion.is_some() {
                            this.move_completion_selection(1, cx);
                            cx.stop_propagation();
                        } else if this.history_index.is_some() {
                            let state = this.input.read(cx);
                            let text = state.value().to_string();
                            let on_last_line = is_cursor_on_last_line(&text, state.cursor());
                            if on_last_line && this.navigate_prompt_history(1, window, cx) {
                                cx.stop_propagation();
                            }
                        }
                    }))
                    .capture_action(cx.listener(|this, _: &MoveUp, window, cx| {
                        if this.completion.is_some() {
                            this.move_completion_selection(-1, cx);
                            cx.stop_propagation();
                        } else {
                            let state = this.input.read(cx);
                            let text = state.value().to_string();
                            let on_line_0 = is_cursor_on_first_line(&text, state.cursor());
                            if on_line_0 && this.navigate_prompt_history(-1, window, cx) {
                                cx.stop_propagation();
                            }
                        }
                    }))
                    .capture_action(cx.listener(|this, _: &Escape, window, cx| {
                        if this.completion.take().is_some() {
                            cx.notify();
                            cx.stop_propagation();
                        } else if this.has_active_chat_find(cx) {
                            this.clear_chat_filter(window, cx);
                            cx.stop_propagation();
                        }
                    }))
                    .capture_action(cx.listener(|this, _: &IndentInline, window, cx| {
                        if this.completion.is_some() {
                            this.accept_completion(window, cx);
                            cx.stop_propagation();
                        } else if this.accept_ghost_completion(window, cx) {
                            cx.stop_propagation();
                        }
                    }))
                    .capture_action(cx.listener(|this, _: &MoveRight, window, cx| {
                        if this.completion.is_none() {
                            let (cursor, len) = {
                                let state = this.input.read(cx);
                                (state.cursor(), state.value().len())
                            };
                            if cursor >= len && this.accept_ghost_completion(window, cx) {
                                cx.stop_propagation();
                            }
                        }
                    }))
                    .on_action(cx.listener(|this, _: &Paste, window, cx| {
                        this.on_input_paste(window, cx);
                    }))
                    .when(self.completion.is_some(), |el| {
                        el.child(self.completion_card_overlay(cx))
                    })
                    .children(self.overdue_schedule_banners(cx))
                    .when_some(draft_card, |el, card| el.child(card))
                    .when_some(live_card, |el, card| el.child(card))
                    .when(!self.chat_search_open && self.list_caches.has_chat_filter(), |el| {
                        el.child(self.chat_filter_pill(cx))
                    })
                    .child({
                        let is_focused = self.input.read(cx).focus_handle(cx).is_focused(window);
                        v_flex()
                            .w_full()
                            .p_3()
                            .rounded_xl()
                            .bg(theme::input_bg())
                            .border_1()
                            .border_color(if is_focused {
                                theme::border_focus()
                            } else {
                                theme::hairline_border()
                            })
                            .when(self.composer_preview_mode, |el| {
                                let draft_text = self.input.read(cx).value().to_string();
                                if draft_text.trim().is_empty() {
                                    el.child(
                                        div()
                                            .id("composer-preview-empty")
                                            .w_full()
                                            .px_2()
                                            .py_1p5()
                                            .mb_1p5()
                                            .border_b_1()
                                            .border_color(theme::hairline_border())
                                            .text_xs()
                                            .italic()
                                            .text_color(theme::text_muted())
                                            .child("Live preview — type below to see rendered Markdown."),
                                    )
                                } else {
                                    el.child(
                                        div()
                                            .id("composer-preview-container")
                                            .w_full()
                                            .relative()
                                            .mb_1p5()
                                            .border_b_1()
                                            .border_color(theme::hairline_border())
                                            .child(
                                                div()
                                                    .id("composer-preview-content")
                                                    .w_full()
                                                    .max_h(px(COMPOSER_PREVIEW_MAX_HEIGHT_PX))
                                                    .overflow_y_scroll()
                                                    .track_scroll(&self.composer_preview_scroll)
                                                    .px_2()
                                                    .pb_2()
                                                    .child(self.markdown_body(
                                                        "composer-preview",
                                                        usize::MAX,
                                                        &draft_text,
                                                        &self.view.roster,
                                                    )),
                                            )
                                            .child(
                                                div().absolute().top_0().bottom_0().right_0().child(
                                                    Scrollbar::vertical(&self.composer_preview_scroll),
                                                ),
                                            ),
                                    )
                                }
                            })
                            .when(!self.staged_images.is_empty(), |el| {
                                el.child(self.staged_image_chips_row(cx))
                            })
                            .child({
                                let paste_entity = cx.entity();
                                Textarea::new(&self.input)
                                    .appearance(false)
                                    .bordered(false)
                                    .on_paste(move |clipboard, window, cx| {
                                        let mut raw_images = Vec::new();
                                        let mut image_paths = Vec::new();
                                        for entry in clipboard.entries() {
                                            match entry {
                                                gpui::ClipboardEntry::Image(img) => {
                                                    raw_images.push((
                                                        Some(img.format.extension().to_string()),
                                                        img.bytes.clone(),
                                                    ));
                                                }
                                                gpui::ClipboardEntry::ExternalPaths(ext) => {
                                                    for p in ext.paths() {
                                                        if is_supported_chat_image_extension(p) {
                                                            image_paths.push(p.clone());
                                                        }
                                                    }
                                                }
                                                gpui::ClipboardEntry::String(_) => {}
                                            }
                                        }
                                        if raw_images.is_empty() && image_paths.is_empty() {
                                            return false;
                                        }
                                        paste_entity.update(cx, |this, cx| {
                                            this.stage_pasted_clipboard_media(
                                                raw_images,
                                                image_paths,
                                                window,
                                                cx,
                                            );
                                        });
                                        true
                                    })
                            })
                            .when_some(
                                self.ghost_completion
                                    .clone()
                                    .filter(|_| self.completion.is_none()),
                                |el, ghost| {
                                    el.child(
                                        h_flex()
                                            .id("ghost-completion-pill")
                                            .items_center()
                                            .gap_1()
                                            .px_2()
                                            .py_0p5()
                                            .mt_1()
                                            .rounded_md()
                                            .bg(theme::glass_card())
                                            .border_1()
                                            .border_color(theme::glass_highlight())
                                            .text_xs()
                                            .text_color(theme::text_muted())
                                            .cursor_pointer()
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.accept_ghost_completion(window, cx);
                                            }))
                                            .child(
                                                div()
                                                    .px_1()
                                                    .rounded_xs()
                                                    .bg(theme::glass_highlight())
                                                    .text_color(theme::text_muted())
                                                    .child("Tab ↹"),
                                            )
                                            .child(
                                                div()
                                                    .text_color(theme::text_muted())
                                                    .truncate()
                                                    .child(format!("…{ghost}")),
                                            ),
                                    )
                                },
                            )
                            .child(
                                h_flex()
                                    .w_full()
                                    .flex_wrap()
                                    .gap_2()
                                    .justify_between()
                                    .mt_2()
                                    .items_center()
                                    .child(
                                        h_flex()
                                            .flex_wrap()
                                            .min_w_0()
                                            .gap_2()
                                            .items_center()
                                            .child(
                                                div()
                                                    .id("global-mode")
                                                    .flex_shrink_0()
                                                    .cursor_pointer()
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        this.cycle_global_mode(cx)
                                                    }))
                                                    .tooltip(|window, cx| {
                                                        Tooltip::new(
                                                            "Permission mode — F6 or click to cycle",
                                                        )
                                                        .build(window, cx)
                                                    })
                                                    .child(mode_tag(self.view.global_mode, false)),
                                            )
                                            .child(
                                                div()
                                                    .id("global-sandbox")
                                                    .flex_shrink_0()
                                                    .cursor_pointer()
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        this.cycle_sandbox_mode(cx)
                                                    }))
                                                    .tooltip(|window, cx| {
                                                        Tooltip::new(
                                                            "Sandbox confinement — F7 or click to cycle",
                                                        )
                                                        .build(window, cx)
                                                    })
                                                    .child(sandbox_tag(self.prefs.sandbox_mode)),
                                            )
                                            .child(
                                                div()
                                                    .flex_shrink_0()
                                                    .w(px(1.0))
                                                    .h(px(14.0))
                                                    .mx_0p5()
                                                    .bg(theme::hairline_border()),
                                            )
                                            .child(
                                                h_flex()
                                                    .id("picker-quark")
                                                    .flex_shrink_0()
                                                    .items_center()
                                                    .gap_1()
                                                    .px_2()
                                                    .py_0p5()
                                                    .rounded_md()
                                                    .bg(gpui::transparent_black())
                                                    .border_1()
                                                    .border_color(gpui::transparent_black())
                                                    .text_xs()
                                                    .text_color(theme::text_muted())
                                                    .hover(|s| {
                                                        s.text_color(theme::text())
                                                            .bg(theme::surface_hover())
                                                            .border_color(theme::hairline_border())
                                                    })
                                                    .cursor_pointer()
                                                    .tooltip(|window, cx| {
                                                        Tooltip::new("Mention a Quark (@)")
                                                            .build(window, cx)
                                                    })
                                                    .child(Icon::new(IconName::Bot).xsmall())
                                                    .child("@Quark")
                                                    .on_click(cx.listener(|this, _, window, cx| {
                                                        this.insert_completion_trigger("@", window, cx);
                                                    })),
                                            )
                                            .child(
                                                h_flex()
                                                    .id("picker-file")
                                                    .flex_shrink_0()
                                                    .items_center()
                                                    .gap_1()
                                                    .px_2()
                                                    .py_0p5()
                                                    .rounded_md()
                                                    .bg(gpui::transparent_black())
                                                    .border_1()
                                                    .border_color(gpui::transparent_black())
                                                    .text_xs()
                                                    .text_color(theme::text_muted())
                                                    .hover(|s| {
                                                        s.text_color(theme::text())
                                                            .bg(theme::surface_hover())
                                                            .border_color(theme::hairline_border())
                                                    })
                                                    .cursor_pointer()
                                                    .tooltip(|window, cx| {
                                                        Tooltip::new("Reference a workspace file (@)")
                                                            .build(window, cx)
                                                    })
                                                    .child(Icon::new(IconName::File).xsmall())
                                                    .child("@File")
                                                    .on_click(cx.listener(|this, _, window, cx| {
                                                        this.insert_completion_trigger("@", window, cx);
                                                    })),
                                            )
                                            .child(
                                                h_flex()
                                                    .id("picker-command")
                                                    .flex_shrink_0()
                                                    .items_center()
                                                    .gap_1()
                                                    .px_2()
                                                    .py_0p5()
                                                    .rounded_md()
                                                    .bg(gpui::transparent_black())
                                                    .border_1()
                                                    .border_color(gpui::transparent_black())
                                                    .text_xs()
                                                    .text_color(theme::text_muted())
                                                    .hover(|s| {
                                                        s.text_color(theme::text())
                                                            .bg(theme::surface_hover())
                                                            .border_color(theme::hairline_border())
                                                    })
                                                    .cursor_pointer()
                                                    .tooltip(|window, cx| {
                                                        Tooltip::new("Insert a slash command (/)")
                                                            .build(window, cx)
                                                    })
                                                    .child(Icon::new(IconName::SquareTerminal).xsmall())
                                                    .child("/Command")
                                                    .on_click(cx.listener(|this, _, window, cx| {
                                                        this.insert_completion_trigger("/", window, cx);
                                                    })),
                                            )
                                            .child(
                                                h_flex()
                                                    .id("composer-attach-image")
                                                    .flex_shrink_0()
                                                    .items_center()
                                                    .gap_1()
                                                    .px_2()
                                                    .py_0p5()
                                                    .rounded_md()
                                                    .bg(gpui::transparent_black())
                                                    .border_1()
                                                    .border_color(gpui::transparent_black())
                                                    .text_xs()
                                                    .text_color(theme::text_muted())
                                                    .hover(|s| {
                                                        s.text_color(theme::text())
                                                            .bg(theme::surface_hover())
                                                            .border_color(theme::hairline_border())
                                                    })
                                                    .cursor_pointer()
                                                    .tooltip(|window, cx| {
                                                        Tooltip::new(
                                                            "Attach image (PNG, JPEG, WebP, GIF, BMP)",
                                                        )
                                                        .build(window, cx)
                                                    })
                                                    .child(Icon::new(IconName::Plus).xsmall())
                                                    .child("Attach")
                                                    .on_click(cx.listener(|this, _, window, cx| {
                                                        this.pick_chat_images(window, cx);
                                                    })),
                                            )
                                            .child(
                                                h_flex()
                                                    .id("composer-preview-toggle")
                                                    .flex_shrink_0()
                                                    .items_center()
                                                    .gap_1()
                                                    .px_2()
                                                    .py_0p5()
                                                    .rounded_md()
                                                    .bg(if self.composer_preview_mode {
                                                        theme::bg_elevated().into()
                                                    } else {
                                                        gpui::transparent_black()
                                                    })
                                                    .border_1()
                                                    .border_color(if self.composer_preview_mode {
                                                        theme::accent().opacity(0.45).into()
                                                    } else {
                                                        gpui::transparent_black()
                                                    })
                                                    .text_xs()
                                                    .text_color(if self.composer_preview_mode {
                                                        theme::accent().into()
                                                    } else {
                                                        theme::text_muted()
                                                    })
                                                    .hover(|s| {
                                                        s.text_color(theme::text())
                                                            .bg(theme::surface_hover())
                                                            .border_color(theme::hairline_border())
                                                    })
                                                    .cursor_pointer()
                                                    .tooltip(|window, cx| {
                                                        Tooltip::new("Toggle live Markdown preview")
                                                            .build(window, cx)
                                                    })
                                                    .child(Icon::new(if self.composer_preview_mode { IconName::EyeOff } else { IconName::Eye }).xsmall())
                                                    .child("Preview")
                                                    .on_click(cx.listener(|this, _, window, cx| {
                                                        this.composer_preview_mode = !this.composer_preview_mode;
                                                        if this.composer_preview_mode {
                                                            cx.on_next_frame(window, move |this, _window, cx: &mut Context<Self>| {
                                                                let max_offset = this.composer_preview_scroll.max_offset();
                                                                this.composer_preview_scroll
                                                                    .set_offset(gpui::point(px(0.0), -max_offset.y.abs()));
                                                                cx.notify();
                                                            });
                                                        }
                                                        window.focus(&this.input.focus_handle(cx), cx);
                                                        cx.notify();
                                                    })),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .min_w_0()
                                            .max_w_full()
                                            .truncate()
                                            .text_xs()
                                            .text_color(theme::text_muted())
                                            .child(crate::vcs::format_working_dir(&self.path)),
                                    ),
                            )
                    })
            });

        // The floating chat card: darker + rounded, inset from the lighter
        // unified space that shows around it.
        let card = v_flex()
            .id("chat-pane-drop-zone")
            .flex_1()
            .min_h_0()
            .rounded(INNER_RADIUS)
            .overflow_hidden()
            // Glass: a faint top sheen + a hairline top highlight, so the dark
            // layer reads as a lit panel rather than a flat black rectangle.
            .bg(theme::glass_surface())
            .border_1()
            .border_color(if self.chat_drag_active {
                theme::border_focus()
            } else {
                theme::glass_highlight()
            })
            .drag_over::<gpui::ExternalPaths>(|style, _, _, _| {
                style.border_2().border_color(theme::border_focus())
            })
            .on_drop(cx.listener(|this, paths: &gpui::ExternalPaths, window, cx| {
                this.handle_dropped_chat_paths(paths.paths().to_vec(), window, cx);
            }))
            .child(header)
            .children(self.gluon_stopped_toast(cx))
            .children(self.permission_toast(cx))
            .child(body)
            .children(input);

        v_flex()
            .w_full()
            .h_full()
            .min_h_0()
            .p_2()
            // No fill here: the ambient field is the backdrop, so the card reads as a
            // single pane of glass floating on it. A second fill would stack with the
            // card's translucent glass and hide the field; the p_2 gutter shows it.
            .child(card)
    }

    /// Render removable staged screenshot chips above the composer textarea.
    fn staged_image_chips_row(&self, cx: &mut Context<Self>) -> impl IntoElement {
        h_flex()
            .id("composer-staged-images")
            .w_full()
            .flex_wrap()
            .gap_2()
            .pb_2()
            .mb_2()
            .border_b_1()
            .border_color(theme::hairline_border())
            .children(self.staged_images.iter().enumerate().map(|(ix, img)| {
                let filename = std::path::Path::new(&img.rel_path)
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| img.rel_path.clone());
                let meta = format_staged_image_meta(img);
                h_flex()
                    .id(SharedString::from(format!("staged-img-chip-{ix}")))
                    .items_center()
                    .gap_2()
                    .p_1p5()
                    .rounded_lg()
                    .bg(theme::glass_card())
                    .border_1()
                    .border_color(theme::glass_highlight())
                    .max_w(px(260.0))
                    .child(
                        gpui::img(img.abs_path.clone())
                            .size(px(36.0))
                            .flex_shrink_0()
                            .rounded_md()
                            .object_fit(gpui::ObjectFit::Cover),
                    )
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap_0p5()
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .text_color(theme::text())
                                    .truncate()
                                    .child(filename),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(theme::text_muted())
                                    .truncate()
                                    .child(meta),
                            ),
                    )
                    .child(
                        div()
                            .id(SharedString::from(format!("staged-img-remove-{ix}")))
                            .flex_shrink_0()
                            .p_0p5()
                            .rounded_sm()
                            .cursor_pointer()
                            .text_color(theme::text_muted())
                            .hover(|s| {
                                s.text_color(theme::text())
                                    .bg(theme::surface_hover())
                            })
                            .tooltip(|window, cx| {
                                Tooltip::new("Remove image").build(window, cx)
                            })
                            .child(Icon::new(IconName::Close).xsmall())
                            .on_click(cx.listener(move |this, _, _window, cx| {
                                this.remove_staged_image(ix, cx);
                            })),
                    )
            }))
    }

    /// Renders actionable banner pills for overdue scheduled tasks requiring confirmation (`MissedPolicy::Ask`).
    pub(super) fn overdue_schedule_banners(&self, cx: &mut Context<Self>) -> Vec<impl IntoElement> {
        if self.overdue_schedule_jobs.is_empty() {
            return Vec::new();
        }
        let repo_root = crate::vcs::repo_root_of(&self.path).to_path_buf();
        let mut banners = Vec::with_capacity(self.overdue_schedule_jobs.len());

        for (job_id, job_name, job_task, due_formatted) in &self.overdue_schedule_jobs {
            let job_id = job_id.clone();
            let job_name = job_name.clone();
            let job_task = job_task.clone();
            let due_formatted = due_formatted.clone();

            let run_id = job_id.clone();
            let run_root = repo_root.clone();
            let skip_id = job_id.clone();
            let skip_root = repo_root.clone();

            let banner = h_flex()
                .id(format!("overdue-schedule-banner-{}", job_id))
                .w_full()
                .items_center()
                .justify_between()
                .gap_3()
                .px_3()
                .py_2()
                .mb_2()
                .rounded_xl()
                .bg(theme::bg_elevated())
                .border_1()
                .border_color(theme::warning().opacity(0.35))
                .child(
                    h_flex()
                        .items_center()
                        .gap_2()
                        .min_w_0()
                        .child(
                            Icon::new(IconName::Info)
                                .xsmall()
                                .text_color(theme::warning()),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(theme::text())
                                .child(format!(
                                    "Scheduled task '{}' (`{}`) is overdue (due {} UTC)",
                                    job_name, job_task, due_formatted
                                )),
                        ),
                )
                .child(
                    h_flex()
                        .items_center()
                        .gap_2()
                        .flex_shrink_0()
                        .child(
                            h_flex()
                                .id(format!("run-scheduled-btn-{}", job_id))
                                .items_center()
                                .px_2()
                                .py_0p5()
                                .rounded_md()
                                .bg(theme::accent())
                                .text_xs()
                                .text_color(theme::text())
                                .hover(|s| s.opacity(0.85))
                                .cursor_pointer()
                                .child("Run Now")
                                .on_click(cx.listener(move |this, _, _window, cx| {
                                    this.run_scheduled_job(&run_id, &run_root, cx);
                                })),
                        )
                        .child(
                            h_flex()
                                .id(format!("skip-scheduled-btn-{}", job_id))
                                .items_center()
                                .px_2()
                                .py_0p5()
                                .rounded_md()
                                .bg(theme::glass_card())
                                .border_1()
                                .border_color(theme::glass_highlight())
                                .text_xs()
                                .text_color(theme::text_muted())
                                .hover(|s| s.text_color(theme::text()).bg(theme::glass_highlight()))
                                .cursor_pointer()
                                .child("Skip")
                                .on_click(cx.listener(move |this, _, _window, cx| {
                                    this.skip_scheduled_job(&skip_id, &skip_root, cx);
                                })),
                        ),
                );

            banners.push(banner);
        }

        banners
    }

    /// Render the interactive NUX Onboarding & Readiness Card when the chat history is empty.
    pub(super) fn render_onboarding_card(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let git_ready =
            self.git_ready || self.git_branches.as_ref().is_some_and(|b| !b.is_empty());
        let readiness = compute_onboarding_readiness(git_ready, &self.resolved_team);

        let git_row = if readiness.git_ready {
            v_flex()
                .id("nux-git-ready-row")
                .w_full()
                .p_3()
                .rounded_lg()
                .bg(theme::bg_elevated())
                .border_1()
                .border_color(theme::success().opacity(0.35))
                .child(
                    h_flex()
                        .w_full()
                        .items_start()
                        .gap_2p5()
                        .min_w_0()
                        .child(
                            Icon::new(IconName::CircleCheck)
                                .small()
                                .text_color(theme::success()),
                        )
                        .child(
                            v_flex()
                                .flex_1()
                                .min_w_0()
                                .gap_0p5()
                                .child(
                                    div()
                                        .text_xs()
                                        .font_weight(gpui::FontWeight::BOLD)
                                        .text_color(theme::text())
                                        .child("1. Git Worktree Physics Ready"),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(theme::text_muted())
                                        .child(
                                            "Repository initialized with base commit — Quarks operate in isolated `.hadron/trees/`.",
                                        ),
                                ),
                        ),
                )
        } else {
            v_flex()
                .id("nux-git-missing-row")
                .w_full()
                .gap_2p5()
                .p_3()
                .rounded_lg()
                .bg(theme::bg_elevated())
                .border_1()
                .border_color(theme::warning().opacity(0.45))
                .child(
                    h_flex()
                        .w_full()
                        .items_start()
                        .gap_2p5()
                        .min_w_0()
                        .child(
                            Icon::new(IconName::Info)
                                .small()
                                .text_color(theme::warning()),
                        )
                        .child(
                            v_flex()
                                .flex_1()
                                .min_w_0()
                                .gap_0p5()
                                .child(
                                    div()
                                        .text_xs()
                                        .font_weight(gpui::FontWeight::BOLD)
                                        .text_color(theme::text())
                                        .child("1. Git Repository Required for Quark Worktrees"),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(theme::text_muted())
                                        .child(
                                            "Initialize Git here (creates `.gitignore` + root commit on `main`) or switch folders.",
                                        ),
                                ),
                        ),
                )
                .child(
                    h_flex()
                        .w_full()
                        .flex_wrap()
                        .items_center()
                        .gap_2()
                        .pl_6()
                        .child(
                            h_flex()
                                .id("nux-init-git-btn")
                                .items_center()
                                .px_2p5()
                                .py_1()
                                .rounded_md()
                                .bg(theme::accent())
                                .text_xs()
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .text_color(theme::text())
                                .hover(|s| s.opacity(0.88))
                                .cursor_pointer()
                                .child("Initialize Git Repository")
                                .on_click(cx.listener(|this, _, _window, cx| {
                                    this.init_git_from_onboarding(cx);
                                })),
                        )
                        .child(
                            h_flex()
                                .id("nux-select-folder-btn")
                                .items_center()
                                .px_2p5()
                                .py_1()
                                .rounded_md()
                                .bg(theme::glass_card())
                                .border_1()
                                .border_color(theme::glass_highlight())
                                .text_xs()
                                .text_color(theme::text_secondary())
                                .hover(|s| s.text_color(theme::text()).bg(theme::glass_highlight()))
                                .cursor_pointer()
                                .child("Select Folder…")
                                .on_click(cx.listener(|this, _, _window, cx| {
                                    this.open_workspace(cx);
                                })),
                        ),
                )
        };

        let swarm_row = if let Some((orch_id, vendor, model)) = readiness.orchestrator_badge {
            let orch_id_click = orch_id.clone();
            v_flex()
                .id("nux-swarm-ready-row")
                .w_full()
                .gap_2p5()
                .p_3()
                .rounded_lg()
                .bg(theme::bg_elevated())
                .border_1()
                .border_color(theme::success().opacity(0.35))
                .child(
                    h_flex()
                        .w_full()
                        .items_start()
                        .gap_2p5()
                        .min_w_0()
                        .child(
                            Icon::new(IconName::CircleCheck)
                                .small()
                                .text_color(theme::success()),
                        )
                        .child(
                            v_flex()
                                .flex_1()
                                .min_w_0()
                                .gap_0p5()
                                .child(
                                    div()
                                        .text_xs()
                                        .font_weight(gpui::FontWeight::BOLD)
                                        .text_color(theme::text())
                                        .child(format!(
                                            "2. Swarm Seated ({} Active Quark{})",
                                            readiness.active_quark_count,
                                            if readiness.active_quark_count == 1 { "" } else { "s" }
                                        )),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(theme::text_muted())
                                        .child(
                                            "Primary @orchestrator routes tasks across worker Quarks automatically.",
                                        ),
                                ),
                        ),
                )
                .child(
                    h_flex()
                        .w_full()
                        .flex_wrap()
                        .items_center()
                        .gap_2()
                        .pl_6()
                        .child(
                            h_flex()
                                .id("nux-orchestrator-model-badge")
                                .items_center()
                                .gap_1p5()
                                .px_2p5()
                                .py_1()
                                .rounded_full()
                                .bg(theme::glass_card())
                                .border_1()
                                .border_color(theme::accent().opacity(0.5))
                                .text_xs()
                                .text_color(theme::accent())
                                .cursor_pointer()
                                .hover(|s| s.bg(theme::surface_hover()))
                                .child(Icon::new(IconName::Bot).xsmall())
                                .child(format!("@{orch_id} · {vendor} · {model}"))
                                .on_click(cx.listener(move |this, _, _window, cx| {
                                    this.open_quark_info(orch_id_click.clone(), InfoTab::Home, cx);
                                })),
                        )
                        .child(
                            h_flex()
                                .id("nux-add-more-quarks-btn")
                                .items_center()
                                .px_2p5()
                                .py_1()
                                .rounded_md()
                                .bg(theme::glass_card())
                                .border_1()
                                .border_color(theme::glass_highlight())
                                .text_xs()
                                .text_color(theme::text_secondary())
                                .hover(|s| s.text_color(theme::text()).bg(theme::glass_highlight()))
                                .cursor_pointer()
                                .child("Add Quark…")
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.open_provider_wizard(window, cx);
                                })),
                        ),
                )
        } else {
            v_flex()
                .id("nux-swarm-missing-row")
                .w_full()
                .gap_2p5()
                .p_3()
                .rounded_lg()
                .bg(theme::bg_elevated())
                .border_1()
                .border_color(theme::warning().opacity(0.45))
                .child(
                    h_flex()
                        .w_full()
                        .items_start()
                        .gap_2p5()
                        .min_w_0()
                        .child(
                            Icon::new(IconName::Bot)
                                .small()
                                .text_color(theme::warning()),
                        )
                        .child(
                            v_flex()
                                .flex_1()
                                .min_w_0()
                                .gap_0p5()
                                .child(
                                    div()
                                        .text_xs()
                                        .font_weight(gpui::FontWeight::BOLD)
                                        .text_color(theme::text())
                                        .child("2. Onboard Your First Quark (@orchestrator)"),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(theme::text_muted())
                                        .child(
                                            "Auto-detect installed CLI agents & API keys (first Quark becomes @orchestrator) or configure manually.",
                                        ),
                                ),
                        ),
                )
                .child(
                    h_flex()
                        .w_full()
                        .flex_wrap()
                        .items_center()
                        .gap_2()
                        .pl_6()
                        .child(
                            h_flex()
                                .id("nux-auto-detect-quarks-btn")
                                .items_center()
                                .px_2p5()
                                .py_1()
                                .rounded_md()
                                .bg(theme::accent())
                                .text_xs()
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .text_color(theme::text())
                                .hover(|s| s.opacity(0.88))
                                .cursor_pointer()
                                .child("Auto-Detect Agents & Keys")
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.auto_detect_and_seed_quarks(window, cx);
                                })),
                        )
                        .child(
                            h_flex()
                                .id("nux-configure-providers-btn")
                                .items_center()
                                .px_2p5()
                                .py_1()
                                .rounded_md()
                                .bg(theme::glass_card())
                                .border_1()
                                .border_color(theme::glass_highlight())
                                .text_xs()
                                .text_color(theme::text_secondary())
                                .hover(|s| s.text_color(theme::text()).bg(theme::glass_highlight()))
                                .cursor_pointer()
                                .child("Configure Providers…")
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.open_provider_wizard(window, cx);
                                })),
                        ),
                )
        };

        let starter_prompts = [
            (
                "nux-starter-map",
                "Map Architecture",
                "@orchestrator Map this repository and summarize its architecture.",
            ),
            (
                "nux-starter-debate",
                "Start Debate",
                "/debate Evaluate architectural options and trade-offs for ",
            ),
            (
                "nux-starter-brainstorm",
                "Brainstorm Feature",
                "/brainstorm Let's design and plan ",
            ),
        ];

        v_flex()
            .id("nux-onboarding-card")
            .size_full()
            .items_center()
            .justify_center()
            .p_6()
            .child(
                v_flex()
                    .w_full()
                    .max_w(px(680.0))
                    .gap_4()
                    .p_5()
                    .rounded_xl()
                    .bg(theme::glass_card())
                    .border_1()
                    .border_color(theme::glass_highlight())
                    .child(
                        v_flex()
                            .gap_1()
                            .child(
                                div()
                                    .text_base()
                                    .font_weight(gpui::FontWeight::BOLD)
                                    .text_color(theme::text())
                                    .child("Welcome to Hadron"),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(theme::text_muted())
                                    .child(
                                        "Zero-config swarm setup for beginners and power users (`hadron init`). Complete the checklist below or type a message to begin.",
                                    ),
                            ),
                    )
                    .child(git_row)
                    .child(swarm_row)
                    .child(
                        v_flex()
                            .gap_2()
                            .pt_1()
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(theme::text_secondary())
                                    .child("3. Quick-Start Missions"),
                            )
                            .child(
                                h_flex()
                                    .flex_wrap()
                                    .gap_2()
                                    .children(starter_prompts.into_iter().map(
                                        |(btn_id, label, prompt_text)| {
                                            h_flex()
                                                .id(btn_id)
                                                .items_center()
                                                .gap_1p5()
                                                .px_2p5()
                                                .py_1()
                                                .rounded_md()
                                                .bg(theme::bg_elevated())
                                                .border_1()
                                                .border_color(theme::glass_highlight())
                                                .text_xs()
                                                .text_color(theme::text_secondary())
                                                .hover(|s| {
                                                    s.text_color(theme::text())
                                                        .bg(theme::glass_highlight())
                                                })
                                                .cursor_pointer()
                                                .child(label)
                                                .on_click(cx.listener(
                                                    move |this, _, window, cx| {
                                                        this.fill_starter_prompt(
                                                            prompt_text, window, cx,
                                                        );
                                                    },
                                                ))
                                        },
                                    )),
                            ),
                    ),
            )
    }

    /// The Chat tab: the conversation only (message events), styled like a chat
    /// with each author's avatar and name.
    pub(super) fn chat_view(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let search_bar = self.chat_search_open.then(|| self.chat_find_bar(cx));

        if self.list_caches.chat_ixs().is_empty() {
            // An active find that matches nothing is not an empty session: keep the
            // onboarding card for sessions that really have no chat yet.
            if self.list_caches.has_chat_filter()
                && self.view.messages.iter().any(|m| m.is_chat())
            {
                let detail = chat_empty_filter_message(
                    self.list_caches.chat_query(),
                    self.list_caches.chat_role(),
                );
                return v_flex()
                    .size_full()
                    .p_4()
                    .gap_3()
                    .children(search_bar)
                    .child(
                        widgets::empty_state(
                            Some(IconName::Search),
                            "No matching messages",
                            detail,
                        )
                        .child(
                            div().pt_1().child(
                                widgets::chip_button("chat-empty-clear-filters")
                                    .rounded_full()
                                    .px_2p5()
                                    .py_1()
                                    .text_color(theme::accent())
                                    .border_color(theme::accent().opacity(0.4))
                                    .tooltip(|window, cx| {
                                        Tooltip::new("Reset chat search and role filters (Esc)")
                                            .build(window, cx)
                                    })
                                    .child("Clear filters")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.clear_chat_filter(window, cx);
                                        window.focus(&this.input.focus_handle(cx), cx);
                                    })),
                            ),
                        ),
                    )
                    .into_any_element();
            }
            if let Some(bar) = search_bar {
                return v_flex()
                    .size_full()
                    .p_4()
                    .child(bar)
                    .child(self.render_onboarding_card(cx))
                    .into_any_element();
            }
            return self.render_onboarding_card(cx).into_any_element();
        }

        let weak_view = cx.entity().downgrade();
        let local_offset = *chrono::Local::now().offset();
        let today = chrono::Local::now().date_naive();
        let chat_items_below = list_items_below_viewport(self.list_caches.chat_state());

        // Wrap the virtual list with padding and an optional inline find bar + floating jump pill
        v_flex()
            .size_full()
            .p_4()
            .children(search_bar)
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .child(
                        gpui::list(self.list_caches.chat_state().clone(), move |ix, _window, cx| {
                            if let Some(view) = weak_view.upgrade() {
                                let this = view.read(cx);
                                if let Some(&real_ix) = this.list_caches.chat_ixs().get(ix) {
                                    if let Some(m) = this.view.messages.get(real_ix) {
                                        let mut add_divider = false;
                                        let m_date = m.ts.with_timezone(&local_offset).date_naive();
                                        if ix > 0 {
                                            if let Some(&prev_real_ix) = this.list_caches.chat_ixs().get(ix - 1) {
                                                if let Some(prev_m) = this.view.messages.get(prev_real_ix) {
                                                    if prev_m.ts.with_timezone(&local_offset).date_naive() != m_date {
                                                        add_divider = true;
                                                    }
                                                }
                                            }
                                        } else {
                                            add_divider = true;
                                        }

                                        let mut row = div().w_full().pb(px(16.0));
                                        if add_divider {
                                            let label = crate::model::date_divider_label(
                                                m_date,
                                                today,
                                            );
                                            row = row.child(
                                                div().flex().items_center().justify_center().pt_2().pb_6().child(
                                                    div().text_sm().font_weight(gpui::FontWeight::BOLD).text_color(theme::text_muted()).child(label)
                                                )
                                            );
                                        }

                                        return row
                                            .child(this.chat_message_row(
                                                &this.resolve_identity(&m.from),
                                                m,
                                                real_ix,
                                                &this.view.roster,
                                                local_offset,
                                                &cx.theme().mono_font_family,
                                                view.clone(),
                                            ))
                                            .into_any_element();
                                    }
                                }
                                div().into_any_element()
                            } else {
                                div().into_any_element()
                            }
                        })
                        .size_full(),
                    )
                    .when_some(chat_items_below, |el, items_below| {
                        el.child(self.jump_to_latest_pill(
                            "chat-jump-to-latest",
                            "Scroll to the latest chat message",
                            items_below,
                            |this, window, cx| this.scroll_chat_to_latest(window, cx),
                            cx,
                        ))
                    }),
            )
            .into_any_element()
    }

        /// Dedicated inline Chat Find bar (toggled by `Ctrl+F` / `Cmd+F`), mirroring
    /// `log_filter_bar` so searching chat never clobbers an unsent draft in `self.input`.
    fn chat_find_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let shown = self.list_caches.chat_ixs().len();
        let total = self.view.messages.iter().filter(|m| m.is_chat()).count();
        let selected_role = self.list_caches.chat_role();
        let has_active_filter = self.list_caches.has_chat_filter()
            || !self.chat_search_input.read(cx).value().is_empty();
        v_flex()
            .id("chat-find-bar")
            .flex_none()
            .w_full()
            .gap_1p5()
            .px_2p5()
            .py_1p5()
            .mb_3()
            .rounded_lg()
            .bg(theme::glass_card())
            .border_1()
            .border_color(theme::hairline_border())
            .child(
                widgets::compact_search_row(
                    div()
                        .w_full()
                        .min_w_0()
                        .capture_action(cx.listener(|this, _: &Escape, window, cx| {
                            this.clear_chat_filter(window, cx);
                            window.focus(&this.input.focus_handle(cx), cx);
                            cx.stop_propagation();
                        }))
                        .child(Input::new(&self.chat_search_input).xsmall().w_full()),
                    Some(
                        h_flex()
                            .flex_none()
                            .items_center()
                            .gap_1p5()
                            .child(
                                div()
                                    .flex_none()
                                    .text_xs()
                                    .text_color(theme::text_muted())
                                    .child(format!("{shown} / {total}")),
                            )
                            .when(has_active_filter, |el| {
                                el.child(
                                    widgets::chip_button("chat-search-clear")
                                        .tooltip(|window, cx| {
                                            Tooltip::new("Clear search query & role filter")
                                                .build(window, cx)
                                        })
                                        .child("Clear")
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.clear_chat_search_query_keep_open(window, cx);
                                        })),
                                )
                            })
                            .child(
                                widgets::search_clear_button(
                                    "chat-search-close",
                                    "Close search (Esc)",
                                )
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.clear_chat_filter(window, cx);
                                    window.focus(&this.input.focus_handle(cx), cx);
                                })),
                            )
                            .into_any_element(),
                    ),
                )
                .w_full(),
            )
            .child(
                h_flex()
                    .w_full()
                    .gap_1()
                    .flex_wrap()
                    .children(crate::model::ChatRoleFilter::ALL.map(|role| {
                        let is_selected = role == selected_role;
                        widgets::chip_button(SharedString::from(format!(
                            "chat-role-pill-{}",
                            role.label().to_lowercase()
                        )))
                        .rounded_full()
                        .when(is_selected, |s| {
                            s.bg(theme::bg_elevated())
                                .text_color(theme::accent())
                                .font_weight(gpui::FontWeight::BOLD)
                                .border_color(theme::accent().opacity(0.45))
                        })
                        .child(role.label())
                        .on_click(cx.listener(move |this, _, _window, cx| {
                            this.set_chat_role_filter(role, cx);
                        }))
                    })),
            )
    }

    /// Shared floating "Jump to latest" pill anchored bottom-right (omitting `left_0`
    /// so pointer events pass through everywhere outside the pill footprint).
    fn jump_to_latest_pill(
        &self,
        id: &'static str,
        tooltip_text: &'static str,
        items_below: usize,
        on_jump: fn(&mut Self, &mut Window, &mut Context<Self>),
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let label = format_jump_to_latest_label(items_below);
        div()
            .absolute()
            .bottom_2()
            .right_3()
            .child(
                widgets::chip_button(id)
                    .rounded_full()
                    .px_3()
                    .py_1()
                    .bg(theme::glass_card())
                    .border_color(theme::accent().opacity(0.55))
                    .text_color(theme::text())
                    .hover(|s| s.bg(jump_to_latest_hover_bg()).border_color(theme::accent()))
                    .tooltip(move |window, cx| Tooltip::new(tooltip_text).build(window, cx))
                    .child(label)
                    .child(Icon::new(IconName::ArrowDown).xsmall().text_color(theme::accent()))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        on_jump(this, window, cx);
                    })),
            )
    }

    /// The Log tab: every event on the field, compact (the raw activity).
    pub(super) fn log_view(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        if self.view.messages.is_empty() {
            return v_flex().gap_3().p_4()
                .child(empty_hint("The field is empty."))
                .into_any_element();
        }

        let weak_view = cx.entity().downgrade();
        let local_offset = *chrono::Local::now().offset();
        let today = chrono::Local::now().date_naive();
        let filter_bar = self.log_filter_bar(cx);

        if self.list_caches.log_ixs().is_empty() {
            return v_flex()
                .size_full()
                .p_3()
                .child(filter_bar)
                .child(empty_hint("No events match your filter."))
                .into_any_element();
        }

        let log_items_below = list_items_below_viewport(self.list_caches.log_state());

        v_flex()
            .size_full()
            .p_3()
            .child(filter_bar)
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .child(
                        gpui::list(self.list_caches.log_state().clone(), move |list_ix, _window, cx| {
                    if let Some(view) = weak_view.upgrade() {
                        let this = view.read(cx);
                        // `ix` is the row's index in `view.messages` (what `log_expanded`
                        // and the element ids key on); `list_ix` is its filtered position.
                        let Some(&ix) = this.list_caches.log_ixs().get(list_ix) else {
                            return div().into_any_element();
                        };
                        if let Some(m) = this.view.messages.get(ix) {
                            let mut add_divider = false;
                            let m_date = m.ts.with_timezone(&local_offset).date_naive();
                            if list_ix > 0 {
                                if let Some(prev_m) = this
                                    .list_caches
                                    .log_ixs()
                                    .get(list_ix - 1)
                                    .and_then(|&prev_ix| this.view.messages.get(prev_ix))
                                {
                                    if prev_m.ts.with_timezone(&local_offset).date_naive() != m_date {
                                        add_divider = true;
                                    }
                                }
                            } else {
                                add_divider = true;
                            }

                            let mut row = v_flex().w_full();
                            if add_divider {
                                let label = crate::model::date_divider_label(
                                    m_date,
                                    today,
                                );
                                row = row.child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .pt_3()
                                        .pb_2()
                                        .child(
                                            div()
                                                .text_xs()
                                                .font_weight(gpui::FontWeight::BOLD)
                                                .text_color(theme::text_muted())
                                                .child(label),
                                        ),
                                );
                            }

                            let expanded = this.log_expanded.contains(&ix);
                            let from_id = this.resolve_identity(&m.from);
                            let to_id = m.to.as_deref().map(|t| this.resolve_identity(t));
                            let human_name = this.resolve_identity("human").name;
                            let identity_fp = compute_markdown_identity_fingerprint(
                                &this.view.roster,
                                &human_name,
                            );
                            let resolved_body = this.log_resolved_mentions.borrow_mut().get_or_resolve(
                                ix,
                                &m.body,
                                identity_fp,
                                || {
                                    let repo_root = crate::vcs::repo_root_of(&this.path);
                                    resolve_mention_names_with_files(
                                        &m.body,
                                        &this.view.roster,
                                        Some(repo_root),
                                        Some(&human_name),
                                        &this.file_tree_paths,
                                    )
                                },
                            );
                            let entity = view.clone();
                            let msg_body = m.body.clone();
                            return row
                                .child(
                                    div()
                                        .id(SharedString::from(format!("log-row-{ix}")))
                                        .cursor_pointer()
                                        .on_click({
                                            let ent = entity.clone();
                                            move |_, window, cx| {
                                                // If the user has highlighted text (e.g. mouse drag selection), don't toggle row expansion
                                                if !gpui_base::TextSelection::selected_text(window, cx).trim().is_empty() {
                                                    return;
                                                }
                                                ent.update(cx, |this, cx| {
                                                    if !this.log_expanded.remove(&ix) {
                                                        this.log_expanded.insert(ix);
                                                    }
                                                    cx.notify();
                                                });
                                            }
                                        })
                                        .context_menu({
                                            let text = msg_body.clone();
                                            let ent = view.clone();
                                            let event_line = m.format_event_line(&local_offset);
                                            let event_json = m.to_json();
                                            move |mut menu, window, cx| {
                                                let sel = gpui_base::TextSelection::selected_text(window, cx);
                                                if !sel.trim().is_empty() {
                                                    let ent_c = ent.clone();
                                                    let sel_text = sel.clone();
                                                    menu = menu.item(PopupMenuItem::new("Copy Selected Text").on_click(
                                                        move |_, window, cx| {
                                                            let to_copy = {
                                                                let cur = gpui_base::TextSelection::selected_text(window, cx);
                                                                if !cur.is_empty() {
                                                                    cur
                                                                } else {
                                                                    sel_text.clone()
                                                                }
                                                            };
                                                            ent_c.update(cx, |this, cx| {
                                                                this.handle_context_menu_action(
                                                                    ContextMenuAction::CopyText(to_copy),
                                                                    cx,
                                                                );
                                                            });
                                                            window.refresh();
                                                        },
                                                    ));
                                                }
                                                let ent_line = ent.clone();
                                                let line_copy = event_line.clone();
                                                menu = menu.item(PopupMenuItem::new("Copy Event Line").on_click(
                                                    move |_, window, cx| {
                                                        let to_copy = line_copy.clone();
                                                        ent_line.update(cx, |this, cx| {
                                                            this.handle_context_menu_action(
                                                                ContextMenuAction::CopyText(to_copy),
                                                                cx,
                                                            );
                                                        });
                                                        window.refresh();
                                                    },
                                                ));
                                                let ent_m = ent.clone();
                                                let log_text = text.clone();
                                                menu = menu.item(PopupMenuItem::new("Copy Log Message").on_click(
                                                    move |_, window, cx| {
                                                        let to_copy = log_text.clone();
                                                        ent_m.update(cx, |this, cx| {
                                                            this.handle_context_menu_action(
                                                                ContextMenuAction::CopyText(to_copy),
                                                                cx,
                                                            );
                                                        });
                                                        window.refresh();
                                                    },
                                                ));
                                                let ent_j = ent.clone();
                                                let json_copy = event_json.clone();
                                                menu.item(PopupMenuItem::new("Copy Event as JSON").on_click(
                                                    move |_, window, cx| {
                                                        let to_copy = json_copy.clone();
                                                        ent_j.update(cx, |this, cx| {
                                                            this.handle_context_menu_action(
                                                                ContextMenuAction::CopyText(to_copy),
                                                                cx,
                                                            );
                                                        });
                                                        window.refresh();
                                                    },
                                                ))
                                            }
                                        })
                                        .child(log_row(ix, m, expanded, &from_id, to_id.as_ref(), &resolved_body, local_offset, &cx.theme().mono_font_family)),
                                )
                                .into_any_element();
                        }
                        div().into_any_element()
                    } else {
                        div().into_any_element()
                    }
                })
                .size_full(),
                    )
                    .when_some(log_items_below, |el, items_below| {
                        el.child(self.jump_to_latest_pill(
                            "log-jump-to-latest",
                            "Scroll to the latest event",
                            items_below,
                            |this, window, cx| this.scroll_log_to_latest(window, cx),
                            cx,
                        ))
                    }),
            )
            .into_any_element()
    }

    /// The Log tab's search box, kind pills, `N / M` counter and Clear. Pure display:
    /// every handler only edits in-memory filter state (`set_log_filter`).
    fn log_filter_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let shown = self.list_caches.log_ixs().len();
        let total = self.view.messages.len();
        let active = self.list_caches.has_log_filter();
        let selected = self.list_caches.log_kind();
        v_flex()
            .flex_none()
            .w_full()
            .gap_1p5()
            .pb_2()
            .child(
                widgets::compact_search_row(
                    div()
                        .w_full()
                        .min_w_0()
                        .capture_action(cx.listener(|this, _: &Escape, window, cx| {
                            if this.has_active_log_filter(cx) {
                                this.clear_log_filter(window, cx);
                            } else {
                                window.focus(&this.input.focus_handle(cx), cx);
                                cx.notify();
                            }
                            cx.stop_propagation();
                        }))
                        .child(Input::new(&self.log_search_input).xsmall().w_full()),
                    Some(
                        h_flex()
                            .flex_none()
                            .items_center()
                            .gap_1p5()
                            .child(
                                div()
                                    .flex_none()
                                    .text_xs()
                                    .text_color(theme::text_muted())
                                    .child(format!("{shown} / {total}")),
                            )
                            .when(active, |el| {
                                el.child(
                                    widgets::chip_button("log-filter-clear")
                                        .child("Clear")
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.clear_log_filter(window, cx);
                                        })),
                                )
                            })
                            .into_any_element(),
                    ),
                )
                .w_full(),
            )
            .child(
                h_flex()
                    .w_full()
                    .gap_1()
                    .flex_wrap()
                    .children(crate::model::LogKindFilter::ALL.map(|kind| {
                        let is_selected = kind == selected;
                        div()
                            .id(SharedString::from(format!("log-kind-pill-{}", kind.label())))
                            .px_2()
                            .py_0p5()
                            .rounded_full()
                            .cursor_pointer()
                            .border_1()
                            .text_xs()
                            .when(is_selected, |s| {
                                s.bg(theme::bg_elevated())
                                    .text_color(theme::accent())
                                    .font_weight(gpui::FontWeight::BOLD)
                                    .border_color(theme::hairline_border())
                            })
                            .when(!is_selected, |s| {
                                s.border_color(theme::glass_highlight())
                                    .text_color(theme::text_muted())
                                    .hover(|h| h.text_color(theme::text()))
                            })
                            .child(kind.label())
                            .on_click(cx.listener(move |this, _, _window, cx| {
                                let query = this.list_caches.log_query().to_string();
                                this.set_log_filter(query, kind, cx);
                            }))
                    })),
            )
    }

    /// The status pill above the composer while `/find` narrows the chat.
    fn chat_filter_pill(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let shown = self.list_caches.chat_ixs().len();
        let total = self.view.messages.iter().filter(|m| m.is_chat()).count();
        h_flex()
            .id("chat-filter-pill")
            .w_full()
            .items_center()
            .justify_between()
            .gap_2()
            .px_3()
            .py_1()
            .mb_2()
            .rounded_lg()
            .bg(theme::glass_card())
            .border_1()
            .border_color(theme::accent().opacity(0.45))
            .text_xs()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(theme::text_secondary())
                    .child(format_chat_filter_summary(
                        shown,
                        total,
                        self.list_caches.chat_query(),
                        self.list_caches.chat_role(),
                    )),
            )
            .child(
                widgets::chip_button("chat-filter-clear")
                    .child("Clear (Esc)")
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.clear_chat_filter(window, cx);
                    })),
            )
    }

    /// Render a message body as Markdown under an element id unique to `(view, ix)`.
    ///
    /// The id is load-bearing, not decoration. `gpui_component::text::markdown()`
    /// derives its `ElementId` from `Location::caller()`, so every row rendered from
    /// one call site would share a single id — and the `TextView`'s parsed state is
    /// keyed on that id. All messages would then share one state, whose `set_text`
    /// would see different text on every message and re-parse (and re-highlight) the
    /// Markdown for every row, every frame. Distinct ids give each row its own state,
    /// so `set_text` early-returns and the parse happens once per body.
    ///
    /// Keying on the positional `ix` is sound only because the field is append-only and
    /// rendered oldest-first, so a given message keeps its index for the window's life.
    /// If rows ever get reordered or filtered, key on a stable message id instead — the
    /// cache would silently stop helping, and no test would catch the regression.
    pub(super) fn markdown_body(
        &self,
        view: &'static str,
        ix: usize,
        body: &str,
        roster: &[crate::model::RosterRow],
    ) -> impl IntoElement {
        let human_name = self.resolve_identity("human").name;
        let identity_fp = compute_markdown_identity_fingerprint(roster, &human_name);
        let mut cache = self.parsed_markdown.borrow_mut();
        let content = cache.get_or_resolve(ix, body, identity_fp, || {
            let repo_root = crate::vcs::repo_root_of(&self.path);
            let resolved = resolve_mention_names_with_files(
                body,
                roster,
                Some(repo_root),
                Some(&human_name),
                &self.file_tree_paths,
            );
            crate::syntax::annotate_bare_code_fences(&resolved)
        });

        let ui_size = self.prefs.ui_font_size.unwrap_or(14.0);
        let image_repo_root = crate::vcs::repo_root_of(&self.path).to_path_buf();
        div()
            .id(SharedString::from(format!("md-body-{view}-{ix}")))
            .w_full()
            .min_w_0()
            .text_size(px(ui_size))
            .line_height(gpui::relative(1.55))
            .child(
                gpui_component::text::TextView::markdown((view, ix), content)
                    .selectable(true)
                    .style(markdown_style(self.prefs.ui_font_size, self.prefs.code_block_word_wrap))
                    .markdown_extensions(crate::mermaid::plugin::chamber_markdown_extensions())
                    .image_source(move |uri| {
                        if let Some(abs) =
                            resolve_jailed_chat_image_uri(&image_repo_root, uri.as_ref())
                        {
                            gpui::ImageSource::from(abs)
                        } else {
                            blocked_image_source()
                        }
                    })
                    .on_link_click(crate::app::handle_chat_link_click)
                    .code_block_actions(|code_block, _window, _cx| {
                        let code = code_block.code();
                        let lang = code_block.lang();
                        let (lang_badge, line_badge) =
                            format_code_block_badge(lang.as_deref(), code.as_ref());
                        h_flex()
                            .items_center()
                            .gap_1p5()
                            .px_1()
                            .when_some(lang_badge, |el, label| {
                                el.child(
                                    div()
                                        .text_xs()
                                        .text_color(theme::text_muted())
                                        .child(label),
                                )
                            })
                            .when_some(line_badge, |el, label| {
                                el.child(
                                    div()
                                        .text_xs()
                                        .text_color(theme::text_muted().opacity(0.75))
                                        .child(label),
                                )
                            })
                            .child(
                                gpui_component::clipboard::Clipboard::new("code-copy")
                                    .value(code)
                                    .tooltip("Copy")
                                    .on_copied(|val, _window, _cx| {
                                        crate::sys::copy_to_system_clipboard(&val);
                                    }),
                            )
                    }),
            )
    }



    /// A gluon message rendered inside a severity card — the SINGLE place the
    /// accent colours live. Both the chat bubble and the Log row call this; before
    /// it, each carried its own copy of the match, which is the shape that already
    /// cost us `presence-dot-was-computed-in-three-places`.
    ///
    /// **The hue values are normalised 0..1, not degrees.** `gpui::hsla` does
    /// `h.clamp(0., 1.)` (`gpui-0.2.2/src/color.rs:338`), so the previous
    /// `hsla(40.0, …)` "amber" clamped to `1.0` — 360°, i.e. the *same red* as
    /// Error. Warning and Error were visually identical. Passing degrees here
    /// silently yields red for anything ≥ 1.
    fn severity_card(
        &self,
        severity: Option<hadron_lattice::Severity>,
        view: &'static str,
        ix: usize,
        body: &str,
        roster: &[crate::model::RosterRow],
        pad: gpui::Pixels,
    ) -> gpui::AnyElement {
        let Some(accent) = severity_accent(severity) else {
            return self.markdown_body(view, ix, body, roster).into_any_element();
        };
        div()
            .w_full()
            .p(pad)
            .rounded_lg()
            .bg(accent.opacity(0.10))
            .border_l(gpui::px(3.0))
            .border_color(accent.opacity(0.75))
            .child(self.markdown_body(view, ix, body, roster))
            .into_any_element()
    }

    pub(super) fn chat_message_row<Tz: chrono::TimeZone>(
        &self,
        id: &ResolvedIdentity,
        m: &MessageRow,
        ix: usize,
        roster: &[crate::model::RosterRow],
        tz: Tz,
        mono_font: &gpui::SharedString,
        chamber_entity: Entity<Self>,
    ) -> impl IntoElement
    where
        Tz::Offset: std::fmt::Display,
    {
        let summary = {
            let mut cache = self.turn_summaries.borrow_mut();
            if let Some(&res) = cache.get(&ix) {
                res
            } else {
                let res = turn_summary_parts(&self.view.messages, ix);
                cache.insert(ix, res);
                res
            }
        };
        let (turn_commits, turn_files) = if m.from != "human" && m.from != "gluon" {
            extract_turn_artifacts(&m.body)
        } else {
            (Vec::new(), Vec::new())
        };
        let has_summary_or_artifacts = summary.is_some_and(|(d, t)| d > 0 || t > 0)
            || !turn_commits.is_empty()
            || !turn_files.is_empty()
            || m.receipt.is_some();
        let summary_chip = has_summary_or_artifacts.then(|| {
            let mut row = h_flex().gap_1p5().items_center().flex_wrap().mb_1();
            if let Some((duration_secs, num_tools)) = summary {
                if duration_secs > 0 || num_tools > 0 {
                    let mut parts = Vec::new();
                    if duration_secs > 0 {
                        parts.push(format!("thought for {}", format_duration(duration_secs)));
                    }
                    if num_tools > 0 {
                        parts.push(format!(
                            "ran {} tool{}",
                            num_tools,
                            if num_tools == 1 { "" } else { "s" }
                        ));
                    }
                    row = row.child(
                        h_flex()
                            .gap_1p5()
                            .items_center()
                            .px_2()
                            .py_0p5()
                            .rounded_md()
                            .bg(theme::bg_surface())
                            .border_1()
                            .border_color(theme::glass_highlight())
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(theme::accent())
                                    .child("⟳"),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(theme::text_muted())
                                    .child(parts.join(" · ")),
                            ),
                    );
                }
            }
            if let Some(receipt) = m.receipt.as_ref() {
                let tint = receipt_gate_tint(receipt);
                let tip = SharedString::from(receipt_tooltip_text(receipt));
                row = row.child(
                    h_flex()
                        .id(SharedString::from(format!("turn-receipt-{ix}")))
                        .gap_1()
                        .items_center()
                        .px_1p5()
                        .py_0p5()
                        .rounded_md()
                        .bg(tint.opacity(0.12))
                        .border_1()
                        .border_color(tint.opacity(0.35))
                        .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                        .child(
                            div()
                                .text_xs()
                                .text_color(tint)
                                .child(receipt_badge_label(receipt)),
                        ),
                );
            }
            let primary_commit = turn_commits.first().cloned();
            for sha in turn_commits {
                let ent_git = chamber_entity.clone();
                let mono = mono_font.clone();
                let sha_click = sha.clone();
                let commit_tip = format!("Inspect commit {sha} diff in Git rail");
                row = row.child(
                    h_flex()
                        .id(SharedString::from(format!("turn-commit-{ix}-{sha}")))
                        .gap_1()
                        .items_center()
                        .px_1p5()
                        .py_0p5()
                        .rounded_md()
                        .bg(theme::success().opacity(0.12))
                        .border_1()
                        .border_color(theme::success().opacity(0.35))
                        .cursor_pointer()
                        .hover(|s| s.bg(theme::success().opacity(0.22)))
                        .tooltip(move |window, cx| Tooltip::new(commit_tip.clone()).build(window, cx))
                        .on_click(move |_, _window, cx| {
                            let sha_c = sha_click.clone();
                            ent_git.update(cx, |this, cx| {
                                this.open_turn_diff(Some(sha_c), None, cx);
                            });
                        })
                        .child(
                            div()
                                .text_xs()
                                .font_family(mono)
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .text_color(theme::success())
                                .child(format!("⊕ {sha}")),
                        ),
                );
            }
            for file_name in turn_files {
                let ent_diff = chamber_entity.clone();
                let mono = mono_font.clone();
                let file_click = file_name.clone();
                let commit_hint = primary_commit.clone();
                let file_tip = if let Some(ref c) = primary_commit {
                    format!("View {file_name} diff in commit {c}")
                } else {
                    format!("View {file_name} in Working Changes")
                };
                row = row.child(
                    h_flex()
                        .id(SharedString::from(format!("turn-file-{ix}-{file_name}")))
                        .gap_1()
                        .items_center()
                        .px_1p5()
                        .py_0p5()
                        .rounded_md()
                        .bg(theme::bg_surface())
                        .border_1()
                        .border_color(theme::glass_highlight())
                        .cursor_pointer()
                        .hover(|s| s.bg(theme::bg_surface_raised()))
                        .tooltip(move |window, cx| Tooltip::new(file_tip.clone()).build(window, cx))
                        .on_click(move |_, _window, cx| {
                            let f_c = file_click.clone();
                            let c_h = commit_hint.clone();
                            ent_diff.update(cx, |this, cx| {
                                this.open_turn_diff(c_h, Some(f_c), cx);
                            });
                        })
                        .child(
                            div()
                                .text_xs()
                                .font_weight(gpui::FontWeight::BOLD)
                                .text_color(theme::info())
                                .child("±"),
                        )
                        .child(
                            div()
                                .text_xs()
                                .font_family(mono)
                                .text_color(theme::text_secondary())
                                .child(file_name),
                        ),
                );
            }
            row
        });

        let msg_text = m.body.clone();
        let quote_author = id.name.trim_start_matches('@').to_string();
        let entity = chamber_entity.clone();
        let (row_gap, row_pad_y, avatar_size, bubble_pad) = match self.prefs.chat_density {
            crate::config::ChatDensity::Comfortable => (px(10.0), px(4.0), 28.0, px(12.0)),
            crate::config::ChatDensity::Compact => (px(5.0), px(1.0), 20.0, px(6.0)),
        };
        let row_group = chat_message_row_group_name(ix);
        let row_group_hover = row_group.clone();
        let hover_quote_author = quote_author.clone();
        h_flex()
            .group(row_group.clone())
            .id(row_group)
            .w_full()
            .items_start()
            .gap(row_gap)
            .py(row_pad_y)
            .context_menu(move |mut menu, window, cx| {
                let text = msg_text.clone();
                let author = quote_author.clone();
                let ent = entity.clone();
                let sel = gpui_base::TextSelection::selected_text(window, cx);
                if !sel.trim().is_empty() {
                    let ent_c = ent.clone();
                    let sel_text = sel.clone();
                    menu = menu.item(PopupMenuItem::new("Copy Selected Text").on_click(
                        move |_, window, cx| {
                            let to_copy = {
                                let cur = gpui_base::TextSelection::selected_text(window, cx);
                                if !cur.is_empty() {
                                    cur
                                } else {
                                    sel_text.clone()
                                }
                            };
                            ent_c.update(cx, |this, cx| {
                                this.handle_context_menu_action(
                                    ContextMenuAction::CopyText(to_copy),
                                    cx,
                                );
                            });
                            window.refresh();
                        },
                    ));
                }
                let ent_m = ent.clone();
                let msg_body = text.clone();
                menu = menu.item(PopupMenuItem::new("Copy Message").on_click(
                    move |_, window, cx| {
                        let to_copy = msg_body.clone();
                        ent_m.update(cx, |this, cx| {
                            this.handle_context_menu_action(
                                ContextMenuAction::CopyText(to_copy),
                                cx,
                            );
                        });
                        window.refresh();
                    },
                ));
                let ent_q = ent.clone();
                let quote_body = text.clone();
                menu = menu.item(PopupMenuItem::new("Quote / Reply").on_click(
                    move |_, window, cx| {
                        let body_c = quote_body.clone();
                        let author_c = author.clone();
                        ent_q.update(cx, |this, cx| {
                            this.quote_message_into_composer(&author_c, &body_c, window, cx);
                        });
                    },
                ));
                menu.item(PopupMenuItem::new("Promote to Nucleus Lesson").on_click(
                    move |_, window, cx| {
                        let (slug, desc) =
                            promote_lesson_fields(&text, chrono::Utc::now().timestamp());
                        ent.update(cx, |this, cx| {
                            this.handle_context_menu_action(
                                ContextMenuAction::PromoteToNucleus {
                                    slug,
                                    fact: text.clone(),
                                    description: desc,
                                },
                                cx,
                            );
                        });
                        window.refresh();
                    },
                ))
            })
            .child(identity_avatar(id, avatar_size))
            .child(
                v_flex()
                    .flex_1()
                    .w_full()
                    .min_w_0()
                    .gap_1()
                    .child(
                        h_flex()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .w_full()
                            .min_w_0()
                            .child(
                                h_flex()
                                    .flex_1()
                                    .min_w_0()
                                    .flex_wrap()
                                    .items_center()
                                    .gap_2()
                                    .child(
                                        h_flex()
                                            .flex_shrink_0()
                                            .items_center()
                                            .gap_1p5()
                                            .child(
                                                div()
                                                    .size(px(6.0))
                                                    .flex_shrink_0()
                                                    .rounded_full()
                                                    .bg(id.color),
                                            )
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .font_weight(gpui::FontWeight::BOLD)
                                                    .text_color(id.color)
                                                    .child(id.name.trim_start_matches('@').to_string()),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .flex_shrink_0()
                                            .text_xs()
                                            .text_color(theme::text_muted())
                                            .child(crate::model::format_timestamp(m.ts.with_timezone(&tz), self.prefs.timestamp_format)),
                                    )
                                    .when_some(m.to.clone(), |this, to| {
                                        let to_name = self.resolve_identity(to.trim_start_matches('@')).name;
                                        this.child(
                                            div()
                                                .min_w_0()
                                                .truncate()
                                                .text_xs()
                                                .text_color(theme::text_muted())
                                                .child(format!("→ {}", to_name.trim_start_matches('@'))),
                                        )
                                    })
                                    .when_some(m.usage.as_ref(), |this, u| {
                                        let mut parts = Vec::new();
                                        if let Some(ctx) = &u.context {
                                            parts.push(format!("ctx: {:.1}%", ctx.used_percentage));
                                        }
                                        if !u.spend.is_empty() {
                                            let fresh = u.spend.fresh().unwrap_or(0);
                                            let cached = u.spend.cached().unwrap_or(0);
                                            let cost_str = if let Some(c) = u.cost_usd() { format!(" (${:.2})", c) } else { "".to_string() };
                                            if cached > 0 {
                                                parts.push(format!(
                                                    "spent: {} fresh, {} cached{}",
                                                    fresh, cached, cost_str
                                                ));
                                            } else {
                                                parts.push(format!("spent: {} fresh{}", fresh, cost_str));
                                            }
                                        }
                                        if parts.is_empty() {
                                            this
                                        } else {
                                            this.child(
                                                div()
                                                    .min_w_0()
                                                    .truncate()
                                                    .text_xs()
                                                    .text_color(theme::text_muted())
                                                    .child(format!("({})", parts.join(" | "))),
                                            )
                                        }
                                    }),
                            )
                            .child({
                                let copy_body = m.body.clone();
                                let quote_body = m.body.clone();
                                let ent_btn = chamber_entity.clone();
                                let ent_quote = chamber_entity.clone();
                                let q_author = hover_quote_author.clone();
                                let grp = row_group_hover.clone();
                                h_flex()
                                    .flex_shrink_0()
                                    .items_center()
                                    .gap_1()
                                    .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| {
                                        cx.stop_propagation()
                                    })
                                    .child(
                                        h_flex()
                                            .id(SharedString::from(format!("quote-msg-btn-{ix}")))
                                            .invisible()
                                            .group_hover(grp, |s| s.visible())
                                            .items_center()
                                            .gap_1()
                                            .px_1p5()
                                            .py_0p5()
                                            .rounded_md()
                                            .cursor_pointer()
                                            .text_xs()
                                            .text_color(theme::text_muted())
                                            .hover(|s| {
                                                s.text_color(theme::text())
                                                    .bg(theme::surface_hover())
                                            })
                                            .tooltip(|window, cx| {
                                                Tooltip::new("Quote / Reply").build(window, cx)
                                            })
                                            .on_click(move |_, window, cx| {
                                                let body_c = quote_body.clone();
                                                let author_c = q_author.clone();
                                                ent_quote.update(cx, |this, cx| {
                                                    this.quote_message_into_composer(
                                                        &author_c, &body_c, window, cx,
                                                    );
                                                });
                                            })
                                            .child("↩")
                                            .child("Quote"),
                                    )
                                    .child(
                                        gpui_component::clipboard::Clipboard::new(
                                            SharedString::from(format!("copy-msg-btn-{ix}")),
                                        )
                                        .tooltip("Copy message text")
                                        .value(copy_body)
                                        .on_copied(move |copied, _window, cx| {
                                            crate::sys::copy_to_system_clipboard(copied.as_ref());
                                            let _ = ent_btn.update(cx, |this, cx| {
                                                this.show_toast(
                                                    ToastKind::Success,
                                                    "Copied to clipboard",
                                                    Some(2),
                                                    cx,
                                                );
                                            });
                                        }),
                                    )
                            }),
                    )
                    .when_some(summary_chip, |this, chip| this.child(chip))
                    .child(if m.kind_label == "edit" {
                        self.ast_diff_card(&m.body, mono_font).into_any_element()
                    } else {
                        self.severity_card(
                            m.severity,
                            "chat-md",
                            ix,
                            &m.body,
                            roster,
                            bubble_pad,
                        )
                        .into_any_element()
                    })
                    .when_some(
                        (m.from == "gluon")
                            .then(|| parse_skill_block_notice(&m.body))
                            .flatten(),
                        |this, notice| {
                            let resolved_team = &self.resolved_team;
                            let preceding_task = self.view.messages[..ix]
                                .iter()
                                .rev()
                                .find(|prev| {
                                    prev.kind_label == "message"
                                        && prev.from != "gluon"
                                        && (prev.to.as_deref() == Some(notice.quark_id.as_str())
                                            || prev.body.contains(&format!("@{}", notice.quark_id)))
                                })
                                .map(|prev| prev.body.clone())
                                .unwrap_or_else(|| format!("/{}", notice.skill_id));

                            let mut action_bar = h_flex()
                                .id(SharedString::from(format!("skill-block-actions-{ix}")))
                                .items_center()
                                .gap_2()
                                .flex_wrap()
                                .mt_1();

                            if let SkillBlockReason::ModeMismatch { required_mode, .. } =
                                &notice.reason
                            {
                                let req_mode = *required_mode;
                                let qid = notice.quark_id.clone();
                                let resend_body = preceding_task.clone();
                                let ent_sw = chamber_entity.clone();
                                action_bar = action_bar.child(
                                    h_flex()
                                        .id(SharedString::from(format!(
                                            "skill-block-switch-mode-{ix}"
                                        )))
                                        .cursor_pointer()
                                        .items_center()
                                        .gap_1()
                                        .px_2()
                                        .py_1()
                                        .rounded_md()
                                        .bg(theme::accent_soft())
                                        .border_1()
                                        .border_color(theme::accent().opacity(0.45))
                                        .hover(|s| s.bg(theme::accent().opacity(0.22)))
                                        .text_xs()
                                        .font_weight(gpui::FontWeight::SEMIBOLD)
                                        .text_color(theme::accent())
                                        .on_click(move |_, window, cx| {
                                            let qid_c = qid.clone();
                                            let body_c = if resend_body.starts_with('@') {
                                                resend_body.clone()
                                            } else {
                                                format!("@{qid_c} {resend_body}")
                                            };
                                            ent_sw.update(cx, |this, cx| {
                                                this.append_and_reload(
                                                    Event::new(
                                                        Actor::Human,
                                                        Some(QuarkId::new(&qid_c)),
                                                        Kind::ModeSet { mode: req_mode },
                                                    ),
                                                    cx,
                                                );
                                                this.append_and_reload(
                                                    Event::new(
                                                        Actor::Human,
                                                        None,
                                                        Kind::Message { body: body_c },
                                                    ),
                                                    cx,
                                                );
                                            });
                                            window.refresh();
                                        })
                                        .child(format!(
                                            "Switch @{} to {} mode & retry",
                                            notice.quark_id,
                                            req_mode.as_str()
                                        )),
                                );
                            }

                            for r in &self.view.roster {
                                if r.id == notice.quark_id || !r.enabled {
                                    continue;
                                }
                                let denies_skill = resolved_team
                                    .quarks
                                    .iter()
                                    .find(|s| s.id.as_str() == r.id)
                                    .is_some_and(|s| {
                                        s.deny_skills
                                            .iter()
                                            .any(|d| d.eq_ignore_ascii_case(&notice.skill_id))
                                    });
                                if denies_skill {
                                    continue;
                                }
                                let peer_id = r.id.clone();
                                let peer_label =
                                    r.display_name.as_deref().unwrap_or(&r.id).to_string();
                                let blocked_id = notice.quark_id.clone();
                                let task_src = preceding_task.clone();
                                let ent_re = chamber_entity.clone();
                                action_bar = action_bar.child(
                                    h_flex()
                                        .id(SharedString::from(format!(
                                            "skill-block-reassign-{ix}-{peer_id}"
                                        )))
                                        .cursor_pointer()
                                        .items_center()
                                        .gap_1()
                                        .px_2()
                                        .py_1()
                                        .rounded_md()
                                        .bg(theme::bg_surface())
                                        .border_1()
                                        .border_color(theme::glass_highlight())
                                        .hover(|s| s.bg(theme::bg_surface_raised()))
                                        .text_xs()
                                        .font_weight(gpui::FontWeight::MEDIUM)
                                        .text_color(theme::text_secondary())
                                        .on_click(move |_, window, cx| {
                                            let old_tag = format!("@{blocked_id}");
                                            let new_tag = format!("@{peer_id}");
                                            let body_c = if task_src.contains(&old_tag) {
                                                task_src.replacen(&old_tag, &new_tag, 1)
                                            } else {
                                                format!("{new_tag} {task_src}")
                                            };
                                            ent_re.update(cx, |this, cx| {
                                                this.append_and_reload(
                                                    Event::new(
                                                        Actor::Human,
                                                        None,
                                                        Kind::Message { body: body_c },
                                                    ),
                                                    cx,
                                                );
                                            });
                                            window.refresh();
                                        })
                                        .child(format!("Assign to @{peer_label}")),
                                );
                            }

                            this.child(action_bar)
                        },
                    )
                    .when_some(red_gate_quark(m), |this, quark| {
                        this.child(self.gate_triage_card(ix, &quark, &m.body, chamber_entity.clone()))
                    })
                    .when_some(self.view.message_event_id(ix), |this, target_event_id| {
                        this.child(self.render_reaction_bar(
                            ix,
                            target_event_id,
                            chamber_entity.clone(),
                        ))
                    }),
            )
    }

    /// Compact clickable reaction pills + hover-gated quick-react strip beneath a chat
    /// message. Active pills stay visible at all times while quick-react buttons reveal
    /// only on parent row hover via GPUI `.group(...)` + `.invisible().group_hover(...)`
    /// (zero disk I/O, zero global statics, zero layout shift).
    fn render_reaction_bar(
        &self,
        ix: usize,
        target_event_id: hadron_lattice::Ulid,
        chamber_entity: Entity<Self>,
    ) -> impl IntoElement {
        let chips = self.view.reactions_for_message(ix);
        let quick_emojis = quick_react_candidates(chips);
        let visibility = reaction_bar_visibility(chips);
        let row_group = chat_message_row_group_name(ix);

        let mut bar = h_flex()
            .id(SharedString::from(format!("chat-reactions-{ix}")))
            .w_full()
            .min_w_0()
            .flex_wrap()
            .items_center()
            .gap_1()
            .mt_0p5();

        for (chip_ix, chip) in chips.iter().enumerate() {
            let emoji_label = chip.emoji.clone();
            let emoji_click = chip.emoji.clone();
            let count_label = chip.count.to_string();
            let human_reacted = chip.human_reacted;
            let tip = SharedString::from(crate::model::format_reaction_tooltip(chip, |actor_id| {
                self.resolve_identity(actor_id).name
            }));
            let ent = chamber_entity.clone();

            let (bg, border, hover_bg, count_color): (gpui::Hsla, gpui::Hsla, gpui::Hsla, gpui::Hsla) =
                if human_reacted {
                    (
                        theme::accent_soft().into(),
                        theme::accent().opacity(0.45).into(),
                        theme::accent().opacity(0.22).into(),
                        theme::accent().into(),
                    )
                } else {
                    (
                        theme::bg_surface().into(),
                        theme::glass_highlight(),
                        theme::bg_surface_raised().into(),
                        theme::text_secondary().into(),
                    )
                };

            bar = bar.child(
                h_flex()
                    .id(SharedString::from(format!("chat-react-pill-{ix}-{chip_ix}")))
                    .flex_shrink_0()
                    .items_center()
                    .gap_1()
                    .px_1p5()
                    .py_0p5()
                    .rounded_full()
                    .bg(bg)
                    .border_1()
                    .border_color(border)
                    .cursor_pointer()
                    .hover(move |s| s.bg(hover_bg))
                    .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                    .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(move |_, _window, cx| {
                        let e = emoji_click.clone();
                        ent.update(cx, |this, cx| {
                            this.toggle_reaction(target_event_id, &e, cx);
                        });
                    })
                    .child(div().text_xs().child(emoji_label))
                    .child(
                        div()
                            .text_xs()
                            .font_weight(if human_reacted {
                                gpui::FontWeight::SEMIBOLD
                            } else {
                                gpui::FontWeight::MEDIUM
                            })
                            .text_color(count_color)
                            .child(count_label),
                    ),
            );
        }

        if visibility.mount_quick_react_strip {
            let mut quick_strip = h_flex()
                .id(SharedString::from(format!("chat-quick-react-strip-{ix}")))
                .min_w_0()
                .flex_wrap()
                .items_center()
                .gap_1()
                .invisible()
                .group_hover(row_group, |s| s.visible());

            for (q_ix, &emoji) in quick_emojis.iter().enumerate() {
                let ent = chamber_entity.clone();
                let tip = SharedString::from(format!("React with {emoji}"));
                quick_strip = quick_strip.child(
                    h_flex()
                        .id(SharedString::from(format!("chat-quick-react-{ix}-{q_ix}")))
                        .flex_shrink_0()
                        .items_center()
                        .px_1()
                        .py_0p5()
                        .rounded_full()
                        .border_1()
                        .border_color(gpui::transparent_black())
                        .opacity(0.65)
                        .cursor_pointer()
                        .hover(|s| {
                            s.opacity(1.0)
                                .bg(theme::bg_surface_raised())
                                .border_color(theme::glass_highlight())
                        })
                        .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                        .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(move |_, _window, cx| {
                            ent.update(cx, |this, cx| {
                                this.toggle_reaction(target_event_id, emoji, cx);
                            });
                        })
                        .child(div().text_xs().child(emoji)),
                );
            }

            bar = bar.child(quick_strip);
        }

        bar
    }

    /// Action bar under a red merge-gate notice. Every handler goes through an
    /// existing path: the Git rail, `post_chat_message`, or the composer — and
    /// Abandon only *prefills* `/abandon @<quark>`, keeping its two-step confirm.
    fn gate_triage_card(
        &self,
        ix: usize,
        quark: &str,
        body: &str,
        ent: Entity<Self>,
    ) -> impl IntoElement {
        let button = |id: &str, label: &'static str, is_error: bool| {
            let color = if is_error { theme::error() } else { theme::accent() };
            h_flex()
                .id(SharedString::from(format!("gate-triage-{id}-{ix}")))
                .cursor_pointer()
                .items_center()
                .px_2()
                .py_1()
                .rounded_md()
                .bg(color.opacity(0.12))
                .border_1()
                .border_color(color.opacity(0.45))
                .hover(move |s| s.bg(color.opacity(0.22)))
                .text_xs()
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(color)
                .child(label)
        };
        let (q_inspect, ent_inspect) = (quark.to_string(), ent.clone());
        let (fix_msg, ent_fix) = (gate_fix_message(quark, body), ent.clone());
        let (retry_msg, ent_retry) = (gate_retry_message(quark), ent.clone());
        let abandon_line = format!("/abandon @{quark}");
        h_flex()
            .id(SharedString::from(format!("gate-triage-{ix}")))
            .items_center()
            .gap_2()
            .flex_wrap()
            .mt_1()
            .child(button("inspect", "Inspect 3-Way Diff", false).on_click(move |_, _, cx| {
                ent_inspect.update(cx, |this, cx| this.inspect_gate_branch(&q_inspect, cx));
            }))
            .child(button("fix", "Dispatch Fix", false).on_click(move |_, _, cx| {
                ent_fix.update(cx, |this, cx| {
                    this.post_chat_message(Actor::Human, fix_msg.clone(), cx)
                });
            }))
            .child(button("retry", "Retry Gate", false).on_click(move |_, _, cx| {
                ent_retry.update(cx, |this, cx| {
                    this.post_chat_message(Actor::Human, retry_msg.clone(), cx)
                });
            }))
            .child(button("abandon", "Abandon Branch", true).on_click(move |_, window, cx| {
                ent.update(cx, |this, cx| this.prefill_chat_input(&abandon_line, window, cx));
            }))
    }

    /// Insert a completion trigger character (such as `@`) at the current input cursor position.
    pub(super) fn insert_completion_trigger(
        &mut self,
        trigger: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let value = self.input.read(cx).value().to_string();
        let cursor = clamp_cursor_to_char_boundary(&value, self.input.read(cx).cursor());
        let new_value = format!("{}{}{}", &value[..cursor], trigger, &value[cursor..]);
        let new_cursor = cursor + trigger.len();
        self.input.update(cx, |state, cx| {
            state.set_value(new_value, window, cx);
            state.set_selected_range(new_cursor..new_cursor, cx);
        });
        window.focus(&self.input.focus_handle(cx), cx);
        self.recompute_completion(cx);
        cx.notify();
    }

    /// Render an embedded AST Forge Edit-by-Hash diff card displaying target file path, 8-character blake3 hash badge, and code diff preview.
    pub(super) fn ast_diff_card(&self, body: &str, mono_font: &gpui::SharedString) -> impl IntoElement {
        let file_path = body
            .lines()
            .next()
            .and_then(|line| {
                if line.contains("path") || line.contains('/') || line.contains('.') {
                    Some(line.trim())
                } else {
                    None
                }
            })
            .unwrap_or("AST Edit");

        let hash_badge = hadron_forge::block::short_hash(body);

        v_flex()
            .w_full()
            .rounded_lg()
            .bg(theme::term_bg())
            .border_1()
            .border_color(theme::glass_highlight())
            .overflow_hidden()
            .child(
                h_flex()
                    .justify_between()
                    .items_center()
                    .px_3()
                    .py_1p5()
                    .bg(theme::bg_surface_raised())
                    .border_b_1()
                    .border_color(theme::glass_highlight())
                    .child(
                        h_flex()
                            .gap_2()
                            .items_center()
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(gpui::FontWeight::BOLD)
                                    .text_color(theme::text())
                                    .child(file_path.to_string()),
                            )
                            .child(
                                div()
                                    .px_1p5()
                                    .py_0p5()
                                    .rounded_md()
                                    .bg(theme::accent_soft())
                                    .text_xs()
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .text_color(theme::accent())
                                    .child(format!("blake3:{}", hash_badge)),
                            ),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme::text_muted())
                            .child("Edit-by-Hash"),
                    ),
            )
            .child(
                div()
                    .p_3()
                    .text_xs()
                    .font_family(mono_font.clone())
                    .text_color(theme::text_secondary())
                    .child(body.to_string()),
            )
    }

}

/// Compact inline badge label for an engine receipt: verdict + optional gate duration,
/// falling back to `"receipt"` when empty.
fn receipt_badge_label(receipt: &hadron_lattice::WorkerReceipt) -> String {
    let label = receipt.gate.display_label();
    let verdict = label.trim();
    let secs = receipt.gate_secs.filter(|s| s.is_finite() && *s >= 0.0);
    match (verdict.is_empty(), secs) {
        (false, Some(s)) => format!("{verdict} · {s:.1}s"),
        (false, None) => verdict.to_string(),
        (true, Some(s)) => format!("receipt · {s:.1}s"),
        (true, None) => "receipt".to_string(),
    }
}

/// Badge tint for an engine receipt: green when the gate passed or was already on base,
/// red when it failed, conflicted, or was rejected, muted for everything else.
fn receipt_gate_tint(receipt: &hadron_lattice::WorkerReceipt) -> gpui::Rgba {
    if receipt.gate.is_passed() {
        crate::theme::success()
    } else if receipt.gate.is_blocked() {
        crate::theme::error()
    } else {
        crate::theme::text_muted()
    }
}

/// Full receipt for the badge tooltip: one `key: value` part per line, backticks dropped.
fn receipt_tooltip_text(receipt: &hadron_lattice::WorkerReceipt) -> String {
    let display = receipt.to_display_line();
    let parts: Vec<String> = display
        .split(" | ")
        .map(|part| part.trim().replace('`', ""))
        .filter(|part| !part.is_empty())
        .collect();
    format!("Engine Receipt\n{}", parts.join("\n"))
}

fn severity_accent(severity: Option<hadron_lattice::Severity>) -> Option<gpui::Rgba> {
    match severity? {
        hadron_lattice::Severity::Error => Some(crate::theme::error()),
        hadron_lattice::Severity::Warning => Some(crate::theme::warning()),
        hadron_lattice::Severity::Info => Some(crate::theme::info()),
    }
}

fn promote_lesson_fields(text: &str, fallback_ts: i64) -> (String, String) {
    let first_line = text.lines().next().unwrap_or("lesson").trim();
    let slug = first_line
        .chars()
        .filter(|c| c.is_alphanumeric() || c.is_whitespace() || *c == '-')
        .collect::<String>()
        .split_whitespace()
        .take(4)
        .collect::<Vec<_>>()
        .join("-")
        .to_ascii_lowercase();
    let desc = if first_line.len() > 80 {
        format!("{}…", crate::vcs::truncate_utf8_bytes(first_line, 80))
    } else {
        first_line.to_string()
    };
    (
        if slug.is_empty() {
            format!("lesson-{fallback_ts}")
        } else {
            slug
        },
        if desc.is_empty() {
            "Lesson learned".to_string()
        } else {
            desc
        },
    )
}

/// Deterministic GPUI hover group name for a chat message row, shared between the
/// outer message row `.group(...)` and the hover-gated quick-react strip inside
/// [`Chamber::render_reaction_bar`].
pub(super) fn chat_message_row_group_name(ix: usize) -> SharedString {
    SharedString::from(format!("chat-msg-row-{ix}"))
}

/// Pure visibility policy for the hover-gated quick-react strip beneath a message:
/// active reaction pills stay visible at all times, while quick-react buttons only
/// mount when unused default emojis remain and reveal only while the row is hovered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct ReactionBarVisibility {
    pub show_active_chips: bool,
    pub mount_quick_react_strip: bool,
    pub quick_react_visible_on_idle: bool,
    pub quick_react_visible_on_row_hover: bool,
}

pub(super) fn reaction_bar_visibility(
    active: &[crate::model::ReactionChip],
) -> ReactionBarVisibility {
    let has_quick = !quick_react_candidates(active).is_empty();
    ReactionBarVisibility {
        show_active_chips: !active.is_empty(),
        mount_quick_react_strip: has_quick,
        quick_react_visible_on_idle: false,
        quick_react_visible_on_row_hover: has_quick,
    }
}

/// Quick-react palette candidates for a message: [`hadron_lattice::DEFAULT_REACTION_EMOJIS`]
/// excluding emojis that already have an active [`crate::model::ReactionChip`] on the row
/// (clicking the active chip already toggles it).
pub(super) fn quick_react_candidates(
    active: &[crate::model::ReactionChip],
) -> Vec<&'static str> {
    hadron_lattice::DEFAULT_REACTION_EMOJIS
        .iter()
        .copied()
        .filter(|&emoji| !active.iter().any(|chip| chip.emoji == emoji))
        .collect()
}

#[cfg(test)]
mod reaction_bar_tests {
    use super::{
        chat_message_row_group_name, quick_react_candidates, reaction_bar_visibility,
        ReactionBarVisibility,
    };
    use crate::model::ReactionChip;

    #[test]
    fn quick_react_candidates_omits_already_active_emojis() {
        let all = quick_react_candidates(&[]);
        assert_eq!(all, hadron_lattice::DEFAULT_REACTION_EMOJIS);

        let active = vec![
            ReactionChip {
                emoji: "🔥".into(),
                count: 2,
                actors: vec!["human".into(), "agy".into()],
                human_reacted: true,
            },
            ReactionChip {
                emoji: "❤️".into(),
                count: 1,
                actors: vec!["opus".into()],
                human_reacted: false,
            },
        ];
        let remaining = quick_react_candidates(&active);
        assert_eq!(remaining, vec!["✨", "🎯", "🙌"]);
    }

    #[test]
    fn reaction_bar_visibility_hides_quick_react_until_row_hover_and_keeps_active_chips() {
        assert_eq!(chat_message_row_group_name(7).as_ref(), "chat-msg-row-7");

        // No active chips: idle hides quick-react, row hover reveals quick-react.
        assert_eq!(
            reaction_bar_visibility(&[]),
            ReactionBarVisibility {
                show_active_chips: false,
                mount_quick_react_strip: true,
                quick_react_visible_on_idle: false,
                quick_react_visible_on_row_hover: true,
            }
        );

        // Some active chips: active chips always shown, remaining quick-react hover-gated.
        let partial = vec![ReactionChip {
            emoji: "🔥".into(),
            count: 1,
            actors: vec!["human".into()],
            human_reacted: true,
        }];
        assert_eq!(
            reaction_bar_visibility(&partial),
            ReactionBarVisibility {
                show_active_chips: true,
                mount_quick_react_strip: true,
                quick_react_visible_on_idle: false,
                quick_react_visible_on_row_hover: true,
            }
        );

        // All default emojis active: no quick-react strip needs to be mounted.
        let all_active: Vec<ReactionChip> = hadron_lattice::DEFAULT_REACTION_EMOJIS
            .iter()
            .map(|&e| ReactionChip {
                emoji: e.into(),
                count: 1,
                actors: vec!["human".into()],
                human_reacted: true,
            })
            .collect();
        assert_eq!(
            reaction_bar_visibility(&all_active),
            ReactionBarVisibility {
                show_active_chips: true,
                mount_quick_react_strip: false,
                quick_react_visible_on_idle: false,
                quick_react_visible_on_row_hover: false,
            }
        );
    }
}

#[cfg(test)]
mod receipt_badge_tests {
    use super::{receipt_badge_label, receipt_gate_tint, receipt_tooltip_text};
    use hadron_lattice::{GateVerdict, WorkerReceipt};

    const PASSED: &str = "branch: `quark/a/01` | head: `abcdef12` | files (1): `a.rs` | gate: `passed`";

    #[test]
    fn reads_the_gate_verdict() {
        assert_eq!(WorkerReceipt::parse_legacy(PASSED).gate, GateVerdict::Passed);
        assert_eq!(
            WorkerReceipt::parse_legacy("gate: `no commits`").gate,
            GateVerdict::NoCommits
        );
        assert_eq!(
            WorkerReceipt::parse_legacy("gate: `already on base`").gate,
            GateVerdict::AlreadyOnBase
        );
        assert_eq!(
            WorkerReceipt::parse_legacy("gate: `rejected (audit)`").gate,
            GateVerdict::Rejected {
                reason: "audit".to_string()
            }
        );
        assert_eq!(
            WorkerReceipt::parse_legacy("branch: `b`").gate,
            GateVerdict::Other(String::new())
        );
        assert_eq!(
            WorkerReceipt::parse_legacy("gate: `unterminated").gate,
            GateVerdict::Other(String::new())
        );
    }

    #[test]
    fn tint_follows_the_gate() {
        assert_eq!(receipt_gate_tint(&WorkerReceipt::parse_legacy(PASSED)), crate::theme::success());
        assert_eq!(
            receipt_gate_tint(&WorkerReceipt::parse_legacy("gate: `already on base`")),
            crate::theme::success()
        );
        assert_eq!(
            receipt_gate_tint(&WorkerReceipt::parse_legacy("gate: `FAILED`")),
            crate::theme::error()
        );
        assert_eq!(
            receipt_gate_tint(&WorkerReceipt::parse_legacy("gate: `conflicted`")),
            crate::theme::error()
        );
        assert_eq!(
            receipt_gate_tint(&WorkerReceipt::parse_legacy("gate: `rejected (red-team)`")),
            crate::theme::error()
        );
        assert_eq!(
            receipt_gate_tint(&WorkerReceipt::parse_legacy("gate: `rejected (invariant)`")),
            crate::theme::error()
        );
        assert_eq!(
            receipt_gate_tint(&WorkerReceipt::parse_legacy("gate: `rejected (audit)`")),
            crate::theme::error()
        );
        assert_eq!(
            receipt_gate_tint(&WorkerReceipt::parse_legacy("gate: `pending`")),
            crate::theme::text_muted()
        );
        assert_eq!(
            receipt_gate_tint(&WorkerReceipt::parse_legacy("branch: `b`")),
            crate::theme::text_muted()
        );
    }

    #[test]
    fn tooltip_lists_every_part_on_its_own_line() {
        assert_eq!(
            receipt_tooltip_text(&WorkerReceipt::parse_legacy(PASSED)),
            "Engine Receipt\nbranch: quark/a/01\nhead: abcdef12\nfiles (1): a.rs\ngate: passed"
        );
        let timed = WorkerReceipt::from_parts(
            "quark/a/01",
            Some("abcdef123456"),
            &["a.rs".to_string()],
            GateVerdict::Passed,
            Some(4.25),
        );
        assert_eq!(
            receipt_tooltip_text(&timed),
            "Engine Receipt\nbranch: quark/a/01\nhead: abcdef12\nfiles (1): a.rs\ngate: passed\ntime: 4.2s"
        );
    }

    #[test]
    fn badge_label_formats_verdict_and_optional_gate_duration() {
        let passed_timed = WorkerReceipt::from_parts(
            "quark/a/01",
            Some("abcdef12"),
            &["a.rs".to_string()],
            GateVerdict::Passed,
            Some(3.42),
        );
        assert_eq!(receipt_badge_label(&passed_timed), "passed · 3.4s");

        let failed_timed = WorkerReceipt::from_parts(
            "quark/a/01",
            Some("abcdef12"),
            &["a.rs".to_string()],
            GateVerdict::Red,
            Some(12.14),
        );
        assert_eq!(receipt_badge_label(&failed_timed), "FAILED · 12.1s");

        let on_base_timed = WorkerReceipt::from_parts(
            "quark/a/01",
            None,
            &[],
            GateVerdict::AlreadyOnBase,
            Some(1.2),
        );
        assert_eq!(receipt_badge_label(&on_base_timed), "already on base · 1.2s");

        let no_commits =
            WorkerReceipt::from_parts("quark/a/01", None, &[], GateVerdict::NoCommits, None);
        assert_eq!(receipt_badge_label(&no_commits), "no commits");

        let rejected = WorkerReceipt::from_parts(
            "quark/a/01",
            Some("abcdef12"),
            &["a.rs".to_string()],
            GateVerdict::Rejected {
                reason: "audit".to_string(),
            },
            Some(0.45),
        );
        assert_eq!(receipt_badge_label(&rejected), "rejected (audit) · 0.5s");

        let empty = WorkerReceipt::parse_legacy("branch: `b`");
        assert_eq!(receipt_badge_label(&empty), "receipt");

        let only_secs = WorkerReceipt {
            branch: String::new(),
            head: None,
            files: vec![],
            extra_files: 0,
            gate: GateVerdict::Other(String::new()),
            gate_secs: Some(2.0),
        };
        assert_eq!(receipt_badge_label(&only_secs), "receipt · 2.0s");
    }
}

#[cfg(test)]
mod severity_tests {
    use super::severity_accent;
    use hadron_lattice::Severity;

    /// An unlabelled message renders bare — a card round every ordinary chat
    /// message would drown the ones that matter.
    #[test]
    fn no_severity_means_no_card() {
        assert_eq!(severity_accent(None), None);
    }

    /// Every severity maps directly to its semantic theme token (`info`, `warning`, `error`).
    #[test]
    fn every_severity_matches_theme_token() {
        assert_eq!(severity_accent(Some(Severity::Info)), Some(crate::theme::info()));
        assert_eq!(severity_accent(Some(Severity::Warning)), Some(crate::theme::warning()));
        assert_eq!(severity_accent(Some(Severity::Error)), Some(crate::theme::error()));
    }

    /// …and the three must be visually distinct. Before the fix, Warning and Error
    /// both landed on red and the card told the human nothing.
    #[test]
    fn the_three_severities_are_different_colours() {
        let hues: Vec<f32> = [Severity::Info, Severity::Warning, Severity::Error]
            .into_iter()
            .map(|s| gpui::Hsla::from(severity_accent(Some(s)).unwrap()).h)
            .collect();
        for (i, a) in hues.iter().enumerate() {
            for b in &hues[i + 1..] {
                assert!((a - b).abs() > 0.02, "two severities share hue {a}");
            }
        }
    }
}

/// Helper to compute turn duration (seconds) and tool count for a given message row.
/// Resolves turn start time from the preceding `Status::Excited` event for the same actor
/// if available, falling back to the earliest event associated with the turn ULID.
pub(super) fn turn_summary_parts(
    messages: &[MessageRow],
    m_pos: usize,
) -> Option<(i64, usize)> {
    let m = messages.get(m_pos)?;
    let turn_id = m.turn.as_ref()?;

    let mut turn_events = Vec::new();
    let mut min_ts = m.ts;
    let mut excited_ts = None;

    for x in messages[..=m_pos].iter().rev() {
        if x.turn.as_ref() == Some(turn_id) {
            turn_events.push(x);
            if x.ts < min_ts {
                min_ts = x.ts;
            }
        }
        if excited_ts.is_none()
            && x.from == m.from
            && x.kind_label == "status"
            && x.body == "excited"
            && x.ts <= m.ts
        {
            excited_ts = Some(x.ts);
        }
        if excited_ts.is_some() && x.turn.as_ref() != Some(turn_id) && x.ts < min_ts {
            break;
        }
    }

    if m_pos + 1 < messages.len() {
        for x in &messages[m_pos + 1..] {
            if x.turn.as_ref() == Some(turn_id) {
                turn_events.push(x);
            } else if x.ts > m.ts + chrono::Duration::minutes(5) {
                break;
            }
        }
    }

    if turn_events.is_empty() {
        return None;
    }

    let start_time = excited_ts.or_else(|| turn_events.iter().map(|x| x.ts).min())?;
    let duration_secs = m.ts.signed_duration_since(start_time).num_seconds().max(0);
    let num_tools = turn_events
        .iter()
        .filter(|x| x.kind_label == "command" || x.kind_label == "edit")
        .count();

    Some((duration_secs, num_tools))
}

/// Format turn duration in seconds to human-friendly strings like "<1s", "5s", "1m 02s", "2m 34s", "1h 02m 05s".
pub(crate) fn format_duration(secs: i64) -> String {
    if secs < 1 {
        return "<1s".to_string();
    }
    let hours = secs / 3600;
    let mins = (secs % 3600) / 60;
    let s = secs % 60;

    if hours > 0 {
        format!("{}h {:02}m {:02}s", hours, mins, s)
    } else if mins > 0 {
        format!("{}m {:02}s", mins, s)
    } else {
        format!("{}s", s)
    }
}

#[cfg(test)]
mod turn_summary_tests {
    use super::turn_summary_parts;
    use crate::model::MessageRow;
    use chrono::{Duration, Utc};

    #[test]
    fn calculates_actual_turn_duration_from_excited_status() {
        let now = Utc::now();
        let turn_id = "01J00000000000000000000000".to_string();
        let qid = "acp-agy".to_string();

        let msgs = vec![
            // Excited status event when turn starts at T=0
            MessageRow {
                from: qid.clone(),
                to: None,
                body: "excited".to_string(),
                kind_label: "status",
                usage: None,
                ts: now,
                legacy_used_tokens: None,
                turn: None,
                severity: None,
                receipt: None,
            },
            // Tool execution event at T=15s
            MessageRow {
                from: qid.clone(),
                to: None,
                body: "edited 1 path".to_string(),
                kind_label: "edit",
                usage: None,
                ts: now + Duration::seconds(15),
                legacy_used_tokens: None,
                turn: Some(turn_id.clone()),
                severity: None,
                receipt: None,
            },
            // Final message row at T=15s
            MessageRow {
                from: qid.clone(),
                to: None,
                body: "done".to_string(),
                kind_label: "message",
                usage: None,
                ts: now + Duration::seconds(15),
                legacy_used_tokens: None,
                turn: Some(turn_id.clone()),
                severity: None,
                receipt: None,
            },
        ];

        let (duration, tools) = turn_summary_parts(&msgs, 2).expect("summary parts found");
        assert_eq!(duration, 15, "turn duration should be 15 seconds, not 0");
        assert_eq!(tools, 1, "should count 1 tool");
    }

    #[test]
    fn formats_duration_human_friendly() {
        use super::format_duration;
        assert_eq!(format_duration(0), "<1s");
        assert_eq!(format_duration(5), "5s");
        assert_eq!(format_duration(60), "1m 00s");
        assert_eq!(format_duration(62), "1m 02s");
        assert_eq!(format_duration(154), "2m 34s");
        assert_eq!(format_duration(530), "8m 50s");
        assert_eq!(format_duration(3725), "1h 02m 05s");
    }
}

#[cfg(test)]
mod gate_triage_tests {
    use super::{gate_failure_excerpt, gate_fix_message, gate_retry_message, red_gate_quark};
    use crate::model::MessageRow;

    fn row(from: &str, to: Option<&str>, body: &str) -> MessageRow {
        MessageRow {
            from: from.into(),
            to: to.map(Into::into),
            body: body.into(),
            kind_label: "message",
            usage: None,
            ts: chrono::Utc::now(),
            legacy_used_tokens: None,
            turn: None,
            severity: Some(hadron_lattice::Severity::Error),
            receipt: None,
        }
    }

    const HANDBACK: &str = "@acp-agy The merge gate stopped this branch from landing. Nothing was merged and nothing was lost.\n\n\
        > tests failed: 2 failed\n> test foo::bar ... FAILED\n\n\
        You are still on your own branch in your own worktree — fix it THERE.";

    /// Confirms Chamber and Gluon consume the single `hadron_lattice::GATE_HANDBACK_MARKER` SSOT.
    #[test]
    fn marker_matches_gluons_gate_handback_marker() {
        assert_eq!(
            super::GATE_HANDBACK_MARKER,
            hadron_lattice::GATE_HANDBACK_MARKER
        );
        assert!(
            HANDBACK.contains(hadron_lattice::GATE_HANDBACK_MARKER),
            "sample hand-back must contain GATE_HANDBACK_MARKER"
        );
    }

    #[test]
    fn red_gate_quark_detects_gluon_handbacks_only() {
        assert_eq!(red_gate_quark(&row("gluon", Some("acp-agy"), HANDBACK)).as_deref(), Some("acp-agy"));
        // No `to`: falls back to the line-start mention.
        assert_eq!(red_gate_quark(&row("gluon", None, HANDBACK)).as_deref(), Some("acp-agy"));
        assert_eq!(
            red_gate_quark(&row("gluon", Some("cli-agy"), "Merge gate failed for `quark/cli-agy/x`")).as_deref(),
            Some("cli-agy")
        );
        // A quark quoting the sentence is not a gate notice.
        assert_eq!(red_gate_quark(&row("acp-agy", Some("orchestrator"), HANDBACK)), None);
        // A green gate is not red.
        assert_eq!(red_gate_quark(&row("gluon", Some("acp-agy"), "merged → main")), None);
        // Not a chat row.
        let mut status = row("gluon", Some("acp-agy"), HANDBACK);
        status.kind_label = "status";
        assert_eq!(red_gate_quark(&status), None);
    }

    #[test]
    fn red_gate_quark_detects_two_strike_escalated_block_and_extracts_branch_quark() {
        let escalated = "@orchestrator merge of `quark/cli-agy-2/01M783ZE4SXEKXW68H14VERAV3` blocked:\n\
            tests failed: 1 failed\n\n\
            `@cli-agy-2` has already had 2 repair turn(s) on this branch and it still cannot land, \
            so the gate is escalating rather than spending another. The branch is preserved — it needs a human.";
        assert_eq!(
            red_gate_quark(&row("gluon", None, escalated)).as_deref(),
            Some("cli-agy-2")
        );
        assert_eq!(
            red_gate_quark(&row("gluon", Some("orchestrator"), escalated)).as_deref(),
            Some("cli-agy-2")
        );
        let excerpt = gate_failure_excerpt(escalated);
        assert!(excerpt.contains("tests failed: 1 failed"));
        assert!(!excerpt.contains("has already had 2 repair turn(s)"));
    }

    #[test]
    fn excerpt_keeps_the_failure_and_drops_the_boilerplate() {
        let ex = gate_failure_excerpt(HANDBACK);
        assert!(ex.contains("2 failed"));
        assert!(ex.contains("foo::bar"));
        assert!(!ex.contains("The merge gate stopped"));
        assert!(!ex.contains("You are still on your own branch"));
        let long = format!("head\n{}", (0..50).map(|i| format!("line {i}\n")).collect::<String>());
        assert_eq!(gate_failure_excerpt(&long).lines().count(), 12);
    }

    #[test]
    fn fix_and_retry_messages_address_the_quark() {
        let fix = gate_fix_message("acp-agy", HANDBACK);
        assert!(fix.starts_with("@acp-agy "));
        assert!(fix.contains("foo::bar"));
        assert!(gate_retry_message("acp-agy").starts_with("@acp-agy "));
    }
}

/// Extracts short git commit hashes (7–10 hex chars) and touched source file basenames
/// mentioned in a quark's message body for in-stream turn diff chips.
pub(super) fn extract_turn_artifacts(body: &str) -> (Vec<String>, Vec<String>) {
    let mut commits: Vec<String> = Vec::new();
    let mut files: Vec<String> = Vec::new();

    for token in body.split_whitespace() {
        let cleaned = token.trim_matches(|c: char| {
            matches!(
                c,
                '`' | '(' | ')' | '[' | ']' | ',' | '.' | ':' | ';' | '"' | '\''
            )
        });
        if cleaned.is_empty() {
            continue;
        }
        // Check for 7–10 char hex hash that contains both digits and hex letters (to avoid plain words/numbers)
        if (7..=10).contains(&cleaned.len())
            && cleaned.chars().all(|c| c.is_ascii_hexdigit())
            && cleaned.chars().any(|c| c.is_ascii_digit())
            && cleaned.chars().any(|c| matches!(c, 'a'..='f' | 'A'..='F'))
        {
            let lower = cleaned.to_ascii_lowercase();
            if !commits.contains(&lower) && commits.len() < 4 {
                commits.push(lower);
            }
            continue;
        }
        // Check for file paths/basenames with source extensions
        let path_part = cleaned
            .split('#')
            .next()
            .unwrap_or(cleaned)
            .trim_start_matches("file://");
        let basename = path_part.rsplit('/').next().unwrap_or(path_part);
        let has_src_ext = [
            ".rs", ".py", ".toml", ".md", ".ts", ".tsx", ".js", ".json", ".sh", ".ps1",
        ]
        .iter()
        .any(|ext| basename.ends_with(ext) && basename.len() > ext.len());
        if has_src_ext
            && basename
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
            && !files.iter().any(|f| f == basename)
            && files.len() < 5
        {
            files.push(basename.to_string());
        }
    }

    (commits, files)
}

#[cfg(test)]
mod milestone_3_tests {
    use crate::app::tabs::ChatTab;

    #[test]
    fn resolve_jailed_chat_image_uri_accepts_only_jailed_raster_paths() {
        let root = std::path::Path::new("/repo");
        assert_eq!(
            super::resolve_jailed_chat_image_uri(root, ".hadron/screenshots/paste-01.png"),
            Some(std::path::PathBuf::from("/repo/.hadron/screenshots/paste-01.png"))
        );
        assert_eq!(
            super::resolve_jailed_chat_image_uri(root, "./screenshots/snap.WEBP"),
            Some(std::path::PathBuf::from("/repo/screenshots/snap.WEBP"))
        );
        assert_eq!(
            super::resolve_jailed_chat_image_uri(root, ".hadron/screenshots/a.jpg"),
            Some(std::path::PathBuf::from("/repo/.hadron/screenshots/a.jpg"))
        );

        for bad in [
            "",
            "   ",
            "https://example.com/x.png",
            "http://127.0.0.1/x.png",
            "file:///etc/passwd.png",
            "data:image/png;base64,AAAA",
            "blob:https://example.com/id",
            "/etc/secret.png",
            "C:\\Windows\\shot.png",
            ".hadron/screenshots/../../escape.png",
            "screenshots/../escape.png",
            ".hadron/screenshots/%2e%2e/escape.png",
            ".hadron/screenshots/bad%2fdir.png",
            ".hadron/screenshots/vec.svg",
            ".hadron/screenshots/",
            "src/logo.png",
            ".hadron/screenshots/a\\b.png",
        ] {
            assert_eq!(
                super::resolve_jailed_chat_image_uri(root, bad),
                None,
                "must reject unjailed/unsafe URI: {bad:?}"
            );
        }
    }

    #[test]
    fn format_code_block_badge_formats_lang_and_multiline_counts() {
        assert_eq!(
            super::format_code_block_badge(Some("rust"), "let x = 1;"),
            (Some("rust".to_string()), None)
        );
        assert_eq!(
            super::format_code_block_badge(Some("  ts  "), "a\nb\nc\n"),
            (Some("ts".to_string()), Some("3 lines".to_string()))
        );
        assert_eq!(
            super::format_code_block_badge(None, "line1\nline2"),
            (None, Some("2 lines".to_string()))
        );
        assert_eq!(super::format_code_block_badge(Some(""), ""), (None, None));
    }

    #[test]
    fn format_staged_image_meta_includes_format_dims_and_size() {
        let with_dims = crate::workspace_io::StagedChatImage {
            rel_path: ".hadron/screenshots/paste-01.png".to_string(),
            abs_path: std::path::PathBuf::from("/repo/.hadron/screenshots/paste-01.png"),
            format_label: "PNG",
            byte_len: 2048,
            dimensions: Some((1280, 720)),
        };
        assert_eq!(super::format_staged_image_meta(&with_dims), "PNG · 1280x720 · 2 KB");

        let no_dims = crate::workspace_io::StagedChatImage {
            dimensions: None,
            ..with_dims
        };
        assert_eq!(super::format_staged_image_meta(&no_dims), "PNG · 2 KB");
    }

    #[test]
    fn test_chat_tab_navigation() {
        assert_eq!(ChatTab::Chat.index(), 0);
        assert_eq!(ChatTab::Log.index(), 1);
        assert_eq!(ChatTab::Stats.index(), 2);

        assert_eq!(ChatTab::from_index(0), ChatTab::Chat);
        assert_eq!(ChatTab::from_index(1), ChatTab::Log);
        assert_eq!(ChatTab::from_index(2), ChatTab::Stats);
        assert_eq!(ChatTab::from_index(99), ChatTab::Chat);

        assert_eq!(ChatTab::Chat.label(), "Chat");
        assert_eq!(ChatTab::Log.label(), "Event Log");
        assert_eq!(ChatTab::Stats.label(), "Stats");

        let n = ChatTab::ALL.len() as isize;
        let mut cur = ChatTab::Chat.index() as isize;
        cur = (cur + 1).rem_euclid(n);
        assert_eq!(ChatTab::from_index(cur as usize), ChatTab::Log);

        cur = (cur + 1).rem_euclid(n);
        assert_eq!(ChatTab::from_index(cur as usize), ChatTab::Stats);

        cur = (cur + 1).rem_euclid(n);
        assert_eq!(ChatTab::from_index(cur as usize), ChatTab::Chat);

        cur = (cur - 1).rem_euclid(n);
        assert_eq!(ChatTab::from_index(cur as usize), ChatTab::Stats);
    }

    #[test]
    fn test_chat_tab_edge_cases_and_extreme_cycling() {
        let n = ChatTab::ALL.len() as isize;

        // Large positive delta cycle (100 steps)
        let cur = ChatTab::Chat.index() as isize;
        let next_tab = ChatTab::from_index((cur + 100).rem_euclid(n) as usize);
        assert_eq!(next_tab, ChatTab::Log); // 100 % 3 = 1 -> Log

        // Large negative delta cycle (-100 steps)
        let prev_tab = ChatTab::from_index((cur - 100).rem_euclid(n) as usize);
        assert_eq!(prev_tab, ChatTab::Stats); // -100 % 3 = 2 -> Stats

        // Index out of bounds values default safely to ChatTab::Chat
        assert_eq!(ChatTab::from_index(usize::MAX), ChatTab::Chat);
        assert_eq!(ChatTab::from_index(3), ChatTab::Chat);
        assert_eq!(ChatTab::from_index(42), ChatTab::Chat);
    }

    #[test]
    fn test_stats_scroll_starts_at_top_and_is_independent() {
        let stats_scroll = gpui::ScrollHandle::new();
        assert_eq!(stats_scroll.offset(), gpui::Point::default());
    }

    #[test]
    fn test_ast_diff_card_rendering() {
        let sample_code = "pub fn calculate_hash() -> u64 { 42 }";
        let hash = hadron_forge::block::short_hash(sample_code);
        assert_eq!(hash.len(), 8, "blake3 hash digest badge length must be 8 hex chars");

        let blocks = hadron_forge::block::parse_blocks(sample_code);
        assert!(!blocks.is_empty(), "Should parse AST blocks");
        assert_eq!(blocks[0].hash.len(), 8);
    }

    #[test]
    fn test_ast_diff_short_hash_determinism_and_edge_cases() {
        // Empty string
        let empty_hash = hadron_forge::block::short_hash("");
        assert_eq!(empty_hash.len(), 8);
        assert!(empty_hash.chars().all(|c| c.is_ascii_hexdigit()));

        // Determinism check
        let code = "fn hello_world() {\n    println!(\"Hello, Hadron!\");\n}";
        let hash1 = hadron_forge::block::short_hash(code);
        let hash2 = hadron_forge::block::short_hash(code);
        assert_eq!(hash1, hash2);
        assert_eq!(hash1.len(), 8);

        // Sensitivity check
        let code_modified = "fn hello_world() {\n    println!(\"Hello, Hadron!\"); \n}";
        let hash_mod = hadron_forge::block::short_hash(code_modified);
        assert_ne!(hash1, hash_mod);

        // Multi-byte UTF-8 string
        let utf8_code = "fn 🔬_quantum_core() { // ⚛️\n}";
        let hash_utf8 = hadron_forge::block::short_hash(utf8_code);
        assert_eq!(hash_utf8.len(), 8);
    }

    #[test]
    fn test_completion_overlay_filtering() {
        use crate::text::{extract_completion_query, completion_candidates, CompletionTrigger};

        let (trig, query, start) = extract_completion_query("hello @acp", 10).expect("extract mention");
        assert_eq!(trig, CompletionTrigger::Mention);
        assert_eq!(query, "acp");
        assert_eq!(start, 6);

        let (trig, query, start) = extract_completion_query("/resume session", 15).expect("extract arg");
        assert_eq!(trig, CompletionTrigger::Arg(crate::text::ArgSource::Session));
        assert_eq!(query, "session");
        assert_eq!(start, 8);

        let quarks = vec![("acp-agy".to_string(), Some("AGY Quark".to_string()))];
        let files = vec![("src/app/render/chat.rs".to_string(), false)];
        let sessions = vec![];

        let comp = completion_candidates("@acp", 4, &quarks, &files, &sessions).expect("candidates");
        assert!(!comp.candidates.is_empty());
        assert_eq!(comp.candidates[0].detail, "Quark");

        let comp_files = completion_candidates("@src", 4, &quarks, &files, &sessions).expect("file candidates");
        assert!(!comp_files.candidates.is_empty());
        assert_eq!(comp_files.candidates[0].label, "📄 @chat.rs");
        assert_eq!(comp_files.candidates[0].detail, "src/app/render/chat.rs");

        let gitignored_files = vec![
            (".hadron/docs/plans/2026-08-21-swarm-orchestration-and-teamwork/master.md".to_string(), true),
        ];
        let comp_plans = completion_candidates("@master", 7, &quarks, &gitignored_files, &sessions).expect("plan candidates");
        assert_eq!(comp_plans.candidates[0].label, "📄 @master.md");
        assert_eq!(comp_plans.candidates[0].detail, ".hadron/docs/plans/2026-08-21-swarm-orchestration-and-teamwork/master.md");
        assert_eq!(comp_plans.candidates[0].new_text, "@.hadron/docs/plans/2026-08-21-swarm-orchestration-and-teamwork/master.md ");
    }

    #[test]
    fn test_completion_overlay_selection_bounds_cycling() {
        // Test selection index circular wrap-around logic used by move_completion_selection
        let candidates_count = 3;
        let cycle = |cur: usize, delta: isize| -> usize {
            let next = cur as isize + delta;
            if next < 0 {
                candidates_count - 1
            } else if next >= candidates_count as isize {
                0
            } else {
                next as usize
            }
        };

        let mut selected = 0;
        // Move up from 0 -> wraps around to last index (2)
        selected = cycle(selected, -1);
        assert_eq!(selected, 2);

        // Move up again -> 1
        selected = cycle(selected, -1);
        assert_eq!(selected, 1);

        // Move down: 1 -> 2
        selected = cycle(selected, 1);
        assert_eq!(selected, 2);

        // Move down past end from 2 -> wraps around to 0
        selected = cycle(selected, 1);
        assert_eq!(selected, 0);
    }

    #[test]
    fn test_extract_turn_artifacts_parses_commits_and_files() {
        let msg = "Committed `a1b2c3d4` touching [roster.rs](file:///path/to/roster.rs#L10-L20) and `crates/hadron-gluon/scripts/agy_acp.py`.";
        let (commits, files) = super::extract_turn_artifacts(msg);
        assert_eq!(commits, vec!["a1b2c3d4".to_string()]);
        assert_eq!(files, vec!["roster.rs".to_string(), "agy_acp.py".to_string()]);
    }

    #[test]
    fn test_composer_preview_max_height_bounds() {
        assert_eq!(super::COMPOSER_PREVIEW_MAX_HEIGHT_PX, 220.0);
        assert!((120.0..=300.0).contains(&super::COMPOSER_PREVIEW_MAX_HEIGHT_PX));
    }

    #[test]
    fn parse_skill_block_notice_recognizes_mode_mismatch_and_denied_skill() {
        use super::{parse_skill_block_notice, SkillBlockNotice, SkillBlockReason};
        use hadron_lattice::Mode;

        let mode_msg = "@orchestrator @acp-claude is in ask mode and cannot run 'executing-plans' (requires write mode); skipping.";
        assert_eq!(
            parse_skill_block_notice(mode_msg),
            Some(SkillBlockNotice {
                quark_id: "acp-claude".to_string(),
                skill_id: "executing-plans".to_string(),
                reason: SkillBlockReason::ModeMismatch {
                    current_mode: Mode::Ask,
                    required_mode: Mode::Write,
                },
            })
        );

        let deny_msg = "@cli-codex does not have skill 'release' enabled (deny_skills); skipping.";
        assert_eq!(
            parse_skill_block_notice(deny_msg),
            Some(SkillBlockNotice {
                quark_id: "cli-codex".to_string(),
                skill_id: "release".to_string(),
                reason: SkillBlockReason::DeniedSkill,
            })
        );

        let locks_msg = "@cli-codex locks out 'writing-plans' tasks (deny_skills); skipping.";
        assert_eq!(
            parse_skill_block_notice(locks_msg),
            Some(SkillBlockNotice {
                quark_id: "cli-codex".to_string(),
                skill_id: "writing-plans".to_string(),
                reason: SkillBlockReason::DeniedSkill,
            })
        );

        assert_eq!(parse_skill_block_notice("regular chat message"), None);
    }

    #[test]
    fn prompt_anatomy_fractions_scales_by_actual_usage_not_equal_fifths() {
        let breakdown = hadron_lattice::prompt_cost::PromptBreakdown {
            standard_model: 1_000,
            invariants: 3_000,     // rules = 4,000 (40%)
            nucleus_digest: 1_000,
            nucleus_index: 1_000,  // nucleus = 2,000 (20%)
            active_skill: 0,       // skill = 0 (0%)
            task: 1_000,           // task = 1,000 (10%)
            field_window: 3_000,   // transcript = 3,000 (30%)
        };
        let fractions = super::prompt_anatomy_fractions(&breakdown);
        assert_eq!(fractions[0].0, 4_000);
        assert!((fractions[0].1 - 0.40).abs() < 1e-5);
        assert_eq!(fractions[1].0, 2_000);
        assert!((fractions[1].1 - 0.20).abs() < 1e-5);
        assert_eq!(fractions[2].0, 0);
        assert_eq!(fractions[2].1, 0.0);
        assert_eq!(fractions[3].0, 1_000);
        assert!((fractions[3].1 - 0.10).abs() < 1e-5);
        assert_eq!(fractions[4].0, 3_000);
        assert!((fractions[4].1 - 0.30).abs() < 1e-5);
    }

    #[test]
    fn prompt_anatomy_colors_returns_five_colors() {
        let colors = super::prompt_anatomy_colors();
        assert_eq!(colors.len(), 5);
    }

    #[test]
    fn compute_onboarding_readiness_identifies_orchestrator_badge_and_active_counts() {
        let empty_team = hadron_lattice::Team::default();
        let r0 = super::compute_onboarding_readiness(false, &empty_team);
        assert!(!r0.git_ready);
        assert_eq!(r0.active_quark_count, 0);
        assert_eq!(r0.orchestrator_badge, None);

        let mut worker = hadron_lattice::Seat::cli(
            hadron_lattice::QuarkId::new("cli-codex"),
            "codex",
            "gpt-5",
            hadron_lattice::Flavor::Worker,
        );
        worker.enabled = true;
        let mut orch = hadron_lattice::Seat::cli(
            hadron_lattice::QuarkId::new("cli-agy"),
            "agy",
            "gemini-3-pro",
            hadron_lattice::Flavor::Orchestrator,
        );
        orch.enabled = true;
        let mut disabled = hadron_lattice::Seat::cli(
            hadron_lattice::QuarkId::new("cli-claude"),
            "claude",
            "claude-opus-4-8",
            hadron_lattice::Flavor::Worker,
        );
        disabled.enabled = false;

        let team = hadron_lattice::Team {
            quarks: vec![worker, orch, disabled],
            ..Default::default()
        };
        let r1 = super::compute_onboarding_readiness(true, &team);
        assert!(r1.git_ready);
        assert_eq!(r1.active_quark_count, 2);
        assert_eq!(
            r1.orchestrator_badge,
            Some((
                "cli-agy".to_string(),
                "agy".to_string(),
                "gemini-3-pro".to_string()
            ))
        );
    }

    #[test]
    fn parsed_markdown_cache_invalidates_when_quark_or_human_display_name_changes() {
        let mut roster = vec![crate::model::RosterRow {
            id: "cli-agy".to_string(),
            display_name: Some("Alpha".to_string()),
            state: hadron_lattice::QuarkState::Ground,
            mode: hadron_lattice::Mode::Bypass,
            mode_is_override: false,
            vendor: "agy".to_string(),
            model: "gemini-3-pro".to_string(),
            flavor: Some(hadron_lattice::Flavor::Orchestrator),
            transport: hadron_lattice::Transport::Cli,
            effort: None,
            enabled: true,
            adopted: true,
            tokens: 0,
            unknown_turns: 0,
        }];
        let mut cache = super::ParsedMarkdownCache::default();
        let body = "Ping @cli-agy and @human";
        let mut resolve_calls = 0usize;

        let fp1 = super::compute_markdown_identity_fingerprint(&roster, "Jake");
        let first = cache.get_or_resolve(0, body, fp1, || {
            resolve_calls += 1;
            super::resolve_mention_names_with_human(body, &roster, None, Some("Jake"))
        });
        assert!(first.contains("@Alpha"));
        assert!(first.contains("@Jake"));
        assert_eq!(resolve_calls, 1);

        // Same identity fingerprint + body -> cache hit (zero re-resolution).
        let hit = cache.get_or_resolve(0, body, fp1, || {
            resolve_calls += 1;
            unreachable!("cache should hit when body and identity fingerprint are unchanged")
        });
        assert_eq!(hit, first);
        assert_eq!(resolve_calls, 1);

        // Quark display name changes -> fingerprint changes -> cache clears and re-resolves.
        roster[0].display_name = Some("Nova".to_string());
        let fp2 = super::compute_markdown_identity_fingerprint(&roster, "Jake");
        assert_ne!(fp1, fp2);
        let renamed_quark = cache.get_or_resolve(0, body, fp2, || {
            resolve_calls += 1;
            super::resolve_mention_names_with_human(body, &roster, None, Some("Jake"))
        });
        assert!(renamed_quark.contains("@Nova"));
        assert!(!renamed_quark.contains("@Alpha"));
        assert_eq!(resolve_calls, 2);

        // Human display name changes -> fingerprint changes -> cache clears and re-resolves.
        let fp3 = super::compute_markdown_identity_fingerprint(&roster, "Alice");
        assert_ne!(fp2, fp3);
        let renamed_human = cache.get_or_resolve(0, body, fp3, || {
            resolve_calls += 1;
            super::resolve_mention_names_with_human(body, &roster, None, Some("Alice"))
        });
        assert!(renamed_human.contains("@Nova"));
        assert!(renamed_human.contains("@Alice"));
        assert!(!renamed_human.contains("@Jake"));
        assert_eq!(resolve_calls, 3);
    }

    #[test]
    fn promote_lesson_fields_clips_multibyte_utf8_on_char_boundary() {
        // 79 ASCII bytes + a 3-byte em-dash ('—') puts byte 80 strictly mid-character.
        let prefix = "a".repeat(79);
        let text = format!("{prefix}—tail beyond eighty bytes");
        assert!(!text.is_char_boundary(80));
        let (slug, desc) = super::promote_lesson_fields(&text, 42);
        assert_eq!(slug, format!("{prefix}tail-beyond-eighty-bytes"));
        assert_eq!(desc, format!("{prefix}…"));

        // Empty/whitespace message falls back safely without panicking.
        let (empty_slug, empty_desc) = super::promote_lesson_fields("   \nsecond line", 99);
        assert_eq!(empty_slug, "lesson-99");
        assert_eq!(empty_desc, "Lesson learned");
    }

    #[test]
    fn is_list_scrolled_up_metrics_detects_scroll_away_from_tail() {
        // Empty list or non-overflowing viewport never shows the pill.
        assert!(!super::is_list_scrolled_up_metrics(0, 500.0, 0.0));
        assert!(!super::is_list_scrolled_up_metrics(10, 0.0, 0.0));
        assert!(!super::is_list_scrolled_up_metrics(10, -5.0, 0.0));

        // Exactly at the bottom tail or overscrolled past end via scroll_to_end().
        assert!(!super::is_list_scrolled_up_metrics(20, 800.0, -800.0));
        assert!(!super::is_list_scrolled_up_metrics(20, 800.0, -1200.0));

        // Within tolerance threshold does not flicker the pill.
        assert!(!super::is_list_scrolled_up_metrics(20, 800.0, -770.0));
        assert!(!super::is_list_scrolled_up_metrics(20, 800.0, -768.0));

        // Scrolled away from the bottom tail past the threshold shows the pill.
        assert!(super::is_list_scrolled_up_metrics(20, 800.0, -767.0));
        assert!(super::is_list_scrolled_up_metrics(20, 800.0, 0.0));

        // Fresh bottom-aligned ListState (used by both Chat and Event Log) starts at the tail.
        let state = gpui::ListState::new(15, gpui::ListAlignment::Bottom, gpui::px(1000.0));
        assert!(!super::is_list_scrolled_up(&state));
        assert_eq!(super::list_items_below_viewport(&state), None);
    }

    #[test]
    fn jump_to_latest_label_and_chat_filter_summary_format_cleanly() {
        assert_eq!(super::format_jump_to_latest_label(0), "Jump to latest");
        assert_eq!(
            super::format_jump_to_latest_label(4),
            "Jump to latest · 4 below"
        );
        let hover_bg = super::jump_to_latest_hover_bg();
        assert!(
            hover_bg.a >= 0.99,
            "floating Jump to latest pill hover bg must stay opaque, got alpha={}",
            hover_bg.a
        );
        assert_eq!(
            super::format_chat_filter_summary(2, 10, "", crate::model::ChatRoleFilter::Errors),
            "Filtering chat (Errors): 2 of 10 messages"
        );
        assert_eq!(
            super::format_chat_filter_summary(
                1,
                10,
                "panic",
                crate::model::ChatRoleFilter::Quarks
            ),
            "Filtering chat (Quarks): 1 of 10 messages — \u{201c}panic\u{201d}"
        );
        assert_eq!(
            super::format_chat_filter_summary(3, 10, "todo", crate::model::ChatRoleFilter::All),
            "Filtering chat: 3 of 10 messages — \u{201c}todo\u{201d}"
        );
    }

    #[test]
    fn chat_empty_filter_message_describes_query_and_role_combinations() {
        assert_eq!(
            super::chat_empty_filter_message("panic", crate::model::ChatRoleFilter::All),
            "No messages match \u{201c}panic\u{201d}."
        );
        assert_eq!(
            super::chat_empty_filter_message("  ", crate::model::ChatRoleFilter::Errors),
            "No error messages in this session."
        );
        assert_eq!(
            super::chat_empty_filter_message("timeout", crate::model::ChatRoleFilter::Quarks),
            "No quark messages match \u{201c}timeout\u{201d}."
        );
        assert_eq!(
            super::chat_empty_filter_message("", crate::model::ChatRoleFilter::Human),
            "No human messages in this session."
        );
        assert_eq!(
            super::chat_empty_filter_message("", crate::model::ChatRoleFilter::All),
            "No chat messages match your filter."
        );
    }

    #[test]
    fn utf8_cursor_boundary_helpers_prevent_mid_char_slicing_panics() {
        // Multi-byte chars: 'é' (2 bytes at 1..3), '🚀' (4 bytes at 7..11), '\n' at 11.
        let text = "héllo 🚀\nworld — end";
        assert!(!text.is_char_boundary(2), "byte 2 is inside 'é'");
        assert!(!text.is_char_boundary(8), "byte 8 is inside '🚀'");
        assert!(!text.is_char_boundary(9), "byte 9 is inside '🚀'");
        assert!(!text.is_char_boundary(10), "byte 10 is inside '🚀'");

        // Clamping backs up to the preceding char boundary and saturates at text.len().
        assert_eq!(super::clamp_cursor_to_char_boundary(text, 2), 1);
        assert_eq!(super::clamp_cursor_to_char_boundary(text, 9), 7);
        assert_eq!(super::clamp_cursor_to_char_boundary(text, text.len() + 99), text.len());

        // Mid-character offsets on line 0 and line 1 never panic and accurately detect newlines.
        assert!(super::is_cursor_on_first_line(text, 2));
        assert!(super::is_cursor_on_first_line(text, 9));
        assert!(!super::is_cursor_on_last_line(text, 9));
        assert!(super::is_cursor_on_last_line(text, 12));

        let mid_em_dash = text.find('—').expect("em-dash present") + 1;
        assert!(!text.is_char_boundary(mid_em_dash));
        assert!(!super::is_cursor_on_first_line(text, mid_em_dash));
        assert!(super::is_cursor_on_last_line(text, mid_em_dash));
        assert!(super::is_cursor_on_last_line(text, usize::MAX));
        assert!(super::is_cursor_on_first_line("", 5));
        assert!(super::is_cursor_on_last_line("", 5));
    }

    #[cfg(feature = "gui")]
    struct RealChatStackTestView {
        focus_handle: gpui::FocusHandle,
        list_state: gpui::ListState,
        inspector_focus: gpui::FocusHandle,
        messages: Vec<&'static str>,
        context_menu_opened: std::sync::Arc<std::sync::atomic::AtomicBool>,
        context_menu_saw_selection: std::sync::Arc<std::sync::Mutex<String>>,
    }

    #[cfg(feature = "gui")]
    impl gpui::Render for RealChatStackTestView {
        fn render(
            &mut self,
            window: &mut gpui::Window,
            _cx: &mut gpui::Context<Self>,
        ) -> impl gpui::IntoElement {
            use gpui::{
                InteractiveElement as _, IntoElement as _, MouseButton, ParentElement as _,
                Styled as _, div, px,
            };
            use gpui_component::menu::{ContextMenuExt as _, PopupMenuItem};
            use gpui_component::text::TextView;

            let titlebar = div()
                .id("titlebar")
                .h(px(40.0))
                .w_full()
                .on_mouse_down(MouseButton::Left, |_, _, cx| {
                    gpui_component::GlobalState::suppress_text_selection(cx);
                });

            let messages = self.messages.clone();
            let opened = self.context_menu_opened.clone();
            let saw_sel = self.context_menu_saw_selection.clone();
            let chat_list = gpui::list(self.list_state.clone(), move |ix, _window, _cx| {
                let body = messages[ix];
                let opened = opened.clone();
                let saw_sel = saw_sel.clone();
                div()
                    .w_full()
                    .pb(px(16.0))
                    .child(
                        div()
                            .id(gpui::SharedString::from(format!("chat-msg-row-{ix}")))
                            .flex()
                            .flex_row()
                            .w_full()
                            .items_start()
                            .gap(px(10.0))
                            .py(px(4.0))
                            .context_menu(move |menu, window, cx| {
                                opened.store(true, std::sync::atomic::Ordering::SeqCst);
                                let sel = gpui_base::TextSelection::selected_text(window, cx);
                                *saw_sel.lock().unwrap() = sel.clone();
                                if !sel.trim().is_empty() {
                                    menu.item(PopupMenuItem::new("Copy Selected Text"))
                                } else {
                                    menu.item(PopupMenuItem::new("Copy Message"))
                                }
                            })
                            .child(div().size(px(28.0)).flex_none())
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .flex_1()
                                    .w_full()
                                    .min_w_0()
                                    .child(div().h(px(18.0)).child("Agy"))
                                    .child(
                                        div()
                                            .id(gpui::SharedString::from(format!(
                                                "md-body-chat-md-{ix}"
                                            )))
                                            .debug_selector(move || format!("md-body-chat-md-{ix}"))
                                            .w_full()
                                            .min_w_0()
                                            .text_size(px(14.0))
                                            .line_height(gpui::relative(1.55))
                                            .child(
                                                TextView::markdown(("chat-md", ix), body)
                                                    .selectable(true)
                                                    .style(crate::app::widgets::markdown_style(
                                                        None, true,
                                                    ))
                                                    .markdown_extensions(
                                                        crate::mermaid::plugin::chamber_markdown_extensions(),
                                                    )
                                                    .on_link_click(
                                                        crate::app::handle_chat_link_click,
                                                    ),
                                            ),
                                    ),
                            ),
                    )
                    .into_any_element()
            })
            .size_full();

            let inspector_focus = self.inspector_focus.clone();
            let focus_handle = self.focus_handle.clone();
            let body = div()
                .flex()
                .flex_col()
                .flex_1()
                .min_h_0()
                .w_full()
                .child(
                    div()
                        .flex_1()
                        .min_h_0()
                        .w_full()
                        .overflow_hidden()
                        .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                            if inspector_focus.contains_focused(window, cx) {
                                window.focus(&focus_handle, cx);
                            }
                        })
                        .child(chat_list),
                );

            let content = div()
                .flex()
                .flex_col()
                .size_full()
                .track_focus(&self.focus_handle)
                .child(titlebar)
                .child(body);

            crate::window_frame::window_frame(window, _cx, content)
        }
    }

    #[cfg(feature = "gui")]
    #[gpui::test]
    fn real_chat_stack_supports_drag_select_copy_and_after_titlebar_click(
        cx: &mut gpui::TestAppContext,
    ) {
        use gpui::{AppContext as _, Modifiers, MouseButton, Styled as _, point, px};
        let _guard = crate::theme::lock_obsidian_theme();
        cx.update(gpui_component::init);

        let opened = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let saw_sel = std::sync::Arc::new(std::sync::Mutex::new(String::new()));
        let opened_c = opened.clone();
        let saw_sel_c = saw_sel.clone();
        let (root, vcx) = cx.add_window_view(|window, cx| {
            let prefs = crate::config::ChamberPrefs::default();
            crate::app::Chamber::apply_theme_and_typography(cx, &prefs);
            let list_state = gpui::ListState::new(2, gpui::ListAlignment::Bottom, px(1000.0));
            let view = cx.new(|cx| RealChatStackTestView {
                focus_handle: cx.focus_handle(),
                list_state,
                inspector_focus: cx.focus_handle(),
                messages: vec![
                    "First selectable markdown message in chat list",
                    "Second message with [@Agy](hadron-mention:Agy) and `inline_code` here",
                ],
                context_menu_opened: opened_c,
                context_menu_saw_selection: saw_sel_c,
            });
            gpui_component::Root::new(view, window, cx).bg(gpui::transparent_black())
        });
        vcx.run_until_parked();
        vcx.update(|window, cx| {
            let _ = window.draw(cx);
        });
        vcx.run_until_parked();

        // Click the titlebar first (sets GlobalState::suppress_text_selection).
        vcx.simulate_mouse_down(
            point(px(100.0), px(15.0)),
            MouseButton::Left,
            Modifiers::default(),
        );
        vcx.simulate_mouse_up(
            point(px(100.0), px(15.0)),
            MouseButton::Left,
            Modifiers::default(),
        );
        vcx.update(|window, cx| {
            let _ = window.draw(cx);
        });

        let msg_bounds = vcx
            .debug_bounds("md-body-chat-md-1")
            .expect("md-body-chat-md-1 bounds missing");
        let start = point(msg_bounds.left() + px(2.0), msg_bounds.top() + px(10.0));
        let end = point(msg_bounds.left() + px(260.0), msg_bounds.top() + px(10.0));

        vcx.simulate_mouse_down(start, MouseButton::Left, Modifiers::default());
        vcx.update(|window, cx| {
            let _ = window.draw(cx);
        });
        vcx.simulate_mouse_move(end, MouseButton::Left, Modifiers::default());
        vcx.update(|window, cx| {
            let _ = window.draw(cx);
        });
        let mid_drag =
            vcx.update(|window, cx| gpui_base::TextSelection::selected_text(window, cx));
        vcx.simulate_mouse_up(end, MouseButton::Left, Modifiers::default());
        vcx.update(|window, cx| {
            let _ = window.draw(cx);
        });
        let after_up =
            vcx.update(|window, cx| gpui_base::TextSelection::selected_text(window, cx));

        // Periodic Chamber re-render must not wipe active selection text.
        root.update(vcx, |_, cx| cx.notify());
        vcx.update(|window, cx| {
            let _ = window.draw(cx);
        });
        let after_rerender =
            vcx.update(|window, cx| gpui_base::TextSelection::selected_text(window, cx));

        assert!(
            !mid_drag.is_empty() && !after_up.is_empty(),
            "chat drag-select must populate selected text (mid_drag={mid_drag:?}, after_up={after_up:?})"
        );
        assert!(
            after_rerender.contains("Second message"),
            "chat selection must survive re-render, got: {after_rerender:?}"
        );
        assert!(
            !after_rerender.contains("hadron-mention:"),
            "chat selection must copy plain display text, got: {after_rerender:?}"
        );

        // Right-click context menu ("Copy Selected Text") must see the selection.
        vcx.simulate_mouse_down(
            point(msg_bounds.left() + px(50.0), msg_bounds.top() + px(10.0)),
            MouseButton::Right,
            Modifiers::default(),
        );
        vcx.simulate_mouse_up(
            point(msg_bounds.left() + px(50.0), msg_bounds.top() + px(10.0)),
            MouseButton::Right,
            Modifiers::default(),
        );
        vcx.update(|window, cx| {
            let _ = window.draw(cx);
        });
        assert!(
            opened.load(std::sync::atomic::Ordering::SeqCst),
            "context menu did not open"
        );
        let seen = saw_sel.lock().unwrap().clone();
        assert!(
            seen.contains("Second message"),
            "context menu must see selected text, got: {seen:?}"
        );
    }
}


