//! Registering external CLAP instruments into a project's `instruments[]`
//! registry: `carma instrument add` copies a `.clap` library into the shared
//! store `~/.carma/instruments/`, lists the descriptors the library exposes,
//! and appends a registry entry (`id`, `format: "clap"`, absolute `path`
//! into the store, optional `plugin` naming the descriptor to load); `carma
//! instrument list` prints the registered entries. The document write goes
//! through the same advisory project lock as every other `project.json`
//! writer, so a concurrent edit never loses the append.

use std::path::{Path, PathBuf};

use config::{dedup_id, slugify, with_project_lock, FileConfig, InstrumentConfig};
use interfaces::{Config, ConfigError};

/// A successfully registered instrument: the id, the stored (absolute, into
/// the shared `~/.carma/instruments/` store) path, the pinned descriptor (if
/// any) and every descriptor the library exposes, so the caller can show the
/// human what they just registered.
pub struct Registered {
    pub id: String,
    pub path: String,
    pub plugin: Option<String>,
    pub descriptors: Vec<(String, String)>,
}

/// Copies `library` into the shared store (`~/.carma/instruments/`, override
/// `$CARMA_DATA_DIR`) and appends an `instruments[]` entry for it. `id`
/// names the entry (default: the library file's stem, deduped); `plugin`
/// pins the descriptor inside the library, refused when the library does
/// not expose it (a wrong name would otherwise load a different voice
/// silently). Validation happens before any document write; the copy is
/// removed again if the append cannot save.
pub fn register(
    config_path: &Path,
    library: &Path,
    id: Option<&str>,
    plugin: Option<&str>,
) -> Result<Registered, String> {
    // The project must open before any write; a missing or malformed
    // document fails here.
    FileConfig::open(config_path)
        .map_err(|e| format!("not a project {}: {e}", config_path.display()))?;
    // The library must be loadable: enumerate its descriptors so the human
    // sees the ids they can pin, and refuse a `--plugin` the library does
    // not expose at registration time (not at the first session start).
    let descriptors = synth::host::list_descriptors(library)
        .map_err(|e| format!("cannot read library {}: {e}", library.display()))?;
    if descriptors.is_empty() {
        return Err(format!("{} exposes no plugins", library.display()));
    }
    if let Some(wanted) = plugin {
        if !descriptors
            .iter()
            .any(|(descriptor, _)| descriptor == wanted)
        {
            return Err(format!(
                "{} exposes no plugin named {wanted}",
                library.display()
            ));
        }
    }
    let stem = library
        .file_stem()
        .ok_or_else(|| format!("no file name in {}", library.display()))?
        .to_string_lossy()
        .into_owned();
    // Libraries live in the shared per-user store, not inside the project:
    // every project's registry points at the same ~/.carma/instruments.
    let store_dir = config::instruments_store_dir();
    std::fs::create_dir_all(&store_dir).map_err(|e| {
        format!("instruments store {}: {e}", store_dir.display())
    })?;
    // Copy with import's collision dedupe: a repeated registration of the
    // same library lands as `stem-2.clap`, never clobbering an entry some
    // other instrument (or the user) points at.
    let target = dedupe_path(&store_dir, &format!("{stem}.clap"));
    std::fs::copy(library, &target).map_err(|e| format!("copy to {}: {e}", target.display()))?;
    // The registry stores the absolute path: the host loads the entry's
    // `path` verbatim and the entry outlives the project directory.
    let stored_path = target.to_string_lossy().into_owned();
    let mut registered = Registered {
        id: String::new(),
        path: stored_path,
        plugin: plugin.map(str::to_string),
        descriptors,
    };
    let result = with_project_lock(config_path, |config| {
        let existing: Vec<String> = config
            .get("instruments")
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|e| e.get("id").and_then(|v| v.as_str()).map(str::to_string))
                    .collect()
            })
            .unwrap_or_default();
        let entry_id = match id {
            // An explicit id that already exists is a naming collision the
            // user must resolve — refuse it (an auto id would silently
            // dedupe below).
            Some(wanted) if existing.iter().any(|e| e == wanted) => {
                let _ = std::fs::remove_file(&target);
                return Err(ConfigError::InvalidJson(format!(
                    "an instrument with id {wanted} is already registered"
                )));
            }
            Some(wanted) => wanted.to_string(),
            None => dedup_id(&slugify(&stem), |candidate| {
                existing.iter().any(|e| e == candidate)
            }),
        };
        let mut instruments = config
            .get("instruments")
            .cloned()
            .unwrap_or_else(|| serde_json::json!([]));
        let arr = instruments
            .as_array_mut()
            .ok_or_else(|| ConfigError::InvalidJson("instruments is not an array".into()))?;
        let mut entry = serde_json::json!({
            "id": entry_id,
            "format": "clap",
            "path": registered.path,
        });
        if let Some(plugin) = &registered.plugin {
            entry["plugin"] = serde_json::Value::String(plugin.clone());
        }
        arr.push(entry);
        config.set("instruments", instruments)?;
        Ok(entry_id)
    });
    match result {
        Ok(entry_id) => {
            registered.id = entry_id;
            Ok(registered)
        }
        Err(e) => {
            // The document did not gain the entry: do not leave an orphan
            // library behind.
            let _ = std::fs::remove_file(&target);
            Err(match e {
                ConfigError::InvalidJson(msg) => msg,
                ConfigError::Save(msg) => format!("cannot save the project: {msg}"),
                other => format!("cannot update the project: {other}"),
            })
        }
    }
}

/// The registered `instruments[]` entries of a project.
pub fn list(config_path: &Path) -> Result<Vec<InstrumentConfig>, String> {
    let config = FileConfig::open(config_path)
        .map_err(|e| format!("not a project {}: {e}", config_path.display()))?;
    Ok(config.instruments())
}

/// A copy target in `dir` named `name` that does not already exist, by
/// appending `-2`, `-3`, … after the stem (mirrors import's collision rule).
fn dedupe_path(dir: &Path, name: &str) -> PathBuf {
    let candidate = dir.join(name);
    if !candidate.exists() {
        return candidate;
    }
    let (stem, ext) = name
        .rsplit_once('.')
        .map(|(s, e)| (s, format!(".{e}")))
        .unwrap_or((name, String::new()));
    for n in 2u32.. {
        let next = dir.join(format!("{stem}-{n}{ext}"));
        if !next.exists() {
            return next;
        }
    }
    unreachable!("the suffix space is unbounded")
}
