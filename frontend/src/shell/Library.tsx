import { useRef, type ChangeEvent } from "react";
import type { Section } from "../state/fixtures";

export interface LibraryItem {
  id: string;
  label: string;
  name: string;
}

interface LibraryProps {
  section: Section;
  title: string;
  items: LibraryItem[];
  selectedId: string;
  collapsed: boolean;
  onToggleCollapse: () => void;
  onSelect: (id: string) => void;
  onAdd?: () => void;
  onFile?: (name: string) => void;
}

export default function Library({
  section,
  title,
  items,
  selectedId,
  collapsed,
  onToggleCollapse,
  onSelect,
  onAdd,
  onFile,
}: LibraryProps) {
  const fileInput = useRef<HTMLInputElement>(null);
  const handleFile = (event: ChangeEvent<HTMLInputElement>) => {
    const file = event.currentTarget.files?.[0];
    if (file) onFile?.(file.name);
    event.currentTarget.value = "";
  };

  return (
    <aside className={`library${collapsed ? " collapsed" : ""}`}>
      <div className="lib-head">
        <i className="dot" />
        <h2>{title}</h2>
        {onFile ? (
          <>
            <input ref={fileInput} className="state" type="file" accept="audio/*" aria-label="Add bass file" onChange={handleFile} />
            <button type="button" className="add-btn" aria-label={`Add ${section}`} onClick={() => fileInput.current?.click()}>+</button>
          </>
        ) : (
          <button type="button" className="add-btn" aria-label={`Add ${section}`} onClick={onAdd}>+</button>
        )}
        <button
          type="button"
          className="collapse-btn"
          aria-label={`${collapsed ? "Expand" : "Collapse"} ${section} library`}
          aria-expanded={!collapsed}
          onClick={onToggleCollapse}
        >
          <span className="chev" aria-hidden="true" />
        </button>
      </div>

      {!collapsed && (
        <div className="lib-body">
          <div className="lib-list">
            {items.map((item) => (
              <button
                key={item.id}
                type="button"
                className={`lib-item${item.id === selectedId ? " selected" : ""}`}
                aria-pressed={item.id === selectedId}
                onClick={() => onSelect(item.id)}
              >
                <span className="badge">{item.label}</span>
                <span className="lib-name">{item.name}</span>
                <span className="audition" aria-hidden="true"><i /><i /><i /></span>
              </button>
            ))}
          </div>
        </div>
      )}
    </aside>
  );
}
