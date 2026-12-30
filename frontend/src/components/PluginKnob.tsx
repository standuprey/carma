import { useRef, useState, type PointerEvent as ReactPointerEvent, type WheelEvent as ReactWheelEvent } from "react";

interface PluginKnobProps {
  label: string;
  defaultValue?: number;
}

function clamp(value: number): number {
  return Math.min(1, Math.max(0, value));
}

export default function PluginKnob({ label, defaultValue = 0.5 }: PluginKnobProps) {
  const [value, setValue] = useState(clamp(defaultValue));
  const drag = useRef<{ startY: number; startValue: number } | null>(null);
  const angle = -135 + value * 270;

  const onPointerDown = (event: ReactPointerEvent<HTMLDivElement>) => {
    event.currentTarget.setPointerCapture?.(event.pointerId);
    drag.current = { startY: event.clientY, startValue: value };
  };
  const onPointerMove = (event: ReactPointerEvent<HTMLDivElement>) => {
    if (!drag.current) return;
    setValue(clamp(drag.current.startValue + (drag.current.startY - event.clientY) / 100));
  };
  const onPointerUp = () => {
    drag.current = null;
  };
  const onWheel = (event: ReactWheelEvent<HTMLDivElement>) => {
    event.preventDefault();
    setValue((current) => clamp(current + (event.deltaY < 0 ? 0.05 : -0.05)));
  };

  return (
    <div
      className="plugin-control knob-control"
      role="slider"
      tabIndex={0}
      aria-label={`${label} knob`}
      aria-valuemin={0}
      aria-valuemax={100}
      aria-valuenow={Math.round(value * 100)}
      onKeyDown={(event) => {
        if (event.key === "ArrowUp" || event.key === "ArrowRight") {
          event.preventDefault();
          setValue((current) => clamp(current + 0.05));
        } else if (event.key === "ArrowDown" || event.key === "ArrowLeft") {
          event.preventDefault();
          setValue((current) => clamp(current - 0.05));
        }
      }}
      onPointerDown={onPointerDown}
      onPointerMove={onPointerMove}
      onPointerUp={onPointerUp}
      onPointerCancel={onPointerUp}
      onWheel={onWheel}
    >
      <svg className="knob-dial" viewBox="0 0 32 32" aria-hidden="true">
        <circle cx="16" cy="16" r="11" className="knob-track" />
        <circle
          cx="16"
          cy="16"
          r="11"
          className="knob-value"
          strokeDasharray={`${value * 69.1} 69.1`}
          transform="rotate(135 16 16)"
        />
        <line x1="16" y1="16" x2="16" y2="7" className="knob-needle" transform={`rotate(${angle} 16 16)`} />
      </svg>
      <span className="plugin-control-label" title={label}>{label}</span>
    </div>
  );
}
