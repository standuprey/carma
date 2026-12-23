import { describe, expect, it } from "vitest";
import { invoke, isDesktop, listen, registerFallback } from "./platform";

describe("platform adapter in a plain browser", () => {
  it("reports that it is not running in the desktop shell", () => {
    expect(isDesktop).toBe(false);
  });

  it("resolves undefined for a command without a browser fallback", async () => {
    await expect(invoke("unregistered-command")).resolves.toBeUndefined();
  });

  it("runs a registered browser fallback handler", async () => {
    registerFallback("sample-command", (args) => ({ echo: args?.value }));
    await expect(invoke("sample-command", { value: 42 })).resolves.toEqual({
      echo: 42,
    });
  });

  it("returns a callable no-op unlisten", async () => {
    const unlisten = await listen("state", () => {});
    expect(() => unlisten()).not.toThrow();
  });
});
