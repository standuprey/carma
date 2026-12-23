interface BeatAddSectionsProps {
  selectedName: string;
  onCreate: () => void;
}

const CHOPPER_WAVE =
  "M0 58 L18 34 L32 68 L48 24 L66 60 L82 38 L98 72 L116 20 L132 54 L150 42 L168 74 L186 28 L204 58 L222 40 L240 68 L258 22 L276 56 L294 34 L312 68 L330 26 L348 60 L366 38 L384 72 L402 24 L420 54 L438 40 L456 70 L474 28 L492 58 L510 36 L528 68 L546 22 L564 56 L582 40 L600 72 L618 26 L636 60 L654 38 L672 70 L690 30 L708 58 L726 40 L744 68 L762 24 L780 54 L800 44";
const EDITOR_WAVE =
  "M0 44 L22 30 L40 50 L58 24 L78 46 L98 34 L118 52 L138 22 L158 44 L178 32 L198 52 L218 26 L238 46 L258 34 L278 52 L298 24 L318 44 L338 32 L358 52 L378 26 L398 46 L418 34 L438 52 L458 24 L478 44 L498 34 L518 52 L538 26 L558 46 L578 34 L598 52 L618 24 L638 44 L658 32 L678 52 L698 26 L718 46 L738 34 L758 52 L778 24 L800 42";
const SLICES = [16, 31, 48, 63, 81];
const ENVELOPE = [
  [40, 22],
  [130, 12],
  [250, 28],
  [370, 16],
  [500, 30],
  [620, 14],
  [760, 26],
];

export default function BeatAddSections({ selectedName, onCreate }: BeatAddSectionsProps) {
  return (
    <>
      <section className="add-section">
        <div className="add-sec-head">
          <h3 className="add-sec-title">Sampler and chopper</h3>
          <div className="add-sec-actions">
            <button type="button" className="ghost-btn">Record</button>
            <button type="button" className="ghost-btn">Import</button>
          </div>
        </div>
        <div className="chopper">
          <svg className="chopper-wave" viewBox="0 0 800 90" preserveAspectRatio="none" aria-hidden="true">
            <path d={CHOPPER_WAVE} />
          </svg>
          {SLICES.map((left) => (
            <span key={left} className="slice-line" style={{ left: `${left}%` }} />
          ))}
        </div>
        <div className="add-section-foot">
          <span className="add-hint">Click to slice, drag to move</span>
          <button type="button" className="create-btn" onClick={onCreate}>Create beat</button>
        </div>
      </section>

      <section className="add-section">
        <div className="add-sec-head">
          <h3 className="add-sec-title">Wave editor</h3>
          <span className="add-sec-meta">{selectedName}</span>
        </div>
        <div className="wave-editor">
          <span className="trim-handle left" />
          <span className="trim-handle right" />
          <svg className="editor-wave" viewBox="0 0 800 70" preserveAspectRatio="none" aria-hidden="true">
            <path d={EDITOR_WAVE} />
            <polyline className="env-line" points={ENVELOPE.map(([x, y]) => `${x},${y}`).join(" ")} />
            {ENVELOPE.map(([x, y]) => <circle key={x} cx={x} cy={y} r="4" />)}
          </svg>
        </div>
        <div className="add-section-foot">
          <span className="add-hint">Trim · Fade · Envelope · Pitch · Reverse</span>
        </div>
      </section>
    </>
  );
}
