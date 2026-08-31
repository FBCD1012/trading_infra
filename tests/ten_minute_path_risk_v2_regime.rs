use std::collections::{BTreeMap, BTreeSet};

use trading_research::ten_minute_path_risk_v2::{
    PathRiskV2HistoricalVariation, PathRiskV2Phase, PathRiskV2Row,
    PhaseVolatilityRegimeBoundariesV1, RemainingVolatilityScaleModel, VolatilityRegimeV1,
    VolatilityScaleKind, classify_phase_regime, fit_phase_regime_boundaries,
};

#[test]
fn regime_boundaries_are_phase_specific_ordered_and_training_only() {
    let mut rows = rows();
    let training = (0..9)
        .map(|index| index as i64 * 600_000)
        .collect::<BTreeSet<_>>();
    let model = scale_model(PathRiskV2Phase::M2);

    let first = fit_phase_regime_boundaries(&rows, PathRiskV2Phase::M2, &model, &training)
        .expect("fit first boundaries");
    assert_eq!(first.phase, PathRiskV2Phase::M2);
    assert_eq!(first.training_windows, 9);
    assert!(first.low_medium_bps < first.medium_high_bps);
    assert!(!first.actionable);

    for row in rows
        .iter_mut()
        .filter(|row| !training.contains(&row.window_start_ms))
    {
        row.trade_arrival_intensity_180s = 1_000_000.0;
    }
    let second = fit_phase_regime_boundaries(&rows, PathRiskV2Phase::M2, &model, &training)
        .expect("fit boundaries after holdout mutation");
    assert_eq!(first, second);
}

#[test]
fn regime_assignment_respects_frozen_boundaries_and_ties() {
    let boundaries = PhaseVolatilityRegimeBoundariesV1 {
        phase: PathRiskV2Phase::M3,
        low_medium_bps: 10.0,
        medium_high_bps: 20.0,
        training_windows: 100,
        actionable: false,
    };

    assert_eq!(
        classify_phase_regime(&boundaries, PathRiskV2Phase::M3, 10.0).unwrap(),
        VolatilityRegimeV1::Low
    );
    assert_eq!(
        classify_phase_regime(&boundaries, PathRiskV2Phase::M3, 15.0).unwrap(),
        VolatilityRegimeV1::Medium
    );
    assert_eq!(
        classify_phase_regime(&boundaries, PathRiskV2Phase::M3, 20.0).unwrap(),
        VolatilityRegimeV1::Medium
    );
    assert_eq!(
        classify_phase_regime(&boundaries, PathRiskV2Phase::M3, 20.1).unwrap(),
        VolatilityRegimeV1::High
    );
    assert!(classify_phase_regime(&boundaries, PathRiskV2Phase::M2, 15.0).is_err());
}

fn scale_model(phase: PathRiskV2Phase) -> RemainingVolatilityScaleModel {
    let mut coefficients = vec![0.0; 12];
    coefficients[11] = 1.0;
    RemainingVolatilityScaleModel {
        phase,
        kind: VolatilityScaleKind::Har,
        feature_names: (0..12).map(|index| format!("f{index}")).collect(),
        feature_means: vec![0.0; 12],
        feature_scales: vec![1.0; 12],
        intercept: 0.0,
        coefficients,
        l2: 0.1,
        training_windows: 9,
        actionable: false,
    }
}

fn rows() -> Vec<PathRiskV2Row> {
    let mut rows = Vec::new();
    for phase in [PathRiskV2Phase::M2, PathRiskV2Phase::M3] {
        for index in 0..12 {
            let window_start_ms = index as i64 * 600_000;
            let variation = PathRiskV2HistoricalVariation {
                realized_variance: 1e-6,
                positive_semivariance: 5e-7,
                negative_semivariance: 5e-7,
                bipower_variation: 8e-7,
                jump_variation: 2e-7,
                jump_ratio: 0.2,
                realized_quarticity: 1e-12,
                trade_count: 100,
                aggressive_trade_imbalance: 0.0,
                high_low_range_bps: 10.0,
            };
            rows.push(PathRiskV2Row {
                event_cluster_id: format!("event-{index}"),
                phase,
                window_start_ms,
                observation_time_ms: window_start_ms + 120_000,
                target_settlement_ms: window_start_ms + 600_000,
                actual_up: index % 2 == 0,
                strike_price: 100.0,
                current_price: 100.0,
                remaining_volatility_bps: 10.0,
                price_change_bps: BTreeMap::from([(10, 0.0), (30, 0.0), (60, 0.0), (180, 0.0)]),
                variation_by_horizon_secs: BTreeMap::from([
                    (10, Some(variation.clone())),
                    (30, Some(variation.clone())),
                    (60, Some(variation.clone())),
                    (180, Some(variation.clone())),
                ]),
                volatility_of_volatility: 0.0,
                trade_arrival_intensity_180s: index as f64 + 1.0,
                aggressive_trade_imbalance_180s: 0.0,
                high_low_range_180s_bps: 10.0,
                microstructure_features: None,
                future_path_variation: variation,
                max_up_bps: 5.0,
                max_down_bps: 5.0,
                max_up_offset_ms: 100_000,
                max_down_offset_ms: 200_000,
            });
        }
    }
    rows
}
