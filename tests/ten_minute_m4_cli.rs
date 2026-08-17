use std::process::Command;

#[test]
fn standalone_m4_cli_exposes_train_and_status_without_runtime_commands() {
    let output = Command::new(env!("CARGO_BIN_EXE_trading_system"))
        .args(["ten-minute-m4", "--help"])
        .output()
        .expect("run M4 help");
    assert!(output.status.success());
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(stdout.contains("train"));
    assert!(stdout.contains("status"));
    assert!(stdout.contains("phase-structure"));
    assert!(stdout.contains("phase-structure-status"));
    assert!(stdout.contains("recover"));
    assert!(stdout.contains("recovery-status"));
    assert!(stdout.contains("train-recovered"));
    assert!(stdout.contains("train-dual-head"));
    assert!(stdout.contains("dual-head-status"));
    assert!(stdout.contains("train-post-pair"));
    assert!(stdout.contains("post-pair-status"));
    assert!(stdout.contains("shadow"));
    assert!(!stdout.contains("trade"));
}

#[test]
fn post_pair_shadow_status_is_read_only_when_state_is_missing() {
    let root = std::env::temp_dir().join(format!(
        "m4-post-pair-shadow-status-{}-{}",
        std::process::id(),
        chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default()
    ));
    let output = Command::new(env!("CARGO_BIN_EXE_trading_system"))
        .args([
            "ten-minute-m4",
            "shadow",
            "status",
            "--output-dir",
            root.to_str().unwrap(),
        ])
        .output()
        .expect("run M4 shadow status");
    assert!(!output.status.success());
    assert!(!root.exists());
}

#[test]
fn post_pair_status_is_read_only_when_artifacts_are_missing() {
    let root = std::env::temp_dir().join(format!(
        "m4-post-pair-cli-status-{}-{}",
        std::process::id(),
        chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default()
    ));
    let output = Command::new(env!("CARGO_BIN_EXE_trading_system"))
        .args([
            "ten-minute-m4",
            "post-pair-status",
            "--output-dir",
            root.to_str().unwrap(),
        ])
        .output()
        .expect("run M4 post-pair status");
    assert!(!output.status.success());
    assert!(!root.exists());
}

#[test]
fn dual_head_status_is_read_only_when_artifacts_are_missing() {
    let root = std::env::temp_dir().join(format!(
        "m4-dual-head-cli-status-{}-{}",
        std::process::id(),
        chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default()
    ));
    let output = Command::new(env!("CARGO_BIN_EXE_trading_system"))
        .args([
            "ten-minute-m4",
            "dual-head-status",
            "--output-dir",
            root.to_str().unwrap(),
        ])
        .output()
        .expect("run M4 dual-head status");
    assert!(!output.status.success());
    assert!(!root.exists());
}

#[test]
fn recovery_status_is_read_only_when_artifacts_are_missing() {
    let root = std::env::temp_dir().join(format!(
        "m4-recovery-cli-status-{}-{}",
        std::process::id(),
        chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default()
    ));
    let output = Command::new(env!("CARGO_BIN_EXE_trading_system"))
        .args([
            "ten-minute-m4",
            "recovery-status",
            "--output-dir",
            root.to_str().unwrap(),
        ])
        .output()
        .expect("run M4 recovery status");
    assert!(!output.status.success());
    assert!(!root.exists());
}

#[test]
fn phase_structure_status_is_read_only_when_report_is_missing() {
    let root = std::env::temp_dir().join(format!(
        "m4-phase-cli-status-{}-{}",
        std::process::id(),
        chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default()
    ));
    let output = Command::new(env!("CARGO_BIN_EXE_trading_system"))
        .args([
            "ten-minute-m4",
            "phase-structure-status",
            "--output-dir",
            root.to_str().unwrap(),
        ])
        .output()
        .expect("run M4 phase status");
    assert!(!output.status.success());
    assert!(!root.exists());
}

#[test]
fn status_is_read_only_when_report_is_missing() {
    let root = std::env::temp_dir().join(format!(
        "m4-cli-status-{}-{}",
        std::process::id(),
        chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default()
    ));
    let output = Command::new(env!("CARGO_BIN_EXE_trading_system"))
        .args([
            "ten-minute-m4",
            "status",
            "--output-dir",
            root.to_str().unwrap(),
        ])
        .output()
        .expect("run M4 status");
    assert!(!output.status.success());
    assert!(!root.exists());
}
