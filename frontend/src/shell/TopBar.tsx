import { Circle, LayoutGrid, Settings } from "lucide-react";
import CarmaMark from "../CarmaMark";
import type { Mode, Screen } from "../state/fixtures";

interface TopBarProps {
  screen: Screen;
  playing: boolean;
  bar: number;
  bars?: number;
  divisions?: number;
  onTogglePlay: () => void;
  onMode: (mode: Mode) => void;
  onScreen: (screen: Screen) => void;
  onUndo?: () => void;
}

export default function TopBar({
  screen,
  playing,
  bar,
  bars = 4,
  divisions = 16,
  onTogglePlay,
  onMode,
  onScreen,
  onUndo,
}: TopBarProps) {
  return (
    <header className="topbar">
      <div className="brand">
        <div className="mark">
          <CarmaMark size={24} />
        </div>
        <span className="wordmark">carma</span>
        {screen === "bar" && (
          <div className="topbar-meta">
            <div className="bars-control">
              <span className="control-label"># of bars</span>
              <span className="seg active">{bars}</span>
            </div>
            <div className="divisions-control">
              <span className="control-label"># of divisions per bar</span>
              <span className="seg active">{divisions}</span>
            </div>
          </div>
        )}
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
        <button type="button" className="nav-icon undo-btn" aria-label="Undo" title="Undo" onClick={onUndo}>
          <svg viewBox="0 0 24 24" aria-hidden="true" width="16" height="16">
            <path d="M9 7H5v4" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" strokeLinejoin="round" />
            <path d="M5 11c1.5-3.5 4.5-5 8-4 3 .8 5 3 5 6 0 3.5-3 6-7 6H8" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" strokeLinejoin="round" />
          </svg>
        </button>
        <div className="mode-switch" role="group" aria-label="Mode">
          <button type="button" className={`mode-option${screen === "bar" ? " active" : ""}`} aria-pressed={screen === "bar"} onClick={() => onMode("bar")}>
            Bar
          </button>
          <button type="button" className={`mode-option${screen === "song" ? " active" : ""}`} aria-pressed={screen === "song"} onClick={() => onMode("song")}>
            Song
          </button>
        </div>
        <nav className="screen-nav" aria-label="Screens">
          <button type="button" className={`nav-icon${screen === "rec" ? " active" : ""}`} aria-label="Rec" aria-pressed={screen === "rec"} data-tip="Rec" title="Rec" onClick={() => onScreen("rec")}>
            <Circle size={16} fill="currentColor" strokeWidth={0} />
          </button>
          <button type="button" className={`nav-icon${screen === "lib" ? " active" : ""}`} aria-label="Lib" aria-pressed={screen === "lib"} data-tip="Lib" title="Lib" onClick={() => onScreen("lib")}>
            <LayoutGrid size={16} strokeWidth={1.8} />
          </button>
          <button type="button" className={`nav-icon${screen === "settings" ? " active" : ""}`} aria-label="Settings" aria-pressed={screen === "settings"} data-tip="Settings" title="Settings" onClick={() => onScreen("settings")}>
            <Settings size={16} strokeWidth={1.8} />
          </button>
        </nav>
      </div>
    </header>
  );
}
