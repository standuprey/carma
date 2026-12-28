//! Command-boundary scenarios for the global plugin catalog, fixed UI
//! validation, multi-turn plugin drafts, explicit artifact apply and soundbank
//! plugin-slot state transitions.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn scratch(label: &str) -> (PathBuf, PathBuf) {
    let dir = std::env::temp_dir().join(format!("carma_plugins_{}_{}", label, std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let data = dir.join("data");
    std::fs::create_dir_all(&dir).unwrap();
    (dir, data)
}

fn carma(dir: &Path, data: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_carma"))
        .args(args)
        .current_dir(dir)
        .env("CARMA_DATA_DIR", data)
        .output()
        .expect("carma must run")
}

fn ok_json(out: &Output) -> serde_json::Value {
    assert!(
        out.status.success(),
        "expected success, stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    serde_json::from_slice(&out.stdout).unwrap_or_else(|e| {
        panic!(
            "stdout must be compact JSON: {e}; got {}",
            String::from_utf8_lossy(&out.stdout)
        )
    })
}

fn fail(out: &Output) -> String {
    assert!(!out.status.success(), "expected failure, got success");
    String::from_utf8_lossy(&out.stderr).to_string()
}

fn test_clap_library() -> PathBuf {
    let exe = std::env::current_exe().expect("test binary path");
    let mut dir = exe.parent().expect("exe directory").to_path_buf();
    let mut best: Option<(PathBuf, std::time::SystemTime)> = None;
    loop {
        let candidate = dir.join("libtest_clap.so");
        if candidate.exists() {
            if let Ok(mtime) = std::fs::metadata(&candidate).and_then(|m| m.modified()) {
                if best.as_ref().is_none_or(|(_, b)| mtime > *b) {
                    best = Some((candidate, mtime));
                }
            }
        }
        if let Ok(entries) = std::fs::read_dir(dir.join("build")) {
            for entry in entries.flatten() {
                if entry.path().ends_with("test-clap")
                    || entry.path().file_name().is_some_and(|n| n == "test-clap")
                {
                    if let Ok(hashes) = std::fs::read_dir(entry.path()) {
                        for hash in hashes.flatten() {
                            let out = hash.path().join("out").join("libtest_clap.so");
                            if out.exists() {
                                if let Ok(mtime) =
                                    std::fs::metadata(&out).and_then(|m| m.modified())
                                {
                                    if best.as_ref().is_none_or(|(_, b)| mtime > *b) {
                                        best = Some((out, mtime));
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        if !dir.pop() {
            break;
        }
    }
    best.map(|(c, _)| c)
        .unwrap_or_else(|| panic!("libtest_clap.so not found above {}", exe.display()))
}
fn write_wav(path: &Path, frames: usize, value: f32) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let bps = 3usize;
    let body = frames * 2 * bps;
    let mut bytes = Vec::with_capacity(44 + body);
    bytes.extend_from_slice(b"RIFF");
    bytes.extend_from_slice(&((36 + body) as u32).to_le_bytes());
    bytes.extend_from_slice(b"WAVE");
    bytes.extend_from_slice(b"fmt ");
    bytes.extend_from_slice(&16u32.to_le_bytes());
    bytes.extend_from_slice(&1u16.to_le_bytes());
    bytes.extend_from_slice(&2u16.to_le_bytes());
    bytes.extend_from_slice(&48_000u32.to_le_bytes());
    bytes.extend_from_slice(&(48_000u32 * 2 * 3).to_le_bytes());
    bytes.extend_from_slice(&6u16.to_le_bytes());
    bytes.extend_from_slice(&24u16.to_le_bytes());
    bytes.extend_from_slice(b"data");
    bytes.extend_from_slice(&(body as u32).to_le_bytes());
    for _ in 0..frames * 2 {
        let v = (value.clamp(-1.0, 1.0) * 8_388_607.0) as i32;
        bytes.extend_from_slice(&v.to_le_bytes()[..3]);
    }
    std::fs::write(path, bytes).unwrap();
}

fn offset_ui() -> String {
    serde_json::json!({
        "width": 240,
        "height": 160,
        "controls": [
            { "id": "offset", "type": "knob", "variant": "continuous",
              "label": "Offset", "x": 16, "y": 16, "param": "offset",
              "min": 0.0, "max": 1.0, "default": 0.1 },
            { "id": "mode", "type": "knob", "variant": "selector",
              "label": "Mode", "x": 80, "y": 16, "param": "mode",
              "options": ["Off", "On"], "default": 0 },
            { "id": "scope", "type": "monitor", "label": "Scope",
              "x": 16, "y": 96, "width": 208, "height": 48 }
        ]
    })
    .to_string()
}

fn gain_ui() -> String {
    serde_json::json!({
        "width": 240,
        "height": 160,
        "controls": [
            { "id": "gain", "type": "knob", "variant": "continuous",
              "label": "Gain", "x": 16, "y": 16, "param": "gain",
              "min": 0.0, "max": 4.0, "default": 2.0 }
        ]
    })
    .to_string()
}

#[test]
fn drafts_store_edit_and_apply_only_with_a_valid_artifact() {
    let (dir, data) = scratch("drafts");
    let artifact = dir.join("effect.clap");
    std::fs::copy(test_clap_library(), &artifact).unwrap();
    let original_artifact = std::fs::read(&artifact).unwrap();

    // Default UI is an empty fixed 240×160 panel.
    let bare = ok_json(&carma(&dir, &data, &["prompt", "start"]));
    assert_eq!(bare["id"], "draft-1");
    assert_eq!(bare["state"], "discussing");
    assert_eq!(bare["ui"]["width"], 240);
    assert_eq!(bare["ui"]["height"], 160);
    assert_eq!(bare["ui"]["controls"].as_array().unwrap().len(), 0);

    let ui = offset_ui();
    let started = ok_json(&carma(
        &dir,
        &data,
        &["prompt", "start", "--name", "Offset Fx", "--ui", &ui],
    ));
    assert_eq!(started["id"], "draft-2");
    assert_eq!(started["messages"].as_array().unwrap().len(), 0);

    let msg1 = ok_json(&carma(
        &dir,
        &data,
        &[
            "prompt",
            "message",
            "draft-2",
            "--role",
            "user",
            "make an offset",
        ],
    ));
    assert_eq!(msg1["messages"][0]["role"], "user");
    let msg2 = ok_json(&carma(
        &dir,
        &data,
        &[
            "prompt",
            "message",
            "draft-2",
            "--role",
            "assistant",
            "ready",
        ],
    ));
    assert_eq!(msg2["messages"][1]["role"], "assistant");
    assert_eq!(msg2["messages"][1]["content"], "ready");

    let edited = ok_json(&carma(
        &dir,
        &data,
        &["prompt", "edit", "draft-2", "--name", "Offset Boost"],
    ));
    assert_eq!(edited["name"], "Offset Boost");
    let listed = ok_json(&carma(&dir, &data, &["prompt", "list"]));
    assert_eq!(listed["drafts"].as_array().unwrap().len(), 2);

    // Missing artifact changes nothing.
    let missing = dir.join("missing.clap");
    let err = fail(&carma(
        &dir,
        &data,
        &[
            "prompt",
            "apply",
            "draft-2",
            "--artifact",
            missing.to_str().unwrap(),
        ],
    ));
    assert!(err.contains("draft-2"), "{err}");
    assert!(err.contains("artifact"), "{err}");
    assert!(!data.join("lib/plugins/plugins.json").exists());
    let still = ok_json(&carma(&dir, &data, &["prompt", "show", "draft-2"]));
    assert_eq!(still["state"], "discussing");

    // A non-.clap artifact is refused with no catalog or draft state change.
    let wrong_ext = dir.join("effect.so");
    std::fs::copy(test_clap_library(), &wrong_ext).unwrap();
    let err = fail(&carma(
        &dir,
        &data,
        &[
            "prompt",
            "apply",
            "draft-2",
            "--artifact",
            wrong_ext.to_str().unwrap(),
        ],
    ));
    assert!(err.contains("draft-2") && err.contains(".clap"), "{err}");
    assert!(!data.join("lib/plugins/plugins.json").exists());
    assert_eq!(
        ok_json(&carma(&dir, &data, &["prompt", "show", "draft-2"]))["state"],
        "discussing"
    );

    // UI geometry and param errors fail before any catalog write.
    let bad_ui = serde_json::json!({
        "width": 240, "height": 160,
        "controls": [
            { "id": "a", "type": "knob", "variant": "continuous", "label": "A",
              "x": 16, "y": 16, "param": "offset", "min": 0.0, "max": 1.0, "default": 0.1 },
            { "id": "b", "type": "monitor", "x": 24, "y": 16, "width": 48, "height": 24 }
        ]
    })
    .to_string();
    let err = fail(&carma(&dir, &data, &["prompt", "start", "--ui", &bad_ui]));
    assert!(err.contains("overlap"), "{err}");
    let narrow = serde_json::json!({ "width": 250, "height": 160, "controls": [] }).to_string();
    let err = fail(&carma(&dir, &data, &["prompt", "start", "--ui", &narrow]));
    assert!(err.contains("240"), "{err}");

    let bad_ui = serde_json::json!({
        "width": 240, "height": 160,
        "controls": [
            { "id": "nope", "type": "knob", "variant": "continuous", "label": "Nope",
              "x": 16, "y": 16, "param": "missing", "min": 0.0, "max": 1.0, "default": 0.1 }
        ]
    })
    .to_string();
    let bad = ok_json(&carma(
        &dir,
        &data,
        &["prompt", "start", "--name", "Bad", "--ui", &bad_ui],
    ));
    let err = fail(&carma(
        &dir,
        &data,
        &[
            "prompt",
            "apply",
            bad["id"].as_str().unwrap(),
            "--artifact",
            artifact.to_str().unwrap(),
        ],
    ));
    assert!(err.contains("missing"), "{err}");
    assert_eq!(
        ok_json(&carma(
            &dir,
            &data,
            &["prompt", "show", bad["id"].as_str().unwrap()]
        ))["state"],
        "discussing"
    );

    // Explicit apply creates a reusable plugin and moves the draft to applied.
    let applied = ok_json(&carma(
        &dir,
        &data,
        &[
            "prompt",
            "apply",
            "draft-2",
            "--artifact",
            artifact.to_str().unwrap(),
        ],
    ));
    assert_eq!(applied["plugin"]["id"], "offset_boost");
    assert_eq!(applied["plugin"]["name"], "Offset Boost");
    assert!(applied["plugin"]["derived_from"].is_null());
    assert_eq!(applied["plugin"]["artifact"], "effect.clap");
    assert_eq!(applied["draft"]["state"], "applied");
    assert_eq!(applied["draft"]["plugin"], "offset_boost");
    assert_eq!(std::fs::read(&artifact).unwrap(), original_artifact);

    let plugins = ok_json(&carma(&dir, &data, &["plugin", "list"]));
    assert_eq!(plugins["plugins"].as_array().unwrap().len(), 1);
    assert_eq!(
        ok_json(&carma(&dir, &data, &["plugin", "show", "offset_boost"]))["artifact"],
        "effect.clap"
    );
    let err = fail(&carma(
        &dir,
        &data,
        &[
            "prompt",
            "apply",
            "draft-2",
            "--artifact",
            artifact.to_str().unwrap(),
        ],
    ));
    assert!(err.contains("already applied"), "{err}");

    // A base_plugin draft applies as a derived plugin without mutating the base.
    let gain = gain_ui();
    let derived = ok_json(&carma(
        &dir,
        &data,
        &[
            "prompt",
            "start",
            "--name",
            "Gain Twin",
            "--base-plugin",
            "offset_boost",
            "--ui",
            &gain,
        ],
    ));
    let applied_derived = ok_json(&carma(
        &dir,
        &data,
        &[
            "prompt",
            "apply",
            derived["id"].as_str().unwrap(),
            "--artifact",
            artifact.to_str().unwrap(),
        ],
    ));
    assert_eq!(applied_derived["plugin"]["id"], "gain_twin");
    assert_eq!(applied_derived["plugin"]["derived_from"], "offset_boost");
    assert_eq!(applied_derived["plugin"]["artifact"], "effect-1.clap");
    assert_eq!(
        ok_json(&carma(&dir, &data, &["plugin", "show", "offset_boost"]))["artifact"],
        "effect.clap"
    );

    // Duplicate copies the artifact deduped and records derived_from.
    let dup = ok_json(&carma(
        &dir,
        &data,
        &[
            "plugin",
            "duplicate",
            "offset_boost",
            "--new-id",
            "offset_copy",
            "--name",
            "Offset Copy",
        ],
    ));
    assert_eq!(dup["id"], "offset_copy");
    assert_eq!(dup["derived_from"], "offset_boost");
    assert_eq!(dup["artifact"], "effect-2.clap");
    assert!(data.join("lib/plugins/effect-2.clap").is_file());
    assert_eq!(
        ok_json(&carma(&dir, &data, &["plugin", "list"]))["plugins"]
            .as_array()
            .unwrap()
            .len(),
        3
    );

    // Removing a draft leaves the plugin it created; removing an unused plugin
    // removes its definition and artifact.
    ok_json(&carma(
        &dir,
        &data,
        &["prompt", "remove", derived["id"].as_str().unwrap()],
    ));
    assert_eq!(
        ok_json(&carma(&dir, &data, &["plugin", "show", "gain_twin"]))["id"],
        "gain_twin"
    );
    ok_json(&carma(&dir, &data, &["plugin", "remove", "offset_copy"]));
    assert!(!data.join("lib/plugins/effect-2.clap").exists());
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn soundbank_plugin_slots_track_scope_state_and_removal_guards() {
    let (dir, data) = scratch("slots");
    let artifact = dir.join("effect.clap");
    std::fs::copy(test_clap_library(), &artifact).unwrap();
    let ui = offset_ui();
    ok_json(&carma(
        &dir,
        &data,
        &["prompt", "start", "--name", "Offset", "--ui", &ui],
    ));
    ok_json(&carma(
        &dir,
        &data,
        &[
            "prompt",
            "apply",
            "draft-1",
            "--artifact",
            artifact.to_str().unwrap(),
        ],
    ));
    let kick = dir.join("kick.wav");
    write_wav(&kick, 240, 0.5);
    ok_json(&carma(
        &dir,
        &data,
        &["sound", "add", "Kick", kick.to_str().unwrap()],
    ));
    ok_json(&carma(
        &dir,
        &data,
        &["soundbank", "add", "Kit", "--type", "drum", "--id", "kit"],
    ));
    ok_json(&carma(
        &dir,
        &data,
        &["soundbank", "assign", "kit", "36", "kick"],
    ));
    ok_json(&carma(
        &dir,
        &data,
        &["soundbank", "add", "Pad", "--type", "pad", "--id", "pad"],
    ));
    ok_json(&carma(
        &dir,
        &data,
        &["soundbank", "assign", "pad", "60", "kick"],
    ));

    // Scope rules: Drum requires --key, Pad forbids it.
    let err = fail(&carma(
        &dir,
        &data,
        &["soundbank", "plugin", "add", "kit", "--plugin", "offset"],
    ));
    assert!(err.contains("--key"), "{err}");
    let err = fail(&carma(
        &dir,
        &data,
        &[
            "soundbank",
            "plugin",
            "add",
            "pad",
            "--plugin",
            "offset",
            "--key",
            "60",
        ],
    ));
    assert!(err.contains("--key"), "{err}");

    let kit = ok_json(&carma(
        &dir,
        &data,
        &[
            "soundbank",
            "plugin",
            "add",
            "kit",
            "--plugin",
            "offset",
            "--key",
            "36",
        ],
    ));
    assert_eq!(kit["keys"][0]["plugins"][0]["slot"], "plugin1");
    assert_eq!(kit["keys"][0]["plugins"][0]["plugin"], "offset");
    assert_eq!(kit["keys"][0]["plugins"][0]["state"], "activated");

    let kit = ok_json(&carma(
        &dir,
        &data,
        &[
            "soundbank",
            "plugin",
            "add",
            "kit",
            "--plugin",
            "offset",
            "--key",
            "36",
            "--bypass",
        ],
    ));
    assert_eq!(kit["keys"][0]["plugins"][1]["slot"], "plugin2");
    assert_eq!(kit["keys"][0]["plugins"][1]["state"], "ready");

    let disabled = ok_json(&carma(
        &dir,
        &data,
        &[
            "soundbank",
            "plugin",
            "disable",
            "kit",
            "plugin1",
            "--key",
            "36",
        ],
    ));
    assert_eq!(disabled["keys"][0]["plugins"][0]["state"], "ready");
    let enabled = ok_json(&carma(
        &dir,
        &data,
        &[
            "soundbank",
            "plugin",
            "enable",
            "kit",
            "plugin1",
            "--key",
            "36",
        ],
    ));
    assert_eq!(enabled["keys"][0]["plugins"][0]["state"], "activated");

    let pad = ok_json(&carma(
        &dir,
        &data,
        &["soundbank", "plugin", "add", "pad", "--plugin", "offset"],
    ));
    assert_eq!(pad["plugins"][0]["slot"], "plugin1");
    assert_eq!(pad["plugins"][0]["state"], "activated");

    // Missing artifact on add is loading; present garbage is failed.
    let installed = data.join("lib/plugins/effect.clap");
    std::fs::remove_file(&installed).unwrap();
    let kit = ok_json(&carma(
        &dir,
        &data,
        &[
            "soundbank",
            "plugin",
            "add",
            "kit",
            "--plugin",
            "offset",
            "--key",
            "36",
            "--slot",
            "late",
        ],
    ));
    let slots = kit["keys"][0]["plugins"].as_array().unwrap();
    assert_eq!(slots.len(), 3);
    assert_eq!(slots[2]["slot"], "late");
    assert_eq!(slots[2]["state"], "loading");

    let pad = ok_json(&carma(
        &dir,
        &data,
        &["soundbank", "plugin", "refresh", "pad"],
    ));
    assert_eq!(pad["plugins"][0]["state"], "loading");

    std::fs::write(&installed, b"not a clap library").unwrap();
    let pad = ok_json(&carma(
        &dir,
        &data,
        &["soundbank", "plugin", "refresh", "pad"],
    ));
    assert_eq!(pad["plugins"][0]["state"], "failed");
    let kit = ok_json(&carma(
        &dir,
        &data,
        &["soundbank", "plugin", "refresh", "kit", "--key", "36"],
    ));
    let slots = kit["keys"][0]["plugins"].as_array().unwrap();
    assert_eq!(slots[0]["state"], "failed");
    assert_eq!(slots[1]["state"], "failed");
    assert_eq!(slots[2]["state"], "failed");

    std::fs::copy(test_clap_library(), &installed).unwrap();
    let pad = ok_json(&carma(
        &dir,
        &data,
        &["soundbank", "plugin", "refresh", "pad"],
    ));
    assert_eq!(pad["plugins"][0]["state"], "ready");
    ok_json(&carma(
        &dir,
        &data,
        &["soundbank", "plugin", "enable", "pad", "plugin1"],
    ));
    let pad = ok_json(&carma(
        &dir,
        &data,
        &["soundbank", "plugin", "refresh", "pad"],
    ));
    assert_eq!(pad["plugins"][0]["state"], "activated");

    // Removing a referenced plugin refuses and names the soundbanks using it.
    let err = fail(&carma(&dir, &data, &["plugin", "remove", "offset"]));
    assert!(err.contains("kit"), "{err}");
    assert!(err.contains("pad"), "{err}");
    assert!(err.contains("soundbanks"), "{err}");
    assert!(data.join("lib/plugins/effect.clap").is_file());

    for slot in ["plugin1", "plugin2", "late"] {
        ok_json(&carma(
            &dir,
            &data,
            &["soundbank", "plugin", "remove", "kit", slot, "--key", "36"],
        ));
    }
    ok_json(&carma(
        &dir,
        &data,
        &["soundbank", "plugin", "remove", "pad", "plugin1"],
    ));
    ok_json(&carma(&dir, &data, &["plugin", "remove", "offset"]));
    assert!(!data.join("lib/plugins/effect.clap").exists());
    std::fs::remove_dir_all(&dir).ok();
}
