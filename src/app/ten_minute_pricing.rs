use std::{
    collections::HashSet,
    path::{Path, PathBuf},
};

use anyhow::Context;
use chrono::{TimeZone, Utc};
use serde::{Deserialize, Serialize};

use crate::{
    alpha::{
        TenMinutePricingContextV1, TenMinutePricingEstimateV1, estimate_pricing_probability,
        load_frozen_fair_model,
    },
    config::Config,
};
use trading_infra::storage::managed_csv::{CsvHeaderPolicy, append_csv_row};

#[cfg(test)]
use crate::{
    config::SettlementLaneMode,
    event_contract::{EventContractPayoff, EventOutcome},
};
#[cfg(test)]
use std::{collections::VecDeque, fs};

const SAMPLE_HEADER: &str = "schema_version,feature_version,protocol_hash,sample_id,event_cluster_id,sample_time,window_start_time,target_settlement_time,horizon_secs,remaining_secs,strike_price,current_price,distance_to_strike_bps,remaining_volatility_bps,z_to_strike,model_version,raw_structural_up_probability,raw_structural_down_probability,fair_up_probability,fair_down_probability,up_probability,down_probability,up_expectancy_r,down_expectancy_r,pricing_ready,calibrated,shadow_actionable,blockers,base_features_json,order_book_features_json,cross_market_features_json";
pub(super) const MARKOUT_HEADER: &str = "schema_version,feature_version,protocol_hash,settlement_id,sample_id,event_cluster_id,sample_time,target_markout_time,actual_markout_time,settlement_price_source,lag_ms,timely,horizon_secs,entry_price,strike_price,settlement_price,up_win,outcome,up_result_r,raw_return_bps,mfe_bps,mae_bps,model_version,raw_structural_up_probability,raw_structural_down_probability,fair_up_probability,fair_down_probability,up_probability,down_probability,up_expectancy_r,down_expectancy_r,pricing_ready,calibrated,shadow_actionable,context_json";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct PendingTenMinutePricing {
    #[serde(default)]
    pub(super) feature_version: String,
    #[serde(default)]
    pub(super) protocol_hash: String,
    pub(super) sample_id: String,
    pub(super) event_cluster_id: String,
    pub(super) sample_time_ms: i64,
    pub(super) target_settlement_ms: i64,
    pub(super) entry_price: f64,
    pub(super) strike_price: f64,
    pub(super) best_price: f64,
    pub(super) worst_price: f64,
    pub(super) context: TenMinutePricingContextV1,
    pub(super) estimate: TenMinutePricingEstimateV1,
}

#[derive(Debug, Clone, PartialEq)]
#[cfg(test)]
pub(super) struct TenMinutePricingSettlement {
    pub sample_id: String,
    pub timely: bool,
    pub outcome: String,
    pub up_result_r: Option<f64>,
    pub compatibility: crate::settlement::SettlementCompatibilityContract,
}

pub(super) struct TenMinutePricingCollector {
    enabled: bool,
    sample_minutes: Vec<u32>,
    samples_path: PathBuf,
    #[cfg(test)]
    markouts_path: PathBuf,
    #[cfg(test)]
    pending_path: PathBuf,
    fair_model_path: PathBuf,
    feature_version: String,
    expected_protocol_hash: String,
    max_markout_lag_ms: i64,
    sample_capture_max_delay_ms: i64,
    #[cfg(test)]
    pending: VecDeque<PendingTenMinutePricing>,
    captured_sample_ids: HashSet<String>,
    #[cfg(test)]
    mode: SettlementLaneMode,
}

impl TenMinutePricingCollector {
    pub(super) fn new(config: &Config) -> Self {
        let settings = &config.ten_minute_pricing;
        #[cfg(test)]
        let pending_path = PathBuf::from(&settings.pending_path);
        #[cfg(test)]
        let markouts_path = PathBuf::from(&settings.markouts_path);
        let samples_path = PathBuf::from(&settings.samples_path);
        #[cfg(test)]
        let mode = config
            .settlement
            .mode(crate::config::SettlementLane::TenMinutePricing);
        #[cfg(test)]
        let mut pending = if mode == SettlementLaneMode::Kernel {
            VecDeque::new()
        } else {
            load_pending(&pending_path).unwrap_or_else(|error| {
                tracing::warn!(
                    "failed to restore ten-minute pricing pending state {}: {error:#}",
                    pending_path.display()
                );
                VecDeque::new()
            })
        };
        #[cfg(test)]
        if mode != SettlementLaneMode::Kernel {
            reconcile_settled_pending(&mut pending, &markouts_path, &pending_path);
        }
        let captured_sample_ids =
            super::settlement_reconciliation::load_csv_ids(&samples_path, "sample_id")
                .unwrap_or_else(|error| {
                    tracing::warn!(
                        "failed to restore ten-minute captured sample ids {}: {error:#}",
                        samples_path.display()
                    );
                    HashSet::new()
                });
        Self {
            enabled: settings.enabled,
            sample_minutes: settings.sample_minutes.clone(),
            samples_path,
            #[cfg(test)]
            markouts_path,
            #[cfg(test)]
            pending_path,
            fair_model_path: PathBuf::from(&config.ten_minute_candidate_mining.fair_model_path),
            feature_version: config.ten_minute_candidate_mining.feature_version.clone(),
            expected_protocol_hash:
                crate::research::ten_minute_candidates::state::candidate_protocol_hash(
                    &config.ten_minute_candidate_mining,
                    &crate::research::ten_minute_candidates::state::CandidateInputProtocol::from(
                        &config.ten_minute_pricing,
                    ),
                ),
            max_markout_lag_ms: settings.max_markout_lag_ms.max(0),
            sample_capture_max_delay_ms: settings.sample_capture_max_delay_ms.max(0),
            #[cfg(test)]
            pending,
            captured_sample_ids,
            #[cfg(test)]
            mode,
        }
    }

    #[cfg(test)]
    pub(super) fn observe_context(
        &mut self,
        context: TenMinutePricingContextV1,
    ) -> anyhow::Result<Option<String>> {
        self.observe_context_inner(context, None)
    }

    pub(super) fn observe_context_with_kernel(
        &mut self,
        context: TenMinutePricingContextV1,
        kernel: &mut crate::settlement::SettlementKernel,
    ) -> anyhow::Result<Option<String>> {
        self.observe_context_inner(context, Some(kernel))
    }

    fn observe_context_inner(
        &mut self,
        context: TenMinutePricingContextV1,
        kernel: Option<&mut crate::settlement::SettlementKernel>,
    ) -> anyhow::Result<Option<String>> {
        if !self.enabled {
            return Ok(None);
        }
        let base = &context.base;
        if !base.ready || !context.order_book.ready || !context.order_book.execution_grade {
            return Ok(None);
        }
        if base.window_start_ms < 0
            || base.target_settlement_ms <= context.generated_at_ms
            || !valid_price(base.current_price)
            || !valid_price(base.strike_price)
        {
            return Ok(None);
        }
        let elapsed_ms = context.generated_at_ms.saturating_sub(base.window_start_ms);
        let sample_minute = (elapsed_ms / 60_000) as u32;
        if !self.sample_minutes.contains(&sample_minute)
            || elapsed_ms.rem_euclid(60_000) > self.sample_capture_max_delay_ms
        {
            return Ok(None);
        }

        let sample_id = stable_sample_id(base.window_start_ms, context.generated_at_ms);
        let already_pending = {
            #[cfg(test)]
            {
                self.pending
                    .iter()
                    .any(|pending| pending.sample_id == sample_id)
            }
            #[cfg(not(test))]
            {
                false
            }
        };
        if self.captured_sample_ids.contains(&sample_id) || already_pending {
            return Ok(None);
        }
        let event_cluster_id = event_cluster_id(base.window_start_ms);
        let strike_price = base.strike_price.expect("validated strike price");
        #[cfg(test)]
        if let Some(existing) = self
            .pending
            .iter()
            .find(|pending| pending.event_cluster_id == event_cluster_id)
        {
            if existing.target_settlement_ms != base.target_settlement_ms
                || !same_contract_price(existing.strike_price, strike_price)
            {
                tracing::warn!(
                    event_cluster_id,
                    existing_strike = existing.strike_price,
                    rejected_strike = strike_price,
                    existing_target = existing.target_settlement_ms,
                    rejected_target = base.target_settlement_ms,
                    "rejected inconsistent ten-minute event contract"
                );
                return Ok(None);
            }
        }
        let fair_model = match load_frozen_fair_model(&self.fair_model_path) {
            Ok(model) => Some(model),
            Err(error)
                if error
                    .downcast_ref::<std::io::Error>()
                    .is_some_and(|error| error.kind() == std::io::ErrorKind::NotFound) =>
            {
                None
            }
            Err(error) => {
                tracing::warn!(
                    "failed to load ten-minute fair model {}: {error:#}",
                    self.fair_model_path.display()
                );
                None
            }
        };
        let estimate = estimate_pricing_probability(
            &context,
            fair_model.as_ref(),
            Some(&self.expected_protocol_hash),
        );
        let entry_price = base.current_price.expect("validated current price");
        let pending = PendingTenMinutePricing {
            feature_version: self.feature_version.clone(),
            protocol_hash: self.expected_protocol_hash.clone(),
            sample_id: sample_id.clone(),
            event_cluster_id: event_cluster_id.clone(),
            sample_time_ms: context.generated_at_ms,
            target_settlement_ms: base.target_settlement_ms,
            entry_price,
            strike_price,
            best_price: entry_price,
            worst_price: entry_price,
            context,
            estimate,
        };
        #[cfg(test)]
        if self.mode != SettlementLaneMode::Legacy {
            let kernel = kernel.context("ten-minute kernel is required outside legacy mode")?;
            let draft = super::ten_minute_pricing_settlement::task_draft(
                &pending,
                self.max_markout_lag_ms,
            )?;
            kernel.register(&draft, pending.sample_time_ms)?;
        }
        #[cfg(not(test))]
        {
            let kernel = kernel.context("ten-minute kernel is required")?;
            let draft = super::ten_minute_pricing_settlement::task_draft(
                &pending,
                self.max_markout_lag_ms,
            )?;
            kernel.register(&draft, pending.sample_time_ms)?;
        }
        #[cfg(test)]
        let uses_legacy_queue = self.mode != SettlementLaneMode::Kernel;
        #[cfg(test)]
        if uses_legacy_queue {
            self.pending.push_back(pending.clone());
            if let Err(error) = persist_pending(&self.pending_path, &self.pending) {
                self.pending.pop_back();
                return Err(error);
            }
        }
        if let Err(error) = append_sample(
            &self.samples_path,
            &self.feature_version,
            &self.expected_protocol_hash,
            &sample_id,
            &event_cluster_id,
            &pending.context,
            &pending.estimate,
        ) {
            #[cfg(test)]
            if uses_legacy_queue {
                self.pending.pop_back();
            }
            #[cfg(test)]
            if uses_legacy_queue
                && let Err(rollback_error) = persist_pending(&self.pending_path, &self.pending)
            {
                tracing::warn!(
                    "failed to roll back ten-minute pending after sample write failure: {rollback_error:#}"
                );
            }
            return Err(error);
        }
        self.captured_sample_ids.insert(sample_id.clone());
        Ok(Some(sample_id))
    }

    pub(super) fn should_sample(&self, window_start_ms: i64, as_of_ms: i64) -> bool {
        if !self.enabled || as_of_ms < window_start_ms {
            return false;
        }
        let sample_minute = (as_of_ms - window_start_ms) / 60_000;
        if sample_minute < 0
            || !self.sample_minutes.contains(&(sample_minute as u32))
            || (as_of_ms - window_start_ms).rem_euclid(60_000) > self.sample_capture_max_delay_ms
        {
            return false;
        }
        let sample_id = stable_sample_id(window_start_ms, as_of_ms);
        let already_pending = {
            #[cfg(test)]
            {
                self.pending
                    .iter()
                    .any(|pending| pending.sample_id == sample_id)
            }
            #[cfg(not(test))]
            {
                false
            }
        };
        !self.captured_sample_ids.contains(&sample_id) && !already_pending
    }

    #[cfg(test)]
    pub(super) fn observe_agg_trades(
        &mut self,
        trades: &[crate::liquidity::service::contracts::AggTradeSnapshot],
    ) -> anyhow::Result<Vec<TenMinutePricingSettlement>> {
        let mut ordered = trades
            .iter()
            .filter(|trade| trade.price.is_finite() && trade.price > 0.0)
            .collect::<Vec<_>>();
        ordered.sort_by(|left, right| {
            left.ts
                .cmp(&right.ts)
                .then_with(|| left.aggregate_trade_id.cmp(&right.aggregate_trade_id))
        });
        let mut settlements = Vec::new();
        for trade in ordered {
            settlements.extend(self.observe_price(trade.ts.timestamp_millis(), trade.price)?);
        }
        Ok(settlements)
    }

    #[cfg(test)]
    pub(super) fn observe_price(
        &mut self,
        now_ms: i64,
        price: f64,
    ) -> anyhow::Result<Vec<TenMinutePricingSettlement>> {
        if !self.enabled || !price.is_finite() || price <= 0.0 {
            return Ok(Vec::new());
        }
        for pending in &mut self.pending {
            if now_ms >= pending.sample_time_ms {
                pending.best_price = pending.best_price.max(price);
                pending.worst_price = pending.worst_price.min(price);
            }
        }

        let mut retained = VecDeque::with_capacity(self.pending.len());
        let mut settlements = Vec::new();
        while let Some(pending) = self.pending.pop_front() {
            if now_ms < pending.target_settlement_ms {
                retained.push_back(pending);
                continue;
            }
            let lag_ms = now_ms.saturating_sub(pending.target_settlement_ms);
            let timely = lag_ms <= self.max_markout_lag_ms;
            let (outcome, up_result_r, up_win) = if timely {
                let event_outcome = if same_contract_price(price, pending.strike_price) {
                    EventOutcome::Flat
                } else if price > pending.strike_price {
                    EventOutcome::Win
                } else {
                    EventOutcome::Loss
                };
                let up_win = event_outcome == EventOutcome::Win;
                (
                    match event_outcome {
                        EventOutcome::Win => "WIN",
                        EventOutcome::Loss => "LOSS",
                        EventOutcome::Flat => "FLAT",
                    },
                    Some(EventContractPayoff::standard().realized_r(event_outcome)),
                    Some(up_win),
                )
            } else {
                ("INVALID_LATE", None, None)
            };
            if let Err(error) = append_markout(
                &self.markouts_path,
                &pending,
                now_ms,
                lag_ms,
                timely,
                price,
                up_win,
                outcome,
                up_result_r,
            ) {
                retained.push_back(pending);
                retained.append(&mut self.pending);
                self.pending = retained;
                return Err(error);
            }
            let compatibility = crate::settlement::SettlementCompatibilityContract {
                settlement_id: crate::settlement::SettlementId::new(
                    crate::config::SettlementLane::TenMinutePricing,
                    settlement_id(&pending),
                )?,
                price,
                outcome: outcome.to_string(),
                lag_ms,
                mfe_bps: Some(log_return_bps(pending.entry_price, pending.best_price)),
                mae_bps: Some(log_return_bps(pending.entry_price, pending.worst_price)),
            };
            settlements.push(TenMinutePricingSettlement {
                sample_id: pending.sample_id,
                timely,
                outcome: outcome.to_string(),
                up_result_r,
                compatibility,
            });
        }
        self.pending = retained;
        if !settlements.is_empty() {
            persist_pending(&self.pending_path, &self.pending)?;
        }
        Ok(settlements)
    }

    #[cfg(test)]
    fn pending_len(&self) -> usize {
        self.pending.len()
    }

    #[cfg(test)]
    fn pending_sample_ids(&self) -> Vec<String> {
        self.pending
            .iter()
            .map(|pending| pending.sample_id.clone())
            .collect()
    }
}

pub(super) fn settlement_id(pending: &PendingTenMinutePricing) -> String {
    format!("{}-{}", pending.sample_id, pending.target_settlement_ms)
}

#[cfg(test)]
fn reconcile_settled_pending(
    pending: &mut VecDeque<PendingTenMinutePricing>,
    markouts_path: &Path,
    pending_path: &Path,
) {
    let settled =
        match super::settlement_reconciliation::load_csv_ids(markouts_path, "settlement_id") {
            Ok(settled) => settled,
            Err(error) => {
                tracing::warn!(
                    "failed to reconcile ten-minute pricing settlements {}: {error:#}",
                    markouts_path.display()
                );
                return;
            }
        };
    let before = pending.len();
    pending.retain(|sample| !settled.contains(&settlement_id(sample)));
    if pending.len() != before
        && let Err(error) = persist_pending(pending_path, pending)
    {
        tracing::warn!("failed to persist reconciled ten-minute pricing pending state: {error:#}");
    }
}

pub(super) fn stable_sample_id(window_start_ms: i64, as_of_ms: i64) -> String {
    let minute = as_of_ms.saturating_sub(window_start_ms).max(0) / 60_000;
    format!("tmp-v1-{window_start_ms}-{minute}")
}

fn event_cluster_id(window_start_ms: i64) -> String {
    format!("tmp-event-v1-{window_start_ms}")
}

fn append_sample(
    path: &Path,
    feature_version: &str,
    protocol_hash: &str,
    sample_id: &str,
    event_cluster_id: &str,
    context: &TenMinutePricingContextV1,
    estimate: &TenMinutePricingEstimateV1,
) -> anyhow::Result<()> {
    let base = &context.base;
    append_csv_row(
        path,
        SAMPLE_HEADER,
        &[
            "ten_minute_pricing_sample.v4".to_string(),
            feature_version.to_string(),
            protocol_hash.to_string(),
            sample_id.to_string(),
            event_cluster_id.to_string(),
            timestamp(base.generated_at_ms),
            timestamp(base.window_start_ms),
            timestamp(base.target_settlement_ms),
            ((base.target_settlement_ms - base.generated_at_ms).max(0) / 1_000).to_string(),
            base.remaining_secs.to_string(),
            format_optional(base.strike_price),
            format_optional(base.current_price),
            format_optional(base.distance_to_strike_bps),
            format_optional(base.remaining_volatility_bps),
            format_optional(base.z_to_strike),
            estimate.model_version.clone(),
            format_optional(estimate.raw_structural_up_probability),
            format_optional(estimate.raw_structural_down_probability),
            format_optional(estimate.fair_up_probability),
            format_optional(estimate.fair_down_probability),
            format_optional(estimate.up_probability),
            format_optional(estimate.down_probability),
            format_optional(estimate.up_expectancy_r),
            format_optional(estimate.down_expectancy_r),
            estimate.ready.to_string(),
            estimate.calibrated.to_string(),
            estimate.shadow_actionable.to_string(),
            estimate.blockers.join(";"),
            serde_json::to_string(base)?,
            serde_json::to_string(&context.order_book)?,
            serde_json::to_string(&context.cross_market)?,
        ],
        CsvHeaderPolicy::RotateTimestampedLegacyExtensionOnMismatch,
    )
}

#[allow(clippy::too_many_arguments)]
#[cfg(test)]
fn append_markout(
    path: &Path,
    pending: &PendingTenMinutePricing,
    actual_ms: i64,
    lag_ms: i64,
    timely: bool,
    settlement_price: f64,
    up_win: Option<bool>,
    outcome: &str,
    up_result_r: Option<f64>,
) -> anyhow::Result<()> {
    let fields = markout_fields(
        pending,
        actual_ms,
        lag_ms,
        timely,
        settlement_price,
        up_win,
        outcome,
        up_result_r,
    )?;
    append_csv_row(
        path,
        MARKOUT_HEADER,
        &fields,
        CsvHeaderPolicy::RotateTimestampedLegacyExtensionOnMismatch,
    )
}

#[allow(clippy::too_many_arguments)]
pub(super) fn markout_fields(
    pending: &PendingTenMinutePricing,
    actual_ms: i64,
    lag_ms: i64,
    timely: bool,
    settlement_price: f64,
    up_win: Option<bool>,
    outcome: &str,
    up_result_r: Option<f64>,
) -> anyhow::Result<Vec<String>> {
    let raw_return_bps = log_return_bps(pending.entry_price, settlement_price);
    let mfe_bps = log_return_bps(pending.entry_price, pending.best_price);
    let mae_bps = log_return_bps(pending.entry_price, pending.worst_price);
    Ok(vec![
        "ten_minute_pricing_markout.v4".to_string(),
        pending.feature_version.clone(),
        pending.protocol_hash.clone(),
        settlement_id(pending),
        pending.sample_id.clone(),
        pending.event_cluster_id.clone(),
        timestamp(pending.sample_time_ms),
        timestamp(pending.target_settlement_ms),
        timestamp(actual_ms),
        "AggTradeLast".to_string(),
        lag_ms.to_string(),
        timely.to_string(),
        ((pending.target_settlement_ms - pending.sample_time_ms).max(0) / 1_000).to_string(),
        format!("{:.8}", pending.entry_price),
        format!("{:.8}", pending.strike_price),
        format!("{settlement_price:.8}"),
        up_win.map(|value| value.to_string()).unwrap_or_default(),
        outcome.to_string(),
        up_result_r
            .map(|value| format!("{value:.6}"))
            .unwrap_or_default(),
        format!("{raw_return_bps:.6}"),
        format!("{mfe_bps:.6}"),
        format!("{mae_bps:.6}"),
        pending.estimate.model_version.clone(),
        format_optional(pending.estimate.raw_structural_up_probability),
        format_optional(pending.estimate.raw_structural_down_probability),
        format_optional(pending.estimate.fair_up_probability),
        format_optional(pending.estimate.fair_down_probability),
        format_optional(pending.estimate.up_probability),
        format_optional(pending.estimate.down_probability),
        format_optional(pending.estimate.up_expectancy_r),
        format_optional(pending.estimate.down_expectancy_r),
        pending.estimate.ready.to_string(),
        pending.estimate.calibrated.to_string(),
        pending.estimate.shadow_actionable.to_string(),
        serde_json::to_string(&pending.context)?,
    ])
}

fn valid_price(price: Option<f64>) -> bool {
    price.is_some_and(|value| value.is_finite() && value > 0.0)
}

pub(super) fn same_contract_price(left: f64, right: f64) -> bool {
    let tolerance = left.abs().max(right.abs()).max(1.0) * 1e-10;
    (left - right).abs() <= tolerance
}

fn format_optional(value: Option<f64>) -> String {
    value
        .filter(|value| value.is_finite())
        .map(|value| format!("{value:.8}"))
        .unwrap_or_default()
}

pub(super) fn log_return_bps(from: f64, to: f64) -> f64 {
    if from > 0.0 && to > 0.0 {
        (to / from).ln() * 10_000.0
    } else {
        0.0
    }
}

fn timestamp(timestamp_ms: i64) -> String {
    Utc.timestamp_millis_opt(timestamp_ms)
        .single()
        .map(|value| value.to_rfc3339_opts(chrono::SecondsFormat::Millis, true))
        .unwrap_or_else(|| timestamp_ms.to_string())
}

#[cfg(test)]
fn load_pending(path: &Path) -> anyhow::Result<VecDeque<PendingTenMinutePricing>> {
    let contents = match fs::read(path) {
        Ok(contents) => contents,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(VecDeque::new()),
        Err(error) => {
            return Err(error).with_context(|| format!("failed to read {}", path.display()));
        }
    };
    if contents.is_empty() {
        return Ok(VecDeque::new());
    }
    serde_json::from_slice(&contents)
        .with_context(|| format!("failed to decode {}", path.display()))
}

#[cfg(test)]
fn persist_pending(path: &Path, pending: &VecDeque<PendingTenMinutePricing>) -> anyhow::Result<()> {
    trading_infra::storage::atomic_json::write_compact(path, pending)
        .with_context(|| format!("failed to persist {}", path.display()))
}

#[cfg(test)]
mod tests {
    use std::{fs, path::PathBuf};

    use super::{TenMinutePricingCollector, stable_sample_id};
    use crate::app::ten_minute_pricing_settlement::{
        TenMinutePricingSettlementAdapter, resolve_ten_minute_payload,
    };
    use crate::{
        alpha::{
            TenMinuteCrossMarketFeaturesV1, TenMinuteOrderBookFeaturesV1, TenMinutePricingContextV1,
        },
        config::{Config, SettlementLane, SettlementLaneMode},
        settlement::{SettlementAdapter, SettlementEvidence, SettlementId, StoredSettlementResult},
        types::TenMinuteBaseFeaturesV1,
    };

    fn paths(label: &str) -> (PathBuf, PathBuf, PathBuf) {
        let root = std::env::temp_dir().join(format!(
            "ten-minute-pricing-{}-{}-{}",
            label,
            std::process::id(),
            chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default()
        ));
        (
            root.join("samples.csv"),
            root.join("markouts.csv"),
            root.join("pending.json"),
        )
    }

    fn config(label: &str) -> Config {
        let (samples, markouts, pending) = paths(label);
        let mut config = Config::default();
        config.settlement.lanes.ten_minute_pricing = SettlementLaneMode::Legacy;
        config.ten_minute_pricing.samples_path = samples.display().to_string();
        config.ten_minute_pricing.markouts_path = markouts.display().to_string();
        config.ten_minute_pricing.pending_path = pending.display().to_string();
        config.ten_minute_candidate_mining.fair_model_path = pending
            .with_file_name("fair-model.json")
            .display()
            .to_string();
        config.ten_minute_pricing.sample_minutes = vec![0, 3, 5, 8];
        config.ten_minute_pricing.max_markout_lag_ms = 5_000;
        config
    }

    fn context(generated_at_ms: i64) -> TenMinutePricingContextV1 {
        let mut base = TenMinuteBaseFeaturesV1::default();
        base.ready = true;
        base.blockers.clear();
        base.generated_at_ms = generated_at_ms;
        base.window_start_ms = 0;
        base.target_settlement_ms = 600_000;
        base.strike_price = Some(100.0);
        base.current_price = Some(100.5);
        base.distance_to_strike_bps = Some(49.875);
        base.remaining_secs = (600_000 - generated_at_ms) / 1_000;
        base.window_progress = generated_at_ms as f64 / 600_000.0;
        base.remaining_volatility_bps = Some(30.0);
        base.z_to_strike = Some(49.875 / 30.0);
        let mut order_book = TenMinuteOrderBookFeaturesV1::default();
        order_book.ready = true;
        order_book.blockers.clear();
        order_book.execution_grade = true;
        TenMinutePricingContextV1 {
            schema_version: "ten_minute_pricing_context.v1".to_string(),
            generated_at_ms,
            base,
            order_book,
            cross_market: TenMinuteCrossMarketFeaturesV1::default(),
        }
    }

    #[test]
    fn sample_id_is_stable_for_same_event_and_asof_time() {
        assert_eq!(stable_sample_id(0, 180_000), stable_sample_id(0, 180_000));
        assert_ne!(stable_sample_id(0, 180_000), stable_sample_id(0, 300_000));
    }

    #[test]
    fn collector_does_not_backfill_a_phase_after_capture_deadline() {
        let mut config = config("phase-deadline");
        config.ten_minute_pricing.sample_capture_max_delay_ms = 5_000;
        let mut collector = TenMinutePricingCollector::new(&config);

        assert!(!collector.should_sample(0, 5_001));
        assert_eq!(
            collector
                .observe_context(context(5_001))
                .expect("late phase is ignored"),
            None
        );
        assert_eq!(collector.pending_len(), 0);
    }

    #[test]
    fn collector_waits_for_ready_base_before_claiming_the_phase() {
        let config = config("ready-phase");
        let mut collector = TenMinutePricingCollector::new(&config);
        let mut not_ready = context(1_000);
        not_ready.order_book.ready = false;
        not_ready.order_book.execution_grade = false;
        not_ready.order_book.blockers = vec!["order_book_not_execution_grade".to_string()];
        not_ready.base.ready = false;
        not_ready.base.blockers = vec!["remaining_volatility_unavailable".to_string()];
        not_ready.base.remaining_volatility_bps = None;
        not_ready.base.z_to_strike = None;

        assert_eq!(
            collector
                .observe_context(not_ready)
                .expect("unready phase is ignored"),
            None
        );
        assert_eq!(collector.pending_len(), 0);

        assert!(
            collector
                .observe_context(context(2_000))
                .expect("ready phase is recorded")
                .is_some()
        );
        assert_eq!(collector.pending_len(), 1);
    }

    #[test]
    fn collector_binds_samples_to_feature_and_protocol_versions() {
        let config = config("provenance");
        let samples_path = PathBuf::from(&config.ten_minute_pricing.samples_path);
        let mut collector = TenMinutePricingCollector::new(&config);
        let expected_protocol_hash = collector.expected_protocol_hash.clone();

        collector
            .observe_context(context(1_000))
            .expect("record sample")
            .expect("sample id");

        let csv = fs::read_to_string(samples_path).expect("sample csv");
        let mut lines = csv.lines();
        let header = lines.next().expect("header");
        let row = lines.next().expect("row");
        assert!(header.contains("feature_version"));
        assert!(header.contains("protocol_hash"));
        assert!(row.contains(&config.ten_minute_candidate_mining.feature_version));
        assert!(row.contains(&expected_protocol_hash));
    }

    #[test]
    fn collector_persists_and_restores_pending_contract() {
        let config = config("restore");
        let pending_path = PathBuf::from(&config.ten_minute_pricing.pending_path);
        let mut collector = TenMinutePricingCollector::new(&config);

        let sample_id = collector
            .observe_context(context(1_000))
            .expect("record sample")
            .expect("sample id");
        assert_eq!(collector.pending_len(), 1);
        assert!(pending_path.exists());
        drop(collector);

        let restored = TenMinutePricingCollector::new(&config);
        assert_eq!(restored.pending_len(), 1);
        assert_eq!(restored.pending_sample_ids(), vec![sample_id]);
    }

    #[test]
    fn collector_reconciles_stale_pending_after_markout_was_already_written() {
        let config = config("restore-reconcile");
        let pending_path = PathBuf::from(&config.ten_minute_pricing.pending_path);
        let mut collector = TenMinutePricingCollector::new(&config);
        collector
            .observe_context(context(1_000))
            .expect("record sample");
        let stale_pending = fs::read(&pending_path).expect("pending before settlement");

        collector
            .observe_price(600_000, 101.0)
            .expect("write markout");
        fs::write(&pending_path, stale_pending).expect("simulate crash before pending checkpoint");

        let restored = TenMinutePricingCollector::new(&config);
        assert_eq!(restored.pending_len(), 0);
    }

    #[test]
    fn collector_rejects_strike_change_within_same_event() {
        let config = config("immutable-strike");
        let samples_path = PathBuf::from(&config.ten_minute_pricing.samples_path);
        let mut collector = TenMinutePricingCollector::new(&config);
        collector
            .observe_context(context(1_000))
            .expect("record first sample")
            .expect("first sample id");

        let mut changed = context(180_000);
        changed.base.strike_price = Some(101.0);
        let second = collector
            .observe_context(changed)
            .expect("reject changed strike without failing recorder");

        assert_eq!(second, None);
        assert_eq!(collector.pending_len(), 1);
        assert_eq!(
            fs::read_to_string(samples_path)
                .expect("sample csv")
                .lines()
                .count(),
            2
        );
    }

    fn agg_trade(ts_ms: i64, price: f64) -> crate::liquidity::service::contracts::AggTradeSnapshot {
        let ts = chrono::DateTime::from_timestamp_millis(ts_ms).expect("valid timestamp");
        crate::liquidity::service::contracts::AggTradeSnapshot {
            aggregate_trade_id: Some(ts_ms as u64),
            ts,
            price,
            quantity: 1.0,
            aggressive_buy: true,
            exchange_event_time: Some(ts),
            transaction_time: Some(ts),
            local_received_at: ts,
        }
    }

    #[test]
    fn collector_settles_only_from_first_post_boundary_agg_trade() {
        let config = config("agg-trade-settlement");
        let mut collector = TenMinutePricingCollector::new(&config);
        collector
            .observe_context(context(1_000))
            .expect("record sample");

        let before_boundary = collector
            .observe_agg_trades(&[agg_trade(599_999, 99.0)])
            .expect("ignore pre-boundary trade");
        assert!(before_boundary.is_empty());
        assert_eq!(collector.pending_len(), 1);

        let after_boundary = collector
            .observe_agg_trades(&[
                agg_trade(599_999, 99.0),
                agg_trade(600_001, 101.0),
                agg_trade(600_002, 98.0),
            ])
            .expect("settle from first post-boundary trade");
        assert_eq!(after_boundary.len(), 1);
        assert_eq!(after_boundary[0].outcome, "WIN");
        assert_eq!(collector.pending_len(), 0);
    }

    #[test]
    fn collector_settles_at_fixed_window_end_with_standard_payoff() {
        let config = config("settle");
        let samples_path = PathBuf::from(&config.ten_minute_pricing.samples_path);
        let markouts_path = PathBuf::from(&config.ten_minute_pricing.markouts_path);
        let mut collector = TenMinutePricingCollector::new(&config);
        collector
            .observe_context(context(1_000))
            .expect("record sample");

        let settlements = collector
            .observe_price(600_000, 101.0)
            .expect("settle sample");

        assert_eq!(settlements.len(), 1);
        assert!(settlements[0].timely);
        assert_eq!(settlements[0].outcome, "WIN");
        assert_eq!(settlements[0].up_result_r, Some(0.8));
        assert_eq!(collector.pending_len(), 0);
        assert!(
            fs::read_to_string(samples_path)
                .unwrap()
                .contains("ten_minute_base.v1")
        );
        let markouts = fs::read_to_string(markouts_path).unwrap();
        assert!(markouts.contains("WIN"));
        assert!(markouts.contains("0.800000"));
    }

    #[test]
    fn collector_labels_equal_strike_as_flat_loss() {
        let config = config("flat");
        let markouts_path = PathBuf::from(&config.ten_minute_pricing.markouts_path);
        let mut collector = TenMinutePricingCollector::new(&config);
        collector
            .observe_context(context(1_000))
            .expect("record sample");

        let settlements = collector
            .observe_price(600_000, 100.0)
            .expect("settle flat sample");

        assert_eq!(settlements[0].outcome, "FLAT");
        assert_eq!(settlements[0].up_result_r, Some(-1.0));
        assert!(fs::read_to_string(markouts_path).unwrap().contains("FLAT"));
    }

    #[test]
    fn collector_treats_same_tick_roundoff_as_flat_loss() {
        let config = config("flat-roundoff");
        let markouts_path = PathBuf::from(&config.ten_minute_pricing.markouts_path);
        let mut collector = TenMinutePricingCollector::new(&config);
        collector
            .observe_context(context(1_000))
            .expect("record")
            .expect("sample");

        let settlements = collector
            .observe_agg_trades(&[agg_trade(600_001, 100.0 + 1e-11)])
            .expect("settle");

        assert_eq!(settlements.len(), 1);
        assert_eq!(settlements[0].outcome, "FLAT");
        assert_eq!(settlements[0].up_result_r, Some(-1.0));
        let csv = fs::read_to_string(markouts_path).expect("markout csv");
        assert!(csv.contains(",FLAT,-1.000000,"));
    }

    #[test]
    fn late_settlement_is_recorded_without_fake_realized_return() {
        let config = config("late");
        let markouts_path = PathBuf::from(&config.ten_minute_pricing.markouts_path);
        let mut collector = TenMinutePricingCollector::new(&config);
        collector
            .observe_context(context(1_000))
            .expect("record sample");

        let settlements = collector
            .observe_price(606_000, 101.0)
            .expect("record late settlement");

        assert_eq!(settlements[0].outcome, "INVALID_LATE");
        assert_eq!(settlements[0].up_result_r, None);
        assert!(
            fs::read_to_string(markouts_path)
                .unwrap()
                .contains("INVALID_LATE")
        );
    }

    fn adapter_evidence(
        external_id: &str,
        actual_ts_ms: i64,
        price: f64,
        timely: bool,
        high_price: Option<f64>,
        low_price: Option<f64>,
    ) -> SettlementEvidence {
        SettlementEvidence {
            settlement_id: SettlementId::new(SettlementLane::TenMinutePricing, external_id)
                .unwrap(),
            aggregate_trade_id: 7,
            source: "AggTradeLast".into(),
            target_ts_ms: 600_000,
            actual_ts_ms,
            price,
            lag_ms: actual_ts_ms - 600_000,
            timely,
            aggressive_buy: None,
            high_price,
            high_ts_ms: high_price.map(|_| actual_ts_ms),
            low_price,
            low_ts_ms: low_price.map(|_| actual_ts_ms),
        }
    }

    #[test]
    fn ten_minute_adapter_matches_legacy_win_loss_flat_and_late_rows() {
        for (label, actual_ts_ms, price) in [
            ("adapter-win", 600_001, 101.0),
            ("adapter-loss", 600_001, 99.0),
            ("adapter-flat", 600_001, 100.0),
            ("adapter-late", 606_000, 101.0),
        ] {
            let config = config(label);
            let markouts_path = PathBuf::from(&config.ten_minute_pricing.markouts_path);
            let mut collector = TenMinutePricingCollector::new(&config);
            collector.observe_context(context(1_000)).unwrap();
            let payload = collector.pending.front().unwrap().clone();
            collector.observe_price(actual_ts_ms, price).unwrap();
            let legacy = fs::read_to_string(&markouts_path).unwrap();
            let legacy_fields =
                trading_infra::storage::csv::parse_line(legacy.lines().nth(1).expect("legacy row"));
            let evidence = adapter_evidence(
                &super::settlement_id(&payload),
                actual_ts_ms,
                price,
                actual_ts_ms - 600_000 <= 5_000,
                Some(price),
                Some(price),
            );

            let adapter = resolve_ten_minute_payload(&payload, &evidence).unwrap();

            assert_eq!(adapter.fields, legacy_fields, "{label}");
        }
    }

    #[test]
    fn ten_minute_adapter_matches_legacy_mfe_and_mae() {
        let config = config("adapter-extrema");
        let markouts_path = PathBuf::from(&config.ten_minute_pricing.markouts_path);
        let mut collector = TenMinutePricingCollector::new(&config);
        collector.observe_context(context(1_000)).unwrap();
        let payload = collector.pending.front().unwrap().clone();
        collector.observe_price(300_000, 105.0).unwrap();
        collector.observe_price(400_000, 95.0).unwrap();
        collector.observe_price(600_001, 101.0).unwrap();
        let legacy = fs::read_to_string(markouts_path).unwrap();
        let legacy_fields =
            trading_infra::storage::csv::parse_line(legacy.lines().nth(1).expect("legacy row"));
        let evidence = adapter_evidence(
            &super::settlement_id(&payload),
            600_001,
            101.0,
            true,
            Some(105.0),
            Some(95.0),
        );

        let adapter = resolve_ten_minute_payload(&payload, &evidence).unwrap();

        assert_eq!(adapter.fields, legacy_fields);
        assert_eq!(
            adapter.fields[20],
            format!("{:.6}", (105.0_f64 / 100.5).ln() * 10_000.0)
        );
        assert_eq!(
            adapter.fields[21],
            format!("{:.6}", (95.0_f64 / 100.5).ln() * 10_000.0)
        );
    }

    #[test]
    fn ten_minute_kernel_restart_does_not_duplicate_csv_row() {
        let mut config = config("adapter-dedupe");
        config.settlement.lanes.ten_minute_pricing = SettlementLaneMode::Legacy;
        let markouts_path = PathBuf::from(&config.ten_minute_pricing.markouts_path);
        let mut collector = TenMinutePricingCollector::new(&config);
        collector.observe_context(context(1_000)).unwrap();
        let payload = collector.pending.front().unwrap().clone();
        let evidence = adapter_evidence(
            &super::settlement_id(&payload),
            600_001,
            101.0,
            true,
            Some(101.0),
            Some(101.0),
        );
        let resolved = resolve_ten_minute_payload(&payload, &evidence).unwrap();
        let stored = StoredSettlementResult {
            settlement_id: evidence.settlement_id.clone(),
            result_version: "ten_minute_pricing_result.v1".into(),
            result_json: serde_json::to_value(resolved).unwrap(),
            created_at_ms: 600_001,
            acknowledged_at_ms: None,
        };

        let mut first = TenMinutePricingSettlementAdapter::new(markouts_path.clone());
        let first_receipt = first.deliver(&stored).unwrap();
        drop(first);
        let mut restarted = TenMinutePricingSettlementAdapter::new(markouts_path.clone());
        let second_receipt = restarted.deliver(&stored).unwrap();

        assert!(!first_receipt.already_present);
        assert!(second_receipt.already_present);
        assert_eq!(
            fs::read_to_string(markouts_path).unwrap().lines().count(),
            2
        );
    }

    #[test]
    fn ten_minute_lane_modes_control_pending_and_kernel_registration() {
        for (label, mode, expected_pending, expected_kernel_tasks) in [
            ("mode-legacy", SettlementLaneMode::Legacy, 1, 0),
            ("mode-shadow", SettlementLaneMode::Shadow, 1, 1),
            ("mode-kernel", SettlementLaneMode::Kernel, 0, 1),
        ] {
            let mut config = config(label);
            config.settlement.database_path =
                PathBuf::from(&config.ten_minute_pricing.pending_path)
                    .with_file_name("settlement.sqlite3")
                    .display()
                    .to_string();
            config.settlement.lanes.ten_minute_pricing = mode;
            let store = crate::settlement::SqliteSettlementStore::open(
                &config.settlement.database_path,
                5_000,
            )
            .unwrap();
            let mut kernel = crate::settlement::SettlementKernel::new(store);
            let mut collector = TenMinutePricingCollector::new(&config);

            collector
                .observe_context_with_kernel(context(1_000), &mut kernel)
                .unwrap()
                .expect("sample");

            assert_eq!(collector.pending_len(), expected_pending, "{label}");
            assert_eq!(
                kernel.store().nonterminal_tasks().unwrap().len(),
                expected_kernel_tasks,
                "{label}"
            );
        }
    }

    #[test]
    fn collector_records_separate_raw_and_strictly_prior_fair_probabilities() {
        let config = config("fair-model");
        let model_path = PathBuf::from(&config.ten_minute_candidate_mining.fair_model_path);
        let samples_path = PathBuf::from(&config.ten_minute_pricing.samples_path);
        let mut collector = TenMinutePricingCollector::new(&config);
        let expected_protocol_hash = collector.expected_protocol_hash.clone();
        let model = crate::alpha::FrozenTenMinuteFairModel {
            schema_version: "ten-minute-fair-model.v2".to_string(),
            model_version: "test-fair".to_string(),
            protocol_hash: expected_protocol_hash,
            trained_through_ms: 500,
            feature_specs: Vec::new(),
            coefficients: vec![1.0],
            platt_intercept: 0.0,
            platt_slope: 1.0,
            training_summary: Default::default(),
            actionable_sample_minutes: vec![0],
            shadow_actionable: false,
        };
        trading_infra::storage::atomic_json::write_pretty_durable(&model_path, &model)
            .expect("write model");

        collector
            .observe_context(context(1_000))
            .expect("record calibrated sample");

        let csv = fs::read_to_string(samples_path).expect("sample csv");
        assert!(csv.contains("raw_structural_up_probability"));
        assert!(csv.contains("fair_up_probability"));
        assert!(csv.contains("test-fair"));
    }
}
