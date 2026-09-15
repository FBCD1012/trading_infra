use std::{
    fs,
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
    time::SystemTime,
};

static TEST_DIR_SEQUENCE: AtomicU64 = AtomicU64::new(0);

use trading_core::path_structure_raw_v2::{
    PATH_STRUCTURE_RAW_COLLECTOR_PROTOCOL_V3, PATH_STRUCTURE_RAW_SCHEMA_V2,
    PathStructureRawLabelPolicyV2, PathStructureRawObservationV2,
    PathStructureRawTrajectoryPointV2,
};
use trading_research::ten_minute_path_structure_raw_v2::{
    PathStructureRawRecorderConfigV2, PathStructureRawRecorderV2,
};

#[test]
fn freezes_only_at_t0_records_points_and_settles_once() {
    let root = TestDir::new();
    let mut recorder = PathStructureRawRecorderV2::open(config(root.path())).unwrap();
    assert!(
        recorder
            .record_observation(observation(), 1_200_500)
            .unwrap()
    );
    assert!(
        !recorder
            .record_observation(observation(), 1_200_600)
            .unwrap()
    );
    assert!(recorder.record_trajectory(point(1_201_000, 2.0)).unwrap());
    assert!(!recorder.record_trajectory(point(1_201_000, 3.0)).unwrap());
    assert_eq!(recorder.settle_due(1_799_999).unwrap(), 0);
    assert_eq!(recorder.settle_due(1_800_000).unwrap(), 0);
    assert!(recorder.recovery_state(&observation().event_id).is_some());
    assert!(recorder.record_trajectory(point(1_800_000, 4.0)).unwrap());
    assert_eq!(recorder.settle_due(1_801_000).unwrap(), 1);
    assert_eq!(recorder.state().settlements.len(), 1);

    drop(recorder);
    let mut recovered = PathStructureRawRecorderV2::open(config(root.path())).unwrap();
    assert_eq!(recovered.state().observations.len(), 1);
    assert_eq!(recovered.state().settlements.len(), 1);
    assert_eq!(recovered.settle_due(1_801_000).unwrap(), 0);
    assert_eq!(
        fs::read_to_string(root.path().join("path_structure_raw_settlements_v2.csv"))
            .unwrap()
            .lines()
            .count(),
        2
    );
}

#[test]
fn recovery_deadline_persists_error_and_then_fails_closed() {
    let root = TestDir::new();
    let mut recorder = PathStructureRawRecorderV2::open(config(root.path())).unwrap();
    recorder
        .record_observation(observation(), 1_200_000)
        .unwrap();
    recorder.record_trajectory(point(1_799_000, 2.0)).unwrap();
    recorder
        .mark_active_recovery(1_800_000, "binance_rate_limit_cooldown")
        .unwrap();

    assert_eq!(recorder.settle_due(1_829_999).unwrap(), 0);
    let recovery = recorder.recovery_state(&observation().event_id).unwrap();
    assert_eq!(recovery.last_missing_second_ms, 1_800_000);
    assert_eq!(recovery.recovery_deadline_ms, 1_830_000);
    drop(recorder);

    let mut recorder = PathStructureRawRecorderV2::open(config(root.path())).unwrap();
    assert_eq!(recorder.settle_due(1_830_000).unwrap(), 1);
    let settlement = recorder.state().settlements.last().unwrap();
    assert!(!settlement.trainable);
    assert_eq!(
        settlement.unavailable_reason.as_deref(),
        Some("raw_trajectory_recovery_deadline_expired:binance_rate_limit_cooldown")
    );
}

#[test]
fn recovery_deadline_preserves_observed_trajectory_quality() {
    let root = TestDir::new();
    let mut recorder = PathStructureRawRecorderV2::open(config(root.path())).unwrap();
    recorder
        .record_observation(observation(), 1_200_000)
        .unwrap();
    for second_ms in (1_200_000..1_799_000).step_by(1_000) {
        recorder.record_trajectory(point(second_ms, 2.0)).unwrap();
    }
    recorder
        .mark_active_recovery(1_800_000, "trajectory_incomplete")
        .unwrap();

    assert_eq!(recorder.settle_due(1_830_000).unwrap(), 1);
    let settlement = recorder.state().settlements.last().unwrap();
    assert!(!settlement.trainable);
    assert_eq!(settlement.trajectory_coverage_ratio, 599.0 / 600.0);
    assert_eq!(settlement.maximum_gap_ms, 1_000);
    assert_eq!(
        settlement.unavailable_reason.as_deref(),
        Some("raw_trajectory_recovery_deadline_expired:trajectory_incomplete")
    );
}

fn config(path: &std::path::Path) -> PathStructureRawRecorderConfigV2 {
    PathStructureRawRecorderConfigV2 {
        output_dir: path.to_path_buf(),
        created_at_ms: 1_100_000,
        config_hash: "sha256:test".into(),
        label_policy: PathStructureRawLabelPolicyV2 {
            minimum_coverage_ratio: 0.0,
            maximum_gap_ms: 600_000,
            ..PathStructureRawLabelPolicyV2::default()
        },
    }
}

fn observation() -> PathStructureRawObservationV2 {
    PathStructureRawObservationV2 {
        schema_version: PATH_STRUCTURE_RAW_SCHEMA_V2.into(),
        event_id: "path-raw-v2:BTCUSDT:1200000".into(),
        symbol: "BTCUSDT".into(),
        window_start_ms: 1_200_000,
        target_settlement_ms: 1_800_000,
        observation_time_ms: 1_200_000,
        strike_price: 100.0,
        source_as_of_ms: 1_200_000,
        source_age_ms: 0,
        source_sequence_continuous: true,
        config_hash: "sha256:test".into(),
        collector_protocol: PATH_STRUCTURE_RAW_COLLECTOR_PROTOCOL_V3.into(),
        collector_build_sha: "a".repeat(64),
        actionable: false,
    }
}

fn point(second_ms: i64, distance: f64) -> PathStructureRawTrajectoryPointV2 {
    PathStructureRawTrajectoryPointV2 {
        schema_version: PATH_STRUCTURE_RAW_SCHEMA_V2.into(),
        event_id: "path-raw-v2:BTCUSDT:1200000".into(),
        window_start_ms: 1_200_000,
        target_settlement_ms: 1_800_000,
        second_ms,
        as_of_ms: second_ms,
        reference_price: 100.0,
        signed_distance_to_strike_bps: distance,
        aggressive_buy_notional: 1.0,
        aggressive_sell_notional: 1.0,
        trade_count: 1,
        max_trade_notional: 1.0,
        source_age_ms: 0,
        sequence_continuous: true,
        valid: true,
        collector_protocol: PATH_STRUCTURE_RAW_COLLECTOR_PROTOCOL_V3.into(),
        collector_build_sha: "a".repeat(64),
        actionable: false,
    }
}

struct TestDir(PathBuf);
impl TestDir {
    fn new() -> Self {
        let id = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let sequence = TEST_DIR_SEQUENCE.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "path-structure-raw-v2-{}-{id}-{sequence}",
            std::process::id()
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
