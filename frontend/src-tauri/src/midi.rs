//! Hardware MIDI control-surface input for the desktop frontend.
//!
//! The host only listens and normalizes messages; mapping a note or controller
//! to a frontend command stays in the webview's input profile.

use std::time::Duration;

use serde::Serialize;
use tauri::{AppHandle, Emitter};

pub const MIDI_EVENT: &str = "midi-control";

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MidiMessage {
    pub kind: &'static str,
    pub channel: u8,
    pub note: Option<u8>,
    pub controller: Option<u8>,
    pub value: u8,
}

pub fn parse_midi_message(bytes: &[u8]) -> Option<MidiMessage> {
    let status = *bytes.first()?;
    if status < 0x80 || status >= 0xF0 || bytes.len() < 3 {
        return None;
    }
    let channel = status & 0x0F;
    match status & 0xF0 {
        0x80 => Some(MidiMessage {
            kind: "noteOff",
            channel,
            note: Some(bytes[1]),
            controller: None,
            value: bytes[2],
        }),
        0x90 => Some(MidiMessage {
            kind: if bytes[2] == 0 { "noteOff" } else { "noteOn" },
            channel,
            note: Some(bytes[1]),
            controller: None,
            value: bytes[2],
        }),
        0xB0 => Some(MidiMessage {
            kind: "controlChange",
            channel,
            note: None,
            controller: Some(bytes[1]),
            value: bytes[2],
        }),
        _ => None,
    }
}

pub fn start(app: AppHandle) {
    std::thread::spawn(move || {
        let probe = match midir::MidiInput::new("carma-control-probe") {
            Ok(input) => input,
            Err(error) => {
                eprintln!("midi: cannot open input: {error}");
                return;
            }
        };
        let names: Vec<String> = probe
            .ports()
            .iter()
            .filter_map(|port| probe.port_name(port).ok())
            .collect();
        drop(probe);

        let mut connections = Vec::new();
        for name in names {
            let input = match midir::MidiInput::new("carma-control") {
                Ok(input) => input,
                Err(error) => {
                    eprintln!("midi: cannot open input for {name}: {error}");
                    continue;
                }
            };
            let Some(port) = input
                .ports()
                .into_iter()
                .find(|port| input.port_name(port).ok().as_deref() == Some(name.as_str()))
            else {
                continue;
            };
            let handle = app.clone();
            match input.connect(
                &port,
                "carma-control-read",
                move |_timestamp, bytes, _| {
                    if let Some(message) = parse_midi_message(bytes) {
                        let _ = handle.emit(MIDI_EVENT, message);
                    }
                },
                (),
            ) {
                Ok(connection) => connections.push(connection),
                Err(error) => eprintln!("midi: cannot connect {name}: {error}"),
            }
        }

        if connections.is_empty() {
            eprintln!("midi: no input ports available; control-surface input disabled");
        }

        loop {
            std::thread::sleep(Duration::from_secs(60));
            let _ = &connections;
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_note_on_off_and_control_change() {
        assert_eq!(
            parse_midi_message(&[0x90, 60, 100]),
            Some(MidiMessage {
                kind: "noteOn",
                channel: 0,
                note: Some(60),
                controller: None,
                value: 100,
            })
        );
        assert_eq!(
            parse_midi_message(&[0x80, 60, 64]),
            Some(MidiMessage {
                kind: "noteOff",
                channel: 0,
                note: Some(60),
                controller: None,
                value: 64,
            })
        );
        assert_eq!(
            parse_midi_message(&[0x90, 60, 0]),
            Some(MidiMessage {
                kind: "noteOff",
                channel: 0,
                note: Some(60),
                controller: None,
                value: 0,
            })
        );
        assert_eq!(
            parse_midi_message(&[0xBC, 7, 127]),
            Some(MidiMessage {
                kind: "controlChange",
                channel: 12,
                note: None,
                controller: Some(7),
                value: 127,
            })
        );
    }

    #[test]
    fn ignores_system_and_short_messages() {
        assert_eq!(parse_midi_message(&[0xF0, 0x7E]), None);
        assert_eq!(parse_midi_message(&[0x90, 60]), None);
        assert_eq!(parse_midi_message(&[]), None);
    }
}
