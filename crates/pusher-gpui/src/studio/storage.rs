//! The read-only "disk used" card.

use super::*;
use serde_json::{Value, json};

fn size(bytes: u64) -> String {
    if bytes < 1024 {
        return format!("{bytes} B");
    }
    let mut value = bytes as f64 / 1024.0;
    let mut unit = 0;
    let units = ["KB", "MB", "GB", "TB"];
    while value >= 1024.0 && unit + 1 < units.len() {
        value /= 1024.0;
        unit += 1;
    }
    format!("{value:.1} {}", units[unit])
}

fn rows(data: &Value) -> Option<Vec<(&'static str, String)>> {
    [("renders", "Renders"), ("projects", "Projects"), ("library", "Media library"), ("trash", "Trash"), ("backups", "Database backups"), ("total", "Total")]
        .into_iter()
        .map(|(key, label)| Some((label, size(data[key].as_u64()?))))
        .collect()
}

impl PusherApp {
    /// Measure in the background: walking a large library takes a while.
    pub(super) fn load_storage(&mut self, cx: &mut Context<Self>) {
        if self.studio.storage_loading {
            return;
        }
        self.studio.storage_loading = true;
        let client = self.client.clone();
        cx.spawn(async move |this, cx| {
            let reply = cx
                .background_executor()
                .spawn(async move { client.call("storage.summary", &json!({}), Duration::from_secs(60)) })
                .await;
            let _ = this.update(cx, |app, cx| {
                app.studio.storage_loading = false;
                app.studio.storage = Some(reply);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(super) fn storage_card(&self) -> Div {
        let note = |text: String| div().text_size(px(12.)).text_color(muted(0.65)).child(text);
        let mut card = ui::panel().flex().flex_col().gap_2().p_3()
            .child(div().text_size(px(13.)).font_weight(FontWeight::SEMIBOLD).child("Disk used on this computer · all workspaces"));
        match &self.studio.storage {
            None => card = card.child(note("Measuring…".into())),
            Some(Err(e)) => card = card.child(note(e.clone()).text_color(rgb(tokens::PEACH))),
            Some(Ok(data)) => match rows(data) {
                None => card = card.child(note("The service sent an incomplete answer.".into())),
                Some(rows) => {
                    card = card.children(rows.into_iter().map(|(label, value)| {
                        div().flex().justify_between().gap_3().text_size(px(12.5))
                            .child(div().child(label)).child(div().child(value))
                    }));
                    if let Some(n) = data["unreadable"].as_u64().filter(|n| *n > 0) {
                        card = card.child(note(format!("{n} item(s) could not be read and are not counted.")));
                    }
                }
            },
        }
        card
    }
}

#[cfg(test)]
mod tests {
    use super::{json, rows, size};

    #[test]
    fn sizes_are_readable_and_a_partial_reply_is_not_shown_as_zero() {
        assert_eq!(size(0), "0 B");
        assert_eq!(size(1023), "1023 B");
        assert_eq!(size(1536), "1.5 KB");
        assert_eq!(size(5 * 1024 * 1024 * 1024), "5.0 GB");
        let reply = json!({"renders": 1, "projects": 2, "library": 3, "trash": 4, "backups": 5, "total": 15, "unreadable": 0});
        let shown = rows(&reply).unwrap();
        assert_eq!(shown.iter().map(|(l, v)| (*l, v.as_str())).collect::<Vec<_>>(), [
            ("Renders", "1 B"), ("Projects", "2 B"), ("Media library", "3 B"), ("Trash", "4 B"), ("Database backups", "5 B"), ("Total", "15 B")]);
        assert_eq!(rows(&json!({"renders": 1})), None);
    }
}
