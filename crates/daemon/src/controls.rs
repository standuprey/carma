//! The document/control request handlers: `subscribe` (event filter), the
//! live-document `config` notify and `reload` (which marshal tempo/meter into
//! an active session at a quantum boundary). They own the live-apply
//! whitelist and never write the document.

use interfaces::{Config, MeterChange, TempoChange};
use protocol::{Envelope, LiveEffect, Message};
use serde_json::json;

use crate::events::broadcast;
use crate::state::ServerState;

/// Sets a connection's event filter from a `subscribe` request: validates the
/// event names against the protocol's declared types (state, position, error
/// and the reserved hotplug) and echoes the accepted list. An unknown name or
/// an empty/absent list is refused; the connection stays subscribed to
/// whatever had been set before.
pub fn subscribe(
    shared: &ServerState,
    sub: Option<u64>,
    id: String,
    events: Option<Vec<String>>,
) -> Envelope {
    let Some(sub) = sub else {
        return Envelope::new(Message::Err {
            id: Some(id),
            error: "subscribe outside a connection".into(),
        });
    };
    let events = events.unwrap_or_default();
    const KNOWN: &[&str] = &[
        "state", "position", "error", "hotplug", "config", "reload", "note",
    ];
    if events.is_empty() {
        return Envelope::new(Message::Err {
            id: Some(id),
            error: "subscribe requires at least one event".into(),
        });
    }
    if let Some(bad) = events.iter().find(|e| !KNOWN.contains(&e.as_str())) {
        return Envelope::new(Message::Err {
            id: Some(id),
            error: format!("unknown event: {bad}"),
        });
    }
    let mut subs = shared.subscribers.lock().unwrap();
    if let Some(s) = subs.iter_mut().find(|s| s.id == sub) {
        s.events = events.clone();
    }
    Envelope::new(Message::Ok {
        id,
        result: json!({ "events": events }),
    })
}

/// The set of document top-level segments the daemon treats as live-eligible
/// from a `config` notify. The client is dumb (it always sends the written
/// key); the daemon owns this whitelist. Prefix-matching the key's first
/// segment keeps each top-level member on one bucket (tempo/meter, tracks /
/// loops, output route) without redefining membership per key.
fn whitelisted(key: &str) -> bool {
    let head = key.split(['.', '[']).next().unwrap_or("");
    matches!(
        head,
        "tempo" | "meter" | "tracks" | "playback" | "buses" | "metronome"
    )
}

/// Whether a notify's key belongs to the tempo/meter axis applied by a
/// mid-take click rebase (its first top-level segment is `tempo` or `meter`).
/// The other whitelisted keys are handled by `is_replan_key` (tracks/
/// playback.loops/buses) or not applied live (metronome).
fn is_tempo_meter_key(key: &str) -> bool {
    matches!(key.split(['.', '[']).next(), Some("tempo") | Some("meter"))
}

/// Whether a notify's key re-plans the running session: a track/clip/gain edit
/// (`tracks...`), a `playback.loops` edit, or a bus edit (`buses...`, which
/// includes a route change the engine turns into a drain-then-swap sink swap)
/// re-resolve the active plan. `playback.start` is excluded — it only seeds a
/// *future* `send play`, never the running session (a playhead move is a
/// separate future `send move`).
fn is_replan_key(key: &str) -> bool {
    let mut segments = key.split(['.', '[']);
    match segments.next() {
        Some("tracks") => true,
        Some("buses") => true,
        Some("playback") => !matches!(segments.next(), Some("start")) && key.contains("loops"),
        _ => false,
    }
}

/// Re-plans the active session's playback timeline from the updated document
/// (clip lines + loop sections for a playback session; the click + clip bed for
/// a take), applied at the next render window. Reads the document only when a
/// session is active, so a malformed change fails the live apply and the old
/// plan keeps playing.
fn apply_replan_from_doc(shared: &ServerState) -> Result<(), String> {
    let mut slot = shared.take.lock().unwrap();
    if slot.is_none() {
        return Ok(());
    }
    if let Some(active) = slot.as_mut() {
        active.engine.replan_session()?;
    }
    Ok(())
}

/// Re-reads the document's full `tempo[]`/`meter[]` maps. Entries without a
/// numeric `bpm`/`numerator` fail the apply instead of being silently dropped
/// (as the engine planner's lossy read would): a live re-grid must never run
/// against a map that only partially matches the document, and a corrupted
/// change must surface as the sync `err` this ticket's contract promises.
fn document_tempo_meter(
    shared: &ServerState,
) -> Result<(Vec<TempoChange>, Vec<MeterChange>), String> {
    let config = config::FileConfig::open(&shared.config_path)
        .map_err(|e| format!("re-read failed: {e}"))?;
    let tempo = config.tempo_map();
    let meter = config.meter_map();
    if dropped_entries(&config, "tempo", tempo.len()) {
        return Err("tempo map has an entry without a numeric bpm".into());
    }
    if dropped_entries(&config, "meter", meter.len()) {
        return Err("meter map has an entry without a numeric numerator".into());
    }
    Ok((tempo, meter))
}

/// Whether the raw `tempo`/`meter` array holds more entries than the typed
/// map read parsed — i.e. at least one entry was dropped for lack of a
/// numeric `bpm`/`numerator`. A value that is not an array is not treated as
/// dropped here: `tempo_map`/`meter_map` return an empty map for it, which
/// the rebase already rejects.
fn dropped_entries(config: &config::FileConfig, key: &str, parsed: usize) -> bool {
    config
        .get(key)
        .and_then(serde_json::Value::as_array)
        .is_some_and(|a| a.len() != parsed)
}

/// Marshals the document's current tempo/meter maps into the active session's
/// click line at the next quantum boundary (a no-op when no session holds a
/// click line, e.g. idle, a playback session, or a take with the metronome
/// disabled). Reads the maps only when a session is active, so a malformed map
/// fails the live apply without disturbing a stale read; the old grid keeps
/// playing on any error.
fn apply_tempo_meter_from_doc(shared: &ServerState) -> Result<(), String> {
    let mut slot = shared.take.lock().unwrap();
    if slot.is_none() {
        return Ok(());
    }
    let (tempo, meter) = document_tempo_meter(shared)?;
    if let Some(active) = slot.as_mut() {
        active.engine.apply_tempo_meter(&tempo, &meter)?;
    }
    Ok(())
}

/// Handles a `config` notify: the client wrote the document and tells the
/// daemon which `key` changed. For a whitelisted key the daemon acks it as
/// live-eligible (`Eligible`); a tempo/meter key additionally re-grids the
/// active session's click line at the next quantum boundary (mid-take, or a
/// no-op with no click line), and a notify that cannot be marshalled answers a
/// sync `err`. Anything else is acked `Staged` — written and acknowledged,
/// applied only later. The outcome is broadcast so any client subscribed to
/// `config` can read it. A notify without a key is refused.
pub fn config_notify(shared: &ServerState, id: String, key: Option<String>) -> Envelope {
    let Some(key) = key else {
        return Envelope::new(Message::Err {
            id: Some(id),
            error: "config requires a key".into(),
        });
    };
    let live = whitelisted(&key);
    if live && is_tempo_meter_key(&key) {
        if let Err(error) = apply_tempo_meter_from_doc(shared) {
            return Envelope::new(Message::Err {
                id: Some(id),
                error,
            });
        }
    } else if live && is_replan_key(&key) {
        if let Err(error) = apply_replan_from_doc(shared) {
            return Envelope::new(Message::Err {
                id: Some(id),
                error,
            });
        }
    }
    let effect = if live {
        LiveEffect::Eligible
    } else {
        LiveEffect::Staged
    };
    let bucket = match effect {
        LiveEffect::Eligible => "eligible",
        LiveEffect::Staged => "staged",
    };
    broadcast(
        shared,
        &Message::Config {
            key: key.clone(),
            effect,
        },
    );
    Envelope::new(Message::Ok {
        id,
        result: json!({ "effect": bucket }),
    })
}

/// Handles a `reload` request: forces a full re-read of the document (the
/// manual fallback for hand-edited files), validating that the file is a
/// readable project document, then re-marshalling this ticket's live keys
/// (tempo/meter) into the active session's grid at the next quantum boundary.
/// A failed live apply surfaces as an `error` event while the ack stays `ok`
/// (reload only promises the re-read); the previously playing grid keeps
/// running. Success is broadcast as a `reload` event so clients can observe
/// it. The daemon never writes the document.
pub fn reload_document(shared: &ServerState, id: String) -> Envelope {
    match config::FileConfig::open(&shared.config_path) {
        Ok(_) => {
            if let Err(error) = apply_tempo_meter_from_doc(shared) {
                broadcast(shared, &Message::Error { error });
            }
            if let Err(error) = apply_replan_from_doc(shared) {
                broadcast(shared, &Message::Error { error });
            }
            broadcast(shared, &Message::Reload {});
            Envelope::new(Message::Ok {
                id,
                result: json!({ "reloaded": true }),
            })
        }
        Err(e) => Envelope::new(Message::Err {
            id: Some(id),
            error: format!("reload failed: {e}"),
        }),
    }
}
