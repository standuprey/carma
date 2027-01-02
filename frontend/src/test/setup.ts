import "@testing-library/jest-dom/vitest";
import { afterEach, beforeEach } from "vitest";
import { seedLibraryFallback } from "./seedCatalog";
import { cleanup } from "@testing-library/react";

beforeEach(() => {
  seedLibraryFallback();
});

afterEach(() => {
  cleanup();
});

if (typeof window !== "undefined" && !window.PointerEvent) {
  window.PointerEvent = MouseEvent as unknown as typeof PointerEvent;
}
