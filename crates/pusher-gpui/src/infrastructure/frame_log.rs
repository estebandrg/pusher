//! Opt-in diagnostics for UI-thread stalls: `PUSHER_FRAME_LOG=1`.
//!
//! Two probes write to stderr, only when the variable is set:
//! * every `render` that takes longer than `SLOW` is logged with the page name;
//! * a heartbeat on the foreground executor logs whenever the main thread was
//!   unavailable for longer than `SLOW` (render, paint, SVG rasterization, IO).

use std::time::{Duration, Instant};

pub const SLOW: Duration = Duration::from_millis(50);
const BEAT: Duration = Duration::from_millis(16);

pub fn enabled() -> bool {
    std::env::var("PUSHER_FRAME_LOG").is_ok_and(|v| v == "1" || v == "2")
}

/// How far past its deadline a wake-up arrived, when that is worth reporting.
pub fn stall(expected: Duration, actual: Duration) -> Option<Duration> {
    let late = actual.checked_sub(expected)?;
    (late > SLOW).then_some(late)
}

/// Logs on drop if the render that created it ran past `SLOW`.
pub struct RenderTimer(Option<(&'static str, Instant)>);

impl RenderTimer {
    pub fn start(page: &'static str) -> Self {
        Self(enabled().then(|| (page, Instant::now())))
    }
}

impl Drop for RenderTimer {
    fn drop(&mut self) {
        if let Some((page, at)) = self.0 {
            let took = at.elapsed();
            if took > SLOW {
                eprintln!("[frame] render {page}: {} ms (element tree only; paint shows as 'blocked')", took.as_millis());
            }
        }
    }
}

/// Start the heartbeat; `label` names what the user was looking at.
pub fn watch<T: 'static>(cx: &mut gpui::Context<T>, label: impl Fn(&T) -> String + 'static) {
    if !enabled() {
        return;
    }
    cx.spawn(async move |this, cx| {
        loop {
            let started = Instant::now();
            cx.background_executor().timer(BEAT).await;
            if let Some(late) = stall(BEAT, started.elapsed()) {
                let page = this.read_with(cx, |app, _| label(app)).unwrap_or_default();
                eprintln!("[frame] main thread blocked {} ms (page {page})", late.as_millis());
            }
        }
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_wake_up_far_past_its_deadline_is_a_stall() {
        let beat = Duration::from_millis(16);
        assert_eq!(stall(beat, Duration::from_millis(20)), None);
        assert_eq!(stall(beat, Duration::from_millis(66)), None, "exactly the threshold is fine");
        assert_eq!(stall(beat, Duration::from_millis(266)), Some(Duration::from_millis(250)));
        assert_eq!(stall(beat, Duration::from_millis(1)), None, "early wake-ups are not stalls");
    }
}

/// `PUSHER_TOUR_MS=<n>`: open each rail page in turn, `n` ms apart, so a
/// first visit can be timed without a pointer. Diagnostics only.
pub fn tour_interval() -> Option<Duration> {
    let ms: u64 = std::env::var("PUSHER_TOUR_MS").ok()?.parse().ok()?;
    (ms > 0).then(|| Duration::from_millis(ms))
}

/// gpui asks the asset source for an SVG each time it rasterizes a new size,
/// so with `PUSHER_FRAME_LOG=2` the gaps between these lines are raster costs.
pub fn asset_loaded(path: &str) {
    static LOG: std::sync::OnceLock<Option<Instant>> = std::sync::OnceLock::new();
    let start = LOG.get_or_init(|| std::env::var("PUSHER_FRAME_LOG").is_ok_and(|v| v == "2").then(Instant::now));
    if let Some(start) = start {
        eprintln!("[asset] {:>6} ms {path}", start.elapsed().as_millis());
    }
}
