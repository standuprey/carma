import type { Dispatch } from "react";
import type { RecAudio } from "../state/rec";
import type { ShellAction } from "../state/shellState";

interface RecToolbarProps {
  audio: RecAudio | null;
  chopping: boolean;
  dispatch: Dispatch<ShellAction>;
}

export default function RecToolbar({ audio, chopping, dispatch }: RecToolbarProps) {
  const unavailable = !audio || chopping;

  return (
    <header className="rec-toolbar">
      <label className="name-field">
        <span className="field-label">Audio name</span>
        <input
          className="name-input"
          type="text"
          value={audio?.name ?? ""}
          placeholder="No audio selected"
          aria-label="Audio name"
          disabled={!audio}
          onChange={(event) => dispatch({ type: "recRename", name: event.currentTarget.value })}
        />
      </label>
      <div className="toolbar" role="group" aria-label="Audio toolbar">
        <button
          type="button"
          className="tool-btn"
          disabled={unavailable}
          onClick={() => dispatch({ type: "recDuplicate" })}
        >
          Duplicate
        </button>
        <button
          type="button"
          className="tool-btn"
          disabled={unavailable}
          onClick={() => dispatch({ type: "recSave" })}
        >
          Save
        </button>
        <button
          type="button"
          className={`tool-btn chop${chopping ? " active" : ""}`}
          disabled={unavailable}
          onClick={() => dispatch({ type: "recEnterChop" })}
        >
          Chop
        </button>
      </div>
    </header>
  );
}
