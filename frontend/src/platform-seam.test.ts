import { readdirSync, readFileSync } from "node:fs";
import { join, relative, resolve, sep } from "node:path";
import { describe, expect, it } from "vitest";

const srcRoot = resolve(process.cwd(), "src");
const tauriImport = /(?:from\s+|import\s*\(\s*)["']@tauri-apps\//;

function sourceFiles(dir: string): string[] {
  return readdirSync(dir, { withFileTypes: true }).flatMap((entry) => {
    const path = join(dir, entry.name);
    if (entry.isDirectory()) return sourceFiles(path);
    if (!/\.(?:ts|tsx)$/.test(entry.name)) return [];
    if (/\.test\.(?:ts|tsx)$/.test(entry.name)) return [];
    return [path];
  });
}

describe("platform seam", () => {
  it("imports Tauri APIs only from platform.ts", () => {
    const offenders = sourceFiles(srcRoot)
      .filter((file) => relative(srcRoot, file).split(sep).join("/") !== "platform.ts")
      .filter((file) => tauriImport.test(readFileSync(file, "utf8")))
      .map((file) => relative(srcRoot, file).split(sep).join("/"));

    expect(offenders).toEqual([]);
  });
});
