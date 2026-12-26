import { itemLabel, type Fixtures, type Section } from "../state/fixtures";

interface SongLaneProps {
  section: Section;
  title: string;
  slotIds: string[];
  fixtures: Fixtures;
  playing: boolean;
  bar: number;
}

export default function SongLane({ section, title, slotIds, fixtures, playing, bar }: SongLaneProps) {
  return (
    <>
      <div className="song-only slots" role="group" aria-label={`${title} song lane`}>
        {slotIds.map((id, index) => (
          <span key={`${id}-${index}`}>{itemLabel(fixtures, section, id)}</span>
        ))}
      </div>
      {playing && (
        <div
          className="song-playhead"
          aria-hidden="true"
          style={{ transform: `translateX(calc(${bar} * (100% + 4px)))` }}
        />
      )}
    </>
  );
}
