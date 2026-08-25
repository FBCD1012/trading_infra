use std::{
    fs,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::Command,
};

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
    assert!(source.contains("path_risk_v2_dashboard_cursor_v1.json"));
    assert!(source.contains("path_risk_v2_future_oos_report_v1.json"));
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
if [[ "$*" == *" oos-v2 init "* ]]; then
  while [[ $# -gt 0 ]]; do
    if [[ "$1" == "--output-dir" ]]; then output_dir="$2"; break; fi
    shift
  done
  mkdir -p "$output_dir"
  printf '{}\n' > "$output_dir/path_risk_v2_future_oos_identity_v1.json"
  printf '{"updated_at_ms":0,"events":[],"actionable":false}\n' > "$output_dir/path_risk_v2_future_oos_state_v1.json"
  printf '{"prediction_rows":0,"complete_rows":0,"complete_windows":0,"release_ready":false,"blockers":["complete_windows_below_1000"]}\n' > "$output_dir/path_risk_v2_future_oos_report_v1.json"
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
        calls.contains("ten-minute-path-risk oos-v2 init"),
        "{calls}"
    );
    assert!(
        calls.contains("ten-minute-path-risk oos-v2 update"),
        "{calls}"
    );

    fs::remove_dir_all(temp).unwrap();
}

fn path(path: &Path) -> &str {
    path.to_str().unwrap()
}

fn temp_dir() -> PathBuf {
    let path = std::env::temp_dir().join(format!(
        "path-risk-v2-launcher-{}-{}",
        std::process::id(),
        chrono::Utc::now().timestamp_nanos_opt().unwrap()
    ));
    fs::create_dir_all(&path).unwrap();
    path
}
