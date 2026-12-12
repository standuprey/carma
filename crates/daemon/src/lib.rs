//! The carma daemon: a long-lived process speaking the JSONL `protocol` over
//! a Unix socket. It owns the engine and the project context: `record` plans
//! and starts a take (`plan_record` semantics, the requested input port or
//! the first one), `play` plans and starts a clip-playback session, `stop`
//! ends whichever is active, and `status` reports the idle/recording/playing
//! snapshot with the growing session position. Connections that opt in with a
//! `subscribe` request receive `state`, `position` (throttled 10-30 Hz) and
//! `error` events while a session runs; async failures (e.g. disk full
//! mid-take) surface as an `error` event and return the daemon to idle.
//!
//! The crate is split into thin modules:
//!
//! - [`state`](state) — the shared data types ([`ServerState`], the session
//!   slot, the subscriber registry, the injected recorder seam).
//! - [`transport`](transport) — the Unix socket transport (the control
//!   listener, per-connection read/write primitives and the size caps); every
//!   concrete socket type lives here, so a later transport or platform can
//!   swap it without touching the layers below.
//! - [`conn`](conn) — one control connection's request/response loop.
//! - [`dispatch`](dispatch) — maps one request to its response.
//! - [`controls`](controls) — the document/control handlers (`subscribe`,
//!   `config`, `reload`, and the live-apply whitelist).
//! - [`session`](session) — starting/stopping the active session, the status
//!   snapshot and the supervisor sampling.
//! - [`events`](events) — the event fan-out to subscribers.
//! - [`server`](server) — the [`Daemon`] bootstrap and accept loop.

#![forbid(unsafe_code)]

mod conn;
mod controls;
mod dispatch;
mod events;
mod server;
mod session;
mod state;
mod transport;

#[cfg(test)]
mod tests;

pub use server::Daemon;
pub use state::{
    ActiveSession, DaemonError, ServerRecorderFactory, ServerState, StopResult, Subscriber,
    TakeKind,
};
pub use transport::socket_path;
