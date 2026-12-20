# Manual run sheet — offline render and stems (headless-first)

This run sheet covers the offline render path end to end: deterministic
renders, the mixdown/fake-sink live-playback equality, pre-bus stems with
Σ stems ≡ mixdown, the `--format wav|ogg|mp3` surface, and the range
semantics. It is headless-first: `carma render` needs no daemon, no socket,
no PipeWire device and no Scarlett, so every render scenario below runs on
any machine.

The second half re-runs the live paths the bus submix node touched:
playback (`03-tracks-playback`), the take monitor bed (`02-daemon`),
live `send autom` (`06-automation-capture`) and the replan paths
(`04-live-document-application`). Those sheets remain the authority for
their full Scarlett/human acceptance; this sheet records their post-rework
re-run result, PASS or a documented deferral naming the exact blocking
cause — never a silent skip.

## Prerequisites

- Built release binary: from the repo root, `cargo build --release` produces
  `target/release/carma`.
- Workspace tests green: `cargo test --workspace`.
- For the manual checks: `ffmpeg`, `ffprobe` and `python3` with `numpy`
  (used only to decode/compare the rendered WAVs). None of this touches
  PipeWire or a sound device.
- For the live-path regression: PipeWire running and the hardware named in
  the sheet being re-run. On this machine the Scarlett Solo is usually not
  attached; if `carma devices` has no Scarlett input/output, the
  Scarlett-and-headphones checks are deferred with that exact cause (see
  the Result section).

All `carma` commands below are the built binary (run from
`target/release` or with it on `PATH`). `REPO` is the repo checkout; the
loop fixture is `$REPO/docs/tests/fixtures/drums44.wav`. The projects are
scaffolded into the default location, `~/.carma/projects/<slug>`; the
scratch output folders live under `/tmp/carma-render-check`. This is a
fresh-run sheet: clear this sheet's previous test projects before
scaffolding again.

```sh
REPO=~/Projects/carma
WORK=/tmp/carma-render-check
rm -rf "$WORK" ~/.carma/projects/render_check ~/.carma/projects/clipless
```

## Scenario 1 — scaffold a project and render mixdown + stems

Build a small real project with clips, track automation, bus settings and a
MIDI track. The gains stay low enough that the mixdown does not clip at full
scale: 24-bit PCM clamps the mixdown, while the stems sum pre-bus, so a
clipped mixdown would break the Σ check even though the driver is correct.

```sh
carma create "Render Check"
P="$HOME/.carma/projects/render_check"
C="$P/project.json"

carma import "$REPO/docs/tests/fixtures/drums44.wav" -c "$C"
carma create audio-track --source drums44 -c "$C"   # tracks[0]
carma create audio-track --source drums44 -c "$C"   # tracks[1]
carma create midi-track -c "$C"                     # tracks[2]

DRUMS=$(python3 -c "import json;print(json.load(open('$C'))['tracks'][0]['id'])")
SNARE=$(python3 -c "import json;print(json.load(open('$C'))['tracks'][1]['id'])")

carma config set 'tracks[0].name' Drums -c "$C"
carma config set 'tracks[1].name' Snare -c "$C"
carma config set 'tracks[2].name' Keys -c "$C"
carma config set 'tracks[0].channel.gain' '{"value":0.3}' -c "$C"
carma config set 'tracks[1].channel.gain' '{"value":0.2}' -c "$C"
carma config set 'tracks[1].channel.pan' '{"value":0.0}' -c "$C"
carma config set 'tracks[2].channel.gain' '{"value":0.2}' -c "$C"
carma config set "automation.tracks.$DRUMS.gain" \
  '[{"at":{"beats":0},"value":0.3},{"at":{"beats":4},"value":0.15,"intp":"linear"}]' -c "$C"
carma config set "automation.tracks.$SNARE.pan" \
  '[{"at":{"beats":0},"value":0.0},{"at":{"beats":4},"value":0.5,"intp":"linear"}]' -c "$C"
carma config set 'tracks[2].clips[0]' \
  '{"id":"mc-1","position":{"beats":0},"content":{"type":"midi","notes":[{"at":{"beats":0},"pitch":60,"velocity":100,"gate":{"beats":2}}]}}' -c "$C"
carma config set metronome.enabled true -c "$C"

carma render -c "$C"
```

Expected:

```text
rendered ~/.carma/projects/render_check/render/render_check.wav (192000 frames)
stem ~/.carma/projects/render_check/render/drums.wav
stem ~/.carma/projects/render_check/render/snare.wav
stem ~/.carma/projects/render_check/render/keys.wav
```

- Output defaults to `<project>/render/` (the folder holding `project.json`);
  the mixdown is named after the project folder (`render_check`), each stem
  after its track name (slugified: `drums`, `snare`, `keys`), with
  deterministic names and existing files overwritten.
- The natural range ends at the max clip end (4 s of audio = 192000 frames;
  the 1 s MIDI note lies inside it).
- The WAV files are 48 kHz / 24-bit stereo PCM:

```sh
for f in "$P"/render/*.wav; do
  printf '%s: ' "$(basename "$f")"
  ffprobe -v error -select_streams a:0 \
    -show_entries stream=codec_name,sample_rate,channels,bits_per_sample \
    -of compact=p=0:nk=1 "$f"
done
```

Expected: every file reads `pcm_s24le|48000|2|24`.

## Scenario 2 — headless render determinism

Rerun the same render and compare every output byte for byte:

```sh
sha256sum "$P"/render/*.wav > /tmp/render-wav.sha
carma render -c "$C" >/dev/null
sha256sum -c /tmp/render-wav.sha
```

Expected: every line ends in `: OK` — the mixdown and every stem are
byte-identical on rerun.

## Scenario 3 — Σ stems ≡ mixdown and pre-bus stems

With the unity bus (the scaffold default), decode the WAVs and compare the
mixdown against the sum of the three stems:

```sh
python3 - "$P/render" <<'PY'
import subprocess, numpy as np, sys, os
R = sys.argv[1]
def dec(name):
    raw = subprocess.check_output(
        ["ffmpeg", "-v", "error", "-i", os.path.join(R, name),
         "-f", "f32le", "-acodec", "pcm_f32le", "-"])
    return np.frombuffer(raw, dtype="<f4")
mix = dec("render_check.wav")
stems = sum(dec(n) for n in ["drums.wav", "snare.wav", "keys.wav"])
err = float(np.max(np.abs(mix - stems)))
print(f"max |mixdown - sum(stems)| = {err:.3e}")
assert err <= 1e-6, err
PY
```

Expected: the printed error is ≤ `1e-6` (the observed run is in Result).

The stems are pre-bus: changing only the Master bus gain changes the
mixdown but never a stem, and the bus-applied stem sum still matches the
mixdown within the same `1e-6` absolute bound while the bus is linear:

```sh
carma render -c "$C" --output-dir "$WORK/bus-unity" >/dev/null
carma config set 'buses[0].channel.gain' '{"value":0.5}' -c "$C"
carma render -c "$C" --output-dir "$WORK/bus-half" >/dev/null

for s in drums snare keys; do
  cmp "$WORK/bus-unity/$s.wav" "$WORK/bus-half/$s.wav" && echo "$s bus-independent"
done
! cmp -s "$WORK/bus-unity/render_check.wav" "$WORK/bus-half/render_check.wav" \
  && echo "mixdown changed with bus gain"

python3 - "$WORK/bus-half" <<'PY'
import subprocess, numpy as np, sys, os
R = sys.argv[1]
def dec(name):
    raw = subprocess.check_output(
        ["ffmpeg", "-v", "error", "-i", os.path.join(R, name),
         "-f", "f32le", "-acodec", "pcm_f32le", "-"])
    return np.frombuffer(raw, dtype="<f4")
mix = dec("render_check.wav")
stems = sum(dec(n) for n in ["drums.wav", "snare.wav", "keys.wav"])
err = float(np.max(np.abs(mix - 0.5 * stems)))
print(f"max |mixdown - 0.5*sum(stems)| = {err:.3e}")
assert err <= 1e-6, err
PY

carma config set 'buses[0].channel.gain' '{"value":1.0}' -c "$C"
```

Expected: the three stems print `bus-independent`, the mixdown prints
`changed with bus gain`, and the bus-applied sum error is ≤ `1e-6`.

## Scenario 4 — formats resolve (wav / ogg / mp3)

`--format` applies to the mixdown and every stem; the extension follows the
format. Reruns are byte-identical per format, including ogg (its encoder
would otherwise seed the stream serial from wall-clock time, so wait past a
second before the second run):

```sh
for fmt in ogg mp3; do
  carma render -c "$C" --format "$fmt" >/dev/null
  sha256sum "$P"/render/*."$fmt" > "/tmp/render-$fmt.sha"
  sleep 2
  carma render -c "$C" --format "$fmt" >/dev/null
  sha256sum -c "/tmp/render-$fmt.sha"
done
```

Expected: all lines `: OK`, and `render_check.ogg`, `drums.ogg`,
`snare.ogg`, `keys.ogg` (likewise `.mp3`) exist.

```sh
for f in "$P"/render/*.ogg "$P"/render/*.mp3; do
  printf '%s: ' "$(basename "$f")"
  ffprobe -v error -select_streams a:0 \
    -show_entries stream=codec_name,sample_rate,channels \
    -of compact=p=0:nk=1 "$f"
done
```

Expected: `.ogg` files read `vorbis|48000|2`; `.mp3` files read
`mp3|48000|2`.

Validation (usage errors exit 2 and name the flag):

```sh
carma render -c "$C" --format aiff; echo "exit=$?"
carma render -c "$C" --to 48000 --bars 1; echo "exit=$?"
```

Expected: `aiff: unknown --format value` and `--to and --bars both set an
end; give only one`, each followed by the usage hint and `exit=2`.

## Scenario 5 — the metronome click never enters a render output

Render once with the click on and once with it off; the outputs must be
byte-identical:

```sh
carma render -c "$C" --output-dir "$WORK/with-click" >/dev/null
carma config set metronome.enabled false -c "$C"
carma render -c "$C" --output-dir "$WORK/no-click" >/dev/null
cmp "$WORK/with-click/render_check.wav" "$WORK/no-click/render_check.wav" \
  && echo "click on/off byte-identical"
```

Expected: `click on/off byte-identical`. (The mixdown and stems carry no
click line; an enabled metronome changes nothing in any render file.)

## Scenario 6 — range semantics

`--to` is an exclusive end; `--bars` counts whole bars from the bar
containing `--from`; with neither, the natural content end applies;
`--from` defaults to `playback.start.audio` else 0:

```sh
carma render -c "$C" --to 48000 --output-dir "$WORK/to" | head -1
carma render -c "$C" --from 2.1.1 --bars 1 --output-dir "$WORK/bars" | head -1
carma render -c "$C" --from 24000 --to 48000 --output-dir "$WORK/frames" | head -1

carma config set 'playback.start.audio' 282240000 -c "$C"   # 1 s in ticks
carma render -c "$C" --output-dir "$WORK/start" | head -1
carma config set 'playback.start.audio' 0 -c "$C"
```

Expected frame counts:

- `--to 48000`: `(48000 frames)`.
- `--from 2.1.1 --bars 1`: `(96000 frames)` — bar 2 beat 1 is 2 s at
  120 bpm / 4/4; one whole bar ends at 4 s.
- `--from 24000 --to 48000`: `(24000 frames)`.
- `playback.start.audio` = 1 s with no flags: `(144000 frames)` — 4 s
  natural end minus the 1 s start.

Forever loop and empty-range errors, plus the clipless explicit range:

```sh
carma config set 'playback.loops[0]' \
  '{"id":"lp-a","start":{"audio":0},"end":{"audio":282240000},"repeat_count":"forever","enabled":true}' -c "$C"
carma render -c "$C"; echo "exit=$?"
carma render -c "$C" --to 48000 --output-dir "$WORK/bounded" | head -1

carma render -c "$C" --from 48000 --to 48000 --output-dir "$WORK/empty"; echo "exit=$?"
```

Expected:

```text
render failed: loop at 0 repeats forever inside the range; give --to or --bars for an explicit end
exit=1
rendered /tmp/carma-render-check/work/bounded/render_check.wav (48000 frames)
render failed: empty range: nothing to render
exit=1
```

A clipless project with an explicit range renders silence; with no range it
is an empty-range error:

```sh
carma create "Clipless"
CL="$HOME/.carma/projects/clipless/project.json"
carma render -c "$CL" --from 0 --to 48000 --output-dir "$WORK/clipless"
python3 - "$WORK/clipless/clipless.wav" <<'PY'
import subprocess, numpy as np, sys
raw = subprocess.check_output(
    ["ffmpeg", "-v", "error", "-i", sys.argv[1],
     "-f", "f32le", "-acodec", "pcm_f32le", "-"])
s = np.frombuffer(raw, dtype="<f4")
print("samples", len(s), "nonzero", int(np.count_nonzero(s)))
assert len(s) == 96000 and np.count_nonzero(s) == 0
PY
carma render -c "$CL"; echo "exit=$?"
```

Expected: `(48000 frames)`, `samples 96000 nonzero 0`, and the no-range run
exits 1 with `render failed: empty range: nothing to render`.

## Scenario 7 — automated equality, MIDI seam and cleanup

The fake-sink live-playback equality, MIDI-through-the-seam rendering,
write/finalize cleanup, stem naming collisions and the encoder/CLI surfaces
are asserted at their best boundary by the headless suite:

```sh
cargo test --workspace
cargo test -p render
cargo test -p cli --test render_formats
```

Expected: all green. Specifically:

- `render`'s `mixdown_byte_equals_the_fake_sink_live_playback_path_for_the_same_range`
  renders the same document offline, runs the fake-sink live playback path
  for the same range, and asserts the decoded mixdown equals the fake
  sink's f32 output within one 24-bit LSB (`2 / 8388607`).
- `rerun_is_byte_identical_per_format` checks wav, ogg (across a wall-clock
  second) and mp3 reruns for the mixdown and every stem.
- `stems_sum_with_the_bus_apply_to_the_mixdown_within_a_numeric_bound`
  asserts Σ stems ≡ mixdown within `1e-6` on a project with track
  automation and a non-unity bus.
- `midi_tracks_render_through_the_seam_with_the_tone_double`,
  `the_metronome_click_never_enters_any_render_output`,
  `a_write_error_aborts_and_removes_the_partial_file`,
  `a_finalize_error_aborts_and_removes_the_partial_file`,
  `a_write_error_cleans_up_per_format` and the range/loop error tests cover
  the remaining contract; `render_formats` covers the CLI `--format` surface
  and validation.

## Live-path regression — sheets 03 / 02 / 06 / 04 re-run and recorded

The bus submix node touched playback, the take monitor bed, live
`send autom` and replanning. Re-run the touched hardware sheets after the
rework and record PASS or a documented deferral with the exact blocking
cause:

- `03-tracks-playback` — playback: `send play`, seamless loop wrap and live
  position cycling inside `0..=192000` frames; repeated starts; take monitor
  bed during a loop take.
- `02-daemon` — daemon record take: count-off, live position advancing,
  stop writes the WAV, input-only take.
- `06-automation-capture` — live `send autom` during playback, refusals
  during takes, armed-pass capture/merge, pause/resume.
- `04-live-document-application` — tempo/meter rebase mid-take, route swap
  and track/loop replan mid-playback.

Run each sheet's steps against its prerequisites. If the Scarlett is not
attached, record the deferral in Result naming that exact cause (the sheet's
Step 0 stops when its interfaces are absent); do not skip the sheet
silently. The headless fakes and the real-device paths can both be
exercised without the Scarlett — on this machine the onboard
`Ryzen HD Audio Controller` speaker/microphone is enough to re-run the
daemon live-path mechanics with real PipeWire.

## Result (this machine, 2026-12-20)

Release build, project scaffolded in the default location at
`~/.carma/projects/render_check` (and `~/.carma/projects/clipless` for the
clipless scenario), scratch outputs under `/tmp/carma-render-check/work`,
headless (no Scarlett needed, no daemon/device/socket for render):

```text
Scenario 1 (default render: naming, 192000 frames, 24-bit/48k/2ch):  PASS
  - render_check.wav + drums.wav/snare.wav/keys.wav in render/;
    ffprobe pcm_s24le|48000|2|24 on every file.
Scenario 2 (headless render determinism):                           PASS
  - wav mixdown + all stems rerun byte-identical (sha256sum -c all OK).
Scenario 3 (Σ stems ≡ mixdown; pre-bus stems):                      PASS
  - unity bus: max |mixdown - sum(stems)| = 2.384e-07 <= 1e-6.
  - bus gain 1.0 -> 0.5: all three stems byte-identical, mixdown
    changed; max |mixdown - 0.5*sum(stems)| = 1.788e-07 <= 1e-6.
Scenario 4 (formats resolve: wav / ogg / mp3):                      PASS
  - ogg and mp3 mixdown + all stems rerun byte-identical after a 2 s
    gap; ffprobe vorbis|48000|2 and mp3|48000|2; unknown --format and
    --to+--bars exit 2 naming the problem.
Scenario 5 (click exclusion):                                       PASS
  - metronome enabled vs disabled: mixdown byte-identical.
Scenario 6 (range semantics):                                       PASS
  - --to 48000 -> 48000 frames; --from 2.1.1 --bars 1 -> 96000;
    --from 24000 --to 48000 -> 24000; playback.start.audio 1 s ->
    144000; forever loop errors with --to/--bars hint, bounded with
    --to 48000 -> 48000; empty range errors; clipless explicit range
    -> 96000 decoded samples (48000 frames) all zero, no-range errors.
Scenario 7 (workspace + render + render_formats suites):            PASS
  - cargo test --workspace green (fake-sink equality, MIDI seam,
    write/finalize cleanup, ranges, formats, stems).
```

Live-path regression, real PipeWire (no `CARMA_CAPTURE=fake`), released
binary, daemon on this machine's onboard audio (`carma devices` lists only
`Ryzen HD Audio Controller Speaker` and the onboard microphones — no
Scarlett Solo interfaces attached):

```text
03-tracks-playback (playback path):          PASS (mechanics, onboard) / DEFERRED (Scarlett + audible)
  - send play -> {"lines":1}; status playing with position cycling
    0..=192000 (observed 183974 -> 18428 across a loop wrap);
    route swap to out-alt mid-playback and loop-region replan kept the
    session playing with no daemon error; stop returned the position.
02-daemon (take monitor bed):                PASS (mechanics, onboard) / DEFERRED (Scarlett + audible)
  - send record --track on a clip-bearing track with the metronome on
    accepted and reported recording with position advancing; stop wrote
    media/take_20261220_041153.wav (written_frames 128256) and
    registered the take in sources[]; no PipeWire error.
06-automation-capture (live send autom):     PASS (mechanics, onboard) / DEFERRED (Scarlett + audible)
  - send autom during the take refused with "take-time automation
    capture is not supported; use send play --arm-automation";
    send autom during playback acked {"beat":1.1881,"value":0.5}; an
    armed play pass captured gain 0.75 and pan 0.2 and merged both
    curves into automation at stop.
04-live-document-application (replan):       PASS (mechanics, onboard) / DEFERRED (Scarlett + audible)
  - tempo[0].bpm 120 -> 96 during a recording take left the take
    recording and finalizing; track gain change, bus route swap and
    loop-region change during playback left state playing, no daemon
    error output.
Deferral cause (same pattern as the earlier Variant-B records):     Scarlett
  Solo interfaces are absent from `carma devices` on this machine, and
  the sheets' headphone/instrument audible cues require a human at the
  Scarlett; their acceptance boxes stay open. Unlike the earlier Variant-B
  record, `pipewire: Creation failed` did NOT reproduce on this run:
  real PipeWire playback and capture sessions opened the onboard devices
  and advanced/wrote frames. The blocking cause is the missing Scarlett
  hardware and human audible verification, never a silent skip.
```

Status: headless render PASS; live-path mechanics PASS on onboard real
PipeWire; Scarlett/human audible checks DEFERRED with the exact cause above.
