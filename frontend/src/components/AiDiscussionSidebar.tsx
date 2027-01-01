import { Pencil, X } from "lucide-react";
import { useKeymap } from "../input/keymap";
import type { DiscussionMessage } from "./pluginFixtures";
import "./aiSidebar.css";

interface AiDiscussionSidebarProps {
  id?: string;
  title: string;
  messages: DiscussionMessage[];
  waiting?: boolean;
  onRename?: (name: string) => void;
  onClose: () => void;
}

export default function AiDiscussionSidebar({
  id,
  title,
  messages,
  waiting = false,
  onRename,
  onClose,
}: AiDiscussionSidebarProps) {
  useKeymap([{ keys: ["escape"], label: "Stop AI assistant", run: onClose }]);

  return (
    <aside className="ai-sidebar" aria-label="Plugin generation chat">
      <header className="ai-sidebar-head">
        <div className="ai-sidebar-title">
          <span>Plugin generation chat{id ? ` · ${id}` : ""}</span>
          {onRename ? (
            <label className="ai-sidebar-name-field">
              <input
                className="ai-sidebar-title-input"
                aria-label="Plugin name"
                value={title}
                onChange={(event) => onRename(event.currentTarget.value)}
              />
              <Pencil size={11} aria-hidden="true" />
            </label>
          ) : (
            <h2>{title}</h2>
          )}
        </div>
        <button type="button" className="ai-sidebar-close" aria-label="Close plugin generation chat" onClick={onClose}>
          <X size={14} aria-hidden="true" />
        </button>
      </header>
      <div className="ai-sidebar-messages">
        {messages.map((message, index) => (
          <article className={`ai-message ${message.role}`} key={`${message.role}-${index}`}>
            <span className="ai-role">{message.role === "user" ? "You" : "Assistant"}</span>
            <p>{message.content}</p>
          </article>
        ))}
        {waiting && (
          <article className="ai-message assistant pending" aria-live="polite">
            <span className="ai-role">Assistant</span>
            <p>
              Waiting for LLM answer
              <span className="ai-waiting-dots" aria-hidden="true"><i /><i /><i /></span>
            </p>
          </article>
        )}
      </div>
    </aside>
  );
}
