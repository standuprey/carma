//! Disk-backed WAV source.
//!
//! [`WavSource`] validates a WAV header at open (16/24-bit PCM and 32-bit
//! IEEE float, 48 kHz, mono or stereo; header parsing via the `wav` crate)
//! and stays disk-backed: each render window seeks and reads only the frames
//! in that window, so an arbitrarily long source never loads into memory.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

use interfaces::SAMPLE_RATE;
use wav::{decode_sample, parse_wav, validate_coding};

/// A disk-backed WAV source validated at open. The file stays open and the
/// reader seeks to each requested span, so only the rendered window ever
/// crosses the disk.
pub struct WavSource {
    file: File,
    /// 1 = integer PCM, 3 = IEEE float.
    format: u16,
    bits: u16,
    channels: u16,
    sample_rate: u32,
    /// Byte offset of the `data` chunk payload.
    data_start: u64,
    /// Total frames in the data chunk.
    frames: u64,
    /// One raw read, reused across windows.
    raw: Vec<u8>,
}

impl WavSource {
    /// Opens `path` and validates the header: a missing file, a file that is
    /// not a WAV, an unsupported format/bit depth/channel count or a sample
    /// rate other than 48 kHz all fail. The rate gate is a session invariant
    /// (the playback timeline is 48 kHz); conversion happens only through
    /// the `import` crate, so the error names `carma import`.
    pub fn open(path: &Path) -> Result<Self, String> {
        let wav = parse_wav(path)?;
        validate_coding(path, &wav)?;
        if wav.sample_rate != SAMPLE_RATE {
            return Err(format!(
                "sample rate {} is not 48000; run `carma import` on {} first",
                wav.sample_rate,
                path.display()
            ));
        }
        let file = File::open(path)
            .map_err(|e| format!("cannot open source file {}: {e}", path.display()))?;
        let file_len = file
            .metadata()
            .map_err(|e| format!("cannot open source file {}: {e}", path.display()))?
            .len();
        let avail_bytes = wav.data_bytes.min(file_len.saturating_sub(wav.data_start));
        let bytes_per_sample = u64::from(wav.bits / 8);
        let frames = avail_bytes / (u64::from(wav.channels) * bytes_per_sample);
        Ok(Self {
            file,
            format: wav.format,
            bits: wav.bits,
            channels: wav.channels,
            sample_rate: wav.sample_rate,
            data_start: wav.data_start,
            frames,
            raw: Vec::new(),
        })
    }

    pub fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    pub fn channels(&self) -> usize {
        usize::from(self.channels)
    }

    /// Total frames in the source's data chunk.
    pub fn frames(&self) -> u64 {
        self.frames
    }

    /// Decodes source frames `[first, first + n)` into `out` as interleaved
    /// stereo `f32` (a mono source duplicates its single channel). `out` must
    /// hold `n * 2` values. Callers keep `first + n` within
    /// [`WavSource::frames`].
    pub(crate) fn read_frames(
        &mut self,
        first: u64,
        n: usize,
        out: &mut [f32],
    ) -> Result<(), String> {
        let bytes_per_sample = u64::from(self.bits / 8);
        let frame_bytes = u64::from(self.channels) * bytes_per_sample;
        self.raw.clear();
        self.raw.resize(n * frame_bytes as usize, 0);
        self.file
            .seek(SeekFrom::Start(self.data_start + first * frame_bytes))
            .map_err(|e| format!("seek source: {e}"))?;
        self.file
            .read_exact(&mut self.raw)
            .map_err(|e| format!("read source: {e}"))?;
        for f in 0..n {
            let base = f * frame_bytes as usize;
            let l = self.decode(&self.raw[base..base + bytes_per_sample as usize])?;
            if self.channels == 1 {
                out[f * 2] = l;
                out[f * 2 + 1] = l;
            } else {
                let r = self.decode(&self.raw[base + bytes_per_sample as usize..])?;
                out[f * 2] = l;
                out[f * 2 + 1] = r;
            }
        }
        Ok(())
    }

    /// One sample in little-endian source encoding, scaled to `[-1, 1]`.
    fn decode(&self, bytes: &[u8]) -> Result<f32, String> {
        decode_sample(self.format, self.bits, bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::{expect_err, read_span, temp_dir, wav_bytes, write_wav};

    #[test]
    fn reads_16_24_and_float_at_48k_and_duplicates_mono() {
        let dir = temp_dir("formats");
        // 8 frames of interleaved values [-1, 0.5, 0.25, -0.25].
        let vals: Vec<f32> = [-1.0, 0.5, 0.25, -0.25].to_vec();
        // 16-bit stereo.
        let mut interleaved = Vec::new();
        for i in 0..8 {
            interleaved.push(vals[i % 4]);
            interleaved.push(vals[(i + 1) % 4]);
        }
        write_wav(
            &dir.join("s16.wav"),
            &wav_bytes(1, 16, 2, 48_000, &interleaved),
        );
        write_wav(
            &dir.join("s24.wav"),
            &wav_bytes(1, 24, 2, 48_000, &interleaved),
        );
        write_wav(
            &dir.join("s32f.wav"),
            &wav_bytes(3, 32, 2, 48_000, &interleaved),
        );
        // Mono 24-bit: frames hold one sample, duplicated to both channels.
        let mono_vals: Vec<f32> = (0..8).map(|i| vals[i % 4]).collect();
        write_wav(
            &dir.join("mono.wav"),
            &wav_bytes(1, 24, 1, 48_000, &mono_vals),
        );

        for name in ["s16.wav", "s24.wav", "s32f.wav"] {
            let wav = WavSource::open(&dir.join(name)).unwrap();
            assert_eq!(wav.sample_rate(), 48_000, "{name} rate");
            assert_eq!(wav.channels(), 2, "{name} channels");
            assert_eq!(wav.frames(), 8, "{name} frames");
            let out = read_span(&dir, name, 0, 8);
            for i in 0..8 {
                let expected = interleaved[i];
                let tolerance = if name == "s16.wav" { 1e-4 } else { 1e-5 };
                assert!(
                    (out[i] - expected).abs() < tolerance,
                    "{name} sample {i}: {} vs {expected}",
                    out[i]
                );
            }
        }

        let m = WavSource::open(&dir.join("mono.wav")).unwrap();
        assert_eq!(m.channels(), 1);
        let out = read_span(&dir, "mono.wav", 0, 8);
        for i in 0..8 {
            assert_eq!(out[i * 2], out[i * 2 + 1], "mono must duplicate L/R");
            assert!((out[i * 2] - mono_vals[i]).abs() < 1e-5);
        }

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn non_48k_source_fails_and_points_at_carma_import() {
        let dir = temp_dir("rate");
        write_wav(
            &dir.join("s44.wav"),
            &wav_bytes(1, 24, 2, 44_100, &[0.0; 8]),
        );
        let err = expect_err(WavSource::open(&dir.join("s44.wav")), "non-48k open");
        assert!(
            err.contains("sample rate 44100 is not 48000"),
            "must name the rate: {err}"
        );
        assert!(
            err.contains("carma import"),
            "must point at the conversion command: {err}"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn missing_file_and_unwav_data_error() {
        let dir = temp_dir("bad");
        let err = expect_err(WavSource::open(&dir.join("nope.wav")), "missing open");
        assert!(
            err.contains("cannot open source file"),
            "must name the file: {err}"
        );
        std::fs::write(dir.join("garbage.wav"), b"not a wav at all").unwrap();
        let err = expect_err(WavSource::open(&dir.join("garbage.wav")), "garbage open");
        assert!(err.contains("not a WAV file"), "got: {err}");
        std::fs::remove_dir_all(&dir).ok();
    }
}
