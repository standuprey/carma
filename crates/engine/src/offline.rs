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

/// A document's playback timeline resolved for non-realtime rendering: the
/// per-track clip lines (with their automation folds and loop sections) plus
/// the midi lines through the instrument seam (the in-process tone double,
/// exactly like a fake-surface live run). Built by
/// [`CarmaEngine::plan_offline`]; rendered with [`OfflineRender::render_window`].
pub struct OfflineRender {
    lines: Vec<Box<dyn PlaybackSource + Send>>,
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
}

impl CarmaEngine {
    /// Plans a project file for deterministic non-realtime rendering: the
    /// playback recipes and lines exactly as [`CarmaEngine::plan_playback`]
    /// would build them, minus the device route and sink. Midi lines render
    /// through the instrument seam with the in-process tone double (a fake
    /// run's instrument), and the metronome click is never part of a
    /// playback plan, so it cannot enter render output.
    pub fn plan_offline(config_path: &Path) -> Result<OfflineRender, EngineError> {
        let config = config::FileConfig::open(config_path)
            .map_err(|e| EngineError::Start(format!("not a project: {e}")))?;
        let base = config_path.parent().unwrap_or(std::path::Path::new("."));
        let sections = playback::resolve_loops(&config).map_err(EngineError::Start)?;
        let built = playback::build_playback_recipes(&config, base, Some(&sections))
            .map_err(EngineError::Start)?;
        // Midi joins the same plan a live run builds (notes bound to frames
        // through the beat grid), with no midi link: the in-process double.
        let built = Self::merge_midi_recipes(&config, config_path, &sections, None, built, None)
            .map_err(EngineError::Start)?;
        let (lines, _live) = crate::plan::wrap_playback_live(&config, config_path, built)?;
        Ok(OfflineRender {
            lines,
            sections,
            scratch: vec![0.0f32; interfaces::QUANTUM as usize * interfaces::CHANNELS],
        })
    }
}
