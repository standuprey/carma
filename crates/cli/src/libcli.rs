//! Global library commands: `carma audio`, `carma sound`, `carma soundbank`.
//! Arguments and output stay here; catalog/validation/atomic writes live in
//! `config::library` and media conversion in `import`.

use std::path::PathBuf;
use std::process::ExitCode;

use config::library::{self, load_audios, load_soundbanks, load_sounds, BankType, NoteChange};
use serde_json::{json, Value};

const AUDIO_HELP: &str = "\
carma audio — manage global audio files

USAGE:
    carma audio add <name> <file> [--id <id>]
    carma audio list
    carma audio show <id>
    carma audio remove <id>

Audios live in $CARMA_DATA_DIR/lib/audios/ (default ~/.carma) with
audios.json. add converts or copies <file> to 48 kHz / 24-bit PCM WAV beside
the catalog, preserving the file stem with -1/-2 dedup. Outputs are compact
JSON.
";

const SOUND_HELP: &str = "\
carma sound — manage global playable sounds

USAGE:
    carma sound add <name> <file> [--id <id>] [--gain <g>] [--note <0..127>]
    carma sound set <id> [--name <name>] [--gain <g>] [--note <0..127> | --clear-note]
    carma sound list
    carma sound show <id>
    carma sound remove <id>

Sounds live in $CARMA_DATA_DIR/lib/sounds/ with sounds.json and own their WAV
files. gain is 0.0..=4.0 (default 1.0); note is an optional native MIDI pitch.
Removing a sound prunes its key assignments from every global soundbank and
reports them. Outputs are compact JSON.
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

Soundbanks live in $CARMA_DATA_DIR/lib/soundbanks/soundbanks.json. Drum banks
allow distinct sounds per key with empty bank plugins; Pad banks pitch one
sound with empty per-key plugins. Outputs are compact JSON.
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

/// Entrypoint for `carma sound ...`.
pub fn sound(mut args: impl Iterator<Item = String>) -> ExitCode {
    let hint = "\n\ntry 'carma sound --help' for usage";
    let Some(sub) = args.next() else {
        return usage("missing sound subcommand", hint);
    };
    match sub.as_str() {
        "add" => sound_add(args),
        "set" => sound_set(args),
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
    match library::set_sound(&id, name.as_deref(), gain, note) {
        Ok(entry) => print_json(&entry.to_value()),
        Err(e) => fail("sound set failed", e),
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

fn soundbank_unassign(mut args: impl Iterator<Item = String>) -> ExitCode {
    let hint = "\n\ntry 'carma soundbank --help' for usage";
    let mut positional: Vec<String> = Vec::new();
    while let Some(arg) = args.next() {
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

/// Shared help lookup for `carma help audio|sound|soundbank`.
pub fn help_page(topic: &str) -> Option<&'static str> {
    match topic {
        "audio" => Some(AUDIO_HELP),
        "sound" => Some(SOUND_HELP),
        "soundbank" => Some(SOUNDBANK_HELP),
        _ => None,
    }
}
