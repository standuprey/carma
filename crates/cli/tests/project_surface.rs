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
fn devices_lists_fake_monitor_and_create_ignores_devices() {
    let dir = scratch("monitor");
    let out = carma(&dir, &["devices"]);
    assert!(out.status.success(), "devices must exit 0");
    let list = json(&out);
    assert_eq!(
        list,
        serde_json::json!([
            {"name":"Fake Input 1","key":"fake-input-1","direction":"input","kind":"hardware","hardware_channels":[2]},
            {"name":"Fake Input 2","key":"fake-input-2","direction":"input","kind":"hardware","hardware_channels":[1,2]},
            {"name":"system: Fake Speakers (monitor)","key":"fake-monitor","monitor_of":"fake-speakers","direction":"input","kind":"monitor","hardware_channels":[1,2]},
            {"name":"Fake Headphones","key":"fake-headphones","direction":"output","kind":"hardware","hardware_channels":[1,2]},
            {"name":"Fake Speakers","key":"fake-speakers","direction":"output","kind":"hardware","hardware_channels":[1,2]}
        ])
    );

    let base = scratch("monitor_create");
    let out = carma(&base, &["create", base.to_str().unwrap(), "Monitor Check"]);
    assert!(out.status.success(), "create must exit 0");
    let project: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(base.join("monitor_check/project.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(
        project["ports"],
        serde_json::json!({"inputs": [{"alias": "in"}], "outputs": [{"alias": "out"}]})
    );

    std::fs::remove_dir_all(&dir).ok();
    std::fs::remove_dir_all(&base).ok();
}

#[test]
fn create_good_carma_scaffolds_alias_ports() {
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
    assert_eq!(project["history"]["limit"], 100);
    assert_eq!(project["folder"], proj_dir.to_string_lossy().as_ref());

    assert_eq!(
        project["ports"],
        serde_json::json!({"inputs": [{"alias": "in"}], "outputs": [{"alias": "out"}]})
    );

    // The metronome and the Master bus both route to the default `out` alias.
    assert_eq!(project["metronome"]["output"]["port"], "out");
    assert_eq!(project["buses"][0]["channel"]["output"]["port"], "out");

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
fn config_set_archives_and_debounces_snapshots_across_invocations() {
    let dir = scratch("cfghist");
    let file = dir.join("project.json");
    let original = b"{\"name\":\"S0\",\"history\":{\"limit\":100}}\n";
    std::fs::write(&file, original).unwrap();
    let history = dir.join("history");
    let snapshots = || -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(&history)
            .map(|entries| {
                entries
                    .filter_map(Result::ok)
                    .filter_map(|e| e.file_name().into_string().ok())
                    .filter(|n| n.starts_with("project_") && n.ends_with(".json"))
                    .collect()
            })
            .unwrap_or_default();
        names.sort();
        names
    };

    let set = carma(&dir, &["config", "set", "name", "S1"]);
    assert!(set.status.success(), "first config set must exit 0");
    let first = snapshots();
    assert_eq!(first.len(), 1, "first invocation archives S0");
    assert_eq!(std::fs::read(history.join(&first[0])).unwrap(), original);

    let set = carma(&dir, &["config", "set", "name", "S2"]);
    assert!(set.status.success(), "second config set must exit 0");
    let s2 = std::fs::read(&file).unwrap();
    assert_eq!(
        snapshots(),
        first,
        "second invocation inside 5 s is debounced"
    );

    // Age the persisted marker as if the 5 s window had passed.
    let marker = history.join(".last_archive");
    let last: i64 = std::fs::read_to_string(&marker)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    std::fs::write(&marker, (last - 6).to_string()).unwrap();
    let set = carma(&dir, &["config", "set", "name", "S3"]);
    assert!(set.status.success(), "third config set must exit 0");
    let third = snapshots();
    assert_eq!(third.len(), 2, "save after the window archives again");
    let newer = third.iter().find(|n| !first.contains(n)).unwrap();
    assert_eq!(std::fs::read(history.join(newer)).unwrap(), s2);

    std::fs::remove_dir_all(&dir).ok();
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

#[test]
fn completions_cover_every_command_and_subcommand() {
    // The generated scripts are static, so this scenario pins the command
    // surface into all three shells: adding a command without regenerating
    // the scripts fails here.
    let dir = scratch("completions");
    for shell in ["zsh", "bash", "fish"] {
        let out = carma(&dir, &["completions", shell]);
        assert!(out.status.success(), "{shell} completions must exit 0");
        let text = String::from_utf8_lossy(&out.stdout);
        for cmd in [
            "devices",
            "create",
            "record",
            "metronome",
            "config",
            "history",
            "import",
            "render",
            "instrument",
            "daemon",
            "synth",
            "vkey",
            "status",
            "send",
            "port",
            "audio",
            "project_audio",
            "bass",
            "sound",
            "soundbank",
            "plugin",
            "prompt",
            "help",
            "completions",
        ] {
            assert!(text.contains(cmd), "{shell} script must name {cmd}");
        }
        for sub in [
            "midi-track",
            "audio-track",
            "get",
            "set",
            "list",
            "restore",
            "undo",
            "redo",
            "bind",
            "unbind",
            "split",
            "chop",
            "assign",
            "unassign",
            "refresh",
            "enable",
            "disable",
            "apply",
            "duplicate",
            "link",
        ] {
            assert!(text.contains(sub), "{shell} script must name {sub}");
        }
    }

    // Unknown shell: usage error naming the supported shells.
    let out = carma(&dir, &["completions", "tcsh"]);
    assert_eq!(out.status.code(), Some(2), "tcsh must be refused");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("supported: zsh, bash, fish"), "{stderr}");

    // No argument: $SHELL picks the shell.
    let out = Command::new(env!("CARGO_BIN_EXE_carma"))
        .args(["completions"])
        .env("SHELL", "/usr/bin/zsh")
        .current_dir(&dir)
        .output()
        .expect("carma must run");
    assert!(
        String::from_utf8_lossy(&out.stdout).starts_with("#compdef carma"),
        "the SHELL default must be zsh here"
    );

    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn create_aliases_without_devices_or_catalog() {
    let base = scratch("create_nodev");
    let data = base.join("no-data");
    let out = Command::new(env!("CARGO_BIN_EXE_carma"))
        .args(["create", base.to_str().unwrap(), "Portable"])
        .current_dir(&base)
        .env_remove("CARMA_DEVICES")
        .env_remove("CARMA_CAPTURE")
        .env("CARMA_DATA_DIR", &data)
        .output()
        .expect("carma must run");
    assert!(
        out.status.success(),
        "create must not enumerate devices: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let project: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(base.join("portable/project.json")).unwrap())
            .unwrap();
    assert_eq!(
        project["ports"],
        serde_json::json!({"inputs": [{"alias": "in"}], "outputs": [{"alias": "out"}]})
    );
    assert_eq!(project["metronome"]["output"]["port"], "out");
    assert_eq!(project["buses"][0]["channel"]["output"]["port"], "out");
    assert!(!data.join("devices/ports.json").exists());
    let _ = std::fs::remove_dir_all(&base);
}
