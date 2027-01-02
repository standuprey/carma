# Manual listening sheet — `carma wav` waveform editor

Short human-in-the-loop check of the waveform editor CLI and the Rec/Sound wav
operations editor. No hardware, daemon, project file or PipeWire session is
needed: the CLI checks use a generated scratch WAV and a temporary
`CARMA_DATA_DIR`, and the UI checks use the fixture-backed frontend.

Every check is recorded **PASS / FAIL / DEFERRED** with a line naming the
observed cause. A deferral must name the exact blocking environment quirk or
missing hardware, never a silent skip.

## Prerequisites

- From the repo root: `cargo build --release` produces
  `target/release/carma`; put `target/release` on `PATH` or invoke it as
  `/home/standup/Projects/carma/target/release/carma` (written `carma` below).
- `python3` for the scratch fixture, `sha256sum`/`cmp` for hash checks, and a
  media player (`ffplay`, `mpv`, …) for the listening checks.
- Part B only: frontend dependencies installed (`pnpm --dir frontend install`)
  and a browser able to open <http://localhost:1420>.
- The chop check uses the repo fixture
  `docs/tests/fixtures/drums44.wav` (16-bit mono 44.1 kHz; `audio add`
  converts it to 48 kHz / 24-bit).

## Part A — CLI: scratch fixture, ops, determinism and errors

### Step 0 — scratch WAV fixture

```sh
CHECK=$(mktemp -d)
cd "$CHECK"
export CARMA_DATA_DIR="$CHECK/data"
python3 - <<'PY'
import math, struct, wave
rate = 48_000
frames = bytearray()
for i in range(rate):
    freq = 440.0 if i < rate // 2 else 880.0
    value = max(-1.0, min(1.0, 0.5 * math.sin(2.0 * math.pi * freq * i / rate)))
    raw = max(-8_388_608, min(8_388_607, round(value * 8_388_607)))
    frames += struct.pack('<i', raw)[:3]
with wave.open('tone.wav', 'wb') as wav:
    wav.setnchannels(1)
    wav.setsampwidth(3)
    wav.setframerate(rate)
    wav.writeframes(frames)
PY
sha256sum tone.wav > tone.before
```

`tone.wav` is one second, mono, 48 kHz, 24-bit: 440 Hz for 0.0–0.5 s then
880 Hz for 0.5–1.0 s. The two-pitch shape makes pitch shifts, time stretching,
reversal and trims audible; the fade and gain shapes are checked numerically
and by ear.

### Step 1 — core shaping ops (`gain`, `normalize`, `fade`, `trim`, `reverse`)

```sh
cat > core.json <<'JSON'
{"ops":[
  {"op":"gain","region":{"start":0,"end":48000},"params":{"gain":0.25}},
  {"op":"normalize","region":{"start":0,"end":48000},"params":{"peak":1.0}},
  {"op":"fade","region":{"start":0,"end":12000},"params":{"direction":"in"}},
  {"op":"fade","region":{"start":36000,"end":48000},"params":{"direction":"out"}},
  {"op":"reverse","region":{"start":0,"end":48000},"params":{}}
]}
JSON
carma wav apply tone.wav core.wav core.json

cat > trim.json <<'JSON'
{"ops":[{"op":"trim","region":{"start":0,"end":24000},"params":{}}]}
JSON
carma wav apply tone.wav trimmed.wav trim.json

cat > reverse.json <<'JSON'
{"ops":[{"op":"reverse","region":{"start":0,"end":48000},"params":{}}]}
JSON
carma wav apply tone.wav reversed.wav reverse.json
```

Expected: each summary prints compact JSON with `sample_rate: 48000`,
`channels: 1`; `core.wav` and `reversed.wav` have 48000 frames, `trimmed.wav`
has 24000. `core.wav` is reversed and faded at both ends (starts/ends near
silence, level normalized to full scale); `trimmed.wav` plays only the 440 Hz
half; `reversed.wav` plays 880 Hz first then 440 Hz.

### Step 2 — `fn` formula

```sh
cat > formula.json <<'JSON'
{"ops":[{"op":"fn","region":{"start":0,"end":48000},"params":{"expr":"0.25 * sin(2 * pi * 660 * t)"}}]}
JSON
carma wav apply tone.wav formula.wav formula.json

cat > invert.json <<'JSON'
{"ops":[{"op":"fn","region":{"start":0,"end":48000},"params":{"expr":"-x"}}]}
JSON
carma wav apply tone.wav inverted.wav invert.json

cat > ramp.json <<'JSON'
{"ops":[{"op":"fn","region":{"start":0,"end":48000},"params":{"expr":"x * i / n"}}]}
JSON
carma wav apply tone.wav ramped.wav ramp.json
```

Expected: `formula.wav` is one second of a steady 660 Hz tone at 0.25
amplitude; `inverted.wav` is the same two-pitch signal phase-inverted;
`ramped.wav` starts silent and grows linearly to full level over the second.

### Step 3 — composition (`slice`, `mix`, `replace`)

```sh
cat > compose.json <<'JSON'
{"ops":[
  {"op":"slice","region":{"start":0,"end":24000},"params":{},"name":"a"},
  {"op":"slice","region":{"start":24000,"end":48000},"params":{},"name":"b"},
  {"op":"replace","region":{"start":0,"end":24000},"params":{"source":{"ref":"b"}}},
  {"op":"replace","region":{"start":24000,"end":48000},"params":{"source":{"ref":"a"}},"name":"swapped"},
  {"op":"mix","region":{"start":0,"end":24000},"params":{"source":{"ref":"a"},"gain":0.5}}
]}
JSON
carma wav apply tone.wav composed.wav compose.json
```

Expected: 48000 frames; first half is the 880 Hz half plus half-level 440 Hz,
second half is the 440 Hz half (the named buffer `a` is unchanged by the
later replace/mix).

### Step 4 — pitch shift and time stretch

```sh
cat > pitch-up.json <<'JSON'
{"ops":[{"op":"pitch-shift","region":{"start":0,"end":48000},"params":{"semitones":12}}]}
JSON
carma wav apply tone.wav pitch_up.wav pitch-up.json

cat > pitch-down-resampled.json <<'JSON'
{"ops":[{"op":"pitch-shift","region":{"start":0,"end":48000},"params":{"semitones":-12,"preserve_duration":false}}]}
JSON
carma wav apply tone.wav pitch_down.wav pitch-down-resampled.json

cat > stretch-long.json <<'JSON'
{"ops":[{"op":"time-stretch","region":{"start":0,"end":48000},"params":{"factor":2.0}}]}
JSON
carma wav apply tone.wav stretched.wav stretch-long.json

cat > stretch-short.json <<'JSON'
{"ops":[{"op":"time-stretch","region":{"start":0,"end":48000},"params":{"factor":0.5}}]}
JSON
carma wav apply tone.wav shortened.wav stretch-short.json
```

Expected: `pitch_up.wav` is 48000 frames with the two pitches one octave up
(880 Hz then 1760 Hz); `pitch_down.wav` is 96000 frames with the pitches one
octave down (220 Hz then 440 Hz, duration doubled like resampled playback);
`stretched.wav` is 96000 frames with the same pitches (440 Hz for 1 s then
880 Hz for 1 s); `shortened.wav` is 24000 frames with the same pitches
(440 Hz for 0.25 s then 880 Hz for 0.25 s).

### Step 5 — chain two `carma wav apply` runs

```sh
cat > gain-half.json <<'JSON'
{"ops":[{"op":"gain","region":{"start":0,"end":48000},"params":{"gain":0.5}}]}
JSON
carma wav apply tone.wav mid.wav gain-half.json
carma wav apply mid.wav chained.wav trim.json
```

Expected: `mid.wav` is 48000 frames at half level; `chained.wav` is 24000
frames, the first (440 Hz) half of the half-level file. The second apply
reads the first apply's output as its source without writing intermediate
temps.

### Step 6 — deterministic rerun hashes

```sh
cp composed.wav composed.first
sha256sum composed.wav > composed.before
carma wav apply tone.wav composed.wav compose.json > /dev/null
sha256sum composed.wav > composed.after
cmp composed.before composed.after
cmp composed.wav composed.first
```

Expected: both hashes and bytes are identical; repeating the same
`(src, ops.json)` never changes the output. Also check `sha256sum tone.wav`
matches `tone.before` after all runs (source never modified).

### Step 7 — indexed error leaves `dst` untouched; document error names the file

```sh
printf 'keep-this-existing-dst' > dst.wav
cat > bad-op.json <<'JSON'
{"ops":[
  {"op":"gain","region":{"start":0,"end":48000},"params":{"gain":0.5}},
  {"op":"reverse","region":{"ref":"missing"},"params":{}}
]}
JSON
carma wav apply tone.wav dst.wav bad-op.json   # expected failure
cat dst.wav                                    # still keep-this-existing-dst

printf '{"ops":[' > broken.json
carma wav apply tone.wav dst.wav broken.json   # expected failure
cat dst.wav                                    # still keep-this-existing-dst
ls -a | grep -F '.tmp.' || true                # no temp files left
```

Expected: the first error is nonzero, names `op[1]` and the unknown ref
`"missing"`, and leaves `dst.wav` untouched; the second error names
`broken.json` (top-level document failure) and also leaves `dst.wav` untouched.
No `*.tmp.*` files remain in the directory.

### Step 8 — in-place refusal

```sh
cp tone.wav inplace.wav
sha256sum inplace.wav > inplace.before
carma wav apply inplace.wav inplace.wav trim.json   # expected failure naming in-place refusal
sha256sum inplace.wav > inplace.after
cmp inplace.before inplace.after
```

Expected: nonzero exit naming the same-file/in-place refusal; `inplace.wav`
bytes are unchanged. A relative path resolving to the source is refused too
(`carma wav apply ./inplace.wav "$PWD/inplace.wav" trim.json`).

### Step 9 — `carma sound chop` unchanged on the same region

```sh
DRUMS=/home/standup/Projects/carma/docs/tests/fixtures/drums44.wav
carma audio add "Drums" "$DRUMS"
sha256sum "$CARMA_DATA_DIR/lib/audios/drums44.wav" > drums.before
sha256sum "$CARMA_DATA_DIR/lib/audios/audios.json" > audios-catalog.before
carma sound chop drums "Snare Chop" --start 0 --end 24000
sha256sum -c drums.before
sha256sum -c audios-catalog.before
python3 - <<'PY'
import json, wave
from pathlib import Path
data = Path('data/lib')
chop = data / 'sounds/snare_chop.wav'
with wave.open(str(chop), 'rb') as w:
    assert (w.getnchannels(), w.getsampwidth(), w.getframerate(), w.getnframes()) == (1, 3, 48000, 24000)
    got = w.readframes(24000)
with wave.open(str(data / 'audios/drums44.wav'), 'rb') as w:
    src = w.readframes(24000)
assert got == src, 'chop body must match source region [0,24000)'
sounds = json.loads((data / 'sounds/sounds.json').read_text())['sounds']
assert any(s['id'] == 'snare_chop' and s['name'] == 'Snare Chop' for s in sounds)
PY
```

Expected: `carma sound chop` prints the existing sound JSON (`snare_chop`,
name `Snare Chop`, 48000 Hz / 24-bit mono, 24000 frames); the source audio
and `audios.json` hashes are unchanged; the chop data body equals the source
bytes for frames `[0,24000)`; the sound catalog gains `snare_chop`.
`carma wav apply` remains file-in/file-out and registers no audio/sound.

## Part B — Rec `2 Mold` and Sound `Edit waveform` UI

Start the frontend from the repo root and open <http://localhost:1420>:

```sh
pnpm --dir frontend run dev
```

The frontend is fixture-backed: the wav editor goes through the platform seam
and its browser fallback updates in-memory waveform/duration; no file is
written. Confirm:

1. **Rec tab states:** empty Rec and while recording, `2 Mold` and `3 Chop`
   are disabled; with an audio present both are enabled. Stopping a recording
   opens `2 Mold` (not Chop); `3 Chop` keeps the shipped auto-region flow.
2. **Rec selection and operations:** open a Lib audio (for example Rain Loop)
   in Rec, click `2 Mold`. With no selection all operation buttons
   (`Normalize`, `Gain`, `Fade`, `Trim`, `Reverse`, `Pitch shift`, `Time
   stretch`, `Formula`) are disabled and the summary reads `No selection`.
   Drag a waveform selection: the summary shows the selected time and frame
   count, and the operation buttons enable. Only one op button is active at a
   time; clicking `Gain` shows the `Gain` field and `Apply`, clicking
   `Formula` shows `Expression` (initially empty, `Apply` disabled until
   typed). `Trim` and `Reverse` apply directly with no form.
3. **Rec apply, Undo and Cancel:** apply `Gain` 0.5 (or `Normalize`): the
   waveform/duration update, the selection stays, the active op clears, and
   no `Applied` confirmation text appears. The app-bar `Undo` restores the
   pre-apply audio/waveform. `Cancel` clears the selection/active op and
   returns to Capture without further changing the audio.
4. **Rec indexed failure:** select a region, choose `Formula`, enter `x *`
   (invalid), click `Apply`: the panel shows an `op[0]:` error and the audio,
   waveform and duration stay unchanged.
5. **Sound editor:** open a sound (for example Moss Chord from Lib/Sounds) on
   the Sound screen. With no sound selected `Edit waveform` is disabled; with
   a selected sound it opens the same waveform selection + operation buttons +
   single param form. Apply `Trim` or `Normalize`: the selected sound's
   waveform/duration update and the editor stays open with the selection
   retained. `Cancel` closes the editor without changing the sound. An
   invalid Formula shows an `op[0]:` error and leaves the sound unchanged.

## Results

Recorded 2027-01-02 on this machine:

- Step 0–1 (fixture, core shaping ops, trim/reverse, summary JSON): **PASS** —
  `core.wav`/`reversed.wav` 48000 frames, `trimmed.wav` 24000 frames, all
  summaries `48000 Hz / mono`; fade/gain/normalize/reverse values checked
  numerically.
- Step 2 (`fn` tone, inversion, ramp): **PASS** — `formula.wav` 48000 frames
  660 Hz at 0.25 amplitude; `inverted.wav` phase-inverted; `ramped.wav`
  linear ramp from silence to full level.
- Step 3–4 (`slice`/`mix`/`replace`, pitch-shift, time-stretch): **PASS** —
  composed length 48000 with swapped/mixed halves; pitch up 48000 frames,
  pitch down resampled 96000 frames, stretch 2x 96000 frames, stretch 0.5x
  24000 frames with expected pitch ratios.
- Step 5–8 (chain, deterministic rerun, indexed/document errors, in-place
  refusal): **PASS** — chained apply 24000 frames; rerun `cmp` identical;
  errors named `op[1]`/`broken.json` with `dst.wav` untouched and no temp
  files; in-place refused with source hash unchanged.
- Step 9 (`sound chop` disjointness): **PASS** — `snare_chop` 24000 frames,
  body byte-equal to source `[0,24000)`, source audio/catalog unchanged.
- Ear listening checks (pitch up/down, duration, reversal, fade, formula
  tone): **DEFERRED** — no human audio playback/listening session was run in
  this headless automation; numeric checks and the above CLI checks passed.
- Part B manual Rec `2 Mold` / Sound `Edit waveform` browser checks:
  **DEFERRED** — no interactive human browser session was run in this
  automation; `npm --prefix frontend run typecheck`, `build` and `test`
  passed, covering the tab states, selection/op forms, apply/undo/cancel and
  indexed-error paths.

## Acceptance summary

Mark all passed, failed, or deferred with a named cause:

- [ ] A0–A1: scratch WAV fixture; `gain`, `normalize`, `fade`, `trim`,
      `reverse` produce expected frames and audible/measurable shaping.
- [ ] A2: `fn` formula produces the expected tone, inversion and ramp.
- [ ] A3: `slice`/`mix`/`replace` compose named buffers into the expected
      output without mutating snapshots.
- [ ] A4: `pitch-shift` and `time-stretch` change pitch/duration as stated,
      including `preserve_duration: false`.
- [ ] A5: two chained applies work; reruns are byte-identical; source hash
      unchanged.
- [ ] A6: malformed op names `op[i]`, malformed document names the ops file,
      `dst` untouched, no temp left; in-place refused.
- [ ] A7: `carma sound chop` output/JSON and source/catalog unchanged on the
      same region.
- [ ] A8: listening checks confirm pitch/duration/reversal/fade by ear.
- [ ] B1–B5: Rec `2 Mold` and Sound `Edit waveform` apply/undo/cancel/error
      flows behave as stated with unchanged audio on failure/cancel.
