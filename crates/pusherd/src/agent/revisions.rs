use super::*;
#[test]
fn interactive_board_round_trips_and_renders_without_another_model_call() {
    use super::tests::{Script, act, ctx, ok_check, scratch, steps, store};
    let base = scratch("versions");
    let db = store();
    std::fs::write(
        base.join("creative.json"),
        r#"{"storyboard":"interactive","review":"off"}"#,
    )
    .unwrap();
    let spec = json!({"title":"Orbit","scenes":[{"id":"intro","duration":2,"html":"Hello"},{"id":"end","duration":2,"html":"Bye"}]});
    let runner = Script::new(vec![
        act("Orbit", vec![("create_video", spec)]),
        act("Preview", vec![]),
    ]);
    let c = ctx(&db, runner, &base, ok_check());
    run(&c);
    let cards = steps(&c);
    let card = &cards.iter().find(|s| s["tool"] == "create_video").unwrap()["data"];
    assert_eq!(card["render_state"], "storyboard");
    assert!(lock(&db).claim_next().unwrap().is_none());
    let id = card["revision"].as_str().unwrap();
    let changed = resolve(
        &c,
        &json!({"revision":id,"scene":"intro","changes":{"duration":3}}),
    )
    .unwrap();
    assert_eq!(changed["scenes"][0]["duration"], 3);
    assert_eq!(changed["scenes"][1]["html"], "Bye");
    assert!(resolve(&c, &json!({"revision":"../bad"})).is_err());
    let mut direct = ctx(&db, Script::new(vec![]), &base, ok_check());
    direct.message = format!("/render {id}");
    run(&direct);
    let (_, job) = lock(&db).claim_next().unwrap().unwrap();
    assert!(
        std::fs::read_to_string(job.project_dir.join("index.html"))
            .unwrap()
            .contains("data-duration=\"4\"")
    );
    direct.ws = 2;
    assert!(resolve(&direct, &json!({"revision":id})).is_err());
    std::fs::remove_dir_all(base).unwrap();
}

use pusher_core::creative::Profile;
use std::fs;
use std::io::Write;

pub(super) fn directory(ctx: &Ctx) -> PathBuf {
    Profile::path(&ctx.videos_base, ctx.ws).with_file_name("creative-revisions")
}
pub(super) fn read(ctx: &Ctx, id: &str) -> Result<Value, String> {
    let valid = |part: &str| {
        !part.is_empty() && part.len() <= 20 && part.bytes().all(|b| b.is_ascii_digit())
    };
    if !id
        .split_once('-')
        .is_some_and(|(job, n)| valid(job) && valid(n))
    {
        return Err("Use a revision ID from this workspace.".into());
    }
    let path = directory(ctx).join(format!("{id}.json"));
    let meta = fs::symlink_metadata(&path).map_err(|_| "Revision not found in this workspace.")?;
    if !meta.is_file() || meta.len() > 1_000_000 {
        return Err("Invalid revision.".into());
    }
    let value: Value = serde_json::from_slice(&fs::read(path).map_err(|e| e.to_string())?)
        .map_err(|e| e.to_string())?;
    if !value["source"].is_object() || value["workspace"] != ctx.ws || value["revision"] != id {
        return Err("Invalid workspace revision.".into());
    }
    Ok(value)
}

/// Store the actual recording reference, never another paid synthesis request.
pub(super) fn save(ctx: &Ctx, n: usize, input: &Value, data: &mut Value) -> Result<(), String> {
    let mut source = input.clone();
    let voice = &data["voice"];
    if voice["file"].is_string() {
        source["audio"]["voice"] = json!({"file":voice["file"],"words_file":voice["words_file"]});
    }
    let id = format!("{}-{n}", ctx.job);
    let record = json!({"workspace":ctx.ws,"source":source,"revision":id,"created":(ctx.now)(),"canvas":data["canvas"],"board":data["storyboard"]});
    let bytes = serde_json::to_vec(&record).map_err(|e| e.to_string())?;
    if bytes.len() > 1_000_000 {
        return Err("This revision exceeds 1 MB.".into());
    }
    let dir = directory(ctx);
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let path = dir.join(format!("{id}.json"));
    let mut file =
        fs::File::create_new(&path).map_err(|e| format!("Cannot create revision: {e}"))?;
    if let Err(e) = file.write_all(&bytes).and_then(|_| file.sync_all()) {
        let _ = fs::remove_file(path);
        return Err(e.to_string());
    }
    data["revision"] = json!(id);
    data["parent"] = source["parent"].clone();
    Ok(())
}

pub(super) fn resolve(ctx: &Ctx, args: &Value) -> Result<Value, String> {
    let Some(id) = args.get("revision") else {
        return Ok(args.clone());
    };
    let id = id.as_str().ok_or("revision must be a string")?;
    flow::only(
        args.as_object().unwrap(),
        &[
            "revision", "scene", "changes", "title", "audio", "assets", "css",
        ],
    )?;
    let mut source = read(ctx, id)?["source"].take();
    source["parent"] = json!(id);
    for k in ["title", "audio", "assets", "css"] {
        if let Some(v) = args.get(k) {
            source[k] = v.clone();
        }
    }
    if args.get("scene").is_some() || args.get("changes").is_some() {
        let key = arg_str(args, "scene")?;
        let changes = args["changes"]
            .as_object()
            .ok_or("changes must be an object")?;
        flow::only(
            changes,
            &["title", "duration", "html", "css", "script", "word", "beat"],
        )?;
        let shot = source["scenes"]
            .as_array_mut()
            .and_then(|ss| ss.iter_mut().find(|s| s["id"] == key))
            .ok_or("Scene not found in that revision.")?;
        for (k, v) in changes {
            if v.is_null() {
                shot.as_object_mut().ok_or("Invalid scene")?.remove(k);
            } else {
                shot[k] = v.clone();
            }
        }
    }
    Ok(source)
}

pub(super) fn render(ctx: &Ctx, id: &str) -> Result<String, String> {
    let step = ctx.begin("create_video", "Render storyboard", None, json!({}));
    let mut videos = crate::agent_video::VideoTurn::default();
    match dispatch(
        ctx,
        step,
        "create_video",
        &json!({"revision":id}),
        &mut videos,
    ) {
        Ok((detail, data)) => {
            ctx.update(step, "done", detail.as_deref(), Some(data));
            Ok(detail.unwrap_or_else(|| "Render started.".into()))
        }
        Err(f) => {
            ctx.update(step, "failed", Some(&f.msg), f.data);
            Err(f.msg)
        }
    }
}
