import { soundbankTypeLabel, type LibrarySelection, type LibraryState } from "../state/library";
import "./library.css";

interface SoundbankPlaceholderProps {
  library: LibraryState;
  selection: LibrarySelection;
  onBack: () => void;
}

export default function SoundbankPlaceholder({ library, selection, onBack }: SoundbankPlaceholderProps) {
  const bank = selection.soundbankId
    ? library.soundbanks.soundbanks.find((item) => item.id === selection.soundbankId) ?? null
    : null;
  const sound = selection.soundId
    ? library.sounds.sounds.find((item) => item.id === selection.soundId) ?? null
    : null;

  return (
    <main className="screen-placeholder" aria-label="Soundbank screen">
      <div className="placeholder">
        <h1>Soundbank</h1>
        <p>Minimal placeholder screen. Lib opens this target with the selection below.</p>
        <div className="placeholder-facts">
          <span>Current soundbank · {bank ? bank.name : "Empty soundbank"}</span>
          <span>Soundbank type · {bank ? soundbankTypeLabel(bank.type) : "None"}</span>
          <span>Selected sound · {sound ? sound.name : "No sound selected"}</span>
        </div>
        <button type="button" className="btn" onClick={onBack}>Back to Lib</button>
      </div>
    </main>
  );
}
