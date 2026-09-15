use std::{
    fs,
    process::Command,
    thread,
    time::{Duration, Instant},
};

#[test]
fn protocol_flag_reports_the_candidate_binary_protocol_without_starting_server() {
    let output = Command::new(env!("CARGO_BIN_EXE_binance_rest_gateway"))
        .arg("--protocol")
        .env("BINANCE_REST_GATEWAY_BIND", "not-a-socket-address")
        .output()
        .expect("run gateway protocol probe");

    assert!(output.status.success());
    assert_eq!(
        String::from_utf8(output.stdout).unwrap().trim(),
        "binance-rest-gateway-v2"
    );
}

#[cfg(unix)]
#[test]
fn terminate_flushes_observability_and_leaves_no_active_file() {
    let directory = std::env::temp_dir().join(format!(
        "binance-gateway-observability-shutdown-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&directory);
    fs::create_dir_all(&directory).unwrap();

    let mut child = Command::new(env!("CARGO_BIN_EXE_binance_rest_gateway"))
        .env("TRADING_OBSERVABILITY_DIR", &directory)
        .env("TRADING_OBSERVABILITY_TERMINAL", "0")
        .env("TRADING_SESSION_ID", "gateway-shutdown-test")
        .env("BINANCE_REST_GATEWAY_BIND", "127.0.0.1:0")
        .env(
            "BINANCE_REST_GATEWAY_STATE_PATH",
            directory.join("gateway-state.json"),
        )
        .spawn()
        .expect("start gateway");

    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        let running = trading_infra::observability::read_health_snapshots(&directory)
            .unwrap_or_default()
            .iter()
            .any(|snapshot| snapshot.writer_state == "RUNNING");
        if running {
            break;
        }
        thread::sleep(Duration::from_millis(20));
    }
    assert!(
        trading_infra::observability::read_health_snapshots(&directory)
            .unwrap_or_default()
            .iter()
            .any(|snapshot| snapshot.writer_state == "RUNNING"),
        "gateway writer did not become ready"
    );

    let result = unsafe { libc::kill(child.id() as libc::pid_t, libc::SIGTERM) };
    assert_eq!(result, 0, "send SIGTERM to gateway");
    let status = child.wait().expect("wait for gateway shutdown");
    assert!(
        status.success(),
        "gateway did not shut down gracefully: {status}"
    );

    let snapshots = trading_infra::observability::read_health_snapshots(&directory).unwrap();
    assert!(
        snapshots
            .iter()
            .any(|snapshot| snapshot.writer_state == "STOPPED"),
        "writer did not persist its stopped state"
    );
    let names = fs::read_dir(&directory)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect::<Vec<_>>();
    assert!(
        names.iter().all(|name| !name.ends_with(".active.jsonl")),
        "graceful shutdown left an active JSONL file: {names:?}"
    );
    assert!(
        names.iter().any(|name| name.ends_with(".jsonl.gz")),
        "graceful shutdown did not publish a gzip archive: {names:?}"
    );

    fs::remove_dir_all(directory).unwrap();
}
