use std::process::{Command, Output};

fn run(binary: &str, args: &[&str]) -> Output {
    Command::new(binary)
        .args(args)
        .output()
        .expect("run CLI binary")
}

fn with_compatibility_program_name(bytes: &[u8]) -> Vec<u8> {
    String::from_utf8_lossy(bytes)
        .replace("trading_research", "trading_system")
        .into_bytes()
}

#[test]
fn legacy_research_command_is_forwarded_without_output_or_exit_code_drift() {
    let args = ["ten-minute-m2", "status", "--help"];
    let runtime = run(env!("CARGO_BIN_EXE_trading_system"), &args);
    let research = run(env!("CARGO_BIN_EXE_trading_research"), &args);

    assert_eq!(runtime.status.code(), research.status.code());
    assert_eq!(
        runtime.stdout,
        with_compatibility_program_name(&research.stdout)
    );
    assert_eq!(
        runtime.stderr,
        with_compatibility_program_name(&research.stderr)
    );
}

#[test]
fn top_level_help_preserves_the_one_release_compatibility_surface() {
    let runtime = run(env!("CARGO_BIN_EXE_trading_system"), &["--help"]);
    let research = run(env!("CARGO_BIN_EXE_trading_research"), &["--help"]);

    assert_eq!(runtime.status.code(), research.status.code());
    assert_eq!(
        runtime.stdout,
        with_compatibility_program_name(&research.stdout)
    );
    assert_eq!(
        runtime.stderr,
        with_compatibility_program_name(&research.stderr)
    );
}

#[test]
fn research_binary_rejects_runtime_service_commands() {
    let output = run(env!("CARGO_BIN_EXE_trading_research"), &["run", "--help"]);

    assert!(!output.status.success());
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("runtime-only command"),
        "unexpected stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}
