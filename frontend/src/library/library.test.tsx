import { fireEvent, render, screen, within } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import App from "../App";

function openLib() {
  render(<App />);
  fireEvent.click(screen.getByRole("button", { name: "Lib" }));
}

function openLibTab(name: RegExp) {
  openLib();
  fireEvent.click(screen.getByRole("tab", { name }));
}

function pressKeys(...keys: string[]) {
  for (const key of keys) fireEvent.keyDown(document.body, { key });
}

describe("Lib screen", () => {
  it("switches tabs and narrows items with search, tags and the soundbank filter", () => {
    openLib();
    expect(screen.getByRole("heading", { name: "Lib" })).toBeInTheDocument();
    fireEvent.click(screen.getByRole("tab", { name: /Sounds/ }));

    expect(screen.getByText("Rust Kick")).toBeInTheDocument();
    const search = screen.getByLabelText("Search library");
    fireEvent.change(search, { target: { value: "snare" } });
    expect(screen.getByText("Rust Snare")).toBeInTheDocument();
    expect(screen.getByText("Field Snare")).toBeInTheDocument();
    expect(screen.queryByText("Rust Kick")).not.toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "acoustic" }));
    expect(screen.getByText("Rust Snare")).toBeInTheDocument();
    expect(screen.queryByText("Field Snare")).not.toBeInTheDocument();

    fireEvent.click(screen.getByRole("tab", { name: /Soundbank/ }));
    expect(screen.getByText("Rust Kit")).toBeInTheDocument();
    expect(screen.getByText("Moss Pad")).toBeInTheDocument();
    expect(within(screen.getByText("Rust Kit").closest("article") as HTMLElement).getByText("Beat")).toBeInTheDocument();
    expect(within(screen.getByText("Moss Pad").closest("article") as HTMLElement).getByText("Pad")).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "Beats" }));
    expect(screen.getByText("Rust Kit")).toBeInTheDocument();
    expect(screen.queryByText("Moss Pad")).not.toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "Pads" }));
    expect(screen.getByText("Moss Pad")).toBeInTheDocument();
    expect(screen.queryByText("Rust Kit")).not.toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "All" }));
    fireEvent.change(screen.getByLabelText("Search library"), { target: { value: "moss" } });
    expect(screen.getByText("Moss Pad")).toBeInTheDocument();
    expect(screen.queryByText("Rust Kit")).not.toBeInTheDocument();
  });

  it("previews one card at a time with play/stop and a toast close button", () => {
    openLib();

    fireEvent.click(screen.getByRole("button", { name: "Preview Rain Loop" }));
    const status = screen.getByRole("status", { name: "Preview" });
    expect(within(status).getByText("Rain Loop")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Stop preview Rain Loop" })).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "Stop preview Rain Loop" }));
    expect(screen.queryByRole("status", { name: "Preview" })).not.toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Preview Rain Loop" })).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "Preview Rain Loop" }));
    fireEvent.click(screen.getByRole("button", { name: "Preview Vocal Hum" }));
    expect(screen.queryByRole("button", { name: "Stop preview Rain Loop" })).not.toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Stop preview Vocal Hum" })).toBeInTheDocument();
    expect(within(screen.getByRole("status", { name: "Preview" })).getByText("Vocal Hum")).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "Close preview" }));
    expect(screen.queryByRole("status", { name: "Preview" })).not.toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "Preview Rain Loop" }));
    fireEvent.click(screen.getByRole("tab", { name: /Sounds/ }));
    expect(screen.queryByRole("status", { name: "Preview" })).not.toBeInTheDocument();
  });

  it("clears soundbank assignments when a library sound is deleted", () => {
    openLibTab(/Sounds/);
    fireEvent.click(screen.getByRole("button", { name: "Delete Rust Kick" }));
    fireEvent.click(within(screen.getByRole("dialog", { name: "Delete Rust Kick?" })).getByRole("button", { name: "Delete" }));

    fireEvent.click(screen.getByRole("tab", { name: /Soundbank/ }));
    fireEvent.click(screen.getByRole("button", { name: "Edit Rust Kit" }));
    expect(screen.getByRole("button", { name: "Assign sound to Pad 1" })).toBeInTheDocument();
    expect(screen.queryByText("Unknown sound")).not.toBeInTheDocument();
    expect(within(screen.getByRole("button", { name: "Replace sound on Pad 2" })).getByText("Rust Snare")).toBeInTheDocument();
  });

  it("asks for confirmation before deleting and keeps the item on cancel", () => {
    openLib();

    fireEvent.click(screen.getByRole("button", { name: "Delete Rain Loop" }));
    let dialog = screen.getByRole("dialog", { name: "Delete Rain Loop?" });
    fireEvent.click(within(dialog).getByRole("button", { name: "Cancel" }));
    expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
    expect(screen.getByText("Rain Loop")).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "Delete Rain Loop" }));
    dialog = screen.getByRole("dialog", { name: "Delete Rain Loop?" });
    fireEvent.click(within(dialog).getByRole("button", { name: "Delete" }));
    expect(screen.queryByText("Rain Loop")).not.toBeInTheDocument();
  });

  it("imports an audio and a sound from the trailing add cell", () => {
    openLib();
    fireEvent.change(screen.getByLabelText("Import audio file"), {
      target: { files: [new File(["audio"], "guitar-take.wav", { type: "audio/wav" })] },
    });
    expect(screen.getByText("guitar-take.wav")).toBeInTheDocument();

    fireEvent.click(screen.getByRole("tab", { name: /Sounds/ }));
    fireEvent.change(screen.getByLabelText("Import sound file"), {
      target: { files: [new File(["audio"], "rim-shot.wav", { type: "audio/wav" })] },
    });
    expect(screen.getByText("rim-shot.wav")).toBeInTheDocument();
  });

  it("opens the Soundbank screen from a pad soundbank and the Sound screen via n d", () => {
    openLibTab(/Soundbank/);
    fireEvent.click(screen.getByRole("button", { name: "Edit Moss Pad" }));
    expect(screen.getByRole("heading", { name: "Soundbank" })).toBeInTheDocument();
    expect(screen.getByLabelText("Soundbank name")).toHaveValue("Moss Pad");
    expect(screen.getByRole("button", { name: "Pad" })).toHaveAttribute("aria-pressed", "true");
    pressKeys("n", "d");
    expect(screen.getByRole("heading", { name: "Sound" })).toBeInTheDocument();
    expect(screen.getByLabelText("Sound name")).toHaveValue("Moss Chord");
  });

  it("opens the Soundbank screen from a beat soundbank with no sound selected", () => {
    openLibTab(/Soundbank/);
    fireEvent.click(screen.getByRole("button", { name: "Edit Rust Kit" }));
    expect(screen.getByLabelText("Soundbank name")).toHaveValue("Rust Kit");
    expect(screen.getByRole("button", { name: "Drum" })).toHaveAttribute("aria-pressed", "true");
    pressKeys("n", "d");
    expect(screen.getByRole("heading", { name: "Sound" })).toBeInTheDocument();
    expect(screen.getByLabelText("Sound name")).toBeDisabled();
  });

  it("opens the Sound screen from a sound, or empty when unassigned", () => {
    openLibTab(/Sounds/);
    fireEvent.click(screen.getByRole("button", { name: "Edit Glass Bell" }));
    expect(screen.getByRole("heading", { name: "Sound" })).toBeInTheDocument();
    expect(screen.getByLabelText("Sound name")).toHaveValue("Glass Bell");
    pressKeys("n", "k");
    expect(screen.getByLabelText("Soundbank name")).toHaveValue("Glass Kit");

    fireEvent.click(screen.getByRole("button", { name: "Back to Lib" }));
    fireEvent.click(screen.getByRole("tab", { name: /Sounds/ }));
    fireEvent.click(screen.getByRole("button", { name: "Edit Field Snare" }));
    expect(screen.getByLabelText("Sound name")).toHaveValue("Field Snare");
    expect(screen.queryByRole("button", { name: "Unassign" })).not.toBeInTheDocument();
    pressKeys("n", "k");
    expect(screen.getByLabelText("Soundbank name")).toHaveValue("New Pad Bank");
  });

  it("opens Rec with the selected audio", () => {
    openLib();
    fireEvent.click(screen.getByRole("button", { name: "Edit Rain Loop" }));
    expect(screen.getByRole("heading", { name: "Rec" })).toBeInTheDocument();
    expect(screen.getByLabelText("Audio name")).toHaveValue("Rain Loop");
  });
});
