//! The notes-only take write-back: merging a captured note episode into the
//! document, the notes twin of [`crate::automation::merge_automation_episode`].
//! Under the shared project lock a stopped take appends one midi clip on the
//! target track at the take-start beat and removes every existing note of
//! that track's clips whose onset falls inside the take's transport span, so
//! recording over a region replaces the information there — including the
//! previous take's notes when the same span is re-taken.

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

/// Merges a notes-only take's episode into the target track under the shared
/// project lock, the same write-back pattern the daemon uses for a take
/// source and an automation episode:
///
/// - Existing notes of the target track's midi clips whose onset
///   (`clip.position.beats + note.at.beats`) falls inside the take's
///   transport span `[start_beats, stop_beats]` (both ends inclusive) are
///   removed; notes before the take start and after the stop position stay
///   untouched. An empty take still removes the span's notes, so a re-take
///   replaces the previous take.
/// - The captured notes become one new clip appended to the track at
///   `position.beats = start_beats`, notes written at their clip-relative
///   offsets (sorted ascending) and `length.beats` at the furthest note end.
///
/// Returns the changed keys, one per changed document surface — the appended
/// clip's path `tracks[<idx>].clips[<n>]` when notes were captured (the
/// ticket's announced surface), else the track's clips path
/// `tracks[<idx>].clips` when only removals changed the track — so the
/// daemon can announce each with a `config` event. Nothing changed returns
/// no keys. The target id must name a `"type": "midi"` track in the
/// document; an audio track or an unknown id is an error.
pub fn merge_midi_take(
    config_path: &Path,
    track_id: &str,
    start_beats: f64,
    stop_beats: f64,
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

        let mut removed = false;
        if let Some(clips) = arr[idx].get_mut("clips").and_then(Value::as_array_mut) {
            for clip in clips {
                // Only midi content clips carry note onsets; audio clips and
                // clips without a beats position are left alone (a clip the
                // reader would drop anyway is not a merge target).
                if clip
                    .get("content")
                    .and_then(|c| c.get("type"))
                    .and_then(Value::as_str)
                    != Some("midi")
                {
                    continue;
                }
                let Some(position) = clip
                    .get("position")
                    .and_then(|p| p.get("beats"))
                    .and_then(Value::as_f64)
                else {
                    continue;
                };
                let Some(content) = clip.get_mut("content") else {
                    continue;
                };
                let Some(notes_arr) = content.get_mut("notes").and_then(Value::as_array_mut) else {
                    continue;
                };
                let kept: Vec<Value> = notes_arr
                    .iter()
                    .filter_map(|note| {
                        let at = note
                            .get("at")
                            .and_then(|a| a.get("beats"))
                            .and_then(Value::as_f64)?;
                        let onset = position + at;
                        if onset >= start_beats && onset <= stop_beats {
                            None
                        } else {
                            Some(note.clone())
                        }
                    })
                    .collect();
                if kept.len() != notes_arr.len() {
                    removed = true;
                    *notes_arr = kept;
                }
            }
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
        } else if removed {
            keys.push(format!("tracks[{idx}].clips"));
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
    fn merge_appends_a_clip_and_removes_notes_inside_the_span() {
        let path = tmp_project("append", midi_doc());
        // Take from beat 2 to beat 6: clip-1's notes (onsets 4.0 and 4.5) are
        // inside and removed; clip-2's note (onset 0.5) is before the take
        // start and survives. Two captured notes land at clip-relative
        // offsets 0.0 and 0.75 in a new clip at beat 2.
        let keys = merge_midi_take(
            &path,
            "trk-m",
            2.0,
            6.0,
            &[note(0.0, 60, 100, 0.5), note(0.75, 64, 90, 0.25)],
        )
        .unwrap();
        assert_eq!(keys, vec!["tracks[1].clips[2]".to_string()]);

        let cfg = FileConfig::open(&path).unwrap();
        let midi = &cfg.tracks()[1];
        assert_eq!(midi.midi_clips.len(), 1 + 2, "the merged clip is appended");

        let old_clip1 = midi
            .midi_clips
            .iter()
            .find(|c| c.id.as_deref() == Some("clip-1"))
            .unwrap();
        assert!(
            old_clip1.notes.is_empty(),
            "span notes are removed: {:?}",
            old_clip1.notes
        );
        let survived = midi
            .midi_clips
            .iter()
            .find(|c| c.id.as_deref() == Some("clip-2"))
            .unwrap();
        assert_eq!(survived.notes.len(), 1, "outside note stays");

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
    fn an_empty_take_removes_the_span_and_reports_the_clips_surface() {
        let path = tmp_project("empty", midi_doc());
        // No captured notes: the span still erases beat 4.0 and 4.5 onsets and
        // the announced key names the clips surface, not an appended clip.
        let keys = merge_midi_take(&path, "trk-m", 2.0, 6.0, &[]).unwrap();
        assert_eq!(keys, vec!["tracks[1].clips".to_string()]);

        let cfg = FileConfig::open(&path).unwrap();
        let midi = &cfg.tracks()[1];
        assert_eq!(midi.midi_clips.len(), 2, "no clip is appended");
        let clip1 = midi
            .midi_clips
            .iter()
            .find(|c| c.id.as_deref() == Some("clip-1"))
            .unwrap();
        assert!(clip1.notes.is_empty());
        std::fs::remove_dir_all(path.parent().unwrap()).ok();
    }

    #[test]
    fn a_retake_of_the_same_span_replaces_the_previous_takes_notes() {
        let path = tmp_project("retake", midi_doc());
        // First take writes a clip at beat 2 with one note (onset 2.0).
        merge_midi_take(&path, "trk-m", 2.0, 3.0, &[note(0.0, 60, 100, 0.5)]).unwrap();
        // A second take over the same span replaces that note (onset 2.0
        // falls inside [2, 3]) with a new clip holding different content.
        let keys = merge_midi_take(&path, "trk-m", 2.0, 3.0, &[note(0.0, 72, 110, 1.0)]).unwrap();
        assert_eq!(keys, vec!["tracks[1].clips[3]".to_string()]);
        let cfg = FileConfig::open(&path).unwrap();
        let midi = &cfg.tracks()[1];

        let at_two: Vec<_> = midi
            .midi_clips
            .iter()
            .filter(|c| c.position_beats == 2.0)
            .collect();
        assert_eq!(
            at_two.len(),
            2,
            "the re-take appends a fresh clip and the old one stays"
        );
        let first = at_two.iter().find(|c| c.notes.is_empty()).unwrap();
        let second = at_two
            .iter()
            .find(|c| c.notes.len() == 1 && c.notes[0].pitch == 72)
            .unwrap();
        assert_ne!(
            first.id, second.id,
            "a re-take appends a fresh clip rather than rewriting the old one"
        );
        assert!(
            first.notes.is_empty(),
            "the previous take's note is inside the span and removed"
        );
        assert_eq!(second.notes[0].at_beats, 0.0);
        assert_eq!(second.notes[0].velocity, 110);
        std::fs::remove_dir_all(path.parent().unwrap()).ok();
    }

    #[test]
    fn unknown_and_audio_tracks_are_refused_and_no_change_reports_no_keys() {
        let path = tmp_project("refuse", midi_doc());
        let err = merge_midi_take(&path, "trk-nope", 2.0, 6.0, &[]).unwrap_err();
        assert!(
            err.to_string().contains("no track with id trk-nope"),
            "{err}"
        );
        let err = merge_midi_take(&path, "trk-a", 2.0, 6.0, &[]).unwrap_err();
        assert!(err.to_string().contains("is not a midi track"), "{err}");

        // A span touching no notes and no captured notes changes nothing.
        let keys = merge_midi_take(&path, "trk-m", 8.0, 9.0, &[]).unwrap();
        assert!(keys.is_empty(), "nothing changed: {keys:?}");
        std::fs::remove_dir_all(path.parent().unwrap()).ok();
    }
}
