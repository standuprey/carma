import { fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import App from "../App";

async function openLibAudio(name: string) {
  render(<App />);
  fireEvent.click(screen.getByRole("button", { name: "Lib" }));
  fireEvent.click(await screen.findByRole("button", { name: `Edit ${name}` }));
}


function dragSelect(box: Element, from: number, to: number) {
  vi.spyOn(box as HTMLElement, "getBoundingClientRect").mockReturnValue({
    left: 0,
    width: 1000,
    top: 0,
    height: 100,
    right: 1000,
    bottom: 100,
    x: 0,
    y: 0,
    toJSON: () => ({}),
  });
  fireEvent.pointerDown(box, { clientX: from * 1000, clientY: 50, pointerId: 1 });
  fireEvent.pointerMove(box, { clientX: to * 1000, clientY: 50, pointerId: 1 });
  fireEvent.pointerUp(box, { clientX: to * 1000, clientY: 50, pointerId: 1 });
}

describe("Rec screen", () => {
  it("opens empty from the top nav and creates or imports in-memory audio", async () => {
    render(<App />);
    fireEvent.click(screen.getByRole("button", { name: "Rec" }));

    expect(screen.getByRole("heading", { name: "Rec" })).toBeInTheDocument();
    expect(screen.getByLabelText("Audio name")).toBeDisabled();
    expect(screen.getByRole("button", { name: "Duplicate" })).toBeDisabled();
    expect(screen.getByRole("button", { name: "Save audio" })).toBeDisabled();
    expect(screen.queryByRole("button", { name: "Chop" })).not.toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Add plugin slot" })).toBeDisabled();

    fireEvent.click(screen.getByRole("button", { name: "Start recording" }));
    expect(screen.getByLabelText("Audio name")).toHaveValue("Rec 1");
    expect(screen.getByRole("button", { name: "Stop recording" })).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Stop recording" }));
    fireEvent.click(screen.getByRole("tab", { name: /Capture/ }));
    expect(screen.getByRole("button", { name: "Start recording" })).toBeInTheDocument();

    fireEvent.change(screen.getByLabelText("Import audio file"), {
      target: { files: [new File(["audio"], "vocal-take.wav", { type: "audio/wav" })] },
    });
    expect(screen.getByLabelText("Audio name")).toHaveValue("vocal-take.wav");
  });

  it("returns to Lib from an audio opened in the library", async () => {
    await openLibAudio("Rain Loop");
    expect(screen.getByLabelText("Audio name")).toHaveValue("Rain Loop");
    fireEvent.click(screen.getByRole("button", { name: "Back to Lib" }));
    expect(screen.getByRole("tab", { name: /Audio/ })).toHaveAttribute("aria-selected", "true");
    expect(screen.getByRole("button", { name: "Edit Rain Loop" })).toBeInTheDocument();
  });

  it("renames, saves, duplicates, adds plugins and records a pending prompt in memory", async () => {
    await openLibAudio("Rain Loop");
    expect(screen.getByLabelText("Audio name")).toHaveValue("Rain Loop");
    expect(screen.queryByText("Audio selected")).not.toBeInTheDocument();

    const name = screen.getByLabelText("Audio name");
    fireEvent.change(name, { target: { value: "Rain Loop Clean" } });
    fireEvent.click(screen.getByRole("button", { name: "Undo" }));
    expect(screen.getByLabelText("Audio name")).toHaveValue("Rain Loop");

    fireEvent.change(screen.getByLabelText("Audio name"), { target: { value: "Rain Loop Clean" } });
    fireEvent.click(screen.getByRole("button", { name: "Save audio" }));
    expect(screen.queryByText("Saved")).not.toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "Duplicate" }));
    expect(screen.getByLabelText("Audio name")).toHaveValue("Rain Loop Clean copy");

    fireEvent.click(screen.getByRole("button", { name: "Add plugin slot" }));
    expect(screen.getByRole("button", { name: "Remove plugin slot plugin4" })).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "Remove plugin slot plugin4" }));
    expect(screen.queryByRole("button", { name: "Remove plugin slot plugin4" })).not.toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Remove plugin slot plugin1" })).toBeInTheDocument();

    const prompt = screen.getByLabelText("AI prompt");
    fireEvent.change(prompt, { target: { value: "Add gentle saturation" } });
    fireEvent.click(screen.getByRole("button", { name: "Send" }));
    expect(prompt).toHaveValue("");
    expect(screen.queryByText(/Prompt pending/)).not.toBeInTheDocument();
    const sidebar = screen.getByRole("complementary", { name: "Plugin generation chat" });
    expect(within(sidebar).getByLabelText("Plugin name")).toHaveValue("new plugin");
    expect(within(sidebar).getByText("Add gentle saturation")).toBeInTheDocument();
    expect(within(sidebar).getByText(/Waiting for LLM answer/)).toBeInTheDocument();
    fireEvent.click(within(sidebar).getByRole("button", { name: "Close plugin generation chat" }));
    expect(screen.queryByRole("complementary", { name: "Plugin generation chat" })).not.toBeInTheDocument();
    expect(screen.queryByText(/Prompt pending/)).not.toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "Save audio" }));
    fireEvent.click(screen.getByRole("button", { name: "Lib" }));
    expect(screen.getByRole("button", { name: "Edit Rain Loop Clean copy" })).toBeInTheDocument();
  });

  it("shows the capture and chop flow states", async () => {
    render(<App />);
    fireEvent.click(screen.getByRole("button", { name: "Rec" }));
    expect(screen.getByRole("tab", { name: /Capture/ })).toHaveAttribute("aria-selected", "true");
    expect(screen.getByRole("tab", { name: /Chop/ })).toBeDisabled();
    expect(screen.queryByRole("button", { name: "Chop" })).not.toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Save chops" })).not.toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Start recording" })).toBeInTheDocument();
    expect(screen.getByLabelText("Input 1")).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "Start recording" }));
    expect(screen.getByRole("tab", { name: /Mold/ })).toBeDisabled();
    expect(screen.getByRole("tab", { name: /Chop/ })).toBeDisabled();
    fireEvent.click(screen.getByRole("button", { name: "Stop recording" }));
    expect(screen.getByRole("tab", { name: /Mold/ })).toHaveAttribute("aria-selected", "true");
    expect(screen.getByRole("button", { name: "Gain" })).toBeDisabled();
    expect(screen.queryByLabelText("Select Chop 1")).not.toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Cancel" })).toBeEnabled();

    fireEvent.click(screen.getByRole("tab", { name: /Capture/ }));
    expect(screen.getByRole("tab", { name: /Capture/ })).toHaveAttribute("aria-selected", "true");
    expect(screen.getByRole("button", { name: "Start recording" })).toBeInTheDocument();
    expect(screen.queryByLabelText("Select Chop 1")).not.toBeInTheDocument();
    expect(screen.getByRole("tab", { name: /Chop/ })).toBeEnabled();

    fireEvent.click(screen.getByRole("tab", { name: /Chop/ }));
    expect(screen.getByRole("tab", { name: /Chop/ })).toHaveAttribute("aria-selected", "true");
    expect(screen.getByRole("button", { name: "Save chops" })).toBeEnabled();

    fireEvent.click(screen.getByRole("button", { name: "Cancel" }));
    expect(screen.getByRole("tab", { name: /Capture/ })).toHaveAttribute("aria-selected", "true");
  });

  it("keeps a resumable plugin draft id with a renameable provisional name", async () => {
    await openLibAudio("Rain Loop");
    const prompt = screen.getByLabelText("AI prompt");
    fireEvent.change(prompt, { target: { value: "Make a tape delay" } });
    fireEvent.click(screen.getByRole("button", { name: "Send" }));

    let sidebar = screen.getByRole("complementary", { name: "Plugin generation chat" });
    expect(within(sidebar).getByText(/plugin-1/)).toBeInTheDocument();
    const nameInput = within(sidebar).getByLabelText("Plugin name");
    expect(nameInput).toHaveValue("new plugin");
    fireEvent.change(nameInput, { target: { value: "Tape Delay" } });
    expect(nameInput).toHaveValue("Tape Delay");
    expect(within(sidebar).getByText(/plugin-1/)).toBeInTheDocument();

    fireEvent.click(within(sidebar).getByRole("button", { name: "Close plugin generation chat" }));
    expect(screen.queryByRole("complementary", { name: "Plugin generation chat" })).not.toBeInTheDocument();
    const resume = screen.getByRole("button", { name: "Resume plugin generation chat for Tape Delay" });
    expect(resume.closest(".plugin-draft-row")).toHaveTextContent("plugin-1");
    fireEvent.click(resume);

    sidebar = screen.getByRole("complementary", { name: "Plugin generation chat" });
    expect(within(sidebar).getByLabelText("Plugin name")).toHaveValue("Tape Delay");
    expect(within(sidebar).getByText("Make a tape delay")).toBeInTheDocument();
    expect(within(sidebar).queryByText(/Waiting for LLM answer/)).not.toBeInTheDocument();

    fireEvent.change(screen.getByLabelText("AI prompt"), { target: { value: "Add feedback" } });
    fireEvent.click(screen.getByRole("button", { name: "Send" }));
    expect(within(sidebar).getByLabelText("Plugin name")).toHaveValue("Tape Delay");
    expect(within(sidebar).getByText("Make a tape delay")).toBeInTheDocument();
    expect(within(sidebar).getByText("Add feedback")).toBeInTheDocument();
    expect(within(sidebar).getByText(/Waiting for LLM answer/)).toBeInTheDocument();
    expect(within(sidebar).getByText(/plugin-1/)).toBeInTheDocument();
  });

  it("zooms and pans the waveform sample", async () => {
    await openLibAudio("Rain Loop");
    expect(screen.getByLabelText("Waveform zoom")).toHaveTextContent("1×");
    expect(screen.queryByLabelText("Waveform position")).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Zoom in" }));
    expect(screen.getByLabelText("Waveform zoom")).toHaveTextContent("1.5×");
    expect(screen.getByLabelText("Waveform position")).toBeInTheDocument();
    const waveform = document.querySelector(".waveform");
    expect(waveform?.getAttribute("viewBox")).toBe("20 0 80 24");
    fireEvent.keyDown(document.body, { key: "+" });
    expect(screen.getByLabelText("Waveform zoom")).toHaveTextContent("2.3×");
    fireEvent.keyDown(document.body, { key: "0" });
    expect(screen.getByLabelText("Waveform zoom")).toHaveTextContent("1×");
    fireEvent.keyDown(document.body, { key: "z" });
    expect(screen.getByLabelText("Pending keys")).toHaveTextContent("Zoom waveform in");
    fireEvent.keyDown(document.body, { key: "i" });
    expect(screen.getByLabelText("Waveform zoom")).toHaveTextContent("1.5×");
    fireEvent.keyDown(document.body, { key: "z" });
    fireEvent.keyDown(document.body, { key: "f" });
    expect(screen.getByLabelText("Waveform zoom")).toHaveTextContent("1×");

    for (let step = 0; step < 40; step += 1) fireEvent.keyDown(document.body, { key: "+" });
    expect(screen.getByText(/samples/)).toHaveTextContent("16 samples");
    expect(screen.getByRole("button", { name: "Zoom in" })).toBeDisabled();
  });

  it("edits auto-proposed chop regions and saves selected chops into a filtered Lib Sounds view", async () => {
    await openLibAudio("Rain Loop");

    expect(screen.getByRole("button", { name: "Duplicate" })).toBeEnabled();
    expect(screen.getByRole("button", { name: "Save audio" })).toBeEnabled();
    expect(screen.queryByRole("button", { name: "Chop" })).not.toBeInTheDocument();
    expect(screen.getByLabelText("Select Chop 1")).toBeChecked();
    expect(screen.getByLabelText("Select Chop 2")).toBeChecked();
    expect(screen.getByLabelText("Select Chop 3")).not.toBeChecked();

    const start = screen.getByLabelText("Chop 1 start");
    fireEvent.change(start, { target: { value: "0:00.5" } });
    expect(screen.getByLabelText("Chop 1 start")).toHaveValue("0:00.5");

    const firstEnd = screen.getByLabelText("Chop 1 end").getAttribute("value");
    const waveBox = document.querySelector(".wave-box.chop-box") as HTMLElement;
    vi.spyOn(waveBox, "getBoundingClientRect").mockReturnValue({
      left: 0,
      width: 100,
      top: 0,
      height: 100,
      right: 100,
      bottom: 100,
      x: 0,
      y: 0,
      toJSON: () => ({}),
    });
    fireEvent.doubleClick(waveBox, { clientX: 50 });
    expect(screen.getByLabelText("Select Chop 4")).toBeInTheDocument();
    expect(screen.getByLabelText("Chop 1 end").getAttribute("value")).toBe(firstEnd);
    const endBefore = screen.getByLabelText("Chop 1 end").getAttribute("value");
    fireEvent.keyDown(screen.getByRole("button", { name: "Chop 1 end handle" }), { key: "ArrowLeft" });
    expect(screen.getByLabelText("Chop 1 end").getAttribute("value")).not.toBe(endBefore);
    const chop1Start = screen.getByLabelText("Chop 1 start").getAttribute("value");
    fireEvent.keyDown(document.body, { key: "]" });
    expect(screen.getByLabelText("Chop 1 start").getAttribute("value")).toBe("0:00.6");
    fireEvent.keyDown(document.body, { key: "}", shiftKey: true });
    expect(screen.getByLabelText("Chop 1 start").getAttribute("value")).toBe("0:01.6");
    fireEvent.keyDown(document.body, { key: "]", ctrlKey: true });
    expect(screen.getByLabelText("Chop 1 start").getAttribute("value")).toBe("0:01.61");
    expect(screen.getByLabelText("Chop 1 start").getAttribute("value")).not.toBe(chop1Start);
    fireEvent.keyDown(document.body, { key: "j" });
    expect(screen.getByLabelText("Select Chop 2")).toHaveFocus();
    fireEvent.click(screen.getByRole("button", { name: "Remove Chop 4" }));
    expect(screen.queryByLabelText("Select Chop 4")).not.toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "Save chops" }));

    expect(screen.getByRole("tab", { name: /Sounds/ })).toHaveAttribute("aria-selected", "true");
    expect(screen.getByText("Rain Loop chop 1")).toBeInTheDocument();
    expect(screen.getByText("Rain Loop chop 2")).toBeInTheDocument();
    expect(screen.queryByText("Rust Kick")).not.toBeInTheDocument();

    const filter = screen.getByRole("group", { name: "Active filter" });
    expect(within(filter).getByText("New chops")).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Clear new chops filter" }));
    expect(screen.getByText("Rust Kick")).toBeInTheDocument();
    expect(screen.getByText("Rain Loop chop 1")).toBeInTheDocument();
  });

  it("shows the Capture, Mold and Chop tabs with Mold enabled only with audio and not recording", async () => {
    render(<App />);
    fireEvent.click(screen.getByRole("button", { name: "Rec" }));
    expect(screen.getByRole("tab", { name: /Capture/ })).toHaveAttribute("aria-selected", "true");
    expect(screen.getByRole("tab", { name: /Mold/ })).toBeDisabled();
    expect(screen.getByRole("tab", { name: /Chop/ })).toBeDisabled();

    fireEvent.click(screen.getByRole("button", { name: "Start recording" }));
    expect(screen.getByRole("tab", { name: /Mold/ })).toBeDisabled();
    expect(screen.getByRole("tab", { name: /Chop/ })).toBeDisabled();
    fireEvent.click(screen.getByRole("button", { name: "Stop recording" }));
    expect(screen.getByRole("tab", { name: /Mold/ })).toBeEnabled();
    expect(screen.getByRole("tab", { name: /Chop/ })).toBeEnabled();

    fireEvent.click(screen.getByRole("tab", { name: /Mold/ }));
    expect(screen.getByRole("tab", { name: /Mold/ })).toHaveAttribute("aria-selected", "true");
    expect(screen.queryByLabelText("Select Chop 1")).not.toBeInTheDocument();
    for (const name of ["Normalize", "Gain", "Fade", "Trim", "Reverse", "Pitch shift", "Time stretch", "Formula"]) {
      expect(screen.getByRole("button", { name })).toBeInTheDocument();
    }
    expect(screen.queryByRole("button", { name: /Slice|Mix|Replace/ })).not.toBeInTheDocument();
    expect(screen.queryByLabelText("Name")).not.toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "Cancel" }));
    expect(screen.getByRole("tab", { name: /Capture/ })).toHaveAttribute("aria-selected", "true");
  });

  it("selects a wav range, enables operations, applies Trim directly and Undo restores the audio", async () => {
    await openLibAudio("Rain Loop");
    fireEvent.click(screen.getByRole("tab", { name: /Mold/ }));
    expect(screen.getByRole("button", { name: "Trim" })).toBeDisabled();
    expect(screen.getByText(/No selection/)).toBeInTheDocument();

    dragSelect(document.querySelector(".wave-box") as HTMLElement, 0, 0.2);
    expect(screen.getByText(/Selection 0:00.0 – 0:06.0 · 288,000 frames/)).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Trim" })).toBeEnabled();
    const beforeWave = document.querySelector(".wave-line")?.getAttribute("d");
    expect(document.querySelector(".wave-duration")).toHaveTextContent("0:30");

    fireEvent.click(screen.getByRole("button", { name: "Trim" }));
    await waitFor(() => expect(document.querySelector(".wave-duration")).toHaveTextContent("0:06"));
    expect(document.querySelector(".wave-line")?.getAttribute("d")).not.toBe(beforeWave);
    expect(screen.getByText(/Selection 0:00.0 – 0:06.0/)).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Apply" })).not.toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "Undo" }));
    expect(document.querySelector(".wave-duration")).toHaveTextContent("0:30");
    expect(document.querySelector(".wave-line")?.getAttribute("d")).toBe(beforeWave);
  });

  it("shows one param form at a time and reports indexed apply failures without changing audio", async () => {
    await openLibAudio("Rain Loop");
    fireEvent.click(screen.getByRole("tab", { name: /Mold/ }));
    dragSelect(document.querySelector(".wave-box") as HTMLElement, 0.1, 0.3);
    fireEvent.click(screen.getByRole("button", { name: "Gain" }));
    expect(screen.getByRole("button", { name: "Gain" })).toHaveClass("active");
    expect(screen.getByLabelText("Gain")).toHaveValue("1.0");
    expect(screen.getByRole("button", { name: "Apply" })).toBeEnabled();
    fireEvent.change(screen.getByLabelText("Gain"), { target: { value: "0.5" } });

    fireEvent.click(screen.getByRole("button", { name: "Formula" }));
    expect(screen.getByLabelText("Expression")).toHaveValue("");
    expect(screen.getByRole("button", { name: "Apply" })).toBeDisabled();
    fireEvent.change(screen.getByLabelText("Expression"), { target: { value: "x *" } });
    const beforeWave = document.querySelector(".wave-line")?.getAttribute("d");
    fireEvent.click(screen.getByRole("button", { name: "Apply" }));
    await waitFor(() => expect(screen.getByText(/op\[0\]:/)).toBeInTheDocument());
    expect(document.querySelector(".wave-duration")).toHaveTextContent("0:30");
    expect(document.querySelector(".wave-line")?.getAttribute("d")).toBe(beforeWave);
    expect(screen.getByRole("button", { name: "Formula" })).toHaveClass("active");
  });

  it("pitch shift preserves duration by default and changes duration when Preserve duration is unchecked", async () => {
    await openLibAudio("Rain Loop");
    fireEvent.click(screen.getByRole("tab", { name: /Mold/ }));
    dragSelect(document.querySelector(".wave-box") as HTMLElement, 0, 0.2);
    fireEvent.click(screen.getByRole("button", { name: "Pitch shift" }));
    expect(screen.getByLabelText("Preserve duration")).toBeChecked();
    fireEvent.click(screen.getByRole("button", { name: "Apply" }));
    await waitFor(() => expect(document.querySelector(".wave-duration")).toHaveTextContent("0:30"));

    fireEvent.click(screen.getByRole("button", { name: "Pitch shift" }));
    fireEvent.change(screen.getByLabelText("Semitones"), { target: { value: "12" } });
    fireEvent.click(screen.getByLabelText("Preserve duration"));
    expect(screen.getByLabelText("Preserve duration")).not.toBeChecked();
    fireEvent.click(screen.getByRole("button", { name: "Apply" }));
    await waitFor(() => expect(document.querySelector(".wave-duration")).toHaveTextContent("0:27"));
  });

  it("moves from Mold to Chop with the Chop button next to Cancel", async () => {
    await openLibAudio("Rain Loop");
    fireEvent.click(screen.getByRole("tab", { name: /Mold/ }));
    const summary = screen.getByText(/Selection|No selection/);
    expect(summary).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Chop" }));
    expect(screen.getByRole("tab", { name: /Chop/ })).toHaveAttribute("aria-selected", "true");
    expect(screen.getByRole("button", { name: "Save chops" })).toBeEnabled();
    expect(screen.getByLabelText("Select Chop 1")).toBeInTheDocument();
  });
});
