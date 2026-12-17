# Manual hardware test — real Scarlett Solo: project metronome take into `media/`

This is a manual (human-in-the-loop) verification of the project-based
`carma record` flow against the Focusrite Scarlett Solo USB interface on this
machine: a take recorded inside a project, with the metronome audible through
the chosen output port (the Scarlett headphones), writing a clean instrument
take to `<project>/media/`.

It covers the instrument/line input (`Input 2 Inst/Line`, the Hi-Z instrument
input — no XLR/mic 1 is used), headphones on the Scarlett as the playback
device, routing, enabled and disabled metronome takes, sample-accurate length,
real signal content, and clean playback.

Performed by a human, not CI. All `carma` commands run from inside
`target/release` (the built binary) and are written as `./carma`; run the
recording commands from inside the project directory.

## Prerequisites

- Built binary: from the repo root, `cargo build --release` produces
  `target/release/carma`.
- Instrument plugged into the Scarlett's Instrument/Line jack
  (`Input 2 Inst/Line`), instrument level high enough to register but not clip.
- Headphones plugged into the Scarlett's rear/output jack
  (`Headphones / Line 1-2`). This is where the click and your pass-through will
  be heard.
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

## Step 1 — scaffold a project and note its port ids

Port ids are project-local and generated at `carma create`, so read them from
the generated file rather than hard-coding them.

```sh
./carma create ~/projects "Metronome Check"
cd ~/projects/metronome_check
cat project.json
```

In `project.json`, find the `id` of the input whose `name` is
`Scarlett Solo (3rd Gen.) Input 2 Inst/Line` and the `id` of the output whose
`name` is `Scarlett Solo (3rd Gen.) Headphones / Line 1-2`. The default
`metronome.output.port` points at the *first* output (usually the onboard
speaker), so you must re-route it to the headphones in Step 2.

## Step 2 — enable and route the metronome, set the tempo

`carma config set` takes a JSON value: quote string values with
double quotes. From inside the project directory:

```sh
./carma config set metronome.enabled true
./carma config set metronome.output.port "<headphone_output_id>"
./carma config set 'tempo[0].bpm' 120.0
```

Double-check the route:

```sh
./carma config get metronome
```

Expected: `enabled` is `true` and `output.port` is the headphones id from
Step 1.

## Step 3 — a measured 5 s metronome take and its checks

Goal: a take of N = 5 measured seconds at 120 bpm grows to a WAV of ≈ 5 s
(≈ 240 000 frames) that holds only your instrument — no click — written to
`media/`.

1. Start a wall-clock timer for N = 5 seconds.
2. Record, then Ctrl-C at the 5-second mark:

   ```sh
   ./carma record -p "<inst_line_input_id>"
   ```

   During recording you should hear 120 bpm clicks on the headphones — a `|`
   downbeat every fourth beat, `.` on the rest — and the CLI prints the same
   `.`/`|` live pattern. The take is written to `media/take_<timestamp>.wav`.
   The count-off pre-roll plays through the headphones first; the WAV and the
   timed output start when the count-off completes.

3. Check the length is sample-accurate and the take is instrument-only:

   ```sh
   ffprobe -v error -show_entries format=duration \
     -of default=noprint_wrappers=1:nokey=1 media/take_*.wav
   ```

   Expected: duration ≈ 5.000 s, and the CLI's "wrote N frames" line ≈ 240000
   (5 s × 48000 Hz). Accept a few frames of human Ctrl-C timing — not a
   truncated or rounded value; a take clearly shorter than the timed one fails.

   The click is sent only to the output sink and never enters the take, so the
   WAV is your instrument alone. Confirm the recorded channel carries real
   signal, not silence:

   ```sh
   ffmpeg -i media/take_*.wav -af astats -f null - 2>&1 | grep -E "Channel:|Peak level|RMS level"
   ```

   Expected: the instrument lands on Channel 1 (left) — the mono
   Instrument/Line input maps to left output — with a clearly audible
   `Peak level dB` matching what you played; Channel 2 stays silent.

## Step 4 — a `metronome.enabled: false` take via the project input port; `-d` gone

1. Disable the metronome and record normally through the project input port:

   ```sh
   ./carma config set metronome.enabled false
   ./carma record -p "<inst_line_input_id>"
   ```

   Record a few seconds and Ctrl-C. Expected: normal capture into `media/`,
   no click, no per-beat output.

2. Confirm `-d` is removed — it must error, not capture by device name:

   ```sh
   ./carma record -d "Input 2 Inst/Line"
   ```

   Expected: `unknown option: -d` and a usage message (exit non-zero).

## Step 5 — a ~30 s take: distinct downbeat, no dropouts

Goal: a longer metronome take stays clean and the downbeat stays distinct.

1. Re-enable the metronome:

   ```sh
   ./carma config set metronome.enabled true
   ```

2. Record for ~30 s:

   ```sh
   ./carma record -p "<inst_line_input_id>"
   ```

3. Listen to the entire file through the headphones: the click holds 120 bpm
   with a clearly distinct downbeat throughout, synced to your playing; the
   take WAV is your instrument only.
4. No clicks, skips, silent gaps or stutter; the CLI prints no underrun or
   write-error message.
5. Confirm a complete, valid file:

   ```sh
   ffprobe -v error -show_entries stream=codec_name,sample_rate,channels \
     -of default=noprint_wrappers=1 media/take_*.wav
   ```

   Expected: `pcm_s24le`, 48000 Hz, 2 channels.

## Acceptance summary

Mark all passed:

- [ ] Both Scarlett interfaces visible via `./carma devices`.
- [ ] Metronome ships to `metronome.output.port` (headphones), enabled at
      120 bpm (Step 2 config confirmed).
- [ ] 5 timed seconds @ 120 bpm → WAV ≈ 5 s, ≈ 240000 frames, instrument-only
      (no click), left channel carries real level.
- [ ] The 5 s WAV is valid and its duration/frame count match the timer.
- [ ] `metronome.enabled: false` take records normally via the project input
      port; `-d` errors as removed.
- [ ] ~30 s metronome take: distinct downbeat throughout, no dropouts, no
      underrun/write errors, valid WAV.

All boxes checked = ticket 04 accepted.