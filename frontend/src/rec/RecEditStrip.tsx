import { useState, type Dispatch, type FormEvent } from "react";
import type { RecAudio } from "../state/rec";
import type { ShellAction } from "../state/shellState";

interface RecEditStripProps {
  audio: RecAudio | null;
  dispatch: Dispatch<ShellAction>;
}

export default function RecEditStrip({ audio, dispatch }: RecEditStripProps) {
  const [prompt, setPrompt] = useState("");

  const submit = (event: FormEvent<HTMLFormElement>) => {
    event.preventDefault();
    if (!audio || !prompt.trim()) return;
    dispatch({ type: "recSubmitPrompt", prompt });
    setPrompt("");
  };

  return (
    <form className={`edit-strip${audio ? "" : " disabled"}`} onSubmit={submit}>
      <label className="field-label" htmlFor="rec-ai-prompt">AI prompt</label>
      <div className="prompt-row">
        <input
          id="rec-ai-prompt"
          className="text-input"
          type="text"
          placeholder="Modify waveform or create a plugin…"
          aria-label="AI prompt"
          value={prompt}
          disabled={!audio}
          onChange={(event) => setPrompt(event.currentTarget.value)}
        />
        <button type="submit" className="btn" disabled={!audio}>Send</button>
      </div>
      {audio?.pendingPrompt && (
        <div className="prompt-status" role="status">
          <i aria-hidden="true" /> Prompt pending: “{audio.pendingPrompt}” · visible state only
        </div>
      )}
      <p className="hint">Visible in-memory state only. No audio or model call.</p>
    </form>
  );
}
