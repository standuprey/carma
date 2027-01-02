# Keyboard keybindings

carma uses Neovim-style multi-key sequences in normal mode. Press the keys in
order (for example `n s` opens Song, and `n b b 1 s 4 t` selects the first
Beats row and toggles step 4). A small indicator shows the pending prefix;
`Esc` clears it.

Press `?` anywhere outside a text field to show the keybindings overlay, and
`?` or `Esc` to close it.

Pending sequence hints, available next keys and completed-action feedback
(keys pressed plus the action performed) appear in a toast at the bottom right.
Pending hints clear after 5 seconds or with `Esc`; completed action feedback
clears after 3 seconds.

Text fields, search boxes and native selects keep their normal typing behavior;
`Esc` leaves the field or closes the enclosing popover/modal. `Tab` and
`Shift+Tab` move focus between controls.

## Global and navigation

| Keys | Action |
| --- | --- |
| `?` | Show or hide the keybindings help |
| `Esc` | Cancel a pending sequence or close the active popover or modal |
| `Space` | Play or stop the transport |
| `n b` | Open Bar |
| `n s` | Open Song |
| `n l` | Open Lib |
| `n d` | Open Sound |
| `n k` | Open Soundbank |
| `n r` | Open Rec |
| `n g` | Open Settings |
| `u` | Undo the last Rec edit |

## Lists, pickers and text fields

| Keys | Action |
| --- | --- |
| `↑` `↓` `←` `→` | Move through the focused list or picker |
| `←` `→` | Switch between columns in the note picker |
| `Enter` | Activate the focused item or toggle a focused list checkbox |
| first letter | Jump to the next item whose visible name starts with that letter; press the same letter again to cycle through matching items |
| `Tab` `Shift+Tab` | Move focus to the next or previous control |
| `Esc` | Close the focused picker or leave a text field |

This applies to Bar library lists and note/kit pickers, Lib cards, tags and
filters, Soundbank pad grids and assignment modals, Rec chop regions, plugin
slot lists, and the Song add-clip menu's bar select.

## Song

| Keys | Action |
| --- | --- |
| `b` | Open the add-clip menu for Beats |
| `p` | Open the add-clip menu for Pads |
| `a` | Open the add-clip menu for Bass |
| `↑` `↓` | Choose a bar in the add-clip menu |
| `Tab` `Enter` | Set the repeat count and add the clip (`Enter` on the repeat field adds) |

## Bar

| Keys | Action |
| --- | --- |
| `b` | Select the Beats section |
| `p` | Select the Pads section |
| `a` | Select the Bass section |
| `1` – `9` | Select row 1–9 in the active beat or pad section |
| `j` `k` | Move the active row down or up |
| `s <n> t` | Toggle step `n` in the active row (`s 4 t`, `s 1 2 t`) |
| `r` | Open the note/instrument picker for the active row |
| `c` | Open the soundbank/kit picker for the active row |
| `m` `o` | Mute or solo the active section |
| `+` `-` | Raise or lower the active section gain |
| `>` `<` | Pan the active section right or left |
| `[` `]` | Select the previous or next library item |
| `x` | Delete the selected library item |
| `w` `v` | Save the active beat/pad to its slot or as a new slot |

Example matching the navigation chain: `n b b 1 s 4 t` opens Bar, selects the
Beats section, selects row 1, enters step mode, chooses step 4 and toggles it.

## Lib

| Keys | Action |
| --- | --- |
| `1` `2` `3` | Switch to Audio, Sounds or Soundbank tab |
| Slash | Focus the library search field |
| `i` | Import a file on the Audio or Sounds tab |
| `f` | Focus the first card |
| `p` | Preview the focused or first card |
| `x` | Delete the focused or first card |
| `t` | Focus the first tag filter |
| `c` | Clear the active sound filter |
| `b` | Cycle the Soundbank filter All → Beats → Pads |

## Soundbank

| Keys | Action |
| --- | --- |
| `h` | Back to Lib |
| `e` | Focus the selected sound name |
| `b` | Focus the soundbank name |
| `a` | Assign the selected sound to a soundbank |
| `u` | Unassign the selected sound from the current soundbank |
| `p` | Run pitch detection on the selected sound |
| `t` | Assign the detected sound to all available notes |
| `o d` | Set the soundbank type to Drum |
| `o p` | Set the soundbank type to Pad |
| `i` | Focus the AI prompt |
| `x` | Clear the assignment on the focused key or pad |
| `m` | Add a plugin slot on the current page |

## Rec

| Keys | Action |
| --- | --- |
| `h` | Back to Lib |
| `e` | Focus the audio name |
| `y` | Duplicate the current audio |
| `s` | Save the audio, or save selected chops while chopping |
| `c` | Enter chop mode |
| `r` | Start or stop recording |
| `1` `2` | Toggle Input 1 or Input 2 |
| `m` | Add a monitor |
| `i` | Import an audio file |
| `a` | Focus the AI prompt |
| `p` | Add a plugin slot |
| `z i` | Zoom the waveform in (`+` also works) |
| `z o` | Zoom the waveform out (`-` also works) |
| `z f` | Fit the waveform (`0` also works) |
| `n` | Add a chop region while chopping |
| `j` `k` | Select the next or previous chop while chopping |
| `x` | Remove the active chop while chopping |
| `[` `]` | Move the active chop start left or right by 0.1s |
| `Shift+[` `Shift+]` | Move the active chop start left or right by 1s |
| `Ctrl+[` `Ctrl+]` | Move the active chop start left or right by 0.01s |
| `,` `.` | Move the active chop end left or right by 0.1s |
| `[` `]` | Move the Mold selection start left or right by 0.1s |
| `Shift+[` `Shift+]` | Move the Mold selection start left or right by 1s |
| `Ctrl+[` `Ctrl+]` | Move the Mold selection start left or right by 0.01s |
| `,` `.` | Move the Mold selection end left or right by 0.1s |
| `Esc` | Cancel chop mode |
