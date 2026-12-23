//! Procedural instrumentals and explicitly selected music engines.
mod generated;
use crate::flow;
pub(crate) use generated::{generate, request};
use serde_json::{Map, Value, json};
use std::{f64::consts::TAU, fs, io::Write, path::Path};

const RATE: u32 = 24_000;

fn tone(midi: i32, t: f64) -> f64 {
    let hz = 440. * 2f64.powf((midi - 69) as f64 / 12.);
    let phase = TAU * hz * t;
    phase.sin() + 0.17 * (phase * 2.001).sin() + 0.06 * (phase * 3.).sin()
}

fn score(mood: &str, seconds: f64, bpm: i64) -> Result<Vec<u8>, String> {
    let (roots, thirds, drive) = match mood {
        "orbit" => ([45, 41, 48, 43], [3, 4, 4, 4], 0.6),
        "lift" => ([48, 43, 45, 41], [4, 4, 3, 4], 1.),
        "dusk" => ([38, 34, 41, 36], [3, 4, 4, 4], 0.12),
        _ => return Err("Choose orbit, lift or dusk.".into()),
    };
    let count = (RATE as f64 * seconds).round() as u32;
    let mut bytes = Vec::with_capacity(44 + count as usize * 2);
    bytes.extend(b"RIFF");
    bytes.extend((36 + count * 2).to_le_bytes());
    bytes.extend(b"WAVEfmt ");
    bytes.extend(16u32.to_le_bytes());
    for n in [1u16, 1] {
        bytes.extend(n.to_le_bytes());
    }
    for n in [RATE, RATE * 2] {
        bytes.extend(n.to_le_bytes());
    }
    for n in [2u16, 16] {
        bytes.extend(n.to_le_bytes());
    }
    bytes.extend(b"data");
    bytes.extend((count * 2).to_le_bytes());
    let beat = 60. / bpm as f64;
    for i in 0..count {
        if i % 8192 == 0 {
            crate::stop::check()?;
        }
        let t = i as f64 / RATE as f64;
        let bar = (t / (4. * beat)) as usize % 4;
        let chord_time = t % (4. * beat);
        let phase = t % beat;
        let root = roots[bar];
        let third = thirds[bar];
        let pad = [0, third, 7, 14]
            .iter()
            .map(|n| tone(root + n + 12, chord_time))
            .sum::<f64>()
            * (chord_time * 6.).min(1.)
            * ((4. * beat - chord_time) * 4.).min(1.);
        let arp = [0, 7, 12, third, 7, 14, 12, 7][(t * 2. / beat) as usize % 8];
        let pluck_time = t % (beat * 0.5);
        let pluck = tone(root + arp + 24, pluck_time)
            * (-11. * pluck_time).exp()
            * (pluck_time * 180.).min(1.)
            * ((beat * 0.5 - pluck_time) * 100.).min(1.);
        let kick =
            (TAU * (48. * phase + 2.5 * (1. - (-34. * phase).exp()))).sin() * (-17. * phase).exp();
        let bass = tone(root, phase) * (-3. * phase).exp() * ((beat - phase) * 90.).min(1.);
        let envelope = (t * 20.).min(1.) * ((seconds - t) * 2.).min(1.);
        let sample = (0.075 * pad + 0.14 * bass + 0.16 * pluck + drive * 0.33 * kick) * envelope;
        bytes.extend(((sample.tanh() * 30_000.) as i16).to_le_bytes());
    }
    Ok(bytes)
}

pub(crate) fn create(library: &Path, o: &Map<String, Value>) -> Result<Value, String> {
    flow::only(o, &["mood", "bpm", "duration"])?;
    let mood = match flow::opt_text(o, "mood")? {
        "" => "orbit",
        m => m,
    };
    let bpm = if o.contains_key("bpm") {
        flow::int(o, "bpm")?
    } else {
        96
    };
    if !(50..=180).contains(&bpm) {
        return Err("bpm must be 50–180.".into());
    }
    let seconds = o
        .get("duration")
        .and_then(Value::as_f64)
        .filter(|d| (1.0..=60.).contains(d))
        .ok_or("duration must be 1–60 seconds.")?;
    let audio = score(mood, seconds, bpm)?;
    let id: String = crate::tiktok::random_bytes(10)?
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    let name = format!("{mood}-{bpm}-{id}.wav");
    let scratch = library.join(format!(".{id}.part"));
    let mut file = fs::File::create_new(&scratch).map_err(|e| e.to_string())?;
    let result = (|| {
        file.write_all(&audio).map_err(|e| e.to_string())?;
        crate::stop::check()?;
        fs::hard_link(&scratch, library.join(&name)).map_err(|e| e.to_string())
    })();
    let _ = fs::remove_file(scratch);
    result?;
    Ok(
        json!({"file":name,"source":"Pusher procedural","duration":seconds,"bpm":bpm,"beat_seconds":60./bpm as f64,"mood":mood}),
    )
}

/// Decode into private scratch and expose only a complete, probed track.
pub(crate) struct Stage {
    pub dir: std::path::PathBuf,
    id: String,
}
impl Drop for Stage {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}
impl Stage {
    pub fn new(library: &Path) -> Result<Self, String> {
        use std::os::unix::fs::DirBuilderExt;
        let id = crate::tiktok::random_bytes(12)?
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>();
        let dir = library.join(format!(".audio-{id}"));
        fs::DirBuilder::new()
            .mode(0o700)
            .create(&dir)
            .map_err(|e| e.to_string())?;
        Ok(Self { dir, id })
    }
    pub fn wav(&self) -> std::path::PathBuf {
        self.dir.join("track.wav")
    }
    pub fn decode(&self, seconds: i64) -> Result<(), String> {
        let out = crate::stop::output(
            std::process::Command::new("ffmpeg")
                .args([
                    "-nostdin",
                    "-v",
                    "error",
                    "-protocol_whitelist",
                    "file,pipe",
                    "-f",
                    "mp3",
                    "-i",
                ])
                .arg(self.dir.join("clip.mp3"))
                .args([
                    "-t",
                    &seconds.to_string(),
                    "-ac",
                    "2",
                    "-ar",
                    "44100",
                    "-c:a",
                    "pcm_s16le",
                ])
                .arg(self.wav()),
        )
        .map_err(|_| "Cannot start ffmpeg.")?;
        if !out.status.success() {
            return Err("Could not decode the downloaded MP3.".into());
        }
        Ok(())
    }
    pub fn publish(
        &self,
        library: &Path,
        source: &str,
        credit: Option<&Value>,
    ) -> Result<Value, String> {
        let probe = crate::compose::probe(&self.wav())?;
        if !probe.has_audio || !probe.duration.is_finite() || probe.duration <= 0. {
            return Err("The track contains no audio.".into());
        }
        crate::stop::check()?;
        let file = format!("{source}-{}.wav", self.id);
        let sidecar = library.join(format!("{file}.credit.json"));
        if let Some(info) = credit {
            let tmp = self.dir.join("credit.json");
            fs::write(&tmp, info.to_string())
                .and_then(|_| fs::hard_link(tmp, &sidecar))
                .map_err(|e| e.to_string())?;
        }
        if let Err(e) = fs::hard_link(self.wav(), library.join(&file)) {
            if credit.is_some() {
                let _ = fs::remove_file(sidecar);
            }
            return Err(e.to_string());
        }
        Ok(json!({"file":file,"duration":probe.duration,"source":source,"credit":credit}))
    }
}
