export interface KeybindingEntry {
  keys: string;
  description: string;
}

export interface KeybindingGroup {
  title: string;
  entries: KeybindingEntry[];
}

export const KEYBINDING_GROUPS: KeybindingGroup[] = [
  {
    title: "Global & navigation",
    entries: [
      { keys: "?", description: "Show or hide this keybindings help" },
      { keys: "Esc", description: "Cancel a pending sequence or close the active popover or modal" },
      { keys: "Space", description: "Play or stop the transport" },
      { keys: "n b", description: "Open Bar" },
      { keys: "n s", description: "Open Song" },
      { keys: "n l", description: "Open Lib" },
      { keys: "n d", description: "Open Sound" },
      { keys: "n k", description: "Open Soundbank" },
      { keys: "n r", description: "Open Rec" },
      { keys: "n g", description: "Open Settings" },
      { keys: "u", description: "Undo the last Rec edit" },
    ],
  },
  {
    title: "Lists, pickers and text fields",
    entries: [
      { keys: "↑ ↓ ← →", description: "Move through the focused list or picker" },
      { keys: "← →", description: "Switch between columns in the note picker" },
      { keys: "Enter", description: "Activate the focused item or toggle a focused list checkbox" },
      { keys: "letter", description: "Jump to the next item starting with that letter; repeat to cycle" },
      { keys: "Tab Shift+Tab", description: "Move focus to the next or previous control" },
      { keys: "Esc", description: "Close the focused picker or leave a text field" },
    ],
  },
  {
    title: "Song",
    entries: [
      { keys: "b", description: "Open the add-clip menu for Beats" },
      { keys: "p", description: "Open the add-clip menu for Pads" },
      { keys: "a", description: "Open the add-clip menu for Bass" },
      { keys: "↑ ↓", description: "Choose a bar in the add-clip menu" },
      { keys: "Tab Enter", description: "Set the repeat count and add the clip (Enter on repeat adds)" },
    ],
  },
  {
    title: "Bar",
    entries: [
      { keys: "b", description: "Select the Beats section" },
      { keys: "p", description: "Select the Pads section" },
      { keys: "a", description: "Select the Bass section" },
      { keys: "1 – 9", description: "Select row 1–9 in the active beat or pad section" },
      { keys: "j k", description: "Move the active row down or up" },
      { keys: "s <n> t", description: "Toggle step n in the active row (e.g. s 4 t, s 1 2 t)" },
      { keys: "r", description: "Open the note or instrument picker for the active row" },
      { keys: "c", description: "Open the soundbank or kit picker for the active row" },
      { keys: "m o", description: "Mute or solo the active section" },
      { keys: "+ -", description: "Raise or lower the active section gain" },
      { keys: "> <", description: "Pan the active section right or left" },
      { keys: "[ ]", description: "Select the previous or next library item" },
      { keys: "x", description: "Delete the selected library item" },
      { keys: "w v", description: "Save the active beat or pad to its slot or as a new slot" },
    ],
  },
  {
    title: "Lib",
    entries: [
      { keys: "1 2 3", description: "Switch to Audio, Sounds or Soundbank tab" },
      { keys: "Slash", description: "Focus the library search field" },
      { keys: "i", description: "Import a file on the Audio or Sounds tab" },
      { keys: "f", description: "Focus the first card" },
      { keys: "p", description: "Preview the focused or first card" },
      { keys: "x", description: "Delete the focused or first card" },
      { keys: "t", description: "Focus the first tag filter" },
      { keys: "c", description: "Clear the active sound filter" },
      { keys: "b", description: "Cycle the Soundbank filter All → Beats → Pads" },
    ],
  },
  {
    title: "Soundbank",
    entries: [
      { keys: "h", description: "Back to Lib" },
      { keys: "e", description: "Focus the selected sound name" },
      { keys: "b", description: "Focus the soundbank name" },
      { keys: "a", description: "Assign the selected sound to a soundbank" },
      { keys: "u", description: "Unassign the selected sound from the current soundbank" },
      { keys: "p", description: "Run pitch detection on the selected sound" },
      { keys: "t", description: "Assign the detected sound to all available notes" },
      { keys: "o d", description: "Set the soundbank type to Drum" },
      { keys: "o p", description: "Set the soundbank type to Pad" },
      { keys: "i", description: "Focus the AI prompt" },
      { keys: "x", description: "Clear the assignment on the focused key or pad" },
      { keys: "m", description: "Add a plugin slot on the current page" },
    ],
  },
  {
    title: "Rec",
    entries: [
      { keys: "h", description: "Back to Lib" },
      { keys: "e", description: "Focus the audio name" },
      { keys: "y", description: "Duplicate the current audio" },
      { keys: "s", description: "Save the audio, or save selected chops while chopping" },
      { keys: "c", description: "Enter chop mode" },
      { keys: "r", description: "Start or stop recording" },
      { keys: "1 2", description: "Toggle Input 1 or Input 2" },
      { keys: "m", description: "Add a monitor" },
      { keys: "i", description: "Import an audio file" },
      { keys: "a", description: "Focus the AI prompt" },
      { keys: "p", description: "Add a plugin slot" },
      { keys: "z i", description: "Zoom the waveform in" },
      { keys: "z o", description: "Zoom the waveform out" },
      { keys: "z f", description: "Fit the waveform" },
      { keys: "n", description: "Add a chop region while chopping" },
      { keys: "j k", description: "Select the next or previous chop while chopping" },
      { keys: "x", description: "Remove the active chop while chopping" },
      { keys: "[ ]", description: "Move the active chop start left or right by 0.1s" },
      { keys: "shift+[ ]", description: "Move the active chop start left or right by 1s" },
      { keys: "ctrl+[ ]", description: "Move the active chop start left or right by 0.01s" },
      { keys: ", .", description: "Move the active chop end left or right by 0.1s" },
      { keys: "Esc", description: "Cancel chop mode" },
    ],
  },
  {
    title: "Mold step",
    entries: [
      { keys: "[ ]", description: "Move the Mold selection start left or right by 0.1s" },
      { keys: "shift+[ ]", description: "Move the Mold selection start left or right by 1s" },
      { keys: "ctrl+[ ]", description: "Move the Mold selection start left or right by 0.01s" },
      { keys: ", .", description: "Move the Mold selection end left or right by 0.1s" },
    ],
  },
];
