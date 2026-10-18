use trading_core::microstructure_evidence::{
    ComponentAvailabilityV1, ContinuousDepthFactsV1, EvidenceClockV1, EvidenceComponentV1,
    MicrostructureEvidenceV1, PriceResponseFactsV1, RegimeContextFactsV1, TradeHorizonFactsV1,
    TradeImpulseFactsV1, WallEvidenceCompletenessV1, WallLifecycleFactsV1,
    WallSideLifecycleFactsV1,
};

const AS_OF_MS: i64 = 1_800_000;

fn clock() -> EvidenceClockV1 {
    EvidenceClockV1 {
        exchange_event_at_ms: Some(1_799_900),
        received_at_ms: 1_799_920,
        durable_at_ms: 1_799_940,
        available_at_ms: 1_799_960,
    }
}

fn available<T>(source: &str, facts: T) -> EvidenceComponentV1<T> {
    EvidenceComponentV1 {
        availability: ComponentAvailabilityV1::Available,
        source_identity: source.into(),
        quality_epoch: 7,
        clock: clock(),
        facts: Some(facts),
    }
}

fn trade_horizon(
    horizon_seconds: u16,
    pressure: f64,
    displacement_bps: f64,
    efficiency: f64,
) -> TradeHorizonFactsV1 {
    TradeHorizonFactsV1 {
        horizon_seconds,
        trade_count: 20,
        quote_notional: 100_000.0,
        signed_notional_ratio: pressure,
        displacement_bps,
        path_length_bps: displacement_bps.abs() / efficiency,
        path_efficiency: efficiency,
    }
}

fn side() -> WallSideLifecycleFactsV1 {
    WallSideLifecycleFactsV1 {
        sampled_episodes: 2,
        time_coverage_fraction: 0.72,
        executed_per_peak: 0.31,
        cancelled_per_peak: 0.08,
        refilled_per_peak: 0.24,
        remaining_per_peak: 0.85,
        mean_distance_bps: 1.7,
        pressure_aligned_response_bps: 0.4,
        attribution_complete: true,
    }
}

fn fixture() -> MicrostructureEvidenceV1 {
    let mut snapshot = MicrostructureEvidenceV1 {
        protocol: "microstructure_evidence.v1".into(),
        identity_sha256: String::new(),
        symbol: "BTCUSDT".into(),
        as_of_ms: AS_OF_MS,
        trade: available(
            "agg-trade-run-1",
            TradeImpulseFactsV1 {
                horizons: vec![
                    trade_horizon(5, 0.42, 1.9, 0.72),
                    trade_horizon(15, 0.31, 2.6, 0.61),
                    trade_horizon(30, 0.24, 3.0, 0.51),
                    trade_horizon(60, 0.18, 3.4, 0.43),
                ],
            },
        ),
        response: available(
            "agg-trade-run-1",
            PriceResponseFactsV1 {
                short_horizon_seconds: 5,
                medium_horizon_seconds: 30,
                signed_response_short_bps: 1.9,
                signed_response_medium_bps: 3.0,
                efficiency_short: 0.72,
                efficiency_medium: 0.51,
            },
        ),
        depth: available(
            "depth-run-1",
            ContinuousDepthFactsV1 {
                common_certified_radius_bps: 4.8,
                bid_notional: 2_100_000.0,
                ask_notional: 1_800_000.0,
                imbalance: 0.076_923_076_9,
                bid_level_count: 42,
                ask_level_count: 39,
                bid_notional_change: 120_000.0,
                ask_notional_change: -80_000.0,
                imbalance_change: 0.04,
            },
        ),
        wall: available(
            "same-wall-run-1",
            WallLifecycleFactsV1 {
                completeness: WallEvidenceCompletenessV1::SampledProjection,
                event_history_complete: false,
                bid: Some(side()),
                ask: Some(side()),
            },
        ),
        regime: available(
            "closed-kline-run-1",
            RegimeContextFactsV1 {
                closed_candle_count: 20,
                return_5m_bps: 4.2,
                return_20m_bps: 8.7,
                realized_volatility_20m_bps: 7.3,
                path_efficiency_20m: 0.28,
                direction_change_ratio_20m: 0.47,
            },
        ),
    };
    snapshot.seal_identity().unwrap();
    snapshot
}

#[test]
fn valid_snapshot_round_trips_and_has_stable_identity() {
    let snapshot = fixture();
    snapshot.validate().unwrap();
    assert!(snapshot.identity_sha256.starts_with("sha256:"));

    let encoded = serde_json::to_vec(&snapshot).unwrap();
    let decoded: MicrostructureEvidenceV1 = serde_json::from_slice(&encoded).unwrap();
    decoded.validate().unwrap();
    assert_eq!(snapshot, decoded);
    assert_eq!(
        snapshot.identity_sha256,
        decoded.recompute_identity().unwrap()
    );
}

#[test]
fn evidence_available_after_as_of_is_rejected() {
    let mut snapshot = fixture();
    snapshot.trade.clock.available_at_ms = AS_OF_MS + 1;
    snapshot.seal_identity().unwrap();
    let error = snapshot.validate().unwrap_err().to_string();
    assert!(error.contains("EVIDENCE_CLOCK_AFTER_AS_OF"), "{error}");
}

#[test]
fn unavailable_component_requires_a_reason_and_has_no_facts() {
    let mut snapshot = fixture();
    snapshot.depth.availability = ComponentAvailabilityV1::Unavailable {
        reason: "CONTINUOUS_DEPTH_NOT_CERTIFIED".into(),
    };
    snapshot.depth.facts = None;
    snapshot.seal_identity().unwrap();
    snapshot.validate().unwrap();

    snapshot.depth.facts = Some(ContinuousDepthFactsV1 {
        common_certified_radius_bps: 1.0,
        bid_notional: 1.0,
        ask_notional: 1.0,
        imbalance: 0.0,
        bid_level_count: 1,
        ask_level_count: 1,
        bid_notional_change: 0.0,
        ask_notional_change: 0.0,
        imbalance_change: 0.0,
    });
    snapshot.seal_identity().unwrap();
    let error = snapshot.validate().unwrap_err().to_string();
    assert!(error.contains("EVIDENCE_AVAILABILITY_FACTS"), "{error}");

    snapshot.depth.facts = None;
    snapshot.depth.availability = ComponentAvailabilityV1::Unavailable { reason: "".into() };
    snapshot.seal_identity().unwrap();
    let error = snapshot.validate().unwrap_err().to_string();
    assert!(error.contains("EVIDENCE_UNAVAILABLE_REASON"), "{error}");
}

#[test]
fn source_health_is_metadata_not_a_market_label() {
    let snapshot = fixture();
    let json = serde_json::to_value(snapshot).unwrap();
    let object = json.as_object().unwrap();
    for forbidden in ["state", "label", "direction", "probability", "order_action"] {
        assert!(
            !object.contains_key(forbidden),
            "unexpected key {forbidden}"
        );
    }
}

#[test]
fn sampled_wall_evidence_cannot_claim_complete_event_history() {
    let mut snapshot = fixture();
    snapshot.wall.facts.as_mut().unwrap().event_history_complete = true;
    snapshot.seal_identity().unwrap();
    let error = snapshot.validate().unwrap_err().to_string();
    assert!(error.contains("EVIDENCE_WALL_COMPLETENESS"), "{error}");
}
