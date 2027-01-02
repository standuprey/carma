import { useCallback, useEffect, useRef, useState, type ChangeEvent, type Dispatch } from "react";
import { Play, Search, Square, X } from "lucide-react";
import {
  LIBRARY_TAGS,
  filterLibraryEntries,
  filterSoundbanksByType,
  findFirstSoundbankForSound,
  soundbankTypeLabel,
  loadLibrary,
  importAudioFile,
  importSoundFile,
  deleteAudioCommand,
  deleteSoundCommand,
  deleteSoundbankCommand,
  type LibraryAudio,
  type LibrarySound,
  type LibrarySoundbank,
  type LibraryTab,
  type SoundbankFilter,
} from "../state/library";
import type { ShellAction, ShellState } from "../state/shellState";
import { useKeymap } from "../input/keymap";
import RovingList from "../input/RovingList";
import { selectedFilePath } from "../platform";
import "./library.css";

type ItemKind = "audio" | "sound" | "soundbank";

interface PreviewState {
  kind: ItemKind;
  id: string;
  name: string;
}

interface PendingDelete {
  kind: ItemKind;
  id: string;
  name: string;
}

const TABS: { id: LibraryTab; label: string }[] = [
  { id: "audios", label: "Audio" },
  { id: "sounds", label: "Sounds" },
  { id: "soundbanks", label: "Soundbank" },
];

const TAB_NOUNS: Record<LibraryTab, string> = {
  audios: "audios",
  sounds: "sounds",
  soundbanks: "soundbanks",
};

interface LibraryScreenProps {
  state: ShellState;
  dispatch: Dispatch<ShellAction>;
}

export default function LibraryScreen({ state, dispatch }: LibraryScreenProps) {
  const { library } = state;
  const tab = state.libraryView.tab;
  const soundIdFilter = state.libraryView.soundIdFilter;
  const filterLabel = state.libraryView.filterLabel;
  const [query, setQuery] = useState("");
  const [activeTags, setActiveTags] = useState<string[]>([]);
  const [soundbankFilter, setSoundbankFilter] = useState<SoundbankFilter>("all");
  const [preview, setPreview] = useState<PreviewState | null>(null);
  const [pendingDelete, setPendingDelete] = useState<PendingDelete | null>(null);
  const [error, setError] = useState<string | null>(null);
  const searchRef = useRef<HTMLInputElement>(null);

  const refresh = useCallback(async () => {
    try {
      const next = await loadLibrary();
      dispatch({ type: "setLibrary", library: next });
      setError(null);
    } catch (caught) {
      setError(caught instanceof Error ? caught.message : String(caught));
    }
  }, [dispatch]);

  useEffect(() => {
    void refresh();
  }, [refresh]);

  const showError = (caught: unknown) => {
    setError(caught instanceof Error ? caught.message : String(caught));
  };

  const counts: Record<LibraryTab, number> = {
    audios: library.audios.audios.length,
    sounds: library.sounds.sounds.length,
    soundbanks: library.soundbanks.soundbanks.length,
  };

  const changeTab = (next: LibraryTab) => {
    dispatch({ type: "setLibraryTab", tab: next });
    setQuery("");
    setActiveTags([]);
    setSoundbankFilter("all");
    setPreview(null);
  };

  const toggleTag = (tag: string) => {
    setActiveTags((tags) => (tags.includes(tag) ? tags.filter((item) => item !== tag) : [...tags, tag]));
  };

  const previewed = (kind: ItemKind, id: string) => preview?.kind === kind && preview.id === id;

  const togglePreview = (kind: ItemKind, id: string, name: string) => {
    setPreview((current) => (current?.kind === kind && current.id === id ? null : { kind, id, name }));
  };

  const handleFile = (kind: "audios" | "sounds") => async (event: ChangeEvent<HTMLInputElement>) => {
    const file = event.currentTarget.files?.[0];
    event.currentTarget.value = "";
    if (!file) return;
    try {
      const next =
        kind === "audios"
          ? await importAudioFile(selectedFilePath(file), file.name)
          : await importSoundFile(selectedFilePath(file), file.name);
      dispatch({ type: "setLibrary", library: next });
      setError(null);
    } catch (caught) {
      showError(caught);
    }
  };

  const confirmDelete = async () => {
    if (!pendingDelete) return;
    const target = pendingDelete;
    try {
      const next =
        target.kind === "audio"
          ? await deleteAudioCommand(target.id)
          : target.kind === "sound"
            ? await deleteSoundCommand(target.id)
            : await deleteSoundbankCommand(target.id);
      dispatch({ type: "setLibrary", library: next });
      if (preview?.kind === target.kind && preview.id === target.id) {
        setPreview(null);
      }
      setError(null);
    } catch (caught) {
      showError(caught);
    }
    setPendingDelete(null);
  };

  const actions = (kind: ItemKind, id: string, name: string) => {
    const active = previewed(kind, id);
    return (
      <div className="cell-actions">
        <button
          type="button"
          className={`icon-btn preview-btn${active ? " stop-btn" : ""}`}
          aria-label={active ? `Stop preview ${name}` : `Preview ${name}`}
          title={active ? "Stop preview" : "Preview"}
          onClick={() => togglePreview(kind, id, name)}
        >
          {active ? <Square size={12} className="fill-icon" aria-hidden="true" /> : <Play size={12} className="fill-icon" aria-hidden="true" />}
        </button>
        <button
          type="button"
          className="icon-btn danger"
          aria-label={`Delete ${name}`}
          title="Delete"
          onClick={() => setPendingDelete({ kind, id, name })}
        >
          <X size={12} aria-hidden="true" />
        </button>
      </div>
    );
  };

  const audioCard = (audio: LibraryAudio) => (
    <article
      key={audio.id}
      className={`cell cell-${audio.id} audio-cell${previewed("audio", audio.id) ? " previewing" : ""}`}
    >
      <button
        type="button"
        className="cell-hit"
        data-list-item
        data-list-name={audio.name}
        aria-label={`Edit ${audio.name}`}
        onClick={() => dispatch({ type: "openLibraryAudio", id: audio.id })}
      >
        <div className="cell-tags">
          {audio.tags.map((tag) => (
            <span className="cell-tag" key={tag}>{tag}</span>
          ))}
        </div>
        <div className="cell-media">
          <svg className="wave" viewBox="0 0 120 24" preserveAspectRatio="none" aria-hidden="true">
            <path d={audio.waveform} />
          </svg>
          <span className="cell-duration">{audio.duration}</span>
        </div>
        <div className="cell-title"><span className="cell-name">{audio.name}</span></div>
      </button>
      {actions("audio", audio.id, audio.name)}
    </article>
  );

  const soundCard = (sound: LibrarySound) => {
    const bank = findFirstSoundbankForSound(library, sound.id);
    return (
      <article
        key={sound.id}
        className={`cell cell-${sound.id} sound-cell${previewed("sound", sound.id) ? " previewing" : ""}`}
      >
        <button
          type="button"
          className="cell-hit"
          data-list-item
          data-list-name={sound.name}
          aria-label={`Edit ${sound.name}`}
          onClick={() => dispatch({ type: "openLibrarySoundbank", target: { kind: "sound", id: sound.id } })}
        >
          <div className="cell-tags">
            {sound.tags.map((tag) => (
              <span className="cell-tag" key={tag}>{tag}</span>
            ))}
          </div>
          <div className="cell-media">
            <svg className="wave wave-sound" viewBox="0 0 120 24" preserveAspectRatio="none" aria-hidden="true">
              <path d={sound.waveform} />
            </svg>
            {bank ? (
              <span className="cell-badge">
                <i className="kit-dot" style={{ background: bank.color }} />
                {bank.name}
              </span>
            ) : (
              <span className="cell-badge unassigned">Unassigned</span>
            )}
          </div>
          <div className="cell-title"><span className="cell-name">{sound.name}</span></div>
        </button>
        {actions("sound", sound.id, sound.name)}
      </article>
    );
  };

  const soundbankCard = (bank: LibrarySoundbank) => (
    <article
      key={bank.id}
      className={`cell cell-${bank.id} bank-cell bank-${bank.type}${previewed("soundbank", bank.id) ? " previewing" : ""}`}
    >
      <button
        type="button"
        className="cell-hit"
        data-list-item
        data-list-name={bank.name}
        aria-label={`Edit ${bank.name}`}
        onClick={() => dispatch({ type: "openLibrarySoundbank", target: { kind: "soundbank", id: bank.id } })}
      >
        <div className="cell-tags">
          {bank.tags.map((tag) => (
            <span className="cell-tag" key={tag}>{tag}</span>
          ))}
        </div>
        <div className="cell-bank-top">
          <span className="bank-color" style={{ background: bank.color }} />
          <span className={`type-badge ${bank.type === "drum" ? "beat" : "pad"}`}>{soundbankTypeLabel(bank.type)}</span>
          <span className="cell-count">
            {bank.soundIds.length} {bank.soundIds.length === 1 ? "sound" : "sounds"}
          </span>
        </div>
        <div className="cell-title"><span className="cell-name">{bank.name}</span></div>
      </button>
      {actions("soundbank", bank.id, bank.name)}
    </article>
  );

  const importCell = (kind: "audios" | "sounds") => {
    const inputId = `lib-import-${kind}`;
    return (
      <label className="cell cell-add" htmlFor={inputId} key={`import-${kind}`}>
        <input
          id={inputId}
          className="state"
          type="file"
          accept="audio/*"
          aria-label={kind === "audios" ? "Import audio file" : "Import sound file"}
          onChange={handleFile(kind)}
        />
        <span className="add-inner">
          <span className="add-plus" aria-hidden="true">+</span>
          <span className="add-label">{kind === "audios" ? "Import audio" : "Import sound"}</span>
          <span className="add-hint">from hard drive</span>
        </span>
      </label>
    );
  };

  const audioEntries = filterLibraryEntries(library.audios.audios, query, activeTags);
  const filteredSounds = filterLibraryEntries(library.sounds.sounds, query, activeTags);
  const soundEntries =
    tab === "sounds" && soundIdFilter
      ? filteredSounds.filter((sound) => soundIdFilter.includes(sound.id))
      : filteredSounds;
  const soundbankEntries = filterSoundbanksByType(
    filterLibraryEntries(library.soundbanks.soundbanks, query, activeTags),
    soundbankFilter,
  );
  const visibleCount =
    tab === "audios" ? audioEntries.length : tab === "sounds" ? soundEntries.length : soundbankEntries.length;

  const focusFirstCard = () => {
    document.querySelector<HTMLElement>(".lib-screen .lib-grid [data-list-item]")?.focus();
  };
  const focusedCell = () => {
    const active = document.activeElement;
    const current = active instanceof HTMLElement ? active.closest<HTMLElement>(".cell:not(.cell-add)") : null;
    return current ?? document.querySelector<HTMLElement>(".lib-screen .cell:not(.cell-add)");
  };
  useKeymap([
    { keys: ["1"], label: "Open Audio tab", run: () => changeTab("audios") },
    { keys: ["2"], label: "Open Sounds tab", run: () => changeTab("sounds") },
    { keys: ["3"], label: "Open Soundbank tab", run: () => changeTab("soundbanks") },
    { keys: ["/"], label: "Focus library search", run: () => searchRef.current?.focus() },
    { keys: ["i"], label: "Import a file", run: () => { if (tab !== "soundbanks") document.getElementById(`lib-import-${tab}`)?.click(); } },
    { keys: ["f"], label: "Focus first card", run: focusFirstCard },
    {
      keys: ["p"],
      label: "Preview card",
      run: () => focusedCell()?.querySelector<HTMLButtonElement>(".preview-btn")?.click(),
    },
    {
      keys: ["x"],
      label: "Delete card",
      run: () => focusedCell()?.querySelector<HTMLButtonElement>(".icon-btn.danger")?.click(),
    },
    { keys: ["t"], label: "Focus tag filters", run: () => document.querySelector<HTMLElement>(".lib-screen .tag-list [data-list-item]")?.focus() },
    { keys: ["c"], label: "Clear sound filter", run: () => { if (soundIdFilter) dispatch({ type: "clearLibrarySoundFilter" }); } },
    {
      keys: ["b"],
      label: "Cycle Soundbank filter",
      run: () => {
        if (tab !== "soundbanks") return;
        const order: SoundbankFilter[] = ["all", "beats", "pads"];
        setSoundbankFilter(order[(order.indexOf(soundbankFilter) + 1) % order.length]);
      },
    },
    ...(pendingDelete || preview
      ? [{
          keys: ["escape"],
          label: pendingDelete ? "Cancel delete" : "Close preview",
          run: () => {
            if (pendingDelete) setPendingDelete(null);
            else if (preview) setPreview(null);
          },
        }]
      : []),
  ]);

  return (
    <main className="lib-screen" aria-label="Lib screen">
      <div className="lib-header">
        <h1 className="lib-screen-title">Lib</h1>
      </div>
      <div className="lib-panel">
        <header className="lib-panel-head">
          <nav className="lib-tabs" role="tablist" aria-label="Library flow">
            {TABS.map((entry) => (
              <button
                type="button"
                key={entry.id}
                role="tab"
                aria-selected={tab === entry.id}
                className={`lib-tab${tab === entry.id ? " active" : ""}`}
                onClick={() => changeTab(entry.id)}
              >
                {entry.label} <span className="count" aria-hidden="true">{counts[entry.id]}</span>
              </button>
            ))}
          </nav>
        </header>

        <div className="lib-tools">
          <label className="search-box">
            <Search size={14} aria-hidden="true" />
            <input
              ref={searchRef}
              type="search"
              placeholder="Search by name or tag"
              aria-label="Search library"
              value={query}
              onChange={(event) => setQuery(event.target.value)}
            />
          </label>
          <RovingList className="tag-list">
            {LIBRARY_TAGS[tab].map((tag) => (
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
          {tab === "sounds" && soundIdFilter && (
            <div className="new-filter" role="group" aria-label="Active filter">
              <span className="new-filter-label">Filtered</span>
              <span className="new-filter-chip">
                {filterLabel ?? "Filtered"}
                <button
                  type="button"
                  aria-label={`Clear ${(filterLabel ?? "filter").toLowerCase()} filter`}
                  onClick={() => dispatch({ type: "clearLibrarySoundFilter" })}
                >
                  ×
                </button>
              </span>
            </div>
          )}
          {tab === "soundbanks" && (
            <RovingList className="sb-filter" role="group" aria-label="Soundbank filter">
              {(["all", "beats", "pads"] as const).map((filter) => (
                <button
                  type="button"
                  key={filter}
                  className={soundbankFilter === filter ? "active" : ""}
                  data-list-item
                  data-list-name={filter === "all" ? "All" : filter === "beats" ? "Beats" : "Pads"}
                  aria-pressed={soundbankFilter === filter}
                  onClick={() => setSoundbankFilter(filter)}
                >
                  {filter === "all" ? "All" : filter === "beats" ? "Beats" : "Pads"}
                </button>
              ))}
            </RovingList>
          )}
          <span className="lib-count">
            {visibleCount} {TAB_NOUNS[tab]}
          </span>
        </div>
        {error && (
          <div className="lib-error" role="alert">
            <span>{error}</span>
            <button type="button" className="btn ghost small" onClick={() => void refresh()}>
              Retry
            </button>
          </div>
        )}

        <div className="lib-grid-wrap">
          {tab === "soundbanks" && soundbankEntries.length === 0 && (
            <p className="lib-empty">No items match.</p>
          )}
          <RovingList as="section" className="lib-grid" aria-label={`${TABS.find((entry) => entry.id === tab)?.label} items`}>
            {tab === "audios" && audioEntries.map(audioCard)}
            {tab === "audios" && importCell("audios")}
            {tab === "sounds" && soundEntries.map(soundCard)}
            {tab === "sounds" && importCell("sounds")}
            {tab === "soundbanks" && soundbankEntries.map(soundbankCard)}
          </RovingList>
        </div>
      </div>

      {preview && (
        <div className="preview-toast" role="status" aria-label="Preview" aria-live="polite">
          <span className="preview-bars" aria-hidden="true"><i /><i /><i /><i /></span>
          <span className="preview-text">
            <small>Previewing</small>
            <strong>{preview.name}</strong>
          </span>
          <button
            type="button"
            className="toast-close"
            aria-label="Close preview"
            title="Close preview"
            onClick={() => setPreview(null)}
          >
            <X size={12} aria-hidden="true" />
          </button>
        </div>
      )}

      {pendingDelete && (
        <div className="modal-confirm" role="dialog" aria-modal="true" aria-label={`Delete ${pendingDelete.name}?`}>
          <div className="modal-card">
            <h2>Delete “{pendingDelete.name}”?</h2>
            <p>This removes it from the global library and its WAV file.</p>
            <RovingList className="modal-actions">
              <button type="button" className="btn" data-list-item autoFocus onClick={() => setPendingDelete(null)}>Cancel</button>
              <button type="button" className="btn danger" data-list-item onClick={confirmDelete}>Delete</button>
            </RovingList>
          </div>
        </div>
      )}
    </main>
  );
}
