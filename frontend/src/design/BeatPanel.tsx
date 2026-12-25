import type { BeatPattern, TimelineRow } from "../state/fixtures";
import type { TimelineLength } from "./timeline";
import type { RowSize } from "./RowSizeSwitch";
import PatternPanel from "./PatternPanel";

interface BeatPanelProps {
  beat: BeatPattern;
  draft?: TimelineRow[];
  timelineLength: TimelineLength;
  rowSize: RowSize;
  onRowSize: (size: RowSize) => void;
  onDraftChange: (notes: TimelineRow[]) => void;
  onDraftClear: () => void;
  onSave: (beat: BeatPattern) => void;
  onSaveAsNew: (name: string, notes: TimelineRow[]) => void;
}

export default function BeatPanel({
  beat,
  draft,
  timelineLength,
  rowSize,
  onRowSize,
  onDraftChange,
  onDraftClear,
  onSave,
  onSaveAsNew,
}: BeatPanelProps) {
  return (
    <PatternPanel
      variant="beat"
      itemId={beat.id}
      ariaLabel={`Beat editor ${beat.label} ${beat.name}`}
      baseRows={beat.notes}
      draft={draft}
      timelineLength={timelineLength}
      rowSize={rowSize}
      onRowSize={onRowSize}
      onDraftChange={onDraftChange}
      onDraftClear={onDraftClear}
      onSave={(notes) => onSave({ ...beat, notes })}
      onSaveAsNew={onSaveAsNew}
    />
  );
}
