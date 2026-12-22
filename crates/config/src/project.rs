//! `carma create` scaffolding: slug derivation and the base project document.
//! Projects declare logical port aliases only (`in` and `out`); device
//! bindings live in the machine-local catalog.

#![forbid(unsafe_code)]

use std::path::{Path, PathBuf};

use serde_json::{json, Value};

/// Errors surfaced while scaffolding a new project.
#[derive(Debug, thiserror::Error)]
pub enum CreateError {
    #[error("target directory already exists and is not empty: {0}")]
    NonEmpty(String),
    #[error("project name has no valid characters: {0}")]
    EmptySlug(String),
    #[error("create io error: {0}")]
    Io(String),
}

/// Lowercases `name`, turns spaces into underscores and strips every other
/// non-alphanumeric character (`"Good Carma"` → `"good_carma"`).
pub fn slugify(name: &str) -> String {
    let mut out = String::new();
    for c in name.chars() {
        let c = c.to_ascii_lowercase();
        if c.is_ascii_alphanumeric() || c == '_' {
            out.push(c);
        } else if c == ' ' {
            out.push('_');
        }
        // everything else is stripped.
    }
    out
}

/// Scaffolds a new project at `<base>/<slug>/project.json` with the base
/// defaults and the default `in`/`out` port aliases. Fails when the name has no
/// slug characters, or when the target directory exists and is already
/// non-empty. Returns the path to the written `project.json`.
pub fn create_project(base: &Path, name: &str) -> Result<PathBuf, CreateError> {
    let slug = slugify(name);
    if slug.is_empty() {
        return Err(CreateError::EmptySlug(name.to_string()));
    }
    let dir = base.join(&slug);
    if dir.exists() {
        let mut entries = std::fs::read_dir(&dir).map_err(|e| CreateError::Io(e.to_string()))?;
        if entries.next().is_some() {
            return Err(CreateError::NonEmpty(dir.display().to_string()));
        }
    }
    std::fs::create_dir_all(&dir).map_err(|e| CreateError::Io(e.to_string()))?;

    let doc = build_document(&dir);
    let text = serde_json::to_string_pretty(&doc).map_err(|e| CreateError::Io(e.to_string()))?;
    let path = dir.join("project.json");
    std::fs::write(&path, text).map_err(|e| CreateError::Io(e.to_string()))?;
    Ok(path)
}

/// Ticks per second and quarter-note subdivisions of the audio-tick grid the
/// track surface positions in (the `docs/project.json` timebase: every
/// position lands on an exact 48 kHz frame since 282240000 / 48000 = 5880).
const TICKS_PER_SECOND: u64 = 282_240_000;
const SUBDIVISIONS_PER_QUARTER_NOTE: u64 = 960;

/// Assembles the base project document: `folder` = the project directory, the
/// default `in`/`out` port aliases, the empty track surface, a Master bus and
/// metronome routed to `out`.
fn build_document(folder: &Path) -> Value {
    json!({
        "format": "carma.project",
        "version": { "major": 1, "minor": 0 },
        "sample_rate": 48000,
        "ticks_per_second": TICKS_PER_SECOND,
        "subdivisions_per_quarter_note": SUBDIVISIONS_PER_QUARTER_NOTE,
        "folder": folder.display().to_string(),
        "ports": {
            "inputs": [ { "alias": "in" } ],
            "outputs": [ { "alias": "out" } ]
        },
        "sources": [],
        "tracks": [],
        "buses": [{
            "id": uuid::Uuid::new_v4().simple().to_string(),
            "name": "Master",
            "channel": { "output": { "port": "out" } }
        }],
        "playback": { "start": { "audio": 0 }, "loops": [] },
        "history": { "limit": 100 },
        "metronome": {
            "enabled": false,
            "count_off_bars": 1,
            "first_beat": { "frequency_hz": 880, "gain": 0.8 },
            "other_beats": { "frequency_hz": 440, "gain": 0.6 },
            "output": { "port": "out" }
        },
        "tempo": [
            { "at": { "beats": 0 }, "bpm": 120.0 }
        ],
        "meter": [
            { "at": { "beats": 0 }, "numerator": 4, "denominator": 4 }
        ]
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base_dir(label: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("carma_create_{label}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn slugifies_names() {
        assert_eq!(slugify("Good Carma"), "good_carma");
        assert_eq!(slugify("  Hello   World  "), "__hello___world__");
        assert_eq!(slugify("A-B_2"), "ab_2");
        assert_eq!(slugify("!!!"), "");
    }

    #[test]
    fn create_writes_defaults_and_alias_ports() {
        let base = base_dir("ok");
        let path = create_project(&base, "Good Carma").unwrap();
        let proj_dir = base.join("good_carma");
        assert_eq!(path, proj_dir.join("project.json"));

        let doc: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(doc["format"], "carma.project");
        assert_eq!(
            doc["folder"],
            serde_json::Value::String(proj_dir.display().to_string())
        );
        assert_eq!(doc["ports"]["inputs"], json!([{ "alias": "in" }]));
        assert_eq!(doc["ports"]["outputs"], json!([{ "alias": "out" }]));
        assert_eq!(doc["metronome"]["output"]["port"], "out");
        assert_eq!(doc["buses"][0]["channel"]["output"]["port"], "out");
        assert_eq!(doc["tempo"][0]["bpm"], 120.0);
        assert_eq!(doc["meter"][0]["numerator"], 4);

        assert_eq!(doc["ticks_per_second"], 282_240_000);
        assert_eq!(doc["subdivisions_per_quarter_note"], 960);
        assert_eq!(doc["sources"], json!([]));
        assert_eq!(doc["tracks"], json!([]));
        assert_eq!(doc["playback"]["start"]["audio"], 0);
        assert_eq!(doc["playback"]["loops"], json!([]));
        let master = &doc["buses"][0];
        assert_eq!(master["name"], "Master");
        assert!(master["id"].as_str().is_some_and(|s| !s.is_empty()));

        // A second create into the now non-empty dir fails without touching it.
        let err = create_project(&base, "Good Carma").unwrap_err();
        assert!(matches!(err, CreateError::NonEmpty(_)));
        std::fs::remove_dir_all(&base).ok();
    }

    #[test]
    fn create_rejects_a_name_with_no_slug_characters() {
        let base = base_dir("noslug");
        let err = create_project(&base, "!!!").unwrap_err();
        assert!(matches!(err, CreateError::EmptySlug(_)));
        assert!(
            !base.join("project.json").exists(),
            "nothing may be scaffolded"
        );
        std::fs::remove_dir_all(&base).ok();
    }
}
