import { fireEvent, render, screen, within } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import App from "../App";

describe("Bar rows", () => {
  it("renders the three sections with their libraries and note rows", () => {
    render(<App />);
    expect(screen.getByLabelText("Beats section")).toBeInTheDocument();
    expect(screen.getByLabelText("Pads section")).toBeInTheDocument();
    expect(screen.getByLabelText("Bass section")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "A Beat A" })).toHaveAttribute("aria-pressed", "true");
    expect(screen.getByRole("button", { name: "A Pad A" })).toHaveAttribute("aria-pressed", "true");
    expect(screen.getByRole("button", { name: "A Take 1" })).toHaveAttribute("aria-pressed", "true");
    expect(screen.getByLabelText("Kick step 1")).toBeChecked();
    expect(screen.getByLabelText("Pad note C4")).toBeInTheDocument();
  });

  it("adds a note row after another and removes a library item", () => {
    render(<App />);
    const padSection = screen.getByLabelText("Pads section");
    fireEvent.click(within(padSection).getByRole("button", { name: "Add row after C" }));
    expect(within(padSection).getByRole("button", { name: "Pad note C#4" })).toBeInTheDocument();

    const beatSection = screen.getByLabelText("Beats section");
    fireEvent.click(within(beatSection).getByRole("button", { name: "Delete Beat B" }));
    expect(within(beatSection).queryByRole("button", { name: /Beat B/ })).not.toBeInTheDocument();
  });

  it("updates mute, gain and a single row's kit in memory", () => {
    render(<App />);
    const mute = screen.getByRole("button", { name: "Mute beat" });
    fireEvent.click(mute);
    expect(mute).toHaveAttribute("aria-pressed", "true");

    const gain = screen.getByLabelText("beat gain");
    fireEvent.change(gain, { target: { value: "3" } });
    expect(gain).toHaveValue("3");

    const hatKit = screen.getByRole("button", { name: "Hat kit Rust Kit" });
    fireEvent.click(hatKit);
    const hatOptions = screen.getByRole("group", { name: "Hat kit options" });
    fireEvent.click(within(hatOptions).getByRole("button", { name: /Glass Kit/ }));
    expect(screen.getByRole("button", { name: "Hat kit Glass Kit" })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Kick kit Rust Kit" })).toBeInTheDocument();
  });

  it("offers CLAP fixtures on pad note kits and selects notes, chords and octaves", () => {
    render(<App />);
    fireEvent.click(screen.getByRole("button", { name: "Pad note C4" }));
    const padOptions = screen.getByRole("group", { name: "Pad note C4 options" });
    fireEvent.click(within(padOptions).getByRole("button", { name: "C#" }));
    fireEvent.click(within(screen.getByRole("group", { name: "Pad note C#4 options" })).getByRole("button", { name: "min" }));
    expect(screen.getByRole("button", { name: "Pad note C#min4" })).toBeInTheDocument();
    fireEvent.click(within(screen.getByRole("group", { name: "Pad note C#min4 options" })).getByRole("button", { name: "5" }));
    expect(screen.getByRole("button", { name: "Pad note C#min5" })).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "D kit Moss Kit" }));
    const dKitOptions = screen.getByRole("group", { name: "D kit options" });
    fireEvent.click(within(dKitOptions).getByRole("button", { name: /Test Counter/ }));
    expect(screen.getByRole("button", { name: "D kit Test Counter" })).toBeInTheDocument();
  });

  it("double-clicking a bass take opens Rec with that take selected", () => {
    render(<App />);
    fireEvent.doubleClick(screen.getByRole("button", { name: "B Take 2" }));
    expect(screen.getByRole("heading", { name: "Rec" })).toBeInTheDocument();
    expect(screen.getByText(/Selected take: Take 2/)).toBeInTheDocument();
  });
});
