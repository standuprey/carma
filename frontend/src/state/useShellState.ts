import { useEffect, useReducer } from "react";
import { createInitialState, reducer, TICK_MS } from "./shellState";

export function useShellState() {
  const [state, dispatch] = useReducer(reducer, undefined, createInitialState);

  useEffect(() => {
    if (!state.playing) return;
    const timer = window.setInterval(() => dispatch({ type: "tick" }), TICK_MS);
    return () => window.clearInterval(timer);
  }, [state.playing]);

  return { state, dispatch };
}
