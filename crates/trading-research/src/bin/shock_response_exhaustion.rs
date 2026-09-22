use anyhow::{Context, Result, ensure};
use chrono::{NaiveDate, NaiveDateTime};
use clap::Parser;
use serde::Serialize;
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    fs::{self, File},
    io::{BufWriter, Write},
    path::{Path, PathBuf},
};
use trading_core::probability_metrics::{binary_log_loss, optional_binary_auc};
use trading_infra::{
    archive::{hash_file, read_verified_csv_zip},
    historical_data::{ArchiveKind, cached_daily_archive, visit_agg_trades},
    observability::{
        HealthState, ModuleDescriptor, ModuleKind, ObservabilityLayer, init_process_observability,
    },
    storage::{atomic_json, csv::parse_line},
};
use trading_research::{
    raw_joint_model::fit_logistic,
    shock_response::{
        DepthSnapshot, HorizonOutcome, RangeDepthContext, ShockState, StateSample, StateThresholds,
        TradeEvent, TradeShockFeatures, classify_state, fit_state_thresholds, horizon_outcome,
        range_depth_context, trade_shock_features,
    },
};

const DAY_MS: i64 = 86_400_000;
const PHASES_MS: [i64; 2] = [120_000, 180_000];
const OUTCOME_HORIZONS_MS: [i64; 3] = [120_000, 300_000, 600_000];

#[derive(Parser)]
struct Args {
    #[arg(long)]
    cache: PathBuf,
    #[arg(long, default_value = "2026-06-18")]
    start: NaiveDate,
    #[arg(long, default_value = "2026-09-17")]
    end: NaiveDate,
    #[arg(long)]
    output: PathBuf,
    #[arg(long)]
    allow_download: bool,
}

#[derive(Clone, Serialize)]
struct ResearchRow {
    schema_version: &'static str,
    event_id: String,
    window_start_ms: i64,
    cutoff_ms: i64,
    phase_ms: i64,
    horizon_ms: i64,
    split: &'static str,
    entry_price: f64,
    prefix_direction: f64,
    shock: TradeShockFeatures,
    depth: RangeDepthContext,
    state_input: StateSample,
    state: ShockState,
    outcome: HorizonOutcome,
    source_tier: &'static str,
    actionable: bool,
}

fn parse_depth_csv(csv: &str) -> Result<Vec<DepthSnapshot>> {
    let mut grouped: BTreeMap<i64, BTreeMap<i64, f64>> = BTreeMap::new();
    for line in csv.lines().skip(1) {
        let fields = parse_line(line);
        ensure!(fields.len() == 4, "invalid bookDepth columns");
        let time_ms = NaiveDateTime::parse_from_str(&fields[0], "%Y-%m-%d %H:%M:%S")?
            .and_utc()
            .timestamp_millis();
        let band = (fields[1].parse::<f64>()? * 100.0).round() as i64;
        let notional: f64 = fields[3].parse()?;
        ensure!(
            notional.is_finite() && notional >= 0.0,
            "invalid depth notional"
        );
        if [-200, -100, -20, 20, 100, 200].contains(&band) {
            let old = grouped.entry(time_ms).or_default().insert(band, notional);
            ensure!(
                old.is_none_or(|value| value.to_bits() == notional.to_bits()),
                "conflicting depth duplicate"
            );
        }
    }
    let mut rows = Vec::new();
    for (time_ms, bands) in grouped {
        if ![-200, -100, -20, 20, 100, 200]
            .iter()
            .all(|band| bands.contains_key(band))
        {
            continue;
        }
        let row = DepthSnapshot {
            time_ms,
            bid_notional: [bands[&-20], bands[&-100], bands[&-200]],
            ask_notional: [bands[&20], bands[&100], bands[&200]],
        };
        // Reuse the library validator through a zero-age causal join.
        range_depth_context(std::slice::from_ref(&row), time_ms, time_ms, 0)?;
        rows.push(row);
    }
    Ok(rows)
}

fn split(day_index: usize, days: usize) -> &'static str {
    let validation = days * 60 / 100;
    let test = days * 80 / 100;
    if day_index == validation || day_index == test {
        "embargo"
    } else if day_index < validation {
        "train"
    } else if day_index < test {
        "validation"
    } else {
        "test"
    }
}

fn prior_trade(events: &[TradeEvent], cutoff_ms: i64) -> Result<&TradeEvent> {
    let index = events
        .partition_point(|event| event.time_ms <= cutoff_ms)
        .checked_sub(1)
        .context("missing prior trade")?;
    ensure!(
        cutoff_ms - events[index].time_ms <= 3_000,
        "prior trade stale"
    );
    Ok(&events[index])
}

fn event_slice(
    events: &[TradeEvent],
    start_exclusive_ms: i64,
    end_inclusive_ms: i64,
) -> &[TradeEvent] {
    let start = events.partition_point(|event| event.time_ms <= start_exclusive_ms);
    let end = events.partition_point(|event| event.time_ms <= end_inclusive_ms);
    &events[start..end]
}

fn state_input(shock: &TradeShockFeatures, cutoff_ms: i64) -> Result<StateSample> {
    Ok(StateSample {
        time_ms: cutoff_ms,
        pressure: shock.windows[0].net_pressure_share,
        pressure_acceleration: shock.pressure_acceleration_5_vs_15(),
        aligned_response_change: shock
            .response_change_5_vs_15()
            .context("zero pressure has undefined response change")?,
        short_displacement_bps: shock.windows[0].displacement_bps,
        medium_pressure: shock.windows[1].net_pressure_share,
    })
}

fn path_features(row: &ResearchRow) -> Vec<f64> {
    let mut result = Vec::new();
    for window in &row.shock.windows {
        result.extend([
            window.displacement_bps,
            window.path_length_bps,
            window.displacement_bps.abs() / window.path_length_bps.max(1e-9),
        ]);
    }
    result
}

fn shock_features(row: &ResearchRow) -> Vec<f64> {
    let mut result = path_features(row);
    for window in &row.shock.windows {
        result.extend([
            window.net_pressure_share,
            (window.aggressive_buy_quote + window.aggressive_sell_quote).ln_1p(),
            (window.arrivals as f64).ln_1p(),
            window.mean_quote.ln_1p(),
            window.max_quote.ln_1p(),
        ]);
    }
    result.extend([
        row.shock.pressure_acceleration_5_vs_15(),
        row.shock.response_change_5_vs_15().unwrap_or(0.0),
    ]);
    result
}

fn depth_features(row: &ResearchRow) -> Vec<f64> {
    let mut result = shock_features(row);
    result.extend(row.depth.imbalance);
    result.extend(row.depth.log_total_capacity);
    result.extend(row.depth.log_capacity_change);
    result
}

fn metrics(rows: &[&ResearchRow], probabilities: &[f64]) -> Value {
    let labels = rows
        .iter()
        .map(|row| f64::from(row.outcome.reversal))
        .collect::<Vec<_>>();
    let n = labels.len() as f64;
    let pairs = probabilities
        .iter()
        .copied()
        .zip(labels.iter().copied())
        .collect::<Vec<_>>();
    let mut bins = [(0usize, 0.0, 0.0); 10];
    for (probability, label) in probabilities.iter().zip(&labels) {
        let index = ((*probability * 10.0).floor() as usize).min(9);
        bins[index].0 += 1;
        bins[index].1 += *probability;
        bins[index].2 += *label;
    }
    let ece = bins
        .iter()
        .map(|(count, probability, label)| {
            if *count == 0 {
                0.0
            } else {
                (*count as f64 / n) * (probability / *count as f64 - label / *count as f64).abs()
            }
        })
        .sum::<f64>();
    json!({
        "events":rows.len(),
        "positive_rate":labels.iter().sum::<f64>()/n,
        "log_loss":labels.iter().zip(probabilities).map(|(y,p)|binary_log_loss(*p,*y,1e-9)).sum::<f64>()/n,
        "brier":labels.iter().zip(probabilities).map(|(y,p)|(y-p).powi(2)).sum::<f64>()/n,
        "auc":optional_binary_auc(&pairs),"ece_10_bins":ece
    })
}

fn state_profiles(rows: &[ResearchRow]) -> Value {
    let mut profiles = serde_json::Map::new();
    for phase in PHASES_MS {
        for horizon in OUTCOME_HORIZONS_MS {
            for partition in ["train", "validation", "test"] {
                let selected = rows
                    .iter()
                    .filter(|row| {
                        row.phase_ms == phase && row.horizon_ms == horizon && row.split == partition
                    })
                    .collect::<Vec<_>>();
                let mut states = serde_json::Map::new();
                for state in [
                    ShockState::Continuation,
                    ShockState::ExhaustionAbsorption,
                    ShockState::CounterSweepConfirmed,
                    ShockState::NoisyLowEfficiency,
                ] {
                    let state_rows = selected
                        .iter()
                        .copied()
                        .filter(|row| row.state == state)
                        .collect::<Vec<_>>();
                    if state_rows.is_empty() {
                        continue;
                    }
                    let n = state_rows.len() as f64;
                    let mut daily: BTreeMap<i64, (usize, usize)> = BTreeMap::new();
                    for row in &state_rows {
                        let count = daily.entry(row.window_start_ms / DAY_MS).or_default();
                        count.0 += 1;
                        count.1 += usize::from(row.outcome.reversal);
                    }
                    let mut daily_rates = daily
                        .values()
                        .map(|(events, reversals)| *reversals as f64 / *events as f64)
                        .collect::<Vec<_>>();
                    daily_rates.sort_by(f64::total_cmp);
                    let daily_quantile =
                        |numerator: usize| daily_rates[(daily_rates.len() - 1) * numerator / 4];
                    states.insert(
                        format!("{:?}", state),
                        json!({
                            "events":state_rows.len(),
                            "reversal_rate":state_rows.iter().filter(|row|row.outcome.reversal).count() as f64/n,
                            "mean_mae_bps":state_rows.iter().map(|row|row.outcome.mae_bps).sum::<f64>()/n,
                            "mean_mfe_bps":state_rows.iter().map(|row|row.outcome.mfe_bps).sum::<f64>()/n,
                            "utc_days_with_state":daily.len(),
                            "daily_reversal_rate_p25":daily_quantile(1),
                            "daily_reversal_rate_p50":daily_quantile(2),
                            "daily_reversal_rate_p75":daily_quantile(3)
                        }),
                    );
                }
                let key = format!(
                    "phase{}_horizon{}_{}",
                    phase / 1000,
                    horizon / 1000,
                    partition
                );
                profiles.insert(key, Value::Object(states));
            }
        }
    }
    Value::Object(profiles)
}

fn evaluate(rows: &[ResearchRow], output: &Path) -> Result<Value> {
    let training_state_rows = rows
        .iter()
        .filter(|row| row.split == "train" && row.horizon_ms == OUTCOME_HORIZONS_MS[0])
        .map(|row| row.state_input.clone())
        .collect::<Vec<_>>();
    let trained_through_ms = training_state_rows
        .last()
        .context("no state training rows")?
        .time_ms;
    let thresholds = fit_state_thresholds(&training_state_rows, trained_through_ms, 128)?;
    let mut rows = rows.to_vec();
    for row in &mut rows {
        row.state = classify_state(&row.state_input, &thresholds);
    }
    let mut report = serde_json::Map::new();
    let mut models = serde_json::Map::new();
    let mut prediction_writer = BufWriter::new(File::create(output.join("predictions.jsonl"))?);
    for phase in PHASES_MS {
        for horizon in OUTCOME_HORIZONS_MS {
            let group = rows
                .iter()
                .filter(|row| row.phase_ms == phase && row.horizon_ms == horizon)
                .collect::<Vec<_>>();
            let training = group
                .iter()
                .copied()
                .filter(|row| row.split == "train")
                .collect::<Vec<_>>();
            let y = training
                .iter()
                .map(|row| f64::from(row.outcome.reversal))
                .collect::<Vec<_>>();
            let designs: [(&str, fn(&ResearchRow) -> Vec<f64>); 3] = [
                ("price_path", path_features),
                ("path_shock", shock_features),
                ("path_shock_depth", depth_features),
            ];
            let fitted = designs
                .iter()
                .map(|(name, design)| {
                    let x = training.iter().map(|row| design(row)).collect::<Vec<_>>();
                    let names = (0..x[0].len())
                        .map(|index| format!("{name}_{index}"))
                        .collect();
                    Ok((*name, fit_logistic(&x, &y, names, 0.1)?))
                })
                .collect::<Result<Vec<_>>>()?;
            let mut state_counts: BTreeMap<String, (usize, usize)> = BTreeMap::new();
            for row in &training {
                let key = format!("{:?}", row.state);
                let count = state_counts.entry(key).or_default();
                count.0 += 1;
                count.1 += usize::from(row.outcome.reversal);
            }
            let state_probability = |state: ShockState| {
                let (n, up) = state_counts
                    .get(&format!("{:?}", state))
                    .copied()
                    .unwrap_or_default();
                (up as f64 + 2.0) / (n as f64 + 4.0)
            };
            let key = format!("phase{}_horizon{}", phase / 1000, horizon / 1000);
            models.insert(key.clone(), json!({"logistic":fitted,"state_thresholds":thresholds,"state_counts":state_counts}));
            let mut partitions = serde_json::Map::new();
            for partition in ["validation", "test"] {
                let selected = group
                    .iter()
                    .copied()
                    .filter(|row| row.split == partition)
                    .collect::<Vec<_>>();
                let mut result = serde_json::Map::new();
                for (name, model) in &fitted {
                    let design = designs
                        .iter()
                        .find(|(candidate, _)| candidate == name)
                        .unwrap()
                        .1;
                    let probabilities = selected
                        .iter()
                        .map(|row| model.predict(&design(row)))
                        .collect::<Result<Vec<_>>>()?;
                    result.insert((*name).to_owned(), metrics(&selected, &probabilities));
                }
                let state_probabilities = selected
                    .iter()
                    .map(|row| state_probability(row.state))
                    .collect::<Vec<_>>();
                result.insert(
                    "state_conditional".into(),
                    metrics(&selected, &state_probabilities),
                );
                partitions.insert(partition.into(), Value::Object(result));
                for (row, probability) in selected.iter().zip(state_probabilities) {
                    serde_json::to_writer(
                        &mut prediction_writer,
                        &json!({"schema_version":"shock_response_prediction.v1","event_id":row.event_id,"phase_ms":phase,"horizon_ms":horizon,"partition":partition,"state":row.state,"state_probability":probability,"actual_reversal":row.outcome.reversal,"actionable":false}),
                    )?;
                    prediction_writer.write_all(b"\n")?;
                }
            }
            report.insert(key, Value::Object(partitions));
        }
    }
    prediction_writer.flush()?;
    prediction_writer.get_ref().sync_all()?;
    atomic_json::write_pretty_durable_new(
        &output.join("models.json"),
        &json!({"schema_version":"shock_response_models.v1","models":models,"actionable":false,"release_ready":false}),
    )?;
    Ok(json!({"candidate_metrics":report,"state_profiles":state_profiles(&rows)}))
}

fn run(args: &Args) -> Result<()> {
    ensure!(args.start <= args.end, "invalid date range");
    let days = (args.end - args.start).num_days() as usize + 1;
    ensure!((30..=366).contains(&days), "research requires 30..366 days");
    ensure!(
        !args.output.exists(),
        "immutable research output already exists"
    );
    fs::create_dir_all(&args.output)?;
    let mut rows = Vec::new();
    let mut sources = Vec::new();
    let mut rejects: BTreeMap<String, usize> = BTreeMap::new();
    let mut aggregates = 0u64;
    for day_index in 0..days {
        let day = args.start + chrono::Duration::days(day_index as i64);
        let day_start = day
            .and_hms_opt(0, 0, 0)
            .unwrap()
            .and_utc()
            .timestamp_millis();
        let aggregate = cached_daily_archive(
            &args.cache,
            "BTCUSDT",
            day,
            ArchiveKind::AggTrades,
            args.allow_download,
        )?;
        let mut trades = Vec::new();
        aggregates += visit_agg_trades(&aggregate.path, |trade| {
            trades.push(TradeEvent {
                aggregate_id: trade.aggregate_id,
                time_ms: trade.event_time_ms,
                price: trade.price,
                quantity: trade.quantity,
                buyer_maker: !trade.aggressive_buy,
            });
            Ok(())
        })?;
        let depth_path = args
            .cache
            .join("bookDepth")
            .join(format!("BTCUSDT-bookDepth-{day}.zip"));
        ensure!(
            depth_path.exists(),
            "missing cached bookDepth archive for {day}"
        );
        let (depth_csv, depth_sha) = read_verified_csv_zip(&depth_path)?;
        let depths = parse_depth_csv(&depth_csv)?;
        sources.push(json!({"day":day,"aggTrades":aggregate,"bookDepth_path":depth_path,"bookDepth_sha256":depth_sha,"bookDepth_rows":depths.len()}));
        let day_split = split(day_index, days);
        let first_t0 = day_start + 600_000;
        let last_t0 = day_start + DAY_MS - 780_000;
        for t0 in (first_t0..=last_t0).step_by(600_000) {
            let attempted = (|| -> Result<Vec<ResearchRow>> {
                let strike = prior_trade(&trades, t0)?.price;
                let mut window_rows = Vec::new();
                for phase_ms in PHASES_MS {
                    let cutoff_ms = t0 + phase_ms;
                    let entry_price = prior_trade(&trades, cutoff_ms)?.price;
                    ensure!(entry_price != strike, "flat prefix direction");
                    let prefix_direction = if entry_price > strike { 1.0 } else { -1.0 };
                    let shock = trade_shock_features(
                        event_slice(&trades, cutoff_ms - 30_000, cutoff_ms),
                        cutoff_ms,
                    )?;
                    let depth = range_depth_context(&depths, t0, cutoff_ms, 60_000)?;
                    let input = state_input(&shock, cutoff_ms)?;
                    for horizon_ms in OUTCOME_HORIZONS_MS {
                        window_rows.push(ResearchRow {
                            schema_version: "shock_response_dataset.v1",
                            event_id: format!("vision:BTCUSDT:{t0}"),
                            window_start_ms: t0,
                            cutoff_ms,
                            phase_ms,
                            horizon_ms,
                            split: day_split,
                            entry_price,
                            prefix_direction,
                            shock: shock.clone(),
                            depth: depth.clone(),
                            state_input: input.clone(),
                            state: ShockState::NoisyLowEfficiency,
                            outcome: horizon_outcome(
                                event_slice(&trades, cutoff_ms, cutoff_ms + horizon_ms),
                                cutoff_ms,
                                entry_price,
                                prefix_direction,
                                horizon_ms,
                            )?,
                            source_tier: "binance_vision_event_time_reconstruction_not_exact_live",
                            actionable: false,
                        });
                    }
                }
                Ok(window_rows)
            })();
            match attempted {
                Ok(mut accepted) => rows.append(&mut accepted),
                Err(error) => *rejects.entry(format!("{error:#}")).or_default() += 1,
            }
        }
    }
    ensure!(rows.len() >= 1_000, "insufficient accepted research rows");
    rows.sort_by_key(|row| (row.window_start_ms, row.phase_ms, row.horizon_ms));
    let metrics = evaluate(&rows, &args.output)?;
    let models: Value = atomic_json::read(&args.output.join("models.json"))?;
    let thresholds: StateThresholds = serde_json::from_value(
        models["models"]
            .as_object()
            .and_then(|map| map.values().next())
            .context("missing fitted models")?["state_thresholds"]
            .clone(),
    )?;
    for row in &mut rows {
        row.state = classify_state(&row.state_input, &thresholds);
    }
    let mut dataset = BufWriter::new(File::create(args.output.join("dataset.jsonl"))?);
    for row in &rows {
        serde_json::to_writer(&mut dataset, row)?;
        dataset.write_all(b"\n")?;
    }
    dataset.flush()?;
    dataset.get_ref().sync_all()?;
    atomic_json::write_pretty_durable_new(&args.output.join("sources.json"), &sources)?;
    atomic_json::write_pretty_durable_new(
        &args.output.join("report.json"),
        &json!({
            "schema_version":"shock_response_exhaustion_research.v1",
            "status":"COMPLETE_EXPLORATORY","start":args.start,"end":args.end,"days":days,
            "aggregate_trades":aggregates,"dataset_rows":rows.len(),"independent_phase_observations":rows.len()/3,
            "rejections":rejects,"metrics":metrics,
            "dataset_sha256":hash_file(&args.output.join("dataset.jsonl"))?,
            "models_sha256":hash_file(&args.output.join("models.json"))?,
            "predictions_sha256":hash_file(&args.output.join("predictions.jsonl"))?,
            "source_tier":"binance_vision_event_time_reconstruction_not_exact_live",
            "research_only":true,"future_oos":false,"online_availability_verified":false,
            "actionable":false,"release_ready":false,
            "caveats":["bookDepth is aggregate range capacity, not L2 updates or cancellation/refresh evidence","historical event time does not prove live receive-time availability","fixed temporal holdout is retrospective research, not prospective Future OOS"]
        }),
    )?;
    Ok(())
}

fn main() -> Result<()> {
    let args = Args::parse();
    let guard = init_process_observability("shock-response-exhaustion")?;
    let module = guard.module(ModuleDescriptor::new(
        "shock-response-exhaustion",
        ObservabilityLayer::Research,
        "shock_response_exhaustion.v1",
        ModuleKind::ResearchTask,
    ));
    module.started();
    let result = run(&args);
    match &result {
        Ok(()) => module.health(
            HealthState::Healthy,
            "historical shock-response research complete",
        ),
        Err(error) => module.health(HealthState::Unavailable, format!("{error:#}")),
    }
    module.stopped();
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn depth_csv_requires_complete_monotonic_selected_bands() {
        let csv = "timestamp,percentage,depth,notional\n\
2026-06-18 00:00:04,-2.00,1,300\n\
2026-06-18 00:00:04,-1.00,1,200\n\
2026-06-18 00:00:04,-0.20,1,100\n\
2026-06-18 00:00:04,0.20,1,110\n\
2026-06-18 00:00:04,1.00,1,220\n\
2026-06-18 00:00:04,2.00,1,330\n";
        let rows = parse_depth_csv(csv).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].bid_notional, [100.0, 200.0, 300.0]);
        assert_eq!(rows[0].ask_notional, [110.0, 220.0, 330.0]);
    }
}
