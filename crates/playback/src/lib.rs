//! Disk-backed WAV playback lines and the document→lines builder.
//!
//! [`WavSource`] validates a WAV header at open (16/24-bit PCM and 32-bit
//! IEEE float, 48 kHz, mono or stereo; header parsing via the `wav` crate)
//! and stays disk-backed: each render window seeks and reads only the frames
//! in that window, so an arbitrarily long source never loads into memory.
//! [`ClipLine`] places a source on the session timeline at a document
//! position and length, scaled by the track gain, as an
//! `interfaces::PlaybackSource`.
//!
//! [`build_lines`] walks `tracks[].clips[]`, resolving each clip's
//! `content.source` against `sources[]` and the output route
//! track→`channel.output.bus`→`buses[].channel.output.port`. Every line must
//! resolve to the same output port (one sink per project); any miss — a
//! missing source id, an unreadable or non-48k file, a clip without a
//! `length`, a track without a bus, a bus without a port — fails before
//! anything starts.
//!
//! Sessions never resample: a non-48 kHz source fails at plan time and the
//! error names `carma import` (media conversion lives in the `import` crate).

#![forbid(unsafe_code)]

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

use config::FileConfig;
use interfaces::{PlaybackSource, CHANNELS, SAMPLE_RATE};
use wav::{decode_sample, parse_wav, validate_coding};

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

impl WavSource {
    /// Opens `path` and validates the header: a missing file, a file that is
    /// not a WAV, an unsupported format/bit depth/channel count or a sample
    /// rate other than 48 kHz all fail. The rate gate is a session invariant
    /// (the playback timeline is 48 kHz); conversion happens only through
    /// the `import` crate, so the error names `carma import`.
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
/// One validated, enabled `playback.loops` region resolved to frames: a
/// looping section on a playback session's timeline. While the session walk
/// is inside the section it cycles within `[start, end)`, `passes` times
/// total (`None` = `"forever"`, the session never leaves); afterwards the
/// walk continues linearly past `end`. Resolved from the document by
/// [`resolve_loops`]; sections never overlap and always satisfy
/// `end > start`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LoopSection {
    /// First frame of the section on the document timeline.
    pub start: u64,
    /// First frame past the section (exclusive end).
    pub end: u64,
    /// Total passes of `[start, end)`; `None` loops forever.
    pub passes: Option<u64>,
}

/// Maps a session walk position to the position it renders at: inside an
/// active section this is the cycling position (`start..end`, repeatedly),
/// outside every active section the walk itself. A section is active from its
/// `start` through `passes` laps (`None` never ends); a position before the
/// first section, between sections or past a finished count is linear.
/// The section whose looping window contains walk position `p`, if any. A
/// section is active from its `start` through `passes` laps (`None` never
/// ends); a position before the first section, between sections or past a
/// finished count is linear (`None`). Sections are disjoint, so at most one
/// matches.
pub fn active_section(sections: &[LoopSection], p: u64) -> Option<&LoopSection> {
    sections.iter().find(|s| match s.passes {
        Some(n) => {
            let len = s.end - s.start;
            p >= s.start && p < s.start.saturating_add(n * len)
        }
        None => p >= s.start,
    })
}

/// Returns the position a line renders at (`None` = linear walk position):
/// inside an active section the cyclic position `start..end`, otherwise the
/// walk itself. Determined by the same [`active_section`] the renderer uses,
/// so the reported position and the rendered audio can never disagree.
pub fn folded_position(sections: &[LoopSection], position: u64) -> Option<u64> {
    active_section(sections, position).map(|s| s.start + (position - s.start) % (s.end - s.start))
}

/// Resolves and validates the document's enabled `playback.loops` regions
/// into [`LoopSection`]s, in document order. Strict, fail-fast rules (a
/// playback session honors them before anything starts; a take never reads
/// loops): an enabled region's `repeat_count` must be `"forever"` or an
/// integer `>= 1` (absent, zero or junk counts error), `end` must strictly
/// exceed `start`, and enabled regions must not overlap. Disabled regions
/// (`enabled: false`) are ignored entirely — not even validated. An absent
/// `enabled` counts as enabled.
pub fn resolve_loops(config: &FileConfig) -> Result<Vec<LoopSection>, String> {
    let loops = config.playback_config().loops;
    let mut sections: Vec<LoopSection> = Vec::new();
    for l in &loops {
        if l.enabled == Some(false) {
            continue;
        }
        let label = l.id.as_deref().unwrap_or("<unnamed>");
        let passes = match l.repeat_count.as_deref() {
            Some("forever") => None,
            Some(count) => match count.parse::<u64>() {
                Ok(n) if n >= 1 => Some(n),
                _ => {
                    return Err(format!(
                        "loop {label}: repeat_count must be \"forever\" or an integer >= 1, got \"{count}\""
                    ));
                }
            },
            None => {
                return Err(format!(
                    "loop {label}: repeat_count must be \"forever\" or an integer >= 1"
                ));
            }
        };
        let start = config
            .tick_to_frame(l.start_ticks)
            .map_err(|e| format!("loop {label}: {e}"))?;
        let end = config
            .tick_to_frame(l.end_ticks)
            .map_err(|e| format!("loop {label}: {e}"))?;
        if end <= start {
            return Err(format!(
                "loop {label}: end must be after start (end {end}, start {start})"
            ));
        }
        if sections.iter().any(|s| start < s.end && s.start < end) {
            return Err(format!(
                "loop {label}: enabled loop regions must not overlap"
            ));
        }
        sections.push(LoopSection { start, end, passes });
    }
    Ok(sections)
}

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
    /// Looping sections this clip was built for. While a section is active the
    /// engine hands the clip *folded* positions inside the section's range;
    /// the clip renders the section's slice of its content, folding content
    /// that crosses the section's end back to the section's head. Empty in a
    /// take (never pushed to the playback plan) or in a document without
    /// enabled loops: the clip always renders at its absolute position.
    sections: Vec<LoopSection>,
}

impl PlaybackSource for ClipLine {
    fn render(&mut self, position: u64, out: &mut [f32]) {
        out.fill(0.0);
        let frames = out.len() / CHANNELS;
        if frames == 0 {
            return;
        }
        if self.sections.is_empty() {
            self.render_span(position, out);
            return;
        }
        // The caller hands a folded position while a section is active: it lies
        // inside exactly one section's range (sections do not overlap), and the
        // clip renders that section's slice of its content. Outside every
        // section the walk is linear and the position is the absolute one.
        // Copy the section out so the renders below can borrow the clip
        // mutably (a `LoopSection` is tiny and Copy).
        let Some(sec) = self
            .sections
            .iter()
            .copied()
            .find(|s| position >= s.start && position < s.end)
        else {
            self.render_span(position, out);
            return;
        };
        // A clip starting at or after the section's end never sounds while the
        // section loops; its content resumes with the later linear walk.
        if self.start >= sec.end {
            return;
        }
        // Slice pass: the clip's own content at the sweep position.
        self.render_span(position, out);
        // Fold pass: content past the section's end maps back to the section's
        // head (the re-based source start is `start - len`, content at walk
        // `d = position + len`). The fold zone is the window's overlap with
        // `[start - len, start + length - len)`, the section positions whose
        // walk `position + len` is still inside the clip; it covers clips that
        // start before the section too, and it **overwrites** the slice (the
        // two are alternatives for the same section positions, never summed) so
        // the wrap is continuous regardless of where the clip starts.
        let len = sec.end - sec.start;
        // Also within the section and inside the clip's overhang: the span
        // needs `position + len >= start` (implied by the lower bound below)
        // and `position + len < start + length` (the upper bound, via
        // `start + length - len`).
        let low = position.max(sec.start).max(self.start.saturating_sub(len));
        let high = position
            .saturating_add(frames as u64)
            .min(sec.end)
            .min(self.start.saturating_add(self.length).saturating_sub(len));
        if low >= high {
            return;
        }
        let out_first = (low - position) as usize * CHANNELS;
        let n = (high - low) as usize;
        let src_first = self.source_offset + (low + len) - self.start;
        let span = &mut out[out_first..out_first + n * CHANNELS];
        if self.source.read_frames(src_first, n, span).is_err() {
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

impl ClipLine {
    /// Renders the clip's content at its absolute position for window
    /// `[position, position + out.len() / CHANNELS)`, scaled by the gain.
    fn render_span(&mut self, position: u64, out: &mut [f32]) {
        let frames = out.len() / CHANNELS;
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
/// `sections` carries the document's enabled loop sections for a playback
/// session (each line folds its content against them while one is active);
/// a take passes `None` and every line stays linear at its absolute position.
pub fn build_lines(
    config: &FileConfig,
    base: &Path,
    sections: Option<&[LoopSection]>,
) -> Result<BuiltLines, String> {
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
                sections: sections.unwrap_or(&[]).to_vec(),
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
            sections: vec![],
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
            sections: vec![],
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
        let built = build_lines(&config, &dir, None).unwrap();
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
            build_lines(&FileConfig::open(&no_len).unwrap(), &dir, None),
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
            build_lines(&FileConfig::open(&bad_src).unwrap(), &dir, None),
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
            build_lines(&FileConfig::open(&no_bus).unwrap(), &dir, None),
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
            build_lines(&FileConfig::open(&no_port).unwrap(), &dir, None),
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
            build_lines(&FileConfig::open(&two_ports).unwrap(), &dir, None),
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
        let built = build_lines(
            &FileConfig::open(&dir.join("project.json")).unwrap(),
            &dir,
            None,
        )
        .unwrap();
        assert!(built.lines.is_empty());
        assert!(built.output_port.is_none());
        std::fs::remove_dir_all(&dir).ok();
    }

    // --- Ticket 03: looping sections ---

    /// A document with one `playback.loops` array, plus empty track surface.
    fn loops_doc(loops_json: &str) -> String {
        format!(
            r#"{{
  "sample_rate": 48000,
  "ticks_per_second": 282240000,
  "sources": [],
  "tracks": [],
  "buses": [],
  "playback": {{ "loops": {loops_json} }}
}}"#
        )
    }

    fn open_loops(loops_json: &str) -> FileConfig {
        let path = std::env::temp_dir().join(format!(
            "carma_playback_loops_{}_{}.json",
            loops_json.len(),
            std::process::id()
        ));
        std::fs::write(&path, loops_doc(loops_json)).unwrap();
        let cfg = FileConfig::open(&path).unwrap();
        std::fs::remove_file(&path).ok();
        cfg
    }

    #[test]
    fn resolve_loops_keeps_enabled_sections_in_document_order() {
        // Two enabled loops (a forever region and an integer-count region in
        // its numeric spelling), a disabled region with a junk count and a
        // disabled degenerate region: both disabled ones are ignored entirely
        // and the two enabled ones resolve in document order. 141120000 ticks
        // @ 282240000 tps = 0.5 s = 24000 frames.
        let cfg = open_loops(
            r#"[
          { "id": "a", "start": {"audio": 0}, "end": {"audio": 141120000}, "repeat_count": "forever", "enabled": true },
          { "id": "b", "start": {"audio": 141120000}, "end": {"audio": 282240000}, "repeat_count": 3, "enabled": true },
          { "id": "bad", "start": {"audio": 0}, "end": {"audio": 282240000}, "repeat_count": "bogus", "enabled": false },
          { "id": "deg", "start": {"audio": 0}, "end": {"audio": 0}, "repeat_count": "forever", "enabled": false }
        ]"#,
        );
        let loops = resolve_loops(&cfg).unwrap();
        assert_eq!(loops.len(), 2, "disabled regions must be ignored");
        assert_eq!(
            loops[0],
            LoopSection {
                start: 0,
                end: 24000,
                passes: None
            }
        );
        assert_eq!(
            loops[1],
            LoopSection {
                start: 24000,
                end: 48000,
                passes: Some(3)
            }
        );
    }

    #[test]
    fn resolve_loops_fails_fast_on_bad_counts_and_ranges() {
        // 5880 ticks = 1 frame; enabled entries must carry a usable
        // repeat_count, a strictly increasing range and no overlaps.
        for (label, loops_json, needle) in [
            (
                "absent count",
                r#"[ { "start": {"audio":0}, "end": {"audio":5880}, "enabled": true } ]"#,
                "repeat_count",
            ),
            (
                "zero count",
                r#"[ { "start": {"audio":0}, "end": {"audio":5880}, "repeat_count": "0", "enabled": true } ]"#,
                "repeat_count",
            ),
            (
                "junk count",
                r#"[ { "start": {"audio":0}, "end": {"audio":5880}, "repeat_count": "x", "enabled": true } ]"#,
                "repeat_count",
            ),
            (
                "zero-length section",
                r#"[ { "start": {"audio":0}, "end": {"audio":0}, "repeat_count": "forever", "enabled": true } ]"#,
                "end",
            ),
            (
                "backwards section",
                r#"[ { "start": {"audio":5880}, "end": {"audio":0}, "repeat_count": "forever", "enabled": true } ]"#,
                "end",
            ),
            (
                "overlapping sections",
                r#"[ { "start": {"audio":0}, "end": {"audio":11760}, "repeat_count": "forever", "enabled": true },
                    { "start": {"audio":5880}, "end": {"audio":17640}, "repeat_count": "forever", "enabled": true } ]"#,
                "must not overlap",
            ),
        ] {
            let cfg = open_loops(loops_json);
            let err = match resolve_loops(&cfg) {
                Ok(_) => panic!("{label} must fail"),
                Err(e) => e,
            };
            assert!(
                err.contains(needle),
                "{label}: error must mention {needle:?}: {err}"
            );
        }
    }

    /// A ramp source helper: `frames` of `value * ((i mod period) / period)`,
    /// per-frame distinct within `period` so any seam restart shows.
    fn ramp_wav(path: &Path, frames: usize, period: usize, value: f32) {
        let mut vals: Vec<f32> = Vec::with_capacity(frames * 2);
        for i in 0..frames {
            let v = value * ((i % period) as f32 / period as f32);
            vals.extend_from_slice(&[v, v]);
        }
        write_wav(path, &wav_bytes(1, 24, 2, 48_000, &vals));
    }

    #[test]
    fn clip_line_folds_a_crossing_clip_continuous_across_the_seam() {
        let dir = temp_dir("foldline");
        // 12000-frame ramp; clip at 23000 for 12000 frames crosses the
        // section end 24000: slice [23000, 24000) = source 0..1000, tail
        // [0, 11000) = source 1000..12000, gap [11000, 23000) silent.
        let path = dir.join("ramp.wav");
        ramp_wav(&path, 12000, 12000, 1.0);
        let mut line = ClipLine {
            source: WavSource::open(&path).unwrap(),
            start: 23000,
            length: 12000,
            source_offset: 0,
            gain: 1.0,
            sections: vec![LoopSection {
                start: 0,
                end: 24000,
                passes: None,
            }],
        };

        // Slice content at fast positions: window 23500..24000 is source
        // 500..1000.
        let mut out = vec![0.0f32; 500 * 2];
        line.render(23500, &mut out);
        for f in 0..500 {
            let want = (f + 500) as f32 / 12000.0;
            assert!(
                (out[f * 2] - want).abs() < 1e-4 && (out[f * 2 + 1] - want).abs() < 1e-4,
                "slice frame {f}: {} vs {want}",
                out[f * 2]
            );
        }

        // Folded tail content at early folded positions: window 50..550 is
        // source 1050..1550 (the clip's tail past the section end, folded
        // back by one section length).
        out.fill(0.0);
        line.render(50, &mut out);
        for f in 0..500 {
            let want = (f + 1050) as f32 / 12000.0;
            assert!(
                (out[f * 2] - want).abs() < 1e-4,
                "tail frame {f}: {} vs {want}",
                out[f * 2]
            );
        }

        // The gap between the tail and the slice renders silent.
        out.fill(0.0);
        line.render(12000, &mut out);
        assert!(
            out.iter().all(|s| s.abs() < 1e-6),
            "the gap must stay silent"
        );

        // Across the seam itself the source continues: slice 23950..24000
        // (source 950..1000) followed by folded 0..50 (source 1000..1050).
        let mut a = vec![0.0f32; 50 * 2];
        let mut b = vec![0.0f32; 50 * 2];
        line.render(23950, &mut a);
        line.render(0, &mut b);
        let mut joined = vec![0.0f32; 100 * 2];
        joined[..50 * 2].copy_from_slice(&a);
        joined[50 * 2..].copy_from_slice(&b);
        for f in 0..100 {
            let want = (f + 950) as f32 / 12000.0;
            assert!(
                (joined[f * 2] - want).abs() < 1e-4,
                "seam frame {f}: {} vs {want}",
                joined[f * 2]
            );
        }

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn clip_line_starting_at_or_after_the_section_end_never_sounds_in_the_loop() {
        let dir = temp_dir("foldbeyond");
        ramp_wav(&dir.join("ramp.wav"), 12000, 12000, 0.5);
        let mut line = ClipLine {
            source: WavSource::open(&dir.join("ramp.wav")).unwrap(),
            start: 30000,
            length: 12000,
            source_offset: 0,
            gain: 1.0,
            sections: vec![LoopSection {
                start: 0,
                end: 24000,
                passes: None,
            }],
        };
        // No folded position inside [0, 24000) may sound: the clip starts at
        // or after the section end and its content only ever plays linearly
        // after the section finishes.
        for position in [0u64, 20000, 23000, 23990] {
            let mut out = vec![0.0f32; 100 * 2];
            line.render(position, &mut out);
            assert!(
                out.iter().all(|s| s.abs() < 1e-6),
                "position {position} must stay silent"
            );
        }
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn clip_starting_before_the_section_folds_its_overhang_across_the_wrap() {
        let dir = temp_dir("foldbefore");
        // Section [1000, 6000) forever. Clip starts at 0 (before the section
        // start) for 8000 frames, crossing the section end 6000: the wrap must
        // stay continuous — overhang content 6000..8000 folds back onto the
        // section head [1000, 3000) and the clip's earlier slice plays linearly
        // afterwards, never double-rendered.
        ramp_wav(&dir.join("ramp.wav"), 8000, 8000, 1.0);
        let mut line = ClipLine {
            source: WavSource::open(&dir.join("ramp.wav")).unwrap(),
            start: 0,
            length: 8000,
            source_offset: 0,
            gain: 1.0,
            sections: vec![LoopSection {
                start: 1000,
                end: 6000,
                passes: None,
            }],
        };

        // Right after the wrap (folded position 1000, following section end
        // 5999) the content must be the overhang tail: source 6000, contiguous
        // with source 5999 at section end.
        let mut out = vec![0.0f32; 100 * 2];
        line.render(1000, &mut out);
        for f in 0..100 {
            let want = (f + 6000) as f32 / 8000.0;
            assert!(
                (out[f * 2] - want).abs() < 1e-4,
                "tail frame {f}: {} vs {want}",
                out[f * 2]
            );
        }

        // The overhang ends at folded position 3000 (content 8000); afterwards
        // the clip's linear content resumes at source 3000.
        out.fill(0.0);
        line.render(3000, &mut out);
        for f in 0..100 {
            let want = (f + 3000) as f32 / 8000.0;
            assert!(
                (out[f * 2] - want).abs() < 1e-4,
                "slice frame {f}: {} vs {want}",
                out[f * 2]
            );
        }
        line.render(1500, &mut out);
        for f in 0..100 {
            let want = (f + 6500) as f32 / 8000.0;
            assert!(
                (out[f * 2] - want).abs() < 1e-4,
                "overhang frame {f}: {} vs {want}",
                out[f * 2]
            );
        }

        // Across the seam the source continues: slice 5999..6000 then folded
        // 0..N (source 6000..).
        let mut a = vec![0.0f32; 2];
        let mut b = vec![0.0f32; 10 * 2];
        line.render(5999, &mut a);
        line.render(1000, &mut b);
        assert!(
            (a[0] - 5999.0 / 8000.0).abs() < 1e-4,
            "slice 5999: {}",
            a[0]
        );
        for f in 0..10 {
            let want = (f + 6000) as f32 / 8000.0;
            assert!(
                (b[f * 2] - want).abs() < 1e-4,
                "fold 1000+f: {} vs {want}",
                b[f * 2]
            );
        }

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn folded_position_cycles_inside_a_section_and_stays_linear_outside() {
        // [0, 4800) for 3 passes, then [4800, 9600) forever.
        let sections = vec![
            LoopSection {
                start: 0,
                end: 4800,
                passes: Some(3),
            },
            LoopSection {
                start: 4800,
                end: 9600,
                passes: None,
            },
        ];
        // First section, lap 2.
        assert_eq!(folded_position(&sections, 4799), Some(4799));
        assert_eq!(folded_position(&sections, 4800), Some(0));
        assert_eq!(folded_position(&sections, 9599), Some(4799));
        // The first section still runs its third lap at 9600..14400.
        assert_eq!(folded_position(&sections, 9600), Some(0));
        assert_eq!(folded_position(&sections, 14_399), Some(4799));
        assert_eq!(folded_position(&sections, 14_400), Some(4800));
        // Before any section the walk is linear.
        assert_eq!(folded_position(&sections, 0), Some(0));
        // A finished count is linear past the section end.
        let finished = vec![LoopSection {
            start: 0,
            end: 4800,
            passes: Some(1),
        }];
        assert_eq!(folded_position(&finished, 4799), Some(4799));
        assert_eq!(folded_position(&finished, 4800), None);
        assert_eq!(folded_position(&finished, 10_000), None);
    }
}
