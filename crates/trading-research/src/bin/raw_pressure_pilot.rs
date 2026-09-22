use anyhow::{Context, Result, ensure};
use clap::Parser;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::File,
    io::{BufRead, BufReader, Write},
    path::{Path, PathBuf},
};
use trading_core::path_structure_raw_v2::PathStructureRawTrajectoryPointV2 as Point;
use trading_infra::{
    observability::{
        HealthState, ModuleDescriptor, ModuleKind, ObservabilityLayer, init_process_observability,
    },
    storage::{atomic_json, csv},
};
use trading_research::raw_joint_model::sha;

fn number(v: &Value, key: &str) -> f64 {
    v[key].as_f64().expect("validated numeric field")
}

fn classify(p: &[Point]) -> Option<Value> {
    let direction = p[180].signed_distance_to_strike_bps.signum();
    if p[180].signed_distance_to_strike_bps == 0.0 {
        return None;
    }
    let pressure = |rows: &[Point]| {
        let buy: f64 = rows.iter().map(|x| x.aggressive_buy_notional).sum();
        let sell: f64 = rows.iter().map(|x| x.aggressive_sell_notional).sum();
        (direction * (buy - sell), buy + sell)
    };
    let (net0, total0) = pressure(&p[121..151]);
    let (net1, total1) = pressure(&p[151..181]);
    let r0 = direction * (p[150].reference_price / p[120].reference_price - 1.0) * 10000.0;
    let r1 = direction * (p[180].reference_price / p[150].reference_price - 1.0) * 10000.0;
    if net0 <= 0.0 || net1 <= net0 || total0 <= 0.0 || total1 <= 0.0 || r0 <= 0.0 {
        return None;
    }
    Some(
        json!({"direction":direction as i32,"group":if r1>=r0 {"enhanced"} else {"decayed"},"previous_return_bps":r0,"recent_return_bps":r1,"pressure_growth_log":(net1/net0).ln(),"recent_imbalance":net1/total1}),
    )
}

fn outcomes(p: &[Point], direction: f64, vol: f64) -> Value {
    let signed: Vec<f64> = p[181..]
        .iter()
        .map(|x| direction * (x.reference_price / p[180].reference_price - 1.0) * 10000.0)
        .collect();
    let risk = signed.iter().position(|x| *x <= -vol);
    let target = signed.iter().position(|x| *x >= vol);
    let timeout = risk.is_none() && target.is_none();
    let risk_first = risk.is_some_and(|r| target.is_none_or(|t| r < t));
    let mae = (-signed.iter().copied().fold(f64::INFINITY, f64::min)).max(0.0);
    json!({"mae_bps":mae,"mfe_bps":signed.iter().copied().fold(0.0,f64::max),"mae_scaled":mae/vol,"terminal_against_entry":i32::from(*signed.last().unwrap()<0.0),"terminal_crossed_t0":i32::from(direction*p[600].signed_distance_to_strike_bps<0.0),"risk_first":i32::from(risk_first),"target_first":i32::from(!timeout && !risk_first),"timeout":i32::from(timeout)})
}

fn matched(rows: &[Value]) -> Vec<(&Value, &Value)> {
    let enhanced: Vec<_> = rows.iter().filter(|r| r["group"] == "enhanced").collect();
    let mut decayed: Vec<_> = rows.iter().filter(|r| r["group"] == "decayed").collect();
    decayed.sort_by_key(|r| r["start"].as_i64().unwrap());
    let mut used = BTreeSet::new();
    let mut pairs = Vec::new();
    for a in decayed {
        let mut candidates = Vec::new();
        for b in &enhanced {
            if used.contains(b["event_id"].as_str().unwrap())
                || a["direction"] != b["direction"]
                || a["build"] != b["build"]
            {
                continue;
            }
            let differences = [
                (number(a, "volatility") / number(b, "volatility"))
                    .ln()
                    .abs(),
                (number(a, "position_scaled") - number(b, "position_scaled")).abs(),
                (number(a, "previous_return_scaled") - number(b, "previous_return_scaled")).abs(),
                (number(a, "recent_imbalance") - number(b, "recent_imbalance")).abs(),
            ];
            let calipers = [0.35, 0.5, 0.5, 0.25];
            if differences.iter().zip(calipers).all(|(d, c)| *d <= c) {
                let distance: f64 = differences
                    .iter()
                    .zip(calipers)
                    .map(|(d, c)| (d / c).powi(2))
                    .sum();
                candidates.push((distance, b["event_id"].as_str().unwrap(), *b));
            }
        }
        candidates.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(b.1)));
        if let Some((_, id, b)) = candidates.first() {
            used.insert((*id).to_owned());
            pairs.push((a, *b));
        }
    }
    pairs
}

const METRICS: [&str; 7] = [
    "mae_bps",
    "mae_scaled",
    "terminal_against_entry",
    "terminal_crossed_t0",
    "risk_first",
    "target_first",
    "timeout",
];
fn mean(rows: &[&Value], key: &str) -> Option<f64> {
    (!rows.is_empty()).then(|| rows.iter().map(|r| number(r, key)).sum::<f64>() / rows.len() as f64)
}
fn summarize(rows: &[&Value]) -> Value {
    let mut result = json!({"windows":rows.len()});
    for key in METRICS {
        result[key] = json!(mean(rows, key));
    }
    result
}
fn count(map: &mut BTreeMap<String, usize>, key: &str) {
    *map.entry(key.to_owned()).or_default() += 1;
}

fn analyze(source: &Path) -> Result<Value> {
    let manifest: Value = atomic_json::read(&source.join("manifest.json"))?;
    let dataset_sha = sha(&source.join("dataset.jsonl"))?;
    ensure!(
        manifest["artifact_hashes"]["dataset.jsonl"] == dataset_sha,
        "dataset hash mismatch"
    );
    let trajectory_path = source.join("sources/path_structure_raw_trajectories_v2.csv");
    let trajectory_sha = sha(&trajectory_path)?;
    ensure!(
        manifest["source_hashes"]["path_structure_raw_trajectories_v2.csv"]["sha256"]
            == trajectory_sha,
        "trajectory hash mismatch"
    );
    let windows: Vec<Value> = BufReader::new(File::open(source.join("dataset.jsonl"))?)
        .lines()
        .map(|l| Ok(serde_json::from_str(&l?)?))
        .collect::<Result<_>>()?;
    let ids: BTreeSet<_> = windows
        .iter()
        .map(|w| w["event_id"].as_str().context("missing event_id"))
        .collect::<Result<_>>()?;
    ensure!(ids.len() == windows.len(), "duplicate dataset windows");
    let mut grids: BTreeMap<String, BTreeMap<i64, Point>> = BTreeMap::new();
    let mut duplicates = 0;
    let mut conflicts = 0;
    for line in BufReader::new(File::open(trajectory_path)?).lines().skip(1) {
        let fields = csv::parse_line(&line?);
        ensure!(fields.len() == 4, "malformed trajectory CSV row");
        if !ids.contains(fields[1].as_str()) {
            continue;
        }
        let p: Point = serde_json::from_str(&fields[3])?;
        ensure!(p.event_id == fields[1], "trajectory identity mismatch");
        let second = (p.second_ms - p.window_start_ms) / 1000;
        let grid = grids.entry(p.event_id.clone()).or_default();
        if let Some(old) = grid.get(&second) {
            duplicates += 1;
            conflicts += usize::from(serde_json::to_value(old)? != serde_json::to_value(&p)?);
        }
        grid.insert(second, p);
    }
    ensure!(conflicts == 0, "conflicting duplicate trajectory points");
    let mut rejects = BTreeMap::new();
    let mut records = Vec::new();
    let mut splits = BTreeMap::new();
    for w in &windows {
        count(&mut splits, w["split"].as_str().context("missing split")?);
        let grid = grids
            .remove(w["event_id"].as_str().unwrap())
            .unwrap_or_default();
        if grid.len() != 601 || !grid.keys().copied().eq(0..601) {
            count(&mut rejects, "incomplete_grid");
            continue;
        }
        let p: Vec<_> = grid.into_values().collect();
        if !p.iter().all(|x| x.valid && x.sequence_continuous) {
            count(&mut rejects, "invalid_or_discontinuous");
            continue;
        }
        ensure!(
            p.iter().all(|x| x.reference_price.is_finite()
                && x.reference_price > 0.0
                && x.aggressive_buy_notional.is_finite()
                && x.aggressive_sell_notional.is_finite()),
            "nonfinite trajectory"
        );
        let Some(mut row) = classify(&p) else {
            count(
                &mut rejects,
                "not_pressure_enhancing_or_previous_push_positive",
            );
            continue;
        };
        let m3 = &w["m3"];
        let vol = m3["features"][3].as_f64().context("missing volatility")?;
        if !vol.is_finite() || vol <= 0.0 {
            count(&mut rejects, "invalid_volatility");
            continue;
        }
        let position = m3["features"][0].as_f64().context("missing position")?;
        ensure!(
            (position - p[180].signed_distance_to_strike_bps).abs() < 1e-8,
            "phase feature mismatch"
        );
        let up = p[181..]
            .iter()
            .map(|x| (x.reference_price / p[180].reference_price - 1.0) * 10000.0)
            .fold(0.0, f64::max);
        let down = p[181..]
            .iter()
            .map(|x| (1.0 - x.reference_price / p[180].reference_price) * 10000.0)
            .fold(0.0, f64::max);
        ensure!(
            (up - number(m3, "up_bps")).abs() < 1e-7
                && (down - number(m3, "down_bps")).abs() < 1e-7,
            "future label mismatch"
        );
        let future = outcomes(&p, number(&row, "direction"), vol);
        row.as_object_mut()
            .unwrap()
            .extend(future.as_object().unwrap().clone());
        row["event_id"] = w["event_id"].clone();
        row["split"] = w["split"].clone();
        row["start"] = m3["window_start_ms"].clone();
        row["build"] = json!([m3["collector_protocol"], m3["collector_build_sha"]]);
        row["volatility"] = json!(vol);
        row["position_scaled"] = json!(position.abs() / vol);
        row["previous_return_scaled"] = json!(number(&row, "previous_return_bps") / vol);
        records.push(row);
    }
    let mut results = json!({});
    for split in ["train", "validation", "test"] {
        let selected: Vec<_> = records
            .iter()
            .filter(|r| r["split"] == split)
            .cloned()
            .collect();
        let pairs = matched(&selected);
        let a: Vec<_> = pairs.iter().map(|p| p.0).collect();
        let b: Vec<_> = pairs.iter().map(|p| p.1).collect();
        let mut eligible = BTreeMap::new();
        let mut days = BTreeMap::new();
        for r in &selected {
            count(&mut eligible, r["group"].as_str().unwrap());
        }
        let mut cross_day = 0;
        for (x, y) in &pairs {
            let day = x["start"].as_i64().unwrap() / 86400000;
            count(&mut days, &day.to_string());
            cross_day += usize::from(day != y["start"].as_i64().unwrap() / 86400000);
        }
        let mut difference = json!({});
        let mut intervals = json!({});
        for key in &METRICS[..5] {
            difference[*key] = json!(mean(&a, key).zip(mean(&b, key)).map(|(a, b)| a - b));
            intervals[*key] = Value::Null;
        }
        results[split] = json!({"eligible":eligible,"matched_pairs":pairs.len(),"decayed":summarize(&a),"enhanced":summarize(&b),"difference_decayed_minus_enhanced":difference,"day_block_bootstrap_95_intervals":intervals,"interval_status":"not_estimated; sparse/cross-day pairs are descriptive only","daily_pair_counts":days,"cross_day_pairs":cross_day,"pairs":pairs.iter().map(|(x,y)| json!({"decayed":x["event_id"],"enhanced":y["event_id"]})).collect::<Vec<_>>()});
    }
    Ok(
        json!({"schema_version":"raw_pressure_pilot.v1","implementation":"rust","research_only":true,"actionable":false,"source":source,"dataset_sha256":dataset_sha,"trajectory_sha256":trajectory_sha,"dataset_windows":windows.len(),"splits":splits,"duplicate_points":duplicates,"conflicting_points":conflicts,"rejections":rejects,"eligible_windows":records.len(),"results":results,"records":records,"definition":{"phase_seconds":180,"prior_pressure_seconds":[121,150],"recent_pressure_seconds":[151,180],"pressure":"same-direction net aggressive notional; prior positive, recent greater","response":"prior aligned return positive; recent >= prior: enhanced; otherwise decayed","calipers":[0.35,0.5,0.5,0.25],"matching":"same split/build/direction; greedy chronological decayed, without replacement","outcomes":"181..600 second grid; symmetric +/- current prefix volatility barriers"},"caveats":["Descriptive comparison, not causal proof or executable trading backtest.","Previously researched frozen dataset, not pristine prospective OOS.","No order-book features; trade pressure and price response proxies only.","Second grid cannot establish subsecond crossing order; no fees/slippage/margin modeling.","Legacy collector provenance, selection bias and unmatched confounders remain.","Bootstrap intervals not estimated in Rust pilot; sparse/cross-day matches cannot support significance claims."]}),
    )
}

#[derive(Parser)]
struct Args {
    #[arg(long)]
    source: PathBuf,
    #[arg(long)]
    output: PathBuf,
}
fn main() -> Result<()> {
    let args = Args::parse();
    ensure!(
        !args.output.starts_with(&args.source),
        "output must not modify the frozen source directory"
    );
    let observability = init_process_observability("raw-pressure-pilot")?;
    let module = observability.module(ModuleDescriptor::new(
        "raw-pressure-pilot",
        ObservabilityLayer::Research,
        "raw_pressure_pilot.v1",
        ModuleKind::ResearchTask,
    ));
    module.started();
    let report = match analyze(&args.source) {
        Ok(report) => report,
        Err(error) => {
            module.health(HealthState::Unavailable, format!("{error:#}"));
            module.stopped();
            return Err(error);
        }
    };
    module.health(
        HealthState::Healthy,
        "frozen hashes and research comparison verified",
    );
    std::fs::create_dir_all(args.output.parent().context("output parent missing")?)?;
    atomic_json::write_pretty_durable_new(&args.output, &report)?;
    module.stopped();
    writeln!(
        std::io::stdout(),
        "Rust RAW研究：{}窗口，{}符合条件；匹配 train={} / validation={} / test={}；仅描述比较，不代表交易优势。报告：{}",
        report["dataset_windows"],
        report["eligible_windows"],
        report["results"]["train"]["matched_pairs"],
        report["results"]["validation"]["matched_pairs"],
        report["results"]["test"]["matched_pairs"],
        args.output.display()
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> Vec<Point> {
        (0..601)
            .map(|second| {
                serde_json::from_value(json!({
                    "schema_version":"path_structure_raw.v2","event_id":"fixture",
                    "window_start_ms":0,"target_settlement_ms":600000,
                    "second_ms":second*1000,"as_of_ms":second*1000,
                    "reference_price":100.0,"signed_distance_to_strike_bps":1.0,
                    "aggressive_buy_notional":1.0,"aggressive_sell_notional":0.0,
                    "trade_count":1,"max_trade_notional":1.0,"source_age_ms":0,
                    "sequence_continuous":true,"valid":true,"actionable":false
                }))
                .unwrap()
            })
            .collect()
    }

    #[test]
    fn classification_uses_only_observed_prefix() {
        let mut p = fixture();
        p[150].reference_price = 101.0;
        p[180].reference_price = 101.5;
        for point in &mut p[151..181] {
            point.aggressive_buy_notional = 2.0;
        }
        assert_eq!(classify(&p).unwrap()["group"], "decayed");
        p[180].reference_price = 103.0;
        let before = classify(&p).unwrap();
        assert_eq!(before["group"], "enhanced");
        p[400].reference_price = 0.01;
        assert_eq!(classify(&p).unwrap(), before);
    }

    #[test]
    fn barrier_order_is_directional_and_timeout_explicit() {
        let mut p = fixture();
        p[180].reference_price = 103.0;
        p[181].reference_price = 104.0;
        p[182].reference_price = 90.0;
        assert_eq!(outcomes(&p, 1.0, 5.0)["target_first"], 1);
        assert_eq!(outcomes(&p, -1.0, 5.0)["risk_first"], 1);
        assert_eq!(outcomes(&fixture(), 1.0, 5.0)["timeout"], 1);
    }

    #[test]
    #[ignore = "local frozen 496MB research artifact parity; run explicitly"]
    fn frozen_raw_experiment_matches_the_preserved_reference() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let actual = analyze(&root.join("artifacts/research_runs/raw_path_rust_v1_20260917_02"))
            .expect("Rust experiment should run");
        let expected: Value = trading_infra::storage::atomic_json::read(
            &root.join("artifacts/research_runs/raw_pressure_pilot_20260918_01/report.json"),
        )
        .unwrap();
        for key in [
            "dataset_windows",
            "splits",
            "duplicate_points",
            "conflicting_points",
            "rejections",
            "eligible_windows",
        ] {
            assert_eq!(actual[key], expected[key], "{key}");
        }
        for split in ["train", "validation", "test"] {
            let a = &actual["results"][split];
            let b = &expected["results"][split];
            assert_eq!(a["pairs"], b["pairs"], "matched IDs {split}");
            assert_eq!(a["matched_pairs"], b["matched_pairs"]);
            for group in ["enhanced", "decayed"] {
                for key in [
                    "mae_bps",
                    "mae_scaled",
                    "terminal_against_entry",
                    "terminal_crossed_t0",
                    "risk_first",
                    "target_first",
                    "timeout",
                ] {
                    assert!(
                        (a[group][key].as_f64().unwrap() - b[group][key].as_f64().unwrap()).abs()
                            < 1e-10,
                        "{split}/{group}/{key}"
                    );
                }
            }
        }
    }
}
