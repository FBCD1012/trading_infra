use std::{
    collections::{HashSet, VecDeque},
    path::PathBuf,
};

use anyhow::Context;
use chrono::{TimeZone, Utc};
use serde::{Deserialize, Serialize};

use super::{
    polymarket_context::two_leg::{
        AsOfDirectionalQuote, DirectionalContractIdentity, LegStatus, PolyTwoLegPairV1,
    },
    recorder::RuntimeRecorder,
};
#[cfg(test)]
use crate::config::SettlementLaneMode;
use crate::{
    alpha::{
        FusionFilterStateV1, FusionObservationV1, PolyMarkovObservation, TenMinutePricingContextV1,
        build_binance_ten_minute_probability, load_frozen_cross_market_fusion_model,
        load_frozen_fair_model, load_frozen_poly_markov_model, project_poly_path,
        update_fused_probability,
    },
    config::Config,
    event_contract::{
        EventContractPayoff, EventOutcome, SETTLEMENT_PRICE_PROTOCOL, up_contract_outcome,
    },
    features::poly_two_leg_time::{SamplePhase, TwoLegTimeProtocol},
    slo::FeedObservation,
};
#[cfg(test)]
use std::{fs, path::Path};
use trading_infra::storage::managed_csv::CsvHeaderPolicy;
#[cfg(test)]
use trading_infra::storage::managed_csv::prepare_csv_header;

const SAMPLE_SCHEMA_VERSION: &str = "poly_two_leg_sample.v2";
const MARKOUT_SCHEMA_VERSION: &str = "poly_two_leg_markout.v3";
const FEATURE_VERSION: &str = "poly-two-leg-context-v3-anchor";
const PROTOCOL_VERSION: &str = "poly-two-leg-time-v1";
const FUSION_PROTOCOL_VERSION: &str = "cross-market-fusion-v1";

const SAMPLE_HEADER: &str = "schema_version,run_id,sample_id,event_cluster_id,sample_phase,sample_time,window_start_time,target_settlement_time,strike_price,current_price,intermediate_price,first_market_key,first_contract_start_ms,first_contract_end_ms,first_up_asset_id,first_down_asset_id,first_status,first_quote_event_ms,first_quote_received_ms,first_quote_age_ms,first_up_probability,first_down_probability,first_spread,second_market_key,second_contract_start_ms,second_contract_end_ms,second_up_asset_id,second_down_asset_id,second_status,second_quote_event_ms,second_quote_received_ms,second_quote_age_ms,second_up_probability,second_down_probability,second_spread,raw_poly_ready,poly_pair_ready,poly_path_up_probability,poly_path_ready,poly_backoff_level,binance_raw_up_probability,binance_fair_up_probability,binance_ready,fused_up_probability,fused_uncertainty,fused_ready,fused_backoff_level,protocol_version,feature_version,markov_model_version,binance_model_version,fusion_model_version,channel_blockers,blockers,active_leg_up_probability,z_to_strike,active_leg_quote_age_ms,active_leg_spread,remaining_volatility_bps,probability_change_10s,probability_change_30s,pricing_context_json,pair_json";
pub(super) const MARKOUT_HEADER: &str = "schema_version,settlement_id,run_id,sample_id,event_cluster_id,sample_phase,sample_time,target_markout_time,actual_markout_time,settlement_price_source,settlement_price_protocol,lag_ms,timely,strike_price,settlement_price,up_win,outcome,up_result_r,entry_price,raw_return_bps,mfe_bps,mae_bps,intermediate_price,poly_path_up_probability,poly_path_ready,poly_backoff_level,binance_raw_up_probability,binance_fair_up_probability,binance_ready,fused_up_probability,fused_uncertainty,fused_ready,fused_backoff_level,markov_model_version,binance_model_version,fusion_model_version,channel_blockers,protocol_version,feature_version,active_leg_up_probability,z_to_strike,active_leg_quote_age_ms,active_leg_spread,remaining_volatility_bps,probability_change_10s,probability_change_30s,pricing_context_json,pair_json";

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct ProbabilityChannelSnapshot {
    poly_path_up_probability: Option<f64>,
    poly_path_ready: bool,
    poly_backoff_level: String,
    binance_raw_up_probability: Option<f64>,
    binance_fair_up_probability: Option<f64>,
    binance_ready: bool,
    fused_up_probability: Option<f64>,
    fused_uncertainty: Option<f64>,
    fused_ready: bool,
    fused_backoff_level: String,
    markov_model_version: String,
    binance_model_version: String,
    fusion_model_version: String,
    blockers: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct PendingPolyTwoLegSample {
    pub(super) run_id: String,
    pub(super) sample_id: String,
    pub(super) event_cluster_id: String,
    pub(super) phase: SamplePhase,
    pub(super) sample_time_ms: i64,
    pub(super) target_settlement_ms: i64,
    pub(super) strike_price: f64,
    pub(super) entry_price: f64,
    pub(super) intermediate_price: Option<f64>,
    pub(super) best_price: f64,
    pub(super) worst_price: f64,
    pub(super) pair: PolyTwoLegPairV1,
    #[serde(default)]
    pub(super) pricing_context: Option<TenMinutePricingContextV1>,
    #[serde(default)]
    probability_channels: ProbabilityChannelSnapshot,
}

#[derive(Debug, Clone, PartialEq)]
#[cfg(test)]
pub(super) struct PolyTwoLegSettlement {
    pub outcome: String,
    pub up_result_r: Option<f64>,
    pub compatibility: crate::settlement::SettlementCompatibilityContract,
}

pub(super) struct PolyTwoLegSampleCollector {
    enabled: bool,
    run_id: String,
    samples_path: PathBuf,
    #[cfg(test)]
    markouts_path: PathBuf,
    #[cfg(test)]
    pending_path: PathBuf,
    markov_model_path: PathBuf,
    fusion_model_path: PathBuf,
    fair_model_path: PathBuf,
    expected_binance_protocol_hash: String,
    slo_dir: PathBuf,
    phase_capture_delay_ms: i64,
    phase_finalize_after_ms: i64,
    max_markout_lag_ms: i64,
    #[cfg(test)]
    pending: VecDeque<PendingPolyTwoLegSample>,
    kernel_context_history: VecDeque<PendingPolyTwoLegSample>,
    captured_sample_ids: HashSet<String>,
    #[cfg(test)]
    mode: SettlementLaneMode,
    last_persistence_error: Option<String>,
}

impl PolyTwoLegSampleCollector {
    pub(super) fn new(config: &Config) -> Self {
        let settings = &config.poly_two_leg_research;
        #[cfg(test)]
        let pending_path = PathBuf::from(&settings.pending_path);
        #[cfg(test)]
        let markouts_path = PathBuf::from(&settings.markouts_path);
        let samples_path = PathBuf::from(&settings.samples_path);
        #[cfg(test)]
        let mode = config
            .settlement
            .mode(crate::config::SettlementLane::PolyTwoLeg);
        #[cfg(test)]
        let mut pending = if mode == SettlementLaneMode::Kernel {
            VecDeque::new()
        } else {
            load_pending(&pending_path).unwrap_or_else(|error| {
                tracing::warn!(
                    "failed to restore Polymarket two-leg pending state {}: {error:#}",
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
                        "failed to restore Polymarket two-leg sample ids {}: {error:#}",
                        samples_path.display()
                    );
                    HashSet::new()
                });
        #[cfg(test)]
        if let Err(error) = prepare_csv_header(
            &markouts_path,
            MARKOUT_HEADER,
            CsvHeaderPolicy::RotateTimestampedLegacyExtensionOnMismatch,
        ) {
            tracing::warn!("failed to prepare Polymarket two-leg markout CSV: {error:#}");
        }
        Self {
            enabled: settings.enabled,
            run_id: format!(
                "poly-two-leg-{}-{}",
                Utc::now().timestamp_millis(),
                std::process::id()
            ),
            samples_path,
            #[cfg(test)]
            markouts_path,
            #[cfg(test)]
            pending_path,
            markov_model_path: PathBuf::from(&settings.markov_model_path),
            fusion_model_path: PathBuf::from(&settings.fusion_model_path),
            fair_model_path: PathBuf::from(&config.ten_minute_candidate_mining.fair_model_path),
            expected_binance_protocol_hash:
                crate::research::ten_minute_candidates::state::candidate_protocol_hash(
                    &config.ten_minute_candidate_mining,
                    &crate::research::ten_minute_candidates::state::CandidateInputProtocol::from(
                        &config.ten_minute_pricing,
                    ),
                ),
            slo_dir: PathBuf::from(&config.slo.artifacts_dir),
            phase_capture_delay_ms: settings.phase_capture_delay_ms.clamp(0, 59_999),
            phase_finalize_after_ms: settings
                .phase_finalize_after_ms
                .clamp(settings.phase_capture_delay_ms.max(0), 59_999),
            max_markout_lag_ms: settings.max_markout_lag_ms.max(0),
            #[cfg(test)]
            pending,
            kernel_context_history: VecDeque::new(),
            captured_sample_ids,
            #[cfg(test)]
            mode,
            last_persistence_error: None,
        }
    }

    pub(super) fn should_sample(&self, window_start_ms: i64, as_of_ms: i64) -> bool {
        if !self.enabled {
            return false;
        }
        let protocol = TwoLegTimeProtocol::for_window_start(window_start_ms);
        let Some(phase) = protocol.phase_at(as_of_ms) else {
            return false;
        };
        if phase_elapsed_ms(protocol, phase, as_of_ms) < self.phase_capture_delay_ms {
            return false;
        }
        let sample_id = stable_sample_id(window_start_ms, phase);
        !self.captured_sample_ids.contains(&sample_id)
            && !self
                .captured_samples()
                .any(|pending| pending.sample_id == sample_id)
    }

    #[cfg(test)]
    #[allow(clippy::too_many_arguments)]
    pub(super) fn observe_pair(
        &mut self,
        phase: SamplePhase,
        sample_time_ms: i64,
        strike_price: f64,
        current_price: f64,
        pair: PolyTwoLegPairV1,
        recorder: &RuntimeRecorder,
    ) -> anyhow::Result<Option<String>> {
        self.observe_pair_with_context(
            phase,
            sample_time_ms,
            strike_price,
            current_price,
            pair,
            None,
            recorder,
        )
    }

    #[cfg(test)]
    #[allow(clippy::too_many_arguments)]
    pub(super) fn observe_pair_with_context(
        &mut self,
        phase: SamplePhase,
        sample_time_ms: i64,
        strike_price: f64,
        current_price: f64,
        pair: PolyTwoLegPairV1,
        pricing_context: Option<&TenMinutePricingContextV1>,
        recorder: &RuntimeRecorder,
    ) -> anyhow::Result<Option<String>> {
        self.observe_pair_inner(
            phase,
            sample_time_ms,
            strike_price,
            current_price,
            pair,
            pricing_context,
            recorder,
            None,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn observe_pair_with_kernel(
        &mut self,
        phase: SamplePhase,
        sample_time_ms: i64,
        strike_price: f64,
        current_price: f64,
        pair: PolyTwoLegPairV1,
        pricing_context: Option<&TenMinutePricingContextV1>,
        recorder: &RuntimeRecorder,
        kernel: &mut crate::settlement::SettlementKernel,
    ) -> anyhow::Result<Option<String>> {
        self.observe_pair_inner(
            phase,
            sample_time_ms,
            strike_price,
            current_price,
            pair,
            pricing_context,
            recorder,
            Some(kernel),
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn observe_pair_inner(
        &mut self,
        phase: SamplePhase,
        sample_time_ms: i64,
        strike_price: f64,
        current_price: f64,
        pair: PolyTwoLegPairV1,
        pricing_context: Option<&TenMinutePricingContextV1>,
        recorder: &RuntimeRecorder,
        kernel: Option<&mut crate::settlement::SettlementKernel>,
    ) -> anyhow::Result<Option<String>> {
        if !self.enabled {
            return Ok(None);
        }
        if pair.protocol.phase_at(sample_time_ms) != Some(phase) {
            return Ok(None);
        }
        if !valid_price(strike_price) || !valid_price(current_price) {
            return Ok(None);
        }
        if !active_leg_ready(&pair, phase)
            && phase_elapsed_ms(pair.protocol, phase, sample_time_ms) < self.phase_finalize_after_ms
        {
            return Ok(None);
        }
        let sample_id = stable_sample_id(pair.protocol.window_start_ms, phase);
        if self.captured_sample_ids.contains(&sample_id)
            || self
                .captured_samples()
                .any(|pending| pending.sample_id == sample_id)
        {
            return Ok(None);
        }
        let event_cluster_id = event_cluster_id(pair.protocol.window_start_ms);
        if let Some(existing) = self
            .captured_samples()
            .find(|pending| pending.event_cluster_id == event_cluster_id)
        {
            if existing.target_settlement_ms != pair.protocol.settlement_ms
                || !same_contract_price(existing.strike_price, strike_price)
            {
                tracing::warn!(
                    event_cluster_id,
                    existing_strike = existing.strike_price,
                    rejected_strike = strike_price,
                    existing_target = existing.target_settlement_ms,
                    rejected_target = pair.protocol.settlement_ms,
                    "rejected inconsistent Polymarket two-leg event contract"
                );
                return Ok(None);
            }
        }
        let intermediate_price = match phase {
            SamplePhase::M5 => Some(current_price),
            SamplePhase::M8 => self
                .captured_samples()
                .find(|pending| pending.event_cluster_id == event_cluster_id)
                .and_then(|pending| pending.intermediate_price),
            SamplePhase::M0 | SamplePhase::M3 => None,
        };
        let probability_channels = self.project_probability_channels(
            &sample_id,
            &event_cluster_id,
            phase,
            sample_time_ms,
            &pair,
            pricing_context,
        );
        let fields = sample_fields(
            &self.run_id,
            &sample_id,
            &event_cluster_id,
            phase,
            sample_time_ms,
            strike_price,
            current_price,
            intermediate_price,
            &pair,
            &probability_channels,
            pricing_context,
        )?;
        anyhow::ensure!(
            fields.len() == SAMPLE_HEADER.split(',').count(),
            "Poly two-leg sample schema/row width mismatch"
        );
        let pending = PendingPolyTwoLegSample {
            run_id: self.run_id.clone(),
            sample_id: sample_id.clone(),
            event_cluster_id,
            phase,
            sample_time_ms,
            target_settlement_ms: pair.protocol.settlement_ms,
            strike_price,
            entry_price: current_price,
            intermediate_price,
            best_price: current_price,
            worst_price: current_price,
            pair,
            pricing_context: pricing_context.cloned(),
            probability_channels,
        };
        #[cfg(test)]
        if self.mode != SettlementLaneMode::Legacy {
            let kernel = kernel.context("two-leg kernel is required outside legacy mode")?;
            let draft =
                super::poly_two_leg_settlement::task_draft(&pending, self.max_markout_lag_ms)?;
            kernel.register(&draft, sample_time_ms)?;
        }
        #[cfg(not(test))]
        {
            let kernel = kernel.context("two-leg kernel is required")?;
            let draft =
                super::poly_two_leg_settlement::task_draft(&pending, self.max_markout_lag_ms)?;
            kernel.register(&draft, sample_time_ms)?;
        }
        #[cfg(test)]
        let uses_legacy_queue = self.mode != SettlementLaneMode::Kernel;
        #[cfg(test)]
        if uses_legacy_queue {
            self.pending.push_back(pending.clone());
            if let Err(error) = persist_pending(&self.pending_path, &self.pending) {
                self.pending.pop_back();
                self.record_persistence_failure(&error);
                return Err(error);
            }
        }
        #[cfg(test)]
        if !uses_legacy_queue {
            self.kernel_context_history
                .retain(|sample| sample.target_settlement_ms >= sample_time_ms);
            self.kernel_context_history.push_back(pending.clone());
        }
        #[cfg(not(test))]
        {
            self.kernel_context_history
                .retain(|sample| sample.target_settlement_ms >= sample_time_ms);
            self.kernel_context_history.push_back(pending.clone());
        }
        if let Err(error) = recorder.record_csv_row_confirmed(
            &self.samples_path,
            SAMPLE_HEADER,
            fields,
            CsvHeaderPolicy::RotateTimestampedLegacyExtensionOnMismatch,
        ) {
            #[cfg(test)]
            if uses_legacy_queue {
                self.pending.pop_back();
            }
            #[cfg(test)]
            if !uses_legacy_queue {
                self.kernel_context_history.pop_back();
            }
            #[cfg(not(test))]
            self.kernel_context_history.pop_back();
            #[cfg(test)]
            if uses_legacy_queue
                && let Err(rollback_error) = persist_pending(&self.pending_path, &self.pending)
            {
                self.record_persistence_failure(&rollback_error);
            }
            self.record_persistence_failure(&error);
            return Err(error);
        }
        self.captured_sample_ids.insert(sample_id.clone());
        Ok(Some(sample_id))
    }

    fn project_probability_channels(
        &self,
        sample_id: &str,
        event_cluster_id: &str,
        phase: SamplePhase,
        sample_time_ms: i64,
        pair: &PolyTwoLegPairV1,
        pricing_context: Option<&TenMinutePricingContextV1>,
    ) -> ProbabilityChannelSnapshot {
        let mut channels = ProbabilityChannelSnapshot::default();
        let active_quote = match phase {
            SamplePhase::M0 | SamplePhase::M3 => pair.first_leg_quote.as_ref(),
            SamplePhase::M5 | SamplePhase::M8 => pair.second_leg_quote.as_ref(),
        };

        if let Some(context) = pricing_context {
            let fair_model = match load_frozen_fair_model(&self.fair_model_path) {
                Ok(model) => Some(model),
                Err(error) if missing_file(&error) => None,
                Err(error) => {
                    channels
                        .blockers
                        .push(format!("binance_model_rejected:{error}"));
                    None
                }
            };
            let binance = build_binance_ten_minute_probability(
                context,
                fair_model.as_ref(),
                &self.expected_binance_protocol_hash,
                false,
            );
            channels.binance_raw_up_probability = binance.raw_up_probability;
            channels.binance_fair_up_probability = binance.fair_up_probability;
            channels.binance_ready = binance.ready;
            channels.binance_model_version = binance.model_version.unwrap_or_default();
            channels.blockers.extend(
                binance
                    .blockers
                    .into_iter()
                    .map(|item| format!("binance:{item}")),
            );
        } else {
            channels
                .blockers
                .push("binance_context_missing".to_string());
        }

        match (
            active_quote,
            pricing_context
                .and_then(|context| context.base.z_to_strike)
                .filter(|value| value.is_finite()),
        ) {
            (Some(active_quote), Some(z_to_strike)) => {
                match load_frozen_poly_markov_model(&self.markov_model_path) {
                    Ok(model) => {
                        channels.markov_model_version = model.model_version.clone();
                        let projection = project_poly_path(
                            &model,
                            &PolyMarkovObservation {
                                observation_id: sample_id.to_string(),
                                sample_time_ms,
                                phase,
                                z_to_strike,
                                remaining_volatility_bps: pricing_context
                                    .and_then(|context| context.base.remaining_volatility_bps)
                                    .unwrap_or(f64::NAN),
                                leg_up_probability: active_quote.up_probability,
                            },
                            PROTOCOL_VERSION,
                        );
                        channels.poly_path_up_probability = projection.up_probability;
                        channels.poly_path_ready = projection.ready;
                        channels.poly_backoff_level = projection.backoff_level;
                        channels.blockers.extend(
                            projection
                                .blockers
                                .into_iter()
                                .map(|item| format!("poly:{item}")),
                        );
                    }
                    Err(error) if missing_file(&error) => {
                        channels.blockers.push("poly_model_missing".to_string());
                    }
                    Err(error) => channels
                        .blockers
                        .push(format!("poly_model_rejected:{error}")),
                }
            }
            (None, _) => channels
                .blockers
                .push("active_poly_quote_missing".to_string()),
            (Some(_), None) => channels.blockers.push(if pricing_context.is_some() {
                "z_to_strike_missing".to_string()
            } else {
                "poly_markov_context_missing".to_string()
            }),
        }

        if channels.poly_path_ready
            && channels.binance_ready
            && let (Some(active_quote), Some(context)) = (active_quote, pricing_context)
        {
            match load_frozen_cross_market_fusion_model(&self.fusion_model_path) {
                Ok(model) => {
                    channels.fusion_model_version = model.model_version.clone();
                    let mut state = self.fusion_state_for_event(event_cluster_id);
                    let fused = update_fused_probability(
                        &model,
                        &FusionObservationV1 {
                            observation_id: sample_id.to_string(),
                            sample_time_ms,
                            poly_observed_ms: active_quote.quote_event_ms,
                            binance_observed_ms: context.generated_at_ms,
                            phase,
                            poly_up_probability: channels.poly_path_up_probability,
                            binance_up_probability: channels.binance_fair_up_probability,
                        },
                        FUSION_PROTOCOL_VERSION,
                        &mut state,
                    );
                    channels.fused_up_probability = fused.fused_up_probability;
                    channels.fused_uncertainty = fused.uncertainty;
                    channels.fused_ready = fused.ready;
                    channels.fused_backoff_level = fused.backoff_level;
                    channels.blockers.extend(
                        fused
                            .blockers
                            .into_iter()
                            .map(|item| format!("fusion:{item}")),
                    );
                }
                Err(error) if missing_file(&error) => {
                    channels.blockers.push("fusion_model_missing".to_string());
                }
                Err(error) => channels
                    .blockers
                    .push(format!("fusion_model_rejected:{error}")),
            }
        } else {
            channels
                .blockers
                .push("fusion_inputs_not_ready".to_string());
        }
        channels.blockers.sort();
        channels.blockers.dedup();
        channels
    }

    fn fusion_state_for_event(&self, event_cluster_id: &str) -> FusionFilterStateV1 {
        let previous = self
            .captured_samples()
            .filter(|pending| pending.event_cluster_id == event_cluster_id)
            .filter_map(|pending| {
                pending
                    .probability_channels
                    .fused_up_probability
                    .map(|probability| (pending.phase, probability))
            })
            .max_by_key(|(phase, _)| *phase);
        FusionFilterStateV1 {
            last_phase: previous.map(|(phase, _)| phase),
            previous_fused_up_probability: previous.map(|(_, probability)| probability),
            applied_observations: Default::default(),
        }
    }

    #[cfg(test)]
    pub(super) fn observe_price(
        &mut self,
        now_ms: i64,
        price: f64,
        recorder: &RuntimeRecorder,
    ) -> anyhow::Result<Vec<PolyTwoLegSettlement>> {
        if !self.enabled || self.mode == SettlementLaneMode::Kernel || !valid_price(price) {
            return Ok(Vec::new());
        }
        for pending in &mut self.pending {
            pending.best_price = pending.best_price.max(price);
            pending.worst_price = pending.worst_price.min(price);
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
            let (outcome, up_result_r, up_win) =
                fixed_payoff_outcome(timely, pending.strike_price, price);
            let fields = markout_fields(
                &pending,
                now_ms,
                lag_ms,
                timely,
                price,
                up_win,
                outcome,
                up_result_r,
            )?;
            anyhow::ensure!(
                fields.len() == MARKOUT_HEADER.split(',').count(),
                "Poly two-leg markout schema/row width mismatch"
            );
            if let Err(error) = recorder.record_csv_row_confirmed(
                &self.markouts_path,
                MARKOUT_HEADER,
                fields,
                CsvHeaderPolicy::RotateTimestampedLegacyExtensionOnMismatch,
            ) {
                retained.push_back(pending);
                retained.append(&mut self.pending);
                self.pending = retained;
                self.record_persistence_failure(&error);
                return Err(error);
            }
            let compatibility = crate::settlement::SettlementCompatibilityContract {
                settlement_id: crate::settlement::SettlementId::new(
                    crate::config::SettlementLane::PolyTwoLeg,
                    settlement_id(&pending),
                )?,
                price,
                outcome: outcome.into(),
                lag_ms,
                mfe_bps: Some(log_return_bps(pending.entry_price, pending.best_price)),
                mae_bps: Some(log_return_bps(pending.entry_price, pending.worst_price)),
            };
            settlements.push(PolyTwoLegSettlement {
                outcome: outcome.into(),
                up_result_r,
                compatibility,
            });
        }
        self.pending = retained;
        if !settlements.is_empty()
            && let Err(error) = persist_pending(&self.pending_path, &self.pending)
        {
            self.record_persistence_failure(&error);
            return Err(error);
        }
        Ok(settlements)
    }

    #[cfg(test)]
    pub(super) fn observe_agg_trades(
        &mut self,
        trades: &[crate::liquidity::service::contracts::AggTradeSnapshot],
        recorder: &RuntimeRecorder,
    ) -> anyhow::Result<Vec<PolyTwoLegSettlement>> {
        let mut ordered = trades
            .iter()
            .filter(|trade| valid_price(trade.price))
            .collect::<Vec<_>>();
        ordered.sort_by(|left, right| {
            left.ts
                .cmp(&right.ts)
                .then_with(|| left.aggregate_trade_id.cmp(&right.aggregate_trade_id))
        });
        let mut settlements = Vec::new();
        for trade in ordered {
            settlements.extend(self.observe_price(
                trade.ts.timestamp_millis(),
                trade.price,
                recorder,
            )?);
        }
        Ok(settlements)
    }

    fn record_persistence_failure(&mut self, error: &anyhow::Error) {
        self.last_persistence_error = Some(format!("{error:#}"));
        if let Err(slo_error) = crate::slo::append_feed_observation_jsonl(
            &self.slo_dir,
            "poly_two_leg_recorder",
            FeedObservation::dropped(1),
        ) {
            tracing::warn!(
                "failed to record Polymarket two-leg recorder SLO after {error:#}: {slo_error:#}"
            );
        }
    }

    #[cfg(test)]
    pub(super) fn pending_len(&self) -> usize {
        self.pending.len()
    }

    #[cfg(test)]
    pub(super) fn persistence_failed(&self) -> bool {
        self.last_persistence_error.is_some()
    }

    fn captured_samples(&self) -> impl Iterator<Item = &PendingPolyTwoLegSample> {
        #[cfg(test)]
        {
            return self
                .pending
                .iter()
                .chain(self.kernel_context_history.iter());
        }
        #[cfg(not(test))]
        {
            self.kernel_context_history.iter()
        }
    }

    #[cfg(test)]
    pub(super) fn pending_payloads_for_test(&self) -> Vec<PendingPolyTwoLegSample> {
        self.pending.iter().cloned().collect()
    }
}

pub(super) fn stable_sample_id(window_start_ms: i64, phase: SamplePhase) -> String {
    format!("poly-two-leg-v1-{window_start_ms}-{}", phase_label(phase))
}

fn event_cluster_id(window_start_ms: i64) -> String {
    format!("poly-two-leg-event-v1-{window_start_ms}")
}

fn sample_fields(
    run_id: &str,
    sample_id: &str,
    event_cluster_id: &str,
    phase: SamplePhase,
    sample_time_ms: i64,
    strike_price: f64,
    current_price: f64,
    intermediate_price: Option<f64>,
    pair: &PolyTwoLegPairV1,
    channels: &ProbabilityChannelSnapshot,
    pricing_context: Option<&TenMinutePricingContextV1>,
) -> anyhow::Result<Vec<String>> {
    let mut fields = vec![
        SAMPLE_SCHEMA_VERSION.into(),
        run_id.into(),
        sample_id.into(),
        event_cluster_id.into(),
        phase_label(phase).into(),
        timestamp(sample_time_ms),
        timestamp(pair.protocol.window_start_ms),
        timestamp(pair.protocol.settlement_ms),
        format!("{strike_price:.8}"),
        format!("{current_price:.8}"),
        format_optional(intermediate_price),
    ];
    append_leg_fields(
        &mut fields,
        pair.first_leg_contract.as_ref(),
        pair.first_leg_status,
        pair.first_leg_quote.as_ref(),
    );
    append_leg_fields(
        &mut fields,
        pair.second_leg_contract.as_ref(),
        pair.second_leg_status,
        pair.second_leg_quote.as_ref(),
    );
    fields.extend([
        active_leg_ready(pair, phase).to_string(),
        (pair.first_leg_contract.is_some() && pair.second_leg_contract.is_some()).to_string(),
        format_optional(channels.poly_path_up_probability),
        channels.poly_path_ready.to_string(),
        channels.poly_backoff_level.clone(),
        format_optional(channels.binance_raw_up_probability),
        format_optional(channels.binance_fair_up_probability),
        channels.binance_ready.to_string(),
        format_optional(channels.fused_up_probability),
        format_optional(channels.fused_uncertainty),
        channels.fused_ready.to_string(),
        channels.fused_backoff_level.clone(),
        PROTOCOL_VERSION.into(),
        FEATURE_VERSION.into(),
        channels.markov_model_version.clone(),
        channels.binance_model_version.clone(),
        channels.fusion_model_version.clone(),
        channels.blockers.join(";"),
        pair.blockers.join(";"),
        format_optional(active_leg_quote(pair, phase).map(|quote| quote.up_probability)),
        format_optional(pricing_context.and_then(|context| context.base.z_to_strike)),
        active_leg_quote(pair, phase)
            .map(|quote| quote.quote_age_ms.to_string())
            .unwrap_or_default(),
        format_optional(active_leg_quote(pair, phase).map(|quote| quote.spread)),
        format_optional(pricing_context.and_then(|context| context.base.remaining_volatility_bps)),
        format_optional(
            pricing_context.and_then(|context| context.cross_market.probability_change_10s),
        ),
        format_optional(
            pricing_context.and_then(|context| context.cross_market.probability_change_30s),
        ),
        pricing_context
            .map(serde_json::to_string)
            .transpose()?
            .unwrap_or_default(),
        serde_json::to_string(pair)?,
    ]);
    Ok(fields)
}

fn append_leg_fields(
    fields: &mut Vec<String>,
    identity: Option<&DirectionalContractIdentity>,
    status: LegStatus,
    quote: Option<&AsOfDirectionalQuote>,
) {
    fields.extend([
        identity
            .map(|identity| identity.market_key.clone())
            .unwrap_or_default(),
        identity
            .map(|identity| identity.contract_start_ms.to_string())
            .unwrap_or_default(),
        identity
            .map(|identity| identity.contract_end_ms.to_string())
            .unwrap_or_default(),
        identity
            .map(|identity| identity.up_asset_id.clone())
            .unwrap_or_default(),
        identity
            .map(|identity| identity.down_asset_id.clone())
            .unwrap_or_default(),
        format!("{status:?}"),
        quote
            .map(|quote| quote.quote_event_ms.to_string())
            .unwrap_or_default(),
        quote
            .map(|quote| quote.received_ms.to_string())
            .unwrap_or_default(),
        quote
            .map(|quote| quote.quote_age_ms.to_string())
            .unwrap_or_default(),
        quote
            .map(|quote| format!("{:.8}", quote.up_probability))
            .unwrap_or_default(),
        quote
            .map(|quote| format!("{:.8}", quote.down_probability))
            .unwrap_or_default(),
        quote
            .map(|quote| format!("{:.8}", quote.spread))
            .unwrap_or_default(),
    ]);
}

#[allow(clippy::too_many_arguments)]
pub(super) fn markout_fields(
    pending: &PendingPolyTwoLegSample,
    actual_ms: i64,
    lag_ms: i64,
    timely: bool,
    settlement_price: f64,
    up_win: Option<bool>,
    outcome: &str,
    up_result_r: Option<f64>,
) -> anyhow::Result<Vec<String>> {
    Ok(vec![
        MARKOUT_SCHEMA_VERSION.into(),
        settlement_id(pending),
        pending.run_id.clone(),
        pending.sample_id.clone(),
        pending.event_cluster_id.clone(),
        phase_label(pending.phase).into(),
        timestamp(pending.sample_time_ms),
        timestamp(pending.target_settlement_ms),
        timestamp(actual_ms),
        "AggTradeLast".into(),
        SETTLEMENT_PRICE_PROTOCOL.into(),
        lag_ms.to_string(),
        timely.to_string(),
        format!("{:.8}", pending.strike_price),
        format!("{settlement_price:.8}"),
        up_win.map(|value| value.to_string()).unwrap_or_default(),
        outcome.into(),
        up_result_r
            .map(|value| format!("{value:.6}"))
            .unwrap_or_default(),
        format!("{:.8}", pending.entry_price),
        format!(
            "{:.6}",
            log_return_bps(pending.entry_price, settlement_price)
        ),
        format!(
            "{:.6}",
            log_return_bps(pending.entry_price, pending.best_price)
        ),
        format!(
            "{:.6}",
            log_return_bps(pending.entry_price, pending.worst_price)
        ),
        format_optional(pending.intermediate_price),
        format_optional(pending.probability_channels.poly_path_up_probability),
        pending.probability_channels.poly_path_ready.to_string(),
        pending.probability_channels.poly_backoff_level.clone(),
        format_optional(pending.probability_channels.binance_raw_up_probability),
        format_optional(pending.probability_channels.binance_fair_up_probability),
        pending.probability_channels.binance_ready.to_string(),
        format_optional(pending.probability_channels.fused_up_probability),
        format_optional(pending.probability_channels.fused_uncertainty),
        pending.probability_channels.fused_ready.to_string(),
        pending.probability_channels.fused_backoff_level.clone(),
        pending.probability_channels.markov_model_version.clone(),
        pending.probability_channels.binance_model_version.clone(),
        pending.probability_channels.fusion_model_version.clone(),
        pending.probability_channels.blockers.join(";"),
        PROTOCOL_VERSION.into(),
        FEATURE_VERSION.into(),
        format_optional(
            active_leg_quote(&pending.pair, pending.phase).map(|quote| quote.up_probability),
        ),
        format_optional(
            pending
                .pricing_context
                .as_ref()
                .and_then(|context| context.base.z_to_strike),
        ),
        active_leg_quote(&pending.pair, pending.phase)
            .map(|quote| quote.quote_age_ms.to_string())
            .unwrap_or_default(),
        format_optional(active_leg_quote(&pending.pair, pending.phase).map(|quote| quote.spread)),
        format_optional(
            pending
                .pricing_context
                .as_ref()
                .and_then(|context| context.base.remaining_volatility_bps),
        ),
        format_optional(
            pending
                .pricing_context
                .as_ref()
                .and_then(|context| context.cross_market.probability_change_10s),
        ),
        format_optional(
            pending
                .pricing_context
                .as_ref()
                .and_then(|context| context.cross_market.probability_change_30s),
        ),
        pending
            .pricing_context
            .as_ref()
            .map(serde_json::to_string)
            .transpose()?
            .unwrap_or_default(),
        serde_json::to_string(&pending.pair)?,
    ])
}

fn active_leg_quote(pair: &PolyTwoLegPairV1, phase: SamplePhase) -> Option<&AsOfDirectionalQuote> {
    match phase {
        SamplePhase::M0 | SamplePhase::M3 => pair.first_leg_quote.as_ref(),
        SamplePhase::M5 | SamplePhase::M8 => pair.second_leg_quote.as_ref(),
    }
}

pub(super) fn fixed_payoff_outcome(
    timely: bool,
    strike_price: f64,
    settlement_price: f64,
) -> (&'static str, Option<f64>, Option<bool>) {
    if !timely {
        return ("INVALID_LATE", None, None);
    }
    let event_outcome = up_contract_outcome(strike_price, settlement_price);
    let label = match event_outcome {
        EventOutcome::Win => "WIN",
        EventOutcome::Loss => "LOSS",
        EventOutcome::Flat => "FLAT",
    };
    (
        label,
        Some(EventContractPayoff::standard().realized_r(event_outcome)),
        Some(matches!(event_outcome, EventOutcome::Win)),
    )
}

fn active_leg_ready(pair: &PolyTwoLegPairV1, phase: SamplePhase) -> bool {
    match phase {
        SamplePhase::M0 | SamplePhase::M3 => {
            pair.first_leg_status == LegStatus::Live && pair.first_leg_quote.is_some()
        }
        SamplePhase::M5 | SamplePhase::M8 => {
            pair.second_leg_status == LegStatus::Live && pair.second_leg_quote.is_some()
        }
    }
}

fn phase_elapsed_ms(protocol: TwoLegTimeProtocol, phase: SamplePhase, sample_time_ms: i64) -> i64 {
    sample_time_ms.saturating_sub(
        protocol
            .window_start_ms
            .saturating_add(phase.minute().saturating_mul(60_000)),
    )
}

fn phase_label(phase: SamplePhase) -> &'static str {
    match phase {
        SamplePhase::M0 => "M0",
        SamplePhase::M3 => "M3",
        SamplePhase::M5 => "M5",
        SamplePhase::M8 => "M8",
    }
}

fn timestamp(timestamp_ms: i64) -> String {
    Utc.timestamp_millis_opt(timestamp_ms)
        .single()
        .map(|value| value.to_rfc3339_opts(chrono::SecondsFormat::Millis, true))
        .unwrap_or_else(|| timestamp_ms.to_string())
}

fn format_optional(value: Option<f64>) -> String {
    value
        .filter(|value| value.is_finite())
        .map(|value| format!("{value:.8}"))
        .unwrap_or_default()
}

pub(super) fn log_return_bps(from: f64, to: f64) -> f64 {
    if valid_price(from) && valid_price(to) {
        (to / from).ln() * 10_000.0
    } else {
        0.0
    }
}

fn valid_price(value: f64) -> bool {
    value.is_finite() && value > 0.0
}

fn same_contract_price(left: f64, right: f64) -> bool {
    let tolerance = left.abs().max(right.abs()).max(1.0) * 1e-10;
    (left - right).abs() <= tolerance
}

fn missing_file(error: &anyhow::Error) -> bool {
    error
        .chain()
        .find_map(|cause| cause.downcast_ref::<std::io::Error>())
        .is_some_and(|error| error.kind() == std::io::ErrorKind::NotFound)
}

#[cfg(test)]
fn load_pending(path: &Path) -> anyhow::Result<VecDeque<PendingPolyTwoLegSample>> {
    let contents = match fs::read(path) {
        Ok(contents) => contents,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(VecDeque::new());
        }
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

pub(super) fn settlement_id(pending: &PendingPolyTwoLegSample) -> String {
    format!("{}-{}", pending.sample_id, pending.target_settlement_ms)
}

#[cfg(test)]
fn reconcile_settled_pending(
    pending: &mut VecDeque<PendingPolyTwoLegSample>,
    markouts_path: &Path,
    pending_path: &Path,
) {
    let settled =
        match super::settlement_reconciliation::load_csv_ids(markouts_path, "settlement_id") {
            Ok(settled) => settled,
            Err(error) => {
                tracing::warn!(
                    "failed to reconcile Polymarket two-leg settlements {}: {error:#}",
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
        tracing::warn!("failed to persist reconciled Polymarket pending state: {error:#}");
    }
}

#[cfg(test)]
fn persist_pending(path: &Path, pending: &VecDeque<PendingPolyTwoLegSample>) -> anyhow::Result<()> {
    trading_infra::storage::atomic_json::write_compact(path, pending)
        .with_context(|| format!("failed to persist {}", path.display()))
}
