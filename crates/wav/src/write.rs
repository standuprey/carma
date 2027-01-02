//! Shared 24-bit PCM WAV write side: canonical 44-byte RIFF header, the same
//! clamp/quantize convention as `recorder::WavRecorder`, fsync, and a
//! temp-beside-target atomic replacement helper.

use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

static TMP_SEQ: AtomicU64 = AtomicU64::new(0);

/// Returns a unique hidden temp path in `target`'s directory, preserving the
/// target file name. Shared by atomic writers and the split/chop pipeline.
pub fn temp_beside(target: &Path) -> PathBuf {
    let name = target.file_name().and_then(|n| n.to_str()).unwrap_or("wav");
    let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let parent = target
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    parent.join(format!(".{name}.tmp.{}.{seq}", std::process::id()))
}

fn pcm24_header(
    target: &Path,
    channels: u16,
    sample_rate: u32,
    data_len: u32,
) -> Result<[u8; 44], String> {
    let riff_size = 36u32.checked_add(data_len).ok_or_else(|| {
        format!(
            "cannot write {}: WAV 4 GiB RIFF size limit exceeded",
            target.display()
        )
    })?;
    let block_align = channels.checked_mul(3).ok_or_else(|| {
        format!(
            "cannot write {}: invalid WAV header sizes",
            target.display()
        )
    })?;
    let byte_rate = sample_rate
        .checked_mul(u32::from(block_align))
        .ok_or_else(|| {
            format!(
                "cannot write {}: invalid WAV header sizes",
                target.display()
            )
        })?;
    let mut header = [0u8; 44];
    let mut off = 0usize;
    let mut put = |bytes: &[u8]| {
        header[off..off + bytes.len()].copy_from_slice(bytes);
        off += bytes.len();
    };
    put(b"RIFF");
    put(&riff_size.to_le_bytes());
    put(b"WAVE");
    put(b"fmt ");
    put(&16u32.to_le_bytes());
    put(&1u16.to_le_bytes());
    put(&channels.to_le_bytes());
    put(&sample_rate.to_le_bytes());
    put(&byte_rate.to_le_bytes());
    put(&block_align.to_le_bytes());
    put(&24u16.to_le_bytes());
    put(b"data");
    put(&data_len.to_le_bytes());
    Ok(header)
}

fn data_len_for(target: &Path, bytes: usize) -> Result<u32, String> {
    u32::try_from(bytes).map_err(|_| {
        format!(
            "cannot write {}: WAV 4 GiB RIFF size limit exceeded",
            target.display()
        )
    })
}

fn write_pcm24_raw(
    target: &Path,
    channels: u16,
    sample_rate: u32,
    data_len: u32,
    mut write_body: impl FnMut(&mut dyn Write) -> std::io::Result<()>,
) -> Result<(), String> {
    let header = pcm24_header(target, channels, sample_rate, data_len)?;
    let written = (|| -> std::io::Result<()> {
        let file = File::create(target)?;
        let mut writer = BufWriter::new(file);
        writer.write_all(&header)?;
        write_body(&mut writer)?;
        writer.flush()?;
        writer.get_ref().sync_all()?;
        Ok(())
    })();
    if let Err(e) = written {
        let _ = std::fs::remove_file(target);
        return Err(format!("cannot write {}: {e}", target.display()));
    }
    Ok(())
}

/// Writes interleaved f32 `samples` as a canonical 24-bit PCM WAV at `path`,
/// fsyncing the file before returning. Parent folders are not created.
pub fn write_pcm24_file(
    path: &Path,
    samples: &[f32],
    channels: u16,
    sample_rate: u32,
) -> Result<(), String> {
    if channels == 0 || !samples.len().is_multiple_of(usize::from(channels)) {
        return Err(format!(
            "cannot write {}: sample count is not frame-aligned",
            path.display()
        ));
    }
    let data_len = data_len_for(path, samples.len().saturating_mul(3))?;
    write_pcm24_raw(path, channels, sample_rate, data_len, |writer| {
        for &sample in samples {
            let scaled = (f64::from(sample).clamp(-1.0, 1.0) * 8_388_607.0) as i32;
            writer.write_all(&scaled.to_le_bytes()[..3])?;
        }
        Ok(())
    })
}

/// Writes an already-encoded 24-bit PCM body with a canonical header at
/// `path`, fsyncing the file before returning. Used by region slicing to copy
/// 24-bit source frames byte-for-byte.
pub fn write_pcm24_body(
    path: &Path,
    channels: u16,
    sample_rate: u32,
    body: &[u8],
) -> Result<(), String> {
    let data_len = data_len_for(path, body.len())?;
    write_pcm24_raw(path, channels, sample_rate, data_len, |writer| {
        writer.write_all(body)
    })
}

/// Writes `samples` to a temp file beside `path`, fsyncs, and renames over
/// `path`. On failure the temp is removed and any existing `path` is left
/// untouched.
pub fn write_pcm24_atomic(
    path: &Path,
    samples: &[f32],
    channels: u16,
    sample_rate: u32,
) -> Result<(), String> {
    let tmp = temp_beside(path);
    if let Err(e) = write_pcm24_file(&tmp, samples, channels, sample_rate) {
        let _ = std::fs::remove_file(&tmp);
        return Err(e.replace(&tmp.display().to_string(), &path.display().to_string()));
    }
    if let Err(e) = std::fs::rename(&tmp, path) {
        let _ = std::fs::remove_file(&tmp);
        return Err(format!("cannot write {}: {e}", path.display()));
    }
    Ok(())
}
