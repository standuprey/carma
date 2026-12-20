//! Project history: save-time snapshots under `<project>/history/` and the
//! persistent undo/redo stack behind `carma history`. Every locked
//! `project.json` write archives the verbatim pre-write bytes, clears the redo
//! branch and pushes the pre-write snapshot onto undo. Restores and
//! undo/redo swap bytes verbatim under the same lock after flushing any
//! unarchived live state to a snapshot.

#![forbid(unsafe_code)]

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use interfaces::ConfigError;
use serde_json::{json, Value};

use crate::source::with_project_locked;

static TMP_SEQ: AtomicU64 = AtomicU64::new(0);

const MARKER_FILE: &str = ".last_archive";
const STATE_FILE: &str = "state.json";
const DEBOUNCE_SECS: i64 = 5;
const DEFAULT_LIMIT: usize = 100;
const SECS_PER_DAY: i64 = 86_400;

/// Wall-clock seconds since the Unix epoch for snapshot names and debounce.
pub(crate) trait WallClock {
    fn now_secs(&self) -> i64;
}

/// Real system time in UTC seconds.
pub(crate) struct SystemClock;

impl WallClock for SystemClock {
    fn now_secs(&self) -> i64 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0)
    }
}

#[derive(Debug, Clone, Default)]
struct HistoryState {
    undo: Vec<String>,
    redo: Vec<String>,
    live_archived: Option<String>,
}

impl HistoryState {
    fn is_default(&self) -> bool {
        self.undo.is_empty() && self.redo.is_empty() && self.live_archived.is_none()
    }
}

/// Archives the pre-write bytes of `config_path` into its `history/` folder.
/// Skips when the persisted marker is less than 5 s old; a same-second
/// identical snapshot is skipped, while different bytes advance to the next
/// free second. Never overwrites an existing snapshot. Returns the snapshot
/// filename that holds the bytes, or `None` when the debounce skipped it.
pub(crate) fn archive_pre_write(
    config_path: &Path,
    pre_write: &[u8],
    now: i64,
) -> Result<Option<String>, ConfigError> {
    archive(config_path, pre_write, now, true)
}

/// Same as [`archive_pre_write`] but bypasses the debounce marker (still
/// updates it), used when flushing live state before a history swap.
fn archive_forced(config_path: &Path, bytes: &[u8], now: i64) -> Result<String, ConfigError> {
    Ok(archive(config_path, bytes, now, false)?.expect("forced archive always yields a snapshot"))
}

fn archive(
    config_path: &Path,
    pre_write: &[u8],
    now: i64,
    respect_debounce: bool,
) -> Result<Option<String>, ConfigError> {
    let history = history_dir(config_path);
    std::fs::create_dir_all(&history).map_err(io_err)?;
    let marker = history.join(MARKER_FILE);
    if respect_debounce {
        if let Some(last) = read_marker(&marker) {
            if now.saturating_sub(last) < DEBOUNCE_SECS {
                return Ok(None);
            }
        }
    }

    let mut epoch = now;
    let name = loop {
        let candidate = snapshot_name(epoch);
        let path = history.join(&candidate);
        match std::fs::read(&path) {
            Ok(existing) => {
                if epoch == now && existing == pre_write {
                    write_marker(&marker, now)?;
                    return Ok(Some(candidate));
                }
                epoch += 1;
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => break candidate,
            Err(e) => return Err(io_err(e)),
        }
    };
    write_new(&history.join(&name), pre_write)?;
    write_marker(&marker, now)?;
    Ok(Some(name))
}

/// Returns the existing snapshot filename when the current live bytes already
/// match the recorded archived-live snapshot, so a save right after a swap
/// reuses it instead of writing a duplicate.
pub(crate) fn archived_live_snapshot(
    config_path: &Path,
    live: &[u8],
) -> Result<Option<String>, ConfigError> {
    let state = load_state(config_path)?;
    let Some(name) = state.live_archived else {
        return Ok(None);
    };
    let bytes = std::fs::read(history_dir(config_path).join(&name)).ok();
    Ok((bytes.as_deref() == Some(live)).then_some(name))
}

/// Updates the undo/redo sidecar after a successful document write: clears
/// redo and deletes its snapshot files, pushes the archived pre-write snapshot
/// onto undo, and marks the live document as unarchived.
pub(crate) fn record_document_write(
    config_path: &Path,
    pre_write: &[u8],
    archived: Option<String>,
) -> Result<(), ConfigError> {
    let history = history_dir(config_path);
    let mut state = load_state(config_path)?;
    let pre_snapshot = match archived {
        Some(name) => Some(name),
        None => match state.live_archived.clone() {
            Some(name) if std::fs::read(history.join(&name)).ok().as_deref() == Some(pre_write) => {
                Some(name)
            }
            _ => None,
        },
    }
    .filter(|name| history.join(name).is_file());
    let keep: Vec<&str> = pre_snapshot.iter().map(String::as_str).collect();
    delete_redo_branch(config_path, &mut state, &keep)?;
    if let Some(name) = pre_snapshot {
        if state.undo.last() != Some(&name) {
            state.undo.push(name);
        }
    }
    state.live_archived = None;
    if !state.is_default() || history.join(STATE_FILE).exists() {
        save_state(config_path, &state)?;
    }
    Ok(())
}

/// Removes the oldest snapshots beyond the post-write document's
/// `history.limit`. Missing or invalid values mean 100; `0` keeps all.
pub(crate) fn prune_snapshots(config_path: &Path, doc: &Value) -> Result<(), ConfigError> {
    let limit = limit_of(doc);
    if limit == 0 {
        return Ok(());
    }
    let history = history_dir(config_path);
    let names = list_snapshots(&history)?;
    if names.len() <= limit {
        return Ok(());
    }
    for name in &names[..names.len() - limit] {
        match std::fs::remove_file(history.join(name)) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(io_err(e)),
        }
    }
    Ok(())
}

/// Lists snapshot timestamps in ascending order for `carma history list`.
pub fn list_history(config_path: &Path) -> Result<Vec<String>, ConfigError> {
    let names = list_snapshots(&history_dir(config_path))?;
    Ok(names
        .iter()
        .filter_map(|n| timestamp_from_name(n).map(str::to_string))
        .collect())
}

/// Validates that `ts` names an existing snapshot without modifying anything.
pub fn check_restore_history(config_path: &Path, ts: &str) -> Result<(), ConfigError> {
    validate_timestamp(ts)?;
    if !history_dir(config_path)
        .join(format!("project_{ts}.json"))
        .is_file()
    {
        return Err(ConfigError::Io(format!("no history snapshot at {ts}")));
    }
    Ok(())
}

/// Validates that the undo stack has a target before any daemon side effect.
pub fn check_undo_history(config_path: &Path) -> Result<(), ConfigError> {
    if load_state(config_path)?.undo.is_empty() {
        return Err(ConfigError::Io("nothing to undo".into()));
    }
    Ok(())
}

/// Validates that the redo stack has a target before any daemon side effect.
pub fn check_redo_history(config_path: &Path) -> Result<(), ConfigError> {
    if load_state(config_path)?.redo.is_empty() {
        return Err(ConfigError::Io("nothing to redo".into()));
    }
    Ok(())
}

/// Restores the snapshot named by `ts` verbatim: flushes unarchived live state,
/// replaces undo with that pre-restore snapshot, clears redo and deletes its
/// branch files, then writes the snapshot bytes.
pub fn restore_history(config_path: &Path, ts: &str) -> Result<String, ConfigError> {
    validate_timestamp(ts)?;
    let target_name = format!("project_{ts}.json");
    with_project_locked(config_path, || {
        let history = history_dir(config_path);
        let target_bytes = std::fs::read(history.join(&target_name))
            .map_err(|_| ConfigError::Io(format!("no history snapshot at {ts}")))?;
        let live = std::fs::read(config_path).map_err(io_err)?;
        let mut state = load_state(config_path)?;
        let pre = flush_live(config_path, &mut state, &live, SystemClock.now_secs())?;
        delete_redo_branch(config_path, &mut state, &[target_name.as_str()])?;
        state.undo = vec![pre];
        state.redo.clear();
        state.live_archived = Some(target_name);
        write_project_bytes(config_path, &target_bytes)?;
        save_state(config_path, &state)?;
        Ok(ts.to_string())
    })
}

/// Moves one step back: flushes the live state, pops the undo target, pushes
/// the flushed state onto redo and writes the target bytes verbatim.
pub fn undo_history(config_path: &Path) -> Result<String, ConfigError> {
    with_project_locked(config_path, || {
        let mut state = load_state(config_path)?;
        let target_name = state
            .undo
            .pop()
            .ok_or_else(|| ConfigError::Io("nothing to undo".into()))?;
        let target = timestamp_from_name(&target_name)
            .ok_or_else(|| ConfigError::Io("invalid history state".into()))?
            .to_string();
        let target_bytes =
            std::fs::read(history_dir(config_path).join(&target_name)).map_err(io_err)?;
        let live = std::fs::read(config_path).map_err(io_err)?;
        let pre = flush_live(config_path, &mut state, &live, SystemClock.now_secs())?;
        state.redo.push(pre);
        state.live_archived = Some(target_name);
        write_project_bytes(config_path, &target_bytes)?;
        save_state(config_path, &state)?;
        Ok(target)
    })
}

/// Moves one step forward: flushes the live state, pops the redo target,
/// pushes the flushed state onto undo and writes the target bytes verbatim.
pub fn redo_history(config_path: &Path) -> Result<String, ConfigError> {
    with_project_locked(config_path, || {
        let mut state = load_state(config_path)?;
        let target_name = state
            .redo
            .pop()
            .ok_or_else(|| ConfigError::Io("nothing to redo".into()))?;
        let target = timestamp_from_name(&target_name)
            .ok_or_else(|| ConfigError::Io("invalid history state".into()))?
            .to_string();
        let target_bytes =
            std::fs::read(history_dir(config_path).join(&target_name)).map_err(io_err)?;
        let live = std::fs::read(config_path).map_err(io_err)?;
        let pre = flush_live(config_path, &mut state, &live, SystemClock.now_secs())?;
        state.undo.push(pre);
        state.live_archived = Some(target_name);
        write_project_bytes(config_path, &target_bytes)?;
        save_state(config_path, &state)?;
        Ok(target)
    })
}

/// Ensures the live project bytes are archived, reusing the recorded snapshot
/// when it still matches them, and returns the snapshot filename.
fn flush_live(
    config_path: &Path,
    state: &mut HistoryState,
    live: &[u8],
    now: i64,
) -> Result<String, ConfigError> {
    if let Some(name) = &state.live_archived {
        if std::fs::read(history_dir(config_path).join(name))
            .map(|b| b == live)
            .unwrap_or(false)
        {
            return Ok(name.clone());
        }
    }
    let name = archive_forced(config_path, live, now)?;
    state.live_archived = Some(name.clone());
    Ok(name)
}

/// Deletes every snapshot in the redo stack except `keep` and any still
/// referenced by the undo stack or `live_archived`, then empties redo.
fn delete_redo_branch(
    config_path: &Path,
    state: &mut HistoryState,
    keep: &[&str],
) -> Result<(), ConfigError> {
    let history = history_dir(config_path);
    let stale: Vec<String> = std::mem::take(&mut state.redo);
    for name in stale {
        if keep.contains(&name.as_str())
            || state.undo.contains(&name)
            || state.live_archived.as_deref() == Some(name.as_str())
        {
            continue;
        }
        match std::fs::remove_file(history.join(&name)) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(io_err(e)),
        }
    }
    Ok(())
}

fn load_state(config_path: &Path) -> Result<HistoryState, ConfigError> {
    let history = history_dir(config_path);
    let path = history.join(STATE_FILE);
    let text = match std::fs::read_to_string(&path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Ok(HistoryState::default());
        }
        Err(e) => return Err(io_err(e)),
    };
    let doc: Value = serde_json::from_str(&text)
        .map_err(|e| ConfigError::InvalidJson(format!("history state: {e}")))?;
    let names = |key: &str| -> Vec<String> {
        doc.get(key)
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(Value::as_str)
                    .filter(|n| is_snapshot_name(n))
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default()
    };
    let mut state = HistoryState {
        undo: names("undo"),
        redo: names("redo"),
        live_archived: doc
            .get("live_archived")
            .and_then(Value::as_str)
            .filter(|n| is_snapshot_name(n))
            .map(str::to_string),
    };
    state.undo.retain(|n| history.join(n).is_file());
    state.redo.retain(|n| history.join(n).is_file());
    if let Some(name) = &state.live_archived {
        if !history.join(name).is_file() {
            state.live_archived = None;
        }
    }
    Ok(state)
}

fn save_state(config_path: &Path, state: &HistoryState) -> Result<(), ConfigError> {
    let history = history_dir(config_path);
    std::fs::create_dir_all(&history).map_err(io_err)?;
    let doc = json!({
        "undo": state.undo,
        "redo": state.redo,
        "live_archived": state.live_archived,
    });
    let text = serde_json::to_string_pretty(&doc).map_err(|e| ConfigError::Io(e.to_string()))?;
    write_atomic(&history.join(STATE_FILE), text.as_bytes())
}

fn limit_of(doc: &Value) -> usize {
    doc.get("history")
        .and_then(|h| h.get("limit"))
        .and_then(Value::as_u64)
        .map(|n| usize::try_from(n).unwrap_or(usize::MAX))
        .unwrap_or(DEFAULT_LIMIT)
}

fn history_dir(config_path: &Path) -> PathBuf {
    let dir = config_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    dir.join("history")
}

fn list_snapshots(history: &Path) -> Result<Vec<String>, ConfigError> {
    let entries = match std::fs::read_dir(history) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(io_err(e)),
    };
    let mut names: Vec<String> = entries
        .filter_map(Result::ok)
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|n| is_snapshot_name(n))
        .collect();
    names.sort();
    Ok(names)
}

fn is_timestamp(ts: &str) -> bool {
    ts.len() == 19
        && ts.as_bytes().iter().enumerate().all(|(i, b)| match i {
            4 | 7 | 13 | 16 => *b == b'-',
            10 => *b == b'T',
            _ => b.is_ascii_digit(),
        })
}

fn validate_timestamp(ts: &str) -> Result<(), ConfigError> {
    if is_timestamp(ts) {
        Ok(())
    } else {
        Err(ConfigError::InvalidJson(format!(
            "malformed timestamp: {ts} (expected YYYY-MM-DDTHH-MM-SS)"
        )))
    }
}

fn is_snapshot_name(name: &str) -> bool {
    timestamp_from_name(name).is_some()
}

fn timestamp_from_name(name: &str) -> Option<&str> {
    name.strip_prefix("project_")?
        .strip_suffix(".json")
        .filter(|ts| is_timestamp(ts))
}

fn read_marker(path: &Path) -> Option<i64> {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|s| s.trim().parse::<i64>().ok())
}

fn write_marker(path: &Path, epoch: i64) -> Result<(), ConfigError> {
    write_atomic(path, epoch.to_string().as_bytes())
}

fn write_new(path: &Path, bytes: &[u8]) -> Result<(), ConfigError> {
    let result = (|| -> std::io::Result<()> {
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(path)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        Ok(())
    })();
    if let Err(e) = result {
        let _ = std::fs::remove_file(path);
        return Err(io_err(e));
    }
    Ok(())
}

fn write_project_bytes(config_path: &Path, bytes: &[u8]) -> Result<(), ConfigError> {
    write_atomic(config_path, bytes)
}

fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), ConfigError> {
    let dir = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("file");
    let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp = dir.join(format!(".{name}.tmp.{}.{seq}", std::process::id()));
    let result = (|| -> std::io::Result<()> {
        let mut file = std::fs::File::create(&tmp)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        std::fs::rename(&tmp, path)?;
        Ok(())
    })();
    if let Err(e) = result {
        let _ = std::fs::remove_file(&tmp);
        return Err(io_err(e));
    }
    Ok(())
}

fn snapshot_name(epoch: i64) -> String {
    format!("project_{}.json", format_timestamp(epoch))
}

fn format_timestamp(epoch: i64) -> String {
    let days = epoch.div_euclid(SECS_PER_DAY);
    let secs_of_day = epoch.rem_euclid(SECS_PER_DAY);
    let (y, mo, d) = civil_from_days(days);
    let (hh, mi, ss) = (
        secs_of_day / 3600,
        (secs_of_day % 3600) / 60,
        secs_of_day % 60,
    );
    format!("{y:04}-{mo:02}-{d:02}T{hh:02}-{mi:02}-{ss:02}")
}

/// Converts days since the Unix epoch to a UTC civil date (Howard Hinnant's
/// `civil_from_days`), independent of locale or timezone data.
fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as i64;
    let m = if mp < 10 {
        mp as i64 + 3
    } else {
        mp as i64 - 9
    };
    (if m <= 2 { y + 1 } else { y }, m, d)
}

fn io_err(e: std::io::Error) -> ConfigError {
    ConfigError::Io(e.to_string())
}
