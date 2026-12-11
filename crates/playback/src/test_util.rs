//! Shared helpers for the crate's unit tests, compiled only under `test`.

use std::path::Path;

use config::FileConfig;

use crate::wav::WavSource;

/// Encodes interleaved samples into a WAV body in the given coding and
/// returns the full file bytes with a correct 44-byte header.
pub(crate) fn wav_bytes(
    format: u16,
    bits: u16,
    channels: u16,
    rate: u32,
    interleaved: &[f32],
) -> Vec<u8> {
    let block_align = channels * bits / 8;
    let byte_rate = rate * u32::from(block_align);
    let body_len = interleaved.len() * usize::from(bits / 8);
    let mut out = Vec::with_capacity(44 + body_len);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + body_len as u32).to_le_bytes());
    out.extend_from_slice(b"WAVE");
    out.extend_from_slice(b"fmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&format.to_le_bytes());
    out.extend_from_slice(&channels.to_le_bytes());
    out.extend_from_slice(&rate.to_le_bytes());
    out.extend_from_slice(&byte_rate.to_le_bytes());
    out.extend_from_slice(&block_align.to_le_bytes());
    out.extend_from_slice(&bits.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&(body_len as u32).to_le_bytes());
    for &s in interleaved {
        match (format, bits) {
            (1, 16) => {
                let v = (s.clamp(-1.0, 1.0) * 32_767.0) as i16;
                out.extend_from_slice(&v.to_le_bytes());
            }
            (1, 24) => {
                let v = (s.clamp(-1.0, 1.0) * 8_388_607.0) as i32;
                out.extend_from_slice(&v.to_le_bytes()[..3]);
            }
            (3, 32) => out.extend_from_slice(&s.to_le_bytes()),
            other => panic!("unsupported fixture coding {other:?}"),
        }
    }
    out
}

pub(crate) fn write_wav(path: &Path, bytes: &[u8]) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, bytes).unwrap();
}

pub(crate) fn temp_dir(label: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("carma_playback_{label}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// A constant stereo 24-bit 48k fixture, `frames` long at `value`.
pub(crate) fn constant24(
    dir: &std::path::Path,
    name: &str,
    frames: usize,
    value: f32,
) -> std::path::PathBuf {
    let path = dir.join(name);
    write_wav(
        &path,
        &wav_bytes(1, 24, 2, 48_000, &vec![value; frames * 2]),
    );
    path
}

/// The canonical clip project: one source, one track with one clip at 1 s
/// (282240000 ticks) of 2 s length, one Master bus to port "out-1".
pub(crate) fn project(source: &str) -> String {
    format!(
        r#"{{
  "sample_rate": 48000,
  "ticks_per_second": 282240000,
  "subdivisions_per_quarter_note": 960,
  "sources":[{{ "id": "src-1", "path": "{source}" }}],
  "tracks": [
    {{
      "id": "trk-1",
      "name": "Drums",
      "channel": {{ "gain": {{ "id": "g-1", "value": 0.8 }}, "output": {{ "bus": "bus-master" }} }},
      "clips": [
        {{
          "id": "clip-1",
          "position": {{ "audio": 282240000 }},
          "length": {{ "audio": 564480000 }},
          "content": {{ "type": "audio", "source": "src-1", "offset": 0 }}
        }}
      ]
    }}
  ],
  "buses": [
    {{ "id": "bus-master", "name": "Master", "channel": {{ "output": {{ "port": "out-1" }} }} }}
  ]
}}"#
    )
}

pub(crate) fn open(dir: &std::path::Path, source: &str) -> FileConfig {
    let path = dir.join("project.json");
    std::fs::write(&path, project(source)).unwrap();
    FileConfig::open(&path).unwrap()
}

/// The error string of a fallible result that must fail.
pub(crate) fn expect_err<T>(r: Result<T, String>, what: &str) -> String {
    match r {
        Ok(_) => panic!("{what} must fail"),
        Err(e) => e,
    }
}

/// Reads a WAV source through `WavSource` and collects `span` frames from
/// `first`, for assertions against the decoded content.
pub(crate) fn read_span(dir: &std::path::Path, source: &str, first: u64, span: usize) -> Vec<f32> {
    let mut wav = WavSource::open(&dir.join(source)).unwrap();
    let mut out = vec![0.0f32; span * 2];
    wav.read_frames(first, span, &mut out).unwrap();
    out
}

/// A document with one `playback.loops` array, plus empty track surface.
pub(crate) fn loops_doc(loops_json: &str) -> String {
    format!(
        r#"{{
  "sample_rate": 48000,
  "ticks_per_second": 282240000,
  "sources": [],
  "tracks": [],
  "buses": [],
  "playback": {{ "loops": {loops_json} }}
}}"#
    )
}

pub(crate) fn open_loops(loops_json: &str) -> FileConfig {
    let path = std::env::temp_dir().join(format!(
        "carma_playback_loops_{}_{}.json",
        loops_json.len(),
        std::process::id()
    ));
    std::fs::write(&path, loops_doc(loops_json)).unwrap();
    let cfg = FileConfig::open(&path).unwrap();
    std::fs::remove_file(&path).ok();
    cfg
}

/// A ramp source helper: `frames` of `value * ((i mod period) / period)`,
/// per-frame distinct within `period` so any seam restart shows.
pub(crate) fn ramp_wav(path: &Path, frames: usize, period: usize, value: f32) {
    let mut vals: Vec<f32> = Vec::with_capacity(frames * 2);
    for i in 0..frames {
        let v = value * ((i % period) as f32 / period as f32);
        vals.extend_from_slice(&[v, v]);
    }
    write_wav(path, &wav_bytes(1, 24, 2, 48_000, &vals));
}
