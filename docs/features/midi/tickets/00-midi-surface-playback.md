---
id: "00"
title: Midi track surface and playback through the instrument seam
kind: AFK
blocked_by: []
touches: [config, audio-io, synth, engine, cli]
verify: service
unsafe_with: []
---

## Outcome
A `"type": "midi"` track whose note clips (pitch, velocity, gate) are beat-positioned
loads from `project.json` and plays back: the engine turns note clips into frame-stamped
note data over the audio/midi I/O seam, an in-process instrument double (the fake
transport twin, same shape as the fake device surface) renders audio, and that audio
returns through the track's static gain/pan/mute into the mix — deterministically
reproducible in tests, like every other `PlaybackSource`. `carma create midi-track`
scaffolds the track.

## Scope
- `config` reads `"type": "midi"` tracks: clips carry `position`/`length` in beats and a
  `content` with `notes[]`, each note `{ at: { beats }, pitch, velocity, gate: { beats } }`
  (pitch and velocity 0–127; `gate` a beat duration). Note positions are clip-relative
  offsets. Audio clips keep the ticks grid; a document without midi tracks behaves exactly
  as today; malformed entries are dropped by the reader, never an error.
- `audio-io` gains the MIDI seam: a narrow note-transport boundary with an in-process fake
  twin (the real PipeWire twin lands later). Transport-specific code stays behind the seam.
- `synth` (new crate): the instrument boundary (frame-stamped note data in → audio out) and
  a minimal polyphonic voice model (velocity → gain, short envelope), plus an in-process
  test double used by engine tests and the fake surface.
- `engine` plans midi tracks into a line over the seam, mixed through the track's
  `channel.gain`/`pan`/`mute`; note positions bind to frames once per plan through the
  beat grid (like automation curves), so a tempo/meter change relocates notes with the grid.
  Rendering stays positional: `render(position, out)` for a window is deterministic.
- `cli` adds `carma create midi-track [--output <bus-id>]`: a direct document write (like
  `carma create`/`import` — no daemon required; a `config` notify is sent when a daemon is
  up and `tracks` is a live-replan key, so a running session adopts the track at a
  boundary). `--output` defaults to the first bus (Master).

## Example
```text
# project.json (pseudocode shape) — midi track with one note clip
"tracks": [{ "id": "trk-1", "name": "Keys", "type": "midi",
  "channel": { "gain": {"value": 1.0}, "mute": {"value": false},
               "output": { "bus": "bus-master" } },
  "clips": [{ "id": "clip-1", "position": { "beats": 0.0 },
              "length": { "beats": 1.0 },
              "content": { "type": "midi", "notes": [
                { "at": { "beats": 0.0 }, "pitch": 60, "velocity": 100,
                  "gate": { "beats": 0.5 } } ] } }] }]

# sending play renders the tone exactly from beat 0 for the 0.5-beat gate at
# 120 bpm (frame 0..24000), scaled by velocity 100 and the track gain
play -> tone audible for 0.5 beats, silence after; mute -> silence
tempo[0].bpm 120 -> 95 (config set) relocates the note with the new grid
```

## Out of scope
Live note input (socket note commands), take capture, and the `carma synth` process —
all later slices. Automation curves on midi tracks. Anything except minimal tones.

## Done when
- Scenario: a midi track with a one-note clip renders the tone exactly for the
  note's gate at the clip's beat position, and silence before and after it.
- Scenario: velocity and the track's static gain scale the rendered amplitude;
  mute renders silence; pan places the tone in the stereo field.
- Scenario: a live `config set` tempo change relocates the note with the beat
  grid; a playback session adopts it at a quantum boundary.
- Scenario: `carma create midi-track` writes a playable midi track wired to the
  first bus (or the named `--output`); audio documents and audio playback are
  byte-identical to today.
- Reviewer checks: malformed midi clips (missing pitch, negative gate, bad type)
  are dropped without failing playback; workspace `cargo test`, fmt, clippy clean.

## Requirement confirmation

Confirmed by the owner on 2026-12-17: the minimal voice is a pure sine with a short
linear attack/release envelope, velocity mapped to amplitude (squared); polyphonic,
rendered by the in-process instrument double. The same voice core is what `carma synth`
runs in ticket 02 — 02 adds the process and transport, not a new timbre. Midi clips in
loop regions implement the slice + fold passes like audio `ClipLine`, including clips
crossing a section end (folded repetition, no double-sound or gap). `carma create
midi-track --output <bus-id>` validates the named bus (fail-fast, like the port check)
and defaults to the first bus when omitted; the default track name is "Midi Track"; a
real (non-fake) sink uses the same in-process tone until ticket 02 swaps in the real
MIDI transport.
