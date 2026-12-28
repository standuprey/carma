//! The plugin-host side of `carma synth`: loads an `instruments[]` entry's
//! plugin file, activates its first plugin and renders midi windows through
//! it. Instruments are stateful event-stream devices, so a session is one
//! activated plugin instance that windows render through in order; the
//! daemon's transport twin drives the session protocol on the midi socket.
//!
//! [`Session`] is the format seam: one implementation per plugin format
//! (today only CLAP, via [`ClapSession`]), selected by the registry's
//! `format` value in the serve loop. The per-window note-on/off computation
//! is [`window_note_events`], format-neutral, so a later backend (VST3 or
//! another) reuses it and lands as a host-only diff.
//!
//! Loading a dynamic library is inherently unsafe (the file may run
//! constructors and expose arbitrary code), so the raw `clack-host` load is
//! confined to [`load_entry`], the only `unsafe` call in this crate.

use std::path::Path;

use clack_extensions::tail::{PluginTail, TailLength};
use clack_host::events::io::{EventBuffer, InputEvents, OutputEvents};
use clack_host::prelude::*;
use clack_host::process::audio_buffers::AudioPorts;

use crate::TimedNote;

/// The sample rate every session is activated at (the midi seam's in-process
/// rate; the daemon passes it in the session start).
const SESSION_SAMPLE_RATE: u32 = interfaces::SAMPLE_RATE;
/// The one output port's channel count; every single-out instrument exposes
/// a stereo pair (multi-port layouts are a later change).
const OUTPUT_CHANNELS: usize = interfaces::CHANNELS;
/// The host's declared maximum process block. Every window the daemon may
/// ask for stays under this ceiling, so no `process` call ever exceeds what
/// the plugin dimensioned at activation (the CLAP contract: a host must not
/// go past `max_frames_count`).
const MAX_WINDOW_FRAMES: u32 = 1 << 20;

/// Lists the plugin descriptors a `.clap` library exposes, as (id, name)
/// pairs. Used by `carma instrument add` so a human registering an external
/// library sees exactly which plugin ids they can pin with the registry's
/// `plugin` field. Loading the library runs its constructors — the caller
/// must pass a path the user chose, not an untrusted input.
pub fn list_descriptors(path: &Path) -> Result<Vec<(String, String)>, String> {
    // SAFETY: the caller passes a user-selected library path (see the docs).
    let entry =
        unsafe { load_entry(path) }.map_err(|e| format!("cannot load {}: {e}", path.display()))?;
    let factory = entry
        .get_plugin_factory()
        .ok_or_else(|| format!("{} has no plugin factory", path.display()))?;
    let mut out = Vec::new();
    for descriptor in factory.plugin_descriptors() {
        let id = descriptor
            .id()
            .map(|id| id.to_string_lossy().into_owned())
            .unwrap_or_default();
        let name = descriptor
            .name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        out.push((id, name));
    }
    Ok(out)
}

/// The host's thread-safe callback state. CLAP hosts implement shared,
/// main-thread and audio-thread handler types; this host performs no
/// host-extension calls, so each is a no-op unit.
pub(crate) struct HostShared;

impl<'a> SharedHandler<'a> for HostShared {
    fn request_restart(&self) {}
    fn request_process(&self) {}
    fn request_callback(&self) {}
}

/// The [`HostHandlers`] identity of this host.
pub(crate) struct CarmaHost;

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

/// One format-neutral note event inside a session window: a note-on or
/// note-off at a window-relative frame. Both the CLAP converter and a later
/// backend (VST3 or another) build their own event objects from the same
/// list, so the per-window event computation is written once.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct SessionNoteEvent {
    /// The event's frame, relative to the window's start.
    pub(crate) time: u32,
    pub(crate) pitch: u8,
    /// Normalized 0..=1 velocity.
    pub(crate) velocity: f64,
    /// True = note-on, false = note-off.
    pub(crate) on: bool,
}

/// Computes the note events a window `[position, position + frames)` must
/// carry, in a format-neutral shape. The plugin instance is stateful across
/// windows, so the events describe only what happens inside this window: a
/// note starting here fires its note-on; a note ending here (at or before
/// the window's last frame) fires its note-off just after its final live
/// frame. A note carried from an earlier window is never re-triggered, and a
/// note still live at the window end keeps sounding without an off, so
/// sustained notes stream across window boundaries exactly once.
///
/// `frames` must be non-zero (a session never renders an empty window).
pub(crate) fn window_note_events(
    notes: &[TimedNote],
    position: u64,
    frames: usize,
) -> Vec<SessionNoteEvent> {
    let window_end = position.saturating_add(frames as u64);
    let mut events = Vec::new();
    for note in notes {
        let start = note.start;
        let end = start.saturating_add(note.gate.max(1));
        // Strict `<`: a note ending exactly at the window's start must still
        // release here, at the window head. It is one sample past its last
        // frame — but skipping it would starve the stateful host of the
        // note-off entirely when the note completes as the window stream hits
        // its end (the take monitor's live race), leaving the voice open.
        if end < position || start >= window_end {
            continue;
        }
        let velocity = (f64::from(note.velocity) / 127.0).clamp(0.0, 1.0);
        if start >= position {
            events.push(SessionNoteEvent {
                time: (start - position).min(frames as u64 - 1) as u32,
                pitch: note.pitch,
                velocity,
                on: true,
            });
        }
        if end <= window_end {
            events.push(SessionNoteEvent {
                time: end
                    .saturating_sub(1)
                    .saturating_sub(position)
                    .min(frames as u64 - 1) as u32,
                pitch: note.pitch,
                velocity,
                on: false,
            });
        }
    }
    events
}

/// One active plugin session behind the format seam: a loaded instrument
/// that session windows render through in arrival order. A session is
/// stateful — the instrument keeps its memory between windows — so every
/// implementation renders exactly what it is fed, when it is fed.
pub(crate) trait Session {
    /// Renders one window: the notes whose spans overlap
    /// `[position, position + frames)` become the window's events, the
    /// plugin processes the block, and the stereo output is interleaved into
    /// `out`. Returns the instrument's remaining ring in frames after this
    /// window (`u64::MAX` = it never silences; 0 = no tail or rung out), so
    /// the seam can carry exactly how long a midi line must keep ringing
    /// past its last note.
    fn render_window(
        &mut self,
        notes: &[TimedNote],
        position: u64,
        frames: usize,
        out: &mut [f32],
    ) -> Result<u64, String>;
}

/// One active CLAP session: the loaded entry (kept alive so the library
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
    /// Loads the `.clap` file at `path` and instantiates the plugin `plugin`
    /// names inside it — the descriptor-selection half of the registry's
    /// `plugin` field. `None` picks the library's first descriptor (the
    /// default); a name the library does not expose is an `Err` naming it,
    /// never a silent fallback to another voice. The descriptor id is
    /// resolved against the library's own words, so a wrong `plugin` value
    /// (a typo, or a different library copied over the path) surfaces as a
    /// session error instead of loading the wrong instrument.
    pub(crate) fn load(path: &Path, plugin: Option<&str>) -> Result<Self, String> {
        // SAFETY: the serve loop resolves `path` from the project's
        // `instruments[]` registry (the user's own configuration).
        let entry = unsafe { load_entry(path) }
            .map_err(|e| format!("cannot load {}: {e}", path.display()))?;
        let factory = entry
            .get_plugin_factory()
            .ok_or_else(|| format!("{} has no plugin factory", path.display()))?;
        let descriptor = match plugin {
            Some(wanted) => factory
                .plugin_descriptors()
                .find(|d| d.id().is_some_and(|id| id.to_bytes() == wanted.as_bytes()))
                .ok_or_else(|| format!("{} exposes no plugin named {wanted}", path.display()))?,
            None => factory
                .plugin_descriptors()
                .next()
                .ok_or_else(|| format!("{} exposes no plugins", path.display()))?,
        };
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
                    max_frames_count: MAX_WINDOW_FRAMES,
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
    ) -> Result<u64, String> {
        if frames == 0 {
            return Ok(0);
        }
        let mut events = EventBuffer::new();
        for event in window_note_events(notes, position, frames) {
            let pckn = clack_host::events::Pckn::new(
                0u16,
                0u16,
                u16::from(event.pitch),
                u32::from(event.pitch),
            );
            if event.on {
                events.push(&clack_host::events::event_types::NoteOnEvent::new(
                    event.time,
                    pckn,
                    event.velocity,
                ));
            } else {
                events.push(&clack_host::events::event_types::NoteOffEvent::new(
                    event.time,
                    pckn,
                    event.velocity,
                ));
            }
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
        // The instrument's remaining ring after this window, straight from
        // its own word (the CLAP tail extension; plugins without it report no
        // tail, i.e. 0). The seam carries this out so the midi line knows
        // exactly how long to keep drawing past its last note.
        let tail = {
            let handle = self.processor.plugin_handle();
            match handle.get_extension::<PluginTail>() {
                Some(plugin_tail) => match plugin_tail.get(&handle) {
                    TailLength::Finite(frames) => u64::from(frames),
                    TailLength::Infinite => u64::MAX,
                },
                None => 0,
            }
        };
        Ok(tail)
    }
}

impl Session for ClapSession {
    fn render_window(
        &mut self,
        notes: &[TimedNote],
        position: u64,
        frames: usize,
        out: &mut [f32],
    ) -> Result<u64, String> {
        ClapSession::render_window(self, notes, position, frames, out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn note(start: u64, gate: u64) -> TimedNote {
        TimedNote {
            pitch: 60,
            velocity: 100,
            start,
            gate,
        }
    }

    #[test]
    fn a_note_starting_in_window_fires_its_on_and_off_in_window() {
        let events = window_note_events(&[note(1000, 2000)], 0, 4800);
        assert_eq!(
            events,
            vec![
                SessionNoteEvent {
                    time: 1000,
                    pitch: 60,
                    velocity: 100.0 / 127.0,
                    on: true
                },
                SessionNoteEvent {
                    time: 2999,
                    pitch: 60,
                    velocity: 100.0 / 127.0,
                    on: false
                },
            ]
        );
    }

    #[test]
    fn a_carried_note_is_not_re_triggered_and_keeps_sounding_past_the_window_end() {
        // The note started before the window: no note-on inside it. Its gate
        // ends past the window's end, so no note-off either — the voice
        // streams across the boundary, exactly once.
        let events = window_note_events(&[note(100, 100_000)], 4800, 4800);
        assert_eq!(events, vec![]);
    }

    #[test]
    fn a_note_ending_inside_the_window_fires_its_off_just_after_its_last_live_frame() {
        // The note's gate ends exactly at the window's end: the off lands on
        // the last live frame (end - 1), and the on fires at the window start.
        let events = window_note_events(&[note(0, 4800)], 0, 4800);
        assert_eq!(events.len(), 2);
        assert_eq!(
            events[0],
            SessionNoteEvent {
                time: 0,
                pitch: 60,
                velocity: 100.0 / 127.0,
                on: true
            }
        );
        assert_eq!(
            events[1],
            SessionNoteEvent {
                time: 4799,
                pitch: 60,
                velocity: 100.0 / 127.0,
                on: false
            }
        );
    }

    #[test]
    fn notes_outside_the_window_contribute_no_events() {
        assert_eq!(window_note_events(&[note(0, 100)], 4800, 4800), vec![]);
        assert_eq!(window_note_events(&[note(9600, 100)], 4800, 4800), vec![]);
    }
}
