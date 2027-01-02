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

  it("updates mute, gain and a single row's kit in memory", async () => {
    render(<App />);
    await screen.findByRole("button", { name: "Hat kit Rust Kit" });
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

  it("offers CLAP fixtures on pad note kits and selects notes, chords and octaves", async () => {
    render(<App />);
    await screen.findByRole("button", { name: "Hat kit Rust Kit" });
    fireEvent.click(screen.getByRole("button", { name: "Pad note C4" }));
    const padOptions = screen.getByRole("group", { name: "Pad note C4 options" });
    fireEvent.click(within(padOptions).getByRole("button", { name: "C#" }));
    fireEvent.click(within(screen.getByRole("group", { name: "Pad note C#4 options" })).getByRole("button", { name: "min" }));
    expect(screen.getByRole("button", { name: "Pad note C#min4" })).toBeInTheDocument();
    fireEvent.click(within(screen.getByRole("group", { name: "Pad note C#min4 options" })).getByRole("button", { name: "5" }));
    expect(screen.getByRole("button", { name: "Pad note C#min5" })).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "D kit Ember Pad" }));
    const dKitOptions = screen.getByRole("group", { name: "D kit options" });
    expect(within(dKitOptions).getByRole("button", { name: /Moss Pad/ })).toBeInTheDocument();
    expect(within(dKitOptions).getByRole("button", { name: /Ember Pad/ })).toBeInTheDocument();
    expect(within(dKitOptions).getByRole("button", { name: /Night Pad/ })).toBeInTheDocument();
    expect(within(dKitOptions).getByRole("button", { name: /Dust Pad/ })).toBeInTheDocument();
    expect(within(dKitOptions).queryByRole("button", { name: /Moss Kit/ })).not.toBeInTheDocument();
    fireEvent.click(within(dKitOptions).getByRole("button", { name: /Test Counter/ }));
    expect(screen.getByRole("button", { name: "D kit Test Counter" })).toBeInTheDocument();
  });

  it("closes the instrument popover after selecting an instrument", () => {
    render(<App />);
    fireEvent.click(screen.getByRole("button", { name: "Beat instrument Kick" }));
    const options = screen.getByRole("group", { name: "Beat instrument Kick options" });
    fireEvent.click(within(options).getByRole("button", { name: "Snare" }));
    expect(screen.queryByRole("group", { name: "Beat instrument Kick options" })).not.toBeInTheDocument();
    expect(screen.getAllByRole("button", { name: "Beat instrument Snare" })).toHaveLength(2);
  });

  it("silences and removes beat instrument rows from the popover", () => {
    render(<App />);
    fireEvent.click(screen.getByRole("button", { name: "Beat instrument Kick" }));
    fireEvent.click(
      within(screen.getByRole("group", { name: "Beat instrument Kick options" })).getByRole("button", {
        name: "Silence",
      }),
    );
    expect(screen.queryByRole("group", { name: "Beat instrument Kick options" })).not.toBeInTheDocument();
    expect(screen.getByLabelText("Kick step 1").closest('[role="row"]')).toHaveAttribute("data-muted", "true");

    fireEvent.click(screen.getByRole("button", { name: "Beat instrument Kick" }));
    fireEvent.click(
      within(screen.getByRole("group", { name: "Beat instrument Kick options" })).getByRole("button", {
        name: "Unsilence",
      }),
    );
    expect(screen.getByLabelText("Kick step 1").closest('[role="row"]')).toHaveAttribute("data-muted", "false");

    fireEvent.click(screen.getByRole("button", { name: "Beat instrument Kick" }));
    fireEvent.click(
      within(screen.getByRole("group", { name: "Beat instrument Kick options" })).getByRole("button", {
        name: "Silence",
      }),
    );
    expect(screen.getByLabelText("Kick step 1").closest('[role="row"]')).toHaveAttribute("data-muted", "true");
    fireEvent.click(screen.getByRole("button", { name: "Beat instrument Kick" }));
    fireEvent.click(
      within(screen.getByRole("group", { name: "Beat instrument Kick options" })).getByRole("button", {
        name: "Kick",
      }),
    );
    expect(screen.getByLabelText("Kick step 1").closest('[role="row"]')).toHaveAttribute("data-muted", "false");

    fireEvent.click(screen.getByRole("button", { name: "Beat instrument Kick" }));
    fireEvent.click(
      within(screen.getByRole("group", { name: "Beat instrument Kick options" })).getByRole("button", {
        name: "Remove",
      }),
    );
    let dialog = screen.getByRole("dialog", { name: "Remove Kick?" });
    fireEvent.click(within(dialog).getByRole("button", { name: "Cancel" }));
    expect(screen.getByRole("button", { name: "Beat instrument Kick" })).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "Beat instrument Kick" }));
    fireEvent.click(
      within(screen.getByRole("group", { name: "Beat instrument Kick options" })).getByRole("button", {
        name: "Remove",
      }),
    );
    dialog = screen.getByRole("dialog", { name: "Remove Kick?" });
    fireEvent.click(within(dialog).getByRole("button", { name: "Remove" }));
    expect(screen.queryByRole("button", { name: "Beat instrument Kick" })).not.toBeInTheDocument();
  });

  it("silences and removes pad rows from the popover", () => {
    render(<App />);
    fireEvent.click(screen.getByRole("button", { name: "Pad note C4" }));
    fireEvent.click(
      within(screen.getByRole("group", { name: "Pad note C4 options" })).getByRole("button", {
        name: "Silence",
      }),
    );
    expect(screen.queryByRole("group", { name: "Pad note C4 options" })).not.toBeInTheDocument();
    expect(screen.getByLabelText("C step 1").closest('[role="row"]')).toHaveAttribute("data-muted", "true");

    fireEvent.click(screen.getByRole("button", { name: "Pad note C4" }));
    expect(
      within(screen.getByRole("group", { name: "Pad note C4 options" })).getByRole("button", {
        name: "Unsilence",
      }),
    ).toBeInTheDocument();
    fireEvent.click(
      within(screen.getByRole("group", { name: "Pad note C4 options" })).getByRole("button", {
        name: "Unsilence",
      }),
    );
    expect(screen.getByLabelText("C step 1").closest('[role="row"]')).toHaveAttribute("data-muted", "false");

    fireEvent.click(screen.getByRole("button", { name: "Pad note C4" }));
    fireEvent.click(
      within(screen.getByRole("group", { name: "Pad note C4 options" })).getByRole("button", {
        name: "Remove",
      }),
    );
    let dialog = screen.getByRole("dialog", { name: "Remove C4?" });
    fireEvent.click(within(dialog).getByRole("button", { name: "Cancel" }));
    expect(screen.getByRole("button", { name: "Pad note C4" })).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "Pad note C4" }));
    fireEvent.click(
      within(screen.getByRole("group", { name: "Pad note C4 options" })).getByRole("button", {
        name: "Remove",
      }),
    );
    dialog = screen.getByRole("dialog", { name: "Remove C4?" });
    fireEvent.click(within(dialog).getByRole("button", { name: "Remove" }));
    expect(screen.queryByRole("button", { name: "Pad note C4" })).not.toBeInTheDocument();
  });

  it("closes an open picker when clicking outside it", () => {
    render(<App />);
    fireEvent.click(screen.getByRole("button", { name: "Pad note C4" }));
    expect(screen.getByRole("group", { name: "Pad note C4 options" })).toBeInTheDocument();
    fireEvent.mouseDown(screen.getByLabelText("Pads section"));
    expect(screen.queryByRole("group", { name: "Pad note C4 options" })).not.toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "Hat kit Rust Kit" }));
    expect(screen.getByRole("group", { name: "Hat kit options" })).toBeInTheDocument();
    fireEvent.mouseDown(document.body);
    expect(screen.queryByRole("group", { name: "Hat kit options" })).not.toBeInTheDocument();
  });

  it("keeps unsaved edits and section controls across screen navigation", () => {
    render(<App />);
    const step = screen.getByLabelText("Kick step 2");
    expect(step).not.toBeChecked();
    fireEvent.click(step);
    const mute = screen.getByRole("button", { name: "Mute beat" });
    fireEvent.click(mute);

    fireEvent.click(screen.getByRole("button", { name: "Song" }));
    fireEvent.click(screen.getByRole("button", { name: "Bar" }));
    expect(screen.getByLabelText("Kick step 2")).toBeChecked();
    expect(screen.getByRole("button", { name: "Mute beat" })).toHaveAttribute("aria-pressed", "true");
  });

  it("keeps bass takes in Bar when double-clicked", () => {
    render(<App />);
    fireEvent.doubleClick(screen.getByRole("button", { name: "B Take 2" }));
    expect(screen.queryByRole("heading", { name: "Rec" })).not.toBeInTheDocument();
    expect(screen.getByLabelText("Bass section")).toBeInTheDocument();
  });
});
