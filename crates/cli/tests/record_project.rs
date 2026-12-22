//! Command-boundary scenarios for `carma record` inside a project: capture
//! from `ports.inputs` (`-p <id>` or the first input), output to `media/`,
//! metronome click routed to a resolved output port with a pure-input WAV, and
//! fail-fast port validation. Every scenario runs `carma` as a subprocess with
//! `CARMA_CAPTURE=fake`, so no PipeWire device or daemon is needed.

use std::path::PathBuf;
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

fn scratch(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("carma_rec_{}_{}", label, std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn carma(dir: &std::path::Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_carma"))
        .env("CARMA_CAPTURE", "fake")
        .args(args)
        .current_dir(dir)
        .output()
        .expect("carma must run")
}

/// Runs `carma record`, waits `wait_ms`, sends SIGINT, and returns the outcome.
fn record_then_sigint(
    dir: &std::path::Path,
    args: &[&str],
    wait_ms: u64,
) -> (Output, std::time::Duration) {
    let started = Instant::now();
    let child = Command::new(env!("CARGO_BIN_EXE_carma"))
        .env("CARMA_CAPTURE", "fake")
        .args(args)
        .current_dir(dir)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("carma binary must start");
    std::thread::sleep(Duration::from_millis(wait_ms));
    let kill = Command::new("kill")
        .args(["-INT", &child.id().to_string()])
        .status()
        .expect("kill must run");
    assert!(kill.success(), "SIGINT must be deliverable");
    let out = child.wait_with_output().expect("carma must exit");
    (out, started.elapsed())
}

fn media_wavs(dir: &std::path::Path) -> Vec<PathBuf> {
    let dir = dir.join("media");
    if !dir.exists() {
        return Vec::new();
    }
    std::fs::read_dir(&dir)
        .unwrap()
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p.extension().and_then(|e| e.to_str()) == Some("wav"))
        .collect()
}

/// Decodes the 24-bit PCM body of a WAV as interleaved stereo f32.
fn wav_samples(path: &PathBuf) -> Vec<f32> {
    let bytes = std::fs::read(path).unwrap();
    let mut out = Vec::with_capacity(bytes.len() / 3);
    for chunk in bytes[44..].as_chunks::<3>().0 {
        let mut raw =
            i32::from(chunk[0]) | (i32::from(chunk[1]) << 8) | (i32::from(chunk[2]) << 16);
        if raw & 0x800000 != 0 {
            raw -= 0x1000000;
        }
        out.push(raw as f32 / 8_388_607.0);
    }
    out
}

/// Splits interleaved stereo samples into (left, right) channel vectors.
fn channels(path: &PathBuf) -> (Vec<f32>, Vec<f32>) {
    let s = wav_samples(path);
    let mut l = Vec::with_capacity(s.len() / 2);
    let mut r = Vec::with_capacity(s.len() / 2);
    for c in s.chunks(2) {
        l.push(c[0]);
        r.push(c[1]);
    }
    (l, r)
}

/// A project with two inputs (first mono, second stereo) and no metronome.
fn project_two_inputs(dir: &std::path::Path) {
    std::fs::write(
        dir.join("project.json"),
        r#"{
  "ports": {
    "inputs": [
      { "alias": "in-mono" },
      { "alias": "in-stereo" }
    ],
    "outputs": []
  }
}"#,
    )
    .unwrap();
}

/// A project with the metronome enabled (fake-routable to "Fake Headphones"),
/// a fast tempo so per-beat dots appear within a short take.
fn project_metronome(dir: &std::path::Path, output_port_id: &str) {
    std::fs::write(
        dir.join("project.json"),
        format!(
            r#"{{
  "ports": {{
    "inputs": [
      {{ "alias": "in-stereo" }}
    ],
    "outputs": [
      {{ "alias": "out-main" }}
    ]
  }},
  "metronome": {{
    "enabled": true,
    "count_off_bars": 0,
    "first_beat": {{"frequency_hz": 880, "gain": 0.8}},
    "other_beats": {{"frequency_hz": 440, "gain": 0.6}},
    "output": {{"port": "{output_port_id}"}}
  }},
  "tempo": [{{"at": {{"beats": 0}}, "bpm": 480.0}}],
  "meter": [{{"at": {{"beats": 0}}, "numerator": 4, "denominator": 4}}]
}}"#
        ),
    )
    .unwrap();
}

#[test]
fn record_without_project_errors() {
    ensure_catalog();
    let dir = scratch("noproj");
    let out = carma(&dir, &["record"]);
    assert!(!out.status.success(), "record outside a project must fail");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("not a project"),
        "must report the missing project, got: {stderr}"
    );
    assert!(media_wavs(&dir).is_empty(), "no take may be written");
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn record_omits_p_so_uses_first_input_into_media() {
    ensure_catalog();
    let dir = scratch("first");
    project_two_inputs(&dir);
    // No `-p`: the first input (mono) is selected, and the take lands in media/.
    let (out, _) = record_then_sigint(&dir, &["record"], 400);
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success(), "record must exit 0\n{stdout}");
    assert!(
        stdout.contains("wrote"),
        "must report the take, got: {stdout}"
    );

    let wavs = media_wavs(&dir);
    assert_eq!(wavs.len(), 1, "one take in media/, got: {wavs:?}");
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn record_p_selects_the_named_port() {
    ensure_catalog();
    // Default picks the first (mono) input: L signal, R silent.
    let dir_default = scratch("pdflt");
    project_two_inputs(&dir_default);
    let (out, _) = record_then_sigint(&dir_default, &["record"], 400);
    assert!(out.status.success(), "default record must exit 0");
    let (l, r) = channels(&media_wavs(&dir_default)[0]);
    assert!(
        l.iter().any(|x| x.abs() > 1e-3),
        "mono default input must put signal on L"
    );
    assert!(
        r.iter().all(|x| x.abs() < 1e-5),
        "mono default input must keep R silent"
    );

    // `-p <stereo id>` selects the second input: signal on both channels.
    let dir_sel = scratch("psel");
    project_two_inputs(&dir_sel);
    let (out, _) = record_then_sigint(&dir_sel, &["record", "-p", "in-stereo"], 400);
    assert!(out.status.success(), "-p record must exit 0");
    let (l, r) = channels(&media_wavs(&dir_sel)[0]);
    assert!(
        l.iter().any(|x| x.abs() > 1e-3) && r.iter().any(|x| x.abs() > 1e-3),
        "-p must capture the stereo port on both channels"
    );

    std::fs::remove_dir_all(&dir_default).ok();
    std::fs::remove_dir_all(&dir_sel).ok();
}

#[test]
fn unknown_p_id_fails_fast() {
    ensure_catalog();
    let dir = scratch("badp");
    project_metronome(&dir, "out-main");
    let out = carma(&dir, &["record", "-p", "no-such-port"]);
    assert!(!out.status.success(), "an unknown -p id must fail fast");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("unknown input alias \"no-such-port\"")
            && stderr.contains("fake-input-1")
            && stderr.contains("fake-input-2"),
        "must name the bad alias and live hardware inputs, got: {stderr}"
    );
    assert!(media_wavs(&dir).is_empty(), "no take may be written");
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn metronome_enabled_prints_dots_with_downbeat_and_wav_has_only_input() {
    ensure_catalog();
    let dir = scratch("met");
    project_metronome(&dir, "out-main");
    let (out, _) = record_then_sigint(&dir, &["record", "-p", "in-stereo"], 600);
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success(),
        "metronome record must exit 0\n{stdout}"
    );
    assert!(
        stdout.contains('.') && stdout.contains('|'),
        "per-beat output must carry both other-beat dots and a downbeat, got: {stdout}"
    );

    // The take WAV holds only the captured 1 kHz input sine: the click goes to
    // the output sink and must never leak into the recording.
    let wavs = media_wavs(&dir);
    assert_eq!(wavs.len(), 1, "one take, got: {wavs:?}");
    let s = wav_samples(&wavs[0]);
    for (f, samp) in s.iter().enumerate() {
        let frame = (f / 2) as f64;
        let expected = (2.0 * std::f64::consts::PI * 1000.0 * frame / 48_000.0).sin() as f32;
        assert!(
            (samp - expected).abs() < 1e-3,
            "frame {f} deviates from pure input (click leaked?)"
        );
    }

    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn unresolved_metronome_output_port_aborts_before_recording() {
    ensure_catalog();
    let dir = scratch("badout");
    project_metronome(&dir, "ghost-out");
    let started = Instant::now();
    let out = carma(&dir, &["record"]);
    assert!(
        !out.status.success(),
        "an unresolved metronome output must fail fast"
    );
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("metronome output port"),
        "must name the unresolved route, got: {stderr}"
    );
    // Fails at start, before any capture; the process must not run long.
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "must abort at record start, not capture first"
    );
    assert!(media_wavs(&dir).is_empty(), "no take may be written");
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
const LABEL: &str = "record_project";
