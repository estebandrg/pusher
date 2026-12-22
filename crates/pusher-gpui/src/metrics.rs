use super::*;
use serde_json::Value;

pub fn numbers(row: &Value) -> Div {
    div()
        .text_size(px(12.))
        .text_color(muted(0.78))
        .child(summary(row))
}

fn summary(row: &Value) -> String {
    if row["views"].is_number() && row["posts"].as_i64() != Some(0) {
        format!(
            "{} views   ·   {} likes   ·   {} comments   ·   {} shares",
            row["views"], row["likes"], row["comments"], row["shares"]
        )
    } else {
        "Not measured yet".into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn ranks_by_views_and_distinguishes_unmeasured_posts() {
        let rows = json!([{"views": 0}, {"views": 200}]);
        assert_eq!(ranked(&rows)[0]["views"], 200);
        assert_eq!(summary(&Value::Null), "Not measured yet");
        assert!(
            summary(&json!({"views":0,"likes":0,"comments":0,"shares":0})).starts_with("0 views")
        );
        assert_eq!(
            visibility("private"),
            "Private post: TikTok gives no numbers for it"
        );
        assert_ne!(visibility("pending"), visibility("untracked"));
    }
}

use crate::decisions::{button, icon_action};
use serde_json::json;

pub struct Dashboard {
    days: u64,
    pub slot: Option<i64>,
    generation: u64,
    report: Option<Value>,
    pub error: Option<String>,
}

impl Dashboard {
    pub fn new() -> Self {
        Self {
            days: 30,
            slot: None,
            generation: 0,
            report: None,
            error: None,
        }
    }
    pub fn account(&self, id: i64) -> Option<Div> {
        let report = self.report.as_ref()?;
        let row = rows(&report["accounts"]).find(|a| a["account_id"].as_i64() == Some(id))?;
        Some(growth(row, self.days))
    }
}

fn rows(data: &Value) -> impl Iterator<Item = &Value> {
    data.as_array().into_iter().flatten()
}

fn ranked(data: &Value) -> Vec<&Value> {
    let mut sorted: Vec<_> = rows(data).collect();
    sorted.sort_by_key(|r| std::cmp::Reverse(r["views"].as_u64()));
    sorted
}

fn visibility(state: &str) -> &'static str {
    match state {
        "private" => "Private post: TikTok gives no numbers for it",
        "pending" => "Waiting for TikTok to make it public",
        "untracked" => "Published before metrics existed: no numbers",
        "none" => "Not published yet",
        "public" => "Public post",
        _ => "Visibility unavailable",
    }
}

fn stamp(v: &Value) -> Option<String> {
    let t = jiff::Timestamp::from_second(v.as_i64()?).ok()?;
    Some(
        t.to_zoned(jiff::tz::TimeZone::system())
            .strftime("%b %d · %H:%M")
            .to_string(),
    )
}

fn caption(text: impl Into<SharedString>) -> Div {
    div()
        .text_size(px(12.))
        .text_color(muted(0.7))
        .child(text.into())
}

fn growth(row: &Value, days: u64) -> Div {
    let data = &row["growth"];
    let mut card = div().flex().flex_col().gap_1();
    if data["samples"].as_u64().unwrap_or(0) >= 2 {
        let deltas = ["followers", "likes", "videos"]
            .into_iter()
            .filter_map(|name| {
                let change = data[name]["delta"].as_i64()?;
                Some(format!("{change:+} {name}"))
            })
            .collect::<Vec<_>>();
        if !deltas.is_empty() {
            card = card.child(
                caption(format!("Last {days} days   ·   {}", deltas.join("   ·   ")))
                    .text_color(rgb(tokens::LILAC)),
            );
        }
    } else {
        card = card.child(caption("Growth needs two profile readings in this period."));
    }
    card.children(
        stamp(&row["last_refresh"]).map(|at| caption(format!("Video numbers refreshed {at}"))),
    )
    .children(
        row["error"]
            .as_str()
            .map(|e| caption(e.to_owned()).text_color(rgb(tokens::PEACH))),
    )
}

fn section(title: impl Into<SharedString>) -> Div {
    ui::glass_card()
        .flex()
        .flex_none()
        .flex_col()
        .gap_3()
        .p_4()
        .child({
            let title = title.into();
            let (symbol, hue) = match title.as_ref() {
                "Accounts" => ("users", tokens::SKY_BLUE),
                "Top templates by views" => ("layout-template", tokens::PEACH),
                "Top variants by views" => ("git-branch", tokens::LILAC),
                "Views by posting hour · local time" => ("clock", tokens::MINT),
                _ => ("activity", tokens::ACCENT),
            };
            div().flex().items_center().gap_2()
                .child(ui::icon(symbol, 17., rgb(hue)))
                .child(div().text_size(px(15.)).font_weight(FontWeight::SEMIBOLD).child(title))
        })
}

fn ranking(data: &Value, name: &str, title: &str) -> Div {
    let entries = ranked(data);
    section(title.to_owned())
        .children(
            entries
                .is_empty()
                .then(|| caption("No measured posts in this period.")),
        )
        .children(entries.into_iter().enumerate().map(|(i, row)| {
            div()
                .flex()
                .items_center()
                .gap_3()
                .child(ui::badge(&format!("{:02}", i + 1), tokens::LILAC))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(
                            div()
                                .text_size(px(14.))
                                .truncate()
                                .child(row[name].as_str().unwrap_or("Untitled").to_owned()),
                        )
                        .child(numbers(row)),
                )
        }))
}

fn bars<'a>(points: Vec<(String, &'a Value)>, history: bool) -> Div {
    let peak = points
        .iter()
        .filter_map(|(_, r)| r["views"].as_u64())
        .max()
        .unwrap_or(1)
        .max(1);
    div()
        .flex()
        .flex_col()
        .gap_2()
        .children(points.is_empty().then(|| caption("No measurements yet.")))
        .children(points.into_iter().map(|(label, row)| {
            let views = row["views"].as_u64().unwrap_or(0);
            let fraction = views as f32 / peak as f32;
            div()
                .flex()
                .flex_col()
                .gap_1()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(caption(label).w(px(if history { 116. } else { 48. })))
                        .child(
                            div()
                                .flex_1()
                                .h(px(9.))
                                .rounded_full()
                                .bg(rgb(tokens::ROW_ACTIVE))
                                .overflow_hidden()
                                .child(
                                    div()
                                        .h_full()
                                        .rounded_full()
                                        .w(gpui::relative(fraction))
                                        .bg(ui::wash(tokens::LILAC, tokens::ACCENT)),
                                ),
                        )
                        .child(caption(views.to_string()).text_color(rgb(tokens::TEXT))),
                )
                .children(history.then(|| numbers(row)))
        }))
}

fn overview(data: &Value, days: u64) -> Div {
    let hours = rows(&data["hours"])
        .filter_map(|r| Some((format!("{:02}:00", r["local_hour"].as_u64()?), r)))
        .collect::<Vec<_>>();
    let accounts = ranked(&data["accounts"]);
    let total = |key: &str| {
        rows(&data["hours"])
            .filter_map(|h| h[key].as_u64())
            .sum::<u64>()
    };
    div().flex().flex_col().gap_3()
        .child(div().flex().flex_wrap().gap_2()
            .children([
                ("posts", "Measured posts", "clapperboard", tokens::PEACH),
                ("views", "Views", "eye", tokens::SKY_BLUE),
                ("likes", "Likes", "heart", tokens::ACCENT),
                ("comments", "Comments", "message-square", tokens::LILAC),
                ("shares", "Shares", "share", tokens::MINT),
            ].map(|(key,label,symbol,hue)| {
                let glyph = match symbol {
                    "heart" | "share" => ui::mark(symbol, 18., hue),
                    _ => ui::icon(symbol, 18., rgb(hue)),
                };
                ui::glass_card().min_w(px(150.)).flex_1().p_3().flex().flex_col().gap_1()
                    .border_color(hex_a(hue, 0x36))
                    .child(div().flex().items_center().justify_between()
                        .child(div().text_size(px(22.)).font_weight(FontWeight::SEMIBOLD).text_color(rgb(tokens::TEXT))
                            .child(if key!="posts" && hours.is_empty(){"—".into()}else{total(key).to_string()}))
                        .child(glyph))
                    .child(caption(label))
            })))
        .child(div().flex().items_center().gap_2().px_1()
            .child(crate::social::logo("TikTok", 22.))
            .child(caption("Private posts have no video metrics until TikTok approves the app audit.").flex_1()))
        .child(section("Accounts")
            .children(accounts.is_empty().then(||caption("No linked accounts in this workspace.")))
            .children(accounts.into_iter().map(|row|{
                div().flex().flex_col().gap_1()
                    .child(div().text_size(px(14.)).child(row["account"].as_str().unwrap_or_default().to_owned()))
                    .child(numbers(row)).child(growth(row,days))
            })))
        .child(section("Views by posting hour · local time").child(bars(hours,false)))
        .child(ranking(&data["templates"],"template","Top templates by views"))
        .child(ranking(&data["variants"],"variant","Top variants by views"))
}

fn history(data: &Value) -> Div {
    let mut page = section(visibility(data["visibility"].as_str().unwrap_or_default()));
    for id in rows(&data["post_ids"]).filter_map(Value::as_str) {
        let points = rows(&data["snapshots"])
            .filter(|s| s["post_id"].as_str() == Some(id))
            .filter_map(|s| Some((stamp(&s["at"])?, s)))
            .collect();
        page = page
            .child(caption(format!("Views over time   ·   Video {id}")))
            .child(bars(points, true));
    }
    page
}

impl PusherApp {
    pub(crate) fn refresh_metrics(&mut self, cx: &mut Context<Self>) {
        if !matches!(self.page, Page::Metrics | Page::Accounts) {
            return;
        }
        let m = &mut self.metrics;
        m.generation += 1;
        let generation = m.generation;
        m.report = None;
        m.error = None;
        let (name, body) = match m.slot {
            Some(id) => ("metrics.post", json!({"slot_id":id})),
            None => (
                "metrics.overview",
                json!({"since":now_secs().saturating_sub(m.days*86400)}),
            ),
        };
        let client = self.client.clone();
        cx.spawn(async move |this, cx| {
            let reply = cx
                .background_executor()
                .spawn(async move { client.call(name, &body, Duration::from_secs(10)) })
                .await;
            let _ = this.update(cx, |a, c| {
                if a.metrics.generation != generation {
                    return;
                }
                match reply {
                    Ok(data) => a.metrics.report = Some(data),
                    Err(e) => a.metrics.error = Some(format!("Metrics unavailable: {e}")),
                }
                c.notify()
            });
        })
        .detach();
        cx.notify()
    }

    pub(crate) fn metrics_link(&self, id: i64, cx: &mut Context<Self>) -> Stateful<Div> {
        icon_action(SharedString::from(format!("metrics-{id}")), "activity", "View metrics")
        .on_click(cx.listener(move |a, _, _, c| {
            a.metrics.slot = Some(id);
            a.go(Page::Metrics, c);
        }))
    }

    pub(crate) fn metrics_view(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let m = &self.metrics;
        let mut header = div()
            .flex()
            .flex_none()
            .flex_wrap()
            .items_center()
            .gap_2()
            .child(ui::page_title("activity", "Metrics"))
            .child(div().flex_1());
        if m.slot.is_some() {
            header = header
                .child(
                    icon_action("metrics-back", "chevron-left", "Back to posts")
                        .on_click(cx.listener(|a, _, _, c| a.go(Page::Posts, c))),
                )
                .child(
                    button("metrics-overview", "Overview", false).on_click(cx.listener(
                        |a, _, _, c| {
                            a.metrics.slot = None;
                            a.refresh_metrics(c)
                        },
                    )),
                );
        } else {
            header = header.children([7, 30, 90].map(|days| {
                crate::studio::chip_button(
                    format!("period-{days}").into(),
                    format!("{days}d"),
                    m.days == days,
                    tokens::ACCENT,
                )
                .aria_label(SharedString::from(format!("Last {days} days")))
                .on_click(cx.listener(move |a, _, _, c| {
                    a.metrics.days = days;
                    a.refresh_metrics(c)
                }))
            }));
        }
        let content = match (&m.report, &m.error) {
            (Some(data), _) if m.slot.is_some() => history(data),
            (Some(data), _) => overview(data, m.days),
            (_, Some(error)) => caption(error.clone()).text_color(rgb(tokens::PEACH)),
            _ => caption("Loading workspace metrics…"),
        };
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .gap_3()
            .p_3()
            .child(
                header.child(
                    icon_action("reload-metrics", "refresh-cw", "Refresh metrics")
                        .on_click(cx.listener(|a, _, _, c| a.refresh_metrics(c))),
                ),
            )
            .child(
                div()
                    .id(if m.slot.is_some() {
                        "post-history"
                    } else {
                        "metric-rankings"
                    })
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .child(content),
            )
            .into_any_element()
    }
}
