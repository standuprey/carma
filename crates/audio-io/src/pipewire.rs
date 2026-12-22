//! The real capture backend: a PipeWire streaming source and registry-based
//! device enumeration, both behind the `interfaces::AudioSource` trait and the
//! small `Device` value type.
//!
//! The client keeps ONE long-lived session per process: a dedicated worker
//! thread owns the main loop, context and core for the whole life of the
//! process. A registry listener maintains a cached device snapshot as nodes
//! appear and disappear (queries read that plain-data snapshot — no PipeWire
//! object ever crosses threads), and capture/playback streams are created and
//! driven on that same worker loop in response to commands posted by callers.
//! Building the connection once instead of per call is what makes later live
//! hot-swap work possible: the session already sees every node add/remove and
//! can later rebind an in-flight stream to a re-plugged device.
//!
//! A capture source is push-based at the PipeWire boundary (callbacks deliver
//! buffers on a real-time thread), but the `AudioSource` trait is pull-based
//! (`read(&mut [f32])`). We bridge the two with a bounded FIFO: the PipeWire
//! process callback appends interleaved f32 samples, and `read` drains them.
//! A periodic timer on the session loop also drains caller-posted stream
//! commands (open/disconnect) and observes the shutdown flag.

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::{mpsc, Arc, Mutex, OnceLock};
use std::time::Duration;

use interfaces::{AudioSource, OutputSink, CHANNELS, QUANTUM, SAMPLE_RATE};

use pipewire as pw;

/// Power-of-two sample capacity of the lock-free SPSC audio ring buffer
/// (`131_072` samples ≈ 1.36 s of stereo audio at 48 kHz).
const RING_CAPACITY: usize = 131_072;

/// Lock-free, allocation-free, `#![forbid(unsafe_code)]` SPSC ring buffer of
/// `f32` samples (stored via `to_bits`/`from_bits` in `AtomicU32`), bridging
/// PipeWire's real-time `RT_PROCESS` callback and non-RT `AudioSource` /
/// `OutputSink` threads without ever locking a `Mutex` or allocating/dropping
/// heap memory on the real-time thread.
struct SampleRing {
    buf: Box<[AtomicU32]>,
    mask: usize,
    write_pos: AtomicUsize,
    read_pos: AtomicUsize,
}

impl SampleRing {
    fn new(capacity: usize) -> Self {
        assert!(capacity.is_power_of_two() && capacity > 0);
        let buf: Vec<AtomicU32> = (0..capacity).map(|_| AtomicU32::new(0)).collect();
        Self {
            buf: buf.into_boxed_slice(),
            mask: capacity - 1,
            write_pos: AtomicUsize::new(0),
            read_pos: AtomicUsize::new(0),
        }
    }

    fn capacity(&self) -> usize {
        self.buf.len()
    }

    /// All-or-nothing SPSC push: writes every sample in `samples` or returns
    /// `false` if fewer than `samples.len()` slots are free.
    fn push_all(&self, samples: &[f32]) -> bool {
        let w = self.write_pos.load(Ordering::Relaxed);
        let r = self.read_pos.load(Ordering::Acquire);
        let free = self.capacity().wrapping_sub(w.wrapping_sub(r));
        if free < samples.len() {
            return false;
        }
        for (i, &s) in samples.iter().enumerate() {
            self.buf[w.wrapping_add(i) & self.mask].store(s.to_bits(), Ordering::Relaxed);
        }
        self.write_pos
            .store(w.wrapping_add(samples.len()), Ordering::Release);
        true
    }

    /// Pushes one stereo frame `[l, r]` if space is available; drops on
    /// overflow rather than blocking the RT callback.
    fn push_stereo_frame(&self, l: f32, r: f32) -> bool {
        let w = self.write_pos.load(Ordering::Relaxed);
        let rd = self.read_pos.load(Ordering::Acquire);
        let free = self.capacity().wrapping_sub(w.wrapping_sub(rd));
        if free < CHANNELS {
            return false;
        }
        self.buf[w & self.mask].store(l.to_bits(), Ordering::Relaxed);
        self.buf[w.wrapping_add(1) & self.mask].store(r.to_bits(), Ordering::Relaxed);
        self.write_pos
            .store(w.wrapping_add(CHANNELS), Ordering::Release);
        true
    }

    /// Pops up to `max_frames` whole `channels`-wide frames into `out`,
    /// returning the number of frames popped.
    fn pop_frames(&self, out: &mut [f32], channels: usize) -> usize {
        let r = self.read_pos.load(Ordering::Relaxed);
        let w = self.write_pos.load(Ordering::Acquire);
        let avail_frames = w.wrapping_sub(r) / channels;
        let frames = avail_frames.min(out.len() / channels);
        let samples = frames * channels;
        for (i, slot) in out[..samples].iter_mut().enumerate() {
            *slot = f32::from_bits(self.buf[r.wrapping_add(i) & self.mask].load(Ordering::Relaxed));
        }
        if samples > 0 {
            self.read_pos
                .store(r.wrapping_add(samples), Ordering::Release);
        }
        frames
    }

    /// Pops up to `max_samples` directly into a caller callback `(index, sample)`
    /// without allocating, returning the number of samples popped.
    fn pop_into(&self, max_samples: usize, mut f: impl FnMut(usize, f32)) -> usize {
        let r = self.read_pos.load(Ordering::Relaxed);
        let w = self.write_pos.load(Ordering::Acquire);
        let take = w.wrapping_sub(r).min(max_samples);
        for i in 0..take {
            let s = f32::from_bits(self.buf[r.wrapping_add(i) & self.mask].load(Ordering::Relaxed));
            f(i, s);
        }
        if take > 0 {
            self.read_pos.store(r.wrapping_add(take), Ordering::Release);
        }
        take
    }
}

/// Maps 1-based hardware channel indices configured on a project input port
/// (e.g. `[2]` for Scarlett Solo Guitar, `[1, 2]` for stereo) onto Carma's
/// internal stereo `[L, R]` transport. A single hardware channel lands on `L`
/// with `R` silent, matching [`crate::FakeAudioSource::mono`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct CaptureChannelMap {
    stream_channels: usize,
    left_idx: usize,
    right_idx: Option<usize>,
}

impl CaptureChannelMap {
    fn from_hardware_channels(channels: &[u32]) -> Self {
        match channels {
            [] => Self {
                stream_channels: CHANNELS,
                left_idx: 0,
                right_idx: Some(1),
            },
            [ch] => {
                let idx = ch.saturating_sub(1) as usize;
                Self {
                    stream_channels: (idx + 1).max(CHANNELS),
                    left_idx: idx,
                    right_idx: None,
                }
            }
            [l, r, ..] => {
                let li = l.saturating_sub(1) as usize;
                let ri = r.saturating_sub(1) as usize;
                Self {
                    stream_channels: (li.max(ri) + 1).max(CHANNELS),
                    left_idx: li,
                    right_idx: Some(ri),
                }
            }
        }
    }

    /// Extracts one stereo `[L, R]` frame from little-endian F32LE `bytes`
    /// starting at byte offset `base`, bounds-checked so truncated buffers
    /// yield silence instead of panicking.
    fn map_bytes(&self, bytes: &[u8], base: usize) -> (f32, f32) {
        let read_ch = |idx: usize| -> f32 {
            let start = base + idx * std::mem::size_of::<f32>();
            let end = start + std::mem::size_of::<f32>();
            bytes
                .get(start..end)
                .and_then(|s| s.try_into().ok())
                .map(f32::from_le_bytes)
                .unwrap_or(0.0)
        };
        let l = read_ch(self.left_idx);
        let r = self.right_idx.map(read_ch).unwrap_or(0.0);
        (l, r)
    }
}

/// Which way audio flows through a device node: a capture source or playback
/// sink.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    Input,
    Output,
}

/// Whether an enumerated node is ordinary hardware or an output sink's monitor
/// source (which captures everything routed to that sink).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeviceKind {
    Hardware,
    Monitor,
}

/// Classifies a PipeWire node's direction and kind and derives its display
/// description. Sink monitor sources keep [`Direction::Input`] (they are
/// capture ports) but get [`DeviceKind::Monitor`] and the
/// `system: <sink> (monitor)` name, taking the sink from the
/// `Monitor of <sink>` description when present or the `.monitor` node-name
/// suffix otherwise. Ordinary sources and sinks keep their description.
fn classify_node(
    media_class: &str,
    name: &str,
    description: &str,
) -> (Direction, DeviceKind, String) {
    let direction = match media_class {
        "Audio/Sink" => Direction::Output,
        _ => Direction::Input,
    };
    let is_monitor = direction == Direction::Input
        && (name.ends_with(".monitor") || description.starts_with("Monitor of "));
    if !is_monitor {
        return (direction, DeviceKind::Hardware, description.to_string());
    }
    let sink = description
        .strip_prefix("Monitor of ")
        .filter(|s| !s.is_empty())
        .or_else(|| name.strip_suffix(".monitor").filter(|s| !s.is_empty()))
        .unwrap_or(description);
    (
        Direction::Input,
        DeviceKind::Monitor,
        format!("system: {sink} (monitor)"),
    )
}

/// An enumerated device node on the PipeWire graph.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Device {
    /// Registry object id of the node, used to target the stream.
    pub id: u32,
    /// Stable `node.name` (e.g. `alsa_input.pci-...`).
    pub name: String,
    /// Stable logical identity for hot-swap matching, independent of the
    /// transient registry id: the node's `object.path` (e.g.
    /// `alsa:acp:Generic_1:2:capture`) when present, else the node name. A
    /// device that is unplugged and replugged gets a new `id` but keeps this
    /// key, which is what a later rebind step matches on.
    pub key: String,
    /// Human-readable `node.description` (e.g. `Scarlett Solo USB`).
    pub description: String,
    /// Whether this node captures input or plays back output.
    pub direction: Direction,
    /// Ordinary hardware device or an output sink's monitor capture port.
    pub kind: DeviceKind,
    /// Hardware channel indices the node exposes (1-based, e.g. stereo is
    /// `[1, 2]`). Derived from the negotiated channel positions; unresolvable
    /// nodes fall back to `1..=count`.
    pub hardware_channels: Vec<u32>,
    /// For a monitor source, the stable `key` of the sink it captures;
    /// `None` on ordinary hardware devices.
    pub monitor_of: Option<String>,
}

/// Errors produced by the PipeWire backend.
#[derive(Debug, thiserror::Error)]
pub enum AudioIoError {
    #[error("pipewire error: {0}")]
    PipeWire(String),
    #[error("timed out connecting to pipewire")]
    Timeout,
}

/// A device appearing on or disappearing from the graph, delivered to
/// subscribers of [`PipeWireSession::subscribe`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DeviceChange {
    Added(Device),
    Removed(Device),
}

/// Best-effort channel count from a PipeWire `format.dsp` string such as
/// `S16LE 48000Hz 2ch` or `32 bit float stereo audio`. Unresolvable formats
/// default to a single channel.
fn channels_from_format(fmt: &str) -> u32 {
    let lower = fmt.to_ascii_lowercase();
    for (i, _) in lower.match_indices("ch") {
        let num: String = lower[..i]
            .chars()
            .rev()
            .take_while(|c| c.is_ascii_digit())
            .collect();
        if let Ok(n) = num.chars().rev().collect::<String>().parse::<u32>() {
            return n;
        }
    }
    if lower.contains("mono") {
        return 1;
    }
    if lower.contains("stereo") {
        return 2;
    }
    1
}

/// Maps a PipeWire `audio.position` symbol to a 1-based channel index.
/// Front-left is 1, front-right is 2, then the remaining standard positions in
/// their usual left-to-right ordering. Unknown positions stay `None` so the
/// caller can fall back to a sequential range.
fn position_index(symbol: &str) -> Option<u32> {
    let idx = match symbol {
        "FL" => 1,
        "FR" => 2,
        "FC" => 3,
        "LFE" | "LFE1" => 4,
        "BL" => 5,
        "BR" => 6,
        "FLC" => 7,
        "FRC" => 8,
        "BC" => 9,
        "SL" => 10,
        "SR" => 11,
        "TC" => 12,
        "TFL" => 13,
        "TFC" => 14,
        "TFR" => 15,
        "TBL" => 16,
        "TBC" => 17,
        "TBR" => 18,
        "AUX0" => 19,
        "AUX1" => 20,
        "AUX2" => 21,
        "AUX3" => 22,
        _ => return None,
    };
    Some(idx)
}

/// Channel indices for a node from its `audio.position` property (space-
/// separated symbols, e.g. `"FL FR"`), falling back to `1..=count` when the
/// positions are absent or unresolvable.
fn channel_indices(position: &str, count: u32) -> Vec<u32> {
    let parsed: Vec<u32> = position
        .split_whitespace()
        .filter_map(position_index)
        .collect();
    if parsed.is_empty() {
        (1..=count).collect()
    } else {
        parsed
    }
}

/// Connects `stream` to the given node in `direction` at 48 kHz F32LE with
/// `channels` channels. Serializes the `EnumFormat` pod here so the serialized
/// bytes stay alive for the duration of the call (PipeWire's `connect` takes a
/// slice of pod references into them).
fn wire_stream(
    stream: &pw::stream::Stream,
    device_id: u32,
    direction: pw::spa::utils::Direction,
    channels: u32,
) -> Result<(), String> {
    let mut audio_info = pw::spa::param::audio::AudioInfoRaw::new();
    audio_info.set_format(pw::spa::param::audio::AudioFormat::F32LE);
    audio_info.set_rate(SAMPLE_RATE);
    audio_info.set_channels(channels);
    let format_object = pw::spa::pod::Object {
        type_: pw::spa::utils::SpaTypes::ObjectParamFormat.as_raw(),
        id: pw::spa::param::ParamType::EnumFormat.as_raw(),
        properties: audio_info.into(),
    };
    let serialized: Vec<u8> = pw::spa::pod::serialize::PodSerializer::serialize(
        std::io::Cursor::new(Vec::new()),
        &pw::spa::pod::Value::Object(format_object),
    )
    .map_err(|e| format!("failed to serialize audio format: {e}"))?
    .0
    .into_inner();
    let pod = pw::spa::pod::Pod::from_bytes(&serialized).ok_or("failed to encode audio format")?;
    let mut params = [pod];
    stream
        .connect(
            direction,
            Some(device_id),
            pw::stream::StreamFlags::AUTOCONNECT
                | pw::stream::StreamFlags::MAP_BUFFERS
                | pw::stream::StreamFlags::RT_PROCESS,
            &mut params,
        )
        .map_err(|e| e.to_string())
}

/// One snapshot row: the public `Device` plus the media class (used only for
/// source/sink filtering by the query functions) and the registry id it is
/// keyed on for removal.
struct SnapshotEntry {
    registry_id: u32,
    device: Device,
    media_class: String,
}

/// Plain-data state shared between the session worker and caller threads:
/// the cached device snapshot and the change-event subscribers. No PipeWire
/// object lives here. Each subscription is keyed by its minted id, so dropping
/// a [`DeviceSubscription`] removes exactly its sender — a subscriber list
/// that only ever grows (e.g. a frontend subscribing per connection) cannot
/// leak.
struct SessionShared {
    entries: Vec<SnapshotEntry>,
    /// `(subscription id, sender)`: the id lets a dropped subscription remove
    /// precisely its own sender without touching the others'.
    subscribers: Vec<(u64, crossbeam_channel::Sender<DeviceChange>)>,
    /// Next subscription id, minted under the shared lock so ids never collide
    /// with the registration they are pushed with.
    next_sub_id: u64,
}

/// A command a caller posts to the session to open or close a stream; the
/// worker drains the queue on its periodic timer and executes on its loop.
enum StreamCommand {
    ConnectCapture {
        id: u64,
        device: Device,
        channel_map: CaptureChannelMap,
        ring: Arc<SampleRing>,
        ready: mpsc::Sender<Result<(), String>>,
    },
    ConnectPlayback {
        id: u64,
        device: Device,
        ring: Arc<SampleRing>,
        ready: mpsc::Sender<Result<(), String>>,
    },
    Disconnect {
        id: u64,
    },
}

/// A live stream owned by the session worker thread; kept together so dropping
/// it removes the process listener exactly with the stream.
struct WorkerStream {
    /// `StreamRc` owns its core reference, so it can be stored here without
    /// carrying a borrow lifetime across the worker thread. Held for its whole
    /// life so the stream stays connected; not read otherwise.
    _stream: pw::stream::StreamRc,
    _listener: Box<dyn std::any::Any>,
}

/// Streams currently open on the session loop, keyed by caller-assigned id.
/// Confined to the worker thread (single-threaded `Rc` is fine).
struct SessionWorker {
    streams: HashMap<u64, WorkerStream>,
}

/// Number of session worker threads ever started; comparing the value across
/// calls proves queries reuse the running session instead of reconnecting.
static SESSION_START_COUNT: AtomicU64 = AtomicU64::new(0);

/// The single long-lived PipeWire session for this process.
///
/// Owns the worker thread that runs the main loop, context and core. Callers
/// hold an `Arc` handle; all interaction is either a query of the cached
/// plain-data snapshot or a posted stream command. Dropping the last handle
/// does not stop the worker — the session lives for the process's whole life
/// (it is process-global through [`PipeWireSession::global`]).
pub struct PipeWireSession {
    /// Commands posted by caller threads, drained by the session worker.
    commands: Arc<Mutex<VecDeque<StreamCommand>>>,
    /// Cached device snapshot + change subscribers, shared with callers.
    shared: Arc<Mutex<SessionShared>>,
    /// Monotonic stream id allocator shared with callers.
    next_stream_id: AtomicU64,
}

impl PipeWireSession {
    /// Starts the worker thread, connects the core and waits (up to five
    /// seconds) for the registry's initial burst to populate the snapshot.
    fn start() -> Result<Self, AudioIoError> {
        SESSION_START_COUNT.fetch_add(1, Ordering::Relaxed);

        let commands = Arc::new(Mutex::new(VecDeque::new()));
        let shared = Arc::new(Mutex::new(SessionShared {
            entries: Vec::new(),
            subscribers: Vec::new(),
            next_sub_id: 0,
        }));
        let stop = Arc::new(AtomicBool::new(false));
        let next_stream_id = AtomicU64::new(0);
        let (session_ready_tx, session_ready_rx) = mpsc::channel::<Result<(), String>>();

        let commands_thread = Arc::clone(&commands);
        let shared_thread = Arc::clone(&shared);
        let stop_thread = Arc::clone(&stop);

        let handle = std::thread::Builder::new()
            .name("carma-pipewire-core".into())
            .spawn(move || {
                let early_tx = session_ready_tx.clone();
                let notify = move |res: Result<(), String>| {
                    let _ = early_tx.send(res);
                };

                pw::init();
                let mainloop = match pw::main_loop::MainLoopRc::new(None) {
                    Ok(ml) => ml,
                    Err(e) => {
                        notify(Err(e.to_string()));
                        return;
                    }
                };
                let context = match pw::context::ContextRc::new(&mainloop, None) {
                    Ok(c) => c,
                    Err(e) => {
                        notify(Err(e.to_string()));
                        return;
                    }
                };
                let core = match context.connect_rc(None) {
                    Ok(c) => c,
                    Err(e) => {
                        notify(Err(e.to_string()));
                        return;
                    }
                };
                let registry = match core.get_registry_rc() {
                    Ok(r) => r,
                    Err(e) => {
                        notify(Err(e.to_string()));
                        return;
                    }
                };

                // Streams created/dropped on this worker; confined to it.
                let worker = std::rc::Rc::new(std::cell::RefCell::new(SessionWorker {
                    streams: HashMap::new(),
                }));
                let worker_cb = std::rc::Rc::clone(&worker);
                let worker_cb2 = std::rc::Rc::clone(&worker);

                // The registry events maintain the cached device snapshot and
                // fan each change out to subscribers.
                let reg_shared_add = Arc::clone(&shared_thread);
                let reg_shared_remove = Arc::clone(&shared_thread);
                let _registry_listener = registry
                    .add_listener_local()
                    .global(move |obj| {
                        if obj.type_ != pw::types::ObjectType::Node {
                            return;
                        }
                        let Some(props) = obj.props.as_ref() else {
                            return;
                        };
                        let name = props.get(*pw::keys::NODE_NAME).unwrap_or("").to_string();
                        let description = props
                            .get(*pw::keys::NODE_DESCRIPTION)
                            .unwrap_or(&name)
                            .to_string();
                        let media_class =
                            props.get(*pw::keys::MEDIA_CLASS).unwrap_or("").to_string();
                        let (direction, kind, description) =
                            classify_node(&media_class, &name, &description);
                        let count =
                            channels_from_format(props.get(*pw::keys::FORMAT_DSP).unwrap_or(""));
                        // Stable hot-swap identity: object.path when present
                        // (port-independent), else the node name.
                        let key = props.get("object.path").unwrap_or("").to_string();
                        let key = if key.is_empty() { name.clone() } else { key };
                        let mut device = Device {
                            id: obj.id,
                            name,
                            key,
                            description,
                            direction,
                            kind,
                            // Best-effort channel positions from the
                            // `audio.position` prop (e.g. "FL FR"); fall back
                            // to `1..=count` when unresolvable.
                            hardware_channels: channel_indices(
                                props.get("audio.position").unwrap_or(""),
                                count,
                            ),
                            monitor_of: None,
                        };
                        let mut s = reg_shared_add.lock().unwrap();
                        if s.entries.iter().any(|e| e.registry_id == obj.id) {
                            return;
                        }
                        if device.kind == DeviceKind::Monitor {
                            if let Some(sink_name) = device.name.strip_suffix(".monitor") {
                                if let Some(sink) = s.entries.iter().find(|e| {
                                    e.media_class == "Audio/Sink" && e.device.name == sink_name
                                }) {
                                    device.monitor_of = Some(sink.device.key.clone());
                                }
                            }
                        }
                        let change = DeviceChange::Added(device.clone());
                        s.entries.push(SnapshotEntry {
                            registry_id: obj.id,
                            device,
                            media_class,
                        });
                        for (_, sub) in &s.subscribers {
                            let _ = sub.try_send(change.clone());
                        }
                    })
                    .global_remove(move |gid| {
                        let mut s = reg_shared_remove.lock().unwrap();
                        if let Some(pos) = s.entries.iter().position(|e| e.registry_id == gid) {
                            let entry = s.entries.remove(pos);
                            for (_, sub) in &s.subscribers {
                                let _ = sub.try_send(DeviceChange::Removed(entry.device.clone()));
                            }
                        }
                    })
                    .register();

                // The core's `done` marks the end of the initial registry
                // burst; signal session readiness exactly once.
                let ready_sent = Arc::new(AtomicBool::new(false));
                let ready_done_tx = session_ready_tx;
                let _core_listener = core
                    .add_listener_local()
                    .done(move |_id, _seq| {
                        if !ready_sent.swap(true, Ordering::SeqCst) {
                            let _ = ready_done_tx.send(Ok(()));
                        }
                    })
                    .register();
                let _ = core.sync(0);

                // Periodic timer drains stream commands and observes the stop
                // flag so the worker can end when asked.
                let cmd_q = commands_thread;
                let stop_cb = Arc::clone(&stop_thread);
                let quit = mainloop.clone();
                let loop_ref = mainloop.loop_();
                let _cmd_timer = loop_ref.add_timer(move |_| {
                    let cmds: Vec<StreamCommand> = {
                        let mut q = cmd_q.lock().unwrap();
                        q.drain(..).collect()
                    };
                    for cmd in cmds {
                        match cmd {
                            StreamCommand::ConnectCapture {
                                id,
                                device,
                                channel_map,
                                ring,
                                ready,
                            } => {
                                let res = (|| -> Result<(), String> {
                                    let props = pw::properties::properties! {
                                        *pw::keys::MEDIA_TYPE => "Audio",
                                        *pw::keys::MEDIA_CATEGORY => "Capture",
                                        *pw::keys::MEDIA_ROLE => "Music",
                                    };
                                    let stream = pw::stream::StreamRc::new(
                                        core.clone(),
                                        "carma-capture",
                                        props,
                                    )
                                    .map_err(|e| format!("stream: {e}"))?;
                                    let ring_cb = Arc::clone(&ring);
                                    let stream_ch = channel_map.stream_channels;
                                    let listener = stream
                                        .add_local_listener_with_user_data(())
                                        .process(move |stream, _| {
                                            let Some(mut buffer) = stream.dequeue_buffer() else {
                                                return;
                                            };
                                            let datas = buffer.datas_mut();
                                            if datas.is_empty() {
                                                return;
                                            }
                                            let data = &mut datas[0];
                                            let offset = data.chunk().offset() as usize;
                                            let size = data.chunk().size() as usize;
                                            let Some(bytes) = data.data() else {
                                                return;
                                            };
                                            let avail_bytes =
                                                bytes.len().saturating_sub(offset).min(size);
                                            let frame_bytes =
                                                stream_ch * std::mem::size_of::<f32>();
                                            if frame_bytes == 0 {
                                                return;
                                            }
                                            let n_frames = avail_bytes / frame_bytes;
                                            for f in 0..n_frames {
                                                let base = offset + f * frame_bytes;
                                                let (l, r) = channel_map.map_bytes(bytes, base);
                                                if !ring_cb.push_stereo_frame(l, r) {
                                                    break;
                                                }
                                            }
                                        })
                                        .register();
                                    wire_stream(
                                        &stream,
                                        device.id,
                                        pw::spa::utils::Direction::Input,
                                        stream_ch as u32,
                                    )?;
                                    worker_cb.borrow_mut().streams.insert(
                                        id,
                                        WorkerStream {
                                            _stream: stream,
                                            _listener: Box::new(listener),
                                        },
                                    );
                                    Ok(())
                                })();
                                let _ = ready.send(res);
                            }
                            StreamCommand::ConnectPlayback {
                                id,
                                device,
                                ring,
                                ready,
                            } => {
                                let res = (|| -> Result<(), String> {
                                    let props = pw::properties::properties! {
                                        *pw::keys::MEDIA_TYPE => "Audio",
                                        *pw::keys::MEDIA_CATEGORY => "Playback",
                                        *pw::keys::MEDIA_ROLE => "Music",
                                    };
                                    let stream = pw::stream::StreamRc::new(
                                        core.clone(),
                                        "carma-output",
                                        props,
                                    )
                                    .map_err(|e| format!("stream: {e}"))?;
                                    let ring_cb = Arc::clone(&ring);
                                    let listener = stream
                                        .add_local_listener_with_user_data(())
                                        .process(move |stream, _| {
                                            let Some(mut buffer) = stream.dequeue_buffer() else {
                                                return;
                                            };
                                            // Write only `requested` frames so
                                            // playback stays at minimal
                                            // latency instead of over-committing
                                            // the whole mapped buffer.
                                            let requested = buffer.requested() as usize;
                                            let datas = buffer.datas_mut();
                                            let Some(data) = datas.first_mut() else {
                                                return;
                                            };
                                            let stride = std::mem::size_of::<f32>() * CHANNELS;
                                            let filled = match data.data() {
                                                Some(slice) => {
                                                    let cap = slice.len() / stride;
                                                    let n_frames = if requested > 0 {
                                                        requested.min(cap)
                                                    } else {
                                                        (QUANTUM as usize).min(cap)
                                                    };
                                                    let n_samples = n_frames * CHANNELS;
                                                    let popped =
                                                        ring_cb.pop_into(n_samples, |i, sample| {
                                                            let start =
                                                                i * std::mem::size_of::<f32>();
                                                            slice[start
                                                                ..start
                                                                    + std::mem::size_of::<f32>()]
                                                                .copy_from_slice(
                                                                    &sample.to_le_bytes(),
                                                                );
                                                        });
                                                    for i in popped..n_samples {
                                                        let start = i * std::mem::size_of::<f32>();
                                                        slice[start
                                                            ..start + std::mem::size_of::<f32>()]
                                                            .copy_from_slice(&0.0f32.to_le_bytes());
                                                    }
                                                    n_samples
                                                }
                                                None => 0,
                                            };
                                            let chunk = data.chunk_mut();
                                            *chunk.offset_mut() = 0;
                                            *chunk.stride_mut() = stride as i32;
                                            *chunk.size_mut() =
                                                (filled * std::mem::size_of::<f32>()) as u32;
                                        })
                                        .register();
                                    wire_stream(
                                        &stream,
                                        device.id,
                                        pw::spa::utils::Direction::Output,
                                        CHANNELS as u32,
                                    )?;
                                    worker_cb2.borrow_mut().streams.insert(
                                        id,
                                        WorkerStream {
                                            _stream: stream,
                                            _listener: Box::new(listener),
                                        },
                                    );
                                    Ok(())
                                })();
                                let _ = ready.send(res);
                            }
                            StreamCommand::Disconnect { id } => {
                                worker_cb2.borrow_mut().streams.remove(&id);
                            }
                        }
                    }
                    if stop_cb.load(Ordering::Acquire) {
                        quit.quit();
                    }
                });
                // Arm the periodic stream-command dispatch tick.
                let _ = _cmd_timer.update_timer(
                    Some(Duration::from_millis(25)),
                    Some(Duration::from_millis(25)),
                );

                mainloop.run();
            })
            .map_err(|e| AudioIoError::PipeWire(e.to_string()))?;

        match session_ready_rx.recv_timeout(Duration::from_secs(5)) {
            Ok(Ok(())) => {}
            Ok(Err(e)) => {
                stop.store(true, Ordering::Release);
                let _ = handle.join();
                return Err(AudioIoError::PipeWire(e));
            }
            Err(_) => {
                stop.store(true, Ordering::Release);
                let _ = handle.join();
                return Err(AudioIoError::Timeout);
            }
        }

        Ok(Self {
            commands,
            shared,
            next_stream_id,
        })
    }

    /// Returns the process-global session, lazily started on first use and
    /// cached (a failure is cached too, mirroring the old per-call behavior of
    /// surfacing a daemon error to every caller).
    fn global() -> Result<Arc<Self>, AudioIoError> {
        static SESSION: OnceLock<Result<Arc<PipeWireSession>, AudioIoError>> = OnceLock::new();
        match SESSION.get_or_init(|| Self::start().map(Arc::new)) {
            Ok(arc) => Ok(Arc::clone(arc)),
            Err(e) => Err(AudioIoError::PipeWire(e.to_string())),
        }
    }

    /// Posts a stream command for the worker to execute on its loop.
    fn post(&self, cmd: StreamCommand) {
        self.commands.lock().unwrap().push_back(cmd);
    }

    /// Subscribes to device add/remove notifications. Events are delivered on
    /// a bounded channel (`try_send`, dropping events when a subscriber lags).
    /// The returned [`DeviceSubscription`] deregisters on drop, so a listener
    /// that goes away is removed from the session's subscriber list exactly
    /// once — no sender outlives its receiver.
    pub fn subscribe() -> Result<DeviceSubscription, AudioIoError> {
        let session = Self::global()?;
        let (tx, rx) = crossbeam_channel::bounded::<DeviceChange>(128);
        let id = {
            let mut shared = session.shared.lock().unwrap();
            let id = shared.next_sub_id;
            shared.next_sub_id += 1;
            shared.subscribers.push((id, tx));
            id
        };
        Ok(DeviceSubscription { session, id, rx })
    }
}

/// A live device-change subscription to the shared [`PipeWireSession`].
/// While a subscription lives, the session's fan-out holds its sender in the
/// subscriber list; dropping the handle removes exactly that subscription, so
/// a client that subscribes and disconnects over and over cannot grow the
/// session's memory without bound. Derefs to the underlying bounded
/// [`crossbeam_channel::Receiver`] for channel-style reads.
pub struct DeviceSubscription {
    session: Arc<PipeWireSession>,
    id: u64,
    rx: crossbeam_channel::Receiver<DeviceChange>,
}

impl std::ops::Deref for DeviceSubscription {
    type Target = crossbeam_channel::Receiver<DeviceChange>;

    fn deref(&self) -> &Self::Target {
        &self.rx
    }
}

impl Drop for DeviceSubscription {
    fn drop(&mut self) {
        // The session is process-global, so the registry always outlives a
        // subscription here; remove this id's sender, never another's.
        let mut shared = self.session.shared.lock().unwrap();
        shared.subscribers.retain(|(sid, _)| *sid != self.id);
    }
}

/// How many session worker threads have been started so far; a stable value
/// across repeated queries shows they reuse the running session.
pub fn session_start_count() -> u64 {
    SESSION_START_COUNT.load(Ordering::Relaxed)
}

/// Stable keys of every hardware output sink in the session snapshot, keyed by
/// node name. Built from the full snapshot so a monitor can be linked even
/// when the query only returns source entries.
fn sink_keys(entries: &[SnapshotEntry]) -> HashMap<String, String> {
    entries
        .iter()
        .filter(|e| {
            e.device.direction == Direction::Output && e.device.kind == DeviceKind::Hardware
        })
        .map(|e| (e.device.name.clone(), e.device.key.clone()))
        .collect()
}

/// Links every monitor source to its sink's stable `key` by matching the
/// standard `<sink node name>.monitor` node name against the sink map.
/// Ordinary hardware keeps `monitor_of` unset; the relation never parses the
/// display description.
fn link_monitors(devices: &mut [Device], sinks: &HashMap<String, String>) {
    for device in devices.iter_mut() {
        device.monitor_of = if device.kind == DeviceKind::Monitor {
            device
                .name
                .strip_suffix(".monitor")
                .and_then(|sink| sinks.get(sink).cloned())
        } else {
            None
        };
    }
}

/// A sink's monitor as a capture device. PipeWire exposes monitor capture as
/// `monitor_*` output ports on the sink node itself rather than a separate
/// registry node, so the derived device targets the sink's registry id (a
/// capture stream on that id autoconnects to the monitor ports) and matches it
/// through `monitor_of`.
fn derived_monitor(sink: &Device) -> Device {
    Device {
        id: sink.id,
        name: format!("{}.monitor", sink.name),
        key: format!("{}.monitor", sink.name),
        description: format!("system: {} (monitor)", sink.description),
        direction: Direction::Input,
        kind: DeviceKind::Monitor,
        hardware_channels: sink.hardware_channels.clone(),
        monitor_of: Some(sink.key.clone()),
    }
}

/// Appends a derived monitor for every `Audio/Sink` that has no explicit
/// monitor node in `devices` (a graph exposing monitor sources as registry
/// nodes keeps those instead of duplicating them).
fn add_derived_monitors(entries: &[SnapshotEntry], devices: &mut Vec<Device>) {
    let linked: Vec<String> = devices
        .iter()
        .filter(|d| d.kind == DeviceKind::Monitor)
        .filter_map(|d| d.monitor_of.clone())
        .collect();
    let derived: Vec<Device> = entries
        .iter()
        .filter(|e| e.media_class == "Audio/Sink" && e.device.kind == DeviceKind::Hardware)
        .filter(|e| !linked.iter().any(|key| key == &e.device.key))
        .map(|e| derived_monitor(&e.device))
        .collect();
    devices.extend(derived);
}

/// Visible source/sink devices from the snapshot, with every sink guaranteed a
/// monitor capture device (explicit or derived).
fn visible_devices(entries: &[SnapshotEntry]) -> Vec<Device> {
    let sinks = sink_keys(entries);
    let mut devices: Vec<Device> = entries
        .iter()
        .filter(|e| e.media_class == "Audio/Source" || e.media_class == "Audio/Sink")
        .map(|e| e.device.clone())
        .collect();
    link_monitors(&mut devices, &sinks);
    add_derived_monitors(entries, &mut devices);
    devices
}

/// Lists the available capture (`Audio/Source`) nodes currently on the graph.
/// Reads the session's cached snapshot; fails only when the daemon cannot be
/// reached ([`AudioIoError::PipeWire`]).
pub fn list_capture_devices() -> Result<Vec<Device>, AudioIoError> {
    let session = PipeWireSession::global()?;
    let shared = session.shared.lock().unwrap();
    let devices = visible_devices(&shared.entries)
        .into_iter()
        .filter(|d| d.direction == Direction::Input)
        .collect();
    Ok(devices)
}

/// Lists every input and output node the session currently sees, inputs first
/// then outputs, so a command can present the full device surface.
pub fn list_devices() -> Result<Vec<Device>, AudioIoError> {
    let session = PipeWireSession::global()?;
    let shared = session.shared.lock().unwrap();
    let mut all = visible_devices(&shared.entries);
    // Stable ordering: inputs before outputs.
    all.sort_by_key(|d| !matches!(d.direction, Direction::Input));
    Ok(all)
}

/// Finds a capture source from a user-supplied selector.
///
/// Matches by substring against `node.description` first (the friendly name a
/// user would type), falling back to an exact `node.name` match.
pub fn find_capture_device(selector: &str) -> Result<Option<Device>, AudioIoError> {
    let devices = list_capture_devices()?;
    if let Some(device) = devices.iter().find(|d| d.description.contains(selector)) {
        return Ok(Some(device.clone()));
    }
    Ok(devices.into_iter().find(|d| d.name == selector))
}

/// Resolves a selector to any Node by exact `node.name`, falling back to a
/// substring match against `node.description`. Used to connect to non-device
/// nodes (e.g. a loopback's output) for automated capture tests.
pub fn find_node(selector: &str) -> Result<Option<Device>, AudioIoError> {
    let session = PipeWireSession::global()?;
    let shared = session.shared.lock().unwrap();
    let sinks = sink_keys(&shared.entries);
    let mut nodes: Vec<Device> = shared.entries.iter().map(|e| e.device.clone()).collect();
    link_monitors(&mut nodes, &sinks);
    add_derived_monitors(&shared.entries, &mut nodes);
    if let Some(device) = nodes.iter().find(|d| d.name == selector) {
        return Ok(Some(device.clone()));
    }
    Ok(nodes.into_iter().find(|d| d.description.contains(selector)))
}

/// A real capture source over libpipewire.
///
/// Backed by a capture stream opened on the shared [`PipeWireSession`]
/// worker; the worker's process callback streams from the chosen device node
/// into a bounded FIFO, and `read` pops interleaved 48 kHz stereo f32 frames.
pub struct PipeWireAudioSource {
    ring: Arc<SampleRing>,
    channels: usize,
    sample_rate: u32,
    session: Arc<PipeWireSession>,
    stream_id: u64,
}

impl PipeWireAudioSource {
    /// Opens a capture stream on the shared session for `device` and starts
    /// streaming using default stereo channels `[1, 2]`. Fails if the PipeWire
    /// daemon is unreachable or the connection cannot be established.
    pub fn new(device: &Device) -> Result<Self, AudioIoError> {
        Self::new_with_channels(device, &[])
    }

    /// Opens a capture stream on the shared session for `device`, mapping the
    /// given 1-based `hardware_channels` (e.g. `[2]` for mono Guitar on channel
    /// 2 → left channel with right silent, or `[1, 2]` for stereo) onto Carma's
    /// internal stereo stream.
    pub fn new_with_channels(
        device: &Device,
        hardware_channels: &[u32],
    ) -> Result<Self, AudioIoError> {
        let session = PipeWireSession::global()?;
        let ring = Arc::new(SampleRing::new(RING_CAPACITY));
        let channel_map = CaptureChannelMap::from_hardware_channels(hardware_channels);
        let (ready_tx, ready_rx) = mpsc::channel::<Result<(), String>>();
        let stream_id = session.next_stream_id.fetch_add(1, Ordering::Relaxed);
        session.post(StreamCommand::ConnectCapture {
            id: stream_id,
            device: device.clone(),
            channel_map,
            ring: Arc::clone(&ring),
            ready: ready_tx,
        });

        match ready_rx.recv_timeout(Duration::from_secs(5)) {
            Ok(Ok(())) => {}
            Ok(Err(e)) => return Err(AudioIoError::PipeWire(e)),
            Err(_) => return Err(AudioIoError::Timeout),
        }

        Ok(Self {
            ring,
            channels: CHANNELS,
            sample_rate: SAMPLE_RATE,
            session,
            stream_id,
        })
    }
}

impl AudioSource for PipeWireAudioSource {
    fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    fn channels(&self) -> usize {
        self.channels
    }

    fn read(&mut self, out: &mut [f32]) -> usize {
        let frames = self.ring.pop_frames(out, self.channels);
        if frames == 0 {
            std::thread::sleep(Duration::from_millis(1));
        }
        frames
    }
}

impl Drop for PipeWireAudioSource {
    fn drop(&mut self) {
        // Ask the session worker to disconnect the stream on its loop; the
        // shared worker thread keeps running for the process's life.
        self.session
            .post(StreamCommand::Disconnect { id: self.stream_id });
    }
}

/// A real playback sink over libpipewire, behind the `interfaces::OutputSink`
/// trait: the engine pushes interleaved f32 frames through `play` into a
/// bounded, lock-free SPSC ring buffer, and the shared session worker's process
/// callback drains it on the graph's real-time thread without locks or heap
/// allocations (underruns fill with silence).
pub struct PipeWireOutputSink {
    ring: Arc<SampleRing>,
    channels: usize,
    sample_rate: u32,
    session: Arc<PipeWireSession>,
    stream_id: u64,
    /// Frames this sink accepted through `play`; the summary the engine
    /// reports, real playback progress is the graph's.
    played: u64,
}

impl PipeWireOutputSink {
    /// Opens a playback stream on the shared session for `device` and starts
    /// streaming. Fails if the PipeWire daemon is unreachable or the
    /// connection cannot be established.
    pub fn new(device: &Device) -> Result<Self, AudioIoError> {
        let ring = Arc::new(SampleRing::new(RING_CAPACITY));

        let session = PipeWireSession::global()?;
        let (ready_tx, ready_rx) = mpsc::channel::<Result<(), String>>();
        let stream_id = session.next_stream_id.fetch_add(1, Ordering::Relaxed);
        session.post(StreamCommand::ConnectPlayback {
            id: stream_id,
            device: device.clone(),
            ring: Arc::clone(&ring),
            ready: ready_tx,
        });

        match ready_rx.recv_timeout(Duration::from_secs(5)) {
            Ok(Ok(())) => {}
            Ok(Err(e)) => return Err(AudioIoError::PipeWire(e)),
            Err(_) => return Err(AudioIoError::Timeout),
        }

        Ok(Self {
            ring,
            channels: CHANNELS,
            sample_rate: SAMPLE_RATE,
            session,
            stream_id,
            played: 0,
        })
    }
}

impl OutputSink for PipeWireOutputSink {
    fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    fn channels(&self) -> usize {
        self.channels
    }

    fn play(&mut self, buf: &[f32]) -> usize {
        if !buf.len().is_multiple_of(self.channels) {
            return 0;
        }
        let frames = buf.len() / self.channels;
        // Enqueue the whole block at once into the lock-free ring; if full the
        // block is dropped (reported as zero accepted frames).
        if self.ring.push_all(buf) {
            self.played += frames as u64;
            frames
        } else {
            0
        }
    }

    fn frames_played(&self) -> u64 {
        self.played
    }
}

impl Drop for PipeWireOutputSink {
    fn drop(&mut self) {
        self.session
            .post(StreamCommand::Disconnect { id: self.stream_id });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Best-effort probe: does the PipeWire daemon answer on this host?
    fn pipewire_available() -> bool {
        list_capture_devices().is_ok()
    }

    /// Writes a short WAV (RIFF/WAVE, S16LE, stereo, 48 kHz) carrying a 1 kHz
    /// tone to `path`, so the loopback test feeds a known, reproducible signal
    /// (no human speech, no external mic needed).
    fn write_tone_wav(path: &std::path::Path, seconds: u32) {
        let sample_rate = 48_000u32;
        let channels = 2u16;
        let total_samples = (sample_rate as u64 * seconds as u64) as usize;
        let data_len = (total_samples * channels as usize * 2) as u32;
        let mut data = Vec::with_capacity(total_samples * channels as usize * 2);
        for i in 0..total_samples {
            let phase = 2.0 * std::f64::consts::PI * 1000.0 * i as f64 / sample_rate as f64;
            let v = 0.4 * phase.sin() as f32;
            let s = (v * 32767.0) as i16;
            for _ in 0..channels {
                data.extend_from_slice(&s.to_le_bytes());
            }
        }
        let mut bytes = Vec::new();
        bytes.extend_from_slice(b"RIFF");
        bytes.extend_from_slice(&(36 + data_len).to_le_bytes());
        bytes.extend_from_slice(b"WAVEfmt ");
        bytes.extend_from_slice(&16u32.to_le_bytes()); // fmt chunk size
        bytes.extend_from_slice(&1u16.to_le_bytes()); // PCM
        bytes.extend_from_slice(&channels.to_le_bytes());
        bytes.extend_from_slice(&sample_rate.to_le_bytes());
        bytes.extend_from_slice(&(sample_rate * channels as u32 * 2).to_le_bytes()); // byte rate
        bytes.extend_from_slice(&(channels * 2).to_le_bytes()); // block align
        bytes.extend_from_slice(&16u16.to_le_bytes()); // bits per sample
        bytes.extend_from_slice(b"data");
        bytes.extend_from_slice(&data_len.to_le_bytes());
        bytes.extend_from_slice(&data);
        std::fs::write(path, bytes).unwrap();
    }

    fn command_available(program: &str) -> bool {
        std::process::Command::new(program)
            .arg("--version")
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .map(|s| s.success() || !s.code().is_some_and(|c| c == u8::MAX as i32))
            .unwrap_or(false)
    }

    /// Drains the change channel up to a deadline, returning true once an event
    /// of the wanted kind (`Added` when `want_added`) has been observed. The
    /// shared session fans every graph change out to subscribers, so tests wait
    /// for the specific transition instead of assuming a fixed channel order.
    fn wait_for_change(rx: &crossbeam_channel::Receiver<DeviceChange>, want_added: bool) -> bool {
        let deadline = std::time::Instant::now() + Duration::from_secs(4);
        loop {
            while let Ok(ev) = rx.try_recv() {
                if matches!(ev, DeviceChange::Added(_)) == want_added {
                    return true;
                }
            }
            if std::time::Instant::now() >= deadline {
                return false;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    #[test]
    fn classifies_monitor_sources_and_names_them_from_the_sink() {
        let (dir, kind, name) = classify_node(
            "Audio/Source",
            "alsa_output.pci-0000_00_1f.3.analog-stereo.monitor",
            "Monitor of Built-in Audio Analog Stereo",
        );
        assert_eq!(dir, Direction::Input);
        assert_eq!(kind, DeviceKind::Monitor);
        assert_eq!(name, "system: Built-in Audio Analog Stereo (monitor)");

        // Without a "Monitor of" description the sink comes from the node name.
        let (_, kind, name) = classify_node(
            "Audio/Source",
            "alsa_output.usb.monitor",
            "alsa_output.usb.monitor",
        );
        assert_eq!(kind, DeviceKind::Monitor);
        assert_eq!(name, "system: alsa_output.usb (monitor)");

        // Ordinary sources and sinks keep their metadata.
        let (dir, kind, name) =
            classify_node("Audio/Source", "alsa_input.usb", "Scarlett Solo USB");
        assert_eq!(dir, Direction::Input);
        assert_eq!(kind, DeviceKind::Hardware);
        assert_eq!(name, "Scarlett Solo USB");
        let (dir, kind, name) = classify_node("Audio/Sink", "alsa_output.usb", "Scarlett Solo USB");
        assert_eq!(dir, Direction::Output);
        assert_eq!(kind, DeviceKind::Hardware);
        assert_eq!(name, "Scarlett Solo USB");
    }

    #[test]
    fn links_each_monitor_to_its_sink_key_and_leaves_hardware_unset() {
        let device = |id, name: &str, key: &str, description: &str, direction, kind| Device {
            id,
            name: name.into(),
            key: key.into(),
            description: description.into(),
            direction,
            kind,
            hardware_channels: vec![1, 2],
            monitor_of: None,
        };
        let mut devices = vec![
            device(
                1,
                "alsa_output.usb",
                "alsa:acp:usb",
                "Scarlett Solo USB",
                Direction::Output,
                DeviceKind::Hardware,
            ),
            device(
                2,
                "alsa_output.usb.monitor",
                "alsa_output.usb.monitor",
                "system: Scarlett Solo USB (monitor)",
                Direction::Input,
                DeviceKind::Monitor,
            ),
            device(
                3,
                "alsa_input.usb",
                "alsa:acp:usb-in",
                "Scarlett Solo USB",
                Direction::Input,
                DeviceKind::Hardware,
            ),
        ];
        let sinks: HashMap<String, String> = devices
            .iter()
            .filter(|d| d.direction == Direction::Output)
            .map(|d| (d.name.clone(), d.key.clone()))
            .collect();
        link_monitors(&mut devices, &sinks);
        assert_eq!(devices[1].monitor_of.as_deref(), Some("alsa:acp:usb"));
        assert_eq!(devices[0].monitor_of, None);
        assert_eq!(devices[2].monitor_of, None);
    }

    #[test]
    fn monitor_links_resolve_against_sinks_outside_the_returned_slice() {
        // A source-only query (list_capture_devices) returns no sink entries;
        // the sink map built from the full snapshot must still link monitors.
        let monitor = Device {
            id: 2,
            name: "alsa_output.usb.monitor".into(),
            key: "alsa_output.usb.monitor".into(),
            description: "system: Scarlett Solo USB (monitor)".into(),
            direction: Direction::Input,
            kind: DeviceKind::Monitor,
            hardware_channels: vec![1, 2],
            monitor_of: None,
        };
        let mut devices = vec![monitor];
        let sinks = HashMap::from([("alsa_output.usb".to_string(), "alsa:acp:usb".to_string())]);
        link_monitors(&mut devices, &sinks);
        assert_eq!(devices[0].monitor_of.as_deref(), Some("alsa:acp:usb"));
    }

    #[test]
    fn enumerates_capture_sources() {
        if !pipewire_available() {
            eprintln!("skip: PipeWire daemon unreachable in this environment");
            return;
        }
        let devices = list_capture_devices().expect("enumeration must not error");
        assert!(
            !devices.is_empty(),
            "expected at least one Audio/Source node on a live PipeWire graph"
        );
        for d in &devices {
            assert!(!d.name.is_empty(), "capture device must have a node name");
            assert!(
                !d.description.is_empty(),
                "capture device needs a description"
            );
        }
    }

    #[test]
    fn resolves_capture_device_by_description_and_name() {
        if !pipewire_available() {
            eprintln!("skip: PipeWire daemon unreachable in this environment");
            return;
        }
        let devices = list_capture_devices().unwrap();
        let first = &devices[0];
        // Any leading slice of a real device's description must round-trip.
        let prefix = &first.description[..first.description.len().min(4)];
        let by_desc = find_capture_device(prefix).expect("lookup must not error");
        assert!(
            by_desc.is_some(),
            "description substring should resolve a device"
        );
        let by_name = find_capture_device(&first.name).expect("lookup must not error");
        assert_eq!(by_name.as_ref().map(|d| &d.name), Some(&first.name));
        // An empty/unrecognised selector resolves to nothing.
        assert!(find_capture_device("definitely-not-a-device-xyz")
            .unwrap()
            .is_none());
    }

    // Live-PipeWire integration: creates and removes real graph nodes. Gated
    // behind `--ignored` so a plain `cargo test` stays offline and silent.
    #[test]
    #[ignore]
    fn session_reuses_connection_and_tracks_node_lifecycle() {
        if !pipewire_available() {
            eprintln!("skip: PipeWire daemon unreachable in this environment");
            return;
        }
        for prog in ["pw-cli", "pw-loopback"] {
            if !command_available(prog) {
                eprintln!("skip: required tool '{prog}' not found");
                return;
            }
        }

        // Repeated queries must reuse the running session: no new connection.
        let _ = list_capture_devices().unwrap();
        let starts = session_start_count();
        let _ = list_devices().unwrap();
        let _ = find_node("Dummy-Driver").unwrap();
        assert_eq!(
            session_start_count(),
            starts,
            "listing must reuse the running session, not reconnect"
        );

        // Subscribe before any nodes change so add/remove events are observed.
        let subs_before = PipeWireSession::global()
            .expect("session must be up")
            .shared
            .lock()
            .unwrap()
            .subscribers
            .len();
        let changes = PipeWireSession::subscribe().expect("subscribe to change events");
        assert_eq!(
            PipeWireSession::global()
                .unwrap()
                .shared
                .lock()
                .unwrap()
                .subscribers
                .len(),
            subs_before + 1,
            "subscribing must register one sender"
        );

        let uniq = std::process::id();
        let sink_name = format!("carmrace_{uniq}");
        let loop_name = format!("carmswaploop_{uniq}");
        let loop_node = format!("output.{loop_name}");

        let sink_created = std::process::Command::new("pw-cli")
            .args([
                "create-node",
                "adapter",
                &format!(
                    "{{ factory.name=support.null-audio-sink, node.name={sink_name}, \
                     media.class=Audio/Sink, audio.position=[FL FR] }}"
                ),
            ])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .map(|s| s.success())
            .unwrap_or(false);
        if !sink_created {
            eprintln!("skip: could not create a null-audio-sink node");
            return;
        }

        let spawn_loop = |loop_name: &str| {
            std::process::Command::new("pw-loopback")
                .args(["--playback", &sink_name, "-n", loop_name])
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn()
                .expect("pw-loopback must spawn")
        };
        let poll_node = |selector: &str| {
            for _ in 0..30 {
                std::thread::sleep(Duration::from_millis(100));
                if let Ok(Some(device)) = find_node(selector) {
                    return Some(device);
                }
            }
            None
        };

        let mut loopback = spawn_loop(&loop_name);
        let Some(first) = poll_node(&loop_node) else {
            eprintln!("skip: loopback node never appeared");
            let _ = loopback.kill();
            let _ = loopback.wait();
            return;
        };
        let first_key = first.key.clone();
        assert!(
            !first_key.is_empty(),
            "a device must carry a stable identity key"
        );
        assert!(
            wait_for_change(&changes, true),
            "creating a node must notify an add change"
        );

        // Remove, then re-create the same node: the stable key must match
        // across the transient registry id change.
        let _ = loopback.kill();
        let _ = loopback.wait();
        {
            let mut gone = false;
            for _ in 0..30 {
                std::thread::sleep(Duration::from_millis(100));
                if find_node(&loop_node).unwrap_or(None).is_none() {
                    gone = true;
                    break;
                }
            }
            assert!(gone, "node must disappear after its client stops");
        }
        assert!(
            wait_for_change(&changes, false),
            "removing a node must notify a remove change"
        );

        let mut loopback = spawn_loop(&loop_name);
        let Some(second) = poll_node(&loop_node) else {
            eprintln!("skip: re-created loopback node never appeared");
            let _ = loopback.kill();
            let _ = loopback.wait();
            return;
        };
        // The registry id is transient and may even be reused after removal; the
        // stable key is the identity that must survive a replug.
        assert_eq!(
            second.key, first_key,
            "the stable key must resolve across a replug"
        );
        assert!(
            wait_for_change(&changes, true),
            "re-plugging a node must notify an add change"
        );

        let _ = loopback.kill();
        let _ = loopback.wait();

        // The subscription's drop must deregister exactly its sender, so the
        // subscriber list returns to its pre-subscribe size instead of growing
        // with every subscribe/drop cycle (the memory-leak regression this
        // guards against).
        drop(changes);
        assert_eq!(
            PipeWireSession::global()
                .unwrap()
                .shared
                .lock()
                .unwrap()
                .subscribers
                .len(),
            subs_before,
            "dropping a subscription must remove its sender from the fan-out"
        );
    }

    // Live-PipeWire integration: pushes a 440 Hz tone through a real output
    // sink into a loopback so the graph plays it in real time. Gated behind
    // `--ignored` so a plain `cargo test` makes no sound and touches no device.
    #[test]
    #[ignore]
    fn output_sink_plays_the_stream_to_a_loopback_capture() {
        if !pipewire_available() {
            eprintln!("skip: PipeWire daemon unreachable in this environment");
            return;
        }
        for prog in ["pw-cli", "pw-loopback"] {
            if !command_available(prog) {
                eprintln!("skip: required tool '{prog}' not found");
                return;
            }
        }

        let uniq = std::process::id();
        let sink_name = format!("carmout_{uniq}");
        let loop_name = format!("carmoutloop_{uniq}");
        let sink_node = format!("input.{loop_name}");
        let source_node = format!("output.{loop_name}");

        let sink_created = std::process::Command::new("pw-cli")
            .args([
                "create-node",
                "adapter",
                &format!(
                    "{{ factory.name=support.null-audio-sink, node.name={sink_name}, \
                     media.class=Audio/Sink, audio.position=[FL FR] }}"
                ),
            ])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .map(|s| s.success())
            .unwrap_or(false);
        if !sink_created {
            eprintln!("skip: could not create a null-audio-sink node");
            return;
        }

        let mut loopback = std::process::Command::new("pw-loopback")
            .args(["--playback", &sink_name, "-n", &loop_name])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .expect("pw-loopback must spawn");

        // Wait for the loopback's input (sink side) and output (source side)
        // nodes to appear.
        let sink_device = {
            let mut found = None;
            for _ in 0..30 {
                std::thread::sleep(Duration::from_millis(100));
                if let Ok(Some(device)) = find_node(&sink_node) {
                    found = Some(device);
                    break;
                }
            }
            found
        };
        let source_device = {
            let mut found = None;
            for _ in 0..30 {
                std::thread::sleep(Duration::from_millis(100));
                if let Ok(Some(device)) = find_node(&source_node) {
                    found = Some(device);
                    break;
                }
            }
            found
        };
        let (Some(sink_device), Some(source_device)) = (sink_device, source_device) else {
            eprintln!("skip: loopback nodes never appeared");
            let _ = loopback.kill();
            let _ = loopback.wait();
            return;
        };

        // The output sink plays into the loopback's input; the capture source
        // listens at its output, so whatever the sink sends must arrive.
        let mut out = PipeWireOutputSink::new(&sink_device).expect("output sink must connect");
        let mut ausrc = PipeWireAudioSource::new(&source_device).expect("capture must connect");
        assert_eq!(out.sample_rate(), 48_000);
        assert_eq!(out.channels(), 2);

        // Capture while playing: the graph plays in real time, so the tone
        // must be pushed and captured concurrently, not back to back.
        let captured = Arc::new(Mutex::new(Vec::new()));
        let captured_cb = Arc::clone(&captured);
        let capture_stop = Arc::new(AtomicBool::new(false));
        let capture_stop_cb = Arc::clone(&capture_stop);
        let capturer = std::thread::spawn(move || {
            let mut buf = [0.0f32; 1024 * CHANNELS];
            while !capture_stop_cb.load(Ordering::Acquire) {
                let n = ausrc.read(&mut buf);
                captured_cb
                    .lock()
                    .unwrap()
                    .extend_from_slice(&buf[..n * CHANNELS]);
            }
        });

        // Push about one second of 440 Hz stereo at near real-time pace (1024
        // frames every ~22 ms). The queue is bounded, so partial acceptance
        // when the graph lags is fine: we only stop once the tone is through.
        let omega = 2.0 * std::f64::consts::PI * 440.0 / SAMPLE_RATE as f64;
        let mut step = 0u64;
        let mut accepted = 0u64;
        for _ in 0..46 {
            if accepted > 40_000 {
                break;
            }
            let mut chunk = vec![0.0f32; 1024 * CHANNELS];
            for f in 0..1024 {
                let s = (omega * (step + f as u64) as f64).sin() as f32;
                chunk[f * CHANNELS] = s;
                chunk[f * CHANNELS + 1] = s;
            }
            accepted += out.play(&chunk) as u64;
            step += 1024;
            std::thread::sleep(Duration::from_millis(20));
        }
        // Draining latency through the graph.
        std::thread::sleep(Duration::from_millis(300));
        capture_stop.store(true, Ordering::Release);
        let _ = capturer.join();
        // `ausrc` lives in the capturer thread and is dropped when it ends.
        drop(out);
        let _ = loopback.kill();
        let _ = loopback.wait();

        let stream = captured.lock().unwrap();
        let peak = stream.iter().map(|x| x.abs()).fold(0.0f32, f32::max);
        assert!(
            peak > 1e-3,
            "the loopback must carry the played tone (peak {peak})"
        );

        // Find the loudest 4096-frame window and measure its pitch by
        // autocorrelation: robust to the amplitude and phase the graph applies.
        let window = 4096usize;
        let mut best = (0usize, 0f32); // (start frame, energy)
        for start in (0..stream.len() / CHANNELS - window).step_by(1024) {
            let energy: f32 = stream[start * CHANNELS..(start + window) * CHANNELS]
                .iter()
                .map(|x| x * x)
                .sum();
            if energy > best.1 {
                best = (start, energy);
            }
        }
        let (start, _) = best;
        let mono: Vec<f32> = stream[start * CHANNELS..(start + window) * CHANNELS]
            .iter()
            .step_by(CHANNELS)
            .copied()
            .collect();
        // The stream must have a strong periodic component: a played tone,
        // whatever rate/phase the graph negotiated on the way through the
        // null sink and loopback. Normalized autocorrelation peaks near 1 for
        // a repeating waveform and near 0 for silence or noise.
        let energy: f64 = mono
            .iter()
            .map(|x| f64::from(*x) * f64::from(*x))
            .sum::<f64>()
            / mono.len() as f64;
        assert!(energy > 1e-6, "the loudest window must carry real audio");
        let best_lag = (20..=2400)
            .max_by(|&a, &b| {
                let norm = |lag: usize| {
                    let corr: f64 = (0..mono.len() - lag)
                        .map(|i| f64::from(mono[i]) * f64::from(mono[i + lag]))
                        .sum::<f64>()
                        / mono.len() as f64;
                    corr.abs()
                };
                norm(a)
                    .partial_cmp(&norm(b))
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
            .expect("lag range non-empty");
        let peak_corr = {
            let corr: f64 = (0..mono.len() - best_lag)
                .map(|i| f64::from(mono[i]) * f64::from(mono[i + best_lag]))
                .sum::<f64>()
                / mono.len() as f64;
            corr.abs()
        };
        assert!(
            peak_corr > energy * 0.5,
            "the captured stream must be periodic, not noise (period {} frames, corr {peak_corr} vs energy {energy})",
            best_lag
        );
    }

    // Live-PipeWire integration: feeds a tone with `pw-cat` and captures it
    // from a real loopback source. Gated behind `--ignored` so a plain
    // `cargo test` stays silent and offline.
    #[test]
    #[ignore]
    fn captures_frames_from_loopback_signal() {
        if !pipewire_available() {
            eprintln!("skip: PipeWire daemon unreachable in this environment");
            return;
        }
        for prog in ["pw-cli", "pw-loopback", "pw-cat"] {
            if !command_available(prog) {
                eprintln!("skip: required tool '{prog}' not found");
                return;
            }
        }

        let uniq = std::process::id();
        let sink_name = format!("carmnull_{uniq}");
        let loop_name = format!("carmloop_{uniq}");
        let sink_node = format!("input.{loop_name}");
        let source_node = format!("output.{loop_name}");

        // Leave a deterministic target to monitor and feed.
        let sink_created = std::process::Command::new("pw-cli")
            .args([
                "create-node",
                "adapter",
                &format!(
                    "{{ factory.name=support.null-audio-sink, node.name={sink_name}, \
                     media.class=Audio/Sink, audio.position=[FL FR] }}"
                ),
            ])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .map(|s| s.success())
            .unwrap_or(false);
        if !sink_created {
            eprintln!("skip: could not create a null-audio-sink node");
            return;
        }

        let mut loopback = std::process::Command::new("pw-loopback")
            .args(["--playback", &sink_name, "-n", &loop_name])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .expect("pw-loopback must spawn");

        // Wait for the loopback's source node to appear.
        let source = {
            let mut found = None;
            for _ in 0..30 {
                std::thread::sleep(Duration::from_millis(100));
                if let Ok(Some(device)) = find_node(&source_node) {
                    found = Some(device);
                    break;
                }
            }
            found
        };
        let Some(source) = source else {
            eprintln!("skip: loopback source node never appeared");
            let _ = loopback.kill();
            let _ = loopback.wait();
            return;
        };

        // Feed the known tone into the loopback sink's input side.
        let tone_path = std::env::temp_dir().join(format!("carma_tone_{uniq}.wav"));
        write_tone_wav(&tone_path, 5);
        let player = std::process::Command::new("pw-cat")
            .args([
                "--playback",
                "--target",
                &sink_node,
                tone_path.to_str().unwrap(),
            ])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .expect("pw-cat must spawn");

        let mut ausrc = PipeWireAudioSource::new(&source).expect("source must connect");
        assert_eq!(ausrc.sample_rate(), 48_000);
        assert_eq!(ausrc.channels(), 2);

        // Receive at least one non-empty frame block from the loopback.
        let mut buf = [0.0f32; 1024 * 2];
        let mut received = 0usize;
        let deadline = std::time::Instant::now() + Duration::from_secs(4);
        while received == 0 && std::time::Instant::now() < deadline {
            received = ausrc.read(&mut buf);
        }
        assert!(
            received > 0,
            "expected non-empty frames from the loopback signal"
        );
        // Samples must stay in the transportable range.
        assert!(buf[..received * 2].iter().all(|x| x.abs() <= 1.0));
        // The fed tone should be audible, not silent.
        let peak = buf[..received * 2]
            .iter()
            .map(|x| x.abs())
            .fold(0.0f32, f32::max);
        assert!(
            peak > 1e-3,
            "loopback capture should carry the injected tone"
        );

        drop(player);
        let _ = loopback.kill();
        let _ = loopback.wait();
        let _ = std::fs::remove_file(&tone_path);
    }

    #[test]
    fn derives_monitor_for_sinks_without_explicit_monitor_nodes() {
        let sink = Device {
            id: 42,
            name: "alsa_output.usb".into(),
            key: "alsa:acp:usb:playback".into(),
            description: "Scarlett Solo USB".into(),
            direction: Direction::Output,
            kind: DeviceKind::Hardware,
            hardware_channels: vec![1, 2],
            monitor_of: None,
        };
        let entries = vec![SnapshotEntry {
            registry_id: 42,
            device: sink,
            media_class: "Audio/Sink".into(),
        }];

        let devices = visible_devices(&entries);
        assert_eq!(devices.len(), 2, "sink plus its derived monitor");
        let monitor = devices
            .iter()
            .find(|d| d.kind == DeviceKind::Monitor)
            .expect("every sink gets a monitor capture device");
        assert_eq!(monitor.id, 42, "monitor targets the sink node");
        assert_eq!(monitor.name, "alsa_output.usb.monitor");
        assert_eq!(monitor.key, "alsa_output.usb.monitor");
        assert_eq!(monitor.description, "system: Scarlett Solo USB (monitor)");
        assert_eq!(monitor.direction, Direction::Input);
        assert_eq!(monitor.hardware_channels, vec![1, 2]);
        assert_eq!(monitor.monitor_of.as_deref(), Some("alsa:acp:usb:playback"));
    }

    #[test]
    fn explicit_monitor_node_replaces_the_derived_one() {
        let sink = Device {
            id: 42,
            name: "alsa_output.usb".into(),
            key: "alsa:acp:usb:playback".into(),
            description: "Scarlett Solo USB".into(),
            direction: Direction::Output,
            kind: DeviceKind::Hardware,
            hardware_channels: vec![1, 2],
            monitor_of: None,
        };
        let monitor = Device {
            id: 43,
            name: "alsa_output.usb.monitor".into(),
            key: "alsa_output.usb.monitor".into(),
            description: "system: Scarlett Solo USB (monitor)".into(),
            direction: Direction::Input,
            kind: DeviceKind::Monitor,
            hardware_channels: vec![1, 2],
            monitor_of: None,
        };
        let entries = vec![
            SnapshotEntry {
                registry_id: 42,
                device: sink,
                media_class: "Audio/Sink".into(),
            },
            SnapshotEntry {
                registry_id: 43,
                device: monitor,
                media_class: "Audio/Source".into(),
            },
        ];

        let devices = visible_devices(&entries);
        let monitors: Vec<&Device> = devices
            .iter()
            .filter(|d| d.kind == DeviceKind::Monitor)
            .collect();
        assert_eq!(monitors.len(), 1, "no duplicate derived monitor");
        assert_eq!(monitors[0].id, 43);
        assert_eq!(
            monitors[0].monitor_of.as_deref(),
            Some("alsa:acp:usb:playback")
        );
    }

    #[test]
    fn sample_ring_round_trips_wraps_and_rejects_overflow() {
        let ring = SampleRing::new(8);
        assert!(ring.push_all(&[1.0, 2.0, 3.0, 4.0, 5.0, 6.0]));
        assert!(!ring.push_all(&[7.0, 8.0, 9.0]), "must reject overflow");
        let mut out = [0.0f32; 4];
        assert_eq!(ring.pop_frames(&mut out, 2), 2);
        assert_eq!(out, [1.0, 2.0, 3.0, 4.0]);

        // Wrap around the ring boundary.
        assert!(ring.push_all(&[7.0, 8.0, 9.0, 10.0]));
        let mut popped = Vec::new();
        let n = ring.pop_into(10, |_i, s| popped.push(s));
        assert_eq!(n, 6);
        assert_eq!(popped, vec![5.0, 6.0, 7.0, 8.0, 9.0, 10.0]);
    }

    #[test]
    fn capture_channel_map_routes_mono_channel_2_to_left_with_right_silent() {
        let to_bytes =
            |vals: &[f32]| -> Vec<u8> { vals.iter().flat_map(|v| v.to_le_bytes()).collect() };
        let mono_ch2 = CaptureChannelMap::from_hardware_channels(&[2]);
        assert_eq!(mono_ch2.stream_channels, 2);
        assert_eq!(mono_ch2.map_bytes(&to_bytes(&[0.1, 0.9]), 0), (0.9, 0.0));

        let stereo = CaptureChannelMap::from_hardware_channels(&[1, 2]);
        assert_eq!(stereo.stream_channels, 2);
        assert_eq!(stereo.map_bytes(&to_bytes(&[0.1, 0.9]), 0), (0.1, 0.9));

        let high_pair = CaptureChannelMap::from_hardware_channels(&[3, 4]);
        assert_eq!(high_pair.stream_channels, 4);
        assert_eq!(
            high_pair.map_bytes(&to_bytes(&[0.1, 0.2, 0.3, 0.4]), 0),
            (0.3, 0.4)
        );
        // Out-of-bounds offset never panics; yields silence.
        assert_eq!(high_pair.map_bytes(&to_bytes(&[0.1]), 16), (0.0, 0.0));
    }
}
