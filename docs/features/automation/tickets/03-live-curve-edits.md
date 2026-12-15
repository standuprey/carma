---
id: "03"
title: Playback automation live apply, armed capture, retire --automation-only
kind: AFK
blocked_by: ["00"]
touches: [daemon, config, engine]
verify: service
unsafe_with: []
---

## Outcome
`send autom` works on a running playback session: the value is applied live to the mix at the next
quantum boundary, exactly like a take's monitor. An unarmed playback session auditions the value and
discards it at stop; an armed session (`carma send play --arm-automation`) gathers the moves into the
session's episode and merges them into project.json at stop — the same sanctioned write-back a take
performs. `config set` automation stays a document-editing path (`staged` on notify, applied at the
next plan or `reload`), never a live control channel; `send autom` is the one live channel. The
now-redundant `carma record --automation-only` take is retired: its capture niche is fully covered by
armed playback.

## Scope
- `engine` playback path: lines wrap in the swappable `LiveMixLine` treatment (the take's monitor
  design), with per-clip recipes and a silent beat grid built from the document `tempo`/`meter`;
  `send autom` converts the session frame to a fractional beat and re-binds the affected mixes at the
  next quantum under the mix-handle locks. Unarmed: the overrides are ephemeral, dropped at stop or
  replan. Armed: points gather in the session's episode, and the merged doc+episode curves keep
  applying while the pass runs.
- `daemon`: `send autom` accepts a running playback session (both modes, same `{target, beat, value}`
  ack as the take); the play request carries an `arm` flag; stopping an armed session merges the
  episode via ticket 02's `config::merge_automation_episode` (shared project lock, one staged `config`
  event per changed curve, failure announced without failing the stop) — the take finalize path.
- `daemon` buckets: `automation` keys stay out of the live whitelist, so a `config set automation...`
  notify answers `staged` (applied at the next plan and through `reload`); `sources` and other
  non-live keys keep answering `staged`.
- Retire `--automation-only`: remove the CLI flag and usage text, the protocol `automation_only`
  request field, the daemon's automation-only take paths (recorder parking, finalize, status
  snapshot), and the engine's `automation_only` plan/device machinery. Tests that used
  `automation_only` to plan an input-less take switch to armed playback or a fake-input take. Audio
  take + `send autom` capture is unchanged.
- `apply_tempo_meter` stays take-only; armed capture converts against the linear session clock, not
  the loop-folded position; a mid-session replan rebuilds doc-only lines while an armed episode
  survives for the stop merge.

## Example
```text
$ carma send play --arm-automation          # armed pass over the project's bed
$ carma send autom tracks.trk-1.gain 0.2    # heard now, timestamped into the episode
$ carma send stop                            # episode merged: project.json gains the curve
$ carma config set automation.tracks.trk-1.gain[0].value 0.3   # authoring only
# notify -> ack "staged"; applied at the next plan / reload, never live
```

## Out of scope
Audio take automation capture (works unchanged), tempo/meter rebase behavior changes, protocol
version bumps, curve editing UI, metronome click during playback (follow-up ticket; retiring
`--automation-only` removes the only click-rendered pass until then).

## Done when
- `send autom` on an unarmed playback session answers the beat ack and the value is audible within
  one quantum (fake-device test); after stop the document is unchanged and a fresh play renders the
  document curves.
- An armed playback session (`--arm-automation`) gathers the moves, and stopping it merges them into
  project.json with one staged `config` event per changed curve; a later play applies the merged
  curve, and a failed merge announces an `error` without failing the stop.
- `config set automation...` + notify answers `staged`; `sources` still answers `staged`; `reload`
  re-binds curves from the document for playback and takes.
- `--automation-only` is gone from CLI and protocol; no automation-only code paths or tests remain;
  audio takes behave exactly as before.
- `cargo test`, fmt and clippy are clean.

## Requirement confirmation

Confirmed in the start interview (2026-12-15):

- **One live channel:** `send autom` is the only live control path for automation values, in takes
  (unchanged: captured, merged at take stop) and now in playback. `config set` automation is
  authoring-only: not live-whitelisted, notified as `staged`, applied at the next plan or `reload`.
  This is a deliberate deviation from the approved roadmap line ("automation is just another
  volatile document member") driven by DAW precedent (Cubase/Logic/Ableton write performed
  automation during playback only when armed, never on document edits) and by the mid-take
  overwrite wrinkle (a live config-set edit inside the performed span would be discarded by the
  stop merge anyway).
- **Playback modes (D3):** unarmed playback = audition: values apply live and are discarded at
  stop/replan, nothing written. Armed playback = capture pass: values apply live and gather in the
  session's episode; stop merges the episode into project.json with the ticket 02 write-back
  (staged `config` events per changed curve, failure announced without failing the stop). Arming is
  a flag on the play request (`carma send play --arm-automation`), decided before the pass like
  Cubase W / Ableton Automation Arm.
- **Ack shape:** `send autom` answers the same `{target, beat, value}` as the take; idle or a target
  naming no track/bus is a sync `err`, exactly as today.
- **Retirement in this ticket:** `carma record --automation-only` is removed here (per explicit
  direction), not as a follow-up — its capture niche is fully covered by armed playback. The
  count-off and metronome click it rendered are not replaced in this ticket; "click during
  playback" is a noted follow-up. Interface changes this causes (protocol `automation_only` field,
  `plan_record` signature) are recorded and called out in the PR.
- **Implementation notes:** playback conversion uses the linear session clock (not the loop-folded
  position); `apply_tempo_meter` stays take-only; a mid-session replan rebuilds doc-only lines while
  an armed episode survives for the stop merge.
