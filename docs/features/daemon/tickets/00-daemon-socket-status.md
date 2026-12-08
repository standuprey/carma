---
id: "00"
title: "Run a carma daemon that answers status over a Unix socket"
kind: AFK
blocked_by: []
touches: [protocol, daemon, cli]
verify: cli
unsafe_with: []
---

## Outcome

`carma daemon -c <project.json>` runs as a long-lived process, binds
`$XDG_RUNTIME_DIR/carma/<slug>.sock` (falling back to `/tmp/carma/` when the
variable is unset), speaks the JSONL envelope (`{v, id, type, cmd}`, responses
echo `id`, errors as `err`) and answers `status` requests with the daemon-held
state. `carma status` and `carma send status` print that snapshot and fail fast
(exit nonzero) when no daemon is reachable. The socket path survives a daemon
restart (stale-socket rebind) and refuses a second daemon on the same project.

## Scope

- New `protocol` crate: the message envelope `{v, id, type, cmd}` and the
  request/response/event message types (serde), no logic — the boundary the
  daemon and its clients share.
- New `daemon` crate (lib only): the socket server (one thread per connection,
  line-framed JSONL), socket lifecycle (create the `carma/` dir, stale-socket
  unlink, already-running refusal, mode 0600), project-context validation at
  start; handles `status`.
- `cli`: the `daemon` subcommand wiring the lib into the `carma` binary;
  `carma status` snapshot and the `carma send status` thin client, both failing
  fast without a daemon.
- Signal handling installed once at daemon start: SIGINT/SIGTERM exit the
  daemon cleanly and remove the socket (no take can exist yet in this ticket).

## Example

```text
# pseudocode
carma daemon -c projects/good_carma/project.json   # binds .../carma/good_carma.sock
carma status                                       # {"state":"idle", ...snapshot}
carma send status                                  # same snapshot; id echoed
# a second daemon on the same project:  exit nonzero, "daemon already running"
# daemon exits (SIGINT): socket file removed; a later start rebinds
# no daemon running:  carma status  ->  exit 1, "no carma daemon on <path>"
# raw socket: {"v":1,"id":"abc","type":"request","cmd":"status"}
#             -> {"v":1,"id":"abc","type":"ok","result":{...}}
#             {"v":1,"id":"abc","type":"request","cmd":"bogus"}
#             -> {"v":1,"id":"abc","type":"err","error":"unknown command: bogus"}
```

## Out of scope

- `record`/`stop` commands and any engine wiring (ticket 01).
- Events and subscription (ticket 02).
- The daemon writing anything to `project.json` — it never does, here or later.

## Done when

- `carma daemon -c <project>` binds `<XDG_RUNTIME_DIR or /tmp>/carma/<slug>.sock`
  where `slug` is the config's parent folder name, and prints the socket path;
  a missing `XDG_RUNTIME_DIR` falls back to `/tmp`.
- A second daemon for the same slug exits nonzero with an "already running"
  error while the first is alive.
- After a daemon exits, its socket path is gone; after a dirty exit the stale
  socket is rebound on the next start instead of failing.
- `carma status` and `carma send status` print the same idle snapshot, and both
  exit nonzero with a clear message when no daemon is reachable.
- A raw socket client's `status` request gets a response echoing `id`; an
  unknown command gets an `err` response echoing `id`; SIGINT removes the socket.

## Requirement confirmation

Confirmed with the user on 2026-12-08:

- `status` returns the stable shape `{"state":"idle","position":0,"take":null}`
  at daemon start (no take machinery yet; `position`/`take` stay daemon-held,
  ticket 01 grows `written_frames`).
- `carma daemon` runs in the foreground; no fork/daemonize in this epic —
  backgrounding is the shell's job (`carma daemon &`, systemd, etc.).
- `carma status` and `carma send status` print the response `result` as
  compact single-line JSON on stdout and exit 0; with no daemon reachable they
  exit nonzero with a clear stderr message (fail fast).
- `-c/--config` defaults to `./project.json` like every other command.
- `carma send` only implements `status` in this ticket; other commands are
  usage errors (record/stop land in ticket 01).
- SIGINT/SIGTERM exit the daemon cleanly and remove the socket file.
