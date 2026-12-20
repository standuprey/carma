//! The file-backed [`Config`] implementation and the one-shot
//! `get_value`/`set_value` commands behind `carma config get|set`. Missing
//! files surface as an error on open; writes stay valid JSON.

#![forbid(unsafe_code)]

use std::io::Write;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

use interfaces::{Config, ConfigError};
use serde_json::Value;

use crate::history::{
    archive_pre_write, archived_live_snapshot, prune_snapshots, record_document_write, SystemClock,
    WallClock,
};
use crate::path::{insert, navigate, parse_path};

static TMP_SEQ: AtomicU64 = AtomicU64::new(0);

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

    /// Persists the document while archiving the verbatim pre-write bytes and
    /// pruning snapshots to the post-write `history.limit`, using `clock` for
    /// snapshot timestamps and the debounce window.
    pub(crate) fn save_with_clock(&self, clock: &dyn WallClock) -> Result<(), ConfigError> {
        let pre_write = match std::fs::read(&self.path) {
            Ok(bytes) => Some(bytes),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(e) => return Err(ConfigError::Io(e.to_string())),
        };
        let text =
            serde_json::to_string_pretty(&self.doc).map_err(|e| ConfigError::Io(e.to_string()))?;
        let dir = self
            .path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        let name = self
            .path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("project.json");
        let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let tmp = dir.join(format!(".{name}.tmp.{}.{seq}", std::process::id()));
        let write_tmp = (|| -> std::io::Result<()> {
            let mut file = std::fs::File::create(&tmp)?;
            file.write_all(text.as_bytes())?;
            file.sync_all()?;
            Ok(())
        })();
        if let Err(e) = write_tmp {
            let _ = std::fs::remove_file(&tmp);
            return Err(ConfigError::Io(e.to_string()));
        }
        let now = clock.now_secs();
        let archived = match &pre_write {
            Some(bytes) => (|| match archived_live_snapshot(&self.path, bytes)? {
                Some(name) => Ok(Some(name)),
                None => archive_pre_write(&self.path, bytes, now),
            })(),
            None => Ok(None),
        };
        let archived = match archived {
            Ok(name) => name,
            Err(e) => {
                let _ = std::fs::remove_file(&tmp);
                return Err(e);
            }
        };
        if let Err(e) = std::fs::rename(&tmp, &self.path) {
            let _ = std::fs::remove_file(&tmp);
            return Err(ConfigError::Io(e.to_string()));
        }
        prune_snapshots(&self.path, &self.doc)?;
        if let Some(bytes) = &pre_write {
            record_document_write(&self.path, bytes, archived)?;
        }
        Ok(())
    }
}

impl Config for FileConfig {
    fn get(&self, path: &str) -> Option<&Value> {
        parse_path(path)
            .ok()
            .and_then(|segs| navigate(&self.doc, &segs))
    }

    fn set(&mut self, path: &str, value: Value) -> Result<(), ConfigError> {
        insert(&mut self.doc, path, value)
    }

    fn save(&self) -> Result<(), ConfigError> {
        self.save_with_clock(&SystemClock)
    }

    fn root(&self) -> &Value {
        &self.doc
    }
}

/// One-shot `carma config get`: reads the value at dot+index `path`, or the
/// whole document when `path` is `None`. `Ok(None)` means the file has no
/// such path; an invalid path is an error, not a silent miss.
pub fn get_value(file: &Path, path: Option<&str>) -> Result<Option<Value>, ConfigError> {
    let config = FileConfig::open(file)?;
    let Some(path) = path else {
        return Ok(Some(config.root().clone()));
    };
    let segs = parse_path(path)?;
    Ok(navigate(&config.doc, &segs).cloned())
}

/// One-shot `carma config set`: treats `value` as JSON when it parses, and as
/// a bare string otherwise, validates `path`, writes the value into the
/// document and persists the change. The JSON-first rule keeps typed writes
/// (`true`, `480`, `[1,2]`) intact while a plain text value such as a port id
/// no longer needs quotes; strings containing spaces still use JSON quoting
/// (`"…"`). A bare hex id is not valid JSON and is written as a string. An
/// invalid path is rejected before anything is written, so a failed set never
/// leaves the file untouchable or invalid.
pub fn set_value(file: &Path, path: &str, value: &str) -> Result<(), ConfigError> {
    let parsed: Value = match serde_json::from_str(value) {
        Ok(v) => v,
        Err(_) => Value::String(value.to_string()),
    };
    // Serializes against every other `project.json` writer (a concurrent
    // `config set`, an `import`, or the daemon's take-source write-back) so a
    // concurrent edit is never lost.
    crate::source::with_project_lock(file, |config| config.set(path, parsed))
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
    fn get_missing_or_invalid_path_is_none() {
        let (_p, cfg) = file_config("miss", &serde_json::to_string(&doc()).unwrap());
        assert_eq!(cfg.get("tempo[2].bpm"), None);
        assert_eq!(cfg.get("nope"), None);
        // A malformed path must not panic through the trait's get either.
        assert_eq!(cfg.get("tempo[abc].bpm"), None);
    }

    #[test]
    fn set_then_save_round_trips_through_the_file() {
        let dir = std::env::temp_dir().join(format!("carma_config_set_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("project.json");
        std::fs::write(&path, serde_json::to_string(&doc()).unwrap()).unwrap();
        let mut cfg = FileConfig::open(&path).unwrap();
        cfg.set("tempo[0].bpm", Value::from(100)).unwrap();
        cfg.save().unwrap();
        let reopened = FileConfig::open(&path).unwrap();
        assert_eq!(reopened.get("tempo[0].bpm"), Some(&Value::from(100)));
        // Atomic save must not leave temp files behind next to the document.
        let prefix = format!(".{}.tmp.", path.file_name().unwrap().to_str().unwrap());
        let stray = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(Result::ok)
            .any(|e| e.file_name().to_string_lossy().starts_with(&prefix));
        assert!(!stray, "atomic save left a temp file behind");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn set_rejects_malformed_path_without_writing() {
        let (path, mut cfg) = file_config("seterr", &serde_json::to_string(&doc()).unwrap());
        let err = cfg.set("tempo[abc].bpm", Value::from(1)).unwrap_err();
        assert!(matches!(err, ConfigError::InvalidPath(_)));
        assert_eq!(cfg.root(), &doc(), "rejected set must not mutate");
        std::fs::remove_file(&path).ok();
    }

    #[test]
    fn open_missing_file_errors() {
        let path = std::env::temp_dir().join("carma_config_definitely_missing.json");
        std::fs::remove_file(&path).ok();
        assert!(FileConfig::open(&path).is_err());
    }

    #[test]
    fn get_value_whole_doc_path_and_missing_file() {
        let dir = std::env::temp_dir().join(format!("carma_cfgval_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("project.json");
        std::fs::write(&file, r#"{"tempo":[{"bpm":120}],"name":"demo"}"#).unwrap();

        assert_eq!(
            get_value(&file, Some("tempo[0].bpm")).unwrap(),
            Some(Value::from(120))
        );
        assert_eq!(get_value(&file, Some("nope")).unwrap(), None);
        let whole = get_value(&file, None).unwrap().unwrap();
        assert_eq!(whole["name"], Value::from("demo"));
        // A malformed path is an error, not a silent miss.
        assert!(matches!(
            get_value(&file, Some("tempo[abc].bpm")),
            Err(ConfigError::InvalidPath(_))
        ));

        let missing = dir.join("missing.json");
        assert!(get_value(&missing, None).is_err());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn set_value_round_trips_and_validates() {
        let dir = std::env::temp_dir().join(format!("carma_cfgset_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("project.json");
        std::fs::write(&file, r#"{"tempo":[{"bpm":120}]}"#).unwrap();

        set_value(&file, "tempo[0].bpm", "132.0").unwrap();
        assert_eq!(
            get_value(&file, Some("tempo[0].bpm")).unwrap(),
            Some(Value::from(132.0))
        );

        // A value that is not JSON is written as a bare string, so a plain id
        // needs no quotes; a string with spaces still uses JSON quoting.
        set_value(&file, "name", "96FaB4aB--").unwrap();
        assert_eq!(
            get_value(&file, Some("name")).unwrap(),
            Some(Value::String("96FaB4aB--".into()))
        );
        set_value(&file, "name", "\"Fake Headphones\"").unwrap();
        assert_eq!(
            get_value(&file, Some("name")).unwrap(),
            Some(Value::String("Fake Headphones".into()))
        );

        // An invalid path is rejected and the file is left untouched.
        let before = std::fs::read_to_string(&file).unwrap();
        assert!(matches!(
            set_value(&file, "tempo[abc].bpm", "1"),
            Err(ConfigError::InvalidPath(_))
        ));
        assert_eq!(std::fs::read_to_string(&file).unwrap(), before);

        // A missing file errors.
        assert!(set_value(&dir.join("missing.json"), "a.b", "1").is_err());

        std::fs::remove_dir_all(&dir).ok();
    }
}
