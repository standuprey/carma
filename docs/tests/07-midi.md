# Manual test — the whole MIDI flow on the laptop's onboard audio, no Scarlett

This manual (human-in-the-loop) verification exercises the whole MIDI epic on
this machine against **real hardware**: the laptop's onboard controller
serves as input and output (this machine's Scarlett has no MIDI ports, so the
note input stays the vkey — the keyboard *is* the controller). The `carma
synth` process renders the notes through the real sink, so every check is
heard over the speakers. These are the acceptance cues the automated tests
cannot produce: a human plays the vkey against the metronome, hears the notes
render, hears them move on an octave-shift, and hears a just-recorded audio
take play back from the track it was recorded into.

Four terminals are used: A the daemon, B the `send`/`config` commands, C the
synth process, and D the vkey when playing notes. All `carma` commands run
from inside `target/release` (the built binary) and are written as `carma`.

## Prerequisites

- Built binary: from the repo root, `cargo build --release` produces
  `target/release/carma`.
- PipeWire is running (the default on this machine) and `carma devices`
  lists at least one input and one output. On this machine the laptop's
  onboard controller provides them (`Ryzen HD Audio Controller Internal
  Stereo Microphone` / `Digital Microphone` in, `Speaker` out) — no Scarlett
  needed.
- A project to work in. The checks below assume `~/.carma/projects/midi`; the
  first steps create it.

## Step 0 — scaffold a project

The run uses a real `carma create` scaffold (no env hooks):

```sh
carma create "Midi"
cd ~/.carma/projects/midi
carma config set metronome.enabled true
```

`create` scaffolds the Master bus and the metronome already routed to the
first output (the laptop's speaker on this machine), counting off one bar at
120 bpm — only the metronome defaults to off, so the one `config set` turns
the click on for the takes below. Port ids are project-local, so read them
with `carma config get ports` — `<first-input-id>` is the mic, `<output-id>`
the speaker (re-route `metronome.output.port` and
`buses[0].channel.output.port` to a different output if some other device
should be heard).

## Step 1 — authoring: midi track, audio track

```sh
carma create midi-track
carma create audio-track
```

Both print the new track's id and append them to `tracks[]`. Note
`<midi-id>` and `<audio-id>` (look them up with `carma config get tracks`;
`tracks[0]` is the midi track, `tracks[1]` the audio track).
A direct document write: these need no daemon.

## Step 2 — start the daemon and the instrument

Terminal A runs the daemon, terminal C the instrument process (notes render
through it — there is no in-process double on real hardware):

```sh
carma daemon    # terminal A
carma synth &   # terminal C: the instrument process
```

All subsequent checks run from terminal B (same project directory); the vkey
runs in terminal D when a check needs it.

## Check A — a vkey take against the metronome merges one clip at stop

Terminal D runs the raw-key client, terminal B drives the take:

```sh
carma vkey                          # terminal D
carma send record --track "<midi-id>"  # terminal B
```

Expected:

- Terminal D prints the keymap and `status` shows the notes take
  (`take.track` = the midi id); the 1-bar count-off clicks out of the
  speakers, then the take moves to `recording`.
- Press some notes on the vkey for a couple of seconds — key presses echo on
  the vkey screen and the notes render through the instrument while the take
  records. An old clip heard over the new one is not possible in a fresh
  project; the target track's own clips are muted in its take bed.
- A take can also be played by hand with the note commands (the vkey's wire
  twin):

  ```sh
  carma send note on 60 100
  carma send note off 60
  ```

  The on echoes `{"pitch":60}`; the off echoes the on→off gate in frames.

- `carma send status` while recording reports `{"state":"recording",
  "take":{"track":"<midi-id>","notes":N}}` with N the completed notes.

Stop the take:

```sh
carma send stop
```

Expected: `{"notes":N}` and `project.json` gained exactly one midi clip on
`<midi-id>`: `position.beats` = 0 (the take is anchored at the project
start — the count-off is a performer cue, never arrangement space, so the
content never starts a bar in), notes sorted by onset at clip-relative
`at.beats` measured from the count-off end, each with its captured velocity
and gate. Takes fold, they never delete: a re-take appends a newer clip on
top of the old one, and at playback the newest take wins wherever clips
overlap — the older content stays in the document, rendered silent
underneath.

## Check B — the merged clip plays back

```sh
carma send play
carma send status
carma send stop
```

Expected: `status` reports `playing` while a play session runs and the merged
clip renders audibly through the synth process. `stop` reports the session
position.

## Check C — octave-shift while playing

With the play session running (or the take's monitor): press the octave-shift
keys on the vkey (documented on its screen) while holding a note. Expected:
the note's rendering moves an octave — live, without restarting the session,
and audibly — and the shift is reflected in the vkey's note visuals. Release
the shift keys and the note returns.

## Check D — `create audio-track --source` makes a just-recorded take playable

Record a plain audio take first:

```sh
carma send record
carma send stop
carma config get sources
```

Expected: `sources[]` gained one entry (`media/take_<timestamp>.wav` with its
`frames`). Copy that id `<take-src>` and scaffold a playable track:

```sh
carma create audio-track --source "<take-src>"
carma send play
```

Expected: the new audio track contains one clip at `position.audio` 0 with
`length.audio` = the source's full frames in ticks — the take plays back from
the track immediately.

## Check E — `send record --input-port --track <audio-id>` appends the take

```sh
carma send record --input-port "<first-input-id>" --track "<audio-id>"
carma send stop
carma config get sources
carma config get 'tracks[<audio-index>]'
```

Expected:

- The take records as normal (input port, WAV, count-off, click bed); its
  own existing clips are muted in its take bed.
- At stop: `sources[]` gained the take's WAV **and** `<audio-id>` gained one
  clip at `position.audio` = 0 (the take anchors at the project start like a
  midi take; the WAV already begins at capture, so the count-off never
  becomes arrangement space) with `length.audio` = the recorded frames in
  ticks, `content.source` = the new take source — the take is immediately
  playable on the track it was recorded into.
- An unknown `<audio-id>` never records: `send record --track
  no-such-track` answers `no track with id no-such-track` before anything
  starts; `--input-port` with a midi `--track` target answers the
  `mutually exclusive` refusal (a notes-only take has no capture port).

## Check F — authoring refusals

```sh
carma create audio-track --source no-such-source
carma create audio-track --output no-such-bus
```

Expected: both fail with a concrete error before writing anything; the
document is untouched.

## Check G — a plain take still places no clip

```sh
carma send record
carma send stop
carma config get tracks
```

Expected: the take registers its source as always, and **no** clip was
appended to any track (`--track` is the only clip-placing take shape).
