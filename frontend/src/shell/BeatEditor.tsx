import { BEAT_ROWS, type BeatPattern } from "../state/fixtures";

interface BeatEditorProps {
  beat: BeatPattern;
  playing: boolean;
  step: number;
}

const STEPS = Array.from({ length: 16 }, (_, index) => index);

export default function BeatEditor({ beat, playing, step }: BeatEditorProps) {
  return (
    <article className="panel beat-panel" aria-label={`Beat editor ${beat.label} ${beat.name}`}>
      <div className="beat-grid">
        {BEAT_ROWS.map((row) => (
          <div className="beat-row" key={row.id}>
            <span className="row-label">{row.label}</span>
            <div className="steps">
              {STEPS.map((index) => (
                <i key={index} className={beat.steps[row.id].includes(index) ? "on" : undefined} />
              ))}
            </div>
          </div>
        ))}
        {playing && (
          <div
            className="beat-playhead"
            aria-hidden="true"
            style={{ transform: `translateX(calc(${step} * (100% + 3px)))` }}
          />
        )}
      </div>
      <div className="step-ruler" aria-hidden="true">
        {STEPS.map((index) => <span key={index}>{index + 1}</span>)}
      </div>
    </article>
  );
}
