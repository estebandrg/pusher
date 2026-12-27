//! Flow: templates that walk from a brief to a release, and one queue for review.
//! Progress comes from the daemon's jobs and statuses, never inferred.
use super::*;
use gpui::{ObjectFit, svg};

fn eyebrow(label: impl Into<SharedString>, hue: u32) -> Div {
    div().text_size(px(11.)).text_color(rgb(hue)).font_weight(FontWeight::SEMIBOLD).child(label.into())
}

fn heading(label: impl Into<SharedString>) -> Div {
    div().min_w_0().text_size(px(17.)).font_weight(FontWeight::SEMIBOLD).child(label.into())
}

fn hint(text: impl Into<SharedString>) -> Div {
    div().text_size(px(12.5)).text_color(muted(0.7)).child(text.into())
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

/// A card that holds one thing to do.
fn card() -> Div {
    div().flex().flex_none().flex_col().gap_3().p_4().rounded(px(16.)).bg(ui::wash(0x261b28, 0x17131d))
}

impl PusherApp {
    fn flow_to(&mut self, tab: Tab, queue: Queue, cx: &mut Context<Self>) {
        self.studio.tab = tab;
        self.studio.queue = queue;
        self.studio.form_open = false;
        self.studio.selected = None;
        self.studio_make_thumbs(cx);
        cx.notify();
    }

    fn flow_new(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.studio.tab = Tab::Templates;
        self.studio.form_open = true;
        window.focus(&self.studio.name_focus, cx);
        self.refresh_media(cx);
        cx.notify();
    }

    fn flow_open(&mut self, id: i64, step: Option<usize>, cx: &mut Context<Self>) {
        self.studio.tab = Tab::Templates;
        self.studio.form_open = false;
        self.studio.selected = Some(id);
        self.studio.step = step;
        self.studio.script_open = None;
        self.studio_make_thumbs(cx);
        cx.notify();
    }

    pub(crate) fn studio_view(&self, _frame: &Frame, narrow: bool, cx: &mut Context<Self>) -> AnyElement {
        let s = &self.studio;
        let review = Queue::Review.count(&s.variants);
        let waiting = if review > 0 { format!("To review  {review}") } else { "To review".to_owned() };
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
            .gap(px(if narrow { 4. } else { 14. }))
            .border_b_1()
            .border_color(hex_a(tokens::TEXT, 0x1d))
            .child(action("desk-templates", "Templates", s.tab == Tab::Templates)
                .on_click(cx.listener(|app, _, _, cx| app.flow_to(Tab::Templates, Queue::All, cx))))
            .child(action("desk-review", &waiting, s.tab == Tab::Variants).on_click(cx.listener(|app, _, _, cx| {
                let queue = if Queue::Review.count(&app.studio.variants) > 0 { Queue::Review } else { Queue::All };
                app.flow_to(Tab::Variants, queue, cx);
            })));
        let body = self.studio_gate(cx).unwrap_or_else(|| match s.tab {
            Tab::Variants => self.flow_review(cx),
            Tab::Templates if s.form_open => self.studio_form(cx).flex_1().into_any_element(),
            Tab::Templates => match s.selected.and_then(|id| s.templates.iter().find(|t| t.id == id)) {
                Some(t) => self.flow_template(t, narrow, cx),
                None => self.flow_templates(narrow, cx),
            },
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

    /// The first ready picture among `paths`, or the given fallback art.
    fn flow_cover(&self, paths: &[String], hue: u32, width: f32, height: f32) -> Div {
        let entries = self.media.entries();
        let found = paths.iter().map(std::path::Path::new).find_map(|p| {
            entries.iter().find(|e| e.as_path() == p && matches!(crate::drawer::kind_of(e).0, "video" | "image"))
        });
        div()
            .relative()
            .flex_none()
            .w(px(width))
            .h(px(height))
            .rounded(px(11.))
            .overflow_hidden()
            .bg(hex_a(hue, 0x18))
            .children(found.map(|p| self.media_picture(p, ObjectFit::Cover, false)))
            .children(found.is_none().then(|| signal(hue, width * 2.2).opacity(0.7)))
    }

    fn flow_templates(&self, narrow: bool, cx: &mut Context<Self>) -> AnyElement {
        let s = &self.studio;
        let now = now_secs();
        let rows = s.templates.iter().map(|t| {
            let id = t.id;
            let (step, next) = next_step(t, &s.variants);
            let hue = if t.status == "failed" { tokens::ACCENT_STRONG } else { [tokens::PEACH, tokens::SKY_BLUE, tokens::LILAC, tokens::MINT][step] };
            let drafts = s.variants.iter().filter(|v| v.template_id == id && v.status != "discarded").count();
            let meta = format!("{} reference{}, {drafts} draft{}", t.media.len(), if t.media.len() == 1 { "" } else { "s" }, if drafts == 1 { "" } else { "s" });
            div()
                .id(SharedString::from(format!("project-{id}")))
                .tab_index(0)
                .aria_label(format!("{}: {next}", t.name))
                .flex()
                .flex_none()
                .items_center()
                .gap_3()
                .p_3()
                .rounded(px(16.))
                .cursor_pointer()
                .border_1()
                .border_color(hex_a(hue, 0x30))
                .bg(hex_a(hue, 0x09))
                .hover(move |d| d.bg(hex_a(hue, 0x17)).border_color(hex_a(hue, 0xa0)))
                .focus(|d| d.border_color(rgb(tokens::TEXT)))
                .child(self.flow_cover(&t.media, hue, if narrow { 54. } else { 84. }, if narrow { 70. } else { 84. }))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_w_0()
                        .gap_1()
                        .child(div().truncate().font_weight(FontWeight::SEMIBOLD).text_size(px(15.)).child(t.name.clone()))
                        .child(hint(meta))
                        .child(eyebrow(next, hue))
                        .child(div().flex().gap_1().w_full().max_w(px(220.)).children((0..STEPS.len()).map(|i| {
                            div().flex_1().h(px(3.)).rounded_full().bg(if i <= step { hex_a(hue, 0xe0) } else { hex_a(tokens::TEXT, 0x19) })
                        }))),
                )
                .child(ui::icon("chevron-right", 18., rgb(hue)))
                .on_click(cx.listener(move |app, _, _, cx| app.flow_open(id, None, cx)))
        });
        // What the daemon is doing now, then what recently failed or finished.
        let mut jobs: Vec<_> = s
            .board
            .iter()
            // Chat runs have their own page; this one lists work on templates.
            .filter(|role| matches!(role.role.as_str(), "template_analyst" | "variant_writer"))
            .flat_map(|role| role.active.iter().map(move |j| (true, &role.role, j)).chain(role.recent.iter().map(move |j| (false, &role.role, j))))
            .collect();
        jobs.sort_by_key(|(live, _, j)| std::cmp::Reverse((*live, j.updated_at, j.id)));
        let activity = (!jobs.is_empty()).then(|| {
            div().flex().flex_none().flex_col().gap_1().pt_2()
                .child(heading("Activity"))
                .children(jobs.into_iter().take(6).map(|(live, role, j)| {
                    let (icon, hue) = if live {
                        ("clock", tokens::PEACH)
                    } else if j.state == "done" {
                        ("circle-check", tokens::MINT)
                    } else {
                        ("circle-x", tokens::ACCENT_STRONG)
                    };
                    let when = if live { format!("running {}", ago(now, j.created_at)) } else { format!("{} ago", ago(now, j.updated_at)) };
                    div().flex().items_start().gap_3().py_2().border_b_1().border_color(hex_a(tokens::TEXT, 0x12))
                        .child(ui::icon(icon, 15., rgb(hue)))
                        .child(div().flex().flex_col().flex_1().min_w_0().gap_1()
                            .child(div().text_size(px(13.)).child(j.label.clone()))
                            .child(div().text_size(px(11.)).text_color(muted(0.6)).child(format!("{}, {when}", role_label(role))))
                            .children(j.error.as_ref().map(|e| note(Tone::Bad, e))))
                }))
        });
        let empty = s.templates.is_empty().then(|| {
            card()
                .child(heading("Turn one idea into many videos"))
                .child(hint("A template keeps a style so you can produce new versions of it."))
                .children([
                    "Describe the style and pick reference files.",
                    "Let the analyst read your brief.",
                    "Approve the drafts you like.",
                    "Schedule the approved ones.",
                ].iter().zip(STEPS).map(|(what, step)| {
                    div().flex().gap_3()
                        .child(div().w(px(70.)).flex_none().text_size(px(12.5)).font_weight(FontWeight::SEMIBOLD).text_color(rgb(tokens::ACCENT)).child(step))
                        .child(div().flex_1().min_w_0().text_size(px(12.5)).child(*what))
                }))
                .child(div().flex().child(button("project-start", "Create your first template", true)
                    .on_click(cx.listener(|app, _, window, cx| app.flow_new(window, cx)))))
        });
        div()
            .id("flow-projects")
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .gap_2()
            .children(empty)
            .children(rows)
            .children(activity)
            .into_any_element()
    }

    /// Why an AI step is blocked, with the way to fix it.
    fn flow_blocked(&self, why: &'static str, cx: &mut Context<Self>) -> Div {
        div().flex().flex_wrap().items_center().gap_2()
            .child(hint(why))
            .children(why.contains("Models").then(|| button("flow-fix-models", "Open Models", false)
                .on_click(cx.listener(|app, _, _, cx| app.go(Page::Models, cx)))))
    }

    fn flow_template(&self, t: &TemplateView, narrow: bool, cx: &mut Context<Self>) -> AnyElement {
        let s = &self.studio;
        let (current, next) = next_step(t, &s.variants);
        let step = s.step.unwrap_or(current).min(STEPS.len() - 1);
        let stepper = div().flex().flex_none().gap_1().children(STEPS.iter().enumerate().map(|(i, name)| {
            let on = i == step;
            let hue = if i < current { tokens::MINT } else if i == current { tokens::ACCENT } else { tokens::LABEL };
            div()
                .id(("flow-step", i))
                .tab_index(0)
                .aria_label(*name)
                .aria_selected(on)
                .cursor_pointer()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .gap_1()
                .px_1()
                .py_2()
                .rounded(px(9.))
                .when(on, |d| d.bg(hex_a(hue, 0x18)))
                .hover(move |d| d.bg(hex_a(hue, 0x22)))
                .focus(|d| d.bg(hex_a(tokens::LILAC, 0x30)))
                .child(div().h(px(3.)).rounded_full().bg(if i <= current { rgb(hue) } else { hex_a(tokens::TEXT, 0x19) }))
                .child(div().flex().items_center().gap_1()
                    .children((i < current && !narrow).then(|| ui::icon("check", 12., rgb(tokens::MINT))))
                    .child(div().truncate().text_size(px(if narrow { 11.5 } else { 13. }))
                        .text_color(if on { rgb(tokens::TEXT).into() } else { muted(0.65) })
                        .child(*name)))
                .on_click(cx.listener(move |app, _, _, cx| {
                    app.studio.step = Some(i);
                    cx.notify();
                }))
        }));
        let content = match step {
            0 => self.flow_brief(t, cx),
            1 => self.flow_analysis(t, cx),
            2 => self.flow_drafts(t, cx),
            _ => self.flow_releases(t, cx),
        };
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .gap_3()
            .child(div().flex().flex_none().items_center().gap_2()
                .child(crate::decisions::icon_action("tpl-gallery", "chevron-left", "Back to templates")
                    .on_click(cx.listener(|app, _, _, cx| { app.studio.selected = None; cx.notify(); })))
                .child(div().flex().flex_col().flex_1().min_w_0()
                    .child(div().truncate().text_size(px(19.)).font_weight(FontWeight::SEMIBOLD).child(t.name.clone()))
                    .child(div().truncate().text_size(px(12.)).text_color(muted(0.65)).child(format!("Next: {next}")))))
            .child(stepper)
            .child(div().id(("flow-step-body", step)).flex().flex_col().flex_1().min_h_0().overflow_y_scroll().gap_3().child(content))
            .into_any_element()
    }

    /// The Analyse button, shared by the brief and the analysis steps.
    fn flow_analyse(&self, t: &TemplateView, cx: &mut Context<Self>) -> Div {
        let s = &self.studio;
        let id = t.id;
        let why = analyse_blocker(self.daemon_online, s.assigned("template_analyst"), &t.status);
        let label = if t.status == "failed" { "Try again" } else if t.analysis.is_some() { "Analyse again" } else { "Analyse the brief" };
        div().flex().flex_col().gap_2()
            .child(div().flex().child(button("tpl-analyse", label, t.analysis.is_none())
                .opacity(if why.is_some() { 0.5 } else { 1.0 })
                .on_click(cx.listener(move |app, _: &ClickEvent, _, cx| {
                    let status = app.studio.templates.iter().find(|t| t.id == id).map_or("", |t| t.status.as_str());
                    if analyse_blocker(app.daemon_online, app.studio.assigned("template_analyst"), status).is_none() {
                        app.studio.step = Some(1);
                        app.studio_command("template.analyze", json!({ "id": id }), "Analysis", None, cx);
                    }
                }))))
            .children(why.map(|w| self.flow_blocked(w, cx)))
    }

    fn flow_brief(&self, t: &TemplateView, cx: &mut Context<Self>) -> Div {
        let notes = if t.notes.trim().is_empty() { "No notes were written for this template.".to_owned() } else { t.notes.clone() };
        div().flex().flex_col().gap_3()
            .child(card()
                .child(heading("Brief"))
                .child(div().text_size(px(13.)).child(notes))
                .child(eyebrow(format!("{} reference{}", t.media.len(), if t.media.len() == 1 { "" } else { "s" }), tokens::LILAC))
                .children((!t.media.is_empty()).then(|| div().flex().flex_wrap().gap_2().children(t.media.iter().map(|m| {
                    div().flex().flex_col().gap_1().w(px(92.))
                        .child(self.flow_cover(std::slice::from_ref(m), tokens::LILAC, 92., 72.))
                        .child(div().truncate().text_size(px(11.)).text_color(muted(0.65)).child(base_name(m).to_owned()))
                })))))
            .child(self.flow_analyse(t, cx))
    }

    fn flow_analysis(&self, t: &TemplateView, cx: &mut Context<Self>) -> Div {
        let pane = div().flex().flex_col().gap_3();
        if t.status == "analyzing" {
            return pane.child(card()
                .child(div().flex().items_center().gap_2().child(ui::pulse_dot(tokens::PEACH, 8., true)).child(heading("Reading your brief")))
                .child(hint("This can take a few minutes. You can leave this page; the step moves on by itself.")));
        }
        pane.children(t.error.clone().map(|e| note(Tone::Bad, &format!("Last attempt failed: {e}"))))
            .children(t.analysis.as_ref().map(|a| card().child(heading("Style analysis"))
                .children(analysis_sections(a).into_iter().map(|(title, body)| section(title, body)))))
            .children(t.analysis.is_none().then(|| hint("Nothing analysed yet. Drafts are written from this analysis.")))
            .children(t.analysis.is_some().then(|| {
                div().flex().child(button("tpl-to-drafts", "Continue to drafts", true)
                    .on_click(cx.listener(|app, _, _, cx| { app.studio.step = Some(2); cx.notify(); })))
            }))
            .child(self.flow_analyse(t, cx))
    }

    fn flow_drafts(&self, t: &TemplateView, cx: &mut Context<Self>) -> Div {
        let s = &self.studio;
        let id = t.id;
        let why = variants_blocker(self.daemon_online, s.assigned("variant_writer"), t.analysis.is_some());
        let count = s.count;
        let drafts: Vec<_> = s.variants.iter().filter(|v| v.template_id == id && Queue::Review.accepts(v)).collect();
        let discarded = s.variants.iter().filter(|v| v.template_id == id && v.status == "discarded").count();
        let writer = card()
            .child(heading("Write new drafts"))
            .child(div().flex().flex_wrap().items_center().gap_2()
                .child(button("count-less", "−", false).aria_label("Fewer drafts")
                    .on_click(cx.listener(|app, _: &ClickEvent, _, cx| { app.studio.count = app.studio.count.saturating_sub(1).max(1); cx.notify(); })))
                .child(div().min_w(px(20.)).text_center().text_size(px(14.)).child(format!("{count}")))
                .child(button("count-more", "+", false).aria_label("More drafts")
                    .on_click(cx.listener(|app, _: &ClickEvent, _, cx| { app.studio.count = (app.studio.count + 1).min(10); cx.notify(); })))
                .child(button("tpl-generate", if count == 1 { "Write 1 draft".to_owned() } else { format!("Write {count} drafts") }, drafts.is_empty())
                    .opacity(if why.is_some() { 0.5 } else { 1.0 })
                    .on_click(cx.listener(move |app, _: &ClickEvent, _, cx| {
                        let analysed = app.studio.templates.iter().any(|t| t.id == id && t.analysis.is_some());
                        if variants_blocker(app.daemon_online, app.studio.assigned("variant_writer"), analysed).is_none() {
                            let n = app.studio.count;
                            app.studio.step = Some(2);
                            app.studio_command("variants.generate", json!({ "template_id": id, "count": n }), "Writing drafts", None, cx);
                        }
                    }))))
            .children(why.map(|w| self.flow_blocked(w, cx)));
        div().flex().flex_col().gap_3()
            .children(drafts.iter().map(|v| self.studio_variant_card(v, cx)))
            .child(writer)
            .children((discarded > 0).then(|| div().flex().child(button("tpl-discarded", format!("Show {discarded} discarded"), false)
                .on_click(cx.listener(|app, _, _, cx| app.flow_to(Tab::Variants, Queue::Discarded, cx))))))
    }

    fn flow_releases(&self, t: &TemplateView, cx: &mut Context<Self>) -> Div {
        let s = &self.studio;
        let ready: Vec<_> = s.variants.iter()
            .filter(|v| v.template_id == t.id && (Queue::Approved.accepts(v) || Queue::Release.accepts(v)))
            .collect();
        let pane = div().flex().flex_col().gap_3();
        if ready.is_empty() {
            return pane.child(card()
                .child(heading("Nothing to release yet"))
                .child(hint("Approved drafts appear here, ready to schedule."))
                .child(div().flex().child(button("release-to-drafts", "Go to drafts", true)
                    .on_click(cx.listener(|app, _, _, cx| { app.studio.step = Some(2); cx.notify(); })))));
        }
        pane.children(ready.iter().map(|v| self.studio_variant_card(v, cx)))
    }

    fn flow_review(&self, cx: &mut Context<Self>) -> AnyElement {
        let s = &self.studio;
        let filters = [
            (Queue::Review, "To review"),
            (Queue::Approved, "Approved"),
            (Queue::Release, "Releases"),
            (Queue::Discarded, "Discarded"),
            (Queue::All, "All"),
        ];
        let empty = match s.queue {
            Queue::Review => ("No drafts waiting", "Open a template and write new drafts."),
            Queue::Approved => ("Nothing approved", "Approve a draft and it moves here."),
            Queue::Release => ("No releases yet", "Schedule an approved draft and follow it here."),
            Queue::Discarded => ("Nothing discarded", "Discarded drafts can be restored from here."),
            Queue::All => ("No drafts yet", "Open a template and write new drafts."),
        };
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .gap_3()
            .child(div().flex().flex_none().flex_wrap().gap_2().children(filters.map(|(q, label)| {
                let text = format!("{label}  {}", q.count(&s.variants));
                chip_button(format!("queue-{label}").into(), text, s.queue == q, tokens::LILAC)
                    .on_click(cx.listener(move |app, _, _, cx| {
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
                            .child(ui::empty_state("inbox", empty.0, empty.1))
                            .child(button("review-projects", "View templates", false).on_click(cx.listener(|app, _, _, cx| {
                                app.flow_to(Tab::Templates, Queue::All, cx);
                            })))
                    }))
                    .children(s.variants.iter().filter(|v| s.queue.accepts(v)).map(|v| self.studio_variant_card(v, cx))),
            )
            .into_any_element()
    }

    pub(super) fn studio_variant_card(&self, v: &VariantView, cx: &mut Context<Self>) -> Div {
        let id = v.id;
        let (phase, hue) = variant_phase(v);
        let project = self.studio.templates.iter().find(|t| t.id == v.template_id);
        let open = self.studio.script_open == Some(id);
        let video = v.media.iter().find_map(|m| {
            self.media.entries().iter().find(|e| e.as_path() == std::path::Path::new(m) && crate::drawer::kind_of(e).0 == "video").cloned()
        });
        let set = |label: &'static str, status: &'static str, primary: bool, cx: &mut Context<Self>| {
            button(SharedString::from(format!("review-{status}-{id}")), label, primary).on_click(cx.listener(move |app, _, _, cx| {
                app.studio_command("variant.set_status", json!({"id":id,"status":status}), "Update", None, cx);
            }))
        };
        let decide = (!Queue::Release.accepts(v)).then(|| {
            let row = div().flex().flex_wrap().items_center().gap_2();
            match v.status.as_str() {
                "approved" => row.child(set("Back to review", "draft", false, cx)),
                "discarded" => row.child(set("Restore", "draft", true, cx)),
                _ => row.child(set("Approve", "approved", true, cx)).child(set("Discard", "discarded", false, cx)),
            }
        });
        div()
            .flex()
            .flex_none()
            .flex_col()
            .gap(px(self.settings.density(crate::Area::Flow).gap()))
            .p(px(self.settings.density(crate::Area::Flow).pick(10.,14.,20.)))
            .rounded(px(17.))
            .border_1()
            .border_color(hex_a(hue, 0x34))
            .bg(ui::wash(0x211923, 0x110f15))
            .child(div().flex().flex_wrap().items_center().gap_2().child(pill(phase, hue)).children(project.map(|t| {
                let template = t.id;
                div().id(("variant-template", id as u64)).tab_index(0).cursor_pointer().flex_1().min_w_0().truncate()
                    .text_size(px(12.)).text_color(muted(0.65)).hover(|d| d.text_color(rgb(tokens::ACCENT)))
                    .child(t.name.clone())
                    .on_click(cx.listener(move |app, _, _, cx| app.flow_open(template, None, cx)))
            })))
            .child(div().flex().items_start().gap_3()
                .child(self.flow_cover(&v.media, hue, 72., 112.)
                    .group("media-tile")
                    .children(video.and_then(|p| self.preview_control(&p, "draft", true, cx))))
                .child(div().flex().flex_col().flex_1().min_w_0().gap_2()
                    .child(heading(v.title.clone()))
                    .children((!v.hook.is_empty()).then(|| div().text_size(px(14.)).text_color(rgb(0xffdced)).child(v.hook.clone())))
                    .children((!v.caption.is_empty()).then(|| div().text_size(px(12.)).text_color(muted(0.7)).line_clamp(if open { 40 } else { 2 }).child(v.caption.clone())))))
            .children((!v.beats.is_empty() || !v.media.is_empty() || !v.audio.is_empty()).then(|| {
                div().id(("variant-script", id as u64)).tab_index(0).cursor_pointer().flex().items_center().gap_2()
                    .text_size(px(12.5)).text_color(rgb(tokens::LILAC))
                    .child(ui::icon(if open { "chevron-down" } else { "chevron-right" }, 15., rgb(tokens::LILAC)))
                    .child(if open { "Hide script and files" } else { "Script and files" })
                    .on_click(cx.listener(move |app, _, _, cx| {
                        app.studio.script_open = (!open).then_some(id);
                        cx.notify();
                    }))
            }))
            .when(open, |d| {
                d.children(v.beats.iter().enumerate().map(|(i, beat)| {
                    div().flex().items_start().gap_3()
                        .child(eyebrow(format!("{:02}", i + 1), hue))
                        // min_w_0 lets a long line wrap instead of running off the card.
                        .child(div().flex_1().min_w_0().text_size(px(13.)).text_color(muted(0.82)).child(beat.clone()))
                }))
                .children((!v.media.is_empty()).then(|| div().flex().flex_wrap().gap_1()
                    .children(v.media.iter().map(|path| pill(base_name(path), tokens::SKY_BLUE)))))
                .children((!v.audio.is_empty()).then(|| div().flex().items_center().gap_2()
                    .child(ui::icon("music", 15., rgb(tokens::MINT)))
                    .child(div().flex_1().min_w_0().text_size(px(12.)).child(v.audio.clone()))))
            })
            .children(decide)
            .children(Queue::Release.accepts(v).then(|| crate::metrics::numbers(&v.metrics)))
            .children(self.variant_publishing(v, cx))
    }
}
