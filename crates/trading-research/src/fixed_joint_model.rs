//! Frozen historical direction bases + frozen latest RAW Path. No base fitting.
use crate::{
    raw_joint_model::{Evidence, Window, fit_logistic, load_windows, probability_metrics, sha},
    raw_path_model::FEATURE_NAMES,
    ten_minute_m2::{FrozenM2ProbabilityModel, M2Candidate, load_m2_model, validate_m2_model},
    ten_minute_path_risk_v2::{QuantileBoostModel, project_non_crossing_quantiles},
};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    fs::{self, File},
    io::{BufRead, BufReader, Write},
    path::Path,
};
use trading_core::{
    logistic_training::{LogisticTrainingConfig, fit_weighted_logistic},
    path_structure_raw_v2::PathStructureRawObservationV2,
    probability_math::sigmoid_clamped_35,
    probability_metrics::fit_compatible_platt,
    raw_joint_probability::{
        Calibrator, LogisticModel, fusion_feature_names, fusion_features, logit, path_features,
    },
};
use trading_infra::{
    observability::compute::{ComputeObserver, ComputeOperation, ComputeOutput},
    storage::{atomic_json, csv::parse_line},
};

pub fn replay_direction(
    model: &FrozenM2ProbabilityModel,
    window: &Window,
    volatility: f64,
) -> Result<f64> {
    validate_m2_model(model)?;
    ensure!(
        model.trained_through_ms < window.m2.window_start_ms,
        "direction base cutoff is not prior to window"
    );
    ensure!(
        volatility.is_finite() && volatility > 0.,
        "missing/invalid M0 volatility anchor"
    );
    let p = if model.candidate.phase() == crate::ten_minute_m2::M2Phase::M2 {
        &window.m2
    } else {
        &window.m3
    };
    ensure!(
        p.features.len() == FEATURE_NAMES.len()
            && p.features.iter().all(|v| v.is_finite())
            && [120, 180].contains(&p.elapsed_seconds),
        "invalid phase features"
    );
    let z = p.features[0] / (volatility * ((600 - p.elapsed_seconds) as f64 / 600.).sqrt());
    let x = match model.candidate {
        M2Candidate::M2ZOnly => vec![z],
        M2Candidate::M2ZMomentum => vec![z, p.features[10]],
        M2Candidate::M3DistanceShadow => vec![p.features[0]],
    };
    let score = model.coefficients[0]
        + x.iter()
            .enumerate()
            .map(|(j, v)| {
                model.coefficients[j + 1] * (v - model.feature_means[j]) / model.feature_scales[j]
            })
            .sum::<f64>();
    ensure!(score.is_finite(), "nonfinite direction replay");
    Ok(sigmoid_clamped_35(score))
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Anchor {
    pub window_start_ms: i64,
    pub target_settlement_ms: i64,
    pub sample_time_ms: i64,
    pub strike_price: f64,
    pub remaining_volatility_bps: f64,
}
impl Anchor {
    pub fn validate_for(&self, w: &Window, strike: f64) -> Result<()> {
        ensure!(
            self.window_start_ms == w.m2.window_start_ms
                && self.target_settlement_ms == w.m2.target_settlement_ms
                && self.sample_time_ms >= self.window_start_ms
                && self.sample_time_ms <= self.window_start_ms + 10000,
            "anchor clock/identity mismatch"
        );
        ensure!(
            self.remaining_volatility_bps.is_finite()
                && self.remaining_volatility_bps > 0.
                && self.strike_price.is_finite()
                && self.strike_price > 0.
                && self.strike_price.to_bits() == strike.to_bits(),
            "anchor strike/volatility mismatch"
        );
        Ok(())
    }
}
fn allowed_anchor_schema(schema: &str) -> bool {
    matches!(
        schema,
        "ten_minute_pricing_sample.v4" | "vision_m0_anchor_replay.v1"
    )
}
/// Original pricing CSV, preserving the old live loader's first-10-second anchor contract.
pub fn load_anchors(path: &Path) -> Result<BTreeMap<i64, Anchor>> {
    let mut lines = BufReader::new(File::open(path)?).lines();
    let header = parse_line(&lines.next().transpose()?.context("empty anchor CSV")?);
    let index = |key: &str| {
        header
            .iter()
            .position(|v| v == key)
            .with_context(|| format!("anchor column missing: {key}"))
    };
    let [schema, time, start, end, strike, vol] = [
        index("schema_version")?,
        index("sample_time")?,
        index("window_start_time")?,
        index("target_settlement_time")?,
        index("strike_price")?,
        index("remaining_volatility_bps")?,
    ];
    let timestamp = |v: &str| -> Result<i64> {
        Ok(chrono::DateTime::parse_from_rfc3339(v)?.timestamp_millis())
    };
    let mut anchors = BTreeMap::<i64, Anchor>::new();
    for line in lines {
        let f = parse_line(&line?);
        ensure!(f.len() == header.len(), "invalid anchor CSV width");
        if !allowed_anchor_schema(&f[schema]) {
            continue;
        }
        let a = Anchor {
            window_start_ms: timestamp(&f[start])?,
            target_settlement_ms: timestamp(&f[end])?,
            sample_time_ms: timestamp(&f[time])?,
            strike_price: f[strike].parse()?,
            remaining_volatility_bps: f[vol].parse()?,
        };
        if a.target_settlement_ms != a.window_start_ms + 600000
            || a.sample_time_ms < a.window_start_ms
            || a.sample_time_ms > a.window_start_ms + 10000
            || !a.remaining_volatility_bps.is_finite()
            || a.remaining_volatility_bps <= 0.
        {
            continue;
        }
        if anchors
            .get(&a.window_start_ms)
            .is_none_or(|old| a.sample_time_ms < old.sample_time_ms)
        {
            anchors.insert(a.window_start_ms, a);
        }
    }
    Ok(anchors)
}

#[derive(Serialize, Deserialize)]
pub struct PathHead {
    pub phase: i64,
    pub side: String,
    pub constants: [f64; 3],
    pub models: Vec<QuantileBoostModel>,
}
#[derive(Serialize, Deserialize)]
pub struct FrozenPath {
    pub schema_version: String,
    pub feature_names: Vec<String>,
    pub quantiles: [f64; 3],
    pub trained_through_ms: i64,
    pub selected_through_ms: i64,
    pub heads: Vec<PathHead>,
    pub actionable: bool,
}
impl FrozenPath {
    pub fn validate(&self) -> Result<()> {
        ensure!(
            self.schema_version == "raw_path_quantile_model.v1"
                && !self.actionable
                && self.quantiles == [0.5, 0.8, 0.95]
                && self.feature_names == FEATURE_NAMES
                && self.trained_through_ms > 0
                && self.selected_through_ms >= self.trained_through_ms,
            "invalid frozen Path contract"
        );
        ensure!(self.heads.len() == 4, "Path must contain four heads");
        for phase in [120, 180] {
            for side in ["up", "down"] {
                ensure!(
                    self.heads
                        .iter()
                        .filter(|h| h.phase == phase && h.side == side)
                        .count()
                        == 1,
                    "duplicate/missing Path head"
                );
            }
        }
        for h in &self.heads {
            ensure!(
                h.constants.iter().all(|v| v.is_finite())
                    && (h.models.is_empty() || h.models.len() == 3),
                "invalid Path head"
            );
            for (j, m) in h.models.iter().enumerate() {
                ensure!(
                    m.feature_width == FEATURE_NAMES.len()
                        && m.quantile == self.quantiles[j]
                        && !m.actionable
                        && m.base_value.is_finite()
                        && m.learning_rate.is_finite()
                        && m.stumps.iter().all(|s| s.feature_index < m.feature_width
                            && s.threshold.is_finite()
                            && s.left_value.is_finite()
                            && s.right_value.is_finite()),
                    "malformed frozen Path stump"
                );
            }
        }
        Ok(())
    }
    pub fn evidence(
        &self,
        m2: &FrozenM2ProbabilityModel,
        m3: &FrozenM2ProbabilityModel,
        w: &Window,
        vol: f64,
    ) -> Result<Evidence> {
        self.validate()?;
        ensure!(
            self.selected_through_ms < w.m2.window_start_ms,
            "Path training/selection sees current window"
        );
        let mut q = Vec::new();
        for phase in [120, 180] {
            for side in ["up", "down"] {
                let h = self
                    .heads
                    .iter()
                    .find(|h| h.phase == phase && h.side == side)
                    .context("missing Path head")?;
                let p = if phase == 120 { &w.m2 } else { &w.m3 };
                let values = if h.models.is_empty() {
                    h.constants
                } else {
                    [
                        h.models[0].predict(&p.features)?,
                        h.models[1].predict(&p.features)?,
                        h.models[2].predict(&p.features)?,
                    ]
                };
                ensure!(
                    values.iter().all(|v| v.is_finite()),
                    "nonfinite Path output"
                );
                q.push(project_non_crossing_quantiles(values.map(|v| v.max(0.))));
            }
        }
        Ok(Evidence {
            event_id: w.event_id.clone(),
            window_start_ms: w.m2.window_start_ms,
            target_settlement_ms: w.m2.target_settlement_ms,
            base_trained_through_ms: self
                .selected_through_ms
                .max(m2.trained_through_ms)
                .max(m3.trained_through_ms),
            p2: replay_direction(m2, w, vol)?,
            p3: replay_direction(m3, w, vol)?,
            path: path_features(q[0], q[1], q[2], q[3])?,
            actual_up: w.actual_up,
        })
    }
}

fn features(r: &Evidence, variant: usize) -> Result<Vec<f64>> {
    if variant == 0 {
        Ok(vec![logit(r.p2)?, logit(r.p3)?])
    } else if variant == 3 {
        let full = fusion_features(r.p2, r.p3, &r.path, true)?;
        Ok(full[..2].iter().chain(&full[11..]).copied().collect())
    } else {
        fusion_features(r.p2, r.p3, &r.path, variant == 2)
    }
}

#[cfg(test)]
mod interaction_only_tests {
    use super::*;
    #[test]
    fn interaction_only_has_no_standalone_path_columns() {
        let r = Evidence {
            event_id: "test".into(),
            window_start_ms: 0,
            target_settlement_ms: 600000,
            base_trained_through_ms: 0,
            p2: 0.5,
            p3: 0.5,
            path: vec![2.0; 9],
            actual_up: true,
        };
        let x = features(&r, 3).unwrap();
        assert_eq!(x.len(), 20);
        assert!(x.iter().all(|v| *v == 0.0));
    }
}
fn fit(rows: &[Evidence], variant: usize, main: f64, interaction: f64) -> Result<LogisticModel> {
    let x = rows
        .iter()
        .map(|r| features(r, variant))
        .collect::<Result<Vec<_>>>()?;
    let y = rows
        .iter()
        .map(|r| f64::from(r.actual_up))
        .collect::<Vec<_>>();
    let names = if variant == 0 {
        vec!["logit_m2".into(), "logit_m3".into()]
    } else if variant == 3 {
        let full = fusion_feature_names(true);
        full[..2].iter().chain(&full[11..]).cloned().collect()
    } else {
        fusion_feature_names(variant == 2)
    };
    let mut model = fit_logistic(&x, &y, names, main)?;
    // Rescaling standardized interaction columns implements a separate L2 penalty.
    if variant == 2 || variant == 3 {
        ensure!(main > 0. && interaction > 0., "invalid group penalty");
        let offset = if variant == 3 { 2 } else { 11 };
        for s in &mut model.scales[offset..] {
            *s *= (interaction / main).sqrt();
        }
        let design = x
            .iter()
            .map(|r| {
                let mut v = vec![1.];
                v.extend(
                    r.iter()
                        .enumerate()
                        .map(|(j, v)| (v - model.means[j]) / model.scales[j]),
                );
                v
            })
            .collect::<Vec<_>>();
        model.coefficients = fit_weighted_logistic(
            &design,
            &y,
            &vec![1.; y.len()],
            main,
            &LogisticTrainingConfig::default(),
        )?;
    }
    model.validate()?;
    Ok(model)
}
fn predict(model: &LogisticModel, rows: &[Evidence], variant: usize) -> Result<Vec<f64>> {
    rows.iter()
        .map(|r| model.predict(&features(r, variant)?))
        .collect()
}

/// Research-only ablation. Preserves the original artifact and recorded partitions.
pub fn train_interaction_only_candidate(input: &Path, output: &Path) -> Result<()> {
    ensure!(!output.exists(), "immutable output already exists");
    let mut groups: BTreeMap<String, Vec<Evidence>> = BTreeMap::new();
    let mut last_end = None;
    for line in BufReader::new(File::open(input.join("evidence.jsonl"))?).lines() {
        let v: Value = serde_json::from_str(&line?)?;
        let r: Evidence = serde_json::from_value(v["evidence"].clone())?;
        ensure!(
            r.target_settlement_ms == r.window_start_ms + 600000
                && r.base_trained_through_ms < r.window_start_ms
                && last_end.is_none_or(|end| end <= r.window_start_ms),
            "invalid/noncausal/overlapping evidence"
        );
        last_end = Some(r.target_settlement_ms);
        features(&r, 3)?;
        let partition = v["partition"].as_str().context("missing partition")?;
        ensure!(
            [
                "training",
                "selection",
                "calibration",
                "diagnostic",
                "embargo"
            ]
            .contains(&partition),
            "unknown partition"
        );
        groups.entry(partition.into()).or_default().push(r);
    }
    let get = |name: &str| groups.get(name).context("missing partition");
    let training = get("training")?;
    let selection = get("selection")?;
    let diagnostic = get("diagnostic")?;
    let mut best = (f64::INFINITY, 0.0, 0.0);
    let mut scores = Vec::new();
    for main in [0.01, 0.1, 1.0] {
        for factor in [1.0, 3.0, 10.0] {
            let model = fit(training, 3, main, main * factor)?;
            let score = probability_metrics(selection, &predict(&model, selection, 3)?)?;
            let loss = score["log_loss"].as_f64().context("missing loss")?;
            scores.push(json!({"main":main,"interaction":main*factor,"metrics":score}));
            if loss < best.0 {
                best = (loss, main, main * factor);
            }
        }
    }
    let mut refit = training.clone();
    refit.extend_from_slice(selection);
    let model = fit(&refit, 3, best.1, best.2)?;
    let original: Value = serde_json::from_reader(File::open(input.join("model.json"))?)?;
    let mut metrics = BTreeMap::new();
    for (i, name) in ["no_path", "additive_path", "interactive_path"]
        .iter()
        .enumerate()
    {
        let frozen: LogisticModel = serde_json::from_value(original["models"][i].clone())?;
        metrics.insert(
            *name,
            probability_metrics(diagnostic, &predict(&frozen, diagnostic, i)?)?,
        );
    }
    metrics.insert(
        "interaction_only",
        probability_metrics(diagnostic, &predict(&model, diagnostic, 3)?)?,
    );
    fs::create_dir_all(output)?;
    atomic_json::write_pretty_durable_new(
        &output.join("model.json"),
        &json!({"schema_version":"interaction_only_candidate.v1","model":model,"trained_through_ms":refit.last().context("empty refit")?.target_settlement_ms,"source_evidence_sha256":sha(&input.join("evidence.jsonl"))?,"source_model_sha256":sha(&input.join("model.json"))?,"actionable":false,"release_ready":false,"calibrated":false,"runtime_compatible":false}),
    )?;
    atomic_json::write_pretty_durable_new(
        &output.join("report.json"),
        &json!({"schema_version":"interaction_only_candidate_report.v1","selection_scores":scores,"diagnostic_metrics":metrics,"partition_counts":groups.iter().map(|(k,v)|(k,v.len())).collect::<BTreeMap<_,_>>(),"future_oos":false,"exploratory_reused_holdout":true,"live_21_windows_used_for_fitting":false,"warning":"Architecture selected after inspecting live outcomes; small historical diagnostic set is not fresh confirmation. Original runtime artifact unchanged.","actionable":false}),
    )?;
    Ok(())
}

pub fn train(
    input: &Path,
    output: &Path,
    m2_file: &Path,
    m3_file: &Path,
    anchors_file: &Path,
    observer: &ComputeObserver,
) -> Result<()> {
    ensure!(!output.exists(), "immutable output already exists");
    let original_hashes = [
        (m2_file.to_path_buf(), "sources/m2.json"),
        (m3_file.to_path_buf(), "sources/m3.json"),
        (anchors_file.to_path_buf(), "sources/anchors.csv"),
        (input.join("model.json"), "sources/path.json"),
        (input.join("dataset.jsonl"), "sources/dataset.jsonl"),
        (input.join("manifest.json"), "sources/path_manifest.json"),
        (
            input.join("sources/path_structure_raw_observations_v2.csv"),
            "sources/observations.csv",
        ),
    ]
    .into_iter()
    .map(|(p, n)| Ok((n.to_string(), sha(&p)?)))
    .collect::<Result<BTreeMap<_, _>>>()?;
    let windows = load_windows(input)?;
    let m2 = load_m2_model(m2_file)?;
    let m3 = load_m2_model(m3_file)?;
    ensure!(
        m2.candidate.phase() == crate::ten_minute_m2::M2Phase::M2
            && m3.candidate == M2Candidate::M3DistanceShadow
            && m2.protocol_hash == m3.protocol_hash,
        "fixed direction model pair mismatch"
    );
    let path_file = input.join("model.json");
    let path: FrozenPath = atomic_json::read(&path_file)?;
    path.validate()?;
    let manifest: Value = atomic_json::read(&input.join("manifest.json"))?;
    ensure!(
        manifest["artifact_hashes"]["model.json"].as_str() == Some(sha(&path_file)?.as_str()),
        "Path artifact hash mismatch"
    );
    let observation_file = input.join("sources/path_structure_raw_observations_v2.csv");
    ensure!(
        manifest["source_hashes"]["path_structure_raw_observations_v2.csv"]["sha256"].as_str()
            == Some(sha(&observation_file)?.as_str()),
        "observation source hash mismatch"
    );
    let mut strikes = BTreeMap::new();
    for (i, line) in BufReader::new(File::open(&observation_file)?)
        .lines()
        .enumerate()
    {
        if i == 0 {
            continue;
        }
        let f = parse_line(&line?);
        ensure!(f.len() == 2, "invalid observation width");
        let o: PathStructureRawObservationV2 = serde_json::from_str(&f[1])?;
        o.validate()?;
        ensure!(
            strikes.insert(o.event_id, o.strike_price).is_none(),
            "duplicate observation"
        );
    }
    let anchors = load_anchors(anchors_file)?;
    let cutoff = path
        .selected_through_ms
        .max(m2.trained_through_ms)
        .max(m3.trained_through_ms);
    let mut rows = Vec::new();
    let mut rejection = BTreeMap::<String, usize>::new();
    for w in &windows {
        let result = (|| -> Result<Evidence> {
            ensure!(w.m2.window_start_ms > cutoff, "BASE_CUTOFF_NOT_PRIOR");
            let anchor = anchors
                .get(&w.m2.window_start_ms)
                .context("M0_ANCHOR_MISSING")?;
            anchor.validate_for(w, *strikes.get(&w.event_id).context("observation missing")?)?;
            path.evidence(&m2, &m3, w, anchor.remaining_volatility_bps)
        })();
        match result {
            Ok(r) => rows.push(r),
            Err(e) => {
                *rejection.entry(e.to_string()).or_default() += 1;
            }
        }
    }
    fs::create_dir_all(output.join("sources"))?;
    let mut hashes = BTreeMap::new();
    for (from, to) in [
        (m2_file, "sources/m2.json"),
        (m3_file, "sources/m3.json"),
        (anchors_file, "sources/anchors.csv"),
        (path_file.as_path(), "sources/path.json"),
        (
            input.join("dataset.jsonl").as_path(),
            "sources/dataset.jsonl",
        ),
        (
            input.join("manifest.json").as_path(),
            "sources/path_manifest.json",
        ),
        (observation_file.as_path(), "sources/observations.csv"),
    ] {
        fs::copy(from, output.join(to))?;
        let h = sha(from)?;
        ensure!(
            h == sha(&output.join(to))? && Some(&h) == original_hashes.get(to),
            "source changed during snapshot"
        );
        hashes.insert(to.to_string(), h);
    }
    let minimum = 120;
    if rows.len() < minimum {
        atomic_json::write_pretty_durable(
            &output.join("report.json"),
            &json!({"status":"BLOCKED","reason":"insufficient_verified_aligned_windows","raw_directional_windows":windows.len(),"eligible_windows":rows.len(),"required_minimum":minimum,"rejections":rejection,"base_cutoff_ms":cutoff,"m2_version":m2.model_version,"m3_version":m3.model_version,"source_hashes":hashes,"actionable":false}),
        )?;
        anyhow::bail!(
            "joint training blocked: {} verified aligned windows; see report.json",
            rows.len()
        );
    }
    let n = rows.len();
    let a = n / 2;
    let b = n * 65 / 100;
    let c = n * 80 / 100;
    let training = &rows[..a];
    let selection = &rows[a + 1..b];
    let calibration = &rows[b + 1..c];
    let test = &rows[c + 1..];
    ensure!(
        calibration.iter().any(|r| r.actual_up) && calibration.iter().any(|r| !r.actual_up),
        "calibration requires both classes"
    );
    let mut models = Vec::new();
    let mut calibrators = Vec::new();
    let mut scores = Vec::new();
    let mut metrics = BTreeMap::new();
    for (name, p) in [
        ("fixed_m2", test.iter().map(|r| r.p2).collect::<Vec<_>>()),
        ("fixed_m3", test.iter().map(|r| r.p3).collect::<Vec<_>>()),
    ] {
        metrics.insert(name, json!({"raw":probability_metrics(test,&p)?}));
    }
    let mut raw_test = Vec::new();
    let mut calibrated_test = Vec::new();
    for (variant, name) in ["no_path", "additive_path", "interactive_path"]
        .iter()
        .enumerate()
    {
        let op = observer.begin(
            ComputeOperation::new(format!("fit-{name}"))
                .with_model_id("fixed_direction_path_joint.v1"),
        );
        let mut best = (f64::INFINITY, 0., 0.);
        for main in [0.01, 0.1, 1.] {
            for factor in if variant == 2 {
                vec![1., 3., 10.]
            } else {
                vec![1.]
            } {
                let inter = main * factor;
                let m = fit(training, variant, main, inter)?;
                let p = predict(&m, selection, variant)?;
                let score = probability_metrics(selection, &p)?;
                let loss = score["log_loss"].as_f64().context("missing loss")?;
                scores.push(json!({"variant":name,"lambda_main":main,"lambda_interaction":inter,"selection":score}));
                if loss < best.0 {
                    best = (loss, main, inter);
                }
            }
        }
        let mut refit = training.to_vec();
        refit.extend_from_slice(selection);
        let model = fit(&refit, variant, best.1, best.2)?;
        let pcal = predict(&model, calibration, variant)?;
        let fitted = fit_compatible_platt(
            &calibration
                .iter()
                .zip(&pcal)
                .map(|(r, p)| (*p, r.actual_up))
                .collect::<Vec<_>>(),
        )?;
        let calibrator = Calibrator {
            intercept: fitted.intercept,
            slope: fitted.slope,
        };
        let raw = predict(&model, test, variant)?;
        let calibrated = raw
            .iter()
            .map(|p| calibrator.apply(*p))
            .collect::<Result<Vec<_>>>()?;
        let raw_metrics = probability_metrics(test, &raw)?;
        let cal_metrics = probability_metrics(test, &calibrated)?;
        let gate = cal_metrics["log_loss"].as_f64() < raw_metrics["log_loss"].as_f64()
            && cal_metrics["brier"].as_f64() < raw_metrics["brier"].as_f64();
        metrics.insert(*name,json!({"raw":raw_metrics,"calibrated":cal_metrics,"calibration_diagnostic_gate_passed":gate,"calibration_status":if gate{"provisional_future_oos_required"}else{"rejected_for_promotion"},"lambda_main":best.1,"lambda_interaction":best.2}));
        models.push(model);
        calibrators.push(calibrator);
        raw_test.push(raw);
        calibrated_test.push(calibrated);
        op.complete(ComputeOutput::new("fixed_direction_path_joint_head.v1"));
    }
    let mut evidence_file = File::create(output.join("evidence.jsonl"))?;
    for (i, r) in rows.iter().enumerate() {
        let partition = if [a, b, c].contains(&i) {
            "embargo"
        } else if i < a {
            "training"
        } else if i < b {
            "selection"
        } else if i < c {
            "calibration"
        } else {
            "diagnostic"
        };
        writeln!(
            evidence_file,
            "{}",
            json!({"partition":partition,"evidence":r,"actionable":false})
        )?;
    }
    evidence_file.sync_all()?;
    let mut predictions = File::create(output.join("diagnostic_predictions.jsonl"))?;
    for (i, r) in test.iter().enumerate() {
        let sensitivity = trading_core::raw_joint_probability::fusion_sensitivity(
            &models[2], r.p2, r.p3, &r.path,
        )?;
        writeln!(
            predictions,
            "{}",
            json!({"event_id":r.event_id,"actual_up":r.actual_up,"raw":raw_test.iter().map(|v|v[i]).collect::<Vec<_>>(),"calibrated":calibrated_test.iter().map(|v|v[i]).collect::<Vec<_>>(),"interaction_sensitivity":sensitivity,"actionable":false})
        )?;
    }
    predictions.sync_all()?;
    atomic_json::write_pretty_durable(
        &output.join("model.json"),
        &json!({"schema_version":"fixed_direction_path_joint.v1","variant_order":["no_path","additive_path","interactive_path"],"models":models,"calibrators":calibrators,"m2":m2,"m3":m3,"path":path,"source_hashes":hashes,"fusion_trained_through_ms":rows[b-1].target_settlement_ms,"calibrated_through_ms":rows[c-1].target_settlement_ms,"actionable":false,"release_ready":false}),
    )?;
    atomic_json::write_pretty_durable(
        &output.join("report.json"),
        &json!({"status":"COMPLETE_RESEARCH_ONLY","raw_directional_windows":windows.len(),"eligible_windows":n,"training":training.len(),"selection":selection.len(),"calibration":calibration.len(),"diagnostic":test.len(),"embargo":3,"rejections":rejection,"selection_scores":scores,"diagnostic_metrics":metrics,"fixed_base_models_not_refitted":true,"future_oos":false,"actionable":false}),
    )?;
    for f in [
        "model.json",
        "report.json",
        "evidence.jsonl",
        "diagnostic_predictions.jsonl",
    ] {
        hashes.insert(f.into(), sha(&output.join(f))?);
    }
    atomic_json::write_pretty_durable(
        &output.join("manifest.json"),
        &json!({"status":"COMPLETE","artifact_hashes":hashes,"created_at":chrono::Utc::now(),"actionable":false}),
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        raw_path_model::PhaseRow,
        ten_minute_m2::{
            M2_MODEL_SCHEMA_VERSION, M2Candidate, M2ModelState, M2ModelTrainingSummary,
        },
    };
    fn fixture() -> (FrozenM2ProbabilityModel, Window) {
        let model = FrozenM2ProbabilityModel {
            schema_version: M2_MODEL_SCHEMA_VERSION.into(),
            model_version: "frozen-m2".into(),
            protocol_hash: "protocol".into(),
            candidate: M2Candidate::M2ZOnly,
            trained_through_ms: 100,
            feature_names: vec!["z_remaining".into()],
            feature_means: vec![0.],
            feature_scales: vec![1.],
            coefficients: vec![0., 1.],
            l2_penalty: 0.1,
            training_summary: M2ModelTrainingSummary {
                independent_events: 100,
                rows: 100,
                up_events: 50,
                up_rate: 0.5,
            },
            state: M2ModelState::CollectingOos,
            blockers: vec![],
            actionable: false,
        };
        let mut f = vec![0.; 20];
        f[0] = 10.;
        let p = PhaseRow {
            event_id: "window".into(),
            window_start_ms: 600000,
            target_settlement_ms: 1200000,
            elapsed_seconds: 120,
            collector_protocol: "legacy-unversioned".into(),
            collector_build_sha: "legacy-unversioned".into(),
            features: f,
            up_bps: 1.,
            down_bps: 1.,
            actionable: false,
        };
        let mut m3 = p.clone();
        m3.elapsed_seconds = 180;
        (
            model,
            Window {
                event_id: "window".into(),
                m2: p,
                m3,
                actual_up: true,
            },
        )
    }
    #[test]
    fn frozen_direction_uses_original_z_transform_without_fitting() {
        let (m, w) = fixture();
        let before = serde_json::to_vec(&m).unwrap();
        let p = replay_direction(&m, &w, 10.).unwrap();
        let expected = 1. / (1. + (-1. / 0.8_f64.sqrt()).exp());
        assert!((p - expected).abs() < 1e-12);
        assert_eq!(before, serde_json::to_vec(&m).unwrap());
    }
    #[test]
    fn missing_or_future_direction_inputs_are_rejected() {
        let (mut m, w) = fixture();
        assert!(replay_direction(&m, &w, 0.).is_err());
        assert!(replay_direction(&m, &w, f64::NAN).is_err());
        m.trained_through_ms = w.m2.window_start_ms;
        assert!(replay_direction(&m, &w, 10.).is_err());
    }
    #[test]
    fn interaction_learns_a_path_condition_that_additive_fusion_cannot_express() {
        let rows = (0..240)
            .map(|i| {
                let z = if i % 2 == 0 { 1.0 } else { -1.0 };
                let direction = if (i / 2) % 2 == 0 { 1.0 } else { -1.0 };
                let mut r = vec![0.; 9];
                r[0] = direction;
                Evidence {
                    event_id: i.to_string(),
                    window_start_ms: i * 600000,
                    target_settlement_ms: (i + 1) * 600000,
                    base_trained_through_ms: -1,
                    p2: 0.5,
                    p3: sigmoid_clamped_35(z),
                    path: r,
                    actual_up: z * direction > 0.,
                }
            })
            .collect::<Vec<_>>();
        let additive = fit(&rows[..160], 1, 0.1, 0.1).unwrap();
        let interaction = fit(&rows[..160], 2, 0.1, 0.3).unwrap();
        let test = &rows[160..];
        let a = probability_metrics(test, &predict(&additive, test, 1).unwrap()).unwrap();
        let b = probability_metrics(test, &predict(&interaction, test, 2).unwrap()).unwrap();
        assert!(b["log_loss"].as_f64().unwrap() < a["log_loss"].as_f64().unwrap() - 0.2);
        let copy: LogisticModel =
            serde_json::from_slice(&serde_json::to_vec(&interaction).unwrap()).unwrap();
        assert_eq!(
            predict(&interaction, test, 2).unwrap(),
            predict(&copy, test, 2).unwrap()
        );
    }
    #[test]
    fn anchor_must_match_original_strike_and_causal_clock() {
        let (_, w) = fixture();
        let mut a = Anchor {
            window_start_ms: w.m2.window_start_ms,
            target_settlement_ms: w.m2.target_settlement_ms,
            sample_time_ms: w.m2.window_start_ms,
            strike_price: 100.,
            remaining_volatility_bps: 10.,
        };
        a.validate_for(&w, 100.).unwrap();
        assert!(a.validate_for(&w, 101.).is_err());
        a.sample_time_ms = w.m2.window_start_ms + 11000;
        assert!(a.validate_for(&w, 100.).is_err());
    }
    #[test]
    fn replay_anchor_schema_is_explicit_not_mislabelled_live() {
        assert!(allowed_anchor_schema("vision_m0_anchor_replay.v1"));
        assert!(!allowed_anchor_schema("fake_schema"));
    }
    #[test]
    fn path_selection_cutoff_and_malformed_stumps_fail_closed() {
        let (m, w) = fixture();
        let mut m3 = m.clone();
        m3.candidate = M2Candidate::M3DistanceShadow;
        m3.feature_names = vec!["distance_to_strike_bps".into()];
        let mut path = FrozenPath {
            schema_version: "raw_path_quantile_model.v1".into(),
            feature_names: FEATURE_NAMES.iter().map(|v| v.to_string()).collect(),
            quantiles: [0.5, 0.8, 0.95],
            trained_through_ms: 100,
            selected_through_ms: 200,
            heads: [(120, "up"), (120, "down"), (180, "up"), (180, "down")]
                .into_iter()
                .map(|(phase, side)| PathHead {
                    phase,
                    side: side.into(),
                    constants: [1., 2., 3.],
                    models: vec![],
                })
                .collect(),
            actionable: false,
        };
        path.evidence(&m, &m3, &w, 10.).unwrap();
        path.selected_through_ms = w.m2.window_start_ms;
        assert!(path.evidence(&m, &m3, &w, 10.).is_err());
        path.selected_through_ms = 200;
        path.heads[0].models = [0.5, 0.8, 0.95]
            .into_iter()
            .map(|quantile| QuantileBoostModel {
                quantile,
                feature_width: 20,
                base_value: 1.,
                learning_rate: 0.1,
                stumps: vec![crate::ten_minute_path_risk_v2::QuantileStump {
                    feature_index: 20,
                    threshold: 0.,
                    left_value: 0.,
                    right_value: 1.,
                }],
                actionable: false,
            })
            .collect();
        assert!(path.validate().is_err());
    }
}
