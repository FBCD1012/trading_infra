use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

use anyhow::{Context, ensure};
use serde::{Deserialize, Serialize};
use trading_infra::storage::atomic_file::{Durability, WritePolicy, write_bytes};

use crate::{
    alpha::{
        FrozenM0ProbabilityModelV1, M0ModelKind, M0ProbabilityInput, predict_m0_probability,
        validate_m0_model,
    },
    event_contract::SETTLEMENT_PRICE_PROTOCOL,
    features::ten_minute_m0_probability::{M0Lead5mInput, build_m0_internal_input},
    research::{
        oos_kernel::{sha256_hex, sha256_prefixed},
        poly_two_leg_report::{PolyTwoLegReportRow, load_poly_two_leg_markouts},
        ten_minute_m0_dataset::{M0CoreRowV1, load_verified_m0_dataset},
        ten_minute_m0_probability::{
            M0CandidateAudit, M0ScoredEvent, M0TrainingConfig, M0TrainingRow,
            persist_m0_model_atomic, train_m0_fixed_channel,
        },
        ten_minute_m0_validation::{
            M0MetricSummary, M0ValidationRequirements, evaluate_m0_probability_quality,
        },
    },
};

static LEAD5M_STAGING_SEQUENCE: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Lead5mCohortV1 {
    Training,
    Selection,
    HistoricalHoldout,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Lead5mRejectionReasonV1 {
    NonM0,
    Untimely,
    Unresolved,
    DuplicateEvent,
    UnknownCoreEvent,
    MissingPolyRow,
    ProtocolMismatch,
    TargetMismatch,
    OutcomeMismatch,
    CaptureDelay,
    FutureSource,
    MissingProbability,
    InvalidProbability,
    MissingQuoteAge,
    InvalidQuoteAge,
    StaleQuote,
    MissingSpread,
    InvalidSpread,
    InvalidProbabilityChange,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Lead5mDatasetBuildConfigV1 {
    pub dataset_id: String,
    pub max_capture_delay_ms: i64,
    pub max_quote_age_ms: i64,
}

impl Lead5mDatasetBuildConfigV1 {
    fn validate(&self) -> anyhow::Result<()> {
        ensure!(
            valid_dataset_id(&self.dataset_id),
            "invalid Lead5m dataset id"
        );
        ensure!(
            self.max_capture_delay_ms >= 0 && self.max_capture_delay_ms < 60_000,
            "Lead5m capture delay must be inside one minute"
        );
        ensure!(
            self.max_quote_age_ms >= 0,
            "Lead5m quote age limit must be non-negative"
        );
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Lead5mDatasetRowV1 {
    pub schema_version: String,
    pub event_cluster_id: String,
    pub core_sample_id: String,
    pub core_order_index: usize,
    pub cohort: Lead5mCohortV1,
    pub window_start_ms: i64,
    pub core_sample_time_ms: i64,
    pub quote_sample_time_ms: i64,
    pub target_ms: i64,
    pub actual_up: f64,
    pub raw_structural_up_probability: f64,
    pub active_leg_up_probability: f64,
    pub active_leg_quote_age_ms: i64,
    pub active_leg_spread: f64,
    pub probability_change_10s: Option<f64>,
    pub probability_change_30s: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Lead5mDatasetAuditV1 {
    pub schema_version: String,
    pub dataset_id: String,
    pub core_dataset_id: String,
    pub core_rows: usize,
    pub source_rows: usize,
    pub source_parser_rejected_rows: usize,
    pub admitted_rows: usize,
    pub rejected_events: usize,
    pub rejection_counts: BTreeMap<Lead5mRejectionReasonV1, usize>,
    pub cohort_core_counts: BTreeMap<Lead5mCohortV1, usize>,
    pub cohort_admitted_counts: BTreeMap<Lead5mCohortV1, usize>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Lead5mDatasetManifestV1 {
    pub schema_version: String,
    pub dataset_id: String,
    pub core_dataset_id: String,
    pub core_csv_sha256: String,
    pub core_cutoff_ms: i64,
    pub poly_source_sha256: BTreeMap<String, String>,
    pub poly_source_cutoff_ms: i64,
    pub build_config: Lead5mDatasetBuildConfigV1,
    pub row_count: usize,
    pub first_event_id: Option<String>,
    pub last_event_id: Option<String>,
    pub first_quote_sample_time_ms: Option<i64>,
    pub last_quote_sample_time_ms: Option<i64>,
    pub files_sha256: BTreeMap<String, String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Lead5mDatasetBuildResultV1 {
    pub output_dir: PathBuf,
    pub manifest: Lead5mDatasetManifestV1,
    pub audit: Lead5mDatasetAuditV1,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Lead5mVerifiedDatasetV1 {
    pub rows: Vec<Lead5mDatasetRowV1>,
    pub audit: Lead5mDatasetAuditV1,
    pub manifest: Lead5mDatasetManifestV1,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Lead5mTrainingConfigV1 {
    pub m0: M0TrainingConfig,
    pub min_brier_improvement: f64,
    pub min_log_loss_improvement: f64,
    pub quality: M0ValidationRequirements,
}

impl Default for Lead5mTrainingConfigV1 {
    fn default() -> Self {
        Self {
            m0: M0TrainingConfig::default(),
            min_brier_improvement: 0.0,
            min_log_loss_improvement: 0.0,
            quality: M0ValidationRequirements::default(),
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Lead5mBenchmarkMetricsV1 {
    pub events: usize,
    pub brier: f64,
    pub log_loss: f64,
    pub auc: Option<f64>,
    pub high_confidence_events: usize,
    pub high_confidence_wrong_rate: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Lead5mTrainingAuditV1 {
    pub schema_version: String,
    pub dataset_id: String,
    pub core_dataset_id: String,
    pub core_csv_sha256: String,
    pub protocol_hash: String,
    pub canonical_cohort_counts: BTreeMap<Lead5mCohortV1, usize>,
    pub admitted_cohort_counts: BTreeMap<Lead5mCohortV1, usize>,
    pub paired_selection_events: usize,
    pub paired_historical_holdout_events: usize,
    pub candidate_audits: Vec<M0CandidateAudit>,
    pub selection_benchmarks: BTreeMap<String, Lead5mBenchmarkMetricsV1>,
    pub historical_holdout_benchmarks: BTreeMap<String, Lead5mBenchmarkMetricsV1>,
    pub probability_quality: M0MetricSummary,
    pub blockers: Vec<String>,
    pub selected_model_version: Option<String>,
    pub promoted: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Lead5mTrainingResultV1 {
    pub model: Option<FrozenM0ProbabilityModelV1>,
    pub audit: Lead5mTrainingAuditV1,
}

pub fn build_lead5m_dataset(
    core_dataset_dir: &Path,
    poly_markouts_path: &Path,
    output_parent: &Path,
    config: &Lead5mDatasetBuildConfigV1,
) -> anyhow::Result<Lead5mDatasetBuildResultV1> {
    config.validate()?;
    let core_dataset = load_verified_m0_dataset(core_dataset_dir)?;
    ensure!(
        !core_dataset.core.is_empty(),
        "Lead5m canonical core is empty"
    );
    let core_csv_sha256 = core_dataset
        .manifest
        .files_sha256
        .get("core.csv")
        .cloned()
        .context("canonical M0 manifest has no core.csv hash")?;
    let loaded = load_poly_two_leg_markouts(poly_markouts_path)?;
    let core_windows = core_dataset
        .core
        .iter()
        .map(|row| row.window_start_ms)
        .collect::<BTreeSet<_>>();
    let mut rejection_counts = BTreeMap::new();
    let mut m0_by_event = BTreeMap::<i64, Vec<PolyTwoLegReportRow>>::new();
    for row in loaded.rows {
        if !row.sample_phase.eq_ignore_ascii_case("M0") {
            increment_rejection(&mut rejection_counts, Lead5mRejectionReasonV1::NonM0);
            continue;
        }
        let window_key = row.window_start_ms;
        if !core_windows.contains(&window_key) {
            increment_rejection(
                &mut rejection_counts,
                Lead5mRejectionReasonV1::UnknownCoreEvent,
            );
            continue;
        }
        m0_by_event.entry(window_key).or_default().push(row);
    }

    let mut rows = Vec::new();
    let mut cohort_core_counts = BTreeMap::new();
    let core_len = core_dataset.core.len();
    let training_end = (core_len * 60 / 100).max(1).min(core_len);
    let selection_end = (core_len * 80 / 100).max(training_end).min(core_len);
    for (index, core) in core_dataset.core.iter().enumerate() {
        let cohort = cohort_for_index(index, training_end, selection_end);
        *cohort_core_counts.entry(cohort).or_default() += 1;
        let Some(mut candidates) = m0_by_event.remove(&core.window_start_ms) else {
            increment_rejection(
                &mut rejection_counts,
                Lead5mRejectionReasonV1::MissingPolyRow,
            );
            continue;
        };
        if candidates.len() != 1 {
            increment_rejection(
                &mut rejection_counts,
                Lead5mRejectionReasonV1::DuplicateEvent,
            );
            continue;
        }
        let candidate = candidates.pop().expect("one Lead5m candidate");
        match reconcile_candidate(core, &candidate, core_dataset.manifest.cutoff_ms, config) {
            Ok(()) => rows.push(Lead5mDatasetRowV1 {
                schema_version: "ten_minute_m0_lead5m_row.v1".into(),
                event_cluster_id: core.event_cluster_id.clone(),
                core_sample_id: core.sample_id.clone(),
                core_order_index: index,
                cohort,
                window_start_ms: core.window_start_ms,
                core_sample_time_ms: core.sample_time_ms,
                quote_sample_time_ms: candidate.sample_time_ms,
                target_ms: core.target_ms,
                actual_up: core.actual_up,
                raw_structural_up_probability: core.raw_structural_up_probability,
                active_leg_up_probability: candidate
                    .active_leg_up_probability
                    .expect("validated probability"),
                active_leg_quote_age_ms: candidate
                    .active_leg_quote_age_ms
                    .expect("validated quote age"),
                active_leg_spread: candidate.active_leg_spread.expect("validated spread"),
                probability_change_10s: candidate.probability_change_10s,
                probability_change_30s: candidate.probability_change_30s,
            }),
            Err(reason) => increment_rejection(&mut rejection_counts, reason),
        }
    }
    ensure!(
        m0_by_event.is_empty(),
        "Lead5m reconciliation left unmatched canonical events"
    );
    let cohort_admitted_counts = rows.iter().fold(BTreeMap::new(), |mut counts, row| {
        *counts.entry(row.cohort).or_default() += 1;
        counts
    });
    let rejected_events = rejection_counts.values().sum();
    let audit = Lead5mDatasetAuditV1 {
        schema_version: "ten_minute_m0_lead5m_audit.v1".into(),
        dataset_id: config.dataset_id.clone(),
        core_dataset_id: core_dataset.manifest.dataset_id.clone(),
        core_rows: core_len,
        source_rows: loaded.input_rows,
        source_parser_rejected_rows: loaded.rejected_rows,
        admitted_rows: rows.len(),
        rejected_events,
        rejection_counts,
        cohort_core_counts,
        cohort_admitted_counts,
    };
    let poly_source_sha256 = loaded
        .source_files
        .iter()
        .map(|source| {
            let bytes = fs::read(source)
                .with_context(|| format!("failed to hash Lead5m source {source}"))?;
            Ok((source.clone(), sha256_hex(&bytes)))
        })
        .collect::<anyhow::Result<BTreeMap<_, _>>>()?;
    publish_lead5m_dataset(
        output_parent,
        config,
        &core_dataset.manifest.dataset_id,
        &core_csv_sha256,
        core_dataset.manifest.cutoff_ms,
        poly_source_sha256,
        &rows,
        &audit,
    )
}

pub fn load_verified_lead5m_dataset(path: &Path) -> anyhow::Result<Lead5mVerifiedDatasetV1> {
    let manifest_path = path.join("manifest.json");
    let manifest: Lead5mDatasetManifestV1 = serde_json::from_slice(&fs::read(&manifest_path)?)
        .with_context(|| format!("invalid Lead5m manifest {}", manifest_path.display()))?;
    ensure!(
        manifest.schema_version == "ten_minute_m0_lead5m_manifest.v1",
        "unsupported Lead5m manifest schema"
    );
    ensure!(
        path.file_name().and_then(|value| value.to_str()) == Some(manifest.dataset_id.as_str()),
        "Lead5m dataset directory does not match manifest"
    );
    verify_lead5m_directory(path, &manifest)?;
    let audit: Lead5mDatasetAuditV1 = serde_json::from_slice(&fs::read(path.join("audit.json"))?)?;
    ensure!(
        audit.schema_version == "ten_minute_m0_lead5m_audit.v1"
            && audit.dataset_id == manifest.dataset_id
            && audit.core_dataset_id == manifest.core_dataset_id
            && audit.admitted_rows == manifest.row_count,
        "Lead5m audit identity or counts mismatch"
    );
    let rows = parse_lead5m_csv(&fs::read(path.join("lead5m.csv"))?)?;
    ensure!(
        rows.len() == manifest.row_count,
        "Lead5m row count mismatch"
    );
    ensure!(
        rows.windows(2).all(|pair| {
            pair[0].core_order_index < pair[1].core_order_index
                && pair[0].quote_sample_time_ms <= pair[1].quote_sample_time_ms
        }),
        "Lead5m rows are not in canonical chronological order"
    );
    Ok(Lead5mVerifiedDatasetV1 {
        rows,
        audit,
        manifest,
    })
}

pub fn train_and_publish_lead5m(
    lead5m_dataset_dir: &Path,
    core_dataset_dir: &Path,
    internal_model: &FrozenM0ProbabilityModelV1,
    model_path: &Path,
    audit_path: &Path,
    config: &Lead5mTrainingConfigV1,
) -> anyhow::Result<Lead5mTrainingResultV1> {
    train_and_publish_lead5m_with_optional_internal(
        lead5m_dataset_dir,
        core_dataset_dir,
        Some(internal_model),
        model_path,
        audit_path,
        config,
    )
}

pub fn train_and_publish_lead5m_with_optional_internal(
    lead5m_dataset_dir: &Path,
    core_dataset_dir: &Path,
    internal_model: Option<&FrozenM0ProbabilityModelV1>,
    model_path: &Path,
    audit_path: &Path,
    config: &Lead5mTrainingConfigV1,
) -> anyhow::Result<Lead5mTrainingResultV1> {
    ensure!(
        model_path != audit_path,
        "Lead5m model and audit paths must be different"
    );
    validate_lead5m_training_config(config)?;
    if let Some(internal_model) = internal_model {
        validate_m0_model(internal_model)?;
        ensure!(
            internal_model.model_kind == M0ModelKind::Internal,
            "Lead5m benchmark model must be Internal"
        );
    }

    let dataset = load_verified_lead5m_dataset(lead5m_dataset_dir)?;
    let core = load_verified_m0_dataset(core_dataset_dir)?;
    let core_csv_sha256 = core
        .manifest
        .files_sha256
        .get("core.csv")
        .context("canonical M0 manifest has no core.csv hash")?;
    ensure!(
        dataset.manifest.core_dataset_id == core.manifest.dataset_id
            && dataset.manifest.core_csv_sha256 == *core_csv_sha256,
        "Lead5m dataset does not reference the supplied canonical core"
    );

    let core_by_event = core
        .core
        .iter()
        .map(|row| (row.event_cluster_id.as_str(), row))
        .collect::<BTreeMap<_, _>>();
    let mut rows_by_event = BTreeMap::new();
    let mut internal_by_event = BTreeMap::new();
    let mut training = Vec::new();
    let mut selection = Vec::new();
    let mut holdout = Vec::new();
    for row in &dataset.rows {
        let core_row = core_by_event
            .get(row.event_cluster_id.as_str())
            .with_context(|| format!("missing canonical core event {}", row.event_cluster_id))?;
        ensure!(
            core_row.sample_id == row.core_sample_id
                && core_row.sample_time_ms == row.core_sample_time_ms
                && core_row.target_ms == row.target_ms
                && core_row.actual_up == row.actual_up,
            "Lead5m/core identity mismatch for {}",
            row.event_cluster_id
        );
        let internal = build_m0_internal_input(&core_row.feature_context)?;
        let training_row = M0TrainingRow {
            event_cluster_id: row.event_cluster_id.clone(),
            sample_time_ms: row.core_sample_time_ms,
            target_ms: row.target_ms,
            sample_minute: 0,
            internal: internal.clone(),
            poly: None,
            lead5m: Some(M0Lead5mInput {
                internal: internal.clone(),
                active_leg_up_probability: row.active_leg_up_probability,
                probability_change_10s: row.probability_change_10s,
                probability_change_30s: row.probability_change_30s,
                spread: row.active_leg_spread,
                quote_age_ms: row.active_leg_quote_age_ms,
                max_quote_age_ms: dataset.manifest.build_config.max_quote_age_ms,
            }),
            raw_structural_up_probability: row.raw_structural_up_probability,
            actual_up: row.actual_up,
            flat: false,
        };
        rows_by_event.insert(row.event_cluster_id.as_str(), row);
        internal_by_event.insert(row.event_cluster_id.as_str(), internal.clone());
        match row.cohort {
            Lead5mCohortV1::Training => training.push(training_row),
            Lead5mCohortV1::Selection => selection.push(training_row),
            Lead5mCohortV1::HistoricalHoldout => holdout.push(training_row),
        }
    }

    let protocol_hash = lead5m_training_protocol_hash(&dataset.manifest, config)?;
    let mut coverage_blockers = Vec::new();
    if training.len() < config.m0.min_training_events {
        coverage_blockers.push(format!("training_events<{}", config.m0.min_training_events));
    }
    if selection.len() < config.m0.min_calibration_events {
        coverage_blockers.push(format!(
            "selection_events<{}",
            config.m0.min_calibration_events
        ));
    }
    if holdout.len() < config.m0.min_sealed_oos_events {
        coverage_blockers.push(format!(
            "historical_holdout_events<{}",
            config.m0.min_sealed_oos_events
        ));
    }
    if !coverage_blockers.is_empty() {
        let constant_probability = training_rate(&training);
        let selection_benchmarks = available_baseline_benchmarks(
            &selection,
            internal_model,
            constant_probability,
            &mut coverage_blockers,
        );
        let holdout_benchmarks = available_baseline_benchmarks(
            &holdout,
            internal_model,
            constant_probability,
            &mut coverage_blockers,
        );
        coverage_blockers.sort();
        coverage_blockers.dedup();
        let audit = Lead5mTrainingAuditV1 {
            schema_version: "ten_minute_m0_lead5m_training_audit.v1".into(),
            dataset_id: dataset.manifest.dataset_id.clone(),
            core_dataset_id: core.manifest.dataset_id.clone(),
            core_csv_sha256: core_csv_sha256.clone(),
            protocol_hash,
            canonical_cohort_counts: dataset.audit.cohort_core_counts.clone(),
            admitted_cohort_counts: dataset.audit.cohort_admitted_counts.clone(),
            paired_selection_events: 0,
            paired_historical_holdout_events: 0,
            candidate_audits: Vec::new(),
            selection_benchmarks,
            historical_holdout_benchmarks: holdout_benchmarks,
            probability_quality: M0MetricSummary::default(),
            blockers: coverage_blockers,
            selected_model_version: None,
            promoted: false,
        };
        trading_infra::storage::atomic_json::write_pretty_durable(audit_path, &audit)
            .with_context(|| format!("failed to persist Lead5m audit {}", audit_path.display()))?;
        return Ok(Lead5mTrainingResultV1 { model: None, audit });
    }
    let fixed = train_m0_fixed_channel(
        M0ModelKind::Lead5mChallenger,
        &training,
        &selection,
        &holdout,
        &protocol_hash,
        &config.m0,
        &core.eligible_internal_features,
    )?;
    let mut blockers = Vec::new();
    let mut selection_benchmarks = BTreeMap::new();
    let mut holdout_benchmarks = BTreeMap::new();
    let mut probability_quality = M0MetricSummary::default();
    let mut paired_selection_events = 0;
    let mut paired_historical_holdout_events = 0;

    if fixed.model.is_some() {
        let selection_comparison = paired_benchmarks(
            &fixed.selection,
            &rows_by_event,
            &internal_by_event,
            internal_model,
            training_rate(&training),
            &mut blockers,
        );
        paired_selection_events = selection_comparison.paired_events;
        selection_benchmarks = selection_comparison.benchmarks;
        let paired_scored = selection_comparison.lead_events;
        let (quality, quality_blockers) =
            evaluate_m0_probability_quality(&paired_scored, &config.quality);
        probability_quality = quality;
        blockers.extend(quality_blockers);
        apply_benchmark_gates(&selection_benchmarks, config, &mut blockers);

        let holdout_comparison = paired_benchmarks(
            &fixed.historical_holdout,
            &rows_by_event,
            &internal_by_event,
            internal_model,
            training_rate(&training),
            &mut blockers,
        );
        paired_historical_holdout_events = holdout_comparison.paired_events;
        holdout_benchmarks = holdout_comparison.benchmarks;
    } else {
        blockers.push("no_lead5m_candidate".to_string());
    }
    blockers.sort();
    blockers.dedup();

    let promoted = fixed.model.is_some() && blockers.is_empty();
    let model = promoted.then(|| fixed.model.clone().expect("checked model"));
    let audit = Lead5mTrainingAuditV1 {
        schema_version: "ten_minute_m0_lead5m_training_audit.v1".into(),
        dataset_id: dataset.manifest.dataset_id.clone(),
        core_dataset_id: core.manifest.dataset_id.clone(),
        core_csv_sha256: core_csv_sha256.clone(),
        protocol_hash: protocol_hash.clone(),
        canonical_cohort_counts: dataset.audit.cohort_core_counts.clone(),
        admitted_cohort_counts: dataset.audit.cohort_admitted_counts.clone(),
        paired_selection_events,
        paired_historical_holdout_events,
        candidate_audits: fixed.audits,
        selection_benchmarks,
        historical_holdout_benchmarks: holdout_benchmarks,
        probability_quality,
        blockers,
        selected_model_version: model.as_ref().map(|model| model.model_version.clone()),
        promoted,
    };

    trading_infra::storage::atomic_json::write_pretty_durable(audit_path, &audit)
        .with_context(|| format!("failed to persist Lead5m audit {}", audit_path.display()))?;
    if let Some(model) = &model {
        persist_m0_model_atomic(
            model_path,
            model,
            M0ModelKind::Lead5mChallenger,
            &protocol_hash,
        )?;
    }
    Ok(Lead5mTrainingResultV1 { model, audit })
}

fn available_baseline_benchmarks(
    rows: &[M0TrainingRow],
    internal_model: Option<&FrozenM0ProbabilityModelV1>,
    constant_probability: f64,
    blockers: &mut Vec<String>,
) -> BTreeMap<String, Lead5mBenchmarkMetricsV1> {
    let mut benchmarks = BTreeMap::new();
    let outcomes = |probability: &dyn Fn(&M0TrainingRow) -> f64| {
        rows.iter()
            .map(|row| (probability(row), row.actual_up))
            .collect::<Vec<_>>()
    };
    benchmarks.insert(
        "brier_0_25".to_string(),
        benchmark_metrics(&outcomes(&|_| 0.5)),
    );
    benchmarks.insert(
        "training_rate_constant".to_string(),
        benchmark_metrics(&outcomes(&|_| constant_probability)),
    );
    benchmarks.insert(
        "raw_structural".to_string(),
        benchmark_metrics(&outcomes(&|row| row.raw_structural_up_probability)),
    );
    benchmarks.insert(
        "active_quote".to_string(),
        benchmark_metrics(&outcomes(&|row| {
            row.lead5m
                .as_ref()
                .expect("validated Lead5m row")
                .active_leg_up_probability
        })),
    );
    let Some(internal_model) = internal_model else {
        blockers.push("paired_internal_model_unavailable".to_string());
        return benchmarks;
    };
    let internal = rows
        .iter()
        .map(|row| {
            predict_m0_probability(
                internal_model,
                M0ProbabilityInput::Internal(&row.internal),
                row.sample_time_ms,
            )
            .map(|prediction| (prediction.up_probability, row.actual_up))
        })
        .collect::<anyhow::Result<Vec<_>>>();
    match internal {
        Ok(values) => {
            benchmarks.insert("selected_internal".to_string(), benchmark_metrics(&values));
        }
        Err(_) => blockers.push("paired_internal_model_unavailable".to_string()),
    }
    benchmarks
}

#[derive(Debug)]
struct PairedBenchmarks {
    paired_events: usize,
    benchmarks: BTreeMap<String, Lead5mBenchmarkMetricsV1>,
    lead_events: Vec<M0ScoredEvent>,
}

fn paired_benchmarks(
    lead_events: &[M0ScoredEvent],
    rows_by_event: &BTreeMap<&str, &Lead5mDatasetRowV1>,
    internal_by_event: &BTreeMap<&str, crate::features::ten_minute_m0_probability::M0InternalInput>,
    internal_model: Option<&FrozenM0ProbabilityModelV1>,
    constant_probability: f64,
    blockers: &mut Vec<String>,
) -> PairedBenchmarks {
    let mut paired = Vec::new();
    let mut missing_internal = 0;
    for lead in lead_events {
        let Some(source) = rows_by_event.get(lead.event_cluster_id.as_str()) else {
            missing_internal += 1;
            continue;
        };
        let Some(internal_model) = internal_model else {
            missing_internal += 1;
            continue;
        };
        let internal_input = match internal_by_event
            .get(lead.event_cluster_id.as_str())
            .context("canonical Internal input unavailable")
            .and_then(|input| {
                predict_m0_probability(
                    internal_model,
                    M0ProbabilityInput::Internal(input),
                    input.generated_at_ms,
                )
                .map(|prediction| prediction.up_probability)
            }) {
            Ok(probability) => probability,
            Err(_) => {
                missing_internal += 1;
                continue;
            }
        };
        paired.push((lead.clone(), *source, internal_input));
    }
    if missing_internal > 0 || paired.is_empty() {
        blockers.push("paired_internal_model_unavailable".to_string());
    }
    let mut benchmarks = BTreeMap::new();
    let probabilities = |select: &dyn Fn(&M0ScoredEvent, &Lead5mDatasetRowV1, f64) -> f64| {
        paired
            .iter()
            .map(|(lead, source, internal)| (select(lead, source, *internal), lead.actual_up))
            .collect::<Vec<_>>()
    };
    benchmarks.insert(
        "brier_0_25".to_string(),
        benchmark_metrics(&probabilities(&|_, _, _| 0.5)),
    );
    benchmarks.insert(
        "training_rate_constant".to_string(),
        benchmark_metrics(&probabilities(&|_, _, _| constant_probability)),
    );
    benchmarks.insert(
        "raw_structural".to_string(),
        benchmark_metrics(&probabilities(&|lead, _, _| {
            lead.raw_structural_up_probability
        })),
    );
    benchmarks.insert(
        "active_quote".to_string(),
        benchmark_metrics(&probabilities(&|_, source, _| {
            source.active_leg_up_probability
        })),
    );
    benchmarks.insert(
        "selected_internal".to_string(),
        benchmark_metrics(&probabilities(&|_, _, internal| internal)),
    );
    benchmarks.insert(
        "lead5m".to_string(),
        benchmark_metrics(&probabilities(&|lead, _, _| lead.probability)),
    );
    PairedBenchmarks {
        paired_events: paired.len(),
        benchmarks,
        lead_events: paired.into_iter().map(|(lead, _, _)| lead).collect(),
    }
}

fn benchmark_metrics(values: &[(f64, f64)]) -> Lead5mBenchmarkMetricsV1 {
    if values.is_empty() {
        return Lead5mBenchmarkMetricsV1::default();
    }
    let count = values.len() as f64;
    let high_confidence = values
        .iter()
        .filter(|(probability, _)| *probability >= 0.65 || *probability <= 0.35)
        .collect::<Vec<_>>();
    let high_confidence_wrong_rate = (!high_confidence.is_empty()).then(|| {
        high_confidence
            .iter()
            .filter(|(probability, actual)| (*probability >= 0.5) != (*actual >= 0.5))
            .count() as f64
            / high_confidence.len() as f64
    });
    Lead5mBenchmarkMetricsV1 {
        events: values.len(),
        brier: values
            .iter()
            .map(|(probability, actual)| (probability - actual).powi(2))
            .sum::<f64>()
            / count,
        log_loss: values
            .iter()
            .map(|(probability, actual)| {
                let probability = probability.clamp(1e-9, 1.0 - 1e-9);
                -(actual * probability.ln() + (1.0 - actual) * (1.0 - probability).ln())
            })
            .sum::<f64>()
            / count,
        auc: binary_auc(values),
        high_confidence_events: high_confidence.len(),
        high_confidence_wrong_rate,
    }
}

fn binary_auc(values: &[(f64, f64)]) -> Option<f64> {
    let positives = values
        .iter()
        .filter(|(_, actual)| *actual >= 0.5)
        .collect::<Vec<_>>();
    let negatives = values
        .iter()
        .filter(|(_, actual)| *actual < 0.5)
        .collect::<Vec<_>>();
    if positives.is_empty() || negatives.is_empty() {
        return None;
    }
    let favorable = positives
        .iter()
        .flat_map(|positive| negatives.iter().map(move |negative| (*positive, *negative)))
        .map(
            |(positive, negative)| match positive.0.total_cmp(&negative.0) {
                std::cmp::Ordering::Greater => 1.0,
                std::cmp::Ordering::Equal => 0.5,
                std::cmp::Ordering::Less => 0.0,
            },
        )
        .sum::<f64>();
    Some(favorable / (positives.len() * negatives.len()) as f64)
}

fn apply_benchmark_gates(
    benchmarks: &BTreeMap<String, Lead5mBenchmarkMetricsV1>,
    config: &Lead5mTrainingConfigV1,
    blockers: &mut Vec<String>,
) {
    let Some(lead) = benchmarks
        .get("lead5m")
        .filter(|metrics| metrics.events > 0)
    else {
        blockers.push("lead5m_selection_metrics_unavailable".to_string());
        return;
    };
    for name in [
        "brier_0_25",
        "training_rate_constant",
        "raw_structural",
        "active_quote",
        "selected_internal",
    ] {
        let Some(benchmark) = benchmarks
            .get(name)
            .filter(|metrics| metrics.events == lead.events)
        else {
            blockers.push(format!("paired_{name}_unavailable"));
            continue;
        };
        if lead.brier + config.min_brier_improvement >= benchmark.brier {
            blockers.push(format!("brier_not_better_than_{name}"));
        }
        if lead.log_loss + config.min_log_loss_improvement >= benchmark.log_loss {
            blockers.push(format!("log_loss_not_better_than_{name}"));
        }
    }
}

fn training_rate(rows: &[M0TrainingRow]) -> f64 {
    (rows.iter().map(|row| row.actual_up).sum::<f64>() / rows.len().max(1) as f64)
        .clamp(1e-9, 1.0 - 1e-9)
}

fn validate_lead5m_training_config(config: &Lead5mTrainingConfigV1) -> anyhow::Result<()> {
    ensure!(
        config.min_brier_improvement.is_finite()
            && config.min_brier_improvement >= 0.0
            && config.min_log_loss_improvement.is_finite()
            && config.min_log_loss_improvement >= 0.0,
        "invalid Lead5m benchmark improvement tolerance"
    );
    Ok(())
}

fn lead5m_training_protocol_hash(
    manifest: &Lead5mDatasetManifestV1,
    config: &Lead5mTrainingConfigV1,
) -> anyhow::Result<String> {
    let optimizer = &config.m0.optimizer;
    let identity = serde_json::to_vec(&(
        "ten_minute_m0_lead5m_training.v1",
        &manifest.dataset_id,
        &manifest.core_dataset_id,
        &manifest.core_csv_sha256,
        &manifest.poly_source_sha256,
        (
            config.m0.train_fraction.to_bits(),
            config.m0.calibration_fraction.to_bits(),
            config.m0.min_training_events,
            config.m0.min_calibration_events,
            config.m0.min_sealed_oos_events,
            optimizer.min_training_events,
            optimizer.oof_folds,
            optimizer.min_fold_training_events,
            optimizer.max_iterations,
            optimizer.learning_rate.to_bits(),
            optimizer.l2_penalty.to_bits(),
            optimizer.convergence_tolerance.to_bits(),
        ),
        (
            config.min_brier_improvement.to_bits(),
            config.min_log_loss_improvement.to_bits(),
        ),
        &config.quality,
    ))?;
    Ok(sha256_prefixed(&identity))
}

fn reconcile_candidate(
    core: &M0CoreRowV1,
    candidate: &PolyTwoLegReportRow,
    cutoff_ms: i64,
    config: &Lead5mDatasetBuildConfigV1,
) -> Result<(), Lead5mRejectionReasonV1> {
    if candidate.settlement_price_source != "AggTradeLast"
        || candidate.settlement_price_protocol != SETTLEMENT_PRICE_PROTOCOL
    {
        return Err(Lead5mRejectionReasonV1::ProtocolMismatch);
    }
    if candidate.window_start_ms != core.window_start_ms {
        return Err(Lead5mRejectionReasonV1::TargetMismatch);
    }
    if !candidate.timely {
        return Err(Lead5mRejectionReasonV1::Untimely);
    }
    if !matches!(candidate.outcome.as_str(), "WIN" | "LOSS")
        || (candidate.outcome == "WIN") != candidate.up_win
    {
        return Err(Lead5mRejectionReasonV1::Unresolved);
    }
    if candidate.target_markout_ms != core.target_ms {
        return Err(Lead5mRejectionReasonV1::TargetMismatch);
    }
    if f64::from(candidate.up_win) != core.actual_up {
        return Err(Lead5mRejectionReasonV1::OutcomeMismatch);
    }
    if candidate.sample_time_ms < core.window_start_ms
        || candidate.sample_time_ms
            > core
                .window_start_ms
                .saturating_add(config.max_capture_delay_ms)
        || candidate.sample_time_ms.abs_diff(core.sample_time_ms)
            > config.max_capture_delay_ms as u64
    {
        return Err(Lead5mRejectionReasonV1::CaptureDelay);
    }
    if candidate.sample_time_ms > cutoff_ms || candidate.target_markout_ms > cutoff_ms {
        return Err(Lead5mRejectionReasonV1::FutureSource);
    }
    let probability = candidate
        .active_leg_up_probability
        .ok_or(Lead5mRejectionReasonV1::MissingProbability)?;
    if !probability.is_finite() || !(0.0..=1.0).contains(&probability) {
        return Err(Lead5mRejectionReasonV1::InvalidProbability);
    }
    let quote_age = candidate
        .active_leg_quote_age_ms
        .ok_or(Lead5mRejectionReasonV1::MissingQuoteAge)?;
    if quote_age < 0 {
        return Err(Lead5mRejectionReasonV1::InvalidQuoteAge);
    }
    if quote_age > config.max_quote_age_ms {
        return Err(Lead5mRejectionReasonV1::StaleQuote);
    }
    let spread = candidate
        .active_leg_spread
        .ok_or(Lead5mRejectionReasonV1::MissingSpread)?;
    if !spread.is_finite() || spread < 0.0 {
        return Err(Lead5mRejectionReasonV1::InvalidSpread);
    }
    if candidate
        .probability_change_10s
        .is_some_and(|value| !value.is_finite())
        || candidate
            .probability_change_30s
            .is_some_and(|value| !value.is_finite())
    {
        return Err(Lead5mRejectionReasonV1::InvalidProbabilityChange);
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn publish_lead5m_dataset(
    output_parent: &Path,
    config: &Lead5mDatasetBuildConfigV1,
    core_dataset_id: &str,
    core_csv_sha256: &str,
    core_cutoff_ms: i64,
    poly_source_sha256: BTreeMap<String, String>,
    rows: &[Lead5mDatasetRowV1],
    audit: &Lead5mDatasetAuditV1,
) -> anyhow::Result<Lead5mDatasetBuildResultV1> {
    fs::create_dir_all(output_parent)?;
    let sequence = LEAD5M_STAGING_SEQUENCE.fetch_add(1, Ordering::Relaxed);
    let staging = output_parent.join(format!(
        ".{}.tmp.{}.{}",
        config.dataset_id,
        std::process::id(),
        sequence
    ));
    fs::create_dir(&staging)?;
    let final_dir = output_parent.join(&config.dataset_id);
    let result = (|| -> anyhow::Result<Lead5mDatasetBuildResultV1> {
        let lead_bytes = render_lead5m_csv(rows);
        let audit_bytes = pretty_json_bytes(audit)?;
        write_bytes(
            &staging.join("lead5m.csv"),
            &lead_bytes,
            WritePolicy::RejectExisting,
            Durability::FileSync,
        )?;
        write_bytes(
            &staging.join("audit.json"),
            &audit_bytes,
            WritePolicy::RejectExisting,
            Durability::FileSync,
        )?;
        let files_sha256 = BTreeMap::from([
            ("audit.json".into(), sha256_hex(&audit_bytes)),
            ("lead5m.csv".into(), sha256_hex(&lead_bytes)),
        ]);
        let manifest = Lead5mDatasetManifestV1 {
            schema_version: "ten_minute_m0_lead5m_manifest.v1".into(),
            dataset_id: config.dataset_id.clone(),
            core_dataset_id: core_dataset_id.into(),
            core_csv_sha256: core_csv_sha256.into(),
            core_cutoff_ms,
            poly_source_sha256,
            poly_source_cutoff_ms: core_cutoff_ms,
            build_config: config.clone(),
            row_count: rows.len(),
            first_event_id: rows.first().map(|row| row.event_cluster_id.clone()),
            last_event_id: rows.last().map(|row| row.event_cluster_id.clone()),
            first_quote_sample_time_ms: rows.first().map(|row| row.quote_sample_time_ms),
            last_quote_sample_time_ms: rows.last().map(|row| row.quote_sample_time_ms),
            files_sha256,
        };
        write_bytes(
            &staging.join("manifest.json"),
            &pretty_json_bytes(&manifest)?,
            WritePolicy::RejectExisting,
            Durability::FileSync,
        )?;
        verify_lead5m_directory(&staging, &manifest)?;
        if final_dir.exists() {
            if lead5m_directories_match(&staging, &final_dir)? {
                fs::remove_dir_all(&staging)?;
                return Ok(Lead5mDatasetBuildResultV1 {
                    output_dir: final_dir,
                    manifest,
                    audit: audit.clone(),
                });
            }
            anyhow::bail!(
                "Lead5m dataset {} already exists with different content",
                final_dir.display()
            );
        }
        fs::rename(&staging, &final_dir)?;
        verify_lead5m_directory(&final_dir, &manifest)?;
        Ok(Lead5mDatasetBuildResultV1 {
            output_dir: final_dir,
            manifest,
            audit: audit.clone(),
        })
    })();
    if result.is_err() && staging.exists() {
        let _ = fs::remove_dir_all(&staging);
    }
    result
}

fn render_lead5m_csv(rows: &[Lead5mDatasetRowV1]) -> Vec<u8> {
    let mut output = String::from(
        "schema_version,event_cluster_id,core_sample_id,core_order_index,cohort,window_start_ms,core_sample_time_ms,quote_sample_time_ms,target_ms,actual_up,raw_structural_up_probability,active_leg_up_probability,active_leg_quote_age_ms,active_leg_spread,probability_change_10s,probability_change_30s\n",
    );
    for row in rows {
        let cohort = match row.cohort {
            Lead5mCohortV1::Training => "training",
            Lead5mCohortV1::Selection => "selection",
            Lead5mCohortV1::HistoricalHoldout => "historical_holdout",
        };
        let fields = [
            row.schema_version.clone(),
            row.event_cluster_id.clone(),
            row.core_sample_id.clone(),
            row.core_order_index.to_string(),
            cohort.into(),
            row.window_start_ms.to_string(),
            row.core_sample_time_ms.to_string(),
            row.quote_sample_time_ms.to_string(),
            row.target_ms.to_string(),
            row.actual_up.to_string(),
            row.raw_structural_up_probability.to_string(),
            row.active_leg_up_probability.to_string(),
            row.active_leg_quote_age_ms.to_string(),
            row.active_leg_spread.to_string(),
            row.probability_change_10s
                .map(|value| value.to_string())
                .unwrap_or_default(),
            row.probability_change_30s
                .map(|value| value.to_string())
                .unwrap_or_default(),
        ];
        output.push_str(
            &fields
                .iter()
                .map(|field| trading_infra::storage::csv::escape_field(field))
                .collect::<Vec<_>>()
                .join(","),
        );
        output.push('\n');
    }
    output.into_bytes()
}

fn parse_lead5m_csv(bytes: &[u8]) -> anyhow::Result<Vec<Lead5mDatasetRowV1>> {
    let text = std::str::from_utf8(bytes)?;
    let mut lines = text.lines();
    let header = lines.next().context("Lead5m CSV is empty")?;
    let columns = trading_infra::storage::csv::parse_line(header);
    let indexes = columns
        .iter()
        .enumerate()
        .map(|(index, name)| (name.as_str(), index))
        .collect::<BTreeMap<_, _>>();
    lines
        .filter(|line| !line.trim().is_empty())
        .map(|line| {
            let fields = trading_infra::storage::csv::parse_line(line);
            let get = |name: &str| {
                indexes
                    .get(name)
                    .and_then(|index| fields.get(*index))
                    .map(String::as_str)
            };
            let required = |name: &str| {
                get(name)
                    .filter(|value| !value.is_empty())
                    .with_context(|| format!("missing Lead5m field {name}"))
            };
            let parse = |name: &str| -> anyhow::Result<f64> {
                Ok(required(name)?
                    .parse()
                    .with_context(|| format!("invalid {name}"))?)
            };
            let optional = |name: &str| -> anyhow::Result<Option<f64>> {
                get(name)
                    .filter(|value| !value.is_empty())
                    .map(|value| value.parse().with_context(|| format!("invalid {name}")))
                    .transpose()
            };
            let cohort = match required("cohort")? {
                "training" => Lead5mCohortV1::Training,
                "selection" => Lead5mCohortV1::Selection,
                "historical_holdout" => Lead5mCohortV1::HistoricalHoldout,
                value => anyhow::bail!("invalid Lead5m cohort {value}"),
            };
            Ok(Lead5mDatasetRowV1 {
                schema_version: required("schema_version")?.into(),
                event_cluster_id: required("event_cluster_id")?.into(),
                core_sample_id: required("core_sample_id")?.into(),
                core_order_index: required("core_order_index")?.parse()?,
                cohort,
                window_start_ms: required("window_start_ms")?.parse()?,
                core_sample_time_ms: required("core_sample_time_ms")?.parse()?,
                quote_sample_time_ms: required("quote_sample_time_ms")?.parse()?,
                target_ms: required("target_ms")?.parse()?,
                actual_up: parse("actual_up")?,
                raw_structural_up_probability: parse("raw_structural_up_probability")?,
                active_leg_up_probability: parse("active_leg_up_probability")?,
                active_leg_quote_age_ms: required("active_leg_quote_age_ms")?.parse()?,
                active_leg_spread: parse("active_leg_spread")?,
                probability_change_10s: optional("probability_change_10s")?,
                probability_change_30s: optional("probability_change_30s")?,
            })
        })
        .collect()
}

fn verify_lead5m_directory(path: &Path, manifest: &Lead5mDatasetManifestV1) -> anyhow::Result<()> {
    for (name, expected) in &manifest.files_sha256 {
        ensure!(
            sha256_hex(&fs::read(path.join(name))?) == *expected,
            "Lead5m dataset hash mismatch for {name}"
        );
    }
    ensure!(
        path.join("manifest.json").is_file(),
        "Lead5m manifest is absent"
    );
    Ok(())
}

fn lead5m_directories_match(left: &Path, right: &Path) -> anyhow::Result<bool> {
    for name in ["lead5m.csv", "audit.json", "manifest.json"] {
        if fs::read(left.join(name))? != fs::read(right.join(name))? {
            return Ok(false);
        }
    }
    Ok(true)
}

fn cohort_for_index(index: usize, training_end: usize, selection_end: usize) -> Lead5mCohortV1 {
    if index < training_end {
        Lead5mCohortV1::Training
    } else if index < selection_end {
        Lead5mCohortV1::Selection
    } else {
        Lead5mCohortV1::HistoricalHoldout
    }
}

fn increment_rejection(
    counts: &mut BTreeMap<Lead5mRejectionReasonV1, usize>,
    reason: Lead5mRejectionReasonV1,
) {
    *counts.entry(reason).or_default() += 1;
}

fn pretty_json_bytes<T: Serialize>(value: &T) -> anyhow::Result<Vec<u8>> {
    let mut bytes = serde_json::to_vec_pretty(value)?;
    bytes.push(b'\n');
    Ok(bytes)
}

fn valid_dataset_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || "-_.".contains(character))
        && value != "."
        && value != ".."
}
