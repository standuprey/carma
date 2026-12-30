import { act, fireEvent, render, screen, within } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import App from "./App";

afterEach(() => {
  vi.useRealTimers();
  vi.restoreAllMocks();
});

describe("beat-making shell", () => {
  it("renders the shell and reflects library selection in the section", () => {
    render(<App />);
    expect(screen.getByTestId("app-root")).toBeInTheDocument();
    expect(screen.getByRole("img", { name: "Carma" })).toBeInTheDocument();
    expect(screen.getByLabelText("Beats section name")).toHaveValue("Beat A");

    const beatB = screen.getByRole("button", { name: "B Beat B" });
    fireEvent.click(beatB);
    expect(beatB).toHaveAttribute("aria-pressed", "true");
    expect(screen.getByLabelText("Beats section name")).toHaveValue("Beat B");
  });

  it("stops Bar playback when switching to Song", () => {
    render(<App />);
    fireEvent.click(screen.getByRole("button", { name: "Play" }));
    expect(screen.getByRole("button", { name: "Stop" })).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Song" }));
    expect(screen.getByRole("button", { name: "Play" })).toBeInTheDocument();
    expect(screen.getByLabelText("Beat song lane")).toBeInTheDocument();
  });

  it("queues a Song selection while playing and takes over on the next bar", () => {
    vi.useFakeTimers();
    render(<App />);
    fireEvent.click(screen.getByRole("button", { name: "Song" }));
    fireEvent.click(screen.getByRole("button", { name: "Play" }));
    fireEvent.click(screen.getByRole("button", { name: /Beat C/ }));
    expect(screen.getByText("queued")).toBeInTheDocument();

    act(() => {
      vi.advanceTimersByTime(2000);
    });

    const lane = screen.getByLabelText("Beat song lane");
    expect(within(lane).getByText("C x 1")).toBeInTheDocument();
    expect(screen.queryByText("queued")).not.toBeInTheDocument();
  });

  it("starts Song empty and adds repeated clips from the four-bar add button", () => {
    render(<App />);
    fireEvent.click(screen.getByRole("button", { name: "Song" }));
    const lane = screen.getByLabelText("Beat song lane");
    const addButton = within(lane).getByRole("button", { name: "Add to Beat song" });
    expect(addButton).toHaveStyle({ gridColumn: "1 / span 4" });
    expect(within(lane).queryByText(/ x /)).not.toBeInTheDocument();
    expect(screen.getByText("32")).toBeInTheDocument();

    fireEvent.click(addButton);
    fireEvent.change(screen.getByLabelText("Choose Beat bar"), { target: { value: "beat-b" } });
    fireEvent.change(screen.getByLabelText("Repeat bars"), { target: { value: "16" } });
    fireEvent.click(screen.getByRole("button", { name: "Add clip" }));

    expect(within(lane).getByText("B x 16")).toBeInTheDocument();
    const nextAdd = within(lane).getByRole("button", { name: "Add to Beat song" });
    expect(nextAdd).toHaveStyle({ gridColumn: "17 / span 4" });

    fireEvent.click(nextAdd);
    fireEvent.change(screen.getByLabelText("Choose Beat bar"), { target: { value: "beat-a" } });
    fireEvent.change(screen.getByLabelText("Repeat bars"), { target: { value: "16" } });
    fireEvent.click(screen.getByRole("button", { name: "Add clip" }));
    expect(within(lane).getByText("A x 16")).toBeInTheDocument();
    expect(screen.getByText("36")).toBeInTheDocument();
  });

  it("navigates top-strip screens and returns from placeholders to the previous screen", () => {
    render(<App />);
    fireEvent.click(screen.getByRole("button", { name: "Song" }));
    expect(screen.getByLabelText("Beat song lane")).toBeInTheDocument();
    expect(screen.getByLabelText("Pad song lane")).toBeInTheDocument();
    expect(screen.getByLabelText("Bass song lane")).toBeInTheDocument();
    expect(screen.queryByLabelText("Mixer")).not.toBeInTheDocument();
    expect(screen.queryByRole("button", { name: /chain/i })).not.toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "Rec" }));
    expect(screen.getByRole("heading", { name: "Rec" })).toBeInTheDocument();
    expect(screen.queryByLabelText("Transport")).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Lib" }));
    expect(screen.getByRole("tab", { name: /Audio/ })).toBeInTheDocument();
    expect(screen.queryByLabelText("Transport")).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Settings" }));
    expect(screen.getByRole("heading", { name: "Settings" })).toBeInTheDocument();
    expect(screen.queryByLabelText("Transport")).not.toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "Song" }));
    expect(screen.getByLabelText("Beat song lane")).toBeInTheDocument();
    expect(screen.getByLabelText("Transport")).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Bar" }));
    expect(screen.getByLabelText("Beats section name")).toHaveValue("Beat A");
  });
});
