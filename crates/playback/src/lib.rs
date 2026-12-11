//! Disk-backed WAV playback lines and the document→lines builder.
//!
//! [`WavSource`] validates a WAV header at open (16/24-bit PCM and 32-bit
//! IEEE float, 48 kHz, mono or stereo) and stays disk-backed: each render
//! window seeks and reads only the frames in that window, so an arbitrarily
//! long source never loads into memory. [`ClipLine`] places a source on the
//! session timeline at a document position and length, scaled by the track
//! gain, as an `interfaces::PlaybackSource`.
//!
//! [`build_lines`] walks `tracks[].clips[]`, resolving each clip's
//! `content.source` against `sources[]` and the output route
//! track→`channel.output.bus`→`buses[].channel.output.port`. Every line must
//! resolve to the same output port (one sink per project); any miss — a
//! missing source id, an unreadable or non-48k file, a clip without a
//! `length`, a track without a bus, a bus without a port — fails before
//! anything starts.
//!
//! [`import_audio`] converts WAV inputs at any supported coding/rate and
//! compressed inputs (mp3, ogg/vorbis, flac, aiff) into `<project>/media/`
//! as 48 kHz / 24-bit PCM WAVs and registers a `sources[]` entry per file.
//! Sessions never resample: a non-48 kHz source fails at plan time and the
//! error names `carma import`.

#![forbid(unsafe_code)]

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use config::FileConfig;
use interfaces::{Config, PlaybackSource, Recorder, CHANNELS, QUANTUM, SAMPLE_RATE};
use recorder::WavRecorder;
use serde_json::{json, Value};

/// A disk-backed WAV source validated at open. The file stays open and the
/// reader seeks to each requested span, so only the rendered window ever
/// crosses the disk.
pub struct WavSource {
    file: File,
    /// 1 = integer PCM, 3 = IEEE float.
    format: u16,
    bits: u16,
    channels: u16,
    sample_rate: u32,
    /// Byte offset of the `data` chunk payload.
    data_start: u64,
    /// Total frames in the data chunk.
    frames: u64,
    /// One raw read, reused across windows.
    raw: Vec<u8>,
}

/// Raw header facts for one WAV file, shared by [`WavSource::open`] and the
/// media-import converter.
struct WavFile {
    format: u16,
    bits: u16,
    channels: u16,
    sample_rate: u32,
    data_start: u64,
    data_bytes: u64,
}

/// Parses the RIFF/WAVE container of `path`: walks the chunks and returns
/// the coding and data facts without validating them. Errors name the file —
/// a missing file is "cannot open source file", a non-WAV container "is not
/// a WAV file", a broken chunk walk names the malformed chunk.
fn parse_wav(path: &Path) -> Result<WavFile, String> {
    let mut file =
        File::open(path).map_err(|e| format!("cannot open source file {}: {e}", path.display()))?;
    let mut head = [0u8; 12];
    file.read_exact(&mut head)
        .map_err(|e| format!("cannot read source header {}: {e}", path.display()))?;
    if &head[0..4] != b"RIFF" || &head[8..12] != b"WAVE" {
        return Err(format!("{} is not a WAV file", path.display()));
    }

    // Walk the chunks from offset 12: `fmt ` carries the coding, `data`
    // the payload offset and byte count, anything else is skipped.
    let mut format: Option<u16> = None;
    let mut bits: Option<u16> = None;
    let mut channels: Option<u16> = None;
    let mut sample_rate: Option<u32> = None;
    let mut data_start: Option<u64> = None;
    let mut data_bytes = 0u64;
    let mut pos = 12u64;
    loop {
        file.seek(SeekFrom::Start(pos))
            .map_err(|e| format!("cannot read source header {}: {e}", path.display()))?;
        let mut id = [0u8; 4];
        if file
            .read_exact(&mut id)
            .map_err(|e| format!("cannot read source header {}: {e}", path.display()))
            .is_err()
        {
            break;
        }
        let mut size = [0u8; 4];
        file.read_exact(&mut size)
            .map_err(|e| format!("cannot read source header {}: {e}", path.display()))?;
        let size = u64::from(u32::from_le_bytes(size));
        match &id {
            b"fmt " => {
                // A well-formed fmt chunk is at least 16 bytes; encoders may
                // pad it (e.g. 18 or 40 bytes with extra fields).
                let mut fmt = [0u8; 16];
                file.read_exact(&mut fmt)
                    .map_err(|_| format!("{} has a malformed fmt chunk", path.display()))?;
                format = Some(u16::from_le_bytes([fmt[0], fmt[1]]));
                channels = Some(u16::from_le_bytes([fmt[2], fmt[3]]));
                sample_rate = Some(u32::from_le_bytes([fmt[4], fmt[5], fmt[6], fmt[7]]));
                bits = Some(u16::from_le_bytes([fmt[14], fmt[15]]));
            }
            b"data" => {
                data_start = Some(pos + 8);
                data_bytes = size;
            }
            _ => {}
        }
        pos += 8 + size + (size % 2);
    }

    let format = format.ok_or_else(|| format!("{} has no fmt chunk", path.display()))?;
    let bits = bits.unwrap_or(0);
    let channels = channels.ok_or_else(|| format!("{} has no fmt chunk", path.display()))?;
    let sample_rate = sample_rate.ok_or_else(|| format!("{} has no fmt chunk", path.display()))?;
    let data_start = data_start.ok_or_else(|| format!("{} has no data chunk", path.display()))?;
    Ok(WavFile {
        format,
        bits,
        channels,
        sample_rate,
        data_start,
        data_bytes,
    })
}

/// Coding/shape checks every playable source must pass: bit depth, format tag
/// and channel count. The sample rate is the caller's decision —
/// [`WavSource::open`] demands 48 kHz, the import converter accepts any rate
/// and converts.
fn validate_coding(path: &Path, wav: &WavFile) -> Result<(), String> {
    if wav.format == 1 && !(wav.bits == 16 || wav.bits == 24) {
        return Err(format!(
            "{} uses unsupported PCM bit depth {} (16-bit or 24-bit only)",
            path.display(),
            wav.bits
        ));
    }
    if wav.format == 3 && wav.bits != 32 {
        return Err(format!(
            "{} uses unsupported float bit depth {} (32-bit float only)",
            path.display(),
            wav.bits
        ));
    }
    if wav.format != 1 && wav.format != 3 {
        return Err(format!(
            "{} uses unsupported WAV format {} (PCM or IEEE float only)",
            path.display(),
            wav.format
        ));
    }
    if wav.channels != 1 && wav.channels != 2 {
        return Err(format!(
            "{} uses unsupported channel count {} (mono or stereo only)",
            path.display(),
            wav.channels
        ));
    }
    Ok(())
}

/// Whether `path` starts with the RIFF/WAVE container markers, without
/// validating the chunks. Import uses this to route a file either to the WAV
/// path or to the compressed-format decoder.
fn is_wav_container(path: &Path) -> Result<bool, String> {
    let mut file =
        File::open(path).map_err(|e| format!("cannot open source file {}: {e}", path.display()))?;
    let mut head = [0u8; 12];
    if file
        .read_exact(&mut head)
        .map_err(|e| format!("cannot read source header {}: {e}", path.display()))
        .is_err()
    {
        return Ok(false);
    }
    Ok(&head[0..4] == b"RIFF" && &head[8..12] == b"WAVE")
}

/// One sample in little-endian source encoding, scaled to `[-1, 1]`.
fn decode_sample(format: u16, bits: u16, bytes: &[u8]) -> Result<f32, String> {
    match (format, bits) {
        (1, 16) => {
            let raw = i16::from_le_bytes(bytes[..2].try_into().expect("16-bit sample"));
            Ok(f32::from(raw) / 32_768.0)
        }
        (1, 24) => {
            let mut raw =
                i32::from(bytes[0]) | (i32::from(bytes[1]) << 8) | (i32::from(bytes[2]) << 16);
            if raw & 0x80_0000 != 0 {
                raw -= 0x100_0000;
            }
            Ok(raw as f32 / 8_388_608.0)
        }
        (3, 32) => Ok(f32::from_le_bytes(
            bytes[..4].try_into().expect("float sample"),
        )),
        _ => unreachable!("validate_coding checks the format and bit depth"),
    }
}

/// Decodes the whole data chunk of `wav` as interleaved f32 samples (the
/// WAV path of the import converter, which accepts any sample rate).
fn decode_wav_frames(path: &Path, wav: &WavFile) -> Result<Vec<f32>, String> {
    let mut file =
        File::open(path).map_err(|e| format!("cannot open source file {}: {e}", path.display()))?;
    file.seek(SeekFrom::Start(wav.data_start))
        .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    let mut raw = vec![0u8; wav.data_bytes as usize];
    file.read_exact(&mut raw)
        .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    let spb = usize::from(wav.bits / 8);
    let channels = usize::from(wav.channels);
    let frames = wav.data_bytes as usize / (channels * spb);
    let mut out = Vec::with_capacity(frames * channels);
    for f in 0..frames {
        for c in 0..channels {
            let base = (f * channels + c) * spb;
            out.push(decode_sample(wav.format, wav.bits, &raw[base..base + spb])?);
        }
    }
    Ok(out)
}

impl WavSource {
    /// Opens `path` and validates the header: a missing file, a file that is
    /// not a WAV, an unsupported format/bit depth/channel count or a sample
    /// rate other than 48 kHz all fail. The rate gate is a session invariant
    /// (the playback timeline is 48 kHz); conversion happens only through
    /// [`import_audio`], so the error names `carma import`.
    pub fn open(path: &Path) -> Result<Self, String> {
        let wav = parse_wav(path)?;
        validate_coding(path, &wav)?;
        if wav.sample_rate != SAMPLE_RATE {
            return Err(format!(
                "sample rate {} is not 48000; run `carma import` on {} first",
                wav.sample_rate,
                path.display()
            ));
        }
        let file = File::open(path)
            .map_err(|e| format!("cannot open source file {}: {e}", path.display()))?;
        let bytes_per_sample = u64::from(wav.bits / 8);
        let frames = wav.data_bytes / (u64::from(wav.channels) * bytes_per_sample);
        Ok(Self {
            file,
            format: wav.format,
            bits: wav.bits,
            channels: wav.channels,
            sample_rate: wav.sample_rate,
            data_start: wav.data_start,
            frames,
            raw: Vec::new(),
        })
    }

    pub fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    pub fn channels(&self) -> usize {
        usize::from(self.channels)
    }

    /// Total frames in the source's data chunk.
    pub fn frames(&self) -> u64 {
        self.frames
    }

    /// Decodes source frames `[first, first + n)` into `out` as interleaved
    /// stereo `f32` (a mono source duplicates its single channel). `out` must
    /// hold `n * 2` values. Callers keep `first + n` within
    /// [`WavSource::frames`].
    fn read_frames(&mut self, first: u64, n: usize, out: &mut [f32]) -> Result<(), String> {
        let bytes_per_sample = u64::from(self.bits / 8);
        let frame_bytes = u64::from(self.channels) * bytes_per_sample;
        self.raw.clear();
        self.raw.resize(n * frame_bytes as usize, 0);
        self.file
            .seek(SeekFrom::Start(self.data_start + first * frame_bytes))
            .map_err(|e| format!("seek source: {e}"))?;
        self.file
            .read_exact(&mut self.raw)
            .map_err(|e| format!("read source: {e}"))?;
        for f in 0..n {
            let base = f * frame_bytes as usize;
            let l = self.decode(&self.raw[base..base + bytes_per_sample as usize])?;
            if self.channels == 1 {
                out[f * 2] = l;
                out[f * 2 + 1] = l;
            } else {
                let r = self.decode(&self.raw[base + bytes_per_sample as usize..])?;
                out[f * 2] = l;
                out[f * 2 + 1] = r;
            }
        }
        Ok(())
    }

    /// One sample in little-endian source encoding, scaled to `[-1, 1]`.
    fn decode(&self, bytes: &[u8]) -> Result<f32, String> {
        decode_sample(self.format, self.bits, bytes)
    }
}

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

    let mut config = FileConfig::open(config_path).map_err(|e| format!("not a project: {e}"))?;
    let project_dir = config_path.parent().unwrap_or(Path::new("."));
    let media_dir = project_dir.join("media");

    enum Input {
        /// A WAV container with validated coding (any rate).
        Wav(WavFile),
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
        while target.exists() {
            n += 1;
            target = media_dir.join(format!("{base}-{n}.wav"));
        }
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
                } // Explicit `&[f32]`: the resampler takes a slice, not an owned buffer.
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

    // Phase 4 — append one `sources[]` entry per imported file and persist
    // the document (only now, once every conversion succeeded).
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
        .ok_or_else(|| "sources is not an array".to_string())?;
    for ((input, _), result) in inputs.iter().zip(&results) {
        let stem = input
            .file_stem()
            .ok_or_else(|| format!("cannot import {}: no file name", input.display()))?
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
        .map_err(|e| format!("cannot update the project: {e}"))?;
    config
        .save()
        .map_err(|e| format!("cannot save the project: {e}"))?;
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

/// One configured clip rendered on the session timeline: the source content
/// from `source_offset` plays at session position `start` for `length`
/// frames, scaled by the track gain. Frames outside the clip render silent.
pub struct ClipLine {
    source: WavSource,
    /// Session-timeline frame where the clip starts.
    start: u64,
    /// Frames actually rendered (the document length clamped at the source
    /// end).
    length: u64,
    /// First source frame played (`content.offset`).
    source_offset: u64,
    /// `track.channel.gain.value`.
    gain: f32,
}

impl PlaybackSource for ClipLine {
    fn render(&mut self, position: u64, out: &mut [f32]) {
        out.fill(0.0);
        let frames = out.len() / CHANNELS;
        if frames == 0 {
            return;
        }
        // Overlap of the window [position, position+frames) with the clip
        // [start, start+length); nothing outside renders.
        let a = position.max(self.start);
        let b = position
            .saturating_add(frames as u64)
            .min(self.start.saturating_add(self.length));
        if a >= b {
            return;
        }
        let out_first = (a - position) as usize * CHANNELS;
        let n = (b - a) as usize;
        let src_first = self.source_offset.saturating_add(a - self.start);
        let span = &mut out[out_first..out_first + n * CHANNELS];
        if self.source.read_frames(src_first, n, span).is_err() {
            // A source read failure mid-session (e.g. the file vanished) leaves
            // the window silent instead of aborting the whole session.
            span.fill(0.0);
            return;
        }
        if self.gain != 1.0 {
            for s in span.iter_mut() {
                *s *= self.gain;
            }
        }
    }
}

/// The result of [`build_lines`]: the rendered lines plus the single output
/// port they all route to (`None` when there are no lines, so a clipless
/// project is a legal silent session).
pub struct BuiltLines {
    pub lines: Vec<Box<dyn PlaybackSource + Send>>,
    pub output_port: Option<String>,
}

/// Walks `tracks[].clips[]` and builds one [`ClipLine`] per clip, resolving
/// each `content.source` against `sources[]` and the output route
/// track→`channel.output.bus`→`buses[].channel.output.port`. All lines must
/// resolve to the same port (one sink per project). Any miss — unknown source
/// id, missing file, non-48k source, clip without a `length`, track without a
/// bus, unknown bus, bus without an output port, clips on multiple ports —
/// is an error before anything starts. Audio-tick positions resolve strictly;
/// a count that does not land on an exact frame is an error, never floored.
pub fn build_lines(config: &FileConfig, base: &Path) -> Result<BuiltLines, String> {
    let sources = config.sources();
    let buses = config.buses();
    let mut lines: Vec<Box<dyn PlaybackSource + Send>> = Vec::new();
    let mut output_port: Option<String> = None;
    for track in config.tracks() {
        if track.clips.is_empty() {
            continue;
        }
        let track_label = track
            .id
            .as_deref()
            .unwrap_or_else(|| track.name.as_deref().unwrap_or("<unnamed>"));
        let bus_id = track
            .output_bus
            .as_deref()
            .ok_or_else(|| format!("track {track_label} has clips but no output bus"))?;
        let bus = buses
            .iter()
            .find(|b| b.id.as_deref() == Some(bus_id))
            .ok_or_else(|| format!("track {track_label} routes to unknown bus {bus_id}"))?;
        let port = bus
            .output_port
            .as_deref()
            .ok_or_else(|| format!("bus {bus_id} has no output port"))?;
        match &output_port {
            Some(existing) if existing != port => {
                return Err(format!(
                    "clips route to multiple output ports: {existing} and {port}"
                ));
            }
            _ => output_port = Some(port.to_string()),
        }
        let gain = track.gain.unwrap_or(1.0) as f32;
        for clip in &track.clips {
            let label = clip.id.as_deref().unwrap_or("<unnamed>");
            let length_ticks = clip
                .length_ticks
                .ok_or_else(|| format!("clip {label} has no length"))?;
            let src = sources
                .iter()
                .find(|s| s.id.as_deref() == Some(clip.source.as_str()))
                .ok_or_else(|| format!("clip {label} references unknown source {}", clip.source))?;
            let start = config
                .tick_to_frame(clip.position_ticks)
                .map_err(|e| format!("clip {label}: {e}"))?;
            let length = config
                .tick_to_frame(length_ticks)
                .map_err(|e| format!("clip {label}: {e}"))?;
            let source_offset = match clip.offset_ticks {
                Some(t) => config
                    .tick_to_frame(t)
                    .map_err(|e| format!("clip {label}: {e}"))?,
                None => 0,
            };
            let wav = WavSource::open(&base.join(&src.path))?;
            // A known length clamps at the source end; an offset beyond the
            // source renders nothing.
            let avail = wav.frames().saturating_sub(source_offset);
            lines.push(Box::new(ClipLine {
                source: wav,
                start,
                length: length.min(avail),
                source_offset,
                gain,
            }) as Box<dyn PlaybackSource + Send>);
        }
    }
    Ok(BuiltLines { lines, output_port })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Encodes interleaved samples into a WAV body in the given coding and
    /// returns the full file bytes with a correct 44-byte header.
    fn wav_bytes(format: u16, bits: u16, channels: u16, rate: u32, interleaved: &[f32]) -> Vec<u8> {
        let block_align = channels * bits / 8;
        let byte_rate = rate * u32::from(block_align);
        let body_len = interleaved.len() * usize::from(bits / 8);
        let mut out = Vec::with_capacity(44 + body_len);
        out.extend_from_slice(b"RIFF");
        out.extend_from_slice(&(36 + body_len as u32).to_le_bytes());
        out.extend_from_slice(b"WAVE");
        out.extend_from_slice(b"fmt ");
        out.extend_from_slice(&16u32.to_le_bytes());
        out.extend_from_slice(&format.to_le_bytes());
        out.extend_from_slice(&channels.to_le_bytes());
        out.extend_from_slice(&rate.to_le_bytes());
        out.extend_from_slice(&byte_rate.to_le_bytes());
        out.extend_from_slice(&block_align.to_le_bytes());
        out.extend_from_slice(&bits.to_le_bytes());
        out.extend_from_slice(b"data");
        out.extend_from_slice(&(body_len as u32).to_le_bytes());
        for &s in interleaved {
            match (format, bits) {
                (1, 16) => {
                    let v = (s.clamp(-1.0, 1.0) * 32_767.0) as i16;
                    out.extend_from_slice(&v.to_le_bytes());
                }
                (1, 24) => {
                    let v = (s.clamp(-1.0, 1.0) * 8_388_607.0) as i32;
                    out.extend_from_slice(&v.to_le_bytes()[..3]);
                }
                (3, 32) => out.extend_from_slice(&s.to_le_bytes()),
                other => panic!("unsupported fixture coding {other:?}"),
            }
        }
        out
    }

    fn write_wav(path: &Path, bytes: &[u8]) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, bytes).unwrap();
    }

    fn temp_dir(label: &str) -> std::path::PathBuf {
        let dir =
            std::env::temp_dir().join(format!("carma_playback_{label}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// A constant stereo 24-bit 48k fixture, `frames` long at `value`.
    fn constant24(
        dir: &std::path::Path,
        name: &str,
        frames: usize,
        value: f32,
    ) -> std::path::PathBuf {
        let path = dir.join(name);
        write_wav(
            &path,
            &wav_bytes(1, 24, 2, 48_000, &vec![value; frames * 2]),
        );
        path
    }

    /// The canonical clip project: one source, one track with one clip at 1 s
    /// (282240000 ticks) of 2 s length, one Master bus to port "out-1".
    fn project(source: &str) -> String {
        format!(
            r#"{{
  "sample_rate": 48000,
  "ticks_per_second": 282240000,
  "subdivisions_per_quarter_note": 960,
  "sources": [{{ "id": "src-1", "path": "{source}" }}],
  "tracks": [
    {{
      "id": "trk-1",
      "name": "Drums",
      "channel": {{ "gain": {{ "id": "g-1", "value": 0.8 }}, "output": {{ "bus": "bus-master" }} }},
      "clips": [
        {{
          "id": "clip-1",
          "position": {{ "audio": 282240000 }},
          "length": {{ "audio": 564480000 }},
          "content": {{ "type": "audio", "source": "src-1", "offset": 0 }}
        }}
      ]
    }}
  ],
  "buses": [
    {{ "id": "bus-master", "name": "Master", "channel": {{ "output": {{ "port": "out-1" }} }} }}
  ]
}}"#
        )
    }

    fn open(dir: &std::path::Path, source: &str) -> FileConfig {
        let path = dir.join("project.json");
        std::fs::write(&path, project(source)).unwrap();
        FileConfig::open(&path).unwrap()
    }

    /// The error string of a fallible result that must fail.
    fn expect_err<T>(r: Result<T, String>, what: &str) -> String {
        match r {
            Ok(_) => panic!("{what} must fail"),
            Err(e) => e,
        }
    }

    /// Reads a WAV source through `WavSource` and collects `span` frames from
    /// `first`, for assertions against the decoded content.
    fn read_span(dir: &std::path::Path, source: &str, first: u64, span: usize) -> Vec<f32> {
        let mut wav = WavSource::open(&dir.join(source)).unwrap();
        let mut out = vec![0.0f32; span * 2];
        wav.read_frames(first, span, &mut out).unwrap();
        out
    }

    #[test]
    fn reads_16_24_and_float_at_48k_and_duplicates_mono() {
        let dir = temp_dir("formats");
        // 8 frames of interleaved values [-1, 0.5, 0.25, -0.25].
        let vals: Vec<f32> = [-1.0, 0.5, 0.25, -0.25].to_vec();
        // 16-bit stereo.
        let mut interleaved = Vec::new();
        for i in 0..8 {
            interleaved.push(vals[i % 4]);
            interleaved.push(vals[(i + 1) % 4]);
        }
        write_wav(
            &dir.join("s16.wav"),
            &wav_bytes(1, 16, 2, 48_000, &interleaved),
        );
        write_wav(
            &dir.join("s24.wav"),
            &wav_bytes(1, 24, 2, 48_000, &interleaved),
        );
        write_wav(
            &dir.join("s32f.wav"),
            &wav_bytes(3, 32, 2, 48_000, &interleaved),
        );
        // Mono 24-bit: frames hold one sample, duplicated to both channels.
        let mono_vals: Vec<f32> = (0..8).map(|i| vals[i % 4]).collect();
        write_wav(
            &dir.join("mono.wav"),
            &wav_bytes(1, 24, 1, 48_000, &mono_vals),
        );

        for name in ["s16.wav", "s24.wav", "s32f.wav"] {
            let wav = WavSource::open(&dir.join(name)).unwrap();
            assert_eq!(wav.sample_rate(), 48_000, "{name} rate");
            assert_eq!(wav.channels(), 2, "{name} channels");
            assert_eq!(wav.frames(), 8, "{name} frames");
            let out = read_span(&dir, name, 0, 8);
            for i in 0..8 {
                let expected = interleaved[i];
                let tolerance = if name == "s16.wav" { 1e-4 } else { 1e-5 };
                assert!(
                    (out[i] - expected).abs() < tolerance,
                    "{name} sample {i}: {} vs {expected}",
                    out[i]
                );
            }
        }

        let m = WavSource::open(&dir.join("mono.wav")).unwrap();
        assert_eq!(m.channels(), 1);
        let out = read_span(&dir, "mono.wav", 0, 8);
        for i in 0..8 {
            assert_eq!(out[i * 2], out[i * 2 + 1], "mono must duplicate L/R");
            assert!((out[i * 2] - mono_vals[i]).abs() < 1e-5);
        }

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn non_48k_source_fails_and_points_at_carma_import() {
        let dir = temp_dir("rate");
        write_wav(
            &dir.join("s44.wav"),
            &wav_bytes(1, 24, 2, 44_100, &[0.0; 8]),
        );
        let err = expect_err(WavSource::open(&dir.join("s44.wav")), "non-48k open");
        assert!(
            err.contains("sample rate 44100 is not 48000"),
            "must name the rate: {err}"
        );
        assert!(
            err.contains("carma import"),
            "must point at the conversion command: {err}"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn resampler_converts_a_44100_tone_to_48k_preserving_pitch() {
        let dir = temp_dir("pitch");
        std::fs::create_dir_all(dir.join("proj")).unwrap();
        std::fs::write(
            dir.join("proj/project.json"),
            r#"{"sample_rate":48000,"ticks_per_second":282240000,"sources":[],"tracks":[],"buses":[]}"#,
        )
        .unwrap();

        // 1 s of 1 kHz at 44.1 kHz / 16-bit stereo, imported from outside
        // the project folder.
        let mut tone = Vec::with_capacity(44_100 * 2);
        for f in 0..44_100usize {
            let v = (2.0 * std::f64::consts::PI * 1000.0 * f as f64 / 44_100.0).sin() as f32;
            tone.push(v);
            tone.push(v);
        }
        let source = dir.join("media44/test.wav");
        write_wav(&source, &wav_bytes(1, 16, 2, 44_100, &tone));

        let imported = import_audio(&dir.join("proj/project.json"), &[source]).unwrap();
        assert_eq!(imported.len(), 1);
        assert_eq!(imported[0].path, "media/test.wav");

        // The windowed-sinc conversion keeps the 1 kHz pitch: a 0.1 s window
        // of the 48 kHz file holds 100 cycles, i.e. ~200 zero crossings (the
        // half-open window begins and ends on a zero, so the boundary
        // crossings fall outside and 199 is exact). A shifted frequency (e.g.
        // 950 Hz) would give ~190, far outside the tolerance.
        let out = read_span(&dir.join("proj"), "media/test.wav", 6_000, 4_800);
        let crossings = out
            .chunks(2)
            .map(|c| c[0])
            .collect::<Vec<_>>()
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
    fn missing_file_and_unwav_data_error() {
        let dir = temp_dir("bad");
        let err = expect_err(WavSource::open(&dir.join("nope.wav")), "missing open");
        assert!(
            err.contains("cannot open source file"),
            "must name the file: {err}"
        );
        std::fs::write(dir.join("garbage.wav"), b"not a wav at all").unwrap();
        let err = expect_err(WavSource::open(&dir.join("garbage.wav")), "garbage open");
        assert!(err.contains("not a WAV file"), "got: {err}");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn clip_line_renders_gain_scaled_content_at_its_position_only() {
        let dir = temp_dir("line");
        let path = constant24(&dir, "tone.wav", 48000, 0.25);
        let mut line = ClipLine {
            source: WavSource::open(&path).unwrap(),
            start: 100,
            length: 50,
            source_offset: 0,
            gain: 0.5,
        };
        // Window [50, 250): clip covers timeline [100, 150), which lands on
        // out frames [50, 100).
        let mut out = vec![0.0f32; 200 * 2];
        line.render(50, &mut out);
        for f in 0..200 {
            let expected = if (50..100).contains(&f) { 0.125 } else { 0.0 };
            assert!(
                (out[f * 2] - expected).abs() < 1e-5 && (out[f * 2 + 1] - expected).abs() < 1e-5,
                "frame {f}: got {}, want {expected}",
                out[f * 2]
            );
        }
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn clip_line_source_offset_shifts_the_played_content() {
        let dir = temp_dir("offset");
        // Constant 0.25 source; offset 1000 starts the clip mid-source.
        let path = constant24(&dir, "tone.wav", 48000, 0.25);
        let mut line = ClipLine {
            source: WavSource::open(&path).unwrap(),
            start: 0,
            length: 500,
            source_offset: 1000,
            gain: 1.0,
        };
        let mut out = vec![0.0f32; 500 * 2];
        line.render(0, &mut out);
        assert!(
            out.iter().all(|s| (s - 0.25).abs() < 1e-5),
            "content must come from the offset span"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn builder_resolves_lines_and_reports_the_single_output_port() {
        let dir = temp_dir("build");
        constant24(&dir, "media/tone.wav", 48000, 0.25);
        let config = open(&dir, "media/tone.wav");
        let built = build_lines(&config, &dir).unwrap();
        assert_eq!(built.output_port.as_deref(), Some("out-1"));
        assert_eq!(built.lines.len(), 1);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn builder_fails_fast_on_every_route_or_content_miss() {
        let dir = temp_dir("misses");
        constant24(&dir, "media/tone.wav", 48000, 0.25);

        // Clip without length.
        let no_len = dir.join("nolength.json");
        std::fs::write(
            &no_len,
            r#"{"sample_rate":48000,"ticks_per_second":282240000,"sources":[{"id":"src-1","path":"media/tone.wav"}],
  "tracks":[{"id":"trk-1","channel":{"output":{"bus":"bus-master"}},"clips":[
    {"id":"clip-1","position":{"audio":0},"content":{"type":"audio","source":"src-1"}}
  ]}],
  "buses":[{"id":"bus-master","channel":{"output":{"port":"out-1"}}}]}"#,
        )
        .unwrap();
        let err = expect_err(
            build_lines(&FileConfig::open(&no_len).unwrap(), &dir),
            "clip without length",
        );
        assert!(err.contains("clip clip-1 has no length"), "got: {err}");

        // Unknown source id.
        let bad_src = dir.join("badsrc.json");
        std::fs::write(
            &bad_src,
            r#"{"sample_rate":48000,"ticks_per_second":282240000,"sources":[{"id":"src-1","path":"media/tone.wav"}],
  "tracks":[{"id":"trk-1","channel":{"output":{"bus":"bus-master"}},"clips":[
    {"id":"clip-1","position":{"audio":0},"length":{"audio":5880},"content":{"type":"audio","source":"src-9"}}
  ]}],
  "buses":[{"id":"bus-master","channel":{"output":{"port":"out-1"}}}]}"#,
        )
        .unwrap();
        let err = expect_err(
            build_lines(&FileConfig::open(&bad_src).unwrap(), &dir),
            "unknown source",
        );
        assert!(
            err.contains("references unknown source src-9"),
            "got: {err}"
        );

        // Track with clips but no bus.
        let no_bus = dir.join("nobus.json");
        std::fs::write(
            &no_bus,
            r#"{"sample_rate":48000,"ticks_per_second":282240000,"sources":[{"id":"src-1","path":"media/tone.wav"}],
  "tracks":[{"id":"trk-1","clips":[
    {"id":"clip-1","position":{"audio":0},"length":{"audio":5880},"content":{"type":"audio","source":"src-1"}}
  ]}]}"#,
        )
        .unwrap();
        let err = expect_err(
            build_lines(&FileConfig::open(&no_bus).unwrap(), &dir),
            "track without bus",
        );
        assert!(err.contains("has clips but no output bus"), "got: {err}");

        // Bus without an output port.
        let no_port = dir.join("noport.json");
        std::fs::write(
            &no_port,
            r#"{"sample_rate":48000,"ticks_per_second":282240000,"sources":[{"id":"src-1","path":"media/tone.wav"}],
  "tracks":[{"id":"trk-1","channel":{"output":{"bus":"bus-master"}},"clips":[
    {"id":"clip-1","position":{"audio":0},"length":{"audio":5880},"content":{"type":"audio","source":"src-1"}}
  ]}],
  "buses":[{"id":"bus-master","channel":{}}]}"#,
        )
        .unwrap();
        let err = expect_err(
            build_lines(&FileConfig::open(&no_port).unwrap(), &dir),
            "bus without port",
        );
        assert!(
            err.contains("bus bus-master has no output port"),
            "got: {err}"
        );

        // Two tracks routing to different ports.
        let two_ports = dir.join("twoports.json");
        std::fs::write(
            &two_ports,
            r#"{"sample_rate":48000,"ticks_per_second":282240000,"sources":[{"id":"src-1","path":"media/tone.wav"}],
  "tracks":[
    {"id":"trk-1","channel":{"output":{"bus":"bus-a"}},"clips":[
      {"id":"clip-1","position":{"audio":0},"length":{"audio":5880},"content":{"type":"audio","source":"src-1"}}
    ]},
    {"id":"trk-2","channel":{"output":{"bus":"bus-b"}},"clips":[
      {"id":"clip-2","position":{"audio":58800},"length":{"audio":5880},"content":{"type":"audio","source":"src-1"}}
    ]}
  ],
  "buses":[
    {"id":"bus-a","channel":{"output":{"port":"out-1"}}},
    {"id":"bus-b","channel":{"output":{"port":"out-2"}}}
  ]}"#,
        )
        .unwrap();
        let err = expect_err(
            build_lines(&FileConfig::open(&two_ports).unwrap(), &dir),
            "multiple ports",
        );
        assert!(
            err.contains("clips route to multiple output ports: out-1 and out-2"),
            "got: {err}"
        );

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn builder_returns_no_port_for_a_clipless_document() {
        let dir = temp_dir("empty");
        std::fs::write(
            dir.join("project.json"),
            r#"{"sample_rate":48000,"ticks_per_second":282240000,"sources":[],"tracks":[],"buses":[]}"#,
        )
        .unwrap();
        let built =
            build_lines(&FileConfig::open(&dir.join("project.json")).unwrap(), &dir).unwrap();
        assert!(built.lines.is_empty());
        assert!(built.output_port.is_none());
        std::fs::remove_dir_all(&dir).ok();
    }
}
