import { useEffect, useReducer } from "react";
import { createInitialState, reducer, TICK_MS } from "./shellState";
import { loadLibrary } from "./library";

export function useShellState() {
  const [state, dispatch] = useReducer(reducer, undefined, createInitialState);

  useEffect(() => {
    if (!state.playing) return;
    const timer = window.setInterval(() => dispatch({ type: "tick" }), TICK_MS);
    return () => window.clearInterval(timer);
  }, [state.playing]);

  useEffect(() => {
    let alive = true;
    void loadLibrary()
      .then((library) => {
        if (alive) dispatch({ type: "setLibrary", library });
      })
      .catch(() => {});
    return () => {
      alive = false;
    };
  }, []);

  return { state, dispatch };
}
