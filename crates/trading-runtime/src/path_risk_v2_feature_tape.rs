use std::{
    collections::{BTreeMap, BTreeSet},
    path::PathBuf,
};

use anyhow::ensure;
use serde::{Deserialize, Serialize};
use trading_core::{
    market_data::Candle,
    path_risk_v2_features::{
        PathRiskV2CloseV1, PathRiskV2ObservationFeaturesV1, PathRiskV2PhaseV1, PathRiskV2TradeV1,
        build_path_risk_v2_observation_features, estimate_m0_remaining_volatility_bps,
    },
};
use trading_infra::storage::{
    atomic_json,
    managed_csv::{CsvHeaderPolicy, IdempotentCsvLedger},
};

use crate::liquidity_monitor::AggTradeSample;

pub const PATH_RISK_V2_FEATURE_TAPE_HEADER: &str = "record_id,schema_version,window_start_ms,phase,scheduled_observation_ms,target_settlement_ms,m0_remaining_volatility_bps,quality_status,blockers_json,features_json,actionable";
pub const PATH_RISK_V2_SETTLEMENT_TAPE_HEADER: &str = "record_id,schema_version,window_start_ms,phase,observation_time_ms,target_settlement_ms,settlement_time_ms,settlement_lag_ms,settlement_price,settlement_timely,quality_status,blockers_json,max_up_bps,max_down_bps,max_up_offset_ms,max_down_offset_ms,future_path_variation_json,actionable";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PathRiskV2FeatureTapeConfig {
    pub feature_path: PathBuf,
    pub state_path: PathBuf,
    pub settlement_path: PathBuf,
    pub max_observation_age_ms: i64,
    pub settlement_grace_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PathRiskV2FeatureTapeRowV1 {
    pub record_id: String,
    pub schema_version: String,
    pub window_start_ms: i64,
    pub phase: PathRiskV2PhaseV1,
    pub scheduled_observation_ms: i64,
    pub target_settlement_ms: i64,
    pub m0_remaining_volatility_bps: f64,
    pub quality_status: String,
    pub blockers: Vec<String>,
    pub features: Option<PathRiskV2ObservationFeaturesV1>,
    pub actionable: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PathRiskV2FeatureTapeRecordResult {
    pub row: PathRiskV2FeatureTapeRowV1,
    pub appended: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PathRiskV2SettlementTapeRowV1 {
    pub record_id: String,
    pub schema_version: String,
    pub window_start_ms: i64,
    pub phase: PathRiskV2PhaseV1,
    pub observation_time_ms: i64,
    pub target_settlement_ms: i64,
    pub settlement_time_ms: Option<i64>,
    pub settlement_lag_ms: Option<i64>,
    pub settlement_price: Option<f64>,
    pub settlement_timely: bool,
    pub quality_status: String,
    pub blockers: Vec<String>,
    pub max_up_bps: f64,
    pub max_down_bps: f64,
    pub max_up_offset_ms: i64,
    pub max_down_offset_ms: i64,
    pub future_path_variation: Option<trading_core::path_risk_v2_features::PathRiskV2VariationV1>,
    pub actionable: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PathRiskV2SettlementTapeRecordResult {
    pub row: PathRiskV2SettlementTapeRowV1,
    pub appended: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct FutureVariationAccumulatorV1 {
    last_price: f64,
    previous_return: Option<f64>,
    returns: usize,
    realized_variance: f64,
    positive_semivariance: f64,
    negative_semivariance: f64,
    bipower_sum: f64,
    quartic_sum: f64,
    trade_count: usize,
    buy_quote: f64,
    sell_quote: f64,
    high: Option<f64>,
    low: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct PendingPathSettlementV1 {
    record_id: String,
    window_start_ms: i64,
    phase: PathRiskV2PhaseV1,
    observation_time_ms: i64,
    observation_price: f64,
    target_settlement_ms: i64,
    max_up_bps: f64,
    max_down_bps: f64,
    max_up_offset_ms: i64,
    max_down_offset_ms: i64,
    last_trade_key: Option<(i64, u64)>,
    variation: FutureVariationAccumulatorV1,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct PathRiskV2FeatureTapeStateV1 {
    schema_version: String,
    emitted_record_ids: BTreeSet<String>,
    #[serde(default)]
    frozen_m0_remaining_volatility_bps: BTreeMap<i64, f64>,
    #[serde(default)]
    pending_settlements: BTreeMap<String, PendingPathSettlementV1>,
    #[serde(default)]
    emitted_settlement_ids: BTreeSet<String>,
    actionable: bool,
}

impl Default for PathRiskV2FeatureTapeStateV1 {
    fn default() -> Self {
        Self {
            schema_version: "path_risk_v2_feature_tape_state.v1".to_string(),
            emitted_record_ids: BTreeSet::new(),
            frozen_m0_remaining_volatility_bps: BTreeMap::new(),
            pending_settlements: BTreeMap::new(),
            emitted_settlement_ids: BTreeSet::new(),
            actionable: false,
        }
    }
}

#[derive(Debug)]
pub struct PathRiskV2FeatureTapeRecorder {
    config: PathRiskV2FeatureTapeConfig,
    ledger: IdempotentCsvLedger,
    settlement_ledger: IdempotentCsvLedger,
    state: PathRiskV2FeatureTapeStateV1,
    dirty: bool,
}

impl PathRiskV2FeatureTapeRecorder {
    pub fn open(config: PathRiskV2FeatureTapeConfig) -> anyhow::Result<Self> {
        ensure!(
            config.feature_path != config.state_path
                && config.feature_path != config.settlement_path
                && config.state_path != config.settlement_path,
            "Path Risk V2 tape paths must differ"
        );
        ensure!(
            config.max_observation_age_ms >= 0 && config.settlement_grace_ms >= 0,
            "Path Risk V2 timing tolerance is invalid"
        );
        let ledger = IdempotentCsvLedger::open(
            &config.feature_path,
            PATH_RISK_V2_FEATURE_TAPE_HEADER,
            CsvHeaderPolicy::RotateTimestampedLegacyExtensionOnMismatch,
            "record_id",
        )?;
        let settlement_ledger = IdempotentCsvLedger::open(
            &config.settlement_path,
            PATH_RISK_V2_SETTLEMENT_TAPE_HEADER,
            CsvHeaderPolicy::RotateTimestampedLegacyExtensionOnMismatch,
            "record_id",
        )?;
        let state = atomic_json::read_or_default(&config.state_path)?;
        validate_state(&state)?;
        Ok(Self {
            config,
            ledger,
            settlement_ledger,
            state,
            dirty: false,
        })
    }

    pub fn record_phase(
        &mut self,
        window_start_ms: i64,
        phase: PathRiskV2PhaseV1,
        m0_remaining_volatility_bps: f64,
        trades: &[PathRiskV2TradeV1],
    ) -> anyhow::Result<PathRiskV2FeatureTapeRecordResult> {
        ensure!(window_start_ms >= 0, "Path Risk V2 window start is invalid");
        let scheduled_observation_ms = window_start_ms + phase.elapsed_ms();
        let record_id = record_id(window_start_ms, phase);
        let (features, blockers) =
            if !m0_remaining_volatility_bps.is_finite() || m0_remaining_volatility_bps <= 0.0 {
                (None, vec!["missing_m0_remaining_volatility".to_string()])
            } else {
                match build_path_risk_v2_observation_features(
                    trades,
                    scheduled_observation_ms,
                    self.config.max_observation_age_ms,
                ) {
                    Ok(features) => (Some(features), Vec::new()),
                    Err(error) => (None, vec![feature_blocker(&error)]),
                }
            };
        let row = PathRiskV2FeatureTapeRowV1 {
            record_id: record_id.clone(),
            schema_version: "path_risk_v2_feature_tape.v1".to_string(),
            window_start_ms,
            phase,
            scheduled_observation_ms,
            target_settlement_ms: window_start_ms + 600_000,
            m0_remaining_volatility_bps,
            quality_status: if blockers.is_empty() {
                "accepted".to_string()
            } else {
                "rejected".to_string()
            },
            blockers,
            features,
            actionable: false,
        };
        let appended = self.ledger.append_if_new(&record_id, &row_fields(&row)?)?;
        if let Some(features) = row.features.as_ref() {
            if !self.state.emitted_settlement_ids.contains(&record_id)
                && !self.state.pending_settlements.contains_key(&record_id)
            {
                self.state.pending_settlements.insert(
                    record_id.clone(),
                    PendingPathSettlementV1::new(&row, features),
                );
            }
        }
        if appended || !self.state.emitted_record_ids.contains(&record_id) {
            self.state.emitted_record_ids.insert(record_id);
        }
        atomic_json::write_pretty_durable(&self.config.state_path, &self.state)?;
        Ok(PathRiskV2FeatureTapeRecordResult { row, appended })
    }

    pub fn record_due_phases(
        &mut self,
        window_start_ms: i64,
        now_ms: i64,
        m0_remaining_volatility_bps: Option<f64>,
        trades: &[PathRiskV2TradeV1],
    ) -> anyhow::Result<Vec<PathRiskV2FeatureTapeRecordResult>> {
        ensure!(
            now_ms >= window_start_ms,
            "Path Risk V2 lifecycle time precedes the window"
        );
        if !self
            .state
            .frozen_m0_remaining_volatility_bps
            .contains_key(&window_start_ms)
        {
            if let Some(value) = m0_remaining_volatility_bps {
                ensure!(
                    value.is_finite() && value > 0.0,
                    "Path Risk V2 M0 volatility candidate is invalid"
                );
                self.state
                    .frozen_m0_remaining_volatility_bps
                    .insert(window_start_ms, value);
                atomic_json::write_pretty_durable(&self.config.state_path, &self.state)?;
            }
        }
        let frozen_m0 = self
            .state
            .frozen_m0_remaining_volatility_bps
            .get(&window_start_ms)
            .copied()
            .unwrap_or(f64::NAN);
        let mut results = Vec::new();
        for phase in [PathRiskV2PhaseV1::M2, PathRiskV2PhaseV1::M3] {
            if now_ms < window_start_ms + phase.elapsed_ms()
                || self
                    .state
                    .emitted_record_ids
                    .contains(&record_id(window_start_ms, phase))
            {
                continue;
            }
            results.push(self.record_phase(window_start_ms, phase, frozen_m0, trades)?);
        }
        Ok(results)
    }

    pub fn record_runtime_tick(
        &mut self,
        now_ms: i64,
        closed_candles: &[Candle],
        trades: &[AggTradeSample],
    ) -> anyhow::Result<Vec<PathRiskV2FeatureTapeRecordResult>> {
        ensure!(now_ms >= 0, "Path Risk V2 runtime time is invalid");
        let window_start_ms = now_ms.div_euclid(600_000) * 600_000;
        if !self.has_due_phase(window_start_ms, now_ms) {
            return Ok(Vec::new());
        }
        let closes = closed_candles
            .iter()
            .filter(|candle| candle.is_closed)
            .map(|candle| PathRiskV2CloseV1 {
                close_time_ms: candle.close_time,
                close: candle.close,
            })
            .collect::<Vec<_>>();
        let m0 = estimate_m0_remaining_volatility_bps(
            &closes,
            window_start_ms,
            window_start_ms + 600_000,
        )
        .ok();
        let trades = canonical_runtime_trades(trades)?;
        let results = self.record_due_phases(window_start_ms, now_ms, m0, &trades)?;
        for trade in &trades {
            self.observe_path_trade(trade)?;
        }
        self.checkpoint()?;
        Ok(results)
    }

    pub fn is_runtime_tick_due(&self, now_ms: i64) -> bool {
        if now_ms < 0 {
            return false;
        }
        let window_start_ms = now_ms.div_euclid(600_000) * 600_000;
        self.has_due_phase(window_start_ms, now_ms)
    }

    pub fn observe_path_trade(
        &mut self,
        trade: &PathRiskV2TradeV1,
    ) -> anyhow::Result<Vec<PathRiskV2SettlementTapeRecordResult>> {
        ensure!(
            trade.timestamp_ms >= 0
                && trade.price.is_finite()
                && trade.price > 0.0
                && trade.quantity.is_finite()
                && trade.quantity > 0.0,
            "Path Risk V2 settlement trade is invalid"
        );
        let pending_ids = self
            .state
            .pending_settlements
            .keys()
            .cloned()
            .collect::<Vec<_>>();
        let mut completed = Vec::new();
        for pending_id in pending_ids {
            let should_settle = {
                let pending = self
                    .state
                    .pending_settlements
                    .get_mut(&pending_id)
                    .expect("pending settlement");
                pending.observe(trade)
            };
            self.dirty = true;
            if should_settle {
                let pending = self
                    .state
                    .pending_settlements
                    .remove(&pending_id)
                    .expect("completed settlement");
                completed.push(self.write_settlement(pending, Some(trade))?);
            }
        }
        Ok(completed)
    }

    pub fn observe_runtime_sample(
        &mut self,
        sample: &AggTradeSample,
    ) -> anyhow::Result<Vec<PathRiskV2SettlementTapeRecordResult>> {
        let Some(aggregate_trade_id) = sample.aggregate_trade_id else {
            return Ok(Vec::new());
        };
        self.observe_path_trade(&PathRiskV2TradeV1 {
            aggregate_trade_id,
            timestamp_ms: sample.ts.timestamp_millis(),
            price: sample.price,
            quantity: sample.quantity,
            aggressive_buy: sample.aggressive_buy,
        })
    }

    pub fn expire_settlements(
        &mut self,
        now_ms: i64,
    ) -> anyhow::Result<Vec<PathRiskV2SettlementTapeRecordResult>> {
        let expired = self
            .state
            .pending_settlements
            .iter()
            .filter(|(_, pending)| {
                now_ms > pending.target_settlement_ms + self.config.settlement_grace_ms
            })
            .map(|(record_id, _)| record_id.clone())
            .collect::<Vec<_>>();
        let mut results = Vec::new();
        for record_id in expired {
            let pending = self
                .state
                .pending_settlements
                .remove(&record_id)
                .expect("expired settlement");
            results.push(self.write_settlement(pending, None)?);
        }
        Ok(results)
    }

    pub fn checkpoint(&mut self) -> anyhow::Result<()> {
        if self.dirty {
            atomic_json::write_pretty_durable(&self.config.state_path, &self.state)?;
            self.dirty = false;
        }
        Ok(())
    }

    fn has_due_phase(&self, window_start_ms: i64, now_ms: i64) -> bool {
        [PathRiskV2PhaseV1::M2, PathRiskV2PhaseV1::M3]
            .into_iter()
            .any(|phase| {
                now_ms >= window_start_ms + phase.elapsed_ms()
                    && !self
                        .state
                        .emitted_record_ids
                        .contains(&record_id(window_start_ms, phase))
            })
    }

    fn write_settlement(
        &mut self,
        mut pending: PendingPathSettlementV1,
        settlement_trade: Option<&PathRiskV2TradeV1>,
    ) -> anyhow::Result<PathRiskV2SettlementTapeRecordResult> {
        if let Some(trade) = settlement_trade {
            pending.observe_settlement_point(trade.price);
        }
        let settlement_lag_ms =
            settlement_trade.map(|trade| trade.timestamp_ms - pending.target_settlement_ms);
        let settlement_timely =
            settlement_lag_ms.is_some_and(|lag| lag >= 0 && lag <= self.config.settlement_grace_ms);
        let blockers = if settlement_timely {
            Vec::new()
        } else {
            vec!["settlement_trade_gap".to_string()]
        };
        let row = PathRiskV2SettlementTapeRowV1 {
            record_id: pending.record_id.clone(),
            schema_version: "path_risk_v2_settlement_tape.v1".to_string(),
            window_start_ms: pending.window_start_ms,
            phase: pending.phase,
            observation_time_ms: pending.observation_time_ms,
            target_settlement_ms: pending.target_settlement_ms,
            settlement_time_ms: settlement_trade.map(|trade| trade.timestamp_ms),
            settlement_lag_ms,
            settlement_price: settlement_trade.map(|trade| trade.price),
            settlement_timely,
            quality_status: if blockers.is_empty() {
                "accepted".to_string()
            } else {
                "rejected".to_string()
            },
            blockers,
            max_up_bps: pending.max_up_bps,
            max_down_bps: pending.max_down_bps,
            max_up_offset_ms: pending.max_up_offset_ms,
            max_down_offset_ms: pending.max_down_offset_ms,
            future_path_variation: pending.variation.finish(),
            actionable: false,
        };
        let appended = self
            .settlement_ledger
            .append_if_new(&row.record_id, &settlement_row_fields(&row)?)?;
        self.state
            .emitted_settlement_ids
            .insert(row.record_id.clone());
        atomic_json::write_pretty_durable(&self.config.state_path, &self.state)?;
        self.dirty = false;
        Ok(PathRiskV2SettlementTapeRecordResult { row, appended })
    }
}

impl PendingPathSettlementV1 {
    fn new(row: &PathRiskV2FeatureTapeRowV1, features: &PathRiskV2ObservationFeaturesV1) -> Self {
        Self {
            record_id: row.record_id.clone(),
            window_start_ms: row.window_start_ms,
            phase: row.phase,
            observation_time_ms: features.observation_time_ms,
            observation_price: features.current_price,
            target_settlement_ms: row.target_settlement_ms,
            max_up_bps: 0.0,
            max_down_bps: 0.0,
            max_up_offset_ms: 0,
            max_down_offset_ms: 0,
            last_trade_key: None,
            variation: FutureVariationAccumulatorV1::new(features.current_price),
        }
    }

    fn observe(&mut self, trade: &PathRiskV2TradeV1) -> bool {
        if trade.timestamp_ms <= self.observation_time_ms
            || self
                .last_trade_key
                .is_some_and(|key| (trade.timestamp_ms, trade.aggregate_trade_id) <= key)
        {
            return false;
        }
        if trade.timestamp_ms <= self.target_settlement_ms {
            self.last_trade_key = Some((trade.timestamp_ms, trade.aggregate_trade_id));
            self.variation.observe(trade);
            self.observe_extrema(trade.price, trade.timestamp_ms - self.observation_time_ms);
        }
        trade.timestamp_ms >= self.target_settlement_ms
    }

    fn observe_settlement_point(&mut self, price: f64) {
        self.observe_extrema(price, self.target_settlement_ms - self.observation_time_ms);
    }

    fn observe_extrema(&mut self, price: f64, offset_ms: i64) {
        let return_bps = (price / self.observation_price - 1.0) * 10_000.0;
        if return_bps > self.max_up_bps {
            self.max_up_bps = return_bps;
            self.max_up_offset_ms = offset_ms;
        }
        if -return_bps > self.max_down_bps {
            self.max_down_bps = -return_bps;
            self.max_down_offset_ms = offset_ms;
        }
    }
}

impl FutureVariationAccumulatorV1 {
    fn new(observation_price: f64) -> Self {
        Self {
            last_price: observation_price,
            previous_return: None,
            returns: 0,
            realized_variance: 0.0,
            positive_semivariance: 0.0,
            negative_semivariance: 0.0,
            bipower_sum: 0.0,
            quartic_sum: 0.0,
            trade_count: 0,
            buy_quote: 0.0,
            sell_quote: 0.0,
            high: None,
            low: None,
        }
    }

    fn observe(&mut self, trade: &PathRiskV2TradeV1) {
        self.trade_count += 1;
        let quote = trade.price * trade.quantity;
        if trade.aggressive_buy {
            self.buy_quote += quote;
        } else {
            self.sell_quote += quote;
        }
        self.high = Some(
            self.high
                .map_or(trade.price, |value| value.max(trade.price)),
        );
        self.low = Some(self.low.map_or(trade.price, |value| value.min(trade.price)));
        let log_return = (trade.price / self.last_price).ln();
        self.last_price = trade.price;
        let squared = log_return * log_return;
        self.returns += 1;
        self.realized_variance += squared;
        if log_return > 0.0 {
            self.positive_semivariance += squared;
        } else {
            self.negative_semivariance += squared;
        }
        if let Some(previous) = self.previous_return {
            self.bipower_sum += previous.abs() * log_return.abs();
        }
        self.previous_return = Some(log_return);
        self.quartic_sum += log_return.powi(4);
    }

    fn finish(&self) -> Option<trading_core::path_risk_v2_features::PathRiskV2VariationV1> {
        if self.returns < 1 {
            return None;
        }
        let bipower_variation = std::f64::consts::FRAC_PI_2 * self.bipower_sum;
        let jump_variation = (self.realized_variance - bipower_variation).max(0.0);
        let quote_total = self.buy_quote + self.sell_quote;
        Some(trading_core::path_risk_v2_features::PathRiskV2VariationV1 {
            realized_variance: self.realized_variance,
            positive_semivariance: self.positive_semivariance,
            negative_semivariance: self.negative_semivariance,
            bipower_variation,
            jump_variation,
            jump_ratio: if self.realized_variance > 0.0 {
                jump_variation / self.realized_variance
            } else {
                0.0
            },
            realized_quarticity: self.returns as f64 / 3.0 * self.quartic_sum,
            trade_count: self.trade_count,
            aggressive_trade_imbalance: if quote_total > 0.0 {
                (self.buy_quote - self.sell_quote) / quote_total
            } else {
                0.0
            },
            high_low_range_bps: (self.high? / self.low? - 1.0) * 10_000.0,
        })
    }
}

fn canonical_runtime_trades(samples: &[AggTradeSample]) -> anyhow::Result<Vec<PathRiskV2TradeV1>> {
    let mut by_id = BTreeMap::<u64, PathRiskV2TradeV1>::new();
    for sample in samples {
        let Some(aggregate_trade_id) = sample.aggregate_trade_id else {
            continue;
        };
        let trade = PathRiskV2TradeV1 {
            aggregate_trade_id,
            timestamp_ms: sample.ts.timestamp_millis(),
            price: sample.price,
            quantity: sample.quantity,
            aggressive_buy: sample.aggressive_buy,
        };
        if let Some(existing) = by_id.get(&aggregate_trade_id) {
            ensure!(
                existing == &trade,
                "Path Risk V2 runtime contains a conflicting duplicate aggregate trade"
            );
        } else {
            by_id.insert(aggregate_trade_id, trade);
        }
    }
    let mut trades = by_id.into_values().collect::<Vec<_>>();
    trades.sort_by_key(|trade| (trade.timestamp_ms, trade.aggregate_trade_id));
    Ok(trades)
}

fn record_id(window_start_ms: i64, phase: PathRiskV2PhaseV1) -> String {
    format!(
        "path-v2:{window_start_ms}:{}",
        match phase {
            PathRiskV2PhaseV1::M2 => "m2",
            PathRiskV2PhaseV1::M3 => "m3",
        }
    )
}

fn row_fields(row: &PathRiskV2FeatureTapeRowV1) -> anyhow::Result<Vec<String>> {
    Ok(vec![
        row.record_id.clone(),
        row.schema_version.clone(),
        row.window_start_ms.to_string(),
        match row.phase {
            PathRiskV2PhaseV1::M2 => "m2".to_string(),
            PathRiskV2PhaseV1::M3 => "m3".to_string(),
        },
        row.scheduled_observation_ms.to_string(),
        row.target_settlement_ms.to_string(),
        row.m0_remaining_volatility_bps.to_string(),
        row.quality_status.clone(),
        serde_json::to_string(&row.blockers)?,
        row.features
            .as_ref()
            .map(serde_json::to_string)
            .transpose()?
            .unwrap_or_default(),
        row.actionable.to_string(),
    ])
}

fn settlement_row_fields(row: &PathRiskV2SettlementTapeRowV1) -> anyhow::Result<Vec<String>> {
    Ok(vec![
        row.record_id.clone(),
        row.schema_version.clone(),
        row.window_start_ms.to_string(),
        match row.phase {
            PathRiskV2PhaseV1::M2 => "m2".to_string(),
            PathRiskV2PhaseV1::M3 => "m3".to_string(),
        },
        row.observation_time_ms.to_string(),
        row.target_settlement_ms.to_string(),
        row.settlement_time_ms
            .map(|value| value.to_string())
            .unwrap_or_default(),
        row.settlement_lag_ms
            .map(|value| value.to_string())
            .unwrap_or_default(),
        row.settlement_price
            .map(|value| value.to_string())
            .unwrap_or_default(),
        row.settlement_timely.to_string(),
        row.quality_status.clone(),
        serde_json::to_string(&row.blockers)?,
        row.max_up_bps.to_string(),
        row.max_down_bps.to_string(),
        row.max_up_offset_ms.to_string(),
        row.max_down_offset_ms.to_string(),
        row.future_path_variation
            .as_ref()
            .map(serde_json::to_string)
            .transpose()?
            .unwrap_or_default(),
        row.actionable.to_string(),
    ])
}

fn feature_blocker(error: &anyhow::Error) -> String {
    let message = format!("{error:#}");
    if message.contains("does not cover 180 seconds")
        || message.contains("180-second history has insufficient")
    {
        "insufficient_trade_coverage".to_string()
    } else if message.contains("stale") {
        "stale_observation".to_string()
    } else if message.contains("duplicate aggregate") {
        "duplicate_trade_id".to_string()
    } else if message.contains("aggregate trade gap") {
        "aggregate_trade_gap".to_string()
    } else if message.contains("causally ordered") {
        "non_causal_trade_order".to_string()
    } else if message.contains("horizon base") {
        "missing_horizon_base".to_string()
    } else if message.contains("invalid values") {
        "invalid_price_or_quantity".to_string()
    } else {
        "feature_construction_failed".to_string()
    }
}

fn validate_state(state: &PathRiskV2FeatureTapeStateV1) -> anyhow::Result<()> {
    ensure!(
        state.schema_version == "path_risk_v2_feature_tape_state.v1"
            && !state.actionable
            && state
                .frozen_m0_remaining_volatility_bps
                .values()
                .all(|value| value.is_finite() && *value > 0.0),
        "unsupported or actionable Path Risk V2 feature tape state"
    );
    Ok(())
}
