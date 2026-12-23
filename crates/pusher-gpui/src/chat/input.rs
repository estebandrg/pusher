use crate::*;

fn should_send(enter_to_send:bool, shift:bool, accelerator:bool)->bool {
    !shift && (enter_to_send || accelerator)
}

impl PusherApp {
    pub(crate) fn submit(&mut self, cx: &mut Context<Self>) {
        let text = self.input.text.trim().to_string();
        if self.store.is_loading() || self.typing || (text.is_empty() && self.media.selected.is_empty()) {
            return;
        }
        // The files go to the agent as attachments; the transcript only names them.
        let media = self.media.selected.clone();
        let shown = if media.is_empty() {
            text.clone()
        } else {
            let names = format!("Attached:\n{}", self.media.references());
            if text.is_empty() { names } else { format!("{text}\n\n{names}") }
        };
        let text = if text.is_empty() { "Use the attached media.".to_owned() } else { text };
        let accounts = self.input.accounts();
        self.mention = Default::default();
        let sid = self.current;
        self.store.push(sid, true, &shown, now_secs());
        self.messages.push(Message {
            from_user: true,
            text: shown.into(),
            born: Instant::now(),
            card: None,
            parsed: Default::default(),
        });
        self.input = Default::default();
        self.typing = true;
        self.chat_scroll.scroll_to_bottom();
        cx.notify();

        self.agent_submit_media(sid, text, media, accounts, cx);
    }

    pub(crate) fn is_paste(key: &gpui::Keystroke) -> bool {
        key.key == "v"
            && (key.modifiers.control || key.modifiers.platform)
            && !key.modifiers.alt
            && !key.modifiers.shift
    }

    /// The open `@` popup: the token being typed and what it suggests.
    pub(crate) fn mention_popup(&self) -> Option<(mentions::Token, Vec<mentions::Suggestion>)> {
        let token = self.input.token()?;
        if self.mention.dismissed.as_deref() == Some(token.text.as_str()) {
            return None;
        }
        let list = mentions::suggest(&token.text, &self.media.library(), &self.mention.media, &self.mention.accounts);
        (!list.is_empty()).then_some((token, list))
    }

    /// Put a suggestion in the draft; media joins the attachments, an account the mentions.
    pub(crate) fn mention_pick(&mut self, token: &mentions::Token, pick: mentions::Pick, cx: &mut Context<Self>) {
        if matches!(pick, mentions::Pick::Folder) && self.mention.media.is_empty() {
            if !self.media.open { self.toggle_media(cx); }
            self.mention.dismissed = Some(token.text.clone());
            cx.notify();
            return;
        }
        self.input.pick(token, pick, &mut self.media.selected);
        self.mention.selected = 0;
        self.reveal_caret();
        cx.notify();
    }

    pub(crate) fn append_chat_context(&mut self, context: &str) {
        self.input.append_context(context);
        self.reveal_caret();
    }

    pub(crate) fn detach_chat_media(&mut self, path: &std::path::Path) {
        self.input.detach(path, &mut self.media.selected);
        self.reveal_caret();
    }

    pub(crate) fn reveal_caret(&self) {
        self.input.reveal(&self.draft_scroll);
    }

    /// Read the library and the connected accounts off the UI thread when a token opens.
    pub(crate) fn mention_load(&mut self, cx: &mut Context<Self>) {
        if self.mention.fetched || self.input.token().is_none() {
            return;
        }
        self.mention.fetched = true;
        let (client, library) = (self.client.clone(), self.media.library());
        cx.spawn(async move |this, cx| {
            let (media, accounts) = cx
                .background_executor()
                .spawn(async move {
                    let media = media::list(&library).unwrap_or_default();
                    let accounts = client
                        .call("account.list", &serde_json::json!({}), Duration::from_secs(5))
                        .map(|v| flow_model::parse_accounts(&v))
                        .unwrap_or_default()
                        .into_iter()
                        .filter(|a| a.auth_state == "linked")
                        .map(|a| mentions::Account { id: a.id, handle: a.handle, network: a.network })
                        .collect::<Vec<_>>();
                    (media, accounts)
                })
                .await;
            let _ = this.update(cx, |app, cx| {
                app.mention.media = media;
                app.mention.accounts = accounts;
                cx.notify();
            });
        })
        .detach();
    }

    /// Keys while the popup is open; `true` when one was used.
    pub(crate) fn mention_key(&mut self, key: &gpui::Keystroke, cx: &mut Context<Self>) -> bool {
        let Some((token, list)) = self.mention_popup() else { return false };
        let last = list.len() - 1;
        let at = self.mention.selected.min(last);
        match key.key.as_str() {
            "up" => self.mention.selected = at.saturating_sub(1),
            "down" => self.mention.selected = (at + 1).min(last),
            "enter" if key.modifiers.shift => return false,
            "enter" | "tab" => self.mention_pick(&token, list[at].pick.clone(), cx),
            "escape" => self.mention.dismissed = Some(token.text),
            _ => return false,
        }
        true
    }

    pub(crate) fn on_input_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let key = &event.keystroke;
        if !(key.modifiers.control || key.modifiers.alt || key.modifiers.platform) && self.mention_key(key, cx) {
            window.prevent_default();
            cx.stop_propagation();
            cx.notify();
            return;
        }
        if Self::is_paste(key) {
            if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
                self.input.insert(&text);
            }
        } else {
            let accelerator = key.modifiers.control || key.modifiers.platform;
            if key.modifiers.alt || (accelerator && key.key != "enter") {
                return;
            }
            match key.key.as_str() {
                "enter" if should_send(self.settings.prefs.send_enter, key.modifiers.shift, accelerator) => self.submit(cx),
                "enter" => self.input.insert("\n"),
                "escape" if self.chat_agent.runs.contains_key(&self.current) => self.stop_chat(cx),
                key if self.input.edit(key, &mut self.media.selected) => {}
                "space" => self.input.insert(" "),
                "escape" => {} // Never treat Escape as discard.
                _ => match key.key_char.as_deref() {
                    Some(text) => self.input.insert(text),
                    None => return,
                },
            }
        }
        window.prevent_default();
        cx.stop_propagation();
        if key.key != "escape" {
            self.reveal_caret();
        }
        self.mention.selected = 0;
        match self.input.token() {
            Some(t) if self.mention.dismissed.as_deref() == Some(t.text.as_str()) => {}
            Some(_) => self.mention.dismissed = None,
            None => {
                self.mention.dismissed = None;
                self.mention.fetched = false;
            }
        }
        self.mention_load(cx);
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn send_shortcut_never_steals_shift_enter_or_plain_enter_in_multiline_mode() {
        assert!(should_send(true, false, false));
        assert!(!should_send(false, false, false));
        assert!(should_send(false, false, true));
        for pref in [true,false] {
            assert!(!should_send(pref,true,false));
            assert!(!should_send(pref,true,true));
        }
    }
}
