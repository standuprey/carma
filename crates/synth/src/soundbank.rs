//! Drum and Pad soundbank playback behind the [`Instrument`] boundary.
//!
//! A soundbank is loaded from the global library at plan time (bank entry,
//! sound entries and their 48 kHz WAV assets) into one stereo voice per
//! assigned MIDI key. Rendering is a pure function of (notes, window
//! position) like the tone double: note-on triggers the whole sample
//! one-shot, retriggers layer, the note's gate/off does not cut the sample,
//! and MIDI velocity does not scale it. Drum keys play their assigned sound
//! at native pitch; Pad keys pitch the bank's single sound by
//! `key - (sound.note ?? 60)` semitones with linear interpolation.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use config::library::{self, BankType, PluginEntry, PluginUi};
use interfaces::CHANNELS;
use serde_json::Value;

use crate::effect::ClapEffect;
use crate::{Instrument, TimedNote};

/// One assigned key's playable voice: the decoded stereo sample shared across
/// keys, its combined key × sound gain, its playback ratio (1.0 = native) and
/// its output length in frames.
#[derive(Clone)]
struct Voice {
    sample: Arc<Vec<f32>>,
    gain: f64,
    ratio: f64,
    frames: u64,
}

/// One activated effect plugin's loadable description, kept so a clone of a
/// planned soundbank can instantiate its own stateful plugin sessions.
#[derive(Clone)]
struct EffectSpec {
    path: PathBuf,
    ui: PluginUi,
    error_prefix: String,
}

#[derive(Clone, Default)]
struct ChainSpec {
    pad: Vec<EffectSpec>,
    keys: HashMap<u8, Vec<EffectSpec>>,
}

/// A chain of effect plugins owned by a dedicated worker thread (CLAP
/// instances are not `Send`). Audio is exchanged as owned buffers per window.
struct EffectWorker {
    tx: Option<std::sync::mpsc::Sender<Vec<f32>>>,
    rx: std::sync::mpsc::Receiver<Result<Vec<f32>, String>>,
    join: Option<std::thread::JoinHandle<()>>,
}

impl EffectWorker {
    fn start(specs: Vec<EffectSpec>) -> Result<Self, String> {
        let (req_tx, req_rx) = std::sync::mpsc::channel::<Vec<f32>>();
        let (rep_tx, rep_rx) = std::sync::mpsc::channel::<Result<Vec<f32>, String>>();
        let (ready_tx, ready_rx) = std::sync::mpsc::channel::<Result<(), String>>();
        let join = std::thread::Builder::new()
            .name("carma-effect-chain".into())
            .spawn(move || {
                let mut chain = Vec::with_capacity(specs.len());
                for spec in &specs {
                    match ClapEffect::load(&spec.path, &spec.ui) {
                        Ok(effect) => chain.push(effect),
                        Err(e) => {
                            let _ = ready_tx.send(Err(format!("{}: {e}", spec.error_prefix)));
                            return;
                        }
                    }
                }
                let _ = ready_tx.send(Ok(()));
                while let Ok(mut audio) = req_rx.recv() {
                    let mut error = None;
                    for effect in chain.iter_mut() {
                        if let Err(e) = effect.process(&mut audio) {
                            error = Some(e);
                            break;
                        }
                    }
                    let reply = match error {
                        Some(e) => Err(e),
                        None => Ok(audio),
                    };
                    if rep_tx.send(reply).is_err() {
                        break;
                    }
                }
            })
            .map_err(|e| format!("spawn effect chain worker: {e}"))?;
        match ready_rx.recv() {
            Ok(Ok(())) => Ok(Self {
                tx: Some(req_tx),
                rx: rep_rx,
                join: Some(join),
            }),
            Ok(Err(e)) => {
                let _ = join.join();
                Err(e)
            }
            Err(_) => {
                let _ = join.join();
                Err("effect chain worker exited before loading".to_string())
            }
        }
    }

    fn process(&mut self, audio: &mut [f32]) -> Result<(), String> {
        let request = audio.to_vec();
        self.tx
            .as_ref()
            .ok_or_else(|| "effect chain worker is shut down".to_string())?
            .send(request)
            .map_err(|_| "effect chain worker is gone".to_string())?;
        match self.rx.recv() {
            Ok(Ok(processed)) if processed.len() == audio.len() => {
                audio.copy_from_slice(&processed);
                Ok(())
            }
            Ok(Ok(_)) => Err("effect chain worker returned the wrong buffer length".into()),
            Ok(Err(e)) => Err(e),
            Err(_) => Err("effect chain worker exited".into()),
        }
    }
}

impl Drop for EffectWorker {
    fn drop(&mut self) {
        self.tx.take();
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
    }
}

#[derive(Default)]
struct EffectChains {
    pad: Option<EffectWorker>,
    keys: HashMap<u8, EffectWorker>,
}

/// Per-key voices, effect chains and the remaining tail after the last
/// window. Cloning shares the immutable voice table and effect specs so
/// several lines/takes can use one plan-time load while each keeps its own
/// stateful effect sessions and tail report.
pub struct SoundbankInstrument {
    voices: Arc<HashMap<u8, Voice>>,
    remaining_tail: u64,
    chains: EffectChains,
    specs: Arc<ChainSpec>,
}

impl Clone for SoundbankInstrument {
    fn clone(&self) -> Self {
        let chains = instantiate_specs(&self.specs).unwrap_or_default();
        Self {
            voices: Arc::clone(&self.voices),
            remaining_tail: 0,
            chains,
            specs: Arc::clone(&self.specs),
        }
    }
}

fn instantiate_specs(specs: &ChainSpec) -> Result<EffectChains, String> {
    let mut out = EffectChains::default();
    if !specs.pad.is_empty() {
        out.pad = Some(EffectWorker::start(specs.pad.clone())?);
    }
    for (key, chain) in &specs.keys {
        if !chain.is_empty() {
            out.keys.insert(*key, EffectWorker::start(chain.clone())?);
        }
    }
    Ok(out)
}

fn load_chain(
    bank_id: &str,
    scope: &str,
    entries: &[Value],
    plugins: &[PluginEntry],
) -> Result<Vec<EffectSpec>, String> {
    let mut specs = Vec::new();
    for entry in entries {
        let slot = entry.get("slot").and_then(Value::as_str).unwrap_or("?");
        let plugin_id = entry.get("plugin").and_then(Value::as_str).unwrap_or("?");
        let state = entry.get("state").and_then(Value::as_str).unwrap_or("?");
        let loc = format!("soundbank {bank_id} {scope}slot {slot}");
        let plugin = plugins
            .iter()
            .find(|p| p.id == plugin_id)
            .ok_or_else(|| format!("{loc}: unknown plugin {plugin_id}"))?;
        match state {
            "loading" => {
                return Err(format!("{loc}: plugin {plugin_id} is loading"));
            }
            "failed" => {
                return Err(format!("{loc}: plugin {plugin_id} is failed"));
            }
            "ready" => {
                let artifact = library::plugin_file(plugin);
                crate::effect::validate_artifact(&artifact, &plugin.ui)
                    .map_err(|e| format!("{loc}: plugin {plugin_id}: {e}"))?;
            }
            "activated" => {
                let artifact = library::plugin_file(plugin);
                specs.push(EffectSpec {
                    path: artifact,
                    ui: plugin.ui.clone(),
                    error_prefix: format!("{loc}: plugin {plugin_id}"),
                });
            }
            other => {
                return Err(format!(
                    "{loc}: plugin {plugin_id} has invalid state {other}"
                ));
            }
        }
    }
    Ok(specs)
}

impl SoundbankInstrument {
    /// Loads the global soundbank `id` and every sound key it references.
    /// Unknown banks, malformed catalogs, missing/invalid sound WAVs and
    /// wrong sample rates fail naming the bank, sound and path — never a
    /// silent fallback.
    pub fn load(id: &str) -> Result<Self, String> {
        let banks = library::load_soundbanks().map_err(|e| format!("soundbank {id}: {e}"))?;
        let bank = banks
            .into_iter()
            .find(|b| b.id == id)
            .ok_or_else(|| format!("unknown soundbank {id}"))?;
        let sounds = library::load_sounds().map_err(|e| format!("soundbank {id}: {e}"))?;
        let mut loaded: HashMap<String, Arc<Vec<f32>>> = HashMap::new();
        let mut voices: HashMap<u8, Voice> = HashMap::new();
        match bank.kind {
            BankType::Drum => {
                for key in &bank.keys {
                    let sound = find_sound(&sounds, id, key)?;
                    let sample = load_sound_sample(&mut loaded, id, sound)?;
                    let frames = (sample.len() / CHANNELS) as u64;
                    voices.insert(
                        key.key,
                        Voice {
                            sample,
                            gain: key.gain * sound.gain,
                            ratio: 1.0,
                            frames,
                        },
                    );
                }
            }
            BankType::Pad => {
                if let Some(first) = bank.keys.first() {
                    let sound = find_sound(&sounds, id, first)?;
                    let sample = load_sound_sample(&mut loaded, id, sound)?;
                    let sample_frames = (sample.len() / CHANNELS) as u64;
                    let native = sound.note.unwrap_or(60);
                    for key in &bank.keys {
                        if key.sound != sound.id {
                            return Err(format!(
                                "soundbank {id}: key {} references sound {} but pad bank uses {}",
                                key.key, key.sound, sound.id
                            ));
                        }
                        let semitones = i32::from(key.key) - i32::from(native);
                        let ratio = if semitones == 0 {
                            1.0
                        } else {
                            2f64.powf(f64::from(semitones) / 12.0)
                        };
                        let frames = if ratio == 1.0 {
                            sample_frames
                        } else {
                            (sample_frames as f64 / ratio).ceil() as u64
                        };
                        voices.insert(
                            key.key,
                            Voice {
                                sample: Arc::clone(&sample),
                                gain: key.gain * sound.gain,
                                ratio,
                                frames,
                            },
                        );
                    }
                }
            }
        }
        let plugins = library::load_plugins().map_err(|e| format!("soundbank {id}: {e}"))?;
        let mut specs = ChainSpec::default();
        match bank.kind {
            BankType::Drum => {
                for key in &bank.keys {
                    let scope = format!("key {} ", key.key);
                    let chain_specs = load_chain(id, &scope, &key.plugins, &plugins)?;
                    if !chain_specs.is_empty() {
                        specs.keys.insert(key.key, chain_specs);
                    }
                }
            }
            BankType::Pad => {
                specs.pad = load_chain(id, "", &bank.plugins, &plugins)?;
            }
        }
        let chains = instantiate_specs(&specs)?;
        Ok(Self {
            voices: Arc::new(voices),
            remaining_tail: 0,
            chains,
            specs: Arc::new(specs),
        })
    }
}

fn find_sound<'a>(
    sounds: &'a [library::SoundEntry],
    bank_id: &str,
    key: &library::BankKey,
) -> Result<&'a library::SoundEntry, String> {
    sounds.iter().find(|s| s.id == key.sound).ok_or_else(|| {
        format!(
            "soundbank {bank_id}: key {} references unknown sound {}",
            key.key, key.sound
        )
    })
}

fn load_sound_sample(
    cache: &mut HashMap<String, Arc<Vec<f32>>>,
    bank_id: &str,
    sound: &library::SoundEntry,
) -> Result<Arc<Vec<f32>>, String> {
    if let Some(sample) = cache.get(&sound.id) {
        return Ok(Arc::clone(sample));
    }
    let path = library::sound_file(sound);
    let sample = load_wav(&path).map_err(|e| {
        format!(
            "soundbank {bank_id}: sound {} path {}: {e}",
            sound.id,
            path.display()
        )
    })?;
    let sample = Arc::new(sample);
    cache.insert(sound.id.clone(), Arc::clone(&sample));
    Ok(sample)
}

impl Instrument for SoundbankInstrument {
    fn render(&mut self, notes: &[TimedNote], position: u64, out: &mut [f32]) {
        let frames = out.len() / CHANNELS;
        self.remaining_tail = 0;
        if frames == 0 {
            return;
        }
        let window_end = position.saturating_add(frames as u64);
        let mut tail = 0u64;
        for note in notes {
            if self.chains.keys.contains_key(&note.pitch) {
                continue;
            }
            if let Some(voice) = self.voices.get(&note.pitch) {
                add_voice_note(voice, note, position, window_end, out, &mut tail);
            }
        }
        let mut chained_keys: Vec<u8> = self.chains.keys.keys().copied().collect();
        chained_keys.sort_unstable();
        for key in chained_keys {
            let mut scratch = vec![0.0f32; out.len()];
            if let Some(voice) = self.voices.get(&key) {
                for note in notes.iter().filter(|n| n.pitch == key) {
                    add_voice_note(voice, note, position, window_end, &mut scratch, &mut tail);
                }
            }
            if let Some(worker) = self.chains.keys.get_mut(&key) {
                if worker.process(&mut scratch).is_err() {
                    scratch.fill(0.0);
                }
            }
            for (dst, src) in out.iter_mut().zip(scratch.iter()) {
                *dst += *src;
            }
        }
        if let Some(worker) = self.chains.pad.as_mut() {
            if worker.process(out).is_err() {
                out.fill(0.0);
            }
        }
        self.remaining_tail = tail;
    }

    fn remaining_tail(&self) -> u64 {
        self.remaining_tail
    }
}

fn add_voice_note(
    voice: &Voice,
    note: &TimedNote,
    position: u64,
    window_end: u64,
    out: &mut [f32],
    tail: &mut u64,
) {
    if voice.frames == 0 {
        return;
    }
    let note_end = note.start.saturating_add(voice.frames);
    if note.start >= window_end || note_end <= position {
        return;
    }
    let remaining = note_end.saturating_sub(window_end);
    if remaining > *tail {
        *tail = remaining;
    }
    let first = note.start.max(position);
    let last = note_end.min(window_end);
    if first >= last {
        return;
    }
    add_span(voice, note.start, first, last, position, out);
}

/// Adds `voice`'s contribution for session frames `[first, last)` into the
/// window starting at `position`.
fn add_span(voice: &Voice, note_start: u64, first: u64, last: u64, position: u64, out: &mut [f32]) {
    let sample = &voice.sample;
    let sample_frames = sample.len() / CHANNELS;
    if voice.ratio == 1.0 {
        let src_base = ((first - note_start) as usize) * CHANNELS;
        let dst_base = ((first - position) as usize) * CHANNELS;
        let count = ((last - first) as usize) * CHANNELS;
        for i in 0..count {
            let scaled = (f64::from(sample[src_base + i]) * voice.gain) as f32;
            out[dst_base + i] += scaled;
        }
        return;
    }
    for frame in first..last {
        let out_frame = (frame - note_start) as f64;
        let src = out_frame * voice.ratio;
        let idx = src.floor() as usize;
        let frac = src - idx as f64;
        let dst = ((frame - position) as usize) * CHANNELS;
        for channel in 0..CHANNELS {
            let a = f64::from(sample[idx * CHANNELS + channel]);
            let b = if idx + 1 < sample_frames {
                f64::from(sample[(idx + 1) * CHANNELS + channel])
            } else {
                0.0
            };
            let interpolated = (a + (b - a) * frac) as f32;
            out[dst + channel] += (f64::from(interpolated) * voice.gain) as f32;
        }
    }
}

/// Loads a sound WAV as interleaved stereo f32 frames at 48 kHz, accepting
/// the same 16/24-bit PCM and 32-bit float mono/stereo codings playback uses.
fn load_wav(path: &Path) -> Result<Vec<f32>, String> {
    let wav = wav::parse_wav(path)?;
    wav::validate_coding(path, &wav)?;
    if wav.sample_rate != interfaces::SAMPLE_RATE {
        return Err(format!("sample rate {} is not 48000", wav.sample_rate));
    }
    let decoded = wav::decode_wav_frames(path, &wav)?;
    if wav.channels == 2 {
        return Ok(decoded);
    }
    let mut stereo = Vec::with_capacity(decoded.len() * 2);
    for sample in decoded {
        stereo.push(sample);
        stereo.push(sample);
    }
    Ok(stereo)
}
