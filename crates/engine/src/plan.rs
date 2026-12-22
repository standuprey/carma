//! Planning a session from a project file: `record`, `metronome`, and
//! `send play`. Each plan loads and validates the document, resolves its
//! output route against `ports.outputs`, and wires the engine before anything
//! starts, so any miss fails fast.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use audio_io::{FakeOutputSink, PipeWireOutputSink};
use interfaces::{Config, EngineError, PlaybackSource, TempoChange};
use metronome::{ClickLine, ClickLineConfig, ClickTone};
use serde_json::Value;

use crate::live::{LiveData, LiveRecipe, LiveSession};
use crate::runtime::SharedClickLine;
use crate::{
    CarmaEngine, MetronomePlan, PlaybackPlan, ProjectMidiTake, ProjectRecord, SessionMode, TakeBed,
};

/// Built-in metronome tone defaults (the project's canonical click) used when
/// a `metronome` block omits tones — e.g. a disabled block, which the
/// standalone metronome still plays as a route check.
const DEFAULT_DOWNBEAT_HZ: f64 = 880.0;
const DEFAULT_DOWNBEAT_GAIN: f64 = 0.8;
const DEFAULT_OTHER_HZ: f64 = 440.0;
const DEFAULT_OTHER_GAIN: f64 = 0.6;
/// The count-off default tone, an octave below the other-beat click: clearly
/// deeper than the whole recorded cycle, so the count-in is distinguishable
/// from the click a take records against.
const DEFAULT_COUNT_OFF_HZ: f64 = 220.0;
const DEFAULT_COUNT_OFF_GAIN: f64 = 0.8;

/// Wraps raw playback recipes in swappable live-mix lines and builds the
/// session's silent-grid live state: document curves bind at plan time, and
/// `send autom` during the session swaps a handle at a quantum boundary. A
/// silent grid binds any curves now and is built lazily on first capture for a
/// project with none yet (a project without a usable tempo map then refuses
/// automation). Shared by a
/// fresh [`CarmaEngine::plan_playback`] and a mid-session replan so the two
/// can never drift apart. `config_path` is the project file the grid is read
/// from; the caller keeps `built.output_port` for its sink wiring.
pub(crate) fn wrap_playback_live(
    config: &config::FileConfig,
    config_path: &Path,
    built: playback::BuiltPlayback,
) -> Result<(Vec<Box<dyn PlaybackSource + Send>>, LiveSession), EngineError> {
    let automation = config.automation();
    let docs_have_curves = automation
        .tracks
        .iter()
        .any(|(_, a)| !a.gain.is_empty() || !a.pan.is_empty())
        || automation
            .buses
            .iter()
            .any(|(_, a)| !a.gain.is_empty() || !a.pan.is_empty());
    let grid: Option<ClickLine> = if docs_have_curves {
        Some(CarmaEngine::click_line_from_file(config_path)?)
    } else {
        None
    };
    let mut mixes: Vec<Arc<Mutex<playback::ChannelMix>>> = Vec::with_capacity(built.recipes.len());
    let mut recipes: Vec<LiveRecipe> = Vec::with_capacity(built.recipes.len());
    let mut lines: Vec<Box<dyn PlaybackSource + Send>> = Vec::with_capacity(built.recipes.len());
    for recipe in built.recipes {
        let mix = playback::ChannelMix::from_automation(
            &recipe.track,
            &recipe.bus,
            recipe.track_auto.as_ref(),
            recipe.bus_auto.as_ref(),
            grid.as_ref(),
        )
        .map_err(EngineError::Start)?;
        let handle = Arc::new(Mutex::new(mix));
        lines.push(Box::new(playback::LiveMixLine::new(
            recipe.inner,
            Arc::clone(&handle),
        )));
        mixes.push(handle);
        recipes.push(LiveRecipe {
            track: recipe.track,
            bus: recipe.bus,
            track_auto: recipe.track_auto.unwrap_or_default(),
            bus_auto: recipe.bus_auto.unwrap_or_default(),
        });
    }
    Ok((
        lines,
        LiveSession {
            grid: Arc::new(Mutex::new(grid)),
            data: Arc::new(Mutex::new(LiveData {
                episodes: std::collections::HashMap::new(),
                mixes,
                recipes,
            })),
        },
    ))
}

/// A parsed `carma send move <pos>` target: either an absolute timeline frame
/// or a musical `bar.beat[.subdiv]` position (bar/beat/subdiv all 1-based).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MovePosition {
    /// An absolute frame on the transport timeline.
    Frame(u64),
    /// `bar.beat`, with an optional `subdiv` of the beat.
    Musical {
        bar: u64,
        beat: u64,
        subdiv: Option<u64>,
    },
}

impl CarmaEngine {
    /// Scaffolds a new project at `<base>/<slug>/project.json` with the
    /// default `in`/`out` aliases, independent of hardware.
    pub fn create_project(base: &Path, name: &str) -> Result<PathBuf, EngineError> {
        config::create_project(base, name).map_err(|e| EngineError::Start(e.to_string()))
    }

    /// Resolves a `carma record` take inside a project: loads the project file,
    /// selects the capture source (`-p` input alias, output alias for its sink
    /// monitor, or the first `ports.inputs` alias), derives the output
    /// path (`-o` override or `<project_dir>/media/take_<timestamp>.wav`, the
    /// `media/` folder created on demand) and, when the metronome is enabled,
    /// builds a click line (strict and fail-fast on malformed tempo/meter/
    /// metronome fields) and wires the output sink. A take has one sink: when
    /// clips exist it follows the clip route (the click rides that same sink; a
    /// metronome routing key only matters for a clipless take or the standalone
    /// `carma metronome`); a clipless take wires the `metronome.output.port`.
    /// `fake` stands in every device with the fake surface (`CARMA_CAPTURE=
    /// fake`). Errors outside a project, with no input ports, or on an
    /// unresolved route fail before any recording.
    pub fn plan_record(
        config_path: &Path,
        input_port_id: Option<&str>,
        out_override: Option<&Path>,
        fake: bool,
    ) -> Result<ProjectRecord, EngineError> {
        let catalog = crate::route::load_catalog("input alias")?;
        Self::plan_record_impl(
            config_path,
            input_port_id,
            out_override,
            fake,
            None,
            &catalog,
        )
    }

    #[cfg(test)]
    pub(crate) fn plan_record_with_catalog(
        config_path: &Path,
        input_port_id: Option<&str>,
        out_override: Option<&Path>,
        fake: bool,
        catalog: &config::PortCatalog,
    ) -> Result<ProjectRecord, EngineError> {
        Self::plan_record_impl(
            config_path,
            input_port_id,
            out_override,
            fake,
            None,
            catalog,
        )
    }

    /// Plans a take that records **into** an audio track (`send record
    /// --track <audio-id>`): the normal audio take (input port, WAV,
    /// count-off, metronome and clip bed) plus two additions — the target must
    /// name an existing audio track (fail before start like the input-port
    /// check) and the target track's own clips are left out of the take's
    /// monitor bed (they are the recorded-over content; at stop the daemon
    /// appends the take's clip to this track). The engine carries the target
    /// in [`CarmaEngine::audio_take_target`] so a live re-plan mutes the same
    /// track. An output override is not part of this shape: the daemon always
    /// records to `media/`.
    pub fn plan_record_into_track(
        config_path: &Path,
        input_port_id: Option<&str>,
        track_id: &str,
        fake: bool,
    ) -> Result<ProjectRecord, EngineError> {
        let catalog = crate::route::load_catalog("input alias")?;
        Self::plan_record_impl(
            config_path,
            input_port_id,
            None,
            fake,
            Some(track_id),
            &catalog,
        )
    }

    /// The shared record planner behind [`CarmaEngine::plan_record`] and
    /// [`CarmaEngine::plan_record_into_track`]: `track_target` names the audio
    /// track the take appends its clip to (its own clips muted in the bed);
    /// `None` plans the plain take.
    fn plan_record_impl(
        config_path: &Path,
        input_port_id: Option<&str>,
        out_override: Option<&Path>,
        fake: bool,
        track_target: Option<&str>,
        catalog: &config::PortCatalog,
    ) -> Result<ProjectRecord, EngineError> {
        let config = config::FileConfig::open(config_path)
            .map_err(|e| EngineError::Start(format!("not a project: {e}")))?;

        // A record-into-track take validates its target before anything
        // starts, exactly like the input-port check: the id must name an
        // existing audio track (a midi track is a notes-only take's job).
        if let Some(target) = track_target {
            let tracks = config.tracks();
            let t = tracks
                .iter()
                .find(|t| t.id.as_deref() == Some(target))
                .ok_or_else(|| EngineError::Start(format!("no audio track with id {target}")))?;
            if t.kind == config::TrackKind::Midi {
                return Err(EngineError::Start(format!(
                    "track {target} is not an audio track"
                )));
            }
        }

        // Resolve the capture selector: `-p <input alias>` captures that live
        // hardware input, `-p <output alias>` captures that sink's live monitor,
        // and no `-p` uses the first declared input alias. The catalog binding
        // supplies the live device key and channel subset.
        let resolved_input =
            crate::route::resolve_input_device(&config, input_port_id, fake, catalog)?;
        let input_name = resolved_input.device.description.clone();
        let input_dev = resolved_input.device;
        let input_hw_channels = resolved_input.channels;
        let input_channels = input_hw_channels.len();

        // Output location: the `-o` override, else `<project_dir>/media/<take>`.
        let project_dir = config_path.parent().unwrap_or(Path::new("."));
        let out_path = match out_override {
            Some(p) => p.to_path_buf(),
            None => {
                let media = project_dir.join("media");
                std::fs::create_dir_all(&media)
                    .map_err(|e| EngineError::Start(format!("media: {e}")))?;
                media.join(Self::take_name())
            }
        };
        // Ensure an explicit `-o` parent exists (a bare filename's empty parent
        // is the working directory and needs no creation).
        if let Some(dir) = out_path.parent() {
            if !dir.as_os_str().is_empty() {
                std::fs::create_dir_all(dir)
                    .map_err(|e| EngineError::Start(format!("output dir: {e}")))?;
            }
        }

        let metronome_enabled = config
            .get("metronome.enabled")
            .and_then(Value::as_bool)
            .unwrap_or(false);

        // The loop sections a take folds its rendered bed against: the same
        // enabled `playback.loops` regions a `send play` session wraps at. A
        // take now loops its bed (and the click, to stay time-tight), resolved
        // and validated here exactly like the play path — a malformed loop
        // fails the take before anything starts.
        let sections = playback::resolve_loops(&config).map_err(EngineError::Start)?;

        // Clip lines: the document clips, each mixed against its track/bus
        // `automation` curves via a static [`playback::build_lines`] mix
        // (like offline render — a take never captures automation). Any miss
        // (missing source, non-48k file, clip without length, broken or
        // multi-port route) fails the take before anything starts; the route
        // they resolve to is also the take's output route when the metronome
        // is off. A record-into-track take leaves its target track's own clips
        // out of the bed (the recorded-over content), like a notes-only take.
        let built = match track_target {
            Some(target) => {
                playback::build_lines_skipping(&config, project_dir, None, Some(target))
                    .map_err(EngineError::Start)?
            }
            None => {
                playback::build_lines(&config, project_dir, None).map_err(EngineError::Start)?
            }
        };
        let clip_port = built.output_port;

        // Resolve the take's output device up front so any bad alias or
        // unresolved route fails fast before a sink is opened. A take has a
        // single sink; when clips exist it follows the clip route (the click
        // rides that same sink, so the metronome alias only matters for a
        // clipless take or the standalone carma metronome).
        let output_dev = if let Some(port) = clip_port.as_deref() {
            Some(Self::resolve_clip_output_route_with_catalog(
                &config, port, fake, catalog,
            )?)
        } else if metronome_enabled {
            let out_alias = config.get("metronome.output.port").and_then(Value::as_str);
            let out_alias = match out_alias {
                Some(alias) => alias,
                None => {
                    return Err(EngineError::Start(
                        "metronome output port is missing or not in ports.outputs".into(),
                    ));
                }
            };
            Some(crate::route::resolve_output_device(
                &config,
                out_alias,
                "metronome output port",
                fake,
                catalog,
            )?)
        } else {
            None
        };

        let fake_monitor = fake && input_dev.kind == audio_io::DeviceKind::Monitor;
        let mut engine = if fake {
            if fake_monitor {
                Self::fake_monitor_record(&input_dev, output_dev.as_ref())
            } else {
                Self::fake_record(input_channels == 1)
            }
        } else {
            Self::for_ports_with_channels(input_dev, &input_hw_channels, output_dev)?
        };
        engine.fake = fake;
        engine.plan_source = Some((config_path.to_path_buf(), SessionMode::Take));
        // A record-into-track take remembers its target so the stop path
        // (daemon) can append the take's clip and a live re-plan can mute the
        // same track's clips in the rebuilt bed.
        engine.audio_take_target = track_target.map(str::to_string);
        // The output alias the take's single output sink resolves to: the clip
        // route when clips exist (the metronome rides that sink), else the
        // metronome alias for a clipless take. A live re-plan swaps the sink
        // when the rebuilt doc routes clips to a different alias.
        engine.wired_output_port = clip_port.clone().or_else(|| {
            metronome_enabled.then(|| {
                config
                    .get("metronome.output.port")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string()
            })
        });

        let mut line = None;
        if metronome_enabled {
            let click = Self::click_line_from_file(config_path)?;
            engine.recording_offset = click.capture_offset();
            let shared = Arc::new(Mutex::new(click.clone()));
            engine.metronome_line = Some(Arc::clone(&shared));
            // Keep the click linear across the count-off pre-roll, then fold
            // musical position (position - recording_offset) against the loop
            // sections so it stays phase-locked with TakeClipLine.
            engine.add_playback(Box::new(playback::TakeClickLine::new(
                Box::new(SharedClickLine::new(shared)),
                sections.clone(),
                engine.recording_offset,
            )));
            line = Some(click);
        }

        // Build the take's clip bed: each line already carries its static
        // track/bus `automation` mix from [`playback::build_lines`]. There is
        // no take-time capture — `send autom` is refused during a take — so
        // no live-mix handle or episode is wired here; a TakeClipLine delays
        // each clip by the count-off and folds the musical position like the
        // click, so the clip's first frame lands where the take starts.
        let clip_delay = engine.recording_offset;
        for line in built.lines {
            engine.add_playback(Box::new(playback::TakeClipLine::new(
                line,
                sections.clone(),
                clip_delay,
            )));
        }

        Ok(ProjectRecord {
            engine,
            out_path,
            input_port_name: input_name,
            line,
        })
    }

    /// Joins a second output port into the take bed's route, refusing a
    /// document whose lines resolve to more than one port (one sink per
    /// session, like every other plan path).
    fn merge_take_port(a: Option<String>, b: Option<String>) -> Result<Option<String>, String> {
        match (&a, &b) {
            (Some(x), Some(y)) if x != y => Err(format!(
                "take bed routes to multiple output ports: {x} and {y}"
            )),
            (a, b) => Ok(a.clone().or_else(|| b.clone())),
        }
    }

    /// Builds a take's monitor bed from the document: the click line (when
    /// the metronome is enabled), every non-target clip line — audio clips
    /// first, then midi clips — and, for a notes-only take, the live
    /// pushed-notes line routed through the target track's channel mix; the
    /// target track's own clips are left out (they are the recorded-over
    /// content). All lines must route to one output port, returned so the
    /// take's sink can be wired (and a live replan's sink swap resolved).
    pub(crate) fn build_take_bed(
        &self,
        config: &config::FileConfig,
        path: &Path,
        sections: &[playback::LoopSection],
        delay: u64,
    ) -> Result<TakeBed, String> {
        let base = path.parent().unwrap_or(Path::new("."));
        let mut lines: Vec<Box<dyn PlaybackSource + Send>> = Vec::new();
        if let Some(shared) = &self.metronome_line {
            lines.push(Box::new(playback::TakeClickLine::new(
                Box::new(SharedClickLine::new(Arc::clone(shared))),
                sections.to_vec(),
                delay,
            )));
        }
        // A record-into-track take mutes its target track's own audio clips
        // in the rebuilt bed too (the same rule a fresh plan applies); the
        // notes-only path below additionally mutes the midi target's clips.
        let built = match self.audio_take_target.as_deref() {
            Some(target) => playback::build_lines_skipping(config, base, None, Some(target)),
            None => playback::build_lines(config, base, None),
        }
        .map_err(|e| e.to_string())?;
        let mut port = built.output_port;
        for line in built.lines {
            lines.push(Box::new(playback::TakeClipLine::new(
                line,
                sections.to_vec(),
                delay,
            )));
        }
        if let Some(target_id) = self.midi_take_target.as_deref() {
            let midi = Self::merge_midi_recipes(
                config,
                path,
                sections,
                self.midi_link.clone(),
                playback::BuiltPlayback {
                    recipes: Vec::new(),
                    output_port: None,
                },
                Some(target_id),
                false,
            )
            .map_err(|e| e.to_string())?;
            port = Self::merge_take_port(port, midi.output_port.clone())?;
            let (midi_lines, _) =
                wrap_playback_live(config, path, midi).map_err(|e| e.to_string())?;
            for line in midi_lines {
                lines.push(Box::new(playback::TakeClipLine::new(
                    line,
                    sections.to_vec(),
                    delay,
                )));
            }
            // The target track's own route carries the pushed-notes monitor
            // line: re-resolve it from the document (a live replan reads the
            // same doc), so gain/pan/mute apply like any clip and the port
            // joins the bed's single sink.
            let tracks = config.tracks();
            let target = tracks
                .iter()
                .find(|t| t.id.as_deref() == Some(target_id))
                .ok_or_else(|| format!("midi track {target_id} is gone"))?;
            if target.kind != config::TrackKind::Midi {
                return Err(format!("track {target_id} is not a midi track"));
            }
            let bus_id = target
                .output_bus
                .as_deref()
                .ok_or_else(|| format!("midi track {target_id} has no output bus"))?;
            let buses = config.buses();
            let bus = buses
                .iter()
                .find(|b| b.id.as_deref() == Some(bus_id))
                .ok_or_else(|| format!("midi track {target_id} routes to unknown bus {bus_id}"))?;
            let target_port = bus
                .output_port
                .as_deref()
                .ok_or_else(|| format!("bus {bus_id} has no output port"))?;
            port = Self::merge_take_port(port, Some(target_port.to_string()))?;
            let mix = playback::ChannelMix::from_automation(target, bus, None, None, None)
                .map_err(|e| e.to_string())?;
            // The target track's referenced instrument binds the take monitor
            // line exactly like a playback line (an unresolvable reference
            // failed the plan before anything started; here it binds the id
            // for the transport twin's session, the tone double for fake).
            let take_instrument = crate::midi::resolve_track_instrument(config, target)
                .map_err(|e| e.to_string())?
                .and_then(|c| c.id);
            let state = self
                .midi_take
                .clone()
                .ok_or_else(|| "notes-only take has no episode".to_string())?;
            lines.push(Box::new(playback::LiveMixLine::new(
                Box::new(crate::midi::LiveMidiNoteLine::new(
                    state,
                    audio_io::midi_instrument(self.midi_link.clone(), take_instrument.as_deref()),
                )),
                Arc::new(Mutex::new(mix)),
            )));
        }
        Ok(TakeBed {
            lines,
            output_port: port,
        })
    }

    /// Plans a notes-only take from `send record --track <id>`: the id must
    /// name an existing `"type": "midi"` track — anything else fails before
    /// start. The take has no capture port and writes no WAV: its engine's
    /// source is the wall-clock fake (nothing is captured from a device) and
    /// the record worker only advances the session clock and renders the
    /// monitor bed. The metronome and count-off pre-roll behave exactly like
    /// a plain take (notes arriving inside the pre-roll are dropped at push
    /// time). The target track's own clips stay out of the bed; the click and
    /// every other track's clips play, and pushed notes render audibly
    /// through the instrument seam on the target track's route.
    pub fn plan_midi_take(
        config_path: &Path,
        track_id: &str,
        fake: bool,
        midi_link: Option<Arc<audio_io::MidiLink>>,
    ) -> Result<ProjectMidiTake, EngineError> {
        let config = config::FileConfig::open(config_path)
            .map_err(|e| EngineError::Start(format!("not a project: {e}")))?;
        let tracks = config.tracks();
        let target = tracks
            .iter()
            .find(|t| t.id.as_deref() == Some(track_id))
            .ok_or_else(|| EngineError::Start(format!("no midi track with id {track_id}")))?;
        if target.kind != config::TrackKind::Midi {
            return Err(EngineError::Start(format!(
                "track {track_id} is not a midi track"
            )));
        }
        // The take's target is itself a midi line: its referenced instrument
        // must resolve before anything starts, exactly like the playback
        // plan (an unknown id or a malformed entry fails the take, never a
        // silent fallback to the tone double).
        crate::midi::resolve_track_instrument(&config, target).map_err(EngineError::Start)?;
        let bus_id = target.output_bus.as_deref().ok_or_else(|| {
            EngineError::Start(format!("midi track {track_id} has no output bus"))
        })?;
        let buses = config.buses();
        let bus = buses
            .iter()
            .find(|b| b.id.as_deref() == Some(bus_id))
            .ok_or_else(|| {
                EngineError::Start(format!(
                    "midi track {track_id} routes to unknown bus {bus_id}"
                ))
            })?;
        let target_port = bus
            .output_port
            .as_deref()
            .ok_or_else(|| EngineError::Start(format!("bus {bus_id} has no output port")))?;

        let sections = playback::resolve_loops(&config).map_err(EngineError::Start)?;
        let metronome_enabled = config
            .get("metronome.enabled")
            .and_then(Value::as_bool)
            .unwrap_or(false);

        // Resolve the bed's port union up front (audio clips, other midi
        // tracks, the target's own route) so a multi-port document fails
        // before any sink opens; the target's route guarantees a monitor
        // even in a midi-only project.
        let base = config_path.parent().unwrap_or(Path::new("."));
        let audio = playback::build_lines(&config, base, None).map_err(EngineError::Start)?;
        let midi_built = Self::merge_midi_recipes(
            &config,
            config_path,
            &sections,
            midi_link.clone(),
            playback::BuiltPlayback {
                recipes: Vec::new(),
                output_port: None,
            },
            Some(track_id),
            false,
        )
        .map_err(EngineError::Start)?;
        let union = Self::merge_take_port(audio.output_port, midi_built.output_port)
            .map_err(EngineError::Start)?;
        let union = Self::merge_take_port(union, Some(target_port.to_string()))
            .map_err(EngineError::Start)?;

        let mut engine = match union.as_deref() {
            Some(port_id) => {
                let dev = Self::resolve_clip_output_route(&config, port_id, fake)?;
                if fake {
                    Self::with_sink(Box::new(FakeOutputSink::new()))
                } else {
                    let sink = PipeWireOutputSink::new(&dev)
                        .map_err(|e| EngineError::Start(format!("pipewire: {e}")))?;
                    Self::with_sink(Box::new(sink))
                }
            }
            None => Self::with_sink(Box::new(FakeOutputSink::new())),
        };
        engine.fake = fake;
        engine.midi_link = midi_link;
        engine.plan_source = Some((config_path.to_path_buf(), SessionMode::Take));
        engine.wired_output_port = union;
        engine.notes_only = true;
        engine.midi_take_target = Some(track_id.to_string());
        engine.midi_take = Some(Arc::new(Mutex::new(crate::midi::MidiTakeState::new())));

        if metronome_enabled {
            let click = Self::click_line_from_file(config_path)?;
            engine.recording_offset = click.capture_offset();
            let shared = Arc::new(Mutex::new(click));
            engine.metronome_line = Some(Arc::clone(&shared));
        }
        let bed = engine
            .build_take_bed(&config, config_path, &sections, engine.recording_offset)
            .map_err(EngineError::Start)?;
        engine.wired_output_port = bed.output_port;
        for line in bed.lines {
            engine.add_playback(line);
        }
        Ok(ProjectMidiTake {
            engine,
            track_id: track_id.to_string(),
        })
    }

    /// Plans a standalone `carma metronome` run from a project file: loads the
    /// project, resolves the `metronome.output.port` against `ports.outputs`
    /// (fail-fast like `record` on a bad file or an unresolved route), builds a
    /// click line that always plays — regardless of `metronome.enabled`, since
    /// this command exists to verify the click route — and wires the output
    /// sink. `bpm_override` replaces `tempo[0].bpm`; a disabled/absent
    /// `metronome` block falls back to the built-in downbeat/other-beat tones.
    /// `fake` stands in every device with the fake surface
    /// (`CARMA_CAPTURE=fake`) so command-boundary scenarios run without a
    /// PipeWire daemon.
    pub fn plan_metronome(
        config_path: &Path,
        bpm_override: Option<f64>,
        fake: bool,
    ) -> Result<MetronomePlan, EngineError> {
        let catalog = crate::route::load_catalog("metronome output port")?;
        Self::plan_metronome_impl(config_path, bpm_override, fake, &catalog)
    }

    #[cfg(test)]
    pub(crate) fn plan_metronome_with_catalog(
        config_path: &Path,
        bpm_override: Option<f64>,
        fake: bool,
        catalog: &config::PortCatalog,
    ) -> Result<MetronomePlan, EngineError> {
        Self::plan_metronome_impl(config_path, bpm_override, fake, catalog)
    }

    fn plan_metronome_impl(
        config_path: &Path,
        bpm_override: Option<f64>,
        fake: bool,
        catalog: &config::PortCatalog,
    ) -> Result<MetronomePlan, EngineError> {
        let config = config::FileConfig::open(config_path)
            .map_err(|e| EngineError::Start(format!("not a project: {e}")))?;
        let m = config.metronome_config();
        // A standalone run force-plays even a disabled block: absent tone
        // fields fall back to the built-in clicks (the `metronome_config` reader
        // leaves field-level defaults to this caller).
        let tone = |tc: config::ToneConfig, first: bool| -> ClickTone {
            ClickTone {
                frequency_hz: tc.frequency_hz.unwrap_or(if first {
                    DEFAULT_DOWNBEAT_HZ
                } else {
                    DEFAULT_OTHER_HZ
                }),
                gain: tc.gain.unwrap_or(if first {
                    DEFAULT_DOWNBEAT_GAIN
                } else {
                    DEFAULT_OTHER_GAIN
                }) as f32,
            }
        };
        let mut tempo = config.tempo_map();
        let meter = config.meter_map();
        if let Some(bpm) = bpm_override {
            // `--bpm` auditions a single constant tempo, replacing the tempo map
            // but keeping the meter map (it overrides only the tempo axis).
            tempo = vec![TempoChange { at_beat: 0, bpm }];
        }
        // The count-off tone is optional: an absent `metronome.count_off`
        // block falls back to the deeper default, so existing projects never
        // fail to start a take over the missing sub-block.
        let count_off = ClickTone {
            frequency_hz: m.count_off.frequency_hz.unwrap_or(DEFAULT_COUNT_OFF_HZ),
            gain: m.count_off.gain.unwrap_or(DEFAULT_COUNT_OFF_GAIN) as f32,
        };
        let line = ClickLine::from_maps(
            ClickLineConfig {
                enabled: true,
                count_off_bars: m.count_off_bars.unwrap_or(0),
                count_off,
                first_beat: tone(m.first_beat, true),
                other_beats: tone(m.other_beats, false),
                // `from_maps` derives timing from the change maps; these two
                // mirror the line's first segment for `ClickLine::new`-style
                // callers (the override is already inside `tempo`).
                bpm: tempo.first().map(|c| c.bpm).unwrap_or(120.0),
                numerator: meter.first().map(|c| c.numerator).unwrap_or(4),
            },
            &tempo,
            &meter,
        )
        .map_err(EngineError::Start)?;

        // Resolve the routed output alias up front so any missing binding or
        // device fails fast before a sink is opened.
        let out_alias = m.output_port.as_deref();
        let out_alias = match out_alias {
            Some(alias) => alias,
            None => {
                return Err(EngineError::Start(
                    "metronome output port is missing or not in ports.outputs".into(),
                ));
            }
        };
        let out_dev = crate::route::resolve_output_device(
            &config,
            out_alias,
            "metronome output port",
            fake,
            catalog,
        )?;

        let engine = if fake {
            Self::with_sink(Box::new(FakeOutputSink::new()))
        } else {
            let sink = PipeWireOutputSink::new(&out_dev)
                .map_err(|e| EngineError::Start(format!("pipewire: {e}")))?;
            Self::with_sink(Box::new(sink))
        };
        Ok(MetronomePlan { engine, line })
    }

    /// Plans a `carma send play` session from a project file: loads the
    /// document, resolves and validates the enabled `playback.loops` regions
    /// (each becomes a looping section), builds the clip lines (each folds
    /// its content against the sections) and resolves the output device every
    /// line routes to. Any miss fails before anything starts — a missing
    /// source file, a non-48k source, a clip without a `length`, a broken or
    /// multi-port route, an unresolved port, or a malformed enabled loop (a
    /// bad `repeat_count`, `end <= start`, overlapping regions). Zero lines is
    /// a legal silent session: no route exists then, so a fake sink is used
    /// and no device is opened. `fake` stands in every device with the fake
    /// surface (`CARMA_CAPTURE=fake`), so command-boundary scenarios run
    /// without a PipeWire daemon.
    pub fn plan_playback(
        config_path: &Path,
        fake: bool,
        midi_link: Option<Arc<audio_io::MidiLink>>,
    ) -> Result<PlaybackPlan, EngineError> {
        let catalog = crate::route::load_catalog("clip output port")?;
        Self::plan_playback_impl(config_path, fake, midi_link, &catalog)
    }

    #[cfg(test)]
    pub(crate) fn plan_playback_with_catalog(
        config_path: &Path,
        fake: bool,
        midi_link: Option<Arc<audio_io::MidiLink>>,
        catalog: &config::PortCatalog,
    ) -> Result<PlaybackPlan, EngineError> {
        Self::plan_playback_impl(config_path, fake, midi_link, catalog)
    }

    fn plan_playback_impl(
        config_path: &Path,
        fake: bool,
        midi_link: Option<Arc<audio_io::MidiLink>>,
        catalog: &config::PortCatalog,
    ) -> Result<PlaybackPlan, EngineError> {
        let config = config::FileConfig::open(config_path)
            .map_err(|e| EngineError::Start(format!("not a project: {e}")))?;
        let base = config_path.parent().unwrap_or(Path::new("."));
        let start_ticks = config.playback_config().start_ticks;
        let start_frame = if start_ticks == 0 {
            0
        } else {
            config
                .tick_to_frame(start_ticks)
                .map_err(|e| EngineError::Start(format!("playback.start: {e}")))?
        };
        let sections = playback::resolve_loops(&config).map_err(EngineError::Start)?;
        let built = playback::build_playback_recipes(&config, base, Some(&sections))
            .map_err(EngineError::Start)?;
        // Midis add their own recipes to the same plan: note clips bind to
        // frames through the beat grid and render through the instrument seam
        // (in-process double, or the synth process' transport later). A
        // document without midi tracks is returned unchanged.
        let built = Self::merge_midi_recipes(
            &config,
            config_path,
            &sections,
            midi_link.clone(),
            built,
            None,
            false,
        )
        .map_err(EngineError::Start)?;
        let mut engine = match built.output_port.as_deref() {
            Some(port_id) => {
                // Resolve the routed alias through the catalog to its live
                // device up front so a bad alias or missing key fails fast,
                // like `record` and the metronome do.
                let dev =
                    Self::resolve_clip_output_route_with_catalog(&config, port_id, fake, catalog)?;
                if fake {
                    Self::with_sink(Box::new(FakeOutputSink::new()))
                } else {
                    let sink = PipeWireOutputSink::new(&dev)
                        .map_err(|e| EngineError::Start(format!("pipewire: {e}")))?;
                    Self::with_sink(Box::new(sink))
                }
            }
            None => Self::with_sink(Box::new(FakeOutputSink::new())),
        };
        engine.set_loop_sections(sections);
        engine.set_playback_start(start_frame);
        engine.fake = fake;
        engine.midi_link = midi_link;
        engine.plan_source = Some((config_path.to_path_buf(), SessionMode::Playback));
        engine.wired_output_port = built.output_port.clone();
        let (lines, live) = wrap_playback_live(&config, config_path, built)?;
        engine.playback_live = Some(live);
        Ok(PlaybackPlan { engine, lines })
    }

    /// A timestamped default take name (`take_<UTC-%Y%m%d_%H%M%S>.wav`) so
    /// repeat recordings never overwrite each other.
    pub(crate) fn take_name() -> PathBuf {
        const SECS_PER_DAY: i64 = 86_400;
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);
        let days = now.div_euclid(SECS_PER_DAY);
        let secs_of_day = now.rem_euclid(SECS_PER_DAY);
        let (y, mo, d) = civil_from_days(days);
        let (hh, mi, ss) = (
            secs_of_day / 3600,
            (secs_of_day % 3600) / 60,
            secs_of_day % 60,
        );
        PathBuf::from(format!(
            "take_{:04}{:02}{:02}_{:02}{:02}{:02}.wav",
            y, mo, d, hh, mi, ss
        ))
    }

    /// Builds a metronome click line from a project file: reads `metronome.*`
    /// (tone frequencies/gains, count-off bars, enabled flag), `tempo[0].bpm`
    /// and `meter[0].numerator` (all via the config crate's typed
    /// [`config::FileConfig::metronome_config`] reader). Tempo and meter fields
    /// must exist and be well-formed; an absent `metronome` block or
    /// `enabled:false` produces a silent line.
    pub(crate) fn click_line_from_file(file: &Path) -> Result<ClickLine, EngineError> {
        let config = config::FileConfig::open(file)
            .map_err(|e| EngineError::Start(format!("config: {e}")))?;
        let m = config.metronome_config();
        let enabled = m.enabled.unwrap_or(false);
        // Fail fast on malformed tone fields when the metronome is actually
        // enabled (ticket requirement); a disabled or absent `metronome` block
        // renders a silent line and imposes no tone requirements.
        let tone = |tc: config::ToneConfig, first: bool| -> Result<ClickTone, EngineError> {
            let field = if first { "first_beat" } else { "other_beats" };
            if enabled {
                let frequency_hz = tc.frequency_hz.ok_or_else(|| {
                    EngineError::Start(format!("missing metronome.{field}.frequency_hz"))
                })?;
                let gain = tc
                    .gain
                    .ok_or_else(|| EngineError::Start(format!("missing metronome.{field}.gain")))?
                    as f32;
                Ok(ClickTone { frequency_hz, gain })
            } else {
                Ok(ClickTone {
                    frequency_hz: tc.frequency_hz.unwrap_or(if first {
                        DEFAULT_DOWNBEAT_HZ
                    } else {
                        DEFAULT_OTHER_HZ
                    }),
                    gain: tc.gain.unwrap_or(if first {
                        DEFAULT_DOWNBEAT_GAIN
                    } else {
                        DEFAULT_OTHER_GAIN
                    }) as f32,
                })
            }
        };
        // The count-off tone stays optional even on an enabled metronome: an
        // absent `metronome.count_off` block falls back to the deeper default
        // instead of failing the take (unlike first/other-beat, which the
        // ticket requires to fail fast when malformed).
        let count_off = ClickTone {
            frequency_hz: m.count_off.frequency_hz.unwrap_or(DEFAULT_COUNT_OFF_HZ),
            gain: m.count_off.gain.unwrap_or(DEFAULT_COUNT_OFF_GAIN) as f32,
        };
        let tempo = config.tempo_map();
        let meter = config.meter_map();
        let line = ClickLine::from_maps(
            ClickLineConfig {
                enabled,
                count_off_bars: m.count_off_bars.unwrap_or(0),
                count_off,
                first_beat: tone(m.first_beat, true)?,
                other_beats: tone(m.other_beats, false)?,
                // `from_maps` derives timing from the change maps; these two
                // mirror the line's first segment for `ClickLine::new`-style
                // callers.
                bpm: tempo.first().map(|c| c.bpm).unwrap_or(120.0),
                numerator: meter.first().map(|c| c.numerator).unwrap_or(4),
            },
            &tempo,
            &meter,
        )
        .map_err(EngineError::Start)?;
        Ok(line)
    }

    /// The project's metronome as a playback line, ready to be registered with
    /// [`CarmaEngine::add_playback`]; errors on a missing or malformed
    /// `tempo[0].bpm` / `meter[0].numerator` and, when the metronome is
    /// enabled, on malformed `metronome.first_beat`/`other_beats` tones; an
    /// absent `metronome` block or `enabled:false` produces a silent line.
    pub fn metronome_line(file: &Path) -> Result<Box<dyn PlaybackSource + Send>, EngineError> {
        Ok(Box::new(Self::click_line_from_file(file)?))
    }

    /// Parses a `move <pos>` string into a [`MovePosition`]: an absolute frame
    /// (a bare non-negative integer) or a musical `bar.beat[.subdiv]` (two or
    /// three dot-separated positive integers). Anything else — an empty
    /// string, `banana`, a zero bar/beat/subdiv, or an out-of-grid subdiv — is
    /// an [`Err`] naming the failure, so the daemon answers a sync `err`.
    pub fn parse_move_position(raw: &str) -> Result<MovePosition, String> {
        let raw = raw.trim();
        if raw.is_empty() {
            return Err("empty position".into());
        }
        let parts: Vec<&str> = raw.split('.').collect();
        if parts.len() > 1 {
            if parts.len() > 3 {
                return Err(format!("unparsable position: {raw}"));
            }
            let nums: Result<Vec<u64>, _> = parts.iter().map(|p| p.parse::<u64>()).collect();
            let nums = nums.map_err(|_| format!("unparsable position: {raw}"))?;
            if nums[0] == 0 {
                return Err("bar must be at least 1".into());
            }
            if nums[1] == 0 {
                return Err("beat must be at least 1".into());
            }
            let subdiv = if parts.len() == 3 {
                Some(nums[2])
            } else {
                None
            };
            if subdiv == Some(0) {
                return Err("subdiv must be at least 1".into());
            }
            Ok(MovePosition::Musical {
                bar: nums[0],
                beat: nums[1],
                subdiv,
            })
        } else {
            let frame = raw
                .parse::<u64>()
                .map_err(|_| format!("unparsable position: {raw}"))?;
            Ok(MovePosition::Frame(frame))
        }
    }

    /// Resolves a parsed [`MovePosition`] to an absolute timeline frame: an
    /// absolute [`MovePosition::Frame`] passes through, and a
    /// [`MovePosition::Musical`] position resolves its `bar.beat[.subdiv]`
    /// through the document's tempo/meter maps ([`metronome::ClickLine`] beat
    /// math) at `config_path` to a round sample frame. Errors (e.g. a missing
    /// or malformed tempo/meter map, or a zero/out-of-grid subdiv) name the
    /// failure, so a `move` can answer a sync `err`.
    pub fn resolve_move(position: &MovePosition, config_path: &Path) -> Result<u64, String> {
        match position {
            MovePosition::Frame(frame) => Ok(*frame),
            MovePosition::Musical { bar, beat, subdiv } => {
                let line = Self::click_line_from_file(config_path).map_err(|e| e.to_string())?;
                line.frame_at_bar_beat(*bar, *beat, *subdiv)
            }
        }
    }
}

/// Converts a count of days since the Unix epoch into a (year, month, day)
/// civil date in the proleptic Gregorian calendar (Howard Hinnant's
/// `civil_from_days`), so the default take name is a timestamp independent of
/// any locale or timezone crate.
fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as i64;
    let m = if mp < 10 {
        mp as i64 + 3
    } else {
        mp as i64 - 9
    };
    (if m <= 2 { y + 1 } else { y }, m, d)
}
