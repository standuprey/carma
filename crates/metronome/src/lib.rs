//! A [`Metronome`] implementation placing beats at a fixed period computed as
//! `sample_rate × 60 / bpm`, marking every `numerator`-th beat (the first) as
//! the downbeat, plus the click renderer that turns those beats into audio
//! (`ClickLine`) on the engine's playback timeline.

#![forbid(unsafe_code)]

use interfaces::{
    Beat, MeterChange, Metronome, PlaybackSource, TempoChange, CHANNELS, QUANTUM, SAMPLE_RATE,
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

/// Upper bound on how far a rebase anchor may slide forward chasing a fast
/// tempo jump before giving up (a real speed-up needs at most a few beats; the
/// cap only stops an absurd near-instant tempo from spinning).
const MAX_REBASE_SLIDE: u64 = 256;

/// Tone parameters for one click type (the count-off, the downbeat or every
/// other beat).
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
    /// first recorded-beat cycle. Every click whose beat index is below
    /// [`ClickLine::count_off_beats`] is a count-off click, played with the
    /// [`ClickLineConfig::count_off`] tone.
    pub count_off_bars: u32,
    /// `tempo[0].bpm`, e.g. 120.0.
    pub bpm: f64,
    /// `meter[0].numerator`, e.g. 4: every `numerator`-th beat is a downbeat.
    pub numerator: u32,
    /// `metronome.count_off` tone used on every count-off click — deeper than
    /// the recorded cycle's first/other-beat tones, so the count-in is
    /// unmistakable: the deeper ticks stop exactly when the recording starts
    /// and the first regular downbeat sounds.
    pub count_off: ClickTone,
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
    /// The segment's `bpm`, kept so a live rebase can re-anchor it.
    bpm: f64,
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
                bpm: c.bpm,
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

    /// The `bpm` in effect at beat `k` (the tempo segment covering it).
    fn tempo_bpm_at(&self, k: u64) -> f64 {
        self.tempo[self.tempo_index_at(k)].bpm
    }

    /// Merges one sorted axis (`old` = this line's segments, `new` = the
    /// document's new map) at the anchor beat `at`: keeps every old segment
    /// that governs beats before `at` verbatim so the played grid is unchanged
    /// up to the anchor, then applies the new document's in-effect value at
    /// `at` (as an anchor entry only when it actually changed, so a tempo-only
    /// change never re-phases the meter, and vice versa) and appends the new
    /// map's changes after `at`. `old_at` is the value this line has in effect
    /// at `at`.
    fn merged_axis<T: PartialEq + Copy>(
        old: &[(u64, T)],
        new: &[(u64, T)],
        old_at: T,
        at: u64,
    ) -> Vec<(u64, T)> {
        let mut merged: Vec<(u64, T)> = Vec::with_capacity(old.len() + new.len());
        for &(beat, v) in old {
            if beat < at {
                merged.push((beat, v));
            }
        }
        let new_at = new
            .iter()
            .rev()
            .find(|(b, _)| *b <= at)
            .map(|(_, v)| *v)
            .unwrap_or(old_at);
        // Leave the anchor entry at `at` when the value actually changed (the
        // re-grid point), or always at beat 0 (a fresh grid with no old
        // segment to carry the value). A redundant anchor at `at > 0` would
        // re-phase the meter's downbeat grid on a tempo-only change, so it is
        // skipped when the value is unchanged.
        if new_at != old_at || at == 0 {
            merged.push((at, new_at));
        }
        for &(beat, v) in new {
            if beat > at {
                merged.push((beat, v));
            }
        }
        merged
    }

    /// The tempo/meter maps for a rebase anchored at beat `a`: the played
    /// segments (`at < a`) copied from the current line, the new document's
    /// in-effect values from `a` on. Re-validated by [`ClickLine::from_maps`]
    /// in the caller, so a broken new map fails with the usual map errors.
    fn merged_maps(
        &self,
        new_tempo: &[TempoChange],
        new_meter: &[MeterChange],
        a: u64,
    ) -> (Vec<TempoChange>, Vec<MeterChange>) {
        let old_tempo = self
            .tempo
            .iter()
            .map(|s| (s.at_beat, s.bpm))
            .collect::<Vec<_>>();
        let new_t = new_tempo
            .iter()
            .map(|c| (c.at_beat, c.bpm))
            .collect::<Vec<_>>();
        let old_meter = self
            .meter
            .iter()
            .map(|s| (s.at_beat, s.numerator))
            .collect::<Vec<_>>();
        let new_m = new_meter
            .iter()
            .map(|c| (c.at_beat, c.numerator))
            .collect::<Vec<_>>();
        let m = Self::merged_axis(
            &old_meter,
            &new_m,
            self.meter[self.meter_index_at(a)].numerator,
            a,
        );
        let t = Self::merged_axis(&old_tempo, &new_t, self.tempo_bpm_at(a), a);
        (
            t.into_iter()
                .map(|(b, bpm)| TempoChange { at_beat: b, bpm })
                .collect(),
            m.into_iter()
                .map(|(b, numerator)| MeterChange {
                    at_beat: b,
                    numerator,
                })
                .collect(),
        )
    }

    /// Live re-grids the click from the currently sounding beat at `at_frame`
    /// against a new document `tempo`/`meter` map: every beat up to the current
    /// one keeps its exact frame (the played grid never moves), then the grid
    /// continues from the current beat at the new document's `bpm`/`numerator`.
    /// A change that would put the first post-anchor beat at or before the
    /// quantum window where the new grid first renders (a fast tempo jump
    /// noticed late in a beat) slides the anchor forward to the first beat
    /// whose new positions are all in the future, delaying the audible change
    /// by that beat so no click is ever skipped. Returns the rebased line, or
    /// [`Err`] when the new maps are malformed (the same fast-fail errors as
    /// [`ClickLine::from_maps`]).
    pub fn rebased_from(
        &self,
        new_tempo: &[TempoChange],
        new_meter: &[MeterChange],
        at_frame: u64,
    ) -> Result<Self, String> {
        // The new document's maps must be independently valid (non-empty,
        // starting at 0, sorted, sane bpm/numerator) before they can re-grid
        // the line: an empty or malformed map is an apply failure, never a
        // silent keep-the-old-grid.
        validate_map(
            "tempo",
            &new_tempo.iter().map(|c| c.at_beat).collect::<Vec<_>>(),
        )?;
        validate_map(
            "meter",
            &new_meter.iter().map(|c| c.at_beat).collect::<Vec<_>>(),
        )?;
        for c in new_tempo {
            if !c.bpm.is_finite() || c.bpm <= 0.0 {
                return Err(format!(
                    "tempo at beat {} must be a positive finite bpm, got {}",
                    c.at_beat, c.bpm
                ));
            }
        }
        for c in new_meter {
            if c.numerator == 0 {
                return Err(format!(
                    "meter at beat {} must have numerator >= 1, got 0",
                    c.at_beat
                ));
            }
        }
        // The new grid first renders at a quantum-window boundary at or just
        // past this call; allow that whole window before judging a beat late.
        let swap = at_frame.saturating_add(QUANTUM as u64);
        let k = self.beat_at_frame(at_frame);
        let mut a = k;
        loop {
            let (t, m) = self.merged_maps(new_tempo, new_meter, a);
            let line = Self::from_maps(self.config.clone(), &t, &m)?;
            // `a + 1` is the first beat after the anchor. If it lands at or
            // before the swap window its click would have ended before the new
            // grid rendered — a skipped beat — so slide the anchor forward.
            if line.frame_of_beat(a.saturating_add(1)) > swap
                || a.saturating_sub(k) >= MAX_REBASE_SLIDE
            {
                return Ok(line);
            }
            a += 1;
        }
    }

    /// Start frame of beat `k` (`round` of its fractional position under the
    /// running tempo map).
    pub fn frame_of_beat(&self, k: u64) -> u64 {
        let i = self.tempo_index_at(k);
        let seg = self.tempo[i];
        let local = k.saturating_sub(seg.at_beat) as f64;
        (self.tempo_frame[i] + local * seg.period).round() as u64
    }

    /// Start frame of a fractional beat `k`, interpolating linearly between
    /// the surrounding whole beats: beat 4.5 at 120 bpm and 48 kHz sits
    /// halfway between beat 4 (frame 96000) and beat 5 (frame 120000), i.e.
    /// frame 108000. Inside a constant-tempo segment the beat→frame mapping
    /// is linear, so the interpolated frame is exact; across a tempo boundary
    /// the fraction stays within the beat's own frame span, the difference of
    /// the two whole-beat frames (`frame_of_beat(k+1) - frame_of_beat(k)`),
    /// matching the played grid. Negative beats clamp to beat 0 (the timeline
    /// origin). Used to bind beat-keyed automation breakpoints to sample
    /// frames once per plan.
    pub fn frame_of_fractional_beat(&self, k: f64) -> u64 {
        let k = k.max(0.0);
        let whole = k.floor() as u64;
        let frac = k - k.floor();
        let base = self.frame_of_beat(whole);
        let span = self
            .frame_of_beat(whole.saturating_add(1))
            .saturating_sub(base);
        (base as f64 + frac * span as f64).round() as u64
    }

    /// The beat index of the `n`-th downbeat (0-based) under the meter map:
    /// the beat where bar `n + 1` begins. A meter change at beat `B` shortens
    /// or lengthens bars after it, so each bar is counted against the meter in
    /// effect along the way, never a single assumed numerator. Computed
    /// arithmetically over the meter segments — each segment's first beat is a
    /// downbeat (its onset, so `(beat - at_beat) % numerator == 0` re-phases
    /// there) and the grid repeats every `numerator` beats — so any bar
    /// resolves in O(#meter changes) and a huge user-typed position can never
    /// stall a caller. Saturating arithmetic keeps an absurdly large position
    /// monotonic (a frame at least as far as any real beat) instead of
    /// wrapping.
    fn beat_of_downbeat(&self, n: u64) -> u64 {
        let mut remaining = n;
        for (i, seg) in self.meter.iter().enumerate() {
            let numerator = u64::from(seg.numerator.max(1));
            let next_beat = self.meter.get(i + 1).map_or(u64::MAX, |s| s.at_beat);
            let span = next_beat.saturating_sub(seg.at_beat);
            // Downbeats in `[at_beat, next_beat)`: every `numerator`-th beat,
            // i.e. ceil(span / numerator). The last segment covers every beat
            // from its start on, so it always holds the remaining downbeat and
            // the loop necessarily returns there.
            let in_segment = if span == u64::MAX {
                u64::MAX
            } else {
                span.saturating_add(numerator - 1) / numerator
            };
            if remaining < in_segment {
                return seg
                    .at_beat
                    .saturating_add(remaining.saturating_mul(numerator));
            }
            remaining = remaining.saturating_sub(in_segment);
        }
        // Unreachable: the map is non-empty (`from_maps` validates it) and the
        // open-ended last segment holds every remaining downbeat.
        unreachable!("meter map is empty")
    }

    /// Subdivisions one beat is divided into for a `bar.beat.subdiv` position
    /// (subdiv is a 1-based index within the beat). A fixed quarter-note grid:
    /// 4 gives sixteenth-note resolution in 4/4. No per-project field exists
    /// for a transport `move`, so the resolution is a code constant.
    pub const SUBDIVISIONS_PER_BEAT: u64 = 4;

    /// The start frame of the given 1-based musical position `bar.beat`, with
    /// an optional 1-based `subdiv` of the beat, under the tempo/meter maps
    /// (the [`ClickLine::frame_of_beat`] beat math; subdiv 1 and no subdiv are
    /// the beat onset). Sub-beat offsets are rounded to a sample. Errors on a
    /// zero bar/beat/subdiv or a subdiv past the per-beat grid.
    pub fn frame_at_bar_beat(
        &self,
        bar: u64,
        beat: u64,
        subdiv: Option<u64>,
    ) -> Result<u64, String> {
        if bar == 0 {
            return Err("bar must be at least 1".into());
        }
        if beat == 0 {
            return Err("beat must be at least 1".into());
        }
        if let Some(s) = subdiv {
            if s == 0 {
                return Err("subdiv must be at least 1".into());
            }
            if s > Self::SUBDIVISIONS_PER_BEAT {
                return Err(format!(
                    "subdiv {s} exceeds the {} per-beat grid",
                    Self::SUBDIVISIONS_PER_BEAT
                ));
            }
        }
        let start_beat = self.beat_of_downbeat(bar - 1);
        let k = start_beat + (beat - 1);
        let frame = self.frame_of_beat(k);
        match subdiv {
            None | Some(1) => Ok(frame),
            Some(s) => {
                // Subdivide the actual played span of this beat (its start to
                // its next beat's start) so a tempo change mid-beat still
                // resolves a sub-beat onto the real grid, and round to sample.
                let span = self.frame_of_beat(k + 1).saturating_sub(frame);
                let sub = (span as f64 * (s - 1) as f64 / Self::SUBDIVISIONS_PER_BEAT as f64)
                    .round() as u64;
                Ok(frame + sub)
            }
        }
    }

    /// The fractional beat at frame `f`, interpolating linearly inside the
    /// containing tempo segment: the inverse of [`ClickLine::frame_of_fractional_beat`],
    /// so a capture at a grid frame lands back on its exact beat. Inside a
    /// constant-tempo segment the beat→frame mapping is linear, so a frame
    /// a fraction into a beat recovers that fraction exactly; the fraction
    /// is measured against the beat's own played span across a tempo
    /// boundary, matching the grid `frame_of_fractional_beat` uses. Used to
    /// timestamp a live automation arrival against the grid so sub-beat
    /// capture positions survive a mid-take rebase. Beats before the origin
    /// clamp to beat 0.
    pub fn fractional_beat_at_frame(&self, f: u64) -> f64 {
        if f <= self.frame_of_beat(0) {
            return 0.0;
        }
        let whole = self.beat_at_frame(f);
        let base = self.frame_of_beat(whole);
        let span = self
            .frame_of_beat(whole.saturating_add(1))
            .saturating_sub(base);
        let frac = if span == 0 {
            0.0
        } else {
            (f - base) as f64 / span as f64
        };
        whole as f64 + frac.clamp(0.0, 1.0)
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
    fn click_sample(&self, count_off: bool, is_downbeat: bool, offset: u64) -> f32 {
        if !self.config.enabled {
            return 0.0;
        }
        let tone = if count_off {
            &self.config.count_off
        } else if is_downbeat {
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
            let count_off = (k as u64) < self.count_off_beats();
            for f in 0..frames {
                let g = position + f as u64;
                if g < start {
                    continue;
                }
                if g >= start + self.click_frames {
                    break;
                }
                let v = self.click_sample(count_off, is_downbeat, g - start);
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

    fn grid_120_44() -> ClickLine {
        ClickLine::from_maps(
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
                count_off: ClickTone {
                    frequency_hz: 220.0,
                    gain: 0.8,
                },
            },
            &[TempoChange {
                at_beat: 0,
                bpm: 120.0,
            }],
            &[MeterChange {
                at_beat: 0,
                numerator: 4,
            }],
        )
        .unwrap()
    }

    #[test]
    fn frame_at_bar_beat_resolves_1_based_bars_beats_and_subdivs() {
        let line = grid_120_44();
        // 120 bpm at 48k: a 24000-frame beat, a 96000-frame bar.
        assert_eq!(line.frame_at_bar_beat(1, 1, None).unwrap(), 0);
        assert_eq!(line.frame_at_bar_beat(1, 2, None).unwrap(), 24_000);
        assert_eq!(line.frame_at_bar_beat(2, 1, None).unwrap(), 96_000);
        assert_eq!(line.frame_at_bar_beat(3, 2, None).unwrap(), 216_000);
        // Subdiv 1 is the beat onset; the beat is divided into 4 equal parts.
        assert_eq!(line.frame_at_bar_beat(3, 2, Some(1)).unwrap(), 216_000);
        assert_eq!(line.frame_at_bar_beat(3, 2, Some(2)).unwrap(), 222_000);
        assert_eq!(line.frame_at_bar_beat(3, 2, Some(4)).unwrap(), 234_000);
    }

    #[test]
    fn frame_at_bar_beat_counts_bars_against_the_real_meter_map() {
        // 4/4 for two bars, then 3/4 from beat 8: bars 1-2 have 4 beats, bar
        // 3 (beats 8-10) has 3, so bar 4 starts at beat 11, not beat 12.
        let line = ClickLine::from_maps(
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
                count_off: ClickTone {
                    frequency_hz: 220.0,
                    gain: 0.8,
                },
            },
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
        assert_eq!(line.frame_at_bar_beat(3, 1, None).unwrap(), 8 * 24_000);
        assert_eq!(line.frame_at_bar_beat(4, 1, None).unwrap(), 11 * 24_000);
        assert_eq!(line.frame_at_bar_beat(5, 1, None).unwrap(), 14 * 24_000);
    }

    #[test]
    fn fractional_beat_at_frame_recovers_exact_grid_frames() {
        let line = grid_120_44();
        // Round-trip against `frame_of_fractional_beat`: every exact grid
        // frame lands back on its beat, fractional sub-beat included.
        for k in [0.0f64, 1.0, 2.25, 4.0, 4.5, 8.75] {
            let frame = line.frame_of_fractional_beat(k);
            assert_eq!(
                line.fractional_beat_at_frame(frame),
                k,
                "beat {k} must round-trip from frame {frame}"
            );
        }
        // A mid-beat frame recovers the same fraction as the forward mapping
        // (120 bpm, 24000-frame beat: frame 54000 is beat 2.25).
        assert_eq!(line.fractional_beat_at_frame(54_000), 2.25);
        assert_eq!(line.fractional_beat_at_frame(108_000), 4.5);
        assert_eq!(line.fractional_beat_at_frame(0), 0.0);
    }

    #[test]
    fn fractional_beat_at_frame_inverts_across_a_tempo_boundary() {
        // 120 -> 240 bpm at beat 4: beat 4.25's frame is 99000, beat 5.5's
        // (with the 12000-frame beat span from beat 4 on) is 114000. The
        // inverse must recover the same beats.
        let line = ClickLine::from_maps(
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
                count_off: ClickTone {
                    frequency_hz: 220.0,
                    gain: 0.8,
                },
            },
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
        for k in [4.25, 4.5, 5.0, 5.5, 8.0] {
            let frame = line.frame_of_fractional_beat(k);
            assert_eq!(
                line.fractional_beat_at_frame(frame),
                k,
                "beat {k} must round-trip across the tempo boundary"
            );
        }
    }

    #[test]
    fn frame_of_fractional_beat_interpolates_within_the_containing_segment() {
        let line = grid_120_44();
        // 120 bpm: a 24000-frame beat, so beat 2.25 is a quarter into the
        // beat-2 span (48000 + 6000) and beat 4.5 halfway between 4 and 5.
        assert_eq!(line.frame_of_fractional_beat(0.0), 0);
        assert_eq!(line.frame_of_fractional_beat(2.25), 54_000);
        assert_eq!(line.frame_of_fractional_beat(4.0), 96_000);
        assert_eq!(line.frame_of_fractional_beat(4.5), 108_000);
        assert_eq!(
            line.frame_of_fractional_beat(4.0),
            line.frame_of_beat(4),
            "a whole beat lands on its exact grid frame"
        );
        // Negative beats clamp to beat 0, the timeline origin.
        assert_eq!(line.frame_of_fractional_beat(-3.0), 0);
    }

    #[test]
    fn frame_of_fractional_beat_stays_inside_the_beat_span_across_a_tempo_boundary() {
        // 120 -> 240 bpm at beat 4: beat 4.5's span is the beat-4 span only
        // (12000 frames), so it lands at 96000 + 6000, not on the old
        // 120-bpm span.
        let line = ClickLine::from_maps(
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
                count_off: ClickTone {
                    frequency_hz: 220.0,
                    gain: 0.8,
                },
            },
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
        assert_eq!(line.frame_of_fractional_beat(4.25), 96_000 + 3_000);
        assert_eq!(line.frame_of_fractional_beat(5.5), 96_000 + 12_000 + 6_000);
    }

    #[test]
    fn frame_at_bar_beat_rejects_zero_and_out_of_grid_subdivs() {
        let line = grid_120_44();
        assert!(line.frame_at_bar_beat(0, 1, None).is_err());
        assert!(line.frame_at_bar_beat(1, 0, None).is_err());
        assert!(line.frame_at_bar_beat(1, 1, Some(0)).is_err());
        assert!(line.frame_at_bar_beat(1, 1, Some(5)).is_err());
    }

    #[test]
    fn frame_at_bar_beat_resolves_huge_bars_in_bounded_time_and_stays_exact() {
        let line = grid_120_44();
        // Multi-million-bar positions match the exact 4/4 beat math (downbeat
        // `(bar - 1) * 4` at a 24000-frame beat); the arithmetic segment walk
        // must resolve them in O(#meter changes) instead of a one-beat scan,
        // which u64::MAX bars would never finish.
        for bar in [1u64, 2, 1_000, 10_000_000] {
            assert_eq!(
                line.frame_at_bar_beat(bar, 1, None).unwrap(),
                (bar - 1) * 4 * 24_000,
                "bar {bar}"
            );
        }
        // An absurdly large bar resolves instantly and stays monotonic: at or
        // past the frame of the last real beat, never wrapped backwards.
        let last_real_downbeat = u64::MAX / 4 * 4;
        let frame = line.frame_at_bar_beat(u64::MAX, 1, None).unwrap();
        assert!(frame >= line.frame_of_beat(last_real_downbeat));
    }
}

// Scenario tests for the click renderer: a 120 bpm 4/4 metronome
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
            count_off: ClickTone {
                frequency_hz: 220.0,
                gain: 0.8,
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
        // The count-off bar (beats 0..3) uses its own deeper tone, so the
        // count-in is unmistakable against the recorded cycle whose downbeat
        // follows at beat 4 with the first-beat tone.
        let pre = mono(&stream, 0, 2_400);
        let cycle = mono(&stream, 4 * 24_000, 2_400);
        assert_ne!(
            pre, cycle,
            "count-off and recorded-cycle downbeats must differ in tone"
        );
        let pre_hz = zero_crossings(&pre, 1e-3) as f64 / 0.05 / 2.0;
        let cycle_hz = zero_crossings(&cycle, 1e-3) as f64 / 0.05 / 2.0;
        assert!(
            (pre_hz - 220.0).abs() < 20.0,
            "count-off pitch {pre_hz} Hz, expected ~220 (deeper)"
        );
        assert!(
            (cycle_hz - 880.0).abs() < 30.0,
            "recorded-cycle downbeat pitch {cycle_hz} Hz, expected ~880"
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
            count_off: ClickTone {
                frequency_hz: 220.0,
                gain: 0.8,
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
            count_off: ClickTone {
                frequency_hz: 220.0,
                gain: 0.8,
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
            count_off: ClickTone {
                frequency_hz: 220.0,
                gain: 0.8,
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

// Live mid-session rebase: a whitelisted tempo/meter change
// re-anchors the grid at the currently sounding beat — played beats keep
// their exact frames, the grid continues at the new document's values — and a
// faster tempo jump that would put the next beat in the past slides the anchor
// forward so no click is skipped.
#[cfg(test)]
mod rebased_tests {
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
            count_off: ClickTone {
                frequency_hz: 220.0,
                gain: 0.8,
            },
        }
    }

    fn line() -> ClickLine {
        ClickLine::from_maps(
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
        .unwrap()
    }

    fn tempo(bpm: f64) -> Vec<TempoChange> {
        vec![TempoChange { at_beat: 0, bpm }]
    }

    fn meter(num: u32) -> Vec<MeterChange> {
        vec![MeterChange {
            at_beat: 0,
            numerator: num,
        }]
    }

    #[test]
    fn slower_tempo_anchors_at_the_current_beat_without_moving_played_beats() {
        // 120 -> 100 bpm noticed at frame 50000 (beat 2 of the 120 bpm grid).
        // Beats 0..=2 keep their frames; beat 3 onward land at the new period
        // (48000 * 60 / 100 = 28800) from the anchored beat.
        let rebased = line()
            .rebased_from(&tempo(100.0), &meter(4), 50_000)
            .unwrap();
        assert_eq!(rebased.frame_of_beat(0), 0);
        assert_eq!(rebased.frame_of_beat(1), 24_000);
        assert_eq!(
            rebased.frame_of_beat(2),
            48_000,
            "anchored beat keeps its frame"
        );
        assert_eq!(rebased.frame_of_beat(3), 48_000 + 28_800);
        assert_eq!(rebased.frame_of_beat(4), 48_000 + 2 * 28_800);
        // The grid is strictly increasing from the anchor: no doubled beat.
        assert!(rebased.frame_of_beat(3) > rebased.frame_of_beat(2));
        // The tone config (and the downbeat at 0) survives re-anchoring.
        assert_eq!(rebased.config, line().config);
        assert!(rebased.is_downbeat(0));
    }

    #[test]
    fn meter_change_rederives_the_downbeat_from_the_anchored_beat() {
        // 4/4 -> 3/4 at beat 2 (frame 50000): downbeats re-derive from beat 2.
        let rebased = line()
            .rebased_from(&tempo(120.0), &meter(3), 50_000)
            .unwrap();
        assert!(rebased.is_downbeat(0), "beat 0 keeps the old downbeat");
        assert!(rebased.is_downbeat(2), "the anchored beat is a downbeat");
        assert!(rebased.is_downbeat(5), "3-grid from 2: 2, 5, 8");
        assert!(!rebased.is_downbeat(4), "beat 4 is no longer a downbeat");
        assert!(!rebased.is_downbeat(3), "beat 3 must not be a downbeat");
    }

    #[test]
    fn tempo_only_change_keeps_the_meter_phase() {
        // Tempo 120 -> 100 at frame 50000 (beat 2, not a multiple of 4): the
        // meter is unchanged, so the 4/4 downbeat phase must not re-anchor at
        // beat 2 — beat 4 stays the bar start.
        let rebased = line()
            .rebased_from(&tempo(100.0), &meter(4), 50_000)
            .unwrap();
        assert!(
            !rebased.is_downbeat(2),
            "a tempo-only change must not re-phrase the meter"
        );
        assert!(rebased.is_downbeat(4), "beat 4 stays the bar start");
        assert!(!rebased.is_downbeat(6));
        assert!(rebased.is_downbeat(8));
    }

    #[test]
    fn fast_tempo_jump_slides_the_anchor_so_no_click_is_skipped() {
        // 120 -> 240 bpm noticed late in beat 2 (frame 70000; beat 2 at 48000,
        // beat 3 at 72000). Anchoring at beat 2 would put beat 3 at
        // 48000 + 12000 = 60000 — already past the swap window — so the anchor
        // slides to beat 3, keeping its frame and starting the new tempo from
        // beat 4. Every post-swap beat is strictly in the future.
        let swap = 70_000 + QUANTUM as u64; // 71104
        let rebased = line()
            .rebased_from(&tempo(240.0), &meter(4), 70_000)
            .unwrap();
        assert_eq!(
            rebased.frame_of_beat(3),
            72_000,
            "beat 3 keeps its old frame"
        );
        assert_eq!(rebased.frame_of_beat(4), 72_000 + 12_000);
        assert_eq!(rebased.frame_of_beat(5), 72_000 + 24_000);
        assert!(
            rebased.frame_of_beat(4) > swap,
            "the first post-anchor beat must be audible after the swap"
        );
    }

    #[test]
    fn future_map_change_is_preserved_by_the_rebase() {
        // The document adds a tempo change at beat 4 while the grid is at beat
        // 2: the in-effect tempo at 2 is unchanged, so it is not re-anchored,
        // and the new change at beat 4 still applies.
        let new_tempo = vec![
            TempoChange {
                at_beat: 0,
                bpm: 120.0,
            },
            TempoChange {
                at_beat: 4,
                bpm: 90.0,
            },
        ];
        let rebased = line().rebased_from(&new_tempo, &meter(4), 50_000).unwrap();
        assert_eq!(rebased.frame_of_beat(2), 48_000);
        assert_eq!(rebased.frame_of_beat(3), 72_000);
        assert_eq!(rebased.frame_of_beat(4), 96_000);
        // 90 bpm period = 32000 frames.
        assert_eq!(rebased.frame_of_beat(5), 96_000 + 32_000);
    }

    #[test]
    fn rebase_at_beat_zero_rebuilds_from_the_whole_new_map() {
        // Noticed before anything played: the anchor is beat 0, so the rebase
        // is the full new document map (a genuine rebuild).
        let rebased = line().rebased_from(&tempo(100.0), &meter(3), 0).unwrap();
        assert_eq!(rebased.frame_of_beat(2), 2 * 28_800);
        assert!(rebased.is_downbeat(3), "3-grid from 0: 0, 3, 6");
    }

    #[test]
    fn rebase_of_malformed_new_map_fails_fast() {
        assert!(
            line().rebased_from(&[], &meter(4), 50_000).is_err(),
            "empty tempo map"
        );
        assert!(
            line().rebased_from(&tempo(0.0), &meter(4), 50_000).is_err(),
            "zero bpm"
        );
        assert!(
            line()
                .rebased_from(&tempo(120.0), &meter(0), 50_000)
                .is_err(),
            "zero numerator"
        );
    }

    #[test]
    fn rebase_preserves_an_existing_tempo_change_before_the_anchor() {
        // The line already steps 120 -> 240 at beat 4; rebase it to a flat
        // 100 bpm while playing at beat 6: beats 0..=6 keep the old grid
        // (including the old step at 4), then continue at 100.
        let stepped = ClickLine::from_maps(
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
        // Beat 6 starts at 4*24000 + 2*12000 = 120000 (the step at 4 applies).
        let rebased = stepped
            .rebased_from(&tempo(100.0), &meter(4), 120_000)
            .unwrap();
        assert_eq!(
            rebased.frame_of_beat(4),
            96_000,
            "old step at beat 4 unchanged"
        );
        assert_eq!(rebased.frame_of_beat(6), 120_000);
        // New tempo takes effect from beat 6.
        assert_eq!(rebased.frame_of_beat(7), 120_000 + 28_800);
    }
}

#[cfg(test)]
mod rebased_same_values {
    use super::*;
    use interfaces::{MeterChange, TempoChange};

    #[test]
    fn rebase_with_unchanged_values_at_beat_zero_is_not_an_empty_grid() {
        // Re-gridging an untouched document before playback (frame 0) must not
        // produce an empty map even though the anchor's value is unchanged.
        let line = ClickLine::from_maps(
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
                count_off: ClickTone {
                    frequency_hz: 220.0,
                    gain: 0.8,
                },
            },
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
        let rebased = line
            .rebased_from(
                &[TempoChange {
                    at_beat: 0,
                    bpm: 120.0,
                }],
                &[MeterChange {
                    at_beat: 0,
                    numerator: 4,
                }],
                0,
            )
            .unwrap();
        assert_eq!(rebased.frame_of_beat(3), 3 * 24_000);
        assert!(rebased.is_downbeat(4));
    }
}
