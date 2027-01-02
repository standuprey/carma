//! Global sound catalog: playable sounds under `lib/sounds/`, each owning its
//! WAV beside `sounds.json`.

use std::path::Path;

use interfaces::ConfigError;
use serde_json::{json, Value};

use super::soundbanks::{load_banks_structural, validate_all};
use super::store::{
    check_gain, check_id, check_media_path, check_name, entry_err, lock_open, read_entries,
    write_entries,
};
use super::{
    check_media_facts, dedup_media_path, dedup_name, restore_media, sounds_catalog_path,
    sounds_dir, swap_media, LibraryFacts, MediaUpdate,
};

/// One `sounds[]` entry: a playable WAV, gain and optional native MIDI note.
#[derive(Debug, Clone, PartialEq)]
pub struct SoundEntry {
    pub id: String,
    pub name: String,
    pub path: String,
    pub gain: f64,
    pub note: Option<u8>,
}

impl SoundEntry {
    pub fn to_value(&self) -> Value {
        let mut obj = serde_json::Map::new();
        obj.insert("id".into(), json!(self.id));
        obj.insert("name".into(), json!(self.name));
        obj.insert("path".into(), json!(self.path));
        obj.insert("gain".into(), json!(self.gain));
        if let Some(note) = self.note {
            obj.insert("note".into(), json!(note));
        }
        Value::Object(obj)
    }

    fn parse(value: &Value, idx: usize) -> Result<Self, ConfigError> {
        let collection = "sounds";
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
        let gain = match obj.get("gain") {
            Some(Value::Number(n)) => n.as_f64().unwrap_or(f64::NAN),
            Some(_) => f64::NAN,
            None => 1.0,
        };
        check_gain(collection, idx, gain)?;
        let note = match obj.get("note") {
            None | Some(Value::Null) => None,
            Some(Value::Number(n)) => {
                let v = n
                    .as_u64()
                    .filter(|v| *v <= 127)
                    .ok_or_else(|| entry_err(collection, idx, "note must be an integer 0..=127"))?;
                Some(v as u8)
            }
            Some(_) => {
                return Err(entry_err(
                    collection,
                    idx,
                    "note must be an integer 0..=127",
                ))
            }
        };
        Ok(Self {
            id,
            name,
            path,
            gain,
            note,
        })
    }
}

fn parse_all(raw: Vec<Value>) -> Result<Vec<SoundEntry>, ConfigError> {
    let mut out: Vec<SoundEntry> = Vec::with_capacity(raw.len());
    for (idx, value) in raw.iter().enumerate() {
        let entry = SoundEntry::parse(value, idx)?;
        if out.iter().any(|e| e.id == entry.id) {
            return Err(entry_err(
                "sounds",
                idx,
                &format!("duplicate id {}", entry.id),
            ));
        }
        out.push(entry);
    }
    Ok(out)
}

/// Reads the global sound catalog.
pub fn load_sounds() -> Result<Vec<SoundEntry>, ConfigError> {
    load_sounds_at(&sounds_catalog_path())
}

pub(super) fn load_sounds_at(path: &Path) -> Result<Vec<SoundEntry>, ConfigError> {
    parse_all(read_entries(path, "sounds")?)
}

pub fn get_sound(id: &str) -> Result<SoundEntry, ConfigError> {
    load_sounds()?
        .into_iter()
        .find(|s| s.id == id)
        .ok_or_else(|| ConfigError::InvalidJson(format!("sounds: unknown sound id {id}")))
}

/// Registers a staged 48 kHz/24-bit sound WAV, moving it to a deduped
/// basename under `lib/sounds/`; removes the new file on catalog failure.
pub fn add_sound_from_temp(
    name: &str,
    explicit_id: Option<&str>,
    staged: &Path,
    desired_filename: &str,
    facts: LibraryFacts,
    gain: f64,
    note: Option<u8>,
) -> Result<SoundEntry, ConfigError> {
    let path = sounds_catalog_path();
    let _lock = lock_open(&path)?;
    let mut entries = load_sounds_at(&path)?;
    let idx = entries.len();
    check_name("sounds", idx, name)?;
    check_gain("sounds", idx, gain)?;
    if let Some(n) = note {
        if n > 127 {
            return Err(entry_err("sounds", idx, "note must be an integer 0..=127"));
        }
    }
    if facts.sample_rate != interfaces::SAMPLE_RATE || !(facts.channels == 1 || facts.channels == 2)
    {
        return Err(entry_err(
            "sounds",
            idx,
            "sound media must be a 48 kHz mono or stereo WAV",
        ));
    }
    let id = match explicit_id {
        Some(id) => {
            check_id("sounds", idx, id)?;
            if entries.iter().any(|e| e.id == id) {
                return Err(entry_err("sounds", idx, &format!("duplicate id {id}")));
            }
            id.to_string()
        }
        None => dedup_name(name, |candidate| entries.iter().any(|e| e.id == candidate)),
    };
    if id.is_empty() {
        return Err(entry_err("sounds", idx, "name has no valid id characters"));
    }
    let dir = sounds_dir();
    std::fs::create_dir_all(&dir)
        .map_err(|e| ConfigError::Io(format!("create {}: {e}", dir.display())))?;
    let taken: Vec<String> = entries.iter().map(|e| e.path.clone()).collect();
    let final_path = dedup_media_path(&dir, desired_filename, &taken);
    let final_name = final_path
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| entry_err("sounds", idx, "invalid media filename"))?
        .to_string();
    std::fs::rename(staged, &final_path)
        .map_err(|e| ConfigError::Io(format!("move sound into {}: {e}", final_path.display())))?;
    let entry = SoundEntry {
        id,
        name: name.to_string(),
        path: final_name,
        gain,
        note,
    };
    entries.push(entry.clone());
    let raw: Vec<Value> = entries.iter().map(SoundEntry::to_value).collect();
    if let Err(e) = write_entries(&path, "sounds", &raw) {
        let _ = std::fs::remove_file(&final_path);
        return Err(e);
    }
    Ok(entry)
}

/// How `sound set` changes the optional native note.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoteChange {
    Keep,
    Set(u8),
    Clear,
}

pub fn set_sound(
    id: &str,
    name: Option<&str>,
    gain: Option<f64>,
    note: NoteChange,
    media: Option<MediaUpdate>,
) -> Result<SoundEntry, ConfigError> {
    let path = sounds_catalog_path();
    let _lock = lock_open(&path)?;
    let mut entries = load_sounds_at(&path)?;
    let idx = entries
        .iter()
        .position(|e| e.id == id)
        .ok_or_else(|| ConfigError::InvalidJson(format!("sounds: unknown sound id {id}")))?;
    let mut updated = entries[idx].clone();
    if let Some(name) = name {
        check_name("sounds", idx, name)?;
        updated.name = name.to_string();
    }
    if let Some(gain) = gain {
        check_gain("sounds", idx, gain)?;
        updated.gain = gain;
    }
    match note {
        NoteChange::Keep => {}
        NoteChange::Set(n) => {
            if n > 127 {
                return Err(entry_err("sounds", idx, "note must be an integer 0..=127"));
            }
            updated.note = Some(n);
        }
        NoteChange::Clear => updated.note = None,
    }
    if let Some(media) = media {
        check_media_facts("sounds", idx, media.facts)?;
    }
    let dir = sounds_dir();
    let backup = match media {
        Some(media) => Some(swap_media(&dir, &updated.path, media.staged)?),
        None => None,
    };
    entries[idx] = updated.clone();
    let raw: Vec<Value> = entries.iter().map(SoundEntry::to_value).collect();
    if let Err(e) = write_entries(&path, "sounds", &raw) {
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

/// One soundbank whose key assignments were pruned by a sound removal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrunedAssignment {
    pub bank: String,
    pub keys: Vec<u8>,
}

/// Result of removing a sound: the removed entry plus pruned key assignments.
#[derive(Debug, Clone, PartialEq)]
pub struct RemoveSoundResult {
    pub removed: SoundEntry,
    pub pruned: Vec<PrunedAssignment>,
}

/// Removes one sound, prunes its key assignments from global soundbanks and
/// deletes the owned WAV. Derived audios are untouched.
pub fn remove_sound(id: &str) -> Result<RemoveSoundResult, ConfigError> {
    let sounds_path = sounds_catalog_path();
    let _sounds_lock = lock_open(&sounds_path)?;
    let mut sounds = load_sounds_at(&sounds_path)?;
    let pos = sounds
        .iter()
        .position(|e| e.id == id)
        .ok_or_else(|| ConfigError::InvalidJson(format!("sounds: unknown sound id {id}")))?;
    let removed = sounds[pos].clone();
    sounds.remove(pos);
    let remaining_ids: Vec<String> = sounds.iter().map(|s| s.id.clone()).collect();
    // Validate the soundbank file structurally before pruning, then prune
    // under its own lock so validation failures leave both catalogs intact.
    let banks_path = super::soundbanks_catalog_path();
    let _banks_lock = lock_open(&banks_path)?;
    let mut banks = load_banks_structural(&banks_path)?;
    let mut pruned: Vec<PrunedAssignment> = Vec::new();
    for bank in &mut banks {
        let keys: Vec<u8> = bank
            .keys
            .iter()
            .filter(|k| k.sound == id)
            .map(|k| k.key)
            .collect();
        if !keys.is_empty() {
            bank.keys.retain(|k| k.sound != id);
            pruned.push(PrunedAssignment {
                bank: bank.id.clone(),
                keys,
            });
        }
    }
    validate_all(&banks, &remaining_ids)?;
    if !pruned.is_empty() {
        let bank_raw: Vec<Value> = banks.iter().map(|b| b.to_value()).collect();
        write_entries(&banks_path, "soundbanks", &bank_raw)?;
    }
    let raw: Vec<Value> = sounds.iter().map(SoundEntry::to_value).collect();
    if let Err(e) = write_entries(&sounds_path, "sounds", &raw) {
        return Err(e);
    }
    drop(_banks_lock);
    drop(_sounds_lock);
    let file = sounds_dir().join(&removed.path);
    match std::fs::remove_file(&file) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => {
            return Err(ConfigError::Io(format!(
                "remove sound file {}: {e}",
                file.display()
            )))
        }
    }
    Ok(RemoveSoundResult { removed, pruned })
}
