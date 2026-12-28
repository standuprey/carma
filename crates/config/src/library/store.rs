//! Locked, atomic catalog storage shared by the global library collections:
//! a missing file reads as an empty collection, each write holds a sidecar
//! `flock` and replaces the file through a synced temp-file rename.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use interfaces::ConfigError;
use rustix::fs::{flock, FlockOperation};
use serde_json::{json, Value};

const LOCK_WAIT: Duration = Duration::from_secs(5);
const LOCK_RETRY: Duration = Duration::from_millis(10);
static TMP_SEQ: AtomicU64 = AtomicU64::new(0);

pub(super) struct LockGuard(rustix::fd::OwnedFd);

impl Drop for LockGuard {
    fn drop(&mut self) {
        let _ = flock(&self.0, FlockOperation::Unlock);
    }
}

fn lock_path_for(path: &Path) -> PathBuf {
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("catalog.json");
    path.with_file_name(format!(".{name}.lock"))
}

pub(super) fn lock_open(path: &Path) -> Result<LockGuard, ConfigError> {
    let dir = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    std::fs::create_dir_all(dir)
        .map_err(|e| ConfigError::Io(format!("create catalog dir {}: {e}", dir.display())))?;
    let lock_path = lock_path_for(path);
    let file = rustix::fs::open(
        &lock_path,
        rustix::fs::OFlags::CREATE | rustix::fs::OFlags::RDWR | rustix::fs::OFlags::CLOEXEC,
        rustix::fs::Mode::from(0o644),
    )
    .map_err(|e| ConfigError::Io(format!("lock {}: {e}", lock_path.display())))?;
    let deadline = Instant::now() + LOCK_WAIT;
    loop {
        match flock(&file, FlockOperation::NonBlockingLockExclusive) {
            Ok(()) => return Ok(LockGuard(file)),
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                if Instant::now() >= deadline {
                    return Err(ConfigError::Io(format!(
                        "lock {}: timed out waiting for catalog write lock",
                        lock_path.display()
                    )));
                }
            }
            Err(e) => {
                return Err(ConfigError::Io(format!(
                    "lock {}: {e}",
                    lock_path.display()
                )))
            }
        }
        std::thread::sleep(LOCK_RETRY);
    }
}

/// Reads the collection array from `path`; a missing file is empty. Any
/// malformed shape errors naming the collection.
pub(super) fn read_entries(path: &Path, collection: &str) -> Result<Vec<Value>, ConfigError> {
    match std::fs::read_to_string(path) {
        Ok(text) => {
            let root: Value = serde_json::from_str(&text).map_err(|e| {
                ConfigError::InvalidJson(format!("{collection}: invalid catalog JSON: {e}"))
            })?;
            let object = root.as_object().ok_or_else(|| {
                ConfigError::InvalidJson(format!("{collection}: catalog must be an object"))
            })?;
            let arr = object
                .get(collection)
                .and_then(Value::as_array)
                .ok_or_else(|| {
                    ConfigError::InvalidJson(format!(
                        "{collection}: catalog must contain a `{collection}` array"
                    ))
                })?;
            Ok(arr.clone())
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(ConfigError::Io(format!(
            "read catalog {}: {e}",
            path.display()
        ))),
    }
}

pub(super) fn write_entries(
    path: &Path,
    collection: &str,
    entries: &[Value],
) -> Result<(), ConfigError> {
    let text = serde_json::to_string_pretty(&json!({ collection: entries }))
        .map_err(|e| ConfigError::InvalidJson(format!("{collection}: serialize catalog: {e}")))?;
    let dir = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    std::fs::create_dir_all(dir)
        .map_err(|e| ConfigError::Io(format!("create catalog dir {}: {e}", dir.display())))?;
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("catalog.json");
    let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp = dir.join(format!(".{name}.tmp.{}.{seq}", std::process::id()));
    let written = (|| -> std::io::Result<()> {
        let mut file = std::fs::File::create(&tmp)?;
        file.write_all(text.as_bytes())?;
        file.write_all(b"\n")?;
        file.sync_all()?;
        Ok(())
    })();
    if let Err(e) = written {
        let _ = std::fs::remove_file(&tmp);
        return Err(ConfigError::Io(format!("write catalog temp: {e}")));
    }
    if let Err(e) = std::fs::rename(&tmp, path) {
        let _ = std::fs::remove_file(&tmp);
        return Err(ConfigError::Io(format!(
            "replace catalog {}: {e}",
            path.display()
        )));
    }
    Ok(())
}

pub(super) fn entry_err(collection: &str, idx: usize, reason: &str) -> ConfigError {
    ConfigError::InvalidJson(format!("{collection}[{idx}]: {reason}"))
}

pub(super) fn check_id(collection: &str, idx: usize, id: &str) -> Result<(), ConfigError> {
    if id.is_empty() || id.chars().any(char::is_whitespace) {
        return Err(entry_err(
            collection,
            idx,
            "id must be a non-empty string without whitespace",
        ));
    }
    Ok(())
}

pub(super) fn check_name(collection: &str, idx: usize, name: &str) -> Result<(), ConfigError> {
    if name.is_empty() {
        return Err(entry_err(collection, idx, "name must be non-empty"));
    }
    Ok(())
}

pub(super) fn check_media_path(
    collection: &str,
    idx: usize,
    path: &str,
) -> Result<(), ConfigError> {
    let p = Path::new(path);
    if path.is_empty()
        || p.is_absolute()
        || p.components()
            .any(|c| !matches!(c, std::path::Component::Normal(_)))
    {
        return Err(entry_err(
            collection,
            idx,
            "path must be relative inside the collection directory without `..`",
        ));
    }
    Ok(())
}

pub(super) fn check_gain(collection: &str, idx: usize, gain: f64) -> Result<(), ConfigError> {
    if !gain.is_finite() || !(0.0..=4.0).contains(&gain) {
        return Err(entry_err(
            collection,
            idx,
            "gain must be a finite number in 0.0..=4.0",
        ));
    }
    Ok(())
}
