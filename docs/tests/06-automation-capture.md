# Manual hardware test — automation capture and curve playback on the real Scarlett Solo

This is a manual (human-in-the-loop) verification of the automation feature
against the Focusrite Scarlett Solo USB interface on this machine. Takes never
capture automation: `send autom` during a recording take is refused (the WAV
stays input-only, and the performer monitors the instrument directly through
the Scarlett). All automation happens on playback passes — an unarmed
`send play` auditions moves and discards them at stop, an armed pass
(`--arm-automation`) gathers them and merges the performed curve into
`project.json`, and a fresh playback pass renders the merged curve audibly.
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
or bus in the document, and the playback plan needs this track so the moves
are audible (takes play no content on `trk-1` yet). All commands run from
inside the project directory (the `project.json` here), so no `-c` is needed.

```sh
./carma config set 'buses[0].channel.output.port' "<hp-id>"
./carma config set metronome.enabled true
./carma config set 'metronome.output.port' "<hp-id>"
./carma config set 'tracks[0]' '{"id":"trk-1","channel":{"output":{"bus":"<master-id>"}},"clips":[]}'
```

Double-check the route and the track (metronome clicks must come out of the
headphones, and the track must carry both its id and its output bus so a
later `send play` can resolve a route):

```sh
./carma config get metronome
./carma config get 'tracks[0]'
```

Expected: `metronome.enabled` is `true`, `output.port` is `<hp-id>`, and the
track reads back `{"id":"trk-1","channel":{"output":{"bus":"<master-id>"}},"clips":[]}`.
Set it with the **full object** above — a partial set (id but no
`channel.output.bus`, or only `clips`) leaves a clip-bearing track with no
output route, and `send play` then fails with
`engine start failed: track <unnamed> has clips but no output bus`.

## Step 2 — start the daemon

From `target/release`, terminal A starts the daemon:

```sh
./carma daemon
```

All subsequent checks run from terminal B, from inside the same project
directory.

## Check A — recording take: `send autom` is refused, the WAV stays input-only, stop merges nothing

From terminal B, start a take on the instrument input:

```sh
./carma send record -p "<inst-id>"
./carma send status
```

The 1-bar count-off clicks on the headphones first; `status` reports
`{"state":"count-off", "take":{...}}`, then `{"state":"recording", ...}` once
capture starts. Takes never capture automation, so `send autom` is refused
throughout the take — in the count-off and while recording:

```sh
./carma send autom tracks.trk-1.gain 0.5
```

Expected (both in `count-off` and in `recording`):
`err: take-time automation capture is not supported; use send play --arm-automation`.

- The click keeps clicking; the take keeps recording normally; the guitar is
  heard through the Scarlett's hardware direct monitor (the capture never
  enters the carma mix, so a `trk-1.gain` move — even if accepted — could
  affect nothing on an empty track mid-take). The refusal is the point of
  Check A: automation performs only on a playback pass.
- A misspelled or unknown target stays refused too — during a take the
  take-time refusal wins over any target, so the very same message returns
  (target validation is a playback-path concern):

  ```sh
  ./carma send autom tracks.no-such-track.gain 0.5
  ```

  Expected: `err: take-time automation capture is not supported; use send
  play --arm-automation`; the take keeps running.

Stop the take:

```sh
./carma send stop
./carma config get automation
```

Expected:

- The take finalizes as before: `media/take_*.wav` exists (`sources[0]` was
  appended with the take's stem, `sample_rate` 48000, `channels` 2 — read it
  back with `./carma config get sources`).
- The `automation` member is `null`/absent — the refused `send autom` wrote
  nothing.
- `send autom` while idle is refused:

  ```sh
  ./carma send autom tracks.trk-1.gain 0.9
  ```

  Expected: `err: no recording take`.

The WAV stays input-only — nothing carma processed entered the audio:

```sh
ffmpeg -i media/take_*.wav -af astats -f null - 2>&1 | grep -E "Channel:|Peak level|RMS level"
```

Expected: Channel 1 (left) carries your instrument, Channel 2 stays silent,
and the levels are those of the played signal — no gain steps anywhere in the
file.

## Check B — replay the merged curve; an unarmed pass auditions and discards

(This check needs the take WAV wired onto `trk-1` first, as below — the curve
only has a sound to move once the take is placed on the track.)

Wire the take WAV as a clip on the track so playback has audible content.
First confirm the track still has its id and output bus (the clip write below
touches `tracks[0]`, so a partial write can drop them):

```sh
./carma config get 'tracks[0]'
```

Expected: the track is `{"id":"trk-1","channel":{"output":{"bus":"<master-id>"}},"clips":[]}`.
If instead it shows no id and no bus (recognizable as `<unnamed>` when
`send play` fails: `engine start failed: track <unnamed> has clips but no
output bus`), repair it first with the full-object set from Step 1, then
proceed.

Read the auto-appended source (its `id` is the slugified take stem) and the
clip length in audio ticks. Audio ticks are on the project's own clock
(`ticks_per_second`, 282240000 in a fresh `carma create`), so for a 48 kHz
take the length is `written_frames` (from `send stop`) × (282240000 ÷ 48000)
= × 5880 ticks per frame — a 1979648-frame take is length 11640330240, not
the frame count itself. Substitute the computed `<take-ticks>` (= `written_frames
× 5880`), never the frame count, in `length.audio`:

```sh
./carma config get sources
./carma config set 'tracks[0].clips[0]' '{"id":"clip-1","position":{"audio":0},"length":{"audio":<take-ticks>},"content":{"type":"audio","source":"<source-id>","offset":0}}'
```

Start an unarmed playback pass:

```sh
./carma send play
./carma send status
```

Expected:

1. The clip plays through the headphones at the take's recorded level (Check A
   captured no automation, so the bed is static and zipper-free — the take's
   sound on the track is the starting point the later checks move).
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
document (an armed stop is the one sanctioned merge; takes never capture).
There is no click during playback, so count the moves against the clip.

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

Expected: the curve performed over the clip plays back as one pass — the
armed moves audible over the recorded take, still zipper-free.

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

## Check E — a mid-take tempo change keeps the take recording and still refuses `send autom`

A tempo change during a take re-grids the audible click line
(`apply_tempo_meter` rebases it at the currently sounding beat, so no click is
doubled or skipped — the same behaviour run sheet 04 verifies). Nothing about
automation re-grids: takes never capture, so a `send autom` *after* the
mid-take change is refused exactly like before it. This runs only on a take
with the metronome enabled (playback has no click line and never re-grids).

From terminal B, record again and wait for `recording`:

```sh
./carma send record -p "<inst-id>"
./carma send status
```

While the take is still recording, change the tempo to 90 bpm (a beat is then
2/3 s):

```sh
./carma config set 'tempo[0].bpm' 90
```

Expected: the click re-grids from the change point — no click is doubled or
skipped at the transition — and the take keeps recording normally.

Immediately after the change, a move is still refused (no capture grid to
split):

```sh
./carma send autom tracks.trk-1.gain 0.9
```

Expected: `err: take-time automation capture is not supported; use send play
--arm-automation`, the take keeps running.

Stop and finish:

```sh
./carma send stop
./carma config get automation
```

Expected: the take finalizes to a WAV and the `automation` member stays
`null`/absent — no curve was written.

## Acceptance notes

- Check A proves that takes never capture automation: `send autom` is refused
  throughout the take (count-off and recording), the refusals are clean
  (unknown targets too), the WAV stays input-only, and the stop merge writes
  nothing — no `automation` member appears.
- Check B proves the document curve renders on hardware (zipper-free) and
  that an unarmed pass only auditions — its moves are discarded at stop —
  while `config set` on automation keys stays a staged authoring path.
- Check C proves the armed-pass capture and its in-span merge, and that
  `move` is refused while an armed pass captures.
- Check D proves the capture clock survives a pause/resume with no wall-clock
  jump; Check E proves a mid-take tempo change re-grids the click line cleanly
  while the take still refuses `send autom` (no capture grid to split).
- Out of scope here: MIDI capture, curve editing UI, and any engine or
  protocol change — no production code changes are expected while running this
  sheet.

## Acceptance summary

Mark all passed:

- [ ] Both Scarlett interfaces visible via `./carma devices` (Step 0).
- [ ] Master bus and metronome routed to the headphones; track `trk-1` wired
      to the Master (Step 1).
- [ ] Check A: `send autom` refused throughout the take (count-off and
      recording, unknown target refused too); WAV input-only (Channel 2
      silent, no gain steps); stop merges nothing — `automation` stays
      absent.
- [ ] Check B: merged curve plays back zipper-free; unarmed `send autom` is
      heard live but discarded at stop; automation `config set` answers
      `staged` and never jumps live into a running session.
- [ ] Check C: `--arm-automation` merges its moves at stop (in-span
      replacement); `send move` refused while armed; combined curve plays
      back cleanly.
- [ ] Check D: pause freezes position; a paused move acks the frozen beat;
      resume continues from there; merged beats stay strictly ascending.
- [ ] Check E: mid-take `tempo[0].bpm` 120 → 90 re-grids the click line
      cleanly (no doubled/skipped click) while the take keeps recording; a
      `send autom` after the change is refused and nothing is written.

All boxes checked = ticket 04 accepted.

## Troubleshooting

The two setup errors most likely to be hit, what they mean, and the fix:

- `no track or bus with id trk-1` on `send autom`: the target names no
  real track or bus, because Step 1's `trk-1` was never added (or was
  overwritten). Only `send play` validates targets — re-add the track with
  the full Step 1 object. During a *take* any `send autom` — valid target or
  not — answers the take-time refusal instead.
- `engine start failed: track <unnamed> has clips but no output bus` on
  `send play`: the clip-bearing track lost its `channel.output.bus` (a
  partial `config set 'tracks[0]'` that carried clips but no bus). Repair by
  re-setting the full track object, then re-add the clip (`config get
  'tracks[0]'` should show `id: trk-1`, `channel.output.bus` set, before
  `send play`).
- No sound from the headphones: re-check Step 0 (both interfaces visible)
  and that the Master bus and metronome both carry `<hp-id>` from Step 1.
- Playback "reversed" from what you heard live: if a curve's first move lands
  well after beat 0, the stretch before it should stay at the channel static
  (the value that was sounding) — it is *not* flipped to the first captured
  value. A fresh `send play` binds the saved curve as written, so a project
  recorded before this behaviour only starts audible again after re-running
  the armed capture (Check C) or the daemon re-plans from the corrected
  merge. Genuine silence mid-clip (e.g. quiet at ~frame 1.5M) is the take
  WAV's own audio, not automation — the curve sustains its last value past the
  final move.

## Result

Enter pass/fail (and notes) for each check below, then record the outcome in
the feature progress.

```text
Check A (take refusals, input-only WAV, no stop merge):   PASS / FAIL — notes:
Check B (curve playback, unarmed discard, staged authoring): PASS / FAIL — notes:
Check C (armed pass capture + merge, move refused):         PASS / FAIL — notes:
Check D (pause/resume clock alignment):                     PASS / FAIL — notes:
Check E (mid-take tempo click re-grid, take still refuses): PASS / FAIL — notes:

Status: PENDING — not yet run on hardware. Reason: the human performer was
not at the machine during ticket 04 (automation feature hardware verification
is a human-in-the-loop run); the sheet is written and validated against the
headless tests. Run the steps above at the Scarlett and fill the entries in.
Any hardware bug found during the run becomes a follow-up ticket, not a
silent fix inside this one.
```
