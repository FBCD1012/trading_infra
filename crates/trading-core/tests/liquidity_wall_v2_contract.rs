use chrono::{TimeZone, Utc};
use trading_core::liquidity_domain::LiquiditySide;
use trading_core::liquidity_wall_v2::{
    EmpiricalLiquiditySegmentV1, LiquidityApiEventV2, LiquidityApiSnapshotV2,
    LiquiditySegmentBoundaryReasonV1, LiquidityVacuumRegionV1, WallEvidenceReasonV2,
    WallInterpretationV2, WallLifecycleEventV2, WallLifecycleStateV2, WallObservationV2,
};

fn sample_vacuum(at: chrono::DateTime<Utc>) -> LiquidityVacuumRegionV1 {
    LiquidityVacuumRegionV1 {
        side: LiquiditySide::Above,
        observed_at: at,
        inner_level_index: 20,
        outer_level_index: 28,
        inner_price: 65_100.0,
        outer_price: 65_180.0,
        inner_bps: 15.0,
        outer_bps: 27.0,
        abnormal_gap_count: 3,
        maximum_gap_bps: 5.0,
        cumulative_gap_bps: 12.0,
        density_before_levels_per_bps: 4.0,
        density_after_levels_per_bps: 0.5,
        local_median_gap_bps: 0.2,
        local_gap_threshold_bps: 0.8,
        config_hash: "sha256:test".into(),
    }
}

fn sample_wall() -> WallObservationV2 {
    WallObservationV2 {
        book_presence: None,
        wall_id: "bid:65000.0:7".into(),
        observed_at: Utc.timestamp_millis_opt(1_787_700_000_000).unwrap(),
        side: LiquiditySide::Below,
        inner_price: 64_999.9,
        outer_price: 65_000.1,
        current_quantity: 8.0,
        min_quantity: 7.0,
        max_quantity: 10.0,
        peak_quantity: 10.0,
        current_notional_usdt: 520_000.0,
        min_notional_usdt: 455_000.0,
        max_notional_usdt: 650_000.0,
        peak_notional_usdt: 650_000.0,
        side_notional_share: 0.08,
        segment_notional_share: 0.42,
        local_median_multiple: 5.3,
        side_notional_rank: 1,
        side_notional_percentile: 0.99,
        notional_before_wall: 250_000.0,
        notional_after_wall: 1_200_000.0,
        opposite_cumulative_notional_ratio: Some(1.8),
        initial_distance_bps: 9.0,
        current_distance_bps: 3.8,
        minimum_distance_bps: 3.8,
        added_quantity: 2.0,
        estimated_cancelled_quantity: 1.0,
        matched_trade_quantity: 1.0,
        refilled_quantity: 0.8,
        appeared_count: 1,
        disappeared_count: 0,
        reappeared_count: 0,
        moved_count: 0,
        consecutive_updates: 7,
        first_depth_update_id: 100,
        last_depth_update_id: 106,
        first_aggregate_trade_id: Some(500),
        last_aggregate_trade_id: Some(503),
        state: WallLifecycleStateV2::Executing,
        interpretation: WallInterpretationV2::AbsorbingLiquidity,
        evidence: vec![WallEvidenceReasonV2::MatchedExecutionAboveThreshold],
        attribution_pending: false,
        sources_fresh: true,
        depth_sequence_continuous: true,
        config_hash: "sha256:test".into(),
    }
}

#[test]
fn wall_v2_contract_round_trips_without_composite_scores() {
    let wall = sample_wall();
    let encoded = serde_json::to_value(&wall).unwrap();
    assert!(encoded.get("spoof_score").is_none());
    assert!(encoded.get("absorption_score").is_none());
    assert_eq!(
        serde_json::from_value::<WallObservationV2>(encoded).unwrap(),
        wall
    );
}

#[test]
fn topology_and_lifecycle_api_contracts_round_trip() {
    let at = Utc.timestamp_millis_opt(1_787_700_000_000).unwrap();
    let segment = EmpiricalLiquiditySegmentV1 {
        side: LiquiditySide::Below,
        inner_bps: 0.2,
        outer_bps: 3.7,
        inner_price: 65_001.0,
        outer_price: 64_978.0,
        level_count: 21,
        quantity: 24.0,
        notional_usdt: 1_560_000.0,
        side_notional_share: 0.15,
        cumulative_notional_share: 0.15,
        boundary_reasons: vec![
            LiquiditySegmentBoundaryReasonV1::CumulativeNotionalShare,
            LiquiditySegmentBoundaryReasonV1::LiquidityGap,
        ],
        boundary_target_shares: vec![0.05, 0.15],
        boundary_gap_bps: Some(0.8),
    };
    let event = WallLifecycleEventV2 {
        event_id: "wall-event-1".into(),
        observed_at: at,
        wall_id: "bid:65000.0:7".into(),
        previous_state: Some(WallLifecycleStateV2::Standing),
        current_state: WallLifecycleStateV2::Executing,
        previous_interpretation: Some(WallInterpretationV2::Unclassified),
        current_interpretation: WallInterpretationV2::AbsorbingLiquidity,
        evidence: vec![WallEvidenceReasonV2::MatchedExecutionAboveThreshold],
        observation: sample_wall(),
    };
    let snapshot = LiquidityApiSnapshotV2 {
        trade_input: None,
        aggregate_depth: None,
        adaptive_depth: None,
        near_book: None,
        schema_version: "liquidity_snapshot.v2".into(),
        generated_at: at,
        symbol: "BTCUSDT".into(),
        run_id: "run-1".into(),
        config_hash: "sha256:test".into(),
        warmed_up: true,
        trustworthy_bid_coverage_bps: 48.0,
        trustworthy_ask_coverage_bps: 47.0,
        topology_observed_at: Some(at),
        depth_sequence_continuous: true,
        depth_age_ms: Some(25),
        book_ticker_age_ms: Some(30),
        agg_trade_age_ms: Some(40),
        pending_attributions: 0,
        persistence_paused_low_disk: false,
        persistence_worker_running: true,
        persistence_topology_rows_rejected: 0,
        persistence_available_bytes: Some(20 * 1024 * 1024 * 1024),
        persistence_last_error: None,
        persistence_topology_logical_bytes: 0,
        persistence_topology_compressed_bytes: 0,
        persistence_topology_compression_ratio: None,
        persistence_topology_projected_bytes_per_day: None,
        bid_segments: vec![segment],
        ask_segments: vec![],
        vacuum_regions: vec![sample_vacuum(at)],
        walls: vec![sample_wall()],
    };
    let api_event = LiquidityApiEventV2 {
        schema_version: "liquidity_event.v2".into(),
        generated_at: at,
        symbol: "BTCUSDT".into(),
        event,
    };

    let snapshot_json = serde_json::to_string(&snapshot).unwrap();
    let event_json = serde_json::to_string(&api_event).unwrap();
    assert_eq!(
        serde_json::from_str::<LiquidityApiSnapshotV2>(&snapshot_json).unwrap(),
        snapshot
    );
    assert_eq!(
        serde_json::from_str::<LiquidityApiEventV2>(&event_json).unwrap(),
        api_event
    );
}

#[test]
fn vacuum_region_round_trips_and_legacy_snapshot_defaults_to_empty() {
    let at = Utc.timestamp_millis_opt(1_787_700_000_000).unwrap();
    let region = sample_vacuum(at);
    let encoded = serde_json::to_value(&region).unwrap();
    assert_eq!(
        serde_json::from_value::<LiquidityVacuumRegionV1>(encoded).unwrap(),
        region
    );

    let mut snapshot = serde_json::json!({
        "schema_version": "liquidity_api_snapshot.v2",
        "generated_at": at,
        "symbol": "BTCUSDT",
        "run_id": "legacy-run",
        "config_hash": "sha256:legacy",
        "warmed_up": true,
        "trustworthy_bid_coverage_bps": 50.0,
        "trustworthy_ask_coverage_bps": 50.0,
        "topology_observed_at": at,
        "depth_sequence_continuous": true,
        "pending_attributions": 0,
        "persistence_paused_low_disk": false,
        "bid_segments": [],
        "ask_segments": [],
        "walls": []
    });
    snapshot.as_object_mut().unwrap().remove("vacuum_regions");
    let decoded: LiquidityApiSnapshotV2 = serde_json::from_value(snapshot).unwrap();
    assert!(decoded.vacuum_regions.is_empty());
}

#[test]
fn unavailable_and_unresolved_are_explicit_protocol_states() {
    let states = [
        WallLifecycleStateV2::Unresolved,
        WallLifecycleStateV2::Unavailable,
    ];
    let interpretations = [
        WallInterpretationV2::Unresolved,
        WallInterpretationV2::Unavailable,
    ];

    assert_eq!(
        serde_json::to_string(&states).unwrap(),
        r#"["unresolved","unavailable"]"#
    );
    assert_eq!(
        serde_json::to_string(&interpretations).unwrap(),
        r#"["unresolved","unavailable"]"#
    );
}

#[test]
fn downstream_semantics_only_confirm_or_veto_from_complete_v2_evidence() {
    let mut wall = sample_wall();
    assert!(wall.confirms_liquidity_for_downstream());
    assert!(!wall.vetoes_liquidity_for_downstream());

    wall.interpretation = WallInterpretationV2::SuspectedSpoof;
    assert!(!wall.confirms_liquidity_for_downstream());
    assert!(wall.vetoes_liquidity_for_downstream());

    wall.attribution_pending = true;
    assert!(!wall.confirms_liquidity_for_downstream());
    assert!(!wall.vetoes_liquidity_for_downstream());

    wall.attribution_pending = false;
    wall.sources_fresh = false;
    assert!(!wall.confirms_liquidity_for_downstream());
    assert!(!wall.vetoes_liquidity_for_downstream());

    wall.sources_fresh = true;
    wall.depth_sequence_continuous = false;
    assert!(!wall.confirms_liquidity_for_downstream());
    assert!(!wall.vetoes_liquidity_for_downstream());
}

#[test]
fn snapshot_side_queries_keep_unresolved_and_unavailable_neutral() {
    let at = Utc.timestamp_millis_opt(1_787_700_000_000).unwrap();
    let mut confirmed = sample_wall();
    confirmed.side = LiquiditySide::Below;
    let mut spoof = sample_wall();
    spoof.wall_id = "ask:65100.0:8".into();
    spoof.side = LiquiditySide::Above;
    spoof.interpretation = WallInterpretationV2::SuspectedSpoof;
    let snapshot = LiquidityApiSnapshotV2 {
        trade_input: None,
        aggregate_depth: None,
        adaptive_depth: None,
        near_book: None,
        schema_version: "liquidity_api_snapshot.v2".into(),
        generated_at: at,
        symbol: "BTCUSDT".into(),
        run_id: "run-1".into(),
        config_hash: "sha256:test".into(),
        warmed_up: true,
        trustworthy_bid_coverage_bps: 48.0,
        trustworthy_ask_coverage_bps: 47.0,
        topology_observed_at: Some(at),
        depth_sequence_continuous: true,
        depth_age_ms: Some(25),
        book_ticker_age_ms: Some(30),
        agg_trade_age_ms: Some(40),
        pending_attributions: 0,
        persistence_paused_low_disk: false,
        persistence_worker_running: true,
        persistence_topology_rows_rejected: 0,
        persistence_available_bytes: None,
        persistence_last_error: None,
        persistence_topology_logical_bytes: 0,
        persistence_topology_compressed_bytes: 0,
        persistence_topology_compression_ratio: None,
        persistence_topology_projected_bytes_per_day: None,
        bid_segments: vec![],
        ask_segments: vec![],
        vacuum_regions: vec![],
        walls: vec![confirmed, spoof],
    };

    assert!(snapshot.has_confirmed_wall(LiquiditySide::Below));
    assert!(!snapshot.has_suspected_spoof(LiquiditySide::Below));
    assert!(snapshot.has_suspected_spoof(LiquiditySide::Above));

    let mut unavailable = snapshot;
    unavailable.warmed_up = false;
    assert!(!unavailable.has_confirmed_wall(LiquiditySide::Below));
    assert!(!unavailable.has_suspected_spoof(LiquiditySide::Above));
}
