use std::{fs, process::Command};

#[test]
fn microstructure_backfill_shell_has_valid_syntax_and_90_day_default() {
    let status = Command::new("bash")
        .args(["-n", "scripts/backfill_microstructure_90d.sh"])
        .status()
        .expect("bash syntax check should run");
    assert!(status.success());

    let script = fs::read_to_string("scripts/backfill_microstructure_90d.sh")
        .expect("microstructure backfill wrapper should exist");
    assert!(script.contains("backfill_microstructure_90d.py"));
    assert!(script.contains("--days 90"));
}

#[test]
fn microstructure_backfill_parser_fixtures_pass() {
    let output = Command::new("python3")
        .args([
            "-m",
            "unittest",
            "scripts/tests/test_backfill_microstructure_90d.py",
        ])
        .output()
        .expect("python parser tests should run");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}
