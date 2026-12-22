//! The `carma instrument` register surface: `add` validates the project,
//! copies a CLAP library into the shared store (`~/.carma/instruments/` by
//! default, redirected to a temp `$CARMA_DATA_DIR` here), enumerates and
//! prints the library's plugin descriptors, and appends an `instruments[]`
//! entry; `list` prints the registered entries. Scenarios run the built
//! binary as a subprocess from an unrelated directory (headless, no daemon
//! needed).

use std::path::{Path, PathBuf};
use std::process::Command;

fn scratch(label: &str) -> PathBuf {
    let dir =
        std::env::temp_dir().join(format!("carma_instrument_{}_{}", label, std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// The compiled test-clap library, found by walking up from this test binary
/// to the profile (the workspace builds the dev-dependency cdylib there).
fn test_clap_library() -> PathBuf {
    let exe = std::env::current_exe().expect("test binary path");
    let mut dir = exe.parent().expect("exe directory").to_path_buf();
    let mut best: Option<(PathBuf, std::time::SystemTime)> = None;
    loop {
        let candidate = dir.join("libtest_clap.so");
        if candidate.exists() {
            if let Ok(mtime) = std::fs::metadata(&candidate).and_then(|m| m.modified()) {
                if best.as_ref().is_none_or(|(_, b)| mtime > *b) {
                    best = Some((candidate, mtime));
                }
            }
        }
        if let Ok(entries) = std::fs::read_dir(dir.join("build")) {
            for entry in entries.flatten() {
                if entry.path().ends_with("test-clap")
                    || entry.path().file_name().is_some_and(|n| n == "test-clap")
                {
                    if let Ok(hashes) = std::fs::read_dir(entry.path()) {
                        for hash in hashes.flatten() {
                            let out = hash.path().join("out").join("libtest_clap.so");
                            if out.exists() {
                                if let Ok(mtime) =
                                    std::fs::metadata(&out).and_then(|m| m.modified())
                                {
                                    if best.as_ref().is_none_or(|(_, b)| mtime > *b) {
                                        best = Some((out, mtime));
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        if !dir.pop() {
            break;
        }
    }
    best.map(|(c, _)| c)
        .unwrap_or_else(|| panic!("libtest_clap.so not found above {}", exe.display()))
}

/// A project with a bare `instruments: []` registry.
fn write_project(dir: &Path) -> PathBuf {
    let project = dir.join("project.json");
    std::fs::write(
        &project,
        r#"{
  "format": "carma.project",
  "version": { "major": 1, "minor": 0 },
  "name": "instrument test",
  "ports": { "inputs": [], "outputs": [] },
  "instruments": []
}"#,
    )
    .unwrap();
    project
}

/// The `instruments` array of a project document.
fn instruments(config: &Path) -> serde_json::Value {
    let doc: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(config).unwrap()).unwrap();
    doc["instruments"].clone()
}

/// Runs `carma <args...>` in `cwd` with a fake surface and the data root
/// redirected into the scratch dir (never the real `~/.carma`), returning
/// (status, stdout, stderr).
fn carma(cwd: &Path, args: &[&str]) -> (std::process::ExitStatus, String, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_carma"))
        .args(args)
        .current_dir(cwd)
        .env("CARMA_CAPTURE", "fake")
        .env("CARMA_DATA_DIR", cwd.join("carma-data"))
        .output()
        .expect("carma runs");
    (
        out.status,
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

fn ok(status: std::process::ExitStatus) {
    assert!(status.success(), "carma must succeed, got {status:?}");
}

#[test]
fn add_copies_the_library_registers_an_entry_and_lists_it() {
    let dir = scratch("add_list");
    let config = write_project(&dir);
    let lib = test_clap_library();

    let (status, stdout, stderr) = carma(
        &dir,
        &[
            "instrument",
            "add",
            lib.to_str().unwrap(),
            "-c",
            "project.json",
        ],
    );
    ok(status);
    assert!(
        stdout.contains("dev.carma.test-clap"),
        "add must print the library's descriptors: {stdout}"
    );
    assert!(!stderr.contains("panic"), "no panic output: {stderr}");

    // The library was copied into the shared store and the registry gained
    // the entry with the id defaulted from the library's file stem.
    assert!(
        dir.join("carma-data")
            .join("instruments")
            .join("libtest_clap.clap")
            .exists(),
        "add must copy the library into the store"
    );
    let entries = instruments(&config);
    assert_eq!(entries.as_array().unwrap().len(), 1);
    let entry = &entries[0];
    assert_eq!(entry["id"], "libtest_clap");
    assert_eq!(entry["format"], "clap");
    assert!(
        entry["path"]
            .as_str()
            .unwrap()
            .contains("carma-data/instruments/"),
        "path must point into the shared store: {entry}"
    );

    let (status, stdout, _) = carma(&dir, &["instrument", "list", "-c", "project.json"]);
    ok(status);
    assert!(
        stdout.contains("libtest_clap") && stdout.contains("instruments/"),
        "list must print the registered entry: {stdout}"
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn add_with_a_named_plugin_pins_the_descriptor_and_refuses_an_unknown_one() {
    let dir = scratch("plugin");
    let config = write_project(&dir);
    let lib = test_clap_library();

    let (status, _stdout, _) = carma(
        &dir,
        &[
            "instrument",
            "add",
            lib.to_str().unwrap(),
            "--id",
            "tone",
            "--plugin",
            "dev.carma.test-clap",
            "-c",
            "project.json",
        ],
    );
    ok(status);
    let entries = instruments(&config);
    assert_eq!(entries[0]["id"], "tone");
    assert_eq!(entries[0]["plugin"], "dev.carma.test-clap");

    // A plugin id the library does not expose is refused and nothing is
    // registered.
    let (status, _stdout, stderr) = carma(
        &dir,
        &[
            "instrument",
            "add",
            lib.to_str().unwrap(),
            "--id",
            "bogus",
            "--plugin",
            "dev.carma.nope",
            "-c",
            "project.json",
        ],
    );
    assert!(!status.success(), "an unknown plugin id must fail");
    assert!(
        stderr.contains("dev.carma.nope"),
        "the error must name the id: {stderr}"
    );
    assert_eq!(
        instruments(&config).as_array().unwrap().len(),
        1,
        "a refused add must not register anything"
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn add_refuses_duplicate_ids() {
    let dir = scratch("dupe");
    let _config = write_project(&dir);
    let lib = test_clap_library();

    let (status, _, _) = carma(
        &dir,
        &[
            "instrument",
            "add",
            lib.to_str().unwrap(),
            "--id",
            "dup",
            "-c",
            "project.json",
        ],
    );
    ok(status);
    let (status, _, stderr) = carma(
        &dir,
        &[
            "instrument",
            "add",
            lib.to_str().unwrap(),
            "--id",
            "dup",
            "-c",
            "project.json",
        ],
    );
    assert!(!status.success(), "a duplicate id must be refused");
    assert!(
        stderr.contains("dup"),
        "the error must name the duplicate id: {stderr}"
    );
    std::fs::remove_dir_all(&dir).ok();
}
