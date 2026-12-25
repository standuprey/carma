import { useEffect, useState } from "react";
import { cloneRows, type TimelineRow } from "../state/fixtures";
import { rowsEqual, toggleStep, type TimelineLength } from "./timeline";
import type { RowSize } from "./RowSizeSwitch";
import PatternGrid from "./PatternGrid";
import PatternToolbar from "./PatternToolbar";

interface PatternPanelProps {
  variant: "beat" | "pad";
  itemId: string;
  ariaLabel: string;
  baseRows: TimelineRow[];
  draft?: TimelineRow[];
  timelineLength: TimelineLength;
  rowSize: RowSize;
  onRowSize: (size: RowSize) => void;
  onDraftChange: (rows: TimelineRow[]) => void;
  onDraftClear: () => void;
  onSave: (rows: TimelineRow[]) => void;
  onSaveAsNew: (name: string, rows: TimelineRow[]) => void;
}

export default function PatternPanel({
  variant,
  itemId,
  ariaLabel,
  baseRows,
  draft,
  timelineLength,
  rowSize,
  onRowSize,
  onDraftChange,
  onDraftClear,
  onSave,
  onSaveAsNew,
}: PatternPanelProps) {
  const [saveAsOpen, setSaveAsOpen] = useState(false);
  const [newName, setNewName] = useState("");

  useEffect(() => {
    setSaveAsOpen(false);
    setNewName("");
  }, [itemId]);

  const rows = draft ?? baseRows;
  const dirty = !rowsEqual(rows, baseRows);

  useEffect(() => {
    if (!dirty) {
      setSaveAsOpen(false);
      setNewName("");
    }
  }, [dirty]);

  const toggle = (rowIndex: number, step: number) => {
    onDraftChange(toggleStep(rows, rowIndex, step));
  };

  const reset = () => {
    onDraftClear();
    setSaveAsOpen(false);
    setNewName("");
  };

  const save = () => {
    onSave(cloneRows(rows));
    onDraftClear();
    setSaveAsOpen(false);
    setNewName("");
  };

  const createNew = () => {
    const name = newName.trim();
    if (!name) return;
    onSaveAsNew(name, cloneRows(rows));
    onDraftClear();
    setSaveAsOpen(false);
    setNewName("");
  };

  return (
    <article
      className={`panel ${variant}-panel`}
      data-row-size={rowSize}
      aria-label={ariaLabel}
    >
      <PatternToolbar
        variant={variant}
        rowSize={rowSize}
        onRowSize={onRowSize}
        dirty={dirty}
        saveAsOpen={saveAsOpen}
        newName={newName}
        onNewName={setNewName}
        onReset={reset}
        onSave={save}
        onToggleSaveAs={() => setSaveAsOpen((open) => !open)}
        onCreateNew={createNew}
      />
      <PatternGrid variant={variant} rows={rows} timelineLength={timelineLength} onToggle={toggle} />
    </article>
  );
}
