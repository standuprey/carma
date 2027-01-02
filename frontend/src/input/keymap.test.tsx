import { act, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import App from "../App";

afterEach(() => {
  vi.useRealTimers();
});

function press(key: string, target: Element = document.body) {
  fireEvent.keyDown(target, { key });
}

describe("keyboard keymaps", () => {
  it("shows the keybindings help with ? and closes it with Escape", () => {
    render(<App />);
    press("?");
    const dialog = screen.getByRole("dialog", { name: "Keybindings" });
    expect(dialog).toBeInTheDocument();
    expect(dialog.textContent).not.toContain("/");
    expect(screen.getByText("Toggle step n in the active row (e.g. s 4 t, s 1 2 t)")).toBeInTheDocument();
    press("Escape");
    expect(screen.queryByRole("dialog", { name: "Keybindings" })).not.toBeInTheDocument();
  });

  it("shows next-key hints and action feedback in the lower-right toast", () => {
    render(<App />);
    press("n");
    const pending = screen.getByLabelText("Pending keys");
    expect(pending).toHaveTextContent("Open Bar");
    expect(pending).toHaveTextContent("Open Song");
    expect(pending).toHaveTextContent("Open Lib");
    press("s");
    const feedback = screen.getByLabelText("Key feedback");
    expect(feedback).toHaveTextContent("n");
    expect(feedback).toHaveTextContent("s");
    expect(feedback).toHaveTextContent("Open Song");
  });

  it("navigates screens with n-prefixed sequences", () => {
    render(<App />);
    press("n");
    expect(screen.getByLabelText("Pending keys")).toHaveTextContent("n");
    press("s");
    expect(screen.getByLabelText("Beat song lane")).toBeInTheDocument();
    expect(screen.getByLabelText("Key feedback")).toHaveTextContent("Open Song");
    press("n");
    press("l");
    expect(screen.getByRole("tab", { name: /Audio/ })).toBeInTheDocument();
    press("n");
    press("b");
    expect(screen.getByLabelText("Bar screen")).toBeInTheDocument();
  });

  it("toggles a Bar step with n b, b, 1, s, 4, t", () => {
    render(<App />);
    const step = screen.getByLabelText("Kick step 4");
    expect(step).not.toBeChecked();
    for (const key of ["n", "b", "b", "1", "s", "4"]) press(key);
    expect(screen.getByLabelText("Pending keys")).toHaveTextContent("step 4 · t toggles · Esc cancels");
    expect(document.querySelector(".key-step-hint")).toBeNull();
    press("t");
    expect(screen.getByLabelText("Kick step 4")).toBeChecked();
    expect(screen.queryByLabelText("Pending keys")).not.toBeInTheDocument();
  });

  it("times out pending key hints after five seconds and clears them with Escape", () => {
    vi.useFakeTimers();
    render(<App />);
    press("n");
    expect(screen.getByLabelText("Pending keys")).toHaveTextContent("n");
    act(() => {
      vi.advanceTimersByTime(5000);
    });
    expect(screen.queryByLabelText("Pending keys")).not.toBeInTheDocument();
    press("s");
    expect(screen.queryByLabelText("Beat song lane")).not.toBeInTheDocument();
    press("Escape");

    for (const key of ["b", "1", "s", "4"]) press(key);
    expect(screen.getByLabelText("Pending keys")).toHaveTextContent("step 4");
    press("Escape");
    expect(screen.queryByLabelText("Pending keys")).not.toBeInTheDocument();
  });

  it("chooses a Bar instrument with arrows and Enter", () => {
    render(<App />);
    press("r");
    expect(document.activeElement).toHaveTextContent("Kick");
    press("ArrowDown", document.activeElement ?? document.body);
    expect(document.activeElement).toHaveTextContent("Snare");
    press("Enter", document.activeElement ?? document.body);
    expect(screen.getAllByRole("button", { name: "Beat instrument Snare" })).toHaveLength(2);
  });

  it("cycles Lib cards by pressing the same first letter again", async () => {
    render(<App />);
    press("n");
    press("l");
    press("2");
    await screen.findByRole("button", { name: "Edit Rust Kick" });
    press("f");
    expect(document.activeElement).toHaveAttribute("aria-label", "Edit Rust Kick");
    press("r", document.activeElement ?? document.body);
    expect(document.activeElement).toHaveAttribute("aria-label", "Edit Rust Kick");
    press("r", document.activeElement ?? document.body);
    expect(document.activeElement).toHaveAttribute("aria-label", "Edit Rust Snare");
    press("r", document.activeElement ?? document.body);
    expect(document.activeElement).toHaveAttribute("aria-label", "Edit Rust Hat");
    press("r", document.activeElement ?? document.body);
    expect(document.activeElement).toHaveAttribute("aria-label", "Edit Rust Kick");
  });

  it("switches between note picker columns with Left and Right", () => {
    render(<App />);
    press("p");
    press("1");
    press("r");
    expect(document.activeElement).toHaveTextContent("C");
    press("ArrowRight", document.activeElement ?? document.body);
    expect(document.activeElement).toHaveTextContent("—");
    press("ArrowRight", document.activeElement ?? document.body);
    expect(document.activeElement).toHaveTextContent("0");
    press("ArrowLeft", document.activeElement ?? document.body);
    expect(document.activeElement).toHaveTextContent("—");
  });

  it("opens the Song add menu from the keyboard", () => {
    render(<App />);
    press("n");
    press("s");
    press("b");
    expect(screen.getByRole("dialog", { name: "Add Beat clip" })).toBeInTheDocument();
    expect(document.activeElement).toHaveAttribute("aria-label", "Choose Beat bar");
    press("Escape", document.activeElement ?? document.body);
    expect(screen.queryByRole("dialog", { name: "Add Beat clip" })).not.toBeInTheDocument();
  });

  it("moves the Mold selection with chop-style frame keys and lists them in help", async () => {
    render(<App />);
    press("n");
    press("l");
    fireEvent.click(await screen.findByRole("button", { name: "Edit Rain Loop" }));
    press("n");
    press("r");
    fireEvent.click(screen.getByRole("tab", { name: /Mold/ }));
    const box = document.querySelector(".wave-box") as HTMLElement;
    vi.spyOn(box, "getBoundingClientRect").mockReturnValue({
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
    fireEvent.pointerDown(box, { clientX: 100, clientY: 50, pointerId: 1 });
    fireEvent.pointerMove(box, { clientX: 300, clientY: 50, pointerId: 1 });
    fireEvent.pointerUp(box, { clientX: 300, clientY: 50, pointerId: 1 });
    expect(screen.getByText(/Selection 0:03.0 – 0:09.0/)).toBeInTheDocument();
    press("]");
    expect(screen.getByText(/Selection 0:03.1 – 0:09.0/)).toBeInTheDocument();
    fireEvent.keyDown(document.body, { key: "}", shiftKey: true });
    expect(screen.getByText(/Selection 0:04.1 – 0:09.0/)).toBeInTheDocument();
    fireEvent.keyDown(document.body, { key: "[", ctrlKey: true });
    expect(screen.getByText(/Selection 0:04.09 – 0:09.0/)).toBeInTheDocument();
    press(",");
    expect(screen.getByText(/Selection 0:04.09 – 0:08.9/)).toBeInTheDocument();
    press("?");
    const dialog = screen.getByRole("dialog", { name: "Keybindings" });
    expect(dialog).toHaveTextContent("Move the Mold selection start left or right by 0.1s");
    expect(dialog).toHaveTextContent("Move the Mold selection end left or right by 0.1s");
  });
});
