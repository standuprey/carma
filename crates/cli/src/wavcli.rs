//! CLI surface for standalone waveform editing: `carma wav apply`.
//! Argument parsing and presentation live here; the WAV read/write and ops
//! engine live in the `wav` crate.

use std::path::Path;
use std::process::ExitCode;

use serde_json::{json, Value};

const WAV_HELP: &str = "\
carma wav — deterministic waveform editing over sample-frame regions

USAGE:
    carma wav apply <src> <dst> <ops.json>

Applies an ops.json document to a supported WAV (16/24-bit PCM or 32-bit
float, mono/stereo) and writes a new deterministic 24-bit PCM WAV at the
source sample rate and channel count. Runs standalone: no daemon, device,
project or library. Never edits src in place. Run `carma wav apply --help`
for the core ops and the ops document shape. Outputs compact JSON.
";

const WAV_APPLY_HELP: &str = "\
carma wav apply — apply a waveform ops document to a new WAV file

USAGE:
    carma wav apply <src> <dst> <ops.json>

<src> is a supported WAV: 16/24-bit PCM or 32-bit float, mono or stereo, any
sample rate. <dst> is written atomically as 24-bit PCM at the source sample
rate and channels (overwriting on success, leaving an existing dst untouched
on failure); <src> is never modified and dst resolving to src is refused.

<ops.json> is {\"ops\":[{\"op\":<name>,\"region\":<region>,\"params\":{...},
\"name\":<optional>}, ...]}. \"params\" may be omitted when empty. A region
is {\"start\":<frame>,\"end\":<frame>}
(0-based half-open frames) or {\"ref\":\"<name>\"} for a prior op's named
result. The working buffer starts as src; each op's result becomes the next
working buffer; a unique name stores that result for later refs. Final
working buffer is written. See docs/wav-ops.md for the full contract.

V1 core ops:
  gain       params {\"gain\":<finite linear multiplier>}
  normalize  params {\"peak\":<linear target in (0,1], default 1.0>}
  fade       params {\"direction\":\"in\"|\"out\"} (linear over the region)
  trim       params {} — current becomes only the selected region
  reverse    params {} — reverses frame order in the region
  slice      params {} — stores the selected region as a new named buffer;
             requires \"name\" and leaves the current buffer unchanged
  mix        params {\"source\":{\"ref\":\"<name>\"},\"gain\":<finite, default 1.0>}
             — adds the named buffer into the target region, clamping at encode
  pitch-shift params {\"semitones\":<finite>,\"preserve_duration\":<bool, default true>}
             — shifts pitch by 2^(semitones/12) (0 is a no-op); with
             preserve_duration true the region keeps its frame count, false
             resamples so duration scales by 1/ratio and a frame region splices
             back shifting later frames; a ref transforms the whole named buffer
             into current
  time-stretch params {\"factor\":<finite > 0>} — scales duration by factor
             preserving pitch (1 is a no-op; >1 longer, <1 shorter); output
             region frames max(1, round(frames * factor)); a frame region
             splices back into current shifting later frames, a ref resizes the
             whole result
  replace    params {\"source\":{\"ref\":\"<name>\"}} — replaces the target region
             with the full named buffer, changing the current length
  fn         params {\"expr\":\"<formula>\"} — evaluates the formula per
             sample per channel over the region; result becomes current
             and may be named. Deterministic and bounded; no clamping until
             final encode.
             Variables: x (input sample), i (0-based frame in region),
             n (region frames), t (i / sample_rate), ch (0-based channel),
             sample_rate. Constants: pi, e. Arithmetic in f64 cast to f32.
             Operators: + - * /, unary -, parentheses. Functions: sin, cos,
             tan, abs, sqrt, floor, ceil, min, max (2 args), clamp (3 args).
             Bounds: expr <= 1024 bytes, <= 256 tokens, nesting <= 32,
             <= 64 AST nodes. Syntax errors, unknown names/functions, wrong
             argument counts and non-finite results fail naming op[i]
             (non-finite also reports frame/channel) and leave dst untouched.
Named buffers are snapshots of earlier op results and stay unchanged.
Malformed ops fail naming op[i] and leave dst untouched; document-level
errors name the ops file. Reruns are byte-identical.

Prints {\"dst\":...,\"frames\":...,\"sample_rate\":...,\"channels\":...}.

OPTIONS:
    -h, --help    print this help
";

fn print_json(value: &Value) -> ExitCode {
    match serde_json::to_string(value) {
        Ok(s) => {
            println!("{s}");
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("json failed: {e}");
            ExitCode::FAILURE
        }
    }
}

fn fail(prefix: &str, err: impl std::fmt::Display) -> ExitCode {
    eprintln!("{prefix}: {err}");
    ExitCode::FAILURE
}

fn usage(msg: &str, hint: &str) -> ExitCode {
    eprintln!("{msg}{hint}");
    ExitCode::from(2)
}

/// Entrypoint for `carma wav ...`.
pub fn wav(mut args: impl Iterator<Item = String>) -> ExitCode {
    const HINT: &str = "\n\ntry 'carma wav --help' for usage";
    let Some(sub) = args.next() else {
        return usage("missing wav subcommand", HINT);
    };
    match sub.as_str() {
        "apply" => wav_apply(args),
        "--help" | "-h" => {
            println!("{WAV_HELP}");
            ExitCode::SUCCESS
        }
        other => usage(&format!("unknown wav subcommand: {other}"), HINT),
    }
}

fn wav_apply(args: impl Iterator<Item = String>) -> ExitCode {
    const HINT: &str = "\n\ntry 'carma wav apply --help' for usage";
    let mut positional: Vec<String> = Vec::new();
    for arg in args {
        match arg.as_str() {
            "--help" | "-h" => {
                println!("{WAV_APPLY_HELP}");
                return ExitCode::SUCCESS;
            }
            other if other.starts_with('-') => {
                return usage(&format!("unknown option: {other}"), HINT);
            }
            other => positional.push(other.to_string()),
        }
    }
    if positional.len() != 3 {
        return usage("wav apply needs <src> <dst> <ops.json>", HINT);
    }
    match wav::apply_ops(
        Path::new(&positional[0]),
        Path::new(&positional[1]),
        Path::new(&positional[2]),
    ) {
        Ok(summary) => print_json(&json!({
            "dst": summary.dst.display().to_string(),
            "frames": summary.frames,
            "sample_rate": summary.sample_rate,
            "channels": summary.channels,
        })),
        Err(e) => fail("wav apply failed", e),
    }
}

/// Shared help lookup for `carma help wav [apply]`.
pub fn help_page(topic: &str) -> Option<&'static str> {
    match topic {
        "wav" => Some(WAV_HELP),
        "wav_apply" => Some(WAV_APPLY_HELP),
        _ => None,
    }
}
