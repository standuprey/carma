# Manual hardware test — transport states and `move` on the real Scarlett Solo

This is a manual (human-in-the-loop) verification of the transport behavior
built in the transport work to date — pause and play-as-resume for playback,
the count-off take state, and `send move` (a one-shot idle playhead and a live
playback jump) — against the Focusrite Scarlett Solo USB interface on this
machine. These are the acceptance cues fake-mode tests cannot produce: the
count-off clicks land audibly on a real performer, playback freezes and
resumes from the same spot, and a `move` mid-playback jumps audibly without a
restart.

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
- A short WAV to play back (a few seconds of a loop or a metronome-ish tick
  recorded earlier, or any `media/` clip). The `send play` checks reuse the
  project's clips, so the take/playback session produces sound.

## Step 0 — confirm the interfaces are visible

From `target/release`:

```sh
./carma devices
```

Find at least one output named for the Scarlett (e.g. `Scarlett Solo (3rd Gen.)
Headphones / Line 1-2`). If none is exposed, routing to it will fail; stop
here.

## Step 1 — scaffold a project with a playable clip and the metronome on

The count-off state only exists when the metronome is enabled with a positive
`count_off_bars` (the scaffold defaults to 1 bar), so this run sheet turns the
metronome on and registers one clip so the playback checks are audible, not
silent sessions.

```sh
./carma create ~/carma-transport "Transport"
```

Point the Master bus at the Scarlett headphone output (use the id from
`Step 0`) and register a clip:

```sh
./carma config set 'buses[0].channel.output.port' <scarlett-headphones-id> -c ~/carma-transport/transport/project.json
./carma config set metronome.enabled true -c ~/carma-transport/transport/project.json
./carma import <your-clip.wav> -c ~/carma-transport/transport/project.json
```

Then the imported clip's source id — the slugified input base name (e.g.
`drums.wav` → `drums`, confirm with `./carma config get 'sources[0].id'`) — is
`<source-id>`; add a track with one clip so `send play` has audible content:

```sh
./carma config set 'tracks[0].channel.output.bus' <master-bus-id> -c ~/carma-transport/transport/project.json
./carma config set 'tracks[0].clips[0]' '{"id":"clip-1","position":{"audio":0},"length":{"audio":<clip-ticks>},"content":{"type":"audio","source":"<source-id>","offset":0}}' -c ~/carma-transport/transport/project.json
```

Where `<master-bus-id>` is the Master bus id (printed by `./carma config get
'buses[0].id'`) and `<clip-ticks>` is the clip length in audio ticks
(48 kHz sample clock: 1 second = 48000 ticks, so 2 seconds = 96000). Optional
but handy: enable a `playback.loops`
section so an idle `move 1.1` on a long clip is obvious, or just make the clip
a few seconds long and repeat `send play` as needed.

## Step 2 — start the daemon

From `target/release`, terminal A starts the daemon:

```sh
./carma daemon -c ~/carma-transport/transport/project.json
```

All subsequent checks run from terminal B.

## Check A — pause during playback, and play-as-resume

From terminal B:

```sh
./carma send play -c ~/carma-transport/transport/project.json
./carma send status -c ~/carma-transport/transport/project.json
```

1. Expected: the clip sounds; `status` reports `{"state":"playing", "take":
   null}` with a growing `position`. The `state` event (`subscribe`) announces
   `playing`.
2. While it plays:

   ```sh
   ./carma send pause -c ~/carma-transport/transport/project.json
   ```

   Expected: **audio stops**; `status` reports `{"state":"paused", ...}` and the
   `position` freezes (stops growing).
3. Resume from the same spot:

   ```sh
   ./carma send play -c ~/carma-transport/transport/project.json
   ```

   Expected: **audio resumes** from the exact frozen position (no restart from
   bar 1), and `status` goes back to `"playing"` with `position` continuing from
   where it paused.

Record pass/fail: audio stops cleanly on pause, resumes at the same spot on
play, states `playing`/`paused` as above.

## Check B — `move` while idle sets the next play start

From terminal B, with no session running (idle):

```sh
./carma send move 3.1 -c ~/carma-transport/transport/project.json
./carma send status -c ~/carma-transport/transport/project.json
./carma send play -c ~/carma-transport/transport/project.json
```

1. Expected: `move` succeeds (`{"position":<frame>}`); `status` still reports
   `{"state":"idle", ...}` (the playhead is stored, not started).
2. On `send play`: the clip starts from the downbeat of **bar 3** (audibly a
   jump into the clip, not from its start); `state` becomes `playing`.

Record pass/fail: an idle `move` does not start playback and the next play
begins at the moved position.

## Check C — `move` mid-playback jumps the live session

From terminal B, start playback, let it play for a moment, then jump:

```sh
./carma send play -c ~/carma-transport/transport/project.json
sleep 2
./carma send move 1.1 -c ~/carma-transport/transport/project.json
```

Expected: the live session **jumps audibly to the downbeat of bar 1** and keeps
playing from there (no gap/restart, no stop); `status` stays `"playing"` with
`position` reset back toward the start.

Record pass/fail: an in-playback `move` jumps to the target bar in place and
keeps playing.

## Check D — count-off → recording state, and `stop` aborts inside it

The count-off pre-roll is short at the scaffold default of 1 bar, so you need
to act fast. Two worked approaches:

### D1 — `record` then `stop` (abort path)

From terminal B:

```sh
./carma send record -c ~/carma-transport/transport/project.json
./carma send status -c ~/carma-transport/transport/project.json   # immediately
```

Immediately after `record`, while the 1-bar pre-roll is still clicking:

- Expected: you hear the count-off clicks; `status` reports
  `{"state":"count-off", "take":{...}}`. The `state` event announces
  `count-off`, then `recording` once capture starts.

To abort inside the pre-roll, `stop` fast:

```sh
./carma send stop -c ~/carma-transport/transport/project.json
```

Expected: the take is aborted **without writing a take file**, `status` reports
`{"state":"idle", "take":null}`, and no `media/take_*.wav` appears in the
project folder.

### D2 — reaching `recording`, then a clean `stop`

Let the count-off run past its 1 bar:

```sh
./carma send record -c ~/carma-transport/transport/project.json
./carma send status -c ~/carma-transport/transport/project.json
```

After the clicks end: `status` reports `{"state":"recording", "take":{...}}`
and the `state` event crosses `count-off` → `recording` once. Wait a few
seconds, capture something (play the guitar), then:

```sh
./carma send stop -c ~/carma-transport/transport/project.json
```

Expected: the take finalizes; `status` returns to `{"state":"idle"}` and a
`media/take_*.wav` now exists with your captured audio.

### D3 — reliable way to hit the window (documented method)

Because the pre-roll is short, use a **pause/resume loop** or a **record →
immediately record** to catch the window deliberately:

- **Pause/resume loop:** enable a long `count_off_bars` (e.g.
  `./carma config set metronome.count_off_bars 4`) for the first run so the
  clicks last four bars — you have time to confirm the `count-off` state and
  the `count-off` → `recording` transition, then set it back to 1 for the
  realistic 1-bar dance.
- **Record → immediately record (restart path):** a second `record` issued
  while a take still sits inside its count-off pre-roll restarts the take — it
  aborts the pending take (no WAV) and begins the count-off again from frame
  0. Exercise it as:

  ```sh
  ./carma send record -c ~/carma-transport/transport/project.json   # count-off starts
  ./carma send record -c ~/carma-transport/transport/project.json   # quickly, still in pre-roll
  ```

  Expected: the first take is discarded (no take file), the clicks restart from
  the downbeat, `status` shows `count-off` again, and the eventual `stop`
  finalizes only the second take.

Record pass/fail for D1 (abort leaves no WAV), D2 (count-off → recording →
idle), and D3 (the restart path and the pause/resume-loop method for hitting
the window).

## Check E — `move` is refused while recording

From terminal B, during a take (start one and let it reach `recording`, or use
the D3 window):

```sh
./carma send record -c ~/carma-transport/transport/project.json
./carma send move 1.1 -c ~/carma-transport/transport/project.json
```

Expected: `move` is refused with an error (`cannot move while recording`) both
while capturing and when still in the count-off pre-roll; the take keeps
running and `status` stays `recording`/`count-off`.

Record pass/fail: `move` is rejected during a take without disturbing it.

## Acceptance notes

- Check A proves pause freezes the live session and play-as-resume continues
  from the frozen position (the transport's resume path). Check B proves an
  idle `move` is a one-shot playhead; Check C proves an in-playback `move`
  jumps in place. Check D proves the count-off state exists, that `stop` inside
  it leaves no take, and that a repeated `record` restarts the pre-roll. Check E
  guards the recording-held position.
- The live-apply / routing behavior (tempo/meter rebase, track/loop re-plan,
  route sink swap) is out of scope here — the existing live-apply run sheet
  covers it.
- Any incorrect behavior to look for: pause not stopping the audio, play
  restarting from bar 1 instead of resuming, an idle `move` starting playback,
  an in-playback `move` restarting instead of jumping, `stop` inside count-off
  leaving a take file, or a `record` during count-off finalizing instead of
  restarting.

## Result

Enter the pass/fail (and any notes) for each check — A, B, C, D1/D2/D3, E —
below, then record the outcome in the feature progress.

```text
Check A (pause / play-as-resume):   PASS / FAIL — notes:
Check B (idle move starts next play): PASS / FAIL — notes:
Check C (move mid-playback jumps):   PASS / FAIL — notes:
Check D1 (stop inside count-off):    PASS / FAIL — notes:
Check D2 (count-off → recording):    PASS / FAIL — notes:
Check D3 (restart path):             PASS / FAIL — notes:
Check E (move refused while recording): PASS / FAIL — notes:
```