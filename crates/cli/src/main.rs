//! `carma` command-line front end. Parses `devices`, `create`, `config` and
//! `record` (which runs inside a project), drives the engine facade and prints
//! the result. It never reaches into clock, audio-io or recorder directly.

use std::path::PathBuf;
use std::process::ExitCode;

use engine::CarmaEngine;
use interfaces::{Engine, SAMPLE_RATE};

const USAGE: &str = "\
carma — modular audio recorder

USAGE:
    carma devices                              list input/output devices as JSON
    carma create <path> <name>                 scaffold a new project
    carma record [-p <input_port_id>] [-o <out.wav>] [-c <project.json>]
                                               record a take inside a project until Ctrl-C
    carma metronome [--bpm <bpm>] [--bars <bars>] [-c <project.json>]
                                               play the click to metronome.output.port until Ctrl-C
    carma config get [--config <file>] [<path>]  read a project JSON value
    carma config set <path> <value> [--config <file>]  write a project JSON value

OPTIONS:
    -p, --port <input_port_id>  input port to capture from (default: first ports.inputs)
    -o, --output <out.wav>      output file (default: <project>/media/take_<timestamp>.wav)
    --bpm <bpm>                 metronome tempo override (default: tempo[0].bpm)
    --bars <bars>               stop after this many whole bars (default: until Ctrl-C)
    -c, --config <file>         project file to read/write (default: project.json)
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
        "metronome" => metronome(args),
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
    let mut port: Option<String> = None;
    let mut out: Option<PathBuf> = None;
    let mut config_path = PathBuf::from("project.json");
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-p" | "--port" => match args.next() {
                Some(v) => port = Some(v),
                None => {
                    eprintln!("missing value for {arg}\n\n{USAGE}");
                    return ExitCode::from(2);
                }
            },
            "-o" | "--output" | "--out" => match args.next() {
                Some(v) => out = Some(PathBuf::from(v)),
                None => {
                    eprintln!("missing value for {arg}\n\n{USAGE}");
                    return ExitCode::from(2);
                }
            },
            "-c" | "--config" => match args.next() {
                Some(v) => config_path = PathBuf::from(v),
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

    // Test-only capture hook: records from the built-in fake source and sink
    // so the CLI's project-record scenarios run without hardware or a PipeWire
    // daemon. Port routing still validates against the project file. Never the
    // default.
    let fake_capture = match std::env::var("CARMA_CAPTURE") {
        Ok(v) if v == "fake" => true,
        Ok(other) => {
            eprintln!("unknown CARMA_CAPTURE value: {other}");
            return ExitCode::from(2);
        }
        Err(_) => false,
    };

    let plan =
        match CarmaEngine::plan_record(&config_path, port.as_deref(), out.as_deref(), fake_capture)
        {
            Ok(p) => p,
            Err(e) => {
                eprintln!("record failed: {e}");
                return ExitCode::FAILURE;
            }
        };
    let out = plan.out_path.clone();
    let input_name = plan.input_port_name.clone();
    let beat_period = plan.beat_period;
    let numerator = plan.numerator;
    let mut engine = plan.engine;

    println!(
        "recording from {} to {} — press Ctrl-C to stop\n",
        input_name,
        out.display()
    );

    // Live per-beat indicator: `.` for other beats, `|` for the downbeat once
    // recording has started, and `\` for the downbeat still inside the
    // count-off pre-roll, so it is visually obvious when the count-off ends and
    // the take begins. Flushed with no newline. Only active when the metronome
    // is engaged. (`in_count_off` marks the count-off phase.)
    let per_beat: Option<Box<dyn FnMut(bool, bool) + Send>> = if beat_period > 0 {
        use std::io::Write;
        Some(Box::new(|downbeat, in_count_off| {
            let mut stdout = std::io::stdout().lock();
            let glyph = if downbeat {
                if in_count_off {
                    "\\"
                } else {
                    "|"
                }
            } else {
                "."
            };
            let _ = write!(stdout, "{glyph}");
            let _ = stdout.flush();
        }))
    } else {
        None
    };

    if let Err(e) = engine.record_with_metronome(&out, beat_period, numerator, per_beat) {
        // A write error/disk-full mid-take: the partial file was finalized,
        // but the take did not complete, so this is a failure.
        println!();
        eprintln!("recording failed: {e}");
        return ExitCode::FAILURE;
    }

    println!();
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

/// `carma metronome [--bpm <bpm>] [--bars <bars>] [-c <project.json>]`: plays
/// the metronome click to the project's resolved `metronome.output.port`
/// output with no recording, until Ctrl-C or `--bars` whole bars. Reuses the
/// `-c/--config` override (default `./project.json`) and fails fast like
/// `record` on a bad project file or an unresolved output port.
fn metronome(mut args: impl Iterator<Item = String>) -> ExitCode {
    let mut config_path = PathBuf::from("project.json");
    let mut bpm: Option<f64> = None;
    let mut bars: Option<u64> = None;
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-c" | "--config" => match args.next() {
                Some(v) => config_path = PathBuf::from(v),
                None => {
                    eprintln!("missing value for {arg}\n\n{USAGE}");
                    return ExitCode::from(2);
                }
            },
            "--bpm" => match args.next() {
                Some(v) => match v.parse::<f64>() {
                    Ok(n) if n > 0.0 => bpm = Some(n),
                    _ => {
                        eprintln!("invalid --bpm value: {v}\n\n{USAGE}");
                        return ExitCode::from(2);
                    }
                },
                None => {
                    eprintln!("missing value for {arg}\n\n{USAGE}");
                    return ExitCode::from(2);
                }
            },
            "--bars" => match args.next() {
                Some(v) => match v.parse::<u64>() {
                    Ok(n) if n >= 1 => bars = Some(n),
                    _ => {
                        eprintln!("invalid --bars value: {v}\n\n{USAGE}");
                        return ExitCode::from(2);
                    }
                },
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

    // Test-only capture hook, shared with `record`: swaps every device for the
    // fake surface so the standalone-metronome scenarios run without hardware
    // or a PipeWire daemon. Never the default.
    let fake_capture = match std::env::var("CARMA_CAPTURE") {
        Ok(v) if v == "fake" => true,
        Ok(other) => {
            eprintln!("unknown CARMA_CAPTURE value: {other}");
            return ExitCode::from(2);
        }
        Err(_) => false,
    };

    let plan = match CarmaEngine::plan_metronome(&config_path, bpm, fake_capture) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("metronome failed: {e}");
            return ExitCode::FAILURE;
        }
    };
    let mut engine = plan.engine;
    let line = plan.line;

    println!("metronome — playing to the routed output port, press Ctrl-C to stop\n");

    // Live per-beat indicator: `.` for other beats, `|` for the downbeat. No
    // count-off distinction: a standalone metronome has no recording phase.
    // Flushed with no newline.
    let per_beat: Option<Box<dyn FnMut(bool, bool) + Send>> = {
        use std::io::Write;
        Some(Box::new(|downbeat, _in_count_off| {
            let mut stdout = std::io::stdout().lock();
            let glyph = if downbeat { "|" } else { "." };
            let _ = write!(stdout, "{glyph}");
            let _ = stdout.flush();
        }))
    };

    if let Err(e) = engine.run_metronome(line, bars, per_beat) {
        println!();
        eprintln!("metronome failed: {e}");
        return ExitCode::FAILURE;
    }
    println!();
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

    match config::get_value(&file, path.as_deref()) {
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

    match config::set_value(&file, &path, &value) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("failed to write config: {e}");
            ExitCode::FAILURE
        }
    }
}
