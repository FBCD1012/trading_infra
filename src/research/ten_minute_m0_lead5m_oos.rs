use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File, OpenOptions},
    io::{BufRead, BufReader, Write},
    path::{Path, PathBuf},
};

use anyhow::{Context, ensure};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::{
    event_contract::SETTLEMENT_PRICE_PROTOCOL,
    research::{
        poly_two_leg_report::{
            PolyTwoLegParseRejectionReasonV1, PolyTwoLegReportRow, load_poly_two_leg_markouts,
        },
        ten_minute_fair_value::{GamTrainingConfig, fit_weighted_logistic},
        ten_minute_m0_lead5m::{Lead5mCohortV1, load_verified_lead5m_dataset},
    },
};

pub const LEAD5M_FUTURE_STATE_FILE: &str = "lead5m_future_oos_state_v1.json";
pub const LEAD5M_FUTURE_REPORT_FILE: &str = "lead5m_future_oos_report_v1.json";
pub const LEAD5M_FUTURE_EVENTS_FILE: &str = "lead5m_future_oos_events_v1.csv";
const LEAD5M_FUTURE_LOCK_FILE: &str = "lead5m_future_oos_state_v1.lock";
const LEAD5M_FUTURE_EVENTS_HEADER: &str = "schema_version,canonical_event_id,event_sha256,source_sample_id,source_event_cluster_id,window_start_ms,sample_time_ms,quote_event_time_ms,target_ms,actual_up,active_leg_up_probability,raw_structural_up_probability,frozen_training_rate,active_leg_quote_age_ms,active_leg_spread,remaining_volatility_bps,session,volatility_bucket,settlement_price_protocol,protocol_version,feature_version";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Lead5mFutureRequirementsV1 {
    pub min_future_events: usize,
    pub min_future_span_hours: u64,
    pub min_events_per_session: usize,
    pub min_events_per_volatility_bucket: usize,
    pub min_high_confidence_events: usize,
    pub min_auc: f64,
    pub max_ece: f64,
    pub min_calibration_slope: f64,
    pub max_calibration_slope: f64,
    pub max_abs_calibration_intercept: f64,
    pub max_high_confidence_wrong_rate: f64,
    pub min_slice_events: usize,
    pub max_slice_brier_regression: f64,
    pub bootstrap_iterations: usize,
    pub bootstrap_seed: u64,
}

impl Default for Lead5mFutureRequirementsV1 {
    fn default() -> Self {
        Self {
            min_future_events: 240,
            min_future_span_hours: 48,
            min_events_per_session: 50,
            min_events_per_volatility_bucket: 50,
            min_high_confidence_events: 50,
            min_auc: 0.55,
            max_ece: 0.04,
            min_calibration_slope: 0.80,
            max_calibration_slope: 1.20,
            max_abs_calibration_intercept: 0.15,
            max_high_confidence_wrong_rate: 0.10,
            min_slice_events: 30,
            max_slice_brier_regression: 0.02,
            bootstrap_iterations: 2_000,
            bootstrap_seed: 7_731_005,
        }
    }
}

impl Lead5mFutureRequirementsV1 {
    fn validate(&self) -> anyhow::Result<()> {
        ensure!(
            self.min_future_events > 0,
            "future event gate must be positive"
        );
        ensure!(
            self.min_future_span_hours > 0,
            "future span gate must be positive"
        );
        ensure!(
            self.min_events_per_session > 0,
            "session gate must be positive"
        );
        ensure!(
            self.min_events_per_volatility_bucket > 0,
            "volatility gate must be positive"
        );
        ensure!(
            self.min_high_confidence_events > 0,
            "high-confidence gate must be positive"
        );
        ensure!(
            self.bootstrap_iterations > 0,
            "bootstrap iterations must be positive"
        );
        ensure!(
            finite_inside(self.min_auc, 0.0, 1.0)
                && finite_inside(self.max_ece, 0.0, 1.0)
                && self.min_calibration_slope.is_finite()
                && self.max_calibration_slope.is_finite()
                && self.min_calibration_slope <= self.max_calibration_slope
                && self.max_abs_calibration_intercept.is_finite()
                && self.max_abs_calibration_intercept >= 0.0
                && finite_inside(self.max_high_confidence_wrong_rate, 0.0, 1.0)
                && self.max_slice_brier_regression.is_finite()
                && self.max_slice_brier_regression >= 0.0,
            "invalid future OOS quality gate"
        );
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Lead5mFutureIdentityV1 {
    pub schema_version: String,
    pub validation_protocol_version: String,
    pub reference_dataset_id: String,
    pub reference_manifest_sha256: String,
    pub core_csv_sha256: String,
    pub reference_poly_source_sha256: BTreeMap<String, String>,
    pub reference_poly_source_cutoff_ms: i64,
    pub frozen_at_ms: i64,
    pub horizon_ms: i64,
    pub max_capture_delay_ms: i64,
    pub max_quote_age_ms: i64,
    pub max_spread: f64,
    pub settlement_price_source: String,
    pub settlement_price_protocol: String,
    pub protocol_version: String,
    pub feature_version: String,
    pub fixed_half_probability: f64,
    pub frozen_training_rate: f64,
    pub volatility_low_upper_bps: f64,
    pub volatility_mid_upper_bps: f64,
    pub requirements: Lead5mFutureRequirementsV1,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Lead5mFutureSessionV1 {
    Asia,
    Europe,
    Us,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Lead5mFutureVolatilityBucketV1 {
    Low,
    Mid,
    High,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Lead5mFutureRejectionReasonV1 {
    NonM0,
    SignalNotStrictlyFuture,
    QuoteNotStrictlyFuture,
    TargetNotStrictlyFuture,
    InvalidWindow,
    CaptureDelay,
    Untimely,
    Flat,
    Unresolved,
    MissingActiveQuote,
    InvalidActiveQuote,
    MissingQuoteAge,
    InvalidQuoteAge,
    StaleQuote,
    MissingSpread,
    InvalidSpread,
    WideSpread,
    MissingRawStructuralProbability,
    InvalidRawStructuralProbability,
    MissingVolatility,
    InvalidVolatility,
    SettlementProtocolMismatch,
    ProtocolVersionMismatch,
    FeatureVersionMismatch,
    TargetMismatch,
    Duplicate,
    DuplicateConflict,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Lead5mFutureEventV1 {
    pub schema_version: String,
    pub canonical_event_id: String,
    pub source_sample_id: String,
    pub source_event_cluster_id: String,
    pub window_start_ms: i64,
    pub sample_time_ms: i64,
    pub quote_event_time_ms: i64,
    pub target_ms: i64,
    pub actual_up: f64,
    pub active_leg_up_probability: f64,
    pub raw_structural_up_probability: f64,
    pub frozen_training_rate: f64,
    pub active_leg_quote_age_ms: i64,
    pub active_leg_spread: f64,
    pub remaining_volatility_bps: f64,
    pub session: Lead5mFutureSessionV1,
    pub volatility_bucket: Lead5mFutureVolatilityBucketV1,
    pub settlement_price_protocol: String,
    pub protocol_version: String,
    pub feature_version: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Lead5mFutureReadinessV1 {
    WaitingFutureSamples,
    Accumulating,
    RankingSignalPassed,
    SignalFailed,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Lead5mFutureStateV1 {
    pub schema_version: String,
    pub identity: Lead5mFutureIdentityV1,
    pub identity_sha256: String,
    pub consumed_event_ids: BTreeSet<String>,
    #[serde(default)]
    pub audited_source_row_sha256: BTreeSet<String>,
    pub rejection_counts: BTreeMap<Lead5mFutureRejectionReasonV1, usize>,
    pub generation: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Lead5mFutureReportV1 {
    pub schema_version: String,
    pub identity_sha256: String,
    pub readiness: Lead5mFutureReadinessV1,
    pub admitted_events: usize,
    pub first_target_ms: Option<i64>,
    pub last_target_ms: Option<i64>,
    pub elapsed_hours: f64,
    pub session_counts: BTreeMap<Lead5mFutureSessionV1, usize>,
    pub volatility_counts: BTreeMap<Lead5mFutureVolatilityBucketV1, usize>,
    pub active_quote: Lead5mFutureMetricV1,
    pub fixed_half: Lead5mFutureMetricV1,
    pub frozen_training_rate: Lead5mFutureMetricV1,
    pub raw_structural: Lead5mFutureMetricV1,
    pub calibration: Lead5mFutureCalibrationV1,
    pub slice_metrics: BTreeMap<String, Lead5mFutureMetricV1>,
    pub bootstrap: Lead5mFutureBootstrapV1,
    pub source_parser_rejected_rows: usize,
    pub source_parser_rejection_counts: BTreeMap<PolyTwoLegParseRejectionReasonV1, usize>,
    pub rejection_counts: BTreeMap<Lead5mFutureRejectionReasonV1, usize>,
    pub blockers: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Lead5mFutureMetricV1 {
    pub events: usize,
    pub brier: f64,
    pub log_loss: f64,
    pub auc: Option<f64>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Lead5mFutureCalibrationV1 {
    pub ece: f64,
    pub intercept: Option<f64>,
    pub slope: Option<f64>,
    pub high_confidence_events: usize,
    pub high_confidence_accuracy: Option<f64>,
    pub high_confidence_mean_confidence: Option<f64>,
    pub high_confidence_calibration_gap: Option<f64>,
    pub high_confidence_wrong_rate: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Lead5mFutureIntervalV1 {
    pub lower: f64,
    pub upper: f64,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Lead5mFutureBootstrapV1 {
    pub hour_blocks: usize,
    pub iterations: usize,
    pub auc: Option<Lead5mFutureIntervalV1>,
    pub brier_improvement: BTreeMap<String, Lead5mFutureIntervalV1>,
    pub log_loss_improvement: BTreeMap<String, Lead5mFutureIntervalV1>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Lead5mFutureUpdateResultV1 {
    pub new_events: usize,
    pub recovered_events: usize,
    pub total_events: usize,
    pub state: Lead5mFutureStateV1,
    pub report: Lead5mFutureReportV1,
}

pub fn load_lead5m_future_state(output_dir: &Path) -> anyhow::Result<Lead5mFutureStateV1> {
    let path = output_dir.join(LEAD5M_FUTURE_STATE_FILE);
    let state: Lead5mFutureStateV1 = serde_json::from_slice(
        &fs::read(&path).with_context(|| format!("failed to read {}", path.display()))?,
    )
    .with_context(|| format!("invalid Lead5m future OOS state {}", path.display()))?;
    validate_state_identity(&state)?;
    Ok(state)
}

pub fn load_lead5m_future_report(output_dir: &Path) -> anyhow::Result<Lead5mFutureReportV1> {
    let state = load_lead5m_future_state(output_dir)?;
    let path = output_dir.join(LEAD5M_FUTURE_REPORT_FILE);
    let report: Lead5mFutureReportV1 = serde_json::from_slice(
        &fs::read(&path).with_context(|| format!("failed to read {}", path.display()))?,
    )
    .with_context(|| format!("invalid Lead5m future OOS report {}", path.display()))?;
    ensure!(
        report.schema_version == "ten_minute_m0_lead5m_future_report.v1"
            && report.identity_sha256 == state.identity_sha256,
        "Lead5m future OOS report identity mismatch"
    );
    Ok(report)
}

pub fn build_lead5m_future_report(
    identity: &Lead5mFutureIdentityV1,
    events: &[Lead5mFutureEventV1],
) -> Lead5mFutureReportV1 {
    build_lead5m_future_report_with_audit(identity, events, 0, BTreeMap::new(), BTreeMap::new())
}

fn build_lead5m_future_report_with_audit(
    identity: &Lead5mFutureIdentityV1,
    events: &[Lead5mFutureEventV1],
    source_parser_rejected_rows: usize,
    source_parser_rejection_counts: BTreeMap<PolyTwoLegParseRejectionReasonV1, usize>,
    rejection_counts: BTreeMap<Lead5mFutureRejectionReasonV1, usize>,
) -> Lead5mFutureReportV1 {
    let mut ordered = events.iter().collect::<Vec<_>>();
    ordered.sort_by_key(|event| event.target_ms);
    let first_target_ms = ordered.first().map(|event| event.target_ms);
    let last_target_ms = ordered.last().map(|event| event.target_ms);
    let elapsed_hours = first_target_ms
        .zip(last_target_ms)
        .map(|(first, last)| last.saturating_sub(first) as f64 / 3_600_000.0)
        .unwrap_or(0.0);
    let active_quote = future_metric(&ordered, |event| event.active_leg_up_probability);
    let fixed_half = future_metric(&ordered, |_| identity.fixed_half_probability);
    let frozen_training_rate = future_metric(&ordered, |_| identity.frozen_training_rate);
    let raw_structural = future_metric(&ordered, |event| event.raw_structural_up_probability);
    let calibration = future_calibration(&ordered);
    let mut session_counts = BTreeMap::new();
    let mut volatility_counts = BTreeMap::new();
    let mut slice_events = BTreeMap::<String, Vec<&Lead5mFutureEventV1>>::new();
    for event in &ordered {
        *session_counts.entry(event.session).or_default() += 1;
        *volatility_counts
            .entry(event.volatility_bucket)
            .or_default() += 1;
        slice_events
            .entry(format!("session:{}", session_label(event.session)))
            .or_default()
            .push(event);
        slice_events
            .entry(format!(
                "volatility:{}",
                volatility_label(event.volatility_bucket)
            ))
            .or_default()
            .push(event);
    }
    let slice_metrics = slice_events
        .into_iter()
        .map(|(label, events)| {
            let metrics = future_metric(&events, |event| event.active_leg_up_probability);
            (label, metrics)
        })
        .collect::<BTreeMap<_, _>>();
    let bootstrap = future_block_bootstrap(identity, &ordered);
    let requirements = &identity.requirements;
    let mut blockers = Vec::new();
    if ordered.is_empty() {
        blockers.push("waiting_for_strictly_post_freeze_events".into());
    }
    if ordered.len() < requirements.min_future_events {
        blockers.push(format!("future_events<{}", requirements.min_future_events));
    }
    if elapsed_hours < requirements.min_future_span_hours as f64 {
        blockers.push(format!(
            "future_span_hours<{}",
            requirements.min_future_span_hours
        ));
    }
    for session in [
        Lead5mFutureSessionV1::Asia,
        Lead5mFutureSessionV1::Europe,
        Lead5mFutureSessionV1::Us,
    ] {
        if session_counts.get(&session).copied().unwrap_or(0) < requirements.min_events_per_session
        {
            blockers.push(format!(
                "session:{}_events<{}",
                session_label(session),
                requirements.min_events_per_session
            ));
        }
    }
    for bucket in [
        Lead5mFutureVolatilityBucketV1::Low,
        Lead5mFutureVolatilityBucketV1::Mid,
        Lead5mFutureVolatilityBucketV1::High,
    ] {
        if volatility_counts.get(&bucket).copied().unwrap_or(0)
            < requirements.min_events_per_volatility_bucket
        {
            blockers.push(format!(
                "volatility:{}_events<{}",
                volatility_label(bucket),
                requirements.min_events_per_volatility_bucket
            ));
        }
    }
    if active_quote
        .auc
        .is_none_or(|auc| auc < requirements.min_auc)
    {
        blockers.push(format!("active_quote_auc<{}", requirements.min_auc));
    }
    apply_score_gates(
        "fixed_half",
        &active_quote,
        &fixed_half,
        &bootstrap,
        &mut blockers,
    );
    apply_score_gates(
        "frozen_training_rate",
        &active_quote,
        &frozen_training_rate,
        &bootstrap,
        &mut blockers,
    );
    apply_score_gates(
        "raw_structural",
        &active_quote,
        &raw_structural,
        &bootstrap,
        &mut blockers,
    );
    if bootstrap
        .auc
        .as_ref()
        .is_none_or(|interval| interval.lower <= 0.5)
    {
        blockers.push("active_quote_auc_bootstrap_lower<=0.5".into());
    }
    if calibration.ece > requirements.max_ece {
        blockers.push("active_quote_ece_above_limit".into());
    }
    if calibration.slope.is_none_or(|slope| {
        slope < requirements.min_calibration_slope || slope > requirements.max_calibration_slope
    }) {
        blockers.push("active_quote_calibration_slope_out_of_range".into());
    }
    if calibration
        .intercept
        .is_none_or(|intercept| intercept.abs() > requirements.max_abs_calibration_intercept)
    {
        blockers.push("active_quote_calibration_intercept_out_of_range".into());
    }
    if calibration.high_confidence_events < requirements.min_high_confidence_events {
        blockers.push(format!(
            "high_confidence_events<{}",
            requirements.min_high_confidence_events
        ));
    } else if calibration
        .high_confidence_wrong_rate
        .is_none_or(|wrong_rate| {
            wrong_rate > requirements.max_high_confidence_wrong_rate + f64::EPSILON
        })
    {
        blockers.push("high_confidence_wrong_rate_above_limit".into());
    }
    for (label, metrics) in &slice_metrics {
        if metrics.events >= requirements.min_slice_events
            && metrics.brier > active_quote.brier + requirements.max_slice_brier_regression
        {
            blockers.push(format!("slice_brier_regression:{label}"));
        }
    }
    blockers.sort();
    blockers.dedup();
    let coverage_complete = ordered.len() >= requirements.min_future_events
        && elapsed_hours >= requirements.min_future_span_hours as f64
        && [
            Lead5mFutureSessionV1::Asia,
            Lead5mFutureSessionV1::Europe,
            Lead5mFutureSessionV1::Us,
        ]
        .into_iter()
        .all(|session| {
            session_counts.get(&session).copied().unwrap_or(0)
                >= requirements.min_events_per_session
        })
        && [
            Lead5mFutureVolatilityBucketV1::Low,
            Lead5mFutureVolatilityBucketV1::Mid,
            Lead5mFutureVolatilityBucketV1::High,
        ]
        .into_iter()
        .all(|bucket| {
            volatility_counts.get(&bucket).copied().unwrap_or(0)
                >= requirements.min_events_per_volatility_bucket
        });
    let readiness = if ordered.is_empty() {
        Lead5mFutureReadinessV1::WaitingFutureSamples
    } else if blockers.is_empty() {
        Lead5mFutureReadinessV1::RankingSignalPassed
    } else if coverage_complete {
        Lead5mFutureReadinessV1::SignalFailed
    } else {
        Lead5mFutureReadinessV1::Accumulating
    };
    Lead5mFutureReportV1 {
        schema_version: "ten_minute_m0_lead5m_future_report.v1".into(),
        identity_sha256: format!(
            "sha256:{}",
            sha256_hex(&serde_json::to_vec(identity).unwrap_or_default())
        ),
        readiness,
        admitted_events: ordered.len(),
        first_target_ms,
        last_target_ms,
        elapsed_hours,
        session_counts,
        volatility_counts,
        active_quote,
        fixed_half,
        frozen_training_rate,
        raw_structural,
        calibration,
        slice_metrics,
        bootstrap,
        source_parser_rejected_rows,
        source_parser_rejection_counts,
        rejection_counts,
        blockers,
    }
}

fn apply_score_gates(
    baseline: &str,
    active: &Lead5mFutureMetricV1,
    comparison: &Lead5mFutureMetricV1,
    bootstrap: &Lead5mFutureBootstrapV1,
    blockers: &mut Vec<String>,
) {
    if active.brier >= comparison.brier {
        blockers.push(format!("active_quote_brier_not_better_than_{baseline}"));
    }
    if active.log_loss >= comparison.log_loss {
        blockers.push(format!("active_quote_log_loss_not_better_than_{baseline}"));
    }
    if bootstrap
        .brier_improvement
        .get(baseline)
        .is_none_or(|interval| interval.lower <= 0.0)
    {
        blockers.push(format!(
            "active_quote_brier_bootstrap_not_better_than_{baseline}"
        ));
    }
    if bootstrap
        .log_loss_improvement
        .get(baseline)
        .is_none_or(|interval| interval.lower <= 0.0)
    {
        blockers.push(format!(
            "active_quote_log_loss_bootstrap_not_better_than_{baseline}"
        ));
    }
}

fn future_metric(
    events: &[&Lead5mFutureEventV1],
    probability: impl Fn(&Lead5mFutureEventV1) -> f64,
) -> Lead5mFutureMetricV1 {
    if events.is_empty() {
        return Lead5mFutureMetricV1::default();
    }
    let pairs = events
        .iter()
        .map(|event| (probability(event), event.actual_up))
        .collect::<Vec<_>>();
    let count = pairs.len() as f64;
    Lead5mFutureMetricV1 {
        events: pairs.len(),
        brier: pairs
            .iter()
            .map(|(probability, actual)| (probability - actual).powi(2))
            .sum::<f64>()
            / count,
        log_loss: pairs
            .iter()
            .map(|(probability, actual)| binary_log_loss(*probability, *actual))
            .sum::<f64>()
            / count,
        auc: binary_auc(&pairs),
    }
}

fn future_calibration(events: &[&Lead5mFutureEventV1]) -> Lead5mFutureCalibrationV1 {
    if events.is_empty() {
        return Lead5mFutureCalibrationV1::default();
    }
    let mut bins = vec![(0_usize, 0.0_f64, 0.0_f64); 10];
    for event in events {
        let index = ((event.active_leg_up_probability * 10.0).floor() as usize).min(9);
        bins[index].0 += 1;
        bins[index].1 += event.active_leg_up_probability;
        bins[index].2 += event.actual_up;
    }
    let ece = bins
        .into_iter()
        .filter(|(count, _, _)| *count > 0)
        .map(|(count, probability, actual)| {
            count as f64 / events.len() as f64
                * (probability / count as f64 - actual / count as f64).abs()
        })
        .sum();
    let design = events
        .iter()
        .map(|event| {
            let probability = event.active_leg_up_probability.clamp(1e-6, 1.0 - 1e-6);
            vec![1.0, (probability / (1.0 - probability)).ln()]
        })
        .collect::<Vec<_>>();
    let outcomes = events
        .iter()
        .map(|event| event.actual_up)
        .collect::<Vec<_>>();
    let weights = vec![1.0; events.len()];
    let calibration_config = GamTrainingConfig {
        max_iterations: 200,
        learning_rate: 1.0,
        l2_penalty: 1e-4,
        convergence_tolerance: 1e-7,
        ..Default::default()
    };
    let (intercept, slope) =
        fit_weighted_logistic(&design, &outcomes, &weights, 1e-4, &calibration_config)
            .ok()
            .filter(|coefficients| coefficients.len() == 2)
            .map(|coefficients| (Some(coefficients[0]), Some(coefficients[1])))
            .unwrap_or((None, None));
    let high = events
        .iter()
        .filter(|event| {
            event.active_leg_up_probability >= 0.65 || event.active_leg_up_probability <= 0.35
        })
        .copied()
        .collect::<Vec<_>>();
    let high_confidence_accuracy = (!high.is_empty()).then(|| {
        high.iter()
            .filter(|event| (event.active_leg_up_probability >= 0.5) == (event.actual_up >= 0.5))
            .count() as f64
            / high.len() as f64
    });
    let high_confidence_mean_confidence = (!high.is_empty()).then(|| {
        high.iter()
            .map(|event| {
                event
                    .active_leg_up_probability
                    .max(1.0 - event.active_leg_up_probability)
            })
            .sum::<f64>()
            / high.len() as f64
    });
    Lead5mFutureCalibrationV1 {
        ece,
        intercept,
        slope,
        high_confidence_events: high.len(),
        high_confidence_accuracy,
        high_confidence_mean_confidence,
        high_confidence_calibration_gap: high_confidence_accuracy
            .zip(high_confidence_mean_confidence)
            .map(|(accuracy, confidence)| (accuracy - confidence).abs()),
        high_confidence_wrong_rate: high_confidence_accuracy.map(|accuracy| 1.0 - accuracy),
    }
}

fn future_block_bootstrap(
    identity: &Lead5mFutureIdentityV1,
    events: &[&Lead5mFutureEventV1],
) -> Lead5mFutureBootstrapV1 {
    let mut blocks = BTreeMap::<i64, Vec<&Lead5mFutureEventV1>>::new();
    for event in events {
        blocks
            .entry(event.target_ms.div_euclid(3_600_000))
            .or_default()
            .push(event);
    }
    let blocks = blocks.into_values().collect::<Vec<_>>();
    let iterations = identity.requirements.bootstrap_iterations;
    if blocks.is_empty() || iterations == 0 {
        return Lead5mFutureBootstrapV1 {
            hour_blocks: blocks.len(),
            iterations,
            ..Default::default()
        };
    }
    let mut state = identity.requirements.bootstrap_seed;
    let mut auc_values = Vec::with_capacity(iterations);
    let mut brier_values = BTreeMap::<String, Vec<f64>>::from([
        ("fixed_half".into(), Vec::with_capacity(iterations)),
        (
            "frozen_training_rate".into(),
            Vec::with_capacity(iterations),
        ),
        ("raw_structural".into(), Vec::with_capacity(iterations)),
    ]);
    let mut log_loss_values = brier_values.clone();
    for _ in 0..iterations {
        let mut sample = Vec::new();
        for _ in 0..blocks.len() {
            state = xorshift64(state);
            sample.extend(blocks[state as usize % blocks.len()].iter().copied());
        }
        let active = future_metric(&sample, |event| event.active_leg_up_probability);
        if let Some(auc) = active.auc {
            auc_values.push(auc);
        }
        for (label, baseline) in [
            (
                "fixed_half",
                future_metric(&sample, |_| identity.fixed_half_probability),
            ),
            (
                "frozen_training_rate",
                future_metric(&sample, |_| identity.frozen_training_rate),
            ),
            (
                "raw_structural",
                future_metric(&sample, |event| event.raw_structural_up_probability),
            ),
        ] {
            brier_values
                .get_mut(label)
                .expect("known bootstrap baseline")
                .push(baseline.brier - active.brier);
            log_loss_values
                .get_mut(label)
                .expect("known bootstrap baseline")
                .push(baseline.log_loss - active.log_loss);
        }
    }
    Lead5mFutureBootstrapV1 {
        hour_blocks: blocks.len(),
        iterations,
        auc: confidence_interval(auc_values),
        brier_improvement: brier_values
            .into_iter()
            .filter_map(|(label, values)| confidence_interval(values).map(|ci| (label, ci)))
            .collect(),
        log_loss_improvement: log_loss_values
            .into_iter()
            .filter_map(|(label, values)| confidence_interval(values).map(|ci| (label, ci)))
            .collect(),
    }
}

fn confidence_interval(mut values: Vec<f64>) -> Option<Lead5mFutureIntervalV1> {
    if values.is_empty() {
        return None;
    }
    values.sort_by(f64::total_cmp);
    let last = values.len() - 1;
    let lower = values[last * 25 / 1_000];
    let upper = values[(last * 975).div_ceil(1_000)];
    Some(Lead5mFutureIntervalV1 { lower, upper })
}

fn binary_auc(pairs: &[(f64, f64)]) -> Option<f64> {
    let positives = pairs.iter().filter(|(_, actual)| *actual >= 0.5).count();
    let negatives = pairs.len().saturating_sub(positives);
    if positives == 0 || negatives == 0 {
        return None;
    }
    let mut ordered = pairs.to_vec();
    ordered.sort_by(|left, right| left.0.total_cmp(&right.0));
    let mut rank_sum = 0.0;
    let mut index = 0;
    while index < ordered.len() {
        let mut end = index + 1;
        while end < ordered.len() && ordered[end].0 == ordered[index].0 {
            end += 1;
        }
        let average_rank = (index + 1 + end) as f64 / 2.0;
        rank_sum += ordered[index..end]
            .iter()
            .filter(|(_, actual)| *actual >= 0.5)
            .count() as f64
            * average_rank;
        index = end;
    }
    Some(
        (rank_sum - positives as f64 * (positives + 1) as f64 / 2.0)
            / (positives * negatives) as f64,
    )
}

fn binary_log_loss(probability: f64, actual: f64) -> f64 {
    let probability = probability.clamp(1e-9, 1.0 - 1e-9);
    -(actual * probability.ln() + (1.0 - actual) * (1.0 - probability).ln())
}

fn xorshift64(mut state: u64) -> u64 {
    if state == 0 {
        state = 0x9e37_79b9_7f4a_7c15;
    }
    state ^= state << 13;
    state ^= state >> 7;
    state ^ (state << 17)
}

fn session_label(session: Lead5mFutureSessionV1) -> &'static str {
    match session {
        Lead5mFutureSessionV1::Asia => "asia",
        Lead5mFutureSessionV1::Europe => "europe",
        Lead5mFutureSessionV1::Us => "us",
    }
}

fn volatility_label(bucket: Lead5mFutureVolatilityBucketV1) -> &'static str {
    match bucket {
        Lead5mFutureVolatilityBucketV1::Low => "low",
        Lead5mFutureVolatilityBucketV1::Mid => "mid",
        Lead5mFutureVolatilityBucketV1::High => "high",
    }
}

pub fn update_lead5m_future_oos(
    poly_markouts_path: &Path,
    output_dir: &Path,
) -> anyhow::Result<Lead5mFutureUpdateResultV1> {
    let _lock = FutureOosLock::acquire(&output_dir.join(LEAD5M_FUTURE_LOCK_FILE))?;
    let state_path = output_dir.join(LEAD5M_FUTURE_STATE_FILE);
    let mut state: Lead5mFutureStateV1 =
        serde_json::from_slice(&fs::read(&state_path).with_context(|| {
            format!("failed to read future OOS state {}", state_path.display())
        })?)
        .context("invalid Lead5m future OOS state")?;
    validate_state_identity(&state)?;

    let events_path = output_dir.join(LEAD5M_FUTURE_EVENTS_FILE);
    let mut durable_events = load_future_events(&events_path)?;
    ensure!(
        state
            .consumed_event_ids
            .iter()
            .all(|event_id| durable_events.contains_key(event_id)),
        "Lead5m future OOS state is ahead of the durable event CSV"
    );
    let recovered_events = durable_events
        .keys()
        .filter(|event_id| !state.consumed_event_ids.contains(*event_id))
        .count();

    let loaded = load_poly_two_leg_markouts(poly_markouts_path)?;
    let mut pending_events = BTreeMap::<String, Lead5mFutureEventV1>::new();
    let mut audited_hashes = Vec::new();
    let mut pending_rejections = BTreeMap::<Lead5mFutureRejectionReasonV1, usize>::new();
    for row in &loaded.rows {
        let source_hash = format!("sha256:{}", sha256_hex(&serde_json::to_vec(row)?));
        if state.audited_source_row_sha256.contains(&source_hash) {
            continue;
        }
        match admit_future_row(row, &state.identity) {
            Ok(event) => {
                let canonical_id = event.canonical_event_id.clone();
                if let Some(existing) = durable_events
                    .get(&canonical_id)
                    .or_else(|| pending_events.get(&canonical_id))
                {
                    ensure!(
                        future_event_hash(existing)? == future_event_hash(&event)?,
                        "conflicting duplicate Lead5m future event {canonical_id}"
                    );
                    *pending_rejections
                        .entry(Lead5mFutureRejectionReasonV1::Duplicate)
                        .or_default() += 1;
                } else {
                    pending_events.insert(canonical_id, event);
                }
            }
            Err(reason) => {
                *pending_rejections.entry(reason).or_default() += 1;
            }
        }
        audited_hashes.push(source_hash);
    }

    for event in pending_events.values() {
        append_future_event(&events_path, event)?;
        durable_events.insert(event.canonical_event_id.clone(), event.clone());
    }
    state.consumed_event_ids = durable_events.keys().cloned().collect();
    state.audited_source_row_sha256.extend(audited_hashes);
    for (reason, count) in pending_rejections {
        *state.rejection_counts.entry(reason).or_default() += count;
    }
    state.generation = state.generation.saturating_add(1);
    let report_events = durable_events.values().cloned().collect::<Vec<_>>();
    let report = build_lead5m_future_report_with_audit(
        &state.identity,
        &report_events,
        loaded.rejected_rows,
        loaded.rejection_counts,
        state.rejection_counts.clone(),
    );
    crate::storage::atomic_json::write_pretty_durable(
        &output_dir.join(LEAD5M_FUTURE_REPORT_FILE),
        &report,
    )?;
    crate::storage::atomic_json::write_pretty_durable(&state_path, &state)?;
    Ok(Lead5mFutureUpdateResultV1 {
        new_events: pending_events.len(),
        recovered_events,
        total_events: durable_events.len(),
        state,
        report,
    })
}

pub fn admit_future_row(
    row: &PolyTwoLegReportRow,
    identity: &Lead5mFutureIdentityV1,
) -> Result<Lead5mFutureEventV1, Lead5mFutureRejectionReasonV1> {
    use Lead5mFutureRejectionReasonV1 as Rejection;

    if row.sample_phase != "M0" {
        return Err(Rejection::NonM0);
    }
    if row.target_markout_ms <= identity.frozen_at_ms {
        return Err(Rejection::TargetNotStrictlyFuture);
    }
    if row.sample_time_ms <= identity.frozen_at_ms {
        return Err(Rejection::SignalNotStrictlyFuture);
    }
    if identity.horizon_ms <= 0 || row.window_start_ms.rem_euclid(identity.horizon_ms) != 0 {
        return Err(Rejection::InvalidWindow);
    }
    if row.target_markout_ms != row.window_start_ms.saturating_add(identity.horizon_ms) {
        return Err(Rejection::TargetMismatch);
    }
    if row.sample_time_ms < row.window_start_ms
        || row.sample_time_ms
            > row
                .window_start_ms
                .saturating_add(identity.max_capture_delay_ms)
    {
        return Err(Rejection::CaptureDelay);
    }
    if row.settlement_price_source != identity.settlement_price_source
        || row.settlement_price_protocol != identity.settlement_price_protocol
    {
        return Err(Rejection::SettlementProtocolMismatch);
    }
    if row.protocol_version != identity.protocol_version {
        return Err(Rejection::ProtocolVersionMismatch);
    }
    if row.feature_version != identity.feature_version {
        return Err(Rejection::FeatureVersionMismatch);
    }
    if !row.timely {
        return Err(Rejection::Untimely);
    }
    let actual_up = match row.outcome.as_str() {
        "FLAT" => return Err(Rejection::Flat),
        "WIN" if row.up_win => 1.0,
        "LOSS" if !row.up_win => 0.0,
        _ => return Err(Rejection::Unresolved),
    };
    let active_leg_up_probability = row
        .active_leg_up_probability
        .ok_or(Rejection::MissingActiveQuote)?;
    if !finite_inside(active_leg_up_probability, 0.0, 1.0) {
        return Err(Rejection::InvalidActiveQuote);
    }
    let active_leg_quote_age_ms = row
        .active_leg_quote_age_ms
        .ok_or(Rejection::MissingQuoteAge)?;
    if active_leg_quote_age_ms < 0 {
        return Err(Rejection::InvalidQuoteAge);
    }
    let quote_event_time_ms = row
        .sample_time_ms
        .checked_sub(active_leg_quote_age_ms)
        .ok_or(Rejection::InvalidQuoteAge)?;
    if quote_event_time_ms <= identity.frozen_at_ms {
        return Err(Rejection::QuoteNotStrictlyFuture);
    }
    if active_leg_quote_age_ms > identity.max_quote_age_ms {
        return Err(Rejection::StaleQuote);
    }
    let active_leg_spread = row.active_leg_spread.ok_or(Rejection::MissingSpread)?;
    if !active_leg_spread.is_finite() || active_leg_spread < 0.0 {
        return Err(Rejection::InvalidSpread);
    }
    if active_leg_spread > identity.max_spread {
        return Err(Rejection::WideSpread);
    }
    let raw_structural_up_probability = row
        .binance_raw_up_probability
        .ok_or(Rejection::MissingRawStructuralProbability)?;
    if !finite_inside(raw_structural_up_probability, 0.0, 1.0) {
        return Err(Rejection::InvalidRawStructuralProbability);
    }
    let remaining_volatility_bps = row
        .remaining_volatility_bps
        .ok_or(Rejection::MissingVolatility)?;
    if !remaining_volatility_bps.is_finite() || remaining_volatility_bps < 0.0 {
        return Err(Rejection::InvalidVolatility);
    }
    let session = match row.target_markout_ms.div_euclid(3_600_000).rem_euclid(24) {
        0..=7 => Lead5mFutureSessionV1::Asia,
        8..=15 => Lead5mFutureSessionV1::Europe,
        _ => Lead5mFutureSessionV1::Us,
    };
    let volatility_bucket = if remaining_volatility_bps <= identity.volatility_low_upper_bps {
        Lead5mFutureVolatilityBucketV1::Low
    } else if remaining_volatility_bps <= identity.volatility_mid_upper_bps {
        Lead5mFutureVolatilityBucketV1::Mid
    } else {
        Lead5mFutureVolatilityBucketV1::High
    };

    Ok(Lead5mFutureEventV1 {
        schema_version: "ten_minute_m0_lead5m_future_event.v1".into(),
        canonical_event_id: format!("{}:{}", row.window_start_ms, row.target_markout_ms),
        source_sample_id: row.sample_id.clone(),
        source_event_cluster_id: row.event_cluster_id.clone(),
        window_start_ms: row.window_start_ms,
        sample_time_ms: row.sample_time_ms,
        quote_event_time_ms,
        target_ms: row.target_markout_ms,
        actual_up,
        active_leg_up_probability,
        raw_structural_up_probability,
        frozen_training_rate: identity.frozen_training_rate,
        active_leg_quote_age_ms,
        active_leg_spread,
        remaining_volatility_bps,
        session,
        volatility_bucket,
        settlement_price_protocol: row.settlement_price_protocol.clone(),
        protocol_version: row.protocol_version.clone(),
        feature_version: row.feature_version.clone(),
    })
}

pub fn initialize_lead5m_future_oos(
    reference_dataset_dir: &Path,
    poly_markouts_path: &Path,
    output_dir: &Path,
    frozen_at_ms: i64,
    max_spread: f64,
    requirements: &Lead5mFutureRequirementsV1,
) -> anyhow::Result<Lead5mFutureStateV1> {
    requirements.validate()?;
    ensure!(
        max_spread.is_finite() && (0.0..=1.0).contains(&max_spread),
        "invalid maximum spread"
    );
    let reference = load_verified_lead5m_dataset(reference_dataset_dir)?;
    ensure!(
        frozen_at_ms >= reference.manifest.poly_source_cutoff_ms,
        "freeze clock precedes the reference cutoff"
    );
    let manifest_bytes = fs::read(reference_dataset_dir.join("manifest.json"))
        .context("failed to read reference Lead5m manifest")?;
    let loaded_poly = load_poly_two_leg_markouts(poly_markouts_path)?;
    verify_reference_poly_source_prefixes(
        &reference.manifest.poly_source_sha256,
        &loaded_poly.source_files,
    )?;

    let training_rows = reference
        .rows
        .iter()
        .filter(|row| row.cohort == Lead5mCohortV1::Training)
        .collect::<Vec<_>>();
    ensure!(
        training_rows.len() >= 3,
        "at least three reference training rows are required"
    );
    let mut poly_by_window = BTreeMap::<i64, Vec<&PolyTwoLegReportRow>>::new();
    for row in &loaded_poly.rows {
        if row.sample_phase == "M0" {
            poly_by_window
                .entry(row.window_start_ms)
                .or_default()
                .push(row);
        }
    }
    let mut training_volatility = Vec::with_capacity(training_rows.len());
    let mut protocol_versions = BTreeSet::new();
    let mut feature_versions = BTreeSet::new();
    for training in &training_rows {
        let candidates = poly_by_window
            .get(&training.window_start_ms)
            .context("reference training row has no exact M0 Poly source")?;
        ensure!(
            candidates.len() == 1,
            "reference training row does not have one exact M0 Poly source"
        );
        let source = candidates[0];
        ensure!(
            source.sample_time_ms == training.quote_sample_time_ms
                && source.target_markout_ms == training.target_ms,
            "reference training row and Poly source timestamps disagree"
        );
        let volatility = source
            .remaining_volatility_bps
            .context("reference training volatility is missing")?;
        ensure!(
            volatility.is_finite() && volatility >= 0.0,
            "reference training volatility is invalid"
        );
        ensure!(
            !source.protocol_version.is_empty() && !source.feature_version.is_empty(),
            "reference training protocol lineage is missing"
        );
        training_volatility.push(volatility);
        protocol_versions.insert(source.protocol_version.clone());
        feature_versions.insert(source.feature_version.clone());
    }
    ensure!(
        protocol_versions.len() == 1 && feature_versions.len() == 1,
        "reference training protocol lineage is not unique"
    );
    training_volatility.sort_by(f64::total_cmp);
    let volatility_low_upper_bps = frozen_quantile(&training_volatility, 1, 3);
    let volatility_mid_upper_bps = frozen_quantile(&training_volatility, 2, 3);
    ensure!(
        volatility_low_upper_bps.is_finite()
            && volatility_mid_upper_bps.is_finite()
            && volatility_low_upper_bps < volatility_mid_upper_bps,
        "reference training volatility cannot form strict tertiles"
    );
    let frozen_training_rate =
        training_rows.iter().map(|row| row.actual_up).sum::<f64>() / training_rows.len() as f64;
    ensure!(
        frozen_training_rate.is_finite() && (0.0..=1.0).contains(&frozen_training_rate),
        "reference training rate is invalid"
    );

    let identity = Lead5mFutureIdentityV1 {
        schema_version: "ten_minute_m0_lead5m_future_identity.v1".into(),
        validation_protocol_version: "ten_minute_m0_lead5m_future_oos.v1".into(),
        reference_dataset_id: reference.manifest.dataset_id,
        reference_manifest_sha256: format!("sha256:{}", sha256_hex(&manifest_bytes)),
        core_csv_sha256: reference.manifest.core_csv_sha256,
        reference_poly_source_sha256: reference.manifest.poly_source_sha256,
        reference_poly_source_cutoff_ms: reference.manifest.poly_source_cutoff_ms,
        frozen_at_ms,
        horizon_ms: 600_000,
        max_capture_delay_ms: reference.manifest.build_config.max_capture_delay_ms,
        max_quote_age_ms: reference.manifest.build_config.max_quote_age_ms,
        max_spread,
        settlement_price_source: "AggTradeLast".into(),
        settlement_price_protocol: SETTLEMENT_PRICE_PROTOCOL.into(),
        protocol_version: protocol_versions.into_iter().next().expect("one protocol"),
        feature_version: feature_versions
            .into_iter()
            .next()
            .expect("one feature version"),
        fixed_half_probability: 0.5,
        frozen_training_rate,
        volatility_low_upper_bps,
        volatility_mid_upper_bps,
        requirements: requirements.clone(),
    };
    let identity_sha256 = format!("sha256:{}", sha256_hex(&serde_json::to_vec(&identity)?));
    let state_path = output_dir.join(LEAD5M_FUTURE_STATE_FILE);
    if state_path.exists() {
        let existing: Lead5mFutureStateV1 = serde_json::from_slice(&fs::read(&state_path)?)
            .context("invalid existing Lead5m future OOS state")?;
        ensure!(
            existing.identity == identity && existing.identity_sha256 == identity_sha256,
            "Lead5m future OOS state has a different frozen identity"
        );
        return Ok(existing);
    }

    let state = Lead5mFutureStateV1 {
        schema_version: "ten_minute_m0_lead5m_future_state.v1".into(),
        identity,
        identity_sha256: identity_sha256.clone(),
        consumed_event_ids: BTreeSet::new(),
        audited_source_row_sha256: BTreeSet::new(),
        rejection_counts: BTreeMap::new(),
        generation: 0,
    };
    let report = build_lead5m_future_report(&state.identity, &[]);
    crate::storage::atomic_json::write_pretty_durable(
        &output_dir.join(LEAD5M_FUTURE_REPORT_FILE),
        &report,
    )?;
    crate::storage::atomic_json::write_pretty_durable(&state_path, &state)?;
    Ok(state)
}

fn verify_reference_poly_source_prefixes(
    reference_hashes: &BTreeMap<String, String>,
    loaded_source_files: &[String],
) -> anyhow::Result<()> {
    let loaded_source_files = loaded_source_files.iter().collect::<BTreeSet<_>>();
    for (source, expected_sha256) in reference_hashes {
        ensure!(
            loaded_source_files.contains(source),
            "verified reference Poly source is missing from the supplied stream: {source}"
        );
        let bytes = fs::read(source)
            .with_context(|| format!("failed to verify reference Poly source {source}"))?;
        let mut digest = Sha256::new();
        let mut matched = false;
        for line in bytes.split_inclusive(|byte| *byte == b'\n') {
            digest.update(line);
            if format!("{:x}", digest.clone().finalize()) == *expected_sha256 {
                matched = true;
                break;
            }
        }
        ensure!(
            matched,
            "supplied Poly stream does not preserve the verified reference source as an exact append-only prefix: {source}"
        );
    }
    Ok(())
}

fn validate_state_identity(state: &Lead5mFutureStateV1) -> anyhow::Result<()> {
    ensure!(
        state.schema_version == "ten_minute_m0_lead5m_future_state.v1"
            && state.identity.schema_version == "ten_minute_m0_lead5m_future_identity.v1"
            && state.identity.validation_protocol_version == "ten_minute_m0_lead5m_future_oos.v1",
        "unsupported Lead5m future OOS state identity"
    );
    state.identity.requirements.validate()?;
    ensure!(
        state.identity_sha256
            == format!(
                "sha256:{}",
                sha256_hex(&serde_json::to_vec(&state.identity)?)
            ),
        "Lead5m future OOS identity hash mismatch"
    );
    ensure!(
        state.identity.horizon_ms == 600_000
            && state.identity.settlement_price_source == "AggTradeLast"
            && state.identity.settlement_price_protocol == SETTLEMENT_PRICE_PROTOCOL,
        "Lead5m future OOS settlement identity mismatch"
    );
    Ok(())
}

fn append_future_event(path: &Path, event: &Lead5mFutureEventV1) -> anyhow::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    if path.exists() && path.metadata()?.len() > 0 {
        let mut reader = BufReader::new(File::open(path)?);
        let mut header = String::new();
        reader.read_line(&mut header)?;
        ensure!(
            header.trim_end_matches(['\r', '\n']) == LEAD5M_FUTURE_EVENTS_HEADER,
            "incompatible Lead5m future OOS event CSV header"
        );
    }
    let needs_header = path.metadata().map(|meta| meta.len() == 0).unwrap_or(true);
    let mut file = OpenOptions::new().create(true).append(true).open(path)?;
    if needs_header {
        writeln!(file, "{LEAD5M_FUTURE_EVENTS_HEADER}")?;
    }
    let event_hash = future_event_hash(event)?;
    let fields = future_event_fields(event, &event_hash);
    writeln!(
        file,
        "{}",
        fields
            .iter()
            .map(|field| crate::storage::csv::escape_field(field))
            .collect::<Vec<_>>()
            .join(",")
    )?;
    file.sync_all()?;
    Ok(())
}

fn load_future_events(path: &Path) -> anyhow::Result<BTreeMap<String, Lead5mFutureEventV1>> {
    if !path.exists() {
        return Ok(BTreeMap::new());
    }
    let file = File::open(path)?;
    let mut lines = BufReader::new(file).lines();
    let Some(header) = lines.next().transpose()? else {
        return Ok(BTreeMap::new());
    };
    ensure!(
        header == LEAD5M_FUTURE_EVENTS_HEADER,
        "incompatible Lead5m future OOS event CSV header"
    );
    let mut events = BTreeMap::new();
    for line in lines {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        let fields = crate::storage::csv::parse_line(&line);
        let (event, recorded_hash) = parse_future_event_fields(&fields)?;
        let calculated_hash = future_event_hash(&event)?;
        ensure!(
            recorded_hash == calculated_hash,
            "Lead5m future event hash mismatch for {}",
            event.canonical_event_id
        );
        if let Some(existing) = events.get(&event.canonical_event_id) {
            ensure!(
                future_event_hash(existing)? == calculated_hash,
                "conflicting duplicate Lead5m future event {}",
                event.canonical_event_id
            );
        } else {
            events.insert(event.canonical_event_id.clone(), event);
        }
    }
    Ok(events)
}

fn future_event_fields(event: &Lead5mFutureEventV1, event_hash: &str) -> Vec<String> {
    vec![
        event.schema_version.clone(),
        event.canonical_event_id.clone(),
        event_hash.into(),
        event.source_sample_id.clone(),
        event.source_event_cluster_id.clone(),
        event.window_start_ms.to_string(),
        event.sample_time_ms.to_string(),
        event.quote_event_time_ms.to_string(),
        event.target_ms.to_string(),
        event.actual_up.to_string(),
        event.active_leg_up_probability.to_string(),
        event.raw_structural_up_probability.to_string(),
        event.frozen_training_rate.to_string(),
        event.active_leg_quote_age_ms.to_string(),
        event.active_leg_spread.to_string(),
        event.remaining_volatility_bps.to_string(),
        match event.session {
            Lead5mFutureSessionV1::Asia => "asia",
            Lead5mFutureSessionV1::Europe => "europe",
            Lead5mFutureSessionV1::Us => "us",
        }
        .into(),
        match event.volatility_bucket {
            Lead5mFutureVolatilityBucketV1::Low => "low",
            Lead5mFutureVolatilityBucketV1::Mid => "mid",
            Lead5mFutureVolatilityBucketV1::High => "high",
        }
        .into(),
        event.settlement_price_protocol.clone(),
        event.protocol_version.clone(),
        event.feature_version.clone(),
    ]
}

fn parse_future_event_fields(fields: &[String]) -> anyhow::Result<(Lead5mFutureEventV1, String)> {
    ensure!(fields.len() == 21, "malformed Lead5m future OOS event row");
    let parse_i64 = |index: usize| -> anyhow::Result<i64> {
        fields[index]
            .parse()
            .with_context(|| format!("invalid event integer field {index}"))
    };
    let parse_f64 = |index: usize| -> anyhow::Result<f64> {
        let value = fields[index]
            .parse::<f64>()
            .with_context(|| format!("invalid event float field {index}"))?;
        ensure!(value.is_finite(), "non-finite event float field {index}");
        Ok(value)
    };
    ensure!(
        fields[0] == "ten_minute_m0_lead5m_future_event.v1",
        "unsupported Lead5m future event schema"
    );
    let session = match fields[16].as_str() {
        "asia" => Lead5mFutureSessionV1::Asia,
        "europe" => Lead5mFutureSessionV1::Europe,
        "us" => Lead5mFutureSessionV1::Us,
        _ => anyhow::bail!("invalid Lead5m future session"),
    };
    let volatility_bucket = match fields[17].as_str() {
        "low" => Lead5mFutureVolatilityBucketV1::Low,
        "mid" => Lead5mFutureVolatilityBucketV1::Mid,
        "high" => Lead5mFutureVolatilityBucketV1::High,
        _ => anyhow::bail!("invalid Lead5m future volatility bucket"),
    };
    Ok((
        Lead5mFutureEventV1 {
            schema_version: fields[0].clone(),
            canonical_event_id: fields[1].clone(),
            source_sample_id: fields[3].clone(),
            source_event_cluster_id: fields[4].clone(),
            window_start_ms: parse_i64(5)?,
            sample_time_ms: parse_i64(6)?,
            quote_event_time_ms: parse_i64(7)?,
            target_ms: parse_i64(8)?,
            actual_up: parse_f64(9)?,
            active_leg_up_probability: parse_f64(10)?,
            raw_structural_up_probability: parse_f64(11)?,
            frozen_training_rate: parse_f64(12)?,
            active_leg_quote_age_ms: parse_i64(13)?,
            active_leg_spread: parse_f64(14)?,
            remaining_volatility_bps: parse_f64(15)?,
            session,
            volatility_bucket,
            settlement_price_protocol: fields[18].clone(),
            protocol_version: fields[19].clone(),
            feature_version: fields[20].clone(),
        },
        fields[2].clone(),
    ))
}

fn future_event_hash(event: &Lead5mFutureEventV1) -> anyhow::Result<String> {
    let mut canonical = event.clone();
    canonical.source_sample_id.clear();
    canonical.source_event_cluster_id.clear();
    let bytes = serde_json::to_vec(&canonical)?;
    Ok(format!("sha256:{}", sha256_hex(&bytes)))
}

struct FutureOosLock {
    _file: File,
    _path: PathBuf,
}

impl FutureOosLock {
    fn acquire(path: &Path) -> anyhow::Result<Self> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(path)?;
        lock_file_exclusive(&file).with_context(|| {
            format!(
                "Lead5m future OOS updater is already locked: {}",
                path.display()
            )
        })?;
        Ok(Self {
            _file: file,
            _path: path.to_path_buf(),
        })
    }
}

#[cfg(unix)]
fn lock_file_exclusive(file: &File) -> std::io::Result<()> {
    use std::os::fd::AsRawFd;

    const LOCK_EX: i32 = 2;
    const LOCK_NB: i32 = 4;
    unsafe extern "C" {
        fn flock(fd: i32, operation: i32) -> i32;
    }
    let result = unsafe { flock(file.as_raw_fd(), LOCK_EX | LOCK_NB) };
    if result == 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}

#[cfg(not(unix))]
fn lock_file_exclusive(_file: &File) -> std::io::Result<()> {
    Ok(())
}

fn frozen_quantile(sorted: &[f64], numerator: usize, denominator: usize) -> f64 {
    let index = (sorted.len() - 1) * numerator / denominator;
    sorted[index]
}

fn finite_inside(value: f64, minimum: f64, maximum: f64) -> bool {
    value.is_finite() && (minimum..=maximum).contains(&value)
}

fn sha256_hex(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
