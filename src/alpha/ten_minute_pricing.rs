use serde::{Deserialize, Serialize};

use crate::{
    alpha::ten_minute_fair_value::{FrozenTenMinuteFairModel, predict_fair_probability},
    event_contract::EventContractPayoff,
    features::ten_minute_model::build_ten_minute_model_input,
    liquidity::{
        domain::types::{DataConfidence, DepthPressure, FlowWindowSummary, MultiWindowFlowState},
        service::contracts::LiquidityApiSnapshotV1,
    },
    types::{CvdTrend, TenMinuteBaseFeaturesV1},
};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct TenMinuteOrderBookFeaturesV1 {
    pub schema_version: String,
    pub generated_at_ms: i64,
    pub ready: bool,
    pub blockers: Vec<String>,
    pub execution_grade: bool,
    pub max_latency_ms: Option<i64>,
    pub orderbook_age_ms: Option<i64>,
    pub spread_bps: Option<f64>,
    pub microprice_offset_bps: Option<f64>,
    pub depth_imbalance_l1: Option<f64>,
    pub depth_imbalance_l5: Option<f64>,
    pub depth_imbalance_l10: Option<f64>,
    pub mlofi_l1: Option<f64>,
    pub mlofi_l5: Option<f64>,
    pub mlofi_l10: Option<f64>,
    pub cancel_execute_imbalance: Option<f64>,
    pub vacuum_score: Option<f64>,
    pub flow_imbalance_10s: Option<f64>,
    pub flow_imbalance_30s: Option<f64>,
    pub flow_imbalance_60s: Option<f64>,
    pub flow_imbalance_180s: Option<f64>,
    pub flow_imbalance_300s: Option<f64>,
    pub flow_imbalance_600s: Option<f64>,
    pub impact_efficiency_10s: Option<f64>,
    pub impact_efficiency_60s: Option<f64>,
    pub impact_efficiency_600s: Option<f64>,
    pub flow_decay_score: Option<f64>,
    pub flow_state: Option<MultiWindowFlowState>,
    pub cvd_trend: Option<CvdTrend>,
    pub depth_pressure: Option<DepthPressure>,
    pub absorption_score: Option<f64>,
    pub refill_score: Option<f64>,
    pub liquidation_impulse_usdt: Option<f64>,
}

impl Default for TenMinuteOrderBookFeaturesV1 {
    fn default() -> Self {
        Self {
            schema_version: "ten_minute_orderbook.v1".to_string(),
            generated_at_ms: 0,
            ready: false,
            blockers: vec!["not_built".to_string()],
            execution_grade: false,
            max_latency_ms: None,
            orderbook_age_ms: None,
            spread_bps: None,
            microprice_offset_bps: None,
            depth_imbalance_l1: None,
            depth_imbalance_l5: None,
            depth_imbalance_l10: None,
            mlofi_l1: None,
            mlofi_l5: None,
            mlofi_l10: None,
            cancel_execute_imbalance: None,
            vacuum_score: None,
            flow_imbalance_10s: None,
            flow_imbalance_30s: None,
            flow_imbalance_60s: None,
            flow_imbalance_180s: None,
            flow_imbalance_300s: None,
            flow_imbalance_600s: None,
            impact_efficiency_10s: None,
            impact_efficiency_60s: None,
            impact_efficiency_600s: None,
            flow_decay_score: None,
            flow_state: None,
            cvd_trend: None,
            depth_pressure: None,
            absorption_score: None,
            refill_score: None,
            liquidation_impulse_usdt: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct TenMinuteCrossMarketFeaturesV1 {
    pub schema_version: String,
    pub generated_at_ms: i64,
    pub ready: bool,
    pub blockers: Vec<String>,
    pub source_market_key: String,
    pub source_contract_horizon_secs: Option<u64>,
    pub source_contract_start_time_ms: Option<i64>,
    pub source_contract_end_time_ms: Option<i64>,
    pub window_start_alignment_ms: Option<i64>,
    pub settlement_alignment_ms: Option<i64>,
    pub market_up_probability: Option<f64>,
    pub calibrated_up_probability: Option<f64>,
    pub probability_change_10s: Option<f64>,
    pub probability_change_30s: Option<f64>,
    pub spread: Option<f64>,
    pub quote_age_ms: Option<i64>,
    pub remaining_secs: Option<i64>,
    pub nearest_upper_target_probability: Option<f64>,
    pub nearest_lower_target_probability: Option<f64>,
}

impl Default for TenMinuteCrossMarketFeaturesV1 {
    fn default() -> Self {
        Self {
            schema_version: "ten_minute_cross_market.v1".to_string(),
            generated_at_ms: 0,
            ready: false,
            blockers: vec!["cross_market_not_built".to_string()],
            source_market_key: String::new(),
            source_contract_horizon_secs: None,
            source_contract_start_time_ms: None,
            source_contract_end_time_ms: None,
            window_start_alignment_ms: None,
            settlement_alignment_ms: None,
            market_up_probability: None,
            calibrated_up_probability: None,
            probability_change_10s: None,
            probability_change_30s: None,
            spread: None,
            quote_age_ms: None,
            remaining_secs: None,
            nearest_upper_target_probability: None,
            nearest_lower_target_probability: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct TenMinutePricingContextV1 {
    pub schema_version: String,
    pub generated_at_ms: i64,
    pub base: TenMinuteBaseFeaturesV1,
    pub order_book: TenMinuteOrderBookFeaturesV1,
    pub cross_market: TenMinuteCrossMarketFeaturesV1,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct TenMinutePricingEstimateV1 {
    pub schema_version: String,
    pub model_version: String,
    pub generated_at_ms: i64,
    pub ready: bool,
    pub calibrated: bool,
    pub shadow_actionable: bool,
    pub raw_structural_up_probability: Option<f64>,
    pub raw_structural_down_probability: Option<f64>,
    pub fair_up_probability: Option<f64>,
    pub fair_down_probability: Option<f64>,
    pub fair_up_expectancy_r: Option<f64>,
    pub fair_down_expectancy_r: Option<f64>,
    pub up_probability: Option<f64>,
    pub down_probability: Option<f64>,
    pub up_expectancy_r: Option<f64>,
    pub down_expectancy_r: Option<f64>,
    pub uncertainty: Option<f64>,
    pub blockers: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct BinanceTenMinuteProbabilityV1 {
    pub raw_up_probability: Option<f64>,
    pub fair_up_probability: Option<f64>,
    pub ready: bool,
    pub model_version: Option<String>,
    pub trained_through_ms: Option<i64>,
    pub blockers: Vec<String>,
}

pub fn estimate_structural_probability(
    context: &TenMinutePricingContextV1,
) -> TenMinutePricingEstimateV1 {
    estimate_pricing_probability(context, None, None)
}

pub fn estimate_pricing_probability(
    context: &TenMinutePricingContextV1,
    fair_model: Option<&FrozenTenMinuteFairModel>,
    expected_protocol_hash: Option<&str>,
) -> TenMinutePricingEstimateV1 {
    let mut blockers = context.base.blockers.clone();
    let z = context.base.z_to_strike.filter(|value| value.is_finite());
    if !context.base.ready && blockers.is_empty() {
        blockers.push("ten_minute_base_not_ready".to_string());
    }
    if z.is_none()
        && !blockers
            .iter()
            .any(|value| value == "z_to_strike_unavailable")
    {
        blockers.push("z_to_strike_unavailable".to_string());
    }
    if context.base.remaining_secs <= 0 {
        blockers.push("event_window_expired".to_string());
    }
    blockers.sort();
    blockers.dedup();

    let raw_structural_up_probability = if context.base.ready && context.base.remaining_secs > 0 {
        z.map(structural_up_probability_from_z)
    } else {
        None
    };
    let raw_structural_down_probability =
        raw_structural_up_probability.map(|probability| 1.0 - probability);
    let fair_prediction = fair_model.and_then(|model| {
        let Some(expected_protocol_hash) = expected_protocol_hash else {
            blockers.push("fair_model_protocol_unverified".to_string());
            return None;
        };
        if model.protocol_hash != expected_protocol_hash {
            blockers.push("fair_model_protocol_mismatch".to_string());
            return None;
        }
        let input = build_ten_minute_model_input(context);
        match predict_fair_probability(model, &input) {
            Ok(prediction) => Some((model, prediction)),
            Err(error) => {
                blockers.push(format!("fair_model_rejected:{error}"));
                None
            }
        }
    });
    let fair_up_probability = fair_prediction
        .as_ref()
        .map(|(_, prediction)| prediction.up_probability);
    let fair_down_probability = fair_prediction
        .as_ref()
        .map(|(_, prediction)| prediction.down_probability);
    let up_probability = fair_up_probability.or(raw_structural_up_probability);
    let down_probability = fair_down_probability.or(raw_structural_down_probability);
    let payoff = EventContractPayoff::standard();
    let calibrated = fair_prediction.is_some();
    let shadow_actionable = fair_prediction
        .as_ref()
        .is_some_and(|(_, prediction)| prediction.shadow_actionable);
    let model_version = fair_prediction
        .as_ref()
        .map(|(model, _)| model.model_version.clone())
        .unwrap_or_else(|| "ten_minute_structural.v1".to_string());

    TenMinutePricingEstimateV1 {
        schema_version: "ten_minute_pricing_estimate.v1".to_string(),
        model_version,
        generated_at_ms: context.generated_at_ms,
        ready: up_probability.is_some(),
        calibrated,
        shadow_actionable,
        raw_structural_up_probability,
        raw_structural_down_probability,
        fair_up_probability,
        fair_down_probability,
        fair_up_expectancy_r: fair_up_probability
            .map(|probability| payoff.expectancy_r(probability)),
        fair_down_expectancy_r: fair_down_probability
            .map(|probability| payoff.expectancy_r(probability)),
        up_expectancy_r: up_probability.map(|probability| payoff.expectancy_r(probability)),
        down_expectancy_r: down_probability.map(|probability| payoff.expectancy_r(probability)),
        up_probability,
        down_probability,
        uncertainty: None,
        blockers,
    }
}

pub fn build_binance_ten_minute_probability(
    context: &TenMinutePricingContextV1,
    fair_model: Option<&FrozenTenMinuteFairModel>,
    expected_protocol_hash: &str,
    drift_blocked: bool,
) -> BinanceTenMinuteProbabilityV1 {
    let raw_up_probability = if context.base.ready && context.base.remaining_secs > 0 {
        context
            .base
            .z_to_strike
            .filter(|value| value.is_finite())
            .map(structural_up_probability_from_z)
    } else {
        None
    };
    let model_version = fair_model.map(|model| model.model_version.clone());
    let trained_through_ms = fair_model.map(|model| model.trained_through_ms);
    let mut blockers = Vec::new();
    let mut fair_up_probability = None;

    let Some(model) = fair_model else {
        blockers.push("fair_model_missing".to_string());
        return BinanceTenMinuteProbabilityV1 {
            raw_up_probability,
            fair_up_probability,
            ready: false,
            model_version,
            trained_through_ms,
            blockers,
        };
    };
    if drift_blocked {
        blockers.push("model_drifted".to_string());
    }
    if model.protocol_hash != expected_protocol_hash {
        blockers.push("protocol_mismatch".to_string());
    }
    if !model.shadow_actionable {
        blockers.push("fair_model_not_future_validated".to_string());
    }
    if model.trained_through_ms >= context.generated_at_ms {
        blockers.push("model_not_prior".to_string());
    }
    if model
        .feature_specs
        .iter()
        .any(|feature| !feature.feature().is_binance_only())
    {
        blockers.push("non_binance_feature".to_string());
    }
    if blockers.is_empty() {
        let input = build_ten_minute_model_input(context);
        match predict_fair_probability(model, &input) {
            Ok(prediction) => {
                fair_up_probability = Some(prediction.up_probability);
                if !prediction.shadow_actionable {
                    blockers.push("sample_phase_not_future_validated".to_string());
                }
            }
            Err(error) => blockers.push(format!("fair_model_rejected:{error}")),
        }
    }
    blockers.sort();
    blockers.dedup();
    BinanceTenMinuteProbabilityV1 {
        raw_up_probability,
        fair_up_probability,
        ready: fair_up_probability.is_some() && blockers.is_empty(),
        model_version,
        trained_through_ms,
        blockers,
    }
}

pub fn structural_up_probability_from_z(value: f64) -> f64 {
    if value == 0.0 {
        return 0.5;
    }
    let x = value.abs();
    let t = 1.0 / (1.0 + 0.231_641_9 * x);
    let polynomial = t
        * (0.319_381_530
            + t * (-0.356_563_782
                + t * (1.781_477_937 + t * (-1.821_255_978 + t * 1.330_274_429))));
    let density = (-0.5 * x * x).exp() / (2.0 * std::f64::consts::PI).sqrt();
    let positive = 1.0 - density * polynomial;
    if value > 0.0 {
        positive.clamp(0.0, 1.0)
    } else {
        (1.0 - positive).clamp(0.0, 1.0)
    }
}

pub fn project_order_book_features(
    snapshot: &LiquidityApiSnapshotV1,
) -> TenMinuteOrderBookFeaturesV1 {
    let payload = &snapshot.snapshot;
    let monitor = payload
        .monitor
        .as_ref()
        .or(payload.liquidity_map.monitor.as_ref());
    let orderbook = payload.liquidity_map.orderbook_summary.as_ref();
    let trade_flow = monitor.and_then(|monitor| monitor.trade_flow.as_ref());
    let execution_grade = payload.is_execution_grade && payload.latency.is_execution_grade;
    let mut blockers = Vec::new();
    if !execution_grade {
        blockers.push("order_book_not_execution_grade".to_string());
    }
    if payload.data_confidence != DataConfidence::High {
        blockers.push("order_book_confidence_not_high".to_string());
    }
    if orderbook.is_none() {
        blockers.push("order_book_summary_unavailable".to_string());
    }
    if trade_flow.is_none() {
        blockers.push("multi_window_flow_unavailable".to_string());
    }

    let microprice_offset_bps = orderbook.and_then(|book| {
        let bid = book.best_bid?;
        let ask = book.best_ask?;
        let total_qty = book.visible_bid_quantity + book.visible_ask_quantity;
        if bid <= 0.0 || ask <= 0.0 || ask < bid || total_qty <= f64::EPSILON {
            return None;
        }
        let mid = (bid + ask) / 2.0;
        let microprice =
            (ask * book.visible_bid_quantity + bid * book.visible_ask_quantity) / total_qty;
        Some((microprice / mid).ln() * 10_000.0)
    });
    let depth_imbalance_l1 = orderbook.and_then(|book| {
        normalized_imbalance(book.visible_bid_quantity, book.visible_ask_quantity)
    });
    let depth_imbalance_l5 =
        monitor.and_then(|monitor| depth_band_imbalance(&monitor.depth_bands, 5.0));
    let depth_imbalance_l10 =
        monitor.and_then(|monitor| depth_band_imbalance(&monitor.depth_bands, 10.0));
    let flow_window = |secs| {
        trade_flow.and_then(|flow| {
            flow.flow_windows
                .iter()
                .find(|window| window.window_secs == secs)
        })
    };
    let walls = monitor
        .map(|monitor| monitor.wall_events.as_slice())
        .unwrap_or(&[]);
    let absorption_score = walls
        .iter()
        .map(|wall| wall.absorption_score as f64 / 100.0)
        .max_by(f64::total_cmp)
        .or_else(|| {
            trade_flow.and_then(|flow| {
                matches!(
                    flow.multi_window_flow_state,
                    MultiWindowFlowState::AbsorbedFlow | MultiWindowFlowState::AbsorptionConfirmed
                )
                .then_some(1.0)
            })
        });
    let refill_score = walls
        .iter()
        .map(|wall| wall.refill_ratio)
        .filter(|value| value.is_finite())
        .max_by(f64::total_cmp);

    TenMinuteOrderBookFeaturesV1 {
        schema_version: "ten_minute_orderbook.v1".to_string(),
        generated_at_ms: snapshot.generated_at.timestamp_millis(),
        ready: blockers.is_empty(),
        blockers,
        execution_grade,
        max_latency_ms: payload.latency.max_total_latency_ms,
        orderbook_age_ms: payload.latency.max_orderbook_age_ms,
        spread_bps: orderbook.and_then(|book| book.spread_bps),
        microprice_offset_bps,
        depth_imbalance_l1,
        depth_imbalance_l5,
        depth_imbalance_l10,
        mlofi_l1: None,
        mlofi_l5: None,
        mlofi_l10: None,
        cancel_execute_imbalance: None,
        vacuum_score: None,
        flow_imbalance_10s: flow_window(10).and_then(signed_flow_imbalance),
        flow_imbalance_30s: flow_window(30).and_then(signed_flow_imbalance),
        flow_imbalance_60s: flow_window(60).and_then(signed_flow_imbalance),
        flow_imbalance_180s: flow_window(180).and_then(signed_flow_imbalance),
        flow_imbalance_300s: flow_window(300).and_then(signed_flow_imbalance),
        flow_imbalance_600s: flow_window(600).and_then(signed_flow_imbalance),
        impact_efficiency_10s: flow_window(10).and_then(|window| window.impact_efficiency),
        impact_efficiency_60s: flow_window(60).and_then(|window| window.impact_efficiency),
        impact_efficiency_600s: flow_window(600).and_then(|window| window.impact_efficiency),
        flow_decay_score: trade_flow.map(|flow| flow.flow_decay_score),
        flow_state: trade_flow.map(|flow| flow.multi_window_flow_state),
        cvd_trend: trade_flow.map(|flow| flow.cvd_trend),
        depth_pressure: monitor.map(|monitor| monitor.depth_pressure),
        absorption_score,
        refill_score,
        liquidation_impulse_usdt: monitor
            .and_then(|monitor| monitor.liquidation_flow.as_ref())
            .map(|flow| flow.window_10m.net_long_minus_short_usdt),
    }
}

fn signed_flow_imbalance(window: &FlowWindowSummary) -> Option<f64> {
    let total = window.buy_qty + window.sell_qty;
    (total > f64::EPSILON).then_some(window.net_qty / total)
}

fn normalized_imbalance(bid: f64, ask: f64) -> Option<f64> {
    let total = bid + ask;
    (bid.is_finite() && ask.is_finite() && total > f64::EPSILON).then_some((bid - ask) / total)
}

fn depth_band_imbalance(
    bands: &[crate::liquidity::domain::types::DepthBandTrend],
    target_bps: f64,
) -> Option<f64> {
    let band = bands.iter().min_by(|left, right| {
        (left.band_bps - target_bps)
            .abs()
            .total_cmp(&(right.band_bps - target_bps).abs())
    })?;
    normalized_imbalance(band.bid_notional_usdt, band.ask_notional_usdt)
}

#[cfg(test)]
mod tests {
    use chrono::Utc;

    use super::{
        BinanceTenMinuteProbabilityV1, TenMinuteCrossMarketFeaturesV1, TenMinutePricingContextV1,
        build_binance_ten_minute_probability, estimate_pricing_probability,
        estimate_structural_probability, project_order_book_features,
    };
    use crate::alpha::{FairModelTrainingSummary, FrozenGamFeature, FrozenTenMinuteFairModel};
    use crate::features::ten_minute_model::TenMinuteModelFeature;
    use crate::liquidity::{
        domain::types::{
            AbsorptionSignal, CurrentPriceSource, DataConfidence, DepthBandTrend, DepthPressure,
            FlowWindowSummary, LiquidationFlowSummary, LiquidationWindowFlow, LiquidityMap,
            LiquiditySide, LiquidityStatus, MonitorSnapshot, MultiWindowFlowState,
            OrderBookDepthLevel, OrderBookStatus, OrderBookSummary, PriceVolumeRelation, SpoofRisk,
            TradeFlowSummary, TradeWindowFlow, WallEventSummary, WallQuality,
        },
        service::contracts::{
            HighSignalDisplayMode, LiquidityApiSnapshotV1, LiquidityLatencySnapshot,
            LiquiditySnapshotPayloadV1, MarketClockSnapshot,
        },
    };
    use crate::types::TenMinuteBaseFeaturesV1;

    fn flow() -> TradeFlowSummary {
        TradeFlowSummary {
            price_change_10s_bps: Some(2.0),
            price_change_60s_bps: Some(4.0),
            realized_volatility_60s_bps: None,
            realized_volatility_180s_bps: None,
            realized_volatility_600s_bps: None,
            realized_volatility: Default::default(),
            window_10s: TradeWindowFlow {
                aggressive_buy_qty: 8.0,
                aggressive_sell_qty: 2.0,
                net_qty: 6.0,
            },
            window_60s: TradeWindowFlow {
                aggressive_buy_qty: 30.0,
                aggressive_sell_qty: 10.0,
                net_qty: 20.0,
            },
            cvd_delta_10s: 6.0,
            cvd_delta_60s: 20.0,
            cvd_trend: crate::types::CvdTrend::Up,
            price_volume_relation: PriceVolumeRelation::Consistent,
            flow_windows: vec![
                FlowWindowSummary::new(10, 1.0, 8.0, 2.0, Some(2.0)),
                FlowWindowSummary::new(60, 0.7, 30.0, 10.0, Some(4.0)),
                FlowWindowSummary::new(600, 0.2, 100.0, 80.0, Some(5.0)),
            ],
            flow_decay_score: 0.72,
            multi_window_flow_state: MultiWindowFlowState::AbsorptionConfirmed,
        }
    }

    fn api_snapshot(execution_grade: bool) -> LiquidityApiSnapshotV1 {
        let now = Utc::now();
        let orderbook = OrderBookSummary {
            last_update_id: 1,
            best_bid: Some(99.0),
            best_ask: Some(101.0),
            spread: Some(2.0),
            spread_bps: Some(200.0),
            visible_bid_notional_usdt: 10_000.0,
            visible_ask_notional_usdt: 6_000.0,
            visible_bid_quantity: 20.0,
            visible_ask_quantity: 10.0,
            visible_bid_levels: 5,
            visible_ask_levels: 5,
            top_bids: vec![OrderBookDepthLevel {
                price: 99.0,
                quantity: 20.0,
                notional_usdt: 1_980.0,
                distance_bps: 100.0,
            }],
            top_asks: vec![OrderBookDepthLevel {
                price: 101.0,
                quantity: 10.0,
                notional_usdt: 1_010.0,
                distance_bps: 100.0,
            }],
        };
        let monitor = MonitorSnapshot {
            data_confidence: DataConfidence::High,
            orderbook_age_ms: Some(80),
            trade_flow: Some(flow()),
            tick_volume_profile: None,
            volume_profiles: Vec::new(),
            liquidation_flow: Some(LiquidationFlowSummary {
                window_1m: LiquidationWindowFlow::default(),
                window_5m: LiquidationWindowFlow::default(),
                window_10m: LiquidationWindowFlow {
                    long_liq_usdt: 1_000_000.0,
                    short_liq_usdt: 250_000.0,
                    net_long_minus_short_usdt: 750_000.0,
                    event_count: 4,
                },
                largest_liq_usdt_5m: 500_000.0,
                largest_liq_usdt_10m: 1_000_000.0,
                last_side: Some("LONG".to_string()),
                last_notional_usdt: Some(1_000_000.0),
                last_age_ms: Some(100),
            }),
            estimated_liquidation_map: None,
            retail_crowding: None,
            depth_bands: vec![
                DepthBandTrend {
                    band_bps: 5.0,
                    bid_notional_usdt: 8_000.0,
                    ask_notional_usdt: 4_000.0,
                    bid_change_pct_30s: Some(0.2),
                    ask_change_pct_30s: Some(-0.1),
                },
                DepthBandTrend {
                    band_bps: 10.0,
                    bid_notional_usdt: 12_000.0,
                    ask_notional_usdt: 8_000.0,
                    bid_change_pct_30s: Some(0.1),
                    ask_change_pct_30s: Some(0.0),
                },
            ],
            depth_pressure: DepthPressure::BuyStrengthening,
            wall_events: vec![WallEventSummary {
                price: 99.0,
                side: LiquiditySide::Below,
                notional_usdt: 2_000_000.0,
                persistence_secs: 40,
                reliable: true,
                quality: WallQuality::Absorbing,
                spoof_risk: SpoofRisk::Low,
                absorption_signal: AbsorptionSignal::Strong,
                spoof_score: 5,
                absorption_score: 85,
                trade_confirmation_qty: 20.0,
                refill_ratio: 0.8,
                reasons: Vec::new(),
            }],
        };
        let map = LiquidityMap {
            status: LiquidityStatus::Ready,
            orderbook_status: OrderBookStatus::Ready,
            current_price: 100.0,
            current_price_source: CurrentPriceSource::AggTradeLast,
            range_high: None,
            range_low: None,
            window_open: 100.0,
            window_high: None,
            window_low: None,
            orderbook_summary: Some(orderbook),
            above: Vec::new(),
            below: Vec::new(),
            structure_profiles: Vec::new(),
            monitor: Some(monitor.clone()),
        };
        LiquidityApiSnapshotV1 {
            schema_version: "v1".to_string(),
            generated_at: now,
            symbol: "BTCUSDT".to_string(),
            refresh_ms: 500,
            snapshot: LiquiditySnapshotPayloadV1 {
                liquidity_map: map,
                monitor: Some(monitor),
                high_signal: None,
                pinned_high_signal: None,
                high_signal_display_mode: HighSignalDisplayMode::None,
                orderbook_status: OrderBookStatus::Ready,
                data_confidence: DataConfidence::High,
                latency: LiquidityLatencySnapshot {
                    depth: None,
                    agg_trade: None,
                    book_ticker: None,
                    freshest: None,
                    max_total_latency_ms: Some(90),
                    max_orderbook_age_ms: Some(80),
                    is_execution_grade: execution_grade,
                },
                market_clock: MarketClockSnapshot {
                    latest_exchange_event_time: Some(now),
                    latest_transaction_time: Some(now),
                    latest_local_received_at: Some(now),
                    engine_processed_at: now,
                    emitted_at: now,
                },
                recent_agg_trades: Vec::new(),
                depth_behavior: None,
                open_interest: crate::open_interest::OpenInterestSnapshotV1::default(),
                signal_age_ms: Some(20),
                is_execution_grade: execution_grade,
            },
        }
    }

    #[test]
    fn projects_continuous_order_book_pricing_features() {
        let projected = project_order_book_features(&api_snapshot(true));

        assert_eq!(projected.schema_version, "ten_minute_orderbook.v1");
        assert!(projected.ready);
        assert!(projected.microprice_offset_bps.unwrap() > 30.0);
        assert!((projected.depth_imbalance_l1.unwrap() - 1.0 / 3.0).abs() < 1e-9);
        assert!(projected.depth_imbalance_l5.unwrap() > 0.0);
        assert_eq!(projected.flow_imbalance_10s, Some(0.6));
        assert_eq!(projected.flow_decay_score, Some(0.72));
        assert_eq!(projected.absorption_score, Some(0.85));
        assert_eq!(projected.refill_score, Some(0.8));
        assert_eq!(projected.liquidation_impulse_usdt, Some(750_000.0));
    }

    #[test]
    fn unavailable_event_features_remain_none_instead_of_fake_zero() {
        let projected = project_order_book_features(&api_snapshot(true));

        assert_eq!(projected.mlofi_l1, None);
        assert_eq!(projected.mlofi_l5, None);
        assert_eq!(projected.mlofi_l10, None);
        assert_eq!(projected.cancel_execute_imbalance, None);
        assert_eq!(projected.vacuum_score, None);
    }

    #[test]
    fn non_execution_grade_snapshot_is_blocked() {
        let projected = project_order_book_features(&api_snapshot(false));

        assert!(!projected.ready);
        assert!(
            projected
                .blockers
                .iter()
                .any(|blocker| blocker == "order_book_not_execution_grade")
        );
    }

    fn pricing_context(z_to_strike: f64) -> TenMinutePricingContextV1 {
        let mut base = TenMinuteBaseFeaturesV1::default();
        base.ready = true;
        base.blockers.clear();
        base.remaining_secs = 300;
        base.distance_to_strike_bps = Some(z_to_strike * 20.0);
        base.remaining_volatility_bps = Some(20.0);
        base.z_to_strike = Some(z_to_strike);
        let mut order_book = super::TenMinuteOrderBookFeaturesV1::default();
        order_book.ready = true;
        order_book.blockers.clear();
        order_book.execution_grade = true;
        TenMinutePricingContextV1 {
            schema_version: "ten_minute_pricing_context.v1".to_string(),
            generated_at_ms: 1,
            base,
            order_book,
            cross_market: TenMinuteCrossMarketFeaturesV1::default(),
        }
    }

    fn fair_model(trained_through_ms: i64, protocol_hash: &str) -> FrozenTenMinuteFairModel {
        FrozenTenMinuteFairModel {
            schema_version: "ten-minute-fair-model.v2".to_string(),
            model_version: "binance-test".to_string(),
            protocol_hash: protocol_hash.to_string(),
            trained_through_ms,
            feature_specs: vec![FrozenGamFeature::Numeric {
                feature: TenMinuteModelFeature::ZToStrike,
                median: 0.0,
                scale: 1.0,
                knots: Vec::new(),
            }],
            coefficients: vec![0.0, 1.0, 0.0],
            platt_intercept: 0.0,
            platt_slope: 1.0,
            training_summary: Default::default(),
            actionable_sample_minutes: vec![0],
            shadow_actionable: true,
        }
    }

    #[test]
    fn raw_structural_probability_is_diagnostic_not_binance_ready() {
        let context = pricing_context(1.0);
        let probability = build_binance_ten_minute_probability(&context, None, "binance-v1", false);

        assert!(probability.raw_up_probability.is_some());
        assert!(probability.fair_up_probability.is_none());
        assert!(!probability.ready);
        assert!(
            probability
                .blockers
                .contains(&"fair_model_missing".to_string())
        );
    }

    #[test]
    fn binance_probability_requires_prior_matching_non_drifted_model() {
        let mut context = pricing_context(1.0);
        context.generated_at_ms = 2_000;
        let valid = build_binance_ten_minute_probability(
            &context,
            Some(&fair_model(1_000, "binance-v1")),
            "binance-v1",
            false,
        );
        assert!(valid.ready);
        assert!(valid.fair_up_probability.is_some());

        let mut wrong_phase = fair_model(1_000, "binance-v1");
        wrong_phase.actionable_sample_minutes = vec![3];
        let wrong_phase_probability =
            build_binance_ten_minute_probability(&context, Some(&wrong_phase), "binance-v1", false);
        assert!(!wrong_phase_probability.ready);
        assert!(wrong_phase_probability.fair_up_probability.is_some());
        assert!(
            wrong_phase_probability
                .blockers
                .iter()
                .any(|item| item == "sample_phase_not_future_validated")
        );

        let mut unvalidated = fair_model(1_000, "binance-v1");
        unvalidated.shadow_actionable = false;
        let unvalidated_probability =
            build_binance_ten_minute_probability(&context, Some(&unvalidated), "binance-v1", false);
        assert!(!unvalidated_probability.ready);
        assert!(
            unvalidated_probability
                .blockers
                .iter()
                .any(|item| item == "fair_model_not_future_validated")
        );

        let future = build_binance_ten_minute_probability(
            &context,
            Some(&fair_model(2_000, "binance-v1")),
            "binance-v1",
            false,
        );
        assert!(!future.ready);
        assert!(future.blockers.iter().any(|item| item == "model_not_prior"));

        let mismatch = build_binance_ten_minute_probability(
            &context,
            Some(&fair_model(1_000, "other")),
            "binance-v1",
            false,
        );
        assert!(!mismatch.ready);
        assert!(
            mismatch
                .blockers
                .iter()
                .any(|item| item == "protocol_mismatch")
        );

        let drifted = build_binance_ten_minute_probability(
            &context,
            Some(&fair_model(1_000, "binance-v1")),
            "binance-v1",
            true,
        );
        assert!(!drifted.ready);
        assert!(drifted.blockers.iter().any(|item| item == "model_drifted"));
    }

    #[test]
    fn cross_market_feature_in_fair_model_is_rejected_by_binance_channel() {
        let mut context = pricing_context(1.0);
        context.generated_at_ms = 2_000;
        let mut contaminated = fair_model(1_000, "binance-v1");
        contaminated.feature_specs = vec![FrozenGamFeature::Numeric {
            feature: TenMinuteModelFeature::MarketCalibratedUpProbability,
            median: 0.5,
            scale: 0.1,
            knots: Vec::new(),
        }];

        let probability = build_binance_ten_minute_probability(
            &context,
            Some(&contaminated),
            "binance-v1",
            false,
        );
        assert_eq!(
            probability,
            BinanceTenMinuteProbabilityV1 {
                raw_up_probability: probability.raw_up_probability,
                fair_up_probability: None,
                ready: false,
                model_version: Some("binance-test".to_string()),
                trained_through_ms: Some(1_000),
                blockers: vec!["non_binance_feature".to_string()],
            }
        );
    }

    #[test]
    fn structural_probability_is_monotone_in_z_to_strike() {
        let below = estimate_structural_probability(&pricing_context(-1.0));
        let at_strike = estimate_structural_probability(&pricing_context(0.0));
        let above = estimate_structural_probability(&pricing_context(1.0));

        assert!(below.up_probability.unwrap() < at_strike.up_probability.unwrap());
        assert!((at_strike.up_probability.unwrap() - 0.5).abs() < 1e-6);
        assert!(above.up_probability.unwrap() > at_strike.up_probability.unwrap());
        assert!(above.up_probability.unwrap() > 0.84);
    }

    #[test]
    fn fixed_event_contract_expectancy_uses_point_eight_over_one_payoff() {
        let estimate = estimate_structural_probability(&pricing_context(1.0));
        let p_up = estimate.up_probability.unwrap();

        assert!((estimate.up_expectancy_r.unwrap() - (1.8 * p_up - 1.0)).abs() < 1e-12);
        assert!((estimate.down_expectancy_r.unwrap() - (1.8 * (1.0 - p_up) - 1.0)).abs() < 1e-12);
    }

    #[test]
    fn structural_probability_refuses_missing_remaining_volatility() {
        let mut context = pricing_context(1.0);
        context.base.remaining_volatility_bps = None;
        context.base.z_to_strike = None;
        context.base.ready = false;
        context
            .base
            .blockers
            .push("remaining_volatility_unavailable".to_string());

        let estimate = estimate_structural_probability(&context);

        assert!(!estimate.ready);
        assert_eq!(estimate.up_probability, None);
        assert_eq!(estimate.up_expectancy_r, None);
        assert!(
            estimate
                .blockers
                .iter()
                .any(|blocker| blocker == "remaining_volatility_unavailable")
        );
    }

    #[test]
    fn uncalibrated_microstructure_is_observed_but_does_not_modify_probability() {
        let mut bullish = pricing_context(0.25);
        bullish.order_book.microprice_offset_bps = Some(2.0);
        bullish.order_book.depth_imbalance_l1 = Some(0.9);
        bullish.order_book.flow_imbalance_60s = Some(0.8);
        let mut bearish = pricing_context(0.25);
        bearish.order_book.microprice_offset_bps = Some(-2.0);
        bearish.order_book.depth_imbalance_l1 = Some(-0.9);
        bearish.order_book.flow_imbalance_60s = Some(-0.8);

        let bullish_estimate = estimate_structural_probability(&bullish);
        let bearish_estimate = estimate_structural_probability(&bearish);

        assert_eq!(
            bullish_estimate.up_probability,
            bearish_estimate.up_probability
        );
        assert_eq!(bullish_estimate.model_version, "ten_minute_structural.v1");
        assert!(!bullish_estimate.calibrated);
    }

    #[test]
    fn calibrated_estimate_keeps_raw_probability_separate_from_fair_probability() {
        let mut context = pricing_context(0.0);
        context.generated_at_ms = 200;
        context.base.generated_at_ms = 200;
        let model = FrozenTenMinuteFairModel {
            schema_version: "ten-minute-fair-model.v2".to_string(),
            model_version: "test-fair".to_string(),
            protocol_hash: "protocol".to_string(),
            trained_through_ms: 100,
            feature_specs: Vec::new(),
            coefficients: vec![1.0],
            platt_intercept: 0.0,
            platt_slope: 1.0,
            training_summary: FairModelTrainingSummary::default(),
            actionable_sample_minutes: vec![0],
            shadow_actionable: false,
        };

        let estimate = estimate_pricing_probability(&context, Some(&model), Some("protocol"));

        assert_eq!(estimate.raw_structural_up_probability, Some(0.5));
        assert!(estimate.fair_up_probability.unwrap() > 0.73);
        assert_eq!(estimate.up_probability, estimate.fair_up_probability);
        assert!(estimate.calibrated);
        assert!(!estimate.shadow_actionable);
        assert_eq!(estimate.model_version, "test-fair");
    }

    #[test]
    fn calibrated_estimate_rejects_a_model_from_another_protocol() {
        let mut context = pricing_context(0.0);
        context.generated_at_ms = 200;
        context.base.generated_at_ms = 200;
        let model = FrozenTenMinuteFairModel {
            schema_version: "ten-minute-fair-model.v2".to_string(),
            model_version: "wrong-protocol-model".to_string(),
            protocol_hash: "old-protocol".to_string(),
            trained_through_ms: 100,
            feature_specs: Vec::new(),
            coefficients: vec![1.0],
            platt_intercept: 0.0,
            platt_slope: 1.0,
            training_summary: FairModelTrainingSummary::default(),
            actionable_sample_minutes: vec![0],
            shadow_actionable: true,
        };

        let estimate =
            estimate_pricing_probability(&context, Some(&model), Some("current-protocol"));

        assert_eq!(estimate.fair_up_probability, None);
        assert_eq!(estimate.up_probability, Some(0.5));
        assert!(!estimate.calibrated);
        assert!(!estimate.shadow_actionable);
        assert_eq!(estimate.model_version, "ten_minute_structural.v1");
        assert!(
            estimate
                .blockers
                .iter()
                .any(|blocker| blocker == "fair_model_protocol_mismatch")
        );
    }
}
