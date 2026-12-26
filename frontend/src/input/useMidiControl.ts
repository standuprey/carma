import { useEffect, useRef } from "react";
import { listen, type Unlisten } from "../platform";
import type { Command } from "./commands";
import {
  commandForMidiMessage,
  DEFAULT_MIDI_PROFILE,
  type MidiControlMessage,
} from "./midiProfile";

export function useMidiControl(onCommand: (command: Command) => void): void {
  const handler = useRef(onCommand);
  handler.current = onCommand;

  useEffect(() => {
    let unlisten: Unlisten | undefined;
    let cancelled = false;
    void listen<MidiControlMessage>("midi-control", (event) => {
      const command = commandForMidiMessage(event.payload, DEFAULT_MIDI_PROFILE);
      if (command) handler.current(command);
    }).then((stop) => {
      if (cancelled) stop();
      else unlisten = stop;
    });
    return () => {
      cancelled = true;
      unlisten?.();
    };
  }, []);
}
