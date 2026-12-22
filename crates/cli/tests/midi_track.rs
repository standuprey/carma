//! Command-boundary scenarios for `carma create midi-track`: appending an
//! empty `"type":"midi"` track wired to the named bus (or the first one),
//! the fail-fast unknown-bus path, and the documented default name. The
//! create path is a direct document write (no daemon), so every scenario
//! runs `carma` as a subprocess without any daemon or device.

use std::path::{Path, PathBuf};
use std::process::Command;

fn scratch(label: &str) -> PathBuf {
    let dir =
        std::env::temp_dir().join(format!("carma_midi_track_{}_{}", label, std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn carma(dir: &Path, args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_carma"))
        .args(args)
        .current_dir(dir)
        .env("CARMA_CAPTURE", "fake")
        .output()
        .unwrap()
}

/// A minimal project with one Master bus routed to an output port, safe to
/// play headless: ports surface, tempo/meter, empty tracks.
fn write_project(dir: &Path, name: &str) -> PathBuf {
    let path = dir.join(name);
    std::fs::write(
        &path,
        r#"{
  "sample_rate": 48000,
  "ticks_per_second": 282240000,
  "ports": { "outputs": [ { "alias": "out-1" } ] },
  "tempo": [ { "at": { "beats": 0 }, "bpm": 120 } ],
  "meter": [ { "at": { "beats": 0 }, "numerator": 4, "denominator": 4 } ],
  "buses": [
    { "id": "bus-master", "name": "Master", "channel": { "gain": { "value": 1.0 }, "output": { "port": "out-1" } } }
  ],
  "tracks": []
}"#,
    )
    .unwrap();
    path
}

#[test]
fn create_midi_track_appends_a_playable_track_to_project_json() {
    ensure_catalog();
    let dir = scratch("ok");
    let path = write_project(&dir, "project.json");

    let out = carma(&dir, &["create", "midi-track"]);
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let id = String::from_utf8_lossy(&out.stdout).trim().to_string();
    assert!(!id.is_empty(), "the command must print the new track id");

    let text = std::fs::read_to_string(&path).unwrap();
    let doc: serde_json::Value = serde_json::from_str(&text).unwrap();
    let tracks = doc["tracks"].as_array().unwrap();
    assert_eq!(tracks.len(), 1);
    assert_eq!(tracks[0]["id"], id);
    assert_eq!(tracks[0]["type"], "midi");
    assert_eq!(tracks[0]["name"], "Midi Track");
    assert_eq!(tracks[0]["channel"]["output"]["bus"], "bus-master");
    assert_eq!(tracks[0]["channel"]["gain"]["value"], 1.0);
    assert_eq!(tracks[0]["clips"], serde_json::json!([]));
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn create_midi_track_takes_a_named_output_bus_and_fails_fast_on_unknown() {
    ensure_catalog();
    let dir = scratch("bus");
    write_project(&dir, "project.json");

    let out = carma(&dir, &["create", "midi-track", "--output", "bus-master"]);
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );

    let bad = carma(&dir, &["create", "midi-track", "--output", "bus-nope"]);
    assert!(!bad.status.success());
    let err = String::from_utf8_lossy(&bad.stderr);
    assert!(err.contains("no bus with id bus-nope"), "stderr: {err}");
    std::fs::remove_dir_all(&dir).ok();
}

/// Shared fake-device binding catalog for command-boundary tests; sets the
/// data root once so child processes resolve aliases without a PipeWire daemon.
fn ensure_catalog() {
    use std::sync::OnceLock;
    static READY: OnceLock<()> = OnceLock::new();
    READY.get_or_init(|| {
        let dir =
            std::env::temp_dir().join(format!("carma_cli_data_{}_{}", std::process::id(), LABEL));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("devices/ports.json");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, CATALOG_JSON).unwrap();
        std::env::set_var("CARMA_DATA_DIR", &dir);
    });
}
const CATALOG_JSON: &str = r#"{"inputs":{"in-1":{"device_key":"fake-input-2","device":"Fake Input 2","channels":[1,2]},"in-mono":{"device_key":"fake-input-1","device":"Fake Input 1","channels":[2]},"in-stereo":{"device_key":"fake-input-2","device":"Fake Input 2","channels":[1,2]},"in-mon":{"device_key":"fake-monitor","device":"system: Fake Speakers (monitor)","channels":[1,2]},"in1":{"device_key":"fake-input-2","device":"Fake Input 2","channels":[1,2]}},"outputs":{"out-main":{"device_key":"fake-headphones","device":"Fake Headphones","channels":[1,2]},"out-1":{"device_key":"fake-headphones","device":"Fake Headphones","channels":[1,2]},"out-a":{"device_key":"fake-headphones","device":"Fake Headphones","channels":[1,2]},"out-b":{"device_key":"fake-speakers","device":"Fake Speakers","channels":[1,2]},"out-hp":{"device_key":"fake-headphones","device":"Fake Headphones","channels":[1,2]},"out-other":{"device_key":"fake-speakers","device":"Fake Speakers","channels":[1,2]},"out-spk":{"device_key":"fake-speakers","device":"Fake Speakers","channels":[1,2]}}}"#;
const LABEL: &str = "midi_track";
