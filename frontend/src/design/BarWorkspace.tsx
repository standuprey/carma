import { useEffect, useState, type Dispatch, type KeyboardEvent as ReactKeyboardEvent } from "react";
import { cloneRows, nextItemLabel, type BeatPattern, type PadPattern, type Section, type TimelineRow } from "../state/fixtures";
import type { ShellAction, ShellState } from "../state/shellState";
import type { BarWorkspaceState } from "./useBarWorkspace";
import { useKeymap, useKeymapHint, type KeyBinding } from "../input/keymap";
import RovingList from "../input/RovingList";
import "./barRows.css";

const INSTRUMENTS = ["Kick", "Snare", "Hat", "Perc"];
const NOTES = ["C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B"];
const CHORDS = [
  ["—", "none"],
  ["maj", "maj"],
  ["min", "min"],
  ["dim", "dim"],
  ["aug", "aug"],
  ["sus2", "sus2"],
  ["sus4", "sus4"],
  ["6", "6"],
  ["7", "7"],
  ["maj7", "maj7"],
  ["min7", "min7"],
  ["m6", "m6"],
] as const;
const OCTAVES = [0, 1, 2, 3, 4, 5];
const BEAT_KITS = ["rust", "moss", "rust", "glass"];
const PAD_KITS = ["moss-pad", "ember-pad", "moss-pad", "night-pad"];

interface BarWorkspaceProps {
  state: ShellState;
  dispatch: Dispatch<ShellAction>;
  workspace: BarWorkspaceState;
}

function normalizedRow(row: TimelineRow, index: number, variant: "beat" | "pad"): TimelineRow {
  return {
    ...row,
    kitId: row.kitId ?? (variant === "beat" ? BEAT_KITS[index % 4] : PAD_KITS[index % 4]),
    pan: row.pan ?? 0,
    chord: row.chord ?? "none",
    octave: row.octave ?? 4,
    muted: row.muted ?? false,
  };
}

function instrumentOptions() {
  return INSTRUMENTS;
}

function displayNote(row: TimelineRow): string {
  const chord = row.chord && row.chord !== "none" ? row.chord : "";
  return `${row.label}${chord}`;
}

export default function BarWorkspace({ state, dispatch, workspace }: BarWorkspaceProps) {
  const { fixtures, selection, library } = state;
  const { timelineLength, edits, setEdits, meta, setMeta, openPicker, setOpenPicker } = workspace;
  const [pendingRemove, setPendingRemove] = useState<{ variant: "beat" | "pad"; index: number; label: string } | null>(null);
  const [activeSection, setActiveSection] = useState<Section>("beat");
  const [activeRow, setActiveRow] = useState(0);
  const [stepPending, setStepPending] = useState<string | null>(null);

  const beat = fixtures.beats.find((item) => item.id === selection.beat) ?? fixtures.beats[0];
  const pad = fixtures.pads.find((item) => item.id === selection.pad) ?? fixtures.pads[0];
  const bass = fixtures.bassTakes.find((item) => item.id === selection.bass) ?? fixtures.bassTakes[0];
  const sections: { section: Section; title: string }[] = [
    { section: "beat", title: "Beats" },
    { section: "pad", title: "Pads" },
    { section: "bass", title: "Bass" },
  ];

  const rowsFor = (variant: "beat" | "pad"): TimelineRow[] => {
    const item = variant === "beat" ? beat : pad;
    const key = `${variant}:${item.id}`;
    const base = variant === "beat" ? (beat as BeatPattern).notes : (pad as PadPattern).rows;
    return (edits[key] ?? base).map((row, index) => normalizedRow(row, index, variant));
  };

  const setRows = (variant: "beat" | "pad", rows: TimelineRow[]) => {
    const item = variant === "beat" ? beat : pad;
    setEdits((current) => ({ ...current, [`${variant}:${item.id}`]: rows }));
  };

  const clearRows = (variant: "beat" | "pad") => {
    const item = variant === "beat" ? beat : pad;
    setEdits((current) => {
      const key = `${variant}:${item.id}`;
      if (!(key in current)) return current;
      const next = { ...current };
      delete next[key];
      return next;
    });
  };

  const updateRow = (
    variant: "beat" | "pad",
    index: number,
    update: (row: TimelineRow) => TimelineRow,
    clearMuted = false,
  ) => {
    const rows = rowsFor(variant);
    setRows(
      variant,
      rows.map((row, rowIndex) => {
        if (rowIndex !== index) return row;
        const next = update(row);
        return clearMuted ? { ...next, muted: false } : next;
      }),
    );
  };

  const addRowAfter = (variant: "beat" | "pad", index: number) => {
    const rows = rowsFor(variant);
    const prev = rows[index];
    if (!prev) return;
    let label: string;
    if (variant === "beat") {
      const next = (INSTRUMENTS.indexOf(prev.label) + 1) % INSTRUMENTS.length;
      label = instrumentOptions()[next];
    } else {
      const next = (NOTES.indexOf(prev.label) + 1) % NOTES.length;
      label = NOTES[next];
    }
    const nextRow: TimelineRow = {
      label,
      steps: [],
      kitId: prev.kitId,
      pan: prev.pan ?? 0,
      chord: variant === "pad" ? prev.chord ?? "none" : "none",
      octave: prev.octave ?? 4,
    };
    setRows(variant, [...rows.slice(0, index + 1), nextRow, ...rows.slice(index + 1)]);
  };

  const toggleMute = (section: Section) =>
    setMeta((current) => ({ ...current, [section]: { ...current[section], mute: !current[section].mute } }));
  const toggleSolo = (section: Section) =>
    setMeta((current) => ({ ...current, [section]: { ...current[section], solo: !current[section].solo } }));
  const setGain = (section: Section, gain: number) =>
    setMeta((current) => ({ ...current, [section]: { ...current[section], gain } }));
  const setPan = (section: Section, pan: number) =>
    setMeta((current) => ({ ...current, [section]: { ...current[section], pan } }));

  const togglePicker = (key: string) => {
    setOpenPicker((current) => (current === key ? null : key));
  };

  useEffect(() => {
    if (!openPicker) return;
    const closeOnOutsideClick = (event: MouseEvent) => {
      const target = event.target;
      if (!(target instanceof Element)) return;
      if (target.closest(".picker-pop") || target.closest(".note-label")) return;
      setOpenPicker(null);
    };
    document.addEventListener("mousedown", closeOnOutsideClick);
    return () => document.removeEventListener("mousedown", closeOnOutsideClick);
  }, [openPicker, setOpenPicker]);

  const toggleSilenceRow = (variant: "beat" | "pad", index: number) => {
    updateRow(variant, index, (row) => ({ ...row, muted: !row.muted }));
    setOpenPicker(null);
  };

  const confirmRemoveRow = () => {
    if (!pendingRemove) return;
    const rows = rowsFor(pendingRemove.variant);
    setRows(
      pendingRemove.variant,
      rows.filter((_, index) => index !== pendingRemove.index),
    );
    setPendingRemove(null);
  };

  const selectKits = (variant: "pad" | "beat") =>
    variant === "pad"
      ? [
          ...library.soundbanks.soundbanks
            .filter((bank) => bank.type === "pad")
            .map((bank) => ({ id: bank.id, name: bank.name, color: bank.color })),
          ...fixtures.clapInstruments,
        ]
      : fixtures.soundbanks;

  const saveBeat = () => {
    dispatch({ type: "saveBeat", beat: { ...beat, notes: cloneRows(rowsFor("beat")) } });
    clearRows("beat");
  };
  const saveBeatAsNew = () => {
    const slot = nextItemLabel(fixtures.beats);
    dispatch({ type: "addNamedBeat", name: `Beat ${slot}`, notes: cloneRows(rowsFor("beat")) });
    clearRows("beat");
  };
  const savePad = () => {
    dispatch({ type: "savePad", pad: { ...pad, rows: cloneRows(rowsFor("pad")) } });
    clearRows("pad");
  };
  const savePadAsNew = () => {
    const slot = nextItemLabel(fixtures.pads);
    dispatch({ type: "addNamedPad", name: `Pad ${slot}`, rows: cloneRows(rowsFor("pad")) });
    clearRows("pad");
  };

  const activeVariant = activeSection === "pad" ? "pad" : "beat";
  const libraryItemsFor = (section: Section) =>
    section === "beat" ? fixtures.beats : section === "pad" ? fixtures.pads : fixtures.bassTakes;
  const pickerKey = (variant: "beat" | "pad", kind: "note" | "kit") => {
    const rows = rowsFor(variant);
    const index = Math.min(activeRow, Math.max(rows.length - 1, 0));
    return `${variant}:${variant === "beat" ? beat.id : pad.id}:${index}:${kind}`;
  };
  const toggleActiveStep = (stepNumber: number) => {
    if (activeSection === "bass") return;
    const rows = rowsFor(activeVariant);
    const index = Math.min(activeRow, Math.max(rows.length - 1, 0));
    if (!rows[index]) return;
    const step = stepNumber - 1;
    if (step < 0 || step >= timelineLength) return;
    updateRow(activeVariant, index, (current) => ({
      ...current,
      steps: current.steps.includes(step)
        ? current.steps.filter((value) => value !== step)
        : [...current.steps, step].sort((left, right) => left - right),
    }));
  };
  const selectSection = (section: Section) => {
    setActiveSection(section);
    setActiveRow(0);
  };
  const moveActiveRow = (delta: number) => {
    if (activeSection === "bass") {
      const items = fixtures.bassTakes;
      const currentIndex = items.findIndex((item) => item.id === selection.bass);
      const next = items[(currentIndex + delta + items.length) % items.length];
      if (next) dispatch({ type: "select", section: "bass", id: next.id });
      return;
    }
    const rows = rowsFor(activeVariant);
    if (rows.length === 0) return;
    setActiveRow((current) => (Math.min(current, rows.length - 1) + delta + rows.length) % rows.length);
  };
  const shiftLibrary = (delta: number) => {
    const items = libraryItemsFor(activeSection);
    if (items.length === 0) return;
    const currentIndex = items.findIndex((item) => item.id === selection[activeSection]);
    const next = items[(currentIndex + delta + items.length) % items.length];
    if (next) dispatch({ type: "select", section: activeSection, id: next.id });
  };
  const deleteLibrarySelection = () => {
    const items = libraryItemsFor(activeSection);
    if (items.length <= 1) return;
    dispatch(
      activeSection === "beat"
        ? { type: "deleteBeat", id: selection.beat }
        : activeSection === "pad"
          ? { type: "deletePad", id: selection.pad }
          : { type: "deleteBass", id: selection.bass },
    );
  };
  const bindings: KeyBinding[] = [];
  if (openPicker || pendingRemove) {
    bindings.push({
      keys: ["escape"],
      label: "Close picker or dialog",
      run: () => {
        setOpenPicker(null);
        setPendingRemove(null);
      },
    });
  } else if (stepPending !== null) {
    for (const digit of ["0", "1", "2", "3", "4", "5", "6", "7", "8", "9"]) {
      bindings.push({
        keys: [digit],
        label: `Step digit ${digit}`,
        run: () => setStepPending((current) => (current !== null && current.length < 2 ? `${current}${digit}` : current)),
      });
    }
    bindings.push({
      keys: ["t"],
      label: `Toggle step ${stepPending || "…"}`,
      run: () => {
        const stepNumber = Number(stepPending);
        if (stepPending && Number.isFinite(stepNumber)) toggleActiveStep(stepNumber);
        setStepPending(null);
      },
    });
    bindings.push({ keys: ["escape"], label: "Cancel step entry", run: () => setStepPending(null) });
  } else {
    bindings.push(
      { keys: ["b"], label: "Select Beats section", run: () => selectSection("beat") },
      { keys: ["p"], label: "Select Pads section", run: () => selectSection("pad") },
      { keys: ["a"], label: "Select Bass section", run: () => selectSection("bass") },
      { keys: ["j"], label: "Move active row down", run: () => moveActiveRow(1) },
      { keys: ["k"], label: "Move active row up", run: () => moveActiveRow(-1) },
      { keys: ["s"], label: "Start step entry", run: () => setStepPending("") },
      { keys: ["r"], label: "Open note or instrument picker", run: () => { if (activeSection !== "bass") setOpenPicker(pickerKey(activeVariant, "note")); } },
      { keys: ["c"], label: "Open soundbank or kit picker", run: () => { if (activeSection !== "bass") setOpenPicker(pickerKey(activeVariant, "kit")); } },
      { keys: ["m"], label: `Toggle ${activeSection} mute`, run: () => toggleMute(activeSection) },
      { keys: ["o"], label: `Toggle ${activeSection} solo`, run: () => toggleSolo(activeSection) },
      { keys: ["+"], label: `Raise ${activeSection} gain`, run: () => setGain(activeSection, Math.min(11, meta[activeSection].gain + 1)) },
      { keys: ["-"], label: `Lower ${activeSection} gain`, run: () => setGain(activeSection, Math.max(0, meta[activeSection].gain - 1)) },
      { keys: [">"], label: `Pan ${activeSection} right`, run: () => setPan(activeSection, Math.min(100, meta[activeSection].pan + 5)) },
      { keys: ["<"], label: `Pan ${activeSection} left`, run: () => setPan(activeSection, Math.max(-100, meta[activeSection].pan - 5)) },
      { keys: ["["], label: "Previous library item", run: () => shiftLibrary(-1) },
      { keys: ["]"], label: "Next library item", run: () => shiftLibrary(1) },
      { keys: ["x"], label: "Delete selected library item", run: deleteLibrarySelection },
      { keys: ["w"], label: "Save to current slot", run: () => { if (activeSection === "beat") saveBeat(); else if (activeSection === "pad") savePad(); } },
      { keys: ["v"], label: "Save as new slot", run: () => { if (activeSection === "beat") saveBeatAsNew(); else if (activeSection === "pad") savePadAsNew(); } },
    );
    for (let number = 1; number <= 9; number += 1) {
      bindings.push({
        keys: [String(number)],
        label: activeSection === "bass" ? `Select bass take ${number}` : `Select row ${number}`,
        run: () => {
          if (activeSection === "bass") {
            const items = fixtures.bassTakes;
            const item = items[number - 1];
            if (item) dispatch({ type: "select", section: "bass", id: item.id });
            return;
          }
          const rows = rowsFor(activeVariant);
          if (number <= rows.length) setActiveRow(number - 1);
        },
      });
    }
  }
  useKeymap(bindings);
  useKeymapHint(
    stepPending !== null
      ? { keys: ["s", stepPending || "…"], message: `step ${stepPending || "…"} · t toggles · Esc cancels` }
      : null,
  );
  useEffect(() => {
    if (stepPending === null) return;
    const timer = window.setTimeout(() => setStepPending(null), 5000);
    return () => window.clearTimeout(timer);
  }, [stepPending]);

  const handlePickerColumnsKeyDown = (event: ReactKeyboardEvent<HTMLDivElement>) => {
    if (event.key !== "ArrowLeft" && event.key !== "ArrowRight") return;
    const active = document.activeElement;
    if (!(active instanceof HTMLElement)) return;
    const columns = Array.from(event.currentTarget.querySelectorAll<HTMLElement>(".picker-col"));
    const columnIndex = columns.findIndex((column) => column.contains(active));
    if (columnIndex < 0) return;
    const delta = event.key === "ArrowRight" ? 1 : -1;
    const nextColumn = columns[(columnIndex + delta + columns.length) % columns.length];
    const currentItems = Array.from(columns[columnIndex].querySelectorAll<HTMLElement>("[data-list-item]"));
    const nextItems = Array.from(nextColumn.querySelectorAll<HTMLElement>("[data-list-item]"));
    if (nextItems.length === 0) return;
    const itemIndex = Math.max(0, currentItems.indexOf(active));
    nextItems[Math.min(itemIndex, nextItems.length - 1)]?.focus();
    event.preventDefault();
    event.stopPropagation();
  };

  const stepLabels = Array.from({ length: timelineLength }, (_, index) => `${Math.floor(index / 4) + 1}.${(index % 4) + 1}`);

  const renderLibrary = (section: Section, items: { id: string; label: string; name: string }[]) => (
    <RovingList className="lib-list" role="group" aria-label={`Saved ${section === "beat" ? "beats" : section === "pad" ? "pad patterns" : "bass takes"}`}>
      {items.map((item) => (
        <div className={`library-row${item.id === selection[section] ? " selected" : ""}`} key={item.id}>
          <button
            type="button"
            className="library-item"
            data-list-item
            data-list-name={`${item.label} ${item.name}`}
            aria-pressed={item.id === selection[section]}
            onClick={() => dispatch({ type: "select", section, id: item.id })}
          >
            <span className="badge">{item.label}</span>
            <span className="lib-name">{item.name}</span>
          </button>
          <button
            type="button"
            className="lib-delete"
            aria-label={`Delete ${item.name}`}
            title={`Delete ${item.name}`}
            onClick={() =>
              dispatch(
                section === "beat"
                  ? { type: "deleteBeat", id: item.id }
                  : section === "pad"
                    ? { type: "deletePad", id: item.id }
                    : { type: "deleteBass", id: item.id },
              )
            }
          >
            ×
          </button>
        </div>
      ))}
    </RovingList>
  );

  const renderHeader = (
    section: Section,
    variant: "beat" | "pad" | "bass",
    slot: string,
    nextSlot: string,
    name: string,
    onName: (name: string) => void,
  ) => (
    <header className="row-head">
      <input
        className="section-name"
        type="text"
        value={name}
        aria-label={`${sections.find((entry) => entry.section === section)?.title} section name`}
        onChange={(event) => onName(event.currentTarget.value)}
      />
      <div className="row-actions">
        {variant !== "bass" && (
          <>
            <button
              type="button"
              className="action-btn slot-btn"
              aria-label={`Save to slot ${slot}`}
              title={`Save to slot ${slot}`}
              onClick={variant === "beat" ? saveBeat : savePad}
            >
              <svg viewBox="0 0 24 24" aria-hidden="true"><path d="M4 12h13" /><path d="M13 8l4 4-4 4" /></svg>
              <span className="slot-badge">{slot}</span>
            </button>
            <button
              type="button"
              className="action-btn slot-btn"
              aria-label={`Save as new in slot ${nextSlot}`}
              title={`Save as new in slot ${nextSlot}`}
              onClick={variant === "beat" ? saveBeatAsNew : savePadAsNew}
            >
              <svg viewBox="0 0 24 24" aria-hidden="true"><path d="M4 12h13" /><path d="M13 8l4 4-4 4" /></svg>
              <span className="slot-badge">{nextSlot}</span>
            </button>
          </>
        )}
        {variant === "bass" && (
          <>
            <button type="button" className="record-btn" aria-label="Record bass take">
              <span className="rec-dot" aria-hidden="true" />Rec
            </button>
            <label className="metro-toggle">
              <input type="checkbox" />
              Metronome
            </label>
          </>
        )}
        <button
          type="button"
          className={`toggle mute-btn${meta[section].mute ? " active" : ""}`}
          aria-label={`Mute ${section}`}
          aria-pressed={meta[section].mute}
          onClick={() => toggleMute(section)}
        >
          M
        </button>
        <button
          type="button"
          className={`toggle solo-btn${meta[section].solo ? " active" : ""}`}
          aria-label={`Solo ${section}`}
          aria-pressed={meta[section].solo}
          onClick={() => toggleSolo(section)}
        >
          S
        </button>
      </div>
    </header>
  );

  const renderStrip = (section: Section, showPan: boolean) => (
    <div className="section-strip">
      {showPan && (
        <label className="pan section-pan" title={`${section} section pan`}>
          <span className="sr-only">{section} section pan</span>
          <input
            type="range"
            min={-100}
            max={100}
            value={meta[section].pan}
            aria-label={`${section} pan`}
            onChange={(event) => setPan(section, Number(event.currentTarget.value))}
          />
          <span className="pan-knob" aria-hidden="true" />
        </label>
      )}
      <label className="gain-knob" title="Gain 0–11">
        <span className="sr-only">{section} gain</span>
        <input
          type="range"
          min={0}
          max={11}
          value={meta[section].gain}
          aria-label={`${section} gain`}
          onChange={(event) => setGain(section, Number(event.currentTarget.value))}
        />
        <span className="pan-knob" aria-hidden="true" />
      </label>
      <span className="meter" aria-hidden="true"><i /><i /></span>
    </div>
  );

  const renderNoteRow = (variant: "beat" | "pad", row: TimelineRow, index: number) => {
    const pickerBase = `${variant}:${variant === "beat" ? beat.id : pad.id}:${index}`;
    const kits = selectKits(variant);
    const kit = kits.find((item) => item.id === row.kitId) ?? kits[0] ?? {
      id: "",
      name: "No soundbank",
      color: "var(--border-strong)",
    };
    const noteDisplay = variant === "pad" ? displayNote(row) : row.label;
    const notePickerKey = `${pickerBase}:note`;
    const kitPickerKey = `${pickerBase}:kit`;
    const noteOpen = openPicker === notePickerKey;
    const kitOpen = openPicker === kitPickerKey;
    const rowName = variant === "pad" ? `Pad note ${noteDisplay}${row.octave}` : `Beat instrument ${row.label}`;
    const rowLabel = variant === "pad" ? `${noteDisplay}${row.octave}` : row.label;

    return (
      <div
        className={`grid-row note-row${row.muted ? " muted" : ""}${activeSection === variant && activeRow === index ? " key-active" : ""}`}
        data-muted={row.muted ? "true" : "false"}
        role="row"
        key={`${index}-${row.label}`}
      >
        <div className="note-cell">
          <div className={`note-picker${noteOpen ? " open" : ""}`}>
            <button
              type="button"
              className="note-label"
              aria-label={rowName}
              aria-expanded={noteOpen}
              onClick={() => togglePicker(notePickerKey)}
            >
              <span className="note-name note-display">
                {variant === "pad" ? (
                  <>
                    {row.label}
                    {row.chord && row.chord !== "none" ? row.chord : ""}
                    <span className="octave-option">{row.octave}</span>
                  </>
                ) : (
                  row.label
                )}
              </span>
            </button>
            {noteOpen && (
              <div
                className="picker-pop note-pop three-col"
                role="group"
                aria-label={`${rowName} options`}
                onKeyDown={handlePickerColumnsKeyDown}
              >
                {variant === "beat" ? (
                  <RovingList className="picker-col" aria-label="Instruments">
                    <div className="picker-col-title">Instrument</div>
                    {INSTRUMENTS.map((instrument) => (
                      <button
                        key={instrument}
                        type="button"
                        className={`picker-item${row.label === instrument ? " selected" : ""}`}
                        data-list-item
                        data-list-name={instrument}
                        autoFocus={row.label === instrument}
                        onClick={() => {
                          updateRow("beat", index, (current) => ({ ...current, label: instrument }), true);
                          setOpenPicker(null);
                        }}
                      >
                        <span className="picker-name">{instrument}</span>
                      </button>
                    ))}
                  </RovingList>
                ) : (
                  <>
                    <RovingList className="picker-col" aria-label="Notes" verticalOnly>
                      <div className="picker-col-title">Note</div>
                      {NOTES.map((note) => (
                        <button
                          key={note}
                          type="button"
                          className={`picker-item${row.label === note ? " selected" : ""}`}
                          data-list-item
                          data-list-name={note}
                          autoFocus={row.label === note}
                          onClick={() => updateRow("pad", index, (current) => ({ ...current, label: note }), true)}
                        >
                          <span className="picker-name">{note}</span>
                        </button>
                      ))}
                    </RovingList>
                    <RovingList className="picker-col" aria-label="Chords" verticalOnly>
                      <div className="picker-col-title">Chord</div>
                      {CHORDS.map(([label, slug]) => (
                        <button
                          key={slug}
                          type="button"
                          className={`picker-item${(row.chord ?? "none") === slug ? " selected" : ""}`}
                          data-list-item
                          data-list-name={label}
                          onClick={() => updateRow("pad", index, (current) => ({ ...current, chord: slug }), true)}
                        >
                          <span className="picker-name">{label}</span>
                        </button>
                      ))}
                    </RovingList>
                    <RovingList className="picker-col" aria-label="Octaves" verticalOnly>
                      <div className="picker-col-title">Octave</div>
                      {OCTAVES.map((octave) => (
                        <button
                          key={octave}
                          type="button"
                          className={`picker-item${row.octave === octave ? " selected" : ""}`}
                          data-list-item
                          data-list-name={String(octave)}
                          onClick={() => {
                            updateRow("pad", index, (current) => ({ ...current, octave }), true);
                            setOpenPicker(null);
                          }}
                        >
                          <span className="picker-name">{octave}</span>
                        </button>
                      ))}
                    </RovingList>
                  </>
                )}
                <RovingList className="picker-footer" aria-label="Row actions">
                  <button type="button" className="picker-action" data-list-item onClick={() => toggleSilenceRow(variant, index)}>
                    {row.muted ? "Unsilence" : "Silence"}
                  </button>
                  <button
                    type="button"
                    className="picker-action danger"
                    data-list-item
                    onClick={() => {
                      setOpenPicker(null);
                      setPendingRemove({ variant, index, label: rowLabel });
                    }}
                  >
                    Remove
                  </button>
                </RovingList>
              </div>
            )}
          </div>
          <div className={`note-picker kit-picker${kitOpen ? " open" : ""}`}>
            <button
              type="button"
              className="note-label"
              aria-label={`${row.label} kit ${kit.name}`}
              aria-expanded={kitOpen}
              onClick={() => togglePicker(kitPickerKey)}
            >
              <span className="pills">
                <span className="pill" style={{ background: kit.color }}>{kit.name}</span>
              </span>
            </button>
            {kitOpen && (
              <RovingList className="picker-pop" role="group" aria-label={`${row.label} kit options`}>
                {kits.map((item) => (
                  <button
                    key={item.id}
                    type="button"
                    className={`picker-item${kit.id === item.id ? " selected" : ""}`}
                    data-list-item
                    data-list-name={item.name}
                    autoFocus={kit.id === item.id}
                    onClick={() => updateRow(variant, index, (current) => ({ ...current, kitId: item.id }), true)}
                  >
                    <span className="swatch" style={{ background: item.color }} />
                    <span className="picker-name">{item.name}</span>
                    <span className="picker-tick">{kit.id === item.id ? "✓" : ""}</span>
                  </button>
                ))}
              </RovingList>
            )}
          </div>
          {variant === "beat" && (
            <label className="pan" title={`${row.label} pan`}>
              <span className="sr-only">{row.label} pan</span>
              <input
                type="range"
                min={-100}
                max={100}
                value={row.pan ?? 0}
                aria-label={`${row.label} pan`}
                onChange={(event) => updateRow("beat", index, (current) => ({ ...current, pan: Number(event.currentTarget.value) }))}
              />
              <span className="pan-knob" aria-hidden="true" />
            </label>
          )}
        </div>
        <div className="cells">
          {Array.from({ length: timelineLength }, (_, step) => (
            <input
              key={step}
              type="checkbox"
              className="bar-step"
              aria-label={`${row.label} step ${step + 1}`}
              checked={row.steps.includes(step)}
              onChange={() =>
                updateRow(variant, index, (current) => ({
                  ...current,
                  steps: current.steps.includes(step)
                    ? current.steps.filter((value) => value !== step)
                    : [...current.steps, step].sort((left, right) => left - right),
                }))
              }
            />
          ))}
        </div>
      </div>
    );
  };

  const renderSection = (
    section: Section,
    variant: "beat" | "pad" | "bass",
    title: string,
    slot: string,
    nextSlot: string,
    name: string,
    onName: (name: string) => void,
    libraryItems: { id: string; label: string; name: string }[],
  ) => (
    <section className={`row ${variant}-row${activeSection === section ? " key-active" : ""}`} aria-label={`${title} section`} key={section}>
      <aside className={`row-library ${variant}`} aria-label={`${title} library`}>
        <div className="lib-head">
          <i className={`dot ${variant}`} aria-hidden="true" />
          <h2>{title}</h2>
        </div>
        {renderLibrary(section, libraryItems)}
      </aside>
      <div className="row-main">
        {renderHeader(section, variant, slot, nextSlot, name, onName)}
        <div className="row-body">
          {renderStrip(section, variant !== "beat")}
          {variant === "bass" ? (
            <div className="row-content bass-content" aria-label={`Bass track ${bass.label} ${bass.name}`}>
              <svg className="wave" viewBox="0 0 400 60" preserveAspectRatio="none" aria-hidden="true">
                <path d={bass.waveform} />
              </svg>
            </div>
          ) : (
            <div className="row-content">
              {rowsFor(variant).map((row, index) => (
                <div key={`${index}-${row.label}`}>
                  {renderNoteRow(variant, row, index)}
                  <button
                    type="button"
                    className="insert-row"
                    aria-label={`Add row after ${row.label}`}
                    onClick={() => addRowAfter(variant, index)}
                  >
                    <span className="insert-pill">+</span>
                  </button>
                </div>
              ))}
            </div>
          )}
        </div>
      </div>
    </section>
  );

  return (
    <main className="bar-screen bar-rows" aria-label="Bar screen">
      <div className="ruler">
        <span className="ruler-title">Steps</span>
        <div className="ruler-numbers" aria-hidden="true">
          {stepLabels.map((label) => (
            <span key={label}>{label}</span>
          ))}
        </div>
      </div>
      <div className="rows">
        {renderSection(
          "beat",
          "beat",
          "Beats",
          beat.label,
          nextItemLabel(fixtures.beats),
          beat.name,
          (name) => dispatch({ type: "renameBeat", id: beat.id, name }),
          fixtures.beats,
        )}
        {renderSection(
          "pad",
          "pad",
          "Pads",
          pad.label,
          nextItemLabel(fixtures.pads),
          pad.name,
          (name) => dispatch({ type: "renamePad", id: pad.id, name }),
          fixtures.pads,
        )}
        {renderSection(
          "bass",
          "bass",
          "Bass",
          bass.label,
          "",
          bass.name,
          (name) => dispatch({ type: "renameBass", id: bass.id, name }),
          fixtures.bassTakes,
        )}
      </div>
      {pendingRemove && (
        <div className="modal-confirm" role="dialog" aria-modal="true" aria-label={`Remove ${pendingRemove.label}?`}>
          <div className="modal-card">
            <h2>Remove “{pendingRemove.label}”?</h2>
            <p>This removes the row from the in-memory pattern.</p>
            <RovingList className="modal-actions">
              <button type="button" className="btn" data-list-item autoFocus onClick={() => setPendingRemove(null)}>
                Cancel
              </button>
              <button type="button" className="btn danger" data-list-item onClick={confirmRemoveRow}>
                Remove
              </button>
            </RovingList>
          </div>
        </div>
      )}
      {sections.length === 0 && null}
    </main>
  );
}
