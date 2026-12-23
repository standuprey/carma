# Beat-making shell prototype

Pure HTML/CSS shell prototype for the beat-making frontend. Open `index.html` directly in a browser; no build step or JavaScript is needed.

The page has three lane sections (beat, pad, bass), each pairing its library with the Design editor or the 8-bar chain lane. Visible controls are CSS-only state toggles:

- Play toggles the simulated transport and animated playheads.
- Design / Chain switches the lane content.
- Library items select the current pattern or take per row and flash the audition bars.
- Beat and pad `+` open the Add beat / Add pad views (library search/tags, chopper or pad and pattern placeholder areas, Back, Create); Create returns to the shell. Bass `+` opens the native audio file picker.
- The library chevron stays in the header, points left when expanded and right when collapsed, and collapses the library horizontally to a labeled rail; libraries start expanded on wide windows and collapsed at 1080px wide or narrower.
- Each lane section has a stereo signal gauge between its library and editor/lane.
- The gear icon at the top right is the settings entry point.

Sample content is fixed and resets when the page is reloaded. Nothing is audible, persisted or connected to a daemon.

Screenshots are captured from this page under `screenshots/` at 2560×1440, 1440×900, 1100×700 and 846×564, including the Add beat and Add pad views.
