//! HyperFrames adapter: shells out to the pinned CLI, then verifies with ffprobe.

use pusher_core::render::{RenderError, RenderJob, RenderOutput, Renderer};
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

fn cmd_err(what: &str, detail: impl ToString) -> RenderError {
    RenderError::Command {
        what: what.to_string(),
        detail: detail.to_string(),
    }
}

fn collect_errors(v: &Value, out: &mut Vec<String>) {
    match v {
        Value::Object(map) => {
            if map.get("severity").and_then(Value::as_str) == Some("error") {
                if let Some(m) = map.get("message").and_then(Value::as_str) {
                    if v["code"] == "text_occluded"
                        && let (Some(text), Some(cover), Some(time)) = (
                            v["selector"].as_str(), v["containerSelector"].as_str(), v["time"].as_f64(),
                        )
                    {
                        out.push(format!("{m} At {time}s, {cover} covers {text}. Move the cover below the text or raise the text layer’s z-index."));
                    } else {
                        out.push(m.to_string());
                    }
                }
            }
            map.values().for_each(|c| collect_errors(c, out));
        }
        Value::Array(items) => items.iter().for_each(|c| collect_errors(c, out)),
        _ => {}
    }
}

/// Reads `check --json` stdout. Ok when the report says `ok: true`;
/// otherwise returns the messages of every finding with severity `error`.
pub fn parse_check(stdout: &str) -> Result<(), RenderError> {
    let v: Value = serde_json::from_str(stdout)
        .map_err(|e| cmd_err("check", format!("unreadable report: {e}")))?;
    match v.get("ok").and_then(Value::as_bool) {
        Some(true) => Ok(()),
        Some(false) => {
            let mut msgs = Vec::new();
            collect_errors(&v, &mut msgs);
            if msgs.is_empty() {
                msgs.push("check reported ok=false without error findings".into());
            }
            Err(RenderError::CheckFailed(msgs))
        }
        None => Err(cmd_err("check", "report has no `ok` field")),
    }
}

/// Reads `ffprobe -of json` output (first video stream + format duration).
pub fn parse_probe(stdout: &str, path: &Path) -> Result<RenderOutput, RenderError> {
    let v: Value = serde_json::from_str(stdout)
        .map_err(|e| cmd_err("ffprobe", format!("unreadable output: {e}")))?;
    let stream = v
        .pointer("/streams/0")
        .ok_or_else(|| RenderError::Verification("no video stream in output".into()))?;
    let dim = |k: &str| stream.get(k).and_then(Value::as_u64).map(|n| n as u32);
    let (width, height) = dim("width")
        .zip(dim("height"))
        .ok_or_else(|| RenderError::Verification("video stream has no size".into()))?;
    let duration_secs = v
        .pointer("/format/duration")
        .and_then(Value::as_str)
        .and_then(|d| d.parse::<f64>().ok())
        .ok_or_else(|| RenderError::Verification("no duration in output".into()))?;
    Ok(RenderOutput {
        path: path.to_path_buf(),
        width,
        height,
        duration_secs,
    })
}

/// Whether the project's page was composed with an audio plan (voice, music or effects): then the
/// render must carry an audio stream. A legacy page, even with a template soundtrack, keeps the
/// baseline check of the video stream only.
pub fn expects_audio(project_dir: &Path) -> bool {
    std::fs::read_to_string(project_dir.join("index.html")).is_ok_and(|page| page.contains(crate::compose::AUDIO_PLAN_MARKER))
}

/// Reads `ffprobe -select_streams a:0 -of json`: the render must carry an audio stream.
pub fn parse_audio_probe(stdout: &str) -> Result<(), RenderError> {
    let v: Value = serde_json::from_str(stdout).map_err(|e| cmd_err("ffprobe", format!("unreadable output: {e}")))?;
    match v.pointer("/streams/0") {
        Some(_) => Ok(()),
        None => Err(RenderError::Verification("the video has sound clips but the output has no audio stream".into())),
    }
}

/// Runs the pinned HyperFrames CLI: `check` gate, `render`, then ffprobe verification.
pub struct HyperFramesRenderer {
    /// Path to the pinned CLI binary (e.g. `tools/hyperframes/node_modules/.bin/hyperframes`).
    pub cli: PathBuf,
    pub ffprobe: PathBuf,
}

impl HyperFramesRenderer {
    pub fn new(cli: impl Into<PathBuf>) -> Self {
        let cli = cli.into();
        // Commands run with the project as cwd, so a relative CLI path would not resolve.
        let cli = std::path::absolute(&cli).unwrap_or(cli);
        Self {
            cli,
            ffprobe: PathBuf::from("ffprobe"),
        }
    }
}

impl Renderer for HyperFramesRenderer {
    fn render(&self, job: &RenderJob) -> Result<RenderOutput, RenderError> {
        let check = crate::stop::output_within(Command::new(&self.cli)
            .args(["check", "--json"])
            .current_dir(&job.project_dir), Duration::from_secs(120))
            .map_err(|e| cmd_err("check", e))?;
        parse_check(&String::from_utf8_lossy(&check.stdout))?;
        if !check.status.success() {
            return Err(cmd_err("check", format!("HyperFrames exited with {}", check.status)));
        }

        let mut render_cmd = Command::new(&self.cli);
        render_cmd.args(["render", "--quality", job.quality.as_cli_arg()]);
        if let Ok(fps) = std::fs::read_to_string(job.project_dir.join("pusher-fps")) {
            if !matches!(fps.as_str(), "24" | "30" | "60") {
                return Err(cmd_err("render", "unsupported frame rate"));
            }
            render_cmd.args(["--fps", &fps]);
        }
        let render = crate::stop::output_within(render_cmd.arg("-o")
            .arg(&job.output)
            .current_dir(&job.project_dir), Duration::from_secs(1800))
            .map_err(|e| cmd_err("render", e))?;
        if !render.status.success() {
            let err = String::from_utf8_lossy(&render.stderr);
            let tail: String = err.lines().rev().take(5).collect::<Vec<_>>().join(" | ");
            return Err(cmd_err("render", tail));
        }

        let probe = crate::stop::output_within(Command::new(&self.ffprobe)
            .args(["-v", "error", "-select_streams", "v:0"])
            .args(["-show_entries", "stream=width,height:format=duration"])
            .args(["-of", "json"])
            .arg(&job.output), Duration::from_secs(30))
            .map_err(|e| cmd_err("ffprobe", e))?;
        if !probe.status.success() {
            return Err(RenderError::Verification("ffprobe could not read the output".into()));
        }
        let out = parse_probe(&String::from_utf8_lossy(&probe.stdout), &job.output)?;
        if (out.width, out.height) != (job.width, job.height) {
            return Err(RenderError::Verification(format!(
                "expected {}x{}, got {}x{}",
                job.width, job.height, out.width, out.height
            )));
        }
        if expects_audio(&job.project_dir) {
            let audio = crate::stop::output_within(Command::new(&self.ffprobe)
                .args(["-v", "error", "-select_streams", "a:0", "-show_entries", "stream=codec_type", "-of", "json"])
                .arg(&job.output), Duration::from_secs(30))
                .map_err(|e| cmd_err("ffprobe", e))?;
            if !audio.status.success() {
                return Err(RenderError::Verification("ffprobe could not read the output's audio".into()));
            }
            parse_audio_probe(&String::from_utf8_lossy(&audio.stdout))?;
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn check_ok_report_passes() {
        assert_eq!(parse_check(r#"{"ok":true,"lint":{}}"#), Ok(()));
    }

    #[test]
    fn check_failed_report_lists_only_error_findings() {
        let json = r#"{"ok":false,"layout":{"issues":[
            {"code":"overflow","severity":"error","message":"text overflows"},
            {"code":"audio_none","severity":"info","message":"no sound"}]}}"#;
        assert_eq!(
            parse_check(json),
            Err(RenderError::CheckFailed(vec!["text overflows".into()]))
        );
    }

    #[test]
    fn occlusion_names_the_text_layer_cover_and_sample_without_silencing_the_check() {
        let report = r##"{"ok":false,"layout":{"findings":[
            {"severity":"error","code":"text_occluded","time":2.103,
             "selector":"#title","containerSelector":"#bg","message":"Text is hidden beneath an opaque element."}
        ]}}"##;
        let Err(RenderError::CheckFailed(msgs)) = parse_check(report) else { panic!("must still fail") };
        assert_eq!(msgs.len(), 1);
        for part in ["#title", "#bg", "2.103s", "z-index"] {
            assert!(msgs[0].contains(part), "missing {part}: {msgs:?}");
        }
    }

    #[test]
    fn check_garbage_is_a_command_error() {
        assert!(matches!(
            parse_check("not json"),
            Err(RenderError::Command { .. })
        ));
    }

    #[test]
    fn relative_cli_path_is_made_absolute_because_commands_run_in_the_project_dir() {
        let r = HyperFramesRenderer::new("tools/hyperframes/node_modules/.bin/hyperframes");
        assert!(r.cli.is_absolute());
        assert!(r.cli.ends_with("tools/hyperframes/node_modules/.bin/hyperframes"));
    }

    #[test]
    fn probe_extracts_size_and_duration() {
        let json = r#"{"streams":[{"width":1080,"height":1920}],"format":{"duration":"6.000000"}}"#;
        let out = parse_probe(json, Path::new("a.mp4")).unwrap();
        assert_eq!((out.width, out.height), (1080, 1920));
        assert_eq!(out.duration_secs, 6.0);
    }

    #[test]
    fn an_audio_stream_is_required_only_when_the_page_was_composed_with_an_audio_plan() {
        assert_eq!(parse_audio_probe(r#"{"streams":[{"codec_type":"audio"}]}"#), Ok(()));
        let e = parse_audio_probe(r#"{"streams":[]}"#).unwrap_err();
        assert_eq!(e, RenderError::Verification("the video has sound clips but the output has no audio stream".into()));
        assert!(matches!(parse_audio_probe("nope"), Err(RenderError::Command { .. })));
        let dir = std::env::temp_dir().join(format!("pusher-expects-audio-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        assert!(!expects_audio(&dir), "no page");
        std::fs::write(dir.join("index.html"), "<img src=a.png><video muted></video>").unwrap();
        assert!(!expects_audio(&dir), "silent pictures and muted footage need no audio stream");
        // A legacy page (the template's own soundtrack) keeps the baseline check: video only.
        std::fs::write(dir.join("index.html"), "<audio id=\"music\" class=\"clip\"></audio>").unwrap();
        assert!(!expects_audio(&dir), "a template soundtrack alone does not demand an audio stream");
        std::fs::write(dir.join("index.html"), format!("<div id=\"root\" {}><audio id=\"voice\" class=\"clip\"></audio></div>", crate::compose::AUDIO_PLAN_MARKER)).unwrap();
        assert!(expects_audio(&dir), "a page composed with an audio plan does");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn probe_without_video_stream_is_a_verification_error() {
        let json = r#"{"streams":[],"format":{"duration":"6.0"}}"#;
        assert!(matches!(
            parse_probe(json, Path::new("a.mp4")),
            Err(RenderError::Verification(_))
        ));
    }
}

/// End-to-end against the real pinned CLI. Slow (~10 s) and needs Chrome:
/// `cargo test -p pusherd -- --ignored`.
#[cfg(test)]
mod e2e {
    use super::*;
    use pusher_core::render::Quality;

    #[test]
    #[ignore]
    fn renders_the_spike_project_vertical() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let out = std::env::temp_dir().join("pusher-e2e.mp4");
        let _ = std::fs::remove_file(&out);
        let r = HyperFramesRenderer::new(root.join("tools/hyperframes/node_modules/.bin/hyperframes"));
        let res = r
            .render(&RenderJob {
                project_dir: root.join("spike/sample"),
                output: out.clone(),
                quality: Quality::Draft,
                width: 1080,
                height: 1920,
            })
            .unwrap();
        assert_eq!((res.width, res.height), (1080, 1920));
        assert!((res.duration_secs - 6.0).abs() < 0.1);
        let _ = std::fs::remove_file(out);
    }

    #[test]
    #[ignore]
    fn wrong_expected_size_is_rejected() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let out = std::env::temp_dir().join("pusher-e2e-wrong.mp4");
        let r = HyperFramesRenderer::new(root.join("tools/hyperframes/node_modules/.bin/hyperframes"));
        let err = r
            .render(&RenderJob {
                project_dir: root.join("spike/sample"),
                output: out.clone(),
                quality: Quality::Draft,
                width: 1920,
                height: 1080,
            })
            .unwrap_err();
        assert!(matches!(err, RenderError::Verification(_)));
        let _ = std::fs::remove_file(out);
    }
}
