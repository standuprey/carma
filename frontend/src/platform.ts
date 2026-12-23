export type Unlisten = () => void;

type InvokeHandler = (args?: Record<string, unknown>) => unknown | Promise<unknown>;

const fallbackHandlers = new Map<string, InvokeHandler>();

function hasTauriRuntime(): boolean {
  return typeof window !== "undefined" && "__TAURI_INTERNALS__" in window;
}

export const isDesktop = hasTauriRuntime();

export function registerFallback(command: string, handler: InvokeHandler): void {
  fallbackHandlers.set(command, handler);
}

export async function invoke<T = unknown>(
  command: string,
  args?: Record<string, unknown>,
): Promise<T | undefined> {
  if (isDesktop) {
    const { invoke: tauriInvoke } = await import("@tauri-apps/api/core");
    return (await tauriInvoke<T>(command, args)) as T;
  }
  const handler = fallbackHandlers.get(command);
  if (!handler) {
    return undefined;
  }
  return (await handler(args)) as T;
}

export async function listen<T = unknown>(
  event: string,
  handler: (event: { payload: T }) => void,
): Promise<Unlisten> {
  if (isDesktop) {
    const { listen: tauriListen } = await import("@tauri-apps/api/event");
    return tauriListen<T>(event, handler);
  }
  void event;
  void handler;
  return () => {};
}
