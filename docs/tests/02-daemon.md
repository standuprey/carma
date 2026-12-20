# Manual hardware test — real Scarlett Solo through the carma daemon

This is a manual (human-in-the-loop) verification of the daemon path against
the Focusrite Scarlett Solo USB interface on this machine: the daemon serves
record/stop/status over its control socket, a take started via
`carma send record` captures the guitar input with the count-off click
audible on the Scarlett headphones, `carma status` shows the position
advancing live, and `carma send stop` finalizes a clean instrument WAV into
the project's `media/` directory. This is the acceptance evidence fake-mode
tests cannot produce.

Performed by a human, not CI. All `carma` commands run from inside
`target/release` (the built binary) and are written as `carma`; the daemon
itself runs in its own terminal while `send`/`status` commands run from
another one.

## Prerequisites

- Built binary: from the repo root, `cargo build --release` produces
  `target/release/carma`.
- Instrument plugged into the Scarlett's Instrument/Line jack
  (`Input 2 Inst/Line`), instrument level high enough to register but not clip.
- Headphones plugged into the Scarlett's rear/output jack
  (`Headphones / Line 1-2`). This is where the click and the recorded result
  are heard.
- PipeWire is running (the default on this machine).

## Step 0 — confirm the interfaces are visible

From `target/release`:

```sh
carma devices
```

Find these two in the JSON list:

- input `Scarlett Solo (3rd Gen.) Input 2 Inst/Line`
- output `Scarlett Solo (3rd Gen.) Headphones / Line 1-2`

If either is missing, stop: that interface is not exposed to PipeWire and
routing to it will fail.

## Step 1 — scaffold a fresh project and read the input ids

Port ids are project-local and generated at `carma create`, so read them from
the project with `config get` rather than hard-coding them.

```sh
carma create "Daemon Check"
carma config get ports.inputs --config ~/.carma/projects/daemon_check/project.json
```

A fresh create lists every discovered input (the onboard microphones come
before the Scarlett on this machine). The daemon records `ports.inputs[0]` by
default, but `carma send record -p <id>` overrides the input, so no reorder is
needed. Find the entry whose `name` is `Scarlett Solo (3rd Gen.) Input 2
Inst/Line` in the output above and copy its `id` — that is `-p`'s value later.

## Step 2 — enable and route the metronome, set the tempo

The Scarlett headphones entry sits in the same `carma config get ports` output
from Step 1: find the output whose `name` is
`Scarlett Solo (3rd Gen.) Headphones / Line 1-2` and copy its `id`. The
default `metronome.output.port` points at the first discovered output (usually
the onboard speaker), so route it to the headphones. From `target/release`,
using the absolute project file:

```sh
carma config set metronome.enabled true --config ~/.carma/projects/daemon_check/project.json
carma config set metronome.output.port <headphone_output_id> --config ~/.carma/projects/daemon_check/project.json
carma config set 'tempo[0].bpm' 120.0 --config ~/.carma/projects/daemon_check/project.json
```

`config set` takes JSON when the value parses and a bare string otherwise, so
the hex id needs no quotes (a value with spaces still uses JSON quoting,
`"…"`). The `'tempo[0].bpm'` path is single-quoted because zsh treats the
brackets as a filename glob; skipping the set is fine since `carma create`
already scaffolds 120 bpm.

Double-check the route:

```sh
carma config get metronome --config ~/.carma/projects/daemon_check/project.json
```

Expected: `enabled` is `true` and `output.port` is the headphones id from
Step 1. The default one-bar count-off pre-roll is already configured
(`metronome.count_off_bars: 1`).

## Step 3 — run the daemon and confirm it reports idle

Start the daemon in its own terminal A (it runs until Ctrl-C). From the repo's
`target/release`, pointed at the project:

```sh
carma daemon -c ~/.carma/projects/daemon_check/project.json
```

From terminal B (in `target/release`), the project's status snapshot:

```sh
carma status -c ~/.carma/projects/daemon_check/project.json
```

Expected:

```json
{"state":"idle","position":0,"take":null}
```

The control socket lives at `$XDG_RUNTIME_DIR/carma/daemon_check.sock`
(`/tmp/carma/...` without XDG_RUNTIME_DIR); the fail-fast messages in Step 6
show its full path.

## Step 4 — a measured take: count-off clicks, then position advancing live

Start a wall-clock timer for N = 5 seconds, then start the take, selecting
the Scarlett Inst/Line input with `-p` (the project may list other inputs
first):

```sh
carma send record -p "<inst_line_input_id>" -c ~/.carma/projects/daemon_check/project.json
```

Expected:

- The one-bar count-off plays 120 bpm clicks through the headphones first;
  the take (and position counting) starts when the count-off completes.
- Playing starts after the count-off. Sample the live position a few times:

  ```sh
  carma send status -c ~/.carma/projects/daemon_check/project.json
  ```

  Expected, a few seconds apart: `"state":"recording"` with `"position"`
  growing by ≈ 48000 frames per second (48000 Hz), and `"take"` naming the
  `media/` destination. `carma status` shows the same snapshot.

At the 5-second mark, stop the take:

```sh
carma send stop -c ~/.carma/projects/daemon_check/project.json
```

Expected: `{"written_frames": <n>}` with `n ≈ 240000` (5 s × 48000 Hz;
accept the milliseconds of human Ctrl-time), written to
`~/.carma/projects/daemon_check/media/take_<timestamp>.wav`. A
`{"state":"idle","position":...}` snapshot follows a stop.

## Step 5 — the WAV is the guitar only, no click

1. Check the file is sample-accurate:

   ```sh
   ffprobe -v error -show_entries format=duration \
     -of default=noprint_wrappers=1:nokey=1 \
     ~/.carma/projects/daemon_check/media/take_*.wav
   ```

   Expected: duration ≈ 5 s — the take starts after the count-off, so the
   pre-roll is not in the file.

2. Confirm the recorded channel carries real signal, not silence:

   ```sh
   ffmpeg -i ~/.carma/projects/daemon_check/media/take_*.wav -af astats -f null - 2>&1 \
     | grep -E "Channel:|Peak level|RMS level"
   ```

   Expected: the guitar lands on the recorded channel with a clearly audible
   `Peak level dB` matching what you played; the click is never routed into
   the take, so the file holds only the instrument.

3. Play the WAV back through the headphones:

   ```sh
   ffplay ~/.carma/projects/daemon_check/media/take_*.wav
   ```

   Expected: the guitar take with no metronome click.

## Step 6 — fail fast without the daemon

Stop the daemon in terminal A with Ctrl-C, then from terminal B:

```sh
carma send record -c ~/.carma/projects/daemon_check/project.json
carma status -c ~/.carma/projects/daemon_check/project.json
carma send stop -c ~/.carma/projects/daemon_check/project.json
```

Expected: every command exits non-zero with a clear message:

```text
no carma daemon on <socket path>
```

## Acceptance summary

Mark all passed:

- [ ] Both Scarlett interfaces visible via `carma devices`.
- [ ] `carma send record -p <inst_line_input_id>` routes the take to the
      Scarlett Inst/Line; metronome enabled, routed to the Scarlett
      headphones at 120 bpm (Step 2 config confirmed).
- [ ] `carma daemon` + `carma status` show
      `{"state":"idle","position":0,"take":null}`.
- [ ] `carma send record` plays the count-off clicks through the headphones;
      repeated status snapshots show `state: recording` and `position`
      advancing ≈ 48000 frames/s.
- [ ] 5 measured seconds → `carma send stop` writes `written_frames ≈ 240000`
      and a WAV in `media/` with duration ≈ 5 s (pre-roll not in the file).
- [ ] The take WAV plays back guitar only — no metronome click — with real
      level on the recorded channel.
- [ ] With the daemon stopped, `carma send record`, `carma status` and
      `carma send stop` exit non-zero with `no carma daemon on <socket>`.

All boxes checked = ticket 03 accepted.
