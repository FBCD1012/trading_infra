use chrono::{TimeZone, Utc};
use trading_core::{
    liquidity_domain::LiquiditySide,
    liquidity_wall_v2::{
        EmpiricalLiquiditySegmentV1, LiquidityApiSnapshotV2, LiquiditySegmentBoundaryReasonV1,
        LiquidityVacuumRegionV1,
    },
};
use trading_research::{
    ten_minute_joint_shadow::{
        InputReasonV1, InputStatusV1, JointEvaluationV1, JointInterpretationV1, JointWindowInputV1,
        PathGeometryV1, PricingPhaseInputV1, PricingRelationV1, StrikeSurvivalV1,
    },
    ten_minute_joint_wall::{
        JointWallAlignedCollectorV1, WALL_PHASE_MAX_AGE_MS, WallPhaseCaptureStatusV1,
        align_joint_event_with_wall_snapshots,
    },
    ten_minute_m2::M2Phase,
};

#[test]
fn phase_capture_uses_latest_snapshot_not_after_pricing_observation() {
    let evaluation = complete_evaluation(120_900, 180_800);
    let snapshots = vec![
        snapshot(119_000, true, true),
        snapshot(120_500, true, true),
        snapshot(121_000, true, true),
        snapshot(180_500, true, true),
        snapshot(181_000, true, true),
    ];

    let aligned = align_joint_event_with_wall_snapshots(&evaluation, &snapshots).unwrap();

    assert_eq!(aligned.m2.status, WallPhaseCaptureStatusV1::Captured);
    assert_eq!(aligned.m2.wall_observation_time_ms, Some(120_500));
    assert_eq!(aligned.m3.status, WallPhaseCaptureStatusV1::Captured);
    assert_eq!(aligned.m3.wall_observation_time_ms, Some(180_500));
    assert!(aligned.m2.snapshot.unwrap().generated_at.timestamp_millis() <= 120_900);
    assert!(aligned.m3.snapshot.unwrap().generated_at.timestamp_millis() <= 180_800);
}

#[test]
fn collector_persists_tape_and_recovers_without_replacing_phase_capture() {
    let root = temp_root("recover");
    let mut collector = JointWallAlignedCollectorV1::open(&root).unwrap();
    collector
        .record_snapshot(snapshot(120_500, true, true))
        .unwrap();
    collector
        .record_snapshot(snapshot(180_500, true, true))
        .unwrap();
    let evaluation = complete_evaluation(120_900, 180_800);
    collector.upsert_evaluation(&evaluation, None).unwrap();

    let original = collector.state().events[0].clone();
    drop(collector);

    let mut recovered = JointWallAlignedCollectorV1::open(&root).unwrap();
    recovered
        .record_snapshot(snapshot(120_800, true, true))
        .unwrap();
    recovered.upsert_evaluation(&evaluation, None).unwrap();

    assert_eq!(recovered.state().events[0], original);
    assert!(root.join("joint_wall_snapshot_tape_v2.csv").is_file());
    assert!(root.join("joint_wall_aligned_state_v1.json").is_file());
    std::fs::remove_dir_all(root).ok();
}

#[test]
fn snapshot_only_ingestion_does_not_rewrite_durable_aligned_state() {
    let root = temp_root("snapshot-hot-path");
    let mut collector = JointWallAlignedCollectorV1::open(&root).unwrap();

    collector
        .record_snapshot(snapshot(120_500, true, true))
        .unwrap();

    assert!(root.join("joint_wall_snapshot_tape_v2.csv").is_file());
    assert!(!root.join("joint_wall_aligned_state_v1.json").exists());
    std::fs::remove_dir_all(root).ok();
}

#[test]
fn compact_snapshot_tape_does_not_embed_topology_segments() {
    let root = temp_root("compact-tape");
    let mut collector = JointWallAlignedCollectorV1::open(&root).unwrap();
    let mut value = snapshot(120_500, true, true);
    value.bid_segments = (0..1_000).map(segment).collect();
    value.vacuum_regions = (0..1_000).map(vacuum_region).collect();

    collector.record_snapshot(value).unwrap();

    let tape = std::fs::read_to_string(root.join("joint_wall_snapshot_tape_v2.csv")).unwrap();
    let row = tape.lines().nth(1).unwrap();
    assert!(row.len() < 2_000, "compact row was {} bytes", row.len());
    assert!(!row.contains("inner_price"));
    assert!(row.contains("vacuum_region_count"));
    std::fs::remove_dir_all(root).ok();
}

#[test]
fn collector_recovers_legacy_recent_snapshots_without_reserializing_them() {
    let root = temp_root("legacy-state");
    std::fs::create_dir_all(&root).unwrap();
    let legacy = serde_json::json!({
        "schema_version": "ten_minute_joint_wall_aligned.v1",
        "updated_at_ms": 180_500,
        "recent_snapshots": [
            snapshot(120_500, true, true),
            snapshot(180_500, true, true)
        ],
        "events": [],
        "actionable": false
    });
    std::fs::write(
        root.join("joint_wall_aligned_state_v1.json"),
        serde_json::to_vec_pretty(&legacy).unwrap(),
    )
    .unwrap();

    let mut collector = JointWallAlignedCollectorV1::open(&root).unwrap();
    let evaluation = complete_evaluation(120_900, 180_800);
    assert!(collector.can_align_evaluation(&evaluation));
    collector.upsert_evaluation(&evaluation, None).unwrap();

    let migrated = std::fs::read_to_string(root.join("joint_wall_aligned_state_v1.json")).unwrap();
    assert!(!migrated.contains("recent_snapshots"));
    assert_eq!(collector.state().events.len(), 1);
    std::fs::remove_dir_all(root).ok();
}

#[test]
fn settlement_is_attached_without_changing_captured_wall_facts() {
    let root = temp_root("settlement");
    let mut collector = JointWallAlignedCollectorV1::open(&root).unwrap();
    collector
        .record_snapshot(snapshot(120_500, true, true))
        .unwrap();
    collector
        .record_snapshot(snapshot(180_500, true, true))
        .unwrap();
    let evaluation = complete_evaluation(120_900, 180_800);
    collector.upsert_evaluation(&evaluation, None).unwrap();
    let m2 = collector.state().events[0].m2.clone();
    let settlement = trading_research::ten_minute_joint_shadow::JointSettlementV1 {
        target_settlement_ms: 600_000,
        settlement_time_ms: 600_100,
        outcome: trading_research::ten_minute_m2::M2LiveOutcome::Up,
        m2_max_up_bps: 2.0,
        m2_max_down_bps: 1.0,
        m3_max_up_bps: 2.0,
        m3_max_down_bps: 1.0,
        actionable: false,
    };
    collector
        .upsert_evaluation(&evaluation, Some(&settlement))
        .unwrap();

    assert_eq!(collector.state().events[0].m2, m2);
    assert_eq!(collector.state().events[0].settlement, Some(settlement));
    assert_eq!(
        std::fs::read_to_string(root.join("joint_wall_aligned_events_v1.csv"))
            .unwrap()
            .lines()
            .count(),
        2
    );
    std::fs::remove_dir_all(root).ok();
}

fn temp_root(label: &str) -> std::path::PathBuf {
    std::env::temp_dir().join(format!(
        "joint-wall-{label}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ))
}

#[test]
fn missing_stale_or_unready_wall_snapshot_is_explicitly_unavailable() {
    let evaluation = complete_evaluation(120_900, 180_800);
    let stale = snapshot(120_900 - WALL_PHASE_MAX_AGE_MS - 1, true, true);
    let unready = snapshot(180_700, false, true);

    let aligned = align_joint_event_with_wall_snapshots(&evaluation, &[stale, unready]).unwrap();

    assert_eq!(aligned.m2.status, WallPhaseCaptureStatusV1::Unavailable);
    assert!(aligned.m2.snapshot.is_none());
    assert!(aligned.m2.reason.as_deref().unwrap().contains("stale"));
    assert_eq!(aligned.m3.status, WallPhaseCaptureStatusV1::Unavailable);
    assert!(aligned.m3.snapshot.is_some());
    assert!(aligned.m3.reason.as_deref().unwrap().contains("not_ready"));
}

fn complete_evaluation(m2_time_ms: i64, m3_time_ms: i64) -> JointEvaluationV1 {
    JointEvaluationV1 {
        input: JointWindowInputV1 {
            schema_version: "ten_minute_pricing_path_joint_shadow.v1".into(),
            window_start_ms: 0,
            target_settlement_ms: 600_000,
            m2: Some(PricingPhaseInputV1 {
                phase: M2Phase::M2,
                model_version: "m2".into(),
                observation_time_ms: m2_time_ms,
                target_settlement_ms: 600_000,
                up_probability: 0.6,
                signed_distance_to_strike_bps: 1.0,
                actionable: false,
            }),
            m3: Some(PricingPhaseInputV1 {
                phase: M2Phase::M3,
                model_version: "m3".into(),
                observation_time_ms: m3_time_ms,
                target_settlement_ms: 600_000,
                up_probability: 0.7,
                signed_distance_to_strike_bps: 2.0,
                actionable: false,
            }),
            path_m2: None,
            path_m3: None,
            actionable: false,
        },
        status: InputStatusV1::Complete,
        reasons: Vec::<InputReasonV1>::new(),
        pricing_relation: PricingRelationV1::StrengtheningUp,
        m2_survival: StrikeSurvivalV1::DirectionUncertain,
        m3_survival: StrikeSurvivalV1::DirectionUncertain,
        path_geometry: PathGeometryV1::PhaseOnly,
        interpretation: JointInterpretationV1::InsufficientEvidence,
        adjusted_up_probability: None,
        actionable: false,
    }
}

fn snapshot(generated_at_ms: i64, warmed_up: bool, continuous: bool) -> LiquidityApiSnapshotV2 {
    LiquidityApiSnapshotV2 {
        trade_input: None,
        aggregate_depth: None,
        adaptive_depth: None,
        near_book: None,
        schema_version: "liquidity_api_snapshot.v2".into(),
        generated_at: Utc.timestamp_millis_opt(generated_at_ms).single().unwrap(),
        symbol: "BTCUSDT".into(),
        run_id: "wall-run".into(),
        config_hash: "wall-config".into(),
        warmed_up,
        trustworthy_bid_coverage_bps: 50.0,
        trustworthy_ask_coverage_bps: 50.0,
        topology_observed_at: Some(Utc.timestamp_millis_opt(generated_at_ms).single().unwrap()),
        depth_sequence_continuous: continuous,
        depth_age_ms: Some(10),
        book_ticker_age_ms: Some(10),
        agg_trade_age_ms: Some(10),
        pending_attributions: 0,
        persistence_paused_low_disk: false,
        persistence_worker_running: true,
        persistence_topology_rows_rejected: 0,
        persistence_available_bytes: Some(100),
        persistence_last_error: None,
        persistence_topology_logical_bytes: 0,
        persistence_topology_compressed_bytes: 0,
        persistence_topology_compression_ratio: None,
        persistence_topology_projected_bytes_per_day: None,
        bid_segments: Vec::new(),
        ask_segments: Vec::new(),
        vacuum_regions: Vec::new(),
        walls: Vec::new(),
    }
}

fn segment(index: usize) -> EmpiricalLiquiditySegmentV1 {
    EmpiricalLiquiditySegmentV1 {
        side: LiquiditySide::Below,
        inner_bps: index as f64,
        outer_bps: index as f64 + 1.0,
        inner_price: 100_000.0 - index as f64,
        outer_price: 99_999.0 - index as f64,
        level_count: 1,
        quantity: 1.0,
        notional_usdt: 100_000.0,
        side_notional_share: 0.001,
        cumulative_notional_share: (index + 1) as f64 / 1_000.0,
        boundary_reasons: vec![LiquiditySegmentBoundaryReasonV1::CumulativeNotionalShare],
        boundary_target_shares: vec![(index + 1) as f64 / 1_000.0],
        boundary_gap_bps: None,
    }
}

fn vacuum_region(index: usize) -> LiquidityVacuumRegionV1 {
    LiquidityVacuumRegionV1 {
        side: LiquiditySide::Above,
        observed_at: Utc.timestamp_millis_opt(120_500).single().unwrap(),
        inner_level_index: index,
        outer_level_index: index + 1,
        inner_price: 100_000.0 + index as f64,
        outer_price: 100_001.0 + index as f64,
        inner_bps: index as f64,
        outer_bps: index as f64 + 1.0,
        abnormal_gap_count: 1,
        maximum_gap_bps: 1.0,
        cumulative_gap_bps: 1.0,
        density_before_levels_per_bps: 1.0,
        density_after_levels_per_bps: 0.2,
        local_median_gap_bps: 0.1,
        local_gap_threshold_bps: 0.3,
        config_hash: "wall-config".into(),
    }
}
