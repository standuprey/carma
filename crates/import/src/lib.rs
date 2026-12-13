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
    /// Path of the converted file relative to the project folder (e.g.
    /// `media/beats.wav`).
    pub path: String,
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

/// Converts each `files` entry into `<project>/media/` as a 48 kHz / 24-bit
/// PCM WAV and appends its `sources[]` entry to the project document. WAV
/// inputs at any supported coding/rate (16/24-bit PCM, 32-bit float) and
/// compressed inputs (mp3, ogg/vorbis, flac, aiff) are decoded and resampled
/// with a one-shot windowed-sinc kernel; an input that already is a
/// 48k/24-bit PCM WAV is copied byte-for-byte. Names keep the input
/// basename (`-1`, `-2` … on collision; `-48k` when the input already lives
/// in `media/`). Every input is validated up front, and the document is
/// written only after all conversions succeeded, so a bad file fails the
/// whole import with a concrete message and leaves the document untouched.
/// Import is an explicit CLI action; the daemon never runs it.
pub fn import_audio(config_path: &Path, files: &[PathBuf]) -> Result<Vec<ImportResult>, String> {
    use std::collections::HashSet;

    // Early validation: the path must be a loadable project before any media
    // file is written. The document itself is re-read under the lock in phase 4.
    let _config = FileConfig::open(config_path).map_err(|e| format!("not a project: {e}"))?;
    let project_dir = config_path.parent().unwrap_or(Path::new("."));
    let media_dir = project_dir.join("media");

    enum Input {
        /// A WAV container with validated coding (any rate).
        Wav(wav::WavFile),
        /// A non-WAV container symphonia must decode.
        Compressed,
    }

    // Phase 1 — route and validate every input before anything is written.
    let inputs: Vec<(PathBuf, Input)> = files
        .iter()
        .map(|input| {
            let kind = if is_wav_container(input)? {
                let wav = parse_wav(input)?;
                validate_coding(input, &wav)?;
                Input::Wav(wav)
            } else {
                // A quick symphonia probe catches an undecodable container
                // here, so a corrupt file aborts before any media file exists.
                probe_compressed(input)?;
                Input::Compressed
            };
            Ok((input.clone(), kind))
        })
        .collect::<Result<Vec<_>, String>>()?;

    // Phase 2 — resolve the target names: basename preserved, `-1`/`-2` … on
    // collision, `-48k` when the input already is the media file (the
    // original then keeps its bytes).
    let mut targets: Vec<PathBuf> = Vec::with_capacity(inputs.len());
    let mut planned: HashSet<PathBuf> = HashSet::with_capacity(inputs.len());
    for (input, _) in &inputs {
        let stem = input
            .file_stem()
            .ok_or_else(|| format!("cannot import {}: no file name", input.display()))?
            .to_string_lossy()
            .to_string();
        let mut base = stem.clone();
        let input_abs = std::fs::canonicalize(input)
            .map_err(|e| format!("cannot open source file {}: {e}", input.display()))?;
        if std::fs::canonicalize(media_dir.join(format!("{base}.wav")))
            .map(|t| t == input_abs)
            .unwrap_or(false)
        {
            base = format!("{base}-48k");
        }
        let mut target = media_dir.join(format!("{base}.wav"));
        let mut n = 0;
        while target.exists() || planned.contains(&target) {
            n += 1;
            target = media_dir.join(format!("{base}-{n}.wav"));
        }
        planned.insert(target.clone());
        targets.push(target);
    }

    // Phase 3 — convert or copy each input.
    let mut results: Vec<ImportResult> = Vec::with_capacity(inputs.len());
    for ((input, kind), target) in inputs.iter().zip(&targets) {
        let result = match kind {
            // Already on the 48 kHz / 24-bit timeline: copy, never re-encode.
            Input::Wav(wav)
                if wav.format == 1 && wav.bits == 24 && wav.sample_rate == SAMPLE_RATE =>
            {
                write_target_cleanup(&media_dir, target, || {
                    std::fs::copy(input, target)
                        .map(|_| ())
                        .map_err(|e| format!("cannot write {}: {e}", target.display()))
                })?;
                ImportResult {
                    path: rel_media_path(project_dir, target),
                    input_rate: wav.sample_rate,
                    sample_rate: SAMPLE_RATE,
                    channels: wav.channels,
                    frames: wav.data_bytes / (u64::from(wav.channels) * u64::from(wav.bits / 8)),
                    converted: false,
                }
            }
            Input::Wav(wav) => {
                let samples = decode_wav_frames(input, wav)?;
                // Explicit `&[f32]`: the resampler takes a slice, not an owned buffer.
                let converted = resample_frames(
                    samples.as_slice(),
                    usize::from(wav.channels),
                    wav.sample_rate,
                );
                let frames = converted.len() / usize::from(wav.channels);
                write_target_cleanup(&media_dir, target, || {
                    write_48k(target, converted.as_slice(), wav.channels)
                })?;
                ImportResult {
                    path: rel_media_path(project_dir, target),
                    input_rate: wav.sample_rate,
                    sample_rate: SAMPLE_RATE,
                    channels: wav.channels,
                    frames: frames as u64,
                    converted: true,
                }
            }
            Input::Compressed => {
                let (rate, channels, samples) = decode_compressed_frames(input)?;
                if channels != 1 && channels != 2 {
                    return Err(format!(
                        "cannot import {}: {channels}-channel audio is not supported (mono or stereo only)",
                        input.display()
                    ));
                }
                let converted = resample_frames(samples.as_slice(), channels, rate);
                let frames = converted.len() / channels;
                write_target_cleanup(&media_dir, target, || {
                    write_48k(target, converted.as_slice(), channels as u16)
                })?;
                ImportResult {
                    path: rel_media_path(project_dir, target),
                    input_rate: rate,
                    sample_rate: SAMPLE_RATE,
                    channels: channels as u16,
                    frames: frames as u64,
                    converted: true,
                }
            }
        };
        results.push(result);
    }

    // Phase 4 — append one `sources[]` entry per imported file and persist the
    // document (only now, once every conversion succeeded), under the project
    // lock so a concurrent `config set` or the daemon's take-source write-back
    // is never lost. Sources are re-read fresh under the lock.
    config::with_project_lock(config_path, |config| {
        let existing: HashSet<String> = config
            .get("sources")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(|s| s.get("id").and_then(Value::as_str).map(str::to_string))
                    .collect()
            })
            .unwrap_or_default();
        let mut known = existing.clone();
        let mut sources = config.get("sources").cloned().unwrap_or_else(|| json!([]));
        let arr = sources
            .as_array_mut()
            .ok_or_else(|| ConfigError::InvalidJson("sources is not an array".to_string()))?;
        for ((input, _), result) in inputs.iter().zip(&results) {
            let stem = input
                .file_stem()
                .ok_or_else(|| {
                    ConfigError::InvalidJson(format!(
                        "cannot import {}: no file name",
                        input.display()
                    ))
                })?
                .to_string_lossy();
            let mut id = config::slugify(&stem);
            let mut n = 0;
            while known.contains(&id) {
                n += 1;
                id = format!("{}-{}", config::slugify(&stem), n);
            }
            known.insert(id.clone());
            arr.push(json!({
                "id": id,
                "path": result.path,
                "sample_rate": result.sample_rate,
                "channels": result.channels,
                "frames": result.frames,
            }));
        }
        config
            .set("sources", sources)
            .map_err(|e| ConfigError::InvalidJson(format!("cannot update the project: {e}")))
    })
    .map_err(|e| format!("cannot update the project: {e}"))?;
    Ok(results)
}

/// The project-relative path of a converted file (`media/beats.wav`).
fn rel_media_path(project_dir: &Path, target: &Path) -> String {
    target
        .strip_prefix(project_dir)
        .unwrap_or(target)
        .to_string_lossy()
        .to_string()
}

/// Runs a conversion that writes `target`, removing the half-written file
/// when it fails so a future import does not trip over a stale collision.
fn write_target_cleanup(
    media_dir: &Path,
    target: &Path,
    write: impl FnOnce() -> Result<(), String>,
) -> Result<(), String> {
    std::fs::create_dir_all(media_dir).map_err(|e| format!("media: {e}"))?;
    match write() {
        Ok(()) => Ok(()),
        Err(e) => {
            let _ = std::fs::remove_file(target);
            Err(e)
        }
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

    #[test]
    fn resampler_converts_a_44100_tone_to_48k_preserving_pitch() {
        let dir = temp("pitch");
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
        assert_eq!(imported[0].path, "media/test.wav");

        // The windowed-sinc conversion keeps the 1 kHz pitch: a 0.1 s window
        // of the 48 kHz file holds 100 cycles, i.e. ~200 zero crossings (the
        // half-open window begins and ends on a zero, so the boundary
        // crossings fall outside and 199 is exact). A shifted frequency (e.g.
        // 950 Hz) would give ~190, far outside the tolerance.
        let media = dir.join("proj/media/test.wav");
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
        let dir = temp("batch_collision");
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
        assert_eq!(imported[0].path, "media/kick.wav");
        assert_eq!(imported[1].path, "media/kick-1.wav");

        let wav_a = parse_wav(&dir.join("proj/media/kick.wav")).unwrap();
        let samples_a = decode_wav_frames(&dir.join("proj/media/kick.wav"), &wav_a).unwrap();
        assert!((samples_a[0] - 0.25).abs() < 1e-4, "first file preserved");

        let wav_b = parse_wav(&dir.join("proj/media/kick-1.wav")).unwrap();
        let samples_b = decode_wav_frames(&dir.join("proj/media/kick-1.wav"), &wav_b).unwrap();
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
