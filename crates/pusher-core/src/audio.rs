//! The audio of a video: voiceover, music that ducks under the voice, sound
//! effects and optional captions. Everything here is pure; `pusherd::compose`
//! turns a plan into HyperFrames markup and `pusherd::flow` fills it in.

use serde_json::Value;
use std::path::PathBuf;

/// HyperFrames accepts a gain up to +12 dB.
pub const MAX_VOLUME: f64 = 3.98;
pub const DEFAULT_MUSIC_VOLUME: f64 = 0.35;
pub const DEFAULT_DUCK_TO: f64 = 0.14;
/// The video keeps playing this long after the voice stops.
pub const VOICE_TAIL_SECS: f64 = 0.6;
/// Seconds the music takes to go down (or back up) around speech.
pub const DUCK_RAMP_SECS: f64 = 0.25;
/// Words closer than this belong to the same speech span (twice the ramp, so ramps never overlap).
pub const SPAN_JOIN_SECS: f64 = 0.5;
pub const CAPTION_MAX_WORDS: usize = 4;
/// Most words of a voiceover that captions are drawn for (each caption is a page element).
pub const MAX_CAPTION_WORDS: usize = 2000;
pub const CAPTION_MAX_CHARS: usize = 22;
/// A pause this long always starts a new caption.
pub const CAPTION_BREAK_SECS: f64 = 0.6;
/// Timings from a speech service may overshoot the file by a hair.
const WORD_SLACK_SECS: f64 = 0.05;
const CAPTION_LINGER_SECS: f64 = 0.15;
const MAX_LANE_POINTS: usize = 512;

#[derive(Debug, Clone, PartialEq)]
pub struct Word {
    pub text: String,
    pub start: f64,
    pub end: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Voice {
    pub file: PathBuf,
    pub words: Vec<Word>,
    pub duration: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Music {
    pub file: PathBuf,
    pub volume: f64,
    pub duck_to: f64,
}

impl Music {
    pub fn new(file: impl Into<PathBuf>) -> Self {
        Self { file: file.into(), volume: DEFAULT_MUSIC_VOLUME, duck_to: DEFAULT_DUCK_TO }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Sfx {
    pub file: PathBuf,
    /// Seconds from the start of the video.
    pub at: f64,
    pub volume: f64,
}

impl Sfx {
    pub fn new(file: impl Into<PathBuf>, at: f64) -> Self {
        Self { file: file.into(), at, volume: 1.0 }
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct AudioPlan {
    pub voice: Option<Voice>,
    pub music: Option<Music>,
    pub sfx: Vec<Sfx>,
    pub captions: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Caption {
    pub text: String,
    pub start: f64,
    pub end: f64,
}

/// Parse `<stem>.words.json` = `{"duration": s, "words": [{"text","start","end"}]}`.
pub fn parse_sidecar(json: &str) -> Result<(f64, Vec<Word>), String> {
    let bad = |m: String| Err(format!("Word timings: {m}"));
    let v: Value = match serde_json::from_str(json) {
        Ok(v) => v,
        Err(e) => return Err(format!("Word timings are not valid JSON ({e})")),
    };
    let Some(obj) = v.as_object() else { return bad("must be an object with `duration` and `words`".into()) };
    let duration = match obj.get("duration").and_then(Value::as_f64) {
        Some(d) if d.is_finite() && d > 0.0 => d,
        _ => return bad("`duration` must be a number of seconds above 0".into()),
    };
    let Some(items) = obj.get("words").and_then(Value::as_array) else { return bad("`words` must be a list".into()) };
    let mut words: Vec<Word> = Vec::with_capacity(items.len());
    for (i, item) in items.iter().enumerate() {
        let n = i + 1;
        let Some(text) = item.get("text").and_then(Value::as_str) else { return bad(format!("word {n} has no `text`")) };
        let num = |k: &str| item.get(k).and_then(Value::as_f64).filter(|x| x.is_finite());
        let Some(start) = num("start") else { return bad(format!("word {n} has no numeric `start`")) };
        let Some(end) = num("end") else { return bad(format!("word {n} has no numeric `end`")) };
        if start < 0.0 {
            return bad(format!("word {n} starts before 0"));
        }
        if end < start {
            return bad(format!("word {n} ends before it starts"));
        }
        if end > duration + WORD_SLACK_SECS {
            return bad(format!("word {n} ends after the voice (`duration` is {duration} s)"));
        }
        if words.last().is_some_and(|p| start < p.start) {
            return bad(format!("word {n} starts before word {i}"));
        }
        words.push(Word { text: text.to_owned(), start, end });
    }
    Ok((duration, words))
}

/// The video length: the template's, or the voice plus a short tail when that is longer.
pub fn composition_duration(template: f64, voice: Option<f64>) -> f64 {
    match voice {
        Some(v) => template.max(v + VOICE_TAIL_SECS),
        None => template,
    }
}

/// Merge words into `(start, end)` speech spans; pauses shorter than `join` stay inside one span.
pub fn speech_spans(words: &[Word], join: f64) -> Vec<(f64, f64)> {
    let mut spans: Vec<(f64, f64)> = Vec::new();
    for w in words.iter().filter(|w| !w.text.trim().is_empty()) {
        match spans.last_mut() {
            Some(last) if w.start - last.1 < join => last.1 = last.1.max(w.end),
            _ => spans.push((w.start, w.end)),
        }
    }
    spans
}

/// Music gain as a multiplier of the clip's own volume: `(t, v)` points, `t` in seconds from the
/// clip start (the music starts with the video). `ratio` is the level while speaking.
pub fn ducking_lane(spans: &[(f64, f64)], clip_duration: f64, ratio: f64, ramp: f64) -> Vec<(f64, f64)> {
    let mut lane: Vec<(f64, f64)> = Vec::new();
    let mut push = |t: f64, v: f64| {
        if t > clip_duration || lane.len() >= MAX_LANE_POINTS {
            return;
        }
        match lane.last_mut() {
            Some(last) if t <= last.0 + 1e-9 => last.1 = last.1.min(v),
            _ => lane.push((t, v)),
        }
    };
    for &(s, e) in spans.iter().filter(|s| s.0 < clip_duration) {
        push(0.0, 1.0);
        push((s - ramp).max(0.0), 1.0);
        push(s.max(0.0), ratio);
        push(e, ratio);
        push(e + ramp, 1.0);
    }
    lane
}

/// Words grouped into short lines timed by the voice.
pub fn caption_groups(words: &[Word]) -> Vec<Caption> {
    let mut caps: Vec<Caption> = Vec::new();
    let mut cur: Vec<&Word> = Vec::new();
    let flush = |cur: &mut Vec<&Word>, caps: &mut Vec<Caption>| {
        if let (Some(first), Some(last)) = (cur.first(), cur.last()) {
            let text = cur.iter().map(|w| w.text.trim()).collect::<Vec<_>>().join(" ");
            caps.push(Caption { text, start: first.start, end: last.end });
        }
        cur.clear();
    };
    for w in words.iter().filter(|w| !w.text.trim().is_empty()) {
        if let Some(prev) = cur.last() {
            let chars: usize = cur.iter().map(|w| w.text.trim().chars().count() + 1).sum::<usize>() + w.text.trim().chars().count();
            if cur.len() >= CAPTION_MAX_WORDS || chars > CAPTION_MAX_CHARS + 1 || w.start - prev.end >= CAPTION_BREAK_SECS {
                flush(&mut cur, &mut caps);
            }
        }
        cur.push(w);
    }
    flush(&mut cur, &mut caps);
    // A line lingers a moment after its last word, but never into the next one.
    for i in 0..caps.len() {
        let limit = caps.get(i + 1).map_or(f64::INFINITY, |n| n.start);
        let c = &mut caps[i];
        c.end = (c.end + CAPTION_LINGER_SECS).min(limit);
        if c.end <= c.start {
            c.end = c.start + 0.1;
        }
    }
    caps
}

/// Check a plan against the final video `duration`.
pub fn validate(plan: &AudioPlan, duration: f64) -> Result<(), String> {
    let level = |what: &str, v: f64| {
        if v.is_finite() && (0.0..=MAX_VOLUME).contains(&v) { Ok(()) } else { Err(format!("{what} must be between 0 and {MAX_VOLUME}")) }
    };
    if let Some(voice) = &plan.voice {
        if !(voice.duration.is_finite() && voice.duration > 0.0) {
            return Err("The voiceover has no duration.".into());
        }
        if voice.duration > duration + 1e-6 {
            return Err(format!("The voiceover is longer than the video ({} s > {} s).", voice.duration, duration));
        }
        for (i, w) in voice.words.iter().enumerate() {
            let ok = w.start.is_finite() && w.end.is_finite() && w.start >= 0.0 && w.end >= w.start && w.end <= voice.duration + WORD_SLACK_SECS;
            if !ok {
                return Err(format!("Word {} has times outside the voiceover (0 to {} s).", i + 1, voice.duration));
            }
        }
    }
    if plan.captions && !plan.voice.as_ref().is_some_and(|v| !v.words.is_empty()) {
        return Err("Captions need a voiceover with word timings.".into());
    }
    if let Some(n) = plan.voice.as_ref().map(|v| v.words.len()).filter(|n| plan.captions && *n > MAX_CAPTION_WORDS) {
        return Err(format!("Captions cover at most {MAX_CAPTION_WORDS} words, and this voiceover has {n}. Turn captions off or use a shorter script."));
    }
    if let Some(m) = &plan.music {
        level("Music volume", m.volume)?;
        level("Music duck level", m.duck_to)?;
    }
    for (i, s) in plan.sfx.iter().enumerate() {
        let n = i + 1;
        if !s.at.is_finite() {
            return Err(format!("Sound effect {n} has no valid start time."));
        }
        if s.at < 0.0 {
            return Err(format!("Sound effect {n} starts before 0."));
        }
        if s.at >= duration {
            return Err(format!("Sound effect {n} starts at {} s, after the video ends ({} s).", s.at, duration));
        }
        level(&format!("Sound effect {n} volume"), s.volume)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn w(text: &str, start: f64, end: f64) -> Word {
        Word { text: text.into(), start, end }
    }

    #[test]
    fn the_sidecar_is_parsed_and_every_defect_is_named() {
        let (d, words) = parse_sidecar(r#"{"duration":2.5,"words":[{"text":"Hola","start":0.1,"end":0.5},{"text":"mundo","start":0.6,"end":1.2}]}"#).unwrap();
        assert_eq!(d, 2.5);
        assert_eq!(words, [w("Hola", 0.1, 0.5), w("mundo", 0.6, 1.2)]);
        assert_eq!(parse_sidecar(r#"{"duration":1,"words":[]}"#).unwrap().1, []);
        for (bad, why) in [
            ("nope", "not valid JSON"),
            ("[]", "must be an object"),
            (r#"{"words":[]}"#, "`duration`"),
            (r#"{"duration":0,"words":[]}"#, "`duration`"),
            (r#"{"duration":-1,"words":[]}"#, "`duration`"),
            (r#"{"duration":1}"#, "`words`"),
            (r#"{"duration":1,"words":{}}"#, "`words`"),
            (r#"{"duration":1,"words":[{"start":0,"end":1}]}"#, "word 1 has no `text`"),
            (r#"{"duration":1,"words":[{"text":"a","start":"x","end":1}]}"#, "word 1 has no numeric `start`"),
            (r#"{"duration":1,"words":[{"text":"a","start":0,"end":0.5},{"text":"b","start":0.4,"end":0.3}]}"#, "word 2 ends before it starts"),
            (r#"{"duration":1,"words":[{"text":"a","start":-0.1,"end":0.5}]}"#, "word 1 starts before 0"),
            (r#"{"duration":1,"words":[{"text":"a","start":0.5,"end":0.6},{"text":"b","start":0.2,"end":0.3}]}"#, "word 2 starts before word 1"),
            (r#"{"duration":1,"words":[{"text":"a","start":0.5,"end":1.6}]}"#, "word 1 ends after the voice"),
        ] {
            let e = parse_sidecar(bad).unwrap_err();
            assert!(e.contains(why), "{bad}: {e}");
            assert!(e.starts_with("Word timings"), "{e}");
        }
    }

    #[test]
    fn the_video_follows_the_voice_but_never_gets_shorter_than_the_template() {
        assert_eq!(composition_duration(15.0, None), 15.0);
        assert_eq!(composition_duration(15.0, Some(10.0)), 15.0);
        assert!((composition_duration(15.0, Some(20.0)) - 20.6).abs() < 1e-9);
        assert!((composition_duration(15.0, Some(14.4)) - 15.0).abs() < 1e-9, "14.4 + 0.6 equals the template");
    }

    #[test]
    fn words_merge_into_speech_spans_across_small_gaps_only() {
        let words = [w("a", 1.0, 1.4), w("b", 1.6, 2.0), w("c", 2.4, 2.8), w("d", 4.0, 4.5)];
        assert_eq!(speech_spans(&words, 0.5), [(1.0, 2.8), (4.0, 4.5)]);
        assert_eq!(speech_spans(&[], 0.5), []);
        assert_eq!(speech_spans(&words[..1], 0.5), [(1.0, 1.4)]);
    }

    #[test]
    fn the_music_goes_down_before_the_voice_and_back_up_after_it() {
        let lane = ducking_lane(&[(1.0, 2.0), (4.0, 5.0)], 10.0, 0.4, 0.25);
        assert_eq!(lane, [(0.0, 1.0), (0.75, 1.0), (1.0, 0.4), (2.0, 0.4), (2.25, 1.0), (3.75, 1.0), (4.0, 0.4), (5.0, 0.4), (5.25, 1.0)]);
        // Speech from the very start: no room for a lead-in ramp.
        assert_eq!(ducking_lane(&[(0.1, 1.0)], 10.0, 0.4, 0.25), [(0.0, 1.0), (0.1, 0.4), (1.0, 0.4), (1.25, 1.0)]);
        // No speech: no lane. Points past the clip are dropped.
        assert_eq!(ducking_lane(&[], 10.0, 0.4, 0.25), []);
        assert_eq!(ducking_lane(&[(9.0, 12.0)], 10.0, 0.4, 0.25), [(0.0, 1.0), (8.75, 1.0), (9.0, 0.4)]);
        let times: Vec<f64> = ducking_lane(&[(1.0, 2.0), (2.5, 3.0)], 10.0, 0.4, 0.25).iter().map(|p| p.0).collect();
        assert!(times.windows(2).all(|p| p[0] < p[1]), "{times:?}");
    }

    #[test]
    fn captions_are_short_lines_timed_by_the_words() {
        let words: Vec<Word> = ["Esta", "es", "la", "mejor", "oferta", "de", "hoy"].iter().enumerate().map(|(i, t)| w(t, i as f64 * 0.4, i as f64 * 0.4 + 0.3)).collect();
        let caps = caption_groups(&words);
        assert_eq!(caps.iter().map(|c| c.text.as_str()).collect::<Vec<_>>(), ["Esta es la mejor", "oferta de hoy"]);
        assert_eq!((caps[0].start, caps[1].start), (0.0, 1.6));
        assert!(caps[0].end > 1.1 && caps[0].end <= caps[1].start, "a line ends with its last word and never overlaps the next: {caps:?}");
        assert!((caps[1].end - 2.7).abs() < 0.3);
        // A long pause starts a new line; long words split by characters; blanks are ignored.
        let spaced = [w("uno", 0.0, 0.3), w("dos", 2.0, 2.3), w(" ", 2.4, 2.5), w("internacionalizacion", 2.6, 3.0), w("abc", 3.1, 3.3)];
        let caps = caption_groups(&spaced);
        assert_eq!(caps.iter().map(|c| c.text.as_str()).collect::<Vec<_>>(), ["uno", "dos", "internacionalizacion", "abc"]);
        assert!(caption_groups(&[]).is_empty());
        assert!(caps.iter().all(|c| c.end > c.start));
    }

    fn voiced() -> AudioPlan {
        AudioPlan { voice: Some(Voice { file: "v.mp3".into(), words: vec![w("hola", 0.0, 0.5)], duration: 1.0 }), music: Some(Music::new("m.mp3")), sfx: vec![Sfx::new("s.wav", 2.0)], captions: true }
    }

    #[test]
    fn defaults_match_the_design_and_a_good_plan_validates() {
        let m = Music::new("m.mp3");
        assert_eq!((m.volume, m.duck_to), (0.35, 0.14));
        assert_eq!(Sfx::new("s.wav", 1.0).volume, 1.0);
        assert_eq!(validate(&voiced(), 5.0), Ok(()));
        assert_eq!(validate(&AudioPlan::default(), 5.0), Ok(()));
    }

    #[test]
    fn a_bad_plan_is_refused_with_the_reason() {
        let check = |f: &dyn Fn(&mut AudioPlan), duration: f64, why: &str| {
            let mut p = voiced();
            f(&mut p);
            let e = validate(&p, duration).unwrap_err();
            assert!(e.contains(why), "{e}");
        };
        check(&|p| p.sfx[0].at = -1.0, 5.0, "Sound effect 1 starts before 0");
        check(&|p| p.sfx[0].at = 5.0, 5.0, "Sound effect 1 starts at 5 s, after the video ends");
        check(&|p| p.sfx[0].at = f64::NAN, 5.0, "Sound effect 1");
        check(&|p| p.sfx[0].volume = 4.0, 5.0, "Sound effect 1 volume");
        check(&|p| p.sfx[0].volume = -0.1, 5.0, "Sound effect 1 volume");
        check(&|p| p.music.as_mut().unwrap().volume = 3.99, 5.0, "Music volume");
        check(&|p| p.music.as_mut().unwrap().duck_to = -1.0, 5.0, "Music duck level");
        check(&|p| p.voice.as_mut().unwrap().duration = 0.0, 5.0, "voiceover");
        check(&|p| p.voice.as_mut().unwrap().duration = 6.0, 5.0, "voiceover is longer than the video");
        check(&|p| p.voice.as_mut().unwrap().words[0].end = 1.5, 5.0, "Word 1");
        check(&|p| p.voice = None, 5.0, "Captions need a voiceover");
        check(&|p| p.voice.as_mut().unwrap().words.clear(), 5.0, "Captions need");
    }

    #[test]
    fn captions_are_capped_by_the_words_of_the_voice() {
        let many = |n: usize, captions: bool| {
            let mut p = voiced();
            p.captions = captions;
            p.voice.as_mut().unwrap().words = (0..n).map(|_| w("a", 0.0, 0.5)).collect();
            p
        };
        assert_eq!(validate(&many(MAX_CAPTION_WORDS, true), 5.0), Ok(()), "the cap itself is allowed");
        assert_eq!(
            validate(&many(MAX_CAPTION_WORDS + 1, true), 5.0).unwrap_err(),
            "Captions cover at most 2000 words, and this voiceover has 2001. Turn captions off or use a shorter script."
        );
        assert_eq!(validate(&many(MAX_CAPTION_WORDS + 1, false), 5.0), Ok(()), "without captions the words are not drawn");
    }
}
