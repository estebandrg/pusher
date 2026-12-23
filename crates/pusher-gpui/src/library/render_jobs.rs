use crate::*;

impl PusherApp {
    pub(crate) fn set_job(&mut self, id: Option<i64>, state: &str, detail: String, now: Instant) {
        let frac = match state {
            "sending" => 0.06,
            "queued" => 0.12,
            "rendering" => 0.62,
            "ready" => 1.0,
            _ => 0.0,
        };
        self.job_bar.retarget(frac, now);
        let was = self.job.as_ref().map(|j| j.state.to_string());
        if was.as_deref() != Some(state) {
            match state {
                "ready" => self.push_notice("circle-check", tokens::MINT, "Render finished", detail.clone()),
                "failed" => self.push_notice("circle-x", tokens::ACCENT_STRONG, "Render failed", detail.clone()),
                "queued" => self.push_notice("clapperboard", tokens::SKY_BLUE, "Render queued", detail.clone()),
                _ => {}
            }
        }
        self.job = Some(Job {
            id,
            state: SharedString::from(state.to_owned()),
            detail: detail.into(),
        });
    }

    pub(crate) fn queue_selected(&mut self, cx: &mut Context<Self>) {
        if !self.daemon_online || self.media.selected.is_empty() {
            return;
        }
        self.start_render(Some((self.media.library(), self.media.selected.clone())), cx);
    }

    pub(crate) fn start_render(&mut self, selection: Option<(PathBuf, Vec<PathBuf>)>, cx: &mut Context<Self>) {
        if self.job_busy {
            return;
        }
        self.job_busy = true;
        self.set_job(None, "sending", "sending to pusherd…".into(), Instant::now());
        cx.notify();

        let client = self.client.clone();
        let sample = self.sample_project.clone();
        let is_media = selection.is_some();
        cx.spawn(async move |this, cx| {
            let c = client.clone();
            let result = cx.background_executor().spawn(async move {
                let ts = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
                let (project, out_dir, name) = match selection {
                    Some((library, paths)) => {
                        let project = media::prepare(&library, &paths).map_err(|e| format!("prepare media: {e}"))?;
                        // Keep in-progress or failed renderer output out of the library.
                        (project, c.root.join("renders"), format!("ui-media-{}.mp4", ts.as_nanos()))
                    }
                    None => {
                        let project = sample.ok_or("nothing to render")?;
                        (PathBuf::from(project), c.root.join("renders"), format!("ui-sample-{}.mp4", ts.as_secs()))
                    }
                };
                std::fs::create_dir_all(&out_dir).map_err(|e| format!("renders dir: {e}"))?;
                let paths = RenderPaths::new(project, out_dir, name, is_media)
                    .map_err(|e| format!("render paths: {e}"))?;
                let reply = c.enqueue(paths.project.to_str().unwrap(), paths.output.to_str().unwrap())?;
                Ok::<_, String>((reply, paths))
            }).await;

            let (result, paths) = match result {
                Ok((reply, paths)) => (Ok(reply), Some(paths)),
                Err(e) => (Err(e), None),
            };
            let queued = match result {
                Err(e) => Err(e),
                Ok(reply) if reply.starts_with("ok ") => reply[3..]
                    .trim()
                    .parse::<i64>()
                    .map_err(|_| format!("bad reply: {reply}")),
                Ok(reply) => Err(reply),
            };
            let job_id = queued.as_ref().ok().copied();
            let _ = this.update(cx, |app, cx| {
                let now = Instant::now();
                match &queued {
                    Ok(id) => app.set_job(Some(*id), "queued", format!("queued as job {id}"), now),
                    Err(e) => {
                        app.set_job(None, "failed", format!("error: {e}"), now);
                        app.job_busy = false;
                    }
                }
                cx.notify();
            });

            let Some(id) = job_id else {
                if let Some(paths) = paths { paths.cleanup(); }
                return;
            };
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(1500))
                    .await;
                let c = client.clone();
                let st = cx
                    .background_executor()
                    .spawn(async move { c.status(id) })
                    .await;
                let text = match st {
                    Ok(s) => s,
                    Err(e) => format!("error: {e}"),
                };
                let state = text.split_whitespace().next().unwrap_or("").trim_end_matches(':').to_string();
                let terminal = state == "ready"
                    || state == "unknown"
                    || state == "failed"
                    || state == "error";
                let library_result = if is_media && state == "ready" {
                    let library = this.read_with(cx, |app, _| app.media.library()).ok();
                    let output = paths.as_ref().map(|p| p.actual_output.clone());
                    match (library, output) {
                        (Some(library), Some(output)) => Some(cx.background_executor()
                            .spawn(async move { media::import(&library, &output) }).await),
                        _ => None,
                    }
                } else { None };
                if matches!(state.as_str(), "ready" | "failed" | "unknown") {
                    if let Some(paths) = paths.as_ref() { paths.cleanup(); }
                }
                let alive = this
                    .update(cx, |app, cx| {
                        let shown = match state.as_str() {
                            "unknown" | "error" | "failed" => "failed",
                            other => other,
                        };
                        let detail = match &library_result {
                            Some(Ok(path)) => format!("job {id} · ready · {}", path.display()),
                            Some(Err(e)) => format!("job {id} · ready · could not add render to library: {e}"),
                            None => format!("job {id} · {text}"),
                        };
                        app.set_job(Some(id), shown, detail, Instant::now());
                        if matches!(library_result, Some(Ok(_))) {
                            app.refresh_media(cx);
                        }
                        if terminal {
                            app.job_busy = false;
                        }
                        cx.notify();
                    })
                    .is_ok();
                if !alive || terminal {
                    break;
                }
            }
        })
        .detach();
    }
}
