//! Publishing calendar. The same filtered civil-day buckets drive every layout.
use super::planner::{Days, Period, platform, upload_start};
use super::*;
use crate::social;
use jiff::civil::Date;

pub(super) fn row_bar() -> Div {
    div().flex().flex_none().items_center().flex_wrap().gap_2()
}
pub(super) fn column() -> Div {
    div().flex().flex_col().flex_none().min_w_0().gap_2()
}
pub(super) fn quiet(text: String) -> Div {
    div().text_size(px(12.)).text_color(muted(0.7)).child(text)
}
fn light(hue: u32, size: f32) -> Div {
    div()
        .size(px(size))
        .flex_none()
        .rounded_full()
        .bg(rgb(hue))
        .shadow(vec![ui::glow_shadow(hue, 0.48, size * 1.7)])
}

impl PusherApp {
    pub(crate) fn close_calendar_upload(&mut self) {
        self.overview.planner.adding = false;
        self.reset_upload_choice();
    }

    pub(crate) fn calendar_scheduled(&mut self, at: i64, cx: &mut Context<Self>) {
        if self.page != Page::Calendar {
            return;
        }
        self.close_calendar_upload();
        self.overview.planner = planner::Planner {
            focus: om::local_date(at, &tz()),
            ..Default::default()
        };
        self.overview.message = Some((
            Tone::Good,
            format!("Scheduled for {} · local time", fmt_local(at, &tz())),
        ));
        self.overview_reload(cx);
    }

    fn open_upload(&mut self, day: Date, cx: &mut Context<Self>) {
        let (next, time) = example_slot_now();
        let date = upload_start(day, next.parse().unwrap_or(day));
        let p = &mut self.overview.planner;
        p.adding = true;
        let (network, account) = (p.network, p.account.clone());
        self.overview.selected = None;
        self.overview.message = None;
        self.prepare_upload(date.to_string(), time, network, account.as_deref());
        self.calendar_load_studio(false, cx);
        cx.notify();
    }

    fn focus_date(&mut self, date: Option<Date>, period: Period, cx: &mut Context<Self>) {
        let o = &mut self.overview;
        o.planner.focus = date;
        o.planner.period = period;
        o.selected = None;
        o.resched = None;
        cx.notify();
    }

    pub(crate) fn calendar_view(&self, _f: &Frame, width: f32, cx: &mut Context<Self>) -> AnyElement {
        let o = &self.overview;
        let p = &o.planner;
        let density = self.settings.density(crate::Area::Calendar);
        let zone = tz();
        let today = jiff::Timestamp::now().to_zoned(zone.clone()).date();
        let focus = p.focus.unwrap_or(today);
        let prefs = self.settings.prefs;
        let days = p.buckets(focus, &zone, &o.slots, self.calendar_accounts(), prefs.sunday_first);
        let total: usize = days.values().map(Vec::len).sum();
        let period = p.period;
        let mut page = div()
            .id(if p.adding {
                "upload-editor"
            } else if o.selected.is_some() {
                "calendar-inspector"
            } else {
                "orbit-calendar"
            })
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .overflow_y_scroll()
            .p(px(density.padding()))
            .gap(px(density.gap()));
        if p.adding {
            return page
                .children(self.paused_banner(cx))
                .child(self.calendar_upload_form(cx))
                .into_any_element();
        }
        if let Some(gate) = self.overview_gate("your publishing calendar", cx) {
            return page.child(gate).into_any_element();
        }
        if let Some(slot) = days.values().flatten().find(|s| Some(s.id) == o.selected) {
            return page
                .child(
                    row_bar()
                        .child(
                            button("back-to-calendar", "Back to calendar", false).on_click(cx.listener(
                                |app, _, _, cx| {
                                    app.overview.selected = None;
                                    cx.notify()
                                },
                            )),
                        )
                        .child(social::logo(platform(self.calendar_accounts(), &slot.account), 22.))
                        .child(caption(&fmt_local(slot.at, &zone))),
                )
                .children(self.paused_banner(cx))
                .children(o.message.as_ref().map(|(t, m)| note(*t, m)))
                .child(self.slot_details(slot, &zone, cx))
                .into_any_element();
        }
        let modes = [(Period::Day, "Day"), (Period::Week, "Week"), (Period::Month, "Month")].map(|(mode, name)| {
            chip_button(
                format!("period-{name}").into(),
                name.into(),
                period == mode,
                tokens::LILAC,
            )
            .on_click(cx.listener(move |app, _, _, cx| app.focus_date(app.overview.planner.focus, mode, cx)))
        });
        let title = column()
            .gap_1()
            .child(
                row_bar()
                    .child(light(tokens::SKY_BLUE, 6.))
                    .child(caption("Publishing calendar")),
            )
            .child(
                div()
                    .text_size(px(if width < 540. { 19. } else { 26. }))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(period.label(focus, prefs.sunday_first)),
            )
            .child(
                row_bar()
                    .gap_1()
                    .child(icon_action("orbit-prev", "chevron-left", "Previous period").on_click(
                        cx.listener(move |app, _, _, cx| app.focus_date(Some(period.shift(focus, -1)), period, cx)),
                    ))
                    .child(
                        button("orbit-today", "Today", false)
                            .on_click(cx.listener(|app, _, _, cx| app.focus_date(None, Period::Day, cx))),
                    )
                    .child(icon_action("orbit-next", "chevron-right", "Next period").on_click(
                        cx.listener(move |app, _, _, cx| app.focus_date(Some(period.shift(focus, 1)), period, cx)),
                    ))
                    .child(ui::badge(
                        &format!("{total} post{}", if total == 1 { "" } else { "s" }),
                        tokens::SKY_BLUE,
                    )),
            );
        let hero = row_bar()
            .relative()
            .overflow_hidden()
            .justify_between()
            .rounded(px(18.))
            .p_4()
            .border_1()
            .border_color(hex_a(tokens::LILAC, 55))
            .bg(ui::card_wash(0x201b43, 0x391730))
            // Only where the artwork fits between the longest date and the button.
            .children((width > 820.).then(|| {
                div()
                    .absolute()
                    .right(px(144.))
                    .top(px(4.))
                    .w(px(272.))
                    .h(px(112.))
                    .child(ui::orbit().text_color(hex_a(tokens::LILAC, 130)))
                    .child(light(tokens::PEACH, 20.).absolute().left(px(126.)).top(px(46.)))
                    .child(light(tokens::SKY_BLUE, 7.).absolute().left(px(208.)).top(px(64.)))
            }))
            .child(title)
            .child(
                button("add-upload", "Add upload", true)
                    .child(ui::icon("plus", 15., rgb(tokens::BG)))
                    .on_click(cx.listener(move |app, _, _, cx| app.open_upload(focus, cx))),
            );
        // The view switch and refresh wrap together, never the button alone.
        let views = div()
            .flex()
            .flex_none()
            .items_center()
            .gap_2()
            .ml_auto()
            .children(
                [
                    (
                        false,
                        match period {
                            Period::Day => "Timeline",
                            Period::Week => "Board",
                            Period::Month => "Grid",
                        },
                    ),
                    (true, "Agenda"),
                ]
                .map(|(agenda, label)| {
                    chip_button(
                        format!("view-{label}").into(),
                        label.into(),
                        agenda == prefs.calendar_agenda,
                        tokens::SKY_BLUE,
                    )
                    .on_click(cx.listener(move |app, _, _, cx| app.customize(|p, _| p.calendar_agenda = agenda, cx)))
                }),
            )
            .child(
                icon_action("cal-refresh", "refresh-cw", "Refresh posts and accounts").on_click(cx.listener(
                    |app, _, _, cx| {
                        app.calendar_load_studio(true, cx);
                        app.overview_reload(cx)
                    },
                )),
            );
        let toolbar = row_bar().children(modes).child(views);
        page = page
            .child(hero)
            .children(self.paused_banner(cx))
            .child(self.automation_switch(cx))
            .child(toolbar)
            .child(self.calendar_filters(cx))
            .children(o.loaded.then(|| self.campaigns_card(cx)))
            .children(o.message.as_ref().map(|(t, m)| note(*t, m)));
        // Missed uploads must remain discoverable outside the displayed period.
        let missed = om::missed(&o.slots);
        if let Some(slot) = missed.first() {
            let id = slot.id;
            let date = om::local_date(slot.at, &zone);
            page = page.child(
                row_bar()
                    .child(ui::badge(
                        &format!("{} missed across all dates", missed.len()),
                        tokens::PEACH,
                    ))
                    .child(button("review-missed", "Review oldest", false).on_click(cx.listener(
                        move |app, _, _, cx| {
                            app.overview.planner = planner::Planner {
                                focus: date,
                                ..Default::default()
                            };
                            app.select_slot(id, cx);
                        },
                    ))),
            );
        }
        page = page.children(self.recovery_view(!missed.is_empty(), &zone, cx));
        let body = if prefs.calendar_agenda {
            self.agenda(&days, &zone, false, cx)
        } else {
            match period {
                Period::Day => self.agenda(&days, &zone, true, cx),
                Period::Week => self.week_board(&days, &zone, today, density.agenda(width), cx),
                Period::Month => self.month_grid(&days, today, width, cx),
            }
        };
        page.child(body).into_any_element()
    }

    /// Standing campaigns: one line until opened, so the calendar stays in view.
    fn campaigns_card(&self, cx: &mut Context<Self>) -> Div {
        let o = &self.overview;
        let open = o.campaigns_open;
        let waiting = o.campaigns.iter().filter(|c| c.attention.is_some()).count();
        let header = row_bar()
            .id("campaigns-toggle")
            .tab_index(0)
            .aria_label(if open { "Hide campaigns" } else { "Show campaigns" })
            .px(px(6.))
            .rounded(px(8.))
            .border_1()
            .border_color(hex_a(tokens::LILAC, 0))
            .cursor_pointer()
            .focus(|d| d.border_color(rgb(tokens::ACCENT)))
            .child(ui::icon("refresh-cw", 14., rgb(tokens::LILAC)))
            .child(div().text_size(px(13.)).font_weight(FontWeight::SEMIBOLD).child("Campaigns"))
            .child(quiet(if o.campaigns.is_empty() { "None yet".into() } else { campaign_model::summary(&o.campaigns) }))
            .children((waiting > 0).then(|| ui::badge(&format!("{waiting} need{} you", if waiting == 1 { "s" } else { "" }), tokens::PEACH)))
            .child(ui::icon(if open { "chevron-down" } else { "chevron-right" }, 14., muted(0.6)).ml_auto())
            .on_click(cx.listener(|app, _, _, cx| {
                app.overview.campaigns_open = !app.overview.campaigns_open;
                cx.notify()
            }));
        let rows = o.campaigns.iter().map(|c| {
            let (id, active) = (c.id, c.active);
            let (action, command, done) = if active {
                ("Pause", "campaign.pause", format!("“{}” is paused. Uploads already in the calendar stay.", c.name))
            } else {
                ("Resume", "campaign.resume", format!("“{}” is active again.", c.name))
            };
            let opened = o.campaign.as_ref().filter(|open| open.id == id);
            let summary = div()
                .flex()
                .items_center()
                .gap_2()
                .min_w_0()
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_w_0()
                        .gap(px(2.))
                        .child(div().truncate().text_size(px(13.)).child(c.name.clone()))
                        .child(quiet(c.plan.clone()))
                        .children(c.attention.as_ref().map(|why| div().text_size(px(12.)).text_color(rgb(tokens::PEACH)).child(why.clone()))),
                )
                .children((!active).then(|| ui::badge("Paused", tokens::LILAC)))
                .child(
                    button(SharedString::from(format!("campaign-open-{id}")), if opened.is_some() { "Close" } else { "Open" }, false)
                        .aria_label(format!("{} campaign {}", if opened.is_some() { "Close" } else { "Open" }, c.name))
                        .on_click(cx.listener(move |app, _, _, cx| app.toggle_campaign(id, cx))),
                )
                .child(
                    button(SharedString::from(format!("campaign-{id}")), action, false)
                        .aria_label(format!("{action} campaign {}", c.name))
                        .on_click(cx.listener(move |app, _, _, cx| {
                            app.slot_call(command, json!({"id": id}), action, done.clone(), cx)
                        })),
                );
            column().child(summary).children(opened.map(|open| self.campaign_details(open, cx)))
        }).collect::<Vec<_>>();
        column()
            .p_2()
            .rounded(px(12.))
            .border_1()
            .border_color(hex_a(tokens::LILAC, 40))
            .bg(hex_a(tokens::LILAC, 10))
            .child(header)
            .children(open.then(|| {
                column()
                    .children(rows)
                    .child(match &o.form {
                        Some(view) => self.campaign_form_view(view, cx),
                        None => row_bar().child(
                            button("campaign-new", "New campaign", false)
                                .on_click(cx.listener(|app, _, window, cx| app.new_campaign_form(window, cx))),
                        ),
                    })
            }))
    }

    fn campaign_details(&self, open: &OpenCampaign, cx: &mut Context<Self>) -> Div {
        let id = open.id;
        let out = column().pl_3().border_l_1().border_color(hex_a(tokens::LILAC, 68));
        let detail = match &open.detail {
            None => return out.child(quiet("Loading…".into())),
            Some(Err(e)) => {
                return out.child(note(Tone::Bad, e)).child(
                    row_bar().child(
                        button(SharedString::from(format!("campaign-retry-{id}")), "Retry", false)
                            .on_click(cx.listener(move |app, _, _, cx| app.campaign_load(id, cx))),
                    ),
                );
            }
            Some(Ok(detail)) => detail,
        };
        let occurrences = detail.occurrences.iter().enumerate().map(|(i, occ)| {
            let slot = occ.slot_id.filter(|slot| self.overview.slots.iter().any(|s| s.id == *slot));
            row_bar()
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_w_0()
                        .child(div().text_size(px(12.5)).child(format!("{} · {}", occ.when, occ.outcome)))
                        .children(occ.what.clone().map(quiet)),
                )
                .children(slot.map(|slot| {
                    button(SharedString::from(format!("campaign-slot-{id}-{i}")), "View post", false)
                        .aria_label(format!("View post {}", occ.when))
                        .on_click(cx.listener(move |app, _, _, cx| app.show_slot(slot, cx)))
                }))
        }).collect::<Vec<_>>();
        let actions = if open.removing {
            row_bar().child(quiet("Removing…".into()))
        } else if open.confirm_remove {
            row_bar()
                .child(quiet("Remove this campaign?".into()))
                .child(self.campaign_remove_button(id, &detail.name, false, cx))
                .child(self.campaign_remove_button(id, &detail.name, true, cx))
                .child(button(SharedString::from(format!("campaign-remove-back-{id}")), "Back", false).on_click(cx.listener(move |app, _, _, cx| app.confirm_campaign_remove(id, false, cx))))
        } else {
            row_bar()
                .child(button(SharedString::from(format!("campaign-edit-{id}")), "Edit…", false).on_click(cx.listener(|app, _, window, cx| app.edit_campaign_form(window, cx))))
                .child(button(SharedString::from(format!("campaign-remove-{id}")), "Remove…", false).on_click(cx.listener(move |app, _, _, cx| app.confirm_campaign_remove(id, true, cx))))
        };
        out.children(detail.settings.iter().map(|(label, value)| row(label, value.clone())))
            .child(actions)
            .child(caption("Occurrences"))
            .children(detail.occurrences.is_empty().then(|| quiet("Nothing handled yet.".into())))
            .children(occurrences)
    }

    fn campaign_remove_button(&self, id: i64, name: &str, cancel: bool, cx: &mut Context<Self>) -> Stateful<Div> {
        let (key, label) = if cancel { ("remove-cancel", "Also cancel them") } else { ("remove-keep", "Keep planned posts") };
        let name = name.to_owned();
        button(SharedString::from(format!("campaign-{key}-{id}")), label, false)
            .on_click(cx.listener(move |app, _, _, cx| app.campaign_remove(id, name.clone(), cancel, cx)))
    }

    fn calendar_filters(&self, cx: &mut Context<Self>) -> Div {
        let p = &self.overview.planner;
        let handles = om::accounts_of(&self.overview.slots);
        let unknown = handles
            .iter()
            .any(|h| platform(self.calendar_accounts(), h) == "Unknown");
        let networks = ["All", "TikTok", "Instagram", "YouTube", "Unknown"]
            .into_iter()
            .filter(|&name| name != "Unknown" || unknown || name == p.network)
            .map(|name| {
                ui::choice(format!("cal-{name}").into(), name, p.network == name, tokens::LILAC)
                    .child(social::logo(name, 16.))
                    .child(name)
                    .on_click(cx.listener(move |app, _, _, cx| {
                        let o = &mut app.overview;
                        o.planner.network = name;
                        o.planner.account = None;
                        o.selected = None;
                        cx.notify()
                    }))
            });
        let mut controls = column().child(row_bar().children(networks).child(
            chip_button("cal-cancelled".into(), "Cancelled".into(), p.cancelled, tokens::PEACH).on_click(cx.listener(
                |app, _, _, cx| {
                    let o = &mut app.overview;
                    o.planner.cancelled = !o.planner.cancelled;
                    o.selected = None;
                    cx.notify()
                },
            )),
        ));
        if (self.settings.prefs.account_filters && handles.len() > 1) || p.account.is_some() {
            let mut handles = handles;
            if let Some(selected) = &p.account {
                if !handles.contains(selected) {
                    handles.push(selected.clone());
                }
            }
            controls = controls.child(
                row_bar().children(
                    handles
                        .into_iter()
                        .filter(|h| {
                            p.network == "All"
                                || platform(self.calendar_accounts(), h) == p.network
                                || p.account.as_ref() == Some(h)
                        })
                        .map(|h| {
                            let on = p.account.as_ref() == Some(&h);
                            chip_button(format!("handle-{h}").into(), h.clone(), on, om::account_hue(&h)).on_click(
                                cx.listener(move |app, _, _, cx| {
                                    app.overview.planner.account = (!on).then(|| h.clone());
                                    app.overview.selected = None;
                                    cx.notify();
                                }),
                            )
                        }),
                ),
            );
        }
        controls
    }

    fn post_tile(&self, s: &OvSlot, zone: &TimeZone, small: bool, cx: &mut Context<Self>) -> Stateful<Div> {
        let (state, icon, hue) = om::state_label(&s.state);
        let name = platform(self.calendar_accounts(), &s.account);
        let time = om::local_hm(s.at, zone);
        let title = om::display_title(s);
        let id = s.id;

        div()
            .id(SharedString::from(format!("calendar-post-{id}")))
            .tab_index(0)
            .aria_label(format!("{time}, {title}, {name}, {}, {state}", s.account))
            .flex()
            .flex_none()
            .min_w_0()
            .gap_2()
            .p_2()
            .rounded(px(12.))
            .border_1()
            .border_color(hex_a(hue, 46))
            .bg(hex_a(hue, 20))
            .cursor_pointer()
            .hover(move |d| d.bg(hex_a(hue, 37)))
            .focus(move |d| d.border_color(rgb(hue)))
            .when(small, |d| d.flex_col())
            .when(!small, |d| d.items_center().flex_wrap())
            .child(
                row_bar()
                    .gap_1()
                    .child(social::logo(name, 16.))
                    .child(div().text_size(px(12.)).font_weight(FontWeight::SEMIBOLD).child(time)),
            )
            .children(
                (!small
                    && self.settings.density(crate::Area::Calendar) != crate::Density::Compact
                    && self.settings.prefs.calendar_previews
                    && s.output_exists)
                    .then(|| {
                        div()
                            .w(px(44.))
                            .h(px(54.))
                            .rounded_md()
                            .overflow_hidden()
                            .child(self.post_picture(s))
                    }),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .justify_center()
                    .min_w_0()
                    .gap_1()
                    .when(!small, |d| d.flex_1().min_w(px(100.)))
                    .child(
                        div()
                            .truncate()
                            .text_size(px(if small { 12. } else { 14. }))
                            .font_weight(FontWeight::MEDIUM)
                            .child(title),
                    )
                    .child(
                        div()
                            .truncate()
                            .text_size(px(11.))
                            .text_color(muted(0.78))
                            .child(s.account.clone()),
                    ),
            )
            .child(
                row_bar()
                    .gap_1()
                    .child(ui::icon(icon, 13., rgb(hue)))
                    .child(div().text_size(px(11.)).text_color(rgb(hue)).child(state)),
            )
            .on_click(cx.listener(move |app, _, _, cx| app.select_slot(id, cx)))
    }

    fn agenda(&self, days: &Days, zone: &TimeZone, timeline: bool, cx: &mut Context<Self>) -> Div {
        let mut list = column();
        let mut last = None;
        for (&date, slots) in days {
            if slots.is_empty() {
                continue;
            }
            if !timeline {
                list = list.child(caption(&date.strftime("%A · %d %B").to_string()));
            }
            for s in slots {
                if timeline {
                    let hour = jiff::Timestamp::from_second(s.at)
                        .unwrap()
                        .to_zoned(zone.clone())
                        .hour();
                    let section = match hour {
                        0..=5 => "Night",
                        6..=11 => "Morning",
                        12..=17 => "Afternoon",
                        _ => "Evening",
                    };
                    if last != Some(section) {
                        list = list.child(
                            row_bar()
                                .py_1()
                                .child(light(tokens::LILAC, 7.))
                                .child(caption(section))
                                .child(div().flex_1().h(px(1.)).bg(hex_a(tokens::LILAC, 44))),
                        );
                        last = Some(section);
                    }
                }
                let tile = self.post_tile(s, zone, false, cx);
                list = list.child(
                    div()
                        .flex()
                        .flex_col()
                        .when(timeline, |d| {
                            d.ml_1().border_l_1().border_color(hex_a(tokens::LILAC, 68)).pl_3()
                        })
                        .child(tile),
                );
            }
        }
        if days.values().all(Vec::is_empty) {
            let p = &self.overview.planner;
            let filtered = p.account.is_some() || p.network != "All";
            list = list.child(
                column()
                    .items_center()
                    .py_4()
                    .child(ui::orbit())
                    .child(
                        div()
                            .text_size(px(17.))
                            .font_weight(FontWeight::MEDIUM)
                            .child(if filtered {
                                "No matching posts"
                            } else {
                                "Nothing scheduled yet"
                            }),
                    )
                    .child(div().text_size(px(13.)).text_color(muted(0.78)).child(if filtered {
                        "Try another platform or account."
                    } else {
                        "Choose an approved video to plan your next upload."
                    })),
            );
        }
        list
    }

    fn week_board(&self, days: &Days, zone: &TimeZone, today: Date, narrow: bool, cx: &mut Context<Self>) -> Div {
        let mut board = div()
            .flex()
            .flex_none()
            .items_start()
            .gap_1()
            .when(narrow, |d| d.flex_col());
        for (&date, slots) in days {
            let current = date == today;
            let (dow, day) = om::day_head(date);
            let head = div()
                .id(SharedString::from(format!("week-{date}")))
                .tab_index(0)
                .aria_label(format!("Open {date}, {} posts", slots.len()))
                .cursor_pointer()
                .flex()
                .items_center()
                .justify_center()
                .gap_1()
                .py_1()
                .rounded_md()
                .hover(|d| d.bg(hex_a(tokens::LILAC, 35)))
                .focus(|d| d.bg(hex_a(tokens::LILAC, 42)))
                .child(div().text_size(px(11.)).text_color(muted(0.85)).child(dow))
                .child(
                    div()
                        .text_size(px(16.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(if current { tokens::PEACH } else { tokens::TEXT }))
                        .child(day),
                )
                .on_click(cx.listener(move |app, _, _, cx| app.focus_date(Some(date), Period::Day, cx)));
            let mut lane = div()
                .flex()
                .min_w_0()
                .gap_1()
                .p_1()
                .rounded(px(13.))
                .border_1()
                .border_color(hex_a(tokens::LILAC, if current { 118 } else { 29 }))
                .bg(hex_a(tokens::LILAC, if current { 23 } else { 8 }))
                .when(narrow, |d| d.w_full().items_start().flex_none())
                .when(!narrow, |d| d.flex_1().flex_col().min_h(px(200.)))
                .child(head);
            let mut cards = column().when(narrow, |d| d.flex_1());
            for s in slots {
                cards = cards.child(self.post_tile(s, zone, !narrow, cx));
            }
            if date >= today {
                cards = cards.child(
                    icon_action(
                        SharedString::from(format!("add-{date}")),
                        "plus",
                        "Add upload for this day",
                    )
                    .w_full()
                    .bg(hex_a(tokens::TEXT, 10))
                    .on_click(cx.listener(move |app, _, _, cx| app.open_upload(date, cx))),
                );
            } else if slots.is_empty() {
                cards = cards.child(caption("—"));
            }
            lane = lane.child(cards);
            board = board.child(lane);
        }
        board
    }

    fn month_grid(&self, days: &Days, today: Date, width: f32, cx: &mut Context<Self>) -> Div {
        let sunday = self.settings.prefs.sunday_first;
        let mut weekdays = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];
        if sunday {
            weekdays.rotate_right(1);
        }
        let mut grid = column().gap_1().child(
            div()
                .flex()
                .gap_1()
                .children(weekdays.map(|name| div().flex_1().text_center().child(caption(name)))),
        );
        let Some(first) = days.keys().next().copied() else {
            return grid;
        };
        let mut start = planner::week_start(first, sunday);
        let pad = px(if width < 540. { 4. } else { 8. });
        for _ in 0..6 {
            let mut line = div().flex().flex_none().gap_1();
            for date in om::week_days(start) {
                let Some(slots) = days.get(&date) else {
                    // Same box as a day, or this week's columns drift.
                    line = line.child(div().flex_1().min_w_0().p(pad).border_1());
                    continue;
                };
                let current = today == date;
                let mut cell = div()
                    .id(SharedString::from(format!("month-{date}")))
                    .tab_index(0)
                    .aria_label(format!("Open {date}, {} posts", slots.len()))
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .gap_1()
                    .p(pad)
                    .rounded(px(11.))
                    .border_1()
                    .border_color(hex_a(tokens::LILAC, if current { 180 } else { 32 }))
                    .bg(hex_a(
                        tokens::LILAC,
                        if current {
                            40
                        } else if slots.is_empty() {
                            6
                        } else {
                            20
                        },
                    ))
                    .h(px(if width < 600. { 56. } else { 80. }))
                    .cursor_pointer()
                    .overflow_hidden()
                    .hover(|d| d.bg(hex_a(tokens::LILAC, 56)))
                    .focus(|d| d.border_color(rgb(tokens::ACCENT)))
                    .on_click(cx.listener(move |app, _, _, cx| app.focus_date(Some(date), Period::Day, cx)))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .text_size(px(13.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(if current { tokens::PEACH } else { tokens::TEXT }))
                            .child(date.day().to_string())
                            .children((!slots.is_empty()).then(|| {
                                div()
                                    .text_size(px(11.))
                                    .text_color(rgb(tokens::SKY_BLUE))
                                    .child(slots.len().to_string())
                            })),
                    );
                if let Some(first) = slots.first() {
                    if width >= 600. {
                        cell = cell.child(div().truncate().text_size(px(11.)).child(om::display_title(first)));
                    }
                    cell = cell.child(
                        div()
                            .flex()
                            .gap_1()
                            .children(slots.iter().take(4).map(|s| light(om::state_label(&s.state).2, 5.))),
                    );
                }
                line = line.child(cell);
            }
            grid = grid.child(line);
            start = Period::Week.shift(start, 1);
            if start.month() != first.month() {
                break;
            }
        }
        grid
    }
}
