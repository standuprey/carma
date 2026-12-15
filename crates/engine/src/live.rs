//! Live automation capture held by a recording take: the live grid the
//! arrival frames convert against, the in-memory episode of captured points
//! and the per-clip channel mixes that swap in the merged document +
//! episode automation at a quantum boundary.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use config::{ChannelAutomation, CurvePoint, Interpolation};
use metronome::ClickLine;
use playback::ChannelMix;

/// One automated parameter of a track or bus.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum Param {
    Gain,
    Pan,
}

impl Param {
    pub(crate) fn as_str(&self) -> &'static str {
        match self {
            Param::Gain => "gain",
            Param::Pan => "pan",
        }
    }
}

/// An automation target: `tracks.<id>.<gain|pan>` or `buses.<id>.<gain|pan>`.
/// The id itself is opaque — existence is validated by the daemon against the
/// document; the engine just keys the episode and merges by target.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) enum AutomTarget {
    Track { id: String, param: Param },
    Bus { id: String, param: Param },
}

impl AutomTarget {
    /// Parses a wire `target` into its category, id and parameter. A shape
    /// other than `tracks|<buses>.<id>.<gain|pan>` is an error.
    pub(crate) fn parse(s: &str) -> Result<AutomTarget, String> {
        let parts: Vec<&str> = s.split('.').collect();
        if parts.len() != 3 {
            return Err(format!("expected tracks|buses.<id>.<gain|pan>, got {s}"));
        }
        let param = match parts[2] {
            "gain" => Param::Gain,
            "pan" => Param::Pan,
            other => {
                return Err(format!(
                    "unknown automation parameter {other} (want gain or pan): {s}"
                ));
            }
        };
        let id = parts[1].to_string();
        if id.is_empty() {
            return Err(format!("automation target needs a non-empty id: {s}"));
        }
        match parts[0] {
            "tracks" => Ok(AutomTarget::Track { id, param }),
            "buses" => Ok(AutomTarget::Bus { id, param }),
            other => Err(format!(
                "unknown automation category {other} (want tracks or buses): {s}"
            )),
        }
    }
}

/// The per-clip recipe a take line's mix is rebuilt from: the track/bus
/// configs and their document automation curves. A live-captured point merges
/// into the covered parameter and [`ChannelMix::from_automation`] rebinds it.
#[derive(Debug, Clone)]
pub(crate) struct LiveRecipe {
    pub(crate) track: config::TrackConfig,
    pub(crate) bus: config::BusConfig,
    pub(crate) track_auto: ChannelAutomation,
    pub(crate) bus_auto: ChannelAutomation,
}

/// The live-grid pointer the take uses for frame→beat conversion. `None` until
/// it is actually needed: a plain take that never captures automation and has
/// neither a metronome nor document curves imposes no `tempo` requirement, and
/// a take that can't produce a grid (no `tempo` map) simply refuses automation
/// capture.
/// The live grid + episode + mix state a session keeps for automation: the
/// frame→beat grid, the in-memory points of one capture session, and the
/// per-clip channel mixes that swap in merged document + captured automation
/// at a quantum boundary. Held by a recording take (`CarmaEngine::live`) and,
/// with the same shape, by a playback session (`CarmaEngine::playback_live`)
/// so `send autom` during `send play` applies live and an armed stop can
/// merge the gathered episode like a take finalize does.
#[derive(Clone)]
pub(crate) struct LiveSession {
    pub(crate) grid: Arc<Mutex<Option<ClickLine>>>,
    pub(crate) data: Arc<Mutex<LiveData>>,
}

/// The live capture data of one take: the episode and per-clip mix handles,
/// kept behind one lock so appending a point and rebinding the affected mixes
/// is atomic. The grid lives separately (it is shared with the metronome line
/// when one is on, and is what a tempo rebase moves).
pub(crate) struct LiveData {
    pub(crate) episodes: HashMap<AutomTarget, Vec<(f64, f64)>>,
    pub(crate) mixes: Vec<Arc<Mutex<ChannelMix>>>,
    pub(crate) recipes: Vec<LiveRecipe>,
}

impl LiveData {
    /// The captured points for one target, empty when none.
    fn points_for(&self, target: &AutomTarget) -> &[(f64, f64)] {
        self.episodes.get(target).map_or(&[], |v| v.as_slice())
    }

    /// A line's mix rebuilt from the document curves plus **every** captured
    /// point on the line's track and bus, so a later capture on one parameter
    /// never discards an earlier live point on another. Each parameter merges
    /// its document curve with its own captured points; the first capture steps
    /// in (a hold boundary) and later ones glide linearly.
    fn mix_for(&self, recipe: &LiveRecipe, grid: &ClickLine) -> Result<ChannelMix, String> {
        let track_id = recipe.track.id.as_deref().unwrap_or_default();
        let bus_id = recipe.bus.id.as_deref().unwrap_or_default();
        let merged_track = ChannelAutomation {
            gain: merge_param(
                &recipe.track_auto.gain,
                self.points_for(&AutomTarget::Track {
                    id: track_id.to_string(),
                    param: Param::Gain,
                }),
                recipe.track.gain.unwrap_or(1.0),
            ),
            pan: merge_param(
                &recipe.track_auto.pan,
                self.points_for(&AutomTarget::Track {
                    id: track_id.to_string(),
                    param: Param::Pan,
                }),
                recipe.track.pan.unwrap_or(0.0),
            ),
        };
        let merged_bus = ChannelAutomation {
            gain: merge_param(
                &recipe.bus_auto.gain,
                self.points_for(&AutomTarget::Bus {
                    id: bus_id.to_string(),
                    param: Param::Gain,
                }),
                recipe.bus.gain.unwrap_or(1.0),
            ),
            pan: merge_param(
                &recipe.bus_auto.pan,
                self.points_for(&AutomTarget::Bus {
                    id: bus_id.to_string(),
                    param: Param::Pan,
                }),
                recipe.bus.pan.unwrap_or(0.0),
            ),
        };
        ChannelMix::from_automation(
            &recipe.track,
            &recipe.bus,
            Some(&merged_track),
            Some(&merged_bus),
            Some(grid),
        )
    }

    /// Rebuilds the mixes of every line `target` reaches (its track for a
    /// track target, its bus for a bus target), each from the full episode, so
    /// the captured value applies from the next render window.
    pub(crate) fn apply_point(
        &mut self,
        target: &AutomTarget,
        grid: &ClickLine,
    ) -> Result<(), String> {
        let targets: Vec<usize> = self
            .recipes
            .iter()
            .enumerate()
            .filter_map(|(idx, recipe)| {
                let hits = match target {
                    AutomTarget::Track { id, .. } => {
                        recipe.track.id.as_deref() == Some(id.as_str())
                    }
                    AutomTarget::Bus { id, .. } => recipe.bus.id.as_deref() == Some(id.as_str()),
                };
                hits.then_some(idx)
            })
            .collect();
        for idx in targets {
            let recipe = self.recipes[idx].clone();
            let mix = self.mix_for(&recipe, grid)?;
            *self.mixes[idx].lock().unwrap() = mix;
        }
        Ok(())
    }
}

/// Merges the document curve of one parameter with the live-captured points:
/// document points strictly before the first captured beat survive (the doc
/// value rules up to the first capture), then the captured points take over —
/// the first one steps to the captured value (a hold boundary, so the value
/// before is the doc/static one), the later ones glide linearly, and the
/// value edge-sustains where the performer left it. When no document point
/// covers the pre-capture region the static value is represented by a beat-0
/// point so the pre-capture region stays at the channel's static value.
fn merge_param(doc: &[CurvePoint], live: &[(f64, f64)], static_value: f64) -> Vec<CurvePoint> {
    if live.is_empty() {
        return doc.to_vec();
    }
    let first = live[0].0;
    let mut out: Vec<CurvePoint> = Vec::new();
    for p in doc {
        if p.at_beats < first {
            out.push(*p);
        }
    }
    if out.is_empty() && first > 0.0 {
        out.push(CurvePoint {
            at_beats: 0.0,
            value: static_value,
            intp: Interpolation::Hold,
        });
    }
    for (i, &(beat, value)) in live.iter().enumerate() {
        if out.last().is_some_and(|p| p.at_beats == beat) {
            // A duplicate beat (degenerate consecutive arrivals) keeps the
            // later value; the segment flags stay as assigned by index.
            let last = out.last_mut().unwrap();
            last.value = value;
            if i > 0 {
                last.intp = Interpolation::Linear;
            }
            continue;
        }
        out.push(CurvePoint {
            at_beats: beat,
            value,
            intp: if i == 0 {
                Interpolation::Hold
            } else {
                Interpolation::Linear
            },
        });
    }
    out
}

impl LiveSession {
    /// Builds the grid on first use from the project's `tempo`/`meter` maps
    /// (fails when the project has no usable map, so an automation capture
    /// without a grid is refused rather than timestamped to nothing).
    pub(crate) fn ensure_grid(&self, config_path: &std::path::Path) -> Result<(), String> {
        let mut g = self.grid.lock().unwrap();
        if g.is_none() {
            *g = Some(
                crate::CarmaEngine::click_line_from_file(config_path).map_err(|e| e.to_string())?,
            );
        }
        Ok(())
    }

    /// A copy of the bound grid, building it first if needed.
    pub(crate) fn grid_for_binding(
        &self,
        config_path: &std::path::Path,
    ) -> Result<ClickLine, String> {
        self.ensure_grid(config_path)?;
        Ok(self
            .grid
            .lock()
            .unwrap()
            .as_ref()
            .expect("protected")
            .clone())
    }

    /// Appends a captured point: converts `grid_frame` (a take/automation
    /// grid frame) to a fractional beat against the live grid, records it in
    /// the episode, and rebinds the affected monitor mixes so the value
    /// applies from the next render window. Returns the fractional beat the
    /// point landed on. Building the grid on first use requires `config_path`.
    pub(crate) fn push(
        &self,
        target: &AutomTarget,
        config_path: &std::path::Path,
        grid_frame: u64,
        value: f64,
    ) -> Result<f64, String> {
        self.ensure_grid(config_path)?;
        let beat = self
            .grid
            .lock()
            .unwrap()
            .as_ref()
            .expect("grid built above")
            .fractional_beat_at_frame(grid_frame);
        let mut data = self.data.lock().unwrap();
        data.episodes
            .entry(target.clone())
            .or_default()
            .push((beat, value));
        let grid = self.grid_for_binding(config_path)?;
        data.apply_point(target, &grid)?;
        Ok(beat)
    }

    /// A snapshot of the episode keyed by target string, in arrival (beat)
    /// order, so a supervisor or test can read exactly what was captured.
    pub(crate) fn episode_snapshot(&self) -> Vec<(String, Vec<(f64, f64)>)> {
        let data = self.data.lock().unwrap();
        let mut out: Vec<(String, Vec<(f64, f64)>)> = Vec::new();
        for (target, points) in &data.episodes {
            out.push((target_key(target), points.clone()));
        }
        out.sort_by(|a, b| a.0.cmp(&b.0));
        out
    }
}

/// The wire-format key of a target, so a snapshot reads back the same string
/// the client sent.
fn target_key(target: &AutomTarget) -> String {
    match target {
        AutomTarget::Track { id, param } => format!("tracks.{id}.{}", param.as_str()),
        AutomTarget::Bus { id, param } => format!("buses.{id}.{}", param.as_str()),
    }
}

impl crate::CarmaEngine {
    /// Feeds one live automation point into the running take: parses the
    /// target, converts the arrival session-clock frame to a fractional beat
    /// against the live grid, appends `{ beat, value }` to the episode and
    /// rebinds the affected monitor mixes so the value applies within one
    /// quantum. The take is expected (by the daemon) to be recording before
    /// this is called; a take that is not capturing automation rejects the
    /// point. Returns the fractional beat the point landed on, so the caller
    /// can echo it in the ack.
    pub fn push_automation(&self, target: &str, frame: u64, value: f64) -> Result<f64, String> {
        let parsed = AutomTarget::parse(target)?;
        let Some(live) = &self.live else {
            return Err("no recording take".into());
        };
        let Some(config_path) = self.plan_source.as_ref().map(|(p, _)| p.as_path()) else {
            return Err("no project plan for this take".into());
        };
        let grid_frame = frame.saturating_sub(self.recording_offset);
        live.push(&parsed, config_path, grid_frame, value)
    }

    /// Feeds one live automation point into a running playback session
    /// (scratch, or a take of an armed pass): parses the target, converts the
    /// current session-clock frame to a fractional beat against the playback's
    /// silent grid, and re-binds the affected mixes so the value applies
    /// within one quantum. The point gathers in the session's episode exactly
    /// like a take's — the daemon decides at stop whether an armed session
    /// merges it into the document. No playback session rejects the point.
    pub fn push_playback_automation(&self, target: &str, value: f64) -> Result<f64, String> {
        use interfaces::Clock;
        let parsed = AutomTarget::parse(target)?;
        let Some(live) = &self.playback_live else {
            return Err("no playback session".into());
        };
        let Some(config_path) = self.plan_source.as_ref().map(|(p, _)| p.as_path()) else {
            return Err("no project plan for this session".into());
        };
        let frame = self.clock.lock().unwrap().now();
        live.push(&parsed, config_path, frame, value)
    }

    /// A snapshot of the active session's automation episode (the take's, or
    /// the playback session's when no take is running; empty when neither is
    /// capturing). Returns `(target, [(beat, value) ...])` in ascending beat
    /// order.
    pub fn automation_episode(&self) -> Vec<(String, Vec<(f64, f64)>)> {
        if let Some(live) = &self.live {
            return live.episode_snapshot();
        }
        match &self.playback_live {
            Some(live) => live.episode_snapshot(),
            None => Vec::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn target_parse_accepts_tracks_and_buses_with_gain_or_pan() {
        let t = AutomTarget::parse("tracks.trk-1.gain").unwrap();
        assert_eq!(
            t,
            AutomTarget::Track {
                id: "trk-1".into(),
                param: Param::Gain
            }
        );
        let b = AutomTarget::parse("buses.master.pan").unwrap();
        assert_eq!(
            b,
            AutomTarget::Bus {
                id: "master".into(),
                param: Param::Pan
            }
        );
        for bad in [
            "gain",
            "tracks.trk-1",
            "tracks..gain",
            "tracks.trk-1.mute",
            "inputs.trk-1.gain",
        ] {
            assert!(AutomTarget::parse(bad).is_err(), "{bad} must be refused");
        }
    }

    fn doc(points: &[(f64, f64)]) -> Vec<CurvePoint> {
        points
            .iter()
            .map(|&(at_beats, value)| CurvePoint {
                at_beats,
                value,
                intp: Interpolation::Linear,
            })
            .collect()
    }

    #[test]
    fn merge_captures_own_the_performed_span_and_hold_the_lead_in() {
        // Document curve from beat 0, capture starting at beat 4: the doc
        // points before beat 4 survive, beat 4 steps to the captured value
        // (hold boundary), the next capture glides linearly.
        let merged = merge_param(
            &doc(&[(0.0, 0.5), (8.0, 1.0)]),
            &[(4.0, 0.7), (6.0, 0.8)],
            1.0,
        );
        let beats: Vec<f64> = merged.iter().map(|p| p.at_beats).collect();
        assert_eq!(beats, vec![0.0, 4.0, 6.0]);
        assert_eq!(merged[0].value, 0.5, "doc point before the span survives");
        assert_eq!(merged[1].value, 0.7);
        assert_eq!(
            merged[1].intp,
            Interpolation::Hold,
            "first capture steps in"
        );
        assert_eq!(
            merged[2].intp,
            Interpolation::Linear,
            "later captures glide"
        );
    }

    #[test]
    fn merge_without_doc_points_holds_the_static_value_until_capture() {
        // No document curve: the static gain 1.0 rules until the first capture
        // (a beat-0 point), then the captured value. A capture at beat 0 needs
        // no synthetic start point.
        let merged = merge_param(&[], &[(4.0, 0.7)], 1.0);
        assert_eq!(merged[0].at_beats, 0.0);
        assert_eq!(merged[0].value, 1.0);
        assert_eq!(merged[1].at_beats, 4.0);
        assert_eq!(merged[1].value, 0.7);

        let at_zero = merge_param(&[], &[(0.0, 0.7)], 1.0);
        assert_eq!(at_zero.len(), 1, "no synthetic point colliding at beat 0");
        assert_eq!(at_zero[0].at_beats, 0.0);
        assert_eq!(at_zero[0].value, 0.7);
    }

    #[test]
    fn merge_drops_document_points_inside_the_performed_span() {
        // Document curve 0 -> 8; capture at beat 4 overrides from there on, so
        // the doc point at beat 8 is dropped and the value edge-sustains at the
        // last capture.
        let merged = merge_param(&doc(&[(0.0, 0.5), (8.0, 1.0)]), &[(4.0, 0.7)], 1.0);
        let beats: Vec<f64> = merged.iter().map(|p| p.at_beats).collect();
        assert_eq!(beats, vec![0.0, 4.0]);
    }
}
