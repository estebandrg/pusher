use crate::*;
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
    fn an_export_reports_its_file_or_the_refusal_as_it_is() {
        let done = |rows| export_outcome(&Ok(json!({"path": "/ws/media/exports/m.csv", "rows": rows})));
        assert_eq!(done(2), Ok("Exported 2 posts to /ws/media/exports/m.csv".into()));
        assert_eq!(done(1), Ok("Exported 1 post to /ws/media/exports/m.csv".into()));
        assert_eq!(export_outcome(&Err("Could not write the export: full".into())), Err("Could not write the export: full".into()));
        assert!(export_outcome(&Ok(json!({}))).is_err());
    }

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

/// What to say about a `metrics.export` reply; a refusal is shown as the daemon wrote it.
fn export_outcome(reply: &Result<Value, String>) -> Result<String, String> {
    let data = reply.as_ref().map_err(Clone::clone)?;
    let (Some(path), Some(count)) = (data["path"].as_str(), data["rows"].as_u64()) else {
        return Err("The service did not say where the export is.".into());
    };
    Ok(format!("Exported {count} {} to {path}", if count == 1 { "post" } else { "posts" }))
}

pub struct Dashboard {
    days: u64,
    platform: Option<&'static str>,
    pub slot: Option<i64>,
    generation: u64,
    report: Option<Value>,
    pub error: Option<String>,
    exporting: bool,
    export: Option<Result<String, String>>,
}

impl Dashboard {
    pub fn new() -> Self {
        Self {
            days: 30,
            platform: None,
            slot: None,
            generation: 0,
            report: None,
            error: None,
            exporting: false,
            export: None,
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

pub(crate) fn visibility(state: &str) -> &'static str {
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

const NETWORKS: [(&str, &str, u32); 3] = [
    ("tiktok", "TikTok", tokens::SKY_BLUE),
    ("instagram", "Instagram", tokens::LILAC),
    ("youtube", "YouTube", tokens::ACCENT),
];

fn network_rows<'a>(data: &'a Value, network: &str) -> Vec<&'a Value> {
    ranked(&data["accounts"]).into_iter().filter(|row| {
        row["network"].as_str().unwrap_or("unknown") == network
    }).collect()
}

fn platform_totals(accounts: &[&Value]) -> [u64; 5] {
    ["posts", "views", "likes", "comments", "shares"].map(|key|
        accounts.iter().filter_map(|row| row[key].as_u64()).sum())
}

#[test]
fn platform_metrics_do_not_merge_handles_or_count_missing_data() {
    let report = json!({"accounts":[
        {"account":"@same","network":"youtube","posts":1,"views":0},
        {"account":"@same","network":"tiktok","posts":2,"views":7,"likes":3},
        {"account":"@two","network":"tiktok","posts":1,"views":12,"comments":1},
        {"account":"@old","views":20}
    ]});
    assert_eq!(platform_totals(&network_rows(&report, "tiktok")), [3,19,3,1,0]);
    assert_eq!(platform_totals(&network_rows(&report, "youtube")), [1,0,0,0,0]);
    assert!(network_rows(&report, "instagram").is_empty());
    assert_eq!(network_rows(&report, "unknown").len(), 1);
}

fn platforms(data: &Value, days: u64, selected: Option<&str>, cx: &mut Context<PusherApp>) -> Div {
    let mut networks = NETWORKS.to_vec();
    if rows(&data["accounts"]).any(|row| row["network"].as_str().is_none()) {
        networks.push(("unknown", "Unspecified", tokens::LABEL));
    }
    let active = networks.iter().find(|(key,_,_)| Some(*key) == selected)
        .or_else(|| networks.iter().find(|(key,_,_)| !network_rows(data,key).is_empty()))
        .copied().unwrap_or(NETWORKS[0]);
    let mut tabs = div().flex().flex_wrap().gap_3();
    for (key, label, hue) in networks {
        let accounts = network_rows(data, key);
        let [posts,views,likes,comments,shares] = platform_totals(&accounts);
        let chosen = active.0 == key;
        let amount = |v: u64| if posts == 0 { "—".to_owned() } else { v.to_string() };
        let note = match accounts.len() {
            0 => "No accounts".into(),
            1 => "1 account".into(),
            n => format!("{n} accounts"),
        };
        let tab = div().id(SharedString::from(format!("platform-{key}"))).tab_index(0).aria_selected(chosen)
            .aria_label(format!("Show {label} accounts")).cursor_pointer()
            .min_w(px(226.)).flex_1().flex().flex_col().gap_3().p_4().rounded(px(17.))
            .bg(ui::wash(if chosen {0x302332} else {0x211b25}, 0x100d14))
            .border_1().border_color(hex_a(hue, if chosen {0xbb} else {0x32}))
            .shadow(vec![ui::glow_shadow(hue, if chosen && !ui::reduced_motion() {0.12} else {0.}, 18.)])
            .hover(move |d| d.border_color(rgb(hue)).bg(hex_a(hue,0x16)))
            .focus(|d| d.border_color(rgb(tokens::TEXT)))
            .child(div().flex().items_center().gap_2()
                .child(crate::social::logo(label, 29.))
                .child(div().flex_1().text_size(px(16.)).font_weight(FontWeight::SEMIBOLD).child(label))
                .child(ui::selection_mark(chosen)))
            .child(div().flex().items_center().gap_2().flex_wrap()
                .child(div().text_size(px(26.)).text_color(rgb(hue)).font_weight(FontWeight::SEMIBOLD).child(amount(views)))
                .child(caption("views")).child(div().flex_1()).child(caption(format!("{posts} posts"))))
            .child(div().flex().flex_wrap().gap_3()
                .children([("heart",likes,"Likes"),("message-square",comments,"Comments"),("share",shares,"Shares")].map(|(icon,v,label)| {
                    div().id(icon).flex().items_center().gap_1().text_size(px(13.)).aria_label(format!("{label}: {}",amount(v)))
                        .child(if icon == "message-square" { ui::icon(icon, 14., rgb(hue)) } else { ui::mark(icon, 14., hue) }).child(amount(v))
                })))
            .child(div().flex().items_center().justify_between().pt_2().border_t_1()
                .border_color(hex_a(hue,0x30)).child(caption(note))
                .child(ui::icon(if chosen { "chevron-down" } else { "chevron-right" }, 15.,rgb(hue))))
            .on_click(cx.listener(move |app, _, _, cx| {
                app.metrics.platform = Some(key);
                cx.notify();
            }));
        tabs = tabs.child(ui::reveal_choice(format!("platform-in-{key}-{days}"), tab));
    }
    let (key, label, hue) = active;
    let accounts = network_rows(data, key);
    let peak = accounts.iter().filter_map(|a| a["views"].as_u64()).max().unwrap_or(0).max(1);
    let panel = div().flex().flex_col().gap_3()
        .child(div().flex().items_center().gap_2().child(crate::social::logo(label, 22.))
            .child(div().text_size(px(15.)).font_weight(FontWeight::SEMIBOLD).child(format!("{label} accounts")))
            .child(div().flex_1())
            .child(button("metrics-accounts", "Manage accounts", false)
                .on_click(cx.listener(|app, _, _, cx| app.go(Page::Accounts, cx)))))
        .children(accounts.is_empty().then(|| caption(format!("Link a {label} account to see its performance here."))))
        .children((key == "unknown").then(|| caption("Restart the updated local service to see platform names.")))
        .children(accounts.into_iter().map(|row| {
            let fraction = row["views"].as_u64().unwrap_or(0) as f32 / peak as f32;
            div().flex().flex_wrap().items_center().gap_3().p_3().rounded(px(12.))
                .bg(hex_a(hue,0x09)).hover(move |d| d.bg(hex_a(hue,0x13)))
                .child(div().flex_1().min_w(px(185.)).flex().flex_col().gap_1()
                    .child(div().truncate().text_size(px(14.)).font_weight(FontWeight::SEMIBOLD)
                        .child(row["account"].as_str().unwrap_or_default().to_owned()))
                    .child(numbers(row))
                    .children((fraction>0.).then(|| div().mt_1().h(px(4.)).rounded_full().bg(hex_a(hue,0x20))
                        .child(div().h_full().rounded_full().w(gpui::relative(fraction)).bg(ui::wash(hue, tokens::ACCENT))))))
                .child(growth(row,days).flex_1().min_w(px(180.)))
        }))
        .children((key=="tiktok").then(|| caption("Private posts have no video metrics until TikTok approves the app audit.")));
    div().flex().flex_col().gap_4().pt_2().child(ui::section_label("layers", "By platform", tokens::LILAC))
        .child(tabs).child(ui::reveal_choice(format!("platform-accounts-{key}-{days}"), panel))
}

fn overview(data: &Value, days: u64, selected: Option<&str>, density: Density, cx: &mut Context<PusherApp>) -> Div {
    let hours = rows(&data["hours"])
        .filter_map(|r| Some((format!("{:02}:00", r["local_hour"].as_u64()?), r)))
        .collect::<Vec<_>>();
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
                if density == Density::Compact {
                    let value = if key != "posts" && hours.is_empty() { "—".into() } else { total(key).to_string() };
                    return div().flex().items_center().gap_1().child(glyph).child(caption(label))
                        .child(div().font_weight(FontWeight::SEMIBOLD).text_size(px(13.)).child(value));
                }
                ui::glass_card().min_w(px(density.pick(118.,150.,180.))).flex_1().p(px(density.padding())).flex().flex_col().gap_1()
                    .border_color(hex_a(hue, 0x36))
                    .child(div().flex().items_center().justify_between()
                        .child(div().text_size(px(density.pick(18.,22.,28.))).font_weight(FontWeight::SEMIBOLD).text_color(rgb(tokens::TEXT))
                            .child(if key!="posts" && hours.is_empty(){"—".into()}else{total(key).to_string()}))
                        .child(glyph))
                    .child(caption(label))
            })))
        .child(platforms(data, days, selected, cx))
        .children((!hours.is_empty()).then(|| div().flex().flex_col().gap_3().pt_3()
            .child(ui::section_label("trending-up", "Across all platforms", tokens::MINT))
            .child(section("Views by posting hour · local time").child(bars(hours,false)))
            .child(div().flex().flex_wrap().gap_3()
                .child(ranking(&data["templates"],"template","Top templates by views").flex_1().min_w(px(230.)))
                .child(ranking(&data["variants"],"variant","Top variants by views").flex_1().min_w(px(230.))))))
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
        if m.slot.is_none() && self.page == Page::Metrics {
            self.load_experiments(cx);
        }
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

    fn export_metrics(&mut self, cx: &mut Context<Self>) {
        if self.metrics.exporting {
            return;
        }
        self.metrics.exporting = true;
        self.metrics.export = None;
        let client = self.client.clone();
        cx.spawn(async move |this, cx| {
            let reply = cx
                .background_executor()
                .spawn(async move { client.call("metrics.export", &json!({}), Duration::from_secs(30)) })
                .await;
            let _ = this.update(cx, |a, c| {
                a.metrics.exporting = false;
                a.metrics.export = Some(export_outcome(&reply));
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
            header = header.child(
                button("metrics-export", if m.exporting { "Exporting…" } else { "Export CSV" }, false)
                    .on_click(cx.listener(|a, _, _, c| a.export_metrics(c))),
            );
        }
        let export = m.export.as_ref().filter(|_| m.slot.is_none()).map(|outcome| match outcome {
            Ok(text) => caption(text.clone()).text_color(rgb(tokens::MINT)),
            Err(text) => caption(text.clone()).text_color(rgb(tokens::PEACH)),
        });
        let content = match (&m.report, &m.error) {
            (Some(data), _) if m.slot.is_some() => history(data),
            (Some(data), _) => overview(data, m.days, m.platform, self.settings.density(Area::Metrics), cx),
            (_, Some(error)) => caption(error.clone()).text_color(rgb(tokens::PEACH)),
            _ => caption("Loading workspace metrics…"),
        };
        let experiments = m.slot.is_none().then(|| self.experiments_card(cx));
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .gap(px(self.settings.density(Area::Metrics).gap()))
            .p(px(self.settings.density(Area::Metrics).padding()))
            .child(
                header.child(
                    icon_action("reload-metrics", "refresh-cw", "Refresh metrics")
                        .on_click(cx.listener(|a, _, _, c| a.refresh_metrics(c))),
                ),
            )
            .children(export)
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
                    .child(content)
                    .children(experiments.map(|card| card.mt_3())),
            )
            .into_any_element()
    }
}
