//! WAV helpers exposed to the desktop webview: waveform/duration inspection
//! and applying `carma wav apply` to a new output file.

use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

use serde::Serialize;
use serde_json::{json, Value};

use crate::bridge;

static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WavInfo {
    pub waveform: String,
    pub duration: String,
    pub duration_seconds: f64,
    pub frames: u64,
    pub sample_rate: u32,
    pub channels: u16,
}

fn format_duration(seconds: f64) -> String {
    let total = if seconds.is_finite() && seconds > 0.0 {
        seconds.round() as u64
    } else {
        0
    };
    format!("{}:{:02}", total / 60, total % 60)
}

fn waveform_path(samples: &[f32], channels: usize) -> String {
    const COLUMNS: usize = 120;
    if channels == 0 || samples.is_empty() {
        return "M0 12 L120 12".to_string();
    }
    let frames = samples.len() / channels;
    if frames == 0 {
        return "M0 12 L120 12".to_string();
    }
    let mut bounds: Vec<(f32, f32)> = Vec::with_capacity(COLUMNS);
    let mut peak = 0.0f32;
    for col in 0..COLUMNS {
        let start = col * frames / COLUMNS;
        let mut end = (col + 1) * frames / COLUMNS;
        if end <= start {
            end = (start + 1).min(frames);
        }
        let mut lo = f32::INFINITY;
        let mut hi = f32::NEG_INFINITY;
        for frame in start..end {
            let mut sum = 0.0f32;
            for ch in 0..channels {
                sum += samples[frame * channels + ch];
            }
            let value = sum / channels as f32;
            lo = lo.min(value);
            hi = hi.max(value);
        }
        if !lo.is_finite() || !hi.is_finite() {
            lo = 0.0;
            hi = 0.0;
        }
        peak = peak.max(lo.abs()).max(hi.abs());
        bounds.push((lo, hi));
    }
    if peak <= 1e-6 {
        return "M0 12 L120 12".to_string();
    }
    let mut path = String::new();
    for (col, (lo, hi)) in bounds.iter().enumerate() {
        let x = (col as f64 + 0.5) * 120.0 / COLUMNS as f64;
        let y_top = 12.0 - f64::from(*hi / peak) * 10.0;
        let y_bot = 12.0 - f64::from(*lo / peak) * 10.0;
        if col == 0 {
            path.push_str(&format!("M{x:.2} {y_bot:.2}"));
        } else {
            path.push_str(&format!(" L{x:.2} {y_bot:.2}"));
        }
        path.push_str(&format!(" L{x:.2} {y_top:.2}"));
    }
    path
}

pub fn info_for_path(path: &Path) -> Result<WavInfo, String> {
    let parsed = wav::parse_wav(path)?;
    wav::validate_coding(path, &parsed)?;
    let samples = wav::decode_wav_frames(path, &parsed)?;
    let channels = usize::from(parsed.channels);
    let frames = if channels > 0 {
        (samples.len() / channels) as u64
    } else {
        0
    };
    let duration_seconds = if parsed.sample_rate > 0 {
        frames as f64 / f64::from(parsed.sample_rate)
    } else {
        0.0
    };
    Ok(WavInfo {
        waveform: waveform_path(&samples, channels),
        duration: format_duration(duration_seconds),
        duration_seconds,
        frames,
        sample_rate: parsed.sample_rate,
        channels: parsed.channels,
    })
}

#[tauri::command]
pub fn wav_info(path: String) -> Result<WavInfo, String> {
    let resolved = bridge::expand_path(&path)?;
    info_for_path(&resolved)
}

#[derive(Debug, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WavApplyRequest {
    src: Option<String>,
    dst: Option<String>,
    ops: Option<Value>,
    ops_path: Option<String>,
    media: Option<String>,
    waveform: Option<String>,
    duration_seconds: Option<f64>,
}

#[tauri::command]
pub fn wav_apply(request: WavApplyRequest) -> Result<Value, String> {
    let src = request
        .src
        .or(request.media)
        .ok_or_else(|| "wav_apply needs a source WAV".to_string())?;
    let dst = request
        .dst
        .ok_or_else(|| "wav_apply needs a destination WAV".to_string())?;
    let src_path = bridge::expand_path(&src)?;
    let dst_path = bridge::expand_path(&dst)?;
    let ops_path_arg = request.ops_path.clone();
    let temp_ops = if ops_path_arg.is_some() {
        None
    } else {
        let ops = request
            .ops
            .ok_or_else(|| "wav_apply needs an ops document".to_string())?;
        let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "carma-wav-ops-{}-{seq}.json",
            std::process::id()
        ));
        std::fs::write(&path, serde_json::to_string(&ops).map_err(|e| e.to_string())?)
            .map_err(|e| format!("write ops file {}: {e}", path.display()))?;
        Some(path)
    };
    let ops_arg = match ops_path_arg {
        Some(path) => std::path::PathBuf::from(path),
        None => match temp_ops.clone() {
            Some(path) => path,
            None => return Err("wav_apply needs an ops document".to_string()),
        },
    };
    let result = bridge::run_cli(
        &[
            "wav".to_string(),
            "apply".to_string(),
            src_path.display().to_string(),
            dst_path.display().to_string(),
            ops_arg.display().to_string(),
        ],
        false,
    );
    if let Some(temp) = temp_ops {
        let _ = std::fs::remove_file(temp);
    }
    let summary = result?;
    let info = info_for_path(&dst_path)?;
    let _ = (request.waveform, request.duration_seconds);
    Ok(json!({
        "dst": summary.get("dst").cloned().unwrap_or(json!(dst_path.display().to_string())),
        "frames": info.frames,
        "sampleRate": info.sample_rate,
        "channels": info.channels,
        "waveform": info.waveform,
        "duration": info.duration,
        "durationSeconds": info.duration_seconds,
    }))
}
