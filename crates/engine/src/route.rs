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

fn hardware_kind(direction: Direction) -> &'static str {
    match direction {
        Direction::Input => "inputs",
        Direction::Output => "outputs",
    }
}

fn side_label(direction: Direction) -> &'static str {
    match direction {
        Direction::Input => "input alias",
        Direction::Output => "output alias",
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
        let kind = hardware_kind(direction);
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

/// Resolves one catalog binding entry against the live hardware devices of
/// `direction`: missing binding, empty `device_key`, absent live device and
/// unavailable channel subset all fail with the alias, route label and live
/// candidates.
fn resolve_binding<'a>(
    alias: &str,
    route: Option<&str>,
    direction: Direction,
    binding: Option<&'a PortBinding>,
    devices: &'a [Device],
) -> Result<(&'a PortBinding, &'a Device), EngineError> {
    let side = side_label(direction);
    let kind = hardware_kind(direction);
    let cands = candidates(devices, direction);
    let route_suffix = route.map(|r| format!(" ({r})")).unwrap_or_default();
    let label = route.unwrap_or(side);
    let binding = binding.ok_or_else(|| {
        EngineError::Start(format!(
            "missing binding for {side} \"{alias}\"{route_suffix}; live hardware {kind}: {cands}"
        ))
    })?;
    if binding.device_key.trim().is_empty() {
        return Err(EngineError::Start(format!(
            "{side} \"{alias}\"{route_suffix} has no device_key; live hardware {kind}: {cands}"
        )));
    }
    let device = devices
        .iter()
        .find(|d| {
            d.direction == direction
                && d.kind == DeviceKind::Hardware
                && d.key == binding.device_key
        })
        .ok_or_else(|| {
            EngineError::Start(format!(
                "{side} \"{alias}\"{route_suffix} is bound to missing device key \"{}\" ({}); live hardware {kind}: {cands}",
                binding.device_key, binding.device
            ))
        })?;
    validate_channels(alias, label, binding, device, direction, devices)?;
    Ok((binding, device))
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
    let (_, device) = resolve_binding(
        alias,
        Some(label),
        Direction::Output,
        catalog.outputs.get(alias),
        &devices,
    )?;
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
        let (binding, device) = resolve_binding(
            &alias,
            None,
            Direction::Input,
            catalog.inputs.get(&alias),
            &devices,
        )?;
        return Ok(ResolvedInput {
            device: device.clone(),
            channels: binding.channels.clone(),
        });
    }
    if is_declared_output {
        let (_, sink) = resolve_binding(
            &alias,
            None,
            Direction::Output,
            catalog.outputs.get(&alias),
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
