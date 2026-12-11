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
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Mutex, OnceLock};
use std::time::Duration;

use interfaces::{AudioSource, OutputSink, CHANNELS, QUANTUM, SAMPLE_RATE};

use pipewire as pw;

/// Maximum samples buffered before the newest block overwrites the oldest.
/// Roughly a second of stereo audio at 48 kHz; keeps the worker bounded while
/// the consumer catches up. Underrun handling is refined in the robustness
/// ticket.
const RING_CAPACITY: usize = 48_000 * CHANNELS;

/// Which way audio flows through a device node: a capture source or playback
/// sink.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    Input,
    Output,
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
    /// Hardware channel indices the node exposes (1-based, e.g. stereo is
    /// `[1, 2]`). Derived from the negotiated channel positions; unresolvable
    /// nodes fall back to `1..=count`.
    pub hardware_channels: Vec<u32>,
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

/// Connects `stream` to the given node in `direction` at 48 kHz stereo F32LE.
/// Serializes the `EnumFormat` pod here so the serialized bytes stay alive for
/// the duration of the call (PipeWire's `connect` takes a slice of pod
/// references into them).
fn wire_stream(
    stream: &pw::stream::Stream,
    device_id: u32,
    direction: pw::spa::utils::Direction,
) -> Result<(), String> {
    let mut audio_info = pw::spa::param::audio::AudioInfoRaw::new();
    audio_info.set_format(pw::spa::param::audio::AudioFormat::F32LE);
    audio_info.set_rate(SAMPLE_RATE);
    audio_info.set_channels(CHANNELS as u32);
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
/// object lives here.
struct SessionShared {
    entries: Vec<SnapshotEntry>,
    subscribers: Vec<crossbeam_channel::Sender<DeviceChange>>,
}

/// A command a caller posts to the session to open or close a stream; the
/// worker drains the queue on its periodic timer and executes on its loop.
enum StreamCommand {
    ConnectCapture {
        id: u64,
        device: Device,
        fifo: Arc<Mutex<VecDeque<f32>>>,
        ready: mpsc::Sender<Result<(), String>>,
    },
    ConnectPlayback {
        id: u64,
        device: Device,
        rx: crossbeam_channel::Receiver<Vec<f32>>,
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
                        let direction = if media_class == "Audio/Sink" {
                            Direction::Output
                        } else {
                            Direction::Input
                        };
                        let count =
                            channels_from_format(props.get(*pw::keys::FORMAT_DSP).unwrap_or(""));
                        // Stable hot-swap identity: object.path when present
                        // (port-independent), else the node name.
                        let key = props.get("object.path").unwrap_or("").to_string();
                        let key = if key.is_empty() { name.clone() } else { key };
                        let device = Device {
                            id: obj.id,
                            name,
                            key,
                            description,
                            direction,
                            // Best-effort channel positions from the
                            // `audio.position` prop (e.g. "FL FR"); fall back
                            // to `1..=count` when unresolvable.
                            hardware_channels: channel_indices(
                                props.get("audio.position").unwrap_or(""),
                                count,
                            ),
                        };
                        let change = DeviceChange::Added(device.clone());
                        let mut s = reg_shared_add.lock().unwrap();
                        if s.entries.iter().any(|e| e.registry_id == obj.id) {
                            return;
                        }
                        s.entries.push(SnapshotEntry {
                            registry_id: obj.id,
                            device,
                            media_class,
                        });
                        for sub in &s.subscribers {
                            let _ = sub.try_send(change.clone());
                        }
                    })
                    .global_remove(move |gid| {
                        let mut s = reg_shared_remove.lock().unwrap();
                        if let Some(pos) = s.entries.iter().position(|e| e.registry_id == gid) {
                            let entry = s.entries.remove(pos);
                            for sub in &s.subscribers {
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
                                fifo,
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
                                    let fifo_cb = Arc::clone(&fifo);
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
                                            let n_samples = data.chunk().size() as usize
                                                / std::mem::size_of::<f32>();
                                            let Some(bytes) = data.data() else {
                                                return;
                                            };
                                            let mut fifo = fifo_cb.lock().unwrap();
                                            for i in 0..n_samples {
                                                let start = i * std::mem::size_of::<f32>();
                                                let end = start + std::mem::size_of::<f32>();
                                                let arr: [u8; 4] =
                                                    bytes[start..end].try_into().unwrap();
                                                let sample = f32::from_le_bytes(arr);
                                                if fifo.len() >= RING_CAPACITY {
                                                    fifo.pop_front();
                                                }
                                                fifo.push_back(sample);
                                            }
                                        })
                                        .register();
                                    wire_stream(
                                        &stream,
                                        device.id,
                                        pw::spa::utils::Direction::Input,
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
                                rx,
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
                                    let rx_cb = rx;
                                    // Blocks dequeued from the engine channel
                                    // but not yet consumed by a process cycle:
                                    // a block can straddle a cycle boundary
                                    // and its tail must continue next cycle.
                                    let mut leftover = Vec::<f32>::new();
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
                                                    let mut i = 0usize;
                                                    loop {
                                                        if leftover.is_empty() {
                                                            match rx_cb.try_recv() {
                                                                Ok(block) => leftover = block,
                                                                Err(_) => break,
                                                            }
                                                        }
                                                        if leftover.is_empty() {
                                                            break;
                                                        }
                                                        let take =
                                                            (n_samples - i).min(leftover.len());
                                                        for sample in leftover.drain(..take) {
                                                            let start =
                                                                i * std::mem::size_of::<f32>();
                                                            slice[start
                                                                ..start
                                                                    + std::mem::size_of::<f32>()]
                                                                .copy_from_slice(
                                                                    &sample.to_le_bytes(),
                                                                );
                                                            i += 1;
                                                        }
                                                        if i >= n_samples {
                                                            break;
                                                        }
                                                    }
                                                    while i < n_samples {
                                                        let start = i * std::mem::size_of::<f32>();
                                                        slice[start
                                                            ..start + std::mem::size_of::<f32>()]
                                                            .copy_from_slice(&0.0f32.to_le_bytes());
                                                        i += 1;
                                                    }
                                                    i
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
    pub fn subscribe() -> Result<crossbeam_channel::Receiver<DeviceChange>, AudioIoError> {
        let session = Self::global()?;
        let (tx, rx) = crossbeam_channel::bounded::<DeviceChange>(128);
        session.shared.lock().unwrap().subscribers.push(tx);
        Ok(rx)
    }
}

/// How many session worker threads have been started so far; a stable value
/// across repeated queries shows they reuse the running session.
pub fn session_start_count() -> u64 {
    SESSION_START_COUNT.load(Ordering::Relaxed)
}

/// Lists the available capture (`Audio/Source`) nodes currently on the graph.
/// Reads the session's cached snapshot; fails only when the daemon cannot be
/// reached ([`AudioIoError::PipeWire`]).
pub fn list_capture_devices() -> Result<Vec<Device>, AudioIoError> {
    let session = PipeWireSession::global()?;
    let shared = session.shared.lock().unwrap();
    Ok(shared
        .entries
        .iter()
        .filter(|e| e.media_class == "Audio/Source")
        .map(|e| e.device.clone())
        .collect())
}

/// Lists every input and output node the session currently sees, inputs first
/// then outputs, so a command can present the full device surface.
pub fn list_devices() -> Result<Vec<Device>, AudioIoError> {
    let session = PipeWireSession::global()?;
    let mut all: Vec<Device> = session
        .shared
        .lock()
        .unwrap()
        .entries
        .iter()
        .filter(|e| e.media_class == "Audio/Source" || e.media_class == "Audio/Sink")
        .map(|e| e.device.clone())
        .collect();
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
    let nodes: Vec<Device> = session
        .shared
        .lock()
        .unwrap()
        .entries
        .iter()
        .map(|e| e.device.clone())
        .collect();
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
    fifo: Arc<Mutex<VecDeque<f32>>>,
    channels: usize,
    sample_rate: u32,
    session: Arc<PipeWireSession>,
    stream_id: u64,
}

impl PipeWireAudioSource {
    /// Opens a capture stream on the shared session for `device` and starts
    /// streaming. Fails if the PipeWire daemon is unreachable or the
    /// connection cannot be established.
    pub fn new(device: &Device) -> Result<Self, AudioIoError> {
        let session = PipeWireSession::global()?;
        let fifo = Arc::new(Mutex::new(VecDeque::with_capacity(RING_CAPACITY)));
        let (ready_tx, ready_rx) = mpsc::channel::<Result<(), String>>();
        let stream_id = session.next_stream_id.fetch_add(1, Ordering::Relaxed);
        session.post(StreamCommand::ConnectCapture {
            id: stream_id,
            device: device.clone(),
            fifo: Arc::clone(&fifo),
            ready: ready_tx,
        });

        match ready_rx.recv_timeout(Duration::from_secs(5)) {
            Ok(Ok(())) => {}
            Ok(Err(e)) => return Err(AudioIoError::PipeWire(e)),
            Err(_) => return Err(AudioIoError::Timeout),
        }

        Ok(Self {
            fifo,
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
        let mut fifo = self.fifo.lock().unwrap();
        let max_frames = out.len() / self.channels;
        let available = fifo.len() / self.channels;
        let frames = available.min(max_frames);
        if frames == 0 {
            // Backpressure: no frames ready yet. Sleep WITHOUT holding the
            // FIFO lock: the PipeWire process callback (real-time thread) must
            // lock the same FIFO to push new samples, and a lock held across a
            // sleep starves that callback and stalls capture.
            drop(fifo);
            std::thread::sleep(Duration::from_millis(1));
            return 0;
        }
        for slot in out[..frames * self.channels].iter_mut() {
            *slot = fifo.pop_front().unwrap();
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
/// bounded, lock-free channel, and the shared session worker's process
/// callback drains it on the graph's real-time thread (underruns fill with
/// silence). The real-time callback never blocks: it only takes what the
/// channel can hand over immediately (`try_recv`), padding any shortfall with
/// silence, so producer contention cannot stall the audio thread.
pub struct PipeWireOutputSink {
    tx: Option<crossbeam_channel::Sender<Vec<f32>>>,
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
        // Bounded crossbeam channel: a non-blocking `try_send`/`try_recv` pair
        // moves whole interleaved blocks between the engine thread and the
        // graph's real-time callback without ever blocking the callback.
        // Capacity is around a second of stereo audio at the streaming quantum.
        const RING_BLOCKS: usize = RING_CAPACITY / (QUANTUM as usize * CHANNELS);
        let (tx, rx) = crossbeam_channel::bounded::<Vec<f32>>(RING_BLOCKS);

        let session = PipeWireSession::global()?;
        let (ready_tx, ready_rx) = mpsc::channel::<Result<(), String>>();
        let stream_id = session.next_stream_id.fetch_add(1, Ordering::Relaxed);
        session.post(StreamCommand::ConnectPlayback {
            id: stream_id,
            device: device.clone(),
            rx,
            ready: ready_tx,
        });

        match ready_rx.recv_timeout(Duration::from_secs(5)) {
            Ok(Ok(())) => {}
            Ok(Err(e)) => return Err(AudioIoError::PipeWire(e)),
            Err(_) => return Err(AudioIoError::Timeout),
        }

        Ok(Self {
            tx: Some(tx),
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
        // Enqueue the whole block at once; if the bounded channel is full the
        // block is dropped (reported as zero accepted frames), which the
        // caller treats as an underrun rather than a partial write.
        match self.tx.as_ref().unwrap().try_send(buf.to_vec()) {
            Ok(()) => {
                self.played += frames as u64;
                frames
            }
            Err(_) => 0,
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
        let changes = PipeWireSession::subscribe().expect("subscribe to change events");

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
}
