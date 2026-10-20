use anyhow::{Context, Result, ensure};
use chrono::{NaiveDate, TimeZone, Utc};
use clap::Parser;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
};
use trading_core::historical_market::HistoricalAggTrade;
use trading_infra::historical_data::{ArchiveKind, cached_daily_archive, visit_agg_trades};
use trading_research::rolling_entry::{
    artifact::{ArtifactPayload, publish, verify},
    backtest::{EMBARGO_MS, FoldBacktest, evaluate_fold, probability_metrics},
    dataset::{
        CLOSED_CANDLE_LAGS, MICRO_HORIZONS_SECONDS, REGIME_CANDLE_WINDOWS, RollingEntryRowV1,
    },
    historical::{HistoricalContextRow, reconstruct_row},
};

const SYMBOL: &str = "BTCUSDT";
const DECISION_OFFSET_MS: i64 = 181_000;
const HISTORY_MS: i64 = 20 * 60_000;
const TARGET_TOLERANCE_MS: i64 = 5_000;

#[derive(Parser)]
#[command(about = "Historical rolling entry+10m walk-forward research; never live trading")]
struct Args {
    #[arg(
        long,
        default_value = "artifacts/research/available_trade_walkforward_20261006_v1"
    )]
    context_root: PathBuf,
    #[arg(
        long,
        default_value = "artifacts/market_history/binance_vision_btcusdt"
    )]
    archive_root: PathBuf,
    #[arg(
        long,
        default_value = "artifacts/research/rolling_entry_10m_walkforward_20261012_v2"
    )]
    output: PathBuf,
    #[arg(long, default_value_t = 20)]
    min_leaf: usize,
}

#[derive(Clone, Debug, Deserialize)]
struct SourceRow {
    window_start_ms: i64,
    base: f64,
    context: Vec<f64>,
}

#[derive(Clone, Debug, Deserialize)]
struct SourcePrediction {
    window_start_ms: i64,
}

#[derive(Clone, Debug)]
struct FoldInput {
    name: String,
    identity: String,
    test_start_ms: i64,
    dataset: Vec<SourceRow>,
    test_windows: BTreeSet<i64>,
}

#[derive(Clone, Debug, Serialize)]
struct RejectionSummary {
    total: usize,
    by_reason: BTreeMap<String, usize>,
}

fn load_json<T: for<'de> Deserialize<'de>>(path: &Path) -> Result<T> {
    serde_json::from_slice(&fs::read(path).with_context(|| format!("read {}", path.display()))?)
        .with_context(|| format!("parse {}", path.display()))
}

fn source_identity(paths: &[&Path]) -> Result<String> {
    let mut parts = Vec::new();
    for path in paths {
        parts.push(format!(
            "{}:{}",
            path.file_name()
                .and_then(|name| name.to_str())
                .unwrap_or("source"),
            trading_research::raw_joint_model::sha(path)?
        ));
    }
    Ok(parts.join("|"))
}

fn load_folds(root: &Path) -> Result<Vec<FoldInput>> {
    let mut directories = fs::read_dir(root)?
        .filter_map(|entry| entry.ok())
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
        .filter(|entry| entry.file_name().to_string_lossy().starts_with("fold_"))
        .map(|entry| entry.path())
        .collect::<Vec<_>>();
    directories.sort();
    ensure!(!directories.is_empty(), "ROLLING_NO_CONTEXT_FOLDS");
    let mut folds = Vec::new();
    for directory in directories {
        let dataset_path = directory.join("dataset.json");
        let report_path = directory.join("report.json");
        let predictions_path = directory.join("predictions.json");
        let dataset: Vec<SourceRow> = load_json(&dataset_path)?;
        let report: Value = load_json(&report_path)?;
        let predictions: Vec<SourcePrediction> = load_json(&predictions_path)?;
        let test_start_ms = report["test_start_ms"]
            .as_i64()
            .context("ROLLING_SOURCE_TEST_START")?;
        ensure!(
            !dataset.is_empty() && !predictions.is_empty(),
            "ROLLING_SOURCE_FOLD_EMPTY"
        );
        let test_windows = predictions
            .into_iter()
            .map(|row| row.window_start_ms)
            .collect::<BTreeSet<_>>();
        ensure!(
            test_windows.iter().all(|window| *window >= test_start_ms),
            "ROLLING_SOURCE_TEST_IDENTITY"
        );
        folds.push(FoldInput {
            name: directory
                .file_name()
                .and_then(|name| name.to_str())
                .context("ROLLING_FOLD_NAME")?
                .to_owned(),
            identity: source_identity(&[&dataset_path, &report_path, &predictions_path])?,
            test_start_ms,
            dataset,
            test_windows,
        });
    }
    Ok(folds)
}

fn day_of(ms: i64) -> Result<NaiveDate> {
    Ok(Utc
        .timestamp_millis_opt(ms)
        .single()
        .context("ROLLING_TIMESTAMP_RANGE")?
        .date_naive())
}

fn load_day(
    root: &Path,
    day: NaiveDate,
    evidence: &mut BTreeMap<String, Value>,
) -> Result<Vec<HistoricalAggTrade>> {
    let source = cached_daily_archive(root, SYMBOL, day, ArchiveKind::AggTrades, false)?;
    let mut rows = Vec::new();
    visit_agg_trades(&source.path, |row| {
        rows.push(row);
        Ok(())
    })?;
    evidence.insert(
        day.to_string(),
        json!({
            "path": source.path,
            "sha256": source.sha256,
            "compressed_bytes": source.compressed_bytes,
            "rows": rows.len()
        }),
    );
    Ok(rows)
}

fn append_range(
    source: &[HistoricalAggTrade],
    start_ms: i64,
    end_ms: i64,
    output: &mut Vec<HistoricalAggTrade>,
) {
    let start = source.partition_point(|row| row.event_time_ms < start_ms);
    let end = source.partition_point(|row| row.event_time_ms <= end_ms);
    output.extend_from_slice(&source[start..end]);
}

fn reconstruct_all(
    archive_root: &Path,
    windows: &BTreeSet<i64>,
) -> Result<(
    BTreeMap<i64, RollingEntryRowV1>,
    RejectionSummary,
    BTreeMap<String, Value>,
)> {
    ensure!(!windows.is_empty(), "ROLLING_NO_WINDOWS");
    let mut grouped = BTreeMap::<NaiveDate, Vec<i64>>::new();
    for &window in windows {
        grouped.entry(day_of(window)?).or_default().push(window);
    }
    let first_day = *grouped.first_key_value().context("ROLLING_FIRST_DAY")?.0;
    let last_day = *grouped.last_key_value().context("ROLLING_LAST_DAY")?.0;
    let mut evidence = BTreeMap::new();
    let mut previous = load_day(
        archive_root,
        first_day.pred_opt().context("ROLLING_PREVIOUS_DAY")?,
        &mut evidence,
    )?;
    let mut current = load_day(archive_root, first_day, &mut evidence)?;
    let mut next = load_day(
        archive_root,
        first_day.succ_opt().context("ROLLING_NEXT_DAY")?,
        &mut evidence,
    )?;
    let mut day = first_day;
    let mut accepted = BTreeMap::new();
    let mut by_reason = BTreeMap::new();
    loop {
        if let Some(day_windows) = grouped.get(&day) {
            for &window in day_windows {
                let decision_ms = window + DECISION_OFFSET_MS;
                let history_start_ms = decision_ms.div_euclid(60_000) * 60_000 - HISTORY_MS;
                let end_ms = decision_ms + 600_000 + TARGET_TOLERANCE_MS;
                let mut trades = Vec::new();
                append_range(&previous, history_start_ms, end_ms, &mut trades);
                append_range(&current, history_start_ms, end_ms, &mut trades);
                append_range(&next, history_start_ms, end_ms, &mut trades);
                let context = HistoricalContextRow {
                    window_start_ms: window,
                    fixed_window_probability: 0.5,
                    fixed_context: vec![0.0],
                    provenance: "verified_binance_aggtrades_archive".into(),
                };
                match reconstruct_row(&context, &trades) {
                    Ok(row) => {
                        accepted.insert(window, row);
                    }
                    Err(error) => {
                        let reason = format!("{error:#}");
                        *by_reason.entry(reason).or_insert(0) += 1;
                    }
                }
            }
        }
        if day == last_day {
            break;
        }
        previous = current;
        current = next;
        day = day.succ_opt().context("ROLLING_DAY_OVERFLOW")?;
        next = load_day(
            archive_root,
            day.succ_opt().context("ROLLING_NEXT_DAY")?,
            &mut evidence,
        )?;
    }
    let rejected = windows.len() - accepted.len();
    Ok((
        accepted,
        RejectionSummary {
            total: rejected,
            by_reason,
        },
        evidence,
    ))
}

fn bind_context(raw: &RollingEntryRowV1, source: &SourceRow, fold: &str) -> RollingEntryRowV1 {
    let mut row = raw.clone();
    row.fixed_window_probability = source.base;
    row.fixed_context.clone_from(&source.context);
    row.provenance = format!("verified_archive+frozen_context:{fold}");
    row
}

fn average_path(folds: &[FoldBacktest]) -> Value {
    let rows = folds
        .iter()
        .flat_map(|fold| fold.predictions.iter())
        .collect::<Vec<_>>();
    let n = rows.len() as f64;
    json!({
        "mean_return_bps": rows.iter().map(|row| row.return_bps).sum::<f64>() / n,
        "mean_mfe_bps": rows.iter().map(|row| row.mfe_bps).sum::<f64>() / n,
        "mean_mae_bps": rows.iter().map(|row| row.mae_bps).sum::<f64>() / n,
        "favorable_then_crossed_entry_rate": rows.iter().filter(|row| row.favorable_then_crossed_entry).count() as f64 / n
    })
}

fn main() -> Result<()> {
    let args = Args::parse();
    ensure!(args.min_leaf > 0, "ROLLING_MIN_LEAF");
    ensure!(!args.output.exists(), "ROLLING_OUTPUT_ALREADY_EXISTS");
    let folds = load_folds(&args.context_root)?;
    let requested = folds
        .iter()
        .flat_map(|fold| fold.dataset.iter().map(|row| row.window_start_ms))
        .collect::<BTreeSet<_>>();
    eprintln!(
        "[重建] 冻结上下文 {} 折｜独立窗口 {}｜目标=实际入场后10分钟",
        folds.len(),
        requested.len()
    );
    let (raw_rows, rejected, archive_evidence) = reconstruct_all(&args.archive_root, &requested)?;
    eprintln!(
        "[重建] 合格 {}｜拒绝 {}｜归档日期 {}",
        raw_rows.len(),
        rejected.total,
        archive_evidence.len()
    );

    let mut results = Vec::new();
    for fold in &folds {
        let mut training = Vec::new();
        let mut test = Vec::new();
        for source in &fold.dataset {
            let Some(raw) = raw_rows.get(&source.window_start_ms) else {
                continue;
            };
            let row = bind_context(raw, source, &fold.name);
            if fold.test_windows.contains(&source.window_start_ms) {
                test.push(row);
            } else if row.target.event_time_ms <= fold.test_start_ms - EMBARGO_MS {
                training.push(row);
            }
        }
        ensure!(
            test.iter()
                .map(|row| row.identity.window_start_ms)
                .collect::<BTreeSet<_>>()
                .is_subset(&fold.test_windows),
            "ROLLING_TEST_COHORT_DRIFT"
        );
        let result = evaluate_fold(
            &fold.identity,
            &training,
            &test,
            fold.test_start_ms,
            args.min_leaf,
        )?;
        eprintln!(
            "[{}] 训练 {}｜测试 {}｜短轴LL {:.4}｜多尺度LL {:.4}",
            fold.name,
            training.len(),
            result.predictions.len(),
            result.short.log_loss,
            result.multiscale.log_loss
        );
        results.push(result);
    }

    let actual = results
        .iter()
        .flat_map(|fold| fold.predictions.iter().map(|row| row.actual_up))
        .collect::<Vec<_>>();
    let baseline = results
        .iter()
        .flat_map(|fold| fold.predictions.iter().map(|row| row.baseline_probability))
        .collect::<Vec<_>>();
    let short = results
        .iter()
        .flat_map(|fold| fold.predictions.iter().map(|row| row.short_probability))
        .collect::<Vec<_>>();
    let multiscale = results
        .iter()
        .flat_map(|fold| {
            fold.predictions
                .iter()
                .map(|row| row.multiscale_probability)
        })
        .collect::<Vec<_>>();
    ensure!(!actual.is_empty(), "ROLLING_NO_AGGREGATE_TEST_ROWS");
    let baseline_metrics = probability_metrics(&actual, &baseline)?;
    let short_metrics = probability_metrics(&actual, &short)?;
    let multiscale_metrics = probability_metrics(&actual, &multiscale)?;
    let report = json!({
        "protocol": "rolling_entry_walkforward.v1",
        "future_oos": false,
        "actionable": false,
        "release_ready": false,
        "target": "first verified trade at actual entry event + 600000ms",
        "feature_cutoff": "window_start+181000ms",
        "embargo_ms": EMBARGO_MS,
        "folds": results.len(),
        "paired_test_samples": actual.len(),
        "baseline": baseline_metrics,
        "short_ablation": short_metrics,
        "multiscale": multiscale_metrics,
        "multiscale_minus_short": {
            "log_loss": multiscale_metrics.log_loss - short_metrics.log_loss,
            "brier": multiscale_metrics.brier - short_metrics.brier,
            "auc": multiscale_metrics.auc.zip(short_metrics.auc).map(|(full, short)| full - short),
        },
        "multiscale_minus_baseline": {
            "log_loss": multiscale_metrics.log_loss - baseline_metrics.log_loss,
            "brier": multiscale_metrics.brier - baseline_metrics.brier,
            "auc": multiscale_metrics.auc.zip(baseline_metrics.auc).map(|(full, base)| full - base),
        },
        "path": average_path(&results),
        "limitations": [
            "Historical research only; not Future OOS and not actionable.",
            "Baseline probability was frozen for the old fixed-window task and is only a same-cohort comparator against the new rolling label.",
            "Short ablation explicitly zeroes only the new timeline/candle blocks; this is not a production missing-data route.",
            "Public archives contain exact aggregate executions but not the local full-depth wall lifecycle, so depth is unavailable by construction."
        ]
    });
    let models = results
        .iter()
        .enumerate()
        .map(|(index, fold)| {
            json!({
                "fold": index,
                "source_identity": fold.source_identity,
                "trained_through_ms": fold.trained_through_ms,
                "short": fold.short_model,
                "multiscale": fold.multiscale_model,
            })
        })
        .collect::<Vec<_>>();
    let predictions = results
        .iter()
        .enumerate()
        .flat_map(|(index, fold)| {
            fold.predictions
                .iter()
                .map(move |row| json!({"fold": index, "prediction": row}))
        })
        .collect::<Vec<_>>();
    let protocol = json!({
        "schema_version": "rolling_entry_backtest_artifact.v1",
        "target": "entry_event_time+600000ms",
        "feature_cutoff": "window_start+181000ms",
        "embargo_ms": EMBARGO_MS,
        "micro_horizons_seconds": MICRO_HORIZONS_SECONDS,
        "closed_1m_candle_lags": CLOSED_CANDLE_LAGS,
        "regime_candle_windows_minutes": REGIME_CANDLE_WINDOWS,
        "future_oos": false,
        "actionable": false
    });
    let dataset = json!({
        "requested_unique_windows": requested.len(),
        "reconstructed_unique_windows": raw_rows.len(),
        "rejected": rejected,
        "paired_test_samples": actual.len(),
        "folds": results.iter().map(|fold| json!({
            "test_start_ms": fold.test_start_ms,
            "trained_through_ms": fold.trained_through_ms,
            "test_samples": fold.predictions.len()
        })).collect::<Vec<_>>()
    });
    let evidence = json!({
        "symbol": SYMBOL,
        "archive_kind": "USD-M daily aggTrades",
        "archives": archive_evidence,
        "context_root": args.context_root,
        "fold_source_identities": folds.iter().map(|fold| json!({"fold": fold.name, "identity": fold.identity})).collect::<Vec<_>>(),
        "causal_guards": [
            "features contain no executions after window_start+181000ms",
            "target is the first verified execution at or after entry_event_time+600000ms",
            "every training target event precedes the fold test start",
            "all comparisons use the exact same non-flat test cohort"
        ]
    });
    publish(
        &args.output,
        ArtifactPayload {
            protocol,
            dataset,
            models: json!(models),
            predictions: json!(predictions),
            report: report.clone(),
            evidence,
        },
    )?;
    verify(&args.output)?;
    println!("{}", serde_json::to_string_pretty(&report)?);
    eprintln!("[完成] 不可变审计产物 {}", args.output.display());
    Ok(())
}
