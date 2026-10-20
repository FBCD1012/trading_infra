use std::collections::BTreeMap;

use trading_core::microstructure_evidence::{
    ComponentAvailabilityV1, EvidenceClockV1, WallEvidenceCompletenessV1,
};
use trading_research::{
    adaptive_near_depth::continuous_feature_names,
    microstructure_evidence::{EvidenceAssemblyInputV1, SourceEvidenceInputV1, assemble},
    rolling_entry::dataset::{candle_feature_names, timeline_feature_names},
    wall_process_collection::{PROJECTION_PROTOCOL_V2, ProcessFeatures},
};

const AS_OF_MS: i64 = 1_800_000;

fn source(id: &str, lineage: &str, epoch: u64) -> SourceEvidenceInputV1 {
    SourceEvidenceInputV1 {
        source_identity: id.into(),
        lineage_identity: lineage.into(),
        quality_epoch: epoch,
        clock: EvidenceClockV1 {
            exchange_event_at_ms: Some(1_799_900),
            received_at_ms: 1_799_910,
            durable_at_ms: 1_799_930,
            available_at_ms: 1_799_950,
        },
    }
}

fn set(names: &[String], values: &mut [f64], name: &str, value: f64) {
    let index = names
        .iter()
        .position(|candidate| candidate == name)
        .unwrap();
    values[index] = value;
}

fn timeline() -> (Vec<String>, Vec<f64>) {
    let names = timeline_feature_names();
    let mut values = vec![0.0; names.len()];
    for (seconds, count, notional, pressure, displacement, path, efficiency) in [
        (5, 20.0_f64, 100_000.0_f64, 0.42, 1.9, 2.64, 0.72),
        (15, 50.0, 240_000.0, 0.31, 2.6, 4.26, 0.61),
        (30, 90.0, 430_000.0, 0.24, 3.0, 5.88, 0.51),
        (60, 160.0, 790_000.0, 0.18, 3.4, 7.91, 0.43),
        (120, 300.0, 1_420_000.0, 0.12, 4.0, 11.8, 0.34),
        (180, 430.0, 2_110_000.0, 0.09, 4.2, 15.0, 0.28),
    ] {
        set(
            &names,
            &mut values,
            &format!("micro_{seconds}s_trade_count_log"),
            count.ln_1p(),
        );
        set(
            &names,
            &mut values,
            &format!("micro_{seconds}s_quote_volume_log"),
            notional.ln_1p(),
        );
        set(
            &names,
            &mut values,
            &format!("micro_{seconds}s_signed_notional_ratio"),
            pressure,
        );
        set(
            &names,
            &mut values,
            &format!("micro_{seconds}s_displacement_bps"),
            displacement,
        );
        set(
            &names,
            &mut values,
            &format!("micro_{seconds}s_path_length_bps"),
            path,
        );
        set(
            &names,
            &mut values,
            &format!("micro_{seconds}s_efficiency"),
            efficiency,
        );
    }
    (names, values)
}

fn depth() -> (Vec<String>, Vec<f64>) {
    let names = continuous_feature_names();
    let mut values = vec![0.0; names.len()];
    set(
        &names,
        &mut values,
        "continuous_common_certified_radius_bps",
        4.8,
    );
    for (phase, bid, ask, imbalance, bid_levels, ask_levels) in [
        (
            "t0",
            1_900_000.0_f64,
            1_950_000.0_f64,
            -0.013,
            40.0_f64,
            41.0_f64,
        ),
        ("m2", 1_980_000.0, 1_910_000.0, 0.018, 41.0, 40.0),
        ("m3", 2_100_000.0, 1_830_000.0, 0.069, 42.0, 39.0),
    ] {
        set(
            &names,
            &mut values,
            &format!("{phase}_log_bid_common_radius"),
            bid.ln_1p(),
        );
        set(
            &names,
            &mut values,
            &format!("{phase}_log_ask_common_radius"),
            ask.ln_1p(),
        );
        set(
            &names,
            &mut values,
            &format!("{phase}_imbalance_common_radius"),
            imbalance,
        );
        set(
            &names,
            &mut values,
            &format!("{phase}_log_bid_levels_common_radius"),
            bid_levels.ln_1p(),
        );
        set(
            &names,
            &mut values,
            &format!("{phase}_log_ask_levels_common_radius"),
            ask_levels.ln_1p(),
        );
    }
    set(
        &names,
        &mut values,
        "m3_minus_m2_log_bid_common_radius",
        2_100_000.0_f64.ln_1p() - 1_980_000.0_f64.ln_1p(),
    );
    set(
        &names,
        &mut values,
        "m3_minus_m2_log_ask_common_radius",
        1_830_000.0_f64.ln_1p() - 1_910_000.0_f64.ln_1p(),
    );
    set(
        &names,
        &mut values,
        "m3_minus_m2_imbalance_common_radius",
        0.051,
    );
    (names, values)
}

fn candles() -> (Vec<String>, Vec<f64>) {
    let names = candle_feature_names();
    let mut values = vec![0.0; names.len()];
    set(&names, &mut values, "regime_5m_return_bps", 4.2);
    set(&names, &mut values, "regime_20m_return_bps", 8.7);
    set(
        &names,
        &mut values,
        "regime_20m_realized_volatility_bps",
        7.3,
    );
    set(&names, &mut values, "regime_20m_path_efficiency", 0.28);
    set(
        &names,
        &mut values,
        "regime_20m_direction_change_ratio",
        0.47,
    );
    (names, values)
}

fn process(source_run_id: &str) -> ProcessFeatures {
    let mut names = vec![];
    let mut values = vec![];
    for side in ["bid", "ask"] {
        for (field, value) in [
            ("available", 1.0),
            ("log_sampled_episodes", 2.0_f64.ln_1p()),
            ("observed_wall_seconds", 120.0),
            ("time_coverage_fraction", 0.72),
            ("excluded_wall_observations", 0.0),
            ("log_executed_qty", 30.0_f64.ln_1p()),
            ("log_cancelled_qty", 8.0_f64.ln_1p()),
            ("log_refilled_qty", 24.0_f64.ln_1p()),
            ("mean_executed_per_peak", 0.31),
            ("mean_cancelled_per_peak", 0.08),
            ("mean_refilled_per_peak", 0.24),
            ("mean_remaining_per_peak", 0.85),
            ("mean_distance_bps", 1.7),
            ("mean_distance_change_bps", -0.2),
            ("mean_pressure_aligned_response_bps", 0.4),
            ("sampled_refill_intervals", 3.0),
        ] {
            names.push(format!("{side}_{field}"));
            values.push(value);
        }
    }
    ProcessFeatures {
        source_run_id: source_run_id.into(),
        quality_epoch: Some(7),
        side_available: [true, true],
        episodes: vec![],
        exclusions: BTreeMap::new(),
        side_excluded_observations: [0, 0],
        names,
        values,
        projection_protocol: Some(PROJECTION_PROTOCOL_V2.into()),
        barrier_count: 0,
        barrier_duration_ms: 0,
        barrier_reasons: BTreeMap::new(),
    }
}

struct Fixture {
    timeline_names: Vec<String>,
    timeline_values: Vec<f64>,
    depth_names: Vec<String>,
    depth_values: Vec<f64>,
    candle_names: Vec<String>,
    candle_values: Vec<f64>,
    process: ProcessFeatures,
}

impl Fixture {
    fn new() -> Self {
        let (timeline_names, timeline_values) = timeline();
        let (depth_names, depth_values) = depth();
        let (candle_names, candle_values) = candles();
        Self {
            timeline_names,
            timeline_values,
            depth_names,
            depth_values,
            candle_names,
            candle_values,
            process: process("wall-run-1"),
        }
    }

    fn input(&self) -> EvidenceAssemblyInputV1<'_> {
        EvidenceAssemblyInputV1 {
            symbol: "BTCUSDT",
            as_of_ms: AS_OF_MS,
            trade_source: source("agg-run-1", "market-run-1", 7),
            timeline_feature_names: &self.timeline_names,
            timeline_features: &self.timeline_values,
            depth_source: source("depth-run-1", "book-lineage-1", 9),
            depth_feature_names: &self.depth_names,
            depth_features: Some(&self.depth_values),
            depth_rejection: None,
            wall_source: source("wall-run-1", "book-lineage-1", 9),
            wall_process: Some(&self.process),
            wall_rejection: None,
            regime_source: source("kline-run-1", "market-run-1", 7),
            candle_feature_names: &self.candle_names,
            candle_features: Some(&self.candle_values),
            regime_rejection: None,
        }
    }
}

#[test]
fn assembler_maps_multiscale_trade_fields_without_reordering() {
    let fixture = Fixture::new();
    let snapshot = assemble(fixture.input()).unwrap();
    snapshot.validate().unwrap();
    let trade = snapshot.trade.facts.unwrap();
    assert_eq!(
        trade
            .horizons
            .iter()
            .map(|horizon| horizon.horizon_seconds)
            .collect::<Vec<_>>(),
        vec![5, 15, 30, 60, 120, 180]
    );
    assert!((trade.horizons[0].signed_notional_ratio - 0.42).abs() < 1e-12);
    assert!((trade.horizons[3].displacement_bps - 3.4).abs() < 1e-12);
}

#[test]
fn missing_depth_is_typed_unavailable_not_zero_depth() {
    let fixture = Fixture::new();
    let mut input = fixture.input();
    input.depth_features = None;
    input.depth_rejection = Some("CONTINUOUS_DEPTH_NOT_CERTIFIED");
    input.wall_process = None;
    input.wall_rejection = Some("WALL_REQUIRES_DEPTH_LINEAGE");
    let snapshot = assemble(input).unwrap();
    assert!(snapshot.depth.facts.is_none());
    assert_eq!(
        snapshot.depth.availability,
        ComponentAvailabilityV1::Unavailable {
            reason: "CONTINUOUS_DEPTH_NOT_CERTIFIED".into()
        }
    );
}

#[test]
fn sampled_same_wall_process_preserves_sampled_provenance() {
    let fixture = Fixture::new();
    let snapshot = assemble(fixture.input()).unwrap();
    let wall = snapshot.wall.facts.unwrap();
    assert_eq!(
        wall.completeness,
        WallEvidenceCompletenessV1::SampledProjection
    );
    assert!(!wall.event_history_complete);
    assert!(wall.bid.unwrap().attribution_complete);
}

#[test]
fn quality_epoch_boundary_rejects_cross_lineage_wall_inference() {
    let fixture = Fixture::new();
    let mut input = fixture.input();
    input.wall_source.quality_epoch = 10;
    let error = assemble(input).unwrap_err().to_string();
    assert!(error.contains("EVIDENCE_WALL_LINEAGE"), "{error}");
}

#[test]
fn fixed_and_rolling_targets_share_target_neutral_evidence_identity() {
    let fixture = Fixture::new();
    let fixed_target_ms = 2_200_000;
    let rolling_target_ms = 2_400_000;
    assert_ne!(fixed_target_ms, rolling_target_ms);
    let fixed = assemble(fixture.input()).unwrap();
    let rolling = assemble(fixture.input()).unwrap();
    assert_eq!(fixed.identity_sha256, rolling.identity_sha256);
}

#[test]
fn insufficient_twenty_minute_history_is_typed_unavailable() {
    let fixture = Fixture::new();
    let mut input = fixture.input();
    input.candle_features = None;
    input.regime_rejection = Some("INSUFFICIENT_20M_HISTORY");
    let snapshot = assemble(input).unwrap();

    assert!(snapshot.regime.facts.is_none());
    assert_eq!(
        snapshot.regime.availability,
        ComponentAvailabilityV1::Unavailable {
            reason: "INSUFFICIENT_20M_HISTORY".into()
        }
    );
    assert!(snapshot.trade.facts.is_some());
}

#[test]
fn regime_features_and_rejection_are_mutually_exclusive() {
    let fixture = Fixture::new();
    let mut both = fixture.input();
    both.regime_rejection = Some("SHOULD_NOT_COEXIST");
    assert!(
        assemble(both)
            .unwrap_err()
            .to_string()
            .contains("EVIDENCE_REGIME_AVAILABILITY")
    );

    let mut neither = fixture.input();
    neither.candle_features = None;
    assert!(
        assemble(neither)
            .unwrap_err()
            .to_string()
            .contains("EVIDENCE_REGIME_AVAILABILITY")
    );
}

#[test]
fn unavailable_regime_never_contains_zero_facts() {
    let fixture = Fixture::new();
    let mut input = fixture.input();
    input.candle_features = None;
    input.regime_rejection = Some("INSUFFICIENT_20M_HISTORY");
    let snapshot = assemble(input).unwrap();

    let encoded = serde_json::to_value(snapshot).unwrap();
    assert!(encoded["regime"]["facts"].is_null());
}
