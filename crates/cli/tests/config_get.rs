//! Command-boundary tests for `carma config get`: reads a dot+index JSON path
//! out of a project file, or the whole document, and reports a missing file or
//! path as a non-zero exit.

use std::process::Command;

fn scratch(label: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("carma_cli_{}_{}", label, std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn config_get_resolves_a_dot_index_path() {
    let dir = scratch("cfgget");
    std::fs::write(
        dir.join("project.json"),
        r#"{"tempo":[{"bpm":120}],"name":"demo"}"#,
    )
    .unwrap();

    let out = Command::new(env!("CARGO_BIN_EXE_carma"))
        .args(["config", "get", "tempo[0].bpm"])
        .current_dir(&dir)
        .output()
        .expect("carma must run");
    assert!(
        out.status.success(),
        "must exit 0: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "120");

    // Whole document when no path is given.
    let out = Command::new(env!("CARGO_BIN_EXE_carma"))
        .args(["config", "get"])
        .current_dir(&dir)
        .output()
        .expect("carma must run");
    assert!(out.status.success());
    let json: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(json["name"], "demo");

    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn config_get_uses_the_config_override_and_errors_on_missing() {
    let dir = scratch("cfgmissing");
    let file = dir.join("other.json");
    std::fs::write(&file, r#"{"meter":[{"numerator":4}]}"#).unwrap();

    // --config points elsewhere; a missing path is a hard failure.
    let out = Command::new(env!("CARGO_BIN_EXE_carma"))
        .args([
            "config",
            "get",
            "--config",
            file.to_string_lossy().as_ref(),
            "nope",
        ])
        .current_dir(&dir)
        .output()
        .expect("carma must run");
    assert!(!out.status.success(), "an unresolved path must fail");
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("not found"),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );

    // A file that does not exist is an error, not empty output.
    let out = Command::new(env!("CARGO_BIN_EXE_carma"))
        .args(["config", "get", "--config", "missing.json"])
        .current_dir(&dir)
        .output()
        .expect("carma must run");
    assert!(!out.status.success(), "a missing file must fail");

    std::fs::remove_dir_all(&dir).ok();
}
