# Soundbank screen prototype

Pure HTML/CSS prototype for the Soundbank editor. Open `index.html` directly in a browser; no build step or JavaScript is needed.

The screen reuses the app shell top bar without the `Bar`/`Song` mode toggle, and shows a `Back to Lib` header above two panels plus a plugin rack:

- **Selected sound (left):** empty state for a drum soundbank with no selected sound, otherwise the sound's waveform, editable name, tags, `Assign` and `Unassign` actions, a `Pitch detection` control showing detected pitch, `Assign to all available notes` when pitch is defined (pitch + time stretch, visible state only), and the AI prompt field with submit.
- **Current soundbank (right):** editable name, explicit `Drum` / `Pad` type switch, a `Sound lives in` dropdown when the selected sound belongs to several soundbanks, and the assignment surface.
- **Pad soundbanks:** one chromatic octave (`C3–B3`, twelve key tiles) where each key holds one sound across the range. Assigned keys show the sound name and a clear (`×`) button.
- **Drum soundbanks:** eight pads; each pad can hold its own sound, with clear (`×`) buttons on assigned pads.
- **Plugin rack:** large `plugin1`, `plugin2`, `plugin3` slots sized for real CLAP plugin UIs (180px tall, ~220–300px wide, with a title bar and plugin canvas area) and an `Add plugin` (`+`) slot; submitting an AI prompt or clicking `+` shows `plugin4` and a pending-prompt strip in the prototype.
- **Assign selector modal:** Lib-style Soundbank tab with chevron tabs, search, tags, `All / Beats / Pads` filter and soundbank cards; the current soundbank is highlighted.
- **Sound picker modal:** in-memory library sounds with search, tags, waveform and soundbank badge; picking a card assigns it to the clicked pad/key.

Prototype states are reachable with URL fragments: `#pad` (default), `#drum`, `#empty`, `#assign`, `#picker`, `#prompt`. Screenshots are under `screenshots/` at 1440×900 plus 1100×700 and 846×564. Nothing is audible, persisted or connected to a daemon or file.

Implementation captures from the React screen are retained as `09-implementation-soundbank-pad-1440x900.png` and `10-implementation-soundbank-plugin-prompt-1440x900.png`.
