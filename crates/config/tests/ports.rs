//! Catalog behavior at the file boundary: missing reads, malformed catalog
//! errors, locked concurrent writes, atomic replacement and unbind semantics.

use std::path::{Path, PathBuf};

use config::{bind_port, read_catalog, unbind_port, BindingDirection, PortBinding};

fn scratch(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("carma_ports_{}_{}", label, std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn binding(key: &str, device: &str, channels: &[u32]) -> PortBinding {
    PortBinding {
        device_key: key.into(),
        device: device.into(),
        channels: channels.to_vec(),
    }
}

fn catalog_path(dir: &Path) -> PathBuf {
    dir.join("devices/ports.json")
}

#[test]
fn missing_catalog_reads_empty_without_creating_anything() {
    let dir = scratch("missing");
    let path = catalog_path(&dir);
    let catalog = read_catalog(&path).unwrap();
    assert!(catalog.inputs.is_empty() && catalog.outputs.is_empty());
    assert!(!path.exists());
    assert!(!dir.join("devices").exists());
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn malformed_json_and_invalid_bindings_are_errors() {
    let dir = scratch("invalid");
    let path = catalog_path(&dir);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    for text in [
        "{not json",
        r#"{"inputs":[]}"#,
        r#"{"inputs":{"in":{"device_key":"k","device":"d","channels":[]}}}"#,
        r#"{"inputs":{"in":{"device_key":"k","device":"d","channels":[0]}}}"#,
        r#"{"inputs":{"in":{"device_key":"","device":"d","channels":[1]}}}"#,
        r#"{"inputs":{"in":{"device_key":"k","device":"d","channels":[1,1]}}}"#,
    ] {
        std::fs::write(&path, text).unwrap();
        assert!(read_catalog(&path).is_err(), "must reject {text}");
    }
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn bind_overwrites_unbind_removes_both_maps_and_writes_atomically() {
    let dir = scratch("bind");
    let path = catalog_path(&dir);
    let catalog = bind_port(
        &path,
        BindingDirection::Input,
        "in",
        binding("fake-input-1", "Fake Input 1", &[2]),
    )
    .unwrap();
    assert_eq!(catalog.inputs["in"].device_key, "fake-input-1");

    let catalog = bind_port(
        &path,
        BindingDirection::Input,
        "in",
        binding("fake-input-2", "Fake Input 2", &[1, 2]),
    )
    .unwrap();
    assert_eq!(catalog.inputs.len(), 1);
    assert_eq!(catalog.inputs["in"].device_key, "fake-input-2");

    bind_port(
        &path,
        BindingDirection::Input,
        "same",
        binding("fake-input-1", "Fake Input 1", &[2]),
    )
    .unwrap();
    bind_port(
        &path,
        BindingDirection::Output,
        "same",
        binding("fake-headphones", "Fake Headphones", &[1, 2]),
    )
    .unwrap();
    let catalog = unbind_port(&path, "same").unwrap();
    assert!(!catalog.inputs.contains_key("same") && !catalog.outputs.contains_key("same"));

    let stray: Vec<String> = std::fs::read_dir(path.parent().unwrap())
        .unwrap()
        .filter_map(Result::ok)
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.contains(".tmp"))
        .collect();
    assert!(stray.is_empty(), "temp files left behind: {stray:?}");
    assert!(unbind_port(&path, "missing").is_err());
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn concurrent_writers_keep_both_distinct_aliases() {
    let dir = scratch("concurrent");
    let path = catalog_path(&dir);
    let handles: Vec<_> = (0..8)
        .map(|i| {
            let path = path.clone();
            std::thread::spawn(move || {
                bind_port(
                    &path,
                    BindingDirection::Input,
                    &format!("alias{i}"),
                    binding("fake-input-2", "Fake Input 2", &[1, 2]),
                )
                .unwrap();
            })
        })
        .collect();
    for handle in handles {
        handle.join().unwrap();
    }
    let catalog = read_catalog(&path).unwrap();
    for i in 0..8 {
        assert!(catalog.inputs.contains_key(&format!("alias{i}")));
    }
    std::fs::remove_dir_all(&dir).ok();
}
