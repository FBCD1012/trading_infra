use serde_json::Value;
use std::{fs, path::PathBuf};
use trading_research::rolling_entry::{
    artifact::{ArtifactPayload, publish, verify},
    backtest::{PathMetrics, ProbabilityMetrics},
};

fn temp_path(name: &str) -> PathBuf {
    std::env::temp_dir().join(format!(
        "rolling-entry-artifact-{name}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ))
}

fn metrics() -> ProbabilityMetrics {
    ProbabilityMetrics {
        samples: 20,
        log_loss: 0.61,
        brier: 0.21,
        auc: Some(0.72),
        ece_10_bins: 0.05,
        accuracy: 0.65,
        confidence_56_samples: 14,
        confidence_56_accuracy: Some(0.71),
    }
}

fn payload() -> ArtifactPayload {
    ArtifactPayload {
        protocol: serde_json::json!({
            "target": "entry_event_time+600000ms",
            "feature_cutoff": "window_start+181000ms",
            "embargo_ms": 600000,
            "future_oos": false,
            "actionable": false
        }),
        dataset: serde_json::json!({"rows": 100, "source_tier": "verified_reconstruction"}),
        models: serde_json::json!({"folds": 2}),
        predictions: serde_json::json!([
            {"window_start_ms": 1, "entry_event_ms": 181001, "target_event_ms": 781001}
        ]),
        report: serde_json::json!({
            "baseline": metrics(),
            "short": metrics(),
            "multiscale": metrics(),
            "path": PathMetrics {
                mean_return_bps: 1.0,
                mean_mfe_bps: 4.0,
                mean_mae_bps: 3.0,
                reversal_through_entry_rate: 0.3,
            },
            "future_oos": false,
            "actionable": false
        }),
        evidence: serde_json::json!({"source_hashes": {"a": "abc"}}),
    }
}

#[test]
fn artifact_is_atomic_immutable_and_self_verified() {
    let output = temp_path("publish");
    publish(&output, payload()).unwrap();
    let verification = verify(&output).unwrap();
    assert!(verification.verified);
    for name in [
        "protocol.json",
        "dataset.json",
        "model.json",
        "predictions.json",
        "report.json",
        "evidence.json",
        "verification.json",
    ] {
        assert!(output.join(name).is_file(), "missing {name}");
    }
    assert!(publish(&output, payload()).is_err());
}

#[test]
fn verifier_rejects_changed_predictions() {
    let output = temp_path("tamper");
    publish(&output, payload()).unwrap();
    let mut predictions: Value =
        serde_json::from_slice(&fs::read(output.join("predictions.json")).unwrap()).unwrap();
    predictions[0]["target_event_ms"] = 999.into();
    fs::write(
        output.join("predictions.json"),
        serde_json::to_vec_pretty(&predictions).unwrap(),
    )
    .unwrap();
    assert!(verify(&output).is_err());
}
