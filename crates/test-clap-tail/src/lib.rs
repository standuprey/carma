//! The tail-test CLAP instrument: a polyphonic sine voice where every note is
//! repeated once — 4800 frames (0.1 s at 48 kHz) after the note's own start,
//! at half gain — a one-tap delay. The plugin reports its remaining ring
//! through the CLAP tail extension: after the last note-off, the report
//! counts down the frames until the last echo ends, and once the tail is 0
//! nothing audible remains. A host can use the report to prove a midi line
//! renders exactly the reported tail past its last note, then silence.
//!
//! This crate exists only for ticket-02 tests — nothing in the shipped audio
//! path depends on it.

use clack_extensions::audio_ports::{
    AudioPortFlags, AudioPortInfo, AudioPortInfoWriter, AudioPortType, PluginAudioPortsImpl,
};
use clack_extensions::tail::{PluginTail, PluginTailImpl, TailLength};
use clack_plugin::events::spaces::{CoreEventSpace, EventSpaceId};
use clack_plugin::events::Match;
use clack_plugin::extensions::prelude::*;
use clack_plugin::prelude::*;
use clack_plugin::utils::ClapId;

/// The echo delay: 0.1 s at the in-process 48 kHz sample rate.
const ECHO_OFFSET: u64 = 4800;

/// The equal-tempered frequency of a MIDI note number (A4 = 69 is 440 Hz).
fn frequency(pitch: u8) -> f64 {
    440.0 * 2f64.powf((i32::from(pitch) - 69) as f64 / 12.0)
}

/// One held voice: the note's key, its velocity as gain, the absolute frame
/// it started on, the sample (window-relative) its note-off arrives, and its
/// sine phase at the next block's start.
struct Voice {
    pitch: u8,
    gain: f64,
    start: u64,
    off: Option<u32>,
    phase: f64,
}

/// One scheduled echo: the note repeated once at half gain, sounding on
/// absolute frames `[start, start + length)`.
struct Echo {
    pitch: u8,
    gain: f64,
    start: u64,
    length: u64,
}

/// The audio-thread DSP: the held voices and scheduled echoes rendered into
/// this block, plus the absolute processed-frame counter the echoes and the
/// tail report count against.
struct TailProcessor {
    voices: Vec<Voice>,
    echoes: Vec<Echo>,
    frames_processed: u64,
    /// The absolute frame the last signal (a note or its echo) ends on; the
    /// tail report is this minus the frames processed so far.
    last_signal_end: u64,
}

impl TailProcessor {
    fn new() -> Self {
        Self {
            voices: Vec::new(),
            echoes: Vec::new(),
            frames_processed: 0,
            last_signal_end: 0,
        }
    }

    /// The remaining ring if input stopped now: the frames between the
    /// current processing position and the last scheduled signal end.
    fn remaining(&self) -> u64 {
        self.last_signal_end.saturating_sub(self.frames_processed)
    }
}

impl<'a> PluginAudioProcessor<'a, (), TailMainThread> for TailProcessor {
    fn activate(
        _host: HostAudioProcessorHandle<'a>,
        _main_thread: &TailMainThread,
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
                            start: self.frames_processed,
                            off: None,
                            phase: 0.0,
                        });
                    }
                }
                CoreEventSpace::NoteOff(note_off) => {
                    if let Match::Specific(key) = note_off.pckn().key {
                        let key = key as u8;
                        let abs = self
                            .frames_processed
                            .saturating_add(u64::from(note_off.time()));
                        for voice in self.voices.iter_mut().filter(|v| v.pitch == key) {
                            voice.off = Some(note_off.time());
                            // The note repeats 0.1 s after its own start, for
                            // the length it sounded; the last echo frame is
                            // the furthest anything audible reaches.
                            let start = voice.start.saturating_add(ECHO_OFFSET);
                            let length = abs.saturating_sub(voice.start).max(1);
                            self.echoes.push(Echo {
                                pitch: voice.pitch,
                                gain: voice.gain * 0.5,
                                start,
                                length,
                            });
                            self.last_signal_end =
                                self.last_signal_end.max(abs.saturating_add(ECHO_OFFSET));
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
        let block_start = self.frames_processed;
        let block_frames = frames as f64;
        let mut mixed = vec![0.0f32; frames];
        for (i, sample) in mixed.iter_mut().enumerate() {
            let frame = i as u32;
            let abs = block_start.saturating_add(u64::from(frame));
            let mut sum = 0.0f64;
            for voice in &self.voices {
                let released = voice.off.is_some_and(|off| frame >= off);
                if released {
                    continue;
                }
                let phase = voice.phase
                    + std::f64::consts::TAU * frequency(voice.pitch) * i as f64 / 48_000.0;
                sum += voice.gain * phase.sin();
            }
            for echo in &self.echoes {
                if abs >= echo.start && abs < echo.start.saturating_add(echo.length) {
                    let phase = std::f64::consts::TAU
                        * frequency(echo.pitch)
                        * (abs.saturating_sub(echo.start)) as f64
                        / 48_000.0;
                    sum += echo.gain * phase.sin();
                }
            }
            *sample = sum as f32;
        }
        for channel in 0..channels.channel_count() {
            if let Some(samples) = channels.channel_mut(channel) {
                samples.copy_from_slice(&mixed);
            }
        }
        // Advanced phase for held voices; done voices and finished echoes
        // drop; a released voice leaves its echo behind (its echo outlives it
        // by the delay).
        self.frames_processed = block_start.saturating_add(frames as u64);
        for v in &mut self.voices {
            if v.off.is_none_or(|off| off >= frames as u32) {
                v.phase += std::f64::consts::TAU * frequency(v.pitch) * block_frames / 48_000.0;
            }
        }
        self.voices
            .retain(|v| v.off.is_none_or(|off| off >= frames as u32));
        // Finished echoes drop; active and future ones stay.
        self.echoes
            .retain(|e| e.start.saturating_add(e.length) > self.frames_processed);
        Ok(ProcessStatus::Continue)
    }
}

/// Reports the remaining ring: after the last input, the frames until the
/// furthest scheduled echo ends; 0 once everything has played out.
impl PluginTailImpl for TailProcessor {
    fn get(&self) -> TailLength {
        TailLength::Finite(self.remaining() as u32)
    }
}

/// The plugin's main-thread side, which declares the one stereo output port.
struct TailMainThread;

impl PluginMainThread<'_, ()> for TailMainThread {}

impl PluginAudioPortsImpl for TailMainThread {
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
struct TailClap;

impl Plugin for TailClap {
    type AudioProcessor<'a> = TailProcessor;
    type Shared<'a> = ();
    type MainThread<'a> = TailMainThread;

    fn declare_extensions(builder: &mut PluginExtensions<Self>, _shared: Option<&()>) {
        // The ring report is the whole point of this instrument: without
        // registering the tail extension the host would see no tail at all.
        builder.register::<PluginTail>();
    }
}

impl DefaultPluginFactory for TailClap {
    fn get_descriptor() -> PluginDescriptor {
        use clack_plugin::plugin::features::*;
        PluginDescriptor::new("dev.carma.test-clap-tail", "Delay Tail")
            .with_features([SYNTHESIZER, STEREO])
            .with_version("1.0.0")
    }

    fn new_shared(_host: HostSharedHandle<'_>) -> Result<(), PluginError> {
        Ok(())
    }

    fn new_main_thread(
        _host: HostMainThreadHandle<'_>,
        _shared: &(),
    ) -> Result<TailMainThread, PluginError> {
        Ok(TailMainThread)
    }
}

clack_export_entry!(SinglePluginEntry<TailClap>);
