use std::path::{Path, PathBuf};

use super::*;

const CURRENT_DEPTH_BEHAVIOR_HEADER: &str = "window_start_ms,window_secs,row_count,bid_pulling_count,ask_pulling_count,bid_refill_count,ask_refill_count,execute_count,cancel_qty_est,add_qty,execute_qty_est,max_churn_score,max_vacuum_score,bid_add_then_cancel_qty,ask_add_then_cancel_qty,bid_cancel_then_refill_qty,ask_cancel_then_refill_qty,bid_add_then_cancel_share,ask_add_then_cancel_share,bid_cancel_then_refill_share,ask_cancel_then_refill_share";

fn depth_behavior_row(window_start_ms: i64) -> DepthBehaviorWindowRow {
    DepthBehaviorWindowRow {
        window_start_ms,
        window_secs: 1,
        row_count: 4,
        bid_pulling_count: 1,
        ask_pulling_count: 1,
        bid_refill_count: 1,
        ask_refill_count: 1,
        execute_count: 1,
        cancel_qty_est: 2.0,
        add_qty: 3.0,
        execute_qty_est: 0.5,
        max_churn_score: 0.25,
        max_vacuum_score: 0.75,
        bid_add_then_cancel_qty: 0.4,
        ask_add_then_cancel_qty: 0.5,
        bid_cancel_then_refill_qty: 0.2,
        ask_cancel_then_refill_qty: 0.3,
        bid_add_then_cancel_share: 0.1,
        ask_add_then_cancel_share: 0.2,
        bid_cancel_then_refill_share: 0.05,
        ask_cancel_then_refill_share: 0.06,
    }
}

fn legacy_siblings(path: &Path) -> Vec<PathBuf> {
    let prefix = format!("{}.", path.file_stem().unwrap().to_string_lossy());
    std::fs::read_dir(path.parent().unwrap())
        .expect("read temporary directory")
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|candidate| {
            let name = candidate.file_name().unwrap().to_string_lossy();
            name.starts_with(&prefix) && name.contains(".legacy.")
        })
        .collect()
}

#[test]
fn depth_behavior_append_rotates_legacy_header() {
    let path = std::env::temp_dir().join(format!(
        "depth-behavior-schema-rotation-{}-{}.csv",
        std::process::id(),
        chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default()
    ));
    let legacy_fixture = "legacy_a,legacy_b\nold,record\n";
    std::fs::write(&path, legacy_fixture).expect("write legacy depth behavior fixture");

    append_depth_behavior_window_csv(&path, &[depth_behavior_row(1_000)])
        .expect("append first current depth behavior row");

    let current = std::fs::read_to_string(&path).expect("read current depth behavior csv");
    let current_lines = current.lines().collect::<Vec<_>>();
    assert_eq!(current_lines[0], CURRENT_DEPTH_BEHAVIOR_HEADER);
    assert_eq!(current_lines.len(), 2);
    assert!(
        current_lines
            .iter()
            .all(|line| line.split(',').count() == 21)
    );

    let legacy = legacy_siblings(&path);
    assert_eq!(legacy.len(), 1);
    assert_eq!(
        std::fs::read_to_string(&legacy[0]).expect("read rotated legacy fixture"),
        legacy_fixture
    );

    append_depth_behavior_window_csv(&path, &[depth_behavior_row(2_000)])
        .expect("append second current depth behavior row");
    assert_eq!(legacy_siblings(&path).len(), 1);
    assert_eq!(
        std::fs::read_to_string(&path)
            .expect("read twice-appended depth behavior csv")
            .lines()
            .count(),
        3
    );

    let _ = std::fs::remove_file(path);
    for legacy_path in legacy {
        let _ = std::fs::remove_file(legacy_path);
    }
}

#[test]
fn managed_path_lock_blocks_depth_behavior_append() {
    let path = std::env::temp_dir().join(format!(
        "depth-behavior-path-lock-{}-{}.csv",
        std::process::id(),
        chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default()
    ));
    let _ = std::fs::remove_file(&path);
    let holder_path = path.clone();
    let append_path = path.clone();
    let (locked_tx, locked_rx) = std::sync::mpsc::channel();
    let (release_tx, release_rx) = std::sync::mpsc::channel();
    let (append_done_tx, append_done_rx) = std::sync::mpsc::channel();
    let holder = std::thread::spawn(move || {
        trading_infra::storage::managed_csv::with_path_lock(&holder_path, || {
            locked_tx.send(()).expect("signal held path lock");
            release_rx.recv().expect("release held path lock");
            Ok(())
        })
        .expect("hold managed path lock");
    });
    locked_rx.recv().expect("path lock acquired");

    let appender = std::thread::spawn(move || {
        append_depth_behavior_window_csv(
            &append_path,
            &[DepthBehaviorWindowRow {
                window_start_ms: 1_000,
                window_secs: 1,
                row_count: 1,
                bid_pulling_count: 0,
                ask_pulling_count: 0,
                bid_refill_count: 1,
                ask_refill_count: 0,
                execute_count: 0,
                cancel_qty_est: 0.0,
                add_qty: 1.0,
                execute_qty_est: 0.0,
                max_churn_score: 0.0,
                max_vacuum_score: 0.0,
                bid_add_then_cancel_qty: 0.0,
                ask_add_then_cancel_qty: 0.0,
                bid_cancel_then_refill_qty: 0.0,
                ask_cancel_then_refill_qty: 0.0,
                bid_add_then_cancel_share: 0.0,
                ask_add_then_cancel_share: 0.0,
                bid_cancel_then_refill_share: 0.0,
                ask_cancel_then_refill_share: 0.0,
            }],
        )
        .expect("append after path lock release");
        append_done_tx.send(()).expect("signal append complete");
    });

    assert!(
        append_done_rx
            .recv_timeout(std::time::Duration::from_millis(100))
            .is_err(),
        "depth behavior append must wait for managed rotation lock"
    );
    release_tx.send(()).expect("release path lock");
    append_done_rx
        .recv_timeout(std::time::Duration::from_secs(2))
        .expect("append completes after release");
    holder.join().expect("join lock holder");
    appender.join().expect("join appender");
    let contents = std::fs::read_to_string(&path).expect("read depth behavior csv");
    assert!(contents.contains("1000,1,1"));
    let _ = std::fs::remove_file(path);
}
