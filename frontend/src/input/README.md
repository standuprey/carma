# Frontend control input

The frontend maps keyboard and MIDI control-surface input to the same semantic
commands in `commands.ts`. The desktop host listens to hardware MIDI input and
emits normalized `midi-control` events; mapping happens here.

## Default MIDI profile

Notes start at C2 (36); velocity 0 is ignored as a note off.

| Note | Number | Command |
|---|---:|---|
| C2 | 36 | toggle play/stop |
| C#2 | 37 | Bar mode |
| D2 | 38 | Song mode |
| D#2 | 39 | previous beat |
| E2 | 40 | next beat |
| F2 | 41 | previous pad |
| F#2 | 42 | next pad |
| G2 | 43 | previous bass take |
| G#2 | 44 | next bass take |
| A2 | 45 | next timeline length |
| A#2 | 46 | cycle beat row thickness |
| B2 | 47 | cycle pad row thickness |
| C3 | 48 | save selected beat |
| C#3 | 49 | reset selected beat |
| D3 | 50 | save selected pad |
| D#3 | 51 | reset selected pad |

## Keyboard

Neovim-style multi-key sequences are registered through `keymap.tsx`, with the
full reference in `keybindings.md` at the repository root and in the `?`
overlay. Lists and pickers use `RovingList`: arrows move, Enter activates, and
typing a first letter jumps to matching items (repeat to cycle). Native
controls remain reachable with Tab, Enter and Space. Step grids use roving
tabindex: arrows move between cells, Home/End jump to the row ends, and Space
toggles the focused step. Space on a non-interactive area toggles play/stop.
