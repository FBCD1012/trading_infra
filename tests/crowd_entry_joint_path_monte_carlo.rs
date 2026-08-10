use trading_system::crowd_entry::{
    joint_path::{
        JOINT_FRAME_SCHEMA_VERSION, JOINT_PATH_PROTOCOL_VERSION, JointMarketFrameV1,
        JointPathBlockV1, JointPathFeatureSpecV1, JointPathStepV1,
    },
    joint_path_model::{
        CrowdEntryJointPathArtifactV1, JOINT_PATH_ARTIFACT_VERSION, JointPathCalibrationStateV1,
        JointPathCalibrationV1, JointPathValidationMetricsV1,
    },
    joint_path_monte_carlo::{
        JointPathNeighborCacheV1, JointPathReadinessV1, JointPathSimulationConfig,
        simulate_joint_paths, simulate_joint_paths_with_cache,
    },
};

fn state(flow_decay_score: f64) -> JointMarketFrameV1 {
    JointMarketFrameV1 {
        schema_version: JOINT_FRAME_SCHEMA_VERSION.to_owned(),
        sequence_id: "live:sequence:1".to_owned(),
        frame_index: 1,
        end_ts_ms: 1_800_000_000_000,
        mid_price: 65_000.0,
        log_return_5s: 0.0,
        return_10s: 0.0,
        return_30s: 0.0,
        return_60s: 0.0,
        aggressive_buy_qty: None,
        aggressive_sell_qty: None,
        trade_qty: None,
        cvd_60s: 0.0,
        flow_imbalance: None,
        flow_state: "AbsorbedFlow".to_owned(),
        flow_decay_score,
        cvd_trend: "Up".to_owned(),
        bid_depth_near: None,
        ask_depth_near: None,
        depth_pressure: 0.0,
        spread_bps: None,
        order_book_age_ms: 20,
        realized_volatility: 0.001,
        jump_score: 0.0,
        data_quality: 1.0,
        depth_behavior: None,
        open_interest: None,
        open_interest_change: None,
        liquidation_buy_qty: None,
        liquidation_sell_qty: None,
    }
}

fn block(
    block_id: &str,
    first_source_index: u64,
    anchor: f64,
    step_return: f64,
) -> JointPathBlockV1 {
    JointPathBlockV1 {
        block_id: block_id.to_owned(),
        sequence_id: format!("history:{block_id}"),
        anchor_features: vec![anchor],
        steps: (0..2)
            .map(|offset| JointPathStepV1 {
                source_frame_index: first_source_index + offset,
                source_end_ts_ms: 1_799_999_000_000 + offset as i64 * 5_000,
                log_return_5s: step_return,
                next_state_features: vec![anchor],
            })
            .collect(),
    }
}

fn artifact() -> CrowdEntryJointPathArtifactV1 {
    CrowdEntryJointPathArtifactV1 {
        artifact_version: JOINT_PATH_ARTIFACT_VERSION.to_owned(),
        artifact_id: "joint-path-test".to_owned(),
        protocol_version: JOINT_PATH_PROTOCOL_VERSION.to_owned(),
        protocol_hash: "sha256:test".to_owned(),
        frame_schema_version: JOINT_FRAME_SCHEMA_VERSION.to_owned(),
        built_at_ms: 1_799_999_900_000,
        training_start_ms: 1_700_000_000_000,
        training_cutoff_ms: 1_799_999_800_000,
        valid_until_ms: 1_900_000_000_000,
        feature_spec: JointPathFeatureSpecV1 {
            names: vec!["flow_decay_score".to_owned()],
            centers: vec![0.0],
            scales: vec![0.25],
            weights: vec![1.0],
        },
        blocks: vec![
            block("up-regime", 10, 1.0, 0.001),
            block("down-regime", 20, -1.0, -0.001),
        ],
        min_effective_neighbors: 0.9,
        min_valid_paths: 200,
        calibration: JointPathCalibrationV1 {
            state: JointPathCalibrationStateV1::Accepted,
            method: Default::default(),
            intercept: 0.0,
            slope: 1.0,
            beta_log_one_minus_slope: 0.0,
            fitted_sample_count: 500,
            accepted_reason: Some("test fixture".to_owned()),
            blockers: Vec::new(),
        },
        validation: JointPathValidationMetricsV1 {
            fold_count: 4,
            scored_sample_count: 400,
            raw_brier: Some(0.22),
            calibrated_brier: Some(0.21),
            raw_log_loss: Some(0.64),
            calibrated_log_loss: Some(0.62),
            v5_brier: Some(0.31),
            v5_log_loss: Some(0.78),
            baseline_brier: 0.25,
        },
    }
}

fn config() -> JointPathSimulationConfig {
    JointPathSimulationConfig {
        paths: 512,
        horizon_steps: 4,
        min_block_steps: 2,
        max_block_steps: 2,
        max_neighbors: 2,
        distance_temperature: 1.0,
        tie_epsilon: 1e-12,
    }
}

#[test]
fn samples_contiguous_joint_blocks_instead_of_independent_columns() {
    let estimate = simulate_joint_paths(&artifact(), &state(1.0), config(), 41).unwrap();

    assert_eq!(estimate.readiness, JointPathReadinessV1::Ready);
    assert_eq!(estimate.first_path_source_frame_indices.len(), 4);
    for chunk in estimate.first_path_source_frame_indices.chunks_exact(2) {
        assert!(chunk == [10, 11] || chunk == [20, 21], "{chunk:?}");
    }
    assert_eq!(estimate.first_path_block_ids.len(), 2);
}

#[test]
fn same_artifact_state_and_seed_are_bit_reproducible() {
    let first = simulate_joint_paths(&artifact(), &state(0.8), config(), 42).unwrap();
    let second = simulate_joint_paths(&artifact(), &state(0.8), config(), 42).unwrap();

    assert_eq!(first.up_paths, second.up_paths);
    assert_eq!(first.down_paths, second.down_paths);
    assert_eq!(first.tie_paths, second.tie_paths);
    assert_eq!(first.invalid_paths, second.invalid_paths);
    assert_eq!(first.raw_p_up, second.raw_p_up);
    assert_eq!(first.block_selection_counts, second.block_selection_counts);
    assert_eq!(
        first.first_path_source_frame_indices,
        second.first_path_source_frame_indices
    );
}

#[test]
fn shared_neighbor_cache_preserves_exact_seeded_result() {
    let artifact = artifact();
    let expected = simulate_joint_paths(&artifact, &state(0.8), config(), 142).unwrap();
    let mut cache = JointPathNeighborCacheV1::default();

    let first =
        simulate_joint_paths_with_cache(&artifact, &state(0.8), config(), 142, &mut cache).unwrap();
    let cached_transitions = cache.transition_count();
    let second =
        simulate_joint_paths_with_cache(&artifact, &state(0.8), config(), 142, &mut cache).unwrap();

    assert!(cached_transitions > 0);
    assert_eq!(cache.transition_count(), cached_transitions);
    assert_eq!(first.raw_p_up, expected.raw_p_up);
    assert_eq!(
        first.block_selection_counts,
        expected.block_selection_counts
    );
    assert_eq!(second.raw_p_up, expected.raw_p_up);
    assert_eq!(
        second.block_selection_counts,
        expected.block_selection_counts
    );
}

#[test]
fn future_blocks_past_training_cutoff_are_rejected_before_sampling() {
    let mut artifact = artifact();
    artifact.blocks[0].steps[0].source_end_ts_ms = artifact.training_cutoff_ms + 5_000;

    let error = simulate_joint_paths(&artifact, &state(1.0), config(), 43).unwrap_err();

    assert!(error.to_string().contains("training cutoff"));
}

#[test]
fn insufficient_effective_neighbors_returns_not_ready_without_probability() {
    let mut artifact = artifact();
    artifact.min_effective_neighbors = 1.5;

    let estimate = simulate_joint_paths(&artifact, &state(1.0), config(), 44).unwrap();

    assert_eq!(
        estimate.readiness,
        JointPathReadinessV1::InsufficientEffectiveNeighbors
    );
    assert_eq!(estimate.raw_p_up, None);
    assert_eq!(estimate.raw_p_down, None);
    assert_eq!(estimate.valid_paths, 0);
}

#[test]
fn aligned_historical_regimes_move_terminal_probability_without_drift_term() {
    let buy = simulate_joint_paths(&artifact(), &state(1.0), config(), 45).unwrap();
    let sell = simulate_joint_paths(&artifact(), &state(-1.0), config(), 45).unwrap();

    assert!(buy.raw_p_up.unwrap() > 0.95, "{buy:?}");
    assert!(sell.raw_p_up.unwrap() < 0.05, "{sell:?}");
    assert!(buy.block_selection_counts["up-regime"] > buy.block_selection_counts["down-regime"]);
    assert!(sell.block_selection_counts["down-regime"] > sell.block_selection_counts["up-regime"]);
}
