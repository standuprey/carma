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
