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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PathRiskV2FeatureTapeConfig {
    pub feature_path: PathBuf,
    pub state_path: PathBuf,
    pub max_observation_age_ms: i64,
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
struct PathRiskV2FeatureTapeStateV1 {
    schema_version: String,
    emitted_record_ids: BTreeSet<String>,
    #[serde(default)]
    frozen_m0_remaining_volatility_bps: BTreeMap<i64, f64>,
    actionable: bool,
}

impl Default for PathRiskV2FeatureTapeStateV1 {
    fn default() -> Self {
        Self {
            schema_version: "path_risk_v2_feature_tape_state.v1".to_string(),
            emitted_record_ids: BTreeSet::new(),
            frozen_m0_remaining_volatility_bps: BTreeMap::new(),
            actionable: false,
        }
    }
}

#[derive(Debug)]
pub struct PathRiskV2FeatureTapeRecorder {
    config: PathRiskV2FeatureTapeConfig,
    ledger: IdempotentCsvLedger,
    state: PathRiskV2FeatureTapeStateV1,
}

impl PathRiskV2FeatureTapeRecorder {
    pub fn open(config: PathRiskV2FeatureTapeConfig) -> anyhow::Result<Self> {
        ensure!(
            config.feature_path != config.state_path,
            "Path Risk V2 feature and state paths must differ"
        );
        ensure!(
            config.max_observation_age_ms >= 0,
            "Path Risk V2 maximum observation age is invalid"
        );
        let ledger = IdempotentCsvLedger::open(
            &config.feature_path,
            PATH_RISK_V2_FEATURE_TAPE_HEADER,
            CsvHeaderPolicy::RotateTimestampedLegacyExtensionOnMismatch,
            "record_id",
        )?;
        let state = atomic_json::read_or_default(&config.state_path)?;
        validate_state(&state)?;
        Ok(Self {
            config,
            ledger,
            state,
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
        if appended || !self.state.emitted_record_ids.contains(&record_id) {
            self.state.emitted_record_ids.insert(record_id);
            atomic_json::write_pretty_durable(&self.config.state_path, &self.state)?;
        }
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
        self.record_due_phases(window_start_ms, now_ms, m0, &trades)
    }

    pub fn is_runtime_tick_due(&self, now_ms: i64) -> bool {
        if now_ms < 0 {
            return false;
        }
        let window_start_ms = now_ms.div_euclid(600_000) * 600_000;
        self.has_due_phase(window_start_ms, now_ms)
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
