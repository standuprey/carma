import type { CSSProperties } from "react";

const STRIPS = [
  { name: "Beat", tone: "beat", pos: 72 },
  { name: "Pad", tone: "pad", pos: 64 },
  { name: "Bass", tone: "bass", pos: 58 },
  { name: "Verb", tone: "neutral", pos: 42 },
  { name: "Delay", tone: "neutral", pos: 38 },
  { name: "Out", tone: "out", pos: 80 },
];

export default function Mixer() {
  return (
    <footer className="mixer" aria-label="Mixer">
      {STRIPS.map((strip) => (
        <div className={`strip ${strip.tone}`} key={strip.name}>
          <div className="strip-head"><i className="dot" /><span>{strip.name}</span></div>
          <div className="strip-body">
            <div className="fader">
              <span className="cap" style={{ "--pos": `${strip.pos}%` } as CSSProperties} />
            </div>
            <div className="meter"><i /><i /></div>
          </div>
        </div>
      ))}
    </footer>
  );
}
