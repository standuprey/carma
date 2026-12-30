import { useEffect, useRef, type HTMLAttributes } from "react";
import { isTypingTarget } from "./keymap";

const ITEM_SELECTOR = "[data-list-item]";

export function useRovingList<T extends HTMLElement>(verticalOnly = false) {
  const ref = useRef<T>(null);
  const repeat = useRef<{ letter: string; index: number }>({ letter: "", index: -1 });

  useEffect(() => {
    const element = ref.current;
    if (!element) return;

    const focusItem = (items: HTMLElement[], index: number) => {
      const item = items[(index + items.length) % items.length];
      item?.focus();
      return (index + items.length) % items.length;
    };

    const onKeyDown = (event: KeyboardEvent) => {
      if (event.defaultPrevented || event.ctrlKey || event.metaKey || event.altKey) return;
      const items = Array.from(element.querySelectorAll<HTMLElement>(ITEM_SELECTOR));
      if (items.length === 0) return;
      const active = document.activeElement as HTMLElement | null;
      const current = active ? items.findIndex((item) => item === active || item.contains(active)) : -1;
      if (current < 0) return;

      if (event.key === "ArrowDown" || event.key === "ArrowRight") {
        if (verticalOnly && event.key === "ArrowRight") return;
        event.preventDefault();
        event.stopPropagation();
        repeat.current = { letter: "", index: -1 };
        focusItem(items, current + 1);
        return;
      }
      if (event.key === "ArrowUp" || event.key === "ArrowLeft") {
        if (verticalOnly && event.key === "ArrowLeft") return;
        event.preventDefault();
        event.stopPropagation();
        repeat.current = { letter: "", index: -1 };
        focusItem(items, current - 1);
        return;
      }
      if (event.key === "Enter") {
        if (active instanceof HTMLInputElement && active.type === "checkbox") {
          event.preventDefault();
          event.stopPropagation();
          active.click();
          return;
        }
        if (active instanceof HTMLButtonElement || active instanceof HTMLAnchorElement) {
          event.preventDefault();
          event.stopPropagation();
          active.click();
          return;
        }
      }
      if (event.key.length !== 1) return;
      if (isTypingTarget(active) && !(active instanceof HTMLInputElement && active.type === "checkbox")) return;
      const letter = event.key.toLowerCase();
      if (!/[a-z0-9]/.test(letter)) return;

      const names = items.map((item) =>
        (item.dataset.listName || item.textContent || "").trim().toLowerCase(),
      );
      let start = 0;
      if (repeat.current.letter === letter && current >= 0) {
        start = (current + 1) % items.length;
      }
      let found = -1;
      for (let offset = 0; offset < items.length; offset += 1) {
        const index = (start + offset) % items.length;
        if (names[index].startsWith(letter)) {
          found = index;
          break;
        }
      }
      if (found >= 0) {
        event.preventDefault();
        event.stopPropagation();
        focusItem(items, found);
        repeat.current = { letter, index: found };
      }
    };

    element.addEventListener("keydown", onKeyDown);
    return () => element.removeEventListener("keydown", onKeyDown);
  }, []);

  return ref;
}

interface RovingListProps extends HTMLAttributes<HTMLElement> {
  as?: "div" | "section" | "nav" | "ul";
  verticalOnly?: boolean;
}

export default function RovingList({ as = "div", verticalOnly = false, ...props }: RovingListProps) {
  const ref = useRovingList<HTMLElement>(verticalOnly);
  const Tag = as;
  return <Tag ref={ref as never} {...props} />;
}
