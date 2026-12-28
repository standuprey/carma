# Rec screen prototype

Pure HTML/CSS prototype for the Rec audio editor. Open `index.html` directly in a browser; no build step or JavaScript is needed. `lib-filtered.html` shows the Lib → Sounds target state after saving chops.

The screen reuses the app shell top bar with `Bar`/`Song` and `Rec`/`Lib`/`Settings` available, and shows a single Rec panel:

- **Header:** editable audio name plus `Duplicate`, `Save` and `Chop` toolbar actions (Undo stays in the app bar). With no audio selected the name, toolbar, AI prompt and plugin rack are disabled; in chop mode Duplicate, Save and Chop are disabled.
- **Capture bar:** `Inputs` chips (including the Scarlett Solo input and a monitor chip), `Rec` toggle and `Import` file control. Nothing is audible, captured or imported to disk.
- **Waveform:** shows the selected in-memory audio and duration; the simulated recording state draws a live cursor and `Recording` pill.
- **Chop mode:** entering chop mode auto-proposes best-effort regions on the waveform, lets each region be selected, renamed by time fields, added or removed, and shows a `Save chops as sounds` action that leads to `lib-filtered.html` (Lib → Sounds with a clearable `New chops` filter).
- **AI prompt and plugin rack:** prompt field, pending-prompt strip, and `plugin1`, `plugin2`, `plugin3`, `+` slots that grow to `plugin4` in the working state. All visible state only.

Prototype states are reachable with URL fragments on `index.html`: empty by default, `#audio`, `#recording`, `#chop`, `#saved`, `#working`. `lib-filtered.html` shows the filtered Sounds target state. Screenshots are under `screenshots/` at 1440×900 plus responsive sizes. Implementation captures from the React screen are retained as `10-implementation-rec-empty-1440x900.png` through `14-implementation-lib-filtered-1440x900.png`.

Nothing is persisted or connected to a daemon, audio device or file.
