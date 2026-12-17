# Manual hardware test — loops and track playback on the real Scarlett Solo

This is a manual (human-in-the-loop) verification of the playback path against
the Focusrite Scarlett Solo USB interface on this machine: a project whose
loop was imported with `carma import` (so the media copy is 48 kHz / 24-bit)
plays back through the Scarlett headphones with no audible seam where the loop
wraps, the 44.1 kHz fixture survives as the import input, a second `send play`
starts instantly (no conversion pass — `carma import` already did it), a
record take hears the loop and the metronome click together while the take WAV
holds only the guitar, and `send stop` returns the daemon to idle. This is the
acceptance evidence fake-mode tests cannot produce.

Performed by a human, not CI. All `carma` commands run from inside
`target/release` (the built binary) and are written as `./carma`; the daemon
itself runs in its own terminal while `send`/`status` commands run from
another one.

The loop fixture is the deterministic 4-second drum pattern committed at
`docs/tests/fixtures/drums44.wav` (44.1 kHz / 16-bit / mono, kick–snare–hat
with a distinct hit near the loop end), so any missed seam is clearly audible:
a wrong wrap, a dropped or doubled frame, or a resampling glitch breaks the
groove at the boundary.

## Prerequisites

- Built binary: from the repo root, `cargo build --release` produces
  `target/release/carma`.
- The loop fixture exists at `<repo>/docs/tests/fixtures/drums44.wav`.
- Instrument plugged into the Scarlett's Instrument/Line jack
  (`Input 2 Inst/Line`), instrument level high enough to register but not clip.
- Headphones plugged into the Scarlett's rear/output jack
  (`Headphones / Line 1-2`). This is where the loop, the click and the
  recorded result are heard.
- PipeWire is running (the default on this machine).

## Step 0 — confirm the interfaces are visible

From `target/release`:

```sh
./carma devices
```

Find these two in the JSON list:

- input `Scarlett Solo (3rd Gen.) Input 2 Inst/Line`
- output `Scarlett Solo (3rd Gen.) Headphones / Line 1-2`

If either is missing, stop: that interface is not exposed to PipeWire and
routing to it will fail.

## Step 1 — scaffold a fresh project and import the loop

Port ids are project-local and generated at `carma create`, so read them from
the project with `config get` rather than hard-coding them.

```sh
./carma create ~/carma-playback-verify "Loop Playback"
./carma import ~/Projects/carma/docs/tests/fixtures/drums44.wav -c ~/carma-playback-verify/loop_playback/project.json
```

Expected:

```text
imported media/drums44.wav (converted: 44100 Hz -> 48000 Hz, 24-bit)
```

The path printed is relative to the project folder: the media copy lives at
`~/carma-playback-verify/loop_playback/media/drums44.wav`.

Spot-check the conversion result on disk, from the project's `media/`:

```sh
ffprobe -v error -show_entries stream=sample_rate,bits_per_sample,channels \
  -of compact media/drums44.wav
```

Expected: `sample_rate=48000`, `bits_per_sample=24`. The 44.1 kHz original
still exists, untouched, at `~/Projects/carma/docs/tests/fixtures/drums44.wav`:

```sh
ffprobe -v error -show_entries stream=sample_rate,bits_per_sample \
  -of compact ~/Projects/carma/docs/tests/fixtures/drums44.wav
```

Expected: `sample_rate=44100`, `bits_per_sample=16`. The project's `sources[]`
gains one entry for the converted file:

```sh
./carma config get sources -c ~/carma-playback-verify/loop_playback/project.json
```

Expected: one object with `id: "drums44"` (the committed fixture's file
stem, slugified), `path: "media/drums44.wav"`, `sample_rate: 48000`,
`frames: 192000` (4 s × 48000 Hz). The imported id is deterministic for
this fixture — use `drums44` verbatim in Step 2's `create audio-track
--source` (a typo here fails before anything is written with `no source
with id …`). Also read the output port ids from the same `config get`
output (`ports.outputs` carries the device ids; the audio track wires to
the first bus, the Master, so no bus id needs copying).

## Step 2 — wire the loop project: bus route, track and loop region

The Scarlett headphones entry sits in the `ports.outputs` array from Step 1.
The scaffold points the Master bus at the first discovered output (usually the
onboard speaker), so route it to the headphones:

```sh
./carma config set 'buses[0].channel.output.port' <headphone_output_id> -c ~/carma-playback-verify/loop_playback/project.json
```

The loop is one clip on one track, spanning the whole imported file, and the
`playback.loops` region wraps that span `"forever"`. `carma create
audio-track --source drums44` appends the audio track in one authoring
command: its single clip sits at `position.audio` 0 and spans the whole
source — `length.audio` is the imported loop's full frame count in ticks on
the project's timebase (`frames × 5880`, since `ticks_per_second /
sample_rate = 282240000 / 48000`), i.e. `192000 × 5880 = 1_128_960_000` —
wired to the first bus (the Master). The loop region is one JSON value:

```sh
./carma create audio-track --source drums44 -c ~/carma-playback-verify/loop_playback/project.json
./carma config set 'playback.loops[0]' '{"id":"loop-1","start":{"audio":0},"end":{"audio":1128960000},"repeat_count":"forever","enabled":true}' -c ~/carma-playback-verify/loop_playback/project.json
```

Double-check the wiring:

```sh
./carma config get tracks -c ~/carma-playback-verify/loop_playback/project.json
./carma config get playback -c ~/carma-playback-verify/loop_playback/project.json
```

Expected:

- `tracks[0].clips[0]` has `content.source` = `drums44`, `position: {audio:
  0}` and `length: {audio: 1128960000}` (the whole 4 s loop); the track's
  `channel.output.bus` names the Master bus.
- `playback.loops[0]` runs `{audio: 0}` to `{audio: 1128960000}` with
  `repeat_count: "forever"`, `enabled: true`.

The take-mix check in Step 7 also needs the metronome on and routed to the
same headphones (planning refuses a take whose clip and click routes differ):

```sh
./carma config set metronome.enabled true -c ~/carma-playback-verify/loop_playback/project.json
./carma config set 'metronome.output.port' <headphone_output_id> -c ~/carma-playback-verify/loop_playback/project.json
```

## Step 3 — run the daemon and confirm it reports idle

Start the daemon in its own terminal A (it runs until Ctrl-C). From the repo's
`target/release`, pointed at the project:

```sh
./carma daemon -c ~/carma-playback-verify/loop_playback/project.json
```

From terminal B (in `target/release`), the project's status snapshot:

```sh
./carma status -c ~/carma-playback-verify/loop_playback/project.json
```

Expected:

```json
{"state":"idle","position":0,"take":null}
```

## Step 4 — `send play`: seamless loop wrap, live position cycling

Start the playback session:

```sh
./carma send play -c ~/carma-playback-verify/loop_playback/project.json
```

Expected:

```json
{"lines": 1}
```

The 4-second drum loop plays through the Scarlett headphones and wraps
continuously. Listen for ≈ 3 minutes (the loop wraps ≈ 45 times). Expected,
every lap: the groove restarts at beat one with **no seam click, no gap, no
doubled or dropped frame** at the wrap — the hit near the loop end lands back
on top of beat one of the next lap exactly on the grid. A seam error would
sound as a click or a hiccup at each boundary.

Sample the live position a few times while it plays:

```sh
./carma send status -c ~/carma-playback-verify/loop_playback/project.json
```

Expected: `{"state":"playing","position":<value>, "take":null}` with
`position` cycling inside the loop span `0..=192000` frames as the section
wraps — the loop region reports its cycling position, not a growing counter,
exactly like ticket 03 specifies.

## Step 5 — repeated `send play` starts instantly

Stop and start the session twice in a row:

```sh
./carma send stop -c ~/carma-playback-verify/loop_playback/project.json
./carma send play -c ~/carma-playback-verify/loop_playback/project.json
./carma send stop -c ~/carma-playback-verify/loop_playback/project.json
./carma send play -c ~/carma-playback-verify/loop_playback/project.json
```

Expected: `send stop` answers with the session position and the second `send
play` (and every repeat) starts the loop **immediately** — no conversion or
resample pass at session start, because `carma import` already produced the
48 kHz media in Step 1. There is no audible gap between the command and the
first drum hit, and no startup stutter.

## Step 6 — a measured take: count-off clicks, then loop + click together

Start a wall-clock timer for N = 5 seconds, then start the take, selecting
the Scarlett Inst/Line input with `-p` (the project may list other inputs
first). `-p`'s value is the input id from Step 1's `config get ports` output:

```sh
./carma send record -p "<inst_line_input_id>" -c ~/carma-playback-verify/loop_playback/project.json
```

Expected:

- The one-bar count-off plays 120 bpm clicks through the headphones first; the
  take (and position counting) starts when the count-off completes.
- The clip does **not** sound during the count-off. The loop's first frame
  lands exactly on the take's first recorded beat — dead on the click's
  first recorded downbeat — when the count-off ends.
- The bed **keeps looping** through the whole take: the imported loop wraps
  at the `playback.loops` region exactly like a `send play` session, so it
  keeps playing bar-over-bar under the guitar instead of stopping after one
  4-second pass. The click rides the same loop grid, staying time-tight with
  the loop's first beat. Loop groove + click together, both on the Scarlett
  output.
- The session position (status) still grows ≈ 48000 frames/s during the take
  (capture is linear even though the audible bed loops), so Step 6's position
  check is unchanged.

Sample the live position once during the take:

```sh
./carma send status -c ~/carma-playback-verify/loop_playback/project.json
```

Expected: `{"state":"recording","position":<≈ 48000·elapsed>, "take":{...}}`
with `position` growing by ≈ 48000 frames per second.

At the 5-second mark, stop the take:

```sh
./carma send stop -c ~/carma-playback-verify/loop_playback/project.json
```

Expected: `{"written_frames": <n>}` with `n ≈ 240000` (5 s × 48000 Hz;
accept the milliseconds of human Ctrl-time), written to
`~/carma-playback-verify/loop_playback/media/take_<timestamp>.wav`.

## Step 7 — the take WAV is the guitar only, no loop, no click

1. Check the file is sample-accurate:

   ```sh
   ffprobe -v error -show_entries format=duration \
     -of default=noprint_wrappers=1:nokey=1 \
     ~/carma-playback-verify/loop_playback/media/take_*.wav
   ```

   Expected: duration ≈ 5 s — the take starts after the count-off, so the
   pre-roll is not in the file.

2. Confirm the recorded channel carries real signal, not silence:

   ```sh
   ffmpeg -i ~/carma-playback-verify/loop_playback/media/take_*.wav -af astats -f null - 2>&1 \
     | grep -E "Channel:|Peak level|RMS level"
   ```

   Expected: the guitar lands on the recorded channel with a clearly audible
   `Peak level dB` matching what you played.

3. Play the WAV back through the headphones:

   ```sh
   ffplay ~/carma-playback-verify/loop_playback/media/take_*.wav
   ```

   Expected: the guitar take alone — **no metronome click and no loop**. The
   loop and click were only mixed into the monitor output during the take;
   the WAV captures the input only.

## Step 8 — return to idle cleanly

From terminal B:

```sh
./carma send stop -c ~/carma-playback-verify/loop_playback/project.json
./carma status -c ~/carma-playback-verify/loop_playback/project.json
```

Expected: `send stop` answers with the session position (or refuses `not
recording or playing`, which is also idle), and status shows

```json
{"state":"idle","position":0,"take":null}
```

Terminal A's daemon keeps serving requests with no error output. Ctrl-C in
terminal A exits it.

## Acceptance summary

Mark all passed:

- [ ] Both Scarlett interfaces visible via `./carma devices`.
- [ ] `carma import` converts the 44.1 kHz fixture: media copy is
      48 kHz / 24-bit at `media/drums44.wav`; the 44.1 kHz / 16-bit original
      still exists untouched at `docs/tests/fixtures/drums44.wav`; `sources[]`
      gains one 48 kHz entry (Step 1 confirmed on disk and in config).
- [ ] The loop project plays via `carma send play` → `{"lines": 1}`; the loop
      wraps for ≈ 3 minutes with **no seam click at the wrap**, and `send
      status` shows `state: playing` with `position` cycling inside
      `0..=192000` frames.
- [ ] `send play` twice (stop → play → stop → play): the second and every
      repeat start is instant — no conversion pass.
- [ ] `carma send record -p <inst_line_input_id>` plays the count-off clicks,
      then the imported loop and the click together through the headphones
      during the take (position advancing ≈ 48000 frames/s).
- [ ] 5 measured seconds → `carma send stop` writes `written_frames ≈ 240000`
      and a WAV in `media/` with duration ≈ 5 s (no pre-roll).
- [ ] The take WAV plays back guitar only — no click, no loop — with real
      level on the recorded channel.
- [ ] `carma send stop` + `carma status` return the daemon to
      `{"state":"idle","position":0,"take":null}` cleanly.

All boxes checked = ticket 04 accepted.
