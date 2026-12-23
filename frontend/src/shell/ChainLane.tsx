import { itemLabel, type Fixtures, type Section } from "../state/fixtures";

interface ChainLaneProps {
  section: Section;
  title: string;
  slotIds: string[];
  fixtures: Fixtures;
  playing: boolean;
  bar: number;
}

export default function ChainLane({ section, title, slotIds, fixtures, playing, bar }: ChainLaneProps) {
  return (
    <>
      <div className="chain-only slots" role="group" aria-label={`${title} chain lane`}>
        {slotIds.map((id, index) => (
          <span key={`${id}-${index}`}>{itemLabel(fixtures, section, id)}</span>
        ))}
      </div>
      {playing && (
        <div
          className="chain-playhead"
          aria-hidden="true"
          style={{ transform: `translateX(calc(${bar} * (100% + 4px)))` }}
        />
      )}
    </>
  );
}
