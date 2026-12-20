//! Compressed-format encoding for offline render output: an ogg (vorbis)
//! recorder and an mp3 (LAME) recorder, both fed from the same interleaved
//! `f32` windows the WAV recorder takes and both deterministic — an
//! identical invocation produces byte-identical files (a `Recorder` sink per
//! format, so the render driver swaps formats behind its existing
//! `RecorderFactory` seam).
//!
//! Fixed encoder defaults, no knobs: vorbis quality 0.6; LAME 48 kHz streamed
//! as CBR 128 kbps stereo at LAME's default quality. The ogg output's vorbis
//! encoder seeds its Ogg stream serial from the wall clock, so the ogg
//! recorder rewrites every page's serial to a fixed constant and recomputes
//! the page checksum before writing the file — that is what makes reruns
//! byte-identical per encoder version.

#![forbid(unsafe_code)]

use std::fmt::Debug;
use std::fs::File;
use std::io::{self, Write};
use std::path::Path;

use interfaces::{Recorder, RecorderError};

/// The fixed serial every rendered ogg stream carries from the 24-bit WAV
/// stream (`0x4341524d` spells "CARM" in ASCII, little-endian).
const OGG_SERIAL: u32 = 0x4341_524d;
/// The `f64` scale for f32 → i16 without clipping (-1.0..=1.0 → i16::MIN..?).
const I16_SCALE: f64 = 32_767.0;

/// The Ogg page CRC table (polynomial 0x04c11db7), generated like libogg's:
/// `t[byte]` is what one input byte adds to a running remainder. Built once
/// per process; every streamed page reuses it.
fn crc_table() -> &'static [u32; 256] {
    static TABLE: std::sync::OnceLock<[u32; 256]> = std::sync::OnceLock::new();
    TABLE.get_or_init(|| {
        let mut t = [0u32; 256];
        for i in 0..256u32 {
            let mut r = i << 24;
            for _ in 0..8 {
                r = if r & 0x8000_0000 != 0 {
                    (r << 1) ^ 0x04c1_1db7
                } else {
                    r << 1
                };
            }
            t[i as usize] = r;
        }
        t
    })
}

/// The CRC-32 libogg uses for page checksums: polynomial 0x04c11db7, no
/// reflection, no final XOR, over the page with the 4-byte checksum field
/// zeroed.
fn ogg_crc(page: &[u8]) -> u32 {
    let t = crc_table();
    let mut crc = 0u32;
    for (i, &b) in page.iter().enumerate() {
        let byte = if (22..26).contains(&i) { 0 } else { b };
        crc = (crc << 8) ^ t[(((crc >> 24) & 0xff) as u8 ^ byte) as usize];
    }
    crc
}

/// Rewrites one complete Ogg page's serial field to `serial` and recomputes
/// its checksum, in place.
fn fix_ogg_page(page: &mut [u8], serial: u32) {
    page[14..18].copy_from_slice(&serial.to_le_bytes());
    page[22..26].copy_from_slice(&0u32.to_le_bytes());
    let crc = ogg_crc(page);
    page[22..26].copy_from_slice(&crc.to_le_bytes());
}

/// Appends encoder output to `pending`, fixes the serial and checksum of every
/// complete page now available, writes those pages straight to `writer`, and
/// keeps only any trailing partial page. Memory stays bounded by one page.
fn write_ogg_pages(
    writer: &mut dyn Write,
    pending: &mut Vec<u8>,
    bytes: &[u8],
) -> Result<(), RecorderError> {
    pending.extend_from_slice(bytes);
    let mut pos = 0usize;
    while pos + 27 <= pending.len() && &pending[pos..pos + 4] == b"OggS" {
        let nsegs = pending[pos + 26] as usize;
        let seg_end = pos + 27 + nsegs;
        if seg_end > pending.len() {
            break;
        }
        let body: usize = pending[pos + 27..seg_end].iter().map(|&s| s as usize).sum();
        let end = seg_end + body;
        if end > pending.len() {
            break;
        }
        let page = &mut pending[pos..end];
        fix_ogg_page(page, OGG_SERIAL);
        writer.write_all(page).map_err(map_io_err)?;
        pos = end;
    }
    if pos > 0 {
        pending.drain(..pos);
    }
    Ok(())
}

/// A message to the ogg encoder thread: encode and write one PCM window, or
/// flush the stream and close it, with a synchronous ack carrying the result.
enum OggMsg {
    Push(
        Vec<i16>,
        std::sync::mpsc::SyncSender<Result<(), RecorderError>>,
    ),
    Finish(std::sync::mpsc::SyncSender<Result<(), RecorderError>>),
}

/// Runs the vorbis encoder on its own thread (the C handle is not `Send`, and
/// sending one PCM window at a time with an ack keeps the recorder `Send` and
/// memory bounded while pages still stream straight to the file).
fn ogg_worker(
    mut writer: Box<dyn Write + Send>,
    init_tx: std::sync::mpsc::SyncSender<Result<(), RecorderError>>,
    rx: std::sync::mpsc::Receiver<OggMsg>,
) {
    let mut encoder = match vorbis::Encoder::new(
        2,
        u64::from(interfaces::SAMPLE_RATE),
        vorbis::VorbisQuality::Quality,
    ) {
        Ok(e) => {
            let _ = init_tx.send(Ok(()));
            e
        }
        Err(e) => {
            let _ = init_tx.send(Err(RecorderError::Io(format!("vorbis init failed: {e:?}"))));
            return;
        }
    };
    let mut pending: Vec<u8> = Vec::new();
    while let Ok(msg) = rx.recv() {
        match msg {
            OggMsg::Push(pcm, ack) => {
                let res = encoder
                    .encode(&pcm)
                    .map_err(|e| RecorderError::Io(format!("vorbis encode failed: {e:?}")))
                    .and_then(|bytes| write_ogg_pages(writer.as_mut(), &mut pending, &bytes));
                let failed = res.is_err();
                let _ = ack.send(res);
                if failed {
                    break;
                }
            }
            OggMsg::Finish(ack) => {
                let res = encoder
                    .flush()
                    .map_err(|e| RecorderError::Io(format!("vorbis flush failed: {e:?}")))
                    .and_then(|tail| {
                        write_ogg_pages(writer.as_mut(), &mut pending, &tail)?;
                        if !pending.is_empty() {
                            return Err(RecorderError::Io(format!(
                                "vorbis flush ended mid-page ({} trailing bytes)",
                                pending.len()
                            )));
                        }
                        writer.flush().map_err(map_io_err)
                    });
                let _ = ack.send(res);
                break;
            }
        }
    }
}

/// An ogg/vorbis recorder. Encodes each interleaved f32 window as it arrives
/// and writes every complete page immediately (rewriting the encoder's
/// time-seeded serial and recomputing the page checksum), so memory stays
/// bounded by one page regardless of render length. A write failure surfaces
/// as a `Recorder` error so the render driver removes the partial file
/// exactly like the take path.
pub struct OggRecorder {
    sender: Option<std::sync::mpsc::SyncSender<OggMsg>>,
    worker: Option<std::thread::JoinHandle<()>>,
    pushed_frames: u64,
    finalized: bool,
}

impl Debug for OggRecorder {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OggRecorder")
            .field("closed", &self.sender.is_none())
            .field("finalized", &self.finalized)
            .finish()
    }
}

impl OggRecorder {
    /// Opens the target file for ogg output.
    pub fn open(path: &Path) -> Result<Self, RecorderError> {
        let file = File::create(path).map_err(|e| RecorderError::Io(e.to_string()))?;
        Self::from_writer(io::BufWriter::new(file))
    }

    /// Opens over an arbitrary writer so tests can inject failing writers.
    pub fn from_writer<W: Write + Send + 'static>(writer: W) -> Result<Self, RecorderError> {
        let (init_tx, init_rx) = std::sync::mpsc::sync_channel(1);
        let (tx, rx) = std::sync::mpsc::sync_channel(1);
        let worker = std::thread::spawn(move || ogg_worker(Box::new(writer), init_tx, rx));
        let init = init_rx
            .recv()
            .unwrap_or_else(|_| Err(RecorderError::Io("vorbis worker exited".into())));
        if let Err(e) = init {
            let _ = worker.join();
            return Err(e);
        }
        Ok(Self {
            sender: Some(tx),
            worker: Some(worker),
            pushed_frames: 0,
            finalized: false,
        })
    }
}

impl Recorder for OggRecorder {
    fn push(&mut self, buf: &[f32]) -> Result<(), RecorderError> {
        if self.finalized {
            return Err(RecorderError::AlreadyFinalized);
        }
        if !buf.len().is_multiple_of(2) {
            return Err(RecorderError::Misaligned);
        }
        let pcm: Vec<i16> = buf
            .iter()
            .map(|&s| (f64::from(s).clamp(-1.0, 1.0) * I16_SCALE).floor() as i16)
            .collect();
        let (ack_tx, ack_rx) = std::sync::mpsc::sync_channel(1);
        let sender = self
            .sender
            .as_ref()
            .ok_or_else(|| RecorderError::Io("encoder already closed".into()))?;
        sender
            .send(OggMsg::Push(pcm, ack_tx))
            .map_err(|_| RecorderError::Io("vorbis worker stopped".into()))?;
        ack_rx
            .recv()
            .map_err(|_| RecorderError::Io("vorbis worker stopped".into()))??;
        self.pushed_frames += (buf.len() / 2) as u64;
        Ok(())
    }

    fn finalize(&mut self) -> Result<(), RecorderError> {
        if self.finalized {
            return Err(RecorderError::AlreadyFinalized);
        }
        let res = match self.sender.take() {
            Some(sender) => {
                let (ack_tx, ack_rx) = std::sync::mpsc::sync_channel(1);
                match sender.send(OggMsg::Finish(ack_tx)) {
                    Ok(()) => ack_rx
                        .recv()
                        .unwrap_or_else(|_| Err(RecorderError::Io("vorbis worker stopped".into()))),
                    Err(_) => Err(RecorderError::Io("vorbis worker stopped".into())),
                }
            }
            None => Err(RecorderError::Io("encoder already closed".into())),
        };
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
        res?;
        self.finalized = true;
        Ok(())
    }

    fn frames_written(&self) -> u64 {
        self.pushed_frames
    }
}

/// An mp3 (LAME) recorder. Encodes and writes each interleaved f32 window as
/// it arrives, then flushes the tail on `finalize`, keeping memory bounded per
/// window instead of buffering the whole stream.
pub struct Mp3Recorder {
    writer: Option<Box<dyn Write + Send>>,
    encoder: Option<mp3lame_encoder::Encoder>,
    scratch: Vec<u8>,
    pushed_frames: u64,
    finalized: bool,
}

impl Debug for Mp3Recorder {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Mp3Recorder")
            .field("scratch_bytes", &self.scratch.len())
            .field("finalized", &self.finalized)
            .finish()
    }
}

/// Reserves at least `needed` spare bytes in `v`; `encode_to_vec` and
/// `flush_to_vec` write into `spare_capacity_mut()` and panic-free crash if
/// the spare capacity is too small.
fn ensure_spare(v: &mut Vec<u8>, needed: usize) {
    let spare = v.capacity() - v.len();
    if spare < needed {
        v.reserve(needed - spare);
    }
}

impl Mp3Recorder {
    /// Opens the target file for mp3 output.
    pub fn open(path: &Path) -> Result<Self, RecorderError> {
        let file = File::create(path).map_err(|e| RecorderError::Io(e.to_string()))?;
        Self::from_writer(io::BufWriter::new(file))
    }

    /// Opens over an arbitrary writer so tests can inject failing writers.
    pub fn from_writer<W: Write + Send + 'static>(writer: W) -> Result<Self, RecorderError> {
        use mp3lame_encoder::{Bitrate, Builder, Mode};
        let builder = Builder::new().ok_or_else(|| RecorderError::Io("LAME init failed".into()))?;
        let encoder = builder
            .with_sample_rate(interfaces::SAMPLE_RATE)
            .map_err(|e| RecorderError::Io(format!("LAME sample rate rejected: {e}")))?;
        let encoder = encoder
            .with_num_channels(2)
            .map_err(|e| RecorderError::Io(format!("LAME channels rejected: {e}")))?;
        // Fixed defaults, no knobs: CBR 128 kbps joint stereo, LAME's
        // quality-5 default, 48 kHz in.
        let encoder = encoder
            .with_brate(Bitrate::Kbps128)
            .map_err(|e| RecorderError::Io(format!("LAME bitrate rejected: {e}")))?;
        let encoder = encoder
            .with_mode(Mode::JointStereo)
            .map_err(|e| RecorderError::Io(format!("LAME mode rejected: {e}")))?;
        let encoder = encoder
            .with_to_write_vbr_tag(false)
            .map_err(|e| RecorderError::Io(format!("LAME tag rejected: {e}")))?;
        let encoder = encoder
            .build()
            .map_err(|e| RecorderError::Io(format!("LAME init failed: {e}")))?;
        Ok(Self {
            writer: Some(Box::new(writer)),
            encoder: Some(encoder),
            scratch: Vec::new(),
            pushed_frames: 0,
            finalized: false,
        })
    }
}

impl Recorder for Mp3Recorder {
    fn push(&mut self, buf: &[f32]) -> Result<(), RecorderError> {
        if self.finalized {
            return Err(RecorderError::AlreadyFinalized);
        }
        if !buf.len().is_multiple_of(2) {
            return Err(RecorderError::Misaligned);
        }
        self.scratch.clear();
        ensure_spare(&mut self.scratch, buf.len() * 5 / 4 + 7200);
        let enc = self
            .encoder
            .as_mut()
            .ok_or_else(|| RecorderError::Io("encoder already finalized".into()))?;
        enc.encode_to_vec(mp3lame_encoder::InterleavedPcm(buf), &mut self.scratch)
            .map_err(|e| RecorderError::Io(format!("LAME encode failed: {e}")))?;
        if let Some(w) = self.writer.as_mut() {
            w.write_all(&self.scratch).map_err(map_io_err)?;
        }
        self.pushed_frames += (buf.len() / 2) as u64;
        Ok(())
    }

    fn finalize(&mut self) -> Result<(), RecorderError> {
        if self.finalized {
            return Err(RecorderError::AlreadyFinalized);
        }
        if let Some(mut enc) = self.encoder.take() {
            self.scratch.clear();
            ensure_spare(&mut self.scratch, 7200);
            enc.flush_to_vec::<mp3lame_encoder::FlushNoGap>(&mut self.scratch)
                .map_err(|e| RecorderError::Io(format!("LAME flush failed: {e}")))?;
            if let Some(w) = self.writer.as_mut() {
                w.write_all(&self.scratch).map_err(map_io_err)?;
            }
        }
        if let Some(w) = self.writer.as_mut() {
            w.flush().map_err(map_io_err)?;
        }
        self.finalized = true;
        Ok(())
    }

    fn frames_written(&self) -> u64 {
        self.pushed_frames
    }
}

fn map_io_err(e: io::Error) -> RecorderError {
    if e.kind() == io::ErrorKind::StorageFull {
        RecorderError::DiskFull(e.to_string())
    } else {
        RecorderError::Io(e.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    fn stereo_sine(frames: usize) -> Vec<f32> {
        let mut v = Vec::with_capacity(frames * 2);
        for i in 0..frames {
            let s = (i as f32 / 48_000.0 * std::f32::consts::TAU * 440.0).sin() * 0.5;
            v.push(s);
            v.push(s);
        }
        v
    }

    fn encoded_ogg(frames: usize) -> Vec<u8> {
        let buf = Arc::new(std::sync::Mutex::new(Vec::new()));
        let mut r = OggRecorder::from_writer(SharedBuf(Arc::clone(&buf))).unwrap();
        let samples = stereo_sine(frames);
        r.push(&samples).unwrap();
        r.finalize().unwrap();
        let mut guard = buf.lock().unwrap();
        std::mem::take(&mut *guard)
    }

    fn encoded_mp3(frames: usize) -> Vec<u8> {
        let buf = Arc::new(std::sync::Mutex::new(Vec::new()));
        let mut r = Mp3Recorder::from_writer(SharedBuf(Arc::clone(&buf))).unwrap();
        let samples = stereo_sine(frames);
        r.push(&samples).unwrap();
        r.finalize().unwrap();
        let mut guard = buf.lock().unwrap();
        std::mem::take(&mut *guard)
    }

    /// `Write` impl that appends into a shared `Vec`, so a recorder's output
    /// can be read back after `finalize`.
    #[derive(Clone)]
    struct SharedBuf(Arc<std::sync::Mutex<Vec<u8>>>);
    impl Write for SharedBuf {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(buf);
            Ok(buf.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn ogg_rerun_across_a_second_is_byte_identical() {
        let a = encoded_ogg(48_000);
        // The vendored encoder seeds its serial with srand(time(NULL)); wait
        // across a wall-clock second and prove the fix erases it.
        std::thread::sleep(std::time::Duration::from_millis(1100));
        let b = encoded_ogg(48_000);
        assert_eq!(a, b, "ogg reruns must be byte-identical per version");
        assert!(a.starts_with(b"OggS"));
    }

    #[test]
    fn ogg_decodes_with_symphonia() {
        let bytes = encoded_ogg(48_000);
        use symphonia::core::formats::probe::Hint;
        use symphonia::core::formats::FormatOptions;
        use symphonia::core::io::MediaSourceStream;
        use symphonia::core::meta::MetadataOptions;
        let mss = MediaSourceStream::new(Box::new(std::io::Cursor::new(bytes)), Default::default());
        let probed = symphonia::default::get_probe().probe(
            &Hint::new(),
            mss,
            FormatOptions::default(),
            MetadataOptions::default(),
        );
        assert!(probed.is_ok(), "symphonia must accept the ogg stream");
    }

    #[test]
    fn mp3_rerun_is_byte_identical_and_starts_with_a_frame_sync() {
        let a = encoded_mp3(48_000);
        let b = encoded_mp3(48_000);
        assert_eq!(a, b, "mp3 reruns must be byte-identical per version");
        assert!(a[0] == 0xFF && a[1] & 0xE0 == 0xE0, "MPEG frame sync");
    }

    #[test]
    fn write_error_surfaces_as_recorder_error() {
        struct FailAfter(usize);
        impl Write for FailAfter {
            fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
                if self.0 < buf.len() {
                    Err(std::io::Error::new(
                        std::io::ErrorKind::StorageFull,
                        "no space left on device",
                    ))
                } else {
                    self.0 -= buf.len();
                    Ok(buf.len())
                }
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let mut r = OggRecorder::from_writer(FailAfter(16)).unwrap();
        let res = r.push(&stereo_sine(48_000)).and_then(|_| r.finalize());
        assert!(res.is_err(), "a short writer must surface an error");

        let mut m = Mp3Recorder::from_writer(FailAfter(16)).unwrap();
        let res = m.push(&stereo_sine(48_000)).and_then(|_| m.finalize());
        assert!(res.is_err(), "a short writer must surface an error");
    }

    #[test]
    fn finalize_refuses_twice() {
        let mut r = OggRecorder::from_writer(Vec::new()).unwrap();
        r.finalize().unwrap();
        assert!(matches!(r.finalize(), Err(RecorderError::AlreadyFinalized)));
        let mut m = Mp3Recorder::from_writer(Vec::new()).unwrap();
        m.finalize().unwrap();
        assert!(matches!(m.finalize(), Err(RecorderError::AlreadyFinalized)));
    }
}
