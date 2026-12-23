import type { PadPattern } from "../state/fixtures";

interface PadEditorProps {
  pad: PadPattern;
}

const PADS = Array.from({ length: 16 }, (_, index) => index);

export default function PadEditor({ pad }: PadEditorProps) {
  return (
    <article className="panel pad-panel" aria-label={`Pad editor ${pad.label} ${pad.name}`}>
      <div className="pad-bank">
        {PADS.map((index) => (
          <i key={index} className={pad.pads.includes(index) ? "on" : undefined} />
        ))}
      </div>
    </article>
  );
}
