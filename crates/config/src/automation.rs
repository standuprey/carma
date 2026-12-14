//! Typed readers for the `automation.*` member: beat-keyed gain/pan curves
//! per track and bus. Breakpoints stay in document order; the strictly
//! ascending ordering across points is validated when a curve is bound to the
//! sample grid by the playback layer (mirroring how the metronome crate
//! validates `tempo[]`/`meter[]`).

#![forbid(unsafe_code)]

use interfaces::Config;
use serde_json::Value;

use crate::file::FileConfig;

/// How a curve interpolates from the previous breakpoint into this one;
/// a missing or unknown `intp` string means [`Interpolation::Hold`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Interpolation {
    Hold,
    Linear,
}

/// One `automation....<gain|pan>[]` breakpoint: `at.beats` (fractional beats
/// on the document grid), the parameter `value`, and the interpolation into
/// this point (`"hold"`, `"linear"`, or missing for hold). A point whose
/// `value` is not numeric is dropped by the reader; a missing `at.beats`
/// defaults to beat 0, like the `tempo[]`/`meter[]` readers.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CurvePoint {
    pub at_beats: f64,
    pub value: f64,
    pub intp: Interpolation,
}

/// The two automated parameters of one track or bus, under its id: the `gain`
/// and `pan` curves. An empty vector means the parameter has no curve (the
/// channel's static value applies).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ChannelAutomation {
    pub gain: Vec<CurvePoint>,
    pub pan: Vec<CurvePoint>,
}

/// The whole `automation` member: tracks and buses keyed by id, in document
/// order. An id that matches no track/bus is simply never applied by a plan.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct AutomationConfig {
    pub tracks: Vec<(String, ChannelAutomation)>,
    pub buses: Vec<(String, ChannelAutomation)>,
}

impl FileConfig {
    /// Reads the `automation` member: `automation.tracks.<id>.gain|pan` and
    /// `automation.buses.<id>.gain|pan` as ordered breakpoint arrays. A
    /// missing `automation` member reads as empty; malformed points are
    /// dropped, never an error.
    pub fn automation(&self) -> AutomationConfig {
        AutomationConfig {
            tracks: read_automation_block(self.get("automation.tracks")),
            buses: read_automation_block(self.get("automation.buses")),
        }
    }
}

/// Reads one `automation.tracks`/`automation.buses` object: each entry maps
/// a target id to its `{ gain, pan }` curve arrays. Entries with an empty id
/// are dropped.
fn read_automation_block(block: Option<&Value>) -> Vec<(String, ChannelAutomation)> {
    let Some(Value::Object(map)) = block else {
        return Vec::new();
    };
    map.iter()
        .filter_map(|(id, chan)| {
            if id.is_empty() {
                return None;
            }
            Some((
                id.clone(),
                ChannelAutomation {
                    gain: read_curve(chan.get("gain")),
                    pan: read_curve(chan.get("pan")),
                },
            ))
        })
        .collect()
}

/// Reads one curve array, dropping points without a numeric `value`; a
/// missing `at.beats` is beat 0.
fn read_curve(arr: Option<&Value>) -> Vec<CurvePoint> {
    let Some(Value::Array(items)) = arr else {
        return Vec::new();
    };
    items
        .iter()
        .filter_map(|entry| {
            let value = entry.get("value").and_then(Value::as_f64)?;
            let at_beats = entry
                .get("at")
                .and_then(|at| at.get("beats"))
                .and_then(Value::as_f64)
                .unwrap_or(0.0);
            Some(CurvePoint {
                at_beats,
                value,
                intp: match entry.get("intp").and_then(Value::as_str) {
                    Some("linear") => Interpolation::Linear,
                    _ => Interpolation::Hold,
                },
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn open_doc(label: &str, doc: &str) -> FileConfig {
        let path =
            std::env::temp_dir().join(format!("carma_autom_{label}_{}.json", std::process::id()));
        std::fs::write(&path, doc).unwrap();
        let cfg = FileConfig::open(&path).unwrap();
        std::fs::remove_file(&path).ok();
        cfg
    }

    #[test]
    fn reads_track_and_bus_curves_in_document_order() {
        let cfg = open_doc(
            "read",
            r#"{
  "automation": {
    "tracks": {
      "trk-1": {
        "gain": [
          { "at": { "beats": 0.0 }, "value": 0.5 },
          { "at": { "beats": 4.0 }, "value": 1.0, "intp": "linear" }
        ],
        "pan": [ { "at": { "beats": 2.5 }, "value": -0.5 } ]
      }
    },
    "buses": {
      "bus-master": {
        "gain": [ { "at": { "beats": 0.0 }, "value": 0.25, "intp": "linear" } ]
      }
    }
  }
}"#,
        );
        let automation = cfg.automation();
        assert_eq!(automation.tracks.len(), 1);
        let (id, track) = &automation.tracks[0];
        assert_eq!(id, "trk-1");
        assert_eq!(
            track.gain,
            vec![
                CurvePoint {
                    at_beats: 0.0,
                    value: 0.5,
                    intp: Interpolation::Hold
                },
                CurvePoint {
                    at_beats: 4.0,
                    value: 1.0,
                    intp: Interpolation::Linear
                },
            ]
        );
        // A missing `intp` defaults to hold.
        assert_eq!(
            track.pan,
            vec![CurvePoint {
                at_beats: 2.5,
                value: -0.5,
                intp: Interpolation::Hold
            }]
        );

        assert_eq!(automation.buses.len(), 1);
        let (id, bus) = &automation.buses[0];
        assert_eq!(id, "bus-master");
        assert_eq!(bus.pan, Vec::new(), "an absent pan curve is empty");
        assert_eq!(bus.gain.len(), 1);
    }

    #[test]
    fn a_missing_automation_member_reads_empty() {
        let cfg = open_doc(
            "empty",
            r#"{"tempo": [{ "bpm": 120 }], "tracks": [], "buses": []}"#,
        );
        let automation = cfg.automation();
        assert!(automation.tracks.is_empty());
        assert!(automation.buses.is_empty());
    }

    #[test]
    fn unknown_intp_falls_back_to_hold_and_bad_points_are_dropped() {
        let cfg = open_doc(
            "drop",
            r#"{
  "automation": {
    "tracks": {
      "trk-1": {
        "gain": [
          { "at": { "beats": 0.0 }, "value": 0.5, "intp": "smooth" },
          { "at": { "beats": 1.0 }, "value": "loud" },
          { "value": 0.9 },
          { "at": { "beats": 3.0 }, "value": 1.0, "intp": "linear" }
        ]
      },
      "": { "gain": [ { "at": { "beats": 0.0 }, "value": 0.5 } ] }
    }
  }
}"#,
        );
        let automation = cfg.automation();
        assert_eq!(automation.tracks.len(), 1, "the empty id is dropped");
        let (id, track) = &automation.tracks[0];
        assert_eq!(id, "trk-1");
        // Unknown `intp` -> hold; a non-numeric value is dropped; a missing
        // `at.beats` defaults to beat 0.
        assert_eq!(
            track.gain,
            vec![
                CurvePoint {
                    at_beats: 0.0,
                    value: 0.5,
                    intp: Interpolation::Hold
                },
                CurvePoint {
                    at_beats: 0.0,
                    value: 0.9,
                    intp: Interpolation::Hold
                },
                CurvePoint {
                    at_beats: 3.0,
                    value: 1.0,
                    intp: Interpolation::Linear
                },
            ]
        );
    }
}
