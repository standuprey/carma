# Manual listening test — offline render and stems

This is the human listening sheet for `carma render`. Build a two-track
project — a drum loop and a delayed-tail MIDI voice — render it in all three
formats, and listen to the nine files. No daemon, socket, PipeWire device or
Scarlett is needed: `carma render` reads the project file and writes files
headlessly. Automated checks (determinism, stem-sum bound, ranges, format
validation, cleanup) live in `cargo test`.

## Prerequisites

- Built release binary and test CLAP library, from the repo root:
  `cargo build --release` produces `target/release/carma` and
  `target/release/libtest_clap.so`.
- A player for WAV/OGG/MP3 files (`ffplay`, `mpv`, or any player).
- The drum fixture at `~/Projects/carma/docs/tests/fixtures/drums44.wav`.

All `carma` commands below are the built binary (run from
`target/release` or with it on `PATH`). Projects scaffold into the default
location, `~/.carma/projects/<slug>`.

## Step 0 — scaffold a fresh project

This is a fresh-run sheet: clear this project before scaffolding again
(`carma create` refuses a directory that already holds a project).

```sh
rm -rf ~/.carma/projects/render_check
carma create "Render Check"                  # -> ~/.carma/projects/render_check
cd ~/.carma/projects/render_check
```

## Step 1 — audio track: the drum fixture

```sh
carma import ~/Projects/carma/docs/tests/fixtures/drums44.wav   # source drums44
carma create audio-track --source drums44                       # tracks[0]
carma config set 'tracks[0].name' Drums
carma config set 'tracks[0].channel.gain' '{"value":0.6}'
```

The fixture is a 4-second kick–snare–hat loop; the import converts it to
48 kHz / 24-bit. The 0.6 gain leaves headroom for the MIDI voice in the
mixdown.

## Step 2 — MIDI track: clap-tail

```sh
carma instrument add ~/Projects/carma/target/release/libtest_clap.so \
  --id clap-tail --plugin dev.carma.test-clap-tail
carma create midi-track                                         # tracks[1]
carma config set 'tracks[1].name' Tail
carma config set 'tracks[1].channel.instrument' clap-tail
carma config set 'tracks[1].channel.gain' '{"value":0.5}'
carma config set 'tracks[1].clips[0]' \
  '{"id":"tail-notes","position":{"beats":0},"content":{"type":"midi","notes":[{"at":{"beats":0},"pitch":60,"velocity":100,"gate":{"beats":1}},{"at":{"beats":4},"pitch":67,"velocity":100,"gate":{"beats":1}}]}}'
```

At the scaffold's 120 bpm, beat 0 is 0.0 s and beat 4 is 2.0 s; each note
lasts one beat (0.5 s). `clap-tail` repeats each note once, 1 sec after its
start, at half gain: echoes land at 1.0 s and 3.0 s. The second note is a
higher pitch than the first.

## Step 3 — enable the click (negative check) and render all formats

Leave the metronome enabled: if the render is correct, the click never
appears in any output file.

```sh
carma config set metronome.enabled true
carma render
carma render --format ogg
carma render --format mp3
ls -1 render
```

Expected nine files, each about 4 seconds long:

```text
drums.ogg
drums.mp3
drums.wav
render_check.ogg
render_check.mp3
render_check.wav
tail.ogg
tail.mp3
tail.wav
```

`render_check` is the mixdown (both tracks, named after the project folder);
`drums` and `tail` are the pre-bus per-track stems (each track alone).

## Step 4 — listen to the nine files

Play each file and check its content. For example:

```sh
for f in render/render_check.* render/drums.* render/tail.*; do
  echo "== $f"
  ffplay -autoexit -nodisp -loglevel error "$f"
done
```

Listen for:

- `render_check.<ext>` — both tracks together: the 4-second drum groove
  (kick, snare, hat) plus two clean sine-like plucks at 0 s and 2 s (the
  second one higher). Each pluck repeats 1 second later — at 1 s and 3 s —
  at about half the level. No metronome click, no clipping or crackle.
- `drums.<ext>` — the drum loop alone for 4 seconds: same groove and level
  as in the mixdown, with no plucks and no echoes.
- `tail.<ext>` — the plucks alone: note at 0 s, quieter echo at 1 s; higher
  note at 2 s, quieter echo at 3 s; silence elsewhere. No drums and no
  metronome click.
- Across `wav`, `ogg` and `mp3`: same timing, arrangement and levels. WAV is
  the lossless reference; OGG and MP3 may differ subtly from encoding, but
  must not shift the notes, drop the echoes, add noise or lose the drum
  transients.
- If `tail.*` contains two plain plucks with **no** quieter repeats, the
  MIDI track rendered through the built-in tone double instead of the
  registered `clap-tail` plugin — record that as a failure of the echo check,
  not as an encoding difference.

## Result

```text
wav (render_check / drums / tail):  PASS / FAIL — notes:
ogg (render_check / drums / tail):  PASS / FAIL — notes:
mp3 (render_check / drums / tail):  PASS / FAIL — notes:
clap-tail echoes audible:           PASS / FAIL — notes:
metronome click absent in all 9:    PASS / FAIL — notes:
```
