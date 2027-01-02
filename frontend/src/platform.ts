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

export interface CarmaOptions {
  project?: boolean;
}

export async function runCarma<T = unknown>(
  args: string[],
  options: CarmaOptions = {},
): Promise<T> {
  const result = await invoke<T & { __carma_error?: string }>("carma_cli", {
    args,
    project: Boolean(options.project),
  });
  if (result === undefined) {
    throw new Error("carma bridge is unavailable");
  }
  return result as T;
}

export async function libraryMediaPath(kind: "audios" | "sounds", file: string): Promise<string> {
  const result = await invoke<string>("library_media_path", { kind, file });
  if (result === undefined) {
    throw new Error("library bridge is unavailable");
  }
  return result;
}

export async function daemonRequest<T = unknown>(
  request: Record<string, unknown>,
  project?: string,
): Promise<T> {
  const result = await invoke<T>("daemon_request", { project, request });
  if (result === undefined) {
    throw new Error("daemon bridge is unavailable");
  }
  return result;
}

export async function daemonSubscribe(
  events: string[],
  project?: string,
): Promise<void> {
  await invoke("daemon_subscribe", { project, events });
}

export function selectedFilePath(file: File): string {
  const candidate = (file as File & { path?: string }).path;
  return candidate && candidate.length > 0 ? candidate : file.name;
}
