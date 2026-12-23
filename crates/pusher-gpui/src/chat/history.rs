use crate::*;

impl PusherApp {
    // --- real state: chats, files, notices ------------------------------------

    pub(crate) fn load_messages(store: &Store, id: u64, now: Instant) -> Vec<Message> {
        let born = now.checked_sub(Duration::from_secs(1)).unwrap_or(now);
        store
            .get(id)
            .map(|s| {
                s.messages
                    .iter()
                    .map(|m| Message {
                        from_user: m.from_user,
                        text: m.text.clone().into(),
                        born,
                        card: m.card.clone(),
                        parsed: Default::default(),
                    })
                    .collect()
            })
            .unwrap_or_default()
    }

    /// The saved chats arrived: open the newest one, or start the first.
    pub(crate) fn history_loaded(&mut self, sessions: Vec<store::ChatSession>, cx: &mut Context<Self>) {
        self.store.finish_load(sessions);
        let id = self
            .store
            .ordered_ids()
            .first()
            .copied()
            .unwrap_or_else(|| self.store.create(GREETING, now_secs()));
        self.current = id;
        self.messages = Self::load_messages(&self.store, id, Instant::now());
        if self.page == Page::Chat && self.fresh_stage() {
            // Reading saved sessions must not consume the opening phrase.
            self.page_since = Instant::now();
        }
        self.chat_scroll.scroll_to_bottom();
        self.agent_resume(cx);
        cx.notify();
    }

    pub(crate) fn select_session(&mut self, id: u64, cx: &mut Context<Self>) {
        if self.current != id {
            let (next, media) = self.drafts.remove(&id).unwrap_or_default();
            let previous = std::mem::replace(&mut self.input, next);
            let attached = std::mem::replace(&mut self.media.selected, media);
            if !previous.text.is_empty() || !attached.is_empty() {
                self.drafts.insert(self.current, (previous, attached));
            }
            self.mention = Default::default();
            self.reveal_caret();
        }
        self.compact_sidebar = false;
        self.current = id;
        self.messages = Self::load_messages(&self.store, id, Instant::now());
        self.chat_scroll.scroll_to_bottom();
        self.agent_resume(cx);
        self.go(Page::Chat, cx);
        cx.notify();
    }

    pub(crate) fn new_session(&mut self, cx: &mut Context<Self>) {
        if self.store.is_loading() {
            return;
        }
        self.rename = None;
        self.search.clear();
        let id = self.store.create(GREETING, now_secs());
        self.select_session(id, cx);
    }

    pub(crate) fn delete_session(&mut self, id: u64, cx: &mut Context<Self>) {
        self.store.delete(id);
        if self.current == id {
            self.input = Default::default();
            match self.store.ordered_ids().first().copied() {
                Some(next) => self.select_session(next, cx),
                None => self.new_session(cx),
            }
        }
        self.drafts.remove(&id);
        cx.notify();
    }
}
