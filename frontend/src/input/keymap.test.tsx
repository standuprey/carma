import { fireEvent, render, screen } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import App from "../App";

function press(key: string, target: Element = document.body) {
  fireEvent.keyDown(target, { key });
}

describe("keyboard keymaps", () => {
  it("shows the keybindings help with ? and closes it with Escape", () => {
    render(<App />);
    press("?");
    expect(screen.getByRole("dialog", { name: "Keybindings" })).toBeInTheDocument();
    expect(screen.getByText("Toggle step n in the active row (e.g. s 4 t, s 1 2 t)")).toBeInTheDocument();
    press("Escape");
    expect(screen.queryByRole("dialog", { name: "Keybindings" })).not.toBeInTheDocument();
  });

  it("navigates screens with n-prefixed sequences", () => {
    render(<App />);
    press("n");
    expect(screen.getByLabelText("Pending keys")).toHaveTextContent("n");
    press("s");
    expect(screen.getByLabelText("Beat song lane")).toBeInTheDocument();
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
    for (const key of ["n", "b", "b", "1", "s", "4", "t"]) press(key);
    expect(screen.getByLabelText("Kick step 4")).toBeChecked();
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

  it("cycles Lib cards by pressing the same first letter again", () => {
    render(<App />);
    press("n");
    press("l");
    press("f");
    expect(document.activeElement).toHaveAttribute("aria-label", "Edit Take 1");
    press("t", document.activeElement ?? document.body);
    expect(document.activeElement).toHaveAttribute("aria-label", "Edit Take 1");
    press("t", document.activeElement ?? document.body);
    expect(document.activeElement).toHaveAttribute("aria-label", "Edit Take 2");
    press("t", document.activeElement ?? document.body);
    expect(document.activeElement).toHaveAttribute("aria-label", "Edit Take 3");
    press("t", document.activeElement ?? document.body);
    expect(document.activeElement).toHaveAttribute("aria-label", "Edit Take 1");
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
});
