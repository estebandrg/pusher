use crate::*;

impl PusherApp {
    // --- tweens -------------------------------------------------------------

    pub(crate) fn set_tween(&mut self, id: &str, target: f32, now: Instant) {
        self.tweens
            .entry(SharedString::from(id.to_owned()))
            .or_insert_with(|| Tween::new(0.0, now, Duration::from_millis(HOVER_MS)))
            .retarget(target, now);
    }

    pub(crate) fn mix(&self, id: &str, now: Instant) -> f32 {
        self.tweens.get(id).map_or(0.0, |t| t.value(now))
    }

    pub(crate) fn motion_active(&self, now: Instant) -> bool {
        let page_busy = now.saturating_duration_since(self.page_since)
            < Duration::from_millis(PAGE_ANIM_MS);
        let msg_busy = self
            .messages
            .iter()
            .any(|m| now < m.born + Duration::from_millis(420));
        page_busy
            || msg_busy
            || self.nav.active(now)
            || self.job_bar.active(now)
            || self.tweens.values().any(|t| t.active(now))
    }

    // --- actions ------------------------------------------------------------

    pub(crate) fn go(&mut self, page: Page, cx: &mut Context<Self>) {
        if self.settings_open {
            self.settings_open = false;
            cx.notify();
        }
        if self.notif_open {
            self.notif_open = false;
            cx.notify();
        }
        // Explicit Chat opens also restart the entrance when Chat was already active.
        if self.page == page && page != Page::Chat {
            return;
        }
        let now = Instant::now();
        self.page = page;
        self.page_since = now;
        if let Some(i) = page.rail_index() {
            self.nav.retarget(i as f32, now);
        }
        self.decisions_page_opened(page, cx);
        if matches!(page, Page::Metrics | Page::Accounts) {
            if page == Page::Accounts { self.metrics.slot = None; }
            self.refresh_metrics(cx);
        }
        self.studio_page_opened(page, cx);
        self.overview_page_opened(page, cx);
        cx.notify();
    }
}
