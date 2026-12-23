//! Modular authoring compiles down to the existing HTML/GSAP contract.
//! The input stays editable; only the generated page contains absolute cuts.
use super::*;
use std::fmt::Write;

pub(super) struct Cues {
    duration: f64,
    words: Vec<f64>,
    beats: Vec<f64>,
}

fn onsets(levels: &[f64]) -> Vec<f64> {
    let mut hits = Vec::new();
    for (i, &energy) in levels.iter().enumerate().skip(1) {
        let history = &levels[i.saturating_sub(12)..i];
        let average = history.iter().sum::<f64>() / history.len() as f64;
        if energy > 0.015
            && energy > average * 1.7
            && energy > levels[i - 1] * 1.3
            && hits.last().is_none_or(|last| i >= last + 10)
        {
            hits.push(i);
        }
    }
    hits.into_iter().map(|i| i as f64 / 50.).collect()
}

/// Estimate transient positions from 20 ms mono RMS windows, not an invented BPM grid.
pub(super) fn beats(file: &Path) -> Result<Vec<f64>, String> {
    let raw = crate::stop::output(
        std::process::Command::new("ffmpeg")
            .args(["-nostdin", "-v", "error", "-i"])
            .arg(file)
            .args([
                "-t", "60", "-vn", "-ac", "1", "-ar", "8000", "-f", "s16le", "-",
            ]),
    )
    .map_err(|e| e.to_string())?;
    if !raw.status.success() {
        return Err("Could not decode the music for beat detection.".into());
    }
    let levels: Vec<_> = raw
        .stdout
        .chunks_exact(320)
        .map(|window| {
            let power = window
                .chunks_exact(2)
                .map(|b| (i16::from_le_bytes([b[0], b[1]]) as f64 / 32768.).powi(2))
                .sum::<f64>();
            (power / 160.).sqrt()
        })
        .collect();
    Ok(onsets(&levels))
}

pub(super) fn timed(
    source: &Value,
    library: &Path,
    prep: &crate::agent_video::Prepared,
) -> Result<Value, String> {
    let mut cues = Cues {
        duration: prep.duration,
        words: vec![],
        beats: vec![],
    };
    if let Some(audio) = &prep.audio {
        let plan = crate::variant_audio::plan_for(library, audio)?;
        if let Some(voice) = plan.voice {
            cues.words = voice.words.iter().map(|w| w.start).collect();
        }
        if let Some(track) = plan.music
            && source["scenes"]
                .as_array()
                .is_some_and(|ss| ss.iter().any(|s| s.get("beat").is_some()))
        {
            cues.beats = beats(&track.file)?;
        }
    }
    compile(source, Some(&cues))
}

fn cut(s: &Value, i: usize, nominal: f64, cues: Option<&Cues>) -> Result<f64, String> {
    if s.get("word").is_some() && s.get("beat").is_some() {
        return Err("Use word or beat, not both.".into());
    }
    for key in ["word", "beat"] {
        if let Some(index) = s.get(key) {
            if i == 0 {
                return Err("The opening scene always starts at zero.".into());
            }
            let n = index
                .as_u64()
                .filter(|n| *n > 0)
                .ok_or("Cue indices start at 1.")?;
            if let Some(cues) = cues {
                let list = if key == "word" {
                    &cues.words
                } else {
                    &cues.beats
                };
                return list.get((n - 1) as usize).copied().ok_or_else(|| {
                    format!(
                        "No {key} {n} in the selected audio ({} available).",
                        list.len()
                    )
                });
            }
        }
    }
    Ok(nominal)
}

pub(super) fn compile(source: &Value, cues: Option<&Cues>) -> Result<Value, String> {
    let Some(raw) = source.get("scenes") else {
        return Ok(source.clone());
    };
    let scenes = raw
        .as_array()
        .filter(|s| (1..=16).contains(&s.len()))
        .ok_or("Provide 1–16 scenes.")?;
    if source.get("html").is_some() || source.get("script").is_some() {
        return Err("Use scenes instead of top-level html and script.".into());
    }
    let mut ids = std::collections::HashSet::new();
    let mut cuts = Vec::new();
    let mut nominal = 0.;
    for (i, s) in scenes.iter().enumerate() {
        let id = arg_str(s, "id")?;
        if id.is_empty()
            || id.len() > 40
            || !id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
            || !ids.insert(id)
        {
            return Err("Each scene needs a unique id (1–40 letters, digits, _ or -).".into());
        }
        if arg_str(s, "html")?.trim().is_empty() {
            return Err(format!("Scene {id} needs markup."));
        }
        let length = s["duration"]
            .as_f64()
            .filter(|d| (0.1..=60.).contains(d))
            .ok_or("Each scene needs a duration of 0.1–60 seconds.")?;
        cuts.push(cut(s, i, nominal, cues)?);
        nominal += length;
    }
    let total = cues.map_or(nominal, |c| c.duration);
    cuts.push(total);
    let mut html = String::new();
    let mut css = opt_str(source, "css").to_owned();
    let mut script = String::new();
    let mut board = vec![];
    for (i, s) in scenes.iter().enumerate() {
        let start = cuts[i];
        let end = cuts[i + 1];
        let duration = ((end - start) * 1e6).round() / 1e6;
        if duration < 0.1 {
            return Err(
                "Cuts must be chronological and leave at least 0.1 seconds per scene.".into(),
            );
        }
        let id = arg_str(s, "id")?;
        let title = clip(s["title"].as_str().unwrap_or(id), 90);
        let root = format!("pusher-scene-{id}");
        let track = i + 30;
        let body = arg_str(s, "html")?;
        writeln!(html,r#"<section id="{root}" class="clip pusher-scene" style="position:absolute;inset:0;overflow:hidden" data-start="{start}" data-duration="{duration}" data-track-index="{track}">{body}</section>"#).unwrap();
        if let Some(style) = s["css"].as_str() {
            writeln!(css, "\n@scope (#{root}) {{ {style} }}").unwrap();
        }
        let js = opt_str(s, "script");
        writeln!(
            script,
            r#"{{
 const root=document.getElementById("{root}");
 const scene=gsap.timeline();
 const duration={duration};
 gsap.context(()=>{{const tl=scene;
{js}
 }},root);
 tl.set(root,{{visibility:"visible"}},{start});
 tl.add(scene,{start});
 if ({start}>0) tl.set(root,{{visibility:"hidden"}},0);
 if ({end}<{total}) tl.set(root,{{visibility:"hidden"}},{end});
}}"#
        )
        .unwrap();
        board.push(json!({"id":id,"title":title,"start":start,"duration":duration}));
    }
    let mut out = source.clone();
    out["html"] = json!(html);
    out["css"] = json!(css);
    out["script"] = json!(script);
    out["duration"] = json!(total);
    out["storyboard"] = json!(board);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn example() -> Value {
        json!({"title":"Orbit","scenes":[
            {"id":"hook","title":"Lift","duration":2,"html":"<b>One</b>"},
            {"id":"orbit","title":"Fly","duration":3,"html":"<b>Two</b>","script":"tl.to('b',{x:5})","word":2}
        ]})
    }
    #[test]
    fn cuts_sync_to_voice_and_hold_the_final_scene_without_rewriting_the_source() {
        let source = example();
        let page = compile(
            &source,
            Some(&Cues {
                duration: 6.,
                words: vec![0., 1.8],
                beats: vec![],
            }),
        )
        .unwrap();
        assert_eq!(page["storyboard"][1]["start"], 1.8);
        assert_eq!(page["storyboard"][1]["duration"], 4.2);
        assert!(page["script"].as_str().unwrap().contains("gsap.context"));
        assert!(
            page["html"]
                .as_str()
                .unwrap()
                .contains("data-track-index=\"31\"")
        );
        assert_eq!(source["scenes"][0]["duration"], 2);
        let mut invalid = source;
        invalid["scenes"][1]["id"] = json!("hook");
        assert!(compile(&invalid, None).is_err());
    }
    #[test]
    fn music_transients_obey_a_minimum_gap() {
        let mut levels = vec![0.; 80];
        for n in [10, 12, 40] {
            levels[n] = 0.8;
        }
        assert_eq!(onsets(&levels), vec![0.2, 0.8]);
    }
}

#[test]
fn storyboard_reaches_the_chat_and_render_queue() {
    use super::tests::{Script, act, ctx, ok_check, scratch, steps, store};
    let base = scratch("board");
    let db = store();
    let spec = json!({"title":"Orbit","scenes":[
        {"id":"hook","duration":2,"html":"<b>One</b>"},
        {"id":"orbit","duration":3,"html":"<b>Two</b>","script":"tl.to('b',{x:5})"}
    ]});
    let runner = Script::new(vec![
        act("Orbit", vec![("create_video", spec)]),
        act("Ready", vec![]),
    ]);
    let c = ctx(&db, runner, &base, ok_check());
    run(&c);
    let cards = steps(&c);
    let card = cards.iter().find(|s| s["tool"] == "create_video").unwrap();
    assert_eq!(card["data"]["storyboard"][1]["start"], 2.0, "{card}");
    let (_, job) = lock(&db).claim_next().unwrap().unwrap();
    let page = std::fs::read_to_string(job.project_dir.join("index.html")).unwrap();
    assert!(page.contains("pusher-scene-orbit") && page.contains("tl.add(scene,2)"));
    std::fs::remove_dir_all(base).unwrap();
}
