mod bridge;
mod daemon;
mod midi;
mod wavinfo;

use serde_json::Value;

#[tauri::command]
fn carma_cli(args: Vec<String>, project: Option<bool>) -> Result<Value, String> {
    bridge::run_cli(&args, project.unwrap_or(false))
}

#[tauri::command]
fn library_media_path(kind: String, file: String) -> Result<String, String> {
    bridge::library_media_path(&kind, &file)
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .setup(|app| {
            midi::start(app.handle().clone());
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            carma_cli,
            library_media_path,
            wavinfo::wav_info,
            wavinfo::wav_apply,
            daemon::daemon_request,
            daemon::daemon_subscribe,
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
