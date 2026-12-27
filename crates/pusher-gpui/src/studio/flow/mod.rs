//! A project-first desk. The timeline reports jobs, never inferred completion.
use super::*;
use gpui::{ObjectFit, svg};

fn eyebrow(label: impl Into<SharedString>, hue: u32) -> Div {
    div().text_size(px(11.)).text_color(rgb(hue)).font_weight(FontWeight::SEMIBOLD).child(label.into())
}

fn heading(label: impl Into<SharedString>) -> Div {
    div().min_w_0().text_size(px(17.)).font_weight(FontWeight::SEMIBOLD).child(label.into())
}

fn signal(hue: u32, width: f32) -> gpui::Svg {
    svg()
        .path("studio/signal.svg")
        .absolute()
        .right(px(-8.))
        .top(px(-5.))
        .w(px(width))
        .h(px(width * 0.375))
        .text_color(rgb(hue))
}

fn action(id: impl Into<SharedString>, label: &str, active: bool) -> Stateful<Div> {
    div()
        .id(id.into())
        .tab_index(0)
        .aria_label(label.to_owned())
        .aria_selected(active)
        .flex_none()
        .flex()
        .items_center()
        .gap_2()
        .px_2()
        .py_2()
        .cursor_pointer()
        .border_b_2()
        .border_color(hex_a(tokens::ACCENT, if active { 255 } else { 0 }))
        .text_size(px(13.))
        .font_weight(FontWeight::MEDIUM)
        .text_color(if active { rgb(tokens::TEXT).into() } else { muted(0.68) })
        .hover(|d| d.text_color(rgb(tokens::ACCENT)))
        .focus(|d| d.border_color(rgb(tokens::LILAC)))
        .child(label.to_owned())
}

fn meter(at: usize, hue: u32) -> Div {
    div().flex().w_full().gap_1().children(STAGES.iter().enumerate().map(|(i, _)| {
        div()
            .flex_1()
            .h(px(3.))
            .rounded_full()
            .bg(if i <= at { hex_a(hue, 0xe0) } else { hex_a(tokens::TEXT, 0x19) })
    }))
}

impl PusherApp {
    fn flow_to(&mut self, tab: Tab, queue: Queue, cx: &mut Context<Self>) {
        self.studio.tab = tab;
        self.studio.queue = queue;
        self.studio.form_open = false;
        if tab == Tab::Templates {
            self.studio.selected = None;
            self.studio_make_thumbs(cx);
        }
        if tab == Tab::Media {
            self.refresh_media(cx);
        }
        cx.notify();
    }

    fn flow_new(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.studio.tab = Tab::Templates;
        self.studio.form_open = true;
        window.focus(&self.studio.name_focus, cx);
        self.refresh_media(cx);
        cx.notify();
    }

    pub(crate) fn studio_view(&self, frame: &Frame, narrow: bool, cx: &mut Context<Self>) -> AnyElement {
        let s = &self.studio;
        let tabs = [(Tab::Board, "Overview"), (Tab::Templates, "Templates"), (Tab::Variants, "Variants"), (Tab::Media, "Media")];
        let header = div()
            .flex()
            .flex_none()
            .items_center()
            .flex_wrap()
            .gap_2()
            .child(ui::icon("flow", 23., rgb(tokens::ACCENT)))
            .child(div().text_size(px(23.)).font_weight(FontWeight::SEMIBOLD).child("Flow"))
            .child(div().flex_1())
            .child(crate::decisions::icon_action("desk-refresh", "refresh-cw", "Refresh Flow").on_click(cx.listener(|app, _, _, cx| {
                app.studio_reload(cx);
                app.refresh_media(cx);
            })))
            .children((!s.form_open).then(|| {
                button("desk-create", "New template", true)
                    .child(ui::icon("plus", 16., rgb(tokens::BG)))
                    .on_click(cx.listener(|app, _, window, cx| app.flow_new(window, cx)))
            }));
        let nav = div()
            .flex()
            .flex_none()
            .items_center()
            .flex_wrap()
            .gap(px(if narrow { 2. } else { 14. }))
            .border_b_1()
            .border_color(hex_a(tokens::TEXT, 0x1d))
            .children(tabs.map(|(tab, label)| {
                action(format!("desk-{label}"), label, s.tab == tab)
                    .on_click(cx.listener(move |app, _, _, cx| app.flow_to(tab, Queue::All, cx)))
            }));
        let body = self.studio_gate(cx).unwrap_or_else(|| match s.tab {
            Tab::Board => self.flow_overview(frame, narrow, cx),
            Tab::Templates if s.form_open => self.studio_form(cx).flex_1().into_any_element(),
            Tab::Templates if s.selected.is_some_and(|id| s.templates.iter().any(|t| t.id == id)) => {
                self.studio_detail(cx).flex_1().into_any_element()
            }
            Tab::Templates => self.flow_templates(cx),
            Tab::Variants => self.flow_review(cx),
            Tab::Media => self.flow_media(cx),
        });
        div()
            .id("flow-page")
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .p(px(if narrow { 10. } else { self.settings.density(crate::Area::Flow).pick(12.,22.,28.) }))
            .gap(px(self.settings.density(crate::Area::Flow).pick(8.,13.,18.)))
            .child(header)
            .child(nav)
            .children(s.message.clone().map(|(t, m)| note(t, &m)))
            .child(body)
            .into_any_element()
    }

    fn flow_overview(&self, frame: &Frame, narrow: bool, cx: &mut Context<Self>) -> AnyElement {
        let s = &self.studio;
        let active: usize = s.board.iter().map(|role| role.active.len()).sum();
        let review = Queue::Review.count(&s.variants);
        let approved = Queue::Approved.count(&s.variants);
        let (headline, next, tab, queue) = if review > 0 {
            ("Review your drafts", "Open review", Tab::Variants, Queue::Review)
        } else if approved > 0 {
            ("Plan a release", "Schedule approved work", Tab::Variants, Queue::Approved)
        } else if s.templates.is_empty() {
            ("Start your first cut", "Create a template", Tab::Templates, Queue::All)
        } else {
            ("Make a new version", "Choose a template", Tab::Templates, Queue::All)
        };
        let first = s.templates.is_empty() && tab == Tab::Templates;
        let hero = div()
            .relative()
            .flex_none()
            .overflow_hidden()
            .rounded(px(20.))
            .border_1()
            .border_color(hex_a(tokens::ACCENT, 0x45))
            .bg(ui::wash(0x39192e, 0x191122))
            .child(signal(0xff92b9, if narrow { 350. } else { 535. }).opacity(if narrow { 0.20 } else { 0.74 }))
            .child(
                div()
                    .relative()
                    .flex()
                    .flex_col()
                    .items_start()
                    .gap_3()
                    .p(px(self.settings.density(crate::Area::Flow).pick(12.,20.,28.)))
                    .child(eyebrow("NEXT STEP", 0xff9fc4))
                    .child(
                        div()
                            .text_size(px(if narrow { 23. } else { 29. }))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(headline),
                    )
                    .child(
                        button("flow-next", next, false)
                            .child(ui::icon("arrow-up-right", 15., rgb(tokens::ACCENT)))
                            .on_click(cx.listener(move |app, _, window, cx| {
                                if first {
                                    app.flow_new(window, cx);
                                } else {
                                    app.flow_to(tab, queue, cx);
                                }
                            })),
                    ),
            );
        let lanes = [
            ("Templates", s.templates.len(), "layout-template", tokens::PEACH, Queue::All),
            ("To review", review, "pen-line", tokens::LILAC, Queue::Review),
            ("Approved", approved, "circle-check", tokens::MINT, Queue::Approved),
            ("Releases", Queue::Release.count(&s.variants), "calendar", tokens::SKY_BLUE, Queue::Release),
        ];
        let pipeline =
            div()
                .flex()
                .flex_none()
                .flex_wrap()
                .gap_2()
                .children(lanes.into_iter().enumerate().map(|(i, (name, n, icon, hue, q))| {
                    let dest = if q == Queue::All { Tab::Templates } else { Tab::Variants };
                    let card = div()
                        .id(("flow-lane", i))
                        .tab_index(0)
                        .aria_label(name)
                        .cursor_pointer()
                        .flex()
                        .flex_col()
                        .flex_grow(1.)
                        .w(px(if narrow { 124. } else { 145. }))
                        .min_w_0()
                        .gap_2()
                        .p_3()
                        .rounded(px(15.))
                        .border_1()
                        .border_color(hex_a(hue, 0x36))
                        .bg(hex_a(hue, 0x0e))
                        .hover(move |d| d.bg(hex_a(hue, 0x1c)).border_color(hex_a(hue, 0x89)))
                        .child(div().flex().items_center().gap_2().child(ui::icon(icon, 17., rgb(hue))).child(eyebrow(name, hue)))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .child(div().text_size(px(25.)).child(n.to_string()))
                                .child(ui::icon("arrow-up-right", 15., muted(0.5))),
                        )
                        .on_click(cx.listener(move |app, _, _, cx| app.flow_to(dest, q, cx)));
                    crate::reveal(card, frame.t(i))
                }));
        let mut jobs: Vec<_> = s
            .board
            .iter()
            .flat_map(|role| {
                role.active
                    .iter()
                    .map(move |j| (true, &role.role, j))
                    .chain(role.recent.iter().map(move |j| (false, &role.role, j)))
            })
            .collect();
        jobs.sort_by_key(|(live, _, j)| std::cmp::Reverse((*live, j.updated_at, j.id)));
        let now = now_secs();
        let stream = div()
            .flex()
            .flex_col()
            .min_w_0()
            .gap_2()
            .when(!narrow, |d| d.flex_1())
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .pb_2()
                    .child(heading("Activity"))
                    .child(ui::pulse_dot(tokens::MINT, 7., active > 0))
                    .child(eyebrow(format!("{active} active"), tokens::MINT)),
            )
            .children(jobs.is_empty().then(|| {
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .p_3()
                    .rounded(px(14.))
                    .bg(hex_a(tokens::TEXT, 0x07))
                    .child(ui::icon("activity", 24., rgb(tokens::LILAC)))
                    .child(div().text_size(px(13.)).child("No tasks yet"))
                    .child(div().text_size(px(12.)).text_color(muted(0.65)).child("Analysis and generation will appear here."))
            }))
            .children(jobs.into_iter().map(|(live, role, j)| {
                let (icon, hue) = if live {
                    ("clock", tokens::PEACH)
                } else if j.state == "done" {
                    ("circle-check", tokens::MINT)
                } else {
                    ("circle-x", tokens::ACCENT_STRONG)
                };
                div()
                    .flex()
                    .items_start()
                    .gap_3()
                    .py_2()
                    .border_b_1()
                    .border_color(hex_a(tokens::TEXT, 0x14))
                    .child(ui::icon(icon, 16., rgb(hue)))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .gap_1()
                            .child(div().text_size(px(13.)).child(j.label.clone()))
                            .child(div().text_size(px(11.)).text_color(muted(0.64)).child(format!(
                                "{} · {} / {} · {}",
                                role_label(role),
                                j.provider,
                                j.model,
                                j.state
                            )))
                            .children(j.error.as_ref().map(|e| note(Tone::Bad, e))),
                    )
                    .child(div().text_size(px(11.)).text_color(muted(0.65)).child(if live {
                        format!("{} elapsed", ago(now, j.created_at))
                    } else {
                        format!("{} ago", ago(now, j.updated_at))
                    }))
            }));
        let team =
            div()
                .flex()
                .flex_col()
                .gap_3()
                .p_4()
                .rounded(px(16.))
                .bg(hex_a(tokens::TEXT, 0x08))
                .when(!narrow, |d| d.w(px(self.settings.density(crate::Area::Flow).pick(202.,245.,290.))).flex_none())
                .child(
                    div().flex().items_center().justify_between().child(heading("Roles")).child(
                        crate::decisions::icon_action("flow-models", "settings", "Configure models")
                            .on_click(cx.listener(|app, _, _, cx| app.go(Page::Models, cx))),
                    ),
                )
                .children(s.board.iter().map(|c| {
                    let assigned = s.assignments.iter().find(|a| a.role == c.role);
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(ui::pulse_dot(if c.active.is_empty() { tokens::LABEL } else { tokens::MINT }, 7., !c.active.is_empty()))
                        .child(
                            div()
                                .min_w_0()
                                .flex_1()
                                .flex()
                                .flex_col()
                                .gap_1()
                                .child(div().text_size(px(13.)).child(role_label(&c.role)))
                                .child(div().truncate().text_size(px(11.5)).text_color(muted(0.64)).child(
                                    assigned.map(|a| format!("{} · {}", a.provider, a.model)).unwrap_or_else(|| "Unassigned".to_owned()),
                                )),
                        )
                }));
        div()
            .id("flow-overview")
            .flex()
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .flex_col()
            .gap_4()
            .children(self.attention_card())
            .child(hero)
            .child(pipeline)
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_start()
                    .gap_5()
                    .when(narrow, |d| d.flex_col().items_stretch())
                    .child(stream)
                    .child(team),
            )
            .into_any_element()
    }

    fn attention_card(&self) -> Option<Div> {
        let a = &self.studio.attention;
        if a.hidden() {
            return None;
        }
        Some(
            div()
                .flex()
                .flex_col()
                .flex_none()
                .gap_2()
                .p_3()
                .rounded(px(14.))
                .border_1()
                .border_color(hex_a(tokens::PEACH, 0x60))
                .bg(hex_a(tokens::PEACH, 0x12))
                .child(heading("Needs attention"))
                .children(a.items.iter().map(|item| {
                    let (icon, hue) = if item.high { ("circle-x", tokens::ACCENT_STRONG) } else { ("triangle-alert", tokens::PEACH) };
                    div()
                        .flex()
                        .items_start()
                        .gap_2()
                        .child(ui::icon(icon, 15., rgb(hue)))
                        .child(div().flex_1().min_w_0().text_size(px(12.5)).child(item.text.clone()))
                }))
                .children(a.error.as_ref().map(|e| note(Tone::Bad, e))),
        )
    }

    fn flow_templates(&self, cx: &mut Context<Self>) -> AnyElement {
        let s = &self.studio;
        let library: std::collections::HashSet<_> = self.media.entries().iter().map(|p| p.as_path()).collect();
        let tiles = s.templates.iter().enumerate().map(|(i, t)| {
            let id = t.id;
            let (status, tone) = template_chip(&t.status);
            let hue = [tokens::ACCENT, tokens::LILAC, tokens::SKY_BLUE, tokens::PEACH][i % 4];
            let progress = stage(t, &s.variants);
            let variants = s.variants.iter().filter(|v| v.template_id == id && v.status != "discarded").count();
            let photo = t
                .media
                .iter()
                .map(std::path::Path::new)
                .find(|p| library.contains(*p) && matches!(s.thumbs.get(*p), Some(previews::Thumb::Ready(_))));
            div()
                .id(SharedString::from(format!("project-{id}")))
                .tab_index(0)
                .aria_label(t.name.clone())
                .flex()
                .flex_col()
                .gap_3()
                .p_3()
                .w(px(self.settings.density(crate::Area::Flow).pick(196.,248.,318.)))
                .min_w_0()
                .flex_grow(1.)
                .max_w(px(370.))
                .rounded(px(18.))
                .cursor_pointer()
                .border_1()
                .border_color(hex_a(hue, 0x38))
                .bg(hex_a(hue, 0x09))
                .hover(move |d| d.bg(hex_a(hue, 0x16)).border_color(hex_a(hue, 0xb0)))
                .child(
                    div()
                        .relative()
                        .h(px(self.settings.density(crate::Area::Flow).pick(72.,106.,154.)))
                        .w_full()
                        .rounded(px(12.))
                        .overflow_hidden()
                        .bg(hex_a(hue, 0x18))
                        .children(photo.map(|p| self.media_picture(p, ObjectFit::Cover, false)))
                        .children(photo.is_none().then(|| signal(hue, 305.).opacity(0.73)))
                        .child(div().absolute().top_2().left_2().rounded_full().bg(rgb(0x140f16)).child(pill(status, tone))),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(div().flex_1().truncate().font_weight(FontWeight::SEMIBOLD).text_size(px(16.)).child(t.name.clone()))
                        .child(ui::icon("arrow-up-right", 16., rgb(hue))),
                )
                .child(
                    div()
                        .text_size(px(12.))
                        .text_color(muted(0.7))
                        .child(format!("{} references · {variants} variants", t.media.len())),
                )
                .child(meter(progress, hue))
                .child(eyebrow(STAGES[progress], hue))
                .on_click(cx.listener(move |app, _, _, cx| {
                    app.studio.selected = Some(id);
                    cx.notify();
                }))
        });
        div()
            .id("flow-projects")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .children(s.templates.is_empty().then(|| {
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap_3()
                    .py_6()
                    .child(ui::empty_state(
                        "layout-template",
                        "Your first template",
                        "Collect references and describe the style you want to reuse.",
                    ))
                    .child(
                        button("project-start", "Create template", true).on_click(cx.listener(|app, _, window, cx| app.flow_new(window, cx))),
                    )
            }))
            .child(div().flex().flex_wrap().gap_3().children(tiles))
            .into_any_element()
    }

    pub(super) fn studio_strip(&self, t: &TemplateView) -> Div {
        let at = stage(t, &self.studio.variants);
        div()
            .flex()
            .flex_col()
            .gap_2()
            .py_2()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(eyebrow(format!("{} / 05", at + 1), tokens::LILAC))
                    .child(eyebrow(STAGES[at], tokens::MINT)),
            )
            .child(meter(at, tokens::MINT))
    }

    fn flow_media(&self, cx: &mut Context<Self>) -> AnyElement {
        let filters = [(None, "All"), (Some("video"), "Video"), (Some("image"), "Images"), (Some("music"), "Audio")];
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .gap_3()
            .child(
                div()
                    .flex()
                    .items_center()
                    .flex_wrap()
                    .gap_2()
                    .children(filters.map(|(kind, label)| {
                        action(format!("asset-{label}"), label, self.studio.asset_kind == kind).on_click(cx.listener(move |app, _, _, cx| {
                            app.studio.asset_kind = kind;
                            app.studio.media_selected = None;
                            app.studio.media_shown = previews::MEDIA_PAGE;
                            cx.notify();
                        }))
                    }))
                    .child(div().flex_1())
                    .child(
                        button("flow-sound", "Create sound", false)
                            .child(ui::icon("music", 16., rgb(tokens::MINT)))
                            .on_click(cx.listener(|app, _, window, cx| app.open_sound_designer(window, cx))),
                    ),
            )
            .child(self.studio_media(cx))
            .into_any_element()
    }

    fn flow_review(&self, cx: &mut Context<Self>) -> AnyElement {
        let s = &self.studio;
        let filters = [
            (Queue::All, "All"),
            (Queue::Review, "To review"),
            (Queue::Approved, "Approved"),
            (Queue::Release, "Releases"),
            (Queue::Discarded, "Discarded"),
        ];
        let rows = s.variants.iter().filter(|v| s.queue.accepts(v));
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .gap_3()
            .child(div().flex().flex_wrap().gap_2().children(filters.map(|(q, label)| {
                let text = format!("{label}  {}", q.count(&s.variants));
                action(format!("queue-{label}"), &text, s.queue == q).on_click(cx.listener(move |app, _, _, cx| {
                    app.studio.queue = q;
                    cx.notify();
                }))
            })))
            .child(
                div()
                    .id("flow-review")
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .gap_3()
                    .children((s.queue.count(&s.variants) == 0).then(|| {
                        div()
                            .flex()
                            .flex_col()
                            .items_center()
                            .gap_2()
                            .py_6()
                            .child(ui::empty_state("inbox", "Nothing in this queue", "Switch filters or generate variants from a template."))
                            .child(button("review-projects", "View templates", false).on_click(cx.listener(|app, _, _, cx| {
                                app.flow_to(Tab::Templates, Queue::All, cx);
                            })))
                    }))
                    .children(rows.map(|v| self.studio_variant_card(v, cx))),
            )
            .into_any_element()
    }

    pub(super) fn studio_variant_card(&self, v: &VariantView, cx: &mut Context<Self>) -> Div {
        let id = v.id;
        let (phase, hue) = variant_phase(v);
        let project = self.studio.templates.iter().find(|t| t.id == v.template_id);
        let set = |label: &'static str, status: &'static str, primary: bool, cx: &mut Context<Self>| {
            button(SharedString::from(format!("review-{status}-{id}")), label, primary).on_click(cx.listener(move |app, _, _, cx| {
                app.studio_command("variant.set_status", json!({"id":id,"status":status}), "Update", None, cx);
            }))
        };
        div()
            .flex()
            .flex_none()
            .flex_col()
            .gap(px(self.settings.density(crate::Area::Flow).gap()))
            .p(px(self.settings.density(crate::Area::Flow).pick(10.,16.,22.)))
            .rounded(px(17.))
            .border_1()
            .border_color(hex_a(hue, 0x34))
            .bg(ui::wash(0x211923, 0x110f15))
            .child(div().flex().flex_wrap().items_center().gap_2().child(pill(phase, hue)).children(
                project.map(|t| div().flex_1().min_w_0().truncate().text_size(px(12.)).text_color(muted(0.65)).child(t.name.clone())),
            ))
            .child(heading(v.title.clone()))
            .children((!v.hook.is_empty()).then(|| {
                div()
                    .border_l_2()
                    .border_color(rgb(hue))
                    .pl_3()
                    .text_size(px(15.))
                    .text_color(rgb(0xffdced))
                    .child(v.hook.clone())
            }))
            .children(v.beats.iter().enumerate().map(|(i, beat)| {
                div()
                    .flex()
                    .items_start()
                    .gap_3()
                    .child(eyebrow(format!("{:02}", i + 1), hue))
                    .child(div().flex_1().text_size(px(13.)).text_color(muted(0.82)).child(beat.clone()))
            }))
            .children((!v.caption.is_empty()).then(|| section("Caption", v.caption.clone())))
            .children((!v.media.is_empty()).then(|| {
                div()
                    .flex()
                    .flex_wrap()
                    .gap_1()
                    .children(v.media.iter().map(|path| pill(base_name(path), tokens::SKY_BLUE)))
            }))
            .children((!v.audio.is_empty()).then(|| {
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(ui::icon("music", 15., rgb(tokens::MINT)))
                    .child(div().flex_1().text_size(px(12.)).child(v.audio.clone()))
            }))
            .children((!Queue::Release.accepts(v)).then(|| {
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .children((v.status != "approved").then(|| set("Approve", "approved", true, cx)))
                    .children((v.status != "discarded").then(|| set("Discard", "discarded", false, cx)))
            }))
            .child(crate::metrics::numbers(&v.metrics))
            .children(self.variant_publishing(v, cx))
    }
}
