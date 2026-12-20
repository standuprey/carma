- We are exploring a personal project called carma
- carma is an audio music software for Linux
- it will be cli based first with probably some TUI
- it will be very modular. we will want an architecture where every module can be exchanged
- Keep OS- and transport-specific code (Unix domain sockets, signals, socket-file layout) behind a narrow seam so a later transport (e.g. WebSocket) or platform swap does not leak into the command or session layers
- we will need to explore some core module (like clock)
- It will be audio multi channel and may evolve into accepting midi channels but that's not something to worry about now
- The first deliverable will be a cli to record audio (I am using a focus scarlett solo)
- Dev-turbo model: carma is one T2 collection project at
  `~/.pi/agent/dt/features/standuprey/carma/carma/` (`feature.json`, `progress.json`, `epics.json`).
  `epics.json` maps each `docs/direction.md` entry to its own T1 epic project at
  `~/.pi/agent/dt/features/standuprey/carma/<epic-slug>/` (`tickets/`, `progress.json`), branch
  `ticket/<slug>-<id>`.
- Closing an epic: `/dt-next-epic` (or the automatic last-ticket close) archives the roadmap's first
  epic into `docs/history.md` as implemented, prunes it from `docs/direction.md`, archives its T1
  project under the T2 folder's `epics/`, promotes the next pending epic and starts its plan with
  `/dt-start`. `docs/history.md` is append only, never edit earlier entries; the README is updated
  when the epic's close is user-visible.
- Where the project stands: the T2 board delegates to the current epic's `progress.json`; the
  roadmap is `docs/direction.md` and closed epics are recorded in `docs/history.md`.

