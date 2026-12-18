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

/// The reply to a render-window request: the window's rendered audio,
/// `frames * CHANNELS` interleaved f32 samples, and — for session windows —
/// the instrument's remaining ring in frames after this window. `tail` is
/// `None` for stateless windows (the tone double never rings past its
/// content) and for session windows answered without an active session;
/// `Some(u64::MAX)` means the instrument never silences.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RenderReply {
    /// Interleaved stereo samples for the window.
    pub audio: Vec<f32>,
    /// The instrument's remaining ring after this window (session windows
    /// only).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tail: Option<u64>,
}

/// A session-mode command from the daemon to the host. The session is the
/// stateful mode of the midi socket: `session` names the command, `start`
/// selects the `instruments[]` entry (by id) the session's windows render
/// through, at the in-process `sample_rate`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "session")]
pub enum SessionCommand {
    /// Select the instrument for the session: from this command on, window
    /// requests render through that instrument until the next `start`.
    #[serde(rename = "start")]
    Start {
        instrument: String,
        sample_rate: u32,
    },
}

/// The host's synchronous answer to a [`SessionCommand`]: the session is
/// ready (`ok`) or could not be started (`err` names the failure — an
/// unknown instrument, an unloadable plugin, a failed activation).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "session")]
pub enum SessionAnswer {
    #[serde(rename = "ok")]
    Ok,
    #[serde(rename = "err")]
    Err { error: String },
}

/// One render window of an active session: the same (notes, position,
/// frames) contract as the stateless [`RenderRequest`], distinguishable from
/// it on the wire so the host knows which voice a window belongs to. Notes
/// carry session-timeline frames and arrive in ascending start order.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SessionWindow {
    /// The window's start on the session timeline, in frames.
    pub position: u64,
    /// The window length, in frames.
    pub frames: usize,
    /// The frame-stamped notes (session-timeline frames).
    pub notes: Vec<TimedNote>,
}

/// The `{ "window": ... }` envelope a session window travels in.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SessionWindowEnvelope {
    pub window: SessionWindow,
}

/// One line the host may receive: a stateless render window (the existing
/// protocol), a session command, or a session window. The three shapes are
/// disjoint (`position`/`frames`/`notes` top-level, `session` tag, `window`
/// wrapper), so untagged parsing dispatches without extra framing.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum HostRequest {
    /// A stateless render-window request (unchanged protocol).
    Stateless(RenderRequest),
    /// A session command (`{"session":"start",...}`).
    SessionStart(SessionCommand),
    /// A render window of the active session (`{"window":{...}}`).
    Window(SessionWindowEnvelope),
}

/// One line the host answers: rendered window audio (stateless and session
/// windows alike) or the session handshake answer.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum HostReply {
    /// The rendered window.
    Audio(RenderReply),
    /// The session handshake outcome.
    Session(SessionAnswer),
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
            tail: None,
        };
        let text = serde_json::to_string(&reply).unwrap();
        // A stateless reply omits the tail, staying wire-identical to the
        // documented shape; it parses back with `tail: None`.
        assert!(!text.contains("tail"));
        let value: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(value, serde_json::json!({"audio": [0.0, 0.5, -0.5, 0.0]}));
        let back: RenderReply = serde_json::from_str(&text).unwrap();
        assert_eq!(back, reply);

        // A session reply carries the remaining ring.
        let session = RenderReply {
            audio: vec![0.0f32],
            tail: Some(4800),
        };
        let value: serde_json::Value =
            serde_json::from_str(&serde_json::to_string(&session).unwrap()).unwrap();
        assert_eq!(value, serde_json::json!({ "audio": [0.0], "tail": 4800 }));
    }

    #[test]
    fn a_session_start_round_trips_with_its_name_and_rate() {
        let command = SessionCommand::Start {
            instrument: "ivory".into(),
            sample_rate: 48_000,
        };
        let text = serde_json::to_string(&command).unwrap();
        assert_eq!(
            text,
            r#"{"session":"start","instrument":"ivory","sample_rate":48000}"#
        );
        let back: SessionCommand = serde_json::from_str(&text).unwrap();
        assert_eq!(back, command);
    }

    #[test]
    fn the_session_answer_round_trips_ok_and_err() {
        let text_ok = serde_json::to_string(&SessionAnswer::Ok).unwrap();
        assert_eq!(text_ok, r#"{"session":"ok"}"#);
        let back_ok: SessionAnswer = serde_json::from_str(&text_ok).unwrap();
        assert_eq!(back_ok, SessionAnswer::Ok);

        let err = SessionAnswer::Err {
            error: "no plugin entry".into(),
        };
        let text_err = serde_json::to_string(&err).unwrap();
        let value: serde_json::Value = serde_json::from_str(&text_err).unwrap();
        assert_eq!(
            value,
            serde_json::json!({"session":"err","error":"no plugin entry"})
        );
        let back_err: SessionAnswer = serde_json::from_str(&text_err).unwrap();
        assert_eq!(back_err, err);
    }

    #[test]
    fn host_requests_dispatch_stateless_session_and_window_shapes() {
        // A stateless request keeps its exact legacy shape.
        let stateless = r#"{"position":0,"frames":4800,"notes":[]}"#;
        let parsed: HostRequest = serde_json::from_str(stateless).unwrap();
        assert!(matches!(parsed, HostRequest::Stateless(_)));

        // A session command:
        let command = r#"{"session":"start","instrument":"ivory","sample_rate":48000}"#;
        let parsed: HostRequest = serde_json::from_str(command).unwrap();
        assert!(matches!(
            parsed,
            HostRequest::SessionStart(SessionCommand::Start {
                ref instrument,
                sample_rate: 48_000,
            }) if instrument == "ivory"
        ));

        // A session window, distinct from the stateless shape:
        let window = r#"{"window":{"position":0,"frames":4800,"notes":[{"pitch":60,"velocity":90,"start":0,"gate":4800}]}}"#;
        let parsed: HostRequest = serde_json::from_str(window).unwrap();
        assert!(matches!(parsed, HostRequest::Window(_)));
    }

    #[test]
    fn host_replies_dispatch_audio_and_session_outcomes() {
        let audio: HostReply = serde_json::from_str(r#"{"audio":[0.0,0.5,-0.5,0.0]}"#).unwrap();
        assert!(matches!(audio, HostReply::Audio(_)));
        let session: HostReply = serde_json::from_str(r#"{"session":"ok"}"#).unwrap();
        assert!(matches!(session, HostReply::Session(SessionAnswer::Ok)));
        let session_err: HostReply =
            serde_json::from_str(r#"{"session":"err","error":"no plugin entry"}"#).unwrap();
        assert!(matches!(
            session_err,
            HostReply::Session(SessionAnswer::Err { .. })
        ));
    }
}
