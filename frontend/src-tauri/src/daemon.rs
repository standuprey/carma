//! Daemon JSONL socket seam for the desktop webview. Socket-path derivation
//! matches the CLI (`$XDG_RUNTIME_DIR` or `/tmp`, `carma/<project-slug>.sock`).

use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use serde_json::{json, Value};
use tauri::{AppHandle, Emitter};

use crate::bridge;

static REQUEST_SEQ: AtomicU64 = AtomicU64::new(0);

pub fn socket_path(project: &Path) -> Result<PathBuf, String> {
    let abs = if project.is_absolute() {
        project.to_path_buf()
    } else {
        std::env::current_dir()
            .map_err(|e| format!("current dir: {e}"))?
            .join(project)
    };
    let parent = abs
        .parent()
        .ok_or_else(|| format!("project has no parent folder: {}", abs.display()))?;
    let slug = parent
        .file_name()
        .and_then(|n| n.to_str())
        .filter(|n| !n.is_empty())
        .ok_or_else(|| format!("project has no folder slug: {}", abs.display()))?;
    let base = match std::env::var_os("XDG_RUNTIME_DIR") {
        Some(dir) if !dir.is_empty() => PathBuf::from(dir),
        _ => PathBuf::from("/tmp"),
    };
    Ok(base.join("carma").join(format!("{slug}.sock")))
}

fn resolve_socket(project: Option<String>) -> Result<PathBuf, String> {
    let path = match project {
        Some(project) => PathBuf::from(project),
        None => bridge::resolve_project(&[])?,
    };
    socket_path(&path)
}

fn request_envelope(mut request: Value) -> Value {
    let seq = REQUEST_SEQ.fetch_add(1, Ordering::Relaxed);
    if let Some(obj) = request.as_object_mut() {
        obj.entry("v").or_insert(json!(1));
        obj.entry("type").or_insert(json!("request"));
        obj.entry("id")
            .or_insert(json!(format!("ui-{}-{seq}", std::process::id())));
    }
    request
}

pub fn request(project: Option<String>, request: Value, timeout_ms: Option<u64>) -> Result<Value, String> {
    use std::os::unix::net::UnixStream;
    let socket = resolve_socket(project)?;
    let mut stream = UnixStream::connect(&socket).map_err(|e| {
        format!(
            "daemon is not running for {}: {e}",
            socket.display()
        )
    })?;
    if let Some(ms) = timeout_ms {
        let timeout = Some(Duration::from_millis(ms.max(1)));
        stream
            .set_read_timeout(timeout)
            .map_err(|e| format!("set socket timeout: {e}"))?;
        stream
            .set_write_timeout(timeout)
            .map_err(|e| format!("set socket timeout: {e}"))?;
    }
    let envelope = request_envelope(request);
    let line = serde_json::to_string(&envelope).map_err(|e| format!("encode request: {e}"))?;
    writeln!(stream, "{line}").map_err(|e| format!("write request: {e}"))?;
    let mut out = String::new();
    BufReader::new(stream)
        .read_line(&mut out)
        .map_err(|e| format!("read response: {e}"))?;
    let response: Value =
        serde_json::from_str(&out).map_err(|e| format!("decode response: {e}"))?;
    if response.get("v").and_then(Value::as_u64) != Some(1) {
        return Err("daemon protocol version mismatch".to_string());
    }
    match response.get("type").and_then(Value::as_str) {
        Some("ok") => Ok(response.get("result").cloned().unwrap_or(Value::Null)),
        Some("err") => Err(response
            .get("error")
            .and_then(Value::as_str)
            .unwrap_or("daemon error")
            .to_string()),
        _ => Err("daemon sent an unexpected response".to_string()),
    }
}

#[tauri::command]
pub fn daemon_request(
    project: Option<String>,
    request: Value,
    timeout_ms: Option<u64>,
) -> Result<Value, String> {
    self::request(project, request, timeout_ms)
}

#[tauri::command]
pub fn daemon_subscribe(app: AppHandle, project: Option<String>, events: Vec<String>) -> Result<(), String> {
    use std::os::unix::net::UnixStream;
    let socket = resolve_socket(project)?;
    let stream = UnixStream::connect(&socket).map_err(|e| {
        format!(
            "daemon is not running for {}: {e}",
            socket.display()
        )
    })?;
    std::thread::spawn(move || {
        let mut writer = match stream.try_clone() {
            Ok(clone) => clone,
            Err(_) => return,
        };
        let envelope = request_envelope(json!({ "cmd": "subscribe", "events": events }));
        let line = match serde_json::to_string(&envelope) {
            Ok(line) => line,
            Err(_) => return,
        };
        if writeln!(writer, "{line}").is_err() {
            return;
        }
        let reader = BufReader::new(stream);
        for line in reader.lines() {
            let Ok(line) = line else { break };
            let Ok(value) = serde_json::from_str::<Value>(&line) else {
                continue;
            };
            let _ = app.emit("daemon-event", value);
        }
    });
    Ok(())
}
