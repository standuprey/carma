import { useEffect, useState } from "react";
import type { PadPattern, TimelineRow } from "../state/fixtures";
import { cloneRows, rowsEqual, toggleStep, type TimelineLength } from "./timeline";
import type { RowSize } from "./RowSizeSwitch";
import PatternGrid from "./PatternGrid";
import PatternToolbar from "./PatternToolbar";

interface PadPanelProps {
  pad: PadPattern;
  timelineLength: TimelineLength;
  onSave: (pad: PadPattern) => void;
  onSaveAsNew: (name: string, rows: TimelineRow[]) => void;
}

export default function PadPanel({ pad, timelineLength, onSave, onSaveAsNew }: PadPanelProps) {
  const [rows, setRows] = useState(() => cloneRows(pad.rows));
  const [rowSize, setRowSize] = useState<RowSize>("normal");
  const [saveAsOpen, setSaveAsOpen] = useState(false);
  const [newName, setNewName] = useState("");

  useEffect(() => {
    setRows(cloneRows(pad.rows));
    setSaveAsOpen(false);
    setNewName("");
  }, [pad.id, pad.rows]);

  const dirty = !rowsEqual(rows, pad.rows);

  const toggle = (rowIndex: number, step: number) => {
    setRows((current) => toggleStep(current, rowIndex, step));
  };

  const reset = () => {
    setRows(cloneRows(pad.rows));
    setSaveAsOpen(false);
    setNewName("");
  };

  const save = () => {
    onSave({ ...pad, rows: cloneRows(rows) });
  };

  const createNew = () => {
    const name = newName.trim();
    if (!name) return;
    onSaveAsNew(name, cloneRows(rows));
  };

  return (
    <article
      className="panel pad-panel"
      data-row-size={rowSize}
      aria-label={`Pad editor ${pad.label} ${pad.name}`}
    >
      <PatternToolbar
        variant="pad"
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
      <PatternGrid variant="pad" rows={rows} timelineLength={timelineLength} onToggle={toggle} />
    </article>
  );
}
