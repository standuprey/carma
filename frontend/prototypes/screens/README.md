# Screens prototype

Pure HTML/CSS prototype for the top strip, Song mode and placeholder screens. Open `index.html` directly in a browser; no build step or JavaScript is needed.

- **Top strip:** brand, transport, `Bar/Song` switch, plus `Rec`, `Lib` and `Settings` icon buttons with hover/focus tooltips. `Rec`, `Lib` and `Settings` replace the screen content; the `Bar/Song` switch remains visible on every screen and returns to Song or Bar.
- **Song mode:** three rows (`Beat`, `Pad`, `Bass`) with vertical row labels. Each row lists the available items to compose from and shows the 8-bar sequence blocks. There is no library or soundbank selection.
- **Play:** the transport play/stop control starts and stops the simulated playback feedback; the playhead marks the current bar and sweeps the sequence and the first block pulses.
- **Bar mode:** condensed representation of the existing Bar workspace panels, kept unchanged beneath the new top strip.
- **Placeholders:** `Rec`, `Lib` and `Settings` show a centered title and coming-soon line with the top strip visible.

Sample content is fixed and resets when the page is reloaded. Nothing is audible, persisted or connected to a daemon.

Screenshots are captured under `screenshots/` at 2560×1440 and 1440×900 for Song mode, Bar mode, the Rec placeholder and the Settings placeholder.
