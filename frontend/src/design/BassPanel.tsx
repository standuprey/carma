import type { BassTake } from "../state/fixtures";
import type { TimelineLength } from "./timeline";

interface BassPanelProps {
  take: BassTake;
  timelineLength: TimelineLength;
}

export default function BassPanel({ take, timelineLength }: BassPanelProps) {
  const cells = Array.from({ length: timelineLength }, (_, index) => (
    <i key={index} className="grid-cell" />
  ));

  return (
    <article className="panel bass-panel" aria-label={`Bass editor ${take.label} ${take.name}`}>
      <div className="grid-row">
        <span className="row-label">Wave</span>
        <div className="bass-steps">
          <div className="steps bass-grid" aria-hidden="true">{cells}</div>
          <svg className="bass-wave" viewBox="0 0 400 80" preserveAspectRatio="none" aria-hidden="true">
            <path d={take.waveform} />
          </svg>
        </div>
      </div>
    </article>
  );
}
