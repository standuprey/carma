//! Socket path resolution shared by the daemon server and its clients: both
//! derive the control socket from the project file's parent folder name so
//! `carma status` always looks where `carma daemon` bound.

use std::env;
use std::path::{Path, PathBuf};

use crate::DaemonError;

/// The runtime base directory: `$XDG_RUNTIME_DIR` when set, else `/tmp` (the
/// sandbox-friendly fallback for daemons started without a session bus).
pub fn runtime_base() -> PathBuf {
    match env::var_os("XDG_RUNTIME_DIR") {
        Some(dir) if !dir.is_empty() => PathBuf::from(dir),
        _ => PathBuf::from("/tmp"),
    }
}

/// The project slug: the config file's parent folder name, so a project
/// scaffolded by `carma create` (`<base>/good_carma/project.json`) shares one
/// slug with any subprocess that resolves the same project.
fn slug(config: &Path) -> Result<String, DaemonError> {
    let abs = if config.is_absolute() {
        config.to_path_buf()
    } else {
        env::current_dir()
            .map_err(|e| DaemonError::Io(format!("current dir: {e}")))?
            .join(config)
    };
    let dir = abs
        .parent()
        .ok_or_else(|| DaemonError::NoSlug(config.display().to_string()))?;
    let name = dir
        .file_name()
        .and_then(|n| n.to_str())
        .filter(|n| !n.is_empty())
        .ok_or_else(|| DaemonError::NoSlug(config.display().to_string()))?;
    Ok(name.to_string())
}

/// The control socket path for `config` under an explicit runtime base.
fn socket_path_in(base: &Path, config: &Path) -> Result<PathBuf, DaemonError> {
    Ok(base.join("carma").join(format!("{}.sock", slug(config)?)))
}

/// The control socket path for `config` under the ambient runtime base
/// (`$XDG_RUNTIME_DIR` or `/tmp`). The daemon binds it, its clients connect
/// to it.
pub fn socket_path(config: &Path) -> Result<PathBuf, DaemonError> {
    socket_path_in(&runtime_base(), config)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slug_is_the_project_parent_folder_name() {
        let p = Path::new("/tmp/scratch/good_carma/project.json");
        assert_eq!(slug(p).unwrap(), "good_carma");
    }

    #[test]
    fn socket_path_lives_under_the_runtime_carma_dir() {
        let base = Path::new("/run/user/1000");
        let p = Path::new("/tmp/good_carma/project.json");
        assert_eq!(
            socket_path_in(base, p).unwrap(),
            Path::new("/run/user/1000/carma/good_carma.sock")
        );
    }
}
