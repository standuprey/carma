//! Global multi-turn plugin prompt drafts (`lib/plugins/drafts.json`). Drafts
//! hold editable conversation history and a fixed UI manifest; only an
//! explicit `apply` with a validated artifact creates a global plugin.

use std::path::Path;

use interfaces::ConfigError;
use serde_json::{Value, json};

use super::dedup_name;
use super::plugins::{
    PluginEntry, PluginUi, copy_artifact, load_plugins, load_plugins_structural_at, write_plugins,
};
use super::store::{check_id, check_name, entry_err, lock_open, read_entries, write_entries};
use crate::data::{drafts_catalog_path, plugins_catalog_path};

#[derive(Debug, Clone, PartialEq)]
pub struct DraftMessage {
    pub role: String,
    pub content: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct DraftEntry {
    pub id: String,
    pub name: String,
    pub base_plugin: Option<String>,
    pub messages: Vec<DraftMessage>,
    pub ui: PluginUi,
    pub state: String,
    pub plugin: Option<String>,
    pub error: Option<String>,
}

fn valid_state(state: &str) -> bool {
    matches!(state, "discussing" | "building" | "failed" | "applied")
}

impl DraftEntry {
    pub fn to_value(&self) -> Value {
        let messages: Vec<Value> = self
            .messages
            .iter()
            .map(|m| json!({ "role": m.role, "content": m.content }))
            .collect();
        json!({
            "id": self.id,
            "name": self.name,
            "base_plugin": self.base_plugin,
            "messages": messages,
            "ui": self.ui.to_value(),
            "state": self.state,
            "plugin": self.plugin,
            "error": self.error,
        })
    }

    fn parse(value: &Value, idx: usize) -> Result<Self, ConfigError> {
        let collection = "drafts";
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
        let base_plugin = match obj.get("base_plugin") {
            None | Some(Value::Null) => None,
            Some(Value::String(s)) if !s.is_empty() => Some(s.clone()),
            Some(_) => {
                return Err(entry_err(
                    collection,
                    idx,
                    "base_plugin must be null or a non-empty string",
                ));
            }
        };
        let messages_raw = obj
            .get("messages")
            .and_then(Value::as_array)
            .ok_or_else(|| entry_err(collection, idx, "messages must be an array"))?;
        let mut messages = Vec::with_capacity(messages_raw.len());
        for (mi, raw) in messages_raw.iter().enumerate() {
            let msg = raw.as_object().ok_or_else(|| {
                entry_err(
                    collection,
                    idx,
                    &format!("messages[{mi}] must be an object"),
                )
            })?;
            let role = msg.get("role").and_then(Value::as_str).ok_or_else(|| {
                entry_err(
                    collection,
                    idx,
                    &format!("messages[{mi}].role must be user or assistant"),
                )
            })?;
            if role != "user" && role != "assistant" {
                return Err(entry_err(
                    collection,
                    idx,
                    &format!("messages[{mi}].role must be user or assistant"),
                ));
            }
            let content = msg
                .get("content")
                .and_then(Value::as_str)
                .ok_or_else(|| {
                    entry_err(
                        collection,
                        idx,
                        &format!("messages[{mi}].content must be a string"),
                    )
                })?
                .to_string();
            messages.push(DraftMessage {
                role: role.to_string(),
                content,
            });
        }
        let ui_raw = obj
            .get("ui")
            .ok_or_else(|| entry_err(collection, idx, "ui is required"))?;
        let ui =
            PluginUi::parse(ui_raw).map_err(|e| entry_err(collection, idx, &format!("ui: {e}")))?;
        let state = obj
            .get("state")
            .and_then(Value::as_str)
            .ok_or_else(|| entry_err(collection, idx, "state must be a string"))?
            .to_string();
        if !valid_state(&state) {
            return Err(entry_err(
                collection,
                idx,
                "state must be discussing, building, failed or applied",
            ));
        }
        let plugin = match obj.get("plugin") {
            None | Some(Value::Null) => None,
            Some(Value::String(s)) if !s.is_empty() => Some(s.clone()),
            Some(_) => {
                return Err(entry_err(
                    collection,
                    idx,
                    "plugin must be null or a non-empty string",
                ));
            }
        };
        let error = match obj.get("error") {
            None | Some(Value::Null) => None,
            Some(Value::String(s)) => Some(s.clone()),
            Some(_) => return Err(entry_err(collection, idx, "error must be null or a string")),
        };
        Ok(Self {
            id,
            name,
            base_plugin,
            messages,
            ui,
            state,
            plugin,
            error,
        })
    }
}

fn parse_drafts(raw: Vec<Value>) -> Result<Vec<DraftEntry>, ConfigError> {
    let mut out: Vec<DraftEntry> = Vec::with_capacity(raw.len());
    for (idx, value) in raw.iter().enumerate() {
        let entry = DraftEntry::parse(value, idx)?;
        if out.iter().any(|d| d.id == entry.id) {
            return Err(entry_err(
                "drafts",
                idx,
                &format!("duplicate id {}", entry.id),
            ));
        }
        out.push(entry);
    }
    Ok(out)
}

pub(super) fn load_drafts_structural() -> Result<Vec<DraftEntry>, ConfigError> {
    parse_drafts(read_entries(&drafts_catalog_path(), "drafts")?)
}

fn write_drafts(path: &Path, drafts: &[DraftEntry]) -> Result<(), ConfigError> {
    let raw: Vec<Value> = drafts.iter().map(DraftEntry::to_value).collect();
    write_entries(path, "drafts", &raw)
}

/// Reads all drafts and checks `base_plugin` references against the global
/// plugin catalog.
pub fn load_drafts() -> Result<Vec<DraftEntry>, ConfigError> {
    let drafts = load_drafts_structural()?;
    let plugin_ids: Vec<String> = load_plugins()?.into_iter().map(|p| p.id).collect();
    for (idx, draft) in drafts.iter().enumerate() {
        if let Some(base) = &draft.base_plugin {
            if !plugin_ids.iter().any(|p| p == base) {
                return Err(entry_err(
                    "drafts",
                    idx,
                    &format!("draft {}: unknown base_plugin {base}", draft.id),
                ));
            }
        }
    }
    Ok(drafts)
}

pub fn get_draft(id: &str) -> Result<DraftEntry, ConfigError> {
    load_drafts()?
        .into_iter()
        .find(|d| d.id == id)
        .ok_or_else(|| ConfigError::InvalidJson(format!("drafts: unknown draft id {id}")))
}

fn next_draft_id(drafts: &[DraftEntry]) -> String {
    let mut n = 1u32;
    loop {
        let candidate = format!("draft-{n}");
        if !drafts.iter().any(|d| d.id == candidate) {
            return candidate;
        }
        n += 1;
    }
}

/// Starts a new draft in `discussing` state.
pub fn start_draft(
    name: Option<&str>,
    base_plugin: Option<&str>,
    ui: PluginUi,
) -> Result<DraftEntry, ConfigError> {
    let path = drafts_catalog_path();
    let _lock = lock_open(&path)?;
    let mut drafts = load_drafts_structural()?;
    if let Some(base) = base_plugin {
        let plugins = load_plugins()?;
        if !plugins.iter().any(|p| p.id == base) {
            return Err(ConfigError::InvalidJson(format!(
                "drafts: unknown base plugin {base}"
            )));
        }
    }
    let idx = drafts.len();
    let name = name.unwrap_or("Plugin Draft");
    check_name("drafts", idx, name)?;
    let entry = DraftEntry {
        id: next_draft_id(&drafts),
        name: name.to_string(),
        base_plugin: base_plugin.map(str::to_string),
        messages: Vec::new(),
        ui,
        state: "discussing".to_string(),
        plugin: None,
        error: None,
    };
    drafts.push(entry.clone());
    write_drafts(&path, &drafts)?;
    Ok(entry)
}

/// Appends one ordered message to a draft's conversation.
pub fn append_draft_message(
    id: &str,
    role: &str,
    content: &str,
) -> Result<DraftEntry, ConfigError> {
    if role != "user" && role != "assistant" {
        return Err(ConfigError::InvalidJson(format!(
            "drafts: role must be user or assistant, got {role}"
        )));
    }
    let path = drafts_catalog_path();
    let _lock = lock_open(&path)?;
    let mut drafts = load_drafts_structural()?;
    let idx = drafts
        .iter()
        .position(|d| d.id == id)
        .ok_or_else(|| ConfigError::InvalidJson(format!("drafts: unknown draft id {id}")))?;
    drafts[idx].messages.push(DraftMessage {
        role: role.to_string(),
        content: content.to_string(),
    });
    let updated = drafts[idx].clone();
    write_drafts(&path, &drafts)?;
    Ok(updated)
}

/// Edits a draft's name and/or UI manifest.
pub fn edit_draft(
    id: &str,
    name: Option<&str>,
    ui: Option<PluginUi>,
) -> Result<DraftEntry, ConfigError> {
    let path = drafts_catalog_path();
    let _lock = lock_open(&path)?;
    let mut drafts = load_drafts_structural()?;
    let idx = drafts
        .iter()
        .position(|d| d.id == id)
        .ok_or_else(|| ConfigError::InvalidJson(format!("drafts: unknown draft id {id}")))?;
    if let Some(name) = name {
        check_name("drafts", idx, name)?;
        drafts[idx].name = name.to_string();
    }
    if let Some(ui) = ui {
        drafts[idx].ui = ui;
    }
    let updated = drafts[idx].clone();
    write_drafts(&path, &drafts)?;
    Ok(updated)
}

pub fn remove_draft(id: &str) -> Result<DraftEntry, ConfigError> {
    let path = drafts_catalog_path();
    let _lock = lock_open(&path)?;
    let mut drafts = load_drafts_structural()?;
    let idx = drafts
        .iter()
        .position(|d| d.id == id)
        .ok_or_else(|| ConfigError::InvalidJson(format!("drafts: unknown draft id {id}")))?;
    let removed = drafts.remove(idx);
    write_drafts(&path, &drafts)?;
    Ok(removed)
}

/// Validates a draft's UI/artifact and explicitly applies it, creating a new
/// reusable global plugin. Invalid input changes nothing.
pub fn apply_draft<F>(
    id: &str,
    artifact: &Path,
    validate: F,
) -> Result<(PluginEntry, DraftEntry), ConfigError>
where
    F: FnOnce(&Path, &PluginUi) -> Result<(), String>,
{
    let drafts_path = drafts_catalog_path();
    let _drafts_lock = lock_open(&drafts_path)?;
    let mut drafts = load_drafts_structural()?;
    let draft_idx = drafts
        .iter()
        .position(|d| d.id == id)
        .ok_or_else(|| ConfigError::InvalidJson(format!("drafts: unknown draft id {id}")))?;
    if drafts[draft_idx].state == "applied" {
        return Err(ConfigError::InvalidJson(format!(
            "draft {id}: already applied to plugin {}",
            drafts[draft_idx].plugin.as_deref().unwrap_or("?")
        )));
    }
    let draft = drafts[draft_idx].clone();
    validate(artifact, &draft.ui).map_err(|e| {
        ConfigError::InvalidJson(format!("draft {id}: artifact {}: {e}", artifact.display()))
    })?;
    let plugins_path = plugins_catalog_path();
    let _plugins_lock = lock_open(&plugins_path)?;
    let mut plugins = load_plugins_structural_at(&plugins_path)?;
    if let Some(base) = &draft.base_plugin {
        if !plugins.iter().any(|p| p.id == *base) {
            return Err(ConfigError::InvalidJson(format!(
                "draft {id}: unknown base_plugin {base}"
            )));
        }
    }
    let plugin_id = dedup_name(&draft.name, |candidate| {
        plugins.iter().any(|p| p.id == candidate)
    });
    if plugin_id.is_empty() {
        return Err(ConfigError::InvalidJson(format!(
            "draft {id}: name has no valid plugin id characters"
        )));
    }
    let taken: Vec<String> = plugins.iter().map(|p| p.artifact.clone()).collect();
    let (installed, artifact_name) = copy_artifact(artifact, &taken).map_err(|e| {
        ConfigError::InvalidJson(format!("draft {id}: artifact {}: {e}", artifact.display()))
    })?;
    let new_plugin = PluginEntry {
        id: plugin_id.clone(),
        name: draft.name.clone(),
        artifact: artifact_name,
        derived_from: draft.base_plugin.clone(),
        ui: draft.ui.clone(),
    };
    let old_raw: Vec<Value> = plugins.iter().map(PluginEntry::to_value).collect();
    plugins.push(new_plugin.clone());
    if let Err(e) = write_plugins(&plugins_path, &plugins) {
        let _ = std::fs::remove_file(&installed);
        return Err(e);
    }
    drafts[draft_idx].state = "applied".to_string();
    drafts[draft_idx].plugin = Some(plugin_id);
    drafts[draft_idx].error = None;
    let updated = drafts[draft_idx].clone();
    if let Err(e) = write_drafts(&drafts_path, &drafts) {
        // Roll back the plugin catalog and installed artifact on draft save failure.
        let _ = write_entries(&plugins_path, "plugins", &old_raw);
        let _ = std::fs::remove_file(&installed);
        return Err(e);
    }
    Ok((new_plugin, updated))
}
