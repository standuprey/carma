import { X } from "lucide-react";
import { useKeymap } from "../input/keymap";
import "./aiSidebar.css";

interface AiDiscussionSidebarProps {
  prompt: string;
  onClose: () => void;
}

export default function AiDiscussionSidebar({ prompt, onClose }: AiDiscussionSidebarProps) {
  useKeymap([{ keys: ["escape"], label: "Stop AI assistant", run: onClose }]);

  return (
    <aside className="ai-sidebar" aria-label="AI discussion">
      <header className="ai-sidebar-head">
        <div>
          <h2>AI discussion</h2>
          <span>Visible state only</span>
        </div>
        <button type="button" className="ai-sidebar-close" aria-label="Close AI discussion" onClick={onClose}>
          <X size={14} aria-hidden="true" />
        </button>
      </header>
      <div className="ai-sidebar-messages">
        <article className="ai-message user">
          <span className="ai-role">You</span>
          <p>{prompt}</p>
        </article>
        <article className="ai-message assistant pending" aria-live="polite">
          <span className="ai-role">Assistant</span>
          <p>
            Waiting for LLM answer
            <span className="ai-waiting-dots" aria-hidden="true"><i /><i /><i /></span>
          </p>
        </article>
      </div>
    </aside>
  );
}
