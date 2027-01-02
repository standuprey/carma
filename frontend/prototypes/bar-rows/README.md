# Bar rows prototype

Pure HTML/CSS prototype for the rebuilt Bar mode, with a tiny inline script only to dismiss open pickers after choosing a note/kit or clicking outside. Open `index.html` directly in a browser; no build step is needed.

- **Sections and rows:** Bar is a vertical stack of sections with an 8px gap. Each section is `Beats` (1+ bars of drums), `Pads` (pad patterns) or `Bass takes`, with a saved-item library column on the left and a header plus content on the right.
- **Library column:** each section keeps its saved beats/pad patterns/takes with the selected item highlighted. The `+` add-row control lives on the `Beats` and `Pads` library banners only; `Bass takes` has no add-row control and there is no bottom add bar. The library is a fixed 130px column with no collapse control.
- **Section header:** `Edit`, `Save`, `Save as new` and `Delete` are text actions on the top right for beat and pad sections; the delete action is confirmed by a dialog in the app. Mute (`M`) and solo (`S`) toggles sit next to them in a different style. Bass takes have `Rec`, `Metronome`, `Delete`, `M` and `S` instead of the pattern actions.
- **Per-note soundbank:** every beat note (`Kick`, `Snare`, `Hat`, `Perc`) and pad note (`Pad 1`–`Pad 4`) has its own color pill and picker. Clicking a note label opens the picker and changes the soundbank only for that note; pad pickers also list installed CLAP instrument fixtures (`Test Counter`, `Test Tail`).
- **Gain and level meters:** each section (Beats, Pads, Bass takes) has one vertical fader next to a slim two-bar segmented green → orange → red level gauge, both to the left of its labels, not per note.
- **Pan:** each beat note has a round pan knob next to its label; pad patterns have one pan knob for the whole section in the header, styled after a DAW mix strip.
- **Bass double-click:** double-clicking a bass take opens Rec with that take selected (the prototype previews the Rec state via the take label / Rec nav control).
- **Timeline controls:** `# of bars` and `# of divisions per bar` stay at the top, with the shared 16-step ruler aligned to the 16 grid columns.

Sample content is fixed and resets on reload. Nothing is audible, persisted or connected to a daemon.

Screenshots are captured under `screenshots/` at 1440×900 and 2560×1440, plus an open per-note soundbank picker.
