//! CLI surface for global audio-effect plugins, plugin drafts and soundbank
//! plugin-slot chains. Argument parsing and presentation live here; catalog
//! validation/atomic writes live in `config::library`, artifact validation and
//! processing in `synth::effect`.

use std::path::Path;
use std::process::ExitCode;

use config::library::{self, PluginUi};
use serde_json::{Value, json};

const PLUGIN_HELP: &str = "\
carma plugin — manage global audio-effect plugins

USAGE:
    carma plugin list
    carma plugin show <id>
    carma plugin remove <id>
    carma plugin duplicate <id> [--name <name>] [--new-id <id>]

Plugins live in $CARMA_DATA_DIR/lib/plugins/plugins.json with their .clap
artifacts beside it and fixed 240×160 UI manifests. remove refuses while a
soundbank slot or draft still references the plugin. duplicate copies the
definition and artifact with derived_from set to the source. Outputs are
compact JSON.
";

const PROMPT_HELP: &str = "\
carma prompt — manage multi-turn plugin drafts

USAGE:
    carma prompt start [--name <name>] [--base-plugin <id>] [--ui <file|json>]
    carma prompt message <id> --role user|assistant <content>
    carma prompt edit <id> [--name <name>] [--ui <file|json>]
    carma prompt list
    carma prompt show <id>
    carma prompt remove <id>
    carma prompt apply <id> --artifact <path.clap>

Drafts live in $CARMA_DATA_DIR/lib/plugins/drafts.json. Without --ui, start
uses an empty fixed 240×160 panel. Only prompt apply validates an artifact and
creates a reusable global plugin; invalid drafts/artifacts change nothing.
Outputs are compact JSON.
";

const SOUNDBANK_PLUGIN_HELP: &str = "\
carma soundbank plugin — manage ordered effect-plugin chains on a soundbank

USAGE:
    carma soundbank plugin add <bank> --plugin <plugin-id> [--key <0..127>] [--slot <name>] [--bypass]
    carma soundbank plugin remove <bank> <slot> [--key <0..127>]
    carma soundbank plugin enable <bank> <slot> [--key <0..127>]
    carma soundbank plugin disable <bank> <slot> [--key <0..127>]
    carma soundbank plugin refresh <bank> [--key <0..127>]

Drum banks use per-key chains and require --key; Pad banks use one global
chain and forbid --key. Slots default to plugin1, plugin2, ... in array order.
add writes the slot as activated (ready with --bypass), loading when the
artifact is missing, or failed when it does not validate. Outputs are compact
JSON.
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

fn parse_ui_arg(raw: &str) -> Result<PluginUi, String> {
    let value = match serde_json::from_str::<Value>(raw) {
        Ok(v @ Value::Object(_)) => v,
        _ => {
            let text = std::fs::read_to_string(raw)
                .map_err(|e| format!("cannot read UI file {raw}: {e}"))?;
            serde_json::from_str::<Value>(&text)
                .map_err(|e| format!("UI file {raw} is not valid JSON: {e}"))?
        }
    };
    PluginUi::parse(&value)
}

fn validate_artifact(path: &Path, ui: &PluginUi) -> Result<(), String> {
    synth::effect::validate_artifact(path, ui)
}

pub fn plugin(mut args: impl Iterator<Item = String>) -> ExitCode {
    let hint = "\n\ntry 'carma plugin --help' for usage";
    let Some(sub) = args.next() else {
        return usage("missing plugin subcommand", hint);
    };
    match sub.as_str() {
        "list" => {
            if let Some(extra) = args.next() {
                return usage(&format!("unexpected argument: {extra}"), hint);
            }
            match library::load_plugins() {
                Ok(entries) => {
                    let list: Vec<Value> = entries.iter().map(|e| e.to_value()).collect();
                    print_json(&json!({ "plugins": list }))
                }
                Err(e) => fail("plugin list failed", e),
            }
        }
        "show" => {
            let Some(id) = args.next() else {
                return usage("plugin show needs an id", hint);
            };
            if let Some(extra) = args.next() {
                return usage(&format!("unexpected argument: {extra}"), hint);
            }
            match library::get_plugin(&id) {
                Ok(entry) => print_json(&entry.to_value()),
                Err(e) => fail("plugin show failed", e),
            }
        }
        "remove" => {
            let Some(id) = args.next() else {
                return usage("plugin remove needs an id", hint);
            };
            if let Some(extra) = args.next() {
                return usage(&format!("unexpected argument: {extra}"), hint);
            }
            match library::remove_plugin(&id) {
                Ok(entry) => print_json(&json!({ "removed": entry.id })),
                Err(e) => fail("plugin remove failed", e),
            }
        }
        "duplicate" => plugin_duplicate(args),
        "--help" | "-h" => {
            println!("{PLUGIN_HELP}");
            ExitCode::SUCCESS
        }
        other => usage(&format!("unknown plugin subcommand: {other}"), hint),
    }
}

fn plugin_duplicate(mut args: impl Iterator<Item = String>) -> ExitCode {
    let hint = "\n\ntry 'carma plugin --help' for usage";
    let mut name: Option<String> = None;
    let mut new_id: Option<String> = None;
    let mut positional: Vec<String> = Vec::new();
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
                println!("{PLUGIN_HELP}");
                return ExitCode::SUCCESS;
            }
            other if other.starts_with('-') => {
                return usage(&format!("unknown option: {other}"), hint);
            }
            other => positional.push(other.to_string()),
        }
    }
    if positional.len() != 1 {
        return usage("plugin duplicate needs exactly one plugin id", hint);
    }
    match library::duplicate_plugin(
        &positional[0],
        name.as_deref(),
        new_id.as_deref(),
        validate_artifact,
    ) {
        Ok(entry) => print_json(&entry.to_value()),
        Err(e) => fail("plugin duplicate failed", e),
    }
}

pub fn prompt(mut args: impl Iterator<Item = String>) -> ExitCode {
    let hint = "\n\ntry 'carma prompt --help' for usage";
    let Some(sub) = args.next() else {
        return usage("missing prompt subcommand", hint);
    };
    match sub.as_str() {
        "start" => prompt_start(args),
        "message" => prompt_message(args),
        "edit" => prompt_edit(args),
        "list" => {
            if let Some(extra) = args.next() {
                return usage(&format!("unexpected argument: {extra}"), hint);
            }
            match library::load_drafts() {
                Ok(entries) => {
                    let list: Vec<Value> = entries.iter().map(|e| e.to_value()).collect();
                    print_json(&json!({ "drafts": list }))
                }
                Err(e) => fail("prompt list failed", e),
            }
        }
        "show" => {
            let Some(id) = args.next() else {
                return usage("prompt show needs an id", hint);
            };
            if let Some(extra) = args.next() {
                return usage(&format!("unexpected argument: {extra}"), hint);
            }
            match library::get_draft(&id) {
                Ok(entry) => print_json(&entry.to_value()),
                Err(e) => fail("prompt show failed", e),
            }
        }
        "remove" => {
            let Some(id) = args.next() else {
                return usage("prompt remove needs an id", hint);
            };
            if let Some(extra) = args.next() {
                return usage(&format!("unexpected argument: {extra}"), hint);
            }
            match library::remove_draft(&id) {
                Ok(entry) => print_json(&json!({ "removed": entry.id })),
                Err(e) => fail("prompt remove failed", e),
            }
        }
        "apply" => prompt_apply(args),
        "--help" | "-h" => {
            println!("{PROMPT_HELP}");
            ExitCode::SUCCESS
        }
        other => usage(&format!("unknown prompt subcommand: {other}"), hint),
    }
}

fn prompt_start(mut args: impl Iterator<Item = String>) -> ExitCode {
    let hint = "\n\ntry 'carma prompt --help' for usage";
    let mut name: Option<String> = None;
    let mut base_plugin: Option<String> = None;
    let mut ui_raw: Option<String> = None;
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--name" => match take_value(&arg, &mut args, hint) {
                Ok(v) => name = Some(v),
                Err(c) => return c,
            },
            "--base-plugin" => match take_value(&arg, &mut args, hint) {
                Ok(v) => base_plugin = Some(v),
                Err(c) => return c,
            },
            "--ui" => match take_value(&arg, &mut args, hint) {
                Ok(v) => ui_raw = Some(v),
                Err(c) => return c,
            },
            "--help" | "-h" => {
                println!("{PROMPT_HELP}");
                return ExitCode::SUCCESS;
            }
            other => return usage(&format!("unexpected argument: {other}"), hint),
        }
    }
    let ui = match ui_raw {
        Some(raw) => match parse_ui_arg(&raw) {
            Ok(ui) => ui,
            Err(e) => return fail("prompt start failed", e),
        },
        None => PluginUi::empty(),
    };
    match library::start_draft(name.as_deref(), base_plugin.as_deref(), ui) {
        Ok(entry) => print_json(&entry.to_value()),
        Err(e) => fail("prompt start failed", e),
    }
}

fn prompt_message(mut args: impl Iterator<Item = String>) -> ExitCode {
    let hint = "\n\ntry 'carma prompt --help' for usage";
    let mut role: Option<String> = None;
    let mut positional: Vec<String> = Vec::new();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--role" => match take_value(&arg, &mut args, hint) {
                Ok(v) => role = Some(v),
                Err(c) => return c,
            },
            "--help" | "-h" => {
                println!("{PROMPT_HELP}");
                return ExitCode::SUCCESS;
            }
            other if other.starts_with('-') => {
                return usage(&format!("unknown option: {other}"), hint);
            }
            other => positional.push(other.to_string()),
        }
    }
    if positional.len() < 2 {
        return usage("prompt message needs <id> <content>", hint);
    }
    let Some(role) = role else {
        return usage("prompt message needs --role user|assistant", hint);
    };
    let id = &positional[0];
    let content = positional[1..].join(" ");
    match library::append_draft_message(id, &role, &content) {
        Ok(entry) => print_json(&entry.to_value()),
        Err(e) => fail("prompt message failed", e),
    }
}

fn prompt_edit(mut args: impl Iterator<Item = String>) -> ExitCode {
    let hint = "\n\ntry 'carma prompt --help' for usage";
    let mut id: Option<String> = None;
    let mut name: Option<String> = None;
    let mut ui_raw: Option<String> = None;
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--name" => match take_value(&arg, &mut args, hint) {
                Ok(v) => name = Some(v),
                Err(c) => return c,
            },
            "--ui" => match take_value(&arg, &mut args, hint) {
                Ok(v) => ui_raw = Some(v),
                Err(c) => return c,
            },
            "--help" | "-h" => {
                println!("{PROMPT_HELP}");
                return ExitCode::SUCCESS;
            }
            other if other.starts_with('-') => {
                return usage(&format!("unknown option: {other}"), hint);
            }
            other if id.is_none() => id = Some(other.to_string()),
            other => return usage(&format!("unexpected argument: {other}"), hint),
        }
    }
    let Some(id) = id else {
        return usage("prompt edit needs an id", hint);
    };
    if name.is_none() && ui_raw.is_none() {
        return usage("prompt edit needs --name or --ui", hint);
    }
    let ui = match ui_raw {
        Some(raw) => match parse_ui_arg(&raw) {
            Ok(ui) => Some(ui),
            Err(e) => return fail("prompt edit failed", e),
        },
        None => None,
    };
    match library::edit_draft(&id, name.as_deref(), ui) {
        Ok(entry) => print_json(&entry.to_value()),
        Err(e) => fail("prompt edit failed", e),
    }
}

fn prompt_apply(mut args: impl Iterator<Item = String>) -> ExitCode {
    let hint = "\n\ntry 'carma prompt --help' for usage";
    let mut id: Option<String> = None;
    let mut artifact: Option<String> = None;
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--artifact" => match take_value(&arg, &mut args, hint) {
                Ok(v) => artifact = Some(v),
                Err(c) => return c,
            },
            "--help" | "-h" => {
                println!("{PROMPT_HELP}");
                return ExitCode::SUCCESS;
            }
            other if other.starts_with('-') => {
                return usage(&format!("unknown option: {other}"), hint);
            }
            other if id.is_none() => id = Some(other.to_string()),
            other => return usage(&format!("unexpected argument: {other}"), hint),
        }
    }
    let Some(id) = id else {
        return usage("prompt apply needs an id", hint);
    };
    let Some(artifact) = artifact else {
        return usage("prompt apply needs --artifact <path.clap>", hint);
    };
    match library::apply_draft(&id, Path::new(&artifact), validate_artifact) {
        Ok((plugin, draft)) => print_json(&json!({
            "plugin": plugin.to_value(),
            "draft": draft.to_value(),
        })),
        Err(e) => fail("prompt apply failed", e),
    }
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

pub fn soundbank_plugin(mut args: impl Iterator<Item = String>) -> ExitCode {
    let hint = "\n\ntry 'carma soundbank --help' for usage";
    let Some(sub) = args.next() else {
        return usage("missing soundbank plugin subcommand", hint);
    };
    match sub.as_str() {
        "add" => soundbank_plugin_add(args),
        "remove" | "enable" | "disable" => soundbank_plugin_mutate(args, &sub),
        "refresh" => soundbank_plugin_refresh(args),
        "--help" | "-h" => {
            println!("{SOUNDBANK_PLUGIN_HELP}");
            ExitCode::SUCCESS
        }
        other => usage(
            &format!("unknown soundbank plugin subcommand: {other}"),
            hint,
        ),
    }
}

fn soundbank_plugin_add(mut args: impl Iterator<Item = String>) -> ExitCode {
    let hint = "\n\ntry 'carma soundbank --help' for usage";
    let mut plugin_id: Option<String> = None;
    let mut key: Option<u8> = None;
    let mut slot: Option<String> = None;
    let mut bypass = false;
    let mut positional: Vec<String> = Vec::new();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--plugin" => match take_value(&arg, &mut args, hint) {
                Ok(v) => plugin_id = Some(v),
                Err(c) => return c,
            },
            "--key" => match take_value(&arg, &mut args, hint) {
                Ok(v) => match parse_key(&v, hint) {
                    Ok(k) => key = Some(k),
                    Err(c) => return c,
                },
                Err(c) => return c,
            },
            "--slot" => match take_value(&arg, &mut args, hint) {
                Ok(v) => slot = Some(v),
                Err(c) => return c,
            },
            "--bypass" => bypass = true,
            "--help" | "-h" => {
                println!("{SOUNDBANK_PLUGIN_HELP}");
                return ExitCode::SUCCESS;
            }
            other if other.starts_with('-') => {
                return usage(&format!("unknown option: {other}"), hint);
            }
            other => positional.push(other.to_string()),
        }
    }
    if positional.len() != 1 {
        return usage("soundbank plugin add needs exactly one bank id", hint);
    }
    let Some(plugin_id) = plugin_id else {
        return usage("soundbank plugin add needs --plugin <plugin-id>", hint);
    };
    match library::soundbank_plugin_add(
        &positional[0],
        &plugin_id,
        key,
        slot.as_deref(),
        bypass,
        validate_artifact,
    ) {
        Ok(entry) => print_json(&entry.to_value()),
        Err(e) => fail("soundbank plugin add failed", e),
    }
}

fn soundbank_plugin_mutate(mut args: impl Iterator<Item = String>, action: &str) -> ExitCode {
    let hint = "\n\ntry 'carma soundbank --help' for usage";
    let mut key: Option<u8> = None;
    let mut positional: Vec<String> = Vec::new();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--key" => match take_value(&arg, &mut args, hint) {
                Ok(v) => match parse_key(&v, hint) {
                    Ok(k) => key = Some(k),
                    Err(c) => return c,
                },
                Err(c) => return c,
            },
            "--help" | "-h" => {
                println!("{SOUNDBANK_PLUGIN_HELP}");
                return ExitCode::SUCCESS;
            }
            other if other.starts_with('-') => {
                return usage(&format!("unknown option: {other}"), hint);
            }
            other => positional.push(other.to_string()),
        }
    }
    if positional.len() != 2 {
        return usage(
            &format!("soundbank plugin {action} needs <bank> <slot>"),
            hint,
        );
    }
    let result = match action {
        "remove" => library::soundbank_plugin_remove(&positional[0], &positional[1], key),
        "enable" => library::soundbank_plugin_toggle(&positional[0], &positional[1], key, true),
        "disable" => library::soundbank_plugin_toggle(&positional[0], &positional[1], key, false),
        _ => unreachable!(),
    };
    match result {
        Ok(entry) => print_json(&entry.to_value()),
        Err(e) => fail(&format!("soundbank plugin {action} failed"), e),
    }
}

fn soundbank_plugin_refresh(mut args: impl Iterator<Item = String>) -> ExitCode {
    let hint = "\n\ntry 'carma soundbank --help' for usage";
    let mut key: Option<u8> = None;
    let mut positional: Vec<String> = Vec::new();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--key" => match take_value(&arg, &mut args, hint) {
                Ok(v) => match parse_key(&v, hint) {
                    Ok(k) => key = Some(k),
                    Err(c) => return c,
                },
                Err(c) => return c,
            },
            "--help" | "-h" => {
                println!("{SOUNDBANK_PLUGIN_HELP}");
                return ExitCode::SUCCESS;
            }
            other if other.starts_with('-') => {
                return usage(&format!("unknown option: {other}"), hint);
            }
            other => positional.push(other.to_string()),
        }
    }
    if positional.len() != 1 {
        return usage("soundbank plugin refresh needs exactly one bank id", hint);
    }
    match library::soundbank_plugin_refresh(&positional[0], key, validate_artifact) {
        Ok(entry) => print_json(&entry.to_value()),
        Err(e) => fail("soundbank plugin refresh failed", e),
    }
}

/// Shared help lookup for `carma help plugin|prompt|soundbank plugin`.
pub fn help_page(topic: &str) -> Option<&'static str> {
    match topic {
        "plugin" => Some(PLUGIN_HELP),
        "prompt" => Some(PROMPT_HELP),
        "soundbank_plugin" => Some(SOUNDBANK_PLUGIN_HELP),
        _ => None,
    }
}
