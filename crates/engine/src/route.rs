//! Routing a document's output port ids and friendly names to `audio-io`
//! devices. The document keys routing by port id; the port's `name` is the
//! device it routes to. Resolving the pair is shared by every session plan.

use audio_io::{fake_devices, Device, Direction};
use interfaces::{Config, EngineError};
use serde_json::Value;

use crate::CarmaEngine;

impl CarmaEngine {
    /// The friendly device name a routed output port id maps to via
    /// `ports.outputs` (the id is the document's routing key; the entry's
    /// `name` is the device it routes to). Errors with the given route label
    /// naming the id when no output port has it, so the shared lookup keeps
    /// each caller's distinct message.
    pub(crate) fn output_port_name(
        config: &config::FileConfig,
        id: &str,
        label: &str,
    ) -> Result<String, EngineError> {
        let outputs = config
            .get("ports.outputs")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let out_port = outputs
            .iter()
            .find(|p| p.get("id").and_then(Value::as_str) == Some(id))
            .ok_or_else(|| {
                EngineError::Start(format!("{label} {id} is missing or not in ports.outputs"))
            })?;
        Ok(out_port
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string())
    }

    pub(crate) fn resolve_clip_output_route(
        config: &config::FileConfig,
        port_id: &str,
        fake: bool,
    ) -> Result<Device, EngineError> {
        let out_name = Self::output_port_name(config, port_id, "clip output port")?;
        Self::resolve_port_device(&out_name, Direction::Output, fake)?.ok_or_else(|| {
            EngineError::Start(format!("no playback device for output port {out_name}"))
        })
    }

    /// Resolves a port's friendly name to a [`Device`] of `direction`, against
    /// the fake device surface in fake mode (so the routing resolves without a
    /// PipeWire daemon) and the real device list otherwise. `None` means the
    /// name does not match any device, an ``unresolved'' routing target.
    pub(crate) fn resolve_port_device(
        name: &str,
        direction: Direction,
        fake: bool,
    ) -> Result<Option<Device>, EngineError> {
        let list = if fake {
            fake_devices()
        } else {
            Self::list_devices()?
        };
        Ok(list
            .into_iter()
            .find(|d| d.direction == direction && (d.name == name || d.description == name)))
    }
}
