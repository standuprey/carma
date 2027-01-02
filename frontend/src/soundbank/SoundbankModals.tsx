import { useState } from "react";
import { Search, X } from "lucide-react";
import {
  LIBRARY_TAGS,
  filterLibraryEntries,
  filterSoundbanksByType,
  findFirstSoundbankForSound,
  soundbankTypeLabel,
  type LibrarySoundbank,
  type LibraryState,
  type SoundbankFilter,
} from "../state/library";
import type { SoundbankAssignmentTarget } from "../state/soundbank";
import RovingList from "../input/RovingList";

interface SoundbankAssignModalProps {
  library: LibraryState;
  currentBankId: string | null;
  selectedSoundName: string;
  onSelect: (bankId: string) => void;
  onClose: () => void;
}

const SOUNDBANK_FILTERS: { id: SoundbankFilter; label: string }[] = [
  { id: "all", label: "All" },
  { id: "beats", label: "Beats" },
  { id: "pads", label: "Pads" },
];

export function SoundbankAssignModal({
  library,
  currentBankId,
  selectedSoundName,
  onSelect,
  onClose,
}: SoundbankAssignModalProps) {
  const [query, setQuery] = useState("");
  const [activeTags, setActiveTags] = useState<string[]>([]);
  const [filter, setFilter] = useState<SoundbankFilter>("all");

  const toggleTag = (tag: string) => {
    setActiveTags((tags) => (tags.includes(tag) ? tags.filter((item) => item !== tag) : [...tags, tag]));
  };

  const entries: LibrarySoundbank[] = filterSoundbanksByType(
    filterLibraryEntries(library.soundbanks.soundbanks, query, activeTags),
    filter,
  );

  return (
    <div className="overlay" role="dialog" aria-modal="true" aria-label={`Assign ${selectedSoundName} to a soundbank`}>
      <div className="modal">
        <div className="modal-head">
          <div className="modal-title">
            <h2>Assign {selectedSoundName} to a soundbank</h2>
            <p>The chosen soundbank becomes the current soundbank. Same view as Lib's Soundbank tab.</p>
          </div>
          <button type="button" className="close-btn" aria-label="Close soundbank selector" onClick={onClose}>
            <X size={14} aria-hidden="true" />
          </button>
        </div>
        <div className="lib-tabs" role="tablist" aria-label="Library flow">
          <span className="lib-tab">Audio <span className="count">{library.audios.audios.length}</span></span>
          <span className="lib-tab">Sounds <span className="count">{library.sounds.sounds.length}</span></span>
          <span className="lib-tab active">Soundbank <span className="count">{library.soundbanks.soundbanks.length}</span></span>
        </div>
        <div className="modal-tools">
          <label className="search-box">
            <Search size={14} aria-hidden="true" />
            <input
              type="search"
              placeholder="Search by name or tag"
              aria-label="Search soundbanks"
              value={query}
              onChange={(event) => setQuery(event.target.value)}
            />
          </label>
          <RovingList className="tag-list">
            {LIBRARY_TAGS.soundbanks.map((tag) => (
              <button
                type="button"
                key={tag}
                className={`tag-chip${activeTags.includes(tag) ? " active" : ""}`}
                data-list-item
                data-list-name={tag}
                aria-pressed={activeTags.includes(tag)}
                onClick={() => toggleTag(tag)}
              >
                {tag}
              </button>
            ))}
          </RovingList>
          <RovingList className="sb-filter" role="group" aria-label="Soundbank filter">
            {SOUNDBANK_FILTERS.map((entry) => (
              <button
                type="button"
                key={entry.id}
                className={filter === entry.id ? "active" : ""}
                data-list-item
                data-list-name={entry.label}
                aria-pressed={filter === entry.id}
                onClick={() => setFilter(entry.id)}
              >
                {entry.label}
              </button>
            ))}
          </RovingList>
          <span className="modal-count">
            {entries.length} {entries.length === 1 ? "soundbank" : "soundbanks"}
          </span>
        </div>
        <RovingList className="modal-grid">
          {entries.map((bank, index) => (
            <button
              type="button"
              key={bank.id}
              className={`pick-card${bank.id === currentBankId ? " current" : ""}`}
              data-list-item
              data-list-name={bank.name}
              autoFocus={currentBankId ? bank.id === currentBankId : index === 0}
              onClick={() => onSelect(bank.id)}
            >
              <div className="pick-top">
                <span className="pick-color" style={{ background: bank.color }} />
                <span className={`type-badge ${bank.type === "drum" ? "beat" : "pad"}`}>
                  {soundbankTypeLabel(bank.type)}
                </span>
                <span className="pick-count">
                  {bank.soundIds.length} {bank.soundIds.length === 1 ? "sound" : "sounds"}
                </span>
              </div>
              <div className="pick-name">{bank.name}</div>
              {bank.id === currentBankId ? (
                <div className="pick-current">Current soundbank</div>
              ) : (
                <div className="pick-tags">
                  {bank.tags.map((tag) => (
                    <span className="pick-tag" key={tag}>{tag}</span>
                  ))}
                </div>
              )}
            </button>
          ))}
        </RovingList>
        <div className="modal-foot">
          <span>Selecting a card makes it the current soundbank. Unassign is available from the Soundbank screen.</span>
          <button type="button" className="btn ghost" onClick={onClose}>Cancel</button>
        </div>
      </div>
    </div>
  );
}

interface SoundPickerModalProps {
  library: LibraryState;
  target: SoundbankAssignmentTarget;
  assignedSoundId: string | null;
  onSelect: (soundId: string) => void;
  onClose: () => void;
}

export function SoundPickerModal({
  library,
  target,
  assignedSoundId,
  onSelect,
  onClose,
}: SoundPickerModalProps) {
  const [query, setQuery] = useState("");
  const [activeTags, setActiveTags] = useState<string[]>([]);

  const label = target.kind === "key" ? target.note : `Pad ${target.index + 1}`;
  const assignmentNoun = target.kind === "key" ? "key" : "pad";

  const toggleTag = (tag: string) => {
    setActiveTags((tags) => (tags.includes(tag) ? tags.filter((item) => item !== tag) : [...tags, tag]));
  };

  const entries = filterLibraryEntries(library.sounds.sounds, query, activeTags);

  return (
    <div className="overlay" role="dialog" aria-modal="true" aria-label={`Assign a sound to ${label}`}>
      <div className="modal narrow">
        <div className="modal-head">
          <div className="modal-title">
            <h2>Assign a sound to {label}</h2>
            <p>Pick one in-memory library sound. Choosing it replaces the current {assignmentNoun} assignment.</p>
          </div>
          <button type="button" className="close-btn" aria-label="Close sound picker" onClick={onClose}>
            <X size={14} aria-hidden="true" />
          </button>
        </div>
        <div className="modal-tools">
          <label className="search-box">
            <Search size={14} aria-hidden="true" />
            <input
              type="search"
              placeholder="Search by name or tag"
              aria-label="Search sounds"
              value={query}
              onChange={(event) => setQuery(event.target.value)}
            />
          </label>
          <RovingList className="tag-list">
            {LIBRARY_TAGS.sounds.map((tag) => (
              <button
                type="button"
                key={tag}
                className={`tag-chip${activeTags.includes(tag) ? " active" : ""}`}
                data-list-item
                data-list-name={tag}
                aria-pressed={activeTags.includes(tag)}
                onClick={() => toggleTag(tag)}
              >
                {tag}
              </button>
            ))}
          </RovingList>
          <span className="modal-count">
            {entries.length} {entries.length === 1 ? "sound" : "sounds"}
          </span>
        </div>
        <RovingList className="modal-grid sounds">
          {entries.map((sound, index) => {
            const bank = findFirstSoundbankForSound(library, sound.id);
            const assignedHere = sound.id === assignedSoundId;
            return (
              <button
                type="button"
                key={sound.id}
                className={`pick-card${assignedHere ? " current" : ""}`}
                data-list-item
                data-list-name={sound.name}
                autoFocus={assignedSoundId ? sound.id === assignedSoundId : index === 0}
                onClick={() => onSelect(sound.id)}
              >
                <div className="sound-pick-head">
                  <span className="sound-pick-name">{sound.name}</span>
                  {bank ? (
                    <span className="bank-badge">
                      <i className="kit-dot" style={{ background: bank.color }} />
                      {bank.name}
                    </span>
                  ) : (
                    <span className="bank-badge unassigned">Unassigned</span>
                  )}
                </div>
                <div className="sound-pick-media">
                  <svg className="wave" viewBox="0 0 120 24" preserveAspectRatio="none" aria-hidden="true">
                    <path d={sound.waveform} />
                  </svg>
                  {sound.tags.map((tag) => (
                    <span className="pick-tag" key={tag}>{tag}</span>
                  ))}
                  {assignedHere && <span className="pick-current">Assigned to {label}</span>}
                </div>
              </button>
            );
          })}
        </RovingList>
        <div className="modal-foot">
          <span>Picking a sound autosaves the {assignmentNoun} assignment in memory.</span>
          <button type="button" className="btn ghost" onClick={onClose}>Cancel</button>
        </div>
      </div>
    </div>
  );
}
