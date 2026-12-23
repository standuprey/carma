import { useState } from "react";
import { ADD_ENTRIES, filterEntries } from "./addEntries";
import AddLibrary from "./AddLibrary";
import BeatAddSections from "./BeatAddSections";
import PadAddSections from "./PadAddSections";

interface AddViewProps {
  variant: "beat" | "pad";
  onBack: () => void;
  onCreate: () => void;
}

export default function AddView({ variant, onBack, onCreate }: AddViewProps) {
  const entries = ADD_ENTRIES[variant];
  const [query, setQuery] = useState("");
  const [activeTags, setActiveTags] = useState<string[]>([]);
  const [selectedName, setSelectedName] = useState(entries[0].name);

  const visible = filterEntries(entries, query, activeTags);
  const current = visible.some((entry) => entry.name === selectedName)
    ? selectedName
    : (visible[0]?.name ?? entries[0].name);

  const toggleTag = (tag: string) => {
    setActiveTags((tags) => (tags.includes(tag) ? tags.filter((item) => item !== tag) : [...tags, tag]));
  };

  return (
    <section className={`add-view add-${variant}-view`} aria-label={variant === "beat" ? "Add beat" : "Add pad"}>
      <header className="add-header">
        <button type="button" className="back-btn" onClick={onBack}>Back</button>
        <h2>{variant === "beat" ? "Add beat" : "Add pad"}</h2>
      </header>
      <div className={`add-content ${variant}`}>
        <AddLibrary
          variant={variant}
          entries={visible}
          query={query}
          onQuery={setQuery}
          activeTags={activeTags}
          onToggleTag={toggleTag}
          selectedName={current}
          onSelect={setSelectedName}
        />
        {variant === "beat" ? (
          <BeatAddSections selectedName={current} onCreate={onCreate} />
        ) : (
          <PadAddSections onCreate={onCreate} />
        )}
      </div>
    </section>
  );
}
