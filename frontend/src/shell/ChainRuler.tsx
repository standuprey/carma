interface ChainRulerProps {
  queued: boolean;
}

export default function ChainRuler({ queued }: ChainRulerProps) {
  return (
    <div className="chain-ruler" aria-hidden="true">
      {queued && <span className="queue-chip">queued</span>}
      <div className="bar-numbers">
        {Array.from({ length: 8 }, (_, index) => <span key={index}>{index + 1}</span>)}
      </div>
    </div>
  );
}
