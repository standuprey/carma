//! Deterministic non-realtime rendering: the same recipes and lines a live
//! `send play` session would plan, driven by the frame clock instead of wall
//! clock. No device, no daemon, no socket — the [`OfflineRender`] plan holds
//! only the renderable lines and their loop sections, and
//! [`OfflineRender::render_window`] mixes one window through the shared
//! `render_lines_window` the live workers use, so the mixdown and the
//! fake-sink live playback path agree byte-for-byte for the same range.

use std::path::Path;

use interfaces::{EngineError, PlaybackSource};

use crate::runtime::render_lines_window;
use crate::CarmaEngine;

/// One pre-bus stem: the renderable lines of one track (that track's audio and
/// midi recipes), each mixed with track automation only
/// ([`playback::ChannelMix::from_track_automation`]) — the bus's gain/pan/mute
/// are never folded in. Summing every stem and applying the bus reproduces the
/// mixdown within float summation-order noise while the bus processing is
/// linear; once a non-linear bus node lands the equality intentionally stops
/// holding (the stems stay pre-bus prints; the mixdown moves through the
/// submix place).
pub struct OfflineStem {
    /// The track's display name (name, else id, else `"<unnamed>"`), used by
    /// the render driver for the file name.
    pub name: String,
    pub lines: Vec<Box<dyn PlaybackSource + Send>>,
}

/// A document's playback timeline resolved for non-realtime rendering: the
/// per-track clip lines (with their automation folds and loop sections) plus
/// the midi lines through the instrument seam (a track's registered
/// instrument loads its stateful host session in-process, tail included; an
/// unbound track keeps the in-process tone double). Built by
/// [`CarmaEngine::plan_offline`]; rendered with [`OfflineRender::render_window`].
pub struct OfflineRender {
    lines: Vec<Box<dyn PlaybackSource + Send>>,
    /// Per-track pre-bus prints, one per track with clips, in document order.
    stems: Vec<OfflineStem>,
    sections: Vec<playback::LoopSection>,
    scratch: Vec<f32>,
}

impl OfflineRender {
    /// Renders the window `[position, position + out.len() / CHANNELS)` into
    /// `out` (interleaved stereo), folding the plan's loop sections exactly
    /// like the live playback worker does. Deterministic per frame from
    /// (document, clock): the same range and document always produce the
    /// same window.
    pub fn render_window(&mut self, position: u64, out: &mut [f32]) {
        let n = out.len() / interfaces::CHANNELS;
        let scratch = &mut self.scratch[..n * interfaces::CHANNELS];
        render_lines_window(&mut self.lines, &self.sections, position, out, scratch);
    }

    /// The pre-bus stem groups, one per track with clips, in document order.
    pub fn stems(&self) -> &[OfflineStem] {
        &self.stems
    }

    /// The longest remaining ring reported by the mixdown lines after the
    /// last rendered window; 0 when nothing is still sounding. Natural-end
    /// rendering uses it to keep going until a stateful instrument's tail has
    /// rung out.
    pub fn remaining_tail(&self) -> u64 {
        self.lines
            .iter()
            .map(|line| line.remaining_tail())
            .max()
            .unwrap_or(0)
    }

    /// Renders `stem`'s pre-bus window `[position, position + out.len() /
    /// CHANNELS)` into `out` (interleaved stereo), folding the plan's loop
    /// sections exactly like [`OfflineRender::render_window`]. The stem
    /// carries track automation only; the bus is never folded in.
    pub fn render_stem_window(&mut self, stem: usize, position: u64, out: &mut [f32]) {
        let n = out.len() / interfaces::CHANNELS;
        let scratch = &mut self.scratch[..n * interfaces::CHANNELS];
        render_lines_window(
            &mut self.stems[stem].lines,
            &self.sections,
            position,
            out,
            scratch,
        );
    }
}

impl CarmaEngine {
    /// Plans a project file for deterministic non-realtime rendering: the
    /// playback recipes and lines exactly as [`CarmaEngine::plan_playback`]
    /// would build them, minus the device route and sink. Midi lines render
    /// through the instrument seam — a track's registered instrument loads its
    /// stateful host session in-process (so a tail-emitting plugin rings
    /// out), an unbound track keeps the in-process tone double — and the
    /// metronome click is never part of a playback plan, so it cannot enter
    /// render output.
    pub fn plan_offline(config_path: &Path) -> Result<OfflineRender, EngineError> {
        let config = config::FileConfig::open(config_path)
            .map_err(|e| EngineError::Start(format!("not a project: {e}")))?;
        let base = config_path.parent().unwrap_or(std::path::Path::new("."));
        let sections = playback::resolve_loops(&config).map_err(EngineError::Start)?;
        let built = || -> Result<playback::BuiltPlayback, EngineError> {
            let built = playback::build_playback_recipes(&config, base, Some(&sections))
                .map_err(EngineError::Start)?;
            Self::merge_midi_recipes(&config, config_path, &sections, None, built, None, true)
                .map_err(EngineError::Start)
        };
        // The mixdown lines: the live fold, with registered instruments loaded
        // through their stateful host session. Stems need independent line
        // instances (each line is consumed once and its mix wrapper takes
        // ownership), so the stem plan re-resolves the document through the
        // same `built` closure and activates its own instrument sessions:
        // mixdown and stems agree because planning stays deterministic for the
        // same document and clock.
        let (lines, _live) = crate::plan::wrap_playback_live(&config, config_path, built()?)?;
        // Stems (pre-bus per-track prints, track automation only): the same
        // recipes grouped by track and mixed without the bus, so a stem is
        // exactly the ingredient the mixdown sums before the bus applies.
        // Group key is the track id (stable even for two same-named tracks);
        // each stem holds that track's whole recipe set — audio clips and
        // midi lines alike.
        let stems = build_offline_stems(&config, config_path, built()?)?;
        Ok(OfflineRender {
            lines,
            stems,
            sections,
            scratch: vec![0.0f32; interfaces::QUANTUM as usize * interfaces::CHANNELS],
        })
    }
}

/// Groups a fresh recipe plan by its tracks and wraps each recipe in a
/// pre-bus mix carrying track automation only
/// ([`playback::ChannelMix::from_track_automation`]) — the bus's
/// gain/pan/mute never enter a stem. `grid` binds any present curves exactly
/// like [`crate::plan::wrap_playback_live`] does, so a stem's automation
/// matches the mixdown's fold per frame.
fn build_offline_stems(
    config: &config::FileConfig,
    config_path: &Path,
    built: playback::BuiltPlayback,
) -> Result<Vec<OfflineStem>, EngineError> {
    let automation = config.automation();
    let docs_have_curves = automation
        .tracks
        .iter()
        .any(|(_, a)| !a.gain.is_empty() || !a.pan.is_empty())
        || automation
            .buses
            .iter()
            .any(|(_, a)| !a.gain.is_empty() || !a.pan.is_empty());
    let grid = if docs_have_curves {
        Some(CarmaEngine::click_line_from_file(config_path)?)
    } else {
        None
    };
    // Order recipes by their first occurrence (document order: the builder
    // walks tracks in order), one stem per track with clips.
    let mut order: Vec<String> = Vec::new();
    let mut by_track: std::collections::HashMap<String, Vec<playback::TakeClipRecipe>> =
        std::collections::HashMap::new();
    for recipe in built.recipes {
        // Group by track identity: the id when present (two same-named tracks
        // stay separate), else the name, else the unnamed placeholder.
        let key = recipe
            .track
            .id
            .clone()
            .or_else(|| recipe.track.name.clone())
            .unwrap_or_else(|| "<unnamed>".into());
        if !by_track.contains_key(&key) {
            order.push(key.clone());
        }
        by_track.entry(key).or_default().push(recipe);
    }
    let mut stems = Vec::with_capacity(order.len());
    for key in order {
        let recipes = by_track.remove(&key).unwrap_or_default();
        // Stem files are named by track name (the render driver's contract),
        // falling back to the id when the track has no display name.
        let name = recipes[0]
            .track
            .name
            .clone()
            .or_else(|| recipes[0].track.id.clone())
            .unwrap_or_else(|| "<unnamed>".into());
        let mut lines: Vec<Box<dyn PlaybackSource + Send>> = Vec::with_capacity(recipes.len());
        for recipe in recipes {
            let mix = playback::ChannelMix::from_track_automation(
                &recipe.track,
                recipe.track_auto.as_ref(),
                grid.as_ref(),
            )
            .map_err(EngineError::Start)?;
            lines.push(Box::new(playback::LiveMixLine::new(
                recipe.inner,
                std::sync::Arc::new(std::sync::Mutex::new(mix)),
            )));
        }
        stems.push(OfflineStem { name, lines });
    }
    Ok(stems)
}
