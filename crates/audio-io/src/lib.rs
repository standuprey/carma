//! Audio capture sources behind the `interfaces::AudioSource` trait. The real
//! PipeWire backend lives here too; this release ships only the built-in fake
//! so tests and the CLI have a capture source without hardware.

#![forbid(unsafe_code)]

mod fake;
mod midi;
mod pipewire;

pub use fake::{fake_devices, FakeAudioSource, FakeOutputSink, FakeSurface};
pub use midi::{midi_instrument, midi_socket_path, MidiLink};
pub use pipewire::{
    find_capture_device, find_node, list_capture_devices, list_devices, session_start_count,
    AudioIoError, Device, DeviceChange, DeviceKind, DeviceSubscription, Direction,
    PipeWireAudioSource, PipeWireOutputSink, PipeWireSession,
};
