import { invoke } from "../platform";
import { registerWavFallback } from "./wavFallback";
import type { WavApplyArgs, WavApplyResult, WavFileInfo } from "./wavOps";

export * from "./wavOps";

registerWavFallback();

export async function applyWavOps(args: WavApplyArgs): Promise<WavApplyResult> {
  const result = await invoke<WavApplyResult>("wav_apply", {
    request: args as unknown as Record<string, unknown>,
  });
  if (!result) throw new Error("op[0]: wav apply is unavailable");
  return result;
}

export async function getWavInfo(path: string): Promise<WavFileInfo> {
  const result = await invoke<WavFileInfo>("wav_info", { path });
  if (!result) throw new Error(`wav info is unavailable for ${path}`);
  return result;
}
