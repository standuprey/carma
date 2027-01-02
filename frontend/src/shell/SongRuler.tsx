interface SongRulerProps {
  queued: boolean;
  bars: number;
}

export default function SongRuler({ queued, bars }: SongRulerProps) {
  return (
    <div className="song-ruler" aria-hidden="true">
      <div className="song-ruler-side">{queued && <span className="queue-chip">queued</span>}</div>
      <div
        className="bar-numbers"
        style={{ gridTemplateColumns: `repeat(${bars}, var(--bar-width))` }}
      >
        {Array.from({ length: bars }, (_, index) => (
          <span key={index}>{index + 1}</span>
        ))}
      </div>
    </div>
  );
}
