//! The in-repo test CLAP instrument: the tone voice as a tiny CLAP plugin, so
//! the plugin host has a real `.clap` entry to load in CI. It is a plain
//! polyphonic sine voice — one sine per held note, velocity as gain — with no
//! envelope and no parameters, so a host renders known audio headless and a
//! fresh plugin instance reproduces an identical window for the same note
//! events. A voice's phase advances continuously across process calls, like a
//! real oscillator, so a host that re-fires note-ons for carried notes is
//! audible as a phase reset/retrigger.
//!
//! This crate exists only for tests and the future tone-equivalence work
//! that upgrades it to byte-match the in-process double; nothing in the
//! shipped audio path depends on it.

use clack_extensions::audio_ports::{
    AudioPortFlags, AudioPortInfo, AudioPortInfoWriter, AudioPortType, PluginAudioPortsImpl,
};
use clack_plugin::events::spaces::{CoreEventSpace, EventSpaceId};
use clack_plugin::events::Match;
use clack_plugin::prelude::*;
use clack_plugin::utils::ClapId;

/// The equal-tempered frequency of a MIDI note number (A4 = 69 is 440 Hz).
fn frequency(pitch: u8) -> f64 {
    440.0 * 2f64.powf((i32::from(pitch) - 69) as f64 / 12.0)
}

/// One held voice: the note's key, its velocity as gain, the sample
/// (window-relative) its note-off arrives (after which it stays silent), and
/// its sine phase at the next block's start.
struct Voice {
    pitch: u8,
    gain: f64,
    off: Option<u32>,
    phase: f64,
}

/// The audio-thread DSP: the held voices rendered into this block.
struct ToneProcessor {
    voices: Vec<Voice>,
}

impl ToneProcessor {
    fn new() -> Self {
        Self { voices: Vec::new() }
    }
}

impl<'a> PluginAudioProcessor<'a, (), ToneMainThread> for ToneProcessor {
    fn activate(
        _host: HostAudioProcessorHandle<'a>,
        _main_thread: &ToneMainThread,
        _shared: &'a (),
        _config: PluginAudioConfiguration,
    ) -> Result<Self, PluginError> {
        Ok(Self::new())
    }

    fn process(
        &mut self,
        _process: Process,
        mut audio: Audio,
        events: Events,
    ) -> Result<ProcessStatus, PluginError> {
        for event in events.input.iter() {
            let Some(space) = event.as_event_space(EventSpaceId::core()) else {
                continue;
            };
            match space {
                CoreEventSpace::NoteOn(note_on) => {
                    if let Match::Specific(key) = note_on.pckn().key {
                        self.voices.push(Voice {
                            pitch: key as u8,
                            gain: note_on.velocity(),
                            off: None,
                            phase: 0.0,
                        });
                    }
                }
                CoreEventSpace::NoteOff(note_off) => {
                    if let Match::Specific(key) = note_off.pckn().key {
                        let key = key as u8;
                        // The matching note ends at the off event's sample.
                        for voice in self.voices.iter_mut().filter(|v| v.pitch == key) {
                            voice.off = Some(note_off.time());
                        }
                    }
                }
                _ => {}
            }
        }
        let Some(mut port) = audio.output_port(0) else {
            return Ok(ProcessStatus::Continue);
        };
        let Ok(channels) = port.channels() else {
            return Ok(ProcessStatus::Continue);
        };
        let Some(mut channels) = channels.into_f32() else {
            return Ok(ProcessStatus::Continue);
        };
        let frames = channels.frames_count() as usize;
        if frames == 0 {
            return Ok(ProcessStatus::Continue);
        }
        let mut mixed = vec![0.0f32; frames];
        let block_frames = frames as f64;
        for (i, sample) in mixed.iter_mut().enumerate() {
            let frame = i as u32;
            for voice in &self.voices {
                let released = voice.off.is_some_and(|off| frame >= off);
                if released {
                    continue;
                }
                let phase = voice.phase
                    + std::f64::consts::TAU * frequency(voice.pitch) * i as f64 / 48_000.0;
                *sample += (voice.gain * phase.sin()) as f32;
            }
        }
        for channel in 0..channels.channel_count() {
            if let Some(samples) = channels.channel_mut(channel) {
                samples.copy_from_slice(&mixed);
            }
        }
        // Voices released inside this block are done; held voices (no off, or
        // an off past the block) persist into the next block with their phase
        // advanced, so a held note keeps a continuous sine across windows.
        for v in &mut self.voices {
            if v.off.is_none_or(|off| off >= frames as u32) {
                v.phase += std::f64::consts::TAU * frequency(v.pitch) * block_frames / 48_000.0;
            }
        }
        self.voices
            .retain(|v| v.off.is_none_or(|off| off >= frames as u32));
        Ok(ProcessStatus::Continue)
    }
}

/// The plugin's main-thread side, which declares the one stereo output port.
struct ToneMainThread;

impl PluginMainThread<'_, ()> for ToneMainThread {}

impl PluginAudioPortsImpl for ToneMainThread {
    fn count(&self, is_input: bool) -> u32 {
        u32::from(!is_input)
    }

    fn get(&self, index: u32, is_input: bool, writer: &mut AudioPortInfoWriter) {
        if is_input || index != 0 {
            return;
        }
        writer.set(&AudioPortInfo {
            id: ClapId::new(0),
            name: b"out",
            flags: AudioPortFlags::IS_MAIN,
            channel_count: 2,
            port_type: Some(AudioPortType::STEREO),
            in_place_pair: None,
        });
    }
}

/// The plugin type tying the pieces together.
struct ToneClap;

impl Plugin for ToneClap {
    type AudioProcessor<'a> = ToneProcessor;
    type Shared<'a> = ();
    type MainThread<'a> = ToneMainThread;
}

impl DefaultPluginFactory for ToneClap {
    fn get_descriptor() -> PluginDescriptor {
        use clack_plugin::plugin::features::*;
        PluginDescriptor::new("dev.carma.test-clap", "Test Tone")
            .with_features([SYNTHESIZER, STEREO])
            .with_version("1.0.0")
    }

    fn new_shared(_host: HostSharedHandle<'_>) -> Result<(), PluginError> {
        Ok(())
    }

    fn new_main_thread(
        _host: HostMainThreadHandle<'_>,
        _shared: &(),
    ) -> Result<ToneMainThread, PluginError> {
        Ok(ToneMainThread)
    }
}

clack_export_entry!(SinglePluginEntry<ToneClap>);
