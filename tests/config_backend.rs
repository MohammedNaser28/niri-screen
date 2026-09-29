//! Configuration backend integration tests over `tests/fixtures`.
//!
//! Write tests copy their fixture tree to a temp dir first; read-only tests
//! run directly on the fixtures. Golden tests compare resulting files
//! byte-for-byte against `expected/...` files. Regenerate with
//! `BLESS=1 cargo test --test config_backend` after manually reviewing diffs.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use niri_display_manager::config::{ConfigError, ConfigStore, ConfigUpdate};
use niri_display_manager::domain::Transform;

fn fixtures() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
}

fn temp_copy(name: &str, fixture_dir: &str) -> PathBuf {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let n = COUNTER.fetch_add(1, Ordering::SeqCst);
    let dest = std::env::temp_dir().join(format!(
        "ndm-config-test-{}-{}-{name}",
        std::process::id(),
        n
    ));
    copy_dir(&fixtures().join(fixture_dir), &dest);
    dest
}

fn copy_dir(src: &Path, dest: &Path) {
    std::fs::create_dir_all(dest).unwrap();
    for entry in std::fs::read_dir(src).unwrap() {
        let entry = entry.unwrap();
        let target = dest.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_dir(&entry.path(), &target);
        } else {
            std::fs::copy(entry.path(), target).unwrap();
        }
    }
}

fn full_update() -> ConfigUpdate {
    ConfigUpdate {
        mode: Some("1920x1080@144.000".to_string()),
        scale: 1.25,
        x: 0,
        y: 0,
        transform: Transform::Normal,
        enabled: true,
    }
}

/// Compare `path` byte-for-byte with the golden file, or rewrite the golden
/// file when BLESS=1 (review the diff before committing).
fn assert_golden(path: &Path, fixture_dir: &str, expected_rel: &str) {
    let expected = fixtures().join(fixture_dir).join(expected_rel);
    let actual = std::fs::read(path).unwrap();
    if std::env::var("BLESS").is_ok() {
        if let Some(parent) = expected.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        std::fs::write(&expected, &actual).unwrap();
        return;
    }
    let want = std::fs::read(&expected).unwrap_or_else(|_| {
        panic!(
            "golden file missing: {} (run with BLESS=1 to create)",
            expected.display()
        )
    });
    assert_eq!(
        actual,
        want,
        "golden mismatch for {}\n--- actual ---\n{}\n--- expected ---\n{}",
        path.display(),
        String::from_utf8_lossy(&actual),
        String::from_utf8_lossy(&want),
    );
}

// --- include resolution ---

#[test]
fn graph_order_split_config() {
    let store = ConfigStore::new(fixtures().join("split").join("config.kdl"));
    let graph = store.resolve().unwrap();
    let names: Vec<String> = graph
        .files
        .iter()
        .map(|f| f.path.file_name().unwrap().to_string_lossy().into_owned())
        .collect();
    assert_eq!(names, vec!["config.kdl", "input.kdl", "display.kdl"]);
}

#[test]
fn nested_include_resolves_relative_to_includer() {
    let store = ConfigStore::new(fixtures().join("nested-includes").join("config.kdl"));
    let graph = store.resolve().unwrap();
    assert_eq!(graph.files.len(), 4);
    let loc = store.find_output("eDP-1").unwrap();
    assert!(
        loc.file.ends_with("cfg/monitors.kdl"),
        "got {}",
        loc.file.display()
    );
    assert_eq!(loc.line, 2);
}

#[test]
fn missing_include_error_names_file_includer_and_line() {
    let store = ConfigStore::new(fixtures().join("missing-include").join("config.kdl"));
    let err = store.resolve().unwrap_err();
    let msg = err.to_string();
    assert!(msg.contains("nope.kdl"), "unexpected: {msg}");
    assert!(msg.contains("missing-include"), "unexpected: {msg}");
    assert!(msg.contains(":2"), "unexpected: {msg}");
    assert!(matches!(err, ConfigError::IncludeNotFound { .. }));
}

#[test]
fn include_cycle_reports_chain() {
    let store = ConfigStore::new(fixtures().join("cyclic-includes").join("a.kdl"));
    let err = store.resolve().unwrap_err();
    let msg = err.to_string();
    assert!(msg.contains("cycle"), "unexpected: {msg}");
    assert!(msg.contains("a.kdl"), "unexpected: {msg}");
    assert!(msg.contains("b.kdl"), "unexpected: {msg}");
    assert!(matches!(err, ConfigError::IncludeCycle { .. }));
}

#[test]
fn duplicate_include_parses_once_and_finds_output() {
    let store = ConfigStore::new(fixtures().join("duplicate-include").join("config.kdl"));
    let graph = store.resolve().unwrap();
    assert_eq!(graph.files.len(), 2);
    // One definition site, not ambiguity.
    store.find_output("eDP-1").unwrap();
}

#[test]
fn optional_missing_include_is_skipped() {
    let store = ConfigStore::new(fixtures().join("optional-include").join("config.kdl"));
    let graph = store.resolve().unwrap();
    assert_eq!(graph.files.len(), 1);
    assert_eq!(graph.files[0].skipped_optional.len(), 1);
    store.find_output("eDP-1").unwrap();
}

#[test]
fn v1_only_syntax_still_edits_by_span() {
    // `include optional=true "..."` (property before argument) is valid KDL
    // v1 / Niri syntax but rejected by the KDL v2 grammar. The backend must
    // handle such files, not just v2-clean ones.
    let root = temp_copy("v1syntax", "optional-include");
    let store = ConfigStore::new(root.join("config.kdl"));
    let change = store.update_output("eDP-1", &full_update()).unwrap();
    assert_eq!(change.file, root.join("config.kdl"));
    let text = std::fs::read_to_string(root.join("config.kdl")).unwrap();
    assert!(text.contains("scale 1.25"), "scale not updated:\n{text}");
    assert!(
        text.contains("include optional=true \"absent.kdl\""),
        "include line altered:\n{text}"
    );
}

// --- output discovery ---

#[test]
fn find_output_in_root_with_line() {
    let store = ConfigStore::new(fixtures().join("simple").join("config.kdl"));
    let loc = store.find_output("eDP-1").unwrap();
    assert!(loc.file.ends_with("simple/config.kdl"));
    assert_eq!(loc.line, 10);
}

#[test]
fn find_missing_output_lists_searched_files() {
    let store = ConfigStore::new(fixtures().join("split").join("config.kdl"));
    let err = store.find_output("DP-99").unwrap_err();
    let msg = err.to_string();
    assert!(msg.contains("DP-99"), "unexpected: {msg}");
    assert!(msg.contains("not found"), "unexpected: {msg}");
    assert!(msg.contains("display.kdl"), "unexpected: {msg}");
    assert!(matches!(err, ConfigError::OutputNotFound { .. }));
}

#[test]
fn duplicate_output_error_lists_all_locations() {
    let store = ConfigStore::new(fixtures().join("duplicate-output").join("config.kdl"));
    let err = store.find_output("DP-1").unwrap_err();
    let msg = err.to_string();
    assert!(msg.contains("multiple"), "unexpected: {msg}");
    assert!(
        msg.contains("duplicate-output/config.kdl:3"),
        "unexpected: {msg}"
    );
    assert!(msg.contains("cfg/display.kdl:1"), "unexpected: {msg}");
    assert!(matches!(err, ConfigError::AmbiguousOutput { .. }));
}

#[test]
fn invalid_kdl_reports_path() {
    let store = ConfigStore::new(fixtures().join("invalid").join("config.kdl"));
    let err = store.resolve().unwrap_err();
    let msg = err.to_string();
    assert!(msg.contains("invalid/config.kdl"), "unexpected: {msg}");
    assert!(matches!(err, ConfigError::InvalidConfig { .. }));
}

#[test]
fn io_error_for_missing_root() {
    let store = ConfigStore::new(fixtures().join("does-not-exist").join("config.kdl"));
    let err = store.resolve().unwrap_err();
    let msg = err.to_string();
    assert!(msg.contains("does-not-exist"), "unexpected: {msg}");
    assert!(matches!(err, ConfigError::Io { .. }));
}

// --- surgical editing + goldens (on temp copies) ---

#[test]
fn golden_formatting_scale_change() {
    let root = temp_copy("formatting", "formatting");
    let store = ConfigStore::new(root.join("config.kdl"));
    let change = store.update_output("eDP-1", &full_update()).unwrap();
    assert_eq!(change.line, 3);
    assert_golden(
        &root.join("config.kdl"),
        "formatting",
        "expected/config.kdl",
    );
}

#[test]
fn golden_split_update_in_included_file() {
    let root = temp_copy("split", "split");
    let before_root = std::fs::read(root.join("config.kdl")).unwrap();
    let store = ConfigStore::new(root.join("config.kdl"));
    let update = ConfigUpdate {
        mode: Some("2560x1440@59.951".to_string()),
        scale: 1.5,
        x: 2560,
        y: 0,
        transform: Transform::Normal,
        enabled: true,
    };
    let change = store.update_output("HDMI-A-1", &update).unwrap();
    assert!(
        change.file.ends_with("cfg/display.kdl"),
        "got {}",
        change.file.display()
    );
    assert_eq!(change.line, 9);
    // Root file untouched.
    assert_eq!(std::fs::read(root.join("config.kdl")).unwrap(), before_root);
    assert_golden(
        &root.join("cfg").join("display.kdl"),
        "split",
        "expected-display.kdl",
    );
}

#[test]
fn golden_disable_renders_lone_off() {
    let root = temp_copy("disable", "simple");
    let store = ConfigStore::new(root.join("config.kdl"));
    let update = ConfigUpdate {
        enabled: false,
        ..full_update()
    };
    store.update_output("eDP-1", &update).unwrap();
    assert_golden(&root.join("config.kdl"), "simple", "expected-disabled.kdl");
}

#[test]
fn golden_transform_insert() {
    let root = temp_copy("transform", "simple");
    let store = ConfigStore::new(root.join("config.kdl"));
    let update = ConfigUpdate {
        transform: Transform::Flipped90,
        ..full_update()
    };
    store.update_output("eDP-1", &update).unwrap();
    assert_golden(&root.join("config.kdl"), "simple", "expected-transform.kdl");
}
