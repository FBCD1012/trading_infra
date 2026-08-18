use super::*;

pub(super) fn monte_carlo_heartbeat_display(
    state: &LifecycleStateV1,
) -> MonteCarloHeartbeatDisplayV1 {
    let (probabilities, status) = match state {
        LifecycleStateV1::Candidate(candidate) => (
            Some(&candidate.latest),
            MonteCarloHeartbeatStatusV1::Observing,
        ),
        LifecycleStateV1::ConflictReview(review) => (
            Some(&review.candidate.latest),
            MonteCarloHeartbeatStatusV1::Observing,
        ),
        LifecycleStateV1::DataHold(held) => (
            Some(&held.candidate.latest),
            MonteCarloHeartbeatStatusV1::Observing,
        ),
        LifecycleStateV1::FormalFrozen(signal) => (
            Some(&signal.probabilities),
            MonteCarloHeartbeatStatusV1::FrozenAwaitingSettlement,
        ),
        LifecycleStateV1::Idle | LifecycleStateV1::Cancelled(_) | LifecycleStateV1::Settled(_) => {
            (None, MonteCarloHeartbeatStatusV1::WarmingUp)
        }
    };
    MonteCarloHeartbeatDisplayV1 {
        p_up: probabilities.map(|value| value.p_up),
        p_down: probabilities.map(|value| value.p_down),
        status,
    }
}

pub(super) fn heartbeat_probability<'a>(
    state: &LifecycleStateV1,
    latest_probability: Option<&'a FinalProbabilityEstimateV1>,
    frozen_probability: Option<&'a FinalProbabilityEstimateV1>,
) -> Option<&'a FinalProbabilityEstimateV1> {
    match state {
        LifecycleStateV1::FormalFrozen(_) => frozen_probability,
        LifecycleStateV1::Idle
        | LifecycleStateV1::Candidate(_)
        | LifecycleStateV1::ConflictReview(_)
        | LifecycleStateV1::DataHold(_)
        | LifecycleStateV1::Cancelled(_)
        | LifecycleStateV1::Settled(_) => latest_probability,
    }
}

pub(super) fn format_runtime_probability_heartbeat_line(
    state: &LifecycleStateV1,
    latest_probability: Option<&FinalProbabilityEstimateV1>,
    frozen_probability: Option<&FinalProbabilityEstimateV1>,
) -> String {
    let lifecycle = monte_carlo_heartbeat_display(state);
    format_final_probability_heartbeat_line(
        heartbeat_probability(state, latest_probability, frozen_probability),
        lifecycle.status,
    )
}

pub(super) fn select_newest_unexpired_payload(
    payloads: &[CrowdEntryMonteCarloSettlementPayload],
    now_ms: i64,
) -> Option<&CrowdEntryMonteCarloSettlementPayload> {
    payloads
        .iter()
        .filter(|payload| payload.target_ts_ms > now_ms)
        .max_by_key(|payload| payload.signal_ts_ms)
}

pub(super) fn restore_pending_path_tracking(
    active_contract: &mut ActiveCrowdContractState,
    path_display: &mut CrowdPathDisplayBook,
    restored_paths: &mut HashMap<i64, String>,
    pending_payloads: Vec<crate::crowd_entry::settlement::CrowdEntryMonteCarloSettlementPayload>,
    now_ms: i64,
) -> anyhow::Result<usize> {
    let mut restored_count = 0;
    for payload in pending_payloads {
        validate_signal_relative_payload(&payload)?;
        if now_ms >= payload.target_ts_ms {
            continue;
        }
        ensure!(
            restored_paths
                .get(&payload.window_start_ms)
                .is_none_or(|existing| existing == &payload.contract_id),
            "multiple restored Crowd Entry contracts share one window"
        );
        let horizon = SignalHorizonV1 {
            signal_ts_ms: payload.signal_ts_ms,
            target_ts_ms: payload.target_ts_ms,
        };
        if let Some(path) = payload.monte_carlo.crowd_path.as_ref() {
            path.validate()?;
        }
        let armed = active_contract.arm(payload.contract_id.clone(), horizon)?;
        if let Some(path) = payload.monte_carlo.crowd_path.as_ref() {
            path_display.register(PathDisplayRegistrationV1 {
                contract_id: payload.contract_id.clone(),
                primary_direction: path.primary_direction,
                entry_zone: path.entry_zone,
                adverse_liquidity_zone: path.adverse_liquidity_zone,
                registered_at_ms: payload.signal_ts_ms,
                signal_price: payload.signal_price,
            })?;
        }
        if armed {
            restored_count += 1;
        }
        restored_paths.insert(payload.window_start_ms, payload.contract_id);
    }
    Ok(restored_count)
}

pub(super) fn restored_path_contract(
    restored_paths: &HashMap<i64, String>,
    window_start_ms: i64,
) -> Option<&str> {
    restored_paths.get(&window_start_ms).map(String::as_str)
}

pub(super) fn crowd_path_context(
    primary: &ContractCandidate,
    structural_zones: &[ZoneBand],
) -> anyhow::Result<CrowdPathContextV1> {
    CrowdPathContextV1::from_structural_zones(
        primary.draft.direction,
        primary.draft.zone,
        structural_zones,
    )
}

pub(super) fn joint_path_context_from_t0(
    snapshot: &LiquidityApiSnapshotV1,
    frame: &crate::crowd_entry::joint_path::JointMarketFrameV1,
    zone_half_width_bps: f64,
) -> anyhow::Result<Option<CrowdPathContextV1>> {
    let Some(primary_direction) = joint_path_primary_direction(frame) else {
        return Ok(None);
    };
    let zones = plan_zones(snapshot, zone_half_width_bps)?;
    let Some(entry_zone) = zones
        .iter()
        .min_by(|left, right| {
            (left.band.center - frame.mid_price)
                .abs()
                .total_cmp(&(right.band.center - frame.mid_price).abs())
        })
        .map(|zone| zone.band)
    else {
        return Ok(None);
    };
    let structural_zones = zones.iter().map(|zone| zone.band).collect::<Vec<_>>();
    CrowdPathContextV1::from_structural_zones(primary_direction, entry_zone, &structural_zones)
        .map(Some)
}

pub(super) fn joint_path_primary_direction(
    frame: &crate::crowd_entry::joint_path::JointMarketFrameV1,
) -> Option<ForecastDirection> {
    joint_path_primary_direction_from_flow(
        frame.flow_imbalance,
        frame.aggressive_buy_qty,
        frame.aggressive_sell_qty,
        frame.cvd_60s,
    )
}

pub(super) fn joint_path_primary_direction_from_flow(
    flow_imbalance: Option<f64>,
    aggressive_buy_qty: Option<f64>,
    aggressive_sell_qty: Option<f64>,
    cvd_60s: f64,
) -> Option<ForecastDirection> {
    let signed_flow = flow_imbalance
        .filter(|value| value.abs() > 1e-12)
        .or_else(|| {
            aggressive_buy_qty
                .zip(aggressive_sell_qty)
                .map(|(buy, sell)| buy - sell)
                .filter(|value| value.abs() > 1e-12)
        })
        .or_else(|| (cvd_60s.abs() > 1e-12).then_some(cvd_60s))?;
    Some(if signed_flow > 0.0 {
        ForecastDirection::Long
    } else {
        ForecastDirection::Short
    })
}

pub(super) fn path_display_registration(
    contract: &crate::crowd_entry::contract::RegisteredContract,
) -> anyhow::Result<Option<PathDisplayRegistrationV1>> {
    let Some(path) = contract
        .monte_carlo
        .as_ref()
        .and_then(|estimate| estimate.crowd_path.as_ref())
    else {
        return Ok(None);
    };
    path.validate()?;
    Ok(Some(PathDisplayRegistrationV1 {
        contract_id: contract.contract_id.as_str().to_owned(),
        primary_direction: path.primary_direction,
        entry_zone: path.entry_zone,
        adverse_liquidity_zone: path.adverse_liquidity_zone,
        registered_at_ms: contract.signal_ts_ms,
        signal_price: contract.entry_price,
    }))
}

pub(super) fn path_display_observation(
    snapshot: &LiquidityApiSnapshotV1,
) -> PathDisplayObservationV1 {
    let monitor = snapshot.snapshot.monitor.as_ref().or(snapshot
        .snapshot
        .liquidity_map
        .monitor
        .as_ref());
    let flow = monitor.and_then(|monitor| monitor.trade_flow.as_ref());
    let buy_qty_10s = flow
        .map(|flow| flow.window_10s.aggressive_buy_qty)
        .filter(|qty| qty.is_finite() && *qty >= 0.0);
    let sell_qty_10s = flow
        .map(|flow| flow.window_10s.aggressive_sell_qty)
        .filter(|qty| qty.is_finite() && *qty >= 0.0);
    PathDisplayObservationV1 {
        observed_at_ms: snapshot.generated_at.timestamp_millis(),
        price: snapshot.snapshot.liquidity_map.current_price,
        recent_trades: snapshot
            .snapshot
            .recent_agg_trades
            .iter()
            .filter_map(|trade| {
                Some(MonteCarloTradeV1 {
                    aggregate_trade_id: trade.aggregate_trade_id?,
                    ts_ms: trade.ts.timestamp_millis(),
                    price: trade.price,
                    quantity: trade.quantity,
                    aggressive_buy: trade.aggressive_buy,
                })
            })
            .collect(),
        aggressive_buy_qty_10s: buy_qty_10s,
        aggressive_sell_qty_10s: sell_qty_10s,
    }
}

pub(super) fn monte_carlo_observation(
    snapshot: &LiquidityApiSnapshotV1,
    primary: &ContractCandidate,
    recent_trades: Vec<MonteCarloTradeV1>,
) -> MonteCarloInputObservationV1 {
    let map = &snapshot.snapshot.liquidity_map;
    let monitor = snapshot.snapshot.monitor.as_ref().or(map.monitor.as_ref());
    let flow = monitor.and_then(|monitor| monitor.trade_flow.as_ref());
    let nearest_depth = monitor.and_then(|monitor| {
        monitor
            .depth_bands
            .iter()
            .min_by(|left, right| left.band_bps.total_cmp(&right.band_bps))
    });
    let summary = map.orderbook_summary.as_ref();
    let price = map.current_price;
    let (window_open_price, signal_price) =
        signal_relative_price_geometry(map.window_open, primary);
    MonteCarloInputObservationV1 {
        contract_id: format!(
            "crowd-entry-signal-10m:v1:{}:{}",
            primary.draft.window_start_ms, primary.draft.target_ts_ms
        ),
        observed_at_ms: probability_observation_identity(primary, primary.features.observed_at_ms)
            .1,
        target_ts_ms: primary.draft.target_ts_ms,
        window_open_price,
        signal_price,
        recent_trades,
        aggressive_buy_qty_10s: flow.map_or(0.0, |flow| flow.window_10s.aggressive_buy_qty),
        aggressive_sell_qty_10s: flow.map_or(0.0, |flow| flow.window_10s.aggressive_sell_qty),
        aggressive_buy_qty_60s: flow.map_or(0.0, |flow| flow.window_60s.aggressive_buy_qty),
        aggressive_sell_qty_60s: flow.map_or(0.0, |flow| flow.window_60s.aggressive_sell_qty),
        flow_windows: flow.map_or_else(Vec::new, |flow| {
            flow.flow_windows
                .iter()
                .map(|window| {
                    MonteCarloFlowWindowV1::new(window.window_secs, window.buy_qty, window.sell_qty)
                })
                .collect()
        }),
        price_change_60s_bps: flow.and_then(|flow| flow.price_change_60s_bps),
        realized_volatility_60s_bps: flow.and_then(|flow| flow.realized_volatility_60s_bps),
        realized_volatility_180s_bps: flow.and_then(|flow| flow.realized_volatility_180s_bps),
        realized_volatility_600s_bps: flow.and_then(|flow| flow.realized_volatility_600s_bps),
        visible_bid_depth_qty: executable_depth_qty(
            summary.map_or(0.0, |summary| summary.visible_bid_quantity),
            nearest_depth.map(|depth| depth.bid_notional_usdt),
            price,
        ),
        visible_ask_depth_qty: executable_depth_qty(
            summary.map_or(0.0, |summary| summary.visible_ask_quantity),
            nearest_depth.map(|depth| depth.ask_notional_usdt),
            price,
        ),
        bid_change_pct_30s: nearest_depth.and_then(|depth| depth.bid_change_pct_30s),
        ask_change_pct_30s: nearest_depth.and_then(|depth| depth.ask_change_pct_30s),
        oi_change_pct: primary.features.oi_change_pct,
        oi_is_stale: primary.features.oi_is_stale,
    }
}

pub(super) fn executable_depth_qty(
    full_book_quantity: f64,
    nearest_band_notional: Option<f64>,
    price: f64,
) -> f64 {
    let nearest_band_quantity = nearest_band_notional.and_then(|notional| {
        (price.is_finite() && price > 0.0 && notional.is_finite() && notional > 0.0)
            .then_some(notional / price)
    });
    nearest_band_quantity.unwrap_or_else(|| {
        if full_book_quantity.is_finite() && full_book_quantity > 0.0 {
            full_book_quantity
        } else {
            0.0
        }
    })
}

pub(super) fn signal_relative_price_geometry(
    _liquidity_window_open: f64,
    primary: &ContractCandidate,
) -> (f64, f64) {
    let signal_price = primary.draft.entry_price;
    (signal_price, signal_price)
}

pub(super) fn directional_probability_primary(
    primary: &ContractCandidate,
    estimate: &MonteCarloEstimateV1,
) -> anyhow::Result<Option<ContractCandidate>> {
    let probabilities = CrowdProbabilitiesV1::from_monte_carlo(estimate)?;
    if probabilities.leading_direction().is_none() {
        return Ok(None);
    }
    let mut probability_primary = primary.clone();
    probability_primary.apply_probabilities(probabilities)?;
    Ok(Some(probability_primary))
}

pub(super) fn accumulate_snapshot_trades(
    reservoir: &mut TradeReservoir,
    observed_at_ms: i64,
    trades: &[AggTradeSnapshot],
) -> TradeReservoirSnapshotV1 {
    reservoir.observe(observed_at_ms, monte_carlo_trades(trades))
}

pub(super) fn monte_carlo_trades(trades: &[AggTradeSnapshot]) -> Vec<MonteCarloTradeV1> {
    trades
        .iter()
        .filter_map(|trade| {
            Some(MonteCarloTradeV1 {
                aggregate_trade_id: trade.aggregate_trade_id?,
                ts_ms: trade.ts.timestamp_millis(),
                price: trade.price,
                quantity: trade.quantity,
                aggressive_buy: trade.aggressive_buy,
            })
        })
        .collect()
}

#[cfg(test)]
pub(super) fn commit_candidate_snapshot(
    contracts: &mut ContractBook,
    candidates: Vec<ContractCandidate>,
) -> anyhow::Result<Vec<ContractBookUpdate>> {
    if candidates.is_empty() {
        return Ok(Vec::new());
    }
    contracts.observe_batch_with_monte_carlo(ContractCandidateBatch::new(candidates)?, |_| {
        MonteCarloEstimateV1::ready(
            1,
            1_000,
            100_000.0,
            100_000.0,
            0.72,
            0.18,
            0.10,
            0.61,
            0.39,
            0.58,
            0.64,
            crate::crowd_entry::monte_carlo::MonteCarloParameterSnapshotV1::default(),
        )
    })
}

pub(super) fn feature_observations(
    snapshot: &LiquidityApiSnapshotV1,
    observed_at_ms: i64,
    target_ts_ms: i64,
    previous_oi: Option<OpenInterestObservation>,
    latest_oi: Option<OpenInterestObservation>,
) -> FeatureObservationsV1 {
    let map = &snapshot.snapshot.liquidity_map;
    let monitor = snapshot.snapshot.monitor.as_ref().or(map.monitor.as_ref());
    let trade_flow = monitor
        .and_then(|monitor| monitor.trade_flow.as_ref())
        .map(|flow| FlowObservationsV1 {
            aggressive_buy_qty_10s: flow.window_10s.aggressive_buy_qty,
            aggressive_sell_qty_10s: flow.window_10s.aggressive_sell_qty,
            aggressive_buy_qty_60s: flow.window_60s.aggressive_buy_qty,
            aggressive_sell_qty_60s: flow.window_60s.aggressive_sell_qty,
            cvd_delta_60s: flow.cvd_delta_60s,
            price_change_60s_bps: flow.price_change_60s_bps,
        });
    let depth = monitor.map(|monitor| {
        let nearest = monitor
            .depth_bands
            .iter()
            .min_by(|left, right| left.band_bps.total_cmp(&right.band_bps));
        DepthObservationsV1 {
            bid_change_pct_30s: nearest.and_then(|band| band.bid_change_pct_30s),
            ask_change_pct_30s: nearest.and_then(|band| band.ask_change_pct_30s),
            pressure: monitor.depth_pressure,
        }
    });
    FeatureObservationsV1 {
        observed_at_ms,
        snapshot_generated_at_ms: snapshot.generated_at.timestamp_millis(),
        target_ts_ms,
        current_price: map.current_price,
        trade_flow,
        depth,
        previous_oi,
        latest_oi,
    }
}

pub(super) fn observe_availability(
    unavailable: &mut bool,
    available: bool,
) -> AvailabilityTransition {
    match (*unavailable, available) {
        (false, false) => {
            *unavailable = true;
            AvailabilityTransition::Degraded
        }
        (true, true) => {
            *unavailable = false;
            AvailabilityTransition::Recovered
        }
        (false, true) | (true, false) => AvailabilityTransition::Unchanged,
    }
}

pub(super) fn observe_stream_cycle(
    unavailable: &mut bool,
    received_event: bool,
) -> AvailabilityTransition {
    observe_availability(unavailable, received_event)
}

pub(super) fn probability_observation_identity(
    primary: &ContractCandidate,
    _processing_observed_at_ms: i64,
) -> (String, i64) {
    let signal_ts_ms = primary.draft.signal_ts_ms;
    (
        format!("{}:{signal_ts_ms}", primary.draft.zone_id.as_str()),
        signal_ts_ms,
    )
}

pub(super) fn restored_formal_contract_ids(
    signal: &crate::crowd_entry::signal_lifecycle::FormalSignalV1,
) -> Vec<ContractId> {
    let direct = ContractId::new(signal.signal_ts_ms, signal.target_ts_ms);
    let mut ids = vec![direct.clone()];
    let observation_id = signal.probabilities.observation_id.as_str();
    if signal.candidate_id != format!("crowd-entry-candidate:{observation_id}") {
        return ids;
    }
    let Some(legacy_signal_ts_ms) = observation_id
        .split(':')
        .next()
        .and_then(|value| value.parse::<i64>().ok())
    else {
        return ids;
    };
    let Ok(legacy_horizon) =
        crate::crowd_entry::horizon::SignalHorizonV1::from_signal(legacy_signal_ts_ms)
    else {
        return ids;
    };
    let legacy = ContractId::new(legacy_horizon.signal_ts_ms, legacy_horizon.target_ts_ms);
    if legacy != direct {
        ids.push(legacy);
    }
    ids
}

pub(super) fn acknowledged_restored_result(
    settlement: &CrowdEntryMonteCarloSettlementRuntime,
    signal: &crate::crowd_entry::signal_lifecycle::FormalSignalV1,
) -> anyhow::Result<Option<crate::settlement::StoredSettlementResult>> {
    for contract_id in restored_formal_contract_ids(signal) {
        if let Some(result) = settlement.acknowledged_result(&contract_id)? {
            return Ok(Some(result));
        }
    }
    Ok(None)
}

pub(super) fn probability_runtime_config(config: &Config) -> ProbabilityRuntimeConfigV1 {
    let crowd = &config.crowd_entry_forecast;
    ProbabilityRuntimeConfigV1 {
        lifecycle: SignalLifecycleConfigV1 {
            candidate_min_crowd_probability: crowd.candidate_min_crowd_probability,
            formal_min_conservative_probability: crowd.formal_min_conservative_probability,
            min_probability_gap: crowd.min_probability_gap,
            min_batch_direction_agreement: crowd.min_batch_direction_agreement,
        },
        opposite_episode: OppositeEpisodeConfigV1 {
            min_opposite_probability: crowd.candidate_min_crowd_probability,
            min_probability_migration: crowd.min_reverse_migration,
            min_evidence_categories: 2,
            recovery_original_probability: crowd.candidate_min_crowd_probability,
            recovery_opposite_probability: 1.0 - crowd.candidate_min_crowd_probability,
        },
        conflict_decision: ConflictDecisionConfigV1 {
            formal_min_conservative_probability: crowd.formal_min_conservative_probability,
            min_probability_gap: crowd.min_probability_gap,
            min_reverse_migration: crowd.min_reverse_migration,
            min_batch_direction_agreement: crowd.min_batch_direction_agreement,
        },
        simulation: MonteCarloSimulationConfig {
            path_count: crowd.monte_carlo_paths,
            batch_count: crowd.monte_carlo_batches,
            step_secs: crowd.monte_carlo_step_secs,
            advice_threshold: crowd.monte_carlo_advice_threshold,
        },
    }
}

pub(super) fn probability_market_transmission(
    primary: &ContractCandidate,
    estimate: &MonteCarloEstimateV1,
) -> bool {
    let Some(price_change_bps) = primary.features.price_change_60s_bps else {
        return false;
    };
    match (estimate.p_up, estimate.p_down) {
        (Some(up), Some(down)) if up > down => price_change_bps > 0.0,
        (Some(up), Some(down)) if down > up => price_change_bps < 0.0,
        _ => false,
    }
}
