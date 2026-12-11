---
id: "02"
title: "carma import: convert and register audio files in media/"
kind: AFK
blocked_by: ["01"]
touches: [playback, recorder, cli, config, wav, import]
verify: cli
unsafe_with: ["03"]
---

## Outcome
`carma import <file>... [-c <project.json>]` converts each input file and adds
it to the project's media folder: every input becomes a 48 kHz / 24-bit PCM WAV
at `<project>/media/<name>.wav`, a matching `sources[]` entry (id, path,
sample_rate, channels, frames) is appended to project.json, and the command
prints what it wrote. Inputs of different formats are accepted: WAV in any
supported coding at any rate (16/24-bit PCM, 32-bit float) plus compressed
formats (mp3, ogg/vorbis, flac, aiff) decoded through symphonia. A file that
already is a 48k/24-bit PCM WAV is copied without re-encoding. Imported files
are immediately usable by clips on the next session.

Conversion happens on explicit import only, never as a session-time pass: a
non-48 kHz source still fails session planning fast, and its error now points
at `carma import`.

## Scope
- New `crates/wav` (WAV/RIFF header parse + f32 sample decode, shared by
  playback and import) and `crates/import` (offline conversion) crates;
  `crates/playback` keeps the streaming 48 kHz source and reads headers via
  `wav`.
- Windowed-sinc resampler (short tap count, one-shot, any input rate → 48 kHz)
  and 24-bit PCM writing via the recorder crate's `WavRecorder` path, in
  `crates/import`.
- Compressed-audio decoding via `symphonia` (mp3, ogg/vorbis, flac, aiff):
  probe + decode to interleaved f32 at the file's native rate and channel
  count, then resample when the rate differs.
- `carma import` command in the CLI: variadic input paths, `-c/--config`
  override (default `project.json`); runs in-process like `create`/`config`,
  never through the daemon.
- Files land at `media/<basename>.wav`; a name collision gets a `-1`, `-2`,
  … suffix; an input that already lives in `media/` converts to
  `media/<basename>-48k.wav` and the original file is preserved untouched.
- project.json gains one `sources[]` entry per converted file, with
  id/path/sample_rate/channels/frames read from the converted file. The
  document is written only after every conversion succeeded (no partial
  document); the daemon never writes the document.
- A 48k/24-bit PCM WAV input is copied byte-for-byte without conversion.
- Failures (unreadable input, undecodable format, unsupported coding, write
  error) fail the command with a concrete error naming the file, before the
  document is touched.

## Example
```
carma import beats.wav loop.mp3 -c project.json
  imported media/beats.wav (converted: 44100 Hz -> 48000 Hz, 24-bit)
  imported media/loop.wav (converted: mp3 at 44100 Hz -> 48000 Hz, 24-bit)
project.json: sources[] +2 entries with 48000 Hz headers; next session
plays them on the 48 kHz timeline
```

## Out of scope
- Session-time or streaming resampling; conversion happens only through
  `carma import`.
- Non-audio formats, video, MIDI (a video file's audio track is not ripped).
- Renaming, deleting or editing existing `sources[]` entries or media files.
- Live document reactivity: import writes the document once; sessions read it
  at start.

## Done when
- `carma import` with a 44.1k/16-bit WAV and an mp3 input converts both into
  `media/` as 48k/24-bit WAVs, appends two `sources[]` entries whose header
  facts match the converted files, prints one line per import, and a
  following `send play` session referencing an imported source plays
  (clip line resolves).
- A 1 kHz tone fixture at 44.1 kHz/16-bit converts and plays back with the
  tone frequency preserved within tolerance (pitch check, not bit-exactness).
- An already-48k/24-bit WAV input is copied without re-encoding: the target
  file's bytes equal the input's.
- Naming: importing two files with the same basename yields `<name>.wav` and
  `<name>-1.wav`; importing a file that already lives in `media/` yields
  `<name>-48k.wav` and the original file's bytes are unchanged.
- A corrupt or non-audio input fails with a concrete error naming the file,
  and project.json is not modified.
- `send play` on a project whose source file is still 44.1k fails with an
  error naming `carma import`.

## Requirement confirmation
Confirmed in the ticket-start interview (2026-12-11):
- Input formats: WAV variants (16/24-bit PCM, 32-bit float, any sample rate)
  **and** compressed formats (mp3, ogg/vorbis, flac, aiff via symphonia).
- `carma import` appends `sources[]` entries (id, path, sample_rate,
  channels, frames) to project.json after a successful conversion run — a CLI
  persistence path like `carma config set`; the daemon never writes it.
- Naming: preserve the input basename in `media/`, `-1`/`-2` suffix on
  collision, `-48k` suffix when the input already lives in `media/`;
  already-48k/24-bit WAV inputs are copied, not re-encoded.
- Session planning no longer auto-resamples: the non-48k error tells the user
  to run `carma import`.
- The `carma import` command replaces the planned session-start resample pass;
  ticket 04's Scarlett verification imports its 44.1 kHz loop first.
