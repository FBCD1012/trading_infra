use chrono::{TimeZone, Utc};
use trading_core::liquidity_domain::LiquiditySide;
use trading_core::liquidity_wall_v2::*;
use trading_runtime::liquidity_display::{format_wall_v2_event, format_wall_v2_frame};
use trading_runtime::liquidity_signals::confirmed_wall_observations;
use trading_runtime::liquidity_wall_v2::engine::WallEngineSnapshotV2;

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

fn snapshot() -> LiquidityApiSnapshotV2 {
    let at = sample_wall().observed_at;
    let mut snapshot = WallEngineSnapshotV2::default().to_api_snapshot(
        "BTCUSDT",
        "test-run",
        "sha256:test",
        false,
        at.timestamp_millis(),
    );
    snapshot.warmed_up = true;
    snapshot.depth_sequence_continuous = true;
    snapshot.depth_age_ms = Some(40);
    snapshot.book_ticker_age_ms = Some(50);
    snapshot.agg_trade_age_ms = Some(60);
    snapshot.walls = vec![sample_wall()];
    snapshot
}

fn vacuum_region(index: usize) -> LiquidityVacuumRegionV1 {
    LiquidityVacuumRegionV1 {
        side: LiquiditySide::Above,
        observed_at: Utc.timestamp_millis_opt(1_787_700_000_000).unwrap(),
        inner_level_index: index,
        outer_level_index: index + 1,
        inner_price: 65_000.0 + index as f64,
        outer_price: 65_001.0 + index as f64,
        inner_bps: index as f64,
        outer_bps: index as f64 + 1.0,
        abnormal_gap_count: 1,
        maximum_gap_bps: 1.0,
        cumulative_gap_bps: 1.0,
        density_before_levels_per_bps: 1.0,
        density_after_levels_per_bps: 0.2,
        local_median_gap_bps: 0.1,
        local_gap_threshold_bps: 0.3,
        config_hash: "sha256:test".into(),
    }
}

#[test]
fn engine_snapshot_exposes_vacuum_regions_through_v2_api() {
    let at = Utc.timestamp_millis_opt(1_787_700_000_000).unwrap();
    let region = vacuum_region(7);
    let engine = WallEngineSnapshotV2 {
        topology_observed_at_ms: Some(at.timestamp_millis()),
        vacuum_regions: vec![region.clone()],
        ..WallEngineSnapshotV2::default()
    };

    let api = engine.to_api_snapshot(
        "BTCUSDT",
        "test-run",
        "sha256:test",
        false,
        at.timestamp_millis(),
    );

    assert_eq!(api.vacuum_regions, vec![region]);
}

#[test]
fn display_size_does_not_scale_with_full_vacuum_topology() {
    let mut value = snapshot();
    let baseline = format_wall_v2_frame(&value).len();
    value.vacuum_regions = (0..1_000).map(vacuum_region).collect();

    let rendered = format_wall_v2_frame(&value);

    assert!(rendered.len() <= baseline + 100);
    assert!(!rendered.contains("65001.00"));
}

#[test]
fn renders_evidence_quantities_and_real_topology_without_scores() {
    let mut snapshot = snapshot();
    snapshot.bid_segments.push(EmpiricalLiquiditySegmentV1 {
        side: LiquiditySide::Below,
        inner_bps: 0.21,
        outer_bps: 3.73,
        inner_price: 65000.0,
        outer_price: 64977.0,
        level_count: 21,
        quantity: 24.0,
        notional_usdt: 1560000.0,
        side_notional_share: 0.15,
        cumulative_notional_share: 0.15,
        boundary_reasons: vec![LiquiditySegmentBoundaryReasonV1::LiquidityGap],
        boundary_target_shares: vec![0.15],
        boundary_gap_bps: Some(0.9),
    });
    let text = format_wall_v2_frame(&snapshot);
    for expected in [
        "流动性墙 V2",
        "吸收流动性",
        "成交=1.0000",
        "估计撤单=1.0000",
        "补回=0.8000",
        "0.210–3.730bps",
        "待归因=0",
        "NO TRADE",
    ] {
        assert!(text.contains(expected), "missing {expected}: {text}");
    }
    for retired in ["spoof_score", "absorption_score", "HIGH详细快照", "评分"] {
        assert!(!text.contains(retired));
    }
}

#[test]
fn confirmation_follows_current_evidence_and_never_pins_stale_walls() {
    let mut snapshot = snapshot();
    assert_eq!(confirmed_wall_observations(&snapshot).len(), 1);
    snapshot.walls[0].attribution_pending = true;
    assert!(confirmed_wall_observations(&snapshot).is_empty());
    snapshot.walls[0].attribution_pending = false;
    snapshot.walls[0].sources_fresh = false;
    assert!(confirmed_wall_observations(&snapshot).is_empty());
    snapshot.walls[0].sources_fresh = true;
    snapshot.warmed_up = false;
    assert!(confirmed_wall_observations(&snapshot).is_empty());
    snapshot.warmed_up = true;
    snapshot.depth_sequence_continuous = false;
    assert!(confirmed_wall_observations(&snapshot).is_empty());
    snapshot.depth_sequence_continuous = true;
    snapshot.walls[0].state = WallLifecycleStateV2::Consumed;
    assert!(confirmed_wall_observations(&snapshot).is_empty());
}

#[test]
fn strict_spoof_veto_is_same_side_only_and_pending_evidence_is_neutral() {
    let mut snapshot = snapshot();
    let mut spoof = sample_wall();
    spoof.wall_id = "spoof".into();
    spoof.interpretation = WallInterpretationV2::SuspectedSpoof;
    snapshot.walls.push(spoof);
    assert!(confirmed_wall_observations(&snapshot).is_empty());
    snapshot.walls[1].side = LiquiditySide::Above;
    assert_eq!(confirmed_wall_observations(&snapshot).len(), 1);
    snapshot.walls[1].side = LiquiditySide::Below;
    snapshot.walls[1].attribution_pending = true;
    assert_eq!(confirmed_wall_observations(&snapshot).len(), 1);
}

#[test]
fn unavailable_and_disk_pause_are_explicit_not_empty_success() {
    let mut snapshot = snapshot();
    snapshot.warmed_up = false;
    snapshot.depth_sequence_continuous = false;
    snapshot.persistence_paused_low_disk = true;
    snapshot.persistence_last_error = Some("disk_full".into());
    let text = format_wall_v2_frame(&snapshot);
    for expected in ["Unavailable", "当前确认墙=0", "低空间暂停", "disk_full"] {
        assert!(text.contains(expected), "{text}");
    }
}

#[test]
fn event_output_is_a_projection_of_recorded_transition() {
    let wall = sample_wall();
    let event = LiquidityApiEventV2 {
        schema_version: "liquidity_api_event.v2".into(),
        generated_at: wall.observed_at,
        symbol: "BTCUSDT".into(),
        event: WallLifecycleEventV2 {
            event_id: "evt-1".into(),
            observed_at: wall.observed_at,
            wall_id: wall.wall_id.clone(),
            previous_state: Some(WallLifecycleStateV2::Standing),
            current_state: wall.state,
            previous_interpretation: Some(WallInterpretationV2::Unclassified),
            current_interpretation: wall.interpretation,
            evidence: wall.evidence.clone(),
            observation: wall,
        },
    };
    let text = format_wall_v2_event(&event);
    assert!(text.contains("驻留→成交中"));
    assert!(text.contains("evt-1"));
    assert!(text.contains("成交=1.0000"));
}
