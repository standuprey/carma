//! A paced, deterministic capture source: a 1 kHz sine, stereo, float32.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::{Device, DeviceKind, Direction};
use interfaces::{AudioSource, OutputSink, CHANNELS, SAMPLE_RATE};

/// A small, deterministic device surface for `carma devices` / `carma create`
/// when driven by the `CARMA_DEVICES=fake` test hook: three inputs (one monitor)
/// and two outputs with stable names, directions and channel indices, so command-boundary
/// scenarios assert the JSON shape without a PipeWire daemon.
pub fn fake_devices() -> Vec<Device> {
    vec![
        Device {
            id: 1,
            name: "fake-input-1".into(),
            key: "fake-input-1".into(),
            description: "Fake Input 1".into(),
            direction: Direction::Input,
            kind: DeviceKind::Hardware,
            hardware_channels: vec![2],
            monitor_of: None,
        },
        Device {
            id: 2,
            name: "fake-input-2".into(),
            key: "fake-input-2".into(),
            description: "Fake Input 2".into(),
            direction: Direction::Input,
            kind: DeviceKind::Hardware,
            hardware_channels: vec![1, 2],
            monitor_of: None,
        },
        Device {
            id: 5,
            name: "fake-monitor".into(),
            key: "fake-monitor".into(),
            description: "system: Fake Speakers (monitor)".into(),
            direction: Direction::Input,
            kind: DeviceKind::Monitor,
            hardware_channels: vec![1, 2],
            monitor_of: Some("fake-speakers".into()),
        },
        Device {
            id: 3,
            name: "fake-headphones".into(),
            key: "fake-headphones".into(),
            description: "Fake Headphones".into(),
            direction: Direction::Output,
            kind: DeviceKind::Hardware,
            hardware_channels: vec![1, 2],
            monitor_of: None,
        },
        // A second output stands in for an alternate monitor/interface pair,
        // so a live route change resolves to a *distinct* fake device and the
        // sink swap is observable end-to-end in fake mode.
        Device {
            id: 4,
            name: "fake-speakers".into(),
            key: "fake-speakers".into(),
            description: "Fake Speakers".into(),
            direction: Direction::Output,
            kind: DeviceKind::Hardware,
            hardware_channels: vec![1, 2],
            monitor_of: None,
        },
    ]
}

const HZ: f64 = 1000.0;

/// Timeline of interleaved stereo frames played to one fake output device.
/// Sinks append each rendered block; a monitor source of that device reads the
/// same timeline by frame index, silence where nothing was played.
#[derive(Debug, Default)]
struct FakeSinkStream {
    /// Absolute frame index of the first retained frame in `samples`.
    base_frame: u64,
    samples: Vec<f32>,
    /// Next absolute frame each registered monitor reader will consume.
    readers: Vec<u64>,
}

impl FakeSinkStream {
    fn push_at(&mut self, frame: u64, buf: &[f32]) {
        if frame < self.base_frame {
            let skip = ((self.base_frame - frame) as usize).saturating_mul(CHANNELS);
            if skip >= buf.len() {
                return;
            }
            self.push_at(self.base_frame, &buf[skip..]);
            return;
        }
        let end_frame = self.base_frame + (self.samples.len() / CHANNELS) as u64;
        if frame > end_frame {
            let gap = ((frame - end_frame) as usize).saturating_mul(CHANNELS);
            self.samples.resize(self.samples.len() + gap, 0.0);
        }
        self.samples.extend_from_slice(buf);
    }

    fn add_reader(&mut self) -> usize {
        self.readers.push(self.base_frame);
        self.readers.len() - 1
    }

    /// Fills `out` with the frames starting at `frame`, padding silence past
    /// the written end of the timeline, and prunes frames every reader has
    /// already consumed so a long fake take does not grow without bound.
    fn read_at(&mut self, reader: usize, frame: u64, out: &mut [f32]) -> usize {
        let frames = out.len() / CHANNELS;
        let base = self.base_frame;
        for f in 0..frames {
            let src_frame = frame + f as u64;
            let dst = f * CHANNELS;
            if src_frame >= base {
                let src = ((src_frame - base) as usize) * CHANNELS;
                if src + CHANNELS <= self.samples.len() {
                    out[dst] = self.samples[src];
                    out[dst + 1] = self.samples[src + 1];
                } else {
                    out[dst] = 0.0;
                    out[dst + 1] = 0.0;
                }
            } else {
                out[dst] = 0.0;
                out[dst + 1] = 0.0;
            }
        }
        let next = frame.wrapping_add(frames as u64);
        if let Some(cursor) = self.readers.get_mut(reader) {
            *cursor = next;
        }
        self.prune();
        frames
    }

    fn prune(&mut self) {
        let Some(&min) = self.readers.iter().min() else {
            return;
        };
        let retained_frames = (self.samples.len() / CHANNELS) as u64;
        let end_frame = self.base_frame + retained_frames;
        let drop_to = min.min(end_frame);
        let drop_frames = drop_to.saturating_sub(self.base_frame) as usize;
        if drop_frames > 0 {
            self.samples.drain(..drop_frames * CHANNELS);
            self.base_frame += drop_frames as u64;
        }
        // Readers past the written end have consumed only silence; retire that
        // unwritten region too so later playback lands at the readers' cursor
        // instead of behind a zero-filled gap accumulated from frame 0.
        if min > end_frame {
            self.samples.clear();
            self.base_frame = min;
        }
    }
}

/// A per-plan fake device surface: output sinks and monitor sources share one
/// stream per output device description (`Fake Speakers`, `Fake Headphones`),
/// so a monitor of Fake Speakers captures exactly what was rendered to it.
#[derive(Debug, Default)]
pub struct FakeSurface {
    streams: Mutex<HashMap<String, Arc<Mutex<FakeSinkStream>>>>,
}

impl FakeSurface {
    pub fn new() -> Self {
        Self::default()
    }

    fn stream(&self, device: &str) -> Arc<Mutex<FakeSinkStream>> {
        self.streams
            .lock()
            .unwrap()
            .entry(device.to_string())
            .or_insert_with(|| Arc::new(Mutex::new(FakeSinkStream::default())))
            .clone()
    }

    /// A fake output sink writing the rendered stream for `device`, keyed by
    /// the device's stable `key`.
    pub fn output_sink_for(&self, device: &Device) -> FakeOutputSink {
        self.output_sink_for_at(device, 0)
    }

    /// A fake output sink that starts writing `device`'s timeline at absolute
    /// frame `start_frame`, padding silence for any gap so a live sink swap
    /// back onto a monitored device keeps the monitor's frame alignment.
    pub fn output_sink_for_at(&self, device: &Device, start_frame: u64) -> FakeOutputSink {
        FakeOutputSink {
            channels: CHANNELS,
            recorded: Vec::new(),
            frames: 0,
            stream: Some(self.stream(&device.key)),
            stream_offset: start_frame,
        }
    }

    /// A fake monitor capture source tapping the sink named by the monitor's
    /// `monitor_of` relation (its sink device key).
    pub fn monitor_source_for(&self, monitor: &Device) -> FakeAudioSource {
        let sink = monitor.monitor_of.clone().unwrap_or_default();
        let stream = self.stream(&sink);
        let reader = stream.lock().unwrap().add_reader();
        FakeAudioSource {
            channels: CHANNELS,
            phase: 0.0,
            started: Instant::now(),
            emitted: 0,
            mono: false,
            monitor: Some((stream, reader)),
        }
    }

    /// Snapshot of the raw interleaved frames rendered to `device_key` so far.
    pub fn played_samples(&self, device_key: &str) -> Vec<f32> {
        self.stream(device_key).lock().unwrap().samples.clone()
    }
}

/// The fake capture port. It paces its output to wall clock so the pipeline
/// observes realistic timing (≈`SAMPLE_RATE` frames/second) instead of
/// draining as fast as the CPU allows, which is what makes the recorded
/// duration sample-accurate.
#[derive(Debug)]
pub struct FakeAudioSource {
    channels: usize,
    phase: f64,
    started: Instant,
    emitted: u64,
    /// When true, the mono signal is laid on the left channel with the right
    /// channel silent, standing in for a one-channel hardware input port.
    mono: bool,
    /// When set, the source taps this fake sink stream (a monitor capture)
    /// through its registered reader slot instead of synthesizing the 1 kHz
    /// sine.
    monitor: Option<(Arc<Mutex<FakeSinkStream>>, usize)>,
}

impl Default for FakeAudioSource {
    fn default() -> Self {
        Self::new()
    }
}

impl FakeAudioSource {
    pub fn new() -> Self {
        Self {
            channels: CHANNELS,
            phase: 0.0,
            started: Instant::now(),
            emitted: 0,
            mono: false,
            monitor: None,
        }
    }

    /// The mono stand-in for a single-channel input port: the shared sine goes
    /// to the left channel and the right stays silent, matching the confirmed
    /// ``mono maps to L, R silent'' behaviour.
    pub fn mono() -> Self {
        Self {
            mono: true,
            ..Self::new()
        }
    }
}

impl AudioSource for FakeAudioSource {
    fn sample_rate(&self) -> u32 {
        SAMPLE_RATE
    }

    fn channels(&self) -> usize {
        self.channels
    }

    fn read(&mut self, out: &mut [f32]) -> usize {
        if let Some((stream, reader)) = &self.monitor {
            let frames = out.len() / self.channels;
            let n = stream.lock().unwrap().read_at(*reader, self.emitted, out);
            self.emitted += n as u64;
            return n.min(frames);
        }
        let max = out.len() / self.channels;
        let elapsed = self.started.elapsed();
        let target = (elapsed.as_secs_f64() * SAMPLE_RATE as f64) as u64;
        let available = (target as i64 - self.emitted as i64).clamp(0, max as i64) as usize;
        if available == 0 {
            // No frames due against the wall clock yet; pause to avoid a busy
            // loop and let the caller retry.
            std::thread::sleep(Duration::from_millis(1));
            return 0;
        }
        let omega = 2.0 * std::f64::consts::PI * HZ / SAMPLE_RATE as f64;
        for i in 0..available {
            let s = (self.phase).sin() as f32;
            out[i * self.channels] = s;
            out[i * self.channels + 1] = if self.mono { 0.0 } else { s };
            self.phase += omega;
            self.emitted += 1;
        }
        available
    }
}

/// A deterministic playback sink for tests: accepts interleaved f32 blocks and
/// records exactly what it was asked to play, alongside a running frame count.
/// This is the stand-in output sink for the engine pipeline.
#[derive(Debug)]
pub struct FakeOutputSink {
    channels: usize,
    recorded: Vec<Vec<f32>>,
    frames: u64,
    /// Shared fake sink stream when the sink belongs to a [`FakeSurface`].
    stream: Option<Arc<Mutex<FakeSinkStream>>>,
    /// Absolute timeline frame this sink's first played block lands on.
    stream_offset: u64,
}

impl Default for FakeOutputSink {
    fn default() -> Self {
        Self::new()
    }
}

impl FakeOutputSink {
    pub fn new() -> Self {
        Self {
            channels: CHANNELS,
            recorded: Vec::new(),
            frames: 0,
            stream: None,
            stream_offset: 0,
        }
    }

    /// Every block handed to [`FakeOutputSink::play`], in order.
    pub fn recorded(&self) -> &[Vec<f32>] {
        &self.recorded
    }
}

impl OutputSink for FakeOutputSink {
    fn sample_rate(&self) -> u32 {
        SAMPLE_RATE
    }

    fn channels(&self) -> usize {
        self.channels
    }

    fn play(&mut self, buf: &[f32]) -> usize {
        let frames = buf.len() / self.channels;
        if let Some(stream) = &self.stream {
            stream
                .lock()
                .unwrap()
                .push_at(self.stream_offset + self.frames, buf);
        }
        self.recorded.push(buf.to_vec());
        self.frames = self.frames.wrapping_add(frames as u64);
        if let Ok(path) = std::env::var("CARMA_SINK_FILE") {
            use std::io::Write;
            if let Ok(mut f) = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(&path)
            {
                let bytes: Vec<u8> = buf.iter().flat_map(|s| s.to_le_bytes()).collect();
                let _ = f.write_all(&bytes);
            }
        }
        frames
    }

    fn frames_played(&self) -> u64 {
        self.frames
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fake_surface_includes_speakers_monitor_between_inputs_and_outputs() {
        let devices = fake_devices();
        let names: Vec<&str> = devices.iter().map(|d| d.description.as_str()).collect();
        assert_eq!(
            names,
            vec![
                "Fake Input 1",
                "Fake Input 2",
                "system: Fake Speakers (monitor)",
                "Fake Headphones",
                "Fake Speakers",
            ]
        );
        let monitor = &devices[2];
        assert_eq!(monitor.direction, Direction::Input);
        assert_eq!(monitor.kind, DeviceKind::Monitor);
        assert_eq!(monitor.hardware_channels, vec![1, 2]);
        for device in devices
            .iter()
            .filter(|d| d.description != "system: Fake Speakers (monitor)")
        {
            assert_eq!(device.kind, DeviceKind::Hardware);
        }
    }

    #[test]
    fn records_every_block_it_plays() {
        let mut sink = FakeOutputSink::new();
        assert_eq!(sink.sample_rate(), 48_000);
        assert_eq!(sink.channels(), 2);
        let block = vec![0.5f32; 4 * 2];
        let n = sink.play(&block);
        assert_eq!(n, 4);
        assert_eq!(sink.frames_played(), 4);
        let block2 = vec![0.0f32; 2];
        sink.play(&block2);
        assert_eq!(sink.frames_played(), 5);
        assert_eq!(sink.recorded(), &[block, block2]);
    }

    #[test]
    fn mono_puts_signal_on_left_and_silence_on_right() {
        let mut s = FakeAudioSource::mono();
        // Backdate the clock so frames are due immediately, keeping the test
        // deterministic instead of racing the wall clock.
        s.started = Instant::now() - Duration::from_millis(40);
        let mut buf = [0.0f32; 7 * 2];
        let written = s.read(&mut buf);
        assert!(written > 0);
        let mut left_has_signal = false;
        for i in 0..written {
            if buf[i * 2] != 0.0 {
                left_has_signal = true;
            }
            assert_eq!(buf[i * 2 + 1], 0.0, "right channel must be silent");
        }
        assert!(left_has_signal, "left channel must carry the sine");
    }

    #[test]
    fn reports_stereo_48k() {
        let s = FakeAudioSource::new();
        assert_eq!(s.sample_rate(), 48_000);
        assert_eq!(s.channels(), 2);
    }

    #[test]
    fn emits_interleaved_scaled_wave_after_pacing() {
        let mut s = FakeAudioSource::new();
        // Backdate the clock so a block is due immediately.
        s.started = Instant::now() - Duration::from_millis(40);
        let mut buf = [0.0f32; 7 * 2];
        let written = s.read(&mut buf);
        assert!(written > 0);
        assert!(written <= 7);
        let (head, _rest) = buf.split_at(written * s.channels());
        assert!(!head.iter().all(|x| *x == 0.0), "source must not be silent");
        assert!(
            head.iter().all(|x| x.abs() <= 1.0),
            "samples must be within [-1.0, 1.0]"
        );
        // A mono sine is duplicated across the stereo pair.
        for i in 0..written {
            assert_eq!(head[i * 2], head[i * 2 + 1]);
        }
    }

    #[test]
    fn fake_devices_publish_sink_keys_and_monitor_links() {
        let devices = fake_devices();
        assert_eq!(devices.len(), 5);
        let monitor = devices
            .iter()
            .find(|d| d.kind == DeviceKind::Monitor)
            .unwrap();
        assert_eq!(monitor.monitor_of.as_deref(), Some("fake-speakers"));
        for device in devices.iter().filter(|d| d.kind == DeviceKind::Hardware) {
            assert_eq!(device.monitor_of, None, "{} has no sink link", device.key);
        }
    }

    #[test]
    fn fake_surface_advances_past_silence_before_playback() {
        let devices = fake_devices();
        let monitor = devices
            .iter()
            .find(|d| d.kind == DeviceKind::Monitor)
            .unwrap();
        let speakers = devices
            .iter()
            .find(|d| d.description == "Fake Speakers")
            .unwrap();
        let surface = FakeSurface::new();
        let mut tap = surface.monitor_source_for(monitor);
        let mut silence = vec![1.0f32; 1_000 * 2];
        assert_eq!(tap.read(&mut silence), 1_000);
        assert!(silence.iter().all(|&s| s == 0.0));

        let mut sink = surface.output_sink_for_at(speakers, 1_000);
        let block = vec![0.25f32; 4 * 2];
        sink.play(&block);
        assert_eq!(
            surface.played_samples("fake-speakers").len(),
            block.len(),
            "silence before playback must not be retained as a padded gap"
        );

        let mut got = vec![0.0f32; 4 * 2];
        assert_eq!(tap.read(&mut got), 4);
        assert_eq!(got, block);
    }

    #[test]
    fn fake_surface_monitor_reads_the_speakers_stream_and_silence_elsewhere() {
        let devices = fake_devices();
        let monitor = devices
            .iter()
            .find(|d| d.kind == DeviceKind::Monitor)
            .unwrap();
        let speakers = devices
            .iter()
            .find(|d| d.description == "Fake Speakers")
            .unwrap();
        let headphones = devices
            .iter()
            .find(|d| d.description == "Fake Headphones")
            .unwrap();
        let surface = FakeSurface::new();
        let mut sink = surface.output_sink_for(speakers);
        let block = vec![0.125f32; 4 * 2];
        sink.play(&block);
        // A different output device has its own stream.
        surface.output_sink_for(headphones).play(&[0.75f32; 2 * 2]);

        assert_eq!(surface.played_samples("fake-speakers"), block);

        let mut tap = surface.monitor_source_for(monitor);
        let mut got = vec![0.0f32; 4 * 2];
        assert_eq!(tap.read(&mut got), 4);
        assert_eq!(got, block);
        let mut after = vec![1.0f32; 3 * 2];
        assert_eq!(tap.read(&mut after), 3);
        assert!(
            after.iter().all(|&s| s == 0.0),
            "past the stream is silence"
        );
        assert!(
            surface.played_samples("fake-speakers").is_empty(),
            "consumed frames are pruned"
        );
    }
}
