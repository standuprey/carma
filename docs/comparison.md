# Carma vs. the field

Why this project exists, written for a future reader: where carma stands
against the DAW landscape it claims a corner of, and where its intentional
differences actually are.

## The seven, against carma

**Ardour** — the heavyweight open-source DAW. Monolithic session application:
one process owns GUI, engine, timeline, transport; its session XML is a
serialization of a live object graph. Modularity exists at the plugin layer
(LV2/VST/Lua scripting) only. No service seam, can't meaningfully run
headless.

**Audacity** — a waveform editor, not a transport. File in, file out,
destructive editing culture, effects-as-plugins. No real timeline
sequencing, no daemon, no document model you could call intent. The current
aup3 format is a SQLite blob.

**BespokeSynth** — modularity *is* the product: a visual signal-patching
environment where you wire modules. That is signal-level modularity inside
one interactive process. Nothing about its architecture is swappable
components; the timeline is a feature, not data.

**Carla** — plugin host + rack + patchbay. Modular by *hosting* third-party
plugins and routing them; the app itself is a monolithic Qt program. "Carla
Control" gives a remote surface, but it drives an interactive session — it
does not make the session a function of a document.

**Element** — modular plugin host as a standalone device / routable node
graph, hostable inside other DAWs, OSC/network controllable. Same shape as
Carla: the modularity is the product (patching), not the implementation.

**Qtractor** — deliberately simple lightweight Qt multitrack editor. No
modularity story beyond plugins.

**Reaper** — the only one of the seven that genuinely overlaps with carma's
ambition. Plain-text `.rpp` project files, ReaScript (Lua/Python), JS FX,
OSC control, CLI-driven render. But its modularity is *vertical* —
extensions on top of a fixed core and GUI — and its save file is rich enough
to be machine-editable, yet still a dump of a runtime's state, not a
contract an engine consumes.

The commonality across all seven: they are **interactive applications**. The
process is the product, the user is the event loop, UI and engine share one
address space and lifecycle, and the file format is a serialization of
internal state.

## Where carma is actually different

1. **Headless service first.** `carma daemon` owns the engine; clients are
   thin over a versioned JSONL socket protocol; `import`/`render`/`wav` run
   standalone with no daemon, device or socket at all. No DAW in this set is
   a server plus a document. The honest prior art is ecasound (CLI multitrack
   recorder) and Reaper's CLI render — neither is a document-driven engine
   *service*.

2. **Document-as-truth, inverted.** `project.json` holds intent; the daemon
   recomputes the present from it. `config set` live-replans a running
   session at a quantum boundary — a tempo change re-grids the click, a
   loop-region growth is adopted mid-playback, an output-route swap drains
   and changes sink gaplessly. In the seven, the file is a dump of runtime
   state and the engine is the master. Here the dependency is flipped.

3. **Determinism as a contractual property.** Byte-identical rerun from
   (document, clock); stems ≡ mixdown byte-exact; render byte-equals the
   fake-sink live pass. None of the seven can promise bit-identical output —
   plugin state, worker threads, UI-side processing make it unverifiable
   there. Carma *tests* it, headless in CI with a fake device.

4. **LLM-addressable by design.** The op contracts (wav ops.json, config-set
   dot-paths, the instruments registry) are explicitly built to be
   machine-generated, and the assistant is a mode of the frontend driving
   the same protocol. Even Reaper, the nearest rival, needs its `.rpp`
   edited and the session reloaded — nothing in that stack was designed
   around a language-model frontend.

5. **Timeline unit calculus.** Musical objects in fractional beats relocate
   with tempo; sample-locked objects stay on the tick grid; the boundary is
   a documented, known debt. The seven never articulate that split at this
   explicitness level — they just pick one space and suffer the math
   silently.

6. **Zero-GUI footprint and install economics.** One `cargo install` binary,
   no GTK/wx/JUCE stack, tests run headless. Also the only Rust project in
   the set.

## Does "divide and conquer" hold water?

Partly — and the pitch matters.

**The weak part:** the word "modular" is already owned by three neighbors —
BespokeSynth, Carla, Element all *market* modularity. A musician hearing
"carma is modular" will file it next to those, and theirs is modularity you
can see (patching, racks, hosting), while carma's is invisible (crates
behind traits). Worse: divide-and-conquer is what every competent engineer
does. As a product claim on its own it is not differentiation, and users
can't see crates.

**The strong part:** what the modularity *buys* is differentiation, and that
set is unique in this list: headless service architecture, live document
application, deterministic render contracts, an LLM-frontable protocol, and
the OS/transport seam (Unix socket → WebSocket without touching command or
session layers). Reframe: divide-and-conquer is the means; the pitch is
*"an audio service whose behaviour is a pure function of a JSON document."*

## Other differentiators worth noting

- **Testability culture** — hardware run sheets numbered by epic in
  `docs/tests/`, byte-level assertions, fake-device scenarios. Unusual
  discipline for audio software at this stage, and it compounds trust.
- **Scope honesty** — the mixer complexity, the GUI, destructive editing are
  all explicitly out of scope. Not weakness: it is claiming a *category*
  (headless audio service) instead of competing on features it can't win in
  2025 against 25 years of Ardour.

## Counterpoints to keep in your back pocket

- ecasound is prior art for CLI recording; Reaper is prior art for "text
  project + scripting + render CLI." Both signature axes are *contested* —
  just never in one product. That is the gap, and it is shrinkable by
  anyone, so the document model is the moat, not the socket.
- Determinism today is real only for deterministic voices and linear chains.
  The stateful-plugin epic forces sequential or refused renders. The honest
  claim is "the *seam* preserves determinism," not "plugins stay
  deterministic."
- "Everything behind a trait" is a promise whose steel test is still coming:
  the second transport or platform port that touches nothing above the seam.
  The fake-device tests are the seed, not the proof.
