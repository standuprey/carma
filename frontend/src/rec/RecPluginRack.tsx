import { useState, type Dispatch, type FormEvent } from "react";
import { DEFAULT_REC_PLUGIN_SLOTS, type RecAudio } from "../state/rec";
import type { ShellAction } from "../state/shellState";
import "../components/pluginSlots.css";
import RovingList from "../input/RovingList";
import AiDiscussionSidebar from "../components/AiDiscussionSidebar";
import PluginSlotCard from "../components/PluginSlotCard";
import { pluginForSlot } from "../components/pluginFixtures";

interface RecPluginRackProps {
  audio: RecAudio | null;
  dispatch: Dispatch<ShellAction>;
}

export default function RecPluginRack({ audio, dispatch }: RecPluginRackProps) {
  const [prompt, setPrompt] = useState("");
  const [discussionSlot, setDiscussionSlot] = useState<string | null>(null);
  const slots = audio?.pluginSlots ?? [...DEFAULT_REC_PLUGIN_SLOTS];
  const disabled = !audio;
  const discussionPlugin = discussionSlot ? pluginForSlot(discussionSlot) : null;

  const submit = (event: FormEvent<HTMLFormElement>) => {
    event.preventDefault();
    if (!audio || !prompt.trim()) return;
    dispatch({ type: "recSubmitPrompt", prompt });
    setPrompt("");
    setDiscussionSlot(null);
  };

  return (
    <section className={`panel plugin-rack${disabled ? " disabled" : ""}`} aria-label="Plugin slots" aria-disabled={disabled}>
      <header className="panel-head">
        <h2>Plugin slots</h2>
        <span className="hint">{audio ? "Visible in-memory chain" : "Select an audio to add plugins"}</span>
      </header>
      <RovingList className="plugin-row">
        {slots.map((slot) => (
          <PluginSlotCard
            key={slot}
            slot={slot}
            disabled={disabled}
            onRemove={(name) => dispatch({ type: "recRemovePluginSlot", slot: name })}
            onDiscuss={setDiscussionSlot}
          />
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
        <p className="hint">Visible in-memory state only. No audio or model call.</p>
      </form>
      {discussionPlugin ? (
        <AiDiscussionSidebar
          title={discussionPlugin.name}
          messages={discussionPlugin.discussion}
          onClose={() => setDiscussionSlot(null)}
        />
      ) : audio?.pendingPrompt ? (
        <AiDiscussionSidebar
          title="new plugin"
          messages={[{ role: "user", content: audio.pendingPrompt }]}
          waiting
          onClose={() => dispatch({ type: "recClearPrompt" })}
        />
      ) : null}
    </section>
  );
}
