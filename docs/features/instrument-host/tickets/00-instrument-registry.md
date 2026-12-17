---
id: "00"
title: "Instruments registry and per-track instrument binding"
kind: AFK
blocked_by: []
touches: [config, engine]
verify: cli
unsafe_with: []
---

## Outcome

A midi track can reference an instrument from a new document-level `instruments[]` registry; an absent reference keeps the tone double. The daemon's live-apply whitelist stays untouched — instrument keys are `staged`, applied at the next plan or `reload`, like `automation`.

## Scope

- Config readers: `instruments[]` entries `{id, format, path}`; a `channel.instrument` reference on midi tracks (`config::FileConfig::instruments()`, midi-track reader); validation — unknown id, unsupported `format`, missing `path` fail at plan time, never silently.
- Engine binding: each midi line binds its own instrument at plan time (`CarmaEngine::merge_midi_recipes` resolves the reference per line instead of one global binding), tone double as the default for tracks without a reference and for fake runs.
- The registry is optional: documents without `instruments[]` or without references plan exactly as today (the spike's findings do not change this ticket's shape).

## Example

```json
{ "instruments": [ { "id": "ivory", "format": "clap", "path": "plugins/ivory.clap" } ],
  "tracks": [ { "id": "trk-midi", "type": "midi",
    "channel": { "instrument": "ivory", "output": { "bus": "bus-master" } }, "midi_clips": [] } ]
}
```

```text
# pseudocode
planPlayback(doc with ref)          -> trk-midi's line binds the ivory instrument
planPlayback(doc without refs)      -> trk-midi's line binds the tone double (unchanged)
planPlayback(ref -> unknown id)     -> error "no instrument with id ivory", before anything starts
planPlayback(ref -> "format":"vst3")-> error "unsupported instrument format vst3"
```

## Out of scope

Authoring commands (`carma create` instrument flags); plugin parameter configuration; the host loading the plugin (ticket 02).

## Done when

- Loading a project with `instruments[]` + a `channel.instrument` reference plans the midi line against that instrument; a project without references plans against the tone double.
- An unknown id, an unsupported `format`, or a missing path fails the plan before anything starts, naming the id.
- The `carma config set` path behaves like `automation`: instrument keys answer `staged`, apply at next plan/reload, never live.
- Scenario titles: registry+ref plans the named instrument; no ref keeps the tone double; unknown id fails fast; unsupported format fails fast; staged-not-live applies at the next plan.