import { useState } from "react";
import { useKeymap } from "../input/keymap";

export default function RecCaptureBar() {
  const [monitors, setMonitors] = useState(["Monitor · Output 1-2"]);
  const [inputs, setInputs] = useState([true, false]);

  const toggleInput = (index: number) =>
    setInputs((current) => current.map((value, at) => (at === index ? !value : value)));
  const addMonitor = () =>
    setMonitors((items) => [...items, `Monitor · Output ${items.length + 1}-${items.length + 2}`]);

  useKeymap([
    { keys: ["1"], label: "Toggle Input 1", run: () => toggleInput(0) },
    { keys: ["2"], label: "Toggle Input 2", run: () => toggleInput(1) },
    { keys: ["m"], label: "Add monitor", run: addMonitor },
  ]);

  return (
    <div className="capture-bar rec-step-capture">
      <div className="inputs-row">
        <span className="bar-label">Inputs</span>
        <label className="input-chip">
          <input
            className="state"
            type="checkbox"
            checked={inputs[0]}
            aria-label="Input 1"
            onChange={() => toggleInput(0)}
          />
          Input 1 · Scarlett Solo
        </label>
        <label className="input-chip">
          <input
            className="state"
            type="checkbox"
            checked={inputs[1]}
            aria-label="Input 2"
            onChange={() => toggleInput(1)}
          />
          Input 2 · Scarlett Solo
        </label>
        {monitors.map((monitor) => (
          <span className="monitor-chip" key={monitor}>{monitor}</span>
        ))}
        <button type="button" className="btn ghost small" onClick={addMonitor}>
          + Monitor
        </button>
      </div>
    </div>
  );
}
