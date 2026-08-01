use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::research::ten_minute_pricing::PricingMarkoutRecord;

use super::calibration::{MarketSession, market_session};

const BIN_SCHEMA_VERSION: &str = "ten-minute-candidate-bins.v2";
pub const CONTEXT_SCHEMA_VERSION: &str = "ten_minute_pricing_context.v1";
pub const BASE_SCHEMA_VERSION: &str = "ten_minute_base.v1";
pub const ORDER_BOOK_SCHEMA_VERSION: &str = "ten_minute_orderbook.v1";
pub const CROSS_MARKET_SCHEMA_VERSION: &str = "ten_minute_cross_market.v1";

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CandidateFeature {
    SampleMinute,
    ZToStrike,
    RemainingVolatilityBps,
    Return60sBps,
    Return180sBps,
    Return300sBps,
    Return600sBps,
    JumpScore,
    SpotPerpLeadBps,
    BasisChangeBps,
    OiChangeBps,
    OiAccelerationBps,
    MicropriceOffsetBps,
    DepthImbalanceL1,
    DepthImbalanceL5,
    DepthImbalanceL10,
    MlofiL5,
    CancelExecuteImbalance,
    VacuumScore,
    FlowImbalance60s,
    FlowImbalance600s,
    FlowDecayScore,
    AbsorptionScore,
    RefillScore,
    LiquidationImpulseUsdt,
    FlowState,
    CvdTrend,
    DepthPressure,
    MarketRawUpProbability,
    MarketCalibratedUpProbability,
    MarketProbabilityChange30s,
    MarketSpread,
}

impl CandidateFeature {
    pub const ALL: [Self; 32] = [
        Self::SampleMinute,
        Self::ZToStrike,
        Self::RemainingVolatilityBps,
        Self::Return60sBps,
        Self::Return180sBps,
        Self::Return300sBps,
        Self::Return600sBps,
        Self::JumpScore,
        Self::SpotPerpLeadBps,
        Self::BasisChangeBps,
        Self::OiChangeBps,
        Self::OiAccelerationBps,
        Self::MicropriceOffsetBps,
        Self::DepthImbalanceL1,
        Self::DepthImbalanceL5,
        Self::DepthImbalanceL10,
        Self::MlofiL5,
        Self::CancelExecuteImbalance,
        Self::VacuumScore,
        Self::FlowImbalance60s,
        Self::FlowImbalance600s,
        Self::FlowDecayScore,
        Self::AbsorptionScore,
        Self::RefillScore,
        Self::LiquidationImpulseUsdt,
        Self::FlowState,
        Self::CvdTrend,
        Self::DepthPressure,
        Self::MarketRawUpProbability,
        Self::MarketCalibratedUpProbability,
        Self::MarketProbabilityChange30s,
        Self::MarketSpread,
    ];

    pub fn is_categorical(self) -> bool {
        matches!(
            self,
            Self::SampleMinute | Self::FlowState | Self::CvdTrend | Self::DepthPressure
        )
    }

    pub fn source(self) -> FeatureSource {
        match self {
            Self::SampleMinute
            | Self::ZToStrike
            | Self::RemainingVolatilityBps
            | Self::Return60sBps
            | Self::Return180sBps
            | Self::Return300sBps
            | Self::Return600sBps
            | Self::JumpScore
            | Self::SpotPerpLeadBps
            | Self::BasisChangeBps
            | Self::OiChangeBps
            | Self::OiAccelerationBps => FeatureSource::Base,
            Self::MicropriceOffsetBps
            | Self::DepthImbalanceL1
            | Self::DepthImbalanceL5
            | Self::DepthImbalanceL10
            | Self::MlofiL5
            | Self::CancelExecuteImbalance
            | Self::VacuumScore
            | Self::FlowImbalance60s
            | Self::FlowImbalance600s
            | Self::FlowDecayScore
            | Self::AbsorptionScore
            | Self::RefillScore
            | Self::LiquidationImpulseUsdt
            | Self::FlowState
            | Self::CvdTrend
            | Self::DepthPressure => FeatureSource::OrderBook,
            Self::MarketRawUpProbability
            | Self::MarketCalibratedUpProbability
            | Self::MarketProbabilityChange30s
            | Self::MarketSpread => FeatureSource::CrossMarket,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::SampleMinute => "sample_minute",
            Self::ZToStrike => "z_to_strike",
            Self::RemainingVolatilityBps => "remaining_volatility_bps",
            Self::Return60sBps => "return_60s_bps",
            Self::Return180sBps => "return_180s_bps",
            Self::Return300sBps => "return_300s_bps",
            Self::Return600sBps => "return_600s_bps",
            Self::JumpScore => "jump_score",
            Self::SpotPerpLeadBps => "spot_perp_lead_bps",
            Self::BasisChangeBps => "basis_change_bps",
            Self::OiChangeBps => "oi_change_bps",
            Self::OiAccelerationBps => "oi_acceleration_bps",
            Self::MicropriceOffsetBps => "microprice_offset_bps",
            Self::DepthImbalanceL1 => "depth_imbalance_l1",
            Self::DepthImbalanceL5 => "depth_imbalance_l5",
            Self::DepthImbalanceL10 => "depth_imbalance_l10",
            Self::MlofiL5 => "mlofi_l5",
            Self::CancelExecuteImbalance => "cancel_execute_imbalance",
            Self::VacuumScore => "vacuum_score",
            Self::FlowImbalance60s => "flow_imbalance_60s",
            Self::FlowImbalance600s => "flow_imbalance_600s",
            Self::FlowDecayScore => "flow_decay_score",
            Self::AbsorptionScore => "absorption_score",
            Self::RefillScore => "refill_score",
            Self::LiquidationImpulseUsdt => "liquidation_impulse_usdt",
            Self::FlowState => "flow_state",
            Self::CvdTrend => "cvd_trend",
            Self::DepthPressure => "depth_pressure",
            Self::MarketRawUpProbability => "market_raw_up_probability",
            Self::MarketCalibratedUpProbability => "market_calibrated_up_probability",
            Self::MarketProbabilityChange30s => "market_probability_change_30s",
            Self::MarketSpread => "market_spread",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FeatureSource {
    Base,
    OrderBook,
    CrossMarket,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum FeatureValue {
    Numeric(f64),
    Category(String),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CandidateObservation {
    pub sample_id: String,
    pub event_cluster_id: String,
    pub sample_time_ms: i64,
    pub target_markout_ms: i64,
    pub up_win: bool,
    pub flat: bool,
    pub values: BTreeMap<CandidateFeature, FeatureValue>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NumericBucket {
    Low,
    Mid,
    High,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NumericTertile {
    pub low_upper: f64,
    pub mid_upper: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FrozenFeatureBins {
    pub schema_version: String,
    pub feature_version: String,
    pub calibrated_through_ms: i64,
    pub calibration_events: usize,
    pub numeric: BTreeMap<CandidateFeature, NumericTertile>,
    pub profile: CalibrationDistributionProfile,
    pub bin_hash: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct NumericDistributionProfile {
    pub bucket_counts: [usize; 3],
    pub missing_count: usize,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct CategoricalDistributionProfile {
    pub level_counts: BTreeMap<String, usize>,
    pub missing_count: usize,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct CalibrationDistributionProfile {
    pub observation_rows: usize,
    pub distinct_events: usize,
    pub first_event_ms: i64,
    pub last_event_ms: i64,
    pub session_events: BTreeMap<MarketSession, usize>,
    pub numeric: BTreeMap<CandidateFeature, NumericDistributionProfile>,
    pub categorical: BTreeMap<CandidateFeature, CategoricalDistributionProfile>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CandidatePredicate {
    pub feature: CandidateFeature,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub numeric_bucket: Option<NumericBucket>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub low_upper: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mid_upper: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub category: Option<String>,
}

impl CandidatePredicate {
    pub fn canonical(&self) -> String {
        if let Some(bucket) = self.numeric_bucket {
            format!(
                "{}:{bucket:?}:{:.12}:{:.12}",
                self.feature.label(),
                self.low_upper.unwrap_or_default(),
                self.mid_upper.unwrap_or_default()
            )
        } else {
            format!(
                "{}:{}",
                self.feature.label(),
                self.category.as_deref().unwrap_or_default()
            )
        }
    }
}

pub fn observation_from_record(record: &PricingMarkoutRecord) -> Option<CandidateObservation> {
    let context = record.context.as_ref()?;
    if context.schema_version != CONTEXT_SCHEMA_VERSION
        || context.base.schema_version != BASE_SCHEMA_VERSION
        || context.order_book.schema_version != ORDER_BOOK_SCHEMA_VERSION
        || context.cross_market.schema_version != CROSS_MARKET_SCHEMA_VERSION
        || !context.base.ready
    {
        return None;
    }
    let mut values = BTreeMap::new();
    let sample_minute = record
        .sample_time_ms
        .saturating_sub(context.base.window_start_ms)
        .div_euclid(60_000)
        .clamp(0, 9);
    values.insert(
        CandidateFeature::SampleMinute,
        FeatureValue::Category(format!("M{sample_minute}")),
    );
    insert_numeric(
        &mut values,
        CandidateFeature::ZToStrike,
        context.base.z_to_strike,
    );
    insert_numeric(
        &mut values,
        CandidateFeature::RemainingVolatilityBps,
        context.base.remaining_volatility_bps,
    );
    insert_numeric(
        &mut values,
        CandidateFeature::Return60sBps,
        context.base.return_60s_bps,
    );
    insert_numeric(
        &mut values,
        CandidateFeature::Return180sBps,
        context.base.return_180s_bps,
    );
    insert_numeric(
        &mut values,
        CandidateFeature::Return300sBps,
        context.base.return_300s_bps,
    );
    insert_numeric(
        &mut values,
        CandidateFeature::Return600sBps,
        context.base.return_600s_bps,
    );
    insert_numeric(
        &mut values,
        CandidateFeature::JumpScore,
        context.base.jump_score,
    );
    insert_numeric(
        &mut values,
        CandidateFeature::SpotPerpLeadBps,
        context.base.spot_perp_lead_bps,
    );
    insert_numeric(
        &mut values,
        CandidateFeature::BasisChangeBps,
        context.base.basis_change_bps,
    );
    insert_numeric(
        &mut values,
        CandidateFeature::OiChangeBps,
        context.base.oi_change_bps,
    );
    insert_numeric(
        &mut values,
        CandidateFeature::OiAccelerationBps,
        context.base.oi_acceleration_bps,
    );

    if context.order_book.ready {
        let book = &context.order_book;
        insert_numeric(
            &mut values,
            CandidateFeature::MicropriceOffsetBps,
            book.microprice_offset_bps,
        );
        insert_numeric(
            &mut values,
            CandidateFeature::DepthImbalanceL1,
            book.depth_imbalance_l1,
        );
        insert_numeric(
            &mut values,
            CandidateFeature::DepthImbalanceL5,
            book.depth_imbalance_l5,
        );
        insert_numeric(
            &mut values,
            CandidateFeature::DepthImbalanceL10,
            book.depth_imbalance_l10,
        );
        insert_numeric(&mut values, CandidateFeature::MlofiL5, book.mlofi_l5);
        insert_numeric(
            &mut values,
            CandidateFeature::CancelExecuteImbalance,
            book.cancel_execute_imbalance,
        );
        insert_numeric(
            &mut values,
            CandidateFeature::VacuumScore,
            book.vacuum_score,
        );
        insert_numeric(
            &mut values,
            CandidateFeature::FlowImbalance60s,
            book.flow_imbalance_60s,
        );
        insert_numeric(
            &mut values,
            CandidateFeature::FlowImbalance600s,
            book.flow_imbalance_600s,
        );
        insert_numeric(
            &mut values,
            CandidateFeature::FlowDecayScore,
            book.flow_decay_score,
        );
        insert_numeric(
            &mut values,
            CandidateFeature::AbsorptionScore,
            book.absorption_score,
        );
        insert_numeric(
            &mut values,
            CandidateFeature::RefillScore,
            book.refill_score,
        );
        insert_numeric(
            &mut values,
            CandidateFeature::LiquidationImpulseUsdt,
            book.liquidation_impulse_usdt,
        );
        insert_category(
            &mut values,
            CandidateFeature::FlowState,
            book.flow_state.as_ref(),
        );
        insert_category(
            &mut values,
            CandidateFeature::CvdTrend,
            book.cvd_trend.as_ref(),
        );
        insert_category(
            &mut values,
            CandidateFeature::DepthPressure,
            book.depth_pressure.as_ref(),
        );
    }

    if context.cross_market.ready {
        let cross = &context.cross_market;
        insert_numeric(
            &mut values,
            CandidateFeature::MarketRawUpProbability,
            cross.market_up_probability,
        );
        insert_numeric(
            &mut values,
            CandidateFeature::MarketCalibratedUpProbability,
            cross.calibrated_up_probability,
        );
        insert_numeric(
            &mut values,
            CandidateFeature::MarketProbabilityChange30s,
            cross.probability_change_30s,
        );
        insert_numeric(&mut values, CandidateFeature::MarketSpread, cross.spread);
    }

    Some(CandidateObservation {
        sample_id: record.sample_id.clone(),
        event_cluster_id: record.event_cluster_id.clone(),
        sample_time_ms: record.sample_time_ms,
        target_markout_ms: record.target_markout_ms,
        up_win: record.up_win,
        flat: record.flat,
        values,
    })
}

pub fn calibrate_feature_bins(
    records: &[PricingMarkoutRecord],
    min_events: usize,
    feature_version: &str,
) -> Option<FrozenFeatureBins> {
    let observations = records
        .iter()
        .filter_map(observation_from_record)
        .collect::<Vec<_>>();
    calibrate_observation_bins(&observations, min_events, feature_version)
}

pub fn calibrate_observation_bins(
    observations: &[CandidateObservation],
    min_events: usize,
    feature_version: &str,
) -> Option<FrozenFeatureBins> {
    let event_ids = observations
        .iter()
        .map(|observation| observation.event_cluster_id.as_str())
        .collect::<BTreeSet<_>>();
    if event_ids.len() < min_events {
        return None;
    }

    let mut values = BTreeMap::<CandidateFeature, Vec<f64>>::new();
    for observation in observations {
        for (feature, value) in &observation.values {
            if let FeatureValue::Numeric(value) = value {
                values.entry(*feature).or_default().push(*value);
            }
        }
    }
    let mut numeric = BTreeMap::new();
    for (feature, mut values) in values {
        values.retain(|value| value.is_finite());
        values.sort_by(f64::total_cmp);
        if values.len() < 3 {
            continue;
        }
        let low_upper = values[(values.len() - 1) / 3];
        let mid_upper = values[((values.len() - 1) * 2) / 3];
        if low_upper < mid_upper {
            numeric.insert(
                feature,
                NumericTertile {
                    low_upper,
                    mid_upper,
                },
            );
        }
    }
    let calibrated_through_ms = observations
        .iter()
        .map(|observation| observation.target_markout_ms)
        .max()
        .unwrap_or_default();
    let profile = build_distribution_profile(observations, &numeric);
    let bin_hash = bin_hash(feature_version, calibrated_through_ms, &numeric, &profile);
    Some(FrozenFeatureBins {
        schema_version: BIN_SCHEMA_VERSION.to_string(),
        feature_version: feature_version.to_string(),
        calibrated_through_ms,
        calibration_events: event_ids.len(),
        numeric,
        profile,
        bin_hash,
    })
}

pub fn build_distribution_profile(
    observations: &[CandidateObservation],
    numeric_bins: &BTreeMap<CandidateFeature, NumericTertile>,
) -> CalibrationDistributionProfile {
    let event_times = observations
        .iter()
        .map(|observation| {
            (
                observation.event_cluster_id.as_str(),
                observation.target_markout_ms,
            )
        })
        .collect::<BTreeMap<_, _>>();
    let mut session_events = MarketSession::ALL
        .into_iter()
        .map(|session| (session, 0))
        .collect::<BTreeMap<_, _>>();
    for timestamp_ms in event_times.values() {
        *session_events
            .entry(market_session(*timestamp_ms))
            .or_default() += 1;
    }
    let mut profile = CalibrationDistributionProfile {
        observation_rows: observations.len(),
        distinct_events: event_times.len(),
        first_event_ms: event_times.values().min().copied().unwrap_or_default(),
        last_event_ms: event_times.values().max().copied().unwrap_or_default(),
        session_events,
        ..Default::default()
    };

    for feature in CandidateFeature::ALL {
        if feature.is_categorical() {
            let mut distribution = CategoricalDistributionProfile::default();
            for observation in observations {
                match observation.values.get(&feature) {
                    Some(FeatureValue::Category(value)) => {
                        *distribution.level_counts.entry(value.clone()).or_default() += 1;
                    }
                    _ => distribution.missing_count += 1,
                }
            }
            profile.categorical.insert(feature, distribution);
        } else {
            let mut distribution = NumericDistributionProfile::default();
            let boundaries = numeric_bins.get(&feature);
            for observation in observations {
                match observation.values.get(&feature) {
                    Some(FeatureValue::Numeric(value)) if value.is_finite() => {
                        if let Some(boundaries) = boundaries {
                            let bucket = if *value <= boundaries.low_upper {
                                0
                            } else if *value <= boundaries.mid_upper {
                                1
                            } else {
                                2
                            };
                            distribution.bucket_counts[bucket] += 1;
                        } else {
                            distribution.missing_count += 1;
                        }
                    }
                    _ => distribution.missing_count += 1,
                }
            }
            profile.numeric.insert(feature, distribution);
        }
    }
    profile
}

pub fn predicates_for_observation(
    observation: &CandidateObservation,
    bins: &FrozenFeatureBins,
) -> Vec<CandidatePredicate> {
    let mut predicates = Vec::new();
    for (feature, value) in &observation.values {
        match value {
            FeatureValue::Numeric(value) => {
                let Some(boundary) = bins.numeric.get(feature) else {
                    continue;
                };
                let numeric_bucket = if *value <= boundary.low_upper {
                    NumericBucket::Low
                } else if *value <= boundary.mid_upper {
                    NumericBucket::Mid
                } else {
                    NumericBucket::High
                };
                predicates.push(CandidatePredicate {
                    feature: *feature,
                    numeric_bucket: Some(numeric_bucket),
                    low_upper: Some(boundary.low_upper),
                    mid_upper: Some(boundary.mid_upper),
                    category: None,
                });
            }
            FeatureValue::Category(category) => predicates.push(CandidatePredicate {
                feature: *feature,
                numeric_bucket: None,
                low_upper: None,
                mid_upper: None,
                category: Some(category.clone()),
            }),
        }
    }
    predicates.sort_by_key(CandidatePredicate::canonical);
    predicates
}

fn insert_numeric(
    values: &mut BTreeMap<CandidateFeature, FeatureValue>,
    feature: CandidateFeature,
    value: Option<f64>,
) {
    if let Some(value) = value.filter(|value| value.is_finite()) {
        values.insert(feature, FeatureValue::Numeric(value));
    }
}

fn insert_category<T: Serialize>(
    values: &mut BTreeMap<CandidateFeature, FeatureValue>,
    feature: CandidateFeature,
    value: Option<&T>,
) {
    let category = value
        .and_then(|value| serde_json::to_value(value).ok())
        .and_then(|value| value.as_str().map(str::to_string));
    if let Some(category) = category {
        values.insert(feature, FeatureValue::Category(category));
    }
}

fn bin_hash(
    feature_version: &str,
    calibrated_through_ms: i64,
    numeric: &BTreeMap<CandidateFeature, NumericTertile>,
    profile: &CalibrationDistributionProfile,
) -> String {
    let mut canonical = format!("{BIN_SCHEMA_VERSION}|{feature_version}|{calibrated_through_ms}");
    for (feature, boundary) in numeric {
        canonical.push_str(&format!(
            "|{}:{:.12}:{:.12}",
            feature.label(),
            boundary.low_upper,
            boundary.mid_upper
        ));
    }
    canonical.push_str(&format!(
        "|rows:{}|events:{}|first:{}|last:{}",
        profile.observation_rows,
        profile.distinct_events,
        profile.first_event_ms,
        profile.last_event_ms
    ));
    stable_hash(&canonical)
}

pub(crate) fn stable_hash(value: &str) -> String {
    let mut hash = 0xcbf2_9ce4_8422_2325_u64;
    for byte in value.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{hash:016x}")
}

#[cfg(test)]
mod tests {
    use crate::{
        alpha::ten_minute_pricing::{
            TenMinuteCrossMarketFeaturesV1, TenMinuteOrderBookFeaturesV1, TenMinutePricingContextV1,
        },
        research::{
            ten_minute_candidates::features::{
                CandidateFeature, FeatureValue, NumericBucket, calibrate_feature_bins,
                observation_from_record, predicates_for_observation,
            },
            ten_minute_pricing::PricingMarkoutRecord,
        },
        types::TenMinuteBaseFeaturesV1,
    };

    fn record(event: usize, z: f64) -> PricingMarkoutRecord {
        let start_ms = event as i64 * 600_000;
        PricingMarkoutRecord {
            sample_id: format!("sample-{event}"),
            feature_version: None,
            protocol_hash: None,
            settlement_price_source: None,
            event_cluster_id: format!("event-{event}"),
            sample_time_ms: start_ms,
            target_markout_ms: start_ms + 600_000,
            up_probability: 0.5,
            raw_structural_up_probability: Some(0.5),
            fair_up_probability: None,
            up_win: event % 2 == 0,
            flat: false,
            up_result_r: if event % 2 == 0 { 0.8 } else { -1.0 },
            calibrated: false,
            shadow_actionable: false,
            context: Some(TenMinutePricingContextV1 {
                schema_version: "ten_minute_pricing_context.v1".to_string(),
                generated_at_ms: start_ms,
                base: TenMinuteBaseFeaturesV1 {
                    ready: true,
                    window_start_ms: start_ms,
                    target_settlement_ms: start_ms + 600_000,
                    remaining_secs: 600,
                    z_to_strike: Some(z),
                    remaining_volatility_bps: Some(10.0 + z),
                    ..Default::default()
                },
                order_book: TenMinuteOrderBookFeaturesV1::default(),
                cross_market: TenMinuteCrossMarketFeaturesV1::default(),
            }),
        }
    }

    #[test]
    fn calibration_requires_distinct_events_and_freezes_deterministic_tertiles() {
        let rows = (1..=6)
            .map(|event| record(event, event as f64))
            .collect::<Vec<_>>();

        assert!(calibrate_feature_bins(&rows[..2], 3, "tmp-candidate-v1").is_none());
        let bins = calibrate_feature_bins(&rows, 6, "tmp-candidate-v1").expect("bins");
        let z = bins
            .numeric
            .get(&CandidateFeature::ZToStrike)
            .expect("z bins");

        assert_eq!(z.low_upper, 2.0);
        assert_eq!(z.mid_upper, 4.0);
        assert_eq!(bins.calibration_events, 6);
        assert_eq!(bins.profile.observation_rows, 6);
        assert_eq!(bins.profile.distinct_events, 6);
        assert_eq!(
            bins.profile
                .numeric
                .get(&CandidateFeature::ZToStrike)
                .expect("z distribution")
                .bucket_counts,
            [2, 2, 2]
        );
        assert_eq!(
            bins.profile
                .numeric
                .get(&CandidateFeature::MicropriceOffsetBps)
                .expect("missing order-book distribution")
                .missing_count,
            6
        );

        let mut reversed = rows.clone();
        reversed.reverse();
        let reversed_bins = calibrate_feature_bins(&reversed, 6, "tmp-candidate-v1").expect("bins");
        assert_eq!(bins.bin_hash, reversed_bins.bin_hash);
    }

    #[test]
    fn unavailable_order_book_features_are_missing_not_zero() {
        let row = record(1, 0.5);
        let observation = observation_from_record(&row).expect("observation");

        assert_eq!(
            observation.values.get(&CandidateFeature::ZToStrike),
            Some(&FeatureValue::Numeric(0.5))
        );
        assert!(
            !observation
                .values
                .contains_key(&CandidateFeature::MicropriceOffsetBps)
        );
        assert!(
            !observation
                .values
                .contains_key(&CandidateFeature::FlowState)
        );
    }

    #[test]
    fn predicates_use_frozen_bounds_and_keep_categorical_sample_phase() {
        let rows = (1..=6)
            .map(|event| record(event, event as f64))
            .collect::<Vec<_>>();
        let bins = calibrate_feature_bins(&rows, 6, "tmp-candidate-v1").expect("bins");
        let observation = observation_from_record(&record(9, 3.0)).expect("observation");
        let predicates = predicates_for_observation(&observation, &bins);

        assert!(predicates.iter().any(|predicate| {
            predicate.feature == CandidateFeature::ZToStrike
                && predicate.numeric_bucket == Some(NumericBucket::Mid)
                && predicate.low_upper == Some(2.0)
                && predicate.mid_upper == Some(4.0)
        }));
        assert!(predicates.iter().any(|predicate| {
            predicate.feature == CandidateFeature::SampleMinute
                && predicate.category.as_deref() == Some("M0")
        }));
    }
}
