import { itemLabel, type Fixtures, type Section } from "../state/fixtures";

interface SongRowProps {
  section: Section;
  title: string;
  items: { id: string; label: string; name: string }[];
  slotIds: string[];
  fixtures: Fixtures;
  selectedId: string;
  playing: boolean;
  bar: number;
  onSelect: (id: string) => void;
}

export default function SongRow({
  section,
  title,
  items,
  slotIds,
  fixtures,
  selectedId,
  playing,
  bar,
  onSelect,
}: SongRowProps) {
  const columns = slotIds.length;
  const playheadLeft = `calc(${playing ? bar : 0} * ((100% - ${(columns - 1) * 4}px) / ${columns} + 4px))`;
  const labels = slotIds.map((id) => itemLabel(fixtures, section, id));
  const distinctLabels = [...new Set(labels)];
  const variantFor = (label: string) => {
    const index = distinctLabels.indexOf(label);
    if (index <= 0) return "";
    return index === 1 ? " alt" : " alt-2";
  };

  return (
    <section className={`song-row ${section}`} aria-label={title}>
      <div className="song-label"><span>{title}</span></div>
      <div className="song-available" aria-label={`Available ${title} items`}>
        {items.map((item) => (
          <button
            type="button"
            key={item.id}
            className={`song-pick${selectedId === item.id ? " selected" : ""}`}
            aria-pressed={selectedId === item.id}
            onClick={() => onSelect(item.id)}
          >
            <b>{item.label}</b>
            <span>{item.name}</span>
          </button>
        ))}
      </div>
      <div className="song-sequence" role="group" aria-label={`${title} song lane`}>
        {slotIds.map((id, index) => {
          const label = labels[index];
          return (
            <span key={`${id}-${index}`} className={`seq-block${variantFor(label)}`}>
              {label}
            </span>
          );
        })}
        <span className="song-playhead" aria-hidden="true" style={{ left: playheadLeft }} />
      </div>
    </section>
  );
}
