import { Pencil, X } from "lucide-react";
import PluginKnob from "./PluginKnob";
import PluginMonitor from "./PluginMonitor";
import PluginSelector from "./PluginSelector";
import { pluginForSlot, type PluginComponent } from "./pluginFixtures";

interface PluginSlotCardProps {
  slot: string;
  disabled?: boolean;
  nameOverride?: string;
  onRemove: (slot: string) => void;
  onDiscuss: (slot: string) => void;
}

function renderComponent(component: PluginComponent) {
  if (component.kind === "knob") {
    return <PluginKnob label={component.label} defaultValue={component.defaultValue} />;
  }
  if (component.kind === "selector") {
    return <PluginSelector label={component.label} options={component.options} defaultValue={component.defaultValue} />;
  }
  return <PluginMonitor label={component.label} />;
}

export default function PluginSlotCard({ slot, disabled = false, nameOverride, onRemove, onDiscuss }: PluginSlotCardProps) {
  const plugin = pluginForSlot(slot);
  const displayName = plugin ? nameOverride ?? plugin.name : "Empty slot";

  return (
    <div className="plugin-slot">
      <div className="plugin-head">
        <div className="plugin-title">
          <span className="plugin-name">{displayName}</span>
        </div>
        <div className="plugin-head-actions">
          {plugin && (
            <button
              type="button"
              className="plugin-slot-edit"
              data-list-item
              data-list-name={`Open discussion for ${plugin.name}`}
              aria-label={`Open discussion for ${displayName}`}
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
          <div className="plugin-grid" role="group" aria-label={`${plugin.name} components`}>
            {plugin.components.map((component) => (
              <div
                key={component.id}
                className={`plugin-grid-cell ${component.kind}`}
                style={{
                  gridColumn: `${component.x + 1} / span ${component.w}`,
                  gridRow: `${component.y + 1} / span ${component.h}`,
                }}
              >
                {renderComponent(component)}
              </div>
            ))}
          </div>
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
