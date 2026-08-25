use std::{
    collections::BTreeMap,
    fs,
    io::{BufRead, BufReader},
    path::Path,
};

use anyhow::{Context, ensure};
use chrono::Utc;
use serde::{Deserialize, Serialize};

use crate::oos_kernel::sha256_hex;
use crate::ten_minute_m2::dataset::{csv_field, csv_indexes, parse_bool, split_csv_line};
use crate::ten_minute_m2::training::{fit_candidate_model, predict_rows, select_l2};
use crate::ten_minute_m2::{
    FrozenM2ProbabilityModel, M2Candidate, M2DatasetRow, M2Phase, M2ProbabilityMetrics,
    M2TrainingConfig, ReconstructedPretrainingInput, load_m2_model, m2_probability_metrics,
    predict_m2_probability,
};

use super::validation::score_probability_rows;
use super::{
    PROBABILITY_REBUILD_REPORT_SCHEMA_VERSION, ProbabilityRebuildGateEvidence,
    ProbabilityRebuildGateThresholds, ProbabilityRebuildRunReportV1,
    ProbabilityRebuildValidationConfig, ProbabilityRebuildValidationOutput,
    RebuiltProbabilityArtifactV1, evaluate_probability_rebuild_gates,
    validate_rebuilt_phase_probability,
};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProbabilityRebuildRunOutput {
    pub report: ProbabilityRebuildRunReportV1,
    pub artifacts: BTreeMap<String, RebuiltProbabilityArtifactV1>,
    pub validations: BTreeMap<String, ProbabilityRebuildValidationOutput>,
}

pub fn run_probability_rebuild(
    input: &ReconstructedPretrainingInput,
    current_models_dir: &Path,
    transfer_ledger: &Path,
    validation_config: &ProbabilityRebuildValidationConfig,
    thresholds: &ProbabilityRebuildGateThresholds,
) -> anyhow::Result<ProbabilityRebuildRunOutput> {
    let current_models = load_current_models(current_models_dir)?;
    let transfer_rows = load_transfer_rows(transfer_ledger)?;
    let protocol_hash = format!(
        "reconstructed:{}:{}:probability-rebuild-v1",
        input.protocol_version, input.source_sha256
    );
    let mut artifacts = BTreeMap::new();
    let mut validations = BTreeMap::new();
    let mut decisions = BTreeMap::new();
    for phase in [M2Phase::M2, M2Phase::M3] {
        let phase_name = phase_name(phase).to_string();
        let validation = validate_rebuilt_phase_probability(
            &input.rows,
            phase,
            &protocol_hash,
            validation_config,
        )?;
        let holdout = phase_rows_from(&input.rows, phase, validation.report.holdout_from_ms);
        let development = input
            .rows
            .iter()
            .filter(|row| {
                row.phase == phase
                    && row.target_settlement_ms <= validation.report.development_through_ms
            })
            .cloned()
            .collect::<Vec<_>>();
        let baseline_candidate = match phase {
            M2Phase::M2 => M2Candidate::M2ZOnly,
            M2Phase::M3 => M2Candidate::M3DistanceShadow,
        };
        let baseline_metrics = fit_fair_baseline(
            &development,
            &holdout,
            baseline_candidate,
            &format!("{protocol_hash}:fair-baseline"),
            validation_config,
        )?;
        let volatility_slices = challenger_volatility_slices(
            &validation.artifact,
            &holdout,
            validation_config.training.high_confidence_threshold,
        )?;
        let current_model = current_models
            .get(&baseline_candidate)
            .context("probability rebuild current phase model is missing")?;
        let (transfer_current, transfer_challenger) = transfer_metrics(
            current_model,
            &validation.artifact,
            &transfer_rows,
            validation_config.training.high_confidence_threshold,
        )?;
        let decision = evaluate_probability_rebuild_gates(
            &ProbabilityRebuildGateEvidence {
                current: baseline_metrics,
                challenger: validation.report.holdout_metrics.clone(),
                challenger_volatility_slices: volatility_slices,
                monotone: true,
                transfer_current,
                transfer_challenger,
            },
            thresholds,
        );
        artifacts.insert(phase_name.clone(), validation.artifact.clone());
        validations.insert(phase_name.clone(), validation);
        decisions.insert(phase_name, decision);
    }
    let identity = serde_json::json!({
        "source_sha256": input.source_sha256,
        "current_models": current_models.values().map(|model| model.model_version.as_str()).collect::<Vec<_>>(),
        "artifacts": artifacts.values().map(|model| model.model_version.as_str()).collect::<Vec<_>>(),
        "validation_config": validation_config,
        "thresholds": thresholds,
    });
    let report = ProbabilityRebuildRunReportV1 {
        schema_version: PROBABILITY_REBUILD_REPORT_SCHEMA_VERSION.to_string(),
        identity_sha256: format!("sha256:{}", sha256_hex(&serde_json::to_vec(&identity)?)),
        source_sha256: input.source_sha256.clone(),
        generated_at_ms: Utc::now().timestamp_millis(),
        phases: decisions,
        actionable: false,
    };
    Ok(ProbabilityRebuildRunOutput {
        report,
        artifacts,
        validations,
    })
}

fn load_current_models(
    directory: &Path,
) -> anyhow::Result<BTreeMap<M2Candidate, FrozenM2ProbabilityModel>> {
    [M2Candidate::M2ZOnly, M2Candidate::M3DistanceShadow]
        .into_iter()
        .map(|candidate| {
            let model = load_m2_model(&directory.join(format!("{}.json", candidate.name())))?;
            ensure!(
                model.candidate == candidate,
                "probability rebuild current model candidate mismatch"
            );
            Ok((candidate, model))
        })
        .collect()
}

fn fit_fair_baseline(
    development: &[M2DatasetRow],
    holdout: &[M2DatasetRow],
    candidate: M2Candidate,
    protocol_hash: &str,
    validation_config: &ProbabilityRebuildValidationConfig,
) -> anyhow::Result<M2ProbabilityMetrics> {
    let selection_events = (development.len() / 5).max(20);
    let selection_start = development
        .len()
        .checked_sub(selection_events)
        .context("probability rebuild baseline selection exceeds development")?;
    let training_end = selection_start
        .checked_sub(validation_config.embargo_events)
        .context("probability rebuild baseline embargo exceeds development")?;
    let config = M2TrainingConfig {
        l2_grid: validation_config.training.l2_grid.clone(),
        max_iterations: validation_config.training.max_iterations,
        convergence_tolerance: validation_config.training.convergence_tolerance,
        high_confidence_threshold: validation_config.training.high_confidence_threshold,
        ..M2TrainingConfig::default()
    };
    let (selected_l2, _) = select_l2(
        &development[..training_end],
        &development[selection_start..],
        candidate,
        protocol_hash,
        &config,
    )?;
    let model = fit_candidate_model(development, candidate, protocol_hash, selected_l2, &config)?;
    let predictions = predict_rows(&model, holdout)?;
    m2_probability_metrics(&predictions, config.high_confidence_threshold)
}

fn challenger_volatility_slices(
    artifact: &RebuiltProbabilityArtifactV1,
    holdout: &[M2DatasetRow],
    high_confidence_threshold: f64,
) -> anyhow::Result<BTreeMap<String, M2ProbabilityMetrics>> {
    let mut groups = BTreeMap::<String, Vec<M2DatasetRow>>::new();
    for row in holdout {
        let regime = if row.m0_remaining_volatility_bps < 15.0 {
            "low"
        } else if row.m0_remaining_volatility_bps < 30.0 {
            "medium"
        } else {
            "high"
        };
        groups
            .entry(regime.to_string())
            .or_default()
            .push(row.clone());
    }
    groups
        .into_iter()
        .map(|(name, rows)| {
            let predictions = score_probability_rows(artifact, &rows)?;
            Ok((
                name,
                m2_probability_metrics(&predictions, high_confidence_threshold)?,
            ))
        })
        .collect()
}

fn transfer_metrics(
    current: &FrozenM2ProbabilityModel,
    challenger: &RebuiltProbabilityArtifactV1,
    rows: &[M2DatasetRow],
    high_confidence_threshold: f64,
) -> anyhow::Result<(Option<M2ProbabilityMetrics>, Option<M2ProbabilityMetrics>)> {
    let eligible = rows
        .iter()
        .filter(|row| {
            row.phase == challenger.phase
                && row.observation_time_ms > current.trained_through_ms
                && row.observation_time_ms > challenger.trained_through_ms
        })
        .collect::<Vec<_>>();
    if eligible.is_empty() {
        return Ok((None, None));
    }
    let current_predictions = eligible
        .iter()
        .map(|row| {
            let prediction = predict_m2_probability(current, row)?;
            Ok((
                row.observation_time_ms,
                prediction.up_probability,
                row.actual_up,
            ))
        })
        .collect::<anyhow::Result<Vec<_>>>()?;
    let challenger_predictions = eligible
        .iter()
        .map(|row| {
            let prediction = super::predict_rebuilt_probability(challenger, row)?;
            Ok((
                row.observation_time_ms,
                prediction.up_probability,
                row.actual_up,
            ))
        })
        .collect::<anyhow::Result<Vec<_>>>()?;
    Ok((
        Some(m2_probability_metrics(
            &current_predictions,
            high_confidence_threshold,
        )?),
        Some(m2_probability_metrics(
            &challenger_predictions,
            high_confidence_threshold,
        )?),
    ))
}

fn load_transfer_rows(path: &Path) -> anyhow::Result<Vec<M2DatasetRow>> {
    let file = fs::File::open(path).with_context(|| {
        format!(
            "failed to open probability transfer ledger {}",
            path.display()
        )
    })?;
    let mut lines = BufReader::new(file).lines();
    let header = lines
        .next()
        .transpose()?
        .context("probability transfer ledger is empty")?;
    let indexes = csv_indexes(&header);
    for required in [
        "event_cluster_id",
        "phase",
        "observation_time_ms",
        "target_settlement_ms",
        "strike_price",
        "current_price",
        "distance_to_strike_bps",
        "remaining_volatility_bps",
        "remaining_secs",
        "z_remaining",
        "actual_up",
    ] {
        ensure!(
            indexes.contains_key(required),
            "probability transfer ledger missing `{required}`"
        );
    }
    let mut rows = Vec::new();
    for line in lines {
        let fields = split_csv_line(&line?);
        let field = |name: &str| csv_field(&fields, &indexes, name);
        let Some(actual_up) = field("actual_up").and_then(parse_bool) else {
            continue;
        };
        let phase = match field("phase") {
            Some("m2") => M2Phase::M2,
            Some("m3") => M2Phase::M3,
            _ => continue,
        };
        let observation_time_ms = parse_number(field("observation_time_ms"))?;
        let target_settlement_ms = parse_number(field("target_settlement_ms"))?;
        rows.push(M2DatasetRow {
            event_cluster_id: field("event_cluster_id").unwrap_or_default().to_string(),
            phase,
            window_start_ms: target_settlement_ms - 600_000,
            observation_time_ms,
            observation_id: format!("transfer:{observation_time_ms}:{}", phase_name(phase)),
            target_settlement_ms,
            strike_price: parse_number(field("strike_price"))?,
            current_price: parse_number(field("current_price"))?,
            distance_to_strike_bps: parse_number(field("distance_to_strike_bps"))?,
            m0_remaining_volatility_bps: parse_number(field("remaining_volatility_bps"))?,
            remaining_secs: parse_number(field("remaining_secs"))?,
            z_remaining: parse_number(field("z_remaining"))?,
            price_change_60s_bps: field("price_change_60s_bps")
                .filter(|value| !value.is_empty())
                .map(str::parse)
                .transpose()?,
            actual_up,
        });
    }
    Ok(rows)
}

fn parse_number<T>(value: Option<&str>) -> anyhow::Result<T>
where
    T: std::str::FromStr,
    T::Err: std::error::Error + Send + Sync + 'static,
{
    value
        .context("probability transfer ledger field is missing")?
        .parse()
        .map_err(Into::into)
}

fn phase_rows_from(rows: &[M2DatasetRow], phase: M2Phase, from_ms: i64) -> Vec<M2DatasetRow> {
    rows.iter()
        .filter(|row| row.phase == phase && row.observation_time_ms >= from_ms)
        .cloned()
        .collect()
}

fn phase_name(phase: M2Phase) -> &'static str {
    match phase {
        M2Phase::M2 => "m2",
        M2Phase::M3 => "m3",
    }
}
