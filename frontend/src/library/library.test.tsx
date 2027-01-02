import { fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import App from "../App";
import { resetLibraryFallback } from "../state/libraryFallback";
import { loadLibrary, renameAudioCommand, renameSoundCommand } from "../state/library";

async function openLib() {
  render(<App />);
  fireEvent.click(screen.getByRole("button", { name: "Lib" }));
  await screen.findByRole("button", { name: "Edit Rain Loop" });
}

async function openLibTab(name: RegExp) {
  await openLib();
  fireEvent.click(screen.getByRole("tab", { name }));
}

function pressKeys(...keys: string[]) {
  for (const key of keys) fireEvent.keyDown(document.body, { key });
}

describe("Lib screen", () => {
  it("loads real catalogs and switches tabs with search and the soundbank filter", async () => {
    await openLib();
    expect(screen.getByRole("heading", { name: "Lib" })).toBeInTheDocument();
    fireEvent.click(screen.getByRole("tab", { name: /Sounds/ }));

    await screen.findByText("Rust Kick");
    const search = screen.getByLabelText("Search library");
    fireEvent.change(search, { target: { value: "snare" } });
    expect(screen.getByText("Rust Snare")).toBeInTheDocument();
    expect(screen.getByText("Field Snare")).toBeInTheDocument();
    expect(screen.queryByText("Rust Kick")).not.toBeInTheDocument();

    fireEvent.click(screen.getByRole("tab", { name: /Soundbank/ }));
    await screen.findByText("Rust Kit");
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

  it("previews one card at a time with play/stop and a toast close button", async () => {
    await openLib();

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

  it("clears soundbank assignments when a library sound is deleted", async () => {
    await openLibTab(/Sounds/);
    await screen.findByText("Rust Kick");
    fireEvent.click(screen.getByRole("button", { name: "Delete Rust Kick" }));
    fireEvent.click(within(screen.getByRole("dialog", { name: "Delete Rust Kick?" })).getByRole("button", { name: "Delete" }));
    await waitFor(() => expect(screen.queryByText("Rust Kick")).not.toBeInTheDocument());

    const library = await loadLibrary();
    const kit = library.soundbanks.soundbanks.find((bank) => bank.id === "rust-kit");
    expect(kit?.soundIds).not.toContain("rust-kick");
    expect(kit?.soundIds).toContain("rust-snare");

    fireEvent.click(screen.getByRole("tab", { name: /Soundbank/ }));
    fireEvent.click(await screen.findByRole("button", { name: "Edit Rust Kit" }));
    expect(screen.getByRole("button", { name: "Assign sound to Pad 1" })).toBeInTheDocument();
    expect(screen.queryByText("Unknown sound")).not.toBeInTheDocument();
    expect(within(screen.getByRole("button", { name: "Replace sound on Pad 2" })).getByText("Rust Snare")).toBeInTheDocument();
  });

  it("asks for confirmation before deleting and keeps the item on cancel", async () => {
    await openLib();

    fireEvent.click(screen.getByRole("button", { name: "Delete Rain Loop" }));
    let dialog = screen.getByRole("dialog", { name: "Delete Rain Loop?" });
    fireEvent.click(within(dialog).getByRole("button", { name: "Cancel" }));
    expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
    expect(screen.getByText("Rain Loop")).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "Delete Rain Loop" }));
    dialog = screen.getByRole("dialog", { name: "Delete Rain Loop?" });
    fireEvent.click(within(dialog).getByRole("button", { name: "Delete" }));
    await waitFor(() => expect(screen.queryByText("Rain Loop")).not.toBeInTheDocument());
  });

  it("imports an audio and a sound from the trailing add cell and reports failures", async () => {
    await openLib();
    fireEvent.change(screen.getByLabelText("Import audio file"), {
      target: { files: [new File(["audio"], "guitar-take.wav", { type: "audio/wav" })] },
    });
    expect(await screen.findByText("guitar-take.wav")).toBeInTheDocument();

    const before = screen.getByRole("tab", { name: /Audio/ }).textContent;
    fireEvent.change(screen.getByLabelText("Import audio file"), {
      target: { files: [new File(["bad"], "corrupt.wav", { type: "audio/wav" })] },
    });
    expect(await screen.findByRole("alert")).toHaveTextContent("corrupt.wav");
    expect(screen.getByRole("tab", { name: /Audio/ }).textContent).toBe(before);
    expect(screen.queryByText("corrupt.wav")).not.toBeInTheDocument();

    fireEvent.click(screen.getByRole("tab", { name: /Sounds/ }));
    await screen.findByText("Rust Kick");
    fireEvent.change(screen.getByLabelText("Import sound file"), {
      target: { files: [new File(["audio"], "rim-shot.wav", { type: "audio/wav" })] },
    });
    expect(await screen.findByText("rim-shot.wav")).toBeInTheDocument();
  });

  it("renames audio and sound entries through the set commands", async () => {
    const renamedAudio = await renameAudioCommand("rain-loop", "Rain Loop Clean");
    expect(renamedAudio.audios.audios.find((item) => item.id === "rain-loop")?.name).toBe("Rain Loop Clean");
    const renamedSound = await renameSoundCommand("rust-kick", "Kick");
    expect(renamedSound.sounds.sounds.find((item) => item.id === "rust-kick")?.name).toBe("Kick");
    await expect(renameSoundCommand("missing", "Nope")).rejects.toThrow("missing");
  });

  it("shows no fixture library data when the catalogs are empty", async () => {
    resetLibraryFallback();
    render(<App />);
    fireEvent.click(screen.getByRole("button", { name: "Lib" }));
    expect(await screen.findByText("0 audios")).toBeInTheDocument();
    expect(screen.queryByText("Rain Loop")).not.toBeInTheDocument();
    expect(screen.queryByText("Rust Kick")).not.toBeInTheDocument();
  });

  it("opens the Soundbank screen from a pad soundbank and the Sound screen via n d", async () => {
    await openLibTab(/Soundbank/);
    await screen.findByText("Moss Pad");
    fireEvent.click(screen.getByRole("button", { name: "Edit Moss Pad" }));
    expect(screen.getByRole("heading", { name: "Soundbank" })).toBeInTheDocument();
    expect(screen.getByLabelText("Soundbank name")).toHaveValue("Moss Pad");
    expect(screen.getByRole("button", { name: "Pad" })).toHaveAttribute("aria-pressed", "true");
    pressKeys("n", "d");
    expect(screen.getByRole("heading", { name: "Sound" })).toBeInTheDocument();
    expect(screen.getByLabelText("Sound name")).toHaveValue("Moss Chord");
  });

  it("opens the Soundbank screen from a beat soundbank with no sound selected", async () => {
    await openLibTab(/Soundbank/);
    await screen.findByText("Rust Kit");
    fireEvent.click(screen.getByRole("button", { name: "Edit Rust Kit" }));
    expect(screen.getByLabelText("Soundbank name")).toHaveValue("Rust Kit");
    expect(screen.getByRole("button", { name: "Drum" })).toHaveAttribute("aria-pressed", "true");
    pressKeys("n", "d");
    expect(screen.getByRole("heading", { name: "Sound" })).toBeInTheDocument();
    expect(screen.getByLabelText("Sound name")).toBeDisabled();
  });

  it("opens the Sound screen from a sound, or empty when unassigned", async () => {
    await openLibTab(/Sounds/);
    fireEvent.click(await screen.findByRole("button", { name: "Edit Glass Bell" }));
    expect(screen.getByRole("heading", { name: "Sound" })).toBeInTheDocument();
    expect(screen.getByLabelText("Sound name")).toHaveValue("Glass Bell");
    pressKeys("n", "k");
    expect(screen.getByLabelText("Soundbank name")).toHaveValue("Glass Kit");

    fireEvent.click(screen.getByRole("button", { name: "Back to Lib" }));
    fireEvent.click(screen.getByRole("tab", { name: /Sounds/ }));
    fireEvent.click(await screen.findByRole("button", { name: "Edit Field Snare" }));
    expect(screen.getByLabelText("Sound name")).toHaveValue("Field Snare");
    expect(screen.queryByRole("button", { name: "Unassign" })).not.toBeInTheDocument();
    pressKeys("n", "k");
    expect(screen.getByLabelText("Soundbank name")).toHaveValue("New Pad Bank");
  });

  it("opens Rec with the selected audio", async () => {
    await openLib();
    fireEvent.click(screen.getByRole("button", { name: "Edit Rain Loop" }));
    expect(screen.getByRole("heading", { name: "Rec" })).toBeInTheDocument();
    expect(screen.getByLabelText("Audio name")).toHaveValue("Rain Loop");
  });
});
