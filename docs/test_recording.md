# Manual hardware test — real Scarlett Solo line/instrument take

This is a manual (human-in-the-loop) verification of `carma record` against the
Focusrite Scarlett Solo USB interface on this machine. It is the acceptance
criterion for feature ticket 03 and should be run whenever the recorder's
capture path changes.

It records the instrument/line input (`Input 2 Inst/Line`, the Hi-Z instrument
input — no XLR/mic 1 is used), and verifies sample-accurate length, real signal
content, and clean playback of the recorded sample.

Performed by a human, not CI. All carma commands run from inside
`target/release` (the built binary) and are written as `./carma`.

## Prerequisites

- Built binary: from the repo root, `cargo build --release` produces
  `target/release/carma`.
- Instrument plugged into the Scarlett's Instrument/Line jack
  (`Input 2 Inst/Line`), instrument level high enough to register but not clip.
- PipeWire is running (this is the default on this machine).

## Step 0 — confirm the device is visible

From `target/release`:

```sh
./carma devices
```

Find the Scarlett's Instrument/Line input in the output. Its description is
`Scarlett Solo (3rd Gen.) Input 2 Inst/Line`; you pass a substring of it as the
`-d` selector (the doc uses `-d "Input 2 Inst/Line"`). If no Scarlett input is
listed, stop: the interface is not exposed to PipeWire and the steps below
cannot pass.

## Step 1 — record a measured take and verify length + signal

Goal: a take of N measured seconds of your instrument grows to a WAV of ≈ N
seconds (sample-accurate) whose channel level matches what you played.

1. Start a wall-clock timer for N = 5 seconds.
2. From `target/release`, record until you hit the 5-second mark, then Ctrl-C:

   ```sh
   ./carma record -d "Input 2 Inst/Line" -o sample.wav
   ```

3. Check the length is sample-accurate against the timer:

   ```sh
   ffprobe -v error -show_entries format=duration \
     -of default=noprint_wrappers=1:nokey=1 sample.wav
   ```

   Expected: duration ≈ 5.000 s and the CLI's frame count ≈ 240000 (5 s ×
   48000 Hz). Accept a few frames of human Ctrl-C timing — not a truncated or
   rounded value. A take clearly shorter than the timed one fails this step.

4. Confirm the capture is your instrument (real signal, not silence/noise):

   ```sh
   ffmpeg -i sample.wav -af astats -f null - 2>&1 | grep -E "Channel:|Peak level|RMS level"
   ```

   Expected: the recorded channel shows a clearly audible `Peak level dB` (well
   above the noise floor, matching the level you played). The instrument lands
   on Channel 1 (left): the Scarlett's Instrument/Line input is a mono node that
   carma maps to the left output, so Channel 2 stays silent.

## Step 2 — play the recorded sample back

Goal: playback of the sample is recognisably your instrument, with no audible
dropouts.

1. Play `sample.wav` and listen to the whole take.
2. It must sound like what you played — clean instrument tone, no clicks, skips,
   stutters, silence or clipped/muffled garbage.
3. The CLI must have printed no write-error / recording-failed message at the
   end of the take.

## Step 3 — no underruns or dropouts on a longer take

Goal: a longer take stays bit-perfect with no reported underruns.

1. Record a ~30 s take of your instrument:

   ```sh
   ./carma record -d "Input 2 Inst/Line" -o long.wav
   ```

2. Listen to the entire file: no clicks, skips, silent gaps. Keep an eye on the
   CLI for any underrun/write-error message.
3. Confirm a complete, valid file:

   ```sh
   ffprobe -v error -show_entries stream=codec_name,sample_rate,channels \
     -of default=noprint_wrappers=1 long.wav
   ```

   Expected: `pcm_s24le`, 48000 Hz, 2 channels.

## Acceptance summary

Mark all passed:

- [ ] Device visible via `./carma devices`.
- [ ] N timed seconds → WAV ≈ N s, frame count ≈ N × 48000 (sample-accurate).
- [ ] The recorded channel carries a real instrument level (not silence).
- [ ] Playback of `sample.wav` is recognisably your instrument.
- [ ] A ~30 s take has no audible dropouts and no reported underruns/errors.

All boxes checked = ticket 03 accepted.