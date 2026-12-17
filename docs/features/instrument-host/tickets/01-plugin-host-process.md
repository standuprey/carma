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

## Requirement confirmation

Confirmed 2026-12-17 (interview batch):

1. **Host command**: `CARMA_HOST` env var override, defaulting to the daemon's own binary with `synth -c <config>` args — no document schema/whitelist work.
2. **Supervision**: the daemon spawns the host once at start and keeps the child handle; **no auto-respawn** in this ticket — a dead host keeps today's semantics, re-attach on the next host connection.
3. **CLAP fixture in 01**: a minimal in-repo test CLAP plugin (`crates/test-clap`, cdylib, `clack-plugin`) proves the real load→instantiate→process path headless; ticket 03 upgrades it to the tone-equivalence plugin + run sheet.
4. **Load/activation failure**: the host answers `{"session":"err",...}`; that line renders silence; one `error` announce (same path as a dead host); never a silent fallback to the tone.
5. **Plugin selection**: the host instantiates the entry's first descriptor; a per-instrument plugin-id field is a later schema change (out of scope).
6. **Take monitors**: the per-line instrument selection applies to the notes-only take monitor too — `midi_instrument` gains the instrument id for every midi line.

Amended during implementation: a session start that the host refuses (unknown
id, unloadable plugin, activation failure) drops the transport connection
like a dead host — every midi line renders silence and the daemon broadcasts
one `error` naming the failure, then the next host connection re-attaches.
Per-instrument isolation across a single connection was the alternative, but
the dead-host path is the ticket's required semantics and keeps the shared
link state machine unchanged.

Implementation notes (accepted): `clack-host`'s `PluginEntry::load` is an `unsafe fn`; the workspace keeps `#![forbid(unsafe_code)]` and one small documented safe wrapper module in `synth` houses the sole unsafe call with a `// SAFETY:` rationale. The session-window wire follows the pseudocode example `{"window":{...}}` but carries `frames` (the host must block exactly the requested frame count); stateless window requests keep their exact existing shape.

## Out of scope

Stateful semantics (move restart, tails — ticket 03); the in-repo test CLAP plugin (ticket 04); plugin UI; instrument parameter state.

## Done when

- `carma synth` (host) serves a loaded CLAP instrument over the session protocol; a headless scenario renders midi through the host process with the fake surface (the transport-twin test pattern from the midi epic).
- Daemon dead-host scenario: killing the host silences midi lines, announces exactly one `error`, and a reconnect serves again.
- All existing midi tests stay green on the in-process double.
- Scenario titles: host serves a loaded instrument over session mode; stateless window mode still works; dead host silences + one error + re-attach; fake run never touches a host process; existing vkey/note/synth tests pass unchanged.