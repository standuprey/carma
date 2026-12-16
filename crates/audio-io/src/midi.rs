//! The MIDI half of the audio/midi I/O seam: which instrument implementation
//! a session renders its midi lines through, chosen per device surface exactly
//! like the output sink (`FakeOutputSink` vs `PipeWireOutputSink`).
//!
//! Both branches currently hand out the in-process tone instrument: the fake
//! surface uses it because everything fake must run headless, and a real
//! session uses it as the built-in voice until the standalone `carma synth`
//! process binds the real transport in its place. The seam is the point where
//! that swap happens — the engine only ever sees the `Instrument` boundary.

use synth::{Instrument, ToneInstrument};

/// The instrument for a session planned against `fake` surface (`CARMA_*`),
/// mirroring the sink selection. The signature takes `fake` so the real
/// transport can stand in for the real surface later without the engine
/// knowing which it got.
pub fn midi_instrument(_fake: bool) -> Box<dyn Instrument> {
    Box::new(ToneInstrument::new())
}
