//! Bar-grid audio splitting (`carma audio split`) and region chopping
//! (`carma sound chop`): 48 kHz WAV inputs, exact frame regions, atomic
//! temp+sync+rename outputs and no source mutation.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use config::{BassSlice, BassTake, FileConfig};
use interfaces::SAMPLE_RATE;
use metronome::{ClickLine, ClickLineConfig, ClickTone};

use super::{stage_temp, sync_file, write_48k};

static SPLIT_TMP_SEQ: AtomicU64 = AtomicU64::new(0);

struct InputAudio {
    path: PathBuf,
    wav: wav::WavFile,
    frames: u64,
}

fn open_input_48k(path: &Path) -> Result<InputAudio, String> {
    let wav = wav::parse_wav(path)?;
    wav::validate_coding(path, &wav)?;
    if wav.sample_rate != SAMPLE_RATE {
        return Err(format!(
            "{} is {} Hz; split/chop requires 48 kHz audio",
            path.display(),
            wav.sample_rate
        ));
    }
    let bytes_per_frame = u64::from(wav.channels) * u64::from(wav.bits / 8);
    if bytes_per_frame == 0 || wav.data_bytes % bytes_per_frame != 0 {
        return Err(format!("{} has a malformed data chunk", path.display()));
    }
    let file_len = std::fs::metadata(path)
        .map_err(|e| format!("cannot read {}: {e}", path.display()))?
        .len();
    if wav
        .data_start
        .checked_add(wav.data_bytes)
        .is_none_or(|end| end > file_len)
    {
        return Err(format!("{} has a truncated data chunk", path.display()));
    }
    let frames = wav.data_bytes / bytes_per_frame;
    Ok(InputAudio {
        path: path.to_path_buf(),
        wav,
        frames,
    })
}

fn line_from_maps(
    tempo: &[interfaces::TempoChange],
    meter: &[interfaces::MeterChange],
) -> Result<ClickLine, String> {
    let bpm = tempo.first().map(|t| t.bpm).unwrap_or(120.0);
    let numerator = meter.first().map(|m| m.numerator).unwrap_or(4);
    let tone = ClickTone {
        frequency_hz: 440.0,
        gain: 0.0,
    };
    ClickLine::from_maps(
        ClickLineConfig {
            enabled: false,
            count_off_bars: 0,
            bpm,
            numerator,
            count_off: tone,
            first_beat: tone,
            other_beats: tone,
        },
        tempo,
        meter,
    )
}

struct SliceSpan {
    bar_start: u64,
    bar_end: u64,
    start_frame: u64,
    end_frame: u64,
}

fn slice_spans(
    line: &ClickLine,
    total_frames: u64,
    bars_per_slice: u64,
) -> Result<Vec<SliceSpan>, String> {
    if bars_per_slice == 0 {
        return Err("--bar must be at least 1".into());
    }
    if total_frames == 0 {
        return Err("input has no frames".into());
    }
    let mut bar_starts: Vec<u64> = Vec::new();
    let mut bar = 1u64;
    loop {
        let frame = line.frame_at_bar_beat(bar, 1, None)?;
        if frame >= total_frames {
            break;
        }
        bar_starts.push(frame);
        bar += 1;
    }
    if bar_starts.is_empty() {
        return Err("input has no frames".into());
    }
    let total_bars = bar_starts.len() as u64;
    let mut out = Vec::new();
    let mut start_bar = 1u64;
    while start_bar <= total_bars {
        let end_bar = (start_bar + bars_per_slice - 1).min(total_bars);
        let start_frame = bar_starts[(start_bar - 1) as usize];
        let end_frame = if end_bar < total_bars {
            bar_starts[end_bar as usize]
        } else {
            total_frames
        };
        out.push(SliceSpan {
            bar_start: start_bar,
            bar_end: end_bar,
            start_frame,
            end_frame,
        });
        start_bar = end_bar + 1;
    }
    Ok(out)
}

fn write_pcm24_file(
    target: &Path,
    channels: u16,
    sample_rate: u32,
    body: &[u8],
) -> Result<(), String> {
    let data_len = u32::try_from(body.len()).map_err(|_| {
        format!(
            "cannot write {}: WAV 4 GiB RIFF size limit exceeded",
            target.display()
        )
    })?;
    let riff_size = 36u32.checked_add(data_len).ok_or_else(|| {
        format!(
            "cannot write {}: WAV 4 GiB RIFF size limit exceeded",
            target.display()
        )
    })?;
    let block_align = channels * 3;
    let byte_rate = sample_rate
        .checked_mul(u32::from(block_align))
        .ok_or_else(|| {
            format!(
                "cannot write {}: invalid WAV header sizes",
                target.display()
            )
        })?;
    let mut file =
        File::create(target).map_err(|e| format!("cannot write {}: {e}", target.display()))?;
    let written = (|| -> std::io::Result<()> {
        file.write_all(b"RIFF")?;
        file.write_all(&riff_size.to_le_bytes())?;
        file.write_all(b"WAVE")?;
        file.write_all(b"fmt ")?;
        file.write_all(&16u32.to_le_bytes())?;
        file.write_all(&1u16.to_le_bytes())?;
        file.write_all(&channels.to_le_bytes())?;
        file.write_all(&sample_rate.to_le_bytes())?;
        file.write_all(&byte_rate.to_le_bytes())?;
        file.write_all(&block_align.to_le_bytes())?;
        file.write_all(&24u16.to_le_bytes())?;
        file.write_all(b"data")?;
        file.write_all(&data_len.to_le_bytes())?;
        file.write_all(body)?;
        file.sync_all()
    })();
    if let Err(e) = written {
        let _ = std::fs::remove_file(target);
        return Err(format!("cannot write {}: {e}", target.display()));
    }
    Ok(())
}

fn write_region_wav(
    audio: &InputAudio,
    start_frame: u64,
    end_frame: u64,
    target: &Path,
) -> Result<(), String> {
    if let Some(parent) = target.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("create {}: {e}", parent.display()))?;
        }
    }
    if audio.wav.format == 1 && audio.wav.bits == 24 {
        let block_align = u64::from(audio.wav.channels) * 3;
        let offset = audio
            .wav
            .data_start
            .checked_add(start_frame.saturating_mul(block_align))
            .ok_or_else(|| "region offset overflow".to_string())?;
        let len = end_frame
            .saturating_sub(start_frame)
            .saturating_mul(block_align);
        let len_usize = usize::try_from(len).map_err(|_| "region too large".to_string())?;
        let mut file = File::open(&audio.path)
            .map_err(|e| format!("cannot open source file {}: {e}", audio.path.display()))?;
        file.seek(SeekFrom::Start(offset))
            .map_err(|e| format!("cannot read {}: {e}", audio.path.display()))?;
        let mut body = vec![0u8; len_usize];
        file.read_exact(&mut body)
            .map_err(|e| format!("cannot read {}: {e}", audio.path.display()))?;
        write_pcm24_file(target, audio.wav.channels, audio.wav.sample_rate, &body)
    } else {
        let all = wav::decode_wav_frames(&audio.path, &audio.wav)?;
        let ch = usize::from(audio.wav.channels);
        let start = usize::try_from(start_frame).map_err(|_| "region too large".to_string())?;
        let end = usize::try_from(end_frame).map_err(|_| "region too large".to_string())?;
        if end.saturating_mul(ch) > all.len() {
            return Err("region exceeds audio frames".into());
        }
        write_48k(target, &all[start * ch..end * ch], audio.wav.channels)?;
        sync_file(target)?;
        Ok(())
    }
}

fn temp_beside(target: &Path) -> PathBuf {
    let name = target
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("slice.wav");
    let seq = SPLIT_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let parent = target
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    parent.join(format!(".{name}.tmp.{}.{seq}", std::process::id()))
}

/// Splits a standalone 48 kHz WAV into `<stem>_bar_x.wav` (single bar) or
/// `<stem>_bar_x_to_y.wav` (multi-bar) files beside the input using a fixed
/// 4/4 grid at `bpm`. Existing targets are refused before any new file is
/// written; failures clean partial temp files.
pub fn split_standalone(
    input: &Path,
    bars_per_slice: u64,
    bpm: f64,
) -> Result<Vec<PathBuf>, String> {
    if !bpm.is_finite() || bpm <= 0.0 {
        return Err(format!("--bpm must be a positive finite number, got {bpm}"));
    }
    let audio = open_input_48k(input)?;
    let tempo = [interfaces::TempoChange { at_beat: 0, bpm }];
    let meter = [interfaces::MeterChange {
        at_beat: 0,
        numerator: 4,
    }];
    let line = line_from_maps(&tempo, &meter)?;
    let spans = slice_spans(&line, audio.frames, bars_per_slice)?;
    let stem = input
        .file_stem()
        .and_then(|s| s.to_str())
        .ok_or_else(|| format!("cannot split {}: no file name", input.display()))?;
    let parent = input
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let mut targets = Vec::with_capacity(spans.len());
    for span in &spans {
        let bar_suffix = if span.bar_start == span.bar_end {
            span.bar_start.to_string()
        } else {
            format!("{}_to_{}", span.bar_start, span.bar_end)
        };
        let target = parent.join(format!("{stem}_bar_{bar_suffix}.wav"));
        if target.exists() {
            return Err(format!("split target {} already exists", target.display()));
        }
        targets.push(target);
    }

    let mut created: Vec<PathBuf> = Vec::new();
    for (span, target) in spans.iter().zip(&targets) {
        let tmp = temp_beside(target);
        if let Err(e) = write_region_wav(&audio, span.start_frame, span.end_frame, &tmp) {
            let _ = std::fs::remove_file(&tmp);
            for p in &created {
                let _ = std::fs::remove_file(p);
            }
            return Err(e);
        }
        if let Err(e) = std::fs::rename(&tmp, target) {
            let _ = std::fs::remove_file(&tmp);
            for p in &created {
                let _ = std::fs::remove_file(p);
            }
            return Err(format!("rename {}: {e}", target.display()));
        }
        created.push(target.clone());
    }
    Ok(targets)
}

fn resolve_project_input(input: &str) -> Result<PathBuf, String> {
    let path = Path::new(input);
    if path.is_file() {
        return Ok(path.to_path_buf());
    }
    match config::library::get_audio(input) {
        Ok(entry) => Ok(config::library::audio_file(&entry)),
        Err(e) => Err(format!("cannot open source {input}: {e}")),
    }
}

/// Splits a WAV path or global audio id into project-local bass-take sources
/// under `<project>/media/bass/` using the project tempo/meter maps.
pub fn split_project(
    config_path: &Path,
    input: &str,
    bars_per_slice: u64,
    date: &str,
) -> Result<Vec<BassTake>, String> {
    let config = FileConfig::open(config_path).map_err(|e| format!("read project: {e}"))?;
    let tempo = config.tempo_map();
    let meter = config.meter_map();
    let line = line_from_maps(&tempo, &meter)?;
    let input_path = resolve_project_input(input)?;
    let audio = open_input_48k(&input_path)?;
    let spans = slice_spans(&line, audio.frames, bars_per_slice)?;
    let slices: Vec<BassSlice> = spans
        .iter()
        .map(|span| BassSlice {
            bar_start: span.bar_start,
            bar_end: span.bar_end,
            sample_rate: u64::from(audio.wav.sample_rate),
            channels: u64::from(audio.wav.channels),
            frames: span.end_frame - span.start_frame,
        })
        .collect();
    config::commit_bass_takes(config_path, date, &slices, |tmp, idx| {
        let span = &spans[idx];
        write_region_wav(&audio, span.start_frame, span.end_frame, tmp)
    })
    .map_err(|e| e.to_string())
}

/// Chops `[start, end)` frames out of a global 48 kHz audio into a new sound
/// WAV under `lib/sounds/` and registers it as a global sound (`gain: 1.0`,
/// no note). The source audio/catalog is never modified.
pub fn chop_sound(
    audio_id: &str,
    name: &str,
    start: u64,
    end: u64,
    explicit_id: Option<&str>,
) -> Result<config::library::SoundEntry, String> {
    if name.is_empty() {
        return Err("sound name must be non-empty".into());
    }
    let slug = config::slugify(name);
    if slug.is_empty() {
        return Err(format!("sound name {name:?} has no valid id characters"));
    }
    let entry = config::library::get_audio(audio_id).map_err(|e| e.to_string())?;
    let audio_path = config::library::audio_file(&entry);
    let audio = open_input_48k(&audio_path)?;
    if start >= end {
        return Err(format!(
            "invalid region for audio {audio_id}: start {start} must be < end {end}"
        ));
    }
    if end > audio.frames {
        return Err(format!(
            "invalid region for audio {audio_id}: end {end} exceeds frames {}",
            audio.frames
        ));
    }
    let dir = config::sounds_dir();
    std::fs::create_dir_all(&dir).map_err(|e| format!("create {}: {e}", dir.display()))?;
    let temp = stage_temp(&dir);
    if let Err(e) = write_region_wav(&audio, start, end, &temp) {
        let _ = std::fs::remove_file(&temp);
        return Err(e);
    }
    let facts = config::library::LibraryFacts {
        sample_rate: SAMPLE_RATE,
        channels: audio.wav.channels,
        frames: end - start,
    };
    let desired = format!("{slug}.wav");
    match config::library::add_sound_from_temp(name, explicit_id, &temp, &desired, facts, 1.0, None)
    {
        Ok(sound) => Ok(sound),
        Err(e) => {
            let _ = std::fs::remove_file(&temp);
            Err(e.to_string())
        }
    }
}
