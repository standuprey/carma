//! The notes-only take write-back: appending a captured note episode to the
//! document, the notes twin of [`crate::automation::merge_automation_episode`].
//! Under the shared project lock a stopped take appends one anchored midi
//! clip (position 0) on the target track and touches nothing else: takes are
//! folded, not destructive, and the engine decides what sounds at playback
//! (the newest take wins over overlapping older content, which stays in the
//! document and is only silent underneath).

#![forbid(unsafe_code)]

use std::path::Path;

use interfaces::{Config, ConfigError};
use serde_json::{json, Value};

use crate::source::with_project_lock;

/// One captured note handed to [`merge_midi_take`], already expressed as a
/// clip-relative fractional beat (`at_beats` measured from the take-start
/// beat) with the note's beat gate. The engine converts its frame-stamped
/// episode against the document grid; this module only writes.
#[derive(Debug, Clone, PartialEq)]
pub struct MidiTakeNote {
    pub at_beats: f64,
    pub pitch: u8,
    pub velocity: u8,
    pub gate_beats: f64,
}

/// Appends a notes-only take's episode to the target track under the shared
/// project lock, the same write-back pattern the daemon uses for a take
/// source. A take is **taken-folded, never destructive**: retakes simply
/// append a newer clip on top of whatever already exists — nothing is
/// removed, rewritten or deleted from the document. The engine decides what
/// *sounds* at playback: the newest take wins wherever clips overlap and
/// older content stays silent underneath (see `engine::merge_midi_recipes`),
/// so a re-recorded part replaces the old one audibly without losing it.
///
/// - The captured notes become one new clip appended to the track at
///   `position.beats = start_beats`, notes written at their clip-relative
///   offsets (sorted ascending) and `length.beats` at the furthest note end.
///   Takes are anchored at the project start (the caller passes 0), so the
///   count-off never becomes arrangement space.
/// - An empty take (no notes captured) changes nothing and no clip is
///   appended.
///
/// Returns the changed keys — the appended clip's path
/// `tracks[<idx>].clips[<n>]` when notes were captured, else nothing — so
/// the daemon can announce each with a `config` event. Nothing changed
/// returns no keys. The target id must name a `"type": "midi"` track in
/// the document; an audio track or an unknown id is an error.
pub fn merge_midi_take(
    config_path: &Path,
    track_id: &str,
    start_beats: f64,
    notes: &[MidiTakeNote],
) -> Result<Vec<String>, ConfigError> {
    with_project_lock(config_path, |config| {
        let mut tracks = config.get("tracks").cloned().unwrap_or_else(|| json!([]));
        let arr = tracks
            .as_array_mut()
            .ok_or_else(|| ConfigError::InvalidJson("tracks is not an array".into()))?;
        let idx = arr
            .iter()
            .position(|t| t.get("id").and_then(Value::as_str) == Some(track_id))
            .ok_or_else(|| ConfigError::InvalidJson(format!("no track with id {track_id}")))?;
        if arr[idx].get("type").and_then(Value::as_str) != Some("midi") {
            return Err(ConfigError::InvalidJson(format!(
                "track {track_id} is not a midi track"
            )));
        }

        let mut keys = Vec::new();
        if !notes.is_empty() {
            let mut sorted: Vec<&MidiTakeNote> = notes.iter().collect();
            sorted.sort_by(|a, b| a.at_beats.total_cmp(&b.at_beats));
            let end = sorted
                .iter()
                .map(|n| n.at_beats + n.gate_beats)
                .fold(0.0f64, f64::max);
            let clip = json!({
                "id": uuid::Uuid::new_v4().simple().to_string(),
                "position": { "beats": start_beats },
                "length": { "beats": end },
                "content": {
                    "type": "midi",
                    "notes": sorted.iter().map(|n| json!({
                        "at": { "beats": n.at_beats },
                        "pitch": n.pitch,
                        "velocity": n.velocity,
                        "gate": { "beats": n.gate_beats },
                    })).collect::<Vec<_>>(),
                }
            });
            let clips = arr[idx]
                .get_mut("clips")
                .and_then(Value::as_array_mut)
                .ok_or_else(|| {
                    ConfigError::InvalidJson(format!(
                        "track {track_id} has no clips array to append to"
                    ))
                })?;
            let n = clips.len();
            clips.push(clip);
            keys.push(format!("tracks[{idx}].clips[{n}]"));
        }
        if !keys.is_empty() {
            config.set("tracks", tracks)?;
        }
        Ok(keys)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::file::FileConfig;

    fn tmp_project(label: &str, text: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("carma_midim_{label}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("project.json");
        std::fs::write(&path, text).unwrap();
        path
    }

    fn note(at: f64, pitch: u8, velocity: u8, gate: f64) -> MidiTakeNote {
        MidiTakeNote {
            at_beats: at,
            pitch,
            velocity,
            gate_beats: gate,
        }
    }

    /// A doc with one midi track `trk-m` carrying two clips: `clip-1` at beat
    /// 4 (notes at 0.0 and 0.5) and `clip-2` at beat 0 (note at 0.5, onset
    /// 0.5), plus a track `trk-a` for the audio-refusal case.
    fn midi_doc() -> &'static str {
        r#"{
  "tracks": [
    { "id": "trk-a", "type": "audio", "clips": [] },
    {
      "id": "trk-m",
      "type": "midi",
      "channel": { "output": { "bus": "bus-1" } },
      "clips": [
        {
          "id": "clip-1",
          "position": { "beats": 4.0 },
          "content": { "type": "midi", "notes": [
            { "at": { "beats": 0.0 }, "pitch": 60, "velocity": 100, "gate": { "beats": 0.5 } },
            { "at": { "beats": 0.5 }, "pitch": 64, "velocity": 90, "gate": { "beats": 0.25 } }
          ] }
        },
        {
          "id": "clip-2",
          "position": { "beats": 0.0 },
          "content": { "type": "midi", "notes": [
            { "at": { "beats": 0.5 }, "pitch": 67, "velocity": 80, "gate": { "beats": 0.5 } }
          ] }
        }
      ]
    }
  ]
}"#
    }

    #[test]
    fn merge_appends_the_take_and_never_touches_existing_clips() {
        let path = tmp_project("append", midi_doc());
        // Two captured notes land at clip-relative offsets 0.0 and 0.75 in a
        // new clip appended at the take start (2.0). Existing clips are left
        // byte-for-byte alone — take folding is non-destructive; the engine
        // decides what sounds at playback (the newest take wins on top).
        let keys = merge_midi_take(
            &path,
            "trk-m",
            2.0,
            &[note(0.0, 60, 100, 0.5), note(0.75, 64, 90, 0.25)],
        )
        .unwrap();
        assert_eq!(keys, vec!["tracks[1].clips[2]".to_string()]);

        let cfg = FileConfig::open(&path).unwrap();
        let midi = &cfg.tracks()[1];
        assert_eq!(midi.midi_clips.len(), 3, "the take is appended");

        let old_clips = midi
            .midi_clips
            .iter()
            .filter(|c| c.id.as_deref() == Some("clip-1") || c.id.as_deref() == Some("clip-2"))
            .collect::<Vec<_>>();
        assert_eq!(
            old_clips.iter().map(|c| c.notes.len()).sum::<usize>(),
            3,
            "no existing note is removed or rewritten"
        );

        let merged = midi
            .midi_clips
            .iter()
            .find(|c| c.id.as_deref() != Some("clip-1") && c.id.as_deref() != Some("clip-2"))
            .unwrap();
        assert_eq!(merged.position_beats, 2.0);
        assert_eq!(
            merged.length_beats,
            Some(1.0),
            "length ends at the last note end"
        );
        assert_eq!(
            merged.notes,
            vec![
                crate::tracks::MidiNote {
                    at_beats: 0.0,
                    pitch: 60,
                    velocity: 100,
                    gate_beats: 0.5
                },
                crate::tracks::MidiNote {
                    at_beats: 0.75,
                    pitch: 64,
                    velocity: 90,
                    gate_beats: 0.25
                },
            ]
        );
        std::fs::remove_dir_all(path.parent().unwrap()).ok();
    }

    #[test]
    fn an_empty_take_appends_nothing_and_changes_nothing() {
        let path = tmp_project("empty", midi_doc());
        // No captured notes: nothing is appended and — take folding being
        // non-destructive — every existing clip stays untouched, so no key is
        // announced at all.
        let keys = merge_midi_take(&path, "trk-m", 2.0, &[]).unwrap();
        assert!(keys.is_empty(), "nothing changed: {keys:?}");

        let cfg = FileConfig::open(&path).unwrap();
        let midi = &cfg.tracks()[1];
        assert_eq!(midi.midi_clips.len(), 2, "no clip is appended");
        assert_eq!(
            midi.midi_clips.iter().map(|c| c.notes.len()).sum::<usize>(),
            3,
            "every existing note stays"
        );
        std::fs::remove_dir_all(path.parent().unwrap()).ok();
    }

    #[test]
    fn a_retake_layers_on_top_and_keeps_the_previous_take() {
        let path = tmp_project("retake", midi_doc());
        // First take writes a clip at beat 2 with one note (onset 2.0).
        merge_midi_take(&path, "trk-m", 2.0, &[note(0.0, 60, 100, 0.5)]).unwrap();
        // A second take over the same position appends a second clip; nothing
        // is removed — the old take stays in the document and the engine
        // plays the newer clip on top (its masking is the engine's business,
        // not this write-back's).
        let keys = merge_midi_take(&path, "trk-m", 2.0, &[note(0.0, 72, 110, 1.0)]).unwrap();
        assert_eq!(keys, vec!["tracks[1].clips[3]".to_string()]);
        let cfg = FileConfig::open(&path).unwrap();
        let midi = &cfg.tracks()[1];

        let at_two: Vec<_> = midi
            .midi_clips
            .iter()
            .filter(|c| c.position_beats == 2.0)
            .collect();
        assert_eq!(at_two.len(), 2, "both takes remain in the document");
        assert_eq!(at_two[0].notes[0].pitch, 60, "the first take is preserved");
        assert_eq!(at_two[1].notes[0].pitch, 72, "the new take is on top");
        std::fs::remove_dir_all(path.parent().unwrap()).ok();
    }

    #[test]
    fn unknown_and_audio_tracks_are_refused_and_no_change_reports_no_keys() {
        let path = tmp_project("refuse", midi_doc());
        let err = merge_midi_take(&path, "trk-nope", 2.0, &[]).unwrap_err();
        assert!(
            err.to_string().contains("no track with id trk-nope"),
            "{err}"
        );
        let err = merge_midi_take(&path, "trk-a", 2.0, &[]).unwrap_err();
        assert!(err.to_string().contains("is not a midi track"), "{err}");

        // A span touching no notes and no captured notes changes nothing.
        let keys = merge_midi_take(&path, "trk-m", 8.0, &[]).unwrap();
        assert!(keys.is_empty(), "nothing changed: {keys:?}");
        std::fs::remove_dir_all(path.parent().unwrap()).ok();
    }
}
