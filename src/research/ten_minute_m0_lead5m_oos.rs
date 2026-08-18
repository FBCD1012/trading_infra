use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File, OpenOptions},
    io::{BufRead, BufReader, Write},
    path::Path,
};

use anyhow::{Context, ensure};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::research::oos_kernel::sha256_prefixed;
use crate::{
    event_contract::SETTLEMENT_PRICE_PROTOCOL,
    research::{
        oos_kernel::{AdvisoryUpdateLock, sha256_hex},
        poly_two_leg_report::{
            PolyTwoLegParseRejectionReasonV1, PolyTwoLegReportRow, load_poly_two_leg_markouts,
        },
        ten_minute_fair_value::{GamTrainingConfig, fit_weighted_logistic},
        ten_minute_m0_lead5m::{Lead5mCohortV1, load_verified_lead5m_dataset},
    },
};

mod admission;
mod lifecycle;
mod persistence;
mod report;

pub use admission::*;
pub use lifecycle::*;
pub use persistence::*;
pub use report::*;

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

fn finite_inside(value: f64, minimum: f64, maximum: f64) -> bool {
    value.is_finite() && (minimum..=maximum).contains(&value)
}
