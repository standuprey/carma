//! Typed readers for the `automation.*` member: beat-keyed gain/pan curves
//! per track and bus. Breakpoints stay in document order; the strictly
//! ascending ordering across points is validated when a curve is bound to the
//! sample grid by the playback layer (mirroring how the metronome crate
//! validates `tempo[]`/`meter[]`).

#![forbid(unsafe_code)]

use std::path::Path;

use interfaces::{Config, ConfigError};
use serde_json::{json, Value};

use crate::file::FileConfig;
use crate::source::with_project_lock;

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

/// One episode entry handed to [`merge_automation_episode`]: the wire target
/// (`tracks.<id>.gain` / `buses.<id>.pan`) and its captured `(beat, value)`
/// points in ascending beat order.
#[derive(Debug, Clone, PartialEq)]
pub struct EpisodeCurve {
    pub target: String,
    pub points: Vec<(f64, f64)>,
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

/// Merges a take's captured automation episode into the document's `automation`
/// member under the shared project lock, the same write-back pattern the
/// daemon uses to append a take source. For each episode target, the existing
/// curve for that target+parameter keeps the points strictly outside the
/// performed span (first to last live beat of that curve) and replaces the
/// points inside it with the captured ones, which are ordered ascending on
/// their first appearance; a missing curve member is created, and consecutive
/// captured points with an identical value collapse into a single point. A
/// curve that ends up with one or zero points after collapsing is dropped
/// entirely (the member is removed; a track or bus container left empty by
/// the drop is pruned too, so repeated take-drops do not accumulate `{}`
/// cruft). The first captured point writes `hold`
/// (it steps in from the preceding doc/static value, like the live monitor),
/// later captured points write `linear`. Returns the changed keys — one
/// `automation.tracks.<id>.<param>` / `automation.buses.<id>.<param>` per
/// merged or dropped curve — so the daemon can announce each with a staged
/// `config` event.
pub fn merge_automation_episode(
    config_path: &Path,
    episode: &[EpisodeCurve],
) -> Result<Vec<String>, ConfigError> {
    with_project_lock(config_path, |config| {
        let mut changed = Vec::new();
        let mut automation = config
            .get("automation")
            .cloned()
            .unwrap_or_else(|| json!({}));
        if !automation.is_object() {
            automation = json!({});
        }
        for curve in episode {
            if curve.points.is_empty() {
                continue;
            }
            // The channel's static value for this target+parameter: the value
            // actually in effect before the first captured move. The merge
            // holds it from beat 0 so a fresh replay of the pre-capture region
            // matches what sounded live (the engine's live merge does the
            // same).
            let static_value = curve_static_value(config, &curve.target);
            if let Some(key) = merge_curve(&mut automation, curve, static_value)? {
                changed.push(key);
            }
        }
        if !changed.is_empty() {
            config.set("automation", automation)?;
        }
        Ok(changed)
    })
}

/// Merges one target's captured points into `automation` (the whole member,
/// mutated in place), returning the changed key or `None` when the merge left
/// the member identical.
fn merge_curve(
    automation: &mut Value,
    curve: &EpisodeCurve,
    static_value: f64,
) -> Result<Option<String>, ConfigError> {
    let (category, id, param) = parse_target(&curve.target).ok_or_else(|| {
        ConfigError::InvalidJson(format!(
            "episode target is not an automation path: {}",
            curve.target
        ))
    })?;
    // Pull the target's category/id container out of the member so the merge
    // works on owned values and only touches the single parameter being
    // merged; other targets stay exactly as stored.
    let mut container = automation
        .get(category)
        .cloned()
        .unwrap_or_else(|| json!({}));
    if !container.is_object() {
        container = json!({});
    }
    let mut entry = container.get(id).cloned().unwrap_or_else(|| json!({}));
    if !entry.is_object() {
        entry = json!({});
    }
    let existing = entry.get(param).cloned();
    let merged = merge_curve_value(existing.as_ref(), &curve.points, static_value);

    // Compare the merged result against the stored value so an identical
    // re-merge (same span, same values) never announces a spurious write.
    let same = match (&merged, existing) {
        (Some(m), Some(e)) => m == &e,
        (None, None) => true,
        _ => false,
    };
    if same {
        return Ok(None);
    }
    let key = format!("automation.{category}.{id}.{param}");
    match merged {
        Some(points) => {
            entry
                .as_object_mut()
                .expect("entry is an object")
                .insert(param.to_string(), points);
        }
        None => {
            entry
                .as_object_mut()
                .expect("entry is an object")
                .remove(param);
        }
    }
    // Re-insert the touched containers, pruning any a dropped curve emptied:
    // an entry that lost its last param removes its id from the container, and
    // a container that lost its last curve removes the category from the
    // member, so repeated drops leave no `tracks.<id>: {}` cruft behind.
    if entry.as_object().expect("entry is an object").is_empty() {
        container
            .as_object_mut()
            .expect("container is an object")
            .remove(id);
    } else {
        container
            .as_object_mut()
            .expect("container is an object")
            .insert(id.to_string(), entry);
    }
    if container
        .as_object()
        .expect("container is an object")
        .is_empty()
    {
        automation
            .as_object_mut()
            .expect("automation is an object")
            .remove(category);
    } else {
        automation
            .as_object_mut()
            .expect("automation is an object")
            .insert(category.to_string(), container);
    }
    Ok(Some(key))
}

/// Splits a wire target `tracks.<id>.gain|pan` / `buses.<id>.gain|pan` into
/// its (category, id, param) parts, or `None` on any malformation.
fn parse_target(target: &str) -> Option<(&str, &str, &str)> {
    let mut parts = target.split('.');
    let category = parts.next()?;
    let id = parts.next()?;
    let param = parts.next()?;
    if parts.next().is_some() {
        return None;
    }
    if id.is_empty() {
        return None;
    }
    if !matches!(category, "tracks" | "buses") {
        return None;
    }
    if !matches!(param, "gain" | "pan") {
        return None;
    }
    Some((category, id, param))
}

/// Merges one parameter's existing curve value with the captured points:
/// keeps existing points strictly outside the performed span (first to last
/// captured beat) and replaces the inside with the collapsed captured points,
/// all kept in ascending beat order. Returns `None` when the merged curve ends
/// up with one or zero points (the curve is dropped entirely).
/// The static channel value in effect before a captured move for a target: the
/// track/bus `channel.<gain|pan>.value`, or the default (gain 1.0, pan 0.0)
/// when unset or the id is missing from the document.
fn curve_static_value(config: &FileConfig, target: &str) -> f64 {
    // An unparseable target falls back to the default; merge_curve rejects it
    // right after anyway, so the value never lands anywhere.
    let Some((category, id, param)) = parse_target(target) else {
        return 1.0;
    };
    let default = param_default(param);
    config
        .get(category)
        .and_then(Value::as_array)
        .and_then(|arr| {
            arr.iter()
                .find(|e| e.get("id").and_then(Value::as_str) == Some(id))
        })
        .and_then(|e| e.get("channel").and_then(|c| c.get(param)))
        .and_then(|v| v.get("value"))
        .and_then(Value::as_f64)
        .unwrap_or(default)
}

/// The default static value for a parameter before any curve: 1.0 for a
/// gain, 0.0 for a pan (mirroring `ChannelConfig::gain.unwrap_or(1.0)`).
fn param_default(param: &str) -> f64 {
    if param == "gain" {
        1.0
    } else {
        0.0
    }
}

fn merge_curve_value(
    existing: Option<&Value>,
    live: &[(f64, f64)],
    static_value: f64,
) -> Option<Value> {
    if live.is_empty() {
        return None;
    }
    let origin = existing.and_then(Value::as_array).map_or(0, |a| a.len());
    let mut doc: Vec<(f64, Value)> = Vec::with_capacity(origin);
    if let Some(arr) = existing.and_then(Value::as_array) {
        for p in arr {
            let beat = p
                .get("at")
                .and_then(|at| at.get("beats"))
                .and_then(Value::as_f64)
                .unwrap_or(0.0);
            doc.push((beat, p.clone()));
        }
    }
    let first = live[0].0;
    let last = live[live.len() - 1].0;
    // Mirror the engine's live merge: when nothing in the document precedes the
    // first captured beat, hold the channel's static value from beat 0 so the
    // pre-capture region replays at what was actually sounding — otherwise a
    // curve whose first move is late replays the stretch before it at the
    // first captured value (e.g. muted) instead of the static value that was
    // in effect, reversing the live sound.
    if first > 0.0 && !doc.iter().any(|(beat, _)| *beat < first) {
        doc.insert(
            0,
            (
                0.0,
                json!({ "at": { "beats": 0 }, "value": static_value, "intp": "hold" }),
            ),
        );
    }

    // Drop doc points inside the performed span; collapse the captured run;
    // then merge the surviving doc points and the captured breakpoints in
    // ascending beat order (doc points are ascending, live points ascend on
    // their first appearance, and the two never overlap in beat by span).
    let doc_survivors: Vec<(f64, Value)> = doc
        .into_iter()
        .filter(|(beat, _)| *beat < first || *beat > last)
        .collect();
    let captured: Vec<Value> = collapse(live)
        .into_iter()
        .enumerate()
        .map(|(i, (beat, value))| {
            json!({ "at": { "beats": beat }, "value": value,
                    "intp": if i == 0 { "hold" } else { "linear" } })
        })
        .collect();
    let mut out: Vec<Value> = Vec::with_capacity(doc_survivors.len() + captured.len());
    let mut ci = 0usize;
    for (beat, point) in doc_survivors {
        while ci < captured.len() {
            let cbeat = captured[ci]["at"]["beats"].as_f64().unwrap_or(0.0);
            if cbeat <= beat {
                out.push(captured[ci].clone());
                ci += 1;
            } else {
                break;
            }
        }
        out.push(point);
    }
    out.extend(captured.into_iter().skip(ci));
    if out.len() <= 1 {
        return None;
    }
    Some(Value::Array(out))
}

/// Collapses consecutive captured points with an identical value into a single
/// point (the first of the run), so a held move leaves one breakpoint. A later
/// point sharing an earlier beat keeps the later value, mirroring the engine's
/// live-mix merge for degenerate arrivals.
fn collapse(live: &[(f64, f64)]) -> Vec<(f64, f64)> {
    let mut out: Vec<(f64, f64)> = Vec::new();
    for &(beat, value) in live {
        if let Some((prev_beat, prev_value)) = out.last() {
            if *prev_beat == beat {
                out.pop();
            } else if *prev_value == value {
                continue;
            }
        }
        out.push((beat, value));
    }
    out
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

    /// Writes `doc` to a temp project, merges `episode` into it, and returns
    /// the changed keys plus the re-read document root.
    fn merge_project(
        label: &str,
        doc: &str,
        episode: &[EpisodeCurve],
    ) -> (Vec<String>, serde_json::Value) {
        let dir = std::env::temp_dir().join(format!("carma_merge_{label}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("project.json");
        std::fs::write(&path, doc).unwrap();
        let keys = merge_automation_episode(&path, episode).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        let value = serde_json::from_str(&text).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
        (keys, value)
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

    #[test]
    fn merge_creates_a_curve_and_replaces_only_the_performed_span() {
        // The doc has no automation yet; a take performs gain between beats 4
        // and 8. Because no doc point precedes beat 4, the merge holds the
        // channel's static value (1.0) at beat 0 so the pre-capture region
        // replays at what actually sounded; the first captured point steps in
        // (hold) and later ones glide (linear), and the doc point at beat 16
        // survives.
        let (keys, value) = merge_project(
            "create",
            r#"{
  "automation": {
    "tracks": {
      "trk-1": {
        "gain": [ { "at": { "beats": 16.0 }, "value": 1.0 } ]
      }
    }
  }
}"#,
            &[EpisodeCurve {
                target: "tracks.trk-1.gain".into(),
                points: vec![(4.0, 0.5), (6.0, 0.7), (8.0, 0.9)],
            }],
        );
        assert_eq!(keys, vec!["automation.tracks.trk-1.gain".to_string()]);
        let gain = value["automation"]["tracks"]["trk-1"]["gain"]
            .as_array()
            .unwrap();
        let beats: Vec<f64> = gain
            .iter()
            .map(|p| p["at"]["beats"].as_f64().unwrap())
            .collect();
        assert_eq!(beats, vec![0.0, 4.0, 6.0, 8.0, 16.0]);
        let values: Vec<f64> = gain.iter().map(|p| p["value"].as_f64().unwrap()).collect();
        assert_eq!(values, vec![1.0, 0.5, 0.7, 0.9, 1.0]);
        assert_eq!(gain[0]["intp"], "hold", "the static lead holds from beat 0");
        assert_eq!(gain[1]["intp"], "hold", "first capture steps in");
        assert_eq!(gain[2]["intp"], "linear", "later captures glide");
        assert_eq!(
            gain[4]["intp"],
            Value::Null,
            "surviving doc point keeps its stored intp (missing = hold)"
        );
    }

    #[test]
    fn merge_prepends_the_static_value_when_the_first_capture_is_not_at_beat_zero() {
        // A move that never actually lands on beat 0 (the user's case: the
        // first move is at a late beat) must not let the pre-capture region
        // replay at the *first captured* value. With no doc point before the
        // first capture, the merge holds the channel static (track gain 0.8)
        // from beat 0, then the capture; a fresh replay then starts where the
        // live mix started instead of inverted.
        let (keys, value) = merge_project(
            "lead-static",
            r#"{
  "tracks": [ { "id": "trk-1", "channel": { "gain": { "value": 0.8 }, "output": { "bus": "bus-master" } }, "clips": [] } ],
  "buses": [ { "id": "bus-master", "channel": { "output": { "port": "out-main" } } } ]
}"#,
            &[EpisodeCurve {
                target: "tracks.trk-1.gain".into(),
                points: vec![(39.95, 0.0), (43.75, 1.0)],
            }],
        );
        let gain = value["automation"]["tracks"]["trk-1"]["gain"]
            .as_array()
            .unwrap();
        let beats: Vec<f64> = gain
            .iter()
            .map(|p| p["at"]["beats"].as_f64().unwrap())
            .collect();
        assert_eq!(beats, vec![0.0, 39.95, 43.75]);
        assert_eq!(
            gain[0]["value"], 0.8,
            "static (channel gain) holds from beat 0"
        );
        assert_eq!(gain[0]["intp"], "hold");
        assert_eq!(gain[1]["value"], 0.0);
        assert_eq!(gain[2]["value"], 1.0);
        // A fresh playback now edge-sustains 0.8 -> 0 -> 1 instead of starting
        // muted at the first captured value.
        let _ = keys;
    }

    #[test]
    fn a_second_take_replaces_only_its_span_and_loses_the_points_inside() {
        // First take wrote beat 4 -> 8 (0.5/0.7/0.9). A second take over the
        // same span with different values must replace only beats 4..8 and
        // leave the beat-16 point alone.
        let (_, value) = merge_project(
            "refine",
            r#"{
  "automation": {
    "tracks": {
      "trk-1": {
        "gain": [
          { "at": { "beats": 4.0 }, "value": 0.5, "intp": "hold" },
          { "at": { "beats": 6.0 }, "value": 0.7, "intp": "linear" },
          { "at": { "beats": 8.0 }, "value": 0.9, "intp": "linear" },
          { "at": { "beats": 16.0 }, "value": 1.0 }
        ]
      }
    }
  }
}"#,
            &[EpisodeCurve {
                target: "tracks.trk-1.gain".into(),
                points: vec![(5.0, 0.2), (6.5, 0.3)],
            }],
        );
        let gain = value["automation"]["tracks"]["trk-1"]["gain"]
            .as_array()
            .unwrap();
        let beats: Vec<f64> = gain
            .iter()
            .map(|p| p["at"]["beats"].as_f64().unwrap())
            .collect();
        assert_eq!(
            beats,
            vec![4.0, 5.0, 6.5, 8.0, 16.0],
            "only points strictly inside the new span [5, 6.5] are replaced (8 and the doc 4/8/16 survive)"
        );
        let values: Vec<f64> = gain.iter().map(|p| p["value"].as_f64().unwrap()).collect();
        assert_eq!(values, vec![0.5, 0.2, 0.3, 0.9, 1.0]);
    }

    #[test]
    fn identical_consecutive_values_collapse_into_one_point() {
        // A performer holds a single value across several captures: the run
        // collapses to its first breakpoint.
        let (_, value) = merge_project(
            "collapse",
            r#"{"tracks": [], "buses": []}"#,
            &[EpisodeCurve {
                target: "tracks.trk-1.gain".into(),
                points: vec![(1.0, 0.5), (2.0, 0.5), (3.0, 0.5), (5.0, 0.8)],
            }],
        );
        let gain = value["automation"]["tracks"]["trk-1"]["gain"]
            .as_array()
            .unwrap();
        let beats: Vec<f64> = gain
            .iter()
            .map(|p| p["at"]["beats"].as_f64().unwrap())
            .collect();
        assert_eq!(
            beats,
            vec![0.0, 1.0, 5.0],
            "the held 0.5 run collapses to its first beat, after the static lead at beat 0"
        );
        assert_eq!(gain.len(), 3);
        assert_eq!(gain[0]["value"], 1.0, "static lead => pre-capture value");
    }

    #[test]
    fn a_curve_reduced_to_one_point_is_dropped_entirely() {
        // A fresh gain curve receiving a single identical run *starting at beat
        // 0* collapses to one point with no static lead to support it, which is
        // too little to be a curve: the member is removed. (A single identical
        // run at a later beat now stays, because the static lead at beat 0 makes
        // it a real curve.)
        let (keys, value) = merge_project(
            "drop",
            r#"{"tracks": [], "buses": []}"#,
            &[EpisodeCurve {
                target: "buses.master.gain".into(),
                points: vec![(0.0, 0.7), (0.2, 0.7)],
            }],
        );
        assert_eq!(
            keys,
            Vec::<String>::new(),
            "a single-point curve is never created"
        );
        assert!(
            value.get("automation").is_none(),
            "a single-point curve is dropped entirely, leaving an empty automation member"
        );
    }

    #[test]
    fn dropping_a_curve_prunes_empty_track_and_bus_containers() {
        // A drop that leaves its entry and then its container empty removes
        // them too, so repeated take-drops do not accumulate `tracks.<id>:
        // {}` cruft; other entries under the same container survive.
        let (keys, value) = merge_project(
            "prune",
            r#"{
  "automation": {
    "tracks": {
      "trk-1": {
        "gain": [ { "at": { "beats": 5.0 }, "value": 0.5 } ]
      },
      "trk-2": {
        "pan": [ { "at": { "beats": 2.0 }, "value": 0.9 } ]
      }
    }
  }
}"#,
            &[EpisodeCurve {
                // The run starts at beat 0 (no static lead) and collapses to one
                // point; the doc point at beat 5 is inside the span [0, 8] and
                // replaced, so the curve drops to one point and is removed.
                target: "tracks.trk-1.gain".into(),
                points: vec![(0.0, 0.7), (8.0, 0.7)],
            }],
        );
        assert_eq!(keys, vec!["automation.tracks.trk-1.gain".to_string()]);
        assert!(
            value["automation"]["tracks"].get("trk-1").is_none(),
            "emptied trk-1 entry is pruned: {}",
            value
        );
        assert!(
            value["automation"]["tracks"]["trk-2"]["pan"].is_array(),
            "sibling trk-2 entry survives: {}",
            value
        );
        assert!(
            value["automation"]["tracks"].is_object()
                && value["automation"]["tracks"]["trk-2"].is_object(),
            "non-empty tracks container is kept: {}",
            value
        );

        // Dropping the last curve under a category prunes the category too.
        let (keys, value) = merge_project(
            "prune2",
            r#"{
  "automation": {
    "tracks": {
      "trk-1": {
        "gain": [ { "at": { "beats": 5.0 }, "value": 0.5 } ]
      }
    }
  }
}"#,
            &[EpisodeCurve {
                // Capture from beat 0 so no static lead keeps the curve alive.
                target: "tracks.trk-1.gain".into(),
                points: vec![(0.0, 0.7), (8.0, 0.7)],
            }],
        );
        assert_eq!(keys.len(), 1);
        assert!(
            value
                .get("automation")
                .and_then(|a| a.get("tracks"))
                .is_none(),
            "emptied tracks category is pruned: {}",
            value
        );
    }

    #[test]
    fn malformed_target_and_empty_episode_are_refused_or_noop() {
        // An empty episode changes nothing and reports no keys.
        let dir = std::env::temp_dir().join(format!("carma_merge_noop_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("project.json");
        std::fs::write(&path, r#"{"name":"x"}"#).unwrap();
        assert_eq!(
            merge_automation_episode(&path, &[]).unwrap(),
            Vec::<String>::new()
        );
        // A malformed target is an error, never a silent no-op.
        let err = merge_automation_episode(
            &path,
            &[EpisodeCurve {
                target: "nope".into(),
                points: vec![(0.0, 1.0)],
            }],
        )
        .unwrap_err();
        assert!(
            err.to_string().contains("not an automation path"),
            "got {err}"
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
