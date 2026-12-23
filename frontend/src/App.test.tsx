import { render, screen } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import App from "./App";

describe("app root", () => {
  it("renders the mount placeholder", () => {
    render(<App />);
    expect(screen.getByTestId("app-root")).toBeInTheDocument();
    expect(screen.getByRole("img", { name: "Carma" })).toBeInTheDocument();
    expect(screen.getByText("carma")).toBeInTheDocument();
  });
});
