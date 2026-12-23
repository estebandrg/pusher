use crate::*;

impl PusherApp {
    /// Sessions list, shared by the inline, compact, and focus-mode views.
    pub(crate) fn left_panel(&self, now: Instant, width: Option<f32>, cx: &mut Context<Self>) -> Div {
        if width == Some(layout::CHAT_RAIL) {
            return self.chat_strip(now, cx);
        }
        let clock = now_secs();
        let sessions: Vec<_> = self
            .store
            .ordered_ids()
            .into_iter()
            .filter(|&id| {
                self.store
                    .get(id)
                    .is_some_and(|session| self.search.matches(&session.title))
            })
            .map(|id| self.session_item(id, clock, now, cx))
            .collect();
        let empty = sessions.is_empty();
        let panel = ui::sidebar(self.settings.look.transparency());
        let panel = match width {
            Some(width) => panel.w(px(width)).flex_none(),
            None => panel.flex_1().min_w_0(),
        };
        panel
            .h_full()
            .flex()
            .flex_col()
            .p(px(8.0))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .overflow_hidden()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .h(px(34.0))
                            .px(px(6.0))
                            .child(ui::section_label("message-square", "Chats", tokens::ACCENT))
                            .child(self.mini_button(
                                "new-chat",
                                "message-square-plus",
                                now,
                                cx,
                                |this, cx| {
                                    this.new_session(cx);
                                },
                            )),
                    )
                    .child(self.search_field(cx))
                    .child(
                        div()
                            .id("sessions")
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_h_0()
                            .gap(px(2.0))
                            .overflow_y_scroll()
                            .children(empty.then(|| {
                                div()
                                    .px_2()
                                    .py_3()
                                    .text_size(px(13.0))
                                    .text_color(muted(0.76))
                                    .child(if self.search.text().trim().is_empty() {
                                        "No chats yet"
                                    } else {
                                        "No matching chats"
                                    })
                            }))
                            .children(sessions),
                    ),
            )
            .children(self.settings.prefs.recent.then(|| self.recent_panel(cx)))
    }
    fn chat_strip(&self, now: Instant, cx: &mut Context<Self>) -> Div {
        let prefs = self.settings.prefs;
        let chats: Vec<_> = self.store.ordered_ids().into_iter().enumerate().map(|(index,id)| {
            let active = self.current == id && self.page == Page::Chat;
            let title = self.store.get(id).unwrap().title.clone();
            div().id(("quick-chat",index)).tab_index(0)
                .aria_label(format!("Chat {}: {title}", index+1)).aria_selected(active)
                .flex().flex_none().items_center().justify_center().relative()
                .size(px(44.)).rounded(px(13.)).cursor_pointer()
                .bg(hex_a(tokens::ACCENT, if active { 48 } else { 5 }))
                .hover(|d| d.bg(hex_a(tokens::LILAC,43)))
                .focus(|d| d.bg(hex_a(tokens::ACCENT,60)))
                .child(ui::icon("message-square",24.,if active {rgb(tokens::ACCENT)} else {muted(0.8)}))
                .child(div().absolute().bottom_0().right_0().px_1().rounded_full()
                    .text_size(px(11.)).font_weight(FontWeight::BOLD)
                    .bg(rgb(if active {tokens::ACCENT} else {tokens::LILAC}))
                    .text_color(rgb(tokens::BG)).child((index+1).to_string()))
                .when(prefs.rail_titles,|d| d.tooltip(move |_,cx| cx.new(|_| ChatHint(title.clone())).into()))
                .on_click(cx.listener(move |app,_,w,cx| {
                    app.rename = None;
                    app.select_session(id,cx);
                    app.input_focus.focus(w,cx);
                }))
        }).collect();
        ui::sidebar(self.settings.look.transparency()).flex().flex_col().items_center().gap_2()
            .w(px(layout::CHAT_RAIL)).h_full().flex_none().py_2()
            .child(self.mini_button("quick-add","message-square-plus",now,cx,Self::new_session).aria_label("New chat"))
            .child(div().id("chat-strip").flex().flex_col().items_center().gap_1()
                .w_full().flex_1().min_h_0().overflow_y_scroll().children(chats))
    }

    fn session_item(
        &self,
        id: u64,
        clock: u64,
        _now: Instant,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let s = self.store.get(id).unwrap();
        let density = self.settings.density(Area::Sessions);
        let active = self.current == id && self.page == Page::Chat;
        let row = div()
            .id(SharedString::from(format!("chat-{id}")))
            .flex()
            .flex_none()
            .items_center()
            .gap_1()
            .px_2().py(px(density.pick(4., 8., 13.)))
            .rounded(px(10.))
            .border_1().border_color(hex_a(tokens::ACCENT, if active { 66 } else { 0 }))
            .bg(if active { hex_a(tokens::ACCENT, 0x22) } else { hex_a(tokens::TEXT, 0x06) })
            .hover(|d| d.bg(hex_a(tokens::ACCENT, 32)));
        if let Some(e) = self.rename.as_ref().filter(|e| e.id == id) {
            return row
                .track_focus(&self.rename_focus)
                .on_key_down(cx.listener(Self::rename_key))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|a, _, w, c| a.rename_focus.focus(w, c)),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .overflow_hidden()
                        .text_size(px(13.))
                        .text_color(rgb(tokens::LABEL))
                        .child(
                            div().whitespace_nowrap().flex().justify_end().child(
                                div()
                                    .flex_none()
                                    .bg(hex_a(tokens::ACCENT, if e.selected { 90 } else { 0 }))
                                    .child(format!("{}│", e.title.text())),
                            ),
                        )
                        .children(
                            e.error
                                .map(|msg| div().text_color(rgb(tokens::ACCENT)).child(msg)),
                        ),
                )
                .child(
                    action("save", id, "check", "Save title")
                        .on_click(cx.listener(|a, _, _, c| a.finish_title(c))),
                )
                .child(
                    action("cancel", id, "x", "Cancel").on_click(cx.listener(|a, _, _, c| {
                        a.rename = None;
                        c.notify()
                    })),
                );
        }
        row.child(
            div()
                .id(SharedString::from(format!("open-{id}")))
                .aria_label(s.title.clone()).aria_selected(active)
                .tab_index(0)
                .flex_1()
                .min_w_0()
                .cursor_pointer()
                .child(
                    div()
                        .truncate()
                        .text_size(px(density.pick(13.,14.,15.)))
                        .text_color(muted(if active { 1. } else { 0.86 }))
                        .child(s.title.clone()),
                )
                .children(self.settings.prefs.timestamps.then(||
                    div()
                        .flex().items_center().gap_1().text_size(px(11.))
                        .text_color(muted(0.65))
                        .child(ui::icon("clock", 11., muted(0.57)))
                        .child(store::relative(clock, s.updated))
                ))
                .on_click(cx.listener(move |a, _, w, c| {
                    a.rename = None;
                    a.select_session(id, c);
                    a.input_focus.focus(w, c)
                })),
        )
        .child(
            action("edit", id, "pencil", "Rename chat").on_click(cx.listener(move |a, _, w, c| {
                let mut title = chat_search::SearchQuery::default();
                title.insert(&a.store.get(id).unwrap().title);
                a.rename = Some(Rename {
                    id,
                    title,
                    selected: true,
                    error: None,
                });
                a.rename_focus.focus(w, c);
                c.notify()
            })),
        )
        .children((self.confirm_delete != Some(id)).then(|| {
            action("delete", id, "x", "Delete chat")
                .on_click(cx.listener(move |a, _, _, c| {
                    if delete_click(&mut a.confirm_delete, id) {
                        a.delete_session(id, c);
                    }
                    c.notify()
                }))
        }))
        .children((self.confirm_delete == Some(id)).then(|| {
            div().flex().items_center().gap_1()
                .child(div().text_size(px(12.)).text_color(rgb(tokens::ACCENT)).child("Delete?"))
                .child(
                    action("delete-confirm", id, "check", "Confirm: delete this chat")
                        .on_click(cx.listener(move |a, _, _, c| {
                            if delete_click(&mut a.confirm_delete, id) {
                                a.delete_session(id, c);
                            }
                            c.notify()
                        })),
                )
                .child(
                    action("delete-keep", id, "x", "Keep chat").on_click(cx.listener(|a, _, _, c| {
                        a.confirm_delete = None;
                        c.notify()
                    })),
                )
        }))
    }
    fn finish_title(&mut self, cx: &mut Context<Self>) {
        if let Some(e) = &mut self.rename {
            match self.store.rename(e.id, e.title.text()) {
                Ok(()) => {
                    self.rename = None;
                    self.search.clear()
                }
                Err(err) => e.error = Some(err),
            }
            cx.notify()
        }
    }
    fn rename_key(&mut self, event: &KeyDownEvent, w: &mut Window, cx: &mut Context<Self>) {
        let Some(e) = &mut self.rename else { return };
        let k = &event.keystroke;
        let ctrl = k.modifiers.control || k.modifiers.platform;
        match k.key.as_str() {
            "enter" => self.finish_title(cx),
            "escape" => self.rename = None,
            "a" if ctrl => e.selected = true,
            _ => {
                let paste = Self::is_paste(k);
                if !paste && (ctrl || k.modifiers.alt) {
                    return;
                }
                let input = if paste {
                    cx.read_from_clipboard().and_then(|i| i.text())
                } else {
                    match k.key.as_str() {
                        "space" => Some(" ".into()),
                        "backspace" | "delete" => Some(String::new()),
                        _ => k.key_char.clone(),
                    }
                };
                let Some(input) = input else { return };
                if e.selected {
                    e.title.clear()
                } else if k.key == "backspace" {
                    e.title.backspace()
                }
                e.title.paste(&input);
                e.selected = false;
                e.error = None;
            }
        }
        w.prevent_default();
        cx.stop_propagation();
        cx.notify()
    }

    pub(crate) fn refresh_recent(&mut self, cx: &mut Context<Self>) {
        self.recent_generation += 1;
        let generation = self.recent_generation;
        let mut paths = self.media.entries().to_vec();
        // Videos the agent rendered live in the renders folder, not in the library.
        let renders = self.client.root.join("renders");
        cx.spawn(async move |this, cx| {
            let videos = cx
                .background_executor()
                .spawn(async move {
                    if let Ok(dir) = std::fs::read_dir(&renders) {
                        paths.extend(dir.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "mp4")));
                    }
                    media::recent_paths(&paths)
                })
                .await;
            if !matches!(
                this.update(cx, |app, cx| {
                    if generation != app.recent_generation {
                        return false;
                    }
                    app.recent = videos.iter().map(|p| (p.clone(), "…".into())).collect();
                    app.studio_make_thumbs(cx);
                    cx.notify();
                    true
                }),
                Ok(true)
            ) {
                return;
            }
            for (i, path) in videos.into_iter().enumerate() {
                let duration = cx
                    .background_executor()
                    .spawn(async move { media::video_time(&path) })
                    .await;
                if !matches!(
                    this.update(cx, |a, c| {
                        if a.recent_generation != generation {
                            return false;
                        }
                        a.recent[i].1 = duration;
                        c.notify();
                        true
                    }),
                    Ok(true)
                ) {
                    break;
                }
            }
        })
        .detach()
    }
    fn recent_panel(&self, cx: &mut Context<Self>) -> Div {
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .border_t_1()
            .border_color(hex_a(tokens::ACCENT, 48))
            .child(div().px_2().py_3().child(ui::section_label("clapperboard", "Recent videos", tokens::LILAC)))
            .child(
                div()
                    .id("recent-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .children(self.recent.is_empty().then(|| {
                        div().flex().flex_col().items_center().gap_2().py_3().px_1()
                            .child(crate::postcards::film())
                            .child(div().text_size(px(12.)).text_color(muted(0.72)).child("No videos yet"))
                            .child(crate::decisions::icon_action("recent-library", "folder-open", "Open library")
                                .on_click(cx.listener(|app, _, _, c| {
                                    if !app.media.open { app.toggle_media(c); }
                                })))
                    }))
                    .children(self.recent.iter().enumerate().map(|(i, (p, time))| {
                        let path = p.clone();
                        div()
                            .id(("recent-video", i))
                            .flex()
                            .items_center()
                            .gap_2()
                            .p_1().mb_1()
                            .bg(ui::wash(0x211926, 0x16121b))
                            .border_1().border_color(hex_a(tokens::LILAC, 0x20))
                            .rounded(px(12.))
                            .cursor_pointer()
                            .hover(|s| s.bg(hex_a(tokens::ACCENT, 32)))
                            .child(
                                div()
                                    .flex_none()
                                    .w(px(36.)) // 9:16, like the videos: Cover shows the whole frame
                                    .h(px(64.))
                                    .rounded(px(8.))
                                    .overflow_hidden()
                                    .child(self.media_picture(p, gpui::ObjectFit::Cover, false)),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .child(
                                        div()
                                            .truncate()
                                            .text_size(px(13.))
                                            .text_color(muted(0.95))
                                            .child(
                                                p.file_name()
                                                    .unwrap_or_default()
                                                    .to_string_lossy()
                                                    .into_owned(),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(11.))
                                            .flex().items_center().gap_1().text_color(rgb(tokens::LILAC))
                                            .child(ui::icon("play", 11., rgb(tokens::LILAC)))
                                            .child(time.clone()),
                                    ),
                            )
                            .on_click(cx.listener(move |a, _, _, c| a.open_recent(path.clone(), c)))
                    })),
            )
    }
}
pub(crate) struct Rename {
    id: u64,
    title: chat_search::SearchQuery,
    selected: bool,
    error: Option<&'static str>,
}
fn action(prefix: &str, id: u64, icon: &'static str, label: &'static str) -> Stateful<Div> {
    div()
        .id(SharedString::from(format!("{prefix}-{id}")))
        .aria_label(label)
        .tab_index(0)
        .flex_none()
        .size(px(23.))
        .rounded(px(6.))
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .hover(|d| d.bg(hex_a(tokens::ACCENT, 50)))
        .child(ui::icon(icon, 14., rgb(tokens::ICON_IDLE)))
}

/// Deleting a chat takes two clicks: the first arms `id`, the second on the
/// same chat confirms. Arming another chat moves the confirmation.
pub(crate) fn delete_click(pending: &mut Option<u64>, id: u64) -> bool {
    if *pending == Some(id) {
        *pending = None;
        true
    } else {
        *pending = Some(id);
        false
    }
}

#[cfg(test)]
mod delete_tests {
    use super::delete_click;

    #[test]
    fn deleting_a_chat_needs_a_second_click_on_the_same_chat() {
        let mut pending = None;
        assert!(!delete_click(&mut pending, 3));
        assert_eq!(pending, Some(3));
        assert!(!delete_click(&mut pending, 4), "another chat re-arms instead of deleting");
        assert_eq!(pending, Some(4));
        assert!(delete_click(&mut pending, 4));
        assert_eq!(pending, None);
    }
}

struct ChatHint(String);
impl Render for ChatHint {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        ui::panel().px_3().py_2().max_w(px(290.)).text_size(px(13.))
            .text_color(rgb(tokens::TEXT)).child(self.0.clone())
    }
}
