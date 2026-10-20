//! Event-time historical reconstruction, not live receive-time OOS.
use crate::{
    fixed_joint_oos::FrozenJoint,
    historical_walkforward::RawWindow,
    raw_joint_model::{probability_metrics, sha, Evidence, Window},
    raw_path_model::PhaseRow,
    vision_m0_replay::pre_t0_volatility,
};
use anyhow::{ensure, Context, Result};
use serde_json::{json, Value};
use std::{collections::BTreeMap, fs::File, io::Write, path::Path};
use trading_core::historical_market::HistoricalAggTrade;
use trading_core::{
    path_structure_raw_v2::{
        PathStructureRawObservationV2 as Observation, PathStructureRawTrajectoryPointV2 as Point,
        PATH_STRUCTURE_RAW_COLLECTOR_PROTOCOL_V3, PATH_STRUCTURE_RAW_SCHEMA_V2,
    },
    raw_joint_probability::{fusion_features, logit, LogisticModel},
    raw_path_features::prefix_features,
};
use trading_infra::{
    historical_data::{cached_daily_archive, visit_agg_trades, visit_verified_csv, ArchiveKind},
    observability::{
        compute::{ComputeObserver, ComputeOperation, ComputeOutput},
        current_process_identity,
    },
    storage::{atomic_json, csv::parse_line},
};
#[derive(Default, Debug)]
struct SecondBin {
    buy: f64,
    sell: f64,
    count: usize,
    max: f64,
    last: Option<HistoricalAggTrade>,
    gap: bool,
}
fn add_trade(
    bins: &mut std::collections::BTreeMap<i64, SecondBin>,
    trade: HistoricalAggTrade,
    gap: bool,
) {
    let second = (trade.event_time_ms + 999) / 1000 * 1000;
    let b = bins.entry(second).or_default();
    let v = trade.notional();
    if trade.aggressive_buy {
        b.buy += v;
    } else {
        b.sell += v;
    }
    b.count += 1;
    b.max = b.max.max(v);
    b.gap |= gap;
    b.last = Some(trade);
}

fn latest(bins: &BTreeMap<i64, SecondBin>, second: i64) -> Result<&HistoricalAggTrade> {
    bins.range(..=second)
        .next_back()
        .and_then(|(_, b)| b.last.as_ref())
        .context("TRADE_HISTORY_MISSING")
}

fn reconstruct_prefix(
    bins: &BTreeMap<i64, SecondBin>,
    o: &Observation,
    build: &str,
) -> Result<Vec<Point>> {
    reconstruct_points(bins, o, build, 180)
}

fn reconstruct_points(
    bins: &BTreeMap<i64, SecondBin>,
    o: &Observation,
    build: &str,
    last_second: i64,
) -> Result<Vec<Point>> {
    let mut points = Vec::new();
    for i in 0..=last_second {
        let second = o.window_start_ms + i * 1000;
        let t = latest(bins, second)?;
        ensure!(second - t.event_time_ms <= 3000, "SECOND_TRADE_STALE");
        let b = bins.get(&second);
        ensure!(!b.is_some_and(|b| b.gap), "AGGREGATE_SEQUENCE_GAP");
        let p = Point {
            schema_version: PATH_STRUCTURE_RAW_SCHEMA_V2.into(),
            event_id: o.event_id.clone(),
            window_start_ms: o.window_start_ms,
            target_settlement_ms: o.target_settlement_ms,
            second_ms: second,
            as_of_ms: t.event_time_ms,
            reference_price: t.price,
            signed_distance_to_strike_bps: (t.price / o.strike_price - 1.0) * 10000.0,
            aggressive_buy_notional: b.map_or(0.0, |b| b.buy),
            aggressive_sell_notional: b.map_or(0.0, |b| b.sell),
            trade_count: b.map_or(0, |b| b.count),
            max_trade_notional: b.map_or(0.0, |b| b.max),
            source_age_ms: second - t.event_time_ms,
            sequence_continuous: true,
            valid: true,
            collector_protocol: PATH_STRUCTURE_RAW_COLLECTOR_PROTOCOL_V3.into(),
            collector_build_sha: build.into(),
            actionable: false,
        };
        p.validate()?;
        points.push(p);
    }
    Ok(points)
}

fn reconstruct_trajectory(
    bins: &BTreeMap<i64, SecondBin>,
    o: &Observation,
    build: &str,
) -> Result<Vec<Point>> {
    reconstruct_points(bins, o, build, 600)
}

fn raw_window_from_points(o: &Observation, points: &[Point], volatility: f64) -> Result<RawWindow> {
    ensure!(points.len() == 601, "complete second trajectory required");
    ensure!(
        volatility.is_finite() && volatility > 0.0,
        "invalid pre-T0 volatility"
    );
    ensure!(
        points[600].reference_price != o.strike_price,
        "FLAT_SETTLEMENT"
    );
    let excursion = |phase: usize| {
        let entry = points[phase].reference_price;
        let up = points[phase + 1..]
            .iter()
            .map(|p| (p.reference_price / entry - 1.0) * 10_000.0)
            .fold(0.0_f64, f64::max);
        let down = points[phase + 1..]
            .iter()
            .map(|p| (1.0 - p.reference_price / entry) * 10_000.0)
            .fold(0.0_f64, f64::max);
        (up, down)
    };
    let (m2_up_bps, m2_down_bps) = excursion(120);
    let (m3_up_bps, m3_down_bps) = excursion(180);
    Ok(RawWindow {
        event_id: o.event_id.clone(),
        window_start_ms: o.window_start_ms,
        target_settlement_ms: o.target_settlement_ms,
        m0_volatility_bps: volatility,
        m2_features: prefix_features(o, &points[..=120], 120)?,
        m3_features: prefix_features(o, &points[..=180], 180)?,
        m2_up_bps,
        m2_down_bps,
        m3_up_bps,
        m3_down_bps,
        actual_up: points[600].reference_price > o.strike_price,
    })
}

/// Immutable source-bound raw-window export. No frozen model is loaded here.
pub fn export_raw_windows(
    cache: &Path,
    start: chrono::NaiveDate,
    end: chrono::NaiveDate,
    output: &Path,
    allow_download: bool,
) -> Result<()> {
    ensure!(
        start <= end && (end - start).num_days() < 7,
        "raw export batch must contain 1..7 UTC days"
    );
    ensure!(!output.exists(), "immutable raw dataset output exists");
    use sha2::{Digest, Sha256};
    let build = format!(
        "{:x}",
        Sha256::digest(include_bytes!("historical_joint_replay.rs"))
    );
    let mut sources = Vec::new();
    let mut candles = BTreeMap::new();
    let mut bins = BTreeMap::new();
    let mut previous: Option<u64> = None;
    let mut aggregates = 0u64;
    let mut day = start.pred_opt().context("date underflow")?;
    while day <= end {
        let lower = day
            .and_hms_opt(0, 0, 0)
            .unwrap()
            .and_utc()
            .timestamp_millis();
        let k = cached_daily_archive(cache, "BTCUSDT", day, ArchiveKind::Kline1m, allow_download)?;
        visit_verified_csv(&k.path, 20_000_000, 4096, |line| {
            if line.starts_with("open_time,") {
                return Ok(());
            }
            let f = parse_line(line);
            ensure!(f.len() == 12, "invalid kline columns");
            let time: i64 = f[0].parse()?;
            let close_time: i64 = f[6].parse()?;
            let price: f64 = f[4].parse()?;
            ensure!(
                (lower..lower + 86_400_000).contains(&time)
                    && time % 60_000 == 0
                    && close_time == time + 59_999
                    && price.is_finite()
                    && price > 0.0,
                "invalid daily closed candle"
            );
            ensure!(
                candles.insert(close_time, price).is_none(),
                "duplicate candle"
            );
            Ok(())
        })?;
        sources.push(k);
        if day >= start {
            let a = cached_daily_archive(
                cache,
                "BTCUSDT",
                day,
                ArchiveKind::AggTrades,
                allow_download,
            )?;
            aggregates += visit_agg_trades(&a.path, |t| {
                ensure!(
                    (lower..lower + 86_400_000).contains(&t.event_time_ms),
                    "aggregate date mismatch"
                );
                ensure!(
                    previous.is_none_or(|id| t.aggregate_id > id),
                    "overlapping aggregate IDs"
                );
                let gap = previous.is_some_and(|id| t.aggregate_id != id + 1);
                previous = Some(t.aggregate_id);
                add_trade(&mut bins, t, gap);
                Ok(())
            })?;
            sources.push(a);
        }
        day = day.succ_opt().context("date overflow")?;
    }
    let candles: Vec<_> = candles.into_iter().collect();
    let begin = start
        .and_hms_opt(0, 0, 0)
        .unwrap()
        .and_utc()
        .timestamp_millis();
    let finish = end
        .succ_opt()
        .context("date overflow")?
        .and_hms_opt(0, 0, 0)
        .unwrap()
        .and_utc()
        .timestamp_millis();
    if let Some(parent) = output.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::create_dir(output)?;
    atomic_json::write_pretty_durable_new(&output.join("sources.json"), &sources)?;
    let mut dataset = File::create(output.join("windows.jsonl"))?;
    let mut rejections: BTreeMap<String, usize> = BTreeMap::new();
    let mut rows = 0usize;
    for t0 in (begin..finish).step_by(600_000) {
        let result = (|| -> Result<RawWindow> {
            ensure!(t0 + 600_000 < finish, "SETTLEMENT_BOUNDARY_ARCHIVE_MISSING");
            let first = latest(&bins, t0)?;
            ensure!(t0 - first.event_time_ms <= 2000, "T0_TRADE_STALE");
            let vol = pre_t0_volatility(&candles, t0)?;
            let o = Observation {
                schema_version: PATH_STRUCTURE_RAW_SCHEMA_V2.into(),
                event_id: format!("historical-raw:BTCUSDT:{t0}"),
                symbol: "BTCUSDT".into(),
                window_start_ms: t0,
                target_settlement_ms: t0 + 600_000,
                observation_time_ms: t0,
                strike_price: first.price,
                source_as_of_ms: first.event_time_ms,
                source_age_ms: t0 - first.event_time_ms,
                source_sequence_continuous: true,
                config_hash: "historical_raw_event_time.v1".into(),
                collector_protocol: PATH_STRUCTURE_RAW_COLLECTOR_PROTOCOL_V3.into(),
                collector_build_sha: build.clone(),
                actionable: false,
            };
            o.validate()?;
            let terminal = latest(&bins, t0 + 600_000)?;
            ensure!(
                t0 + 600_000 - terminal.event_time_ms <= 2000,
                "SETTLEMENT_TRADE_STALE"
            );
            raw_window_from_points(&o, &reconstruct_trajectory(&bins, &o, &build)?, vol)
        })();
        match result {
            Ok(row) => {
                serde_json::to_writer(&mut dataset, &row)?;
                dataset.write_all(b"\n")?;
                rows += 1;
            }
            Err(e) => *rejections.entry(e.to_string()).or_default() += 1,
        }
    }
    dataset.sync_all()?;
    atomic_json::write_pretty_durable_new(
        &output.join("report.json"),
        &json!({
            "schema_version":"historical_raw_windows.v1",
            "status":if rows == 0 {"NO_SCORABLE_WINDOWS"} else {"COMPLETE_RESEARCH_ONLY"},
            "start":start,"end":end,"potential_windows":(finish-begin)/600_000,
            "rows":rows,"aggregates":aggregates,"rejections":rejections,
            "dataset_sha256":sha(&output.join("windows.jsonl"))?,
            "source_tier":"public_archive_event_time_reconstruction",
            "online_availability_verified":false,"future_oos":false,"actionable":false,
            "training_cutoff_applied":false,
            "caveats":["This is a raw source-bound training dataset, not an OOF prediction or a trained model.",
                "Input features use only phase prefixes; path labels use later second-grid prices.",
                "No exchange receive time, wall lifecycle, or fills are reconstructed."]
        }),
    )?;
    Ok(())
}

/// Frozen replay over daily public archives. Event-time reconstruction only.
pub fn run(
    cache: &Path,
    start: chrono::NaiveDate,
    end: chrono::NaiveDate,
    artifact: &Path,
    candidate: Option<&Path>,
    output: &Path,
    allow_download: bool,
) -> Result<()> {
    ensure!(
        start <= end && (end - start).num_days() < 7,
        "replay batch must contain 1..7 UTC days; split larger ranges into bounded batches"
    );
    ensure!(!output.exists(), "immutable replay output exists");
    let joint = FrozenJoint::load(artifact)?;
    let artifact_sha = sha(artifact)?;
    let candidate_sha = candidate.map(sha).transpose()?;
    // Distinct modules prevent DEBUG summaries from different stages sampling
    // each other out, and avoid sharing the outer Research lifecycle identity.
    let make_observer = |module: &str| {
        current_process_identity()
            .map(|identity| ComputeObserver::new(identity, module, env!("CARGO_PKG_VERSION")))
    };
    let ingest_observer = make_observer("historical-archive-ingest");
    let replay_observer = make_observer("historical-feature-inference");
    let evaluation_observer = make_observer("historical-evaluate-persist");
    use sha2::{Digest, Sha256};
    let mut digest = Sha256::new();
    digest.update(include_bytes!("historical_joint_replay.rs"));
    digest.update(include_bytes!(
        "../../trading-core/src/raw_path_features.rs"
    ));
    let build = format!("{:x}", digest.finalize());
    let mut sources = Vec::new();
    let mut candles = BTreeMap::new();
    let mut bins = BTreeMap::new();
    let mut previous: Option<u64> = None;
    let mut aggregates = 0;
    let mut day = start.pred_opt().context("date underflow")?;
    while day <= end {
        let stage = ingest_observer.as_ref().map(|o| {
            o.begin(
                ComputeOperation::new("history.archive_ingest")
                    .with_dataset_id(format!("BTCUSDT:{day}"))
                    .with_protocol_version("public_archive_event_time.v1"),
            )
        });
        let k = cached_daily_archive(cache, "BTCUSDT", day, ArchiveKind::Kline1m, allow_download)?;
        let lower = day
            .and_hms_opt(0, 0, 0)
            .unwrap()
            .and_utc()
            .timestamp_millis();
        visit_verified_csv(&k.path, 20_000_000, 4096, |line| {
            if line.starts_with("open_time,") {
                return Ok(());
            }
            let f = parse_line(line);
            ensure!(f.len() == 12, "invalid kline columns");
            let time: i64 = f[0].parse()?;
            let close_time: i64 = f[6].parse()?;
            let price: f64 = f[4].parse()?;
            ensure!(
                (lower..lower + 86400000).contains(&time)
                    && time % 60000 == 0
                    && close_time == time + 59999
                    && price.is_finite()
                    && price > 0.0,
                "invalid daily closed candle"
            );
            ensure!(
                candles.insert(close_time, price).is_none(),
                "duplicate candle"
            );
            Ok(())
        })?;
        sources.push(k);
        if day >= start {
            let a = cached_daily_archive(
                cache,
                "BTCUSDT",
                day,
                ArchiveKind::AggTrades,
                allow_download,
            )?;
            aggregates += visit_agg_trades(&a.path, |t| {
                ensure!(
                    (lower..lower + 86400000).contains(&t.event_time_ms),
                    "aggregate date mismatch"
                );
                ensure!(
                    previous.is_none_or(|id| t.aggregate_id > id),
                    "overlapping archive identities"
                );
                let gap = previous.is_some_and(|id| t.aggregate_id != id + 1);
                previous = Some(t.aggregate_id);
                add_trade(&mut bins, t, gap);
                Ok(())
            })?;
            sources.push(a);
        }
        if let Some(stage) = stage {
            stage.complete(ComputeOutput::new("historical_archive_ingest.v1"));
        }
        day = day.succ_opt().context("date overflow")?;
    }
    let candles: Vec<_> = candles.into_iter().collect();
    let candidate_model = if let Some(file) = candidate {
        let v: Value = atomic_json::read(file)?;
        ensure!(
            v["source_model_sha256"].as_str() == Some(artifact_sha.as_str()),
            "candidate belongs to another frozen base artifact"
        );
        ensure!(
            v["schema_version"] == "interaction_only_candidate.v1"
                && v["actionable"] == false
                && v["release_ready"] == false,
            "invalid candidate contract"
        );
        let m: LogisticModel = serde_json::from_value(v["model"].clone())?;
        m.validate()?;
        let full = trading_core::raw_joint_probability::fusion_feature_names(true);
        let expected: Vec<_> = full[..2].iter().chain(&full[11..]).cloned().collect();
        ensure!(
            m.feature_names == expected,
            "candidate feature order mismatch"
        );
        Some((
            m,
            v["trained_through_ms"]
                .as_i64()
                .context("candidate cutoff absent")?,
        ))
    } else {
        None
    };
    let cutoff = joint
        .cutoff()
        .max(candidate_model.as_ref().map_or(0, |(_, t)| *t));
    if let Some(parent) = output.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent)?;
    }
    // Atomic ownership claim: two runs cannot share or overwrite a result directory.
    std::fs::create_dir(output)?;
    atomic_json::write_pretty_durable_new(&output.join("sources.json"), &sources)?;
    let mut predictions = File::create(output.join("predictions.jsonl"))?;
    let begin = start
        .and_hms_opt(0, 0, 0)
        .unwrap()
        .and_utc()
        .timestamp_millis();
    let finish = end
        .succ_opt()
        .context("date overflow")?
        .and_hms_opt(0, 0, 0)
        .unwrap()
        .and_utc()
        .timestamp_millis();
    let mut rows = Vec::new();
    let mut probabilities: BTreeMap<String, Vec<f64>> = BTreeMap::new();
    let mut rejections: BTreeMap<String, usize> = BTreeMap::new();
    let replay_stage = replay_observer.as_ref().map(|o| {
        o.begin(
            ComputeOperation::new("history.feature_inference")
                .with_model_id(artifact_sha.clone())
                .with_build_sha(build.clone()),
        )
    });
    for t0 in (begin..finish).step_by(600000) {
        let result = (|| -> Result<(Evidence, Value)> {
            ensure!(t0 > cutoff, "WINDOW_BEFORE_FROZEN_MODEL_CUTOFF");
            // Daily archives are [day_start,next_day_start). The inclusive final
            // settlement tick requires the next day's archive; never assume absent.
            ensure!(t0 + 600000 < finish, "SETTLEMENT_BOUNDARY_ARCHIVE_MISSING");
            let first = latest(&bins, t0)?;
            ensure!(t0 - first.event_time_ms <= 2000, "T0_TRADE_STALE");
            let vol = pre_t0_volatility(&candles, t0)?;
            let o = Observation {
                schema_version: PATH_STRUCTURE_RAW_SCHEMA_V2.into(),
                event_id: format!("historical-joint:BTCUSDT:{t0}"),
                symbol: "BTCUSDT".into(),
                window_start_ms: t0,
                target_settlement_ms: t0 + 600000,
                observation_time_ms: t0,
                strike_price: first.price,
                source_as_of_ms: first.event_time_ms,
                source_age_ms: t0 - first.event_time_ms,
                source_sequence_continuous: true,
                config_hash: "historical_joint_event_time.v1".into(),
                collector_protocol: PATH_STRUCTURE_RAW_COLLECTOR_PROTOCOL_V3.into(),
                collector_build_sha: build.clone(),
                actionable: false,
            };
            o.validate()?;
            let points = reconstruct_prefix(&bins, &o, &build)?;
            let terminal = latest(&bins, t0 + 600000)?;
            ensure!(
                t0 + 600000 - terminal.event_time_ms <= 2000,
                "SETTLEMENT_TRADE_STALE"
            );
            ensure!(terminal.price != first.price, "FLAT_SETTLEMENT");
            let phase = |seconds: i64| -> Result<PhaseRow> {
                Ok(PhaseRow {
                    event_id: o.event_id.clone(),
                    window_start_ms: t0,
                    target_settlement_ms: t0 + 600000,
                    elapsed_seconds: seconds,
                    collector_protocol: PATH_STRUCTURE_RAW_COLLECTOR_PROTOCOL_V3.into(),
                    collector_build_sha: build.clone(),
                    features: prefix_features(&o, &points[..=seconds as usize], seconds)?,
                    up_bps: 0.0,
                    down_bps: 0.0,
                    actionable: false,
                })
            };
            let w = Window {
                event_id: o.event_id.clone(),
                m2: phase(120)?,
                m3: phase(180)?,
                actual_up: terminal.price > first.price,
            };
            let e = joint.path.evidence(&joint.m2, &joint.m3, &w, vol)?;
            let mut p = json!({"fixed_m2":e.p2,"fixed_m3":e.p3,"no_path":joint.models[0].predict(&[logit(e.p2)?,logit(e.p3)?])?,"additive_path":joint.models[1].predict(&fusion_features(e.p2,e.p3,&e.path,false)?)?,"interactive_path":joint.models[2].predict(&fusion_features(e.p2,e.p3,&e.path,true)?)?});
            if let Some((m, _)) = &candidate_model {
                let full = fusion_features(e.p2, e.p3, &e.path, true)?;
                let x: Vec<_> = full[..2].iter().chain(&full[11..]).copied().collect();
                p["interaction_only"] = json!(m.predict(&x)?);
            }
            Ok((
                e.clone(),
                json!({"schema_version":"historical_joint_prediction.v1","source_tier":"public_archive_event_time_reconstruction","online_availability_verified":false,"evidence":e,"m0_volatility_bps":vol,"m2_features":w.m2.features,"m3_features":w.m3.features,"strike":first.price,"strike_event_time_ms":first.event_time_ms,"settlement":terminal.price,"settlement_event_time_ms":terminal.event_time_ms,"probabilities":p,"actionable":false}),
            ))
        })();
        match result {
            Ok((e, v)) => {
                for (name, p) in v["probabilities"]
                    .as_object()
                    .context("probabilities absent")?
                {
                    probabilities
                        .entry(name.clone())
                        .or_default()
                        .push(p.as_f64().context("probability malformed")?);
                }
                serde_json::to_writer(&mut predictions, &v)?;
                predictions.write_all(b"\n")?;
                rows.push(e);
            }
            Err(e) => {
                *rejections.entry(e.to_string()).or_default() += 1;
            }
        }
    }
    predictions.sync_all()?;
    if let Some(stage) = replay_stage {
        stage.complete(ComputeOutput::new("historical_joint_predictions.v1"));
    }
    let evaluation_stage = evaluation_observer.as_ref().map(|o| {
        o.begin(
            ComputeOperation::new("history.evaluate_persist")
                .with_dataset_id(output.display().to_string()),
        )
    });
    let mut metrics = BTreeMap::new();
    for (name, p) in probabilities {
        metrics.insert(name, probability_metrics(&rows, &p)?);
    }
    ensure!(
        sha(artifact)? == artifact_sha && candidate.map(sha).transpose()? == candidate_sha,
        "frozen artifact changed during replay"
    );
    atomic_json::write_pretty_durable_new(
        &output.join("report.json"),
        &json!({"schema_version":"historical_joint_replay.v1","status":if rows.is_empty(){"NO_SCORABLE_WINDOWS"}else{"COMPLETE_RESEARCH_ONLY"},"start":start,"end":end,"potential_windows":(finish-begin)/600000,"scored_windows":rows.len(),"aggregates":aggregates,"rejections":rejections,"metrics":metrics,"artifact_sha256":sha(artifact)?,"candidate_sha256":candidate.map(sha).transpose()?,"replay_build_sha256":build,"prediction_sha256":sha(&output.join("predictions.jsonl"))?,"source_tier":"public_archive_event_time_reconstruction","future_oos":false,"online_availability_verified":false,"calibrated":false,"actionable":false,"release_ready":false,"count_contract":"one aggTrade record counts as one; maximum notional is aggregate price*quantity","time_contract":"flow (second-1000,second]; price last event<=second; stale limits T0/settlement 2s and prefix 3s","caveats":["No receive-time or online late-arrival evidence; sequence gaps are archive identity gaps, not live disconnects.","Neither wall lifecycle nor fills/fees reconstructed.","Post-prediction settlement stale/tie exclusions can bias scored subset; rejections disclosed.","Frozen model cutoff respected, but inspected periods and architecture changes remain exploratory, not prospective OOS."]}),
    )?;
    if let Some(stage) = evaluation_stage {
        stage.complete(ComputeOutput::new("historical_joint_report.v1"));
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn full_trajectory_uses_only_each_second_history() {
        let mut bins = BTreeMap::new();
        let build = "a".repeat(64);
        let o = Observation {
            schema_version: PATH_STRUCTURE_RAW_SCHEMA_V2.into(),
            event_id: "full-test".into(),
            symbol: "BTCUSDT".into(),
            window_start_ms: 600_000,
            target_settlement_ms: 1_200_000,
            observation_time_ms: 600_000,
            strike_price: 100.0,
            source_as_of_ms: 600_000,
            source_age_ms: 0,
            source_sequence_continuous: true,
            config_hash: "test".into(),
            collector_protocol: PATH_STRUCTURE_RAW_COLLECTOR_PROTOCOL_V3.into(),
            collector_build_sha: build.clone(),
            actionable: false,
        };
        for i in 0..=600 {
            add_trade(
                &mut bins,
                HistoricalAggTrade {
                    aggregate_id: i + 1,
                    price: if i > 180 { 102.0 } else { 100.0 },
                    quantity: 1.0,
                    first_trade_id: i + 1,
                    last_trade_id: i + 1,
                    event_time_ms: 600_000 + i as i64 * 1000,
                    aggressive_buy: true,
                },
                false,
            );
        }
        let points = reconstruct_trajectory(&bins, &o, &build).unwrap();
        assert_eq!(points.len(), 601);
        assert_eq!(points[180].reference_price, 100.0);
        assert_eq!(points[181].reference_price, 102.0);
        assert_eq!(points[600].reference_price, 102.0);
        let raw = raw_window_from_points(&o, &points, 10.0).unwrap();
        assert_eq!(raw.m2_features.len(), 20);
        assert_eq!(raw.m3_features.len(), 20);
        assert!(raw.m2_up_bps > 190.0);
        assert_eq!(raw.m2_down_bps, 0.0);
        assert!(raw.actual_up);
    }
    #[test]
    fn future_trade_cannot_change_prefix_and_staleness_is_rejected() {
        let mut bins = BTreeMap::new();
        let build = "a".repeat(64);
        let o = Observation {
            schema_version: PATH_STRUCTURE_RAW_SCHEMA_V2.into(),
            event_id: "test".into(),
            symbol: "BTCUSDT".into(),
            window_start_ms: 600000,
            target_settlement_ms: 1200000,
            observation_time_ms: 600000,
            strike_price: 100.0,
            source_as_of_ms: 600000,
            source_age_ms: 0,
            source_sequence_continuous: true,
            config_hash: "test".into(),
            collector_protocol: PATH_STRUCTURE_RAW_COLLECTOR_PROTOCOL_V3.into(),
            collector_build_sha: build.clone(),
            actionable: false,
        };
        for i in 0..=180 {
            add_trade(
                &mut bins,
                HistoricalAggTrade {
                    aggregate_id: i + 1,
                    price: 100.0,
                    quantity: 1.0,
                    first_trade_id: i + 1,
                    last_trade_id: i + 1,
                    event_time_ms: 600000 + i as i64 * 1000,
                    aggressive_buy: true,
                },
                false,
            );
        }
        let before =
            prefix_features(&o, &reconstruct_prefix(&bins, &o, &build).unwrap(), 180).unwrap();
        add_trade(
            &mut bins,
            HistoricalAggTrade {
                aggregate_id: 999,
                price: 1000.0,
                quantity: 999.0,
                first_trade_id: 999,
                last_trade_id: 999,
                event_time_ms: 780001,
                aggressive_buy: false,
            },
            false,
        );
        let after =
            prefix_features(&o, &reconstruct_prefix(&bins, &o, &build).unwrap(), 180).unwrap();
        assert_eq!(before, after);
        for second in 700000..=704000 {
            bins.remove(&second);
        }
        assert!(reconstruct_prefix(&bins, &o, &build).is_err());
    }
    #[test]
    fn bins_use_right_closed_intervals_and_aggregate_counts() {
        let mut bins = std::collections::BTreeMap::new();
        for (id, time, buy) in [(1, 1000, true), (2, 1001, false)] {
            add_trade(
                &mut bins,
                HistoricalAggTrade {
                    aggregate_id: id,
                    price: 100.0,
                    quantity: 2.0,
                    first_trade_id: 10,
                    last_trade_id: 20,
                    event_time_ms: time,
                    aggressive_buy: buy,
                },
                false,
            );
        }
        assert_eq!(bins[&1000].count, 1);
        assert_eq!(bins[&1000].buy, 200.0);
        assert_eq!(bins[&2000].sell, 200.0);
        assert_eq!(bins[&2000].max, 200.0);
    }
}
