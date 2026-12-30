import type { Dispatch } from "react";
import { X } from "lucide-react";
import { DEFAULT_REC_PLUGIN_SLOTS, type RecAudio } from "../state/rec";
import type { ShellAction } from "../state/shellState";
import "../components/pluginSlots.css";
import RovingList from "../input/RovingList";

interface RecPluginRackProps {
  audio: RecAudio | null;
  dispatch: Dispatch<ShellAction>;
}

export default function RecPluginRack({ audio, dispatch }: RecPluginRackProps) {
  const slots = audio?.pluginSlots ?? [...DEFAULT_REC_PLUGIN_SLOTS];
  const disabled = !audio;

  return (
    <section className={`plugin-rack${disabled ? " disabled" : ""}`} aria-label="Plugin slots" aria-disabled={disabled}>
      <header className="rack-head">
        <span className="field-label">Plugin slots</span>
        <span className="hint">{audio ? "Visible in-memory chain" : "Select an audio to add plugins"}</span>
      </header>
      <RovingList className="plugin-row">
        {slots.map((slot) => (
          <div className="plugin-slot" key={slot}>
            <div className="plugin-head">
              <span className="plugin-name">{slot}</span>
              <button
                type="button"
                className="plugin-slot-delete"
                data-list-item
                data-list-name={slot}
                aria-label={`Remove plugin slot ${slot}`}
                title={`Remove ${slot}`}
                disabled={disabled}
                onClick={() => dispatch({ type: "recRemovePluginSlot", slot })}
              >
                <X size={12} aria-hidden="true" />
              </button>
            </div>
            <div className="plugin-body">
              <span className="plugin-empty">Empty slot</span>
              {audio && <span className="plugin-hint">Load a CLAP plugin</span>}
            </div>
          </div>
        ))}
        <button
          type="button"
          className="plugin-slot add"
          data-list-item
          data-list-name="Add plugin"
          aria-label="Add plugin slot"
          disabled={disabled}
          onClick={() => dispatch({ type: "recAddPluginSlot" })}
        >
          <span className="plugin-add-plus" aria-hidden="true">+</span>
          <span className="plugin-add-label">Add plugin</span>
        </button>
      </RovingList>
    </section>
  );
}
