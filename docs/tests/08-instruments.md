# Manual test — real instruments through daemon + host (100% human-in-the-loop)

This manual verification exercises the whole instrument path on **real
audio**: the daemon spawns the `carma synth` plugin host, a midi track's
session binds a registered CLAP instrument, and `carma vkey` plays notes that
a human hears over the laptop's onboard speakers. It covers the three voices
this epic ships or registers: the in-repo test library's **counter**
(`dev.carma.test-clap-counter` — every note-on raises the instrument's
loudness by a step, and a move-restart resets it), its **tail**
(`dev.carma.test-clap-tail` — every note echoes once, 1 s later, at half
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
  manager install, e.g. Surge XT from the `surge-xt` package or a
  distro/Flatpak build), at a path `carma instrument add` can read. The
  in-repo library needs no install: the workspace test build produces it.

  Arch note: `pacman -S surge-xt` asks you to pick a provider for the
  `vst3-host` and `clap-host` **virtual** packages. Those exist so a desktop
  host lands on any machine that installs plugins — carma is its own CLAP
  host and neither needs nor uses them, so any choice is fine. Pick a light
  one (`carla`, `qtractor`) or skip the desktop host entirely:

  ```sh
  sudo pacman -S surge-xt --assume-installed=vst3-host --assume-installed=clap-host
  pacman -Ql surge-xt-clap | grep '\.clap$'   # -> /usr/lib/clap/Surge XT.clap (and "Surge XT Effects.clap")
  ```
- A project to work in. The checks below assume `~/.carma/projects/instruments`
  (the default scaffold location; `carma create` with no path creates it);
  the first steps create it.
- Four terminals: A the daemon, B the `send`/`config`/`instrument` commands,
  C (nothing — the daemon spawns the host), D the vkey when playing notes.
  All `carma` commands below run from `target/release` and are written
  `carma`.

## Step 0 — scaffold the project and the midi track

```sh
carma create instruments                  # scaffolds ~/.carma/projects/instruments
cd ~/.carma/projects/instruments
carma create midi-track      # prints <midi-id>; default octave 4 board
carma config get tracks      # <midi-id> is tracks[0]
carma config get ports       # <output-id> = the onboard speaker
```

Not a fresh-run sheet: `carma create` refuses a directory that already holds
a project, so clear a previous run's `~/.carma/projects/instruments` before
scaffolding again.

## Step 1 — headless machine check: register the in-repo library's voices

The in-repo library is the workspace's merged three-instrument cdylib.
Register each voice as its own registry entry straight from the build
artifact — no scratch copy needed, `add` copies the library into the shared
store itself. This proves `carma instrument add` end-to-end (descriptor
selection by `--plugin`, default = first descriptor, refusals) before the
external library enters the picture:

```sh
carma instrument add ~/Projects/carma/target/debug/libtest_clap.so --id clap-tone
carma instrument add ~/Projects/carma/target/debug/libtest_clap.so --id clap-counter --plugin dev.carma.test-clap-counter
carma instrument add ~/Projects/carma/target/debug/libtest_clap.so --id clap-tail --plugin dev.carma.test-clap-tail
carma instrument list
```

Expected: `add` prints each `registered <id> …` and the library's three
descriptor ids; `list` shows three entries whose `path` points into
`~/.carma/instruments/` (`libtest_clap.clap`, `libtest_clap-2.clap`,
`libtest_clap-3.clap` — the store dedupes repeated registrations by stem) —
`clap-tone` with no `plugin` (the first descriptor default), the other two
pinned. Two more scenarios worth exercising now (both are refused, nothing
written):

```sh
carma instrument add ~/Projects/carma/target/debug/libtest_clap.so --id clap-tone   # duplicate id refused
carma instrument add ~/Projects/carma/target/debug/libtest_clap.so --plugin dev.carma.nope  # unknown plugin refused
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
carma config set 'tracks[0].channel.instrument' clap-counter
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

The tail echoes every note once 1 s later at half gain (deliberately long
so the repeated note is unmistakable by ear), and the daemon keeps the line
ringing for exactly the reported tail after the last note.

```sh
# Terminal B
carma config set 'tracks[0].channel.instrument' clap-tail
carma send stop
carma send record --track <midi-id>
```

- Play a note and release quickly → the note sounds, then **the echo 1 s
  later, quieter**.
- Stop the take mid-ring → the session ends at once (the take boundary cuts
  the ring; that is the transport's contract, not the instrument's): heard as
  a clean stop.

## Step 5 — the external open-source CLAP instrument

Register the installed library and pin the instrument descriptor the
library exposes for the voice you want. Caveat on the naming: Surge XT
ships **two** libraries in `/usr/lib/clap/` — `Surge XT.clap` (the synth,
one descriptor) and `Surge XT Effects.clap` — and a single library can
expose several descriptors (the in-repo test library does). `add` prints
what each library exposes; pick the library, then pin the descriptor with
`--plugin` when it has more than one:

```sh
pacman -Ql surge-xt-clap | grep '\.clap$'   # locate it, then:
carma instrument add "/usr/lib/clap/Surge XT.clap" --id surge
carma instrument list
carma config set 'tracks[0].channel.instrument' surge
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
