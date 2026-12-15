# Manual hardware test — automation capture and curve playback on the real Scarlett Solo

This is a manual (human-in-the-loop) verification of the automation feature
against the Focusrite Scarlett Solo USB interface on this machine: `send autom`
moves during a real recording take land in the monitor mix immediately and
the take WAV stays input-only; stopping the take merges the performed curve
into `project.json`; and a fresh playback pass renders the merged curve
audibly. Ticket 03's capture paths are covered too — an unarmed playback pass
auditions moves and discards them, an armed pass (`--arm-automation`) merges
them, and a mid-take `config set' tempo change re-grids the capture so
performed points stay on the old grid while new moves convert on the new one.
These are the acceptance cues the fake-device and offline-render tests cannot
produce: a performer hears their moves while playing, the merge survives a
real stop, and the curve comes back out of the speakers.

Performed by a human, not CI. All `carma` commands run from inside
`target/release` (the built binary) and are written as `./carma`; the daemon
itself runs in its own terminal while `send`/`config` commands run from
another.

## Prerequisites

- Built binary: from the repo root, `cargo build --release` produces
  `target/release/carma`.
- Guitar (or another instrument) plugged into the Scarlett's
  `Input 2 Inst/Line` jack, level high enough to register but not clip.
- Headphones plugged into the Scarlett's rear/output jack
  (`Headphones / Line 1-2`).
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

## Step 1 — scaffold a project, route it, add a track

Port ids are project-local and generated at `carma create`, so read them from
the generated file rather than hard-coding them.

```sh
./carma create ~/carma-automation "Automation"
cd ~/carma-automation/automation
cat project.json
```

In `project.json`, find and note:

- `<inst-id>`: the `id` of the input named
  `Scarlett Solo (3rd Gen.) Input 2 Inst/Line`;
- `<hp-id>`: the `id` of the output named
  `Scarlett Solo (3rd Gen.) Headphones / Line 1-2`;
- `<master-id>`: the `id` of the single `buses[0]` entry ("Master").

The Master bus and the metronome default to the *first* output (usually the
onboard speaker), so re-route both to the headphones. Then add a track
(`trk-1`) wired to the Master bus; an `autom` target must name a real track
or bus in the document, and the take's monitor bed and the playback plan both
need this track so the moves are audible. All commands run from inside the
project directory (the `project.json` here), so no `-c` is needed.

```sh
./carma config set 'buses[0].channel.output.port' "<hp-id>"
./carma config set metronome.enabled true
./carma config set 'metronome.output.port' "<hp-id>"
./carma config set 'tracks[0]' '{"id":"trk-1","channel":{"output":{"bus":"<master-id>"}},"clips":[]}'
```

Double-check the route (metronome clicks must come out of the headphones):

```sh
./carma config get metronome
./carma config get 'tracks[0].id'
```

Expected: `metronome.enabled` is `true`, `output.port` is `<hp-id>`, and the
track id is `trk-1`.

## Step 2 — start the daemon

From `target/release`, terminal A starts the daemon:

```sh
./carma daemon
```

All subsequent checks run from terminal B, from inside the same project
directory.

## Check A — recording take: moves land in the monitor, the WAV stays input-only, stop merges

From terminal B, start a take on the instrument input:

```sh
./carma send record -p "<inst-id>"
./carma send status
```

The 1-bar count-off clicks on the headphones first; `status` reports
`{"state":"count-off", "take":{...}}`, then `{"state":"recording", ...}` once
capture starts. `send autom` is refused while still in the count-off — the
take has not started capturing:

```sh
./carma send autom tracks.trk-1.gain 0.5
```

Expected: `err: no recording take` while `status` is still `count-off`.

Once `status` reports `recording`, play the guitar and issue gain and pan
moves on distinct beats (the clicks mark the beats):

```sh
./carma send autom tracks.trk-1.gain 0.9
./carma send autom tracks.trk-1.gain 0.4
./carma send autom tracks.trk-1.gain 0.9     # a few beats after the 0.4
./carma send autom tracks.trk-1.pan 0.5
./carma send autom tracks.trk-1.pan -0.5
```

Each answers `{"target":"tracks.trk-1.gain","beat":<f64>,"value":<value>}`
with strictly ascending `beat` values.

Expected observable results:

- Every move is heard immediately in the headphones monitor: gain steps the
  level up and down (0.9 loud → 0.4 quiet), pan throws the mono instrument
  across the stereo field. The change lands within one quantum — no audible
  lag behind your hand.
- The click keeps clicking; the take keeps recording normally.
- A malformed or unknown target is refused without disturbing the take:

  ```sh
  ./carma send autom tracks.no-such-track.gain 0.5
  ```

  Expected: `err` naming the unknown `automation target`, the take keeps
  running.

Stop the take:

```sh
./carma send stop
./carma config get automation
```

Expected:

- The take finalizes as before: `media/take_*.wav` exists (`sources[0]` was
  appended with the take's stem, `sample_rate` 48000, `channels` 2 — read it
  back with `./carma config get sources`).
- `automation.tracks.trk-1.gain` now exists with the performed points in
  ascending `at.beats` order: the **first** point carries `"intp":"hold"`
  (it steps in from the static value), every later point `"intp":"linear"`
  (they glide between moves); the two consecutive `0.9` moves collapsed into
  one point, and `automation.tracks.trk-1.pan` holds the two pan moves.
- `send autom` while idle is refused:

  ```sh
  ./carma send autom tracks.trk-1.gain 0.9
  ```

  Expected: `err: no recording take`.

The WAV stays input-only — the envelopes went to the monitor and the
document, never into the file:

```sh
ffmpeg -i media/take_*.wav -af astats -f null - 2>&1 | grep -E "Channel:|Peak level|RMS level"
```

Expected: Channel 1 (left) carries your instrument, Channel 2 stays silent,
and the levels are those of the played signal — no gain steps anywhere in the
file.

## Check B — replay the merged curve; an unarmed pass auditions and discards

Wire the take WAV as a clip on the track so playback has audible content.
Read the auto-appended source (its `id` is the slugified take stem) and the
clip length in audio ticks (1 second = 48000 ticks at the 48 kHz clock —
use the `written_frames` `send stop` returned):

```sh
./carma config get sources
./carma config set 'tracks[0].clips[0]' '{"id":"clip-1","position":{"audio":0},"length":{"audio":<take-frames>},"content":{"type":"audio","source":"<source-id>","offset":0}}'
```

Start an unarmed playback pass:

```sh
./carma send play
./carma send status
```

Expected:

1. The clip plays through the headphones following the merged curve from
   Check A: the level ducks where you played 0.4, the image pans where you
   panned, and the changes glide with no zipper clicks (the `linear`
   interpolation ramps across quantum windows; only the first `hold` point
   steps in once).
2. While it plays, audition a move — it is applied live within one quantum:

   ```sh
   ./carma send autom tracks.trk-1.gain 0.15
   ```

   Expected: the mix drops audibly, `status` stays `playing`.
3. Stop the unarmed session:

   ```sh
   ./carma send stop
   ./carma config get 'automation.tracks.trk-1.gain'
   ```

   Expected: the document is **unchanged** — the auditioned `0.15` was
   discarded, not stored.

Authoring is staged, never live: with a playback session running, a
`config set` on an automation key is acknowledged `staged` (applied only at
the next plan / `reload`) — unlike the `send autom` channel, which is the
one live path. Keep the session playing and edit the curve's first point,
then restore it:

```sh
./carma config set 'automation.tracks.trk-1.gain[0].value' 0.55
./carma config set 'automation.tracks.trk-1.gain[0].value' 0.9   # restore
```

Expected: both notifies answer `{"effect":"staged"}` and the running mix
**does not change** — the staged write never jumps live into the session.
Stop, then `send play` again: the fresh plan binds the document as written,
so the restored 0.9 curve sounds exactly as before.

## Check C — an armed pass captures and merges; `move` is refused while armed

An armed pass (`--arm-automation`) turns the playback session into a capture
pass: each move gathers into the episode, and stopping merges it into the
document exactly like a take finalize. There is no click during playback, so
count the moves against the clip.

```sh
./carma send play --arm-automation
./carma send autom tracks.trk-1.gain 0.75
./carma send autom tracks.trk-1.pan 0.2
./carma send autom tracks.trk-1.gain 0.5
./carma send move 1.1
```

Expected: `move` is refused (`cannot move while an armed pass captures
automation` — a backward jump would gather descending beats the stop merge
cannot order); the pass keeps running. Stop it:

```sh
./carma send stop
./carma config get 'automation.tracks.trk-1.gain'
./carma config get 'automation.tracks.trk-1.pan'
```

Expected: the armed moves merged into the existing curves — new points
replaced the old curve only over the span the pass actually performed
(in-span replacement), the doc points outside the span survive, and for each
changed curve one `config` event with `"effect":"staged"` was broadcast (seen
with a subscribed client). A fresh pass renders the combined history without
clicks:

```sh
./carma send play
```

Expected: the closed loop from Check A through Check C plays back as one
curve — the take's moves and the armed pass's moves both audible, still
zipper-free.

## Check D — pause/resume keeps the capture clock-aligned

During an armed pass the session clock is the capture clock: `pause` freezes
it, `play` resumes from the frozen position, and a move issued while paused is
timestamped at the frozen beat — the paused wall time is never counted. One
move while paused is enough (a second identical-beat move would crowd the same
beat).

```sh
./carma send play --arm-automation
./carma send autom tracks.trk-1.gain 0.8      # note this ack's beat b1
./carma send pause
./carma send status
```

Expected: `status` reports `{"state":"paused", ...}` and the `position` is
frozen (stops growing).

While paused, issue one move:

```sh
./carma send autom tracks.trk-1.gain 0.5
```

Expected: the ack echoes **the same frozen beat** `b1` (the clock did not
advance during the pause).

Resume from the same spot and keep performing:

```sh
./carma send play
./carma send autom tracks.trk-1.gain 0.9
./carma send stop
./carma config get 'automation.tracks.trk-1.gain'
```

Expected: beats stay strictly ascending and the post-resume points continue
from the frozen beat with no gap for the paused wall time — the curve's timing
matches what you actually performed around the pause.

## Check E — a mid-take tempo change splits the capture grid

A tempo change during a take re-grids the capture: `apply_tempo_meter`
rebases the live grid at the currently sounding beat (no doubled or skipped
beat), so points already performed keep the beats they were performed at on
the old grid while moves after the change convert against the new one. This
runs only on a take with the metronome enabled (playback has no click line
and never re-grids).

From terminal B, record again and wait for `recording`:

```sh
./carma send record -p "<inst-id>"
./carma send status
```

At 120 bpm a beat is 0.5 s. Shortly after `recording`, on a click, make one
move and note its beat:

```sh
./carma send autom tracks.trk-1.gain 0.6        # ack beat bA ≈ 1.0-2.0 on the 120 grid
```

Then, while the take is still recording, change the tempo to 90 bpm (a beat
is then 2/3 s):

```sh
./carma config set 'tempo[0].bpm' 90
```

Expected: the click re-grids from the change point — no click is doubled or
skipped at the transition — and the next `send autom` converts against the
new grid.

Wait about 2 wall-clock seconds after the change (at 90 bpm that is
≈ 3 beats, 1.5 beats per second — the old 120 bpm grid would have counted
≈ 4 over the same time), then move again:

```sh
./carma send autom tracks.trk-1.gain 0.9        # ack beat bB ≈ bA' + 3, not bA' + 4
```

Stop and read the merged curve:

```sh
./carma send stop
./carma config get 'automation.tracks.trk-1.gain'
```

Expected: the pre-change point keeps its performed beat on the old grid, the
post-change points sit on the new 90 bpm grid (their beats are spaced by 1.5
per wall-clock second from the change point, not 2.0), and the episode stayed
strictly ascending through the rebase — the merge wrote a valid, ordered
curve out of the two grids.

## Acceptance notes

- Check A proves the take monitor is a live control surface: moves land within
  one quantum, refusals are clean (count-off, idle, unknown targets), the WAV
  stays input-only, and the stop merge writes the performed breakpoints
  (first `hold`, later `linear`, identicals collapsed).
- Check B proves the document curve renders on hardware (zipper-free) and
  that an unarmed pass only auditions — its moves are discarded at stop —
  while `config set` on automation keys stays a staged authoring path.
- Check C proves the armed-pass capture and its in-span merge, and that
  `move` is refused while an armed pass captures.
- Check D proves the capture clock survives a pause/resume with no wall-clock
  jump; Check E proves a mid-take tempo change splits the capture grid at the
  rebase point without double-counting a beat or corrupting the episode order.
- Out of scope here: MIDI capture, curve editing UI, and any engine or
  protocol change — no production code changes are expected while running this
  sheet.

## Acceptance summary

Mark all passed:

- [ ] Both Scarlett interfaces visible via `./carma devices` (Step 0).
- [ ] Master bus and metronome routed to the headphones; track `trk-1` wired
      to the Master (Step 1).
- [ ] Check A: moves audible in the monitor within one quantum; refusals
      clean (count-off / idle / unknown target); WAV input-only (Channel 2
      silent, no gain steps); merge writes ascending `at.beats` with first
      `hold` then `linear`, identicals collapsed.
- [ ] Check B: merged curve plays back zipper-free; unarmed `send autom` is
      heard live but discarded at stop; automation `config set` answers
      `staged` and never jumps live into a running session.
- [ ] Check C: `--arm-automation` merges its moves at stop (in-span
      replacement); `send move` refused while armed; combined curve plays
      back cleanly.
- [ ] Check D: pause freezes position; a paused move acks the frozen beat;
      resume continues from there; merged beats stay strictly ascending.
- [ ] Check E: mid-take `tempo[0].bpm` 120 → 90 re-grids the click and the
      capture; pre-change points keep old-grid beats, post-change points
      convert on the new grid (1.5 beats/s past the change, not 2.0); merged
      curve is ordered and valid.

All boxes checked = ticket 04 accepted.

## Result

Enter pass/fail (and notes) for each check below, then record the outcome in
the feature progress.

```text
Check A (take monitor, refusals, input-only WAV, stop merge): PASS / FAIL — notes:
Check B (curve playback, unarmed discard, staged authoring): PASS / FAIL — notes:
Check C (armed pass capture + merge, move refused):         PASS / FAIL — notes:
Check D (pause/resume clock alignment):                     PASS / FAIL — notes:
Check E (mid-take tempo change grid split):                PASS / FAIL — notes:

Status: PENDING — not yet run on hardware. Reason: the human performer was
not at the machine during ticket 04 (automation feature hardware verification
is a human-in-the-loop run); the sheet is written and validated against the
headless tests. Run the steps above at the Scarlett and fill the entries in.
Any hardware bug found during the run becomes a follow-up ticket, not a
silent fix inside this one.
```
