//! A [`Metronome`] implementation placing beats at a fixed period computed as
//! `sample_rate × 60 / bpm`, marking every `numerator`-th beat (the first) as
//! the downbeat, plus the click renderer that turns those beats into audio
//! (`ClickLine`) on the engine's playback timeline.

#![forbid(unsafe_code)]

use interfaces::{
    Beat, MeterChange, Metronome, PlaybackSource, TempoChange, CHANNELS, SAMPLE_RATE,
};

/// Schedules beats at a constant tempo with a repeating bar length.
#[derive(Debug, Default)]
pub struct SimpleMetronome;

impl SimpleMetronome {
    pub fn new() -> Self {
        Self
    }
}

impl Metronome for SimpleMetronome {
    fn beat_period(&self, bpm: f64, sample_rate: u32) -> f64 {
        sample_rate as f64 * 60.0 / bpm
    }

    fn beats(&self, bpm: f64, numerator: u32, sample_rate: u32, count: usize) -> Vec<Beat> {
        let period = self.beat_period(bpm, sample_rate);
        let bar = numerator.max(1) as u64;
        (0..count)
            .map(|i| Beat {
                frame: (i as f64 * period).round() as u64,
                is_downbeat: (i as u64).is_multiple_of(bar),
            })
            .collect()
    }
}

/// Click length in seconds; a metronome click is a short decaying tone so
/// beats remain distinct at any practical tempo.
const CLICK_SECONDS: f64 = 0.05;
/// Exponential decay constant applied over the click length (`e^-4` at the
/// tail), so the tone fades out instead of cutting off.
const DECAY_RATE: f64 = 4.0;

/// Tone parameters for one click type (the downbeat or every other beat).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ClickTone {
    /// Tone pitch in Hz, e.g. 880 for the metronome's `first_beat`.
    pub frequency_hz: f64,
    /// Peak amplitude multiplier, e.g. 0.8 for `first_beat.gain`.
    pub gain: f32,
}

/// Parameters of a metronome click line, mirroring the project file's
/// `metronome.*` block together with `tempo[0]` and `meter[0]`.
#[derive(Debug, Clone, PartialEq)]
pub struct ClickLineConfig {
    /// `metronome.enabled`: when false the line renders silence.
    pub enabled: bool,
    /// `metronome.count_off_bars`: whole bars of clicks rendered before the
    /// first recorded-beat cycle.
    pub count_off_bars: u32,
    /// `tempo[0].bpm`, e.g. 120.0.
    pub bpm: f64,
    /// `meter[0].numerator`, e.g. 4: every `numerator`-th beat is a downbeat.
    pub numerator: u32,
    /// `metronome.first_beat` tone used on downbeats.
    pub first_beat: ClickTone,
    /// `metronome.other_beats` tone used on every non-downbeat.
    pub other_beats: ClickTone,
}

/// Validates a temporally-ordered change map: non-empty, starting at beat 0,
/// and strictly ascending with no duplicate `at_beat`. Violations are errors,
/// never a silent pick.
fn validate_map(name: &str, at: &[u64]) -> Result<(), String> {
    if at.is_empty() {
        return Err(format!("empty {name} map: missing {name}.0"));
    }
    if at[0] != 0 {
        return Err(format!("{name} map must start at beat 0, got {}", at[0]));
    }
    for w in at.windows(2) {
        if w[1] < w[0] {
            return Err(format!(
                "{name} map changes must be sorted ascending ({} after {})",
                w[1], w[0]
            ));
        }
        if w[1] == w[0] {
            return Err(format!("duplicate {name} change at beat {}", w[1]));
        }
    }
    Ok(())
}

/// One contiguous stretch of constant-tempo beats in the click.
#[derive(Debug, Clone, Copy)]
struct TempoSegment {
    at_beat: u64,
    /// Beat period in frames (`SAMPLE_RATE × 60 / bpm`).
    period: f64,
}

/// One contiguous stretch over which the downbeat cadence is constant.
#[derive(Debug, Clone, Copy)]
struct MeterSegment {
    at_beat: u64,
    numerator: u32,
}

/// The metronome rendered as a continuous click stream on the playback
/// timeline: a decaying sine at the beat's tone frequency. Beat placement and
/// the downbeat cadence follow the project's `tempo[]`/`meter[]` maps, stepping
/// at each change's `at.beats` boundary (constant period per tempo segment, a
/// downbeat every `numerator` beats from each meter change). A single-entry map
/// places beats at `round(k × sample_rate × 60 / bpm)`, identical to a fixed
/// tempo. The click length is 50 ms (capped at the shortest beat period so fast
/// segments never overlap the next beat), duplicated to both stereo channels.
#[derive(Debug, Clone)]
pub struct ClickLine {
    config: ClickLineConfig,
    /// Tempo segments, ascending by `at_beat`, contiguous and exhaustive from
    /// beat 0. `tempo_frame[i]` is the sample frame of segment `i`'s start beat.
    tempo: Vec<TempoSegment>,
    tempo_frame: Vec<f64>,
    /// Meter segments, ascending by `at_beat`; whatever applies at beat 0 is
    /// the first segment.
    meter: Vec<MeterSegment>,
    /// Rendered click length in frames (50 ms, capped at the shortest period).
    click_frames: u64,
}

impl ClickLine {
    /// A fixed-tempo, fixed-meter line from a single `bpm`/`numerator`, kept for
    /// parity with the pre-map behaviour and for callers that want one segment.
    pub fn new(config: ClickLineConfig) -> Self {
        let bpm = config.bpm;
        let numerator = config.numerator;
        Self::from_maps(
            config,
            &[TempoChange { at_beat: 0, bpm }],
            &[MeterChange {
                at_beat: 0,
                numerator,
            }],
        )
        .expect("a single-segment tempo/meter map is always valid")
    }

    /// Builds a click line from the project's `tempo[]`/`meter[]` maps. Each map
    /// must be non-empty, start at beat 0, and be sorted ascending by `at_beat`
    /// with no duplicates; any violation is an error, never a silent pick.
    pub fn from_maps(
        config: ClickLineConfig,
        tempo: &[TempoChange],
        meter: &[MeterChange],
    ) -> Result<Self, String> {
        validate_map(
            "tempo",
            &tempo.iter().map(|c| c.at_beat).collect::<Vec<_>>(),
        )?;
        validate_map(
            "meter",
            &meter.iter().map(|c| c.at_beat).collect::<Vec<_>>(),
        )?;
        for c in tempo {
            if !c.bpm.is_finite() || c.bpm <= 0.0 {
                return Err(format!(
                    "tempo at beat {} must be a positive finite bpm, got {}",
                    c.at_beat, c.bpm
                ));
            }
        }
        for c in meter {
            if c.numerator == 0 {
                return Err(format!(
                    "meter at beat {} must have numerator >= 1, got 0",
                    c.at_beat
                ));
            }
        }
        let t: Vec<TempoSegment> = tempo
            .iter()
            .map(|c| TempoSegment {
                at_beat: c.at_beat,
                period: SAMPLE_RATE as f64 * 60.0 / c.bpm,
            })
            .collect();
        let m: Vec<MeterSegment> = meter
            .iter()
            .map(|c| MeterSegment {
                at_beat: c.at_beat,
                numerator: c.numerator,
            })
            .collect();
        // Cap the click at the shortest beat period so a fast segment never
        // lets a click overlap its next beat.
        let shortest = t.iter().map(|s| s.period).fold(f64::INFINITY, f64::min);
        let click_frames =
            ((SAMPLE_RATE as f64 * CLICK_SECONDS) as u64).min(shortest.max(1.0) as u64);
        // Cumulative frame of each tempo segment's start beat, so any beat's
        // frame is a prefix sum of the segments before it.
        let mut tempo_frame = Vec::with_capacity(t.len());
        let mut running = 0.0f64;
        for (i, seg) in t.iter().enumerate() {
            tempo_frame.push(running);
            let end = t.get(i + 1).map_or(u64::MAX, |s| s.at_beat);
            running += (end - seg.at_beat) as f64 * seg.period;
        }
        Ok(ClickLine {
            config,
            tempo: t,
            tempo_frame,
            meter: m,
            click_frames,
        })
    }

    /// Number of pre-roll beats before the recorded-beat cycle starts
    /// (`count_off_bars` whole bars at the meter in effect at beat 0); what a
    /// transport uses to know when the click "starts" for real.
    pub fn count_off_beats(&self) -> u64 {
        u64::from(self.config.count_off_bars) * u64::from(self.numerator().max(1))
    }

    /// The first captured frame: where the count-off pre-roll ends and the
    /// take begins. A single constant tempo keeps the pre-map truncating
    /// arithmetic (`count_off_beats × (period as u64)`, not `round`), so a
    /// single-segment project records byte-for-byte as before at any bpm;
    /// changing tempos use the map's exact beat frame since no pre-map
    /// behaviour exists.
    pub fn capture_offset(&self) -> u64 {
        if self.tempo.len() > 1 {
            self.frame_of_beat(self.count_off_beats())
        } else {
            self.count_off_beats().wrapping_mul(self.period() as u64)
        }
    }

    /// Rendered click length in frames.
    pub fn click_frames(&self) -> u64 {
        self.click_frames
    }

    /// Beat period in frames of the tempo in effect at beat 0 (the first
    /// segment). More generally, use [`ClickLine::frame_of_beat`].
    pub fn period(&self) -> f64 {
        self.tempo.first().map_or(0.0, |s| s.period)
    }

    /// Meter numerator in effect at beat 0 (the first segment).
    pub fn numerator(&self) -> u32 {
        self.meter
            .first()
            .map_or(self.config.numerator, |s| s.numerator)
    }

    /// The segment index whose `at_beat` is the greatest one at or before `k`.
    fn tempo_index_at(&self, k: u64) -> usize {
        self.tempo.iter().rposition(|s| s.at_beat <= k).unwrap_or(0)
    }

    /// The meter segment in effect at beat `k`.
    fn meter_index_at(&self, k: u64) -> usize {
        self.meter.iter().rposition(|s| s.at_beat <= k).unwrap_or(0)
    }

    /// Start frame of beat `k` (`round` of its fractional position under the
    /// running tempo map).
    pub fn frame_of_beat(&self, k: u64) -> u64 {
        let i = self.tempo_index_at(k);
        let seg = self.tempo[i];
        let local = k.saturating_sub(seg.at_beat) as f64;
        (self.tempo_frame[i] + local * seg.period).round() as u64
    }

    /// The greatest beat whose start frame is at or before `f`; the beat a
    /// captured/rendered frame budget currently falls in.
    pub fn beat_at_frame(&self, f: u64) -> u64 {
        let ff = f as f64;
        let mut k = 0u64;
        for (i, seg) in self.tempo.iter().enumerate() {
            let base = self.tempo_frame[i];
            if ff + 0.5 < base {
                break;
            }
            let beats_in_seg = self.tempo.get(i + 1).map_or(u64::MAX, |s| s.at_beat) - seg.at_beat;
            let j = (((ff - base) / seg.period).floor() as u64).min(beats_in_seg.saturating_sub(1));
            k = seg.at_beat + j;
        }
        k
    }

    /// Whether beat `k` is a downbeat under the meter in effect at `k`: a meter
    /// change at beat `B` redefines the grid relative to `B`, so `B` itself is a
    /// downbeat.
    pub fn is_downbeat(&self, k: u64) -> bool {
        let m = self.meter[self.meter_index_at(k)];
        (k - m.at_beat).is_multiple_of(u64::from(m.numerator.max(1)))
    }

    /// The first frame at or beyond which `bars` whole bars have played: the
    /// start of the first downbeat after `bars` bars have elapsed from beat 0.
    /// A single tempo and meter segment keep the pre-map `ceil` boundary (not
    /// `round`), so a single-segment `--bars` run is byte-for-byte as before at
    /// any bpm; changing maps sum each bar's actual frame span.
    pub fn end_frame_of_bars(&self, bars: u64) -> u64 {
        if self.tempo.len() == 1 && self.meter.len() == 1 {
            // Pre-map parity: a constant tempo/meter line ends at
            // `ceil(bars × numerator × period)`.
            let numerator = u64::from(self.meter[0].numerator.max(1));
            return (bars as f64 * numerator as f64 * self.tempo[0].period).ceil() as u64;
        }
        let mut beat = 0u64;
        let mut completed = 0u64;
        while completed < bars {
            beat += 1;
            if self.is_downbeat(beat) {
                completed += 1;
            }
        }
        self.frame_of_beat(beat)
    }

    /// The decaying sine at `offset` frames into the click, or zero when the
    /// metronome is disabled.
    fn click_sample(&self, is_downbeat: bool, offset: u64) -> f32 {
        if !self.config.enabled {
            return 0.0;
        }
        let tone = if is_downbeat {
            &self.config.first_beat
        } else {
            &self.config.other_beats
        };
        let t = offset as f64 / self.click_frames.max(1) as f64;
        let decay = (-DECAY_RATE * t).exp();
        let phase =
            2.0 * std::f64::consts::PI * tone.frequency_hz * offset as f64 / SAMPLE_RATE as f64;
        (phase.sin() as f32) * tone.gain * decay as f32
    }
}

impl PlaybackSource for ClickLine {
    fn render(&mut self, position: u64, out: &mut [f32]) {
        out.fill(0.0);
        if out.len() < CHANNELS {
            return;
        }
        let frames = out.len() / CHANNELS;
        let end = position + frames as u64;
        // Beats whose click could touch the window: all beats starting within
        // it, plus the previous beat whose decaying tail may still be audible.
        let k_first = self.beat_at_frame(position).saturating_sub(1) as i64;
        let k_last = self.beat_at_frame(end.saturating_sub(1)) as i64 + 1;
        for k in k_first.max(0)..=k_last {
            let start = self.frame_of_beat(k as u64);
            if start
                .checked_add(self.click_frames)
                .is_some_and(|e| e <= position)
            {
                continue;
            }
            if start >= end {
                break;
            }
            let is_downbeat = self.is_downbeat(k as u64);
            for f in 0..frames {
                let g = position + f as u64;
                if g < start {
                    continue;
                }
                if g >= start + self.click_frames {
                    break;
                }
                let v = self.click_sample(is_downbeat, g - start);
                out[f * CHANNELS] += v;
                out[f * CHANNELS + 1] += v;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use interfaces::SAMPLE_RATE;

    #[test]
    fn beat_period_is_24000_at_120_bpm_and_48k() {
        let m = SimpleMetronome::new();
        let period = m.beat_period(120.0, SAMPLE_RATE);
        assert_eq!(period, 24_000.0);
    }

    #[test]
    fn beats_are_evenly_spaced_and_mark_every_numerator_beat_as_downbeat() {
        let m = SimpleMetronome::new();
        let beats = m.beats(120.0, 4, SAMPLE_RATE, 9);
        assert_eq!(beats.len(), 9);
        assert_eq!(beats[0].frame, 0);
        assert!(beats[0].is_downbeat);
        for i in 1..beats.len() {
            assert_eq!(beats[i].frame - beats[i - 1].frame, 24_000, "beat {i}");
            let expect_downbeat = i % 4 == 0;
            assert_eq!(beats[i].is_downbeat, expect_downbeat, "beat {i} downbeat");
        }
    }
}

// Scenario tests for the click renderer (ticket 02): a 120 bpm 4/4 metronome
// must put 880 Hz clicks on the downbeat, 440 Hz clicks on the other beats, at
// a 24000-sample period, with a configurable count-off pre-roll of whole bars.
#[cfg(test)]
mod click_tests {
    use crate::{ClickLine, ClickLineConfig, ClickTone};
    use interfaces::{PlaybackSource, CHANNELS};

    fn meter_line(count_off_bars: u32) -> ClickLine {
        ClickLine::new(ClickLineConfig {
            enabled: true,
            count_off_bars,
            bpm: 120.0,
            numerator: 4,
            first_beat: ClickTone {
                frequency_hz: 880.0,
                gain: 0.8,
            },
            other_beats: ClickTone {
                frequency_hz: 440.0,
                gain: 0.6,
            },
        })
    }

    /// Renders the whole span in 1024-frame windows through the trait boundary,
    /// the way the engine mix does, and returns the interleaved stereo stream.
    fn render_line(line: Box<dyn PlaybackSource + Send>, total_frames: u64) -> Vec<f32> {
        let mut line = line;
        let mut stream = Vec::with_capacity(total_frames as usize * CHANNELS);
        let mut pos = 0u64;
        while pos < total_frames {
            let n = (total_frames - pos).min(1024);
            let mut buf = vec![0.0f32; n as usize * CHANNELS];
            line.render(pos, &mut buf);
            stream.extend_from_slice(&buf);
            pos += n;
        }
        stream
    }

    /// Channel 0 of `stream` over `n` frames starting at `frame`.
    fn mono(stream: &[f32], frame: usize, n: usize) -> Vec<f32> {
        let start = frame * CHANNELS;
        stream[start..start + n * CHANNELS]
            .iter()
            .step_by(CHANNELS)
            .copied()
            .collect()
    }

    /// Sign changes between significant samples (|x| > `eps`): a pure sine
    /// crosses zero twice per period, so this measures its pitch. Samples
    /// at (or below) `eps` — like a click landing exactly on a zero-crossing
    /// sample — do not reset the tracked sign, so a crossing across them
    /// still counts once.
    fn zero_crossings(samples: &[f32], eps: f32) -> usize {
        let mut flips = 0;
        let mut last_sign = 0i8;
        for &s in samples {
            if s.abs() > eps {
                let sign = if s > 0.0 { 1i8 } else { -1i8 };
                if last_sign != 0 && sign != last_sign {
                    flips += 1;
                }
                last_sign = sign;
            }
        }
        flips
    }

    #[test]
    fn renders_120_bpm_4_4_clicks_on_a_24000_sample_period() {
        let stream = render_line(Box::new(meter_line(0)), 8 * 24_000);
        assert_eq!(stream.len() / CHANNELS, 8 * 24_000);
        for k in 0..8 {
            let head = mono(&stream, k * 24_000, 2_400);
            assert!(
                head.iter().any(|x| x.abs() > 1e-3),
                "beat {k} must carry click audio"
            );
            let gap = mono(&stream, k * 24_000 + 2_400, 21_600);
            assert!(
                gap.iter().all(|x| x.abs() < 1e-6),
                "beat {k} tail must be silent (click is 50 ms)"
            );
        }

        let down = mono(&stream, 0, 2_400);
        let other = mono(&stream, 24_000, 2_400);
        assert_ne!(
            down, other,
            "downbeat samples must differ from other-beat samples"
        );
        let down_hz = zero_crossings(&down, 1e-3) as f64 / 0.05 / 2.0;
        let other_hz = zero_crossings(&other, 1e-3) as f64 / 0.05 / 2.0;
        assert!(
            (down_hz - 880.0).abs() < 30.0,
            "downbeat pitch {down_hz} Hz, expected ~880"
        );
        assert!(
            (other_hz - 440.0).abs() < 20.0,
            "other-beat pitch {other_hz} Hz, expected ~440"
        );
    }

    #[test]
    fn count_off_renders_one_full_bar_before_the_recorded_cycle() {
        let line = meter_line(1);
        assert_eq!(line.count_off_beats(), 4, "one 4/4 bar of pre-roll beats");
        let stream = render_line(Box::new(line), 8 * 24_000);
        for k in 0..8 {
            let head = mono(&stream, k * 24_000, 2_400);
            assert!(head.iter().any(|x| x.abs() > 1e-3), "beat {k} must click");
        }
        // The count-off bar (beats 0..3) precedes the recorded cycle whose
        // downbeat is beat 4, rendered with the same first-beat tone.
        let pre = mono(&stream, 0, 2_400);
        let cycle = mono(&stream, 4 * 24_000, 2_400);
        assert_eq!(
            pre, cycle,
            "count-off downbeat and recorded-cycle downbeat must match"
        );
    }

    #[test]
    fn disabled_metronome_renders_silence() {
        let mut cfg = ClickLineConfig {
            enabled: true,
            count_off_bars: 0,
            bpm: 120.0,
            numerator: 4,
            first_beat: ClickTone {
                frequency_hz: 880.0,
                gain: 0.8,
            },
            other_beats: ClickTone {
                frequency_hz: 440.0,
                gain: 0.6,
            },
        };
        cfg.enabled = false;
        let stream = render_line(Box::new(ClickLine::new(cfg)), 48_000);
        assert!(
            stream.iter().all(|x| x.abs() < 1e-6),
            "a disabled metronome must render silence"
        );
    }
}

// Reachability and cadence across a tempo/meter map: a tempo change steps the
// beat period at its boundary, a meter change redefines the downbeat grid from
// the change beat, an invalid map fails fast, and a single-segment project
// keeps the pre-map `--bars`/capture boundaries at any bpm.
#[cfg(test)]
mod map_tests {
    use super::*;
    use interfaces::{MeterChange, TempoChange};

    fn cfg() -> ClickLineConfig {
        ClickLineConfig {
            enabled: true,
            count_off_bars: 0,
            bpm: 120.0,
            numerator: 4,
            first_beat: ClickTone {
                frequency_hz: 880.0,
                gain: 0.8,
            },
            other_beats: ClickTone {
                frequency_hz: 440.0,
                gain: 0.6,
            },
        }
    }

    #[test]
    fn tempo_change_steps_the_beat_period_at_the_boundary() {
        let line = ClickLine::from_maps(
            cfg(),
            &[
                TempoChange {
                    at_beat: 0,
                    bpm: 120.0,
                },
                TempoChange {
                    at_beat: 4,
                    bpm: 240.0,
                },
            ],
            &[MeterChange {
                at_beat: 0,
                numerator: 4,
            }],
        )
        .unwrap();
        // Before the change (120 bpm): an even 24000-frame grid.
        assert_eq!(line.frame_of_beat(0), 0);
        assert_eq!(line.frame_of_beat(3), 3 * 24_000);
        assert_eq!(line.frame_of_beat(4), 4 * 24_000);
        // From beat 4 the period is 12000 frames and stays there.
        assert_eq!(line.frame_of_beat(5), 4 * 24_000 + 12_000);
        assert_eq!(line.frame_of_beat(8), 4 * 24_000 + 4 * 12_000);
        assert_eq!(
            line.period(),
            24_000.0,
            "period() reports the tempo at beat 0"
        );
    }

    #[test]
    fn meter_change_relocates_the_downbeat_from_the_change_beat() {
        let line = ClickLine::from_maps(
            cfg(),
            &[TempoChange {
                at_beat: 0,
                bpm: 120.0,
            }],
            &[
                MeterChange {
                    at_beat: 0,
                    numerator: 4,
                },
                MeterChange {
                    at_beat: 8,
                    numerator: 3,
                },
            ],
        )
        .unwrap();
        // First grid: every 4th beat from 0.
        for k in [0u64, 4, 8] {
            assert!(line.is_downbeat(k), "beat {k} must be a downbeat");
        }
        for k in [1u64, 3, 5, 7, 9, 10] {
            assert!(!line.is_downbeat(k), "beat {k} must not be a downbeat");
        }
        // New grid from beat 8: every 3rd beat relative to the change (8, 11, ...).
        assert!(
            line.is_downbeat(11),
            "beat 11 must be a downbeat under the 3-grid from 8"
        );
        assert!(
            !line.is_downbeat(12),
            "beat 12 must not be a downbeat under the 3-grid from 8"
        );
    }

    #[test]
    fn single_segment_map_matches_a_fixed_tempo() {
        let mapped = ClickLine::from_maps(
            cfg(),
            &[TempoChange {
                at_beat: 0,
                bpm: 120.0,
            }],
            &[MeterChange {
                at_beat: 0,
                numerator: 4,
            }],
        )
        .unwrap();
        let fixed = ClickLine::new(cfg());
        for k in [0u64, 1, 3, 4, 9] {
            assert_eq!(mapped.frame_of_beat(k), fixed.frame_of_beat(k), "beat {k}");
            assert_eq!(mapped.is_downbeat(k), fixed.is_downbeat(k), "beat {k}");
        }
    }

    #[test]
    fn single_segment_keeps_pre_map_bar_and_capture_boundaries_at_any_bpm() {
        // 127 bpm gives a non-integer period (48000 × 60 / 127 ≈ 22677.17
        // frames), where `round` (the map beat frame) differs from the pre-map
        // `ceil`/truncate boundaries used for a `--bars` run and for the record
        // capture offset. The single-segment line must keep those boundaries
        // byte-for-byte, so a project recorded or rendered at 130/127/… bpm is
        // identical to the pre-map code.
        let cfg = ClickLineConfig {
            enabled: true,
            count_off_bars: 1,
            bpm: 127.0,
            numerator: 4,
            first_beat: ClickTone {
                frequency_hz: 880.0,
                gain: 0.8,
            },
            other_beats: ClickTone {
                frequency_hz: 440.0,
                gain: 0.6,
            },
        };
        let line = ClickLine::from_maps(
            cfg,
            &[TempoChange {
                at_beat: 0,
                bpm: 127.0,
            }],
            &[MeterChange {
                at_beat: 0,
                numerator: 4,
            }],
        )
        .unwrap();
        // period = 2880000/127; the 4-beat pre-roll capture is
        // 4 × trunc(period) = 4 × 22677 = 90708, while round would give 90709.
        assert_eq!(line.capture_offset(), 90_708);
        // A 2-bar run ends at ceil(8 × 2880000/127) = 181418; round gives
        // 181417, so the `--bars` boundary must use `ceil`, not the beat frame.
        assert_eq!(line.end_frame_of_bars(2), 181_418);
        assert_eq!(line.frame_of_beat(8), 181_417);
    }

    #[test]
    fn invalid_maps_fail_fast() {
        let m4 = [MeterChange {
            at_beat: 0,
            numerator: 4,
        }];
        assert!(
            ClickLine::from_maps(cfg(), &[], &m4).is_err(),
            "empty tempo map"
        );
        assert!(
            ClickLine::from_maps(
                cfg(),
                &[TempoChange {
                    at_beat: 0,
                    bpm: 120.0
                }],
                &[]
            )
            .is_err(),
            "empty meter map"
        );
        assert!(
            ClickLine::from_maps(
                cfg(),
                &[
                    TempoChange {
                        at_beat: 0,
                        bpm: 120.0
                    },
                    TempoChange {
                        at_beat: 2,
                        bpm: 240.0
                    },
                    TempoChange {
                        at_beat: 1,
                        bpm: 160.0
                    },
                ],
                &m4
            )
            .is_err(),
            "unsorted tempo map must fail fast"
        );
        assert!(
            ClickLine::from_maps(
                cfg(),
                &[TempoChange {
                    at_beat: 0,
                    bpm: 120.0
                }],
                &[
                    MeterChange {
                        at_beat: 0,
                        numerator: 4
                    },
                    MeterChange {
                        at_beat: 4,
                        numerator: 3
                    },
                    MeterChange {
                        at_beat: 4,
                        numerator: 5
                    },
                ]
            )
            .is_err(),
            "duplicate meter change must fail fast"
        );
        for bad_bpm in [0.0, -120.0, f64::NAN, f64::INFINITY] {
            assert!(
                ClickLine::from_maps(
                    cfg(),
                    &[TempoChange {
                        at_beat: 0,
                        bpm: bad_bpm,
                    }],
                    &m4,
                )
                .is_err(),
                "invalid bpm {bad_bpm} must fail fast"
            );
        }
        assert!(
            ClickLine::from_maps(
                cfg(),
                &[TempoChange {
                    at_beat: 0,
                    bpm: 120.0,
                }],
                &[MeterChange {
                    at_beat: 0,
                    numerator: 0,
                }],
            )
            .is_err(),
            "zero numerator must fail fast"
        );
    }
}
