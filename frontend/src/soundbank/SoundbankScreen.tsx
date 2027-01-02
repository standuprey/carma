import { useEffect, useState, type Dispatch, type FormEvent } from "react";
import { ChevronLeft, Pencil } from "lucide-react";
import type { ShellAction, ShellState } from "../state/shellState";
import {
  DEFAULT_PLUGIN_SLOTS,
  DRUM_PAD_COUNT,
  PAD_KEY_NOTES,
  defaultSoundbankName,
  type PadKeyNote,
  type SoundbankAssignmentTarget,
} from "../state/soundbank";
import { SoundbankAssignModal, SoundPickerModal } from "./SoundbankModals";
import PluginSlotCard from "../components/PluginSlotCard";
import { pluginForSlot } from "../components/pluginFixtures";
import type { PluginDraft } from "../state/drafts";
import { useKeymap } from "../input/keymap";
import RovingList from "../input/RovingList";
import AiDiscussionSidebar from "../components/AiDiscussionSidebar";
import SoundWaveform from "./SoundWaveform";
import WavOperationsPanel from "../rec/WavOperationsPanel";
import { useWavEditor } from "../rec/useWavEditor";
import { parseDurationLabel } from "../state/wav";
import "../components/pluginSlots.css";
import "./soundbank.css";

interface SoundbankScreenProps {
  state: ShellState;
  dispatch: Dispatch<ShellAction>;
}

export default function SoundbankScreen({ state, dispatch }: SoundbankScreenProps) {
  const { library, librarySelection, soundbank: editor } = state;
  const view = state.screen === "sound" ? "sound" : "soundbank";
  const pluginScope = view === "sound" ? "sound" : "bank";
  const [assignOpen, setAssignOpen] = useState(false);
  const [pickerTarget, setPickerTarget] = useState<SoundbankAssignmentTarget | null>(null);
  const [prompt, setPrompt] = useState("");
  const [discussionSlot, setDiscussionSlot] = useState<string | null>(null);
  const [draftOpen, setDraftOpen] = useState(false);
  const [wavEditing, setWavEditing] = useState(false);

  const selectedSound = librarySelection.soundId
    ? library.sounds.sounds.find((sound) => sound.id === librarySelection.soundId) ?? null
    : null;
  useEffect(() => {
    setWavEditing(false);
  }, [selectedSound?.id, view]);
  const wavEditor = useWavEditor({
    media: selectedSound?.media ?? "",
    waveform: selectedSound?.waveform ?? "",
    durationSeconds: selectedSound ? parseDurationLabel(selectedSound.duration) : 0,
    enabled: view === "sound" && wavEditing && Boolean(selectedSound),
    keymap: view === "sound" && wavEditing && Boolean(selectedSound),
    resetKey: `${view}:${selectedSound?.id ?? "none"}:${wavEditing ? "open" : "closed"}`,
    onApplied: (result) => {
      if (selectedSound) {
        dispatch({
          type: "soundApplyWav",
          id: selectedSound.id,
          waveform: result.waveform,
          duration: result.duration,
        });
      }
    },
  });
  const currentBank = librarySelection.soundbankId
    ? library.soundbanks.soundbanks.find((bank) => bank.id === librarySelection.soundbankId) ?? null
    : null;
  const bankId = currentBank?.id ?? null;
  const bankName = currentBank?.name ?? defaultSoundbankName("pad");
  const bankType = currentBank?.type ?? "pad";
  const bankColor = currentBank?.color ?? "#6aa7e8";
  const keys = bankId ? editor.keysByBank[bankId] ?? {} : {};
  const pads = bankId ? editor.padsByBank[bankId] ?? {} : {};
  const pluginSlots =
    view === "sound"
      ? selectedSound
        ? editor.pluginSlotsBySound[selectedSound.id] ?? [...DEFAULT_PLUGIN_SLOTS]
        : [...DEFAULT_PLUGIN_SLOTS]
      : bankId
        ? editor.pluginSlotsByBank[bankId] ?? [...DEFAULT_PLUGIN_SLOTS]
        : [...DEFAULT_PLUGIN_SLOTS];
  const draftId =
    view === "sound"
      ? selectedSound
        ? editor.draftIdBySound[selectedSound.id] ?? null
        : null
      : bankId
        ? editor.draftIdByBank[bankId] ?? null
        : null;
  const draft: PluginDraft | null = draftId ? state.pluginDrafts[draftId] ?? null : null;
  const pitch = selectedSound ? editor.pitchBySound[selectedSound.id] ?? null : null;
  const discussionPlugin = discussionSlot ? pluginForSlot(discussionSlot) : null;
  const assignedToCurrentBank = Boolean(selectedSound && currentBank?.soundIds.includes(selectedSound.id));
  const banksContainingSound = selectedSound
    ? library.soundbanks.soundbanks.filter((bank) => bank.soundIds.includes(selectedSound.id))
    : [];
  const currentBankInContaining = Boolean(
    currentBank && banksContainingSound.some((bank) => bank.id === currentBank.id),
  );

  const soundName = (soundId: string | null | undefined) =>
    soundId ? library.sounds.sounds.find((sound) => sound.id === soundId)?.name ?? "Unknown sound" : null;

  const pickerAssignedSoundId = (() => {
    if (!pickerTarget) return null;
    if (pickerTarget.kind === "key") return keys[pickerTarget.note] ?? null;
    return pads[String(pickerTarget.index)] ?? null;
  })();

  const submitPrompt = (event: FormEvent<HTMLFormElement>) => {
    event.preventDefault();
    if (!prompt.trim()) return;
    dispatch({ type: "submitPrompt", prompt, scope: pluginScope });
    setPrompt("");
    setDiscussionSlot(null);
    setDraftOpen(true);
  };

  const closeAssign = () => setAssignOpen(false);
  const closePicker = () => setPickerTarget(null);

  useKeymap([
    { keys: ["h"], label: "Back to Lib", run: () => dispatch({ type: "openScreen", screen: "lib" }) },
    {
      keys: ["e"],
      label: "Focus sound name",
      run: () => {
        const input = document.querySelector<HTMLInputElement>('.sb-screen input[aria-label="Sound name"]:not(:disabled)');
        input?.focus();
      },
    },
    { keys: ["b"], label: "Focus soundbank name", run: () => document.querySelector<HTMLInputElement>('.sb-screen input[aria-label="Soundbank name"]')?.focus() },
    { keys: ["a"], label: "Assign sound to a soundbank", run: () => { if (selectedSound && !assignOpen) setAssignOpen(true); } },
    { keys: ["u"], label: "Unassign selected sound", run: () => { if (assignedToCurrentBank) dispatch({ type: "unassignSelectedSound" }); } },
    { keys: ["p"], label: "Run pitch detection", run: () => { if (selectedSound) dispatch({ type: "detectPitch", soundId: selectedSound.id }); } },
    {
      keys: ["t"],
      label: "Assign to all available notes",
      run: () => {
        if (selectedSound && pitch && bankType === "pad") dispatch({ type: "assignSelectedSoundToAllNotes" });
      },
    },
    { keys: ["o", "d"], label: "Set soundbank type to Drum", run: () => dispatch({ type: "setSoundbankType", bankType: "drum" }) },
    { keys: ["o", "p"], label: "Set soundbank type to Pad", run: () => dispatch({ type: "setSoundbankType", bankType: "pad" }) },
    { keys: ["i"], label: "Focus AI prompt", run: () => document.querySelector<HTMLInputElement>('.sb-screen input[aria-label="AI prompt"]')?.focus() },
    {
      keys: ["x"],
      label: "Clear key or pad assignment",
      run: () => {
        const active = document.activeElement;
        if (!(active instanceof HTMLElement)) return;
        const key = active.closest(".key");
        if (key) {
          key.querySelector<HTMLButtonElement>(".key-clear")?.click();
          return;
        }
        const pad = active.closest(".pad-tile");
        pad?.querySelector<HTMLButtonElement>(".pad-clear")?.click();
      },
    },
    { keys: ["m"], label: `Add ${view} plugin slot`, run: () => dispatch({ type: "addPluginSlot", scope: pluginScope }) },
    ...(assignOpen || pickerTarget
      ? [{
          keys: ["escape"],
          label: assignOpen ? "Close assign dialog" : "Close sound picker",
          run: () => {
            if (assignOpen) closeAssign();
            else if (pickerTarget) closePicker();
          },
        }]
      : []),
  ]);

  return (
    <main className="sb-screen" aria-label="Soundbank screen">
      <div className="sb-header">
        <button
          type="button"
          className="back-link"
          aria-label="Back to Lib"
          title="Back to Lib"
          onClick={() => dispatch({ type: "openScreen", screen: "lib" })}
        >
          <ChevronLeft size={13} aria-hidden="true" />
        </button>
        <h1 className="screen-title">{view === "sound" ? "Sound" : "Soundbank"}</h1>
      </div>

      <div className="sb-shell">
        <div className="sb-columns single">
          {view === "sound" && (
          <section className="panel sound-panel" aria-label="Selected sound">
            <header className="panel-head">
              <h2>Selected sound</h2>
              {selectedSound ? (
                assignedToCurrentBank && currentBank ? (
                  <span className="panel-state assigned">
                    <i className="kit-dot" style={{ background: currentBank.color }} />
                    In {currentBank.name}
                  </span>
                ) : (
                  <span className="panel-state empty">Unassigned</span>
                )
              ) : (
                <span className="panel-state empty">No sound selected</span>
              )}
            </header>

            {selectedSound ? (
              <>
                <SoundWaveform
                  sound={selectedSound}
                  selection={wavEditing ? wavEditor.selection : null}
                  onSelectionChange={wavEditing ? wavEditor.setSelection : undefined}
                />
                {wavEditing && (
                  <div className="sound-wav-editor">
                    <WavOperationsPanel
                      editor={wavEditor}
                      subject="Sound"
                      headSummary="selection"
                      onCancel={() => setWavEditing(false)}
                    />
                  </div>
                )}
                <div className="sound-body">
                  <label className="field">
                    <span className="field-label">Sound name</span>
                    <input
                      className="text-input"
                      type="text"
                      value={selectedSound.name}
                      aria-label="Sound name"
                      onChange={(event) =>
                        dispatch({ type: "renameSound", id: selectedSound.id, name: event.target.value })
                      }
                    />
                  </label>
                  <div className="tags">
                    {selectedSound.tags.map((tag) => (
                      <span className="tag-chip" key={tag}>{tag}</span>
                    ))}
                  </div>
                  <div className="action-row">
                    <button type="button" className="btn primary" onClick={() => setAssignOpen(true)}>
                      Assign
                    </button>
                    {assignedToCurrentBank && (
                      <button
                        type="button"
                        className="btn ghost"
                        onClick={() => dispatch({ type: "unassignSelectedSound" })}
                      >
                        Unassign
                      </button>
                    )}
                    <button
                      type="button"
                      className={`btn${wavEditing ? " primary" : ""}`}
                      onClick={() => setWavEditing(true)}
                    >
                      Edit waveform
                    </button>
                  </div>
                  <div className="pitch-block">
                    <div className="pitch-row">
                      <div className="pitch-info">
                        <span className="field-label">Pitch</span>
                        <span className={`pitch-value${pitch ? " detected" : ""}`}>{pitch ?? "Not detected"}</span>
                      </div>
                      <button
                        type="button"
                        className="btn"
                        onClick={() => dispatch({ type: "detectPitch", soundId: selectedSound.id })}
                      >
                        Pitch detection
                      </button>
                    </div>
                    {pitch ? (
                      bankType === "pad" ? (
                        <>
                          <button
                            type="button"
                            className="btn primary wide"
                            onClick={() => dispatch({ type: "assignSelectedSoundToAllNotes" })}
                          >
                            Assign to all available notes
                          </button>
                          <p className="hint">Uses pitch + time stretch to fill all 12 keys. Visible state only.</p>
                        </>
                      ) : null
                    ) : (
                      <p className="hint">Detect pitch to enable Assign to all available notes.</p>
                    )}
                  </div>
                </div>
              </>
            ) : (
              <>
                <div className="sound-wave empty">
                  <svg viewBox="0 0 120 24" preserveAspectRatio="none" aria-hidden="true">
                    <path d="M0 12 L120 12" />
                  </svg>
                </div>
                <div className="sound-body">
                  <label className="field">
                    <span className="field-label">Sound name</span>
                    <input
                      className="text-input"
                      type="text"
                      placeholder="No sound selected"
                      aria-label="Sound name"
                      disabled
                    />
                  </label>
                  <p className="empty-copy">
                    Drum soundbanks select no sound when opened. Open a sound from Lib's Sounds tab, or assign a
                    sound directly from a pad.
                  </p>
                  <div className="action-row">
                    <button type="button" className="btn primary" disabled>Assign</button>
                    <button type="button" className="btn" disabled>Edit waveform</button>
                  </div>
                </div>
              </>
            )}
          </section>
          )}

          {view === "soundbank" && (
          <section className="panel bank-panel" aria-label="Current soundbank">
            <header className="bank-head">
              <div className="bank-name-row">
                <span className="bank-color" style={{ background: bankColor }} />
                <label className="field grow">
                  <span className="field-label">Soundbank name</span>
                  <input
                    className="text-input"
                    type="text"
                    value={bankName}
                    aria-label="Soundbank name"
                    onChange={(event) => dispatch({ type: "renameSoundbank", name: event.target.value })}
                  />
                </label>
              </div>
              <div className="type-switch" role="group" aria-label="Soundbank type">
                <button
                  type="button"
                  className={`type-opt drum${bankType === "drum" ? " active" : ""}`}
                  aria-pressed={bankType === "drum"}
                  onClick={() => dispatch({ type: "setSoundbankType", bankType: "drum" })}
                >
                  Drum
                </button>
                <button
                  type="button"
                  className={`type-opt pad${bankType === "pad" ? " active" : ""}`}
                  aria-pressed={bankType === "pad"}
                  onClick={() => dispatch({ type: "setSoundbankType", bankType: "pad" })}
                >
                  Pad
                </button>
              </div>
            </header>

            {selectedSound && banksContainingSound.length > 1 && (
              <div className="bank-switch-row">
                <label className="field-label" htmlFor="sb-bank-switch">Sound lives in</label>
                <select
                  id="sb-bank-switch"
                  className="select"
                  aria-label="Switch soundbank"
                  value={currentBankInContaining ? currentBank?.id ?? "" : ""}
                  onChange={(event) => dispatch({ type: "selectSoundbank", id: event.target.value })}
                >
                  {!currentBankInContaining && <option value="" disabled>Not in current soundbank</option>}
                  {banksContainingSound.map((bank) => (
                    <option key={bank.id} value={bank.id}>
                      {bank.name}
                      {currentBank?.id === bank.id ? " (current)" : ""}
                    </option>
                  ))}
                </select>
                <span className="hint">{banksContainingSound.length} soundbanks contain this sound</span>
              </div>
            )}

            <div className="surface">
              {bankType === "pad" ? (
                <>
                  <div className="surface-head">
                    <h2>Pad keys · C3–B3</h2>
                    <span>One sound across the whole range · click a key to assign</span>
                  </div>
                  <RovingList className="key-grid" role="group" aria-label="Pad keys">
                    {PAD_KEY_NOTES.map((note: PadKeyNote) => {
                      const soundId = keys[note] ?? null;
                      const assignedName = soundName(soundId);
                      const isBlack = note.includes("#");
                      return (
                        <div
                          key={note}
                          className={`key ${isBlack ? "black" : "white"}${assignedName ? " assigned" : ""}`}
                        >
                          <button
                            type="button"
                            className="key-hit"
                            data-list-item
                            data-list-name={note}
                            aria-label={assignedName ? `Replace sound on ${note}` : `Assign sound to ${note}`}
                            onClick={() => setPickerTarget({ kind: "key", note })}
                          >
                            <span className="key-note">{note}</span>
                            <span className={`key-sound${assignedName ? "" : " empty"}`}>
                              {assignedName ?? "+ Assign"}
                            </span>
                          </button>
                          {assignedName && (
                            <button
                              type="button"
                              className="key-clear"
                              aria-label={`Clear ${note}`}
                              onClick={() => dispatch({ type: "clearAssignment", target: { kind: "key", note } })}
                            >
                              ×
                            </button>
                          )}
                        </div>
                      );
                    })}
                  </RovingList>
                </>
              ) : (
                <>
                  <div className="surface-head">
                    <h2>Drum pads</h2>
                    <span>Each pad holds its own sound · click a pad to assign</span>
                  </div>
                  <RovingList className="pad-grid" role="group" aria-label="Drum pads">
                    {Array.from({ length: DRUM_PAD_COUNT }, (_, index) => {
                      const soundId = pads[String(index)] ?? null;
                      const assignedName = soundName(soundId);
                      const padNumber = index + 1;
                      return (
                        <div key={padNumber} className={`pad-tile ${assignedName ? "assigned" : "empty"}`}>
                          <button
                            type="button"
                            className="pad-hit"
                            data-list-item
                            data-list-name={`Pad ${padNumber}`}
                            aria-label={
                              assignedName ? `Replace sound on Pad ${padNumber}` : `Assign sound to Pad ${padNumber}`
                            }
                            onClick={() => setPickerTarget({ kind: "pad", index })}
                          >
                            <span className="pad-number">Pad {padNumber}</span>
                            <span className="pad-sound">{assignedName ?? "+ Assign"}</span>
                          </button>
                          {assignedName && (
                            <button
                              type="button"
                              className="pad-clear"
                              aria-label={`Clear Pad ${padNumber}`}
                              onClick={() =>
                                dispatch({ type: "clearAssignment", target: { kind: "pad", index } })
                              }
                            >
                              ×
                            </button>
                          )}
                        </div>
                      );
                    })}
                  </RovingList>
                </>
              )}
            </div>
          </section>
          )}
        </div>

        <section className="panel plugin-rack" aria-label="Plugin slots">
          <header className="panel-head">
            <h2>Plugin slots</h2>
            <span className="hint">Visible in-memory chain</span>
          </header>
          <RovingList className="plugin-row">
            {pluginSlots.map((slot) => (
              <PluginSlotCard
                key={slot}
                slot={slot}
                nameOverride={(() => {
                  const plugin = pluginForSlot(slot);
                  return plugin ? state.pluginNames[plugin.id] : undefined;
                })()}
                onRemove={(name) => dispatch({ type: "removePluginSlot", slot: name, scope: pluginScope })}
                onDiscuss={(slot) => { setDraftOpen(false); setDiscussionSlot(slot); }}
              />
            ))}
            <button
              type="button"
              className="plugin-slot add"
              data-list-item
              data-list-name="Add plugin"
              aria-label="Add plugin slot"
              onClick={() => dispatch({ type: "addPluginSlot", scope: pluginScope })}
            >
              <span className="plugin-add-plus">+</span>
              <span className="plugin-add-label">Add plugin</span>
            </button>
          </RovingList>
          <form className="plugin-prompt" onSubmit={submitPrompt}>
            <label className="field-label" htmlFor="sb-ai-prompt">AI prompt</label>
            <div className="prompt-row">
              <input
                id="sb-ai-prompt"
                className="text-input"
                type="text"
                placeholder="Modify waveform or create a plugin…"
                aria-label="AI prompt"
                value={prompt}
                disabled={view === "sound" && !selectedSound}
                onChange={(event) => setPrompt(event.target.value)}
              />
              <button type="submit" className="btn" disabled={view === "sound" && !selectedSound}>Send</button>
            </div>
            <p className="hint">Visible in-memory state only. No audio or model call.</p>
          </form>
          {draft && (
            <div className="plugin-draft-row">
              <span>
                Draft <code>{draft.id}</code> · {draft.name}
              </span>
              <button
                type="button"
                className="plugin-draft-resume"
                aria-label={`Resume plugin generation chat for ${draft.name}`}
                onClick={() => {
                  setDiscussionSlot(null);
                  setDraftOpen(true);
                }}
              >
                <Pencil size={11} aria-hidden="true" /> Resume chat
              </button>
            </div>
          )}
        </section>
      </div>

      {assignOpen && selectedSound && (
        <SoundbankAssignModal
          library={library}
          currentBankId={currentBank?.id ?? null}
          selectedSoundName={selectedSound.name}
          onSelect={(id) => {
            dispatch({ type: "selectSoundbank", id });
            setAssignOpen(false);
          }}
          onClose={closeAssign}
        />
      )}

      {pickerTarget && (
        <SoundPickerModal
          library={library}
          target={pickerTarget}
          assignedSoundId={pickerAssignedSoundId}
          onSelect={(soundId) => {
            dispatch({ type: "assignSound", target: pickerTarget, soundId });
            setPickerTarget(null);
          }}
          onClose={closePicker}
        />
      )}
      {discussionPlugin ? (
        <AiDiscussionSidebar
          id={discussionPlugin.id}
          title={state.pluginNames[discussionPlugin.id] ?? discussionPlugin.name}
          messages={discussionPlugin.discussion}
          onRename={(name) => dispatch({ type: "renamePlugin", id: discussionPlugin.id, name })}
          onClose={() => setDiscussionSlot(null)}
        />
      ) : draft && draftOpen ? (
        <AiDiscussionSidebar
          id={draft.id}
          title={draft.name}
          messages={draft.messages}
          waiting={draft.waiting}
          onRename={(name) => dispatch({ type: "renamePlugin", id: draft.id, name })}
          onClose={() => {
            dispatch({ type: "clearPrompt", scope: pluginScope });
            setDraftOpen(false);
          }}
        />
      ) : null}
    </main>
  );
}
