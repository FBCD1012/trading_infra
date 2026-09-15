use std::{
    fs,
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
    time::SystemTime,
};

use trading_core::path_structure::{
    PATH_STRUCTURE_SCHEMA_V1, PathStructureLabelPolicyV1, PathStructureObservationV1,
    PathStructurePhaseV1, PathStructureTrajectoryPointV1,
};
use trading_research::ten_minute_path_structure::{
    PathStructureRecorderConfigV1, PathStructureRecorderV1,
};

#[test]
fn freezes_only_at_scheduled_phase_and_never_backfills_late() {
    let root = TestDir::new();
    let mut recorder = PathStructureRecorderV1::open(config(root.path())).unwrap();
    assert!(
        recorder
            .record_observation(observation(), 1_120_500)
            .unwrap()
    );
    assert!(
        !recorder
            .record_observation(observation(), 1_120_600)
            .unwrap()
    );

    let mut late = observation();
    late.event_id = "late:m2".into();
    assert!(!recorder.record_observation(late, 1_122_000).unwrap());
    assert_eq!(recorder.state().observations.len(), 1);
}

#[test]
fn records_one_point_per_second_settles_and_recovers_without_duplicates() {
    let root = TestDir::new();
    let cfg = config(root.path());
    let mut recorder = PathStructureRecorderV1::open(cfg.clone()).unwrap();
    recorder
        .record_observation(observation(), 1_120_000)
        .unwrap();
    assert!(recorder.record_trajectory(point(1_121_000, 3.0)).unwrap());
    assert!(!recorder.record_trajectory(point(1_121_000, 4.0)).unwrap());
    assert!(recorder.record_trajectory(point(1_122_000, 8.0)).unwrap());
    assert_eq!(recorder.settle_due(1_599_999).unwrap(), 0);
    assert_eq!(recorder.settle_due(1_600_000).unwrap(), 1);
    assert_eq!(recorder.state().settlements.len(), 1);

    drop(recorder);
    let mut restarted = PathStructureRecorderV1::open(cfg).unwrap();
    assert_eq!(restarted.state().observations.len(), 1);
    assert_eq!(restarted.state().settlements.len(), 1);
    assert_eq!(restarted.settle_due(1_601_000).unwrap(), 0);
    assert_eq!(
        fs::read_to_string(root.path().join("path_structure_settlements_v1.csv"))
            .unwrap()
            .lines()
            .count(),
        2
    );
}

#[test]
fn empty_trajectory_settles_as_unavailable_instead_of_stopping_the_collector() {
    let root = TestDir::new();
    let mut recorder = PathStructureRecorderV1::open(config(root.path())).unwrap();
    recorder
        .record_observation(observation(), 1_120_000)
        .unwrap();
    assert_eq!(recorder.settle_due(1_600_000).unwrap(), 1);
    let settlement = &recorder.state().settlements[0];
    assert!(!settlement.trainable);
    assert_eq!(
        settlement.unavailable_reason.as_deref(),
        Some("trajectory_is_empty")
    );
}

fn config(output_dir: &std::path::Path) -> PathStructureRecorderConfigV1 {
    PathStructureRecorderConfigV1 {
        output_dir: output_dir.to_path_buf(),
        created_at_ms: 1_100_000,
        config_hash: "sha256:test".into(),
        label_policy: PathStructureLabelPolicyV1 {
            minimum_coverage_ratio: 0.0,
            maximum_gap_ms: 10_000,
            ..PathStructureLabelPolicyV1::default()
        },
    }
}

fn observation() -> PathStructureObservationV1 {
    PathStructureObservationV1 {
        schema_version: PATH_STRUCTURE_SCHEMA_V1.into(),
        event_id: "event:m2".into(),
        phase: PathStructurePhaseV1::M2,
        window_start_ms: 1_000_000,
        target_settlement_ms: 1_600_000,
        observation_time_ms: 1_120_000,
        strike_price: 100.0,
        current_price: 100.02,
        signed_distance_to_strike_bps: 2.0,
        price_change_10s_bps: Some(1.0),
        price_change_30s_bps: Some(1.0),
        price_change_60s_bps: Some(1.0),
        price_change_120s_bps: Some(1.0),
        realized_volatility_bps: 8.0,
        jump_variation_bps: 1.0,
        aggressive_buy_notional: 10.0,
        aggressive_sell_notional: 9.0,
        aggressive_trade_imbalance: 1.0 / 19.0,
        trade_count: 3,
        trade_arrival_intensity: 0.1,
        consecutive_trade_direction: 1,
        largest_trade_signed_notional: 3.0,
        path_upper_bps: [4.0, 10.0, 20.0],
        path_lower_bps: [4.0, 10.0, 20.0],
        path_predicted_scale_bps: 8.0,
        volatility_regime: "medium".into(),
        m2_to_current_price_change_bps: None,
        m2_to_current_flow_change: None,
        m2_to_current_scale_change_bps: None,
        pricing_source_identity: "pricing".into(),
        path_source_identity: "path".into(),
        source_as_of_ms: 1_120_000,
        source_age_ms: 0,
        source_sequence_continuous: true,
        source_coverage_ratio: 1.0,
        withheld_features: vec!["liquidity_wall_v2".into()],
        config_hash: "sha256:test".into(),
        actionable: false,
    }
}

fn point(second_ms: i64, distance: f64) -> PathStructureTrajectoryPointV1 {
    PathStructureTrajectoryPointV1 {
        schema_version: PATH_STRUCTURE_SCHEMA_V1.into(),
        event_id: "event:m2".into(),
        phase: PathStructurePhaseV1::M2,
        window_start_ms: 1_000_000,
        target_settlement_ms: 1_600_000,
        second_ms,
        as_of_ms: second_ms - 100,
        reference_price: 100.0 * (1.0 + distance / 10_000.0),
        signed_distance_to_strike_bps: distance,
        aggressive_buy_notional: 1.0,
        aggressive_sell_notional: 1.0,
        trade_count: 1,
        max_trade_notional: 1.0,
        source_age_ms: 100,
        sequence_continuous: true,
        valid: true,
        actionable: false,
    }
}

struct TestDir(PathBuf);

impl TestDir {
    fn new() -> Self {
        static NEXT_DIRECTORY: AtomicU64 = AtomicU64::new(0);
        let id = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "path-structure-recorder-{}-{id}-{}",
            std::process::id(),
            NEXT_DIRECTORY.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    fn path(&self) -> &std::path::Path {
        &self.0
    }
}

impl Drop for TestDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
