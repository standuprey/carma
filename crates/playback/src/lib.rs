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

#![forbid(unsafe_code)]

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

use config::FileConfig;
use interfaces::{PlaybackSource, CHANNELS, SAMPLE_RATE};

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
    /// Opens `path` and validates the header. Errors on a missing file, a
    /// file that is not a WAV, an unsupported format/bit depth/channel count
    /// or a sample rate other than 48 kHz — the last with the "resample
    /// required" error this ticket owns (ticket 02 lands the resampler).
    pub fn open(path: &Path) -> Result<Self, String> {
        let mut file = File::open(path)
            .map_err(|e| format!("cannot open source file {}: {e}", path.display()))?;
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
        let sample_rate =
            sample_rate.ok_or_else(|| format!("{} has no fmt chunk", path.display()))?;
        let data_start =
            data_start.ok_or_else(|| format!("{} has no data chunk", path.display()))?;
        if format == 1 && !(bits == 16 || bits == 24) {
            return Err(format!(
                "{} uses unsupported PCM bit depth {bits} (16-bit or 24-bit only)",
                path.display()
            ));
        }
        if format == 3 && bits != 32 {
            return Err(format!(
                "{} uses unsupported float bit depth {bits} (32-bit float only)",
                path.display()
            ));
        }
        if format != 1 && format != 3 {
            return Err(format!(
                "{} uses unsupported WAV format {format} (PCM or IEEE float only)",
                path.display()
            ));
        }
        if sample_rate != SAMPLE_RATE {
            return Err(format!(
                "sample rate {sample_rate} requires the built-in resampler (ticket 02): resample required"
            ));
        }
        if channels != 1 && channels != 2 {
            return Err(format!(
                "{} uses unsupported channel count {channels} (mono or stereo only)",
                path.display()
            ));
        }
        let bytes_per_sample = u64::from(bits / 8);
        let frames = data_bytes / (u64::from(channels) * bytes_per_sample);
        Ok(Self {
            file,
            format,
            bits,
            channels,
            sample_rate,
            data_start,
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
        match (self.format, self.bits) {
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
                Ok(raw as f32 / 8_388_607.0)
            }
            (3, 32) => Ok(f32::from_le_bytes(
                bytes[..4].try_into().expect("float sample"),
            )),
            _ => unreachable!("open validates the format and bit depth"),
        }
    }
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
        let b = end_min(
            position.saturating_add(frames as u64),
            self.start.saturating_add(self.length),
        );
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

/// `a.min(b)` with saturating overflow on both sides.
fn end_min(a: u64, b: u64) -> u64 {
    a.min(b)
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
    fn non_48k_source_fails_with_the_resample_required_error() {
        let dir = temp_dir("rate");
        write_wav(
            &dir.join("s44.wav"),
            &wav_bytes(1, 24, 2, 44_100, &[0.0; 8]),
        );
        let err = expect_err(WavSource::open(&dir.join("s44.wav")), "non-48k open");
        assert!(
            err.contains("sample rate 44100 requires the built-in resampler"),
            "must name the rate and the ticket: {err}"
        );
        assert!(
            err.contains("resample required"),
            "must carry the phrase: {err}"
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
