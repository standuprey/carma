# Manual run sheet — system capture (monitor)

Short human-in-the-loop check of recording a system monitor port: a browser
or desktop app playing through the Scarlett sink, `record -p <monitor>` capturing
that external audio, and the routing rules that keep carma's own click out of
(or in) the take. Automated tests cover the fake-surface equivalents
(`carma record`, daemon `send record`, click routing); this sheet checks the
real PipeWire path once.

Every step is recorded **PASS / FAIL / DEFERRED** with a line naming the
observed cause. A deferral must name the exact blocking environment quirk,
never a silent skip.

## Prerequisites

- Built binary: from the repo root, `cargo build --release` produces
  `target/release/carma`; all commands below are written `carma` and run from
  there.
- PipeWire running; the Scarlett Solo attached and playing the system
  default (or the sink the browser plays through).
- A browser or media player with audible audio.

## Step 1 — fresh project on the Scarlett sink, external audio in

```sh
carma create                          # scaffolds ~/.carma/projects/system_capture
cd ~/.carma/projects/system_capture
carma devices                         # note the Scarlett output pair and its
                                      # "system: <sink> (monitor)" input port id
```

Start a browser or media player playing through the Scarlett sink, then:

```sh
carma record -p <monitor-port-id> -o external.wav   # ~20 s, Ctrl-C to stop
```

Verify the WAV is the external audio:

```sh
ffprobe -v error -show_entries stream=codec_name,sample_rate,channels \
  -of default=noprint_wrappers=1 external.wav         # pcm_s24le, 48000, 2
```

Listen to `external.wav`: it carries exactly what the browser played —
correct content, no click, no extra layer. `carma devices`'s monitor port
matches `system: <sink name> (monitor)` with `kind: "monitor"`.

## Step 2 — click routed to the monitored sink lands in the WAV

```sh
carma config set metronome.enabled true
carma config set metronome.output.port <output-port-id>   # the Scarlett sink
carma record -p <monitor-port-id> -o mixed.wav            # ~20 s, Ctrl-C
```

Listen to `mixed.wav`: the click and count-off are audible **in the take**
alongside the external audio. Expected: the monitor captures everything
routed to that sink, including carma's own output — documented behavior, not
a bug (README, *Recording system audio*).

## Step 3 — clean-routing variant keeps the click out

Leave the browser playing and re-route the click away from the monitored
sink (the Scarlett's second output pair, or any other available sink —
`carma devices` lists what this machine exposes):

```sh
carma config set metronome.output.port <other-output-port-id>
carma record -p <monitor-port-id> -o clean.wav            # ~20 s, Ctrl-C
```

Listen to `clean.wav`: only the external audio; the click is audible on the
other output but absent from the take. Also confirms there is no monitoring
return path: the capture never feeds back into an output, and what you hear
on the Scarlett while recording is the interface's direct monitoring, not
carma's.

## Acceptance summary

Mark all passed:

- [ ] `carma devices` lists the Scarlett sink's monitor port as
      `system: <sink> (monitor)`, direction input, `kind: "monitor"`.
- [ ] Step 1: `external.wav` is the external audio, valid 24-bit 48k stereo,
      nothing from carma.
- [ ] Step 2: `mixed.wav` contains the click/count-off mixed with the
      external audio (same-sink behavior).
- [ ] Step 3: `clean.wav` has no click; carma's click plays on the other
      output while the take records the external audio cleanly.

All boxes checked = the system-capture epic's manual sheet passes.