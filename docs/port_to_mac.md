# Porting carma to macOS (`port_to_mac`)

Status: assessment only. Nothing here is scheduled. It records where the
Linux assumptions live and what they translate to on macOS.

Overall: **3/5 difficulty** for a working Mac build. 70–80% of the effort is
one crate — a CoreAudio twin of `audio-io`'s PipeWire backend. Everything
else is mechanical (about a week total, less if the existing suite stays
green via the fake backend).

## What ports unchanged

- **Control socket, MIDI/synth link, CLI client** — `std::os::unix::net`,
  `/tmp` fallback for `$XDG_RUNTIME_DIR` (`daemon/src/transport.rs`,
  `audio-io/src/midi.rs`, `cli/src/main.rs`). Socket files work on macOS.
  Ugly path base; worth switching to `$TMPDIR` / `~/Library/...`.
- **Signals** — SIGINT/SIGTERM behave the same. Tests shelling `kill` work.
- **Logic crates** — `config`, `engine` DSP, `wav`, `import`, `render`,
  `playback`, `recorder`, `protocol`, `daemon`, `cli` are pure Rust.
- **Tauri + React frontend**, and its `midir` dependency, build on macOS.
- **Encode deps** — `vorbis`, `mp3lame-encoder` build through `cc`.
- **Fake surface** — `CARMA_DEVICES=fake` / `CARMA_CAPTURE=fake` keeps nearly
  the whole integration suite runnable without Mac audio hardware, so the
  port can be verified before touching a real device.

## The work

### 1. `audio-io` — CoreAudio backend (~2–4 days to working, more for solid hotplug/latency)

`crates/audio-io/Cargo.toml` hard-depends on `pipewire = 0.10`, and
`src/lib.rs` unconditionally does `mod pipewire;`. That module implements
device enumeration, capture source, output sink, the synth transport, format
negotiation and a lock-free ring.

A CoreAudio twin needs roughly 300–500 lines (with `cidre`/`coreaudio-rs`
or raw FFI): input/output AudioUnit at fixed 48 kHz stereo float (CoreAudio
handles conversion), device enumeration, default-device change listener,
plus a push/pull bridge like the PipeWire ring.

- `audio-io` has `#![forbid(unsafe_code)]`. PipeWire carries its unsafe in
  the crate; CoreAudio will need either a wrapper crate or the forbid
  isolated/relaxed.
- Device semantics differ: PipeWire has stable node keys and sink monitors;
  CoreAudio has device IDs/UIDs and no monitors on default hardware (see
  below). Saved bindings in `project.json` and `devices`/`port` matching are
  affected.

### 2. The seam is not actually swappable (~half a day)

The engine names concrete types: `audio_io::PipeWireAudioSource`,
`PipeWireOutputSink`, `list_devices()` in `engine/src/device.rs`,
`engine/src/plan.rs`, `engine/src/runtime.rs`. Needs a cfg-gated backend
alias or a small factory before a second backend compiles without touching
the engine. While there, deduplicate the XDG runtime-base logic in
`daemon/src/transport.rs` and `audio-io/src/midi.rs`.

### 3. CLAP plugin loading (~half a day)

`clack` supports macOS, but tests and lookup search for `libtest_clap.so`;
macOS builds are `cdylib` as `.dylib`, and real plugins are
`<Name>.clap/Contents/MacOS/<Name>` bundles. Test helpers plus any plugin
path resolution need platform-aware naming.

### 4. Packaging

Tauri bundles on macOS out of the box. Signing/notarization for distribution
is separate work.

## System-audio capture (the `Monitor` kind)

`DeviceKind::Monitor` is a PipeWire concept: an input device marked as
capturing a sink, with `monitor_of` linking back to that sink
(`audio-io/src/pipewire.rs`, `engine/src/route.rs`,
`cli/src/main.rs` port selection). CoreAudio has **no built-in loopback
source** by default. It is still possible, via three routes:

1. **Virtual loopback driver (the Audacity route)** — e.g. BlackHole,
   Soundflower, Loopback, or an aggregate Multi-Output Device. macOS
   Audacity system-audio capture has always required a virtual driver of
   this kind. BlackHole appears as one CoreAudio device with both input and
   output streams and one UID; it maps cleanly onto the current model:
   - enumerate it as an input with `monitor_of = <its own output/sink key>`;
   - detect monitors by "device whose input and output are the same device"
     (or a known-loopback UID/name list) instead of the `.monitor` /
     `Monitor of ` name rules;
   - no new capture path — still an `AudioSource` on a CoreAudio input
     unit. The user must install a driver, as with Audacity.

2. **Core Audio process taps (macOS 14.2+)** —
   `AudioHardwareCreateProcessTap` + `CATapDescription`, system-wide or
   per-process capture, driver-free, used by modern capture apps. Requires
   the Screen & System Audio Recording TCC permission. A tap is not a
   CoreAudio device with a sink pair, so it becomes a separate "System
   Audio" `AudioSource` implementation (aggregate device / tap IO proc),
   not a `Monitor` device without inventing a synthetic one. ~1 day on top
   of the base backend.

3. **ScreenCaptureKit audio** (`SCStreamConfiguration.capturesAudio`,
   macOS 13+) — same permission class, delivers audio in a stream callback.
   Same shape as taps: a separate `AudioSource` backend, no device topology.

Writing a custom AudioServerPlugIn driver is the only option ruled out:
signing, driver approval and maintenance are not worth it.
