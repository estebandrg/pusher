use super::*;
use pusher_core::creative::{Profile, SPEAKERS};
use std::{fs, time::Duration};

fn language(id: &str) -> &'static str {
    match id.as_bytes().first() {
        Some(b'e') => "es",
        Some(b'b') => "en-gb",
        Some(b'f') => "fr-fr",
        Some(b'i') => "it",
        Some(b'p') => "pt-br",
        _ => "en-us",
    }
}
pub(super) fn get(id: &str) -> Result<Value, String> {
    if !SPEAKERS.contains(&id) {
        return Err("Unknown Kokoro speaker. Use voice.search or 'default' for narration.".into());
    }
    Ok(
        json!({"id":id,"title":id,"languages":[&language(id)[..2]],"author":"Kokoro","description":"Local ONNX voice","tags":["offline"]}),
    )
}
pub(super) fn search(query: &str, lang: &str, mine: bool, page: u32) -> Result<Value, String> {
    if page == 0 {
        return Err("The page must be a number from 1.".into());
    }
    let query = query.trim().to_lowercase();
    let voices: Vec<_> = SPEAKERS
        .iter()
        .filter(|id| !mine && id.contains(&query) && language(id).starts_with(&lang.to_lowercase()))
        .map(|id| get(id))
        .collect::<Result<_, _>>()?;
    let total = voices.len();
    Ok(json!({"voices":if page==1{voices}else{vec![]},"page":page,"total":total,"has_more":false}))
}

struct Temp(PathBuf);
impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
fn run(args: Vec<String>) -> Result<(), String> {
    let out = crate::runner::run_argv(&args, Duration::from_secs(300))
        .map_err(|e| format!("Kokoro: {e}"))?;
    if out.code != Some(0) {
        return Err(format!(
            "Kokoro: {}. Check kokoro-onnx, espeak-ng and FFmpeg. No Fish request was made.",
            out.stderr
                .lines()
                .last()
                .unwrap_or("local synthesis failed")
                .chars()
                .take(240)
                .collect::<String>()
        ));
    }
    Ok(())
}

pub(super) fn create(
    profile: &Profile,
    library: &Path,
    r: &CreateRequest,
) -> Result<Value, String> {
    let id = match r.voice.trim() {
        "" | "default" => profile.get("speaker"),
        id => id,
    };
    let voice = get(id)?;
    if r.model
        .as_deref()
        .is_some_and(|m| m != "kokoro" && m != "kokoro-v1.0")
    {
        return Err(
            "Kokoro is selected. Omit model or change provider in Models → Voiceover.".into(),
        );
    }
    let lang = language(id);
    if !r.language.is_empty() && !lang.starts_with(&r.language.to_lowercase()) {
        return Err(format!(
            "Kokoro speaker {id} speaks {lang}. Choose a matching speaker with voice.search."
        ));
    }
    let root = std::env::var_os("PUSHER_KOKORO_DIR")
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME").map(|p| PathBuf::from(p).join(".cache/hyperframes/tts"))
        })
        .ok_or("Set PUSHER_KOKORO_DIR to the local model directory.")?;
    let model = root.join("models/kokoro-v1.0.onnx");
    let bank = root.join("voices/voices-v1.0.bin");
    if !root.is_absolute() || !model.is_file() || !bank.is_file() {
        return Err(format!(
            "Kokoro needs {} and {}. No download or Fish fallback.",
            model.display(),
            bank.display()
        ));
    }
    let python = interpreter(
        std::env::var("PUSHER_KOKORO_PYTHON").ok(),
        std::env::var_os("HOME").map(PathBuf::from),
    );
    let alignment = if profile.get("alignment") == "whisper" {
        let model = std::env::var_os("PUSHER_WHISPER_MODEL").map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|p|PathBuf::from(p).join(".local/share/pusher-whisper/model")))
            .filter(|p|p.is_absolute() && p.join("model.bin").is_file())
            .ok_or("Whisper timing requires a local faster-whisper model. Set PUSHER_WHISPER_MODEL or choose Estimated in Models → Voiceover.")?;
        let interpreter = std::env::var("PUSHER_WHISPER_PYTHON").unwrap_or_else(|_| python.clone());
        Some(vec![
            interpreter,
            "-c".into(),
            include_str!("whisper.py").into(),
            model.display().to_string(),
            lang.into(),
        ])
    } else {
        None
    };
    synthesize(
        library,
        r,
        voice,
        alignment,
        vec![
            python,
            "-c".into(),
            include_str!("kokoro.py").into(),
            model.display().to_string(),
            bank.display().to_string(),
            id.into(),
            r.speed.unwrap_or(1.).to_string(),
            lang.into(),
        ],
    )
}

fn interpreter(configured: Option<String>, home: Option<PathBuf>) -> String {
    if let Some(python) = configured {
        return python;
    }
    home.filter(|dir| dir.is_absolute())
        .map(|dir| dir.join(".local/share/pusher-kokoro/venv/bin/python"))
        .filter(|python| python.is_file())
        .and_then(|python| python.into_os_string().into_string().ok())
        .unwrap_or_else(|| "python3".into())
}

#[test]
fn kokoro_uses_the_private_interpreter_unless_overridden() {
    let (home, _) = super::tests::dirs();
    let local = home.join(".local/share/pusher-kokoro/venv/bin/python");
    assert_eq!(interpreter(None, Some(home.clone())), "python3");
    fs::create_dir_all(local.parent().unwrap()).unwrap();
    fs::write(&local, []).unwrap();
    assert_eq!(
        interpreter(None, Some(home.clone())),
        local.to_str().unwrap()
    );
    assert_eq!(
        interpreter(Some("/custom/python".into()), Some(home.clone())),
        "/custom/python"
    );
    super::tests::cleanup(&home);
}

fn synthesize(
    library: &Path,
    r: &CreateRequest,
    voice: Value,
    alignment: Option<Vec<String>>,
    mut argv: Vec<String>,
) -> Result<Value, String> {
    use std::os::unix::fs::DirBuilderExt;
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let path = std::env::temp_dir().join(format!("pusher-kokoro-{}-{stamp}", std::process::id()));
    fs::DirBuilder::new()
        .mode(0o700)
        .create(&path)
        .map_err(|e| e.to_string())?;
    let _guard = Temp(path.clone());
    fs::write(path.join("script.txt"), r.text.trim()).map_err(|e| e.to_string())?;
    argv.push(path.display().to_string());
    run(argv)?;
    if let Some(mut align) = alignment {
        align.push(path.display().to_string());
        run(align).map_err(|e| {
            format!("Whisper alignment failed. Verify faster-whisper and the local model: {e}")
        })?;
    }
    let side: Value =
        serde_json::from_slice(&fs::read(path.join("timing.json")).map_err(|e| e.to_string())?)
            .map_err(|e| e.to_string())?;
    if !side["duration"].as_f64().is_some_and(|d| d > 0.)
        || !side["words"].as_array().is_some_and(|w| !w.is_empty())
    {
        return Err("Kokoro returned no timings.".into());
    }
    pusher_core::audio::parse_sidecar(&side.to_string())?;
    let file = path.join(format!("voice.{}", r.format));
    if r.format != "wav" {
        run(vec![
            "ffmpeg".into(),
            "-nostdin".into(),
            "-v".into(),
            "error".into(),
            "-i".into(),
            path.join("voice.wav").display().to_string(),
            file.display().to_string(),
        ])?;
    }
    let audio = fs::read(file).map_err(|e| e.to_string())?;
    if audio.is_empty() {
        return Err("Kokoro returned no audio.".into());
    }
    save(library, r, &audio, side, voice, "kokoro-v1.0")
}

#[test]
fn local_narration_persists_an_audio_pair_without_overwriting_a_sidecar() {
    let (data, lib) = super::tests::dirs();
    let req = CreateRequest {
        text: "Hola".into(),
        voice: "default".into(),
        model: None,
        format: "mp3".into(),
        speed: None,
        language: "es".into(),
        folder: String::new(),
        name: String::new(),
    };
    fs::write(lib.join("hola.words.json"), "existing").unwrap();
    let fixture = r#"import sys, wave, pathlib
p = pathlib.Path(sys.argv[1])
assert (p / 'script.txt').read_text() == 'Hola'
with wave.open(str(p / 'voice.wav'), 'wb') as w:
    w.setparams((1,2,24000,0,'NONE',''))
    w.writeframes(bytes(48000))
(p / 'timing.json').write_text('{"duration":1,"timing":"estimated","words":[{"text":"Hola","start":0,"end":1}]}')
"#;
    let result = synthesize(
        &lib,
        &req,
        get("ef_dora").unwrap(),
        None,
        vec!["python3".into(), "-c".into(), fixture.into()],
    )
    .unwrap();
    assert_eq!(result["timing"], "estimated");
    assert_eq!(result["audio"], "hola-2.mp3");
    assert_eq!(
        fs::read_to_string(lib.join("hola.words.json")).unwrap(),
        "existing"
    );
    assert!(
        crate::variant_audio::parse_voice(
            &lib,
            &json!({"file":result["audio"],"words_file":result["words_file"]})
        )
        .is_ok()
    );
    super::tests::cleanup(&data);
}

#[test]
fn whisper_aligns_original_words_and_rejects_unrelated_speech() {
    let test = r#"
import sys, types, runpy, tempfile, pathlib, json
from types import SimpleNamespace as NS
class Whisper:
    def __init__(self, model, **kw):
        assert kw['local_files_only'] and kw['device']=='cpu'
    def transcribe(self, wav, **options):
        assert options['word_timestamps'] and options['language']=='es'
        return [NS(words=[NS(start=.12,end=.37,word=' hola'),NS(start=.47,end=.84,word=' mundo')])], None
sys.modules['faster_whisper']=NS(WhisperModel=Whisper)
with tempfile.TemporaryDirectory() as td:
    d=pathlib.Path(td)
    (d/'timing.json').write_text(json.dumps(dict(duration=1,words=[dict(text='¡Hola'),dict(text='mundo!')])))
    sys.argv=['align',td,'es',td]
    exec(PROGRAM, {})
    result=json.loads((d/'timing.json').read_text())
    assert result['words'][1]==dict(text='mundo!',start=.47,end=.84)
    assert result['timing']=='whisper'
    (d/'timing.json').write_text(json.dumps(dict(duration=1,words=[dict(text='unexpected')])))
    try: exec(PROGRAM,{})
    except ValueError: pass
    else: raise AssertionError("unrelated speech accepted")
"#;
    let source = format!("PROGRAM={}\n{test}", json!(include_str!("whisper.py")));
    run(vec!["python3".into(), "-c".into(), source]).unwrap();
}
