//! The CLAP plugin-host side of `carma synth`: loads an `instruments[]`
//! entry's `.clap` file, activates its first plugin and renders midi windows
//! through it. Instruments are stateful event-stream devices, so a session is
//! one activated plugin instance that windows render through in order; the
//! daemon's transport twin drives the session protocol on the midi socket.
//!
//! Loading a dynamic library is inherently unsafe (the file may run
//! constructors and expose arbitrary code), so the raw `clack-host` load is
//! confined to [`load_entry`], the only `unsafe` call in this crate.

use std::path::Path;

use clack_host::events::io::{EventBuffer, InputEvents, OutputEvents};
use clack_host::prelude::*;
use clack_host::process::audio_buffers::AudioPorts;

use crate::TimedNote;

/// The sample rate every session is activated at (the midi seam's in-process
/// rate; the daemon passes it in the session start).
const SESSION_SAMPLE_RATE: u32 = interfaces::SAMPLE_RATE;
/// The one output port's channel count; every single-out instrument exposes
/// a stereo pair (multi-port layouts are a later slice).
const OUTPUT_CHANNELS: usize = interfaces::CHANNELS;

/// The host's thread-safe callback state. CLAP hosts implement shared,
/// main-thread and audio-thread handler types; this host performs no
/// host-extension calls, so each is a no-op unit.
struct HostShared;

impl<'a> SharedHandler<'a> for HostShared {
    fn request_restart(&self) {}
    fn request_process(&self) {}
    fn request_callback(&self) {}
}

/// The [`HostHandlers`] identity of this host.
struct CarmaHost;

impl HostHandlers for CarmaHost {
    type Shared<'a> = HostShared;
    type MainThread<'a> = ();
    type AudioProcessor<'a> = ();
}

/// Loads a CLAP entry (a `.clap` dynamic library) into the process.
///
/// # Safety
///
/// Loading a dynamic library executes its constructors and exposes its code
/// to the process — running user-selected instrument code is the host's whole
/// purpose, so the risk is inherent to the feature and not a bug one `unsafe`
/// block can avoid. The caller must pass a path the user configured in the
/// project's `instruments[]` registry, never an untrusted remote input.
pub(crate) unsafe fn load_entry(
    path: &Path,
) -> Result<PluginEntry, clack_host::entry::PluginEntryError> {
    // SAFETY: the caller guarantees `path` is a user-configured registry
    // entry; see the function docs.
    unsafe { PluginEntry::load(path) }
}

/// One active plugin session: the loaded entry (kept alive so the library
/// stays mapped), the activated instance and its started audio processor.
/// Windows render through the processor in arrival order.
pub(crate) struct ClapSession {
    /// Kept alive only so the loaded library stays mapped and the instance's
    /// plugin object outlives its descriptors (never read directly).
    #[allow(dead_code)]
    entry: PluginEntry,
    /// Kept alive so the processor's plugin instance is deactivated and
    /// destroyed when the session drops (never read directly).
    #[allow(dead_code)]
    instance: PluginInstance<CarmaHost>,
    processor: StartedPluginAudioProcessor<CarmaHost>,
    /// Reused output-event buffer (the host ignores plugin-emitted events).
    out_events: EventBuffer,
}

impl ClapSession {
    /// Loads the `.clap` file at `path`, instantiates its first plugin
    /// descriptor and activates it at the in-process sample rate.
    pub(crate) fn load(path: &Path) -> Result<Self, String> {
        // SAFETY: the serve loop resolves `path` from the project's
        // `instruments[]` registry (the user's own configuration).
        let entry = unsafe { load_entry(path) }
            .map_err(|e| format!("cannot load {}: {e}", path.display()))?;
        let factory = entry
            .get_plugin_factory()
            .ok_or_else(|| format!("{} has no plugin factory", path.display()))?;
        let descriptor = factory
            .plugin_descriptors()
            .next()
            .ok_or_else(|| format!("{} exposes no plugins", path.display()))?;
        let plugin_id = descriptor
            .id()
            .ok_or_else(|| format!("{} has no plugin id", path.display()))?;
        let host_info = HostInfo::new(
            "carma",
            "carma",
            "https://github.com/standuprey/carma",
            "0.1.0",
        )
        .map_err(|e| format!("host info: {e:?}"))?;
        let mut instance =
            PluginInstance::<CarmaHost>::new(|_| HostShared, |_| (), &entry, plugin_id, &host_info)
                .map_err(|e| format!("cannot instantiate {}: {e}", path.display()))?;
        let activated = instance
            .activate(
                |_, _| (),
                PluginAudioConfiguration {
                    sample_rate: f64::from(SESSION_SAMPLE_RATE),
                    min_frames_count: 1,
                    max_frames_count: 4096,
                },
            )
            .map_err(|e| format!("cannot activate {}: {e}", path.display()))?;
        let processor = activated
            .start_processing()
            .map_err(|e| format!("cannot start {}: {e:?}", path.display()))?;
        Ok(Self {
            entry,
            instance,
            processor,
            out_events: EventBuffer::new(),
        })
    }

    /// Renders one window: notes (session-timeline frames) whose spans overlap
    /// `[position, position + frames)` become note-on/off events at their
    /// window-relative times, the plugin processes the block, and the stereo
    /// output port is interleaved into `out`.
    pub(crate) fn render_window(
        &mut self,
        notes: &[TimedNote],
        position: u64,
        frames: usize,
        out: &mut [f32],
    ) -> Result<(), String> {
        if frames == 0 {
            return Ok(());
        }
        let mut events = EventBuffer::new();
        for note in notes {
            let start = note.start;
            let end = start.saturating_add(note.gate.max(1));
            let window_end = position.saturating_add(frames as u64);
            if end <= position || start >= window_end {
                continue;
            }
            // Frames on the session timeline, rebased onto the window. A note
            // that started before the window begins fresh at its head; a note
            // whose span crosses the window end gets its off at the last
            // frame, so no inserted voice ever rings past the block.
            let on = start.saturating_sub(position).min(frames as u64 - 1) as u32;
            let relative_end = end.saturating_sub(position);
            let off = relative_end
                .saturating_sub(1)
                .clamp(u64::from(on), frames as u64 - 1) as u32;
            let velocity = (f64::from(note.velocity) / 127.0).clamp(0.0, 1.0);
            let pckn = clack_host::events::Pckn::new(
                0u16,
                0u16,
                u16::from(note.pitch),
                u32::from(note.pitch),
            );
            events.push(&clack_host::events::event_types::NoteOnEvent::new(
                on, pckn, velocity,
            ));
            events.push(&clack_host::events::event_types::NoteOffEvent::new(
                off, pckn, velocity,
            ));
        }
        let input_events = InputEvents::from_buffer(&events);
        let mut input_ports = AudioPorts::with_capacity(0, 0);
        let input_audio = input_ports.with_input_buffers(std::iter::empty::<
            AudioPortBuffer<
                std::iter::Empty<clack_host::process::audio_buffers::InputChannel<'static, f32>>,
                std::iter::Empty<clack_host::process::audio_buffers::InputChannel<'static, f64>>,
            >,
        >());
        let mut left = vec![0.0f32; frames];
        let mut right = vec![0.0f32; frames];
        let mut output_ports = AudioPorts::with_capacity(OUTPUT_CHANNELS, 1);
        let mut output_audio = output_ports.with_output_buffers([AudioPortBuffer {
            latency: 0,
            channels: AudioPortBufferType::f32_output_only(
                vec![left.as_mut_slice(), right.as_mut_slice()].into_iter(),
            ),
        }]);
        self.out_events.clear();
        let mut out_events = OutputEvents::from_buffer(&mut self.out_events);
        self.processor
            .process(
                &input_audio,
                &mut output_audio,
                &input_events,
                &mut out_events,
                None,
                None,
            )
            .map_err(|e| format!("the plugin failed to process a window: {e}"))?;
        for (frame, sample) in out
            .as_chunks_mut::<OUTPUT_CHANNELS>()
            .0
            .iter_mut()
            .enumerate()
        {
            sample[0] = left[frame];
            sample[1] = right[frame];
        }
        Ok(())
    }
}
