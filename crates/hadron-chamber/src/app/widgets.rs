//! Stateless UI helpers for the chamber: leaf element builders that take explicit
//! parameters and return GPUI elements (backdrop washes, titlebar/window-control
//! buttons, roster rows, settings fields, permission-mode + effort tags, log rows,
//! stat tiles, progress meters, and the markdown text style). None hold or borrow
//! `Chamber` — they render from their arguments alone, so they live apart from the
//! `impl Chamber` render code.

use super::*;

/// Human-readable token count: `50.6k`, `1.2m`, `2m`. One decimal, with a trailing
/// `.0` trimmed so a round value reads `2m`, not `2.0m`. This is the single formatter
/// for every token figure in the UI (roster + stats) — do not re-inline the k/m logic.
pub(super) fn format_num(n: u64) -> String {
    if n >= 1_000_000_000 {
        trim_unit(n as f64 / 1_000_000_000.0, 'b')
    } else if n >= 1_000_000 {
        trim_unit(n as f64 / 1_000_000.0, 'm')
    } else if n >= 1_000 {
        trim_unit(n as f64 / 1_000.0, 'k')
    } else {
        n.to_string()
    }
}

fn trim_unit(v: f64, suffix: char) -> String {
    let s = format!("{v:.1}");
    let s = s.strip_suffix(".0").unwrap_or(&s);
    format!("{s}{suffix}")
}

/// Corner radii for the full-height content container, matching the client
/// frame ([`crate::window_frame`]). Rounds at the frame's own radius so the
/// content tucks *inside* the 1px border (a hair rounder never pokes past the
/// arc; the frame's matching sidebar fill hides the sub-pixel sliver). Zero on
/// a tiled edge (maximized/snapped) so those corners stay square.
/// One wash of the ambient quark-state field: a full-bleed linear gradient from `hue` at
/// the origin edge, fading to transparent by ~70%. Several of these, layered at different
/// angles, build the "bubble chamber" backdrop. Static (no animation) and gradient-only
/// (no blur), so it costs only per-repaint — see `theme` for why that is affordable now.
pub(super) fn frame_corner_radii(window: &Window) -> (Pixels, Pixels) {
    let r = crate::window_frame::FRAME_RADIUS;
    match window.window_decorations() {
        Decorations::Client { tiling } => (
            if tiling.top { px(0.0) } else { r },
            if tiling.bottom { px(0.0) } else { r },
        ),
        Decorations::Server => (px(0.0), px(0.0)),
    }
}

/// The titlebar's app/options menu — a 3-line "hamburger" with circular hover.
/// Placeholder for now: opening a menu of options lands later. Stops propagation
/// so a press here can't start a window move.
/// The app menu behind the 3-line icon.
///
/// Every item here does something real. "Open Workspace" opens the chosen folder in a
/// SECOND chamber rather than repointing this one: a daemon binds to one workspace at
/// boot, so an item that swapped the folder under a running swarm would be a lie with a
/// file dialog attached. See `Chamber::open_workspace`.
///
/// "New Session", "Rename" and every row under "Sessions" are wrappers, not new
/// behaviour: they drive the existing `/clear`, `/rename` and `/resume` rows of
/// [`crate::text::COMMANDS`], because that table is the one place a command may be
/// defined.
pub(super) fn menu_button(chamber: &Entity<Chamber>) -> impl IntoElement {
    AppMenuButton {
        chamber: chamber.clone(),
    }
}

/// The small accent dot that marks something unread (currently: a Changelog the human
/// has not opened since updating). One definition so every surface draws the same mark.
pub(super) fn unread_dot() -> gpui::Div {
    div().size(px(6.0)).rounded_full().flex_none().bg(theme::accent())
}

/// A menu label followed by [`unread_dot`] when `unread`.
pub(super) fn label_with_unread_dot(label: &'static str, unread: bool) -> gpui::Div {
    h_flex()
        .gap_2()
        .items_center()
        .child(label)
        .when(unread, |row| row.child(unread_dot()))
}

/// [`menu_button`] as a [`RenderOnce`], so it can read the chamber's unread state while
/// keeping the `menu_button(&Entity<Chamber>)` signature its titlebar caller uses. It
/// renders during layout, after `Chamber::render` has released the entity, so the
/// `read` here cannot double-borrow.
#[derive(IntoElement)]
struct AppMenuButton {
    chamber: Entity<Chamber>,
}

impl RenderOnce for AppMenuButton {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let unread = self.chamber.read(cx).has_unread_changelog();
        let button = app_menu_dropdown(self.chamber);
        // `top/right` pull the dot onto the hamburger's corner rather than the button's.
        div().relative().child(button).when(unread, |wrap| {
            wrap.child(unread_dot().absolute().top(px(4.0)).right(px(4.0)))
        })
    }
}

/// Pure in-memory label for the App Menu's `Rename` item, surfacing the live session's
/// current name (explicit `/rename` or inferred) with zero disk I/O and no trailing ellipsis.
pub(super) fn rename_menu_label(events: &[hadron_lattice::Event]) -> String {
    match hadron_lattice::resolve_session_name(events) {
        Some(name) => {
            let display = hadron_lattice::truncate_title(&name, 32);
            format!("Rename \"{display}\"")
        }
        None => "Rename Session".to_string(),
    }
}

/// Pure in-memory label for the App Menu's update item without trailing ellipsis dots.
pub(super) fn update_menu_label(state: &crate::app::UpdateState) -> String {
    match state {
        crate::app::UpdateState::Available { version, .. } => {
            format!("Update to v{version}")
        }
        crate::app::UpdateState::PendingBuild { version } => {
            format!("Building v{version}")
        }
        crate::app::UpdateState::Installing { version } => {
            format!("Installing v{version}")
        }
        crate::app::UpdateState::Installed { version } => {
            format!("v{version} installed — restarting")
        }
        crate::app::UpdateState::Checking => "Checking for Updates".to_string(),
        _ => "Check for Updates".to_string(),
    }
}

fn app_menu_dropdown(view: Entity<Chamber>) -> impl IntoElement {
    Button::new("app-menu")
        .ghost()
        .icon(Icon::new(IconName::Menu).small())
        .dropdown_menu(move |menu, window, cx| {
            let open_workspace = view.clone();
            let folder = view.clone();
            let new_session = view.clone();
            let rename = view.clone();
            let settings = view.clone();
            let about = view.clone();
            let shortcuts = view.clone();
            let changelog = view.clone();
            let check_update = view.clone();
            let (changelog_unread, rename_label, update_label) = {
                let chamber = view.read(cx);
                let unread = chamber.has_unread_changelog();
                let rename_label = rename_menu_label(&chamber.events);
                let update_label = update_menu_label(&chamber.update_state);
                (unread, rename_label, update_label)
            };
            menu.item(
                PopupMenuItem::new("Open Workspace").on_click(move |_, _, cx| {
                    open_workspace.update(cx, |this, cx| this.toggle_project_switcher(cx));
                }),
            )
            .item(
                PopupMenuItem::new("Reveal Workspace in File Manager").on_click(
                    move |_, _, cx| {
                        folder.update(cx, |this, cx| {
                            this.handle_context_menu_action(
                                ContextMenuAction::OpenInFolder(String::from(".")),
                                cx,
                            );
                        });
                    },
                ),
            )
            .separator()
            .item(
                PopupMenuItem::new("New Session").on_click(move |_, window, cx| {
                    new_session.update(cx, |this, cx| {
                        this.handle_chat_command("clear", "", window, cx);
                    });
                }),
            )
            .item(
                // `/rename` needs a name, and the chamber has no single-line modal to
                // ask for one. Prefilling the chat input is strictly less code than a
                // new modal and leaves the human in the surface they already type in.
                PopupMenuItem::new(rename_label).on_click(move |_, window, cx| {
                    rename.update(cx, |this, cx| {
                        this.prefill_chat_input("/rename ", window, cx);
                    });
                }),
            )
            // The archived sessions, newest first, each row driving `/resume`.
            // `Chamber::sessions` is a cache: listing them here would re-read every
            // archive's whole `field.jsonl` on the frame that paints the menu.
            .submenu("Sessions", window, cx, {
                let view = view.clone();
                move |menu, _, cx| {
                    let menu = menu.scrollable(true);
                    let chamber = view.read(cx);
                    // `/resume` swaps the live field out from under a running daemon, so
                    // it refuses mid-turn — and it refuses to `eprintln!`, which nobody
                    // sees. Say so here instead of offering rows that do nothing.
                    if crate::model::any_quark_mid_turn(&chamber.view.roster) {
                        return menu.item(
                            PopupMenuItem::new("A quark is mid-turn — finish it first")
                                .disabled(true),
                        );
                    }
                    // `list_sessions` is oldest-first (it folds history in that order);
                    // a menu wants the most recent at the top.
                    let rows: Vec<(String, String)> = chamber
                        .sessions
                        .iter()
                        .rev()
                        .map(|s| (s.id.clone(), s.menu_label()))
                        .collect();
                    let clear_history = view.clone();
                    let menu = menu
                        .item(
                            PopupMenuItem::new("Clear Session History")
                                .disabled(rows.is_empty())
                                .on_click(move |_, window, cx| {
                                    clear_history.update(cx, |this, cx| {
                                        this.handle_chat_command("clear-history", "", window, cx);
                                    });
                                }),
                        )
                        .separator();
                    if rows.is_empty() {
                        return menu
                            .item(PopupMenuItem::new("No archived sessions").disabled(true));
                    }
                    rows.into_iter().fold(menu, |menu, (id, label)| {
                        let resume = view.clone();
                        menu.item(PopupMenuItem::new(label).on_click(move |_, window, cx| {
                            resume.update(cx, |this, cx| {
                                this.handle_chat_command("resume", &id, window, cx);
                            });
                        }))
                    })
                }
            })
            .separator()
            .item(
                PopupMenuItem::new("Settings").on_click(move |_, window, cx| {
                    settings.update(cx, |this, cx| this.open_settings(window, cx));
                }),
            )
            .item(PopupMenuItem::new(update_label).on_click(move |_, window, cx| {
                check_update.update(cx, |this, cx| {
                    this.trigger_update_flow(window, cx);
                });
            }))
            .item(
                PopupMenuItem::element(move |_, _| {
                    label_with_unread_dot("Changelog", changelog_unread)
                })
                .on_click(move |_, _, cx| {
                    changelog.update(cx, |this, cx| this.open_changelog(cx));
                }),
            )
            .item(
                PopupMenuItem::new("Keyboard Shortcuts (Ctrl+/)").on_click(move |_, _, cx| {
                    shortcuts.update(cx, |this, cx| this.toggle_shortcuts(cx));
                }),
            )
            .item(
                PopupMenuItem::new("About Hadron").on_click(move |_, _, cx| {
                    about.update(cx, |this, cx| {
                        this.about_open = true;
                        cx.notify();
                    });
                }),
            )
            .separator()
            .item(PopupMenuItem::new("Quit Hadron").on_click(|_, _, cx| cx.quit()))
        })
}

pub(super) fn window_control_area_for_id(id: &str) -> WindowControlArea {
    match id {
        "min" => WindowControlArea::Min,
        "max" => WindowControlArea::Max,
        _ => WindowControlArea::Close,
    }
}

/// A circular window-control button (min / max / close) with circular hover.
///
/// On Windows (`gpui_windows`), `window.zoom_window()` unconditionally calls
/// `ShowWindowAsync(hwnd, SW_MAXIMIZE)` and never restores; native maximize/restore
/// toggling (plus Win11 Snap Layouts) runs in `gpui_windows`'s `WM_NCHITTEST` /
/// `WM_NCLBUTTONUP` handler for `WindowControlArea::Max` (`HTMAXBUTTON`), which
/// returns early if a GPUI mouse/click listener stops propagation.
pub(super) fn control_button(id: &'static str, icon: IconName, is_close: bool) -> impl IntoElement {
    let hover_bg = if is_close {
        theme::danger()
    } else {
        theme::bg_surface_raised()
    };
    let btn = div()
        .id(id)
        .flex()
        .items_center()
        .justify_center()
        .size(px(26.0))
        .rounded_full()
        .occlude()
        .text_color(theme::text_secondary())
        .hover(|s| s.bg(hover_bg).text_color(theme::text()))
        .child(Icon::new(icon).small());

    if cfg!(target_os = "windows") {
        btn.window_control_area(window_control_area_for_id(id))
    } else {
        btn.on_mouse_down(MouseButton::Left, |_, window, cx| {
            window.prevent_default();
            cx.stop_propagation();
        })
        .on_click(move |_, window, cx| {
            cx.stop_propagation();
            match id {
                "min" => window.minimize_window(),
                "max" => window.zoom_window(),
                _ => {
                    window.remove_window();
                    cx.quit();
                }
            }
        })
    }
}

/// A draggable titlebar region: marks the area for the compositor and starts a
/// window move on press.
pub(super) fn drag_region(id: &'static str) -> impl IntoElement {
    div()
        .id(id)
        .flex_1()
        .h_full()
        .window_control_area(WindowControlArea::Drag)
        .on_mouse_down(MouseButton::Left, |_, window, cx| {
            gpui_component::GlobalState::suppress_text_selection(cx);
            window.start_window_move();
        })
}

pub(super) fn effective_presence_state(
    r_state: QuarkState,
    adopted: bool,
    enabled: bool,
    has_activity: bool,
) -> QuarkState {
    if has_activity && adopted && enabled {
        QuarkState::Excited
    } else {
        r_state
    }
}

/// Every mid-turn quark, not just the first: an adopted, enabled seat with fresh
/// live detail (an ACP seat) gets its raw stream text — the thought, tool title, or
/// plan step, with no "working"/"thinking" label glued in front, since that text
/// already says what is happening. A seat whose field state says a turn is in
/// flight but which has published no detail (a CLI seat — it does not stream to
/// us — or the gap between two ACP publishes) gets the `"working…"` placeholder
/// instead, since there is no stream to show. `live` is injected so this stays a
/// pure function testable without touching disk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct QuarkLiveCapsule {
    pub quark_id: String,
    pub doing: hadron_lattice::live::Doing,
    pub detail: String,
    pub elapsed_secs: Option<u64>,
    pub is_long_wait: bool,
}

pub(super) const GATE_QUEUED_WARN_SECS: u64 = 180;
pub(super) const GATE_ACTIVE_WARN_SECS: u64 = 900;

fn format_gate_wait(secs: u64) -> String {
    let mins = secs / 60;
    let rem = secs % 60;
    if mins == 0 {
        format!("{secs}s")
    } else if rem == 0 {
        format!("{mins}m")
    } else {
        format!("{mins}m{rem:02}s")
    }
}

/// Format a `Doing::Gating` live capsule detail line, surfacing the gated quark
/// name and flagging long waits (`>180s` queued for merge gate or `>900s`
/// active gating). Pure and UTF-8-safe; returns `(detail, is_long_wait)` so the
/// caller can pair the text with vector `IconName::TriangleAlert` / warning color.
pub(super) fn format_gate_capsule_detail(
    quark_id: &str,
    raw_detail: &str,
    elapsed_secs: Option<u64>,
) -> (String, bool) {
    let trimmed_quark = quark_id.trim();
    let trimmed_detail = raw_detail.trim();
    let base = if trimmed_detail.is_empty() {
        if trimmed_quark.is_empty() {
            "merging branch".to_string()
        } else {
            format!("merging `{trimmed_quark}`")
        }
    } else {
        let humanized = humanize_activity_detail(trimmed_detail);
        let mentions_quark = !trimmed_quark.is_empty()
            && humanized
                .split(|c: char| !c.is_ascii_alphanumeric() && c != '-' && c != '_')
                .any(|tok| tok == trimmed_quark);
        if trimmed_quark.is_empty() || mentions_quark {
            humanized
        } else {
            format!("@{trimmed_quark} · {humanized}")
        }
    };
    let is_queued = trimmed_detail
        .to_ascii_lowercase()
        .contains("queued for merge gate");
    let warning = match elapsed_secs {
        Some(secs) if is_queued && secs > GATE_QUEUED_WARN_SECS => {
            Some(format!("queued {} — check /gate-status", format_gate_wait(secs)))
        }
        Some(secs) if !is_queued && secs > GATE_ACTIVE_WARN_SECS => {
            Some(format!("gating {} — check /gate-status", format_gate_wait(secs)))
        }
        _ => None,
    };
    match warning {
        Some(warn) => (format!("{base} · {warn}"), true),
        None => (base, false),
    }
}

/// Humanize verbose raw tool step strings into concise, scannable command-plane labels.
/// Collapses embedded newlines and caps length on a character boundary so live capsules
/// and roster rows remain strictly single-line.
pub(super) fn humanize_activity_detail(raw: &str) -> String {
    const MAX_DETAIL_CHARS: usize = 120;
    let collapsed: String = raw
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    let s = collapsed.as_str();
    let formatted = if let Some(rest) =
        s.strip_prefix("run_command:").or_else(|| s.strip_prefix("execute_command:"))
    {
        format!("$ {}", rest.trim())
    } else if let Some(rest) = s
        .strip_prefix("read_file:")
        .or_else(|| s.strip_prefix("view_file:"))
        .or_else(|| s.strip_prefix("view_file_outline:"))
    {
        format!("read {}", rest.trim())
    } else if let Some(rest) = s
        .strip_prefix("edit_file:")
        .or_else(|| s.strip_prefix("replace_file_content:"))
        .or_else(|| s.strip_prefix("multi_replace_file_content:"))
    {
        format!("edit {}", rest.trim())
    } else if let Some(rest) =
        s.strip_prefix("write_file:").or_else(|| s.strip_prefix("write_to_file:"))
    {
        format!("write {}", rest.trim())
    } else if let Some(rest) =
        s.strip_prefix("grep_search:").or_else(|| s.strip_prefix("find_by_name:"))
    {
        format!("search {}", rest.trim())
    } else if let Some(rest) = s.strip_prefix("thinking:") {
        let t = rest.trim();
        if !t.is_empty() {
            t.to_string()
        } else {
            s.to_string()
        }
    } else {
        s.to_string()
    };
    if formatted.chars().count() > MAX_DETAIL_CHARS {
        let truncated: String = formatted.chars().take(MAX_DETAIL_CHARS).collect();
        format!("{truncated}…")
    } else {
        formatted
    }
}

#[cfg(test)]
pub(super) fn active_quarks_rich(
    roster: &[RosterRow],
    live: impl Fn(&str) -> Option<hadron_lattice::live::Activity>,
    now: chrono::DateTime<chrono::Utc>,
) -> Vec<QuarkLiveCapsule> {
    active_quarks_rich_with_tasks(roster, &[], live, now)
}

pub(super) fn active_quarks_rich_with_tasks(
    roster: &[RosterRow],
    tasks: &[crate::model::SwarmTask],
    live: impl Fn(&str) -> Option<hadron_lattice::live::Activity>,
    now: chrono::DateTime<chrono::Utc>,
) -> Vec<QuarkLiveCapsule> {
    roster
        .iter()
        .filter(|r| r.adopted && r.enabled)
        .filter_map(|r| {
            let active_task = tasks
                .iter()
                .find(|t| t.to == r.id && t.state == crate::model::tasks::TaskState::Working);
            if let Some(act) = live(&r.id) {
                let raw = act.detail.trim();
                let detail = if raw.is_empty() || raw == "thinking" {
                    if let Some(t) = active_task {
                        let clean_title = humanize_activity_detail(&t.title);
                        if act.doing == hadron_lattice::live::Doing::Speaking {
                            format!("writing reply · {clean_title}")
                        } else {
                            clean_title
                        }
                    } else if raw.is_empty() {
                        act.doing.label().to_string()
                    } else {
                        raw.to_string()
                    }
                } else {
                    humanize_activity_detail(raw)
                };
                let elapsed_secs = active_task
                    .map(|t| t.asked_at)
                    .or(act.started)
                    .or(Some(act.at))
                    .map(|st| (now - st).num_seconds().max(0) as u64);
                Some(QuarkLiveCapsule {
                    quark_id: act.quark.as_str().to_string(),
                    doing: act.doing,
                    detail,
                    elapsed_secs,
                    is_long_wait: false,
                })
            } else if matches!(r.state, QuarkState::Excited | QuarkState::Thinking)
                || active_task.is_some()
            {
                let doing = if r.state == QuarkState::Thinking {
                    hadron_lattice::live::Doing::Thinking
                } else {
                    hadron_lattice::live::Doing::Working
                };
                let detail = active_task
                    .map(|t| humanize_activity_detail(&t.title))
                    .filter(|title| !title.trim().is_empty())
                    .unwrap_or_else(|| "working…".to_string());
                let elapsed_secs = active_task
                    .map(|t| (now - t.asked_at).num_seconds().max(0) as u64);
                Some(QuarkLiveCapsule {
                    quark_id: r.id.clone(),
                    doing,
                    detail,
                    elapsed_secs,
                    is_long_wait: false,
                })
            } else {
                None
            }
        })
        .collect()
}

/// How much of a streaming reply the draft bubble shows, in **characters**.
///
/// The bubble is pinned above the input, so it cannot be allowed to grow without
/// bound and push the message box off the window. Characters, not bytes — a byte cut
/// lands mid-codepoint and panics the renderer (`Char Boundary Safety`).
pub(super) const DRAFT_TAIL_CHARS: usize = 1200;

/// Every quark whose reply is currently streaming in: `(quark id, text so far)`,
/// from the same live files [`active_quarks_rich_with_tasks`] reads.
///
/// The draft rides `Activity::full`. The publisher carries it on every activity for as
/// long as the turn lasts — a tool call that dropped it would take the bubble down with
/// it, since the live file is one overwritten slot — while `detail` still describes what
/// the quark is doing. So the split holds: **the reply goes to the chat, the tool titles
/// stay in the Live card**, and an activity from a quark that has not spoken yet carries
/// no `full` and yields nothing here.
///
/// Shows the **tail** when a reply outgrows [`DRAFT_TAIL_CHARS`]: text is arriving at
/// the end, so the end is what a human is reading. `live` is injected for the same
/// reason [`active_quarks_rich_with_tasks`] injects it — this stays a pure function,
/// testable without touching disk.
pub(super) fn streaming_drafts(
    roster: &[RosterRow],
    live: impl Fn(&str) -> Option<hadron_lattice::live::Activity>,
) -> Vec<(String, String)> {
    roster
        .iter()
        .filter(|r| r.adopted && r.enabled)
        .filter_map(|r| {
            let act = live(&r.id)?;
            let full = act.full?;
            let trimmed = full.trim();
            if trimmed.is_empty() {
                return None;
            }
            Some((act.quark.as_str().to_string(), draft_tail(trimmed)))
        })
        .collect()
}

/// The last [`DRAFT_TAIL_CHARS`] characters of `text`, marked with a leading ellipsis
/// when anything was dropped. Counts characters, never bytes.
fn draft_tail(text: &str) -> String {
    let count = text.chars().count();
    if count <= DRAFT_TAIL_CHARS {
        return text.to_string();
    }
    let tail: String = text.chars().skip(count - DRAFT_TAIL_CHARS).collect();
    format!("…{tail}")
}

/// A labeled block in the Settings card: Title and option/control on the top row,
/// with the optional description on the bottom row. Title is `flex_none` so it only takes
/// its text width, leaving maximum space for the option/control without dividing the row in half.
pub(super) fn settings_field(
    label: &'static str,
    description: Option<&'static str>,
    content: gpui::AnyElement,
) -> impl IntoElement {
    h_flex()
        .w_full()
        .items_center()
        .justify_between()
        .gap_4()
        .py_3()
        .border_b_1()
        .border_color(theme::hairline_border())
        .child(
            v_flex()
                .flex_1()
                .min_w(px(140.0))
                .gap_0p5()
                .child(
                    div()
                        .text_sm()
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .text_color(theme::text())
                        .child(label),
                )
                .when_some(description, |v, desc| {
                    v.child(div().text_xs().text_color(theme::text_muted()).child(desc))
                }),
        )
        .child(
            div()
                .flex_none()
                .min_w(px(280.0))
                .flex()
                .justify_end()
                .items_center()
                .child(content),
        )
}


/// A container card for grouping related settings into a distinct visual section.
pub(super) fn settings_card_section(
    title: &'static str,
    icon: Option<IconName>,
    content: impl IntoElement,
) -> impl IntoElement {
    v_flex()
        .w_full()
        .p_4()
        .gap_3()
        .rounded_lg()
        .bg(theme::bg_surface())
        .border_1()
        .border_color(theme::border())
        .child(
            h_flex()
                .w_full()
                .items_center()
                .gap_2()
                .pb_2()
                .border_b_1()
                .border_color(theme::hairline_border())
                .when_some(icon, |this, ic| {
                    this.child(Icon::new(ic).small().text_color(theme::accent()))
                })
                .child(
                    div()
                        .text_sm()
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(theme::text())
                        .child(title),
                ),
        )
        .child(content)
}

/// A vertically-stacked labeled field: the label above a full-width control, no
/// fixed-width column. For rows whose label already carries the explanation
/// (the Custom CLI wizard's inline hints) and needs the full card width rather
/// than sharing a line with a short name.
pub(super) fn settings_field_stacked(
    label: impl Into<gpui::SharedString>,
    content: gpui::AnyElement,
) -> impl IntoElement {
    v_flex()
        .gap_1p5()
        .child(div().text_sm().text_color(theme::text()).child(label.into()))
        .child(content)
}

/// A section eyebrow — the small, muted, all-caps label that heads a group of rows in
/// the info/about panels, matching the Settings sidebar's "IDENTITIES"/"SETTINGS" style.
pub(super) fn panel_eyebrow(label: &'static str) -> impl IntoElement {
    div()
        .mt_1()
        .text_size(px(10.0))
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .text_color(theme::text_muted())
        .child(label.to_uppercase())
}

/// One label→value row: muted label on the left, value right-aligned. The shared row
/// shape for the info and about panels, so both read as the same instrument panel.
pub(super) fn kv_row(label: &'static str, value: impl Into<String>) -> impl IntoElement {
    h_flex()
        .w_full()
        .justify_between()
        .gap_4()
        .text_sm()
        .child(div().flex_none().text_color(theme::text_muted()).child(label))
        .child(
            div()
                .flex_1()
                .text_right()
                .text_color(theme::text())
                .child(value.into()),
        )
}

/// A small, subtle text button for secondary actions (caller attaches on_click).
pub(super) fn text_button(
    id: impl Into<gpui::SharedString>,
    label: impl Into<gpui::SharedString>,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id.into())
        .px_2()
        .py_1()
        .rounded_md()
        .text_sm()
        .text_color(theme::text_secondary())
        .hover(|s| s.bg(theme::bg_surface_raised()).text_color(theme::text()))
        .child(label.into())
}

/// What the native picker actually said.
///
/// `Option<PathBuf>` conflated the two answers that must behave differently: the human
/// said **no**, and there was **no dialog** for them to say it in. Both arrived as
/// `None`, so a cancel fell through to the subprocess fallback and popped a SECOND
/// dialog the human had to cancel again — reported live against "Open Workspace".
/// An enum makes the two unmistakable at every call site.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Picked {
    Path(String),
    /// The human cancelled. Stop — do NOT offer another dialog.
    Cancelled,
    /// No picker answered at all (no `xdg-desktop-portal`, the usual case under WSL).
    /// Only this one earns a fallback.
    NoPicker,
}

/// Classify what `cx.prompt_for_paths` handed back, after both its error layers have
/// been flattened to `Option`: the outer `None` is "the picker never answered", an
/// inner `None` (or an empty list) is "the human cancelled".
///
/// Pure, so the distinction that caused the double dialog is unit-testable without a
/// GPUI window.
pub(super) fn classify_pick(result: Option<Option<Vec<std::path::PathBuf>>>) -> Picked {
    match result {
        None => Picked::NoPicker,
        Some(None) => Picked::Cancelled,
        Some(Some(paths)) => match paths.into_iter().next() {
            Some(p) => Picked::Path(p.to_string_lossy().into_owned()),
            None => Picked::Cancelled,
        },
    }
}

pub(super) use crate::sys::{fallback_pick_directory, fallback_pick_image, pick_directory_at};

/// The next mode for a **click on a PER-QUARK chip**, cycling Ask → Write → Auto → Ask.
///
/// `Bypass` is deliberately not in this cycle: it is full unattended tool access for
/// one worker, and the chip is a word-sized target with no confirm and no undo behind
/// it. Escalating a worker into it is an explicit act — the Settings picker
/// (`set_quark_mode`) or `/mode bypass @quark`. Clicking a quark that is already in
/// `Bypass` still drops it to `Ask`, since de-escalation by accident costs nothing.
///
/// The GLOBAL chip uses [`next_global_mode`], which DOES reach `Bypass` — see there
/// for why the two ladders differ.
pub(super) fn next_mode(mode: Mode) -> Mode {
    match mode {
        Mode::Ask => Mode::Write,
        Mode::Write => Mode::Auto,
        Mode::Auto | Mode::Bypass => Mode::Ask,
    }
}

/// The next mode for a click on the **GLOBAL** mode chip (or `F6`), cycling the full
/// ladder Ask → Write → Auto → Bypass → Ask.
///
/// This is NOT [`next_mode`]. The per-quark clamp exists so a stray click cannot hand
/// one worker unattended access; the global chip is the human's own posture control and
/// `Bypass` is a posture they choose for the whole swarm — the mode Hadron is normally
/// driven in. Sharing one function made the per-quark clamp swallow the global ladder
/// too, so `Bypass` became unreachable from the chip and from `F6`, contradicting the
/// documented shortcut (`README.md`). Keep them separate.
pub(super) fn next_global_mode(mode: Mode) -> Mode {
    match mode {
        Mode::Ask => Mode::Write,
        Mode::Write => Mode::Auto,
        Mode::Auto => Mode::Bypass,
        Mode::Bypass => Mode::Ask,
    }
}

/// The text on a permission-mode badge. A quark with no per-quark override reads
/// **"Default"** (it rides the global/inherited mode); otherwise the actual mode
/// name. Pure so it's unit-testable without a GPUI window. The GLOBAL mode chip
/// passes `is_default = false` so it always shows the live ASK/WRITE/AUTO/BYPASS.
pub(super) fn mode_tag_label(mode: Mode, is_default: bool) -> &'static str {
    if is_default {
        "Default"
    } else {
        mode_label(mode)
    }
}

/// A permission-mode badge. When `is_default` (no per-quark override), a neutral
/// GREY outlined "Default" chip — the quark is on the global mode. Otherwise the
/// actual mode in its risk colour (Ask muted → Bypass danger). All variants are
/// `outline` so the tags read as light chips, not solid fills.
/// Kept `xsmall` so it doesn't crowd the name/model column of the roster row.
pub(super) fn mode_tag(mode: Mode, is_default: bool) -> gpui::AnyElement {
    let label = mode_tag_label(mode, is_default);
    if is_default {
        return div()
            .px_2()
            .py_0p5()
            .rounded_md()
            .border_1()
            .border_color(theme::glass_highlight())
            .text_xs()
            .text_color(theme::text_muted())
            .child(label)
            .into_any_element();
    }
    let color = mode_color(mode);
    div()
        .px_2()
        .py_0p5()
        .rounded_md()
        .border_1()
        .border_color(color)
        .text_xs()
        .font_weight(gpui::FontWeight::BOLD)
        .text_color(color)
        .child(label)
        .into_any_element()
}

/// The reasoning-effort badge, mirroring [`mode_tag`]'s default behaviour: a set
/// per-quark effort (`Some("high")`) renders as an outlined `HIGH` chip; an absent
/// effort renders a neutral grey outlined `Default` chip (the seat is on the
/// model/provider default). Effort has no risk-colour ladder like mode, so both
/// states are outlined `secondary` — only the label differs. Kept `xsmall` so it
/// doesn't crowd the roster row.
pub(super) fn effort_tag(effort: &Option<String>) -> gpui::AnyElement {
    let label = match effort.as_deref() {
        Some(e) if !e.is_empty() => e.to_uppercase(),
        _ => "Default".to_string(),
    };
    div()
        .px_2()
        .py_0p5()
        .rounded_md()
        .border_1()
        .border_color(theme::glass_highlight())
        .text_xs()
        .text_color(theme::text_muted())
        .child(label)
        .into_any_element()
}
/// The short badge label for a permission mode, e.g. `Mode::Bypass` → `"BYPASS"`.
/// One source of truth for the ladder's labels, shared by the roster tag and the
/// Settings picker.
pub(super) fn mode_label(mode: Mode) -> &'static str {
    match mode {
        Mode::Ask => "ASK",
        Mode::Write => "WRITE",
        Mode::Auto => "AUTO",
        Mode::Bypass => "BYPASS",
    }
}

/// The selected-chip colour for a permission mode — a delegated authority ladder
/// from neutral slate (Ask) through cyan/amethyst to warm amber gold (Bypass).
pub(super) fn mode_color(mode: Mode) -> gpui::Hsla {
    match mode {
        Mode::Ask => theme::text_secondary().into(),
        Mode::Write => theme::info().into(),
        Mode::Auto => theme::accent().into(),
        Mode::Bypass => theme::warning().into(),
    }
}

/// A one-line, human-readable gloss of what a permission mode delegates — shown under
/// the Settings picker so the choice is not just a label. Mirrors the [`Mode`] doc.
pub(super) fn mode_hint(mode: Mode) -> &'static str {
    match mode {
        Mode::Ask => "Every edit and command asks you first.",
        Mode::Write => "Edits auto-approve; every command asks you.",
        Mode::Auto => "Edits auto-approve; a command asks once, then is remembered.",
        Mode::Bypass => "The orchestrator owns it — nothing asks you (still audited).",
    }
}

/// The next sandbox confinement mode for cycling: WorktreeOnly -> Strict -> Off -> WorktreeOnly.
pub(super) fn next_sandbox_mode(mode: SandboxMode) -> SandboxMode {
    match mode {
        SandboxMode::WorktreeOnly => SandboxMode::Strict,
        SandboxMode::Strict => SandboxMode::Off,
        SandboxMode::Off => SandboxMode::WorktreeOnly,
    }
}

/// The text on a sandbox confinement badge.
pub(super) fn sandbox_tag_label(mode: SandboxMode) -> &'static str {
    match mode {
        SandboxMode::WorktreeOnly => "SANDBOX: ON",
        SandboxMode::Strict => "SANDBOX: STRICT",
        SandboxMode::Off => "SANDBOX: OFF",
    }
}

/// The border/text color for a sandbox badge.
pub(super) fn sandbox_color(mode: SandboxMode) -> gpui::Hsla {
    match mode {
        SandboxMode::WorktreeOnly => theme::success().into(),
        SandboxMode::Strict => theme::accent().into(),
        SandboxMode::Off => theme::warning().into(),
    }
}

/// A sandbox confinement badge.
pub(super) fn sandbox_tag(mode: SandboxMode) -> gpui::AnyElement {
    let label = sandbox_tag_label(mode);
    let color = sandbox_color(mode);
    div()
        .px_2()
        .py_0p5()
        .rounded_md()
        .border_1()
        .border_color(color)
        .text_xs()
        .font_weight(gpui::FontWeight::BOLD)
        .text_color(color)
        .child(label)
        .into_any_element()
}

/// A one-line human-readable gloss of what a sandbox confinement mode enforces.
pub(super) fn sandbox_hint(mode: SandboxMode) -> &'static str {
    match mode {
        SandboxMode::WorktreeOnly => "Confinement active: execution is jailed to the worktree with sanitized environment.",
        SandboxMode::Strict => "Strict isolation: worktree jailing plus external network access is blocked.",
        SandboxMode::Off => "Sandboxing disabled: tools and commands run directly on the host with full permissions.",
    }
}

/// A muted placeholder line shown when a tab view has nothing to render.
pub(super) fn empty_hint(text: &'static str) -> impl IntoElement {
    div().text_sm().text_color(theme::text_muted()).child(text)
}

/// Shared empty-state card backed by native `gpui_component::empty::Empty` with
/// optional vector icon, title, and muted detail copy.
pub(super) fn empty_state(
    icon: Option<IconName>,
    title: impl Into<gpui::SharedString>,
    detail: impl Into<gpui::SharedString>,
) -> gpui::Div {
    let mut header = gpui_component::empty::EmptyHeader::new()
        .gap_1p5()
        .title(
            gpui_component::empty::EmptyTitle::new()
                .text_xs()
                .font_weight(gpui::FontWeight::BOLD)
                .text_color(theme::text())
                .child(title.into()),
        )
        .description(
            gpui_component::empty::EmptyDescription::new()
                .text_xs()
                .text_color(theme::text_muted())
                .child(detail.into()),
        );
    if let Some(ic) = icon {
        header = header.media(
            gpui_component::empty::EmptyMedia::new()
                .with_variant(gpui_component::empty::EmptyMediaVariant::Icon)
                .mb_0()
                .rounded_full()
                .bg(theme::bg_elevated())
                .border_1()
                .border_color(theme::hairline_border())
                .text_color(theme::text_muted())
                .child(Icon::new(ic).small().text_color(theme::text_muted())),
        );
    }
    v_flex()
        .w_full()
        .p_4()
        .gap_1p5()
        .items_center()
        .justify_center()
        .rounded_lg()
        .bg(theme::glass_card())
        .border_1()
        .border_color(theme::hairline_border())
        .child(
            gpui_component::empty::Empty::new()
                .flex_none()
                .p_0()
                .gap_1p5()
                .header(header),
        )
}

/// Shared outlined keyboard-shortcut badge backed by native `gpui_component::kbd::Kbd::label`.
pub(super) fn kbd_hint(label: impl Into<gpui::SharedString>) -> gpui_component::kbd::Kbd {
    gpui_component::kbd::Kbd::label(label)
        .outline()
        .px_1p5()
        .py_0p5()
        .rounded_sm()
        .bg(theme::bg_surface_raised())
        .border_color(theme::hairline_border())
        .text_color(theme::text_secondary())
}

/// Shared filter pill with stable 1px border geometry, soft accent selection, and hover wash.
pub(super) fn filter_pill(
    id: impl Into<gpui::ElementId>,
    selected: bool,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .flex_shrink_0()
        .px_2p5()
        .py_0p5()
        .rounded_full()
        .cursor_pointer()
        .border_1()
        .text_xs()
        .when(selected, |s| {
            s.bg(theme::accent_soft())
                .border_color(theme::accent().opacity(0.6))
                .text_color(theme::accent())
                .font_weight(gpui::FontWeight::BOLD)
        })
        .when(!selected, |s| {
            s.bg(theme::bg_elevated())
                .border_color(theme::hairline_border())
                .text_color(theme::text_muted())
                .font_weight(gpui::FontWeight::MEDIUM)
                .hover(|h| h.text_color(theme::text()).bg(theme::surface_hover()))
        })
}

/// Shared compact action chip button (refresh, fetch, copy, retry) with stable 1px border geometry.
pub(super) fn chip_button(id: impl Into<gpui::ElementId>) -> gpui::Stateful<gpui::Div> {
    h_flex()
        .id(id)
        .flex_none()
        .items_center()
        .gap_1()
        .px_2()
        .py_0p5()
        .rounded_md()
        .cursor_pointer()
        .bg(theme::bg_elevated())
        .border_1()
        .border_color(theme::hairline_border())
        .text_xs()
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .text_color(theme::text_secondary())
        .hover(|s| s.bg(theme::surface_hover()).text_color(theme::text()))
}

/// Shared capsule tab bar container used across Chat, Roster, Inspector, Stats, and Settings.
pub(super) fn capsule_tab_bar(id: impl Into<gpui::ElementId>) -> gpui::Stateful<gpui::Div> {
    h_flex()
        .id(id)
        .items_center()
        .gap_1()
        .p_1()
        .rounded_full()
        .bg(theme::tab_bar_bg())
        .border_1()
        .border_color(theme::glass_highlight())
        .max_w_full()
        .overflow_x_scroll()
}

/// Shared capsule tab pill with stable 1px border geometry, elevated active state, and hover wash.
/// Always lays out multi-child contents (e.g. icon + label + badge) inline on a single horizontal row.
pub(super) fn capsule_tab_pill(
    id: impl Into<gpui::ElementId>,
    selected: bool,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .flex()
        .flex_row()
        .items_center()
        .justify_center()
        .gap_1()
        .flex_shrink_0()
        .px_3()
        .py_1()
        .rounded_full()
        .cursor_pointer()
        .border_1()
        .text_xs()
        .when(selected, |s| {
            s.bg(theme::bg_elevated())
                .text_color(theme::accent())
                .font_weight(gpui::FontWeight::BOLD)
                .border_color(theme::hairline_border())
        })
        .when(!selected, |s| {
            s.border_color(gpui::transparent_black())
                .text_color(theme::text_muted())
                .hover(|h| h.text_color(theme::text()).bg(theme::surface_hover()))
        })
}

/// Shared compact search/filter input row: leading muted search icon, `flex_1().min_w_0()`
/// input slot, click `stop_propagation()` so enclosing panels don't steal focus, and an
/// optional trailing slot (clear button, match count, or action cluster). Callers chain
/// container sizing (`w_full()`, `flex_1()`, `min_w(...)`, `max_w(...)`, `pb_*()`).
pub(super) fn compact_search_row(
    input: impl gpui::IntoElement,
    trailing: Option<gpui::AnyElement>,
) -> gpui::Div {
    h_flex()
        .min_w_0()
        .items_center()
        .gap_1p5()
        .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(
            Icon::new(IconName::Search)
                .xsmall()
                .flex_shrink_0()
                .text_color(theme::text_muted()),
        )
        .child(div().flex_1().min_w_0().child(input))
        .when_some(trailing, |row, el| row.child(el))
}

/// Shared compact clear button (`×`) for `compact_search_row` trailing slots.
pub(super) fn search_clear_button(
    id: impl Into<gpui::ElementId>,
    tooltip_text: &'static str,
) -> gpui::Stateful<gpui::Div> {
    chip_button(id)
        .px_1p5()
        .py_0p5()
        .tooltip(move |window, cx| Tooltip::new(tooltip_text).build(window, cx))
        .child(Icon::new(IconName::Close).xsmall())
}

/// A single row in the compact activity Log: time · actor · kind · body, tabular and dense
/// so the Log reads like a console rather than a second chat. Body truncates to one line —
/// the Chat tab is where a message is read in full.
///
/// Metadata cells (`@from`, `@to`, time, kind) use `TextView::html` rather than
/// `TextView::markdown` so they render verbatim in the parent `div().text_color(...)`
/// (preserving each quark's own identity color) without triggering Markdown parsing.
pub(super) fn log_row<Tz: chrono::TimeZone>(
    ix: usize,
    m: &MessageRow,
    expanded: bool,
    from: &ResolvedIdentity,
    to: Option<&ResolvedIdentity>,
    resolved_body: &str,
    tz: Tz,
    mono_font: &gpui::SharedString,
) -> impl IntoElement
where
    Tz::Offset: std::fmt::Display,
{
    let time = m.ts.with_timezone(&tz).format("%H:%M:%S").to_string();
    let body_text = if expanded {
        resolved_body.to_string()
    } else {
        crate::text::flatten_to_single_line(resolved_body)
    };
    let from_handle = if from.name.starts_with('@') {
        from.name.clone()
    } else {
        format!("@{}", from.name)
    };
    let author_color = from.color;
    let to_handle = to.map(|t| {
        if t.name.starts_with('@') {
            t.name.clone()
        } else {
            format!("@{}", t.name)
        }
    });
    let resolved_to_color: Hsla = to.map(|t| t.color).unwrap_or_else(|| theme::text_muted().into());

    if expanded {
        let token_tag = m.usage.as_ref().and_then(|u| {
            let in_tok = u.spend.input.unwrap_or(0);
            let out_tok = u.spend.output.unwrap_or(0);
            if in_tok > 0 || out_tok > 0 {
                Some(format!("{in_tok} in · {out_tok} out"))
            } else {
                None
            }
        });

        v_flex()
            .w_full()
            .gap_1p5()
            .p_2p5()
            .rounded_md()
            .bg(theme::glass_card())
            .border_1()
            .border_color(theme::glass_highlight())
            .child(
                h_flex()
                    .w_full()
                    .justify_between()
                    .items_center()
                    .child(
                        h_flex()
                            .gap_2()
                            .items_center()
                            .child(
                                div()
                                    .text_xs()
                                    .font_family(mono_font.clone())
                                    .font_weight(gpui::FontWeight::BOLD)
                                    .text_color(theme::accent())
                                    .child(
                                        gpui_component::text::TextView::html(("log-idx-exp", ix), format!("#{}", ix + 1))
                                            .selectable(true),
                                    ),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .font_family(mono_font.clone())
                                    .text_color(theme::text_muted())
                                    .child(
                                        gpui_component::text::TextView::html(("log-time-exp", ix), &time)
                                            .selectable(true),
                                    ),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(gpui::FontWeight::BOLD)
                                    .text_color(author_color)
                                    .child(
                                        gpui_component::text::TextView::html(("log-from-exp", ix), from_handle.clone())
                                            .selectable(true),
                                    ),
                            )
                            .when_some(to_handle.clone(), |d, to| {
                                d.child(
                                    h_flex()
                                        .gap_1()
                                        .items_center()
                                        .text_xs()
                                        .child(div().text_color(theme::text_muted()).child("➜"))
                                        .child(
                                            div()
                                                .font_weight(gpui::FontWeight::BOLD)
                                                .text_color(resolved_to_color)
                                                .child(
                                                    gpui_component::text::TextView::html(("log-to-exp", ix), to)
                                                        .selectable(true),
                                                ),
                                        ),
                                )
                            })
                            .child(
                                div()
                                    .px_1p5()
                                    .py_0p5()
                                    .rounded_sm()
                                    .bg(theme::bg_surface())
                                    .border_1()
                                    .border_color(theme::hairline_border())
                                    .text_xs()
                                    .text_color(log_kind_color(m.kind_label))
                                    .child(
                                        gpui_component::text::TextView::html(("log-kind-exp", ix), m.kind_label)
                                            .selectable(true),
                                    ),
                            ),
                    )
                    .when_some(token_tag, |d, tokens| {
                        d.child(
                            div()
                                .text_xs()
                                .font_family(mono_font.clone())
                                .text_color(theme::text_muted())
                                .child(
                                    gpui_component::text::TextView::html(("log-tokens-exp", ix), tokens)
                                        .selectable(true),
                                ),
                        )
                    }),
            )
            .child(
                div()
                    .w_full()
                    .min_w_0()
                    .p_1()
                    .text_xs()
                    .text_color(theme::text_secondary())
                    .child(
                        gpui_component::text::TextView::markdown(("log-body", ix), body_text)
                            .style(markdown_style(None, false))
                            .selectable(true)
                            .markdown_extensions(crate::mermaid::plugin::chamber_markdown_extensions())
                            .on_link_click(crate::app::handle_chat_link_click),
                    ),
            )
            .into_any_element()
    } else {
        h_flex()
            .w_full()
            .items_start()
            .gap_3()
            .px_2()
            .py_1()
            .rounded_md()
            .hover(|s| s.bg(theme::glass_highlight()))
            .child(
                div()
                    .flex_none()
                    .w(px(58.0))
                    .text_xs()
                    .font_family(mono_font.clone())
                    .text_color(theme::text_muted())
                    .child(
                        gpui_component::text::TextView::html(("log-time", ix), &time)
                            .selectable(true),
                    ),
            )
            .child(
                h_flex()
                    .flex_none()
                    .w(px(130.0))
                    .gap_1()
                    .items_center()
                    .child(
                        div()
                            .text_xs()
                            .font_weight(gpui::FontWeight::BOLD)
                            .text_color(author_color)
                            .truncate()
                            .child(
                                gpui_component::text::TextView::html(("log-from", ix), from_handle)
                                    .selectable(true),
                            ),
                    )
                    .when_some(to_handle, |d, to| {
                        d.child(div().text_xs().text_color(theme::text_muted()).child("➜"))
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(gpui::FontWeight::BOLD)
                                    .text_color(resolved_to_color)
                                    .truncate()
                                    .child(
                                        gpui_component::text::TextView::html(("log-to", ix), to)
                                            .selectable(true),
                                    ),
                            )
                    }),
            )
            .child(
                div()
                    .flex_none()
                    .w(px(80.0))
                    .text_xs()
                    .text_color(log_kind_color(m.kind_label))
                    .child(
                        gpui_component::text::TextView::html(("log-kind", ix), m.kind_label)
                            .selectable(true),
                    ),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_xs()
                    .text_color(theme::text_secondary())
                    .truncate()
                    .child(
                        gpui_component::text::TextView::markdown(("log-body", ix), body_text)
                            .style(markdown_style(None, false))
                            .selectable(true)
                            .markdown_extensions(crate::mermaid::plugin::chamber_markdown_extensions())
                            .on_link_click(crate::app::handle_chat_link_click),
                    ),
            )
            .into_any_element()
    }
}

/// A quiet accent per event kind, so the Log's kind column reads at a glance.
pub(super) fn log_kind_color(kind: &str) -> gpui::Rgba {
    match kind {
        "status" => theme::accent_secondary(),
        "edit" => theme::success(),
        "command" => theme::warning(),
        "snapshot" => theme::accent(),
        _ => theme::text_muted(),
    }
}

/// Syntax highlight theme dynamically synchronized with Chamber's active `theme::syntax_*()` tokens
/// and `theme::is_dark()` polarity.
///
/// Memoized by `(is_dark, resolved RGBA tokens)` so callers like [`markdown_style`] return the
/// exact same `Arc<HighlightTheme>` on every render frame. `gpui-component 1.0` caches its
/// `shared_code_block_highlighter` strictly by `Arc::ptr_eq`, and `gpui-base 1.0` treats a new
/// highlighter `Arc` pointer as a layout-invalidating change (`preserve_selection_for_reflow`),
/// which otherwise breaks drag-to-select in `TextView` on every frame.
pub(super) fn github_syntax_theme() -> std::sync::Arc<gpui_component::highlighter::HighlightTheme> {
    #[derive(Clone, Copy, PartialEq, Eq)]
    struct SyntaxThemeCacheKey {
        is_dark: bool,
        colors: [u32; 18],
    }

    fn rgba_packed(c: gpui::Rgba) -> u32 {
        let r = (c.r.clamp(0.0, 1.0) * 255.0).round() as u32;
        let g = (c.g.clamp(0.0, 1.0) * 255.0).round() as u32;
        let b = (c.b.clamp(0.0, 1.0) * 255.0).round() as u32;
        let a = (c.a.clamp(0.0, 1.0) * 255.0).round() as u32;
        (r << 24) | (g << 16) | (b << 8) | a
    }

    fn hex_from_packed(v: u32) -> String {
        format!("#{v:08x}")
    }

    const CACHE_CAPACITY: usize = 8;
    type SyntaxThemeCache =
        std::sync::Mutex<Vec<(SyntaxThemeCacheKey, std::sync::Arc<gpui_component::highlighter::HighlightTheme>)>>;
    static CACHE: std::sync::OnceLock<SyntaxThemeCache> = std::sync::OnceLock::new();

    let is_dark = theme::is_dark();
    let key = SyntaxThemeCacheKey {
        is_dark,
        colors: [
            rgba_packed(theme::syntax_attribute()),
            rgba_packed(theme::syntax_boolean()),
            rgba_packed(theme::syntax_comment()),
            rgba_packed(theme::syntax_constant()),
            rgba_packed(theme::text()),
            rgba_packed(theme::syntax_function()),
            rgba_packed(theme::syntax_keyword()),
            rgba_packed(theme::info()),
            rgba_packed(theme::syntax_number()),
            rgba_packed(theme::syntax_operator()),
            rgba_packed(theme::text_muted()),
            rgba_packed(theme::syntax_punctuation()),
            rgba_packed(theme::syntax_delimiter()),
            rgba_packed(theme::syntax_string()),
            rgba_packed(theme::syntax_tag()),
            rgba_packed(theme::syntax_type()),
            rgba_packed(theme::syntax_variable()),
            rgba_packed(theme::syntax_variable_special()),
        ],
    };

    let cache = CACHE.get_or_init(|| std::sync::Mutex::new(Vec::new()));
    {
        let guard = cache.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((_, cached)) = guard.iter().find(|(k, _)| *k == key) {
            return std::sync::Arc::clone(cached);
        }
    }

    let theme_name = if is_dark {
        "GitHub Dark (Custom)"
    } else {
        "GitHub Light (Custom)"
    };
    let appearance = if is_dark { "dark" } else { "light" };
    let att = hex_from_packed(key.colors[0]);
    let boolean = hex_from_packed(key.colors[1]);
    let cmt = hex_from_packed(key.colors[2]);
    let cst = hex_from_packed(key.colors[3]);
    let embedded = hex_from_packed(key.colors[4]);
    let func = hex_from_packed(key.colors[5]);
    let kw = hex_from_packed(key.colors[6]);
    let link_text = hex_from_packed(key.colors[7]);
    let num = hex_from_packed(key.colors[8]);
    let op = hex_from_packed(key.colors[9]);
    let predictive = hex_from_packed(key.colors[10]);
    let punc = hex_from_packed(key.colors[11]);
    let del = hex_from_packed(key.colors[12]);
    let str_col = hex_from_packed(key.colors[13]);
    let tag = hex_from_packed(key.colors[14]);
    let ty = hex_from_packed(key.colors[15]);
    let var = hex_from_packed(key.colors[16]);
    let var_spec = hex_from_packed(key.colors[17]);

    let json = format!(
        r##"{{
            "name": "{theme_name}",
            "appearance": "{appearance}",
            "style": {{
                "syntax": {{
                    "attribute": {{ "color": "{att}" }},
                    "boolean": {{ "color": "{boolean}" }},
                    "comment": {{ "color": "{cmt}" }},
                    "comment.doc": {{ "color": "{cmt}" }},
                    "constant": {{ "color": "{cst}" }},
                    "constructor": {{ "color": "{func}" }},
                    "embedded": {{ "color": "{embedded}" }},
                    "emphasis": {{ "color": "{var}", "font_style": "italic" }},
                    "emphasis.strong": {{ "color": "{var}", "font_weight": 700 }},
                    "enum": {{ "color": "{ty}" }},
                    "function": {{ "color": "{func}" }},
                    "hint": {{ "color": "{cmt}" }},
                    "keyword": {{ "color": "{kw}" }},
                    "label": {{ "color": "{func}" }},
                    "link_text": {{ "color": "{link_text}" }},
                    "link_uri": {{ "color": "{str_col}" }},
                    "number": {{ "color": "{num}" }},
                    "operator": {{ "color": "{op}" }},
                    "predictive": {{ "color": "{predictive}" }},
                    "preproc": {{ "color": "{kw}" }},
                    "primary": {{ "color": "{punc}" }},
                    "property": {{ "color": "{ty}" }},
                    "punctuation": {{ "color": "{punc}" }},
                    "punctuation.bracket": {{ "color": "{punc}" }},
                    "punctuation.delimiter": {{ "color": "{del}" }},
                    "punctuation.list_marker": {{ "color": "{tag}" }},
                    "punctuation.special": {{ "color": "{kw}" }},
                    "string": {{ "color": "{str_col}" }},
                    "string.escape": {{ "color": "{tag}", "font_weight": 700 }},
                    "string.regex": {{ "color": "{str_col}" }},
                    "string.special": {{ "color": "{ty}" }},
                    "string.special.symbol": {{ "color": "{ty}" }},
                    "tag": {{ "color": "{tag}" }},
                    "text.literal": {{ "color": "{tag}" }},
                    "text.code.span": {{ "color": "{tag}" }},
                    "title": {{ "color": "{ty}", "font_weight": 700 }},
                    "type": {{ "color": "{ty}" }},
                    "variable": {{ "color": "{var}" }},
                    "variable.special": {{ "color": "{var_spec}" }},
                    "variant": {{ "color": "{ty}" }}
                }}
            }}
        }}"##
    );
    let built = match serde_json::from_str::<gpui_component::highlighter::HighlightTheme>(&json) {
        Ok(theme) => std::sync::Arc::new(theme),
        Err(err) => {
            hadron_lattice::term::error(
                hadron_lattice::term::Source::Chamber,
                &format!("widgets: failed to parse GitHub syntax theme: {err}"),
            );
            if is_dark {
                gpui_component::highlighter::HighlightTheme::default_dark()
            } else {
                gpui_component::highlighter::HighlightTheme::default_light()
            }
        }
    };

    let mut guard = cache.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((_, cached)) = guard.iter().find(|(k, _)| *k == key) {
        return std::sync::Arc::clone(cached);
    }
    if guard.len() >= CACHE_CAPACITY {
        guard.remove(0);
    }
    guard.push((key, std::sync::Arc::clone(&built)));
    built
}

pub(super) fn markdown_style(ui_font_size: Option<f32>, word_wrap: bool) -> gpui_component::text::TextViewStyle {
    let base_size = ui_font_size.unwrap_or(14.0);
    let mut style = gpui_component::text::TextViewStyle::default();
    style.heading_base_font_size = px(base_size);
    style.highlight_theme = github_syntax_theme();
    style.table = {
        let mut s = gpui::StyleRefinement::default()
            .border_1()
            .border_color(theme::border())
            .rounded_lg();
        s.overflow.x = Some(gpui::Overflow::Scroll);
        s
    };
    // Fenced code blocks: a solid dark card (header row with language label +
    // copy button, divider, then the code body) so they read as a distinct
    // block over the flat #101010 field instead of blending into body text.
    let mut cb = gpui::StyleRefinement::default()
        .bg(theme::input_bg())
        .border_1()
        .border_color(theme::border())
        .rounded_lg();
    if !word_wrap {
        cb.overflow.x = Some(gpui::Overflow::Scroll);
    }
    style.code_block = cb;
    // Chat token styling is split across five foreground-only categories:
    // `@mention` (`hadron-mention:`), `/command` (`hadron-cmd:`), and `file://` links are
    // painted without background by `ChatTokenPlugin`, `https://` links use `theme::link()`,
    // and inline code uses `style.inline_code` (`theme::accent()` on `theme::bg_elevated()`).
    style.inline_code = gpui::HighlightStyle {
        color: Some(theme::accent().into()),
        background_color: Some(theme::bg_elevated().into()),
        ..Default::default()
    };
    style
}

/// A glass card for the Session panels, matching the chat/roster panels.
pub(super) fn session_card() -> gpui::Div {
    v_flex()
        .p_3()
        .gap_2()
        .rounded_lg()
        .bg(theme::glass_surface())
        .border_1()
        .border_color(theme::glass_highlight())
}

/// A slim horizontal progress meter: a recessed track with a `fill`-coloured bar at
/// `frac` (0..=1) of the width. Pure divs — no chart, no per-frame cost. Shared by the
/// chat stats cards and the info panel's context gauge so they read identically.
pub(super) fn progress_meter(frac: f32, fill: impl Into<gpui::Fill>) -> impl IntoElement {
    div()
        .w_full()
        .h(px(4.0))
        .rounded_full()
        .bg(theme::bg_surface_raised())
        .overflow_hidden()
        .child(
            div()
                .h_full()
                .w(gpui::relative(frac.clamp(0.0, 1.0)))
                .rounded_full()
                .bg(fill),
        )
}

/// Shared single-line height reserved for compact pill badges (`text_xs` + `py_0p5` +
/// `border_1`) so tiles and rows with badges match the exact height of badge-less peers.
pub(super) const STAT_BADGE_SLOT_HEIGHT: gpui::Rems = gpui::rems(1.625);

/// A KPI tile: a big value over a small label, for the session totals row.
pub(super) fn stat_tile(label: &str, value: String, accent: gpui::Rgba) -> gpui::Div {
    stat_tile_with_note(label, value, accent, None, None)
}

/// A KPI tile with an optional status note/badge and tooltip info.
///
/// Always reserves a fixed single-line badge slot ([`STAT_BADGE_SLOT_HEIGHT`]) and keeps
/// value, badge, and label on single lines so every tile in a KPI grid renders at the
/// exact same height whether or not a badge is present.
pub(super) fn stat_tile_with_note(
    label: &str,
    value: String,
    accent: gpui::Rgba,
    badge: Option<&str>,
    tooltip_text: Option<&str>,
) -> gpui::Div {
    let tile_sel = label.to_string();
    let val_sel = label.to_string();
    let label_sel = label.to_string();

    let badge_slot = if let Some(badge) = badge {
        let badge_id = SharedString::from(format!("stat-badge-{}", label));
        let badge_str = badge.to_string();
        let tt_str = tooltip_text.unwrap_or(badge).to_string();
        let badge_sel = label.to_string();
        h_flex()
            .w_full()
            .min_w_0()
            .h(STAT_BADGE_SLOT_HEIGHT)
            .items_center()
            .child(
                div()
                    .id(badge_id)
                    .max_w_full()
                    .min_w_0()
                    .truncate()
                    .px_1p5()
                    .py_0p5()
                    .rounded_full()
                    .bg(theme::warning().opacity(0.2))
                    .border_1()
                    .border_color(theme::warning().opacity(0.4))
                    .text_xs()
                    .font_weight(gpui::FontWeight::BOLD)
                    .text_color(theme::warning())
                    .when(cfg!(test), |this| {
                        this.debug_selector(move || format!("stat-tile-badge-{badge_sel}"))
                    })
                    .child(badge_str)
                    .tooltip(move |window, cx| {
                        Tooltip::new(SharedString::from(tt_str.clone())).build(window, cx)
                    }),
            )
    } else {
        h_flex().w_full().min_w_0().h(STAT_BADGE_SLOT_HEIGHT)
    };

    v_flex()
        .flex_1()
        .min_w_0()
        .gap_1()
        .p_3()
        .rounded_lg()
        .bg(theme::glass_card())
        .border_1()
        .border_color(theme::hairline_border())
        .when(cfg!(test), |this| {
            this.debug_selector(move || format!("stat-tile-{tile_sel}"))
        })
        .child(
            div()
                .w_full()
                .min_w_0()
                .truncate()
                .text_lg()
                .font_weight(gpui::FontWeight::BOLD)
                .text_color(accent)
                .when(cfg!(test), |this| {
                    this.debug_selector(move || format!("stat-tile-value-{val_sel}"))
                })
                .child(value),
        )
        .child(badge_slot)
        .child(
            div()
                .w_full()
                .min_w_0()
                .truncate()
                .text_xs()
                .font_weight(gpui::FontWeight::MEDIUM)
                .text_color(theme::text_muted())
                .when(cfg!(test), |this| {
                    this.debug_selector(move || format!("stat-tile-label-{label_sel}"))
                })
                .child(label.to_string()),
        )
}

/// Shared Swarm Orchestrator icon badge (`IconName::Network`) used in Roster and Process Manager.
pub(super) fn orchestrator_badge(id: impl Into<SharedString>) -> impl IntoElement {
    h_flex()
        .id(id.into())
        .items_center()
        .justify_center()
        .px_1()
        .py_0p5()
        .rounded_md()
        .bg(theme::accent().opacity(0.12))
        .border_1()
        .border_color(theme::accent().opacity(0.35))
        .text_color(theme::accent())
        .child(Icon::new(IconName::Network).xsmall())
        .tooltip(|window, cx| {
            Tooltip::new(
                "Swarm Orchestrator (leads research, planning, dispatch, and escalation)",
            )
            .build(window, cx)
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_github_syntax_theme_loads_correctly() {
        let _guard = theme::lock_obsidian_theme();
        let theme = github_syntax_theme();
        assert_eq!(theme.name, "GitHub Dark (Custom)");
        assert_eq!(theme.appearance, gpui_component::ThemeMode::Dark);
        assert!(theme.style.syntax.function.is_some());
        assert!(theme.style.syntax.keyword.is_some());
        assert!(theme.style.syntax.string.is_some());
        assert!(theme.style.syntax.type_.is_some());
    }

    #[test]
    fn test_rust_syntax_highlighting_with_github_theme() {
        let _guard = theme::lock_obsidian_theme();
        use gpui_component::highlighter::SyntaxHighlighter;
        use gpui_component::input::Rope;
        let theme = github_syntax_theme();
        let code = "pub fn main() {\n    // just tesinting\n}";
        let mut highlighter = SyntaxHighlighter::new("rust");
        let rope = Rope::from_str(code);
        highlighter.update(None, &rope, None);
        let styles = highlighter.styles(&(0..code.len()), theme.as_ref());
        assert!(!styles.is_empty(), "Highlighter should return parsed token styles for Rust");

        let kw_style = theme.style("keyword").unwrap();
        let fn_style = theme.style("function").unwrap();
        let comment_style = theme.style("comment").unwrap();

        assert_eq!(kw_style.color, Some(gpui::Hsla::from(rgb(0xf97583))));
        assert_eq!(fn_style.color, Some(gpui::Hsla::from(rgb(0xb392f0))));
        assert_eq!(comment_style.color, Some(gpui::Hsla::from(rgb(0x7e888c))));

        // Verify that styles generated for the code block match the expected token spans
        // `pub` at 0..3 -> keyword
        let pub_span = styles.iter().find(|(range, _)| range.start == 0 && range.end == 3);
        assert!(pub_span.is_some(), "Expected style span for 'pub'");
        assert_eq!(pub_span.unwrap().1.color, kw_style.color);

        // `main` at 7..11 -> function
        let main_span = styles.iter().find(|(range, _)| range.start == 7 && range.end == 11);
        assert!(main_span.is_some(), "Expected style span for 'main'");
        assert_eq!(main_span.unwrap().1.color, fn_style.color);

        // `// just tesinting` -> comment
        let comment_span = styles.iter().find(|(range, _)| range.start >= 18 && range.end <= 37);
        assert!(comment_span.is_some(), "Expected style span for comment");
        assert_eq!(comment_span.unwrap().1.color, comment_style.color);
    }

    #[test]
    fn test_github_syntax_theme_adapts_to_daylight_polarity() {
        let _guard = theme::lock_obsidian_theme();

        // Dark Obsidian defaults.
        let dark = github_syntax_theme();
        assert_eq!(dark.appearance, gpui_component::ThemeMode::Dark);
        assert_eq!(dark.name, "GitHub Dark (Custom)");

        // Switch to Daylight preset: polarity flips to Light and tokens resolve to Daylight ink.
        theme::set_active_preset(crate::config::ThemePreset::Daylight);
        let light = github_syntax_theme();
        assert_eq!(light.appearance, gpui_component::ThemeMode::Light);
        assert_eq!(light.name, "GitHub Light (Custom)");
        assert_eq!(
            light.style("keyword").unwrap().color,
            Some(gpui::Hsla::from(theme::syntax_keyword()))
        );
        assert_eq!(
            light.style("string").unwrap().color,
            Some(gpui::Hsla::from(theme::syntax_string()))
        );
        assert_eq!(
            light.style("string.regex").unwrap().color,
            Some(gpui::Hsla::from(theme::syntax_string()))
        );
        assert_eq!(
            light.style("embedded").unwrap().color,
            Some(gpui::Hsla::from(theme::text()))
        );
        assert_eq!(
            light.style("link_text").unwrap().color,
            Some(gpui::Hsla::from(theme::info()))
        );
        assert_eq!(
            light.style("predictive").unwrap().color,
            Some(gpui::Hsla::from(theme::text_muted()))
        );
        assert_ne!(
            light.style("keyword").unwrap().color,
            dark.style("keyword").unwrap().color
        );
    }

    #[test]
    fn test_github_syntax_theme_reuses_arc_for_unchanged_tokens() {
        let _guard = theme::lock_obsidian_theme();

        let first = github_syntax_theme();
        let second = github_syntax_theme();
        assert!(
            std::sync::Arc::ptr_eq(&first, &second),
            "github_syntax_theme must return the same Arc when tokens are unchanged so gpui-component's shared_code_block_highlighter cache hits"
        );

        theme::set_active_preset(crate::config::ThemePreset::Daylight);
        let light_first = github_syntax_theme();
        let light_second = github_syntax_theme();
        assert!(!std::sync::Arc::ptr_eq(&first, &light_first));
        assert!(
            std::sync::Arc::ptr_eq(&light_first, &light_second),
            "Daylight syntax theme must also reuse its cached Arc"
        );

        theme::set_active_preset(crate::config::ThemePreset::Obsidian);
        let back_to_dark = github_syntax_theme();
        assert!(std::sync::Arc::ptr_eq(&first, &back_to_dark));
    }

    #[test]
    fn test_mode_tokens() {
        assert_eq!(mode_color(Mode::Write), gpui::Hsla::from(theme::info()));
        assert_eq!(mode_color(Mode::Bypass), gpui::Hsla::from(theme::warning()));
    }

    #[test]
    fn markdown_style_heading_base_font_size_matches_preference() {
        let default_style = markdown_style(None, false);
        assert_eq!(default_style.heading_base_font_size, px(14.0));
        assert_eq!(default_style.highlight_theme.name, "GitHub Dark (Custom)");

        let custom_style = markdown_style(Some(18.0), true);
        assert_eq!(custom_style.heading_base_font_size, px(18.0));
        assert_eq!(custom_style.highlight_theme.name, "GitHub Dark (Custom)");

        // Inline code (and the `@mention`s / `/command`s rewritten to it) paints in the active accent colour on bg_elevated.
        assert_eq!(default_style.inline_code.color, Some(gpui::Hsla::from(theme::accent())));
        assert_eq!(default_style.inline_code.background_color, Some(gpui::Hsla::from(theme::bg_elevated())));
    }

    #[test]
    fn format_num_is_human_readable_with_trimmed_units() {
        assert_eq!(format_num(0), "0");
        assert_eq!(format_num(999), "999");
        assert_eq!(format_num(50_558), "50.6k");
        assert_eq!(format_num(1_000), "1k"); // trailing .0 trimmed
        assert_eq!(format_num(1_200_000), "1.2m");
        assert_eq!(format_num(2_000_000), "2m"); // not "2.0m"
        assert_eq!(format_num(503_937), "503.9k");
        assert_eq!(format_num(5_400_000_000u64), "5.4b");
    }

    /// `mode_tag` used to early-return an empty element for any quark running the
    /// global-default mode (`is_override == false`), so "a mode tag next to each
    /// Quark" wasn't actually true — only overridden quarks showed one. The render
    /// decision isn't directly introspectable on an `AnyElement`, so this asserts
    /// the pure style selector behind it: BOTH branches must select a real style
    /// (neither is "nothing"), and override vs. inherited must land on opposite
    /// styles per the function's own doc comment (override = solid, inherited =
    /// outline).
    #[test]
    fn mode_tag_label_is_default_only_when_inherited() {
        // No per-quark override → the grey "Default" chip.
        assert_eq!(mode_tag_label(Mode::Auto, true), "Default");
        assert_eq!(mode_tag_label(Mode::Bypass, true), "Default");
        // An override (and the global chip, which passes is_default=false) → the real mode.
        assert_eq!(mode_tag_label(Mode::Auto, false), "AUTO");
        assert_eq!(mode_tag_label(Mode::Ask, false), "ASK");
        assert_eq!(mode_tag_label(Mode::Bypass, false), "BYPASS");
    }

    /// One click on a small roster chip used to take a quark from `Auto` straight
    /// to `Bypass` — full unattended tool access, no confirm and no undo, from a
    /// stray click on a chip the size of a word. The cycle now stops at `Auto`;
    /// escalating INTO `Bypass` needs a deliberate path (the Settings picker's
    /// `set_quark_mode`, or `/mode bypass @quark`). De-escalating OUT of it by
    /// clicking stays, because that direction is always safe.
    #[test]
    fn the_click_cycle_never_escalates_into_bypass() {
        assert_eq!(next_mode(Mode::Ask), Mode::Write);
        assert_eq!(next_mode(Mode::Write), Mode::Auto);
        assert_eq!(next_mode(Mode::Auto), Mode::Ask, "must NOT reach Bypass");
        assert_eq!(next_mode(Mode::Bypass), Mode::Ask, "but clicking out still works");
    }

    /// The per-quark clamp above was shared with the GLOBAL chip, so `Bypass` fell out
    /// of the global ladder entirely: the chip and `F6` cycled Ask → Write → Auto → Ask
    /// and there was no way back into `Bypass` short of typing `/mode bypass`, while
    /// `README.md` documented `F6` as cycling all four. The global ladder must be
    /// complete and must close the loop.
    #[test]
    fn the_global_cycle_does_reach_bypass() {
        assert_eq!(next_global_mode(Mode::Ask), Mode::Write);
        assert_eq!(next_global_mode(Mode::Write), Mode::Auto);
        assert_eq!(next_global_mode(Mode::Auto), Mode::Bypass, "MUST reach Bypass");
        assert_eq!(next_global_mode(Mode::Bypass), Mode::Ask, "and wrap back round");
    }

    #[test]
    fn sandbox_tag_label_and_cycling() {
        assert_eq!(sandbox_tag_label(SandboxMode::WorktreeOnly), "SANDBOX: ON");
        assert_eq!(sandbox_tag_label(SandboxMode::Strict), "SANDBOX: STRICT");
        assert_eq!(sandbox_tag_label(SandboxMode::Off), "SANDBOX: OFF");

        assert_eq!(next_sandbox_mode(SandboxMode::WorktreeOnly), SandboxMode::Strict);
        assert_eq!(next_sandbox_mode(SandboxMode::Strict), SandboxMode::Off);
        assert_eq!(next_sandbox_mode(SandboxMode::Off), SandboxMode::WorktreeOnly);

        assert!(!sandbox_hint(SandboxMode::WorktreeOnly).is_empty());
        assert!(!sandbox_hint(SandboxMode::Strict).is_empty());
        assert!(!sandbox_hint(SandboxMode::Off).is_empty());
    }

    #[test]
    fn presence_state_overrides_to_excited_when_active_live_activity() {
        // Base case: no activity -> keep state
        assert_eq!(
            effective_presence_state(QuarkState::Ground, true, true, false),
            QuarkState::Ground
        );
        // Active activity, adopted, and enabled -> override to Excited
        assert_eq!(
            effective_presence_state(QuarkState::Ground, true, true, true),
            QuarkState::Excited
        );
        // Active activity but not adopted -> keep base state
        assert_eq!(
            effective_presence_state(QuarkState::Ground, false, true, true),
            QuarkState::Ground
        );
        // Active activity but not enabled -> keep base state
        assert_eq!(
            effective_presence_state(QuarkState::Ground, true, false, true),
            QuarkState::Ground
        );
    }

    fn roster_row_fixture(id: &str, state: QuarkState, adopted: bool, enabled: bool) -> RosterRow {
        RosterRow {
            id: id.to_string(),
            display_name: None,
            state,
            mode: hadron_lattice::Mode::Ask,
            mode_is_override: false,
            vendor: "anthropic".to_string(),
            model: "claude".to_string(),
            flavor: None,
            transport: hadron_lattice::Transport::Acp,
            effort: None,
            enabled,
            adopted,
            tokens: 0,
            unknown_turns: 0,
        }
    }

    /// One row per mid-turn quark, not just the first: an ACP seat with fresh live
    /// detail, a CLI seat with no detail but an excited field state, an idle seat,
    /// and a not-adopted seat all coexist on one roster — only the first two should
    /// surface, each with its own label/detail.
    #[test]
    fn active_quarks_lists_every_quark_mid_turn_not_just_the_first() {
        let roster = vec![
            roster_row_fixture("acp-claude", QuarkState::Ground, true, true),
            roster_row_fixture("cli-agy", QuarkState::Excited, true, true),
            roster_row_fixture("acp-claude-2", QuarkState::Ground, true, true),
            roster_row_fixture("acp-codex", QuarkState::Excited, false, true),
        ];

        let now = chrono::Utc::now();
        let rich = active_quarks_rich(&roster, |id| match id {
            "acp-claude" => Some(hadron_lattice::live::Activity::new(
                hadron_lattice::QuarkId::new("acp-claude"),
                hadron_lattice::live::Doing::Working,
                "Terminal",
            )),
            _ => None,
        }, now);

        assert_eq!(rich.len(), 2);
        assert_eq!(rich[0].quark_id, "acp-claude");
        assert_eq!(rich[0].doing, hadron_lattice::live::Doing::Working);
        assert_eq!(rich[0].detail, "Terminal");
        assert_eq!(rich[1].quark_id, "cli-agy");
        assert_eq!(rich[1].doing, hadron_lattice::live::Doing::Working);
    }

    #[test]
    fn test_gluon_and_gate_live_capsules() {
        let started = chrono::Utc::now() - chrono::Duration::seconds(15);
        let gate_act = hadron_lattice::Activity::gating(
            hadron_lattice::QuarkId::new("cli-agy"),
            "running test suite · quark/cli-agy/01M",
            started,
        );
        assert_eq!(gate_act.doing, hadron_lattice::live::Doing::Gating);
        assert_eq!(gate_act.detail, "running test suite · quark/cli-agy/01M");
        assert!(gate_act.started.is_some());

        let elapsed = gate_act.started.map(|st| (chrono::Utc::now() - st).num_seconds().max(0) as u64);
        let (detail, is_long_wait) =
            format_gate_capsule_detail(gate_act.quark.as_str(), &gate_act.detail, elapsed);
        let cap = QuarkLiveCapsule {
            quark_id: "gluon".to_string(),
            doing: hadron_lattice::live::Doing::Gating,
            detail,
            elapsed_secs: elapsed,
            is_long_wait,
        };
        assert_eq!(cap.quark_id, "gluon");
        assert_eq!(cap.doing, hadron_lattice::live::Doing::Gating);
        assert!(cap.elapsed_secs.unwrap_or(0) >= 15);
        assert!(!cap.is_long_wait);
    }

    #[test]
    fn test_format_gate_capsule_detail_surfaces_quark_and_warns_on_long_waits() {
        // Normal gating with quark already in branch token: no redundant prefix, no warning.
        let (detail, warn) = format_gate_capsule_detail(
            "cli-agy",
            "running test suite · quark/cli-agy/01M",
            Some(90),
        );
        assert_eq!(detail, "running test suite · quark/cli-agy/01M");
        assert!(!warn);

        // Quark missing from detail (and partial substring "agy" must not suppress "@agy"):
        let (detail, warn) =
            format_gate_capsule_detail("agy", "running test suite · quark/cli-agy/01M", Some(45));
        assert_eq!(detail, "@agy · running test suite · quark/cli-agy/01M");
        assert!(!warn);

        // Blank detail falls back to merging `<quark>`.
        let (detail, warn) = format_gate_capsule_detail("acp-agy", "  ", Some(10));
        assert_eq!(detail, "merging `acp-agy`");
        assert!(!warn);

        // Queued boundary: 180s normal, 181s warns.
        let (detail, warn) = format_gate_capsule_detail(
            "cli-agy",
            "queued for merge gate · quark/cli-agy/01M",
            Some(GATE_QUEUED_WARN_SECS),
        );
        assert!(!warn);
        assert!(!detail.contains("check /gate-status"));

        let (detail, warn) = format_gate_capsule_detail(
            "cli-agy",
            "queued for merge gate · quark/cli-agy/01M",
            Some(GATE_QUEUED_WARN_SECS + 30),
        );
        assert!(warn);
        assert_eq!(
            detail,
            "queued for merge gate · quark/cli-agy/01M · queued 3m30s — check /gate-status"
        );

        // Active gating boundary: 900s normal, 901s warns.
        let (_, warn_at_limit) = format_gate_capsule_detail(
            "cli-agy",
            "running test suite · quark/cli-agy/01M",
            Some(GATE_ACTIVE_WARN_SECS),
        );
        assert!(!warn_at_limit);

        let (detail, warn_over) = format_gate_capsule_detail(
            "cli-agy",
            "running test suite · quark/cli-agy/01M",
            Some(GATE_ACTIVE_WARN_SECS + 60),
        );
        assert!(warn_over);
        assert_eq!(
            detail,
            "running test suite · quark/cli-agy/01M · gating 16m — check /gate-status"
        );

        // UTF-8 safety with multi-byte characters.
        let (detail, warn) =
            format_gate_capsule_detail("cli-agy", "queued for merge gate · éàü日本語", Some(200));
        assert!(warn);
        assert!(detail.starts_with("@cli-agy · queued for merge gate · éàü日本語"));
    }

    #[test]
    fn test_active_quarks_rich_with_tasks_replaces_working_placeholder_and_humanizes_tools() {
        assert_eq!(
            humanize_activity_detail("run_command: cargo test --workspace"),
            "$ cargo test --workspace"
        );
        assert_eq!(humanize_activity_detail("read_file: chat.rs"), "read chat.rs");
        assert_eq!(humanize_activity_detail("edit_file: roster.rs"), "edit roster.rs");

        let now = chrono::Utc::now();
        let asked_at = now - chrono::Duration::seconds(42);
        let roster = vec![roster_row_fixture("cli-agy", QuarkState::Excited, true, true)];
        let tasks = vec![crate::model::SwarmTask {
            to: "cli-agy".to_string(),
            from: "human".to_string(),
            title: "Task 1: Upgrade live activity".to_string(),
            body: "Task 1: Upgrade live activity".to_string(),
            state: crate::model::tasks::TaskState::Working,
            asked_at,
            done_at: None,
        }];
        let rich = active_quarks_rich_with_tasks(&roster, &tasks, |_| None, now);
        assert_eq!(rich.len(), 1);
        assert_eq!(rich[0].detail, "Task 1: Upgrade live activity");
        assert!(rich[0].elapsed_secs.unwrap_or(0) >= 42);

        // When a live activity appears later in the turn (e.g. 12s after asked_at),
        // elapsed_secs stays anchored to asked_at (42s) instead of jumping backwards to 30s.
        let mut later_act = hadron_lattice::live::Activity::new(
            hadron_lattice::QuarkId::new("cli-agy"),
            hadron_lattice::live::Doing::Thinking,
            "First line of thought\nSecond line of thought\nThird line",
        );
        later_act.started = Some(now - chrono::Duration::seconds(30));
        let rich_live = active_quarks_rich_with_tasks(
            &roster,
            &tasks,
            |_| Some(later_act.clone()),
            now,
        );
        assert_eq!(rich_live.len(), 1);
        assert_eq!(rich_live[0].elapsed_secs, Some(42));
        assert!(!rich_live[0].detail.contains('\n'));
        assert_eq!(
            rich_live[0].detail,
            "First line of thought Second line of thought Third line"
        );
    }

    /// **The double-dialog bug.** Cancelling gpui's picker used to be indistinguishable
    /// from having no picker at all, so Cancel immediately opened a second folder browser
    /// the human had to cancel again (reported live against "Open Workspace"). Only
    /// `NoPicker` may fall through to the subprocess fallback.
    #[test]
    fn a_cancelled_picker_is_not_a_missing_picker() {
        use std::path::PathBuf;

        assert_eq!(classify_pick(None), Picked::NoPicker, "no answer ⇒ try the fallback");
        assert_eq!(classify_pick(Some(None)), Picked::Cancelled, "the human said no");
        assert_eq!(
            classify_pick(Some(Some(vec![]))),
            Picked::Cancelled,
            "an empty selection is a cancel, not a missing picker"
        );
        assert_eq!(
            classify_pick(Some(Some(vec![PathBuf::from("/home/user/dev")]))),
            Picked::Path("/home/user/dev".to_string())
        );
    }

    #[test]
    fn test_log_row_constructs_expanded_and_compact() {
        let msg = MessageRow {
            from: "acp-claude".to_string(),
            to: Some("cli-agy".to_string()),
            body: "blocked".to_string(),
            kind_label: "status",
            usage: None,
            ts: chrono::Utc::now(),
            legacy_used_tokens: None,
            turn: None,
            severity: None,
            receipt: None,
        };
        let font = gpui::SharedString::from("monospace");
        let from_id = ResolvedIdentity {
            name: "Claude".to_string(),
            color: gpui::hsla(0.0, 0.0, 0.0, 1.0),
            image: None,
        };
        let to_id = ResolvedIdentity {
            name: "AGY".to_string(),
            color: gpui::hsla(0.5, 0.5, 0.5, 1.0),
            image: None,
        };
        let _compact = log_row(0, &msg, false, &from_id, Some(&to_id), &msg.body, chrono::Utc, &font);
        let _expanded = log_row(0, &msg, true, &from_id, Some(&to_id), &msg.body, chrono::Utc, &font);
    }
}

#[cfg(test)]
pub(super) use draft_tests::{prod_code_only, prod_code_with_strings};
#[cfg(test)]
pub(crate) use draft_tests::strip_comments_and_string_literals;

#[cfg(test)]
mod draft_tests {
    use super::*;
    use hadron_lattice::live::Activity;
    use hadron_lattice::{Doing, QuarkId};

    fn row(id: &str) -> RosterRow {
        RosterRow {
            id: id.to_string(),
            display_name: None,
            state: QuarkState::Excited,
            mode: hadron_lattice::Mode::Ask,
            mode_is_override: false,
            vendor: "anthropic".to_string(),
            model: "claude-opus-5".to_string(),
            flavor: Some(hadron_lattice::Flavor::Worker),
            transport: hadron_lattice::Transport::Acp,
            effort: None,
            enabled: true,
            adopted: true,
            tokens: 0,
            unknown_turns: 0,
        }
    }

    /// **Chat draft vs. live card split.** A streaming reply becomes a chat draft; a thought,
    /// a tool call and a plan step stay in the Live card and produce no draft at all.
    /// `Activity::full` is what separates them, and only `Activity::speaking` sets it.
    #[test]
    fn only_a_speaking_activity_becomes_a_chat_draft() {
        let roster = vec![row("opus")];
        let speaking = |_: &str| Some(Activity::speaking(QuarkId::new("opus"), "Half a sentence"));
        assert_eq!(
            streaming_drafts(&roster, speaking),
            vec![("opus".to_string(), "Half a sentence".to_string())]
        );

        for doing in [Doing::Thinking, Doing::Working, Doing::Planning] {
            let tool = |_: &str| Some(Activity::new(QuarkId::new("opus"), doing, "Editing engine.rs"));
            assert!(
                streaming_drafts(&roster, tool).is_empty(),
                "{doing:?} belongs in the Live card, not the chat"
            );
        }
    }

    /// The Live card and the chat draft read the SAME file and must not both print the
    /// message: a speaking activity carries an empty `detail`, so the card falls back
    /// to the `speaking` label while the text goes to the bubble.
    #[test]
    fn the_live_card_shows_the_label_not_the_streaming_text() {
        let roster = vec![row("opus")];
        let speaking = |_: &str| Some(Activity::speaking(QuarkId::new("opus"), "Half a sentence"));
        let rich = active_quarks_rich(&roster, speaking, chrono::Utc::now());
        assert_eq!(rich.len(), 1);
        assert_eq!(rich[0].quark_id, "opus");
        assert_eq!(rich[0].doing, hadron_lattice::live::Doing::Speaking);
        assert_eq!(rich[0].detail, "speaking");
    }

    /// The bubble is pinned above the input, so an unbounded reply would push the
    /// message box off the window. Cut to the TAIL — text arrives at the end — and cut
    /// on a character boundary, never a byte one (`Char Boundary Safety`).
    #[test]
    fn a_long_draft_is_cut_to_its_tail_on_a_character_boundary() {
        let roster = vec![row("opus")];
        let body = "🚀".repeat(DRAFT_TAIL_CHARS * 2);
        let long = move |_: &str| Some(Activity::speaking(QuarkId::new("opus"), &body));
        let (_, text) = streaming_drafts(&roster, long).pop().expect("one draft");
        assert_eq!(text.chars().count(), DRAFT_TAIL_CHARS + 1, "the tail plus its ellipsis");
        assert!(text.starts_with('…'), "the cut is marked: {}", &text[..8]);
        assert!(text.ends_with('🚀'), "the END is what is kept");
    }

    /// An agent that has emitted only whitespace has said nothing yet — an empty
    /// bordered card flashing above the input is worse than no card.
    #[test]
    fn a_blank_draft_renders_nothing() {
        let roster = vec![row("opus")];
        let blank = |_: &str| Some(Activity::speaking(QuarkId::new("opus"), "  \n\n "));
        assert!(streaming_drafts(&roster, blank).is_empty());
    }

    #[test]
    fn window_control_area_for_id_maps_min_max_and_close() {
        assert_eq!(window_control_area_for_id("min"), WindowControlArea::Min);
        assert_eq!(window_control_area_for_id("max"), WindowControlArea::Max);
        assert_eq!(window_control_area_for_id("close"), WindowControlArea::Close);
    }

    #[test]
    fn rename_menu_label_surfaces_live_session_name_or_default() {
        use hadron_lattice::{Actor, Event, Kind};

        assert_eq!(rename_menu_label(&[]), "Rename Session");

        let inferred_events = vec![Event::new(
            Actor::Human,
            None,
            Kind::Message {
                body: "@orchestrator Fix session archive naming in app menu".to_string(),
            },
        )];
        assert_eq!(
            rename_menu_label(&inferred_events),
            "Rename \"Fix session archive naming in…\""
        );

        let explicit_events = vec![Event::new(
            Actor::Human,
            None,
            Kind::SessionName {
                name: "Router Fix".to_string(),
            },
        )];
        assert_eq!(
            rename_menu_label(&explicit_events),
            "Rename \"Router Fix\""
        );
    }

    #[test]
    fn app_menu_labels_omit_trailing_ellipsis() {
        use crate::app::UpdateState;

        let states = [
            UpdateState::Idle,
            UpdateState::Checking,
            UpdateState::UpToDate,
            UpdateState::Available {
                version: "0.33.93".to_string(),
                commit: None,
            },
            UpdateState::PendingBuild {
                version: "0.33.93".to_string(),
            },
            UpdateState::Installing {
                version: "0.33.93".to_string(),
            },
            UpdateState::Installed {
                version: "0.33.93".to_string(),
            },
            UpdateState::Failed("net".to_string()),
        ];

        for state in &states {
            let label = update_menu_label(state);
            assert!(
                !label.ends_with('…') && !label.ends_with("..."),
                "update menu label must not end with ellipsis: {label}"
            );
        }
        assert_eq!(update_menu_label(&UpdateState::Idle), "Check for Updates");
        assert_eq!(
            update_menu_label(&UpdateState::Available {
                version: "0.33.93".to_string(),
                commit: None,
            }),
            "Update to v0.33.93"
        );

        let src = include_str!("widgets.rs");
        let start = src.find("fn app_menu_dropdown(").expect("app_menu_dropdown exists");
        let end = src[start..]
            .find("pub(super) fn window_control_area_for_id(")
            .expect("window_control_area_for_id follows app_menu_dropdown");
        let body = &src[start..start + end];
        assert!(
            !body.contains("Settings…")
                && !body.contains("Open Workspace…")
                && !body.contains("Check for Updates…"),
            "app_menu_dropdown must not contain trailing ellipsis dots"
        );
    }

    #[test]
    fn chrome_modernisation_ssot_capsule_tabs_and_surfaces_stay_wired() {
        let chat = include_str!("render/chat.rs");
        let roster = include_str!("render/roster.rs");
        let terminal = include_str!("render/terminal.rs");
        let git_owned = [
            include_str!("render/git/mod.rs"),
            include_str!("render/git/graph.rs"),
            include_str!("render/git/diff.rs"),
            include_str!("render/git/remote.rs"),
        ]
        .join("\n");
        let git = git_owned.as_str();
        let stats_owned = [
            include_str!("render/stats/mod.rs"),
            include_str!("render/stats/eval.rs"),
        ]
        .join("\n");
        let stats = stats_owned.as_str();
        let selector = include_str!("render/selector.rs");
        let overlay = include_str!("settings/overlay.rs");
        let providers = include_str!("settings/providers.rs");

        for (name, src) in [
            ("chat", chat),
            ("roster", roster),
            ("terminal", terminal),
            ("git", git),
            ("stats", stats),
            ("providers", providers),
        ] {
            assert!(
                src.contains("capsule_tab_bar(") && src.contains("capsule_tab_pill("),
                "{name} must route capsule tabs through SSOT widgets::capsule_tab_bar/pill"
            );
        }

        // Rail header alignment parity (px_3().py_2()) across chat, roster, and inspector.
        assert!(roster.contains(".id(\"roster-header\")"));
        assert!(roster.contains(".px_3()\n            .py_2()"));
        assert!(terminal.contains(".id(\"inspector-header\")"));
        assert!(terminal.contains(".px_3()\n            .py_2()"));

        // Live speaking/active cards keep 100px height cap on glass_card + hairline_border.
        assert!(chat.contains(".id(\"live-cards-list\")"));
        assert!(chat.contains(".max_h(px(100.0))\n                .overflow_y_scroll()\n                .rounded_lg()\n                .bg(theme::glass_card())\n                .border_1()\n                .border_color(theme::hairline_border())"));

        // Project selector paints root on canvas_base().
        assert!(selector.contains(".bg(theme::canvas_base())"));

        // Settings nav row uses bg_elevated() + stable 1px border geometry.
        assert!(overlay.contains("theme::bg_elevated()"));
        assert!(overlay.contains("gpui::transparent_black()"));
    }

    #[test]
    fn round2_inspector_modernisation_ssot_pills_chips_empty_states_and_icons_stay_wired() {
        let artifacts = include_str!("render/artifacts.rs");
        let gate_explorer = include_str!("render/gate_explorer.rs");
        let git_owned = [
            include_str!("render/git/mod.rs"),
            include_str!("render/git/graph.rs"),
            include_str!("render/git/diff.rs"),
            include_str!("render/git/remote.rs"),
        ]
        .join("\n");
        let git = git_owned.as_str();
        let terminal = include_str!("render/terminal.rs");
        let diff_inspector = include_str!("render/diff_inspector.rs");
        let dag_visualizer = include_str!("render/dag_visualizer.rs");
        let overlays = include_str!("render/overlays.rs");

        // Filter pills unified through SSOT widgets::filter_pill.
        for (name, src) in [
            ("artifacts", artifacts),
            ("gate_explorer", gate_explorer),
        ] {
            assert!(
                src.contains("filter_pill("),
                "{name} must route filter pills through SSOT widgets::filter_pill"
            );
        }

        // Refresh and action chips unified through SSOT widgets::chip_button.
        for (name, src) in [
            ("artifacts", artifacts),
            ("gate_explorer", gate_explorer),
            ("git", git),
            ("terminal", terminal),
            ("diff_inspector", diff_inspector),
        ] {
            assert!(
                src.contains("chip_button("),
                "{name} must route action/refresh chips through SSOT widgets::chip_button"
            );
        }

        // Empty states unified through SSOT widgets::empty_state.
        for (name, src) in [
            ("artifacts", artifacts),
            ("gate_explorer", gate_explorer),
            ("diff_inspector", diff_inspector),
            ("git", git),
        ] {
            assert!(
                src.contains("empty_state("),
                "{name} must route empty states through SSOT widgets::empty_state"
            );
        }

        // Raw warning and refresh glyphs replaced with vector Icons.
        for (name, src) in [
            ("overlays", overlays),
            ("git", git),
            ("terminal", terminal),
        ] {
            assert!(
                !src.contains('⚠') && !src.contains('↻'),
                "{name} must use vector Icon primitives instead of raw ⚠ / ↻ glyphs"
            );
        }

        // Remaining inspector & overlay surfaces upgraded to glass_card() + hairline_border().
        for (name, src) in [
            ("diff_inspector", diff_inspector),
            ("dag_visualizer", dag_visualizer),
            ("gate_explorer", gate_explorer),
            ("artifacts", artifacts),
            ("overlays", overlays),
            ("terminal", terminal),
        ] {
            assert!(
                src.contains("theme::glass_card()") && src.contains("theme::hairline_border()"),
                "{name} must use glass_card() and hairline_border()"
            );
        }
    }

    #[test]
    fn visualiser_evolution_ssot_widgets_palettes_scrollbars_and_icons_stay_wired() {
        let prod_only = |src: &'static str| src.split("\n#[cfg(test)]\nmod tests").next().unwrap_or(src);

        let visualizer = prod_only(include_str!("render/visualizer.rs"));
        let crates_graph = prod_only(include_str!("render/crates_graph.rs"));
        let nucleus_graph = prod_only(include_str!("render/nucleus_graph.rs"));
        let canvas = prod_only(include_str!("render/canvas.rs"));

        // Mode switcher, filter pills, chip buttons, empty states, and scrollbars stay SSOT.
        assert!(
            visualizer.contains("widgets::capsule_tab_bar(")
                && visualizer.contains("widgets::capsule_tab_pill("),
            "visualizer.rs must route mode tabs through SSOT capsule_tab_bar/pill"
        );
        for (name, src) in [("crates_graph", crates_graph), ("nucleus_graph", nucleus_graph)] {
            assert!(
                src.contains("widgets::filter_pill("),
                "{name} must route filter toggles/tabs through SSOT widgets::filter_pill"
            );
            assert!(
                src.contains("widgets::empty_state("),
                "{name} must route loading/empty states through SSOT widgets::empty_state"
            );
            assert!(
                src.contains(".vertical_scrollbar("),
                "{name} must attach persistent vertical scrollbars to scrollable drawers/docks"
            );
        }
        for (name, src) in [
            ("visualizer", visualizer),
            ("crates_graph", crates_graph),
            ("nucleus_graph", nucleus_graph),
            ("canvas", canvas),
        ] {
            assert!(
                src.contains("widgets::chip_button("),
                "{name} must route action/toolbar buttons through SSOT widgets::chip_button"
            );
            assert!(
                src.contains("IconName::Close"),
                "{name} must use vector IconName::Close for close/clear actions"
            );
            assert!(
                src.contains("theme::glass_card()") && src.contains("theme::hairline_border()"),
                "{name} must use glass_card() and hairline_border()"
            );
            assert!(
                !src.contains(concat!("0xff", "ffff")),
                "{name} must not hardcode raw white hex literals"
            );
            assert!(
                !src.contains('\u{26A1}')
                    && !src.contains('\u{2715}')
                    && !src.contains('\u{00D7}'),
                "{name} must not use raw lightning/close glyphs"
            );
        }
        for (name, src) in [
            ("visualizer", visualizer),
            ("crates_graph", crates_graph),
            ("nucleus_graph", nucleus_graph),
        ] {
            assert!(
                src.contains(".size_full()"),
                "{name} must keep explicit .size_full() on viewport canvases"
            );
            assert!(
                !src.contains(concat!("theme::tab_bar", "_bg(")),
                "{name} must use bg_elevated/glass_card/accent_soft instead of tab_bar_bg"
            );
        }
        for (name, src) in [("visualizer", visualizer), ("crates_graph", crates_graph)] {
            assert!(
                src.contains("SwarmCanvasPalette::for_theme()"),
                "{name} must paint Swarm 3D / Dependencies via polarity-aware SwarmCanvasPalette"
            );
        }
        assert!(
            nucleus_graph.contains("NucleusCanvasPalette::for_theme()"),
            "nucleus_graph.rs must paint Nucleus Graph via polarity-aware NucleusCanvasPalette"
        );
    }

    /// Returns `true` when `attr` is a `#[cfg(...)]` attribute gating test-only code
    /// (`#[cfg(test)]`, `#[cfg(all(test, ...))]`, etc.), excluding `not(test)`.
    fn is_cfg_test_attr(attr: &str) -> bool {
        let trimmed = attr.trim();
        let Some(inner) = trimmed
            .strip_prefix("#[cfg(")
            .and_then(|s| s.strip_suffix(")]"))
        else {
            return false;
        };
        let compact: String = inner.chars().filter(|c| !c.is_whitespace()).collect();
        if compact == "test" {
            return true;
        }
        if compact.contains("not(test)") {
            return false;
        }
        // Match `all(test, ...)` / `all(..., test)` / `any(..., test)` without matching
        // unrelated identifiers like `my_test`.
        let bytes = compact.as_bytes();
        let mut i = 0usize;
        while let Some(pos) = compact[i..].find("test") {
            let start = i + pos;
            let end = start + 4;
            let before_ok = start == 0
                || !(bytes[start - 1].is_ascii_alphanumeric() || bytes[start - 1] == b'_');
            let after_ok = end == bytes.len()
                || !(bytes[end].is_ascii_alphanumeric() || bytes[end] == b'_');
            if before_ok && after_ok {
                return true;
            }
            i = end;
        }
        false
    }

    /// Strip leading complete `#[...]` attributes on a single comment/string-stripped line,
    /// returning `(saw_cfg_test_attr, remainder_after_attrs)`.
    fn strip_leading_attrs(mut line: &str) -> (bool, &str) {
        let mut saw_cfg_test = false;
        loop {
            let trimmed = line.trim_start();
            if !trimmed.starts_with("#[") {
                return (saw_cfg_test, trimmed);
            }
            let mut depth = 0usize;
            let mut end_idx = None;
            for (idx, ch) in trimmed.char_indices() {
                match ch {
                    '[' => depth += 1,
                    ']' => {
                        depth = depth.saturating_sub(1);
                        if depth == 0 {
                            end_idx = Some(idx + 1);
                            break;
                        }
                    }
                    _ => {}
                }
            }
            let Some(end) = end_idx else {
                // Unclosed multi-line attribute on this line.
                return (saw_cfg_test, "");
            };
            let attr = &trimmed[..end];
            if is_cfg_test_attr(attr) {
                saw_cfg_test = true;
            }
            line = &trimmed[end..];
        }
    }

    /// Compute a 1:1 per-line mask marking lines belonging to `#[cfg(test)]`-gated items
    /// (inline `mod tests { ... }`, `fn helper() { ... }`, `use ...;`, and external
    /// `mod tests;` declarations) while preserving all subsequent production code.
    ///
    /// Expects `code_only` to have comments, char literals, and string literals already
    /// stripped (with newlines preserved) so `{`, `}`, `;`, and `#[cfg(test)]` reflect
    /// genuine Rust syntax.
    fn cfg_test_line_mask(code_only: &str) -> Vec<bool> {
        let mut mask = Vec::new();
        let mut pending_cfg_test = false;
        let mut in_cfg_test_block = false;
        let mut brace_depth = 0usize;
        let mut attr_bracket_depth = 0usize;

        for line in code_only.lines() {
            if in_cfg_test_block {
                mask.push(true);
                for ch in line.chars() {
                    match ch {
                        '{' => brace_depth += 1,
                        '}' => {
                            brace_depth = brace_depth.saturating_sub(1);
                            if brace_depth == 0 {
                                in_cfg_test_block = false;
                                break;
                            }
                        }
                        _ => {}
                    }
                }
                continue;
            }

            if pending_cfg_test && attr_bracket_depth > 0 {
                mask.push(true);
                for ch in line.chars() {
                    match ch {
                        '[' => attr_bracket_depth += 1,
                        ']' => attr_bracket_depth = attr_bracket_depth.saturating_sub(1),
                        _ => {}
                    }
                }
                continue;
            }

            let (saw_cfg_test, rest) = strip_leading_attrs(line);
            if saw_cfg_test {
                pending_cfg_test = true;
            }

            if !pending_cfg_test {
                mask.push(false);
                continue;
            }

            mask.push(true);
            // If an unclosed `#[` started on this line, track its brackets on following lines.
            if rest.is_empty() {
                let trimmed = line.trim_start();
                if trimmed.contains("#[") {
                    let mut depth = 0usize;
                    for ch in trimmed.chars() {
                        match ch {
                            '[' => depth += 1,
                            ']' => depth = depth.saturating_sub(1),
                            _ => {}
                        }
                    }
                    attr_bracket_depth = depth;
                }
                continue;
            }

            let mut opens = 0usize;
            let mut closes = 0usize;
            let mut saw_semi_at_zero = false;
            for ch in rest.chars() {
                match ch {
                    '{' => opens += 1,
                    '}' => closes += 1,
                    ';' if opens == closes => saw_semi_at_zero = true,
                    _ => {}
                }
            }
            if opens > 0 {
                pending_cfg_test = false;
                let net = opens.saturating_sub(closes);
                if net > 0 {
                    in_cfg_test_block = true;
                    brace_depth = net;
                }
            } else if saw_semi_at_zero {
                pending_cfg_test = false;
            }
        }

        mask
    }

    fn filter_out_cfg_test_lines(code_only: &str, target: &str) -> String {
        let mask = cfg_test_line_mask(code_only);
        let mut out = String::with_capacity(target.len());
        for (idx, line) in target.lines().enumerate() {
            if !mask.get(idx).copied().unwrap_or(false) {
                out.push_str(line);
                out.push('\n');
            }
        }
        out
    }

    /// Strips `//` line comments, `/* ... */` block comments (including nested block comments),
    /// and optionally Rust string literals (`"..."`, `b"..."`, `r#"..."#`, `br#"..."#`) from `src`.
    ///
    /// - `strip_strings = true`: for code/identifier/chain checks so release prose or
    ///   tooltip strings (e.g. `releases.rs`) cannot trigger false positives or spoof API calls.
    /// - `strip_strings = false`: for raw-glyph and literal-ID checks so comments cannot
    ///   false-positive while UI string literals remain inspected.
    pub(crate) fn strip_comments_and_string_literals(src: &str, strip_strings: bool) -> String {
        let mut out = String::with_capacity(src.len());
        let bytes = src.as_bytes();
        let mut i = 0usize;
        while i < bytes.len() {
            // Line comment: skip until newline.
            if bytes[i] == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'/' {
                while i < bytes.len() && bytes[i] != b'\n' {
                    i += 1;
                }
                continue;
            }
            // Block comment (supports nesting): skip until matching `*/`, preserving newlines.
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
            // (and prevent `'"'` from opening a string literal), while ignoring lifetimes (`'a`).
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
                        if j < bytes.len() && bytes[j] == b'\'' {
                            Some(j + 1)
                        } else {
                            None
                        }
                    } else {
                        None
                    }
                } else if q_idx + 1 < bytes.len() {
                    let ch = src[q_idx + 1..].chars().next().expect("valid utf-8");
                    let after = q_idx + 1 + ch.len_utf8();
                    if ch != '\'' && ch != '\n' && ch != '\r' && bytes.get(after) == Some(&b'\'') {
                        Some(after + 1)
                    } else {
                        None
                    }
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
                    while j < bytes.len() {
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
                    if strip_strings {
                        out.push_str("\"\"");
                        for &b in &bytes[i..j] {
                            if b == b'\n' {
                                out.push('\n');
                            }
                        }
                    } else {
                        out.push_str(&src[i..j]);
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
                let start = i;
                i = q_idx + 1;
                while i < bytes.len() {
                    if bytes[i] == b'\\' && i + 1 < bytes.len() {
                        i += 2;
                        continue;
                    }
                    if bytes[i] == b'"' {
                        i += 1;
                        break;
                    }
                    i += 1;
                }
                if strip_strings {
                    out.push_str("\"\"");
                    for &b in &bytes[start..i] {
                        if b == b'\n' {
                            out.push('\n');
                        }
                    }
                } else {
                    out.push_str(&src[start..i]);
                }
                continue;
            }
            let ch = src[i..].chars().next().expect("valid utf-8");
            out.push(ch);
            i += ch.len_utf8();
        }
        out
    }

    fn git_render_sources() -> [&'static str; 4] {
        [
            include_str!("render/git/mod.rs"),
            include_str!("render/git/graph.rs"),
            include_str!("render/git/diff.rs"),
            include_str!("render/git/remote.rs"),
        ]
    }

    pub(in crate::app) fn prod_code_only(src: &str) -> String {
        let code_only = strip_comments_and_string_literals(src, true);
        filter_out_cfg_test_lines(&code_only, &code_only)
    }

    pub(in crate::app) fn prod_code_with_strings(src: &str) -> String {
        let code_only = strip_comments_and_string_literals(src, true);
        let with_strings = strip_comments_and_string_literals(src, false);
        filter_out_cfg_test_lines(&code_only, &with_strings)
    }

    #[test]
    fn git_and_diff_inspector_ssot_widgets_and_no_raw_glyphs() {
        let git_code = git_render_sources()
            .into_iter()
            .map(prod_code_only)
            .collect::<Vec<_>>()
            .join("\n");
        let diff_code = prod_code_only(include_str!("render/diff_inspector.rs"));
        let git_str = git_render_sources()
            .into_iter()
            .map(prod_code_with_strings)
            .collect::<Vec<_>>()
            .join("\n");
        let diff_str = prod_code_with_strings(include_str!("render/diff_inspector.rs"));

        for (name, code, with_str) in [
            ("git", &git_code, &git_str),
            ("diff_inspector", &diff_code, &diff_str),
        ] {
            assert!(
                code.contains("widgets::chip_button("),
                "{name} must route action/close/refresh chips through SSOT widgets::chip_button"
            );
            assert!(
                code.contains("widgets::empty_state("),
                "{name} must route empty states through SSOT widgets::empty_state"
            );
            assert!(
                code.contains("IconName::Close") && code.contains("IconName::Check"),
                "{name} must use vector IconName::Close and IconName::Check"
            );
            assert!(
                !with_str.contains('\u{2713}')
                    && !with_str.contains('\u{2715}')
                    && !with_str.contains('\u{00D7}')
                    && !with_str.contains('\u{26A0}')
                    && !with_str.contains('\u{21BB}'),
                "{name} must not use raw ✓/✕/×/⚠/↻ glyphs in production UI"
            );
        }

        assert!(
            git_code.contains("widgets::filter_pill("),
            "git.rs must route branch/snapshot toggles through SSOT widgets::filter_pill"
        );
        assert!(
            (git_code.contains("IconName::Copy") || git_code.contains("Clipboard::new"))
                && git_code.contains("IconName::Redo"),
            "git.rs must use vector IconName::Copy or native Clipboard::new and IconName::Redo"
        );
    }

    #[test]
    fn sprint3_render_files_ssot_widgets_and_no_raw_glyphs() {
        let stats_sources = [
            include_str!("render/stats/mod.rs"),
            include_str!("render/stats/eval.rs"),
        ];
        let stats_code = stats_sources
            .into_iter()
            .map(prod_code_only)
            .collect::<Vec<_>>()
            .join("\n");
        let gate_code = prod_code_only(include_str!("render/gate_explorer.rs"));
        let artifacts_code = prod_code_only(include_str!("render/artifacts.rs"));
        let dag_code = prod_code_only(include_str!("render/dag_visualizer.rs"));
        let pty_code = prod_code_only(include_str!("render/pty_grid.rs"));
        let term_code = prod_code_only(include_str!("render/terminal.rs"));

        let stats_str = stats_sources
            .into_iter()
            .map(prod_code_with_strings)
            .collect::<Vec<_>>()
            .join("\n");
        let gate_str = prod_code_with_strings(include_str!("render/gate_explorer.rs"));
        let artifacts_str = prod_code_with_strings(include_str!("render/artifacts.rs"));
        let dag_str = prod_code_with_strings(include_str!("render/dag_visualizer.rs"));
        let pty_str = prod_code_with_strings(include_str!("render/pty_grid.rs"));
        let term_str = prod_code_with_strings(include_str!("render/terminal.rs"));

        for (name, code, with_str) in [
            ("stats", &stats_code, &stats_str),
            ("gate_explorer", &gate_code, &gate_str),
            ("artifacts", &artifacts_code, &artifacts_str),
            ("dag_visualizer", &dag_code, &dag_str),
            ("pty_grid", &pty_code, &pty_str),
            ("terminal", &term_code, &term_str),
        ] {
            assert!(
                code.contains("widgets::chip_button("),
                "{name} must route compact action/close buttons through SSOT widgets::chip_button"
            );
            assert!(
                !with_str.contains('\u{2713}')
                    && !with_str.contains('\u{2715}')
                    && !with_str.contains('\u{00D7}')
                    && !with_str.contains('\u{26A0}')
                    && !with_str.contains('\u{21BB}'),
                "{name} must not use raw ✓/✕/×/⚠/↻ glyphs in production UI"
            );
        }

        assert!(
            stats_code.contains("IconName::Check"),
            "stats.rs must use vector IconName::Check for milestone and healthy status icons"
        );
        assert!(
            (gate_code.contains("IconName::Copy") || gate_code.contains("Clipboard::new"))
                && gate_code.contains("IconName::Close"),
            "gate_explorer.rs must use vector IconName::Copy or native Clipboard::new and IconName::Close for Copy Log / Clear"
        );
        assert!(
            (artifacts_code.contains("IconName::Copy") || artifacts_code.contains("Clipboard::new"))
                && artifacts_code.contains("IconName::Close"),
            "artifacts.rs must use vector IconName::Copy or native Clipboard::new and IconName::Close for preview actions"
        );
        assert!(
            dag_code.contains("IconName::Check"),
            "dag_visualizer.rs must use vector IconName::Check for completed/landed DAG steps"
        );
        assert!(
            pty_code.contains("IconName::Close"),
            "pty_grid.rs must use vector IconName::Close for PTY tile close buttons"
        );
        assert!(
            term_code.contains("IconName::Close") && term_code.contains(".checked(is_sel)"),
            "terminal.rs must use vector IconName::Close for tab close and native PopupMenuItem::checked for plan items"
        );
    }

    #[test]
    fn sprint4_render_files_ssot_widgets_and_no_raw_glyphs() {
        let nucleus_code = prod_code_only(include_str!("render/nucleus_graph.rs"));
        let diff_code = prod_code_only(include_str!("render/diff_inspector.rs"));
        let dag_code = prod_code_only(include_str!("render/dag_visualizer.rs"));

        let nucleus_str = prod_code_with_strings(include_str!("render/nucleus_graph.rs"));
        let diff_str = prod_code_with_strings(include_str!("render/diff_inspector.rs"));
        let dag_str = prod_code_with_strings(include_str!("render/dag_visualizer.rs"));

        for (name, code, with_str) in [
            ("nucleus_graph", &nucleus_code, &nucleus_str),
            ("diff_inspector", &diff_code, &diff_str),
            ("dag_visualizer", &dag_code, &dag_str),
        ] {
            assert!(
                code.contains("widgets::chip_button("),
                "{name} must route compact action buttons through SSOT widgets::chip_button"
            );
            assert!(
                !with_str.contains('\u{2713}')
                    && !with_str.contains('\u{2715}')
                    && !with_str.contains('\u{00D7}')
                    && !with_str.contains('\u{26A0}')
                    && !with_str.contains('\u{21BB}')
                    && !with_str.contains('\u{25B6}')
                    && !with_str.contains('\u{23F8}'),
                "{name} must not use raw ✓/✕/×/⚠/↻/▶/⏸ glyphs in production UI"
            );
        }

        assert!(
            nucleus_code.contains("IconName::Minus")
                && nucleus_code.contains("IconName::Plus")
                && (nucleus_code.contains("IconName::Copy")
                    || nucleus_code.contains("Clipboard::new"))
                && nucleus_code.contains("IconName::File"),
            "nucleus_graph.rs must use vector IconName::Minus/Plus for zoom and Copy/Clipboard/File for note inspector actions"
        );
        assert!(
            !nucleus_str.contains(".child(\"−\")") && !nucleus_str.contains(".child(\"+\")"),
            "nucleus_graph.rs must not use raw string zoom labels instead of IconName::Minus/Plus"
        );
        assert!(
            diff_str.contains("widgets::chip_button(\"diff-steer-dispatch-btn\")"),
            "diff_inspector.rs must route diff-steer-dispatch-btn through SSOT widgets::chip_button"
        );
        assert!(
            dag_code.contains("IconName::Play") && dag_code.contains("IconName::Pause"),
            "dag_visualizer.rs must use vector IconName::Play and IconName::Pause for ready/blocked/dispatch states"
        );
    }

    #[test]
    fn sprint5_render_files_ssot_widgets_and_no_raw_glyphs() {
        let schedules_code = prod_code_only(include_str!("render/schedules.rs"));
        let overlays_code = prod_code_only(include_str!("render/overlays.rs"));
        let providers_code = prod_code_only(include_str!("settings/providers.rs"));
        let git_code = git_render_sources()
            .into_iter()
            .map(prod_code_only)
            .collect::<Vec<_>>()
            .join("\n");

        let schedules_str = prod_code_with_strings(include_str!("render/schedules.rs"));
        let overlays_str = prod_code_with_strings(include_str!("render/overlays.rs"));
        let providers_str = prod_code_with_strings(include_str!("settings/providers.rs"));
        let git_str = git_render_sources()
            .into_iter()
            .map(prod_code_with_strings)
            .collect::<Vec<_>>()
            .join("\n");

        for (name, src) in [
            ("schedules", &schedules_code),
            ("overlays", &overlays_code),
            ("providers", &providers_code),
            ("git", &git_code),
        ] {
            assert!(
                src.contains("widgets::chip_button("),
                "{name} must route compact action/close/navigation buttons through SSOT widgets::chip_button"
            );
        }

        assert!(
            !schedules_str.contains('\u{25B6}')
                && !schedules_str.contains('\u{2699}')
                && !schedules_str.contains('\u{25C0}')
                && !schedules_str.contains('\u{23EE}')
                && !schedules_str.contains('\u{2713}')
                && !schedules_str.contains('\u{2715}')
                && !schedules_str.contains('\u{00D7}')
                && !schedules_str.contains('\u{26A0}')
                && !schedules_str.contains('\u{21BB}'),
            "schedules.rs must not use raw ▶/⚙/◀/⏮/✓/✕/×/⚠/↻ glyphs in production UI"
        );
        for id in [
            "mission-manage-schedules-btn",
            "mission-add-schedule-btn",
            "mission-sched-run",
            "mission-sched-toggle",
        ] {
            assert!(
                schedules_str.contains(&format!("widgets::chip_button(\"{id}\""))
                    || schedules_str.contains(&format!("widgets::chip_button((\"{id}\"")),
                "schedules.rs must route {id} through SSOT widgets::chip_button"
            );
        }
        assert!(
            schedules_code.contains("IconName::Play")
                && schedules_code.contains("IconName::Settings2")
                && schedules_code.contains("IconName::Plus"),
            "schedules.rs must use vector IconName::Play/Settings2/Plus for Schedules controls"
        );

        assert!(
            !overlays_str.contains('\u{2713}')
                && !overlays_str.contains('\u{2715}')
                && !overlays_str.contains('\u{00D7}')
                && !overlays_str.contains('\u{26A0}')
                && !overlays_str.contains('\u{21BB}'),
            "overlays.rs must not use raw ✓/✕/×/⚠/↻ glyphs in production UI"
        );
        for id in [
            "about-close",
            "changelog-close-icon",
            "changelog-close",
            "shortcuts-close-icon",
            "shortcuts-close",
            "processes-close",
            "processes-close-footer",
        ] {
            assert!(
                overlays_str.contains(&format!("widgets::chip_button(\"{id}\")")),
                "overlays.rs must route modal close button {id} through SSOT widgets::chip_button"
            );
        }
        assert!(
            overlays_code.contains("IconName::Close"),
            "overlays.rs must use vector IconName::Close for modal close icons"
        );

        assert!(
            providers_code.contains("IconName::ArrowLeft")
                && !providers_str.contains("\u{2190} Back"),
            "settings/providers.rs must use vector IconName::ArrowLeft + \"Back\" instead of raw \"← Back\""
        );
        assert!(
            git_str.contains("widgets::chip_button(\"init-git-btn\")"),
            "git.rs must route init-git-btn through SSOT widgets::chip_button"
        );
    }

    #[test]
    fn render_chrome_and_graph_files_ssot_widgets_and_no_raw_glyphs() {
        let fg_code = prod_code_only(include_str!("render/features_graph.rs"));
        let chat_code = prod_code_only(include_str!("render/chat.rs"));
        let roster_code = prod_code_only(include_str!("render/roster.rs"));
        let titlebar_code = prod_code_only(include_str!("render/titlebar.rs"));
        let selector_code = prod_code_only(include_str!("render/selector.rs"));

        let fg_str = prod_code_with_strings(include_str!("render/features_graph.rs"));
        let chat_str = prod_code_with_strings(include_str!("render/chat.rs"));
        let roster_str = prod_code_with_strings(include_str!("render/roster.rs"));
        let titlebar_str = prod_code_with_strings(include_str!("render/titlebar.rs"));
        let selector_str = prod_code_with_strings(include_str!("render/selector.rs"));

        for (name, with_str) in [
            ("features_graph", &fg_str),
            ("chat", &chat_str),
            ("roster", &roster_str),
            ("titlebar", &titlebar_str),
            ("selector", &selector_str),
        ] {
            assert!(
                !with_str.contains('\u{2713}')
                    && !with_str.contains('\u{2715}')
                    && !with_str.contains('\u{00D7}')
                    && !with_str.contains('\u{26A0}')
                    && !with_str.contains('\u{21BB}')
                    && !with_str.contains('\u{25B6}')
                    && !with_str.contains('\u{25C0}')
                    && !with_str.contains('\u{23EE}')
                    && !with_str.contains('\u{23F8}'),
                "{name} must not use raw ✓/✕/×/⚠/↻/▶/◀/⏮/⏸ glyphs in production UI"
            );
        }

        assert!(
            fg_code.contains("widgets::chip_button(")
                && fg_code.contains("widgets::empty_state(")
                && fg_code.contains("widgets::filter_pill(")
                && fg_code.contains("IconName::Close")
                && fg_code.contains("IconName::Check")
                && fg_code.contains("IconName::Redo")
                && fg_code.contains("IconName::Minus")
                && fg_code.contains("IconName::Plus")
                && (fg_code.contains("IconName::Copy") || fg_code.contains("Clipboard::new"))
                && fg_code.contains("IconName::File")
                && (fg_code.contains("IconName::Search")
                    || fg_code.contains("widgets::compact_search_row(")),
            "features_graph.rs must route widgets and icons through SSOT primitives"
        );
        assert!(
            !fg_str.contains(".child(\"−\")") && !fg_str.contains(".child(\"+\")"),
            "features_graph.rs must not use raw string zoom labels instead of IconName::Minus/Plus"
        );

        assert!(
            chat_code.contains("widgets::capsule_tab_bar(")
                && chat_code.contains("widgets::capsule_tab_pill(")
                && chat_code.contains("widgets::chip_button(")
                && chat_code.contains("widgets::empty_state(")
                && (chat_code.contains("IconName::Close")
                    || chat_code.contains("widgets::search_clear_button("))
                && (chat_code.contains("IconName::Search")
                    || chat_code.contains("widgets::compact_search_row("))
                && (chat_code.contains("IconName::Copy") || chat_code.contains("Clipboard::new"))
                && chat_code.contains("IconName::ArrowDown"),
            "chat.rs must route tabs, actions, and icons through SSOT primitives"
        );

        assert!(
            roster_code.contains("widgets::capsule_tab_bar(")
                && roster_code.contains("widgets::capsule_tab_pill(")
                && roster_code.contains("widgets::orchestrator_badge(")
                && roster_code.contains("IconName::TriangleAlert")
                && roster_code.contains("IconName::PanelLeftClose"),
            "roster.rs must route tabs, orchestrator badges, and icons through SSOT primitives"
        );

        assert!(
            titlebar_code.contains("control_button(")
                && titlebar_code.contains("IconName::WindowMinimize")
                && titlebar_code.contains("IconName::WindowMaximize")
                && titlebar_code.contains("IconName::WindowRestore")
                && titlebar_code.contains("IconName::WindowClose")
                && titlebar_code.contains("IconName::Sun")
                && titlebar_code.contains("IconName::Moon")
                && titlebar_code.contains("IconName::Settings"),
            "titlebar.rs must route window controls through control_button and use vector icons"
        );

        assert!(
            selector_code.contains("control_button(")
                && selector_code.contains("unread_dot(")
                && selector_code.contains("IconName::WindowMinimize")
                && selector_code.contains("IconName::WindowMaximize")
                && selector_code.contains("IconName::WindowRestore")
                && selector_code.contains("IconName::WindowClose")
                && selector_code.contains("IconName::Folder"),
            "selector.rs must route window controls/unread dot through SSOT primitives and use vector icons"
        );
    }

    #[test]
    fn no_resizable_panel_input_size_chains_across_chamber_src() {
        fn collect_rs_files(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
            let entries = std::fs::read_dir(dir).expect("read Chamber src directory");
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_dir() {
                    collect_rs_files(&path, out);
                } else if path.extension().and_then(|e| e.to_str()) == Some("rs") {
                    out.push(path);
                }
            }
        }

        // Self-check: prose inside string literals/comments is ignored when strip_strings=true,
        // while comments are stripped and string literals preserved when strip_strings=false.
        assert!(
            !strip_comments_and_string_literals(
                r#"/* outer /* inner */ resizable_panel() */ let s = "resizable_panel().input_size(Size::Size(px(80.0)))"; // ✓"#,
                true
            )
            .contains("resizable_panel(")
        );
        assert!(
            strip_comments_and_string_literals(
                "resizable_panel().input_size(Size::Size(px(80.0)))",
                true
            )
            .contains(".input_size(")
        );
        let kept_str = strip_comments_and_string_literals(
            r#"let url = "https://example.com"; let x = "tt-jump-live"; // ✓ comment"#,
            false,
        );
        assert!(
            kept_str.contains("https://example.com")
                && kept_str.contains("tt-jump-live")
                && !kept_str.contains('\u{2713}')
        );
        let char_quote_code = strip_comments_and_string_literals(
            r#"let q = '"'; control_button("close");"#,
            true,
        );
        assert!(char_quote_code.contains("control_button("));

        let src_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut rs_files = Vec::new();
        collect_rs_files(&src_dir, &mut rs_files);
        rs_files.sort();
        assert!(!rs_files.is_empty(), "expected Chamber .rs files");

        for path in rs_files {
            let content = std::fs::read_to_string(&path).expect("read .rs source");
            let prod = prod_code_only(&content);

            assert!(
                !prod.contains(".input_size(gpui_component::Size::Size(")
                    && !prod.contains(".input_size(Size::Size("),
                "{} must not use `.input_size(Size::Size(...))` (breaks ResizablePanel sizing/padding)",
                path.display()
            );

            if path.ends_with("visualizer.rs")
                || path.ends_with("crates_graph.rs")
                || path.ends_with("nucleus_graph.rs")
                || path.ends_with("features_graph.rs")
            {
                assert!(
                    !prod.contains("v_resizable("),
                    "{} must use persistent `visualizer_v_split` instead of ephemeral `v_resizable`",
                    path.display()
                );
            }

            // Check any `resizable_panel(` chain up to the next `;` or `.child(` boundary.
            let mut search_from = 0usize;
            while let Some(rel) = prod[search_from..].find("resizable_panel(") {
                let start = search_from + rel;
                let rest = &prod[start..];
                let end = rest
                    .find(".child(")
                    .into_iter()
                    .chain(rest.find(';'))
                    .min()
                    .unwrap_or(rest.len());
                let chain = &rest[..end];
                assert!(
                    !chain.contains(".input_size("),
                    "{} must not chain `.input_size(` on `resizable_panel()`: found `{}`",
                    path.display(),
                    chain.trim()
                );
                search_from = start + "resizable_panel(".len();
            }
        }
    }

    #[test]
    fn prod_code_filters_cfg_test_items_without_truncating_early_mod_tests() {
        let sample = r#"
use super::*;

#[cfg(test)]
mod tests;

#[cfg(test)]
pub(super) use helper::{
    alpha,
    beta,
};

#[cfg(test)]
#[allow(dead_code)]
fn test_only_helper() {
    let decoy = "test_helper_string";
    v_resizable("bad_test_call");
}

#[cfg(not(test))]
fn prod_not_test_only() {
    let keep = "kept_not_test_string";
    real_prod_call_one();
}

pub fn live_production_fn() {
    let multi = "line1
line2
line3";
    real_prod_call_two("kept_live_string");
}

#[cfg(test)]
mod inline_tests {
    fn hidden_inline_test() {
        let secret = "hidden_inline_string";
        v_resizable("bad_inline_call");
    }
}

pub fn trailing_prod_after_inline_tests() {
    real_prod_call_three();
}
"#;

        let code = prod_code_only(sample);
        assert!(code.contains("real_prod_call_one()"));
        assert!(code.contains("real_prod_call_two("));
        assert!(code.contains("real_prod_call_three()"));
        assert!(!code.contains("mod tests;"));
        assert!(!code.contains("alpha"));
        assert!(!code.contains("test_only_helper"));
        assert!(!code.contains("v_resizable"));
        assert!(!code.contains("hidden_inline_test"));
        assert!(!code.contains("kept_live_string"));

        let with_str = prod_code_with_strings(sample);
        assert!(with_str.contains("kept_not_test_string"));
        assert!(with_str.contains("kept_live_string"));
        assert!(with_str.contains("real_prod_call_three()"));
        assert!(!with_str.contains("test_helper_string"));
        assert!(!with_str.contains("hidden_inline_string"));
        assert!(!with_str.contains("bad_inline_call"));

        // Regression check on real `actions/mod.rs` which declares `#[cfg(test)] mod tests;`
        // near the top of the file: production code below it must still be scanned.
        let actions_prod = prod_code_only(include_str!("actions/mod.rs"));
        assert!(
            actions_prod.len() > 10_000 && actions_prod.contains("fn "),
            "prod_code_only must not truncate actions/mod.rs at early `#[cfg(test)] mod tests;`"
        );
    }

    #[test]
    fn capsule_tab_pill_keeps_multi_child_contents_inline_and_compact_search_row_is_shared() {
        let src = prod_code_only(include_str!("widgets.rs"));
        let pill_start = src
            .find("fn capsule_tab_pill(")
            .expect("capsule_tab_pill must exist in widgets.rs");
        let pill_end = src[pill_start..]
            .find("\npub(super) fn ")
            .map(|rel| pill_start + rel)
            .unwrap_or(src.len());
        let pill_body = &src[pill_start..pill_end];
        for required in [
            ".flex()",
            ".flex_row()",
            ".items_center()",
            ".justify_center()",
            ".gap_1()",
        ] {
            assert!(
                pill_body.contains(required),
                "widgets::capsule_tab_pill must call `{required}` so icon + label + badge stay inline"
            );
        }

        let search_start = src
            .find("fn compact_search_row(")
            .expect("compact_search_row must exist in widgets.rs");
        let search_end = src[search_start..]
            .find("\npub(super) fn ")
            .map(|rel| search_start + rel)
            .unwrap_or(src.len());
        let search_body = &src[search_start..search_end];
        for required in [
            "IconName::Search",
            "stop_propagation()",
            ".flex_1()",
            ".min_w_0()",
        ] {
            assert!(
                search_body.contains(required),
                "widgets::compact_search_row must include `{required}`"
            );
        }
    }
}
