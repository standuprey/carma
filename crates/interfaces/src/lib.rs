//! Declares the module traits only: the exchangeable boundaries between carma
//! modules, plus the shared streaming constants. Contains no logic — each
//! implementation lives in its own crate and is wired in `engine`.

#![forbid(unsafe_code)]

use std::path::Path;

use serde_json::Value;

/// Fixed in-process sample rate (Hz).
pub const SAMPLE_RATE: u32 = 48_000;
/// Fixed streaming quantum (frames per audio block).
pub const QUANTUM: u32 = 1024;
/// Stereo channel count transported by every in-process source.
pub const CHANNELS: usize = 2;

/// A streaming audio capture source delivering interleaved blocks of
/// `channels()` f32 samples per frame, each in `[-1.0, 1.0]`.
pub trait AudioSource {
    fn sample_rate(&self) -> u32;
    fn channels(&self) -> usize;
    /// Copies up to `out.len() / self.channels()` frames, interleaved, into
    /// `out`. Returns the number of frames written, which may be fewer than
    /// requested (the source is paced in real time). A return of `0` means no
    /// frames are ready yet, not end-of-stream.
    fn read(&mut self, out: &mut [f32]) -> usize;
}

/// Retains and reads a JSON project document by dot+index path (e.g.
/// `tempo[0].bpm`). The document is the single source of routing truth; this
/// trait is the boundary every reader/writer of the project goes through.
pub trait Config {
    /// Resolves `path` (dot+index, e.g. `tempo[0].bpm`) and borrows the value,
    /// or `None` when the path does not exist.
    fn get(&self, path: &str) -> Option<&Value>;
    /// Writes `value` at `path`, creating missing path segments as needed.
    /// This mutates the in-memory document only; call [`Config::save`] to
    /// persist it. Dropping this before `save` loses the write.
    fn set(&mut self, path: &str, value: Value) -> Result<(), ConfigError>;
    /// Persists the in-memory document to its backing source.
    fn save(&self) -> Result<(), ConfigError>;
    /// The whole document, for callers that operate on the full file.
    fn root(&self) -> &Value;
}

/// A scheduled metronome beat on the sample timeline.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Beat {
    /// Frame position of the beat relative to the start of the timeline.
    pub frame: u64,
    /// True when this beat closes a bar (every `numerator`-th beat).
    pub is_downbeat: bool,
}

/// One `tempo` map entry: from beat `at_beat` onward the click uses a constant
/// `bpm` (so each segment has a fixed period `sample_rate × 60 / bpm`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TempoChange {
    /// Absolute beat index where this tempo takes effect.
    pub at_beat: u64,
    /// Beats per minute for this segment.
    pub bpm: f64,
}

/// One `meter` map entry: from beat `at_beat` onward a beat is a downbeat every
/// `numerator` beats, measured relative to the change beat itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MeterChange {
    /// Absolute beat index where this meter takes effect.
    pub at_beat: u64,
    /// Beats per bar for this segment.
    pub numerator: u32,
}

/// Sample-accurate beat scheduling. Beats are placed at a fixed period
/// (`sample_rate × 60 / bpm`); `numerator` decides which beats are downbeats.
pub trait Metronome {
    /// Beat period in frames for a bpm at a sample rate.
    fn beat_period(&self, bpm: f64, sample_rate: u32) -> f64;
    /// The first `count` beats starting at frame 0.
    fn beats(&self, bpm: f64, numerator: u32, sample_rate: u32, count: usize) -> Vec<Beat>;
}

/// Consumes an interleaved f32 frame stream for playback (e.g. the metronome
/// click routed to an output device). The concrete backend lives in `audio-io`.
pub trait OutputSink {
    fn sample_rate(&self) -> u32;
    fn channels(&self) -> usize;
    /// Plays an interleaved `buf` (frames `buf.len() / channels`) and returns
    /// the number of frames accepted.
    fn play(&mut self, buf: &[f32]) -> usize;
    /// Total frames accepted so far.
    fn frames_played(&self) -> u64;
}

/// A sample-accurate renderable on the engine's playback timeline. `render`
/// fills `out` (interleaved, `CHANNELS` channels) with the frames the source
/// produces for the window starting at `position` on the shared sample
/// timeline; frames outside any event render as silence. An implementation
/// only needs `position` to draw its window, which is what keeps beats
/// sample-accurate regardless of how the engine chunks the work. The
/// metronome click line is the first implementation; audio-track playback and
/// MIDI rendering are later implementations of the same boundary.
pub trait PlaybackSource {
    fn render(&mut self, position: u64, out: &mut [f32]);

    /// Remaining ring in frames reported by the source after its last
    /// rendered window; 0 for content-only sources. Offline rendering uses it
    /// to extend a natural-end range until a stateful instrument's tail has
    /// rung out.
    fn remaining_tail(&self) -> u64 {
        0
    }
}

/// A passive, sample-accurate timeline: a frame counter.
pub trait Clock {
    fn now(&self) -> u64;
    fn advance(&mut self, frames: u64);
    fn reset(&mut self);
}

/// Consumes an interleaved stereo f32 frame stream and persists it. Writing is
/// append-only until [`Recorder::finalize`] closes the stream and fixes its
/// header; [`Recorder::finalize`] must leave a valid file even on failure.
pub trait Recorder {
    fn push(&mut self, buf: &[f32]) -> Result<(), RecorderError>;
    fn finalize(&mut self) -> Result<(), RecorderError>;
    /// Number of frames fully written so far. Meaningful at any point; after
    /// a take that failed mid-write it reports exactly the frames whose bytes
    /// were accepted, so surfaced counts agree with the finalized header.
    fn frames_written(&self) -> u64;
}

/// Run state surfaced through the engine control facade.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EngineStatus {
    pub recording: bool,
    pub written_frames: u64,
}

/// The engine control facade. The only place external callers (the CLI) reach
/// the modules; the concrete wiring lives behind this trait.
pub trait Engine {
    /// Starts capturing into `out_path`. Recording runs asynchronously.
    fn start(&mut self, out_path: &Path) -> Result<(), EngineError>;
    /// Stops capture, joins the record thread and finalizes the output.
    fn stop(&mut self) -> Result<(), EngineError>;
    fn status(&self) -> EngineStatus;
}

#[derive(Debug, thiserror::Error)]
pub enum RecorderError {
    #[error("recorder io error: {0}")]
    Io(String),
    #[error("disk full: {0}")]
    DiskFull(String),
    #[error("recorder already finalized")]
    AlreadyFinalized,
    #[error("misaligned frame buffer")]
    Misaligned,
}

#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("config io error: {0}")]
    Io(String),
    #[error("invalid config path: {0}")]
    InvalidPath(String),
    #[error("invalid config value: {0}")]
    InvalidJson(String),
    #[error("config save error: {0}")]
    Save(String),
}

#[derive(Debug, thiserror::Error)]
pub enum EngineError {
    #[error("engine start failed: {0}")]
    Start(String),
    #[error("engine stop failed: {0}")]
    Stop(String),
}
