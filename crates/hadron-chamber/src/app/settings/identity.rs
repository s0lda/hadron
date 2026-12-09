use super::*;

pub(in crate::app) use crate::workspace_io::SkillInfo;
pub(super) use crate::workspace_io::{
    remove_skill_file, sanitize_skill_name, scan_custom_skills, write_custom_skill_file,
};

impl super::Chamber {
    /// Open the native file picker to choose an avatar image; the choice is parked
    /// in `pending_image_pick` for `render` to apply (see the field's doc — the
    /// picker task has no `Window`, which `set_value` needs).
    pub(super) fn pick_avatar_image(&mut self, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Choose avatar image".into()),
        });
        cx.spawn(async move |this, cx| {
            let picked = match crate::app::widgets::classify_pick(
                rx.await.ok().and_then(|r| r.ok()),
            ) {
                crate::app::widgets::Picked::Path(p) => Some(p),
                crate::app::widgets::Picked::Cancelled => return,
                crate::app::widgets::Picked::NoPicker => {
                    cx.background_spawn(async { fallback_pick_image() }).await
                }
            };
            let _ = this.update(cx, |this, cx| {
                match picked {
                    Some(path) => this.pending_image_pick = Some(path),
                    None => eprintln!(
                        "chamber: could not open a file picker (no xdg-desktop-portal, and \
                         no zenity/powershell fallback) — paste an image path into the field."
                    ),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Set the current target's accent/avatar color from a swatch.
    pub(crate) fn set_settings_color(&mut self, hex: u32, cx: &mut Context<Self>) {
        self.commit_settings_inputs(cx);
        if let Some(id) = self.settings_identity_mut() {
            id.color = Some(format!("#{hex:06x}"));
            self.save_prefs_in_background(cx);
            cx.notify();
        }
    }

    /// Clear the current target's image (falling back to color + initials).
    pub(super) fn clear_settings_image(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(identity) = self.settings_identity_mut() {
            identity.image_path = None;
            self.settings_path
                .update(cx, |s, cx| s.set_value("", window, cx));
            self.save_prefs_in_background(cx);
            cx.notify();
        }
    }

    /// Cached custom skills discovered off-thread; strictly in-memory on the UI thread.
    pub(super) fn loaded_skills(&self) -> &[SkillInfo] {
        &self.cached_custom_skills
    }

    /// Refresh repo and global custom skills off the UI thread and notify when changed.
    pub(super) fn refresh_custom_skills_in_background(&self, cx: &mut Context<Self>) {
        let field_path = self.path.clone();
        cx.spawn(async move |this, cx| {
            let skills = cx
                .background_executor()
                .spawn(async move {
                    let user_dir = hadron_lattice::user_hadron_dir();
                    scan_custom_skills(&field_path, user_dir.as_deref())
                })
                .await;
            let _ = this.update(cx, |chamber, cx| {
                if chamber.cached_custom_skills != skills {
                    chamber.cached_custom_skills = skills;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub(super) fn available_skills(&self) -> Vec<String> {
        let mut list: Vec<String> = hadron_gluon::skills::builtins()
            .into_iter()
            .map(|s| s.id)
            .collect();
        for skill in self.loaded_skills() {
            if !list.iter().any(|r| r.eq_ignore_ascii_case(&skill.name)) {
                list.push(skill.name.clone());
            }
        }
        list
    }

    /// Create a custom skill file off the UI thread, refresh cached skills, and open it.
    pub(super) fn create_custom_skill_in_background(
        &mut self,
        skill_name: String,
        is_global: bool,
        cx: &mut Context<Self>,
    ) {
        let field_path = self.path.clone();
        cx.spawn(async move |this, cx| {
            let (result, refreshed) = cx
                .background_executor()
                .spawn(async move {
                    let user_dir = hadron_lattice::user_hadron_dir();
                    let res = write_custom_skill_file(
                        &field_path,
                        user_dir.as_deref(),
                        &skill_name,
                        is_global,
                    );
                    let skills = scan_custom_skills(&field_path, user_dir.as_deref());
                    (res, skills)
                })
                .await;
            let _ = this.update(cx, |chamber, cx| {
                chamber.cached_custom_skills = refreshed;
                match result {
                    Ok(path) => {
                        chamber.open_in_editor(&path, None, cx);
                    }
                    Err(err) => {
                        chamber.toast_manager.push(
                            ToastKind::Error,
                            format!("Failed to create skill: {err}"),
                            Some(4),
                        );
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Delete a custom skill file off the UI thread and resync cached skills on completion.
    pub(super) fn delete_skill_file_in_background(
        &mut self,
        path: std::path::PathBuf,
        cx: &mut Context<Self>,
    ) {
        self.cached_custom_skills.retain(|s| s.path != path);
        let field_path = self.path.clone();
        cx.spawn(async move |this, cx| {
            let (result, refreshed) = cx
                .background_executor()
                .spawn(async move {
                    let res = remove_skill_file(&path);
                    let user_dir = hadron_lattice::user_hadron_dir();
                    let skills = scan_custom_skills(&field_path, user_dir.as_deref());
                    (res, skills)
                })
                .await;
            let _ = this.update(cx, |chamber, cx| {
                chamber.cached_custom_skills = refreshed;
                if let Err(err) = result {
                    chamber.toast_manager.push(
                        ToastKind::Error,
                        format!("Failed to delete skill: {err}"),
                        Some(4),
                    );
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn skill_selector(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let mut available = self.available_skills();
        let deny_skills_val = self.settings_deny_skills.read(cx).value();
        let current_deny_skills: Vec<String> = deny_skills_val
            .split(',')
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();

        // Also include any off-list denied skills so they can be viewed/re-enabled
        for d in &current_deny_skills {
            if !available.iter().any(|a| a.eq_ignore_ascii_case(d)) {
                available.push(d.clone());
            }
        }

        let mut row = h_flex().w_full().gap_1p5().flex_wrap();
        for skill in &available {
            let denied = current_deny_skills.iter().any(|d| d.eq_ignore_ascii_case(skill));
            let selected = !denied;
            let f = self.settings_deny_skills.clone();
            let p = skill.clone();
            let current_deny_clone = current_deny_skills.clone();

            row = row.child(
                div()
                    .id(SharedString::from(format!("skill-chip-{}", skill)))
                    .px_2()
                    .py_0p5()
                    .rounded_md()
                    .border_1()
                    .text_xs()
                    .flex_none()
                    .cursor_pointer()
                    .when(selected, |d| {
                        d.bg(theme::bg_elevated())
                            .border_color(theme::accent())
                            .font_weight(gpui::FontWeight::BOLD)
                            .text_color(theme::accent())
                    })
                    .when(!selected, |d| {
                        d.bg(theme::input_bg())
                            .border_color(theme::border())
                            .text_color(theme::text_muted())
                            .hover(|s| s.bg(theme::bg_surface_raised()))
                    })
                    .child(skill.clone())
                    .on_click(cx.listener(move |this, _, window, cx| {
                        let mut new_deny = current_deny_clone.clone();
                        let target_skill = p.to_string();
                        if selected {
                            // Currently ON -> user unselected it -> add to deny_skills
                            if !new_deny.iter().any(|x| x.eq_ignore_ascii_case(&target_skill)) {
                                new_deny.push(target_skill);
                            }
                        } else {
                            // Currently OFF (denied) -> user selected it -> remove from deny_skills
                            new_deny.retain(|x| !x.eq_ignore_ascii_case(&target_skill));
                        }
                        f.update(cx, |s, cx| s.set_value(new_deny.join(", "), window, cx));
                        this.commit_settings_inputs(cx);
                        cx.notify();
                    })),
            );
        }

        row.into_any_element()
    }
}
