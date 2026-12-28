//! Automated channel mixing: beat-keyed gain/pan curves replace a channel's
//! static values when rendering a playback line.
//!
//! [`Curve`] binds document breakpoints to the sample grid once at plan time
//! and evaluates them per sample (edge-sustained, hold/linear).
//! [`ChannelMix`] composes a track's and its bus's gain/pan into stereo
//! gains, using the curve when a parameter has one and the static channel
//! value otherwise — a curve *replaces* the static, never multiplies it (no
//! double application), and a track or bus mute stays a hard zero.
//! [`AutomationLine`] wraps a rendered line and applies that mix per frame.

#![forbid(unsafe_code)]

use config::{BusConfig, ChannelAutomation, CurvePoint, Interpolation, TrackConfig};
use interfaces::{PlaybackSource, CHANNELS};
use metronome::ClickLine;
use std::sync::{Arc, Mutex};

/// A gain/pan breakpoint curve bound to the sample grid: `frames[i]` is the
/// grid frame of `points[i].at.beats`, in strictly ascending order. `intp[i]`
/// is the interpolation of the segment *into* point `i` from point `i - 1`
/// (the first point's flag is unused; a missing flag means hold).
///
/// `cursor` is a cache for the render walk: per-frame lookups arrive in
/// ascending frame order, so each lookup resumes from the previously found
/// segment instead of re-searching from the start. It is a cache, not data,
/// so it is excluded from equality.
#[derive(Debug, Clone)]
pub struct Curve {
    frames: Vec<u64>,
    values: Vec<f64>,
    intp: Vec<Interpolation>,
    cursor: std::cell::Cell<usize>,
}

impl PartialEq for Curve {
    fn eq(&self, other: &Self) -> bool {
        self.frames == other.frames && self.values == other.values && self.intp == other.intp
    }
}

impl Curve {
    /// Binds `points` (in document order) to grid frames once per plan and
    /// validates the strict ascending order documents promise: a duplicate or
    /// descending beat is an error, never a silent pick (like `tempo[]`).
    pub fn from_points(points: &[CurvePoint], line: &ClickLine) -> Result<Curve, String> {
        let frames: Vec<u64> = points
            .iter()
            .map(|p| line.frame_of_fractional_beat(p.at_beats))
            .collect();
        for w in frames.windows(2) {
            if w[1] <= w[0] {
                return Err(format!(
                    "automation curve points must be strictly ascending by beat ({} after {})",
                    w[1], w[0]
                ));
            }
        }
        Ok(Curve {
            frames,
            values: points.iter().map(|p| p.value).collect(),
            intp: points.iter().map(|p| p.intp).collect(),
            cursor: std::cell::Cell::new(0),
        })
    }

    /// The grid frame of the curve's first point, if any: everything before it
    /// is *not* automation. Lets a mix hold the channel's static value before
    /// the curve starts (instead of the first point's value), so a curve that
    /// begins late never mutes the stretch before it.
    pub fn first_frame(&self) -> Option<u64> {
        self.frames.first().copied()
    }

    /// The curve's value at `frame`: the last value after the last point
    /// (edge sustain); between
    /// points, `hold` keeps the left value (jumping at the right point's
    /// frame) and `linear` interpolates across the segment.
    ///
    /// Sequential per-frame lookups (the render walk) resume from the
    /// previously found segment, so a window evaluates in O(1) amortized
    /// time; out-of-order lookups (tests, loop re-entry) fall back to a full
    /// search. Lookups are always exact: the cursor is only a search hint.
    pub fn value_at(&self, frame: u64) -> f64 {
        let n = self.frames.len();
        if n == 0 {
            self.cursor.set(0);
            return 0.0;
        }
        if frame <= self.frames[0] {
            self.cursor.set(0);
            return self.values[0];
        }
        if frame >= self.frames[n - 1] {
            self.cursor.set(n - 1);
            return self.values[n - 1];
        }
        // The segment `i` with `frames[i] <= frame < frames[i + 1]`. When
        // frames arrive ascending (the render walk), the answer cannot sit
        // before the cursor, so search forward from it only.
        let hint = self.cursor.get().min(n - 2);
        let start = if frame >= self.frames[hint] { hint } else { 0 };
        let i = start + self.frames[start + 1..].partition_point(|&f| f <= frame);
        self.cursor.set(i);
        if self.intp[i + 1] == Interpolation::Hold {
            return self.values[i];
        }
        let f0 = self.frames[i];
        let f1 = self.frames[i + 1];
        let v0 = self.values[i];
        let v1 = self.values[i + 1];
        if f1 == f0 {
            return v1;
        }
        let t = (frame - f0) as f64 / (f1 - f0) as f64;
        v0 + (v1 - v0) * t
    }
}

/// One automated-or-static parameter of a channel mix.
#[derive(Debug, Clone)]
struct MixParam {
    static_value: f64,
    curve: Option<Curve>,
}

impl MixParam {
    fn at(&self, frame: u64) -> f64 {
        match &self.curve {
            // Before the curve's first point the parameter is untouched: hold
            // the channel's static value, not the first automation value. This
            // keeps playback honest even for a saved curve that has no explicit
            // beat-0 lead point (older data, or a hand-written curve starting
            // late) — the pre-capture stretch sounds as it did live instead of
            // muted, so the start is never inverted.
            Some(curve) => match curve.first_frame() {
                Some(first) if frame < first => self.static_value,
                _ => curve.value_at(frame),
            },
            None => self.static_value,
        }
    }

    fn has_curve(&self) -> bool {
        self.curve.is_some()
    }
}

/// The per-frame stereo mix of one track routed through one bus: the track's
/// and the bus's gain and pan, each either the static channel value or a
/// bound automation curve. A curve on a parameter replaces its static value
/// everywhere (edge-sustained); a track or bus mute stays a hard zero.
#[derive(Debug, Clone)]
pub struct ChannelMix {
    track_gain: MixParam,
    track_pan: MixParam,
    bus_gain: MixParam,
    bus_pan: MixParam,
    muted: bool,
}

impl ChannelMix {
    /// Builds the mix for one track→bus pair from the channel configs and any
    /// `automation` curves for their ids. `grid` binds any present curves to
    /// the sample grid; it is `None` when no curve applies, so a document
    /// without automation never touches the metronome machinery. A caller
    /// re-invokes it to swap in merged document + live-captured points for a
    /// freshly captured (armed) playback mix.
    pub fn from_automation(
        track: &TrackConfig,
        bus: &BusConfig,
        track_auto: Option<&ChannelAutomation>,
        bus_auto: Option<&ChannelAutomation>,
        grid: Option<&ClickLine>,
    ) -> Result<ChannelMix, String> {
        let param = |static_value: f64, points: &[CurvePoint], grid: Option<&ClickLine>| {
            Ok(MixParam {
                static_value,
                curve: match grid {
                    Some(line) if !points.is_empty() => Some(Curve::from_points(points, line)?),
                    _ => None,
                },
            }) as Result<MixParam, String>
        };
        let track_auto = track_auto.cloned().unwrap_or_default();
        let bus_auto = bus_auto.cloned().unwrap_or_default();
        Ok(ChannelMix {
            muted: track.mute.unwrap_or(false) || bus.mute.unwrap_or(false),
            track_gain: param(track.gain.unwrap_or(1.0), &track_auto.gain, grid)?,
            track_pan: param(track.pan.unwrap_or(0.0), &track_auto.pan, grid)?,
            bus_gain: param(bus.gain.unwrap_or(1.0), &bus_auto.gain, grid)?,
            bus_pan: param(bus.pan.unwrap_or(0.0), &bus_auto.pan, grid)?,
        })
    }

    /// The stereo gains applied at `frame` under the mix.
    pub fn gains_at(&self, frame: u64) -> (f32, f32) {
        if self.muted {
            return (0.0, 0.0);
        }
        let track_gain = self.track_gain.at(frame);
        let track_pan = self.track_pan.at(frame);
        let bus_gain = self.bus_gain.at(frame);
        let bus_pan = self.bus_pan.at(frame);
        let (tl, tr) = pan_pair(track_pan);
        let (bl, br) = pan_pair(bus_pan);
        (
            (track_gain * bus_gain * tl * bl) as f32,
            (track_gain * bus_gain * tr * br) as f32,
        )
    }

    /// Builds the pre-bus mix for one track: the track's gain and pan, each
    /// either the static channel value or a bound automation curve, with the
    /// bus at unity. Stems are pre-bus per-track prints, so they carry track
    /// automation only — bus gain/pan/mute are never folded in. A track mute
    /// stays a hard zero. `grid` binds any present curves to the sample grid
    /// (see [`ChannelMix::from_automation`]).
    pub fn from_track_automation(
        track: &TrackConfig,
        track_auto: Option<&ChannelAutomation>,
        grid: Option<&ClickLine>,
    ) -> Result<ChannelMix, String> {
        let param = |static_value: f64, points: &[CurvePoint], grid: Option<&ClickLine>| {
            Ok(MixParam {
                static_value,
                curve: match grid {
                    Some(line) if !points.is_empty() => Some(Curve::from_points(points, line)?),
                    _ => None,
                },
            }) as Result<MixParam, String>
        };
        let track_auto = track_auto.cloned().unwrap_or_default();
        Ok(ChannelMix {
            muted: track.mute.unwrap_or(false),
            track_gain: param(track.gain.unwrap_or(1.0), &track_auto.gain, grid)?,
            track_pan: param(track.pan.unwrap_or(0.0), &track_auto.pan, grid)?,
            bus_gain: param(1.0, &[], None)?,
            bus_pan: param(0.0, &[], None)?,
        })
    }

    /// Whether every parameter is static (no curve): the gains are constant,
    /// so the line can scale once per window instead of per frame.
    pub fn is_static(&self) -> bool {
        !self.muted
            && !self.track_gain.has_curve()
            && !self.track_pan.has_curve()
            && !self.bus_gain.has_curve()
            && !self.bus_pan.has_curve()
    }
}

/// Wraps a rendered line so the channel mix applies per frame: the inner
/// content renders first, then each sample is scaled by the mix's gains at
/// its grid frame. An all-static mix scales once per window; a curve is
/// evaluated sample-exactly, so a value change between quanta glides instead
/// of clicking. The position handed by the engine is the grid frame, so beat
/// positions stay sample-accurate through the loop folds of the caller.
pub struct AutomationLine {
    inner: Box<dyn PlaybackSource + Send>,
    mix: ChannelMix,
}

impl AutomationLine {
    pub(crate) fn new(inner: Box<dyn PlaybackSource + Send>, mix: ChannelMix) -> Self {
        Self { inner, mix }
    }
}

/// Wraps a rendered line with a channel mix held behind a shared handle, so a
/// live take can swap in merged document + captured-automation points without
/// rebuilding or re-opening the underlying content. Rendering behaves exactly
/// like [`AutomationLine`]: the inner content renders first, then each sample
/// is scaled by the mix's gains at its grid frame (an all-static mix scales
/// once per window; a curve is evaluated sample-exactly). The mix handle is
/// read under a short lock per window, so a daemon swapping the mix on a
/// captured point is observed from the next render boundary.
pub struct LiveMixLine {
    inner: Box<dyn PlaybackSource + Send>,
    mix: Arc<Mutex<ChannelMix>>,
}

impl LiveMixLine {
    /// Wraps `inner` so its content is scaled by whatever `mix` currently
    /// holds, read fresh each render window.
    pub fn new(inner: Box<dyn PlaybackSource + Send>, mix: Arc<Mutex<ChannelMix>>) -> Self {
        Self { inner, mix }
    }
}

impl PlaybackSource for LiveMixLine {
    fn remaining_tail(&self) -> u64 {
        self.inner.remaining_tail()
    }

    fn render(&mut self, position: u64, out: &mut [f32]) {
        self.inner.render(position, out);
        let frames = out.len() / CHANNELS;
        let mix = self.mix.lock().unwrap();
        if mix.is_static() {
            let (l, r) = mix.gains_at(position);
            if l == 1.0 && r == 1.0 {
                return;
            }
            for f in 0..frames {
                out[f * CHANNELS] *= l;
                out[f * CHANNELS + 1] *= r;
            }
            return;
        }
        for f in 0..frames {
            let (l, r) = mix.gains_at(position + f as u64);
            out[f * CHANNELS] *= l;
            out[f * CHANNELS + 1] *= r;
        }
    }
}

impl PlaybackSource for AutomationLine {
    fn remaining_tail(&self) -> u64 {
        self.inner.remaining_tail()
    }

    fn render(&mut self, position: u64, out: &mut [f32]) {
        self.inner.render(position, out);
        let frames = out.len() / CHANNELS;
        if self.mix.is_static() {
            let (l, r) = self.mix.gains_at(position);
            if l == 1.0 && r == 1.0 {
                return;
            }
            for f in 0..frames {
                out[f * CHANNELS] *= l;
                out[f * CHANNELS + 1] *= r;
            }
            return;
        }
        for f in 0..frames {
            let (l, r) = self.mix.gains_at(position + f as u64);
            out[f * CHANNELS] *= l;
            out[f * CHANNELS + 1] *= r;
        }
    }
}

/// Stereo balance gain pair for a pan value in `[-1.0, 1.0]`: center (`0.0`)
/// is exact unity `(1.0, 1.0)`, hard left (`-1.0`) is `(1.0, 0.0)`, hard right
/// (`+1.0`) is `(0.0, 1.0)`.
pub(crate) fn pan_pair(pan: f64) -> (f64, f64) {
    let p = pan.clamp(-1.0, 1.0);
    let l = if p > 0.0 { 1.0 - p } else { 1.0 };
    let r = if p < 0.0 { 1.0 + p } else { 1.0 };
    (l, r)
}

#[cfg(test)]
mod tests {
    use super::*;
    use config::{ChannelAutomation, FileConfig, Interpolation};

    /// A 120 bpm 4/4 grid (24000-frame beats) for binding tests.
    fn grid() -> ClickLine {
        ClickLine::from_maps(
            metronome::ClickLineConfig {
                enabled: false,
                count_off_bars: 0,
                count_off: metronome::ClickTone {
                    frequency_hz: 220.0,
                    gain: 0.8,
                },
                bpm: 120.0,
                numerator: 4,
                first_beat: metronome::ClickTone {
                    frequency_hz: 880.0,
                    gain: 0.8,
                },
                other_beats: metronome::ClickTone {
                    frequency_hz: 440.0,
                    gain: 0.6,
                },
            },
            &[interfaces::TempoChange {
                at_beat: 0,
                bpm: 120.0,
            }],
            &[interfaces::MeterChange {
                at_beat: 0,
                numerator: 4,
            }],
        )
        .unwrap()
    }

    fn points(pairs: &[(f64, f64, Interpolation)]) -> Vec<CurvePoint> {
        pairs
            .iter()
            .map(|&(at_beats, value, intp)| CurvePoint {
                at_beats,
                value,
                intp,
            })
            .collect()
    }

    #[test]
    fn curve_evaluates_hold_linear_and_edge_sustain() {
        let curve = Curve::from_points(
            &points(&[
                (0.0, 0.5, Interpolation::Hold),
                (4.0, 1.0, Interpolation::Linear),
            ]),
            &grid(),
        )
        .unwrap();
        // Edge sustain before the first point and after the last.
        assert_eq!(curve.value_at(0), 0.5);
        assert_eq!(curve.value_at(120_000), 1.0);
        // Linear interpolation between the bound frames (beat 2 = frame 48000).
        assert_eq!(curve.value_at(24_000), 0.625);
        assert_eq!(curve.value_at(48_000), 0.75);
        assert!(curve.value_at(96_000) == 1.0, "exact point frame");
    }

    #[test]
    fn curve_hold_pair_jumps_at_the_second_point() {
        let curve = Curve::from_points(
            &points(&[
                (0.0, 0.25, Interpolation::Hold),
                (2.0, 1.0, Interpolation::Hold),
            ]),
            &grid(),
        )
        .unwrap();
        assert_eq!(curve.value_at(0), 0.25);
        assert_eq!(curve.value_at(47_999), 0.25);
        assert_eq!(curve.value_at(48_000), 1.0, "the jump lands at the point");
        assert_eq!(curve.value_at(60_000), 1.0);
    }

    #[test]
    fn curve_rejects_descending_or_duplicate_beats() {
        let err = Curve::from_points(
            &points(&[
                (0.0, 0.5, Interpolation::Hold),
                (-1.0, 1.0, Interpolation::Hold),
            ]),
            &grid(),
        )
        .unwrap_err();
        assert!(err.contains("strictly ascending"), "got: {err}");

        // Negative beats clamp to beat 0, so a second point at a negative beat
        // collides with a beat-0 point: still caught.
        let err = Curve::from_points(
            &points(&[
                (0.0, 0.5, Interpolation::Hold),
                (0.0, 1.0, Interpolation::Hold),
            ]),
            &grid(),
        )
        .unwrap_err();
        assert!(err.contains("strictly ascending"), "got: {err}");
    }

    fn channel(gain: &[CurvePoint], pan: &[CurvePoint]) -> ChannelAutomation {
        ChannelAutomation {
            gain: gain.to_vec(),
            pan: pan.to_vec(),
        }
    }

    fn track_config(gain: Option<f64>, pan: Option<f64>, mute: Option<bool>) -> TrackConfig {
        TrackConfig {
            id: Some("trk-1".into()),
            name: None,
            kind: config::TrackKind::Audio,
            gain,
            pan,
            mute,
            output_bus: Some("bus-master".into()),
            instrument: None,
            soundbank: None,
            clips: vec![],
            midi_clips: vec![],
        }
    }

    fn bus_config(gain: Option<f64>, pan: Option<f64>, mute: Option<bool>) -> BusConfig {
        BusConfig {
            id: Some("bus-master".into()),
            name: None,
            gain,
            pan,
            mute,
            output_port: Some("out-main".into()),
        }
    }

    #[test]
    fn mix_uses_static_values_without_curves_matching_todays_composition() {
        // Track 0.5 × bus 0.5 = 0.25, hard-left track pan (L only), bus at
        // center: L 0.25, R 0 (matches the pre-automation builder math).
        let mix = ChannelMix::from_automation(
            &track_config(Some(0.5), Some(-1.0), None),
            &bus_config(Some(0.5), None, None),
            None,
            None,
            None,
        )
        .unwrap();
        assert_eq!(mix.gains_at(0), (0.25, 0.0));
        assert!(
            mix.is_static(),
            "an all-static mix skips the per-frame path"
        );
    }

    #[test]
    fn mix_curve_replaces_the_static_value_and_mute_stays_hard_zero() {
        // A flat 1.0 gain curve over a static 0.5 must render 1.0 (replaced,
        // not 0.5 × curve — no double application), and a bus mute must zero
        // the whole mix regardless of the curve.
        let flat = points(&[
            (0.0, 1.0, Interpolation::Hold),
            (4.0, 1.0, Interpolation::Hold),
        ]);
        let mix = ChannelMix::from_automation(
            &track_config(Some(0.5), None, None),
            &bus_config(None, None, None),
            Some(&channel(&flat, &[])),
            None,
            Some(&grid()),
        )
        .unwrap();
        assert_eq!(mix.gains_at(0), (1.0, 1.0));
        assert!(!mix.is_static());

        let muted = ChannelMix::from_automation(
            &track_config(Some(0.5), None, None),
            &bus_config(None, None, Some(true)),
            Some(&channel(&flat, &[])),
            None,
            Some(&grid()),
        )
        .unwrap();
        assert_eq!(muted.gains_at(0), (0.0, 0.0));
    }

    /// A DC line at `value` for the wrapper tests.
    struct DcLine(f32);
    impl PlaybackSource for DcLine {
        fn render(&mut self, _position: u64, out: &mut [f32]) {
            out.fill(self.0);
        }
    }

    #[test]
    fn automation_line_glides_across_a_point_inside_a_window() {
        // A linear 0->1 curve over one beat (0..24000). A single window
        // spanning the whole beat must ramp sample-exactly: frame 0 at 0.0
        // isn't useful on DC, so verify the endpoints and the midpoint of the
        // window instead.
        let ramp = points(&[
            (0.0, 0.0, Interpolation::Hold),
            (1.0, 1.0, Interpolation::Linear),
        ]);
        let mix = ChannelMix::from_automation(
            &track_config(Some(1.0), None, None),
            &bus_config(None, None, None),
            Some(&channel(&ramp, &[])),
            None,
            Some(&grid()),
        )
        .unwrap();
        let mut line = AutomationLine::new(Box::new(DcLine(1.0)), mix);

        // Window of 4 frames at position 12000: frames 12000..12004 land at
        // gains 0.5, 0.5000417, 0.5000833, 0.500125 — a per-frame glide, not a
        // per-window constant.
        let mut out = vec![0.0f32; 4 * CHANNELS];
        line.render(12_000, &mut out);
        let got: Vec<f32> = (0..4).map(|f| out[f * CHANNELS]).collect();
        assert!((got[0] - 0.5).abs() < 1e-6);
        assert!(
            (got[3] - got[0]).abs() > 1e-4,
            "the gain must change inside the window, got {got:?}"
        );

        // A window straddling the point at beat 1 (frame 24000) steps exactly
        // there under a hold curve: 0.0 at 23999, 1.0 at 24000.
        let hold = points(&[
            (0.0, 0.0, Interpolation::Hold),
            (1.0, 1.0, Interpolation::Hold),
        ]);
        let mix = ChannelMix::from_automation(
            &track_config(Some(1.0), None, None),
            &bus_config(None, None, None),
            Some(&channel(&hold, &[])),
            None,
            Some(&grid()),
        )
        .unwrap();
        let mut line = AutomationLine::new(Box::new(DcLine(1.0)), mix);
        let mut out = vec![0.0f32; 2 * CHANNELS];
        line.render(23_999, &mut out);
        assert_eq!(out[0], 0.0, "hold keeps the left value");
        assert_eq!(out[CHANNELS], 1.0, "the jump lands at the point frame");
    }

    #[test]
    fn from_doc_missing_automation_member_reads_empty() {
        // The reader contract: a document without the member plans with no
        // curves (guarded through the public config reader here).
        let dir = std::env::temp_dir().join(format!("carma_automcfg_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("project.json");
        std::fs::write(&path, r#"{"tempo": [{"bpm": 120}]}"#).unwrap();
        let cfg = FileConfig::open(&path).unwrap();
        assert!(cfg.automation().tracks.is_empty());
        assert!(cfg.automation().buses.is_empty());
        std::fs::remove_dir_all(&dir).ok();
    }
}
