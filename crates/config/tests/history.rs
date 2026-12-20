//! Regression scenarios for save-time project snapshots: verbatim archive,
//! persisted 5 s debounce, collision handling, pruning and create scaffold.

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use config::{create_project, set_value};
use serde_json::Value;

const MARKER: &str = ".last_archive";
const SECS_PER_DAY: i64 = 86_400;

fn scratch(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("carma_hist_{label}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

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

fn format_ts(epoch: i64) -> String {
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

fn snapshots(history: &Path) -> Vec<String> {
    let Ok(entries) = std::fs::read_dir(history) else {
        return Vec::new();
    };
    let mut names: Vec<String> = entries
        .filter_map(Result::ok)
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|n| n.starts_with("project_") && n.ends_with(".json"))
        .collect();
    names.sort();
    names
}

fn write_marker(history: &Path, epoch: i64) {
    std::fs::create_dir_all(history).unwrap();
    std::fs::write(history.join(MARKER), epoch.to_string()).unwrap();
}

#[test]
fn save_archives_verbatim_pre_write_bytes_in_a_new_history_folder() {
    let dir = scratch("archive");
    let file = dir.join("project.json");
    let original = b"{\"name\":\"S0\",\"history\":{\"limit\":100}}\n";
    std::fs::write(&file, original).unwrap();

    set_value(&file, "name", "\"S1\"").unwrap();

    let history = dir.join("history");
    let names = snapshots(&history);
    assert_eq!(names.len(), 1, "one snapshot must be archived: {names:?}");
    let archived = std::fs::read(history.join(&names[0])).unwrap();
    assert_eq!(
        archived, original,
        "snapshot must be verbatim pre-write bytes"
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn debounce_persists_in_the_history_marker_across_saves() {
    let dir = scratch("debounce");
    let file = dir.join("project.json");
    let history = dir.join("history");
    std::fs::write(&file, r#"{"name":"S0","history":{"limit":100}}"#).unwrap();

    set_value(&file, "name", "\"S1\"").unwrap();
    let first = snapshots(&history);
    assert_eq!(first.len(), 1, "first save archives S0: {first:?}");

    // A second save inside the 5 s window must add no snapshot.
    set_value(&file, "name", "\"S2\"").unwrap();
    let s2 = std::fs::read(&file).unwrap();
    let second = snapshots(&history);
    assert_eq!(second, first, "burst must archive only once");

    // Age the persisted marker past the 5 s window.
    write_marker(&history, now_secs() - 6);
    set_value(&file, "name", "\"S3\"").unwrap();
    let third = snapshots(&history);
    assert_eq!(third.len(), 2, "a save after 5 s archives again: {third:?}");
    let newer = third.iter().find(|n| !first.contains(n)).unwrap();
    assert_eq!(
        std::fs::read(history.join(newer)).unwrap(),
        s2,
        "the late snapshot must be the then-current pre-write bytes"
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn same_second_collision_skips_identical_bytes_and_advances_on_different_bytes() {
    let dir = scratch("collision");
    let file = dir.join("project.json");
    let history = dir.join("history");
    let original = br#"{"name":"S0","history":{"limit":100}}"#;

    let mut checked_identical = false;
    for _ in 0..5 {
        let _ = std::fs::remove_dir_all(&history);
        std::fs::write(&file, original).unwrap();
        let sec = now_secs();
        let ts = format_ts(sec);
        std::fs::create_dir_all(&history).unwrap();
        let existing = history.join(format!("project_{ts}.json"));
        std::fs::write(&existing, original).unwrap();
        set_value(&file, "name", "\"S1\"").unwrap();
        if now_secs() != sec {
            continue;
        }
        assert_eq!(
            snapshots(&history),
            vec![format!("project_{ts}.json")],
            "identical same-second snapshot must be skipped"
        );
        assert_eq!(std::fs::read(&existing).unwrap(), original);
        checked_identical = true;
        break;
    }
    assert!(
        checked_identical,
        "clock crossed a second boundary every try"
    );

    let mut checked_different = false;
    for _ in 0..5 {
        let _ = std::fs::remove_dir_all(&history);
        let diff = br#"{"name":"OTHER","history":{"limit":100}}"#;
        std::fs::write(&file, original).unwrap();
        let sec = now_secs();
        let ts = format_ts(sec);
        std::fs::create_dir_all(&history).unwrap();
        let existing = history.join(format!("project_{ts}.json"));
        std::fs::write(&existing, diff).unwrap();
        set_value(&file, "name", "\"S1\"").unwrap();
        if now_secs() != sec {
            continue;
        }
        let names = snapshots(&history);
        let next = format!("project_{}.json", format_ts(sec + 1));
        assert_eq!(
            names,
            vec![format!("project_{ts}.json"), next.clone()],
            "different bytes must advance to the next free second"
        );
        assert_eq!(
            std::fs::read(&existing).unwrap(),
            diff,
            "existing snapshot must stay intact"
        );
        assert_eq!(std::fs::read(history.join(&next)).unwrap(), original);
        checked_different = true;
        break;
    }
    assert!(
        checked_different,
        "clock crossed a second boundary every try"
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn pruning_uses_the_post_write_limit() {
    let dir = scratch("prune");
    let file = dir.join("project.json");
    let history = dir.join("history");
    let old = [
        "project_2020-01-01T00-00-00.json",
        "project_2020-01-01T00-00-01.json",
        "project_2020-01-01T00-00-02.json",
        "project_2020-01-01T00-00-03.json",
    ];
    std::fs::create_dir_all(&history).unwrap();
    for name in old {
        std::fs::write(history.join(name), name).unwrap();
    }
    write_marker(&history, now_secs());
    std::fs::write(&file, r#"{"name":"S0"}"#).unwrap();

    // Setting the limit applies pruning on that same write.
    set_value(&file, "history.limit", "2").unwrap();
    assert_eq!(
        snapshots(&history),
        vec![
            "project_2020-01-01T00-00-02.json".to_string(),
            "project_2020-01-01T00-00-03.json".to_string(),
        ]
    );
    assert!(history.join(MARKER).exists(), "never prune the marker");
    assert!(!history.join("project_2020-01-01T00-00-00.json").exists());

    // 0 keeps everything.
    for name in &old[..2] {
        std::fs::write(history.join(name), name).unwrap();
    }
    set_value(&file, "history.limit", "0").unwrap();
    assert_eq!(snapshots(&history).len(), 4, "0 must keep all snapshots");
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn missing_or_invalid_limit_defaults_to_100() {
    let dir = scratch("defaultlimit");
    let file = dir.join("project.json");
    let history = dir.join("history");
    std::fs::create_dir_all(&history).unwrap();
    let mut all = Vec::new();
    for i in 0..101 {
        let name = format!("project_{}.json", format_ts(1_600_000_000 + i));
        std::fs::write(history.join(&name), &name).unwrap();
        all.push(name);
    }
    all.sort();
    write_marker(&history, now_secs());
    std::fs::write(&file, r#"{"name":"S0"}"#).unwrap();

    set_value(&file, "name", "\"S1\"").unwrap();
    let kept = snapshots(&history);
    assert_eq!(kept.len(), 100, "missing limit keeps the newest 100");
    assert_eq!(kept, all[1..].to_vec());

    // One more old snapshot plus a non-numeric limit still defaults to 100.
    let extra = format!("project_{}.json", format_ts(1_600_000_000 - 1));
    std::fs::write(history.join(&extra), &extra).unwrap();
    set_value(&file, "history.limit", "\"lots\"").unwrap();
    let kept = snapshots(&history);
    assert_eq!(kept.len(), 100, "invalid limit keeps the newest 100");
    assert_eq!(kept, all[1..].to_vec());
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn create_scaffolds_history_limit_100_and_no_history_dir() {
    let base = scratch("create");
    let path = create_project(&base, "History Probe", &[]).unwrap();
    let doc: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(doc["history"]["limit"], 100);
    let proj_dir = path.parent().unwrap();
    assert!(
        !proj_dir.join("history").exists(),
        "create must not archive anything"
    );
    std::fs::remove_dir_all(&base).ok();
}
