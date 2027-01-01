# Manual run sheet — UX screens and global sound/library CLI

Short human-in-the-loop check of the five-screen frontend and the global
audio/sound/soundbank/plugin/prompt CLI. Part A drives the fixture-backed
browser UI; Part B uses a scratch data root with the fake device surface and
covers the library, bass split, chop, soundbank, plugin-chain and prompt
commands plus an offline soundbank render; Part C is the optional real
Scarlett listening check. The frontend is fixture-only and is not connected
to the CLI or daemon yet, so Part A and Part B are independent checks, not an
end-to-end UI-to-backend flow.

Every check is recorded **PASS / FAIL / DEFERRED** with a line naming the
observed cause. A deferral must name the exact blocking environment quirk or
missing hardware, never a silent skip.

## Prerequisites

- From the repo root: `cargo build --release` produces
  `target/release/carma` and `target/release/libtest_clap.so`; put
  `target/release` on `PATH` or use `carma` from there.
- Frontend dependencies installed (`pnpm --dir frontend install`) and a
  browser able to open <http://localhost:1420>.
- `ffmpeg`/`ffprobe` for the quick WAV checks.
- Part C only: PipeWire running with a Focusrite Scarlett Solo attached.

## Part A — frontend fixture smoke

Start Vite from the repo root:

```sh
pnpm --dir frontend run dev      # http://localhost:1420
```

The accepted prototypes under `frontend/prototypes/` are the visual
reference; this part checks flow and the review fixes, not pixel comparison.

### Step A1 — Song/Bar and shared shell

1. Open the app: Bar is active with Beats, Pads and Bass sections.
2. Toggle a beat step and the Beats mute button; switch to Song and back to
   Bar: the step stays checked and mute stays active.
3. In Song, confirm the three lanes (`Beats`, `Pads (= Beats)`, `Bass takes`)
   start empty with a `+` control four bars wide over a 32-bar ruler. Add
   `Beat B` for 16 bars and confirm the block reads `B x 16` and the next `+`
   sits at bar 17; add another 16-bar block and confirm the ruler extends to 36
   bars with horizontal scrolling. Play and stop: the playhead advances while
   playing, with no Chain mode or mixer dock controls anywhere.
4. Return to Bar and select `Beat B` from the Beats library: the section name and pattern rows update, and the 16-column `Steps` ruler stays aligned with the grid; the `# of bars` and `# of divisions per bar` readouts show 4 and 16. (There is no clickable ruler-length switcher in the current fixtures; timeline length is only changed by the MIDI `timeline.nextLength` binding.)

### Step A2 — Lib, soundbank selection and Rec handoff

1. Open Lib and visit `Audio`, `Sounds` and `Soundbank`: search, tags and the
   soundbank `All / Beats / Pads` filter narrow the grid in memory; each card
   has preview and delete buttons; preview shows the toast and stop state.
2. Preview a card, then switch tabs: the preview toast stops.
3. Delete a card: Cancel keeps it; Delete removes it. On Lib/Sounds delete
   `Rust Kick`, then open Soundbank → `Rust Kit`: Pad 1 is empty (`Assign
   sound to Pad 1`), no `Unknown sound` appears, and Pad 2 still shows
   `Rust Snare`.
4. Click a pad soundbank (`Moss Pad`), a drum soundbank (`Rust Kit`), an
   unassigned sound (`Field Snare`) and an audio (`Rain Loop`): Moss Pad opens
   with its sound selected, Rust Kit opens with no selected sound, Field
   Snare opens with a new Pad bank, and Rain Loop opens Rec with its name.
5. Back on Lib, use the trailing `+` cells to import an audio and a sound:
   both appear as in-memory cards named from the chosen files.

### Step A3 — Soundbank and Rec state

1. In Soundbank (`Moss Pad`), rename the bank, open the Sound screen with
   `n d`, rename the sound, switch the multi-bank dropdown, assign/unassign a
   sound, clear a key assignment, and confirm edits stay in memory while
   switching banks and screens.
2. Click `Pitch detection` on a selected sound and `Assign to all available
   notes`: all 12 keys show the sound (Pad surface).
3. Add a plugin slot on each screen (`plugin4` appears independently) and
   submit an AI prompt on the Sound screen: the field clears and the plugin generation
   chat sidebar opens waiting for an answer; no audio or model call
   occurs.
4. On Rec from the top strip, confirm the Capture → Chop arrow tabs show
   Capture active with Chop locked and the Capture CTAs plus inputs/outputs in
   the header; press Rec and Stop to simulate a recording, import a file,
   rename, Undo, Save audio, and Duplicate. Stopping or importing activates
   Chop automatically with auto-detected regions, Save chops and Cancel; edit
   boundaries via handles or times, double-click the waveform to place a new
   region and drag a handle to extend it, remove a region, then `Save chops`: Lib/Sounds opens with only the new chops and a clearable `New
   chops` filter. Bass takes in Bar do not open Rec on double-click.

Record console errors as FAIL; reloading the page must restore the fixed
fixtures and leave no files or backend catalogs touched.

## Part B — CLI library, split/chop and plugin chains (scratch data)

Run from the repo root so the paths below resolve:

```sh
CHECK=$(mktemp -d)
export CARMA_DATA_DIR="$CHECK/data"
export CARMA_DEVICES=fake
export CARMA_CAPTURE=fake
REPO="$HOME/Projects/carma"
FIXTURE="$REPO/docs/tests/fixtures/drums44.wav"
```

### Step B1 — import, global audio, bass split and chop

```sh
carma create "$CHECK" "UX Library"
cd "$CHECK/ux_library"

carma import "$FIXTURE"                    # global audio drums44 + source {id,audio}
carma audio show drums44                   # frames, path inside lib/audios/
carma project_audio split drums44 --bar 1  # project scope: 2 bass takes at 120 BPM 4/4
carma project_audio list                   # 2 sources with kind bass_take, bar 1..1 and 2..2
carma bass list                            # legacy alias: same 2 bass_take sources
carma project_audio show <id>              # one source entry
carma project_audio link drums44           # append {id, audio} project reference
carma project_audio remove <source-id>     # remove one project source
ls media/bass                              # 2026-..._take_1_bar_1_to_1.wav etc.

mkdir "$CHECK/standalone"
cp "$CARMA_DATA_DIR/lib/audios/drums44.wav" "$CHECK/standalone/drums44.wav"
cd "$CHECK/standalone"
carma audio split drums44.wav --bar 1 --bpm 120
ls drums44_bar_*.wav                       # standalone slices beside input
```

Expected: project split prints `{"sources":[...]}` and leaves the imported
audio unchanged; standalone split prints `{"files":[...]}` and the source WAV
stays untouched. Re-running a standalone split with an existing target fails
without overwriting it.

### Step B2 — sound add/set/chop/remove and soundbank rules

```sh
cd "$CHECK/ux_library"
carma sound add "Kick" "$FIXTURE" --gain 0.8 --note 36
carma sound set kick --gain 0.5 --note 38
carma sound show kick                      # gain 0.5, note 38
carma sound chop drums44 "Snare Chop" --start 0 --end 24000 --id snare_chop
carma audio show drums44                   # source audio metadata unchanged

carma soundbank add "Kit" --type drum --id kit --color blue
carma soundbank assign kit 36 kick --gain 0.7
carma soundbank assign kit 38 snare_chop
carma soundbank add "Pad" --type pad --id pad
carma soundbank assign pad 60 snare_chop
carma soundbank assign pad 67 kick         # expected failure: pad single sound

carma sound remove kick                    # pruned kit key 36
carma soundbank show kit                   # only key 38 remains
```

Expected: the Pad second-sound assignment fails naming `soundbanks` and
`single sound` and leaves the catalog unchanged; removing Kick reports
`{"pruned":[{"bank":"kit","keys":[36]}],"removed":"kick"}` and deletes only
Kick's WAV while other sounds stay independent.

### Step B3 — prompt draft, plugin apply, chain states and offline playback

```sh
cd "$CHECK/ux_library"
cp "$REPO/target/release/libtest_clap.so" "$CHECK/effect.clap"
UI='{"width":240,"height":160,"controls":[{"id":"offset","type":"knob","variant":"continuous","label":"Offset","x":16,"y":16,"param":"offset","min":0.0,"max":1.0,"default":0.1},{"id":"mode","type":"knob","variant":"selector","label":"Mode","x":80,"y":16,"param":"mode","options":["Off","On"],"default":0},{"id":"scope","type":"monitor","label":"Scope","x":16,"y":96,"width":208,"height":48}]}'
carma prompt start --name "Offset Fx" --ui "$UI"
carma prompt message draft-1 --role user "make an offset"
carma prompt show draft-1                  # state discussing, message recorded
carma prompt apply draft-1 --artifact "$CHECK/effect.clap"
carma plugin list                          # offset_fx definition, derived_from null
carma prompt apply draft-1 --artifact "$CHECK/effect.clap"  # fails already applied

carma soundbank plugin add kit --plugin offset_fx --key 38
carma soundbank plugin disable kit plugin1 --key 38   # state ready
carma soundbank plugin enable kit plugin1 --key 38    # state activated
carma soundbank plugin add pad --plugin offset_fx     # global Pad chain, plugin1 activated
carma soundbank plugin add pad --plugin offset_fx --key 60  # fails: pad forbids --key
```

Now render a short MIDI clip through the drum soundbank to check playback
without hardware:

```sh
carma create midi-track
carma config set 'tracks[0].channel.soundbank' kit
CLIP='{"id":"clip-1","position":{"beats":0},"content":{"type":"midi","notes":[{"at":{"beats":0},"pitch":38,"velocity":100,"gate":{"beats":0.5}}]}}'
carma config set 'tracks[0].clips[0]' "$CLIP"
carma render --format wav
ffmpeg -hide_banner -i render/ux_library.wav -af volumedetect -f null - 2>&1 | grep mean_volume
```

Expected: the draft applies once and creates a reusable global plugin; the
second apply fails with no catalog change; the Drum key chain toggles
`activated`/`ready` and the Pad chain rejects `--key`; the offline render
finishes with a non-silent mixdown (not `-91 dB` silence) and writes no
device output. Check `carma completions bash|zsh|fish` mentions `audio`,
`sound`, `soundbank`, `plugin` and `prompt` subcommands/options.

## Part C — real Scarlett playback (optional hardware check)

Only run this part with the Scarlett attached and PipeWire running; otherwise
mark it DEFERRED naming the missing device. Keep the scratch
`CARMA_DATA_DIR="$CHECK/data"` so the real `~/.carma` stays untouched, and
clear the fake capture hooks for the real device surface:

```sh
cd "$CHECK/ux_library"
unset CARMA_DEVICES CARMA_CAPTURE
carma devices                              # note the Scarlett output key/name
carma port bind output out --device "<Scarlett output key or name>"
carma daemon >/dev/null 2>&1 & DAEMON=$!
sleep 0.5
carma send play                            # should play the key-38 clip through Kit
```

Expected: the short snare sample is audible through the Scarlett output (the
offset effect chain is active, so expect the processed sound, not a dry
one-shot). `carma status` reports playing, and `carma send stop` followed by
`kill -INT "$DAEMON"` exits cleanly. Disconnect or bind a different output
only after stopping the daemon.

## Acceptance summary

Mark all passed, failed or deferred:

- [ ] Part A: Song/Bar and Lib/Soundbank/Rec fixture flows work; Bar edits
      survive screen navigation; deleted sounds clear soundbank assignments;
      no console errors and no backend/file/audio side effects.
- [ ] Part B: import, audio split (standalone), project_audio list/show/remove/link/split, sound
      add/set/chop/remove prune, Drum/Pad soundbank rules, prompt draft apply,
      plugin-chain states, completions and offline soundbank render pass.
- [ ] Part C: real Scarlett playback check completed or explicitly DEFERRED
      with the missing hardware/PipeWire reason.

All boxes checked or deferred with a named cause = the UX/library run sheet
passes.
