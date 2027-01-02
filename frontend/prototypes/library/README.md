# Lib screen prototype

Pure HTML/CSS prototype for the Lib screen. Open `index.html` directly in a browser; no build step or JavaScript is needed.

The screen reuses the app shell top bar (brand, transport, `Bar`/`Song`, `Rec`/`Lib`/`Settings`) and shows a centered library panel:

- **Tabs:** arrow-edged chevron tabs for the `Audio → Sounds → Soundbank` flow switch the grid and the tag row (audios feed sounds, sounds feed soundbanks). Each step shows its in-memory sample count.
- **Search and tags:** the search field accepts text and each tab shows its own tag chips. The `soundbanks` tab adds an `All` / `Beats` / `Pads` segmented filter that hides pad or beat soundbanks.
- **Grid:** sample audio, sound and soundbank cells, plus one trailing `+` cell on `Audios` (`Import audio`) and `sounds` (`Import sound`); `soundbanks` has no `+` cell. Sound cells show their soundbank pill or `Unassigned`. Soundbank cells show color, `BEAT`/`PAD` type and sound count.
- **Card actions:** clicking a card opens its editor (`rec-placeholder.html` for audios, `soundbank-placeholder.html` for sounds and soundbanks). Card tags and the direct preview and delete (`X`) buttons sit on the top row; preview highlights the card, shows the `Previewing` toast and turns the play button into a stop button, and the toast has a close (`X`) button.
- **Delete:** the card delete button opens a confirmation dialog with the item name; `Cancel` closes it, `Delete` hides the cell.
- **Placeholders:** `soundbank-placeholder.html` and `rec-placeholder.html` show the minimal target screens with selected sample state and a `Back to Lib` link.

The page is static apart from the CSS-only tab, filter, preview and delete states: search, tag chips and file import do not change the sample data. Nothing is audible, persisted or connected to a daemon or file.

Screenshots are captured from this page under `screenshots/` at 1440×900, 1100×700 and 846×564, covering the three tabs, the soundbank filter, card preview feedback, the delete confirmation and both placeholder screens.
