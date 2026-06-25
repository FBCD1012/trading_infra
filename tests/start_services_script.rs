use std::{fs, process::Command};

#[test]
fn start_services_script_links_liquidity_service_to_strategy() {
    let script = fs::read_to_string("scripts/start_services.sh")
        .expect("scripts/start_services.sh should exist");

    assert!(script.contains("liquidity-serve"));
    assert!(script.contains("--liquidity-snapshot-url"));
    assert!(script.contains("HEALTH_URL"));
    assert!(script.contains("trap cleanup"));
}

#[test]
fn start_services_script_prints_current_module_data() {
    let script = fs::read_to_string("scripts/start_services.sh")
        .expect("scripts/start_services.sh should exist");

    assert!(script.contains("print_existing_module_data"));
    assert!(script.contains("MODULE_HEALTH_CACHE"));
    assert!(script.contains("MODULE_SNAPSHOT_CACHE"));
    assert!(script.contains("alpha_paper_settlement_csv_path"));
    assert!(script.contains("纸面结算CSV"));
    assert!(script.contains("snapshot摘要"));
    assert!(script.contains("纸面结算摘要"));
    assert!(!script.contains("tail -n 5 \"$paper_csv\""));
}

#[test]
fn start_services_script_has_valid_bash_syntax() {
    let status = Command::new("bash")
        .args(["-n", "scripts/start_services.sh"])
        .status()
        .expect("bash -n should run");

    assert!(status.success());
}

#[test]
fn tail_strategy_analysis_script_has_valid_bash_syntax() {
    let status = Command::new("bash")
        .args(["-n", "scripts/tail_strategy_analysis.sh"])
        .status()
        .expect("bash -n should run");

    assert!(status.success());
}

#[test]
fn start_strategy_display_script_has_valid_bash_syntax() {
    let status = Command::new("bash")
        .args(["-n", "scripts/start_strategy_display.sh"])
        .status()
        .expect("bash -n should run");

    assert!(status.success());
}

#[test]
fn binance_network_probe_script_has_valid_bash_syntax() {
    let status = Command::new("bash")
        .args(["-n", "scripts/binance_network_probe.sh"])
        .status()
        .expect("bash -n should run");

    assert!(status.success());
}

#[test]
fn start_alpha_paper_fast_script_has_valid_bash_syntax() {
    let status = Command::new("bash")
        .args(["-n", "scripts/start_alpha_paper_fast.sh"])
        .status()
        .expect("bash -n should run");

    assert!(status.success());
}

#[test]
fn start_alpha_paper_fast_uses_network_probe_env() {
    let script = fs::read_to_string("scripts/start_alpha_paper_fast.sh")
        .expect("scripts/start_alpha_paper_fast.sh should exist");

    assert!(script.contains("scripts/binance_network_probe.sh --export-file"));
    assert!(script.contains("source \"$env_file\""));
    assert!(script.contains("scripts/start_alpha_paper_test.sh"));
}

#[test]
fn start_strategy_display_defaults_to_error_logs() {
    let script = fs::read_to_string("scripts/start_strategy_display.sh")
        .expect("scripts/start_strategy_display.sh should exist");

    assert!(script.contains("RUST_LOG=\"${RUST_LOG:-error}\""));
}

#[test]
fn start_services_script_avoids_empty_array_expansion_under_nounset() {
    let script = fs::read_to_string("scripts/start_services.sh")
        .expect("scripts/start_services.sh should exist");

    assert!(!script.contains("\"${CARGO_ARGS[@]}\""));
}

#[test]
fn start_services_script_defaults_to_clean_terminal_output() {
    let script = fs::read_to_string("scripts/start_services.sh")
        .expect("scripts/start_services.sh should exist");

    assert!(script.contains("QUIET_TICKS=\"${QUIET_TICKS:-1}\""));
    assert!(script.contains("RUST_LOG=\"${RUST_LOG:-error}\""));
    assert!(script.contains("--quiet-startup"));
    assert!(script.contains("cargo build"));
    assert!(!script.contains("cargo run"));
}
