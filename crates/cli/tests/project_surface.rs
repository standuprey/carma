//! Command-boundary scenarios for the project-file surface: `carma devices`
//! JSON, `carma create` scaffolding, and `carma config get/set`
//! round-tripping. Every scenario runs `carma` as a subprocess from a scratch
//! directory; `devices`/`create` use the `CARMA_DEVICES=fake` hook so the
//! behaviour is deterministic without a PipeWire daemon.

use std::process::{Command, Output};

fn scratch(label: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("carma_surface_{}_{}", label, std::process::id()));
    // Recreate from scratch so previous runs cannot leak state.
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// Runs `carma` with `CARMA_DEVICES=fake` and the given args in `dir`.
fn carma(dir: &std::path::Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_carma"))
        .args(args)
        .current_dir(dir)
        .env("CARMA_DEVICES", "fake")
        .output()
        .expect("carma must run")
}

fn json(out: &Output) -> serde_json::Value {
    if !out.status.success() {
        panic!(
            "expected success, exit {:?}, stderr: {}",
            out.status.code(),
            String::from_utf8_lossy(&out.stderr)
        );
    }
    serde_json::from_slice(&out.stdout).unwrap_or_else(|e| {
        panic!(
            "stdout must be valid JSON: {e}; got {}",
            String::from_utf8_lossy(&out.stdout)
        )
    })
}

#[test]
fn devices_emits_input_and_output_json_without_id() {
    let dir = scratch("devices");
    let out = carma(&dir, &["devices"]);
    assert!(out.status.success(), "devices must exit 0");
    let list = json(&out);
    let list = list.as_array().expect("devices must emit a JSON array");
    assert!(!list.is_empty(), "fake devices must not be empty");
    assert!(
        list.iter().any(|d| d["direction"] == "input"),
        "must include inputs"
    );
    assert!(
        list.iter().any(|d| d["direction"] == "output"),
        "must include outputs"
    );
    for d in list {
        let obj = d.as_object().expect("each device is an object");
        assert!(obj.contains_key("name"), "device must have a name");
        assert!(obj.contains_key("direction"), "device must have direction");
        assert!(
            obj.contains_key("hardware_channels"),
            "device must have hardware_channels"
        );
        assert!(
            obj["hardware_channels"].as_array().is_some(),
            "hardware_channels must be an array"
        );
        assert!(!obj.contains_key("id"), "devices must not carry an id");
        let dir = obj["direction"].as_str().unwrap();
        assert!(
            dir == "input" || dir == "output",
            "direction must be input or output, got {dir}"
        );
    }
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn create_good_carma_scaffolds_populated_project() {
    let base = scratch("create");
    let out = carma(&base, &["create", base.to_str().unwrap(), "Good Carma"]);
    assert!(out.status.success(), "create must exit 0");

    let proj_dir = base.join("good_carma");
    let path = proj_dir.join("project.json");
    assert!(path.exists(), "project.json must exist at good_carma");

    // `create` prints the created project path on stdout.
    assert_eq!(
        String::from_utf8_lossy(&out.stdout).trim(),
        path.to_string_lossy()
    );
    let text = std::fs::read_to_string(&path).unwrap();
    let project: serde_json::Value = serde_json::from_str(&text)
        .unwrap_or_else(|e| panic!("project.json must parse as JSON: {e}; got: {text}"));

    assert_eq!(project["format"], "carma.project");
    assert_eq!(project["version"]["major"], 1);
    assert_eq!(project["sample_rate"], 48_000);
    assert_eq!(project["ticks_per_second"], 282_240_000);
    assert_eq!(project["subdivisions_per_quarter_note"], 960);
    // The track surface is scaffolded empty on the audio-tick grid.
    assert_eq!(project["sources"], serde_json::json!([]));
    assert_eq!(project["tracks"], serde_json::json!([]));
    assert_eq!(project["playback"]["loops"], serde_json::json!([]));
    assert_eq!(project["buses"][0]["name"], "Master");
    // The scaffold remains the documented project document otherwise.
    assert_eq!(project["tempo"][0]["bpm"], 120.0);
    assert_eq!(project["meter"][0]["numerator"], 4);
    assert_eq!(project["meter"][0]["denominator"], 4);
    assert_eq!(project["folder"], proj_dir.to_string_lossy().as_ref());

    let inputs = project["ports"]["inputs"].as_array().expect("ports.inputs");
    let outputs = project["ports"]["outputs"]
        .as_array()
        .expect("ports.outputs");
    assert!(!inputs.is_empty(), "fake devices must populate inputs");
    assert!(!outputs.is_empty(), "fake devices must populate outputs");

    // Every port carries a generated id and the device surface fields.
    for port in inputs.iter().chain(outputs.iter()) {
        assert!(
            port["id"].as_str().is_some_and(|s| !s.is_empty()),
            "port must have a generated id"
        );
        assert!(port["name"].as_str().is_some(), "port must have a name");
        assert!(
            port["hardware_channels"].as_array().is_some(),
            "port must carry hardware_channels"
        );
    }
    for port in inputs {
        assert_eq!(port["direction"], "input");
    }
    for port in outputs {
        assert_eq!(port["direction"], "output");
    }

    // The metronome and the Master bus both route to the first output port's
    // generated id.
    let first_out = outputs[0]["id"].as_str().unwrap();
    assert_eq!(project["metronome"]["output"]["port"], first_out);
    assert_eq!(project["buses"][0]["channel"]["output"]["port"], first_out);

    std::fs::remove_dir_all(&base).ok();
}

#[test]
fn create_fails_into_non_empty_dir_and_succeeds_into_absent() {
    let base = scratch("create_dup");
    let proj_dir = base.join("dup_carma");
    std::fs::create_dir_all(proj_dir.join("media")).unwrap();
    std::fs::write(proj_dir.join("media/keep.txt"), "x").unwrap();

    // Non-empty target dir must be refused.
    let out = carma(&base, &["create", base.to_str().unwrap(), "dup_carma"]);
    assert!(
        !out.status.success(),
        "create into a non-empty dir must fail"
    );
    assert_eq!(
        std::fs::read_to_string(proj_dir.join("media/keep.txt")).unwrap(),
        "x",
        "existing content must be untouched"
    );

    // An empty existing dir must succeed.
    let empty = base.join("empty_ok");
    std::fs::create_dir_all(&empty).unwrap();
    let out = carma(&empty, &["create", empty.to_str().unwrap(), "New Name"]);
    assert!(
        out.status.success(),
        "create into an empty dir must succeed"
    );
    assert!(
        empty.join("new_name/project.json").exists(),
        "slug must be scaffolded inside the empty dir"
    );

    std::fs::remove_dir_all(&base).ok();
}

#[test]
fn config_set_then_get_round_trips_and_stays_valid_json() {
    let dir = scratch("cfgset");
    std::fs::write(
        dir.join("project.json"),
        r#"{"tempo":[{"at":{"beats":0},"bpm":120.0}],"name":"demo"}"#,
    )
    .unwrap();

    let set = carma(&dir, &["config", "set", "tempo[0].bpm", "132.0"]);
    assert!(set.status.success(), "set must exit 0");
    let get = carma(&dir, &["config", "get", "tempo[0].bpm"]);
    assert_eq!(String::from_utf8_lossy(&get.stdout).trim(), "132.0");

    // A bare (non-JSON) value is written as a string, so an id needs no quotes.
    let set = carma(&dir, &["config", "set", "name", "96FaB4aB--"]);
    assert!(set.status.success(), "bare string set must exit 0");
    let get = carma(&dir, &["config", "get", "name"]);
    assert_eq!(
        String::from_utf8_lossy(&get.stdout).trim(),
        "\"96FaB4aB--\""
    );

    // The file must still parse as JSON and the changes must persist.
    let text = std::fs::read_to_string(dir.join("project.json")).unwrap();
    let project: serde_json::Value = serde_json::from_str(&text).expect("file stays valid JSON");
    assert_eq!(project["tempo"][0]["bpm"], 132.0);
    assert_eq!(project["name"], "96FaB4aB--");

    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn config_get_with_no_project_file_errors() {
    let dir = scratch("cfgmissing");
    let out = carma(&dir, &["config", "get"]);
    assert!(!out.status.success(), "config get with no file must fail");

    let set = carma(&dir, &["config", "set", "tempo[0].bpm", "132.0"]);
    assert!(!set.status.success(), "config set with no file must fail");

    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn config_set_accepts_quoted_strings_with_spaces() {
    let dir = scratch("cfgstr");
    std::fs::write(
        dir.join("project.json"),
        r#"{"tempo":[{"at":{"beats":0},"bpm":120.0}]}"#,
    )
    .unwrap();

    // JSON-quoted strings, including ones with spaces, still work as before.
    let set = carma(&dir, &["config", "set", "name", "\"Fake Headphones\""]);
    assert!(set.status.success(), "quoted string set must exit 0");
    let get = carma(&dir, &["config", "get", "name"]);
    assert_eq!(
        String::from_utf8_lossy(&get.stdout).trim(),
        "\"Fake Headphones\""
    );

    // The file must stay valid JSON and the value must be the plain string.
    let text = std::fs::read_to_string(dir.join("project.json")).unwrap();
    let project: serde_json::Value = serde_json::from_str(&text).expect("file stays valid JSON");
    assert_eq!(project["name"], "Fake Headphones");

    std::fs::remove_dir_all(&dir).ok();
}
