use crate::*;

impl PusherApp {
    pub(crate) fn workspace_layout(&self, viewport: f32) -> Layout {
        let prefs = self.settings.prefs;
        let slim = prefs.density(Area::Sessions) == Density::Compact
            || (prefs.auto_rail && viewport < if self.media.open { 1120. } else { 850. });
        self.widths.adaptive(viewport, self.media.open, self.compact_sidebar, slim)
    }

    pub(crate) fn splitter(&self, panel: Panel, width: f32, cx: &mut Context<Self>) -> Stateful<Div> {
        let id = match panel {
            Panel::Sessions => "resize-sessions",
            Panel::Media => "resize-media",
        };
        let app = cx.weak_entity();
        let mirrored = match panel {
            Panel::Sessions => self.settings.prefs.chats_right,
            Panel::Media => !self.settings.prefs.media_right,
        };
        let step = if mirrored { -SPLITTER_STEP } else { SPLITTER_STEP };
        div()
            .id(id)
            .tab_index(0)
            .w(px(layout::SPLITTER_W))
            .h_full()
            .flex_none()
            .flex()
            .justify_center()
            .cursor(CursorStyle::ResizeLeftRight)
            .hover(|s| s.bg(hex_a(tokens::ACCENT, 0x45)))
            .focus(|s| s.bg(hex_a(tokens::ACCENT, 0x70)))
            .child(div().w(px(2.0)).h_full().bg(rgb(tokens::PANEL_BORDER)))
            .on_mouse_down(MouseButton::Left, cx.listener(|app, event: &MouseDownEvent, _, _| {
                app.splitter_press_x = event.position.x.as_f32();
            }))
            .on_drag(SplitterDrag { panel, width, mirrored, origin_x: Cell::new(0.0) }, move |drag, _, window, cx| {
                let _ = app.update(cx, |app, cx| {
                    drag.origin_x.set(app.splitter_press_x);
                    app.apply_splitter_width(drag.panel, drag.target(window.mouse_position().x.as_f32()), window, cx);
                });
                cx.new(|_| SplitterPreview)
            })
            .on_key_down(cx.listener(move |app, event: &KeyDownEvent, window, cx| {
                let key = &event.keystroke;
                if key.modifiers.control || key.modifiers.alt || key.modifiers.platform {
                    return;
                }
                let layout = app.workspace_layout(window.viewport_size().width.as_f32());
                let Some(width) = layout.width(panel) else { return; };
                match key.key.as_str() {
                    "left" => app.widths.resize(panel, width + panel.width_delta(-step), layout),
                    "right" => app.widths.resize(panel, width + panel.width_delta(step), layout),
                    "home" => app.widths.preset(panel,app.settings.prefs),
                    _ => return,
                }
                window.prevent_default();
                cx.stop_propagation();
                cx.notify();
            }))
    }

    pub(crate) fn resize_splitter(&mut self, event: &DragMoveEvent<SplitterDrag>, window: &mut Window, cx: &mut Context<Self>) {
        let drag = event.drag(cx);
        let panel = drag.panel;
        let target = drag.target(event.event.position.x.as_f32());
        self.apply_splitter_width(panel, target, window, cx);
    }

    pub(crate) fn apply_splitter_width(&mut self, panel: Panel, width: f32, window: &Window, cx: &mut Context<Self>) {
        let layout = self.workspace_layout(window.viewport_size().width.as_f32());
        self.widths.resize(panel, width, layout);
        cx.notify();
    }
}
