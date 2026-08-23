use std::{fs, path::PathBuf};

use serde::{Deserialize, Serialize};
use trading_research::oos_lifecycle::OosRuntimeLayout;

#[derive(Debug, Deserialize, PartialEq, Serialize)]
struct SampleState {
    sequence: u64,
}

fn temp_root(name: &str) -> PathBuf {
    let unique = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    std::env::temp_dir().join(format!(
        "trading-system-shared-oos-{name}-{}-{unique}",
        std::process::id()
    ))
}

#[test]
fn layout_initializes_exact_csv_headers_and_round_trips_typed_json() {
    let root = temp_root("round-trip");
    let layout = OosRuntimeLayout::new(&root, "state.json", "report.json");

    layout.ensure_empty_output_dir().unwrap();
    layout
        .initialize_csv_set(&[("events.csv", "a,b"), ("audit.csv", "x,y")])
        .unwrap();
    let report = SampleState { sequence: 7 };
    let state = SampleState { sequence: 8 };
    layout
        .persist_json_pair((&report, "report"), (&state, "state"))
        .unwrap();

    assert_eq!(
        fs::read_to_string(layout.path("events.csv")).unwrap(),
        "a,b\n"
    );
    assert_eq!(
        fs::read_to_string(layout.path("audit.csv")).unwrap(),
        "x,y\n"
    );
    assert_eq!(
        fs::read_to_string(layout.path("report.json")).unwrap(),
        "{\n  \"sequence\": 7\n}\n"
    );
    assert_eq!(
        fs::read_to_string(layout.path("state.json")).unwrap(),
        "{\n  \"sequence\": 8\n}\n"
    );
    let restored: SampleState = layout.load_json("state.json", "test state").unwrap();
    assert_eq!(restored, state);
    fs::remove_dir_all(root).ok();
}

#[test]
fn layout_rejects_non_empty_output_directory_without_mutating_it() {
    let root = temp_root("non-empty");
    fs::create_dir_all(&root).unwrap();
    fs::write(root.join("keep.txt"), "keep").unwrap();
    let layout = OosRuntimeLayout::new(&root, "state.json", "report.json");

    let error = layout.ensure_empty_output_dir().unwrap_err();

    assert!(error.to_string().contains("output directory is not empty"));
    assert_eq!(fs::read_to_string(root.join("keep.txt")).unwrap(), "keep");
    fs::remove_dir_all(root).ok();
}

#[test]
fn typed_load_error_includes_the_caller_artifact_label() {
    let root = temp_root("load-error");
    fs::create_dir_all(&root).unwrap();
    fs::write(root.join("state.json"), "not-json").unwrap();
    let layout = OosRuntimeLayout::new(&root, "state.json", "report.json");

    let error = layout
        .load_json::<SampleState>("state.json", "M3 future state")
        .unwrap_err();

    assert!(error.to_string().contains("M3 future state"));
    fs::remove_dir_all(root).ok();
}

#[test]
fn pair_persistence_keeps_the_callers_write_order_when_second_write_fails() {
    let root = temp_root("ordered-failure");
    fs::create_dir_all(root.join("state.json")).unwrap();
    let layout = OosRuntimeLayout::new(&root, "state.json", "report.json");
    let report = SampleState { sequence: 11 };
    let state = SampleState { sequence: 12 };

    let error = layout
        .persist_json_pair((&report, "report"), (&state, "state"))
        .unwrap_err();

    assert!(error.to_string().contains("state"));
    assert_eq!(
        fs::read_to_string(root.join("report.json")).unwrap(),
        "{\n  \"sequence\": 11\n}\n"
    );
    fs::remove_dir_all(root).ok();
}

#[test]
fn buffered_pair_persistence_preserves_pretty_json_without_trailing_newline() {
    let root = temp_root("buffered-pair");
    let layout = OosRuntimeLayout::new(&root, "state.json", "report.json");
    let state = SampleState { sequence: 21 };
    let report = SampleState { sequence: 22 };

    layout
        .persist_json_pair_buffered((&state, "state"), (&report, "report"))
        .unwrap();

    assert_eq!(
        fs::read_to_string(root.join("state.json")).unwrap(),
        "{\n  \"sequence\": 21\n}"
    );
    assert_eq!(
        fs::read_to_string(root.join("report.json")).unwrap(),
        "{\n  \"sequence\": 22\n}"
    );
    fs::remove_dir_all(root).ok();
}

#[test]
fn layout_scopes_exclusive_update_lock_to_its_output_directory() {
    let root = temp_root("update-lock");
    let layout = OosRuntimeLayout::new(&root, "state.json", "report.json");

    let lock = layout
        .acquire_update_lock("update.lock", "test update is already running")
        .unwrap();
    let error = layout
        .acquire_update_lock("update.lock", "test update is already running")
        .unwrap_err();

    assert!(error.to_string().contains("test update is already running"));
    drop(lock);
    layout
        .acquire_update_lock("update.lock", "test update is already running")
        .unwrap();
    fs::remove_dir_all(root).ok();
}
