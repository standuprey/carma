import { useEffect, useState } from "react";
import type { BeatPattern, TimelineRow } from "../state/fixtures";
import { cloneRows, rowsEqual, toggleStep, type TimelineLength } from "./timeline";
import type { RowSize } from "./RowSizeSwitch";
import PatternGrid from "./PatternGrid";
import PatternToolbar from "./PatternToolbar";

interface BeatPanelProps {
  beat: BeatPattern;
  timelineLength: TimelineLength;
  onSave: (beat: BeatPattern) => void;
  onSaveAsNew: (name: string, notes: TimelineRow[]) => void;
}

export default function BeatPanel({ beat, timelineLength, onSave, onSaveAsNew }: BeatPanelProps) {
  const [notes, setNotes] = useState(() => cloneRows(beat.notes));
  const [rowSize, setRowSize] = useState<RowSize>("normal");
  const [saveAsOpen, setSaveAsOpen] = useState(false);
  const [newName, setNewName] = useState("");

  useEffect(() => {
    setNotes(cloneRows(beat.notes));
    setSaveAsOpen(false);
    setNewName("");
  }, [beat.id, beat.notes]);

  const dirty = !rowsEqual(notes, beat.notes);

  const toggle = (rowIndex: number, step: number) => {
    setNotes((current) => toggleStep(current, rowIndex, step));
  };

  const reset = () => {
    setNotes(cloneRows(beat.notes));
    setSaveAsOpen(false);
    setNewName("");
  };

  const save = () => {
    onSave({ ...beat, notes: cloneRows(notes) });
  };

  const createNew = () => {
    const name = newName.trim();
    if (!name) return;
    onSaveAsNew(name, cloneRows(notes));
  };

  return (
    <article
      className="panel beat-panel"
      data-row-size={rowSize}
      aria-label={`Beat editor ${beat.label} ${beat.name}`}
    >
      <PatternToolbar
        variant="beat"
        rowSize={rowSize}
        onRowSize={setRowSize}
        dirty={dirty}
        saveAsOpen={saveAsOpen}
        newName={newName}
        onNewName={setNewName}
        onReset={reset}
        onSave={save}
        onToggleSaveAs={() => setSaveAsOpen((open) => !open)}
        onCreateNew={createNew}
      />
      <PatternGrid variant="beat" rows={notes} timelineLength={timelineLength} onToggle={toggle} />
    </article>
  );
}
