//! The `carma vkey` terminal client: a raw-key map from computer keys to
//! MIDI notes (octave shift, velocity, gate = key hold) that speaks the
//! daemon's JSONL socket and only sends `note` commands while a midi take is
//! recording. Pure logic here — the terminal I/O lives in the CLI wiring.

use std::collections::BTreeMap;

/// The base octave of the board's first key when no shift happened.
const BASE_OCTAVE: i8 = 4;
/// The note-on velocity a fresh board uses.
const BASE_VELOCITY: u8 = 100;
/// The board's octave range that still fits the MIDI 0–127 pitch range: the
/// board's first key sits at `12 * (octave + 1)` and its top key 17
/// semitones above that, so octave 8 tops out at pitch 125 and octave -1 at
/// pitch 0.
const MIN_OCTAVE: i8 = -1;
const MAX_OCTAVE: i8 = 8;
/// Semitone offset of each white piano key from the board's first key.
const WHITE_KEYS: &[(char, u8)] = &[
    ('a', 0),
    ('s', 2),
    ('d', 4),
    ('f', 5),
    ('g', 7),
    ('h', 9),
    ('j', 11),
    ('k', 12),
    ('l', 14),
    (';', 16),
    ('\'', 17),
];
/// Semitone offset of each black (sharp) key from the board's first key.
const BLACK_KEYS: &[(char, u8)] = &[
    ('w', 1),
    ('e', 3),
    ('t', 6),
    ('y', 8),
    ('u', 10),
    ('o', 13),
    ('p', 15),
];

/// The key → note/control table and the current board state.
pub struct Keymap {
    octave: i8,
    velocity: u8,
}

/// What one mapped key press means.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyAction {
    /// A piano key: play/close the note at this MIDI pitch.
    Note { pitch: u8 },
    /// A velocity key: set the note-on velocity.
    SetVelocity(u8),
    /// An octave key: shift the whole board one octave (+1 up, -1 down).
    ShiftOctave(i8),
    /// Reprint the keymap.
    Help,
}

/// A key-down, key-up or auto-repeat event from the terminal. A terminal
/// that reports keyboard event types (the pushed `REPORT_EVENT_TYPES`
/// enhancement) distinguishes the three; a dumb terminal only ever reports
/// `Press`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyKind {
    Press,
    Repeat,
    Release,
}

/// One outcome of a key event.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VkeyEvent {
    /// A note-on to send during a midi take.
    NoteOn { pitch: u8, velocity: u8 },
    /// A note-off to send during a midi take (the daemon measures the gate).
    NoteOff { pitch: u8 },
    /// A line for the vkey's own screen.
    Echo(String),
}

/// The vkey state machine: the keymap plus which note keys are currently
/// held and whether a midi take is recording.
pub struct Vkey {
    pub keymap: Keymap,
    recording: bool,
    held: BTreeMap<char, u8>,
    /// Whether the terminal has proven it reports distinct press/repeat/
    /// release events (the pushed `REPORT_EVENT_TYPES` keyboard enhancement
    /// answered with a `Repeat` or `Release`). Until that proof the vkey
    /// assumes a dumb terminal and a re-press of a held key closes it.
    event_types: bool,
}

impl Keymap {
    /// A fresh board: base octave 4 (the first key is C4 = MIDI 60), note-on
    /// velocity 100.
    pub fn new() -> Self {
        Keymap {
            octave: BASE_OCTAVE,
            velocity: BASE_VELOCITY,
        }
    }

    /// The action for one raw key byte; `None` for an unmapped key. Letter
    /// keys map case-insensitively (shift+letter plays the same note), the
    /// board's black keys and the octave/velocity/help keys are exact.
    pub fn action_for(&self, key: char) -> Option<KeyAction> {
        let key = key.to_ascii_lowercase();
        if let Some((_, semitone)) = WHITE_KEYS.iter().find(|(k, _)| *k == key) {
            return Some(KeyAction::Note {
                pitch: self.pitch_for(*semitone),
            });
        }
        if let Some((_, semitone)) = BLACK_KEYS.iter().find(|(k, _)| *k == key) {
            return Some(KeyAction::Note {
                pitch: self.pitch_for(*semitone),
            });
        }
        match key {
            'z' => Some(KeyAction::ShiftOctave(-1)),
            'x' => Some(KeyAction::ShiftOctave(1)),
            '?' => Some(KeyAction::Help),
            '1'..='9' | '0' => Some(KeyAction::SetVelocity(velocity_for(key))),
            _ => None,
        }
    }

    /// The board's base octave.
    pub fn octave(&self) -> i8 {
        self.octave
    }

    /// The current note-on velocity.
    pub fn velocity(&self) -> u8 {
        self.velocity
    }

    /// Sets the note-on velocity, clamped to the MIDI range.
    pub fn set_velocity(&mut self, velocity: u8) {
        self.velocity = velocity.min(127);
    }

    /// Shifts the board's base octave, clamped so the whole board still fits
    /// the MIDI pitch range.
    pub fn shift_octave(&mut self, dir: i8) {
        self.octave = (self.octave + dir).clamp(MIN_OCTAVE, MAX_OCTAVE);
    }

    /// The MIDI pitch of the key `semitone` semitones above the board's first
    /// key, clamped to 0–127.
    fn pitch_for(&self, semitone: u8) -> u8 {
        let start = 12 * (i32::from(self.octave) + 1);
        (start + i32::from(semitone)).clamp(0, 127) as u8
    }

    /// The pitch name of a MIDI note, sharp spelling ("C#4", "A4").
    pub fn pitch_name(pitch: u8) -> String {
        const NAMES: [&str; 12] = [
            "C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B",
        ];
        let octave = i32::from(pitch) / 12 - 1;
        format!("{}{octave}", NAMES[usize::from(pitch % 12)])
    }

    /// The keymap table printed on start and on the help key.
    pub fn help_text(&self) -> String {
        format!(
            "\
carma vkey — keymap
  white keys:  a s d f g h j k l ; '   (C4..F5 at base octave 4)
  black keys:  w e t y u o p           (sharps)
  octave:      z down / x up           (the whole board shifts one octave)
  velocity:    1 2 3 4 5 6 7 8 9 0     (0..127, default 100)
  help:        ?                       (this table)
  quit:        Esc or Ctrl-C
octave {} · velocity {}",
            self.octave, self.velocity
        )
    }
}

/// The velocity a number-row key sets: `1` is silent (0), `0` is maximum
/// (127) and `n` is 127·n/10, the linear scale the keymap table promises.
fn velocity_for(key: char) -> u8 {
    match key {
        '1' => 0,
        '0' => 127,
        '2'..='9' => ((127 * (u32::from(key as u8 - b'0')) + 5) / 10) as u8,
        _ => unreachable!("only the number row reaches velocity_for"),
    }
}

impl Vkey {
    /// A fresh vkey: default board, not recording, nothing held, and still
    /// on the dumb-terminal fallback until a `Repeat`/`Release` proves the
    /// terminal reports event types.
    pub fn new() -> Self {
        Vkey {
            keymap: Keymap::new(),
            recording: false,
            held: BTreeMap::new(),
            event_types: false,
        }
    }

    /// Tells the vkey whether a midi take is currently recording (learned
    /// from the `state`/`status` subscription).
    pub fn set_recording(&mut self, midi_take_recording: bool) {
        self.recording = midi_take_recording;
    }

    /// Switches the vkey to the terminal's proven event-type semantics: only
    /// after a `Repeat` or `Release` key event arrives does the vkey trust
    /// the terminal to distinguish press/hold/release (a terminal that
    /// ignored the enhancement query keeps sending plain presses and stays
    /// on the re-press-to-close fallback).
    pub fn set_event_types(&mut self, proven: bool) {
        self.event_types = proven;
    }

    /// One key event. Mapped presses echo their mapping and (while a midi
    /// take records) send the matching note; unmapped keys change nothing.
    /// Gate = key hold: on a terminal that reports event types, a press
    /// opens a note, auto-repeat is ignored and a release closes it; on a
    /// terminal that never reports releases (the dumb-terminal fallback), a
    /// re-press of a held key closes it so the gate still follows the
    /// elapsed hold. The close always uses the pitch stored at note-on, so
    /// an octave shift while a key is held cannot send a note-off for a
    /// different pitch (the daemon counts that as a stray off and never
    /// closes the held note, which would drop it from the take).
    pub fn on_key(&mut self, key: char, kind: KeyKind) -> Vec<VkeyEvent> {
        let Some(action) = self.keymap.action_for(key) else {
            return Vec::new();
        };
        match action {
            KeyAction::Note { pitch } => match kind {
                // Auto-repeat of a held key never retriggers or toggles the
                // note (and, in the fallback, would read as a re-press).
                KeyKind::Repeat => Vec::new(),
                // A release closes the note; a stray release of an unheld
                // key changes nothing.
                KeyKind::Release => self.close_note(key),
                // Dumb-terminal fallback: no release ever arrives, so a
                // re-press of a held key closes it.
                KeyKind::Press if self.held.contains_key(&key) && !self.event_types => {
                    self.close_note(key)
                }
                // A press of an already-held key while the terminal reports
                // event types is a duplicated press (repeats arrive as
                // `Repeat`): it must not toggle the still-heard note.
                KeyKind::Press if self.held.contains_key(&key) => Vec::new(),
                KeyKind::Press => {
                    self.held.insert(key, pitch);
                    let velocity = self.keymap.velocity;
                    let mut events = vec![VkeyEvent::Echo(format!(
                        "{} pitch {} velocity {}",
                        Keymap::pitch_name(pitch),
                        pitch,
                        velocity
                    ))];
                    if self.recording {
                        events.push(VkeyEvent::NoteOn { pitch, velocity });
                    }
                    events
                }
            },
            KeyAction::SetVelocity(velocity) => {
                self.keymap.set_velocity(velocity);
                vec![VkeyEvent::Echo(format!(
                    "velocity {}",
                    self.keymap.velocity()
                ))]
            }
            KeyAction::ShiftOctave(dir) => {
                self.keymap.shift_octave(dir);
                vec![VkeyEvent::Echo(format!("octave {}", self.keymap.octave()))]
            }
            KeyAction::Help => vec![VkeyEvent::Echo(self.keymap.help_text())],
        }
    }

    /// Closes the held note `key` (if any): echoes the off and, while a midi
    /// take records, sends the note-off with the pitch stored at note-on.
    /// Returns nothing for a stray close of an unheld key.
    fn close_note(&mut self, key: char) -> Vec<VkeyEvent> {
        if let Some(held_pitch) = self.held.remove(&key) {
            let mut events = vec![VkeyEvent::Echo(format!(
                "{} pitch {} off",
                Keymap::pitch_name(held_pitch),
                held_pitch
            ))];
            if self.recording {
                events.push(VkeyEvent::NoteOff { pitch: held_pitch });
            }
            events
        } else {
            Vec::new()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vkey() -> Vkey {
        Vkey::new()
    }

    /// The piano row in musical order from the board's first key.
    const ROW: [char; 18] = [
        'a', 'w', 's', 'e', 'd', 'f', 't', 'g', 'y', 'h', 'u', 'j', 'k', 'o', 'l', 'p', ';', '\'',
    ];

    #[test]
    fn the_piano_row_maps_two_octaves_from_middle_c() {
        let k = Keymap::new();
        for (key, semitone) in ROW.iter().zip(0..18) {
            assert_eq!(
                k.action_for(*key),
                Some(KeyAction::Note {
                    pitch: 60 + semitone
                }),
                "{key:?} must be the {semitone}-semitone key"
            );
        }
    }

    #[test]
    fn octave_shift_moves_the_whole_board_and_clamps_to_the_midi_range() {
        let mut k = Keymap::new();
        assert_eq!(k.octave(), 4);
        k.shift_octave(1);
        assert_eq!(k.octave(), 5);
        assert_eq!(k.action_for('a'), Some(KeyAction::Note { pitch: 72 }));
        k.shift_octave(-1);
        assert_eq!(k.action_for('a'), Some(KeyAction::Note { pitch: 60 }));
        // Down past the bottom of the MIDI range stays at C-1 (pitch 0).
        for _ in 0..20 {
            k.shift_octave(-1);
        }
        assert_eq!(k.octave(), -1);
        assert_eq!(k.action_for('a'), Some(KeyAction::Note { pitch: 0 }));
        // Up past the top stays at the last octave where the board fits
        // (octave 8: top key F above C = 125).
        for _ in 0..40 {
            k.shift_octave(1);
        }
        assert_eq!(k.octave(), 8);
        assert_eq!(k.action_for('\''), Some(KeyAction::Note { pitch: 125 }));
    }

    #[test]
    fn velocity_keys_set_the_note_on_velocity() {
        let expected = [
            ('1', 0u8),
            ('2', 25),
            ('3', 38),
            ('4', 51),
            ('5', 64),
            ('6', 76),
            ('7', 89),
            ('8', 102),
            ('9', 114),
            ('0', 127),
        ];
        for (key, velocity) in expected {
            let k = Keymap::new();
            assert_eq!(
                k.action_for(key),
                Some(KeyAction::SetVelocity(velocity)),
                "{key:?} must set velocity {velocity}"
            );
            let mut k = k;
            k.set_velocity(velocity);
            assert_eq!(k.velocity(), velocity);
        }
    }

    #[test]
    fn unmapped_keys_are_ignored() {
        let k = Keymap::new();
        for key in ['q', '=', '/', 'i', '\u{0}'] {
            assert_eq!(k.action_for(key), None, "{key:?} must be unmapped");
        }
        let mut v = vkey();
        assert!(
            v.on_key('q', KeyKind::Press).is_empty(),
            "an unmapped press must change nothing"
        );
    }

    #[test]
    fn a_press_echoes_its_mapping_and_sends_nothing_outside_a_take() {
        let mut v = vkey();
        let events = v.on_key('a', KeyKind::Press);
        assert_eq!(
            events,
            vec![VkeyEvent::Echo("C4 pitch 60 velocity 100".into())]
        );
    }

    #[test]
    fn a_press_during_a_midi_take_sends_note_on() {
        let mut v = vkey();
        v.set_recording(true);
        let events = v.on_key('a', KeyKind::Press);
        assert_eq!(
            events,
            vec![
                VkeyEvent::Echo("C4 pitch 60 velocity 100".into()),
                VkeyEvent::NoteOn {
                    pitch: 60,
                    velocity: 100
                },
            ]
        );
    }

    #[test]
    fn a_release_sends_note_off_and_echoes() {
        let mut v = vkey();
        v.set_recording(true);
        let _ = v.on_key('a', KeyKind::Press);
        let events = v.on_key('a', KeyKind::Release);
        assert_eq!(
            events,
            vec![
                VkeyEvent::Echo("C4 pitch 60 off".into()),
                VkeyEvent::NoteOff { pitch: 60 },
            ]
        );
    }

    #[test]
    fn a_repress_of_a_held_key_closes_it_like_a_dumb_terminal_release() {
        let mut v = vkey();
        v.set_recording(true);
        let on = v.on_key('a', KeyKind::Press);
        let off = v.on_key('a', KeyKind::Press);
        assert!(
            on.iter()
                .any(|e| matches!(e, VkeyEvent::NoteOn { pitch: 60, .. })),
            "the first press sends the note-on: {on:?}"
        );
        assert!(
            off.iter()
                .any(|e| matches!(e, VkeyEvent::NoteOff { pitch: 60 })),
            "a re-press of a held key must close it: {off:?}"
        );
        let again = v.on_key('a', KeyKind::Press);
        assert!(
            again
                .iter()
                .any(|e| matches!(e, VkeyEvent::NoteOn { pitch: 60, .. })),
            "a third press starts a fresh note: {again:?}"
        );
    }

    #[test]
    fn closing_a_held_key_after_an_octave_shift_uses_the_note_on_pitch() {
        let mut v = vkey();
        v.set_recording(true);
        let _ = v.on_key('a', KeyKind::Press); // opens C4 (60)
        let _ = v.on_key('x', KeyKind::Press); // shift up to octave 5
        let events = v.on_key('a', KeyKind::Release);
        assert_eq!(
            events,
            vec![
                VkeyEvent::Echo("C4 pitch 60 off".into()),
                VkeyEvent::NoteOff { pitch: 60 },
            ],
            "the close must use the note-on pitch, not the shifted board"
        );
        // The same holds for the dumb-terminal re-press close.
        let _ = v.on_key('a', KeyKind::Press);
        let _ = v.on_key('z', KeyKind::Press); // shift down to octave 4
        let events = v.on_key('a', KeyKind::Press); // closes the held C5
        assert!(
            events
                .iter()
                .any(|e| matches!(e, VkeyEvent::NoteOff { pitch: 72 })),
            "a re-press close must use the held pitch too: {events:?}"
        );
    }

    #[test]
    fn velocity_and_octave_changes_apply_to_the_next_note() {
        let mut v = vkey();
        v.set_recording(true);
        let _ = v.on_key('9', KeyKind::Press); // velocity 114
        let _ = v.on_key('x', KeyKind::Press); // octave 5
        let events = v.on_key('a', KeyKind::Press);
        assert_eq!(
            events,
            vec![
                VkeyEvent::Echo("C5 pitch 72 velocity 114".into()),
                VkeyEvent::NoteOn {
                    pitch: 72,
                    velocity: 114
                },
            ]
        );
    }

    #[test]
    fn sharp_notes_spell_with_a_hash() {
        let mut v = vkey();
        v.set_recording(true);
        let events = v.on_key('w', KeyKind::Press);
        assert_eq!(
            events[0],
            VkeyEvent::Echo("C#4 pitch 61 velocity 100".into())
        );
        assert_eq!(
            events[1],
            VkeyEvent::NoteOn {
                pitch: 61,
                velocity: 100
            }
        );
    }

    #[test]
    fn help_prints_the_keymap_table() {
        let mut v = vkey();
        let events = v.on_key('?', KeyKind::Press);
        assert_eq!(events.len(), 1, "help must only echo: {events:?}");
        let VkeyEvent::Echo(text) = &events[0] else {
            panic!("help must echo");
        };
        for needle in ["keymap", "octave", "z", "x", "velocity", "C4"] {
            assert!(text.contains(needle), "help must mention {needle}: {text}");
        }
    }

    #[test]
    fn control_keys_never_send_notes_even_while_recording() {
        let mut v = vkey();
        v.set_recording(true);
        for key in ['z', 'x', '1', '9', '0', '?'] {
            for event in v.on_key(key, KeyKind::Press) {
                assert!(
                    !matches!(event, VkeyEvent::NoteOn { .. } | VkeyEvent::NoteOff { .. }),
                    "{key:?} must not send a note: {event:?}"
                );
            }
        }
    }

    #[test]
    fn with_event_types_a_repeat_never_toggles_the_held_note() {
        let mut v = vkey();
        v.set_event_types(true);
        v.set_recording(true);
        let on = v.on_key('a', KeyKind::Press);
        assert!(
            on.iter()
                .any(|e| matches!(e, VkeyEvent::NoteOn { pitch: 60, .. })),
            "the press opens the note: {on:?}"
        );
        // A terminal reporting event types emits auto-repeat as `Repeat`:
        // ignoring it keeps the note open while the key is held.
        assert!(
            v.on_key('a', KeyKind::Repeat).is_empty(),
            "repeat of a held key must change nothing"
        );
        assert!(
            v.on_key('a', KeyKind::Repeat).is_empty(),
            "repeated repeats keep the note open"
        );
        let off = v.on_key('a', KeyKind::Release);
        assert_eq!(
            off,
            vec![
                VkeyEvent::Echo("C4 pitch 60 off".into()),
                VkeyEvent::NoteOff { pitch: 60 },
            ]
        );
    }

    #[test]
    fn with_event_types_a_press_of_a_held_key_does_not_toggle() {
        let mut v = vkey();
        v.set_event_types(true);
        v.set_recording(true);
        let _ = v.on_key('a', KeyKind::Press);
        assert!(
            v.on_key('a', KeyKind::Press).is_empty(),
            "a duplicate press (no release in between) must not toggle the note"
        );
        // The real release closes it; a fresh press opens a new note.
        let off = v.on_key('a', KeyKind::Release);
        assert!(off
            .iter()
            .any(|e| matches!(e, VkeyEvent::NoteOff { pitch: 60 })));
        let again = v.on_key('a', KeyKind::Press);
        assert!(
            again
                .iter()
                .any(|e| matches!(e, VkeyEvent::NoteOn { pitch: 60, .. })),
            "a press after the release opens a fresh note"
        );
    }

    #[test]
    fn without_event_types_a_press_of_a_held_key_still_closes_it() {
        // The dumb-terminal fallback: no releases ever arrive, so a re-press
        // closes the note (the run-sheet feel check confirms it).
        let mut v = vkey();
        v.set_recording(true);
        let _ = v.on_key('a', KeyKind::Press);
        let off = v.on_key('a', KeyKind::Press);
        assert!(
            off.iter()
                .any(|e| matches!(e, VkeyEvent::NoteOff { pitch: 60 })),
            "a fallback re-press must close the held note"
        );
    }
}
