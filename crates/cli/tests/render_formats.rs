//! Command-boundary scenarios for `carma render --format wav|ogg|mp3`: the
//! flag surface and its validation (unknown values name the flag), the
//! extension following the format on the mixdown and every stem, and a real
//! ogg render landing byte-identically on rerun. Every scenario runs `carma`
//! as a subprocess with `CARMA_CAPTURE=fake`, so no PipeWire device or daemon
//! is needed.

use std::path::PathBuf;
use std::process::Command;

fn scratch(label: &str) -> PathBuf {
    let dir =
        std::env::temp_dir().join(format!("carma_render_fmt_{}_{}", label, std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// Writes a 44-byte-header WAV at 48k/24-bit with `frames` per channel of
/// constant 24-bit amplitude `value`, interleaved stereo.
fn write_wav(path: &std::path::Path, frames: usize, value: f32) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let body_len = frames * 2 * 3;
    let mut bytes = Vec::with_capacity(44 + body_len);
    bytes.extend_from_slice(b"RIFF");
    bytes.extend_from_slice(&((36 + body_len) as u32).to_le_bytes());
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
    bytes.extend_from_slice(&(body_len as u32).to_le_bytes());
    let scaled = (value.clamp(-1.0, 1.0) * 8_388_607.0) as i32;
    for _ in 0..frames * 2 {
        bytes.extend_from_slice(&scaled.to_le_bytes()[..3]);
    }
    std::fs::write(path, bytes).unwrap();
}

/// A two-track project over one constant source: the mixdown named after the
/// project folder plus two stems (Kick, Snare). The config lives in a
/// `project/` subfolder, so the renderer names the mixdown `project.<ext>`.
fn write_project(dir: &std::path::Path) -> PathBuf {
    let project_dir = dir.join("project");
    std::fs::create_dir_all(&project_dir).unwrap();
    let src = project_dir.join("src.wav");
    write_wav(&src, 48_000, 0.25);
    let config = project_dir.join("project.json");
    std::fs::write(
        &config,
        r#"{
  "sample_rate": 48000,
  "ticks_per_second": 282240000,
  "ports": { "outputs": [ { "alias": "out-1" } ] },
  "sources": [ { "id": "src-1",  "path": "src.wav" } ],
  "tracks": [
    {
      "id": "trk-1",
      "name": "Kick",
      "channel": { "output": { "bus": "bus-master" } },
      "clips": [
        { "id": "clip-1", "position": { "audio": 0 }, "length": { "audio": 282240000 }, "content": { "type": "audio", "source": "src-1", "offset": 0 } }
      ]
    },
    {
      "id": "trk-2",
      "name": "Snare",
      "channel": { "output": { "bus": "bus-master" } },
      "clips": [
        { "id": "clip-2", "position": { "audio": 0 }, "length": { "audio": 282240000 }, "content": { "type": "audio", "source": "src-1", "offset": 0 } }
      ]
    }
  ],
  "buses": [ { "id": "bus-master", "name": "Master", "channel": { "output": { "port": "out-1" } } } ]
}"#,
    )
    .unwrap();
    config
}

fn carma(dir: &std::path::Path, args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_carma"))
        .args(args)
        .current_dir(dir)
        .env("XDG_RUNTIME_DIR", dir.join("runtime"))
        .env("CARMA_CAPTURE", "fake")
        .output()
        .expect("carma must run")
}

#[test]
fn render_format_flag_surface_and_validation() {
    ensure_catalog();
    let dir = scratch("flag");
    write_project(&dir);

    // The flag is documented in help.
    let out = carma(&dir, &["render", "--help"]);
    let help = String::from_utf8_lossy(&out.stdout);
    assert!(help.contains("--format"), "help must document --format");

    // Unknown values error naming the flag.
    for bad in ["aiff", "flac", "m4a"] {
        let out = carma(
            &dir,
            &["render", "-c", "project/project.json", "--format", bad],
        );
        assert!(!out.status.success(), "{bad} must be rejected");
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(
            err.contains("--format"),
            "{bad} must name the flag, got: {err}"
        );
        assert_eq!(out.status.code(), Some(2), "usage error exit code");
    }

    // A missing value for --format is a usage error too.
    let out = carma(&dir, &["render", "-c", "project/project.json", "--format"]);
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("--format"));
}

#[test]
fn render_ogg_applies_to_mixdown_and_stems_and_reruns_byte_identical() {
    ensure_catalog();
    let dir = scratch("ogg");
    write_project(&dir);

    let out = carma(
        &dir,
        &[
            "render",
            "-c",
            "project/project.json",
            "--format",
            "ogg",
            "--to",
            "48000",
        ],
    );
    assert!(
        out.status.success(),
        "render must succeed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    let render_dir = dir.join("project").join("render");
    let mixdown = render_dir.join("project.ogg");
    let kick = render_dir.join("kick.ogg");
    let snare = render_dir.join("snare.ogg");
    assert!(
        mixdown.exists(),
        "mixdown must be project.ogg (ext follows format); stdout:\n{stdout}"
    );
    assert!(kick.exists(), "kick stem missing; stdout:\n{stdout}");
    assert!(snare.exists(), "snare stem missing; stdout:\n{stdout}");
    assert!(
        std::fs::metadata(&mixdown).unwrap().len() > 0,
        "mixdown must not be empty"
    );
    assert!(
        stdout.contains("project.ogg"),
        "stdout must name the mixdown"
    );
    assert!(
        stdout.contains("kick.ogg"),
        "stdout must name the kick stem"
    );

    // Rerun is byte-identical per format.
    let before = std::fs::read(&mixdown).unwrap();
    let out2 = carma(
        &dir,
        &[
            "render",
            "-c",
            "project/project.json",
            "--format",
            "ogg",
            "--to",
            "48000",
        ],
    );
    assert!(out2.status.success());
    assert_eq!(
        std::fs::read(&mixdown).unwrap(),
        before,
        "ogg mixdown must rerun byte-identical"
    );
}

#[test]
fn render_defaults_to_wav_with_no_format_flag() {
    ensure_catalog();
    let dir = scratch("defaultwav");
    write_project(&dir);
    let out = carma(
        &dir,
        &["render", "-c", "project/project.json", "--to", "48000"],
    );
    assert!(
        out.status.success(),
        "render must succeed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let render_dir = dir.join("project").join("render");
    assert!(
        render_dir.join("project.wav").exists(),
        "default format must be wav"
    );
    assert!(render_dir.join("kick.wav").exists());
    assert!(render_dir.join("snare.wav").exists());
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
const LABEL: &str = "render_formats";

#[test]
fn render_succeeds_without_a_catalog_file() {
    let dir = scratch("nocatalog");
    write_project(&dir);
    let empty_data = dir.join("no-data");
    let out = Command::new(env!("CARGO_BIN_EXE_carma"))
        .args(["render", "-c", "project/project.json", "--to", "48000"])
        .current_dir(&dir)
        .env("XDG_RUNTIME_DIR", dir.join("runtime"))
        .env("CARMA_CAPTURE", "fake")
        .env("CARMA_DATA_DIR", &empty_data)
        .output()
        .expect("carma must run");
    assert!(
        out.status.success(),
        "offline render must not need a catalog: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(dir.join("project/render/project.wav").exists());
    assert!(
        !empty_data.join("devices/ports.json").exists(),
        "render must not create a catalog"
    );
    let _ = std::fs::remove_dir_all(&dir);
}
