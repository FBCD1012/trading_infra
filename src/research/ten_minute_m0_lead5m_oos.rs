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
    pub source_parser_rejected_rows: usize,
    pub source_parser_rejection_counts: BTreeMap<PolyTwoLegParseRejectionReasonV1, usize>,
    pub rejection_counts: BTreeMap<Lead5mFutureRejectionReasonV1, usize>,
    pub blockers: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Lead5mFutureUpdateResultV1 {
    pub new_events: usize,
    pub recovered_events: usize,
    pub total_events: usize,
    pub state: Lead5mFutureStateV1,
    pub report: Lead5mFutureReportV1,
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
    let report = Lead5mFutureReportV1 {
        schema_version: "ten_minute_m0_lead5m_future_report.v1".into(),
        identity_sha256: state.identity_sha256.clone(),
        readiness: if durable_events.is_empty() {
            Lead5mFutureReadinessV1::WaitingFutureSamples
        } else {
            Lead5mFutureReadinessV1::Accumulating
        },
        admitted_events: durable_events.len(),
        source_parser_rejected_rows: loaded.rejected_rows,
        source_parser_rejection_counts: loaded.rejection_counts,
        rejection_counts: state.rejection_counts.clone(),
        blockers: if durable_events.is_empty() {
            vec!["waiting_for_strictly_post_freeze_events".into()]
        } else {
            vec![format!(
                "future_events<{}",
                state.identity.requirements.min_future_events
            )]
        },
    };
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
    let supplied_poly_hashes = loaded_poly
        .source_files
        .iter()
        .map(|source| {
            let bytes = fs::read(source)
                .with_context(|| format!("failed to hash reference Poly source {source}"))?;
            Ok((source.clone(), sha256_hex(&bytes)))
        })
        .collect::<anyhow::Result<BTreeMap<_, _>>>()?;
    ensure!(
        supplied_poly_hashes == reference.manifest.poly_source_sha256,
        "reference Poly source hashes do not match the verified Lead5m manifest"
    );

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
        reference_poly_source_sha256: supplied_poly_hashes,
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
    let report = Lead5mFutureReportV1 {
        schema_version: "ten_minute_m0_lead5m_future_report.v1".into(),
        identity_sha256,
        readiness: Lead5mFutureReadinessV1::WaitingFutureSamples,
        admitted_events: 0,
        source_parser_rejected_rows: 0,
        source_parser_rejection_counts: BTreeMap::new(),
        rejection_counts: BTreeMap::new(),
        blockers: vec!["waiting_for_strictly_post_freeze_events".into()],
    };
    crate::storage::atomic_json::write_pretty_durable(
        &output_dir.join(LEAD5M_FUTURE_REPORT_FILE),
        &report,
    )?;
    crate::storage::atomic_json::write_pretty_durable(&state_path, &state)?;
    Ok(state)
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
