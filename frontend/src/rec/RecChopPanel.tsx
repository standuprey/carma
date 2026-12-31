import type { Dispatch } from "react";
import { formatRecTime, parseRecTime, type RecAudio } from "../state/rec";
import type { ShellAction } from "../state/shellState";
import RovingList from "../input/RovingList";

interface RecChopPanelProps {
  audio: RecAudio;
  dispatch: Dispatch<ShellAction>;
}

const SWATCHES = ["one", "two", "three"];

export default function RecChopPanel({ audio, dispatch }: RecChopPanelProps) {
  const selectedCount = audio.regions.filter((region) => region.selected && region.end > region.start).length;

  const setTime = (id: string, field: "start" | "end", value: string) => {
    const parsed = parseRecTime(value);
    if (parsed === null) return;
    dispatch({ type: "recUpdateRegion", id, patch: { [field]: parsed } });
  };

  return (
    <div className="chop-panel">
      <div className="chop-list-head">
        <span>Auto-detected regions</span>
        <span>{audio.regions.length} {audio.regions.length === 1 ? "region" : "regions"}</span>
      </div>
      <RovingList className="chop-list">
        {audio.regions.map((region, index) => (
          <div key={region.id} className={`chop-item${region.selected ? " selected" : ""}`} data-region-id={region.id}>
            <label className="chop-check">
              <input
                className="state"
                type="checkbox"
                data-list-item
                data-list-name={`Chop ${index + 1}`}
                autoFocus={index === 0}
                checked={region.selected}
                aria-label={`Select Chop ${index + 1}`}
                onChange={(event) =>
                  dispatch({
                    type: "recUpdateRegion",
                    id: region.id,
                    patch: { selected: event.currentTarget.checked },
                  })
                }
              />
              <span aria-hidden="true" />
            </label>
            <span className={`chop-swatch ${SWATCHES[index % SWATCHES.length]}`} aria-hidden="true" />
            <span className="chop-name">Chop {index + 1}</span>
            <label className="time-field">
              <span>Start</span>
              <input
                type="text"
                value={formatRecTime(region.start)}
                aria-label={`Chop ${index + 1} start`}
                onChange={(event) => setTime(region.id, "start", event.currentTarget.value)}
              />
            </label>
            <label className="time-field">
              <span>End</span>
              <input
                type="text"
                value={formatRecTime(region.end)}
                aria-label={`Chop ${index + 1} end`}
                onChange={(event) => setTime(region.id, "end", event.currentTarget.value)}
              />
            </label>
            <button
              type="button"
              className="icon-btn"
              aria-label={`Remove Chop ${index + 1}`}
              onClick={() => dispatch({ type: "recRemoveRegion", id: region.id })}
            >
              ×
            </button>
          </div>
        ))}
        <button type="button" className="btn ghost add-region" onClick={() => dispatch({ type: "recAddRegion" })}>
          + Add region
        </button>
      </RovingList>
      <div className="chop-actions">
        <span className="chop-summary">
          {selectedCount} selected {selectedCount === 1 ? "chop" : "chops"}
        </span>
        <button type="button" className="btn ghost" onClick={() => dispatch({ type: "recCancelChop" })}>
          Cancel
        </button>
        <button
          type="button"
          className="btn primary"
          disabled={selectedCount === 0}
          onClick={() => dispatch({ type: "recSaveChops" })}
        >
          Save chops as sounds
        </button>
      </div>
      <p className="hint">
        Saving creates in-memory sounds named “{audio.name} chop 1”, “{audio.name} chop 2” and opens Lib →
        Sounds filtered to them. Nothing is written to disk.
      </p>
    </div>
  );
}
