# Manual hardware test — real Scarlett Solo takes

This is a manual (human-in-the-loop) verification of `carma record` against the
Focusrite Scarlett Solo USB interface on this machine. It is the acceptance
criterion for feature ticket 03 and should be run whenever the recorder's
capture path changes.

Performed by a human, not CI. CI uses the built-in fake source; this document
validates the real capture path, sample-accurate length, real signal content,
channel mapping and absence of dropouts/underruns on actual hardware.

All carma commands run from inside `target/release` (the built binary) and are
written as `./carma`.

## Prerequisites

- Built binary: from the repo root, `cargo build --release` produces
  `target/release/carma`.
- Scarlett Solo USB is plugged in, powered, and its input is set sensibly
  (Line/Inst level high enough to register but not clip).
- PipeWire is running (this is the default on this machine).

## Step 0 — confirm the device is visible

From `target/release`:

```sh
./carma devices
```

Find the Scarlett in the output and note its description (e.g. `Scarlett Solo
(3rd Gen.) Input 1 Mic`). You pass a substring of it as the `-d` selector. If no
Scarlett input is listed, stop: the interface is not exposed to PipeWire and the
steps below cannot pass.

## Step 1 — record a measured instrument take and verify length + signal

Goal: a take of N measured seconds of your instrument grows to a WAV of ≈ N
seconds (sample-accurate) whose length and channel content match what you
played.

1. Connect your instrument to the Scarlett's input 1 (Mic/Inst). Start a
   wall-clock timer for N = 5 seconds.
2. From `target/release`, record until you hit the 5-second mark, then Ctrl-C:

   ```sh
   ./carma record -d "Scarlett" -o step1_length.wav
   ```

3. Check the length is sample-accurate against the timer:

   ```sh
   ffprobe -v error -show_entries format=duration \
     -of default=noprint_wrappers=1:nokey=1 step1_length.wav
   ```

   Expected: duration ≈ 5.000 s and the CLI's frame count ≈ 240000 (5 s ×
   48000 Hz). Accept a few frames of human Ctrl-C timing — not a truncated or
   rounded value. A take clearly shorter than the timed one fails this step.

4. Confirm the capture is your instrument (real signal, correct channel/s) and
   not silence or noise, per channel:

   ```sh
   ffmpeg -i step1_length.wav -af astats -f null - 2>&1 | grep -E "Channel:|Peak level|RMS level"
   ```

   Expected: at least the fed channel shows a clearly audible `Peak level dB`
   (well above silence / around the level you played), and playback of the WAV
   is recognisably your instrument. This single take covers both length and
   real-signal content.

## Step 2 — both inputs map to L/R

Goal: a distinct signal fed to each Scarlett input ends up on the expected left
or right channel.

> The Scarlett Solo exposes its two mic inputs as two separate mono PipeWire
> nodes (`Input 1 Mic`, `Input 2 Inst/Line`) — there is no single two-channel
> source. So feed one input at a time and check each lands consistently on a
> known channel.

1. Keep the instrument on input 1 and record ~3 s; then check channel levels as
   in Step 1.4. The instrument must be audible on the channel(s) it maps to.
2. Move/feed a distinct signal to input 2 (`Input 2 Inst/Line`) and record ~3 s:

   ```sh
   ./carma record -d "Input 2 Inst/Line" -o step2_input2.wav
   ffmpeg -i step2_input2.wav -af astats -f null - 2>&1 | grep -E "Channel:|Peak level"
   ```

   Expected: the input-2 signal is audible on one clearly defined channel, and
   that channel is not swapped/duplicated into noise. Recording input 1 vs input
   2 must yield the correct, distinct channel mapping.

## Step 3 — no underruns or dropouts

Goal: a longer take has no reported underruns and no audible glitches.

1. Record a ~30 s take of your instrument:

   ```sh
   ./carma record -d "Scarlett" -o step3_long.wav
   ```

2. Listen to the entire file: no clicks, skips, stutters or silent gaps. The CLI
   must print no write-error / recording-failed message.
3. Confirm a complete, valid file:

   ```sh
   ffprobe -v error -show_entries stream=codec_name,sample_rate,channels \
     -of default=noprint_wrappers=1 step3_long.wav
   ```

   Expected: `pcm_s24le`, 48000 Hz, 2 channels.

## Acceptance summary

Mark all passed:

- [ ] Device visible via `./carma devices`.
- [ ] N timed seconds → WAV ≈ N s, frame count ≈ N × 48000 (sample-accurate).
- [ ] Playback is your instrument (real signal, not silence/noise).
- [ ] Input 1 and input 2 land on distinct, correct L/R channels.
- [ ] A ~30 s take has no audible dropouts and no reported underruns/errors.

All boxes checked = ticket 03 accepted.