//! Command-boundary scenarios for `carma wav apply`: standalone deterministic
//! waveform operations over frame regions, named result refs, output format,
//! indexed validation errors, in-place refusal, atomic overwrite and cleanup.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn scratch(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("carma_wav_apply_{label}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn carma(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_carma"))
        .args(args)
        .current_dir(dir)
        .env("CARMA_DATA_DIR", dir.join("data"))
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

fn wav_header(format: u16, bits: u16, channels: u16, rate: u32, body_len: usize) -> Vec<u8> {
    let block_align = channels * bits / 8;
    let mut bytes = Vec::with_capacity(44 + body_len);
    bytes.extend_from_slice(b"RIFF");
    bytes.extend_from_slice(&((36 + body_len) as u32).to_le_bytes());
    bytes.extend_from_slice(b"WAVE");
    bytes.extend_from_slice(b"fmt ");
    bytes.extend_from_slice(&16u32.to_le_bytes());
    bytes.extend_from_slice(&format.to_le_bytes());
    bytes.extend_from_slice(&channels.to_le_bytes());
    bytes.extend_from_slice(&rate.to_le_bytes());
    bytes.extend_from_slice(&(rate * u32::from(block_align)).to_le_bytes());
    bytes.extend_from_slice(&block_align.to_le_bytes());
    bytes.extend_from_slice(&bits.to_le_bytes());
    bytes.extend_from_slice(b"data");
    bytes.extend_from_slice(&(body_len as u32).to_le_bytes());
    bytes
}

fn write_wav_24(path: &Path, channels: u16, rate: u32, samples: &[i32]) {
    let mut bytes = wav_header(1, 24, channels, rate, samples.len() * 3);
    for &sample in samples {
        bytes.extend_from_slice(&sample.to_le_bytes()[..3]);
    }
    std::fs::write(path, bytes).unwrap();
}

fn write_wav_16(path: &Path, channels: u16, rate: u32, samples: &[i16]) {
    let mut bytes = wav_header(1, 16, channels, rate, samples.len() * 2);
    for &sample in samples {
        bytes.extend_from_slice(&sample.to_le_bytes());
    }
    std::fs::write(path, bytes).unwrap();
}

#[derive(Debug)]
struct WavFacts {
    format: u16,
    bits: u16,
    channels: u16,
    rate: u32,
    frames: usize,
    samples: Vec<i32>,
}

fn read_wav(path: &Path) -> WavFacts {
    let bytes = std::fs::read(path).unwrap();
    assert!(bytes.len() >= 44 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WAVE");
    let format = u16::from_le_bytes([bytes[20], bytes[21]]);
    let channels = u16::from_le_bytes([bytes[22], bytes[23]]);
    let rate = u32::from_le_bytes([bytes[24], bytes[25], bytes[26], bytes[27]]);
    let bits = u16::from_le_bytes([bytes[34], bytes[35]]);
    let data_bytes = u32::from_le_bytes([bytes[40], bytes[41], bytes[42], bytes[43]]) as usize;
    let spb = usize::from(bits / 8);
    let frames = data_bytes / (usize::from(channels) * spb);
    let mut samples = Vec::with_capacity(frames * usize::from(channels));
    for i in 0..frames * usize::from(channels) {
        let off = 44 + i * spb;
        let raw = match (format, bits) {
            (1, 16) => i32::from(i16::from_le_bytes([bytes[off], bytes[off + 1]])),
            (1, 24) => {
                let mut raw = i32::from(bytes[off])
                    | (i32::from(bytes[off + 1]) << 8)
                    | (i32::from(bytes[off + 2]) << 16);
                if raw & 0x80_0000 != 0 {
                    raw -= 0x100_0000;
                }
                raw
            }
            _ => panic!("unexpected output coding {format}/{bits}"),
        };
        samples.push(raw);
    }
    WavFacts {
        format,
        bits,
        channels,
        rate,
        frames,
        samples,
    }
}

fn decode24(raw: i32) -> f32 {
    raw as f32 / 8_388_608.0
}

fn encode24(sample: f32) -> i32 {
    (f64::from(sample.clamp(-1.0, 1.0)) * 8_388_607.0) as i32
}

fn temp_leftovers(dir: &Path) -> Vec<String> {
    std::fs::read_dir(dir)
        .unwrap()
        .filter_map(Result::ok)
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|name| name.contains(".tmp."))
        .collect()
}

#[test]
fn applies_core_ops_named_refs_and_reruns_byte_identical() {
    let dir = scratch("core");
    let frames = 600usize;
    let mut input = Vec::with_capacity(frames * 2);
    for f in 0..frames {
        input.push(f as i32 * 1_000 - 300_000);
        input.push(100_000 - f as i32 * 500);
    }
    write_wav_24(&dir.join("in.wav"), 2, 48_000, &input);
    let src_before = std::fs::read(dir.join("in.wav")).unwrap();
    std::fs::write(
        dir.join("ops.json"),
        r#"{"ops":[
  {"op":"trim","region":{"start":100,"end":500},"params":{},"name":"body"},
  {"op":"reverse","region":{"ref":"body"},"params":{},"name":"reversed"},
  {"op":"gain","region":{"ref":"reversed"},"params":{"gain":0.5}}
]}"#,
    )
    .unwrap();

    let out = ok_json(&carma(
        &dir,
        &["wav", "apply", "in.wav", "out.wav", "ops.json"],
    ));
    assert_eq!(out["dst"], "out.wav");
    assert_eq!(out["frames"], 400);
    assert_eq!(out["sample_rate"], 48_000);
    assert_eq!(out["channels"], 2);

    let facts = read_wav(&dir.join("out.wav"));
    assert_eq!(
        (
            facts.format,
            facts.bits,
            facts.channels,
            facts.rate,
            facts.frames
        ),
        (1, 24, 2, 48_000, 400)
    );
    for j in 0..400usize {
        let source_frame = 499 - j;
        for c in 0..2usize {
            let raw = input[source_frame * 2 + c];
            let expected = encode24(decode24(raw) * 0.5);
            assert_eq!(
                facts.samples[j * 2 + c],
                expected,
                "output frame {j} channel {c}"
            );
        }
    }
    assert_eq!(
        std::fs::read(dir.join("in.wav")).unwrap(),
        src_before,
        "source unchanged"
    );

    let first_bytes = std::fs::read(dir.join("out.wav")).unwrap();
    let again = ok_json(&carma(
        &dir,
        &["wav", "apply", "in.wav", "out.wav", "ops.json"],
    ));
    assert_eq!(again, out);
    assert_eq!(
        std::fs::read(dir.join("out.wav")).unwrap(),
        first_bytes,
        "rerun must be byte-identical"
    );
    assert!(temp_leftovers(&dir).is_empty());
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn chains_two_apply_runs_and_preserves_source_rate_on_16_bit_input() {
    let dir = scratch("chain");
    let input: Vec<i16> = (0..12).map(|i| (i as i16 - 6) * 1_000).collect();
    write_wav_16(&dir.join("in.wav"), 1, 44_100, &input);
    std::fs::write(
        dir.join("gain.json"),
        r#"{"ops":[{"op":"gain","region":{"start":0,"end":12},"params":{"gain":0.5}}]}"#,
    )
    .unwrap();
    std::fs::write(
        dir.join("reverse.json"),
        r#"{"ops":[{"op":"reverse","region":{"start":0,"end":12},"params":{}}]}"#,
    )
    .unwrap();

    let first = ok_json(&carma(
        &dir,
        &["wav", "apply", "in.wav", "half.wav", "gain.json"],
    ));
    assert_eq!(first["frames"], 12);
    assert_eq!(first["sample_rate"], 44_100);
    assert_eq!(first["channels"], 1);
    let second = ok_json(&carma(
        &dir,
        &["wav", "apply", "half.wav", "out.wav", "reverse.json"],
    ));
    assert_eq!(second["frames"], 12);

    let facts = read_wav(&dir.join("out.wav"));
    assert_eq!(
        (facts.bits, facts.channels, facts.rate, facts.frames),
        (24, 1, 44_100, 12)
    );
    let half = read_wav(&dir.join("half.wav"));
    for j in 0..12usize {
        let source = f32::from(input[j]) / 32_768.0;
        assert_eq!(half.samples[j], encode24(source * 0.5), "half frame {j}");
    }
    for j in 0..12usize {
        let half_raw = encode24(f32::from(input[11 - j]) / 32_768.0 * 0.5);
        assert_eq!(facts.samples[j], encode24(decode24(half_raw)), "frame {j}");
    }
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn normalize_and_fade_apply_linearly_inside_the_region_only() {
    let dir = scratch("shape");
    let frames = 100usize;
    let mut input = vec![0i32; frames];
    // Distinct reversable frames 10..14.
    input[10] = 100_000;
    input[11] = 200_000;
    input[12] = 300_000;
    input[13] = 400_000;
    // Fade-in region 0..4.
    input[0] = 500_000;
    input[1] = 500_000;
    input[2] = 500_000;
    input[3] = 500_000;
    // Normalize region 40..80: max absolute is 0.25 at frame 50.
    input[50] = 2_097_152;
    input[60] = -1_048_576;
    // Silent normalize region 80..90 stays silent.
    write_wav_24(&dir.join("in.wav"), 1, 48_000, &input);
    std::fs::write(
        dir.join("ops.json"),
        r#"{"ops":[
  {"op":"fade","region":{"start":0,"end":4},"params":{"direction":"in"}},
  {"op":"reverse","region":{"start":10,"end":14},"params":{}},
  {"op":"normalize","region":{"start":40,"end":80},"params":{"peak":0.5}},
  {"op":"normalize","region":{"start":80,"end":90},"params":{}}
]}"#,
    )
    .unwrap();

    let summary = ok_json(&carma(
        &dir,
        &["wav", "apply", "in.wav", "out.wav", "ops.json"],
    ));
    assert_eq!(summary["frames"], 100);
    let facts = read_wav(&dir.join("out.wav"));

    // Fade in: 0 -> 1 across the 4 frames, outside the region unchanged.
    for (i, factor) in [0.0f32, 1.0 / 3.0, 2.0 / 3.0, 1.0].into_iter().enumerate() {
        assert_eq!(
            facts.samples[i],
            encode24(decode24(input[i]) * factor),
            "fade frame {i}"
        );
    }
    assert_eq!(facts.samples[4], encode24(decode24(input[4])));

    // Reverse 10..14.
    for i in 0..4usize {
        assert_eq!(
            facts.samples[10 + i],
            encode24(decode24(input[13 - i])),
            "reverse frame {}",
            10 + i
        );
    }

    // Normalize 40..80 to peak 0.5 linear; max 0.25 scales by 2.
    for i in 40..80usize {
        let expected = if i == 50 || i == 60 {
            encode24(decode24(input[i]) * 2.0)
        } else {
            encode24(decode24(input[i]))
        };
        assert_eq!(facts.samples[i], expected, "normalize frame {i}");
    }
    assert_eq!(encode24(0.5), facts.samples[50]);
    assert_eq!(encode24(-0.25), facts.samples[60]);

    // Silent region stays silent; outside 40..80 remains unchanged.
    for (offset, sample) in facts.samples[80..90].iter().enumerate() {
        assert_eq!(*sample, 0, "silent normalize frame {}", 80 + offset);
    }
    for i in (14..40).chain(90..100) {
        assert_eq!(
            facts.samples[i],
            encode24(decode24(input[i])),
            "untouched frame {i}"
        );
    }
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn malformed_ops_fail_naming_the_index_and_leave_existing_dst_untouched() {
    let dir = scratch("malformed");
    write_wav_24(&dir.join("in.wav"), 1, 48_000, &[1000, -1000, 2000, -2000]);
    std::fs::write(dir.join("dst.wav"), b"keep").unwrap();

    let bad_docs: &[(&str, &[&str])] = &[
        (
            r#"{"ops":[{"op":"nope","region":{"start":0,"end":1},"params":{}}]}"#,
            &["op[0]", "nope"],
        ),
        (
            r#"{"ops":[
  {"op":"gain","region":{"start":0,"end":1},"params":{"gain":1.0}},
  {"op":"reverse","region":{"ref":"nope"},"params":{}}
]}"#,
            &["op[1]", "nope"],
        ),
        (
            r#"{"ops":[
  {"op":"reverse","region":{"start":0,"end":1},"name":"x"},
  {"op":"gain","region":{"start":0,"end":1},"params":{"gain":1.0},"name":"x"}
]}"#,
            &["op[1]", "duplicate"],
        ),
        (
            r#"{"ops":[{"op":"reverse","region":{"start":0,"end":99},"params":{}}]}"#,
            &["op[0]", "region"],
        ),
        (
            r#"{"ops":[{"op":"reverse","region":{"start":2,"end":2},"params":{}}]}"#,
            &["op[0]", "region"],
        ),
        (
            r#"{"ops":[{"op":"gain","region":{"start":0,"end":2},"params":{}}]}"#,
            &["op[0]", "gain"],
        ),
        (
            r#"{"ops":[{"op":"normalize","region":{"start":0,"end":2},"params":{"peak":0}}]}"#,
            &["op[0]", "peak"],
        ),
        (
            r#"{"ops":[{"op":"fade","region":{"start":0,"end":2},"params":{"direction":"sideways"}}]}"#,
            &["op[0]", "direction"],
        ),
    ];
    for (idx, (doc, needles)) in bad_docs.iter().enumerate() {
        std::fs::write(dir.join("ops.json"), doc).unwrap();
        let err = fail(&carma(
            &dir,
            &["wav", "apply", "in.wav", "dst.wav", "ops.json"],
        ));
        for needle in *needles {
            assert!(err.contains(needle), "doc {idx}: {err} needs {needle}");
        }
        assert_eq!(
            std::fs::read(dir.join("dst.wav")).unwrap(),
            b"keep",
            "doc {idx} must not touch dst"
        );
        assert!(temp_leftovers(&dir).is_empty(), "doc {idx} left temp files");
    }

    std::fs::write(dir.join("ops.json"), b"{not json").unwrap();
    let err = fail(&carma(
        &dir,
        &["wav", "apply", "in.wav", "dst.wav", "ops.json"],
    ));
    assert!(err.contains("JSON") || err.contains("json"), "{err}");
    assert!(
        err.contains("ops.json"),
        "top-level error must name the ops document: {err}"
    );
    assert_eq!(std::fs::read(dir.join("dst.wav")).unwrap(), b"keep");
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn refuses_in_place_and_reports_unsupported_or_truncated_inputs() {
    let dir = scratch("badinput");
    write_wav_24(&dir.join("in.wav"), 1, 48_000, &[1000, -1000, 2000, -2000]);
    let original = std::fs::read(dir.join("in.wav")).unwrap();
    std::fs::write(
        dir.join("ops.json"),
        r#"{"ops":[{"op":"gain","region":{"start":0,"end":4},"params":{"gain":1.0}}]}"#,
    )
    .unwrap();

    let err = fail(&carma(
        &dir,
        &["wav", "apply", "in.wav", "in.wav", "ops.json"],
    ));
    assert!(err.contains("same") || err.contains("in place"), "{err}");
    assert_eq!(std::fs::read(dir.join("in.wav")).unwrap(), original);
    assert!(temp_leftovers(&dir).is_empty());

    // Unsupported 8-bit PCM WAV.
    let bad_wav = dir.join("bad.wav");
    let mut bytes = wav_header(1, 8, 1, 48_000, 4);
    bytes.extend_from_slice(&[0, 1, 2, 3]);
    std::fs::write(&bad_wav, bytes).unwrap();
    std::fs::write(dir.join("dst.wav"), b"keep").unwrap();
    let err = fail(&carma(
        &dir,
        &["wav", "apply", "bad.wav", "dst.wav", "ops.json"],
    ));
    assert!(
        err.contains("bad.wav") && err.contains("bit depth 8"),
        "{err}"
    );
    assert_eq!(std::fs::read(dir.join("dst.wav")).unwrap(), b"keep");

    // Truncated data chunk.
    let truncated = dir.join("truncated.wav");
    let mut bytes = original.clone();
    bytes.truncate(bytes.len() - 3);
    std::fs::write(&truncated, bytes).unwrap();
    let err = fail(&carma(
        &dir,
        &["wav", "apply", "truncated.wav", "dst.wav", "ops.json"],
    ));
    assert!(
        err.contains("truncated.wav") && err.contains("truncated"),
        "{err}"
    );
    assert_eq!(std::fs::read(dir.join("dst.wav")).unwrap(), b"keep");

    // Missing source.
    let err = fail(&carma(
        &dir,
        &["wav", "apply", "missing.wav", "dst.wav", "ops.json"],
    ));
    assert!(err.contains("missing.wav"), "{err}");
    assert_eq!(std::fs::read(dir.join("dst.wav")).unwrap(), b"keep");
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn overwrites_atomically_and_cleans_temp_on_failure() {
    let dir = scratch("atomic");
    write_wav_24(&dir.join("in.wav"), 1, 48_000, &[1000, -1000, 2000, -2000]);
    std::fs::write(
        dir.join("ops.json"),
        r#"{"ops":[{"op":"gain","region":{"start":0,"end":4},"params":{"gain":1.0}}]}"#,
    )
    .unwrap();
    std::fs::write(dir.join("dst.wav"), b"old bytes").unwrap();

    let summary = ok_json(&carma(
        &dir,
        &["wav", "apply", "in.wav", "dst.wav", "ops.json"],
    ));
    assert_eq!(summary["frames"], 4);
    assert_eq!(read_wav(&dir.join("dst.wav")).frames, 4);
    assert!(temp_leftovers(&dir).is_empty());

    // A directory at dst makes rename fail after the temp is written.
    let blocker = dir.join("blocked.wav");
    std::fs::create_dir_all(&blocker).unwrap();
    let err = fail(&carma(
        &dir,
        &["wav", "apply", "in.wav", "blocked.wav", "ops.json"],
    ));
    assert!(err.contains("blocked.wav"), "{err}");
    assert!(blocker.is_dir());
    assert!(
        temp_leftovers(&dir).is_empty(),
        "failed rename must clean temp: {:?}",
        temp_leftovers(&dir)
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn help_and_completions_document_wav_apply() {
    let dir = scratch("help");
    for (args, needles) in [
        (
            vec!["wav", "--help"],
            vec!["apply", "<src>", "<dst>", "<ops.json>"],
        ),
        (
            vec!["wav", "apply", "--help"],
            vec![
                "<src>",
                "<dst>",
                "<ops.json>",
                "gain",
                "normalize",
                "fade",
                "trim",
                "reverse",
                "slice",
                "pitch-shift",
                "semitones",
                "time-stretch",
                "factor",
                "mix",
                "replace",
                "fn",
                "expr",
                "sample_rate",
                "clamp",
                "nesting",
            ],
        ),
        (vec!["help", "wav"], vec!["apply"]),
        (vec!["help", "wav", "apply"], vec!["<ops.json>"]),
    ] {
        let out = carma(&dir, &args);
        assert!(out.status.success(), "{args:?} help failed");
        let text = String::from_utf8_lossy(&out.stdout);
        for needle in needles {
            assert!(text.contains(needle), "{args:?} help needs {needle}");
        }
    }
    let missing = carma(&dir, &["wav"]);
    assert_eq!(missing.status.code(), Some(2));

    for shell in ["zsh", "bash", "fish"] {
        let out = carma(&dir, &["completions", shell]);
        assert!(out.status.success());
        let text = String::from_utf8_lossy(&out.stdout);
        assert!(text.contains("wav"), "{shell} completions need wav");
        assert!(text.contains("apply"), "{shell} completions need apply");
    }
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn slice_mix_replace_compose_buffers_as_in_the_example() {
    let dir = scratch("compose");
    let (a, b) = (2400usize, 2400usize);
    let mut input = Vec::with_capacity((a + b) * 2);
    for f in 0..a {
        input.push((f as i32 - 1200) * 100);
        input.push((2400 - f as i32) * 90);
    }
    for f in 0..b {
        input.push(500_000 + f as i32 * 50);
        input.push(-500_000 - f as i32 * 25);
    }
    write_wav_24(&dir.join("in.wav"), 2, 48_000, &input);
    std::fs::write(
        dir.join("ops.json"),
        r#"{"ops":[
  {"op":"slice","region":{"start":0,"end":2400},"params":{},"name":"a"},
  {"op":"slice","region":{"start":2400,"end":4800},"params":{},"name":"b"},
  {"op":"replace","region":{"start":0,"end":2400},"params":{"source":{"ref":"b"}}},
  {"op":"replace","region":{"start":2400,"end":4800},"params":{"source":{"ref":"a"}},"name":"swapped"},
  {"op":"mix","region":{"start":0,"end":2400},"params":{"source":{"ref":"a"},"gain":0.5}}
]}"#,
    )
    .unwrap();
    let out = ok_json(&carma(
        &dir,
        &["wav", "apply", "in.wav", "out.wav", "ops.json"],
    ));
    assert_eq!(out["frames"], 4800);
    let facts = read_wav(&dir.join("out.wav"));
    assert_eq!(facts.frames, 4800);
    for f in 0..a {
        for c in 0..2usize {
            let b_value = decode24(input[(a + f) * 2 + c]);
            let a_value = decode24(input[f * 2 + c]);
            let expected = encode24(b_value + 0.5 * a_value);
            assert_eq!(
                facts.samples[f * 2 + c],
                expected,
                "mixed first half frame {f} channel {c}"
            );
        }
    }
    for f in 0..a {
        for c in 0..2usize {
            let a_value = decode24(input[f * 2 + c]);
            assert_eq!(
                facts.samples[(a + f) * 2 + c],
                encode24(a_value),
                "second half frame {f} channel {c}"
            );
        }
    }
    let first = std::fs::read(dir.join("out.wav")).unwrap();
    ok_json(&carma(
        &dir,
        &["wav", "apply", "in.wav", "out.wav", "ops.json"],
    ));
    assert_eq!(std::fs::read(dir.join("out.wav")).unwrap(), first);
    assert!(temp_leftovers(&dir).is_empty());
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn mix_clamps_only_at_encode_and_snapshots_stay_immutable() {
    let dir = scratch("mixclip");
    // [a0..a3] as input; slice a, gain 0.5 through a ref, replace with snapshot a.
    let input = [8_000_000i32, 4_000_000, 1_000_000, -8_000_000];
    write_wav_24(&dir.join("in.wav"), 1, 48_000, &input);

    // Full-scale + full-scale stays above 1.0 in float; a following gain of
    // 0.25 lands at 0.5 instead of clipping to 1.0 first.
    let loud = [8_388_607i32, -8_388_607, 2_000_000, 0];
    write_wav_24(&dir.join("loud.wav"), 1, 48_000, &loud);
    std::fs::write(
        dir.join("mix.json"),
        r#"{"ops":[
  {"op":"slice","region":{"start":0,"end":4},"params":{},"name":"src"},
  {"op":"mix","region":{"start":0,"end":4},"params":{"source":{"ref":"src"}}},
  {"op":"gain","region":{"start":0,"end":4},"params":{"gain":0.25}}
]}"#,
    )
    .unwrap();
    ok_json(&carma(
        &dir,
        &["wav", "apply", "loud.wav", "clipped.wav", "mix.json"],
    ));
    let facts = read_wav(&dir.join("clipped.wav"));
    for (f, &raw) in loud.iter().enumerate() {
        let expected = encode24(decode24(raw) * 2.0 * 0.25);
        assert_eq!(facts.samples[f], expected, "unclamped float frame {f}");
    }

    // A bare mix at full scale clips at 24-bit encode.
    std::fs::write(
        dir.join("clip.json"),
        r#"{"ops":[
  {"op":"slice","region":{"start":0,"end":4},"params":{},"name":"src"},
  {"op":"mix","region":{"start":0,"end":4},"params":{"source":{"ref":"src"}}}
]}"#,
    )
    .unwrap();
    ok_json(&carma(
        &dir,
        &["wav", "apply", "loud.wav", "clipped.wav", "clip.json"],
    ));
    let facts = read_wav(&dir.join("clipped.wav"));
    let expected: Vec<i32> = loud
        .iter()
        .map(|&raw| encode24(decode24(raw) * 2.0))
        .collect();
    assert_eq!(facts.samples, expected);

    // Named snapshots are not changed by later ops: gain through ref a
    // produces the current, then replacing with ref a restores the original.
    std::fs::write(
        dir.join("snap.json"),
        r#"{"ops":[
  {"op":"slice","region":{"start":0,"end":4},"params":{},"name":"a"},
  {"op":"gain","region":{"ref":"a"},"params":{"gain":0.5}},
  {"op":"replace","region":{"start":0,"end":2},"params":{"source":{"ref":"a"}}}
]}"#,
    )
    .unwrap();
    let out = ok_json(&carma(
        &dir,
        &["wav", "apply", "in.wav", "snap.wav", "snap.json"],
    ));
    assert_eq!(out["frames"], 6);
    let facts = read_wav(&dir.join("snap.wav"));
    let full: Vec<i32> = input.iter().map(|&raw| encode24(decode24(raw))).collect();
    let halves: Vec<i32> = input
        .iter()
        .map(|&raw| encode24(decode24(raw) * 0.5))
        .collect();
    assert_eq!(
        facts.samples,
        vec![full[0], full[1], full[2], full[3], halves[2], halves[3]]
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn compose_ops_reject_bad_refs_and_params_naming_the_op_index() {
    let dir = scratch("compose_err");
    write_wav_24(&dir.join("in.wav"), 1, 48_000, &[1000, -1000, 2000, -2000]);
    std::fs::write(dir.join("dst.wav"), b"keep").unwrap();
    let bad_docs: &[(&str, &[&str])] = &[
        (
            r#"{"ops":[{"op":"mix","region":{"start":0,"end":2},"params":{"source":{"ref":"future"}}}]}"#,
            &["op[0]", "future"],
        ),
        (
            r#"{"ops":[
  {"op":"slice","region":{"start":0,"end":2},"params":{},"name":"a"},
  {"op":"mix","region":{"start":0,"end":2},"params":{"source":{"ref":"later"}}},
  {"op":"slice","region":{"start":0,"end":2},"params":{},"name":"later"}
]}"#,
            &["op[1]", "later"],
        ),
        (
            r#"{"ops":[{"op":"slice","region":{"start":0,"end":2},"params":{}}]}"#,
            &["op[0]", "name"],
        ),
        (
            r#"{"ops":[{"op":"slice","region":{"start":0,"end":2},"params":{},"name":""}]}"#,
            &["op[0]", "name"],
        ),
        (
            r#"{"ops":[
  {"op":"slice","region":{"start":0,"end":2},"params":{},"name":"a"},
  {"op":"slice","region":{"start":0,"end":2},"params":{},"name":"a"}
]}"#,
            &["op[1]", "duplicate"],
        ),
        (
            r#"{"ops":[{"op":"slice","region":{"start":2,"end":2},"params":{},"name":"a"}]}"#,
            &["op[0]", "region"],
        ),
        (
            r#"{"ops":[{"op":"slice","region":{"start":0,"end":9},"params":{},"name":"a"}]}"#,
            &["op[0]", "region"],
        ),
        (
            r#"{"ops":[{"op":"mix","region":{"start":0,"end":2},"params":{}}]}"#,
            &["op[0]", "source"],
        ),
        (
            r#"{"ops":[{"op":"replace","region":{"start":0,"end":2},"params":{"source":"a"}}]}"#,
            &["op[0]", "source"],
        ),
        (
            r#"{"ops":[
  {"op":"replace","region":{"start":0,"end":2},"params":{"source":{"ref":"nope"}}}
]}"#,
            &["op[0]", "nope"],
        ),
        (
            r#"{"ops":[{"op":"mix","region":{"start":0,"end":2},"params":{"source":{"ref":"a"},"bogus":1}}]}"#,
            &["op[0]", "bogus"],
        ),
    ];
    for (idx, (doc, needles)) in bad_docs.iter().enumerate() {
        std::fs::write(dir.join("ops.json"), doc).unwrap();
        let err = fail(&carma(
            &dir,
            &["wav", "apply", "in.wav", "dst.wav", "ops.json"],
        ));
        for needle in *needles {
            assert!(err.contains(needle), "doc {idx}: {err} needs {needle}");
        }
        assert_eq!(
            std::fs::read(dir.join("dst.wav")).unwrap(),
            b"keep",
            "doc {idx} must not touch dst"
        );
        assert!(temp_leftovers(&dir).is_empty(), "doc {idx} left temp files");
    }
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn fn_tone_inversion_ramp_channel_formula_clamping_and_rerun_determinism() {
    let dir = scratch("fn_core");
    let frames = 68usize;
    let mut input = vec![0i32; frames * 2];
    for f in 48..60 {
        input[f * 2] = 2_097_152;
        input[f * 2 + 1] = -2_097_152;
    }
    for f in 64..frames {
        input[f * 2] = 1_234_567 + f as i32;
        input[f * 2 + 1] = -765_432 - f as i32;
    }
    write_wav_24(&dir.join("in.wav"), 2, 48_000, &input);
    std::fs::write(
        dir.join("ops.json"),
        r#"{"ops":[
  {"op":"fn","region":{"start":0,"end":48},"params":{"expr":"0.5 * sin(2 * pi * 440 * t)"}},
  {"op":"fn","region":{"start":48,"end":52},"params":{"expr":"-x"}},
  {"op":"fn","region":{"start":52,"end":56},"params":{"expr":"i / n"}},
  {"op":"fn","region":{"start":56,"end":60},"params":{"expr":"ch"}},
  {"op":"fn","region":{"start":60,"end":64},"params":{"expr":"ch * 4 - 2"}}
]}"#,
    )
    .unwrap();
    let out = ok_json(&carma(
        &dir,
        &["wav", "apply", "in.wav", "out.wav", "ops.json"],
    ));
    assert_eq!(out["frames"], 68);
    let facts = read_wav(&dir.join("out.wav"));
    for f in 0..48usize {
        let t = f as f64 / 48_000.0;
        let phase = 2.0 * std::f64::consts::PI * 440.0 * t;
        let expected = (0.5 * phase.sin()) as f32;
        for c in 0..2usize {
            assert_eq!(
                facts.samples[f * 2 + c],
                encode24(expected),
                "tone frame {f} channel {c}"
            );
        }
    }
    for f in 48..52usize {
        for c in 0..2usize {
            let value = decode24(input[f * 2 + c]);
            assert_eq!(
                facts.samples[f * 2 + c],
                encode24(-value),
                "invert frame {f} channel {c}"
            );
        }
    }
    for f in 52..56usize {
        let expected = (f - 52) as f32 / 4.0;
        for c in 0..2usize {
            assert_eq!(
                facts.samples[f * 2 + c],
                encode24(expected),
                "ramp frame {f} channel {c}"
            );
        }
    }
    for f in 56..60usize {
        assert_eq!(facts.samples[f * 2], encode24(0.0), "left ch frame {f}");
        assert_eq!(
            facts.samples[f * 2 + 1],
            encode24(1.0),
            "right ch frame {f}"
        );
    }
    for f in 60..64usize {
        assert_eq!(facts.samples[f * 2], encode24(-1.0), "clamp low frame {f}");
        assert_eq!(
            facts.samples[f * 2 + 1],
            encode24(1.0),
            "clamp high frame {f}"
        );
    }
    for f in 64..frames {
        for c in 0..2usize {
            assert_eq!(
                facts.samples[f * 2 + c],
                encode24(decode24(input[f * 2 + c])),
                "untouched tail frame {f} channel {c}"
            );
        }
    }
    let first = std::fs::read(dir.join("out.wav")).unwrap();
    ok_json(&carma(
        &dir,
        &["wav", "apply", "in.wav", "out.wav", "ops.json"],
    ));
    assert_eq!(
        std::fs::read(dir.join("out.wav")).unwrap(),
        first,
        "rerun must be byte-identical"
    );
    assert!(temp_leftovers(&dir).is_empty());
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn fn_evaluates_every_function_and_remaining_variable() {
    let dir = scratch("fn_math");
    let frames = 13usize;
    let input = vec![2_097_152i32; frames];
    write_wav_24(&dir.join("in.wav"), 1, 44_100, &input);
    std::fs::write(
        dir.join("ops.json"),
        r#"{"ops":[
  {"op":"fn","region":{"start":0,"end":1},"params":{"expr":"sample_rate * 0.00001"}},
  {"op":"fn","region":{"start":1,"end":2},"params":{"expr":"pi * 0.1"}},
  {"op":"fn","region":{"start":2,"end":3},"params":{"expr":"e * 0.1"}},
  {"op":"fn","region":{"start":3,"end":4},"params":{"expr":"sin(x)"}},
  {"op":"fn","region":{"start":4,"end":5},"params":{"expr":"cos(x)"}},
  {"op":"fn","region":{"start":5,"end":6},"params":{"expr":"tan(x)"}},
  {"op":"fn","region":{"start":6,"end":7},"params":{"expr":"abs(-x)"}},
  {"op":"fn","region":{"start":7,"end":8},"params":{"expr":"sqrt(x)"}},
  {"op":"fn","region":{"start":8,"end":9},"params":{"expr":"floor(x + 0.5)"}},
  {"op":"fn","region":{"start":9,"end":10},"params":{"expr":"ceil(x)"}},
  {"op":"fn","region":{"start":10,"end":11},"params":{"expr":"min(x, 0.1)"}},
  {"op":"fn","region":{"start":11,"end":12},"params":{"expr":"max(x, 0.9)"}},
  {"op":"fn","region":{"start":12,"end":13},"params":{"expr":"clamp(x, 0, 0.1)"}}
]}"#,
    )
    .unwrap();
    ok_json(&carma(
        &dir,
        &["wav", "apply", "in.wav", "out.wav", "ops.json"],
    ));
    let facts = read_wav(&dir.join("out.wav"));
    let x = f64::from(decode24(2_097_152));
    let expected: Vec<f64> = vec![
        44_100.0 * 0.00001,
        std::f64::consts::PI * 0.1,
        std::f64::consts::E * 0.1,
        x.sin(),
        x.cos(),
        x.tan(),
        (-x).abs(),
        x.sqrt(),
        (x + 0.5).floor(),
        x.ceil(),
        x.min(0.1),
        x.max(0.9),
        0.1,
    ];
    for (f, value) in expected.into_iter().enumerate() {
        assert_eq!(
            facts.samples[f],
            encode24(value as f32),
            "function/variable frame {f}"
        );
    }
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn fn_edits_named_ref_buffer_with_region_relative_index_and_length() {
    let dir = scratch("fn_ref");
    let input: Vec<i32> = (0..10).map(|f| (f - 5) * 200_000).collect();
    write_wav_24(&dir.join("in.wav"), 1, 48_000, &input);
    std::fs::write(
        dir.join("ops.json"),
        r#"{"ops":[
  {"op":"slice","region":{"start":2,"end":6},"params":{},"name":"seg"},
  {"op":"fn","region":{"ref":"seg"},"params":{"expr":"x + i * 0.125"},"name":"shifted"},
  {"op":"fn","region":{"ref":"shifted"},"params":{"expr":"x * 0.5"}}
]}"#,
    )
    .unwrap();
    let out = ok_json(&carma(
        &dir,
        &["wav", "apply", "in.wav", "out.wav", "ops.json"],
    ));
    assert_eq!(out["frames"], 4);
    let facts = read_wav(&dir.join("out.wav"));
    assert_eq!(facts.frames, 4);
    for j in 0..4usize {
        let shifted = (f64::from(decode24(input[2 + j])) + j as f64 * 0.125) as f32;
        let expected = (f64::from(shifted) * 0.5) as f32;
        assert_eq!(facts.samples[j], encode24(expected), "ref frame {j}");
    }
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn fn_errors_name_the_op_index_and_leave_dst_untouched() {
    let dir = scratch("fn_err");
    write_wav_24(
        &dir.join("in.wav"),
        2,
        48_000,
        &[1000, -1000, 2000, -2000, 3000, -3000, 4000, -4000],
    );
    std::fs::write(dir.join("dst.wav"), b"keep").unwrap();

    let nested = format!("{}x{}", "(".repeat(33), ")".repeat(33));
    let long = format!("{} + x", "x".repeat(1024));
    let tokens = (0..150).map(|_| "x").collect::<Vec<_>>().join("+");
    let nodes = (0..33).map(|_| "x").collect::<Vec<_>>().join("+");
    let huge = format!("1{}", "0".repeat(39));
    let dynamic = [
        (
            format!(
                r#"{{"ops":[{{"op":"fn","region":{{"start":0,"end":2}},"params":{{"expr":"{long}"}}}}]}}"#
            ),
            vec!["op[0]", "length"],
        ),
        (
            format!(
                r#"{{"ops":[{{"op":"fn","region":{{"start":0,"end":2}},"params":{{"expr":"{tokens}"}}}}]}}"#
            ),
            vec!["op[0]", "token"],
        ),
        (
            format!(
                r#"{{"ops":[{{"op":"fn","region":{{"start":0,"end":2}},"params":{{"expr":"{nodes}"}}}}]}}"#
            ),
            vec!["op[0]", "node"],
        ),
        (
            format!(
                r#"{{"ops":[{{"op":"fn","region":{{"start":0,"end":2}},"params":{{"expr":"{nested}"}}}}]}}"#
            ),
            vec!["op[0]", "nest"],
        ),
        (
            format!(
                r#"{{"ops":[{{"op":"fn","region":{{"start":0,"end":2}},"params":{{"expr":"{huge}"}}}}]}}"#
            ),
            vec!["op[0]", "non-finite", "frame 0", "channel 0"],
        ),
    ];
    let static_docs: &[(&str, &[&str])] = &[
        (
            r#"{"ops":[{"op":"fn","region":{"start":0,"end":2},"params":{}}]}"#,
            &["op[0]", "expr"],
        ),
        (
            r#"{"ops":[{"op":"fn","region":{"start":0,"end":2},"params":{"expr":5}}]}"#,
            &["op[0]", "expr"],
        ),
        (
            r#"{"ops":[{"op":"fn","region":{"start":0,"end":2},"params":{"expr":""}}]}"#,
            &["op[0]", "expr"],
        ),
        (
            r#"{"ops":[{"op":"fn","region":{"start":0,"end":2},"params":{"expr":"   "}}]}"#,
            &["op[0]", "expr"],
        ),
        (
            r#"{"ops":[{"op":"fn","region":{"start":0,"end":2},"params":{"expr":"x","bogus":1}}]}"#,
            &["op[0]", "bogus"],
        ),
        (
            r#"{"ops":[{"op":"fn","region":{"start":0,"end":2},"params":{"expr":"x +"}}]}"#,
            &["op[0]", "syntax"],
        ),
        (
            r#"{"ops":[{"op":"fn","region":{"start":0,"end":2},"params":{"expr":"1 + * 2"}}]}"#,
            &["op[0]", "syntax"],
        ),
        (
            r#"{"ops":[{"op":"fn","region":{"start":0,"end":2},"params":{"expr":"y + x"}}]}"#,
            &["op[0]", "unknown identifier", "y"],
        ),
        (
            r#"{"ops":[{"op":"fn","region":{"start":0,"end":2},"params":{"expr":"foo(x)"}}]}"#,
            &["op[0]", "unknown function", "foo"],
        ),
        (
            r#"{"ops":[{"op":"fn","region":{"start":0,"end":2},"params":{"expr":"sin(x, x)"}}]}"#,
            &["op[0]", "sin", "argument"],
        ),
        (
            r#"{"ops":[{"op":"fn","region":{"start":0,"end":2},"params":{"expr":"clamp(x, 0, 1, 2)"}}]}"#,
            &["op[0]", "clamp", "argument"],
        ),
        (
            r#"{"ops":[{"op":"fn","region":{"ref":"nope"},"params":{"expr":"x"}}]}"#,
            &["op[0]", "nope"],
        ),
        (
            r#"{"ops":[{"op":"fn","region":{"start":0,"end":2},"params":{"expr":"1 / 0"}}]}"#,
            &["op[0]", "non-finite", "frame 0", "channel 0"],
        ),
        (
            r#"{"ops":[{"op":"fn","region":{"start":0,"end":2},"params":{"expr":"sqrt(-1)"}}]}"#,
            &["op[0]", "non-finite", "frame 0", "channel 0"],
        ),
        (
            r#"{"ops":[{"op":"fn","region":{"start":0,"end":2},"params":{"expr":"min(1 / 0, 0)"}}]}"#,
            &["op[0]", "non-finite", "frame 0", "channel 0"],
        ),
        (
            r#"{"ops":[
  {"op":"gain","region":{"start":0,"end":4},"params":{"gain":1.0}},
  {"op":"fn","region":{"start":0,"end":4},"params":{"expr":"1 / (i - 1)"}}
]}"#,
            &["op[1]", "non-finite", "frame 1", "channel 0"],
        ),
    ];
    for (idx, (doc, needles)) in static_docs.iter().enumerate() {
        std::fs::write(dir.join("ops.json"), doc).unwrap();
        let err = fail(&carma(
            &dir,
            &["wav", "apply", "in.wav", "dst.wav", "ops.json"],
        ));
        for needle in *needles {
            assert!(err.contains(needle), "doc {idx}: {err} needs {needle}");
        }
        assert_eq!(
            std::fs::read(dir.join("dst.wav")).unwrap(),
            b"keep",
            "doc {idx} must not touch dst"
        );
        assert!(temp_leftovers(&dir).is_empty(), "doc {idx} left temp files");
    }
    for (idx, (doc, needles)) in dynamic.iter().enumerate() {
        std::fs::write(dir.join("ops.json"), doc).unwrap();
        let err = fail(&carma(
            &dir,
            &["wav", "apply", "in.wav", "dst.wav", "ops.json"],
        ));
        for needle in needles {
            assert!(err.contains(needle), "dynamic {idx}: {err} needs {needle}");
        }
        assert_eq!(
            std::fs::read(dir.join("dst.wav")).unwrap(),
            b"keep",
            "dynamic {idx} must not touch dst"
        );
        assert!(
            temp_leftovers(&dir).is_empty(),
            "dynamic {idx} left temp files"
        );
    }
    std::fs::remove_dir_all(&dir).ok();
}

fn sine_wave(frames: usize, rate: u32, freq: f64, amp: f64) -> Vec<i32> {
    (0..frames)
        .map(|f| {
            let t = f as f64 / f64::from(rate);
            let sample = amp * (2.0 * std::f64::consts::PI * freq * t).sin();
            encode24(sample as f32)
        })
        .collect()
}

fn estimate_frequency(facts: &WavFacts, channel: usize, skip: usize, take: usize) -> f64 {
    let channels = usize::from(facts.channels);
    let start = skip.min(facts.frames);
    let end = (start + take).min(facts.frames);
    let mut crossings: Vec<f64> = Vec::new();
    let mut prev = decode24(facts.samples[start * channels + channel]);
    for f in start + 1..end {
        let cur = decode24(facts.samples[f * channels + channel]);
        if prev <= 0.0 && cur > 0.0 {
            let frac = f64::from(-prev / (cur - prev));
            crossings.push((f - 1) as f64 + frac);
        }
        prev = cur;
    }
    assert!(crossings.len() >= 2, "need at least two zero crossings");
    let periods = (crossings.len() - 1) as f64;
    let span = crossings.last().unwrap() - crossings[0];
    periods * f64::from(facts.rate) / span
}

fn assert_freq_near(got: f64, expected: f64, label: &str) {
    let rel = (got - expected).abs() / expected;
    assert!(
        rel < 0.05,
        "{label}: expected ~{expected} Hz, got {got} Hz ({:.2}% off)",
        rel * 100.0
    );
}

#[test]
fn pitch_shift_keeps_frame_count_and_moves_a_sine_fundamental() {
    let dir = scratch("pitch_sine");
    let frames = 48_000usize;
    let sine = sine_wave(frames, 48_000, 440.0, 0.5);
    write_wav_24(&dir.join("in.wav"), 1, 48_000, &sine);

    for (semitones, expected) in [(12, 880.0), (-12, 220.0)] {
        std::fs::write(
            dir.join("ops.json"),
            format!(
                r#"{{"ops":[{{"op":"pitch-shift","region":{{"start":0,"end":{frames}}},"params":{{"semitones":{semitones}}}}}]}}"#
            ),
        )
        .unwrap();
        let out = ok_json(&carma(
            &dir,
            &["wav", "apply", "in.wav", "out.wav", "ops.json"],
        ));
        assert_eq!(out["frames"], frames as u64);
        let facts = read_wav(&dir.join("out.wav"));
        assert_eq!((facts.bits, facts.channels, facts.frames), (24, 1, frames));
        let got = estimate_frequency(&facts, 0, frames / 10, frames * 8 / 10);
        assert_freq_near(got, expected, "pitch-shift");
    }

    let first = std::fs::read(dir.join("out.wav")).unwrap();
    ok_json(&carma(
        &dir,
        &["wav", "apply", "in.wav", "out.wav", "ops.json"],
    ));
    assert_eq!(
        std::fs::read(dir.join("out.wav")).unwrap(),
        first,
        "pitch-shift rerun must be byte-identical"
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn pitch_shift_without_preserve_duration_scales_length_and_pitch() {
    let dir = scratch("pitch_resample");
    let frames = 48_000usize;
    let sine = sine_wave(frames, 48_000, 440.0, 0.5);
    write_wav_24(&dir.join("in.wav"), 1, 48_000, &sine);

    for (semitones, expected_frames, expected_hz) in
        [(12, 24_000usize, 880.0), (-12, 96_000usize, 220.0)]
    {
        std::fs::write(
            dir.join("ops.json"),
            format!(
                r#"{{"ops":[{{"op":"pitch-shift","region":{{"start":0,"end":{frames}}},"params":{{"semitones":{semitones},"preserve_duration":false}}}}]}}"#
            ),
        )
        .unwrap();
        let out = ok_json(&carma(
            &dir,
            &["wav", "apply", "in.wav", "out.wav", "ops.json"],
        ));
        assert_eq!(out["frames"], expected_frames as u64);
        let facts = read_wav(&dir.join("out.wav"));
        assert_eq!(
            (facts.bits, facts.channels, facts.frames),
            (24, 1, expected_frames)
        );
        let got = estimate_frequency(&facts, 0, expected_frames / 10, expected_frames * 8 / 10);
        assert_freq_near(got, expected_hz, "pitch-shift without preserve duration");
    }

    std::fs::write(
        dir.join("ops.json"),
        r#"{"ops":[{"op":"pitch-shift","region":{"start":0,"end":48000},"params":{"semitones":12,"preserve_duration":"no"}}]}"#,
    )
    .unwrap();
    let err = fail(&carma(
        &dir,
        &["wav", "apply", "in.wav", "bad.wav", "ops.json"],
    ));
    assert!(err.contains("op[0]"), "error must name op index: {err}");
    assert!(
        err.contains("preserve_duration"),
        "error must name param: {err}"
    );
    assert!(
        !dir.join("bad.wav").exists(),
        "failed apply must not write dst"
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn time_stretch_scales_length_preserves_stereo_pitch_and_reruns_identically() {
    let dir = scratch("stretch_sine");
    let frames = 12_000usize;
    let left = sine_wave(frames, 48_000, 440.0, 0.4);
    let right = sine_wave(frames, 48_000, 660.0, 0.4);
    let mut stereo = Vec::with_capacity(frames * 2);
    for f in 0..frames {
        stereo.push(left[f]);
        stereo.push(right[f]);
    }
    write_wav_24(&dir.join("in.wav"), 2, 48_000, &stereo);

    for (factor, expected_frames) in [(2.0, 24_000usize), (0.5, 6_000usize)] {
        std::fs::write(
            dir.join("ops.json"),
            format!(
                r#"{{"ops":[{{"op":"time-stretch","region":{{"start":0,"end":{frames}}},"params":{{"factor":{factor}}}}}]}}"#
            ),
        )
        .unwrap();
        let out = ok_json(&carma(
            &dir,
            &["wav", "apply", "in.wav", "out.wav", "ops.json"],
        ));
        assert_eq!(out["frames"], expected_frames as u64);
        let facts = read_wav(&dir.join("out.wav"));
        assert_eq!((facts.channels, facts.frames), (2, expected_frames));
        let skip = expected_frames / 10;
        let take = expected_frames * 8 / 10;
        assert_freq_near(
            estimate_frequency(&facts, 0, skip, take),
            440.0,
            "time-stretch left",
        );
        assert_freq_near(
            estimate_frequency(&facts, 1, skip, take),
            660.0,
            "time-stretch right",
        );
        let first = std::fs::read(dir.join("out.wav")).unwrap();
        ok_json(&carma(
            &dir,
            &["wav", "apply", "in.wav", "out.wav", "ops.json"],
        ));
        assert_eq!(
            std::fs::read(dir.join("out.wav")).unwrap(),
            first,
            "time-stretch rerun must be byte-identical"
        );
    }
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn stretch_and_shift_compose_with_named_refs_replace_and_mix() {
    let dir = scratch("compose_dsp");
    let frames = 24_000usize;
    let sine = sine_wave(frames, 48_000, 440.0, 0.4);
    write_wav_24(&dir.join("in.wav"), 1, 48_000, &sine);
    std::fs::write(
        dir.join("ops.json"),
        format!(
            r#"{{"ops":[
  {{"op":"slice","region":{{"start":0,"end":{}}},"params":{{}},"name":"a"}},
  {{"op":"time-stretch","region":{{"ref":"a"}},"params":{{"factor":2.0}},"name":"long"}},
  {{"op":"pitch-shift","region":{{"ref":"long"}},"params":{{"semitones":12}},"name":"shifted"}},
  {{"op":"replace","region":{{"start":{},"end":{}}},"params":{{"source":{{"ref":"a"}}}}}},
  {{"op":"mix","region":{{"start":0,"end":{}}},"params":{{"source":{{"ref":"a"}},"gain":0.5}}}}
]}}"#,
            frames / 2,
            0,
            frames / 2,
            frames / 2
        ),
    )
    .unwrap();
    let out = ok_json(&carma(
        &dir,
        &["wav", "apply", "in.wav", "out.wav", "ops.json"],
    ));
    assert_eq!(out["frames"], frames as u64);
    let facts = read_wav(&dir.join("out.wav"));
    assert_eq!(facts.frames, frames);
    let first_half = estimate_frequency(&facts, 0, 2_000, frames / 2 - 4_000);
    assert_freq_near(first_half, 440.0, "mixed original half");
    let second_half = estimate_frequency(&facts, 0, frames / 2 + 2_000, frames / 2 - 4_000);
    assert_freq_near(second_half, 880.0, "replaced shifted half");
    let first = std::fs::read(dir.join("out.wav")).unwrap();
    ok_json(&carma(
        &dir,
        &["wav", "apply", "in.wav", "out.wav", "ops.json"],
    ));
    assert_eq!(std::fs::read(dir.join("out.wav")).unwrap(), first);
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn dsp_noops_short_regions_and_indexed_errors_stay_bounded() {
    let dir = scratch("dsp_short");
    write_wav_24(&dir.join("in.wav"), 2, 48_000, &[1000, -1000, 2000, -2000]);

    std::fs::write(
        dir.join("noop.json"),
        r#"{"ops":[
  {"op":"pitch-shift","region":{"start":0,"end":2},"params":{"semitones":0}},
  {"op":"time-stretch","region":{"start":0,"end":2},"params":{"factor":1.0}}
]}"#,
    )
    .unwrap();
    let noop = ok_json(&carma(
        &dir,
        &["wav", "apply", "in.wav", "noop.wav", "noop.json"],
    ));
    assert_eq!(noop["frames"], 2);
    let facts = read_wav(&dir.join("noop.wav"));
    let unchanged: Vec<i32> = [1000, -1000, 2000, -2000]
        .iter()
        .map(|&raw| encode24(decode24(raw)))
        .collect();
    assert_eq!(facts.samples, unchanged);

    // One-frame mono and stereo regions must not panic.
    write_wav_24(&dir.join("one_mono.wav"), 1, 48_000, &[100_000]);
    write_wav_24(&dir.join("one_stereo.wav"), 2, 48_000, &[100_000, -100_000]);
    for file in ["one_mono.wav", "one_stereo.wav"] {
        for doc in [
            r#"{"ops":[{"op":"time-stretch","region":{"start":0,"end":1},"params":{"factor":2.0}}]}"#,
            r#"{"ops":[{"op":"pitch-shift","region":{"start":0,"end":1},"params":{"semitones":7.0}}]}"#,
        ] {
            std::fs::write(dir.join("one.json"), doc).unwrap();
            let out = ok_json(&carma(&dir, &["wav", "apply", file, "one.wav", "one.json"]));
            let expected = if doc.contains("factor") { 2 } else { 1 };
            assert_eq!(out["frames"], expected);
            assert_eq!(read_wav(&dir.join("one.wav")).frames, expected);
        }
    }

    write_wav_24(&dir.join("in.wav"), 2, 48_000, &[1000, -1000, 2000, -2000]);
    std::fs::write(dir.join("dst.wav"), b"keep").unwrap();
    let bad_docs: &[(&str, &[&str])] = &[
        (
            r#"{"ops":[{"op":"time-stretch","region":{"start":0,"end":2},"params":{}}]}"#,
            &["op[0]", "factor"],
        ),
        (
            r#"{"ops":[{"op":"time-stretch","region":{"start":0,"end":2},"params":{"factor":0}}]}"#,
            &["op[0]", "factor"],
        ),
        (
            r#"{"ops":[{"op":"time-stretch","region":{"start":0,"end":2},"params":{"factor":-1}}]}"#,
            &["op[0]", "factor"],
        ),
        (
            r#"{"ops":[{"op":"time-stretch","region":{"start":0,"end":2},"params":{"factor":"2"}}]}"#,
            &["op[0]", "factor"],
        ),
        (
            r#"{"ops":[{"op":"time-stretch","region":{"start":0,"end":2},"params":{"factor":1e308}}]}"#,
            &["op[0]", "factor"],
        ),
        (
            r#"{"ops":[{"op":"pitch-shift","region":{"start":0,"end":2},"params":{}}]}"#,
            &["op[0]", "semitones"],
        ),
        (
            r#"{"ops":[{"op":"pitch-shift","region":{"start":0,"end":2},"params":{"semitones":"x"}}]}"#,
            &["op[0]", "semitones"],
        ),
        (
            r#"{"ops":[{"op":"pitch-shift","region":{"start":0,"end":2},"params":{"semitones":1e308}}]}"#,
            &["op[0]", "semitones"],
        ),
        (
            r#"{"ops":[{"op":"pitch-shift","region":{"start":0,"end":2},"params":{"semitones":12,"bogus":1}}]}"#,
            &["op[0]", "bogus"],
        ),
        (
            r#"{"ops":[{"op":"time-stretch","region":{"ref":"nope"},"params":{"factor":2.0}}]}"#,
            &["op[0]", "nope"],
        ),
        (
            r#"{"ops":[{"op":"pitch-shift","region":{"start":0,"end":9},"params":{"semitones":12}}]}"#,
            &["op[0]", "region"],
        ),
    ];
    for (idx, (doc, needles)) in bad_docs.iter().enumerate() {
        std::fs::write(dir.join("ops.json"), doc).unwrap();
        let err = fail(&carma(
            &dir,
            &["wav", "apply", "in.wav", "dst.wav", "ops.json"],
        ));
        for needle in *needles {
            assert!(err.contains(needle), "doc {idx}: {err} needs {needle}");
        }
        assert_eq!(
            std::fs::read(dir.join("dst.wav")).unwrap(),
            b"keep",
            "doc {idx} must not touch dst"
        );
        assert!(temp_leftovers(&dir).is_empty(), "doc {idx} left temp files");
    }
    std::fs::remove_dir_all(&dir).ok();
}
