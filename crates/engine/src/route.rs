//! Routing project port aliases to `audio-io` devices through the
//! machine-local binding catalog. Plans resolve only the aliases they
//! reference, matching live devices by stable `key`.

use audio_io::{fake_devices, Device, DeviceKind, Direction};
use config::{PortBinding, PortCatalog};
use interfaces::{Config, EngineError};
use serde_json::Value;

use crate::CarmaEngine;

/// A take capture source resolved through a project input alias (a live
/// hardware input) or output alias (the live monitor of its bound sink).
pub(crate) struct ResolvedInput {
    pub device: Device,
    pub channels: Vec<u32>,
}

/// The project's declared port aliases for one direction (`ports.inputs` or
/// `ports.outputs`).
fn declared_aliases(config: &config::FileConfig, key: &str) -> Vec<String> {
    config
        .get(key)
        .and_then(Value::as_array)
        .map(|entries| {
            entries
                .iter()
                .filter_map(|p| p.get("alias").and_then(Value::as_str))
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

fn live_devices(fake: bool) -> Result<Vec<Device>, EngineError> {
    if fake {
        Ok(fake_devices())
    } else {
        CarmaEngine::list_devices()
    }
}

fn candidates(devices: &[Device], direction: Direction) -> String {
    let list: Vec<String> = devices
        .iter()
        .filter(|d| d.direction == direction && d.kind == DeviceKind::Hardware)
        .map(|d| format!("{} ({})", d.key, d.description))
        .collect();
    if list.is_empty() {
        "none".into()
    } else {
        list.join(", ")
    }
}

fn validate_channels(
    alias: &str,
    label: &str,
    binding: &PortBinding,
    device: &Device,
    direction: Direction,
    devices: &[Device],
) -> Result<(), EngineError> {
    if let Some(bad) = binding
        .channels
        .iter()
        .find(|ch| !device.hardware_channels.contains(ch))
    {
        let kind = match direction {
            Direction::Input => "inputs",
            Direction::Output => "outputs",
        };
        return Err(EngineError::Start(format!(
            "alias \"{alias}\" ({label}) requires unavailable channel {bad} on device key \"{}\" ({}); hardware channels: {:?}; live hardware {kind}: {}",
            device.key,
            device.description,
            device.hardware_channels,
            candidates(devices, direction)
        )));
    }
    Ok(())
}

fn find_device<'a>(
    alias: &str,
    label: &str,
    binding: &PortBinding,
    direction: Direction,
    devices: &'a [Device],
) -> Result<&'a Device, EngineError> {
    let found = devices.iter().find(|d| {
        d.direction == direction && d.kind == DeviceKind::Hardware && d.key == binding.device_key
    });
    if let Some(device) = found {
        return Ok(device);
    }
    let kind = match direction {
        Direction::Input => "inputs",
        Direction::Output => "outputs",
    };
    Err(EngineError::Start(format!(
        "alias \"{alias}\" ({label}) is bound to missing device key \"{}\" ({}); live hardware {kind}: {}",
        binding.device_key,
        binding.device,
        candidates(devices, direction)
    )))
}

/// Loads the default catalog, wrapping any catalog read/parse failure with
/// the route label so a malformed binding still surfaces context.
pub(crate) fn load_catalog(label: &str) -> Result<PortCatalog, EngineError> {
    config::load_catalog().map_err(|e| EngineError::Start(format!("{label}: {e}")))
}

/// Resolves a referenced output alias through the project's declared output
/// aliases and the catalog's `outputs` map.
pub(crate) fn resolve_output_device(
    config: &config::FileConfig,
    alias: &str,
    label: &str,
    fake: bool,
    catalog: &PortCatalog,
) -> Result<Device, EngineError> {
    let devices = live_devices(fake)?;
    let candidates_out = candidates(&devices, Direction::Output);
    if !declared_aliases(config, "ports.outputs")
        .iter()
        .any(|a| a == alias)
    {
        return Err(EngineError::Start(format!(
            "{label} \"{alias}\" is missing or not in ports.outputs; live hardware outputs: {candidates_out}"
        )));
    }
    let binding = catalog.outputs.get(alias).ok_or_else(|| {
        EngineError::Start(format!(
            "missing binding for output alias \"{alias}\" ({label}); live hardware outputs: {candidates_out}"
        ))
    })?;
    if binding.device_key.trim().is_empty() {
        return Err(EngineError::Start(format!(
            "output alias \"{alias}\" ({label}) has no device_key; live hardware outputs: {candidates_out}"
        )));
    }
    let device = find_device(alias, label, binding, Direction::Output, &devices)?;
    validate_channels(alias, label, binding, device, Direction::Output, &devices)?;
    Ok(device.clone())
}

/// Resolves a take input selector (`-p <alias>`, or the first declared input
/// alias when absent). An input alias captures the live hardware input bound
/// by its catalog entry; an output alias captures the live monitor of the sink
/// bound by its catalog entry, matched through `monitor_of`. An alias present
/// on both sides is an ambiguity error.
pub(crate) fn resolve_input_device(
    config: &config::FileConfig,
    requested: Option<&str>,
    fake: bool,
    catalog: &PortCatalog,
) -> Result<ResolvedInput, EngineError> {
    let declared_inputs = declared_aliases(config, "ports.inputs");
    let declared_outputs = declared_aliases(config, "ports.outputs");
    let devices = live_devices(fake)?;
    let candidates_in = candidates(&devices, Direction::Input);
    let candidates_out = candidates(&devices, Direction::Output);
    let alias = match requested {
        Some(alias) => alias.to_string(),
        None => declared_inputs
            .first()
            .cloned()
            .ok_or_else(|| EngineError::Start("project has no input ports".into()))?,
    };
    let is_declared_input = declared_inputs.iter().any(|a| a == &alias);
    let is_declared_output = declared_outputs.iter().any(|a| a == &alias);
    let input_side = is_declared_input || catalog.inputs.contains_key(&alias);
    let output_side = is_declared_output || catalog.outputs.contains_key(&alias);
    if input_side && output_side {
        return Err(EngineError::Start(format!(
            "take input alias \"{alias}\" is ambiguous: present in both input and output directions; live hardware inputs: {candidates_in}; live hardware outputs: {candidates_out}"
        )));
    }
    if is_declared_input {
        let binding = catalog.inputs.get(&alias).ok_or_else(|| {
            EngineError::Start(format!(
                "missing binding for input alias \"{alias}\"; live hardware inputs: {candidates_in}"
            ))
        })?;
        if binding.device_key.trim().is_empty() {
            return Err(EngineError::Start(format!(
                "input alias \"{alias}\" has no device_key; live hardware inputs: {candidates_in}"
            )));
        }
        let label = "input alias";
        let device = find_device(&alias, label, binding, Direction::Input, &devices)?;
        validate_channels(&alias, label, binding, device, Direction::Input, &devices)?;
        return Ok(ResolvedInput {
            device: device.clone(),
            channels: binding.channels.clone(),
        });
    }
    if is_declared_output {
        let binding = catalog.outputs.get(&alias).ok_or_else(|| {
            EngineError::Start(format!(
                "missing binding for output alias \"{alias}\"; live hardware outputs: {candidates_out}"
            ))
        })?;
        if binding.device_key.trim().is_empty() {
            return Err(EngineError::Start(format!(
                "output alias \"{alias}\" has no device_key; live hardware outputs: {candidates_out}"
            )));
        }
        let sink = devices
            .iter()
            .find(|d| {
                d.direction == Direction::Output
                    && d.kind == DeviceKind::Hardware
                    && d.key == binding.device_key
            })
            .ok_or_else(|| {
                EngineError::Start(format!(
                    "output alias \"{alias}\" is bound to missing device key \"{}\" ({}); live hardware outputs: {candidates_out}",
                    binding.device_key, binding.device
                ))
            })?;
        validate_channels(
            &alias,
            "output alias",
            binding,
            sink,
            Direction::Output,
            &devices,
        )?;
        let monitor = devices
            .iter()
            .find(|d| {
                d.direction == Direction::Input
                    && d.kind == DeviceKind::Monitor
                    && d.monitor_of.as_deref() == Some(sink.key.as_str())
            })
            .ok_or_else(|| {
                EngineError::Start(format!(
                    "output alias \"{alias}\" sink \"{}\" ({}) has no live monitor",
                    sink.key, sink.description
                ))
            })?;
        return Ok(ResolvedInput {
            device: monitor.clone(),
            channels: monitor.hardware_channels.clone(),
        });
    }
    Err(EngineError::Start(format!(
        "unknown input alias \"{alias}\"; live hardware inputs: {candidates_in}"
    )))
}

impl CarmaEngine {
    pub(crate) fn resolve_clip_output_route(
        config: &config::FileConfig,
        port_id: &str,
        fake: bool,
    ) -> Result<Device, EngineError> {
        let catalog = load_catalog("clip output port")?;
        Self::resolve_clip_output_route_with_catalog(config, port_id, fake, &catalog)
    }

    pub(crate) fn resolve_clip_output_route_with_catalog(
        config: &config::FileConfig,
        port_id: &str,
        fake: bool,
        catalog: &PortCatalog,
    ) -> Result<Device, EngineError> {
        resolve_output_device(config, port_id, "clip output port", fake, catalog)
    }
}
