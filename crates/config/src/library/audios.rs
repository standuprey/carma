//! Global audio catalog: raw 48 kHz audio items under `lib/audios/`.

use std::path::Path;

use interfaces::ConfigError;
use serde_json::{json, Value};

use super::store::{
    check_id, check_media_path, check_name, entry_err, lock_open, read_entries, write_entries,
};
use super::{
    audios_catalog_path, audios_dir, check_media_facts, dedup_media_path, dedup_name,
    restore_media, swap_media, LibraryFacts, MediaUpdate,
};

/// One `audios[]` entry: raw imported/recorded audio in the global library.
#[derive(Debug, Clone, PartialEq)]
pub struct AudioEntry {
    pub id: String,
    pub name: String,
    pub path: String,
    pub sample_rate: u32,
    pub channels: u16,
    pub frames: u64,
}

impl AudioEntry {
    pub fn to_value(&self) -> Value {
        json!({
            "id": self.id,
            "name": self.name,
            "path": self.path,
            "sample_rate": self.sample_rate,
            "channels": self.channels,
            "frames": self.frames,
        })
    }

    fn parse(value: &Value, idx: usize) -> Result<Self, ConfigError> {
        let collection = "audios";
        let obj = value
            .as_object()
            .ok_or_else(|| entry_err(collection, idx, "entry must be an object"))?;
        let id = obj
            .get("id")
            .and_then(Value::as_str)
            .ok_or_else(|| entry_err(collection, idx, "id must be a string"))?
            .to_string();
        check_id(collection, idx, &id)?;
        let name = obj
            .get("name")
            .and_then(Value::as_str)
            .ok_or_else(|| entry_err(collection, idx, "name must be a string"))?
            .to_string();
        check_name(collection, idx, &name)?;
        let path = obj
            .get("path")
            .and_then(Value::as_str)
            .ok_or_else(|| entry_err(collection, idx, "path must be a string"))?
            .to_string();
        check_media_path(collection, idx, &path)?;
        let sample_rate = obj
            .get("sample_rate")
            .and_then(Value::as_u64)
            .filter(|v| *v > 0 && *v <= u32::MAX as u64)
            .ok_or_else(|| entry_err(collection, idx, "sample_rate must be a positive integer"))?
            as u32;
        let channels = obj
            .get("channels")
            .and_then(Value::as_u64)
            .filter(|v| *v > 0 && *v <= u16::MAX as u64)
            .ok_or_else(|| entry_err(collection, idx, "channels must be a positive integer"))?
            as u16;
        let frames = obj
            .get("frames")
            .and_then(Value::as_u64)
            .ok_or_else(|| entry_err(collection, idx, "frames must be an integer"))?;
        Ok(Self {
            id,
            name,
            path,
            sample_rate,
            channels,
            frames,
        })
    }
}

fn parse_all(raw: Vec<Value>) -> Result<Vec<AudioEntry>, ConfigError> {
    let mut out: Vec<AudioEntry> = Vec::with_capacity(raw.len());
    for (idx, value) in raw.iter().enumerate() {
        let entry = AudioEntry::parse(value, idx)?;
        if out.iter().any(|e| e.id == entry.id) {
            return Err(entry_err(
                "audios",
                idx,
                &format!("duplicate id {}", entry.id),
            ));
        }
        out.push(entry);
    }
    Ok(out)
}

/// Reads the global audio catalog.
pub fn load_audios() -> Result<Vec<AudioEntry>, ConfigError> {
    load_audios_at(&audios_catalog_path())
}

pub fn load_audios_at(path: &Path) -> Result<Vec<AudioEntry>, ConfigError> {
    parse_all(read_entries(path, "audios")?)
}

/// Looks up one global audio by id; an unknown id errors naming it.
pub fn get_audio(id: &str) -> Result<AudioEntry, ConfigError> {
    load_audios()?
        .into_iter()
        .find(|a| a.id == id)
        .ok_or_else(|| ConfigError::InvalidJson(format!("audios: unknown audio id {id}")))
}

/// Resolves an audio entry's file path under the global audios directory.
pub fn audio_file(entry: &AudioEntry) -> std::path::PathBuf {
    audios_dir().join(&entry.path)
}

/// Registers `staged` (a 48 kHz/24-bit WAV already written to a temp file)
/// into the global catalog, renaming it to a deduped basename under
/// `lib/audios/`. On catalog failure the new media file is removed.
pub fn add_audio_from_temp(
    name: &str,
    explicit_id: Option<&str>,
    staged: &Path,
    desired_filename: &str,
    facts: LibraryFacts,
) -> Result<AudioEntry, ConfigError> {
    let path = audios_catalog_path();
    let _lock = lock_open(&path)?;
    let mut entries = load_audios_at(&path)?;
    let idx = entries.len();
    check_name("audios", idx, name)?;
    if name.is_empty() {
        return Err(entry_err("audios", idx, "name must be non-empty"));
    }
    if facts.sample_rate != interfaces::SAMPLE_RATE || !(facts.channels == 1 || facts.channels == 2)
    {
        return Err(entry_err(
            "audios",
            idx,
            "audio media must be a 48 kHz mono or stereo WAV",
        ));
    }
    let id = match explicit_id {
        Some(id) => {
            check_id("audios", idx, id)?;
            if entries.iter().any(|e| e.id == id) {
                return Err(entry_err("audios", idx, &format!("duplicate id {id}")));
            }
            id.to_string()
        }
        None => dedup_name(name, |candidate| entries.iter().any(|e| e.id == candidate)),
    };
    if id.is_empty() {
        return Err(entry_err("audios", idx, "name has no valid id characters"));
    }
    let dir = audios_dir();
    std::fs::create_dir_all(&dir)
        .map_err(|e| ConfigError::Io(format!("create {}: {e}", dir.display())))?;
    let taken: Vec<String> = entries.iter().map(|e| e.path.clone()).collect();
    let final_path = dedup_media_path(&dir, desired_filename, &taken);
    let final_name = final_path
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| entry_err("audios", idx, "invalid media filename"))?
        .to_string();
    std::fs::rename(staged, &final_path)
        .map_err(|e| ConfigError::Io(format!("move audio into {}: {e}", final_path.display())))?;
    let entry = AudioEntry {
        id,
        name: name.to_string(),
        path: final_name,
        sample_rate: facts.sample_rate,
        channels: facts.channels,
        frames: facts.frames,
    };
    entries.push(entry.clone());
    let raw: Vec<Value> = entries.iter().map(AudioEntry::to_value).collect();
    if let Err(e) = write_entries(&path, "audios", &raw) {
        let _ = std::fs::remove_file(&final_path);
        return Err(e);
    }
    Ok(entry)
}

/// Moves an existing finalized take file into the global audio library and
/// registers it. On catalog failure the file is moved back to `source`.
pub fn move_audio_into_library(
    name: &str,
    source: &Path,
    facts: LibraryFacts,
) -> Result<AudioEntry, ConfigError> {
    let path = audios_catalog_path();
    let _lock = lock_open(&path)?;
    let mut entries = load_audios_at(&path)?;
    let idx = entries.len();
    check_name("audios", idx, name)?;
    if facts.sample_rate != interfaces::SAMPLE_RATE || !(facts.channels == 1 || facts.channels == 2)
    {
        return Err(entry_err(
            "audios",
            idx,
            "audio media must be a 48 kHz mono or stereo WAV",
        ));
    }
    let id = dedup_name(name, |candidate| entries.iter().any(|e| e.id == candidate));
    if id.is_empty() {
        return Err(entry_err("audios", idx, "name has no valid id characters"));
    }
    let dir = audios_dir();
    std::fs::create_dir_all(&dir)
        .map_err(|e| ConfigError::Io(format!("create {}: {e}", dir.display())))?;
    let desired = source
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("take.wav");
    let taken: Vec<String> = entries.iter().map(|e| e.path.clone()).collect();
    let final_path = dedup_media_path(&dir, desired, &taken);
    let final_name = final_path
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| entry_err("audios", idx, "invalid media filename"))?
        .to_string();
    if let Err(e) = std::fs::rename(source, &final_path) {
        if e.raw_os_error() != Some(18) {
            return Err(ConfigError::Io(format!(
                "move take into {}: {e}",
                final_path.display()
            )));
        }
        copy_synced(source, &final_path)?;
        std::fs::remove_file(source)
            .map_err(|e| ConfigError::Io(format!("remove moved take: {e}")))?;
    }
    let entry = AudioEntry {
        id,
        name: name.to_string(),
        path: final_name,
        sample_rate: facts.sample_rate,
        channels: facts.channels,
        frames: facts.frames,
    };
    entries.push(entry.clone());
    let raw: Vec<Value> = entries.iter().map(AudioEntry::to_value).collect();
    if let Err(e) = write_entries(&path, "audios", &raw) {
        let _ = std::fs::rename(&final_path, source);
        return Err(e);
    }
    Ok(entry)
}

fn copy_synced(src: &Path, dst: &Path) -> Result<(), ConfigError> {
    use std::io::Write;
    let bytes = std::fs::read(src).map_err(|e| ConfigError::Io(format!("read take: {e}")))?;
    let mut file =
        std::fs::File::create(dst).map_err(|e| ConfigError::Io(format!("write take: {e}")))?;
    file.write_all(&bytes)
        .map_err(|e| ConfigError::Io(format!("write take: {e}")))?;
    file.sync_all()
        .map_err(|e| ConfigError::Io(format!("sync take: {e}")))?;
    Ok(())
}

/// Updates one global audio's name and/or replaces its WAV atomically under
/// the catalog lock. Unknown ids fail naming the id; invalid input leaves the
/// catalog and media unchanged.
pub fn set_audio(
    id: &str,
    name: Option<&str>,
    media: Option<MediaUpdate>,
) -> Result<AudioEntry, ConfigError> {
    let path = audios_catalog_path();
    let _lock = lock_open(&path)?;
    let mut entries = load_audios_at(&path)?;
    let idx = entries
        .iter()
        .position(|e| e.id == id)
        .ok_or_else(|| ConfigError::InvalidJson(format!("audios: unknown audio id {id}")))?;
    if let Some(name) = name {
        check_name("audios", idx, name)?;
    }
    if let Some(media) = media {
        check_media_facts("audios", idx, media.facts)?;
    }
    let mut updated = entries[idx].clone();
    if let Some(name) = name {
        updated.name = name.to_string();
    }
    let dir = audios_dir();
    let backup = match media {
        Some(media) => {
            let backup = swap_media(&dir, &updated.path, media.staged)?;
            updated.sample_rate = media.facts.sample_rate;
            updated.channels = media.facts.channels;
            updated.frames = media.facts.frames;
            Some(backup)
        }
        None => None,
    };
    entries[idx] = updated.clone();
    let raw: Vec<Value> = entries.iter().map(AudioEntry::to_value).collect();
    if let Err(e) = write_entries(&path, "audios", &raw) {
        if let Some(backup) = &backup {
            restore_media(backup, &dir.join(&updated.path));
        }
        return Err(e);
    }
    if let Some(backup) = backup {
        let _ = std::fs::remove_file(backup);
    }
    Ok(updated)
}

/// Removes one audio entry and its owned WAV. Unknown id errors naming it.
pub fn remove_audio(id: &str) -> Result<AudioEntry, ConfigError> {
    remove_audio_at(&audios_catalog_path(), id)
}

pub fn remove_audio_at(catalog: &Path, id: &str) -> Result<AudioEntry, ConfigError> {
    let _lock = lock_open(catalog)?;
    let mut entries = load_audios_at(catalog)?;
    let pos = entries
        .iter()
        .position(|e| e.id == id)
        .ok_or_else(|| ConfigError::InvalidJson(format!("audios: unknown audio id {id}")))?;
    let removed = entries.remove(pos);
    let raw: Vec<Value> = entries.iter().map(AudioEntry::to_value).collect();
    write_entries(catalog, "audios", &raw)?;
    if let Some(dir) = catalog.parent() {
        let file = dir.join(&removed.path);
        match std::fs::remove_file(&file) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => {
                return Err(ConfigError::Io(format!(
                    "remove audio file {}: {e}",
                    file.display()
                )))
            }
        }
    }
    Ok(removed)
}

/// Deletes one catalog entry and its global WAV by id (rollback helper).
pub fn delete_audio_entry(id: &str) -> Result<(), ConfigError> {
    remove_audio(id).map(|_| ())
}

/// Rolls back a just-registered take: removes the catalog entry and moves its
/// WAV back to `original` so the take remains where the recorder wrote it.
pub fn rollback_audio_registration(entry: &AudioEntry, original: &Path) -> Result<(), ConfigError> {
    let path = audios_catalog_path();
    let _lock = lock_open(&path)?;
    let mut entries = load_audios_at(&path)?;
    let pos = entries
        .iter()
        .position(|e| e.id == entry.id)
        .ok_or_else(|| {
            ConfigError::InvalidJson(format!("audios: unknown audio id {}", entry.id))
        })?;
    let removed = entries.remove(pos);
    let raw: Vec<Value> = entries.iter().map(AudioEntry::to_value).collect();
    write_entries(&path, "audios", &raw)?;
    let file = audios_dir().join(&removed.path);
    if let Err(e) = std::fs::rename(&file, original) {
        if e.raw_os_error() == Some(18) {
            copy_synced(&file, original)?;
            let _ = std::fs::remove_file(&file);
        } else {
            return Err(ConfigError::Io(format!(
                "move take back to {}: {e}",
                original.display()
            )));
        }
    }
    Ok(())
}
