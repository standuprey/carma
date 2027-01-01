## 13. Frontend UX: Song, Bar, Library, Soundbank and Rec

- build a Tauri based frontend
```
cargo install create-tauri-app --locked
cargo create-tauri-app
```
- The frontend is the beat-pad-bass sequencer redesigned on the Carma tldraw UX board: five
  top-level surfaces reached from a top strip (`Rec`, `Lib`, `Settings`, and a `Song/Bar` toggle):
  - **Song** arranges three rows (`Beats`, `Pads (= Beats)`, `Bass takes`) as per-row sequence
    blocks; each lane starts empty with a four-bar `+` control that picks a bar and repeat count,
    shown as `A x 16` over a 32-bar ruler with horizontal scroll. Song carries no soundbank
    selection. `Pads (= Beats)` means pads sequence the same way as beats; a pad source can be a
    pad soundbank or any installed CLAP instrument.
  - **Bar** is the beat-making view: drilldown rows with an add/remove row and `+` add button,
    each row headed by its sound name and soundbank color pill with mute/solo toggles and a gain
    fader; clicking a row's sound label selects a different soundbank for only that row.
  - **Lib** has three tabs (`Audio`, `Sounds`, `Soundbank`), a search field, tags and filters
    (beats/pads filter for soundbanks), and a grid whose unused cells are `+` buttons. A click
    previews and opens a menu to edit (or double-click), and delete asks for confirmation;
    double-click opens the Soundbank screen with the matching selection.
  - **Sound** is its own screen showing the selected sound (editable name + waveform, Assign via
    a soundbank selector, unassign when assigned), an AI prompt to modify the waveform or create
    a plugin, and sound plugin slots. **Soundbank** is a separate screen showing the current
    soundbank (editable name, a dropdown when the sound belongs to several, explicit `drum` or
    `pad` type, keys/pads already assigned, plugin slots) with in-memory autosave. There are two
    types: **Drum** (every key a different sound, effects per key) and **Pad** (one sound across
    keys, global effects). On an empty soundbank the assign flow suggests pitch detection and
    time stretch for all notes.
  - **Rec** is the audio editor arranged as a Capture → Chop flow: editable name and audio
    actions, waveform with zoom, inputs (+monitors) + Rec/import, plugin slots and an AI prompt
    discussion; selecting/importing audio or stopping recording activates Chop with detected
    regions and Save chops/Cancel, saving selected regions as sounds in Lib/sounds filtered by
    them. Rec stays independent of Bar bass takes; bass takes in Bar have no Rec shortcut.
  - **Settings** is a placeholder screen for now. `Song/Bar` returns to the screen the user came
    from, otherwise Bar. `Buses, automation, effects...` stay a Song TODO.
- Chain mode and the mixer dock are retired: Song replaces Chain and the per-row headers replace
  the mixer dock. Look and feel stays inspired by Logic, ProTools and Ableton Live — an
  anthracite dark interface.
- For each component, first develop a pure css/html prototype to agree on the look and feel and
  then implement the real interactive component; use react with shadcn for the frontend.
- The frontend tickets stay frontend-only over in-memory sample data (no audio, daemon or
  persistence side effects). The shipped backend contract covers the global library
  (`~/.carma/lib/` audios, sounds, soundbanks, plugins and drafts) with its CLI, Drum/Pad
  soundbank playback through the instrument seam and CLAP pad sources, project-local bass takes
  with `carma project_audio split` (`<date>_take_<index>_bar_x` / `..._bar_x_to_y`) and `carma sound chop`, and
  soundbank plugin chains with multi-turn prompt drafts. The UX screens still run on fixtures
  until the wiring epic below.

## 14. Frontend wiring to the library, daemon and plugin catalogs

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

## 15. carma wav: waveform editor

A stand-alone CLI (no daemon, no device — like `carma import` and `carma render`) for waveform
editing, and the document that defines the LLM contract.

- `carma wav apply <src> <dst> <ops.json>` — a deterministic single pass over a new output
  file; never edits in place. `<src>` may itself be the output of a prior apply, so edits chain.
- Op language over sample-frame regions: each op is `{op, region, params}` where a region is
  `{start, end}` in frames or `ref: <name>` pointing at a prior op's named output. Any op may
  carry a `name`, making its result addressable — ops compose, results feed results (the
  morphing power), no intermediate temp files.
- v1 op set: `normalize`, `gain`, `fade`, `trim`, `reverse`, `slice`, `pitch-shift`,
  `time-stretch`, `mix`, `replace`, plus `fn` — a per-sample expression over a region,
  deterministic and bounded, the sample-level surgery primitive (LLM-authored the way
  generated fixtures are: a formula, never a literal value list). Boundary: every op is
  deterministic given (src, ops document) — reruns are byte-identical, malformed ops error
  naming the op index, writes are atomic like `config set`.
- Generation vs editing are not symmetric: a generated file's formula is its own source of
  truth, while editing existing recorded audio is perception-blind to the LLM — the
  high-level ops (pitch-shift, time-stretch, mix) carry the perception, the LLM composes
  them and confirms by ear on the rerun.
- The ops.json document is the LLM contract: designed to be generated by a model, verified by
  rerun byte-identity, and the prompting epic's assistant shells out to it. Nothing AI-shaped inside the tool.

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
