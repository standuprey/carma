//! The carma data root: where projects and instrument libraries live by
//! default. The root is `~/.carma` (override with `$CARMA_DATA_DIR`, e.g. in
//! tests or a custom home); projects land in `<root>/projects`, the shared
//! instrument library store in `<root>/instruments`.

#![forbid(unsafe_code)]

use std::path::PathBuf;

/// The carma data root: `$CARMA_DATA_DIR` when set (tests, power users),
/// else `$HOME/.carma`, else a `.carma` folder in the current directory as a
/// last resort. Never fails: a headless daemon without a session must still
/// have somewhere to copy libraries.
pub fn data_root() -> PathBuf {
    match std::env::var_os("CARMA_DATA_DIR") {
        Some(d) if !d.is_empty() => PathBuf::from(d),
        _ => match std::env::var_os("HOME") {
            Some(h) if !h.is_empty() => PathBuf::from(h).join(".carma"),
            _ => PathBuf::from(".carma"),
        },
    }
}

/// The default projects directory: `<root>/projects`. `carma create` with no
/// explicit path scaffolds `<root>/projects/<slug>/project.json`.
pub fn default_projects_dir() -> PathBuf {
    data_root().join("projects")
}

/// The shared instrument library store: `<root>/instruments`. `carma
/// instrument add` copies the registered library here (deduped by stem) and
/// the project's `instruments[]` entry stores the absolute path. One store
/// per user: every project's registry points into it, so a library is added
/// once and reused across projects.
pub fn instruments_store_dir() -> PathBuf {
    data_root().join("instruments")
}

/// The machine-local device binding catalog: `<root>/devices/ports.json`.
pub fn ports_catalog_path() -> PathBuf {
    data_root().join("devices").join("ports.json")
}

/// The user-global library root: `<root>/lib`.
pub fn library_root() -> PathBuf {
    data_root().join("lib")
}

/// Global audio directory: `<root>/lib/audios`.
pub fn audios_dir() -> PathBuf {
    library_root().join("audios")
}

/// Global audio catalog: `<root>/lib/audios/audios.json`.
pub fn audios_catalog_path() -> PathBuf {
    audios_dir().join("audios.json")
}

/// Global sound directory: `<root>/lib/sounds`.
pub fn sounds_dir() -> PathBuf {
    library_root().join("sounds")
}

/// Global sound catalog: `<root>/lib/sounds/sounds.json`.
pub fn sounds_catalog_path() -> PathBuf {
    sounds_dir().join("sounds.json")
}

/// Global soundbank catalog: `<root>/lib/soundbanks/soundbanks.json`.
pub fn soundbanks_catalog_path() -> PathBuf {
    library_root().join("soundbanks").join("soundbanks.json")
}

/// Global plugin directory: `<root>/lib/plugins`.
pub fn plugins_dir() -> PathBuf {
    library_root().join("plugins")
}

/// Global plugin catalog: `<root>/lib/plugins/plugins.json`.
pub fn plugins_catalog_path() -> PathBuf {
    plugins_dir().join("plugins.json")
}

/// Global plugin draft catalog: `<root>/lib/plugins/drafts.json`.
pub fn drafts_catalog_path() -> PathBuf {
    plugins_dir().join("drafts.json")
}

/// Current UTC calendar date as `YYYY-MM-DD` (no locale or timezone data).
pub fn utc_date_now() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let days = secs.div_euclid(86_400);
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!("{y:04}-{m:02}-{d:02}")
}
