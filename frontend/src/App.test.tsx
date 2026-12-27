import { act, fireEvent, render, screen, within } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import App from "./App";

function setNarrow(matches: boolean) {
  Object.defineProperty(window, "matchMedia", {
    writable: true,
    configurable: true,
    value: vi.fn().mockReturnValue({
      matches,
      addEventListener: vi.fn(),
      removeEventListener: vi.fn(),
    }),
  });
}

afterEach(() => {
  vi.useRealTimers();
  vi.restoreAllMocks();
});

describe("beat-making shell", () => {
  it("renders the shell and reflects library selection in the editor", () => {
    render(<App />);
    expect(screen.getByTestId("app-root")).toBeInTheDocument();
    expect(screen.getByRole("img", { name: "Carma" })).toBeInTheDocument();
    expect(screen.getByLabelText("Beat editor A groove")).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: /B half-time/ }));
    expect(screen.getByRole("button", { name: /B half-time/ })).toHaveAttribute("aria-pressed", "true");
    expect(screen.getByLabelText("Beat editor B half-time")).toBeInTheDocument();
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
    fireEvent.click(screen.getByRole("button", { name: /C fill/ }));
    expect(screen.getByText("queued")).toBeInTheDocument();

    act(() => {
      vi.advanceTimersByTime(2000);
    });

    const lane = screen.getByLabelText("Beat song lane");
    expect(within(lane).getAllByText("C")).toHaveLength(2);
    expect(screen.queryByText("queued")).not.toBeInTheDocument();
  });

  it("opens Add beat, filters entries, returns with Back and creates an in-memory beat", () => {
    render(<App />);
    fireEvent.click(screen.getByRole("button", { name: "Add beat" }));
    expect(screen.getByRole("heading", { name: "Add beat" })).toBeInTheDocument();

    fireEvent.change(screen.getByLabelText("Search beat library"), { target: { value: "rain" } });
    expect(screen.getAllByText("Rain outside").length).toBeGreaterThan(0);
    expect(screen.queryByText("Dub kick loop")).not.toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "Back" }));
    expect(screen.queryByRole("heading", { name: "Add beat" })).not.toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "Add beat" }));
    fireEvent.click(screen.getByRole("button", { name: "Create beat" }));
    expect(screen.getByLabelText("Beat editor D New beat")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: /D New beat/ })).toHaveAttribute("aria-pressed", "true");
  });

  it("filters and creates a pad in the Add pad view", () => {
    render(<App />);
    fireEvent.click(screen.getByRole("button", { name: "Add pad" }));
    fireEvent.click(screen.getByRole("button", { name: "long" }));
    expect(screen.getByText("Drone")).toBeInTheDocument();
    expect(screen.queryByText("Am to F")).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Create pad" }));
    expect(screen.getByLabelText("Pad editor D New pad")).toBeInTheDocument();
  });

  it("adds a bass take named after the picked file", () => {
    render(<App />);
    const input = screen.getByLabelText("Add bass file");
    const file = new File(["audio"], "practice-bass.wav", { type: "audio/wav" });
    fireEvent.change(input, { target: { files: [file] } });
    expect(screen.getByRole("button", { name: /T4 practice-bass.wav/ })).toHaveAttribute("aria-pressed", "true");
    expect(screen.getByLabelText("Bass editor T4 practice-bass.wav")).toBeInTheDocument();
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
    fireEvent.click(screen.getByRole("button", { name: "Lib" }));
    expect(screen.getByRole("heading", { name: "Lib" })).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Settings" }));
    expect(screen.getByRole("heading", { name: "Settings" })).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "Song" }));
    expect(screen.getByLabelText("Beat song lane")).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Bar" }));
    expect(screen.getByLabelText("Beat editor A groove")).toBeInTheDocument();
  });

  it("starts with libraries collapsed on narrow screens", () => {
    setNarrow(true);
    render(<App />);
    const collapse = screen.getByRole("button", { name: "Expand beat library" });
    expect(collapse).toHaveAttribute("aria-expanded", "false");
    expect(screen.queryByRole("button", { name: /A groove/ })).not.toBeInTheDocument();

    fireEvent.click(collapse);
    expect(screen.getByRole("button", { name: /A groove/ })).toBeInTheDocument();
  });
});
