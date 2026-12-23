import { Settings } from "lucide-react";
import CarmaMark from "../CarmaMark";
import type { Mode } from "../state/fixtures";

interface TopBarProps {
  mode: Mode;
  playing: boolean;
  bar: number;
  onTogglePlay: () => void;
  onMode: (mode: Mode) => void;
}

export default function TopBar({ mode, playing, bar, onTogglePlay, onMode }: TopBarProps) {
  return (
    <header className="topbar">
      <div className="brand">
        <div className="mark">
          <CarmaMark size={24} />
        </div>
        <span className="wordmark">carma</span>
      </div>

      <div className="transport" aria-label="Transport">
        <button type="button" className="transport-btn" title="Play / stop" aria-label={playing ? "Stop" : "Play"} onClick={onTogglePlay}>
          <span className="icon-play" aria-hidden="true" />
          <span className="icon-stop" aria-hidden="true" />
        </button>
        <span className="readout-value">{String(bar + 1).padStart(3, "0")}.1</span>
        <span className="readout-value">120 <small>BPM</small></span>
        <span className="readout-value">4/4</span>
        <div className="mini-meter" aria-hidden="true"><i /><i /></div>
      </div>

      <div className="top-actions">
        <div className="mode-switch" role="group" aria-label="Mode">
          <button type="button" className={`mode-option${mode === "design" ? " active" : ""}`} aria-pressed={mode === "design"} onClick={() => onMode("design")}>
            Design
          </button>
          <button type="button" className={`mode-option${mode === "chain" ? " active" : ""}`} aria-pressed={mode === "chain"} onClick={() => onMode("chain")}>
            Chain
          </button>
        </div>
        <button type="button" className="settings-btn" aria-label="Settings">
          <Settings size={16} strokeWidth={1.8} />
        </button>
      </div>
    </header>
  );
}
