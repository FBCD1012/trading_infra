use anyhow::ensure;

use crate::{
    crowd_entry::{
        joint_path::{JOINT_FRAME_SCHEMA_VERSION, JointDepthBehaviorStateV1, JointMarketFrameV1},
        trade_reservoir::TradeReservoirSnapshotV1,
    },
    liquidity::{
        domain::types::{CvdTrend, DataConfidence, DepthPressure, MultiWindowFlowState},
        service::LiquidityApiSnapshotV1,
    },
};

pub const LIVE_JOINT_PATH_FEATURE_NAMES_V1: &[&str] = &[
    "log_return_5s",
    "return_10s",
    "return_30s",
    "return_60s",
    "cvd_60s",
    "flow_decay_score",
    "depth_pressure",
    "order_book_age_ms",
    "realized_volatility",
    "jump_score",
    "data_quality",
    "bid_pulling_share",
    "ask_pulling_share",
    "bid_refill_share",
    "ask_refill_share",
    "cancel_to_execute_log_ratio",
    "add_to_cancel_log_ratio",
    "execution_share",
    "bid_add_then_cancel_share",
    "ask_add_then_cancel_share",
    "bid_cancel_then_refill_share",
    "ask_cancel_then_refill_share",
    "max_churn_score",
    "max_vacuum_score",
    "rapid_execution",
    "suspected_spoof_liquidity",
];

const FRAME_SLOT_MS: i64 = 5_000;
const MIN_CONTIGUOUS_GAP_MS: i64 = 4_000;
const MAX_CONTIGUOUS_GAP_MS: i64 = 7_500;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct JointPathInputLimitsV1 {
    pub max_snapshot_age_ms: i64,
    pub max_orderbook_age_ms: i64,
    pub max_trade_age_ms: i64,
    pub max_depth_behavior_age_ms: i64,
}

impl JointPathInputLimitsV1 {
    fn validate(self) -> anyhow::Result<()> {
        ensure!(self.max_snapshot_age_ms >= 0, "negative snapshot age limit");
        ensure!(
            self.max_orderbook_age_ms >= 0,
            "negative orderbook age limit"
        );
        ensure!(self.max_trade_age_ms >= 0, "negative trade age limit");
        ensure!(
            self.max_depth_behavior_age_ms >= 0,
            "negative depth behavior age limit"
        );
        Ok(())
    }
}

#[derive(Debug, Clone)]
pub enum JointPathLiveFrameStatusV1 {
    Ready(JointMarketFrameV1),
    NotReady { blockers: Vec<String> },
    DuplicateSlot,
}

#[derive(Debug)]
pub struct JointPathLiveAdapterV1 {
    run_id: String,
    sequence_number: u64,
    frame_index: u64,
    last_slot: Option<i64>,
    last_end_ts_ms: Option<i64>,
    last_mid_price: Option<f64>,
}

impl JointPathLiveAdapterV1 {
    pub fn new(run_id: impl Into<String>) -> anyhow::Result<Self> {
        let run_id = run_id.into();
        ensure!(!run_id.trim().is_empty(), "joint-path live run ID is empty");
        Ok(Self {
            run_id,
            sequence_number: 0,
            frame_index: 0,
            last_slot: None,
            last_end_ts_ms: None,
            last_mid_price: None,
        })
    }

    pub fn observe(
        &mut self,
        snapshot: &LiquidityApiSnapshotV1,
        reservoir: &TradeReservoirSnapshotV1,
        observed_at_ms: i64,
        limits: JointPathInputLimitsV1,
    ) -> anyhow::Result<JointPathLiveFrameStatusV1> {
        limits.validate()?;
        let end_ts_ms = snapshot.generated_at.timestamp_millis();
        let slot = end_ts_ms.div_euclid(FRAME_SLOT_MS);
        if self.last_slot == Some(slot) {
            return Ok(JointPathLiveFrameStatusV1::DuplicateSlot);
        }
        let blockers = freshness_blockers(snapshot, reservoir, observed_at_ms, limits);
        if !blockers.is_empty() {
            return Ok(JointPathLiveFrameStatusV1::NotReady { blockers });
        }

        let price = snapshot.snapshot.liquidity_map.current_price;
        let contiguous = self.last_end_ts_ms.is_some_and(|last| {
            (MIN_CONTIGUOUS_GAP_MS..=MAX_CONTIGUOUS_GAP_MS).contains(&(end_ts_ms - last))
        });
        if !contiguous {
            if self.last_end_ts_ms.is_some() {
                self.sequence_number = self.sequence_number.saturating_add(1);
            }
            self.frame_index = 0;
            self.remember(slot, end_ts_ms, price);
            return Ok(JointPathLiveFrameStatusV1::NotReady {
                blockers: vec!["waiting for a contiguous five-second anchor".to_owned()],
            });
        }

        let previous_mid_price = self
            .last_mid_price
            .expect("contiguous adapter state contains previous price");
        let next_frame_index = self.frame_index.saturating_add(1);
        let frame = match build_frame(
            snapshot,
            reservoir,
            previous_mid_price,
            format!("{}:sequence:{}", self.run_id, self.sequence_number),
            next_frame_index,
        ) {
            Ok(frame) => frame,
            Err(error) => {
                self.remember(slot, end_ts_ms, price);
                return Ok(JointPathLiveFrameStatusV1::NotReady {
                    blockers: vec![format!("{error:#}")],
                });
            }
        };
        self.frame_index = next_frame_index;
        self.remember(slot, end_ts_ms, price);
        Ok(JointPathLiveFrameStatusV1::Ready(frame))
    }

    fn remember(&mut self, slot: i64, end_ts_ms: i64, price: f64) {
        self.last_slot = Some(slot);
        self.last_end_ts_ms = Some(end_ts_ms);
        self.last_mid_price = Some(price);
    }
}

fn freshness_blockers(
    snapshot: &LiquidityApiSnapshotV1,
    reservoir: &TradeReservoirSnapshotV1,
    observed_at_ms: i64,
    limits: JointPathInputLimitsV1,
) -> Vec<String> {
    let mut blockers = Vec::new();
    let snapshot_age_ms = observed_at_ms
        .saturating_sub(snapshot.generated_at.timestamp_millis())
        .max(0);
    if snapshot_age_ms > limits.max_snapshot_age_ms {
        blockers.push(format!("snapshot age {snapshot_age_ms}ms is stale"));
    }
    match snapshot.snapshot.latency.max_orderbook_age_ms {
        Some(age) if (0..=limits.max_orderbook_age_ms).contains(&age) => {}
        Some(age) => blockers.push(format!("orderbook age {age}ms is stale")),
        None => blockers.push("orderbook age is unavailable".to_owned()),
    }
    match reservoir.diagnostics.newest_trade_age_ms {
        Some(age) if (0..=limits.max_trade_age_ms).contains(&age) => {}
        Some(age) => blockers.push(format!("trade age {age}ms is stale")),
        None => blockers.push("recent trade age is unavailable".to_owned()),
    }
    if !snapshot.snapshot.is_execution_grade {
        blockers.push("liquidity snapshot is not execution grade".to_owned());
    }
    match snapshot.snapshot.depth_behavior.as_ref() {
        Some(behavior) if behavior.observed_at_ms > snapshot.generated_at.timestamp_millis() => {
            blockers.push("depth behavior timestamp is after snapshot cutoff".to_owned());
        }
        Some(behavior)
            if snapshot
                .generated_at
                .timestamp_millis()
                .saturating_sub(behavior.observed_at_ms)
                > limits.max_depth_behavior_age_ms =>
        {
            blockers.push("depth behavior snapshot is stale".to_owned());
        }
        Some(behavior) if behavior.row_count == 0 => {
            blockers.push("depth behavior snapshot is empty".to_owned());
        }
        Some(_) => {}
        None => blockers.push("depth behavior snapshot is unavailable".to_owned()),
    }
    if snapshot
        .snapshot
        .monitor
        .as_ref()
        .or(snapshot.snapshot.liquidity_map.monitor.as_ref())
        .and_then(|monitor| monitor.trade_flow.as_ref())
        .is_none()
    {
        blockers.push("trade flow is unavailable".to_owned());
    }
    let price = snapshot.snapshot.liquidity_map.current_price;
    if !price.is_finite() || price <= 0.0 {
        blockers.push("current price is invalid".to_owned());
    }
    blockers
}

fn build_frame(
    snapshot: &LiquidityApiSnapshotV1,
    reservoir: &TradeReservoirSnapshotV1,
    previous_mid_price: f64,
    sequence_id: String,
    frame_index: u64,
) -> anyhow::Result<JointMarketFrameV1> {
    let map = &snapshot.snapshot.liquidity_map;
    let monitor = snapshot
        .snapshot
        .monitor
        .as_ref()
        .or(map.monitor.as_ref())
        .ok_or_else(|| anyhow::anyhow!("liquidity monitor is unavailable"))?;
    let flow = monitor
        .trade_flow
        .as_ref()
        .ok_or_else(|| anyhow::anyhow!("trade flow is unavailable"))?;
    let end_ts_ms = snapshot.generated_at.timestamp_millis();
    let mid_price = map.current_price;
    ensure!(
        previous_mid_price.is_finite() && previous_mid_price > 0.0,
        "previous mid price is invalid"
    );
    let log_return_5s = (mid_price / previous_mid_price).ln();
    let return_10s = bps_to_log_return(
        flow.price_change_10s_bps
            .ok_or_else(|| anyhow::anyhow!("ten-second return is unavailable"))?,
    )?;
    let return_30s = historical_log_return(reservoir, end_ts_ms, 30_000, mid_price)?;
    let return_60s = bps_to_log_return(
        flow.price_change_60s_bps
            .ok_or_else(|| anyhow::anyhow!("sixty-second return is unavailable"))?,
    )?;
    let realized_volatility = flow
        .realized_volatility_60s_bps
        .filter(|value| value.is_finite() && *value >= 0.0)
        .ok_or_else(|| anyhow::anyhow!("sixty-second volatility is unavailable"))?
        / 10_000.0;
    let recent = reservoir
        .trades
        .iter()
        .filter(|trade| (end_ts_ms - 5_000..=end_ts_ms).contains(&trade.ts_ms))
        .collect::<Vec<_>>();
    let aggressive_buy_qty = recent
        .iter()
        .filter(|trade| trade.aggressive_buy)
        .map(|trade| trade.quantity)
        .sum::<f64>();
    let aggressive_sell_qty = recent
        .iter()
        .filter(|trade| !trade.aggressive_buy)
        .map(|trade| trade.quantity)
        .sum::<f64>();
    let trade_qty = aggressive_buy_qty + aggressive_sell_qty;
    let flow_imbalance = (trade_qty > f64::EPSILON)
        .then_some((aggressive_buy_qty - aggressive_sell_qty) / trade_qty);
    let nearest_depth = monitor
        .depth_bands
        .iter()
        .min_by(|left, right| left.band_bps.total_cmp(&right.band_bps));
    let orderbook = map.orderbook_summary.as_ref();
    let oi = &snapshot.snapshot.open_interest;
    let frame = JointMarketFrameV1 {
        schema_version: JOINT_FRAME_SCHEMA_VERSION.to_owned(),
        sequence_id,
        frame_index,
        end_ts_ms,
        mid_price,
        log_return_5s,
        return_10s,
        return_30s,
        return_60s,
        aggressive_buy_qty: Some(aggressive_buy_qty),
        aggressive_sell_qty: Some(aggressive_sell_qty),
        trade_qty: Some(trade_qty),
        cvd_60s: flow.cvd_delta_60s,
        flow_imbalance,
        flow_state: flow_state_name(flow.multi_window_flow_state).to_owned(),
        flow_decay_score: flow.flow_decay_score,
        cvd_trend: cvd_trend_name(flow.cvd_trend).to_owned(),
        bid_depth_near: nearest_depth.map(|depth| depth.bid_notional_usdt / mid_price),
        ask_depth_near: nearest_depth.map(|depth| depth.ask_notional_usdt / mid_price),
        depth_pressure: depth_pressure_score(monitor.depth_pressure),
        spread_bps: orderbook.and_then(|summary| summary.spread_bps),
        order_book_age_ms: snapshot
            .snapshot
            .latency
            .max_orderbook_age_ms
            .expect("freshness gate requires orderbook age"),
        realized_volatility,
        jump_score: log_return_5s.abs() / realized_volatility.max(1e-8),
        data_quality: data_quality_score(
            snapshot.snapshot.data_confidence,
            snapshot.snapshot.is_execution_grade,
        ),
        depth_behavior: snapshot
            .snapshot
            .depth_behavior
            .as_ref()
            .map(depth_behavior_state)
            .transpose()?,
        open_interest: (oi.fresh).then_some(oi.value).flatten(),
        open_interest_change: None,
        liquidation_buy_qty: None,
        liquidation_sell_qty: None,
    };
    frame.validate()?;
    Ok(frame)
}

fn depth_behavior_state(
    behavior: &crate::liquidity::microstructure::DepthBehaviorSnapshotV1,
) -> anyhow::Result<JointDepthBehaviorStateV1> {
    ensure!(behavior.row_count > 0, "depth behavior snapshot is empty");
    for (name, value) in [
        ("cancel_qty_est", behavior.cancel_qty_est),
        ("add_qty", behavior.add_qty),
        ("execute_qty_est", behavior.execute_qty_est),
        ("max_churn_score", behavior.max_churn_score),
        ("max_vacuum_score", behavior.max_vacuum_score),
    ] {
        ensure!(value.is_finite() && value >= 0.0, "{name} is invalid");
    }
    let rows = behavior.row_count as f64;
    let share = |count: usize| (count as f64 / rows).clamp(0.0, 1.0);
    Ok(JointDepthBehaviorStateV1 {
        observed_at_ms: behavior.observed_at_ms,
        source_window_secs: behavior.source_window_secs,
        bid_pulling_share: share(behavior.bid_pulling_count),
        ask_pulling_share: share(behavior.ask_pulling_count),
        bid_refill_share: share(behavior.bid_refill_count),
        ask_refill_share: share(behavior.ask_refill_count),
        cancel_to_execute_log_ratio: ((behavior.cancel_qty_est + 1.0)
            / (behavior.execute_qty_est + 1.0))
            .ln(),
        add_to_cancel_log_ratio: ((behavior.add_qty + 1.0) / (behavior.cancel_qty_est + 1.0)).ln(),
        execution_share: share(behavior.execute_count),
        bid_add_then_cancel_share: behavior.bid_add_then_cancel_share,
        ask_add_then_cancel_share: behavior.ask_add_then_cancel_share,
        bid_cancel_then_refill_share: behavior.bid_cancel_then_refill_share,
        ask_cancel_then_refill_share: behavior.ask_cancel_then_refill_share,
        max_churn_score: behavior.max_churn_score,
        max_vacuum_score: behavior.max_vacuum_score,
        rapid_execution: behavior.rapid_execution,
        suspected_spoof_liquidity: behavior.suspected_spoof_liquidity,
    })
}

fn historical_log_return(
    reservoir: &TradeReservoirSnapshotV1,
    end_ts_ms: i64,
    lookback_ms: i64,
    current_price: f64,
) -> anyhow::Result<f64> {
    let cutoff = end_ts_ms.saturating_sub(lookback_ms);
    let reference = reservoir
        .trades
        .iter()
        .filter(|trade| trade.ts_ms <= cutoff)
        .max_by_key(|trade| (trade.ts_ms, trade.aggregate_trade_id))
        .ok_or_else(|| anyhow::anyhow!("{lookback_ms}ms price history is unavailable"))?;
    ensure!(reference.price > 0.0, "reference trade price is invalid");
    Ok((current_price / reference.price).ln())
}

fn bps_to_log_return(value: f64) -> anyhow::Result<f64> {
    ensure!(value.is_finite(), "price change bps is not finite");
    let gross = 1.0 + value / 10_000.0;
    ensure!(gross > 0.0, "price change bps is invalid");
    Ok(gross.ln())
}

const fn depth_pressure_score(value: DepthPressure) -> f64 {
    match value {
        DepthPressure::BuyStrengthening => 1.0,
        DepthPressure::SellStrengthening => -1.0,
        DepthPressure::Mixed | DepthPressure::Unavailable => 0.0,
    }
}

const fn data_quality_score(value: DataConfidence, execution_grade: bool) -> f64 {
    let score: f64 = match value {
        DataConfidence::High => 1.0,
        DataConfidence::Medium => 0.7,
        DataConfidence::Low => 0.4,
    };
    if execution_grade {
        score
    } else {
        score.min(0.6)
    }
}

const fn cvd_trend_name(value: CvdTrend) -> &'static str {
    match value {
        CvdTrend::Up => "Up",
        CvdTrend::Down => "Down",
        CvdTrend::Flat => "Flat",
        CvdTrend::Unavailable => "Unavailable",
    }
}

const fn flow_state_name(value: MultiWindowFlowState) -> &'static str {
    match value {
        MultiWindowFlowState::Unavailable => "Unavailable",
        MultiWindowFlowState::ImpulseOnly => "ImpulseOnly",
        MultiWindowFlowState::EffectiveImpulse => "EffectiveImpulse",
        MultiWindowFlowState::AbsorbedFlow => "AbsorbedFlow",
        MultiWindowFlowState::AbsorptionConfirmed => "AbsorptionConfirmed",
        MultiWindowFlowState::ContinuationFlow => "ContinuationFlow",
        MultiWindowFlowState::ValidContinuation => "ValidContinuation",
        MultiWindowFlowState::ExhaustedContinuation => "ExhaustedContinuation",
        MultiWindowFlowState::LateChaseRisk => "LateChaseRisk",
        MultiWindowFlowState::MeanReversionRisk => "MeanReversionRisk",
    }
}
