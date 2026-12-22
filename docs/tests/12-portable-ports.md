# Manual run sheet — portable device ports and bindings

Short human-in-the-loop check of the machine-local binding catalog, logical
project port aliases, and monitor capture through an output alias. Part A uses
the fake device surface (`CARMA_DEVICES=fake`, `CARMA_CAPTURE=fake`) and needs
no hardware; Part B checks the real PipeWire path with a Focusrite Scarlett
Solo.

Every check is recorded **PASS / FAIL / DEFERRED** with a line naming the
observed cause. A deferral must name the exact blocking environment quirk or
missing hardware, never a silent skip.

## Prerequisites

- Built binary: from the repo root, `cargo build --release` produces
  `target/release/carma`; all commands below are written `carma` and run from
  there.
- Part A: no PipeWire, device, or project setup needed.
- Part B: PipeWire running with the Scarlett Solo attached, and a browser or
  media player able to play through the Scarlett output sink.

## Part A — fake surface (headless)

All checks use scratch directories so `~/.carma` is untouched:

```sh
CHECK=$(mktemp -d)
export CARMA_DEVICES=fake
export CARMA_CAPTURE=fake
export CARMA_DATA_DIR="$CHECK/data"
export XDG_RUNTIME_DIR="$CHECK/runtime"
mkdir -p "$XDG_RUNTIME_DIR"
```

### Step A1 — missing alias on a fresh project

```sh
CARMA_DATA_DIR="$CHECK/empty-data" carma create "$CHECK" "Portable Missing"
cd "$CHECK/portable_missing"
CARMA_DATA_DIR="$CHECK/empty-data" carma record -o missing.wav   # expected failure
test ! -e missing.wav
test ! -e "$CHECK/empty-data/devices/ports.json"
```

Expected: nonzero exit naming the missing input alias `in` and live hardware
candidates `fake-input-1 (Fake Input 1)` and `fake-input-2 (Fake Input 2)`;
no WAV and no catalog file are created.

### Step A2 — list, bind, unbind, and refusals

```sh
carma port list                    # {"inputs":{},"outputs":{}}
test ! -e "$CARMA_DATA_DIR/devices/ports.json"
carma devices                      # key on every entry, monitor_of only on fake-monitor
carma port bind input in --device "Fake Input 1" --channels 2
carma port bind output out --device "Fake Speakers"
carma port bind input mon --device "system: Fake Speakers (monitor)"   # refused + hint
carma port bind input nope --device "No Such Device"                   # lists live inputs
carma port bind input tmp --device fake-input-2 --channels 1,3         # channel 3 refused
carma port bind input tmp --device fake-input-2
carma port unbind tmp              # catalog back to in/out
carma port unbind missing          # unknown alias error
carma port list
```

Expected:

- `carma devices` lists five entries, each with `key`; only the monitor entry
  carries `monitor_of: "fake-speakers"`; hardware entries omit it.
- Successful port commands print the resulting catalog JSON; `bind` stores
  the resolved `device_key`, display `device`, and channel subset (defaulting
  to all `hardware_channels`).
- Selectors resolve by exact key, node name, or description; monitor input is
  refused with the hint to bind the sink as output and capture with
  `-p <output alias>`; bad channels, no match, and unknown unbind error and
  leave the catalog unchanged.

### Step A3 — alias project record/play and output-alias monitor capture

```sh
carma create "$CHECK" "Portable Check"
cd "$CHECK/portable_check"
# CARMA_DATA_DIR is still $CHECK/data: in -> Fake Input 1 (ch 2), out -> Fake Speakers
carma import ~/Projects/carma/docs/tests/fixtures/drums44.wav
carma create audio-track --source drums44
carma record -o input.wav          # ~5 s, Ctrl-C; prints "recording from Fake Input 1"
carma record -p out -o monitor.wav # ~5 s, Ctrl-C; prints "recording from system: Fake Speakers (monitor)"
ffprobe -v error -show_entries stream=codec_name,sample_rate,channels \
  -of default=noprint_wrappers=1 input.wav
ffprobe -v error -show_entries stream=codec_name,sample_rate,channels \
  -of default=noprint_wrappers=1 monitor.wav
ffmpeg -hide_banner -i monitor.wav -af volumedetect -f null - 2>&1 | grep mean_volume

carma daemon >/dev/null 2>&1 & DAEMON=$!
sleep 0.5
carma send play                    # {"lines":1}; routes through alias out
sleep 0.2
carma status                       # state "playing"
carma send stop
kill -INT "$DAEMON"; wait "$DAEMON" 2>/dev/null || true

carma port bind input in --device fake-input-2 --channels 1,2
carma record -o rebound.wav        # ~3 s, Ctrl-C; prints "recording from Fake Input 2"
```

Expected:

- `input.wav` and `rebound.wav` are valid 24-bit 48 kHz stereo WAVs; the
  rebound take prints `recording from Fake Input 2`, proving a binding change
  takes effect at the next plan.
- `monitor.wav` is valid 24-bit 48 kHz stereo and non-silent: it carries the
  clip rendered to Fake Speakers via the output alias `out`, not the fake
  hardware input sine.
- The daemon plays the clip timeline through alias `out` (`lines: 1`,
  `state: "playing"`) and stops cleanly.

## Part B — real PipeWire and Scarlett Solo

Clear the fake hooks and use a scratch data root so the real catalog is
untouched:

```sh
unset CARMA_DEVICES CARMA_CAPTURE
export CARMA_DATA_DIR="$CHECK/real-data"
```

### Step B1 — devices publish key and monitor_of

```sh
carma devices
```

Expected: every Scarlett input/output entry carries `key` and omits
`monitor_of`; the Scarlett sink's monitor entry
(`system: <sink> (monitor)`, `kind: "monitor"`) carries `monitor_of` equal to
that sink's `key`.

### Step B2 — bind the Scarlett input and output by key

```sh
carma port bind input in --device "<scarlett-input-key>" --channels 1
carma port bind output out --device "<scarlett-output-key>"
carma port list
```

Expected: both bindings store the resolved `device_key` (same as the selected
device's `key`) and display description; input channels are `[1]`, output
channels default to all of the Scarlett output's `hardware_channels`.

### Step B3 — record through the bound input alias

```sh
carma create "$CHECK" "Scarlett Check"
cd "$CHECK/scarlett_check"
carma record -p in -o scarlett_input.wav   # speak or play into the Scarlett input ~10 s, Ctrl-C
ffprobe -v error -show_entries stream=codec_name,sample_rate,channels \
  -of default=noprint_wrappers=1 scarlett_input.wav
```

Expected: the command prints `recording from <Scarlett input description>`;
the WAV is 24-bit 48 kHz stereo and contains the audible input signal.

### Step B4 — capture the sink monitor through the output alias

Start a browser or media player playing audible audio through the Scarlett
sink, then:

```sh
carma record -p out -o monitor.wav         # ~10 s, Ctrl-C
ffprobe -v error -show_entries stream=codec_name,sample_rate,channels \
  -of default=noprint_wrappers=1 monitor.wav
```

Expected: the command prints `recording from system: <Scarlett sink>
(monitor)`; the WAV is 24-bit 48 kHz stereo and carries what plays to the
Scarlett sink. The monitor is never listed in `ports.inputs`; binding it as
an input is refused with the output-alias hint.

## Results

Recorded 2026-12-22 on this machine:

- Step A1 (missing alias error): **PASS** — nonzero exit names input alias
  `in` and fake hardware inputs; no WAV or catalog created.
- Step A2 (catalog list/bind/unbind and refusals): **PASS** — all commands
  matched the expected output; monitor input, bad channels, missing device,
  and unknown unbind refused without changing the catalog; no temp files.
- Step A3 (alias project record/play and monitor capture): **PASS** — input
  and rebound takes named Fake Input 1 then Fake Input 2; monitor take
  captured the Fake Speakers clip stream; daemon play/status/stop succeeded;
  all WAVs valid 24-bit 48 kHz stereo.
- Step B1–B4 (real PipeWire Scarlett checks): **DEFERRED** — no Focusrite
  Scarlett Solo is attached on this machine; `carma devices` lists only the
  onboard Ryzen HD Audio Controller input and output, so Scarlett binding
  and capture need the hardware.

## Acceptance summary

Mark all passed (or explicitly DEFERRED above with its cause):

- [ ] A1: fresh project with no catalog fails naming alias `in` and live
      hardware inputs; no WAV created.
- [ ] A2: `carma port list|bind|unbind` flow and all refusals behave as
      documented; `carma devices` shows `key`/`monitor_of` and writes nothing.
- [ ] A3: alias project records through `in`, plays through `out`, captures
      the Fake Speakers monitor via `-p out`, and uses the rebound input on
      the next plan.
- [ ] B1: real `carma devices` shows Scarlett `key` on hardware entries and
      `monitor_of` pointing at the Scarlett sink key on its monitor entry.
- [ ] B2: Scarlett input/output bind by key with the expected channels.
- [ ] B3: recording through input alias `in` captures the Scarlett input.
- [ ] B4: recording through output alias `out` captures the Scarlett sink
      monitor.

All boxes checked (or DEFERRED with a named cause) = the portable-ports
epic's manual sheet passes.
