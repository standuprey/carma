import type { PadPattern, TimelineRow } from "../state/fixtures";
import type { TimelineLength } from "./timeline";
import type { RowSize } from "./RowSizeSwitch";
import PatternPanel from "./PatternPanel";

interface PadPanelProps {
  pad: PadPattern;
  draft?: TimelineRow[];
  timelineLength: TimelineLength;
  rowSize: RowSize;
  onRowSize: (size: RowSize) => void;
  onDraftChange: (rows: TimelineRow[]) => void;
  onDraftClear: () => void;
  onSave: (pad: PadPattern) => void;
  onSaveAsNew: (name: string, rows: TimelineRow[]) => void;
}

export default function PadPanel({
  pad,
  draft,
  timelineLength,
  rowSize,
  onRowSize,
  onDraftChange,
  onDraftClear,
  onSave,
  onSaveAsNew,
}: PadPanelProps) {
  return (
    <PatternPanel
      variant="pad"
      itemId={pad.id}
      ariaLabel={`Pad editor ${pad.label} ${pad.name}`}
      baseRows={pad.rows}
      draft={draft}
      timelineLength={timelineLength}
      rowSize={rowSize}
      onRowSize={onRowSize}
      onDraftChange={onDraftChange}
      onDraftClear={onDraftClear}
      onSave={(rows) => onSave({ ...pad, rows })}
      onSaveAsNew={onSaveAsNew}
    />
  );
}
