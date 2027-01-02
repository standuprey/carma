//! Deterministic offline pitch-shift and time-stretch over interleaved f32
//! buffers. Time-stretch uses a fixed-parameter WSOLA overlap-add; pitch-shift
//! stretches by the reciprocal ratio and resamples back to the original frame
//! count. All arithmetic is in-process, deterministic and independent of
//! wall-clock or threads.

const WSOLA_WINDOW: usize = 1024;
const WSOLA_SEARCH: usize = 128;

fn stretched_frames(idx: usize, frames: usize, factor: f64, label: &str) -> Result<usize, String> {
    let raw = frames as f64 * factor;
    if !raw.is_finite() || raw > usize::MAX as f64 {
        return Err(format!("op[{idx}]: {label} causes frame-count overflow"));
    }
    let rounded = raw.round();
    if rounded < 1.0 {
        return Ok(1);
    }
    Ok(rounded as usize)
}

fn hann_window(len: usize) -> Vec<f64> {
    if len <= 1 {
        return vec![1.0];
    }
    let denom = (len - 1) as f64;
    (0..len)
        .map(|i| {
            let phase = 2.0 * std::f64::consts::PI * i as f64 / denom;
            0.5 - 0.5 * phase.cos()
        })
        .collect()
}

fn wsola(
    input: &[f32],
    channels: usize,
    frames: usize,
    out_frames: usize,
    factor: f64,
) -> Vec<f32> {
    let window_len = WSOLA_WINDOW.min(frames).max(1);
    let syn_hop = (window_len / 2).max(1);
    let overlap = window_len - syn_hop;
    let search = WSOLA_SEARCH.min(window_len / 4);
    let analysis_hop = syn_hop as f64 / factor;
    let window = hann_window(window_len);
    let max_start = frames - window_len;

    let mut acc = vec![0.0f64; out_frames * channels];
    let mut weights = vec![0.0f64; out_frames];
    let mut prev_start = 0usize;
    let mut block = 0usize;

    loop {
        let out_pos = block * syn_hop;
        if out_pos >= out_frames {
            break;
        }
        let start = if block == 0 {
            0
        } else {
            let target_f = prev_start as f64 + analysis_hop;
            let target = target_f.round();
            if overlap == 0 || search == 0 {
                target.clamp(0.0, max_start as f64) as usize
            } else {
                let target_i = target as isize;
                let low = (target_i - search as isize).max(0);
                let high = (target_i + search as isize).min(max_start as isize);
                if low > high {
                    target.clamp(0.0, max_start as f64) as usize
                } else {
                    let ref_start = (prev_start + syn_hop).min(frames - overlap);
                    let mut best_start = target.clamp(0.0, max_start as f64) as usize;
                    let mut best_score = f64::NEG_INFINITY;
                    let mut best_dist = usize::MAX;
                    for cand_i in low..=high {
                        let cand = cand_i as usize;
                        let mut dot = 0.0f64;
                        let mut energy_ref = 0.0f64;
                        let mut energy_cand = 0.0f64;
                        for t in 0..overlap {
                            for c in 0..channels {
                                let a = f64::from(input[(cand + t) * channels + c]);
                                let b = f64::from(input[(ref_start + t) * channels + c]);
                                dot += a * b;
                                energy_ref += b * b;
                                energy_cand += a * a;
                            }
                        }
                        let score = if energy_ref <= 0.0 || energy_cand <= 0.0 {
                            0.0
                        } else {
                            dot / (energy_ref.sqrt() * energy_cand.sqrt())
                        };
                        let dist = (cand_i - target_i).unsigned_abs();
                        let better = score > best_score + 1e-12
                            || ((score - best_score).abs() <= 1e-12 && dist < best_dist);
                        if better {
                            best_score = score;
                            best_start = cand;
                            best_dist = dist;
                        }
                    }
                    best_start
                }
            }
        };

        for i in 0..window_len {
            let out_frame = out_pos + i;
            if out_frame >= out_frames {
                break;
            }
            let weight = window[i];
            weights[out_frame] += weight;
            for c in 0..channels {
                acc[out_frame * channels + c] +=
                    f64::from(input[(start + i) * channels + c]) * weight;
            }
        }
        prev_start = start;
        block += 1;
    }

    let mut out = vec![0.0f32; out_frames * channels];
    for frame in 0..out_frames {
        let weight = weights[frame];
        if weight > 1e-12 {
            for c in 0..channels {
                out[frame * channels + c] = (acc[frame * channels + c] / weight) as f32;
            }
        }
    }
    out
}

/// Stretches `input` by `factor` while preserving pitch. `frames` is the
/// region frame count and `channels` its channel count.
pub fn time_stretch(
    input: &[f32],
    channels: usize,
    frames: usize,
    factor: f64,
    idx: usize,
) -> Result<Vec<f32>, String> {
    if factor == 1.0 {
        return Ok(input.to_vec());
    }
    let out_frames = stretched_frames(idx, frames, factor, "factor")?;
    Ok(wsola(input, channels, frames, out_frames, factor))
}

/// Shifts `input` by `semitones` (ratio `2^(semitones/12)`). With
/// `preserve_duration` the region keeps its frame count; otherwise output
/// frames scale by `1 / ratio` like resampled playback.
pub fn pitch_shift(
    input: &[f32],
    channels: usize,
    frames: usize,
    semitones: f64,
    preserve_duration: bool,
    idx: usize,
) -> Result<Vec<f32>, String> {
    if semitones == 0.0 {
        return Ok(input.to_vec());
    }
    let ratio = 2.0f64.powf(semitones / 12.0);
    if !ratio.is_finite() || ratio <= 0.0 {
        return Err(format!(
            "op[{idx}]: pitch-shift semitones {semitones} out of range"
        ));
    }
    if !preserve_duration {
        let out_frames = stretched_frames(idx, frames, 1.0 / ratio, "pitch-shift semitones")?;
        let mut out = vec![0.0f32; out_frames * channels];
        let scale = frames as f64 / out_frames as f64;
        for frame in 0..out_frames {
            let pos = frame as f64 * scale;
            let i0 = (pos.floor() as usize).min(frames - 1);
            let i1 = (i0 + 1).min(frames - 1);
            let frac = (pos - i0 as f64) as f32;
            for c in 0..channels {
                let a = input[i0 * channels + c];
                let b = input[i1 * channels + c];
                out[frame * channels + c] = a + (b - a) * frac;
            }
        }
        return Ok(out);
    }
    let stretch_factor = ratio;
    let stretched_len = stretched_frames(idx, frames, stretch_factor, "pitch-shift semitones")?;
    let stretched = wsola(input, channels, frames, stretched_len, stretch_factor);
    if stretched_len == frames {
        return Ok(stretched);
    }
    let mut out = vec![0.0f32; frames * channels];
    let scale = stretched_len as f64 / frames as f64;
    for frame in 0..frames {
        let pos = frame as f64 * scale;
        let i0 = (pos.floor() as usize).min(stretched_len - 1);
        let i1 = (i0 + 1).min(stretched_len - 1);
        let frac = (pos - i0 as f64) as f32;
        for c in 0..channels {
            let a = stretched[i0 * channels + c];
            let b = stretched[i1 * channels + c];
            out[frame * channels + c] = a + (b - a) * frac;
        }
    }
    Ok(out)
}
