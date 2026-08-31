use std::collections::BTreeMap;
use trading_research::ten_minute_path_risk_v2::{
    PathRiskV2Dataset, PathRiskV2HistoricalVariation, PathRiskV2LiveInputV1, PathRiskV2Phase,
    PathRiskV2Row, QuantileBoostConfig, V2VolatilityTrainingConfig, fit_linear_quantile,
    fit_quantile_boosted_stumps, pinball_loss_v2, predict_path_risk_v2_live,
    predict_path_risk_v2_row, project_non_crossing_quantiles, train_v2_volatility_head,
};

fn raw_only_fixture() -> &'static (
    PathRiskV2Dataset,
    trading_research::ten_minute_path_risk_v2::V2VolatilityHeadOutput,
) {
    static FIXTURE: std::sync::OnceLock<(
        PathRiskV2Dataset,
        trading_research::ten_minute_path_risk_v2::V2VolatilityHeadOutput,
    )> = std::sync::OnceLock::new();
    FIXTURE.get_or_init(|| {
        let dataset = path_dataset(48);
        let artifact = train_v2_volatility_head(
            &dataset,
            None,
            &V2VolatilityTrainingConfig {
                training_fraction: 0.60,
                selection_fraction: 0.20,
                embargo_windows: 2,
                scale_iterations: 200,
                quantile_iterations: 10,
                minimum_leaf_rows: 4,
                coverage_bootstrap_iterations: 20,
                coverage_bootstrap_seed: 99,
                calibration_shrinkage_prior_rows: 20,
            },
        )
        .unwrap();
        (dataset, artifact)
    })
}

fn live_input(row: &PathRiskV2Row) -> PathRiskV2LiveInputV1 {
    PathRiskV2LiveInputV1 {
        event_cluster_id: row.event_cluster_id.clone(),
        phase: row.phase,
        window_start_ms: row.window_start_ms,
        observation_time_ms: row.observation_time_ms,
        target_settlement_ms: row.target_settlement_ms,
        current_price: row.current_price,
        remaining_volatility_bps: row.remaining_volatility_bps,
        price_change_bps: row.price_change_bps.clone(),
        variation_by_horizon_secs: row.variation_by_horizon_secs.clone(),
        volatility_of_volatility: row.volatility_of_volatility,
        trade_arrival_intensity_180s: row.trade_arrival_intensity_180s,
        aggressive_trade_imbalance_180s: row.aggressive_trade_imbalance_180s,
        high_low_range_180s_bps: row.high_low_range_180s_bps,
        actionable: false,
    }
}

#[test]
fn raw_only_matches_v1_raw_bits_for_both_phases() {
    use trading_research::ten_minute_path_risk_v2::predict_path_risk_v2_raw_live;
    let (dataset, artifact) = raw_only_fixture();
    for row in &dataset.rows {
        let legacy = predict_path_risk_v2_row(artifact, row).unwrap();
        let raw = predict_path_risk_v2_raw_live(artifact, &live_input(row)).unwrap();
        assert_eq!(
            raw.upper_bps.map(f64::to_bits),
            legacy.raw_upper_bps.map(f64::to_bits)
        );
        assert_eq!(
            raw.lower_bps.map(f64::to_bits),
            legacy.raw_lower_bps.map(f64::to_bits)
        );
        assert_eq!(
            raw.predicted_scale_bps.to_bits(),
            legacy.predicted_scale_bps.to_bits()
        );
        assert_eq!(raw.regime, legacy.regime);
        assert_eq!(raw.event_cluster_id, legacy.event_cluster_id);
        assert_eq!(raw.phase, legacy.phase);
        assert_eq!(raw.window_start_ms, legacy.window_start_ms);
        assert_eq!(raw.observation_time_ms, legacy.observation_time_ms);
        assert_eq!(raw.target_settlement_ms, legacy.target_settlement_ms);
        assert!(!raw.actionable);
    }
}

#[test]
fn raw_only_does_not_call_or_require_legacy_correction_tables() {
    use trading_research::ten_minute_path_risk_v2::predict_path_risk_v2_raw_live;
    let (dataset, artifact) = raw_only_fixture();
    let mut without_corrections = artifact.clone();
    without_corrections
        .coverage_calibration
        .phase_side_calibrations
        .clear();
    for row in &dataset.rows[..2] {
        let input = live_input(row);
        assert!(predict_path_risk_v2_live(&without_corrections, &input).is_err());
        assert_eq!(
            predict_path_risk_v2_raw_live(&without_corrections, &input).unwrap(),
            predict_path_risk_v2_raw_live(artifact, &input).unwrap(),
        );
    }
}

#[test]
fn raw_only_serialization_is_versioned_and_excludes_calibration() {
    use trading_research::ten_minute_path_risk_v2::{
        PathRiskV2LivePredictionV2, predict_path_risk_v2_raw_live,
    };
    let (dataset, artifact) = raw_only_fixture();
    let input = live_input(&dataset.rows[0]);
    let prediction = predict_path_risk_v2_raw_live(artifact, &input).unwrap();
    let json = serde_json::to_value(&prediction).unwrap();
    assert_eq!(
        json["schema_version"],
        "ten_minute_path_risk_v2_live_prediction.v2"
    );
    assert_eq!(json["upper_bps"].as_array().unwrap().len(), 3);
    assert_eq!(json["lower_bps"].as_array().unwrap().len(), 3);
    assert!(
        !json
            .as_object()
            .unwrap()
            .keys()
            .any(|key| key.contains("calibrat"))
    );
    assert_eq!(
        serde_json::from_value::<PathRiskV2LivePredictionV2>(json).unwrap(),
        prediction
    );
    let legacy =
        serde_json::to_value(predict_path_risk_v2_live(artifact, &input).unwrap()).unwrap();
    assert!(serde_json::from_value::<PathRiskV2LivePredictionV2>(legacy).is_err());
}

#[test]
fn raw_only_preserves_research_and_feature_guards() {
    use trading_research::ten_minute_path_risk_v2::predict_path_risk_v2_raw_live;
    let (dataset, artifact) = raw_only_fixture();
    let input = live_input(&dataset.rows[0]);
    let mut invalid = input.clone();
    invalid.actionable = true;
    assert!(predict_path_risk_v2_raw_live(artifact, &invalid).is_err());
    invalid = input.clone();
    invalid.price_change_bps.remove(&60);
    assert!(predict_path_risk_v2_raw_live(artifact, &invalid).is_err());
    invalid = input.clone();
    invalid.trade_arrival_intensity_180s = f64::NAN;
    assert!(predict_path_risk_v2_raw_live(artifact, &invalid).is_err());
    let mut invalid_artifact = artifact.clone();
    invalid_artifact.actionable = true;
    assert!(predict_path_risk_v2_raw_live(&invalid_artifact, &input).is_err());
    invalid_artifact = artifact.clone();
    invalid_artifact.schema_version = "unsupported".into();
    assert!(predict_path_risk_v2_raw_live(&invalid_artifact, &input).is_err());
    invalid_artifact = artifact.clone();
    invalid_artifact
        .coverage_calibration
        .regime_boundaries
        .clear();
    assert!(predict_path_risk_v2_raw_live(&invalid_artifact, &input).is_err());
}

#[test]
fn quantile_boosting_is_deterministic_finite_and_beats_linear_on_nonlinear_data() {
    let features = (-30..=30)
        .map(|value| vec![value as f64 / 10.0])
        .collect::<Vec<_>>();
    let targets = features
        .iter()
        .map(|row| row[0].powi(2) + if row[0] > 0.0 { 0.3 } else { 0.0 })
        .collect::<Vec<_>>();
    let config = QuantileBoostConfig {
        quantile: 0.5,
        iterations: 40,
        learning_rate: 0.2,
        minimum_leaf_rows: 4,
        l2_leaf_penalty: 0.1,
    };

    let first = fit_quantile_boosted_stumps(&features, &targets, &config).expect("fit boost");
    let second = fit_quantile_boosted_stumps(&features, &targets, &config).expect("refit boost");
    assert_eq!(first, second);
    assert_eq!(first.stumps.len(), config.iterations);
    assert!(first.stumps.iter().all(|stump| {
        stump.threshold.is_finite() && stump.left_value.is_finite() && stump.right_value.is_finite()
    }));

    let linear =
        fit_linear_quantile(&features, &targets, 0.5, 0.1, 3_000).expect("fit linear baseline");
    let boosted_predictions = features
        .iter()
        .map(|row| first.predict(row).expect("boost prediction"))
        .collect::<Vec<_>>();
    let linear_predictions = features
        .iter()
        .map(|row| linear.predict(row).expect("linear prediction"))
        .collect::<Vec<_>>();
    let boosted_loss = pinball_loss_v2(&targets, &boosted_predictions, 0.5).unwrap();
    let linear_loss = pinball_loss_v2(&targets, &linear_predictions, 0.5).unwrap();
    assert!(
        boosted_loss < linear_loss * 0.65,
        "{boosted_loss} vs {linear_loss}"
    );
}

#[test]
fn quantile_models_reject_bad_contracts_and_project_non_crossing_outputs() {
    let config = QuantileBoostConfig {
        quantile: 0.8,
        iterations: 5,
        learning_rate: 0.1,
        minimum_leaf_rows: 2,
        l2_leaf_penalty: 0.0,
    };
    assert!(fit_quantile_boosted_stumps(&[], &[], &config).is_err());
    assert!(fit_quantile_boosted_stumps(&[vec![1.0]], &[1.0, 2.0], &config).is_err());
    assert!(
        fit_quantile_boosted_stumps(&[vec![f64::NAN], vec![1.0]], &[1.0, 2.0], &config).is_err()
    );
    assert!(pinball_loss_v2(&[1.0], &[1.0], 1.0).is_err());

    assert_eq!(
        project_non_crossing_quantiles([9.0, 3.0, 7.0]),
        [3.0, 7.0, 9.0]
    );
}

#[test]
fn v2_volatility_head_trains_two_non_actionable_phase_models_deterministically() {
    let dataset = path_dataset(48);
    let config = V2VolatilityTrainingConfig {
        training_fraction: 0.60,
        selection_fraction: 0.20,
        embargo_windows: 2,
        scale_iterations: 800,
        quantile_iterations: 20,
        minimum_leaf_rows: 4,
        coverage_bootstrap_iterations: 200,
        coverage_bootstrap_seed: 0x5eed,
        calibration_shrinkage_prior_rows: 20,
    };
    let first = train_v2_volatility_head(&dataset, None, &config).expect("train V2 head");
    let second = train_v2_volatility_head(&dataset, None, &config).expect("repeat V2 head");
    assert_eq!(first, second);
    assert_eq!(first.phase_models.len(), 2);
    assert_eq!(first.report.phase_reports.len(), 2);
    assert_eq!(first.coverage_calibration.phase_side_calibrations.len(), 4);
    assert_eq!(first.coverage_report.comparisons.len(), 48);
    assert!(!first.actionable);
    assert!(!first.coverage_calibration.actionable);
    assert!(!first.coverage_report.actionable);
    assert!(first.phase_models.iter().all(|model| !model.actionable));
    assert!(first.report.phase_reports.iter().all(|report| {
        report.holdout_windows > 0
            && report.selected_holdout_pinball.is_finite()
            && report.phase_baseline_holdout_pinball.is_finite()
    }));
    assert!(
        first
            .coverage_report
            .comparisons
            .iter()
            .filter(|comparison| comparison.regime.is_none())
            .all(|comparison| {
                comparison.raw.as_ref().unwrap().sample_count > 0
                    && comparison.calibrated.as_ref().unwrap().sample_count > 0
                    && comparison.phase_baseline.as_ref().unwrap().sample_count > 0
            })
    );

    let mut mutated_holdout = dataset.clone();
    for row in mutated_holdout.rows.iter_mut().rev().take(8) {
        row.max_up_bps *= 100.0;
        row.max_down_bps *= 100.0;
    }
    let mutated = train_v2_volatility_head(&mutated_holdout, None, &config)
        .expect("train after holdout mutation");
    assert_eq!(first.phase_models, mutated.phase_models);
    assert_eq!(first.coverage_calibration, mutated.coverage_calibration);
    assert_ne!(first.coverage_report, mutated.coverage_report);
}

#[test]
fn live_feature_prediction_matches_the_same_historical_row_without_future_labels() {
    let dataset = path_dataset(48);
    let artifact = train_v2_volatility_head(
        &dataset,
        None,
        &V2VolatilityTrainingConfig {
            training_fraction: 0.60,
            selection_fraction: 0.20,
            embargo_windows: 2,
            scale_iterations: 200,
            quantile_iterations: 10,
            minimum_leaf_rows: 4,
            coverage_bootstrap_iterations: 20,
            coverage_bootstrap_seed: 99,
            calibration_shrinkage_prior_rows: 20,
        },
    )
    .unwrap();
    let row = &dataset.rows[0];
    let live = PathRiskV2LiveInputV1 {
        event_cluster_id: row.event_cluster_id.clone(),
        phase: row.phase,
        window_start_ms: row.window_start_ms,
        observation_time_ms: row.observation_time_ms,
        target_settlement_ms: row.target_settlement_ms,
        current_price: row.current_price,
        remaining_volatility_bps: row.remaining_volatility_bps,
        price_change_bps: row.price_change_bps.clone(),
        variation_by_horizon_secs: row.variation_by_horizon_secs.clone(),
        volatility_of_volatility: row.volatility_of_volatility,
        trade_arrival_intensity_180s: row.trade_arrival_intensity_180s,
        aggressive_trade_imbalance_180s: row.aggressive_trade_imbalance_180s,
        high_low_range_180s_bps: row.high_low_range_180s_bps,
        actionable: false,
    };

    assert_eq!(
        predict_path_risk_v2_live(&artifact, &live).unwrap(),
        predict_path_risk_v2_row(&artifact, row).unwrap()
    );
}

fn path_dataset(windows: usize) -> PathRiskV2Dataset {
    let mut rows = Vec::new();
    let start = 1_800_000_000_000_i64;
    for index in 0..windows {
        for phase in [PathRiskV2Phase::M2, PathRiskV2Phase::M3] {
            let x = 0.00004 + index as f64 * 0.000003;
            let signed = index as f64 / windows as f64 * 2.0 - 1.0;
            let historical_variation = variation(x, signed);
            let window_start_ms = start + index as i64 * 600_000;
            let scale = x.sqrt() * 10_000.0;
            rows.push(PathRiskV2Row {
                event_cluster_id: format!("event-{index:03}"),
                phase,
                window_start_ms,
                observation_time_ms: window_start_ms
                    + if phase == PathRiskV2Phase::M2 {
                        120_000
                    } else {
                        180_000
                    },
                target_settlement_ms: window_start_ms + 600_000,
                actual_up: index % 2 == 0,
                strike_price: 100.0,
                current_price: 100.0,
                remaining_volatility_bps: scale,
                price_change_bps: BTreeMap::from([
                    (10, signed),
                    (30, signed * 2.0),
                    (60, signed * 3.0),
                    (180, signed * 4.0),
                ]),
                variation_by_horizon_secs: BTreeMap::from([
                    (10, Some(historical_variation.clone())),
                    (30, Some(historical_variation.clone())),
                    (60, Some(historical_variation.clone())),
                    (180, Some(historical_variation.clone())),
                ]),
                volatility_of_volatility: x.sqrt() * 0.1,
                trade_arrival_intensity_180s: 1.0 + signed.abs(),
                aggressive_trade_imbalance_180s: signed * 0.5,
                high_low_range_180s_bps: scale,
                microstructure_features: None,
                future_path_variation: variation(x * (1.0 + signed.abs() * 0.3), signed),
                max_up_bps: scale * (0.5 + signed * signed),
                max_down_bps: scale * (0.6 + (signed + 0.2).powi(2)),
                max_up_offset_ms: 100_000,
                max_down_offset_ms: 200_000,
            });
        }
    }
    PathRiskV2Dataset {
        schema_version: "ten_minute_path_risk_v2_dataset.v1".into(),
        source_sha256: "synthetic".into(),
        independent_windows: windows,
        rows,
        actionable: false,
    }
}

fn variation(rv: f64, signed: f64) -> PathRiskV2HistoricalVariation {
    PathRiskV2HistoricalVariation {
        realized_variance: rv,
        positive_semivariance: rv * (0.5 + signed * 0.2),
        negative_semivariance: rv * (0.5 - signed * 0.2),
        bipower_variation: rv * 0.8,
        jump_variation: rv * 0.2,
        jump_ratio: 0.2,
        realized_quarticity: rv * rv,
        trade_count: 100,
        aggressive_trade_imbalance: signed * 0.5,
        high_low_range_bps: rv.sqrt() * 10_000.0,
    }
}
