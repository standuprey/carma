//! The in-repo test CLAP library: three test instruments in one `.clap`
//! file, so the plugin host has a real multi-plugin entry to load in CI and
//! a single library serves every stateful-semantics scenario.
//!
//! - The **tone** voice (`dev.carma.test-clap`, the first descriptor and the
//!   host's default) is a byte-exact CLAP port of the in-process
//!   `ToneInstrument` double from `crates/synth`: per-window rendering is a
//!   pure function of the note events, with the same velocity-squared gain,
//!   the same 5 ms/10 ms linear attack/release (keyed to a note's gate,
//!   which the host's note-off delivers as the note ends), the same
//!   32-voice grant ceiling and the same f64→f32 arithmetic, so a session's
//!   windows byte-match the double's for the same document. Because the
//!   voice's phase and envelope are computed from each note's absolute onset
//!   and gate, a host that re-fires a carried note is audible as a
//!   retrigger (an attack restart at phase zero). The one boundary: a note
//!   whose release tail would straddle a render-window boundary ends in the
//!   window *after* its tail started, when no note-off has arrived yet — the
//!   equivalence document keeps every gate at least a release window past
//!   the containing window's start, and the double and the plugin agree
//!   exactly there.
//! - The **counter** (`dev.carma.test-clap-counter`) encodes its cumulative
//!   note-on count in the output amplitude, so a pass's state is readable
//!   back from the audio peaks and a move-restart is audible as a reset.
//! - The **tail** (`dev.carma.test-clap-tail`) repeats each note once 1 s
//!   later at half gain and reports its remaining ring through the CLAP tail
//!   extension, so a midi line can be proven to render exactly the reported
//!   tail past its last note.
//!
//! The descriptors are ordered tone → counter → tail; a host entry without a
//! `plugin` selector loads the tone.

#![deny(unsafe_code)]

use std::ffi::CStr;

use clack_extensions::audio_ports::{
    AudioPortFlags, AudioPortInfo, AudioPortInfoWriter, AudioPortType, PluginAudioPorts,
    PluginAudioPortsImpl,
};
use clack_extensions::params::{
    ParamDisplayWriter, ParamInfo, ParamInfoFlags, ParamInfoWriter, PluginAudioProcessorParams,
    PluginMainThreadParams, PluginParams,
};
use clack_extensions::tail::{PluginTail, PluginTailImpl, TailLength};
use clack_plugin::entry::prelude::*;
use clack_plugin::events::Match;
use clack_plugin::events::spaces::{CoreEventSpace, EventSpaceId};
use clack_plugin::extensions::prelude::*;
use clack_plugin::prelude::*;
use clack_plugin::utils::{ClapId, Cookie};

/// The in-process sample rate the hosts activate at.
const SAMPLE_RATE: f64 = 48_000.0;

/// The equal-tempered frequency of a MIDI note number (A4 = 69 is 440 Hz).
fn frequency(pitch: u8) -> f64 {
    440.0 * 2f64.powf((i32::from(pitch) - 69) as f64 / 12.0)
}

// ---------------------------------------------------------------------------
// The shared one-stereo-output main thread, used by every plugin.
// ---------------------------------------------------------------------------

/// The main-thread side of every plugin, which declares the one stereo
/// output port.
struct OutPortMainThread;

impl PluginMainThread<'_, ()> for OutPortMainThread {}

impl PluginAudioPortsImpl for OutPortMainThread {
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

/// Renders into the plugin's one output port, then copies the mixed mono
/// block to every channel. Returns the block length in frames (the port must
/// exist, be f32 and non-empty for the block to render).
fn render_port(audio: &mut Audio<'_>, render: impl FnOnce(&mut [f32])) -> Option<usize> {
    let mut port = audio.output_port(0)?;
    let channels = port.channels().ok()?;
    let mut channels = channels.into_f32()?;
    let frames = channels.frames_count() as usize;
    if frames == 0 {
        return None;
    }
    let mut mixed = vec![0.0f32; frames];
    render(&mut mixed);
    for channel in 0..channels.channel_count() {
        if let Some(samples) = channels.channel_mut(channel) {
            samples.copy_from_slice(&mixed);
        }
    }
    Some(frames)
}

// ---------------------------------------------------------------------------
// The tone voice: the byte-exact double.
// ---------------------------------------------------------------------------

/// Linear attack, seconds (mirrors `ToneInstrument`).
const TONE_ATTACK_SECS: f64 = 0.005;
/// Linear release, seconds (mirrors `ToneInstrument`).
const TONE_RELEASE_SECS: f64 = 0.01;
/// Headroom so two loud notes never clip (mirrors `ToneInstrument`).
const TONE_VELOCITY_GAIN: f64 = 0.5;
/// Concurrent-voice ceiling (mirrors `ToneInstrument`).
const TONE_MAX_VOICES: usize = 32;

/// One granted note: the voice's pitch, its velocity-squared gain, the
/// absolute frame its note-on arrived and the absolute frame its gate ends
/// (learned from the note-off, so the release tail can ramp like the
/// double's full-note envelope).
struct ToneVoice {
    pitch: u8,
    amp: f64,
    onset: u64,
    gate: Option<u64>,
}

/// The audio-thread DSP: the granted voices, rendered per block from their
/// absolute onset — the double's per-window math, hosted.
struct ToneProcessor {
    /// Frames processed since activation; the absolute session position of
    /// a contiguous window stream, which maps onsets and gates onto the
    /// in-process double's timeline.
    frame_clock: u64,
    voices: Vec<ToneVoice>,
}

impl ToneProcessor {
    fn new() -> Self {
        Self {
            frame_clock: 0,
            voices: Vec::new(),
        }
    }
}

impl<'a> PluginAudioProcessor<'a, (), OutPortMainThread> for ToneProcessor {
    fn activate(
        _host: HostAudioProcessorHandle<'a>,
        _main_thread: &OutPortMainThread,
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
        let block_start = self.frame_clock;
        // Events first. Note-ons grant voices in arrival (== the double's
        // sorted-start) order, capped at the double's voice ceiling; a
        // note-off teaches the gate of every matching held voice, so its
        // release tail ramps exactly like the double's per-note envelope.
        // The host never emits a note-on for a carried note, so a voice
        // started before this block keeps sounding without being re-triggered.
        for event in events.input.iter() {
            let Some(space) = event.as_event_space(EventSpaceId::core()) else {
                continue;
            };
            match space {
                CoreEventSpace::NoteOn(note_on) => {
                    if let Match::Specific(key) = note_on.pckn().key {
                        if self.voices.len() < TONE_MAX_VOICES {
                            // CLAP delivers velocity normalized 0..1 (the
                            // host divides the MIDI velocity by 127), so the
                            // double's `0.5 * (v/127)^2` gain is exactly
                            // `0.5 * velocity^2` here.
                            let velocity = note_on.velocity();
                            self.voices.push(ToneVoice {
                                pitch: key as u8,
                                amp: TONE_VELOCITY_GAIN * velocity.powi(2),
                                onset: block_start.saturating_add(u64::from(note_on.time())),
                                gate: None,
                            });
                        }
                    }
                }
                CoreEventSpace::NoteOff(note_off) => {
                    if let Match::Specific(key) = note_off.pckn().key {
                        let key = key as u8;
                        let gate = block_start
                            .saturating_add(u64::from(note_off.time()))
                            .saturating_add(1);
                        for voice in self.voices.iter_mut().filter(|v| v.pitch == key) {
                            voice.gate = Some(gate);
                        }
                    }
                }
                _ => {}
            }
        }
        let rendered = render_port(&mut audio, |mixed| {
            let block_end = block_start.saturating_add(mixed.len() as u64);
            for (i, sample) in mixed.iter_mut().enumerate() {
                let abs = block_start.saturating_add(i as u64);
                // The same expression tree as `ToneInstrument::render_note`,
                // so every f64 rounding (and the single f32 cast) lands
                // bit-identically: per-sample, accumulate each granted
                // voice's contribution in voice (== note) order.
                let mut sum = 0.0f32;
                for voice in &self.voices {
                    if abs < voice.onset {
                        continue;
                    }
                    let n = (abs - voice.onset) as f64;
                    let Some(gate) = voice.gate else {
                        // The gate is not in this block's events: the note
                        // rings on past the block end. The equivalence
                        // document keeps every gate at least a release
                        // window past the start of the window it ends in, so
                        // no release ramp may have started here — the
                        // envelope is the attack only, and the attack/block
                        // never clamps (a gate still open past the block is
                        // at least a window long). That matches the double's
                        // math for the same frame exactly.
                        let attack_len = TONE_ATTACK_SECS * SAMPLE_RATE;
                        let env = (n / attack_len).min(1.0);
                        let s = (voice.amp
                            * env
                            * (std::f64::consts::TAU * frequency(voice.pitch) * n / SAMPLE_RATE)
                                .sin()) as f32;
                        sum += s;
                        continue;
                    };
                    if n >= gate as f64 {
                        continue;
                    }
                    let gate_len = gate.saturating_sub(voice.onset) as f64;
                    let attack_len = (TONE_ATTACK_SECS * SAMPLE_RATE).min(gate_len);
                    let release_len = (TONE_RELEASE_SECS * SAMPLE_RATE).min(gate_len);
                    let env = ((n / attack_len).min(1.0) * ((gate_len - n) / release_len).min(1.0))
                        .max(0.0);
                    let s = (voice.amp
                        * env
                        * (std::f64::consts::TAU * frequency(voice.pitch) * n / SAMPLE_RATE).sin())
                        as f32;
                    sum += s;
                }
                *sample = sum;
            }
            self.voices.retain(|v| v.gate.is_none_or(|g| g > block_end));
        });
        let Some(frames) = rendered else {
            return Ok(ProcessStatus::Continue);
        };
        self.frame_clock = block_start.saturating_add(frames as u64);
        Ok(ProcessStatus::Continue)
    }
}

/// The tone plugin type.
struct ToneClap;

impl Plugin for ToneClap {
    type AudioProcessor<'a> = ToneProcessor;
    type Shared<'a> = ();
    type MainThread<'a> = OutPortMainThread;
}

// ---------------------------------------------------------------------------
// The state counter voice.
// ---------------------------------------------------------------------------

/// One held voice: the note's key, its velocity as gain, the sample
/// (window-relative) its note-off arrives (after which it stays silent), and
/// its sine phase at the next block's start.
/// One held voice: the note's key, its velocity as gain, and its **absolute**
/// start and release frames (same rule as the tone double and the tail: the
/// host's note-on carries its offset within the block, so anchoring a voice
/// to the block start would start every note up to a window early). The
/// phase is computed per sample from `abs - start`, no drifting state.
struct CounterVoice {
    pitch: u8,
    gain: f64,
    start: u64,
    off: Option<u64>,
}

/// The audio-thread DSP: the held voices rendered into this block, plus the
/// cumulative note-on count that scales every voice's loudness, and the
/// absolute processed-frame counter voices and releases count against.
struct CounterProcessor {
    voices: Vec<CounterVoice>,
    note_ons: usize,
    frames_processed: u64,
}

impl CounterProcessor {
    fn new() -> Self {
        Self {
            voices: Vec::new(),
            note_ons: 0,
            frames_processed: 0,
        }
    }
}

impl<'a> PluginAudioProcessor<'a, (), OutPortMainThread> for CounterProcessor {
    fn activate(
        _host: HostAudioProcessorHandle<'a>,
        _main_thread: &OutPortMainThread,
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
                        self.note_ons += 1;
                        self.voices.push(CounterVoice {
                            pitch: key as u8,
                            gain: note_on.velocity(),
                            start: self
                                .frames_processed
                                .saturating_add(u64::from(note_on.time())),
                            off: None,
                        });
                    }
                }
                CoreEventSpace::NoteOff(note_off) => {
                    if let Match::Specific(key) = note_off.pckn().key {
                        let key = key as u8;
                        let off_abs = self
                            .frames_processed
                            .saturating_add(u64::from(note_off.time()));
                        for voice in self.voices.iter_mut().filter(|v| v.pitch == key) {
                            // The first off for a pitch closes it; a stray
                            // duplicate off changes nothing.
                            if voice.off.is_none() {
                                voice.off = Some(off_abs);
                            }
                        }
                    }
                }
                _ => {}
            }
        }
        let rendered = render_port(&mut audio, |mixed| {
            let frames = mixed.len();
            let block_start = self.frames_processed;
            let block_end = block_start.saturating_add(frames as u64);
            // The whole instrument's loudness is the (capped) count: one
            // note sounds at 0.1 of its velocity gain, two notes at 0.2, and
            // so on, so a peak measurement reads the state back exactly.
            let loudness = (self.note_ons.min(10) as f64) / 10.0;
            for (i, sample) in mixed.iter_mut().enumerate() {
                let abs = block_start.saturating_add(i as u64);
                let mut sum = 0.0f64;
                for voice in &self.voices {
                    // Absolute release: a voice released in an earlier block
                    // stays silent (the old block-relative `frame >= off`
                    // test reset the clock every block and could re-sound a
                    // released voice). The voice sounds from its absolute
                    // onset, not from the block start.
                    if voice.off.is_some_and(|off| abs >= off) || abs < voice.start {
                        continue;
                    }
                    let phase = std::f64::consts::TAU
                        * frequency(voice.pitch)
                        * (abs.saturating_sub(voice.start)) as f64
                        / SAMPLE_RATE;
                    sum += loudness * voice.gain * phase.sin();
                }
                *sample = sum as f32;
            }
            self.frames_processed = block_end;
            self.voices
                .retain(|v| v.off.is_none_or(|off| off > block_end));
            // The count itself never decays — it is the observable state.
        });
        let _ = rendered;
        Ok(ProcessStatus::Continue)
    }
}

/// The counter plugin type.
struct CounterClap;

impl Plugin for CounterClap {
    type AudioProcessor<'a> = CounterProcessor;
    type Shared<'a> = ();
    type MainThread<'a> = OutPortMainThread;
}

// ---------------------------------------------------------------------------
// The one-tap-delay tail voice.
// ---------------------------------------------------------------------------

/// The echo delay: 1 s at the in-process 48 kHz sample rate (deliberately
/// long so the repeated note is unmistakable by ear).
const ECHO_OFFSET: u64 = 48000;

/// One held voice: the note's key, its velocity as gain, and its **absolute**
/// start and release frames. All timing is absolute — the host's note-on
/// carries its offset within the block, so anchoring a voice to the block
/// start would start every note up to a window early and (because windows
/// vary) make a note's rendered length diverge from its true gate. The tone
/// double already renders from absolute onsets; this voice does the same,
/// with the phase computed per sample from `abs - start` (no drifting
/// incremental state).
struct TailVoice {
    pitch: u8,
    gain: f64,
    start: u64,
    off: Option<u64>,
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
    voices: Vec<TailVoice>,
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

impl<'a> PluginAudioProcessor<'a, (), OutPortMainThread> for TailProcessor {
    fn activate(
        _host: HostAudioProcessorHandle<'a>,
        _main_thread: &OutPortMainThread,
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
                        // The note-on's offset within the block sets the
                        // voice's absolute start; the block start alone would
                        // drag it up to a window early.
                        let start = self
                            .frames_processed
                            .saturating_add(u64::from(note_on.time()));
                        self.voices.push(TailVoice {
                            pitch: key as u8,
                            gain: note_on.velocity(),
                            start,
                            off: None,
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
                            // The first off for a pitch closes it; a stray
                            // second off (a duplicated release) must not
                            // schedule the echo twice.
                            if voice.off.is_some() {
                                continue;
                            }
                            voice.off = Some(abs);
                            // The note repeats 1 s after its own start, for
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
        let rendered = render_port(&mut audio, |mixed| {
            let frames = mixed.len();
            let block_start = self.frames_processed;
            let block_end = block_start.saturating_add(frames as u64);
            for (i, sample) in mixed.iter_mut().enumerate() {
                let abs = block_start.saturating_add(i as u64);
                let mut sum = 0.0f64;
                for voice in &self.voices {
                    // Absolute release: a voice released in an earlier block
                    // stays silent (the old block-relative `frame >= off` test
                    // reset the clock every block and could re-sound a
                    // released voice).
                    if voice.off.is_some_and(|off| abs >= off) {
                        continue;
                    }
                    // The voice sounds from its absolute onset, not from the
                    // block start.
                    if abs < voice.start {
                        continue;
                    }
                    let phase = std::f64::consts::TAU
                        * frequency(voice.pitch)
                        * (abs.saturating_sub(voice.start)) as f64
                        / SAMPLE_RATE;
                    sum += voice.gain * phase.sin();
                }
                for echo in &self.echoes {
                    if abs >= echo.start && abs < echo.start.saturating_add(echo.length) {
                        let phase = std::f64::consts::TAU
                            * frequency(echo.pitch)
                            * (abs.saturating_sub(echo.start)) as f64
                            / SAMPLE_RATE;
                        sum += echo.gain * phase.sin();
                    }
                }
                *sample = sum as f32;
            }
            self.frames_processed = block_start.saturating_add(frames as u64);
            // Done voices drop; a released voice leaves its echo behind (its
            // echo outlives it by the delay). Finished echoes drop; active
            // and future ones stay.
            self.voices
                .retain(|v| v.off.is_none_or(|off| off > block_end));
            self.echoes
                .retain(|e| e.start.saturating_add(e.length) > self.frames_processed);
        });
        let _ = rendered;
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

/// The tail plugin type.
struct TailClap;

impl Plugin for TailClap {
    type AudioProcessor<'a> = TailProcessor;
    type Shared<'a> = ();
    type MainThread<'a> = OutPortMainThread;

    fn declare_extensions(builder: &mut PluginExtensions<Self>, _shared: Option<&()>) {
        // The ring report is the whole point of this instrument: without
        // registering the tail extension the host would see no tail at all.
        builder.register::<PluginTail>();
    }
}

// ---------------------------------------------------------------------------
// Stereo audio-effect plugin: configured offset and gain scaler.
// ---------------------------------------------------------------------------

struct EffectMainThread;

impl PluginMainThread<'_, ()> for EffectMainThread {}

impl PluginAudioPortsImpl for EffectMainThread {
    fn count(&self, _is_input: bool) -> u32 {
        1
    }

    fn get(&self, index: u32, is_input: bool, writer: &mut AudioPortInfoWriter) {
        if index != 0 {
            return;
        }
        writer.set(&AudioPortInfo {
            id: ClapId::new(0),
            name: if is_input { b"in" } else { b"out" },
            flags: AudioPortFlags::IS_MAIN,
            channel_count: 2,
            port_type: Some(AudioPortType::STEREO),
            in_place_pair: None,
        });
    }
}

impl PluginMainThreadParams for EffectMainThread {
    fn count(&self) -> u32 {
        3
    }

    fn get_info(&self, param_index: u32, info: &mut ParamInfoWriter) {
        match param_index {
            0 => info.set(&ParamInfo {
                id: ClapId::new(1),
                flags: ParamInfoFlags::IS_AUTOMATABLE,
                cookie: Cookie::empty(),
                name: b"offset",
                module: b"",
                min_value: 0.0,
                max_value: 1.0,
                default_value: 0.0,
            }),
            1 => info.set(&ParamInfo {
                id: ClapId::new(2),
                flags: ParamInfoFlags::IS_AUTOMATABLE,
                cookie: Cookie::empty(),
                name: b"gain",
                module: b"",
                min_value: 0.0,
                max_value: 4.0,
                default_value: 1.0,
            }),
            2 => info.set(&ParamInfo {
                id: ClapId::new(3),
                flags: ParamInfoFlags::IS_AUTOMATABLE
                    | ParamInfoFlags::IS_STEPPED
                    | ParamInfoFlags::IS_ENUM,
                cookie: Cookie::empty(),
                name: b"mode",
                module: b"",
                min_value: 0.0,
                max_value: 1.0,
                default_value: 0.0,
            }),
            _ => {}
        }
    }

    fn get_value(&self, param_id: ClapId) -> Option<f64> {
        if param_id == ClapId::new(1) {
            Some(0.0)
        } else if param_id == ClapId::new(2) {
            Some(1.0)
        } else if param_id == ClapId::new(3) {
            Some(0.0)
        } else {
            None
        }
    }

    fn value_to_text(
        &self,
        _param_id: ClapId,
        value: f64,
        writer: &mut ParamDisplayWriter,
    ) -> core::fmt::Result {
        use core::fmt::Write;
        write!(writer, "{value}")
    }

    fn text_to_value(&self, _param_id: ClapId, text: &CStr) -> Option<f64> {
        text.to_str().ok()?.parse().ok()
    }

    fn flush(
        &self,
        _input_parameter_changes: &InputEvents,
        _output_parameter_changes: &mut OutputEvents,
    ) {
    }
}

struct EffectProcessor {
    offset: f64,
    gain: f64,
    _mode: f64,
}

impl<'a> PluginAudioProcessor<'a, (), EffectMainThread> for EffectProcessor {
    fn activate(
        _host: HostAudioProcessorHandle<'a>,
        _main_thread: &EffectMainThread,
        _shared: &'a (),
        _config: PluginAudioConfiguration,
    ) -> Result<Self, PluginError> {
        Ok(Self {
            offset: 0.0,
            gain: 1.0,
            _mode: 0.0,
        })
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
            if let CoreEventSpace::ParamValue(param) = space {
                if param.param_id() == Some(ClapId::new(1)) {
                    self.offset = param.value();
                } else if param.param_id() == Some(ClapId::new(2)) {
                    self.gain = param.value();
                } else if param.param_id() == Some(ClapId::new(3)) {
                    self._mode = param.value();
                }
            }
        }
        let offset = self.offset as f32;
        let gain = self.gain as f32;
        if let Some(mut port) = audio.port_pair(0) {
            if let Ok(channels) = port.channels() {
                if let Some(mut channels) = channels.into_f32() {
                    for i in 0..channels.channel_pair_count() {
                        let Some(clack_plugin::prelude::ChannelPair::InputOutput(input, output)) =
                            channels.channel_pair(i)
                        else {
                            continue;
                        };
                        for (o, s) in output.iter_mut().zip(input.iter()) {
                            *o = (*s + offset) * gain;
                        }
                    }
                }
            }
        }
        Ok(ProcessStatus::Continue)
    }
}

impl PluginAudioProcessorParams for EffectProcessor {
    fn flush(
        &mut self,
        _input_parameter_changes: &InputEvents,
        _output_parameter_changes: &mut OutputEvents,
    ) {
    }
}

struct EffectClap;
impl Plugin for EffectClap {
    type AudioProcessor<'a> = EffectProcessor;
    type Shared<'a> = ();
    type MainThread<'a> = EffectMainThread;

    fn declare_extensions(builder: &mut PluginExtensions<Self>, _shared: Option<&()>) {
        builder.register::<PluginAudioPorts>();
        builder.register::<PluginParams>();
    }
}

// ---------------------------------------------------------------------------
// The multi-plugin entry: one library, three descriptors.
// ---------------------------------------------------------------------------

/// The plugin factory exposing the three test instruments in descriptor
/// order tone → counter → tail (the first is the host's unnamed default).
struct TestClapFactory {
    tone: PluginDescriptor,
    counter: PluginDescriptor,
    tail: PluginDescriptor,
    offset: PluginDescriptor,
    gain: PluginDescriptor,
}

impl TestClapFactory {
    fn new() -> Self {
        use clack_plugin::plugin::features::*;
        Self {
            tone: PluginDescriptor::new("dev.carma.test-clap", "Test Tone")
                .with_features([SYNTHESIZER, STEREO])
                .with_version("1.0.0"),
            counter: PluginDescriptor::new("dev.carma.test-clap-counter", "State Counter")
                .with_features([SYNTHESIZER, STEREO])
                .with_version("1.0.0"),
            tail: PluginDescriptor::new("dev.carma.test-clap-tail", "Delay Tail")
                .with_features([SYNTHESIZER, STEREO])
                .with_version("1.0.0"),
            offset: PluginDescriptor::new("dev.carma.test-clap-offset", "Test Offset")
                .with_features([AUDIO_EFFECT, STEREO])
                .with_version("1.0.0"),
            gain: PluginDescriptor::new("dev.carma.test-clap-gain", "Test Gain")
                .with_features([AUDIO_EFFECT, STEREO])
                .with_version("1.0.0"),
        }
    }
}

impl PluginFactoryImpl for TestClapFactory {
    fn plugin_count(&self) -> u32 {
        5
    }

    fn plugin_descriptor(&self, index: u32) -> Option<&PluginDescriptor> {
        match index {
            0 => Some(&self.tone),
            1 => Some(&self.counter),
            2 => Some(&self.tail),
            3 => Some(&self.offset),
            4 => Some(&self.gain),
            _ => None,
        }
    }

    fn create_plugin<'a>(
        &'a self,
        host_info: HostInfo<'a>,
        plugin_id: &CStr,
    ) -> Option<PluginInstance<'a>> {
        if plugin_id == self.tone.id().unwrap_or_default() {
            Some(PluginInstance::new::<ToneClap>(
                host_info,
                &self.tone,
                |_| Ok(()),
                |_, _| Ok(OutPortMainThread),
            ))
        } else if plugin_id == self.counter.id().unwrap_or_default() {
            Some(PluginInstance::new::<CounterClap>(
                host_info,
                &self.counter,
                |_| Ok(()),
                |_, _| Ok(OutPortMainThread),
            ))
        } else if plugin_id == self.tail.id().unwrap_or_default() {
            Some(PluginInstance::new::<TailClap>(
                host_info,
                &self.tail,
                |_| Ok(()),
                |_, _| Ok(OutPortMainThread),
            ))
        } else if plugin_id == self.offset.id().unwrap_or_default() {
            Some(PluginInstance::new::<EffectClap>(
                host_info,
                &self.offset,
                |_| Ok(()),
                |_, _| Ok(EffectMainThread),
            ))
        } else if plugin_id == self.gain.id().unwrap_or_default() {
            Some(PluginInstance::new::<EffectClap>(
                host_info,
                &self.gain,
                |_| Ok(()),
                |_, _| Ok(EffectMainThread),
            ))
        } else {
            None
        }
    }
}

/// The library's entry: one factory holding all three plugins.
struct TestClapEntry {
    plugin_factory: PluginFactoryWrapper<TestClapFactory>,
}

impl Entry for TestClapEntry {
    fn new(_bundle_path: Option<&CStr>) -> Result<Self, EntryLoadError> {
        Ok(Self {
            plugin_factory: PluginFactoryWrapper::new(TestClapFactory::new()),
        })
    }

    fn declare_factories<'a>(&'a self, builder: &mut EntryFactories<'a>) {
        builder.register_factory(&self.plugin_factory);
    }
}

clack_export_entry!(TestClapEntry);
