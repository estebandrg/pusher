//! The Models page: one row per job role (like Gentle Shell's agents list),
//! each opening into provider and model choices, then consumption charts.

use super::*;

const CHART_H: f32 = 120.0;
const CHART_DAYS: i64 = 14;
/// Fish Audio models offered as the default (the daemon accepts any well-formed name).
const FISH_MODELS: [&str; 4] = ["s3-pro", "s3-pro-free", "s2.1-pro", "drama-3"];

fn provider_hue(provider: &str) -> u32 {
    match provider {
        "claude" => tokens::ACCENT,
        "opencode" => tokens::SKY_BLUE,
        "codex" => tokens::PEACH,
        _ => tokens::LILAC,
    }
}

fn describe(role: &str) -> &'static str {
    match role {
        "template_analyst" => "reads a template and writes its style and rules",
        "variant_writer" => "writes video variants from an analysed template",
        "planner" => "runs the chat agent: makes videos, templates, variants and schedules from your requests",
        "photos-creator" => "makes photos from a description with the Codex CLI (your ChatGPT plan) and saves them in the media library",
        _ => "",
    }
}

fn caption(text: &str) -> Div {
    div().text_size(px(11.0)).font_weight(FontWeight::SEMIBOLD).text_color(muted(0.55)).child(text.to_uppercase())
}

fn mono(text: String) -> Div {
    div().font_family("monospace").child(text)
}

fn provider_selection<'a>(current: &str, next: &str, model: &'a str) -> &'a str {
    if current == next { model } else { "" }
}

fn picker_options(models: &[String]) -> Vec<&str> {
    let mut options: Vec<_> = models.iter().map(String::as_str).filter(|m| !m.is_empty()).collect();
    options.sort_unstable();
    options.dedup();
    options
}

impl PusherApp {
    pub(crate) fn models_view(&self, _frame: &Frame, _narrow: bool, cx: &mut Context<Self>) -> AnyElement {
        let s = &self.studio;
        let body = self.studio_gate(cx).unwrap_or_else(|| {
            let rows: Vec<AnyElement> = s.roles.iter().enumerate().flat_map(|(i, (role, label))| {
                let mut out = vec![self.models_line(i, role, label, cx).into_any_element()];
                if s.open_role == Some(i) {
                    out.push(self.models_editor(i, role, cx).into_any_element());
                }
                out
            }).collect();
            div().id("models-body").flex().flex_col().flex_1().min_h_0().gap(px(14.0)).overflow_y_scroll()
                .child(div().flex().flex_col().gap(px(2.0))
                    .child(div().flex().items_center().gap(px(8.0)).px(px(10.0)).child(caption("Roles")).child(div().text_size(px(12.0)).text_color(muted(0.5)).child(format!("{}", s.roles.len()))))
                    .children(rows))
                .child(self.models_fish(cx))
                .child(self.models_charts(cx))
                .into_any_element()
        });
        div().id("models-page").flex().flex_col().flex_1().min_h_0().min_w_0().p(px(12.0)).gap(px(10.0))
            .child(div().flex().flex_none().items_center().gap(px(8.0))
                .child(ui::page_title("cpu", "Models"))
                .child(div().text_size(px(12.0)).text_color(muted(0.6)).child("Claude and OpenCode"))
                .child(div().flex_1())
                .child(crate::decisions::icon_action("models-reload", "refresh-cw", "Reload models").on_click(cx.listener(|app, _: &ClickEvent, _, cx| app.studio_reload(cx)))))
            .child(body)
            .into_any_element()
    }

    /// The compact row: role and what it does, the model, its activity.
    fn models_line(&self, i: usize, role: &str, label: &str, cx: &mut Context<Self>) -> Stateful<Div> {
        let s = &self.studio;
        let saved = s.assignments.iter().find(|a| a.role == role);
        let mine: Vec<&UsageView> = s.usage.iter().filter(|u| u.role == role).collect();
        let (calls, tokens_total): (i64, i64) = mine.iter().fold((0, 0), |a, u| (a.0 + u.calls, a.1 + u.input + u.output + u.cache));
        let cost: Option<f64> = mine.iter().filter_map(|u| u.cost_usd).fold(None, |a, c| Some(a.unwrap_or(0.0) + c));
        let open = s.open_role == Some(i);
        let line = div().id(SharedString::from(format!("model-row-{i}")))
            .aria_label(format!("Configure {label}")).aria_expanded(open).tab_index(0)
            .flex().items_center().gap(px(14.0)).px(px(10.0)).py(px(10.0))
            .rounded(px(12.)).cursor_pointer().border_1()
            .border_color(hex_a(tokens::ACCENT, if open { 0x60 } else { 0 }))
            .bg(hex_a(tokens::ACCENT, if open { 0x20 } else { 0 }))
            .hover(|st| st.bg(hex_a(tokens::ACCENT, 0x17)).border_color(hex_a(tokens::ACCENT, 0x66)))
            .focus(|st| st.border_color(rgb(tokens::ACCENT)))
            .on_click(cx.listener(move |app, _: &ClickEvent, _, cx| {
                app.studio.model_menu = None;
                let was = app.studio.open_role;
                app.studio.open_role = if was == Some(i) { None } else { Some(i) };
                if let Some(p) = app.studio.model_provider.get(i).cloned() {
                    app.studio_suggest(p, cx);
                }
                cx.notify();
            }));
        let (symbol, hue) = match role {
            "template_analyst" => ("eye", tokens::SKY_BLUE),
            "variant_writer" => ("pen-line", tokens::LILAC),
            "photos-creator" => ("image", tokens::SKY_BLUE),
            _ => ("sparkles", tokens::PEACH),
        };
        line
            .child(ui::icon_tile(symbol, 30., hue))
            .child(div().flex().flex_col().flex_1().min_w_0()
                .child(div().child(label.to_owned()).text_size(px(14.0)).font_weight(FontWeight::SEMIBOLD))
                .child(div().text_size(px(12.0)).text_color(muted(0.5)).child(describe(role))))
            .child(div().flex().flex_col().flex_none().items_end().gap(px(3.0))
                .child(div().flex().items_center().gap(px(8.0))
                    .child(match saved {
                        Some(a) => mono(format!("{}/{}", a.provider, a.model)).text_size(px(13.5)).font_weight(FontWeight::SEMIBOLD).text_color(rgb(provider_hue(&a.provider))).into_any_element(),
                        None => ui::badge("Unassigned", tokens::PEACH).into_any_element(),
                    })
                    .child(ui::icon(if open { "chevron-down" } else { "chevron-right" }, 14.0, rgb(tokens::ACCENT))))
                .child(div().text_size(px(12.0)).text_color(muted(0.7)).child(if calls > 0 { format!("{calls} {} · {} · {}", if calls == 1 { "call" } else { "calls" }, fmt_tokens(tokens_total), fmt_cost(cost)) } else { "no calls yet".into() })))
    }

    /// Provider, model and test for one role.
    fn models_editor(&self, i: usize, role: &str, cx: &mut Context<Self>) -> Div {
        let s = &self.studio;
        let photos = role == "photos-creator";
        let provider = if photos { "codex".to_owned() } else { s.model_provider[i].clone() };
        let saved = s.assignments.iter().find(|a| a.role == role);
        let installed = |p: &str| s.providers.iter().find(|x| x.name == p).is_none_or(|x| x.installed);
        let chips: Vec<_> = s.providers.iter().filter(|p| !photos && p.name != "codex").map(|p| {
            let (name, pick) = (p.name.clone(), p.name.clone());
            chip_button(SharedString::from(format!("prov-{i}-{name}")), format!("{name}{}", if p.installed { "" } else { " · not installed" }), provider == name, provider_hue(&name))
                .children((!p.installed).then(|| ui::icon("triangle-alert", 14., rgb(tokens::PEACH))))
                .on_click(cx.listener(move |app, _: &ClickEvent, _, cx| {
                    let s = &mut app.studio;
                    s.model_text[i] = provider_selection(&s.model_provider[i], &pick, &s.model_text[i]).to_owned();
                    s.model_status[i] = None;
                    s.model_menu = Some(i);
                    s.model_provider[i] = pick.clone();
                    app.studio.model_dirty[i] = true;
                    app.studio_suggest(pick.clone(), cx);
                    cx.notify();
                }))
        }).collect();
        let text = s.model_text[i].clone();
        let open = s.model_menu == Some(i);
        let picker = div().flex().flex_col().gap_2()
            .child(caption("Model"))
            .child(div().id(SharedString::from(format!("model-{i}")))
                .tab_index(0).aria_expanded(open)
                .aria_label(if text.is_empty() { "Choose a model".to_owned() } else { format!("Choose a model: {text}") })
                .flex().items_center().gap_2().px_2().h(px(44.)).cursor_pointer()
                .rounded(px(11.)).bg(ui::wash(0x2d1c2a, tokens::SURFACE)).border_1()
                .border_color(hex_a(tokens::ACCENT, if open { 0xff } else { 0x54 }))
                .shadow(if open { vec![ui::glow_shadow(tokens::ACCENT, 0.18, 14.)] } else { vec![] })
                .hover(|st| st.bg(rgb(tokens::ROW_ACTIVE)).border_color(rgb(tokens::ACCENT)))
                .focus(|st| st.border_color(rgb(tokens::TEXT)))
                .active(|st| st.opacity(0.76))
                .child(ui::icon_tile("cpu", 28., provider_hue(&provider)))
                .child(div().flex_1().min_w_0().truncate().text_size(px(13.)).font_weight(FontWeight::MEDIUM)
                    .text_color(muted(if text.is_empty() { 0.72 } else { 1. }))
                    .child(if text.is_empty() { "Choose a model".to_owned() } else { text.clone() }))
                .child(ui::icon(if open { "chevron-down" } else { "chevron-right" }, 16., rgb(tokens::ACCENT)))
                .on_click(cx.listener(move |app, _: &ClickEvent, _, cx| {
                    app.studio.model_menu = (!open).then_some(i);
                    if !open { app.studio_suggest(if photos { "codex".to_owned() } else { app.studio.model_provider[i].clone() }, cx); }
                    cx.notify();
                })))
            .children(open.then(|| {
                let mut menu = ui::glass_card().id(SharedString::from(format!("models-{i}-{provider}")))
                    .flex().flex_col().gap(px(2.)).max_h(px(224.)).p_1().overflow_y_scroll()
                    .border_color(hex_a(tokens::ACCENT, 0x54));
                match s.suggestions.get(&provider) {
                    None => menu = menu.child(div().flex().items_center().gap_2().p_2()
                        .child(ui::spinner(15., rgb(tokens::ACCENT)))
                        .child(note(Tone::Info, "Loading models…"))),
                    Some(models) if models.is_empty() => {
                        let key = provider.clone();
                        menu = menu.child(div().flex().items_center().gap_2().px_2()
                            .child(ui::icon("triangle-alert", 15., rgb(tokens::PEACH)))
                            .child(div().flex_1().min_w_0().child(note(Tone::Bad, "No models available from this provider.")))
                            .child(crate::decisions::icon_action("retry-models", "refresh-cw", "Retry loading models").on_click(cx.listener(move |app, _: &ClickEvent, _, cx| {
                                app.studio.suggestions.remove(&key);
                                app.studio_suggest(key.clone(), cx);
                                cx.notify();
                            }))));
                    }
                    Some(models) => {
                        menu = menu.children(picker_options(models).into_iter().map(|model| {
                            let pick = model.to_owned();
                            let selected = text == model;
                            ui::choice_row(format!("option-{i}-{model}").into(), pick.clone(), "cpu", selected)
                                .on_click(cx.listener(move |app, _: &ClickEvent, _, cx| {
                                    app.studio.model_text[i] = pick.clone();
                                    app.studio.model_dirty[i] = true;
                                    app.studio.model_status[i] = None;
                                    app.studio.model_menu = None;
                                    cx.notify();
                                }))
                        }));
                    }
                }
                // gpui 0.3 scrolls every hovered scroll container at once: the menu (a child, so it
                // handles the wheel first) scrolls, then this wrapper keeps the page from scrolling too.
                let menu = div().on_scroll_wheel(|_, _, cx| cx.stop_propagation()).child(menu);
                ui::reveal_choice(SharedString::from(format!("models-enter-{i}-{provider}")), menu)
            }));
        let unchanged = saved.is_some_and(|a| a.model == text && a.provider == provider);
        let role_save = role.to_owned();
        let empty = text.trim().is_empty();
        ui::glass_card().flex().flex_col().gap(px(12.)).mx(px(10.)).mb(px(8.)).p(px(14.))
            .border_color(hex_a(tokens::ACCENT, 0x36))
            .children((!photos).then(|| div().flex().flex_wrap().items_center().gap(px(6.0)).child(caption("Provider")).children(chips)))
            .child(picker)
            .child(div().flex().flex_wrap().items_center().gap(px(8.0))
                .child(button(SharedString::from(format!("model-save-{i}")), "Save", true).opacity(if empty || unchanged { 0.5 } else { 1.0 }).on_click(cx.listener(move |app, _: &ClickEvent, _, cx| {
                    let model = app.studio.model_text[i].trim().to_owned();
                    if model.is_empty() { return; }
                    app.studio.model_dirty[i] = false;
                    let provider = if photos { "codex".to_owned() } else { app.studio.model_provider[i].clone() };
                    let body = json!({ "role": role_save, "provider": provider, "model": model });
                    app.studio_command("models.set", body, "Save", Some(i), cx);
                })))
                .child(button(SharedString::from(format!("model-test-{i}")), "Test connection", false).opacity(if empty { 0.5 } else { 1.0 }).on_click(cx.listener(move |app, _: &ClickEvent, _, cx| {
                    let model = app.studio.model_text[i].trim().to_owned();
                    if model.is_empty() { return; }
                    let provider = if photos { "codex".to_owned() } else { app.studio.model_provider[i].clone() };
                    let body = json!({ "provider": provider, "model": model });
                    app.studio_command("models.test", body, "Connection test", Some(i), cx);
                })))
                .children(provider_missing(&provider, installed(&provider)).map(|w| note(Tone::Bad, w)))
                .children(s.model_status[i].clone().map(|(t, m)| note(t, &m))))
    }

    /// Voice (Fish Audio): the API key (typed, sent once, never shown again) and the default model.
    fn models_fish(&self, cx: &mut Context<Self>) -> Div {
        let s = &self.studio;
        let typed = !s.fish_key.trim().is_empty();
        let chips: Vec<_> = FISH_MODELS.iter().map(|m| {
            let pick = (*m).to_owned();
            chip_button(SharedString::from(format!("fish-model-{m}")), (*m).to_owned(), s.fish_model == *m, tokens::LILAC)
                .on_click(cx.listener(move |app, _: &ClickEvent, _, cx| {
                    app.studio_command("fish.set_model", json!({ "model": pick }), "Save the Fish model", None, cx);
                }))
        }).collect();
        div().flex().flex_col().gap(px(8.0)).mx(px(10.0)).p(px(12.0)).rounded_md().border_1().border_color(hex_a(tokens::ACCENT, 0x33)).bg(rgb(tokens::FIELD))
            .child(div().flex().items_center().gap(px(8.0))
                .child(caption("Voice (Fish Audio)"))
                .child(if s.fish_has_key { ui::badge("Key saved", tokens::SKY_BLUE) } else { ui::badge("No key", tokens::PEACH) }))
            .child(div().text_size(px(12.0)).text_color(muted(0.5)).child("Voiceovers use the Fish Audio API with your own key (pay-as-you-go, separate from the app plans). The key is stored privately and never displayed."))
            .child(self.studio_field(Field::FishKey, "fish-key".into(), if s.fish_has_key { "API key (saved: type to replace)" } else { "API key" }, &masked(&s.fish_key), "Paste the Fish Audio API key", false, cx))
            .child(div().flex().flex_wrap().items_center().gap(px(8.0))
                .child(button("fish-key-save", "Save key", true).opacity(if typed { 1.0 } else { 0.5 }).on_click(cx.listener(|app, _: &ClickEvent, _, cx| {
                    let key = std::mem::take(&mut app.studio.fish_key);
                    if key.trim().is_empty() { return; }
                    app.studio_command("fish.set_key", json!({ "key": key.trim() }), "Save the Fish key", None, cx);
                })))
                .child(button("fish-key-clear", "Clear key", false).opacity(if s.fish_has_key { 1.0 } else { 0.5 }).on_click(cx.listener(|app, _: &ClickEvent, _, cx| {
                    app.studio.fish_key.clear();
                    app.studio_command("fish.clear_key", json!({}), "Clear the Fish key", None, cx);
                }))))
            .child(div().flex().flex_wrap().items_center().gap(px(6.0)).child(caption("Default model")).children(chips))
    }

    fn models_charts(&self, cx: &mut Context<Self>) -> Div {
        let s = &self.studio;
        let period = |id: &'static str, label: &'static str, days: i64, cx: &mut Context<Self>| {
            chip_button(id.into(), label.to_owned(), s.usage_days == days, tokens::ACCENT).on_click(cx.listener(move |app, _: &ClickEvent, _, cx| {
                app.studio.usage_days = days;
                app.studio_reload(cx);
            }))
        };
        let totals = provider_totals(&s.usage);
        let cards: Vec<_> = totals.iter().map(|t| {
            let hue = provider_hue(&t.provider);
            div().flex().flex_col().flex_1().min_w(px(170.0)).gap(px(4.0)).p(px(12.0)).rounded_md().border_1().border_color(hex_a(hue, 0x44)).bg(hex_a(hue, 0x0d))
                .child(div().flex().items_center().gap(px(6.0)).child(div().size(px(8.0)).rounded_full().bg(rgb(hue))).child(div().text_size(px(12.5)).font_weight(FontWeight::SEMIBOLD).child(t.provider.clone())))
                .child(div().text_size(px(24.0)).font_weight(FontWeight::SEMIBOLD).child(fmt_tokens(t.tokens)))
                .child(div().text_size(px(11.5)).text_color(muted(0.6)).child("tokens"))
                .child(div().text_size(px(12.0)).text_color(muted(0.8)).child(format!("{} {}{} · {}", t.calls, if t.calls == 1 { "call" } else { "calls" }, if t.failures > 0 { format!(" ({} failed)", t.failures) } else { String::new() }, fmt_cost(t.cost_usd))))
        }).collect();

        let offset = i64::from(jiff::Zoned::now().offset().seconds());
        let today = (crate::studio::now_secs() + offset) / 86_400;
        let (bars, max) = daily_bars(&s.daily, today, CHART_DAYS);
        let providers: Vec<String> = totals.iter().map(|t| t.provider.clone()).collect();
        let columns: Vec<_> = bars.iter().map(|b| {
            let mut col = div().flex().flex_col().flex_1().min_w_0().h(px(CHART_H)).justify_end().gap(px(1.0));
            for (provider, tokens_n) in &b.parts {
                col = col.child(div().w_full().h(px(bar_height(*tokens_n, max, CHART_H))).rounded_sm().bg(rgb(provider_hue(provider))));
            }
            col
        }).collect();
        let first = bars.first().map(|b| short_day(b.day)).unwrap_or_default();
        let mid = bars.get(bars.len() / 2).map(|b| short_day(b.day)).unwrap_or_default();
        let last = bars.last().map(|b| short_day(b.day)).unwrap_or_default();

        let model_max = s.usage.iter().map(|u| u.input + u.output + u.cache).max().unwrap_or(0);
        let model_rows: Vec<_> = s.usage.iter().map(|u| {
            let n = u.input + u.output + u.cache;
            let frac = if model_max > 0 { n as f32 / model_max as f32 } else { 0.0 };
            div().flex().items_center().gap(px(10.0))
                .child(mono(format!("{}/{}", u.provider, u.model)).w(px(250.0)).flex_none().truncate().text_size(px(12.5)))
                .child(div().flex_1().h(px(10.0)).rounded_full().bg(hex_a(tokens::TEXT, 0x10)).child(div().h_full().w(gpui::relative(frac.max(0.01))).rounded_full().bg(rgb(provider_hue(&u.provider)))))
                .child(div().w(px(150.0)).flex_none().text_size(px(12.0)).text_color(muted(0.7)).child(format!("{} · {}", fmt_tokens(n), fmt_cost(u.cost_usd))))
        }).collect();

        div().flex().flex_col().gap(px(10.0))
            .child(div().flex().items_center().gap(px(8.0)).px(px(10.0)).child(caption("Consumption")).child(period("usage-7", "7 days", 7, cx)).child(period("usage-30", "30 days", 30, cx)))
            .child(div().flex().flex_wrap().gap(px(10.0)).children(cards))
            .children(totals.is_empty().then(|| div().px(px(10.0)).text_size(px(12.5)).text_color(muted(0.6)).child("No model calls in this period. Test a connection or analyse a template to see consumption.")))
            .child(ui::panel().flex().flex_col().gap(px(8.0)).p(px(12.0))
                .child(div().flex().items_center().gap(px(10.0)).child(div().text_size(px(13.0)).font_weight(FontWeight::SEMIBOLD).child("Tokens per day"))
                    .children(providers.iter().map(|p| div().flex().items_center().gap(px(4.0)).child(div().size(px(8.0)).rounded_full().bg(rgb(provider_hue(p)))).child(div().text_size(px(11.5)).text_color(muted(0.7)).child(p.clone())))))
                .child(div().flex().items_end().gap(px(3.0)).h(px(CHART_H)).children(columns))
                .child(div().flex().justify_between().text_size(px(10.5)).text_color(muted(0.5)).child(first).child(mid).child(last))
                .children((max == 0).then(|| div().text_size(px(12.0)).text_color(muted(0.55)).child("Nothing in the last 14 days."))))
            .children((!model_rows.is_empty()).then(|| ui::panel().flex().flex_col().gap(px(8.0)).p(px(12.0))
                .child(div().text_size(px(13.0)).font_weight(FontWeight::SEMIBOLD).child("By model"))
                .children(model_rows)))
            .child(div().px(px(10.0)).text_size(px(11.5)).text_color(muted(0.5)).child("Costs are what each CLI reports; on a subscription they are an estimate, not a bill. Remaining quota is not shown because the CLIs do not report it."))
    }
}

#[cfg(test)]
mod picker_tests {
    use super::*;

    #[test]
    fn switching_provider_never_reuses_another_providers_model() {
        assert_eq!(provider_selection("claude", "opencode", "opus"), "");
        assert_eq!(provider_selection("claude", "claude", "opus"), "opus");
    }

    #[test]
    fn photos_creator_has_a_label_a_description_and_a_codex_colour() {
        assert_eq!(crate::studio::role_label("photos-creator"), "Photos creator");
        assert!(describe("photos-creator").contains("Codex") && !describe("photos-creator").contains("OpenAI"));
        assert_ne!(provider_hue("codex"), provider_hue("claude"));
    }

    #[test]
    fn picker_shows_the_entire_provider_catalog_without_manual_input() {
        let models: Vec<_> = (0..30).map(|n| format!("vendor/model-{n}")).collect();
        assert_eq!(picker_options(&models).len(), 30);
        assert!(picker_options(&models).contains(&"vendor/model-29"));
    }
}
