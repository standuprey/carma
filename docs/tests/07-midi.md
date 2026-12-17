# Manual test — the whole MIDI flow headless, plus the audible PipeWire variant

This manual (human-in-the-loop) verification exercises the whole MIDI epic on
this machine **without a Scarlett**: the fake surface (`CARMA_CAPTURE=fake`)
stands in for every device, so the take, the notes-only path, the merge, the
authoring commands and the playback plan all run with no hardware. The real
device variant (Variant B) replaces the fake surface with a PipeWire output
and the in-process tone double with the `carma synth` process, so the same
flow is heard over the speakers. These are the acceptance cues the automated
tests cannot produce: a human plays the vkey against the metronome, hears the
notes render, hears them move on an octave-shift, and hears a just-recorded
audio take play back from the track it was recorded into.

Two terminals are used (A: the daemon/synth; B: the `send`/`config` commands;
C: the vkey when playing notes). All `carma` commands run from inside
`target/release` (the built binary) and are written as `carma`.

## Prerequisites

- Built binary: from the repo root, `cargo build --release` produces
  `target/release/carma`.
- No Scarlett needed: the headless flow uses the fake device surface only.
  For Variant B, PipeWire is running (the default on this machine) and some
  output device is visible in `carma devices`.
- A project to work in. The checks below assume `~/carma-midi/midi`; the
  first steps create it.

## Step 0 — scaffold a project

The headless run starts from a real `carma create` scaffold. `create` lists
the live PipeWire surface, but run it under the **scaffolding** fake hook
`CARMA_DEVICES=fake` (read only by `create`/`devices` — a different switch
from the session fake below) so the project's ports are named exactly as the
headless session resolves them (`Fake Input 1`, `Fake Headphones`):

```sh
CARMA_DEVICES=fake carma create ~/carma-midi "Midi"
cd ~/carma-midi/midi
carma config set metronome.enabled true
```

The scaffold carries the fake device names with the Master bus and the
metronome already routed to the first output (`Fake Headphones`), counting
off one bar at 120 bpm — `create` only defaults the metronome to off, so
the single `config set` turns the click on for the takes below. Every
*session* command (the daemon, `send`, vkey) keeps `CARMA_CAPTURE=fake`;
`CARMA_DEVICES=fake` above applied only to the scaffold. Variant B's
starting point is the same `carma create` without the env hooks (a real
project whose ports name live devices).

## Step 1 — authoring: midi track, audio track

```sh
carma create midi-track
carma create audio-track
```

Both print the new track's id and append them to `tracks[]`. Note
`<midi-id>` and `<audio-id>` (look them up with `carma config get tracks`;
`tracks[0]` is the midi track, `tracks[1]` the audio track).
A direct document write: these need no daemon.

## Step 2 — start the daemon (headless)

Terminal A:

```sh
cd ~/carma-midi/midi
CARMA_CAPTURE=fake carma daemon
```

All subsequent checks run from terminal B (same directory, same env).

## Check A — a vkey take against the metronome merges one clip at stop

Terminal C runs the raw-key client, terminal B drives the take:

```sh
CARMA_CAPTURE=fake carma vkey        # terminal C
carma send record --track "<midi-id>"  # terminal B
```

Expected:

- Terminal C prints the keymap and `status` shows the notes take
  (`take.track` = the midi id); the 1-bar count-off clicks (audible only in
  Variant B; headless the click still renders to the fake sink), then the
  take moves to `recording`.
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
`<midi-id>`: `position.beats` = the take-start beat (the count-off end, beat
4 with a 1-bar 4/4 pre-roll), notes sorted by onset at clip-relative
`at.beats`, each with its captured velocity and gate. A re-take over the same
span replaces the notes there (the span's old notes are removed).

## Check B — the merged clip plays back

```sh
carma send play
carma send status
carma send stop
```

Expected: `status` reports `playing` while a play session runs and the merged
clip renders through the instrument (audible in Variant B; headless verified
by the automated playback scenarios). `stop` reports the session position.

## Check C — octave-shift while playing

With the play session running (or the take's monitor): press the octave-shift
keys on the vkey (documented on its screen) while holding a note. Expected:
the note's rendering moves an octave — live, without restarting the session —
and the shift is reflected in the vkey's note visuals. Release the shift
keys and the note returns. (Headless, the shift is verifiable on the vkey
screen; audible in Variant B.)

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
the track immediately (audible in Variant B).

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
  clip at `position.audio` = the take-start position (the count-off end in
  ticks; 0 without a pre-roll) with `length.audio` = the recorded frames in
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

## Variant B — same flow with a real PipeWire output (audible)

Variant B needs a *real project*: the Step 0 scaffold names the fake surface
(`Fake Input 1` / `Fake Headphones`), which does not resolve on the real
PipeWire graph. Scaffold a second, real project with no env hooks (this
machine's Scarlett has no MIDI ports, so the input side stays the vkey — the
keyboard *is* the controller; only the audio output becomes hardware). The
laptop's onboard controller is enough — the `carma devices` list carries
input/output entries with no Scarlett attached):

```sh
carma create ~/carma-midi-real "Midi Real"
cd ~/carma-midi-real/midi_real
carma create midi-track
carma create audio-track
carma config set metronome.enabled true
carma devices   # find a real output id, then route the click and the bus to it
carma config set 'metronome.output.port' <real-output-id>
carma config set 'buses[0].channel.output.port' <real-output-id>
```

Then repeat the checks with the device surface and the synth process instead
of the fake sink and the in-process double:

```sh
carma daemon        # terminal A: real devices
carma synth &       # terminal C: the instrument process
carma vkey          # terminal D: play notes audibly
```

Run Check A once more: the metronome count-off clicks from the output device,
vkey notes sound while the take records (through the synth process), the
merged clip plays back on `send play`, and the octave shift (Check C) moves
the sounding note. Run Check E once more: the recorded audio take is heard
back through `<audio-id>` on `send play`. The checks, the wire protocol and
the document writes are identical; only the sink and the instrument are real.

## Result

Run 2026-12-17 on this machine, headless (fake surface), release build —
performed against the then-hand-written scaffold (port ids `in-1`/
`out-main`); a `carma create` scaffold generates fresh port ids, so
substitute the printed ones in the commands below. `target/release/carma`,
daemon socket under a scratch `XDG_RUNTIME_DIR`, the vkey exercises under a
pty. All checks below pass; extracted values are noted.

```text
Check A (vkey/note take vs metronome, merge at stop):       PASS
  - count-off take: `status` showed count-off during the 1-bar pre-roll and
    `recording` after; a note inside the pre-roll is dropped (gate 0) and a
    stop before capture aborts with `{"aborted":"count-off"}` leaving no clip.
  - a played C5 (pitch 72 via the vkey at octave 5) and 3 `send note` pairs
    merged on stop: clip at `position.beats` 4.0 (= the count-off end / take
    start), notes sorted clip-relative with captured velocities and gates.
Check B (merged clip plays back):                           PASS
  - `send play` on the merged midi clip ran (1 line) and stopped with a
    session position.
Check C (octave-shift while playing):                       PASS
  - vkey octave shift while a playing session ran: `x`→"octave 5", `z`→
    "octave 4" echoes on the client screen; the shifted board played C5 then
    moved back. (Audible movement itself is the Variant B check.)
Check D (create audio-track --source plays a recorded take): PASS
  - a plain take registered source `take_20261217_003606` (26440 frames);
    `create audio-track --source` scaffolded a clip at `position.audio` 0
    with `length.audio` 155467200 (= 26440 × 5880), source ref set; `send
    play` rendered 3 lines (midi clip + both audio clips).
Check E (record --input-port --track appends the clip):     PASS
  - `send record --input-port in-1 --track <audio>` recorded to media/;
    stop wrote 26454 frames and appended one clip at `position.audio`
    564480000 (the count-off end: the 1-bar pre-roll is 96000 frames × 5880)
    with `length.audio` 155549520 (= 26454 × 5880) and `content.source` =
    the registered take; `sources[]` gained the take entry. Refusals verified:
    unknown id ("no track with id …"), midi target + input-port
    ("mutually exclusive"). The staged config events (`sources[0]` then
    `tracks[0].clips[0]`) are asserted by the daemon scenarios.
Check F (authoring refusals fail before writing):           PASS
  - `create audio-track --source no-such-source` and `--output no-such-bus`
    both fail with a concrete error; the document is untouched.
Check G (plain take places no clip):                        PASS
  - a plain take: sources grew (3 after three takes) while track clips stayed
    at 4 (midi ×2 + audio ×2) — no clip is ever auto-placed without
    `--track`.
Variant B (audible flow through the real output + synth):   PASS
  - run 2026-12-17 on this machine's onboard audio, no Scarlett:
    `carma devices` lists the laptop's controller (inputs "Ryzen HD Audio
    Controller Internal Stereo Microphone" / "Digital Microphone", output
    "Ryzen HD Audio Controller Speaker") and a real `carma create` project
    ("/tmp/carma-real") carries them. The count-off clicks came out of the
    speaker, a notes-only take merged two notes at `position.beats` 4.0
    (gates 26584 / 26475 frames), `send play` rendered `{"lines":2}`
    through the `carma synth` process, and `send record --track <audio>`
    captured 49408 frames from the real mic with its clip appended at
    `position.audio` 564480000. An earlier attempt on 2026-12-17 (headless)
    failed every real stream at sink creation with `pipewire: Creation
    failed`; on the interactive desktop session the same flow ran clean
    with no PipeWire errors — the earlier failure did not reproduce (the
    headless/SSH context had no audible audio graph). Variant B uses the
    laptop's onboard devices; the Scarlett is not needed.

Status: PASS for the headless flow A–G and for Variant B on the laptop's
        onboard audio (both recorded 2026-12-17). Results recorded in the
        feature progress.
```