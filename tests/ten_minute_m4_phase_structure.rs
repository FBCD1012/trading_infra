use std::collections::BTreeSet;

use trading_system::research::{
    ten_minute_m2::{M2DatasetRow, M2Phase},
    ten_minute_m4::{
        M4Dataset, M4PhaseStructure, M4SourceFile, M4SourceProvenance, M4TrainingConfig,
        build_m4_dataset_from_m2_rows, compare_m4_phase_structures,
    },
};

#[test]
fn feature_recipes_are_strictly_nested() {
    assert_eq!(
        M4PhaseStructure::Shared.active_feature_indices(),
        &[0, 1, 5]
    );
    assert_eq!(
        M4PhaseStructure::PhaseIntercept.active_feature_indices(),
        &[0, 1, 2, 5]
    );
    assert_eq!(
        M4PhaseStructure::PhaseInterceptZSlope.active_feature_indices(),
        &[0, 1, 2, 3, 5]
    );
    assert_eq!(M4PhaseStructure::Shared.name(), "shared");
    assert_eq!(M4PhaseStructure::PhaseIntercept.name(), "phase_intercept");
    assert_eq!(
        M4PhaseStructure::PhaseInterceptZSlope.name(),
        "phase_intercept_z_slope"
    );
}

#[test]
fn comparisons_reuse_identical_oof_keys_weights_and_seal_holdout() {
    let dataset = dataset(264);
    let config = M4TrainingConfig::default();
    let comparison = compare_m4_phase_structures(&dataset, &config).unwrap();

    assert_eq!(comparison.development_events, 144);
    assert_eq!(comparison.holdout_event_ids.len(), 120);
    assert_eq!(comparison.fold_count, 2);
    assert_eq!(comparison.results.len(), 3);
    let incumbent_keys = keys(&comparison.incumbent_oof_predictions);
    assert_eq!(incumbent_keys.len(), 128);
    for result in &comparison.results {
        assert_eq!(keys(&result.oof_predictions), incumbent_keys);
        assert_eq!(result.diagnostics.overall.independent_events, 64);
        assert!((result.diagnostics.overall.effective_event_weight - 64.0).abs() < 1e-12);
        assert!(config.l2_grid.contains(&result.selected_l2));
    }
    let holdout = comparison
        .holdout_event_ids
        .iter()
        .cloned()
        .collect::<BTreeSet<_>>();
    assert!(
        incumbent_keys
            .iter()
            .all(|(event, _, _, _)| !holdout.contains(event))
    );
    assert_eq!(
        comparison,
        compare_m4_phase_structures(&dataset, &config).unwrap()
    );
}

fn keys(
    rows: &[trading_system::research::ten_minute_m4::M4ScoredRow],
) -> BTreeSet<(String, M2Phase, i64, i64)> {
    rows.iter()
        .map(|row| {
            (
                row.event_cluster_id.clone(),
                row.phase,
                row.observation_time_ms,
                row.target_settlement_ms,
            )
        })
        .collect()
}

fn dataset(events: usize) -> M4Dataset {
    let mut rows = Vec::new();
    for index in 0..events {
        let actual_up = index % 3 != 0;
        let sign = if actual_up { 1.0 } else { -1.0 };
        let start = 1_800_000_000_000 + index as i64 * 600_000;
        let volatility = [10.0, 20.0, 35.0][index % 3];
        rows.push(m2_row(
            index,
            M2Phase::M2,
            start,
            0.8 * sign + (index % 7) as f64 * 0.03,
            0.2 * sign,
            volatility,
            actual_up,
        ));
        rows.push(m2_row(
            index,
            M2Phase::M3,
            start,
            1.2 * sign - (index % 5) as f64 * 0.02,
            -0.1 * sign,
            volatility,
            actual_up,
        ));
    }
    build_m4_dataset_from_m2_rows(&rows, provenance()).unwrap()
}

#[allow(clippy::too_many_arguments)]
fn m2_row(
    index: usize,
    phase: M2Phase,
    start: i64,
    z: f64,
    momentum: f64,
    volatility: f64,
    actual_up: bool,
) -> M2DatasetRow {
    M2DatasetRow {
        event_cluster_id: format!("event-{index:03}"),
        phase,
        window_start_ms: start,
        observation_time_ms: start + phase.elapsed_ms(),
        observation_id: format!("event-{index:03}-{phase:?}"),
        target_settlement_ms: start + 600_000,
        strike_price: 100.0,
        current_price: 100.0 + z / 100.0,
        distance_to_strike_bps: z * volatility,
        m0_remaining_volatility_bps: volatility,
        remaining_secs: phase.remaining_secs(),
        z_remaining: z,
        price_change_60s_bps: Some(momentum),
        actual_up,
    }
}

fn provenance() -> M4SourceProvenance {
    M4SourceProvenance {
        source_m2_schema_version: "ten-minute-m2-dataset.v2".to_string(),
        max_markout_lag_ms: 5_000,
        max_snapshot_age_ms: 2_000,
        max_m0_anchor_delay_ms: 10_000,
        markouts: source("markouts.csv", "sha256:markouts"),
        microstructure: source("microstructure.csv", "sha256:microstructure"),
    }
}

fn source(path: &str, hash: &str) -> M4SourceFile {
    M4SourceFile {
        original_path: path.into(),
        snapshot_path: format!("m4_source_snapshot/{path}").into(),
        sha256: hash.to_string(),
        bytes: 1,
    }
}
