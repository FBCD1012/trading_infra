use std::{
    fs,
    process::Command,
    thread,
    time::{Duration, Instant},
};

#[cfg(unix)]
#[test]
fn terminate_flushes_path_raw_observability() {
    let root = std::env::temp_dir().join(format!(
        "path-raw-observability-shutdown-{}",
        std::process::id()
    ));
    let observability = root.join("observability");
    let output = root.join("output");
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&observability).unwrap();
    fs::create_dir_all(&output).unwrap();

    let mut child = Command::new(env!("CARGO_BIN_EXE_ten_minute_path_structure_raw_oos"))
        .args([
            "--liquidity-url",
            "http://127.0.0.1:9/v1/liquidity/snapshot",
            "--output-dir",
            output.to_str().unwrap(),
            "--interval-ms",
            "20",
            "--request-timeout-ms",
            "20",
        ])
        .env("TRADING_OBSERVABILITY_DIR", &observability)
        .env("TRADING_OBSERVABILITY_TERMINAL", "0")
        .env("TRADING_SESSION_ID", "path-raw-shutdown-test")
        .spawn()
        .expect("start path RAW collector");

    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        let running = trading_infra::observability::read_health_snapshots(&observability)
            .unwrap_or_default()
            .iter()
            .any(|snapshot| snapshot.writer_state == "RUNNING");
        if running {
            break;
        }
        thread::sleep(Duration::from_millis(20));
    }
    assert!(
        trading_infra::observability::read_health_snapshots(&observability)
            .unwrap_or_default()
            .iter()
            .any(|snapshot| snapshot.writer_state == "RUNNING"),
        "path RAW writer did not become ready"
    );

    let kill = Command::new("kill")
        .args(["-TERM", &child.id().to_string()])
        .status()
        .expect("send SIGTERM to path RAW collector");
    assert!(kill.success());
    let status = child.wait().expect("wait for path RAW shutdown");
    assert!(
        status.success(),
        "path RAW did not shut down gracefully: {status}"
    );

    let snapshots = trading_infra::observability::read_health_snapshots(&observability).unwrap();
    assert!(
        snapshots
            .iter()
            .any(|snapshot| snapshot.writer_state == "STOPPED"),
        "writer did not persist its stopped state"
    );
    let names = fs::read_dir(&observability)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect::<Vec<_>>();
    assert!(
        names.iter().all(|name| !name.ends_with(".active.jsonl")),
        "graceful shutdown left an active JSONL file: {names:?}"
    );
    assert!(names.iter().any(|name| name.ends_with(".jsonl.gz")));

    fs::remove_dir_all(root).unwrap();
}
