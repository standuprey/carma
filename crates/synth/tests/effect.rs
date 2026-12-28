//! Plan-time soundbank effect-chain scenarios: ordered Pad global chains,
//! per-key Drum chains, state handling (activated/ready/loading/failed) and
//! failure messages naming the bank/key/slot and plugin.

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use synth::{Instrument, SoundbankInstrument, TimedNote};

static ENV_LOCK: Mutex<()> = Mutex::new(());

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
    let body = frames * 2 * 4;
    let mut bytes = Vec::with_capacity(44 + body);
    bytes.extend_from_slice(b"RIFF");
    bytes.extend_from_slice(&((36 + body) as u32).to_le_bytes());
    bytes.extend_from_slice(b"WAVE");
    bytes.extend_from_slice(b"fmt ");
    bytes.extend_from_slice(&16u32.to_le_bytes());
    bytes.extend_from_slice(&3u16.to_le_bytes());
    bytes.extend_from_slice(&2u16.to_le_bytes());
    bytes.extend_from_slice(&48_000u32.to_le_bytes());
    bytes.extend_from_slice(&(48_000u32 * 2 * 4).to_le_bytes());
    bytes.extend_from_slice(&8u16.to_le_bytes());
    bytes.extend_from_slice(&32u16.to_le_bytes());
    bytes.extend_from_slice(b"data");
    bytes.extend_from_slice(&(body as u32).to_le_bytes());
    for _ in 0..frames * 2 {
        bytes.extend_from_slice(&value.to_le_bytes());
    }
    std::fs::write(path, bytes).unwrap();
}

fn write_library(data: &Path) {
    let _ = std::fs::remove_dir_all(data);
    std::fs::create_dir_all(data.join("lib/sounds")).unwrap();
    std::fs::create_dir_all(data.join("lib/soundbanks")).unwrap();
    std::fs::create_dir_all(data.join("lib/plugins")).unwrap();
    write_wav(&data.join("lib/sounds/tone.wav"), 1000, 0.25);
    std::fs::write(
        data.join("lib/sounds/sounds.json"),
        r#"{"sounds":[{"id":"tone","name":"Tone","path":"tone.wav","gain":1.0,"note":60}]}"#,
    )
    .unwrap();
    std::fs::copy(test_clap_library(), data.join("lib/plugins/effect.clap")).unwrap();
    std::fs::copy(test_clap_library(), data.join("lib/plugins/other.clap")).unwrap();
    let offset_ui = serde_json::json!({
        "width": 240, "height": 160,
        "controls": [
            { "id": "offset", "type": "knob", "variant": "continuous", "label": "Offset",
              "x": 16, "y": 16, "param": "offset", "min": 0.0, "max": 1.0, "default": 0.1 }
        ]
    });
    let gain_ui = serde_json::json!({
        "width": 240, "height": 160,
        "controls": [
            { "id": "gain", "type": "knob", "variant": "continuous", "label": "Gain",
              "x": 16, "y": 16, "param": "gain", "min": 0.0, "max": 4.0, "default": 2.0 }
        ]
    });
    let mismatch_ui = serde_json::json!({
        "width": 240, "height": 160,
        "controls": [
            { "id": "nope", "type": "knob", "variant": "continuous", "label": "Nope",
              "x": 16, "y": 16, "param": "nope", "min": 0.0, "max": 1.0, "default": 0.5 }
        ]
    });
    let plugins = serde_json::json!({ "plugins": [
        { "id": "offset", "name": "Offset", "artifact": "effect.clap", "derived_from": null, "ui": offset_ui },
        { "id": "gain", "name": "Gain", "artifact": "effect.clap", "derived_from": null, "ui": gain_ui },
        { "id": "mismatch", "name": "Mismatch", "artifact": "effect.clap", "derived_from": null, "ui": mismatch_ui },
        { "id": "missing", "name": "Missing", "artifact": "missing.clap", "derived_from": null, "ui": offset_ui }
    ]});
    std::fs::write(
        data.join("lib/plugins/plugins.json"),
        serde_json::to_string(&plugins).unwrap(),
    )
    .unwrap();
    // A directory rather than a file to force a load failure for "bad.clap".
    std::fs::create_dir_all(data.join("lib/plugins/bad.clap")).unwrap();
}

fn write_banks(data: &Path, banks: serde_json::Value) {
    std::fs::write(
        data.join("lib/soundbanks/soundbanks.json"),
        serde_json::to_string(&banks).unwrap(),
    )
    .unwrap();
}

fn slot(slot: &str, plugin: &str, state: &str) -> serde_json::Value {
    serde_json::json!({ "slot": slot, "plugin": plugin, "state": state })
}

fn render(bank: &str, pitch: u8) -> Result<Vec<f32>, String> {
    let mut inst = SoundbankInstrument::load(bank)?;
    let mut out = vec![0.0f32; 480 * 2];
    let note = TimedNote {
        pitch,
        velocity: 100,
        start: 0,
        gate: 100,
    };
    inst.render(&[note], 0, &mut out);
    Ok(out)
}

fn assert_peak(audio: &[f32], expected: f32) {
    for sample in audio {
        assert!(
            (sample - expected).abs() < 1e-3,
            "expected {expected}, got {sample}"
        );
    }
}

#[test]
fn ordered_pad_and_per_key_drum_chains_apply_at_plan() {
    let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let data = std::env::temp_dir().join(format!("carma_synth_effect_{}", std::process::id()));
    write_library(&data);
    std::env::set_var("CARMA_DATA_DIR", &data);

    write_banks(
        &data,
        serde_json::json!({ "soundbanks": [
            { "id": "pad-og", "name": "Pad OG", "type": "pad", "color": "gray",
              "keys": [ { "key": 60, "sound": "tone", "gain": 1.0, "plugins": [] } ],
              "plugins": [ slot("plugin1", "offset", "activated"), slot("plugin2", "gain", "activated") ] },
            { "id": "pad-go", "name": "Pad GO", "type": "pad", "color": "gray",
              "keys": [ { "key": 60, "sound": "tone", "gain": 1.0, "plugins": [] } ],
              "plugins": [ slot("plugin1", "gain", "activated"), slot("plugin2", "offset", "activated") ] },
            { "id": "drum", "name": "Drum", "type": "drum", "color": "gray",
              "keys": [
                { "key": 36, "sound": "tone", "gain": 1.0,
                  "plugins": [ slot("plugin1", "gain", "activated") ] },
                { "key": 38, "sound": "tone", "gain": 1.0, "plugins": [] }
              ],
              "plugins": [] }
        ]}),
    );

    let pad_og = render("pad-og", 60).unwrap();
    assert_peak(&pad_og, 0.7); // (0.25 + 0.1) * 2
    let pad_go = render("pad-go", 60).unwrap();
    assert_peak(&pad_go, 0.6); // 0.25 * 2 + 0.1
    let drum_gain = render("drum", 36).unwrap();
    assert_peak(&drum_gain, 0.5); // key 36's chain scales its own voice
    let drum_dry = render("drum", 38).unwrap();
    assert_peak(&drum_dry, 0.25); // key 38 has no chain

    // Edits stage and apply at the next plan/reload: swapping the order changes
    // the newly loaded chain's output.
    write_banks(
        &data,
        serde_json::json!({ "soundbanks": [
            { "id": "pad-og", "name": "Pad OG", "type": "pad", "color": "gray",
              "keys": [ { "key": 60, "sound": "tone", "gain": 1.0, "plugins": [] } ],
              "plugins": [ slot("plugin1", "gain", "activated"), slot("plugin2", "offset", "activated") ] }
        ]}),
    );
    let reloaded = render("pad-og", 60).unwrap();
    assert_peak(&reloaded, 0.6);

    std::env::remove_var("CARMA_DATA_DIR");
    std::fs::remove_dir_all(&data).ok();
}

#[test]
fn chain_states_bypass_and_failures_name_bank_key_slot_and_plugin() {
    let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let data =
        std::env::temp_dir().join(format!("carma_synth_effect_state_{}", std::process::id()));
    write_library(&data);
    std::env::set_var("CARMA_DATA_DIR", &data);

    let key = serde_json::json!([
        { "key": 60, "sound": "tone", "gain": 1.0, "plugins": [] }
    ]);
    write_banks(
        &data,
        serde_json::json!({ "soundbanks": [
            { "id": "pad-ready", "name": "Ready", "type": "pad", "color": "gray",
              "keys": key, "plugins": [ slot("plugin1", "offset", "ready") ] },
            { "id": "pad-loading", "name": "Loading", "type": "pad", "color": "gray",
              "keys": key, "plugins": [ slot("plugin1", "offset", "loading") ] },
            { "id": "pad-failed", "name": "Failed", "type": "pad", "color": "gray",
              "keys": key, "plugins": [ slot("plugin1", "offset", "failed") ] },
            { "id": "pad-missing", "name": "Missing", "type": "pad", "color": "gray",
              "keys": key, "plugins": [ slot("plugin1", "missing", "activated") ] },
            { "id": "pad-bad", "name": "Bad", "type": "pad", "color": "gray",
              "keys": key, "plugins": [ slot("plugin1", "bad", "activated") ] },
            { "id": "pad-mismatch", "name": "Mismatch", "type": "pad", "color": "gray",
              "keys": key, "plugins": [ slot("plugin1", "mismatch", "activated") ] },
            { "id": "drum-loading", "name": "Drum Loading", "type": "drum", "color": "gray",
              "keys": [ { "key": 36, "sound": "tone", "gain": 1.0,
                          "plugins": [ slot("plugin1", "offset", "loading") ] } ],
              "plugins": [] },
            { "id": "drum-unknown", "name": "Drum Unknown", "type": "drum", "color": "gray",
              "keys": [ { "key": 36, "sound": "tone", "gain": 1.0,
                          "plugins": [ slot("plugin1", "ghost", "activated") ] } ],
              "plugins": [] }
        ]}),
    );
    // Add a bad-artifact definition (directory artifact) for load failure.
    let ui = serde_json::json!({
        "width": 240, "height": 160,
        "controls": [
            { "id": "offset", "type": "knob", "variant": "continuous", "label": "Offset",
              "x": 16, "y": 16, "param": "offset", "min": 0.0, "max": 1.0, "default": 0.1 }
        ]
    });
    let mut plugins: serde_json::Value =
        serde_json::from_slice(&std::fs::read(data.join("lib/plugins/plugins.json")).unwrap())
            .unwrap();
    plugins["plugins"]
        .as_array_mut()
        .unwrap()
        .push(serde_json::json!({
            "id": "bad", "name": "Bad", "artifact": "bad.clap", "derived_from": null, "ui": ui
        }));
    std::fs::write(
        data.join("lib/plugins/plugins.json"),
        serde_json::to_string(&plugins).unwrap(),
    )
    .unwrap();

    let ready = render("pad-ready", 60).unwrap();
    assert_peak(&ready, 0.25); // ready loads/validates but bypasses

    let err = render("pad-loading", 60).unwrap_err();
    assert!(
        err.contains("pad-loading")
            && err.contains("plugin1")
            && err.contains("offset")
            && err.contains("loading"),
        "{err}"
    );
    let err = render("pad-failed", 60).unwrap_err();
    assert!(
        err.contains("pad-failed")
            && err.contains("plugin1")
            && err.contains("offset")
            && err.contains("failed"),
        "{err}"
    );
    let err = render("pad-missing", 60).unwrap_err();
    assert!(
        err.contains("pad-missing") && err.contains("plugin1") && err.contains("missing"),
        "{err}"
    );
    let err = render("pad-bad", 60).unwrap_err();
    assert!(
        err.contains("pad-bad") && err.contains("plugin1") && err.contains("bad"),
        "{err}"
    );
    let err = render("pad-mismatch", 60).unwrap_err();
    assert!(
        err.contains("pad-mismatch")
            && err.contains("slot plugin1")
            && err.contains("mismatch")
            && err.contains("nope"),
        "{err}"
    );
    let err = render("drum-loading", 36).unwrap_err();
    assert!(
        err.contains("drum-loading")
            && err.contains("key 36")
            && err.contains("plugin1")
            && err.contains("loading"),
        "{err}"
    );
    let err = render("drum-unknown", 36).unwrap_err();
    assert!(
        err.contains("drum-unknown")
            && err.contains("key 36")
            && err.contains("plugin1")
            && err.contains("ghost"),
        "{err}"
    );

    std::env::remove_var("CARMA_DATA_DIR");
    std::fs::remove_dir_all(&data).ok();
}
