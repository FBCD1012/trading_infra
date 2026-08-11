use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

use anyhow::{Context, ensure};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::{
    event_contract::SETTLEMENT_PRICE_PROTOCOL,
    research::{
        poly_two_leg_report::{PolyTwoLegReportRow, load_poly_two_leg_markouts},
        ten_minute_m0_dataset::{M0CoreRowV1, load_verified_m0_dataset},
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
    let core_ids = core_dataset
        .core
        .iter()
        .map(|row| row.event_cluster_id.as_str())
        .collect::<BTreeSet<_>>();
    let mut rejection_counts = BTreeMap::new();
    let mut m0_by_event = BTreeMap::<String, Vec<PolyTwoLegReportRow>>::new();
    for row in loaded.rows {
        if !row.sample_phase.eq_ignore_ascii_case("M0") {
            increment_rejection(&mut rejection_counts, Lead5mRejectionReasonV1::NonM0);
            continue;
        }
        if !core_ids.contains(row.event_cluster_id.as_str()) {
            increment_rejection(
                &mut rejection_counts,
                Lead5mRejectionReasonV1::UnknownCoreEvent,
            );
            continue;
        }
        m0_by_event
            .entry(row.event_cluster_id.clone())
            .or_default()
            .push(row);
    }

    let mut rows = Vec::new();
    let mut cohort_core_counts = BTreeMap::new();
    let core_len = core_dataset.core.len();
    let training_end = (core_len * 60 / 100).max(1).min(core_len);
    let selection_end = (core_len * 80 / 100).max(training_end).min(core_len);
    for (index, core) in core_dataset.core.iter().enumerate() {
        let cohort = cohort_for_index(index, training_end, selection_end);
        *cohort_core_counts.entry(cohort).or_default() += 1;
        let Some(mut candidates) = m0_by_event.remove(&core.event_cluster_id) else {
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
        write_new_synced(&staging.join("lead5m.csv"), &lead_bytes)?;
        write_new_synced(&staging.join("audit.json"), &audit_bytes)?;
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
        write_new_synced(
            &staging.join("manifest.json"),
            &pretty_json_bytes(&manifest)?,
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
                .map(|field| crate::storage::csv::escape_field(field))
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
    let columns = crate::storage::csv::parse_line(header);
    let indexes = columns
        .iter()
        .enumerate()
        .map(|(index, name)| (name.as_str(), index))
        .collect::<BTreeMap<_, _>>();
    lines
        .filter(|line| !line.trim().is_empty())
        .map(|line| {
            let fields = crate::storage::csv::parse_line(line);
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

fn write_new_synced(path: &Path, bytes: &[u8]) -> anyhow::Result<()> {
    let mut file = OpenOptions::new().write(true).create_new(true).open(path)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    Ok(())
}

fn pretty_json_bytes<T: Serialize>(value: &T) -> anyhow::Result<Vec<u8>> {
    let mut bytes = serde_json::to_vec_pretty(value)?;
    bytes.push(b'\n');
    Ok(bytes)
}

fn sha256_hex(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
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
