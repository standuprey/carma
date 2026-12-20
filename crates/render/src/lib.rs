//! Offline non-realtime rendering: the playback timeline to a 48 kHz 24-bit
//! WAV mixdown, deterministically from (document, clock). Stands alone —
//! reads `project.json` directly like `import`, needs no daemon, device or
//! socket — and reuses the engine's live plan machinery
//! ([`engine::CarmaEngine::plan_offline`]), so the mixdown byte-equals the
//! fake-sink live playback path for the same range and reruns are
//! byte-identical.

#![forbid(unsafe_code)]

use std::path::{Path, PathBuf};

use interfaces::{Recorder, RecorderError, CHANNELS, QUANTUM, SAMPLE_RATE};

/// Builds the recorder a render writes into; injectable so tests can model
/// write-error/disk-full behavior, mirroring the engine's `RecorderFactory`.
pub type RecorderFactory =
    Box<dyn Fn(&Path) -> Result<Box<dyn Recorder + Send>, RecorderError> + Send>;

/// One `carma render` invocation's options.
#[derive(Debug, Clone, Default)]
pub struct RenderOptions {
    /// `--from <bar.beat[.subdiv]|frame>`; default `playback.start.audio` else 0.
    pub from: Option<String>,
    /// `--to <bar.beat[.subdiv]|frame>` (exclusive end).
    pub to: Option<String>,
    /// `--bars <n>`: whole bars counted from the bar containing `--from`.
    pub bars: Option<u64>,
    /// `--output-dir`; default `<project>/render/` (the folder holding project.json).
    pub output_dir: Option<PathBuf>,
}

/// What a successful render produced.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RenderResult {
    /// The mixdown path written (the project folder name + `.wav`).
    pub mixdown: PathBuf,
    /// Total frames rendered in the range.
    pub frames: u64,
}

/// Renders `config_path`'s playback timeline to a 48 kHz 24-bit WAV mixdown
/// and returns where it landed. Deterministic per frame from (document,
/// clock): an identical invocation produces byte-identical output.
///
/// Errors before anything starts name the failure (an unresolved musical
/// position, an empty or forever-looped range, a plan failure); a write
/// error mid-render aborts the pass and removes the partial file, exactly
/// like the take path's cleanup.
pub fn render_offline(config_path: &Path, opts: &RenderOptions) -> Result<RenderResult, String> {
    render_offline_with_factory(
        config_path,
        opts,
        Box::new(|path| {
            let r = recorder::WavRecorder::open(path, SAMPLE_RATE, CHANNELS as u16)?;
            Ok(Box::new(r) as Box<dyn Recorder + Send>)
        }),
    )
}

/// [`render_offline`] with an injectable recorder factory, so tests can model
/// write failures; the partial-file cleanup is identical either way.
pub fn render_offline_with_factory(
    config_path: &Path,
    opts: &RenderOptions,
    factory: RecorderFactory,
) -> Result<RenderResult, String> {
    let config =
        config::FileConfig::open(config_path).map_err(|e| format!("not a project: {e}"))?;
    let base = project_base(config_path)?;
    let from = resolve_from(&config, config_path, opts.from.as_deref())?;
    let to = match (&opts.to, opts.bars) {
        (Some(raw), _) => resolve_position(raw, config_path)?,
        (None, Some(bars)) => resolve_bars_end(config_path, from, bars)?,
        (None, None) => natural_content_end(&config, config_path)?,
    };
    if to <= from {
        return Err("empty range: nothing to render".into());
    }
    // A forever loop inside the range without an explicit end has no content
    // end: error with a hint, never an endless render. Matched by overlap
    // (a section whose span covers the range, including one that started
    // before `--from`), never merely by its onset sitting inside the range.
    if opts.to.is_none() && opts.bars.is_none() {
        if let Some(section) = playback::resolve_loops(&config)
            .map_err(|e| format!("loops: {e}"))?
            .into_iter()
            .find(|s| s.passes.is_none() && s.start < to && s.end > from)
        {
            return Err(format!(
                "loop at {} repeats forever inside the range; give --to or --bars for an explicit end",
                section.start
            ));
        }
    }

    let output_dir = opts
        .output_dir
        .clone()
        .unwrap_or_else(|| base.join("render"));
    std::fs::create_dir_all(&output_dir)
        .map_err(|e| format!("cannot create output dir {}: {e}", output_dir.display()))?;
    let folder = base
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "project".to_string());
    let mixdown = output_dir.join(format!("{folder}.wav"));

    let mut plan =
        engine::CarmaEngine::plan_offline(config_path).map_err(|e| format!("render: {e}"))?;
    let mut recorder =
        factory(&mixdown).map_err(|e| format!("cannot open {}: {e}", mixdown.display()))?;
    let mut mix = vec![0.0f32; QUANTUM as usize * CHANNELS];
    let mut position = from;
    let mut rendered = 0u64;
    while position < to {
        let n = (to - position).min(QUANTUM as u64) as usize;
        let window = &mut mix[..n * CHANNELS];
        plan.render_window(position, window);
        if let Err(e) = recorder.push(window) {
            drop(recorder);
            let _ = std::fs::remove_file(&mixdown);
            return Err(format!("render write failed at frame {position}: {e}"));
        }
        position += n as u64;
        rendered += n as u64;
    }
    if let Err(e) = recorder.finalize() {
        // A finalize failure is a write failure: drop the recorder and remove
        // the partial file, exactly like a mid-window push error.
        drop(recorder);
        let _ = std::fs::remove_file(&mixdown);
        return Err(format!("render finalize failed: {e}"));
    }
    Ok(RenderResult {
        mixdown,
        frames: rendered,
    })
}

/// The folder holding `project.json` (the render's named output home).
fn project_base(config_path: &Path) -> Result<PathBuf, String> {
    // Canonicalize first so a `-c project.json` run from inside the project
    // still names the mixdown after the real project folder (a bare relative
    // `project.json` has an empty `parent()`).
    let canonical = config_path
        .canonicalize()
        .map_err(|e| format!("cannot resolve project file {}: {e}", config_path.display()))?;
    canonical.parent().map(Path::to_path_buf).ok_or_else(|| {
        format!(
            "cannot resolve project folder for {}",
            config_path.display()
        )
    })
}

/// Resolves `--from` to a frame: an explicit musical/absolute position,
/// else `playback.start.audio` resolved to frames (0 when absent or 0 ticks).
fn resolve_from(
    config: &config::FileConfig,
    config_path: &Path,
    raw: Option<&str>,
) -> Result<u64, String> {
    match raw {
        Some(raw) => resolve_position(raw, config_path),
        None => {
            let ticks = config.playback_config().start_ticks;
            if ticks == 0 {
                Ok(0)
            } else {
                config
                    .tick_to_frame(ticks)
                    .map_err(|e| format!("playback.start: {e}"))
            }
        }
    }
}

/// Parses a `bar.beat[.subdiv]` or bare-frame position and resolves it to an
/// absolute frame through the document's tempo/meter grid, exactly like
/// `carma send move`.
fn resolve_position(raw: &str, config_path: &Path) -> Result<u64, String> {
    let pos = engine::CarmaEngine::parse_move_position(raw).map_err(|e| format!("{e}: {raw}"))?;
    engine::CarmaEngine::resolve_move(&pos, config_path)
}

/// `--bars <n>`: whole bars counted from the bar containing `from` — the end
/// is the start of the `n`-th whole bar after that position, so the rendered
/// span covers `n` complete bars from `--from`'s bar. Errors when the
/// document has no usable tempo/meter maps (there is no grid to count bars
/// against).
fn resolve_bars_end(config_path: &Path, from: u64, bars: u64) -> Result<u64, String> {
    let line = grid_from_file(config_path)?;
    let beat = line.beat_at_frame(from);
    // The 1-based bar containing `from`: downbeats are strictly ordered, so
    // the bar index equals the count of downbeats at or before the beat
    // (beat 0 is bar 1's downbeat → bar 1).
    let from_bar = (0..=beat).filter(|&k| line.is_downbeat(k)).count() as u64;
    line.frame_at_bar_beat(from_bar.saturating_add(bars), 1, None)
}

/// The natural content end with no `--to`/`--bars`: the max over audio clip
/// ends (position + length in ticks resolved to frames) and midi clip
/// beat-ends (position + extent resolved through the grid). 0 when the
/// project has no clips, so an unbounded clipless render is an empty range.
fn natural_content_end(config: &config::FileConfig, config_path: &Path) -> Result<u64, String> {
    let mut end = 0u64;
    let tracks = config.tracks();
    let has_midi = tracks
        .iter()
        .any(|t| t.kind == config::TrackKind::Midi && !t.midi_clips.is_empty());
    let midi_grid = if has_midi {
        Some(grid_from_file(config_path)?)
    } else {
        None
    };
    for track in &tracks {
        for clip in &track.clips {
            if let Some(length_ticks) = clip.length_ticks {
                let end_ticks = clip.position_ticks.saturating_add(length_ticks);
                let frame = config.tick_to_frame(end_ticks)?;
                end = end.max(frame);
            }
        }
        if let (Some(line), true) = (midi_grid.as_ref(), track.kind == config::TrackKind::Midi) {
            for clip in &track.midi_clips {
                let extent = config::clip_extent_beats(clip);
                let frame = line.frame_of_fractional_beat(clip.position_beats + extent);
                end = end.max(frame);
            }
        }
    }
    Ok(end)
}

/// The document's tempo/meter grid (the same `ClickLine` math the engine
/// uses for musical positions, automation binding and midi rendering).
fn grid_from_file(config_path: &Path) -> Result<metronome::ClickLine, String> {
    let config =
        config::FileConfig::open(config_path).map_err(|e| format!("not a project: {e}"))?;
    let tempo = config.tempo_map();
    let meter = config.meter_map();
    let cfg = metronome::ClickLineConfig {
        enabled: false,
        count_off_bars: 0,
        bpm: tempo.first().map(|c| c.bpm).unwrap_or(120.0),
        numerator: meter.first().map(|c| c.numerator).unwrap_or(4),
        count_off: metronome::ClickTone {
            frequency_hz: 220.0,
            gain: 0.5,
        },
        first_beat: metronome::ClickTone {
            frequency_hz: 880.0,
            gain: 0.8,
        },
        other_beats: metronome::ClickTone {
            frequency_hz: 440.0,
            gain: 0.6,
        },
    };
    metronome::ClickLine::from_maps(cfg, &tempo, &meter)
        .map_err(|e| format!("tempo/meter maps: {e}"))
}

#[cfg(test)]
mod tests;
