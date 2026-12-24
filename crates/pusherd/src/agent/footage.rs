//! Video source contracts live outside the planner: a drawing is not a missing shot.
use super::*;
use crate::{compose, variant_audio};
use std::{fmt::Write, process::Command};

pub(super) const MISSING: &str = "This edit needs real footage. Choose a matching library clip or ask the owner to supply or authorize one. Do not substitute drawings or claim a finished video.";

/// A short follow-up has no subject keywords of its own. The import receipt can
/// constrain the next edit, but cannot grant access or authorize a download.
fn continued_clip(ctx: &Ctx) -> Option<&str> {
    if !matches!(
        ctx.message
            .trim_end_matches(['.', '!'])
            .to_lowercase()
            .as_str(),
        "continue" | "go ahead" | "seguí" | "segui" | "continúa" | "continuá" | "continua" | "dale"
    ) {
        return None;
    }
    let (role, receipt) = ctx.history.last()?;
    let name = receipt.strip_prefix("Imported `")?.split_once('`')?.0;
    (role == "assistant" && name.starts_with("youtube-") && name.ends_with(".mp4")).then_some(name)
}

fn requires_video(ctx: &Ctx) -> bool {
    match ctx.visual_mode {
        VisualMode::Footage | VisualMode::Hybrid => true,
        VisualMode::Motion => false,
        VisualMode::Auto => {
            if continued_clip(ctx).is_some() {
                return true;
            }
            let t = ctx.message.to_lowercase();
            let has = |terms: &[&str]| terms.iter().any(|term| t.contains(term));
            if has(&[
                "motion graphics",
                "animación de",
                "animated illustration",
                "sin metraje",
                "no footage",
                "animado de",
            ]) {
                return false;
            }
            has(&[
                "edit de ",
                "edit of ",
                " footage of ",
                " posing",
                "posando",
                "metraje real",
                "clips reales",
                "video real de ",
                "vídeo real de ",
                "real footage",
                "actual footage",
                "archival footage",
                "imágenes de archivo",
                "youtube.com/",
                "youtu.be/",
                "highlights de ",
            ]) || (t.split_whitespace().any(|word| word == "edit")
                && has(&["tiktok", "reels", "shorts"]))
        }
    }
}

pub(super) fn instruction(ctx: &Ctx) -> &'static str {
    if requires_video(ctx) {
        "REAL FOOTAGE REQUIRED. Find matching source video before making music, writing scenes or rendering. Never replace a missing shot with an illustration, photo, silhouette, text or unrelated video. Ask for a clip or authorization if missing."
    } else if ctx.visual_mode == VisualMode::Motion {
        "MOTION ONLY. Draw original graphics and animated type. No video searches, stock imagery, photos or video layers."
    } else {
        "Choose the source BEFORE composition. Real people performing an action, real-world events, sports edits and archival subjects require matching footage. If unavailable ask for the clip, never quietly change the subject or make an illustrated tribute. Use original graphics for diagrams or abstract briefs."
    }
}

fn file(root: &Path, rel: &str) -> Result<(String, PathBuf), String> {
    variant_audio::library_file(
        root,
        rel,
        &|p| compose::kind_of(p).is_some_and(|(kind, _)| kind == compose::Kind::Video),
        "a video in this workspace",
    )
}

/// Sample small luma frames, preferring readable action over black frames and abrupt cuts.
/// The score is photographic, not identity recognition.
fn candidates(path: &Path, from: f64, span: f64, length: f64) -> Result<Vec<f64>, String> {
    let raw = crate::stop::output(
        Command::new("ffmpeg")
            .args([
                "-nostdin",
                "-v",
                "error",
                "-protocol_whitelist",
                "file,pipe",
                "-ss",
                &from.to_string(),
                "-i",
            ])
            .arg(path)
            .args([
                "-t",
                &span.to_string(),
                "-an",
                "-vf",
                "fps=4,scale=64:36,format=gray",
                "-f",
                "rawvideo",
                "-",
            ]),
    )
    .map_err(|e| e.to_string())?;
    if !raw.status.success() {
        return Err("Could not sample this footage.".into());
    }
    let frames = raw.stdout.chunks_exact(64 * 36).collect::<Vec<_>>();
    let window = ((length * 4.).ceil() as usize).max(1).min(frames.len());
    if window == 0 {
        return Err("No decodable frames in that range.".into());
    }
    let scores: Vec<f64> = frames
        .iter()
        .enumerate()
        .map(|(i, frame)| {
            let prev = frames[i.saturating_sub(1)];
            let mean = frame.iter().map(|&b| b as f64).sum::<f64>() / frame.len() as f64;
            let contrast =
                frame.iter().map(|&b| (b as f64 - mean).abs()).sum::<f64>() / frame.len() as f64;
            let motion = frame
                .iter()
                .zip(prev)
                .map(|(a, b)| a.abs_diff(*b) as f64)
                .sum::<f64>()
                / frame.len() as f64;
            if !(12.0..=243.).contains(&mean) {
                -100.
            } else if motion > 55. {
                -60.
            } else {
                contrast + motion.min(20.)
            }
        })
        .collect();
    let mut windows = scores
        .windows(window)
        .enumerate()
        .map(|(i, w)| (from + i as f64 / 4., w.iter().sum::<f64>()))
        .collect::<Vec<_>>();
    windows.sort_by(|a, b| b.1.total_cmp(&a.1));
    let mut picks = Vec::<f64>::new();
    for (start, _) in windows {
        if start + length <= from + span + 0.00001
            && picks.iter().all(|&s| (start - s).abs() >= length)
        {
            picks.push(start);
            if picks.len() == 5 {
                break;
            }
        }
    }
    Ok(picks)
}

pub(crate) fn analyze(root: &Path, o: &serde_json::Map<String, Value>) -> Result<Value, String> {
    flow::only(o, &["file", "from", "length"])?;
    let (rel, path) = file(root, flow::text(o, "file")?)?;
    let duration = compose::probe(&path)?.duration;
    let from = number(o.get("from"), 0.)?;
    let span = (duration - from).min(90.);
    let length = number(o.get("length"), span.min(2.))?;
    if !(0.25..=30.).contains(&length) || length > span {
        return Err("Choose 0.25–30 seconds within the clip.".into());
    }
    let picks = candidates(&path, from, span, length)?;
    Ok(
        json!({"file":rel,"duration":duration,"length":length,"from":from,"analyzed_seconds":span,"suggested_in":picks,"basis":"contrast and motion only; does not verify who or what appears"}),
    )
}
fn number(v: Option<&Value>, default: f64) -> Result<f64, String> {
    match v {
        None => Ok(default),
        Some(v) => v
            .as_f64()
            .filter(|v| v.is_finite() && *v >= 0.)
            .ok_or_else(|| "Expected non-negative seconds.".into()),
    }
}

pub(super) struct Take {
    file: String,
    offset: Option<f64>,
    path: PathBuf,
    duration: f64,
}

/// Validate sources before any potentially billed narration.
pub(super) fn plan(ctx: &Ctx, compiled: &mut Value, library: &Path) -> Result<Vec<Take>, String> {
    if ctx.visual_mode == VisualMode::Motion {
        let code = format!(
            "{} {} {}",
            compiled["html"], compiled["css"], compiled["script"]
        )
        .to_lowercase();
        if compiled.get("footage").is_some()
            || [
                "<video",
                "<img",
                "<image",
                "<iframe",
                "url(",
                "createelement('video",
                "createelement(\\\"video",
            ]
            .iter()
            .any(|s| code.contains(s))
            || compiled["assets"].as_array().is_some_and(|a| {
                a.iter().any(|v| {
                    v.as_str()
                        .and_then(|s| compose::kind_of(Path::new(s)))
                        .is_none_or(|(kind, _)| kind != compose::Kind::Audio)
                })
            })
        {
            return Err(
                "Motion mode uses graphics, not images or footage. Choose Hybrid for a mixed edit."
                    .into(),
            );
        }
    }
    let Some(list) = compiled.get("footage") else {
        return if requires_video(ctx) {
            Err(MISSING.into())
        } else {
            Ok(vec![])
        };
    };
    let list = list
        .as_array()
        .filter(|v| (1..=16).contains(&v.len()))
        .ok_or("Provide 1–16 footage cuts.")?;
    if let Some(name) = continued_clip(ctx)
        && !list.iter().any(|shot| shot["file"] == name)
    {
        return Err(format!(
            "Continue the edit with the imported footage: {name}."
        ));
    }
    let mut assets = match compiled.get("assets") {
        Some(v) => v.as_array().ok_or("assets must be a list.")?.clone(),
        None => vec![],
    };
    let mut takes = Vec::new();
    for item in list {
        let o = flow::only(
            item.as_object().ok_or("Each footage cut needs a file.")?,
            &["file", "in"],
        )?;
        let (name, path) = file(library, flow::text(o, "file")?)?;
        let duration = (ctx.probe)(&path)?.duration;
        let offset = o.get("in").map(|v| number(Some(v), 0.)).transpose()?;
        if offset.is_some_and(|start| start >= duration) {
            return Err("The footage in-point is past the end of the video.".into());
        }
        if !assets.iter().any(|v| v == &name) {
            assets.push(json!(name));
        }
        takes.push(Take {
            file: name,
            path,
            duration,
            offset,
        });
    }
    let graphics = compiled["html"]
        .as_str()
        .is_some_and(|s| !s.trim().is_empty());
    if ctx.visual_mode == VisualMode::Hybrid && !graphics {
        return Err("Hybrid mode needs an overlay in html or scenes as well as footage.".into());
    }
    if ctx.visual_mode == VisualMode::Footage
        && (graphics
            || ["css", "script"]
                .iter()
                .any(|k| compiled[*k].as_str().is_some_and(|s| !s.trim().is_empty())))
    {
        return Err("Footage mode builds the picture from clips. Omit html/css/script; use grade for color or Hybrid for overlays.".into());
    }
    compiled["assets"] = json!(assets);
    if !graphics {
        compiled["html"] = json!("<!-- footage -->");
    }
    Ok(takes)
}

fn round(v: f64) -> f64 {
    (v * 1e6).round() / 1e6
}

pub(super) fn compose_cuts(
    takes: &[Take],
    root: &Path,
    prep: &crate::agent_video::Prepared,
    grade: Option<&Value>,
) -> Result<(String, Vec<Value>), String> {
    if takes.is_empty() {
        return Ok(Default::default());
    }
    let filter = match grade.map(Value::as_str) {
        None | Some(Some("natural")) => "none",
        Some(Some("dark")) => "brightness(.75) contrast(1.22) saturate(.78)",
        Some(Some("mono")) => "grayscale(1) contrast(1.14)",
        _ => return Err("Choose natural, dark or mono grading.".into()),
    };
    let mut beats = Vec::new();
    if takes.len() > 1
        && let Some(audio) = &prep.audio
        && let Some(track) = variant_audio::plan_for(root, audio)?.music
    {
        beats = scenes::beats(&track.file)?;
    }
    let step = prep.duration / takes.len() as f64;
    if step < 0.2 {
        return Err("Allow at least 0.2 seconds per footage shot.".into());
    }
    let mut html = String::new();
    let mut cuts = vec![];
    let mut start = 0.;
    let mut next = HashMap::<&str, f64>::new();
    let mut ends = vec![];
    for i in 0..takes.len() {
        let nominal = step * (i + 1) as f64;
        let end = if i + 1 == takes.len() {
            prep.duration
        } else {
            beats
                .iter()
                .copied()
                .filter(|&b| {
                    (b - nominal).abs() <= 0.24_f64.min(step * 0.3)
                        && b >= start + 0.1
                        && b < prep.duration
                })
                .min_by(|a, b| (a - nominal).abs().total_cmp(&(b - nominal).abs()))
                .unwrap_or(nominal)
        };
        ends.push(round(end));
    }
    for (i, take) in takes.iter().enumerate() {
        let end = ends[i];
        let length = round(end - start);
        let offset = if let Some(v) = take.offset {
            v
        } else {
            let from = next.get(take.file.as_str()).copied().unwrap_or(0.);
            if from + length > take.duration + 1e-6 {
                return Err(
                    "Not enough unused footage. Add a longer clip or choose explicit in-points."
                        .into(),
                );
            }
            // Leave enough material for subsequent automatic cuts from this file.
            let reserve: f64 = takes
                .iter()
                .enumerate()
                .skip(i + 1)
                .filter(|(_, t)| t.file == take.file && t.offset.is_none())
                .map(|(j, _)| ends[j] - ends[j - 1])
                .sum();
            let span = (take.duration - from - reserve)
                .max(length)
                .min(length + 2.);
            candidates(&take.path, from, span, length)?
                .first()
                .copied()
                .unwrap_or(from)
        };
        if offset + length > take.duration + 1e-6 {
            return Err(format!(
                "{} needs {length}s of footage after {offset}s. Choose an earlier in-point.",
                take.file
            ));
        }
        next.insert(&take.file, offset + length);
        let src = prep
            .assets
            .iter()
            .find(|a| a["library"] == take.file)
            .and_then(|a| a["name"].as_str())
            .ok_or("Missing prepared footage.")?;
        writeln!(html,r#"<video id="pusher-take-{i}" class="clip" data-start="{start}" data-duration="{length}" data-media-start="{offset}" data-track-index="1" src="{src}" muted playsinline style="position:absolute;inset:0;width:100%;height:100%;object-fit:cover;filter:{filter}"></video>"#).unwrap();
        cuts.push(json!({"file":take.file,"in":offset,"start":start,"duration":length,"on_beat":beats.contains(&start)}));
        start = round(end);
    }
    Ok((html, cuts))
}
