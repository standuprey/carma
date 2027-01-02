//! Global library commands: `carma audio`, `carma sound`, `carma soundbank`.
//! Arguments and output stay here; catalog/validation/atomic writes live in
//! `config::library` and media conversion in `import`.

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use config::library::{
    self, load_audios, load_soundbanks, load_sounds, BankType, MediaUpdate, NoteChange,
};
use serde_json::{json, Value};

const AUDIO_HELP: &str = "\
carma audio — manage global audio files and split audio by bars

USAGE:
    carma audio add <name> <file> [--id <id>]
    carma audio set <id> [--name <name>] [--file <wav>]
    carma audio split <input> [--bar <n>] [--bpm <bpm>]
    carma audio list
    carma audio show <id>
    carma audio remove <id>

Audios live in $CARMA_DATA_DIR/lib/audios/ (default ~/.carma) with
audios.json. add converts or copies <file> to 48 kHz / 24-bit PCM WAV beside
the catalog, preserving the file stem with -1/-2 dedup. split cuts a 48 kHz
WAV at bar boundaries: standalone it writes <stem>_bar_x.wav (single bar) or
<stem>_bar_x_to_y.wav (multi-bar) beside the input; project-local bass takes are written by `carma project_audio split`.
Outputs are compact JSON.
";

const AUDIO_SPLIT_HELP: &str = "\
carma audio split — split a standalone WAV into per-bar slices

USAGE:
    carma audio split <input> [--bar <n>] [--bpm <bpm>]

Splits a 48 kHz mono/stereo WAV into slices spanning <n> bars each (default
1), final partial bar included, and never modifies <input>. The grid is
fixed 4/4 at 120 BPM (override with --bpm), and slices are written beside the
input as <stem>_bar_x_to_y.wav (1-based inclusive); existing targets are
refused. Prints {\"files\":[...]}. Project-local bass takes use
`carma project_audio split`.

OPTIONS:
    --bar <n>             bars per slice (positive integer, default 1)
    --bpm <bpm>           standalone tempo override (positive, default 120)
    -h, --help            print this help
";

const PROJECT_AUDIO_HELP: &str = "\
carma project_audio — manage project-local audio sources

USAGE:
    carma project_audio list [-c <project.json>]
    carma project_audio show <id> [-c <project.json>]
    carma project_audio remove <id> [-c <project.json>]
    carma project_audio link <audio-id> [-c <project.json>]
    carma project_audio split <input> [--bar <n>] [-c <project.json>]

Project-local sources live in the project document's sources[] entries:
bass takes (kind \"bass_take\", written under media/bass/ by split), recorded
takes, and {id, audio} references to the global audio library. Outputs are
compact JSON. `carma project_audio split` writes project-local bass takes;
standalone slicing stays on `carma audio split`.
";

const PROJECT_AUDIO_LIST_HELP: &str = "\
carma project_audio list — print project sources as JSON

USAGE:
    carma project_audio list [-c <project.json>]

Prints {\"sources\":[...]} containing every project-local sources[] entry in
document order.

OPTIONS:
    -c, --config <file>   project file (default: project.json)
    -h, --help            print this help
";

const PROJECT_AUDIO_SHOW_HELP: &str = "\
carma project_audio show — print one project source as JSON

USAGE:
    carma project_audio show <id> [-c <project.json>]

Prints the matching sources[] entry, or fails naming the unknown id.

OPTIONS:
    -c, --config <file>   project file (default: project.json)
    -h, --help            print this help
";

const PROJECT_AUDIO_REMOVE_HELP: &str = "\
carma project_audio remove — remove one project source

USAGE:
    carma project_audio remove <id> [-c <project.json>]

Removes one project-local sources[] entry and its local WAV when it owns a
project-relative file; global library audios are never touched. Prints
{\"removed\":\"<id>\"}.

OPTIONS:
    -c, --config <file>   project file (default: project.json)
    -h, --help            print this help
";

const PROJECT_AUDIO_LINK_HELP: &str = "\
carma project_audio link — reference a global audio from a project

USAGE:
    carma project_audio link <audio-id> [-c <project.json>]

Checks the global audio library, appends a {\"id\":..., \"audio\":<audio-id>}
sources[] entry with a deduped local id, and prints that entry.

OPTIONS:
    -c, --config <file>   project file (default: project.json)
    -h, --help            print this help
";

const PROJECT_AUDIO_SPLIT_HELP: &str = "\
carma project_audio split — split audio into project-local bass takes

USAGE:
    carma project_audio split <input> [--bar <n>] [-c <project.json>]

Splits a 48 kHz WAV path or global audio id into per-bar slices using the
project tempo/meter maps, writing
<project>/media/bass/<date>_take_<index>_bar_x.wav (or
<date>_take_<index>_bar_x_to_y.wav for multi-bar slices) and registering
project-local bass-take sources in sources[]. Project scope is required;
use `carma audio split` for standalone files beside the input. Prints
{\"sources\":[...]}.

OPTIONS:
    --bar <n>             bars per slice (positive integer, default 1)
    -c, --config <file>   project file (default: project.json)
    -h, --help            print this help
";

const SOUND_HELP: &str = "\
carma sound — manage global playable sounds

USAGE:
    carma sound add <name> <file> [--id <id>] [--gain <g>] [--note <0..127>]
    carma sound set <id> [--name <name>] [--gain <g>] [--note <0..127> | --clear-note] [--file <wav>]
    carma sound chop <audio-id> <name> --start <frame> --end <frame> [--id <sound-id>]
    carma sound list
    carma sound show <id>
    carma sound remove <id>

Sounds live in $CARMA_DATA_DIR/lib/sounds/ with sounds.json and own their WAV
files. gain is 0.0..=4.0 (default 1.0); note is an optional native MIDI pitch.
chop cuts a frame region of a global 48 kHz audio into a new sound WAV under
lib/sounds/ (source unchanged). Removing a sound prunes its key assignments
from every global soundbank and reports them. Outputs are compact JSON.
";

const SOUND_CHOP_HELP: &str = "\
carma sound chop — cut a region of a global audio into a new sound

USAGE:
    carma sound chop <audio-id> <name> --start <frame> --end <frame> [--id <sound-id>]

Reads the global 48 kHz audio <audio-id>, requires 0 <= start < end <= frames,
writes the exact frame region as a new 48 kHz/24-bit PCM WAV under
lib/sounds/ (basename dedup, never in place) and registers a global sound
with gain 1.0 and no note. The source audio and catalog are untouched;
invalid audio/region fails with no side effects. Prints the new sound JSON.

OPTIONS:
    --start <frame>      first frame of the region (inclusive)
    --end <frame>        frame after the region (exclusive)
    --id <sound-id>      explicit sound id (default: slugified name)
    -h, --help           print this help
";

const SOUNDBANK_HELP: &str = "\
carma soundbank — manage global soundbanks

USAGE:
    carma soundbank add <name> --type drum|pad [--id <id>] [--color <token>]
    carma soundbank set <id> [--name <name>] [--type drum|pad] [--color <token>]
    carma soundbank duplicate <id> [--name <name>] [--new-id <id>]
    carma soundbank remove <id>
    carma soundbank list
    carma soundbank show <id>
    carma soundbank assign <bank> <key> <sound> [--gain <g>]
    carma soundbank unassign <bank> <key>
    carma soundbank plugin add|remove|enable|disable|refresh ...

Soundbanks live in $CARMA_DATA_DIR/lib/soundbanks/soundbanks.json. Drum banks
allow distinct sounds per key with per-key plugin chains; Pad banks pitch one
sound with one global plugin chain. Outputs are compact JSON.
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

fn take_value(
    arg: &str,
    args: &mut impl Iterator<Item = String>,
    hint: &str,
) -> Result<String, ExitCode> {
    args.next()
        .ok_or_else(|| usage(&format!("missing value for {arg}"), hint))
}

/// Entrypoint for `carma audio ...`.
pub fn audio(mut args: impl Iterator<Item = String>) -> ExitCode {
    let hint = "\n\ntry 'carma audio --help' for usage";
    let Some(sub) = args.next() else {
        return usage("missing audio subcommand", hint);
    };
    match sub.as_str() {
        "add" => audio_add(args),
        "set" => audio_set(args),
        "split" => audio_split(args),
        "list" => {
            if let Some(extra) = args.next() {
                return usage(&format!("unexpected argument: {extra}"), hint);
            }
            match load_audios() {
                Ok(entries) => {
                    let list: Vec<Value> = entries.iter().map(|e| e.to_value()).collect();
                    print_json(&json!({ "audios": list }))
                }
                Err(e) => fail("audio list failed", e),
            }
        }
        "show" => {
            let Some(id) = args.next() else {
                return usage("audio show needs an id", hint);
            };
            match library::get_audio(&id) {
                Ok(entry) => print_json(&entry.to_value()),
                Err(e) => fail("audio show failed", e),
            }
        }
        "remove" => {
            let Some(id) = args.next() else {
                return usage("audio remove needs an id", hint);
            };
            match library::remove_audio(&id) {
                Ok(removed) => print_json(&json!({ "removed": removed.id })),
                Err(e) => fail("audio remove failed", e),
            }
        }
        "--help" | "-h" => {
            println!("{AUDIO_HELP}");
            ExitCode::SUCCESS
        }
        other => usage(&format!("unknown audio subcommand: {other}"), hint),
    }
}

fn audio_add(mut args: impl Iterator<Item = String>) -> ExitCode {
    let hint = "\n\ntry 'carma audio --help' for usage";
    let mut id: Option<String> = None;
    let mut positional: Vec<String> = Vec::new();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--id" => match take_value(&arg, &mut args, hint) {
                Ok(v) => id = Some(v),
                Err(c) => return c,
            },
            "--help" | "-h" => {
                println!("{AUDIO_HELP}");
                return ExitCode::SUCCESS;
            }
            other if other.starts_with('-') => {
                return usage(&format!("unknown option: {other}"), hint)
            }
            other => positional.push(other.to_string()),
        }
    }
    if positional.len() != 2 {
        return usage("audio add needs <name> <file>", hint);
    }
    let (name, file) = (&positional[0], PathBuf::from(&positional[1]));
    match import::add_audio(name, &file, id.as_deref()) {
        Ok((entry, _)) => print_json(&entry.to_value()),
        Err(e) => fail("audio add failed", e),
    }
}

static STAGE_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Validates a replacement WAV and copies it to a hidden staging file beside
/// the target catalog media so the swap stays same-filesystem and atomic.
fn stage_replacement(input: &Path, dir: &Path) -> Result<(PathBuf, library::LibraryFacts), String> {
    let wav = wav::parse_wav(input)?;
    wav::validate_coding(input, &wav)?;
    if wav.sample_rate != interfaces::SAMPLE_RATE || !(wav.channels == 1 || wav.channels == 2) {
        return Err(format!(
            "{} must be a 48 kHz mono or stereo WAV",
            input.display()
        ));
    }
    let bytes_per_sample = u64::from(wav.bits / 8);
    let bytes_per_frame = u64::from(wav.channels) * bytes_per_sample;
    if bytes_per_frame == 0 || wav.data_bytes % bytes_per_frame != 0 {
        return Err(format!("{} has truncated sample data", input.display()));
    }
    std::fs::create_dir_all(dir)
        .map_err(|e| format!("create catalog dir {}: {e}", dir.display()))?;
    let seq = STAGE_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let temp = dir.join(format!(".incoming.{}.{seq}.wav", std::process::id()));
    if let Err(e) = std::fs::copy(input, &temp) {
        let _ = std::fs::remove_file(&temp);
        return Err(format!("cannot read {}: {e}", input.display()));
    }
    if let Err(e) = std::fs::File::open(&temp).and_then(|f| f.sync_all()) {
        let _ = std::fs::remove_file(&temp);
        return Err(format!("sync {}: {e}", temp.display()));
    }
    Ok((
        temp.clone(),
        library::LibraryFacts {
            sample_rate: wav.sample_rate,
            channels: wav.channels,
            frames: wav.data_bytes / bytes_per_frame,
        },
    ))
}

fn audio_set(mut args: impl Iterator<Item = String>) -> ExitCode {
    const HINT: &str = "\n\ntry 'carma audio --help' for usage";
    let mut id: Option<String> = None;
    let mut name: Option<String> = None;
    let mut file: Option<PathBuf> = None;
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--name" => match take_value(&arg, &mut args, HINT) {
                Ok(v) => name = Some(v),
                Err(c) => return c,
            },
            "--file" => match take_value(&arg, &mut args, HINT) {
                Ok(v) => file = Some(PathBuf::from(v)),
                Err(c) => return c,
            },
            "--help" | "-h" => {
                println!("{AUDIO_HELP}");
                return ExitCode::SUCCESS;
            }
            other if other.starts_with('-') => {
                return usage(&format!("unknown option: {other}"), HINT)
            }
            other => {
                if id.is_some() {
                    return usage(&format!("unexpected argument: {other}"), HINT);
                }
                id = Some(other.to_string());
            }
        }
    }
    let Some(id) = id else {
        return usage("audio set needs an id", HINT);
    };
    let staged = match file {
        Some(path) => match stage_replacement(&path, &config::audios_dir()) {
            Ok(staged) => Some(staged),
            Err(e) => return fail("audio set failed", e),
        },
        None => None,
    };
    let media = staged.as_ref().map(|(path, facts)| MediaUpdate {
        staged: path.as_path(),
        facts: *facts,
    });
    match library::set_audio(&id, name.as_deref(), media) {
        Ok(entry) => print_json(&entry.to_value()),
        Err(e) => {
            if let Some((path, _)) = staged {
                let _ = std::fs::remove_file(path);
            }
            fail("audio set failed", e)
        }
    }
}

/// Entrypoint for `carma sound ...`.
pub fn sound(mut args: impl Iterator<Item = String>) -> ExitCode {
    let hint = "\n\ntry 'carma sound --help' for usage";
    let Some(sub) = args.next() else {
        return usage("missing sound subcommand", hint);
    };
    match sub.as_str() {
        "add" => sound_add(args),
        "set" => sound_set(args),
        "chop" => sound_chop(args),
        "list" => {
            if let Some(extra) = args.next() {
                return usage(&format!("unexpected argument: {extra}"), hint);
            }
            match load_sounds() {
                Ok(entries) => {
                    let list: Vec<Value> = entries.iter().map(|e| e.to_value()).collect();
                    print_json(&json!({ "sounds": list }))
                }
                Err(e) => fail("sound list failed", e),
            }
        }
        "show" => {
            let Some(id) = args.next() else {
                return usage("sound show needs an id", hint);
            };
            match library::get_sound(&id) {
                Ok(entry) => print_json(&entry.to_value()),
                Err(e) => fail("sound show failed", e),
            }
        }
        "remove" => {
            let Some(id) = args.next() else {
                return usage("sound remove needs an id", hint);
            };
            match library::remove_sound(&id) {
                Ok(result) => {
                    let pruned: Vec<Value> = result
                        .pruned
                        .iter()
                        .map(|p| json!({ "bank": p.bank, "keys": p.keys }))
                        .collect();
                    print_json(&json!({ "removed": result.removed.id, "pruned": pruned }))
                }
                Err(e) => fail("sound remove failed", e),
            }
        }
        "--help" | "-h" => {
            println!("{SOUND_HELP}");
            ExitCode::SUCCESS
        }
        other => usage(&format!("unknown sound subcommand: {other}"), hint),
    }
}

fn parse_gain(v: &str, hint: &str) -> Result<f64, ExitCode> {
    match v.parse::<f64>() {
        Ok(g) if g.is_finite() && (0.0..=4.0).contains(&g) => Ok(g),
        _ => Err(usage(
            &format!("--gain must be a finite number in 0.0..=4.0, got {v}"),
            hint,
        )),
    }
}

fn parse_note(v: &str, hint: &str) -> Result<u8, ExitCode> {
    match v.parse::<u8>() {
        Ok(n) if n <= 127 => Ok(n),
        _ => Err(usage(
            &format!("--note must be an integer 0..=127, got {v}"),
            hint,
        )),
    }
}

fn sound_add(mut args: impl Iterator<Item = String>) -> ExitCode {
    let hint = "\n\ntry 'carma sound --help' for usage";
    let mut id: Option<String> = None;
    let mut gain = 1.0f64;
    let mut note: Option<u8> = None;
    let mut positional: Vec<String> = Vec::new();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--id" => match take_value(&arg, &mut args, hint) {
                Ok(v) => id = Some(v),
                Err(c) => return c,
            },
            "--gain" => match take_value(&arg, &mut args, hint) {
                Ok(v) => match parse_gain(&v, hint) {
                    Ok(g) => gain = g,
                    Err(c) => return c,
                },
                Err(c) => return c,
            },
            "--note" => match take_value(&arg, &mut args, hint) {
                Ok(v) => match parse_note(&v, hint) {
                    Ok(n) => note = Some(n),
                    Err(c) => return c,
                },
                Err(c) => return c,
            },
            "--help" | "-h" => {
                println!("{SOUND_HELP}");
                return ExitCode::SUCCESS;
            }
            other if other.starts_with('-') => {
                return usage(&format!("unknown option: {other}"), hint)
            }
            other => positional.push(other.to_string()),
        }
    }
    if positional.len() != 2 {
        return usage("sound add needs <name> <file>", hint);
    }
    let (name, file) = (&positional[0], PathBuf::from(&positional[1]));
    match import::add_sound(name, &file, id.as_deref(), gain, note) {
        Ok(entry) => print_json(&entry.to_value()),
        Err(e) => fail("sound add failed", e),
    }
}

fn sound_set(mut args: impl Iterator<Item = String>) -> ExitCode {
    let hint = "\n\ntry 'carma sound --help' for usage";
    let mut id: Option<String> = None;
    let mut name: Option<String> = None;
    let mut gain: Option<f64> = None;
    let mut note = NoteChange::Keep;
    let mut note_flag = false;
    let mut file: Option<PathBuf> = None;
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--name" => match take_value(&arg, &mut args, hint) {
                Ok(v) => name = Some(v),
                Err(c) => return c,
            },
            "--gain" => match take_value(&arg, &mut args, hint) {
                Ok(v) => match parse_gain(&v, hint) {
                    Ok(g) => gain = Some(g),
                    Err(c) => return c,
                },
                Err(c) => return c,
            },
            "--note" => match take_value(&arg, &mut args, hint) {
                Ok(v) => {
                    if note_flag {
                        return usage("--note and --clear-note are mutually exclusive", hint);
                    }
                    note_flag = true;
                    match parse_note(&v, hint) {
                        Ok(n) => note = NoteChange::Set(n),
                        Err(c) => return c,
                    }
                }
                Err(c) => return c,
            },
            "--file" => match take_value(&arg, &mut args, hint) {
                Ok(v) => file = Some(PathBuf::from(v)),
                Err(c) => return c,
            },
            "--clear-note" => {
                if note_flag {
                    return usage("--note and --clear-note are mutually exclusive", hint);
                }
                note_flag = true;
                note = NoteChange::Clear;
            }
            "--help" | "-h" => {
                println!("{SOUND_HELP}");
                return ExitCode::SUCCESS;
            }
            other if other.starts_with('-') => {
                return usage(&format!("unknown option: {other}"), hint)
            }
            other => {
                if id.is_some() {
                    return usage(&format!("unexpected argument: {other}"), hint);
                }
                id = Some(other.to_string());
            }
        }
    }
    let Some(id) = id else {
        return usage("sound set needs an id", hint);
    };
    let staged = match file {
        Some(path) => match stage_replacement(&path, &config::sounds_dir()) {
            Ok(staged) => Some(staged),
            Err(e) => return fail("sound set failed", e),
        },
        None => None,
    };
    let media = staged.as_ref().map(|(path, facts)| MediaUpdate {
        staged: path.as_path(),
        facts: *facts,
    });
    match library::set_sound(&id, name.as_deref(), gain, note, media) {
        Ok(entry) => print_json(&entry.to_value()),
        Err(e) => {
            if let Some((path, _)) = staged {
                let _ = std::fs::remove_file(path);
            }
            fail("sound set failed", e)
        }
    }
}

/// Entrypoint for `carma soundbank ...`.
pub fn soundbank(mut args: impl Iterator<Item = String>) -> ExitCode {
    let hint = "\n\ntry 'carma soundbank --help' for usage";
    let Some(sub) = args.next() else {
        return usage("missing soundbank subcommand", hint);
    };
    match sub.as_str() {
        "add" => soundbank_add(args),
        "set" => soundbank_set(args),
        "duplicate" => soundbank_duplicate(args),
        "remove" => {
            let Some(id) = args.next() else {
                return usage("soundbank remove needs an id", hint);
            };
            match library::remove_soundbank(&id) {
                Ok(entry) => print_json(&json!({ "removed": entry.id })),
                Err(e) => fail("soundbank remove failed", e),
            }
        }
        "list" => {
            if let Some(extra) = args.next() {
                return usage(&format!("unexpected argument: {extra}"), hint);
            }
            match load_soundbanks() {
                Ok(entries) => {
                    let list: Vec<Value> = entries.iter().map(|e| e.to_value()).collect();
                    print_json(&json!({ "soundbanks": list }))
                }
                Err(e) => fail("soundbank list failed", e),
            }
        }
        "show" => {
            let Some(id) = args.next() else {
                return usage("soundbank show needs an id", hint);
            };
            match library::get_soundbank(&id) {
                Ok(entry) => print_json(&entry.to_value()),
                Err(e) => fail("soundbank show failed", e),
            }
        }
        "assign" => soundbank_assign(args),
        "unassign" => soundbank_unassign(args),
        "plugin" => crate::plugincli::soundbank_plugin(args),
        "--help" | "-h" => {
            println!("{SOUNDBANK_HELP}");
            ExitCode::SUCCESS
        }
        other => usage(&format!("unknown soundbank subcommand: {other}"), hint),
    }
}

fn parse_bank_type(v: &str, hint: &str) -> Result<BankType, ExitCode> {
    BankType::parse(v).ok_or_else(|| usage(&format!("--type must be drum or pad, got {v}"), hint))
}

fn parse_key(v: &str, hint: &str) -> Result<u8, ExitCode> {
    match v.parse::<u8>() {
        Ok(n) if n <= 127 => Ok(n),
        _ => Err(usage(
            &format!("key must be an integer 0..=127, got {v}"),
            hint,
        )),
    }
}

fn soundbank_add(mut args: impl Iterator<Item = String>) -> ExitCode {
    let hint = "\n\ntry 'carma soundbank --help' for usage";
    let mut id: Option<String> = None;
    let mut color: Option<String> = None;
    let mut kind: Option<BankType> = None;
    let mut positional: Vec<String> = Vec::new();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--id" => match take_value(&arg, &mut args, hint) {
                Ok(v) => id = Some(v),
                Err(c) => return c,
            },
            "--color" => match take_value(&arg, &mut args, hint) {
                Ok(v) => color = Some(v),
                Err(c) => return c,
            },
            "--type" => match take_value(&arg, &mut args, hint) {
                Ok(v) => match parse_bank_type(&v, hint) {
                    Ok(k) => kind = Some(k),
                    Err(c) => return c,
                },
                Err(c) => return c,
            },
            "--help" | "-h" => {
                println!("{SOUNDBANK_HELP}");
                return ExitCode::SUCCESS;
            }
            other if other.starts_with('-') => {
                return usage(&format!("unknown option: {other}"), hint)
            }
            other => positional.push(other.to_string()),
        }
    }
    if positional.len() != 1 {
        return usage("soundbank add needs a name", hint);
    }
    let Some(kind) = kind else {
        return usage("soundbank add needs --type drum|pad", hint);
    };
    match library::add_soundbank(&positional[0], id.as_deref(), kind, color.as_deref()) {
        Ok(entry) => print_json(&entry.to_value()),
        Err(e) => fail("soundbank add failed", e),
    }
}

fn soundbank_set(mut args: impl Iterator<Item = String>) -> ExitCode {
    let hint = "\n\ntry 'carma soundbank --help' for usage";
    let mut id: Option<String> = None;
    let mut name: Option<String> = None;
    let mut color: Option<String> = None;
    let mut kind: Option<BankType> = None;
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--name" => match take_value(&arg, &mut args, hint) {
                Ok(v) => name = Some(v),
                Err(c) => return c,
            },
            "--color" => match take_value(&arg, &mut args, hint) {
                Ok(v) => color = Some(v),
                Err(c) => return c,
            },
            "--type" => match take_value(&arg, &mut args, hint) {
                Ok(v) => match parse_bank_type(&v, hint) {
                    Ok(k) => kind = Some(k),
                    Err(c) => return c,
                },
                Err(c) => return c,
            },
            "--help" | "-h" => {
                println!("{SOUNDBANK_HELP}");
                return ExitCode::SUCCESS;
            }
            other if other.starts_with('-') => {
                return usage(&format!("unknown option: {other}"), hint)
            }
            other => {
                if id.is_some() {
                    return usage(&format!("unexpected argument: {other}"), hint);
                }
                id = Some(other.to_string());
            }
        }
    }
    let Some(id) = id else {
        return usage("soundbank set needs an id", hint);
    };
    match library::set_soundbank(&id, name.as_deref(), kind, color.as_deref()) {
        Ok(entry) => print_json(&entry.to_value()),
        Err(e) => fail("soundbank set failed", e),
    }
}

fn soundbank_duplicate(mut args: impl Iterator<Item = String>) -> ExitCode {
    let hint = "\n\ntry 'carma soundbank --help' for usage";
    let mut id: Option<String> = None;
    let mut name: Option<String> = None;
    let mut new_id: Option<String> = None;
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--name" => match take_value(&arg, &mut args, hint) {
                Ok(v) => name = Some(v),
                Err(c) => return c,
            },
            "--new-id" => match take_value(&arg, &mut args, hint) {
                Ok(v) => new_id = Some(v),
                Err(c) => return c,
            },
            "--help" | "-h" => {
                println!("{SOUNDBANK_HELP}");
                return ExitCode::SUCCESS;
            }
            other if other.starts_with('-') => {
                return usage(&format!("unknown option: {other}"), hint)
            }
            other => {
                if id.is_some() {
                    return usage(&format!("unexpected argument: {other}"), hint);
                }
                id = Some(other.to_string());
            }
        }
    }
    let Some(id) = id else {
        return usage("soundbank duplicate needs an id", hint);
    };
    match library::duplicate_soundbank(&id, name.as_deref(), new_id.as_deref()) {
        Ok(entry) => print_json(&entry.to_value()),
        Err(e) => fail("soundbank duplicate failed", e),
    }
}

fn soundbank_assign(mut args: impl Iterator<Item = String>) -> ExitCode {
    let hint = "\n\ntry 'carma soundbank --help' for usage";
    let mut gain: Option<f64> = None;
    let mut positional: Vec<String> = Vec::new();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--gain" => match take_value(&arg, &mut args, hint) {
                Ok(v) => match parse_gain(&v, hint) {
                    Ok(g) => gain = Some(g),
                    Err(c) => return c,
                },
                Err(c) => return c,
            },
            "--help" | "-h" => {
                println!("{SOUNDBANK_HELP}");
                return ExitCode::SUCCESS;
            }
            other if other.starts_with('-') => {
                return usage(&format!("unknown option: {other}"), hint)
            }
            other => positional.push(other.to_string()),
        }
    }
    if positional.len() != 3 {
        return usage("soundbank assign needs <bank> <key> <sound>", hint);
    }
    let key = match parse_key(&positional[1], hint) {
        Ok(k) => k,
        Err(c) => return c,
    };
    match library::assign_key(&positional[0], key, &positional[2], gain) {
        Ok(bank) => print_json(&bank.to_value()),
        Err(e) => fail("soundbank assign failed", e),
    }
}

fn soundbank_unassign(args: impl Iterator<Item = String>) -> ExitCode {
    let hint = "\n\ntry 'carma soundbank --help' for usage";
    let mut positional: Vec<String> = Vec::new();
    for arg in args {
        match arg.as_str() {
            "--help" | "-h" => {
                println!("{SOUNDBANK_HELP}");
                return ExitCode::SUCCESS;
            }
            other if other.starts_with('-') => {
                return usage(&format!("unknown option: {other}"), hint)
            }
            other => positional.push(other.to_string()),
        }
    }
    if positional.len() != 2 {
        return usage("soundbank unassign needs <bank> <key>", hint);
    }
    let key = match parse_key(&positional[1], hint) {
        Ok(k) => k,
        Err(c) => return c,
    };
    match library::unassign_key(&positional[0], key) {
        Ok(bank) => print_json(&bank.to_value()),
        Err(e) => fail("soundbank unassign failed", e),
    }
}

fn audio_split(mut args: impl Iterator<Item = String>) -> ExitCode {
    const HINT: &str = "\n\ntry 'carma audio split --help' for usage";
    let mut bars = 1u64;
    let mut bpm: Option<f64> = None;
    let mut positional: Vec<String> = Vec::new();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--bar" => match take_value(&arg, &mut args, HINT) {
                Ok(v) => match v.parse::<u64>() {
                    Ok(n) if n >= 1 => bars = n,
                    _ => return usage(&format!("--bar must be a positive integer, got {v}"), HINT),
                },
                Err(c) => return c,
            },
            "--bpm" => match take_value(&arg, &mut args, HINT) {
                Ok(v) => match v.parse::<f64>() {
                    Ok(n) if n.is_finite() && n > 0.0 => bpm = Some(n),
                    _ => {
                        return usage(
                            &format!("--bpm must be a positive finite number, got {v}"),
                            HINT,
                        )
                    }
                },
                Err(c) => return c,
            },
            "--help" | "-h" => {
                println!("{AUDIO_SPLIT_HELP}");
                return ExitCode::SUCCESS;
            }
            other if other.starts_with('-') => {
                return usage(&format!("unknown option: {other}"), HINT)
            }
            other => positional.push(other.to_string()),
        }
    }
    if positional.len() != 1 {
        return usage("audio split needs <input>", HINT);
    }
    match import::split_standalone(Path::new(&positional[0]), bars, bpm.unwrap_or(120.0)) {
        Ok(files) => {
            let list: Vec<String> = files.iter().map(|p| p.display().to_string()).collect();
            print_json(&json!({ "files": list }))
        }
        Err(e) => fail("audio split failed", e),
    }
}

fn sound_chop(mut args: impl Iterator<Item = String>) -> ExitCode {
    const HINT: &str = "\n\ntry 'carma sound chop --help' for usage";
    let mut start: Option<u64> = None;
    let mut end: Option<u64> = None;
    let mut id: Option<String> = None;
    let mut positional: Vec<String> = Vec::new();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--start" => match take_value(&arg, &mut args, HINT) {
                Ok(v) => match v.parse::<u64>() {
                    Ok(n) => start = Some(n),
                    Err(_) => {
                        return usage(&format!("--start must be a frame integer, got {v}"), HINT)
                    }
                },
                Err(c) => return c,
            },
            "--end" => match take_value(&arg, &mut args, HINT) {
                Ok(v) => match v.parse::<u64>() {
                    Ok(n) => end = Some(n),
                    Err(_) => {
                        return usage(&format!("--end must be a frame integer, got {v}"), HINT)
                    }
                },
                Err(c) => return c,
            },
            "--id" => match take_value(&arg, &mut args, HINT) {
                Ok(v) => id = Some(v),
                Err(c) => return c,
            },
            "--help" | "-h" => {
                println!("{SOUND_CHOP_HELP}");
                return ExitCode::SUCCESS;
            }
            other if other.starts_with('-') => {
                return usage(&format!("unknown option: {other}"), HINT)
            }
            other => positional.push(other.to_string()),
        }
    }
    if positional.len() != 2 {
        return usage("sound chop needs <audio-id> <name>", HINT);
    }
    let (Some(start), Some(end)) = (start, end) else {
        return usage("sound chop needs --start <frame> and --end <frame>", HINT);
    };
    match import::chop_sound(&positional[0], &positional[1], start, end, id.as_deref()) {
        Ok(entry) => print_json(&entry.to_value()),
        Err(e) => fail("sound chop failed", e),
    }
}

/// Entrypoint for `carma project_audio ...`.
pub fn project_audio(mut args: impl Iterator<Item = String>) -> ExitCode {
    let hint = "\n\ntry 'carma project_audio --help' for usage";
    let Some(sub) = args.next() else {
        return usage("missing project_audio subcommand", hint);
    };
    match sub.as_str() {
        "list" => project_audio_list(args),
        "show" => project_audio_show(args),
        "remove" => project_audio_remove(args),
        "link" => project_audio_link(args),
        "split" => project_audio_split(args),
        "--help" | "-h" => {
            println!("{PROJECT_AUDIO_HELP}");
            ExitCode::SUCCESS
        }
        other => usage(&format!("unknown project_audio subcommand: {other}"), hint),
    }
}

fn project_config_arg(
    args: &mut impl Iterator<Item = String>,
    hint: &str,
    help: &'static str,
) -> Result<PathBuf, ExitCode> {
    let mut file = PathBuf::from("project.json");
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-c" | "--config" => file = PathBuf::from(take_value(&arg, args, hint)?),
            "--help" | "-h" => {
                println!("{help}");
                return Err(ExitCode::SUCCESS);
            }
            other if other.starts_with('-') => {
                return Err(usage(&format!("unknown option: {other}"), hint))
            }
            other => return Err(usage(&format!("unexpected argument: {other}"), hint)),
        }
    }
    Ok(file)
}

fn project_audio_list(mut args: impl Iterator<Item = String>) -> ExitCode {
    const HINT: &str = "\n\ntry 'carma project_audio list --help' for usage";
    let file = match project_config_arg(&mut args, HINT, PROJECT_AUDIO_LIST_HELP) {
        Ok(file) => file,
        Err(code) => return code,
    };
    match config::list_project_sources(&file) {
        Ok(list) => print_json(&json!({ "sources": list })),
        Err(e) => fail("project_audio list failed", e),
    }
}

fn project_audio_show(mut args: impl Iterator<Item = String>) -> ExitCode {
    const HINT: &str = "\n\ntry 'carma project_audio show --help' for usage";
    let mut file = PathBuf::from("project.json");
    let mut positional: Vec<String> = Vec::new();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-c" | "--config" => match take_value(&arg, &mut args, HINT) {
                Ok(v) => file = PathBuf::from(v),
                Err(c) => return c,
            },
            "--help" | "-h" => {
                println!("{PROJECT_AUDIO_SHOW_HELP}");
                return ExitCode::SUCCESS;
            }
            other if other.starts_with('-') => {
                return usage(&format!("unknown option: {other}"), HINT)
            }
            other => positional.push(other.to_string()),
        }
    }
    if positional.len() != 1 {
        return usage("project_audio show needs <id>", HINT);
    }
    match config::get_project_source(&file, &positional[0]) {
        Ok(source) => print_json(&source),
        Err(e) => fail("project_audio show failed", e),
    }
}

fn project_audio_remove(mut args: impl Iterator<Item = String>) -> ExitCode {
    const HINT: &str = "\n\ntry 'carma project_audio remove --help' for usage";
    let mut file = PathBuf::from("project.json");
    let mut positional: Vec<String> = Vec::new();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-c" | "--config" => match take_value(&arg, &mut args, HINT) {
                Ok(v) => file = PathBuf::from(v),
                Err(c) => return c,
            },
            "--help" | "-h" => {
                println!("{PROJECT_AUDIO_REMOVE_HELP}");
                return ExitCode::SUCCESS;
            }
            other if other.starts_with('-') => {
                return usage(&format!("unknown option: {other}"), HINT)
            }
            other => positional.push(other.to_string()),
        }
    }
    if positional.len() != 1 {
        return usage("project_audio remove needs <id>", HINT);
    }
    let id = &positional[0];
    match config::remove_project_source(&file, id) {
        Ok(removed) => {
            if removed.get("audio").is_none() {
                if let Some(path) = removed.get("path").and_then(Value::as_str) {
                    let rel = Path::new(path);
                    let safe = rel.is_relative()
                        && !rel
                            .components()
                            .any(|c| matches!(c, std::path::Component::ParentDir));
                    if safe {
                        let base = file.parent().unwrap_or_else(|| Path::new("."));
                        let full = base.join(rel);
                        if full.is_file() {
                            if let Err(e) = std::fs::remove_file(&full) {
                                return fail("project_audio remove failed", e);
                            }
                        }
                    }
                }
            }
            print_json(&json!({ "removed": id }))
        }
        Err(e) => fail("project_audio remove failed", e),
    }
}

fn project_audio_link(mut args: impl Iterator<Item = String>) -> ExitCode {
    const HINT: &str = "\n\ntry 'carma project_audio link --help' for usage";
    let mut file = PathBuf::from("project.json");
    let mut positional: Vec<String> = Vec::new();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-c" | "--config" => match take_value(&arg, &mut args, HINT) {
                Ok(v) => file = PathBuf::from(v),
                Err(c) => return c,
            },
            "--help" | "-h" => {
                println!("{PROJECT_AUDIO_LINK_HELP}");
                return ExitCode::SUCCESS;
            }
            other if other.starts_with('-') => {
                return usage(&format!("unknown option: {other}"), HINT)
            }
            other => positional.push(other.to_string()),
        }
    }
    if positional.len() != 1 {
        return usage("project_audio link needs <audio-id>", HINT);
    }
    let audio_id = &positional[0];
    if let Err(e) = library::get_audio(audio_id) {
        return fail("project_audio link failed", e);
    }
    match config::append_audio_source(&file, audio_id, audio_id) {
        Ok((id, _)) => print_json(&json!({ "id": id, "audio": audio_id })),
        Err(e) => fail("project_audio link failed", e),
    }
}

fn project_audio_split(mut args: impl Iterator<Item = String>) -> ExitCode {
    const HINT: &str = "\n\ntry 'carma project_audio split --help' for usage";
    let mut bars = 1u64;
    let mut file = PathBuf::from("project.json");
    let mut positional: Vec<String> = Vec::new();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--bar" => match take_value(&arg, &mut args, HINT) {
                Ok(v) => match v.parse::<u64>() {
                    Ok(n) if n >= 1 => bars = n,
                    _ => return usage(&format!("--bar must be a positive integer, got {v}"), HINT),
                },
                Err(c) => return c,
            },
            "--bpm" => {
                return usage(
                    "--bpm is standalone-only; use 'carma audio split' outside a project",
                    HINT,
                )
            }
            "-c" | "--config" => match take_value(&arg, &mut args, HINT) {
                Ok(v) => file = PathBuf::from(v),
                Err(c) => return c,
            },
            "--help" | "-h" => {
                println!("{PROJECT_AUDIO_SPLIT_HELP}");
                return ExitCode::SUCCESS;
            }
            other if other.starts_with('-') => {
                return usage(&format!("unknown option: {other}"), HINT)
            }
            other => positional.push(other.to_string()),
        }
    }
    if positional.len() != 1 {
        return usage("project_audio split needs <input>", HINT);
    }
    let date = config::utc_date_now();
    match import::split_project(&file, &positional[0], bars, &date) {
        Ok(takes) => {
            let list: Vec<Value> = takes.iter().map(|t| t.to_value()).collect();
            print_json(&json!({ "sources": list }))
        }
        Err(e) => fail("project_audio split failed", e),
    }
}

/// Shared help lookup for `carma help audio|sound|soundbank`.
pub fn help_page(topic: &str) -> Option<&'static str> {
    match topic {
        "audio" => Some(AUDIO_HELP),
        "audio_split" => Some(AUDIO_SPLIT_HELP),
        "sound" => Some(SOUND_HELP),
        "sound_chop" => Some(SOUND_CHOP_HELP),
        "soundbank" => Some(SOUNDBANK_HELP),
        "project_audio" => Some(PROJECT_AUDIO_HELP),
        "project_audio_list" => Some(PROJECT_AUDIO_LIST_HELP),
        "project_audio_show" => Some(PROJECT_AUDIO_SHOW_HELP),
        "project_audio_remove" => Some(PROJECT_AUDIO_REMOVE_HELP),
        "project_audio_link" => Some(PROJECT_AUDIO_LINK_HELP),
        "project_audio_split" => Some(PROJECT_AUDIO_SPLIT_HELP),
        _ => None,
    }
}
