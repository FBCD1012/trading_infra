use std::process::{Command, Output};

fn run(binary: &str, args: &[&str]) -> Output {
    Command::new(binary)
        .args(args)
        .output()
        .expect("run CLI binary")
}

#[test]
fn legacy_research_command_is_rejected_with_migration_guidance() {
    let args = ["ten-minute-m2", "status", "--help"];
    let runtime = run(env!("CARGO_BIN_EXE_trading_system"), &args);
    let research = run(env!("CARGO_BIN_EXE_trading_research"), &args);

    assert_eq!(runtime.status.code(), Some(2));
    assert!(runtime.stdout.is_empty());
    assert!(String::from_utf8_lossy(&runtime.stderr).contains("trading_research ten-minute-m2"));
    assert!(research.status.success());
}

#[test]
fn top_level_help_is_runtime_only() {
    for args in [vec!["--help"], vec!["-h"], vec!["help"]] {
        let runtime = run(env!("CARGO_BIN_EXE_trading_system"), &args);
        assert!(runtime.status.success());
        let help = String::from_utf8_lossy(&runtime.stdout);
        assert!(help.contains("liquidity-serve"));
        assert!(!help.contains("ten-minute-m2"));
    }
}

#[test]
fn research_help_subcommand_has_migration_guidance() {
    let output = run(
        env!("CARGO_BIN_EXE_trading_system"),
        &["help", "ten-minute-m2"],
    );
    assert_eq!(output.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&output.stderr).contains("trading_research ten-minute-m2"));
}

#[test]
fn runtime_never_launches_a_sibling_research_binary() {
    let dir = std::env::temp_dir().join(format!("runtime-cli-isolated-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    let runtime = dir.join("trading_system");
    std::fs::copy(env!("CARGO_BIN_EXE_trading_system"), &runtime).unwrap();
    // A missing sibling must not break runtime help; an invalid sibling must not
    // be executed for a research command either.
    assert!(run(runtime.to_str().unwrap(), &["--help"]).status.success());
    std::fs::write(dir.join("trading_research"), b"not an executable").unwrap();
    let output = run(runtime.to_str().unwrap(), &["ten-minute-m2", "status"]);
    assert_eq!(output.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&output.stderr).contains("trading_research ten-minute-m2"));
    std::fs::remove_dir_all(dir).unwrap();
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

#[test]
fn research_binary_rejects_operations_trace_command() {
    let output = run(env!("CARGO_BIN_EXE_trading_research"), &["trace", "status"]);

    assert_eq!(output.status.code(), Some(2));
    assert!(
        String::from_utf8_lossy(&output.stderr)
            .contains("runtime-only command; use trading_system"),
        "unexpected stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn research_help_only_advertises_supported_commands() {
    for args in [vec!["--help"], vec!["help"]] {
        let output = run(env!("CARGO_BIN_EXE_trading_research"), &args);
        assert!(output.status.success());
        let help = String::from_utf8_lossy(&output.stdout);
        assert!(help.contains("ten-minute-m2"));
        assert!(!help.contains("liquidity-serve"));
        assert!(!help.contains("settlement-maintain"));
        assert!(help.contains("trading_research"));
    }
    assert!(
        !run(env!("CARGO_BIN_EXE_trading_research"), &["help", "run"])
            .status
            .success()
    );
}

#[test]
fn research_rejects_invalid_runtime_root_before_dispatch() {
    let root = std::env::temp_dir().join(format!("missing-research-root-{}", std::process::id()));
    assert!(!root.exists());
    let output = Command::new(env!("CARGO_BIN_EXE_trading_research"))
        .env("TRADING_RUNTIME_ROOT", &root)
        .arg("--help")
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("failed to enter TRADING_RUNTIME_ROOT")
    );
}

#[test]
fn unknown_commands_and_runtime_help_keep_native_clap_behavior() {
    let unknown = run(env!("CARGO_BIN_EXE_trading_system"), &["not-a-command"]);
    assert_eq!(unknown.status.code(), Some(2));
    assert!(!String::from_utf8_lossy(&unknown.stderr).contains("forwarding has been retired"));
    for args in [
        vec!["liquidity-serve", "--help"],
        vec!["help", "settlement-check"],
    ] {
        assert!(
            run(env!("CARGO_BIN_EXE_trading_system"), &args)
                .status
                .success()
        );
    }
}

#[test]
fn research_launchers_do_not_depend_on_runtime_forwarding() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let all = std::fs::read_to_string(root.join("scripts/start_all_strategy_research.sh")).unwrap();
    assert!(all.contains("M2_OOS_BINARY=\"$RESEARCH_BIN_PATH\""));
    assert!(all.contains("TRADING_RESEARCH_BIN_PATH=\"$RESEARCH_BIN_PATH\""));
    let shadow =
        std::fs::read_to_string(root.join("scripts/start_ten_minute_m2_shadow.sh")).unwrap();
    assert!(!shadow.contains("TRADING_SYSTEM_BIN_PATH"));
    let shape = std::fs::read_to_string(root.join("scripts/start_path_shape_oos.sh")).unwrap();
    assert!(shape.contains("target/release/trading_research"));
    for path in [
        "scripts/watch_microstructure_edge.sh",
        "scripts/analyze_cross_market_probability.sh",
        "scripts/test_alpha_strategies.sh",
    ] {
        let script = std::fs::read_to_string(root.join(path)).unwrap();
        for line in script.lines().filter(|line| line.contains("cargo run")) {
            assert!(line.contains("--bin trading_research"), "{path}: {line}");
            assert!(line.contains("--features research-cli"), "{path}: {line}");
        }
    }
}
