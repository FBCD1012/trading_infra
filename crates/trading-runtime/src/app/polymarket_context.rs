use std::{collections::BTreeMap, fs, path::PathBuf};

use tracing::warn;

use super::polymarket_probability::{LatestQuoteSnapshotV1, ResolvedAssetsSnapshotV1};
use crate::alpha::TenMinuteCrossMarketFeaturesV1;
use crate::config::{Config, PolymarketSignalDirection};
use trading_infra::storage::managed_csv::{CsvHeaderPolicy, append_csv_row};

#[path = "polymarket_context/two_leg.rs"]
pub(super) mod two_leg;

const SCHEMA_VERSION: &str = "polymarket.context.v2";
const MAX_BINARY_PROBABILITY_CLOSURE_GAP: f64 = 0.05;
const MIN_TERMINAL_PROBABILITY_RANK_GAP: f64 = 0.001;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct ResearchSampleRef {
    pub source_kind: String,
    pub run_id: String,
    pub observation_id: String,
    pub sample_id: String,
    pub sample_time: String,
    pub sample_ts_ms: i64,
    pub alpha_rule_id: String,
    pub alpha_label: String,
    pub alpha_stage: String,
    pub alpha_direction: String,
    pub flow_state: String,
    pub cvd_trend: String,
    pub depth_pressure: String,
    pub vp_10m_position: String,
    pub research_direction: String,
    pub execution_grade: bool,
}

#[derive(Debug, Clone, PartialEq)]
struct PolymarketContextRow {
    target_label: String,
    market: String,
    quote_source: String,
    target_asset_id: String,
    join_status: String,
    quote_event_at_ms: Option<i64>,
    quote_received_at_ms: Option<i64>,
    quote_age_ms: Option<i64>,
    best_bid: Option<f64>,
    best_ask: Option<f64>,
    mid_probability: Option<f64>,
    spread: Option<f64>,
    probability_change_10s: Option<f64>,
    probability_change_30s: Option<f64>,
    supports_direction: String,
    contract_horizon_secs: Option<u64>,
    contract_end_time_ms: Option<i64>,
    contract_end_time_source: String,
    remaining_secs: Option<i64>,
    horizon_overlap: Option<f64>,
    time_bucket: String,
    probability_state: String,
    alpha_alignment: String,
    liquidity_state: String,
    combined_state: String,
}

#[derive(Debug, Clone, PartialEq)]
struct ContractTimeContext {
    contract_end_time_ms: i64,
    remaining_secs: i64,
    horizon_overlap: f64,
    time_bucket: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct PolyLiquidityClassification {
    probability_state: String,
    alpha_alignment: String,
    liquidity_state: String,
    combined_state: String,
}

fn classify_poly_liquidity(
    sample: &ResearchSampleRef,
    supports_direction: Option<PolymarketSignalDirection>,
    probability: Option<f64>,
    high_probability_threshold: f64,
    time_bucket: &str,
    join_status: &str,
) -> PolyLiquidityClassification {
    let probability_state = match probability {
        Some(value)
            if join_status == "matched"
                && value.is_finite()
                && value >= high_probability_threshold =>
        {
            "HighProbability"
        }
        Some(_) if join_status == "matched" => "NeutralProbability",
        _ => "UnavailableProbability",
    };
    let sample_direction = sample_direction(sample);
    let direction_alignment = match (supports_direction, sample_direction) {
        (Some(expected), Some(actual)) if expected == actual => true,
        (Some(_), Some(_)) => false,
        _ => false,
    };
    let alpha_alignment = if probability_state != "HighProbability" {
        "NotHighProbability"
    } else if supports_direction.is_none() || sample_direction.is_none() {
        "DirectionUnavailable"
    } else if sample.source_kind == "alpha" && direction_alignment {
        "SupportsAlpha"
    } else if sample.source_kind == "alpha" {
        "ConflictsAlpha"
    } else if direction_alignment {
        "SupportsResearchDirection"
    } else {
        "ConflictsResearchDirection"
    };
    let liquidity_state = classify_liquidity_state(sample, supports_direction);
    let is_late = matches!(time_bucket, "Late5m" | "Late10m" | "Late15m" | "Expired");
    let eligible_direct_confirmation = matches!(time_bucket, "Early5m" | "Direct10m");
    let combined_state = if join_status != "matched" {
        "Unavailable"
    } else if probability_state == "HighProbability" && is_late {
        "LatePoly"
    } else if probability_state == "HighProbability"
        && (alpha_alignment.starts_with("Conflicts") || liquidity_state == "LiquidityConflict")
    {
        "PolyLiquidityDivergence"
    } else if probability_state == "HighProbability"
        && direction_alignment
        && eligible_direct_confirmation
        && liquidity_state == "LiquidityConfirmed"
    {
        "PolyLiquidityConfirmed"
    } else if probability_state == "HighProbability" {
        "PolyOnly"
    } else if liquidity_state == "LiquidityConfirmed" {
        "LiquidityOnly"
    } else {
        "Unavailable"
    };
    PolyLiquidityClassification {
        probability_state: probability_state.into(),
        alpha_alignment: alpha_alignment.into(),
        liquidity_state: liquidity_state.into(),
        combined_state: combined_state.into(),
    }
}

fn sample_direction(sample: &ResearchSampleRef) -> Option<PolymarketSignalDirection> {
    match sample.alpha_direction.as_str() {
        "Long" => Some(PolymarketSignalDirection::Long),
        "Short" => Some(PolymarketSignalDirection::Short),
        _ => match sample.research_direction.as_str() {
            "Up" => Some(PolymarketSignalDirection::Long),
            "Down" => Some(PolymarketSignalDirection::Short),
            _ => None,
        },
    }
}

fn classify_liquidity_state(
    sample: &ResearchSampleRef,
    supports_direction: Option<PolymarketSignalDirection>,
) -> &'static str {
    if !sample.execution_grade || supports_direction.is_none() {
        return "LiquidityUnavailable";
    }
    let (expected_cvd, expected_depth, opposite_depth, expected_research_direction) =
        match supports_direction.expect("checked above") {
            PolymarketSignalDirection::Long => {
                ("Up", "BuyStrengthening", "SellStrengthening", "Up")
            }
            PolymarketSignalDirection::Short => {
                ("Down", "SellStrengthening", "BuyStrengthening", "Down")
            }
        };
    if sample.flow_state == "ValidContinuation"
        && sample.cvd_trend == expected_cvd
        && sample.depth_pressure == expected_depth
    {
        return "LiquidityConfirmed";
    }
    let research_direction_conflicts = matches!(sample.research_direction.as_str(), "Up" | "Down")
        && sample.research_direction != expected_research_direction;
    if sample.depth_pressure == opposite_depth || research_direction_conflicts {
        return "LiquidityConflict";
    }
    "LiquidityMixed"
}

fn classify_contract_time(
    contract_horizon_secs: u64,
    contract_end_time_ms: i64,
    sample_ts_ms: i64,
) -> ContractTimeContext {
    let remaining_ms = contract_end_time_ms.saturating_sub(sample_ts_ms);
    let remaining_secs = remaining_ms.div_euclid(1_000);
    let horizon_overlap = remaining_secs.clamp(0, 600) as f64 / 600.0;
    let time_bucket = if remaining_secs <= 0 {
        "Expired"
    } else {
        match contract_horizon_secs {
            300 if remaining_secs >= 240 => "Early5m",
            300 if remaining_secs >= 90 => "Partial5m",
            300 => "Late5m",
            600 if remaining_secs >= 540 => "Direct10m",
            600 if remaining_secs >= 300 => "Partial10m",
            600 => "Late10m",
            900 if remaining_secs >= 840 => "Early15m",
            900 if remaining_secs >= 600 => "Partial15m",
            900 if remaining_secs >= 540 => "TenMinuteOverlap15m",
            900 => "Late15m",
            _ => "UnsupportedHorizon",
        }
    };
    ContractTimeContext {
        contract_end_time_ms,
        remaining_secs,
        horizon_overlap,
        time_bucket: time_bucket.into(),
    }
}

fn resolve_contract_time(
    asset: &crate::config::PolymarketAssetConfig,
    sample_ts_ms: i64,
) -> (Option<ContractTimeContext>, &'static str) {
    let Some(horizon_secs @ (300 | 600 | 900)) = asset.contract_horizon_secs else {
        return (None, "Unavailable");
    };
    if let Some(contract_end_time_ms) = asset.contract_end_time_ms {
        return (
            Some(classify_contract_time(
                horizon_secs,
                contract_end_time_ms,
                sample_ts_ms,
            )),
            "Configured",
        );
    }
    let horizon_ms = (horizon_secs as i64).saturating_mul(1_000);
    let contract_end_time_ms = sample_ts_ms
        .div_euclid(horizon_ms)
        .saturating_add(1)
        .saturating_mul(horizon_ms);
    (
        Some(classify_contract_time(
            horizon_secs,
            contract_end_time_ms,
            sample_ts_ms,
        )),
        "UtcAlignedInferred",
    )
}

fn probability_change_at_horizon(
    snapshot: &LatestQuoteSnapshotV1,
    asset_id: &str,
    selected_event_at_ms: i64,
    horizon_ms: i64,
) -> Option<f64> {
    let current = snapshot
        .quotes
        .iter()
        .filter(|quote| quote.asset_id == asset_id && quote.event_at_ms == selected_event_at_ms)
        .max_by_key(|quote| quote.received_at_ms)?
        .mid_probability?;
    let cutoff = selected_event_at_ms.saturating_sub(horizon_ms);
    let previous_quote = snapshot
        .quotes
        .iter()
        .filter(|quote| quote.asset_id == asset_id && quote.event_at_ms <= cutoff)
        .max_by_key(|quote| quote.event_at_ms)?;
    if cutoff.saturating_sub(previous_quote.event_at_ms) > 2_000 {
        return None;
    }
    let previous = previous_quote.mid_probability?;
    Some(((current - previous) * 100_000_000.0).round() / 100_000_000.0)
}

impl PolymarketContextRow {
    const HEADER: &'static str = "schema_version,source_kind,run_id,observation_id,sample_id,sample_time,sample_ts_ms,alpha_rule_id,alpha_label,alpha_stage,alpha_direction,flow_state,cvd_trend,depth_pressure,vp_10m_position,research_direction,execution_grade,target_asset_id,target_label,market,quote_source,supports_direction,contract_horizon_secs,contract_end_time_ms,contract_end_time_source,remaining_secs,horizon_overlap,time_bucket,quote_event_at_ms,quote_received_at_ms,quote_age_ms,best_bid,best_ask,mid_probability,spread,probability_change_10s,probability_change_30s,join_status,probability_state,alpha_alignment,liquidity_state,combined_state";

    fn fields(&self, sample: &ResearchSampleRef) -> Vec<String> {
        vec![
            SCHEMA_VERSION.into(),
            sample.source_kind.clone(),
            sample.run_id.clone(),
            sample.observation_id.clone(),
            sample.sample_id.clone(),
            sample.sample_time.clone(),
            sample.sample_ts_ms.to_string(),
            sample.alpha_rule_id.clone(),
            sample.alpha_label.clone(),
            sample.alpha_stage.clone(),
            sample.alpha_direction.clone(),
            sample.flow_state.clone(),
            sample.cvd_trend.clone(),
            sample.depth_pressure.clone(),
            sample.vp_10m_position.clone(),
            sample.research_direction.clone(),
            sample.execution_grade.to_string(),
            self.target_asset_id.clone(),
            self.target_label.clone(),
            self.market.clone(),
            self.quote_source.clone(),
            self.supports_direction.clone(),
            self.contract_horizon_secs
                .map(|value| value.to_string())
                .unwrap_or_default(),
            optional_integer(self.contract_end_time_ms),
            self.contract_end_time_source.clone(),
            optional_integer(self.remaining_secs),
            optional_number(self.horizon_overlap),
            self.time_bucket.clone(),
            optional_integer(self.quote_event_at_ms),
            optional_integer(self.quote_received_at_ms),
            optional_integer(self.quote_age_ms),
            optional_number(self.best_bid),
            optional_number(self.best_ask),
            optional_number(self.mid_probability),
            optional_number(self.spread),
            optional_number(self.probability_change_10s),
            optional_number(self.probability_change_30s),
            self.join_status.clone(),
            self.probability_state.clone(),
            self.alpha_alignment.clone(),
            self.liquidity_state.clone(),
            self.combined_state.clone(),
        ]
    }

    fn classify_research_context(
        &mut self,
        sample: &ResearchSampleRef,
        asset: &crate::config::PolymarketAssetConfig,
        high_probability_threshold: f64,
    ) {
        self.supports_direction = asset
            .supports_direction
            .map(|direction| format!("{direction:?}"))
            .unwrap_or_default();
        self.contract_horizon_secs = asset.contract_horizon_secs;
        let (contract_time, source) = resolve_contract_time(asset, sample.sample_ts_ms);
        self.contract_end_time_source = source.into();
        if let Some(contract_time) = contract_time {
            self.contract_end_time_ms = Some(contract_time.contract_end_time_ms);
            self.remaining_secs = Some(contract_time.remaining_secs);
            self.horizon_overlap = Some(contract_time.horizon_overlap);
            self.time_bucket = contract_time.time_bucket;
        } else {
            self.time_bucket = "Unavailable".into();
        }
        let classification = classify_poly_liquidity(
            sample,
            asset.supports_direction,
            self.mid_probability,
            high_probability_threshold,
            &self.time_bucket,
            &self.join_status,
        );
        self.probability_state = classification.probability_state;
        self.alpha_alignment = classification.alpha_alignment;
        self.liquidity_state = classification.liquidity_state;
        self.combined_state = classification.combined_state;
    }
}

#[derive(Debug, Clone)]
pub(super) struct PolymarketResearchContextCollector {
    enabled: bool,
    static_assets: Vec<crate::config::PolymarketAssetConfig>,
    auto_discovery_enabled: bool,
    resolved_assets_path: PathBuf,
    latest_quotes_path: PathBuf,
    output_path: PathBuf,
    budget_root: PathBuf,
    max_quote_age_ms: i64,
    two_leg_limits: two_leg::PairAssemblyLimits,
    registry_expiry_grace_ms: i64,
    high_probability_threshold: f64,
    retention: crate::storage::StorageRetention,
    slo_dir: PathBuf,
    log_budget_bytes: u64,
    storage_maintenance: Option<crate::storage::StorageMaintenance>,
}

impl PolymarketResearchContextCollector {
    #[cfg(test)]
    pub(super) fn new(config: &Config) -> Self {
        Self::new_with_storage_maintenance(config, None)
    }

    pub(super) fn new_with_storage_maintenance(
        config: &Config,
        storage_maintenance: Option<crate::storage::StorageMaintenance>,
    ) -> Self {
        let static_assets = config
            .polymarket
            .assets
            .iter()
            .filter(|asset| !asset.asset_id.trim().is_empty())
            .cloned()
            .collect::<Vec<_>>();
        let auto_discovery_enabled = !config.polymarket.auto_markets.is_empty()
            || config.polymarket.target_discovery_enabled;
        let output_path = PathBuf::from(&config.polymarket.research_context_csv_path);
        let budget_root = output_path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("."));
        Self {
            enabled: config.polymarket.research_join_enabled
                && (!static_assets.is_empty() || auto_discovery_enabled)
                && !config
                    .polymarket
                    .research_context_csv_path
                    .trim()
                    .is_empty(),
            static_assets,
            auto_discovery_enabled,
            resolved_assets_path: PathBuf::from(&config.polymarket.resolved_assets_path),
            latest_quotes_path: PathBuf::from(&config.polymarket.latest_quotes_path),
            output_path,
            budget_root,
            max_quote_age_ms: config.polymarket.max_research_quote_age_ms.max(0),
            two_leg_limits: two_leg::PairAssemblyLimits {
                quote_max_age_ms: config.poly_two_leg_research.quote_max_age_ms.max(0),
                contract_clock_tolerance_ms: config
                    .poly_two_leg_research
                    .contract_clock_tolerance_ms
                    .max(0),
                max_spread: config.poly_two_leg_research.max_spread.max(0.0),
            },
            registry_expiry_grace_ms: if config.polymarket.auto_markets.is_empty() {
                config.polymarket.discovery_refresh_secs.saturating_mul(3)
            } else {
                config
                    .polymarket
                    .discovery_rollover_grace_secs
                    .saturating_add(
                        config
                            .polymarket
                            .discovery_rollover_refresh_secs
                            .saturating_mul(3),
                    )
            }
            .saturating_mul(1_000)
            .max(60_000)
            .min(i64::MAX as u64) as i64,
            high_probability_threshold: if config.polymarket.high_probability_threshold.is_finite()
                && (0.0..=1.0).contains(&config.polymarket.high_probability_threshold)
            {
                config.polymarket.high_probability_threshold
            } else {
                0.65
            },
            retention: crate::storage::StorageRetention {
                max_file_bytes: config.storage.max_file_bytes,
                max_archives: config.storage.max_archives,
            },
            slo_dir: PathBuf::from(&config.slo.artifacts_dir),
            log_budget_bytes: config.storage.research_budget_bytes.saturating_mul(3) / 4,
            storage_maintenance,
        }
    }

    pub(super) fn observe_samples(&self, samples: &[ResearchSampleRef]) {
        if !self.enabled || samples.is_empty() {
            return;
        }
        let snapshot = match fs::read(&self.latest_quotes_path) {
            Ok(raw) => match serde_json::from_slice::<LatestQuoteSnapshotV1>(&raw) {
                Ok(snapshot) => Some(snapshot),
                Err(error) => {
                    self.record_failure("latest_snapshot_parse", &error.into());
                    None
                }
            },
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
            Err(error) => {
                self.record_failure("latest_snapshot_read", &error.into());
                None
            }
        };
        let target_assets = self.load_target_assets();

        let mut wrote_row = false;
        for sample in samples {
            let active_assets = target_assets
                .iter()
                .filter(|asset| contract_is_active_at(asset, sample.sample_ts_ms))
                .collect::<Vec<_>>();
            let target_asset_ids = active_assets
                .iter()
                .map(|asset| asset.asset_id.trim().to_string())
                .collect::<Vec<_>>();
            for mut row in join_rows(
                sample,
                &target_asset_ids,
                snapshot.as_ref(),
                self.max_quote_age_ms,
            ) {
                if let Some(asset) = active_assets
                    .iter()
                    .copied()
                    .find(|asset| asset.asset_id.trim() == row.target_asset_id)
                {
                    if row.target_label.is_empty() {
                        row.target_label = asset.label.clone();
                    }
                    row.classify_research_context(sample, asset, self.high_probability_threshold);
                }
                if let Err(error) = append_csv_row(
                    &self.output_path,
                    PolymarketContextRow::HEADER,
                    &row.fields(sample),
                    CsvHeaderPolicy::RotateDotLegacyOnMismatch,
                ) {
                    self.record_failure("context_csv", &error);
                } else {
                    wrote_row = true;
                }
            }
        }
        if wrote_row {
            self.schedule_storage_maintenance();
        }
    }

    pub(super) fn ten_minute_pricing_features(
        &self,
        as_of_ms: i64,
        target_settlement_ms: i64,
    ) -> TenMinuteCrossMarketFeaturesV1 {
        if !self.enabled {
            let mut features = TenMinuteCrossMarketFeaturesV1::default();
            features.generated_at_ms = as_of_ms;
            features.blockers = vec!["cross_market_disabled".to_string()];
            return features;
        }
        let snapshot = fs::read(&self.latest_quotes_path)
            .ok()
            .and_then(|raw| serde_json::from_slice::<LatestQuoteSnapshotV1>(&raw).ok());
        build_ten_minute_cross_market_features(
            &self.load_target_assets(),
            snapshot.as_ref(),
            as_of_ms,
            target_settlement_ms,
            self.max_quote_age_ms,
        )
    }

    pub(super) fn two_leg_pair(
        &self,
        protocol: crate::features::poly_two_leg_time::TwoLegTimeProtocol,
        phase: crate::features::poly_two_leg_time::SamplePhase,
        as_of_ms: i64,
    ) -> two_leg::PolyTwoLegPairV1 {
        let snapshot = fs::read(&self.latest_quotes_path)
            .ok()
            .and_then(|raw| serde_json::from_slice::<LatestQuoteSnapshotV1>(&raw).ok());
        two_leg::assemble_pair(
            protocol,
            phase,
            as_of_ms,
            &self.load_target_assets(),
            snapshot.as_ref(),
            self.two_leg_limits,
        )
    }

    fn schedule_storage_maintenance(&self) {
        if let Some(maintenance) = &self.storage_maintenance {
            maintenance.enqueue(
                self.output_path.clone(),
                self.retention,
                self.budget_root.clone(),
                self.log_budget_bytes,
                vec![self.output_path.clone()],
                self.slo_dir.clone(),
            );
            return;
        }
        match crate::storage::rotate_compressed_if_needed(&self.output_path, self.retention) {
            Ok(Some(_)) => {
                if let Err(error) = crate::storage::enforce_managed_storage_budget(
                    &self.budget_root,
                    self.log_budget_bytes,
                    std::slice::from_ref(&self.output_path),
                ) {
                    self.record_failure("budget", &error);
                }
            }
            Ok(None) => {}
            Err(error) => self.record_failure("rotation", &error),
        }
    }

    pub(super) fn format_terminal_status_cn(&self, now_ms: i64) -> Option<String> {
        if !self.enabled {
            return None;
        }
        let (target_assets, registry_generated_at_ms) =
            self.load_target_assets_with_registry_time();
        if target_assets.is_empty() {
            return Some("[Poly] 自动换期=等待".into());
        }
        let snapshot = fs::read(&self.latest_quotes_path)
            .ok()
            .and_then(|raw| serde_json::from_slice::<LatestQuoteSnapshotV1>(&raw).ok());
        let mut horizons = target_assets
            .iter()
            .filter(|asset| is_directional_asset(asset))
            .filter(|asset| contract_is_active_at(asset, now_ms))
            .filter_map(|asset| asset.contract_horizon_secs)
            .collect::<Vec<_>>();
        horizons.sort_unstable();
        horizons.dedup();

        let mut sections = horizons
            .into_iter()
            .map(|horizon_secs| {
                format_terminal_horizon(
                    &target_assets,
                    snapshot.as_ref(),
                    horizon_secs,
                    now_ms,
                    self.max_quote_age_ms,
                )
            })
            .collect::<Vec<_>>();
        if sections.is_empty() {
            let latest_directional_end_ms = target_assets
                .iter()
                .filter(|asset| is_directional_asset(asset))
                .filter_map(|asset| asset.contract_end_time_ms)
                .max();
            let directional_registry_expired = latest_directional_end_ms.is_some_and(|end_ms| {
                now_ms > end_ms.saturating_add(self.registry_expiry_grace_ms)
            });
            let registry_stale = registry_generated_at_ms
                .map(|generated_at_ms| {
                    now_ms > generated_at_ms.saturating_add(self.registry_expiry_grace_ms)
                })
                .unwrap_or(true);
            if self.auto_discovery_enabled && directional_registry_expired && registry_stale {
                let stale_secs = registry_generated_at_ms
                    .or(latest_directional_end_ms)
                    .map(|updated_at_ms| now_ms.saturating_sub(updated_at_ms).div_euclid(1_000))
                    .unwrap_or_default();
                sections.push(format!(
                    "状态=采集器停更 数据停更={} 自动换期=失败",
                    format_remaining_time(Some(stale_secs))
                ));
                return Some(format!("[Poly] {}", sections.join(" | ")));
            }
            sections.push("状态=等待换期".into());
        }
        Some(format!("[Poly] {}", sections.join(" | ")))
    }

    fn load_target_assets(&self) -> Vec<crate::config::PolymarketAssetConfig> {
        self.load_target_assets_with_registry_time().0
    }

    fn load_target_assets_with_registry_time(
        &self,
    ) -> (Vec<crate::config::PolymarketAssetConfig>, Option<i64>) {
        let mut assets = self.static_assets.clone();
        if !self.auto_discovery_enabled {
            return (assets, None);
        }
        let generated_at_ms = match fs::read(&self.resolved_assets_path) {
            Ok(raw) => match serde_json::from_slice::<ResolvedAssetsSnapshotV1>(&raw) {
                Ok(snapshot) => {
                    let generated_at_ms = snapshot.generated_at_ms;
                    merge_assets(&mut assets, snapshot.assets);
                    Some(generated_at_ms)
                }
                Err(error) => {
                    self.record_failure("resolved_assets_parse", &error.into());
                    None
                }
            },
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
            Err(error) => {
                self.record_failure("resolved_assets_read", &error.into());
                None
            }
        };
        (assets, generated_at_ms)
    }

    fn record_failure(&self, operation: &str, error: &anyhow::Error) {
        warn!("Polymarket research context {operation} failed: {error:#}");
        if let Err(slo_error) = crate::slo::append_feed_observation_jsonl(
            &self.slo_dir,
            "polymarket_research_context",
            crate::slo::FeedObservation::dropped(1),
        ) {
            warn!("failed to append Polymarket research context SLO: {slo_error:#}");
        }
    }
}

fn build_ten_minute_cross_market_features(
    assets: &[crate::config::PolymarketAssetConfig],
    snapshot: Option<&LatestQuoteSnapshotV1>,
    as_of_ms: i64,
    target_settlement_ms: i64,
    max_quote_age_ms: i64,
) -> TenMinuteCrossMarketFeaturesV1 {
    let mut features = TenMinuteCrossMarketFeaturesV1 {
        generated_at_ms: as_of_ms,
        blockers: Vec::new(),
        ..Default::default()
    };
    let Some(snapshot) = snapshot else {
        features
            .blockers
            .push("cross_market_snapshot_unavailable".into());
        return features;
    };
    let mut groups = BTreeMap::<(String, i64), Vec<&crate::config::PolymarketAssetConfig>>::new();
    for asset in assets.iter().filter(|asset| {
        contract_is_active_at(asset, as_of_ms)
            && asset.supports_direction.is_some()
            && asset.contract_end_time_ms.is_some()
    }) {
        groups
            .entry((
                asset.market_key.clone(),
                asset.contract_end_time_ms.expect("filtered contract end"),
            ))
            .or_default()
            .push(asset);
    }
    let selected = groups
        .into_iter()
        .filter(|(_, assets)| {
            assets
                .iter()
                .any(|asset| asset.supports_direction == Some(PolymarketSignalDirection::Long))
                && assets
                    .iter()
                    .any(|asset| asset.supports_direction == Some(PolymarketSignalDirection::Short))
        })
        .min_by_key(|((_, end_ms), _)| end_ms.saturating_sub(target_settlement_ms).abs());
    let Some(((market_key, contract_end_ms), selected_assets)) = selected else {
        features
            .blockers
            .push("cross_market_directional_pair_unavailable".into());
        return features;
    };
    let up_asset = selected_assets
        .iter()
        .find(|asset| asset.supports_direction == Some(PolymarketSignalDirection::Long))
        .copied()
        .expect("selected pair has up asset");
    let down_asset = selected_assets
        .iter()
        .find(|asset| asset.supports_direction == Some(PolymarketSignalDirection::Short))
        .copied()
        .expect("selected pair has down asset");
    let alignment_ms = contract_end_ms.saturating_sub(target_settlement_ms);
    let expected_start_ms = target_settlement_ms.saturating_sub(600_000);
    let contract_start_ms = up_asset.contract_start_time_ms;
    features.source_market_key = market_key;
    features.source_contract_horizon_secs = up_asset.contract_horizon_secs;
    features.source_contract_start_time_ms = contract_start_ms;
    features.source_contract_end_time_ms = Some(contract_end_ms);
    features.window_start_alignment_ms =
        contract_start_ms.map(|start_ms| start_ms.saturating_sub(expected_start_ms));
    features.settlement_alignment_ms = Some(alignment_ms);
    features.remaining_secs = Some(contract_end_ms.saturating_sub(as_of_ms).div_euclid(1_000));
    if alignment_ms.abs() > 1_000 {
        features
            .blockers
            .push("cross_market_horizon_mismatch".into());
    }
    if down_asset.contract_start_time_ms != contract_start_ms {
        features
            .blockers
            .push("cross_market_pair_start_mismatch".into());
    }
    match features.window_start_alignment_ms {
        Some(start_alignment_ms) if start_alignment_ms.abs() > 1_000 => features
            .blockers
            .push("cross_market_window_start_mismatch".into()),
        None => features
            .blockers
            .push("cross_market_contract_start_missing".into()),
        Some(_) => {}
    }

    let up_quote = latest_as_of_quote(snapshot, &up_asset.asset_id, as_of_ms);
    let down_quote = latest_as_of_quote(snapshot, &down_asset.asset_id, as_of_ms);
    let up_age = up_quote.map(|quote| as_of_ms.saturating_sub(quote.event_at_ms));
    let down_age = down_quote.map(|quote| as_of_ms.saturating_sub(quote.event_at_ms));
    features.quote_age_ms = up_age.into_iter().chain(down_age).max();
    if up_quote.is_none() || down_quote.is_none() {
        features
            .blockers
            .push("cross_market_asof_quote_missing".into());
    }
    if features
        .quote_age_ms
        .is_some_and(|age_ms| age_ms < 0 || age_ms > max_quote_age_ms)
    {
        features.blockers.push("cross_market_quote_stale".into());
    }
    let quotes_fresh = features
        .quote_age_ms
        .is_some_and(|age_ms| age_ms >= 0 && age_ms <= max_quote_age_ms);
    let up_probability = up_quote.and_then(|quote| valid_probability(quote.mid_probability));
    let down_probability = down_quote.and_then(|quote| valid_probability(quote.mid_probability));
    if up_probability.is_none() || down_probability.is_none() {
        features
            .blockers
            .push("cross_market_probability_missing".into());
    }
    if let (Some(up), Some(down)) = (up_probability, down_probability) {
        let closure = up + down;
        if (closure - 1.0).abs() > MAX_BINARY_PROBABILITY_CLOSURE_GAP {
            features
                .blockers
                .push("cross_market_probability_not_closed".into());
        } else if quotes_fresh && closure > f64::EPSILON {
            features.market_up_probability = Some(up / closure);
            features.spread = up_quote
                .and_then(|quote| quote.spread)
                .into_iter()
                .chain(down_quote.and_then(|quote| quote.spread))
                .filter(|spread| spread.is_finite() && *spread >= 0.0)
                .max_by(f64::total_cmp);
            if let Some(up_quote) = up_quote {
                features.probability_change_10s = probability_change_at_horizon(
                    snapshot,
                    &up_asset.asset_id,
                    up_quote.event_at_ms,
                    10_000,
                );
                features.probability_change_30s = probability_change_at_horizon(
                    snapshot,
                    &up_asset.asset_id,
                    up_quote.event_at_ms,
                    30_000,
                );
            }
        }
    }
    features.blockers.sort();
    features.blockers.dedup();
    features.ready = features.blockers.is_empty() && features.market_up_probability.is_some();
    features
}

fn latest_as_of_quote<'a>(
    snapshot: &'a LatestQuoteSnapshotV1,
    asset_id: &str,
    as_of_ms: i64,
) -> Option<&'a super::polymarket_probability::LatestQuoteV1> {
    snapshot
        .quotes
        .iter()
        .filter(|quote| quote.asset_id == asset_id && quote.event_at_ms <= as_of_ms)
        .max_by_key(|quote| quote.event_at_ms)
}

fn valid_probability(value: Option<f64>) -> Option<f64> {
    value.filter(|value| value.is_finite() && (0.0..=1.0).contains(value))
}

fn format_terminal_horizon(
    assets: &[crate::config::PolymarketAssetConfig],
    snapshot: Option<&LatestQuoteSnapshotV1>,
    horizon_secs: u64,
    now_ms: i64,
    max_quote_age_ms: i64,
) -> String {
    let active_assets = assets
        .iter()
        .filter(|asset| {
            is_directional_asset(asset)
                && asset.contract_horizon_secs == Some(horizon_secs)
                && contract_is_active_at(asset, now_ms)
        })
        .collect::<Vec<_>>();
    let remaining_secs = active_assets
        .iter()
        .filter_map(|asset| asset.contract_end_time_ms)
        .map(|end_ms| end_ms.saturating_sub(now_ms).div_euclid(1_000).max(0))
        .min();
    let Some(contract_assets) = select_terminal_contract_pair(&active_assets) else {
        return format!(
            "{} 合约错期 ({})",
            format_contract_horizon(horizon_secs),
            format_remaining_time(remaining_secs),
        );
    };
    let up = terminal_quote_for_direction(
        &contract_assets,
        snapshot,
        PolymarketSignalDirection::Long,
        now_ms,
    );
    let down = terminal_quote_for_direction(
        &contract_assets,
        snapshot,
        PolymarketSignalDirection::Short,
        now_ms,
    );
    let ranking = classify_terminal_probability_ranking(up, down, max_quote_age_ms);
    if let (Some((most_direction, most_probability)), Some((least_direction, least_probability))) =
        (ranking.most_likely, ranking.least_likely)
    {
        return format!(
            "{} {most_direction} {} > {least_direction} {} ({})",
            format_contract_horizon(horizon_secs),
            format_probability(Some(most_probability)),
            format_probability(Some(least_probability)),
            format_remaining_time(remaining_secs),
        );
    }
    let unavailable = match ranking.constraint {
        "报价陈旧" => format!("报价陈旧 age={}", format_terminal_age(ranking.age_ms)),
        constraint => format!("{}:{constraint}", ranking.state),
    };
    format!(
        "{} {unavailable} ({})",
        format_contract_horizon(horizon_secs),
        format_remaining_time(remaining_secs),
    )
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct TerminalProbabilityRanking {
    most_likely: Option<(&'static str, f64)>,
    least_likely: Option<(&'static str, f64)>,
    age_ms: Option<i64>,
    state: &'static str,
    constraint: &'static str,
}

fn classify_terminal_probability_ranking(
    up: Option<(f64, i64)>,
    down: Option<(f64, i64)>,
    max_quote_age_ms: i64,
) -> TerminalProbabilityRanking {
    let age_ms = up
        .map(|(_, age_ms)| age_ms)
        .into_iter()
        .chain(down.map(|(_, age_ms)| age_ms))
        .max();
    let (Some((up_probability, _)), Some((down_probability, _))) = (up, down) else {
        return TerminalProbabilityRanking {
            most_likely: None,
            least_likely: None,
            age_ms,
            state: "等待报价",
            constraint: if up.is_none() && down.is_none() {
                "双边缺失"
            } else {
                "单边缺失"
            },
        };
    };
    if age_ms.is_none_or(|age_ms| age_ms > max_quote_age_ms) {
        return TerminalProbabilityRanking {
            most_likely: None,
            least_likely: None,
            age_ms,
            state: "陈旧",
            constraint: "报价陈旧",
        };
    }
    if (up_probability + down_probability - 1.0).abs() > MAX_BINARY_PROBABILITY_CLOSURE_GAP {
        return TerminalProbabilityRanking {
            most_likely: None,
            least_likely: None,
            age_ms,
            state: "实时",
            constraint: "概率不闭合",
        };
    }
    if (up_probability - down_probability).abs() <= MIN_TERMINAL_PROBABILITY_RANK_GAP {
        return TerminalProbabilityRanking {
            most_likely: None,
            least_likely: None,
            age_ms,
            state: "实时",
            constraint: "概率持平",
        };
    }
    let (most_likely, least_likely) = if up_probability >= down_probability {
        (("Up", up_probability), ("Down", down_probability))
    } else {
        (("Down", down_probability), ("Up", up_probability))
    };
    TerminalProbabilityRanking {
        most_likely: Some(most_likely),
        least_likely: Some(least_likely),
        age_ms,
        state: "实时",
        constraint: "通过",
    }
}

fn select_terminal_contract_pair<'a>(
    active_assets: &[&'a crate::config::PolymarketAssetConfig],
) -> Option<Vec<&'a crate::config::PolymarketAssetConfig>> {
    active_assets
        .iter()
        .filter(|asset| asset.supports_direction == Some(PolymarketSignalDirection::Long))
        .filter_map(|up| {
            let down = active_assets.iter().find(|down| {
                down.supports_direction == Some(PolymarketSignalDirection::Short)
                    && down.contract_start_time_ms == up.contract_start_time_ms
                    && down.contract_end_time_ms == up.contract_end_time_ms
            })?;
            Some((
                up.contract_start_time_ms.unwrap_or(i64::MIN),
                vec![*up, *down],
            ))
        })
        .max_by_key(|(start_time_ms, _)| *start_time_ms)
        .map(|(_, pair)| pair)
}

fn terminal_quote_for_direction(
    active_assets: &[&crate::config::PolymarketAssetConfig],
    snapshot: Option<&LatestQuoteSnapshotV1>,
    direction: PolymarketSignalDirection,
    now_ms: i64,
) -> Option<(f64, i64)> {
    let snapshot = snapshot?;
    active_assets
        .iter()
        .filter(|asset| asset.supports_direction == Some(direction))
        .flat_map(|asset| {
            snapshot
                .quotes
                .iter()
                .filter(move |quote| quote.asset_id == asset.asset_id)
        })
        .filter(|quote| quote.event_at_ms <= now_ms)
        .filter_map(|quote| {
            quote
                .mid_probability
                .filter(|probability| probability.is_finite() && (0.0..=1.0).contains(probability))
                .map(|probability| (quote.event_at_ms, probability))
        })
        .max_by_key(|(event_at_ms, _)| *event_at_ms)
        .map(|(event_at_ms, probability)| (probability, now_ms.saturating_sub(event_at_ms)))
}

fn format_contract_horizon(horizon_secs: u64) -> String {
    if horizon_secs.is_multiple_of(60) {
        format!("{}m", horizon_secs / 60)
    } else {
        format!("{horizon_secs}s")
    }
}

fn format_probability(probability: Option<f64>) -> String {
    probability
        .map(|probability| format!("{:.1}%", probability * 100.0))
        .unwrap_or_else(|| "--".into())
}

fn format_terminal_age(age_ms: Option<i64>) -> String {
    match age_ms {
        Some(age_ms) if age_ms < 1_000 => format!("{age_ms}ms"),
        Some(age_ms) => format!("{:.1}s", age_ms as f64 / 1_000.0),
        None => "--".into(),
    }
}

fn format_remaining_time(remaining_secs: Option<i64>) -> String {
    remaining_secs
        .map(|remaining_secs| format!("{}m{}s", remaining_secs / 60, remaining_secs % 60))
        .unwrap_or_else(|| "--".into())
}

fn merge_assets(
    assets: &mut Vec<crate::config::PolymarketAssetConfig>,
    discovered: Vec<crate::config::PolymarketAssetConfig>,
) {
    for asset in discovered {
        if let Some(existing) = assets
            .iter_mut()
            .find(|existing| existing.asset_id.trim() == asset.asset_id.trim())
        {
            *existing = asset;
        } else if !asset.asset_id.trim().is_empty() {
            assets.push(asset);
        }
    }
}

fn is_directional_asset(asset: &crate::config::PolymarketAssetConfig) -> bool {
    asset.contract_kind == crate::config::PolymarketContractKind::Directional
        || asset.supports_direction.is_some()
}

fn contract_is_active_at(asset: &crate::config::PolymarketAssetConfig, sample_ts_ms: i64) -> bool {
    let started = asset
        .contract_start_time_ms
        .is_none_or(|start| sample_ts_ms >= start);
    let not_ended = asset
        .contract_end_time_ms
        .is_none_or(|end| sample_ts_ms < end);
    started && not_ended
}

fn join_rows(
    sample: &ResearchSampleRef,
    target_asset_ids: &[String],
    snapshot: Option<&LatestQuoteSnapshotV1>,
    max_quote_age_ms: i64,
) -> Vec<PolymarketContextRow> {
    let quotes = snapshot
        .map(|snapshot| snapshot.quotes.as_slice())
        .unwrap_or(&[]);
    target_asset_ids
        .iter()
        .map(|asset_id| {
            let matching_quotes = quotes
                .iter()
                .filter(|quote| quote.asset_id == *asset_id)
                .collect::<Vec<_>>();
            let quote = matching_quotes
                .iter()
                .copied()
                .filter(|quote| quote.event_at_ms <= sample.sample_ts_ms)
                .max_by_key(|quote| quote.event_at_ms)
                .or_else(|| {
                    matching_quotes
                        .iter()
                        .copied()
                        .min_by_key(|quote| quote.event_at_ms)
                });
            let Some(quote) = quote else {
                return PolymarketContextRow {
                    target_asset_id: asset_id.clone(),
                    target_label: String::new(),
                    market: String::new(),
                    quote_source: String::new(),
                    join_status: "no_quote".into(),
                    quote_event_at_ms: None,
                    quote_received_at_ms: None,
                    quote_age_ms: None,
                    best_bid: None,
                    best_ask: None,
                    mid_probability: None,
                    spread: None,
                    probability_change_10s: None,
                    probability_change_30s: None,
                    supports_direction: String::new(),
                    contract_horizon_secs: None,
                    contract_end_time_ms: None,
                    contract_end_time_source: String::new(),
                    remaining_secs: None,
                    horizon_overlap: None,
                    time_bucket: String::new(),
                    probability_state: String::new(),
                    alpha_alignment: String::new(),
                    liquidity_state: String::new(),
                    combined_state: String::new(),
                };
            };
            let age_ms = sample.sample_ts_ms - quote.event_at_ms;
            let join_status = if age_ms < 0 {
                "future_quote"
            } else if age_ms > max_quote_age_ms {
                "stale_quote"
            } else {
                "matched"
            };
            let valid = join_status == "matched";
            PolymarketContextRow {
                target_asset_id: asset_id.clone(),
                target_label: quote.label.clone(),
                market: quote.market.clone(),
                quote_source: quote.source.clone(),
                join_status: join_status.into(),
                quote_event_at_ms: Some(quote.event_at_ms),
                quote_received_at_ms: Some(quote.received_at_ms),
                quote_age_ms: Some(age_ms),
                best_bid: valid.then_some(quote.best_bid).flatten(),
                best_ask: valid.then_some(quote.best_ask).flatten(),
                mid_probability: valid.then_some(quote.mid_probability).flatten(),
                spread: valid.then_some(quote.spread).flatten(),
                probability_change_10s: valid
                    .then(|| {
                        snapshot.and_then(|snapshot| {
                            probability_change_at_horizon(
                                snapshot,
                                asset_id,
                                quote.event_at_ms,
                                10_000,
                            )
                        })
                    })
                    .flatten(),
                probability_change_30s: valid
                    .then(|| {
                        snapshot.and_then(|snapshot| {
                            probability_change_at_horizon(
                                snapshot,
                                asset_id,
                                quote.event_at_ms,
                                30_000,
                            )
                        })
                    })
                    .flatten(),
                supports_direction: String::new(),
                contract_horizon_secs: None,
                contract_end_time_ms: None,
                contract_end_time_source: String::new(),
                remaining_secs: None,
                horizon_overlap: None,
                time_bucket: String::new(),
                probability_state: String::new(),
                alpha_alignment: String::new(),
                liquidity_state: String::new(),
                combined_state: String::new(),
            }
        })
        .collect()
}

fn optional_integer(value: Option<i64>) -> String {
    value.map(|value| value.to_string()).unwrap_or_default()
}

fn optional_number(value: Option<f64>) -> String {
    value.map(|value| format!("{value:.8}")).unwrap_or_default()
}

#[cfg(test)]
mod tests;
