//! Typed readers for the `metronome.*` block plus the routed `tempo[0].bpm`
//! and `meter[0].numerator` that an engine turns into a click line. Values stay
//! optional so each consumer picks its own fallbacks: `carma record` requires
//! the tone fields when the metronome is enabled and renders a silent line
//! otherwise; the standalone `carma metronome` force-plays built-in clicks
//! regardless of `enabled`.

use interfaces::{Config, MeterChange, TempoChange};
use serde_json::Value;

use crate::file::FileConfig;

/// Tone parameters for one click type, read from either
/// `metronome.first_beat` or `metronome.other_beats`. Fields may be absent — a
/// disabled block often omits them — and callers supply their defaults.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct ToneConfig {
    pub frequency_hz: Option<f64>,
    pub gain: Option<f64>,
}

/// The metronome-relevant settings a click line needs. Optional fields let
/// callers decide defaults and fallbacks (the built-in 880/0.8 and 440/0.6
/// clicks, and the standalone command force-enabling the metronome).
/// Note `String` is not `Copy`, so the struct is `Clone`-only.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct MetronomeConfig {
    pub enabled: Option<bool>,
    pub count_off_bars: Option<u32>,
    pub count_off: ToneConfig,
    pub first_beat: ToneConfig,
    pub other_beats: ToneConfig,
    pub output_port: Option<String>,
    pub numerator: Option<u32>,
    pub bpm: Option<f64>,
}

impl FileConfig {
    /// Reads the `metronome.*` block, `tempo[0].bpm` and `meter[0].numerator`
    /// into a typed struct. Any field may be absent, mirroring the raw `get`
    /// (a missing path or wrong-typed value is `None`), so the caller decides
    /// fallback behaviour rather than the reader.
    pub fn metronome_config(&self) -> MetronomeConfig {
        let tone = |first: bool| ToneConfig {
            frequency_hz: self
                .get(if first {
                    "metronome.first_beat.frequency_hz"
                } else {
                    "metronome.other_beats.frequency_hz"
                })
                .and_then(Value::as_f64),
            gain: self
                .get(if first {
                    "metronome.first_beat.gain"
                } else {
                    "metronome.other_beats.gain"
                })
                .and_then(Value::as_f64),
        };
        let tone_count_off = || ToneConfig {
            frequency_hz: self
                .get("metronome.count_off.frequency_hz")
                .and_then(Value::as_f64),
            gain: self.get("metronome.count_off.gain").and_then(Value::as_f64),
        };
        MetronomeConfig {
            enabled: self.get("metronome.enabled").and_then(Value::as_bool),
            count_off_bars: self
                .get("metronome.count_off_bars")
                .and_then(Value::as_u64)
                .map(|n| n as u32),
            count_off: tone_count_off(),
            first_beat: tone(true),
            other_beats: tone(false),
            output_port: self
                .get("metronome.output.port")
                .and_then(Value::as_str)
                .map(str::to_owned),
            numerator: self
                .get("meter[0].numerator")
                .and_then(Value::as_u64)
                .map(|n| n as u32),
            bpm: self.get("tempo[0].bpm").and_then(Value::as_f64),
        }
    }

    /// The project's full `tempo[]` map, in document order, as typed changes
    /// (`at.beats` defaulting to 0). Entries missing a numeric `bpm` are
    /// dropped; ordering and uniqueness are validated by the `metronome` crate.
    /// An absent `tempo` array is an empty map.
    pub fn tempo_map(&self) -> Vec<TempoChange> {
        self.at_array("tempo", |e| {
            e.get("bpm").and_then(Value::as_f64).map(|bpm| TempoChange {
                at_beat: at_beat_of(e),
                bpm,
            })
        })
    }

    /// The project's full `meter[]` map, in document order, as typed changes
    /// (`at.beats` defaulting to 0). Entries missing a numeric `numerator` are
    /// dropped; ordering and uniqueness are validated by the `metronome` crate.
    /// An absent `meter` array is an empty map.
    pub fn meter_map(&self) -> Vec<MeterChange> {
        self.at_array("meter", |e| {
            e.get("numerator")
                .and_then(Value::as_u64)
                .map(|numerator| MeterChange {
                    at_beat: at_beat_of(e),
                    numerator: numerator as u32,
                })
        })
    }

    /// Maps an array value at `path` through a per-entry closure, collecting
    /// the `Some` results; missing or non-array values yield an empty vector.
    /// Shared with the track-surface readers (`tracks.rs`).
    pub(crate) fn at_array<T>(&self, path: &str, f: impl Fn(&Value) -> Option<T>) -> Vec<T> {
        self.get(path)
            .and_then(Value::as_array)
            .map(|arr| arr.iter().filter_map(f).collect())
            .unwrap_or_default()
    }
}

/// Reads `entry.at.beats` as a beat index (0 when absent).
fn at_beat_of(entry: &Value) -> u64 {
    entry
        .get("at")
        .and_then(|at| at.get("beats"))
        .and_then(Value::as_u64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn open_text(label: &str, text: &str) -> FileConfig {
        let path =
            std::env::temp_dir().join(format!("carma_metr_{label}_{}.json", std::process::id()));
        std::fs::write(&path, text).unwrap();
        let cfg = FileConfig::open(&path).unwrap();
        std::fs::remove_file(&path).ok();
        cfg
    }

    #[test]
    fn reads_a_full_metronome_block() {
        let cfg = open_text(
            "full",
            r#"{"metronome":{"enabled":true,"count_off_bars":2,"count_off":{"frequency_hz":180,"gain":0.7},"first_beat":{"frequency_hz":880,"gain":0.8},"other_beats":{"frequency_hz":440,"gain":0.6},"output":{"port":"out-main"}},"tempo":[{"bpm":120}],"meter":[{"numerator":4}]}"#,
        );
        let m = cfg.metronome_config();
        assert_eq!(m.enabled, Some(true));
        assert_eq!(m.count_off_bars, Some(2));
        assert_eq!(m.count_off.frequency_hz, Some(180.0));
        assert_eq!(m.count_off.gain, Some(0.7));
        assert_eq!(m.first_beat.frequency_hz, Some(880.0));
        assert_eq!(m.first_beat.gain, Some(0.8));
        assert_eq!(m.other_beats.frequency_hz, Some(440.0));
        assert_eq!(m.other_beats.gain, Some(0.6));
        assert_eq!(m.output_port.as_deref(), Some("out-main"));
        assert_eq!(m.numerator, Some(4));
        assert_eq!(m.bpm, Some(120.0));
    }

    #[test]
    fn sparse_or_absent_metronome_yields_none_fields() {
        // A disabled block commonly omits tones; these must surface as `None`
        // (not an error) so `carma record` can default silently and the
        // standalone metronome can fall back to the built-in clicks.
        let cfg = open_text(
            "sparse",
            r#"{"metronome":{"enabled":false,"output":{"port":"out"}},"meter":[{"numerator":3}]}"#,
        );
        let m = cfg.metronome_config();
        assert_eq!(m.enabled, Some(false));
        assert_eq!(m.count_off_bars, None);
        assert_eq!(m.first_beat.frequency_hz, None);
        assert_eq!(m.first_beat.gain, None);
        assert!(m.output_port.is_some());
        assert_eq!(m.numerator, Some(3));
        assert_eq!(m.bpm, None);

        // Absent metronome/tempo/meter entirely: every optional field is none.
        let cfg2 = open_text("absent", r#"{"name":"x"}"#);
        assert_eq!(cfg2.metronome_config(), MetronomeConfig::default());
    }

    #[test]
    fn tempo_and_meter_maps_parse_in_document_order() {
        let cfg = open_text(
            "maps",
            r#"{"tempo":[{"at":{"beats":0},"bpm":120},{"at":{"beats":4},"bpm":240}],"meter":[{"at":{"beats":0},"numerator":4},{"at":{"beats":8},"numerator":3}]}"#,
        );
        assert_eq!(
            cfg.tempo_map(),
            vec![
                TempoChange {
                    at_beat: 0,
                    bpm: 120.0
                },
                TempoChange {
                    at_beat: 4,
                    bpm: 240.0
                },
            ]
        );
        assert_eq!(
            cfg.meter_map(),
            vec![
                MeterChange {
                    at_beat: 0,
                    numerator: 4
                },
                MeterChange {
                    at_beat: 8,
                    numerator: 3
                },
            ]
        );
        // An absent array is an empty map, not an error.
        assert_eq!(
            open_text("nomaps", r#"{"name":"x"}"#).tempo_map(),
            Vec::<TempoChange>::new()
        );
        assert_eq!(
            open_text("nomaps", r#"{"name":"x"}"#).meter_map(),
            Vec::<MeterChange>::new()
        );
    }
}
