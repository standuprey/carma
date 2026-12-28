import { useState, type ChangeEvent, type Dispatch } from "react";
import type { RecAudio } from "../state/rec";
import type { ShellAction } from "../state/shellState";

interface RecCaptureBarProps {
  audio: RecAudio | null;
  dispatch: Dispatch<ShellAction>;
}

export default function RecCaptureBar({ audio, dispatch }: RecCaptureBarProps) {
  const [monitors, setMonitors] = useState(["Monitor · Output 1-2"]);

  const handleImport = (event: ChangeEvent<HTMLInputElement>) => {
    const file = event.currentTarget.files?.[0];
    if (file) dispatch({ type: "recImportAudio", name: file.name });
    event.currentTarget.value = "";
  };

  return (
    <div className="capture-bar">
      <div className="inputs-row">
        <span className="bar-label">Inputs</span>
        <label className="input-chip">
          <input className="state" type="checkbox" defaultChecked aria-label="Input 1" />
          Input 1 · Scarlett Solo
        </label>
        <label className="input-chip">
          <input className="state" type="checkbox" aria-label="Input 2" />
          Input 2 · Scarlett Solo
        </label>
        {monitors.map((monitor) => (
          <span className="monitor-chip" key={monitor}>{monitor}</span>
        ))}
        <button
          type="button"
          className="btn ghost small"
          onClick={() => setMonitors((items) => [...items, `Monitor · Output ${items.length + 1}-${items.length + 2}`])}
        >
          + Monitor
        </button>
      </div>
      <div className="capture-actions">
        <button
          type="button"
          className={`record-btn${audio?.recording ? " active" : ""}`}
          aria-label={audio?.recording ? "Stop recording" : "Start recording"}
          onClick={() => dispatch({ type: "recStartOrStop" })}
        >
          <span className="rec-dot" aria-hidden="true" />
          {audio?.recording ? "Stop" : "Rec"}
        </button>
        <label className="btn import-btn">
          <input className="state" type="file" accept="audio/*" aria-label="Import audio file" onChange={handleImport} />
          Import
        </label>
      </div>
    </div>
  );
}
