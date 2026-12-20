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
CLIP=$(cat <<'JSON'
{
  "id": "tail-notes",
  "position": { "beats": 0 },
  "content": {
    "type": "midi",
    "notes": [
      { "at": { "beats": 0 }, "pitch": 60, "velocity": 100, "gate": { "beats": 1 } },
      { "at": { "beats": 4 }, "pitch": 67, "velocity": 100, "gate": { "beats": 1 } },
      { "at": { "beats": 7 }, "pitch": 72, "velocity": 100, "gate": { "beats": 1 } }
    ]
  }
}
JSON
)
carma config set 'tracks[1].clips[0]' "$CLIP"
carma config get 'tracks[1].clips[0].content.type'   # must print "midi"
```

At the scaffold's 120 bpm, the notes sit at 0.0 s, 2.0 s and 3.5 s; each
lasts one beat (0.5 s). `clap-tail` repeats each note once, 1 sec after its
start, at half gain: echoes land at 1.0 s, 3.0 s and 4.5 s. The pitches rise
from note to note. The last note starts at 3.5 s — inside the 4-second drum
clip — and its delayed echo plays at 4.5 s..5.0 s, after the drum clip ends:
the natural-end render must run past the 4 s content end to include it.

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

Expected nine files, each about 5 seconds (≈239999 frames):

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
`drums` and `tail` are the pre-bus per-track stems (each track alone). The
natural-end range grows past the 4 s drum clip so the last delayed echo is
not cut off, so the `drums` files carry about 1 s of trailing silence after
the loop.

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
  (kick, snare, hat) plus three clean sine-like plucks at 0 s, 2 s and
  3.5 s, rising in pitch. Each pluck repeats 1 second later — at 1 s, 3 s
  and 4.5 s — at about half the level. The last echo at 4.5 s..5.0 s plays
  after the drums stop: the file must keep going past the 4 s drum clip to
  include it, never cut off at 4 s. No metronome click, no clipping or
  crackle.
- `drums.<ext>` — the drum loop alone for the first 4 seconds, then about
  1 second of trailing silence matching the mixdown's length: same groove
  and level as in the mixdown, with no plucks and no echoes.
- `tail.<ext>` — the plucks alone: notes at 0 s, 2 s and 3.5 s, with their
  quieter echoes at 1 s, 3 s and 4.5 s; the 4.5 s echo is the last sound and
  would be cut if the render stopped at the drum clip's 4 s end. Silence
  elsewhere; no drums and no metronome click.
- Across `wav`, `ogg` and `mp3`: same timing, arrangement, length and
  levels. WAV is the lossless reference; OGG and MP3 may differ subtly from
  encoding, but must not shift the notes, cut the 4.5 s echo, add noise or
  lose the drum transients.
- If `tail.*` has plain plucks with **no** quieter repeats, the MIDI track
  rendered through the built-in tone double instead of the registered
  `clap-tail` plugin — that is a failure of the echo check, not an encoding
  difference.
