use super::*;
#[test]
fn deep_review_checks_both_sides_of_cuts() {
    let data =
        json!({"duration":4.0,"storyboard":[{"start":0,"duration":2},{"start":2,"duration":2}]});
    let times = samples(&data, true);
    for expected in [0, 1000, 1950, 2050, 3000, 3950] {
        assert!(times.contains(&expected));
    }
}

use std::collections::BTreeSet;
use std::fs;

fn samples(data: &Value, deep: bool) -> BTreeSet<u64> {
    let end = (data["duration"].as_f64().unwrap_or(1.) * 1000.).round() as u64;
    let mut times = BTreeSet::from([0, end.saturating_sub(50)]);
    for board in [data["storyboard"].as_array(), data["cuts"].as_array()].into_iter().flatten() {
        for shot in board {
            let at = shot["start"].as_f64().unwrap_or(0.);
            let len = shot["duration"].as_f64().unwrap_or(0.);
            times.insert(((at + len / 2.) * 1000.).round() as u64);
            if deep && at > 0. {
                let cut = (at * 1000.).round() as u64;
                times.extend([cut.saturating_sub(50), cut + 50]);
            }
        }
    }
    if !data["storyboard"].is_array() && !data["cuts"].is_array() {
        let divisions = if deep { 8 } else { 2 };
        for n in 1..divisions {
            times.insert(n * end / divisions);
        }
    }
    times
}

pub(super) fn plan(dir: &Path, data: &Value, mode: &str) -> Result<(), String> {
    if mode == "off" {
        return Ok(());
    }
    let plan = json!({"times":samples(data,mode=="deep"),"strict":mode=="deep"});
    fs::write(dir.join("review-plan.json"), plan.to_string()).map_err(|e| e.to_string())
}

fn warnings(v: &Value, out: &mut Vec<String>) {
    if out.len() >= 6 {
        return;
    }
    match v {
        Value::Array(items) => {
            for item in items {
                warnings(item, out)
            }
        }
        Value::Object(map) => {
            if matches!(v["severity"].as_str(), Some("warning" | "warn"))
                && let Some(m) = v["message"].as_str()
            {
                out.push(clip(m, 200));
            }
            for child in map.values() {
                warnings(child, out)
            }
        }
        _ => (),
    }
}

/// Use one browser session for all cuts. Missing frames are never reported as reviewed.
pub(super) fn inspect(dir: &Path, cli: &Path, check: &[u8]) -> Result<(), String> {
    let path = dir.join("review-plan.json");
    if !path.is_file() {
        return Ok(());
    }
    let plan: Value = serde_json::from_slice(&fs::read(path).map_err(|e| e.to_string())?)
        .map_err(|e| e.to_string())?;
    let times = plan["times"]
        .as_array()
        .ok_or("Missing review times")?
        .iter()
        .filter_map(Value::as_u64)
        .map(|ms| (ms as f64 / 1000.).to_string())
        .collect::<Vec<_>>();
    let mut notices = vec![];
    if let Ok(v) = serde_json::from_slice(check) {
        warnings(&v, &mut notices)
    }
    let out = dir.join("review");
    let engine = crate::still::HyperFramesEngine::new(cli);
    let capture = engine.capture_times(dir, &out, &times.join(","));
    let mut frames = vec![];
    let mut blank = 0;
    let mut previous = None;
    let mut changed = false;
    if let Err(e) = capture {
        crate::stop::check()?;
        if plan["strict"] == true {
            return Err(e);
        }
        notices.push(clip(&e, 240));
    } else {
        for t in &times {
            let file = out.join(format!("at-{t}s.png"));
            if !file.is_file() {
                continue;
            }
            let image = crate::stop::output(
                std::process::Command::new("ffmpeg")
                    .args(["-v", "error", "-nostdin", "-i"])
                    .arg(&file)
                    .args([
                        "-vf",
                        "scale=54:96:flags=area,format=gray",
                        "-frames:v",
                        "1",
                        "-f",
                        "rawvideo",
                        "-",
                    ]),
            )
            .map_err(|e| e.to_string())?;
            if !image.status.success() || image.stdout.len() != 54 * 96 {
                continue;
            }
            let pixels = image.stdout;
            let range = pixels.iter().max().unwrap() - pixels.iter().min().unwrap();
            if range < 5 {
                blank += 1;
                notices.push(format!("Nearly uniform frame at {t}s."));
            }
            if let Some(prior) = previous.replace(pixels.clone()) {
                changed |= prior != pixels;
            }
            frames.push(json!({"at":t.parse::<f64>().unwrap_or(0.),"path":file}));
        }
    }
    if frames.len() != times.len() {
        notices.push(format!(
            "Sampled {} of {} frames.",
            frames.len(),
            times.len()
        ));
    }
    if !changed && frames.len() > 1 {
        notices.push("No visible change between sampled frames.".into());
    }
    let result = json!({"frames":frames,"warnings":notices,"requested":times.len()});
    fs::write(dir.join("review.json"), result.to_string()).map_err(|e| e.to_string())?;
    if plan["strict"] == true && frames.len() != times.len() {
        return Err("Deep review could not inspect every requested frame.".into());
    }
    if blank > 0 && blank == frames.len() {
        return Err(
            "All sampled frames are nearly uniform. Check layer visibility and animation timing."
                .into(),
        );
    }
    Ok(())
}

pub(super) fn attach(dir: &Path, data: &mut Value) {
    if let Ok(bytes) = fs::read(dir.join("review.json"))
        && let Ok(report) = serde_json::from_slice::<Value>(&bytes)
    {
        data["review"] = report;
    }
}

#[test]
#[ignore = "requires the pinned HyperFrames CLI, local browser and FFmpeg"]
fn review_two_real_shots_and_the_cut() {
    let tools = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tools/hyperframes/node_modules");
    let cli = tools.join(".bin/hyperframes");
    let dir = super::tests::scratch("real-scenes");
    let source = json!({"title":"Orbit","scenes":[
        {"id":"intro","duration":1.5,"html":"<div style='position:absolute;inset:20%;background:#ffaf91;border-radius:50%'></div>","script":"tl.to('div',{x:30,duration:1})"},
        {"id":"outro","duration":1.5,"html":"<div style='position:absolute;inset:30%;background:#a0b7ff'></div>","script":"tl.to('div',{rotation:20,duration:1})"}
    ]});
    let page = scenes::compile(&source, None).unwrap();
    let track = crate::music::create(
        &dir,
        json!({"duration":3,"bpm":120,"mood":"orbit"})
            .as_object()
            .unwrap(),
    )
    .unwrap();
    let audio = crate::agent_video::Extra {
        body: format!(
            r#"<audio class="clip" id="score" data-start="0" data-duration="3" data-track-index="7" src="{}"></audio>"#,
            track["file"].as_str().unwrap()
        ),
        css: String::new(),
        marker: String::new(),
    };
    let html = composition_at(
        3.,
        opt_str(&page, "html"),
        opt_str(&page, "css"),
        opt_str(&page, "script"),
        Some(&audio),
        (1920, 1080),
    );
    fs::copy(
        tools.join("hyperframes/dist/vendor/npm/gsap@3.15.0/dist/gsap.min.js"),
        dir.join("gsap.min.js"),
    )
    .unwrap();
    project_files(
        &dir,
        1,
        1,
        "Orbit",
        &html.replace(GSAP_CDN, "./gsap.min.js"),
        0,
    )
    .unwrap();
    plan(&dir, &page, "deep").unwrap();
    flow::set_hyperframes_cli(cli.clone());
    let checked = hf_check(&dir);
    assert!(checked.is_ok(), "{checked:?} at {}", dir.display());
    let mut data = json!({});
    attach(&dir, &mut data);
    assert_eq!(
        data["review"]["frames"].as_array().unwrap().len(),
        6,
        "{data}"
    );
    assert!(
        !data["review"]["warnings"].to_string().contains("uniform"),
        "{data}"
    );
    use pusher_core::render::Renderer;
    fs::write(dir.join("pusher-fps"), "24").unwrap();
    let output = dir.join("orbit.mp4");
    let render = crate::hyperframes::HyperFramesRenderer::new(cli);
    let job = RenderJob {
        project_dir: dir.clone(),
        output: output.clone(),
        width: 1920,
        height: 1080,
        quality: Quality::Draft,
    };
    let receipt = render.render(&job).unwrap();
    assert!((receipt.duration_secs - 3.).abs() < 0.1);
    let measured = crate::agent_video::measure_output(&output).unwrap();
    assert_eq!(measured["levels"]["near_silent"], false, "{measured}");
    let fps = std::process::Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-select_streams",
            "v:0",
            "-show_entries",
            "stream=avg_frame_rate",
            "-of",
            "csv=p=0",
        ])
        .arg(output)
        .output()
        .unwrap();
    assert_eq!(String::from_utf8_lossy(&fps.stdout).trim(), "24/1");
    fs::remove_dir_all(dir).unwrap();
}
