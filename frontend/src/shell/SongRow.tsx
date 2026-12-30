import { useEffect, useRef, useState } from "react";
import { itemLabel, type Fixtures, type Section, type SongClip } from "../state/fixtures";
import { useKeymap } from "../input/keymap";

interface SongRowProps {
  section: Section;
  title: string;
  items: { id: string; label: string; name: string }[];
  clips: SongClip[];
  bars: number;
  fixtures: Fixtures;
  selectedId: string;
  playing: boolean;
  bar: number;
  onAddClip: (itemId: string, repeat: number) => void;
}

const ADD_WIDTH = 4;
const MIN_REPEAT = 1;
const MAX_REPEAT = 128;

export default function SongRow({
  section,
  title,
  items,
  clips,
  bars,
  fixtures,
  selectedId,
  playing,
  bar,
  onAddClip,
}: SongRowProps) {
  const [pickerOpen, setPickerOpen] = useState(false);
  const [pickedId, setPickedId] = useState(selectedId);
  const [repeat, setRepeat] = useState("4");
  const selectRef = useRef<HTMLSelectElement>(null);

  useEffect(() => {
    if (pickerOpen) selectRef.current?.focus();
  }, [pickerOpen]);

  let cursor = 0;
  const placed = clips.map((clip) => {
    const start = cursor;
    cursor += clip.repeat;
    return { clip, start };
  });
  const total = cursor;

  const labels = clips.map((clip) => itemLabel(fixtures, section, clip.itemId));
  const distinctLabels = [...new Set(labels)];
  const variantFor = (label: string) => {
    const index = distinctLabels.indexOf(label);
    if (index <= 0) return "";
    return index === 1 ? " alt" : " alt-2";
  };

  const togglePicker = () => {
    if (!pickerOpen) {
      setPickedId(items.some((item) => item.id === selectedId) ? selectedId : items[0]?.id ?? "");
      setRepeat("4");
    }
    setPickerOpen((open) => !open);
  };

  const addClip = () => {
    if (!pickedId) return;
    const count = Math.min(MAX_REPEAT, Math.max(MIN_REPEAT, Math.trunc(Number(repeat)) || MIN_REPEAT));
    onAddClip(pickedId, count);
    setPickerOpen(false);
  };

  const laneKey = section === "beat" ? "b" : section === "pad" ? "p" : "a";
  const laneTitle = section === "beat" ? "Beats" : section === "pad" ? "Pads" : "Bass";
  useKeymap(
    pickerOpen
      ? [{ keys: ["escape"], label: `Close ${laneTitle} add menu`, run: () => setPickerOpen(false) }]
      : [{ keys: [laneKey], label: `Add clip to ${laneTitle}`, run: togglePicker }],
  );

  return (
    <section className={`song-row ${section}`} aria-label={title}>
      <div className="song-row-side">
        <div className="song-label"><span>{title}</span></div>
      </div>
      <div
        className="song-sequence"
        role="group"
        aria-label={`${title} song lane`}
        style={{ gridTemplateColumns: `repeat(${bars}, var(--bar-width))` }}
      >
        {placed.map(({ clip, start }) => {
          const label = itemLabel(fixtures, section, clip.itemId);
          const item = items.find((entry) => entry.id === clip.itemId);
          return (
            <span
              key={clip.id}
              className={`seq-block${variantFor(label)}`}
              title={`${item?.name ?? label} for ${clip.repeat} bars`}
              style={{ gridColumn: `${start + 1} / span ${clip.repeat}`, gridRow: 1 }}
            >
              {label} x {clip.repeat}
            </span>
          );
        })}
        <button
          type="button"
          className="song-add-btn"
          aria-label={`Add to ${title} song`}
          aria-expanded={pickerOpen}
          onClick={togglePicker}
          style={{ gridColumn: `${total + 1} / span ${ADD_WIDTH}`, gridRow: 1 }}
        >
          +
        </button>
        {pickerOpen && (
          <div
            className="song-add-menu"
            role="dialog"
            aria-label={`Add ${title} clip`}
            style={{ left: `calc(${total} * var(--bar-width))` }}
          >
            <label className="song-add-field">
              <span>Bar</span>
              <select
                ref={selectRef}
                aria-label={`Choose ${title} bar`}
                value={pickedId}
                onChange={(event) => setPickedId(event.target.value)}
              >
                {items.map((item) => (
                  <option key={item.id} value={item.id}>
                    {item.label} — {item.name}
                  </option>
                ))}
              </select>
            </label>
            <label className="song-add-field">
              <span>Repeat</span>
              <input
                type="number"
                aria-label="Repeat bars"
                min={MIN_REPEAT}
                max={MAX_REPEAT}
                value={repeat}
                onChange={(event) => setRepeat(event.target.value)}
                onKeyDown={(event) => {
                  if (event.key === "Enter") {
                    event.preventDefault();
                    addClip();
                  }
                }}
              />
            </label>
            <div className="song-add-actions">
              <button type="button" onClick={() => setPickerOpen(false)}>
                Cancel
              </button>
              <button type="button" className="primary" onClick={addClip}>
                Add clip
              </button>
            </div>
          </div>
        )}
        <span
          className="song-playhead"
          aria-hidden="true"
          style={{ left: `calc(${playing ? bar : 0} * var(--bar-width))` }}
        />
      </div>
    </section>
  );
}
