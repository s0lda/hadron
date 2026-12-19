//! The chamber's color system — **neutral dark surfaces floating on a black field**.
//! The housing is near-black; instrument panels use a restrained gray ladder, with state hues
//! reserved for status indicators rather than surface tint. The quark-state hues (blue =
//! working, purple = thinking, green = available, amber = waiting) survive only as a whisper
//! in the corners, so the field reads black but still has life.
//!
//! **What translucency is allowed — and what is NOT.** Under WSL the app software-renders
//! (llvmpipe, no GPU), so a repaint is expensive; the discipline is to keep repaints RARE,
//! not to ban translucency. Two things are the true CPU killers and are forbidden here:
//!   1. **Continuous animation** (a live `.with_animation`/repeating loop) — GPUI re-renders
//!      the whole window every frame it runs. There is none.
//!   2. **Blur** (backdrop-blur, blurred drop-shadows) — a large-kernel per-frame resample.
//!      There is none; "glass" here is alpha + a hairline sheen, never a blur of what's behind.
//! With those gone, repaints only happen on real change (or a throttled ~10fps while the
//! terminal streams), so alpha layers and static linear-gradient washes are affordable. GPUI
//! has no radial gradient, so the field is built from *layered* linear washes, not orbs.
//!
//! The full palette is exposed even where not yet consumed, so callers reach for the
//! named token, not a raw hex.
#![allow(dead_code)]

#[cfg(not(test))]
use std::sync::atomic::{AtomicU32, AtomicU8, Ordering};

use gpui::{rgb, rgba, Hsla, Rgba};

use hadron_lattice::QuarkState;

#[cfg(not(test))]
static ACTIVE_PRESET: AtomicU8 = AtomicU8::new(0); // 0: Obsidian, 1: Oled, 2: Midnight, 3: Tokyo, 4: Nord, 5: Catppuccin, 6: Gruvbox
#[cfg(not(test))]
static ACTIVE_ACCENT: AtomicU32 = AtomicU32::new(0xa87ffb); // 0xRRGGBB (warm violet default)
#[cfg(not(test))]
static ACTIVE_CUSTOM_THEME: std::sync::RwLock<Option<ResolvedTheme>> = std::sync::RwLock::new(None);
static ACTIVE_WORKSPACE_PATH: std::sync::RwLock<Option<std::path::PathBuf>> = std::sync::RwLock::new(None);

#[cfg(test)]
thread_local! {
    static TEST_ACTIVE_PRESET: std::cell::Cell<u8> = const { std::cell::Cell::new(0) };
    static TEST_ACTIVE_ACCENT: std::cell::Cell<u32> = const { std::cell::Cell::new(0xa87ffb) };
    static TEST_ACTIVE_CUSTOM_THEME: std::cell::RefCell<Option<ResolvedTheme>> =
        const { std::cell::RefCell::new(None) };
}

fn load_active_preset_id() -> u8 {
    #[cfg(test)]
    {
        TEST_ACTIVE_PRESET.with(|c| c.get())
    }
    #[cfg(not(test))]
    {
        ACTIVE_PRESET.load(Ordering::Relaxed)
    }
}

fn store_active_preset_id(val: u8) {
    #[cfg(test)]
    {
        TEST_ACTIVE_PRESET.with(|c| c.set(val));
    }
    #[cfg(not(test))]
    {
        ACTIVE_PRESET.store(val, Ordering::Relaxed);
    }
}

fn load_active_accent_bits() -> u32 {
    #[cfg(test)]
    {
        TEST_ACTIVE_ACCENT.with(|c| c.get())
    }
    #[cfg(not(test))]
    {
        ACTIVE_ACCENT.load(Ordering::Relaxed)
    }
}

fn store_active_accent_bits(val: u32) {
    #[cfg(test)]
    {
        TEST_ACTIVE_ACCENT.with(|c| c.set(val));
    }
    #[cfg(not(test))]
    {
        ACTIVE_ACCENT.store(val, Ordering::Relaxed);
    }
}

/// Fully resolved, GPU-ready theme colors parsed from a `ThemeDefinition`.
#[derive(Debug, Clone, PartialEq)]
pub struct ResolvedTheme {
    pub id: String,
    pub name: String,
    pub is_dark: bool,
    // surfaces
    pub canvas_base: Rgba,
    pub bg_base: Rgba,
    pub bg_surface: Rgba,
    pub bg_surface_raised: Rgba,
    pub bg_elevated: Rgba,
    pub input_bg: Rgba,
    pub border: Rgba,
    pub popover: Rgba,
    pub term_bg: Rgba,
    pub term_fg: Rgba,
    pub term_prompt: Rgba,
    // accents
    pub primary_accent: Rgba,
    pub glow_blue: Rgba,
    pub glow_pink: Rgba,
    pub glow_green: Rgba,
    pub glow_amber: Rgba,
    pub link: Rgba,
    pub file_link: Rgba,
    // text
    pub text_primary: Rgba,
    pub text_secondary: Rgba,
    pub text_muted: Rgba,
    // syntax
    pub syntax_keyword: Rgba,
    pub syntax_function: Rgba,
    pub syntax_type: Rgba,
    pub syntax_string: Rgba,
    pub syntax_number: Rgba,
    pub syntax_comment: Rgba,
    pub syntax_operator: Rgba,
    pub syntax_variable: Rgba,
    pub syntax_constant: Rgba,
    pub syntax_attribute: Rgba,
    pub syntax_tag: Rgba,
    pub syntax_boolean: Rgba,
    pub syntax_delimiter: Rgba,
    pub syntax_punctuation: Rgba,
    // status
    pub status_success: Rgba,
    pub status_warning: Rgba,
    pub status_error: Rgba,
    pub status_info: Rgba,
}

impl ResolvedTheme {
    pub fn from_definition(def: &crate::config::ThemeDefinition) -> Self {
        use crate::config::parse_hex_color;
        let c_base = parse_hex_color(&def.surfaces.canvas_base).unwrap_or_else(|| rgb(0x0f0f0f));
        let b_base = parse_hex_color(&def.surfaces.bg_base).unwrap_or_else(|| rgb(0x141414));
        let b_surf = parse_hex_color(&def.surfaces.bg_surface).unwrap_or_else(|| rgb(0x191919));
        let b_raised = parse_hex_color(&def.surfaces.bg_surface_raised).unwrap_or_else(|| rgb(0x282828));
        let b_elevated = parse_hex_color(&def.surfaces.bg_elevated).unwrap_or_else(|| rgb(0x202020));
        let in_bg = parse_hex_color(&def.surfaces.input_bg).unwrap_or_else(|| rgb(0x1c1c1c));
        let brd = parse_hex_color(&def.surfaces.border).unwrap_or_else(|| rgb(0x2c2c2c));
        let pop = parse_hex_color(&def.surfaces.popover).unwrap_or_else(|| rgb(0x191919));

        let t_bg = parse_hex_color(&def.terminal.bg).unwrap_or_else(|| rgb(0x0f0f0f));
        let t_fg = parse_hex_color(&def.terminal.fg).unwrap_or_else(|| rgb(0xededed));
        let t_prompt = parse_hex_color(&def.terminal.prompt).unwrap_or_else(|| rgb(0x62c073));

        let p_accent = parse_hex_color(&def.accents.primary).unwrap_or_else(|| rgb(0xa87ffb));
        let g_blue = parse_hex_color(&def.accents.glow_blue).unwrap_or_else(|| rgba(0xc778dd1c));
        let g_pink = parse_hex_color(&def.accents.glow_pink).unwrap_or_else(|| rgba(0xa87ffb15));
        let g_green = parse_hex_color(&def.accents.glow_green).unwrap_or_else(|| rgba(0x62c0731a));
        let g_amber = parse_hex_color(&def.accents.glow_amber).unwrap_or_else(|| rgba(0xe5c07b1a));
        let lnk = parse_hex_color(&def.accents.link).unwrap_or_else(|| rgb(0x38bdf8));
        let f_lnk = parse_hex_color(&def.accents.file_link).unwrap_or_else(|| rgb(0xe5c07b));

        let txt_pri = parse_hex_color(&def.text.primary).unwrap_or_else(|| rgb(0xededed));
        let txt_sec = parse_hex_color(&def.text.secondary).unwrap_or_else(|| rgb(0xb4b4b4));
        let txt_mut = parse_hex_color(&def.text.muted).unwrap_or_else(|| rgb(0x7a7a7a));

        let syn_kw = parse_hex_color(&def.syntax.keyword).unwrap_or_else(|| rgb(0xf97583));
        let syn_fn = parse_hex_color(&def.syntax.function).unwrap_or_else(|| rgb(0xb392f0));
        let syn_ty = parse_hex_color(&def.syntax.r#type).unwrap_or_else(|| rgb(0x79b8ff));
        let syn_str = parse_hex_color(&def.syntax.string).unwrap_or_else(|| rgb(0x9ecbff));
        let syn_num = parse_hex_color(&def.syntax.number).unwrap_or_else(|| rgb(0x79b8ff));
        let syn_cmt = parse_hex_color(&def.syntax.comment).unwrap_or_else(|| rgb(0x7e888c));
        let syn_op = parse_hex_color(&def.syntax.operator).unwrap_or_else(|| rgb(0xf97583));
        let syn_var = parse_hex_color(&def.syntax.variable).unwrap_or_else(|| rgb(0xe1e4e8));
        let syn_cst = parse_hex_color(&def.syntax.constant).unwrap_or_else(|| rgb(0x79b8ff));
        let syn_att = parse_hex_color(&def.syntax.attribute).unwrap_or_else(|| rgb(0xb392f0));
        let syn_tag = parse_hex_color(&def.syntax.tag).unwrap_or_else(|| rgb(0x85e89d));
        let syn_bool = parse_hex_color(&def.syntax.boolean).unwrap_or_else(|| rgb(0x79b8ff));
        let syn_del = parse_hex_color(&def.syntax.delimiter).unwrap_or_else(|| rgb(0xf97583));
        let syn_punc = parse_hex_color(&def.syntax.punctuation).unwrap_or_else(|| rgb(0xbbbebf));

        let stat_succ = parse_hex_color(&def.status.success).unwrap_or_else(|| rgb(0x62c073));
        let stat_warn = parse_hex_color(&def.status.warning).unwrap_or_else(|| rgb(0xe5c07b));
        let stat_err = parse_hex_color(&def.status.error).unwrap_or_else(|| rgb(0xe06c75));
        let stat_info = parse_hex_color(&def.status.info).unwrap_or_else(|| rgb(0xc778dd));

        Self {
            id: def.id.clone(),
            name: def.name.clone(),
            is_dark: def.is_dark,
            canvas_base: c_base,
            bg_base: b_base,
            bg_surface: b_surf,
            bg_surface_raised: b_raised,
            bg_elevated: b_elevated,
            input_bg: in_bg,
            border: brd,
            popover: pop,
            term_bg: t_bg,
            term_fg: t_fg,
            term_prompt: t_prompt,
            primary_accent: p_accent,
            glow_blue: g_blue,
            glow_pink: g_pink,
            glow_green: g_green,
            glow_amber: g_amber,
            link: lnk,
            file_link: f_lnk,
            text_primary: txt_pri,
            text_secondary: txt_sec,
            text_muted: txt_mut,
            syntax_keyword: syn_kw,
            syntax_function: syn_fn,
            syntax_type: syn_ty,
            syntax_string: syn_str,
            syntax_number: syn_num,
            syntax_comment: syn_cmt,
            syntax_operator: syn_op,
            syntax_variable: syn_var,
            syntax_constant: syn_cst,
            syntax_attribute: syn_att,
            syntax_tag: syn_tag,
            syntax_boolean: syn_bool,
            syntax_delimiter: syn_del,
            syntax_punctuation: syn_punc,
            status_success: stat_succ,
            status_warning: stat_warn,
            status_error: stat_err,
            status_info: stat_info,
        }
    }
}

pub fn set_active_custom_theme(def: Option<crate::config::ThemeDefinition>) {
    let resolved = def.map(|d| ResolvedTheme::from_definition(&d));
    #[cfg(test)]
    {
        TEST_ACTIVE_CUSTOM_THEME.with(|cell| *cell.borrow_mut() = resolved);
    }
    #[cfg(not(test))]
    {
        if let Ok(mut lock) = ACTIVE_CUSTOM_THEME.write() {
            *lock = resolved;
        }
    }
}

pub fn active_custom_theme() -> Option<ResolvedTheme> {
    #[cfg(test)]
    {
        TEST_ACTIVE_CUSTOM_THEME.with(|cell| cell.borrow().clone())
    }
    #[cfg(not(test))]
    {
        ACTIVE_CUSTOM_THEME.read().ok().and_then(|lock| lock.clone())
    }
}

pub use crate::config::THEME_SCHEMA_VERSION;

pub fn set_active_workspace(path: Option<std::path::PathBuf>) {
    if let Ok(mut lock) = ACTIVE_WORKSPACE_PATH.write() {
        *lock = path;
    }
}

pub fn active_workspace() -> Option<std::path::PathBuf> {
    ACTIVE_WORKSPACE_PATH.read().ok().and_then(|lock| lock.clone())
}

pub fn custom_themes_dir() -> Option<std::path::PathBuf> {
    Some(hadron_lattice::user_hadron_dir()?.join("themes"))
}

pub fn custom_themes_dirs() -> Vec<std::path::PathBuf> {
    custom_themes_dirs_for_field(None)
}

pub fn custom_themes_dirs_for_field(field_path: Option<&std::path::Path>) -> Vec<std::path::PathBuf> {
    let mut dirs = Vec::new();
    if let Some(dir) = custom_themes_dir() {
        dirs.push(dir);
    }
    let ws = field_path.map(|p| p.to_path_buf()).or_else(active_workspace);
    if let Some(ws) = ws {
        if let Some(wsl_themes) = hadron_lattice::wsl::wsl_themes_dir_for_field(&ws) {
            if !dirs.contains(&wsl_themes) {
                dirs.push(wsl_themes);
            }
        }
    }
    dirs
}

/// Disambiguate a base theme name if it already exists, appending incremental variant numbers
/// (e.g. "Custom Obsidian Neutral 2", "Custom Obsidian Neutral 3").
pub fn next_available_theme_name(base_name: &str, existing: &[crate::config::ThemeDefinition]) -> String {
    let base = base_name.trim();
    let (root, start_num, is_copy) = if let Some(stripped) = base.strip_suffix(" (Copy)") {
        (stripped.trim(), 2, true)
    } else {
        let mut parts = base.rsplitn(2, ' ');
        let last = parts.next().unwrap_or("");
        if let Ok(num) = last.parse::<usize>() {
            let prefix = parts.next().unwrap_or("").trim();
            if !prefix.is_empty() {
                (prefix, num + 1, false)
            } else {
                (base, 2, false)
            }
        } else {
            (base, 2, false)
        }
    };

    if !is_copy && !existing.iter().any(|t| t.name.eq_ignore_ascii_case(base)) {
        return base.to_string();
    }

    if is_copy && !existing.iter().any(|t| t.name.eq_ignore_ascii_case(root)) {
        return root.to_string();
    }

    let mut n = start_num;
    loop {
        let candidate = format!("{root} {n}");
        if !existing.iter().any(|t| t.name.eq_ignore_ascii_case(&candidate)) {
            return candidate;
        }
        n += 1;
    }
}

pub fn load_custom_themes() -> Vec<crate::config::ThemeDefinition> {
    load_custom_themes_for_field(None)
}

pub fn load_custom_themes_for_field(field_path: Option<&std::path::Path>) -> Vec<crate::config::ThemeDefinition> {
    let dirs = custom_themes_dirs_for_field(field_path);
    if dirs.is_empty() {
        return Vec::new();
    }
    let mut all_themes = Vec::new();
    let mut seen_ids = std::collections::HashSet::new();
    for dir in &dirs {
        for theme in load_custom_themes_from_dir(dir) {
            if seen_ids.insert(theme.id.clone()) {
                all_themes.push(theme);
            }
        }
    }
    all_themes.sort_by(|a, b| a.name.cmp(&b.name));
    all_themes
}

/// Load all custom themes from `dir`, transparently migrating legacy `v0` files to
/// [`THEME_SCHEMA_VERSION`] (`1`) on disk and skipping files with unsupported future
/// `schema_version` values without overwriting them.
pub fn load_custom_themes_from_dir(dir: &std::path::Path) -> Vec<crate::config::ThemeDefinition> {
    if !dir.exists() {
        return Vec::new();
    }
    let mut themes = Vec::new();
    let mut migrated_ids = std::collections::HashSet::new();
    if let Ok(entries) = std::fs::read_dir(dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_file() && path.extension().and_then(|e| e.to_str()) == Some("json") {
                if let Ok(content) = std::fs::read_to_string(&path) {
                    if let Ok((theme, migrated)) =
                        crate::config::ThemeDefinition::from_versioned_json(&content)
                    {
                        if migrated {
                            migrated_ids.insert(theme.id.clone());
                        }
                        themes.push(theme);
                    }
                }
            }
        }
    }
    // Sort deterministically by id (which contains creation timestamp)
    themes.sort_by(|a, b| a.id.cmp(&b.id));

    // Ensure all custom themes have unique names by numbering duplicates (e.g. "Custom Obsidian Neutral 2")
    let names_modified = disambiguate_theme_names(&mut themes);
    for theme in &themes {
        if names_modified || migrated_ids.contains(&theme.id) {
            if let Err(e) = save_custom_theme_to_dir(dir, theme) {
                eprintln!(
                    "chamber: failed to persist migrated theme '{}' in {}: {e}",
                    theme.id,
                    dir.display()
                );
            }
        }
    }

    themes.sort_by(|a, b| a.name.cmp(&b.name));
    themes
}

/// Disambiguate duplicate theme names in-place by appending incremental variant numbers.
/// Returns true if any names were modified.
pub fn disambiguate_theme_names(themes: &mut [crate::config::ThemeDefinition]) -> bool {
    let mut modified = false;
    let mut allocated_names: Vec<String> = Vec::new();
    let original_names: Vec<String> = themes.iter().map(|t| t.name.clone()).collect();
    for theme in themes.iter_mut() {
        if allocated_names.iter().any(|n| n.eq_ignore_ascii_case(&theme.name)) {
            let mut n = 2;
            loop {
                let candidate = format!("{} {n}", theme.name);
                if !allocated_names.iter().any(|name| name.eq_ignore_ascii_case(&candidate))
                    && !original_names.iter().any(|name| name.eq_ignore_ascii_case(&candidate))
                {
                    theme.name = candidate.clone();
                    allocated_names.push(candidate);
                    modified = true;
                    break;
                }
                n += 1;
            }
        } else {
            allocated_names.push(theme.name.clone());
        }
    }
    modified
}

pub fn save_custom_theme(theme: &crate::config::ThemeDefinition) -> std::io::Result<()> {
    let Some(dir) = custom_themes_dir() else {
        return Err(std::io::Error::other("Could not resolve user themes directory"));
    };
    save_custom_theme_to_dir(&dir, theme)
}

pub fn save_custom_theme_to_dir(
    dir: &std::path::Path,
    theme: &crate::config::ThemeDefinition,
) -> std::io::Result<()> {
    let mut versioned = theme.clone();
    versioned.schema_version = THEME_SCHEMA_VERSION;
    let file_path = dir.join(format!("{}.json", versioned.id));
    hadron_lattice::json_store::write_json_atomic(&file_path, &versioned)
        .map_err(std::io::Error::other)
}

pub fn delete_custom_theme(id: &str) -> std::io::Result<()> {
    for dir in custom_themes_dirs() {
        let file_path = dir.join(format!("{id}.json"));
        if file_path.exists() {
            std::fs::remove_file(file_path)?;
        }
    }
    Ok(())
}

pub fn set_active_preset(preset: crate::config::ThemePreset) {
    let val = match preset {
        crate::config::ThemePreset::Obsidian => 0,
        crate::config::ThemePreset::Oled => 1,
        crate::config::ThemePreset::Midnight => 2,
        crate::config::ThemePreset::Tokyo => 3,
        crate::config::ThemePreset::Nord => 4,
        crate::config::ThemePreset::Catppuccin => 5,
        crate::config::ThemePreset::Gruvbox => 6,
        crate::config::ThemePreset::Daylight => 7,
    };
    store_active_preset_id(val);
    // Clear custom theme override when selecting a curated preset
    set_active_custom_theme(None);
}

pub fn active_preset() -> crate::config::ThemePreset {
    match load_active_preset_id() {
        1 => crate::config::ThemePreset::Oled,
        2 => crate::config::ThemePreset::Midnight,
        3 => crate::config::ThemePreset::Tokyo,
        4 => crate::config::ThemePreset::Nord,
        5 => crate::config::ThemePreset::Catppuccin,
        6 => crate::config::ThemePreset::Gruvbox,
        7 => crate::config::ThemePreset::Daylight,
        _ => crate::config::ThemePreset::Obsidian,
    }
}

fn daylight_resolved() -> &'static ResolvedTheme {
    static DAYLIGHT_RESOLVED: std::sync::OnceLock<ResolvedTheme> = std::sync::OnceLock::new();
    DAYLIGHT_RESOLVED.get_or_init(|| {
        ResolvedTheme::from_definition(&crate::config::ThemeDefinition::preset_daylight())
    })
}

fn resolve_color(select: impl FnOnce(&ResolvedTheme) -> Rgba, dark_default: Rgba) -> Rgba {
    if let Some(custom) = active_custom_theme() {
        select(&custom)
    } else if !active_preset().is_dark() {
        select(daylight_resolved())
    } else {
        dark_default
    }
}

pub fn set_active_accent(choice: crate::config::AccentChoice) {
    set_active_accent_rgb(choice.rgb());
}

pub fn set_active_accent_rgb(color: Rgba) {
    let r = (color.r * 255.0).round() as u32;
    let g = (color.g * 255.0).round() as u32;
    let b = (color.b * 255.0).round() as u32;
    let val = (r << 16) | (g << 8) | b;
    store_active_accent_bits(val);
}

pub fn active_accent() -> Rgba {
    if let Some(custom) = active_custom_theme() {
        return custom.primary_accent;
    }
    let val = load_active_accent_bits();
    let r = ((val >> 16) & 0xff) as f32 / 255.0;
    let g = ((val >> 8) & 0xff) as f32 / 255.0;
    let b = (val & 0xff) as f32 / 255.0;
    Rgba { r, g, b, a: 1.0 }
}

// --- the ambient field: a flat black housing (the frosted-glass-on-black look) ---
/// Layer 0 (Canvas Base): Deep obsidian canvas base fill (`#050505`).
pub fn canvas_base() -> Hsla {
    if let Some(custom) = active_custom_theme() {
        custom.canvas_base.into()
    } else {
        palette_for_preset(active_preset()).canvas_base.into()
    }
}

/// The near-black base — the opaque tone painted behind the rounded corners and the dark
/// end of the field wash (`#050505`).
pub fn field_base() -> Rgba {
    if let Some(custom) = active_custom_theme() {
        custom.canvas_base
    } else {
        palette_for_preset(active_preset()).canvas_base
    }
}
/// The top of the field wash (`#050505`).
pub fn field_bright() -> Rgba {
    field_base()
}
/// The near-black the wash settles into at the bottom / behind the panels (`#050505`).
pub fn field_deep() -> Rgba {
    field_base()
}

/// The quark-state hues, kept as a faint corner whisper — the same palette the presence
/// dots use, so the black field still carries the colours of the swarm's states, but at a
/// low enough alpha that the backdrop reads black, not as an aurora. Each is anchored to
/// one corner (see `app.rs`).
pub fn glow_blue() -> Rgba {
    if let Some(custom) = active_custom_theme() {
        custom.glow_blue
    } else if !is_dark() {
        rgba(0x0284c718)
    } else {
        rgba(0xc778dd1c) // working / excited — top-left (muted orchid)
    }
}
pub fn glow_pink() -> Rgba {
    if let Some(custom) = active_custom_theme() {
        custom.glow_pink
    } else if !is_dark() {
        rgba(0x7c3aed14)
    } else {
        rgba(0xa87ffb15) // thinking / reasoning — top-right (warm violet)
    }
}
pub fn glow_green() -> Rgba {
    if let Some(custom) = active_custom_theme() {
        custom.glow_green
    } else if !is_dark() {
        rgba(0x16a34a18)
    } else {
        rgba(0x62c0731a) // available — bottom-left
    }
}

// --- surfaces (recessed → raised) --- borderless glass surface hierarchy over cosmic obsidian base.
/// Recessed inner surface (deepest wells), the neutral panel tone (`#141414`).
pub fn bg_base() -> Rgba {
    if let Some(custom) = active_custom_theme() {
        custom.bg_base
    } else {
        palette_for_preset(active_preset()).bg_base
    }
}

/// The window/content backdrop token — the opaque housing behind the whole scene. (Kept
/// under the old name so the one call site that sets the root fill still reads a token.)
pub fn window_glint() -> Rgba {
    field_base()
}
/// A step-lighter neutral tone for lifted chrome and selected controls (`#202020`).
pub fn bg_elevated() -> Rgba {
    if let Some(custom) = active_custom_theme() {
        custom.bg_elevated
    } else {
        palette_for_preset(active_preset()).bg_elevated
    }
}

fn with_alpha_byte(base: Rgba, alpha: u8) -> Hsla {
    rgba(
        ((base.r * 255.0).round() as u32) << 24
            | ((base.g * 255.0).round() as u32) << 16
            | ((base.b * 255.0).round() as u32) << 8
            | (alpha as u32),
    )
    .into()
}

/// Layer 1 (Panels & Rails): Neutral dark panel layer (`#141414f2`).
pub fn glass_surface() -> Hsla {
    with_alpha_byte(bg_base(), 0xf2)
}

/// Tab bar background token matching main obsidian field (`#0f0f0f`).
pub fn tab_bar_bg() -> Rgba {
    canvas_base().into()
}

/// Layer 2 (Floating Cards & Modals): Elevated neutral dark cards (`#191919f8`).
pub fn glass_card() -> Hsla {
    with_alpha_byte(bg_surface(), 0xf8)
}

/// Highlights / rims: Neutral border sheen (`rgba(96, 96, 96, 0.22)`).
pub fn glass_highlight() -> Hsla {
    rgba(0x60606038).into()
}

/// Whether the active theme (custom or built-in preset) is dark.
pub fn is_dark() -> bool {
    if let Some(custom) = active_custom_theme() {
        custom.is_dark
    } else {
        active_preset().is_dark()
    }
}

/// Subtle 1px hairline border for elevated cards (`rgba(255, 255, 255, 0.07)` on dark themes,
/// `rgba(0, 0, 0, 0.10)` on light custom themes).
pub fn hairline_border() -> Hsla {
    if is_dark() {
        rgba(0xffffff12).into()
    } else {
        rgba(0x0000001a).into()
    }
}

// --- vector status halo indicators ---
/// Active status halo (theme info hue, Obsidian `#c778dd`) for tool execution / active state.
pub fn halo_active() -> Hsla {
    info().into()
}

/// Reasoning status halo (theme secondary accent, Obsidian `#a87ffb`) for reasoning / thinking state.
pub fn halo_reasoning() -> Hsla {
    accent_secondary().into()
}

/// Idle status halo (theme success hue, Obsidian `#62c073`) for ground / waiting / available state.
pub fn halo_idle() -> Hsla {
    success().into()
}

/// Error status halo (theme error hue, Obsidian `#e06c75`) for blocked / error state.
pub fn halo_error() -> Hsla {
    error().into()
}

/// Resolves the 8px GPU-native vector status halo indicator color for a given `QuarkState`.
pub fn halo_dot(state: QuarkState) -> Hsla {
    match state {
        QuarkState::Ground => halo_idle(),
        QuarkState::Excited => halo_active(),
        QuarkState::Thinking => halo_reasoning(),
        QuarkState::Waiting => halo_idle(),
        QuarkState::Blocked | QuarkState::Error => halo_error(),
    }
}

/// The fill for a **focused modal** (Settings card, Processes overlay, app menu) (`#101010`).
pub fn modal_surface() -> Rgba {
    bg_surface()
}

// --- terminal (a Zed-like screen) ---
/// The terminal screen surface — `#0f0f0f` main bg (or active theme override).
pub fn term_bg() -> Rgba {
    if let Some(custom) = active_custom_theme() {
        custom.term_bg
    } else {
        palette_for_preset(active_preset()).term_bg
    }
}
/// Default terminal output foreground — crisp primary text (`#ededed` on dark, `#1f2328` on light).
pub fn term_fg() -> Rgba {
    resolve_color(|t| t.term_fg, rgb(0xededed))
}
/// Resolve a VTE cell `(r, g, b)` tuple to a concrete theme-aware `Rgba`.
/// Maps `pty::DEFAULT_FG` to `term_fg()` and `pty::DEFAULT_BG` to `term_bg()` so
/// default, inverted, selected, and block-cursor cells track the active theme.
pub fn resolve_term_color((r, g, b): (u8, u8, u8)) -> Rgba {
    if (r, g, b) == crate::pty::DEFAULT_FG {
        term_fg()
    } else if (r, g, b) == crate::pty::DEFAULT_BG {
        term_bg()
    } else {
        rgb(((r as u32) << 16) | ((g as u32) << 8) | (b as u32))
    }
}
/// Resolve a VTE cell background tuple to an optional fill color.
/// Returns `None` (transparent) when the cell uses `pty::DEFAULT_BG` so the
/// underlying terminal container surface (`term_bg()`) shows through seamlessly
/// without painting a mismatched inner rectangle.
pub fn resolve_term_cell_bg(bg_rgb: (u8, u8, u8)) -> Option<Rgba> {
    if bg_rgb == crate::pty::DEFAULT_BG {
        None
    } else {
        Some(resolve_term_color(bg_rgb))
    }
}
/// The shell prompt (`user@host: cwd$`) — emerald-mint green (`#62c073` on dark, `#1a7f37` on light).
pub fn term_prompt() -> Rgba {
    resolve_color(|t| t.term_prompt, rgb(0x62c073))
}
pub fn bg_surface() -> Rgba {
    if let Some(custom) = active_custom_theme() {
        custom.bg_surface
    } else {
        palette_for_preset(active_preset()).bg_surface
    }
}
pub fn bg_surface_raised() -> Rgba {
    if let Some(custom) = active_custom_theme() {
        custom.bg_surface_raised
    } else {
        palette_for_preset(active_preset()).bg_surface_raised
    }
}
pub fn input_bg() -> Rgba {
    if let Some(custom) = active_custom_theme() {
        custom.input_bg
    } else {
        palette_for_preset(active_preset()).input_bg
    }
}
pub fn popover() -> Rgba {
    if let Some(custom) = active_custom_theme() {
        custom.popover
    } else {
        palette_for_preset(active_preset()).bg_surface
    }
}
pub fn border() -> Rgba {
    if let Some(custom) = active_custom_theme() {
        custom.border
    } else {
        palette_for_preset(active_preset()).border
    }
}

// --- text tiers ---
pub fn text() -> Rgba {
    resolve_color(|t| t.text_primary, rgb(0xededed))
}
pub fn text_secondary() -> Rgba {
    resolve_color(|t| t.text_secondary, rgb(0xb4b4b4))
}
pub fn text_muted() -> Rgba {
    resolve_color(|t| t.text_muted, rgb(0x7a7a7a))
}

/// Blinking text-input cursor (caret) color: crisp pure white on dark themes
/// (maximizing readability against dark `input_bg` rather than accent purple),
/// and primary dark ink (`text()`) on light themes (`Daylight Paper` / custom light)
/// so the cursor stays high-contrast against light `input_bg`.
pub fn caret() -> Rgba {
    if is_dark() {
        rgb(0xffffff)
    } else {
        text()
    }
}

// --- GitHub Semantic Syntax Tokens ---
pub fn syntax_attribute() -> Rgba { resolve_color(|t| t.syntax_attribute, rgb(0xb392f0)) }
pub fn syntax_boolean() -> Rgba { resolve_color(|t| t.syntax_boolean, rgb(0x79b8ff)) }
pub fn syntax_comment() -> Rgba { resolve_color(|t| t.syntax_comment, rgb(0x7e888c)) }
pub fn syntax_constant() -> Rgba { resolve_color(|t| t.syntax_constant, rgb(0x79b8ff)) }
pub fn syntax_function() -> Rgba { resolve_color(|t| t.syntax_function, rgb(0xb392f0)) }
pub fn syntax_keyword() -> Rgba { resolve_color(|t| t.syntax_keyword, rgb(0xf97583)) }
pub fn syntax_number() -> Rgba { resolve_color(|t| t.syntax_number, rgb(0x79b8ff)) }
pub fn syntax_operator() -> Rgba { resolve_color(|t| t.syntax_operator, rgb(0xf97583)) }
pub fn syntax_punctuation() -> Rgba { resolve_color(|t| t.syntax_punctuation, rgb(0xbbbebf)) }
pub fn syntax_delimiter() -> Rgba { resolve_color(|t| t.syntax_delimiter, rgb(0xf97583)) }
pub fn syntax_string() -> Rgba { resolve_color(|t| t.syntax_string, rgb(0x9ecbff)) }
pub fn syntax_tag() -> Rgba { resolve_color(|t| t.syntax_tag, rgb(0x85e89d)) }
pub fn syntax_literal() -> Rgba { resolve_color(|t| t.syntax_tag, rgb(0x85e89d)) }
pub fn syntax_type() -> Rgba { resolve_color(|t| t.syntax_type, rgb(0x79b8ff)) }
pub fn syntax_variable() -> Rgba { resolve_color(|t| t.syntax_variable, rgb(0xe1e4e8)) }
pub fn syntax_variable_special() -> Rgba { resolve_color(|t| t.primary_accent, rgb(0xffab70)) }

/// Semantic color for file category icons in the file tree and workspace viewers.
pub fn file_icon_color_for_path(path: &str) -> Rgba {
    let p = std::path::Path::new(path);
    let ext = p.extension().and_then(|e| e.to_str()).unwrap_or("").to_lowercase();
    let name = p.file_name().and_then(|f| f.to_str()).unwrap_or("").to_lowercase();
    let dark = is_dark();

    match ext.as_str() {
        // Code / Logic
        "rs" | "go" | "c" | "cpp" | "cc" | "h" | "hpp" | "zig" => {
            if dark { rgb(0xb392f0) } else { rgb(0x8250df) }
        }
        "ts" | "tsx" | "js" | "jsx" | "py" | "java" | "kt" | "swift" | "rb" | "php" | "lua" => {
            if dark { rgb(0x79b8ff) } else { rgb(0x0550ae) }
        }
        "sh" | "bash" | "zsh" => {
            if dark { rgb(0xf97583) } else { rgb(0xcf222e) }
        }
        // Prose / Docs
        "md" | "markdown" | "txt" | "org" | "adoc" | "rst" => {
            if dark { rgb(0x85e89d) } else { rgb(0x116329) }
        }
        // Config / Data
        "json" | "toml" | "yaml" | "yml" | "xml" | "ini" | "env" | "lock" | "csv" | "sql" => {
            if dark { rgb(0xffab70) } else { rgb(0x9a6700) }
        }
        // Web / Styling
        "html" | "htm" | "css" | "scss" | "sass" | "less" => {
            if dark { rgb(0xf97583) } else { rgb(0xcf222e) }
        }
        // Media / Assets / Binary
        "png" | "jpg" | "jpeg" | "gif" | "svg" | "ico" | "webp" | "wasm" | "ttf" | "woff" | "woff2" => {
            if dark { rgb(0x48a0c7) } else { rgb(0x0969da) }
        }
        _ => {
            if name == "dockerfile" || name == "makefile" || name == "cargo.lock" {
                if dark { rgb(0xffab70) } else { rgb(0x9a6700) }
            } else if dark {
                rgb(0xbbbebf)
            } else {
                rgb(0x4b5563)
            }
        }
    }
}

/// Accent color gradient and token ramp.
pub fn accent() -> Rgba {
    active_accent()
}

/// Palette tokens resolved from a curated ThemePreset.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PresetPalette {
    pub canvas_base: Rgba,
    pub bg_base: Rgba,
    pub bg_surface: Rgba,
    pub bg_surface_raised: Rgba,
    pub bg_elevated: Rgba,
    pub input_bg: Rgba,
    pub term_bg: Rgba,
    pub border: Rgba,
    pub success: Rgba,
    pub warning: Rgba,
    pub error: Rgba,
    pub info: Rgba,
    pub accent_secondary: Rgba,
}

pub fn palette_for_preset(preset: crate::config::ThemePreset) -> PresetPalette {
    match preset {
        crate::config::ThemePreset::Obsidian => PresetPalette {
            canvas_base: rgb(0x0f0f0f),
            bg_base: rgb(0x141414),
            bg_surface: rgb(0x191919),
            bg_surface_raised: rgb(0x282828),
            bg_elevated: rgb(0x202020),
            input_bg: rgb(0x1c1c1c),
            term_bg: rgb(0x0f0f0f),
            border: rgb(0x2c2c2c),
            success: rgb(0x62c073),
            warning: rgb(0xe5c07b),
            error: rgb(0xe06c75),
            info: rgb(0xc778dd),
            accent_secondary: rgb(0xa87ffb),
        },
        crate::config::ThemePreset::Oled => PresetPalette {
            canvas_base: rgb(0x000000),
            bg_base: rgb(0x050505),
            bg_surface: rgb(0x0a0a0a),
            bg_surface_raised: rgb(0x141414),
            bg_elevated: rgb(0x1a1a1a),
            input_bg: rgb(0x101010),
            term_bg: rgb(0x000000),
            border: rgb(0x383838),
            success: rgb(0x62c073),
            warning: rgb(0xe5c07b),
            error: rgb(0xe06c75),
            info: rgb(0xc778dd),
            accent_secondary: rgb(0xa87ffb),
        },
        crate::config::ThemePreset::Midnight => PresetPalette {
            canvas_base: rgb(0x090d16),
            bg_base: rgb(0x0f172a),
            bg_surface: rgb(0x1e293b),
            bg_surface_raised: rgb(0x283548),
            bg_elevated: rgb(0x334155),
            input_bg: rgb(0x172033),
            term_bg: rgb(0x0b1120),
            border: rgb(0x475569),
            success: rgb(0x62c073),
            warning: rgb(0xe5c07b),
            error: rgb(0xe06c75),
            info: rgb(0x38bdf8),
            accent_secondary: rgb(0x9d7cd8),
        },
        crate::config::ThemePreset::Tokyo => PresetPalette {
            canvas_base: rgb(0x0d0f18),
            bg_base: rgb(0x131622),
            bg_surface: rgb(0x1a1e2e),
            bg_surface_raised: rgb(0x24293e),
            bg_elevated: rgb(0x2f354f),
            input_bg: rgb(0x181c2b),
            term_bg: rgb(0x0f121d),
            border: rgb(0x414868),
            success: rgb(0x73daca),
            warning: rgb(0xe0af68),
            error: rgb(0xf7768e),
            info: rgb(0x7aa2f7),
            accent_secondary: rgb(0xbb9af7),
        },
        crate::config::ThemePreset::Nord => PresetPalette {
            canvas_base: rgb(0x242933),
            bg_base: rgb(0x2e3440),
            bg_surface: rgb(0x3b4252),
            bg_surface_raised: rgb(0x434c5e),
            bg_elevated: rgb(0x4c566a),
            input_bg: rgb(0x2e3440),
            term_bg: rgb(0x2e3440),
            border: rgb(0x4c566a),
            success: rgb(0xa3be8c),
            warning: rgb(0xebcb8b),
            error: rgb(0xbf616a),
            info: rgb(0x81a1c1),
            accent_secondary: rgb(0xb48ead),
        },
        crate::config::ThemePreset::Catppuccin => PresetPalette {
            canvas_base: rgb(0x11111b),
            bg_base: rgb(0x181825),
            bg_surface: rgb(0x1e1e2e),
            bg_surface_raised: rgb(0x313244),
            bg_elevated: rgb(0x45475a),
            input_bg: rgb(0x181825),
            term_bg: rgb(0x181825),
            border: rgb(0x45475a),
            success: rgb(0xa6e3a1),
            warning: rgb(0xf9e2af),
            error: rgb(0xf38ba8),
            info: rgb(0x89b4fa),
            accent_secondary: rgb(0xf5c2e7),
        },
        crate::config::ThemePreset::Gruvbox => PresetPalette {
            canvas_base: rgb(0x1d2021),
            bg_base: rgb(0x282828),
            bg_surface: rgb(0x32302f),
            bg_surface_raised: rgb(0x3c3836),
            bg_elevated: rgb(0x504945),
            input_bg: rgb(0x282828),
            term_bg: rgb(0x282828),
            border: rgb(0x504945),
            success: rgb(0xb8bb26),
            warning: rgb(0xfabd2f),
            error: rgb(0xfb4934),
            info: rgb(0x83a598),
            accent_secondary: rgb(0xd3869b),
        },
        crate::config::ThemePreset::Daylight => {
            let d = daylight_resolved();
            PresetPalette {
                canvas_base: d.canvas_base,
                bg_base: d.bg_base,
                bg_surface: d.bg_surface,
                bg_surface_raised: d.bg_surface_raised,
                bg_elevated: d.bg_elevated,
                input_bg: d.input_bg,
                term_bg: d.term_bg,
                border: d.border,
                success: d.status_success,
                warning: d.status_warning,
                error: d.status_error,
                info: d.status_info,
                accent_secondary: d.primary_accent,
            }
        }
    }
}

// --- semantic status and chrome tokens ---
/// Semantic success status color (e.g. tests passing, added files, completion).
pub fn success() -> Rgba {
    if let Some(custom) = active_custom_theme() {
        custom.status_success
    } else {
        palette_for_preset(active_preset()).success
    }
}

/// Semantic warning status color (e.g. modified files, waiting states, caveats).
pub fn warning() -> Rgba {
    if let Some(custom) = active_custom_theme() {
        custom.status_warning
    } else {
        palette_for_preset(active_preset()).warning
    }
}

/// Semantic error / danger status color (e.g. failures, deleted files, close-button hovers).
pub fn error() -> Rgba {
    if let Some(custom) = active_custom_theme() {
        custom.status_error
    } else {
        palette_for_preset(active_preset()).error
    }
}

/// Semantic info status color (e.g. working state, informative notices, links).
pub fn info() -> Rgba {
    if let Some(custom) = active_custom_theme() {
        custom.status_info
    } else {
        palette_for_preset(active_preset()).info
    }
}

/// Contextual alias for git added file badges and diff additions.
pub fn git_added() -> Rgba {
    success()
}

/// Contextual alias for git modified file badges and diff changes.
pub fn git_modified() -> Rgba {
    warning()
}

/// Contextual alias for git deleted file badges and diff deletions.
pub fn git_deleted() -> Rgba {
    error()
}

/// Chrome border token for top-level window framing.
pub fn window_border() -> Rgba {
    border()
}

/// Background token for text and cell selection highlights.
pub fn selection_bg() -> Rgba {
    active_accent().opacity(0.30)
}

/// A muted, low-alpha amethyst for chrome that should whisper rather than shout —
/// the focused chat-input border.
pub fn accent_soft() -> Rgba {
    active_accent().opacity(0.40)
}
pub fn accent_secondary() -> Rgba {
    if let Some(custom) = active_custom_theme() {
        Rgba { a: 1.0, ..custom.glow_pink }
    } else {
        palette_for_preset(active_preset()).accent_secondary
    }
}
/// Modal backdrop scrim (`rgba(0, 0, 0, 0.60)`).
pub fn backdrop_scrim() -> Rgba {
    rgba(0x00000099)
}
/// Focused input/composer rim derived from the active theme text hue.
pub fn border_focus() -> Hsla {
    text().opacity(0.22).into()
}
/// Subtle destructive hover/badge wash derived from the active theme error token.
pub fn danger_soft() -> Rgba {
    error().opacity(0.20)
}
/// Subtle hover wash over neutral dark surfaces.
pub fn surface_hover() -> Rgba {
    text().opacity(0.06)
}
/// Active/selected chrome wash over neutral dark surfaces.
pub fn surface_active() -> Rgba {
    text().opacity(0.12)
}
/// Theme-derived scrollbar thumb fill.
pub fn scrollbar_thumb() -> Rgba {
    text().opacity(0.25)
}
/// Theme-derived scrollbar thumb hover fill.
pub fn scrollbar_thumb_hover() -> Rgba {
    text().opacity(0.62)
}
/// Four-dot brand constellation palette derived from active theme semantic hues.
pub fn quark_constellation_colors() -> [Rgba; 4] {
    [info(), accent_secondary(), success(), warning()]
}
/// Eight-hue diagram/chart palette led by the active theme's semantic tokens.
pub fn diagram_palette() -> [Rgba; 8] {
    [
        info(),
        success(),
        warning(),
        accent_secondary(),
        error(),
        command(),
        text_secondary(),
        mention(),
    ]
}
pub fn danger() -> Rgba {
    rgb(0xef4444) // standard red — window close-button hover
}
/// Chat `@mention` foreground color — rose-pink `#f472b6` on dark, `#be185d` on light.
pub fn mention() -> Rgba {
    if is_dark() { rgb(0xf472b6) } else { rgb(0xbe185d) }
}
/// Chat `/command` foreground color — teal `#2dd4bf` on dark, `#0f766e` on light.
pub fn command() -> Rgba {
    if is_dark() { rgb(0x2dd4bf) } else { rgb(0x0f766e) }
}
/// Markdown link colour in chat — default palette blue #38bdf8 on dark, #0969da on light.
pub fn link() -> Rgba {
    resolve_color(|t| t.link, rgb(0x38bdf8))
}
/// File link colour in chat — default warm amber #e5c07b on dark, #9a6700 on light.
pub fn file_link() -> Rgba {
    resolve_color(|t| t.file_link, rgb(0xe5c07b))
}
pub fn link_hex() -> String {
    let c = link();
    let r = (c.r * 255.0).round() as u8;
    let g = (c.g * 255.0).round() as u8;
    let b = (c.b * 255.0).round() as u8;
    format!("#{r:02x}{g:02x}{b:02x}")
}
pub fn link_hover() -> Rgba {
    link()
}
pub fn link_active() -> Rgba {
    link()
}

/// Roster chip color for a quark's lifecycle state (the status ramp).
pub fn quark_state(state: QuarkState) -> Rgba {
    if !is_dark() {
        return match state {
            QuarkState::Ground => rgb(0x52525b),   // zinc-600 — readable neutral on paper
            QuarkState::Excited => rgb(0x9333ea),  // deep orchid — active
            QuarkState::Thinking => rgb(0x6d28d9), // deep violet — reasoning
            QuarkState::Waiting => rgb(0xb45309),  // deep amber — waiting
            QuarkState::Blocked | QuarkState::Error => rgb(0xdc2626), // deep crimson — conflict/error
        };
    }
    match state {
        QuarkState::Ground => rgb(0x8e8e8e),   // neutral pewter gray
        QuarkState::Excited => rgb(0xc778dd),  // muted orchid — active
        QuarkState::Thinking => rgb(0xa87ffb), // warm violet — reasoning
        QuarkState::Waiting => rgb(0xe5c07b),  // warm amber — waiting
        QuarkState::Blocked | QuarkState::Error => rgb(0xe06c75), // coral red — conflict/error
    }
}

/// Presence-dot color for the roster user-list — traffic-light semantics
/// (green available · violet/orchid working · amber waiting · red unavailable), distinct
/// from the [`quark_state`] accent ramp used elsewhere.
pub fn presence(state: QuarkState) -> Rgba {
    if !is_dark() {
        return match state {
            QuarkState::Ground => rgb(0x15803d), // deep forest green — available
            QuarkState::Excited | QuarkState::Thinking => rgb(0x6d28d9), // deep violet — working
            QuarkState::Waiting => rgb(0xb45309), // deep amber — waiting on a decision
            QuarkState::Blocked | QuarkState::Error => rgb(0xdc2626), // deep crimson — unavailable
        };
    }
    match state {
        QuarkState::Ground => rgb(0x62c073), // emerald-mint — available
        QuarkState::Excited | QuarkState::Thinking => rgb(0xa87ffb), // warm violet — working
        QuarkState::Waiting => rgb(0xe5c07b), // warm amber — waiting on a decision
        QuarkState::Blocked | QuarkState::Error => rgb(0xe06c75), // coral red — unavailable
    }
}

pub fn presence_disabled() -> Rgba {
    rgb(0x71717a) // zinc-500 gray
}

/// One-word presence label matching [`presence`], for tooltips/subtitles.
pub fn presence_label(state: QuarkState) -> &'static str {
    match state {
        QuarkState::Ground => "available",
        QuarkState::Excited | QuarkState::Thinking => "working",
        QuarkState::Waiting => "waiting",
        QuarkState::Blocked | QuarkState::Error => "unavailable",
    }
}

/// The auto-assignment palette: distinct, legible hues a quark cycles through by name
/// when it has no custom colour. Exposed so a colour picker can offer them as presets.
pub const AUTO_PALETTE: [u32; 12] = [
    0xc778dd, // muted orchid
    0x62c073, // emerald-mint
    0xa87ffb, // warm violet
    0xe5c07b, // warm amber
    0xe06c75, // coral red
    0x8e8e8e, // neutral pewter gray
    0x2dd4bf, // soft ice teal
    0x10b981, // muted sage green
    0xf97316, // soft terracotta orange
    0xf472b6, // warm rose
    0xc084fc, // soft orchid
    0x9333ea, // muted royal purple
];

/// High-contrast light-paper counterpart to [`AUTO_PALETTE`] for actor headers
/// when `!is_dark()` (all 12 slots meet >= 4.5:1 contrast on `#f6f7f9`/`#ffffff`).
pub const AUTO_PALETTE_LIGHT: [u32; 12] = [
    0x9333ea, // deep orchid purple
    0x15803d, // deep forest green
    0x6d28d9, // deep royal violet
    0xb45309, // deep warm amber
    0xcf222e, // deep crimson red
    0x52525b, // deep zinc slate
    0x0f766e, // deep teal
    0x047857, // deep emerald
    0xc2410c, // deep burnt orange
    0xbe185d, // deep rose magenta
    0x1d4ed8, // deep cobalt blue
    0x7e22ce, // deep plum purple
];

/// A stable hue for a chat author's header, so who-said-what scans at a glance.
/// Human/gluon are fixed; quarks cycle through [`AUTO_PALETTE`] (dark) or
/// [`AUTO_PALETTE_LIGHT`] (light) by name. This is the **fallback** — a quark with a
/// custom colour resolves to that instead (see `ChamberView`/`Chamber::color_for`).
pub fn actor_hue(actor: &str) -> Rgba {
    let dark = is_dark();
    match actor {
        "human" => text(), // primary theme ink — crisp white on dark, dark ink on light
        "gluon" => {
            if dark {
                rgb(0xc778dd) // muted orchid — the system
            } else {
                rgb(0x9333ea) // deep orchid — readable on light paper
            }
        }
        other => {
            let palette = if dark {
                &AUTO_PALETTE
            } else {
                &AUTO_PALETTE_LIGHT
            };
            let idx = (other.bytes().fold(0u32, |a, b| a.wrapping_add(b as u32)) as usize)
                % palette.len();
            rgb(palette[idx])
        }
    }
}

/// Choose a high-contrast foreground color (`#0f0f0f` vs `#ffffff`) for a solid semantic fill.
pub fn contrast_foreground_for_bg(bg: Rgba) -> Hsla {
    let lum = 0.2126 * bg.r + 0.7152 * bg.g + 0.0722 * bg.b;
    if lum >= 0.42 {
        rgb(0x0f0f0f).into()
    } else {
        rgb(0xffffff).into()
    }
}

#[cfg(test)]
static THEME_TEST_MUTEX: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[cfg(test)]
pub(crate) struct ObsidianThemeGuard {
    _guard: std::sync::MutexGuard<'static, ()>,
}

#[cfg(test)]
impl Drop for ObsidianThemeGuard {
    fn drop(&mut self) {
        set_active_preset(crate::config::ThemePreset::Obsidian);
        set_active_accent(crate::config::AccentChoice::Amethyst);
        set_active_custom_theme(None);
    }
}

#[cfg(test)]
pub(crate) fn lock_obsidian_theme() -> ObsidianThemeGuard {
    let guard = THEME_TEST_MUTEX.lock().unwrap_or_else(|e| e.into_inner());
    set_active_preset(crate::config::ThemePreset::Obsidian);
    set_active_accent(crate::config::AccentChoice::Amethyst);
    set_active_custom_theme(None);
    ObsidianThemeGuard { _guard: guard }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{rgb, rgba, Hsla};

    #[test]
    fn test_canvas_base_token() {
        let _guard = lock_obsidian_theme();
        let base = canvas_base();
        let expected: Hsla = rgb(0x0f0f0f).into();
        assert_eq!(base, expected);
        assert_eq!(base.a, 1.0);
    }

    #[test]
    fn test_glass_surface_token() {
        let _guard = lock_obsidian_theme();
        let surface = glass_surface();
        let expected: Hsla = rgba(0x141414f2).into();
        assert_eq!(surface, expected);
    }

    #[test]
    fn test_tab_bar_bg_token() {
        let _guard = lock_obsidian_theme();
        let bg = tab_bar_bg();
        let expected = rgb(0x0f0f0f);
        assert_eq!(bg, expected);
    }

    #[test]
    fn test_glass_card_token() {
        let _guard = lock_obsidian_theme();
        let card = glass_card();
        let expected: Hsla = rgba(0x191919f8).into();
        assert_eq!(card, expected);
    }

    #[test]
    fn test_neutral_palette_tokens() {
        let _guard = lock_obsidian_theme();
        assert_eq!(canvas_base(), rgb(0x0f0f0f).into());
        assert_eq!(bg_base(), rgb(0x141414));
        assert_eq!(modal_surface(), rgb(0x191919));
        assert_eq!(bg_surface(), rgb(0x191919));
        assert_eq!(popover(), rgb(0x191919));
        assert_eq!(input_bg(), rgb(0x1c1c1c));
        assert_eq!(bg_elevated(), rgb(0x202020));
        assert_eq!(bg_surface_raised(), rgb(0x282828));
        assert_eq!(border(), rgb(0x2c2c2c));
        assert_eq!(text(), rgb(0xededed));
        assert_eq!(term_fg(), rgb(0xededed));
        assert_eq!(text_secondary(), rgb(0xb4b4b4));
        assert_eq!(text_muted(), rgb(0x7a7a7a));
        assert_ne!(text_secondary(), text_muted());
    }

    #[test]
    fn test_obsidian_five_step_elevation_ramp() {
        let _guard = lock_obsidian_theme();
        let ramp = [
            field_base(),
            bg_base(),
            bg_surface(),
            input_bg(),
            bg_elevated(),
            bg_surface_raised(),
            border(),
        ];
        let mut prev_luma: Option<u8> = None;
        for surface in ramp {
            let r = (surface.r * 255.0).round() as u8;
            let g = (surface.g * 255.0).round() as u8;
            let b = (surface.b * 255.0).round() as u8;
            assert_eq!(r, g);
            assert_eq!(g, b);
            if let Some(prev) = prev_luma {
                assert!(r > prev, "elevation step {r:#x} must exceed {prev:#x}");
            }
            prev_luma = Some(r);
        }
        assert_ne!(glass_card(), glass_surface());
    }

    #[test]
    fn test_halo_and_accent_secondary_track_active_theme() {
        let _guard = lock_obsidian_theme();
        set_active_preset(crate::config::ThemePreset::Tokyo);
        assert_eq!(accent_secondary(), rgb(0xbb9af7));
        assert_eq!(halo_active(), Hsla::from(rgb(0x7aa2f7)));
        assert_eq!(halo_reasoning(), Hsla::from(rgb(0xbb9af7)));
        assert_eq!(halo_idle(), Hsla::from(rgb(0x73daca)));
        assert_eq!(halo_error(), Hsla::from(rgb(0xf7768e)));

        let mut custom = crate::config::ThemeDefinition::preset_obsidian();
        custom.accents.glow_pink = "#123456".into();
        custom.status.info = "#224466".into();
        custom.status.success = "#335577".into();
        custom.status.error = "#446688".into();
        set_active_custom_theme(Some(custom));
        assert_eq!(accent_secondary(), rgb(0x123456));
        assert_eq!(halo_reasoning(), Hsla::from(rgb(0x123456)));
        assert_eq!(halo_active(), Hsla::from(rgb(0x224466)));
        assert_eq!(halo_idle(), Hsla::from(rgb(0x335577)));
        assert_eq!(halo_error(), Hsla::from(rgb(0x446688)));
    }

    /// Strips `//` line comments, `/* ... */` block comments, and Rust string literals
    /// (`"..."`, `b"..."`, `r#"..."#`, `br#"..."#`) while preserving newline counts so
    /// 1-based line numbers remain exact for source-guard diagnostics.
    fn strip_comments_and_string_literals_preserving_lines(src: &str) -> String {
        let mut out = String::with_capacity(src.len());
        let bytes = src.as_bytes();
        let mut i = 0usize;
        while i < bytes.len() {
            // Line comment: skip until newline (keep '\n' in main loop).
            if bytes[i] == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'/' {
                while i < bytes.len() && bytes[i] != b'\n' {
                    i += 1;
                }
                continue;
            }
            // Block comment (supports nesting): preserve newlines.
            if bytes[i] == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'*' {
                i += 2;
                let mut depth = 1usize;
                while i < bytes.len() && depth > 0 {
                    if bytes[i] == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'*' {
                        depth += 1;
                        i += 2;
                    } else if bytes[i] == b'*' && i + 1 < bytes.len() && bytes[i + 1] == b'/' {
                        depth -= 1;
                        i += 2;
                    } else {
                        if bytes[i] == b'\n' {
                            out.push('\n');
                        }
                        i += 1;
                    }
                }
                continue;
            }
            let prev_is_ident =
                i > 0 && (bytes[i - 1].is_ascii_alphanumeric() || bytes[i - 1] == b'_');
            // Char or byte literal (`'a'`, `'\''`, `'"'`, `'\u{...}'`, `b'"'`): keep verbatim
            // so `'"'` does not open a string literal, while ignoring lifetimes (`'a`).
            let char_quote = if bytes[i] == b'\'' {
                Some(i)
            } else if !prev_is_ident
                && bytes[i] == b'b'
                && i + 1 < bytes.len()
                && bytes[i + 1] == b'\''
            {
                Some(i + 1)
            } else {
                None
            };
            if let Some(q_idx) = char_quote {
                let char_end = if q_idx + 1 < bytes.len() && bytes[q_idx + 1] == b'\\' {
                    let mut j = q_idx + 2;
                    if j < bytes.len() {
                        let esc = src[j..].chars().next().expect("valid utf-8");
                        j += esc.len_utf8();
                        while j < bytes.len()
                            && bytes[j] != b'\''
                            && bytes[j] != b'\n'
                            && j - q_idx <= 12
                        {
                            let ch = src[j..].chars().next().expect("valid utf-8");
                            j += ch.len_utf8();
                        }
                        (j < bytes.len() && bytes[j] == b'\'').then_some(j + 1)
                    } else {
                        None
                    }
                } else if q_idx + 1 < bytes.len() {
                    let ch = src[q_idx + 1..].chars().next().expect("valid utf-8");
                    let after = q_idx + 1 + ch.len_utf8();
                    (ch != '\'' && ch != '\n' && ch != '\r' && bytes.get(after) == Some(&b'\''))
                        .then_some(after + 1)
                } else {
                    None
                };
                if let Some(end) = char_end {
                    out.push_str(&src[i..end]);
                    i = end;
                    continue;
                }
            }
            // Raw or byte-raw string literal: r"...", r#"..."#, br"...", br#"..."#.
            let raw_start = if !prev_is_ident && bytes[i] == b'r' {
                Some(i + 1)
            } else if !prev_is_ident
                && bytes[i] == b'b'
                && i + 1 < bytes.len()
                && bytes[i + 1] == b'r'
            {
                Some(i + 2)
            } else {
                None
            };
            if let Some(mut j) = raw_start {
                let mut hashes = 0usize;
                while j < bytes.len() && bytes[j] == b'#' {
                    hashes += 1;
                    j += 1;
                }
                if j < bytes.len() && bytes[j] == b'"' {
                    j += 1;
                    let mut newlines = 0usize;
                    while j < bytes.len() {
                        if bytes[j] == b'\n' {
                            newlines += 1;
                        }
                        if bytes[j] == b'"' {
                            let mut k = j + 1;
                            let mut matched = 0usize;
                            while matched < hashes && k < bytes.len() && bytes[k] == b'#' {
                                matched += 1;
                                k += 1;
                            }
                            if matched == hashes {
                                j = k;
                                break;
                            }
                        }
                        j += 1;
                    }
                    out.push_str("\"\"");
                    for _ in 0..newlines {
                        out.push('\n');
                    }
                    i = j;
                    continue;
                }
            }
            // Byte string literal `b"..."` or normal string literal `"..."`.
            let str_quote = if bytes[i] == b'"' {
                Some(i)
            } else if !prev_is_ident
                && bytes[i] == b'b'
                && i + 1 < bytes.len()
                && bytes[i + 1] == b'"'
            {
                Some(i + 1)
            } else {
                None
            };
            if let Some(q_idx) = str_quote {
                i = q_idx + 1;
                let mut newlines = 0usize;
                while i < bytes.len() {
                    if bytes[i] == b'\\' && i + 1 < bytes.len() {
                        if bytes[i + 1] == b'\n' {
                            newlines += 1;
                        }
                        i += 2;
                        continue;
                    }
                    if bytes[i] == b'\n' {
                        newlines += 1;
                    }
                    if bytes[i] == b'"' {
                        i += 1;
                        break;
                    }
                    i += 1;
                }
                out.push_str("\"\"");
                for _ in 0..newlines {
                    out.push('\n');
                }
                continue;
            }
            let ch = src[i..].chars().next().expect("valid utf-8");
            out.push(ch);
            i += ch.len_utf8();
        }
        out
    }

    fn find_banned_shadow_calls(path_label: &str, src: &str) -> Vec<String> {
        let stripped = strip_comments_and_string_literals_preserving_lines(src);
        let mut hits = Vec::new();
        for (idx, line) in stripped.lines().enumerate() {
            if line.contains(concat!(".shadow_", "lg(")) || line.contains(concat!(".shadow_", "sm("))
            {
                hits.push(format!("{path_label}:{}", idx + 1));
            }
        }
        hits
    }

    #[test]
    fn test_zero_banned_shadows_strips_strings_and_comments_and_catches_real_calls() {
        let safe_prose = concat!(
            "// .shadow_", "lg(cx)\n",
            "/* block .shadow_", "sm(cx)\n",
            "   still inside comment .shadow_", "lg() */\n",
            "const RELEASE_NOTE: &str = \"blocked .shadow_", "lg( and .shadow_", "sm( in UI\";\n",
            "const RAW_NOTE: &str = r#\"multiline\n.shadow_", "lg(foo)\"#;\n",
            "let quote_char = '\"';\n",
            "let ok = div().bg(theme::glass_card());\n",
        );
        assert!(
            find_banned_shadow_calls("releases.rs", safe_prose).is_empty(),
            "comments and string literals must not trigger shadow guard"
        );

        let real_calls = concat!(
            "const NOTE: &str = \"line 1\nline 2 .shadow_", "lg(safe)\";\n",
            "fn bad(d: Div) {\n",
            "    let a = d.shadow_", "lg();\n",
            "    let b = d.shadow_", "sm();\n",
            "}\n",
        );
        assert_eq!(
            find_banned_shadow_calls("bad.rs", real_calls),
            vec!["bad.rs:4".to_string(), "bad.rs:5".to_string()]
        );
    }

    #[test]
    fn test_semantic_chrome_tokens_and_zero_banned_shadows() {
        let _guard = lock_obsidian_theme();
        assert_eq!(backdrop_scrim(), rgba(0x00000099));
        assert_eq!(border_focus(), Hsla::from(text().opacity(0.22)));
        assert_eq!(danger_soft(), error().opacity(0.20));
        assert_eq!(surface_hover(), text().opacity(0.06));
        assert_eq!(surface_active(), text().opacity(0.12));
        assert_eq!(
            quark_constellation_colors(),
            [info(), accent_secondary(), success(), warning()]
        );

        // Enforce zero Lavapipe-banned drop-shadow calls across hadron-chamber/src.
        fn walk_rs(dir: &std::path::Path, hits: &mut Vec<String>) {
            let Ok(entries) = std::fs::read_dir(dir) else { return };
            for entry in entries.flatten() {
                let p = entry.path();
                if p.is_dir() {
                    walk_rs(&p, hits);
                } else if p.extension().and_then(|e| e.to_str()) == Some("rs") {
                    if let Ok(content) = std::fs::read_to_string(&p) {
                        hits.extend(find_banned_shadow_calls(&p.display().to_string(), &content));
                    }
                }
            }
        }
        let src_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut hits = Vec::new();
        walk_rs(&src_dir, &mut hits);
        assert!(hits.is_empty(), "banned Lavapipe shadow calls remain: {hits:?}");
    }

    #[test]
    fn test_neutral_surface_tokens_have_no_color_tint() {
        let _guard = lock_obsidian_theme();
        for surface in [
            modal_surface(),
            bg_surface(),
            popover(),
            input_bg(),
            bg_surface_raised(),
            border(),
            field_base(),
            bg_base(),
        ] {
            let r = (surface.r * 255.0).round() as u8;
            let g = (surface.g * 255.0).round() as u8;
            let b = (surface.b * 255.0).round() as u8;
            assert_eq!(r, g, "Red and Green must match on neutral surfaces");
            assert_eq!(g, b, "Green and Blue must match on neutral surfaces");
        }
    }

    #[test]
    fn test_glass_highlight_token() {
        let _guard = lock_obsidian_theme();
        let highlight = glass_highlight();
        let expected: Hsla = rgba(0x60606038).into();
        assert_eq!(highlight, expected);
    }

    #[test]
    fn test_halo_color_tokens() {
        let _guard = lock_obsidian_theme();
        assert_eq!(halo_active(), Hsla::from(rgb(0xc778dd)));
        assert_eq!(halo_reasoning(), Hsla::from(rgb(0xa87ffb)));
        assert_eq!(halo_idle(), Hsla::from(rgb(0x62c073)));
        assert_eq!(halo_error(), Hsla::from(rgb(0xe06c75)));
    }

    #[test]
    fn test_halo_dot_mapping() {
        let _guard = lock_obsidian_theme();
        assert_eq!(halo_dot(QuarkState::Excited), halo_active());
        assert_eq!(halo_dot(QuarkState::Thinking), halo_reasoning());
        assert_eq!(halo_dot(QuarkState::Ground), halo_idle());
        assert_eq!(halo_dot(QuarkState::Waiting), halo_idle());
        assert_eq!(halo_dot(QuarkState::Blocked), halo_error());
        assert_eq!(halo_dot(QuarkState::Error), halo_error());
    }

    #[test]
    fn test_glass_elevation_hierarchy() {
        let _guard = lock_obsidian_theme();
        let base = canvas_base();
        let surface = glass_surface();
        let card = glass_card();

        assert_ne!(base, surface, "Canvas base and glass surface must be distinct");
        assert_ne!(surface, card, "Glass surface and glass card must be distinct");
        assert_ne!(base, card, "Canvas base and glass card must be distinct");
    }

    #[test]
    fn test_halo_colors_mutually_distinct() {
        let _guard = lock_obsidian_theme();
        let active = halo_active();
        let reasoning = halo_reasoning();
        let idle = halo_idle();
        let error = halo_error();

        assert_ne!(active, reasoning);
        assert_ne!(active, idle);
        assert_ne!(active, error);
        assert_ne!(reasoning, idle);
        assert_ne!(reasoning, error);
        assert_ne!(idle, error);
    }

    #[test]
    fn test_translucency_invariants() {
        let _guard = lock_obsidian_theme();
        assert_eq!(canvas_base().a, 1.0, "Canvas base must be opaque");
        assert!(
            glass_surface().a > 0.8 && glass_surface().a <= 1.0,
            "Glass surface must be ~85-95% opacity"
        );
        assert!(
            glass_card().a > 0.8 && glass_card().a <= 1.0,
            "Glass card must be ~85-95% opacity"
        );
        assert!(
            glass_highlight().a < 0.25,
            "Glass highlight rim must be low-alpha white (<25%)"
        );
        assert!(
            hairline_border().a < 0.20,
            "Hairline border must be subtle (<20%)"
        );
        // The dropdown/menu surface. The fork's `Select` fills its popup from a
        // theme token, so anything less than fully opaque here lets the panel
        // underneath read through the open model list.
        assert_eq!(popover().a, 1.0, "Popover surface must be opaque");
        assert_eq!(modal_surface().a, 1.0, "Modal surface must be opaque");
    }

    #[test]
    fn test_theme_presets_have_distinct_palettes() {
        let obsidian = palette_for_preset(crate::config::ThemePreset::Obsidian);
        let oled = palette_for_preset(crate::config::ThemePreset::Oled);
        let midnight = palette_for_preset(crate::config::ThemePreset::Midnight);
        let tokyo = palette_for_preset(crate::config::ThemePreset::Tokyo);
        let nord = palette_for_preset(crate::config::ThemePreset::Nord);
        let catppuccin = palette_for_preset(crate::config::ThemePreset::Catppuccin);
        let gruvbox = palette_for_preset(crate::config::ThemePreset::Gruvbox);
        let daylight = palette_for_preset(crate::config::ThemePreset::Daylight);

        assert_ne!(obsidian.canvas_base, oled.canvas_base);
        assert_ne!(obsidian.bg_base, midnight.bg_base);
        assert_ne!(midnight.bg_surface, tokyo.bg_surface);
        assert_ne!(nord.canvas_base, catppuccin.canvas_base);
        assert_ne!(catppuccin.bg_base, gruvbox.bg_base);
        assert_ne!(obsidian.bg_surface, daylight.bg_surface);
        assert_ne!(daylight.canvas_base, daylight.bg_surface);
        assert_eq!(oled.canvas_base, rgb(0x000000));
        assert_eq!(nord.success, rgb(0xa3be8c));
        assert_eq!(catppuccin.success, rgb(0xa6e3a1));
        assert_eq!(gruvbox.success, rgb(0xb8bb26));
        assert_eq!(daylight.bg_surface, rgb(0xffffff));
    }

    #[test]
    fn test_semantic_status_and_chrome_tokens() {
        let _guard = lock_obsidian_theme();

        // Obsidian preset
        assert_eq!(success(), rgb(0x62c073));
        assert_eq!(warning(), rgb(0xe5c07b));
        assert_eq!(error(), rgb(0xe06c75));
        assert_eq!(info(), rgb(0xc778dd));
        assert_eq!(git_added(), success());
        assert_eq!(git_modified(), warning());
        assert_eq!(git_deleted(), error());
        assert_eq!(window_border(), border());

        // Tokyo preset
        set_active_preset(crate::config::ThemePreset::Tokyo);
        assert_eq!(success(), rgb(0x73daca));
        assert_eq!(warning(), rgb(0xe0af68));
        assert_eq!(error(), rgb(0xf7768e));
        assert_eq!(info(), rgb(0x7aa2f7));

        // Nord preset
        set_active_preset(crate::config::ThemePreset::Nord);
        assert_eq!(success(), rgb(0xa3be8c));
        assert_eq!(error(), rgb(0xbf616a));

        // Catppuccin preset
        set_active_preset(crate::config::ThemePreset::Catppuccin);
        assert_eq!(success(), rgb(0xa6e3a1));
        assert_eq!(error(), rgb(0xf38ba8));

        // Gruvbox preset
        set_active_preset(crate::config::ThemePreset::Gruvbox);
        assert_eq!(success(), rgb(0xb8bb26));
        assert_eq!(error(), rgb(0xfb4934));

        // Custom theme override
        let mut custom = crate::config::ThemeDefinition::preset_obsidian();
        custom.status.success = "#10b981".to_string();
        custom.status.error = "#e11d48".to_string();
        set_active_custom_theme(Some(custom));
        assert_eq!(success(), rgb(0x10b981));
        assert_eq!(error(), rgb(0xe11d48));

        // Restore default obsidian
        set_active_preset(crate::config::ThemePreset::Obsidian);
        set_active_custom_theme(None);
    }

    #[test]
    fn test_dynamic_preset_and_accent_switching() {
        let _guard = lock_obsidian_theme();
        assert_eq!(active_preset(), crate::config::ThemePreset::Obsidian);
        assert_eq!(accent(), rgb(0xa87ffb));

        set_active_preset(crate::config::ThemePreset::Oled);
        assert_eq!(active_preset(), crate::config::ThemePreset::Oled);
        assert_eq!(canvas_base(), rgb(0x000000).into());
        assert_eq!(bg_base(), rgb(0x050505));

        set_active_preset(crate::config::ThemePreset::Nord);
        assert_eq!(active_preset(), crate::config::ThemePreset::Nord);
        assert_eq!(bg_base(), rgb(0x2e3440));

        set_active_accent(crate::config::AccentChoice::Emerald);
        assert_eq!(accent(), rgb(0x62c073));

        // Restore default obsidian for subsequent tests
        set_active_preset(crate::config::ThemePreset::Obsidian);
        set_active_accent(crate::config::AccentChoice::Amethyst);
        set_active_custom_theme(None);
    }

    #[test]
    fn test_github_semantic_syntax_tokens() {
        let _guard = lock_obsidian_theme();
        assert_eq!(syntax_function(), rgb(0xb392f0));
        assert_eq!(syntax_keyword(), rgb(0xf97583));
        assert_eq!(syntax_type(), rgb(0x79b8ff));
        assert_eq!(syntax_string(), rgb(0x9ecbff));
        assert_eq!(syntax_literal(), rgb(0x85e89d));
        assert_eq!(syntax_comment(), rgb(0x7e888c));
        assert_eq!(syntax_variable(), rgb(0xe1e4e8));
        assert_eq!(syntax_variable_special(), rgb(0xffab70));
    }

    #[test]
    fn test_file_icon_color_for_path() {
        let _guard = lock_obsidian_theme();
        assert_eq!(file_icon_color_for_path("src/main.rs"), rgb(0xb392f0));
        assert_eq!(file_icon_color_for_path("frontend/app.ts"), rgb(0x79b8ff));
        assert_eq!(file_icon_color_for_path("README.md"), rgb(0x85e89d));
        assert_eq!(file_icon_color_for_path("Cargo.toml"), rgb(0xffab70));
        assert_eq!(file_icon_color_for_path("package.json"), rgb(0xffab70));
        assert_eq!(file_icon_color_for_path("assets/logo.png"), rgb(0x48a0c7));
        assert_eq!(file_icon_color_for_path("styles/main.css"), rgb(0xf97583));
        assert_eq!(file_icon_color_for_path("random.unknown"), rgb(0xbbbebf));
    }

    #[test]
    fn test_custom_theme_switching_and_token_override() {
        let _guard = lock_obsidian_theme();
        let mut custom = crate::config::ThemeDefinition::preset_obsidian();
        custom.id = "custom-neon".to_string();
        custom.name = "Neon Cyber".to_string();
        custom.surfaces.canvas_base = "#120024".to_string();
        custom.surfaces.bg_surface = "#1e003a".to_string();
        custom.accents.primary = "#00ffcc".to_string();
        custom.syntax.keyword = "#ff007f".to_string();
        custom.syntax.function = "#00e5ff".to_string();

        set_active_custom_theme(Some(custom));

        assert_eq!(canvas_base(), rgb(0x120024).into());
        assert_eq!(bg_surface(), rgb(0x1e003a));
        assert_eq!(accent(), rgb(0x00ffcc));
        assert_eq!(syntax_keyword(), rgb(0xff007f));
        assert_eq!(syntax_function(), rgb(0x00e5ff));

        // Reverting to preset clears custom theme override
        set_active_preset(crate::config::ThemePreset::Obsidian);
        assert_eq!(active_custom_theme(), None);
        assert_eq!(canvas_base(), rgb(0x0f0f0f).into());
        assert_eq!(syntax_keyword(), rgb(0xf97583));
    }

    #[test]
    fn test_next_available_theme_name() {
        let mut t1 = crate::config::ThemeDefinition::preset_obsidian();
        t1.name = "Custom Obsidian Neutral".to_string();
        let mut t2 = crate::config::ThemeDefinition::preset_obsidian();
        t2.name = "Custom Obsidian Neutral 2".to_string();

        let existing = vec![t1, t2];

        // Unique name when none exists
        assert_eq!(
            next_available_theme_name("Custom Catppuccin Mocha", &existing),
            "Custom Catppuccin Mocha"
        );

        // Appends 3 when base and 2 exist
        assert_eq!(
            next_available_theme_name("Custom Obsidian Neutral", &existing),
            "Custom Obsidian Neutral 3"
        );

        // Starts from 3 when starting from 2
        assert_eq!(
            next_available_theme_name("Custom Obsidian Neutral 2", &existing),
            "Custom Obsidian Neutral 3"
        );

        // Strips (Copy) and finds next available variant number
        assert_eq!(
            next_available_theme_name("Custom Obsidian Neutral (Copy)", &existing),
            "Custom Obsidian Neutral 3"
        );
    }

    #[test]
    fn test_disambiguate_theme_names() {
        let mut t1 = crate::config::ThemeDefinition::preset_obsidian();
        t1.name = "Custom Obsidian Neutral".to_string();
        let mut t2 = crate::config::ThemeDefinition::preset_obsidian();
        t2.name = "Custom Obsidian Neutral".to_string();
        let mut t3 = crate::config::ThemeDefinition::preset_obsidian();
        t3.name = "Custom Obsidian Neutral".to_string();

        let mut themes = vec![t1, t2, t3];
        let modified = disambiguate_theme_names(&mut themes);
        assert!(modified);
        assert_eq!(themes[0].name, "Custom Obsidian Neutral");
        assert_eq!(themes[1].name, "Custom Obsidian Neutral 2");
        assert_eq!(themes[2].name, "Custom Obsidian Neutral 3");

        // Second pass does nothing since names are now unique
        let second_pass = disambiguate_theme_names(&mut themes);
        assert!(!second_pass);
    }

    #[test]
    fn test_terminal_cell_color_resolution_and_transparent_default_bg() {
        let _guard = lock_obsidian_theme();

        // Default bg cell resolves to None (transparent) so the container surface shows through
        assert_eq!(resolve_term_cell_bg(crate::pty::DEFAULT_BG), None);
        // Default fg/bg map to active theme tokens (e.g. for inverted/selected/block-cursor cells)
        assert_eq!(resolve_term_color(crate::pty::DEFAULT_FG), term_fg());
        assert_eq!(resolve_term_color(crate::pty::DEFAULT_BG), term_bg());
        assert_eq!(resolve_term_cell_bg(crate::pty::DEFAULT_FG), Some(term_fg()));

        // Explicit ANSI / truecolor cells preserve their exact RGB
        assert_eq!(resolve_term_cell_bg((0xcc, 0x00, 0x00)), Some(rgb(0xcc0000)));
        assert_eq!(resolve_term_color((0x4e, 0x9a, 0x06)), rgb(0x4e9a06));

        // Switching preset updates resolved default colors dynamically
        set_active_preset(crate::config::ThemePreset::Nord);
        assert_eq!(resolve_term_color(crate::pty::DEFAULT_BG), rgb(0x2e3440));
        assert_eq!(resolve_term_cell_bg(crate::pty::DEFAULT_BG), None);

        set_active_preset(crate::config::ThemePreset::Obsidian);
    }

    #[test]
    fn test_custom_theme_schema_v0_migration_v1_roundtrip_and_forward_guard() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();

        // 1. Legacy v0 unversioned theme JSON (no schema_version field, partial sub-palettes)
        let legacy_v0_json = r##"{
            "id": "custom-100",
            "name": "Legacy Neon",
            "is_dark": true,
            "surfaces": {
                "canvas_base": "#010203"
            },
            "accents": {
                "primary": "#ff00aa"
            }
        }"##;
        let v0_path = dir.join("custom-100.json");
        std::fs::write(&v0_path, legacy_v0_json).unwrap();

        // 2. Future incompatible schema_version (v99) — must be rejected and untouched on disk
        let future_v99_json = r##"{
            "schema_version": 99,
            "id": "custom-future",
            "name": "Future Theme"
        }"##;
        let future_path = dir.join("custom-future.json");
        std::fs::write(&future_path, future_v99_json).unwrap();

        assert!(
            crate::config::ThemeDefinition::from_versioned_json(future_v99_json).is_err(),
            "forward schema_version > THEME_SCHEMA_VERSION must be rejected"
        );

        // Load directory: v0 migrates to v1 in-memory and on disk; v99 is skipped and preserved
        let loaded = load_custom_themes_from_dir(dir);
        assert_eq!(loaded.len(), 1);
        let migrated_theme = &loaded[0];
        assert_eq!(migrated_theme.schema_version, THEME_SCHEMA_VERSION);
        assert_eq!(migrated_theme.id, "custom-100");
        assert_eq!(migrated_theme.name, "Legacy Neon");
        assert_eq!(migrated_theme.surfaces.canvas_base, "#010203");
        assert_eq!(migrated_theme.surfaces.bg_base, "#141414");
        assert_eq!(migrated_theme.surfaces.bg_surface, "#191919");
        assert_eq!(migrated_theme.surfaces.input_bg, "#1c1c1c");
        assert_eq!(migrated_theme.surfaces.bg_elevated, "#202020");
        assert_eq!(migrated_theme.surfaces.bg_surface_raised, "#282828");
        assert_eq!(migrated_theme.surfaces.border, "#2c2c2c");
        assert_eq!(migrated_theme.text.secondary, "#b4b4b4");
        assert_eq!(migrated_theme.text.muted, "#7a7a7a");
        assert_eq!(migrated_theme.accents.primary, "#ff00aa");
        assert_eq!(migrated_theme.syntax.keyword, "#f97583");

        // Verify v0 file on disk was upgraded to v1 with explicit schema_version: 1
        let rewritten = std::fs::read_to_string(&v0_path).unwrap();
        let (reloaded, migrated_again) =
            crate::config::ThemeDefinition::from_versioned_json(&rewritten).unwrap();
        assert!(!migrated_again, "upgraded v1 file must not re-migrate");
        assert_eq!(reloaded.schema_version, THEME_SCHEMA_VERSION);
        assert_eq!(&reloaded, migrated_theme);

        // Verify future v99 file on disk was NOT overwritten
        assert_eq!(std::fs::read_to_string(&future_path).unwrap(), future_v99_json);
    }

    #[test]
    fn test_custom_themes_dirs_for_field_resolves_wsl_unc_path() {
        let unc_field = std::path::Path::new(r"\\wsl.localhost\Ubuntu\home\user\project\.hadron\field.jsonl");
        let dirs = custom_themes_dirs_for_field(Some(unc_field));
        assert!(
            dirs.iter().any(|d| d.to_string_lossy().contains("themes")),
            "expected themes dir in custom_themes_dirs, got: {dirs:?}"
        );
    }

    #[test]
    fn test_save_custom_theme_to_dir_writes_atomically_and_stamps_version() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("themes");
        let mut theme = crate::config::ThemeDefinition::preset_obsidian();
        theme.id = "custom-atomic-1".to_string();
        theme.name = "Atomic Test".to_string();
        theme.schema_version = 0;

        save_custom_theme_to_dir(&dir, &theme).unwrap();

        let saved_path = dir.join("custom-atomic-1.json");
        let raw = std::fs::read_to_string(&saved_path).unwrap();
        let (parsed, migrated) = crate::config::ThemeDefinition::from_versioned_json(&raw).unwrap();
        assert!(!migrated, "saved theme must carry THEME_SCHEMA_VERSION");
        assert_eq!(parsed.schema_version, THEME_SCHEMA_VERSION);
        assert_eq!(parsed.name, "Atomic Test");

        let leftovers: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(Result::ok)
            .filter(|e| e.file_name().to_string_lossy().ends_with(".tmp"))
            .collect();
        assert!(leftovers.is_empty(), "atomic write must leave no temp files");
    }

    #[test]
    fn test_obsidian_theme_guard_restores_defaults_on_drop_and_recovers_from_poison() {
        {
            let _guard = lock_obsidian_theme();
            set_active_preset(crate::config::ThemePreset::Tokyo);
            set_active_accent(crate::config::AccentChoice::Emerald);
            assert_eq!(active_preset(), crate::config::ThemePreset::Tokyo);
        }
        assert_eq!(active_preset(), crate::config::ThemePreset::Obsidian);
        assert_eq!(accent(), rgb(0xa87ffb));
        assert_eq!(active_custom_theme(), None);

        let panicked = std::panic::catch_unwind(|| {
            let _guard = lock_obsidian_theme();
            set_active_preset(crate::config::ThemePreset::Nord);
            panic!("simulated test failure while holding theme guard");
        });
        assert!(panicked.is_err());

        // Guard drop restored defaults and next lock recovers from mutex poison cleanly.
        let _guard = lock_obsidian_theme();
        assert_eq!(active_preset(), crate::config::ThemePreset::Obsidian);
        assert_eq!(accent(), rgb(0xa87ffb));
        assert_eq!(active_custom_theme(), None);
    }

    #[test]
    fn test_theme_state_is_isolated_across_parallel_test_threads() {
        let barrier = std::sync::Arc::new(std::sync::Barrier::new(2));
        let b1 = barrier.clone();
        let t1 = std::thread::spawn(move || {
            set_active_preset(crate::config::ThemePreset::Tokyo);
            b1.wait();
            assert_eq!(active_preset(), crate::config::ThemePreset::Tokyo);
            assert_eq!(success(), rgb(0x73daca));
        });
        let b2 = barrier;
        let t2 = std::thread::spawn(move || {
            set_active_preset(crate::config::ThemePreset::Nord);
            b2.wait();
            assert_eq!(active_preset(), crate::config::ThemePreset::Nord);
            assert_eq!(success(), rgb(0xa3be8c));
        });
        t1.join().unwrap();
        t2.join().unwrap();
    }

    #[test]
    fn test_light_custom_theme_polarity_tokens_for_hairline_and_human_actor() {
        let _guard = lock_obsidian_theme();

        // Dark Obsidian defaults remain unchanged.
        assert!(is_dark());
        assert_eq!(hairline_border(), rgba(0xffffff12).into());
        assert_eq!(actor_hue("human"), rgb(0xededed));

        // Light custom theme switches polarity, hairline border, and human actor hue.
        let mut light_def = crate::config::ThemeDefinition::preset_obsidian();
        light_def.id = "custom-light-polarity".to_string();
        light_def.name = "Paper Light".to_string();
        light_def.is_dark = false;
        light_def.surfaces.canvas_base = "#f8f9fa".to_string();
        light_def.surfaces.bg_base = "#ffffff".to_string();
        light_def.text.primary = "#1f2328".to_string();

        set_active_custom_theme(Some(light_def));
        assert!(!is_dark());
        let border = hairline_border();
        assert_eq!(border, rgba(0x0000001a).into());
        assert!(border.a > 0.05 && border.a < 0.20);
        assert_eq!(actor_hue("human"), rgb(0x1f2328));
    }

    #[test]
    fn test_daylight_preset_tokens_polarity_and_contrast() {
        let _guard = lock_obsidian_theme();

        set_active_preset(crate::config::ThemePreset::Daylight);
        assert_eq!(active_preset(), crate::config::ThemePreset::Daylight);
        assert!(!is_dark(), "Daylight preset must resolve is_dark() == false");

        // Light surface ladder & visible borders.
        assert_eq!(canvas_base(), rgb(0xeef0f4).into());
        assert_eq!(bg_base(), rgb(0xf6f7f9));
        assert_eq!(bg_surface(), rgb(0xffffff));
        assert_eq!(border(), rgb(0xd0d7de));
        assert_eq!(hairline_border(), rgba(0x0000001a).into());
        assert_ne!(glass_card(), glass_surface());

        // High-contrast ink, actor, terminal, and link tokens.
        assert_eq!(text(), rgb(0x1f2328));
        assert_eq!(text_secondary(), rgb(0x4b5563));
        assert_eq!(text_muted(), rgb(0x656d76));
        assert_ne!(text(), bg_surface());
        assert_ne!(text_secondary(), text_muted());
        assert_eq!(actor_hue("human"), rgb(0x1f2328));
        assert_eq!(term_fg(), rgb(0x1f2328));
        assert_eq!(term_bg(), rgb(0xf8fafc));
        assert_ne!(term_fg(), term_bg());
        assert_eq!(link(), rgb(0x0969da));
        assert_eq!(file_link(), rgb(0x9a6700));

        // Light syntax tokens resolve from Daylight instead of dark defaults.
        assert_eq!(syntax_keyword(), rgb(0xcf222e));
        assert_eq!(syntax_string(), rgb(0x0a3069));
        assert_eq!(syntax_variable(), rgb(0x24292f));
        assert_ne!(file_icon_color_for_path("src/main.rs"), rgb(0xb392f0));

        // A custom dark theme overrides Daylight's polarity back to dark.
        let custom_dark = crate::config::ThemeDefinition::preset_obsidian();
        set_active_custom_theme(Some(custom_dark));
        assert!(is_dark());
        assert_eq!(hairline_border(), rgba(0xffffff12).into());
    }

    fn relative_luminance(c: Rgba) -> f32 {
        fn lin(ch: f32) -> f32 {
            if ch <= 0.04045 {
                ch / 12.92
            } else {
                ((ch + 0.055) / 1.055).powf(2.4)
            }
        }
        0.2126 * lin(c.r) + 0.7152 * lin(c.g) + 0.0722 * lin(c.b)
    }

    fn contrast_ratio(fg: Rgba, bg: Rgba) -> f32 {
        let l1 = relative_luminance(fg);
        let l2 = relative_luminance(bg);
        let (hi, lo) = if l1 >= l2 { (l1, l2) } else { (l2, l1) };
        (hi + 0.05) / (lo + 0.05)
    }

    #[test]
    fn test_semantic_palettes_preserve_dark_parity_and_meet_light_contrast() {
        let _guard = lock_obsidian_theme();

        // Dark mode stays 100% pixel-identical.
        assert!(is_dark());
        assert_eq!(quark_state(QuarkState::Ground), rgb(0x8e8e8e));
        assert_eq!(quark_state(QuarkState::Excited), rgb(0xc778dd));
        assert_eq!(quark_state(QuarkState::Thinking), rgb(0xa87ffb));
        assert_eq!(quark_state(QuarkState::Waiting), rgb(0xe5c07b));
        assert_eq!(quark_state(QuarkState::Blocked), rgb(0xe06c75));
        assert_eq!(presence(QuarkState::Ground), rgb(0x62c073));
        assert_eq!(presence(QuarkState::Excited), rgb(0xa87ffb));
        assert_eq!(presence(QuarkState::Waiting), rgb(0xe5c07b));
        assert_eq!(presence(QuarkState::Error), rgb(0xe06c75));
        assert_eq!(actor_hue("gluon"), rgb(0xc778dd));
        let dark_diagram = diagram_palette();
        assert_eq!(dark_diagram[5], rgb(0x2dd4bf));
        assert_eq!(dark_diagram[7], rgb(0xf472b6));

        // Daylight light mode switches to WCAG-readable deep hues.
        set_active_preset(crate::config::ThemePreset::Daylight);
        assert!(!is_dark());
        let paper = bg_base();
        let surface = bg_surface();

        for state in [
            QuarkState::Ground,
            QuarkState::Excited,
            QuarkState::Thinking,
            QuarkState::Waiting,
            QuarkState::Blocked,
            QuarkState::Error,
        ] {
            let qs = quark_state(state);
            assert!(
                contrast_ratio(qs, paper) >= 4.5 && contrast_ratio(qs, surface) >= 4.5,
                "quark_state({state:?}) failed >=4.5:1 light contrast"
            );
            let pr = presence(state);
            assert!(
                contrast_ratio(pr, paper) >= 4.5 && contrast_ratio(pr, surface) >= 4.5,
                "presence({state:?}) failed >=4.5:1 light contrast"
            );
        }

        let gluon = actor_hue("gluon");
        assert_ne!(gluon, rgb(0xc778dd));
        assert!(contrast_ratio(gluon, paper) >= 4.5);
        for &hex in &AUTO_PALETTE_LIGHT {
            let c = rgb(hex);
            assert!(
                contrast_ratio(c, paper) >= 4.5 && contrast_ratio(c, surface) >= 4.5,
                "AUTO_PALETTE_LIGHT {hex:#08x} failed >=4.5:1 light contrast"
            );
        }
        // Exercise quark name hashing path under light mode.
        let agy_light = actor_hue("acp-agy");
        assert!(AUTO_PALETTE_LIGHT.iter().any(|&h| rgb(h) == agy_light));

        let light_diagram = diagram_palette();
        assert_eq!(light_diagram[5], rgb(0x0f766e));
        assert_eq!(light_diagram[7], rgb(0xbe185d));
        assert!(contrast_ratio(light_diagram[5], paper) >= 4.5);
        assert!(contrast_ratio(light_diagram[7], paper) >= 4.5);
    }

    #[test]
    fn chat_token_colors_are_distinct_and_readable_across_dark_and_light_themes() {
        let _guard = lock_obsidian_theme();

        // Obsidian (dark) preset: 5 distinct chat token foreground colors.
        assert_eq!(mention(), rgb(0xf472b6));
        assert_eq!(command(), rgb(0x2dd4bf));
        assert_eq!(file_link(), rgb(0xe5c07b));
        assert_eq!(link(), rgb(0x38bdf8));
        let dark_tokens = [mention(), command(), file_link(), link(), accent()];
        let dark_bg = bg_surface();
        for (i, a) in dark_tokens.iter().enumerate() {
            assert!(
                contrast_ratio(*a, dark_bg) >= 4.5,
                "dark chat token index {i} failed >=4.5:1 contrast on bg_surface"
            );
            for (j, b) in dark_tokens.iter().enumerate() {
                if i != j {
                    assert_ne!(a, b, "dark chat tokens {i} and {j} must be distinct");
                }
            }
        }

        // Daylight Paper (light) preset: 5 distinct high-contrast chat token colors.
        set_active_preset(crate::config::ThemePreset::Daylight);
        assert_eq!(mention(), rgb(0xbe185d));
        assert_eq!(command(), rgb(0x0f766e));
        assert_eq!(file_link(), rgb(0x9a6700));
        assert_eq!(link(), rgb(0x0969da));
        let light_bg = bg_surface();
        for (i, c) in [mention(), command(), file_link(), link()].iter().enumerate() {
            assert!(
                contrast_ratio(*c, light_bg) >= 4.5,
                "light chat token index {i} failed >=4.5:1 contrast on bg_surface (got {:.2})",
                contrast_ratio(*c, light_bg)
            );
        }
        // With Daylight Paper custom theme active, accent() also switches to deep violet (#7c3aed).
        set_active_custom_theme(Some(crate::config::ThemeDefinition::preset_daylight()));
        let light_tokens = [mention(), command(), file_link(), link(), accent()];
        for (i, a) in light_tokens.iter().enumerate() {
            assert!(
                contrast_ratio(*a, light_bg) >= 4.5,
                "light chat token index {i} failed >=4.5:1 contrast on bg_surface (got {:.2})",
                contrast_ratio(*a, light_bg)
            );
            for (j, b) in light_tokens.iter().enumerate() {
                if i != j {
                    assert_ne!(a, b, "light chat tokens {i} and {j} must be distinct");
                }
            }
        }
    }

    #[test]
    fn caret_is_white_on_dark_presets_and_high_contrast_on_light_themes() {
        let _guard = lock_obsidian_theme();

        for preset in [
            crate::config::ThemePreset::Obsidian,
            crate::config::ThemePreset::Oled,
            crate::config::ThemePreset::Midnight,
            crate::config::ThemePreset::Tokyo,
            crate::config::ThemePreset::Nord,
            crate::config::ThemePreset::Catppuccin,
            crate::config::ThemePreset::Gruvbox,
        ] {
            set_active_preset(preset);
            assert_eq!(
                caret(),
                rgb(0xffffff),
                "{preset:?} dark preset caret must be pure white (#ffffff)"
            );
            assert!(
                contrast_ratio(caret(), input_bg()) >= 7.0,
                "{preset:?} caret contrast against input_bg must be >=7.0:1 (got {:.2})",
                contrast_ratio(caret(), input_bg())
            );
        }

        // Daylight Paper preset: must NOT be white on white; falls back to high-contrast text().
        set_active_preset(crate::config::ThemePreset::Daylight);
        assert_eq!(caret(), text());
        assert_ne!(caret(), rgb(0xffffff));
        assert!(
            contrast_ratio(caret(), input_bg()) >= 7.0,
            "Daylight caret contrast against input_bg must be >=7.0:1 (got {:.2})",
            contrast_ratio(caret(), input_bg())
        );

        // Custom light theme also resolves caret to primary dark text ink.
        set_active_custom_theme(Some(crate::config::ThemeDefinition::preset_daylight()));
        assert_eq!(caret(), text());
        assert!(contrast_ratio(caret(), input_bg()) >= 7.0);
    }

    #[test]
    fn contrast_foreground_for_bg_switches_at_luminance_threshold() {
        let dark_ink: Hsla = rgb(0x0f0f0f).into();
        let light_ink: Hsla = rgb(0xffffff).into();

        // Dark fills (Obsidian canvas, deep violet, dark red) pick white ink.
        assert_eq!(contrast_foreground_for_bg(rgb(0x0f0f0f)), light_ink);
        assert_eq!(contrast_foreground_for_bg(rgb(0x1f2328)), light_ink);
        assert_eq!(contrast_foreground_for_bg(rgb(0x7c3aed)), light_ink);
        assert_eq!(contrast_foreground_for_bg(rgb(0xcf222e)), light_ink);

        // Light/bright fills (pure white, amber, bright green, Daylight paper) pick dark ink.
        assert_eq!(contrast_foreground_for_bg(rgb(0xffffff)), dark_ink);
        assert_eq!(contrast_foreground_for_bg(rgb(0xf8fafc)), dark_ink);
        assert_eq!(contrast_foreground_for_bg(rgb(0xe5c07b)), dark_ink);
        assert_eq!(contrast_foreground_for_bg(rgb(0x62c073)), dark_ink);

        // Boundary check around 0.42 relative channel sum.
        let just_below = Rgba { r: 0.41, g: 0.41, b: 0.41, a: 1.0 };
        let at_threshold = Rgba { r: 0.42, g: 0.42, b: 0.42, a: 1.0 };
        assert_eq!(contrast_foreground_for_bg(just_below), light_ink);
        assert_eq!(contrast_foreground_for_bg(at_threshold), dark_ink);
    }
}


