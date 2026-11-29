//! A file-backed [`Config`] implementation: loads a JSON document from disk,
//! resolves dot+index paths, and saves the document back. Path rules follow
//! the project's routing truth (`tempo[0].bpm`, `meter[0].numerator`,
//! `metronome.output.port`, ...): object keys separated by `.`, array elements
//! addressed with `[index]`.

#![forbid(unsafe_code)]

use std::path::{Path, PathBuf};

use interfaces::{Config, ConfigError};
use serde_json::{json, Value};

/// A JSON project document kept in memory and persisted to a single backing
/// file. Missing files surface as an error on open; writes stay valid JSON.
#[derive(Debug)]
pub struct FileConfig {
    path: Box<Path>,
    doc: Value,
}

impl FileConfig {
    /// Loads `path` as a JSON document. Errors when the file is absent or not
    /// valid JSON.
    pub fn open(path: &Path) -> Result<Self, ConfigError> {
        let text = std::fs::read_to_string(path).map_err(|e| ConfigError::Io(e.to_string()))?;
        let doc: Value = serde_json::from_str(&text).map_err(|e| ConfigError::Io(e.to_string()))?;
        Ok(Self {
            path: path.into(),
            doc,
        })
    }
}

impl Config for FileConfig {
    fn get(&self, path: &str) -> Option<&Value> {
        resolve(&self.doc, path)
    }

    fn set(&mut self, path: &str, value: Value) -> Result<(), ConfigError> {
        insert(&mut self.doc, path, value);
        Ok(())
    }

    fn save(&self) -> Result<(), ConfigError> {
        let text =
            serde_json::to_string_pretty(&self.doc).map_err(|e| ConfigError::Io(e.to_string()))?;
        std::fs::write(&self.path, text).map_err(|e| ConfigError::Io(e.to_string()))
    }

    fn root(&self) -> &Value {
        &self.doc
    }
}

/// Which way a port carries audio on the device surface.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PortDirection {
    Input,
    Output,
}

impl PortDirection {
    fn as_str(self) -> &'static str {
        match self {
            PortDirection::Input => "input",
            PortDirection::Output => "output",
        }
    }
}

/// A hardware port to scaffold into a project's `ports`, without any routing
/// id yet (ids are generated at create time).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PortSpec {
    /// Human-friendly device name shown to the user.
    pub name: String,
    /// 1-based hardware channel indices the port exposes (stereo: `[1, 2]`).
    pub channels: Vec<u32>,
    pub direction: PortDirection,
}

/// Errors surfaced while scaffolding a new project.
#[derive(Debug, thiserror::Error)]
pub enum CreateError {
    #[error("target directory already exists and is not empty: {0}")]
    NonEmpty(String),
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

/// Scaffolds a new project at `<base>/<slug>/project.json`: slug is derived
/// from `name`, the folder is written with the base defaults plus `folder` =
/// that directory and a `ports` list built from `devices` with generated ids;
/// `metronome.output.port` points at the first output port's id. Fails when
/// the target directory exists and is already non-empty. Returns the path to
/// the written `project.json`.
pub fn create_project(
    base: &Path,
    name: &str,
    devices: &[PortSpec],
) -> Result<PathBuf, CreateError> {
    let slug = slugify(name);
    let dir = base.join(&slug);
    if dir.exists() {
        let mut entries = std::fs::read_dir(&dir).map_err(|e| CreateError::Io(e.to_string()))?;
        if entries.next().is_some() {
            return Err(CreateError::NonEmpty(dir.display().to_string()));
        }
    }
    std::fs::create_dir_all(&dir).map_err(|e| CreateError::Io(e.to_string()))?;

    let doc = build_document(&dir, devices);
    let text = serde_json::to_string_pretty(&doc).map_err(|e| CreateError::Io(e.to_string()))?;
    let path = dir.join("project.json");
    std::fs::write(&path, text).map_err(|e| CreateError::Io(e.to_string()))?;
    Ok(path)
}

/// Builds one port entry (`name`, generated `id`, `direction`, `hardware_channels`)
/// from a [`PortSpec`].
fn port_json(spec: &PortSpec) -> Value {
    json!({
        "id": uuid::Uuid::new_v4().simple().to_string(),
        "name": spec.name,
        "direction": spec.direction.as_str(),
        "hardware_channels": spec.channels,
    })
}

/// Assembles the base project document from the confirmed defaults and a
/// device surface: `folder` = the project directory, `ports.*` populated with
/// generated ids, and `metronome.output.port` routed to the first output port.
fn build_document(folder: &Path, devices: &[PortSpec]) -> Value {
    let inputs: Vec<Value> = devices
        .iter()
        .filter(|d| d.direction == PortDirection::Input)
        .map(port_json)
        .collect();
    let outputs: Vec<Value> = devices
        .iter()
        .filter(|d| d.direction == PortDirection::Output)
        .map(port_json)
        .collect();
    // Generate the output ids up front so the metronome router can point at
    // the first one, keeping the id consistent inside the document.
    let first_output_id = outputs
        .first()
        .and_then(|p| p.get("id"))
        .and_then(Value::as_str)
        .map(str::to_string);

    json!({
        "format": "carma.project",
        "version": { "major": 1, "minor": 0 },
        "sample_rate": 48000,
        "ticks_per_second": 48000,
        "subdivisions_per_quarter_note": 64,
        "folder": folder.display().to_string(),
        "ports": { "inputs": inputs, "outputs": outputs },
        "metronome": {
            "enabled": false,
            "count_off_bars": 1,
            "first_beat": { "frequency_hz": 880, "gain": 0.8 },
            "other_beats": { "frequency_hz": 440, "gain": 0.6 },
            "output": { "port": first_output_id }
        },
        "tempo": [
            { "at": { "beats": 0 }, "bpm": 120.0 }
        ],
        "meter": [
            { "at": { "beats": 0 }, "numerator": 4, "denominator": 4 }
        ]
    })
}

/// One dot+index path segment.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Seg {
    Key(String),
    Index(usize),
}

/// Splits a dot+index path into segments, e.g. `tempo[0].bpm` →
/// `Key("tempo")`, `Index(0)`, `Key("bpm")`.
fn parse_path(path: &str) -> Vec<Seg> {
    let bytes = path.as_bytes();
    let mut segs = Vec::new();
    let mut key = String::new();
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'.' => {
                flush_key(&mut segs, &mut key);
                i += 1;
            }
            b'[' => {
                flush_key(&mut segs, &mut key);
                let mut j = i + 1;
                while j < bytes.len() && bytes[j] != b']' {
                    j += 1;
                }
                // A malformed index degrades to an unreachable sentinel so the
                // path never resolves; callers observe `None`/no-op.
                let idx = std::str::from_utf8(&bytes[i + 1..j])
                    .ok()
                    .and_then(|s| s.parse().ok())
                    .unwrap_or(usize::MAX);
                segs.push(Seg::Index(idx));
                i = (j + 1).min(bytes.len());
            }
            _ => {
                key.push(bytes[i] as char);
                i += 1;
            }
        }
    }
    flush_key(&mut segs, &mut key);
    segs
}

fn flush_key(segs: &mut Vec<Seg>, key: &mut String) {
    if !key.is_empty() {
        segs.push(Seg::Key(std::mem::take(key)));
    }
}

/// Navigates a document by parsed segments without mutating it.
fn resolve<'a>(doc: &'a Value, path: &str) -> Option<&'a Value> {
    let mut cur = doc;
    for seg in parse_path(path) {
        cur = match seg {
            Seg::Key(k) => {
                let v = cur.get(&k)?;
                v
            }
            Seg::Index(i) => cur.get(i)?,
        };
    }
    Some(cur)
}

/// Writes `value` at `path`, creating missing object/array segments as needed.
fn insert(doc: &mut Value, path: &str, value: Value) {
    let segs = parse_path(path);
    let Some(last) = segs.last() else {
        return;
    };
    let mut cur = doc;
    for seg in &segs[..segs.len() - 1] {
        cur = child_mut(cur, seg);
    }
    apply_leaf(cur, last, value);
}

fn child_mut<'a>(v: &'a mut Value, seg: &Seg) -> &'a mut Value {
    match seg {
        Seg::Key(k) => match v {
            Value::Object(map) => map.entry(k.clone()).or_insert(Value::Null),
            _ => {
                *v = Value::Object(serde_json::Map::new());
                v.as_object_mut()
                    .expect("just wrote an object")
                    .entry(k.clone())
                    .or_insert(Value::Null)
            }
        },
        Seg::Index(i) => {
            if !v.is_array() {
                *v = Value::Array(Vec::new());
            }
            let arr = v.as_array_mut().expect("just wrote an array");
            while arr.len() <= *i {
                arr.push(Value::Null);
            }
            &mut arr[*i]
        }
    }
}

fn apply_leaf(cur: &mut Value, seg: &Seg, value: Value) {
    match seg {
        Seg::Key(k) => {
            if !cur.is_object() {
                *cur = Value::Object(serde_json::Map::new());
            }
            cur.as_object_mut()
                .expect("just wrote an object")
                .insert(k.clone(), value);
        }
        Seg::Index(i) => {
            if !cur.is_array() {
                *cur = Value::Array(Vec::new());
            }
            let arr = cur.as_array_mut().expect("just wrote an array");
            while arr.len() <= *i {
                arr.push(Value::Null);
            }
            arr[*i] = value;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn doc() -> Value {
        serde_json::json!({
            "tempo": [{ "bpm": 120 }],
            "meter": [{ "numerator": 4 }],
            "name": "demo"
        })
    }

    fn file_config(label: &str, text: &str) -> (std::path::PathBuf, FileConfig) {
        let path =
            std::env::temp_dir().join(format!("carma_config_{label}_{}.json", std::process::id()));
        std::fs::write(&path, text).unwrap();
        let cfg = FileConfig::open(&path).unwrap();
        (path, cfg)
    }

    #[test]
    fn get_resolves_dot_and_index_path() {
        let (_p, cfg) = file_config("get", &serde_json::to_string(&doc()).unwrap());
        assert_eq!(cfg.get("tempo[0].bpm"), Some(&Value::from(120)));
        assert_eq!(cfg.get("meter[0].numerator"), Some(&Value::from(4)));
        assert_eq!(cfg.get("name"), Some(&Value::from("demo")));
    }

    #[test]
    fn get_missing_path_is_none() {
        let (_p, cfg) = file_config("miss", &serde_json::to_string(&doc()).unwrap());
        assert_eq!(cfg.get("tempo[2].bpm"), None);
        assert_eq!(cfg.get("nope"), None);
    }

    #[test]
    fn set_then_save_round_trips_through_the_file() {
        let (path, mut cfg) = file_config("set", &serde_json::to_string(&doc()).unwrap());
        cfg.set("tempo[0].bpm", Value::from(100)).unwrap();
        cfg.save().unwrap();
        let reopened = FileConfig::open(&path).unwrap();
        assert_eq!(reopened.get("tempo[0].bpm"), Some(&Value::from(100)));
        std::fs::remove_file(&path).ok();
    }

    #[test]
    fn open_missing_file_errors() {
        let path = std::env::temp_dir().join("carma_config_definitely_missing.json");
        std::fs::remove_file(&path).ok();
        assert!(FileConfig::open(&path).is_err());
    }
}
