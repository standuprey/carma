import { ADD_TAGS, type AddEntry } from "./addEntries";

interface AddLibraryProps {
  variant: "beat" | "pad";
  entries: AddEntry[];
  query: string;
  onQuery: (value: string) => void;
  activeTags: string[];
  onToggleTag: (tag: string) => void;
  selectedName: string;
  onSelect: (name: string) => void;
}

export default function AddLibrary({
  variant,
  entries,
  query,
  onQuery,
  activeTags,
  onToggleTag,
  selectedName,
  onSelect,
}: AddLibraryProps) {
  const label = variant === "beat" ? "Beat" : "Pad";
  return (
    <section className="add-section">
      <h3 className="add-sec-title">{label} library</h3>
      <div className="add-search-row">
        <input
          type="search"
          className="search-input"
          placeholder="Search"
          aria-label={`Search ${variant} library`}
          value={query}
          onChange={(event) => onQuery(event.target.value)}
        />
        {ADD_TAGS[variant].map((tag) => (
          <button
            type="button"
            key={tag}
            className={`tag-chip${activeTags.includes(tag) ? " active" : ""}`}
            aria-pressed={activeTags.includes(tag)}
            onClick={() => onToggleTag(tag)}
          >
            {tag}
          </button>
        ))}
        <button type="button" className="tag-chip add-tag" aria-label="Add tag">+</button>
      </div>
      <div className="add-entries">
        {entries.map((entry) => (
          <button
            type="button"
            key={entry.name}
            className={`add-entry${entry.name === selectedName ? " selected" : ""}`}
            aria-pressed={entry.name === selectedName}
            onClick={() => onSelect(entry.name)}
          >
            <span className="entry-name">{entry.name}</span>
            <span className="entry-tags">{entry.tags.join(", ")}</span>
            {entry.wave ? (
              <svg className="entry-wave" viewBox="0 0 120 24" preserveAspectRatio="none" aria-hidden="true">
                <path d={entry.wave} />
              </svg>
            ) : (
              <span className="entry-bars" aria-hidden="true"><i /><i /><i /><i /></span>
            )}
          </button>
        ))}
      </div>
    </section>
  );
}
