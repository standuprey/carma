//! A file-backed [`Config`] implementation: loads a JSON document from disk,
//! resolves dot+index paths, and saves the document back. Path rules follow
//! the project's routing truth (`tempo[0].bpm`, `meter[0].numerator`,
//! `metronome.output.port`, ...): object keys separated by `.`, array elements
//! addressed with `[index]`.

#![forbid(unsafe_code)]

use std::path::Path;

use interfaces::{Config, ConfigError};
use serde_json::Value;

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
