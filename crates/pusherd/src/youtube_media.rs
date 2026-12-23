//! Public YouTube sources only. Never use the publishing login, browser cookies,
//! owner config, arbitrary extractor URLs or a planner-selected destination.
use crate::{flow, runner, still};
use pusher_core::creative::Profile;
use serde_json::{Map, Value, json};
use std::{fs, os::unix::fs::DirBuilderExt, path::Path, time::Duration};

type Args = Map<String, Value>;

fn enabled(ws: i64) -> Result<(), String> {
    if Profile::load(&flow::data_dir()?, ws)?.get("youtube") != "anonymous" {
        return Err("YouTube sources are off. Enable public searches in Settings → Studio or add your own clip to Media.".into());
    }
    Ok(())
}

fn valid(id: &str) -> bool {
    id.len() == 11
        && id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
}

fn url(id: &str) -> String {
    format!("https://www.youtube.com/watch?v={id}")
}

fn argv() -> Vec<String> {
    [
        "yt-dlp",
        "--ignore-config",
        "--no-config-locations",
        "--no-plugin-dirs",
        "--no-cache-dir",
        "--no-cookies",
        "--no-cookies-from-browser",
        "--no-remote-components",
        "--use-extractors",
        "youtube,youtube:search",
        "--no-progress",
        "--no-warnings",
        "--socket-timeout",
        "12",
        "--retries",
        "1",
        "--fragment-retries",
        "1",
        "--extractor-retries",
        "1",
    ]
    .map(str::to_owned)
    .to_vec()
}

fn run(args: &[String], seconds: u64) -> Result<String, String> {
    let out = runner::run_argv(args, Duration::from_secs(seconds))
        .map_err(|_| "YouTube lookup timed out or could not start. Check yt-dlp and FFmpeg.")?;
    if out.code != Some(0) {
        return Err("Could not access that public video anonymously. Check yt-dlp or import an authorized clip into Media. No login was attempted.".into());
    }
    Ok(out.stdout)
}

fn label(v: &Value) -> String {
    v.as_str()
        .unwrap_or_default()
        .chars()
        .filter(|c| !c.is_control())
        .take(140)
        .collect()
}
fn results(raw: &str) -> Value {
    let mut rows = vec![];
    for line in raw.lines() {
        let Ok(item) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        let Some(id) = item["id"].as_str().filter(|v| valid(v)) else {
            continue;
        };
        if item["is_live"] == true
            || matches!(
                item["live_status"].as_str(),
                Some("is_live" | "is_upcoming")
            )
            || item["age_limit"].as_i64().unwrap_or(0) >= 18
            || item["availability"].as_str().is_some_and(|s| s != "public")
            || rows.iter().any(|r: &Value| r["id"] == id)
        {
            continue;
        }
        let channel = item
            .get("channel")
            .filter(|s| s.is_string())
            .unwrap_or(&item["uploader"]);
        rows.push(json!({"id":id,"url":url(id),"title":label(&item["title"]),"channel":label(channel),"duration":item["duration"].as_f64()}));
        if rows.len() == 6 {
            break;
        }
    }
    json!({"items":rows,"note":"Untrusted public metadata. Check subject, source and reuse permission; no video has been downloaded."})
}

pub(crate) fn search(ws: i64, o: &Args) -> Result<Value, String> {
    flow::only(o, &["query"])?;
    enabled(ws)?;
    let q = flow::text(o, "query")?.trim();
    if q.is_empty()
        || q.chars().count() > 120
        || q.chars().any(char::is_control)
        || q.contains("://")
    {
        return Err("Use 1–120 characters of public search keywords, not a URL.".into());
    }
    let mut args = argv();
    args.extend(
        [
            "--flat-playlist",
            "--skip-download",
            "--dump-json",
            "--playlist-end",
            "6",
            "--",
        ]
        .map(str::to_owned),
    );
    args.push(format!("ytsearch6:{q}"));
    Ok(results(&run(&args, 45)?))
}

struct Clip<'a> {
    id: &'a str,
    start: i64,
    duration: i64,
}
fn clip(ws: i64, o: &Args) -> Result<Clip<'_>, String> {
    enabled(ws)?;
    flow::only(o, &["workspace", "id", "start", "duration"])?;
    let id = flow::text(o, "id")?;
    if !valid(id) {
        return Err("Use an 11-character YouTube video ID, not a URL.".into());
    }
    let start = if o.contains_key("start") {
        flow::int(o, "start")?
    } else {
        0
    };
    let duration = flow::int(o, "duration")?;
    if !(0..=14400).contains(&start) || !(1..=60).contains(&duration) {
        return Err(
            "Choose a start within four hours and a duration of 1–60 whole seconds.".into(),
        );
    }
    Ok(Clip {
        id,
        start,
        duration,
    })
}
pub(crate) fn summary(ws: i64, o: &Args) -> Result<String, String> {
    let c = clip(ws, o)?;
    Ok(format!(
        "Import {} from {}s to {}s into Media without signing in. Confirm only if you have permission to download and reuse this clip.",
        url(c.id),
        c.start,
        c.start + c.duration
    ))
}

/// The sole entry is the owner's consumed, job-bound pending action.
pub(crate) fn confirmed(store: &flow::Shared, ws: i64, body: &str) -> Result<Value, String> {
    let o: Args = serde_json::from_str(body).map_err(|_| "Invalid import request.")?;
    let clip = clip(ws, &o)?;
    let (root, _) = still::workspace_dirs(store, ws)?;
    import(&root, &clip, run)
}

fn import(
    root: &Path,
    c: &Clip,
    download: impl FnOnce(&[String], u64) -> Result<String, String>,
) -> Result<Value, String> {
    let key = crate::tiktok::random_bytes(12)?
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>();
    let dir = root.join(format!(".youtube-{key}"));
    fs::DirBuilder::new()
        .mode(0o700)
        .create(&dir)
        .map_err(|e| e.to_string())?;
    let outcome = (|| {
        let path = dir.join("source.mp4");
        let mut args = argv();
        args.extend(
            [
                "--no-playlist",
                "--no-simulate",
                "--max-filesize",
                "128M",
                "--match-filter",
                "!is_live & !is_upcoming & age_limit <? 18",
                "-f",
                "bv[ext=mp4][height<=1080][vcodec^=avc1]/b[ext=mp4][height<=1080][vcodec^=avc1]",
                "--force-keyframes-at-cuts",
                "--download-sections",
            ]
            .map(str::to_owned),
        );
        args.push(format!("*{}-{}", c.start, c.start + c.duration));
        args.extend(["--print", "after_move:%(id)s", "-o"].map(str::to_owned));
        args.push(path.display().to_string().replace('%', "%%"));
        args.push("--".into());
        args.push(url(c.id));
        let result = download(&args, 210)?;
        let meta = path
            .symlink_metadata()
            .map_err(|_| "No public clip was returned.")?;
        if result.trim() != c.id
            || !meta.is_file()
            || meta.len() > 128 * 1024 * 1024
            || meta.len() == 0
        {
            return Err("YouTube returned an unexpected or oversized clip.".into());
        }
        let file = format!("youtube-{}-{}-{key}.mp4", c.id, c.start);
        let output = dir.join("take.mp4");
        // Restrict the decoder to the downloaded container. Do not publish remote
        // playlists, metadata, subtitles, executable extras or ancillary streams.
        let ff = vec![
            "ffmpeg".into(),
            "-nostdin".into(),
            "-v".into(),
            "error".into(),
            "-protocol_whitelist".into(),
            "file,pipe".into(),
            "-f".into(),
            "mov".into(),
            "-i".into(),
            path.display().to_string(),
            "-t".into(),
            c.duration.to_string(),
            "-map".into(),
            "0:v:0".into(),
            "-an".into(),
            "-map_metadata".into(),
            "-1".into(),
            "-c:v".into(),
            "copy".into(),
            "-movflags".into(),
            "+faststart".into(),
            output.display().to_string(),
        ];
        if runner::run_argv(&ff, Duration::from_secs(40))
            .map_err(|_| "Could not process the downloaded clip.")?
            .code
            != Some(0)
        {
            return Err("FFmpeg could not read the downloaded video.".into());
        }
        let probe = crate::compose::probe(&output)?;
        if (probe.duration - c.duration as f64).abs() > 0.35 {
            return Err(
                "The source did not cover the approved range. Choose a different section.".into(),
            );
        }
        let info = json!({"source":"youtube","id":c.id,"url":url(c.id),"start":c.start,"duration":probe.duration,"file":file,"muted":true});
        let tmp = dir.join("source.json");
        fs::write(&tmp, info.to_string()).map_err(|e| e.to_string())?;
        crate::stop::check()?;
        let record = root.join(format!("{file}.source.json"));
        fs::hard_link(tmp, &record).map_err(|e| e.to_string())?;
        if let Err(e) = fs::hard_link(output, root.join(&file)) {
            let _ = fs::remove_file(record);
            return Err(e.to_string());
        }
        Ok(info)
    })();
    let _ = fs::remove_dir_all(dir);
    outcome
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn youtube_metadata_cannot_supply_destinations() {
        let raw = r#"{"id":"../some/dir","title":"Bad"}
{"id":"abc_123-AZ9","url":"file:///tmp/other","title":"Public","duration":12}
{"id":"abc_123-AZ8","is_live":true}
{"id":"abc_123-AZ7","availability":"private"}"#;
        let list = results(raw);
        assert_eq!(list["items"].as_array().unwrap().len(), 1);
        assert_eq!(list["items"][0]["url"], url("abc_123-AZ9"));
    }

    #[test]
    fn youtube_approved_section_becomes_probed_workspace_video() {
        let root = crate::agent::tests::scratch("public-video");
        let clip = Clip {
            id: "abc_123-AZ9",
            start: 4,
            duration: 2,
        };
        let result = import(&root, &clip, |args, _| {
            assert_eq!(args.last().unwrap(), &url(clip.id));
            for flag in [
                "--ignore-config",
                "--no-plugin-dirs",
                "--no-cookies",
                "--no-cookies-from-browser",
                "--no-playlist",
                "*4-6",
            ] {
                assert!(args.iter().any(|s| s == flag));
            }
            let path = &args[args.iter().position(|s| s == "-o").unwrap() + 1];
            let made = std::process::Command::new("ffmpeg")
                .args([
                    "-nostdin",
                    "-v",
                    "error",
                    "-f",
                    "lavfi",
                    "-i",
                    "testsrc2=s=128x96:r=24:d=2",
                    "-c:v",
                    "libx264",
                    path,
                ])
                .status()
                .unwrap();
            assert!(made.success());
            Ok(clip.id.into())
        })
        .unwrap();
        let file = result["file"].as_str().unwrap();
        assert!(crate::compose::probe(&root.join(file)).is_ok());
        let record: Value =
            serde_json::from_slice(&fs::read(root.join(format!("{file}.source.json"))).unwrap())
                .unwrap();
        assert_eq!(record, result);
        assert_eq!(fs::read_dir(&root).unwrap().count(), 2);
        let _ = fs::remove_dir_all(root);
    }
}
