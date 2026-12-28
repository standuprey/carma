import type { RecAudio } from "../state/rec";

interface RecWaveformProps {
  audio: RecAudio | null;
}

const RULER = ["0:00", "0:03", "0:06", "0:09", "0:12"];

export default function RecWaveform({ audio }: RecWaveformProps) {
  if (!audio) {
    return (
      <div className="wave-stage">
        <div className="wave-box empty">
          <div className="empty-wave-copy">
            <strong>No audio selected</strong>
            <span>Open an audio from Lib, press Rec to create a new take, or import a file.</span>
          </div>
        </div>
      </div>
    );
  }

  const total = audio.durationSeconds > 0 ? audio.durationSeconds : 12;

  return (
    <div className={`wave-stage${audio.chopping ? " chopping" : ""}`}>
      <div className="wave-ruler" aria-hidden="true">
        {RULER.map((label) => (
          <span key={label}>{label}</span>
        ))}
      </div>
      <div
        className={`wave-box${audio.recording ? " recording" : ""}${audio.chopping ? " chop-box" : ""}`}
      >
        <svg className="waveform" viewBox="0 0 120 24" preserveAspectRatio="none" aria-hidden="true">
          <path className="wave-fill" d={audio.waveform} />
          <path className="wave-line" d={audio.waveform} />
        </svg>
        {audio.chopping &&
          audio.regions.map((region, index) => {
            const left = (region.start / total) * 100;
            const width = ((region.end - region.start) / total) * 100;
            return (
              <div
                key={region.id}
                className={`chop-region${region.selected ? " selected" : ""}`}
                style={{ left: `${left}%`, width: `${width}%` }}
              >
                <span className="region-tag">Chop {index + 1}</span>
                <i className="handle left" aria-hidden="true" />
                <i className="handle right" aria-hidden="true" />
              </div>
            );
          })}
        {audio.recording && <span className="rec-cursor" aria-hidden="true" />}
        <span className="wave-duration">{audio.duration}</span>
      </div>
    </div>
  );
}
