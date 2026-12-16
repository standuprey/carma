//! The midi-socket wire: the JSONL render-window request/reply the daemon's
//! transport twin and the `carma synth` process speak, one object per line.
//! This module declares only the data contract — no OS or socket code lives
//! here — so both sides (the audio-io seam and the synth process) share the
//! shapes without the seam's socket types leaking into the instrument.

use serde::{Deserialize, Serialize};

use crate::TimedNote;

/// One render-window request: the notes to render, the window's start on the
/// session timeline (frames) and the window length (frames). The reply is the
/// window's interleaved stereo audio, a pure function of the request, so the
/// synth serves windows in any order, any number of times, identically —
/// the same determinism the in-process instrument double promises.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RenderRequest {
    /// The window's start on the session timeline, in frames.
    pub position: u64,
    /// The window length, in frames.
    pub frames: usize,
    /// The frame-stamped notes (session-timeline frames).
    pub notes: Vec<TimedNote>,
}

/// The reply to a [`RenderRequest`]: the window's rendered audio,
/// `frames * CHANNELS` interleaved f32 samples.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RenderReply {
    /// Interleaved stereo samples for the window.
    pub audio: Vec<f32>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_render_request_round_trips_on_the_wire() {
        let request = RenderRequest {
            position: 9600,
            frames: 4800,
            notes: vec![TimedNote {
                pitch: 60,
                velocity: 100,
                start: 9600,
                gate: 24000,
            }],
        };
        let text = serde_json::to_string(&request).unwrap();
        assert!(text.contains("\"frames\":4800"));
        assert!(text.contains("\"start\":9600"));
        let back: RenderRequest = serde_json::from_str(&text).unwrap();
        assert_eq!(back, request);
    }

    #[test]
    fn a_render_reply_round_trips_on_the_wire() {
        let reply = RenderReply {
            audio: vec![0.0f32, 0.5, -0.5, 0.0],
        };
        let text = serde_json::to_string(&reply).unwrap();
        let back: RenderReply = serde_json::from_str(&text).unwrap();
        assert_eq!(back, reply);
    }
}
