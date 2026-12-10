//! The carma daemon wire protocol: the JSONL envelope shared by the daemon
//! and its clients. Every message is one JSON object per line (`\n`
//! terminated) carrying the envelope `{v, id, type, cmd}`: `v` is the wire
//! version, `type` discriminates the message shape, `id` lets clients pair
//! responses with requests, and `cmd` names the requested operation.
//!
//! Contains no logic — this crate only declares the contract the daemon and
//! its frontends share. The daemon decides what messages mean; clients build
//! requests and read responses.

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

/// The body of a message, discriminated by the envelope's `type` field.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type")]
pub enum Message {
    /// A client command; the daemon echoes `id` in its response. The
    /// optional `events` list carries the event-name list of a `subscribe`
    /// command, and the optional `port` an input-port id for commands that
    /// capture (only `record` uses it today); other commands omit both.
    #[serde(rename = "request")]
    Request {
        id: String,
        cmd: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        events: Option<Vec<String>>,
        #[serde(skip_serializing_if = "Option::is_none")]
        port: Option<String>,
    },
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
    /// Episode `state` transition event (`"idle"` | `"recording"`).
    /// Declared for the event stream; emission lands with the record work.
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
        }))
        .unwrap()
        .contains("\"port\""));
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
