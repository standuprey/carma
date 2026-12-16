//! The event fan-out: a `broadcast` writes an event line to every subscriber
//! whose filter names it, dropping a subscriber that stops reading so one
//! slow client cannot stall the whole daemon.

use protocol::{Envelope, Message};

use crate::state::ServerState;

/// Sends one event to every subscriber whose filter contains the event's
/// name; non-subscribers and connections subscribed to other events receive
/// nothing. Events carry no id. Writes go through each connection's shared
/// writer handle, so they can never interleave with that connection's
/// responses.
pub fn broadcast(shared: &ServerState, message: &Message) {
    let name = match message {
        Message::State { .. } => "state",
        Message::Position { .. } => "position",
        Message::Error { .. } => "error",
        Message::Hotplug => "hotplug",
        Message::Config { .. } => "config",
        Message::Reload { .. } => "reload",
        Message::Note { .. } => "note",
        _ => return,
    };
    let Ok(text) = serde_json::to_string(&Envelope::new(message.clone())) else {
        return;
    };
    let mut subs = shared.subscribers.lock().unwrap();
    // A subscriber must keep up with the live stream: one that stops reading
    // fills its socket buffer, and waiting on it would stall every broadcast
    // (and the supervisor sampling the accept loop paces). A write failure
    // therefore drops it from the stream.
    let mut drop: Vec<u64> = Vec::new();
    for sub in subs.iter() {
        if !sub.events.iter().any(|e| e == name) {
            continue;
        }
        let mut w = sub.writer.lock().unwrap();
        let delivered = {
            use std::io::Write;
            writeln!(w, "{text}").and_then(|_| w.flush())
        };
        if delivered.is_err() {
            drop.push(sub.id);
        }
    }
    if !drop.is_empty() {
        subs.retain(|s| !drop.contains(&s.id));
    }
}
