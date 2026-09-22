use anyhow::{Context, Result, ensure};
use clap::Parser;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{
    cmp::Ordering,
    fs::{self, File},
    io::{BufRead, BufReader},
    path::{Path, PathBuf},
};
use trading_infra::observability::{
    HealthState, ModuleDescriptor, ModuleKind, ObservabilityLayer, init_process_observability,
};
use trading_infra::storage::atomic_json;
use trading_research::{
    absorption_episode::{AbsorptionEpisodeV1, AbsorptionEvidenceTier, AggressivePressureSide},
    failed_retest_oos::FailedRetestThresholdsV1,
    raw_joint_model::sha,
};

#[derive(Parser)]
#[command(about = "Freeze prior-only failed-retest state thresholds; research only")]
struct Args {
    #[arg(long)]
    dataset: PathBuf,
    #[arg(long)]
    manifest: PathBuf,
    #[arg(long)]
    output: PathBuf,
}

#[derive(Deserialize)]
struct DatasetManifest {
    schema_version: String,
    record_schema_version: String,
    dataset_sha256: String,
    end_ms: i64,
    episode_count: usize,
    actionable: bool,
}

#[derive(Clone, Copy)]
struct FitPoint {
    cutoff_ms: i64,
    pressure_side: AggressivePressureSide,
    quote: f64,
    trades: usize,
    displacement_bps: f64,
    efficiency: f64,
}

fn quantile(values: &mut [f64], probability: f64) -> Result<f64> {
    ensure!(!values.is_empty(), "EMPTY_QUANTILE_INPUT");
    ensure!((0.0..=1.0).contains(&probability), "INVALID_QUANTILE");
    ensure!(
        values.iter().all(|value| value.is_finite()),
        "NONFINITE_QUANTILE_INPUT"
    );
    values.sort_by(|left, right| left.partial_cmp(right).unwrap_or(Ordering::Equal));
    let index = (((values.len() - 1) as f64) * probability).round() as usize;
    Ok(values[index])
}

fn admitted_point(row: &AbsorptionEpisodeV1, trained_through_ms: i64) -> Option<FitPoint> {
    if row.schema_version != "absorption_episode.v1"
        || row.symbol != "BTCUSDT"
        || row.evidence_tier != AbsorptionEvidenceTier::ExactLocal
        || row.cutoff_ms > trained_through_ms
        || !row.quality.source_fresh
        || !row.quality.trade_frontier_complete
        || !row.quality.depth_sequence_continuous
        || row.quality.late_source_rows != 0
        || row.quality.dropped_source_rows != 0
    {
        return None;
    }
    let scale = row.scales.iter().find(|scale| scale.horizon_secs == 5)?;
    let quote = match row.pressure_side {
        AggressivePressureSide::Buy => scale.aggressive_buy_quote,
        AggressivePressureSide::Sell => scale.aggressive_sell_quote,
    };
    let displacement_bps = scale.aligned_displacement_bps?.abs();
    let path_length_bps = scale.path_length_bps?;
    if !quote.is_finite()
        || quote <= 0.0
        || scale.trade_count == 0
        || !displacement_bps.is_finite()
        || !path_length_bps.is_finite()
        || path_length_bps < 0.0
    {
        return None;
    }
    let efficiency = displacement_bps / quote;
    if !efficiency.is_finite() {
        return None;
    }
    Some(FitPoint {
        cutoff_ms: row.cutoff_ms,
        pressure_side: row.pressure_side,
        quote,
        trades: usize::try_from(scale.trade_count).ok()?,
        displacement_bps,
        efficiency,
    })
}

fn fit_thresholds(
    rows: &[AbsorptionEpisodeV1],
    trained_through_ms: i64,
    training_dataset_sha256: String,
    training_manifest_sha256: String,
    trainer_build_sha: String,
) -> Result<FailedRetestThresholdsV1> {
    let mut points = rows
        .iter()
        .filter_map(|row| admitted_point(row, trained_through_ms))
        .collect::<Vec<_>>();
    points.sort_by_key(|point| point.cutoff_ms);
    ensure!(points.len() >= 100, "INSUFFICIENT_ADMITTED_TRAINING_ROWS");

    let mut quotes = points.iter().map(|point| point.quote).collect::<Vec<_>>();
    let mut trades = points
        .iter()
        .map(|point| point.trades as f64)
        .collect::<Vec<_>>();
    let mut displacements = points
        .iter()
        .map(|point| point.displacement_bps)
        .filter(|value| *value > 0.0)
        .collect::<Vec<_>>();
    let mut quote_ratios = Vec::new();
    let mut efficiency_ratios = Vec::new();
    for pair in points.windows(2) {
        let first = pair[0];
        let second = pair[1];
        if first.pressure_side != second.pressure_side
            || second.cutoff_ms.saturating_sub(first.cutoff_ms) > 15_000
            || first.quote <= 0.0
            || first.efficiency <= f64::EPSILON
        {
            continue;
        }
        let quote_ratio = second.quote / first.quote;
        let efficiency_ratio = second.efficiency / first.efficiency;
        if quote_ratio.is_finite() && quote_ratio > 0.0 {
            quote_ratios.push(quote_ratio);
        }
        if efficiency_ratio.is_finite() && efficiency_ratio > 0.0 {
            efficiency_ratios.push(efficiency_ratio);
        }
    }
    ensure!(
        quote_ratios.len() >= 50 && efficiency_ratios.len() >= 50,
        "INSUFFICIENT_PAIRED_TRAINING_ROWS"
    );

    let minimum_attack_quote = quantile(&mut quotes, 0.25)?;
    let minimum_attack_trades = quantile(&mut trades, 0.25)?.round().max(1.0) as usize;
    let minimum_reclaim_bps = quantile(&mut displacements.clone(), 0.25)?.max(0.01);
    let acceptance_penetration_bps = quantile(&mut displacements, 0.75)?.max(0.01);
    let minimum_second_attack_quote_ratio =
        quantile(&mut quote_ratios.clone(), 0.25)?.clamp(0.05, 1.0);
    let acceptance_quote_ratio = quantile(&mut quote_ratios, 0.50)?.clamp(0.05, 1.0);
    let maximum_absorption_efficiency_ratio =
        quantile(&mut efficiency_ratios.clone(), 0.75)?.clamp(0.05, 2.0);
    let maximum_failed_retest_efficiency_ratio =
        quantile(&mut efficiency_ratios, 0.50)?.clamp(0.05, 2.0);

    let artifact = FailedRetestThresholdsV1 {
        schema_version: "failed_retest_thresholds.v1".into(),
        feature_protocol: "failed_retest_features.v1".into(),
        fit_policy: "prior_exact_local_quantiles.v1".into(),
        training_dataset_sha256,
        training_manifest_sha256,
        trainer_build_sha,
        trained_through_ms,
        training_rows: points.len(),
        minimum_attack_quote,
        minimum_attack_trades,
        maximum_absorption_efficiency_ratio,
        minimum_reclaim_bps,
        minimum_second_attack_quote_ratio,
        maximum_failed_retest_efficiency_ratio,
        acceptance_penetration_bps,
        acceptance_duration_ms: 3_000,
        acceptance_quote_ratio,
        minimum_post_retest_reclaim_bps: minimum_reclaim_bps,
        maximum_episode_ms: 60_000,
    };
    artifact.validate()?;
    Ok(artifact)
}

fn read_jsonl(path: &Path) -> Result<Vec<AbsorptionEpisodeV1>> {
    let file = File::open(path).with_context(|| format!("open {}", path.display()))?;
    BufReader::new(file)
        .lines()
        .enumerate()
        .map(|(index, line)| {
            let line = line.with_context(|| format!("read line {}", index + 1))?;
            serde_json::from_str(&line).with_context(|| format!("decode line {}", index + 1))
        })
        .collect()
}

fn freeze(args: &Args) -> Result<FailedRetestThresholdsV1> {
    let manifest: DatasetManifest = atomic_json::read(&args.manifest)?;
    ensure!(
        manifest.schema_version == "absorption_episode_dataset_manifest.v1"
            && manifest.record_schema_version == "absorption_episode.v1"
            && !manifest.actionable,
        "UNSUPPORTED_TRAINING_MANIFEST"
    );
    let dataset_sha256 = sha(&args.dataset)?;
    ensure!(
        dataset_sha256 == manifest.dataset_sha256,
        "DATASET_SHA256_MISMATCH"
    );
    let manifest_sha256 = sha(&args.manifest)?;
    let trainer_build_sha = format!(
        "{:x}",
        Sha256::digest(include_bytes!("freeze_failed_retest_thresholds.rs"))
    );
    let rows = read_jsonl(&args.dataset)?;
    ensure!(
        rows.len() == manifest.episode_count,
        "EPISODE_COUNT_MISMATCH"
    );
    let artifact = fit_thresholds(
        &rows,
        manifest.end_ms,
        dataset_sha256,
        manifest_sha256,
        trainer_build_sha,
    )?;
    if let Some(parent) = args.output.parent() {
        fs::create_dir_all(parent)?;
    }
    if args.output.exists() {
        let existing: FailedRetestThresholdsV1 = atomic_json::read(&args.output)?;
        ensure!(existing == artifact, "FROZEN_THRESHOLD_ARTIFACT_CHANGED");
    } else {
        atomic_json::write_pretty_durable_new(&args.output, &artifact)?;
    }
    Ok(artifact)
}

fn main() -> Result<()> {
    let args = Args::parse();
    let observability = init_process_observability("freeze-failed-retest-thresholds")?;
    let module = observability.module(ModuleDescriptor::new(
        "freeze-failed-retest-thresholds",
        ObservabilityLayer::Research,
        "freeze_failed_retest_thresholds.v1",
        ModuleKind::ResearchTask,
    ));
    module.started();
    let result = freeze(&args);
    match &result {
        Ok(artifact) => {
            tracing::info!(
                event_code = "research.persist.completed",
                training_rows = artifact.training_rows,
                trained_through_ms = artifact.trained_through_ms,
                actionable = false,
                "failed-retest thresholds frozen"
            );
            module.health(HealthState::Healthy, "failed-retest thresholds frozen");
        }
        Err(error) => module.health(HealthState::Unavailable, format!("{error:#}")),
    }
    module.stopped();
    result.map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;
    use trading_research::absorption_episode::{
        AbsorptionScaleFactsV1, AbsorptionStateV1, PriceSide, SourceQualityV1,
    };

    fn episode(cutoff_ms: i64, fresh: bool, quote: f64) -> AbsorptionEpisodeV1 {
        AbsorptionEpisodeV1 {
            schema_version: "absorption_episode.v1".into(),
            episode_id: format!("episode-{cutoff_ms}"),
            symbol: "BTCUSDT".into(),
            cutoff_ms,
            pressure_side: AggressivePressureSide::Buy,
            impacted_side: PriceSide::Ask,
            evidence_tier: AbsorptionEvidenceTier::ExactLocal,
            state: AbsorptionStateV1::Unconfirmed,
            scales: vec![AbsorptionScaleFactsV1 {
                horizon_secs: 5,
                aggressive_buy_qty: 1.0,
                aggressive_sell_qty: 0.1,
                aggressive_buy_quote: quote,
                aggressive_sell_quote: quote / 10.0,
                trade_count: 12,
                impacted_depth: None,
                aligned_displacement_bps: Some(2.0),
                path_length_bps: Some(3.0),
            }],
            wall: None,
            quality: SourceQualityV1 {
                depth_sequence_continuous: fresh,
                trade_frontier_complete: fresh,
                source_fresh: fresh,
                late_source_rows: 0,
                dropped_source_rows: 0,
                flags: vec![],
            },
            rejection_reasons: vec![],
            source_sha256: vec!["a".repeat(64)],
        }
    }

    #[test]
    fn freezer_excludes_source_quality_failures_and_binds_provenance() {
        let mut rows = Vec::new();
        for index in 0..120 {
            rows.push(episode(
                1_000 + index * 5_000,
                true,
                100_000.0 + index as f64 * 1_000.0,
            ));
        }
        rows.push(episode(700_000, false, 99_000_000.0));

        let artifact = fit_thresholds(
            &rows,
            600_000,
            "b".repeat(64),
            "c".repeat(64),
            "d".repeat(64),
        )
        .unwrap();

        assert_eq!(artifact.training_rows, 120);
        assert_eq!(artifact.trained_through_ms, 600_000);
        assert_eq!(artifact.training_dataset_sha256, "b".repeat(64));
        assert_eq!(artifact.training_manifest_sha256, "c".repeat(64));
        assert_eq!(artifact.trainer_build_sha, "d".repeat(64));
        assert!(artifact.minimum_attack_quote < 99_000_000.0);
        artifact.validate().unwrap();
    }
}
