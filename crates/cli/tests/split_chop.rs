//! Command-boundary scenarios for `carma audio split`, `carma project_audio`
//! (`split`/`list`/`show`/`remove`/`link`), legacy `carma bass list` and
//! `carma sound chop`: bar-grid slicing, naming, project-local sources,
//! standalone `_bar_x_to_y` files, cleanup on failure, and exact region chop
//! without touching source audio.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn scratch(label: &str) -> (PathBuf, PathBuf) {
    let dir = std::env::temp_dir().join(format!("carma_split_{}_{}", label, std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let data = dir.join("data");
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

/// Writes a canonical 48 kHz / 24-bit mono WAV whose sample values encode
/// their own interleaved sample index (modulo 1_000_000 so they stay in range).
fn write_pattern_wav(path: &Path, frames: usize) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let body = frames * 3;
    let mut bytes = Vec::with_capacity(44 + body);
    bytes.extend_from_slice(b"RIFF");
    bytes.extend_from_slice(&((36 + body) as u32).to_le_bytes());
    bytes.extend_from_slice(b"WAVE");
    bytes.extend_from_slice(b"fmt ");
    bytes.extend_from_slice(&16u32.to_le_bytes());
    bytes.extend_from_slice(&1u16.to_le_bytes());
    bytes.extend_from_slice(&1u16.to_le_bytes());
    bytes.extend_from_slice(&48_000u32.to_le_bytes());
    bytes.extend_from_slice(&(48_000u32 * 3).to_le_bytes());
    bytes.extend_from_slice(&3u16.to_le_bytes());
    bytes.extend_from_slice(&24u16.to_le_bytes());
    bytes.extend_from_slice(b"data");
    bytes.extend_from_slice(&(body as u32).to_le_bytes());
    for f in 0..frames {
        let v = (f % 1_000_000) as i32;
        bytes.extend_from_slice(&v.to_le_bytes()[..3]);
    }
    std::fs::write(path, bytes).unwrap();
}

struct WavFacts {
    channels: u16,
    rate: u32,
    bits: u16,
    frames: usize,
    samples: Vec<i32>,
}

fn read_wav(path: &Path) -> WavFacts {
    let bytes = std::fs::read(path).unwrap();
    assert!(bytes.len() >= 44 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WAVE");
    let channels = u16::from_le_bytes([bytes[22], bytes[23]]);
    let rate = u32::from_le_bytes([bytes[24], bytes[25], bytes[26], bytes[27]]);
    let bits = u16::from_le_bytes([bytes[34], bytes[35]]);
    let data_bytes = u32::from_le_bytes([bytes[40], bytes[41], bytes[42], bytes[43]]) as usize;
    assert_eq!(bits, 24);
    let bps = 3;
    let frames = data_bytes / (usize::from(channels) * bps);
    let mut samples = Vec::with_capacity(frames * usize::from(channels));
    for i in 0..frames * usize::from(channels) {
        let off = 44 + i * bps;
        let mut raw = i32::from(bytes[off])
            | (i32::from(bytes[off + 1]) << 8)
            | (i32::from(bytes[off + 2]) << 16);
        if raw & 0x80_0000 != 0 {
            raw -= 0x100_0000;
        }
        samples.push(raw);
    }
    WavFacts {
        channels,
        rate,
        bits,
        frames,
        samples,
    }
}

#[test]
fn standalone_split_writes_bar_files_with_bpm_and_refuses_overwrite() {
    let (dir, data) = scratch("standalone");
    let input = dir.join("take.wav");
    // 2.5 bars at 120 bpm, 4/4, 48 kHz: 96_000 frames per bar -> 240_000 frames.
    write_pattern_wav(&input, 240_000);
    let original = std::fs::read(&input).unwrap();

    let out = ok_json(&carma(
        &dir,
        &data,
        &["audio", "split", input.to_str().unwrap(), "--bar", "1"],
    ));
    let files = out["files"].as_array().expect("files array");
    assert_eq!(files.len(), 3);
    let names: Vec<String> = files
        .iter()
        .map(|p| {
            Path::new(p.as_str().unwrap())
                .file_name()
                .unwrap()
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    assert_eq!(
        names,
        vec![
            "take_bar_1_to_1.wav",
            "take_bar_2_to_2.wav",
            "take_bar_3_to_3.wav"
        ]
    );
    let f1 = read_wav(&dir.join("take_bar_1_to_1.wav"));
    let f2 = read_wav(&dir.join("take_bar_2_to_2.wav"));
    let f3 = read_wav(&dir.join("take_bar_3_to_3.wav"));
    assert_eq!(
        (f1.rate, f1.channels, f1.bits, f1.frames),
        (48_000, 1, 24, 96_000)
    );
    assert_eq!((f2.frames, f3.frames), (96_000, 48_000));
    assert_eq!(f1.samples[0], 0);
    assert_eq!(f2.samples[0], 96_000);
    assert_eq!(f3.samples[0], 192_000);
    assert_eq!(std::fs::read(&input).unwrap(), original, "input unchanged");

    // Multi-bar slices and --bpm grid: 60 bpm makes a 192_000-frame bar.
    let slow = dir.join("slow.wav");
    write_pattern_wav(&slow, 200_000);
    let out = ok_json(&carma(
        &dir,
        &data,
        &[
            "audio",
            "split",
            slow.to_str().unwrap(),
            "--bar",
            "2",
            "--bpm",
            "60",
        ],
    ));
    let files = out["files"].as_array().unwrap();
    assert_eq!(files.len(), 1);
    assert!(files[0].as_str().unwrap().ends_with("slow_bar_1_to_2.wav"));
    assert_eq!(read_wav(&dir.join("slow_bar_1_to_2.wav")).frames, 200_000);

    // Existing target is refused and no other slice is created.
    let clash = dir.join("clash.wav");
    write_pattern_wav(&clash, 100_000);
    let existing = dir.join("clash_bar_1_to_1.wav");
    std::fs::write(&existing, b"keep").unwrap();
    let err = fail(&carma(
        &dir,
        &data,
        &["audio", "split", clash.to_str().unwrap()],
    ));
    assert!(err.contains("exists") || err.contains("already"), "{err}");
    assert_eq!(std::fs::read(&existing).unwrap(), b"keep");
    assert!(!dir.join("clash_bar_2_to_2.wav").exists());

    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn project_split_writes_bass_takes_lists_them_and_handles_failures() {
    let (dir, data) = scratch("project");
    let project = dir.join("song");
    std::fs::create_dir_all(&project).unwrap();
    let project_json = project.join("project.json");
    std::fs::write(
        &project_json,
        r#"{"sample_rate":48000,"ticks_per_second":282240000,"tempo":[{"at":{"beats":0},"bpm":120.0}],"meter":[{"at":{"beats":0},"numerator":4}],"sources":[],"tracks":[],"buses":[{"id":"bus-master","name":"Master","channel":{"output":{"port":"out"}}}]}"#,
    )
    .unwrap();
    let input = project.join("media/take.wav");
    // 3.5 bars at 120 bpm 4/4: 96_000 frames/bar -> 336_000 frames.
    write_pattern_wav(&input, 336_000);
    let original = std::fs::read(&input).unwrap();

    let out = ok_json(&carma(
        &project,
        &data,
        &["audio", "split", "media/take.wav", "--bar", "1"],
    ));
    let sources = out["sources"].as_array().expect("sources array");
    assert_eq!(sources.len(), 4);
    let date = sources[0]["recording"]
        .as_str()
        .unwrap()
        .split("_take_")
        .next()
        .unwrap()
        .to_string();
    assert_eq!(date.len(), 10, "UTC YYYY-MM-DD date: {date}");
    for (i, src) in sources.iter().enumerate() {
        let bar = i + 1;
        let name = format!("{date}_take_1_bar_{bar}_to_{bar}");
        assert_eq!(src["id"], name.as_str());
        assert_eq!(src["name"], name.as_str());
        assert_eq!(src["recording"], format!("{date}_take_1").as_str());
        assert_eq!(src["kind"], "bass_take");
        assert_eq!(src["bar_start"], bar as u64);
        assert_eq!(src["bar_end"], bar as u64);
        assert_eq!(src["path"], format!("media/bass/{name}.wav").as_str());
        assert_eq!(src["frames"], if bar == 4 { 48_000u64 } else { 96_000u64 });
        assert!(project
            .join("media/bass")
            .join(format!("{name}.wav"))
            .exists());
    }
    let first = read_wav(
        &project
            .join("media/bass")
            .join(format!("{date}_take_1_bar_1_to_1.wav")),
    );
    assert_eq!(first.samples[0], 0);
    assert_eq!(std::fs::read(&input).unwrap(), original, "input unchanged");

    // A second split picks the next date index; bass list keeps document order.
    let out = ok_json(&carma(
        &project,
        &data,
        &["audio", "split", "media/take.wav", "--bar", "2"],
    ));
    let second = out["sources"].as_array().unwrap();
    assert_eq!(second.len(), 2);
    assert_eq!(
        second[0]["name"],
        format!("{date}_take_2_bar_1_to_2").as_str()
    );
    assert_eq!(
        second[1]["name"],
        format!("{date}_take_2_bar_3_to_4").as_str()
    );
    assert_eq!(second[1]["bar_start"], 3);
    assert_eq!(second[1]["bar_end"], 4);
    assert_eq!(second[1]["frames"], 144_000);

    let listed = ok_json(&carma(&project, &data, &["bass", "list"]));
    let list = listed["sources"].as_array().unwrap();
    assert_eq!(list.len(), 6);
    assert_eq!(list[0]["name"], sources[0]["name"]);
    assert_eq!(list[5]["name"], second[1]["name"]);

    let project_listed = ok_json(&carma(&project, &data, &["project_audio", "list"]));
    assert_eq!(project_listed["sources"].as_array().unwrap().len(), 6);

    // Global audio id input from an unrelated cwd with -c; source untouched.
    let raw = dir.join("raw.wav");
    write_pattern_wav(&raw, 100_000);
    let added = ok_json(&carma(
        &dir,
        &data,
        &["audio", "add", "Raw Loop", raw.to_str().unwrap()],
    ));
    let raw_lib = data.join("lib/audios/raw.wav");
    let raw_before = std::fs::read(&raw_lib).unwrap();
    let global_split = ok_json(&carma(
        &dir,
        &data,
        &[
            "audio",
            "split",
            added["id"].as_str().unwrap(),
            "-c",
            project_json.to_str().unwrap(),
        ],
    ));
    assert_eq!(global_split["sources"].as_array().unwrap().len(), 2);
    assert_eq!(
        global_split["sources"][0]["name"],
        format!("{date}_take_3_bar_1_to_1").as_str()
    );
    assert_eq!(std::fs::read(&raw_lib).unwrap(), raw_before);

    // --bpm is a standalone-only option.
    let bad = carma(
        &project,
        &data,
        &["audio", "split", "media/take.wav", "--bpm", "90"],
    );
    assert_eq!(bad.status.code(), Some(2));

    // Unknown input and a blocked media/bass path leave the document and
    // media untouched.
    let before_doc = std::fs::read(&project_json).unwrap();
    let err = fail(&carma(&project, &data, &["audio", "split", "missing.wav"]));
    assert!(
        err.contains("missing.wav") || err.contains("cannot open"),
        "{err}"
    );
    let blocked = dir.join("blocked");
    std::fs::create_dir_all(&blocked).unwrap();
    let blocked_doc = blocked.join("project.json");
    std::fs::copy(&project_json, &blocked_doc).unwrap();
    write_pattern_wav(&blocked.join("take.wav"), 100_000);
    std::fs::write(blocked.join("media"), b"not a directory").unwrap();
    let before_blocked = std::fs::read(&blocked_doc).unwrap();
    let err = fail(&carma(&blocked, &data, &["audio", "split", "take.wav"]));
    assert!(err.contains("media") || err.contains("create"), "{err}");
    assert_eq!(std::fs::read(&blocked_doc).unwrap(), before_blocked);
    assert_eq!(std::fs::read(&project_json).unwrap(), before_doc);

    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn project_audio_lists_shows_links_removes_and_splits() {
    let (dir, data) = scratch("project_audio");
    let project = dir.join("song");
    std::fs::create_dir_all(&project).unwrap();
    let project_json = project.join("project.json");
    std::fs::write(
        &project_json,
        r#"{"sample_rate":48000,"ticks_per_second":282240000,"tempo":[{"at":{"beats":0},"bpm":120.0}],"meter":[{"at":{"beats":0},"numerator":4}],"sources":[],"tracks":[],"buses":[{"id":"bus-master","name":"Master","channel":{"output":{"port":"out"}}}]}"#,
    )
    .unwrap();
    write_pattern_wav(&project.join("media/take.wav"), 192_000);

    let split = ok_json(&carma(
        &project,
        &data,
        &["project_audio", "split", "media/take.wav", "--bar", "1"],
    ));
    let sources = split["sources"].as_array().unwrap();
    assert_eq!(sources.len(), 2);
    let first_id = sources[0]["id"].as_str().unwrap().to_string();
    let first_path = project.join(sources[0]["path"].as_str().unwrap());
    assert!(first_path.is_file());

    let listed = ok_json(&carma(&project, &data, &["project_audio", "list"]));
    assert_eq!(listed["sources"].as_array().unwrap().len(), 2);

    let shown = ok_json(&carma(
        &project,
        &data,
        &["project_audio", "show", &first_id],
    ));
    assert_eq!(shown["id"], first_id.as_str());
    assert_eq!(shown["kind"], "bass_take");

    // Link a global library audio; it is a project reference, not a local file.
    let raw = dir.join("raw.wav");
    write_pattern_wav(&raw, 1_000);
    let added = ok_json(&carma(
        &dir,
        &data,
        &["audio", "add", "Raw Loop", raw.to_str().unwrap()],
    ));
    let audio_id = added["id"].as_str().unwrap();
    let linked = ok_json(&carma(
        &project,
        &data,
        &["project_audio", "link", audio_id],
    ));
    assert_eq!(linked["audio"], audio_id);
    let link_id = linked["id"].as_str().unwrap().to_string();
    let linked_show = ok_json(&carma(
        &project,
        &data,
        &["project_audio", "show", &link_id],
    ));
    assert_eq!(linked_show["audio"], audio_id);

    // Removing a local source deletes its owned WAV; removing a library link
    // leaves the global audio catalog entry and file intact.
    let removed = ok_json(&carma(
        &project,
        &data,
        &["project_audio", "remove", &first_id],
    ));
    assert_eq!(removed["removed"], first_id.as_str());
    assert!(!first_path.exists());
    let removed_link = ok_json(&carma(
        &project,
        &data,
        &["project_audio", "remove", &link_id],
    ));
    assert_eq!(removed_link["removed"], link_id.as_str());
    let kept = ok_json(&carma(&dir, &data, &["audio", "show", audio_id]));
    assert_eq!(kept["id"], audio_id);
    let after = ok_json(&carma(&project, &data, &["project_audio", "list"]));
    assert_eq!(after["sources"].as_array().unwrap().len(), 1);

    let missing = fail(&carma(&project, &data, &["project_audio", "show", "nope"]));
    assert!(missing.contains("nope"), "{missing}");
    let missing_remove = fail(&carma(
        &project,
        &data,
        &["project_audio", "remove", "nope"],
    ));
    assert!(missing_remove.contains("nope"), "{missing_remove}");

    let bpm = carma(
        &project,
        &data,
        &["project_audio", "split", "media/take.wav", "--bpm", "90"],
    );
    assert_eq!(bpm.status.code(), Some(2));

    let no_project = dir.join("noproject");
    std::fs::create_dir_all(&no_project).unwrap();
    let err = fail(&carma(
        &no_project,
        &data,
        &["project_audio", "split", raw.to_str().unwrap()],
    ));
    assert!(!err.is_empty());

    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn sound_chop_writes_exact_region_and_leaves_source_authentic() {
    let (dir, data) = scratch("chop");
    let source = dir.join("loop.wav");
    write_pattern_wav(&source, 200);
    let added = ok_json(&carma(
        &dir,
        &data,
        &["audio", "add", "Loop", source.to_str().unwrap()],
    ));
    let audio_id = added["id"].as_str().unwrap();
    let source_lib = data.join("lib/audios/loop.wav");
    let source_before = std::fs::read(&source_lib).unwrap();
    let audios_catalog = data.join("lib/audios/audios.json");
    let audios_before = std::fs::read(&audios_catalog).unwrap();

    let chop = ok_json(&carma(
        &dir,
        &data,
        &[
            "sound",
            "chop",
            audio_id,
            "Kick Chop",
            "--start",
            "50",
            "--end",
            "120",
        ],
    ));
    assert_eq!(chop["id"], "kick_chop");
    assert_eq!(chop["name"], "Kick Chop");
    assert_eq!(chop["path"], "kick_chop.wav");
    assert_eq!(chop["gain"], 1.0);
    assert!(chop.get("note").is_none());
    let chopped = read_wav(&data.join("lib/sounds/kick_chop.wav"));
    assert_eq!(
        (chopped.rate, chopped.channels, chopped.bits, chopped.frames),
        (48_000, 1, 24, 70)
    );
    assert_eq!(chopped.samples[0], 50);
    assert_eq!(chopped.samples[69], 119);
    assert_eq!(std::fs::read(&source_lib).unwrap(), source_before);
    assert_eq!(std::fs::read(&audios_catalog).unwrap(), audios_before);

    // Explicit id and basename dedup on a second chop of the same name.
    let second = ok_json(&carma(
        &dir,
        &data,
        &[
            "sound",
            "chop",
            audio_id,
            "Kick Chop",
            "--start",
            "0",
            "--end",
            "10",
            "--id",
            "k2",
        ],
    ));
    assert_eq!(second["id"], "k2");
    assert_eq!(second["path"], "kick_chop-1.wav");
    assert_eq!(
        read_wav(&data.join("lib/sounds/kick_chop-1.wav")).frames,
        10
    );

    // Invalid source/region fails naming it and leaves catalogs/media alone.
    let sounds_dir = data.join("lib/sounds");
    let files_before: Vec<_> = std::fs::read_dir(&sounds_dir)
        .unwrap()
        .filter_map(Result::ok)
        .map(|e| e.file_name())
        .collect();
    let sounds_catalog = sounds_dir.join("sounds.json");
    let sounds_before = std::fs::read(&sounds_catalog).unwrap();
    for (args, needle) in [
        (
            vec![
                "sound", "chop", "nope", "Bad", "--start", "0", "--end", "10",
            ],
            "nope",
        ),
        (
            vec![
                "sound", "chop", audio_id, "Bad", "--start", "10", "--end", "10",
            ],
            "region",
        ),
        (
            vec![
                "sound", "chop", audio_id, "Bad", "--start", "0", "--end", "201",
            ],
            "region",
        ),
    ] {
        let err = fail(&carma(&dir, &data, &args));
        assert!(err.contains(needle), "{args:?}: {err}");
        assert_eq!(std::fs::read(&sounds_catalog).unwrap(), sounds_before);
        let files_after: Vec<_> = std::fs::read_dir(&sounds_dir)
            .unwrap()
            .filter_map(Result::ok)
            .map(|e| e.file_name())
            .collect();
        assert_eq!(files_after.len(), files_before.len());
    }

    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn help_and_completions_document_split_bass_list_and_chop() {
    let (dir, data) = scratch("help");
    for (args, needles) in [
        (vec!["audio", "--help"], vec!["split", "--bar", "--bpm"]),
        (
            vec!["audio", "split", "--help"],
            vec!["--bar", "--bpm", "-c"],
        ),
        (vec!["bass", "--help"], vec!["list", "-c"]),
        (vec!["bass", "list", "--help"], vec!["-c"]),
        (
            vec!["project_audio", "--help"],
            vec!["list", "show", "remove", "link", "split"],
        ),
        (vec!["project_audio", "list", "--help"], vec!["-c"]),
        (
            vec!["project_audio", "split", "--help"],
            vec!["--bar", "-c"],
        ),
        (vec!["project_audio", "show", "--help"], vec!["<id>"]),
        (vec!["project_audio", "remove", "--help"], vec!["<id>"]),
        (vec!["project_audio", "link", "--help"], vec!["<audio-id>"]),
        (vec!["sound", "--help"], vec!["chop"]),
        (
            vec!["sound", "chop", "--help"],
            vec!["--start", "--end", "--id"],
        ),
    ] {
        let out = carma(&dir, &data, &args);
        assert!(out.status.success(), "{args:?} help failed");
        let text = String::from_utf8_lossy(&out.stdout);
        for needle in needles {
            assert!(text.contains(needle), "{args:?} help needs {needle}");
        }
    }
    for shell in ["zsh", "bash", "fish"] {
        let out = carma(&dir, &data, &["completions", shell]);
        assert!(out.status.success());
        let text = String::from_utf8_lossy(&out.stdout);
        for needle in ["bass", "project_audio", "link", "chop", "split"] {
            assert!(text.contains(needle), "{shell} completions need {needle}");
        }
        if shell == "fish" {
            assert!(text.contains("-l bar"), "fish completions need bar option");
            assert!(text.contains("-l bpm"), "fish completions need bpm option");
        } else {
            for needle in ["--bar", "--bpm"] {
                assert!(text.contains(needle), "{shell} completions need {needle}");
            }
        }
    }
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn project_split_uses_tempo_and_meter_maps() {
    let (dir, data) = scratch("maps");
    let project = dir.join("mapped");
    std::fs::create_dir_all(&project).unwrap();
    std::fs::write(
        project.join("project.json"),
        r#"{"sample_rate":48000,"ticks_per_second":282240000,"tempo":[{"at":{"beats":0},"bpm":120.0}],"meter":[{"at":{"beats":0},"numerator":4},{"at":{"beats":4},"numerator":3}],"sources":[]}"#,
    )
    .unwrap();
    // Bar 1: beats 0..3 = 4 beats (96_000 frames). Meter change at beat 4 to
    // 3 beats: bar 2 = 72_000 frames, bar 3 starts at 168_000; 169_000 total
    // leaves a 1_000-frame partial bar 3.
    write_pattern_wav(&project.join("take.wav"), 169_000);
    let out = ok_json(&carma(
        &project,
        &data,
        &["audio", "split", "take.wav", "--bar", "1"],
    ));
    let sources = out["sources"].as_array().unwrap();
    assert_eq!(sources.len(), 3);
    assert_eq!(sources[0]["bar_start"], 1);
    assert_eq!(sources[0]["bar_end"], 1);
    assert_eq!(sources[0]["frames"], 96_000);
    assert_eq!(sources[1]["bar_start"], 2);
    assert_eq!(sources[1]["frames"], 72_000);
    assert_eq!(sources[2]["bar_start"], 3);
    assert_eq!(sources[2]["frames"], 1_000);
    std::fs::remove_dir_all(&dir).ok();
}
