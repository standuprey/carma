//! Save-time project snapshots: verbatim pre-write copies under
//! `<project>/history/project_<UTC timestamp>.json`, a persisted 5 s debounce
//! marker, collision-safe naming, and pruning to the document's
//! `history.limit`.

#![forbid(unsafe_code)]

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use interfaces::ConfigError;
use serde_json::Value;

static MARKER_SEQ: AtomicU64 = AtomicU64::new(0);

const MARKER_FILE: &str = ".last_archive";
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

/// Archives the pre-write bytes of `config_path` into its `history/` folder.
/// Skips when the persisted marker is less than 5 s old; a same-second
/// identical snapshot is skipped, while different bytes advance to the next
/// free second. Never overwrites an existing snapshot.
pub(crate) fn archive_pre_write(
    config_path: &Path,
    pre_write: &[u8],
    now: i64,
) -> Result<(), ConfigError> {
    let history = history_dir(config_path);
    std::fs::create_dir_all(&history).map_err(io_err)?;
    let marker = history.join(MARKER_FILE);
    if let Some(last) = read_marker(&marker) {
        if now.saturating_sub(last) < DEBOUNCE_SECS {
            return Ok(());
        }
    }

    let mut epoch = now;
    let target = loop {
        let path = history.join(snapshot_name(epoch));
        match std::fs::read(&path) {
            Ok(existing) => {
                if epoch == now && existing == pre_write {
                    write_marker(&history, &marker, now)?;
                    return Ok(());
                }
                epoch += 1;
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => break path,
            Err(e) => return Err(io_err(e)),
        }
    };
    write_new(&target, pre_write)?;
    write_marker(&history, &marker, now)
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

fn is_snapshot_name(name: &str) -> bool {
    let Some(ts) = name
        .strip_prefix("project_")
        .and_then(|s| s.strip_suffix(".json"))
    else {
        return false;
    };
    ts.len() == 19
        && ts.as_bytes().iter().enumerate().all(|(i, b)| match i {
            4 | 7 | 13 | 16 => *b == b'-',
            10 => *b == b'T',
            _ => b.is_ascii_digit(),
        })
}

fn read_marker(path: &Path) -> Option<i64> {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|s| s.trim().parse::<i64>().ok())
}

fn write_marker(history: &Path, path: &Path, epoch: i64) -> Result<(), ConfigError> {
    let seq = MARKER_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp = history.join(format!(".last_archive.tmp.{}.{seq}", std::process::id()));
    let text = epoch.to_string();
    let result = (|| -> std::io::Result<()> {
        let mut file = std::fs::File::create(&tmp)?;
        file.write_all(text.as_bytes())?;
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
