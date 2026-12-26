//! One local preview shared by the drawer, Media grid and enlarged preview.
use super::*;
use std::io::{BufRead, BufReader, Read};
use std::process::{Child, Command, Stdio};

// Drain to EOF even after an error: closing the pipe early can interrupt playback.
fn playback_failed(stderr: impl Read) -> bool {
    let mut failed = false;
    for line in BufReader::new(stderr).split(b'\n') {
        let Ok(line) = line else { return true };
        let message = String::from_utf8_lossy(&line);
        failed |= ["[error]", "[fatal]", "[panic]"].iter().any(|level| message.contains(level));
    }
    failed
}

#[test]
fn driver_notices_are_not_playback_errors() {
    assert!(!playback_failed(&b"CRITICAL: You are using the SDL disk i/o audio driver!\n"[..]));
    assert!(playback_failed(&b"[mp3 @ 0x1] [error] Invalid data found\n"[..]));
}

pub(super) struct Preview {
    path: PathBuf,
    child: Child,
}

impl Drop for Preview {
    fn drop(&mut self) {
        // Do not leave audio playing after the view or application goes away.
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

pub(super) fn preview_command(path: &Path) -> Option<Command> {
    let mut cmd = Command::new("ffplay");
    cmd.args(["-nostats", "-v", "level+error", "-autoexit", "-protocol_whitelist", "file"]);
    match kind_of(path).0 {
        "music" => { cmd.arg("-nodisp"); }
        "video" => { cmd.arg("-window_title").arg(label(path)); }
        _ => return None,
    }
    cmd.arg("-i").arg(path).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped());
    Some(cmd)
}

impl PusherApp {
    fn toggle_preview(&mut self, path: &Path, cx: &mut Context<Self>) {
        let Some(mut command) = preview_command(path) else { return };
        if !self.media.entries.iter().any(|p| p == path) { return; }
        let stop = self.media.preview.take().is_some_and(|preview| preview.path == path);
        self.media.preview_error = None;
        cx.notify();
        if stop { return; }
        let mut child = match command.spawn() {
            Ok(child) => child,
            Err(e) => {
                self.media.preview_error = Some(format!("Could not start ffplay: {e}"));
                return;
            }
        };
        // ffplay can exit successfully for corrupt files. Read tagged errors
        // instead of treating unrelated SDL notices as decoding failures.
        let stderr = child.stderr.take().expect("ffplay stderr piped");
        let errors = cx.background_executor().spawn(async move { playback_failed(stderr) });
        let id = child.id();
        self.media.preview = Some(Preview { path: path.to_owned(), child });
        cx.spawn(async move |this, cx| {
            let failed = errors.await;
            let _ = this.update(cx, |app, cx| {
                // A stopped player's EOF must not dismiss a newer preview.
                let Some(p) = app.media.preview.as_mut().filter(|p| p.child.id() == id) else { return };
                if failed || matches!(p.child.try_wait(), Ok(Some(status)) if !status.success()) {
                    app.media.preview_error = Some(format!("Could not play {}.", label(&p.path)));
                }
                app.media.preview = None;
                cx.notify();
            });
        }).detach();
    }

    pub(crate) fn preview_control(&self, path: &Path, surface: &'static str, compact: bool, cx: &mut Context<Self>) -> Option<Div> {
        if !matches!(kind_of(path).0, "video" | "music") { return None; }
        let active = self.media.preview.as_ref().is_some_and(|p| p.path == path);
        let target = path.to_owned();
        let button = div().id(SharedString::from(format!("play-{surface}:{}", path.display())))
            .tab_index(0).aria_label(format!("{} {}", if active { "Stop" } else { "Play" }, label(path)))
            .cursor_pointer().size(px(if compact { 32. } else { 42. })).rounded_full()
            .flex().items_center().justify_center().border_1().border_color(rgb(0xffb2cd))
            .bg(ui::wash(0xffa3c5, tokens::ACCENT)).shadow(vec![ui::glow_shadow(tokens::ACCENT, 0.34, 16.)])
            .hover(|d| d.bg(rgb(0xffb2cd))).focus(|d| d.opacity(1.).border_color(rgb(tokens::TEXT)))
            .when(!active, |d| d.opacity(0.).group_hover("media-tile", |d| d.opacity(1.)))
            .when(active, |d| d.child(div().size(px(12.)).rounded(px(3.)).bg(rgb(tokens::BG))))
            .when(!active, |d| d.child(ui::icon("play", 19., rgb(tokens::BG))))
            .on_click(cx.listener(move |app, _, _, cx| {
                cx.stop_propagation();
                app.toggle_preview(&target, cx);
            }));
        Some(div().absolute().inset_0().flex().items_center().justify_center().child(button))
    }

    pub(crate) fn preview_status(&self, cx: &mut Context<Self>) -> Option<Div> {
        let row = div().flex_none().flex().items_center().gap_2().px_2().py_1().rounded(px(10.))
            .text_size(px(12.)).bg(tokens::hex_a(tokens::ACCENT, 0x16));
        if let Some(message) = &self.media.preview_error {
            return Some(row.child(div().flex_1().text_color(rgb(tokens::PEACH)).child(message.clone()))
                .child(icon_action("dismiss-playback", "x", "Dismiss").on_click(cx.listener(|app, _, _, cx| {
                    app.media.preview_error = None;
                    cx.notify();
                }))));
        }
        let preview = self.media.preview.as_ref()?;
        Some(row.child(ui::icon(kind_of(&preview.path).0, 15., rgb(tokens::ACCENT)))
            .child(div().flex_1().min_w_0().truncate().child(format!("Playing · {}", label(&preview.path))))
            .child(icon_action("stop-playback", "x", "Stop playback").on_click(cx.listener(|app, _, _, cx| {
                app.media.preview = None;
                cx.notify();
            }))))
    }
}
