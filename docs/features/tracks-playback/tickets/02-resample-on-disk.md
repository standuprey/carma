---
id: "02"
title: Resample non-48k sources to disk before sessions
kind: AFK
blocked_by: ["01"]
touches: [playback, recorder, engine, daemon]
verify: cli
unsafe_with: ["03"]
---

## Outcome
At session start (`send play` and a record take), every source whose file
header rate differs from 48 kHz is resampled once — offline, windowed-sinc —
to a 48 kHz PCM WAV on disk before lines are built. A project-local source is
overwritten in place (the original is permanently gone; `sources[].sample_rate`
/`frames` in the document go stale — the file header is the truth, stale
fields are tolerated, and the daemon never rewrites the document). A source
outside the project folder is never touched: its resample lands in a
project-local cache keyed by path and mtime, reused on later sessions. Later
sessions skip sources whose header already reads 48 kHz.

## Scope
- Windowed-sinc resampler (short tap count, one-shot, any input rate → 48 kHz)
  in `crates/playback`, writing 24-bit PCM via the recorder crate's
  `WavRecorder` path.
- A resample pass run by the daemon before planning a session: header is the
  truth for rate/channels/frames; a 48k header is a no-op; a non-WAV or
  unreadable source fails the session start.
- In-place overwrite only after the resampled file is fully written and its
  header re-reads correctly; only then is the original removed.
- Outside-project sources: cache file at `<project>/.carma/<hash-of-path+mtime>.wav`,
  original always preserved, cache reused while the mtime matches.
- Resample failures (disk full, write error) fail the session start and leave
  the original untouched.

## Example
```
media/drums.wav is 44.1k/16-bit
carma send play   -> resamples media/drums.wav to 48k/24-bit in place; header now reads 48000
                    (sources[0].sample_rate still "44100" in project.json — tolerated)
carma send play   -> no resample pass (header already 48k, fast start)
source /home/me/samples/loop.wav -> .carma/<hash>.wav used; /home/me/samples/loop.wav untouched
carma send play   -> err "resample failed: …" — original still on disk (write error seamed via injected writer)
```

## Out of scope
Quality beyond the short windowed-sinc; 16-bit output; resampling at load or
streaming; cleaning the `.carma/` cache; updating `sources[].sample_rate`.

## Done when
- First `send play` on a 44.1k project-local source resamples and overwrites in
  place (original gone, header 48000); the second start performs no rewrite.
- An outside-project source keeps its original and plays from the cache; a
  touched mtime produces a fresh cache file.
- A 1 kHz tone fixture at 44.1 kHz/16-bit resamples to 48 kHz/24-bit with the
  tone frequency preserved within tolerance (pitch check, not bit-exactness).
- Scenario titles:
  - A resample write failure (injected recorder) leaves the original byte-for-byte intact and fails the session.
  - A non-WAV source errors with a concrete message before the session starts.
  - Repeated starts after the first resample do not rewrite the file (mtime unchanged).
