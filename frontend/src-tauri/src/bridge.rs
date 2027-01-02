//! Narrow process bridge from the desktop host to the carma CLI. All binary
//! lookup, project resolution and subprocess handling stays here.

use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::Value;

pub fn resolve_binary() -> Result<PathBuf, String> {
    if let Some(bin) = std::env::var_os("CARMA_BIN") {
        if !bin.is_empty() {
            return Ok(PathBuf::from(bin));
        }
    }
    let path = std::env::var_os("PATH").ok_or_else(|| {
        "carma binary not found: CARMA_BIN is unset and PATH is empty".to_string()
    })?;
    for dir in std::env::split_paths(&path) {
        let candidate = dir.join("carma");
        if candidate.is_file() {
            return Ok(candidate);
        }
    }
    Err("carma binary not found: set CARMA_BIN or add carma to PATH".to_string())
}

pub fn has_config_arg(args: &[String]) -> bool {
    args.iter()
        .any(|arg| arg == "-c" || arg == "--config")
}

pub fn resolve_project(args: &[String]) -> Result<PathBuf, String> {
    if let Some(pos) = args.iter().position(|arg| arg == "-c" || arg == "--config") {
        if let Some(file) = args.get(pos + 1) {
            let path = PathBuf::from(file);
            return if path.is_file() {
                Ok(path)
            } else {
                Err(format!("project file not found: {}", path.display()))
            };
        }
    }
    if let Some(project) = std::env::var_os("CARMA_PROJECT") {
        if !project.is_empty() {
            let path = PathBuf::from(project);
            if !path.is_file() {
                return Err(format!("project file not found: {}", path.display()));
            }
            return Ok(path);
        }
    }
    let cwd = std::env::current_dir()
        .map_err(|e| format!("cannot resolve working directory: {e}"))?;
    let path = cwd.join("project.json");
    if path.is_file() {
        return Ok(path);
    }
    Err(format!(
        "no project found: set CARMA_PROJECT, pass -c <project.json>, or create {}",
        path.display()
    ))
}

pub fn data_root() -> PathBuf {
    match std::env::var_os("CARMA_DATA_DIR") {
        Some(dir) if !dir.is_empty() => PathBuf::from(dir),
        _ => match std::env::var_os("HOME") {
            Some(home) if !home.is_empty() => PathBuf::from(home).join(".carma"),
            _ => PathBuf::from(".carma"),
        },
    }
}

pub fn library_media_path(kind: &str, file: &str) -> Result<String, String> {
    if kind != "audios" && kind != "sounds" {
        return Err(format!("unknown library collection: {kind}"));
    }
    let path = Path::new(file);
    if file.is_empty()
        || path.is_absolute()
        || path
            .components()
            .any(|c| !matches!(c, std::path::Component::Normal(_)))
    {
        return Err(format!("invalid library media path: {file}"));
    }
    Ok(data_root()
        .join("lib")
        .join(kind)
        .join(file)
        .display()
        .to_string())
}

pub fn run_cli(args: &[String], needs_project: bool) -> Result<Value, String> {
    if args.is_empty() {
        return Err("carma command needs at least one argument".to_string());
    }
    let bin = resolve_binary()?;
    let mut full = args.to_vec();
    if needs_project && !has_config_arg(&full) {
        let project = resolve_project(&full)?;
        full.push("-c".to_string());
        full.push(project.display().to_string());
    }
    let output = Command::new(&bin)
        .args(&full)
        .output()
        .map_err(|e| format!("cannot run {}: {e}", bin.display()))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
        return Err(if !stderr.is_empty() {
            stderr
        } else if !stdout.is_empty() {
            stdout
        } else {
            format!(
                "carma {} failed with status {}",
                full.join(" "),
                output.status.code().unwrap_or(1)
            )
        });
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    let trimmed = stdout.trim();
    if trimmed.is_empty() {
        return Ok(Value::Null);
    }
    serde_json::from_str(trimmed)
        .map_err(|e| format!("carma returned invalid JSON: {e}: {trimmed}"))
}

pub fn expand_path(input: &str) -> Result<PathBuf, String> {
    if input.is_empty() {
        return Err("path must not be empty".to_string());
    }
    if let Some(rest) = input.strip_prefix("~/") {
        let home = std::env::var_os("HOME")
            .ok_or_else(|| "HOME is not set; cannot expand ~".to_string())?;
        return Ok(PathBuf::from(home).join(rest));
    }
    Ok(PathBuf::from(input))
}
