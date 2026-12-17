---
id: "01"
title: "Plugin host process and session protocol"
kind: AFK
blocked_by: []
touches: [synth, audio-io, daemon, protocol]
verify: cli
unsafe_with: []
---

## Outcome

`carma synth` becomes the plugin host: it serves the builtin tone voice *and* loaded CLAP instruments over the extended midi seam, and the daemon keeps it. A dead or missing host keeps today's semantics — midi lines silent, one `error` announce, re-attach on the next connection. Fake runs and every existing test keep the in-process double.

## Scope

- Host process: `carma synth` loads CLAP instruments per the spike's findings (`clack`); the tone voice stays as the builtin, unmodified.
- Protocol: the midi socket gains a session mode beside the stateless window request — notes streamed in ascending order, per-window audio returned, instrument selected per line (JSONL kept unless the spike found a real problem).
- Daemon: spawns/keeps the host from a configured command, binds the `MidiLink` seam, preserves the dead-host announce/re-attach behavior.
- The `midi_instrument` seam (in-process double for fake, transport twin over the link for real runs) keeps its shape; the transport twin grows the session calls.

## Example

```text
# wire, pseudocode — JSONL over the midi socket
> {"session":"start","instrument":"ivory","sample_rate":48000}
< {"session":"ok"}
> {"window":{"position":0,"notes":[{"pitch":60,"velocity":90,"start":0,"gate":4800}]}}
< {"audio":[ ... ]}
# host dies mid-session:
engine midi lines -> silence; daemon broadcasts one "error"; next host connect re-attaches
```

## Out of scope

Stateful semantics (move restart, tails — ticket 03); the in-repo test CLAP plugin (ticket 04); plugin UI; instrument parameter state.

## Done when

- `carma synth` (host) serves a loaded CLAP instrument over the session protocol; a headless scenario renders midi through the host process with the fake surface (the transport-twin test pattern from the midi epic).
- Daemon dead-host scenario: killing the host silences midi lines, announces exactly one `error`, and a reconnect serves again.
- All existing midi tests stay green on the in-process double.
- Scenario titles: host serves a loaded instrument over session mode; stateless window mode still works; dead host silences + one error + re-attach; fake run never touches a host process; existing vkey/note/synth tests pass unchanged.