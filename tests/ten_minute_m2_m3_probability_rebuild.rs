use std::collections::BTreeMap;

use trading_research::ten_minute_m2::{
    M2DatasetRow, M2Phase, M2ProbabilityMetrics, ProbabilityRebuildCalibrationChoice,
    ProbabilityRebuildGateEvidence, ProbabilityRebuildGateThresholds,
    ProbabilityRebuildRunReportV1, ProbabilityRebuildTrainingConfig,
    ProbabilityRebuildValidationConfig, RebuiltProbabilityArtifactV1,
    evaluate_probability_rebuild_gates, fit_rebuilt_phase_probability,
    persist_probability_rebuild_report_atomic, predict_rebuilt_probability,
    validate_rebuilt_phase_probability, validate_rebuilt_probability_artifact,
};

fn row(phase: M2Phase, z_remaining: f64, volatility_bps: f64) -> M2DatasetRow {
    M2DatasetRow {
        event_cluster_id: "rebuild-contract-event".to_string(),
        phase,
        window_start_ms: 2_000_000,
        observation_time_ms: 2_180_000,
        observation_id: "rebuild-contract-observation".to_string(),
        target_settlement_ms: 2_600_000,
        strike_price: 100_000.0,
        current_price: 100_100.0,
        distance_to_strike_bps: 10.0,
        m0_remaining_volatility_bps: volatility_bps,
        remaining_secs: phase.remaining_secs(),
        z_remaining,
        price_change_60s_bps: Some(1.0),
        actual_up: true,
    }
}

fn artifact(phase: M2Phase) -> RebuiltProbabilityArtifactV1 {
    RebuiltProbabilityArtifactV1 {
        schema_version: "ten-minute-m2-m3-probability-rebuild.v1".to_string(),
        model_version: "contract-fixture-v1".to_string(),
        protocol_hash: "fixture-protocol".to_string(),
        phase,
        trained_through_ms: 1_000_000,
        sigma_reference_bps: 15.0,
        volatility_support_bps: [5.0, 45.0],
        feature_means: [0.0, 0.0],
        feature_scales: [1.0, 1.0],
        coefficients: [0.0, 1.0, 0.0],
        temperature_intercept: 0.0,
        temperature_slope: 1.0,
        blockers: vec!["future_oos_required".to_string()],
        actionable: false,
    }
}

#[test]
fn contract_predicts_with_phase_specific_volatility_features() -> anyhow::Result<()> {
    let model = artifact(M2Phase::M3);
    validate_rebuilt_probability_artifact(&model)?;

    let prediction = predict_rebuilt_probability(&model, &row(M2Phase::M3, 0.75, 15.0))?;

    assert_eq!(
        model.schema_version,
        "ten-minute-m2-m3-probability-rebuild.v1"
    );
    assert!(prediction.up_probability > 0.5);
    assert_eq!(prediction.down_probability, 1.0 - prediction.up_probability);
    assert!(!prediction.actionable);
    Ok(())
}

#[test]
fn contract_rejects_phase_mismatch_and_invalid_probability_scale() {
    let model = artifact(M2Phase::M2);
    let error = predict_rebuilt_probability(&model, &row(M2Phase::M3, 0.5, 15.0))
        .expect_err("phase mismatch must fail");
    assert!(error.to_string().contains("phase"));

    let mut negative_temperature = model.clone();
    negative_temperature.temperature_slope = -0.1;
    let error = validate_rebuilt_probability_artifact(&negative_temperature)
        .expect_err("negative temperature slope must fail");
    assert!(error.to_string().contains("temperature"));

    let error = predict_rebuilt_probability(&model, &row(M2Phase::M2, 0.5, 0.0))
        .expect_err("non-positive volatility must fail");
    assert!(error.to_string().contains("volatility"));
}

#[test]
fn contract_rejects_non_monotone_distance_response_inside_support() {
    let mut model = artifact(M2Phase::M3);
    model.coefficients = [0.0, 0.1, 1.0];

    let error = validate_rebuilt_probability_artifact(&model)
        .expect_err("negative distance derivative at low volatility must fail");

    assert!(error.to_string().contains("monotone"));
}

fn synthetic_phase_rows(phase: M2Phase, events: usize, inverse: bool) -> Vec<M2DatasetRow> {
    (0..events)
        .map(|index| {
            let window_start_ms = 10_000_000 + index as i64 * 600_000;
            let volatility_bps = 6.0 + (index % 40) as f64;
            let z_remaining = -1.8 + (index % 37) as f64 * 0.1;
            let remaining_fraction = phase.remaining_secs() as f64 / 600.0;
            let distance_to_strike_bps = z_remaining * volatility_bps * remaining_fraction.sqrt();
            let score = (z_remaining * 0.9).clamp(-3.0, 3.0);
            let probability = 1.0 / (1.0 + (-score).exp());
            let draw = ((index * 37 + usize::from(phase == M2Phase::M3) * 11) % 100) as f64 / 100.0;
            let mut actual_up = draw < probability;
            if inverse {
                actual_up = !actual_up;
            }
            M2DatasetRow {
                event_cluster_id: format!("synthetic-{phase:?}-{index}"),
                phase,
                window_start_ms,
                observation_time_ms: window_start_ms + phase.elapsed_ms(),
                observation_id: format!("synthetic-observation-{phase:?}-{index}"),
                target_settlement_ms: window_start_ms + 600_000,
                strike_price: 100_000.0,
                current_price: 100_000.0 * (1.0 + distance_to_strike_bps / 10_000.0),
                distance_to_strike_bps,
                m0_remaining_volatility_bps: volatility_bps,
                remaining_secs: phase.remaining_secs(),
                z_remaining,
                price_change_60s_bps: Some(0.0),
                actual_up,
            }
        })
        .collect()
}

#[test]
fn training_is_deterministic_phase_specific_and_selects_declared_l2() -> anyhow::Result<()> {
    let config = ProbabilityRebuildTrainingConfig {
        l2_grid: vec![0.01, 0.1],
        ..ProbabilityRebuildTrainingConfig::default()
    };
    let m2_rows = synthetic_phase_rows(M2Phase::M2, 160, false);
    let m3_rows = synthetic_phase_rows(M2Phase::M3, 160, false);

    let first = fit_rebuilt_phase_probability(
        &m2_rows[..110],
        &m2_rows[110..],
        M2Phase::M2,
        "deterministic-protocol",
        &config,
    )?;
    let second = fit_rebuilt_phase_probability(
        &m2_rows[..110],
        &m2_rows[110..],
        M2Phase::M2,
        "deterministic-protocol",
        &config,
    )?;
    let m3 = fit_rebuilt_phase_probability(
        &m3_rows[..110],
        &m3_rows[110..],
        M2Phase::M3,
        "deterministic-protocol",
        &config,
    )?;

    assert_eq!(first, second);
    assert!(config.l2_grid.contains(&first.selected_l2));
    assert_ne!(first.artifact.model_version, m3.artifact.model_version);
    assert_eq!(first.artifact.phase, M2Phase::M2);
    assert_eq!(m3.artifact.phase, M2Phase::M3);
    Ok(())
}

#[test]
fn training_rejects_a_head_whose_distance_response_is_not_monotone() {
    let rows = synthetic_phase_rows(M2Phase::M3, 160, true);
    let error = fit_rebuilt_phase_probability(
        &rows[..110],
        &rows[110..],
        M2Phase::M3,
        "inverse-protocol",
        &ProbabilityRebuildTrainingConfig::default(),
    )
    .expect_err("inverse direction fit must not be frozen");

    assert!(error.to_string().contains("monotone"));
}

#[test]
fn chronology_keeps_every_validation_fold_and_holdout_strictly_future() -> anyhow::Result<()> {
    let rows = synthetic_phase_rows(M2Phase::M3, 260, false);
    let config = ProbabilityRebuildValidationConfig {
        initial_training_events: 80,
        fold_events: 30,
        embargo_events: 6,
        ..ProbabilityRebuildValidationConfig::default()
    };

    let output =
        validate_rebuilt_phase_probability(&rows, M2Phase::M3, "chronology-protocol", &config)?;

    assert!(!output.report.folds.is_empty());
    assert!(output.report.embargo_events >= 6);
    assert!(output.report.development_through_ms < output.report.holdout_from_ms);
    assert!(
        output
            .report
            .folds
            .iter()
            .all(|fold| fold.training_through_ms < fold.validation_from_ms)
    );
    Ok(())
}

#[test]
fn chronology_never_uses_holdout_labels_to_select_or_fit() -> anyhow::Result<()> {
    let rows = synthetic_phase_rows(M2Phase::M2, 260, false);
    let config = ProbabilityRebuildValidationConfig {
        initial_training_events: 80,
        fold_events: 30,
        embargo_events: 6,
        ..ProbabilityRebuildValidationConfig::default()
    };
    let original =
        validate_rebuilt_phase_probability(&rows, M2Phase::M2, "no-holdout-tuning", &config)?;
    let mut mutated = rows.clone();
    for row in mutated
        .iter_mut()
        .filter(|row| row.observation_time_ms >= original.report.holdout_from_ms)
    {
        row.actual_up = !row.actual_up;
    }
    let after_mutation =
        validate_rebuilt_phase_probability(&mutated, M2Phase::M2, "no-holdout-tuning", &config)?;

    assert_eq!(
        original.report.selected_l2,
        after_mutation.report.selected_l2
    );
    assert_eq!(
        original.report.selected_calibration,
        after_mutation.report.selected_calibration
    );
    assert_eq!(original.artifact, after_mutation.artifact);
    assert_ne!(
        original.report.holdout_metrics,
        after_mutation.report.holdout_metrics
    );
    Ok(())
}

#[test]
fn chronology_identity_wins_an_exact_calibration_tie() {
    assert_eq!(
        ProbabilityRebuildCalibrationChoice::select(false, false),
        ProbabilityRebuildCalibrationChoice::Identity
    );
}

fn metrics(
    events: usize,
    brier: f64,
    log_loss: f64,
    auc: f64,
    ece: f64,
    high_confidence_error_rate: Option<f64>,
) -> M2ProbabilityMetrics {
    M2ProbabilityMetrics {
        events,
        brier,
        log_loss,
        auc,
        ece,
        calibration_intercept: 0.0,
        calibration_slope: 1.0,
        high_confidence_events: high_confidence_error_rate.map_or(0, |_| 100),
        high_confidence_error_rate,
    }
}

fn passing_gate_evidence() -> ProbabilityRebuildGateEvidence {
    ProbabilityRebuildGateEvidence {
        current: metrics(500, 0.220, 0.640, 0.72, 0.045, Some(0.20)),
        challenger: metrics(500, 0.210, 0.625, 0.72, 0.040, Some(0.18)),
        challenger_volatility_slices: BTreeMap::from([
            (
                "low".to_string(),
                metrics(300, 0.21, 0.62, 0.72, 0.04, Some(0.18)),
            ),
            (
                "medium".to_string(),
                metrics(150, 0.21, 0.62, 0.72, 0.06, Some(0.18)),
            ),
            (
                "high".to_string(),
                metrics(50, 0.21, 0.62, 0.72, 0.20, Some(0.18)),
            ),
        ]),
        monotone: true,
        transfer_current: Some(metrics(60, 0.220, 0.640, 0.72, 0.10, Some(0.20))),
        transfer_challenger: Some(metrics(60, 0.215, 0.635, 0.72, 0.10, Some(0.19))),
    }
}

#[test]
fn gates_accept_each_phase_independently() {
    let thresholds = ProbabilityRebuildGateThresholds::default();
    let accepted = evaluate_probability_rebuild_gates(&passing_gate_evidence(), &thresholds);
    let mut rejected_evidence = passing_gate_evidence();
    rejected_evidence.challenger.brier = 0.230;
    rejected_evidence.challenger.log_loss = 0.650;
    let rejected = evaluate_probability_rebuild_gates(&rejected_evidence, &thresholds);

    assert!(accepted.accepted);
    assert!(accepted.blockers.is_empty());
    assert!(!rejected.accepted);
    assert!(
        rejected
            .blockers
            .contains(&"holdout_brier_worse".to_string())
    );
    assert!(
        rejected
            .blockers
            .contains(&"holdout_log_loss_worse".to_string())
    );
}

#[test]
fn gates_enforce_ece_auc_confidence_monotonicity_and_transfer_quality() {
    let mut evidence = passing_gate_evidence();
    evidence.challenger.ece = 0.06;
    evidence
        .challenger_volatility_slices
        .get_mut("medium")
        .unwrap()
        .ece = 0.09;
    evidence.challenger.auc = evidence.current.auc - 0.02;
    evidence.challenger.high_confidence_error_rate = Some(0.25);
    evidence.monotone = false;
    evidence.transfer_challenger.as_mut().unwrap().brier = 0.230;
    evidence.transfer_challenger.as_mut().unwrap().log_loss = 0.650;

    let report =
        evaluate_probability_rebuild_gates(&evidence, &ProbabilityRebuildGateThresholds::default());

    for blocker in [
        "holdout_ece_above_limit",
        "volatility_slice_ece_above_limit:medium",
        "holdout_auc_drop_above_limit",
        "high_confidence_error_rate_worse",
        "distance_response_not_monotone",
        "transfer_brier_and_log_loss_worse",
    ] {
        assert!(report.blockers.contains(&blocker.to_string()), "{blocker}");
    }
}

#[test]
fn gates_persistence_refuses_a_different_immutable_identity() -> anyhow::Result<()> {
    let unique = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)?
        .as_nanos();
    let path = std::env::temp_dir().join(format!(
        "probability-rebuild-report-{}-{unique}.json",
        std::process::id()
    ));
    let report = ProbabilityRebuildRunReportV1 {
        schema_version: "ten-minute-m2-m3-probability-rebuild-report.v1".to_string(),
        identity_sha256: "sha256:first".to_string(),
        source_sha256: "source".to_string(),
        generated_at_ms: 1,
        phases: BTreeMap::new(),
        actionable: false,
    };
    persist_probability_rebuild_report_atomic(&path, &report)?;
    persist_probability_rebuild_report_atomic(&path, &report)?;

    let mut conflicting = report;
    conflicting.identity_sha256 = "sha256:second".to_string();
    let error = persist_probability_rebuild_report_atomic(&path, &conflicting)
        .expect_err("immutable report identity must not rotate in place");
    assert!(error.to_string().contains("identity"));
    Ok(())
}
