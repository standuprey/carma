import { useState } from "react";

interface PluginSelectorProps {
  label: string;
  options?: string[];
  defaultValue?: number;
}

export default function PluginSelector({ label, options = ["Off", "On"], defaultValue = 0 }: PluginSelectorProps) {
  const [value, setValue] = useState(options[defaultValue] ?? options[0]);

  return (
    <label className="plugin-control selector-control">
      <span className="plugin-control-label">{label}</span>
      <select
        className="plugin-select"
        aria-label={`${label} selector`}
        value={value}
        onChange={(event) => setValue(event.currentTarget.value)}
      >
        {options.map((option) => (
          <option key={option} value={option}>
            {option}
          </option>
        ))}
      </select>
    </label>
  );
}
