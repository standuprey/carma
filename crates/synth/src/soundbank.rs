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
use std::path::Path;
use std::sync::Arc;

use config::library::{self, BankType};
use interfaces::CHANNELS;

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

/// Per-key voices plus the remaining tail after the last window. Cloning
/// shares the immutable voice table so several lines/takes can use one
/// plan-time load while each keeps its own tail report.
#[derive(Clone)]
pub struct SoundbankInstrument {
    voices: Arc<HashMap<u8, Voice>>,
    remaining_tail: u64,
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
        Ok(Self {
            voices: Arc::new(voices),
            remaining_tail: 0,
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
        if frames == 0 || notes.is_empty() {
            return;
        }
        let window_end = position.saturating_add(frames as u64);
        for note in notes {
            let Some(voice) = self.voices.get(&note.pitch) else {
                continue;
            };
            if voice.frames == 0 {
                continue;
            }
            let note_end = note.start.saturating_add(voice.frames);
            if note.start >= window_end || note_end <= position {
                continue;
            }
            let remaining = note_end.saturating_sub(window_end);
            if remaining > self.remaining_tail {
                self.remaining_tail = remaining;
            }
            let first = note.start.max(position);
            let last = note_end.min(window_end);
            if first >= last {
                continue;
            }
            add_span(voice, note.start, first, last, position, out);
        }
    }

    fn remaining_tail(&self) -> u64 {
        self.remaining_tail
    }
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
