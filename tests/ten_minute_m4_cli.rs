use clap::Parser;
use std::process::Command;
use trading_research::command_cli::Cli;

#[test]
fn help_keeps_only_fixed_window_m4_commands() {
    let error = Cli::try_parse_from(["trading_research", "ten-minute-m4", "--help"])
        .expect_err("M4 help exits through clap");
    assert_eq!(error.kind(), clap::error::ErrorKind::DisplayHelp);
    let stdout = error.to_string();
    assert!(stdout.contains("oos"));
    assert!(!stdout.contains("train"));
    assert!(!stdout.contains("status"));
    assert!(!stdout.contains("phase-structure"));
    assert!(!stdout.contains("recover"));
    assert!(!stdout.contains("dual-head"));
    assert!(!stdout.contains("train-post-pair"));
    assert!(!stdout.contains("post-pair-status"));
    assert!(!stdout.contains("shadow"));
    assert!(!stdout.contains("trade"));
}

#[test]
fn future_oos_status_is_read_only_when_artifacts_are_missing() {
    let root = std::env::temp_dir().join(format!(
        "m4-oos-cli-status-{}-{}",
        std::process::id(),
        chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default()
    ));
    let output = Command::new(env!("CARGO_BIN_EXE_trading_research"))
        .args([
            "ten-minute-m4",
            "oos",
            "status",
            "--output-dir",
            root.to_str().unwrap(),
        ])
        .output()
        .expect("run M4 OOS status");
    assert!(!output.status.success());
    assert!(!root.exists());
}
