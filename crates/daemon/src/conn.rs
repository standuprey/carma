//! One control connection: the polled request/response loop that reads lines,
//! dispatches them and answers on the same non-blocking socket the broadcasts
//! share. It owns the connection's lifetime — registration on connect,
//! deregistration on exit — and is the only place the subscribe id is minted.

use std::io::Write;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use protocol::{Envelope, Message};

use crate::dispatch::respond_envelope;
use crate::state::{ServerState, Subscriber};
use crate::transport::{read_line, write_with_retry, Conn, Line};

/// Serves one connection: reads one JSONL envelope per line, answers each
/// request on the same stream (writes go through the same handle broadcasts
/// use, so responses and events never interleave), and stops when the client
/// goes away. A line that is not a valid envelope gets an `err` without an id
/// (there is none to echo), and the connection stays open. A line under the
/// wrong protocol version gets an `err` echoing the request's id when it has
/// one. Every connection registers as a subscriber on connect (event list
/// empty until a `subscribe` request sets it) and is deregistered on exit.
pub fn handle_conn(conn: Conn, shared: Arc<ServerState>) {
    // The connection is polled, not blocked on: a broadcast must never wait
    // on a subscriber that stopped reading, so a full socket buffer is a
    // subscription-drop condition for that client rather than a daemon-wide
    // stall. Reads and writes share this nonblocking socket; responses to a
    // slow peer are retried briefly, events broadcast to a full buffer are
    // dropped with the subscription.
    let _ = conn.set_nonblocking();
    let mut reader = conn.clone_reader().expect("clone stream");
    // `conn` moves into the shared writer handle (its stream can no longer be
    // read directly), which responses and broadcasts both write through.
    let writer: Arc<Mutex<Box<dyn Write + Send>>> = Arc::new(Mutex::new(Box::new(conn)));
    let id = shared.next_sub.fetch_add(1, Ordering::Relaxed);
    shared.subscribers.lock().unwrap().push(Subscriber {
        id,
        events: Vec::new(),
        writer: Arc::clone(&writer),
    });
    let mut pending: Vec<u8> = Vec::new();
    loop {
        let line = match read_line(&mut reader, &mut pending) {
            Ok(Line::Idle) => {
                // No request bytes waiting; back off so an idle connection
                // does not spin the CPU.
                std::thread::sleep(Duration::from_millis(2));
                continue;
            }
            Ok(Line::Eof) | Err(_) => break,
            Ok(Line::TooLong) => {
                if let Ok(text) = serde_json::to_string(&Envelope::new(Message::Err {
                    id: None,
                    error: "request line too long".into(),
                })) {
                    let mut w = writer.lock().unwrap();
                    let _ = write_with_retry(&mut *w, &text);
                }
                break;
            }
            Ok(Line::Data(payload)) => String::from_utf8_lossy(&payload).into_owned(),
        };
        let response = match serde_json::from_str::<Envelope>(&line) {
            Ok(env) => respond_envelope(env, &shared, Some(id)),
            Err(_) => Envelope::new(Message::Err {
                id: None,
                error: "invalid request".into(),
            }),
        };
        if let Ok(text) = serde_json::to_string(&response) {
            let mut w = writer.lock().unwrap();
            if write_with_retry(&mut *w, &text).is_err() {
                // A peer that cannot take a response (buffer full for too
                // long, or gone) cannot be served; drop the connection.
                break;
            }
        }
    }
    shared.subscribers.lock().unwrap().retain(|s| s.id != id);
}
