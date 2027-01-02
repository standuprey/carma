## 15. Frontend wiring to the library, daemon and plugin catalogs

Connect the Tauri/React screens to the real backend and replace the fixed sample fixtures:

- The Tauri host gains backend calls to the CLI/daemon surface: library catalog CRUD and import
  via `audio`/`sound`/`soundbank`, project audio sources via `project_audio list`/`split`/`show`/`remove`/`link`,
  playback/recording and transport via the daemon protocol, plugin/chain/prompt operations via
  `plugin`/`soundbank plugin`/`prompt`, and portable device bindings through `devices` and
  `port`.
- The screens read real library items, waveforms and assets: Lib and Rec import/chop/rename/save
  operate on the global library, Soundbank preserves the backend Drum/Pad validation rules
  (Pad one-sound and key map, chain scope, plugin states `loading`/`failed`/`ready`/`activated`)
  and Soundbank/Rec plugin slots and prompts map to plugin instances and draft conversations.
- Bar and Song keep real project bass takes and pattern state, and the frontend stops shipping
  fixture-only screens or prototype-era dead components once the real data paths replace them.
- Out of scope: implementing new playback DSP, plugin compilation or the LLM assistant loop
  (later epics).

## 16. carma sampler

Slices a wav into individual sounds and maps them onto a playable instrument — built as the
second in-repo CLAP instrument, not a native voice.

- The sampler is a CLAP instrument on the same `clack` bindings as the instruments epic's tone-clap test,
  registered through the `instruments[]` registry (`instruments[]`, `channel.instrument`) like any
  plugin: no parallel native path, it drops into the host seam, and it's LLM-addressable
  through the document.
- Slicing authoring: automatic transient detection proposes slice points; the user moves and
  deletes them before committing. Every cut is click-free — it lands on the nearest zero
  crossing or gets a short (ms-order) fade at the boundary, per slice.
- The slice map and keymap are the instrument's state: structured JSON in the document (an
  extension of the registry entry), handed to the plugin at activate — `config set`-able,
  applied at the next plan like the registry, never an opaque plugin blob.
- Output: slice boundaries + the instrument entry; sliced audio may be written to `media/` as
  sources so the wav editor can further process them.

## 17. Hum to midi

- Offline analysis only, monophonic input (a hum): a recorded take or wav in the project is
  analyzed into note events and lands as a midi clip on a target track. No live analysis.
- Notes are quantized before they land — this epic eats the "midi track quantization" misc item.
- Reuses the midi clip surface (history epic 7, MIDI tracks and virtual keyboard) and the pitch DSP groundwork from the wav epic.
- Non-quantized editing and polyphony are explicitly out of scope.

## 18. prompting: the frontend assistant

- A mode of the Tauri frontend, not a new binary: reads project state, you prompt an action, it
  runs through the same protocol/CLI surface the UI uses.
- Two modes: `/execute <prompt>` attempts the action directly and asks a clarifying question
  when the intent is ambiguous; otherwise a conversational propose → confirm → run loop. No
  silent side effects.
- The tool surface it drives are the deterministic contracts built earlier: `config set`, wav
  apply, `note`/`autom`, `create`, `render` — no daemon changes, no engine AI.

## 19. Misc backlog (rolling)

No project of its own: items ship as their own small T0/T1s, or move into a natural home in an
earlier epic when one appears. Currently:

- `config set` schema validation: typed checks before the write (e.g. `tempo[0].bpm` must be a
  positive number, track shapes valid) instead of blind JSON-path writes.
- Live waveform event during recording: the daemon streams partial take frames or a probe event
  so a frontend can draw the wave as it records.
- Gain event for midi and audio so the front end can build vu-meter. Any track playing or any active input should emit the event
- Propagate activated soundbank effect-chain failures when cloning a planned soundbank instead
  of silently dropping the chain, and carry CLAP effect remaining tails through soundbank
  rendering.
- Make cross-catalog paths transactional and lock-ordered: plugin removal versus draft apply,
  sound removal rollback on soundbank write failure, and guarding applied-draft plugin refs.
