//! Serialized project writes and the daemon's take-source write-back.
//!
//! All `project.json` writers — the CLI's `config set`, `import`, and the
//! daemon appending a source at take-finalize — go through one advisory
//! `flock` on a sidecar `<config>.lock` file so a concurrent edit and a
//! take source never lose each other's writes. The lock sits on a separate
//! file because [`crate::file::FileConfig::save`] renames its temp file over
//! `project.json`, which would swap the inode out from under a lock held on
//! the document itself.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use interfaces::{Config, ConfigError};
use rustix::fs::{flock, FlockOperation};
use serde_json::{json, Value};

use crate::file::FileConfig;
use crate::project::slugify;

/// Runs `f` with an exclusive advisory lock held on the project's sidecar
/// lock file. `f` mutates the in-memory document; once it returns `Ok`, the
/// document is saved. The lock is released when `f` returns (err or ok). A
/// missing `project.json` still locks and re-opens, so the caller's error path
/// is unchanged; nothing is written until `f` completes, matching
/// `set_value`'s validate-then-write order. A persistence failure surfaces as
/// [`ConfigError::Save`], so callers can tell an update that failed to write
/// apart from a document that failed to save.
pub fn with_project_lock<T>(
    config_path: &Path,
    f: impl FnOnce(&mut FileConfig) -> Result<T, ConfigError>,
) -> Result<T, ConfigError> {
    let _lock = lock_open(config_path)?;
    let mut config = FileConfig::open(config_path)?;
    let out = f(&mut config)?;
    config
        .save()
        .map_err(|e| ConfigError::Save(e.to_string()))?;
    Ok(out)
}

/// Runs `f` while holding the exclusive project lock without opening or
/// saving the document itself, for operations that replace the document's
/// bytes directly (history swaps) under the same serialization as every
/// other writer.
pub(crate) fn with_project_locked<T>(
    config_path: &Path,
    f: impl FnOnce() -> Result<T, ConfigError>,
) -> Result<T, ConfigError> {
    let _lock = lock_open(config_path)?;
    f()
}

/// How long a writer keeps waiting for a contended project write lock before
/// reporting the acquire as failed. A held lock is normally released in
/// milliseconds; anything longer is a stuck peer, and a bounded wait keeps the
/// daemon's `send stop` from hanging on it.
const LOCK_WAIT: Duration = Duration::from_secs(5);

/// Poll interval while waiting for a contended project write lock.
const LOCK_RETRY: Duration = Duration::from_millis(10);

/// Returns an exclusive `flock`-held handle on `<config>.lock` (a sibling of
/// `project.json`, so the lock survives the doc's rename-on-save). The
/// advisory lock serializes every writer of the document: a second writer
/// polls here for at most [`LOCK_WAIT`] until the first drops its handle, then
/// fails with an error so a stuck holder can never hang its peers.
fn lock_open(config_path: &Path) -> Result<LockGuard, ConfigError> {
    lock_open_bounded(config_path, LOCK_WAIT)
}

/// [`lock_open`] with an explicit wait budget, so tests can exercise the
/// timeout without waiting out the full default.
fn lock_open_bounded(config_path: &Path, budget: Duration) -> Result<LockGuard, ConfigError> {
    let lock_path = lock_path_for(config_path);
    let file = rustix::fs::open(
        &lock_path,
        rustix::fs::OFlags::CREATE | rustix::fs::OFlags::RDWR | rustix::fs::OFlags::CLOEXEC,
        rustix::fs::Mode::from(0o644),
    )
    .map_err(|e| ConfigError::Io(format!("lock {lock_path:?}: {e}")))?;
    let deadline = Instant::now() + budget;
    loop {
        match flock(&file, FlockOperation::NonBlockingLockExclusive) {
            Ok(()) => return Ok(LockGuard(file)),
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                if Instant::now() >= deadline {
                    return Err(ConfigError::Io(format!(
                        "lock {lock_path:?}: timed out waiting for the project write lock"
                    )));
                }
            }
            Err(e) => return Err(ConfigError::Io(format!("lock {lock_path:?}: {e}"))),
        }
        std::thread::sleep(LOCK_RETRY);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    fn tmp_project(label: &str, text: &str) -> (std::path::PathBuf, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!("carma_src_{label}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("project.json");
        std::fs::write(&path, text).unwrap();
        (dir, path)
    }

    #[test]
    fn append_take_source_adds_an_import_shaped_entry() {
        let (_dir, path) = tmp_project("append", r#"{"sources": [], "tracks": []}"#);
        let src = TakeSource {
            path: "media/take_1.wav".into(),
            sample_rate: 48000,
            channels: 2,
            frames: 4667648,
        };
        let (id, index) = append_take_source(&path, "take_1", &src).unwrap();
        assert_eq!(id, "take_1");
        assert_eq!(index, 0);
        let cfg = FileConfig::open(&path).unwrap();
        let sources = cfg.get("sources").and_then(Value::as_array).unwrap();
        assert_eq!(sources.len(), 1);
        assert_eq!(sources[0]["id"], "take_1");
        assert_eq!(sources[0]["path"], "media/take_1.wav");
        assert_eq!(sources[0]["sample_rate"], 48000);
        assert_eq!(sources[0]["channels"], 2);
        assert_eq!(sources[0]["frames"], 4667648);
        std::fs::remove_dir_all(&_dir).ok();
    }

    #[test]
    fn append_take_source_dedups_the_base_id() {
        let (_dir, path) = tmp_project(
            "dedup",
            r#"{"sources": [{"id": "take_1", "path": "media/a.wav"}]}"#,
        );
        let src = TakeSource {
            path: "media/take_2.wav".into(),
            sample_rate: 48000,
            channels: 2,
            frames: 1,
        };
        let (id, index) = append_take_source(&path, "take_1", &src).unwrap();
        assert_eq!(id, "take_1-1");
        assert_eq!(index, 1);
        let cfg = FileConfig::open(&path).unwrap();
        let sources = cfg.get("sources").and_then(Value::as_array).unwrap();
        assert_eq!(sources.len(), 2);
        let ids: HashSet<String> = sources
            .iter()
            .map(|s| s["id"].as_str().unwrap().to_string())
            .collect();
        assert!(ids.contains("take_1") && ids.contains("take_1-1"));
        std::fs::remove_dir_all(&_dir).ok();
    }

    #[test]
    fn with_project_lock_serializes_append_and_keeps_source_ids_distinct() {
        let (_dir, path) = tmp_project("serialize", r#"{"sources": []}"#);
        // Two sequential appends under the same lock each see the other's write.
        let src = TakeSource {
            path: "media/take_a.wav".into(),
            sample_rate: 48000,
            channels: 2,
            frames: 10,
        };
        append_take_source(&path, "take_a", &src).unwrap();
        append_take_source(&path, "take_a", &src).unwrap();
        let cfg = FileConfig::open(&path).unwrap();
        let sources = cfg.get("sources").and_then(Value::as_array).unwrap();
        assert_eq!(sources.len(), 2);
        assert_eq!(sources[0]["id"], "take_a");
        assert_eq!(sources[1]["id"], "take_a-1");
        std::fs::remove_dir_all(&_dir).ok();
    }

    #[test]
    fn lock_open_fails_bounded_while_another_writer_holds_the_lock() {
        let (_dir, path) = tmp_project("lockwait", r#"{"sources": []}"#);
        // A second open file description in the same process contends like an
        // independent writer: flock locks are per open-file-description.
        let lock_path = lock_path_for(&path);
        let holder = rustix::fs::open(
            &lock_path,
            rustix::fs::OFlags::CREATE | rustix::fs::OFlags::RDWR | rustix::fs::OFlags::CLOEXEC,
            rustix::fs::Mode::from(0o644),
        )
        .unwrap();
        rustix::fs::flock(&holder, FlockOperation::LockExclusive).unwrap();
        let err = lock_open_bounded(&path, Duration::from_millis(150)).unwrap_err();
        assert!(
            err.to_string().contains("timed out"),
            "contended lock must fail bounded, got {err}"
        );
        rustix::fs::flock(&holder, FlockOperation::Unlock).unwrap();
        drop(holder);
        // Once the contender releases, the same acquire succeeds.
        let guard = lock_open(&path).unwrap();
        drop(guard);
        std::fs::remove_dir_all(&_dir).ok();
    }

    #[test]
    fn set_value_still_writes_with_the_lock_and_no_daemon() {
        let (_dir, path) = tmp_project("setval", r#"{"name":"x"}"#);
        crate::set_value(&path, "tempo[0].bpm", "120").unwrap();
        let cfg = FileConfig::open(&path).unwrap();
        assert_eq!(cfg.get("tempo[0].bpm"), Some(&Value::from(120)));
        std::fs::remove_dir_all(&_dir).ok();
    }

    #[test]
    fn append_midi_track_writes_a_playable_track_on_the_first_bus() {
        let (_dir, path) = tmp_project(
            "midtrack",
            r#"{"buses": [
              { "id": "bus-master", "name": "Master", "channel": { "output": { "port": "out-1" } } }
            ], "tracks": []}"#,
        );
        let (id, index) = append_midi_track(&path, None).unwrap();
        assert_eq!(index, 0);
        let cfg = FileConfig::open(&path).unwrap();
        let tracks = cfg.get("tracks").and_then(Value::as_array).unwrap();
        assert_eq!(tracks.len(), 1);
        assert_eq!(tracks[0]["id"], id);
        assert_eq!(tracks[0]["type"], "midi");
        assert_eq!(tracks[0]["name"], "Midi Track");
        assert_eq!(tracks[0]["channel"]["output"]["bus"], "bus-master");
        assert_eq!(tracks[0]["channel"]["gain"]["value"], 1.0);
        // The appended track reads back as a midi track with no clips.
        let read = cfg.tracks();
        assert_eq!(read[0].id.as_deref(), Some(id.as_str()));
        assert_eq!(read[0].kind, crate::tracks::TrackKind::Midi);
        assert!(read[0].midi_clips.is_empty());
        std::fs::remove_dir_all(&_dir).ok();
    }

    #[test]
    fn append_audio_track_writes_a_playable_track_with_an_optional_source_clip() {
        let (_dir, path) = tmp_project(
            "audtrack",
            r#"{
  "sample_rate": 48000,
  "ticks_per_second": 282240000,
  "sources": [ { "id": "src-1", "path": "media/take_1.wav", "frames": 48000 } ],
  "buses": [
    { "id": "bus-master", "name": "Master", "channel": { "output": { "port": "out-1" } } }
  ],
  "tracks": []
}"#,
        );
        // Empty track on the first bus: no clips.
        let (id, index) = append_audio_track(&path, None, None).unwrap();
        assert_eq!(index, 0);
        let cfg = FileConfig::open(&path).unwrap();
        let tracks = cfg.get("tracks").and_then(Value::as_array).unwrap();
        assert_eq!(tracks.len(), 1);
        assert_eq!(tracks[0]["id"], id);
        assert_eq!(tracks[0]["type"], "audio");
        assert_eq!(tracks[0]["name"], "Audio Track");
        assert_eq!(tracks[0]["channel"]["output"]["bus"], "bus-master");
        assert_eq!(tracks[0]["channel"]["gain"]["value"], 1.0);
        assert_eq!(tracks[0]["clips"], json!([]));
        assert_eq!(cfg.tracks()[0].kind, crate::tracks::TrackKind::Audio);

        // With --source: one clip at position 0 whose length is the source's
        // full frames (48000 frames -> 282240000 ticks), so the take the
        // source came from plays back immediately.
        let (id2, index2) = append_audio_track(&path, None, Some("src-1")).unwrap();
        assert_eq!(index2, 1);
        let cfg = FileConfig::open(&path).unwrap();
        let clips = &cfg.tracks()[1].clips;
        assert_eq!(clips.len(), 1, "one clip is scaffolded with the source");
        assert_eq!(clips[0].position_ticks, 0);
        assert_eq!(clips[0].length_ticks, Some(282_240_000));
        assert_eq!(clips[0].source, "src-1");
        assert_eq!(clips[0].offset_ticks, Some(0));
        assert_eq!(cfg.tracks().len(), 2);
        assert_eq!(id2, cfg.tracks()[1].id.as_deref().unwrap());
        std::fs::remove_dir_all(_dir).ok();
    }

    #[test]
    fn append_audio_track_validates_bus_source_and_frames() {
        let (_dir, path) = tmp_project(
            "audbus",
            r#"{
  "sample_rate": 48000,
  "ticks_per_second": 282240000,
  "sources": [ { "id": "src-1", "path": "media/a.wav" }, { "id": "src-2", "path": "media/b.wav", "frames": 100 } ],
  "buses": [
    { "id": "bus-master", "channel": { "output": { "port": "out-1" } } }
  ],
  "tracks": []
}"#,
        );
        // Unknown bus, unknown source and a frameless source all fail fast;
        // no buses refuses the track entirely.
        let err = append_audio_track(&path, Some("bus-nope"), None).unwrap_err();
        assert!(err.to_string().contains("no bus with id bus-nope"), "{err}");
        let err = append_audio_track(&path, None, Some("src-nope")).unwrap_err();
        assert!(
            err.to_string().contains("no source with id src-nope"),
            "{err}"
        );
        let err = append_audio_track(&path, None, Some("src-1")).unwrap_err();
        assert!(
            err.to_string().contains("src-1 has no frames"),
            "a playable clip needs the source's length: {err}"
        );

        let (_dir2, path2) = tmp_project("audnobus", r#"{"tracks": []}"#);
        let err2 = append_audio_track(&path2, None, None).unwrap_err();
        assert!(err2.to_string().contains("no buses"), "{err2}");
        std::fs::remove_dir_all(_dir).ok();
        std::fs::remove_dir_all(_dir2).ok();
    }

    #[test]
    fn append_take_source_and_audio_clip_lands_source_and_clip_in_one_critical_section() {
        let (_dir, path) = tmp_project(
            "takeboth",
            r#"{
  "sources": [],
  "tracks": [ { "id": "trk-a", "type": "audio", "clips": [] } ]
}"#,
        );
        let src = TakeSource {
            path: "media/take_1.wav".into(),
            sample_rate: 48000,
            channels: 2,
            frames: 48000,
        };
        let (id, index, clip_key) =
            append_take_source_and_audio_clip(&path, "take_1", &src, "trk-a", 5880, 282_240_000)
                .unwrap();
        assert_eq!(id, "take_1");
        assert_eq!(index, 0);
        assert_eq!(clip_key, "tracks[0].clips[0]");
        let cfg = FileConfig::open(&path).unwrap();
        let sources = cfg.get("sources").and_then(Value::as_array).unwrap();
        assert_eq!(sources.len(), 1);
        let track = &cfg.tracks()[0];
        assert_eq!(track.clips.len(), 1);
        assert_eq!(track.clips[0].source, "take_1");
        assert_eq!(track.clips[0].position_ticks, 5880);
        assert_eq!(track.clips[0].length_ticks, Some(282_240_000));

        // A midi target refuses the whole write — neither side lands.
        let (_dir2, path2) = tmp_project(
            "takebothm",
            r#"{"sources": [], "tracks": [ { "id": "trk-m", "type": "midi", "clips": [] } ]}"#,
        );
        let err = append_take_source_and_audio_clip(&path2, "take_2", &src, "trk-m", 0, 5880)
            .unwrap_err();
        assert!(err.to_string().contains("is a midi track"), "{err}");
        let cfg = FileConfig::open(&path2).unwrap();
        assert!(cfg
            .get("sources")
            .and_then(Value::as_array)
            .unwrap()
            .is_empty());
        std::fs::remove_dir_all(&_dir).ok();
        std::fs::remove_dir_all(&_dir2).ok();
    }

    #[test]
    fn append_audio_take_clip_appends_on_the_audio_track_and_refuses_midi() {
        let (_dir, path) = tmp_project(
            "takeclip",
            r#"{
  "tracks": [
    { "id": "trk-a", "type": "audio", "clips": [] },
    { "id": "trk-m", "type": "midi", "clips": [] }
  ]
}"#,
        );
        let key = append_audio_take_clip(&path, "trk-a", "src-1", 5880, 282_240_000).unwrap();
        assert_eq!(key, "tracks[0].clips[0]");
        let cfg = FileConfig::open(&path).unwrap();
        let track = &cfg.tracks()[0];
        assert_eq!(track.clips.len(), 1);
        assert_eq!(track.clips[0].position_ticks, 5880);
        assert_eq!(track.clips[0].length_ticks, Some(282_240_000));
        assert_eq!(track.clips[0].source, "src-1");

        // A midi target and an unknown id are refused under the same lock.
        let err = append_audio_take_clip(&path, "trk-m", "src-1", 0, 5880).unwrap_err();
        assert!(err.to_string().contains("is a midi track"), "{err}");
        let err = append_audio_take_clip(&path, "trk-nope", "src-1", 0, 5880).unwrap_err();
        assert!(
            err.to_string().contains("no track with id trk-nope"),
            "{err}"
        );
        std::fs::remove_dir_all(_dir).ok();
    }

    #[test]
    fn commit_bass_takes_picks_smallest_free_index_and_cleans_up_on_failure() {
        let (_dir, path) = tmp_project(
            "bass",
            r#"{"sources":[{"id":"old","path":"media/bass/2026-12-28_take_2_bar_1_to_1.wav","kind":"bass_take","recording":"2026-12-28_take_2","name":"2026-12-28_take_2_bar_1_to_1"}]}"#,
        );
        let before = std::fs::read(&path).unwrap();
        let slices = vec![
            BassSlice {
                bar_start: 1,
                bar_end: 1,
                sample_rate: 48000,
                channels: 1,
                frames: 10,
            },
            BassSlice {
                bar_start: 2,
                bar_end: 2,
                sample_rate: 48000,
                channels: 1,
                frames: 10,
            },
        ];
        // Failure on the second write removes the first written slice and
        // leaves the project document byte-identical.
        let err = commit_bass_takes(&path, "2026-12-28", &slices, |tmp, idx| {
            std::fs::write(tmp, b"wav").map_err(|e| e.to_string())?;
            if idx == 1 {
                return Err("simulated failure".into());
            }
            Ok(())
        })
        .unwrap_err();
        assert!(err.to_string().contains("simulated failure"), "{err}");
        assert_eq!(std::fs::read(&path).unwrap(), before);
        let bass_dir = _dir.join("media/bass");
        let leftovers: Vec<_> = std::fs::read_dir(&bass_dir)
            .map(|it| it.filter_map(Result::ok).map(|e| e.file_name()).collect())
            .unwrap_or_default();
        assert!(leftovers.is_empty(), "leftovers: {leftovers:?}");

        // Success picks index 1 (2 is taken) and records the 1-based bars.
        let takes = commit_bass_takes(&path, "2026-12-28", &slices, |tmp, _| {
            std::fs::write(tmp, b"wav").map_err(|e| e.to_string())
        })
        .unwrap();
        assert_eq!(takes.len(), 2);
        assert_eq!(takes[0].recording, "2026-12-28_take_1");
        assert_eq!(takes[0].name, "2026-12-28_take_1_bar_1_to_1");
        assert_eq!(takes[1].id, "2026-12-28_take_1_bar_2_to_2");
        let cfg = FileConfig::open(&path).unwrap();
        let sources = cfg.get("sources").and_then(Value::as_array).unwrap();
        assert_eq!(sources.len(), 3);
        assert_eq!(sources[1]["kind"], "bass_take");
        assert_eq!(sources[1]["bar_start"], 1);
        assert_eq!(sources[1]["bar_end"], 1);
        assert_eq!(sources[2]["bar_start"], 2);
        assert_eq!(sources[2]["bar_end"], 2);
        assert_eq!(
            list_bass_takes(&path).unwrap().len(),
            3,
            "bass list includes all bass_take sources in order"
        );
        std::fs::remove_dir_all(&_dir).ok();
    }

    #[test]
    fn append_midi_track_validates_the_bus_id_like_ports_do() {
        let (_dir, path) = tmp_project(
            "badbus",
            r#"{"buses": [
              { "id": "bus-master", "channel": { "output": { "port": "out-1" } } }
            ], "tracks": []}"#,
        );
        let err = append_midi_track(&path, Some("bus-nope")).unwrap_err();
        assert!(err.to_string().contains("no bus with id bus-nope"), "{err}");

        // No buses at all: a track has no route to sit on, so refuse.
        let (_dir2, path2) = tmp_project("nobus", r#"{"tracks": []}"#);
        let err2 = append_midi_track(&path2, None).unwrap_err();
        assert!(err2.to_string().contains("no buses"), "{err2}");
        std::fs::remove_dir_all(&_dir).ok();
        std::fs::remove_dir_all(&_dir2).ok();
    }
}

static SLICE_TMP_SEQ: AtomicU64 = AtomicU64::new(0);

/// One slice to commit as a project-local bass take: its 1-based inclusive bar
/// range and the WAV metadata written alongside it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BassSlice {
    pub bar_start: u64,
    pub bar_end: u64,
    pub sample_rate: u64,
    pub channels: u64,
    pub frames: u64,
}

/// One committed bass-take `sources[]` entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BassTake {
    pub id: String,
    pub path: String,
    pub sample_rate: u64,
    pub channels: u64,
    pub frames: u64,
    pub name: String,
    pub recording: String,
    pub bar_start: u64,
    pub bar_end: u64,
}

impl BassTake {
    pub fn to_value(&self) -> Value {
        json!({
            "id": self.id,
            "path": self.path,
            "sample_rate": self.sample_rate,
            "channels": self.channels,
            "frames": self.frames,
            "kind": "bass_take",
            "name": self.name,
            "recording": self.recording,
            "bar_start": self.bar_start,
            "bar_end": self.bar_end,
        })
    }
}

/// Lists every project-local `sources[]` entry in document order.
pub fn list_project_sources(config_path: &Path) -> Result<Vec<Value>, ConfigError> {
    let config = FileConfig::open(config_path)?;
    match config.get("sources") {
        None => Ok(Vec::new()),
        Some(Value::Array(arr)) => Ok(arr.clone()),
        Some(_) => Err(ConfigError::InvalidJson("sources is not an array".into())),
    }
}

/// Reads one project-local `sources[]` entry by id.
pub fn get_project_source(config_path: &Path, id: &str) -> Result<Value, ConfigError> {
    let sources = list_project_sources(config_path)?;
    sources
        .into_iter()
        .find(|source| source.get("id").and_then(Value::as_str) == Some(id))
        .ok_or_else(|| ConfigError::InvalidJson(format!("unknown project source: {id}")))
}

/// Removes one project-local `sources[]` entry by id, returning the entry.
pub fn remove_project_source(config_path: &Path, id: &str) -> Result<Value, ConfigError> {
    with_project_lock(config_path, |config| {
        let mut sources = config.get("sources").cloned().unwrap_or_else(|| json!([]));
        let arr = sources
            .as_array_mut()
            .ok_or_else(|| ConfigError::InvalidJson("sources is not an array".into()))?;
        let index = arr
            .iter()
            .position(|source| source.get("id").and_then(Value::as_str) == Some(id))
            .ok_or_else(|| ConfigError::InvalidJson(format!("unknown project source: {id}")))?;
        let removed = arr.remove(index);
        config.set("sources", sources)?;
        Ok(removed)
    })
}

/// Lists project-local bass-take sources in document order.
pub fn list_bass_takes(config_path: &Path) -> Result<Vec<Value>, ConfigError> {
    let config = FileConfig::open(config_path)?;
    match config.get("sources") {
        None => Ok(Vec::new()),
        Some(Value::Array(arr)) => Ok(arr
            .iter()
            .filter(|s| s.get("kind").and_then(Value::as_str) == Some("bass_take"))
            .cloned()
            .collect()),
        Some(_) => Err(ConfigError::InvalidJson("sources is not an array".into())),
    }
}

/// Writes every slice through `write_temp` (temp path + slice index), syncs and
/// renames each into `<project>/media/bass/`, registers all slices in
/// `sources[]` and saves the project under one lock. Naming uses the UTC
/// `date`, the smallest positive take index unused by existing bass takes for
/// that date, and 1-based inclusive bar ranges. Any failure removes all new
/// slice files and leaves the document/input untouched.
pub fn commit_bass_takes<F>(
    config_path: &Path,
    date: &str,
    slices: &[BassSlice],
    mut write_temp: F,
) -> Result<Vec<BassTake>, ConfigError>
where
    F: FnMut(&Path, usize) -> Result<(), String>,
{
    if slices.is_empty() {
        return Err(ConfigError::InvalidJson(
            "split produced no slices: input has no frames".into(),
        ));
    }
    let _lock = lock_open(config_path)?;
    let mut config = FileConfig::open(config_path)?;
    let project_dir = config_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));

    let mut sources = config.get("sources").cloned().unwrap_or_else(|| json!([]));
    let existing = sources
        .as_array()
        .ok_or_else(|| ConfigError::InvalidJson("sources is not an array".into()))?;

    let prefix = format!("{date}_take_");
    let mut used_indices: std::collections::HashSet<u64> = std::collections::HashSet::new();
    let mut known_ids: std::collections::HashSet<String> = std::collections::HashSet::new();
    for entry in existing.iter() {
        if let Some(id) = entry.get("id").and_then(Value::as_str) {
            known_ids.insert(id.to_string());
        }
        if entry.get("kind").and_then(Value::as_str) != Some("bass_take") {
            continue;
        }
        if let Some(recording) = entry.get("recording").and_then(Value::as_str) {
            if let Some(rest) = recording.strip_prefix(&prefix) {
                if let Ok(n) = rest.parse::<u64>() {
                    if n > 0 {
                        used_indices.insert(n);
                    }
                }
            }
        }
    }
    let mut index = 1u64;
    while used_indices.contains(&index) {
        index += 1;
    }
    let recording = format!("{date}_take_{index}");

    let dir = project_dir.join("media").join("bass");
    std::fs::create_dir_all(&dir)
        .map_err(|e| ConfigError::Io(format!("create {}: {e}", dir.display())))?;

    let mut created: Vec<PathBuf> = Vec::new();
    let mut entries: Vec<BassTake> = Vec::with_capacity(slices.len());

    let result: Result<(), ConfigError> = (|| {
        for (i, slice) in slices.iter().enumerate() {
            let name = format!("{recording}_bar_{}_to_{}", slice.bar_start, slice.bar_end);
            let id = dedup_id(&name, |candidate| known_ids.contains(candidate));
            known_ids.insert(id.clone());
            let rel_path = format!("media/bass/{name}.wav");
            let final_path = dir.join(format!("{name}.wav"));
            if final_path.exists() {
                return Err(ConfigError::Io(format!(
                    "slice target {} already exists",
                    final_path.display()
                )));
            }
            let seq = SLICE_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
            let tmp = dir.join(format!(".{name}.tmp.{}.{seq}", std::process::id()));
            if let Err(e) = write_temp(&tmp, i) {
                let _ = std::fs::remove_file(&tmp);
                return Err(ConfigError::Io(format!("write slice {name}: {e}")));
            }
            let synced = std::fs::File::open(&tmp).and_then(|f| f.sync_all());
            if let Err(e) = synced {
                let _ = std::fs::remove_file(&tmp);
                return Err(ConfigError::Io(format!("sync slice {name}: {e}")));
            }
            if final_path.exists() {
                let _ = std::fs::remove_file(&tmp);
                return Err(ConfigError::Io(format!(
                    "slice target {} already exists",
                    final_path.display()
                )));
            }
            if let Err(e) = std::fs::rename(&tmp, &final_path) {
                let _ = std::fs::remove_file(&tmp);
                return Err(ConfigError::Io(format!("rename slice {name}: {e}")));
            }
            created.push(final_path);
            entries.push(BassTake {
                id,
                path: rel_path,
                sample_rate: slice.sample_rate,
                channels: slice.channels,
                frames: slice.frames,
                name,
                recording: recording.clone(),
                bar_start: slice.bar_start,
                bar_end: slice.bar_end,
            });
        }

        for entry in &entries {
            sources
                .as_array_mut()
                .expect("sources array checked above")
                .push(entry.to_value());
        }
        config.set("sources", sources.clone())?;
        config.save()?;
        Ok(())
    })();

    if let Err(e) = result {
        for path in &created {
            let _ = std::fs::remove_file(path);
        }
        return Err(e);
    }
    Ok(entries)
}

/// The sidecar lock file path for a document: `<dir>/.<name>.lock`.
fn lock_path_for(config_path: &Path) -> PathBuf {
    let name = config_path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("project.json");
    config_path.with_file_name(format!(".{name}.lock"))
}

/// Owns the open, flock-held sidecar file; dropping it closes the fd and
/// releases the lock.
#[derive(Debug)]
struct LockGuard(rustix::fd::OwnedFd);

impl Drop for LockGuard {
    fn drop(&mut self) {
        let _ = flock(&self.0, FlockOperation::Unlock);
    }
}

/// One `sources[]` entry appended by the daemon at take-finalize: the id is
/// derived to be unique against the document's existing `sources[]` ids.
#[derive(Debug, Clone)]
pub struct TakeSource {
    pub path: String,
    pub sample_rate: u64,
    pub channels: u64,
    pub frames: u64,
}

/// Serialized source write-back used by the daemon at take-finalize: under the
/// project lock, appends one `sources[]` entry referencing the recorded WAV.
/// Returns the appended entry's id. `base_id` is the slugified take file stem;
/// a collision against existing ids gets a `-1`, `-2`, … suffix, the same
/// numbering `import` uses.
pub fn append_take_source(
    config_path: &Path,
    base_id: &str,
    source: &TakeSource,
) -> Result<(String, usize), ConfigError> {
    with_project_lock(config_path, |config| {
        append_source_entry(config, base_id, source)
    })
}

/// Appends one `{id, audio}` library reference to `sources[]` under the
/// project lock, deduping the local source id against existing ids.
pub fn append_audio_source(
    config_path: &Path,
    base_id: &str,
    audio_id: &str,
) -> Result<(String, usize), ConfigError> {
    with_project_lock(config_path, |config| {
        append_audio_source_entry(config, base_id, audio_id)
    })
}

fn append_audio_source_entry(
    config: &mut FileConfig,
    base_id: &str,
    audio_id: &str,
) -> Result<(String, usize), ConfigError> {
    let mut sources = config.get("sources").cloned().unwrap_or_else(|| json!([]));
    let arr = sources
        .as_array_mut()
        .ok_or_else(|| ConfigError::InvalidJson("sources is not an array".into()))?;
    let taken: Vec<String> = arr
        .iter()
        .filter_map(|s| s.get("id").and_then(Value::as_str).map(str::to_string))
        .collect();
    let id = dedup_id(&slugify(base_id), |c| taken.iter().any(|t| t == c));
    let index = arr.len();
    arr.push(json!({ "id": id, "audio": audio_id }));
    config.set("sources", sources)?;
    Ok((id, index))
}

/// Appends a library source reference and its audio clip in one project-lock
/// critical section for record-into-track takes.
pub fn append_audio_source_and_clip(
    config_path: &Path,
    base_id: &str,
    audio_id: &str,
    track_id: &str,
    position_ticks: u64,
    length_ticks: u64,
) -> Result<(String, usize, String), ConfigError> {
    with_project_lock(config_path, |config| {
        let (source_id, source_index) = append_audio_source_entry(config, base_id, audio_id)?;
        let clip_key =
            append_audio_clip_to_track(config, track_id, &source_id, position_ticks, length_ticks)?;
        Ok((source_id, source_index, clip_key))
    })
}

/// Appends the `sources[]` entry for `source` (deduped against the document's
/// existing ids) and returns `(id, index)`. Must be called under the shared
/// project lock: it is the payload of [`append_take_source`] and the first
/// half of [`append_take_source_and_audio_clip`]'s single critical section.
fn append_source_entry(
    config: &mut FileConfig,
    base_id: &str,
    source: &TakeSource,
) -> Result<(String, usize), ConfigError> {
    let mut sources = config.get("sources").cloned().unwrap_or_else(|| json!([]));
    let arr = sources
        .as_array_mut()
        .ok_or_else(|| ConfigError::InvalidJson("sources is not an array".into()))?;
    let taken: Vec<String> = arr
        .iter()
        .filter_map(|s| s.get("id").and_then(Value::as_str).map(str::to_string))
        .collect();
    let id = dedup_id(&slugify(base_id), |c| taken.iter().any(|t| t == c));
    let index = arr.len();
    arr.push(json!({
        "id": id,
        "path": source.path,
        "sample_rate": source.sample_rate,
        "channels": source.channels,
        "frames": source.frames,
    }));
    config.set("sources", sources)?;
    Ok((id, index))
}

/// The take-save writer for a take that recorded into an audio track (`send
/// record --track <audio-id>`): under ONE project-lock critical section it
/// appends the take's `sources[]` entry and then the clip referencing it, so
/// a concurrent document write can never split the pair — the take's WAV and
/// its clip land or are lost together, never one without the other. Returns
/// `(source_id, source_index, clip_key)` so the daemon can announce both
/// `config` events (the source append and the `tracks[<idx>].clips[<n>]`
/// append). Errors exactly as either writer does.
pub fn append_take_source_and_audio_clip(
    config_path: &Path,
    base_id: &str,
    source: &TakeSource,
    track_id: &str,
    position_ticks: u64,
    length_ticks: u64,
) -> Result<(String, usize, String), ConfigError> {
    with_project_lock(config_path, |config| {
        let (source_id, source_index) = append_source_entry(config, base_id, source)?;
        let clip_key =
            append_audio_clip_to_track(config, track_id, &source_id, position_ticks, length_ticks)?;
        Ok((source_id, source_index, clip_key))
    })
}

/// Appends an empty `"type": "midi"` track to a project: the track's
/// `channel.output.bus` points at `output_bus` when named, else the document's
/// first bus. An explicitly named bus must exist (fail-fast like the port and
/// automation-target checks) and a project without any bus errors — a track
/// always needs a route to sit on. Returns the generated track id and its
/// index in `tracks[]` so the caller can announce a `config` notify for the
/// live-replan key. Under the shared project lock like every document writer.
pub fn append_midi_track(
    config_path: &Path,
    output_bus: Option<&str>,
) -> Result<(String, usize), ConfigError> {
    with_project_lock(config_path, |config| {
        let buses = config
            .get("buses")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let bus_id = match output_bus {
            Some(id) => buses
                .iter()
                .find(|b| b.get("id").and_then(Value::as_str) == Some(id))
                .map(|_| id.to_string())
                .ok_or_else(|| ConfigError::InvalidJson(format!("no bus with id {id}")))?,
            None => buses
                .first()
                .and_then(|b| b.get("id").and_then(Value::as_str).map(str::to_string))
                .ok_or_else(|| {
                    ConfigError::InvalidJson(
                        "project has no buses; create one before adding a midi track".into(),
                    )
                })?,
        };
        let id = uuid::Uuid::new_v4().simple().to_string();
        let mut tracks = config.get("tracks").cloned().unwrap_or_else(|| json!([]));
        let arr = tracks
            .as_array_mut()
            .ok_or_else(|| ConfigError::InvalidJson("tracks is not an array".into()))?;
        arr.push(json!({
            "id": id,
            "name": "Midi Track",
            "type": "midi",
            "channel": {
                "gain": { "value": 1.0 },
                "pan": { "value": 0.0 },
                "mute": { "value": false },
                "output": { "bus": bus_id }
            },
            "clips": []
        }));
        let index = arr.len() - 1;
        config.set("tracks", tracks)?;
        Ok((id, index))
    })
}

/// Appends an empty `"type": "audio"` track to a project, the audio twin
/// of [`append_midi_track`]: `channel.output.bus` points at `output_bus` when
/// named, else the document's first bus (an explicitly named bus must exist
/// and a project without any bus errors — a track always needs a route). With
/// `source_id`, the track is scaffolded with one playable clip at audio-tick
/// position 0 referencing the source: its `length` is the source's full
/// recorded length (from the source's `frames` field), so the take a
/// `carma create audio-track --source` follows becomes playable immediately.
/// A source that does not exist, or whose entry has no `frames`, is refused
/// before anything is written. Returns the generated track id and its index
/// in `tracks[]` so the caller can announce a `config` notify. Under the
/// shared project lock like every document writer.
pub fn append_audio_track(
    config_path: &Path,
    output_bus: Option<&str>,
    source_id: Option<&str>,
) -> Result<(String, usize), ConfigError> {
    with_project_lock(config_path, |config| {
        let buses = config
            .get("buses")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let bus_id = match output_bus {
            Some(id) => buses
                .iter()
                .find(|b| b.get("id").and_then(Value::as_str) == Some(id))
                .map(|_| id.to_string())
                .ok_or_else(|| ConfigError::InvalidJson(format!("no bus with id {id}")))?,
            None => buses
                .first()
                .and_then(|b| b.get("id").and_then(Value::as_str).map(str::to_string))
                .ok_or_else(|| {
                    ConfigError::InvalidJson(
                        "project has no buses; create one before adding an audio track".into(),
                    )
                })?,
        };
        let clips = match source_id {
            Some(src) => {
                let sources = config
                    .get("sources")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default();
                let entry = sources
                    .iter()
                    .find(|s| s.get("id").and_then(Value::as_str) == Some(src))
                    .ok_or_else(|| ConfigError::InvalidJson(format!("no source with id {src}")))?;
                let frames = match entry.get("frames").and_then(Value::as_u64) {
                    Some(frames) => frames,
                    None => {
                        let audio_id =
                            entry.get("audio").and_then(Value::as_str).ok_or_else(|| {
                                ConfigError::InvalidJson(format!(
                                    "source {src} has no frames; a playable clip needs its length"
                                ))
                            })?;
                        crate::library::get_audio(audio_id)
                            .map_err(|e| ConfigError::InvalidJson(e.to_string()))?
                            .frames
                    }
                };
                // The source already lives on the 48 kHz timeline (both writers
                // — import and take source registration — store 48k), so its
                // length converts under the document's own tick grid.
                let length_ticks = config
                    .frame_to_tick(frames)
                    .map_err(ConfigError::InvalidJson)?;
                vec![json!({
                    "id": uuid::Uuid::new_v4().simple().to_string(),
                    "position": { "audio": 0 },
                    "length": { "audio": length_ticks },
                    "content": { "type": "audio", "source": src, "offset": 0 },
                })]
            }
            None => Vec::new(),
        };
        let id = uuid::Uuid::new_v4().simple().to_string();
        let mut tracks = config.get("tracks").cloned().unwrap_or_else(|| json!([]));
        let arr = tracks
            .as_array_mut()
            .ok_or_else(|| ConfigError::InvalidJson("tracks is not an array".into()))?;
        arr.push(json!({
            "id": id,
            "name": "Audio Track",
            "type": "audio",
            "channel": {
                "gain": { "value": 1.0 },
                "pan": { "value": 0.0 },
                "mute": { "value": false },
                "output": { "bus": bus_id }
            },
            "clips": clips,
        }));
        let index = arr.len() - 1;
        config.set("tracks", tracks)?;
        Ok((id, index))
    })
}

/// Appends the finalized audio take's clip to its target track, the take-save
/// twin of [`merge_midi_take`] for audio: the take's WAV is registered as a
/// `sources[]` entry first, then this appends one clip on the target track
/// referencing it at `position_ticks` with `length_ticks` (the recorded frame
/// span converted to the document's tick grid). The target must be a track the
/// reader treats as audio (an explicit `"type": "audio"`, or no type at
/// all); a midi track or an unknown id is an error under the shared project
/// lock. Returns the changed key `tracks[<idx>].clips[<n>]` so the daemon can
/// announce the append with a staged `config` event.
pub fn append_audio_take_clip(
    config_path: &Path,
    track_id: &str,
    source_id: &str,
    position_ticks: u64,
    length_ticks: u64,
) -> Result<String, ConfigError> {
    with_project_lock(config_path, |config| {
        append_audio_clip_to_track(config, track_id, source_id, position_ticks, length_ticks)
    })
}

/// Appends one clip to the named audio track under the shared project lock
/// and returns the changed key `tracks[<idx>].clips[<n>]`. Refuses a midi
/// target (a notes-only take owns it) and an unknown id. Shared by
/// [`append_audio_take_clip`] and, nested inside its single critical section,
/// [`append_take_source_and_audio_clip`].
fn append_audio_clip_to_track(
    config: &mut FileConfig,
    track_id: &str,
    source_id: &str,
    position_ticks: u64,
    length_ticks: u64,
) -> Result<String, ConfigError> {
    let mut tracks = config.get("tracks").cloned().unwrap_or_else(|| json!([]));
    let arr = tracks
        .as_array_mut()
        .ok_or_else(|| ConfigError::InvalidJson("tracks is not an array".into()))?;
    let idx = arr
        .iter()
        .position(|t| t.get("id").and_then(Value::as_str) == Some(track_id))
        .ok_or_else(|| ConfigError::InvalidJson(format!("no track with id {track_id}")))?;
    if arr[idx].get("type").and_then(Value::as_str) == Some("midi") {
        return Err(ConfigError::InvalidJson(format!(
            "track {track_id} is a midi track; an audio take targets an audio track"
        )));
    }
    let clips = arr[idx]
        .get_mut("clips")
        .and_then(Value::as_array_mut)
        .ok_or_else(|| {
            ConfigError::InvalidJson(format!("track {track_id} has no clips array to append to"))
        })?;
    let n = clips.len();
    clips.push(json!({
        "id": uuid::Uuid::new_v4().simple().to_string(),
        "position": { "audio": position_ticks },
        "length": { "audio": length_ticks },
        "content": { "type": "audio", "source": source_id, "offset": 0 },
    }));
    config.set("tracks", tracks)?;
    Ok(format!("tracks[{idx}].clips[{n}]"))
}

/// The first id free of collision against `is_taken`: `base` itself, else
/// `base-1`, `base-2`, … — the same `-1`/`-2` convention `import` uses, so
/// both writers of `sources[]` number their dedups identically.
pub fn dedup_id(base: &str, is_taken: impl Fn(&str) -> bool) -> String {
    if !is_taken(base) {
        return base.to_string();
    }
    let mut n = 1u32;
    loop {
        let candidate = format!("{base}-{n}");
        if !is_taken(&candidate) {
            return candidate;
        }
        n += 1;
    }
}
