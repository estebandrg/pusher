//! Pure, GPUI-free logic: number formatting, easing, tweens, count-up,
//! sparkline geometry, calendar time mapping and animation phase helpers.

use std::time::{Duration, Instant};

/// "12480" -> "12.5K", "318900" -> "318.9K", "1250000" -> "1.3M".
pub fn compact(n: u64) -> String {
    if n >= 1_000_000 {
        format!("{:.1}M", n as f64 / 1_000_000.0)
    } else if n >= 10_000 {
        format!("{:.1}K", n as f64 / 1_000.0)
    } else if n >= 1_000 {
        format!("{:.2}K", n as f64 / 1_000.0)
    } else {
        n.to_string()
    }
}

/// Quartic ease-out, clamped to 0..=1.
pub fn ease_out(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    1.0 - (1.0 - t).powi(4)
}

/// Smooth in/out curve, clamped to 0..=1.
pub fn ease_in_out(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    if t < 0.5 {
        4.0 * t * t * t
    } else {
        1.0 - (-2.0 * t + 2.0).powi(3) / 2.0
    }
}

/// Progress 0..=1 of an animation that starts after `delay` and lasts `dur`.
pub fn progress(elapsed: Duration, delay: Duration, dur: Duration) -> f32 {
    if dur.is_zero() {
        return if elapsed >= delay { 1.0 } else { 0.0 };
    }
    let into = elapsed.saturating_sub(delay);
    (into.as_secs_f32() / dur.as_secs_f32()).clamp(0.0, 1.0)
}

/// Progress of the `index`-th item of a staggered entrance.
pub fn stagger(elapsed: Duration, index: usize, step_ms: u64, dur_ms: u64) -> f32 {
    progress(
        elapsed,
        Duration::from_millis(step_ms * index as u64),
        Duration::from_millis(dur_ms),
    )
}

/// Value shown by a counter that counts up from 0 to `target`, `t` in 0..=1.
pub fn count_up(target: u64, t: f32) -> u64 {
    (target as f64 * ease_out(t) as f64).round() as u64
}

/// Linear interpolation.
pub fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

/// A value that eases toward a target (hover mix, nav indicator, focus glow).
#[derive(Clone, Copy, Debug)]
pub struct Tween {
    from: f32,
    to: f32,
    since: Instant,
    dur: Duration,
}

impl Tween {
    pub fn new(value: f32, now: Instant, dur: Duration) -> Self {
        let _ = (value, now, dur);
        Self {
            from: value,
            to: value,
            since: now,
            dur,
        }
    }
    /// Current eased value.
    pub fn value(&self, now: Instant) -> f32 {
        if crate::ui::reduced_motion() { return self.to; }
        let elapsed = now.saturating_duration_since(self.since);
        if self.dur.is_zero() || elapsed >= self.dur {
            return self.to;
        }
        let t = elapsed.as_secs_f32() / self.dur.as_secs_f32();
        lerp(self.from, self.to, ease_in_out(t))
    }
    /// Retarget from the current value; no-op when the target is unchanged.
    pub fn retarget(&mut self, to: f32, now: Instant) {
        let _ = (to, now);
        if (to - self.to).abs() < f32::EPSILON {
            return;
        }
        self.from = self.value(now);
        self.to = to;
        self.since = now;
    }
    /// True while the value is still moving.
    pub fn active(&self, now: Instant) -> bool {
        let _ = now;
        self.from != self.to && now.saturating_duration_since(self.since) < self.dur
    }
}

/// Points (x, y) of a sparkline inside a `w` x `h` box with `pad` margin.
/// The largest value touches the top padding, the smallest the bottom.
pub fn sparkline_points(values: &[f32], w: f32, h: f32, pad: f32) -> Vec<(f32, f32)> {
    let n = values.len();
    if n == 0 {
        return Vec::new();
    }
    let min = values.iter().copied().fold(f32::INFINITY, f32::min);
    let max = values.iter().copied().fold(f32::NEG_INFINITY, f32::max);
    let span = max - min;
    let inner_w = w - 2.0 * pad;
    let inner_h = h - 2.0 * pad;
    values
        .iter()
        .enumerate()
        .map(|(i, v)| {
            let x = if n == 1 {
                w / 2.0
            } else {
                pad + inner_w * i as f32 / (n - 1) as f32
            };
            let y = if span <= f32::EPSILON {
                h / 2.0
            } else {
                h - pad - (v - min) / span * inner_h
            };
            (x, y)
        })
        .collect()
}

/// The first `frac` (0..=1) of a polyline measured by point count, with the
/// last segment cut by interpolation.
pub fn partial_points(points: &[(f32, f32)], frac: f32) -> Vec<(f32, f32)> {
    let n = points.len();
    if n < 2 || frac >= 1.0 {
        return points.to_vec();
    }
    if frac <= 0.0 {
        return points[..1].to_vec();
    }
    let pos = frac * (n - 1) as f32;
    let k = pos.floor() as usize;
    let rem = pos - k as f32;
    let mut out = points[..=k].to_vec();
    let (a, b) = (points[k], points[k + 1]);
    out.push((lerp(a.0, b.0, rem), lerp(a.1, b.1, rem)));
    out
}

/// Minutes since midnight from "HH:MM".
pub fn parse_hhmm(s: &str) -> Option<u32> {
    let (h, m) = s.trim().split_once(':')?;
    let (h, m) = (h.parse::<u32>().ok()?, m.parse::<u32>().ok()?);
    (h < 24 && m < 60).then_some(h * 60 + m)
}

/// Vertical offset of a time in a day grid that starts at `start_hour`.
pub fn time_to_y(minutes: u32, start_hour: u32, hour_h: f32) -> f32 {
    ((minutes as f32 / 60.0) - start_hour as f32).max(0.0) * hour_h
}

/// Vertical lift (0..=1) of dot `index` out of `count` of a bouncing-dots
/// loader at loop position `phase` (0..1). Dots are offset by a third of the loop.
pub fn bounce(phase: f32, index: usize, count: usize) -> f32 {
    let lag = index as f32 / count.max(1) as f32;
    let p = (phase - lag).rem_euclid(1.0);
    if p < 0.4 {
        (p / 0.4 * std::f32::consts::PI).sin()
    } else {
        0.0
    }
}

/// What the chat draft shows: the text, then (while focused) the caret as the last glyph so
/// it always follows the end of the text, with its byte range for coloring. Unfocused, a
/// trailing new line gets a zero-width space so the blank last line stays visible.
pub fn draft_with_caret(input: &str, focused: bool) -> (String, Option<std::ops::Range<usize>>) {
    if focused {
        let at = input.len();
        (format!("{input}|"), Some(at..at + 1))
    } else if input.ends_with('\n') {
        (format!("{input}\u{200b}"), None)
    } else {
        (input.to_string(), None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    #[test]
    fn compact_formats_thousands_and_millions() {
        assert_eq!(compact(0), "0");
        assert_eq!(compact(842), "842");
        assert_eq!(compact(3_210), "3.21K");
        assert_eq!(compact(12_480), "12.5K");
        assert_eq!(compact(318_900), "318.9K");
        assert_eq!(compact(1_260_000), "1.3M");
    }

    #[test]
    fn ease_out_is_clamped_monotone_and_front_loaded() {
        assert_eq!(ease_out(-1.0), 0.0);
        assert_eq!(ease_out(0.0), 0.0);
        assert_eq!(ease_out(1.0), 1.0);
        assert_eq!(ease_out(7.0), 1.0);
        assert!(ease_out(0.5) > 0.5, "ease-out covers most distance early");
        assert!(ease_out(0.3) < ease_out(0.6));
    }

    #[test]
    fn ease_in_out_hits_endpoints_and_midpoint() {
        assert_eq!(ease_in_out(0.0), 0.0);
        assert_eq!(ease_in_out(1.0), 1.0);
        assert!((ease_in_out(0.5) - 0.5).abs() < 1e-6);
        assert!(ease_in_out(0.25) < 0.25);
    }

    #[test]
    fn progress_respects_delay_and_duration() {
        assert_eq!(progress(ms(50), ms(100), ms(200)), 0.0);
        assert!((progress(ms(200), ms(100), ms(200)) - 0.5).abs() < 1e-6);
        assert_eq!(progress(ms(900), ms(100), ms(200)), 1.0);
        assert_eq!(progress(ms(10), ms(0), ms(0)), 1.0);
    }

    #[test]
    fn stagger_delays_each_item_and_last_finishes() {
        assert_eq!(stagger(ms(0), 0, 60, 300), 0.0);
        assert!(stagger(ms(150), 0, 60, 300) > stagger(ms(150), 2, 60, 300));
        assert_eq!(stagger(ms(60), 2, 60, 300), 0.0);
        assert_eq!(stagger(ms(3 * 60 + 300), 3, 60, 300), 1.0);
    }

    #[test]
    fn count_up_goes_from_zero_to_target_monotonically() {
        assert_eq!(count_up(12_480, 0.0), 0);
        assert_eq!(count_up(12_480, 1.0), 12_480);
        assert_eq!(count_up(12_480, 2.0), 12_480);
        let mid = count_up(12_480, 0.5);
        assert!(mid > 6_240 && mid < 12_480, "ease-out is past halfway: {mid}");
        assert!(count_up(1000, 0.2) <= count_up(1000, 0.4));
    }

    #[test]
    fn lerp_interpolates() {
        assert_eq!(lerp(2.0, 6.0, 0.0), 2.0);
        assert_eq!(lerp(2.0, 6.0, 0.5), 4.0);
        assert_eq!(lerp(2.0, 6.0, 1.0), 6.0);
    }

    #[test]
    fn tween_eases_toward_target_and_settles() {
        let t0 = Instant::now();
        let mut tw = Tween::new(0.0, t0, ms(200));
        assert_eq!(tw.value(t0), 0.0);
        assert!(!tw.active(t0));
        tw.retarget(1.0, t0);
        assert!(tw.active(t0 + ms(50)));
        let mid = tw.value(t0 + ms(100));
        assert!(mid > 0.0 && mid < 1.0);
        assert_eq!(tw.value(t0 + ms(400)), 1.0);
        assert!(!tw.active(t0 + ms(400)));
    }

    #[test]
    fn tween_retarget_starts_from_current_value_and_ignores_same_target() {
        let t0 = Instant::now();
        let mut tw = Tween::new(0.0, t0, ms(200));
        tw.retarget(1.0, t0);
        let at = t0 + ms(100);
        let v = tw.value(at);
        tw.retarget(0.0, at);
        assert!((tw.value(at) - v).abs() < 1e-6, "no jump on reversal");
        assert!(tw.value(at + ms(50)) < v);
        // same target again must not restart the animation
        let before = tw.value(at + ms(50));
        tw.retarget(0.0, at + ms(50));
        assert!((tw.value(at + ms(50)) - before).abs() < 1e-6);
    }

    #[test]
    fn sparkline_maps_extremes_to_padded_box() {
        let pts = sparkline_points(&[1.0, 3.0, 2.0], 100.0, 40.0, 4.0);
        assert_eq!(pts.len(), 3);
        assert_eq!(pts[0].0, 4.0);
        assert_eq!(pts[2].0, 96.0);
        assert_eq!(pts[1].1, 4.0, "max touches the top padding");
        assert_eq!(pts[0].1, 36.0, "min touches the bottom padding");
        assert!(pts[2].1 > pts[1].1 && pts[2].1 < pts[0].1);
    }

    #[test]
    fn sparkline_handles_flat_and_tiny_input() {
        assert!(sparkline_points(&[], 100.0, 40.0, 4.0).is_empty());
        let one = sparkline_points(&[5.0], 100.0, 40.0, 4.0);
        assert_eq!(one.len(), 1);
        let flat = sparkline_points(&[2.0, 2.0, 2.0], 100.0, 40.0, 4.0);
        assert!(flat.iter().all(|p| (p.1 - 20.0).abs() < 1e-4), "flat line is centered");
    }

    #[test]
    fn partial_points_cuts_polyline_by_fraction() {
        let pts = vec![(0.0, 0.0), (10.0, 10.0), (20.0, 0.0)];
        assert!(partial_points(&pts, 0.0).len() <= 1);
        assert_eq!(partial_points(&pts, 1.0), pts);
        let half = partial_points(&pts, 0.25);
        assert_eq!(half.len(), 2);
        assert_eq!(half[1], (5.0, 5.0));
        assert_eq!(partial_points(&pts, 0.75).last().copied(), Some((15.0, 5.0)));
    }

    #[test]
    fn parse_hhmm_accepts_valid_and_rejects_garbage() {
        assert_eq!(parse_hhmm("09:00"), Some(540));
        assert_eq!(parse_hhmm("18:30"), Some(18 * 60 + 30));
        assert_eq!(parse_hhmm("24:00"), None);
        assert_eq!(parse_hhmm("12:75"), None);
        assert_eq!(parse_hhmm("noon"), None);
    }

    #[test]
    fn time_to_y_maps_minutes_into_the_grid() {
        assert_eq!(time_to_y(8 * 60, 8, 40.0), 0.0);
        assert_eq!(time_to_y(9 * 60, 8, 40.0), 40.0);
        assert_eq!(time_to_y(12 * 60 + 30, 8, 40.0), 180.0);
        assert_eq!(time_to_y(7 * 60, 8, 40.0), 0.0, "earlier than the grid clamps to the top");
    }

    #[test]
    fn bounce_peaks_per_dot_and_rests_between() {
        assert_eq!(bounce(0.0, 0, 3), 0.0);
        let peak0 = (0..100)
            .map(|i| bounce(i as f32 / 100.0, 0, 3))
            .fold(0.0_f32, f32::max);
        assert!(peak0 > 0.95 && peak0 <= 1.0);
        // dot 1 lags dot 0: while dot 0 is mid-jump, dot 1 is still resting
        assert!(bounce(0.1, 0, 3) > bounce(0.1, 1, 3));
        for i in 0..100 {
            let v = bounce(i as f32 / 100.0, 2, 3);
            assert!((0.0..=1.0).contains(&v));
        }
    }

    #[test]
    fn the_draft_caret_sits_after_the_last_character_typed() {
        // Focused: the caret is the last thing drawn, after the text, on a new line after Shift+Enter.
        assert_eq!(draft_with_caret("hola", true), ("hola|".to_string(), Some(4..5)));
        assert_eq!(draft_with_caret("hola\n", true), ("hola\n|".to_string(), Some(5..6)));
        assert_eq!(draft_with_caret("ñandú", true), ("ñandú|".to_string(), Some(7..8)), "byte range, not chars");
        // Unfocused: only the text; a trailing new line keeps a visible blank line.
        assert_eq!(draft_with_caret("hola", false), ("hola".to_string(), None));
        assert_eq!(draft_with_caret("hola\n", false), ("hola\n\u{200b}".to_string(), None));
    }

}
