import type { CSSProperties } from "react";

interface PadAddSectionsProps {
  onCreate: () => void;
}

const PADS = Array.from({ length: 16 }, (_, index) => index);
const CHORD_ROWS = [
  [[0, 4], [4, 4], [8, 4], [12, 4]],
  [[0, 6], [6, 5], [11, 5]],
  [[0, 8], [8, 8]],
  [[0, 4], [4, 4], [8, 4], [12, 4]],
];

export default function PadAddSections({ onCreate }: PadAddSectionsProps) {
  return (
    <>
      <section className="add-section">
        <div className="add-sec-head">
          <h3 className="add-sec-title">Pad editor</h3>
          <button type="button" className="create-btn" onClick={onCreate}>Create pad</button>
        </div>
        <div className="add-pad-bank">
          {PADS.map((index) => <i key={index} />)}
        </div>
      </section>

      <section className="add-section">
        <h3 className="add-sec-title">Pattern editor</h3>
        <div className="chord-grid">
          {CHORD_ROWS.map((row, rowIndex) => (
            <div className="chord-row" key={rowIndex}>
              {row.map(([x, w]) => (
                <span key={`${rowIndex}-${x}`} style={{ "--x": x, "--w": w } as CSSProperties} />
              ))}
            </div>
          ))}
        </div>
        <div className="add-section-foot">
          <span className="add-hint">Steps · Velocity · Probability · Chord</span>
        </div>
      </section>
    </>
  );
}
