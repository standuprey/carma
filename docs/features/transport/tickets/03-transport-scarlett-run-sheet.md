---
id: "03"
title: Scarlett run sheet for the transport states and move
kind: HITL
blocked_by: ["02"]
touches: [docs]
verify: device
unsafe_with: []
---

## Outcome
A human-followable Scarlett run sheet proves the transport states and `move` on real hardware
(HITL) and documents the dance needed to hit the count-off window reliably with a real performer.

## Scope
- New run sheet `docs/tests/05-transport-state-machine.md` (in `docs/tests/`, where the past epics' Scarlett sheets live: 01 project-metronome, 02 daemon, 03 tracks-playback, 04 live-document-application):
  pause during playback, play-as-resume, count-off → recording state, `move` idle and `move` mid
  playback, and the count-off abort/restart path.
- Each check states the expected audible and `status`/`state`-event outcome.
- Notes the practical way to exercise the count-off window on hardware (e.g. a pause/resume loop or
  a scripted `record` immediately followed by `record`/`stop`) since the pre-roll is short.
- No engine/daemon/CLI code changes in this ticket.

## Example
```text
# on hardware, with the Scarlett attached
carma daemon -c project.json
carma send play          # hear clips; then:
carma send pause         # audio stops, state paused
carma send play          # audio resumes from the same spot
carma send move 1.1      # playback jumps to the downbeat of bar 1
carma send record        # count-off clicks then recording; verify state flips
carma send stop          # during count-off -> aborts, no take file
```

## Out of scope
- Fixing or re-testing live-apply / routing behavior (existing sheets cover it).
- Any product decision about the transport beyond what tickets 00-02 implemented.

## Done when
1. The run sheet lists every transport check from tickets 00-02 with expected audible + wire-state
   outcomes.
2. It includes a worked method for hitting the count-off window (restart/abort) on real hardware.
3. A human runs it on a Scarlett and records pass/fail per check (result recorded in the feature
   progress; not verifiable on this machine).

## Requirement confirmation
Confirmed 2026-12-13 (human) ahead of writing the sheet:
1. The playback checks use a real clip (short imported WAV) so `play` / `pause` / `move` mid-playback
   are audible, not silent sessions.
2. The run sheet instructs enabling `metronome.enabled` (keeping the scaffold's default 1-bar
   `count_off_bars`) so the count-off → recording and count-off abort/restart paths are exercisable.
3. `move` positions are exercised in musical `bar.beat` form (also covering the parse + meter
   resolution), with the absolute-frame form noted.
4. Count-off window hit method: document both the pause/resume-loop and the `record` → immediately
   `record`/`stop` approaches.