//! Deterministic waveform ops over sample-frame regions: parse an ops JSON
//! document, apply the core v1 shaping ops with named-result refs, and write
//! the final 24-bit PCM output atomically.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::dsp;
use crate::expr::{self, Expr, Vars};
use crate::{decode_wav_frames, parse_wav, validate_coding, write_pcm24_atomic};

/// What [`apply_ops`] wrote.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApplySummary {
    pub dst: PathBuf,
    pub frames: u64,
    pub sample_rate: u32,
    pub channels: u16,
}

#[derive(Debug, Clone)]
enum Region {
    Frames { start: u64, end: u64 },
    Ref(String),
}

#[derive(Debug, Clone)]
enum OpKind {
    Gain(f64),
    Normalize(f64),
    Fade {
        out: bool,
    },
    Trim,
    Reverse,
    Slice,
    Mix {
        source: String,
        gain: f64,
    },
    Replace {
        source: String,
    },
    PitchShift {
        semitones: f64,
        preserve_duration: bool,
    },
    TimeStretch(f64),
    Fn(Expr),
}

#[derive(Debug, Clone)]
struct ParsedOp {
    name: Option<String>,
    region: Region,
    kind: OpKind,
}

fn same_file(src: &Path, dst: &Path) -> Result<bool, String> {
    let src_canon = std::fs::canonicalize(src)
        .map_err(|e| format!("cannot open source file {}: {e}", src.display()))?;
    if dst.exists() {
        if let Ok(dst_canon) = std::fs::canonicalize(dst) {
            if src_canon == dst_canon {
                return Ok(true);
            }
        }
    }
    if let (Some(parent), Some(name)) = (dst.parent(), dst.file_name()) {
        let parent = if parent.as_os_str().is_empty() {
            Path::new(".")
        } else {
            parent
        };
        if let Ok(parent_canon) = std::fs::canonicalize(parent) {
            if src_canon == parent_canon.join(name) {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

fn parse_region(value: &Value, idx: usize) -> Result<Region, String> {
    let err = |msg: &str| format!("op[{idx}]: invalid region: {msg}");
    let obj = value
        .as_object()
        .ok_or_else(|| err("region must be an object"))?;
    if obj.contains_key("ref") {
        if obj.len() != 1 {
            return Err(err("ref region must not carry start/end"));
        }
        let name = obj
            .get("ref")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| err("ref must be a non-empty string"))?;
        return Ok(Region::Ref(name.to_string()));
    }
    if obj.len() != 2 || !obj.contains_key("start") || !obj.contains_key("end") {
        return Err(err("region needs {start,end} frames or ref"));
    }
    let start = obj
        .get("start")
        .and_then(Value::as_u64)
        .ok_or_else(|| err("start must be a non-negative integer frame"))?;
    let end = obj
        .get("end")
        .and_then(Value::as_u64)
        .ok_or_else(|| err("end must be a non-negative integer frame"))?;
    if start >= end {
        return Err(format!(
            "op[{idx}]: invalid region: start {start} must be < end {end}"
        ));
    }
    Ok(Region::Frames { start, end })
}

fn check_only_params(
    params: &serde_json::Map<String, Value>,
    allowed: &[&str],
    idx: usize,
) -> Result<(), String> {
    for key in params.keys() {
        if !allowed.contains(&key.as_str()) {
            return Err(format!("op[{idx}]: unknown param \"{key}\""));
        }
    }
    Ok(())
}

fn parse_source_ref(
    params: &serde_json::Map<String, Value>,
    op_name: &str,
    idx: usize,
) -> Result<String, String> {
    let err = |msg: &str| format!("op[{idx}]: {msg}");
    let source = params
        .get("source")
        .ok_or_else(|| {
            err(&format!(
                "{op_name} requires params.source {{\"ref\":\"<name>\"}}"
            ))
        })?
        .as_object()
        .ok_or_else(|| err("source must be an object {{\"ref\":\"<name>\"}}"))?;
    if source.len() != 1 || !source.contains_key("ref") {
        return Err(err("source must be {{\"ref\":\"<name>\"}}"));
    }
    source
        .get("ref")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .ok_or_else(|| err("source ref must be a non-empty string"))
}

fn parse_op(
    value: &Value,
    idx: usize,
    seen_names: &mut HashSet<String>,
) -> Result<ParsedOp, String> {
    let err = |msg: String| format!("op[{idx}]: {msg}");
    let obj = value
        .as_object()
        .ok_or_else(|| err("operation must be an object".into()))?;
    for key in obj.keys() {
        if !matches!(key.as_str(), "op" | "region" | "params" | "name") {
            return Err(err(format!("unknown field \"{key}\"")));
        }
    }
    let op_name = obj
        .get("op")
        .and_then(Value::as_str)
        .ok_or_else(|| err("missing string \"op\"".into()))?;
    let region_value = obj
        .get("region")
        .ok_or_else(|| err("missing \"region\"".into()))?;
    let region = parse_region(region_value, idx)?;
    let name = match obj.get("name") {
        None => None,
        Some(Value::String(s)) if !s.is_empty() => {
            if !seen_names.insert(s.clone()) {
                return Err(format!("op[{idx}]: duplicate name \"{s}\""));
            }
            Some(s.clone())
        }
        Some(Value::String(_)) => return Err(err("name must be non-empty".into())),
        Some(_) => return Err(err("name must be a string".into())),
    };
    let empty = serde_json::Map::new();
    let params = match obj.get("params") {
        None => &empty,
        Some(Value::Object(map)) => map,
        Some(_) => return Err(err("params must be an object".into())),
    };
    let kind = match op_name {
        "gain" => {
            check_only_params(params, &["gain"], idx)?;
            let gain = params
                .get("gain")
                .and_then(Value::as_f64)
                .filter(|v| v.is_finite())
                .ok_or_else(|| err("gain requires a finite numeric \"gain\"".into()))?;
            OpKind::Gain(gain)
        }
        "normalize" => {
            check_only_params(params, &["peak"], idx)?;
            let peak = match params.get("peak") {
                None => 1.0,
                Some(v) => v
                    .as_f64()
                    .filter(|p| p.is_finite() && *p > 0.0 && *p <= 1.0)
                    .ok_or_else(|| err("peak must be a finite number in (0,1]".into()))?,
            };
            OpKind::Normalize(peak)
        }
        "fade" => {
            check_only_params(params, &["direction"], idx)?;
            let direction = params
                .get("direction")
                .and_then(Value::as_str)
                .ok_or_else(|| err("fade requires \"direction\" of \"in\" or \"out\"".into()))?;
            let out = match direction {
                "in" => false,
                "out" => true,
                other => {
                    return Err(err(format!(
                        "direction must be \"in\" or \"out\", got \"{other}\""
                    )))
                }
            };
            OpKind::Fade { out }
        }
        "trim" => {
            check_only_params(params, &[], idx)?;
            OpKind::Trim
        }
        "reverse" => {
            check_only_params(params, &[], idx)?;
            OpKind::Reverse
        }
        "slice" => {
            check_only_params(params, &[], idx)?;
            if name.is_none() {
                return Err(err("slice requires a non-empty \"name\"".into()));
            }
            OpKind::Slice
        }
        "mix" => {
            check_only_params(params, &["source", "gain"], idx)?;
            let source = parse_source_ref(params, op_name, idx)?;
            let gain = match params.get("gain") {
                None => 1.0,
                Some(v) => v
                    .as_f64()
                    .filter(|g| g.is_finite())
                    .ok_or_else(|| err("gain must be a finite number".into()))?,
            };
            OpKind::Mix { source, gain }
        }
        "replace" => {
            check_only_params(params, &["source"], idx)?;
            OpKind::Replace {
                source: parse_source_ref(params, op_name, idx)?,
            }
        }
        "pitch-shift" => {
            check_only_params(params, &["semitones", "preserve_duration"], idx)?;
            let semitones = params
                .get("semitones")
                .and_then(Value::as_f64)
                .filter(|v| v.is_finite())
                .ok_or_else(|| err("pitch-shift requires finite numeric \"semitones\"".into()))?;
            let preserve_duration = match params.get("preserve_duration") {
                None => true,
                Some(Value::Bool(value)) => *value,
                Some(_) => return Err(err("preserve_duration must be a boolean".into())),
            };
            OpKind::PitchShift {
                semitones,
                preserve_duration,
            }
        }
        "time-stretch" => {
            check_only_params(params, &["factor"], idx)?;
            let factor = params
                .get("factor")
                .and_then(Value::as_f64)
                .filter(|v| v.is_finite() && *v > 0.0)
                .ok_or_else(|| err("factor must be a finite number > 0".into()))?;
            OpKind::TimeStretch(factor)
        }
        "fn" => {
            check_only_params(params, &["expr"], idx)?;
            let source = params
                .get("expr")
                .and_then(Value::as_str)
                .ok_or_else(|| err("fn requires string \"expr\"".into()))?;
            OpKind::Fn(expr::compile(source, idx)?)
        }
        other => return Err(format!("op[{idx}]: unknown op \"{other}\"")),
    };
    Ok(ParsedOp { name, region, kind })
}

fn parse_document(text: &str) -> Result<Vec<ParsedOp>, String> {
    let root: Value = serde_json::from_str(text).map_err(|e| format!("invalid ops JSON: {e}"))?;
    let obj = root
        .as_object()
        .ok_or_else(|| "invalid ops document: root must be an object".to_string())?;
    for key in obj.keys() {
        if key != "ops" {
            return Err(format!("invalid ops document: unknown field \"{key}\""));
        }
    }
    let ops = obj
        .get("ops")
        .and_then(Value::as_array)
        .ok_or_else(|| "invalid ops document: missing \"ops\" array".to_string())?;
    let mut seen_names = HashSet::new();
    let mut parsed = Vec::with_capacity(ops.len());
    for (idx, value) in ops.iter().enumerate() {
        parsed.push(parse_op(value, idx, &mut seen_names)?);
    }
    Ok(parsed)
}

fn frame_bounds(idx: usize, start: u64, end: u64, frames: usize) -> Result<(usize, usize), String> {
    let start =
        usize::try_from(start).map_err(|_| format!("op[{idx}]: region start out of range"))?;
    let end = usize::try_from(end).map_err(|_| format!("op[{idx}]: region end out of range"))?;
    if start >= end || end > frames {
        return Err(format!(
            "op[{idx}]: region {start}..{end} is outside 0..{frames} frames"
        ));
    }
    Ok((start, end))
}

fn apply_slice(
    idx: usize,
    name: &str,
    region: &Region,
    current: &[f32],
    channels: usize,
    names: &mut HashMap<String, Vec<f32>>,
) -> Result<(), String> {
    let (start, end, source): (usize, usize, &[f32]) = match region {
        Region::Ref(ref_name) => {
            let named = names
                .get(ref_name)
                .ok_or_else(|| format!("op[{idx}]: unknown region ref \"{ref_name}\""))?;
            (0, named.len() / channels, named.as_slice())
        }
        Region::Frames { start, end } => {
            let (start, end) = frame_bounds(idx, *start, *end, current.len() / channels)?;
            (start, end, current)
        }
    };
    let extracted = source[start * channels..end * channels].to_vec();
    names.insert(name.to_string(), extracted);
    Ok(())
}

fn apply_parsed(
    ops: &[ParsedOp],
    mut current: Vec<f32>,
    channels: usize,
    sample_rate: u32,
) -> Result<Vec<f32>, String> {
    let mut names: HashMap<String, Vec<f32>> = HashMap::new();
    for (idx, op) in ops.iter().enumerate() {
        if matches!(op.kind, OpKind::Slice) {
            let name = op.name.as_deref().expect("slice is parsed with a name");
            apply_slice(idx, name, &op.region, &current, channels, &mut names)?;
            continue;
        }
        let (start, end) = match &op.region {
            Region::Ref(name) => {
                let named = names
                    .get(name)
                    .cloned()
                    .ok_or_else(|| format!("op[{idx}]: unknown region ref \"{name}\""))?;
                let frames = named.len() / channels;
                current = named;
                (0usize, frames)
            }
            Region::Frames { start, end } => {
                frame_bounds(idx, *start, *end, current.len() / channels)?
            }
        };
        let sample_start = start * channels;
        let sample_end = end * channels;
        match &op.kind {
            OpKind::Gain(gain) => {
                let gain = *gain as f32;
                for sample in &mut current[sample_start..sample_end] {
                    *sample *= gain;
                }
            }
            OpKind::Normalize(peak) => {
                let max_abs = current[sample_start..sample_end]
                    .iter()
                    .fold(0.0f32, |max, sample| max.max(sample.abs()));
                if max_abs > 0.0 {
                    let scale = *peak as f32 / max_abs;
                    for sample in &mut current[sample_start..sample_end] {
                        *sample *= scale;
                    }
                }
            }
            OpKind::Fade { out } => {
                let frames = end - start;
                for frame in start..end {
                    let progress = if frames <= 1 {
                        1.0f32
                    } else {
                        (frame - start) as f32 / (frames - 1) as f32
                    };
                    let factor = if *out { 1.0 - progress } else { progress };
                    for channel in 0..channels {
                        current[frame * channels + channel] *= factor;
                    }
                }
            }
            OpKind::Trim => {
                current = current[sample_start..sample_end].to_vec();
            }
            OpKind::Reverse => {
                let frames = end - start;
                for offset in 0..frames / 2 {
                    let left = (start + offset) * channels;
                    let right = (end - 1 - offset) * channels;
                    for channel in 0..channels {
                        current.swap(left + channel, right + channel);
                    }
                }
            }
            OpKind::Mix { source, gain } => {
                let src = names
                    .get(source)
                    .ok_or_else(|| format!("op[{idx}]: unknown source ref \"{source}\""))?
                    .clone();
                let gain = *gain as f32;
                let frames = (end - start).min(src.len() / channels);
                for frame in 0..frames {
                    for channel in 0..channels {
                        current[(start + frame) * channels + channel] +=
                            src[frame * channels + channel] * gain;
                    }
                }
            }
            OpKind::Replace { source } => {
                let src = names
                    .get(source)
                    .ok_or_else(|| format!("op[{idx}]: unknown source ref \"{source}\""))?
                    .clone();
                let mut next =
                    Vec::with_capacity(sample_start + src.len() + current.len() - sample_end);
                next.extend_from_slice(&current[..sample_start]);
                next.extend_from_slice(&src);
                next.extend_from_slice(&current[sample_end..]);
                current = next;
            }
            OpKind::PitchShift {
                semitones,
                preserve_duration,
            } => {
                let frames = end - start;
                let shifted = dsp::pitch_shift(
                    &current[sample_start..sample_end],
                    channels,
                    frames,
                    *semitones,
                    *preserve_duration,
                    idx,
                )?;
                if *preserve_duration {
                    current[sample_start..sample_end].copy_from_slice(&shifted);
                } else {
                    let new_frames = shifted.len() / channels;
                    let total_frames = current.len() / channels;
                    let new_total = (total_frames - frames)
                        .checked_add(new_frames)
                        .ok_or_else(|| format!("op[{idx}]: pitch-shift frame-count overflow"))?;
                    let capacity = new_total
                        .checked_mul(channels)
                        .ok_or_else(|| format!("op[{idx}]: pitch-shift frame-count overflow"))?;
                    let mut next = Vec::with_capacity(capacity);
                    next.extend_from_slice(&current[..sample_start]);
                    next.extend_from_slice(&shifted);
                    next.extend_from_slice(&current[sample_end..]);
                    current = next;
                }
            }
            OpKind::TimeStretch(factor) => {
                let frames = end - start;
                let stretched = dsp::time_stretch(
                    &current[sample_start..sample_end],
                    channels,
                    frames,
                    *factor,
                    idx,
                )?;
                let new_frames = stretched.len() / channels;
                let total_frames = current.len() / channels;
                let new_total = (total_frames - frames)
                    .checked_add(new_frames)
                    .ok_or_else(|| format!("op[{idx}]: time-stretch frame-count overflow"))?;
                let capacity = new_total
                    .checked_mul(channels)
                    .ok_or_else(|| format!("op[{idx}]: time-stretch frame-count overflow"))?;
                let mut next = Vec::with_capacity(capacity);
                next.extend_from_slice(&current[..sample_start]);
                next.extend_from_slice(&stretched);
                next.extend_from_slice(&current[sample_end..]);
                current = next;
            }
            OpKind::Fn(expr) => {
                let frames = end - start;
                for offset in 0..frames {
                    let frame = start + offset;
                    for channel in 0..channels {
                        let sample_index = frame * channels + channel;
                        let vars = Vars {
                            x: f64::from(current[sample_index]),
                            i: offset as u64,
                            n: frames as u64,
                            ch: channel as u32,
                            sample_rate,
                        };
                        let value = expr.eval(vars).map_err(|()| {
                            format!(
                                "op[{idx}]: non-finite result at frame {offset} channel {channel}"
                            )
                        })?;
                        let sample = value as f32;
                        if !sample.is_finite() {
                            return Err(format!(
                                "op[{idx}]: non-finite result at frame {offset} channel {channel}"
                            ));
                        }
                        current[sample_index] = sample;
                    }
                }
            }
            OpKind::Slice => unreachable!("slice handled above"),
        }
        if let Some(name) = &op.name {
            names.insert(name.clone(), current.clone());
        }
    }
    Ok(current)
}

/// Applies the ops document at `ops_path` to `src` and writes the final
/// buffer atomically to `dst` as 24-bit PCM at the source rate/channels.
/// Refuses `dst` resolving to `src`; `src` is never modified.
pub fn apply_ops(src: &Path, dst: &Path, ops_path: &Path) -> Result<ApplySummary, String> {
    if same_file(src, dst)? {
        return Err(format!(
            "src {} and dst {} resolve to the same file; refusing to edit in place",
            src.display(),
            dst.display()
        ));
    }
    let ops_text = std::fs::read_to_string(ops_path)
        .map_err(|e| format!("cannot read ops document {}: {e}", ops_path.display()))?;
    let ops = parse_document(&ops_text).map_err(|e| format!("{}: {e}", ops_path.display()))?;

    let wav = parse_wav(src)?;
    validate_coding(src, &wav)?;
    let bytes_per_frame = u64::from(wav.channels) * u64::from(wav.bits / 8);
    if bytes_per_frame == 0 || wav.data_bytes % bytes_per_frame != 0 {
        return Err(format!("{} has a malformed data chunk", src.display()));
    }
    let samples = decode_wav_frames(src, &wav)?;
    let channels = usize::from(wav.channels);
    let output = apply_parsed(&ops, samples, channels, wav.sample_rate)?;
    let frames = (output.len() / channels) as u64;
    write_pcm24_atomic(dst, &output, wav.channels, wav.sample_rate)?;
    Ok(ApplySummary {
        dst: dst.to_path_buf(),
        frames,
        sample_rate: wav.sample_rate,
        channels: wav.channels,
    })
}
