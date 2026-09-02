use std::process::Command;

#[test]
fn help_exposes_single_purpose_research_only_inputs() {
    let output = Command::new(env!("CARGO_BIN_EXE_ten_minute_path_structure_oos"))
        .arg("--help")
        .output()
        .unwrap();
    assert!(output.status.success());
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(stdout.contains("path structure"));
    assert!(stdout.contains("--liquidity-url"));
    assert!(stdout.contains("--path-state"));
    assert!(!stdout.contains("--config"));
}
