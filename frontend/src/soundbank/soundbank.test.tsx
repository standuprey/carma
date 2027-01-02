import { fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import App from "../App";

function openLib() {
  render(<App />);
  fireEvent.click(screen.getByRole("button", { name: "Lib" }));
}

async function openSoundbankFromSoundbankTab(name: string) {
  openLib();
  fireEvent.click(screen.getByRole("tab", { name: /Soundbank/ }));
  fireEvent.click(await screen.findByRole("button", { name: `Edit ${name}` }));
}

async function openSoundbankFromSound(name: string) {
  openLib();
  fireEvent.click(screen.getByRole("tab", { name: /Sounds/ }));
  fireEvent.click(await screen.findByRole("button", { name: `Edit ${name}` }));
}

function pressKeys(...keys: string[]) {
  for (const key of keys) fireEvent.keyDown(document.body, { key });
}


function dragSoundSelection(from: number, to: number) {
  const box = document.querySelector(".sound-wave") as HTMLElement;
  vi.spyOn(box, "getBoundingClientRect").mockReturnValue({
    left: 0,
    width: 1000,
    top: 0,
    height: 112,
    right: 1000,
    bottom: 112,
    x: 0,
    y: 0,
    toJSON: () => ({}),
  });
  fireEvent.pointerDown(box, { clientX: from * 1000, clientY: 50, pointerId: 1 });
  fireEvent.pointerMove(box, { clientX: to * 1000, clientY: 50, pointerId: 1 });
  fireEvent.pointerUp(box, { clientX: to * 1000, clientY: 50, pointerId: 1 });
}

describe("Soundbank screen", () => {
  it("separates the Sound and Soundbank pages and keeps edits in memory", async () => {
    await openSoundbankFromSoundbankTab("Moss Pad");

    expect(screen.getByRole("heading", { name: "Soundbank" })).toBeInTheDocument();
    expect(screen.getByLabelText("Soundbank name")).toHaveValue("Moss Pad");
    expect(screen.getByRole("button", { name: "Pad" })).toHaveAttribute("aria-pressed", "true");
    fireEvent.change(screen.getByLabelText("Soundbank name"), { target: { value: "Moss Pad Wide" } });

    pressKeys("n", "d");
    expect(screen.getByRole("heading", { name: "Sound" })).toBeInTheDocument();
    expect(screen.getByLabelText("Sound name")).toHaveValue("Moss Chord");
    fireEvent.change(screen.getByLabelText("Sound name"), { target: { value: "Moss Chord Wide" } });

    pressKeys("n", "k");
    const switcher = screen.getByLabelText("Switch soundbank");
    expect(switcher).toHaveValue("moss-pad");
    fireEvent.change(switcher, { target: { value: "dust-pad" } });
    expect(screen.getByLabelText("Soundbank name")).toHaveValue("Dust Pad");

    fireEvent.change(screen.getByLabelText("Switch soundbank"), { target: { value: "moss-pad" } });
    expect(screen.getByLabelText("Soundbank name")).toHaveValue("Moss Pad Wide");
    pressKeys("n", "d");
    expect(screen.getByLabelText("Sound name")).toHaveValue("Moss Chord Wide");
  });

  it("assigns and unassigns the selected sound from the current soundbank", async () => {
    await openSoundbankFromSound("Moss Chord");

    expect(screen.getByRole("button", { name: "Unassign" })).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Unassign" }));
    expect(screen.queryByRole("button", { name: "Unassign" })).not.toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "Assign" }));
    const bankDialog = screen.getByRole("dialog", { name: "Assign Moss Chord to a soundbank" });
    fireEvent.click(within(bankDialog).getByRole("button", { name: /Night Pad/ }));
    expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Unassign" })).not.toBeInTheDocument();

    pressKeys("n", "k");
    expect(screen.getByLabelText("Soundbank name")).toHaveValue("Night Pad");
    expect(screen.getByRole("button", { name: "Assign sound to C3" })).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "Assign sound to C3" }));
    const soundDialog = screen.getByRole("dialog", { name: "Assign a sound to C3" });
    fireEvent.click(within(soundDialog).getByRole("button", { name: /Moss Chord/ }));
    expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
    expect(within(screen.getByRole("button", { name: "Replace sound on C3" })).getByText("Moss Chord")).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "Clear C3" }));
    expect(screen.getByRole("button", { name: "Assign sound to C3" })).toBeInTheDocument();
  });

  it("assigns sounds to drum pads and keys and switches the explicit type", async () => {
    await openSoundbankFromSoundbankTab("Rust Kit");

    expect(screen.getByRole("button", { name: "Drum" })).toHaveAttribute("aria-pressed", "true");
    expect(within(screen.getByRole("button", { name: "Replace sound on Pad 1" })).getByText("Rust Kick")).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "Assign sound to Pad 4" }));
    const padDialog = screen.getByRole("dialog", { name: "Assign a sound to Pad 4" });
    fireEvent.click(within(padDialog).getByRole("button", { name: /Glass Bell/ }));
    expect(within(screen.getByRole("button", { name: "Replace sound on Pad 4" })).getByText("Glass Bell")).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "Pad" }));
    expect(screen.getByRole("button", { name: "Pad" })).toHaveAttribute("aria-pressed", "true");
    fireEvent.click(screen.getByRole("button", { name: "Assign sound to D3" }));
    const keyDialog = screen.getByRole("dialog", { name: "Assign a sound to D3" });
    fireEvent.click(within(keyDialog).getByRole("button", { name: /Ember Drone/ }));
    expect(within(screen.getByRole("button", { name: "Replace sound on D3" })).getByText("Ember Drone")).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "Drum" }));
    expect(screen.getByRole("button", { name: "Drum" })).toHaveAttribute("aria-pressed", "true");
    expect(screen.getByRole("button", { name: "Replace sound on Pad 1" })).toBeInTheDocument();
  });

  it("previews plugin slots with components and opens the generating discussion", async () => {
    await openSoundbankFromSoundbankTab("Moss Pad");
    expect(within(screen.getByRole("region", { name: "Plugin slots" })).getByText("Tape Saturation")).toBeInTheDocument();
    expect(screen.getByText("Drive")).toBeInTheDocument();
    expect(screen.getByText("Room Reverb")).toBeInTheDocument();
    expect(screen.getByRole("slider", { name: "Drive knob" })).toHaveAttribute("aria-valuenow", "45");
    const selector = screen.getByRole("slider", { name: "Tone selector" });
    expect(selector).toHaveAttribute("aria-valuetext", "Warm");
    fireEvent.keyDown(selector, { key: "ArrowRight" });
    expect(selector).toHaveAttribute("aria-valuetext", "Bright");
    expect(screen.getAllByRole("img", { name: "Output monitor" })).toHaveLength(3);
    fireEvent.click(screen.getByRole("button", { name: "Open discussion for Tape Saturation" }));
    const sidebar = screen.getByRole("complementary", { name: "Plugin generation chat" });
    expect(within(sidebar).getByLabelText("Plugin name")).toHaveValue("Tape Saturation");
    expect(within(sidebar).getByText(/tape-saturation/)).toBeInTheDocument();
    expect(within(sidebar).getByText(/Make a warm tape saturation/)).toBeInTheDocument();
    expect(within(sidebar).getByText(/Built Tape Saturation/)).toBeInTheDocument();
    fireEvent.change(within(sidebar).getByLabelText("Plugin name"), { target: { value: "Warm Tape" } });
    expect(within(sidebar).getByLabelText("Plugin name")).toHaveValue("Warm Tape");
    expect(within(sidebar).getByText(/tape-saturation/)).toBeInTheDocument();
    fireEvent.click(within(sidebar).getByRole("button", { name: "Close plugin generation chat" }));
    expect(screen.getByText("Warm Tape")).toBeInTheDocument();
    expect(screen.queryByRole("complementary", { name: "Plugin generation chat" })).not.toBeInTheDocument();
  });

  it("keeps plugin slots independent on the Sound and Soundbank pages and records a sound prompt", async () => {
    await openSoundbankFromSoundbankTab("Moss Pad");

    fireEvent.click(screen.getByRole("button", { name: "Add plugin slot" }));
    expect(screen.getByRole("button", { name: "Remove plugin slot plugin4" })).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Remove plugin slot plugin4" }));
    expect(screen.queryByRole("button", { name: "Remove plugin slot plugin4" })).not.toBeInTheDocument();

    pressKeys("n", "d");
    expect(screen.queryByRole("button", { name: "Remove plugin slot plugin4" })).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Add plugin slot" }));
    expect(screen.getByRole("button", { name: "Remove plugin slot plugin4" })).toBeInTheDocument();

    const prompt = screen.getByLabelText("AI prompt");
    fireEvent.change(prompt, { target: { value: "Add gentle saturation" } });
    fireEvent.click(screen.getByRole("button", { name: "Send" }));
    expect(prompt).toHaveValue("");
    expect(screen.queryByText(/Prompt pending/)).not.toBeInTheDocument();
    const sidebar = screen.getByRole("complementary", { name: "Plugin generation chat" });
    expect(within(sidebar).getByLabelText("Plugin name")).toHaveValue("new plugin");
    expect(within(sidebar).getByText("Add gentle saturation")).toBeInTheDocument();
    expect(within(sidebar).getByText(/Waiting for LLM answer/)).toBeInTheDocument();
    fireEvent.keyDown(document.body, { key: "Escape" });
    expect(screen.queryByRole("complementary", { name: "Plugin generation chat" })).not.toBeInTheDocument();

    pressKeys("n", "k");
    expect(screen.queryByRole("button", { name: "Remove plugin slot plugin4" })).not.toBeInTheDocument();
    pressKeys("n", "d");
    expect(screen.getByRole("button", { name: "Remove plugin slot plugin4" })).toBeInTheDocument();
  });

  it("detects pitch on the selected sound and assigns that sound to all available notes when pitch is defined", async () => {
    await openSoundbankFromSound("Field Snare");

    expect(screen.getByLabelText("Sound name")).toHaveValue("Field Snare");
    expect(screen.getByText("Not detected")).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Assign to all available notes" })).not.toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "Pitch detection" }));
    expect(screen.queryByText("Not detected")).not.toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Assign to all available notes" })).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "Assign to all available notes" }));
    pressKeys("n", "k");
    expect(screen.getAllByRole("button", { name: /^Replace sound on/ })).toHaveLength(12);
    expect(within(screen.getByRole("button", { name: "Replace sound on C3" })).getByText("Field Snare")).toBeInTheDocument();
    expect(within(screen.getByRole("button", { name: "Replace sound on B3" })).getByText("Field Snare")).toBeInTheDocument();
    pressKeys("n", "d");
    expect(screen.getByRole("button", { name: "Unassign" })).toBeInTheDocument();
  });

  it("opens Edit waveform on the selected sound, cancels without changes, and applies Trim to update it", async () => {
    await openSoundbankFromSound("Moss Chord");
    const waveBefore = document.querySelector(".sound-wave path")?.getAttribute("d");
    fireEvent.click(screen.getByRole("button", { name: "Edit waveform" }));
    expect(screen.getByRole("button", { name: "Trim" })).toBeDisabled();
    dragSoundSelection(0.333, 0.666);
    expect(screen.getByRole("button", { name: "Trim" })).toBeEnabled();

    fireEvent.click(screen.getByRole("button", { name: "Gain" }));
    expect(screen.getByLabelText("Gain")).toHaveValue("1.0");
    fireEvent.click(screen.getByRole("button", { name: "Cancel" }));
    expect(screen.queryByRole("button", { name: "Trim" })).not.toBeInTheDocument();
    expect(document.querySelector(".sound-wave path")?.getAttribute("d")).toBe(waveBefore);
    expect(screen.getByLabelText("Sound duration")).toHaveTextContent("0:03");

    fireEvent.click(screen.getByRole("button", { name: "Edit waveform" }));
    dragSoundSelection(0.333, 0.666);
    fireEvent.click(screen.getByRole("button", { name: "Trim" }));
    await waitFor(() => expect(screen.getByLabelText("Sound duration")).toHaveTextContent("0:01"));
    expect(document.querySelector(".sound-wave path")?.getAttribute("d")).not.toBe(waveBefore);
    expect(screen.getByRole("button", { name: "Trim" })).toBeEnabled();
  });
});
