//! Role routing, provider configuration and usage.

use super::*;

impl Studio {
    pub(crate) fn clear_narration_draft(&mut self) {
        self.fish_key.clear();
    }
}

const CHART_H: f32 = 120.0;
const CHART_DAYS: i64 = 14;
/// Fish Audio models offered as the default (the daemon accepts any well-formed name).
const FISH_MODELS: [&str; 4] = ["s3-pro", "s3-pro-free", "s2.1-pro", "drama-3"];

fn provider_hue(provider: &str) -> u32 {
    match provider {
        "claude" => tokens::PEACH,
        "opencode" => tokens::SKY_BLUE,
        "codex" => tokens::MINT,
        _ => tokens::LILAC,
    }
}

fn describe(role: &str) -> &'static str {
    match role {
        "voice" => "Choose the default voice model for narration.",
        "template_analyst" => "Extract the style and rules of a reference template.",
        "variant_writer" => "Write new video variations from an analyzed template.",
        "planner" => "Turn chat requests into videos, templates, variants and schedules.",
        "photos-creator" => "Generate photos with Codex using your ChatGPT plan and save them in the library.",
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

fn role_icon(role: &str) -> &'static str {
    match role {
        "template_analyst" => "eye",
        "variant_writer" => "pen-line",
        "planner" => "bot",
        "photos-creator" => "image",
        "voice" => "music",
        _ => "cpu",
    }
}

fn show_key_field(configured: bool, changing: bool) -> bool {
    !configured || changing
}

// Keep display names separate from the IDs used for selection, testing and saving.
fn model_label(provider: &str, id: &str) -> String {
    if provider == "claude" {
        for (alias, family) in [("opus", "Opus"), ("sonnet", "Sonnet"), ("haiku", "Haiku")] {
            if id == alias { return format!("{family} · Auto"); }
            if let Some(version) = id.strip_prefix(&format!("claude-{alias}-"))
                && let Some((major, minor)) = version.split_once('-')
                && major.parse::<u16>().is_ok() && minor.parse::<u16>().is_ok() {
                return format!("{family} {major}.{minor}");
            }
        }
    }
    id.to_owned()
}

fn brand(provider: &str) -> &str {
    match provider {
        "claude" => "Claude",
        "opencode" => "OpenCode",
        "codex" => "Codex",
        "fish" => "Fish Audio",
        "kokoro" => "Kokoro · Local",
        other => other,
    }
}

fn logo(provider: &str, size: f32) -> gpui::Svg {
    match provider {
        "claude" | "opencode" | "codex" | "fish" => ui::mark(provider, size, provider_hue(provider)),
        _ => ui::icon("cpu", size, muted(0.68)),
    }
}

fn option(id: SharedString, label: String, chosen: bool, hue: u32) -> Stateful<Div> {
    div().id(id).tab_index(0).aria_label(label).aria_selected(chosen)
        .cursor_pointer().rounded(px(12.)).border_1().flex().items_center().gap_2().px_3().py_2()
        .bg(hex_a(hue, if chosen { 0x20 } else { 0x06 }))
        .border_color(hex_a(hue, if chosen { 0xb0 } else { 0x24 }))
        .hover(move |d| d.bg(hex_a(hue, 0x24)).border_color(hex_a(hue, 0x98)))
        .focus(|d| d.border_color(rgb(tokens::TEXT))).active(|d| d.opacity(0.78))
}

impl PusherApp {
    pub(crate) fn models_view(&self, frame: &Frame, narrow: bool, cx: &mut Context<Self>) -> AnyElement {
        let density = self.settings.density(crate::Area::Models);
        let s = &self.studio;
        let nav = [("Setup", false), ("Usage", true)].map(|(label, usage)| {
            option(label.into(), label.into(), usage == s.show_usage, tokens::ACCENT)
                .text_size(px(13.)).child(label)
                .on_click(cx.listener(move |app, _, _, cx| {
                    if usage { app.studio.close_fish_editor(); }
                    app.studio.show_usage = usage;
                    if usage {
                        app.load_storage(cx);
                    }
                    cx.notify();
                }))
        });
        let body = self.studio_gate(cx).unwrap_or_else(|| {
            let mut scroll = div().id(if s.show_usage { "usage-scroll" } else { "setup-scroll" })
                .flex_1().min_h_0().overflow_y_scroll().px_1().pb_4();
            if s.show_usage {
                return scroll.child(ui::reveal_choice("usage-in", self.models_charts(cx))).child(self.storage_card(cx).mt_3()).into_any_element();
            }
            let roles = &s.roles[..s.roles.len().min(s.model_text.len())];
            let voice = roles.len();
            let narration = self.creative.as_ref().map(|p| p.provider()).unwrap_or("unavailable");
            let speaker = self.creative.as_ref().map(|p| p.get("speaker")).unwrap_or("");
            let active = s.open_role.filter(|&i| i <= voice)
                .or_else(|| roles.iter().position(|(id, _)| id == "planner")).unwrap_or(0);
            let mut rail = div().flex().flex_col().gap(px(density.pick(4.,8.,14.))).flex_none()
                .when(narrow, |d| d.flex_row().flex_wrap().w_full())
                .when(!narrow, |d| d.w(px(density.pick(211.,248.,295.))));
            for i in 0..=voice {
                let (role, label) = roles.get(i).map(|(r,l)| (r.as_str(), l.as_str())).unwrap_or(("voice", "Voiceover"));
                let saved = s.assignments.iter().find(|a| a.role == role);
                let (provider, model) = if i == voice { (narration, if narration == "fish" { s.fish_model.as_str() } else { speaker }) }
                    else { saved.map(|a| (a.provider.as_str(), a.model.as_str())).unwrap_or(("", "")) };
                let hue = if active == i { tokens::ACCENT } else { tokens::LABEL };
                let item = option(format!("role-{i}").into(), label.into(), active == i, hue)
                    .min_w_0().when(narrow, |d| d.min_w(px(150.)).flex_1())
                    .child(ui::icon_tile(role_icon(role), 32., hue))
                    .child(div().flex_1().min_w_0().flex().flex_col().gap_1()
                        .child(div().truncate().text_size(px(14.)).font_weight(FontWeight::SEMIBOLD).child(label.to_owned()))
                        .child(div().flex().items_center().gap_1().min_w_0()
                            .children((!provider.is_empty()).then(|| logo(provider, 14.)))
                            .child(div().flex_1().min_w_0().truncate().text_size(px(12.)).text_color(muted(0.78))
                                .child(if model.is_empty() { "Choose a model".into() } else { model_label(provider, model) }))))
                    .children((active == i).then(|| ui::icon("chevron-right", 14., rgb(tokens::ACCENT))))
                    .on_click(cx.listener(move |app, _, _, cx| {
                        if i != voice { app.studio.close_fish_editor(); }
                        app.studio.open_role = Some(i);
                        app.studio.model_menu = None;
                        cx.notify();
                    }));
                rail = rail.child(crate::reveal(item, frame.t(i)));
            }
            let (role, label) = roles.get(active).map(|(r,l)| (r.as_str(),l.as_str())).unwrap_or(("voice", "Voiceover"));
            let provider = if active == voice { narration } else if role == "photos-creator" { "codex" } else { &s.model_provider[active] };
            let hue = provider_hue(provider);
            let mut editor = div().flex().flex_col().gap_4().rounded(px(20.)).border_1()
                .border_color(hex_a(hue, 0x42)).bg(ui::wash(0x281d29, 0x110f16))
                .overflow_hidden().pb_4()
                .child(div().relative().overflow_hidden().flex().flex_col().gap_2().p_5().bg(hex_a(hue, 0x0c))
                    .child(div().absolute().right(px(-20.)).top(px(-24.)).opacity(0.11).child(ui::icon(role_icon(role), 164., rgb(hue))))
                    .child(div().flex().items_center().gap_2().text_color(rgb(hue)).text_size(px(13.))
                        .child(logo(provider, 20.)).child(brand(provider).to_owned()))
                    .child(div().text_size(px(25.)).font_weight(FontWeight::SEMIBOLD).child(label.to_owned()))
                    .child(div().max_w(px(470.)).text_size(px(13.)).text_color(muted(0.82)).child(describe(role))));
            if active == voice {
                editor = editor.child(div().px_5().child(self.creative_controls(true, cx)));
                if narration == "fish" {
                    editor = editor.child(self.models_fish(cx));
                } else if narration == "kokoro" {
                    editor = editor.child(div().px_5().text_size(px(13.)).text_color(muted(0.8))
                        .child("Offline · Requires kokoro-onnx and local v1.0 weights. Spanish: ef_dora, em_alex, em_santa. Whisper timing requires a separate local model. No Fish credits used."));
                }
            } else {
                let usage = s.usage.iter().filter(|u| u.role == role).fold((0,0), |(c,t),u| (c+u.calls,t+u.input+u.output+u.cache));
                editor = editor.child(self.models_editor(active, role, cx))
                    .child(div().px_5().text_size(px(12.)).text_color(muted(0.64))
                        .child(format!("{} calls   ·   {} tokens   ·   Last {} days", usage.0, fmt_tokens(usage.1), s.usage_days)));
            }
            let panel = div().min_w_0().when(!narrow, |d| d.flex_1()).when(narrow, |d| d.w_full())
                .child(ui::reveal_choice(format!("setup-{active}-{provider}"), editor));
            scroll = scroll.child(div().flex().items_start().gap(px(density.pick(8.,16.,22.))).when(narrow, |d| d.flex_col()).child(rail).child(panel));
            scroll.into_any_element()
        });
        div().id("models-page").flex().flex_col().flex_1().min_h_0().min_w_0().p(px(density.pick(9.,16.,22.))).gap(px(density.gap()))
            .child(div().flex().items_center().flex_wrap().gap_2().child(ui::page_title("cpu", "Models"))
                .child(div().flex_1()).children(nav)
                .child(crate::decisions::icon_action("models-reload", "refresh-cw", "Reload models")
                    .on_click(cx.listener(|app, _, _, cx| app.studio_reload(cx)))))
            .children(s.message.clone().map(|(t,m)| note(t,&m)))
            .child(body).into_any_element()
    }

    /// Provider, model and test for one role.
    fn models_editor(&self, i: usize, role: &str, cx: &mut Context<Self>) -> Div {
        let s = &self.studio;
        let photos = role == "photos-creator";
        let provider = if photos { "codex".to_owned() } else { s.model_provider[i].clone() };
        let saved = s.assignments.iter().find(|a| a.role == role);
        let installed = |p: &str| s.providers.iter().find(|x| x.name == p).is_none_or(|x| x.installed);
        let chips = s.providers.iter().map(|p| {
            let (name, pick) = (p.name.clone(), p.name.clone());
            option(format!("prov-{i}-{name}").into(), brand(&name).to_owned(), provider == name, provider_hue(&name))
                .flex_1().min_w(px(150.)).gap_3().py_3()
                .child(logo(&name, 30.))
                .child(div().flex_1().flex().flex_col().gap_1()
                    .child(div().text_size(px(15.)).font_weight(FontWeight::SEMIBOLD).child(brand(&name).to_owned()))
                    .child(div().text_size(px(11.5)).text_color(if p.installed { muted(0.68) } else { rgb(tokens::PEACH).into() })
                        .child(if p.installed { "Installed" } else { "Not installed" })))
                .child(ui::selection_mark(provider == name))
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
        });
        let text = s.model_text[i].clone();
        let open = s.model_menu == Some(i);
        let picker = div().flex().flex_col().gap_2()
            .child(div().flex().items_center().justify_between().child(caption("Model"))
                .children((s.model_dirty[i] && !text.is_empty() && !saved.is_some_and(|a| a.model == text && a.provider == provider)).then(|| ui::badge("Unsaved", tokens::PEACH))))
            .child(div().id(SharedString::from(format!("model-{i}")))
                .tab_index(0).aria_expanded(open)
                .aria_label(if text.is_empty() { "Choose a model".to_owned() } else { format!("Choose a model: {text}") })
                .flex().items_center().gap_2().px_2().h(px(50.)).cursor_pointer()
                .rounded(px(11.)).bg(ui::wash(0x100d14, tokens::FIELD)).border_1()
                .border_color(hex_a(tokens::ACCENT, if open { 0xff } else { 0x54 }))
                .shadow(if open { vec![ui::glow_shadow(tokens::ACCENT, 0.18, 14.)] } else { vec![] })
                .hover(|st| st.bg(rgb(tokens::ROW_ACTIVE)).border_color(rgb(tokens::ACCENT)))
                .focus(|st| st.border_color(rgb(tokens::TEXT)))
                .active(|st| st.opacity(0.76))
                .child(logo(&provider, 21.))
                .child(div().flex_1().min_w_0().truncate().text_size(px(13.)).font_weight(FontWeight::MEDIUM)
                    .text_color(muted(if text.is_empty() { 0.72 } else { 1. }))
                    .child(if text.is_empty() { "Choose a model".to_owned() } else { model_label(&provider, &text) }))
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
                            let label = model_label(&provider, model);
                            option(format!("option-{i}-{model}").into(), label.clone(), selected, provider_hue(&provider))
                                .flex_none().child(logo(&provider, 16.))
                                .child(div().flex_1().min_w_0().truncate().text_size(px(13.)).child(label))
                                .child(ui::selection_mark(selected))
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
                let menu = div().on_scroll(|_, _, cx| cx.stop_propagation()).child(menu);
                ui::reveal_choice(SharedString::from(format!("models-enter-{i}-{provider}")), menu)
            }));
        let unchanged = saved.is_some_and(|a| a.model == text && a.provider == provider);
        let role_save = role.to_owned();
        let empty = text.trim().is_empty();
        div().flex().flex_col().gap_4().px_4()
            .children((!photos).then(|| div().flex().flex_col().gap_2().child(caption("Provider"))
                .child(div().flex().flex_wrap().gap_2().children(chips))))
            .child(picker)
            .children((provider == "claude").then(|| div().text_size(px(12.)).text_color(muted(0.72))
                .child("Auto follows Claude Code’s default for that family. Choose a version to keep it fixed.")))
            .child(div().flex().flex_wrap().items_center().gap(px(8.0))
                .child(button(SharedString::from(format!("model-save-{i}")), "Save assignment", true).opacity(if empty || unchanged { 0.5 } else { 1.0 }).on_click(cx.listener(move |app, _: &ClickEvent, _, cx| {
                    let model = app.studio.model_text[i].trim().to_owned();
                    if model.is_empty() || unchanged { return; }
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
            .children((role == "planner").then(|| {
                let choice = &self.chat_agent.quick_model;
                let label = choice.as_ref().map(|(p,m)| format!("{p} · {m}")).unwrap_or_else(|| "Off".into());
                div().flex().flex_col().gap_2().border_t_1().border_color(hex_a(tokens::TEXT, 0x18)).pt_3()
                    .child(caption("Smart routing · quick lookups"))
                    .child(div().flex().items_center().gap_2()
                        .children(choice.as_ref().map(|(p,_)| logo(p, 16.)))
                        .child(div().text_size(px(13.)).child(label)))
                    .child(div().text_size(px(12.)).text_color(muted(0.76))
                        .child("Choose a lighter model above for simple lists and status checks in this workspace. Creative work stays with the saved Agent."))
                    .child(div().flex().flex_wrap().gap_2()
                        .child(button("quick-use", "Use selection for lookups", false).opacity(if empty { 0.5 } else { 1.0 })
                            .on_click(cx.listener(move |app, _: &ClickEvent, _, cx| {
                                let s = &mut app.studio;
                                let model = s.model_text[i].trim().to_owned();
                                if model.is_empty() { return; }
                                let selected = (s.model_provider[i].clone(),model);
                                if let Err(e) = app.chat_agent.set_quick(&app.client.local_dir(),Some(selected)) {
                                    s.model_status[i] = Some((Tone::Bad,e.to_string()));
                                } else if let Some(a) = s.assignments.iter().find(|a| a.role == "planner") {
                                    s.model_provider[i] = a.provider.clone();
                                    s.model_text[i] = a.model.clone();
                                    s.model_dirty[i] = false;
                                    s.model_status[i] = None;
                                }
                                cx.notify();
                            })))
                        .children(choice.is_some().then(|| button("quick-off", "Turn off", false)
                            .on_click(cx.listener(move |app, _: &ClickEvent, _, cx| {
                                if let Err(e) = app.chat_agent.set_quick(&app.client.local_dir(),None) {
                                    app.studio.model_status[i] = Some((Tone::Bad,e.to_string()));
                                }
                                cx.notify();
                            })))))
            }))
    }

    /// Voice (Fish Audio): the API key (typed, sent once, never shown again) and the default model.
    fn models_fish(&self, cx: &mut Context<Self>) -> Div {
        let s = &self.studio;
        let chips: Vec<_> = FISH_MODELS.iter().map(|m| {
            let pick = (*m).to_owned();
            option(format!("fish-model-{m}").into(), (*m).to_owned(), s.fish_model == *m, tokens::LILAC)
                .flex_1().min_w(px(145.)).child(ui::icon("music", 16., rgb(tokens::LILAC)))
                .child(div().flex_1().text_size(px(13.)).child((*m).to_owned())).child(ui::selection_mark(s.fish_model == *m))
                .on_click(cx.listener(move |app, _: &ClickEvent, _, cx| {
                    app.studio_command("fish.set_model", json!({ "model": pick }), "Save the Fish model", None, cx);
                }))
        }).collect();
        div().flex().flex_col().gap_3().px_4()
            .child(caption("Default model · saved on selection"))
            .child(div().flex().flex_wrap().gap_2().children(chips))
            .child(self.fish_credentials(cx))
    }

    fn fish_credentials(&self, cx: &mut Context<Self>) -> Div {
        let s = &self.studio;
        let card = div().flex().flex_col().gap_3().p_3().rounded(px(14.)).border_1()
            .border_color(hex_a(if s.fish_has_key { tokens::MINT } else { tokens::LILAC }, 0x40))
            .bg(hex_a(tokens::TEXT, 0x06));
        if !show_key_field(s.fish_has_key, s.changing_fish_key) {
            return card.child(div().flex().flex_wrap().items_center().gap_3()
                .child(ui::icon_tile("circle-check", 34., tokens::MINT))
                .child(div().flex_1().min_w(px(145.)).flex().flex_col().gap_1()
                    .child(div().text_size(px(14.)).font_weight(FontWeight::SEMIBOLD).child("Fish Audio configured"))
                    .child(div().text_size(px(12.)).text_color(muted(0.72)).child("API key saved privately")))
                .child(button("fish-key-change", "Change key", false)
                    .child(ui::icon("pencil", 14., rgb(tokens::ACCENT)))
                    .on_click(cx.listener(|app, _, window, cx| {
                        app.studio.changing_fish_key = true;
                        window.focus(&app.studio.fish_focus, cx);
                        cx.notify();
                    }))));
        }
        let typed = !s.fish_key.trim().is_empty();
        let label = if s.fish_has_key { "New API key" } else { "API key" };
        card.child(self.studio_field(Field::FishKey, "fish-key".into(), label, &masked(&s.fish_key), "Paste the Fish Audio API key", false, cx))
            .child(div().text_size(px(12.)).text_color(muted(0.7))
                .child("Fish Audio bills voiceovers separately. Your saved key is never displayed."))
            .child(div().flex().items_center().flex_wrap().gap_2()
                .child(button("fish-key-save", if s.fish_has_key { "Replace key" } else { "Save key" }, true)
                    .opacity(if typed { 1. } else { 0.5 }).on_click(cx.listener(|app, _, _, cx| {
                        let key = std::mem::take(&mut app.studio.fish_key);
                        if key.trim().is_empty() { return; }
                        app.studio_command("fish.set_key", json!({ "key": key.trim() }), "Save the Fish key", None, cx);
                    })))
                .children(s.fish_has_key.then(|| button("fish-key-cancel", "Cancel", false)
                    .on_click(cx.listener(|app, _, _, cx| {
                        app.studio.close_fish_editor();
                        cx.notify();
                    }))))
                .children(s.fish_has_key.then(|| button("fish-key-clear", "Clear key", false)
                    .on_click(cx.listener(|app, _, _, cx| {
                        app.studio.fish_key.clear();
                        app.studio_command("fish.clear_key", json!({}), "Clear the Fish key", None, cx);
                    })))))
    }

    fn models_charts(&self, cx: &mut Context<Self>) -> Div {
        let s = &self.studio;
        let period = |id: &'static str, label: &'static str, days: i64, cx: &mut Context<Self>| {
            option(id.into(), label.to_owned(), s.usage_days == days, tokens::ACCENT).child(label).on_click(cx.listener(move |app, _: &ClickEvent, _, cx| {
                app.studio.usage_days = days;
                app.studio_reload(cx);
            }))
        };
        let totals = provider_totals(&s.usage);
        let cards: Vec<_> = totals.iter().map(|t| {
            let hue = provider_hue(&t.provider);
            div().flex().flex_col().flex_1().min_w(px(185.)).gap_2().p_4().rounded(px(18.)).border_1()
                .border_color(hex_a(hue, 0x52)).bg(ui::wash(0x261e2a, tokens::SURFACE))
                .hover(move |d| d.border_color(rgb(hue)).shadow(vec![ui::glow_shadow(hue, 0.12, 22.)]))
                .child(div().flex().items_center().gap(px(6.0)).child(logo(&t.provider, 24.)).child(div().text_size(px(12.5)).font_weight(FontWeight::SEMIBOLD).child(brand(&t.provider).to_owned())))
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
                col = col.child(div().w_full().h(px(bar_height(*tokens_n, max, CHART_H))).rounded(px(5.)).bg(rgb(provider_hue(provider))).hover(|d| d.opacity(0.7)));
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
            div().flex().items_center().flex_wrap().gap(px(10.0))
                .child(logo(&u.provider, 18.)).child(mono(format!("{}/{}", u.provider, u.model)).max_w(px(250.0)).min_w_0().truncate().text_size(px(12.5)))
                .child(div().flex_1().h(px(10.0)).rounded_full().bg(hex_a(tokens::TEXT, 0x10)).child(div().h_full().w(gpui::relative(frac.max(0.01))).rounded_full().bg(rgb(provider_hue(&u.provider)))))
                .child(div().w(px(150.0)).flex_none().text_size(px(12.0)).text_color(muted(0.7)).child(format!("{} · {}", fmt_tokens(n), fmt_cost(u.cost_usd))))
        }).collect();

        div().flex().flex_col().gap(px(10.0))
            .child(div().flex().items_center().gap(px(8.0)).px(px(10.0)).child(caption("Usage by provider")).child(period("usage-7", "7 days", 7, cx)).child(period("usage-30", "30 days", 30, cx)))
            .child(div().flex().flex_wrap().gap(px(10.0)).children(cards))
            .children(totals.is_empty().then(|| div().px(px(10.0)).text_size(px(12.5)).text_color(muted(0.6)).child("No model calls in this period. Test a connection or analyse a template to see consumption.")))
            .child(ui::panel().flex().flex_col().gap(px(8.0)).p(px(12.0))
                .child(div().flex().items_center().flex_wrap().gap(px(10.0)).child(div().text_size(px(13.0)).font_weight(FontWeight::SEMIBOLD).child("Daily tokens · 14 days"))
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
    fn saved_audio_key_stays_hidden_until_change_is_requested() {
        assert!(!show_key_field(true, false));
        assert!(show_key_field(true, true));
        assert!(show_key_field(false, false));
    }

    #[test]
    fn roles_have_distinct_task_icons_and_models_have_readable_versions() {
        use gpui::AssetSource;
        let icons = ["template_analyst", "variant_writer", "planner", "photos-creator", "voice"].map(role_icon);
        for (i, icon) in icons.iter().enumerate() {
            assert!(!icons[..i].contains(icon));
            assert!(crate::assets::Assets.load(&format!("icons/{icon}.svg")).unwrap().is_some());
        }
        assert_eq!(model_label("claude", "claude-sonnet-5-5"), "Sonnet 5.5");
        assert_eq!(model_label("claude", "claude-opus-5-6"), "Opus 5.6");
        assert_eq!(model_label("claude", "haiku"), "Haiku · Auto");
        assert_eq!(model_label("opencode", "vendor/model-5-5"), "vendor/model-5-5");
        assert_eq!(model_label("codex", "gpt-6.1-sol"), "gpt-6.1-sol");
        assert_eq!(provider_missing("codex", false), Some("The codex CLI was not found on PATH."));
    }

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
