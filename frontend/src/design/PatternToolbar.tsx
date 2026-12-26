import { useEffect, useRef } from "react";
import RowSizeSwitch, { type RowSize } from "./RowSizeSwitch";

interface PatternToolbarProps {
  variant: "beat" | "pad";
  rowSize: RowSize;
  onRowSize: (size: RowSize) => void;
  dirty: boolean;
  saveAsOpen: boolean;
  newName: string;
  onNewName: (name: string) => void;
  onReset: () => void;
  onSave: () => void;
  onToggleSaveAs: () => void;
  onCreateNew: () => void;
}

export default function PatternToolbar({
  variant,
  rowSize,
  onRowSize,
  dirty,
  saveAsOpen,
  newName,
  onNewName,
  onReset,
  onSave,
  onToggleSaveAs,
  onCreateNew,
}: PatternToolbarProps) {
  const nameInput = useRef<HTMLInputElement>(null);
  const saveAsButton = useRef<HTMLButtonElement>(null);

  useEffect(() => {
    if (saveAsOpen) nameInput.current?.focus();
  }, [saveAsOpen]);

  const closeSaveAs = () => {
    onToggleSaveAs();
    saveAsButton.current?.focus();
  };

  return (
    <>
      <div className="panel-tools">
        <RowSizeSwitch value={rowSize} onChange={onRowSize} label={`${variant} row thickness`} />
        {dirty && (
          <div className="dirty-actions">
            <span className="edited">Edited</span>
            <button type="button" className="tool-btn" onClick={onReset}>Reset</button>
            <button type="button" className="tool-btn primary" onClick={onSave}>Save</button>
            <button
              type="button"
              className="tool-btn"
              ref={saveAsButton}
              aria-expanded={saveAsOpen}
              onClick={onToggleSaveAs}
            >
              Save as new
            </button>
          </div>
        )}
      </div>
      {dirty && saveAsOpen && (
        <div className="save-new-row">
          <label className="sr-only" htmlFor={`${variant}-new-name`}>New {variant} name</label>
          <input
            ref={nameInput}
            id={`${variant}-new-name`}
            className="name-input"
            type="text"
            placeholder={`New ${variant} name`}
            value={newName}
            onChange={(event) => onNewName(event.currentTarget.value)}
            onKeyDown={(event) => {
              if (event.key === "Enter" && newName.trim()) {
                event.preventDefault();
                onCreateNew();
              } else if (event.key === "Escape") {
                event.preventDefault();
                closeSaveAs();
              }
            }}
          />
          <button
            type="button"
            className="tool-btn primary"
            disabled={!newName.trim()}
            onClick={onCreateNew}
          >
            Create
          </button>
          <button type="button" className="tool-btn" onClick={closeSaveAs}>Cancel</button>
        </div>
      )}
    </>
  );
}
