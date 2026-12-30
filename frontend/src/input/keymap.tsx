import { createContext, useContext, useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { KEYBINDING_GROUPS } from "./keybindings";
import "./keymap.css";

export interface KeyBinding {
  keys: string[];
  run: () => void;
}

interface KeymapContextValue {
  update: (id: symbol, bindings: KeyBinding[]) => void;
  remove: (id: symbol) => void;
  setHint: (hint: string | null) => void;
}

const KeymapContext = createContext<KeymapContextValue | null>(null);

function isEditableTarget(target: EventTarget | null): boolean {
  if (!(target instanceof HTMLElement)) return false;
  if (target.isContentEditable) return true;
  return ["INPUT", "TEXTAREA", "SELECT"].includes(target.tagName);
}

function isInteractiveTarget(target: EventTarget | null): boolean {
  if (!(target instanceof HTMLElement)) return false;
  return isEditableTarget(target) || target.closest("button, a") !== null;
}

function normalizeKey(event: KeyboardEvent): string | null {
  if (event.key === " ") return "space";
  if (event.key === "Escape") return "escape";
  if (event.key === "Enter") return "enter";
  if (event.key === "Tab") return "tab";
  if (event.key.startsWith("Arrow")) return event.key.toLowerCase();
  if (event.key.length === 1) return event.key.toLowerCase();
  return null;
}

export function KeymapProvider({ children }: { children: ReactNode }) {
  const registry = useRef(new Map<symbol, KeyBinding[]>());
  const pendingRef = useRef<string[]>([]);
  const pendingTimer = useRef<ReturnType<typeof setTimeout> | null>(null);
  const [pending, setPending] = useState<string[]>([]);
  const [hint, setHint] = useState<string | null>(null);
  const [helpOpen, setHelpOpen] = useState(false);
  const helpRef = useRef(helpOpen);
  helpRef.current = helpOpen;

  const contextValue = useMemo<KeymapContextValue>(
    () => ({
      update: (id, bindings) => registry.current.set(id, bindings),
      remove: (id) => registry.current.delete(id),
      setHint,
    }),
    [],
  );

  useEffect(() => {
    const updatePending = (keys: string[]) => {
      pendingRef.current = keys;
      setPending(keys);
      if (pendingTimer.current) {
        clearTimeout(pendingTimer.current);
        pendingTimer.current = null;
      }
      if (keys.length > 0) {
        pendingTimer.current = setTimeout(() => {
          pendingRef.current = [];
          setPending([]);
          pendingTimer.current = null;
        }, 5000);
      }
    };

    const onKeyDown = (event: KeyboardEvent) => {
      if (event.defaultPrevented || event.ctrlKey || event.metaKey || event.altKey) return;
      const key = normalizeKey(event);
      if (!key) return;
      const editable = isEditableTarget(event.target);
      const interactive = isInteractiveTarget(event.target);

      if (helpRef.current) {
        if (key === "escape" || key === "?") {
          event.preventDefault();
          setHelpOpen(false);
        }
        return;
      }

      if (key === "?" && !editable) {
        event.preventDefault();
        updatePending([]);
        setHelpOpen(true);
        return;
      }

      if (key === "escape" && pendingRef.current.length > 0) {
        event.preventDefault();
        updatePending([]);
        return;
      }

      if (editable && key !== "escape") return;
      if (key === "space" && interactive) return;

      const candidate = [...pendingRef.current, key];
      const bindings = [...registry.current.values()].flat();
      const matches = bindings.filter(
        (binding) =>
          binding.keys.length >= candidate.length &&
          candidate.every((pressed, index) => binding.keys[index] === pressed),
      );

      if (matches.length === 0) {
        if (pendingRef.current.length > 0) {
          event.preventDefault();
          updatePending([]);
        } else if (key === "escape" && editable && event.target instanceof HTMLElement) {
          event.target.blur();
        }
        return;
      }

      const exact = matches.filter((binding) => binding.keys.length === candidate.length);
      const hasLonger = matches.some((binding) => binding.keys.length > candidate.length);

      if (exact.length > 0 && !hasLonger) {
        event.preventDefault();
        updatePending([]);
        exact.forEach((binding) => binding.run());
        return;
      }

      event.preventDefault();
      updatePending(candidate);
    };

    window.addEventListener("keydown", onKeyDown);
    return () => {
      window.removeEventListener("keydown", onKeyDown);
      if (pendingTimer.current) clearTimeout(pendingTimer.current);
    };
  }, []);

  const pendingText = hint ?? (pending.length > 0 ? `${pending.join(" ")} · Esc cancels` : null);

  return (
    <KeymapContext.Provider value={contextValue}>
      {children}
      {pendingText && (
        <div className="keymap-pending" role="status" aria-label="Pending keys">
          {pendingText}
        </div>
      )}
      {helpOpen && (
        <div className="keymap-overlay" role="dialog" aria-modal="true" aria-label="Keybindings">
          <div className="keymap-modal">
            <header className="keymap-head">
              <h2>Keybindings</h2>
              <span>Press ? or Esc to close</span>
            </header>
            <div className="keymap-groups">
              {KEYBINDING_GROUPS.map((group) => (
                <section key={group.title} className="keymap-group" aria-label={group.title}>
                  <h3>{group.title}</h3>
                  <dl>
                    {group.entries.map((entry) => (
                      <div className="keymap-entry" key={`${group.title}-${entry.keys}`}>
                        <dt>{entry.keys.split(" ").map((key) => <kbd key={key}>{key}</kbd>)}</dt>
                        <dd>{entry.description}</dd>
                      </div>
                    ))}
                  </dl>
                </section>
              ))}
            </div>
          </div>
        </div>
      )}
    </KeymapContext.Provider>
  );
}

export function useKeymapHint(hint: string | null): void {
  const context = useContext(KeymapContext);
  useEffect(() => {
    if (!context) return;
    context.setHint(hint);
    return () => context.setHint(null);
  }, [context, hint]);
}

export function useKeymap(bindings: KeyBinding[]): void {
  const context = useContext(KeymapContext);
  const idRef = useRef<symbol | null>(null);
  if (!idRef.current) idRef.current = Symbol();
  const bindingsRef = useRef(bindings);
  bindingsRef.current = bindings;

  useEffect(() => {
    if (!context) return;
    context.update(idRef.current!, bindingsRef.current);
  });

  useEffect(() => {
    if (!context) return;
    const id = idRef.current!;
    return () => context.remove(id);
  }, [context]);
}

export function isTypingTarget(target: EventTarget | null): boolean {
  return isEditableTarget(target);
}
