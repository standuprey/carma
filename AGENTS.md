- We are exploring a personal project called carma
- carma is an audio music software for Linux
- it will be cli based first with probably some TUI
- it will be very modular. we will want an architecture where every module can be exchanged
- Keep OS- and transport-specific code (Unix domain sockets, signals, socket-file layout) behind a narrow seam so a later transport (e.g. WebSocket) or platform swap does not leak into the command or session layers
- we will need to explore some core module (like clock)
- It will be audio multi channel and may evolve into accepting midi channels but that's not something to worry about now
- The first deliverable will be a cli to record audio (I am using a focus scarlett solo)
- Dev-turbo model (decided 2026-12-20, supersedes the single-T2 setup): **one T1 project per epic**.
  Each epic is its own dev-turbo T1 project at `~/.pi/agent/dt/features/standuprey/carma/<epic-slug>/`
  (`tickets/`, `progress.json`), branch `ticket/<slug>-<id>`, created with `/dt-start` (T1) +
  `/dt-approve-plan`. The roadmap is `docs/direction.md`: an ordered list of epics, not a "current
  epic" pointer — dev-turbo does not read it and never enforces build order across projects, so
  check it before starting an epic.
- Closing an epic: T1 has no automatic close. When the epic's last ticket is merged/done, the agent
  appends the epic's decision trace to `docs/history.md` (append only, never edit earlier entries,
  and renumber the remaining roadmap) and flips the roadmap to the next epic; the README is updated
  when the epic's close is user-visible.
- Where the project stands: the active epic's `progress.json` in its feature folder (gate + ticket
  status, verification). The T2-era `carma` project folder is retired: its ticket 00 (offline render
  driver) closes via PR #92 and its remaining tickets 01–03 moved to the `render` T1 project.

