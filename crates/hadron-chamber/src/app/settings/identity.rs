use super::*;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::app) struct SkillInfo {
    pub name: String,
    pub path: std::path::PathBuf,
    pub is_global: bool,
}

/// Validate and normalize a user-entered custom skill name so it stays confined to
/// a single `<name>.md` file inside the target skills directory.
pub(super) fn sanitize_skill_name(skill_name: &str) -> Result<String, String> {
    let clean = skill_name.trim().to_lowercase();
    if clean.is_empty() {
        return Err("skill name cannot be empty".to_string());
    }
    if clean.starts_with('.')
        || clean.contains('/')
        || clean.contains('\\')
        || clean.contains("..")
    {
        return Err("skill name cannot contain path separators or '..'".to_string());
    }
    Ok(clean)
}

/// Blocking directory walk for repo (`.hadron/{skills,preons}`) and global
/// (`~/.hadron/{skills,preons}`) custom skills. Must only run off the UI thread.
pub(super) fn scan_custom_skills(
    field_path: &std::path::Path,
    user_dir: Option<&std::path::Path>,
) -> Vec<SkillInfo> {
    let mut skills = Vec::new();

    let mut scan_dir = |dir: &std::path::Path, is_global: bool| {
        if let Ok(rd) = std::fs::read_dir(dir) {
            let mut entries: Vec<_> = rd.filter_map(Result::ok).collect();
            entries.sort_by_key(|e| e.path());
            for entry in entries {
                let path = entry.path();
                if path.is_file() && path.extension().is_some_and(|ext| ext == "md") {
                    if let Some(stem) = path.file_stem().and_then(|s| s.to_str()) {
                        let name = stem.to_string();
                        if !skills.iter().any(|s: &SkillInfo| s.name == name) {
                            skills.push(SkillInfo {
                                name,
                                path,
                                is_global,
                            });
                        }
                    }
                }
            }
        }
    };

    // 1. Repo skills (.hadron/skills and fallback .hadron/preons)
    let hadron_dir = match field_path.parent() {
        Some(p) => p.to_path_buf(),
        None => std::path::PathBuf::from(".hadron"),
    };
    scan_dir(&hadron_dir.join("skills"), false);
    scan_dir(&hadron_dir.join("preons"), false);

    // 2. Global skills (~/.hadron/skills and fallback ~/.hadron/preons)
    if let Some(user_dir) = user_dir {
        scan_dir(&user_dir.join("skills"), true);
        scan_dir(&user_dir.join("preons"), true);
    }

    skills
}

/// Blocking creation of a new custom skill markdown file. Must only run off the UI thread.
pub(super) fn write_custom_skill_file(
    field_path: &std::path::Path,
    user_dir: Option<&std::path::Path>,
    skill_name: &str,
    is_global: bool,
) -> Result<std::path::PathBuf, String> {
    let clean = sanitize_skill_name(skill_name)?;
    let target_dir = if is_global {
        user_dir
            .ok_or_else(|| "could not resolve user ~/.hadron directory".to_string())?
            .join("skills")
    } else {
        match field_path.parent() {
            Some(p) => p.join("skills"),
            None => std::path::PathBuf::from(".hadron/skills"),
        }
    };

    std::fs::create_dir_all(&target_dir)
        .map_err(|e| format!("create {}: {e}", target_dir.display()))?;
    let skill_file = target_dir.join(format!("{clean}.md"));
    let content = format!(
        "---\nname: {clean}\n---\n\n# Skill: {clean}\nCustom skill procedure and instructions.\n"
    );
    hadron_lattice::json_store::write_text_atomic(&skill_file, &content)
        .map_err(|e| format!("write {}: {e}", skill_file.display()))?;
    Ok(skill_file)
}

/// Blocking removal of a custom skill file. Must only run off the UI thread.
pub(super) fn remove_skill_file(path: &std::path::Path) -> Result<(), String> {
    match std::fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(format!("remove {}: {e}", path.display())),
    }
}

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
