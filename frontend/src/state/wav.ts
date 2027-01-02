import { invoke } from "../platform";
import { registerWavFallback } from "./wavFallback";
import type { WavApplyArgs, WavApplyResult } from "./wavOps";

export * from "./wavOps";

registerWavFallback();

export async function applyWavOps(args: WavApplyArgs): Promise<WavApplyResult> {
  const result = await invoke<WavApplyResult>("wav_apply", args as unknown as Record<string, unknown>);
  if (!result) throw new Error("op[0]: wav apply is unavailable");
  return result;
}
