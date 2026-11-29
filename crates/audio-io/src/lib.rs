//! Audio capture sources behind the `interfaces::AudioSource` trait. The real
//! PipeWire backend lives here too; this release ships only the built-in fake
//! so tests and the CLI have a capture source without hardware.

#![forbid(unsafe_code)]

mod fake;
pub mod pipewire;

pub use fake::{fake_devices, FakeAudioSource, FakeOutputSink};
pub use pipewire::{
    find_capture_device, find_node, list_capture_devices, list_devices, list_output_devices,
    AudioIoError, Device, Direction, PipeWireAudioSource,
};
