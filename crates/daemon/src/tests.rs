//! Unit tests for the daemon: request dispatch, socket line reading, the live
//! document config/reload handlers, session lifecycle and the event fan-out.
//! Each test exercises a handler or a supervisor tick against an in-process
//! `ServerState` with socket pairs, so no real daemon or device is needed.

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicU64;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use engine::CarmaEngine;
use interfaces::{Config, Engine, Recorder, RecorderError};
use protocol::{Envelope, Message};
use serde_json::json;

use crate::dispatch::{respond, respond_envelope};
use crate::events::broadcast;
use crate::session::{register_take_source, sample_take, status_snapshot};
use crate::state::{ServerState, Subscriber};
use crate::transport::{read_line, Line};

use super::*;

/// Shared fake-device binding catalog for plan-time tests; sets the data root
/// once so every plan resolves aliases against the fake device surface.
fn ensure_catalog() {
    use std::sync::OnceLock;
    static READY: OnceLock<()> = OnceLock::new();
    READY.get_or_init(|| {
        let dir =
            std::env::temp_dir().join(format!("carma_test_data_{}_{}", std::process::id(), LABEL));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("devices/ports.json");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, CATALOG_JSON).unwrap();
        std::env::set_var("CARMA_DATA_DIR", &dir);
    });
}
const CATALOG_JSON: &str = r#"{"inputs":{"in-1":{"device_key":"fake-input-2","device":"Fake Input 2","channels":[1,2]},"in-mono":{"device_key":"fake-input-1","device":"Fake Input 1","channels":[2]},"in-stereo":{"device_key":"fake-input-2","device":"Fake Input 2","channels":[1,2]},"in1":{"device_key":"fake-input-2","device":"Fake Input 2","channels":[1,2]}},"outputs":{"out-main":{"device_key":"fake-headphones","device":"Fake Headphones","channels":[1,2]},"out-1":{"device_key":"fake-headphones","device":"Fake Headphones","channels":[1,2]},"out-a":{"device_key":"fake-headphones","device":"Fake Headphones","channels":[1,2]},"out-b":{"device_key":"fake-speakers","device":"Fake Speakers","channels":[1,2]},"out-hp":{"device_key":"fake-headphones","device":"Fake Headphones","channels":[1,2]},"out-other":{"device_key":"fake-speakers","device":"Fake Speakers","channels":[1,2]},"out-spk":{"device_key":"fake-speakers","device":"Fake Speakers","channels":[1,2]}}}"#;
const LABEL: &str = "daemon";

/// A fresh daemon state with no take, no subscribers and a placeholder
/// project path.
fn idle_state() -> ServerState {
    ServerState {
        config_path: PathBuf::from("project.json"),
        take: Mutex::new(None),
        playhead: Mutex::new(None),
        subscribers: Mutex::new(Vec::new()),
        next_sub: AtomicU64::new(0),
        fake_mode: false,
        midi_link: None,
        recorder_factory: None,
    }
}

/// One end of a socket pair registered as a subscriber with the given
/// event filter; returns the state and a reader for the other end.
fn subscriber_state(events: &[&str]) -> (ServerState, UnixStream) {
    let (client, server) = UnixStream::pair().unwrap();
    let state = ServerState {
        config_path: PathBuf::from("project.json"),
        take: Mutex::new(None),
        playhead: Mutex::new(None),
        subscribers: Mutex::new(vec![Subscriber {
            id: 1,
            events: events.iter().map(|s| s.to_string()).collect(),
            writer: Arc::new(Mutex::new(Box::new(server) as Box<dyn Write + Send>)),
        }]),
        next_sub: AtomicU64::new(2),
        fake_mode: false,
        midi_link: None,
        recorder_factory: None,
    };
    (state, client)
}

/// One end of a socket pair plus a persistent reader over it, so JSONL
/// lines buffered by an earlier read are never lost.
fn event_reader(stream: &UnixStream) -> BufReader<UnixStream> {
    let reader = BufReader::new(stream.try_clone().unwrap());
    reader
        .get_ref()
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    reader
}

/// Reads one JSONL event (or response) line from `reader` or fails.
fn read_event(reader: &mut BufReader<UnixStream>) -> serde_json::Value {
    use std::io::BufRead;
    let mut line = String::new();
    reader.read_line(&mut line).unwrap();
    serde_json::from_str(line.trim()).unwrap()
}

#[test]
fn status_request_answers_ok_with_the_idle_snapshot() {
    ensure_catalog();
    let shared = idle_state();
    let env = respond(
        Message::Request {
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
        },
        &shared,
        None,
    );
    match env.message {
        Message::Ok { id, result } => {
            assert_eq!(id, "abc");
            assert_eq!(result, json!({"state":"idle","position":0,"take":null}));
        }
        other => panic!("expected ok, got {other:?}"),
    }
}

#[test]
fn unknown_command_answers_err_echoing_the_id() {
    ensure_catalog();
    let shared = idle_state();
    let env = respond(
        Message::Request {
            id: "xyz".into(),
            cmd: "bogus".into(),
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
        },
        &shared,
        None,
    );
    match env.message {
        Message::Err { id, error } => {
            assert_eq!(id.as_deref(), Some("xyz"));
            assert_eq!(error, "unknown command: bogus");
        }
        other => panic!("expected err, got {other:?}"),
    }
}

#[test]
fn non_request_message_answers_err_without_id() {
    ensure_catalog();
    let shared = idle_state();
    let env = respond(
        Message::State {
            state: "idle".into(),
        },
        &shared,
        None,
    );
    match env.message {
        Message::Err { id, error } => {
            assert_eq!(id, None);
            assert_eq!(error, "invalid request");
        }
        other => panic!("expected err, got {other:?}"),
    }
}

#[test]
fn unsupported_protocol_version_answers_err_echoing_the_id() {
    ensure_catalog();
    let shared = idle_state();
    let env = respond_envelope(
        Envelope {
            v: 999,
            message: Message::Request {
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
            },
        },
        &shared,
        None,
    );
    match env.message {
        Message::Err { id, error } => {
            assert_eq!(id.as_deref(), Some("abc"));
            assert_eq!(error, "unsupported protocol version: 999");
        }
        other => panic!("expected err, got {other:?}"),
    }
}

#[test]
fn stop_with_no_session_answers_not_recording_or_playing() {
    ensure_catalog();
    let shared = idle_state();
    let env = respond(
        Message::Request {
            id: "abc".into(),
            cmd: "stop".into(),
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
        },
        &shared,
        None,
    );
    match env.message {
        Message::Err { id, error } => {
            assert_eq!(id.as_deref(), Some("abc"));
            assert_eq!(error, "not recording or playing");
        }
        other => panic!("expected err, got {other:?}"),
    }
}

#[test]
fn record_while_recording_answers_already_recording() {
    ensure_catalog();
    let out = std::env::temp_dir().join(format!("carma_daemon_take_{}.wav", std::process::id()));
    let mut engine = CarmaEngine::new();
    engine.start(&out).unwrap();
    let shared = ServerState {
        config_path: PathBuf::from("project.json"),
        take: Mutex::new(Some(ActiveSession {
            engine,
            kind: TakeKind::Recording {
                out: out.clone(),
                audio_track: None,
            },
            capture_announced: true,
            arm: false,
        })),
        playhead: Mutex::new(None),
        subscribers: Mutex::new(Vec::new()),
        next_sub: AtomicU64::new(0),
        fake_mode: false,
        midi_link: None,
        recorder_factory: None,
    };

    let env = respond(
        Message::Request {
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
        },
        &shared,
        None,
    );
    match env.message {
        Message::Err { id, error } => {
            assert_eq!(id.as_deref(), Some("abc"));
            assert_eq!(error, "already recording");
        }
        other => panic!("expected err, got {other:?}"),
    }

    // Finalize the injected take so its capture thread stops.
    let mut active = shared.take.lock().unwrap().take().unwrap();
    active.engine.stop().unwrap();
    std::fs::remove_file(&out).ok();
}

#[test]
fn read_line_bounds_and_strips_the_newline() {
    ensure_catalog();
    let data: &[u8] = b"{\"v\":1}\n";
    let mut reader = std::io::BufReader::new(data);
    let mut pending = Vec::new();
    assert!(matches!(
        read_line(&mut reader, &mut pending).unwrap(),
        Line::Data(ref d) if d == b"{\"v\":1}"
    ));
    assert!(matches!(
        read_line(&mut reader, &mut pending).unwrap(),
        Line::Eof
    ));
}

#[test]
fn read_line_keeps_partial_lines_across_idle_polls() {
    ensure_catalog();
    // A client sends half of a request, waits (the daemon sees a
    // WouldBlock and returns Idle), then completes it: the bytes in
    // flight must not be lost, and the connection must not be dropped.
    let (mut tx, rx) = UnixStream::pair().unwrap();
    tx.set_nonblocking(true).unwrap();
    rx.set_nonblocking(true).unwrap();
    let mut reader = BufReader::new(rx);
    let mut pending: Vec<u8> = Vec::new();

    tx.write_all(b"{\"v\":1,\"id\":\"abc\",\"ty").unwrap();
    assert!(matches!(
        read_line(&mut reader, &mut pending).unwrap(),
        Line::Idle
    ));

    tx.write_all(b"pe\":\"request\",\"cmd\":\"status\"}\n")
        .unwrap();
    assert!(matches!(
        read_line(&mut reader, &mut pending).unwrap(),
        Line::Data(ref d) if d == b"{\"v\":1,\"id\":\"abc\",\"type\":\"request\",\"cmd\":\"status\"}"
    ));
    assert!(pending.is_empty(), "pending must reset after a line");
}

#[test]
fn read_line_preserves_pipelined_lines_in_one_read() {
    ensure_catalog();
    let (mut tx, rx) = UnixStream::pair().unwrap();
    tx.set_nonblocking(true).unwrap();
    rx.set_nonblocking(true).unwrap();
    let mut reader = BufReader::new(rx);
    let mut pending: Vec<u8> = Vec::new();

    tx.write_all(b"{\"v\":1,\"id\":\"1\"}\n{\"v\":1,\"id\":\"2\"}\n")
        .unwrap();
    assert!(matches!(
        read_line(&mut reader, &mut pending).unwrap(),
        Line::Data(ref d) if d == b"{\"v\":1,\"id\":\"1\"}"
    ));
    assert!(matches!(
        read_line(&mut reader, &mut pending).unwrap(),
        Line::Data(ref d) if d == b"{\"v\":1,\"id\":\"2\"}"
    ));
    assert!(matches!(
        read_line(&mut reader, &mut pending).unwrap(),
        Line::Idle
    ));
}

// --- Ticket 02: state / position / error events to subscribers ---

#[test]
fn subscribe_sets_the_connection_event_filter() {
    ensure_catalog();
    let (shared, client) = subscriber_state(&["state"]);
    let env = respond(
        Message::Request {
            id: "sub".into(),
            cmd: "subscribe".into(),
            events: Some(vec!["state".into(), "position".into(), "error".into()]),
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
        },
        &shared,
        Some(1),
    );
    match env.message {
        Message::Ok { id, result } => {
            assert_eq!(id, "sub");
            assert_eq!(result, json!({"events": ["state", "position", "error"]}));
        }
        other => panic!("expected ok, got {other:?}"),
    }
    let sub = shared.subscribers.lock().unwrap();
    assert_eq!(
        sub[0].events,
        vec![
            "state".to_string(),
            "position".to_string(),
            "error".to_string()
        ]
    );
    drop(sub);
    drop(client);
}

#[test]
fn subscribe_rejects_unknown_and_empty_event_lists() {
    ensure_catalog();
    let shared = idle_state();
    for (events, expected) in [
        (Some(vec!["bogus".into()]), "unknown event: bogus"),
        (Some(vec![]), "subscribe requires at least one event"),
        (None, "subscribe requires at least one event"),
    ] {
        let env = respond(
            Message::Request {
                id: "abc".into(),
                cmd: "subscribe".into(),
                events,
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
            },
            &shared,
            Some(1),
        );
        match env.message {
            Message::Err { id, error } => {
                assert_eq!(id.as_deref(), Some("abc"));
                assert_eq!(error, expected);
            }
            other => panic!("expected err, got {other:?}"),
        }
    }
}

#[test]
fn config_notify_marks_whitelisted_eligible_and_stages_others() {
    ensure_catalog();
    let shared = idle_state();
    for (key, effect) in [
        ("tempo[0].bpm", "eligible"),
        ("meter[1].numerator", "eligible"),
        ("tracks[0].clips", "eligible"),
        ("playback.loops[0].end", "eligible"),
        ("buses[0].channel.output.port", "eligible"),
        ("metronome.output.port", "eligible"),
        ("metronome.enabled", "eligible"),
        ("folder", "staged"),
        ("name", "staged"),
        ("ports.inputs", "staged"),
        ("automation.tracks.trk-1.gain", "staged"),
        ("automation.buses.master.pan", "staged"),
        ("instruments[0].format", "staged"),
    ] {
        let env = respond(
            Message::Request {
                id: "abc".into(),
                cmd: "config".into(),
                events: None,
                port: None,
                key: Some(key.into()),
                pos: None,
                target: None,
                value: None,
                arm: None,
                track: None,
                on: None,
                pitch: None,
                velocity: None,
            },
            &shared,
            None,
        );
        match env.message {
            Message::Ok { id, result } => {
                assert_eq!(id, "abc");
                assert_eq!(result["effect"], effect, "key {key}");
            }
            other => panic!("expected ok for {key}, got {other:?}"),
        }
    }
}

#[test]
fn config_notify_without_a_key_is_refused() {
    ensure_catalog();
    let shared = idle_state();
    let env = respond(
        Message::Request {
            id: "abc".into(),
            cmd: "config".into(),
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
        },
        &shared,
        None,
    );
    match env.message {
        Message::Err { id, error } => {
            assert_eq!(id.as_deref(), Some("abc"));
            assert_eq!(error, "config requires a key");
        }
        other => panic!("expected err, got {other:?}"),
    }
}

#[test]
fn config_ack_is_broadcast_to_config_subscribers() {
    ensure_catalog();
    let (shared, client) = subscriber_state(&["config"]);
    let env = respond(
        Message::Request {
            id: "abc".into(),
            cmd: "config".into(),
            events: None,
            port: None,
            key: Some("folder".into()),
            pos: None,
            target: None,
            value: None,
            arm: None,
            track: None,
            on: None,
            pitch: None,
            velocity: None,
        },
        &shared,
        Some(1),
    );
    assert!(matches!(env.message, Message::Ok { .. }), "{env:?}");
    let mut reader = event_reader(&client);
    let event = read_event(&mut reader);
    assert_eq!(event["type"], "config");
    assert_eq!(event["key"], "folder");
    assert_eq!(event["effect"], "staged");
    drop(shared);
}

#[test]
fn tempo_config_notify_rebases_live_and_errs_on_a_malformed_map() {
    ensure_catalog();
    let dir = std::env::temp_dir().join(format!("carma_daemon_live_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let project = dir.join("project.json");
    std::fs::write(
            &project,
            r#"{"ports":{"inputs":[{ "alias": "in-1" }],"outputs":[{ "alias": "out-main" }]},"metronome":{"enabled":true,"count_off_bars":0,"first_beat":{"frequency_hz":880,"gain":0.8},"other_beats":{"frequency_hz":440,"gain":0.6},"output":{"port":"out-main"}},"tempo":[{"bpm":120}],"meter":[{"numerator":4}]}"#,
        )
        .unwrap();
    let mut shared = idle_state();
    shared.config_path = project.clone();
    shared.fake_mode = true;

    // A metronome take starts.
    let env = respond(
        Message::Request {
            id: "rec".into(),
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
        },
        &shared,
        None,
    );
    assert!(matches!(env.message, Message::Ok { .. }), "{env:?}");

    // A valid live tempo change while the take runs is acked eligible
    // (the rebase itself is exercised at the engine level).
    let env = respond(
        Message::Request {
            id: "c1".into(),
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
        },
        &shared,
        None,
    );
    match env.message {
        Message::Ok { id, result } => {
            assert_eq!(id, "c1");
            assert_eq!(result["effect"], "eligible");
        }
        other => panic!("expected ok, got {other:?}"),
    }

    // Rewrite the document with a malformed tempo, then notify: the apply
    // cannot marshal it, so the notify answers a sync err (the old grid
    // keeps playing).
    std::fs::write(
            &project,
            r#"{"ports":{"inputs":[{ "alias": "in-1" }],"outputs":[{ "alias": "out-main" }]},"metronome":{"enabled":true,"count_off_bars":0,"first_beat":{"frequency_hz":880,"gain":0.8},"other_beats":{"frequency_hz":440,"gain":0.6},"output":{"port":"out-main"}},"tempo":[{"bpm":"abc"}],"meter":[{"numerator":4}]}"#,
        )
        .unwrap();
    let env = respond(
        Message::Request {
            id: "c2".into(),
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
        },
        &shared,
        None,
    );
    match env.message {
        Message::Err { id, error } => {
            assert_eq!(id.as_deref(), Some("c2"));
            assert!(
                error.contains("tempo"),
                "expected a tempo error, got {error}"
            );
        }
        other => panic!("expected err, got {other:?}"),
    }

    // A corrupt later entry must fail the apply too: the map read would drop
    // it and still return a valid map, so without the dropped-entry check the
    // notify would be acked ok while the live grid silently diverges from the
    // document.
    std::fs::write(
            &project,
            r#"{"ports":{"inputs":[{ "alias": "in-1" }],"outputs":[{ "alias": "out-main" }]},"metronome":{"enabled":true,"count_off_bars":0,"first_beat":{"frequency_hz":880,"gain":0.8},"other_beats":{"frequency_hz":440,"gain":0.6},"output":{"port":"out-main"}},"tempo":[{"bpm":120},{"at":{"beats":8},"bpm":"abc"}],"meter":[{"numerator":4}]}"#,
        )
        .unwrap();
    let env = respond(
        Message::Request {
            id: "c3".into(),
            cmd: "config".into(),
            events: None,
            port: None,
            key: Some("tempo[1].bpm".into()),
            pos: None,
            target: None,
            value: None,
            arm: None,
            track: None,
            on: None,
            pitch: None,
            velocity: None,
        },
        &shared,
        None,
    );
    match env.message {
        Message::Err { id, error } => {
            assert_eq!(id.as_deref(), Some("c3"));
            assert!(
                error.contains("numeric bpm"),
                "expected a dropped-entry error, got {error}"
            );
        }
        other => panic!("expected err, got {other:?}"),
    }

    // The take still stops cleanly after both notifies.
    let env = respond(
        Message::Request {
            id: "stp".into(),
            cmd: "stop".into(),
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
        },
        &shared,
        None,
    );
    assert!(matches!(env.message, Message::Ok { .. }), "{env:?}");

    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn reload_validates_the_document_and_broadcasts_its_ack() {
    ensure_catalog();
    let dir = std::env::temp_dir().join(format!("carma_daemon_reload_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("project.json"), r#"{"name":"ok"}"#).unwrap();

    let (mut shared, client) = subscriber_state(&["reload"]);
    shared.config_path = dir.join("project.json");
    let env = respond(
        Message::Request {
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
        },
        &shared,
        Some(1),
    );
    assert!(matches!(env.message, Message::Ok { .. }), "{env:?}");
    if let Message::Ok { result, .. } = env.message {
        assert_eq!(result, json!({"reloaded": true}));
    }
    let mut reader = event_reader(&client);
    let event = read_event(&mut reader);
    assert_eq!(event["type"], "reload");

    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn reload_of_an_invalid_document_is_refused() {
    ensure_catalog();
    let dir = std::env::temp_dir().join(format!("carma_daemon_reloadbad_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("project.json"), r#"{ not json"#).unwrap();

    let mut shared = idle_state();
    shared.config_path = dir.join("project.json");
    let env = respond(
        Message::Request {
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
        },
        &shared,
        None,
    );
    match env.message {
        Message::Err { id, error } => {
            assert_eq!(id.as_deref(), Some("abc"));
            assert!(error.starts_with("reload failed"), "{error}");
        }
        other => panic!("expected err, got {other:?}"),
    }

    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn broadcast_reaches_only_matching_subscribers() {
    ensure_catalog();
    let (shared, subscribed) = subscriber_state(&["state", "position"]);
    let (unsub_tx, unsub_rx) = UnixStream::pair().unwrap();
    shared.subscribers.lock().unwrap().push(Subscriber {
        id: 2,
        events: vec!["error".into()],
        writer: Arc::new(Mutex::new(Box::new(unsub_tx) as Box<dyn Write + Send>)),
    });

    broadcast(
        &shared,
        &Message::State {
            state: "recording".into(),
        },
    );

    // The subscribed end receives the state event, and events carry no id.
    let mut reader = event_reader(&subscribed);
    let event = read_event(&mut reader);
    assert_eq!(event["type"], "state");
    assert_eq!(event["state"], "recording");
    assert!(event.get("id").is_none(), "events must not carry an id");

    // A subscriber of only `error` receives nothing.
    unsub_rx
        .set_read_timeout(Some(Duration::from_millis(150)))
        .unwrap();
    let mut line = String::new();
    let got = BufReader::new(unsub_rx.try_clone().unwrap()).read_line(&mut line);
    assert!(
        got.is_err(),
        "a subscriber of other events must receive nothing, got: {line}"
    );
}

#[test]
fn take_finalize_appends_a_source_and_broadcasts_a_staged_config_event() {
    ensure_catalog();
    let dir = std::env::temp_dir().join(format!("carma_daemon_tksrc_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("project.json"),
        r#"{
              "sample_rate": 48000,
              "ticks_per_second": 282240000,
              "sources": [],
              "ports": {
                "inputs": [
                  { "alias": "in-mono" }
                ],
                "outputs": [
                  { "alias": "out-main" }
                ]
              }
            }"#,
    )
    .unwrap();
    let (shared, client) = subscriber_state(&["config", "state"]);
    let shared = {
        let mut s = shared;
        s.config_path = dir.join("project.json");
        s.fake_mode = true;
        s
    };
    let mut reader = event_reader(&client);

    // Record a take in fake mode, let it capture a few frames.
    let env = respond(
        Message::Request {
            id: "rec".into(),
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
        },
        &shared,
        Some(1),
    );
    assert!(matches!(env.message, Message::Ok { .. }), "{env:?}");
    // The record transition is announced; consume it before the stop.
    let rec = read_event(&mut reader);
    assert_eq!(rec["type"], "state");
    assert_eq!(rec["state"], "recording");
    // Let the record worker capture a real number of frames into media/.
    std::thread::sleep(Duration::from_millis(120));

    let env = respond(
        Message::Request {
            id: "stp".into(),
            cmd: "stop".into(),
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
        },
        &shared,
        Some(1),
    );
    let frames = match env.message {
        Message::Ok { result, .. } => result["written_frames"].as_u64().unwrap(),
        other => panic!("expected ok stop, got {other:?}"),
    };
    assert!(frames > 0, "take must have captured frames");

    // The subscriber hears the staged config event (sources) then idle.
    let first = read_event(&mut reader);
    assert_eq!(first["type"], "config");
    assert_eq!(first["effect"], "staged");
    assert!(first["key"].as_str().unwrap().starts_with("sources["));
    let idle = read_event(&mut reader);
    assert_eq!(idle["type"], "state");
    assert_eq!(idle["state"], "idle");

    // The document gained exactly one source entry referencing the take.
    let cfg = config::FileConfig::open(&shared.config_path).unwrap();
    let sources = cfg
        .get("sources")
        .and_then(serde_json::Value::as_array)
        .unwrap();
    assert_eq!(sources.len(), 1);
    assert!(sources[0].get("path").is_none(), "library ref has no path");
    let audio_id = sources[0]["audio"].as_str().expect("library audio ref");
    let audio = config::library::get_audio(audio_id).unwrap();
    assert_eq!(audio.sample_rate, 48000);
    assert_eq!(audio.channels, 2);
    assert_eq!(audio.frames, frames);

    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn take_finalize_outside_media_skips_the_source_silently() {
    ensure_catalog();
    let dir = std::env::temp_dir().join(format!("carma_daemon_tksrcout_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    // The take writes outside media/ (an `-o`-style path), which the registry
    // must skip: no source, no config event.
    let out_dir = std::env::temp_dir().join(format!("carma_out_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&out_dir);
    std::fs::create_dir_all(&out_dir).unwrap();
    let out = out_dir.join("take_x.wav");
    std::fs::write(
        dir.join("project.json"),
        r#"{
              "sources": [],
              "ports": {
                "inputs": [
                  { "alias": "in-mono" }
                ],
                "outputs": [
                  { "alias": "out-main" }
                ]
              }
            }"#,
    )
    .unwrap();

    let mut shared = idle_state();
    shared.config_path = dir.join("project.json");
    shared.fake_mode = true;
    // A take finalizing outside `media/` must be skipped: register takes the
    // file path and no source, no config event goes out.
    register_take_source(&shared, &out, 48000);

    let cfg = config::FileConfig::open(&shared.config_path).unwrap();
    let sources = cfg
        .get("sources")
        .and_then(serde_json::Value::as_array)
        .unwrap();
    assert!(
        sources.is_empty(),
        "outside-media take must not be registered"
    );

    std::fs::remove_dir_all(&dir).ok();
    std::fs::remove_dir_all(&out_dir).ok();
}

#[test]
fn position_and_state_events_flow_to_subscribers_while_a_take_runs() {
    ensure_catalog();
    let dir = std::env::temp_dir().join(format!("carma_daemon_evts_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("project.json"),
        r#"{
              "ports": {
                "inputs": [
                  { "alias": "in-mono" }
                ],
                "outputs": [
                  { "alias": "out-main" }
                ]
              }
            }"#,
    )
    .unwrap();
    let (shared, client) = subscriber_state(&["state", "position", "error"]);
    let shared = {
        let mut s = shared;
        s.config_path = dir.join("project.json");
        s.fake_mode = true;
        s
    };
    let mut reader = event_reader(&client);

    // record: ok, and the subscriber sees the recording transition.
    let env = respond(
        Message::Request {
            id: "rec".into(),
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
        },
        &shared,
        Some(1),
    );
    assert!(matches!(env.message, Message::Ok { .. }), "{env:?}");
    let event = read_event(&mut reader);
    assert_eq!(event["type"], "state");
    assert_eq!(event["state"], "recording");

    // A few supervisor ticks, paced like the daemon's ~20 Hz loop, produce
    // growing position events.
    let mut frames = Vec::new();
    for _ in 0..4 {
        sample_take(&shared);
        let event = read_event(&mut reader);
        assert_eq!(event["type"], "position");
        frames.push(event["frames"].as_u64().unwrap());
        std::thread::sleep(Duration::from_millis(60));
    }
    assert!(frames.windows(2).all(|w| w[0] <= w[1]), "{frames:?}");
    assert!(frames[3] > frames[0], "position must grow, got {frames:?}");

    // stop: ok, and the subscriber sees the idle transition.
    let env = respond(
        Message::Request {
            id: "stp".into(),
            cmd: "stop".into(),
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
        },
        &shared,
        Some(1),
    );
    assert!(matches!(env.message, Message::Ok { .. }), "{env:?}");
    let event = read_event(&mut reader);
    assert_eq!(event["type"], "state");
    assert_eq!(event["state"], "idle");

    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn position_events_report_the_cycling_position_inside_a_loop() {
    ensure_catalog();
    // A forever loop section [0, 4128) makes the daemon's position events
    // cycle inside the section instead of growing past its end.
    let dir = std::env::temp_dir().join(format!("carma_daemon_loop_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let mut tone = Vec::new();
    for _ in 0..4128 * 2 {
        tone.extend_from_slice(&0.25f32.to_le_bytes());
    }
    std::fs::write(
            dir.join("project.json"),
            r#"{
  "sample_rate": 48000,
  "ticks_per_second": 282240000,
  "ports": {
    "outputs": [
      { "alias": "out-main" }
    ]
  },
  "sources": [ { "id": "src-1", "path": "media/tone.wav", "sample_rate": 48000, "channels": 2 } ],
  "tracks": [
    {
      "id": "trk-1",
      "channel": { "gain": { "value": 1.0 }, "output": { "bus": "bus-master" } },
      "clips": [
        {
          "id": "clip-1",
          "position": { "audio": 0 },
          "length": { "audio": 24272640 },
          "content": { "type": "audio", "source": "src-1", "offset": 0 }
        }
      ]
    }
  ],
  "playback": {
    "start": { "audio": 0 },
    "loops": [
      { "id": "loop-1", "start": { "audio": 0 }, "end": { "audio": 24272640 }, "repeat_count": "forever", "enabled": true }
    ]
  },
  "buses": [
    { "id": "bus-master", "name": "Master", "channel": { "output": { "port": "out-main" } } }
  ]
}"#,
        )
        .unwrap();
    // A float32 48k stereo WAV head (no RIFF decode needed by the test,
    // only by `send play`, which this scenario never reaches).
    let mut head = Vec::new();
    head.extend_from_slice(b"RIFF");
    head.extend_from_slice(&(36 + tone.len() as u32).to_le_bytes());
    head.extend_from_slice(b"WAVE");
    head.extend_from_slice(b"fmt ");
    head.extend_from_slice(&16u32.to_le_bytes());
    head.extend_from_slice(&3u16.to_le_bytes());
    head.extend_from_slice(&2u16.to_le_bytes());
    head.extend_from_slice(&48000u32.to_le_bytes());
    head.extend_from_slice(&(48000u32 * 2 * 4).to_le_bytes());
    head.extend_from_slice(&8u16.to_le_bytes());
    head.extend_from_slice(&32u16.to_le_bytes());
    head.extend_from_slice(b"data");
    head.extend_from_slice(&(tone.len() as u32).to_le_bytes());
    let mut file = vec![0u8; 0];
    file.extend_from_slice(&head);
    file.extend_from_slice(&tone);
    std::fs::create_dir_all(dir.join("media")).unwrap();
    std::fs::write(dir.join("media/tone.wav"), file).unwrap();

    let (mut shared, client) = subscriber_state(&["state", "position"]);
    shared.config_path = dir.join("project.json");
    shared.fake_mode = true;
    let mut reader = event_reader(&client);

    let env = respond(
        Message::Request {
            id: "pl".into(),
            cmd: "play".into(),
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
        },
        &shared,
        Some(1),
    );
    assert!(matches!(env.message, Message::Ok { .. }), "{env:?}");
    let state = read_event(&mut reader);
    assert_eq!(state["type"], "state");
    assert_eq!(state["state"], "playing");

    // Supervisor ticks: every position event lies inside the section.
    let mut frames = Vec::new();
    for _ in 0..6 {
        sample_take(&shared);
        let event = read_event(&mut reader);
        assert_eq!(event["type"], "position");
        frames.push(event["frames"].as_u64().unwrap());
        std::thread::sleep(Duration::from_millis(60));
    }
    assert!(
        frames.iter().all(|&f| f < 4128),
        "positions must cycle inside the section, got {frames:?}"
    );
    assert!(
        frames.iter().any(|&f| f > 0),
        "positions must advance, got {frames:?}"
    );

    let env = respond(
        Message::Request {
            id: "st".into(),
            cmd: "stop".into(),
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
        },
        &shared,
        Some(1),
    );
    assert!(matches!(env.message, Message::Ok { .. }), "{env:?}");
    let idle = read_event(&mut reader);
    assert_eq!(idle["type"], "state");
    assert_eq!(idle["state"], "idle");

    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn disk_full_take_broadcasts_error_then_idle_and_finalizes_the_wav() {
    ensure_catalog();
    use recorder::testing::FailAfterWriter;
    use recorder::WavRecorder;
    use std::io::ErrorKind;

    let dir = std::env::temp_dir().join(format!("carma_daemon_df_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("project.json"),
        r#"{
              "ports": {
                "inputs": [
                  { "alias": "in-mono" }
                ],
                "outputs": [
                  { "alias": "out-main" }
                ]
              }
            }"#,
    )
    .unwrap();

    // Room for 300 stereo frames of body before writes start failing.
    let budget = 300 * 2 * 3;
    let factory: ServerRecorderFactory = Arc::new(move |path| {
        let file = std::fs::File::create(path).map_err(|e| RecorderError::Io(e.to_string()))?;
        let writer = FailAfterWriter::new(
            file,
            budget,
            std::io::Error::new(ErrorKind::StorageFull, "no space left on device"),
        );
        let r = WavRecorder::from_writer(writer, 48_000, 2)?;
        Ok(Box::new(r) as Box<dyn Recorder + Send>)
    });
    let (mut shared, client) = subscriber_state(&["error", "state"]);
    shared.config_path = dir.join("project.json");
    shared.recorder_factory = Some(factory);
    shared.fake_mode = true;
    let mut reader = event_reader(&client);

    let env = respond(
        Message::Request {
            id: "rec".into(),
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
        },
        &shared,
        Some(1),
    );
    assert!(matches!(env.message, Message::Ok { .. }), "{env:?}");
    // The subscriber (which opted into `state`) sees the recording
    // transition first, like any take start.
    let recording = read_event(&mut reader);
    assert_eq!(recording["type"], "state");
    assert_eq!(recording["state"], "recording");

    // The worker dies on disk full within the first block; the supervisor
    // must notice, finalize the partial WAV and broadcast error then idle.
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while shared.take.lock().unwrap().is_some() {
        sample_take(&shared);
        assert!(
            std::time::Instant::now() < deadline,
            "take never finalized after the write error"
        );
        std::thread::sleep(Duration::from_millis(10));
    }

    let error = read_event(&mut reader);
    assert_eq!(error["type"], "error");
    assert!(
        error["error"].as_str().unwrap().contains("disk full"),
        "error must name the failure: {error}"
    );
    let idle = read_event(&mut reader);
    assert_eq!(idle["type"], "state");
    assert_eq!(idle["state"], "idle");

    // The partial WAV was finalized: a valid header matching the frames
    // written before the failure.
    let media = dir.join("media");
    let wavs: Vec<_> = std::fs::read_dir(&media)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().and_then(|e| e.to_str()) == Some("wav"))
        .collect();
    assert_eq!(wavs.len(), 1, "one partial take: {wavs:?}");
    let h = recorder::read_wav_header(&wavs[0]).unwrap();
    assert_eq!(u64::from(h.num_frames), 300);

    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn stop_of_a_take_that_died_on_disk_full_broadcasts_error_then_idle() {
    ensure_catalog();
    // The write error races the supervisor: the worker dies, and `stop`
    // is the request that empties the slot before a supervisor tick runs.
    // The stop path itself must announce the failure and the idle
    // transition, or subscribers stay stuck on "recording".
    use recorder::testing::FailAfterWriter;
    use recorder::WavRecorder;
    use std::io::ErrorKind;

    let dir = std::env::temp_dir().join(format!("carma_daemon_stopfail_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("project.json"),
        r#"{
              "ports": {
                "inputs": [
                  { "alias": "in-mono" }
                ],
                "outputs": [
                  { "alias": "out-main" }
                ]
              }
            }"#,
    )
    .unwrap();

    let budget = 300 * 2 * 3;
    let factory: ServerRecorderFactory = Arc::new(move |path| {
        let file = std::fs::File::create(path).map_err(|e| RecorderError::Io(e.to_string()))?;
        let writer = FailAfterWriter::new(
            file,
            budget,
            std::io::Error::new(ErrorKind::StorageFull, "no space left on device"),
        );
        let r = WavRecorder::from_writer(writer, 48_000, 2)?;
        Ok(Box::new(r) as Box<dyn Recorder + Send>)
    });
    let (mut shared, client) = subscriber_state(&["error", "state"]);
    shared.config_path = dir.join("project.json");
    shared.recorder_factory = Some(factory);
    shared.fake_mode = true;
    let mut reader = event_reader(&client);

    let env = respond(
        Message::Request {
            id: "rec".into(),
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
        },
        &shared,
        Some(1),
    );
    assert!(matches!(env.message, Message::Ok { .. }), "{env:?}");
    let recording = read_event(&mut reader);
    assert_eq!(recording["type"], "state");
    assert_eq!(recording["state"], "recording");

    // Wait for the worker to die on the write error; the supervisor tick
    // never runs in this test, so the slot stays occupied until `stop`.
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while !shared
        .take
        .lock()
        .unwrap()
        .as_ref()
        .map(|t| t.engine.write_error().is_some())
        .unwrap_or(false)
    {
        assert!(
            std::time::Instant::now() < deadline,
            "worker never hit the write error"
        );
        std::thread::sleep(Duration::from_millis(10));
    }

    let env = respond(
        Message::Request {
            id: "stp".into(),
            cmd: "stop".into(),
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
        },
        &shared,
        Some(1),
    );
    assert!(matches!(env.message, Message::Err { .. }), "{env:?}");

    let error = read_event(&mut reader);
    assert_eq!(error["type"], "error");
    assert!(
        error["error"].as_str().unwrap().contains("disk full"),
        "error must name the failure: {error}"
    );
    let idle = read_event(&mut reader);
    assert_eq!(idle["type"], "state");
    assert_eq!(idle["state"], "idle");

    // The partial WAV was finalized like the supervisor path does.
    let media = dir.join("media");
    let wavs: Vec<_> = std::fs::read_dir(&media)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().and_then(|e| e.to_str()) == Some("wav"))
        .collect();
    assert_eq!(wavs.len(), 1, "one partial take: {wavs:?}");
    let h = recorder::read_wav_header(&wavs[0]).unwrap();
    assert_eq!(u64::from(h.num_frames), 300);

    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn broadcast_drops_a_subscriber_that_cannot_take_writes() {
    ensure_catalog();
    let (shared, client) = subscriber_state(&["state"]);
    // A second subscriber whose peer end is gone: writes to it fail, and
    // the broadcast must drop it instead of stalling on it.
    let (dead_tx, dead_rx) = UnixStream::pair().unwrap();
    drop(dead_rx);
    shared.subscribers.lock().unwrap().push(Subscriber {
        id: 2,
        events: vec!["state".into()],
        writer: Arc::new(Mutex::new(Box::new(dead_tx) as Box<dyn Write + Send>)),
    });

    broadcast(
        &shared,
        &Message::State {
            state: "recording".into(),
        },
    );

    let ids: Vec<u64> = shared
        .subscribers
        .lock()
        .unwrap()
        .iter()
        .map(|s| s.id)
        .collect();
    assert_eq!(
        ids,
        vec![1],
        "unwritable subscriber must be dropped: {ids:?}"
    );

    // The healthy subscriber still received the event.
    let mut reader = event_reader(&client);
    let event = read_event(&mut reader);
    assert_eq!(event["type"], "state");
    assert_eq!(event["state"], "recording");
}

// --- Live re-plan routing ---

/// Writes a project with one source, one track (two clips), an enabled forever
/// playback loop over `[0, loop_end_frames)` and a Master bus to out-main:
/// identical to the engine replay fixture so a `tracks`/`playback` notify can
/// re-plan the active playback session from the changed document.
fn write_clip_loop_project(dir: &Path, loop_end_frames: u64) {
    std::fs::create_dir_all(dir.join("media")).unwrap();
    let frames = 96_000usize;
    let mut tone = Vec::new();
    for _ in 0..frames {
        tone.extend_from_slice(&[0.25f32.to_le_bytes(), 0.25f32.to_le_bytes()].concat());
    }
    let mut head = Vec::new();
    head.extend_from_slice(b"RIFF");
    head.extend_from_slice(&(36 + tone.len() as u32).to_le_bytes());
    head.extend_from_slice(b"WAVE");
    head.extend_from_slice(b"fmt ");
    head.extend_from_slice(&16u32.to_le_bytes());
    head.extend_from_slice(&3u16.to_le_bytes());
    head.extend_from_slice(&2u16.to_le_bytes());
    head.extend_from_slice(&48000u32.to_le_bytes());
    head.extend_from_slice(&(48000u32 * 2 * 4).to_le_bytes());
    head.extend_from_slice(&8u16.to_le_bytes());
    head.extend_from_slice(&32u16.to_le_bytes());
    head.extend_from_slice(b"data");
    head.extend_from_slice(&(tone.len() as u32).to_le_bytes());
    let mut file = vec![0u8; 0];
    file.extend_from_slice(&head);
    file.extend_from_slice(&tone);
    std::fs::write(dir.join("media/tone.wav"), file).unwrap();

    let ticks = |f: u64| f * 5880;
    std::fs::write(
        dir.join("project.json"),
        format!(
            r#"{{
  "sample_rate": 48000,
  "ticks_per_second": 282240000,
  "ports": {{ "outputs": [ {{ "alias": "out-main" }}, {{ "alias": "out-other" }} ] }},
  "sources": [ {{ "id": "src-1", "path": "media/tone.wav" }} ],
  "tracks": [
    {{
      "id": "trk-1",
      "channel": {{ "gain": {{ "value": 1.0 }}, "output": {{ "bus": "bus-master" }} }},
      "clips": [
        {{ "id": "clip-a", "position": {{ "audio": {} }}, "length": {{ "audio": {} }}, "content": {{ "source": "src-1", "offset": 0 }} }},
        {{ "id": "clip-b", "position": {{ "audio": {} }}, "length": {{ "audio": {} }}, "content": {{ "source": "src-1", "offset": 0 }} }}
      ]
    }}
  ],
  "playback": {{ "start": {{ "audio": 0 }}, "loops": [
    {{ "id": "loop-1", "start": {{ "audio": 0 }}, "end": {{ "audio": {} }}, "repeat_count": "forever", "enabled": true }}
  ] }},
  "buses": [ {{ "id": "bus-master", "channel": {{ "output": {{ "port": "out-main" }} }} }} ]
}}"#,
            ticks(0),
            ticks(24_000),
            ticks(24_000),
            ticks(24_000),
            ticks(loop_end_frames),
        ),
    )
    .unwrap();
}

#[test]
fn tracks_and_playback_loops_notify_replan_the_running_playback() {
    ensure_catalog();
    let dir = std::env::temp_dir().join(format!("carma_daemon_replan_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    write_clip_loop_project(&dir, 48_000);

    let mut shared = idle_state();
    shared.config_path = dir.join("project.json");
    shared.fake_mode = true;

    // Start a playback session with two clips -> two lines.
    let env = respond(
        Message::Request {
            id: "pl".into(),
            cmd: "play".into(),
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
        },
        &shared,
        None,
    );
    assert!(matches!(env.message, Message::Ok { .. }), "{env:?}");
    let line_count = {
        let slot = shared.take.lock().unwrap();
        slot.as_ref().unwrap().engine.playback_line_count()
    };
    assert_eq!(line_count, 2, "two clips plan to two lines");

    // Grow the loop end and notify: the running playback re-plans.
    write_clip_loop_project(&dir, 96_000);
    let env = respond(
        Message::Request {
            id: "c1".into(),
            cmd: "config".into(),
            events: None,
            port: None,
            key: Some("playback.loops[0].end".into()),
            pos: None,
            target: None,
            value: None,
            arm: None,
            track: None,
            on: None,
            pitch: None,
            velocity: None,
        },
        &shared,
        None,
    );
    match env.message {
        Message::Ok { id, result } => {
            assert_eq!(id, "c1");
            assert_eq!(result["effect"], "eligible");
        }
        other => panic!("expected ok, got {other:?}"),
    }
    assert_eq!(
        shared
            .take
            .lock()
            .unwrap()
            .as_ref()
            .unwrap()
            .engine
            .loop_sections_copy()[0]
            .end,
        96_000,
        "the grown loop end must be adopted by the running playback"
    );

    // Remove clip-b and notify tracks: the running plan drops the line.
    let doc = std::fs::read_to_string(dir.join("project.json")).unwrap();
    const LINE: &str = r#"        { "id": "clip-b", "position": { "audio": 141120000 }, "length": { "audio": 141120000 }, "content": { "source": "src-1", "offset": 0 } }"#;
    let with_comma = format!(",\n{LINE}");
    let stripped = if doc.contains(&with_comma) {
        doc.replace(&with_comma, "")
    } else {
        doc.replace(LINE, "")
    };
    std::fs::write(dir.join("project.json"), stripped).unwrap();
    let env = respond(
        Message::Request {
            id: "c2".into(),
            cmd: "config".into(),
            events: None,
            port: None,
            key: Some("tracks[0].clips".into()),
            pos: None,
            target: None,
            value: None,
            arm: None,
            track: None,
            on: None,
            pitch: None,
            velocity: None,
        },
        &shared,
        None,
    );
    assert!(matches!(env.message, Message::Ok { .. }), "{env:?}");
    assert_eq!(
        shared
            .take
            .lock()
            .unwrap()
            .as_ref()
            .unwrap()
            .engine
            .playback_line_count(),
        1,
        "removing a clip must drop its line from the running playback"
    );

    let env = respond(
        Message::Request {
            id: "st".into(),
            cmd: "stop".into(),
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
        },
        &shared,
        None,
    );
    assert!(matches!(env.message, Message::Ok { .. }), "{env:?}");
    std::fs::remove_dir_all(&dir).ok();
}

/// A playback project whose bed can hear live automation: one 0.25 constant
/// clip on `trk-1` (the tone `write_clip_loop_project` lays down), a 120 bpm
/// grid, and no `automation` member yet.
fn write_play_arm_project(dir: &Path) {
    write_clip_loop_project(dir, 48_000);
    std::fs::write(
        dir.join("project.json"),
        r#"{
  "sample_rate": 48000,
  "ticks_per_second": 282240000,
  "ports": { "outputs": [ { "alias": "out-main" } ] },
  "tempo": [ { "at": { "beats": 0 }, "bpm": 120 } ],
  "meter": [ { "at": { "beats": 0 }, "numerator": 4 } ],
  "sources": [ { "id": "src-1", "path": "media/tone.wav" } ],
  "tracks": [ {
    "id": "trk-1",
    "channel": { "gain": { "value": 1.0 }, "output": { "bus": "bus-master" } },
    "clips": [ { "id": "clip-a", "position": { "audio": 0 }, "length": { "audio": 564480000 }, "content": { "source": "src-1", "offset": 0 } } ]
  } ],
  "buses": [ { "id": "bus-master", "channel": { "output": { "port": "out-main" } } } ]
}"#,
    )
    .unwrap();
}

#[test]
fn playback_send_autom_applies_live_unarmed_discards_armed_merges() {
    ensure_catalog();
    let dir = std::env::temp_dir().join(format!("carma_daemon_playarm_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    write_play_arm_project(&dir);
    let (mut shared, client) = subscriber_state(&["config"]);
    shared.config_path = dir.join("project.json");
    shared.fake_mode = true;
    let mut reader = event_reader(&client);

    let play = Message::Request {
        id: "pl".into(),
        cmd: "play".into(),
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
    };
    let env = respond(play, &shared, Some(1));
    assert!(matches!(env.message, Message::Ok { .. }), "{env:?}");

    // Unarmed: the value is acked with its beat, and stopping writes nothing.
    std::thread::sleep(Duration::from_millis(40));
    let env = respond(
        Message::Request {
            id: "a1".into(),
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
        },
        &shared,
        Some(1),
    );
    match env.message {
        Message::Ok { result, .. } => {
            assert_eq!(result["target"], "tracks.trk-1.gain");
            assert_eq!(result["value"], 0.7);
            assert!(result["beat"].as_f64().unwrap() >= 0.0, "got {result}");
        }
        other => panic!("expected ok, got {other:?}"),
    }
    let env = respond(
        Message::Request {
            id: "st1".into(),
            cmd: "stop".into(),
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
        },
        &shared,
        Some(1),
    );
    assert!(matches!(env.message, Message::Ok { .. }), "{env:?}");
    let doc = std::fs::read_to_string(dir.join("project.json")).unwrap();
    assert!(
        !doc.contains("automation"),
        "an unarmed stop must not write automation"
    );

    // Armed: the moves gather in the session episode and stopping merges
    // them into the document, with one staged `config` event per changed
    // curve, exactly like a take finalize.
    let env = respond(
        Message::Request {
            id: "pl2".into(),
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
        },
        &shared,
        Some(1),
    );
    assert!(matches!(env.message, Message::Ok { .. }), "{env:?}");
    std::thread::sleep(Duration::from_millis(40));
    for (id, value) in [("a2", 0.7), ("a3", 0.8)] {
        let env = respond(
            Message::Request {
                id: id.into(),
                cmd: "autom".into(),
                events: None,
                port: None,
                key: None,
                pos: None,
                target: Some("tracks.trk-1.gain".into()),
                value: Some(value),
                arm: None,
                track: None,
                on: None,
                pitch: None,
                velocity: None,
            },
            &shared,
            Some(1),
        );
        assert!(matches!(env.message, Message::Ok { .. }), "{env:?}");
        std::thread::sleep(Duration::from_millis(40));
    }
    let env = respond(
        Message::Request {
            id: "st2".into(),
            cmd: "stop".into(),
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
        },
        &shared,
        Some(1),
    );
    assert!(matches!(env.message, Message::Ok { .. }), "{env:?}");
    let cfg = config::FileConfig::open(&dir.join("project.json")).unwrap();
    let curve = cfg
        .automation()
        .tracks
        .into_iter()
        .find(|(id, _)| id == "trk-1")
        .expect("armed stop must merge the episode into the document")
        .1
        .gain;
    assert_eq!(
        curve.len(),
        3,
        "static lead + both moves survive the merge: {curve:?}"
    );
    assert!(
        (curve[0].value - 1.0).abs() < 1e-9,
        "static lead holds the pre-capture value at beat 0: {curve:?}"
    );
    assert!((curve[1].value - 0.7).abs() < 1e-9, "{curve:?}");
    assert!((curve[2].value - 0.8).abs() < 1e-9, "{curve:?}");
    let event = read_event(&mut reader);
    assert_eq!(event["type"], "config");
    assert_eq!(event["key"], "automation.tracks.trk-1.gain");
    assert_eq!(event["effect"], "staged");

    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn pause_freezes_playback_status_and_play_resumes_it() {
    ensure_catalog();
    let dir = std::env::temp_dir().join(format!("carma_daemon_pause_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    write_clip_loop_project(&dir, 48_000);

    let mut shared = idle_state();
    shared.config_path = dir.join("project.json");
    shared.fake_mode = true;

    // Start playback. The `state` event goes to no one (no subscribers), but
    // the session lives in the daemon slot.
    let env = respond(
        Message::Request {
            id: "pl".into(),
            cmd: "play".into(),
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
        },
        &shared,
        None,
    );
    assert!(matches!(env.message, Message::Ok { .. }), "{env:?}");

    // Let the clock advance past zero.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while status_snapshot(&shared)["position"].as_u64().unwrap() < 800 {
        assert!(
            std::time::Instant::now() < deadline,
            "playback worker stalled"
        );
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let before = status_snapshot(&shared)["position"].as_u64().unwrap();
    assert_eq!(status_snapshot(&shared)["state"], "playing");

    // pause: ok, and subsequent status snapshots keep the same position.
    let env = respond(
        Message::Request {
            id: "ps".into(),
            cmd: "pause".into(),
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
        },
        &shared,
        None,
    );
    assert!(matches!(env.message, Message::Ok { .. }), "{env:?}");
    // The worker checks the pause flag once per render window, so an in-flight
    // window (up to one quantum) can complete after the flag flips — then the
    // engine's agreed pause fade-out draws 0.05 s (2400 frames at 48 kHz) more
    // of audio before the session truly freezes. Wait for the position to
    // settle, then assert it stays frozen from there.
    let fade_frames: u64 = (0.05 * interfaces::SAMPLE_RATE as f64) as u64;
    let settle_deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    let mut settled = status_snapshot(&shared)["position"].as_u64().unwrap();
    loop {
        std::thread::sleep(Duration::from_millis(2));
        let now = status_snapshot(&shared)["position"].as_u64().unwrap();
        if now == settled {
            break;
        }
        assert!(
            std::time::Instant::now() < settle_deadline,
            "paused position never settles"
        );
        settled = now;
    }
    assert!(
        settled <= before + interfaces::QUANTUM as u64 + fade_frames,
        "pause must settle after the in-flight window and the fade-out"
    );
    std::thread::sleep(std::time::Duration::from_millis(120));
    let after = status_snapshot(&shared);
    assert_eq!(after["state"], "paused");
    assert_eq!(after["position"].as_u64().unwrap(), settled);

    // A second pause is a no-op (still ok, still paused).
    let env = respond(
        Message::Request {
            id: "ps2".into(),
            cmd: "pause".into(),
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
        },
        &shared,
        None,
    );
    assert!(matches!(env.message, Message::Ok { .. }), "{env:?}");
    assert_eq!(status_snapshot(&shared)["state"], "paused");

    // send play while paused resumes: status reports playing and position
    // grows from the frozen value.
    let env = respond(
        Message::Request {
            id: "rs".into(),
            cmd: "play".into(),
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
        },
        &shared,
        None,
    );
    assert!(matches!(env.message, Message::Ok { .. }), "{env:?}");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while status_snapshot(&shared)["position"].as_u64().unwrap() <= settled {
        assert!(
            std::time::Instant::now() < deadline,
            "resumed playback worker stalled"
        );
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert_eq!(status_snapshot(&shared)["state"], "playing");
    assert!(status_snapshot(&shared)["position"].as_u64().unwrap() > settled);

    let env = respond(
        Message::Request {
            id: "st".into(),
            cmd: "stop".into(),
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
        },
        &shared,
        None,
    );
    assert!(matches!(env.message, Message::Ok { .. }), "{env:?}");
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn pause_while_idle_or_recording_is_refused() {
    ensure_catalog();
    let dir = std::env::temp_dir().join(format!("carma_daemon_pauseref_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    write_clip_loop_project(&dir, 48_000);

    // Idle: pause refused.
    let shared = {
        let mut s = idle_state();
        s.config_path = dir.join("project.json");
        s.fake_mode = true;
        s
    };
    let env = respond(
        Message::Request {
            id: "ps".into(),
            cmd: "pause".into(),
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
        },
        &shared,
        None,
    );
    match env.message {
        Message::Err { error, .. } => {
            assert!(error.contains("not playing"), "{error}");
        }
        other => panic!("expected err, got {other:?}"),
    }

    // Recording (a take): pause refused.
    let shared = {
        let mut s = shared;
        s.config_path = dir.join("project.json");
        s.fake_mode = true;
        s
    };
    std::fs::write(
        dir.join("project.json"),
        r#"{
          "ports": {
            "inputs": [
              { "alias": "in-mono" }
            ],
            "outputs": [
              { "alias": "out-main" }
            ]
          },
          "metronome": { "enabled": false },
          "tempo": [{"bpm": 120}],
          "meter": [{"numerator": 4}]
        }"#,
    )
    .unwrap();
    let env = respond(
        Message::Request {
            id: "rec".into(),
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
        },
        &shared,
        None,
    );
    assert!(matches!(env.message, Message::Ok { .. }), "{env:?}");
    let env = respond(
        Message::Request {
            id: "ps".into(),
            cmd: "pause".into(),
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
        },
        &shared,
        None,
    );
    match env.message {
        Message::Err { error, .. } => {
            assert!(error.contains("already recording"), "{error}");
        }
        other => panic!("expected err, got {other:?}"),
    }
    // Tear down the still-running take cleanly.
    let env = respond(
        Message::Request {
            id: "st".into(),
            cmd: "stop".into(),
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
        },
        &shared,
        None,
    );
    assert!(matches!(env.message, Message::Ok { .. }), "{env:?}");
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn buses_route_notify_swaps_the_running_playback_sink() {
    ensure_catalog();
    let dir = std::env::temp_dir().join(format!("carma_daemon_buses_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    write_clip_loop_project(&dir, 48_000);

    let mut shared = idle_state();
    shared.config_path = dir.join("project.json");
    shared.fake_mode = true;
    // Start the playback session, wired to the plan-time route (out-main).
    let env = respond(
        Message::Request {
            id: "pl".into(),
            cmd: "play".into(),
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
        },
        &shared,
        None,
    );
    assert!(matches!(env.message, Message::Ok { .. }), "{env:?}");
    assert_eq!(
        shared
            .take
            .lock()
            .unwrap()
            .as_ref()
            .unwrap()
            .engine
            .wired_output_port()
            .as_deref(),
        Some("out-main"),
        "a session starts wired to its plan-time route"
    );

    // Re-route the master bus to the second output port and notify: the live
    // apply swaps the sink at the boundary and the session's route follows.
    let doc = std::fs::read_to_string(dir.join("project.json")).unwrap();
    let doc = doc.replace(
        r#""output": { "port": "out-main" }"#,
        r#""output": { "port": "out-other" }"#,
    );
    std::fs::write(dir.join("project.json"), doc).unwrap();
    let env = respond(
        Message::Request {
            id: "c1".into(),
            cmd: "config".into(),
            events: None,
            port: None,
            key: Some("buses[0].channel.output.port".into()),
            pos: None,
            target: None,
            value: None,
            arm: None,
            track: None,
            on: None,
            pitch: None,
            velocity: None,
        },
        &shared,
        None,
    );
    match env.message {
        Message::Ok { id, result } => {
            assert_eq!(id, "c1");
            assert_eq!(
                result["effect"], "eligible",
                "a buses route is live-eligible"
            );
        }
        other => panic!("expected ok, got {other:?}"),
    }
    assert_eq!(
        shared
            .take
            .lock()
            .unwrap()
            .as_ref()
            .unwrap()
            .engine
            .wired_output_port()
            .as_deref(),
        Some("out-other"),
        "a buses route notify must swap the running playback sink"
    );

    let env = respond(
        Message::Request {
            id: "st".into(),
            cmd: "stop".into(),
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
        },
        &shared,
        None,
    );
    assert!(matches!(env.message, Message::Ok { .. }), "{env:?}");
    std::fs::remove_dir_all(&dir).ok();
}

// --- Ticket 01: count-off as a transport state ---

/// Writes a project whose metronome counts off `count_off_bars` whole bars at
/// 480 bpm in 4/4: a 6000-frame beat, a 24000-frame bar (0.5 s of real-time
/// pre-roll per bar at the fake source's pacing), so count-off scenarios stay
/// fast and a take with one bar is well inside the pre-roll for many tens of
/// milliseconds of test time.
fn write_count_off_project(dir: &Path, count_off_bars: u64) {
    std::fs::write(
        dir.join("project.json"),
        format!(
            r#"{{
  "ports": {{
    "inputs": [ {{ "alias": "in-1" }} ],
    "outputs": [ {{ "alias": "out-main" }} ]
  }},
  "metronome": {{ "enabled": true, "count_off_bars": {count_off_bars}, "first_beat": {{"frequency_hz": 880, "gain": 0.8}}, "other_beats": {{"frequency_hz": 440, "gain": 0.6}}, "output": {{"port": "out-main"}} }},
  "tempo": [ {{"bpm": 480}} ],
  "meter": [ {{"numerator": 4}} ]
}}"#
        ),
    )
    .unwrap();
}

/// Waits until the active take's capture has started (its count-off ended),
/// pumping `sample_take` so the count-off → recording transition fires, then
/// drives one further tick so the announcement is guaranteed delivered.
fn wait_for_capture(shared: &ServerState, label: &str) {
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    loop {
        {
            let slot = shared.take.lock().unwrap();
            if slot
                .as_ref()
                .map(|t| t.engine.capture_started())
                .unwrap_or(true)
            {
                break;
            }
        }
        sample_take(shared);
        assert!(
            std::time::Instant::now() < deadline,
            "{label}: capture never started"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
    sample_take(shared);
}

/// Whether any `.wav` file exists under `dir/media`.
fn media_has_wav(dir: &Path) -> bool {
    media_wav_count(dir) > 0
}

/// Whether the project's last source is a library ref whose global audio file
/// exists on disk.
fn registered_audio_exists(config_path: &Path) -> bool {
    let Ok(cfg) = config::FileConfig::open(config_path) else {
        return false;
    };
    let Some(src) = cfg.sources().pop() else {
        return false;
    };
    let Some(id) = src.audio else {
        return false;
    };
    match config::library::get_audio(&id) {
        Ok(audio) => config::library::audio_file(&audio).exists(),
        Err(_) => false,
    }
}

/// How many `.wav` files exist under `dir/media`.
fn media_wav_count(dir: &Path) -> usize {
    let media = dir.join("media");
    if !media.exists() {
        return 0;
    }
    std::fs::read_dir(&media)
        .unwrap()
        .filter_map(|e| e.ok())
        .filter(|e| e.path().extension().and_then(|x| x.to_str()) == Some("wav"))
        .count()
}

#[test]
fn a_count_off_take_reports_count_off_then_recording_in_status_and_events() {
    ensure_catalog();
    let dir = std::env::temp_dir().join(format!("carma_daemon_co_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    write_count_off_project(&dir, 1);

    let (shared, client) = subscriber_state(&["state"]);
    let shared = {
        let mut s = shared;
        s.config_path = dir.join("project.json");
        s.fake_mode = true;
        s
    };
    let mut reader = event_reader(&client);

    let env = respond(
        Message::Request {
            id: "rec".into(),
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
        },
        &shared,
        Some(1),
    );
    assert!(matches!(env.message, Message::Ok { .. }), "{env:?}");

    // The take starts in the count-off state, before capture splits.
    let offset = shared
        .take
        .lock()
        .unwrap()
        .as_ref()
        .unwrap()
        .engine
        .recording_offset();
    assert_eq!(offset, 24_000, "one count-off bar at 480 bpm in 4/4");
    std::thread::sleep(Duration::from_millis(60));
    let status = status_snapshot(&shared);
    assert_eq!(status["state"], "count-off");
    let pre_roll = status["position"].as_u64().unwrap();
    assert!(
        pre_roll > 0 && pre_roll < offset,
        "pre-roll frames must land between 0 and the offset, got {pre_roll}"
    );
    let event = read_event(&mut reader);
    assert_eq!(event["type"], "state");
    assert_eq!(event["state"], "count-off");

    // Once capture splits the state flips, and the transition is announced
    // exactly once by the supervisor.
    wait_for_capture(&shared, "count-off take");
    assert_eq!(status_snapshot(&shared)["state"], "recording");
    let event = read_event(&mut reader);
    assert_eq!(event["type"], "state");
    assert_eq!(event["state"], "recording");

    // A normal take end finalizes: one WAV, and the idle transition.
    let env = respond(
        Message::Request {
            id: "stp".into(),
            cmd: "stop".into(),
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
        },
        &shared,
        Some(1),
    );
    assert!(matches!(env.message, Message::Ok { .. }), "{env:?}");
    assert_eq!(status_snapshot(&shared)["state"], "idle");
    let event = read_event(&mut reader);
    assert_eq!(event["type"], "state");
    assert_eq!(event["state"], "idle");
    assert!(
        registered_audio_exists(&shared.config_path),
        "a normal take must finalize and register its WAV"
    );
    assert!(
        !media_has_wav(&dir),
        "the registered take moves out of project media"
    );

    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn record_during_count_off_restarts_it_at_frame_0_without_leaving_a_wav() {
    ensure_catalog();
    let dir = std::env::temp_dir().join(format!("carma_daemon_restart_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    write_count_off_project(&dir, 1);

    let shared = {
        let mut s = idle_state();
        s.config_path = dir.join("project.json");
        s.fake_mode = true;
        s
    };

    let env = respond(
        Message::Request {
            id: "rec".into(),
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
        },
        &shared,
        None,
    );
    assert!(matches!(env.message, Message::Ok { .. }), "{env:?}");

    // The count-off advances a while, then `record` re-issued mid-pre-roll
    // restarts: same response shape, and the clock re-begins near frame 0.
    std::thread::sleep(Duration::from_millis(300));
    let before = status_snapshot(&shared);
    assert_eq!(before["state"], "count-off");
    let _env = respond(
        Message::Request {
            id: "rec".into(),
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
        },
        &shared,
        None,
    );
    assert!(matches!(_env.message, Message::Ok { .. }), "{_env:?}");
    std::thread::sleep(Duration::from_millis(60));
    let after = status_snapshot(&shared);
    assert_eq!(after["state"], "count-off");
    let restarted = after["position"].as_u64().unwrap();
    assert!(
        restarted < before["position"].as_u64().unwrap() / 4,
        "count-off must restart near frame 0: before {} after {restarted}",
        before["position"]
    );
    // The restarted take opened a fresh placeholder (the media/ folder holds
    // exactly one WAV); the aborted take's file is gone.
    assert_eq!(
        media_wav_count(&dir),
        1,
        "the aborted take must not leave a second WAV on disk"
    );

    // The restarted take can still be aborted with no file left behind (the
    // fresh placeholder is removed with its take).
    let env = respond(
        Message::Request {
            id: "stp".into(),
            cmd: "stop".into(),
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
        },
        &shared,
        None,
    );
    assert!(matches!(env.message, Message::Ok { .. }), "{env:?}");
    assert_eq!(status_snapshot(&shared)["state"], "idle");
    assert_eq!(
        media_wav_count(&dir),
        0,
        "an aborted count-off take must leave no WAV on disk"
    );

    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn a_restarted_take_still_completes_to_a_finalized_wav() {
    ensure_catalog();
    let dir = std::env::temp_dir().join(format!("carma_daemon_restart_end_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    write_count_off_project(&dir, 1);

    let shared = {
        let mut s = idle_state();
        s.config_path = dir.join("project.json");
        s.fake_mode = true;
        s
    };
    for id in ["rec1", "rec2"] {
        let env = respond(
            Message::Request {
                id: id.into(),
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
            },
            &shared,
            None,
        );
        assert!(matches!(env.message, Message::Ok { .. }), "{env:?}");
        std::thread::sleep(Duration::from_millis(30));
    }

    // The restarted take runs to its capture offset and ends normally: one
    // finalized WAV with frames recorded.
    wait_for_capture(&shared, "restarted take");
    let env = respond(
        Message::Request {
            id: "stp".into(),
            cmd: "stop".into(),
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
        },
        &shared,
        None,
    );
    match env.message {
        Message::Ok { result, .. } => {
            let written = result["written_frames"].as_u64().unwrap();
            assert!(written > 0, "the completed take must record frames");
        }
        other => panic!("expected a normal take end, got {other:?}"),
    }
    assert_eq!(
        media_wav_count(&dir),
        0,
        "the completed take moves its WAV into the global audio library"
    );
    assert!(
        registered_audio_exists(&shared.config_path),
        "a completed take must register its WAV"
    );

    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn stop_during_count_off_aborts_with_no_wav_and_a_distinct_result() {
    ensure_catalog();
    let dir = std::env::temp_dir().join(format!("carma_daemon_abort_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    write_count_off_project(&dir, 1);

    let (shared, client) = subscriber_state(&["state"]);
    let shared = {
        let mut s = shared;
        s.config_path = dir.join("project.json");
        s.fake_mode = true;
        s
    };
    let mut reader = event_reader(&client);

    let env = respond(
        Message::Request {
            id: "rec".into(),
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
        },
        &shared,
        Some(1),
    );
    assert!(matches!(env.message, Message::Ok { .. }), "{env:?}");
    std::thread::sleep(Duration::from_millis(50));
    assert_eq!(status_snapshot(&shared)["state"], "count-off");

    // Stop inside the pre-roll: the abort is reported distinctly from a
    // normal take end, the daemon returns to idle and no WAV is left.
    let env = respond(
        Message::Request {
            id: "stp".into(),
            cmd: "stop".into(),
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
        },
        &shared,
        Some(1),
    );
    match env.message {
        Message::Ok { result, .. } => {
            assert_eq!(result, json!({ "aborted": "count-off" }));
        }
        other => panic!("expected ok abort, got {other:?}"),
    }
    assert_eq!(status_snapshot(&shared)["state"], "idle");
    assert!(
        !media_has_wav(&dir),
        "an aborted count-off take must leave no WAV on disk"
    );

    // Subscribers see the count-off start then the idle transition (no
    // recording event — capture never began).
    let event = read_event(&mut reader);
    assert_eq!(event["state"], "count-off");
    let event = read_event(&mut reader);
    assert_eq!(event["type"], "state");
    assert_eq!(event["state"], "idle");

    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn playback_start_notify_does_not_replan_the_running_session() {
    ensure_catalog();
    let dir = std::env::temp_dir().join(format!("carma_daemon_start_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    write_clip_loop_project(&dir, 48_000);

    let mut shared = idle_state();
    shared.config_path = dir.join("project.json");
    shared.fake_mode = true;
    let env = respond(
        Message::Request {
            id: "pl".into(),
            cmd: "play".into(),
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
        },
        &shared,
        None,
    );
    assert!(matches!(env.message, Message::Ok { .. }), "{env:?}");
    let lines_before = shared
        .take
        .lock()
        .unwrap()
        .as_ref()
        .unwrap()
        .engine
        .playback_line_count();
    assert_eq!(lines_before, 2);

    // A live `playback.start` edit is acked eligible but does not touch the
    // running plan (it only seeds a future send play).
    let env = respond(
        Message::Request {
            id: "c5".into(),
            cmd: "config".into(),
            events: None,
            port: None,
            key: Some("playback.start.audio".into()),
            pos: None,
            target: None,
            value: None,
            arm: None,
            track: None,
            on: None,
            pitch: None,
            velocity: None,
        },
        &shared,
        None,
    );
    match env.message {
        Message::Ok { id, result } => {
            assert_eq!(id, "c5");
            assert_eq!(result["effect"], "eligible");
        }
        other => panic!("expected ok, got {other:?}"),
    }
    assert_eq!(
        shared
            .take
            .lock()
            .unwrap()
            .as_ref()
            .unwrap()
            .engine
            .playback_line_count(),
        lines_before,
        "playback.start must not re-plan the running session"
    );

    let env = respond(
        Message::Request {
            id: "st".into(),
            cmd: "stop".into(),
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
        },
        &shared,
        None,
    );
    assert!(matches!(env.message, Message::Ok { .. }), "{env:?}");
    std::fs::remove_dir_all(&dir).ok();
}

// --- Transport: send move ---

/// A minimal project with 480 bpm in 4/4 (6000-frame beats, 24000-frame bars)
/// and a capture input, so musical positions resolve fast, exactly, and a
/// `record` take can start against the same document.
fn write_move_project(dir: &Path) {
    std::fs::write(
        dir.join("project.json"),
        r#"{
  "ports": {
    "inputs": [ { "alias": "in-1" } ],
    "outputs": [ { "alias": "out-main" } ]
  },
  "metronome": { "enabled": false },
  "tempo": [ {"bpm": 480} ],
  "meter": [ {"numerator": 4} ]
}"#,
    )
    .unwrap();
}

#[test]
fn move_while_idle_stores_a_one_shot_playhead_the_next_play_consumes() {
    ensure_catalog();
    let dir = std::env::temp_dir().join(format!("carma_daemon_move_idle_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    write_move_project(&dir);

    let mut shared = idle_state();
    shared.config_path = dir.join("project.json");
    shared.fake_mode = true;

    // Idle move to bar 3 beat 2 (a 6000-frame beat, a 24000-frame bar).
    let env = respond(
        Message::Request {
            id: "mv".into(),
            cmd: "move".into(),
            events: None,
            port: None,
            key: None,
            pos: Some("3.2".into()),
            target: None,
            value: None,
            arm: None,
            track: None,
            on: None,
            pitch: None,
            velocity: None,
        },
        &shared,
        None,
    );
    assert_eq!(
        env.message,
        Message::Ok {
            id: "mv".into(),
            result: json!({ "position": 54_000 }),
        },
        "{env:?}"
    );
    assert_eq!(
        *shared.playhead.lock().unwrap(),
        Some(54_000),
        "an idle move stores the one-shot playhead"
    );

    // The next play starts the session at the moved frame...
    let env = respond(
        Message::Request {
            id: "pl".into(),
            cmd: "play".into(),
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
        },
        &shared,
        None,
    );
    assert!(matches!(env.message, Message::Ok { .. }), "{env:?}");
    assert_eq!(
        *shared.playhead.lock().unwrap(),
        None,
        "play consumed the override"
    );
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    loop {
        let p = shared
            .take
            .lock()
            .unwrap()
            .as_ref()
            .unwrap()
            .engine
            .session_frames();
        if p >= 54_000 {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "session never reached the one-shot frame, stuck at {p}"
        );
        std::thread::sleep(Duration::from_millis(10));
    }

    // Stop and play again: `playback.start` (0) applies again.
    let env = respond(
        Message::Request {
            id: "st".into(),
            cmd: "stop".into(),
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
        },
        &shared,
        None,
    );
    assert!(matches!(env.message, Message::Ok { .. }), "{env:?}");
    let env = respond(
        Message::Request {
            id: "pl2".into(),
            cmd: "play".into(),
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
        },
        &shared,
        None,
    );
    assert!(matches!(env.message, Message::Ok { .. }), "{env:?}");
    let restarted = shared
        .take
        .lock()
        .unwrap()
        .as_ref()
        .unwrap()
        .engine
        .session_frames();
    assert!(
        restarted < 5_000,
        "a later play must start from playback.start again, got {restarted}"
    );
    let env = respond(
        Message::Request {
            id: "st2".into(),
            cmd: "stop".into(),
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
        },
        &shared,
        None,
    );
    assert!(matches!(env.message, Message::Ok { .. }), "{env:?}");
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn move_while_playing_jumps_the_live_session_and_it_continues() {
    ensure_catalog();
    let dir = std::env::temp_dir().join(format!("carma_daemon_move_play_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    write_move_project(&dir);

    let mut shared = idle_state();
    shared.config_path = dir.join("project.json");
    shared.fake_mode = true;

    let env = respond(
        Message::Request {
            id: "pl".into(),
            cmd: "play".into(),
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
        },
        &shared,
        None,
    );
    assert!(matches!(env.message, Message::Ok { .. }), "{env:?}");
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while shared
        .take
        .lock()
        .unwrap()
        .as_ref()
        .unwrap()
        .engine
        .session_frames()
        < 1_000
    {
        assert!(
            std::time::Instant::now() < deadline,
            "playback worker stalled"
        );
        std::thread::sleep(Duration::from_millis(10));
    }

    // Jump the live session to an absolute frame far ahead.
    let env = respond(
        Message::Request {
            id: "mv".into(),
            cmd: "move".into(),
            events: None,
            port: None,
            key: None,
            pos: Some("100000".into()),
            target: None,
            value: None,
            arm: None,
            track: None,
            on: None,
            pitch: None,
            velocity: None,
        },
        &shared,
        None,
    );
    assert_eq!(
        env.message,
        Message::Ok {
            id: "mv".into(),
            result: json!({ "position": 100_000 }),
        },
        "{env:?}"
    );
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while shared
        .take
        .lock()
        .unwrap()
        .as_ref()
        .unwrap()
        .engine
        .session_frames()
        < 100_000
    {
        assert!(
            std::time::Instant::now() < deadline,
            "session never reached the jumped frame"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    // The position grows from the moved value: playback continues.
    let after_jump = shared
        .take
        .lock()
        .unwrap()
        .as_ref()
        .unwrap()
        .engine
        .session_frames();
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while shared
        .take
        .lock()
        .unwrap()
        .as_ref()
        .unwrap()
        .engine
        .session_frames()
        <= after_jump
    {
        assert!(
            std::time::Instant::now() < deadline,
            "session stopped advancing after the jump"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    let env = respond(
        Message::Request {
            id: "st".into(),
            cmd: "stop".into(),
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
        },
        &shared,
        None,
    );
    assert!(matches!(env.message, Message::Ok { .. }), "{env:?}");
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn move_is_refused_while_a_take_is_recording() {
    ensure_catalog();
    let out =
        std::env::temp_dir().join(format!("carma_daemon_move_rec_{}.wav", std::process::id()));
    let mut engine = CarmaEngine::new();
    engine.start(&out).unwrap();
    let shared = ServerState {
        config_path: PathBuf::from("project.json"),
        take: Mutex::new(Some(ActiveSession {
            engine,
            kind: TakeKind::Recording {
                out: out.clone(),
                audio_track: None,
            },
            capture_announced: true,
            arm: false,
        })),
        playhead: Mutex::new(None),
        subscribers: Mutex::new(Vec::new()),
        next_sub: AtomicU64::new(0),
        fake_mode: false,
        midi_link: None,
        recorder_factory: None,
    };

    let env = respond(
        Message::Request {
            id: "mv".into(),
            cmd: "move".into(),
            events: None,
            port: None,
            key: None,
            pos: Some("1.1".into()),
            target: None,
            value: None,
            arm: None,
            track: None,
            on: None,
            pitch: None,
            velocity: None,
        },
        &shared,
        None,
    );
    assert_eq!(
        env.message,
        Message::Err {
            id: Some("mv".into()),
            error: "cannot move while recording".into(),
        },
        "{env:?}"
    );
    assert_eq!(
        *shared.playhead.lock().unwrap(),
        None,
        "a refused move must change nothing"
    );
    shared
        .take
        .lock()
        .unwrap()
        .take()
        .unwrap()
        .engine
        .stop()
        .unwrap();
    std::fs::remove_file(&out).ok();
}

#[test]
fn move_is_refused_while_an_armed_playback_session_captures() {
    ensure_catalog();
    // A backward jump mid-pass would gather descending episode beats that the
    // stop merge writes in arrival order and the next plan then rejects, so an
    // armed session must refuse `move` exactly like a recording take does.
    let engine = CarmaEngine::new();
    let shared = ServerState {
        config_path: PathBuf::from("project.json"),
        take: Mutex::new(Some(ActiveSession {
            engine,
            kind: TakeKind::Playing,
            capture_announced: false,
            arm: true,
        })),
        playhead: Mutex::new(None),
        subscribers: Mutex::new(Vec::new()),
        next_sub: AtomicU64::new(0),
        fake_mode: false,
        midi_link: None,
        recorder_factory: None,
    };

    let env = respond(
        Message::Request {
            id: "mv".into(),
            cmd: "move".into(),
            events: None,
            port: None,
            key: None,
            pos: Some("1.1".into()),
            target: None,
            value: None,
            arm: None,
            track: None,
            on: None,
            pitch: None,
            velocity: None,
        },
        &shared,
        None,
    );
    assert_eq!(
        env.message,
        Message::Err {
            id: Some("mv".into()),
            error: "cannot move while an armed pass captures automation".into(),
        },
        "{env:?}"
    );
    assert_eq!(
        *shared.playhead.lock().unwrap(),
        None,
        "a refused move must change nothing"
    );
}

#[test]
fn move_is_refused_during_the_count_off_pre_roll() {
    ensure_catalog();
    let dir = std::env::temp_dir().join(format!("carma_daemon_move_co_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    write_count_off_project(&dir, 1);

    let mut shared = idle_state();
    shared.config_path = dir.join("project.json");
    shared.fake_mode = true;

    let env = respond(
        Message::Request {
            id: "rec".into(),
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
        },
        &shared,
        None,
    );
    assert!(matches!(env.message, Message::Ok { .. }), "{env:?}");
    let (recording, offset) = {
        let slot = shared.take.lock().unwrap();
        let active = slot.as_ref().unwrap();
        (
            active.engine.capture_started(),
            active.engine.recording_offset(),
        )
    };
    assert!(
        !recording && offset > 0,
        "take must sit inside its count-off"
    );

    let env = respond(
        Message::Request {
            id: "mv".into(),
            cmd: "move".into(),
            events: None,
            port: None,
            key: None,
            pos: Some("2.1".into()),
            target: None,
            value: None,
            arm: None,
            track: None,
            on: None,
            pitch: None,
            velocity: None,
        },
        &shared,
        None,
    );
    assert_eq!(
        env.message,
        Message::Err {
            id: Some("mv".into()),
            error: "cannot move while recording".into(),
        },
        "{env:?}"
    );
    let env = respond(
        Message::Request {
            id: "st".into(),
            cmd: "stop".into(),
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
        },
        &shared,
        None,
    );
    assert!(matches!(env.message, Message::Ok { .. }), "{env:?}");
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn move_with_missing_or_unparsable_positions_answers_an_error() {
    ensure_catalog();
    let dir = std::env::temp_dir().join(format!("carma_daemon_move_bad_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    write_move_project(&dir);

    let mut shared = idle_state();
    shared.config_path = dir.join("project.json");
    shared.fake_mode = true;

    for (pos, needle) in [
        (None, "move requires a position"),
        (Some("banana".to_string()), "unparsable position"),
        (Some("3.2.0".to_string()), "subdiv must be at least 1"),
        (Some("3.2.9".to_string()), "exceeds"),
    ] {
        let env = respond(
            Message::Request {
                id: "mv".into(),
                cmd: "move".into(),
                events: None,
                port: None,
                key: None,
                pos,
                target: None,
                value: None,
                arm: None,
                track: None,
                on: None,
                pitch: None,
                velocity: None,
            },
            &shared,
            None,
        );
        match env.message {
            Message::Err { error, .. } => {
                assert!(
                    error.contains(needle),
                    "error {error:?} must mention {needle:?}"
                );
            }
            other => panic!("move {needle:?} must err, got {other:?}"),
        }
        assert_eq!(
            *shared.playhead.lock().unwrap(),
            None,
            "a failed move must not store a playhead"
        );
    }
    std::fs::remove_dir_all(&dir).ok();
}

// --- Live automation capture (ticket 01): send autom dispatch ---

/// A project with a `trk-1` track and `bus-master` bus (so `autom` targets
/// validate), a 120 bpm tempo map (so arrival frames convert to beats), input
/// and output ports and an optional count-off pre-roll.
fn write_autom_capture_project(dir: &Path, count_off_bars: u64) {
    std::fs::write(
        dir.join("project.json"),
        format!(
            r#"{{
  "ports": {{
    "inputs": [ {{ "alias": "in-1" }} ],
    "outputs": [ {{ "alias": "out-main" }} ]
  }},
  "metronome": {{ "enabled": true, "count_off_bars": {count_off_bars}, "first_beat": {{"frequency_hz": 880, "gain": 0.8}}, "other_beats": {{"frequency_hz": 440, "gain": 0.6}}, "output": {{"port": "out-main"}} }},
  "tempo": [ {{"at": {{"beats": 0}}, "bpm": 120}} ],
  "meter": [ {{"at": {{"beats": 0}}, "numerator": 4}} ],
  "sources": [],
  "tracks": [ {{"id": "trk-1", "channel": {{"output": {{"bus": "bus-master"}}}}, "clips": []}} ],
  "buses": [ {{"id": "bus-master", "name": "Master", "channel": {{"output": {{"port": "out-main"}}}} }} ]
}}"#
        ),
    )
    .unwrap();
}

/// A `send autom <target> <value>` request (or an `autom` missing a field).
fn autom_request(id: &str, target: Option<&str>, value: Option<f64>) -> Message {
    Message::Request {
        id: id.into(),
        cmd: "autom".into(),
        events: None,
        port: None,
        key: None,
        pos: None,
        target: target.map(|s| s.to_string()),
        value,
        arm: None,
        track: None,
        on: None,
        pitch: None,
        velocity: None,
    }
}

#[test]
fn autom_during_a_take_is_refused_and_nothing_merges() {
    ensure_catalog();
    let dir = std::env::temp_dir().join(format!("carma_auto_refuse_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    write_autom_capture_project(&dir, 0);

    let (mut shared, client) = subscriber_state(&["config", "state", "error"]);
    shared.config_path = dir.join("project.json");
    shared.fake_mode = true;
    let mut reader = event_reader(&client);

    // Record an audio take (no count-off, so recording starts immediately):
    // takes never capture automation, so `send autom` during the take is
    // refused with the armed-pass guidance and nothing is gathered.
    let env = respond(
        Message::Request {
            id: "rec".into(),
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
        },
        &shared,
        Some(1),
    );
    assert!(matches!(env.message, Message::Ok { .. }), "{env:?}");
    let rec = read_event(&mut reader);
    assert_eq!(rec["type"], "state");
    assert_eq!(rec["state"], "recording");

    let refused = respond(
        autom_request("a1", Some("tracks.trk-1.gain"), Some(0.7)),
        &shared,
        None,
    );
    match refused.message {
        Message::Err { id, error } => {
            assert_eq!(id.as_deref(), Some("a1"));
            assert!(
                error.contains("not supported") && error.contains("--arm-automation"),
                "refusal must point at the armed pass, got {error:?}"
            );
        }
        other => panic!("expected err, got {other:?}"),
    }
    // Nothing was captured; the take keeps recording.
    assert!(
        shared
            .take
            .lock()
            .unwrap()
            .as_ref()
            .unwrap()
            .engine
            .automation_episode()
            .is_empty(),
        "a take must never gather an automation episode"
    );

    // Let the record worker capture real frames into media/, then stop: the
    // audio take finalizes its WAV and stages exactly one config event (the
    // `sources[0]` append) — no automation key, because nothing was captured.
    std::thread::sleep(Duration::from_millis(120));
    let stop = respond(
        Message::Request {
            id: "st".into(),
            cmd: "stop".into(),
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
        },
        &shared,
        Some(1),
    );
    let frames = match stop.message {
        Message::Ok { result, .. } => result["written_frames"].as_u64().unwrap(),
        other => panic!("expected ok stop, got {other:?}"),
    };
    assert!(frames > 0, "take must have captured frames");

    let src = read_event(&mut reader);
    assert_eq!(src["type"], "config");
    assert_eq!(src["key"], "sources[0]");
    assert_eq!(src["effect"], "staged");
    let idle = read_event(&mut reader);
    assert_eq!(idle["type"], "state");
    assert_eq!(idle["state"], "idle");

    // The document holds the appended WAV source and no `automation` member.
    let cfg = config::FileConfig::open(&shared.config_path).unwrap();
    let sources = cfg
        .get("sources")
        .and_then(serde_json::Value::as_array)
        .unwrap();
    assert_eq!(sources.len(), 1);
    let audio_id = sources[0]["audio"].as_str().expect("library audio ref");
    assert_eq!(config::library::get_audio(audio_id).unwrap().frames, frames);
    assert!(
        cfg.get("automation").is_none(),
        "no automation must be written by a take"
    );

    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn autom_refuses_when_idle_during_count_off_and_for_bad_targets_but_applies_during_playback() {
    ensure_catalog();
    let dir = std::env::temp_dir().join(format!("carma_auto_ref_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    write_autom_capture_project(&dir, 0);

    let mut shared = idle_state();
    shared.config_path = dir.join("project.json");
    shared.fake_mode = true;

    // Idle: no take to capture into.
    let idle = respond(
        autom_request("i", Some("tracks.trk-1.gain"), Some(0.5)),
        &shared,
        None,
    );
    assert!(matches!(idle.message, Message::Err { .. }), "{idle:?}");

    // Playback session: `autom` during playback is applied live and acked
    // with its beat (an unarmed stop discards it; the armed merge is covered
    // by `playback_send_autom_applies_live_unarmed_discards_armed_merges`).
    let play = respond(
        Message::Request {
            id: "pl".into(),
            cmd: "play".into(),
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
        },
        &shared,
        None,
    );
    assert!(matches!(play.message, Message::Ok { .. }), "{play:?}");
    let during_play = respond(
        autom_request("p", Some("tracks.trk-1.gain"), Some(0.5)),
        &shared,
        None,
    );
    match during_play.message {
        Message::Ok { result, .. } => {
            assert_eq!(result["target"], "tracks.trk-1.gain");
            assert_eq!(result["value"], 0.5);
            assert!(result["beat"].as_f64().unwrap() >= 0.0);
        }
        other => panic!("expected ok during playback, got {other:?}"),
    }
    let stop = respond(
        Message::Request {
            id: "st".into(),
            cmd: "stop".into(),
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
        },
        &shared,
        None,
    );
    assert!(matches!(stop.message, Message::Ok { .. }), "{stop:?}");

    // A take with a one-bar count-off: `autom` before capture is refused.
    let co_dir = std::env::temp_dir().join(format!("carma_auto_co_{}", std::process::id()));
    std::fs::create_dir_all(&co_dir).unwrap();
    write_autom_capture_project(&co_dir, 1);
    let mut cosh = idle_state();
    cosh.config_path = co_dir.join("project.json");
    cosh.fake_mode = true;
    let rec = respond(
        Message::Request {
            id: "rc".into(),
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
        },
        &cosh,
        None,
    );
    assert!(matches!(rec.message, Message::Ok { .. }), "{rec:?}");
    let in_count_off = respond(
        autom_request("c", Some("tracks.trk-1.gain"), Some(0.5)),
        &cosh,
        None,
    );
    assert!(
        matches!(in_count_off.message, Message::Err { .. }),
        "{in_count_off:?}"
    );

    // Unknown id, unknown parameter and a missing value during a taken take.
    let bad_id = respond(
        autom_request("b1", Some("tracks.nope.gain"), Some(0.5)),
        &cosh,
        None,
    );
    assert!(matches!(bad_id.message, Message::Err { .. }), "{bad_id:?}");
    let bad_param = respond(
        autom_request("b2", Some("tracks.trk-1.mute"), Some(0.5)),
        &cosh,
        None,
    );
    assert!(
        matches!(bad_param.message, Message::Err { .. }),
        "{bad_param:?}"
    );
    let no_value = respond(
        autom_request("b3", Some("tracks.trk-1.gain"), None),
        &cosh,
        None,
    );
    assert!(
        matches!(no_value.message, Message::Err { .. }),
        "{no_value:?}"
    );

    std::fs::remove_dir_all(&dir).ok();
    std::fs::remove_dir_all(&co_dir).ok();
}

#[test]
fn stop_merges_the_captured_episode_into_the_document_and_stages_a_config_event() {
    ensure_catalog();
    let dir = std::env::temp_dir().join(format!("carma_merge_daemon_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("project.json"),
        r#"{
  "ports": {
    "inputs": [ { "alias": "in-1" } ],
    "outputs": [ { "alias": "out-main" } ]
  },
  "metronome": { "enabled": true, "count_off_bars": 0, "first_beat": {"frequency_hz": 880, "gain": 0.8}, "other_beats": {"frequency_hz": 440, "gain": 0.6}, "output": {"port": "out-main"} },
  "tempo": [ { "at": { "beats": 0 }, "bpm": 120 } ],
  "meter": [ { "at": { "beats": 0 }, "numerator": 4 } ],
  "sources": [],
  "tracks": [ { "id": "trk-1", "channel": { "output": { "bus": "bus-master" } }, "clips": [] } ],
  "buses": [ { "id": "bus-master", "name": "Master", "channel": { "output": { "port": "out-main" } } } ],
  "automation": { "tracks": { "trk-1": { "gain": [ { "at": { "beats": 16.0 }, "value": 1.0 } ] } } }
}"#,
    )
    .unwrap();
    let (mut shared, client) = subscriber_state(&["config", "state", "error"]);
    shared.config_path = dir.join("project.json");
    shared.fake_mode = true;
    let mut reader = event_reader(&client);

    let rec = respond(
        Message::Request {
            id: "rc2".into(),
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
        },
        &shared,
        Some(1),
    );
    assert!(matches!(rec.message, Message::Ok { .. }), "{rec:?}");
    let state = read_event(&mut reader);
    assert_eq!(state["type"], "state");
    assert_eq!(state["state"], "playing");

    // Capture two gain moves; both are acked with a live beat each. The first
    // move lands a beat comfortably later than 0 (a 120 ms sleep), so the
    // merge deterministically holds the channel's static gain (1.0) at beat 0
    // before it — a fresh replay then starts audible, not at the first
    // captured value.
    std::thread::sleep(Duration::from_millis(120));
    let a = respond(
        autom_request("a", Some("tracks.trk-1.gain"), Some(0.4)),
        &shared,
        None,
    );
    assert!(matches!(a.message, Message::Ok { .. }), "{a:?}");
    std::thread::sleep(Duration::from_millis(30));
    let b = respond(
        autom_request("b", Some("tracks.trk-1.gain"), Some(0.6)),
        &shared,
        None,
    );
    assert!(matches!(b.message, Message::Ok { .. }), "{b:?}");

    // Stop stages one config event per changed curve, then idle.
    let stop = respond(
        Message::Request {
            id: "st".into(),
            cmd: "stop".into(),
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
        },
        &shared,
        Some(1),
    );
    assert!(matches!(stop.message, Message::Ok { .. }), "{stop:?}");

    let cfg_event = read_event(&mut reader);
    assert_eq!(cfg_event["type"], "config");
    assert_eq!(cfg_event["key"], "automation.tracks.trk-1.gain");
    assert_eq!(cfg_event["effect"], "staged");
    let idle = read_event(&mut reader);
    assert_eq!(idle["type"], "state");
    assert_eq!(idle["state"], "idle");

    // The document now holds the static lead at beat 0 (gain 1.0), the two
    // captured points at their recorded beats, and the surviving doc point at
    // beat 16, all ascending.
    let cfg = config::FileConfig::open(&shared.config_path).unwrap();
    let gain = cfg
        .get("automation.tracks.trk-1.gain")
        .and_then(serde_json::Value::as_array)
        .unwrap()
        .clone();
    assert_eq!(gain.len(), 4);
    let beats: Vec<f64> = gain
        .iter()
        .map(|p| p["at"]["beats"].as_f64().unwrap())
        .collect();
    assert_eq!(beats[0], 0.0, "static lead holds from beat 0");
    assert!(beats[0] < beats[1] && beats[1] < beats[2] && beats[2] < beats[3]);
    assert_eq!(
        gain[0]["value"],
        serde_json::json!(1.0),
        "pre-capture static"
    );
    assert_eq!(gain[0]["intp"], "hold");
    assert_eq!(gain[1]["value"], serde_json::json!(0.4));
    assert_eq!(gain[2]["value"], serde_json::json!(0.6));
    assert_eq!(
        gain[3]["value"],
        serde_json::json!(1.0),
        "beat-16 doc point survives"
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn a_failed_merge_announces_an_error_but_the_stop_still_succeeds() {
    ensure_catalog();
    let dir = std::env::temp_dir().join(format!("carma_merge_fail_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    // A read-only `.project.json.lock` sidecar makes `with_project_lock` fail
    // (it can't open the lock read-write) after the take already finalized,
    // exercising the announced-but-kept stop path. `record` only reads
    // project.json — it never touches the lock — so the take still starts;
    // only the merge's locked write fails.
    let project = dir.join("project.json");
    let lock = dir.join(".project.json.lock");
    std::fs::write(&lock, "").unwrap();
    std::fs::write(
        &project,
        r#"{
  "ports": {
    "inputs": [ { "alias": "in-1" } ],
    "outputs": [ { "alias": "out-main" } ]
  },
  "metronome": { "enabled": true, "count_off_bars": 0, "first_beat": {"frequency_hz": 880, "gain": 0.8}, "other_beats": {"frequency_hz": 440, "gain": 0.6}, "output": {"port": "out-main"} },
  "tempo": [ { "at": { "beats": 0 }, "bpm": 120 } ],
  "meter": [ { "at": { "beats": 0 }, "numerator": 4 } ],
  "sources": [],
  "tracks": [ { "id": "trk-1", "channel": { "output": { "bus": "bus-master" } }, "clips": [] } ],
  "buses": [ { "id": "bus-master", "name": "Master", "channel": { "output": { "port": "out-main" } } } ]
}"#,
    )
    .unwrap();
    let mut perms = std::fs::metadata(&lock).unwrap().permissions();
    perms.set_readonly(true);
    std::fs::set_permissions(lock, perms).unwrap();

    let (mut shared, client) = subscriber_state(&["config", "state", "error"]);
    shared.config_path = project.clone();
    shared.fake_mode = true;
    let mut reader = event_reader(&client);

    let rec = respond(
        Message::Request {
            id: "rc2".into(),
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
        },
        &shared,
        Some(1),
    );
    assert!(matches!(rec.message, Message::Ok { .. }), "{rec:?}");
    let state = read_event(&mut reader);
    assert_eq!(state["type"], "state");
    assert_eq!(state["state"], "playing");

    let a = respond(
        autom_request("a", Some("tracks.trk-1.gain"), Some(0.4)),
        &shared,
        None,
    );
    assert!(matches!(a.message, Message::Ok { .. }), "{a:?}");
    std::thread::sleep(Duration::from_millis(30));
    let b = respond(
        autom_request("b", Some("tracks.trk-1.gain"), Some(0.6)),
        &shared,
        None,
    );
    assert!(matches!(b.message, Message::Ok { .. }), "{b:?}");

    let stop = respond(
        Message::Request {
            id: "st".into(),
            cmd: "stop".into(),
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
        },
        &shared,
        Some(1),
    );
    // The stop itself succeeds; the failed merge is a separate error event.
    assert!(matches!(stop.message, Message::Ok { .. }), "{stop:?}");
    let err = read_event(&mut reader);
    assert_eq!(err["type"], "error");
    assert!(
        err["error"]
            .as_str()
            .unwrap()
            .contains("automation curves were not saved"),
        "{err:?}"
    );
    let idle = read_event(&mut reader);
    assert_eq!(idle["type"], "state");
    assert_eq!(idle["state"], "idle");
    assert_eq!(status_snapshot(&shared)["state"], "idle");

    // Restore the lock file's write permission so cleanup can remove the dir.
    use std::os::unix::fs::PermissionsExt;
    let lock = dir.join(".project.json.lock");
    let mut perms = std::fs::metadata(&lock).unwrap().permissions();
    perms.set_mode(0o644);
    std::fs::set_permissions(lock, perms).unwrap();
    std::fs::remove_dir_all(&dir).ok();
}

// --- Ticket 01: note input and the notes-only take ---

/// Writes a project with one audio track (`trk-a`, route-ready) and one midi
/// track (`trk-m`) on a Master bus, plus the optional count-off metronome.
fn write_midi_take_project(dir: &Path, count_off_bars: u64) {
    std::fs::create_dir_all(dir).unwrap();
    std::fs::write(
        dir.join("project.json"),
        format!(
            r#"{{
  "ports": {{
    "inputs": [ {{ "alias": "in-1" }} ],
    "outputs": [ {{ "alias": "out-main" }} ]
  }},
  "metronome": {{ "enabled": true, "count_off_bars": {count_off_bars}, "first_beat": {{"frequency_hz": 880, "gain": 0.8}}, "other_beats": {{"frequency_hz": 440, "gain": 0.6}}, "output": {{"port": "out-main"}} }},
  "tempo": [ {{ "at": {{ "beats": 0 }}, "bpm": 120 }} ],
  "meter": [ {{ "at": {{ "beats": 0 }}, "numerator": 4, "denominator": 4 }} ],
  "sources": [],
  "tracks": [
    {{ "id": "trk-a", "type": "audio", "channel": {{ "output": {{ "bus": "bus-master" }} }}, "clips": [] }},
    {{ "id": "trk-m", "type": "midi", "channel": {{ "gain": {{ "value": 1.0 }}, "pan": {{ "value": 0.0 }}, "mute": {{ "value": false }}, "output": {{ "bus": "bus-master" }} }}, "clips": [] }}
  ],
  "buses": [ {{ "id": "bus-master", "name": "Master", "channel": {{ "output": {{ "port": "out-main" }} }} }} ]
}}"#
        ),
    )
    .unwrap();
}

/// A `record`/`play` request with every optional field empty.
fn take_request(id: &str, cmd: &str) -> Message {
    Message::Request {
        id: id.into(),
        cmd: cmd.into(),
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
    }
}

/// A `record --track` request carrying the target track id.
fn take_track_request(id: &str, track: &str) -> Message {
    Message::Request {
        id: id.into(),
        cmd: "record".into(),
        events: None,
        port: None,
        key: None,
        pos: None,
        target: None,
        value: None,
        arm: None,
        track: Some(track.into()),
        on: None,
        pitch: None,
        velocity: None,
    }
}

/// A `note` request: `on` is the note-on/note-off discrimination, `pitch` the
/// MIDI number and `velocity` the note-on velocity (absent on a note-off).
fn note_request(id: &str, on: bool, pitch: u64, velocity: Option<u64>) -> Message {
    Message::Request {
        id: id.into(),
        cmd: "note".into(),
        events: None,
        port: None,
        key: None,
        pos: None,
        target: None,
        value: None,
        arm: None,
        track: None,
        on: Some(on),
        pitch: Some(pitch),
        velocity,
    }
}

#[test]
fn note_is_refused_when_idle_playing_or_recording_an_audio_take() {
    ensure_catalog();
    let dir = std::env::temp_dir().join(format!("carma_daemon_noteref_{}", std::process::id()));
    write_midi_take_project(&dir, 0);
    let mut shared = idle_state();
    shared.config_path = dir.join("project.json");
    shared.fake_mode = true;

    // Idle: sync err.
    let env = respond(note_request("n1", true, 60, Some(100)), &shared, None);
    assert!(
        matches!(env.message, Message::Err { ref error, .. } if error.contains("no midi take recording")),
        "{env:?}"
    );

    // During a playback session: sync err.
    let env = respond(take_request("p1", "play"), &shared, None);
    assert!(matches!(env.message, Message::Ok { .. }), "{env:?}");
    let env = respond(note_request("n2", true, 60, Some(100)), &shared, None);
    assert!(
        matches!(env.message, Message::Err { ref error, .. } if error.contains("no midi take recording")),
        "{env:?}"
    );
    let env = respond(take_request("s1", "stop"), &shared, None);
    assert!(matches!(env.message, Message::Ok { .. }), "{env:?}");

    // During an audio take: the distinct take-time refusal.
    let env = respond(take_request("r2", "record"), &shared, None);
    assert!(matches!(env.message, Message::Ok { .. }), "{env:?}");
    let env = respond(note_request("n3", true, 60, Some(100)), &shared, None);
    assert!(
        matches!(env.message, Message::Err { ref error, .. } if error.contains("an audio take is recording")),
        "{env:?}"
    );
    let env = respond(take_request("s2", "stop"), &shared, None);
    assert!(matches!(env.message, Message::Ok { .. }), "{env:?}");
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn notes_take_echoes_ok_broadcasts_and_merges_one_clip_at_stop() {
    ensure_catalog();
    let dir = std::env::temp_dir().join(format!("carma_daemon_notetake_{}", std::process::id()));
    write_midi_take_project(&dir, 0);
    let (shared, client) = subscriber_state(&["note", "config", "state"]);
    let shared = {
        let mut s = shared;
        s.config_path = dir.join("project.json");
        s.fake_mode = true;
        s
    };
    let mut reader = event_reader(&client);

    let env = respond(take_track_request("r1", "trk-m"), &shared, Some(1));
    let track = match env.message {
        Message::Ok { result, .. } => result["track"].as_str().unwrap().to_string(),
        other => panic!("expected ok record --track, got {other:?}"),
    };
    assert_eq!(track, "trk-m");
    wait_for_capture(&shared, "notes take");
    let rec = read_event(&mut reader);
    assert_eq!(rec["type"], "state");
    assert_eq!(rec["state"], "recording");

    // Note on/off pair: ok echo carries the gate = off − on frame span, and
    // the subscriber hears the paired events (the off event carries it too).
    let env = respond(note_request("n1", true, 60, Some(100)), &shared, Some(1));
    assert!(matches!(env.message, Message::Ok { .. }), "{env:?}");
    let on_ev = read_event(&mut reader);
    assert_eq!(on_ev["type"], "note");
    assert_eq!(on_ev["on"], true);
    assert_eq!(on_ev["pitch"], 60);
    assert_eq!(on_ev["velocity"], 100);
    assert!(on_ev.get("gate").is_none(), "a note-on event has no gate");

    std::thread::sleep(Duration::from_millis(5));
    let env = respond(note_request("n2", false, 60, None), &shared, Some(1));
    let g1 = match env.message {
        Message::Ok { result, .. } => result["gate"].as_u64().unwrap(),
        other => panic!("expected ok note-off, got {other:?}"),
    };
    assert!(
        g1 > 0,
        "the gate must equal the off − on frame span, got {g1}"
    );
    let off_ev = read_event(&mut reader);
    assert_eq!(off_ev["type"], "note");
    assert_eq!(off_ev["on"], false);
    assert_eq!(off_ev["pitch"], 60);
    assert_eq!(
        off_ev["gate"].as_u64().unwrap(),
        g1,
        "the event carries the echoed gate"
    );

    // A stray off (no pending on) is ok with gate 0 and broadcasts gate 0.
    let env = respond(note_request("n3", false, 61, None), &shared, Some(1));
    assert_eq!(
        match env.message {
            Message::Ok { result, .. } => result["gate"].as_u64().unwrap(),
            other => panic!("expected ok stray off, got {other:?}"),
        },
        0,
        "a stray off closes nothing"
    );
    let stray = read_event(&mut reader);
    assert_eq!(stray["on"], false);
    assert_eq!(stray["pitch"], 61);
    assert_eq!(stray["gate"].as_u64().unwrap(), 0);

    // A second note completes the episode (velocity from its on).
    let env = respond(note_request("n4", true, 64, Some(90)), &shared, Some(1));
    assert!(matches!(env.message, Message::Ok { .. }), "{env:?}");
    let _ = read_event(&mut reader);
    std::thread::sleep(Duration::from_millis(5));
    let env = respond(note_request("n5", false, 64, None), &shared, Some(1));
    assert!(matches!(env.message, Message::Ok { .. }), "{env:?}");
    let _ = read_event(&mut reader);

    // Status reports the notes-only take with its episode size.
    let env = respond(take_request("st1", "status"), &shared, Some(1));
    let take = match env.message {
        Message::Ok { result, .. } => result["take"].clone(),
        other => panic!("expected ok status, got {other:?}"),
    };
    assert_eq!(take["track"], "trk-m");
    assert_eq!(take["notes"], 2);

    // Stop merges the episode into one clip and announces the document write.
    let env = respond(take_request("stp", "stop"), &shared, Some(1));
    match env.message {
        Message::Ok { result, .. } => {
            assert_eq!(result["notes"], 2, "stop reports the merged notes")
        }
        other => panic!("expected ok stop, got {other:?}"),
    }
    let cfg_ev = read_event(&mut reader);
    assert_eq!(cfg_ev["type"], "config");
    assert_eq!(cfg_ev["effect"], "staged");
    let key = cfg_ev["key"].as_str().unwrap();
    assert!(
        key.starts_with("tracks["),
        "key must name the track surface: {key}"
    );
    assert!(
        key.contains(".clips["),
        "key must name the appended clip: {key}"
    );
    let idle = read_event(&mut reader);
    assert_eq!(idle["type"], "state");
    assert_eq!(idle["state"], "idle");

    // The document gained exactly one midi clip at the take-start beat with
    // the two captured notes (velocities from their ons, positive gates).
    let cfg = config::FileConfig::open(&shared.config_path).unwrap();
    let midi = cfg
        .tracks()
        .into_iter()
        .find(|t| t.id.as_deref() == Some("trk-m"))
        .unwrap();
    assert_eq!(midi.midi_clips.len(), 1);
    let clip = &midi.midi_clips[0];
    assert_eq!(
        clip.position_beats, 0.0,
        "take starts at beat 0 (no pre-roll)"
    );
    assert_eq!(clip.notes.len(), 2);
    let pitches: Vec<u8> = clip.notes.iter().map(|n| n.pitch).collect();
    let velocities: Vec<u8> = clip.notes.iter().map(|n| n.velocity).collect();
    assert_eq!(pitches, vec![60, 64], "notes stay sorted by onset");
    assert_eq!(velocities, vec![100, 90], "velocities come from each on");
    assert!(clip
        .notes
        .iter()
        .all(|n| n.at_beats >= 0.0 && n.gate_beats > 0.0));
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn a_notes_take_aborted_in_count_off_changes_nothing() {
    ensure_catalog();
    let dir = std::env::temp_dir().join(format!("carma_daemon_noteabort_{}", std::process::id()));
    // 2 bars of 4/4 at 120 bpm: an 8-beat (4-second real-time) pre-roll, so
    // the stop below lands well inside it.
    write_midi_take_project(&dir, 2);
    let mut shared = idle_state();
    shared.config_path = dir.join("project.json");
    shared.fake_mode = true;

    let env = respond(take_track_request("r1", "trk-m"), &shared, None);
    assert!(matches!(env.message, Message::Ok { .. }), "{env:?}");
    // A note inside the pre-roll is dropped and never merges.
    let env = respond(note_request("n1", true, 60, Some(100)), &shared, None);
    assert!(matches!(env.message, Message::Ok { .. }), "{env:?}");
    let env = respond(note_request("n2", false, 60, None), &shared, None);
    assert!(matches!(env.message, Message::Ok { .. }), "{env:?}");
    let env = respond(take_request("stp", "stop"), &shared, None);
    let aborted = match env.message {
        Message::Ok { result, .. } => result["aborted"].as_str().unwrap().to_string(),
        other => panic!("expected the distinct abort result, got {other:?}"),
    };
    assert_eq!(aborted, "count-off");
    // The document is untouched: no track clips, no source.
    let cfg = config::FileConfig::open(&shared.config_path).unwrap();
    let midi = cfg
        .tracks()
        .into_iter()
        .find(|t| t.id.as_deref() == Some("trk-m"))
        .unwrap();
    assert!(midi.midi_clips.is_empty(), "an aborted take merges nothing");
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn a_pre_rolled_notes_take_announces_count_off_then_recording() {
    ensure_catalog();
    let dir =
        std::env::temp_dir().join(format!("carma_daemon_notecountoff_{}", std::process::id()));
    // 1 bar of 4/4 at 120 bpm: a 4-beat (2-second real-time) pre-roll, so
    // the record response must announce `count-off`, not `recording` — the
    // transition is announced once when the pre-roll ends.
    write_midi_take_project(&dir, 1);
    let (shared, client) = subscriber_state(&["state", "note"]);
    let shared = {
        let mut s = shared;
        s.config_path = dir.join("project.json");
        s.fake_mode = true;
        s
    };
    let mut reader = event_reader(&client);

    let env = respond(take_track_request("r1", "trk-m"), &shared, Some(1));
    assert!(matches!(env.message, Message::Ok { .. }), "{env:?}");
    let state = read_event(&mut reader);
    assert_eq!(state["type"], "state");
    assert_eq!(
        state["state"], "count-off",
        "a pre-rolled notes take starts in count-off"
    );

    // A note-on without a velocity inside the pre-roll is accepted (dropped
    // at push time, never sounds) and broadcasts the effective 0-127 default,
    // matching what the episode would capture.
    let env = respond(note_request("n1", true, 60, None), &shared, Some(1));
    assert!(matches!(env.message, Message::Ok { .. }), "{env:?}");
    let note = read_event(&mut reader);
    assert_eq!(note["type"], "note");
    assert_eq!(note["on"], true);
    assert_eq!(note["pitch"], 60);
    assert_eq!(note["velocity"], 100);

    // Capture start flips the announced state exactly once.
    wait_for_capture(&shared, "pre-rolled notes take");
    let state = read_event(&mut reader);
    assert_eq!(state["type"], "state");
    assert_eq!(state["state"], "recording");
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn a_notes_take_merge_failure_announces_an_error_and_the_stop_still_succeeds() {
    ensure_catalog();
    let dir = std::env::temp_dir().join(format!("carma_daemon_notefail_{}", std::process::id()));
    write_midi_take_project(&dir, 0);
    let (shared, client) = subscriber_state(&["error", "state"]);
    let shared = {
        let mut s = shared;
        s.config_path = dir.join("project.json");
        s.fake_mode = true;
        s
    };
    let mut reader = event_reader(&client);

    let env = respond(take_track_request("r1", "trk-m"), &shared, Some(1));
    assert!(matches!(env.message, Message::Ok { .. }), "{env:?}");
    wait_for_capture(&shared, "notes take");
    let _ = read_event(&mut reader); // the state: recording transition
                                     // (the subscriber only opted into error/state, so the note events are
                                     // not read here).
    let env = respond(note_request("n1", true, 60, Some(100)), &shared, Some(1));
    assert!(matches!(env.message, Message::Ok { .. }), "{env:?}");
    std::thread::sleep(Duration::from_millis(5));
    let env = respond(note_request("n2", false, 60, None), &shared, Some(1));
    assert!(matches!(env.message, Message::Ok { .. }), "{env:?}");

    // The target track vanishes from the document before the stop: the merge
    // is refused, the failure is announced, and the stop still reports ok.
    let text = std::fs::read_to_string(shared.config_path.clone()).unwrap();
    let mut doc: serde_json::Value = serde_json::from_str(&text).unwrap();
    let tracks = doc["tracks"].as_array_mut().unwrap();
    tracks.retain(|t| t["id"] != "trk-m");
    std::fs::write(
        &shared.config_path,
        serde_json::to_string_pretty(&doc).unwrap(),
    )
    .unwrap();

    let env = respond(take_request("stp", "stop"), &shared, Some(1));
    match env.message {
        Message::Ok { result, .. } => assert_eq!(result["notes"], 1),
        other => panic!("a merge failure must not fail the stop, got {other:?}"),
    }
    let err_ev = read_event(&mut reader);
    assert_eq!(err_ev["type"], "error");
    assert!(
        err_ev["error"]
            .as_str()
            .unwrap()
            .contains("midi notes were not saved"),
        "{}",
        err_ev
    );
    let idle = read_event(&mut reader);
    assert_eq!(idle["type"], "state");
    assert_eq!(idle["state"], "idle");
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn record_track_refuses_usage_errors_before_start() {
    ensure_catalog();
    let dir = std::env::temp_dir().join(format!("carma_daemon_noterefc_{}", std::process::id()));
    write_midi_take_project(&dir, 0);
    let mut shared = idle_state();
    shared.config_path = dir.join("project.json");
    shared.fake_mode = true;

    // An `--input-port` given alongside a midi `--track` target is refused
    // before start: a notes-only take has no capture port.
    let env = respond(
        Message::Request {
            id: "r1".into(),
            cmd: "record".into(),
            events: None,
            port: Some("in-1".into()),
            key: None,
            pos: None,
            target: None,
            value: None,
            arm: None,
            track: Some("trk-m".into()),
            on: None,
            pitch: None,
            velocity: None,
        },
        &shared,
        None,
    );
    assert!(
        matches!(env.message, Message::Err { ref error, .. } if error.contains("mutually exclusive")),
        "{env:?}"
    );

    // An unknown track id fails before start (the daemon dispatches on the
    // track kind, so the id itself is the first thing validated).
    let env = respond(take_track_request("r2", "trk-nope"), &shared, None);
    assert!(
        matches!(env.message, Message::Err { ref error, .. } if error.contains("no track with id trk-nope")),
        "{env:?}"
    );

    // `--track` with an audio id on the *notes-only* path shape is refused
    // too when a port is involved; without a port an audio target records a
    // normal take (covered by record_into_audio_track_* below).
    let env = respond(
        Message::Request {
            id: "r4".into(),
            cmd: "record".into(),
            events: None,
            port: Some("in-1".into()),
            key: None,
            pos: None,
            target: None,
            value: None,
            arm: None,
            track: Some("trk-a".into()),
            on: None,
            pitch: None,
            velocity: None,
        },
        &shared,
        None,
    );
    assert!(matches!(env.message, Message::Ok { .. }), "{env:?}");
    let env = respond(take_request("s1", "stop"), &shared, None);
    assert!(matches!(env.message, Message::Ok { .. }), "{env:?}");
    std::fs::remove_dir_all(&dir).ok();
}

/// A record-into-audio-track project: one audio track (`trk-a`) on the
/// Master bus, the shared fake surface, count_off_bars pre-roll.
fn write_audio_track_project(dir: &Path, count_off_bars: u64) {
    std::fs::create_dir_all(dir).unwrap();
    std::fs::write(
        dir.join("project.json"),
        format!(
            r#"{{
  "sample_rate": 48000,
  "ticks_per_second": 282240000,
  "ports": {{
    "inputs": [ {{ "alias": "in-1" }} ],
    "outputs": [ {{ "alias": "out-main" }} ]
  }},
  "metronome": {{ "enabled": true, "count_off_bars": {count_off_bars}, "first_beat": {{"frequency_hz": 880, "gain": 0.8}}, "other_beats": {{"frequency_hz": 440, "gain": 0.6}}, "output": {{"port": "out-main"}} }},
  "tempo": [ {{ "at": {{ "beats": 0 }}, "bpm": 120 }} ],
  "meter": [ {{ "at": {{ "beats": 0 }}, "numerator": 4, "denominator": 4 }} ],
  "sources": [],
  "tracks": [
    {{ "id": "trk-a", "type": "audio", "channel": {{ "gain": {{ "value": 1.0 }}, "mute": {{ "value": false }}, "output": {{ "bus": "bus-master" }} }}, "clips": [] }}
  ],
  "buses": [ {{ "id": "bus-master", "name": "Master", "channel": {{ "output": {{ "port": "out-main" }} }} }} ]
}}"#
        ),
    )
    .unwrap();
}

#[test]
fn record_into_audio_track_finalizes_the_source_and_appends_a_clip_at_stop() {
    ensure_catalog();
    let dir = std::env::temp_dir().join(format!("carma_daemon_audtake_{}", std::process::id()));
    write_audio_track_project(&dir, 0);
    let (shared, client) = subscriber_state(&["config", "state"]);
    let shared = {
        let mut s = shared;
        s.config_path = dir.join("project.json");
        s.fake_mode = true;
        s
    };
    let mut reader = event_reader(&client);

    // `--track trk-a` records today's audio take onto the track.
    let env = respond(take_track_request("r1", "trk-a"), &shared, Some(1));
    match env.message {
        Message::Ok { result, .. } => {
            assert!(
                result["out"].as_str().unwrap().contains("media/"),
                "{result}"
            )
        }
        other => panic!("expected ok record --track audio, got {other:?}"),
    }
    let rec = read_event(&mut reader);
    assert_eq!(rec["type"], "state");
    assert_eq!(rec["state"], "recording");
    wait_for_capture(&shared, "audio-track take");
    std::thread::sleep(Duration::from_millis(120));

    let env = respond(take_request("stp", "stop"), &shared, Some(1));
    let frames = match env.message {
        Message::Ok { result, .. } => result["written_frames"].as_u64().unwrap(),
        other => panic!("expected ok stop, got {other:?}"),
    };
    assert!(frames > 0);

    // The stop announces the source append, the clip append, then idle.
    let src_ev = read_event(&mut reader);
    assert_eq!(src_ev["type"], "config");
    assert_eq!(src_ev["effect"], "staged");
    assert!(
        src_ev["key"].as_str().unwrap().starts_with("sources["),
        "{src_ev}"
    );
    let clip_ev = read_event(&mut reader);
    assert_eq!(clip_ev["type"], "config");
    assert_eq!(clip_ev["effect"], "staged");
    assert_eq!(clip_ev["key"].as_str().unwrap(), "tracks[0].clips[0]");
    let idle = read_event(&mut reader);
    assert_eq!(idle["type"], "state");
    assert_eq!(idle["state"], "idle");

    // The WAV registered as one source; the track gained one clip at the
    // take-start position 0 with the recorded frame length and referencing
    // that source — ready to play back immediately.
    let cfg = config::FileConfig::open(&shared.config_path).unwrap();
    let sources = cfg
        .get("sources")
        .and_then(serde_json::Value::as_array)
        .unwrap();
    assert_eq!(sources.len(), 1);
    let track = &cfg.tracks()[0];
    assert_eq!(track.clips.len(), 1);
    assert_eq!(
        track.clips[0].position_ticks, 0,
        "no pre-roll: the take starts at 0"
    );
    assert_eq!(
        track.clips[0].length_ticks,
        Some(cfg.frame_to_tick(frames).unwrap()),
        "the clip length is the recorded frame span in ticks"
    );
    assert_eq!(track.clips[0].source, sources[0]["id"].as_str().unwrap());
    assert_eq!(track.midi_clips.len(), 0);
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn record_into_audio_track_anchors_the_clip_at_the_project_start() {
    ensure_catalog();
    let dir = std::env::temp_dir().join(format!("carma_daemon_audco_{}", std::process::id()));
    // 1 bar of 4/4 at 120 bpm: a 96 000-frame pre-roll, so the take started
    // 96 000 frames into its session, but the WAV already begins at capture
    // and the clip must anchor at position 0 — the count-off is a performer
    // cue, not arrangement space.
    write_audio_track_project(&dir, 1);
    let mut shared = idle_state();
    shared.config_path = dir.join("project.json");
    shared.fake_mode = true;

    let env = respond(take_track_request("r1", "trk-a"), &shared, None);
    assert!(matches!(env.message, Message::Ok { .. }), "{env:?}");
    wait_for_capture(&shared, "pre-rolled audio-track take");
    // Confirm the pre-roll really ran before the stop.
    let offset = shared
        .take
        .lock()
        .unwrap()
        .as_ref()
        .unwrap()
        .engine
        .recording_offset();
    assert_eq!(offset, 96_000);
    std::thread::sleep(Duration::from_millis(80));
    let env = respond(take_request("stp", "stop"), &shared, None);
    assert!(matches!(env.message, Message::Ok { .. }), "{env:?}");

    let cfg = config::FileConfig::open(&shared.config_path).unwrap();
    let track = &cfg.tracks()[0];
    assert_eq!(track.clips.len(), 1);
    assert_eq!(
        track.clips[0].position_ticks, 0,
        "the clip anchors at the project start, not the count-off end"
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn record_without_track_still_places_no_clip() {
    ensure_catalog();
    let dir = std::env::temp_dir().join(format!("carma_daemon_audplain_{}", std::process::id()));
    write_audio_track_project(&dir, 0);
    let mut shared = idle_state();
    shared.config_path = dir.join("project.json");
    shared.fake_mode = true;

    // A plain take (no `--track`) records and registers its source exactly
    // as before — and never touches the track surface.
    let env = respond(take_request("r1", "record"), &shared, None);
    assert!(matches!(env.message, Message::Ok { .. }), "{env:?}");
    std::thread::sleep(Duration::from_millis(120));
    let env = respond(take_request("stp", "stop"), &shared, None);
    let frames = match env.message {
        Message::Ok { result, .. } => result["written_frames"].as_u64().unwrap(),
        other => panic!("expected ok stop, got {other:?}"),
    };
    assert!(frames > 0);

    let cfg = config::FileConfig::open(&shared.config_path).unwrap();
    assert_eq!(
        cfg.tracks()[0].clips.len(),
        0,
        "no --track: no clip is placed"
    );
    assert!(cfg.sources().len() == 1, "the source registers as today");
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn record_into_audio_track_accepts_and_validates_the_input_port() {
    ensure_catalog();
    let dir = std::env::temp_dir().join(format!("carma_daemon_audport_{}", std::process::id()));
    write_audio_track_project(&dir, 0);
    let mut shared = idle_state();
    shared.config_path = dir.join("project.json");
    shared.fake_mode = true;

    // An explicit `--input-port` with an audio target records (the take is a
    // real audio take, so the capture port applies).
    let env = respond(
        Message::Request {
            id: "r1".into(),
            cmd: "record".into(),
            events: None,
            port: Some("in-1".into()),
            key: None,
            pos: None,
            target: None,
            value: None,
            arm: None,
            track: Some("trk-a".into()),
            on: None,
            pitch: None,
            velocity: None,
        },
        &shared,
        None,
    );
    assert!(matches!(env.message, Message::Ok { .. }), "{env:?}");
    let env = respond(take_request("s1", "stop"), &shared, None);
    assert!(matches!(env.message, Message::Ok { .. }), "{env:?}");

    // An unknown port with an audio target fails before start.
    let env = respond(
        Message::Request {
            id: "r2".into(),
            cmd: "record".into(),
            events: None,
            port: Some("in-nope".into()),
            key: None,
            pos: None,
            target: None,
            value: None,
            arm: None,
            track: Some("trk-a".into()),
            on: None,
            pitch: None,
            velocity: None,
        },
        &shared,
        None,
    );
    assert!(
        matches!(env.message, Message::Err { ref error, .. } if error.contains("unknown input alias \"in-nope\"") && error.contains("fake-input-1")),
        "{env:?}"
    );
    std::fs::remove_dir_all(&dir).ok();
}
