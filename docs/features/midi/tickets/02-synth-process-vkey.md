---
id: "02"
title: The carma synth process and the carma vkey client
kind: AFK
blocked_by: ["00", "01"]
touches: [synth, audio-io, cli]
verify: service
unsafe_with: []
---

## Outcome
Two new executables complete the loop. `carma synth` is the VST-instrument process: it
binds the real MIDI channel on the audio/midi seam (PipeWire MIDI port in real runs),
renders minimal polyphonic voices from frame-stamped note data, and its audio returns
through the engine's mix — track gain/pan/mute and automation stay engine-owned.
`carma vkey` is a raw-key terminal client: it maps computer keys to notes (octave
shift, velocity, gate = key hold), shows its keymap and echoes mapped-key presses on
its own screen, and sends `note` on/off only while a midi take is recording, using the
state/position events it subscribes to.

## Scope
- `synth` ships the `carma synth` binary against the instrument boundary from ticket 00:
  binds the real MIDI transport twin (PipeWire MIDI port; the fake twin stays the test
  path), consumes frame-stamped note data, renders polyphonic voices (velocity → gain,
  minimal envelope). A dead or missing synth is handled, not fatal: midi lines fall
  silent with an `error` event and the daemon keeps serving.
- `cli` adds `carma vkey`: a crossterm raw-key client speaking the JSONL socket (same
  connect/request path as `carma send`). Keymap: two octaves of piano keys, octave-shift
  keys, velocity-adjustment keys, gate = how long a key is held. It displays the keymap
  on start and via a help key, echoes each mapped press with its mapping on screen, and
  ignores unmapped keys. It subscribes to `state`/`position` and refuses to send while
  no midi take is recording (mapped presses still echo locally, nothing is sent). The
  engine stays UI-free: the vkey is a client, only protocol + socket.
- The `carma synth` process binds one instrument per daemon run; restarting it
  mid-playback re-attaches without touching the session.

## UI reference
Source: none — `carma vkey` is a terminal keymap, not visual UI; appearance is waived,
the reference is the keymap table defined in this ticket (keys → pitch/octave/velocity,
plus octave-shift and velocity keys). Authority: behavior only, per the waiver.

## Example
```text
$ carma vkey            # shows the keymap; subscribes to state/position
[key down "A", octave 4]  -> during a midi take: send note on (pitch 69, velocity n);
                            echo "A4 pitch 69 velocity 100" on screen
                           outside a take: echo only, nothing sent
[octave-shift down]      -> played octave 4 -> 5; subsequent notes map up an octave
[key release]            -> send note off (pitch 69)

$ carma synth            # binds the real MIDI port; clip playback becomes audible
kill carma synth         -> midi lines silent, error event, daemon keeps running
```

## Out of scope
Third-party synth drivers (FluidSynth-class) — a later exploration on the same
channel. Timbre design beyond minimal polyphonic voices. Any engine or protocol
change driven by the vkey's keymap. Hardware MIDI in/out beyond the internal
synth process (the seam's future input twin).

## Requirement confirmation

Confirmed by the owner on 2026-12-17: the transport is a Unix-domain socket
channel (the seam's carrier; a PipeWire MIDI port stays the seam's future
pluggable form and a later input twin for hardware MIDI — out of this epic).
The daemon binds one midi socket server per run; `carma synth` connects; a
synth restart re-attaches without touching the session. `carma synth` runs as
foreground by default (Ctrl-C stops it, `&` backgrounds it). The socket is
`<runtime>/carma/<slug>.midi.sock` (same slug/runtime derivation as the
control socket; owns its own path fn in the seam). The seam switch: fake runs
keep the in-process ToneInstrument (byte-identical behavior); real runs use
the socket transport twin behind the same `Instrument` boundary; `CARMA_MIDI=
transport` forces the transport even under fake audio for headless tests.
Engine plans gain an optional midi link; engine tests pass None (unchanged);
the dead/missing-synth state (silence + `error` broadcast, daemon stays alive,
re-attach on synth restart) lives in a shared daemon-owned link the supervisor
samples.

The vkey keymap (human-acceptance table for the reviewer check): base octave 4;
piano layout `a w s e d f t g y h u j k o l p ; '` = C C# D D# E F F# G G# A A# B
C C# D D# E F from C4=60; `z`/`x` shift the whole board one octave (clamped to
the MIDI range); velocity keys `1 2 3 4 5 6 7 8 9 0` set the note-on velocity
(key `1`=0, key `0`=127, key `9`=114 = 127·9/10, the rest linear); `?`
reprints the keymap (`h` stays a piano key — it cannot double as the help key
without breaking the two-octave row, so the earlier draft naming `h` was
amended to `?`). Echo (pitch name, octave, velocity) on mapped presses;
unmapped keys are ignored. Gate = key hold: note-on on press, note-off on
release; on a terminal that reports no releases, a re-press of a held key
closes it, so gate still follows the elapsed hold. Sends only while a midi
take is recording: on `state` events vkey asks `status` and keys off
`take.track` presence (the `state` event itself does not carry the take
kind). Scripted/pty scenarios drive vkey through `script`.

Scenario coverage agreed: vkey keymap/gate/echo logic unit tests in `cli`,
pty subprocess scenario against a fake daemon, daemon dead-synth scenario via
the forced midi socket transport, synth process run-loop scenarios via the
socket transport (no PipeWire in CI).

## Done when
- Scenario: keys mapped in the keymap send `note` on/off during a midi take and echo
  the mapping (pitch name, octave, velocity) on screen; outside a take they echo but
  send nothing; unmapped keys are ignored.
- Scenario: octave-shift and velocity keys change the played octave/velocity; gate
  follows key hold time; the recorded take reflects the played pitches and gates.
- Scenario: with a real PipeWire session, `carma synth` makes midi clip playback
  audible through the daemon's mix; killing it mid-playback leaves the daemon alive,
  midi lines silent, and an `error` event broadcast.
- Reviewer checks: keymap behavior matches the table in this ticket and is accepted
  by a human; workspace `cargo test`, fmt, clippy clean.
