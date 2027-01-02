//! User-global library catalogs under `$CARMA_DATA_DIR/lib/`: audios, sounds
//! (each owning a WAV beside `sounds.json`) and soundbanks. Each collection
//! has its own sidecar lock and atomic temp+fsync+rename catalog write.

mod audios;
mod drafts;
mod plugins;
mod soundbanks;
mod sounds;
mod store;

use std::path::{Path, PathBuf};

pub use audios::{
    AudioEntry, add_audio_from_temp, audio_file, delete_audio_entry, get_audio, load_audios,
    load_audios_at, move_audio_into_library, remove_audio, remove_audio_at,
    rollback_audio_registration, set_audio,
};
pub use drafts::{
    DraftEntry, DraftMessage, append_draft_message, apply_draft, edit_draft, get_draft,
    load_drafts, remove_draft, start_draft,
};
pub use plugins::{
    PluginEntry, PluginUi, UiControl, duplicate_plugin, get_plugin, load_plugins, plugin_file,
    remove_plugin, soundbank_plugin_add, soundbank_plugin_refresh, soundbank_plugin_remove,
    soundbank_plugin_toggle,
};
pub use soundbanks::{
    BankKey, BankType, SoundbankEntry, add_soundbank, assign_key, duplicate_soundbank,
    get_soundbank, load_soundbanks, remove_soundbank, set_soundbank, unassign_key,
};
pub use sounds::{
    NoteChange, PrunedAssignment, RemoveSoundResult, SoundEntry, add_sound_from_temp, get_sound,
    load_sounds, remove_sound, set_sound,
};

use crate::data::{
    audios_catalog_path, audios_dir, data_root, soundbanks_catalog_path, sounds_catalog_path,
    sounds_dir,
};
use crate::project::slugify;
use interfaces::ConfigError;
use store::entry_err;

/// Metadata of a validated 48 kHz mono/stereo WAV file entering a catalog.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LibraryFacts {
    pub sample_rate: u32,
    pub channels: u16,
    pub frames: u64,
}

/// A validated replacement WAV staged beside its catalog media.
#[derive(Clone, Copy)]
pub struct MediaUpdate<'a> {
    pub staged: &'a Path,
    pub facts: LibraryFacts,
}

static SWAP_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

fn hidden_beside(target: &Path, tag: &str) -> PathBuf {
    let name = target.file_name().and_then(|n| n.to_str()).unwrap_or("media");
    let dir = target
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let seq = SWAP_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    dir.join(format!(".{name}.{tag}.{}.{seq}", std::process::id()))
}

/// Validates a replacement WAV's facts against the library contract.
pub(crate) fn check_media_facts(collection: &str, idx: usize, facts: LibraryFacts) -> Result<(), ConfigError> {
    if facts.sample_rate != interfaces::SAMPLE_RATE || !(facts.channels == 1 || facts.channels == 2) {
        return Err(entry_err(
            collection,
            idx,
            "media must be a 48 kHz mono or stereo WAV",
        ));
    }
    Ok(())
}

/// Replaces `dir/existing` with `staged` after keeping a backup, so a failed
/// catalog write can restore the previous media unchanged.
pub(crate) fn swap_media(
    dir: &Path,
    existing: &str,
    staged: &Path,
) -> Result<PathBuf, ConfigError> {
    let target = dir.join(existing);
    let backup = hidden_beside(&target, "bak");
    std::fs::rename(&target, &backup).map_err(|e| {
        ConfigError::Io(format!(
            "stage existing media {}: {e}",
            target.display()
        ))
    })?;
    if let Err(e) = std::fs::rename(staged, &target) {
        let _ = std::fs::rename(&backup, &target);
        return Err(ConfigError::Io(format!(
            "replace media {}: {e}",
            target.display()
        )));
    }
    Ok(backup)
}

pub(crate) fn restore_media(backup: &Path, target: &Path) {
    let _ = std::fs::remove_file(target);
    let _ = std::fs::rename(backup, target);
}

/// Default id for `name`: `slugify(name)`, then `-1`, `-2`, ... until free.
pub(crate) fn dedup_name(name: &str, is_taken: impl Fn(&str) -> bool) -> String {
    let base = slugify(name);
    if base.is_empty() {
        return base;
    }
    if !is_taken(&base) {
        return base;
    }
    let mut n = 1u32;
    loop {
        let candidate = format!("{base}-{n}");
        if !is_taken(&candidate) {
            return candidate;
        }
        n += 1;
    }
}

/// Picks a media path inside `dir` preserving the requested basename, adding
/// `-1`/`-2` before the extension until it matches neither an existing file
/// nor a path already present in the catalog.
pub(crate) fn dedup_media_path(dir: &Path, desired: &str, taken: &[String]) -> PathBuf {
    let name = Path::new(desired)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("media.wav");
    let path = Path::new(name);
    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("media");
    let ext = path.extension().and_then(|e| e.to_str());
    let mut n = 0u32;
    loop {
        let candidate = match (n, ext) {
            (0, Some(ext)) => format!("{stem}.{ext}"),
            (0, None) => stem.to_string(),
            (n, Some(ext)) => format!("{stem}-{n}.{ext}"),
            (n, None) => format!("{stem}-{n}"),
        };
        if !dir.join(&candidate).exists() && !taken.iter().any(|t| t == &candidate) {
            return dir.join(candidate);
        }
        n += 1;
    }
}

/// Resolves a catalog-relative media path for a collection directory.
pub fn resolve_audio_exists(id: &str) -> Result<PathBuf, String> {
    let entry = get_audio(id).map_err(|e| e.to_string())?;
    Ok(audios_dir().join(entry.path))
}

/// Path of the global sounds file for a sound path (used by sound playback
/// checks later).
pub fn sound_file(entry: &SoundEntry) -> PathBuf {
    sounds_dir().join(&entry.path)
}

/// Data root path of the audios directory (re-export convenience).
pub fn audios_dir_path() -> PathBuf {
    audios_dir()
}

/// Data root path of the sounds directory.
pub fn sounds_dir_path() -> PathBuf {
    sounds_dir()
}

/// Data root path of the audios catalog.
pub fn audios_catalog() -> PathBuf {
    audios_catalog_path()
}

/// Data root path of the sounds catalog.
pub fn sounds_catalog() -> PathBuf {
    sounds_catalog_path()
}

/// Data root path of the soundbanks catalog.
pub fn soundbanks_catalog() -> PathBuf {
    soundbanks_catalog_path()
}

/// The data root (re-export convenience).
pub fn library_data_root() -> PathBuf {
    data_root()
}
