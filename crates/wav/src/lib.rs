//! WAV/RIFF container reading and writing: parse the header and decode sample
//! data to interleaved f32 in `[-1, 1]`, write 24-bit PCM WAVs through one
//! shared writer, and run deterministic waveform ops over frame regions. The
//! streaming take writer lives in `recorder` (`WavRecorder`), the 48 kHz
//! playback source in `playback` (`WavSource`) and media conversion in
//! `import`. Rate policy is the consumer's: `playback` demands 48 kHz,
//! `import` accepts any rate and converts.

#![forbid(unsafe_code)]

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

mod dsp;
mod edit;
mod expr;
mod write;

pub use edit::{apply_ops, ApplySummary};
pub use write::{temp_beside, write_pcm24_atomic, write_pcm24_body, write_pcm24_file};

/// Raw header facts for one WAV file. `data_start` is the byte offset of the
/// data-chunk payload and `data_bytes` its length. Consumers decide the rate
/// policy.
#[derive(Debug)]
pub struct WavFile {
    /// 1 = integer PCM, 3 = IEEE float.
    pub format: u16,
    pub bits: u16,
    pub channels: u16,
    pub sample_rate: u32,
    /// Byte offset of the `data` chunk payload.
    pub data_start: u64,
    /// Total bytes in the data chunk.
    pub data_bytes: u64,
}

/// Parses the RIFF/WAVE container of `path`: walks the chunks and returns
/// the coding and data facts without validating them. Errors name the file —
/// a missing file is "cannot open source file", a non-WAV container "is not
/// a WAV file", a broken chunk walk names the malformed chunk.
pub fn parse_wav(path: &Path) -> Result<WavFile, String> {
    let mut file =
        File::open(path).map_err(|e| format!("cannot open source file {}: {e}", path.display()))?;
    let mut head = [0u8; 12];
    file.read_exact(&mut head)
        .map_err(|e| format!("cannot read source header {}: {e}", path.display()))?;
    if &head[0..4] != b"RIFF" || &head[8..12] != b"WAVE" {
        return Err(format!("{} is not a WAV file", path.display()));
    }

    // Walk the chunks from offset 12: `fmt ` carries the coding, `data` the
    // payload offset and byte count, anything else is skipped.
    let mut format: Option<u16> = None;
    let mut bits: Option<u16> = None;
    let mut channels: Option<u16> = None;
    let mut sample_rate: Option<u32> = None;
    let mut data_start: Option<u64> = None;
    let mut data_bytes = 0u64;
    let mut pos = 12u64;
    loop {
        file.seek(SeekFrom::Start(pos))
            .map_err(|e| format!("cannot read source header {}: {e}", path.display()))?;
        let mut id = [0u8; 4];
        if file
            .read_exact(&mut id)
            .map_err(|e| format!("cannot read source header {}: {e}", path.display()))
            .is_err()
        {
            break;
        }
        let mut size = [0u8; 4];
        file.read_exact(&mut size)
            .map_err(|e| format!("cannot read source header {}: {e}", path.display()))?;
        let size = u64::from(u32::from_le_bytes(size));
        match &id {
            b"fmt " => {
                // A well-formed fmt chunk is at least 16 bytes; encoders may
                // pad it (e.g. 18 or 40 bytes with extra fields).
                if size < 16 {
                    return Err(format!("{} has a malformed fmt chunk", path.display()));
                }
                let mut fmt = [0u8; 16];
                file.read_exact(&mut fmt)
                    .map_err(|_| format!("{} has a malformed fmt chunk", path.display()))?;
                format = Some(u16::from_le_bytes([fmt[0], fmt[1]]));
                channels = Some(u16::from_le_bytes([fmt[2], fmt[3]]));
                sample_rate = Some(u32::from_le_bytes([fmt[4], fmt[5], fmt[6], fmt[7]]));
                bits = Some(u16::from_le_bytes([fmt[14], fmt[15]]));
            }
            b"data" => {
                data_start = Some(pos + 8);
                data_bytes = size;
            }
            _ => {}
        }
        pos += 8 + size + (size % 2);
    }

    let format = format.ok_or_else(|| format!("{} has no fmt chunk", path.display()))?;
    let bits = bits.unwrap_or(0);
    let channels = channels.ok_or_else(|| format!("{} has no fmt chunk", path.display()))?;
    let sample_rate = sample_rate.ok_or_else(|| format!("{} has no fmt chunk", path.display()))?;
    let data_start = data_start.ok_or_else(|| format!("{} has no data chunk", path.display()))?;
    Ok(WavFile {
        format,
        bits,
        channels,
        sample_rate,
        data_start,
        data_bytes,
    })
}

/// Coding/shape checks a WAV file must pass before its samples are used: bit
/// depth, format tag and channel count. The sample rate is the caller's
/// decision — [`parse_wav`] leaves it to the consumer.
pub fn validate_coding(path: &Path, wav: &WavFile) -> Result<(), String> {
    if wav.format == 1 && !(wav.bits == 16 || wav.bits == 24) {
        return Err(format!(
            "{} uses unsupported PCM bit depth {} (16-bit or 24-bit only)",
            path.display(),
            wav.bits
        ));
    }
    if wav.format == 3 && wav.bits != 32 {
        return Err(format!(
            "{} uses unsupported float bit depth {} (32-bit float only)",
            path.display(),
            wav.bits
        ));
    }
    if wav.format != 1 && wav.format != 3 {
        return Err(format!(
            "{} uses unsupported WAV format {} (PCM or IEEE float only)",
            path.display(),
            wav.format
        ));
    }
    if wav.channels != 1 && wav.channels != 2 {
        return Err(format!(
            "{} uses unsupported channel count {} (mono or stereo only)",
            path.display(),
            wav.channels
        ));
    }
    if wav.sample_rate == 0 {
        return Err(format!("{} uses unsupported sample rate 0", path.display()));
    }
    Ok(())
}

/// Whether `path` starts with the RIFF/WAVE container markers, without
/// validating the chunks. Conversion uses this to route a file to the WAV
/// path or to a compressed-format decoder.
pub fn is_wav_container(path: &Path) -> Result<bool, String> {
    let mut file =
        File::open(path).map_err(|e| format!("cannot open source file {}: {e}", path.display()))?;
    let mut head = [0u8; 12];
    if file
        .read_exact(&mut head)
        .map_err(|e| format!("cannot read source header {}: {e}", path.display()))
        .is_err()
    {
        return Ok(false);
    }
    Ok(&head[0..4] == b"RIFF" && &head[8..12] == b"WAVE")
}

/// One sample in little-endian source encoding, scaled to `[-1, 1]`.
pub fn decode_sample(format: u16, bits: u16, bytes: &[u8]) -> Result<f32, String> {
    match (format, bits) {
        (1, 16) => {
            let raw = i16::from_le_bytes(bytes[..2].try_into().expect("16-bit sample"));
            Ok(f32::from(raw) / 32_768.0)
        }
        (1, 24) => {
            let mut raw =
                i32::from(bytes[0]) | (i32::from(bytes[1]) << 8) | (i32::from(bytes[2]) << 16);
            if raw & 0x80_0000 != 0 {
                raw -= 0x100_0000;
            }
            Ok(raw as f32 / 8_388_608.0)
        }
        (3, 32) => Ok(f32::from_le_bytes(
            bytes[..4].try_into().expect("float sample"),
        )),
        _ => unreachable!("validate_coding checks the format and bit depth"),
    }
}

/// Decodes the whole data chunk of `wav` as interleaved f32 samples.
pub fn decode_wav_frames(path: &Path, wav: &WavFile) -> Result<Vec<f32>, String> {
    let mut file =
        File::open(path).map_err(|e| format!("cannot open source file {}: {e}", path.display()))?;
    let file_len = file
        .metadata()
        .map_err(|e| format!("cannot read {}: {e}", path.display()))?
        .len();
    if wav
        .data_start
        .checked_add(wav.data_bytes)
        .is_none_or(|end| end > file_len)
    {
        return Err(format!("{} has a truncated data chunk", path.display()));
    }
    file.seek(SeekFrom::Start(wav.data_start))
        .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    let mut raw = vec![0u8; wav.data_bytes as usize];
    file.read_exact(&mut raw)
        .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    let spb = usize::from(wav.bits / 8);
    let channels = usize::from(wav.channels);
    let frames = wav.data_bytes as usize / (channels * spb);
    let mut out = Vec::with_capacity(frames * channels);
    for f in 0..frames {
        for c in 0..channels {
            let base = (f * channels + c) * spb;
            out.push(decode_sample(wav.format, wav.bits, &raw[base..base + spb])?);
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    /// Encodes interleaved samples into a WAV body and returns the file bytes.
    fn wav_bytes(format: u16, bits: u16, channels: u16, rate: u32, interleaved: &[f32]) -> Vec<u8> {
        let block_align = channels * bits / 8;
        let body_len = interleaved.len() * usize::from(bits / 8);
        let mut out = Vec::with_capacity(44 + body_len);
        out.extend_from_slice(b"RIFF");
        out.extend_from_slice(&(36 + body_len as u32).to_le_bytes());
        out.extend_from_slice(b"WAVE");
        out.extend_from_slice(b"fmt ");
        out.extend_from_slice(&16u32.to_le_bytes());
        out.extend_from_slice(&format.to_le_bytes());
        out.extend_from_slice(&channels.to_le_bytes());
        out.extend_from_slice(&rate.to_le_bytes());
        out.extend_from_slice(&(rate * u32::from(block_align)).to_le_bytes());
        out.extend_from_slice(&block_align.to_le_bytes());
        out.extend_from_slice(&bits.to_le_bytes());
        out.extend_from_slice(b"data");
        out.extend_from_slice(&(body_len as u32).to_le_bytes());
        for &s in interleaved {
            match (format, bits) {
                (1, 16) => {
                    out.extend_from_slice(&((s.clamp(-1.0, 1.0) * 32_767.0) as i16).to_le_bytes())
                }
                (1, 24) => out.extend_from_slice(
                    &((s.clamp(-1.0, 1.0) * 8_388_607.0) as i32).to_le_bytes()[..3],
                ),
                (3, 32) => out.extend_from_slice(&s.to_le_bytes()),
                other => panic!("unsupported fixture coding {other:?}"),
            }
        }
        out
    }

    fn temp(label: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("carma_wav_{label}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn parses_and_decodes_16_and_24_bit_cleanly() {
        let dir = temp("read");
        let interleaved: Vec<f32> = [-1.0, 0.5, 0.25, -0.25].to_vec();
        let s16 = dir.join("s16.wav");
        std::fs::write(&s16, wav_bytes(1, 16, 2, 48_000, &interleaved)).unwrap();
        let s24 = dir.join("s24.wav");
        std::fs::write(&s24, wav_bytes(1, 24, 2, 48_000, &interleaved)).unwrap();

        for (file, tol) in [(&s16, 1e-3), (&s24, 1e-5)] {
            let wav = parse_wav(file).unwrap();
            assert_eq!(wav.sample_rate, 48_000);
            assert_eq!(wav.channels, 2);
            validate_coding(file, &wav).unwrap();
            let out = decode_wav_frames(file, &wav).unwrap();
            for (i, &got) in out.iter().enumerate() {
                assert!(
                    (got - interleaved[i % interleaved.len()]).abs() < tol,
                    "{file:?} sample {i}: {got}"
                );
            }
        }

        let bad = dir.join("bad.wav");
        std::fs::write(&bad, b"this is definitely not a wav file").unwrap();
        let err = parse_wav(&bad).unwrap_err();
        assert!(err.contains("is not a WAV file"), "got: {err}");

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn rejects_short_fmt_oversized_data_and_zero_rate() {
        let dir = temp("malformed");

        // Tiny file claiming u32::MAX data_bytes must fail before
        // attempting a 4 GiB allocation in decode_wav_frames.
        let mut oversized = wav_bytes(1, 24, 2, 48_000, &[]);
        oversized[40..44].copy_from_slice(&u32::MAX.to_le_bytes());
        let p_over = dir.join("oversized.wav");
        std::fs::write(&p_over, &oversized).unwrap();
        let wav = parse_wav(&p_over).unwrap();
        let err = decode_wav_frames(&p_over, &wav).unwrap_err();
        assert!(err.contains("truncated data chunk"), "got: {err}");

        // fmt chunk shorter than 16 bytes must be rejected.
        let mut short_fmt = wav_bytes(1, 24, 2, 48_000, &[]);
        short_fmt[16..20].copy_from_slice(&8u32.to_le_bytes());
        let p_short = dir.join("short_fmt.wav");
        std::fs::write(&p_short, &short_fmt).unwrap();
        let err = parse_wav(&p_short).unwrap_err();
        assert!(err.contains("malformed fmt chunk"), "got: {err}");

        // Sample rate 0 must be rejected by validate_coding.
        let zero_rate = wav_bytes(1, 24, 2, 0, &[0.0, 0.0]);
        let p_zero = dir.join("zero_rate.wav");
        std::fs::write(&p_zero, &zero_rate).unwrap();
        let wav = parse_wav(&p_zero).unwrap();
        let err = validate_coding(&p_zero, &wav).unwrap_err();
        assert!(err.contains("sample rate 0"), "got: {err}");

        std::fs::remove_dir_all(&dir).ok();
    }
}
