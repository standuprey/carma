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
    carma devices                              list input/output devices as JSON
    carma create <path> <name>                 scaffold a new project
    carma record -d <device> [-o <out.wav>]    record from a capture device until Ctrl-C
    carma config get [--config <file>] [<path>]  read a project JSON value
    carma config set <path> <value> [--config <file>]  write a project JSON value

OPTIONS:
    -d, --device <device>   capture device to record from (required)
    -o, --output <out.wav>  output file (default: out.wav)
    -c, --config <file>     project file to read/write (default: project.json)
";

fn main() -> ExitCode {
    let mut args = std::env::args().skip(1);
    let Some(cmd) = args.next() else {
        println!("{USAGE}");
        return ExitCode::SUCCESS;
    };

    match cmd.as_str() {
        "devices" => devices(),
        "create" => create(args),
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

/// Prints the input/output device surface as one JSON array, e.g.
/// `[{"name":"Headphones","direction":"output","hardware_channels":[1,2]}]`.
fn devices() -> ExitCode {
    match CarmaEngine::devices_json() {
        Ok(list) => {
            println!("{}", serde_json::to_string(&list).unwrap_or_default());
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("failed to list devices: {e}");
            ExitCode::FAILURE
        }
    }
}

/// `carma create <path> <name>`: scaffolds `<path>/<slug>/project.json` and
/// prints the created file's path.
fn create(mut args: impl Iterator<Item = String>) -> ExitCode {
    let base = match args.next() {
        Some(v) => PathBuf::from(v),
        None => {
            eprintln!("missing project path for create\n\n{USAGE}");
            return ExitCode::from(2);
        }
    };
    let name = match args.next() {
        Some(v) => v,
        None => {
            eprintln!("missing project name for create\n\n{USAGE}");
            return ExitCode::from(2);
        }
    };
    if let Some(extra) = args.next() {
        eprintln!("unexpected extra argument: {extra}\n\n{USAGE}");
        return ExitCode::from(2);
    }

    match CarmaEngine::create_project(&base, &name) {
        Ok(path) => {
            println!("{}", path.display());
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("create failed: {e}");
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

/// Dispatches `carma config get|set`, sharing the `-c/--config` override
/// (default `./project.json`). Both subcommands error when the file is absent.
fn config(mut args: impl Iterator<Item = String>) -> ExitCode {
    let Some(sub) = args.next() else {
        eprintln!("missing config subcommand (get|set)\n\n{USAGE}");
        return ExitCode::from(2);
    };
    match sub.as_str() {
        "get" => config_get(args),
        "set" => config_set(args),
        other => {
            eprintln!("unknown config subcommand: {other}\n\n{USAGE}");
            ExitCode::from(2)
        }
    }
}

fn config_get(args: impl Iterator<Item = String>) -> ExitCode {
    let (file, positionals) = match split_config_args(args) {
        Ok(p) => p,
        Err(code) => return code,
    };
    if positionals.len() > 1 {
        eprintln!("unexpected extra argument: {}\n\n{USAGE}", positionals[1]);
        return ExitCode::from(2);
    }
    let path = positionals.into_iter().next();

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

/// Splits a config subcommand's arguments into the `-c/--config` file override
/// and the positional arguments, stopping on the first parsing error.
fn split_config_args(
    args: impl Iterator<Item = String>,
) -> Result<(PathBuf, Vec<String>), ExitCode> {
    let mut file = PathBuf::from("project.json");
    let mut positionals = Vec::new();
    let mut items: Vec<String> = args.collect();
    let mut it = items.drain(..);
    while let Some(arg) = it.next() {
        match handle_config_opt(|v| file = PathBuf::from(v), &arg, &mut it) {
            ConfigTok::Exit(code) => return Err(code),
            ConfigTok::Option => continue,
            ConfigTok::Positional => positionals.push(arg),
        }
    }
    Ok((file, positionals))
}

/// How a shared config argument is classified while parsing `get`/`set`.
#[derive(Debug, Clone, Copy)]
enum ConfigTok {
    /// This option should end the command now (`--help`) or is an error.
    Exit(ExitCode),
    /// The argument was a `-c/--config` flag and must not become a positional.
    Option,
    /// The argument is a positional the caller should handle.
    Positional,
}

/// Classifies one shared config option (`-c/--config`, `--help`) from a
/// collected argument iterator, consuming a `--config` value when present.
fn handle_config_opt(
    mut on_file: impl FnMut(String),
    arg: &str,
    it: &mut impl Iterator<Item = String>,
) -> ConfigTok {
    match arg {
        "-c" | "--config" => match it.next() {
            Some(v) => {
                on_file(v);
                ConfigTok::Option
            }
            None => {
                eprintln!("missing value for {arg}\n\n{USAGE}");
                ConfigTok::Exit(ExitCode::from(2))
            }
        },
        "--help" | "-h" => {
            println!("{USAGE}");
            ConfigTok::Exit(ExitCode::SUCCESS)
        }
        other if other.starts_with('-') => {
            eprintln!("unknown option: {other}\n\n{USAGE}");
            ConfigTok::Exit(ExitCode::from(2))
        }
        _ => ConfigTok::Positional,
    }
}

/// `carma config set <path> <value> [--config <file>]`: parses `<value>` as
/// JSON and writes it at dot+index `path`, persisting the change. A value that
/// is not valid JSON is rejected.
fn config_set(args: impl Iterator<Item = String>) -> ExitCode {
    let (file, positionals) = match split_config_args(args) {
        Ok(p) => p,
        Err(code) => return code,
    };
    let mut positionals = positionals.into_iter();
    let path = positionals.next();
    let value = positionals.next();
    if let Some(extra) = positionals.next() {
        eprintln!("unexpected extra argument: {extra}\n\n{USAGE}");
        return ExitCode::from(2);
    }
    let Some(path) = path else {
        eprintln!("missing path for config set\n\n{USAGE}");
        return ExitCode::from(2);
    };
    let Some(value) = value else {
        eprintln!("missing value for config set\n\n{USAGE}");
        return ExitCode::from(2);
    };

    let engine = CarmaEngine::new();
    match engine.config_set(&file, &path, &value) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("failed to write config: {e}");
            ExitCode::FAILURE
        }
    }
}
