import { TIMELINE_LENGTHS, type TimelineLength } from "./timeline";

interface TimelineRulerProps {
  length: TimelineLength;
  onLengthChange: (length: TimelineLength) => void;
}

export default function TimelineRuler({ length, onLengthChange }: TimelineRulerProps) {
  const ticks = Array.from({ length }, (_, index) => index + 1);
  return (
    <div className="lane-row ruler-row" aria-label="Timeline ruler">
      <div className="ruler-side">
        <span className="ruler-title">Steps</span>
        <div className="len-switch" role="group" aria-label="Timeline length">
          {TIMELINE_LENGTHS.map((value) => (
            <button
              key={value}
              type="button"
              aria-pressed={value === length}
              onClick={() => onLengthChange(value)}
            >
              {value}
            </button>
          ))}
        </div>
      </div>
      <div className="ruler-main">
        <span className="row-label" aria-hidden="true" />
        <div className="steps ruler-steps" aria-hidden="true">
          {ticks.map((tick) => (
            <span key={tick} className="tick">{tick}</span>
          ))}
        </div>
      </div>
    </div>
  );
}
