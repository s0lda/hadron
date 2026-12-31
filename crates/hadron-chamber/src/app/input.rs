use super::*;

/// Maximum number of lines included when quoting a message into the composer.
const QUOTE_MAX_LINES: usize = 4;
/// Maximum Unicode scalar characters kept in a quoted message excerpt.
const QUOTE_MAX_CHARS: usize = 280;

/// Assemble a submitted chat message body with any staged screenshot links.
///
/// Leaves `text` untouched when `staged` is empty. Separates each `![screenshot](<rel_path>)`
/// with a blank line (`\n\n`) so CommonMark emits a standalone single-image paragraph per
/// attachment and `ImagePlugin` renders every screenshot as an interactive `ImageCard`.
pub(super) fn assemble_message_with_staged_images(
    text: &str,
    staged: &[crate::workspace_io::StagedChatImage],
) -> String {
    if staged.is_empty() {
        return text.to_string();
    }
    let links: Vec<String> = staged
        .iter()
        .map(|img| format!("![screenshot]({})", img.rel_path))
        .collect();
    let trimmed = text.trim_end();
    if trimmed.trim().is_empty() {
        links.join("\n\n")
    } else {
        format!("{trimmed}\n\n{}", links.join("\n\n"))
    }
}

/// Format a chat message as a compact Markdown blockquote reply (`> **@Author**: <excerpt>`).
///
/// Char-boundary safe across multi-byte UTF-8 and caps output to [`QUOTE_MAX_LINES`]
/// lines and [`QUOTE_MAX_CHARS`] characters so long messages stay concise in the composer.
pub(super) fn format_quote_reply(author: &str, body: &str) -> String {
    let clean_author = author.trim().trim_start_matches('@');
    let author_label = if clean_author.is_empty() {
        "unknown"
    } else {
        clean_author
    };

    let mut remaining_chars = QUOTE_MAX_CHARS;
    let mut quoted_lines: Vec<String> = Vec::new();
    let mut truncated = false;

    for raw_line in body.trim().lines() {
        if quoted_lines.len() >= QUOTE_MAX_LINES {
            truncated = true;
            break;
        }
        let line = raw_line.trim_end();
        let line_chars = line.chars().count();
        if line_chars <= remaining_chars {
            quoted_lines.push(line.to_string());
            remaining_chars = remaining_chars.saturating_sub(line_chars);
        } else {
            let cut: String = line.chars().take(remaining_chars).collect();
            quoted_lines.push(format!("{cut}…"));
            truncated = true;
            break;
        }
    }

    if truncated && !quoted_lines.last().is_some_and(|l| l.ends_with('…')) {
        if let Some(last) = quoted_lines.last_mut() {
            last.push('…');
        }
    }

    if quoted_lines.is_empty() {
        return format!("> **@{author_label}**: \n\n");
    }
    let mut out = format!("> **@{author_label}**: {}", quoted_lines[0]);
    for line in &quoted_lines[1..] {
        out.push('\n');
        if line.is_empty() {
            out.push('>');
        } else {
            out.push_str("> ");
            out.push_str(line);
        }
    }
    out.push_str("\n\n");
    out
}

/// Format a concise toast summary for rejected dropped/picked/pasted media items.
fn summarize_media_rejections(reasons: &[String]) -> String {
    match reasons {
        [] => String::new(),
        [only] => only.clone(),
        [first, rest @ ..] => format!("{first} (+{} more)", rest.len()),
    }
}

/// Pure helper formatting workspace `@relative/path` mentions into an existing composer draft.
pub(super) fn format_composer_with_file_mentions(
    existing: &str,
    mentions: &[String],
) -> Option<String> {
    if mentions.is_empty() {
        return None;
    }
    let joined = mentions.join(" ");
    let next = if existing.trim().is_empty() {
        format!("{joined} ")
    } else if existing.ends_with(char::is_whitespace) {
        format!("{existing}{joined} ")
    } else {
        format!("{existing} {joined} ")
    };
    Some(next)
}

impl super::Chamber {
    /// Remove a staged composer image chip by index without touching disk on the UI thread.
    pub(super) fn remove_staged_image(&mut self, index: usize, cx: &mut Context<Self>) {
        if index < self.staged_images.len() {
            self.staged_images.remove(index);
            cx.notify();
        }
    }

    /// Insert a Markdown quote/reply for `(author, body)` into the composer and focus it.
    pub(super) fn quote_message_into_composer(
        &mut self,
        author: &str,
        body: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let quote = format_quote_reply(author, body);
        let existing = self.input.read(cx).value().to_string();
        let next = if existing.trim().is_empty() {
            quote
        } else if existing.ends_with('\n') {
            format!("{existing}\n{quote}")
        } else {
            format!("{existing}\n\n{quote}")
        };
        let end = next.len();
        self.input.update(cx, |state, cx| {
            state.set_value(next, window, cx);
            state.set_selected_range(end..end, cx);
        });
        window.focus(&self.input.focus_handle(cx), cx);
        self.recompute_completion(cx);
        cx.notify();
    }

    /// Insert workspace `@relative/path` mentions into the composer with clean spacing.
    pub(super) fn insert_file_mentions_into_composer(
        &mut self,
        mentions: &[String],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let existing = self.input.read(cx).value().to_string();
        let Some(next) = format_composer_with_file_mentions(&existing, mentions) else {
            return;
        };
        let end = next.len();
        self.input.update(cx, |state, cx| {
            state.set_value(next, window, cx);
            state.set_selected_range(end..end, cx);
        });
        window.focus(&self.input.focus_handle(cx), cx);
        self.recompute_completion(cx);
        cx.notify();
    }

    /// Stage clipboard-pasted raster images and/or image file paths off the UI thread.
    pub(super) fn stage_pasted_clipboard_media(
        &mut self,
        raw_images: Vec<(Option<String>, Vec<u8>)>,
        image_paths: Vec<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let repo_root = crate::vcs::repo_root_of(&self.path).to_path_buf();
        let expected_path = self.path.clone();
        cx.spawn_in(window, async move |this, cx| {
            let outcome = cx
                .background_executor()
                .spawn(async move {
                    let mut out = crate::workspace_io::DroppedChatOutcome::default();
                    for (hint, bytes) in raw_images {
                        match crate::workspace_io::stage_clipboard_image_bytes(
                            &repo_root,
                            hint.as_deref(),
                            &bytes,
                        ) {
                            Ok(img) => out.staged_images.push(img),
                            Err(err) => out.rejected_reasons.push(err),
                        }
                    }
                    if !image_paths.is_empty() {
                        let from_paths =
                            crate::workspace_io::classify_and_stage_dropped_paths(
                                &repo_root,
                                &image_paths,
                            );
                        out.staged_images.extend(from_paths.staged_images);
                        out.file_mentions.extend(from_paths.file_mentions);
                        out.rejected_reasons.extend(from_paths.rejected_reasons);
                    }
                    out
                })
                .await;
            let _ = this.update_in(cx, |chamber, window, cx| {
                if chamber.path != expected_path {
                    return;
                }
                chamber.apply_dropped_chat_outcome(outcome, window, cx);
            });
        })
        .detach();
    }

    /// Classify and stage dragged-and-dropped paths onto the chat area off the UI thread.
    pub(super) fn handle_dropped_chat_paths(
        &mut self,
        paths: Vec<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.chat_drag_active = false;
        if paths.is_empty() {
            cx.notify();
            return;
        }
        let repo_root = crate::vcs::repo_root_of(&self.path).to_path_buf();
        let expected_path = self.path.clone();
        cx.spawn_in(window, async move |this, cx| {
            let outcome = cx
                .background_executor()
                .spawn(async move {
                    crate::workspace_io::classify_and_stage_dropped_paths(&repo_root, &paths)
                })
                .await;
            let _ = this.update_in(cx, |chamber, window, cx| {
                if chamber.path != expected_path {
                    return;
                }
                chamber.apply_dropped_chat_outcome(outcome, window, cx);
            });
        })
        .detach();
    }

    /// Open a native multi-file image picker (falling back to `fallback_pick_image` when no
    /// portal answers, e.g. under WSL) and stage chosen images off the UI thread.
    pub(super) fn pick_chat_images(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some("Attach images".into()),
        });
        let repo_root = crate::vcs::repo_root_of(&self.path).to_path_buf();
        let expected_path = self.path.clone();
        cx.spawn_in(window, async move |this, cx| {
            let picked: Vec<PathBuf> = match rx.await.ok().and_then(|r| r.ok()) {
                Some(Some(paths)) if !paths.is_empty() => paths,
                Some(Some(_)) | Some(None) => return,
                None => match cx
                    .background_executor()
                    .spawn(async { fallback_pick_image() })
                    .await
                {
                    Some(p) => vec![PathBuf::from(p)],
                    None => {
                        let _ = this.update_in(cx, |chamber, _window, cx| {
                            chamber.show_toast(
                                ToastKind::Warning,
                                "Could not open file picker — paste or drag-and-drop an image instead.",
                                Some(5),
                                cx,
                            );
                        });
                        return;
                    }
                },
            };
            let outcome = cx
                .background_executor()
                .spawn(async move {
                    crate::workspace_io::stage_picked_image_paths(&repo_root, &picked)
                })
                .await;
            let _ = this.update_in(cx, |chamber, window, cx| {
                if chamber.path != expected_path {
                    return;
                }
                chamber.apply_dropped_chat_outcome(outcome, window, cx);
            });
        })
        .detach();
    }

    fn apply_dropped_chat_outcome(
        &mut self,
        outcome: crate::workspace_io::DroppedChatOutcome,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !outcome.staged_images.is_empty() {
            self.staged_images.extend(outcome.staged_images);
        }
        if !outcome.file_mentions.is_empty() {
            self.insert_file_mentions_into_composer(&outcome.file_mentions, window, cx);
        }
        if !outcome.rejected_reasons.is_empty() {
            self.show_toast(
                ToastKind::Warning,
                summarize_media_rejections(&outcome.rejected_reasons),
                Some(5),
                cx,
            );
        }
        cx.notify();
    }

    /// Put `text` in the chat box, park the cursor at its end and focus it.
    ///
    /// The titlebar's "Rename" uses this: `/rename` takes a name, and rather than grow
    /// a modal to ask for one, the menu hands the human a half-typed command in the
    /// surface they already type in.
    pub(super) fn prefill_chat_input(
        &mut self,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let end = text.len();
        self.input.update(cx, |state, cx| {
            state.set_value(text, window, cx);
            state.set_selected_range(end..end, cx);
        });
        window.focus(&self.input.focus_handle(cx), cx);
        cx.notify();
    }

    /// Submit the human's message on Enter (Shift+Enter inserts a newline).
    /// Appends an `Actor::Human` event to the field — the same bus the quarks
    /// use — then re-reads and re-projects so the new row appears immediately.
    pub(super) fn on_input_submit(
        &mut self,
        input: &Entity<TextareaState>,
        event: &InputEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Typing rebuilds the completion card from the live text; it is our own
        // overlay, not the fork's LSP menu, so we drive it from the edit stream.
        if let InputEvent::Change = event {
            self.recompute_completion(cx);
            // `/find …` filters the chat live as it is typed. Any other text leaves
            // the filter alone, so it survives sending the line (Esc clears it).
            let text = input.read(cx).value().to_string();
            if let Some(query) = crate::text::find_query(&text) {
                self.set_chat_filter(query, cx);
            }
            if self.composer_preview_mode {
                cx.on_next_frame(window, move |this, _window, cx: &mut Context<Self>| {
                    let max_offset = this.composer_preview_scroll.max_offset();
                    this.composer_preview_scroll
                        .set_offset(gpui::point(px(0.0), -max_offset.y.abs()));
                    cx.notify();
                });
            }
            cx.notify();
            return;
        }
        let InputEvent::PressEnter { shift, .. } = event else {
            return;
        };
        // A live card claims Enter: it accepts the highlighted row instead of
        // sending the message (Shift+Enter always means newline, never accept).
        if !*shift && self.completion.is_some() {
            self.accept_completion(window, cx);
            return;
        }
        if *shift {
            let (chat_state, last) = self.list_caches.deferred_chat_scroll_end();
            let input = input.clone();
            cx.on_next_frame(window, move |_, window, cx: &mut Context<Self>| {
                input.update(cx, |state, cx| {
                    let pos = state.cursor_position();
                    state.set_cursor_position(pos, window, cx);
                });
                chat_state.scroll_to_reveal_item(last);
                cx.notify();
            });
            return;
        }
        let full = input.read(cx).value().trim().to_string();
        if full.is_empty() && self.staged_images.is_empty() {
            return;
        }

        if !full.is_empty() && self.prompt_history.last().map(|s| s.as_str()) != Some(&full) {
            self.prompt_history.push(full.clone());
        }
        self.history_index = None;
        self.history_draft.clear();
        self.composer_preview_mode = false;

        let body = if full.is_empty() {
            Some(String::new())
        } else {
            // A line may begin with chained UI commands, then a normal message, e.g.
            // "/toggle-roster /clear ping the team". `split_leading_commands_in` peels the
            // leading `/command` tokens; the returned body is the untouched remainder, so a
            // multi-line message (Shift+Enter, a markdown list) keeps its newlines.
            let (mut cmds, mut body) =
                split_leading_commands_with_skills(&full, &self.cached_skill_ids);
            fold_preamble_into_prompt_commands_with_skills(
                &mut cmds,
                &mut body,
                &self.cached_skill_ids,
            );
            for (cmd, args) in &cmds {
                // `/find` is a view filter, not a field event: keep it out of `field.jsonl`.
                if !matches!(cmd.as_str(), "clear" | "resume" | "find" | "search") {
                    let cmd_ev = slash_command_event(cmd, args);
                    self.append_and_reload(cmd_ev, cx);
                }
                match cmd.as_str() {
                    "audit-diff" => self.handle_audit_diff_command(args, cx),
                    "hook" => self.handle_hook_command(args, cx),
                    _ => {
                        self.handle_chat_command(cmd, args, window, cx);
                    }
                }
            }
            body
        };
        let raw_text = match body {
            Some(body) => body,
            None => {
                // Only recognised commands were present (`body` is `None` only when at
                // least one command ran): clear the box and stop before posting nothing.
                // Keep any staged image chips intact so a `/find` doesn't discard them.
                input.update(cx, |state, cx| state.set_value("", window, cx));
                return;
            }
        };
        let staged = std::mem::take(&mut self.staged_images);
        let text = assemble_message_with_staged_images(&raw_text, &staged);

        // Write the raw text with `to: None`, leaving any `@mentions` in the body.
        // The daemon resolves addressees from the body, so ONE message can address
        // several quarks ("@opus do X and @agy do Y") — each is fanned out in turn.
        // (Stripping a single leading mention into `to` would drop the others.)
        let ev = Event::new(Actor::Human, None, Kind::Message { body: text.clone() });
        self.audio_manager.trigger_cue(crate::app::audio::AudioCue::MessageSent);
        input.update(cx, |state, cx| state.set_value("", window, cx));
        self.append_and_reload(ev, cx);

        // Task 7 Step 2: Inform the human if they typed at a mid-turn CLI seat that cannot be interrupted
        let line_mentions = crate::text::line_start_mentions(&text);

        let mut uninterruptible_notices = Vec::new();
        for r in &self.view.roster {
            if r.transport == hadron_lattice::Transport::Cli
                && r.flavor != Some(hadron_lattice::Flavor::Orchestrator)
            {
                let has_live = self
                    .last_live_activities
                    .get(&r.id)
                    .and_then(|a| a.as_ref())
                    .is_some();
                let is_busy =
                    matches!(r.state, QuarkState::Excited | QuarkState::Thinking) || has_live;

                if is_busy {
                    let is_addressed = line_mentions.iter().any(|m| {
                        m.eq_ignore_ascii_case(&r.id)
                            || r.display_name.as_deref().is_some_and(|dn| m.eq_ignore_ascii_case(dn))
                            || m.eq_ignore_ascii_case("team")
                    });

                    if is_addressed {
                        let name = r.display_name.as_deref().unwrap_or(&r.id).to_string();
                        uninterruptible_notices.push(name);
                    }
                }
            }
        }

        for name in uninterruptible_notices {
            self.post_chat_message(
                Actor::Gluon,
                crate::text::uninterruptible_cli_notice(&name),
                cx,
            );
        }

        // The human just spoke — always snap to their new message.
        self.list_caches.scroll_both_to_end();
        cx.notify();
    }

    /// When text is pasted into the chat input, scroll to the cursor position on the next frame.
    ///
    /// A paste action (like Shift+Enter) does not fire an `InputEvent::Change`, so
    /// `InputState`'s internal scroll bounds and the chat view's scroll bounds are not
    /// updated synchronously during the paste turn. Deferring the scroll adjustment
    /// to `window.on_next_frame` ensures that line measurements and input bounds have
    /// updated first, scrolling the viewport directly to the active cursor.
    pub(super) fn on_input_paste(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let input = self.input.clone();
        let (chat_state, last) = self.list_caches.deferred_chat_scroll_end();
        cx.on_next_frame(window, move |_, window, cx: &mut Context<Self>| {
            input.update(cx, |state, cx| {
                let pos = state.cursor_position();
                state.set_cursor_position(pos, window, cx);
            });
            chat_state.scroll_to_reveal_item(last);
            cx.notify();
        });
    }

    /// Rebuild the completion card from the input's current text and cursor.
    /// Sets `self.completion` to `None` when no `@`/`:`/`/` query is live.
    pub(super) fn recompute_completion(&mut self, cx: &mut Context<Self>) {
        let state = self.input.read(cx);
        let text = state.value().to_string();
        let cursor = state.cursor();
        // Source the completion roster from the RESOLVED team, not `self.team`
        // (the raw repo file). Since the catalogue migration, a migrated repo's
        // `team.json` holds only role/state overrides — the full seat definitions
        // live in `self.global` — so reading `self.team.quarks` directly yielded an
        // empty list and only `@team`/`@orchestrator` ever autocompleted. Every
        // other roster consumer already goes through `resolve_team`.
        let quarks: Vec<(String, Option<String>)> = resolve_team(&self.team, &self.global)
            .quarks
            .iter()
            .map(|q| (q.id.0.clone(), q.display_name.clone()))
            .collect();
        let files = self.completion_files.borrow();
        let result = crate::text::completion_candidates_with_skills(
            &text,
            cursor,
            &quarks,
            files.as_slice(),
            &self.sessions,
            &self.cached_skill_ids,
        );
        self.ghost_completion = crate::text::extract_ghost_completion_with_skills(
            &text,
            cursor,
            &self.prompt_history,
            &quarks,
            files.as_slice(),
            &self.cached_skill_ids,
        );
        drop(files);
        self.completion = result.map(|c| {
            self.completion_scroll.scroll_to_item(0);
            CompletionCard {
                start: c.start,
                candidates: c.candidates,
                selected: 0,
            }
        });
    }

    /// Move the card's highlight by `delta`, cycling/wrapping around the list. No-op with no card.
    pub(super) fn move_completion_selection(&mut self, delta: isize, cx: &mut Context<Self>) {
        if let Some(card) = &mut self.completion {
            let len = card.candidates.len();
            if len == 0 {
                return;
            }
            let next = card.selected as isize + delta;
            card.selected = if next < 0 {
                len - 1
            } else if next >= len as isize {
                0
            } else {
                next as usize
            };
            self.completion_scroll.scroll_to_item(card.selected);
            cx.notify();
        }
    }

    /// Navigate prompt submission history using Up/Down arrows when cursor is at the prompt boundary.
    pub(super) fn navigate_prompt_history(
        &mut self,
        delta: isize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.prompt_history.is_empty() {
            return false;
        }
        let n = self.prompt_history.len();
        if delta < 0 {
            let next_idx = match self.history_index {
                None => {
                    self.history_draft = self.input.read(cx).value().to_string();
                    n.saturating_sub(1)
                }
                Some(idx) => idx.saturating_sub(1),
            };
            self.history_index = Some(next_idx);
            let text = self.prompt_history[next_idx].clone();
            let len = text.len();
            self.input.update(cx, |state, cx| {
                state.set_value(&text, window, cx);
                state.set_selected_range(len..len, cx);
            });
            cx.notify();
            true
        } else if delta > 0 {
            if let Some(idx) = self.history_index {
                if idx + 1 < n {
                    let next_idx = idx + 1;
                    self.history_index = Some(next_idx);
                    let text = self.prompt_history[next_idx].clone();
                    let len = text.len();
                    self.input.update(cx, |state, cx| {
                        state.set_value(&text, window, cx);
                        state.set_selected_range(len..len, cx);
                    });
                    cx.notify();
                    true
                } else {
                    self.history_index = None;
                    let text = std::mem::take(&mut self.history_draft);
                    let len = text.len();
                    self.input.update(cx, |state, cx| {
                        state.set_value(&text, window, cx);
                        state.set_selected_range(len..len, cx);
                    });
                    cx.notify();
                    true
                }
            } else {
                false
            }
        } else {
            false
        }
    }

    /// Accept the highlighted row: splice its `new_text` over `input[start..cursor]`
    /// and put the caret just after it. Byte offsets throughout — `cursor()` and
    /// `set_selected_range` are both documented UTF-8, and the cursor is clamped to a
    /// char boundary first, so this cannot slice mid-character (the emoji crash class).
    pub(super) fn accept_completion(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(card) = self.completion.take() else {
            return;
        };
        let Some(cand) = card.candidates.get(card.selected).or_else(|| card.candidates.first())
        else {
            cx.notify();
            return;
        };
        let new_text = cand.new_text.clone();
        let value = self.input.read(cx).value().to_string();
        let raw_cursor = self.input.read(cx).cursor();
        let (new_value, new_cursor) =
            splice_completion_utf8_safe(&value, card.start, raw_cursor, &new_text);
        self.ghost_completion = None;
        self.input.update(cx, |state, cx| {
            state.set_value(new_value, window, cx);
            state.set_selected_range(new_cursor..new_cursor, cx);
        });
        cx.notify();
    }

    /// Accept the inline ghost-text completion suffix when the cursor is at the end of input.
    pub(super) fn accept_ghost_completion(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(ghost) = self.ghost_completion.take() else {
            return false;
        };
        let value = self.input.read(cx).value().to_string();
        let new_value = format!("{value}{ghost}");
        let new_cursor = new_value.len();
        self.input.update(cx, |state, cx| {
            state.set_value(new_value, window, cx);
            state.set_selected_range(new_cursor..new_cursor, cx);
        });
        cx.notify();
        true
    }

    /// Run `/audit-diff` off the UI thread and post a non-waking `Actor::Gluon` notice.
    fn handle_audit_diff_command(&mut self, args: &str, cx: &mut Context<Self>) {
        let repo_root = crate::vcs::repo_root_of(&self.path).to_path_buf();
        let args_owned = args.to_string();
        self.spawn_background_command_notice(
            move || execute_audit_diff_chat_command(&repo_root, &args_owned),
            cx,
        );
    }

    /// Run `/hook` off the UI thread and post a non-waking `Actor::Gluon` notice.
    fn handle_hook_command(&mut self, args: &str, cx: &mut Context<Self>) {
        let repo_root = crate::vcs::repo_root_of(&self.path).to_path_buf();
        let args_owned = args.to_string();
        self.spawn_background_command_notice(
            move || execute_hook_chat_command(&repo_root, &args_owned),
            cx,
        );
    }
}

/// Splice `new_text` over `value[raw_start..raw_cursor]`, clamping both byte
/// offsets downward to valid UTF-8 character boundaries so stale completion
/// offsets can never panic mid-character.
fn splice_completion_utf8_safe(
    value: &str,
    raw_start: usize,
    raw_cursor: usize,
    new_text: &str,
) -> (String, usize) {
    let mut cursor = raw_cursor.min(value.len());
    while cursor > 0 && !value.is_char_boundary(cursor) {
        cursor -= 1;
    }
    let mut start = raw_start.min(cursor);
    while start > 0 && !value.is_char_boundary(start) {
        start -= 1;
    }
    let new_value = format!("{}{}{}", &value[..start], new_text, &value[cursor..]);
    let new_cursor = start + new_text.len();
    (new_value, new_cursor)
}

const AUDIT_DIFF_CHAT_USAGE: &str = "Usage: `/audit-diff [--working-tree | --staged | --base <ref> | --commit <rev>] [--head <ref>] [--liveness] [--strict]`";
const HOOK_CHAT_USAGE: &str = "Usage: `/hook [status | install | uninstall] [--pre-commit | --pre-push | --all] [--strict] [--force] [--json]`";

#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct AuditDiffChatArgs {
    base: Option<String>,
    head: Option<String>,
    staged: bool,
    working_tree: bool,
    commit: Option<String>,
    liveness: bool,
    strict: bool,
    help: bool,
}

fn parse_audit_diff_chat_args(raw: &str) -> Result<AuditDiffChatArgs, String> {
    let mut parsed = AuditDiffChatArgs::default();
    let mut it = raw.split_whitespace().peekable();
    while let Some(tok) = it.next() {
        let (flag, inline) = match tok.split_once('=') {
            Some((f, v)) if f.starts_with("--") => (f, Some(v)),
            _ => (tok, None),
        };
        match flag {
            "-h" | "--help" | "help" => {
                if inline.is_some() {
                    return Err(format!("{flag} does not take a value"));
                }
                parsed.help = true;
            }
            "--staged" | "--cached" => {
                if inline.is_some() {
                    return Err(format!("{flag} does not take a value"));
                }
                parsed.staged = true;
            }
            "--working-tree" | "--wt" => {
                if inline.is_some() {
                    return Err(format!("{flag} does not take a value"));
                }
                parsed.working_tree = true;
            }
            "--liveness" => {
                if inline.is_some() {
                    return Err("--liveness does not take a value".to_string());
                }
                parsed.liveness = true;
            }
            "--strict" => {
                if inline.is_some() {
                    return Err("--strict does not take a value".to_string());
                }
                parsed.strict = true;
            }
            "--base" => {
                let val = match inline {
                    Some(v) => v,
                    None => it
                        .next()
                        .ok_or_else(|| "--base requires a git ref value".to_string())?,
                };
                if val.is_empty() {
                    return Err("--base requires a non-empty git ref".to_string());
                }
                parsed.base = Some(val.to_string());
            }
            "--head" => {
                let val = match inline {
                    Some(v) => v,
                    None => it
                        .next()
                        .ok_or_else(|| "--head requires a git ref value".to_string())?,
                };
                if val.is_empty() {
                    return Err("--head requires a non-empty git ref".to_string());
                }
                parsed.head = Some(val.to_string());
            }
            "--commit" => {
                let val = match inline {
                    Some(v) => v,
                    None => it
                        .next()
                        .ok_or_else(|| "--commit requires a commit ref value".to_string())?,
                };
                if val.is_empty() {
                    return Err("--commit requires a non-empty commit ref".to_string());
                }
                parsed.commit = Some(val.to_string());
            }
            other => return Err(format!("unknown argument `{other}`")),
        }
    }

    if parsed.help {
        return Ok(parsed);
    }
    if parsed.staged && parsed.working_tree {
        return Err("--staged/--cached cannot be combined with --working-tree".to_string());
    }
    if parsed.staged && (parsed.base.is_some() || parsed.head.is_some()) {
        return Err("--staged/--cached cannot be combined with --base or --head".to_string());
    }
    if parsed.working_tree && (parsed.base.is_some() || parsed.head.is_some()) {
        return Err("--working-tree cannot be combined with --base or --head".to_string());
    }
    if parsed.commit.is_some()
        && (parsed.staged || parsed.working_tree || parsed.base.is_some() || parsed.head.is_some())
    {
        return Err("--commit cannot be combined with --base, --head, --staged, or --working-tree".to_string());
    }

    Ok(parsed)
}

fn format_audit_diff_chat_warnings(report: &hadron_gatekeeper::DiffAuditReport) -> Vec<String> {
    let mut lines = Vec::new();
    for w in &report.warnings {
        lines.push(format!(
            "- [{}] ({}:{}) {}",
            w.rule_name, w.file_path, w.line_number, w.snippet
        ));
    }
    for f in &report.red_team.findings {
        let loc = match f.line_number {
            Some(line) => format!(" ({}:{line})", f.file),
            None => format!(" ({})", f.file),
        };
        lines.push(format!(
            "- [red-team/{:?}]{loc} {}",
            f.severity, f.description
        ));
    }
    for l in report.format_liveness_warnings() {
        lines.push(l);
    }
    lines
}

fn execute_audit_diff_chat_command(repo_root: &std::path::Path, args: &str) -> String {
    let parsed = match parse_audit_diff_chat_args(args) {
        Ok(p) => p,
        Err(err) => return format!("**audit-diff**: {err}\n{AUDIT_DIFF_CHAT_USAGE}"),
    };
    if parsed.help {
        return format!(
            "{AUDIT_DIFF_CHAT_USAGE}\n\
             - Default scope: branch diff against the repo default branch (`<base>...HEAD`).\n\
             - `--working-tree` / `--staged` / `--commit <rev>` select uncommitted, staged, or single-commit diffs.\n\
             - `--liveness` enables opt-in Rule 1 caller liveness checks; `--strict` fails on warnings."
        );
    }
    let scope = if let Some(rev) = parsed.commit {
        hadron_gluon::merge::DiffScope::Commit { rev }
    } else if parsed.staged {
        hadron_gluon::merge::DiffScope::Staged
    } else if parsed.working_tree {
        hadron_gluon::merge::DiffScope::WorkingTree
    } else {
        let base = parsed
            .base
            .unwrap_or_else(|| hadron_gluon::worktree::default_branch(repo_root));
        match parsed.head {
            Some(head) => hadron_gluon::merge::DiffScope::Range { base, head },
            None => hadron_gluon::merge::DiffScope::Branch { base },
        }
    };
    let scope_desc = scope.describe();
    match hadron_gluon::merge::audit_diff_with_scope_with_liveness(
        repo_root,
        &scope,
        parsed.liveness,
    ) {
        hadron_gluon::merge::StructuredDiffAudit::Report(report) => {
            if let Some(rejection) = report.rejection("audit-diff") {
                return format!("**audit-diff blocked** ({scope_desc}):\n\n{rejection}");
            }
            let warn_count = report.total_warning_count();
            if warn_count > 0 {
                let warning_lines = format_audit_diff_chat_warnings(&report).join("\n");
                if parsed.strict {
                    format!(
                        "**audit-diff blocked (`--strict`)** ({scope_desc}) — {warn_count} warning(s):\n{warning_lines}"
                    )
                } else {
                    format!(
                        "**audit-diff clean with {warn_count} warning(s)** ({scope_desc}):\n{warning_lines}"
                    )
                }
            } else {
                format!(
                    "**audit-diff clean** ({scope_desc}) — RedTeamAuditor and InvariantLinter found nothing blocking."
                )
            }
        }
        hadron_gluon::merge::StructuredDiffAudit::RuleError(err) => {
            format!("**audit-diff rule error** ({scope_desc}): {err}")
        }
        hadron_gluon::merge::StructuredDiffAudit::Unavailable(err) => {
            format!("**audit-diff unavailable** ({scope_desc}): {err}")
        }
    }
}

fn execute_hook_chat_command(repo_root: &std::path::Path, args: &str) -> String {
    let argv: Vec<String> = std::iter::once("hook".to_string())
        .chain(args.split_whitespace().map(str::to_string))
        .collect();
    let parsed = match hadron_gluon::hooks::parse_hook_args(argv) {
        Ok(p) => p,
        Err(err) => return format!("**hook**: {err}\n{HOOK_CHAT_USAGE}"),
    };
    if parsed.help {
        return format!(
            "{HOOK_CHAT_USAGE}\n\
             - `status` (default): inspect `pre-commit` and `pre-push` managed audit hooks.\n\
             - `install`: install or update marker-delimited hook blocks without clobbering user hooks.\n\
             - `uninstall`: remove only Hadron's managed block and restore user scripts."
        );
    }
    let (code, output) = hadron_gluon::hooks::execute_hook_cli(&parsed, repo_root);
    let trimmed = output.trim();
    if parsed.json {
        return format!("```json\n{trimmed}\n```");
    }
    if trimmed.is_empty() {
        if code == 0 {
            "**hook**: ok".to_string()
        } else {
            format!("**hook**: failed (exit {code})")
        }
    } else {
        trimmed.to_string()
    }
}

/// Launch the chamber window against a field file path.
/// Peel the `/command` lines out of a submitted chat message. Returns the commands to
/// run in order — each as `(name, args)` — and the leftover message body.
///
/// A command is recognised at the start of **any line**, not only the first. It used to
/// be leading-only, which meant typing a paragraph and then `/team-brainstorm …` on its
/// own line silently posted the whole thing as chat and excited nobody. Two guards keep
/// that permissiveness honest:
///
/// - the token after the slash must be a name in [`crate::text::COMMANDS`], so a path
///   (`/usr/bin/foo`) or a stray slash stays ordinary text; and
/// - a line inside a ``` fence is never a command, because the human wrote it literally.
///   (The mention pass follows the same rule — see `color-mentions-ignores-code-blocks`.)
///
/// [`Arity::None`] commands chain with each other and with text on the same line;
/// [`Arity::Line`] commands take the rest of *their own line*, and following lines are
/// still scanned. Body lines are kept verbatim, so internal newlines, indentation and
/// markdown survive — the body is never rebuilt from whitespace-split tokens. `body` is
/// `None` when nothing but commands remain, which is how the caller knows to clear the
/// box and post nothing.
///
/// **A command absent from [`crate::text::COMMANDS`] is not "unhandled" — it is posted
/// as chat.** That was the whole failure mode when the parser kept its own lists:
/// `handle_chat_command` could have a perfectly good arm for a command that never
/// reached it. The table is now the single source of truth for the menu and for this
/// parser both; the remaining un-checkable link is the `match` in `handle_chat_command`,
/// which `every_listed_command_is_handled` guards.
/// Formats a slash command invocation into a `Kind::Command` event for the field log.
pub(crate) fn slash_command_event(cmd: &str, args: &str) -> Event {
    let full_cmd = if args.is_empty() {
        format!("/{cmd}")
    } else {
        format!("/{cmd} {args}")
    };
    Event::new(
        Actor::Human,
        None,
        Kind::Command {
            cmd: full_cmd,
            exit: 0,
            out_summary: String::new(),
        },
    )
}

fn split_chained_line_command<'a>(
    tail: &'a str,
    custom_skills: &[String],
) -> (&'a str, &'a str) {
    let bytes = tail.as_bytes();
    let mut idx = 0;
    while idx < bytes.len() {
        if bytes[idx] == b'/' && (idx == 0 || bytes[idx - 1].is_ascii_whitespace()) {
            let candidate = &tail[idx + 1..];
            let end = candidate
                .find(char::is_whitespace)
                .unwrap_or(candidate.len());
            let name = &candidate[..end];
            if !name.is_empty() && crate::text::command_with_skills(name, custom_skills).is_some() {
                return (tail[..idx].trim(), &tail[idx..]);
            }
        }
        idx += 1;
    }
    (tail.trim(), "")
}

#[cfg(test)]
pub(super) fn split_leading_commands(full: &str) -> (Vec<(String, String)>, Option<String>) {
    split_leading_commands_in(full, None)
}

#[cfg_attr(not(test), allow(dead_code))]
pub(super) fn split_leading_commands_in(
    full: &str,
    repo_root: Option<&std::path::Path>,
) -> (Vec<(String, String)>, Option<String>) {
    let custom_skills = crate::text::custom_skill_names(repo_root);
    split_leading_commands_with_skills(full, &custom_skills)
}

pub(super) fn split_leading_commands_with_skills(
    full: &str,
    custom_skills: &[String],
) -> (Vec<(String, String)>, Option<String>) {
    let mut cmds = Vec::new();
    let mut body_lines: Vec<&str> = Vec::new();
    let mut in_fence = false;
    let mut prev_stripped_command = false;

    // An UNBALANCED fence must not suppress commands. With a single stray ``` —
    // easily typed, and common when pasting a fragment — a toggle-on-first-sight
    // parser flips `in_fence` and never flips it back, so every command below it
    // is silently swallowed into the body. That is exactly the "offered but
    // becomes chat" failure this parser exists to prevent, reached by a different
    // door. So: fences only mask when they come in pairs. An odd count means the
    // human did not really fence anything, and we parse the message as prose.
    let fenced = full
        .lines()
        .filter(|l| l.trim_start().starts_with("```"))
        .count()
        % 2
        == 0;

    // Indexed rather than a plain `for line in full.lines()` because `Arity::Body`
    // needs to grab every line AFTER the current one, verbatim — something only
    // an index into the whole line list can answer.
    let lines: Vec<&str> = full.lines().collect();
    let mut i = 0;
    'lines: while i < lines.len() {
        let line = lines[i];
        if fenced && line.trim_start().starts_with("```") {
            in_fence = !in_fence;
            body_lines.push(line);
            prev_stripped_command = false;
            i += 1;
            continue;
        }
        if in_fence {
            body_lines.push(line);
            prev_stripped_command = false;
            i += 1;
            continue;
        }

        // Peel every command at the head of this line. `consumed` distinguishes
        // "this line began with a command" from "this line is plain text": only in
        // the first case may we push the trimmed remainder, since trimming a plain
        // line would eat markdown indentation.
        let mut rest = line;
        let mut consumed = false;
        loop {
            let head = rest.trim_start();
            let mut leading_mention = None;
            let check_head = if head.starts_with('@') {
                if let Some(space_idx) = head.find(char::is_whitespace) {
                    let candidate_target = &head[..space_idx];
                    if space_idx + 1 < head.len() && head[space_idx..].trim_start().starts_with('/') {
                        leading_mention = Some(candidate_target);
                        head[space_idx..].trim_start()
                    } else {
                        head
                    }
                } else {
                    head
                }
            } else {
                head
            };

            let tok_end = check_head.find(char::is_whitespace).unwrap_or(check_head.len());
            let raw_cmd_name = check_head[..tok_end].strip_prefix('/').filter(|c| !c.is_empty());
            let Some((resolved_name, cmd)) = raw_cmd_name.and_then(|name| {
                crate::text::command_with_skills(name, custom_skills).map(|c| (name, c))
            }) else {
                break;
            };
            let cmd_name = if cmd.name.is_empty() {
                resolved_name
            } else {
                cmd.name
            };
            consumed = true;
            match cmd.arity {
                crate::text::Arity::None => {
                    cmds.push((cmd_name.to_string(), String::new()));
                    rest = &check_head[tok_end..];
                }
                crate::text::Arity::Line => {
                    let (raw_args, next_rest) =
                        split_chained_line_command(&check_head[tok_end..], custom_skills);
                    let args = match leading_mention {
                        Some(mention) if raw_args.is_empty() => mention.to_string(),
                        Some(mention) => format!("{mention} {raw_args}"),
                        None => raw_args.to_string(),
                    };
                    cmds.push((cmd_name.to_string(), args));
                    rest = next_rest;
                    if rest.is_empty() {
                        break;
                    }
                }
                crate::text::Arity::Body => {
                    let first = check_head[tok_end..].trim();
                    let first_arg = match leading_mention {
                        Some(mention) if first.is_empty() => mention.to_string(),
                        Some(mention) => format!("{mention} {first}"),
                        None => first.to_string(),
                    };
                    let mut body_end = lines.len();
                    if cmd_name != "add-skill"
                        && !(cmd_name == "template"
                            && first.split_whitespace().next() == Some("save"))
                    {
                        let mut scan_fence = false;
                        for (idx, next_line) in lines.iter().enumerate().skip(i + 1) {
                            if fenced && next_line.trim_start().starts_with("```") {
                                scan_fence = !scan_fence;
                                continue;
                            }
                            if scan_fence {
                                continue;
                            }
                            let next_head = next_line.trim_start();
                            let next_check = if next_head.starts_with('@') {
                                if let Some(sp) = next_head.find(char::is_whitespace) {
                                    if sp + 1 < next_head.len()
                                        && next_head[sp..].trim_start().starts_with('/')
                                    {
                                        next_head[sp..].trim_start()
                                    } else {
                                        next_head
                                    }
                                } else {
                                    next_head
                                }
                            } else {
                                next_head
                            };
                            let next_tok_end = next_check
                                .find(char::is_whitespace)
                                .unwrap_or(next_check.len());
                            let next_raw = next_check[..next_tok_end]
                                .strip_prefix('/')
                                .filter(|c| !c.is_empty());
                            if next_raw
                                .and_then(|name| crate::text::command_with_skills(name, custom_skills))
                                .is_some()
                            {
                                body_end = idx;
                                break;
                            }
                        }
                    }
                    let arg = if i + 1 < body_end {
                        if first_arg.is_empty() {
                            lines[i + 1..body_end].join("\n")
                        } else {
                            format!("{first_arg}\n{}", lines[i + 1..body_end].join("\n"))
                        }
                    } else {
                        first_arg
                    };
                    cmds.push((cmd_name.to_string(), arg));
                    prev_stripped_command = true;
                    if body_end < lines.len() {
                        i = body_end;
                        continue 'lines;
                    }
                    break 'lines;
                }
            }
        }

        match (consumed, rest.trim().is_empty()) {
            (true, true) => {
                prev_stripped_command = true;
            }
            (true, false) => {
                body_lines.push(rest.trim());
                prev_stripped_command = false;
            }
            (false, true) => {
                // Preserve blank lines in prose so paragraph/list spacing matches Composer Preview 1:1.
                // Collapse only a redundant blank line directly following a stripped command line.
                if !(prev_stripped_command
                    && body_lines.last().is_some_and(|l| l.trim().is_empty()))
                {
                    body_lines.push(line);
                }
                prev_stripped_command = false;
            }
            (false, false) => {
                body_lines.push(line);
                prev_stripped_command = false;
            }
        }
        i += 1;
    }

    while body_lines.first().is_some_and(|l| l.trim().is_empty()) {
        body_lines.remove(0);
    }
    while body_lines.last().is_some_and(|l| l.trim().is_empty()) {
        body_lines.pop();
    }
    let body = (!body_lines.is_empty()).then(|| body_lines.join("\n"));
    (cmds, body)
}

/// When the human writes preamble context (e.g. a fenced quote or paragraph) above a
/// prompt-dispatching `Arity::Body` slash command (such as `/team-debate`, `/debate`,
/// `/team-brainstorm`, `/brainstorm`, `/goal`), fold that preamble into the command's
/// argument so a single unified message is posted with the full context rather than
/// splitting into two concurrent messages where the preamble lacks the `@mention`.
#[cfg_attr(not(test), allow(dead_code))]
pub(super) fn fold_preamble_into_prompt_commands(
    cmds: &mut [(String, String)],
    body: &mut Option<String>,
    repo_root: Option<&std::path::Path>,
) {
    let custom_skills = crate::text::custom_skill_names(repo_root);
    fold_preamble_into_prompt_commands_with_skills(cmds, body, &custom_skills);
}

pub(super) fn fold_preamble_into_prompt_commands_with_skills(
    cmds: &mut [(String, String)],
    body: &mut Option<String>,
    custom_skills: &[String],
) {
    if body.is_none() {
        return;
    }
    let target_cmd = cmds.iter_mut().find(|(cmd, args)| {
        if cmd == "team" && args.trim().is_empty() {
            return false;
        }
        !matches!(
            cmd.as_str(),
            "add-skill"
                | "learn"
                | "learn-global"
                | "learn-std-model"
                | "learn-std-model-global"
                | "settle"
                | "adr"
                | "loop"
                | "scout"
        ) && crate::text::command_with_skills(cmd, custom_skills)
            .is_some_and(|c| c.arity == crate::text::Arity::Body)
    });
    if let Some((_, args)) = target_cmd {
        if let Some(preamble) = body.take() {
            if args.trim().is_empty() {
                *args = preamble;
            } else {
                *args = format!("{}\n\n{preamble}", args.trim());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The titlebar menu's "New Session" and "Rename" are wrappers over `/clear` and
    /// `/rename`. Nothing in the type system ties the menu to the table, so renaming
    /// either row would leave a menu item that silently does nothing — this is the
    /// guard for that.
    #[test]
    fn the_titlebar_menu_wraps_commands_that_exist() {
        assert!(crate::text::command("clear").is_some(), "New Session drives /clear");
        let rename = crate::text::command("rename").expect("Rename drives /rename");
        // "Rename" prefills `/rename ` rather than running it, because the command
        // takes an argument. If that ever stops being true, the prefill is wrong.
        assert_eq!(rename.arity, crate::text::Arity::Line);
    }

    #[test]
    fn test_split_leading_commands_exit() {
        let (cmds, body) = split_leading_commands("/exit");
        assert_eq!(cmds, vec![("exit".to_string(), "".to_string())]);
        assert_eq!(body, None);

        let (cmds, body) = split_leading_commands("/quit");
        assert_eq!(cmds, vec![("quit".to_string(), "".to_string())]);
        assert_eq!(body, None);
    }

    #[test]
    fn test_split_leading_commands_rename_and_resume() {
        let (cmds, body) = split_leading_commands("/rename bugfix-router");
        assert_eq!(cmds, vec![("rename".to_string(), "bugfix-router".to_string())]);
        assert_eq!(body, None);

        let (cmds, body) = split_leading_commands("/resume 20260201_000000");
        assert_eq!(cmds, vec![("resume".to_string(), "20260201_000000".to_string())]);
        assert_eq!(body, None);
    }

    /// The reported bug: a command typed on its own line *after* some prose was
    /// swept into the message body and excited nobody.
    #[test]
    fn a_command_on_a_later_line_runs_and_the_prose_still_posts() {
        let (cmds, body) = split_leading_commands(
            "here are my thoughts\n/team-brainstorm commands, suggest improvements\nand a closing line",
        );
        assert_eq!(
            cmds,
            vec![(
                "team-brainstorm".to_string(),
                "commands, suggest improvements\nand a closing line".to_string()
            )]
        );
        assert_eq!(
            body.as_deref(),
            Some("here are my thoughts"),
            "the preamble prose is still posted"
        );
    }

    #[test]
    fn multiline_slash_commands_capture_entire_body_without_splitting() {
        let input = "/brainstorm @orchestrator Let's brainstorm: features and tools.\nProvide full list.\n- item 1\n- item 2";
        let (cmds, body) = split_leading_commands(input);
        assert_eq!(
            cmds,
            vec![(
                "brainstorm".to_string(),
                "@orchestrator Let's brainstorm: features and tools.\nProvide full list.\n- item 1\n- item 2".to_string()
            )]
        );
        assert_eq!(body, None, "multiline body must not split into a second message");

        let input_goal = "/goal Build user authentication\nRequirements:\n1. JWT\n2. OAuth";
        let (cmds_goal, body_goal) = split_leading_commands(input_goal);
        assert_eq!(
            cmds_goal,
            vec![(
                "goal".to_string(),
                "Build user authentication\nRequirements:\n1. JWT\n2. OAuth".to_string()
            )]
        );
        assert_eq!(body_goal, None);

        let input_learn = "/learn GPUI Coordinate Systems\nAbsolute overlays must omit left_0.\nSee invariants.";
        let (cmds_learn, body_learn) = split_leading_commands(input_learn);
        assert_eq!(
            cmds_learn,
            vec![(
                "learn".to_string(),
                "GPUI Coordinate Systems\nAbsolute overlays must omit left_0.\nSee invariants.".to_string()
            )]
        );
        assert_eq!(body_learn, None);
    }

    /// A human quoting a command in a fence wrote it literally; running it would be
    /// the same class of bug as substituting an `@mention` inside backticks.
    #[test]
    fn a_command_inside_a_fence_stays_text() {
        let (cmds, body) = split_leading_commands("look:\n```\n/clear\n```\ndone");
        assert!(cmds.is_empty(), "fenced command must not run: {cmds:?}");
        assert_eq!(body.as_deref(), Some("look:\n```\n/clear\n```\ndone"));
    }

    /// An unbalanced fence must not silently swallow the commands below it —
    /// found in review of `c3b978d`, and the same failure class the table fixes.
    #[test]
    fn an_unclosed_fence_does_not_swallow_later_commands() {
        let unclosed = "```\nsome code, never closed\n/team-brainstorm ship it\nmore text";
        let (cmds, body) = split_leading_commands(unclosed);
        assert_eq!(
            cmds,
            vec![("team-brainstorm".to_string(), "ship it\nmore text".to_string())],
            "a stray ``` must not suppress a real command"
        );
        assert_eq!(body.as_deref(), Some("```\nsome code, never closed"));

        // A balanced pair still masks, which is the whole point of the guard.
        let closed = "```\n/clear\n```\nafter";
        let (cmds, _) = split_leading_commands(closed);
        assert!(cmds.is_empty(), "a closed fence still protects its contents: {cmds:?}");
    }

    /// Only names in the table are commands, so a path is not one.
    #[test]
    fn a_slash_that_is_not_a_command_stays_text() {
        let (cmds, body) = split_leading_commands("/usr/bin/env is where it lives");
        assert!(cmds.is_empty(), "a path must not parse as a command: {cmds:?}");
        assert_eq!(body.as_deref(), Some("/usr/bin/env is where it lives"));

        let (cmds, _) = split_leading_commands("/teamwork-preview how does this work?");
        assert!(
            cmds.is_empty(),
            "a retired command is text again, not a silent no-op: {cmds:?}"
        );
    }

    /// Zero-arg commands chained on one line, ahead of a message — the behaviour the
    /// original parser had, kept.
    #[test]
    fn zero_arg_commands_chain_ahead_of_a_message() {
        let (cmds, body) = split_leading_commands("/toggle-roster /toggle-inspector ping the team");
        assert_eq!(
            cmds,
            vec![
                ("toggle-roster".to_string(), String::new()),
                ("toggle-inspector".to_string(), String::new()),
            ]
        );
        assert_eq!(body.as_deref(), Some("ping the team"));
    }

    /// Plain prose keeps its indentation — the body is never rebuilt from tokens.
    #[test]
    fn an_indented_body_line_keeps_its_indentation() {
        let (_, body) = split_leading_commands("/clear\n- one\n    - nested");
        assert_eq!(body.as_deref(), Some("- one\n    - nested"));
    }

    /// Regression test for chat multiline / blank-line stripping on submit:
    /// blank lines outside code fences must survive verbatim so sent messages match
    /// Composer Preview 1:1 instead of collapsing paragraphs and bullet lists line-after-line.
    #[test]
    fn split_leading_commands_preserves_blank_lines_paragraphs_and_lists() {
        let prose = "Intro paragraph.\n\nSecond paragraph:\n\n- point one\n  - nested point\n- point two\n\nClosing line.";
        let (cmds, body) = split_leading_commands(prose);
        assert!(cmds.is_empty());
        assert_eq!(body.as_deref(), Some(prose));

        // Multiple intentional blank lines and numbered lists stay intact.
        let numbered = "Header\n\n1. First\n\n2. Second\n\n\nAfter gap";
        let (cmds, body) = split_leading_commands(numbered);
        assert!(cmds.is_empty());
        assert_eq!(body.as_deref(), Some(numbered));

        // Leading/trailing blank lines around a stripped slash command are trimmed,
        // while interior paragraph breaks survive.
        let with_leading_cmd = "/clear\n\nFirst para\n\nSecond para\n\n";
        let (cmds, body) = split_leading_commands(with_leading_cmd);
        assert_eq!(cmds, vec![("clear".to_string(), String::new())]);
        assert_eq!(body.as_deref(), Some("First para\n\nSecond para"));

        // A command spliced between two paragraphs collapses only the extra blank line
        // left behind by removing the command line itself.
        let with_mid_cmd = "Para one\n\n/toggle-roster\n\nPara two";
        let (cmds, body) = split_leading_commands(with_mid_cmd);
        assert_eq!(cmds, vec![("toggle-roster".to_string(), String::new())]);
        assert_eq!(body.as_deref(), Some("Para one\n\nPara two"));

        // Whitespace-only lines around a command still yield `None`.
        let (cmds, body) = split_leading_commands("\n  \n/clear\n   \n");
        assert_eq!(cmds, vec![("clear".to_string(), String::new())]);
        assert_eq!(body, None);

        // Blank lines inside code fences remain untouched alongside prose blank lines.
        let fenced = "Before:\n\n```rust\nfn a() {}\n\nfn b() {}\n```\n\nAfter.";
        let (cmds, body) = split_leading_commands(fenced);
        assert!(cmds.is_empty());
        assert_eq!(body.as_deref(), Some(fenced));
    }

    /// `Arity::Body` captures every remaining line verbatim, newlines and
    /// interior indentation intact — a front-matter block's indentation must
    /// survive, or the skill file `/add-skill` writes is broken.
    #[test]
    fn arity_body_captures_every_remaining_line_verbatim() {
        let msg = "/add-skill my-skill\n---\nname: my-skill\n---\n  indented step\nlast line";
        let (cmds, body) = split_leading_commands(msg);
        assert_eq!(cmds.len(), 1);
        assert_eq!(cmds[0].0, "add-skill");
        assert_eq!(
            cmds[0].1,
            "my-skill\n---\nname: my-skill\n---\n  indented step\nlast line"
        );
        // Every line was consumed into the command's argument — nothing is
        // left over for the message box to keep.
        assert_eq!(body, None);
    }

    /// The bug the outer-loop break exists to prevent: `Arity::Line` only
    /// breaks its own line's inner loop, so a command on a *later* line still
    /// runs. `Arity::Body` must break the whole scan — a `/help` typed on a
    /// later line, inside what the human meant as skill content, must NOT run
    /// as a second command; it is just a line of the body.
    #[test]
    fn arity_body_stops_the_outer_scan_so_a_later_command_look_alike_is_swallowed() {
        let msg = "/add-skill my-skill\nsome content\n/help\nmore content";
        let (cmds, body) = split_leading_commands(msg);
        assert_eq!(cmds, vec![("add-skill".to_string(), "my-skill\nsome content\n/help\nmore content".to_string())]);
        assert_eq!(body, None);
    }

    /// Text before an `Arity::Body` command on an earlier line is ordinary
    /// body text, exactly as for the other arities.
    #[test]
    fn arity_body_does_not_disturb_body_text_on_earlier_lines() {
        let msg = "a preamble line\n/add-skill my-skill\nthe content";
        let (cmds, body) = split_leading_commands(msg);
        assert_eq!(cmds, vec![("add-skill".to_string(), "my-skill\nthe content".to_string())]);
        assert_eq!(body.as_deref(), Some("a preamble line"));
    }

    /// With nothing after the command on its own line, the argument is just
    /// that first line — the same shape `Arity::Line` would produce.
    #[test]
    fn arity_body_with_no_following_lines_is_just_the_first_line() {
        let (cmds, body) = split_leading_commands("/add-skill @path/to/file.md");
        assert_eq!(cmds, vec![("add-skill".to_string(), "@path/to/file.md".to_string())]);
        assert_eq!(body, None);
    }

    #[test]
    fn goal_and_loop_commands_split_correctly() {
        let (cmds, body) = split_leading_commands("/goal Build user auth with JWT");
        assert_eq!(cmds, vec![("goal".to_string(), "Build user auth with JWT".to_string())]);
        assert_eq!(body, None);

        let (cmds2, body2) = split_leading_commands("/loop 5 fix compiler errors");
        assert_eq!(cmds2, vec![("loop".to_string(), "5 fix compiler errors".to_string())]);
        assert_eq!(body2, None);
    }

    /// **The guard that closes the loop the compiler cannot.** `COMMANDS` is the
    /// source of truth for the menu and this parser, but `handle_chat_command`'s
    /// `match` is plain control flow — nothing makes a table entry have an arm. This
    /// restates the handled set as a literal so that adding a row to `COMMANDS`
    /// without an arm fails the gate instead of shipping another silent no-op.
    ///
    /// Keep this list in sync with the `match` in `app::actions`, and nowhere else:
    /// it is a guard, not a second source.
    #[test]
    fn every_listed_command_is_handled() {
        const HANDLED: &[&str] = &[
            "help",
            "commands",
            "skills",
            "vocabulary",
            "exit",
            "quit",
            "toggle-roster",
            "toggle-inspector",
            "projects",
            "open",
            "clear",
            "goal",
            "loop",
            "schedule",
            "team-brainstorm",
            "brainstorm",
            "debate",
            "team-debate",
            "settle",
            "adr",
            "writing-plans",
            "executing-plans",
            "reviewing-work",
            "dispatching-parallel-agents",
            "finishing-a-development-branch",
            "receiving-code-review",
            "requesting-code-review",
            "subagent-driven-development",
            "systematic-debugging",
            "test-driven-development",
            "using-git-worktrees",
            "using-superpowers",
            "verification-before-completion",
            "writing-skills",
            "toggle",
            "bench",
            "unbench",
            "rename",
            "resume",
            "reboot",
            "approve",
            "deny",
            "limit",
            "reset-energy",
            "learn",
            "learn-global",
            "learn-std-model",
            "learn-std-model-global",
            "gate-status",
            "abandon",
            "status",
            "mode",
            "whoami",
            "nucleus",
            "health",
            "sessions",
            "clear-history",
            "spend",
            "budget",
            "find",
            "search",
            "diff",
            "export",
            "add-skill",
            "retry",
            "doctor",
            "bridge",
            "cli",
            "prune",
            "compact-nucleus",
            "stop",
            "kill",
            "gate-cancel",
            "revert",
            "unabandon",
            "theme",
            "stats",
            "eval",
            "team",
            "git-init",
            "git-status",
            "git-log",
            "push",
            "pr",
            "release",
            "absorb",
            "security-review",
            "security",
            "architecture-audit",
            "arch",
            "code-review",
            "chaos-testing",
            "chaos-test",
            "test-engineering",
            "performance-audit",
            "perf-audit",
            "optimize",
            "code-simplification",
            "simplify",
            "refactor",
            "api-design",
            "contract",
            "incident-investigation",
            "triage",
            "investigate",
            "memory-curation",
            "curate-memory",
            "migration-deprecation",
            "deprecate",
            "benchmarking",
            "benchmark",
            "doc-drift-audit",
            "upgrade",
            "review",
            "replay",
            "fork-field",
            "team-review",
            "bakeoff",
            "grill-me",
            "research",
            "home",
            "note",
            "mood",
            "canvas",
            "intercom",
            "dream",
            "timelapse",
            "radar",
            "baseline",
            "preview-rebase",
            "scout",
            "clip",
            "template",
            "rules",
            "audit-diff",
            "hook",
        ];
        for cmd in crate::text::COMMANDS {
            assert!(
                HANDLED.contains(&cmd.name),
                "/{} is in COMMANDS but has no arm in handle_chat_command — \
                 it would be offered by the menu and silently do nothing",
                cmd.name
            );
        }
        for name in HANDLED {
            assert!(
                crate::text::command(name).is_some(),
                "handle_chat_command has an arm for /{name}, which is not in COMMANDS — \
                 the arm is unreachable"
            );
        }
    }

    /// Every command in the table round-trips through the parser with its declared
    /// arity. Proves the parser reads the table rather than a copy of it.
    #[test]
    fn every_command_in_the_table_parses() {
        for cmd in crate::text::COMMANDS {
            let line = format!("/{} some argument", cmd.name);
            let (cmds, body) = split_leading_commands(&line);
            assert_eq!(cmds.len(), 1, "/{} did not parse", cmd.name);
            assert_eq!(cmds[0].0, cmd.name);
            match cmd.arity {
                crate::text::Arity::Line => {
                    assert_eq!(cmds[0].1, "some argument", "/{} lost its argument", cmd.name);
                    assert_eq!(body, None);
                }
                crate::text::Arity::None => {
                    assert_eq!(cmds[0].1, "", "/{} must take no argument", cmd.name);
                    assert_eq!(body.as_deref(), Some("some argument"));
                }
                crate::text::Arity::Body => {
                    assert_eq!(cmds[0].1, "some argument", "/{} lost its argument", cmd.name);
                    assert_eq!(body, None);
                }
            }
        }
    }

    #[test]
    fn split_leading_commands_handles_leading_mentions() {
        let (cmds, body) = split_leading_commands("@team /brainstorm");
        assert_eq!(cmds, vec![("brainstorm".to_string(), "@team".to_string())]);
        assert_eq!(body, None);

        let (cmds2, body2) = split_leading_commands("@Sonnet /writing-plans fix the bug");
        assert_eq!(cmds2, vec![("writing-plans".to_string(), "@Sonnet fix the bug".to_string())]);
        assert_eq!(body2, None);
    }

    #[test]
    fn test_prompt_history_navigation_logic() {
        let history = vec![
            "cargo check".to_string(),
            "/stats".to_string(),
            "implement new feature".to_string(),
        ];
        let n = history.len();
        let mut history_index: Option<usize> = None;
        let mut draft = "in-progress draft".to_string();

        // 1. Move Up from draft: saves draft, sets index to n - 1 (2)
        let idx = match history_index {
            None => n.saturating_sub(1),
            Some(i) => i.saturating_sub(1),
        };
        history_index = Some(idx);
        assert_eq!(history_index, Some(2));
        assert_eq!(history[idx], "implement new feature");

        // 2. Move Up again: index 2 -> 1
        let idx = match history_index {
            None => n.saturating_sub(1),
            Some(i) => i.saturating_sub(1),
        };
        history_index = Some(idx);
        assert_eq!(history_index, Some(1));
        assert_eq!(history[idx], "/stats");

        // 3. Move Up again: index 1 -> 0
        let idx = match history_index {
            None => n.saturating_sub(1),
            Some(i) => i.saturating_sub(1),
        };
        history_index = Some(idx);
        assert_eq!(history_index, Some(0));
        assert_eq!(history[idx], "cargo check");

        // 4. Move Down: index 0 -> 1
        if let Some(i) = history_index {
            if i + 1 < n {
                history_index = Some(i + 1);
            }
        }
        assert_eq!(history_index, Some(1));
        assert_eq!(history[history_index.unwrap()], "/stats");

        // 5. Move Down: index 1 -> 2
        if let Some(i) = history_index {
            if i + 1 < n {
                history_index = Some(i + 1);
            }
        }
        assert_eq!(history_index, Some(2));
        assert_eq!(history[history_index.unwrap()], "implement new feature");

        // 6. Move Down past newest: restores draft, history_index becomes None
        let mut restored = String::new();
        if let Some(i) = history_index {
            if i + 1 < n {
                history_index = Some(i + 1);
            } else {
                history_index = None;
                restored = std::mem::take(&mut draft);
            }
        }
        assert_eq!(history_index, None);
        assert_eq!(restored, "in-progress draft");
    }

    #[test]
    fn test_slash_command_event_formatting() {
        let ev1 = slash_command_event("toggle-roster", "");
        assert_eq!(ev1.from, Actor::Human);
        assert_eq!(ev1.to, None);
        match ev1.kind {
            Kind::Command { cmd, exit, out_summary } => {
                assert_eq!(cmd, "/toggle-roster");
                assert_eq!(exit, 0);
                assert_eq!(out_summary, "");
            }
            other => panic!("expected Kind::Command, got {other:?}"),
        }

        let ev2 = slash_command_event("mode", "bypass");
        assert_eq!(ev2.from, Actor::Human);
        assert_eq!(ev2.to, None);
        match ev2.kind {
            Kind::Command { cmd, exit, out_summary } => {
                assert_eq!(cmd, "/mode bypass");
                assert_eq!(exit, 0);
                assert_eq!(out_summary, "");
            }
            other => panic!("expected Kind::Command, got {other:?}"),
        }
    }

    #[test]
    fn split_leading_commands_in_discovers_repo_custom_skill_and_chains_line_commands() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let skills_dir = tmp.path().join(".hadron").join("skills");
        std::fs::create_dir_all(&skills_dir).expect("create skills dir");
        std::fs::write(
            skills_dir.join("joke.md"),
            "---\nname: joke\n---\nTell a joke.\n",
        )
        .expect("write joke.md");

        let (cmds, body) =
            split_leading_commands_in("/joke @Agy tell me a rust pun", Some(tmp.path()));
        assert_eq!(
            cmds,
            vec![("joke".to_string(), "@Agy tell me a rust pun".to_string())]
        );
        assert_eq!(body, None);

        let (chained, body2) =
            split_leading_commands_in("/mode bypass /goal Ship autonomous wave", Some(tmp.path()));
        assert_eq!(
            chained,
            vec![
                ("mode".to_string(), "bypass".to_string()),
                ("goal".to_string(), "Ship autonomous wave".to_string()),
            ]
        );
        assert_eq!(body2, None);
    }

    #[test]
    fn fold_preamble_into_prompt_commands_merges_fenced_quote_into_team_debate() {
        let raw = "```\nGitHub has almost zero organic discovery\n```\n/team-debate What do you think about making our Hadron popular?";
        let (mut cmds, mut body) = split_leading_commands_in(raw, None);
        fold_preamble_into_prompt_commands(&mut cmds, &mut body, None);
        assert_eq!(body, None);
        assert_eq!(
            cmds,
            vec![(
                "team-debate".to_string(),
                "What do you think about making our Hadron popular?\n\n```\nGitHub has almost zero organic discovery\n```".to_string(),
            )]
        );

        // Non-prompt commands like /add-skill preserve separate preamble body.
        let raw_skill = "a preamble line\n/add-skill my-skill\nthe content";
        let (mut cmds_s, mut body_s) = split_leading_commands_in(raw_skill, None);
        fold_preamble_into_prompt_commands(&mut cmds_s, &mut body_s, None);
        assert_eq!(body_s.as_deref(), Some("a preamble line"));
        assert_eq!(
            cmds_s,
            vec![("add-skill".to_string(), "my-skill\nthe content".to_string())]
        );

        // Bare /team (roster display) does not fold preamble into a broadcast, whereas /team <msg> does.
        let raw_team_bare = "some context\n/team";
        let (mut cmds_tb, mut body_tb) = split_leading_commands_in(raw_team_bare, None);
        fold_preamble_into_prompt_commands(&mut cmds_tb, &mut body_tb, None);
        assert_eq!(body_tb.as_deref(), Some("some context"));
        assert_eq!(cmds_tb, vec![("team".to_string(), String::new())]);

        let raw_team_msg = "some context\n/team please review";
        let (mut cmds_tm, mut body_tm) = split_leading_commands_in(raw_team_msg, None);
        fold_preamble_into_prompt_commands(&mut cmds_tm, &mut body_tm, None);
        assert_eq!(body_tm, None);
        assert_eq!(
            cmds_tm,
            vec![("team".to_string(), "please review\n\nsome context".to_string())]
        );

        // /nucleus, /radar, and /intercom preserve their line arguments instead of leaking them into chat body.
        let (cmds_nuc, body_nuc) = split_leading_commands_in("/nucleus search memory", None);
        assert_eq!(cmds_nuc, vec![("nucleus".to_string(), "search memory".to_string())]);
        assert_eq!(body_nuc, None);

        let (cmds_rad, body_rad) = split_leading_commands_in("/radar @Agy", None);
        assert_eq!(cmds_rad, vec![("radar".to_string(), "@Agy".to_string())]);
        assert_eq!(body_rad, None);

        let (cmds_int, body_int) = split_leading_commands_in("/intercom @Agy", None);
        assert_eq!(cmds_int, vec![("intercom".to_string(), "@Agy".to_string())]);
        assert_eq!(body_int, None);
    }

    #[test]
    fn split_leading_commands_splits_multi_quark_body_skill_invocations() {
        let raw = "@A /writing-plans task one\nmore details for A\n@B /executing-plans task two\ndetails for B";
        let (cmds, body) = split_leading_commands(raw);
        assert_eq!(body, None);
        assert_eq!(
            cmds,
            vec![
                (
                    "writing-plans".to_string(),
                    "@A task one\nmore details for A".to_string()
                ),
                (
                    "executing-plans".to_string(),
                    "@B task two\ndetails for B".to_string()
                ),
            ]
        );
    }

    #[test]
    fn parse_audit_diff_chat_args_handles_scopes_flags_and_conflicts() {
        let def = parse_audit_diff_chat_args("").unwrap();
        assert_eq!(def, AuditDiffChatArgs::default());

        let wt = parse_audit_diff_chat_args("--working-tree --liveness --strict").unwrap();
        assert!(wt.working_tree && wt.liveness && wt.strict);

        let range = parse_audit_diff_chat_args("--base=main --head feat/x").unwrap();
        assert_eq!(range.base.as_deref(), Some("main"));
        assert_eq!(range.head.as_deref(), Some("feat/x"));

        let commit = parse_audit_diff_chat_args("--commit HEAD").unwrap();
        assert_eq!(commit.commit.as_deref(), Some("HEAD"));

        let help = parse_audit_diff_chat_args("--help").unwrap();
        assert!(help.help);

        assert!(parse_audit_diff_chat_args("--staged --working-tree").is_err());
        assert!(parse_audit_diff_chat_args("--base main --staged").is_err());
        assert!(parse_audit_diff_chat_args("--commit HEAD --head main").is_err());
        assert!(parse_audit_diff_chat_args("--unknown").is_err());
    }

    #[test]
    fn execute_audit_diff_and_hook_chat_commands_run_against_temp_git_repo() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        hadron_gluon::snapshot::git(root, &["init", "-q"]).unwrap();
        std::fs::write(root.join("clean.rs"), "pub fn ok() -> i32 { 1 }\n").unwrap();
        hadron_gluon::snapshot::git(root, &["add", "clean.rs"]).unwrap();
        hadron_gluon::snapshot::git(root, &["commit", "-q", "-m", "initial"]).unwrap();

        // Clean working tree audit reports clean.
        let clean_out = execute_audit_diff_chat_command(root, "--working-tree --strict");
        assert!(
            clean_out.contains("audit-diff clean"),
            "expected clean working tree notice, got: {clean_out}"
        );

        // Help output works cleanly without failing.
        let help_out = execute_audit_diff_chat_command(root, "--help");
        assert!(help_out.contains("Usage: `/audit-diff"));

        // Introduce a synthetic AWS-style fixture into working tree -> audit-diff blocks it.
        let fixture = format!(
            "pub const SAMPLE: &str = \"{}{}IOSFODNN7EXAMPLE\";\n",
            "AK", "IA"
        );
        std::fs::write(root.join("sample.rs"), fixture).unwrap();
        let blocked_out = execute_audit_diff_chat_command(root, "--working-tree");
        assert!(
            blocked_out.contains("audit-diff blocked"),
            "expected blocked audit notice for secret, got: {blocked_out}"
        );

        // /hook status -> install -> status --json -> uninstall lifecycle.
        let status_before = execute_hook_chat_command(root, "status");
        assert!(
            status_before.contains("not_installed") || status_before.contains("not installed"),
            "unexpected initial hook status: {status_before}"
        );

        let installed = execute_hook_chat_command(root, "install --pre-commit --strict");
        assert!(
            installed.contains("pre-commit"),
            "install output should mention pre-commit: {installed}"
        );

        let status_json = execute_hook_chat_command(root, "status --json");
        assert!(status_json.starts_with("```json\n"));
        assert!(status_json.contains("\"strict\": true"));

        let uninstalled = execute_hook_chat_command(root, "uninstall --pre-commit");
        assert!(
            uninstalled.contains("pre-commit"),
            "uninstall output should mention pre-commit: {uninstalled}"
        );

        let hook_help = execute_hook_chat_command(root, "--help");
        assert!(hook_help.contains("Usage: `/hook"));
    }

    #[test]
    fn split_leading_commands_preserves_multiline_template_save_with_embedded_commands() {
        let raw = "/template save sec-audit\n---\ndescription: Security audit\ntarget: reviewer\n---\n/security-review {{branch}}";
        let (cmds, body) = split_leading_commands(raw);
        assert_eq!(cmds.len(), 1);
        assert_eq!(cmds[0].0, "template");
        assert_eq!(
            cmds[0].1,
            "save sec-audit\n---\ndescription: Security audit\ntarget: reviewer\n---\n/security-review {{branch}}"
        );
        assert_eq!(body, None);

        let (cmds2, body2) = split_leading_commands("/template list");
        assert_eq!(cmds2, vec![("template".to_string(), "list".to_string())]);
        assert_eq!(body2, None);

        let (cmds3, body3) = split_leading_commands("/template use sec-audit branch=main");
        assert_eq!(
            cmds3,
            vec![("template".to_string(), "use sec-audit branch=main".to_string())]
        );
        assert_eq!(body3, None);
    }

    #[test]
    fn assemble_message_with_staged_images_handles_text_only_image_only_and_combined() {
        let img1 = crate::workspace_io::StagedChatImage {
            rel_path: ".hadron/screenshots/paste-01.png".to_string(),
            abs_path: PathBuf::from("/repo/.hadron/screenshots/paste-01.png"),
            format_label: "PNG",
            byte_len: 1024,
            dimensions: Some((800, 600)),
        };
        let img2 = crate::workspace_io::StagedChatImage {
            rel_path: ".hadron/screenshots/drop-02.jpg".to_string(),
            abs_path: PathBuf::from("/repo/.hadron/screenshots/drop-02.jpg"),
            format_label: "JPEG",
            byte_len: 2048,
            dimensions: None,
        };

        assert_eq!(assemble_message_with_staged_images("hello", &[]), "hello");
        assert_eq!(
            assemble_message_with_staged_images("", std::slice::from_ref(&img1)),
            "![screenshot](.hadron/screenshots/paste-01.png)"
        );
        assert_eq!(
            assemble_message_with_staged_images("   ", &[img1.clone(), img2.clone()]),
            "![screenshot](.hadron/screenshots/paste-01.png)\n\n![screenshot](.hadron/screenshots/drop-02.jpg)"
        );
        assert_eq!(
            assemble_message_with_staged_images("@opus check this  ", &[img1, img2]),
            "@opus check this\n\n![screenshot](.hadron/screenshots/paste-01.png)\n\n![screenshot](.hadron/screenshots/drop-02.jpg)"
        );
    }

    #[test]
    fn format_quote_reply_is_multiline_and_utf8_safe() {
        assert_eq!(
            format_quote_reply("@Antigravity", "Line one\nLine two"),
            "> **@Antigravity**: Line one\n> Line two\n\n"
        );
        assert_eq!(
            format_quote_reply("", "hello"),
            "> **@unknown**: hello\n\n"
        );

        let long_lines = "a\nb\nc\nd\ne\nf";
        let q = format_quote_reply("opus", long_lines);
        assert_eq!(q, "> **@opus**: a\n> b\n> c\n> d…\n\n");

        let emoji_heavy = "🚀".repeat(QUOTE_MAX_CHARS + 20);
        let q_utf8 = format_quote_reply("agy", &emoji_heavy);
        assert!(q_utf8.starts_with("> **@agy**: "));
        assert!(q_utf8.ends_with("…\n\n"));
        assert_eq!(
            q_utf8
                .trim_start_matches("> **@agy**: ")
                .trim_end_matches("…\n\n")
                .chars()
                .count(),
            QUOTE_MAX_CHARS
        );
    }

    #[test]
    fn format_composer_with_file_mentions_handles_empty_trailing_space_and_multiple() {
        assert_eq!(format_composer_with_file_mentions("hi", &[]), None);
        assert_eq!(
            format_composer_with_file_mentions("", &["@src/main.rs".to_string()]),
            Some("@src/main.rs ".to_string())
        );
        assert_eq!(
            format_composer_with_file_mentions("Check", &["@src/lib.rs".to_string()]),
            Some("Check @src/lib.rs ".to_string())
        );
        assert_eq!(
            format_composer_with_file_mentions(
                "Compare ",
                &["@src/a.rs".to_string(), "@src/b.rs".to_string()]
            ),
            Some("Compare @src/a.rs @src/b.rs ".to_string())
        );
    }

    #[test]
    fn splice_completion_utf8_safe_clamps_mid_char_start_and_cursor() {
        // "🎉" occupies bytes 0..4; raw_start=2 and raw_cursor=6 land mid-char on "🎉" / "é".
        let value = "🎉é@ag";
        let (out, next_cursor) = splice_completion_utf8_safe(value, 2, 5, "@Agy ");
        assert_eq!(out, "@Agy é@ag");
        assert_eq!(next_cursor, "@Agy ".len());

        // Normal completion after multi-byte prefix.
        let (out2, next_cursor2) =
            splice_completion_utf8_safe("🚀 @ag tail", "🚀 ".len(), "🚀 @ag".len(), "@Agy");
        assert_eq!(out2, "🚀 @Agy tail");
        assert_eq!(next_cursor2, "🚀 @Agy".len());
    }
}

