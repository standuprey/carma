//! The carma daemon wire protocol: the JSONL envelope shared by the daemon
//! and its clients. Every message is one JSON object per line (`\n`
//! terminated) carrying the envelope `{v, id, type, cmd}`: `v` is the wire
//! version, `type` discriminates the message shape, `id` lets clients pair
//! responses with requests, and `cmd` names the requested operation.
//!
//! Contains no logic — this crate only declares the contract the daemon and
//! its frontends share. The daemon decides what messages mean; clients build
//! requests and read responses.
//!
//! Requested commands (`cmd`): `status`, `subscribe`, `config`, `reload`,
//! `record`, `autom` (one live automation point, via `target` and `value`),
//! `play` (with the optional `arm` flag to record performed automation into
//! the document at stop), `pause`, `move`, `stop`. Broadcast events: `state`,
//! `position`, `config`, `reload`, `hotplug`, `error`.

#![forbid(unsafe_code)]

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Current wire protocol version, carried in every envelope's top-level `v`.
pub const VERSION: u64 = 1;

/// One message on the wire: the versioned envelope plus a version-agnostic
/// body (`v` survives breaking protocol changes; `type` discriminates the
/// body inside).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Envelope {
    pub v: u64,
    #[serde(flatten)]
    pub message: Message,
}

impl Envelope {
    /// Wraps `message` at the current wire version.
    pub fn new(message: Message) -> Self {
        Self {
            v: VERSION,
            message,
        }
    }
}

/// What a `config` notify means to the engine, broadcast so any client can
/// tell the two acknowledgement buckets apart. Nothing is mutated here while
/// the notify is ack'd: a whitelisted key is *eligible* for live application
/// (the apply itself is still to land), while a non-whitelisted key is merely
/// *staged* — written and acknowledged, applied only on a later re-plan or
/// reload.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LiveEffect {
    /// Whitelisted path; accepted for (later) live application.
    Eligible,
    /// Non-whitelisted path; written and acknowledged, no live application.
    Staged,
}

/// The body of a message, discriminated by the envelope's `type` field.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type")]
pub enum Message {
    /// A client command; the daemon echoes `id` in its response. The
    /// optional `events` list carries the event-name list of a `subscribe`
    /// command, the optional `port` an input-port id for commands that
    /// capture (only `record` uses it today), the optional `key` a path
    /// for document commands (`config` notifies the written key; `reload`
    /// omits it), the optional `pos` the musical position or absolute
    /// frame of a `move` command, the optional `target` an automation path
    /// (`tracks.<id>.gain|pan` / `buses.<id>.gain|pan`) for an `autom`
    /// command, the optional `value` the numeric value that `autom` sets,
    /// and the optional `arm` flag a `play` command sets to record performed
    /// automation into the document when the session stops, the optional
    /// `track` the target track id a `record` command starts a notes-only
    /// take on, and the optional `on`/`pitch`/`velocity` fields a `note`
    /// command carries (on/off discrimination, the MIDI note number 0–127
    /// and the note-on velocity 0–127). Most commands omit most of these.
    #[serde(rename = "request")]
    Request {
        id: String,
        cmd: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        events: Option<Vec<String>>,
        #[serde(skip_serializing_if = "Option::is_none")]
        port: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        key: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        pos: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        target: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        value: Option<f64>,
        #[serde(skip_serializing_if = "Option::is_none")]
        arm: Option<bool>,
        #[serde(skip_serializing_if = "Option::is_none")]
        track: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        on: Option<bool>,
        #[serde(skip_serializing_if = "Option::is_none")]
        pitch: Option<u64>,
        #[serde(skip_serializing_if = "Option::is_none")]
        velocity: Option<u64>,
    },
    /// A note event broadcast when a `note` command is accepted during a
    /// notes-only take: `on` discriminates note-on from note-off, `pitch` is
    /// the MIDI note number, `velocity` the note-on velocity (absent on a
    /// note-off), and `gate` the paired note's length in session frames —
    /// present on the note-off that closed it (a gate of 0 means no pending
    /// note was closed).
    #[serde(rename = "note")]
    Note {
        on: bool,
        pitch: u64,
        #[serde(skip_serializing_if = "Option::is_none")]
        velocity: Option<u64>,
        #[serde(skip_serializing_if = "Option::is_none")]
        gate: Option<u64>,
    },
    /// Live-document confirmation for a `config` notify: `key` is the written
    /// path and `effect` whether the daemon treats it as live-eligible
    /// (`Eligible`) or merely acknowledged (`Staged`). Broadcast so any client
    /// can read the outcome; no document is mutated on the daemon.
    #[serde(rename = "config")]
    Config { key: String, effect: LiveEffect },
    /// Live-document confirmation for a `reload` request: the daemon re-read
    /// the document (validated but not yet re-marshalled into engine state;
    /// that reconciliation is still to come). Broadcast so any client can
    /// observe the re-read.
    #[serde(rename = "reload")]
    Reload {},
    /// A successful response to a request, echoing its `id`.
    #[serde(rename = "ok")]
    Ok { id: String, result: Value },
    /// A synchronous error response, echoing the request's `id` when one was
    /// present (an unparseable request has none to echo).
    #[serde(rename = "err")]
    Err {
        #[serde(skip_serializing_if = "Option::is_none")]
        id: Option<String>,
        error: String,
    },
    /// Episode `state` transition event (`"idle"` | `"playing"` | `"paused"`
    /// | `"count-off"` | `"recording"`): a take reports `count-off` during its
    /// pre-roll and `recording` once capture started.
    #[serde(rename = "state")]
    State { state: String },
    /// Transport `position` event in session clock frames (count-off
    /// included). Declared for the event stream, throttled 10–30 Hz.
    #[serde(rename = "position")]
    Position { frames: u64 },
    /// Device-graph change event. Reserved: the schema exists, no emitter yet.
    #[serde(rename = "hotplug")]
    Hotplug,
    /// Asynchronous failure event (e.g. disk full mid-take). Declared for the
    /// event stream; emission lands with the record work.
    #[serde(rename = "error")]
    Error { error: String },
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn request_serializes_to_the_documented_envelope() {
        let env = Envelope::new(Message::Request {
            id: "abc".into(),
            cmd: "status".into(),
            events: None,
            port: None,
            key: None,
            pos: None,
            target: None,
            value: None,
            arm: None,
            track: None,
            on: None,
            pitch: None,
            velocity: None,
        });
        let text = serde_json::to_string(&env).unwrap();
        let value: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(
            value,
            json!({"v":1,"type":"request","id":"abc","cmd":"status"})
        );
    }

    #[test]
    fn response_round_trips_echoing_id() {
        let env = Envelope::new(Message::Ok {
            id: "abc".into(),
            result: json!({"state":"idle","position":0,"take":null}),
        });
        let text = serde_json::to_string(&env).unwrap();
        let back: Envelope = serde_json::from_str(&text).unwrap();
        assert_eq!(back, env);
        assert_eq!(back.v, VERSION);
    }

    #[test]
    fn err_round_trips_with_and_without_id() {
        let with_id = Envelope::new(Message::Err {
            id: Some("abc".into()),
            error: "unknown command: bogus".into(),
        });
        let text = serde_json::to_string(&with_id).unwrap();
        let value: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(
            value,
            json!({"v":1,"type":"err","id":"abc","error":"unknown command: bogus"})
        );
        let back: Envelope = serde_json::from_str(&text).unwrap();
        assert_eq!(back, with_id);

        let no_id = Envelope::new(Message::Err {
            id: None,
            error: "invalid request".into(),
        });
        let text = serde_json::to_string(&no_id).unwrap();
        let value: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(value, json!({"v":1,"type":"err","error":"invalid request"}));
    }

    #[test]
    fn subscribe_request_carries_an_event_list() {
        let env = Envelope::new(Message::Request {
            id: "abc".into(),
            cmd: "subscribe".into(),
            events: Some(vec!["state".into(), "position".into()]),
            port: None,
            key: None,
            pos: None,
            target: None,
            value: None,
            arm: None,
            track: None,
            on: None,
            pitch: None,
            velocity: None,
        });
        let text = serde_json::to_string(&env).unwrap();
        let value: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(
            value,
            json!({"v":1,"type":"request","id":"abc","cmd":"subscribe","events":["state","position"]})
        );

        // Requests without an event list stay wire-identical to the
        // documented envelope and parse back with `events: None`.
        let plain: Envelope =
            serde_json::from_str(r#"{"v":1,"type":"request","id":"abc","cmd":"status"}"#).unwrap();
        assert!(matches!(
            plain.message,
            Message::Request { events: None, .. }
        ));
    }

    #[test]
    fn record_request_carries_an_input_port() {
        let env = Envelope::new(Message::Request {
            id: "abc".into(),
            cmd: "record".into(),
            events: None,
            port: Some("in-stereo".into()),
            key: None,
            pos: None,
            target: None,
            value: None,
            arm: None,
            track: None,
            on: None,
            pitch: None,
            velocity: None,
        });
        let value: serde_json::Value =
            serde_json::from_str(&serde_json::to_string(&env).unwrap()).unwrap();
        assert_eq!(
            value,
            json!({"v":1,"type":"request","id":"abc","cmd":"record","port":"in-stereo"})
        );
        let back: Envelope = serde_json::from_str(&serde_json::to_string(&env).unwrap()).unwrap();
        assert_eq!(back, env);
        // A request without a port omits it, staying wire-compatible.
        assert!(!serde_json::to_string(&Envelope::new(Message::Request {
            id: "abc".into(),
            cmd: "record".into(),
            events: None,
            port: None,
            key: None,
            pos: None,
            target: None,
            value: None,
            arm: None,
            track: None,
            on: None,
            pitch: None,
            velocity: None,
        }))
        .unwrap()
        .contains("\"port\""));
    }

    #[test]
    fn move_request_carries_a_position() {
        let env = Envelope::new(Message::Request {
            id: "abc".into(),
            cmd: "move".into(),
            events: None,
            port: None,
            key: None,
            pos: Some("3.2.1".into()),
            target: None,
            value: None,
            arm: None,
            track: None,
            on: None,
            pitch: None,
            velocity: None,
        });
        let value: serde_json::Value =
            serde_json::from_str(&serde_json::to_string(&env).unwrap()).unwrap();
        assert_eq!(
            value,
            json!({"v":1,"type":"request","id":"abc","cmd":"move","pos":"3.2.1"})
        );
        let back: Envelope = serde_json::from_str(&serde_json::to_string(&env).unwrap()).unwrap();
        assert_eq!(back, env);
        // A request without a position omits it, staying wire-compatible.
        assert!(!serde_json::to_string(&Envelope::new(Message::Request {
            id: "abc".into(),
            cmd: "status".into(),
            events: None,
            port: None,
            key: None,
            pos: None,
            target: None,
            value: None,
            arm: None,
            track: None,
            on: None,
            pitch: None,
            velocity: None,
        }))
        .unwrap()
        .contains("\"pos\""));
    }

    #[test]
    fn autom_request_carries_target_and_value() {
        let env = Envelope::new(Message::Request {
            id: "abc".into(),
            cmd: "autom".into(),
            events: None,
            port: None,
            key: None,
            pos: None,
            target: Some("tracks.trk-1.gain".into()),
            value: Some(0.7),
            arm: None,
            track: None,
            on: None,
            pitch: None,
            velocity: None,
        });
        let value: serde_json::Value =
            serde_json::from_str(&serde_json::to_string(&env).unwrap()).unwrap();
        assert_eq!(
            value,
            json!({"v":1,"type":"request","id":"abc","cmd":"autom","target":"tracks.trk-1.gain","value":0.7})
        );
        let back: Envelope = serde_json::from_str(&serde_json::to_string(&env).unwrap()).unwrap();
        assert_eq!(back, env);
        // A request without them omits them, staying wire-compatible.
        assert!(!serde_json::to_string(&Envelope::new(Message::Request {
            id: "abc".into(),
            cmd: "status".into(),
            events: None,
            port: None,
            key: None,
            pos: None,
            target: None,
            value: None,
            arm: None,
            track: None,
            on: None,
            pitch: None,
            velocity: None,
        }))
        .unwrap()
        .contains("\"target\""));
    }

    #[test]
    fn play_request_carries_an_arm_flag() {
        let env = Envelope::new(Message::Request {
            id: "abc".into(),
            cmd: "play".into(),
            events: None,
            port: None,
            key: None,
            pos: None,
            target: None,
            value: None,
            arm: Some(true),
            track: None,
            on: None,
            pitch: None,
            velocity: None,
        });
        let value: serde_json::Value =
            serde_json::from_str(&serde_json::to_string(&env).unwrap()).unwrap();
        assert_eq!(
            value,
            json!({"v":1,"type":"request","id":"abc","cmd":"play","arm":true})
        );
        let back: Envelope = serde_json::from_str(&serde_json::to_string(&env).unwrap()).unwrap();
        assert_eq!(back, env);
    }

    #[test]
    fn note_request_carries_on_pitch_and_velocity() {
        let on = Envelope::new(Message::Request {
            id: "abc".into(),
            cmd: "note".into(),
            events: None,
            port: None,
            key: None,
            pos: None,
            target: None,
            value: None,
            arm: None,
            track: None,
            on: Some(true),
            pitch: Some(60),
            velocity: Some(100),
        });
        let value: serde_json::Value =
            serde_json::from_str(&serde_json::to_string(&on).unwrap()).unwrap();
        assert_eq!(
            value,
            json!({"v":1,"type":"request","id":"abc","cmd":"note","on":true,"pitch":60,"velocity":100})
        );
        let back: Envelope = serde_json::from_str(&serde_json::to_string(&on).unwrap()).unwrap();
        assert_eq!(back, on);
        // A note-off omits the velocity, staying wire-compatible.
        let off = Envelope::new(Message::Request {
            id: "abc".into(),
            cmd: "note".into(),
            events: None,
            port: None,
            key: None,
            pos: None,
            target: None,
            value: None,
            arm: None,
            track: None,
            on: Some(false),
            pitch: Some(60),
            velocity: None,
        });
        let text = serde_json::to_string(&off).unwrap();
        assert!(
            !text.contains("velocity"),
            "off carries no velocity: {text}"
        );
        let text = serde_json::to_string(&Envelope::new(Message::Request {
            id: "abc".into(),
            cmd: "status".into(),
            events: None,
            port: None,
            key: None,
            pos: None,
            target: None,
            value: None,
            arm: None,
            track: None,
            on: None,
            pitch: None,
            velocity: None,
        }))
        .unwrap();
        assert!(
            !text.contains("\"on\"") && !text.contains("\"pitch\"") && !text.contains("\"track\""),
            "a plain command must not carry note or track fields: {text}"
        );
    }

    #[test]
    fn record_request_carries_a_track_for_a_notes_take() {
        let env = Envelope::new(Message::Request {
            id: "abc".into(),
            cmd: "record".into(),
            events: None,
            port: None,
            key: None,
            pos: None,
            target: None,
            value: None,
            arm: None,
            track: Some("trk-m".into()),
            on: None,
            pitch: None,
            velocity: None,
        });
        let value: serde_json::Value =
            serde_json::from_str(&serde_json::to_string(&env).unwrap()).unwrap();
        assert_eq!(
            value,
            json!({"v":1,"type":"request","id":"abc","cmd":"record","track":"trk-m"})
        );
        let back: Envelope = serde_json::from_str(&serde_json::to_string(&env).unwrap()).unwrap();
        assert_eq!(back, env);
    }

    #[test]
    fn note_events_declared_and_parse() {
        let on: Envelope =
            serde_json::from_str(r#"{"v":1,"type":"note","on":true,"pitch":60,"velocity":100}"#)
                .unwrap();
        assert_eq!(
            on.message,
            Message::Note {
                on: true,
                pitch: 60,
                velocity: Some(100),
                gate: None,
            }
        );
        let off: Envelope =
            serde_json::from_str(r#"{"v":1,"type":"note","on":false,"pitch":60,"gate":4800}"#)
                .unwrap();
        assert_eq!(
            off.message,
            Message::Note {
                on: false,
                pitch: 60,
                velocity: None,
                gate: Some(4800),
            }
        );
        // Round-trips keep the payload intact.
        let text = serde_json::to_string(&on).unwrap();
        let back: Envelope = serde_json::from_str(&text).unwrap();
        assert_eq!(back, on);
        // A gate-0 note-off (a stray off that closed nothing) also parses.
        let stray: Envelope =
            serde_json::from_str(r#"{"v":1,"type":"note","on":false,"pitch":60,"gate":0}"#)
                .unwrap();
        assert_eq!(
            stray.message,
            Message::Note {
                on: false,
                pitch: 60,
                velocity: None,
                gate: Some(0),
            }
        );
    }

    #[test]
    fn config_request_carries_a_key_path() {
        let env = Envelope::new(Message::Request {
            id: "abc".into(),
            cmd: "config".into(),
            events: None,
            port: None,
            key: Some("tempo[0].bpm".into()),
            pos: None,
            target: None,
            value: None,
            arm: None,
            track: None,
            on: None,
            pitch: None,
            velocity: None,
        });
        let value: serde_json::Value =
            serde_json::from_str(&serde_json::to_string(&env).unwrap()).unwrap();
        assert_eq!(
            value,
            json!({"v":1,"type":"request","id":"abc","cmd":"config","key":"tempo[0].bpm"})
        );
        let back: Envelope = serde_json::from_str(&serde_json::to_string(&env).unwrap()).unwrap();
        assert_eq!(back, env);
        // A request without a key omits it, staying wire-compatible.
        assert!(!serde_json::to_string(&Envelope::new(Message::Request {
            id: "abc".into(),
            cmd: "reload".into(),
            events: None,
            port: None,
            key: None,
            pos: None,
            target: None,
            value: None,
            arm: None,
            track: None,
            on: None,
            pitch: None,
            velocity: None,
        }))
        .unwrap()
        .contains("\"key\""));
    }

    #[test]
    fn config_and_reload_events_declared_and_parse() {
        for text in [
            r#"{"v":1,"type":"config","key":"tempo[0].bpm","effect":"eligible"}"#,
            r#"{"v":1,"type":"config","key":"folder","effect":"staged"}"#,
            r#"{"v":1,"type":"reload"}"#,
        ] {
            let env: Envelope = serde_json::from_str(text).unwrap();
            assert_eq!(env.v, VERSION);
            assert!(!matches!(env.message, Message::Request { .. }));
        }
        // The two acknowledgment buckets pair with their JSON forms.
        let cfg: Envelope =
            serde_json::from_str(r#"{"v":1,"type":"config","key":"folder","effect":"staged"}"#)
                .unwrap();
        assert_eq!(
            cfg.message,
            Message::Config {
                key: "folder".into(),
                effect: LiveEffect::Staged,
            }
        );
        // An unknown bucket is rejected rather than silently accepted.
        assert!(serde_json::from_str::<Envelope>(
            r#"{"v":1,"type":"config","key":"a","effect":"bogus"}"#
        )
        .is_err());
    }

    #[test]
    fn event_types_are_declared_and_parse() {
        for text in [
            r#"{"v":1,"type":"state","state":"recording"}"#,
            r#"{"v":1,"type":"position","frames":1234}"#,
            r#"{"v":1,"type":"hotplug"}"#,
            r#"{"v":1,"type":"error","error":"disk full: ..."}"#,
        ] {
            let env: Envelope = serde_json::from_str(text).unwrap();
            assert_eq!(env.v, VERSION);
            assert!(!matches!(env.message, Message::Request { .. }));
        }
    }

    #[test]
    fn unknown_type_and_missing_fields_are_rejected() {
        assert!(serde_json::from_str::<Envelope>(r#"{"v":1,"type":"nope"}"#).is_err());
        assert!(
            serde_json::from_str::<Envelope>(r#"{"v":1,"type":"request","cmd":"status"}"#).is_err(),
            "a request without an id must be rejected"
        );
    }
}
