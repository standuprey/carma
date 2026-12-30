import { useState } from "react";

interface PluginSelectorProps {
  label: string;
  options?: string[];
  defaultValue?: number;
}

export default function PluginSelector({ label, options = ["Off", "On"], defaultValue = 0 }: PluginSelectorProps) {
  const [index, setIndex] = useState(Math.min(Math.max(0, defaultValue), Math.max(0, options.length - 1)));
  const value = options[index] ?? options[0];
  const angle = options.length > 1 ? -135 + (index / (options.length - 1)) * 270 : -135;
  const move = (delta: number) => {
    setIndex((current) => (current + delta + options.length) % options.length);
  };

  return (
    <div
      className="plugin-control knob-control selector-knob"
      role="slider"
      tabIndex={0}
      aria-label={`${label} selector`}
      aria-valuemin={0}
      aria-valuemax={Math.max(0, options.length - 1)}
      aria-valuenow={index}
      aria-valuetext={value}
      onClick={() => move(1)}
      onKeyDown={(event) => {
        if (event.key === "ArrowUp" || event.key === "ArrowRight") {
          event.preventDefault();
          move(1);
        } else if (event.key === "ArrowDown" || event.key === "ArrowLeft") {
          event.preventDefault();
          move(-1);
        }
      }}
      onWheel={(event) => {
        event.preventDefault();
        move(event.deltaY < 0 ? 1 : -1);
      }}
    >
      <svg className="knob-dial" viewBox="0 0 32 32" aria-hidden="true">
        <circle cx="16" cy="16" r="11" className="knob-track" />
        <circle
          cx="16"
          cy="16"
          r="11"
          className="knob-selector-ring"
          strokeDasharray={`${((index + 1) / options.length) * 69.1} 69.1`}
          transform="rotate(135 16 16)"
        />
        <line x1="16" y1="16" x2="16" y2="7" className="knob-needle" transform={`rotate(${angle} 16 16)`} />
      </svg>
      <span className="plugin-control-label" title={label}>{label}</span>
      <span className="selector-value" title={value}>{value}</span>
    </div>
  );
}
