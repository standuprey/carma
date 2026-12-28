//! Global audio-effect CLAP processing: artifact/UI validation and ordered
//! stereo chain processing. A plugin definition's UI manifest selects the
//! first descriptor exposing one stereo main input and one stereo main output;
//! every parameter control must resolve to a CLAP parameter exposed by that
//! descriptor.

use std::ffi::CString;
use std::path::Path;

use clack_extensions::audio_ports::{AudioPortFlags, AudioPortInfoBuffer, PluginAudioPorts};
use clack_extensions::params::{ParamInfoBuffer, ParamInfoFlags, PluginParams};
use clack_host::events::event_types::ParamValueEvent;
use clack_host::events::io::{EventBuffer, InputEvents, OutputEvents};
use clack_host::prelude::*;
use clack_host::process::audio_buffers::{
    AudioPortBuffer, AudioPortBufferType, AudioPorts, InputChannel,
};
use config::library::{PluginUi, UiControl};

use crate::host::{CarmaHost, HostShared, load_entry};

const SAMPLE_RATE: u32 = interfaces::SAMPLE_RATE;
const MAX_WINDOW_FRAMES: u32 = 1 << 20;
const BLOCK_FRAMES: usize = 4096;

/// Validates that `path` loads as a stereo audio-effect plugin whose exposed
/// parameters satisfy `ui`.
pub fn validate_artifact(path: &Path, ui: &PluginUi) -> Result<(), String> {
    ClapEffect::load(path, ui).map(|_| ())
}

/// One active CLAP effect instance processing stereo audio in place.
pub struct ClapEffect {
    #[allow(dead_code)]
    entry: PluginEntry,
    #[allow(dead_code)]
    instance: PluginInstance<CarmaHost>,
    processor: StartedPluginAudioProcessor<CarmaHost>,
    out_events: EventBuffer,
    initial_params: Vec<(ClapId, f64)>,
    first_block: bool,
}

/// One parameter control resolved to a CLAP parameter id and initial value.
struct ResolvedParam {
    id: ClapId,
    value: f64,
}

impl ClapEffect {
    /// Loads the first effect descriptor in `path` and checks its ports and
    /// parameters against `ui`.
    pub fn load(path: &Path, ui: &PluginUi) -> Result<Self, String> {
        // SAFETY: path is a user-selected plugin artifact from the global
        // catalog; loading executes the plugin's constructors by design.
        let entry = unsafe { load_entry(path) }
            .map_err(|e| format!("cannot load {}: {e}", path.display()))?;
        let ids: Vec<CString> = {
            let factory = entry
                .get_plugin_factory()
                .ok_or_else(|| format!("{} has no plugin factory", path.display()))?;
            factory
                .plugin_descriptors()
                .filter_map(|d| d.id().map(|id| id.to_owned()))
                .collect()
        };
        if ids.is_empty() {
            return Err(format!("{} exposes no plugins", path.display()));
        }
        let host_info = HostInfo::new(
            "carma",
            "carma",
            "https://github.com/standuprey/carma",
            "0.1.0",
        )
        .map_err(|e| format!("host info: {e:?}"))?;
        let mut instantiate_error: Option<String> = None;
        for id in &ids {
            let mut instance = match PluginInstance::<CarmaHost>::new(
                |_| HostShared,
                |_| (),
                &entry,
                id.as_c_str(),
                &host_info,
            ) {
                Ok(instance) => instance,
                Err(e) => {
                    instantiate_error = Some(format!("cannot instantiate {}: {e}", path.display()));
                    continue;
                }
            };
            if !has_stereo_effect_ports(&mut instance)? {
                continue;
            }
            let resolved = check_ui_params(&mut instance, ui)?;
            let activated = instance
                .activate(
                    |_, _| (),
                    PluginAudioConfiguration {
                        sample_rate: f64::from(SAMPLE_RATE),
                        min_frames_count: 1,
                        max_frames_count: MAX_WINDOW_FRAMES,
                    },
                )
                .map_err(|e| format!("cannot activate {}: {e}", path.display()))?;
            let processor = activated
                .start_processing()
                .map_err(|e| format!("cannot start {}: {e:?}", path.display()))?;
            let initial_params = resolved.into_iter().map(|p| (p.id, p.value)).collect();
            return Ok(Self {
                entry,
                instance,
                processor,
                out_events: EventBuffer::new(),
                initial_params,
                first_block: true,
            });
        }
        if let Some(error) = instantiate_error {
            return Err(error);
        }
        Err(format!(
            "{} has no descriptor exposing a stereo main input and stereo main output",
            path.display()
        ))
    }

    /// Processes one interleaved stereo buffer in place, preserving plugin
    /// state across calls.
    pub fn process(&mut self, audio: &mut [f32]) -> Result<(), String> {
        let total_frames = audio.len() / 2;
        let mut offset = 0usize;
        while offset < total_frames {
            let frames = (total_frames - offset).min(BLOCK_FRAMES);
            let start = offset * 2;
            let end = start + frames * 2;
            let chunk = &mut audio[start..end];
            let mut in_left = Vec::with_capacity(frames);
            let mut in_right = Vec::with_capacity(frames);
            for frame in chunk.as_chunks::<2>().0 {
                in_left.push(frame[0]);
                in_right.push(frame[1]);
            }
            let mut out_left = vec![0.0f32; frames];
            let mut out_right = vec![0.0f32; frames];
            {
                let mut input_ports = AudioPorts::with_capacity(2, 1);
                let input_audio = input_ports.with_input_buffers([AudioPortBuffer {
                    latency: 0,
                    channels: AudioPortBufferType::f32_input_only(
                        [
                            InputChannel::from_buffer(&mut in_left[..], false),
                            InputChannel::from_buffer(&mut in_right[..], false),
                        ]
                        .into_iter(),
                    ),
                }]);
                let mut output_ports = AudioPorts::with_capacity(2, 1);
                let mut output_audio = output_ports.with_output_buffers([AudioPortBuffer {
                    latency: 0,
                    channels: AudioPortBufferType::f32_output_only(
                        [out_left.as_mut_slice(), out_right.as_mut_slice()].into_iter(),
                    ),
                }]);
                let mut events = EventBuffer::new();
                if self.first_block {
                    for (id, value) in &self.initial_params {
                        events.push(&ParamValueEvent::new(
                            0,
                            *id,
                            Pckn::new(0u16, 0u16, 0u16, 0u32),
                            *value,
                        ));
                    }
                }
                let input_events = InputEvents::from_buffer(&events);
                self.out_events.clear();
                let mut output_events = OutputEvents::from_buffer(&mut self.out_events);
                self.processor
                    .process(
                        &input_audio,
                        &mut output_audio,
                        &input_events,
                        &mut output_events,
                        None,
                        None,
                    )
                    .map_err(|e| format!("effect failed to process a block: {e}"))?;
            }
            self.first_block = false;
            for (i, frame) in chunk.as_chunks_mut::<2>().0.iter_mut().enumerate() {
                frame[0] = out_left[i];
                frame[1] = out_right[i];
            }
            offset += frames;
        }
        Ok(())
    }
}

fn has_stereo_effect_ports(instance: &mut PluginInstance<CarmaHost>) -> Result<bool, String> {
    let handle = instance.plugin_handle();
    let Some(ports) = handle.get_extension::<PluginAudioPorts>() else {
        return Ok(false);
    };
    if ports.count(&handle, true) != 1 || ports.count(&handle, false) != 1 {
        return Ok(false);
    }
    let mut in_buf = AudioPortInfoBuffer::new();
    let Some(input) = ports.get(&handle, 0, true, &mut in_buf) else {
        return Ok(false);
    };
    if !input.flags.contains(AudioPortFlags::IS_MAIN) || input.channel_count != 2 {
        return Ok(false);
    }
    let mut out_buf = AudioPortInfoBuffer::new();
    let Some(output) = ports.get(&handle, 0, false, &mut out_buf) else {
        return Ok(false);
    };
    Ok(output.flags.contains(AudioPortFlags::IS_MAIN) && output.channel_count == 2)
}

struct ParamDesc {
    id: ClapId,
    flags: ParamInfoFlags,
    name: String,
    min: f64,
    max: f64,
}

fn check_ui_params(
    instance: &mut PluginInstance<CarmaHost>,
    ui: &PluginUi,
) -> Result<Vec<ResolvedParam>, String> {
    let handle = instance.plugin_handle();
    let params_ext = handle.get_extension::<PluginParams>();
    let mut descs = Vec::new();
    if let Some(params) = params_ext {
        let count = params.count(&handle);
        for index in 0..count {
            let mut buf = ParamInfoBuffer::new();
            if let Some(info) = params.get_info(&handle, index, &mut buf) {
                descs.push(ParamDesc {
                    id: info.id,
                    flags: info.flags,
                    name: String::from_utf8_lossy(info.name).into_owned(),
                    min: info.min_value,
                    max: info.max_value,
                });
            }
        }
    }
    let mut resolved = Vec::new();
    for control in &ui.controls {
        match control {
            UiControl::Monitor { .. } => {}
            UiControl::Continuous {
                id,
                param,
                min,
                max,
                default,
                ..
            } => {
                let desc = descs
                    .iter()
                    .find(|d| d.name == *param || d.id.get().to_string() == *param)
                    .ok_or_else(|| {
                        format!("control {id}: parameter {param} is not exposed by the artifact")
                    })?;
                let eps = 1e-9;
                if *min < desc.min - eps
                    || *max > desc.max + eps
                    || *default < desc.min - eps
                    || *default > desc.max + eps
                {
                    return Err(format!(
                        "control {id}: parameter {param} range [{min}, {max}] default {default} is outside the artifact range [{}, {}]",
                        desc.min, desc.max
                    ));
                }
                resolved.push(ResolvedParam {
                    id: desc.id,
                    value: *default,
                });
            }
            UiControl::Selector {
                id,
                param,
                options,
                default,
                ..
            } => {
                let desc = descs
                    .iter()
                    .find(|d| d.name == *param || d.id.get().to_string() == *param)
                    .ok_or_else(|| {
                        format!("control {id}: parameter {param} is not exposed by the artifact")
                    })?;
                if !desc.flags.contains(ParamInfoFlags::IS_STEPPED) {
                    return Err(format!(
                        "control {id}: parameter {param} is not stepped in the artifact"
                    ));
                }
                let spans = (desc.max - desc.min).round() as i64;
                let count = spans + 1;
                if count != options.len() as i64 {
                    return Err(format!(
                        "control {id}: parameter {param} has {count} steps but {} options",
                        options.len()
                    ));
                }
                resolved.push(ResolvedParam {
                    id: desc.id,
                    value: desc.min + *default as f64,
                });
            }
        }
    }
    Ok(resolved)
}
