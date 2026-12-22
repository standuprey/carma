//! Command-boundary scenarios for the machine-local device binding catalog:
//! `carma port list|bind|unbind` run against fake devices under a scratch
//! `CARMA_DATA_DIR`, never touching a project or daemon.

use std::process::{Command, Output};

fn scratch(label: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("carma_port_{}_{}", label, std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn carma(dir: &std::path::Path, data: &std::path::Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_carma"))
        .args(args)
        .current_dir(dir)
        .env("CARMA_DEVICES", "fake")
        .env("CARMA_DATA_DIR", data)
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

fn catalog_path(data: &std::path::Path) -> std::path::PathBuf {
    data.join("devices/ports.json")
}

#[test]
fn list_missing_catalog_prints_empty_and_creates_nothing() {
    let dir = scratch("missing");
    let data = dir.join("data");
    let out = carma(&dir, &data, &["port", "list"]);
    assert_eq!(json(&out), serde_json::json!({"inputs": {}, "outputs": {}}));
    assert!(
        !catalog_path(&data).exists(),
        "listing a missing catalog must not create it"
    );
    assert!(
        !data.join("devices").exists(),
        "listing must not create the devices directory"
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn bind_default_channels_overwrite_and_unbind_round_trip() {
    let dir = scratch("roundtrip");
    let data = dir.join("data");

    let out = carma(
        &dir,
        &data,
        &["port", "bind", "input", "in", "--device", "Fake Input 2"],
    );
    assert_eq!(
        json(&out),
        serde_json::json!({
            "inputs": {"in": {"device_key": "fake-input-2", "device": "Fake Input 2", "channels": [1, 2]}},
            "outputs": {}
        })
    );
    let saved: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(catalog_path(&data)).unwrap()).unwrap();
    assert_eq!(saved["inputs"]["in"]["device_key"], "fake-input-2");

    // Overwrite an existing alias with a subset of channels.
    let out = carma(
        &dir,
        &data,
        &[
            "port",
            "bind",
            "input",
            "in",
            "--device",
            "fake-input-1",
            "--channels",
            "2",
        ],
    );
    assert_eq!(
        json(&out)["inputs"]["in"],
        serde_json::json!({"device_key": "fake-input-1", "device": "Fake Input 1", "channels": [2]})
    );

    // Binding the same alias in both directions is allowed; unbind removes it
    // from both maps.
    let out = carma(
        &dir,
        &data,
        &[
            "port",
            "bind",
            "output",
            "shared",
            "--device",
            "Fake Headphones",
        ],
    );
    assert!(out.status.success());
    let out = carma(
        &dir,
        &data,
        &[
            "port",
            "bind",
            "input",
            "shared",
            "--device",
            "Fake Input 2",
        ],
    );
    assert!(out.status.success());
    let out = carma(&dir, &data, &["port", "unbind", "shared"]);
    let result = json(&out);
    assert!(result["inputs"].get("shared").is_none());
    assert!(result["outputs"].get("shared").is_none());
    assert_eq!(result["inputs"]["in"]["device_key"], "fake-input-1");

    // Unknown alias errors naming it and leaves the catalog unchanged.
    let before = std::fs::read_to_string(catalog_path(&data)).unwrap();
    let out = carma(&dir, &data, &["port", "unbind", "missing"]);
    assert!(!out.status.success());
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("missing"),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        std::fs::read_to_string(catalog_path(&data)).unwrap(),
        before
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn bind_validates_channels_against_the_device() {
    let dir = scratch("channels");
    let data = dir.join("data");

    let out = carma(
        &dir,
        &data,
        &[
            "port",
            "bind",
            "input",
            "mono",
            "--device",
            "fake-input-1",
            "--channels",
            "1",
        ],
    );
    assert!(!out.status.success(), "channel 1 is not on fake-input-1");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("channel"), "stderr: {stderr}");
    assert!(!catalog_path(&data).exists());

    let out = carma(
        &dir,
        &data,
        &[
            "port",
            "bind",
            "input",
            "mono",
            "--device",
            "fake-input-1",
            "--channels",
            "",
        ],
    );
    assert!(!out.status.success(), "empty channel list must be refused");
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("channel"),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );

    let out = carma(
        &dir,
        &data,
        &[
            "port",
            "bind",
            "input",
            "mono",
            "--device",
            "fake-input-1",
            "--channels",
            "2",
        ],
    );
    assert_eq!(
        json(&out)["inputs"]["mono"]["channels"],
        serde_json::json!([2])
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn selector_resolves_by_key_and_description_and_errors_list_candidates() {
    let dir = scratch("selectors");
    let data = dir.join("data");

    let out = carma(
        &dir,
        &data,
        &["port", "bind", "input", "bykey", "--device", "fake-input-2"],
    );
    assert_eq!(json(&out)["inputs"]["bykey"]["device_key"], "fake-input-2");
    let out = carma(
        &dir,
        &data,
        &[
            "port",
            "bind",
            "input",
            "bydesc",
            "--device",
            "Fake Input 1",
        ],
    );
    assert_eq!(json(&out)["inputs"]["bydesc"]["device_key"], "fake-input-1");

    let before = std::fs::read_to_string(catalog_path(&data)).unwrap();
    let out = carma(
        &dir,
        &data,
        &[
            "port",
            "bind",
            "input",
            "nope",
            "--device",
            "No Such Device",
        ],
    );
    assert!(!out.status.success());
    let stderr = String::from_utf8_lossy(&out.stderr);
    for needle in [
        "fake-input-1",
        "Fake Input 1",
        "fake-input-2",
        "Fake Input 2",
    ] {
        assert!(
            stderr.contains(needle),
            "stderr must list {needle}: {stderr}"
        );
    }

    for selector in ["system: Fake Speakers (monitor)", "fake-monitor"] {
        let out = carma(
            &dir,
            &data,
            &["port", "bind", "input", "bad", "--device", selector],
        );
        assert!(!out.status.success(), "monitor {selector} must be refused");
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            stderr.contains("monitor devices cannot be bound as inputs"),
            "stderr: {stderr}"
        );
        assert!(stderr.contains("capture -p"), "hint missing: {stderr}");
    }
    assert_eq!(
        std::fs::read_to_string(catalog_path(&data)).unwrap(),
        before
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn malformed_catalog_errors_and_is_not_overwritten() {
    let dir = scratch("malformed");
    let data = dir.join("data");
    std::fs::create_dir_all(data.join("devices")).unwrap();
    std::fs::write(catalog_path(&data), b"{not json").unwrap();

    let out = carma(&dir, &data, &["port", "list"]);
    assert!(!out.status.success());
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("catalog")
            || String::from_utf8_lossy(&out.stderr).contains("json"),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let out = carma(
        &dir,
        &data,
        &["port", "bind", "input", "in", "--device", "fake-input-1"],
    );
    assert!(!out.status.success());
    assert_eq!(std::fs::read(catalog_path(&data)).unwrap(), b"{not json");

    // A structurally invalid binding is also an error, not silently repaired.
    let invalid = br#"{"inputs":{"in":{"device_key":"fake-input-1","device":"Fake Input 1","channels":[]}},"outputs":{}}"#;
    std::fs::write(catalog_path(&data), invalid).unwrap();
    let out = carma(&dir, &data, &["port", "list"]);
    assert!(!out.status.success());
    assert_eq!(std::fs::read(catalog_path(&data)).unwrap(), invalid);
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn bind_is_atomic_and_leaves_no_temp_file() {
    let dir = scratch("atomic");
    let data = dir.join("data");
    let out = carma(
        &dir,
        &data,
        &["port", "bind", "input", "in", "--device", "fake-input-1"],
    );
    assert!(out.status.success());
    let stray: Vec<String> = std::fs::read_dir(data.join("devices"))
        .unwrap()
        .filter_map(Result::ok)
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|name| name.contains(".tmp"))
        .collect();
    assert!(stray.is_empty(), "temp files left behind: {stray:?}");
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn concurrent_writers_keep_every_alias() {
    let dir = scratch("concurrent");
    let data = dir.join("data");
    let names: Vec<String> = (0..8).map(|i| format!("alias{i}")).collect();
    let children: Vec<_> = names
        .iter()
        .map(|alias| {
            Command::new(env!("CARGO_BIN_EXE_carma"))
                .args(["port", "bind", "input", alias, "--device", "Fake Input 2"])
                .current_dir(&dir)
                .env("CARMA_DEVICES", "fake")
                .env("CARMA_DATA_DIR", &data)
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::piped())
                .spawn()
                .expect("carma must spawn")
        })
        .collect();
    for child in children {
        let out = child.wait_with_output().unwrap();
        assert!(
            out.status.success(),
            "writer failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
    let saved: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(catalog_path(&data)).unwrap()).unwrap();
    for alias in names {
        assert!(
            saved["inputs"].get(&alias).is_some(),
            "lost concurrent alias {alias}: {saved}"
        );
    }
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn port_help_covers_list_bind_and_unbind() {
    let dir = scratch("help");
    let data = dir.join("data");
    for args in [
        &["port", "--help"][..],
        &["help", "port"][..],
        &["port", "bind", "--help"][..],
        &["port", "unbind", "--help"][..],
        &["port", "list", "--help"][..],
    ] {
        let out = carma(&dir, &data, args);
        assert!(out.status.success(), "help failed: {args:?}");
        let text = String::from_utf8_lossy(&out.stdout);
        assert!(text.to_lowercase().contains("carma port"), "{text}");
    }
    let out = carma(&dir, &data, &["port", "bind", "--help"]);
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(
        text.contains("--device") && text.contains("--channels"),
        "{text}"
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn devices_never_creates_the_catalog() {
    let dir = scratch("devices_only");
    let data = dir.join("data");
    let out = carma(&dir, &data, &["devices"]);
    assert!(out.status.success());
    assert!(!catalog_path(&data).exists());
    assert!(!data.join("devices").exists());
    std::fs::remove_dir_all(&dir).ok();
}
