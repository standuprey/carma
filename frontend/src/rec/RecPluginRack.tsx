import { useState, type Dispatch, type FormEvent } from "react";
import { X } from "lucide-react";
import { DEFAULT_REC_PLUGIN_SLOTS, type RecAudio } from "../state/rec";
import type { ShellAction } from "../state/shellState";
import "../components/pluginSlots.css";
import RovingList from "../input/RovingList";
import AiDiscussionSidebar from "../components/AiDiscussionSidebar";

interface RecPluginRackProps {
  audio: RecAudio | null;
  dispatch: Dispatch<ShellAction>;
}

export default function RecPluginRack({ audio, dispatch }: RecPluginRackProps) {
  const [prompt, setPrompt] = useState("");
  const [sidebarDismissed, setSidebarDismissed] = useState(false);
  const slots = audio?.pluginSlots ?? [...DEFAULT_REC_PLUGIN_SLOTS];
  const disabled = !audio;

  const submit = (event: FormEvent<HTMLFormElement>) => {
    event.preventDefault();
    if (!audio || !prompt.trim()) return;
    dispatch({ type: "recSubmitPrompt", prompt });
    setPrompt("");
    setSidebarDismissed(false);
  };

  return (
    <section className={`panel plugin-rack${disabled ? " disabled" : ""}`} aria-label="Plugin slots" aria-disabled={disabled}>
      <header className="panel-head">
        <h2>Plugin slots</h2>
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
      <form className="plugin-prompt" onSubmit={submit}>
        <label className="field-label" htmlFor="rec-ai-prompt">AI prompt</label>
        <div className="prompt-row">
          <input
            id="rec-ai-prompt"
            className="text-input"
            type="text"
            placeholder="Modify waveform or create a plugin…"
            aria-label="AI prompt"
            value={prompt}
            disabled={disabled}
            onChange={(event) => setPrompt(event.currentTarget.value)}
          />
          <button type="submit" className="btn" disabled={disabled}>Send</button>
        </div>
        {audio?.pendingPrompt && (
          <div className="plugin-prompt-status" role="status">
            <i aria-hidden="true" /> Prompt pending: “{audio.pendingPrompt}” · visible state only
          </div>
        )}
        <p className="hint">Visible in-memory state only. No audio or model call.</p>
      </form>
      {audio?.pendingPrompt && !sidebarDismissed && (
        <AiDiscussionSidebar prompt={audio.pendingPrompt} onClose={() => setSidebarDismissed(true)} />
      )}
    </section>
  );
}
