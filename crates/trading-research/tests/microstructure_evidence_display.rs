use trading_core::{
    microstructure_evidence::{
        ComponentAvailabilityV1, ContinuousDepthFactsV1, EvidenceClockV1, EvidenceComponentV1,
        MicrostructureEvidenceV1, PriceResponseFactsV1, RegimeContextFactsV1, TradeHorizonFactsV1,
        TradeImpulseFactsV1, WallEvidenceCompletenessV1, WallLifecycleFactsV1,
        WallSideLifecycleFactsV1,
    },
    MarketDirection,
};
use trading_research::{
    descriptive_market_state::derive,
    microstructure_evidence_display::{
        render, render_if_changed, PersistedLifecycleDisplayV1, PersistedModelDisplayV1,
    },
};

const AS_OF: i64 = 1_800_000;

fn clock() -> EvidenceClockV1 {
    EvidenceClockV1 {
        exchange_event_at_ms: Some(AS_OF - 100),
        received_at_ms: AS_OF - 90,
        durable_at_ms: AS_OF - 70,
        available_at_ms: AS_OF - 50,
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

fn snapshot(wall: bool, decay: bool) -> MicrostructureEvidenceV1 {
    let efficiencies = if decay {
        [0.2, 0.4, 0.7, 0.6, 0.5, 0.4]
    } else {
        [0.8, 0.7, 0.6, 0.5, 0.4, 0.3]
    };
    let displacements = if decay {
        [-0.2, 0.4, 1.2, 1.4, 1.6, 1.8]
    } else {
        [1.0, 1.2, 1.4, 1.6, 1.8, 2.0]
    };
    let horizons = [5, 15, 30, 60, 120, 180]
        .into_iter()
        .enumerate()
        .map(|(index, seconds)| horizon(seconds, 0.4, displacements[index], efficiencies[index]))
        .collect();
    let mut evidence = MicrostructureEvidenceV1 {
        protocol: "microstructure_evidence.v1".into(),
        identity_sha256: String::new(),
        symbol: "BTCUSDT".into(),
        as_of_ms: AS_OF,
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
                common_certified_radius_bps: 4.25,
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
        wall: if wall {
            available(
                "wall",
                WallLifecycleFactsV1 {
                    completeness: WallEvidenceCompletenessV1::SampledProjection,
                    event_history_complete: false,
                    bid: Some(wall_side(0.2)),
                    ask: Some(wall_side(-0.2)),
                },
            )
        } else {
            unavailable("wall", "WALL_SOURCE_NOT_READY")
        },
        regime: available(
            "regime",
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
    evidence.seal_identity().unwrap();
    evidence
}

fn model() -> PersistedModelDisplayV1 {
    PersistedModelDisplayV1 {
        model_identity: "model-sha-abc".into(),
        route: "ORIGINAL_JOINT_UNCHANGED".into(),
        direction: Some("下跌 ↓".into()),
        probability_text: Some("57.5000%".into()),
        blocker: None,
    }
}

fn lifecycle() -> PersistedLifecycleDisplayV1 {
    PersistedLifecycleDisplayV1 {
        status: "PREDICTED".into(),
        phase: "强制持有10分钟".into(),
        target_text: Some("10-19 12:30:00".into()),
        settlement_text: None,
    }
}

#[test]
fn renderer_has_exactly_four_semantic_lines_and_preserves_model_probability_text() {
    let evidence = snapshot(false, false);
    let state = derive(&evidence).unwrap();
    let frame = render(&evidence, &state, &model(), &lifecycle()).unwrap();
    assert_eq!(frame.lines.len(), 4);
    assert!(frame.lines[0].starts_with("证据 "));
    assert!(frame.lines[1].starts_with("状态 "));
    assert_eq!(
        frame.lines[2],
        "模型 下跌 ↓ 57.5000%｜路线 ORIGINAL_JOINT_UNCHANGED｜model-sha-abc"
    );
    assert_eq!(
        frame.lines[3],
        "生命周期 PREDICTED｜强制持有10分钟｜目标 10-19 12:30:00"
    );
}

#[test]
fn source_health_is_evidence_metadata_and_model_route_is_not_evidence() {
    let evidence = snapshot(false, false);
    let state = derive(&evidence).unwrap();
    let frame = render(&evidence, &state, &model(), &lifecycle()).unwrap();
    assert!(frame.lines[0].contains("墙=不可用(WALL_SOURCE_NOT_READY)"));
    assert!(!frame.lines[1].contains("WALL_SOURCE_NOT_READY"));
    assert!(!frame.lines[0].contains("ORIGINAL_JOINT_UNCHANGED"));
    assert!(frame.lines[2].contains("ORIGINAL_JOINT_UNCHANGED"));
}

#[test]
fn missing_component_is_never_rendered_as_zero() {
    let evidence = snapshot(false, false);
    let state = derive(&evidence).unwrap();
    let frame = render(&evidence, &state, &model(), &lifecycle()).unwrap();
    assert!(frame.lines[0].contains("墙=不可用"));
    assert!(!frame.lines[0].contains("墙=0"));
    assert!(!frame.lines[0].contains("撤单 0"));
    assert!(!frame.lines[0].contains("成交 0"));
}

#[test]
fn sampled_absorption_is_never_described_as_confirmed_or_institutional() {
    let evidence = snapshot(true, true);
    let state = derive(&evidence).unwrap();
    let frame = render(&evidence, &state, &model(), &lifecycle()).unwrap();
    assert_eq!(state.direction, Some(MarketDirection::Long));
    assert!(frame.lines[0].contains("墙=采样投影"));
    assert!(frame.lines[1].contains("对手侧吸收证据（采样）"));
    assert!(!frame.lines.join("\n").contains("确认吸收"));
    assert!(!frame.lines.join("\n").contains("机构"));
}

#[test]
fn unchanged_heartbeat_returns_no_new_frame() {
    let evidence = snapshot(false, false);
    let state = derive(&evidence).unwrap();
    let first = render_if_changed(None, &evidence, &state, &model(), &lifecycle())
        .unwrap()
        .unwrap();
    assert!(render_if_changed(
        Some(&first.fingerprint_sha256),
        &evidence,
        &state,
        &model(),
        &lifecycle()
    )
    .unwrap()
    .is_none());
    let mut changed = lifecycle();
    changed.status = "SETTLED".into();
    changed.settlement_text = Some("实际 上涨 ↑".into());
    assert!(render_if_changed(
        Some(&first.fingerprint_sha256),
        &evidence,
        &state,
        &model(),
        &changed
    )
    .unwrap()
    .is_some());
}

#[test]
fn blocked_model_is_rendered_unavailable_without_inventing_fifty_percent() {
    let evidence = snapshot(false, false);
    let state = derive(&evidence).unwrap();
    let blocked = PersistedModelDisplayV1 {
        model_identity: "model-sha-abc".into(),
        route: "ORIGINAL_JOINT_UNCHANGED".into(),
        direction: None,
        probability_text: None,
        blocker: Some("MODEL_INPUT_MISSING".into()),
    };
    let frame = render(&evidence, &state, &blocked, &lifecycle()).unwrap();
    assert!(frame.lines[2].contains("不可用(MODEL_INPUT_MISSING)"));
    assert!(!frame.lines[2].contains("50%"));
}
