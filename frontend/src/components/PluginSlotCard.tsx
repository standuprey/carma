import { Pencil, X } from "lucide-react";
import { pluginForSlot } from "./pluginFixtures";

interface PluginSlotCardProps {
  slot: string;
  disabled?: boolean;
  onRemove: (slot: string) => void;
  onDiscuss: (slot: string) => void;
}

export default function PluginSlotCard({ slot, disabled = false, onRemove, onDiscuss }: PluginSlotCardProps) {
  const plugin = pluginForSlot(slot);

  return (
    <div className="plugin-slot">
      <div className="plugin-head">
        <div className="plugin-title">
          <span className="plugin-slot-id">{slot}</span>
          <span className="plugin-name">{plugin ? plugin.name : "Empty slot"}</span>
        </div>
        <div className="plugin-head-actions">
          {plugin && (
            <button
              type="button"
              className="plugin-slot-edit"
              data-list-item
              data-list-name={`Open discussion for ${plugin.name}`}
              aria-label={`Open discussion for ${plugin.name}`}
              title="Open plugin discussion"
              disabled={disabled}
              onClick={() => onDiscuss(slot)}
            >
              <Pencil size={11} aria-hidden="true" />
            </button>
          )}
          <button
            type="button"
            className="plugin-slot-delete"
            data-list-item
            data-list-name={slot}
            aria-label={`Remove plugin slot ${slot}`}
            title={`Remove ${slot}`}
            disabled={disabled}
            onClick={() => onRemove(slot)}
          >
            <X size={12} aria-hidden="true" />
          </button>
        </div>
      </div>
      <div className="plugin-body">
        {plugin ? (
          <>
            <div className="plugin-components">
              <span className="plugin-components-label">Components</span>
              <ul>
                {plugin.components.map((component) => (
                  <li key={component.label}>
                    <span className={`plugin-component-kind ${component.kind}`}>{component.kind}</span>
                    <span>{component.label}</span>
                  </li>
                ))}
              </ul>
            </div>
          </>
        ) : (
          <>
            <span className="plugin-empty">Empty slot</span>
            <span className="plugin-hint">Load a CLAP plugin</span>
          </>
        )}
      </div>
    </div>
  );
}
