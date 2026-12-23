# Design mode panels prototype

Pure HTML/CSS prototype for the Design mode panels. Open `index.html` directly in a browser; no build step or JavaScript is needed.

The page reuses the shell look: top bar, three lane rows (Beat, Pad, Bass), signal gauges, libraries, mixer dock. The Design content is:

- **Shared timeline:** one step ruler above the three lanes with aligned columns. The `Steps` control switches the global timeline length between 1, 4, 8, 16, 32 and 64 (default 16).
- **Beat panel:** variable note rows driven by the selected beat (Beat C includes a Cowbell row). Clicking a cell toggles a hit; adjacent hits stay separate re-triggers.
- **Pad panel:** eight pad rows over the shared timeline. Adjacent active steps on one row visually join into one held bar.
- **Bass panel:** display-only waveform aligned to the shared timeline.
- **Editing:** changing a cell on Beat or Pad shows `Edited` with `Reset`, `Save` and `Save as new`. `Reset` reverts the prototype's checkboxes to the fixture state; `Save as new` reveals the inline name row. Saving itself is not wired in the static prototype.
- **Sizing:** drag the bottom-right corner of the Beat, Pad or Bass lane to resize it vertically (`resize: vertical`). The Beat and Pad `Rows` control switches between Thin, Normal and Thick rows.

Sample content is fixed and resets on reload. Nothing is audible, persisted or connected to a daemon. Library collapse and library `+` actions stay shell-owned and are static here so the shared timeline stays aligned.

Screenshots are captured from this page under `screenshots/` at 2560×1440, 1440×900, 1100×700 and 846×564, including Beat C, dirty / Save as new, Pad B and the 32-step timeline.
