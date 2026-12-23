use crate::{flow, http};
use pusher_core::creative::Profile;
use serde_json::{Map, Value, json};
use std::{fs, os::unix::fs::PermissionsExt, path::Path, time::Duration};

pub(crate) struct Request<'a> {
    pub provider: &'a str,
    pub prompt: &'a str,
    pub seconds: i64,
}

pub(crate) fn request<'a>(
    data: &Path,
    ws: i64,
    o: &'a Map<String, Value>,
) -> Result<Request<'a>, String> {
    let provider = flow::text(o, "provider")?;
    if !matches!(provider, "musicgen" | "lyria")
        || Profile::load(data, ws)?.get("music") != provider
    {
        return Err("Choose the requested music engine in Settings → Studio first.".into());
    }
    let prompt = flow::text(o, "prompt")?.trim();
    if prompt.is_empty() || prompt.chars().count() > 500 || prompt.chars().any(char::is_control) {
        return Err("Use a single-line music prompt of 1–500 characters.".into());
    }
    let seconds = flow::int(o, "duration")?;
    if !(1..=30).contains(&seconds) {
        return Err("Choose 1–30 whole seconds.".into());
    }
    Ok(Request {
        provider,
        prompt,
        seconds,
    })
}

fn clip(response: &Value) -> Result<Vec<u8>, String> {
    response["candidates"][0]["content"]["parts"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|part| &part["inlineData"])
        .find(|part| matches!(part["mimeType"].as_str(), Some("audio/mpeg" | "audio/mp3")))
        .and_then(|p| p["data"].as_str())
        .and_then(crate::fish::b64_decode)
        .filter(|bytes| !bytes.is_empty())
        .ok_or_else(|| "Lyria did not return an MP3 clip.".into())
}

fn lyria(data: &Path, req: &Request, stage: &super::Stage) -> Result<(), String> {
    let key_path = data.join("lyria.key");
    let missing = "Save your Google API key in a private lyria.key file (mode 0600) in the Pusher data directory.";
    let meta = key_path.symlink_metadata().map_err(|_| missing)?;
    if !meta.is_file() || meta.permissions().mode() & 0o077 != 0 || meta.len() > 512 {
        return Err(missing.into());
    }
    let key = fs::read_to_string(key_path).map_err(|_| missing)?;
    if key.trim().is_empty() {
        return Err(missing.into());
    }
    let body=json!({"contents":[{"parts":[{"text":format!("Instrumental only, no vocals. {}", req.prompt)}]}]}).to_string();
    let call=http::Request::new("POST","https://generativelanguage.googleapis.com/v1beta/models/lyria-3-clip-preview:generateContent",false)
        .header("x-goog-api-key",key.trim()).body(http::Body::Json(&body)).max_time(180);
    let res = http::send_isolated(&call)
        .map_err(|_| "Could not reach Lyria. Verify your connection before retrying.")?;
    if res.status != 200 {
        return Err(format!(
            "Lyria returned HTTP {}. Check your key, model access and quota.",
            res.status
        ));
    }
    let bytes = clip(&serde_json::from_str(&res.body).map_err(|_| "Invalid Lyria response.")?)?;
    fs::write(stage.dir.join("clip.mp3"), bytes).map_err(|e| e.to_string())?;
    stage.decode(req.seconds)
}

fn musicgen(req: &Request, stage: &super::Stage) -> Result<(), String> {
    let dir = std::env::var("PUSHER_MUSICGEN_DIR")
        .ok()
        .filter(|d| Path::new(d).is_absolute() && Path::new(d).is_dir())
        .ok_or(
            "Set PUSHER_MUSICGEN_DIR to a local MusicGen model directory. Nothing was downloaded.",
        )?;
    let python = std::env::var("PUSHER_MUSICGEN_PYTHON").unwrap_or_else(|_| "python3".into());
    let args = [
        python,
        "-I".into(),
        "-c".into(),
        include_str!("generate.py").into(),
        dir,
        req.prompt.into(),
        req.seconds.to_string(),
        stage.wav().display().to_string(),
    ];
    let result = crate::runner::run_argv(&args, Duration::from_secs(540))
        .map_err(|_| "MusicGen could not start or timed out.")?;
    if result.code != Some(0) {
        return Err("MusicGen failed. Check your Python environment, local safetensors and available memory.".into());
    }
    Ok(())
}

pub(crate) fn generate(
    data: &Path,
    ws: i64,
    library: &Path,
    o: &Map<String, Value>,
) -> Result<Value, String> {
    let req = request(data, ws, o)?;
    let stage = super::Stage::new(library)?;
    match req.provider {
        "lyria" => lyria(data, &req, &stage)?,
        _ => musicgen(&req, &stage)?,
    }
    stage.publish(library, req.provider, None)
}

#[test]
fn lyria_extracts_audio_not_text_or_images() {
    let mut result = json!({"candidates":[{"content":{"parts":[{"text":"music"},{"inlineData":{"mimeType":"image/png","data":"YWJj"}}]}}]});
    assert!(clip(&result).is_err());
    result["candidates"][0]["content"]["parts"][1]["inlineData"]["mimeType"] = json!("audio/mpeg");
    assert_eq!(clip(&result).unwrap(), b"abc");
}
