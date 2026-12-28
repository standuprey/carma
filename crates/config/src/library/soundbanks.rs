//! Global soundbank catalog: Drum and Pad key maps referencing global sounds.

use std::path::Path;

use interfaces::ConfigError;
use serde_json::{Value, json};

use super::sounds::load_sounds;
use super::store::{check_id, check_name, entry_err, lock_open, read_entries, write_entries};
use super::{dedup_name, soundbanks_catalog_path};

/// Bank type: Drum triggers distinct sounds per key; Pad pitches one sound.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BankType {
    Drum,
    Pad,
}

impl BankType {
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "drum" => Some(Self::Drum),
            "pad" => Some(Self::Pad),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Drum => "drum",
            Self::Pad => "pad",
        }
    }
}

/// One key assignment in a soundbank.
#[derive(Debug, Clone, PartialEq)]
pub struct BankKey {
    pub key: u8,
    pub sound: String,
    pub gain: f64,
    pub plugins: Vec<Value>,
}

/// One global soundbank entry.
#[derive(Debug, Clone, PartialEq)]
pub struct SoundbankEntry {
    pub id: String,
    pub name: String,
    pub kind: BankType,
    pub color: String,
    pub keys: Vec<BankKey>,
    pub plugins: Vec<Value>,
}

fn valid_color(color: &str) -> bool {
    let mut chars = color.chars();
    match chars.next() {
        Some(c) if c.is_ascii_lowercase() => {}
        _ => return false,
    }
    chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-')
}

fn parse_plugins(
    value: Option<&Value>,
    collection: &str,
    idx: usize,
    field: &str,
) -> Result<Vec<Value>, ConfigError> {
    let Some(value) = value else {
        return Ok(Vec::new());
    };
    let arr = value
        .as_array()
        .ok_or_else(|| entry_err(collection, idx, &format!("{field} must be an array")))?;
    let mut out = Vec::with_capacity(arr.len());
    let mut seen: Vec<String> = Vec::new();
    for (si, item) in arr.iter().enumerate() {
        let obj = item.as_object().ok_or_else(|| {
            entry_err(collection, idx, &format!("{field}[{si}] must be an object"))
        })?;
        let slot = obj
            .get("slot")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                entry_err(
                    collection,
                    idx,
                    &format!("{field}[{si}].slot must be a non-empty string"),
                )
            })?
            .to_string();
        if seen.iter().any(|s| s == &slot) {
            return Err(entry_err(
                collection,
                idx,
                &format!("{field}[{si}]: duplicate plugin slot {slot}"),
            ));
        }
        seen.push(slot.clone());
        let plugin = obj
            .get("plugin")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                entry_err(
                    collection,
                    idx,
                    &format!("{field}[{si}].plugin must be a non-empty string"),
                )
            })?
            .to_string();
        let state = obj
            .get("state")
            .and_then(Value::as_str)
            .filter(|s| matches!(*s, "activated" | "ready" | "loading" | "failed"))
            .ok_or_else(|| {
                entry_err(
                    collection,
                    idx,
                    &format!("{field}[{si}].state must be activated, ready, loading or failed"),
                )
            })?
            .to_string();
        out.push(json!({ "slot": slot, "plugin": plugin, "state": state }));
    }
    Ok(out)
}

impl SoundbankEntry {
    pub fn to_value(&self) -> Value {
        let keys: Vec<Value> = self
            .keys
            .iter()
            .map(|k| {
                json!({
                    "key": k.key,
                    "sound": k.sound,
                    "gain": k.gain,
                    "plugins": k.plugins,
                })
            })
            .collect();
        json!({
            "id": self.id,
            "name": self.name,
            "type": self.kind.as_str(),
            "color": self.color,
            "keys": keys,
            "plugins": self.plugins,
        })
    }

    fn parse(value: &Value, idx: usize) -> Result<Self, ConfigError> {
        let collection = "soundbanks";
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
        let kind_raw = obj
            .get("type")
            .and_then(Value::as_str)
            .ok_or_else(|| entry_err(collection, idx, "type must be \"drum\" or \"pad\""))?;
        let kind = BankType::parse(kind_raw)
            .ok_or_else(|| entry_err(collection, idx, "type must be \"drum\" or \"pad\""))?;
        let color = obj
            .get("color")
            .and_then(Value::as_str)
            .unwrap_or("gray")
            .to_string();
        if !valid_color(&color) {
            return Err(entry_err(
                collection,
                idx,
                "color must be a lowercase token matching [a-z][a-z0-9_-]*",
            ));
        }
        if obj.contains_key("instrument") {
            return Err(entry_err(
                collection,
                idx,
                "global soundbank has no project instrument field",
            ));
        }
        let keys_raw = obj
            .get("keys")
            .and_then(Value::as_array)
            .ok_or_else(|| entry_err(collection, idx, "keys must be an array"))?;
        let mut keys: Vec<BankKey> = Vec::with_capacity(keys_raw.len());
        for (ki, raw) in keys_raw.iter().enumerate() {
            let k = raw
                .as_object()
                .ok_or_else(|| entry_err(collection, idx, "keys entries must be objects"))?;
            let key = k
                .get("key")
                .and_then(Value::as_u64)
                .filter(|v| *v <= 127)
                .ok_or_else(|| {
                    entry_err(
                        collection,
                        idx,
                        &format!("keys[{ki}].key must be an integer 0..=127"),
                    )
                })? as u8;
            if keys.iter().any(|existing| existing.key == key) {
                return Err(entry_err(collection, idx, &format!("duplicate key {key}")));
            }
            let sound = k
                .get("sound")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| {
                    entry_err(
                        collection,
                        idx,
                        &format!("keys[{ki}].sound must be a non-empty string"),
                    )
                })?
                .to_string();
            let gain = match k.get("gain") {
                Some(Value::Number(n)) => n.as_f64().unwrap_or(f64::NAN),
                Some(_) => f64::NAN,
                None => 1.0,
            };
            if !gain.is_finite() || !(0.0..=4.0).contains(&gain) {
                return Err(entry_err(
                    collection,
                    idx,
                    &format!("keys[{ki}].gain must be a finite number in 0.0..=4.0"),
                ));
            }
            let plugins = parse_plugins(
                k.get("plugins"),
                collection,
                idx,
                &format!("keys[{ki}].plugins"),
            )?;
            keys.push(BankKey {
                key,
                sound,
                gain,
                plugins,
            });
        }
        let plugins = parse_plugins(obj.get("plugins"), collection, idx, "plugins")?;
        Ok(Self {
            id,
            name,
            kind,
            color,
            keys,
            plugins,
        })
    }

    /// Validates type rules against the current global sounds.
    pub fn validate_rules(&self, idx: usize, sound_ids: &[String]) -> Result<(), ConfigError> {
        let collection = "soundbanks";
        match self.kind {
            BankType::Drum => {
                if !self.plugins.is_empty() {
                    return Err(entry_err(
                        collection,
                        idx,
                        &format!("bank {}: drum bank plugins must be empty", self.id),
                    ));
                }
            }
            BankType::Pad => {
                for k in &self.keys {
                    if !k.plugins.is_empty() {
                        return Err(entry_err(
                            collection,
                            idx,
                            &format!(
                                "bank {} key {}: pad key plugins must be empty",
                                self.id, k.key
                            ),
                        ));
                    }
                }
                let mut first: Option<&str> = None;
                for k in &self.keys {
                    match first {
                        None => first = Some(&k.sound),
                        Some(s) if s != k.sound => {
                            return Err(entry_err(
                                collection,
                                idx,
                                &format!(
                                    "bank {} key {}: pad bank must reference a single sound ({} and {})",
                                    self.id, k.key, s, k.sound
                                ),
                            ));
                        }
                        _ => {}
                    }
                }
            }
        }
        for k in &self.keys {
            if !sound_ids.iter().any(|s| s == &k.sound) {
                return Err(entry_err(
                    collection,
                    idx,
                    &format!("bank {} key {}: unknown sound {}", self.id, k.key, k.sound),
                ));
            }
        }
        Ok(())
    }
}

fn parse_banks(raw: Vec<Value>) -> Result<Vec<SoundbankEntry>, ConfigError> {
    let mut out: Vec<SoundbankEntry> = Vec::with_capacity(raw.len());
    for (idx, value) in raw.iter().enumerate() {
        let mut entry = SoundbankEntry::parse(value, idx)?;
        if out.iter().any(|e| e.id == entry.id) {
            return Err(entry_err(
                "soundbanks",
                idx,
                &format!("duplicate id {}", entry.id),
            ));
        }
        entry.keys.sort_by_key(|k| k.key);
        out.push(entry);
    }
    Ok(out)
}

pub(super) fn load_banks_structural(path: &Path) -> Result<Vec<SoundbankEntry>, ConfigError> {
    parse_banks(read_entries(path, "soundbanks")?)
}

pub(super) fn validate_all(
    banks: &[SoundbankEntry],
    sound_ids: &[String],
) -> Result<(), ConfigError> {
    for (idx, bank) in banks.iter().enumerate() {
        bank.validate_rules(idx, sound_ids)?;
    }
    Ok(())
}

/// Reads and validates the global soundbank catalog against global sounds.
pub fn load_soundbanks() -> Result<Vec<SoundbankEntry>, ConfigError> {
    load_soundbanks_at(&soundbanks_catalog_path())
}

fn load_soundbanks_at(path: &Path) -> Result<Vec<SoundbankEntry>, ConfigError> {
    let banks = load_banks_structural(path)?;
    let sounds = load_sounds()?;
    let ids: Vec<String> = sounds.into_iter().map(|s| s.id).collect();
    validate_all(&banks, &ids)?;
    Ok(banks)
}

pub fn get_soundbank(id: &str) -> Result<SoundbankEntry, ConfigError> {
    load_soundbanks()?
        .into_iter()
        .find(|b| b.id == id)
        .ok_or_else(|| ConfigError::InvalidJson(format!("soundbanks: unknown soundbank id {id}")))
}

fn sound_ids() -> Result<Vec<String>, ConfigError> {
    Ok(load_sounds()?.into_iter().map(|s| s.id).collect())
}

pub(super) fn write_banks(path: &Path, banks: &[SoundbankEntry]) -> Result<(), ConfigError> {
    let raw: Vec<Value> = banks.iter().map(SoundbankEntry::to_value).collect();
    write_entries(path, "soundbanks", &raw)
}

pub fn add_soundbank(
    name: &str,
    explicit_id: Option<&str>,
    kind: BankType,
    color: Option<&str>,
) -> Result<SoundbankEntry, ConfigError> {
    let path = soundbanks_catalog_path();
    let _lock = lock_open(&path)?;
    let mut banks = load_banks_structural(&path)?;
    let idx = banks.len();
    check_name("soundbanks", idx, name)?;
    let color = color.unwrap_or("gray");
    if !valid_color(color) {
        return Err(entry_err(
            "soundbanks",
            idx,
            "color must be a lowercase token matching [a-z][a-z0-9_-]*",
        ));
    }
    let id = match explicit_id {
        Some(id) => {
            check_id("soundbanks", idx, id)?;
            if banks.iter().any(|b| b.id == id) {
                return Err(entry_err("soundbanks", idx, &format!("duplicate id {id}")));
            }
            id.to_string()
        }
        None => dedup_name(name, |candidate| banks.iter().any(|b| b.id == candidate)),
    };
    if id.is_empty() {
        return Err(entry_err(
            "soundbanks",
            idx,
            "name has no valid id characters",
        ));
    }
    let entry = SoundbankEntry {
        id,
        name: name.to_string(),
        kind,
        color: color.to_string(),
        keys: Vec::new(),
        plugins: Vec::new(),
    };
    banks.push(entry.clone());
    write_banks(&path, &banks)?;
    Ok(entry)
}

pub fn set_soundbank(
    id: &str,
    name: Option<&str>,
    kind: Option<BankType>,
    color: Option<&str>,
) -> Result<SoundbankEntry, ConfigError> {
    let path = soundbanks_catalog_path();
    let _lock = lock_open(&path)?;
    let mut banks = load_banks_structural(&path)?;
    let ids = sound_ids()?;
    let idx = banks.iter().position(|b| b.id == id).ok_or_else(|| {
        ConfigError::InvalidJson(format!("soundbanks: unknown soundbank id {id}"))
    })?;
    if let Some(name) = name {
        check_name("soundbanks", idx, name)?;
        banks[idx].name = name.to_string();
    }
    if let Some(kind) = kind {
        banks[idx].kind = kind;
    }
    if let Some(color) = color {
        if !valid_color(color) {
            return Err(entry_err(
                "soundbanks",
                idx,
                "color must be a lowercase token matching [a-z][a-z0-9_-]*",
            ));
        }
        banks[idx].color = color.to_string();
    }
    banks[idx].keys.sort_by_key(|k| k.key);
    banks[idx].validate_rules(idx, &ids)?;
    write_banks(&path, &banks)?;
    Ok(banks[idx].clone())
}

pub fn duplicate_soundbank(
    id: &str,
    name: Option<&str>,
    new_id: Option<&str>,
) -> Result<SoundbankEntry, ConfigError> {
    let path = soundbanks_catalog_path();
    let _lock = lock_open(&path)?;
    let mut banks = load_banks_structural(&path)?;
    let ids = sound_ids()?;
    let src_idx = banks.iter().position(|b| b.id == id).ok_or_else(|| {
        ConfigError::InvalidJson(format!("soundbanks: unknown soundbank id {id}"))
    })?;
    banks[src_idx].validate_rules(src_idx, &ids)?;
    let mut copy = banks[src_idx].clone();
    if let Some(name) = name {
        check_name("soundbanks", banks.len(), name)?;
        copy.name = name.to_string();
    } else {
        copy.name = format!("{} Copy", copy.name);
    }
    let idx = banks.len();
    copy.id = match new_id {
        Some(id) => {
            check_id("soundbanks", idx, id)?;
            if banks.iter().any(|b| b.id == id) {
                return Err(entry_err("soundbanks", idx, &format!("duplicate id {id}")));
            }
            id.to_string()
        }
        None => dedup_name(&copy.name, |candidate| {
            banks.iter().any(|b| b.id == candidate)
        }),
    };
    if copy.id.is_empty() {
        return Err(entry_err(
            "soundbanks",
            idx,
            "name has no valid id characters",
        ));
    }
    copy.validate_rules(idx, &ids)?;
    banks.push(copy.clone());
    write_banks(&path, &banks)?;
    Ok(copy)
}

pub fn remove_soundbank(id: &str) -> Result<SoundbankEntry, ConfigError> {
    let path = soundbanks_catalog_path();
    let _lock = lock_open(&path)?;
    let mut banks = load_banks_structural(&path)?;
    let ids = sound_ids()?;
    let idx = banks.iter().position(|b| b.id == id).ok_or_else(|| {
        ConfigError::InvalidJson(format!("soundbanks: unknown soundbank id {id}"))
    })?;
    banks[idx].validate_rules(idx, &ids)?;
    let removed = banks.remove(idx);
    write_banks(&path, &banks)?;
    Ok(removed)
}

pub fn assign_key(
    bank_id: &str,
    key: u8,
    sound: &str,
    gain: Option<f64>,
) -> Result<SoundbankEntry, ConfigError> {
    if key > 127 {
        return Err(ConfigError::InvalidJson(format!(
            "soundbanks: key must be an integer 0..=127, got {key}"
        )));
    }
    let path = soundbanks_catalog_path();
    let _lock = lock_open(&path)?;
    let mut banks = load_banks_structural(&path)?;
    let sound_ids = sound_ids()?;
    if !sound_ids.iter().any(|s| s == sound) {
        return Err(ConfigError::InvalidJson(format!(
            "soundbanks: unknown sound {sound}"
        )));
    }
    let idx = banks.iter().position(|b| b.id == bank_id).ok_or_else(|| {
        ConfigError::InvalidJson(format!("soundbanks: unknown soundbank id {bank_id}"))
    })?;
    let gain = gain.unwrap_or(1.0);
    if !gain.is_finite() || !(0.0..=4.0).contains(&gain) {
        return Err(entry_err(
            "soundbanks",
            idx,
            "gain must be a finite number in 0.0..=4.0",
        ));
    }
    let bank = &mut banks[idx];
    if let Some(existing) = bank.keys.iter_mut().find(|k| k.key == key) {
        existing.sound = sound.to_string();
        existing.gain = gain;
    } else {
        bank.keys.push(BankKey {
            key,
            sound: sound.to_string(),
            gain,
            plugins: Vec::new(),
        });
    }
    bank.keys.sort_by_key(|k| k.key);
    bank.validate_rules(idx, &sound_ids)?;
    let updated = bank.clone();
    write_banks(&path, &banks)?;
    Ok(updated)
}

pub fn unassign_key(bank_id: &str, key: u8) -> Result<SoundbankEntry, ConfigError> {
    let path = soundbanks_catalog_path();
    let _lock = lock_open(&path)?;
    let mut banks = load_banks_structural(&path)?;
    let sound_ids = sound_ids()?;
    let idx = banks.iter().position(|b| b.id == bank_id).ok_or_else(|| {
        ConfigError::InvalidJson(format!("soundbanks: unknown soundbank id {bank_id}"))
    })?;
    banks[idx].validate_rules(idx, &sound_ids)?;
    let bank = &mut banks[idx];
    let pos = bank.keys.iter().position(|k| k.key == key).ok_or_else(|| {
        entry_err(
            "soundbanks",
            idx,
            &format!("bank {bank_id} has no assignment for key {key}"),
        )
    })?;
    bank.keys.remove(pos);
    let updated = bank.clone();
    write_banks(&path, &banks)?;
    Ok(updated)
}
