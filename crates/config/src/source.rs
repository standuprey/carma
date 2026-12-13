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
/// `set_value`'s validate-then-write order.
pub fn with_project_lock<T>(
    config_path: &Path,
    f: impl FnOnce(&mut FileConfig) -> Result<T, ConfigError>,
) -> Result<T, ConfigError> {
    let _lock = lock_open(config_path)?;
    let mut config = FileConfig::open(config_path)?;
    let out = f(&mut config)?;
    config.save()?;
    Ok(out)
}

/// Returns an exclusive `flock`-held handle on `<config>.lock` (a sibling of
/// `project.json`, so the lock survives the doc's rename-on-save). The
/// advisory lock serializes every writer of the document: a second writer
/// blocks here until the first drops its handle.
fn lock_open(config_path: &Path) -> Result<LockGuard, ConfigError> {
    let lock_path = lock_path_for(config_path);
    let file = rustix::fs::open(
        &lock_path,
        rustix::fs::OFlags::CREATE | rustix::fs::OFlags::RDWR | rustix::fs::OFlags::CLOEXEC,
        rustix::fs::Mode::from(0o644),
    )
    .map_err(|e| ConfigError::Io(format!("lock {lock_path:?}: {e}")))?;
    flock(&file, FlockOperation::LockExclusive)
        .map_err(|e| ConfigError::Io(format!("lock {lock_path:?}: {e}")))?;
    // Drop closes `file`, which releases the flock.
    Ok(LockGuard(file))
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
        assert_eq!(id, "take_1-2");
        assert_eq!(index, 1);
        let cfg = FileConfig::open(&path).unwrap();
        let sources = cfg.get("sources").and_then(Value::as_array).unwrap();
        assert_eq!(sources.len(), 2);
        let ids: HashSet<String> = sources
            .iter()
            .map(|s| s["id"].as_str().unwrap().to_string())
            .collect();
        assert!(ids.contains("take_1") && ids.contains("take_1-2"));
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
        assert_eq!(sources[1]["id"], "take_a-2");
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
/// a collision against existing ids gets a `-2`, `-3` … suffix.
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
        let mut id = slugify(base_id);
        let mut n = 2;
        while arr
            .iter()
            .any(|s| s.get("id").and_then(Value::as_str) == Some(id.as_str()))
        {
            id = format!("{id}-{n}");
            n += 1;
        }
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
