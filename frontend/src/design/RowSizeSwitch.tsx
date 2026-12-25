const SIZES = [
  { id: "thin", label: "Thin" },
  { id: "normal", label: "Normal" },
  { id: "thick", label: "Thick" },
] as const;

export type RowSize = (typeof SIZES)[number]["id"];

interface RowSizeSwitchProps {
  value: RowSize;
  onChange: (value: RowSize) => void;
  label: string;
}

export default function RowSizeSwitch({ value, onChange, label }: RowSizeSwitchProps) {
  return (
    <div className="row-size">
      <span className="tool-label">Rows</span>
      <div className="seg-switch" role="group" aria-label={label}>
        {SIZES.map((size) => (
          <button
            key={size.id}
            type="button"
            aria-pressed={value === size.id}
            onClick={() => onChange(size.id)}
          >
            {size.label}
          </button>
        ))}
      </div>
    </div>
  );
}
