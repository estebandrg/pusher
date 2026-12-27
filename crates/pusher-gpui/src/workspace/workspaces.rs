//! A window owns one workspace entity at a time. Background callbacks use
//! weak handles to that entity, never a mutable global "current workspace".
use crate::*;
use serde_json::{Value, json};
use std::fs;

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Space {
    pub id: i64,
    pub name: String,
    pub root: PathBuf,
}

impl Space {
    fn parse(v: &Value) -> Result<Self, String> {
        let id = v["id"].as_i64().unwrap_or(0);
        let name = v["name"].as_str().unwrap_or("").trim();
        let root = PathBuf::from(v["root"].as_str().unwrap_or(""));
        if id < 1 || name.is_empty() || !root.is_absolute() {
            return Err("Invalid workspace details.".into());
        }
        Ok(Self {
            id,
            name: name.into(),
            root,
        })
    }

    pub fn restore(client: &DaemonClient) -> Self {
        let dir = client.data_dir();
        fs::read(dir.join("active-workspace.json"))
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .and_then(|v| Self::parse(&v).ok())
            .unwrap_or_else(|| Self {
                id: 1,
                name: "Default".into(),
                root: dir,
            })
    }

    fn remember(&self, client: &DaemonClient) -> std::io::Result<()> {
        let dir = client.data_dir();
        fs::create_dir_all(&dir)?;
        let tmp = dir.join(format!("active-workspace-{}.tmp", std::process::id()));
        let data = json!({"id":self.id, "name":self.name, "root":self.root});
        fs::write(&tmp, data.to_string())?;
        fs::rename(tmp, dir.join("active-workspace.json"))
    }
}

const DEFAULT_ID: i64 = 1;

/// Exactly what `workspace.remove` does.
fn removal_warning(space: &Space) -> String {
    format!(
        "Removes “{}” from Pusher and unlinks its accounts (the accounts stay). No files are deleted: its media, trash, projects and renders stay in {}, but the app no longer shows them and the workspace cannot be added back. A workspace that still has templates, posts or AI work is not removed.",
        space.name,
        space.root.display()
    )
}

/// The workspace to open instead, when the one removed is the one in this window.
fn after_removal(list: &[Space], removed: i64, active: i64, data_dir: PathBuf) -> Option<Space> {
    (removed == active).then(|| {
        list.iter()
            .find(|w| w.id == DEFAULT_ID)
            .cloned()
            .unwrap_or_else(|| Space { id: DEFAULT_ID, name: "Default".into(), root: data_dir })
    })
}

pub(crate) struct Switcher {
    active: Space,
    pub open: bool,
    list: Vec<Space>,
    busy: bool,
    error: Option<String>,
    name: chat_search::SearchQuery,
    /// The name field renames the open workspace instead of creating one.
    renaming: bool,
    /// The workspace whose removal waits for the second click.
    removing: Option<i64>,
    focus: FocusHandle,
}

impl Switcher {
    pub fn name(&self) -> &str {
        &self.active.name
    }

    pub fn new(active: Space, cx: &mut Context<PusherApp>) -> Self {
        Self {
            active,
            open: false,
            list: vec![],
            busy: false,
            error: None,
            name: Default::default(),
            renaming: false,
            removing: None,
            focus: cx.focus_handle().tab_stop(true),
        }
    }
}

impl PusherApp {
    pub(crate) fn load_spaces(&mut self, create: Option<String>, cx: &mut Context<Self>) {
        if self.spaces.busy {
            return;
        }
        self.spaces.busy = true;
        self.spaces.error = None;
        let client = self.client.clone();
        cx.spawn(async move |this, cx| {
            let creating = create.is_some();
            let result = cx
                .background_executor()
                .spawn(async move {
                    let timeout = Duration::from_secs(4);
                    if let Some(name) = create {
                        let v = client.call("workspace.create", &json!({"name":name}), timeout)?;
                        return Space::parse(&v).map(|space| vec![space]);
                    }
                    let v = client.call("workspace.list", &json!({}), timeout)?;
                    v["workspaces"]
                        .as_array()
                        .ok_or("Missing workspace list.")?
                        .iter()
                        .map(Space::parse)
                        .collect::<Result<Vec<_>, String>>()
                })
                .await;
            let _ = this.update(cx, |app, cx| {
                let s = &mut app.spaces;
                s.busy = false;
                match result {
                    Ok(mut list) if creating => {
                        s.name.clear();
                        list.append(&mut s.list);
                        s.list = list;
                    }
                    Ok(list) => {
                        if let Some(current) = list.iter().find(|w| w.id == s.active.id)
                            && current.name != s.active.name
                        {
                            s.active.name.clone_from(&current.name);
                            // The next start shows this name before the service answers.
                            if let Err(e) = s.active.remember(&app.client) {
                                eprintln!("pusher: workspace name not remembered: {e}");
                            }
                        }
                        s.list = list;
                    }
                    Err(e) => {
                        s.error = Some(if e.starts_with("connect") {
                            "The local service is unavailable. Try again shortly.".into()
                        } else {
                            e
                        })
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn workspace_trigger(&self, vw: f32, cx: &mut Context<Self>) -> Stateful<Div> {
        div()
            .id("workspace-switcher")
            .aria_label(format!("Switch workspace: {}", self.spaces.active.name))
            .aria_expanded(self.spaces.open)
            .tab_index(0)
            .flex()
            .flex_none()
            .items_center()
            .gap_2()
            .h(px(32.0))
            .px_2()
            .rounded(px(10.0))
            .bg(ui::wash(0x301b2b, tokens::SURFACE))
            .border_1()
            .border_color(hex_a(tokens::ACCENT, if self.spaces.open { 0xee } else { 0x50 }))
            .cursor_pointer()
            .hover(|s| s.bg(rgb(tokens::ROW_ACTIVE)).border_color(rgb(tokens::ACCENT)))
            .focus(|s| s.border_color(rgb(tokens::TEXT)))
            .active(|s| s.opacity(0.76))
            .child(ui::icon("pusher-mark", 22.0, rgb(tokens::ACCENT)))
            .children((vw >= 525.0).then(|| {
                div()
                    .max_w(px(if vw < 850.0 { 80.0 } else { 155.0 }))
                    .truncate()
                    .text_size(px(13.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(self.spaces.active.name.clone())
            }))
            .child(ui::icon(if self.spaces.open { "chevron-down" } else { "chevron-right" }, 13., rgb(tokens::ACCENT)))
            .on_click(cx.listener(|app, _: &ClickEvent, _, cx| {
                app.spaces.open = !app.spaces.open;
                app.spaces.removing = None;
                if app.spaces.open {
                    app.notif_open = false;
                    app.settings_open = false;
                    app.load_spaces(None, cx);
                }
                cx.notify();
            }))
    }

    fn rename_space(&mut self, name: String, cx: &mut Context<Self>) {
        if self.spaces.busy {
            return;
        }
        self.spaces.busy = true;
        self.spaces.error = None;
        let client = self.client.clone();
        let id = self.spaces.active.id;
        cx.spawn(async move |this, cx| {
            let reply = cx
                .background_executor()
                .spawn(async move { client.call("workspace.rename", &json!({"id":id, "name":name}), Duration::from_secs(4)) })
                .await;
            let _ = this.update(cx, |app, cx| {
                app.spaces.busy = false;
                match reply {
                    Ok(_) => {
                        app.spaces.renaming = false;
                        app.spaces.name.clear();
                        app.load_spaces(None, cx);
                    }
                    Err(e) => app.spaces.error = Some(e),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn remove_space(&mut self, id: i64, window: &mut Window, cx: &mut Context<Self>) {
        if self.spaces.busy {
            return;
        }
        self.spaces.busy = true;
        self.spaces.error = None;
        let client = self.client.clone();
        cx.spawn_in(window, async move |this, cx| {
            let reply = cx
                .background_executor()
                .spawn(async move { client.call("workspace.remove", &json!({"id":id}), Duration::from_secs(4)) })
                .await;
            let _ = this.update_in(cx, |app, window, cx| {
                app.spaces.busy = false;
                app.spaces.removing = None;
                match reply {
                    Ok(_) => {
                        app.spaces.list.retain(|w| w.id != id);
                        let next = after_removal(&app.spaces.list, id, app.spaces.active.id, app.client.data_dir());
                        if let Some(space) = next {
                            // The removed one cannot stay open, so a failed save does not stop the switch.
                            if let Err(e) = space.remember(&app.client) {
                                eprintln!("pusher: workspace choice not remembered: {e}");
                            }
                            app.settings.flush();
                            window.replace_root(cx, |_, cx| Self::in_space(space, false, cx));
                        }
                    }
                    Err(e) => app.spaces.error = Some(e),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// Put the open workspace's name in the field, or go back to creating.
    fn toggle_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let s = &mut self.spaces;
        s.renaming = !s.renaming;
        s.error = None;
        s.name.clear();
        if s.renaming {
            s.name.paste(&s.active.name);
        }
        window.focus(&s.focus, cx);
        cx.notify();
    }

    fn create_space(&mut self, cx: &mut Context<Self>) {
        let name = self.spaces.name.text().trim();
        if name.is_empty() || name.chars().count() > 80 {
            self.spaces.error = Some("Use a name between 1 and 80 characters.".into());
        } else if self.spaces.renaming {
            self.rename_space(name.to_owned(), cx);
        } else {
            self.load_spaces(Some(name.to_owned()), cx);
        }
        cx.notify();
    }

    pub(crate) fn workspace_menu(&self, vw: f32, vh: f32, cx: &mut Context<Self>) -> Stateful<Div> {
        let s = &self.spaces;
        let rows = s.list.iter().map(|space| {
            let active = space.id == s.active.id;
            let next = space.clone();
            let row = ui::choice_row(format!("space-{}", space.id).into(), space.name.clone(), "layers", active)
                .on_click(cx.listener(move |app, _: &ClickEvent, window, cx| {
                    if app.spaces.busy {
                        return;
                    }
                    if active {
                        app.spaces.open = false;
                    } else if let Err(e) = next.remember(&app.client) {
                        app.spaces.error = Some(format!("Could not switch: {e}"));
                    } else {
                        let space = next.clone();
                        app.settings.flush();
                        window.replace_root(cx, |_, cx| Self::in_space(space, false, cx));
                    }
                    cx.notify();
                }));
            let line = div()
                .flex()
                .items_center()
                .gap_2()
                .child(row.flex_1().min_w_0())
                .children(active.then(|| {
                    decisions::icon_action("workspace-rename", if s.renaming { "x" } else { "pencil" }, if s.renaming { "Stop renaming" } else { "Rename workspace" })
                        .on_click(cx.listener(|app, _: &ClickEvent, window, cx| app.toggle_rename(window, cx)))
                }))
                .children((space.id != DEFAULT_ID).then(|| {
                    let id = space.id;
                    decisions::icon_action(("workspace-remove", id as u64), "trash", "Remove workspace")
                        .on_click(cx.listener(move |app, _: &ClickEvent, _, cx| {
                            app.spaces.removing = Some(id);
                            app.spaces.error = None;
                            cx.notify();
                        }))
                }));
            let confirm = (s.removing == Some(space.id)).then(|| {
                let id = space.id;
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .p_2()
                    .rounded_md()
                    .border_1()
                    .border_color(hex_a(tokens::PEACH, 0x70))
                    .child(div().text_size(px(12.0)).child(removal_warning(space)))
                    .child(
                        div()
                            .flex()
                            .gap_2()
                            .child(decisions::button("workspace-remove-keep", "Keep", false).on_click(cx.listener(|app, _: &ClickEvent, _, cx| {
                                app.spaces.removing = None;
                                cx.notify();
                            })))
                            .child(decisions::button("workspace-remove-confirm", "Remove workspace", true).on_click(cx.listener(
                                move |app, _: &ClickEvent, window, cx| app.remove_space(id, window, cx),
                            ))),
                    )
            });
            div().flex().flex_col().gap_2().child(line).children(confirm)
        });
        let focus = s.focus.clone();
        div()
            .id("workspace-overlay")
            .absolute()
            .inset_0()
            .occlude()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|app, _, _, cx| {
                    app.spaces.open = false;
                    cx.notify();
                }),
            )
            .child(
                ui::reveal_choice("workspace-reveal", ui::glass_card()
                    .id("workspace-menu")
                    .bg(rgb(tokens::PANEL))
                    .border_color(hex_a(tokens::ACCENT, 0x50))
                    .absolute()
                    .top(px(tokens::TOP_H))
                    .left(px(10.0))
                    .w(px((vw - 20.0).clamp(0., 318.)))
                    .max_h(px((vh - tokens::TOP_H - 10.).max(0.)))
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .p_3()
                    .gap_2()
                    .text_size(px(13.0))
                    .occlude()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(ui::section_header(
                        "layers",
                        "Workspaces",
                        if s.busy { "Loading…" } else { "" },
                    ))
                    .children(rows)
                    .children(
                        s.error
                            .as_ref()
                            .map(|msg| div().text_color(rgb(tokens::PEACH)).child(msg.clone())),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .border_t_1()
                            .border_color(rgb(tokens::PANEL_BORDER))
                            .pt_2()
                            .child(
                                div()
                                    .id("workspace-name")
                                    .track_focus(&s.focus)
                                    .aria_label(if s.renaming { "Workspace name" } else { "New workspace name" })
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .rounded_md()
                                    .bg(rgb(tokens::FIELD))
                                    .p_2()
                                    .border_1()
                                    .border_color(rgb(tokens::PANEL_BORDER))
                                    .focus(|st| st.border_color(rgb(tokens::ACCENT)))
                                    .cursor(CursorStyle::IBeam)
                                    .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                                        window.focus(&focus, cx)
                                    })
                                    .on_key_down(cx.listener(|app, e: &KeyDownEvent, _, cx| {
                                        let key = &e.keystroke;
                                        match key.key.as_str() {
                                            "escape" if app.spaces.renaming => {
                                                app.spaces.renaming = false;
                                                app.spaces.name.clear();
                                            }
                                            "escape" => app.spaces.open = false,
                                            "enter" => app.create_space(cx),
                                            "backspace" => app.spaces.name.backspace(),
                                            "space" => app.spaces.name.insert(" "),
                                            "v" if key.modifiers.control
                                                || key.modifiers.platform =>
                                            {
                                                if let Some(t) =
                                                    cx.read_from_clipboard().and_then(|i| i.text())
                                                {
                                                    app.spaces.name.paste(&t);
                                                }
                                            }
                                            _ => {
                                                if let Some(ch) = &key.key_char {
                                                    app.spaces.name.insert(ch);
                                                }
                                            }
                                        }
                                        cx.stop_propagation();
                                        cx.notify();
                                    }))
                                    .child(if s.name.text().is_empty() {
                                        "New workspace".to_owned()
                                    } else {
                                        s.name.text().to_owned()
                                    }),
                            )
                            .child(
                                decisions::icon_action("workspace-create", if s.renaming { "circle-check" } else { "plus" }, if s.renaming { "Save name" } else { "Create workspace" }).on_click(
                                    cx.listener(|app, _: &ClickEvent, _, cx| app.create_space(cx)),
                                ),
                            ),
                    )),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn removing_a_workspace_says_what_stays_and_leaves_it_only_if_it_was_open() {
        let space = |id, name: &str| Space { id, name: name.into(), root: PathBuf::from(format!("/w/{id}")) };
        let text = removal_warning(&space(2, "Cocina"));
        for part in ["“Cocina”", "unlinks its accounts", "No files are deleted", "/w/2", "cannot be added back", "templates, posts or AI work"] {
            assert!(text.contains(part), "{part}: {text}");
        }
        let list = [space(2, "Cocina"), space(1, "Main")];
        assert_eq!(after_removal(&list, 2, 2, "/data".into()), Some(space(1, "Main")));
        assert_eq!(after_removal(&list, 2, 1, "/data".into()), None);
        assert_eq!(after_removal(&[], 2, 2, "/data".into()), Some(Space { id: 1, name: "Default".into(), root: "/data".into() }));
    }

    #[test]
    fn workspace_selection_survives_reopen_and_keeps_chat_history_separate() {
        let dir = std::env::temp_dir().join(crate::engram::new_operation_id());
        let client = DaemonClient::for_data_dir(dir.clone());
        let original = Space::restore(&client);
        assert_eq!(original.id, 1);
        let second = Space {
            id: 2,
            name: "App B".into(),
            root: dir.join("workspaces/2"),
        };
        let history = |c: &DaemonClient| Store::load(c.local_dir().join("ui-sessions.json"));
        let mut first = history(&client);
        first.create("App A", 10);
        first.save();
        first.flush();
        second.remember(&client).unwrap();
        assert_eq!(Space::restore(&client), second);
        let other = client.for_workspace(second.id, second.root.clone());
        assert!(history(&other).ordered_ids().is_empty());
        original.remember(&other).unwrap();
        assert_eq!(Space::restore(&client), original);
        assert_eq!(history(&client).ordered_ids().len(), 1);
        fs::remove_dir_all(dir).unwrap();
    }
}
