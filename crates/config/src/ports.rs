//! Machine-local device binding catalog: `devices/ports.json` under the carma
//! data root. Aliases map to `{device_key, device, channels}` per direction.
//! Reads never create the file; writes hold a sidecar `flock` around the
//! read-modify-write and replace the file through a temp-file rename.

#![forbid(unsafe_code)]

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use interfaces::ConfigError;
use rustix::fs::{flock, FlockOperation};
use serde_json::{json, Map, Value};

use crate::data::ports_catalog_path;

const LOCK_WAIT: Duration = Duration::from_secs(5);
const LOCK_RETRY: Duration = Duration::from_millis(10);
static TMP_SEQ: AtomicU64 = AtomicU64::new(0);

/// Which direction a catalog binding belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BindingDirection {
    Input,
    Output,
}

impl BindingDirection {
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "input" => Some(Self::Input),
            "output" => Some(Self::Output),
            _ => None,
        }
    }
}

/// One alias binding: the resolved device key, its display description, and
/// the 1-based hardware channels in use.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PortBinding {
    pub device_key: String,
    pub device: String,
    pub channels: Vec<u32>,
}

/// The full machine-local catalog, keyed by alias per direction.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PortCatalog {
    pub inputs: BTreeMap<String, PortBinding>,
    pub outputs: BTreeMap<String, PortBinding>,
}

impl PortCatalog {
    pub fn direction(&self, direction: BindingDirection) -> &BTreeMap<String, PortBinding> {
        match direction {
            BindingDirection::Input => &self.inputs,
            BindingDirection::Output => &self.outputs,
        }
    }

    pub fn direction_mut(
        &mut self,
        direction: BindingDirection,
    ) -> &mut BTreeMap<String, PortBinding> {
        match direction {
            BindingDirection::Input => &mut self.inputs,
            BindingDirection::Output => &mut self.outputs,
        }
    }

    /// Parses and validates catalog JSON; any malformed document or invalid
    /// binding is an error naming the problem.
    pub fn parse(text: &str) -> Result<Self, ConfigError> {
        let root: Value = serde_json::from_str(text)
            .map_err(|e| ConfigError::InvalidJson(format!("invalid device catalog JSON: {e}")))?;
        let object = root
            .as_object()
            .ok_or_else(|| ConfigError::InvalidJson("device catalog must be an object".into()))?;
        let mut catalog = Self::default();
        for (key, direction) in [
            ("inputs", BindingDirection::Input),
            ("outputs", BindingDirection::Output),
        ] {
            let Some(map) = object.get(key) else { continue };
            let map = map.as_object().ok_or_else(|| {
                ConfigError::InvalidJson(format!("catalog {key} must be an object"))
            })?;
            let target = catalog.direction_mut(direction);
            for (alias, binding) in map {
                if alias.is_empty() {
                    return Err(ConfigError::InvalidJson(format!(
                        "empty alias in catalog {key}"
                    )));
                }
                target.insert(alias.clone(), parse_binding(alias, binding)?);
            }
        }
        Ok(catalog)
    }

    /// Serializes the catalog in its stable `{inputs, outputs}` JSON shape.
    pub fn to_value(&self) -> Value {
        json!({
            "inputs": bindings_value(&self.inputs),
            "outputs": bindings_value(&self.outputs),
        })
    }

    /// Compact JSON printed by the `port` commands.
    pub fn to_json_string(&self) -> String {
        serde_json::to_string(&self.to_value()).unwrap_or_default()
    }
}

fn bindings_value(bindings: &BTreeMap<String, PortBinding>) -> Value {
    let mut map = Map::new();
    for (alias, binding) in bindings {
        map.insert(
            alias.clone(),
            json!({
                "device_key": binding.device_key,
                "device": binding.device,
                "channels": binding.channels,
            }),
        );
    }
    Value::Object(map)
}

fn parse_binding(alias: &str, value: &Value) -> Result<PortBinding, ConfigError> {
    let invalid =
        |reason: &str| ConfigError::InvalidJson(format!("invalid binding {alias}: {reason}"));
    let object = value
        .as_object()
        .ok_or_else(|| invalid("binding must be an object"))?;
    let device_key = object
        .get("device_key")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| invalid("device_key must be a non-empty string"))?;
    let device = object
        .get("device")
        .and_then(Value::as_str)
        .ok_or_else(|| invalid("device must be a string"))?;
    let channels = object
        .get("channels")
        .and_then(Value::as_array)
        .ok_or_else(|| invalid("channels must be an array"))?;
    let raw: Vec<Option<u64>> = channels.iter().map(Value::as_u64).collect();
    let channels = validate_channels(raw, &invalid)?;
    Ok(PortBinding {
        device_key: device_key.to_string(),
        device: device.to_string(),
        channels,
    })
}

fn validate_channels(
    raw: Vec<Option<u64>>,
    invalid: &impl Fn(&str) -> ConfigError,
) -> Result<Vec<u32>, ConfigError> {
    if raw.is_empty() {
        return Err(invalid("channels must not be empty"));
    }
    let mut channels = Vec::with_capacity(raw.len());
    for value in raw {
        let n = value
            .filter(|n| *n >= 1 && *n <= u32::MAX as u64)
            .ok_or_else(|| invalid("channels must be positive 1-based integers"))?;
        let ch = n as u32;
        if channels.contains(&ch) {
            return Err(invalid("channels must not repeat"));
        }
        channels.push(ch);
    }
    Ok(channels)
}

/// Reads the catalog at `path`; a missing file is the empty catalog. Never
/// creates the file or its directory.
pub fn read_catalog(path: &Path) -> Result<PortCatalog, ConfigError> {
    match std::fs::read_to_string(path) {
        Ok(text) => PortCatalog::parse(&text),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(PortCatalog::default()),
        Err(e) => Err(ConfigError::Io(format!(
            "read catalog {}: {e}",
            path.display()
        ))),
    }
}

/// Reads the default machine-local catalog under the data root.
pub fn load_catalog() -> Result<PortCatalog, ConfigError> {
    read_catalog(&ports_catalog_path())
}

/// Binds `alias` to `binding` in `direction`, overwriting an existing alias,
/// and returns the resulting catalog.
pub fn bind_port(
    path: &Path,
    direction: BindingDirection,
    alias: &str,
    binding: PortBinding,
) -> Result<PortCatalog, ConfigError> {
    if alias.is_empty() {
        return Err(ConfigError::InvalidJson("alias must not be empty".into()));
    }
    let object = json!({
        "device_key": binding.device_key,
        "device": binding.device,
        "channels": binding.channels,
    });
    let checked = parse_binding(alias, &object)?;
    update_catalog(path, move |catalog| {
        catalog
            .direction_mut(direction)
            .insert(alias.to_string(), checked);
        Ok(())
    })
}

/// Removes `alias` from both direction maps; errors when it is unknown.
pub fn unbind_port(path: &Path, alias: &str) -> Result<PortCatalog, ConfigError> {
    update_catalog(path, |catalog| {
        let removed_input = catalog.inputs.remove(alias).is_some();
        let removed_output = catalog.outputs.remove(alias).is_some();
        if !removed_input && !removed_output {
            return Err(ConfigError::InvalidJson(format!(
                "unknown port alias: {alias}"
            )));
        }
        Ok(())
    })
}

fn update_catalog(
    path: &Path,
    mutate: impl FnOnce(&mut PortCatalog) -> Result<(), ConfigError>,
) -> Result<PortCatalog, ConfigError> {
    let _lock = lock_open(path)?;
    let mut catalog = read_catalog(path)?;
    mutate(&mut catalog)?;
    write_atomic(path, &catalog)?;
    Ok(catalog)
}

fn lock_path_for(path: &Path) -> PathBuf {
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("ports.json");
    path.with_file_name(format!(".{name}.lock"))
}

fn lock_open(path: &Path) -> Result<LockGuard, ConfigError> {
    let dir = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    std::fs::create_dir_all(dir)
        .map_err(|e| ConfigError::Io(format!("create catalog dir {}: {e}", dir.display())))?;
    let lock_path = lock_path_for(path);
    let file = rustix::fs::open(
        &lock_path,
        rustix::fs::OFlags::CREATE | rustix::fs::OFlags::RDWR | rustix::fs::OFlags::CLOEXEC,
        rustix::fs::Mode::from(0o644),
    )
    .map_err(|e| ConfigError::Io(format!("lock {}: {e}", lock_path.display())))?;
    let deadline = Instant::now() + LOCK_WAIT;
    loop {
        match flock(&file, FlockOperation::NonBlockingLockExclusive) {
            Ok(()) => return Ok(LockGuard(file)),
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                if Instant::now() >= deadline {
                    return Err(ConfigError::Io(format!(
                        "lock {}: timed out waiting for catalog write lock",
                        lock_path.display()
                    )));
                }
            }
            Err(e) => {
                return Err(ConfigError::Io(format!(
                    "lock {}: {e}",
                    lock_path.display()
                )))
            }
        }
        std::thread::sleep(LOCK_RETRY);
    }
}

struct LockGuard(rustix::fd::OwnedFd);

impl Drop for LockGuard {
    fn drop(&mut self) {
        let _ = flock(&self.0, FlockOperation::Unlock);
    }
}

fn write_atomic(path: &Path, catalog: &PortCatalog) -> Result<(), ConfigError> {
    let text = serde_json::to_string_pretty(&catalog.to_value())
        .map_err(|e| ConfigError::InvalidJson(format!("serialize catalog: {e}")))?;
    let dir = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("ports.json");
    let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp = dir.join(format!(".{name}.tmp.{}.{seq}", std::process::id()));
    let written = (|| -> std::io::Result<()> {
        let mut file = std::fs::File::create(&tmp)?;
        use std::io::Write;
        file.write_all(text.as_bytes())?;
        file.sync_all()?;
        Ok(())
    })();
    if let Err(e) = written {
        let _ = std::fs::remove_file(&tmp);
        return Err(ConfigError::Io(format!("write catalog temp: {e}")));
    }
    if let Err(e) = std::fs::rename(&tmp, path) {
        let _ = std::fs::remove_file(&tmp);
        return Err(ConfigError::Io(format!(
            "replace catalog {}: {e}",
            path.display()
        )));
    }
    Ok(())
}
