# Manual test — real instruments through daemon + host (100% human-in-the-loop)

This manual verification exercises the whole instrument path on **real
audio**: the daemon spawns the `carma synth` plugin host, a midi track's
session binds a registered CLAP instrument, and `carma vkey` plays notes that
a human hears over the laptop's onboard speakers. It covers the three voices
this epic ships or registers: the in-repo test library's **counter**
(`dev.carma.test-clap-counter` — every note-on raises the instrument's
loudness by a step, and a move-restart resets it), its **tail**
(`dev.carma.test-clap-tail` — every note echoes once, 0.1 s later, at half
gain, and the daemon keeps rendering the reported ring), and an **external
open-source CLAP instrument** (e.g. Surge XT) registered into the project
with `carma instrument add`. The vkey's press-on/press-off release feel (the
keyboard event-type refinement) is verified here too.

There is nothing automated in this sheet: the machine's real-sink situation
is decided by ear. Every check is recorded **PASS / FAIL / DEFERRED** with a
line naming the observed cause — a deferral must name the exact blocking
environment quirk (this machine's epic-7 Variant B record: every real carma
stream fails at sink creation with `pipewire: Creation failed` while `pw-cat`
plays fine), never a silent skip.

## Prerequisites

- Built binary: from the repo root, `cargo build --release` produces
  `target/release/carma`; `cargo test --workspace` green.
- PipeWire is running (the default on this machine); `carma devices` lists at
  least the laptop's onboard speaker output (this machine's Scarlett usually
  not attached; the speaker is `Ryzen HD Audio Controller … Speaker`).
- An external CLAP instrument **installed system-wide by you** (a package
  manager install, e.g. Surge XT from the AUR/`surge-xt` package or a
  distro/Flatpak build), at a path `carma instrument add` can read. The
  in-repo library needs no install: the workspace test build produces it.
- A project to work in. The checks below assume `~/carma-instr/clap`; the
  first steps create it.
- Four terminals: A the daemon, B the `send`/`config`/`instrument` commands,
  C (nothing — the daemon spawns the host), D the vkey when playing notes.
  All `carma` commands below run from `target/release` and are written
  `carma`.

## Step 0 — scaffold the project and the midi track

```sh
carma create ~/carma-instr "Instruments"
cd ~/carma-instr/clap
carma create midi-track      # prints <midi-id>; default octave 4 board
carma config get tracks      # <midi-id> is tracks[0]
carma config get ports       # <output-id> = the onboard speaker
```

## Step 1 — headless machine check: register the in-repo library's voices

The in-repo library is the workspace's merged three-instrument cdylib. Copy
it to a `.clap` path and register each voice as its own registry entry —
this proves `carma instrument add` end-to-end (descriptor selection by
`--plugin`, default = first descriptor, refusals) before the external
library enters the picture:

```sh
cp target/debug/libtest_clap.so ~/carma-instr/test-clap.clap
carma instrument add ~/carma-instr/test-clap.clap --id clap-tone
carma instrument add ~/carma-instr/test-clap.clap --id clap-counter --plugin dev.carma.test-clap-counter
carma instrument add ~/carma-instr/test-clap.clap --id clap-tail --plugin dev.carma.test-clap-tail
carma instrument list
```

Expected: `add` prints each `registered <id> …` and the library's three
descriptor ids; `list` shows three entries with `plugins/` paths —
`clap-tone` with no `plugin` (the first descriptor default), the other two
pinned. Two more scenarios worth exercising now (both are refused, nothing
written):

```sh
carma instrument add ~/carma-instr/test-clap.clap --id clap-tone   # duplicate id refused
carma instrument add ~/carma-instr/test-clap.clap --plugin dev.carma.nope  # unknown plugin refused
```

## Step 2 — start the daemon and confirm the host attaches

```sh
# Terminal A
carma daemon
# Terminal B
carma status        # daemon up; the host attach shows on terminal A
```

## Step 3 — the counter voice (session state is audible)

The counter encodes its cumulative note-on count in loudness: each fresh
note-on raises every audible voice by 0.1 of its gain (capped at 1.0), so the
human hears the session's memory.

```sh
# Terminal B — bind the midi track to the counter entry and start a take
carma config set tracks[0].channel.instrument clap-counter
carma send record --track <midi-id>
# Terminal D — the vkey
carma vkey
```

- Press and hold one key → the note sounds at the count-1 level.
- Press a second key (or re-press) while holding → **clearly louder** (count
  2 … 10).
- Stop the take, `carma send play` — the counter keeps its cumulative count
  (the session's state) across the pass.

## Step 4 — the tail voice (the reported ring is audible)

The tail echoes every note once 0.1 s later at half gain, and the daemon
keeps the line ringing for exactly the reported tail after the last note.

```sh
# Terminal B
carma config set tracks[0].channel.instrument clap-tail
carma send stop
carma send record --track <midi-id>
```

- Play a note and release quickly → the note sounds, then **the echo 0.1 s
  later, quieter**.
- Stop the take mid-ring → the session ends at once (the take boundary cuts
  the ring; that is the transport's contract, not the instrument's): heard as
  a clean stop.

## Step 5 — the external open-source CLAP instrument

Register the installed library and pin the instrument descriptor the
library exposes for the voice you want (Surge XT exposes plug-ins for
different synthesizer models — `add` prints their ids; pick one and pin it):

```sh
carma instrument add /usr/lib/clap/<vendor>/surge-xt.clap --id surge --plugin <surge-plugin-id>
carma instrument list
carma config set tracks[0].channel.instrument surge
carma send record --track <midi-id>   # terminal B
carma vkey                            # terminal D
```

- Play a few notes → the instrument's voice (e.g. a Surge patch) sounds on
  the onboard speakers through daemon + host + vkey.
- Octave-shift (`x`/`z`) while holding → the running note moves live.

## Step 6 — vkey press-on / press-off feel

- On this machine's terminal, hold a key briefly and release: **one clean
  note, no retrigger and no premature close** while held (the terminal's
  auto-repeat must not toggle the note on and off).
- In a dumb terminal (or one with the keyboard enhancement disabled), a
  **re-press closes the held note** — the fallback feel, deliberate.
- Record whether the observed press-on/press-off feel matches a real
  instrument keyboard: discrete attack on press, close on release.

## Result

Run on this machine, real hardware (laptop onboard controller), release
build. Every check is recorded PASS / FAIL / DEFERRED; a deferral names the
exact blocking cause (this machine's real carma streams fail at sink creation
with `pipewire: Creation failed` — `pw-cat` plays fine — the epic-7 Variant B
quirk), and the sheet is reopened when the environment is fixed. A FAIL or
unexplained deferral is a bug in the ticket's slice, not a silent skip.

```text
Check A (instrument add/list end-to-end, refusals):  PASS / FAIL / DEFERRED —
Check B (counter: count-1 level, steps up, resets on move): PASS / FAIL / DEFERRED —
Check C (tail: echo 0.1 s at half gain, ring renders past note): PASS / FAIL / DEFERRED —
Check D (external CLAP instrument plays through daemon+host+vkey): PASS / FAIL / DEFERRED —
Check E (vkey press-on/press-off feel; repeat never toggles): PASS / FAIL / DEFERRED —
Check F (dumb-terminal re-press-to-close fallback works): PASS / FAIL / DEFERRED —
```

Status: (fill on the run — PASS for the checks above on the laptop's onboard
        audio, or a deferral naming the blocking cause(s); record the
        outcome in the instrument-host feature progress.)
