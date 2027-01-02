# Rec wav operations prototype

Pure HTML/CSS prototype for the revised Rec audio flow and the Sound view wav operations editor. Open `index.html` or `sound.html` directly in a browser; no build step or JavaScript is needed. State is selected with URL fragments.

## Rec (`index.html`)

The Rec flow header shows `1 Capture`, `2 Wav`, `3 Chop`:

- `1 Capture` — unchanged capture inputs, Rec/Import and waveform. Empty Rec and recording keep `2 Wav` and `3 Chop` disabled; with an audio present both are available.
- `2 Wav` — enabled only when an audio exists and is not recording. Selecting it shows the waveform with a selected range band and handles, and operation buttons under the waveform: `Normalize`, `Gain`, `Fade`, `Trim`, `Reverse`, `Pitch shift`, `Time stretch`, `Formula`. No selection disables every operation button; a selection enables them. Clicking a button marks it active and shows only its param form under the buttons with the fixed selection range (`Start frame` / `End frame` = frames of the selected range) and an `Apply` button. Normalize/Gain/Fade/Pitch shift/Time stretch/Formula show their param form with `Apply`; Trim and Reverse have no params and apply immediately from their button (no form/Apply).
- Fragments: empty by default, `#audio`, `#recording`, `#wav` (selection, no active op), `#wav-noselect`, `#wav-normalize`, `#wav-gain`, `#wav-fade`, `#wav-pitch`, `#wav-stretch`, `#wav-formula`, `#wav-error` (indexed failure, audio unchanged), `#wav-updated` (updated waveform/duration, selection kept, buttons still enabled), `#chop`.
- `Apply` is one operation only and applies to the selected range; on success the waveform/duration update, the selection stays, and Undo is available. No applied/confirmation text is shown. `Cancel` returns to Capture without changing audio.
- `3 Chop` — renumbered from `2 Chop`; auto-detected regions, region fields, `Save chops` and `Cancel` stay as shipped.

## Sound (`sound.html`)

The Sound screen's `Selected sound` panel shows the waveform + duration, and the `Edit waveform` control next to `Assign` / `Unassign`. Opening it puts the same operation buttons directly under the waveform with the same selection/active-form/`Apply` behavior; the editor closes with `Cancel` without changing the sound. Fragments: default closed, `#sound-editor`, `#sound-noselect`, `#sound-normalize`, `#sound-gain`, `#sound-fade`, `#sound-pitch`, `#sound-stretch`, `#sound-formula`, `#sound-error`, `#sound-updated` (updated waveform, selection kept).

No `Name` field and no `Slice`, `Mix` or `Replace` operations: naming and slicing belong to `3 Chop`.

Nothing is persisted or connected to a daemon, audio device or file. The React implementation runs the operation through the platform seam with a deterministic in-memory browser fallback.

## Screenshots

Under `screenshots/` at 1440×900 plus 1100×700 and 846×564 responsive captures.
