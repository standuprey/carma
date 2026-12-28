//! Global audio-effect plugin catalog, fixed 240×160 UI manifests, and
//! soundbank plugin-slot operations. Soundbank chains reference global plugin
//! ids; artifact loading and parameter validation live behind a callback so
//! the config crate stays independent of the CLAP host.

use std::path::Path;

use interfaces::ConfigError;
use serde_json::{json, Value};

use super::soundbanks::{
    load_banks_structural, validate_all, write_banks, BankType, SoundbankEntry,
};
use super::store::{
    check_id, check_media_path, check_name, entry_err, lock_open, read_entries, write_entries,
};
use super::{dedup_media_path, dedup_name, soundbanks_catalog_path};
use crate::data::{plugins_catalog_path, plugins_dir};

/// A validated fixed-size plugin UI manifest.
#[derive(Debug, Clone, PartialEq)]
pub struct PluginUi {
    pub controls: Vec<UiControl>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum UiControl {
    Continuous {
        id: String,
        label: String,
        x: i64,
        y: i64,
        param: String,
        min: f64,
        max: f64,
        default: f64,
        unit: Option<String>,
    },
    Selector {
        id: String,
        label: String,
        x: i64,
        y: i64,
        param: String,
        options: Vec<String>,
        default: usize,
    },
    Monitor {
        id: String,
        label: Option<String>,
        x: i64,
        y: i64,
        width: i64,
        height: i64,
    },
}

impl UiControl {
    pub fn id(&self) -> &str {
        match self {
            Self::Continuous { id, .. } | Self::Selector { id, .. } | Self::Monitor { id, .. } => {
                id
            }
        }
    }

    fn rect(&self) -> (i64, i64, i64, i64) {
        match self {
            Self::Continuous { x, y, .. } | Self::Selector { x, y, .. } => (*x, *y, 48, 64),
            Self::Monitor {
                x,
                y,
                width,
                height,
                ..
            } => (*x, *y, *width, *height),
        }
    }
}

impl PluginUi {
    pub fn empty() -> Self {
        Self {
            controls: Vec::new(),
        }
    }

    pub fn parse(value: &Value) -> Result<Self, String> {
        let obj = value
            .as_object()
            .ok_or_else(|| "ui must be an object".to_string())?;
        let width = obj
            .get("width")
            .and_then(Value::as_i64)
            .ok_or_else(|| "ui.width must be 240".to_string())?;
        let height = obj
            .get("height")
            .and_then(Value::as_i64)
            .ok_or_else(|| "ui.height must be 160".to_string())?;
        if width != 240 || height != 160 {
            return Err(format!("ui must be fixed 240×160, got {width}×{height}"));
        }
        let controls = obj
            .get("controls")
            .and_then(Value::as_array)
            .ok_or_else(|| "ui.controls must be an array".to_string())?;
        let mut out: Vec<UiControl> = Vec::with_capacity(controls.len());
        for (idx, raw) in controls.iter().enumerate() {
            let control = parse_control(raw, idx)?;
            if out.iter().any(|c| c.id() == control.id()) {
                return Err(format!("ui control id {} is duplicated", control.id()));
            }
            check_geometry(&control)?;
            out.push(control);
        }
        for i in 0..out.len() {
            for j in (i + 1)..out.len() {
                let (ax, ay, aw, ah) = out[i].rect();
                let (bx, by, bw, bh) = out[j].rect();
                if ax < bx + bw && bx < ax + aw && ay < by + bh && by < ay + ah {
                    return Err(format!(
                        "ui controls {} and {} overlap",
                        out[i].id(),
                        out[j].id()
                    ));
                }
            }
        }
        Ok(Self { controls: out })
    }

    pub fn to_value(&self) -> Value {
        let controls: Vec<Value> = self
            .controls
            .iter()
            .map(|c| match c {
                UiControl::Continuous {
                    id,
                    label,
                    x,
                    y,
                    param,
                    min,
                    max,
                    default,
                    unit,
                } => {
                    let mut obj = serde_json::Map::new();
                    obj.insert("id".into(), json!(id));
                    obj.insert("type".into(), json!("knob"));
                    obj.insert("variant".into(), json!("continuous"));
                    obj.insert("label".into(), json!(label));
                    obj.insert("x".into(), json!(x));
                    obj.insert("y".into(), json!(y));
                    obj.insert("param".into(), json!(param));
                    obj.insert("min".into(), json!(min));
                    obj.insert("max".into(), json!(max));
                    obj.insert("default".into(), json!(default));
                    if let Some(unit) = unit {
                        obj.insert("unit".into(), json!(unit));
                    }
                    Value::Object(obj)
                }
                UiControl::Selector {
                    id,
                    label,
                    x,
                    y,
                    param,
                    options,
                    default,
                } => json!({
                    "id": id,
                    "type": "knob",
                    "variant": "selector",
                    "label": label,
                    "x": x,
                    "y": y,
                    "param": param,
                    "options": options,
                    "default": default,
                }),
                UiControl::Monitor {
                    id,
                    label,
                    x,
                    y,
                    width,
                    height,
                } => {
                    let mut obj = serde_json::Map::new();
                    obj.insert("id".into(), json!(id));
                    obj.insert("type".into(), json!("monitor"));
                    if let Some(label) = label {
                        obj.insert("label".into(), json!(label));
                    }
                    obj.insert("x".into(), json!(x));
                    obj.insert("y".into(), json!(y));
                    obj.insert("width".into(), json!(width));
                    obj.insert("height".into(), json!(height));
                    Value::Object(obj)
                }
            })
            .collect();
        json!({ "width": 240, "height": 160, "controls": controls })
    }
}

fn grid_int(obj: &serde_json::Map<String, Value>, field: &str, ctx: &str) -> Result<i64, String> {
    obj.get(field)
        .and_then(Value::as_i64)
        .ok_or_else(|| format!("{ctx}.{field} must be an integer"))
}

fn check_multiple_of_8(value: i64, field: &str, ctx: &str) -> Result<(), String> {
    if value % 8 != 0 {
        return Err(format!("{ctx}.{field} must be a multiple of 8"));
    }
    Ok(())
}

fn parse_control(raw: &Value, idx: usize) -> Result<UiControl, String> {
    let obj = raw
        .as_object()
        .ok_or_else(|| format!("ui.controls[{idx}] must be an object"))?;
    let id = obj
        .get("id")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| format!("ui.controls[{idx}].id must be a non-empty string"))?
        .to_string();
    let ctx = format!("ui control {id}");
    let kind = obj
        .get("type")
        .and_then(Value::as_str)
        .ok_or_else(|| format!("{ctx}.type must be a string"))?;
    match kind {
        "knob" => {
            let variant = obj
                .get("variant")
                .and_then(Value::as_str)
                .ok_or_else(|| format!("{ctx}.variant must be continuous or selector"))?;
            let label = obj
                .get("label")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| format!("{ctx}.label must be a non-empty string"))?
                .to_string();
            let x = grid_int(obj, "x", &ctx)?;
            let y = grid_int(obj, "y", &ctx)?;
            if obj.contains_key("width") && obj.get("width").and_then(Value::as_i64) != Some(48) {
                return Err(format!("{ctx}: continuous/selector knob is fixed 48×64"));
            }
            if obj.contains_key("height") && obj.get("height").and_then(Value::as_i64) != Some(64) {
                return Err(format!("{ctx}: continuous/selector knob is fixed 48×64"));
            }
            let param = obj
                .get("param")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| format!("{ctx}.param must be a non-empty string"))?
                .to_string();
            match variant {
                "continuous" => {
                    let min = obj
                        .get("min")
                        .and_then(Value::as_f64)
                        .filter(|v| v.is_finite())
                        .ok_or_else(|| format!("{ctx}.min must be a finite number"))?;
                    let max = obj
                        .get("max")
                        .and_then(Value::as_f64)
                        .filter(|v| v.is_finite())
                        .ok_or_else(|| format!("{ctx}.max must be a finite number"))?;
                    let default = obj
                        .get("default")
                        .and_then(Value::as_f64)
                        .filter(|v| v.is_finite())
                        .ok_or_else(|| format!("{ctx}.default must be a finite number"))?;
                    if min >= max {
                        return Err(format!("{ctx}.min must be < max"));
                    }
                    if default < min || default > max {
                        return Err(format!("{ctx}.default must be in [min, max]"));
                    }
                    let unit = match obj.get("unit") {
                        None | Some(Value::Null) => None,
                        Some(Value::String(s)) => Some(s.clone()),
                        Some(_) => return Err(format!("{ctx}.unit must be a string")),
                    };
                    Ok(UiControl::Continuous {
                        id,
                        label,
                        x,
                        y,
                        param,
                        min,
                        max,
                        default,
                        unit,
                    })
                }
                "selector" => {
                    let options_raw = obj
                        .get("options")
                        .and_then(Value::as_array)
                        .ok_or_else(|| format!("{ctx}.options must be an array"))?;
                    if !(2..=8).contains(&options_raw.len()) {
                        return Err(format!("{ctx}.options must have 2..=8 entries"));
                    }
                    let mut options = Vec::with_capacity(options_raw.len());
                    for option in options_raw {
                        let option = option
                            .as_str()
                            .ok_or_else(|| format!("{ctx}.options entries must be strings"))?
                            .to_string();
                        options.push(option);
                    }
                    let default = obj
                        .get("default")
                        .and_then(Value::as_u64)
                        .ok_or_else(|| format!("{ctx}.default must be an integer option index"))?;
                    if default as usize >= options.len() {
                        return Err(format!(
                            "{ctx}.default must be an option index 0..{}",
                            options.len() - 1
                        ));
                    }
                    Ok(UiControl::Selector {
                        id,
                        label,
                        x,
                        y,
                        param,
                        options,
                        default: default as usize,
                    })
                }
                other => Err(format!(
                    "{ctx}.variant must be continuous or selector, got {other}"
                )),
            }
        }
        "monitor" => {
            let label = match obj.get("label") {
                None | Some(Value::Null) => None,
                Some(Value::String(s)) => Some(s.clone()),
                Some(_) => return Err(format!("{ctx}.label must be a string")),
            };
            if obj.contains_key("param") {
                return Err(format!("{ctx}: monitor must not have a param"));
            }
            let x = grid_int(obj, "x", &ctx)?;
            let y = grid_int(obj, "y", &ctx)?;
            let width = grid_int(obj, "width", &ctx)?;
            let height = grid_int(obj, "height", &ctx)?;
            if width < 48 || height < 24 {
                return Err(format!("{ctx}: monitor must be at least 48×24"));
            }
            check_multiple_of_8(width, "width", &ctx)?;
            check_multiple_of_8(height, "height", &ctx)?;
            Ok(UiControl::Monitor {
                id,
                label,
                x,
                y,
                width,
                height,
            })
        }
        other => Err(format!("{ctx}.type must be knob or monitor, got {other}")),
    }
}

fn check_geometry(control: &UiControl) -> Result<(), String> {
    let ctx = format!("ui control {}", control.id());
    let (x, y, w, h) = control.rect();
    check_multiple_of_8(x, "x", &ctx)?;
    check_multiple_of_8(y, "y", &ctx)?;
    if x < 0 || y < 0 {
        return Err(format!("{ctx} must lie inside the 240×160 panel"));
    }
    if x + w > 240 || y + h > 160 {
        return Err(format!("{ctx} must lie inside the 240×160 panel"));
    }
    Ok(())
}

/// One global plugin definition.
#[derive(Debug, Clone, PartialEq)]
pub struct PluginEntry {
    pub id: String,
    pub name: String,
    pub artifact: String,
    pub derived_from: Option<String>,
    pub ui: PluginUi,
}

impl PluginEntry {
    pub fn to_value(&self) -> Value {
        json!({
            "id": self.id,
            "name": self.name,
            "artifact": self.artifact,
            "derived_from": self.derived_from,
            "ui": self.ui.to_value(),
        })
    }

    fn parse(value: &Value, idx: usize) -> Result<Self, ConfigError> {
        let collection = "plugins";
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
        let artifact = obj
            .get("artifact")
            .and_then(Value::as_str)
            .ok_or_else(|| entry_err(collection, idx, "artifact must be a string"))?
            .to_string();
        check_media_path(collection, idx, &artifact)?;
        if Path::new(&artifact).extension().and_then(|e| e.to_str()) != Some("clap") {
            return Err(entry_err(
                collection,
                idx,
                "artifact must be a .clap path relative inside lib/plugins/",
            ));
        }
        let derived_from = match obj.get("derived_from") {
            None | Some(Value::Null) => None,
            Some(Value::String(s)) if !s.is_empty() => Some(s.clone()),
            Some(_) => {
                return Err(entry_err(
                    collection,
                    idx,
                    "derived_from must be null or a non-empty string",
                ));
            }
        };
        let ui_raw = obj
            .get("ui")
            .ok_or_else(|| entry_err(collection, idx, "ui is required"))?;
        let ui =
            PluginUi::parse(ui_raw).map_err(|e| entry_err(collection, idx, &format!("ui: {e}")))?;
        Ok(Self {
            id,
            name,
            artifact,
            derived_from,
            ui,
        })
    }
}

fn parse_plugins(raw: Vec<Value>) -> Result<Vec<PluginEntry>, ConfigError> {
    let mut out: Vec<PluginEntry> = Vec::with_capacity(raw.len());
    for (idx, value) in raw.iter().enumerate() {
        let entry = PluginEntry::parse(value, idx)?;
        if out.iter().any(|e| e.id == entry.id) {
            return Err(entry_err(
                "plugins",
                idx,
                &format!("duplicate id {}", entry.id),
            ));
        }
        out.push(entry);
    }
    Ok(out)
}

pub(super) fn load_plugins_structural_at(path: &Path) -> Result<Vec<PluginEntry>, ConfigError> {
    parse_plugins(read_entries(path, "plugins")?)
}

pub(super) fn write_plugins(path: &Path, plugins: &[PluginEntry]) -> Result<(), ConfigError> {
    let raw: Vec<Value> = plugins.iter().map(PluginEntry::to_value).collect();
    write_entries(path, "plugins", &raw)
}

/// Reads and validates the global plugin catalog.
pub fn load_plugins() -> Result<Vec<PluginEntry>, ConfigError> {
    load_plugins_structural_at(&plugins_catalog_path())
}

pub fn get_plugin(id: &str) -> Result<PluginEntry, ConfigError> {
    load_plugins()?
        .into_iter()
        .find(|p| p.id == id)
        .ok_or_else(|| ConfigError::InvalidJson(format!("plugins: unknown plugin id {id}")))
}

/// Resolves a plugin definition's artifact path under `lib/plugins/`.
pub fn plugin_file(entry: &PluginEntry) -> std::path::PathBuf {
    plugins_dir().join(&entry.artifact)
}

/// Copies `src` beside the catalog with a deduped basename via temp+sync+rename.
/// Returns the final path and the catalog-relative filename.
pub(super) fn copy_artifact(
    src: &Path,
    taken_artifacts: &[String],
) -> Result<(std::path::PathBuf, String), ConfigError> {
    if !src.is_file() {
        return Err(ConfigError::InvalidJson(format!(
            "artifact {} does not exist or is not a file",
            src.display()
        )));
    }
    if Path::new(src).extension().and_then(|e| e.to_str()) != Some("clap") {
        return Err(ConfigError::InvalidJson(format!(
            "artifact {} must be a .clap file",
            src.display()
        )));
    }
    let dir = plugins_dir();
    std::fs::create_dir_all(&dir)
        .map_err(|e| ConfigError::Io(format!("create {}: {e}", dir.display())))?;
    let desired = src.file_name().and_then(|n| n.to_str()).ok_or_else(|| {
        ConfigError::InvalidJson(format!("invalid artifact filename {}", src.display()))
    })?;
    let final_path = dedup_media_path(&dir, desired, taken_artifacts);
    let final_name = final_path
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| ConfigError::InvalidJson("invalid artifact filename".into()))?
        .to_string();
    static ARTIFACT_TMP_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let seq = ARTIFACT_TMP_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let tmp = dir.join(format!(".artifact.tmp.{}.{seq}", std::process::id()));
    let written = (|| -> std::io::Result<()> {
        std::fs::copy(src, &tmp)?;
        std::fs::File::open(&tmp)?.sync_all()?;
        Ok(())
    })();
    if let Err(e) = written {
        let _ = std::fs::remove_file(&tmp);
        return Err(ConfigError::Io(format!(
            "copy artifact {}: {e}",
            src.display()
        )));
    }
    if let Err(e) = std::fs::rename(&tmp, &final_path) {
        let _ = std::fs::remove_file(&tmp);
        return Err(ConfigError::Io(format!(
            "install artifact {}: {e}",
            final_path.display()
        )));
    }
    Ok((final_path, final_name))
}

/// Duplicates a global plugin definition and its artifact without a draft.
pub fn duplicate_plugin<F>(
    id: &str,
    name: Option<&str>,
    new_id: Option<&str>,
    validate: F,
) -> Result<PluginEntry, ConfigError>
where
    F: FnOnce(&Path, &PluginUi) -> Result<(), String>,
{
    let path = plugins_catalog_path();
    let _lock = lock_open(&path)?;
    let mut plugins = load_plugins_structural_at(&path)?;
    let src_idx = plugins
        .iter()
        .position(|p| p.id == id)
        .ok_or_else(|| ConfigError::InvalidJson(format!("plugins: unknown plugin id {id}")))?;
    let source_path = plugins_dir().join(&plugins[src_idx].artifact);
    validate(&source_path, &plugins[src_idx].ui).map_err(|e| {
        ConfigError::InvalidJson(format!(
            "plugin {id}: artifact {}: {e}",
            source_path.display()
        ))
    })?;
    let mut copy = plugins[src_idx].clone();
    copy.derived_from = Some(id.to_string());
    if let Some(name) = name {
        check_name("plugins", plugins.len(), name)?;
        copy.name = name.to_string();
    } else {
        copy.name = format!("{} Copy", copy.name);
    }
    let idx = plugins.len();
    copy.id = match new_id {
        Some(id) => {
            check_id("plugins", idx, id)?;
            if plugins.iter().any(|p| p.id == id) {
                return Err(entry_err("plugins", idx, &format!("duplicate id {id}")));
            }
            id.to_string()
        }
        None => dedup_name(&copy.name, |candidate| {
            plugins.iter().any(|p| p.id == candidate)
        }),
    };
    if copy.id.is_empty() {
        return Err(entry_err("plugins", idx, "name has no valid id characters"));
    }
    let taken: Vec<String> = plugins.iter().map(|p| p.artifact.clone()).collect();
    let (installed, artifact_name) = copy_artifact(&source_path, &taken)?;
    copy.artifact = artifact_name;
    plugins.push(copy.clone());
    if let Err(e) = write_plugins(&path, &plugins) {
        let _ = std::fs::remove_file(&installed);
        return Err(e);
    }
    Ok(copy)
}

/// Removes a global plugin definition and its artifact. Refuses while a
/// soundbank slot or draft still references it, listing the references.
pub fn remove_plugin(id: &str) -> Result<PluginEntry, ConfigError> {
    let path = plugins_catalog_path();
    let _lock = lock_open(&path)?;
    let mut plugins = load_plugins_structural_at(&path)?;
    let idx = plugins
        .iter()
        .position(|p| p.id == id)
        .ok_or_else(|| ConfigError::InvalidJson(format!("plugins: unknown plugin id {id}")))?;
    let mut using_banks: Vec<String> = Vec::new();
    for bank in load_banks_structural(&soundbanks_catalog_path())? {
        let uses = bank
            .plugins
            .iter()
            .any(|p| p.get("plugin").and_then(Value::as_str) == Some(id))
            || bank.keys.iter().any(|k| {
                k.plugins
                    .iter()
                    .any(|p| p.get("plugin").and_then(Value::as_str) == Some(id))
            });
        if uses {
            using_banks.push(bank.id);
        }
    }
    let using_drafts: Vec<String> = super::drafts::load_drafts_structural()?
        .into_iter()
        .filter(|d| d.base_plugin.as_deref() == Some(id))
        .map(|d| d.id)
        .collect();
    if !using_banks.is_empty() || !using_drafts.is_empty() {
        let mut parts = Vec::new();
        if !using_banks.is_empty() {
            parts.push(format!("soundbanks: {}", using_banks.join(", ")));
        }
        if !using_drafts.is_empty() {
            parts.push(format!("drafts: {}", using_drafts.join(", ")));
        }
        return Err(ConfigError::InvalidJson(format!(
            "plugins: plugin {id} is in use by {}",
            parts.join("; ")
        )));
    }
    let removed = plugins.remove(idx);
    write_plugins(&path, &plugins)?;
    let artifact = plugins_dir().join(&removed.artifact);
    let still_used = plugins.iter().any(|p| p.artifact == removed.artifact);
    if !still_used {
        match std::fs::remove_file(&artifact) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => {
                return Err(ConfigError::Io(format!(
                    "remove plugin artifact {}: {e}",
                    artifact.display()
                )));
            }
        }
    }
    Ok(removed)
}

fn chain_slots<'a>(
    bank: &'a mut SoundbankEntry,
    bank_id: &str,
    key: Option<u8>,
    idx: usize,
) -> Result<&'a mut Vec<Value>, ConfigError> {
    match bank.kind {
        BankType::Drum => {
            let Some(key) = key else {
                return Err(entry_err(
                    "soundbanks",
                    idx,
                    &format!("bank {bank_id} is a drum bank: --key is required"),
                ));
            };
            let assignment = bank.keys.iter_mut().find(|k| k.key == key).ok_or_else(|| {
                entry_err(
                    "soundbanks",
                    idx,
                    &format!("bank {bank_id} has no assignment for key {key}"),
                )
            })?;
            Ok(&mut assignment.plugins)
        }
        BankType::Pad => {
            if key.is_some() {
                return Err(entry_err(
                    "soundbanks",
                    idx,
                    &format!("bank {bank_id} is a pad bank: --key is forbidden"),
                ));
            }
            Ok(&mut bank.plugins)
        }
    }
}

fn read_scope<'a>(
    bank: &'a SoundbankEntry,
    bank_id: &str,
    key: Option<u8>,
    idx: usize,
) -> Result<&'a [Value], ConfigError> {
    match bank.kind {
        BankType::Drum => {
            let Some(key) = key else {
                return Err(entry_err(
                    "soundbanks",
                    idx,
                    &format!("bank {bank_id} is a drum bank: --key is required"),
                ));
            };
            let assignment = bank.keys.iter().find(|k| k.key == key).ok_or_else(|| {
                entry_err(
                    "soundbanks",
                    idx,
                    &format!("bank {bank_id} has no assignment for key {key}"),
                )
            })?;
            Ok(&assignment.plugins)
        }
        BankType::Pad => {
            if key.is_some() {
                return Err(entry_err(
                    "soundbanks",
                    idx,
                    &format!("bank {bank_id} is a pad bank: --key is forbidden"),
                ));
            }
            Ok(&bank.plugins)
        }
    }
}

fn find_slot<'a>(
    slots: &'a mut [Value],
    bank_id: &str,
    key: Option<u8>,
    slot: &str,
    idx: usize,
) -> Result<&'a mut Value, ConfigError> {
    let scope = match key {
        Some(key) => format!("bank {bank_id} key {key}"),
        None => format!("bank {bank_id}"),
    };
    slots
        .iter_mut()
        .find(|p| p.get("slot").and_then(Value::as_str) == Some(slot))
        .ok_or_else(|| {
            entry_err(
                "soundbanks",
                idx,
                &format!("{scope} has no plugin slot {slot}"),
            )
        })
}

fn load_bank_for_edit(
    path: &Path,
    bank_id: &str,
) -> Result<(Vec<SoundbankEntry>, usize, Vec<String>), ConfigError> {
    let banks = load_banks_structural(path)?;
    let sound_ids: Vec<String> = super::load_sounds()?.into_iter().map(|s| s.id).collect();
    let idx = banks.iter().position(|b| b.id == bank_id).ok_or_else(|| {
        ConfigError::InvalidJson(format!("soundbanks: unknown soundbank id {bank_id}"))
    })?;
    validate_all(&banks, &sound_ids)?;
    Ok((banks, idx, sound_ids))
}

/// Adds a plugin instance slot to a Pad bank's global chain or a Drum key's
/// chain. The slot is always written; its initial state depends on whether
/// the referenced plugin artifact exists and validates.
pub fn soundbank_plugin_add<F>(
    bank_id: &str,
    plugin_id: &str,
    key: Option<u8>,
    slot: Option<&str>,
    bypass: bool,
    validate: F,
) -> Result<SoundbankEntry, ConfigError>
where
    F: Fn(&Path, &PluginUi) -> Result<(), String>,
{
    let path = soundbanks_catalog_path();
    let _lock = lock_open(&path)?;
    let (mut banks, idx, _sound_ids) = load_bank_for_edit(&path, bank_id)?;
    let plugins = load_plugins()?;
    let plugin = plugins.iter().find(|p| p.id == plugin_id).ok_or_else(|| {
        ConfigError::InvalidJson(format!("plugins: unknown plugin id {plugin_id}"))
    })?;
    {
        let bank = &mut banks[idx];
        let slots = read_scope(bank, bank_id, key, idx)?;
        if let Some(slot) = slot {
            if slot.is_empty() {
                return Err(entry_err(
                    "soundbanks",
                    idx,
                    "plugin slot must be non-empty",
                ));
            }
            if slots
                .iter()
                .any(|p| p.get("slot").and_then(Value::as_str) == Some(slot))
            {
                return Err(entry_err(
                    "soundbanks",
                    idx,
                    &format!("bank {bank_id} slot {slot} already exists in this scope"),
                ));
            }
        }
    }
    let bank = &mut banks[idx];
    let slots = chain_slots(bank, bank_id, key, idx)?;
    let slot_name = match slot {
        Some(slot) => slot.to_string(),
        None => {
            let mut n = 1u32;
            loop {
                let candidate = format!("plugin{n}");
                if !slots
                    .iter()
                    .any(|p| p.get("slot").and_then(Value::as_str) == Some(candidate.as_str()))
                {
                    break candidate;
                }
                n += 1;
            }
        }
    };
    let artifact = plugin_file(plugin);
    let state = if !artifact.is_file() {
        "loading"
    } else if validate(&artifact, &plugin.ui).is_ok() {
        if bypass {
            "ready"
        } else {
            "activated"
        }
    } else {
        "failed"
    };
    slots.push(json!({ "slot": slot_name, "plugin": plugin_id, "state": state }));
    let updated = bank.clone();
    write_banks(&path, &banks)?;
    Ok(updated)
}

pub fn soundbank_plugin_remove(
    bank_id: &str,
    slot: &str,
    key: Option<u8>,
) -> Result<SoundbankEntry, ConfigError> {
    let path = soundbanks_catalog_path();
    let _lock = lock_open(&path)?;
    let (mut banks, idx, _sound_ids) = load_bank_for_edit(&path, bank_id)?;
    let bank = &mut banks[idx];
    let slots = chain_slots(bank, bank_id, key, idx)?;
    let pos = slots
        .iter()
        .position(|p| p.get("slot").and_then(Value::as_str) == Some(slot))
        .ok_or_else(|| {
            let scope = match key {
                Some(key) => format!("bank {bank_id} key {key}"),
                None => format!("bank {bank_id}"),
            };
            entry_err(
                "soundbanks",
                idx,
                &format!("{scope} has no plugin slot {slot}"),
            )
        })?;
    slots.remove(pos);
    let updated = bank.clone();
    write_banks(&path, &banks)?;
    Ok(updated)
}

pub fn soundbank_plugin_toggle(
    bank_id: &str,
    slot: &str,
    key: Option<u8>,
    enable: bool,
) -> Result<SoundbankEntry, ConfigError> {
    let path = soundbanks_catalog_path();
    let _lock = lock_open(&path)?;
    let (mut banks, idx, _sound_ids) = load_bank_for_edit(&path, bank_id)?;
    let bank = &mut banks[idx];
    let slots = chain_slots(bank, bank_id, key, idx)?;
    let entry = find_slot(slots, bank_id, key, slot, idx)?;
    let state = entry
        .get("state")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    let next = match (enable, state.as_str()) {
        (true, "ready") => "activated",
        (false, "activated") => "ready",
        (true, other) => {
            return Err(entry_err(
                "soundbanks",
                idx,
                &format!("bank {bank_id} slot {slot} is {other}, not ready; cannot enable"),
            ));
        }
        (false, other) => {
            return Err(entry_err(
                "soundbanks",
                idx,
                &format!("bank {bank_id} slot {slot} is {other}, not activated; cannot disable"),
            ));
        }
    };
    entry["state"] = json!(next);
    let updated = bank.clone();
    write_banks(&path, &banks)?;
    Ok(updated)
}

/// Re-validates every plugin slot in a scope against its artifact.
pub fn soundbank_plugin_refresh<F>(
    bank_id: &str,
    key: Option<u8>,
    validate: F,
) -> Result<SoundbankEntry, ConfigError>
where
    F: Fn(&Path, &PluginUi) -> Result<(), String>,
{
    let path = soundbanks_catalog_path();
    let _lock = lock_open(&path)?;
    let (mut banks, idx, _sound_ids) = load_bank_for_edit(&path, bank_id)?;
    let plugins = load_plugins()?;
    let bank = &mut banks[idx];
    let slots = chain_slots(bank, bank_id, key, idx)?;
    for entry in slots.iter_mut() {
        let plugin_id = entry
            .get("plugin")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        let old_state = entry
            .get("state")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        let next = match plugins.iter().find(|p| p.id == plugin_id) {
            None => "failed".to_string(),
            Some(plugin) => {
                let artifact = plugin_file(plugin);
                if !artifact.is_file() {
                    "loading".to_string()
                } else if validate(&artifact, &plugin.ui).is_err() {
                    "failed".to_string()
                } else if old_state == "activated" || old_state == "ready" {
                    old_state
                } else {
                    "ready".to_string()
                }
            }
        };
        entry["state"] = json!(next);
    }
    let updated = bank.clone();
    write_banks(&path, &banks)?;
    Ok(updated)
}
