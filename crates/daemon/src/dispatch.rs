//! Maps one request message to one response: version check, then dispatch to
//! the status/subscribe/config/reload/record/play/pause/stop handlers,
//! broadcasting the state transitions the session starts and ends announce.

use protocol::{Envelope, Message, VERSION};

use crate::controls::{config_notify, reload_document, subscribe};
use crate::events::broadcast;
use crate::session::{
    session_autom, session_move, session_note, session_pause, session_play, session_record,
    session_stop, status_snapshot,
};
use crate::state::{ActiveSession, ServerState, StopResult, TakeKind};

/// Checks the wire version, then maps the request to its response. A message
/// under a version the daemon does not speak is refused with an `err`, echoing
/// the request's id when the message carries one.
pub fn respond_envelope(env: Envelope, shared: &ServerState, sub: Option<u64>) -> Envelope {
    if env.v != VERSION {
        return Envelope::new(Message::Err {
            id: message_id(&env.message),
            error: format!("unsupported protocol version: {}", env.v),
        });
    }
    respond(env.message, shared, sub)
}

/// Extracts a well-formed message's `id`, if it has one, so a version-mismatch
/// error can echo it.
fn message_id(msg: &Message) -> Option<String> {
    match msg {
        Message::Request { id, .. } | Message::Ok { id, .. } => Some(id.clone()),
        Message::Err { id, .. } => id.clone(),
        _ => None,
    }
}

/// Maps one request message to one response: `status` answers with the current
/// snapshot, `subscribe` sets the connection's event filter, `record` plans
/// and starts a take (broadcasting the recording transition), `stop`
/// finalizes the active take (broadcasting idle, or error + idle when the
/// take died on a write failure), `config` feeds a live-document notify
/// (broadcasting its applied/staged outcome), `reload` forces a full re-read
/// of the document (broadcasting its ack), unknown commands get an `err`
/// echoing the request's id, and any non-request message is an `err` without
/// an id.
pub fn respond(msg: Message, shared: &ServerState, sub: Option<u64>) -> Envelope {
    match msg {
        Message::Request {
            id,
            cmd,
            events,
            port,
            key,
            pos,
            target,
            value,
            arm,
            track,
            on,
            pitch,
            velocity,
        } => match cmd.as_str() {
            "status" => Envelope::new(Message::Ok {
                id,
                result: status_snapshot(shared),
            }),
            "autom" => match session_autom(shared, target, value) {
                Ok(result) => Envelope::new(Message::Ok { id, result }),
                Err(error) => Envelope::new(Message::Err {
                    id: Some(id),
                    error,
                }),
            },
            "note" => match session_note(shared, on, pitch, velocity) {
                Ok((result, gate, vel)) => {
                    // The paired note lands in the take's episode and is
                    // announced to any note subscriber: the echo and the
                    // event carry the same gate so a subscriber can pair
                    // them by id/pitch, and the effective velocity (the
                    // request's, or the 0-127 default) so the event matches
                    // what the episode captured.
                    broadcast(
                        shared,
                        &Message::Note {
                            on: on.unwrap_or(false),
                            pitch: pitch.unwrap_or(0),
                            velocity: vel,
                            gate,
                        },
                    );
                    Envelope::new(Message::Ok { id, result })
                }
                Err(error) => Envelope::new(Message::Err {
                    id: Some(id),
                    error,
                }),
            },
            "config" => config_notify(shared, id, key),
            "reload" => reload_document(shared, id),
            "subscribe" => subscribe(shared, sub, id, events),
            "record" => match session_record(shared, port, track) {
                Ok(result) => {
                    // A take with a count-off pre-roll starts in the `count-off`
                    // state (capture has not begun); one without a pre-roll is
                    // recording from its first block. The supervisor later
                    // announces the count-off → recording transition once. A
                    // `record` that restarted a count-off take re-announces
                    // `count-off`, so subscribers see the new pre-roll.
                    let count_off = {
                        let slot = shared.take.lock().unwrap();
                        match slot.as_ref() {
                            Some(ActiveSession {
                                engine,
                                kind: TakeKind::Recording { .. } | TakeKind::NotesOnly { .. },
                                ..
                            }) => !engine.capture_started(),
                            _ => false,
                        }
                    };
                    broadcast(
                        shared,
                        &Message::State {
                            state: if count_off {
                                "count-off".into()
                            } else {
                                "recording".into()
                            },
                        },
                    );
                    Envelope::new(Message::Ok { id, result })
                }
                Err(error) => Envelope::new(Message::Err {
                    id: Some(id),
                    error,
                }),
            },
            "play" => match session_play(shared, arm) {
                Ok(result) => {
                    broadcast(
                        shared,
                        &Message::State {
                            state: "playing".into(),
                        },
                    );
                    Envelope::new(Message::Ok { id, result })
                }
                Err(error) => Envelope::new(Message::Err {
                    id: Some(id),
                    error,
                }),
            },
            "pause" => match session_pause(shared) {
                Ok(result) => {
                    broadcast(
                        shared,
                        &Message::State {
                            state: "paused".into(),
                        },
                    );
                    Envelope::new(Message::Ok { id, result })
                }
                Err(error) => Envelope::new(Message::Err {
                    id: Some(id),
                    error,
                }),
            },
            "move" => match session_move(shared, pos) {
                Ok(result) => Envelope::new(Message::Ok { id, result }),
                Err(error) => Envelope::new(Message::Err {
                    id: Some(id),
                    error,
                }),
            },
            "stop" => match session_stop(shared) {
                StopResult::Ok(result) => {
                    broadcast(
                        shared,
                        &Message::State {
                            state: "idle".into(),
                        },
                    );
                    Envelope::new(Message::Ok { id, result })
                }
                StopResult::Failed {
                    error,
                    write_failure,
                } => {
                    // The slot was emptied, so the daemon is idle now and
                    // subscribers must not stay stuck on "recording": a take
                    // that had already died on an async write error also gets
                    // the `error` event before the idle transition.
                    if write_failure {
                        broadcast(
                            shared,
                            &Message::Error {
                                error: error.clone(),
                            },
                        );
                    }
                    broadcast(
                        shared,
                        &Message::State {
                            state: "idle".into(),
                        },
                    );
                    Envelope::new(Message::Err {
                        id: Some(id),
                        error,
                    })
                }
                StopResult::NotActive => Envelope::new(Message::Err {
                    id: Some(id),
                    error: "not recording or playing".into(),
                }),
            },
            other => Envelope::new(Message::Err {
                id: Some(id),
                error: format!("unknown command: {other}"),
            }),
        },
        _ => Envelope::new(Message::Err {
            id: None,
            error: "invalid request".into(),
        }),
    }
}
