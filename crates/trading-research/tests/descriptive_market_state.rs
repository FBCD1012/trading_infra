use trading_core::{
    MarketDirection,
    microstructure_evidence::{
        ComponentAvailabilityV1, ContinuousDepthFactsV1, EvidenceClockV1, EvidenceComponentV1,
        MicrostructureEvidenceV1, PriceResponseFactsV1, RegimeContextFactsV1, TradeHorizonFactsV1,
        TradeImpulseFactsV1, WallEvidenceCompletenessV1, WallLifecycleFactsV1,
        WallSideLifecycleFactsV1,
    },
};
use trading_research::descriptive_market_state::{DescriptiveLabelV1, derive};

const AS_OF_MS: i64 = 1_800_000;

fn clock() -> EvidenceClockV1 {
    EvidenceClockV1 {
        exchange_event_at_ms: Some(1_799_900),
        received_at_ms: 1_799_910,
        durable_at_ms: 1_799_930,
        available_at_ms: 1_799_950,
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

fn unavailable<T>(source: &str, reason: &str) -> EvidenceComponentV1<T> {
    EvidenceComponentV1 {
        availability: ComponentAvailabilityV1::Unavailable {
            reason: reason.into(),
        },
        source_identity: source.into(),
        quality_epoch: 7,
        clock: clock(),
        facts: None,
    }
}

fn horizon(seconds: u16, pressure: f64, displacement: f64, efficiency: f64) -> TradeHorizonFactsV1 {
    TradeHorizonFactsV1 {
        horizon_seconds: seconds,
        trade_count: 20,
        quote_notional: 100_000.0,
        signed_notional_ratio: pressure,
        displacement_bps: displacement,
        path_length_bps: displacement.abs().max(1.0) / efficiency,
        path_efficiency: efficiency,
    }
}

fn wall_side(response: f64) -> WallSideLifecycleFactsV1 {
    WallSideLifecycleFactsV1 {
        sampled_episodes: 2,
        time_coverage_fraction: 0.75,
        executed_per_peak: 0.31,
        cancelled_per_peak: 0.04,
        refilled_per_peak: 0.27,
        remaining_per_peak: 0.88,
        mean_distance_bps: 1.2,
        pressure_aligned_response_bps: response,
        attribution_complete: true,
    }
}

fn snapshot(
    pressures: [f64; 4],
    displacements: [f64; 4],
    efficiencies: [f64; 4],
) -> MicrostructureEvidenceV1 {
    let horizons = [5, 15, 30, 60]
        .into_iter()
        .enumerate()
        .map(|(index, seconds)| {
            horizon(
                seconds,
                pressures[index],
                displacements[index],
                efficiencies[index],
            )
        })
        .collect();
    let mut snapshot = MicrostructureEvidenceV1 {
        protocol: "microstructure_evidence.v1".into(),
        identity_sha256: String::new(),
        symbol: "BTCUSDT".into(),
        as_of_ms: AS_OF_MS,
        trade: available("trade", TradeImpulseFactsV1 { horizons }),
        response: available(
            "trade",
            PriceResponseFactsV1 {
                short_horizon_seconds: 5,
                medium_horizon_seconds: 30,
                signed_response_short_bps: displacements[0],
                signed_response_medium_bps: displacements[2],
                efficiency_short: efficiencies[0],
                efficiency_medium: efficiencies[2],
            },
        ),
        depth: available(
            "depth",
            ContinuousDepthFactsV1 {
                common_certified_radius_bps: 4.0,
                bid_notional: 2_000_000.0,
                ask_notional: 1_800_000.0,
                imbalance: 0.0526,
                bid_level_count: 40,
                ask_level_count: 38,
                bid_notional_change: 50_000.0,
                ask_notional_change: 20_000.0,
                imbalance_change: 0.01,
            },
        ),
        wall: unavailable("wall", "WALL_PROCESS_NOT_AVAILABLE"),
        regime: available(
            "kline",
            RegimeContextFactsV1 {
                closed_candle_count: 20,
                return_5m_bps: 3.0,
                return_20m_bps: 7.0,
                realized_volatility_20m_bps: 8.0,
                path_efficiency_20m: 0.3,
                direction_change_ratio_20m: 0.4,
            },
        ),
    };
    snapshot.seal_identity().unwrap();
    snapshot
}

#[test]
fn aligned_pressure_and_improving_response_is_directional_pressure() {
    let snapshot = snapshot(
        [0.42, 0.31, 0.24, 0.18],
        [1.9, 2.6, 3.0, 3.4],
        [0.72, 0.64, 0.51, 0.43],
    );
    let state = derive(&snapshot).unwrap();
    assert_eq!(
        state.label,
        DescriptiveLabelV1::DirectionalPressureWithResponse
    );
    assert_eq!(state.direction, Some(MarketDirection::Long));
    assert!(
        state
            .supporting_fact_ids
            .iter()
            .any(|fact| fact == "response.short_improving")
    );
}

#[test]
fn persistent_pressure_with_relative_response_decay_is_decay() {
    let snapshot = snapshot(
        [-0.43, -0.35, -0.29, -0.21],
        [-0.4, -1.8, -3.1, -3.8],
        [0.18, 0.31, 0.55, 0.49],
    );
    let state = derive(&snapshot).unwrap();
    assert_eq!(state.label, DescriptiveLabelV1::PressureWithResponseDecay);
    assert_eq!(state.direction, Some(MarketDirection::Short));
}

#[test]
fn absorption_requires_execution_attribution_and_refill_evidence() {
    let mut snapshot = snapshot(
        [0.48, 0.39, 0.30, 0.22],
        [-0.2, 0.6, 2.5, 3.1],
        [0.12, 0.28, 0.52, 0.46],
    );
    let without_wall = derive(&snapshot).unwrap();
    assert_ne!(
        without_wall.label,
        DescriptiveLabelV1::OpposingAbsorptionEvidence
    );

    snapshot.wall = available(
        "wall",
        WallLifecycleFactsV1 {
            completeness: WallEvidenceCompletenessV1::SampledProjection,
            event_history_complete: false,
            bid: None,
            ask: Some(wall_side(-0.1)),
        },
    );
    snapshot.seal_identity().unwrap();
    let with_wall = derive(&snapshot).unwrap();
    assert_eq!(
        with_wall.label,
        DescriptiveLabelV1::OpposingAbsorptionEvidence
    );
    assert!(
        with_wall
            .supporting_fact_ids
            .iter()
            .any(|fact| fact == "wall.ask.attributed_execution_and_refill")
    );

    snapshot
        .wall
        .facts
        .as_mut()
        .unwrap()
        .ask
        .as_mut()
        .unwrap()
        .attribution_complete = false;
    snapshot.seal_identity().unwrap();
    let incomplete = derive(&snapshot).unwrap();
    assert_ne!(
        incomplete.label,
        DescriptiveLabelV1::OpposingAbsorptionEvidence
    );
}

#[test]
fn a_health_epoch_change_alone_cannot_change_the_market_label() {
    let snapshot = snapshot(
        [0.42, 0.31, 0.24, 0.18],
        [1.9, 2.6, 3.0, 3.4],
        [0.72, 0.64, 0.51, 0.43],
    );
    let before = derive(&snapshot).unwrap();
    let mut restarted = snapshot;
    restarted.trade.quality_epoch += 1;
    restarted.response.quality_epoch += 1;
    restarted.trade.source_identity = "trade-reconnected".into();
    restarted.response.source_identity = "trade-reconnected".into();
    restarted.seal_identity().unwrap();
    let after = derive(&restarted).unwrap();
    assert_eq!(before.label, after.label);
    assert_eq!(before.direction, after.direction);
    assert_ne!(
        before.evidence_identity_sha256,
        after.evidence_identity_sha256
    );
}

#[test]
fn contradictory_horizons_are_conflicted_not_directional() {
    let snapshot = snapshot(
        [0.42, -0.31, 0.24, -0.18],
        [1.9, -2.6, 3.0, -3.4],
        [0.72, 0.64, 0.51, 0.43],
    );
    let state = derive(&snapshot).unwrap();
    assert_eq!(state.label, DescriptiveLabelV1::ConflictedOrDisordered);
    assert_eq!(state.direction, None);
}

#[test]
fn opposing_depth_withdrawal_is_described_without_claiming_price_response() {
    let mut snapshot = snapshot(
        [0.42, 0.31, 0.24, 0.18],
        [-0.2, -0.1, -0.3, -0.4],
        [0.52, 0.48, 0.44, 0.40],
    );
    snapshot.depth.facts.as_mut().unwrap().ask_notional_change = -120_000.0;
    snapshot.seal_identity().unwrap();

    let state = derive(&snapshot).unwrap();
    assert_eq!(state.label, DescriptiveLabelV1::LiquidityWithdrawal);
    assert_eq!(state.direction, Some(MarketDirection::Long));
    assert!(
        state
            .supporting_fact_ids
            .iter()
            .any(|fact| fact == "depth.ask.withdrawal")
    );
    assert!(
        state
            .contradicting_fact_ids
            .iter()
            .any(|fact| fact == "response.short_opposed")
    );
}

#[test]
fn state_has_no_probability_or_order_action_field() {
    let snapshot = snapshot(
        [0.42, 0.31, 0.24, 0.18],
        [1.9, 2.6, 3.0, 3.4],
        [0.72, 0.64, 0.51, 0.43],
    );
    let value = serde_json::to_value(derive(&snapshot).unwrap()).unwrap();
    let object = value.as_object().unwrap();
    for forbidden in ["probability", "weight", "order_action", "entry"] {
        assert!(
            !object.contains_key(forbidden),
            "unexpected key {forbidden}"
        );
    }
}
