//! Typed readers for the track surface: `sources[]`, `tracks[]` (with
//! `clips`), `buses[]` and the `playback` block, plus audio-tick position
//! resolution against the document's own `ticks_per_second`. Positions stay
//! tick counts in the typed structs; callers resolve them to frames with
//! [`FileConfig::tick_to_frame`], which is strict: a tick count that does not
//! land on an exact frame is an error, never floored or rounded.

#![forbid(unsafe_code)]

use interfaces::Config;
use serde_json::Value;

use crate::file::FileConfig;

/// The document timebase: sample rate and ticks per second, read from the
/// project document itself (a pre-schema document at 48000 maps 1 tick = 1
/// frame, exactly).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DocTiming {
    pub sample_rate: u64,
    pub ticks_per_second: u64,
}

/// One `sources[]` entry: the media catalog a clip's `content.source`
/// references. Fields a caller needs are required; metadata stays optional
/// (the file header is the truth at load time).
#[derive(Debug, Clone, PartialEq)]
pub struct SourceConfig {
    pub id: Option<String>,
    /// Project-relative path for legacy path-only entries and bass takes.
    pub path: Option<String>,
    /// Global library audio id for `{id, audio}` reference entries.
    pub audio: Option<String>,
    pub sample_rate: Option<u64>,
    pub channels: Option<u64>,
    pub frames: Option<u64>,
}

/// One project source resolved to a file on disk, with library metadata
/// filled in when it references a global audio.
#[derive(Debug, Clone, PartialEq)]
pub struct ResolvedSource {
    pub id: String,
    pub path: std::path::PathBuf,
    pub audio: Option<String>,
    pub sample_rate: Option<u64>,
    pub channels: Option<u64>,
    pub frames: Option<u64>,
}

/// One `instruments[]` entry: the plugin voice a midi track's
/// `channel.instrument` may reference. `format` and `path` stay optional
/// here on purpose — a malformed entry is validated at plan time when a
/// track actually references it (an unknown id, a non-`clap` format or a
/// missing format/path fails before anything starts), never silently picked;
/// an entry without an id cannot be referenced and is dropped by the
/// reader, like `sources[]`. `plugin` names the descriptor *inside* the
/// `.clap` library the host should load when the library exposes several
/// plugins (a multi-plugin library): absent means the first descriptor,
/// present-but-unknown refuses the session at the host, never a silent
/// fallback.
#[derive(Debug, Clone, PartialEq)]
pub struct InstrumentConfig {
    pub id: Option<String>,
    pub format: Option<String>,
    pub path: Option<String>,
    pub plugin: Option<String>,
}

/// The track surface discriminates content by `type`: `"audio"` (the default,
/// so a document without a type stays audio) or `"midi"` (note clips in
/// beats).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrackKind {
    Audio,
    Midi,
}

/// One note inside a midi clip: MIDI pitch/velocity 0–127, `at` a
/// clip-relative fractional-beat offset and `gate` the note's beat duration.
#[derive(Debug, Clone, PartialEq)]
pub struct MidiNote {
    pub at_beats: f64,
    pub pitch: u8,
    pub velocity: u8,
    pub gate_beats: f64,
}

/// One `clips[]` entry of a midi track: positioned on the timeline in beats
/// with clip-relative notes inside. `length_beats` is optional (an empty or
/// open-ended clip is legal); the reader drops a clip without a non-negative
/// `position.beats`.
#[derive(Debug, Clone, PartialEq)]
pub struct MidiClipConfig {
    pub id: Option<String>,
    pub position_beats: f64,
    pub length_beats: Option<f64>,
    pub notes: Vec<MidiNote>,
}

/// A midi clip's printable extent in beats: the declared `length.beats`, or
/// the furthest note end when the length is absent (an open-ended clip). The
/// extent is the interval `[position_beats, position_beats + extent)` a
/// newer take's clip covers on top of older ones.
pub fn clip_extent_beats(clip: &MidiClipConfig) -> f64 {
    match clip.length_beats {
        Some(len) => len,
        None => clip
            .notes
            .iter()
            .map(|n| n.at_beats + n.gate_beats)
            .fold(0.0f64, f64::max),
    }
}

/// One `clips[]` entry inside an audio track: where on the timeline the content plays
/// and how much of it. `position_ticks` is always present; the rest may be
/// absent (an unusable clip is dropped by the reader, never an error).
#[derive(Debug, Clone, PartialEq)]
pub struct ClipConfig {
    pub id: Option<String>,
    pub position_ticks: u64,
    pub length_ticks: Option<u64>,
    /// The referenced `sources[]` id; a clip without it is dropped by the
    /// reader (it has no content) so the field is always set.
    pub source: String,
    pub offset_ticks: Option<u64>,
    pub fade_in_ticks: Option<u64>,
}

/// One `tracks[]` entry: channel gain (the per-line gain) and the output
/// route (a bus id) at track level, plus the track's clips — audio clips on
/// the tick grid and, for a `"type": "midi"` track, note clips in beats.
#[derive(Debug, Clone, PartialEq)]
pub struct TrackConfig {
    pub id: Option<String>,
    pub name: Option<String>,
    pub kind: TrackKind,
    pub gain: Option<f64>,
    pub pan: Option<f64>,
    pub mute: Option<bool>,
    pub output_bus: Option<String>,
    /// The track's `channel.instrument` reference (an `instruments[]` id).
    /// Only midi tracks plan it; an audio track may carry one but it is
    /// never read by the engine.
    pub instrument: Option<String>,
    /// The track's `channel.soundbank` reference (a global `soundbanks[]` id),
    /// mutually exclusive with `instrument`. Only midi tracks plan it.
    pub soundbank: Option<String>,
    pub clips: Vec<ClipConfig>,
    pub midi_clips: Vec<MidiClipConfig>,
}

/// One `buses[]` entry: the route from a track's `output.bus` to an output
/// port (`channel.output.port`).
#[derive(Debug, Clone, PartialEq)]
pub struct BusConfig {
    pub id: Option<String>,
    pub name: Option<String>,
    pub gain: Option<f64>,
    pub pan: Option<f64>,
    pub mute: Option<bool>,
    pub output_port: Option<String>,
}

/// One `playback.loops[]` entry: a transport-level loop region on the
/// playback timeline. `repeat_count` is kept as a string (`"forever"` or an
/// integer count serialized as text) so later consumers can distinguish an
/// absent count from an unsupported one.
#[derive(Debug, Clone, PartialEq)]
pub struct LoopConfig {
    pub id: Option<String>,
    pub start_ticks: u64,
    pub end_ticks: u64,
    pub repeat_count: Option<String>,
    pub enabled: Option<bool>,
}

/// The `playback` block: where a playback session starts and which loop
/// regions wrap it.
#[derive(Debug, Clone, PartialEq)]
pub struct PlaybackConfig {
    pub start_ticks: u64,
    pub loops: Vec<LoopConfig>,
}

impl FileConfig {
    /// Reads `sample_rate` and `ticks_per_second` from the document. A
    /// missing `ticks_per_second` (or `sample_rate`) is refused with a
    /// concrete error, never defaulted.
    pub fn timing(&self) -> Result<DocTiming, String> {
        let sample_rate = self
            .get("sample_rate")
            .and_then(Value::as_u64)
            .ok_or_else(|| "missing sample_rate".to_string())?;
        let ticks_per_second = self
            .get("ticks_per_second")
            .and_then(Value::as_u64)
            .ok_or_else(|| "missing ticks_per_second".to_string())?;
        Ok(DocTiming {
            sample_rate,
            ticks_per_second,
        })
    }

    /// Resolves an audio-tick count to an exact frame count under the
    /// document's own timing: `ticks × sample_rate / ticks_per_second`.
    /// A count that is not an exact number of frames errors with the
    /// offending value; nothing is floored or rounded.
    pub fn tick_to_frame(&self, ticks: u64) -> Result<u64, String> {
        let t = self.timing()?;
        let num = u128::from(ticks) * u128::from(t.sample_rate);
        let den = u128::from(t.ticks_per_second);
        if num % den != 0 {
            return Err(format!(
                "audio position {ticks} is not an exact frame (ticks_per_second {})",
                t.ticks_per_second
            ));
        }
        Ok((num / den) as u64)
    }

    /// Resolves a frame count to an exact audio-tick count under the
    /// document's own timing: `frames × ticks_per_second / sample_rate`, the
    /// inverse of [`FileConfig::tick_to_frame`]. A count that is not an exact
    /// tick count errors with the offending value; nothing is floored or
    /// rounded. Take-stop writers use it to place an appended clip's position
    /// and length in the document's own tick units.
    pub fn frame_to_tick(&self, frames: u64) -> Result<u64, String> {
        let t = self.timing()?;
        let num = u128::from(frames) * u128::from(t.ticks_per_second);
        let den = u128::from(t.sample_rate);
        if num % den != 0 {
            return Err(format!(
                "audio position {frames} frames is not an exact tick count (ticks_per_second {})",
                t.ticks_per_second
            ));
        }
        Ok((num / den) as u64)
    }

    /// Reads `sources[]`; entries without an `id` and either a `path` or an
    /// `audio` library reference are dropped.
    pub fn sources(&self) -> Vec<SourceConfig> {
        self.at_array("sources", SourceConfig::from_value)
    }

    /// Resolves one source to its file on disk: a `{id, audio}` reference
    /// through the global audio catalog, a project-local entry against
    /// `base`. Unknown library audios error naming the source id.
    pub fn resolve_source_path(
        &self,
        source: &SourceConfig,
        base: &std::path::Path,
    ) -> Result<std::path::PathBuf, String> {
        let sid = source.id.as_deref().unwrap_or("<unnamed>");
        if let Some(audio_id) = &source.audio {
            let audio = crate::library::get_audio(audio_id)
                .map_err(|e| format!("source {sid} references unknown audio {audio_id}: {e}"))?;
            return Ok(crate::library::audio_file(&audio));
        }
        match &source.path {
            Some(path) => Ok(base.join(path)),
            None => Err(format!(
                "source {sid} has neither a path nor an audio reference"
            )),
        }
    }

    /// Export-friendly source list: every `sources[]` entry resolved to a
    /// concrete file, with global audio metadata filled in.
    pub fn resolved_sources(&self, base: &std::path::Path) -> Result<Vec<ResolvedSource>, String> {
        let mut out = Vec::new();
        for source in self.sources() {
            let id = source.id.clone().unwrap_or_default();
            let path = self.resolve_source_path(&source, base)?;
            let (sample_rate, channels, frames) = if let Some(audio_id) = &source.audio {
                let audio = crate::library::get_audio(audio_id)
                    .map_err(|e| format!("source {id} references unknown audio {audio_id}: {e}"))?;
                (
                    Some(u64::from(audio.sample_rate)),
                    Some(u64::from(audio.channels)),
                    Some(audio.frames),
                )
            } else {
                (source.sample_rate, source.channels, source.frames)
            };
            out.push(ResolvedSource {
                id,
                path,
                audio: source.audio,
                sample_rate,
                channels,
                frames,
            });
        }
        Ok(out)
    }

    /// Reads `instruments[]`; entries without an `id` are dropped (they
    /// cannot be referenced). `format` and `path` are kept even when absent
    /// or malformed — plan-time validation against a reference fails fast
    /// instead of silently falling back.
    pub fn instruments(&self) -> Vec<InstrumentConfig> {
        self.at_array("instruments", |e| {
            let id = id_of(e)?;
            Some(InstrumentConfig {
                id: Some(id),
                format: e.get("format").and_then(Value::as_str).map(str::to_string),
                path: e.get("path").and_then(Value::as_str).map(str::to_string),
                plugin: e.get("plugin").and_then(Value::as_str).map(str::to_string),
            })
        })
    }

    /// Reads `tracks[]` (with their clips). A clip's content must agree with
    /// its track's kind: a `"type": "midi"` track takes the `"midi"`
    /// content clips into `midi_clips`, an audio track takes everything else
    /// through the audio reader — clip content that disagrees with the track
    /// kind (midi content on an audio track, audio content on a midi track)
    /// is dropped by the reader, never an error: the engine only plans a
    /// midi track's `midi_clips`, so mismatched content would be preserved
    /// data that never plays. Audio clips without a `position` or a
    /// `content.source` are dropped, midi clips without a non-negative
    /// `position.beats` are dropped; tracks are kept even with no clips.
    pub fn tracks(&self) -> Vec<TrackConfig> {
        self.at_array("tracks", |e| {
            let kind = if e.get("type").and_then(Value::as_str) == Some("midi") {
                TrackKind::Midi
            } else {
                TrackKind::Audio
            };
            let mut clips = Vec::new();
            let mut midi_clips = Vec::new();
            if let Some(arr) = e.get("clips").and_then(Value::as_array) {
                for clip in arr {
                    let is_midi = clip
                        .get("content")
                        .and_then(|c| c.get("type"))
                        .and_then(Value::as_str)
                        == Some("midi");
                    match (kind, is_midi) {
                        (TrackKind::Midi, true) => {
                            if let Some(mc) = MidiClipConfig::from_value(clip) {
                                midi_clips.push(mc);
                            }
                        }
                        (TrackKind::Audio, false) => {
                            if let Some(c) = ClipConfig::from_value(clip) {
                                clips.push(c);
                            }
                        }
                        (TrackKind::Midi, false) | (TrackKind::Audio, true) => {}
                    }
                }
            }
            Some(TrackConfig {
                id: id_of(e),
                name: e.get("name").and_then(Value::as_str).map(str::to_string),
                kind,
                gain: e
                    .get("channel")
                    .and_then(|c| c.get("gain"))
                    .and_then(|g| g.get("value"))
                    .and_then(Value::as_f64),
                pan: e
                    .get("channel")
                    .and_then(|c| c.get("pan"))
                    .and_then(|p| p.get("value"))
                    .and_then(Value::as_f64),
                mute: e
                    .get("channel")
                    .and_then(|c| c.get("mute"))
                    .and_then(|m| m.get("value"))
                    .and_then(Value::as_bool),
                output_bus: e
                    .get("channel")
                    .and_then(|c| c.get("output"))
                    .and_then(|o| o.get("bus"))
                    .and_then(Value::as_str)
                    .map(str::to_string),
                instrument: e
                    .get("channel")
                    .and_then(|c| c.get("instrument"))
                    .and_then(Value::as_str)
                    .map(str::to_string),
                soundbank: e
                    .get("channel")
                    .and_then(|c| c.get("soundbank"))
                    .and_then(Value::as_str)
                    .map(str::to_string),
                clips,
                midi_clips,
            })
        })
    }

    /// Reads `buses[]`; entries without an `id` are dropped.
    pub fn buses(&self) -> Vec<BusConfig> {
        self.at_array("buses", |e| {
            let id = id_of(e)?;
            Some(BusConfig {
                id: Some(id),
                name: e.get("name").and_then(Value::as_str).map(str::to_string),
                gain: e
                    .get("channel")
                    .and_then(|c| c.get("gain"))
                    .and_then(|g| g.get("value"))
                    .and_then(Value::as_f64),
                pan: e
                    .get("channel")
                    .and_then(|c| c.get("pan"))
                    .and_then(|p| p.get("value"))
                    .and_then(Value::as_f64),
                mute: e
                    .get("channel")
                    .and_then(|c| c.get("mute"))
                    .and_then(|m| m.get("value"))
                    .and_then(Value::as_bool),
                output_port: e
                    .get("channel")
                    .and_then(|c| c.get("output"))
                    .and_then(|o| o.get("port"))
                    .and_then(Value::as_str)
                    .map(str::to_string),
            })
        })
    }

    /// Reads the `playback` block; `start` defaults to 0, loop regions
    /// without both `start` and `end` are dropped.
    pub fn playback_config(&self) -> PlaybackConfig {
        PlaybackConfig {
            start_ticks: self
                .get("playback.start.audio")
                .and_then(Value::as_u64)
                .unwrap_or(0),
            loops: self
                .get("playback.loops")
                .and_then(Value::as_array)
                .map(|arr| arr.iter().filter_map(LoopConfig::from_value).collect())
                .unwrap_or_default(),
        }
    }
}

/// Reads an entry's `id` string, if present.
fn id_of(entry: &Value) -> Option<String> {
    entry.get("id").and_then(Value::as_str).map(str::to_string)
}

impl SourceConfig {
    fn from_value(entry: &Value) -> Option<SourceConfig> {
        // A source without an id cannot be referenced by a clip's
        // `content.source`; one without either a path or a library audio
        // reference has no file and is dropped by the reader.
        let id = id_of(entry)?;
        let path = entry
            .get("path")
            .and_then(Value::as_str)
            .map(str::to_string);
        let audio = entry
            .get("audio")
            .and_then(Value::as_str)
            .map(str::to_string);
        if path.is_none() && audio.is_none() {
            return None;
        }
        Some(SourceConfig {
            id: Some(id),
            path,
            audio,
            sample_rate: entry.get("sample_rate").and_then(Value::as_u64),
            channels: entry.get("channels").and_then(Value::as_u64),
            frames: entry.get("frames").and_then(Value::as_u64),
        })
    }
}

impl ClipConfig {
    fn from_value(entry: &Value) -> Option<ClipConfig> {
        let position_ticks = entry
            .get("position")
            .and_then(|p| p.get("audio"))?
            .as_u64()?;
        let source = entry
            .get("content")
            .and_then(|c| c.get("source"))
            .and_then(Value::as_str)?
            .to_string();
        Some(ClipConfig {
            id: id_of(entry),
            position_ticks,
            length_ticks: entry
                .get("length")
                .and_then(|l| l.get("audio"))
                .and_then(Value::as_u64),
            source,
            offset_ticks: entry
                .get("content")
                .and_then(|c| c.get("offset"))
                .and_then(Value::as_u64),
            fade_in_ticks: entry
                .get("fade_in")
                .and_then(|f| f.get("length"))
                .and_then(Value::as_u64),
        })
    }
}

impl MidiNote {
    fn from_value(entry: &Value) -> Option<MidiNote> {
        let at_beats = entry.get("at")?.get("beats")?.as_f64()?;
        let pitch = entry.get("pitch")?.as_u64()?;
        let velocity = entry.get("velocity")?.as_u64()?;
        let gate_beats = entry.get("gate")?.get("beats")?.as_f64()?;
        // MIDI note numbers and velocities are 0-127; a note that starts
        // before its clip or with no positive gate is not a note. A malformed
        // note is dropped on its own (the clip's other notes stay).
        if at_beats < 0.0 || pitch > 127 || velocity > 127 || gate_beats <= 0.0 {
            return None;
        }
        Some(MidiNote {
            at_beats,
            pitch: pitch as u8,
            velocity: velocity as u8,
            gate_beats,
        })
    }
}

impl MidiClipConfig {
    fn from_value(entry: &Value) -> Option<MidiClipConfig> {
        let position_beats = entry.get("position")?.get("beats")?.as_f64()?;
        if position_beats < 0.0 {
            return None;
        }
        let length_beats = entry
            .get("length")
            .and_then(|l| l.get("beats"))
            .and_then(Value::as_f64);
        if let Some(len) = length_beats {
            if len <= 0.0 {
                return None;
            }
        }
        let notes = entry
            .get("content")
            .and_then(|c| c.get("notes"))
            .and_then(Value::as_array)
            .map(|arr| arr.iter().filter_map(MidiNote::from_value).collect())
            .unwrap_or_default();
        Some(MidiClipConfig {
            id: id_of(entry),
            position_beats,
            length_beats,
            notes,
        })
    }
}

impl LoopConfig {
    fn from_value(entry: &Value) -> Option<LoopConfig> {
        Some(LoopConfig {
            id: id_of(entry),
            start_ticks: entry.get("start").and_then(|s| s.get("audio"))?.as_u64()?,
            end_ticks: entry.get("end").and_then(|e| e.get("audio"))?.as_u64()?,
            repeat_count: match entry.get("repeat_count") {
                Some(Value::String(s)) => Some(s.clone()),
                Some(Value::Number(n)) => Some(n.to_string()),
                _ => None,
            },
            enabled: entry.get("enabled").and_then(Value::as_bool),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn open_text(label: &str, text: &str) -> FileConfig {
        let path =
            std::env::temp_dir().join(format!("carma_trk_{label}_{}.json", std::process::id()));
        std::fs::write(&path, text).unwrap();
        let cfg = FileConfig::open(&path).unwrap();
        std::fs::remove_file(&path).ok();
        cfg
    }

    /// The canonical fixture: the `docs/project.json` track surface scaled to
    /// a few entries.
    fn fixture() -> &'static str {
        r#"{
  "sample_rate": 48000,
  "ticks_per_second": 282240000,
  "subdivisions_per_quarter_note": 960,
  "sources": [
    { "id": "src-1", "path": "media/drums.wav", "sample_rate": 44100, "channels": 2, "frames": 441000 }
  ],
  "tracks": [
    {
      "id": "trk-1",
      "name": "Drums",
      "channel": { "gain": { "id": "g-1", "value": 0.8 }, "output": { "bus": "bus-master" } },
      "clips": [
        {
          "id": "clip-1",
          "position": { "audio": 282240000 },
          "length": { "audio": 564480000 },
          "content": { "type": "audio", "source": "src-1", "offset": 0 },
          "fade_in": { "length": 2822400, "curve": "linear" }
        }
      ]
    }
  ],
  "buses": [
    { "id": "bus-master", "name": "Master", "channel": { "gain": { "id": "g-2", "value": 1.0 }, "output": { "port": "out-1" } } }
  ],
  "playback": {
    "start": { "audio": 0 },
    "loops": [
      { "id": "loop-1", "start": { "audio": 282240000 }, "end": { "audio": 564480000 }, "repeat_count": "forever", "enabled": true }
    ]
  }
}"#
    }

    #[test]
    fn tick_to_frame_uses_the_documents_own_timing() {
        let cfg = open_text("frames", fixture());
        // 282240000 ticks @ 282240000 tps 48000 sr = exactly 48000 frames (1 s).
        assert_eq!(cfg.tick_to_frame(282_240_000).unwrap(), 48_000);
        assert_eq!(cfg.tick_to_frame(564_480_000).unwrap(), 96_000);
        // Not an exact frame: refused, never rounded.
        let err = cfg.tick_to_frame(282_240_001).unwrap_err();
        assert!(err.contains("282240001"), "must name the value: {err}");

        // A pre-schema document at 48000 tps maps 1 tick = 1 frame.
        let old = open_text(
            "old",
            r#"{"sample_rate": 48000, "ticks_per_second": 48000, "tempo": [{"bpm": 120}]}"#,
        );
        assert_eq!(old.tick_to_frame(123).unwrap(), 123);
    }

    #[test]
    fn frame_to_tick_is_the_exact_inverse_of_tick_to_frame() {
        let cfg = open_text("ftt", fixture());
        // 48000 frames @ 282240000 tps 48000 sr = exactly 282240000 ticks.
        assert_eq!(cfg.frame_to_tick(48_000).unwrap(), 282_240_000);
        assert_eq!(cfg.frame_to_tick(1).unwrap(), 5880);
        // The tick surface is exact at the 48k timebase; a timebase where a
        // frame count does not land on a whole tick is refused, never rounded.
        let odd = open_text(
            "ftodd",
            r#"{"sample_rate": 48000, "ticks_per_second": 1000}"#,
        );
        assert_eq!(odd.frame_to_tick(48).unwrap(), 1);
        let err = odd.frame_to_tick(1).unwrap_err();
        assert!(
            err.contains("not an exact tick count"),
            "must name the failure: {err}"
        );
        // Round-trip: whatever tick_to_frame accepts, frame_to_tick returns.
        let frames = cfg.tick_to_frame(282_240_000).unwrap();
        assert_eq!(cfg.frame_to_tick(frames).unwrap(), 282_240_000);
    }

    #[test]
    fn timing_refuses_a_missing_ticks_per_second() {
        let cfg = open_text(
            "notps",
            r#"{"sample_rate": 48000, "tempo": [{"bpm": 120}]}"#,
        );
        let err = cfg.timing().unwrap_err();
        assert!(
            err.contains("ticks_per_second"),
            "must name the field: {err}"
        );
    }

    #[test]
    fn reads_sources_tracks_buses_and_playback() {
        let cfg = open_text("read", fixture());

        assert_eq!(
            cfg.sources(),
            vec![SourceConfig {
                id: Some("src-1".into()),
                path: Some("media/drums.wav".into()),
                audio: None,
                sample_rate: Some(44100),
                channels: Some(2),
                frames: Some(441_000),
            }]
        );

        assert_eq!(
            cfg.tracks(),
            vec![TrackConfig {
                id: Some("trk-1".into()),
                name: Some("Drums".into()),
                kind: TrackKind::Audio,
                gain: Some(0.8),
                pan: None,
                mute: None,
                output_bus: Some("bus-master".into()),
                instrument: None,
                soundbank: None,
                clips: vec![ClipConfig {
                    id: Some("clip-1".into()),
                    position_ticks: 282_240_000,
                    length_ticks: Some(564_480_000),
                    source: "src-1".into(),
                    offset_ticks: Some(0),
                    fade_in_ticks: Some(2_822_400),
                }],
                midi_clips: vec![],
            }]
        );

        assert_eq!(
            cfg.buses(),
            vec![BusConfig {
                id: Some("bus-master".into()),
                name: Some("Master".into()),
                gain: Some(1.0),
                pan: None,
                mute: None,
                output_port: Some("out-1".into()),
            }]
        );

        assert_eq!(
            cfg.playback_config(),
            PlaybackConfig {
                start_ticks: 0,
                loops: vec![LoopConfig {
                    id: Some("loop-1".into()),
                    start_ticks: 282_240_000,
                    end_ticks: 564_480_000,
                    repeat_count: Some("forever".into()),
                    enabled: Some(true),
                }],
            }
        );
    }

    #[test]
    fn reads_instruments_and_track_instrument_links() {
        let cfg = open_text(
            "inst",
            r#"{
  "sample_rate": 48000,
  "ticks_per_second": 282240000,
  "instruments": [
    { "id": "ivory", "format": "clap", "path": "plugins/ivory.clap", "plugin": "dev.carma.test-clap-counter" },
    { "id": "nofmt", "path": "plugins/nofmt.clap" },
    { "id": "nopath", "format": "clap" },
    { "path": "plugins/unreferenced.clap" }
  ],
  "tracks": [
    { "id": "trk-m", "type": "midi", "channel": { "instrument": "ivory", "output": { "bus": "bus-1" } } },
    { "id": "trk-a", "type": "audio", "channel": { "instrument": "ivory" } },
    { "id": "trk-plain", "type": "midi", "channel": { "output": { "bus": "bus-1" } } }
  ],
  "buses": [ { "id": "bus-1", "channel": { "output": { "port": "out-1" } } } ]
}"#,
        );

        // An entry without an id cannot be referenced and is dropped; an
        // entry missing format or path stays (the plan validates it when a
        // track actually references it). `plugin` (the descriptor inside the
        // library) is carried when present.
        assert_eq!(
            cfg.instruments(),
            vec![
                InstrumentConfig {
                    id: Some("ivory".into()),
                    format: Some("clap".into()),
                    path: Some("plugins/ivory.clap".into()),
                    plugin: Some("dev.carma.test-clap-counter".into()),
                },
                InstrumentConfig {
                    id: Some("nofmt".into()),
                    format: None,
                    path: Some("plugins/nofmt.clap".into()),
                    plugin: None,
                },
                InstrumentConfig {
                    id: Some("nopath".into()),
                    format: Some("clap".into()),
                    path: None,
                    plugin: None,
                },
            ]
        );

        let tracks = cfg.tracks();
        assert_eq!(tracks.len(), 3);
        assert_eq!(tracks[0].instrument.as_deref(), Some("ivory"));
        assert_eq!(
            tracks[1].instrument.as_deref(),
            Some("ivory"),
            "an audio track may carry the reference; only midi tracks plan it"
        );
        assert!(
            tracks[2].instrument.is_none(),
            "a track without a reference keeps None"
        );

        let empty = open_text(
            "noinst",
            r#"{"sample_rate": 48000, "ticks_per_second": 282240000}"#,
        );
        assert!(empty.instruments().is_empty());
    }

    #[test]
    fn empty_or_sparse_blocks_yield_empty_collections() {
        let cfg = open_text(
            "empty",
            r#"{"sample_rate": 48000, "ticks_per_second": 282240000}"#,
        );
        assert!(cfg.sources().is_empty());
        assert!(cfg.tracks().is_empty());
        assert!(cfg.buses().is_empty());
        assert_eq!(
            cfg.playback_config(),
            PlaybackConfig {
                start_ticks: 0,
                loops: Vec::new()
            }
        );
    }

    #[test]
    fn unusable_entries_are_dropped_not_errors() {
        let cfg = open_text(
            "drop",
            r#"{
  "sample_rate": 48000,
  "ticks_per_second": 282240000,
  "sources": [ { "path": "a.wav" }, { "id": "s", "path": "b.wav" } ],
  "tracks": [
    { "id": "t1", "clips": [ { "position": { "audio": 0 }, "content": { "source": "s" } } ] },
    { "id": "t2", "name": "Empty" }
  ],
  "buses": [ { "id": "b1", "name": "Master" }, { "name": "No id" } ],
  "playback": {
    "loops": [ { "start": { "audio": 0 }, "end": { "audio": 282240000 }, "repeat_count": 3 } ]
  }
}"#,
        );
        // A source without a path is dropped; clips without position or
        // content.source are dropped; a track without clips is kept.
        assert_eq!(cfg.sources().len(), 1);
        assert_eq!(cfg.sources()[0].id.as_deref(), Some("s"));
        let tracks = cfg.tracks();
        assert_eq!(tracks.len(), 2, "a clip-less track is still a track");
        assert_eq!(tracks[0].clips.len(), 1);
        assert!(tracks[1].clips.is_empty());
        // A bus without an id is dropped.
        assert_eq!(cfg.buses().len(), 1);
        assert_eq!(cfg.buses()[0].id.as_deref(), Some("b1"));
        // An integer repeat_count survives as text so an unsupported count
        // can fail fast instead of silently meaning "forever".
        let loops = cfg.playback_config().loops;
        assert_eq!(loops.len(), 1);
        assert_eq!(loops[0].repeat_count.as_deref(), Some("3"));
    }

    #[test]
    fn reads_midi_tracks_with_clip_relative_notes() {
        let cfg = open_text(
            "midi",
            r#"{
  "sample_rate": 48000,
  "ticks_per_second": 282240000,
  "tracks": [
    {
      "id": "trk-m",
      "name": "Keys",
      "type": "midi",
      "channel": { "mute": { "value": false }, "output": { "bus": "bus-1" } },
      "clips": [
        {
          "id": "clip-m",
          "position": { "beats": 4.0 },
          "length": { "beats": 2.0 },
          "content": { "type": "midi", "notes": [
            { "at": { "beats": 0.0 }, "pitch": 60, "velocity": 100, "gate": { "beats": 0.5 } },
            { "at": { "beats": 1.5 }, "pitch": 64, "velocity": 90, "gate": { "beats": 0.25 } }
          ] }
        }
      ]
    }
  ],
  "buses": [ { "id": "bus-1", "channel": { "output": { "port": "out-1" } } } ]
}"#,
        );

        let tracks = cfg.tracks();
        assert_eq!(tracks.len(), 1);
        assert_eq!(tracks[0].kind, TrackKind::Midi);
        assert!(
            tracks[0].clips.is_empty(),
            "audio clips are not the midi ones"
        );
        assert_eq!(tracks[0].midi_clips.len(), 1);
        let clip = &tracks[0].midi_clips[0];
        assert_eq!(clip.id.as_deref(), Some("clip-m"));
        assert_eq!(clip.position_beats, 4.0);
        assert_eq!(clip.length_beats, Some(2.0));
        assert_eq!(
            clip.notes,
            vec![
                MidiNote {
                    at_beats: 0.0,
                    pitch: 60,
                    velocity: 100,
                    gate_beats: 0.5
                },
                MidiNote {
                    at_beats: 1.5,
                    pitch: 64,
                    velocity: 90,
                    gate_beats: 0.25
                },
            ]
        );
    }

    #[test]
    fn clip_content_must_agree_with_the_track_kind_and_malformed_notes_drop() {
        let cfg = open_text(
            "maldi",
            r#"{
  "sample_rate": 48000,
  "ticks_per_second": 282240000,
  "tracks": [
    { "id": "trk-a", "type": "audio", "clips": [
      { "id": "bad-midi", "position": { "beats": 0.0 },
        "content": { "type": "midi", "notes": [] } },
      { "id": "clip-a", "position": { "audio": 0 },
        "content": { "type": "audio", "source": "s" } }
    ] },
    { "id": "trk-m", "type": "midi", "clips": [
      { "id": "ok", "position": { "beats": 0.0 }, "content": { "type": "midi", "notes": [
        { "at": { "beats": 0.0 }, "pitch": 60, "velocity": 100, "gate": { "beats": 0.5 } },
        { "at": { "beats": 1.0 }, "pitch": 200, "velocity": 100, "gate": { "beats": 0.5 } },
        { "at": { "beats": 2.0 }, "pitch": 60, "velocity": 100, "gate": { "beats": 0.0 } },
        { "at": { "beats": 3.0 }, "pitch": 60, "velocity": 100 }
      ] } },
      { "id": "bad-audio", "position": { "audio": 0 }, "content": { "type": "audio", "source": "s" } }
    ] }
  ],
  "sources": [ { "id": "s", "path": "media/a.wav" } ],
  "buses": [ { "id": "bus-1", "channel": { "output": { "port": "out-1" } } } ]
}"#,
        );

        let tracks = cfg.tracks();
        assert_eq!(tracks[0].kind, TrackKind::Audio);
        // Clip content that disagrees with the track kind is dropped by the
        // reader: midi content on an audio track never lands in `midi_clips`
        // (the engine would never plan it), and the audio clip stays audio.
        assert_eq!(tracks[0].clips.len(), 1, "audio content stays audio");
        assert!(
            tracks[0].midi_clips.is_empty(),
            "midi content on an audio track is dropped at read time"
        );
        assert_eq!(tracks[1].kind, TrackKind::Midi);
        assert!(
            tracks[1].clips.is_empty(),
            "audio content on a midi track is dropped at read time"
        );

        let notes = &tracks[1].midi_clips[0].notes;
        // pitch > 127, zero gate and a missing gate are all dropped; the
        // valid note stays.
        assert_eq!(notes.len(), 1);
        assert_eq!(notes[0].at_beats, 0.0);

        // A midi clip without a beats-position is dropped entirely.
        let cfg2 = open_text(
            "nopos",
            r#"{"sample_rate": 48000, "ticks_per_second": 282240000,
  "tracks": [ { "id": "t", "type": "midi", "clips": [
    { "id": "c", "content": { "type": "midi", "notes": [] } } ] } ] }"#,
        );
        assert!(cfg2.tracks()[0].midi_clips.is_empty());
    }
}
