use anyhow::{ensure, Context};
use trading_core::{
    path_risk_v2_features::{build_path_risk_v2_observation_features, PathRiskV2TradeV1},
    path_structure::{PathStructureObservationV1, PathStructurePhaseV1, PATH_STRUCTURE_SCHEMA_V1},
};

#[derive(Debug, Clone)]
pub struct PathStructureFreezeInputV1 {
    pub event_id: String,
    pub phase: PathStructurePhaseV1,
    pub window_start_ms: i64,
    pub target_settlement_ms: i64,
    pub observation_time_ms: i64,
    pub strike_price: f64,
    pub path_upper_bps: [f64; 3],
    pub path_lower_bps: [f64; 3],
    pub path_predicted_scale_bps: f64,
    pub volatility_regime: String,
    pub pricing_source_identity: String,
    pub path_source_identity: String,
    pub source_as_of_ms: i64,
    pub source_sequence_continuous: bool,
    pub source_coverage_ratio: f64,
    pub config_hash: String,
    pub max_observation_age_ms: i64,
    pub trades: Vec<PathRiskV2TradeV1>,
    pub frozen_m2: Option<PathStructureObservationV1>,
}

pub fn build_path_structure_observation(
    input: PathStructureFreezeInputV1,
) -> anyhow::Result<PathStructureObservationV1> {
    let scheduled_ms = input.window_start_ms + input.phase.elapsed_ms();
    ensure!(
        input.observation_time_ms == scheduled_ms
            && input.target_settlement_ms == input.window_start_ms + 600_000
            && input.source_as_of_ms <= scheduled_ms,
        "path structure freeze timing is invalid"
    );
    let features = build_path_risk_v2_observation_features(
        &input.trades,
        scheduled_ms,
        input.max_observation_age_ms,
    )?;
    let selected = input
        .trades
        .iter()
        .filter(|trade| {
            trade.timestamp_ms >= features.source_coverage_start_ms
                && trade.timestamp_ms <= features.observation_time_ms
        })
        .collect::<Vec<_>>();
    let (buy, sell) = selected.iter().fold((0.0, 0.0), |(buy, sell), trade| {
        let notional = trade.price * trade.quantity;
        if trade.aggressive_buy {
            (buy + notional, sell)
        } else {
            (buy, sell + notional)
        }
    });
    let largest_trade_signed_notional = selected
        .iter()
        .map(|trade| {
            let notional = trade.price * trade.quantity;
            if trade.aggressive_buy {
                notional
            } else {
                -notional
            }
        })
        .max_by(|left, right| left.abs().total_cmp(&right.abs()))
        .unwrap_or(0.0);
    let consecutive_trade_direction = selected
        .last()
        .map(|last| {
            let side = last.aggressive_buy;
            let run = selected
                .iter()
                .rev()
                .take_while(|trade| trade.aggressive_buy == side)
                .count() as i32;
            if side {
                run
            } else {
                -run
            }
        })
        .unwrap_or(0);
    let long = features
        .variation_by_horizon_secs
        .get(&180)
        .and_then(Option::as_ref)
        .context("path structure 180-second variation is missing")?;
    let total = buy + sell;
    let imbalance = if total > 0.0 {
        (buy - sell) / total
    } else {
        0.0
    };
    let signed_distance_to_strike_bps =
        (features.current_price / input.strike_price - 1.0) * 10_000.0;
    let (price_delta, flow_delta, scale_delta) = phase_deltas(&input, &features, imbalance)?;
    let observation = PathStructureObservationV1 {
        schema_version: PATH_STRUCTURE_SCHEMA_V1.into(),
        event_id: input.event_id,
        phase: input.phase,
        window_start_ms: input.window_start_ms,
        target_settlement_ms: input.target_settlement_ms,
        observation_time_ms: input.observation_time_ms,
        strike_price: input.strike_price,
        current_price: features.current_price,
        signed_distance_to_strike_bps,
        price_change_10s_bps: features.price_change_bps.get(&10).copied(),
        price_change_30s_bps: features.price_change_bps.get(&30).copied(),
        price_change_60s_bps: features.price_change_bps.get(&60).copied(),
        price_change_120s_bps: price_change_at(&selected, features.current_price, 120_000),
        realized_volatility_bps: long.realized_variance.sqrt() * 10_000.0,
        jump_variation_bps: long.jump_variation.sqrt() * 10_000.0,
        aggressive_buy_notional: buy,
        aggressive_sell_notional: sell,
        aggressive_trade_imbalance: imbalance,
        trade_count: selected.len(),
        trade_arrival_intensity: features.trade_arrival_intensity_180s,
        consecutive_trade_direction,
        largest_trade_signed_notional,
        path_upper_bps: input.path_upper_bps,
        path_lower_bps: input.path_lower_bps,
        path_predicted_scale_bps: input.path_predicted_scale_bps,
        volatility_regime: input.volatility_regime,
        m2_to_current_price_change_bps: price_delta,
        m2_to_current_flow_change: flow_delta,
        m2_to_current_scale_change_bps: scale_delta,
        pricing_source_identity: input.pricing_source_identity,
        path_source_identity: input.path_source_identity,
        source_as_of_ms: features.observation_time_ms,
        source_age_ms: scheduled_ms - features.observation_time_ms,
        source_sequence_continuous: input.source_sequence_continuous,
        source_coverage_ratio: input.source_coverage_ratio,
        withheld_features: vec!["liquidity_wall_v2".into()],
        config_hash: input.config_hash,
        actionable: false,
    };
    observation.validate()?;
    Ok(observation)
}

fn phase_deltas(
    input: &PathStructureFreezeInputV1,
    features: &trading_core::path_risk_v2_features::PathRiskV2ObservationFeaturesV1,
    imbalance: f64,
) -> anyhow::Result<(Option<f64>, Option<f64>, Option<f64>)> {
    if input.phase == PathStructurePhaseV1::M2 {
        ensure!(
            input.frozen_m2.is_none(),
            "M2 freeze cannot contain frozen M2 input"
        );
        return Ok((None, None, None));
    }
    let m2 = input
        .frozen_m2
        .as_ref()
        .context("M3 freeze requires frozen M2")?;
    m2.validate()?;
    ensure!(
        m2.phase == PathStructurePhaseV1::M2
            && m2.window_start_ms == input.window_start_ms
            && m2.target_settlement_ms == input.target_settlement_ms,
        "M3 frozen M2 identity mismatch"
    );
    Ok((
        Some((features.current_price / m2.current_price - 1.0) * 10_000.0),
        Some(imbalance - m2.aggressive_trade_imbalance),
        Some(input.path_predicted_scale_bps - m2.path_predicted_scale_bps),
    ))
}

fn price_change_at(
    selected: &[&PathRiskV2TradeV1],
    current_price: f64,
    horizon_ms: i64,
) -> Option<f64> {
    let end = selected.last()?.timestamp_ms;
    let base = selected
        .iter()
        .find(|trade| trade.timestamp_ms >= end - horizon_ms)?;
    Some((current_price / base.price - 1.0) * 10_000.0)
}
