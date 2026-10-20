use std::{
    env, fs,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::Command,
    thread,
    time::{Duration, Instant},
};

#[test]
fn raw_entrypoint_and_default_directory_are_unambiguous() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let wrapper = fs::read_to_string(root.join("scripts/start_path_risk_v2_raw_oos.sh")).unwrap();
    assert!(wrapper.contains("start_path_risk_v2_live_oos.sh"));
    assert!(wrapper.contains("exec bash"));
    for name in [
        "start_path_risk_v2_live_oos.sh",
        "start_ten_minute_path_risk_v2_future_oos.sh",
    ] {
        let script = fs::read_to_string(root.join("scripts").join(name)).unwrap();
        assert!(script.contains("ten_minute_path_risk_v2_raw_future_oos_v2"));
        assert!(!script.contains("ten_minute_path_risk_v2_future_oos_v1"));
    }
}

#[test]
fn live_oos_launcher_starts_only_path_risk_feature_producer_and_oos() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let script = root.join("scripts/start_path_risk_v2_live_oos.sh");
    let source = fs::read_to_string(&script).expect("Path Risk V2 live OOS launcher");

    assert!(source.contains("scripts/start_ten_minute_path_risk_v2_future_oos.sh"));
    assert!(source.contains("liquidity-serve"));
    assert!(source.contains("/v1/liquidity/health"));
    assert!(source.contains("TRADING_RUNTIME_ROOT"));
    assert!(source.contains("scripts/lib/process_tree.sh"));
    assert!(source.contains("FEATURE_PRODUCER_OWNED"));
    assert!(source.contains("--config"));
    assert!(source.contains("--bind"));
    assert!(source.contains("--liquidity-binary"));
    assert!(source.contains("FEATURE_PRODUCER_LOG=\"${OUTPUT_DIR}.liquidity.log\""));
    assert!(!source.contains("mkdir -p \"$OUTPUT_DIR\""));
    assert!(source.contains("--candidate-dir"));
    assert!(source.contains("--feature-tape"));
    assert!(source.contains("--settlement-tape"));
    assert!(source.contains("--output-dir"));
    assert!(!source.contains("scripts/start_research_supervised.sh"));
    assert!(!source.contains("scripts/start_services.sh"));
    assert!(!source.contains("polymarket-probability"));
    assert!(!source.contains(" trading_system run "));
}

#[test]
fn live_oos_launcher_recovers_when_reused_liquidity_disappears() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let script = root.join("scripts/start_path_risk_v2_live_oos.sh");
    let temp = temp_dir();
    let fake_bin_dir = temp.join("bin");
    let candidate = temp.join("candidate");
    let output_dir = temp.join("runtime");
    let feature_tape = temp.join("features.csv");
    let settlement_tape = temp.join("settlements.csv");
    let config = temp.join("config.yaml");
    let health_seen = temp.join("health-seen");
    let producer_started = temp.join("producer-started");
    let fake_liquidity = temp.join("fake-liquidity.sh");
    let fake_research = temp.join("fake-research.sh");
    let console_log = temp.join("console.log");
    fs::create_dir_all(&fake_bin_dir).unwrap();
    fs::create_dir_all(&candidate).unwrap();
    fs::write(candidate.join("candidate.marker"), b"fixture").unwrap();
    fs::write(&feature_tape, b"features\n").unwrap();
    fs::write(&settlement_tape, b"settlements\n").unwrap();
    fs::write(
        &config,
        "liquidity:\n  path_risk_v2_feature_tape_enabled: true\n",
    )
    .unwrap();

    write_executable(
        &fake_bin_dir.join("curl"),
        r#"#!/usr/bin/env bash
if [[ ! -f "$FAKE_HEALTH_SEEN" ]]; then
  touch "$FAKE_HEALTH_SEEN"
  exit 0
fi
[[ -f "$FAKE_PRODUCER_STARTED" ]]
"#,
    );
    write_executable(
        &fake_liquidity,
        r#"#!/usr/bin/env bash
touch "$FAKE_PRODUCER_STARTED"
trap 'exit 0' INT TERM
while true; do sleep 1; done
"#,
    );
    write_executable(
        &fake_research,
        r#"#!/usr/bin/env bash
set -euo pipefail
if [[ "$*" == *" oos-raw-v2 init "* ]]; then
  while [[ $# -gt 0 ]]; do
    if [[ "$1" == "--output-dir" ]]; then output_dir="$2"; break; fi
    shift
  done
  mkdir -p "$output_dir"
  printf '{"schema_version":"ten_minute_path_risk_v2_future_oos_identity.v2","oos_start_ms":0}\n' > "$output_dir/path_risk_v2_future_oos_identity_v2.json"
  printf '{"updated_at_ms":0,"events":[],"actionable":false}\n' > "$output_dir/path_risk_v2_future_oos_state_v2.json"
  printf '{"prediction_rows":0,"complete_rows":0,"complete_windows":0,"release_ready":false,"blockers":[]}\n' > "$output_dir/path_risk_v2_future_oos_report_v2.json"
fi
"#,
    );

    let inherited_path = env::var_os("PATH").unwrap_or_default();
    let mut executable_paths = vec![fake_bin_dir.clone()];
    executable_paths.extend(env::split_paths(&inherited_path));
    let joined_path = env::join_paths(executable_paths).unwrap();
    let stdout = fs::File::create(&console_log).unwrap();
    let stderr = stdout.try_clone().unwrap();
    let mut child = Command::new("bash")
        .arg(&script)
        .args([
            "--config",
            path(&config),
            "--liquidity-binary",
            path(&fake_liquidity),
            "--binary",
            path(&fake_research),
            "--candidate-dir",
            path(&candidate),
            "--feature-tape",
            path(&feature_tape),
            "--settlement-tape",
            path(&settlement_tape),
            "--output-dir",
            path(&output_dir),
            "--interval-sec",
            "1",
            "--startup-timeout-sec",
            "3",
        ])
        .env("PATH", joined_path)
        .env("FAKE_HEALTH_SEEN", &health_seen)
        .env("FAKE_PRODUCER_STARTED", &producer_started)
        .stdout(stdout)
        .stderr(stderr)
        .spawn()
        .unwrap();

    let deadline = Instant::now() + Duration::from_secs(20);
    let mut recovered = false;
    while Instant::now() < deadline {
        let output = fs::read_to_string(&console_log).unwrap_or_default();
        if producer_started.is_file() && output.contains("[恢复]") {
            recovered = true;
            break;
        }
        thread::sleep(Duration::from_millis(50));
    }
    let _ = Command::new("kill")
        .args(["-TERM", &child.id().to_string()])
        .status();
    let _ = child.wait();
    fs::remove_dir_all(&temp).unwrap();

    assert!(
        recovered,
        "launcher did not replace the reused Liquidity producer after health disappeared"
    );
}

#[test]
fn live_oos_launcher_stops_when_feature_tape_remains_stale() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let script = root.join("scripts/start_path_risk_v2_live_oos.sh");
    let temp = temp_dir();
    let fake_bin_dir = temp.join("bin");
    let candidate = temp.join("candidate");
    let output_dir = temp.join("runtime");
    let feature_tape = temp.join("features.csv");
    let settlement_tape = temp.join("settlements.csv");
    let config = temp.join("config.yaml");
    let fake_liquidity = temp.join("fake-liquidity.sh");
    let fake_research = temp.join("fake-research.sh");
    let console_log = temp.join("console.log");
    fs::create_dir_all(&fake_bin_dir).unwrap();
    fs::create_dir_all(&candidate).unwrap();
    fs::write(candidate.join("candidate.marker"), b"fixture").unwrap();
    fs::write(&feature_tape, b"features\n").unwrap();
    fs::write(&settlement_tape, b"settlements\n").unwrap();
    fs::write(
        &config,
        "liquidity:\n  path_risk_v2_feature_tape_enabled: true\n",
    )
    .unwrap();
    write_executable(&fake_bin_dir.join("curl"), "#!/usr/bin/env bash\nexit 0\n");
    write_executable(
        &fake_bin_dir.join("stat"),
        "#!/usr/bin/env bash\nif [[ \"$1\" == \"-f\" ]]; then printf '  File: polluted probe output\\n'; exit 1; fi\nprintf '0\\n'\n",
    );
    write_executable(
        &fake_liquidity,
        "#!/usr/bin/env bash\ntrap 'exit 0' INT TERM\nwhile true; do sleep 1; done\n",
    );
    write_executable(
        &fake_research,
        r#"#!/usr/bin/env bash
set -euo pipefail
if [[ "$*" == *" oos-raw-v2 init "* ]]; then
  while [[ $# -gt 0 ]]; do
    if [[ "$1" == "--output-dir" ]]; then output_dir="$2"; break; fi
    shift
  done
  mkdir -p "$output_dir"
  printf '{"schema_version":"ten_minute_path_risk_v2_future_oos_identity.v2","oos_start_ms":0}\n' > "$output_dir/path_risk_v2_future_oos_identity_v2.json"
  printf '{"updated_at_ms":0,"events":[],"actionable":false}\n' > "$output_dir/path_risk_v2_future_oos_state_v2.json"
  printf '{"prediction_rows":0,"complete_rows":0,"complete_windows":0,"release_ready":false,"blockers":[]}\n' > "$output_dir/path_risk_v2_future_oos_report_v2.json"
fi
"#,
    );

    let inherited_path = env::var_os("PATH").unwrap_or_default();
    let mut executable_paths = vec![fake_bin_dir.clone()];
    executable_paths.extend(env::split_paths(&inherited_path));
    let joined_path = env::join_paths(executable_paths).unwrap();
    let stdout = fs::File::create(&console_log).unwrap();
    let stderr = stdout.try_clone().unwrap();
    let mut child = Command::new("bash")
        .arg(&script)
        .args([
            "--config",
            path(&config),
            "--liquidity-binary",
            path(&fake_liquidity),
            "--binary",
            path(&fake_research),
            "--candidate-dir",
            path(&candidate),
            "--feature-tape",
            path(&feature_tape),
            "--settlement-tape",
            path(&settlement_tape),
            "--output-dir",
            path(&output_dir),
            "--interval-sec",
            "1",
        ])
        .env("PATH", joined_path)
        .env("PATH_RISK_V2_FEATURE_STALE_SEC", "1")
        .env("PATH_RISK_V2_FEATURE_STARTUP_GRACE_SEC", "1")
        .stdout(stdout)
        .stderr(stderr)
        .spawn()
        .unwrap();

    let deadline = Instant::now() + Duration::from_secs(20);
    let mut exit_status = None;
    while Instant::now() < deadline {
        if let Some(status) = child.try_wait().unwrap() {
            exit_status = Some(status);
            break;
        }
        thread::sleep(Duration::from_millis(50));
    }
    if exit_status.is_none() {
        let _ = Command::new("kill")
            .args(["-TERM", &child.id().to_string()])
            .status();
        let _ = child.wait();
    }
    let output = fs::read_to_string(&console_log).unwrap();
    fs::remove_dir_all(&temp).unwrap();

    assert!(
        exit_status.is_some_and(|status| !status.success())
            && output.contains("特征带长时间未更新"),
        "launcher did not stop stale empty polling: {output}"
    );
}

#[test]
fn live_oos_launcher_restarts_owned_producer_when_feature_tape_stalls() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let script = root.join("scripts/start_path_risk_v2_live_oos.sh");
    let temp = temp_dir();
    let fake_bin_dir = temp.join("bin");
    let candidate = temp.join("candidate");
    let output_dir = temp.join("runtime");
    let feature_tape = temp.join("features.csv");
    let settlement_tape = temp.join("settlements.csv");
    let config = temp.join("config.yaml");
    let producer_ready = temp.join("producer-ready");
    let producer_starts = temp.join("producer-start-count");
    let fake_liquidity = temp.join("fake-liquidity.sh");
    let fake_research = temp.join("fake-research.sh");
    let console_log = temp.join("console.log");
    fs::create_dir_all(&fake_bin_dir).unwrap();
    fs::create_dir_all(&candidate).unwrap();
    fs::write(candidate.join("candidate.marker"), b"fixture").unwrap();
    fs::write(&feature_tape, b"features\n").unwrap();
    fs::write(&settlement_tape, b"settlements\n").unwrap();
    fs::write(
        &config,
        "liquidity:\n  path_risk_v2_feature_tape_enabled: true\n",
    )
    .unwrap();

    write_executable(
        &fake_bin_dir.join("curl"),
        "#!/usr/bin/env bash\n[[ -f \"$FAKE_PRODUCER_READY\" ]]\n",
    );
    write_executable(
        &fake_bin_dir.join("stat"),
        "#!/usr/bin/env bash\nif [[ \"$1\" == \"-f\" ]]; then printf '  File: polluted probe output\\n'; exit 1; fi\nprintf '0\\n'\n",
    );
    write_executable(
        &fake_liquidity,
        r#"#!/usr/bin/env bash
printf 'start\n' >> "$FAKE_PRODUCER_STARTS"
touch "$FAKE_PRODUCER_READY"
trap 'exit 0' INT TERM
while true; do sleep 1; done
"#,
    );
    write_executable(
        &fake_research,
        r#"#!/usr/bin/env bash
set -euo pipefail
if [[ "$*" == *" oos-v2 init "* ]]; then
  while [[ $# -gt 0 ]]; do
    if [[ "$1" == "--output-dir" ]]; then output_dir="$2"; break; fi
    shift
  done
  mkdir -p "$output_dir"
  printf '{}\n' > "$output_dir/path_risk_v2_future_oos_identity_v1.json"
  printf '{"updated_at_ms":0,"events":[],"actionable":false}\n' > "$output_dir/path_risk_v2_future_oos_state_v1.json"
  printf '{"prediction_rows":0,"complete_rows":0,"complete_windows":0,"release_ready":false,"blockers":[]}\n' > "$output_dir/path_risk_v2_future_oos_report_v1.json"
fi
"#,
    );

    let inherited_path = env::var_os("PATH").unwrap_or_default();
    let mut executable_paths = vec![fake_bin_dir.clone()];
    executable_paths.extend(env::split_paths(&inherited_path));
    let joined_path = env::join_paths(executable_paths).unwrap();
    let stdout = fs::File::create(&console_log).unwrap();
    let stderr = stdout.try_clone().unwrap();
    let mut child = Command::new("bash")
        .arg(&script)
        .args([
            "--config",
            path(&config),
            "--liquidity-binary",
            path(&fake_liquidity),
            "--binary",
            path(&fake_research),
            "--candidate-dir",
            path(&candidate),
            "--feature-tape",
            path(&feature_tape),
            "--settlement-tape",
            path(&settlement_tape),
            "--output-dir",
            path(&output_dir),
            "--interval-sec",
            "1",
        ])
        .env("PATH", joined_path)
        .env("FAKE_PRODUCER_READY", &producer_ready)
        .env("FAKE_PRODUCER_STARTS", &producer_starts)
        .env("PATH_RISK_V2_FEATURE_STALE_SEC", "1")
        .env("PATH_RISK_V2_FEATURE_STARTUP_GRACE_SEC", "1")
        .stdout(stdout)
        .stderr(stderr)
        .spawn()
        .unwrap();

    let deadline = Instant::now() + Duration::from_secs(20);
    let mut recovered = false;
    while Instant::now() < deadline {
        let starts = fs::read_to_string(&producer_starts).unwrap_or_default();
        let output = fs::read_to_string(&console_log).unwrap_or_default();
        if starts.lines().count() >= 2 && output.contains("特征带陈旧，已重启最小特征生产器")
        {
            recovered = true;
            break;
        }
        if child.try_wait().unwrap().is_some() {
            break;
        }
        thread::sleep(Duration::from_millis(50));
    }
    let _ = Command::new("kill")
        .args(["-TERM", &child.id().to_string()])
        .status();
    let _ = child.wait();
    let output = fs::read_to_string(&console_log).unwrap_or_default();
    fs::remove_dir_all(&temp).unwrap();

    assert!(
        recovered,
        "owned stale producer was not recovered: {output}"
    );
}

#[test]
fn launcher_initializes_then_updates_once_with_shared_supervision() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let script = root.join("scripts/start_ten_minute_path_risk_v2_future_oos.sh");
    let source = fs::read_to_string(&script).expect("Path Risk V2 Future OOS launcher");
    assert!(source.contains("scripts/lib/oos_supervisor.sh"));
    assert!(source.contains("ten_minute_path_risk_v2_dashboard.py"));
    assert!(source.contains("oos_supervisor_init"));
    assert!(
        source.contains("RUNTIME_ROOT=\"${TRADING_RUNTIME_ROOT:-/Users/dongqing/trading_system}\"")
    );
    assert!(source.contains("$RUNTIME_ROOT/logs/path_risk_v2_feature_tape_v1.csv"));
    assert!(source.contains("path_risk_v2_dashboard_cursor_v2.json"));
    assert!(source.contains("path_risk_v2_future_oos_report_v2.json"));
    assert!(source.contains("python3 \"$DASHBOARD_RENDERER\""));
    assert!(!source.contains("request_stop() {"));

    let temp = temp_dir();
    let candidate = temp.join("candidate");
    let output_dir = temp.join("runtime");
    let feature_tape = temp.join("features.csv");
    let settlement_tape = temp.join("settlements.csv");
    let binary = temp.join("fake-research.sh");
    let calls = temp.join("calls.log");
    fs::create_dir_all(&candidate).unwrap();
    fs::write(candidate.join("candidate.marker"), b"fixture").unwrap();
    fs::write(&feature_tape, b"features\n").unwrap();
    fs::write(&settlement_tape, b"settlements\n").unwrap();
    fs::write(
        &binary,
        r#"#!/usr/bin/env bash
set -euo pipefail
printf '%s\n' "$*" >> "$FAKE_CALL_LOG"
if [[ "$*" == *" oos-raw-v2 init "* ]]; then
  while [[ $# -gt 0 ]]; do
    if [[ "$1" == "--output-dir" ]]; then output_dir="$2"; break; fi
    shift
  done
  mkdir -p "$output_dir"
  printf '{"schema_version":"ten_minute_path_risk_v2_future_oos_identity.v2","oos_start_ms":0}\n' > "$output_dir/path_risk_v2_future_oos_identity_v2.json"
  printf '{"updated_at_ms":0,"events":[],"actionable":false}\n' > "$output_dir/path_risk_v2_future_oos_state_v2.json"
  printf '{"prediction_rows":0,"complete_rows":0,"complete_windows":0,"release_ready":false,"blockers":["complete_windows_below_1000"]}\n' > "$output_dir/path_risk_v2_future_oos_report_v2.json"
  printf '[PathRisk V2 OOS] 已初始化 · RESEARCH ONLY · NO TRADE\n'
else
  printf '[PathRisk V2 OOS] 已更新 · RESEARCH ONLY · NO TRADE\n'
  printf '预测=1 · 已结算=0 · 完整窗口=0 · 新增预测=1 · 新增结算=0\n'
fi
"#,
    )
    .unwrap();
    let mut permissions = fs::metadata(&binary).unwrap().permissions();
    permissions.set_mode(0o755);
    fs::set_permissions(&binary, permissions).unwrap();

    let result = Command::new("bash")
        .arg(&script)
        .args([
            "--binary",
            path(&binary),
            "--candidate-dir",
            path(&candidate),
            "--feature-tape",
            path(&feature_tape),
            "--settlement-tape",
            path(&settlement_tape),
            "--output-dir",
            path(&output_dir),
            "--once",
        ])
        .env("FAKE_CALL_LOG", &calls)
        .current_dir(root)
        .output()
        .unwrap();
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&result.stdout),
        String::from_utf8_lossy(&result.stderr)
    );
    assert!(result.status.success(), "{text}");
    assert!(text.contains("[窗口]"), "{text}");
    assert!(text.contains("[验证进度]"), "{text}");
    assert!(!text.contains("阻断=calibrated_pinball"), "{text}");
    assert!(text.contains("RESEARCH ONLY · NO TRADE"), "{text}");
    let calls = fs::read_to_string(calls).unwrap();
    assert!(
        calls.contains("ten-minute-path-risk oos-raw-v2 init"),
        "{calls}"
    );
    assert!(
        calls.contains("ten-minute-path-risk oos-raw-v2 update"),
        "{calls}"
    );

    fs::remove_dir_all(temp).unwrap();
}

fn path(path: &Path) -> &str {
    path.to_str().unwrap()
}

fn write_executable(path: &Path, contents: &str) {
    fs::write(path, contents).unwrap();
    let mut permissions = fs::metadata(path).unwrap().permissions();
    permissions.set_mode(0o755);
    fs::set_permissions(path, permissions).unwrap();
}

fn temp_dir() -> PathBuf {
    temp_dir_at(chrono::Utc::now().timestamp_nanos_opt().unwrap())
}

#[test]
fn concurrent_fixture_timestamp_collision_never_reuses_a_directory() {
    let timestamp = chrono::Utc::now().timestamp_nanos_opt().unwrap();
    let first = temp_dir_at(timestamp);
    let second = temp_dir_at(timestamp);
    assert_ne!(
        first, second,
        "fixture scripts and cleanup must not overlap"
    );
    fs::remove_dir_all(first).unwrap();
    fs::remove_dir_all(second).unwrap();
}

fn temp_dir_at(timestamp: i64) -> PathBuf {
    // Wall-clock precision is not a uniqueness guarantee for concurrent tests.
    // Reserve exclusively: never share fake executables or cleanup ownership.
    for attempt in 0..10_000 {
        let path = std::env::temp_dir().join(format!(
            "path-risk-v2-launcher-{}-{timestamp}-{attempt}",
            std::process::id()
        ));
        match fs::create_dir(&path) {
            Ok(()) => return path,
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => panic!("cannot reserve launcher fixture directory: {e}"),
        }
    }
    panic!("launcher fixture directory attempts exhausted")
}
