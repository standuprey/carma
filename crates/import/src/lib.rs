//! Offline media import: convert audio files into a project's `media/` folder
//! as 48 kHz / 24-bit PCM WAV and register each as a `sources[]` entry.
//!
//! [`import_audio`] is the orchestration entry: it validates every input up
//! front, resolves target names (basename preserved, `-1`/`-2` … on collision,
//! `-48k` when the input already lives in `media/`), then converts each file.
//! WAV inputs read through the `wav` crate ([`wav::parse_wav`] +
//! [`wav::decode_wav_frames`]); compressed inputs (mp3, ogg/vorbis, flac,
//! aiff) decode through `symphonia`. Everything is resampled with a one-shot
//! windowed-sinc kernel (any rate → 48 kHz) and written 24-bit PCM via the
//! recorder crate's `WavRecorder`; an input that already is 48k/24-bit WAV is
//! copied byte-for-byte. The document is written only after every conversion
//! succeeded, so a bad file fails the whole import with a concrete message and
//! leaves the document untouched. Import is an explicit CLI action; the daemon
//! never runs it.

#![forbid(unsafe_code)]

use std::fs::File;
use std::path::{Path, PathBuf};

use config::FileConfig;
use interfaces::{Config, ConfigError, Recorder, QUANTUM, SAMPLE_RATE};
use recorder::WavRecorder;
use serde_json::{json, Value};
use wav::{decode_wav_frames, is_wav_container, parse_wav, validate_coding};

mod split;
pub use split::{chop_sound, split_project, split_standalone};

/// Half-width of the windowed-sinc resampling kernel in input samples at the
/// source rate. 32 taps either side (65 total) keeps the impulse short enough
/// for an offline one-shot conversion; quality beyond this kernel is
/// explicitly out of scope.
const RESAMPLE_HALF_TAPS: i64 = 32;

/// Greatest common divisor of two positive integers.
fn gcd(mut a: u32, mut b: u32) -> u32 {
    while b != 0 {
        let t = a % b;
        a = b;
        b = t;
    }
    a
}

/// One-shot windowed-sinc resampler: maps `input` (interleaved `channels`
/// frames at `in_rate`) onto the 48 kHz session rate. Output length is
/// `ceil(frames_in × 48000 / in_rate)`. A per-phase Hann-windowed sinc
/// kernel (normalized to unity gain) is built once for the reduced ratio
/// 48000/in_rate, then every output sample is a dot product over the taps
/// around its input position; input samples outside the file render as
/// silence, so the first and last output frames fade smoothly.
//
// The loops below are explicit counter loops: the index doubles as the
// tap/phase arithmetic (e.g. `t as f64 - HALF_TAPS - frac`), which is clearer
// than folding the index into an iterator and contradicting the sinc math.
#[allow(clippy::needless_range_loop)]
fn resample_frames(input: &[f32], channels: usize, in_rate: u32) -> Vec<f32> {
    if in_rate == 0 || input.is_empty() || channels == 0 {
        return Vec::new();
    }
    if in_rate == SAMPLE_RATE {
        return input.to_vec();
    }
    let frames_in = input.len() / channels;
    let g = gcd(SAMPLE_RATE, in_rate);
    let p = u64::from(SAMPLE_RATE / g);
    let q = u64::from(in_rate / g);
    let out_frames = ((frames_in as u64) * p).div_ceil(q);

    let taps = (2 * RESAMPLE_HALF_TAPS + 1) as usize;
    // One Hann-windowed sinc row per fractional phase of the ratio.
    let mut kernel = vec![vec![0.0f64; taps]; p as usize];
    for phase in 0..p as usize {
        let frac = phase as f64 / p as f64;
        let mut sum = 0.0f64;
        for t in 0..taps {
            let x = t as f64 - RESAMPLE_HALF_TAPS as f64 - frac;
            let sinc = if x == 0.0 {
                1.0
            } else {
                let px = std::f64::consts::PI * x;
                px.sin() / px
            };
            let u = x / (RESAMPLE_HALF_TAPS as f64 + 1.0);
            let w = sinc * (0.5 + 0.5 * (std::f64::consts::PI * u).cos());
            kernel[phase][t] = w;
            sum += w;
        }
        for t in 0..taps {
            kernel[phase][t] /= sum;
        }
    }

    let mut out = vec![0.0f32; (out_frames as usize) * channels];
    // `center`/`phase` track floor(j·q/p) and (j·q mod p) incrementally.
    let mut center: u64 = 0;
    let mut phase: u64 = 0;
    for j in 0..out_frames as usize {
        let row = &kernel[phase as usize];
        for c in 0..channels {
            let mut acc = 0.0f64;
            for t in 0..taps {
                let idx = center as i64 + t as i64 - RESAMPLE_HALF_TAPS;
                if idx >= 0 && (idx as u64) < frames_in as u64 {
                    acc += f64::from(input[idx as usize * channels + c]) * row[t];
                }
            }
            out[j * channels + c] = acc as f32;
        }
        phase += q;
        center += phase / p;
        phase %= p;
    }
    out
}

/// Decodes a compressed audio file (mp3, ogg/vorbis, flac, aiff) to
/// interleaved f32 samples at its native rate and channel count, reading the
/// default audio track. The container's own header is the truth for rate and
/// channels; a file symphonia cannot recognize or decode fails with a
/// message naming the file.
fn decode_compressed_frames(path: &Path) -> Result<(u32, usize, Vec<f32>), String> {
    use symphonia::core::codecs::audio::AudioDecoderOptions;
    use symphonia::core::codecs::CodecParameters;
    use symphonia::core::formats::probe::Hint;
    use symphonia::core::formats::{FormatOptions, TrackType};
    use symphonia::core::io::MediaSourceStream;
    use symphonia::core::meta::MetadataOptions;

    let file =
        File::open(path).map_err(|e| format!("cannot open source file {}: {e}", path.display()))?;
    let mss = MediaSourceStream::new(Box::new(file), Default::default());
    let mut format = symphonia::default::get_probe()
        .probe(
            &Hint::new(),
            mss,
            FormatOptions::default(),
            MetadataOptions::default(),
        )
        .map_err(|e| {
            format!(
                "cannot import {}: unsupported or corrupt audio format: {e}",
                path.display()
            )
        })?;
    let track = format
        .default_track(TrackType::Audio)
        .ok_or_else(|| format!("cannot import {}: no audio track", path.display()))?;
    let params = track
        .codec_params
        .as_ref()
        .and_then(CodecParameters::audio)
        .ok_or_else(|| format!("cannot import {}: no audio codec", path.display()))?;
    let mut decoder = symphonia::default::get_codecs()
        .make_audio_decoder(params, &AudioDecoderOptions::default())
        .map_err(|e| {
            format!(
                "cannot import {}: unsupported or corrupt codec: {e}",
                path.display()
            )
        })?;

    let mut out: Vec<f32> = Vec::new();
    // `copy_to_vec_interleaved` rebuilds the destination for one decoded block,
    // so it lands in a scratch buffer that is appended to the running stream.
    let mut scratch: Vec<f32> = Vec::new();
    let mut rate = 0u32;
    let mut channels = 0usize;
    loop {
        match format.next_packet() {
            Ok(Some(packet)) => {
                let decoded = decoder
                    .decode(&packet)
                    .map_err(|e| format!("cannot import {}: {e}", path.display()))?;
                rate = decoded.spec().rate();
                channels = decoded.spec().channels().count();
                decoded.copy_to_vec_interleaved(&mut scratch);
                out.extend_from_slice(&scratch);
            }
            Ok(None) => break,
            Err(symphonia::core::errors::Error::ResetRequired) => continue,
            Err(e) => return Err(format!("cannot import {}: {e}", path.display())),
        }
    }
    if rate == 0 || channels == 0 {
        return Err(format!(
            "cannot import {}: no audio samples decoded",
            path.display()
        ));
    }
    Ok((rate, channels, out))
}

/// Writes interleaved `samples` of `channels` frames as a 48 kHz / 24-bit PCM
/// WAV at `target` through the recorder crate's WAV writer (finalize patches
/// the header, so the file is always parseable). Parent folders are created
/// on demand.
fn write_48k(target: &Path, samples: &[f32], channels: u16) -> Result<(), String> {
    if let Some(parent) = target.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent).map_err(|e| format!("media: {e}"))?;
        }
    }
    let mut wav = WavRecorder::open(target, SAMPLE_RATE, channels)
        .map_err(|e| format!("cannot write {}: {e}", target.display()))?;
    for chunk in samples.chunks(usize::from(channels) * usize::try_from(QUANTUM).unwrap()) {
        wav.push(chunk)
            .map_err(|e| format!("cannot write {}: {e}", target.display()))?;
    }
    wav.finalize()
        .map_err(|e| format!("cannot write {}: {e}", target.display()))
}

/// One file produced by [`import_audio`].
pub struct ImportResult {
    /// Library path of the converted file (e.g. `lib/audios/beats.wav`).
    pub path: String,
    /// Project `sources[]` id of the appended `{id, audio}` reference.
    pub source_id: String,
    /// Global `audios[]` id of the registered library item.
    pub audio_id: String,
    /// Sample rate of the input file, before conversion.
    pub input_rate: u32,
    /// Sample rate of the converted file (always 48000).
    pub sample_rate: u32,
    /// Channel count of the converted file.
    pub channels: u16,
    /// Frame count of the converted file.
    pub frames: u64,
    /// True when the input was converted (resampled and/or recoded to 24-bit
    /// PCM); false when an already-48k/24-bit WAV was copied unchanged.
    pub converted: bool,
}

static STAGE_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

enum Prepared {
    Wav(wav::WavFile),
    Compressed,
}

struct Staged {
    temp: PathBuf,
    facts: config::library::LibraryFacts,
    input_rate: u32,
    converted: bool,
}

fn prepare_input(input: &Path) -> Result<Prepared, String> {
    if is_wav_container(input)? {
        let wav = parse_wav(input)?;
        validate_coding(input, &wav)?;
        Ok(Prepared::Wav(wav))
    } else {
        probe_compressed(input)?;
        Ok(Prepared::Compressed)
    }
}

fn sync_file(path: &Path) -> Result<(), String> {
    std::fs::File::open(path)
        .and_then(|f| f.sync_all())
        .map_err(|e| format!("sync {}: {e}", path.display()))
}

fn stage_temp(dir: &Path) -> PathBuf {
    let seq = STAGE_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    dir.join(format!(".incoming.{}.{seq}.wav", std::process::id()))
}

fn write_staged(input: &Path, prepared: &Prepared, target: &Path) -> Result<Staged, String> {
    let written = (|| -> Result<(config::library::LibraryFacts, u32, bool), String> {
        match prepared {
            Prepared::Wav(wav)
                if wav.format == 1 && wav.bits == 24 && wav.sample_rate == SAMPLE_RATE =>
            {
                std::fs::copy(input, target)
                    .map_err(|e| format!("cannot write {}: {e}", target.display()))?;
                sync_file(target)?;
                let frames = wav.data_bytes / (u64::from(wav.channels) * u64::from(wav.bits / 8));
                Ok((
                    config::library::LibraryFacts {
                        sample_rate: SAMPLE_RATE,
                        channels: wav.channels,
                        frames,
                    },
                    wav.sample_rate,
                    false,
                ))
            }
            Prepared::Wav(wav) => {
                let samples = decode_wav_frames(input, wav)?;
                let converted = resample_frames(
                    samples.as_slice(),
                    usize::from(wav.channels),
                    wav.sample_rate,
                );
                let frames = converted.len() / usize::from(wav.channels);
                write_48k(target, converted.as_slice(), wav.channels)?;
                sync_file(target)?;
                Ok((
                    config::library::LibraryFacts {
                        sample_rate: SAMPLE_RATE,
                        channels: wav.channels,
                        frames: frames as u64,
                    },
                    wav.sample_rate,
                    true,
                ))
            }
            Prepared::Compressed => {
                let (rate, channels, samples) = decode_compressed_frames(input)?;
                if channels != 1 && channels != 2 {
                    return Err(format!(
                        "cannot import {}: {channels}-channel audio is not supported (mono or stereo only)",
                        input.display()
                    ));
                }
                let converted = resample_frames(samples.as_slice(), channels, rate);
                let frames = converted.len() / channels;
                write_48k(target, converted.as_slice(), channels as u16)?;
                sync_file(target)?;
                Ok((
                    config::library::LibraryFacts {
                        sample_rate: SAMPLE_RATE,
                        channels: channels as u16,
                        frames: frames as u64,
                    },
                    rate,
                    true,
                ))
            }
        }
    })();
    match written {
        Ok((facts, input_rate, converted)) => Ok(Staged {
            temp: target.to_path_buf(),
            facts,
            input_rate,
            converted,
        }),
        Err(e) => {
            let _ = std::fs::remove_file(target);
            Err(e)
        }
    }
}

fn stage_into(input: &Path, prepared: &Prepared, dir: &Path) -> Result<Staged, String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("create {}: {e}", dir.display()))?;
    let temp = stage_temp(dir);
    write_staged(input, prepared, &temp)
}

fn input_stem(input: &Path) -> Result<String, String> {
    input
        .file_stem()
        .and_then(|s| s.to_str())
        .map(str::to_string)
        .ok_or_else(|| format!("cannot import {}: no file name", input.display()))
}

/// Adds one external audio file to the global audio library under `name`,
/// converting/copying it to 48 kHz / 24-bit PCM WAV and preserving the input
/// file stem with `-1`/`-2` dedup.
pub fn add_audio(
    name: &str,
    input: &Path,
    explicit_id: Option<&str>,
) -> Result<(config::library::AudioEntry, ImportResult), String> {
    let prepared = prepare_input(input)?;
    let stem = input_stem(input)?;
    let dir = config::audios_dir();
    let staged = stage_into(input, &prepared, &dir)?;
    let desired = format!("{stem}.wav");
    let entry = config::library::add_audio_from_temp(
        name,
        explicit_id,
        &staged.temp,
        &desired,
        staged.facts,
    );
    let entry = match entry {
        Ok(entry) => entry,
        Err(e) => {
            let _ = std::fs::remove_file(&staged.temp);
            return Err(e.to_string());
        }
    };
    let result = ImportResult {
        path: format!("lib/audios/{}", entry.path),
        source_id: String::new(),
        audio_id: entry.id.clone(),
        input_rate: staged.input_rate,
        sample_rate: u32::from(staged.facts.sample_rate),
        channels: staged.facts.channels,
        frames: staged.facts.frames,
        converted: staged.converted,
    };
    Ok((entry, result))
}

/// Adds one sound to the global sound library under `name`, converting/copying
/// its input WAV to 48 kHz / 24-bit PCM and preserving the input stem with
/// `-1`/`-2` dedup.
pub fn add_sound(
    name: &str,
    input: &Path,
    explicit_id: Option<&str>,
    gain: f64,
    note: Option<u8>,
) -> Result<config::library::SoundEntry, String> {
    let prepared = prepare_input(input)?;
    let stem = input_stem(input)?;
    let dir = config::sounds_dir();
    let staged = stage_into(input, &prepared, &dir)?;
    let desired = format!("{stem}.wav");
    match config::library::add_sound_from_temp(
        name,
        explicit_id,
        &staged.temp,
        &desired,
        staged.facts,
        gain,
        note,
    ) {
        Ok(entry) => Ok(entry),
        Err(e) => {
            let _ = std::fs::remove_file(&staged.temp);
            Err(e.to_string())
        }
    }
}

/// Converts each `files` entry into the global audio library as a 48 kHz /
/// 24-bit PCM WAV and appends one `{id, audio}` reference per file to the
/// project's `sources[]`. Every input is validated up front; a failure after
/// registration rolls the newly added library entries and files back, so a
/// bad import leaves both the library and the project untouched.
pub fn import_audio(config_path: &Path, files: &[PathBuf]) -> Result<Vec<ImportResult>, String> {
    // Early validation: the path must be a loadable project before any media
    // file is written.
    let _config = FileConfig::open(config_path).map_err(|e| format!("not a project: {e}"))?;

    // Phase 1 — route and validate every input before anything is written.
    let prepared: Vec<Prepared> = files
        .iter()
        .map(|input| prepare_input(input))
        .collect::<Result<Vec<_>, String>>()?;
    let stems: Vec<String> = files
        .iter()
        .map(|input| input_stem(input))
        .collect::<Result<Vec<_>, String>>()?;

    // Phase 2 — convert into global audios and register catalog entries.
    let dir = config::audios_dir();
    let mut added: Vec<(Staged, config::library::AudioEntry)> = Vec::new();
    for ((input, prepared), stem) in files.iter().zip(&prepared).zip(&stems) {
        let staged = match stage_into(input, prepared, &dir) {
            Ok(staged) => staged,
            Err(e) => {
                rollback_audio_entries(&added);
                return Err(e);
            }
        };
        let desired = format!("{stem}.wav");
        match config::library::add_audio_from_temp(stem, None, &staged.temp, &desired, staged.facts)
        {
            Ok(entry) => added.push((staged, entry)),
            Err(e) => {
                let _ = std::fs::remove_file(&staged.temp);
                rollback_audio_entries(&added);
                return Err(e.to_string());
            }
        }
    }

    // Phase 3 — append one `{id, audio}` reference per imported file and
    // persist the document under the project lock. On failure, roll back the
    // global entries and files added by this import.
    let append_result = config::with_project_lock(config_path, |config| {
        let existing: std::collections::HashSet<String> = config
            .get("sources")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(|s| s.get("id").and_then(Value::as_str).map(str::to_string))
                    .collect()
            })
            .unwrap_or_default();
        let mut known = existing;
        let mut sources = config.get("sources").cloned().unwrap_or_else(|| json!([]));
        let arr = sources
            .as_array_mut()
            .ok_or_else(|| ConfigError::InvalidJson("sources is not an array".to_string()))?;
        let mut assigned = Vec::with_capacity(added.len());
        for (stem, (_, entry)) in stems.iter().zip(&added) {
            let id = config::dedup_id(&config::slugify(stem), |c| known.contains(c));
            known.insert(id.clone());
            assigned.push(id.clone());
            arr.push(json!({ "id": id, "audio": entry.id }));
        }
        config.set("sources", sources)?;
        Ok(assigned)
    });
    let source_ids = match append_result {
        Ok(ids) => ids,
        Err(e) => {
            rollback_audio_entries(&added);
            return Err(match e {
                ConfigError::Save(msg) => format!("cannot save the project: {msg}"),
                ConfigError::InvalidJson(msg) => msg,
                e => format!("cannot update the project: {e}"),
            });
        }
    };

    let mut results = Vec::with_capacity(added.len());
    for (source_id, (staged, entry)) in source_ids.into_iter().zip(added) {
        results.push(ImportResult {
            path: format!("lib/audios/{}", entry.path),
            source_id,
            audio_id: entry.id,
            input_rate: staged.input_rate,
            sample_rate: u32::from(staged.facts.sample_rate),
            channels: staged.facts.channels,
            frames: staged.facts.frames,
            converted: staged.converted,
        });
    }
    Ok(results)
}

fn rollback_audio_entries(added: &[(Staged, config::library::AudioEntry)]) {
    for (staged, entry) in added {
        let _ = std::fs::remove_file(&staged.temp);
        let _ = config::library::delete_audio_entry(&entry.id);
    }
}

/// Fast container probe for non-WAV inputs: a file symphonia does not
/// recognize as a supported audio format fails with a message naming it.
fn probe_compressed(path: &Path) -> Result<(), String> {
    use symphonia::core::formats::probe::Hint;
    use symphonia::core::formats::FormatOptions;
    use symphonia::core::io::MediaSourceStream;
    use symphonia::core::meta::MetadataOptions;

    let file =
        File::open(path).map_err(|e| format!("cannot open source file {}: {e}", path.display()))?;
    let mss = MediaSourceStream::new(Box::new(file), Default::default());
    symphonia::default::get_probe()
        .probe(
            &Hint::new(),
            mss,
            FormatOptions::default(),
            MetadataOptions::default(),
        )
        .map_err(|e| {
            format!(
                "cannot import {}: unsupported or corrupt audio format: {e}",
                path.display()
            )
        })?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(label: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("carma_import_{}_{}", label, std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn write_wav(path: &Path, rate: u32, bits: u16, channels: u16, samples: &[f32]) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let ba = channels * bits / 8;
        let body = samples.len() * usize::from(bits / 8);
        let mut out = Vec::with_capacity(44 + body);
        out.extend_from_slice(b"RIFF");
        out.extend_from_slice(&(36 + body as u32).to_le_bytes());
        out.extend_from_slice(b"WAVE");
        out.extend_from_slice(b"fmt ");
        out.extend_from_slice(&16u32.to_le_bytes());
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&channels.to_le_bytes());
        out.extend_from_slice(&rate.to_le_bytes());
        out.extend_from_slice(&(rate * u32::from(ba)).to_le_bytes());
        out.extend_from_slice(&ba.to_le_bytes());
        out.extend_from_slice(&bits.to_le_bytes());
        out.extend_from_slice(b"data");
        out.extend_from_slice(&(body as u32).to_le_bytes());
        for &s in samples {
            match bits {
                16 => {
                    out.extend_from_slice(&((s.clamp(-1.0, 1.0) * 32_767.0) as i16).to_le_bytes())
                }
                24 => out.extend_from_slice(
                    &((s.clamp(-1.0, 1.0) * 8_388_607.0) as i32).to_le_bytes()[..3],
                ),
                other => panic!("unsupported fixture depth {other}"),
            }
        }
        std::fs::write(path, out).unwrap();
    }

    static ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    #[test]
    fn resampler_converts_a_44100_tone_to_48k_preserving_pitch() {
        let _guard = ENV_LOCK.lock().unwrap();
        let dir = temp("pitch");
        let data = dir.join("data");
        std::env::set_var("CARMA_DATA_DIR", &data);
        std::fs::create_dir_all(dir.join("proj")).unwrap();
        std::fs::write(
            dir.join("proj/project.json"),
            r#"{"sample_rate":48000,"ticks_per_second":282240000,"sources":[],"tracks":[],"buses":[]}"#,
        )
        .unwrap();

        // 1 s of 1 kHz at 44.1 kHz / 16-bit stereo, imported from outside the
        // project folder.
        let mut tone = Vec::with_capacity(44_100 * 2);
        for f in 0..44_100usize {
            let v = (2.0 * std::f64::consts::PI * 1000.0 * f as f64 / 44_100.0).sin() as f32;
            tone.push(v);
            tone.push(v);
        }
        let source = dir.join("media44/test.wav");
        write_wav(&source, 44_100, 16, 2, &tone);

        let imported = import_audio(&dir.join("proj/project.json"), &[source]).unwrap();
        assert_eq!(imported.len(), 1);
        assert_eq!(imported[0].path, "lib/audios/test.wav");
        assert_eq!(imported[0].source_id, "test");
        assert_eq!(imported[0].audio_id, "test");

        // The windowed-sinc conversion keeps the 1 kHz pitch: a 0.1 s window
        // of the 48 kHz file holds 100 cycles, i.e. ~200 zero crossings (the
        // half-open window begins and ends on a zero, so the boundary
        // crossings fall outside and 199 is exact). A shifted frequency (e.g.
        // 950 Hz) would give ~190, far outside the tolerance.
        let media = data.join("lib/audios/test.wav");
        let wav = parse_wav(&media).unwrap();
        assert_eq!(wav.sample_rate, 48_000);
        let samples = decode_wav_frames(&media, &wav).unwrap();
        let left: Vec<f32> = samples
            .chunks(usize::from(wav.channels))
            .map(|c| c[0])
            .collect();
        let first = 6_000;
        let crossings = left[first..first + 4_800]
            .windows(2)
            .filter(|w| (w[0] < 0.0) != (w[1] < 0.0))
            .count();
        assert!(
            (199..=201).contains(&crossings),
            "1 kHz pitch must survive the resample, got {crossings}"
        );

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn batch_import_with_same_basename_dedupes_targets_without_overwriting() {
        let _guard = ENV_LOCK.lock().unwrap();
        let dir = temp("batch_collision");
        let data = dir.join("data");
        std::env::set_var("CARMA_DATA_DIR", &data);
        std::fs::create_dir_all(dir.join("proj")).unwrap();
        std::fs::write(
            dir.join("proj/project.json"),
            r#"{"sample_rate":48000,"ticks_per_second":282240000,"sources":[],"tracks":[],"buses":[]}"#,
        )
        .unwrap();

        let src_a = dir.join("kit_a/kick.wav");
        let src_b = dir.join("kit_b/kick.wav");
        write_wav(&src_a, 48_000, 24, 2, &[0.25; 64]);
        write_wav(&src_b, 48_000, 24, 2, &[0.75; 64]);

        let imported = import_audio(&dir.join("proj/project.json"), &[src_a, src_b]).unwrap();
        assert_eq!(imported.len(), 2);
        assert_eq!(imported[0].path, "lib/audios/kick.wav");
        assert_eq!(imported[1].path, "lib/audios/kick-1.wav");

        let wav_a = parse_wav(&data.join("lib/audios/kick.wav")).unwrap();
        let samples_a = decode_wav_frames(&data.join("lib/audios/kick.wav"), &wav_a).unwrap();
        assert!((samples_a[0] - 0.25).abs() < 1e-4, "first file preserved");

        let wav_b = parse_wav(&data.join("lib/audios/kick-1.wav")).unwrap();
        let samples_b = decode_wav_frames(&data.join("lib/audios/kick-1.wav"), &wav_b).unwrap();
        assert!((samples_b[0] - 0.75).abs() < 1e-4, "second file preserved");

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn resampler_fast_paths_48k_and_guards_zero_rate() {
        let samples = vec![0.1f32, -0.2, 0.3, -0.4];
        assert_eq!(resample_frames(&samples, 2, SAMPLE_RATE), samples);
        assert!(resample_frames(&samples, 2, 0).is_empty());
    }
}
