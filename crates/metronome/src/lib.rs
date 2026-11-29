//! A [`Metronome`] implementation placing beats at a fixed period computed as
//! `sample_rate × 60 / bpm`, marking every `numerator`-th beat (the first) as
//! the downbeat. Click synthesis stays in the engine; this crate only schedules
//! the beats.

#![forbid(unsafe_code)]

use interfaces::{Beat, Metronome};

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
