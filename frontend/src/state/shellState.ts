import {
  STEPS_PER_BAR,
  cloneRows,
  createInitialFixtures,
  nextItemLabel,
  songLength,
  type BeatPattern,
  type Fixtures,
  type Mode,
  type PadPattern,
  type Screen,
  type Section,
  type SongClip,
  type TimelineRow,
} from "./fixtures";
import {
  createInitialLibrary,
  createInitialLibraryView,
  deleteLibraryAudio,
  deleteLibrarySound,
  deleteLibrarySoundbank,
  importLibraryAudio,
  importLibrarySound,
  resolveSoundbankTarget,
  type LibrarySelection,
  type LibrarySoundbank,
  type LibraryState,
  type LibraryTarget,
  type LibraryTab,
  type LibraryViewState,
  type SoundbankType,
} from "./library";
import {
  addRecPluginSlot,
  addRecRegion,
  applyRecAudio,
  cancelRecChop,
  createInitialRecState,
  duplicateRecAudio,
  enterRecChop,
  importRecAudio,
  openRecWav,
  recAudioFromLibraryAudio,
  removeRecPluginSlot,
  removeRecRegion,
  renameRecAudio,
  saveRecAudio,
  saveRecChops,
  toggleRecRecording,
  undoRecAudio,
  updateRecRegion,
  type RecChopRegion,
  type RecState,
} from "./rec";
import { PROVISIONAL_PLUGIN_NAME, nextPluginDraftId, type PluginDraft } from "./drafts";
import {
  DEFAULT_PLUGIN_SLOTS,
  PAD_KEY_NOTES,
  addBankEditorEntries,
  collectBankSoundIds,
  createInitialSoundbankEditor,
  defaultSoundbankName,
  detectSoundPitch,
  emptyKeyAssignments,
  emptyPadAssignments,
  nextPluginSlotName,
  uniqueNewBankId,
  type SoundbankAssignmentTarget,
  type SoundbankEditorState,
} from "./soundbank";

export { STEPS_PER_BAR, TICK_MS } from "./fixtures";

export interface QueueState {
  beat: string | null;
  pad: string | null;
  bass: string | null;
}

export interface ShellState {
  fixtures: Fixtures;
  library: LibraryState;
  libraryView: LibraryViewState;
  soundbank: SoundbankEditorState;
  rec: RecState;
  pluginDrafts: Record<string, PluginDraft>;
  pluginNames: Record<string, string>;
  librarySelection: LibrarySelection;
  selection: Record<Section, string>;
  screen: Screen;
  lastMode: Mode;
  mode: Mode;
  playing: boolean;
  playOrigin: Mode | null;
  bar: number;
  step: number;
  queued: QueueState;
}

export type ShellAction =
  | { type: "select"; section: Section; id: string }
  | { type: "setMode"; mode: Mode }
  | { type: "openScreen"; screen: Screen }
  | { type: "openLibrarySoundbank"; target: LibraryTarget }
  | { type: "openLibraryAudio"; id: string }
  | { type: "setLibrary"; library: LibraryState }
  | { type: "importLibraryAudio"; name: string }
  | { type: "importLibrarySound"; name: string }
  | { type: "deleteLibraryAudio"; id: string }
  | { type: "deleteLibrarySound"; id: string }
  | { type: "deleteLibrarySoundbank"; id: string }
  | { type: "selectSoundbank"; id: string }
  | { type: "renameSound"; id: string; name: string }
  | { type: "soundApplyWav"; id: string; waveform: string; duration: string }
  | { type: "renameSoundbank"; name: string }
  | { type: "setSoundbankType"; bankType: SoundbankType }
  | { type: "assignSound"; target: SoundbankAssignmentTarget; soundId: string }
  | { type: "clearAssignment"; target: SoundbankAssignmentTarget }
  | { type: "unassignSelectedSound" }
  | { type: "detectPitch"; soundId: string }
  | { type: "assignSelectedSoundToAllNotes" }
  | { type: "addPluginSlot"; scope?: "bank" | "sound" }
  | { type: "removePluginSlot"; slot: string; scope?: "bank" | "sound" }
  | { type: "submitPrompt"; prompt: string; scope?: "bank" | "sound" }
  | { type: "clearPrompt"; scope?: "bank" | "sound" }
  | { type: "renamePlugin"; id: string; name: string }
  | { type: "setLibraryTab"; tab: LibraryTab }
  | { type: "clearLibrarySoundFilter" }
  | { type: "recStartOrStop" }
  | { type: "recImportAudio"; name: string }
  | { type: "recRename"; name: string }
  | { type: "recDuplicate" }
  | { type: "recSave" }
  | { type: "recUndo" }
  | { type: "recEnterChop" }
  | { type: "recCancelChop" }
  | { type: "recOpenWav" }
  | { type: "recApplyWav"; waveform: string; duration: string; durationSeconds: number }
  | { type: "recAddRegion"; at?: number }
  | { type: "recUpdateRegion"; id: string; patch: Partial<Pick<RecChopRegion, "start" | "end" | "selected">> }
  | { type: "recRemoveRegion"; id: string }
  | { type: "recSaveChops" }
  | { type: "recAddPluginSlot" }
  | { type: "recRemovePluginSlot"; slot: string }
  | { type: "recSubmitPrompt"; prompt: string }
  | { type: "recClearPrompt" }
  | { type: "togglePlay" }
  | { type: "tick" }
  | { type: "createBeat" }
  | { type: "createPad" }
  | { type: "saveBeat"; beat: BeatPattern }
  | { type: "savePad"; pad: PadPattern }
  | { type: "addNamedBeat"; name: string; notes: TimelineRow[] }
  | { type: "addNamedPad"; name: string; rows: TimelineRow[] }
  | { type: "addBass"; name: string }
  | { type: "addSongClip"; section: Section; itemId: string; repeat: number }
  | { type: "renameBeat"; id: string; name: string }
  | { type: "renamePad"; id: string; name: string }
  | { type: "renameBass"; id: string; name: string }
  | { type: "deleteBeat"; id: string }
  | { type: "deletePad"; id: string }
  | { type: "deleteBass"; id: string }
  | { type: "reset" };

function emptyQueue(): QueueState {
  return { beat: null, pad: null, bass: null };
}

function nextSongClip(song: ShellState["fixtures"]["song"], itemId: string, repeat: number): SongClip {
  const used = new Set([...song.beat, ...song.pad, ...song.bass].map((clip) => clip.id));
  let index = song.beat.length + song.pad.length + song.bass.length + 1;
  while (used.has(`clip-${index}`)) index += 1;
  return {
    id: `clip-${index}`,
    itemId,
    repeat: Math.max(1, Math.trunc(repeat) || 1),
  };
}

export function createInitialState(): ShellState {
  const library = createInitialLibrary();
  return {
    fixtures: createInitialFixtures(),
    library,
    libraryView: createInitialLibraryView(),
    soundbank: createInitialSoundbankEditor(library),
    rec: createInitialRecState(),
    pluginDrafts: {},
    pluginNames: {},
    librarySelection: { soundId: null, soundbankId: null, audioId: null },
    selection: { beat: "beat-a", pad: "pad-a", bass: "bass-1" },
    screen: "bar",
    lastMode: "bar",
    mode: "bar",
    playing: false,
    playOrigin: null,
    bar: 0,
    step: 0,
    queued: emptyQueue(),
  };
}

function stopPlayback(state: ShellState): ShellState {
  return { ...state, playing: false, playOrigin: null, bar: 0, step: 0, queued: emptyQueue() };
}

function selectItem(state: ShellState, section: Section, id: string): ShellState {
  const selection = { ...state.selection, [section]: id };
  const shouldQueue = state.screen === "song" && state.playing && state.playOrigin === "song";
  return {
    ...state,
    selection,
    queued: shouldQueue ? { ...state.queued, [section]: id } : state.queued,
  };
}

function createNamedBeat(state: ShellState, name: string, notes: TimelineRow[]): ShellState {
  const label = nextItemLabel(state.fixtures.beats);
  const beat: BeatPattern = {
    id: `beat-${label.toLowerCase()}`,
    label,
    name,
    notes: cloneRows(notes),
  };
  return {
    ...state,
    fixtures: { ...state.fixtures, beats: [...state.fixtures.beats, beat] },
    selection: { ...state.selection, beat: beat.id },
    mode: "bar",
  };
}

function createNamedPad(state: ShellState, name: string, rows: TimelineRow[]): ShellState {
  const label = nextItemLabel(state.fixtures.pads);
  const pad: PadPattern = {
    id: `pad-${label.toLowerCase()}`,
    label,
    name,
    rows: cloneRows(rows),
  };
  return {
    ...state,
    fixtures: { ...state.fixtures, pads: [...state.fixtures.pads, pad] },
    selection: { ...state.selection, pad: pad.id },
    mode: "bar",
  };
}

function createBeat(state: ShellState): ShellState {
  const current = state.fixtures.beats.find((beat) => beat.id === state.selection.beat) ?? state.fixtures.beats[0];
  return createNamedBeat(state, `Beat ${nextItemLabel(state.fixtures.beats)}`, current.notes);
}

function createPad(state: ShellState): ShellState {
  const current = state.fixtures.pads.find((pad) => pad.id === state.selection.pad) ?? state.fixtures.pads[0];
  return createNamedPad(state, `Pad ${nextItemLabel(state.fixtures.pads)}`, current.rows);
}

function saveBeat(state: ShellState, beat: BeatPattern): ShellState {
  const saved = { ...beat, notes: cloneRows(beat.notes) };
  return {
    ...state,
    fixtures: {
      ...state.fixtures,
      beats: state.fixtures.beats.map((item) => (item.id === saved.id ? saved : item)),
    },
  };
}

function savePad(state: ShellState, pad: PadPattern): ShellState {
  const saved = { ...pad, rows: cloneRows(pad.rows) };
  return {
    ...state,
    fixtures: {
      ...state.fixtures,
      pads: state.fixtures.pads.map((item) => (item.id === saved.id ? saved : item)),
    },
  };
}

function addBass(state: ShellState, name: string): ShellState {
  let count = state.fixtures.bassTakes.length + 1;
  const used = new Set(state.fixtures.bassTakes.map((take) => take.id));
  while (used.has(`bass-${count}`)) count += 1;
  const label = nextItemLabel(state.fixtures.bassTakes);
  const take = { id: `bass-${count}`, label, name, waveform: state.fixtures.bassTakes[0].waveform };
  const withTake = {
    ...state,
    fixtures: { ...state.fixtures, bassTakes: [...state.fixtures.bassTakes, take] },
  };
  return selectItem(withTake, "bass", take.id);
}

function renameBeat(state: ShellState, id: string, name: string): ShellState {
  return {
    ...state,
    fixtures: {
      ...state.fixtures,
      beats: state.fixtures.beats.map((item) => (item.id === id ? { ...item, name } : item)),
    },
  };
}

function renamePad(state: ShellState, id: string, name: string): ShellState {
  return {
    ...state,
    fixtures: {
      ...state.fixtures,
      pads: state.fixtures.pads.map((item) => (item.id === id ? { ...item, name } : item)),
    },
  };
}

function renameBass(state: ShellState, id: string, name: string): ShellState {
  return {
    ...state,
    fixtures: {
      ...state.fixtures,
      bassTakes: state.fixtures.bassTakes.map((item) => (item.id === id ? { ...item, name } : item)),
    },
  };
}

function deleteItem(state: ShellState, section: Section, id: string): ShellState {
  const items = section === "beat" ? state.fixtures.beats : section === "pad" ? state.fixtures.pads : state.fixtures.bassTakes;
  if (items.length <= 1) return state;
  const remaining = items.filter((item) => item.id !== id);
  const replacement = remaining.some((item) => item.id === state.selection[section])
    ? state.selection[section]
    : remaining[0].id;
  const song = {
    ...state.fixtures.song,
    [section]: state.fixtures.song[section].map((clip) =>
      clip.itemId === id ? { ...clip, itemId: replacement } : clip,
    ),
  };
  const fixtures =
    section === "beat"
      ? { ...state.fixtures, beats: remaining as typeof state.fixtures.beats, song }
      : section === "pad"
        ? { ...state.fixtures, pads: remaining as typeof state.fixtures.pads, song }
        : { ...state.fixtures, bassTakes: remaining as typeof state.fixtures.bassTakes, song };
  const queued = state.queued[section] === id ? { ...state.queued, [section]: null } : state.queued;
  return {
    ...state,
    fixtures,
    queued,
    selection: { ...state.selection, [section]: replacement },
  };
}

function deleteBeat(state: ShellState, id: string): ShellState {
  return deleteItem(state, "beat", id);
}

function deletePad(state: ShellState, id: string): ShellState {
  return deleteItem(state, "pad", id);
}

function deleteBass(state: ShellState, id: string): ShellState {
  return deleteItem(state, "bass", id);
}

function tick(state: ShellState): ShellState {
  if (!state.playing) return state;
  let step = state.step + 1;
  let bar = state.bar;
  let fixtures = state.fixtures;
  let queued = state.queued;
  if (step >= STEPS_PER_BAR) {
    step = 0;
    bar = (bar + 1) % songLength(fixtures);
    if (queued.beat || queued.pad || queued.bass) {
      const song = { ...fixtures.song };
      (["beat", "pad", "bass"] as Section[]).forEach((section) => {
        const id = queued[section];
        if (id) {
          song[section] = [...song[section], nextSongClip(song, id, 1)];
        }
      });
      fixtures = { ...fixtures, song };
      queued = emptyQueue();
    }
  }
  return { ...state, step, bar, fixtures, queued };
}

function ensureCurrentBank(state: ShellState): ShellState {
  const currentId = state.librarySelection.soundbankId;
  const current = currentId
    ? state.library.soundbanks.soundbanks.find((bank) => bank.id === currentId) ?? null
    : null;
  if (current) {
    if (!state.soundbank.keysByBank[current.id]) {
      return { ...state, soundbank: addBankEditorEntries(state.soundbank, current.id) };
    }
    return state;
  }

  const id = uniqueNewBankId(state.library.soundbanks.soundbanks);
  const bank: LibrarySoundbank = {
    id,
    name: defaultSoundbankName("pad"),
    type: "pad",
    color: "#6aa7e8",
    soundIds: [],
    tags: ["pad"],
  };
  const library: LibraryState = {
    ...state.library,
    soundbanks: {
      ...state.library.soundbanks,
      soundbanks: [...state.library.soundbanks.soundbanks, bank],
    },
  };
  return {
    ...state,
    library,
    soundbank: addBankEditorEntries(state.soundbank, id),
    librarySelection: { ...state.librarySelection, soundbankId: id },
  };
}

function syncBankSoundIds(state: ShellState, bankId: string): ShellState {
  const bank = state.library.soundbanks.soundbanks.find((item) => item.id === bankId);
  if (!bank) return state;
  const keys = state.soundbank.keysByBank[bankId] ?? emptyKeyAssignments();
  const pads = state.soundbank.padsByBank[bankId] ?? emptyPadAssignments();
  const soundIds =
    bank.type === "pad" ? collectBankSoundIds(keys, {}) : collectBankSoundIds({}, pads);
  return {
    ...state,
    library: {
      ...state.library,
      soundbanks: {
        ...state.library.soundbanks,
        soundbanks: state.library.soundbanks.soundbanks.map((bank) =>
          bank.id === bankId ? { ...bank, soundIds } : bank,
        ),
      },
    },
  };
}

function renameSound(state: ShellState, id: string, name: string): ShellState {
  return {
    ...state,
    library: {
      ...state.library,
      sounds: {
        ...state.library.sounds,
        sounds: state.library.sounds.sounds.map((sound) => (sound.id === id ? { ...sound, name } : sound)),
      },
    },
  };
}

function renameSoundbank(state: ShellState, name: string): ShellState {
  const ensured = ensureCurrentBank(state);
  const bankId = ensured.librarySelection.soundbankId;
  if (!bankId) return ensured;
  return {
    ...ensured,
    library: {
      ...ensured.library,
      soundbanks: {
        ...ensured.library.soundbanks,
        soundbanks: ensured.library.soundbanks.soundbanks.map((bank) =>
          bank.id === bankId ? { ...bank, name } : bank,
        ),
      },
    },
  };
}

function setSoundbankType(state: ShellState, bankType: SoundbankType): ShellState {
  const ensured = ensureCurrentBank(state);
  const bankId = ensured.librarySelection.soundbankId;
  if (!bankId) return ensured;
  const updated = {
    ...ensured,
    library: {
      ...ensured.library,
      soundbanks: {
        ...ensured.library.soundbanks,
        soundbanks: ensured.library.soundbanks.soundbanks.map((bank) => {
          if (bank.id !== bankId) return bank;
          const name = bank.name === defaultSoundbankName(bank.type) ? defaultSoundbankName(bankType) : bank.name;
          const tags = bank.name === defaultSoundbankName(bank.type) ? (bankType === "pad" ? ["pad"] : ["drums"]) : bank.tags;
          return { ...bank, type: bankType, name, tags };
        }),
      },
    },
  };
  return syncBankSoundIds(updated, bankId);
}

function assignSound(state: ShellState, target: SoundbankAssignmentTarget, soundId: string): ShellState {
  const ensured = ensureCurrentBank(state);
  const bankId = ensured.librarySelection.soundbankId;
  if (!bankId) return ensured;
  let editor = ensured.soundbank;
  if (target.kind === "key") {
    editor = {
      ...editor,
      keysByBank: {
        ...editor.keysByBank,
        [bankId]: { ...(editor.keysByBank[bankId] ?? emptyKeyAssignments()), [target.note]: soundId },
      },
    };
  } else {
    editor = {
      ...editor,
      padsByBank: {
        ...editor.padsByBank,
        [bankId]: { ...(editor.padsByBank[bankId] ?? emptyPadAssignments()), [String(target.index)]: soundId },
      },
    };
  }
  return syncBankSoundIds({ ...ensured, soundbank: editor }, bankId);
}

function clearAssignment(state: ShellState, target: SoundbankAssignmentTarget): ShellState {
  const bankId = state.librarySelection.soundbankId;
  if (!bankId) return state;
  let editor = state.soundbank;
  if (target.kind === "key") {
    editor = {
      ...editor,
      keysByBank: {
        ...editor.keysByBank,
        [bankId]: { ...(editor.keysByBank[bankId] ?? emptyKeyAssignments()), [target.note]: null },
      },
    };
  } else {
    editor = {
      ...editor,
      padsByBank: {
        ...editor.padsByBank,
        [bankId]: { ...(editor.padsByBank[bankId] ?? emptyPadAssignments()), [String(target.index)]: null },
      },
    };
  }
  return syncBankSoundIds({ ...state, soundbank: editor }, bankId);
}

function unassignSelectedSound(state: ShellState): ShellState {
  const bankId = state.librarySelection.soundbankId;
  const soundId = state.librarySelection.soundId;
  if (!bankId || !soundId) return state;
  const keys = state.soundbank.keysByBank[bankId] ?? emptyKeyAssignments();
  const pads = state.soundbank.padsByBank[bankId] ?? emptyPadAssignments();
  const clearedKeys = Object.fromEntries(
    Object.entries(keys).map(([note, assigned]) => [note, assigned === soundId ? null : assigned]),
  );
  const clearedPads = Object.fromEntries(
    Object.entries(pads).map(([index, assigned]) => [index, assigned === soundId ? null : assigned]),
  );
  const editor: SoundbankEditorState = {
    ...state.soundbank,
    keysByBank: { ...state.soundbank.keysByBank, [bankId]: clearedKeys },
    padsByBank: { ...state.soundbank.padsByBank, [bankId]: clearedPads },
  };
  return syncBankSoundIds({ ...state, soundbank: editor }, bankId);
}

function detectPitch(state: ShellState, soundId: string): ShellState {
  const sound = state.library.sounds.sounds.find((item) => item.id === soundId);
  if (!sound) return state;
  return {
    ...state,
    soundbank: {
      ...state.soundbank,
      pitchBySound: { ...state.soundbank.pitchBySound, [soundId]: detectSoundPitch(sound) },
    },
  };
}

function assignSelectedSoundToAllNotes(state: ShellState): ShellState {
  const soundId = state.librarySelection.soundId;
  if (!soundId) return state;
  if (!state.soundbank.pitchBySound[soundId]) return state;
  const ensured = ensureCurrentBank(state);
  const bankId = ensured.librarySelection.soundbankId;
  if (!bankId) return ensured;
  const bank = ensured.library.soundbanks.soundbanks.find((item) => item.id === bankId);
  if (!bank || bank.type !== "pad") return ensured;
  const keys = Object.fromEntries(PAD_KEY_NOTES.map((note) => [note, soundId]));
  const editor: SoundbankEditorState = {
    ...ensured.soundbank,
    keysByBank: { ...ensured.soundbank.keysByBank, [bankId]: keys },
  };
  return syncBankSoundIds({ ...ensured, soundbank: editor }, bankId);
}

function addPluginSlot(state: ShellState, scope: "bank" | "sound" = "bank"): ShellState {
  if (scope === "sound") {
    const soundId = state.librarySelection.soundId;
    if (!soundId) return state;
    const slots = state.soundbank.pluginSlotsBySound[soundId] ?? [...DEFAULT_PLUGIN_SLOTS];
    const updated = [...slots, nextPluginSlotName(slots)];
    return {
      ...state,
      soundbank: {
        ...state.soundbank,
        pluginSlotsBySound: { ...state.soundbank.pluginSlotsBySound, [soundId]: updated },
      },
    };
  }
  const ensured = ensureCurrentBank(state);
  const bankId = ensured.librarySelection.soundbankId;
  if (!bankId) return ensured;
  const slots = ensured.soundbank.pluginSlotsByBank[bankId] ?? [...DEFAULT_PLUGIN_SLOTS];
  const updated = [...slots, nextPluginSlotName(slots)];
  return {
    ...ensured,
    soundbank: {
      ...ensured.soundbank,
      pluginSlotsByBank: { ...ensured.soundbank.pluginSlotsByBank, [bankId]: updated },
    },
  };
}

function removePluginSlot(state: ShellState, slot: string, scope: "bank" | "sound" = "bank"): ShellState {
  if (scope === "sound") {
    const soundId = state.librarySelection.soundId;
    if (!soundId) return state;
    const slots = state.soundbank.pluginSlotsBySound[soundId] ?? [...DEFAULT_PLUGIN_SLOTS];
    if (!slots.includes(slot)) return state;
    return {
      ...state,
      soundbank: {
        ...state.soundbank,
        pluginSlotsBySound: {
          ...state.soundbank.pluginSlotsBySound,
          [soundId]: slots.filter((name) => name !== slot),
        },
      },
    };
  }
  const ensured = ensureCurrentBank(state);
  const bankId = ensured.librarySelection.soundbankId;
  if (!bankId) return ensured;
  const slots = ensured.soundbank.pluginSlotsByBank[bankId] ?? [...DEFAULT_PLUGIN_SLOTS];
  if (!slots.includes(slot)) return ensured;
  return {
    ...ensured,
    soundbank: {
      ...ensured.soundbank,
      pluginSlotsByBank: {
        ...ensured.soundbank.pluginSlotsByBank,
        [bankId]: slots.filter((name) => name !== slot),
      },
    },
  };
}

function appendDraftMessage(
  drafts: Record<string, PluginDraft>,
  existingId: string | null,
  prompt: string,
): { drafts: Record<string, PluginDraft>; draftId: string } {
  if (existingId && drafts[existingId]) {
    const existing = drafts[existingId];
    return {
      drafts: {
        ...drafts,
        [existingId]: {
          ...existing,
          messages: [...existing.messages, { role: "user", content: prompt }],
          waiting: true,
        },
      },
      draftId: existingId,
    };
  }
  const id = nextPluginDraftId(drafts);
  const draft: PluginDraft = {
    id,
    name: PROVISIONAL_PLUGIN_NAME,
    messages: [{ role: "user", content: prompt }],
    waiting: true,
  };
  return { drafts: { ...drafts, [id]: draft }, draftId: id };
}

function submitPrompt(state: ShellState, prompt: string, scope: "bank" | "sound" = "bank"): ShellState {
  const trimmed = prompt.trim();
  if (!trimmed) return state;
  if (scope === "sound") {
    const soundId = state.librarySelection.soundId;
    if (!soundId) return state;
    const existingId = state.soundbank.draftIdBySound[soundId] ?? null;
    const next = appendDraftMessage(state.pluginDrafts, existingId, trimmed);
    return {
      ...state,
      pluginDrafts: next.drafts,
      soundbank: {
        ...state.soundbank,
        draftIdBySound: { ...state.soundbank.draftIdBySound, [soundId]: next.draftId },
      },
    };
  }
  const ensured = ensureCurrentBank(state);
  const bankId = ensured.librarySelection.soundbankId;
  if (!bankId) return ensured;
  const existingId = ensured.soundbank.draftIdByBank[bankId] ?? null;
  const next = appendDraftMessage(ensured.pluginDrafts, existingId, trimmed);
  return {
    ...ensured,
    pluginDrafts: next.drafts,
    soundbank: {
      ...ensured.soundbank,
      draftIdByBank: { ...ensured.soundbank.draftIdByBank, [bankId]: next.draftId },
    },
  };
}

function stopDraft(state: ShellState, draftId: string | null): ShellState {
  if (!draftId) return state;
  const draft = state.pluginDrafts[draftId];
  if (!draft || !draft.waiting) return state;
  return {
    ...state,
    pluginDrafts: { ...state.pluginDrafts, [draftId]: { ...draft, waiting: false } },
  };
}

function clearPrompt(state: ShellState, scope: "bank" | "sound" = "bank"): ShellState {
  const draftId =
    scope === "sound"
      ? state.librarySelection.soundId
        ? state.soundbank.draftIdBySound[state.librarySelection.soundId] ?? null
        : null
      : state.librarySelection.soundbankId
        ? state.soundbank.draftIdByBank[state.librarySelection.soundbankId] ?? null
        : null;
  return stopDraft(state, draftId);
}

function submitRecPrompt(state: ShellState, prompt: string): ShellState {
  if (!state.rec.audio) return state;
  const trimmed = prompt.trim();
  if (!trimmed) return state;
  const next = appendDraftMessage(state.pluginDrafts, state.rec.audio.draftId, trimmed);
  return {
    ...state,
    pluginDrafts: next.drafts,
    rec: { ...state.rec, audio: { ...state.rec.audio, draftId: next.draftId } },
  };
}

function clearRecPrompt(state: ShellState): ShellState {
  if (!state.rec.audio?.draftId) return state;
  return stopDraft(state, state.rec.audio.draftId);
}

function renamePlugin(state: ShellState, id: string, name: string): ShellState {
  const draft = state.pluginDrafts[id];
  if (draft) {
    return {
      ...state,
      pluginDrafts: { ...state.pluginDrafts, [id]: { ...draft, name } },
    };
  }
  return { ...state, pluginNames: { ...state.pluginNames, [id]: name } };
}

export function reducer(state: ShellState, action: ShellAction): ShellState {
  switch (action.type) {
    case "select":
      return selectItem(state, action.section, action.id);
    case "setMode": {
      if (state.mode === action.mode && state.screen === action.mode) return state;
      const next = { ...state, mode: action.mode, lastMode: action.mode, screen: action.mode };
      if (state.playing && action.mode === "song" && state.playOrigin === "bar") {
        return stopPlayback(next);
      }
      return next;
    }
    case "openScreen": {
      if (state.screen === action.screen) return state;
      if (action.screen === "bar" || action.screen === "song") {
        return reducer(state, { type: "setMode", mode: action.screen });
      }
      if (action.screen === "rec") {
        return {
          ...stopPlayback(state),
          screen: "rec",
          rec: createInitialRecState(),
          librarySelection: { ...state.librarySelection, audioId: null },
        };
      }
      return { ...stopPlayback(state), screen: action.screen };
    }
    case "openLibrarySoundbank": {
      const target = resolveSoundbankTarget(state.library, action.target);
      return {
        ...stopPlayback(state),
        screen: action.target.kind === "sound" ? "sound" : "soundbank",
        librarySelection: { ...target, audioId: null },
      };
    }
    case "openLibraryAudio": {
      const audio = state.library.audios.audios.find((item) => item.id === action.id);
      return {
        ...stopPlayback(state),
        screen: "rec",
        rec: audio
          ? { audio: recAudioFromLibraryAudio(audio), saved: true, history: [], wavOpen: false }
          : createInitialRecState(),
        librarySelection: { ...state.librarySelection, audioId: action.id },
      };
    }
    case "setLibrary": {
      const validSounds = new Set(action.library.sounds.sounds.map((sound) => sound.id));
      let soundbank = state.soundbank;
      const fresh =
        action.library.soundbanks.soundbanks.some((bank) => !soundbank.keysByBank[bank.id])
          ? createInitialSoundbankEditor(action.library)
          : null;
      if (fresh) {
        soundbank = {
          ...soundbank,
          keysByBank: { ...soundbank.keysByBank, ...fresh.keysByBank },
          padsByBank: { ...soundbank.padsByBank, ...fresh.padsByBank },
          pluginSlotsByBank: { ...soundbank.pluginSlotsByBank, ...fresh.pluginSlotsByBank },
          draftIdByBank: { ...soundbank.draftIdByBank, ...fresh.draftIdByBank },
          pitchBySound: { ...soundbank.pitchBySound, ...fresh.pitchBySound },
          pluginSlotsBySound: { ...soundbank.pluginSlotsBySound, ...fresh.pluginSlotsBySound },
          draftIdBySound: { ...soundbank.draftIdBySound, ...fresh.draftIdBySound },
        };
      }
      const prune = (assignments: Record<string, string | null>) =>
        Object.fromEntries(
          Object.entries(assignments).map(([key, soundId]) => [
            key,
            soundId && validSounds.has(soundId) ? soundId : null,
          ]),
        );
      const keepValid = <T,>(entries: Record<string, T>) =>
        Object.fromEntries(Object.entries(entries).filter(([soundId]) => validSounds.has(soundId)));
      soundbank = {
        ...soundbank,
        keysByBank: Object.fromEntries(
          Object.entries(soundbank.keysByBank).map(([bankId, assignments]) => [bankId, prune(assignments)]),
        ),
        padsByBank: Object.fromEntries(
          Object.entries(soundbank.padsByBank).map(([bankId, assignments]) => [bankId, prune(assignments)]),
        ),
        pluginSlotsBySound: keepValid(soundbank.pluginSlotsBySound),
        draftIdBySound: keepValid(soundbank.draftIdBySound),
        pitchBySound: keepValid(soundbank.pitchBySound),
      };
      return {
        ...state,
        library: action.library,
        soundbank,
      };
    }
    case "importLibraryAudio":
      return { ...state, library: importLibraryAudio(state.library, action.name).library };
    case "importLibrarySound":
      return { ...state, library: importLibrarySound(state.library, action.name).library };
    case "deleteLibraryAudio": {
      const library = deleteLibraryAudio(state.library, action.id);
      const librarySelection =
        state.librarySelection.audioId === action.id
          ? { ...state.librarySelection, audioId: null }
          : state.librarySelection;
      return { ...state, library, librarySelection };
    }
    case "deleteLibrarySound": {
      const library = deleteLibrarySound(state.library, action.id);
      const librarySelection =
        state.librarySelection.soundId === action.id
          ? { ...state.librarySelection, soundId: null }
          : state.librarySelection;
      const clearSound = (assignments: Record<string, string | null>) =>
        Object.fromEntries(
          Object.entries(assignments).map(([key, soundId]) => [key, soundId === action.id ? null : soundId]),
        );
      const clearBanks = (banks: Record<string, Record<string, string | null>>) =>
        Object.fromEntries(Object.entries(banks).map(([bankId, assignments]) => [bankId, clearSound(assignments)]));
      const { [action.id]: _removedPitch, ...pitchBySound } = state.soundbank.pitchBySound;
      const { [action.id]: _removedSlots, ...pluginSlotsBySound } = state.soundbank.pluginSlotsBySound;
      const { [action.id]: _removedDraft, ...draftIdBySound } = state.soundbank.draftIdBySound;
      const soundbank: SoundbankEditorState = {
        ...state.soundbank,
        pitchBySound,
        keysByBank: clearBanks(state.soundbank.keysByBank),
        padsByBank: clearBanks(state.soundbank.padsByBank),
        pluginSlotsBySound,
        draftIdBySound,
      };
      return { ...state, library, librarySelection, soundbank };
    }
    case "deleteLibrarySoundbank": {
      const library = deleteLibrarySoundbank(state.library, action.id);
      const librarySelection =
        state.librarySelection.soundbankId === action.id
          ? { ...state.librarySelection, soundbankId: null }
          : state.librarySelection;
      return { ...state, library, librarySelection };
    }
    case "selectSoundbank": {
      const bank = state.library.soundbanks.soundbanks.find((item) => item.id === action.id);
      if (!bank) return state;
      return { ...state, librarySelection: { ...state.librarySelection, soundbankId: bank.id } };
    }
    case "renameSound":
      return renameSound(state, action.id, action.name);
    case "soundApplyWav":
      return {
        ...state,
        library: {
          ...state.library,
          sounds: {
            ...state.library.sounds,
            sounds: state.library.sounds.sounds.map((sound) =>
              sound.id === action.id
                ? { ...sound, waveform: action.waveform, duration: action.duration }
                : sound,
            ),
          },
        },
      };
    case "renameSoundbank":
      return renameSoundbank(state, action.name);
    case "setSoundbankType":
      return setSoundbankType(state, action.bankType);
    case "assignSound":
      return assignSound(state, action.target, action.soundId);
    case "clearAssignment":
      return clearAssignment(state, action.target);
    case "unassignSelectedSound":
      return unassignSelectedSound(state);
    case "detectPitch":
      return detectPitch(state, action.soundId);
    case "assignSelectedSoundToAllNotes":
      return assignSelectedSoundToAllNotes(state);
    case "addPluginSlot":
      return addPluginSlot(state, action.scope);
    case "removePluginSlot":
      return removePluginSlot(state, action.slot, action.scope);
    case "submitPrompt":
      return submitPrompt(state, action.prompt, action.scope);
    case "clearPrompt":
      return clearPrompt(state, action.scope);
    case "renamePlugin":
      return renamePlugin(state, action.id, action.name);
    case "setLibraryTab":
      return {
        ...state,
        libraryView: {
          ...state.libraryView,
          tab: action.tab,
          soundIdFilter: action.tab === state.libraryView.tab ? state.libraryView.soundIdFilter : null,
          filterLabel: action.tab === state.libraryView.tab ? state.libraryView.filterLabel : null,
        },
      };
    case "clearLibrarySoundFilter":
      return {
        ...state,
        libraryView: { ...state.libraryView, soundIdFilter: null, filterLabel: null },
      };
    case "recStartOrStop":
      return { ...state, rec: toggleRecRecording(state.rec, state.library) };
    case "recImportAudio": {
      const result = importRecAudio(state.rec, state.library, action.name);
      return { ...state, rec: result.rec, library: result.library };
    }
    case "recRename":
      return { ...state, rec: renameRecAudio(state.rec, action.name) };
    case "recDuplicate":
      return { ...state, rec: duplicateRecAudio(state.rec, state.library) };
    case "recSave": {
      const result = saveRecAudio(state.rec, state.library);
      return { ...state, rec: result.rec, library: result.library };
    }
    case "recUndo":
      return { ...state, rec: undoRecAudio(state.rec) };
    case "recEnterChop":
      return { ...state, rec: enterRecChop(state.rec) };
    case "recCancelChop":
      return { ...state, rec: cancelRecChop(state.rec) };
    case "recOpenWav":
      return { ...state, rec: openRecWav(state.rec) };
    case "recApplyWav":
      return { ...state, rec: applyRecAudio(state.rec, action) };
    case "recAddRegion":
      return { ...state, rec: addRecRegion(state.rec, action.at) };
    case "recUpdateRegion":
      return { ...state, rec: updateRecRegion(state.rec, action.id, action.patch) };
    case "recRemoveRegion":
      return { ...state, rec: removeRecRegion(state.rec, action.id) };
    case "recSaveChops": {
      const result = saveRecChops(state.rec, state.library);
      if (result.soundIds.length === 0) return state;
      return {
        ...stopPlayback(state),
        rec: result.rec,
        library: result.library,
        screen: "lib",
        libraryView: { tab: "sounds", soundIdFilter: result.soundIds, filterLabel: "New chops" },
      };
    }
    case "recAddPluginSlot":
      return { ...state, rec: addRecPluginSlot(state.rec) };
    case "recRemovePluginSlot":
      return { ...state, rec: removeRecPluginSlot(state.rec, action.slot) };
    case "recSubmitPrompt":
      return submitRecPrompt(state, action.prompt);
    case "recClearPrompt":
      return clearRecPrompt(state);
    case "togglePlay":
      if (state.screen !== "bar" && state.screen !== "song") return state;
      if (state.playing) return stopPlayback(state);
      return { ...state, playing: true, playOrigin: state.mode, bar: 0, step: 0, queued: emptyQueue() };
    case "tick":
      return tick(state);
    case "createBeat":
      return createBeat(state);
    case "createPad":
      return createPad(state);
    case "saveBeat":
      return saveBeat(state, action.beat);
    case "savePad":
      return savePad(state, action.pad);
    case "addNamedBeat":
      return createNamedBeat(state, action.name, action.notes);
    case "addNamedPad":
      return createNamedPad(state, action.name, action.rows);
    case "addBass":
      return addBass(state, action.name);
    case "addSongClip": {
      const song = {
        ...state.fixtures.song,
        [action.section]: [
          ...state.fixtures.song[action.section],
          nextSongClip(state.fixtures.song, action.itemId, action.repeat),
        ],
      };
      return { ...state, fixtures: { ...state.fixtures, song } };
    }
    case "renameBeat":
      return renameBeat(state, action.id, action.name);
    case "renamePad":
      return renamePad(state, action.id, action.name);
    case "renameBass":
      return renameBass(state, action.id, action.name);
    case "deleteBeat":
      return deleteBeat(state, action.id);
    case "deletePad":
      return deletePad(state, action.id);
    case "deleteBass":
      return deleteBass(state, action.id);
    case "reset":
      return createInitialState();
    default:
      return state;
  }
}
