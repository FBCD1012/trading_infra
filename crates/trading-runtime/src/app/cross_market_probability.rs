use std::{
    collections::{BTreeMap, HashSet},
    fs,
    io::{BufRead, BufReader},
    path::{Path, PathBuf},
};

use chrono::{DateTime, SecondsFormat, Utc};
use serde::{Deserialize, Serialize};
use tracing::warn;

use super::polymarket_probability::{
    LatestQuoteSnapshotV1, LatestQuoteV1, ResolvedAssetsSnapshotV1,
};
use crate::{
    alpha::{
        ConsensusCalibrationConfig, ConsensusCalibrationObservation, CrossMarketAction,
        CrossMarketDecision, CrossMarketInput, CrossMarketState, CrossMarketThresholds,
        DirectionalContractQuote, FairProbabilityContext, FairProbabilityEstimatorConfig,
        OrderBookEvidence, SettledProbabilityObservation, TargetProbabilityKind,
        TargetProbabilityPoint, build_raw_ten_minute_consensus, calibrate_market_consensus,
        estimate_fair_probability, evaluate_cross_market_probability,
    },
    config::{Config, PolymarketAssetConfig, PolymarketContractKind, PolymarketSignalDirection},
    event_contract::{EventContractPayoff, EventOutcome, SETTLEMENT_HORIZON_SECS},
    liquidity::domain::types::{
        CvdTrend, DepthPressure, MultiWindowFlowState, VolumeProfilePosition,
    },
    types::{MarketDecision, MarketDirection},
};
use trading_infra::storage::csv::parse_line;
use trading_infra::storage::managed_csv::{CsvHeaderPolicy, prepare_csv_header};

pub(super) const SIGNAL_SCHEMA: &str = "cross_market_probability.v2";
pub(super) const SIGNAL_HEADER: &str = "schema_version,signal_id,event_cluster_id,signal_time,target_markout_time,actual_markout_time,settlement_price_source,settlement_price_protocol,lag_ms,timely,outcome,horizon_sec,alpha_rule_id,alpha_direction,state,action,research_direction,entry_price,settle_price,up_win,guidance_win,event_result_r,raw_market_up_probability,calibrated_market_up_probability,market_calibration_samples,fair_up_probability,fair_samples,fair_backoff,edge,expectancy_r,flow_state,cvd_trend,depth_pressure,vp_position,market_regime,execution_grade,terminal_target_count,touch_target_count,terminal_ladder_monotone,nearest_upper_target_probability,nearest_lower_target_probability,blockers";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct PendingGuidanceSample {
    pub(super) signal_id: String,
    pub(super) event_cluster_id: String,
    pub(super) signal_ts_ms: i64,
    pub(super) horizon_secs: u64,
    pub(super) alpha_rule_id: String,
    pub(super) alpha_direction: MarketDirection,
    pub(super) research_direction: MarketDirection,
    pub(super) entry_price: f64,
    pub(super) state: CrossMarketState,
    pub(super) action: CrossMarketAction,
    pub(super) raw_market_up_probability: f64,
    pub(super) calibrated_market_up_probability: f64,
    pub(super) market_calibration_samples: usize,
    pub(super) fair_up_probability: f64,
    pub(super) fair_samples: usize,
    pub(super) fair_backoff: String,
    pub(super) edge: f64,
    pub(super) expectancy_r: f64,
    pub(super) flow_state: String,
    pub(super) cvd_trend: String,
    pub(super) depth_pressure: String,
    pub(super) vp_position: String,
    pub(super) market_regime: String,
    pub(super) execution_grade: bool,
    pub(super) terminal_target_count: usize,
    pub(super) touch_target_count: usize,
    pub(super) terminal_ladder_monotone: bool,
    pub(super) nearest_upper_target_probability: Option<f64>,
    pub(super) nearest_lower_target_probability: Option<f64>,
    pub(super) blockers: Vec<String>,
}

pub(super) struct CrossMarketProbabilityCollector {
    enabled: bool,
    config: crate::config::CrossMarketProbabilityConfig,
    latest_quotes_path: PathBuf,
    resolved_assets_path: PathBuf,
    seen_clusters: HashSet<String>,
    fair_history: Vec<SettledProbabilityObservation>,
    consensus_history: Vec<ConsensusCalibrationObservation>,
    latest_registered_signal_ts_ms: Option<i64>,
    slo_dir: PathBuf,
    last_state: Option<CrossMarketState>,
    applied_history_clusters: HashSet<String>,
}

impl CrossMarketProbabilityCollector {
    pub(super) fn new(config: &Config) -> Self {
        let settings = config.cross_market_probability.clone();
        let signals_path = PathBuf::from(&settings.signals_csv_path);
        let settled_ids_before_rotation =
            trading_infra::settlement_csv::load_csv_ids(&signals_path, "event_cluster_id")
                .unwrap_or_else(|error| {
                    warn!(
                        "failed to read XPA-10M settlement ids before schema rotation: {error:#}"
                    );
                    HashSet::new()
                });
        if let Err(error) = prepare_csv_header(
            &signals_path,
            SIGNAL_HEADER,
            CsvHeaderPolicy::RotateTimestampedLegacyExtensionOnMismatch,
        ) {
            warn!("failed to prepare XPA-10M signal CSV: {error:#}");
        }
        let (mut settled_fair, consensus_history, mut settled_clusters) =
            load_cross_market_history(&signals_path).unwrap_or_else(|error| {
                warn!("failed to restore XPA-10M settled history: {error:#}");
                (Vec::new(), Vec::new(), HashSet::new())
            });
        settled_clusters.extend(settled_ids_before_rotation);
        let latest_registered_signal_ts_ms =
            settled_fair.iter().map(|sample| sample.signal_ts_ms).max();
        if settings.seed_fair_from_alpha_history {
            match load_alpha_fair_history(Path::new(&config.alert.alpha_context_markouts_csv_path))
            {
                Ok(history) => settled_fair.extend(history),
                Err(error) => warn!("failed to seed XPA-10M fair history: {error:#}"),
            }
        }
        let applied_history_clusters = settled_clusters.clone();
        let seen_clusters = settled_clusters;
        Self {
            enabled: settings.enabled,
            config: settings,
            latest_quotes_path: PathBuf::from(&config.polymarket.latest_quotes_path),
            resolved_assets_path: PathBuf::from(&config.polymarket.resolved_assets_path),
            seen_clusters,
            fair_history: settled_fair,
            consensus_history,
            latest_registered_signal_ts_ms,
            slo_dir: PathBuf::from(&config.slo.artifacts_dir),
            last_state: None,
            applied_history_clusters,
        }
    }

    pub(super) fn observe_decision_with_kernel(
        &mut self,
        decision: &MarketDecision,
        kernel: &mut crate::settlement::SettlementKernel,
    ) -> Option<String> {
        self.observe_decision_inner(decision, kernel)
    }

    fn observe_decision_inner(
        &mut self,
        decision: &MarketDecision,
        kernel: &mut crate::settlement::SettlementKernel,
    ) -> Option<String> {
        if !self.enabled {
            return None;
        }
        let matched_candidate = decision
            .alpha_candidates
            .iter()
            .filter(|candidate| candidate.matched)
            .max_by_key(|candidate| candidate.score);
        let alpha_rule_id = matched_candidate
            .map(|candidate| candidate.rule_id.to_string())
            .unwrap_or_else(|| "XPA-10M".to_string());
        let alpha_direction = matched_candidate
            .map(|candidate| candidate.direction)
            .unwrap_or(decision.direction);
        let liquidity = decision.liquidity_context.as_ref()?;
        let signal_ts_ms = liquidity.generated_at.timestamp_millis();
        if !is_independent_signal(
            self.latest_registered_signal_ts_ms,
            signal_ts_ms,
            SETTLEMENT_HORIZON_SECS,
        ) {
            return None;
        }
        let entry_price = liquidity.snapshot.liquidity_map.current_price;
        if entry_price <= 0.0 {
            return None;
        }
        let assets = self.load_assets()?;
        let quotes = self.load_quotes()?;
        let directional =
            build_directional_quotes(&assets, &quotes, signal_ts_ms, self.config.max_quote_age_ms);
        let targets =
            build_target_points(&assets, &quotes, signal_ts_ms, self.config.max_quote_age_ms);
        let mut raw = build_raw_ten_minute_consensus(
            &directional,
            &targets,
            entry_price,
            self.config.max_spread,
        )?;
        if !raw.terminal_ladder_monotone {
            raw.quality.binary_closed = false;
        }
        let context = probability_context(decision, alpha_rule_id.clone());
        let fair = estimate_fair_probability(
            &self.fair_history,
            &context.fair,
            signal_ts_ms,
            FairProbabilityEstimatorConfig {
                min_independent_samples: self.config.min_fair_independent_samples,
                prior_strength: self.config.fair_prior_strength,
            },
        );
        let calibrated = calibrate_market_consensus(
            raw.raw_up_probability,
            &self.consensus_history,
            signal_ts_ms,
            ConsensusCalibrationConfig {
                min_independent_samples: self.config.min_consensus_independent_samples,
                probability_bin_width: self.config.probability_bin_width,
                prior_strength: self.config.consensus_prior_strength,
            },
        );
        let book = build_order_book_evidence(
            context.execution_grade,
            &context.flow_state,
            &context.cvd_trend,
            &context.depth_pressure,
            context.price_change_60s_bps,
            context.price_change_300s_bps,
        );
        let guidance = evaluate_cross_market_probability(
            &CrossMarketInput {
                market_up_probability: calibrated.calibrated_up_probability,
                market_calibration_ready: calibrated.ready,
                market_probability_change_10s: raw.probability_change_10s,
                market_probability_change_30s: raw.probability_change_30s,
                probability_quality: raw.quality,
                fair_probability: fair.clone(),
                order_book: book,
            },
            CrossMarketThresholds {
                min_fair_probability: self.config.min_fair_probability,
                min_edge: self.config.min_edge,
                min_expectancy_r: self.config.min_expectancy_r,
                extreme_probability: self.config.extreme_probability,
            },
        );
        let event_cluster_id = signal_ts_ms.to_string();
        if !self.seen_clusters.insert(event_cluster_id.clone()) {
            return None;
        }
        let research_direction = if fair.up_probability >= 0.5 {
            MarketDirection::Long
        } else {
            MarketDirection::Short
        };
        let signal_id = format!("{signal_ts_ms}:XPA-10M:{alpha_rule_id}");
        let pending = PendingGuidanceSample {
            signal_id,
            event_cluster_id: event_cluster_id.clone(),
            signal_ts_ms,
            horizon_secs: SETTLEMENT_HORIZON_SECS,
            alpha_rule_id,
            alpha_direction,
            research_direction,
            entry_price,
            state: guidance.state,
            action: guidance.action,
            raw_market_up_probability: raw.raw_up_probability,
            calibrated_market_up_probability: calibrated.calibrated_up_probability,
            market_calibration_samples: calibrated.independent_samples,
            fair_up_probability: fair.up_probability,
            fair_samples: fair.independent_samples,
            fair_backoff: fair.backoff_level.clone(),
            edge: guidance.edge,
            expectancy_r: guidance.expectancy_r,
            flow_state: context.flow_state,
            cvd_trend: context.cvd_trend,
            depth_pressure: context.depth_pressure,
            vp_position: context.vp_position,
            market_regime: context.market_regime,
            execution_grade: context.execution_grade,
            terminal_target_count: raw.terminal_targets.len(),
            touch_target_count: raw.touch_targets.len(),
            terminal_ladder_monotone: raw.terminal_ladder_monotone,
            nearest_upper_target_probability: raw.nearest_upper_target_probability,
            nearest_lower_target_probability: raw.nearest_lower_target_probability,
            blockers: guidance.blockers.clone(),
        };
        let draft = match super::cross_market_probability_settlement::task_draft(
            &pending,
            self.config.max_markout_lag_ms,
        ) {
            Ok(draft) => draft,
            Err(error) => {
                self.seen_clusters.remove(&event_cluster_id);
                self.record_failure("task_draft", &error);
                return None;
            }
        };
        if let Err(error) = kernel.register(&draft, signal_ts_ms) {
            self.seen_clusters.remove(&event_cluster_id);
            self.record_failure("kernel_registration", &error);
            return None;
        }
        self.latest_registered_signal_ts_ms = Some(signal_ts_ms);
        let changed = self.last_state != Some(guidance.state);
        self.last_state = Some(guidance.state);
        changed.then(|| {
            format_guidance(
                &guidance,
                raw.raw_up_probability,
                &fair,
                calibrated.independent_samples,
            )
        })
    }

    pub(super) fn apply_acknowledged_result(
        &mut self,
        result: &crate::settlement::StoredSettlementResult,
    ) -> anyhow::Result<()> {
        let result = serde_json::from_value::<
            super::cross_market_probability_settlement::CrossMarketProbabilityAdapterResult,
        >(result.result_json.clone())?;
        let Some(event) = result.domain_event else {
            self.record_timeliness_drop();
            return Ok(());
        };
        if self
            .applied_history_clusters
            .insert(event.fair.event_cluster_id.clone())
        {
            self.consensus_history.push(event.consensus);
            self.fair_history.push(event.fair);
        }
        Ok(())
    }

    fn load_assets(&self) -> Option<Vec<PolymarketAssetConfig>> {
        let raw = fs::read(&self.resolved_assets_path).ok()?;
        serde_json::from_slice::<ResolvedAssetsSnapshotV1>(&raw)
            .ok()
            .map(|snapshot| snapshot.assets)
    }

    fn load_quotes(&self) -> Option<LatestQuoteSnapshotV1> {
        let raw = fs::read(&self.latest_quotes_path).ok()?;
        serde_json::from_slice(&raw).ok()
    }

    fn record_failure(&self, operation: &str, error: &anyhow::Error) {
        warn!("XPA-10M {operation} failed: {error:#}");
        if let Err(slo_error) = crate::slo::append_feed_observation_jsonl(
            &self.slo_dir,
            "cross_market_probability_storage",
            crate::slo::FeedObservation::dropped(1),
        ) {
            warn!("failed to record XPA-10M storage SLO: {slo_error:#}");
        }
    }

    fn record_timeliness_drop(&self) {
        if let Err(error) = crate::slo::append_feed_observation_jsonl(
            &self.slo_dir,
            "cross_market_probability_markout_timeliness",
            crate::slo::FeedObservation::dropped(1),
        ) {
            warn!("failed to record XPA-10M timeliness SLO: {error:#}");
        }
    }
}

mod support;

use support::*;
pub(in crate::app) use support::{
    classify_guidance_settlement, format_settlement_message, outcome_label, settlement_fields,
};

#[cfg(test)]
mod tests {
    use crate::{
        alpha::{CrossMarketAction, CrossMarketDecision, CrossMarketState, ProbabilityEstimate},
        config::{
            PolymarketAssetConfig, PolymarketContractKind, PolymarketSignalDirection,
            SettlementLane,
        },
        settlement::{SettlementAdapter, SettlementEvidence, SettlementId, StoredSettlementResult},
        types::MarketDirection,
    };

    use super::{
        PendingGuidanceSample, SIGNAL_HEADER, build_directional_quotes, build_order_book_evidence,
        build_target_points, classify_guidance_settlement, format_guidance,
        format_settlement_message, is_independent_signal, latest_quote_as_of,
        load_cross_market_history,
    };
    use crate::app::cross_market_probability_settlement::{
        CrossMarketProbabilitySettlementAdapter, resolve_cross_market_payload, task_draft,
    };
    use crate::app::polymarket_probability::{LatestQuoteSnapshotV1, LatestQuoteV1};

    fn persist_json_atomic<T: serde::Serialize>(
        path: &std::path::Path,
        value: &T,
    ) -> anyhow::Result<()> {
        trading_infra::storage::atomic_json::write_pretty(path, value)
    }

    fn load_json_or_default<T>(path: &std::path::Path) -> anyhow::Result<T>
    where
        T: serde::de::DeserializeOwned + Default,
    {
        match std::fs::read(path) {
            Ok(raw) => Ok(serde_json::from_slice(&raw)?),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(T::default()),
            Err(error) => Err(error.into()),
        }
    }

    fn pending_sample(direction: MarketDirection) -> PendingGuidanceSample {
        PendingGuidanceSample {
            signal_id: "1000:XPA-10M:rule-a".into(),
            event_cluster_id: "1000".into(),
            signal_ts_ms: 1_000,
            horizon_secs: 600,
            alpha_rule_id: "rule-a".into(),
            alpha_direction: MarketDirection::Long,
            research_direction: direction,
            entry_price: 63_000.0,
            state: CrossMarketState::ContrarianConfirmed,
            action: match direction {
                MarketDirection::Long => CrossMarketAction::Long,
                MarketDirection::Short => CrossMarketAction::Short,
                MarketDirection::Range => CrossMarketAction::NoTrade,
            },
            raw_market_up_probability: 0.54,
            calibrated_market_up_probability: 0.55,
            market_calibration_samples: 100,
            fair_up_probability: 0.68,
            fair_samples: 120,
            fair_backoff: "exact".into(),
            edge: 0.13,
            expectancy_r: 0.20,
            flow_state: "ValidContinuation".into(),
            cvd_trend: "Up".into(),
            depth_pressure: "BuyStrengthening".into(),
            vp_position: "InsideValueArea".into(),
            market_regime: "Trend".into(),
            execution_grade: true,
            terminal_target_count: 2,
            touch_target_count: 1,
            terminal_ladder_monotone: true,
            nearest_upper_target_probability: Some(0.60),
            nearest_lower_target_probability: Some(0.40),
            blockers: Vec::new(),
        }
    }

    fn evidence(price: f64, actual_ts_ms: i64, timely: bool) -> SettlementEvidence {
        SettlementEvidence {
            settlement_id: SettlementId::new(SettlementLane::CrossMarketProbability, "1000")
                .unwrap(),
            aggregate_trade_id: 7,
            source: "AggTradeLast".into(),
            target_ts_ms: 601_000,
            actual_ts_ms,
            price,
            lag_ms: actual_ts_ms.saturating_sub(601_000),
            timely,
            aggressive_buy: None,
            high_price: None,
            high_ts_ms: None,
            low_price: None,
            low_ts_ms: None,
        }
    }

    fn quote(asset_id: &str, event_at_ms: i64, probability: f64) -> LatestQuoteV1 {
        LatestQuoteV1 {
            asset_id: asset_id.into(),
            label: asset_id.into(),
            market: "condition-1".into(),
            event_at_ms,
            received_at_ms: event_at_ms + 10,
            best_bid: Some(probability - 0.01),
            best_ask: Some(probability + 0.01),
            mid_probability: Some(probability),
            spread: Some(0.02),
            source: "websocket".into(),
        }
    }

    fn fair_probability() -> ProbabilityEstimate {
        ProbabilityEstimate {
            up_probability: 0.68,
            independent_samples: 120,
            effective_samples: 90.0,
            ready: true,
            backoff_level: "exact".into(),
        }
    }

    #[test]
    fn restored_calibration_history_excludes_flat_and_non_strict_settlements() {
        let path = std::env::temp_dir().join(format!(
            "xpa-history-{}-{}.csv",
            std::process::id(),
            chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default()
        ));
        let header = "schema_version,event_cluster_id,signal_time,actual_markout_time,settlement_price_source,settlement_price_protocol,timely,outcome,up_win,raw_market_up_probability,alpha_rule_id,flow_state,cvd_trend,depth_pressure,vp_position,market_regime";
        std::fs::write(
            &path,
            format!(
                "{header}\n\
                 cross_market_probability.v2,win,2026-07-29T00:00:00Z,2026-07-29T00:10:00Z,AggTradeLast,first-post-boundary-agg-trade.v1,true,WIN,true,0.7,XPA,ImpulseOnly,Up,BidStrengthening,InsideValueArea,Trend\n\
                 cross_market_probability.v2,flat,2026-07-29T00:10:00Z,2026-07-29T00:20:00Z,AggTradeLast,first-post-boundary-agg-trade.v1,true,FLAT,false,0.5,XPA,ImpulseOnly,Mixed,Mixed,InsideValueArea,Range\n\
                 cross_market_probability.v2,bad,2026-07-29T00:20:00Z,2026-07-29T00:30:00Z,SnapshotLast,first-post-boundary-agg-trade.v1,true,LOSS,false,0.3,XPA,ImpulseOnly,Down,AskStrengthening,InsideValueArea,Trend\n"
            ),
        )
        .expect("write fixture");

        let (fair, consensus, clusters) =
            load_cross_market_history(&path).expect("restore strict history");
        let _ = std::fs::remove_file(path);

        assert_eq!(fair.len(), 1);
        assert_eq!(consensus.len(), 1);
        assert_eq!(clusters.len(), 1);
        assert!(clusters.contains("win"));
    }

    #[test]
    fn xpa_signal_display_emphasizes_positive_edge_directional_guidance() {
        let decision = CrossMarketDecision {
            state: CrossMarketState::ContrarianConfirmed,
            action: CrossMarketAction::Long,
            direction: Some(MarketDirection::Long),
            directional_market_probability: 0.54,
            directional_fair_probability: 0.68,
            edge: 0.14,
            expectancy_r: 0.224,
            blockers: Vec::new(),
        };

        let text = format_guidance(&decision, 0.54, &fair_probability(), 100);

        assert!(text.starts_with("+-- [候选信号][XPA-10M]"));
        assert!(text.contains("指导=Long | 执行=NO"));
        assert!(text.contains("edge=+0.140 | EV=+0.224R"));
    }

    #[test]
    fn xpa_signal_display_keeps_calibrating_no_trade_compact() {
        let decision = CrossMarketDecision {
            state: CrossMarketState::Calibrating,
            action: CrossMarketAction::NoTrade,
            direction: Some(MarketDirection::Long),
            directional_market_probability: 0.54,
            directional_fair_probability: 0.50,
            edge: 0.0,
            expectancy_r: 0.0,
            blockers: vec!["market_probability_not_calibrated".into()],
        };

        let text = format_guidance(&decision, 0.54, &fair_probability(), 0);

        assert!(text.starts_with("[XPA-10M]"));
        assert!(!text.contains("[候选信号]"));
    }

    #[test]
    fn xpa_signal_display_keeps_all_research_settlements_observational() {
        let win = classify_guidance_settlement(
            1_000,
            600,
            601_100,
            63_000.0,
            63_100.0,
            MarketDirection::Long,
            5_000,
        );
        let loss = classify_guidance_settlement(
            1_000,
            600,
            601_100,
            63_000.0,
            62_900.0,
            MarketDirection::Long,
            5_000,
        );

        let guided_win =
            format_settlement_message(CrossMarketAction::Long, MarketDirection::Long, win);
        let guided_loss =
            format_settlement_message(CrossMarketAction::Long, MarketDirection::Long, loss);
        let no_trade =
            format_settlement_message(CrossMarketAction::NoTrade, MarketDirection::Long, win);

        assert!(guided_win.starts_with("[观察结算]"));
        assert!(guided_win.contains("结果=WIN"));
        assert!(guided_loss.starts_with("[观察结算]"));
        assert!(guided_loss.contains("结果=LOSS"));
        assert!(no_trade.starts_with("[观察结算]"));
    }

    #[test]
    fn latest_quote_is_strictly_as_of_and_age_bounded() {
        let snapshot = LatestQuoteSnapshotV1 {
            schema_version: "polymarket.latest.v2".into(),
            generated_at_ms: 2_100,
            quotes: vec![quote("up", 1_000, 0.60), quote("up", 2_000, 0.70)],
        };

        let selected = latest_quote_as_of(&snapshot, "up", 1_500, 2_000).expect("as-of quote");
        assert_eq!(selected.event_at_ms, 1_000);
        assert!(latest_quote_as_of(&snapshot, "up", 900, 2_000).is_none());
        assert!(latest_quote_as_of(&snapshot, "up", 3_001, 1_000).is_none());
    }

    #[test]
    fn ten_minute_samples_are_spaced_by_horizon_not_wall_clock_bucket() {
        assert!(is_independent_signal(None, 540_000, 600));
        assert!(!is_independent_signal(Some(540_000), 600_000, 600));
        assert!(is_independent_signal(Some(540_000), 1_140_000, 600));
    }

    #[test]
    fn directional_contract_requires_same_market_up_down_pair() {
        let assets = vec![
            PolymarketAssetConfig {
                asset_id: "up".into(),
                market_key: "pair".into(),
                outcome_label: "Up".into(),
                contract_kind: PolymarketContractKind::Directional,
                supports_direction: Some(PolymarketSignalDirection::Long),
                contract_horizon_secs: Some(300),
                contract_end_time_ms: Some(10_000),
                ..PolymarketAssetConfig::default()
            },
            PolymarketAssetConfig {
                asset_id: "down".into(),
                market_key: "pair".into(),
                outcome_label: "Down".into(),
                contract_kind: PolymarketContractKind::Directional,
                supports_direction: Some(PolymarketSignalDirection::Short),
                contract_horizon_secs: Some(300),
                contract_end_time_ms: Some(10_000),
                ..PolymarketAssetConfig::default()
            },
        ];
        let snapshot = LatestQuoteSnapshotV1 {
            schema_version: "polymarket.latest.v2".into(),
            generated_at_ms: 5_000,
            quotes: vec![quote("up", 4_900, 0.64), quote("down", 4_900, 0.34)],
        };

        let pairs = build_directional_quotes(&assets, &snapshot, 5_000, 2_000);

        assert_eq!(pairs.len(), 1);
        assert_eq!(pairs[0].horizon_secs, 300);
        assert_eq!(pairs[0].remaining_secs, 5);
        assert_eq!(pairs[0].up_probability, 0.64);
        assert_eq!(pairs[0].down_probability, 0.34);

        let missing_down = LatestQuoteSnapshotV1 {
            quotes: vec![quote("up", 4_900, 0.64)],
            ..snapshot
        };
        assert!(build_directional_quotes(&assets, &missing_down, 5_000, 2_000).is_empty());
    }

    #[test]
    fn directional_contract_rejects_rest_midpoint_without_executable_spread() {
        let assets = vec![
            PolymarketAssetConfig {
                asset_id: "up".into(),
                market_key: "pair".into(),
                contract_kind: PolymarketContractKind::Directional,
                supports_direction: Some(PolymarketSignalDirection::Long),
                contract_horizon_secs: Some(300),
                contract_end_time_ms: Some(10_000),
                ..PolymarketAssetConfig::default()
            },
            PolymarketAssetConfig {
                asset_id: "down".into(),
                market_key: "pair".into(),
                contract_kind: PolymarketContractKind::Directional,
                supports_direction: Some(PolymarketSignalDirection::Short),
                contract_horizon_secs: Some(300),
                contract_end_time_ms: Some(10_000),
                ..PolymarketAssetConfig::default()
            },
        ];
        let mut up = quote("up", 4_900, 0.64);
        up.best_bid = None;
        up.best_ask = None;
        up.spread = None;
        up.source = "rest_midpoint".into();
        let mut down = quote("down", 4_900, 0.36);
        down.best_bid = None;
        down.best_ask = None;
        down.spread = None;
        down.source = "rest_midpoint".into();
        let snapshot = LatestQuoteSnapshotV1 {
            schema_version: "polymarket.latest.v2".into(),
            generated_at_ms: 5_000,
            quotes: vec![up, down],
        };

        assert!(build_directional_quotes(&assets, &snapshot, 5_000, 2_000).is_empty());
    }

    #[test]
    fn target_points_use_yes_token_and_keep_contract_type() {
        let assets = vec![
            PolymarketAssetConfig {
                asset_id: "target-yes".into(),
                market_key: "target".into(),
                outcome_label: "Yes".into(),
                contract_kind: PolymarketContractKind::TerminalAbove,
                target_price: Some(64_000.0),
                contract_end_time_ms: Some(20_000),
                ..PolymarketAssetConfig::default()
            },
            PolymarketAssetConfig {
                asset_id: "target-no".into(),
                market_key: "target".into(),
                outcome_label: "No".into(),
                contract_kind: PolymarketContractKind::TerminalAbove,
                target_price: Some(64_000.0),
                contract_end_time_ms: Some(20_000),
                ..PolymarketAssetConfig::default()
            },
        ];
        let snapshot = LatestQuoteSnapshotV1 {
            schema_version: "polymarket.latest.v2".into(),
            generated_at_ms: 10_000,
            quotes: vec![
                quote("target-yes", 9_900, 0.48),
                quote("target-no", 9_900, 0.50),
            ],
        };

        let points = build_target_points(&assets, &snapshot, 10_000, 2_000);

        assert_eq!(points.len(), 1);
        assert_eq!(points[0].strike_price, 64_000.0);
        assert_eq!(points[0].yes_probability, 0.48);
        assert_eq!(
            points[0].kind,
            crate::alpha::TargetProbabilityKind::TerminalAbove
        );
    }

    #[test]
    fn book_evidence_requires_persistent_price_cvd_and_depth_alignment() {
        let evidence = build_order_book_evidence(
            true,
            "ValidContinuation",
            "Down",
            "SellStrengthening",
            Some(-3.0),
            Some(-7.0),
        );
        assert_eq!(evidence.direction, MarketDirection::Short);
        assert!(evidence.persistent);
        assert!(!evidence.absorption);

        let absorbed = build_order_book_evidence(
            true,
            "AbsorptionConfirmed",
            "Down",
            "SellStrengthening",
            Some(-3.0),
            Some(-7.0),
        );
        assert!(absorbed.absorption);
        assert!(!absorbed.persistent);
    }

    #[test]
    fn settlement_records_target_actual_lag_and_fixed_payoff() {
        let settlement = classify_guidance_settlement(
            1_000,
            600,
            601_750,
            63_000.0,
            63_100.0,
            MarketDirection::Long,
            5_000,
        );

        assert_eq!(settlement.target_markout_ts_ms, 601_000);
        assert_eq!(settlement.actual_markout_ts_ms, 601_750);
        assert_eq!(settlement.lag_ms, 750);
        assert!(settlement.timely);
        assert_eq!(
            settlement.outcome,
            Some(crate::event_contract::EventOutcome::Win)
        );
        assert_eq!(settlement.up_win, Some(true));
        assert_eq!(settlement.guidance_win, Some(true));
        assert_eq!(settlement.event_result_r, Some(0.8));

        let late_sample = pending_sample(MarketDirection::Short);
        let late = classify_guidance_settlement(
            late_sample.signal_ts_ms,
            late_sample.horizon_secs,
            601_000 + 17_235_411,
            late_sample.entry_price,
            63_100.0,
            late_sample.research_direction,
            5_000,
        );
        assert!(!late.timely);
        assert_eq!(late.outcome, None);
        assert_eq!(late.up_win, None);
        assert_eq!(late.guidance_win, None);
        assert_eq!(late.event_result_r, None);
        let late_message =
            format_settlement_message(late_sample.action, late_sample.research_direction, late);
        assert!(late_message.contains("结果=INVALID_LATE"));
        assert!(!late_message.contains("LOSS"));
        assert!(!late_message.contains("EV结果"));
        let late_fields = super::settlement_fields(&late_sample, late, 63_100.0);
        assert_eq!(late_fields[10], "INVALID_LATE");
        assert_eq!(late_fields[19], "");
        assert_eq!(late_fields[20], "");
        assert_eq!(late_fields[21], "");

        let flat = classify_guidance_settlement(
            1_000,
            600,
            601_000,
            63_000.0,
            63_000.0,
            MarketDirection::Short,
            5_000,
        );
        assert_eq!(
            flat.outcome,
            Some(crate::event_contract::EventOutcome::Flat)
        );
        assert_eq!(flat.up_win, Some(false));
        assert_eq!(flat.guidance_win, Some(false));
        assert_eq!(flat.event_result_r, Some(-1.0));
    }

    #[test]
    fn kernel_adapter_preserves_up_down_flat_late_rows_messages_and_history_eligibility() {
        let draft = task_draft(&pending_sample(MarketDirection::Long), 5_000).unwrap();
        assert_eq!(draft.trace_id, "cross-market-probability:1000");
        assert_eq!(draft.target_ts_ms, 601_000);

        for (direction, settle_price, timely, expected_outcome, history_eligible) in [
            (MarketDirection::Long, 63_100.0, true, "WIN", true),
            (MarketDirection::Short, 62_900.0, true, "LOSS", true),
            (MarketDirection::Long, 63_000.0, true, "FLAT", false),
            (
                MarketDirection::Long,
                63_100.0,
                false,
                "INVALID_LATE",
                false,
            ),
        ] {
            let sample = pending_sample(direction);
            let actual_ts_ms = if timely { 601_500 } else { 607_000 };
            let result = resolve_cross_market_payload(
                &sample,
                &evidence(settle_price, actual_ts_ms, timely),
            )
            .expect("resolve kernel payload");
            let legacy = classify_guidance_settlement(
                sample.signal_ts_ms,
                sample.horizon_secs,
                actual_ts_ms,
                sample.entry_price,
                settle_price,
                sample.research_direction,
                5_000,
            );

            assert_eq!(result.fields.len(), SIGNAL_HEADER.split(',').count());
            assert_eq!(
                result.fields,
                super::settlement_fields(&sample, legacy, settle_price)
            );
            assert_eq!(result.compatibility.outcome, expected_outcome);
            assert_eq!(
                result.notification,
                format_settlement_message(sample.action, sample.research_direction, legacy)
            );
            assert_eq!(result.domain_event.is_some(), history_eligible);
        }
    }

    #[test]
    fn kernel_delivery_is_restart_idempotent_and_keeps_exact_csv_row() {
        let path = std::env::temp_dir().join(format!(
            "xpa-kernel-delivery-{}-{}.csv",
            std::process::id(),
            chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default()
        ));
        let sample = pending_sample(MarketDirection::Long);
        let result =
            resolve_cross_market_payload(&sample, &evidence(63_100.0, 601_500, true)).unwrap();
        let stored = StoredSettlementResult {
            settlement_id: result.compatibility.settlement_id.clone(),
            result_version: "cross_market_probability_result.v1".into(),
            result_json: serde_json::to_value(&result).unwrap(),
            created_at_ms: 601_500,
            acknowledged_at_ms: None,
        };

        let mut first = CrossMarketProbabilitySettlementAdapter::new(path.clone());
        let first_receipt = first.deliver(&stored).unwrap();
        let mut restarted = CrossMarketProbabilitySettlementAdapter::new(path.clone());
        let second_receipt = restarted.deliver(&stored).unwrap();

        assert!(!first_receipt.already_present);
        assert!(second_receipt.already_present);
        let rows = std::fs::read_to_string(&path).unwrap();
        assert_eq!(rows.lines().count(), 2);
        assert_eq!(rows.lines().nth(1).unwrap(), result.fields.join(","));
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn collector_leaves_historical_pending_json_untouched_for_every_retired_mode() {
        let root = std::env::temp_dir().join(format!(
            "xpa-lane-mode-{}-{}",
            std::process::id(),
            chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let pending_path = root.join("pending.json");
        let signals_path = root.join("signals.csv");
        persist_json_atomic(
            &pending_path,
            &std::collections::VecDeque::from([pending_sample(MarketDirection::Long)]),
        )
        .unwrap();
        let original = std::fs::read(&pending_path).unwrap();

        let mut config = crate::config::Config::default();
        config.cross_market_probability.pending_path = pending_path.display().to_string();
        config.cross_market_probability.signals_csv_path = signals_path.display().to_string();
        config.cross_market_probability.seed_fair_from_alpha_history = false;

        let _collector = super::CrossMarketProbabilityCollector::new(&config);
        assert_eq!(std::fs::read(&pending_path).unwrap(), original);

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn acknowledged_domain_event_updates_calibration_histories_once() {
        let root = std::env::temp_dir().join(format!(
            "xpa-ack-history-{}-{}",
            std::process::id(),
            chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let mut config = crate::config::Config::default();
        config.cross_market_probability.pending_path =
            root.join("pending.json").display().to_string();
        config.cross_market_probability.signals_csv_path =
            root.join("signals.csv").display().to_string();
        config.cross_market_probability.seed_fair_from_alpha_history = false;
        let mut collector = super::CrossMarketProbabilityCollector::new(&config);
        let resolved = resolve_cross_market_payload(
            &pending_sample(MarketDirection::Long),
            &evidence(63_100.0, 601_500, true),
        )
        .unwrap();
        let stored = StoredSettlementResult {
            settlement_id: resolved.compatibility.settlement_id.clone(),
            result_version: "cross_market_probability_result.v1".into(),
            result_json: serde_json::to_value(resolved).unwrap(),
            created_at_ms: 601_500,
            acknowledged_at_ms: Some(601_500),
        };

        collector.apply_acknowledged_result(&stored).unwrap();
        collector.apply_acknowledged_result(&stored).unwrap();

        assert_eq!(collector.consensus_history.len(), 1);
        assert_eq!(collector.fair_history.len(), 1);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn pending_state_is_written_atomically_and_restored() {
        let path = std::env::temp_dir().join(format!(
            "xpa-pending-{}-{}.json",
            std::process::id(),
            chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default()
        ));
        let temporary = std::path::PathBuf::from(format!("{}.tmp", path.display()));
        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_file(&temporary);

        persist_json_atomic(&path, &vec!["pending-a", "pending-b"]).expect("persist pending state");
        let restored: Vec<String> = load_json_or_default(&path).expect("restore pending state");

        assert_eq!(restored, vec!["pending-a", "pending-b"]);
        assert!(!temporary.exists());
        let _ = std::fs::remove_file(path);
    }
}
