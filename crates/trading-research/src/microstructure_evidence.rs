use crate::wall_process_collection::{PROJECTION_PROTOCOL_V2, ProcessFeatures};
use anyhow::{Context, Result, ensure};
use std::collections::BTreeMap;
use trading_core::microstructure_evidence::{
    ComponentAvailabilityV1, ContinuousDepthFactsV1, EvidenceClockV1, EvidenceComponentV1,
    MicrostructureEvidenceV1, PROTOCOL, PriceResponseFactsV1, RegimeContextFactsV1,
    TradeHorizonFactsV1, TradeImpulseFactsV1, WallEvidenceCompletenessV1, WallLifecycleFactsV1,
    WallSideLifecycleFactsV1,
};

#[derive(Clone, Debug)]
pub struct SourceEvidenceInputV1 {
    pub source_identity: String,
    pub lineage_identity: String,
    pub quality_epoch: u64,
    pub clock: EvidenceClockV1,
}

pub struct EvidenceAssemblyInputV1<'a> {
    pub symbol: &'a str,
    pub as_of_ms: i64,
    pub trade_source: SourceEvidenceInputV1,
    pub timeline_feature_names: &'a [String],
    pub timeline_features: &'a [f64],
    pub depth_source: SourceEvidenceInputV1,
    pub depth_feature_names: &'a [String],
    pub depth_features: Option<&'a [f64]>,
    pub depth_rejection: Option<&'a str>,
    pub wall_source: SourceEvidenceInputV1,
    pub wall_process: Option<&'a ProcessFeatures>,
    pub wall_rejection: Option<&'a str>,
    pub regime_source: SourceEvidenceInputV1,
    pub candle_feature_names: &'a [String],
    pub candle_features: Option<&'a [f64]>,
    pub regime_rejection: Option<&'a str>,
}

struct FeatureMap<'a> {
    values: BTreeMap<&'a str, f64>,
}

impl<'a> FeatureMap<'a> {
    fn new(names: &'a [String], values: &'a [f64], error: &str) -> Result<Self> {
        ensure!(names.len() == values.len(), "{error}_WIDTH");
        let mut mapped = BTreeMap::new();
        for (name, value) in names.iter().zip(values) {
            ensure!(
                !name.is_empty() && value.is_finite(),
                "{error}_FEATURE_VALUE"
            );
            ensure!(
                mapped.insert(name.as_str(), *value).is_none(),
                "{error}_DUPLICATE_FEATURE"
            );
        }
        Ok(Self { values: mapped })
    }

    fn get(&self, name: &str, error: &str) -> Result<f64> {
        self.values.get(name).copied().context(error.to_string())
    }
}

fn available<T>(source: &SourceEvidenceInputV1, facts: T) -> EvidenceComponentV1<T> {
    EvidenceComponentV1 {
        availability: ComponentAvailabilityV1::Available,
        source_identity: source.source_identity.clone(),
        quality_epoch: source.quality_epoch,
        clock: source.clock.clone(),
        facts: Some(facts),
    }
}

fn unavailable<T>(source: &SourceEvidenceInputV1, reason: &str) -> EvidenceComponentV1<T> {
    EvidenceComponentV1 {
        availability: ComponentAvailabilityV1::Unavailable {
            reason: reason.into(),
        },
        source_identity: source.source_identity.clone(),
        quality_epoch: source.quality_epoch,
        clock: source.clock.clone(),
        facts: None,
    }
}

fn expm1_count(value: f64, error: &str) -> Result<u64> {
    let count = value.exp_m1();
    ensure!(
        count.is_finite() && count >= 0.0 && count <= u64::MAX as f64,
        "{error}"
    );
    let rounded = count.round();
    ensure!((count - rounded).abs() <= 1e-6, "{error}");
    Ok(rounded as u64)
}

fn expm1_nonnegative(value: f64, error: &str) -> Result<f64> {
    let result = value.exp_m1();
    ensure!(result.is_finite() && result >= 0.0, "{error}");
    Ok(result)
}

fn trade_facts(map: &FeatureMap<'_>) -> Result<TradeImpulseFactsV1> {
    let mut horizons = Vec::new();
    for seconds in crate::rolling_entry::dataset::MICRO_HORIZONS_SECONDS {
        let prefix = format!("micro_{seconds}s");
        horizons.push(TradeHorizonFactsV1 {
            horizon_seconds: seconds.try_into().context("EVIDENCE_TRADE_HORIZON")?,
            trade_count: expm1_count(
                map.get(
                    &format!("{prefix}_trade_count_log"),
                    "EVIDENCE_TRADE_COUNT_MISSING",
                )?,
                "EVIDENCE_TRADE_COUNT",
            )?,
            quote_notional: expm1_nonnegative(
                map.get(
                    &format!("{prefix}_quote_volume_log"),
                    "EVIDENCE_TRADE_NOTIONAL_MISSING",
                )?,
                "EVIDENCE_TRADE_NOTIONAL",
            )?,
            signed_notional_ratio: map.get(
                &format!("{prefix}_signed_notional_ratio"),
                "EVIDENCE_TRADE_PRESSURE_MISSING",
            )?,
            displacement_bps: map.get(
                &format!("{prefix}_displacement_bps"),
                "EVIDENCE_TRADE_DISPLACEMENT_MISSING",
            )?,
            path_length_bps: map.get(
                &format!("{prefix}_path_length_bps"),
                "EVIDENCE_TRADE_PATH_MISSING",
            )?,
            path_efficiency: map.get(
                &format!("{prefix}_efficiency"),
                "EVIDENCE_TRADE_EFFICIENCY_MISSING",
            )?,
        });
    }
    Ok(TradeImpulseFactsV1 { horizons })
}

fn response_facts(trade: &TradeImpulseFactsV1) -> Result<PriceResponseFactsV1> {
    let short = trade
        .horizons
        .iter()
        .find(|horizon| horizon.horizon_seconds == 5)
        .context("EVIDENCE_RESPONSE_SHORT_MISSING")?;
    let medium = trade
        .horizons
        .iter()
        .find(|horizon| horizon.horizon_seconds == 30)
        .context("EVIDENCE_RESPONSE_MEDIUM_MISSING")?;
    Ok(PriceResponseFactsV1 {
        short_horizon_seconds: short.horizon_seconds,
        medium_horizon_seconds: medium.horizon_seconds,
        signed_response_short_bps: short.displacement_bps,
        signed_response_medium_bps: medium.displacement_bps,
        efficiency_short: short.path_efficiency,
        efficiency_medium: medium.path_efficiency,
    })
}

fn depth_facts(map: &FeatureMap<'_>) -> Result<ContinuousDepthFactsV1> {
    let value = |name, error| map.get(name, error);
    let m2_bid_log = value("m2_log_bid_common_radius", "EVIDENCE_DEPTH_M2_BID_MISSING")?;
    let m2_ask_log = value("m2_log_ask_common_radius", "EVIDENCE_DEPTH_M2_ASK_MISSING")?;
    let m3_bid_log = value("m3_log_bid_common_radius", "EVIDENCE_DEPTH_M3_BID_MISSING")?;
    let m3_ask_log = value("m3_log_ask_common_radius", "EVIDENCE_DEPTH_M3_ASK_MISSING")?;
    let m2_imbalance = value(
        "m2_imbalance_common_radius",
        "EVIDENCE_DEPTH_M2_IMBALANCE_MISSING",
    )?;
    let m3_imbalance = value(
        "m3_imbalance_common_radius",
        "EVIDENCE_DEPTH_M3_IMBALANCE_MISSING",
    )?;
    let recorded_bid_delta = value(
        "m3_minus_m2_log_bid_common_radius",
        "EVIDENCE_DEPTH_BID_DELTA_MISSING",
    )?;
    let recorded_ask_delta = value(
        "m3_minus_m2_log_ask_common_radius",
        "EVIDENCE_DEPTH_ASK_DELTA_MISSING",
    )?;
    let recorded_imbalance_delta = value(
        "m3_minus_m2_imbalance_common_radius",
        "EVIDENCE_DEPTH_IMBALANCE_DELTA_MISSING",
    )?;
    ensure!(
        (recorded_bid_delta - (m3_bid_log - m2_bid_log)).abs() <= 1e-9
            && (recorded_ask_delta - (m3_ask_log - m2_ask_log)).abs() <= 1e-9
            && (recorded_imbalance_delta - (m3_imbalance - m2_imbalance)).abs() <= 1e-9,
        "EVIDENCE_DEPTH_DELTA_CONTRACT"
    );
    let m2_bid = expm1_nonnegative(m2_bid_log, "EVIDENCE_DEPTH_M2_BID")?;
    let m2_ask = expm1_nonnegative(m2_ask_log, "EVIDENCE_DEPTH_M2_ASK")?;
    let m3_bid = expm1_nonnegative(m3_bid_log, "EVIDENCE_DEPTH_M3_BID")?;
    let m3_ask = expm1_nonnegative(m3_ask_log, "EVIDENCE_DEPTH_M3_ASK")?;
    Ok(ContinuousDepthFactsV1 {
        common_certified_radius_bps: value(
            "continuous_common_certified_radius_bps",
            "EVIDENCE_DEPTH_RADIUS_MISSING",
        )?,
        bid_notional: m3_bid,
        ask_notional: m3_ask,
        imbalance: m3_imbalance,
        bid_level_count: expm1_count(
            value(
                "m3_log_bid_levels_common_radius",
                "EVIDENCE_DEPTH_BID_LEVELS_MISSING",
            )?,
            "EVIDENCE_DEPTH_BID_LEVELS",
        )?,
        ask_level_count: expm1_count(
            value(
                "m3_log_ask_levels_common_radius",
                "EVIDENCE_DEPTH_ASK_LEVELS_MISSING",
            )?,
            "EVIDENCE_DEPTH_ASK_LEVELS",
        )?,
        bid_notional_change: m3_bid - m2_bid,
        ask_notional_change: m3_ask - m2_ask,
        imbalance_change: recorded_imbalance_delta,
    })
}

fn wall_side(
    process: &ProcessFeatures,
    map: &FeatureMap<'_>,
    side: &str,
    index: usize,
) -> Result<Option<WallSideLifecycleFactsV1>> {
    if !process.side_available[index] {
        return Ok(None);
    }
    ensure!(
        map.get(&format!("{side}_available"), "EVIDENCE_WALL_SIDE_MISSING")? == 1.0,
        "EVIDENCE_WALL_SIDE_AVAILABILITY"
    );
    Ok(Some(WallSideLifecycleFactsV1 {
        sampled_episodes: expm1_count(
            map.get(
                &format!("{side}_log_sampled_episodes"),
                "EVIDENCE_WALL_EPISODES_MISSING",
            )?,
            "EVIDENCE_WALL_EPISODES",
        )?,
        time_coverage_fraction: map.get(
            &format!("{side}_time_coverage_fraction"),
            "EVIDENCE_WALL_COVERAGE_MISSING",
        )?,
        executed_per_peak: map.get(
            &format!("{side}_mean_executed_per_peak"),
            "EVIDENCE_WALL_EXECUTED_MISSING",
        )?,
        cancelled_per_peak: map.get(
            &format!("{side}_mean_cancelled_per_peak"),
            "EVIDENCE_WALL_CANCELLED_MISSING",
        )?,
        refilled_per_peak: map.get(
            &format!("{side}_mean_refilled_per_peak"),
            "EVIDENCE_WALL_REFILLED_MISSING",
        )?,
        remaining_per_peak: map.get(
            &format!("{side}_mean_remaining_per_peak"),
            "EVIDENCE_WALL_REMAINING_MISSING",
        )?,
        mean_distance_bps: map.get(
            &format!("{side}_mean_distance_bps"),
            "EVIDENCE_WALL_DISTANCE_MISSING",
        )?,
        pressure_aligned_response_bps: map.get(
            &format!("{side}_mean_pressure_aligned_response_bps"),
            "EVIDENCE_WALL_RESPONSE_MISSING",
        )?,
        attribution_complete: true,
    }))
}

fn wall_facts(process: &ProcessFeatures) -> Result<WallLifecycleFactsV1> {
    ensure!(
        process.projection_protocol.as_deref() == Some(PROJECTION_PROTOCOL_V2),
        "EVIDENCE_WALL_PROJECTION_PROTOCOL"
    );
    let map = FeatureMap::new(&process.names, &process.values, "EVIDENCE_WALL")?;
    Ok(WallLifecycleFactsV1 {
        completeness: WallEvidenceCompletenessV1::SampledProjection,
        event_history_complete: false,
        bid: wall_side(process, &map, "bid", 0)?,
        ask: wall_side(process, &map, "ask", 1)?,
    })
}

fn regime_facts(map: &FeatureMap<'_>) -> Result<RegimeContextFactsV1> {
    Ok(RegimeContextFactsV1 {
        closed_candle_count: 20,
        return_5m_bps: map.get("regime_5m_return_bps", "EVIDENCE_REGIME_5M_RETURN_MISSING")?,
        return_20m_bps: map.get(
            "regime_20m_return_bps",
            "EVIDENCE_REGIME_20M_RETURN_MISSING",
        )?,
        realized_volatility_20m_bps: map.get(
            "regime_20m_realized_volatility_bps",
            "EVIDENCE_REGIME_20M_VOLATILITY_MISSING",
        )?,
        path_efficiency_20m: map.get(
            "regime_20m_path_efficiency",
            "EVIDENCE_REGIME_20M_EFFICIENCY_MISSING",
        )?,
        direction_change_ratio_20m: map.get(
            "regime_20m_direction_change_ratio",
            "EVIDENCE_REGIME_20M_CHANGES_MISSING",
        )?,
    })
}

pub fn assemble(input: EvidenceAssemblyInputV1<'_>) -> Result<MicrostructureEvidenceV1> {
    ensure!(
        input.depth_features.is_some() != input.depth_rejection.is_some(),
        "EVIDENCE_DEPTH_AVAILABILITY"
    );
    ensure!(
        input.wall_process.is_some() != input.wall_rejection.is_some(),
        "EVIDENCE_WALL_AVAILABILITY"
    );
    ensure!(
        input.candle_features.is_some() != input.regime_rejection.is_some(),
        "EVIDENCE_REGIME_AVAILABILITY"
    );
    let timeline = FeatureMap::new(
        input.timeline_feature_names,
        input.timeline_features,
        "EVIDENCE_TIMELINE",
    )?;
    let trade_facts = trade_facts(&timeline)?;
    let response_facts = response_facts(&trade_facts)?;

    let depth = match input.depth_features {
        Some(values) => {
            let map = FeatureMap::new(input.depth_feature_names, values, "EVIDENCE_DEPTH")?;
            available(&input.depth_source, depth_facts(&map)?)
        }
        None => unavailable(
            &input.depth_source,
            input.depth_rejection.context("EVIDENCE_DEPTH_REASON")?,
        ),
    };
    let wall = match input.wall_process {
        Some(process) => {
            ensure!(
                input.depth_features.is_some()
                    && input.wall_source.lineage_identity == input.depth_source.lineage_identity
                    && input.wall_source.quality_epoch == input.depth_source.quality_epoch
                    && process.source_run_id == input.wall_source.source_identity,
                "EVIDENCE_WALL_LINEAGE"
            );
            available(&input.wall_source, wall_facts(process)?)
        }
        None => unavailable(
            &input.wall_source,
            input.wall_rejection.context("EVIDENCE_WALL_REASON")?,
        ),
    };
    let regime = match input.candle_features {
        Some(values) => {
            let candle = FeatureMap::new(input.candle_feature_names, values, "EVIDENCE_CANDLE")?;
            available(&input.regime_source, regime_facts(&candle)?)
        }
        None => unavailable(
            &input.regime_source,
            input.regime_rejection.context("EVIDENCE_REGIME_REASON")?,
        ),
    };

    let mut snapshot = MicrostructureEvidenceV1 {
        protocol: PROTOCOL.into(),
        identity_sha256: String::new(),
        symbol: input.symbol.into(),
        as_of_ms: input.as_of_ms,
        trade: available(&input.trade_source, trade_facts),
        response: available(&input.trade_source, response_facts),
        depth,
        wall,
        regime,
    };
    snapshot.seal_identity()?;
    snapshot.validate()?;
    Ok(snapshot)
}
