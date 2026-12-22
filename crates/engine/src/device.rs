//! Engine construction and device discovery.
//!
//! Builders for [`CarmaEngine`] (a fake source, a PipeWire device, or
//! arbitrary injected parts for tests) and the input/output device surface
//! enumeration used by `carma devices`.

use std::path::Path;
use std::sync::{Arc, Mutex};

use audio_io::{
    fake_devices, Device, FakeAudioSource, FakeOutputSink, PipeWireAudioSource, PipeWireOutputSink,
};
use interfaces::{
    AudioSource, EngineError, OutputSink, Recorder, RecorderError, CHANNELS, SAMPLE_RATE,
};
use recorder::WavRecorder;
use serde_json::{json, Value};

use crate::{CarmaEngine, RecorderFactory};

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
    /// print: `[{name, key, direction, kind, hardware_channels}]` with no
    /// routing id; monitor entries also carry `monitor_of` (the sink key).
    /// The friendly description is used as `name`.
    pub fn devices_json() -> Result<Vec<Value>, EngineError> {
        let list = Self::list_devices()?;
        Ok(list
            .into_iter()
            .map(|d| {
                let mut value = json!({
                    "name": d.description,
                    "key": d.key,
                    "direction": match d.direction {
                        audio_io::Direction::Input => "input",
                        audio_io::Direction::Output => "output",
                    },
                    "kind": match d.kind {
                        audio_io::DeviceKind::Hardware => "hardware",
                        audio_io::DeviceKind::Monitor => "monitor",
                    },
                    "hardware_channels": d.hardware_channels,
                });
                if let Some(sink) = d.monitor_of {
                    value["monitor_of"] = Value::from(sink);
                }
                value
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

    /// The default recorder factory: a real WAV file at the target path.
    pub(crate) fn default_recorder(path: &Path) -> Result<Box<dyn Recorder + Send>, RecorderError> {
        let r = WavRecorder::open(path, SAMPLE_RATE, CHANNELS as u16)?;
        Ok(Box::new(r) as Box<dyn Recorder + Send>)
    }

    /// Builds a capture engine for a project take: a real PipeWire capture
    /// source on `input` and, when `output` is given, a real PipeWire output
    /// sink (the metronome monitor) — otherwise a silent fake sink.
    pub fn for_ports(input: Device, output: Option<Device>) -> Result<Self, EngineError> {
        Self::for_ports_with_channels(input, &[], output)
    }

    /// Builds a capture engine for a project take, mapping the configured
    /// 1-based `hardware_channels` from the resolved catalog binding on the
    /// capture stream.
    pub fn for_ports_with_channels(
        input: Device,
        hardware_channels: &[u32],
        output: Option<Device>,
    ) -> Result<Self, EngineError> {
        let source = Box::new(
            PipeWireAudioSource::new_with_channels(&input, hardware_channels)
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

    /// Builds a fake capture engine whose source taps the selected output
    /// device's fake sink stream (a monitor input) and whose sink writes the
    /// rendered take bed to the same per-plan surface. When both name the same
    /// output device the monitor reads exactly the frames the sink rendered;
    /// when they differ the monitor reads silence (nothing plays to its sink).
    pub fn fake_monitor_record(
        monitor: &audio_io::Device,
        output: Option<&audio_io::Device>,
    ) -> Self {
        let surface = Arc::new(audio_io::FakeSurface::new());
        let source: Box<dyn AudioSource + Send> = Box::new(surface.monitor_source_for(monitor));
        let sink: Box<dyn OutputSink + Send> = match output {
            Some(device) => Box::new(surface.output_sink_for(device)),
            None => Box::new(FakeOutputSink::new()),
        };
        let mut engine = Self::with_source_sink(source, sink);
        engine.fake_monitor = true;
        engine.fake_surface = Some(surface);
        engine
    }

    /// Builds a playback-only engine over the given sink (the standalone
    /// metronome never opens a capture source or a recorder): a silent fake
    /// source is parked in place and unused.
    pub(crate) fn with_sink(sink: Box<dyn OutputSink + Send>) -> Self {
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

    pub(crate) fn with_parts(
        source: Box<dyn AudioSource + Send>,
        sink: Box<dyn OutputSink + Send>,
        recorder_factory: RecorderFactory,
    ) -> Self {
        Self {
            source: Arc::new(Mutex::new(source)),
            clock: Arc::new(Mutex::new(clock::FrameClock::default())),
            recorder: Arc::new(Mutex::new(None)),
            recorder_factory,
            playback: Arc::new(Mutex::new(Vec::new())),
            sink: Arc::new(Mutex::new(sink)),
            write_error: Arc::new(Mutex::new(None)),
            stop: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            frames: Arc::new(std::sync::atomic::AtomicU64::new(0)),
            recording: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            playing: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            paused: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            handle: None,
            loop_sections: Arc::new(Mutex::new(Vec::new())),
            playback_start: 0,
            playback_base: Arc::new(std::sync::atomic::AtomicU64::new(0)),
            playback_rendered: Arc::new(std::sync::atomic::AtomicU64::new(0)),
            metronome_line: None,
            recording_offset: 0,
            capture_started: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            out_path: None,
            plan_source: None,
            wired_output_port: None,
            fake: false,
            fake_monitor: false,
            fake_surface: None,
            midi_link: None,
            playback_live: None,
            notes_only: false,
            midi_take_target: None,
            audio_take_target: None,
            midi_take: None,
        }
    }
}
