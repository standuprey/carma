import type { BassTake } from "../state/fixtures";

interface BassEditorProps {
  take: BassTake;
}

export default function BassEditor({ take }: BassEditorProps) {
  return (
    <article className="panel bass-panel" aria-label={`Bass editor ${take.label} ${take.name}`}>
      <div className="wave-area">
        <svg className="wave" viewBox="0 0 400 80" preserveAspectRatio="none" aria-hidden="true">
          <path d={take.waveform} />
        </svg>
        <span className="beat-line" aria-hidden="true" />
      </div>
    </article>
  );
}
