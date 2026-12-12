---
id: "01"
title: Notify the daemon from config set and add send reload
kind: AFK
blocked_by: ["00"]
touches: [protocol, cli, daemon]
verify: cli
unsafe_with: []
---

## Outcome
`carma config set <key> <value>` keeps writing `project.json` exactly as today and, when a
daemon is running, sends a `config <key>` notify over the control socket so the daemon can run
its live hook for whitelisted keys. `carma send reload` forces a full re-read onto a running
engine. A notify for a key outside the daemon's whitelist is acknowledged but not applied live.

## Scope
- `config set` writes the file (unchanged persistence) then, after a successful write, calls
  the existing client socket path with a `config <key>` message; reaching no daemon is not an
  error (the file was still written).
- Daemon `config` handler: for whitelisted keys it feeds the live hook at the next quantum
  boundary; for others it replies `staged`, no live apply.
- Daemon owns the whitelist; the client is dumb and always sends the written key.
- Add `carma send reload`: the daemon re-reads the document and applies all live-apply keys
  at the boundary (the manual fallback for hand-edited files).
- The daemon never writes the document.

## Example
```text
# with a daemon running
carma config set tempo[0].bpm 132   # writes project.json, sends "config tempo[0].bpm"
daemon -> whitelisted? -> live hook at next boundary | else reply "staged"

# no daemon
carma config set tempo[0].bpm 120   # writes project.json only; no error

carma send reload                     # daemon re-reads doc, applies live-apply keys
```

## Requirement confirmation

Settled with the user before implementation:
1. The key travels on the wire as an optional `key` field on `Message::Request` (additive, wire-compatible; `reload` sends no key).
2. Daemon `config` response: whitelisted -> `Ok {applied: true}`; non-whitelisted -> `Ok {applied: false, staged: true}`. `config set` CLI prints nothing on success either way (unchanged output).
3. Whitelist membership for ticket 01 = document top-level segments `tempo`, `meter`, `tracks`, `playback`, `buses` (prefix-match the key's first segment), so tickets 02-04 slot in without redefining it; everything else (e.g. `folder`, `ports`, `name`) is `staged`.
4. `reload` re-opens/validates the document (errs on invalid JSON, ok otherwise). A whitelisted `config` key in 01 causes no engine mutation yet (02-04 own that); the daemon just acks it. `config set` sends the written key path verbatim even if non-whitelisted (client is dumb).
5. Every confirmation/state change (config applied/staged ack, reload ack) is also a broadcast event (`config`, `reload`) subscriber clients can read, in addition to the synchronous response.

## Out of scope
- Per-key apply semantics (tempo/meter rebase, track/loop re-plan, sink swap) — tickets 02-04.
- Any file watcher; hand-edits reach a running engine only via `send reload`.

## Done when
- With a daemon up, `carma config set tempo[0].bpm 132` writes the file and a `config` notify
  reaches the daemon (a test captures the message), and `carma status` afterwards reports a
  clean snapshot.
- The `config` confirmations and the `reload` ack are broadcast events subscribers can read.
- `carma config set ...` with no daemon writes `project.json` exactly as before and returns no
  error.
- `carma send reload` returns success and triggers a full re-read onto the running engine.
- A `config` notify for a non-whitelisted key (for example `folder`) is acknowledged as
  `staged` with no live apply.