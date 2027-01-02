//! Midi lines and their planning: one [`MidiLine`] per midi clip, rendering
//! the clip's frame-bound notes through the instrument seam (`audio-io`'s
//! midi half), folded against loop sections exactly like an audio
//! [`playback::ClipLine`].

use std::path::Path;

use interfaces::{PlaybackSource, CHANNELS};
use playback::{active_section, LoopSection, TakeClipRecipe};
use synth::{Instrument, TimedNote};

/// A midi line: the session-timeline slice of one note clip, rendered through
/// the instrument boundary. Position-addressable like every `PlaybackSource`:
/// a window is a pure function of (notes, position), so rendering is
/// deterministic and a window may be split, folded or re-rendered at will. A
/// midi note sounds when the walk reaches its frame and for exactly its gate;
/// the note's own AR envelope sits inside the instrument, so the line carries
/// no per-note state.
pub struct MidiLine {
    /// The clip's notes bound to frames, sorted by start (the instrument's
    /// voice grant is deterministic over sorted input).
    notes: Vec<TimedNote>,
    /// Session-timeline frame where the clip starts.
    clip_start: u64,
    /// The clip's content span in frames (from `length.beats`, else to the
    /// last note's end), used only for fold bounds.
    clip_length: u64,
    /// Looping sections folded like [`playback::ClipLine`]: while a section is
    /// active the engine hands folded positions inside its range; a note
    /// inside the section repeats each lap and a note that *starts* past the
    /// section's end wraps to the head. A note whose gate merely crosses the
    /// section's end is truncated at the seam (it is not re-folded) — notes
    /// are atomic events re-based by start only, unlike the continuous audio
    /// `ClipLine` folds. Empty outside a looping session.
    sections: Vec<LoopSection>,
    /// Per-section fold candidates (parallel to `sections`): the notes that
    /// start inside the section's one-lap overhang `[sec.end, sec.end+len)`,
    /// the only notes a fold pass can re-base. Precomputed so the fold path
    /// never scans the whole note list on the render worker.
    overhangs: Vec<Vec<TimedNote>>,
    /// Reused fold output: the window's re-based notes, written into (never
    /// rebuilt) per render so the looping path stays allocation-free. Sized at
    /// construction to the largest possible folded list for the active
    /// section.
    folded: Vec<TimedNote>,
    /// The clip's last content frame (`clip_start + clip_length`): past it
    /// (and outside every looping region) the line renders only the
    /// instrument's remaining ring, then silence.
    clip_end: u64,
    /// The instrument's remaining ring after the last rendered window, from
    /// the seam's tail report. While it is positive past the content end the
    /// line keeps feeding the session so a stateful instrument rings out;
    /// once it reaches 0 the line returns silence without touching the
    /// instrument. Always 0 for pure-window instruments.
    remaining_tail: u64,
    instrument: Box<dyn Instrument>,
    /// The document instrument this line is bound to: the resolved
    /// `instruments[]` entry the track's `channel.instrument` referenced, or
    /// `None` for the tone double. The plugin-host work binds the real
    /// instrument from this; rendering today still uses the seam's current
    /// binding, so a valid reference changes no audio yet.
    instrument_config: Option<config::InstrumentConfig>,
}

impl MidiLine {
    /// The resolved document instrument this line is bound to (`None` =
    /// the tone double); read by the plugin-host work when it binds a real
    /// voice. This change only validates and stores it, so the getter is
    /// currently unreferenced.
    #[allow(dead_code)]
    pub(crate) fn instrument_config(&self) -> Option<&config::InstrumentConfig> {
        self.instrument_config.as_ref()
    }

    /// Builds a line for one midi clip. `notes` are the clip's notes bound to
    /// session-timeline frames; `clip_length` bounds the fold zone;
    /// `instrument_config` is the resolved document instrument the line is
    /// bound to, `None` for the tone double.
    pub fn new(
        mut notes: Vec<TimedNote>,
        clip_start: u64,
        clip_length: u64,
        sections: Vec<LoopSection>,
        instrument: Box<dyn Instrument>,
        instrument_config: Option<config::InstrumentConfig>,
    ) -> Self {
        notes.sort_by_key(|n| n.start);
        let overhangs = sections
            .iter()
            .map(|sec| {
                let len = sec.end - sec.start;
                notes
                    .iter()
                    .filter(|n| n.start >= sec.end && n.start < sec.end.saturating_add(len))
                    .copied()
                    .collect()
            })
            .collect();
        let folded = Vec::new();
        let clip_end = clip_start.saturating_add(clip_length);
        Self {
            notes,
            clip_start,
            clip_length,
            sections,
            overhangs,
            folded,
            clip_end,
            remaining_tail: 0,
            instrument,
            instrument_config,
        }
    }

    /// Renders the clip at its absolute position: every note whose
    /// `[start, start + gate)` overlaps the window contributes, and the
    /// line picks up the instrument's remaining-ring report afterwards.
    fn render_span(&mut self, position: u64, out: &mut [f32]) {
        let tail = render_through(&mut self.instrument, &self.notes, position, out);
        self.remaining_tail = tail;
    }
}

/// Renders `notes` at `position` through the instrument and returns the
/// instrument's remaining ring afterwards (a sub-window's report, e.g. the
/// fold pass, replaces the value the earlier pass left).
fn render_through(
    instrument: &mut Box<dyn Instrument>,
    notes: &[TimedNote],
    position: u64,
    out: &mut [f32],
) -> u64 {
    instrument.render(notes, position, out);
    instrument.remaining_tail()
}

impl PlaybackSource for MidiLine {
    fn remaining_tail(&self) -> u64 {
        self.remaining_tail
    }

    fn render(&mut self, position: u64, out: &mut [f32]) {
        out.fill(0.0);
        let frames = out.len() / CHANNELS;
        if frames == 0 || self.notes.is_empty() {
            return;
        }
        // The clip's content is done and no loop region replays it any more:
        // keep rendering only while the instrument still rings (the seam's
        // remaining-tail report), then silence — a stateful instrument's
        // delay/reverb tail is heard past the clip, a pure-window one is 0
        // from the start and this path returns exactly as before.
        if position >= self.clip_end
            && active_section(&self.sections, position).is_none()
            && self.remaining_tail == 0
        {
            return;
        }
        if self.sections.is_empty() {
            self.render_span(position, out);
            return;
        }
        // Copy the section out so the renders below can borrow the line
        // mutably (a `LoopSection` is tiny and Copy).
        let Some(sec_idx) = (0..self.sections.len()).find(|&i| {
            let s = self.sections[i];
            position >= s.start && position < s.end
        }) else {
            self.render_span(position, out);
            return;
        };
        let sec = self.sections[sec_idx];
        // A clip starting at or after the section's end never sounds while
        // the section loops; its content resumes with the later linear walk.
        if self.clip_start >= sec.end {
            return;
        }
        // Slice pass: notes at their absolute positions inside the window.
        self.render_span(position, out);
        // Fold pass: content past the section's end maps back to the section's
        // head. Bounds mirror `ClipLine`: the zone is the window's overlap
        // with `[clip_start - len, clip_start + clip_length - len)` and the
        // note's *content* position (`start + len` in absolute terms) must
        // land there. The fold **replaces** the slice in the zone — the two
        // are alternatives for the same section positions, never summed — so
        // the wrap is continuous regardless of where the clip starts.
        let len = sec.end - sec.start;
        let clip_end = self.clip_start.saturating_add(self.clip_length);
        if clip_end >= sec.end.saturating_add(len) {
            return;
        }
        let low = position
            .max(sec.start)
            .max(self.clip_start.saturating_sub(len));
        let high = position
            .saturating_add(frames as u64)
            .min(sec.end)
            .min(clip_end.saturating_sub(len));
        if low >= high {
            return;
        }
        let out_first = (low - position) as usize * CHANNELS;
        let n = (high - low) as usize;
        let zone = &mut out[out_first..out_first + n * CHANNELS];
        zone.fill(0.0);
        // Re-base only this section's precomputed overhang notes whose content
        // positions fall in the window's fold zone, into the reused buffer:
        // the fold path scans `overhangs[sec_idx]` (only the notes that start
        // past the section's end) and never allocates on the render worker.
        // The zone maps to content positions `[low+len, high+len)`, always
        // inside the overhang bucket `[sec.end, sec.end+len)`, so the bucket
        // is exactly the old whole-list filter for this section.
        self.folded.clear();
        let low_len = low.saturating_add(len);
        let high_len = high.saturating_add(len);
        for note in &self.overhangs[sec_idx] {
            // The note stays audible for its whole wrapped *gate*, not just
            // its onset: include it when its content span overlaps the zone's
            // mapped range, exactly like the slice pass includes a note whose
            // span merely overlaps the window.
            let span_end = note.start.saturating_add(note.gate.max(1));
            if note.start < high_len && span_end > low_len {
                self.folded.push(TimedNote {
                    start: note.start - len,
                    ..*note
                });
            }
        }
        if self.folded.is_empty() {
            return;
        }
        self.remaining_tail = render_through(&mut self.instrument, &self.folded, low, zone);
    }
}

/// The voice a midi track resolves to at plan time: the in-process tone
/// double (no selection), a project `instruments[]` CLAP entry, or a global
/// Drum/Pad soundbank loaded once per plan.
pub(crate) enum TrackVoice {
    Tone,
    Clap(config::InstrumentConfig),
    Soundbank(synth::SoundbankInstrument),
}

impl TrackVoice {
    fn instrument_config(&self) -> Option<config::InstrumentConfig> {
        match self {
            TrackVoice::Clap(entry) => Some(entry.clone()),
            _ => None,
        }
    }
}

/// Resolves a midi track's voice selection. `channel.soundbank` and
/// `channel.instrument` are mutually exclusive; a soundbank loads and
/// validates its bank/sounds/WAVs at plan time, and a project instrument
/// reference must name a registered entry whose path exists on disk. Unknown
/// selections and missing files fail the plan naming the entry — never a
/// silent fallback. Audio tracks are never passed here by the planner.
pub(crate) fn resolve_track_voice(
    config: &config::FileConfig,
    track: &config::TrackConfig,
) -> Result<TrackVoice, String> {
    let label = track
        .id
        .as_deref()
        .unwrap_or_else(|| track.name.as_deref().unwrap_or("<unnamed>"));
    match (track.soundbank.as_deref(), track.instrument.as_deref()) {
        (Some(bank), Some(inst)) => Err(format!(
            "midi track {label} sets both channel.soundbank {bank} and channel.instrument {inst}; choose one"
        )),
        (Some(bank), None) => {
            let instrument = synth::SoundbankInstrument::load(bank)
                .map_err(|e| format!("midi track {label} references soundbank {bank}: {e}"))?;
            Ok(TrackVoice::Soundbank(instrument))
        }
        (None, Some(ref_id)) => {
            let entry = config
                .instruments()
                .into_iter()
                .find(|i| i.id.as_deref() == Some(ref_id))
                .ok_or_else(|| {
                    format!("midi track {label} references unknown instrument {ref_id}")
                })?;
            let path = entry.path.as_deref().unwrap_or("");
            if path.is_empty() {
                return Err(format!("instrument {ref_id} has no path"));
            }
            if !std::path::Path::new(path).is_file() {
                return Err(format!(
                    "instrument {ref_id} path {} does not exist",
                    path
                ));
            }
            Ok(TrackVoice::Clap(entry))
        }
        (None, None) => Ok(TrackVoice::Tone),
    }
}

/// Resolves a midi track's `channel.instrument` entry (kept for callers that
/// only inspect the CLAP selection; plan code uses [`resolve_track_voice`]).
#[allow(dead_code)]
pub(crate) fn resolve_track_instrument(
    config: &config::FileConfig,
    track: &config::TrackConfig,
) -> Result<Option<config::InstrumentConfig>, String> {
    match resolve_track_voice(config, track)? {
        TrackVoice::Tone | TrackVoice::Soundbank(_) => Ok(None),
        TrackVoice::Clap(entry) => Ok(Some(entry)),
    }
}

/// Builds the instrument for one planned midi line. Soundbanks render through
/// the shared in-process renderer for both offline and live plans; project
/// CLAP instruments load in-process offline or bind the live host session
/// (fake live keeps the tone double when no transport link is wired).
pub(crate) fn make_voice_instrument(
    voice: &TrackVoice,
    config_path: &Path,
    midi_link: Option<Arc<audio_io::MidiLink>>,
    offline: bool,
) -> Result<Box<dyn synth::Instrument>, String> {
    match voice {
        TrackVoice::Tone => {
            if offline {
                synth::offline_instrument(config_path, None)
            } else {
                Ok(audio_io::midi_instrument(midi_link, None))
            }
        }
        TrackVoice::Clap(entry) => {
            let id = entry.id.as_deref();
            if offline {
                synth::offline_instrument(config_path, id)
            } else {
                Ok(audio_io::midi_instrument(midi_link, id))
            }
        }
        TrackVoice::Soundbank(instrument) => Ok(Box::new(instrument.clone())),
    }
}

/// Builds the live monitor instrument for a notes-only take target, using the
/// target track's resolved voice (including a selected soundbank).
pub(crate) fn make_take_instrument(
    config: &config::FileConfig,
    config_path: &Path,
    track: &config::TrackConfig,
    midi_link: Option<Arc<audio_io::MidiLink>>,
) -> Result<Box<dyn synth::Instrument>, String> {
    let voice = resolve_track_voice(config, track)?;
    make_voice_instrument(&voice, config_path, midi_link, false)
}

impl crate::CarmaEngine {
    /// Adds the document's midi clips to a playback plan: one [`MidiLine`]
    /// per midi clip bound to frames through the doc's beat grid, mixed
    /// through the same track→bus recipes as audio clips. The routes of all
    /// midi clips must resolve to one output port that agrees with the audio
    /// plan's (one sink per session); any mismatch fails before anything
    /// starts, like the audio builder. A document without midi tracks returns
    /// `built` unchanged, so midi never touches existing plans. A notes-only
    /// take passes `skip_track` (the target track id): that track's clips are
    /// left out of the bed — they are the recorded-over content, replaced by
    /// the take's pushed notes — while every other midi track still plays.
    ///
    /// Clips layer newest-first: the document's clip array keeps take order,
    /// so a later clip sits **on top** — any note of an earlier clip whose
    /// onset falls inside a later clip's extent is masked out, exactly the
    /// record-over behavior where the newest take sounds and older content
    /// stays silent underneath without being deleted.
    pub(crate) fn merge_midi_recipes(
        config: &config::FileConfig,
        config_path: &Path,
        sections: &[LoopSection],
        midi_link: Option<Arc<audio_io::MidiLink>>,
        built: playback::BuiltPlayback,
        skip_track: Option<&str>,
        offline: bool,
    ) -> Result<playback::BuiltPlayback, String> {
        let tracks = config.tracks();
        // Validate every midi track's voice selection at plan time, even when
        // the track has no clips: unknown soundbanks/instruments and the
        // soundbank+instrument conflict are configuration errors, not silent
        // no-ops. Audio tracks stay unread.
        let mut voices: Vec<Option<TrackVoice>> = Vec::with_capacity(tracks.len());
        for track in &tracks {
            if track.kind == config::TrackKind::Midi && track.id.as_deref() != skip_track {
                voices.push(Some(resolve_track_voice(config, track)?));
            } else {
                voices.push(None);
            }
        }
        let has_midi = tracks.iter().enumerate().any(|(index, track)| {
            track.kind == config::TrackKind::Midi
                && !track.midi_clips.is_empty()
                && voices[index].is_some()
        });
        if !has_midi {
            return Ok(built);
        }
        // Offline rendering binds the track voice in-process (CLAP session or
        // soundbank renderer); live paths keep the transport twin for CLAP,
        // the tone double for fake CLAP, and the shared soundbank renderer.
        let make_instrument = |voice: &TrackVoice| -> Result<Box<dyn synth::Instrument>, String> {
            make_voice_instrument(voice, config_path, midi_link.clone(), offline)
        };
        // Midi notes bind to frames through the same beat grid as automation
        // curves and the click; a malformed tempo/meter map fails the plan
        // like a click line would.
        let grid = Self::click_line_from_file(config_path).map_err(|e| e.to_string())?;
        let buses = config.buses();
        let automation = config.automation();
        let mut midi_recipes: Vec<TakeClipRecipe> = Vec::new();
        let mut midi_port: Option<String> = None;
        for (track_index, track) in tracks.iter().enumerate() {
            if track.kind != config::TrackKind::Midi
                || track.midi_clips.is_empty()
                || track.id.as_deref() == skip_track
            {
                continue;
            }
            let track_label = track
                .id
                .as_deref()
                .unwrap_or_else(|| track.name.as_deref().unwrap_or("<unnamed>"));
            let bus_id = track
                .output_bus
                .as_deref()
                .ok_or_else(|| format!("midi track {track_label} has clips but no output bus"))?;
            let bus = buses
                .iter()
                .find(|b| b.id.as_deref() == Some(bus_id))
                .ok_or_else(|| {
                    format!("midi track {track_label} routes to unknown bus {bus_id}")
                })?;
            let port = bus
                .output_port
                .as_deref()
                .ok_or_else(|| format!("bus {bus_id} has no output port"))?;
            match &midi_port {
                Some(existing) if existing != port => {
                    return Err(format!(
                        "midi clips route to multiple output ports: {existing} and {port}"
                    ));
                }
                _ => midi_port = Some(port.to_string()),
            }
            let track_auto = automation
                .tracks
                .iter()
                .find(|(id, _)| track.id.as_deref() == Some(id.as_str()))
                .map(|(_, a)| a);
            let bus_auto = automation
                .buses
                .iter()
                .find(|(id, _)| bus.id.as_deref() == Some(id.as_str()))
                .map(|(_, a)| a);
            let Some(voice) = voices[track_index].as_ref() else {
                continue;
            };
            let instrument_config = voice.instrument_config();
            let clips = &track.midi_clips;
            if sections.is_empty() {
                // One line per track, not per clip. A stateful instrument is
                // driven by ONE window stream: several clips (stacked takes)
                // rendered as N interleaved streams into the same session
                // feed the plugin two contradictory timelines at once — the
                // newest-wins masking is computed but the streams still
                // collide on the session — and a real synth (Surge is the
                // audible case) scrambles its voices and envelopes from the
                // garbled discord while pitch survives. The audible content
                // of a track is a single time-ordered note list, so merge it:
                // same masking, one line spanning the track's whole extent.
                let mut notes: Vec<TimedNote> = Vec::new();
                let mut earliest = u64::MAX;
                for (ci, clip) in clips.iter().enumerate() {
                    let newer = &clips[ci + 1..];
                    let clip_start = grid.frame_of_fractional_beat(clip.position_beats);
                    earliest = earliest.min(clip_start);
                    for note in &clip.notes {
                        let onset = clip.position_beats + note.at_beats;
                        // A later clip (a newer take) sits on top wherever
                        // its extent covers an older clip's note onset.
                        let masked = newer.iter().any(|top| {
                            let top_end = top.position_beats + config::clip_extent_beats(top);
                            onset >= top.position_beats && onset < top_end
                        });
                        if masked {
                            continue;
                        }
                        let start = grid.frame_of_fractional_beat(onset);
                        let end = grid.frame_of_fractional_beat(onset + note.gate_beats);
                        notes.push(TimedNote {
                            pitch: note.pitch,
                            velocity: note.velocity,
                            start,
                            gate: end.saturating_sub(start).max(1),
                        });
                    }
                }
                let earliest = if earliest == u64::MAX { 0 } else { earliest };
                let content_end = notes
                    .iter()
                    .map(|n| n.start.saturating_add(n.gate))
                    .max()
                    .unwrap_or(earliest);
                let line = MidiLine::new(
                    notes,
                    earliest,
                    content_end.saturating_sub(earliest).max(1),
                    Vec::new(),
                    make_instrument(voice)?,
                    instrument_config.clone(),
                );
                midi_recipes.push(TakeClipRecipe {
                    inner: Box::new(line) as Box<dyn PlaybackSource + Send>,
                    track: track.clone(),
                    bus: bus.clone(),
                    track_auto: track_auto.cloned(),
                    bus_auto: bus_auto.cloned(),
                });
                continue;
            }
            for (ci, clip) in clips.iter().enumerate() {
                let newer = &clips[ci + 1..];
                let clip_start = grid.frame_of_fractional_beat(clip.position_beats);
                // A later clip (a newer take) sits on top wherever its extent
                // covers an older clip's note onset: that note is masked out
                // and the older content stays silent but present underneath.
                let audible: Vec<&config::MidiNote> = clip
                    .notes
                    .iter()
                    .filter(|note| {
                        let onset = clip.position_beats + note.at_beats;
                        !newer.iter().any(|top| {
                            let top_end = top.position_beats + config::clip_extent_beats(top);
                            onset >= top.position_beats && onset < top_end
                        })
                    })
                    .collect();
                let mut notes: Vec<TimedNote> = Vec::with_capacity(audible.len());
                for note in audible {
                    let abs = clip.position_beats + note.at_beats;
                    let start = grid.frame_of_fractional_beat(abs);
                    let end = grid.frame_of_fractional_beat(abs + note.gate_beats);
                    notes.push(TimedNote {
                        pitch: note.pitch,
                        velocity: note.velocity,
                        start,
                        gate: end.saturating_sub(start).max(1),
                    });
                }
                let clip_length = match clip.length_beats {
                    Some(len) => {
                        let end = grid.frame_of_fractional_beat(clip.position_beats + len);
                        end.saturating_sub(clip_start).max(1)
                    }
                    None => notes
                        .iter()
                        .map(|n| n.start.saturating_add(n.gate))
                        .max()
                        .unwrap_or(0)
                        .saturating_sub(clip_start),
                };
                let line = MidiLine::new(
                    notes,
                    clip_start,
                    clip_length,
                    sections.to_vec(),
                    make_instrument(voice)?,
                    instrument_config.clone(),
                );
                midi_recipes.push(TakeClipRecipe {
                    inner: Box::new(line) as Box<dyn PlaybackSource + Send>,
                    track: track.clone(),
                    bus: bus.clone(),
                    track_auto: track_auto.cloned(),
                    bus_auto: bus_auto.cloned(),
                });
            }
        }
        let output_port = match (&built.output_port, &midi_port) {
            (Some(a), Some(b)) if a != b => {
                return Err(format!("clips route to multiple output ports: {a} and {b}"));
            }
            (a, b) => a.clone().or_else(|| b.clone()),
        };
        let mut recipes = built.recipes;
        recipes.extend(midi_recipes);
        Ok(playback::BuiltPlayback {
            recipes,
            output_port,
        })
    }
}

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

/// The pushed-note episode of a notes-only take: completed notes kept sorted
/// by their session-timeline onset (so the monitor's voice grant over the
/// instrument boundary sees deterministically ordered input) and the pending
/// on→off pairings (onset frame + velocity) awaiting their off. Shared with
/// the live monitor line; a note only enters the episode once its off
/// arrives.
#[derive(Default)]
pub(crate) struct MidiTakeState {
    pub(crate) notes: Vec<MidiTakeNote>,
    pub(crate) pending: HashMap<u8, (u64, u8)>,
}

/// One completed pushed note: `frame` the session-timeline onset, `pitch`/
/// `velocity` the MIDI values of the on, `gate` the length in frames
/// (off − on).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct MidiTakeNote {
    pub(crate) frame: u64,
    pub(crate) pitch: u8,
    pub(crate) velocity: u8,
    pub(crate) gate: u64,
}

impl MidiTakeState {
    pub(crate) fn new() -> Self {
        Self::default()
    }
}

/// The live monitor line of a notes-only take: renders every pushed note at
/// its session-timeline onset through the instrument seam, **adding** to the
/// window like [`MidiLine`]. Stateless beyond the shared episode, so a window
/// renders at any position, in any order, identically. Not folded or delayed:
/// pushed-note frames are already session frames (count-off pre-roll
/// included), unlike the document clips the take replans behind
/// `TakeClipLine`. A note sounds from its onset **while held**: a note whose
/// off has not arrived is rendered pending as an open note, and its off
/// closes it at the real gate — the live playing is audible during the take,
/// not only after each note completes.
///
/// The open note's gate must be a **fixed** sentinel, never the window's own
/// extent: the instrument's envelope is a function of the gate, so a gate
/// that grows every window re-draws a release ramp at each window boundary
/// and the held note buzzes. A constant far gate renders a continuous
/// attack-only tone, and the completed note's real gate replaces it from the
/// off onward (windows past the gate render nothing).
const OPEN_GATE: u64 = u64::MAX;
pub(crate) struct LiveMidiNoteLine {
    state: Arc<Mutex<MidiTakeState>>,
    instrument: Box<dyn Instrument>,
    /// The instrument's remaining ring after the last rendered window, the
    /// live twin of [`MidiLine::remaining_tail`]: while the take has no notes
    /// in the window but the instrument still rings (a stateful voice's tail
    /// or a scheduled echo), the line must keep feeding it empty windows
    /// instead of returning — otherwise the monitor cuts a delayed repeat
    /// (the tail's 1 s echo) and, worse, the session clock stalls against the
    /// take clock so the next note's onset skews.
    remaining_tail: u64,
    /// Completed notes whose off the session has already seen (`(frame,
    /// pitch)`). The take state is updated by the daemon's socket thread
    /// while this line renders on the worker, so a note can complete exactly
    /// as the window stream passes its end: the boundary window would read
    /// `end <= position`, look inactive and skip the off, leaving the copy
    /// open in the session forever (an unreleased voice that never echoes and
    /// piles onto later notes). Tracking the delivered offs lets the line
    /// hand the completed note to the session one more time — the off event
    /// then fires at the window head — exactly once, never re-firing a
    /// carried note's on.
    delivered_offs: Vec<(u64, u8)>,
}

impl LiveMidiNoteLine {
    pub(crate) fn new(state: Arc<Mutex<MidiTakeState>>, instrument: Box<dyn Instrument>) -> Self {
        Self {
            state,
            instrument,
            remaining_tail: 0,
            delivered_offs: Vec::new(),
        }
    }
}

impl PlaybackSource for LiveMidiNoteLine {
    fn remaining_tail(&self) -> u64 {
        self.remaining_tail
    }

    fn render(&mut self, position: u64, out: &mut [f32]) {
        out.fill(0.0);
        let frames = out.len() / CHANNELS;
        if frames == 0 {
            return;
        }
        let window_end = position.saturating_add(frames as u64);
        let mut active: Vec<TimedNote> = Vec::new();
        {
            let state = self.state.lock().unwrap();
            // Collect the window's overlapping completed notes (the episode
            // is sorted by onset) plus every pending note whose onset lies
            // before the window's end, rendered as an open note (fixed
            // sentinel gate, so the tone is continuous until the off closes
            // it). Both sets sort by onset afterwards, so the instrument's
            // voice grant (first N by start) stays deterministic.
            for n in &state.notes {
                let end = n.frame.saturating_add(n.gate.max(1));
                // Standard overlap (`end > position`) plus the boundary race:
                // a note that completed as the stream passed its end is still
                // handed over once, so the session's off event fires instead
                // of leaving the voice open forever. Marking delivered at the
                // same moment means the off is never re-fires for a note the
                // session already released.
                if n.frame < window_end
                    && (end > position || !self.delivered_offs.contains(&(n.frame, n.pitch)))
                {
                    active.push(TimedNote {
                        pitch: n.pitch,
                        velocity: n.velocity,
                        start: n.frame,
                        gate: n.gate,
                    });
                    if end <= window_end && !self.delivered_offs.contains(&(n.frame, n.pitch)) {
                        self.delivered_offs.push((n.frame, n.pitch));
                    }
                }
            }
            for (pitch, (on_frame, velocity)) in state.pending.iter() {
                if *on_frame < window_end {
                    active.push(TimedNote {
                        pitch: *pitch,
                        velocity: *velocity,
                        start: *on_frame,
                        gate: OPEN_GATE,
                    });
                }
            }
        }
        if active.is_empty() && self.remaining_tail == 0 {
            // Nothing in the window and nothing left to ring: the monitor is
            // done until the next pushed note. (The take worker still calls
            // this line every quantum, so silence windows idle here.)
            self.remaining_tail = 0;
            return;
        }
        active.sort_by_key(|n| (n.start, n.pitch));
        // Render through the instrument even when `active` is empty: a
        // stateful instrument needs the continued (empty) window stream to
        // ring its scheduled echo out, and the session clock must keep
        // advancing with the take clock or the next note's onset skews.
        let tail = render_through(&mut self.instrument, &active, position, out);
        self.remaining_tail = tail;
    }
}

/// The merge payload of a notes-only take's stop: the target track id, the
/// take's anchored clip position and the episode as clip-relative notes,
/// converted through the document grid by [`CarmaEngine::midi_take_merge`]
/// and handed to `config::merge_midi_take` by the daemon's stop path.
///
/// A take is **anchored at the project start**: `start_beats` is always 0
/// and every offset is measured from the count-off end, so the recorded
/// content starts the project timeline wherever it was actually played — the
/// count-off is a performer cue, never arrangement space. The take **appends**
/// over whatever is already there: nothing is removed from the document, and
/// at playback the newest take wins where clips overlap (older content stays
/// silent underneath, see [`CarmaEngine::merge_midi_recipes`]).
pub struct MidiTakeMerge {
    pub track_id: String,
    /// The anchored clip position: 0, the project start.
    pub start_beats: f64,
    /// The captured notes, each at its recording-relative offset.
    pub notes: Vec<config::MidiTakeNote>,
}

impl crate::CarmaEngine {
    /// The target track id the running notes-only take merges into, if one
    /// is active. `None` for audio takes and playback sessions.
    pub fn midi_take_target(&self) -> Option<String> {
        self.midi_take_target.clone()
    }

    /// The audio track id a recording take (`send record --track
    /// <audio-id>`) appends its clip to at stop, if it is recording into a
    /// track. `None` for plain audio takes, notes-only takes and playback
    /// sessions.
    pub fn audio_take_target(&self) -> Option<String> {
        self.audio_take_target.clone()
    }

    /// The number of completed pushed notes in the take's episode (a note
    /// completes when its off arrives). Status reports it; 0 outside a
    /// notes-only take.
    pub fn midi_pushed_note_count(&self) -> usize {
        self.midi_take
            .as_ref()
            .map_or(0, |s| s.lock().unwrap().notes.len())
    }

    /// Accepts a note-on stamped at session frame `frame`: the note is
    /// remembered as pending with its velocity until the paired off arrives.
    /// A note whose onset lands inside the count-off pre-roll
    /// (`frame < recording_offset`) is dropped — nothing before capture start
    /// ever sounds or merges. A no-op outside a notes-only take.
    pub fn midi_take_note_on(&self, frame: u64, pitch: u8, velocity: u8) {
        let Some(state) = &self.midi_take else {
            return;
        };
        if pitch > 127 {
            return;
        }
        if frame < self.recording_offset {
            return;
        }
        state
            .lock()
            .unwrap()
            .pending
            .insert(pitch, (frame, velocity));
    }

    /// Accepts a note-off stamped at session frame `frame`: paired with a
    /// pending on it completes a note — gate = off − on in session frames —
    /// appended to the episode, and returns the gate. `None` when no pending
    /// on exists for the pitch (a stray off, or an on dropped inside the
    /// pre-roll), which the daemon echoes as a zero gate.
    pub fn midi_take_note_off(&self, frame: u64, pitch: u8) -> Option<u64> {
        let Some(state) = &self.midi_take else {
            return None;
        };
        if pitch > 127 {
            return None;
        }
        let mut s = state.lock().unwrap();
        let (on, velocity) = s.pending.remove(&pitch)?;
        let gate = frame.saturating_sub(on).max(1);
        let note = MidiTakeNote {
            frame: on,
            pitch,
            velocity,
            gate,
        };
        let pos = s.notes.partition_point(|n| n.frame <= on);
        s.notes.insert(pos, note);
        Some(gate)
    }

    /// Converts the notes-only take's episode into the document merge
    /// payload: frames → fractional beats through the document's tempo/meter
    /// grid, the count-off end ([`CarmaEngine::recording_offset`]) as the
    /// origin every offset is measured against, and each note at its
    /// recording-relative offset with its gate in beats sorted ascending.
    /// The clip lands anchored at the project start (start 0), so played
    /// content never inherits the count-off's four beats. `Ok(None)` when no
    /// notes-only take is planned; an [`Err`] when the document has no
    /// usable grid (the stop then announces the failure and still succeeds).
    pub fn midi_take_merge(&self) -> Result<Option<MidiTakeMerge>, String> {
        let Some(track_id) = self.midi_take_target.clone() else {
            return Ok(None);
        };
        let (path, _) = self
            .plan_source
            .as_ref()
            .ok_or_else(|| "no project plan for this take".to_string())?;
        let grid = Self::click_line_from_file(path).map_err(|e| e.to_string())?;
        let origin = grid.fractional_beat_at_frame(self.recording_offset);
        let state = self
            .midi_take
            .as_ref()
            .ok_or_else(|| "no midi take episode".to_string())?;
        let notes = state.lock().unwrap();
        let mut out: Vec<config::MidiTakeNote> = notes
            .notes
            .iter()
            .map(|n| {
                let on = grid.fractional_beat_at_frame(n.frame);
                let off = grid.fractional_beat_at_frame(n.frame.saturating_add(n.gate));
                config::MidiTakeNote {
                    at_beats: on - origin,
                    pitch: n.pitch,
                    velocity: n.velocity,
                    gate_beats: (off - on).max(0.0),
                }
            })
            .collect();
        out.sort_by(|a, b| a.at_beats.total_cmp(&b.at_beats));
        drop(notes);
        Ok(Some(MidiTakeMerge {
            track_id,
            start_beats: 0.0,
            notes: out,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A 4-beat loop section at 120 bpm (24 000-frame beats).
    const SECTION: LoopSection = LoopSection {
        start: 0,
        end: 96_000,
        passes: None,
    };

    fn window(line: &mut MidiLine, position: u64, frames: usize) -> Vec<f32> {
        let mut out = vec![0.0f32; frames * CHANNELS];
        line.render(position, &mut out);
        out
    }

    fn peak(samples: &[f32]) -> f32 {
        samples.iter().fold(0.0f32, |a, s| a.max(s.abs()))
    }

    #[test]
    fn an_overhang_note_wraps_to_the_head_and_sounds_for_its_full_gate() {
        // Clip [0, 114 000) over a 96 000-frame section. A note starting at
        // 102 000 (past the section's end) wraps to 6 000 and must stay
        // audible for its whole 12 000-frame gate — at the onset, the body
        // and the tail of the wrapped span — and never before 6 000 or past
        // the fold zone's `clip_end - len` bound (18 000).
        let mut line = MidiLine::new(
            vec![TimedNote {
                pitch: 60,
                velocity: 100,
                start: 102_000,
                gate: 12_000,
            }],
            0,
            114_000,
            vec![SECTION],
            Box::new(synth::ToneInstrument::new()),
            None,
        );
        assert_eq!(
            peak(&window(&mut line, 0, 1_024)),
            0.0,
            "nothing yet at the head"
        );
        assert_eq!(
            peak(&window(&mut line, 4_000, 1_024)),
            0.0,
            "nothing before the wrap"
        );
        let onset = peak(&window(&mut line, 6_000, 1_024));
        assert!(onset > 0.01, "the wrapped onset must sound");
        let body = peak(&window(&mut line, 12_000, 1_024));
        assert!(
            body > 0.01,
            "the wrapped body must sound, not only the onset"
        );
        let tail = peak(&window(&mut line, 17_900, 512));
        assert!(tail > 0.01, "the wrapped tail must sound");
        assert_eq!(
            peak(&window(&mut line, 18_000, 1_024)),
            0.0,
            "the clip ends at 18 000"
        );
        assert_eq!(peak(&window(&mut line, 24_000, 1_024)), 0.0);
        assert_eq!(peak(&window(&mut line, 90_000, 1_024)), 0.0);
    }

    #[test]
    fn a_note_crossing_the_section_end_is_truncated_at_the_seam() {
        // A note [90 000, 102 000) starts inside the section, so the wrap
        // never re-bases it: while the section loops, its tail past 96 000 is
        // cut — it is not re-folded to the head (a continuous-content fold
        // like `ClipLine`'s would replay the tail there). Inside the section
        // it sounds up to the seam.
        let mut line = MidiLine::new(
            vec![TimedNote {
                pitch: 60,
                velocity: 100,
                start: 90_000,
                gate: 12_000,
            }],
            0,
            114_000,
            vec![SECTION],
            Box::new(synth::ToneInstrument::new()),
            None,
        );
        assert!(peak(&window(&mut line, 90_500, 512)) > 0.01);
        assert!(
            peak(&window(&mut line, 95_000, 512)) > 0.01,
            "still sounding at the seam"
        );
        // At the section head the seam's overhang content (this note's tail)
        // is silent: a crossing note is cut at the seam, never re-folded.
        assert_eq!(peak(&window(&mut line, 0, 1_024)), 0.0);
        assert_eq!(peak(&window(&mut line, 6_000, 1_024)), 0.0);
    }

    #[test]
    fn a_line_carries_the_resolved_instrument_config_through_the_getter() {
        let resolved = config::InstrumentConfig {
            id: Some("ivory".into()),
            format: Some("clap".into()),
            path: Some("plugins/ivory.clap".into()),
            plugin: None,
        };
        let mut line = MidiLine::new(
            vec![TimedNote {
                pitch: 60,
                velocity: 100,
                start: 0,
                gate: 1_024,
            }],
            0,
            114_000,
            // No loop section: the section head is a fold zone where body
            // content is replaced by wrapped overhangs, which would silence
            // the note at 0 — this test only checks identity carriage.
            vec![],
            Box::new(synth::ToneInstrument::new()),
            Some(resolved.clone()),
        );
        assert_eq!(line.instrument_config(), Some(&resolved));
        assert!(
            peak(&window(&mut line, 0, 1_024)) > 0.01,
            "the line must still render the voice"
        );
    }
}
