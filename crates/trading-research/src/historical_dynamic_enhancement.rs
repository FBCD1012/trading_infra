//! Offline, event-time reconstruction. Aggregate range depth is NOT wall lifecycle.
use crate::{
    dynamic_wall_gate::{DynamicGate, GateRow},
    dynamic_wall_training::IsotonicCalibration,
    joint_microstructure_rebuild::model::Model,
};
use anyhow::{ensure, Context, Result};
use chrono::{NaiveDate, NaiveDateTime};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::Write,
    path::Path,
};
use trading_core::probability_metrics::{
    binary_log_loss, optional_binary_auc, probability_diagnostics, BinaryForecastObservation,
    ProbabilityMetricPolicy,
};
use trading_infra::{
    archive::{hash_file, read_verified_csv_zip},
    storage::{atomic_json, csv::parse_line},
};

const DAY: i64 = 86_400_000;
const WIDTH: usize = 103;
const CONTEXT: usize = 22;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DepthPoint {
    pub time_ms: i64,
    pub bid: [f64; 3],
    pub ask: [f64; 3],
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RangeFeatures {
    pub values: Vec<f64>,
    pub observed_at_ms: [i64; 3],
}

pub fn parse_depth(csv: &str) -> Result<Vec<DepthPoint>> {
    let (points, rejected) = parse_depth_audited(csv)?;
    ensure!(rejected.is_empty(), "DEPTH_INVALID_SNAPSHOT");
    Ok(points)
}
pub fn parse_depth_audited(csv: &str) -> Result<(Vec<DepthPoint>, Vec<i64>)> {
    ensure!(
        csv.lines().next() == Some("timestamp,percentage,depth,notional"),
        "DEPTH_HEADER"
    );
    let mut groups: BTreeMap<i64, BTreeMap<i64, f64>> = BTreeMap::new();
    let mut rejected = BTreeSet::new();
    for line in csv.lines().skip(1) {
        if line.is_empty() {
            continue;
        }
        let f = parse_line(line);
        ensure!(f.len() == 4, "DEPTH_COLUMNS");
        let time = NaiveDateTime::parse_from_str(&f[0], "%Y-%m-%d %H:%M:%S")?
            .and_utc()
            .timestamp_millis();
        let values = (|| -> Result<_> {
            Ok((
                f[1].parse::<f64>()?,
                f[2].parse::<f64>()?,
                f[3].parse::<f64>()?,
            ))
        })();
        let Ok((band, qty, value)) = values else {
            rejected.insert(time);
            continue;
        };
        if !(band.is_finite() && qty.is_finite() && qty >= 0. && value.is_finite() && value >= 0.) {
            rejected.insert(time);
            continue;
        }
        let key = (band * 100.).round() as i64;
        if let Some(old) = groups.entry(time).or_default().insert(key, value) {
            if old.to_bits() != value.to_bits() {
                rejected.insert(time);
            }
        }
    }
    let mut out = vec![];
    for (time_ms, b) in groups {
        if rejected.contains(&time_ms) {
            continue;
        }
        if ![-200, -100, -20, 20, 100, 200]
            .iter()
            .all(|k| b.contains_key(k))
        {
            rejected.insert(time_ms);
            continue;
        }
        let bid = [b[&-20], b[&-100], b[&-200]];
        let ask = [b[&20], b[&100], b[&200]];
        if !bid.windows(2).chain(ask.windows(2)).all(|p| p[0] <= p[1])
            || !(0..3).all(|j| bid[j] + ask[j] > 0.)
        {
            rejected.insert(time_ms);
            continue;
        }
        out.push(DepthPoint { time_ms, bid, ask });
    }
    Ok((out, rejected.into_iter().collect()))
}

pub fn range_features_checked(
    points: &[DepthPoint],
    rejected: &[i64],
    t: i64,
) -> Result<RangeFeatures> {
    let feature = range_features(points, t)?;
    for (index, off) in [0, 120_000, 180_000].iter().enumerate() {
        if let Some(i) = rejected
            .partition_point(|bad| *bad <= t + off)
            .checked_sub(1)
        {
            ensure!(
                rejected[i] < feature.observed_at_ms[index],
                "DEPTH_INVALID_ASOF_SNAPSHOT"
            );
        }
    }
    Ok(feature)
}

pub fn range_features(points: &[DepthPoint], t: i64) -> Result<RangeFeatures> {
    let prior = |cutoff: i64| -> Result<&DepthPoint> {
        let at = points
            .partition_point(|p| p.time_ms <= cutoff)
            .checked_sub(1)
            .context("DEPTH_MISSING")?;
        let p = &points[at];
        ensure!(cutoff - p.time_ms <= 60_000, "DEPTH_STALE");
        Ok(p)
    };
    let a = prior(t)?;
    let b = prior(t + 120_000)?;
    let c = prior(t + 180_000)?;
    range_features_from_phases([a, b, c])
}

/// Shared math only: callers own phase selection and causal availability.
pub(crate) fn range_features_from_phases([a, b, c]: [&DepthPoint; 3]) -> Result<RangeFeatures> {
    let imbalance = |p: &DepthPoint, j: usize| (p.bid[j] - p.ask[j]) / (p.bid[j] + p.ask[j]);
    let mut values = vec![];
    values.extend((0..3).map(|j| imbalance(c, j)));
    values.extend((0..3).map(|j| (c.bid[j] + c.ask[j]).ln_1p()));
    values.extend((0..3).map(|j| (c.bid[j] + c.ask[j]).ln_1p() - (a.bid[j] + a.ask[j]).ln_1p()));
    values.extend((0..3).map(|j| imbalance(c, j) - imbalance(b, j)));
    ensure!(values.iter().all(|x| x.is_finite()), "DEPTH_FEATURE_VALUE");
    Ok(RangeFeatures {
        values,
        observed_at_ms: [a.time_ms, b.time_ms, c.time_ms],
    })
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct EvidenceRow {
    pub event_id: String,
    pub window_start_ms: i64,
    pub target_settlement_ms: i64,
    pub fold: usize,
    pub partition: String,
    pub base_selected_through_ms: i64,
    pub joint_selected_through_ms: i64,
    pub inputs: Vec<f64>,
    pub actual_up: bool,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PreparedRow {
    pub evidence: EvidenceRow,
    pub depth: Option<RangeFeatures>,
    pub depth_rejection: Option<String>,
}

pub fn validate_trade_alignment(
    row: &EvidenceRow,
    phase120: &[f64],
    phase180: &[f64],
) -> Result<()> {
    ensure!(
        phase120.len() == 27 && phase180.len() == 27 && row.inputs.len() == WIDTH,
        "TRADE_WIDTH"
    );
    let expected = phase180
        .iter()
        .copied()
        .chain(phase120.iter().copied())
        .chain(phase180.iter().zip(phase120).map(|(a, b)| a - b));
    for (j, v) in expected.enumerate() {
        ensure!(
            v.is_finite() && (row.inputs[CONTEXT + j] - v).abs() < 1e-10,
            "TRADE_ALIGNMENT"
        );
    }
    Ok(())
}

pub fn validate_rows(rows: &[PreparedRow], blocks: &[(String, i64, i64)]) -> Result<()> {
    ensure!(
        blocks.len() == 4
            && blocks.iter().map(|b| b.0.as_str()).eq([
                "correction_fit",
                "correction_select",
                "correction_calibrate",
                "test"
            ]),
        "BLOCK_NAMES"
    );
    ensure!(
        blocks.iter().all(|b| b.1 < b.2) && blocks.windows(2).all(|b| b[0].2 == b[1].1),
        "BLOCK_BOUNDARIES"
    );
    let mut ids = BTreeSet::new();
    for p in rows {
        let r = &p.evidence;
        let b = blocks
            .iter()
            .find(|b| b.0 == r.partition)
            .context("UNKNOWN_PARTITION")?;
        ensure!(
            ids.insert(&r.event_id)
                && r.window_start_ms % 600_000 == 0
                && r.target_settlement_ms == r.window_start_ms + 600_000,
            "WINDOW_IDENTITY"
        );
        ensure!(
            r.window_start_ms >= b.1 && r.target_settlement_ms < b.2,
            "LABEL_CROSSES_STAGE"
        );
        ensure!(
            r.base_selected_through_ms < r.window_start_ms
                && r.joint_selected_through_ms < r.window_start_ms,
            "FUTURE_TRAINED_BASE"
        );
        ensure!(
            r.inputs.len() == WIDTH
                && r.inputs.iter().all(|v| v.is_finite())
                && (0.0..=1.).contains(&r.inputs[0]),
            "CORRECTION_FEATURE_CONTRACT"
        );
        if let Some(d) = &p.depth {
            ensure!(
                d.values.len() == 12
                    && d.values.iter().all(|v| v.is_finite())
                    && d.observed_at_ms
                        .iter()
                        .zip([0, 120_000, 180_000])
                        .all(|(s, off)| *s <= r.window_start_ms + off
                            && r.window_start_ms + off - *s <= 60_000),
                "DEPTH_ASOF_CONTRACT"
            );
        }
    }
    ensure!(
        rows.windows(2)
            .all(|p| p[0].evidence.window_start_ms < p[1].evidence.window_start_ms),
        "ROW_ORDER"
    );
    Ok(())
}

pub fn validate_inventory(report: &Value, source_rows: usize, expected_folds: usize) -> Result<()> {
    ensure!(
        report["source_rows"].as_u64() == Some(source_rows as u64),
        "SOURCE_COUNT_MISMATCH"
    );
    let folds = report["folds"].as_array().context("FOLDS")?;
    ensure!(
        !folds.is_empty() && folds.len() == expected_folds,
        "FOLD_COUNT_MISMATCH"
    );
    let mut count = 0u64;
    for (i, f) in folds.iter().enumerate() {
        ensure!(f["fold"].as_u64() == Some(i as u64), "FOLD_ID_SEQUENCE");
        let counts = f["counts"].as_array().context("STAGE_COUNTS")?;
        ensure!(counts.len() == 8, "STAGE_COUNTS");
        count += counts[7].as_u64().context("TEST_COUNT")?;
    }
    ensure!(
        report["test_rows"].as_u64() == Some(count) && count > 0,
        "TEST_COUNT_MISMATCH"
    );
    Ok(())
}

fn feature(row: &PreparedRow, family: &str) -> Result<Option<Vec<f64>>> {
    feature_inputs(&row.evidence.inputs, row.depth.as_ref(), family)
}
fn feature_inputs(
    inputs: &[f64],
    depth: Option<&RangeFeatures>,
    family: &str,
) -> Result<Option<Vec<f64>>> {
    ensure!(
        ["trade", "range_depth", "trade_range_depth"].contains(&family),
        "FAMILY"
    );
    ensure!(
        inputs.len() == WIDTH
            && inputs.iter().all(|x| x.is_finite())
            && (0.0..=1.).contains(&inputs[0]),
        "CORRECTION_FEATURE_CONTRACT"
    );
    let mut x = inputs[..CONTEXT].to_vec();
    if family != "range_depth" {
        x.extend_from_slice(&inputs[CONTEXT..]);
    }
    if family != "trade" {
        let Some(depth) = depth else {
            return Ok(None);
        };
        ensure!(
            depth.values.len() == 12 && depth.values.iter().all(|x| x.is_finite()),
            "DEPTH_FEATURE_CONTRACT"
        );
        x.extend_from_slice(&depth.values);
    }
    Ok(Some(x))
}
// Small predeclared gate context; the expert owns the richer feature vector.
fn gate_features(row: &PreparedRow, family: &str, expert: f64) -> Vec<f64> {
    gate_inputs(&row.evidence.inputs, row.depth.as_ref(), family, expert)
}
fn gate_inputs(
    inputs: &[f64],
    depth: Option<&RangeFeatures>,
    family: &str,
    expert: f64,
) -> Vec<f64> {
    let base = inputs[0];
    let mut x = vec![base, expert, expert - base, (base - 0.5).abs()];
    if family != "range_depth" {
        // phase180 5/15/30s imbalance, displacement and stable response efficiency.
        x.extend([inputs[26], inputs[35], inputs[44], inputs[48]]);
    }
    if family != "trade" {
        let d = depth.unwrap();
        x.extend([d.values[0], d.values[3], d.values[6], d.values[9]]);
    }
    x
}
fn expert_probability(expert: &Model, x: &[f64]) -> Result<f64> {
    let p = expert.predict(x)?;
    Ok(p[0] / (p[0] + p[1]))
}

#[derive(Clone, Serialize, Deserialize)]
pub struct FittedFamily {
    pub family: String,
    expert: Model,
    gate: DynamicGate,
    calibration: IsotonicCalibration,
    pub stage_counts: [usize; 3],
}
/// Only the selected uncalibrated dynamic branch. No labels, fitting, fixed
/// mixing or automatic calibration. Input/base identity is owned by the runner.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DynamicInference {
    pub base: f64,
    pub expert: f64,
    pub probability: f64,
    pub weight: f64,
    pub eligible: bool,
    pub rejection: Option<String>,
}
#[derive(Clone, Serialize, Deserialize)]
pub struct Predicted {
    pub expert: f64,
    pub fixed50: f64,
    pub dynamic: f64,
    pub calibrated: f64,
    pub weight: f64,
    pub eligible: bool,
    pub rejection: Option<String>,
}
impl Predicted {
    fn fallback(base: f64, reason: String) -> Self {
        Self {
            expert: base,
            fixed50: base,
            dynamic: base,
            calibrated: base,
            weight: 0.,
            eligible: false,
            rejection: Some(reason),
        }
    }
}
impl FittedFamily {
    pub fn predict_dynamic(
        &self,
        inputs: &[f64],
        depth: Option<&RangeFeatures>,
        rejection: Option<String>,
    ) -> Result<DynamicInference> {
        // Validate shape before indexing, including the missing-depth path.
        let x = feature_inputs(inputs, depth, &self.family)?;
        let base = inputs[0];
        let Some(x) = x else {
            return Ok(DynamicInference {
                base,
                expert: base,
                probability: base,
                weight: 0.,
                eligible: false,
                rejection: Some(rejection.unwrap_or_else(|| "DEPTH_MISSING".into())),
            });
        };
        ensure!(rejection.is_none(), "CONFLICTING_DEPTH_ELIGIBILITY");
        let expert = expert_probability(&self.expert, &x)?;
        let (probability, weight) = self.gate.blend(
            base,
            Some((expert, &gate_inputs(inputs, depth, &self.family, expert))),
        )?;
        Ok(DynamicInference {
            base,
            expert,
            probability,
            weight,
            eligible: true,
            rejection: None,
        })
    }
    pub fn predict(&self, row: &PreparedRow) -> Result<Predicted> {
        let base = row.evidence.inputs[0];
        let Some(x) = feature(row, &self.family)? else {
            return Ok(Predicted::fallback(
                base,
                row.depth_rejection
                    .clone()
                    .unwrap_or_else(|| "DEPTH_MISSING".into()),
            ));
        };
        let expert = expert_probability(&self.expert, &x)?;
        let (dynamic, weight) = self.gate.blend(
            base,
            Some((expert, &gate_features(row, &self.family, expert))),
        )?;
        Ok(Predicted {
            expert,
            fixed50: (base + expert) * 0.5,
            dynamic,
            calibrated: self.calibration.predict(dynamic)?,
            weight,
            eligible: true,
            rejection: None,
        })
    }
}

pub fn optional_family(rows: &[PreparedRow], family: &str) -> Result<Option<FittedFamily>> {
    match fit_family(rows, family) {
        Ok(m) => Ok(Some(m)),
        Err(e) if e.to_string() == "INSUFFICIENT_FIT_GATE_CALIBRATION" => Ok(None),
        Err(e) => Err(e),
    }
}
pub fn fit_family(rows: &[PreparedRow], family: &str) -> Result<FittedFamily> {
    let mut stages: [Vec<(&PreparedRow, Vec<f64>)>; 3] = std::array::from_fn(|_| vec![]);
    for r in rows {
        let Some(i) = [
            "correction_fit",
            "correction_select",
            "correction_calibrate",
        ]
        .iter()
        .position(|s| *s == r.evidence.partition) else {
            continue;
        };
        if let Some(x) = feature(r, family)? {
            stages[i].push((r, x));
        }
    }
    ensure!(
        stages.iter().all(|s| s.len() >= 80),
        "INSUFFICIENT_FIT_GATE_CALIBRATION"
    );
    let expert = Model::fit(
        &stages[0].iter().map(|(_, x)| x.clone()).collect::<Vec<_>>(),
        &stages[0]
            .iter()
            .map(|(r, _)| usize::from(!r.evidence.actual_up))
            .collect::<Vec<_>>(),
        2,
        40,
        30,
    )?;
    let gate_rows = stages[1]
        .iter()
        .map(|(r, x)| -> Result<GateRow> {
            let p = expert_probability(&expert, x)?;
            Ok(GateRow {
                x: gate_features(r, family, p),
                base: r.evidence.inputs[0],
                expert: p,
                actual_up: r.evidence.actual_up,
            })
        })
        .collect::<Result<Vec<_>>>()?;
    let gate = DynamicGate::fit(&gate_rows, 1, 40, 0.01)?;
    let cal = stages[2]
        .iter()
        .map(|(r, x)| -> Result<(f64, bool)> {
            let p = expert_probability(&expert, x)?;
            Ok((
                gate.blend(
                    r.evidence.inputs[0],
                    Some((p, &gate_features(r, family, p))),
                )?
                .0,
                r.evidence.actual_up,
            ))
        })
        .collect::<Result<Vec<_>>>()?;
    Ok(FittedFamily {
        family: family.into(),
        expert,
        gate,
        calibration: IsotonicCalibration::fit(&cal)?,
        stage_counts: std::array::from_fn(|i| stages[i].len()),
    })
}

fn read_json(path: &Path) -> Result<Value> {
    Ok(serde_json::from_slice(&fs::read(path)?)?)
}
fn lines<T: serde::de::DeserializeOwned>(path: &Path) -> Result<Vec<T>> {
    fs::read_to_string(path)?
        .lines()
        .filter(|l| !l.is_empty())
        .map(|l| Ok(serde_json::from_str(l)?))
        .collect()
}
fn save(path: &Path, v: &impl Serialize) -> Result<()> {
    atomic_json::write_pretty_durable_new(path, v)
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Scored {
    pub event_id: String,
    pub fold: usize,
    pub window_start_ms: i64,
    pub target_ms: i64,
    pub actual_up: bool,
    pub base: f64,
    pub variants: BTreeMap<String, Predicted>,
    pub depth: Option<RangeFeatures>,
    pub depth_rejection: Option<String>,
}
fn score(rows: &[Scored], get: impl Fn(&Scored) -> f64) -> Result<Value> {
    if rows.is_empty() {
        return Ok(json!({"events":0}));
    }
    let obs = rows
        .iter()
        .map(|r| BinaryForecastObservation {
            event_id: r.event_id.clone(),
            observation_time_ms: r.window_start_ms + 180_000,
            target_time_ms: r.target_ms,
            up_probability: get(r),
            actual_up: r.actual_up,
            weight: 1.,
            strata: BTreeMap::new(),
        })
        .collect::<Vec<_>>();
    let d = probability_diagnostics(&obs, &ProbabilityMetricPolicy::m2_compatible(0.6))?;
    let mut out = serde_json::to_value(d)?;
    out["auc"] = json!(optional_binary_auc(
        &obs.iter()
            .map(|r| (r.up_probability, f64::from(r.actual_up)))
            .collect::<Vec<_>>()
    ));
    out["corrections"] = json!(rows
        .iter()
        .filter(|r| (r.base >= 0.5) != r.actual_up && (get(r) >= 0.5) == r.actual_up)
        .count());
    out["harms"] = json!(rows
        .iter()
        .filter(|r| (r.base >= 0.5) == r.actual_up && (get(r) >= 0.5) != r.actual_up)
        .count());
    out["accuracy"] = json!(
        rows.iter()
            .filter(|r| (get(r) >= 0.5) == r.actual_up)
            .count() as f64
            / rows.len() as f64
    );
    out["confidence_bands"]=json!((0..4).map(|i|{let lo=0.5+i as f64*0.1;let hi=if i==3 {1.000001}else{lo+0.1};let group=rows.iter().filter(|r|{let p=get(r);let c=p.max(1.-p);c>=lo&&c<hi}).collect::<Vec<_>>();json!({"lower":lo,"upper":hi.min(1.),"events":group.len(),"accuracy":if group.is_empty(){None}else{Some(group.iter().filter(|r|(get(r)>=0.5)==r.actual_up).count() as f64/group.len() as f64)}})}).collect::<Vec<_>>());
    Ok(out)
}
pub(crate) fn bootstrap(rows: &[Scored], get: impl Fn(&Scored) -> f64) -> Value {
    let mut days: BTreeMap<i64, (f64, usize)> = BTreeMap::new();
    for r in rows {
        let d = days.entry(r.window_start_ms / DAY).or_default();
        d.0 += binary_log_loss(get(r), f64::from(r.actual_up), 1e-9)
            - binary_log_loss(r.base, f64::from(r.actual_up), 1e-9);
        d.1 += 1;
    }
    if days.is_empty() {
        return Value::Null;
    }
    let values = days.values().copied().collect::<Vec<_>>();
    let mut samples = vec![];
    let mut seed = 20261005u64;
    for _ in 0..2000 {
        let mut sum = 0.;
        let mut n = 0;
        for _ in &values {
            seed = seed
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            let v = values[((seed >> 32) as usize) % values.len()];
            sum += v.0;
            n += v.1;
        }
        samples.push(sum / n as f64);
    }
    samples.sort_by(f64::total_cmp);
    json!({"days":values.len(),"replicates":2000,"delta_log_loss":values.iter().map(|x|x.0).sum::<f64>()/rows.len() as f64,"ci95":[samples[50],samples[1949]],"method":"paired UTC-day cluster bootstrap; no multiple-comparison adjustment"})
}
fn metrics(rows: &[Scored]) -> Result<Value> {
    let mut out = BTreeMap::new();
    out.insert("base".to_string(), score(rows, |r| r.base)?);
    for family in ["trade", "range_depth", "trade_range_depth"] {
        for variant in ["expert", "fixed50", "dynamic", "calibrated"] {
            let probability = |r: &Scored| {
                let p = &r.variants[family];
                match variant {
                    "expert" => p.expert,
                    "fixed50" => p.fixed50,
                    "dynamic" => p.dynamic,
                    _ => p.calibrated,
                }
            };
            let mut value = score(rows, probability)?;
            value["paired_loss"] = bootstrap(rows, probability);
            let eligible = rows
                .iter()
                .filter(|r| r.variants[family].eligible)
                .cloned()
                .collect::<Vec<_>>();
            value["eligible_only"] = score(&eligible, probability)?;
            value["eligible_base"] = score(&eligible, |r| r.base)?;
            let mut weights = eligible
                .iter()
                .map(|r| r.variants[family].weight)
                .collect::<Vec<_>>();
            weights.sort_by(f64::total_cmp);
            value["weight_distribution"] = if weights.is_empty() {
                Value::Null
            } else {
                json!({"min":weights[0],"p50":weights[weights.len()/2],"p95":weights[(weights.len()-1)*95/100],"max":weights[weights.len()-1],"zero":weights.iter().filter(|x|**x==0.).count()})
            };
            out.insert(format!("{family}.{variant}"), value);
        }
    }
    Ok(json!(out))
}

fn fetch_archive(date: NaiveDate, root: &Path) -> Result<std::path::PathBuf> {
    fs::create_dir_all(root)?;
    let name = format!("BTCUSDT-bookDepth-{date}.zip");
    let dest = root.join(&name);
    let client = reqwest::blocking::Client::builder()
        .timeout(std::time::Duration::from_secs(30))
        .build()?;
    for suffix in [".CHECKSUM", ""] {
        let url = format!(
            "https://data.binance.vision/data/futures/um/daily/bookDepth/BTCUSDT/{name}{suffix}"
        );
        let mut response = client.get(url).send()?.error_for_status()?;
        ensure!(
            response.content_length().unwrap_or(0) <= 20_000_000,
            "DOWNLOAD_LIMIT"
        );
        let mut bytes = vec![];
        use std::io::Read;
        response.by_ref().take(20_000_001).read_to_end(&mut bytes)?;
        ensure!(bytes.len() <= 20_000_000, "DOWNLOAD_LIMIT");
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(root.join(format!("{name}{suffix}")))?;
        file.write_all(&bytes)?;
        file.sync_all()?;
    }
    Ok(dest)
}

/// Immutable research run: checks failures before business inference; never starts market services.
pub fn run(
    history: &Path,
    raw: &Path,
    cache: &Path,
    output: &Path,
    fetch_missing: bool,
) -> Result<()> {
    ensure!(!output.exists(), "IMMUTABLE_OUTPUT_EXISTS");
    fs::create_dir_all(output.parent().context("OUTPUT_PARENT")?)?;
    fs::create_dir(output)?;
    let executable = std::env::current_exe()?;
    let source_sha256 = [
        (
            "historical_dynamic_enhancement.rs",
            include_str!("historical_dynamic_enhancement.rs"),
        ),
        ("dynamic_wall_gate.rs", include_str!("dynamic_wall_gate.rs")),
        (
            "dynamic_wall_training.rs",
            include_str!("dynamic_wall_training.rs"),
        ),
        (
            "joint_microstructure_rebuild/model.rs",
            include_str!("joint_microstructure_rebuild/model.rs"),
        ),
    ]
    .into_iter()
    .map(|(name, source)| (name, format!("{:x}", Sha256::digest(source.as_bytes()))))
    .collect::<BTreeMap<_, _>>();
    save(
        &output.join("execution.json"),
        &json!({"started_at":chrono::Utc::now(),"arguments":std::env::args().collect::<Vec<_>>(),"binary_sha256":hash_file(&executable)?,"compiled_source_sha256":source_sha256,"history":history,"raw":raw,"cache":cache,"fetch_missing_depth":fetch_missing,"research_only":true,"live_changes":false}),
    )?;
    let result = run_inner(history, raw, cache, output, fetch_missing);
    if let Err(e) = &result {
        save(
            &output.join("failure.json"),
            &json!({"status":"FAILED","reason":format!("{e:#}"),"release_approved":false}),
        )?;
    }
    result
}
fn run_inner(
    history: &Path,
    raw: &Path,
    cache: &Path,
    output: &Path,
    fetch_missing: bool,
) -> Result<()> {
    let protocol = read_json(&history.join("protocol.json"))?;
    let manifest = read_json(&raw.join("manifest.json"))?;
    ensure!(
        protocol["source_manifest_sha256"].as_str()
            == Some(&hash_file(&raw.join("manifest.json"))?),
        "SOURCE_MANIFEST_HASH"
    );
    let mut truth: BTreeMap<i64, Value> = BTreeMap::new();
    let mut trade: BTreeMap<i64, Value> = BTreeMap::new();
    let mut source_hashes = vec![];
    for b in manifest["batches"].as_array().context("BATCHES")? {
        let dir = raw.join(b["directory"].as_str().context("BATCH_DIRECTORY")?);
        for (name, field) in [
            ("windows.jsonl", "dataset_sha256"),
            ("trade_inputs.jsonl", "trade_inputs_sha256"),
        ] {
            let path = dir.join(name);
            let hash = hash_file(&path)?;
            ensure!(Some(hash.as_str()) == b[field].as_str(), "RAW_INPUT_HASH");
            source_hashes.push(json!({"path":path,"sha256":hash}));
            let rows = lines::<Value>(&path)?;
            ensure!(
                rows.len() as u64 == b["rows"].as_u64().context("BATCH_ROWS")?,
                "RAW_ROW_COUNT"
            );
            for r in rows {
                let t = r["window_start_ms"].as_i64().context("RAW_WINDOW_ID")?;
                let dst = if name == "windows.jsonl" {
                    &mut truth
                } else {
                    &mut trade
                };
                ensure!(dst.insert(t, r).is_none(), "DUPLICATE_RAW_WINDOW");
            }
        }
    }
    let prior = read_json(&history.join("report.json"))?;
    let protocol_hash = hash_file(&history.join("protocol.json"))?;
    ensure!(
        prior["protocol_sha256"].as_str() == Some(protocol_hash.as_str()),
        "HISTORY_PROTOCOL_HASH"
    );
    let duration = protocol["test_end_ms"].as_i64().context("TEST_END")?
        - protocol["first_test_ms"].as_i64().context("TEST_START")?;
    let step = protocol["fold_days"].as_i64().context("FOLD_DAYS")? * DAY;
    ensure!(duration > 0 && step > 0, "FOLD_RANGE");
    validate_inventory(&prior, truth.len(), ((duration + step - 1) / step) as usize)?;
    source_hashes.push(json!({"path":history.join("report.json"),"sha256":hash_file(&history.join("report.json"))?}));
    source_hashes.push(json!({"path":history.join("protocol.json"),"sha256":protocol_hash}));
    let mut folds = vec![];
    let mut all_days = BTreeSet::new();
    for f in prior["folds"].as_array().context("FOLDS")? {
        let fold = f["fold"].as_u64().context("FOLD_ID")? as usize;
        let dir = history.join(format!("fold_{fold:02}"));
        for (file, key) in [
            ("correction_inputs.jsonl", "correction_inputs"),
            ("joint.json", "joint"),
            ("bases.json", "bases"),
        ] {
            let path = dir.join(file);
            let hash = hash_file(&path)?;
            ensure!(
                Some(hash.as_str()) == f["hashes"][key].as_str(),
                "FOLD_SOURCE_HASH"
            );
            source_hashes.push(json!({"path":path,"sha256":hash}));
        }
        let selected = read_json(&dir.join("joint.json"))?["selected_through_ms"]
            .as_i64()
            .context("JOINT_CUTOFF")?;
        let bases = read_json(&dir.join("bases.json"))?;
        let base_selected = [
            bases["m2"]["trained_through_ms"]
                .as_i64()
                .context("M2_CUTOFF")?,
            bases["m3"]["trained_through_ms"]
                .as_i64()
                .context("M3_CUTOFF")?,
            bases["path"]["selected_through_ms"]
                .as_i64()
                .context("PATH_CUTOFF")?,
        ]
        .into_iter()
        .max()
        .unwrap();
        let evidence = lines::<EvidenceRow>(&dir.join("correction_inputs.jsonl"))?;
        let mut rows = vec![];
        for r in evidence {
            ensure!(
                r.fold == fold
                    && r.joint_selected_through_ms == selected
                    && r.base_selected_through_ms == base_selected,
                "FOLD_CUTOFF_IDENTITY"
            );
            let source = truth.get(&r.window_start_ms).context("RAW_JOIN_MISSING")?;
            let flow = trade
                .get(&r.window_start_ms)
                .context("TRADE_JOIN_MISSING")?;
            ensure!(
                source["event_id"].as_str() == Some(&r.event_id)
                    && source["actual_up"].as_bool() == Some(r.actual_up)
                    && source["target_settlement_ms"].as_i64() == Some(r.target_settlement_ms),
                "RAW_JOIN_CONFLICT"
            );
            ensure!(
                flow["event_id"].as_str() == Some(&r.event_id)
                    && flow["source_tier"] == "public_archive_event_time_reconstruction"
                    && flow["online_availability_verified"] == false,
                "TRADE_PROVENANCE"
            );
            ensure!(r.inputs.len() == WIDTH, "CORRECTION_WIDTH");
            let phases = [
                flow["phase120"].as_array().context("PHASE120")?,
                flow["phase180"].as_array().context("PHASE180")?,
            ];
            ensure!(phases.iter().all(|p| p.len() == 27), "TRADE_WIDTH");
            let phase120 = phases[0]
                .iter()
                .map(|n| n.as_f64().context("TRADE_VALUE"))
                .collect::<Result<Vec<_>>>()?;
            let phase180 = phases[1]
                .iter()
                .map(|n| n.as_f64().context("TRADE_VALUE"))
                .collect::<Result<Vec<_>>>()?;
            validate_trade_alignment(&r, &phase120, &phase180)?;
            all_days.insert(r.window_start_ms.div_euclid(DAY));
            rows.push(PreparedRow {
                evidence: r,
                depth: None,
                depth_rejection: Some("NOT_JOINED".into()),
            });
        }
        let blocks = f["blocks"]
            .as_array()
            .context("BLOCKS")?
            .iter()
            .skip(4)
            .map(|b| {
                Ok((
                    b["name"].as_str().context("BLOCK_NAME")?.into(),
                    b["start"].as_i64().context("BLOCK_START")?,
                    b["end"].as_i64().context("BLOCK_END")?,
                ))
            })
            .collect::<Result<Vec<_>>>()?;
        validate_rows(&rows, &blocks)?;
        for (i, b) in blocks.iter().enumerate() {
            ensure!(
                rows.iter().filter(|r| r.evidence.partition == b.0).count() as u64
                    == f["counts"][i + 4].as_u64().context("STAGE_COUNT")?,
                "STAGE_COUNT_MISMATCH"
            );
        }
        folds.push((fold, rows, blocks));
    }
    save(
        &output.join("protocol.json"),
        &json!({"schema":"historical_dynamic_enhancement.v1","source_windows":truth.len(),"raw_source_hashes":source_hashes,"parent_protocol":protocol,"expert":{"depth":2,"rounds":40,"min_leaf":30},"gate":{"depth":1,"min_leaf":40,"lambda":0.01},"depth_max_age_ms":60000,"target":"T0+600s relative to T0 strike, inference at T0+180s","selection":"predeclared settings, no test tuning","future_oos":false,"release_approved":false}),
    )?;
    let mut points = vec![];
    let mut rejected_points = vec![];
    let mut depth_audit = vec![];
    let mut bad_days = BTreeSet::new();
    for day in all_days {
        let date = chrono::DateTime::from_timestamp_millis(day * DAY)
            .unwrap()
            .date_naive();
        let path = cache
            .join("bookDepth")
            .join(format!("BTCUSDT-bookDepth-{date}.zip"));
        let loaded: Result<_> = (|| {
            let path = if path.exists() {
                path.clone()
            } else {
                ensure!(fetch_missing, "DEPTH_ARCHIVE_MISSING");
                fetch_archive(date, &output.join("depth_supplement"))?
            };
            let (csv, hash) = read_verified_csv_zip(&path)?;
            let (p, rejected) = parse_depth_audited(&csv)?;
            ensure!(
                p.iter().all(|p| p.time_ms.div_euclid(DAY) == day)
                    && rejected.iter().all(|t| t.div_euclid(DAY) == day),
                "DEPTH_DATE_IDENTITY"
            );
            Ok((p, path, hash, rejected))
        })();
        match loaded {
            Ok((mut p, path, hash, mut rejected)) => {
                depth_audit.push(json!({"date":date,"path":path,"sha256":hash,"snapshots":p.len(),"rejected_snapshot_times_ms":rejected,"status":"VERIFIED"}));
                points.append(&mut p);
                rejected_points.append(&mut rejected);
            }
            Err(e) => {
                bad_days.insert(day);
                depth_audit
                    .push(json!({"date":date,"status":"UNAVAILABLE","reason":format!("{e:#}")}));
            }
        }
    }
    points.sort_by_key(|p| p.time_ms);
    rejected_points.sort_unstable();
    ensure!(
        points.windows(2).all(|p| p[0].time_ms < p[1].time_ms),
        "DEPTH_ORDER"
    );
    save(&output.join("depth_audit.json"), &depth_audit)?;
    println!(
        "[数据] 原始窗口 {} | 校验盘口日包 {} | 不可用日包 {}",
        truth.len(),
        depth_audit.len() - bad_days.len(),
        bad_days.len()
    );
    let mut scored = vec![];
    let mut fold_reports = vec![];
    let mut test_ids = BTreeSet::new();
    for (fold, mut rows, blocks) in folds {
        let mut rejects: BTreeMap<String, usize> = BTreeMap::new();
        for r in &mut rows {
            let result = if bad_days.contains(&r.evidence.window_start_ms.div_euclid(DAY)) {
                Err(anyhow::anyhow!("DEPTH_ARCHIVE_UNAVAILABLE"))
            } else {
                range_features_checked(&points, &rejected_points, r.evidence.window_start_ms)
            };
            match result {
                Ok(d) => {
                    r.depth = Some(d);
                    r.depth_rejection = None;
                }
                Err(e) => {
                    let reason = e.to_string();
                    *rejects.entry(reason.clone()).or_default() += 1;
                    r.depth_rejection = Some(reason);
                }
            }
        }
        validate_rows(&rows, &blocks)?;
        let dir = output.join(format!("fold_{fold:02}"));
        fs::create_dir(&dir)?;
        save(&dir.join("prepared.json"), &rows)?;
        let mut models = BTreeMap::new();
        for family in ["trade", "range_depth", "trade_range_depth"] {
            println!("[训练] fold={fold} family={family}");
            let model = optional_family(&rows, family)?;
            save(&dir.join(format!("{family}.json")), &model)?;
            if model.is_none() {
                save(
                    &dir.join(format!("{family}.unavailable.json")),
                    &json!({"reason":"INSUFFICIENT_FIT_GATE_CALIBRATION","action":"exact_base_fallback","fitted":false}),
                )?;
            }
            models.insert(family, model);
        }
        let mut test = vec![];
        for r in rows.iter().filter(|r| r.evidence.partition == "test") {
            ensure!(
                test_ids.insert(r.evidence.event_id.clone()),
                "DUPLICATE_TEST_ID"
            );
            let mut variants = BTreeMap::new();
            for (family, model) in &models {
                variants.insert(
                    family.to_string(),
                    match model {
                        Some(m) => m.predict(r)?,
                        None => Predicted::fallback(
                            r.evidence.inputs[0],
                            "ENHANCEMENT_MODEL_UNAVAILABLE".into(),
                        ),
                    },
                );
            }
            test.push(Scored {
                event_id: r.evidence.event_id.clone(),
                fold,
                window_start_ms: r.evidence.window_start_ms,
                target_ms: r.evidence.target_settlement_ms,
                actual_up: r.evidence.actual_up,
                base: r.evidence.inputs[0],
                variants,
                depth: r.depth.clone(),
                depth_rejection: r.depth_rejection.clone(),
            });
        }
        save(&dir.join("predictions.json"), &test)?;
        let m = metrics(&test)?;
        save(&dir.join("metrics.json"), &m)?;
        fold_reports.push(json!({"fold":fold,"blocks":blocks,"stage_counts":models.iter().map(|(k,v)|(k,v.as_ref().map(|m|m.stage_counts))).collect::<BTreeMap<_,_>>(),"test_events":test.len(),"test_depth_eligible":test.iter().filter(|r|r.depth.is_some()).count(),"depth_rejections_all_stages":rejects,"metrics":m}));
        scored.extend(test);
    }
    ensure!(
        scored.len() as u64 == prior["test_rows"].as_u64().context("TOTAL_TEST_COUNT")?,
        "TOTAL_TEST_COUNT_MISMATCH"
    );
    save(&output.join("predictions.json"), &scored)?;
    let mut dates: BTreeMap<String, Vec<Scored>> = BTreeMap::new();
    for r in &scored {
        dates
            .entry(
                chrono::DateTime::from_timestamp_millis(r.window_start_ms)
                    .unwrap()
                    .format("%Y-%m-%d")
                    .to_string(),
            )
            .or_default()
            .push(r.clone());
    }
    // Per-date metrics are descriptive; no fit or selection uses them.
    let daily = dates
        .iter()
        .map(|(d, rs)| -> Result<Value> {
            let mut m = BTreeMap::new();
            m.insert("base", score(rs, |r| r.base)?);
            for family in ["trade", "range_depth", "trade_range_depth"] {
                m.insert(family, score(rs, |r| r.variants[family].dynamic)?);
            }
            Ok(json!({"date":d,"metrics":m}))
        })
        .collect::<Result<Vec<_>>>()?;
    save(&output.join("daily.json"), &daily)?;
    save(
        &output.join("report.json"),
        &json!({"status":"RETROSPECTIVE_RESEARCH_COMPLETE","source_windows":truth.len(),"test_events":scored.len(),"test_utc_days":dates.len(),"depth_eligible_test_events":scored.iter().filter(|r|r.depth.is_some()).count(),"aggregate":metrics(&scored)?,"folds":fold_reports,"future_oos":false,"release_approved":false,"caveats":["The joint base is a previously saved causal walk-forward reconstruction of M2/M3+Path, not the current live frozen artifact.","Historical dates have been used in prior research; this is not a virgin holdout or prospective Future OOS.","Upstream 601-second full-trajectory freshness filtering conditions the population on later activity; this experiment does not repair that selection bias.","bookDepth describes aggregate range capacity, not same-wall executions/cancellations/refill or participant intent.","Archive event times do not prove live receive-time availability.","Missing range-depth evidence falls back exactly to the original joint probability and remains in all-window scores.","Calibration is shown as a separate candidate, not automatically selected or promoted.","Confidence probabilities are forecasts, not guaranteed win rates or profitability."]}),
    )?;
    println!(
        "[完成] {} 测试窗口 | {} UTC日 | {} | RESEARCH ONLY · 未替换在线模型",
        scored.len(),
        dates.len(),
        output.display()
    );
    Ok(())
}
