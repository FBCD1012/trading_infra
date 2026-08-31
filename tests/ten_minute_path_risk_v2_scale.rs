use std::collections::{BTreeMap, BTreeSet};

use trading_research::ten_minute_path_risk_v2::{
    PathRiskV2Dataset, PathRiskV2HistoricalVariation, PathRiskV2Phase, PathRiskV2Row,
    VolatilityScaleKind, chronological_v2_window_split, fit_remaining_volatility_scale,
    predict_remaining_volatility_bps,
};

#[test]
fn chronological_scale_split_keeps_phases_grouped_and_embargoed() {
    let dataset = synthetic_dataset(14);
    let split = chronological_v2_window_split(&dataset.rows, 6, 3, 1).expect("split dataset");

    assert_eq!(split.training_windows.len(), 6);
    assert_eq!(split.selection_windows.len(), 3);
    assert_eq!(split.holdout_windows.len(), 3);
    assert_eq!(split.embargoed_windows.len(), 2);
    assert!(split.training_windows.is_disjoint(&split.selection_windows));
    assert!(split.training_windows.is_disjoint(&split.holdout_windows));
    assert!(split.selection_windows.is_disjoint(&split.holdout_windows));
    for window in dataset
        .rows
        .iter()
        .map(|row| row.window_start_ms)
        .collect::<BTreeSet<_>>()
    {
        let memberships = [
            split.training_windows.contains(&window),
            split.selection_windows.contains(&window),
            split.holdout_windows.contains(&window),
            split.embargoed_windows.contains(&window),
        ];
        assert_eq!(memberships.into_iter().filter(|value| *value).count(), 1);
    }
}

#[test]
fn shar_scale_fit_is_deterministic_positive_asymmetric_and_training_only() {
    let dataset = synthetic_dataset(24);
    let split = chronological_v2_window_split(&dataset.rows, 14, 4, 1).expect("split dataset");
    let first = fit_remaining_volatility_scale(
        &dataset.rows,
        PathRiskV2Phase::M2,
        VolatilityScaleKind::Shar,
        &split.training_windows,
        0.1,
        2_000,
    )
    .expect("fit SHAR scale");
    let second = fit_remaining_volatility_scale(
        &dataset.rows,
        PathRiskV2Phase::M2,
        VolatilityScaleKind::Shar,
        &split.training_windows,
        0.1,
        2_000,
    )
    .expect("fit deterministic SHAR scale");
    assert_eq!(first, second);

    let probe = dataset
        .rows
        .iter()
        .find(|row| row.phase == PathRiskV2Phase::M2)
        .expect("M2 probe");
    let mut swapped = probe.clone();
    let variation = swapped
        .variation_by_horizon_secs
        .get_mut(&180)
        .expect("180s horizon")
        .as_mut()
        .expect("180s variation");
    std::mem::swap(
        &mut variation.positive_semivariance,
        &mut variation.negative_semivariance,
    );
    let original_prediction =
        predict_remaining_volatility_bps(&first, probe).expect("predict original");
    let swapped_prediction =
        predict_remaining_volatility_bps(&first, &swapped).expect("predict swapped");
    assert!(original_prediction > 0.0 && swapped_prediction > 0.0);
    assert!((original_prediction - swapped_prediction).abs() > 1e-6);

    let mut changed_holdout = dataset.clone();
    for row in &mut changed_holdout.rows {
        if split.holdout_windows.contains(&row.window_start_ms) {
            row.future_path_variation.realized_variance = 100.0;
        }
    }
    let after_holdout_change = fit_remaining_volatility_scale(
        &changed_holdout.rows,
        PathRiskV2Phase::M2,
        VolatilityScaleKind::Shar,
        &split.training_windows,
        0.1,
        2_000,
    )
    .expect("fit after holdout change");
    assert_eq!(first, after_holdout_change);
}

fn synthetic_dataset(windows: usize) -> PathRiskV2Dataset {
    let start = 1_800_000_000_000_i64;
    let mut rows = Vec::new();
    for index in 0..windows {
        let window_start_ms = start + index as i64 * 600_000;
        let x = 0.00005 + index as f64 * 0.00001;
        for phase in [PathRiskV2Phase::M2, PathRiskV2Phase::M3] {
            let phase_scale = if phase == PathRiskV2Phase::M2 {
                1.0
            } else {
                0.85
            };
            let positive = x * (0.3 + index as f64 / windows as f64 * 0.2);
            let negative = x - positive;
            let expected_bps = (35.0 + negative.sqrt() * 8_000.0) * phase_scale;
            let future_variance = (expected_bps / 10_000.0).powi(2);
            let variation = PathRiskV2HistoricalVariation {
                realized_variance: x,
                positive_semivariance: positive,
                negative_semivariance: negative,
                bipower_variation: x * 0.8,
                jump_variation: x * 0.2,
                jump_ratio: 0.2,
                realized_quarticity: x * x,
                trade_count: 30 + index,
                aggressive_trade_imbalance: index as f64 / windows as f64 * 0.5 - 0.25,
                high_low_range_bps: x.sqrt() * 10_000.0,
            };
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
                remaining_volatility_bps: 20.0,
                price_change_bps: BTreeMap::from([(10, 1.0), (30, 2.0), (60, 3.0), (180, 4.0)]),
                variation_by_horizon_secs: BTreeMap::from([
                    (10, Some(variation.clone())),
                    (30, Some(variation.clone())),
                    (60, Some(variation.clone())),
                    (180, Some(variation.clone())),
                ]),
                volatility_of_volatility: x.sqrt() * 0.1,
                trade_arrival_intensity_180s: 1.0 + index as f64 * 0.01,
                aggressive_trade_imbalance_180s: variation.aggressive_trade_imbalance,
                high_low_range_180s_bps: variation.high_low_range_bps,
                microstructure_features: None,
                future_path_variation: PathRiskV2HistoricalVariation {
                    realized_variance: future_variance,
                    positive_semivariance: future_variance * 0.5,
                    negative_semivariance: future_variance * 0.5,
                    bipower_variation: future_variance * 0.8,
                    jump_variation: future_variance * 0.2,
                    jump_ratio: 0.2,
                    realized_quarticity: future_variance * future_variance,
                    trade_count: 100,
                    aggressive_trade_imbalance: 0.0,
                    high_low_range_bps: expected_bps,
                },
                max_up_bps: expected_bps * 0.7,
                max_down_bps: expected_bps * 0.6,
                max_up_offset_ms: 100_000,
                max_down_offset_ms: 200_000,
            });
        }
    }
    PathRiskV2Dataset {
        schema_version: "ten_minute_path_risk_v2_dataset.v1".to_string(),
        source_sha256: "synthetic".to_string(),
        independent_windows: windows,
        rows,
        actionable: false,
    }
}
