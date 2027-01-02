//! Command-boundary scenarios for the global audio, sound and soundbank
//! library commands: catalog round-trips, atomic validation, media naming and
//! cleanup, sound notes and cascades, Drum/Pad rules, and import/track wiring.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn scratch(label: &str) -> (PathBuf, PathBuf) {
    let dir = std::env::temp_dir().join(format!("carma_lib_{}_{}", label, std::process::id()));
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

fn write_wav(path: &Path, rate: u32, bits: u16, frames: usize, value: f32) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let bps = usize::from(bits / 8);
    let body = frames * 2 * bps;
    let mut bytes = Vec::with_capacity(44 + body);
    bytes.extend_from_slice(b"RIFF");
    bytes.extend_from_slice(&((36 + body) as u32).to_le_bytes());
    bytes.extend_from_slice(b"WAVE");
    bytes.extend_from_slice(b"fmt ");
    bytes.extend_from_slice(&16u32.to_le_bytes());
    bytes.extend_from_slice(&1u16.to_le_bytes());
    bytes.extend_from_slice(&2u16.to_le_bytes());
    bytes.extend_from_slice(&rate.to_le_bytes());
    bytes.extend_from_slice(&(rate * 2 * u32::from(bits / 8)).to_le_bytes());
    bytes.extend_from_slice(&(2 * bits / 8).to_le_bytes());
    bytes.extend_from_slice(&bits.to_le_bytes());
    bytes.extend_from_slice(b"data");
    bytes.extend_from_slice(&(body as u32).to_le_bytes());
    for _ in 0..frames * 2 {
        if bits == 16 {
            let v = (value.clamp(-1.0, 1.0) * 32_767.0) as i16;
            bytes.extend_from_slice(&v.to_le_bytes());
        } else {
            let v = (value.clamp(-1.0, 1.0) * 8_388_607.0) as i32;
            bytes.extend_from_slice(&v.to_le_bytes()[..3]);
        }
    }
    std::fs::write(path, bytes).unwrap();
}

fn catalog(path: &Path) -> serde_json::Value {
    serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap()
}

#[test]
fn audio_catalog_round_trip_media_dedup_cleanup_and_validation() {
    let (dir, data) = scratch("audio");
    let kick_a = dir.join("a/kick.wav");
    let kick_b = dir.join("b/kick.wav");
    let other = dir.join("other.wav");
    write_wav(&kick_a, 48_000, 24, 120, 0.25);
    write_wav(&kick_b, 44_100, 16, 4_410, 0.5);
    write_wav(&other, 48_000, 24, 80, 0.75);
    let original_a = std::fs::read(&kick_a).unwrap();

    let first = ok_json(&carma(
        &dir,
        &data,
        &["audio", "add", "Kick One", kick_a.to_str().unwrap()],
    ));
    assert_eq!(first["id"], "kick_one");
    assert_eq!(first["name"], "Kick One");
    assert_eq!(first["path"], "kick.wav");
    assert_eq!(first["sample_rate"], 48_000);
    assert_eq!(first["channels"], 2);
    assert_eq!(first["frames"], 120);
    let media = data.join("lib/audios/kick.wav");
    assert_eq!(std::fs::read(&media).unwrap(), original_a);
    let catalog_path = data.join("lib/audios/audios.json");
    assert_eq!(
        catalog(&catalog_path),
        serde_json::json!({ "audios": [first] })
    );

    // Auto id and media basename both dedup on collision.
    let second = ok_json(&carma(
        &dir,
        &data,
        &["audio", "add", "Kick One", kick_b.to_str().unwrap()],
    ));
    assert_eq!(second["id"], "kick_one-1");
    assert_eq!(second["path"], "kick-1.wav");
    assert_eq!(second["frames"], 4_800);
    assert_eq!(
        ok_json(&carma(&dir, &data, &["audio", "list"]))["audios"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    assert_eq!(
        ok_json(&carma(&dir, &data, &["audio", "show", "kick_one-1"])),
        second
    );

    // Explicit duplicate id refuses and cleans its staged media file.
    let before = std::fs::read(&catalog_path).unwrap();
    let wav_count = |dir: &Path| {
        std::fs::read_dir(dir)
            .unwrap()
            .filter_map(Result::ok)
            .filter(|e| e.path().extension().and_then(|x| x.to_str()) == Some("wav"))
            .count()
    };
    let before_count = wav_count(&data.join("lib/audios"));
    let err = fail(&carma(
        &dir,
        &data,
        &[
            "audio",
            "add",
            "Other",
            other.to_str().unwrap(),
            "--id",
            "kick_one",
        ],
    ));
    assert!(
        err.contains("audios") && err.contains("duplicate id kick_one"),
        "{err}"
    );
    assert_eq!(std::fs::read(&catalog_path).unwrap(), before);
    assert_eq!(wav_count(&data.join("lib/audios")), before_count);
    assert!(!data.join("lib/audios/other.wav").exists());

    // Remove deletes the entry and its owned WAV; unknown id errors.
    assert_eq!(
        ok_json(&carma(&dir, &data, &["audio", "remove", "kick_one"])),
        serde_json::json!({ "removed": "kick_one" })
    );
    assert!(!media.exists());
    assert!(data.join("lib/audios/kick-1.wav").exists());
    let err = fail(&carma(&dir, &data, &["audio", "show", "kick_one"]));
    assert!(err.contains("unknown audio id kick_one"), "{err}");

    // Malformed catalog entries error naming collection/entry and leave the
    // file byte-for-byte unchanged.
    let bad = br#"{"audios":[{"id":"bad","name":"Bad","path":"../escape.wav","sample_rate":48000,"channels":2,"frames":1}]}"#;
    std::fs::write(&catalog_path, bad).unwrap();
    let err = fail(&carma(&dir, &data, &["audio", "list"]));
    assert!(err.contains("audios[0]") && err.contains("path"), "{err}");
    assert_eq!(std::fs::read(&catalog_path).unwrap(), bad);

    // Duplicate ids in the file are a validation error naming the entry.
    let dup = br#"{"audios":[{"id":"a","name":"A","path":"a.wav","sample_rate":48000,"channels":2,"frames":1},{"id":"a","name":"B","path":"b.wav","sample_rate":48000,"channels":2,"frames":1}]}"#;
    std::fs::write(&catalog_path, dup).unwrap();
    let err = fail(&carma(&dir, &data, &["audio", "list"]));
    assert!(
        err.contains("audios[1]") && err.contains("duplicate id a"),
        "{err}"
    );
    assert_eq!(std::fs::read(&catalog_path).unwrap(), dup);

    // `create` keeps an empty `sources: []` and no sounds/soundbanks fields.
    let proj_base = dir.join("projects");
    std::fs::create_dir_all(&proj_base).unwrap();
    let out = carma(
        &dir,
        &data,
        &["create", proj_base.to_str().unwrap(), "Lib Project"],
    );
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let doc = catalog(&proj_base.join("lib_project/project.json"));
    assert_eq!(doc["sources"], serde_json::json!([]));
    assert!(doc.get("sounds").is_none() && doc.get("soundbanks").is_none());

    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn sound_note_media_cascade_cleanup_and_catalog_validation() {
    let (dir, data) = scratch("sound");
    let kick_a = dir.join("a/kick.wav");
    let kick_b = dir.join("b/kick.wav");
    let other = dir.join("other.wav");
    write_wav(&kick_a, 48_000, 24, 100, 0.25);
    write_wav(&kick_b, 48_000, 24, 90, 0.5);
    write_wav(&other, 48_000, 24, 70, 0.75);

    let raw = ok_json(&carma(
        &dir,
        &data,
        &["audio", "add", "Raw Kick", kick_a.to_str().unwrap()],
    ));
    assert_eq!(raw["id"], "raw_kick");

    let kick = ok_json(&carma(
        &dir,
        &data,
        &[
            "sound",
            "add",
            "Kick",
            kick_a.to_str().unwrap(),
            "--gain",
            "1.5",
            "--note",
            "36",
        ],
    ));
    assert_eq!(kick["id"], "kick");
    assert_eq!(kick["path"], "kick.wav");
    assert_eq!(kick["gain"], 1.5);
    assert_eq!(kick["note"], 36);
    assert!(data.join("lib/sounds/kick.wav").exists());

    let second = ok_json(&carma(
        &dir,
        &data,
        &["sound", "add", "Kick", kick_b.to_str().unwrap()],
    ));
    assert_eq!(second["id"], "kick-1");
    assert_eq!(second["path"], "kick-1.wav");
    assert_eq!(second["gain"], 1.0);
    assert!(second.get("note").is_none());

    // Note set/clear and name/gain update.
    let cleared = ok_json(&carma(
        &dir,
        &data,
        &["sound", "set", "kick", "--clear-note"],
    ));
    assert!(cleared.get("note").is_none());
    let catalog_path = data.join("lib/sounds/sounds.json");
    assert!(catalog(&catalog_path)["sounds"][0].get("note").is_none());
    let set = ok_json(&carma(
        &dir,
        &data,
        &[
            "sound",
            "set",
            "kick",
            "--name",
            "Kick Drum",
            "--gain",
            "0.5",
            "--note",
            "42",
        ],
    ));
    assert_eq!(set["name"], "Kick Drum");
    assert_eq!(set["gain"], 0.5);
    assert_eq!(set["note"], 42);
    assert_eq!(
        carma(&dir, &data, &["sound", "set", "kick", "--note", "128"])
            .status
            .code(),
        Some(2)
    );
    assert_eq!(
        carma(
            &dir,
            &data,
            &["sound", "set", "kick", "--note", "40", "--clear-note"]
        )
        .status
        .code(),
        Some(2)
    );

    // Explicit duplicate id refuses and cleans staged media.
    let before = std::fs::read(&catalog_path).unwrap();
    let err = fail(&carma(
        &dir,
        &data,
        &[
            "sound",
            "add",
            "Other",
            other.to_str().unwrap(),
            "--id",
            "kick",
        ],
    ));
    assert!(
        err.contains("sounds") && err.contains("duplicate id kick"),
        "{err}"
    );
    assert_eq!(std::fs::read(&catalog_path).unwrap(), before);
    assert!(!data.join("lib/sounds/other.wav").exists());

    // Soundbank key assignments cascade when the sound is removed.
    let kit = ok_json(&carma(
        &dir,
        &data,
        &["soundbank", "add", "Kit", "--type", "drum"],
    ));
    assert_eq!(kit["id"], "kit");
    ok_json(&carma(
        &dir,
        &data,
        &[
            "soundbank",
            "assign",
            "kit",
            "38",
            "kick-1",
            "--gain",
            "0.7",
        ],
    ));
    let assigned = ok_json(&carma(
        &dir,
        &data,
        &["soundbank", "assign", "kit", "36", "kick", "--gain", "0.5"],
    ));
    assert_eq!(assigned["keys"][0]["key"], 36);
    assert_eq!(assigned["keys"][1]["key"], 38);

    // Removing the audio deletes its WAV but leaves the derived sound intact.
    ok_json(&carma(&dir, &data, &["audio", "remove", "raw_kick"]));
    assert!(!data.join("lib/audios/kick.wav").exists());
    assert_eq!(
        ok_json(&carma(&dir, &data, &["sound", "show", "kick"]))["id"],
        "kick"
    );
    assert!(data.join("lib/sounds/kick.wav").exists());

    let removed = ok_json(&carma(&dir, &data, &["sound", "remove", "kick"]));
    assert_eq!(removed["removed"], "kick");
    assert_eq!(
        removed["pruned"],
        serde_json::json!([{ "bank": "kit", "keys": [36] }])
    );
    assert!(!data.join("lib/sounds/kick.wav").exists());
    assert!(data.join("lib/sounds/kick-1.wav").exists());
    let bank = ok_json(&carma(&dir, &data, &["soundbank", "show", "kit"]));
    assert_eq!(bank["keys"].as_array().unwrap().len(), 1);
    assert_eq!(bank["keys"][0]["key"], 38);

    // Invalid sound catalog entries name the collection/entry and leave the
    // file unchanged.
    let bad = br#"{"sounds":[{"id":"s","name":"S","path":"/abs.wav","gain":9.0}]}"#;
    std::fs::write(&catalog_path, bad).unwrap();
    let err = fail(&carma(&dir, &data, &["sound", "list"]));
    assert!(err.contains("sounds[0]"), "{err}");
    assert_eq!(std::fs::read(&catalog_path).unwrap(), bad);

    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn soundbank_drum_pad_rules_operations_and_validation() {
    let (dir, data) = scratch("bank");
    let lead = dir.join("lead.wav");
    let bass = dir.join("bass.wav");
    write_wav(&lead, 48_000, 24, 64, 0.25);
    write_wav(&bass, 48_000, 24, 64, 0.75);
    ok_json(&carma(
        &dir,
        &data,
        &["sound", "add", "Lead", lead.to_str().unwrap()],
    ));
    ok_json(&carma(
        &dir,
        &data,
        &["sound", "add", "Bass", bass.to_str().unwrap()],
    ));

    let pad = ok_json(&carma(
        &dir,
        &data,
        &[
            "soundbank",
            "add",
            "Pad",
            "--type",
            "pad",
            "--color",
            "blue",
        ],
    ));
    assert_eq!(pad["id"], "pad");
    assert_eq!(pad["type"], "pad");
    assert_eq!(pad["color"], "blue");
    assert_eq!(pad["keys"], serde_json::json!([]));

    ok_json(&carma(
        &dir,
        &data,
        &["soundbank", "assign", "pad", "60", "lead"],
    ));
    let lead_pad = ok_json(&carma(
        &dir,
        &data,
        &["soundbank", "assign", "pad", "64", "lead", "--gain", "2"],
    ));
    assert_eq!(lead_pad["keys"].as_array().unwrap().len(), 2);
    assert_eq!(lead_pad["keys"][0]["key"], 60);
    assert_eq!(lead_pad["keys"][1]["gain"], 2.0);

    // Pad refuses a second sound naming the collection/entry and leaves the
    // catalog unchanged.
    let bank_path = data.join("lib/soundbanks/soundbanks.json");
    let before = std::fs::read(&bank_path).unwrap();
    let err = fail(&carma(
        &dir,
        &data,
        &["soundbank", "assign", "pad", "67", "bass"],
    ));
    assert!(
        err.contains("soundbanks[0]") && err.contains("single sound"),
        "{err}"
    );
    assert_eq!(std::fs::read(&bank_path).unwrap(), before);

    // Empty banks are legal; set updates name/color and validates type rules.
    let empty = ok_json(&carma(
        &dir,
        &data,
        &["soundbank", "add", "Empty", "--type", "drum"],
    ));
    assert_eq!(empty["color"], "gray");
    assert_eq!(empty["keys"], serde_json::json!([]));
    ok_json(&carma(
        &dir,
        &data,
        &[
            "soundbank",
            "set",
            "pad",
            "--name",
            "Pads",
            "--color",
            "teal",
        ],
    ));
    let err = fail(&carma(
        &dir,
        &data,
        &["soundbank", "set", "pad", "--color", "Blue!"],
    ));
    assert!(
        err.contains("soundbanks[0]") && err.contains("color"),
        "{err}"
    );

    // Drum allows distinct sounds and sorts keys ascending; assign replaces.
    ok_json(&carma(
        &dir,
        &data,
        &["soundbank", "add", "Kit", "--type", "drum", "--id", "kit"],
    ));
    ok_json(&carma(
        &dir,
        &data,
        &["soundbank", "assign", "kit", "1", "bass"],
    ));
    ok_json(&carma(
        &dir,
        &data,
        &["soundbank", "assign", "kit", "0", "lead", "--gain", "0.25"],
    ));
    let kit = ok_json(&carma(&dir, &data, &["soundbank", "show", "kit"]));
    assert_eq!(kit["keys"][0]["key"], 0);
    assert_eq!(kit["keys"][0]["sound"], "lead");
    assert_eq!(kit["keys"][0]["gain"], 0.25);
    assert_eq!(kit["keys"][1]["key"], 1);

    let replaced = ok_json(&carma(
        &dir,
        &data,
        &["soundbank", "assign", "kit", "0", "bass", "--gain", "0.4"],
    ));
    assert_eq!(replaced["keys"][0]["sound"], "bass");
    assert_eq!(replaced["keys"][0]["gain"], 0.4);
    let err = fail(&carma(
        &dir,
        &data,
        &["soundbank", "assign", "kit", "2", "nope"],
    ));
    assert!(err.contains("unknown sound nope"), "{err}");
    ok_json(&carma(&dir, &data, &["soundbank", "unassign", "kit", "0"]));
    let err = fail(&carma(&dir, &data, &["soundbank", "unassign", "kit", "0"]));
    assert!(err.contains("no assignment for key 0"), "{err}");

    let current_kit = ok_json(&carma(&dir, &data, &["soundbank", "show", "kit"]));
    let dup = ok_json(&carma(
        &dir,
        &data,
        &[
            "soundbank",
            "duplicate",
            "kit",
            "--name",
            "Kit Copy",
            "--new-id",
            "kit2",
        ],
    ));
    assert_eq!(dup["id"], "kit2");
    assert_eq!(dup["name"], "Kit Copy");
    assert_eq!(dup["keys"], current_kit["keys"]);
    let err = fail(&carma(
        &dir,
        &data,
        &["soundbank", "duplicate", "kit", "--new-id", "kit2"],
    ));
    assert!(err.contains("duplicate id kit2"), "{err}");

    // Removing a bank leaves sounds untouched.
    assert_eq!(
        ok_json(&carma(&dir, &data, &["soundbank", "remove", "kit"])),
        serde_json::json!({ "removed": "kit" })
    );
    assert_eq!(
        ok_json(&carma(&dir, &data, &["sound", "show", "lead"]))["id"],
        "lead"
    );

    // Rule validation on malformed catalog files names the entry and leaves
    // the file unchanged.
    let key_plugins = br#"{"soundbanks":[{"id":"d","name":"D","type":"drum","color":"gray","keys":[{"key":60,"sound":"lead","gain":1.0,"plugins":[{"slot":"plugin1","plugin":"p","state":"activated"}]}],"plugins":[]}]}"#;
    std::fs::write(&bank_path, key_plugins).unwrap();
    let err = fail(&carma(&dir, &data, &["soundbank", "list"]));
    assert!(
        err.contains("soundbanks[0]") && err.contains("whole soundbank"),
        "{err}"
    );
    assert_eq!(std::fs::read(&bank_path).unwrap(), key_plugins);

    let unknown_sound = br#"{"soundbanks":[{"id":"d","name":"D","type":"drum","color":"gray","keys":[{"key":1,"sound":"ghost","gain":1.0,"plugins":[]}],"plugins":[]}]}"#;
    std::fs::write(&bank_path, unknown_sound).unwrap();
    let err = fail(&carma(&dir, &data, &["soundbank", "list"]));
    assert!(err.contains("unknown sound ghost"), "{err}");
    assert_eq!(std::fs::read(&bank_path).unwrap(), unknown_sound);

    let project_instrument = br#"{"soundbanks":[{"id":"d","name":"D","type":"pad","color":"gray","instrument":"inst-1","keys":[],"plugins":[]}]}"#;
    std::fs::write(&bank_path, project_instrument).unwrap();
    let err = fail(&carma(&dir, &data, &["soundbank", "list"]));
    assert!(
        err.contains("soundbanks[0]") && err.contains("instrument"),
        "{err}"
    );
    assert_eq!(std::fs::read(&bank_path).unwrap(), project_instrument);

    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn import_appends_project_refs_and_audio_track_resolves_library_frames() {
    let (dir, data) = scratch("importref");
    std::env::set_var("CARMA_DATA_DIR", &data);
    let base = dir.join("projects");
    std::fs::create_dir_all(&base).unwrap();
    let out = carma(&dir, &data, &["create", base.to_str().unwrap(), "Refs"]);
    assert!(out.status.success());
    let config = base.join("refs/project.json");
    let wav = dir.join("tone.wav");
    write_wav(&wav, 48_000, 24, 2_400, 0.25);

    let out = carma(
        &dir,
        &data,
        &[
            "import",
            wav.to_str().unwrap(),
            "-c",
            config.to_str().unwrap(),
        ],
    );
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let doc = catalog(&config);
    assert_eq!(doc["sources"].as_array().unwrap().len(), 1);
    assert_eq!(
        doc["sources"][0],
        serde_json::json!({ "id": "tone", "audio": "tone" })
    );
    let audio = config::library::get_audio("tone").unwrap();
    assert_eq!(audio.frames, 2_400);
    assert!(config::library::audio_file(&audio).exists());

    let out = carma(
        &dir,
        &data,
        &[
            "create",
            "audio-track",
            "--source",
            "tone",
            "-c",
            config.to_str().unwrap(),
        ],
    );
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let doc = catalog(&config);
    let clip = &doc["tracks"][0]["clips"][0];
    assert_eq!(clip["content"]["source"], "tone");
    assert_eq!(clip["length"]["audio"], 2_400 * 5_880);

    // Legacy path-only project sources stay readable through the same reader.
    let legacy = dir.join("legacy.wav");
    write_wav(&legacy, 48_000, 24, 240, 0.5);
    let mut doc = catalog(&config);
    doc["sources"]
        .as_array_mut()
        .unwrap()
        .push(serde_json::json!({ "id": "old", "path": "legacy.wav", "frames": 240 }));
    std::fs::write(&config, serde_json::to_vec_pretty(&doc).unwrap()).unwrap();
    let resolved = config::FileConfig::open(&config)
        .unwrap()
        .resolved_sources(config.parent().unwrap())
        .unwrap();
    assert_eq!(resolved.len(), 2);
    let tone = resolved.iter().find(|s| s.id == "tone").unwrap();
    assert_eq!(tone.frames, Some(2_400));
    assert!(tone.path.ends_with("lib/audios/tone.wav"));
    let old = resolved.iter().find(|s| s.id == "old").unwrap();
    assert_eq!(old.path, config.parent().unwrap().join("legacy.wav"));

    // Unknown library audio errors naming the source id.
    let mut broken = catalog(&config);
    broken["sources"][0]["audio"] = serde_json::json!("missing-audio");
    std::fs::write(&config, serde_json::to_vec_pretty(&broken).unwrap()).unwrap();
    let err = config::FileConfig::open(&config)
        .unwrap()
        .resolved_sources(config.parent().unwrap())
        .unwrap_err();
    assert!(
        err.contains("source tone") && err.contains("unknown audio missing-audio"),
        "{err}"
    );

    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn audio_and_sound_set_update_names_and_replace_media_atomically() {
    let (dir, data) = scratch("set_media");
    let first = dir.join("first.wav");
    let second = dir.join("second.wav");
    let corrupt = dir.join("corrupt.wav");
    write_wav(&first, 48_000, 24, 100, 0.25);
    write_wav(&second, 48_000, 24, 240, 0.75);
    std::fs::write(&corrupt, b"not a wav").unwrap();

    let audio = ok_json(&carma(
        &dir,
        &data,
        &["audio", "add", "Original", first.to_str().unwrap()],
    ));
    let audio_id = audio["id"].as_str().unwrap().to_string();
    let audio_media = data.join("lib/audios").join(audio["path"].as_str().unwrap());
    assert_eq!(audio["frames"], 100);

    let renamed = ok_json(&carma(
        &dir,
        &data,
        &["audio", "set", &audio_id, "--name", "Renamed"],
    ));
    assert_eq!(renamed["name"], "Renamed");
    assert_eq!(renamed["frames"], 100);

    let replaced = ok_json(&carma(
        &dir,
        &data,
        &[
            "audio",
            "set",
            &audio_id,
            "--file",
            second.to_str().unwrap(),
        ],
    ));
    assert_eq!(replaced["name"], "Renamed");
    assert_eq!(replaced["frames"], 240);
    assert_eq!(replaced["sample_rate"], 48_000);
    assert_eq!(replaced["channels"], 2);
    assert_eq!(
        std::fs::read(&audio_media).unwrap(),
        std::fs::read(&second).unwrap()
    );

    let audio_catalog = data.join("lib/audios/audios.json");
    let before_audio = std::fs::read(&audio_catalog).unwrap();
    let before_audio_media = std::fs::read(&audio_media).unwrap();
    let err = fail(&carma(
        &dir,
        &data,
        &[
            "audio",
            "set",
            &audio_id,
            "--file",
            corrupt.to_str().unwrap(),
        ],
    ));
    assert!(err.contains("corrupt.wav"), "{err}");
    assert_eq!(std::fs::read(&audio_catalog).unwrap(), before_audio);
    assert_eq!(std::fs::read(&audio_media).unwrap(), before_audio_media);
    let missing = fail(&carma(
        &dir,
        &data,
        &["audio", "set", "nope", "--name", "Nope"],
    ));
    assert!(missing.contains("unknown audio id nope"), "{missing}");

    let sound = ok_json(&carma(
        &dir,
        &data,
        &[
            "sound",
            "add",
            "Kick",
            first.to_str().unwrap(),
            "--gain",
            "1.5",
            "--note",
            "36",
        ],
    ));
    let sound_id = sound["id"].as_str().unwrap().to_string();
    let sound_media = data.join("lib/sounds").join(sound["path"].as_str().unwrap());

    let updated = ok_json(&carma(
        &dir,
        &data,
        &[
            "sound",
            "set",
            &sound_id,
            "--name",
            "Kick Drum",
            "--file",
            second.to_str().unwrap(),
        ],
    ));
    assert_eq!(updated["name"], "Kick Drum");
    assert_eq!(updated["gain"], 1.5);
    assert_eq!(updated["note"], 36);
    assert_eq!(
        std::fs::read(&sound_media).unwrap(),
        std::fs::read(&second).unwrap()
    );

    let sound_catalog = data.join("lib/sounds/sounds.json");
    let before_sound = std::fs::read(&sound_catalog).unwrap();
    let before_sound_media = std::fs::read(&sound_media).unwrap();
    let err = fail(&carma(
        &dir,
        &data,
        &[
            "sound",
            "set",
            &sound_id,
            "--file",
            corrupt.to_str().unwrap(),
        ],
    ));
    assert!(err.contains("corrupt.wav"), "{err}");
    assert_eq!(std::fs::read(&sound_catalog).unwrap(), before_sound);
    assert_eq!(std::fs::read(&sound_media).unwrap(), before_sound_media);
    let missing = fail(&carma(
        &dir,
        &data,
        &["sound", "set", "nope", "--name", "Nope"],
    ));
    assert!(missing.contains("unknown sound id nope"), "{missing}");

    std::fs::remove_dir_all(&dir).ok();
}
