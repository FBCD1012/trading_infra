use std::{path::Path, process::Command};

#[test]
fn refactor_metrics_reports_reproducible_current_and_recovery_counts() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let output = Command::new("python3")
        .arg(root.join("scripts/refactor_metrics.py"))
        .args(["--baseline", "pre-refactor-20260817", "--format", "json"])
        .current_dir(root)
        .output()
        .expect("run refactor metrics");

    assert!(
        output.status.success(),
        "metrics failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let report: serde_json::Value =
        serde_json::from_slice(&output.stdout).expect("metrics JSON output");
    assert_eq!(report["schema_version"], "refactor-source-metrics.v1");
    assert_eq!(report["current"]["revision"], "HEAD");
    assert_eq!(report["baseline"]["revision"], "pre-refactor-20260817");
    assert!(report["current"]["production_lines"].as_u64().unwrap() > 90_000);
    assert!(report["baseline"]["production_lines"].as_u64().unwrap() > 90_000);
    assert!(report["change"]["production_lines"].is_i64());
    assert!(report["current"]["oversized_files"].is_array());
    for owner in [
        "root",
        "trading_core",
        "trading_infra",
        "trading_runtime",
        "trading_research",
    ] {
        assert!(
            report["current"]["owners"][owner].is_number(),
            "missing current production-line count for {owner}"
        );
        assert!(
            report["baseline"]["owners"][owner].is_number(),
            "missing baseline production-line count for {owner}"
        );
    }
}
