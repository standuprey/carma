import { fireEvent, render, screen, within } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import App from "../App";

describe("Bar mode panels", () => {
  it("renders the selected beat, pad and bass fixture content", () => {
    render(<App />);

    const beatA = screen.getByLabelText("Beat editor A groove");
    expect(within(beatA).getByRole("checkbox", { name: "Kick step 1" })).toBeChecked();
    expect(within(beatA).getByRole("checkbox", { name: "Kick step 2" })).not.toBeChecked();

    fireEvent.click(screen.getByRole("button", { name: /B half-time/ }));
    const beatB = screen.getByLabelText("Beat editor B half-time");
    expect(within(beatB).getByRole("checkbox", { name: "Kick step 1" })).toBeChecked();
    expect(within(beatB).getByRole("checkbox", { name: "Kick step 5" })).not.toBeChecked();

    fireEvent.click(screen.getByRole("button", { name: /C fill/ }));
    const beatC = screen.getByLabelText("Beat editor C fill");
    expect(within(beatC).getByRole("checkbox", { name: "Cowbell step 3" })).toBeChecked();

    fireEvent.click(screen.getByRole("button", { name: /B Dm to G/ }));
    const padB = screen.getByLabelText("Pad editor B Dm to G");
    expect(within(padB).getByRole("checkbox", { name: "Pad 1 step 1" })).toBeChecked();
    expect(within(padB).getByRole("checkbox", { name: "Pad 8 step 1" })).not.toBeChecked();

    fireEvent.click(screen.getByRole("button", { name: /T2 Take 2/ }));
    const bass = screen.getByLabelText("Bass editor T2 Take 2");
    expect(bass.querySelector("path")).toHaveAttribute("d", expect.stringContaining("M0 40"));
  });

  it("keeps unsaved beat and pad edits when switching library items", () => {
    render(<App />);
    let beatA = screen.getByLabelText("Beat editor A groove");
    fireEvent.click(within(beatA).getByRole("checkbox", { name: "Kick step 1" }));

    fireEvent.click(screen.getByRole("button", { name: /B half-time/ }));
    fireEvent.click(screen.getByRole("button", { name: /A groove/ }));
    beatA = screen.getByLabelText("Beat editor A groove");
    expect(within(beatA).getByRole("checkbox", { name: "Kick step 1" })).not.toBeChecked();
    expect(within(beatA).getByText("Edited")).toBeInTheDocument();

    let padA = screen.getByLabelText("Pad editor A Am to F");
    fireEvent.click(within(padA).getByRole("checkbox", { name: "Pad 7 step 1" }));

    fireEvent.click(screen.getByRole("button", { name: /B Dm to G/ }));
    fireEvent.click(screen.getByRole("button", { name: /A Am to F/ }));
    padA = screen.getByLabelText("Pad editor A Am to F");
    expect(within(padA).getByRole("checkbox", { name: "Pad 7 step 1" })).toBeChecked();
  });


  it("navigates the beat grid by keyboard and closes save-as-new with Escape", () => {
    render(<App />);
    const beatA = screen.getByLabelText("Beat editor A groove");
    const grid = within(beatA).getByRole("grid", { name: "beat pattern grid" });
    const kick1 = within(grid).getByRole("checkbox", { name: "Kick step 1" });
    kick1.focus();
    fireEvent.keyDown(kick1, { key: "ArrowRight" });
    expect(within(grid).getByRole("checkbox", { name: "Kick step 2" })).toHaveFocus();
    fireEvent.keyDown(within(grid).getByRole("checkbox", { name: "Kick step 2" }), { key: "ArrowDown" });
    expect(within(grid).getByRole("checkbox", { name: "Snare step 2" })).toHaveFocus();
    fireEvent.keyDown(within(grid).getByRole("checkbox", { name: "Snare step 2" }), { key: "End" });
    expect(within(grid).getByRole("checkbox", { name: "Snare step 16" })).toHaveFocus();

    fireEvent.click(kick1);
    fireEvent.click(within(beatA).getByRole("button", { name: "Save as new" }));
    const nameInput = within(beatA).getByLabelText("New beat name");
    expect(nameInput).toHaveFocus();
    fireEvent.keyDown(nameInput, { key: "Escape" });
    expect(within(beatA).queryByLabelText("New beat name")).not.toBeInTheDocument();
    expect(within(beatA).getByRole("button", { name: "Save as new" })).toHaveFocus();
  });

  it("resets, saves and saves a beat edit as a new library beat", () => {
    render(<App />);
    let beatA = screen.getByLabelText("Beat editor A groove");
    const kick = () => within(beatA).getByRole("checkbox", { name: "Kick step 1" });

    fireEvent.click(kick());
    expect(kick()).not.toBeChecked();
    expect(within(beatA).getByText("Edited")).toBeInTheDocument();

    fireEvent.click(within(beatA).getByRole("button", { name: "Reset" }));
    expect(kick()).toBeChecked();
    expect(within(beatA).queryByText("Edited")).not.toBeInTheDocument();

    fireEvent.click(kick());
    fireEvent.click(within(beatA).getByRole("button", { name: "Save" }));
    expect(within(beatA).queryByText("Edited")).not.toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: /B half-time/ }));
    fireEvent.click(screen.getByRole("button", { name: /A groove/ }));
    beatA = screen.getByLabelText("Beat editor A groove");
    expect(kick()).not.toBeChecked();

    fireEvent.click(within(beatA).getByRole("checkbox", { name: "Kick step 5" }));
    fireEvent.click(within(beatA).getByRole("button", { name: "Save as new" }));
    fireEvent.change(within(beatA).getByLabelText("New beat name"), { target: { value: "my_beat" } });
    fireEvent.click(within(beatA).getByRole("button", { name: "Create" }));

    const newBeat = screen.getByLabelText("Beat editor D my_beat");
    expect(screen.getByRole("button", { name: /D my_beat/ })).toHaveAttribute("aria-pressed", "true");
    expect(within(newBeat).getByRole("checkbox", { name: "Kick step 5" })).not.toBeChecked();

    fireEvent.click(screen.getByRole("button", { name: /A groove/ }));
    beatA = screen.getByLabelText("Beat editor A groove");
    expect(within(beatA).getByRole("checkbox", { name: "Kick step 5" })).toBeChecked();
  });

  it("edits pads and changes the shared timeline length", () => {
    render(<App />);
    const padA = screen.getByLabelText("Pad editor A Am to F");
    const pad7 = within(padA).getByRole("checkbox", { name: "Pad 7 step 1" });

    fireEvent.click(pad7);
    expect(pad7).toBeChecked();
    expect(within(padA).getByText("Edited")).toBeInTheDocument();
    fireEvent.click(within(padA).getByRole("button", { name: "Save" }));
    expect(within(padA).queryByText("Edited")).not.toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "4" }));
    expect(within(screen.getByLabelText("Timeline ruler")).getByText("4", { selector: ".tick" })).toBeInTheDocument();
    expect(within(padA).queryByRole("checkbox", { name: "Pad 1 step 5" })).not.toBeInTheDocument();
    expect(within(padA).getByRole("checkbox", { name: "Pad 1 step 4" })).toBeInTheDocument();
  });
});
