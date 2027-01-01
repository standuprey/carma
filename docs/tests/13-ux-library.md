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
   start empty with a `+` control four bars wide over a 32-bar ruler, and no
   left-side available-bar list. Add `Beat B` for 16 bars and confirm the block
   reads `B x 16` and the next `+` sits at bar 17; add another 16-bar block and
   confirm the ruler extends to 36 bars with horizontal scrolling. Play and
   stop: the playhead advances while playing, with no Chain mode or mixer dock
   controls anywhere.
4. Return to Bar and select `Beat B` from the Beats library: the section name
   and pattern rows update, and the 16-column `Steps` ruler stays aligned with
   the grid; the `# of bars` and `# of divisions per bar` readouts show 4 and
   16. Row pickers list instruments/notes/chords/octaves; arrow keys move,
   Enter activates, and repeated first-letter presses cycle matching entries.

### Step A2 — Lib, Soundbank/Sound and Rec handoff

1. Open Lib and visit `Audio`, `Sounds` and `Soundbank`: search, tags and the
   soundbank `All / Beats / Pads` filter narrow the grid in memory; each card
   has preview and delete buttons; preview shows the toast and stop state.
   Audio lists only non-bass audio (`Rain Loop`, `Vocal Hum`, `Drum Bus`,
   `Guitar Sketch`); recorded bass takes do not appear there.
2. Preview a card, then switch tabs: the preview toast stops.
3. Delete a card: Cancel keeps it; Delete removes it. On Lib/Sounds delete
   `Rust Kick`, then open `Rust Kit` on the Soundbank screen: Pad 1 is empty
   (`Assign sound to Pad 1`), no `Unknown sound` appears, and Pad 2 still shows
   `Rust Snare`.
4. Click a pad soundbank (`Moss Pad`), a drum soundbank (`Rust Kit`), an
   unassigned sound (`Field Snare`) and an audio (`Rain Loop`): `Moss Pad`
   opens the Soundbank screen; `n d` opens Sound with `Moss Chord` selected.
   `Rust Kit` opens Soundbank with no selected sound. `Field Snare` opens Sound
   with an unassigned sound (`n k` shows `New Pad Bank`). `Rain Loop` opens Rec
   with its name and auto-detected chop regions.
5. Back on Lib, use the trailing `+` cells to import an audio and a sound:
   both appear as in-memory cards named from the chosen files.

### Step A3 — Sound, Soundbank and Rec state

1. On the Soundbank screen (`Moss Pad`), rename the bank, switch the multi-bank
   dropdown, assign/unassign a sound and clear a key assignment. Press `n d`
   for the separate Sound screen, rename the sound, and confirm edits persist
   across screens. There is no Sound/Soundbank toggle tab.
2. Click `Pitch detection` on a selected sound and `Assign to all available
   notes`: switch back to Soundbank with `n k`; all 12 keys show the sound.
3. Plugin slots preview fixture plugins with names and component grids
   (`Tape Saturation` → Drive/Tone/Mix knob-selector controls + Output
   monitor; `Room Reverb`; `Soft Clip`). Add a plugin slot on Sound and on
   Soundbank (`plugin4` appears independently on each screen). The pencil icon
   opens **Plugin generation chat** showing the plugin id and name with its
   generating conversation. Sending an AI prompt creates a draft with a stable
   plugin id (`plugin-1`, …) and provisional name `new plugin`, showing
   “Waiting for LLM answer”. Rename via the Plugin name field: the id stays the
   same. Close or `Esc` stops the assistant; the draft row offers Resume chat,
   reopening the same id and messages, and a new prompt appends to that
   conversation.
4. On Rec from the top strip, confirm the Capture/Chop arrow tabs sit in the
   top row beside audio name/Duplicate/Save audio. Capture is active initially
   with Rec/Import, inputs/monitors and + Monitor. Record and Stop (or import
   or open a Lib audio): Chop activates automatically with auto-detected
   regions, `Save chops` and `Cancel`; plugin slots stay visible. Drag region
   handles or edit start/end times, double-click the waveform to place a new
   region and drag handles to extend it, select/remove regions with the list
   or keyboard (`j`/`k`, `x`), and nudge borders with `[`/`]` (0.1s),
   `Shift+[`/`Shift+]` (1s), `Ctrl+[`/`Ctrl+]` (0.01s), `,`/`.` for end.
   Waveform zoom uses the `−`/`+`/`Fit` controls or `z i`, `z o`, `z f`; zoom
   reaches sample level (16 samples visible). Click `Save chops`: Lib/Sounds
   opens with only the new chops and a clearable `New chops` filter. Bass takes
   in Bar do not open Rec on double-click.

### Step A4 — Keyboard, prompts and toasts

1. Press `?`: the Keybindings overlay opens and contains no `/` separators;
   `?` or `Esc` closes it.
2. Sequences: `n b` Bar, `n s` Song, `n l` Lib, `n d` Sound, `n k` Soundbank,
   `n r` Rec, `n g` Settings, `u` Rec undo, Space play/stop. The bottom-right
   toast shows available next keys with actions and clears pending sequences
   after 5 seconds or `Esc`; completed commands show pressed keys + action for
   3 seconds.
3. In Bar, `n b b 1 s 4 t` opens Bar, selects Beats, row 1, enters step entry
   and toggles step 4; the step hint lives in the bottom-right toast, not the
   ruler.
4. In lists/pickers/modals, arrows move, Enter chooses, and typing a first
   letter jumps to the first matching item; pressing the same letter cycles
   matches. Tab/Shift+Tab remain available for every control.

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
carma project_audio show <id>              # one source entry
carma project_audio link drums44           # append {id, audio} project reference
carma project_audio remove <source-id>     # remove one project source
ls media/bass                              # 2026-..._take_1_bar_1.wav etc.

mkdir "$CHECK/standalone"
cp "$CARMA_DATA_DIR/lib/audios/drums44.wav" "$CHECK/standalone/drums44.wav"
cd "$CHECK/standalone"
carma audio split drums44.wav --bar 1 --bpm 120
ls drums44_bar_*.wav                       # standalone slices beside input
```

Expected: `project_audio split` prints `{"sources":[...]}` and leaves the
imported audio unchanged; `project_audio list` prints every project source,
`show <id>` prints one entry and fails naming unknown ids, `link drums44`
appends a `{id,audio}` reference, and `remove <id>` removes the source entry
(and its local WAV) without touching the global audio library. Standalone
`audio split` prints `{"files":[...]}` and leaves the source WAV untouched;
re-running with an existing target fails without overwriting it.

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
`project_audio`, `sound`, `soundbank`, `plugin` and `prompt`
subcommands/options, and `carma help project_audio` lists
`list|show|remove|link|split`.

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

- [ ] Part A: Song/Bar and Lib/Sound/Soundbank/Rec fixture flows work
      (including separate Sound/Soundbank screens, plugin previews/chat, Rec
      Capture→Chop flow and keybindings); Bar edits survive screen
      navigation; deleted sounds clear soundbank assignments; no console errors
      and no backend/file/audio side effects.
- [ ] Part B: import, standalone audio split, project_audio
      list/show/remove/link/split, sound add/set/chop/remove prune,
      Drum/Pad soundbank rules, prompt draft apply, plugin-chain states,
      completions and offline soundbank render pass.
- [ ] Part C: real Scarlett playback check completed or explicitly DEFERRED
      with the missing hardware/PipeWire reason.

All boxes checked or deferred with a named cause = the UX/library run sheet
passes.
