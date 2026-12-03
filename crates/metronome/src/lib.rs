//! A [`Metronome`] implementation placing beats at a fixed period computed as
//! `sample_rate × 60 / bpm`, marking every `numerator`-th beat (the first) as
//! the downbeat, plus the click renderer that turns those beats into audio
//! (`ClickLine`) on the engine's playback timeline.

#![forbid(unsafe_code)]

use interfaces::{Beat, Metronome, PlaybackSource, CHANNELS, SAMPLE_RATE};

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

/// The metronome rendered as a continuous click stream on the playback
/// timeline: a decaying sine at the beat's tone frequency, placed at
/// `round(k × sample_rate × 60 / bpm)` for each beat `k`, with the downbeat
/// tone every `numerator` beats and a count-off pre-roll of `count_off_bars`
/// whole bars. The click length is 50 ms (capped at the beat period so fast
/// tempos never overlap the next beat), duplicated to both stereo channels.
#[derive(Debug)]
pub struct ClickLine {
    config: ClickLineConfig,
    /// Beat period in frames (`SAMPLE_RATE × 60 / bpm`).
    period: f64,
    /// Rendered click length in frames (50 ms, capped at the period).
    click_frames: u64,
}

impl ClickLine {
    pub fn new(config: ClickLineConfig) -> Self {
        let period = SAMPLE_RATE as f64 * 60.0 / config.bpm;
        let click_frames =
            ((SAMPLE_RATE as f64 * CLICK_SECONDS) as u64).min(period.max(1.0) as u64);
        Self {
            config,
            period,
            click_frames,
        }
    }

    /// Number of pre-roll beats before the recorded-beat cycle starts
    /// (`count_off_bars` whole bars); what a transport uses to know when the
    /// click "starts" for real.
    pub fn count_off_beats(&self) -> u64 {
        u64::from(self.config.count_off_bars) * self.config.numerator.max(1) as u64
    }

    /// Rendered click length in frames.
    pub fn click_frames(&self) -> u64 {
        self.click_frames
    }

    /// Beat period in frames (`SAMPLE_RATE × 60 / bpm`).
    pub fn period(&self) -> f64 {
        self.period
    }

    /// Meter numerator: how many beats make a bar (every `numerator`-th beat
    /// is a downbeat).
    pub fn numerator(&self) -> u32 {
        self.config.numerator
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
        let k_first = (position as f64 / self.period).floor() as i64 - 1;
        let k_last = ((end - 1) as f64 / self.period).floor() as i64 + 1;
        let bar = self.config.numerator.max(1) as u64;
        for k in k_first.max(0)..=k_last {
            let start = (k as f64 * self.period).round() as u64;
            if start + self.click_frames <= position {
                continue;
            }
            if start >= end {
                break;
            }
            let is_downbeat = (k as u64).is_multiple_of(bar);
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
