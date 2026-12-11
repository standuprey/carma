//! Composition root: wires the fake source, the frame clock and the WAV
//! recorder behind the `interfaces::Engine` facade. This is the only crate that
//! knows how the modules fit together; nothing outside it reaches into the
//! concrete clock/audio-io/recorder types. It also owns signal handling: the
//! Ctrl-C handler that ends a recording lives here.

#![forbid(unsafe_code)]

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Mutex};

use audio_io::{
    fake_devices, Device, Direction, FakeAudioSource, FakeOutputSink, PipeWireAudioSource,
    PipeWireOutputSink,
};
use clock::FrameClock;
use interfaces::{
    AudioSource, Clock, Config, Engine, EngineError, EngineStatus, OutputSink, PlaybackSource,
    Recorder, RecorderError, TempoChange, CHANNELS, QUANTUM, SAMPLE_RATE,
};
use metronome::{ClickLine, ClickLineConfig, ClickTone};
use recorder::WavRecorder;
use serde_json::{json, Value};

/// Builds the recorder backing one take (defaults to a real WAV file);
/// injectable so tests can substitute failing recorders.
type RecorderFactory = Box<dyn Fn(&Path) -> Result<Box<dyn Recorder + Send>, RecorderError> + Send>;

/// The concrete, wired engine.
pub struct CarmaEngine {
    source: Arc<Mutex<Box<dyn AudioSource + Send>>>,
    clock: Arc<Mutex<FrameClock>>,
    recorder: Arc<Mutex<Option<Box<dyn Recorder + Send>>>>,
    recorder_factory: RecorderFactory,
    /// Rendered lines placed on the playback timeline, mixed into the sink
    /// during a take (the metronome click is the first one; audio-file and
    /// MIDI playback are later lines).
    playback: Arc<Mutex<Vec<Box<dyn PlaybackSource + Send>>>>,
    /// Output sink every rendered line is played to.
    sink: Arc<Mutex<Box<dyn OutputSink + Send>>>,
    /// Set by the record worker when a push fails; surfaced by [`Engine::stop`].
    write_error: Arc<Mutex<Option<RecorderError>>>,
    stop: Arc<AtomicBool>,
    frames: Arc<AtomicU64>,
    recording: Arc<AtomicBool>,
    /// Set while a [`CarmaEngine::run_playback`] session runs; a take and a
    /// playback session never run on the same engine at once.
    playing: Arc<AtomicBool>,
    handle: Option<std::thread::JoinHandle<()>>,
    /// The document's enabled loop sections for the current playback session
    /// (empty for takes and for playback sessions without `playback.loops`).
    /// The playback worker folds its render windows against them, and
    /// [`CarmaEngine::session_frames`] reports the cycling position while one
    /// is active. Set by [`CarmaEngine::set_loop_sections`] before
    /// [`CarmaEngine::run_playback`], never by the record path.
    loop_sections: Arc<Mutex<Vec<playback::LoopSection>>>,
    /// Frames of capture discarded before recording starts (the count-off
    /// pre-roll). Clicks still play to the sink across this window.
    recording_offset: u64,
}

/// A fully-resolved project take ready to record: the wired engine plus the
/// metadata the CLI needs to place the output and drive the live per-beat
/// indicator.
pub struct ProjectRecord {
    pub engine: CarmaEngine,
    pub out_path: PathBuf,
    pub input_port_name: String,
    /// The metronome click line when the metronome is enabled, driving the
    /// live per-beat indicator (`None` when disabled, so no dots are printed).
    pub line: Option<ClickLine>,
}

/// Built-in metronome tone defaults (the project's canonical click) used when
/// a `metronome` block omits tones — e.g. a disabled block, which the
/// standalone metronome still plays as a route check.
const DEFAULT_DOWNBEAT_HZ: f64 = 880.0;
const DEFAULT_DOWNBEAT_GAIN: f64 = 0.8;
const DEFAULT_OTHER_HZ: f64 = 440.0;
const DEFAULT_OTHER_GAIN: f64 = 0.6;

/// A standalone metronome run ready to play: the wired engine (its sink is
/// either the resolved output device or, in fake mode, the fake sink) plus the
/// concrete click line for the CLI to drive the per-beat indicator and the
/// tempo/numerator it needs.
pub struct MetronomePlan {
    pub engine: CarmaEngine,
    pub line: ClickLine,
}

/// A fully-resolved `send play` session: the wired engine (its sink is the
/// device every clip line routes to, or the fake sink in fake mode) plus the
/// lines to run with [`CarmaEngine::run_playback`].
pub struct PlaybackPlan {
    pub engine: CarmaEngine,
    pub lines: Vec<Box<dyn PlaybackSource + Send>>,
}

impl Default for CarmaEngine {
    fn default() -> Self {
        Self::new()
    }
}

impl CarmaEngine {
    pub fn new() -> Self {
        Self::with_source(Box::new(FakeAudioSource::new()))
    }

    /// Builds an engine whose capture source is the given PipeWire device.
    pub fn for_device(device: audio_io::Device) -> Result<Self, EngineError> {
        let source = audio_io::PipeWireAudioSource::new(&device)
            .map_err(|e| EngineError::Start(format!("pipewire: {e}")))?;
        Ok(Self::with_source(Box::new(source)))
    }

    /// Lists the input and output devices visible on the PipeWire graph, or a
    /// fixed fake surface when the `CARMA_DEVICES=fake` test hook is set so
    /// command-boundary scenarios run without a daemon.
    pub fn list_devices() -> Result<Vec<audio_io::Device>, EngineError> {
        match std::env::var("CARMA_DEVICES") {
            Ok(v) if v == "fake" => Ok(fake_devices()),
            _ => audio_io::list_devices().map_err(|e| EngineError::Start(format!("pipewire: {e}"))),
        }
    }

    /// The input/output device surface as JSON values, ready for the CLI to
    /// print: `[{name, direction, hardware_channels}]` with no routing id.
    /// The friendly description is used as `name`, matching the confirmed
    /// `carma devices` output.
    pub fn devices_json() -> Result<Vec<Value>, EngineError> {
        let list = Self::list_devices()?;
        Ok(list
            .into_iter()
            .map(|d| {
                json!({
                    "name": d.description,
                    "direction": match d.direction {
                        audio_io::Direction::Input => "input",
                        audio_io::Direction::Output => "output",
                    },
                    "hardware_channels": d.hardware_channels,
                })
            })
            .collect())
    }

    /// Resolves a user-supplied device selector to a capture device.
    pub fn find_capture_device(selector: &str) -> Result<Option<audio_io::Device>, EngineError> {
        audio_io::find_capture_device(selector)
            .map_err(|e| EngineError::Start(format!("pipewire: {e}")))
    }

    fn with_source(source: Box<dyn AudioSource + Send>) -> Self {
        Self::with_parts(
            source,
            Box::new(FakeOutputSink::new()),
            Box::new(Self::default_recorder),
        )
    }

    /// Builds an engine that records through the given factory instead of the
    /// default WAV file recorder.
    pub fn with_recorder_factory(factory: RecorderFactory) -> Self {
        Self::with_parts(
            Box::new(FakeAudioSource::new()),
            Box::new(FakeOutputSink::new()),
            factory,
        )
    }

    /// Replaces the recorder factory the next [`Engine::start`] will use, so
    /// a supervisor (or test) can substitute a failing recorder on an engine
    /// that was planned with the default WAV factory.
    pub fn set_recorder_factory(&mut self, factory: RecorderFactory) {
        self.recorder_factory = factory;
    }

    /// Frames the session clock has advanced since the take or playback
    /// session started, count-off pre-roll included: the clock runs from the
    /// moment `start` begins, through the pre-roll window and the take itself.
    /// Zero until a session starts. During a playback session an active loop
    /// section folds the reported value into the section's cycling range
    /// (`start..end`), so status and `position` events show the wrapped
    /// position; takes stay linear (they never set loop sections).
    pub fn session_frames(&self) -> u64 {
        let now = self.clock.lock().unwrap().now();
        let sections = self.loop_sections.lock().unwrap();
        playback::folded_position(&sections, now).unwrap_or(now)
    }

    /// Sets the loop sections the next [`CarmaEngine::run_playback`] session
    /// renders against (resolved and validated by `plan_playback`; the record
    /// path never calls this, so takes stay linear). Replaces the previous
    /// session's sections.
    pub fn set_loop_sections(&mut self, sections: Vec<playback::LoopSection>) {
        *self.loop_sections.lock().unwrap() = sections;
    }

    /// The write error the current take stopped on, if the record worker ended
    /// on one (e.g. disk full mid-take) before `stop` was called. Lets a
    /// supervisor surface the failure and finalize without waiting for `stop`.
    pub fn write_error(&self) -> Option<String> {
        self.write_error
            .lock()
            .unwrap()
            .as_ref()
            .map(|e| e.to_string())
    }

    /// The default recorder factory: a real WAV file at the target path.
    fn default_recorder(path: &Path) -> Result<Box<dyn Recorder + Send>, RecorderError> {
        let r = WavRecorder::open(path, SAMPLE_RATE, CHANNELS as u16)?;
        Ok(Box::new(r) as Box<dyn Recorder + Send>)
    }

    /// Builds a capture engine for a project take: a real PipeWire capture
    /// source on `input` and, when `output` is given, a real PipeWire output
    /// sink (the metronome monitor) — otherwise a silent fake sink.
    pub fn for_ports(input: Device, output: Option<Device>) -> Result<Self, EngineError> {
        let source = Box::new(
            PipeWireAudioSource::new(&input)
                .map_err(|e| EngineError::Start(format!("pipewire: {e}")))?,
        );
        let sink: Box<dyn OutputSink + Send> = match output {
            Some(d) => Box::new(
                PipeWireOutputSink::new(&d)
                    .map_err(|e| EngineError::Start(format!("pipewire: {e}")))?,
            ),
            None => Box::new(FakeOutputSink::new()),
        };
        Ok(Self::with_parts(
            source,
            sink,
            Box::new(Self::default_recorder),
        ))
    }

    /// Builds a fully-fake capture engine for command-boundary tests
    /// (`CARMA_CAPTURE=fake`): a fake source standing in for the selected
    /// input port (`mono` lays its signal on L with R silent) and a fake
    /// output sink. No PipeWire devices are opened.
    pub fn fake_record(mono: bool) -> Self {
        let source: Box<dyn AudioSource + Send> = if mono {
            Box::new(FakeAudioSource::mono())
        } else {
            Box::new(FakeAudioSource::new())
        };
        Self::with_source_sink(source, Box::new(FakeOutputSink::new()))
    }

    /// Builds a playback-only engine over the given sink (the standalone
    /// metronome never opens a capture source or a recorder): a silent fake
    /// source is parked in place and unused.
    fn with_sink(sink: Box<dyn OutputSink + Send>) -> Self {
        Self::with_parts(
            Box::new(FakeAudioSource::new()),
            sink,
            Box::new(Self::default_recorder),
        )
    }

    /// Builds an engine with an arbitrary source and sink and the default WAV
    /// recorder.
    fn with_source_sink(
        source: Box<dyn AudioSource + Send>,
        sink: Box<dyn OutputSink + Send>,
    ) -> Self {
        Self::with_parts(source, sink, Box::new(Self::default_recorder))
    }

    fn with_parts(
        source: Box<dyn AudioSource + Send>,
        sink: Box<dyn OutputSink + Send>,
        recorder_factory: RecorderFactory,
    ) -> Self {
        Self {
            source: Arc::new(Mutex::new(source)),
            clock: Arc::new(Mutex::new(FrameClock::default())),
            recorder: Arc::new(Mutex::new(None)),
            recorder_factory,
            playback: Arc::new(Mutex::new(Vec::new())),
            sink: Arc::new(Mutex::new(sink)),
            write_error: Arc::new(Mutex::new(None)),
            stop: Arc::new(AtomicBool::new(false)),
            frames: Arc::new(AtomicU64::new(0)),
            recording: Arc::new(AtomicBool::new(false)),
            playing: Arc::new(AtomicBool::new(false)),
            handle: None,
            loop_sections: Arc::new(Mutex::new(Vec::new())),
            recording_offset: 0,
        }
    }

    /// Registers a rendered line (e.g. the metronome click) on the playback
    /// timeline: during a take it is mixed into the output sink at its
    /// sample-accurate clock positions, independent of what is recorded.
    pub fn add_playback(&mut self, line: Box<dyn PlaybackSource + Send>) {
        self.playback.lock().unwrap().push(line);
    }

    /// Total frames the output sink has accepted so far; lets callers and
    /// tests confirm rendered audio reached the playback path.
    pub fn sink_frames_played(&self) -> u64 {
        self.sink.lock().unwrap().frames_played()
    }

    /// Scaffolds a new project at `<base>/<slug>/project.json`. Device
    /// enumeration is best-effort: a missing PipeWire daemon still produces a
    /// usable project with empty ports, per the confirmed behaviour.
    pub fn create_project(base: &Path, name: &str) -> Result<PathBuf, EngineError> {
        let devices = Self::list_devices().unwrap_or_default();
        let specs = devices
            .iter()
            .map(|d| config::PortSpec {
                name: d.description.clone(),
                channels: d.hardware_channels.clone(),
                direction: match d.direction {
                    audio_io::Direction::Input => config::PortDirection::Input,
                    audio_io::Direction::Output => config::PortDirection::Output,
                },
            })
            .collect::<Vec<_>>();
        config::create_project(base, name, &specs).map_err(|e| EngineError::Start(e.to_string()))
    }

    /// Resolves a routed output port id (a clip bus's
    /// `channel.output.port` or `metronome.output.port`) to an output
    /// [`Device`]: the id must name an entry in `ports.outputs` (the port id is
    /// the document's routing key; the entry's `name` is the device it routes
    /// to), and that device must exist on the fake or real surface. Both
    /// misses fail fast with distinct messages, mirroring the metronome
    /// route's resolution.
    /// The friendly device name a routed output port id maps to via
    /// `ports.outputs` (the id is the document's routing key; the entry's
    /// `name` is the device it routes to). Errors with the given route label
    /// naming the id when no output port has it, so the shared lookup keeps
    /// each caller's distinct message.
    fn output_port_name(
        config: &config::FileConfig,
        id: &str,
        label: &str,
    ) -> Result<String, EngineError> {
        let outputs = config
            .get("ports.outputs")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let out_port = outputs
            .iter()
            .find(|p| p.get("id").and_then(Value::as_str) == Some(id))
            .ok_or_else(|| {
                EngineError::Start(format!("{label} {id} is missing or not in ports.outputs"))
            })?;
        Ok(out_port
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string())
    }

    fn resolve_clip_output_route(
        config: &config::FileConfig,
        port_id: &str,
        fake: bool,
    ) -> Result<Device, EngineError> {
        let out_name = Self::output_port_name(config, port_id, "clip output port")?;
        Self::resolve_port_device(&out_name, Direction::Output, fake)?.ok_or_else(|| {
            EngineError::Start(format!("no playback device for output port {out_name}"))
        })
    }

    /// Resolves a port's friendly name to a [`Device`] of `direction`, against
    /// the fake device surface in fake mode (so the routing resolves without a
    /// PipeWire daemon) and the real device list otherwise. `None` means the
    /// name does not match any device, an ``unresolved'' routing target.
    fn resolve_port_device(
        name: &str,
        direction: Direction,
        fake: bool,
    ) -> Result<Option<Device>, EngineError> {
        let list = if fake {
            fake_devices()
        } else {
            Self::list_devices()?
        };
        Ok(list
            .into_iter()
            .find(|d| d.direction == direction && (d.name == name || d.description == name)))
    }

    /// Resolves a `carma record` take inside a project: loads the project file,
    /// selects the input port (`-p` id or the first input), derives the output
    /// path (`-o` override or `<project_dir>/media/take_<timestamp>.wav`, the
    /// `media/` folder created on demand) and, when the metronome is enabled,
    /// builds a click line (strict and fail-fast on malformed tempo/meter/
    /// metronome fields), resolves the `metronome.output.port` against
    /// `ports.outputs` and wires the output sink. `fake` stands in every device
    /// with the fake surface (`CARMA_CAPTURE=fake`). Errors outside a project,
    /// with no input ports, or on an unresolved port fail before any recording.
    pub fn plan_record(
        config_path: &Path,
        input_port_id: Option<&str>,
        out_override: Option<&Path>,
        fake: bool,
    ) -> Result<ProjectRecord, EngineError> {
        let config = config::FileConfig::open(config_path)
            .map_err(|e| EngineError::Start(format!("not a project: {e}")))?;

        // Resolve the capture port from `ports.inputs`: the `-p` id, or the
        // first input port when none is given.
        let inputs = config
            .get("ports.inputs")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let selected = match input_port_id {
            Some(id) => inputs
                .iter()
                .find(|p| p.get("id").and_then(Value::as_str) == Some(id))
                .cloned()
                .ok_or_else(|| EngineError::Start(format!("no input port with id {id}")))?,
            None => inputs
                .first()
                .cloned()
                .ok_or_else(|| EngineError::Start("project has no input ports".into()))?,
        };
        let input_name = selected
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        let input_channels = selected
            .get("hardware_channels")
            .and_then(Value::as_array)
            .map(|a| a.len())
            .unwrap_or(0);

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

        // Clip lines: the same lines a standalone `send play` session renders,
        // so a take mixes click + clips into one output sink. Any miss
        // (missing source, non-48k file, clip without length, broken or
        // multi-port route) fails the take before anything starts; the route
        // they resolve to is also the take's output route when the metronome
        // is off. A take never loops: no loop sections, so clips stay at
        // their absolute positions (and loop regions are not even validated).
        let built =
            playback::build_lines(&config, project_dir, None).map_err(EngineError::Start)?;

        // A take mixes the click and every clip into its single output sink,
        // so when the metronome is on and clips exist their ports must agree;
        // a clip routed anywhere else would silently play on the wrong output.
        // Checked before any device resolves (an absent metronome port is left
        // for the route resolution below to report).
        if metronome_enabled {
            if let (Some(clip_port), Some(met_id)) = (
                built.output_port.as_deref(),
                config.get("metronome.output.port").and_then(Value::as_str),
            ) {
                if clip_port != met_id {
                    return Err(EngineError::Start(format!(
                        "clips route to output port {clip_port} but the metronome routes to {met_id}; a take needs a single output port"
                    )));
                }
            }
        }

        // Resolve the input and (when enabled) output devices up front so any
        // bad id / unresolved port fails fast before a sink is opened.
        let input_dev = Self::resolve_port_device(&input_name, Direction::Input, fake)?
            .ok_or_else(|| {
                EngineError::Start(format!("no capture device for input port {input_name}"))
            })?;
        let output_dev = if metronome_enabled {
            let out_id = config.get("metronome.output.port").and_then(Value::as_str);
            let out_name = match out_id {
                Some(id) => Self::output_port_name(&config, id, "metronome output port")?,
                None => {
                    return Err(EngineError::Start(
                        "metronome output port is missing or not in ports.outputs".into(),
                    ));
                }
            };
            Some(
                Self::resolve_port_device(&out_name, Direction::Output, fake)?.ok_or_else(
                    || EngineError::Start(format!("no playback device for output port {out_name}")),
                )?,
            )
        } else if let Some(port) = built.output_port.as_deref() {
            // The metronome is off but clips exist: the take still plays its
            // clips, so its sink resolves the route the clips resolve to.
            Some(Self::resolve_clip_output_route(&config, port, fake)?)
        } else {
            None
        };

        let mut engine = if fake {
            Self::fake_record(input_channels == 1)
        } else {
            Self::for_ports(input_dev, output_dev)?
        };

        let mut line = None;
        if metronome_enabled {
            let click = Self::click_line_from_file(config_path)?;
            engine.recording_offset = click.capture_offset();
            let for_record = click.clone();
            engine.add_playback(Box::new(click));
            line = Some(for_record);
        }
        // Clips ride the same playback timeline as the click, starting at
        // their document position from session frame 0 (the count-off
        // pre-roll does not delay them).
        for clip in built.lines {
            engine.add_playback(clip);
        }

        Ok(ProjectRecord {
            engine,
            out_path,
            input_port_name: input_name,
            line,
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
        let line = ClickLine::from_maps(
            ClickLineConfig {
                enabled: true,
                count_off_bars: m.count_off_bars.unwrap_or(0),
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

        // Resolve the routed output device up front so any bad id / missing
        // route fails fast before a sink is opened (port-by-id resolution and
        // the device lookup stay here: they reach into `audio-io`, not the JSON
        // paths, so they are engine orchestration, not config reading).
        let out_id = m.output_port.as_deref();
        let out_name = match out_id {
            Some(id) => Self::output_port_name(&config, id, "metronome output port")?,
            None => {
                return Err(EngineError::Start(
                    "metronome output port is missing or not in ports.outputs".into(),
                ));
            }
        };
        let out_dev =
            Self::resolve_port_device(&out_name, Direction::Output, fake)?.ok_or_else(|| {
                EngineError::Start(format!("no playback device for output port {out_name}"))
            })?;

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
    pub fn plan_playback(config_path: &Path, fake: bool) -> Result<PlaybackPlan, EngineError> {
        let config = config::FileConfig::open(config_path)
            .map_err(|e| EngineError::Start(format!("not a project: {e}")))?;
        let base = config_path.parent().unwrap_or(Path::new("."));
        let sections = playback::resolve_loops(&config).map_err(EngineError::Start)?;
        let built =
            playback::build_lines(&config, base, Some(&sections)).map_err(EngineError::Start)?;
        let mut engine = match built.output_port.as_deref() {
            Some(port_id) => {
                // Resolve the routed port id through `ports.outputs` to the
                // device its name names, up front so a bad id or a device no
                // port answers fails fast, like `record` and the metronome do.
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
        engine.set_loop_sections(sections);
        Ok(PlaybackPlan {
            engine,
            lines: built.lines,
        })
    }

    /// A timestamped default take name (`take_<UTC-%Y%m%d_%H%M%S>.wav`) so
    /// repeat recordings never overwrite each other.
    fn take_name() -> PathBuf {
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
    fn click_line_from_file(file: &Path) -> Result<ClickLine, EngineError> {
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
        let tempo = config.tempo_map();
        let meter = config.meter_map();
        let line = ClickLine::from_maps(
            ClickLineConfig {
                enabled,
                count_off_bars: m.count_off_bars.unwrap_or(0),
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

    /// Renders one metronome beat from a project file and plays its click
    /// through the output sink. Returns the sink's total frames played, so a
    /// caller (or test) can confirm the beat audio reached the playback path:
    /// config → metronome → sink, the shared audio route.
    pub fn render_beat(&mut self, file: &Path) -> Result<u64, EngineError> {
        let mut line = Self::click_line_from_file(file)?;
        let frames = line.click_frames() as usize;
        let mut out = vec![0.0f32; frames * CHANNELS];
        line.render(0, &mut out);
        self.sink.lock().unwrap().play(&out);
        Ok(self.sink.lock().unwrap().frames_played())
    }

    /// Records continuously until Ctrl-C or until the take ends on a write
    /// error (e.g. disk full), then finalizes and surfaces the outcome.
    /// Installs the process-wide Ctrl-C handler and blocks until either
    /// happens.
    pub fn record_until_signal(&mut self, out_path: &Path) -> Result<(), EngineError> {
        self.record_with_metronome(out_path, None, None)
    }

    /// Records a project take until Ctrl-C or a terminating write error,
    /// honoring the engine's count-off capture offset. When the metronome click
    /// line is present, its tempo/meter map drives a live per-beat callback
    /// invoked once per beat: `.` for other beats, `|` for the downbeat once
    /// recording has started, and `\` for the downbeat while still inside the
    /// count-off pre-roll, so it is visually obvious when the count-off ends
    /// and the take begins. The callback runs on the calling thread and
    /// receives `(downbeat, in_count_off)`. The callback is invoked during the
    /// count-off pre-roll.
    pub fn record_with_metronome(
        &mut self,
        out_path: &Path,
        line: Option<&ClickLine>,
        per_beat: Option<Box<dyn FnMut(bool, bool) + Send>>,
    ) -> Result<(), EngineError> {
        self.start(out_path)?;
        let (tx, rx) = mpsc::channel::<()>();
        let signaler = tx.clone();
        ctrlc::set_handler(move || {
            let _ = signaler.send(());
        })
        .map_err(|e| {
            // Recording already began; stop cleanly so the worker exits and the
            // WAV is finalized to a valid file before we report the error.
            let _ = self.stop();
            EngineError::Start(format!("cannot install signal handler: {e}"))
        })?;
        // Keep the sender alive so `rx` does not close while recording.
        let _alive = tx;
        // Wait for Ctrl-C, but also end promptly when the record worker stops
        // on a write error: the take is over and the caller must learn it
        // failed instead of hanging until another signal.
        self.wait_for_stop_with_beats(&rx, line, per_beat);
        self.stop()
    }

    /// Plays the metronome click through the engine's output sink with no
    /// recording, paced to wall clock so the click stays sample-accurate,
    /// until Ctrl-C (an indefinite run) or after `bars` whole bars. When
    /// `per_beat` is given it is invoked once per rendered beat as
    /// `(downbeat, false)` (the count-off flag is unused here: a standalone
    /// metronome has no recording phase). A bars-limited run exits on its own
    /// and installs no process-wide signal handler, keeping deterministic
    /// tests independent of the global SIGINT handler.
    pub fn run_metronome(
        &mut self,
        mut line: ClickLine,
        bars: Option<u64>,
        mut per_beat: Option<Box<dyn FnMut(bool, bool) + Send>>,
    ) -> Result<(), EngineError> {
        use std::time::{Duration, Instant};

        // A bars-limited run ends at the first frame at or beyond `bars` whole
        // bars under the tempo/meter maps (a changing bar length is summed),
        // rather than assuming a single fixed beat period.
        let total = match bars {
            Some(b) if b > 0 => line.end_frame_of_bars(b),
            _ => u64::MAX,
        };
        let rx = if bars.is_none() {
            let (tx, rx) = mpsc::channel::<()>();
            let signaler = tx.clone();
            ctrlc::set_handler(move || {
                let _ = signaler.send(());
            })
            .map_err(|e| EngineError::Start(format!("cannot install signal handler: {e}")))?;
            // Keep the sender alive so `rx` stays open while playing.
            let _alive = tx;
            Some(rx)
        } else {
            None
        };

        let started = Instant::now();
        let mut position = 0u64;
        let mut rendered = 0u64;
        let mut last_beat = -1i64;
        loop {
            if let Some(rx) = &rx {
                if rx.try_recv().is_ok() {
                    break;
                }
            }
            if position >= total {
                break;
            }
            let target = (started.elapsed().as_secs_f64() * SAMPLE_RATE as f64) as u64;
            if target <= rendered {
                std::thread::sleep(Duration::from_millis(1));
                continue;
            }
            // Clamp to the run's total so a `--bars`-limited run ends exactly on
            // the last bar boundary instead of rendering up to one quantum past
            // it (for an indefinite run `total` is `u64::MAX`, so this is a no-op).
            let n = (target - rendered)
                .min(QUANTUM as u64)
                .min(total.saturating_sub(position));
            let mut buf = vec![0.0f32; n as usize * CHANNELS];
            line.render(position, &mut buf);
            self.sink.lock().unwrap().play(&buf);
            position = position.wrapping_add(n);
            rendered = rendered.wrapping_add(n);
            if let Some(cb) = per_beat.as_mut() {
                // Count a beat only once its start frame lies strictly inside what
                // was rendered, so a bars-limited run's boundary beat (whose click
                // is not played) is not labelled as if it had sounded. The grid
                // and downbeat follow the tempo/meter maps.
                let now_k = line.beat_at_frame(position.saturating_sub(1)) as i64;
                while last_beat < now_k {
                    last_beat += 1;
                    cb(line.is_downbeat(last_beat as u64), false);
                }
            }
        }
        Ok(())
    }

    /// Runs a playback session over `lines`, paced by wall clock like
    /// [`CarmaEngine::run_metronome`]: a worker renders the lines into the
    /// engine's output sink in quantum windows and advances the session clock
    /// so `status` and the daemon's position events grow. The worker stops on
    /// its own when [`CarmaEngine::stop_playback`] flips the flag — no signal
    /// is involved. Zero lines is a legal (silent) session: the clock still
    /// advances, the sink gets nothing. The lines replace the engine's
    /// playback timeline for the session's duration.
    ///
    /// When loop sections are set, each window is split into sub-windows at
    /// the section boundaries (entry, seam, count end) and every sub-window
    /// renders at its folded position (`folded_position`), so a window
    /// crossing a section's end frames the tail then the head of the section
    /// contiguously inside the one sink block the window renders.
    pub fn run_playback(
        &mut self,
        lines: Vec<Box<dyn PlaybackSource + Send>>,
    ) -> Result<(), EngineError> {
        // One session per engine: a playback run and a take are exclusive
        // here (the daemon enforces the same on its single slot).
        if self.recording.load(Ordering::Acquire) || self.playing.load(Ordering::Acquire) {
            return Err(EngineError::Start("already playing".into()));
        }
        *self.playback.lock().unwrap() = lines;
        self.clock.lock().unwrap().reset();
        self.playing.store(true, Ordering::Release);

        let playback = Arc::clone(&self.playback);
        let sink = Arc::clone(&self.sink);
        let clock = Arc::clone(&self.clock);
        let playing = Arc::clone(&self.playing);
        let sections = Arc::clone(&self.loop_sections);
        let handle = std::thread::spawn(move || {
            use std::time::{Duration, Instant};
            let started = Instant::now();
            let mut rendered = 0u64;
            let mut buf = vec![0.0f32; QUANTUM as usize * CHANNELS];
            let mut scratch = vec![0.0f32; QUANTUM as usize * CHANNELS];
            loop {
                if !playing.load(Ordering::Acquire) {
                    break;
                }
                let target = (started.elapsed().as_secs_f64() * SAMPLE_RATE as f64) as u64;
                if target <= rendered {
                    std::thread::sleep(Duration::from_millis(1));
                    continue;
                }
                let n = (target - rendered).min(QUANTUM as u64) as usize;
                let resolved = sections.lock().unwrap().clone();
                let mut lines = playback.lock().unwrap();
                if !lines.is_empty() {
                    let (mix, scratch) = (&mut buf[..n * CHANNELS], &mut scratch[..n * CHANNELS]);
                    mix.fill(0.0);
                    // Render the window one folded sub-window at a time: each
                    // chunk stays inside a single mode (linear walk, or one
                    // uninterrupted lap of a section), so a window crossing a
                    // section's end still reaches the sink as one contiguous
                    // block.
                    let window_end = rendered.wrapping_add(n as u64);
                    let mut w = rendered;
                    while w < window_end {
                        let (fold, chunk_end) = render_chunk(&resolved, w, window_end);
                        let c = (chunk_end - w) as usize;
                        let out_first = (w - rendered) as usize * CHANNELS;
                        let chunk = &mut mix[out_first..out_first + c * CHANNELS];
                        for line in lines.iter_mut() {
                            scratch.fill(0.0);
                            line.render(fold.unwrap_or(w), &mut scratch[..c * CHANNELS]);
                            for (m, s) in chunk.iter_mut().zip(scratch[..c * CHANNELS].iter()) {
                                *m += s;
                            }
                        }
                        w = chunk_end;
                    }
                    drop(lines);
                    sink.lock().unwrap().play(mix);
                } else {
                    drop(lines);
                }
                clock.lock().unwrap().advance(n as u64);
                rendered = rendered.wrapping_add(n as u64);
            }
        });
        self.handle = Some(handle);
        Ok(())
    }

    /// Stops a playback session started by [`CarmaEngine::run_playback`]:
    /// flips the worker's flag and joins it so the rendered position (the
    /// session clock) settles at its final value. A no-op when nothing is
    /// playing.
    pub fn stop_playback(&mut self) {
        if !self.playing.load(Ordering::Acquire) {
            return;
        }
        self.playing.store(false, Ordering::Release);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }

    /// Blocks until the take ends: Ctrl-C (a message on `rx`), a write error
    /// in the record worker, or an external stop. When `beat_period > 0`, also
    /// invokes `per_beat` once per beat as `(downbeat, in_count_off)`. Count-off
    /// beats are timed by real elapsed time over the pre-roll window so the
    /// indicator keeps pace with the clicks being played; recording beats are
    /// emitted only once backed by captured frames so the indicator never runs
    /// ahead of the take.
    fn wait_for_stop_with_beats(
        &self,
        rx: &mpsc::Receiver<()>,
        line: Option<&ClickLine>,
        mut per_beat: Option<Box<dyn FnMut(bool, bool) + Send>>,
    ) {
        let started = std::time::Instant::now();
        // Count-off pacing uses the tempo in effect at beat 0 (the first
        // segment); the grid and downbeat cadence come from the click line's
        // maps, so the indicator follows tempo/meter changes.
        let count_off_beats = line.map_or(0, |l| l.count_off_beats()) as i64;
        let beat_period = line.map_or(0, |l| l.period().max(1.0) as u64);
        let mut count_off_printed: i64 = -1;
        let mut take_printed: i64 = -1;
        let mut saw_capture = false;
        loop {
            if rx
                .recv_timeout(std::time::Duration::from_millis(50))
                .is_ok()
            {
                return;
            }
            let w = self.frames.load(Ordering::Relaxed);
            // Before the first recorded frame the count-off pre-roll is still
            // running; after it the take beats are shown.
            if w > 0 {
                saw_capture = true;
            }
            if beat_period > 0 {
                if let (Some(l), Some(cb)) = (line, per_beat.as_mut()) {
                    if saw_capture {
                        // Recording: print beats backed by captured frames, so
                        // the indicator never runs ahead of the take.
                        let k = l.beat_at_frame(w) as i64;
                        while take_printed < k {
                            take_printed += 1;
                            cb(l.is_downbeat(take_printed as u64), false);
                        }
                    } else if count_off_beats > 0 {
                        // Count-off: tick beats by real elapsed time so the
                        // indicator keeps pace with the clicks being played.
                        let beats_due = (started.elapsed().as_secs_f64() * SAMPLE_RATE as f64
                            / beat_period as f64) as i64;
                        let end = beats_due.min(count_off_beats - 1);
                        while count_off_printed < end {
                            count_off_printed += 1;
                            cb(l.is_downbeat(count_off_printed as u64), true);
                        }
                    }
                }
            }
            if self.write_error.lock().unwrap().is_some() || !self.recording.load(Ordering::Acquire)
            {
                return;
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

/// The next render chunk of a playback window starting at walk position `p`
/// (within `end`, the window's exclusive end): a mode change ends the chunk —
/// a section's entry, its seam, the end of a finite count, or the window end.
/// `folded` is `Some` when the chunk renders inside an active section (the
/// position lines must render at) and `None` for the linear walk. Sections
/// come from `playback::resolve_loops`, which guarantees disjoint ranges with
/// `end > start`.
fn render_chunk(sections: &[playback::LoopSection], p: u64, end: u64) -> (Option<u64>, u64) {
    if let Some(sec) = playback::active_section(sections, p) {
        let len = sec.end - sec.start;
        let rel = p - sec.start;
        // The folded position lines render at is the same [`playback::folded_position`]
        // session status reports, so the rendered audio and the reported
        // position are guaranteed to agree.
        let fold = playback::folded_position(sections, p).expect("p is inside an active section");
        // The seam closes this lap; a finite count's end closes the section
        // (for a `forever` section only the seam matters).
        let lap_end = sec.start.saturating_add((rel / len + 1) * len);
        let exit = match sec.passes {
            Some(n) => sec.start.saturating_add(n * len),
            None => u64::MAX,
        };
        (Some(fold), end.min(lap_end).min(exit))
    } else {
        // Linear walk until the next section starts.
        let next = sections
            .iter()
            .map(|s| s.start)
            .filter(|&s| s > p)
            .min()
            .unwrap_or(u64::MAX);
        (None, end.min(next))
    }
}

impl Engine for CarmaEngine {
    fn start(&mut self, out_path: &Path) -> Result<(), EngineError> {
        if self.recording.load(Ordering::Acquire) {
            return Err(EngineError::Start("already recording".into()));
        }
        let recorder =
            (self.recorder_factory)(out_path).map_err(|e| EngineError::Start(e.to_string()))?;
        *self.recorder.lock().unwrap() = Some(recorder);
        self.write_error.lock().unwrap().take();
        self.clock.lock().unwrap().reset();
        self.frames.store(0, Ordering::Relaxed);

        self.stop.store(false, Ordering::Release);
        self.recording.store(true, Ordering::Release);

        let source = Arc::clone(&self.source);
        let clock = Arc::clone(&self.clock);
        let recorder = Arc::clone(&self.recorder);
        let write_error = Arc::clone(&self.write_error);
        let stop = Arc::clone(&self.stop);
        let frames = Arc::clone(&self.frames);
        let playback = Arc::clone(&self.playback);
        let sink = Arc::clone(&self.sink);
        let recording_offset = self.recording_offset;

        let handle = std::thread::spawn(move || {
            let mut buf = vec![0.0f32; QUANTUM as usize * CHANNELS];
            let mut mix = vec![0.0f32; QUANTUM as usize * CHANNELS];
            let mut scratch = vec![0.0f32; QUANTUM as usize * CHANNELS];
            // Recording begins once the count-off pre-roll (offset_frames) has
            // passed; until then input is drained so the source keeps flowing
            // and the click still plays to the sink, but nothing enters the WAV.
            let mut capture_started = recording_offset == 0;
            loop {
                if stop.load(Ordering::Acquire) {
                    break;
                }
                let n = source.lock().unwrap().read(&mut buf);
                if n == 0 {
                    // Paced source: no frames due yet; retry shortly.
                    continue;
                }
                let n_us = n as usize;
                let t0 = clock.lock().unwrap().now();
                clock.lock().unwrap().advance(n as u64);
                if !capture_started && t0 >= recording_offset {
                    capture_started = true;
                }
                if capture_started {
                    let chunk = &buf[..n_us * CHANNELS];
                    match recorder.lock().unwrap().as_mut().map(|r| r.push(chunk)) {
                        Some(Ok(())) => {
                            frames.fetch_add(n as u64, Ordering::Relaxed);
                        }
                        Some(Err(e)) => {
                            // Stop capturing on a write error and remember it so
                            // `stop` can surface it after finalizing the take.
                            *write_error.lock().unwrap() = Some(e);
                            break;
                        }
                        None => break,
                    }
                }
                // The output sink carries only the rendered playback lines (the
                // metronome click); the live capture never reaches the output —
                // the performer uses the device's direct monitoring for the
                // zero-latency pass-through, so there is no software monitor
                // latency or double-hearing. The click never enters the recorder.
                let mut lines = playback.lock().unwrap();
                if !lines.is_empty() {
                    let (mix, scratch) =
                        (&mut mix[..n_us * CHANNELS], &mut scratch[..n_us * CHANNELS]);
                    mix.fill(0.0);
                    for line in lines.iter_mut() {
                        scratch.fill(0.0);
                        line.render(t0, scratch);
                        for (m, s) in mix.iter_mut().zip(scratch.iter()) {
                            *m += s;
                        }
                    }
                    sink.lock().unwrap().play(mix);
                }
            }
        });
        self.handle = Some(handle);
        Ok(())
    }

    fn stop(&mut self) -> Result<(), EngineError> {
        if !self.recording.load(Ordering::Acquire) {
            return Ok(());
        }
        self.stop.store(true, Ordering::Release);

        // Join the worker regardless of outcome so finalize always runs below.
        // A panicked worker must not skip WAV finalization.
        let mut problems = Vec::new();
        if let Some(handle) = self.handle.take() {
            if handle.join().is_err() {
                problems.push("record thread panicked".to_string());
            }
        }

        // Recover a poisoned lock: if the worker panicked while holding it, we
        // still take and finalize the recorder so the file is left valid.
        let recorder = self
            .recorder
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
        if let Some(mut r) = recorder {
            self.frames.store(r.frames_written(), Ordering::Relaxed);
            if let Err(e) = r.finalize() {
                problems.push(format!("finalize failed: {e}"));
            }
        }

        self.recording.store(false, Ordering::Release);

        // Surface a take that ended on a write error: the partial file is
        // finalized above, but the caller must learn the take did not complete.
        if let Some(err) = self.write_error.lock().unwrap().take() {
            let cause = match err {
                RecorderError::DiskFull(_) => "disk full",
                _ => "write error",
            };
            let frames_written = self.frames.load(Ordering::Relaxed);
            problems.push(format!(
                "{cause}: recording stopped, wrote {frames_written} frames"
            ));
        }

        if problems.is_empty() {
            Ok(())
        } else {
            Err(EngineError::Stop(problems.join("; ")))
        }
    }

    fn status(&self) -> EngineStatus {
        EngineStatus {
            recording: self.recording.load(Ordering::Acquire),
            written_frames: self.frames.load(Ordering::Relaxed),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use recorder::{read_wav_header, testing::FailAfterWriter};

    #[test]
    fn records_a_valid_stereo_48k_wav_matching_duration() {
        let path = std::env::temp_dir().join(format!("carma_e2e_{}.wav", std::process::id()));
        let mut engine = CarmaEngine::new();
        engine.start(&path).unwrap();

        let done = {
            let mut done = 0u64;
            let deadline = std::time::Instant::now() + std::time::Duration::from_millis(400);
            while std::time::Instant::now() < deadline {
                let s = engine.status();
                if s.written_frames > 18_000 {
                    // ~0.4 s at 48 kHz captured; enough to assert duration.
                    done = s.written_frames;
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            done
        };

        // The paced fake source must have streamed real-time frames.
        assert!(
            done > 1000,
            "engine should have captured frames, got {done}"
        );
        engine.stop().unwrap();
        let status = engine.status();
        assert!(!status.recording, "engine must report stopped");

        let h = read_wav_header(&path).unwrap();
        assert_eq!(h.format, 1, "PCM format tag");
        assert_eq!(h.bits_per_sample, 24, "bits per sample");
        assert_eq!(h.sample_rate, 48_000, "sample rate");
        assert_eq!(h.channels, 2, "channels");
        assert_eq!(
            u64::from(h.num_frames),
            status.written_frames,
            "header frame count must match recorded duration"
        );

        std::fs::remove_file(&path).ok();
    }

    #[test]
    fn session_frames_counts_the_count_off_pre_roll() {
        let path = std::env::temp_dir().join(format!("carma_session_{}.wav", std::process::id()));
        let mut engine = CarmaEngine::new();
        // A 0.5 s count-off pre-roll (half of the real-time 1 s pacing below).
        engine.recording_offset = 24_000;
        engine.start(&path).unwrap();

        // Well inside the pre-roll: nothing captured yet, but the session
        // clock has already advanced through pre-roll frames.
        std::thread::sleep(std::time::Duration::from_millis(300));
        assert_eq!(
            engine.status().written_frames,
            0,
            "pre-roll must not capture"
        );
        let pre_roll = engine.session_frames();
        assert!(
            pre_roll >= 10_000,
            "session clock must count pre-roll frames, got {pre_roll}"
        );

        // Past the pre-roll, capture starts and the clock keeps counting.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while engine.status().written_frames == 0 {
            assert!(
                std::time::Instant::now() < deadline,
                "capture must start after the pre-roll"
            );
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(
            engine.session_frames() > pre_roll,
            "session clock must continue through the take"
        );

        engine.stop().unwrap();
        std::fs::remove_file(&path).ok();
    }

    #[test]
    fn disk_full_yields_partial_wav_and_surfaces_error() {
        let path = std::env::temp_dir().join(format!("carma_diskfull_{}.wav", std::process::id()));
        // Room for 300 stereo frames (300 * 2 channels * 3 bytes) of body.
        let budget = 300 * 2 * 3;
        let mut engine = CarmaEngine::with_recorder_factory(Box::new(move |path| {
            let file = std::fs::File::create(path).map_err(|e| RecorderError::Io(e.to_string()))?;
            let writer = FailAfterWriter::new(
                file,
                budget,
                std::io::Error::new(std::io::ErrorKind::StorageFull, "no space left on device"),
            );
            let r = WavRecorder::from_writer(writer, interfaces::SAMPLE_RATE, CHANNELS as u16)?;
            Ok(Box::new(r) as Box<dyn Recorder + Send>)
        }));

        engine.start(&path).unwrap();
        // The fake source paces at 48 kHz; the failing write happens on the
        // first block (~21 ms), well within this window.
        std::thread::sleep(std::time::Duration::from_millis(300));

        let stop = engine.stop();
        let message = stop.unwrap_err().to_string();
        assert!(
            message.contains("disk full"),
            "must classify the failure as disk full, got: {message}"
        );
        assert!(
            message.contains("stopped, wrote 300 frames"),
            "must report the frames actually written, got: {message}"
        );
        assert!(!engine.status().recording, "engine must report stopped");

        let h = read_wav_header(&path).unwrap();
        assert_eq!(
            h.num_frames, 300,
            "partial header must match written frames"
        );
        assert_eq!(
            engine.status().written_frames,
            300,
            "surfaced frame count must match the recorded bytes"
        );

        std::fs::remove_file(&path).ok();
    }

    #[test]
    fn take_ending_on_disk_full_stops_without_a_signal() {
        let path = std::env::temp_dir().join(format!("carma_autostop_{}.wav", std::process::id()));
        let budget = 300 * 2 * 3;
        let mut engine = CarmaEngine::with_recorder_factory(Box::new(move |path| {
            let file = std::fs::File::create(path).map_err(|e| RecorderError::Io(e.to_string()))?;
            let writer = FailAfterWriter::new(
                file,
                budget,
                std::io::Error::new(std::io::ErrorKind::StorageFull, "no space left on device"),
            );
            let r = WavRecorder::from_writer(writer, interfaces::SAMPLE_RATE, CHANNELS as u16)?;
            Ok(Box::new(r) as Box<dyn Recorder + Send>)
        }));
        engine.start(&path).unwrap();

        // No signal is sent: `wait_for_stop` must end on its own when the
        // disk-full write fails, and `stop` must surface the failure.
        let (_tx, rx) = mpsc::channel::<()>();
        engine.wait_for_stop_with_beats(&rx, None, None);
        let message = engine.stop().unwrap_err().to_string();
        assert!(
            message.contains("disk full"),
            "must classify the failure as disk full, got: {message}"
        );
        assert!(
            message.contains("stopped, wrote 300 frames"),
            "must report the frames actually written, got: {message}"
        );

        let h = read_wav_header(&path).unwrap();
        assert_eq!(
            h.num_frames, 300,
            "partial header must match written frames"
        );

        std::fs::remove_file(&path).ok();
    }

    #[test]
    fn sigint_finalizes_valid_sample_accurate_wav() {
        use std::process::Command;
        use std::time::{Duration, Instant};

        let path = std::env::temp_dir().join(format!("carma_sigint_{}.wav", std::process::id()));
        let wav_path = path.clone();
        let mut engine = CarmaEngine::new();
        let started = Instant::now();
        let worker = std::thread::spawn(move || engine.record_until_signal(&wav_path));

        std::thread::sleep(Duration::from_millis(500));
        let pid = std::process::id();
        let kill = Command::new("kill")
            .args(["-INT", &pid.to_string()])
            .status()
            .expect("kill must run");
        assert!(kill.success(), "SIGINT must be deliverable");

        let result = worker.join().expect("record thread must not panic");
        assert!(result.is_ok(), "clean Ctrl-C stop must succeed: {result:?}");
        let elapsed_secs = started.elapsed().as_secs_f64();

        let h = read_wav_header(&path).unwrap();
        let expected = elapsed_secs * 48_000.0;
        let delta = h.num_frames as f64 - expected;
        assert!(
            delta.abs() < 48_000.0 * 0.75,
            "length must be sample-accurate (frame count {}) vs elapsed {:.2}s",
            h.num_frames,
            elapsed_secs
        );
        assert!(h.num_frames > 0, "take must not be empty");

        std::fs::remove_file(&path).ok();
    }

    #[test]
    fn renders_one_metronome_beat_through_the_sink() {
        let dir = std::env::temp_dir().join(format!("carma_beat_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("project.json");
        std::fs::write(
            &file,
            r#"{"metronome":{"enabled":true,"count_off_bars":0,"first_beat":{"frequency_hz":880,"gain":0.8},"other_beats":{"frequency_hz":440,"gain":0.6}},"tempo":[{"bpm":120}],"meter":[{"numerator":4}]}"#,
        )
        .unwrap();

        let records = Arc::new(Mutex::new(Vec::new()));
        let mut engine = CarmaEngine::with_parts(
            Box::new(FakeAudioSource::new()),
            Box::new(RecordingSink::new(Arc::clone(&records))),
            Box::new(|path| {
                let r = WavRecorder::open(path, SAMPLE_RATE, CHANNELS as u16)?;
                Ok(Box::new(r) as Box<dyn Recorder + Send>)
            }),
        );
        let frames = engine.render_beat(&file).unwrap();
        assert_eq!(
            frames, 2400,
            "one 50 ms click at 120 bpm must reach the output sink"
        );
        let stream = records.lock().unwrap().clone();
        assert!(mono(&stream, 0, 2400).iter().any(|x| x.abs() > 1e-3));

        std::fs::remove_dir_all(&dir).ok();
    }

    // --- Ticket 02: metronome click rendering through the output sink ---

    /// Determinstic test source: emits exactly `remaining` frames of a 1 kHz
    /// stereo sine at full speed (no wall-clock pacing), so the record worker
    /// drains a bounded take without waiting on real time.
    struct BurstSource {
        emitted: u64,
        remaining: u64,
    }

    impl BurstSource {
        fn new(frames: u64) -> Self {
            Self {
                emitted: 0,
                remaining: frames,
            }
        }
    }

    impl AudioSource for BurstSource {
        fn sample_rate(&self) -> u32 {
            SAMPLE_RATE
        }

        fn channels(&self) -> usize {
            CHANNELS
        }

        fn read(&mut self, out: &mut [f32]) -> usize {
            let max = out.len() / CHANNELS;
            let n = self.remaining.min(max as u64) as usize;
            let omega = 2.0 * std::f64::consts::PI * 1000.0 / SAMPLE_RATE as f64;
            for f in 0..n {
                let s = (omega * (self.emitted + f as u64) as f64).sin() as f32;
                out[f * CHANNELS] = s;
                out[f * CHANNELS + 1] = s;
            }
            self.emitted += n as u64;
            self.remaining -= n as u64;
            n
        }
    }

    /// Sink that records every block handed to it, for asserting what the
    /// engine actually played (clicks at beat frames, silence in between).
    #[derive(Clone)]
    struct RecordingSink {
        records: Arc<Mutex<Vec<f32>>>,
    }

    impl RecordingSink {
        fn new(records: Arc<Mutex<Vec<f32>>>) -> Self {
            Self { records }
        }
    }

    impl OutputSink for RecordingSink {
        fn sample_rate(&self) -> u32 {
            SAMPLE_RATE
        }

        fn channels(&self) -> usize {
            CHANNELS
        }

        fn play(&mut self, buf: &[f32]) -> usize {
            let frames = buf.len() / CHANNELS;
            self.records.lock().unwrap().extend_from_slice(buf);
            frames
        }

        fn frames_played(&self) -> u64 {
            (self.records.lock().unwrap().len() / CHANNELS) as u64
        }
    }

    fn mono(stream: &[f32], frame: usize, n: usize) -> Vec<f32> {
        let start = frame * CHANNELS;
        stream[start..start + n * CHANNELS]
            .iter()
            .step_by(CHANNELS)
            .copied()
            .collect()
    }

    /// Decodes the 24-bit PCM body of a WAV written by `WavRecorder` (little
    /// endian, sign-extended from bit 23).
    fn read_wav_samples(path: &Path) -> Vec<f32> {
        let bytes = std::fs::read(path).unwrap();
        let mut out = Vec::with_capacity((bytes.len() - 44) / 3);
        for chunk in bytes[44..].as_chunks::<3>().0 {
            let mut raw =
                i32::from(chunk[0]) | (i32::from(chunk[1]) << 8) | (i32::from(chunk[2]) << 16);
            if raw & 0x800000 != 0 {
                raw -= 0x1000000;
            }
            out.push(raw as f32 / 8_388_607.0);
        }
        out
    }

    #[test]
    fn record_worker_renders_clicks_to_the_sink_but_never_into_the_wav() {
        use metronome::{ClickLine, ClickLineConfig, ClickTone};

        // 240 bpm → 12000-frame beat period; the take covers 4 beats.
        let total = 4 * 12_000;
        let records = Arc::new(Mutex::new(Vec::new()));
        let mut engine = CarmaEngine::with_parts(
            Box::new(BurstSource::new(total)),
            Box::new(RecordingSink::new(Arc::clone(&records))),
            Box::new(|path| {
                let r = WavRecorder::open(path, SAMPLE_RATE, CHANNELS as u16)?;
                Ok(Box::new(r) as Box<dyn Recorder + Send>)
            }),
        );
        engine.add_playback(Box::new(ClickLine::new(ClickLineConfig {
            enabled: true,
            count_off_bars: 0,
            bpm: 240.0,
            numerator: 4,
            first_beat: ClickTone {
                frequency_hz: 880.0,
                gain: 0.8,
            },
            other_beats: ClickTone {
                frequency_hz: 440.0,
                gain: 0.6,
            },
        })));

        let path = std::env::temp_dir().join(format!("carma_metronome_{}.wav", std::process::id()));
        engine.start(&path).unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while engine.status().written_frames < total {
            assert!(
                std::time::Instant::now() < deadline,
                "worker stalled before draining the burst"
            );
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        engine.stop().unwrap();

        // The sink carried the metronome stream: clicks at every beat frame,
        // silence between them.
        let stream = records.lock().unwrap().clone();
        assert_eq!(stream.len() / CHANNELS, total as usize);
        for k in 0..4 {
            let head = mono(&stream, k * 12_000, 2_400);
            assert!(
                head.iter().any(|x| x.abs() > 1e-3),
                "beat {k} must reach the sink"
            );
        }
        let gap = mono(&stream, 12_000 - 200, 200);
        assert!(
            gap.iter().all(|x| x.abs() < 1e-6),
            "the sink must be silent between clicks"
        );

        // The WAV holds only the 1 kHz input: any click leaked into it would
        // break the match against the expected source sine.
        let wav = read_wav_samples(&path);
        assert_eq!(wav.len(), total as usize * CHANNELS);
        for (f, &sample) in wav.iter().enumerate() {
            let frame = (f / CHANNELS) as f64;
            let expected =
                (2.0 * std::f64::consts::PI * 1000.0 * frame / SAMPLE_RATE as f64).sin() as f32;
            assert!(
                (sample - expected).abs() < 1e-4,
                "frame {f} is not the pure input signal (click leaked?)"
            );
        }

        std::fs::remove_file(&path).ok();
    }

    #[test]
    fn count_off_pre_roll_delays_recording_but_click_plays_through() {
        use metronome::{ClickLine, ClickLineConfig, ClickTone};

        // 120 bpm → 24000-frame period. Two bars of source; one bar (4 beats)
        // is the count-off pre-roll that must be cut from the recorded take.
        let total = 8 * 24_000;
        let offset = 4 * 24_000;
        let records = Arc::new(Mutex::new(Vec::new()));
        let mut engine = CarmaEngine::with_parts(
            Box::new(BurstSource::new(total)),
            Box::new(RecordingSink::new(Arc::clone(&records))),
            Box::new(|path| {
                let r = WavRecorder::open(path, SAMPLE_RATE, CHANNELS as u16)?;
                Ok(Box::new(r) as Box<dyn Recorder + Send>)
            }),
        );
        engine.recording_offset = offset;
        engine.add_playback(Box::new(ClickLine::new(ClickLineConfig {
            enabled: true,
            count_off_bars: 1,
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
        })));

        let path = std::env::temp_dir().join(format!("carma_countoff_{}.wav", std::process::id()));
        // `start` honors the engine's count-off offset, mirroring the CLI take.
        engine.start(&path).unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while engine.status().written_frames < total - offset - 2048 {
            assert!(std::time::Instant::now() < deadline, "worker stalled");
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        let recorded = engine.status().written_frames;
        engine.stop().unwrap();

        // The take excludes the count-off bar: about total - offset, not the
        // full source length.
        assert!(
            (total - offset).abs_diff(recorded) <= 2048,
            "count-off must be cut from the take, recorded {recorded} (total {total}, offset {offset})"
        );

        // The sink carried clicks for the whole session, including the
        // count-off beats the performer hears but that never enter the WAV.
        let stream = records.lock().unwrap().clone();
        assert_eq!(
            stream.len() / CHANNELS,
            total as usize,
            "sink must play the full session window"
        );
        for k in 0..8 {
            let head = mono(&stream, k * 24_000, 2_400);
            assert!(
                head.iter().any(|x| x.abs() > 1e-3),
                "beat {k} must reach the sink"
            );
        }

        std::fs::remove_file(&path).ok();
    }

    #[test]
    fn standalone_metronome_renders_n_bars_to_the_sink_then_stops() {
        let dir = std::env::temp_dir().join(format!("carma_mtr_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("project.json");
        std::fs::write(
            &file,
            r#"{"ports":{"outputs":[{"id":"out-main","name":"Fake Headphones"}]},"metronome":{"output":{"port":"out-main"}},"tempo":[{"bpm":480}],"meter":[{"numerator":4}]}"#,
        )
        .unwrap();

        let plan = CarmaEngine::plan_metronome(&file, Some(480.0), true).unwrap();
        let mut engine = plan.engine;
        assert_eq!(engine.sink_frames_played(), 0, "no audio before playing");
        // One 4/4 bar at 480 bpm: beat period 48000×60/480 = 6000 frames, so a
        // bar is 4 × 6000 = 24000 frames.
        engine.run_metronome(plan.line, Some(1), None).unwrap();
        let played = engine.sink_frames_played();
        assert_eq!(
            played, 24_000,
            "a one-bar run must stop exactly at the bar boundary, got {played}"
        );

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn standalone_metronome_follows_a_tempo_change() {
        let dir = std::env::temp_dir().join(format!("carma_mtrmap_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("project.json");
        std::fs::write(
            &file,
            r#"{"ports":{"outputs":[{"id":"out-main","name":"Fake Headphones"}]},"metronome":{"output":{"port":"out-main"}},"tempo":[{"at":{"beats":0},"bpm":480},{"at":{"beats":2},"bpm":960}],"meter":[{"at":{"beats":0},"numerator":4}]}"#,
        )
        .unwrap();

        let plan = CarmaEngine::plan_metronome(&file, None, true).unwrap();
        let mut engine = plan.engine;
        // One 4/4 bar = beats 0..4: beats 0-1 at 480 bpm (6000 frames each),
        // beat 2 onward at 960 bpm (3000 frames each). The bar ends at beat 4:
        // 2×6000 + 2×3000 = 18000 frames. A constant 480 would be 24000.
        engine.run_metronome(plan.line, Some(1), None).unwrap();
        let played = engine.sink_frames_played();
        assert_eq!(
            played, 18_000,
            "a one-bar run must follow the tempo change, got {played}"
        );

        std::fs::remove_dir_all(&dir).ok();
    }

    // --- Track playback (ticket 01): clip sessions and takes with clips ---

    /// Frames → audio ticks at the canonical 282240000 ticks_per_second.
    fn ticks(frames: u64) -> u64 {
        frames * 5880
    }

    /// Writes a constant-amplitude 48k 24-bit stereo WAV fixture `frames`
    /// long at `value` per channel.
    fn write_constant_wav(path: &Path, frames: usize, value: f32) {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        let mut r = WavRecorder::open(path, SAMPLE_RATE, CHANNELS as u16).unwrap();
        let mut left = frames;
        while left > 0 {
            let n = left.min(4096);
            let mut buf = Vec::with_capacity(n * 2);
            for _ in 0..n {
                buf.extend_from_slice(&[value, value]);
            }
            r.push(&buf).unwrap();
            left -= n;
        }
        r.finalize().unwrap();
    }

    /// A project with one source, one track with one clip (at `start_frames`
    /// for `length_frames` at `gain`) and a Master bus to the "out-main"
    /// output port, plus the ports surface.
    fn write_clip_project(
        dir: &Path,
        source: &str,
        start_frames: u64,
        length_frames: u64,
        gain: f64,
    ) {
        std::fs::write(
            dir.join("project.json"),
            format!(
                r#"{{
  "sample_rate": 48000,
  "ticks_per_second": 282240000,
  "ports": {{ "outputs": [ {{ "id": "out-main", "name": "Fake Headphones" }} ] }},
  "sources": [ {{ "id": "src-1", "path": "{source}" }} ],
  "tracks": [
    {{
      "id": "trk-1",
      "channel": {{ "gain": {{ "id": "g-1", "value": {gain} }}, "output": {{ "bus": "bus-master" }} }},
      "clips": [
        {{
          "id": "clip-1",
          "position": {{ "audio": {} }},
          "length": {{ "audio": {} }},
          "content": {{ "type": "audio", "source": "src-1", "offset": 0 }}
        }}
      ]
    }}
  ],
  "buses": [
    {{ "id": "bus-master", "name": "Master", "channel": {{ "output": {{ "port": "out-main" }} }} }}
  ]
}}"#,
                ticks(start_frames),
                ticks(length_frames)
            ),
        )
        .unwrap();
    }

    #[test]
    fn playback_plan_runs_the_clip_session_into_the_sink() {
        let dir = std::env::temp_dir().join(format!("carma_planplay_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        write_constant_wav(&dir.join("media/tone.wav"), 48_000, 0.25);
        write_clip_project(&dir, "media/tone.wav", 0, 48_000, 0.5);

        let plan = CarmaEngine::plan_playback(&dir.join("project.json"), true).unwrap();
        assert_eq!(plan.lines.len(), 1, "one clip resolves to one line");
        let mut engine = plan.engine;
        assert_eq!(
            engine.sink_frames_played(),
            0,
            "nothing plays before the session"
        );

        engine.run_playback(plan.lines).unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while engine.sink_frames_played() < 1000 {
            assert!(
                std::time::Instant::now() < deadline,
                "playback worker stalled"
            );
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let played = engine.sink_frames_played();
        let position = engine.session_frames();
        assert!(played > 1000, "the sink must receive frames, got {played}");
        assert!(
            position > 1000,
            "the session clock must grow, got {position}"
        );

        engine.stop_playback();
        assert!(
            engine.session_frames() >= position,
            "stopping settles the session clock"
        );

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn playback_mixes_clip_content_at_gain_with_silence_before_position() {
        let dir = std::env::temp_dir().join(format!("carma_playcontent_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        // A constant 0.25 clip: at position 1 s (48000 frames), 0.5 s long,
        // gain 0.5 → the sink must hold silence for the first second, then
        // 0.125 until 1.5 s.
        write_constant_wav(&dir.join("media/tone.wav"), 48_000, 0.25);
        write_clip_project(&dir, "media/tone.wav", 48_000, 24_000, 0.5);
        let config = config::FileConfig::open(&dir.join("project.json")).unwrap();
        let built = playback::build_lines(&config, &dir, None).unwrap();

        let records = Arc::new(Mutex::new(Vec::new()));
        let mut engine = CarmaEngine::with_parts(
            Box::new(FakeAudioSource::new()),
            Box::new(RecordingSink::new(Arc::clone(&records))),
            Box::new(|path| {
                let r = WavRecorder::open(path, SAMPLE_RATE, CHANNELS as u16)?;
                Ok(Box::new(r) as Box<dyn Recorder + Send>)
            }),
        );
        engine.run_playback(built.lines).unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while engine.sink_frames_played() < 74_000 {
            assert!(
                std::time::Instant::now() < deadline,
                "playback worker stalled"
            );
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        engine.stop_playback();

        let stream = records.lock().unwrap().clone();
        let frames = stream.len() / CHANNELS;
        assert!(
            frames >= 72_000,
            "must render past the clip end, got {frames}"
        );
        assert!(
            mono(&stream, 0, 47_000).iter().all(|x| x.abs() < 1e-6),
            "the sink must stay silent for 1 s before the clip"
        );
        let region = mono(&stream, 48_000, 24_000);
        for (i, x) in region.iter().enumerate() {
            assert!(
                (x - 0.125).abs() < 1e-3,
                "clip frame {i} must reach the sink at the gain: {x}"
            );
        }

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn take_mixes_click_and_clip_into_the_sink_but_the_wav_stays_pure_input() {
        let dir = std::env::temp_dir().join(format!("carma_takemix_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        write_constant_wav(&dir.join("media/tone.wav"), 48_000, 0.25);
        std::fs::write(
            dir.join("project.json"),
            format!(
                r#"{{
  "sample_rate": 48000,
  "ticks_per_second": 282240000,
  "ports": {{
    "inputs": [ {{ "id": "in-mono", "name": "Fake Input 1" }} ],
    "outputs": [ {{ "id": "out-main", "name": "Fake Headphones" }} ]
  }},
  "metronome": {{
    "enabled": true,
    "count_off_bars": 0,
    "first_beat": {{"frequency_hz": 880, "gain": 0.8}},
    "other_beats": {{"frequency_hz": 440, "gain": 0.6}},
    "output": {{"port": "out-main"}}
  }},
  "tempo": [{{"at": {{"beats": 0}}, "bpm": 120.0}}],
  "meter": [{{"at": {{"beats": 0}}, "numerator": 4, "denominator": 4}}],
  "sources": [ {{ "id": "src-1", "path": "media/tone.wav" }} ],
  "tracks": [
    {{
      "id": "trk-1",
      "channel": {{ "gain": {{ "value": 1.0 }}, "output": {{ "bus": "bus-master" }} }},
      "clips": [
        {{
          "id": "clip-1",
          "position": {{ "audio": {} }},
          "length": {{ "audio": {} }},
          "content": {{ "type": "audio", "source": "src-1", "offset": 0 }}
        }}
      ]
    }}
  ],
  "buses": [
    {{ "id": "bus-master", "name": "Master", "channel": {{ "output": {{ "port": "out-main" }} }} }}
  ]
}}"#,
                ticks(0),
                ticks(48_000)
            ),
        )
        .unwrap();

        let config = config::FileConfig::open(&dir.join("project.json")).unwrap();
        let mut built = playback::build_lines(&config, &dir, None).unwrap();
        assert_eq!(built.lines.len(), 1);

        // Two seconds of 1 kHz input at 120 bpm: four beats, one clip.
        let total = 8 * 24_000;
        let records = Arc::new(Mutex::new(Vec::new()));
        let mut engine = CarmaEngine::with_parts(
            Box::new(BurstSource::new(total)),
            Box::new(RecordingSink::new(Arc::clone(&records))),
            Box::new(|path| {
                let r = WavRecorder::open(path, SAMPLE_RATE, CHANNELS as u16)?;
                Ok(Box::new(r) as Box<dyn Recorder + Send>)
            }),
        );
        engine.add_playback(Box::new(ClickLine::new(ClickLineConfig {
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
        })));
        engine.add_playback(built.lines.remove(0));

        let path = std::env::temp_dir().join(format!("carma_takemix_{}.wav", std::process::id()));
        engine.start(&path).unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while engine.status().written_frames < total - 2048 {
            assert!(std::time::Instant::now() < deadline, "worker stalled");
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        engine.stop().unwrap();

        // The sink carried both lines: the clip's constant at its own frames
        // and the clicks on top of it at every beat.
        let stream = records.lock().unwrap().clone();
        assert_eq!(stream.len() / CHANNELS, total as usize);
        // Between beat 0's click (0..2400) and beat 1 (24000) the sink holds
        // only the clip: 0.25 untouched.
        let gap = mono(&stream, 12_000, 1000);
        assert!(
            gap.iter().all(|x| (x - 0.25).abs() < 1e-4),
            "the clip must play between clicks"
        );
        for k in 0..4 {
            let head = mono(&stream, k * 24_000, 2_400);
            assert!(
                head.iter().any(|x| *x > 0.4),
                "beat {k} must add its click to the clip"
            );
        }

        // The take's WAV holds only the captured 1 kHz input: neither the
        // click nor the clip may leak into the recording.
        let wav = read_wav_samples(&path);
        assert_eq!(wav.len(), total as usize * CHANNELS);
        for (f, &sample) in wav.iter().enumerate() {
            let frame = (f / CHANNELS) as f64;
            let expected =
                (2.0 * std::f64::consts::PI * 1000.0 * frame / SAMPLE_RATE as f64).sin() as f32;
            assert!(
                (sample - expected).abs() < 1e-4,
                "frame {f} is not the pure input signal (clip or click leaked?)"
            );
        }

        std::fs::remove_file(&path).ok();
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn plan_record_fails_fast_when_a_clip_source_is_missing() {
        let dir = std::env::temp_dir().join(format!("carma_planmiss_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        write_clip_project(&dir, "media/missing.wav", 0, 48_000, 1.0);
        // The project has no metronome and no input port except the fake
        // surface's; the missing clip source must fail the take before any
        // input port or route check matters.
        std::fs::write(
            dir.join("project.json"),
            std::fs::read_to_string(dir.join("project.json")).unwrap()
                .replacen(
                    "\"ports\": { \"outputs\":",
                    "\"ports\": { \"inputs\": [ { \"id\": \"in-mono\", \"name\": \"Fake Input 1\" } ], \"outputs\":",
                    1,
                ),
        )
        .unwrap();

        let err = match CarmaEngine::plan_record(&dir.join("project.json"), None, None, true) {
            Ok(_) => panic!("planning must fail on a missing clip source"),
            Err(e) => e.to_string(),
        };
        assert!(
            err.contains("cannot open source file"),
            "must name the missing file: {err}"
        );
        let wavs = std::fs::read_dir(dir.join("media"))
            .map(|it| it.count())
            .unwrap_or(0);
        assert_eq!(wavs, 0, "no take may be written when planning fails");

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn plan_record_refuses_clips_routed_to_a_different_port_than_the_metronome() {
        let dir = std::env::temp_dir().join(format!("carma_planport_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        write_constant_wav(&dir.join("media/tone.wav"), 48_000, 0.25);
        std::fs::write(
            dir.join("project.json"),
            r#"{
  "sample_rate": 48000,
  "ticks_per_second": 282240000,
  "ports": {
    "inputs": [ { "id": "in-mono", "name": "Fake Input 1" } ],
    "outputs": [
      { "id": "out-main", "name": "Fake Headphones" },
      { "id": "out-other", "name": "Fake Speakers" }
    ]
  },
  "metronome": {
    "enabled": true,
    "count_off_bars": 0,
    "first_beat": {"frequency_hz": 880, "gain": 0.8},
    "other_beats": {"frequency_hz": 440, "gain": 0.6},
    "output": {"port": "out-main"}
  },
  "tempo": [{"at": {"beats": 0}, "bpm": 120.0}],
  "meter": [{"at": {"beats": 0}, "numerator": 4, "denominator": 4}],
  "sources": [ { "id": "src-1", "path": "media/tone.wav" } ],
  "tracks": [
    {
      "id": "trk-1",
      "channel": { "gain": { "value": 1.0 }, "output": { "bus": "bus-master" } },
      "clips": [
        {
          "id": "clip-1",
          "position": { "audio": 0 },
          "length": { "audio": 282240000 },
          "content": { "type": "audio", "source": "src-1", "offset": 0 }
        }
      ]
    }
  ],
  "buses": [
    { "id": "bus-master", "name": "Master", "channel": { "output": { "port": "out-other" } } }
  ]
}"#,
        )
        .unwrap();

        let err = match CarmaEngine::plan_record(&dir.join("project.json"), None, None, true) {
            Ok(_) => panic!("a take mixing a click and clips on different ports must fail"),
            Err(e) => e.to_string(),
        };
        assert!(
            err.contains("needs a single output port"),
            "must name the single-port requirement: {err}"
        );
        assert!(
            err.contains("out-other") && err.contains("out-main"),
            "must name both conflicting ports: {err}"
        );

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn standalone_metronome_bpm_override_forces_a_steady_tempo() {
        let dir = std::env::temp_dir().join(format!("carma_mtrbpm_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("project.json");
        std::fs::write(
            &file,
            r#"{"ports":{"outputs":[{"id":"out-main","name":"Fake Headphones"}]},"metronome":{"output":{"port":"out-main"}},"tempo":[{"at":{"beats":0},"bpm":480},{"at":{"beats":2},"bpm":960}],"meter":[{"at":{"beats":0},"numerator":4}]}"#,
        )
        .unwrap();

        // --bpm 480 overrides the tempo map (ignoring the 960 change) while the
        // meter map is kept: a one-bar run is 4×6000 = 24000 frames.
        let plan = CarmaEngine::plan_metronome(&file, Some(480.0), true).unwrap();
        let mut engine = plan.engine;
        engine.run_metronome(plan.line, Some(1), None).unwrap();
        let played = engine.sink_frames_played();
        assert_eq!(
            played, 24_000,
            "--bpm must ignore the tempo map's change, got {played}"
        );

        std::fs::remove_dir_all(&dir).ok();
    }

    // --- Loop regions (ticket 03): looping sections on playback sessions ---

    /// A per-frame-distinct ramp WAV: `value * ((i mod period) / period)`, so
    /// any seam restart, gap or drift in the sink shows as a value mismatch.
    fn write_pattern_wav(path: &Path, frames: usize, period: usize, value: f32) {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        let mut r = WavRecorder::open(path, SAMPLE_RATE, CHANNELS as u16).unwrap();
        let mut left = frames;
        let mut i = 0usize;
        while left > 0 {
            let n = left.min(4096);
            let mut buf = Vec::with_capacity(n * 2);
            for _ in 0..n {
                let v = value * ((i % period) as f32 / period as f32);
                buf.extend_from_slice(&[v, v]);
                i += 1;
            }
            r.push(&buf).unwrap();
            left -= n;
        }
        r.finalize().unwrap();
    }

    /// The canonical clip project plus a `playback.loops` block (in tick
    /// units: 5880 ticks = 1 frame).
    fn write_clip_project_loops(
        dir: &Path,
        source: &str,
        start_frames: u64,
        length_frames: u64,
        gain: f64,
        loops_json: &str,
    ) {
        std::fs::write(
            dir.join("project.json"),
            format!(
                r#"{{
  "sample_rate": 48000,
  "ticks_per_second": 282240000,
  "ports": {{ "outputs": [ {{ "id": "out-main", "name": "Fake Headphones" }} ] }},
  "sources": [ {{ "id": "src-1", "path": "{source}" }} ],
  "tracks": [
    {{
      "id": "trk-1",
      "channel": {{ "gain": {{ "id": "g-1", "value": {gain} }}, "output": {{ "bus": "bus-master" }} }},
      "clips": [
        {{
          "id": "clip-1",
          "position": {{ "audio": {} }},
          "length": {{ "audio": {} }},
          "content": {{ "type": "audio", "source": "src-1", "offset": 0 }}
        }}
      ]
    }}
  ],
  "playback": {{ "start": {{ "audio": 0 }}, "loops": [ {loops_json} ] }},
  "buses": [
    {{ "id": "bus-master", "name": "Master", "channel": {{ "output": {{ "port": "out-main" }} }} }}
  ]
}}"#,
                // The loop block uses the same frame-based tick mapping
                // helper as the clips, so both stay readable in frames.
                ticks(start_frames),
                ticks(length_frames)
            ),
        )
        .unwrap();
    }

    /// A `playback.loops[]` entry in tick units for
    /// [`write_clip_project_loops`] (5880 ticks = 1 frame).
    fn loop_entry(start_frames: u64, end_frames: u64, count: &str, enabled: bool) -> String {
        format!(
            "{{ \"start\": {{ \"audio\": {} }}, \"end\": {{ \"audio\": {} }}, \"repeat_count\": \"{count}\", \"enabled\": {enabled} }}",
            ticks(start_frames),
            ticks(end_frames)
        )
    }

    #[test]
    fn playback_forever_loop_cycles_the_region_exactly_with_no_drift_or_gap() {
        let dir = std::env::temp_dir().join(format!("carma_loopfill_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        // A 0.125 s region filled by one clip; source is a per-frame ramp so
        // any gap or drift shows as a value mismatch.
        write_pattern_wav(&dir.join("media/tone.wav"), 6000, 6000, 1.0);
        write_clip_project_loops(
            &dir,
            "media/tone.wav",
            0,
            6000,
            1.0,
            &loop_entry(0, 6000, "forever", true),
        );

        let plan = CarmaEngine::plan_playback(&dir.join("project.json"), true).unwrap();
        let mut engine = plan.engine;
        engine.run_playback(plan.lines).unwrap();

        // Let several laps render (>= 1 s) and sample the reported position
        // while playing: it must stay inside the section's range, cycling.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        let mut reported = Vec::new();
        loop {
            let played = engine.sink_frames_played();
            reported.push(engine.session_frames());
            if played >= 48_000 {
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "playback worker stalled at {played}"
            );
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let played = engine.sink_frames_played();
        engine.stop_playback();

        assert!(
            played >= 48_000,
            "sink must receive several laps, got {played}"
        );
        assert!(
            reported.iter().all(|&p| p < 6000),
            "reported position must cycle inside the section: {reported:?}"
        );

        // The sink is the folded content: frame f of the region = source
        // frame f mod 6000, lap after lap; the frame right after the seam is
        // source frame 0 (no gap, no extra silence) and the whole stream
        // matches the pattern with no drift. Re-run the session over a
        // RecordingSink to assert the exact stream.
        let expect = |f: u64| (f % 6000) as f32 / 6000.0;
        let records = Arc::new(Mutex::new(Vec::new()));
        let mut engine = CarmaEngine::with_parts(
            Box::new(FakeAudioSource::new()),
            Box::new(RecordingSink::new(Arc::clone(&records))),
            Box::new(|path| {
                let r = WavRecorder::open(path, SAMPLE_RATE, CHANNELS as u16)?;
                Ok(Box::new(r) as Box<dyn Recorder + Send>)
            }),
        );
        let config = config::FileConfig::open(&dir.join("project.json")).unwrap();
        let sections = playback::resolve_loops(&config).unwrap();
        engine.set_loop_sections(sections.clone());
        let built = playback::build_lines(&config, &dir, Some(&sections)).unwrap();
        engine.run_playback(built.lines).unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while engine.sink_frames_played() < 24_000 {
            assert!(std::time::Instant::now() < deadline, "worker stalled");
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        engine.stop_playback();
        let stream = records.lock().unwrap().clone();
        let frames = stream.len() / CHANNELS;
        assert!(
            frames >= 24_000,
            "must render a full lap plus, got {frames}"
        );
        for f in 0..frames {
            let want = expect(f as u64);
            assert!(
                (stream[f * CHANNELS] - want).abs() < 1e-3
                    && (stream[f * CHANNELS + 1] - want).abs() < 1e-3,
                "sink frame {f}: {} vs {want}",
                stream[f * CHANNELS]
            );
        }
        assert!(
            (expect(6000) - 0.0).abs() < 1e-9,
            "the seam must restart at source frame 0"
        );

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn playback_crossing_clip_stays_continuous_across_the_wrap() {
        let dir = std::env::temp_dir().join(format!("carma_loopx_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        // Region [0, 24000); clip at 23000 for 6000 frames crosses the end:
        // folds [0, 5000) carry source 1000..6000 (the tail), folds
        // [23000, 24000) source 0..1000, everything else silent.
        write_pattern_wav(&dir.join("media/tone.wav"), 6000, 6000, 1.0);
        write_clip_project_loops(
            &dir,
            "media/tone.wav",
            23000,
            6000,
            1.0,
            &loop_entry(0, 24000, "forever", true),
        );

        let records = Arc::new(Mutex::new(Vec::new()));
        let mut engine = CarmaEngine::with_parts(
            Box::new(FakeAudioSource::new()),
            Box::new(RecordingSink::new(Arc::clone(&records))),
            Box::new(|path| {
                let r = WavRecorder::open(path, SAMPLE_RATE, CHANNELS as u16)?;
                Ok(Box::new(r) as Box<dyn Recorder + Send>)
            }),
        );
        let config = config::FileConfig::open(&dir.join("project.json")).unwrap();
        let sections = playback::resolve_loops(&config).unwrap();
        engine.set_loop_sections(sections.clone());
        let built = playback::build_lines(&config, &dir, Some(&sections)).unwrap();
        engine.run_playback(built.lines).unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while engine.sink_frames_played() < 72_000 {
            assert!(std::time::Instant::now() < deadline, "worker stalled");
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        engine.stop_playback();

        let stream = records.lock().unwrap().clone();
        let frames = stream.len() / CHANNELS;
        for f in 0..frames {
            let fm = (f as u64) % 24000;
            let want = if fm < 5000 {
                (fm + 1000) as f32 / 6000.0
            } else if fm >= 23000 {
                (fm - 23000) as f32 / 6000.0
            } else {
                0.0
            };
            assert!(
                (stream[f * CHANNELS] - want).abs() < 1e-3,
                "frame {f}: {} vs {want}",
                stream[f * CHANNELS]
            );
        }
        // The wrap itself is continuous within the clip's source: fold 23999
        // holds source 999 and fold 0 source 1000 (no restart of the clip).
        assert!(
            (stream[23_999 * CHANNELS] - 999.0 / 6000.0).abs() < 1e-3
                && (stream[24_000 * CHANNELS] - 1000.0 / 6000.0).abs() < 1e-3,
            "the clip's source must continue across the wrap"
        );

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn playback_clip_starting_before_a_section_stays_continuous_across_the_wrap() {
        let dir = std::env::temp_dir().join(format!("carma_loopbefore_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        // A section [1000, 6000) forever. The clip starts at 0 (before the
        // section) for 8000 frames, crossing the section end 6000: the wrap is
        // continuous — overhang content source 6000..8000 folds onto the fold
        // positions [1000, 3000), the clip's slice source 3000..6000 plays on
        // [3000, 6000), and source 0..999 renders linearly before the section.
        write_pattern_wav(&dir.join("media/tone.wav"), 8000, 8000, 1.0);
        write_clip_project_loops(
            &dir,
            "media/tone.wav",
            0,
            8000,
            1.0,
            &loop_entry(1000, 6000, "forever", true),
        );

        let records = Arc::new(Mutex::new(Vec::new()));
        let mut engine = CarmaEngine::with_parts(
            Box::new(FakeAudioSource::new()),
            Box::new(RecordingSink::new(Arc::clone(&records))),
            Box::new(|path| {
                let r = WavRecorder::open(path, SAMPLE_RATE, CHANNELS as u16)?;
                Ok(Box::new(r) as Box<dyn Recorder + Send>)
            }),
        );
        let config = config::FileConfig::open(&dir.join("project.json")).unwrap();
        let sections = playback::resolve_loops(&config).unwrap();
        engine.set_loop_sections(sections.clone());
        let built = playback::build_lines(&config, &dir, Some(&sections)).unwrap();
        engine.run_playback(built.lines).unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while engine.sink_frames_played() < 72_000 {
            assert!(std::time::Instant::now() < deadline, "worker stalled");
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        engine.stop_playback();

        let stream = records.lock().unwrap().clone();
        let frames = stream.len() / CHANNELS;
        for f in 0..frames {
            // Walk positions [0, 1000) are the pre-section linear lead-in:
            // the clip plays its own content source f. From the section start
            // the loop folds each walk position into the section.
            let want = if f < 1000 {
                f as f32 / 8000.0
            } else {
                let r = 1000 + (f - 1000) % 5000;
                if r < 3000 {
                    // Fold positions: the overhang tail source 6000..8000.
                    (r + 5000) as f32 / 8000.0
                } else {
                    // Linear slice: the clip's own content source 3000..6000.
                    r as f32 / 8000.0
                }
            };
            assert!(
                (stream[f * CHANNELS] - want).abs() < 1e-3,
                "frame {f}: {} vs {want}",
                stream[f * CHANNELS]
            );
        }
        // The wrap itself continues the clip's source: fold 5999 (source 5999)
        // then the section head fold 1000 is source 6000 (source r + 5000).
        assert!(
            (stream[5999 * CHANNELS] - 5999.0 / 8000.0).abs() < 1e-3
                && (stream[6000 * CHANNELS] - (1000 + 5000) as f32 / 8000.0).abs() < 1e-3,
            "the clip's source must continue across the wrap: 5999={} (want {}), 6000={} (want {})",
            stream[5999 * CHANNELS],
            5999.0 / 8000.0,
            stream[6000 * CHANNELS],
            (1000 + 5000) as f32 / 8000.0
        );

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn playback_integer_repeat_count_continues_linearly_after_the_section() {
        let dir = std::env::temp_dir().join(format!("carma_loopn_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        // Region [0, 2400) for 3 total passes = 7200 frames, then linear.
        write_constant_wav(&dir.join("media/tone.wav"), 2400, 0.25);
        write_clip_project_loops(
            &dir,
            "media/tone.wav",
            0,
            2400,
            1.0,
            &loop_entry(0, 2400, "3", true),
        );

        let plan = CarmaEngine::plan_playback(&dir.join("project.json"), true).unwrap();
        let mut engine = plan.engine;
        engine.run_playback(plan.lines).unwrap();

        // After the 3 passes the reported position stops cycling and grows
        // past the section end: wall time ~0.15 s, so 2 s is plenty.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        let mut saw_cycling = false;
        loop {
            let p = engine.session_frames();
            if p > 7200 {
                break;
            }
            if p > 100 && p < 2400 {
                saw_cycling = true;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "position never left the section, last {p}"
            );
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(
            saw_cycling,
            "must have cycled inside the section before leaving"
        );
        engine.stop_playback();

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn playback_two_sections_in_document_order_continue_linearly_after() {
        let dir = std::env::temp_dir().join(format!("carma_loopsecs_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        // Section A [0, 1200) for 2 passes then B [1200, 2400) for 3 passes:
        // 4 sections' worth = 4800 frames of looping, then the walk is linear.
        write_constant_wav(&dir.join("media/tone.wav"), 1200, 0.25);
        write_clip_project_loops(
            &dir,
            "media/tone.wav",
            0,
            1200,
            1.0,
            &format!(
                "{}, {}",
                loop_entry(0, 1200, "2", true),
                loop_entry(1200, 2400, "3", true)
            ),
        );

        let plan = CarmaEngine::plan_playback(&dir.join("project.json"), true).unwrap();
        let mut engine = plan.engine;
        engine.run_playback(plan.lines).unwrap();

        // 2*1200 + 3*1200 = 6000 frames of looping (~0.125 s); after that the
        // reported position grows linearly past 6000.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        loop {
            if engine.session_frames() > 6000 {
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "sections never finished",
            );
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        engine.stop_playback();

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_take_ignores_loop_regions_and_renders_clips_linearly() {
        let dir = std::env::temp_dir().join(format!("carma_looptake_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        write_pattern_wav(&dir.join("media/tone.wav"), 6000, 6000, 1.0);
        std::fs::write(
            dir.join("project.json"),
            format!(
                r#"{{
  "sample_rate": 48000,
  "ticks_per_second": 282240000,
  "ports": {{
    "inputs": [ {{ "id": "in-mono", "name": "Fake Input 1", "hardware_channels": [2] }} ],
    "outputs": [ {{ "id": "out-main", "name": "Fake Headphones", "hardware_channels": [2] }} ]
  }},
  "sources": [ {{ "id": "src-1", "path": "media/tone.wav" }} ],
  "tracks": [
    {{
      "id": "trk-1",
      "channel": {{ "gain": {{ "value": 1.0 }}, "output": {{ "bus": "bus-master" }} }},
      "clips": [
        {{
          "id": "clip-1",
          "position": {{ "audio": {} }},
          "length": {{ "audio": {} }},
          "content": {{ "type": "audio", "source": "src-1", "offset": 0 }}
        }}
      ]
    }}
  ],
  "playback": {{ "start": {{ "audio": 0 }}, "loops": [ {} ] }},
  "buses": [
    {{ "id": "bus-master", "name": "Master", "channel": {{ "output": {{ "port": "out-main" }} }} }}
  ]
}}"#,
                ticks(48_000),
                ticks(60_000),
                loop_entry(0, 2400, "forever", true)
            ),
        )
        .unwrap();

        // A 2.5 s take: the clip at 1 s must play at its absolute position
        // (60 s long source, looped region be damned) — the sink stays silent
        // for the first second and holds the clip after.
        let records = Arc::new(Mutex::new(Vec::new()));
        let mut engine = CarmaEngine::with_parts(
            Box::new(BurstSource::new(2 * 48_000 + 20_000)),
            Box::new(RecordingSink::new(Arc::clone(&records))),
            Box::new(|path| {
                let r = WavRecorder::open(path, SAMPLE_RATE, CHANNELS as u16)?;
                Ok(Box::new(r) as Box<dyn Recorder + Send>)
            }),
        );
        let path = std::env::temp_dir().join(format!("carma_looptake_{}.wav", std::process::id()));
        engine.start(&path).unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while engine.status().written_frames < 100_000 {
            assert!(std::time::Instant::now() < deadline, "take worker stalled");
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        engine.stop().unwrap();

        let stream = records.lock().unwrap().clone();
        let frames = stream.len() / CHANNELS;
        for f in 0..((48_000 + 1000) as usize).min(frames) {
            let want = if f < 48_000 {
                0.0
            } else {
                let fm = (f - 48_000) as u64;
                fm as f32 / 6000.0
            };
            assert!(
                (stream[f * CHANNELS] - want).abs() < 1e-3,
                "take frame {f}: {} vs {want}",
                stream[f * CHANNELS]
            );
        }

        std::fs::remove_file(&path).ok();
        std::fs::remove_dir_all(&dir).ok();
    }
}
