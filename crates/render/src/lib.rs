//! Offline non-realtime rendering: the playback timeline to files in one
//! chosen format (wav 48 kHz 24-bit, ogg/vorbis or mp3 — encoder defaults,
//! no knobs), deterministically from (document, clock). Stands alone —
//! reads `project.json` directly like `import`, needs no daemon, device or
//! socket — and reuses the engine's live plan machinery
//! ([`engine::CarmaEngine::plan_offline`]), so the mixdown byte-equals the
//! fake-sink live playback path for the same range and reruns are
//! byte-identical per format. One invocation writes the mixdown and one
//! pre-bus stem per track with clips; Σ stems ≡ mixdown holds within float
//! summation-order noise while the bus processing is linear (a future
//! non-linear bus node intentionally breaks the equality — the stems stay
//! pre-bus prints, the mixdown moves through the submix place).

#![forbid(unsafe_code)]

use std::path::{Path, PathBuf};

use interfaces::{Recorder, RecorderError, CHANNELS, QUANTUM, SAMPLE_RATE};

/// Builds the recorder a render writes into; injectable so tests can model
/// write-error/disk-full behavior, mirroring the engine's `RecorderFactory`.
pub type RecorderFactory =
    Box<dyn Fn(&Path) -> Result<Box<dyn Recorder + Send>, RecorderError> + Send>;

/// The output format of one render invocation, applied to the mixdown and
/// every stem. Fixed encoder defaults, no knobs: wav is the native 48 kHz
/// 24-bit path; ogg and mp3 use the `encode` crate's fixed-default encoders.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RenderFormat {
    Wav,
    Ogg,
    Mp3,
}

impl RenderFormat {
    /// Parses a `--format` value; anything else is an error naming the flag.
    pub fn parse(raw: &str) -> Result<RenderFormat, String> {
        match raw.to_ascii_lowercase().as_str() {
            "wav" => Ok(RenderFormat::Wav),
            "ogg" => Ok(RenderFormat::Ogg),
            "mp3" => Ok(RenderFormat::Mp3),
            other => Err(format!(
                "unknown --format value: {other} (expected wav, ogg or mp3)"
            )),
        }
    }

    /// The file extension of the format.
    pub fn ext(&self) -> &'static str {
        match self {
            RenderFormat::Wav => "wav",
            RenderFormat::Ogg => "ogg",
            RenderFormat::Mp3 => "mp3",
        }
    }
}

/// One `carma render` invocation's options.
#[derive(Debug, Clone)]
pub struct RenderOptions {
    /// `--from <bar.beat[.subdiv]|frame>`; default `playback.start.audio` else 0.
    pub from: Option<String>,
    /// `--to <bar.beat[.subdiv]|frame>` (exclusive end).
    pub to: Option<String>,
    /// `--bars <n>`: whole bars counted from the bar containing `--from`.
    pub bars: Option<u64>,
    /// `--output-dir`; default `<project>/render/` (the folder holding project.json).
    pub output_dir: Option<PathBuf>,
    /// `--format wav|ogg|mp3`; default wav.
    pub format: RenderFormat,
}

impl Default for RenderOptions {
    fn default() -> Self {
        Self {
            from: None,
            to: None,
            bars: None,
            output_dir: None,
            format: RenderFormat::Wav,
        }
    }
}

/// What a successful render produced.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RenderResult {
    /// The mixdown path written (the project folder name + the format's ext).
    pub mixdown: PathBuf,
    /// The pre-bus stems written (one per track with clips, by track name).
    pub stems: Vec<PathBuf>,
    /// Total frames rendered in the range.
    pub frames: u64,
}

/// Renders `config_path`'s playback timeline to files in `opts.format` and
/// returns where they landed: the mixdown named after the project folder
/// plus one pre-bus stem per track with clips (by track name), all in
/// `--output-dir` (default `<project>/render/`), deterministic names, existing
/// files overwritten. Deterministic per frame from (document, clock): an
/// identical invocation produces byte-identical output per format.
///
/// Errors before anything starts name the failure (an unresolved musical
/// position, an empty or forever-looped range, a plan failure); a write
/// error mid-render aborts the pass and removes the partial file, exactly
/// like the take path's cleanup.
pub fn render_offline(config_path: &Path, opts: &RenderOptions) -> Result<RenderResult, String> {
    let format = opts.format;
    render_offline_with_factory(
        config_path,
        opts,
        Box::new(move |path| match format {
            RenderFormat::Wav => {
                let r = recorder::WavRecorder::open(path, SAMPLE_RATE, CHANNELS as u16)?;
                Ok(Box::new(r) as Box<dyn Recorder + Send>)
            }
            RenderFormat::Ogg => {
                let r = encode::OggRecorder::open(path)?;
                Ok(Box::new(r) as Box<dyn Recorder + Send>)
            }
            RenderFormat::Mp3 => {
                let r = encode::Mp3Recorder::open(path)?;
                Ok(Box::new(r) as Box<dyn Recorder + Send>)
            }
        }),
    )
}

/// [`render_offline`] with an injectable recorder factory, so tests can model
/// write failures; the partial-file cleanup is identical either way. The
/// factory opens the mixdown; stems reuse it with their own path.
pub fn render_offline_with_factory(
    config_path: &Path,
    opts: &RenderOptions,
    factory: RecorderFactory,
) -> Result<RenderResult, String> {
    let config =
        config::FileConfig::open(config_path).map_err(|e| format!("not a project: {e}"))?;
    let base = project_base(config_path)?;
    let from = resolve_from(&config, config_path, opts.from.as_deref())?;
    let explicit_end = opts.to.is_some() || opts.bars.is_some();
    let mut to = match (&opts.to, opts.bars) {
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
    let ext = opts.format.ext();
    let mixdown = output_dir.join(format!("{folder}.{ext}"));

    // One window buffer shared by every output file; each output is a full
    // pass over the range (a render of N tracks costs N+1 passes, bounded by
    // the same `to` frame every time).
    let mut mix = vec![0.0f32; QUANTUM as usize * CHANNELS];

    // Mixdown pass.
    let mut plan =
        engine::CarmaEngine::plan_offline(config_path).map_err(|e| format!("render: {e}"))?;
    let mut recorder =
        factory(&mixdown).map_err(|e| format!("cannot open {}: {e}", mixdown.display()))?;
    let mut position = from;
    let mut frames = 0u64;
    loop {
        if position >= to {
            if explicit_end {
                break;
            }
            // Without an explicit end, a stateful instrument's reported tail
            // extends the natural range until its delayed content has played
            // out (the content end is only where the notes/clips stop).
            let tail = plan.remaining_tail();
            if tail == 0 {
                break;
            }
            if tail == u64::MAX {
                drop(recorder);
                let _ = std::fs::remove_file(&mixdown);
                return Err(
                    "instrument tail never ends; give --to or --bars for an explicit end".into(),
                );
            }
            to = position.saturating_add(tail);
            continue;
        }
        let n = (to - position).min(QUANTUM as u64) as usize;
        let window = &mut mix[..n * CHANNELS];
        plan.render_window(position, window);
        if let Err(e) = recorder.push(window) {
            drop(recorder);
            let _ = std::fs::remove_file(&mixdown);
            return Err(format!("render write failed at frame {position}: {e}"));
        }
        position += n as u64;
        frames += n as u64;
    }
    if let Err(e) = recorder.finalize() {
        drop(recorder);
        let _ = std::fs::remove_file(&mixdown);
        return Err(format!("render finalize failed: {e}"));
    }
    let rendered = frames;

    // Stem passes: one per track with clips, each a fresh pass over the same
    // range rendering only that track's pre-bus lines. Slug collisions get
    // `-2`, `-3`… suffixes like the take/import naming, keeping names
    // deterministic per file.
    let mut stems = Vec::new();
    // Seed with the mixdown's file stem so a track named like the project
    // folder cannot overwrite the mixdown with its stem.
    let mut used_slugs: std::collections::HashSet<String> =
        std::collections::HashSet::from([folder.clone()]);
    let stem_count = plan.stems().len();
    for i in 0..stem_count {
        let base = stem_slug(&plan.stems()[i].name);
        let mut slug = base.clone();
        let mut n = 2usize;
        while !used_slugs.insert(slug.clone()) {
            slug = format!("{base}-{n}");
            n += 1;
        }
        let path = output_dir.join(format!("{slug}.{ext}"));
        let mut recorder =
            factory(&path).map_err(|e| format!("cannot open {}: {e}", path.display()))?;
        let mut position = from;
        while position < to {
            let n = (to - position).min(QUANTUM as u64) as usize;
            let window = &mut mix[..n * CHANNELS];
            plan.render_stem_window(i, position, window);
            if let Err(e) = recorder.push(window) {
                drop(recorder);
                let _ = std::fs::remove_file(&path);
                return Err(format!("render write failed at frame {position}: {e}"));
            }
            position += n as u64;
        }
        if let Err(e) = recorder.finalize() {
            drop(recorder);
            let _ = std::fs::remove_file(&path);
            return Err(format!("render finalize failed: {e}"));
        }
        stems.push(path);
    }

    Ok(RenderResult {
        mixdown,
        stems,
        frames: rendered,
    })
}

/// Slugifies a track name into a deterministic stem file stem (`config::slugify`
/// semantics), falling back to `track` for an empty result.
fn stem_slug(name: &str) -> String {
    let s = config::slugify(name);
    if s.is_empty() {
        "track".into()
    } else {
        s
    }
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
