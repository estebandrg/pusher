//! The audio side of the composition: tracks, ducking, captions, length, and the plan-less page.

use super::*;
use pusher_core::audio::{AudioPlan, Music, Sfx, Voice, Word};

fn p(kind: Kind, dur: f64, audio: bool) -> Probe {
    Probe { kind, extension: match kind { Kind::Image => "png", Kind::Video => "mp4", Kind::Audio => "mp3" }.into(), duration: dur, has_audio: audio }
}

fn w(text: &str, start: f64, end: f64) -> Word {
    Word { text: text.into(), start, end }
}

/// Durations by file stem: voice 10 s, music 90 s, effects 1.5 s, the rest 3 s.
fn fake_probe(path: &Path) -> Result<Probe, String> {
    let (kind, extension) = kind_of(path).ok_or("unsupported")?;
    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("");
    let duration = if stem.starts_with("voice") { 10.0 } else if stem.starts_with("music") { 90.0 } else if stem.starts_with("sfx") { 1.5 } else if stem.starts_with("long") { 80.0 } else { 3.0 };
    Ok(Probe { kind, extension, duration, has_audio: kind == Kind::Audio })
}

fn scratch(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("pusher-compose-audio-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d
}

fn touch(dir: &Path, name: &str) -> PathBuf {
    let f = dir.join(name);
    fs::write(&f, b"x").unwrap();
    f
}

fn plan_with(dir: &Path) -> AudioPlan {
    AudioPlan {
        voice: Some(Voice { file: touch(dir, "voice one.mp3"), words: vec![w("Hola", 1.0, 1.4), w("mundo", 1.5, 2.0), w("hoy", 6.0, 6.5)], duration: 10.0 }),
        music: Some(Music::new(touch(dir, "music bed.mp3"))),
        sfx: vec![Sfx { file: touch(dir, "sfx pop.wav"), at: 2.5, volume: 0.8 }],
        captions: true,
    }
}

#[test]
fn without_a_plan_the_page_is_what_it_was() {
    let media = [p(Kind::Image, 3.0, false), p(Kind::Audio, 90.0, true)];
    let pl = plan("Hook", &["Beat".into()], &media).unwrap();
    let names = ["asset-1.png".to_owned(), "asset-2.mp3".to_owned()];
    let page = html(&pl, &names);
    assert_eq!(page, html_with(&pl, &names, None));
    assert!(page.contains("<audio id=\"music\" class=\"clip\" src=\"assets/asset-2.mp3\" data-start=\"0\" data-duration=\"3\" data-track-index=\"5\" data-volume=\"1\"></audio>\n"), "{page}");
    for absent in ["id=\"voice\"", "data-automation", "caption", "sfx", "data-fade"] {
        assert!(!page.contains(absent), "{absent} must not appear without a plan");
    }
    assert!(page.contains("data-composition-id=\"main\" data-start=\"0\" data-duration=\"3\""));
    assert!(!page.contains(AUDIO_PLAN_MARKER), "a legacy page (even with a template soundtrack) carries no plan marker");
    assert_eq!(plan_min("Hook", &["Beat".into()], &media, 0.0).unwrap(), pl);
}

#[test]
fn a_plan_less_build_is_identical_to_the_old_build() {
    let dir = scratch("same");
    let (img, snd) = (touch(&dir, "a.png"), touch(&dir, "b.mp3"));
    let (a, pa) = build_project(&dir.join("one"), 1, "Hook", &[], &[img.clone(), snd.clone()], &fake_probe).unwrap();
    let (b, pb) = build_project_with_audio(&dir.join("two"), 1, "Hook", &[], &[img, snd], None, &fake_probe).unwrap();
    assert_eq!(pa, pb);
    assert_eq!(fs::read_to_string(a.join("index.html")).unwrap(), fs::read_to_string(b.join("index.html")).unwrap());
    assert_eq!(fs::read_dir(a.join("assets")).unwrap().count(), 2);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn every_track_is_in_the_page_with_its_attributes() {
    let dir = scratch("tracks");
    let img = touch(&dir, "a.png");
    let audio = plan_with(&dir);
    let (project, pl) = build_project_with_audio(&dir.join("out"), 3, "Hook", &["Beat".into()], &[img], Some(&audio), &fake_probe).unwrap();
    let page = fs::read_to_string(project.join("index.html")).unwrap();
    assert!(page.contains(&format!("data-no-timeline {AUDIO_PLAN_MARKER}>")), "a page with an audio plan says so: {page}");
    assert_eq!(pl.total, 10.6, "the voice (10 s) plus the 0.6 s tail beats the 3 s template");
    assert_eq!(pl.visuals[0].duration, 10.6, "the picture is held for the whole voice");
    assert!(page.contains("data-composition-id=\"main\" data-start=\"0\" data-duration=\"10.6\""), "{page}");
    assert!(page.contains("<audio id=\"voice\" class=\"clip\" src=\"assets/voice.mp3\" data-start=\"0\" data-duration=\"10\" data-track-index=\"6\" data-volume=\"1\"></audio>"), "{page}");
    assert!(page.contains("<audio id=\"music\" class=\"clip\" src=\"assets/music.mp3\" data-start=\"0\" data-duration=\"10.6\" data-track-index=\"5\" data-volume=\"0.35\" data-fade-in=\"0.5\" data-fade-out=\"1\" data-automation='"), "{page}");
    assert!(page.contains("<audio id=\"sfx0\" class=\"clip\" src=\"assets/sfx-1.wav\" data-start=\"2.5\" data-duration=\"1.5\" data-track-index=\"7\" data-volume=\"0.8\"></audio>"), "{page}");
    // Ducking: full level (1 of the clip volume) until just before "Hola", 0.14/0.35 = 0.4 while speaking.
    let lane = page.split("data-automation='").nth(1).unwrap().split('\'').next().unwrap();
    let v: serde_json::Value = serde_json::from_str(lane).unwrap();
    assert_eq!((v["version"].as_i64(), v["lanes"][0]["target"].as_str()), (Some(1), Some("volume")));
    let pts: Vec<(f64, f64)> = v["lanes"][0]["points"].as_array().unwrap().iter().map(|p| (p["t"].as_f64().unwrap(), p["v"].as_f64().unwrap())).collect();
    assert_eq!(pts, [(0.0, 1.0), (0.75, 1.0), (1.0, 0.4), (2.0, 0.4), (2.25, 1.0), (5.75, 1.0), (6.0, 0.4), (6.5, 0.4), (6.75, 1.0)]);
    // Captions timed by the words, on a glowing white style placed above the TikTok interface.
    assert!(page.contains("class=\"caption clip\" data-start=\"1\"") && page.contains("data-duration=\"1.15\" data-track-index=\"100\">Hola mundo</div>") && page.contains("data-start=\"6\" data-duration=\"0.65\" data-track-index=\"101\">hoy</div>"), "{page}");
    assert!(page.contains(".caption {") && page.contains("color: #fff") && page.contains("text-shadow: 0 0 10px #f65e9f"));
    for f in ["voice.mp3", "music.mp3", "sfx-1.wav", "asset-1.png"] {
        assert!(project.join("assets").join(f).is_file(), "{f}");
    }
    assert!(!page.contains("voice one") && !page.contains("sfx pop"), "file names with spaces never reach the page");
    assert!(!page.contains("http"));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn captions_appear_only_when_asked_and_a_longer_template_keeps_its_length() {
    let dir = scratch("nocap");
    let mut audio = plan_with(&dir);
    audio.captions = false;
    audio.music = None;
    audio.sfx.clear();
    audio.voice.as_mut().unwrap().duration = 4.0;
    let media: Vec<PathBuf> = (1..=2).map(|i| touch(&dir, &format!("clip{i}.mp4"))).collect();
    // The fake probe says every clip is 3 s, so the template is 6 s; the voice file is 10 s.
    let (project, pl) = build_project_with_audio(&dir.join("out"), 1, "Hook", &[], &media, Some(&audio), &fake_probe).unwrap();
    let page = fs::read_to_string(project.join("index.html")).unwrap();
    assert!(!page.contains("caption") && !page.contains("id=\"music\"") && !page.contains("sfx"), "{page}");
    assert_eq!(pl.total, 10.6);
    // A voice shorter than the template leaves the template length alone.
    let short = scratch("short");
    let mut audio = plan_with(&short);
    audio.voice.as_mut().unwrap().file = touch(&short, "voice-short.mp3");
    let probe = |q: &Path| -> Result<Probe, String> { let mut r = fake_probe(q)?; if q.to_string_lossy().contains("voice-short") { r.duration = 2.0; } Ok(r) };
    audio.voice.as_mut().unwrap().duration = 2.0;
    audio.voice.as_mut().unwrap().words = vec![w("hola", 0.0, 1.0)];
    audio.sfx.clear();
    let (_, pl) = build_project_with_audio(&short.join("out"), 1, "Hook", &[], &[touch(&short, "a.png")], Some(&audio), &probe).unwrap();
    assert_eq!(pl.total, 3.0);
    let _ = (fs::remove_dir_all(&dir), fs::remove_dir_all(&short));
}

#[test]
fn the_template_music_is_ducked_when_a_voice_comes_without_its_own_music() {
    let dir = scratch("tpl");
    let mut audio = plan_with(&dir);
    audio.music = None;
    audio.captions = false;
    let (project, _) = build_project_with_audio(&dir.join("out"), 1, "Hook", &[], &[touch(&dir, "a.png"), touch(&dir, "template.mp3")], Some(&audio), &fake_probe).unwrap();
    let page = fs::read_to_string(project.join("index.html")).unwrap();
    assert!(page.contains("src=\"assets/asset-2.mp3\"") && page.contains("data-volume=\"0.35\"") && page.contains("data-automation='"), "{page}");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn music_without_a_voice_has_no_ducking_and_a_bad_plan_builds_nothing() {
    let dir = scratch("bad");
    let img = touch(&dir, "a.png");
    let out = dir.join("out");
    let music_only = AudioPlan { music: Some(Music::new(touch(&dir, "music.mp3"))), ..Default::default() };
    let (project, _) = build_project_with_audio(&out, 1, "Hook", &[], &[img.clone()], Some(&music_only), &fake_probe).unwrap();
    let page = fs::read_to_string(project.join("index.html")).unwrap();
    assert!(page.contains("data-volume=\"0.35\"") && !page.contains("data-automation") && !page.contains("id=\"voice\""), "{page}");
    assert!(page.contains(AUDIO_PLAN_MARKER), "music alone is a plan with sound");
    // A plan with nothing to play promises no sound.
    let (empty, _) = build_project_with_audio(&out, 9, "Hook", &[], &[img.clone()], Some(&AudioPlan::default()), &fake_probe).unwrap();
    assert!(!fs::read_to_string(empty.join("index.html")).unwrap().contains(AUDIO_PLAN_MARKER));

    let err = |a: &AudioPlan, id: i64| {
        let e = build_project_with_audio(&out, id, "Hook", &[], &[img.clone()], Some(a), &fake_probe).unwrap_err();
        assert!(!out.join(format!("variant-{id}")).exists(), "nothing is left behind: {e}");
        e
    };
    let mut a = plan_with(&dir);
    a.sfx[0].at = 11.0;
    assert!(err(&a, 2).contains("Sound effect 1 starts at 11 s, after the video ends"));
    let mut a = plan_with(&dir);
    a.music.as_mut().unwrap().volume = 5.0;
    assert!(err(&a, 3).contains("Music volume must be between 0 and 3.98"));
    let mut a = plan_with(&dir);
    a.voice.as_mut().unwrap().file = touch(&dir, "picture.png");
    assert!(err(&a, 4).contains("The voiceover is not a sound file"));
    let mut a = plan_with(&dir);
    a.music.as_mut().unwrap().file = dir.join("music.xyz");
    assert!(err(&a, 5).contains("The music cannot be used"), "an unusable music file is reported");
    let mut a = plan_with(&dir);
    a.voice.as_mut().unwrap().file = touch(&dir, "long-voice.mp3");
    let e = err(&a, 6);
    assert!(e.contains("too long for a 60 s post"), "{e}");
    let mut a = plan_with(&dir);
    a.voice = None;
    assert!(err(&a, 7).contains("Captions need a voiceover"));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn a_longer_video_holds_the_last_picture_and_respreads_the_beats() {
    let media = [p(Kind::Image, 3.0, false), p(Kind::Video, 4.0, false)];
    let pl = plan_min("h", &["a".into(), "b".into()], &media, 11.0).unwrap();
    assert_eq!(pl.visuals.iter().map(|v| (v.start, v.duration)).collect::<Vec<_>>(), [(0.0, 3.0), (3.0, 8.0)]);
    assert_eq!((pl.total, pl.texts[2].start, pl.texts[2].duration), (11.0, 5.5, 5.5));
    assert_eq!(plan_min("h", &[], &media, 2.0).unwrap().total, 7.0, "a minimum below the natural length changes nothing");
}

/// Real render with a generated voice and music: `cargo test -p pusherd -- --ignored a_real_render_carries_the_voice`.
#[test]
#[ignore]
fn a_real_render_carries_the_voice_music_and_captions() {
    use pusher_core::render::{Quality, RenderJob, Renderer};
    let dir = scratch("real");
    let ff = |args: &[&str], out: &Path| assert!(Command::new("ffmpeg").args(["-v", "error", "-y"]).args(args).arg(out).status().unwrap().success());
    let (img, voice, music, pop) = (dir.join("a.png"), dir.join("voice.mp3"), dir.join("music.mp3"), dir.join("sfx.wav"));
    ff(&["-f", "lavfi", "-i", "color=c=0x301040:s=360x640:d=1", "-frames:v", "1"], &img);
    ff(&["-f", "lavfi", "-i", "sine=f=330:d=5"], &voice);
    ff(&["-f", "lavfi", "-i", "sine=f=110:d=20"], &music);
    ff(&["-f", "lavfi", "-i", "sine=f=880:d=0.4"], &pop);
    let audio = AudioPlan {
        voice: Some(Voice { file: voice, words: vec![w("Esto", 0.5, 0.9), w("es", 1.0, 1.2), w("una", 1.3, 1.6), w("prueba", 1.7, 2.4), w("de", 3.0, 3.2), w("voz", 3.3, 3.8)], duration: 5.0 }),
        music: Some(Music::new(music)),
        sfx: vec![Sfx::new(pop, 1.0)],
        captions: true,
    };
    let (project, pl) = build_project_with_audio(&dir.join("projects"), 1, "Prueba", &[], &[img], Some(&audio), &probe).unwrap();
    assert_eq!(pl.total, 5.6);
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let renderer = crate::hyperframes::HyperFramesRenderer::new(root.join("tools/hyperframes/node_modules/.bin/hyperframes"));
    let out = dir.join("out.mp4");
    let res = renderer.render(&RenderJob { project_dir: project, output: out.clone(), quality: Quality::Draft, width: 1080, height: 1920 }).unwrap();
    assert!((res.duration_secs - 5.6).abs() < 0.2, "{}", res.duration_secs);
    let streams = Command::new("ffprobe").args(["-v", "error", "-select_streams", "a:0", "-show_entries", "stream=codec_type", "-of", "csv=p=0"]).arg(&out).output().unwrap();
    assert_eq!(String::from_utf8_lossy(&streams.stdout).trim(), "audio");
    let _ = fs::remove_dir_all(&dir);
}
