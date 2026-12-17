# Manual hardware test — live document apply on the real Scarlett Solo

This is a manual (human-in-the-loop) verification of the live-apply behavior
built in the live-apply work to date (tempo/meter rebase, track/loop re-plan,
and the route sink swap) against the Focusrite Scarlett Solo USB interface
on this machine: a tempo change lands on the current beat mid-take (no doubled
or skipped click), and an output-route change mid-playback swaps the sink at a
quantum boundary with no audible glitch gap. These are the acceptance cues
fake-mode tests cannot produce: the engine drains in-flight quanta to the old
sink and the new port takes over cleanly.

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

Find at least one output named for the Scarlett (e.g. `Scarlett Solo (3rd Gen.)
Headphones / Line 1-2`). If none is exposed, routing to it will fail; stop
here.

## Step 1 — scaffold a project with two output routes

A live sink swap needs a second output route to swap *to*, so scaffold a
project and add a second `ports.outputs` entry (points to present/onboard
output if the machine has one, otherwise reuse the Scarlett headphones id for
both — the swap still exercises the code path, just between identical
devices).

```sh
./carma create ~/carma-live-apply "Live Apply"
./carma config set 'ports.outputs[1]' '{"id":"out-alt","name":"<a real output description/id>","direction":"output","hardware_channels":[1,2]}' -c ~/carma-live-apply/live_apply/project.json
./carma config get 'ports.outputs[0].id' -c ~/carma-live-apply/live_apply/project.json
```

Expected: two `ports.outputs` entries with distinct ids. Record the first id
(`out-main`) and the second id (`out-alt`).

## Step 2 — route the Master/metronome and create the target audio track

Point the Master bus and the metronome at the first (headphone) route and
create the empty audio track the take records into — the record-into-track
authoring (`send record --track <audio-id>`), whose stop turns the take's WAV
into one clip on this track, so both the take and the playback session produce
audio with no manual wiring:

```sh
./carma config set 'buses[0].channel.output.port' <out-main> -c ~/carma-live-apply/live_apply/project.json
./carma config set metronome.enabled true -c ~/carma-live-apply/live_apply/project.json
./carma config set 'metronome.output.port' <out-main> -c ~/carma-live-apply/live_apply/project.json
./carma create audio-track -c ~/carma-live-apply/live_apply/project.json
```

Note `<audio-id>`: the track id `create audio-track` prints (wired to the
first bus, the Master — currently `<out-main>`).

## Step 3 — tempo change mid-take: clicks land on the current beat

From `target/release`, terminal A starts the daemon:

```sh
./carma daemon -c ~/carma-live-apply/live_apply/project.json
```

From terminal B, record the take onto the track (the audio take needs no
`-p`: it captures the first input port):

```sh
./carma send record --track <audio-id> -c ~/carma-live-apply/live_apply/project.json
```

Wait for the count-off to end (the take is recording) and then, while it is
recording, change the tempo:

```sh
# in terminal B, in a separate command
./carma config set 'tempo[0].bpm' 96 -c ~/carma-live-apply/live_apply/project.json
```

Expected: the click re-grids from the change point — the very next beat lands
*on* a beat of the new 96 bpm grid, and no click is doubled or skipped at the
transition (no speed-up in the middle of a beat). The captured guitar audio is
unaffected; the change only re-times the click you hear.

Stop the take and confirm it finalizes:

```sh
./carma send stop -c ~/carma-live-apply/live_apply/project.json
```

Expected: the take finalizes (`written_frames` > 0) and, because it recorded
into `--track <audio-id>`, the stop registered the WAV as a `sources[]` entry
and appended one clip to the track at the take-start position (the count-off
end in ticks — the scaffold counts off 1 bar, so `position.audio` =
564480000 = 96000 pre-roll frames × 5880). No manual wiring is needed; a take
without `--track` places no clip (run sheet 07 Check G).

## Step 4 — route change mid-playback: no glitch, audio on the new port

From terminal B, start a playback session (it now carries the take's clip
from Step 3):

```sh
./carma send play -c ~/carma-live-apply/live_apply/project.json
```

Let it play a few seconds, then, while it plays, re-route the Master bus to the
second port:

```sh
./carma config set 'buses[0].channel.output.port' <out-alt> -c ~/carma-live-apply/live_apply/project.json
```

Expected: the change takes effect at a quantum boundary with **no gap and no
crackle** — the clip keeps playing seamlessly and any audio that reaches the
second port (e.g. an onboard speaker if `out-alt` points there) starts at the
swap in step with the content on headphones. A separate `carma send stop`
still lands cleanly:

```sh
./carma send stop -c ~/carma-live-apply/live_apply/project.json
```

Note: the take's capture input is unaffected by any of this — it was chosen by
the `send record` that started it and never changes mid-take from `config set`.

## Step 5 — the record-into-track stop already wrote the playable track

A take-finalize is the one sanctioned daemon write-back to `project.json`:
when the take ends cleanly with `written_frames > 0`, the daemon registers one
`sources[]` entry referencing the WAV (id slugified from the take file stem,
`sample_rate` 48000, `channels` 2, `frames` = `written_frames`) and — for a
take recorded with `--track <audio-id>` — appends its clip in the same
project-lock critical section, broadcasting both as `config` events with
`staged` effect. A take written outside `media/` (an `-o` override) registers
nothing. So after Step 3's stop the track already exists and plays; read the
auto-written document back and confirm:

```sh
./carma config get sources -c ~/carma-live-apply/live_apply/project.json
./carma config get 'tracks[0]' -c ~/carma-live-apply/live_apply/project.json
```

Expected: one `sources[]` entry with `id` `take_<timestamp>` (the slugified
stem), `path` `media/take_<timestamp>.wav`, `sample_rate` 48000, `channels` 2,
`frames` = the `written_frames` value `send stop` returned in Step 3; the
track gained one clip whose `content.source` names that auto-created id, whose
`length.audio` equals `written_frames × 5880` (the `ticks_per_second /
sample_rate` factor `282240000 / 48000`, the same factor doc 03 uses) and
whose `position.audio` is the take-start position (564480000 with the
scaffold's 1-bar count-off).

Play the recorded take back as a plain clip:

```sh
./carma send play -c ~/carma-live-apply/live_apply/project.json
./carma send stop -c ~/carma-live-apply/live_apply/project.json
```

Expected: `send play` plays the recorded guitar take back through the current
Master bus route (whatever `out-main`/`out-alt` it points at), proof that a
live take becomes a reusable track with no restart of the daemon.

## Acceptance notes

- Step 3 confirms the tempo rebase lands on the current beat; Step 4 confirms
  the drain-then-swap route change (the track/loop re-plan is audible as the
  removed-clip/gain boundaries in the same engine, covered by the fake suite).
- Any incorrect behavior to look for: an audible pause at the tempo change, a
  doubled/skipped click, a silence gap or crackle at the route swap, or the
  session restarting (a stop/start would restart position — the swap must not).