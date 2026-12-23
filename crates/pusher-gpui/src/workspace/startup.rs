use crate::*;

impl PusherApp {
    pub(crate) fn new(cx: &mut Context<Self>) -> Self {
        let client = DaemonClient::from_env();
        let active = workspaces::Space::restore(&client);
        Self::in_space(active, true, cx)
    }

    pub(crate) fn in_space(active: workspaces::Space, startup: bool, cx: &mut Context<Self>) -> Self {
        let client = DaemonClient::from_env().for_workspace(active.id, active.root.clone());
        let library = client.root.join("media");
        let now = Instant::now();
        // The history is read in the background (it grows without bound); until it
        // arrives the chat shows the greeting and `submit` waits.
        let history_path = client.local_dir().join("ui-sessions.json");
        let store = Store::loading(history_path.clone());
        let current = 0;
        let messages = vec![Message {
            from_user: false,
            text: GREETING.into(),
            born: now.checked_sub(Duration::from_secs(1)).unwrap_or(now),
            card: None,
            parsed: Default::default(),
        }];
        let appearance_path = client.data_dir().join("appearance.conf");
        let appearance_failed = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let appearance_saver = {
            let (path, failed) = (appearance_path.clone(), appearance_failed.clone());
            persist::Saver::new(Duration::from_millis(200), Duration::from_secs(1), move |settings: appearance::Appearance| {
                failed.store(settings.save(&path).is_err(), std::sync::atomic::Ordering::Relaxed);
            })
        };
        let channel_schedule = channel_schedule::ChannelSchedule::new(cx);
        let decisions = decisions::Decisions::new(cx, &client);
        let studio = studio::Studio::new(cx);
        let overview = calendar_page::Overview::new(cx);
        let mut app = Self {
            spaces: workspaces::Switcher::new(active, cx),
            page: Page::Chat,
            page_since: now,
            first_frame: true,
            activation_watched: false,
            nav: Tween::new(0.0, now, Duration::from_millis(340)),
            tweens: HashMap::new(),
            messages,
            typing: false,
            input: Default::default(),
            input_focus: cx.focus_handle().tab_stop(true),
            drafts: HashMap::new(),
            rename: None,
            confirm_delete: None,
            rename_focus: cx.focus_handle(),
            recent: Vec::new(),
            metrics: metrics::Dashboard::new(),
            recent_generation: 0,
            search: chat_search::SearchQuery::default(),
            search_focus: cx.focus_handle().tab_stop(true),

            appearance: appearance::Appearance::load(&appearance_path),
            appearance_path,
            applied_background: None,
            settings_open: std::env::var("PUSHER_START_PAGE").as_deref() == Ok("settings"),
            settings_gear_focus: cx.focus_handle().tab_stop(true),
            settings_close_focus: cx.focus_handle().tab_stop(true),
            appearance_save_failed: appearance_failed,
            appearance_saver,
            channel_schedule,
            decisions,
            studio,
            overview,
            chat_plans: HashMap::new(),
            chat_agent: chat_agent::AgentState::load(&client.local_dir()),

            chat_scroll: ScrollHandle::new(),
            draft_scroll: ScrollHandle::new(),
            search_scroll: ScrollHandle::new(),
            client,
            daemon_online: false,
            refreshed_at: now,
            job: None,
            job_busy: false,
            job_bar: Tween::new(0.0, now, Duration::from_millis(600)),
            sample_project: sample_project(),
            store,
            current,
            notices: Vec::new(),
            notif_open: false,
            compact_sidebar: false,

            widths: Widths::default(),
            splitter_press_x: 0.0,
            media: drawer::MediaDrawer::new(library, cx),
            mention: Default::default(),
        };

        app.refresh_media(cx);
        // Only the initial window starts the service. Replacing a workspace
        // reattaches to it without launching another process.
        let ping_client = app.client.clone();
        cx.spawn(async move |this, cx| {
            let mut launch = startup;
            loop {
                let client = ping_client.clone();
                let first = std::mem::take(&mut launch);
                let result = cx.background_executor().spawn(async move {
                    if first {
                        daemon_launch::ensure_running(
                            || client.ping(),
                            || daemon_launch::start(&client.data_dir()),
                        ).map(|_| true)
                    } else {
                        Ok(client.ping())
                    }
                }).await;
                if this.update(cx, |app, cx| {
                    let online = match result {
                        Ok(online) => online,
                        Err(reason) => {
                            app.push_notice("triangle-alert", tokens::PEACH, "Could not start the local service", reason);
                            cx.notify();
                            false
                        }
                    };
                    if app.daemon_online != online {
                        app.daemon_online = online;
                        if online {
                            app.studio_page_opened(app.page, cx);
                            app.overview_page_opened(app.page, cx);
                            app.refresh_metrics(cx);
                            if app.spaces.open { app.load_spaces(None, cx); }
                        }
                        cx.notify();
                    }
                }).is_err() {
                    break;
                }
                cx.background_executor().timer(Duration::from_secs(4)).await;
            }
        }).detach();

        // The "refreshed Xm ago" label only changes once a minute.
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(30)).await;
                if this.update(cx, |_app, cx| cx.notify()).is_err() {
                    break;
                }
            }
        })
        .detach();

        app.decisions_count_queue(cx);
        Self::start_decisions_tick(cx);
        if let Some(every) = frame_log::tour_interval() {
            cx.spawn(async move |this, cx| {
                for page in RAIL.into_iter().chain([Page::Chat]) {
                    cx.background_executor().timer(every).await;
                    eprintln!("[tour] opening {}", page.label());
                    if this.update(cx, |app, cx| app.go(page, cx)).is_err() {
                        break;
                    }
                }
            })
            .detach();
        }
        frame_log::watch(cx, |app: &PusherApp| app.page.label().to_owned());
        // For checking a page without clicking: PUSHER_START_PAGE=flow|models|decisions|calendar|posts|accounts|metrics.
        let start = match std::env::var("PUSHER_START_PAGE").ok().as_deref() {
            Some("flow") => Some(Page::Studio),
            Some("models") => Some(Page::Models),
            Some("decisions") => Some(Page::Decisions),
            Some("calendar") => Some(Page::Calendar),
            Some("posts") => Some(Page::Posts),
            Some("metrics") => Some(Page::Metrics),
            Some("accounts") => Some(Page::Accounts),
            Some("workspace") => Some(Page::Models),
            _ => None,
        };
        if let Some(page) = start {
            app.go(page, cx);
        }
        Self::studio_demo_switch(cx);
        Self::start_board_tick(cx);
        Self::studio_demo_open(cx);
        Self::start_thumb_tick(cx);
        Self::start_overview_tick(cx);
        cx.spawn(async move |this, cx| {
            let sessions = cx.background_executor().spawn(async move { Store::read(&history_path) }).await;
            let _ = this.update(cx, |app, cx| app.history_loaded(sessions, cx));
        })
        .detach();
        if std::env::var_os("PUSHER_OPEN_MEDIA").is_some() {
            app.toggle_media(cx);
        }
        app.notices.shrink_to_fit();
        app
    }
}
