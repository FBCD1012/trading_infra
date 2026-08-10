use std::collections::HashSet;

use trading_system::{
    crowd_entry::joint_path::{JOINT_FRAME_SCHEMA_VERSION, JointMarketFrameV1},
    research::crowd_entry_joint_path::{
        dataset::{JointFrameOutcomeV1, JointFrameSampleV1, JointFrameTargetV1},
        walk_forward::{PurgedWalkForwardConfigV1, build_purged_walk_forward},
    },
};

fn sample(index: usize, signal_ts_ms: i64) -> JointFrameSampleV1 {
    JointFrameSampleV1 {
        run_id: "run-1".to_owned(),
        observation_id: format!("observation-{index}"),
        event_cluster_id: format!("cluster-{index}"),
        frame: JointMarketFrameV1 {
            schema_version: JOINT_FRAME_SCHEMA_VERSION.to_owned(),
            sequence_id: "run-1:sequence:0".to_owned(),
            frame_index: index as u64,
            end_ts_ms: signal_ts_ms,
            mid_price: 100.0 + index as f64,
            log_return_5s: 0.0001,
            return_10s: 0.0002,
            return_30s: 0.0003,
            return_60s: 0.0004,
            aggressive_buy_qty: None,
            aggressive_sell_qty: None,
            trade_qty: None,
            cvd_60s: index as f64,
            flow_imbalance: None,
            flow_state: "AbsorbedFlow".to_owned(),
            flow_decay_score: 0.2,
            cvd_trend: "Up".to_owned(),
            bid_depth_near: None,
            ask_depth_near: None,
            depth_pressure: 0.0,
            spread_bps: None,
            order_book_age_ms: 50,
            realized_volatility: 0.001,
            jump_score: 0.1,
            data_quality: 1.0,
            depth_behavior: None,
            open_interest: None,
            open_interest_change: None,
            liquidation_buy_qty: None,
            liquidation_sell_qty: None,
        },
        target: JointFrameTargetV1 {
            target_ts_ms: signal_ts_ms + 600_000,
            future_price: 101.0 + index as f64,
            raw_markout_bps: 10.0,
            outcome: JointFrameOutcomeV1::Up,
        },
    }
}

fn fixture_samples() -> Vec<JointFrameSampleV1> {
    let base_ts_ms = 1_800_000_000_000_i64;
    (0..15)
        .map(|index| sample(index, base_ts_ms + index as i64 * 1_800_000))
        .collect()
}

fn config() -> PurgedWalkForwardConfigV1 {
    PurgedWalkForwardConfigV1 {
        fold_count: 4,
        purge_ms: 600_000,
        max_block_ms: 60_000,
        min_training_samples: 2,
        min_validation_samples: 2,
    }
}

#[test]
fn validation_targets_are_embargoed_from_training() {
    let samples = fixture_samples();
    let config = config();

    let folds = build_purged_walk_forward(&samples, config).unwrap();

    assert_eq!(folds.len(), 4);
    for fold in folds {
        for &training_index in &fold.training_indices {
            for &validation_index in &fold.validation_indices {
                assert!(
                    samples[training_index].target.target_ts_ms
                        + config.purge_ms
                        + config.max_block_ms
                        <= samples[validation_index].frame.end_ts_ms
                );
            }
        }
    }
}

#[test]
fn event_cluster_never_crosses_one_fold_boundary() {
    let mut samples = fixture_samples();
    let duplicate = sample(100, samples[4].frame.end_ts_ms + 5_000);
    samples.push(JointFrameSampleV1 {
        event_cluster_id: samples[4].event_cluster_id.clone(),
        ..duplicate
    });

    let folds = build_purged_walk_forward(&samples, config()).unwrap();

    for fold in folds {
        let training_clusters = fold
            .training_indices
            .iter()
            .map(|&index| samples[index].event_cluster_id.as_str())
            .collect::<HashSet<_>>();
        let validation_clusters = fold
            .validation_indices
            .iter()
            .map(|&index| samples[index].event_cluster_id.as_str())
            .collect::<HashSet<_>>();
        assert!(training_clusters.is_disjoint(&validation_clusters));
    }
}

#[test]
fn folds_are_time_ordered_and_repeatable() {
    let mut samples = fixture_samples();
    samples.reverse();

    let first = build_purged_walk_forward(&samples, config()).unwrap();
    let second = build_purged_walk_forward(&samples, config()).unwrap();

    assert_eq!(first, second);
    for fold in first {
        assert!(fold.training_target_cutoff_ms < fold.validation_signal_start_ms);
        assert!(fold.validation_signal_start_ms <= fold.validation_signal_end_ms);
    }
}

#[test]
fn insufficient_event_clusters_fail_closed() {
    let samples = fixture_samples().into_iter().take(4).collect::<Vec<_>>();

    let error = build_purged_walk_forward(&samples, config()).unwrap_err();

    assert!(error.to_string().contains("event clusters"));
}
