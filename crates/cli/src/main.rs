//! `carma` command-line front end. Parses `devices` and `record -d <device>`,
//! drives the engine facade and prints the result. It never reaches into
//! clock, audio-io or recorder directly.

use std::path::PathBuf;
use std::process::ExitCode;

use engine::CarmaEngine;
use interfaces::{Engine, SAMPLE_RATE};

const USAGE: &str = "\
carma — modular audio recorder

USAGE:
    carma devices                              list available capture devices
    carma record -d <device> [-o <out.wav>]    record from a capture device until Ctrl-C
    carma config get [--config <file>] [<path>] read a project JSON value

OPTIONS:
    -d, --device <device>   capture device to record from (required)
    -o, --output <out.wav>  output file (default: out.wav)
    -c, --config <file>     project file to read (default: project.json)
";

fn main() -> ExitCode {
    let mut args = std::env::args().skip(1);
    let Some(cmd) = args.next() else {
        println!("{USAGE}");
        return ExitCode::SUCCESS;
    };

    match cmd.as_str() {
        "devices" => devices(),
        "record" => record(args),
        "config" => config(args),
        "--help" | "-h" | "help" => {
            println!("{USAGE}");
            ExitCode::SUCCESS
        }
        other => {
            eprintln!("unknown command: {other}\n\n{USAGE}");
            ExitCode::from(2)
        }
    }
}

/// Lists available capture devices and prints their friendly descriptions.
fn devices() -> ExitCode {
    match CarmaEngine::list_devices() {
        Ok(devices) => {
            if devices.is_empty() {
                println!("(no capture devices found)");
                return ExitCode::SUCCESS;
            }
            for device in &devices {
                println!("{}", device.description);
            }
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("failed to list devices: {e}");
            ExitCode::FAILURE
        }
    }
}

fn record(mut args: impl Iterator<Item = String>) -> ExitCode {
    let mut out = PathBuf::from("out.wav");
    let mut device: Option<String> = None;
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-d" | "--device" => match args.next() {
                Some(v) => device = Some(v),
                None => {
                    eprintln!("missing value for {arg}\n\n{USAGE}");
                    return ExitCode::from(2);
                }
            },
            "-o" | "--output" | "--out" => match args.next() {
                Some(v) => out = PathBuf::from(v),
                None => {
                    eprintln!("missing value for {arg}\n\n{USAGE}");
                    return ExitCode::from(2);
                }
            },
            "--help" | "-h" => {
                println!("{USAGE}");
                return ExitCode::SUCCESS;
            }
            other => {
                eprintln!("unknown option: {other}\n\n{USAGE}");
                return ExitCode::from(2);
            }
        }
    }

    let Some(selector) = device else {
        eprintln!("missing required device: -d <device>\n\n{USAGE}");
        return ExitCode::from(2);
    };

    // Test-only capture hook: records from the built-in fake source so the
    // CLI's interruption/robustness is testable without hardware or a
    // PipeWire daemon. Never the default.
    let fake_capture = match std::env::var("CARMA_CAPTURE") {
        Ok(v) if v == "fake" => true,
        Ok(other) => {
            eprintln!("unknown CARMA_CAPTURE value: {other}");
            return ExitCode::from(2);
        }
        Err(_) => false,
    };

    let mut engine = if fake_capture {
        eprintln!("note: using built-in test capture source (CARMA_CAPTURE=fake)");
        CarmaEngine::new()
    } else {
        let device = match CarmaEngine::find_capture_device(&selector) {
            Ok(Some(d)) => d,
            Ok(None) => {
                eprintln!("no capture device matches: {selector}");
                return ExitCode::FAILURE;
            }
            Err(e) => {
                eprintln!("failed to look up device: {e}");
                return ExitCode::FAILURE;
            }
        };
        match CarmaEngine::for_device(device) {
            Ok(e) => e,
            Err(err) => {
                eprintln!("failed to open device: {err}");
                return ExitCode::FAILURE;
            }
        }
    };

    println!(
        "recording from {} to {} — press Ctrl-C to stop\n",
        selector,
        out.display()
    );

    if let Err(e) = engine.record_until_signal(&out) {
        // A write error/disk-full mid-take: the partial file was finalized,
        // but the take did not complete, so this is a failure.
        eprintln!("recording failed: {e}");
        return ExitCode::FAILURE;
    }

    let status = engine.status();
    println!(
        "wrote {} frames ({}s stereo {}Hz 24-bit) to {}",
        status.written_frames,
        status.written_frames as f64 / SAMPLE_RATE as f64,
        SAMPLE_RATE,
        out.display()
    );
    ExitCode::SUCCESS
}

/// `carma config get [--config <file>] [<path>]`: reads a value out of a
/// project JSON file at a dot+index path (e.g. `tempo[0].bpm`), or the whole
/// document when no path is given. Runs against `project.json` in the current
/// directory unless `--config` overrides the file.
fn config(mut args: impl Iterator<Item = String>) -> ExitCode {
    let Some(sub) = args.next() else {
        eprintln!("missing config subcommand (get)\n\n{USAGE}");
        return ExitCode::from(2);
    };
    if sub != "get" {
        eprintln!("unknown config subcommand: {sub}\n\n{USAGE}");
        return ExitCode::from(2);
    }

    let mut file = PathBuf::from("project.json");
    let mut path: Option<String> = None;
    let mut positional_done = false;
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-c" | "--config" => match args.next() {
                Some(v) => file = PathBuf::from(v),
                None => {
                    eprintln!("missing value for {arg}\n\n{USAGE}");
                    return ExitCode::from(2);
                }
            },
            "--help" | "-h" => {
                println!("{USAGE}");
                return ExitCode::SUCCESS;
            }
            other if other.starts_with('-') => {
                eprintln!("unknown option: {other}\n\n{USAGE}");
                return ExitCode::from(2);
            }
            other if !positional_done => {
                path = Some(other.to_string());
                positional_done = true;
            }
            other => {
                eprintln!("unexpected extra argument: {other}\n\n{USAGE}");
                return ExitCode::from(2);
            }
        }
    }

    let engine = CarmaEngine::new();
    match engine.config_get(&file, path.as_deref()) {
        Ok(Some(value)) => {
            println!("{value}");
            ExitCode::SUCCESS
        }
        Ok(None) => {
            let p = path.as_deref().unwrap_or_default();
            eprintln!("config path not found: {p}");
            ExitCode::FAILURE
        }
        Err(e) => {
            eprintln!("failed to read config: {e}");
            ExitCode::FAILURE
        }
    }
}
