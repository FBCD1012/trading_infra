//! Past-only RAW direction/path stacking. Diagnostic only until new Future OOS.
use crate::{
    raw_path_model::{PhaseRow, FEATURE_NAMES},
    ten_minute_path_risk_v2::{
        fit_quantile_boosted_stumps, project_non_crossing_quantiles, QuantileBoostConfig,
        QuantileBoostModel,
    },
};
use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File},
    io::{BufRead, BufReader, Read, Write},
    path::Path,
};
use trading_core::{
    logistic_training::{fit_weighted_logistic, LogisticTrainingConfig},
    path_structure_raw_v2::PathStructureRawSettlementV2,
    probability_metrics::{binary_log_loss, fit_compatible_platt, optional_binary_auc},
    raw_joint_probability::{
        fusion_feature_names, fusion_features, path_features, Calibrator, LogisticModel,
    },
};
use trading_infra::{
    observability::compute::{ComputeObserver, ComputeOperation, ComputeOutput},
    storage::{atomic_json, csv::parse_line},
};

#[derive(Clone, Serialize, Deserialize)]
pub struct Window {
    pub event_id: String,
    pub m2: PhaseRow,
    pub m3: PhaseRow,
    pub actual_up: bool,
}
#[derive(Clone, Serialize, Deserialize)]
pub struct BaseModels {
    pub m2: LogisticModel,
    pub m3: LogisticModel,
    pub paths: Vec<Vec<QuantileBoostModel>>,
    pub trained_through_ms: i64,
    pub actionable: bool,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Evidence {
    pub event_id: String,
    pub window_start_ms: i64,
    pub target_settlement_ms: i64,
    pub base_trained_through_ms: i64,
    pub p2: f64,
    pub p3: f64,
    pub path: Vec<f64>,
    pub actual_up: bool,
}

pub fn sha(path: &Path) -> Result<String> {
    let mut f = File::open(path)?;
    let mut d = Sha256::new();
    let mut b = [0u8; 65536];
    loop {
        let n = f.read(&mut b)?;
        if n == 0 {
            break;
        }
        d.update(&b[..n]);
    }
    Ok(format!("{:x}", d.finalize()))
}

pub fn load_windows(dir: &Path) -> Result<Vec<Window>> {
    let manifest: Value = atomic_json::read(&dir.join("manifest.json"))?;
    ensure!(
        manifest["status"] == "COMPLETE" && manifest["actionable"] == false,
        "incomplete/nonresearch source"
    );
    for file in ["dataset.jsonl"] {
        ensure!(
            sha(&dir.join(file))?
                == manifest["artifact_hashes"][file]
                    .as_str()
                    .context("missing dataset hash")?,
            "dataset hash mismatch"
        );
    }
    let name = "path_structure_raw_settlements_v2.csv";
    let sp = dir.join("sources").join(name);
    ensure!(
        sha(&sp)?
            == manifest["source_hashes"][name]["sha256"]
                .as_str()
                .context("missing settlement hash")?,
        "settlement hash mismatch"
    );
    let mut labels = BTreeMap::new();
    for (i, line) in BufReader::new(File::open(sp)?).lines().enumerate() {
        let line = line?;
        if i == 0 {
            continue;
        }
        let f = parse_line(&line);
        ensure!(f.len() == 2, "invalid settlement CSV");
        let s: PathStructureRawSettlementV2 = serde_json::from_str(&f[1])?;
        ensure!(
            labels.insert(s.event_id.clone(), s).is_none(),
            "duplicate settlement"
        );
    }
    let mut windows = Vec::new();
    let mut ids = BTreeSet::new();
    for line in BufReader::new(File::open(dir.join("dataset.jsonl"))?).lines() {
        let record: Value = serde_json::from_str(&line?)?;
        ensure!(
            record["schema_version"] == "raw_path_window_dataset.v1"
                && record["actionable"] == false,
            "wrong dataset protocol"
        );
        let m2: PhaseRow = serde_json::from_value(record["m2"].clone())?;
        let m3: PhaseRow = serde_json::from_value(record["m3"].clone())?;
        ensure!(ids.insert(m2.event_id.clone()), "duplicate window");
        ensure!(
            m2.event_id == m3.event_id
                && m2.window_start_ms == m3.window_start_ms
                && m2.target_settlement_ms == m3.target_settlement_ms
                && m2.elapsed_seconds == 120
                && m3.elapsed_seconds == 180
                && m2.target_settlement_ms == m2.window_start_ms + 600000,
            "phase identity mismatch"
        );
        for r in [&m2, &m3] {
            ensure!(
                r.features.len() == FEATURE_NAMES.len()
                    && r.features.iter().all(|v| v.is_finite())
                    && r.up_bps.is_finite()
                    && r.down_bps.is_finite()
                    && r.up_bps >= 0.
                    && r.down_bps >= 0.
                    && !r.actionable,
                "invalid phase input"
            );
        }
        let s = labels.get(&m2.event_id).context("missing label")?;
        ensure!(
            s.trainable
                && !s.actionable
                && s.window_start_ms == m2.window_start_ms
                && s.target_settlement_ms == m2.target_settlement_ms
                && s.collector_protocol == m2.collector_protocol
                && s.collector_build_sha == m2.collector_build_sha
                && m2.collector_protocol == m3.collector_protocol
                && m2.collector_build_sha == m3.collector_build_sha,
            "label identity mismatch"
        );
        if let Some(actual_up) = s.settled_up {
            ensure!(!s.flat, "flat directional label");
            windows.push(Window {
                event_id: m2.event_id.clone(),
                m2,
                m3,
                actual_up,
            });
        }
    }
    windows.sort_by_key(|w| w.m2.window_start_ms);
    ensure!(
        windows
            .windows(2)
            .all(|w| w[0].m2.target_settlement_ms <= w[1].m2.window_start_ms),
        "overlapping windows"
    );
    Ok(windows)
}

pub fn fit_logistic(
    x: &[Vec<f64>],
    y: &[f64],
    names: Vec<String>,
    l2: f64,
) -> Result<LogisticModel> {
    ensure!(
        x.len() >= 30 && x.len() == y.len() && x[0].len() == names.len(),
        "insufficient/ragged logistic rows"
    );
    ensure!(
        x.iter()
            .all(|r| r.len() == names.len() && r.iter().all(|v| v.is_finite()))
            && y.iter().all(|v| *v == 0. || *v == 1.)
            && y.contains(&0.)
            && y.contains(&1.),
        "invalid/one-class logistic data"
    );
    let means = (0..names.len())
        .map(|j| x.iter().map(|r| r[j]).sum::<f64>() / x.len() as f64)
        .collect::<Vec<_>>();
    let scales = (0..names.len())
        .map(|j| {
            (x.iter().map(|r| (r[j] - means[j]).powi(2)).sum::<f64>() / x.len() as f64)
                .sqrt()
                .max(1e-6)
        })
        .collect::<Vec<_>>();
    let design = x
        .iter()
        .map(|r| {
            let mut v = vec![1.];
            v.extend(
                r.iter()
                    .zip(&means)
                    .zip(&scales)
                    .map(|((x, m), s)| (x - m) / s),
            );
            v
        })
        .collect::<Vec<_>>();
    let coefficients = fit_weighted_logistic(
        &design,
        y,
        &vec![1.; y.len()],
        l2,
        &LogisticTrainingConfig::default(),
    )?;
    let model = LogisticModel {
        feature_names: names,
        means,
        scales,
        coefficients,
        l2,
        actionable: false,
    };
    model.validate()?;
    Ok(model)
}

pub fn fit_bases(prior: &[Window]) -> Result<BaseModels> {
    ensure!(prior.len() >= 128, "too few base windows");
    let x2 = prior
        .iter()
        .map(|w| w.m2.features.clone())
        .collect::<Vec<_>>();
    let x3 = prior
        .iter()
        .map(|w| w.m3.features.clone())
        .collect::<Vec<_>>();
    let y = prior
        .iter()
        .map(|w| f64::from(w.actual_up))
        .collect::<Vec<_>>();
    let names = FEATURE_NAMES
        .iter()
        .map(|n| n.to_string())
        .collect::<Vec<_>>();
    let m2 = fit_logistic(&x2, &y, names.clone(), 0.1)?;
    let m3 = fit_logistic(&x3, &y, names, 0.1)?;
    let mut paths = Vec::new();
    for (phase, x) in [(120, &x2), (180, &x3)] {
        for up in [true, false] {
            let targets = prior
                .iter()
                .map(|w| {
                    let p = if phase == 120 { &w.m2 } else { &w.m3 };
                    if up {
                        p.up_bps
                    } else {
                        p.down_bps
                    }
                })
                .collect::<Vec<_>>();
            let mut models = Vec::new();
            for q in [0.5, 0.8, 0.95] {
                models.push(fit_quantile_boosted_stumps(
                    x,
                    &targets,
                    &QuantileBoostConfig {
                        quantile: q,
                        iterations: 20,
                        learning_rate: 0.05,
                        minimum_leaf_rows: 32,
                        l2_leaf_penalty: 1.,
                    },
                )?);
            }
            paths.push(models);
        }
    }
    Ok(BaseModels {
        m2,
        m3,
        paths,
        trained_through_ms: prior.last().unwrap().m2.target_settlement_ms,
        actionable: false,
    })
}

pub fn evidence(base: &BaseModels, w: &Window) -> Result<Evidence> {
    ensure!(
        base.trained_through_ms < w.m2.window_start_ms,
        "base sees current/future window"
    );
    let mut qs = Vec::new();
    ensure!(
        base.paths.len() == 4 && base.paths.iter().all(|v| v.len() == 3),
        "invalid path heads"
    );
    for (i, head) in base.paths.iter().enumerate() {
        let x = if i < 2 {
            &w.m2.features
        } else {
            &w.m3.features
        };
        let mut q = [0.; 3];
        for j in 0..3 {
            q[j] = head[j].predict(x)?.max(0.);
        }
        qs.push(project_non_crossing_quantiles(q));
    }
    Ok(Evidence {
        event_id: w.event_id.clone(),
        window_start_ms: w.m2.window_start_ms,
        target_settlement_ms: w.m2.target_settlement_ms,
        base_trained_through_ms: base.trained_through_ms,
        p2: base.m2.predict(&w.m2.features)?,
        p3: base.m3.predict(&w.m3.features)?,
        path: path_features(qs[0], qs[1], qs[2], qs[3])?,
        actual_up: w.actual_up,
    })
}
pub fn fit_fusion(rows: &[Evidence], interaction: bool, l2: f64) -> Result<LogisticModel> {
    let x = rows
        .iter()
        .map(|r| fusion_features(r.p2, r.p3, &r.path, interaction))
        .collect::<Result<Vec<_>>>()?;
    let y = rows
        .iter()
        .map(|r| f64::from(r.actual_up))
        .collect::<Vec<_>>();
    fit_logistic(&x, &y, fusion_feature_names(interaction), l2)
}
pub fn fusion_predict(
    model: &LogisticModel,
    rows: &[Evidence],
    interaction: bool,
) -> Result<Vec<f64>> {
    ensure!(
        model.feature_names == fusion_feature_names(interaction),
        "fusion feature protocol mismatch"
    );
    rows.iter()
        .map(|r| model.predict(&fusion_features(r.p2, r.p3, &r.path, interaction)?))
        .collect()
}
pub fn probability_metrics(rows: &[Evidence], p: &[f64]) -> Result<Value> {
    ensure!(
        !rows.is_empty()
            && rows.len() == p.len()
            && p.iter().all(|p| p.is_finite() && (0.0..=1.0).contains(p)),
        "invalid metrics input"
    );
    let n = rows.len() as f64;
    let brier = rows
        .iter()
        .zip(p)
        .map(|(r, p)| (p - f64::from(r.actual_up)).powi(2))
        .sum::<f64>()
        / n;
    let loss = rows
        .iter()
        .zip(p)
        .map(|(r, p)| binary_log_loss(*p, f64::from(r.actual_up), 1e-9))
        .sum::<f64>()
        / n;
    let mut bins = vec![(0usize, 0., 0.); 10];
    let mut high = 0;
    let mut errors = 0;
    for (r, p) in rows.iter().zip(p) {
        let j = ((*p * 10.) as usize).min(9);
        bins[j].0 += 1;
        bins[j].1 += p;
        bins[j].2 += f64::from(r.actual_up);
        if *p >= 0.9 || *p <= 0.1 {
            high += 1;
            if (*p >= 0.5) != r.actual_up {
                errors += 1;
            }
        }
    }
    let ece = bins
        .iter()
        .filter(|b| b.0 > 0)
        .map(|b| (b.1 - b.2).abs() / n)
        .sum::<f64>();
    let mut sorted = p.to_vec();
    sorted.sort_by(f64::total_cmp);
    let auc = optional_binary_auc(
        &rows
            .iter()
            .zip(p)
            .map(|(r, p)| (*p, f64::from(r.actual_up)))
            .collect::<Vec<_>>(),
    );
    Ok(
        json!({"events":rows.len(),"brier":brier,"log_loss":loss,"auc":auc,"ece_10_bins":ece,"high_confidence_events":high,"high_confidence_error_rate":if high>0{Some(errors as f64/high as f64)}else{None},"probability_min":sorted[0],"probability_max":sorted[sorted.len()-1],"probability_p50":sorted[sorted.len()/2]}),
    )
}

pub fn split_bounds(n: usize) -> Result<[usize; 4]> {
    ensure!(n >= 600, "at least 600 independent windows required");
    Ok([n * 35 / 100, n * 60 / 100, n * 70 / 100, n * 80 / 100])
}

pub fn train(input: &Path, output: &Path, observer: &ComputeObserver) -> Result<()> {
    ensure!(!output.exists(), "immutable output already exists");
    let windows = load_windows(input)?;
    let [seed, meta_end, selection_end, calibration_end] = split_bounds(windows.len())?;
    fs::create_dir_all(output.join("sources"))?;
    for (from, to) in [
        ("dataset.jsonl", "dataset.jsonl"),
        ("manifest.json", "source_manifest.json"),
        (
            "sources/path_structure_raw_settlements_v2.csv",
            "sources/path_structure_raw_settlements_v2.csv",
        ),
    ] {
        fs::copy(input.join(from), output.join(to))?;
        ensure!(
            sha(&input.join(from))? == sha(&output.join(to))?,
            "snapshot hash changed"
        );
    }
    let mut meta = Vec::new();
    let mut fold_ids = Vec::new();
    let begin = seed + 1;
    for fold in 0..3 {
        let start = begin + (meta_end - begin) * fold / 3;
        let end = begin + (meta_end - begin) * (fold + 1) / 3;
        let operation = observer.begin(ComputeOperation::new(format!("fit-past-fold-{fold}")));
        let base = fit_bases(&windows[..start - 1])?;
        let file = format!("fold_{fold}_bases.json");
        atomic_json::write_pretty_durable(&output.join(&file), &base)?;
        fold_ids.push(json!({"file":file,"sha256":sha(&output.join(&file))?,"trained_through_ms":base.trained_through_ms,"prediction_start_ms":windows[start].m2.window_start_ms}));
        meta.extend(
            windows[start..end]
                .iter()
                .map(|w| evidence(&base, w))
                .collect::<Result<Vec<_>>>()?,
        );
        operation.complete(
            ComputeOutput::new("raw_joint_evidence.v1").with_quality("rows", (end - start) as u64),
        );
    }
    let selection_base = fit_bases(&windows[..meta_end])?;
    atomic_json::write_pretty_durable(&output.join("selection_bases.json"), &selection_base)?;
    let selection = windows[meta_end + 1..selection_end]
        .iter()
        .map(|w| evidence(&selection_base, w))
        .collect::<Result<Vec<_>>>()?;
    let mut fits = Vec::new();
    let mut selection_scores = Vec::new();
    for interaction in [false, true] {
        let mut best = (f64::INFINITY, 0.);
        for l2 in [0.01, 0.1, 1.] {
            let model = fit_fusion(&meta, interaction, l2)?;
            let probabilities = fusion_predict(&model, &selection, interaction)?;
            let metrics = probability_metrics(&selection, &probabilities)?;
            let loss = metrics["log_loss"].as_f64().context("missing loss")?;
            selection_scores.push(json!({"interaction":interaction,"l2":l2,"metrics":metrics}));
            if loss < best.0 {
                best = (loss, l2);
            }
        }
        let mut combined = meta.clone();
        combined.extend(selection.clone());
        fits.push(fit_fusion(&combined, interaction, best.1)?);
    }
    let operation = observer.begin(ComputeOperation::new("fit-frozen-final-bases"));
    let base = fit_bases(&windows[..selection_end])?;
    operation.complete(ComputeOutput::new("raw_joint_bases.v1"));
    let calibration = windows[selection_end + 1..calibration_end]
        .iter()
        .map(|w| evidence(&base, w))
        .collect::<Result<Vec<_>>>()?;
    let diagnostic = windows[calibration_end + 1..]
        .iter()
        .map(|w| evidence(&base, w))
        .collect::<Result<Vec<_>>>()?;
    let predictions = |rows: &[Evidence]| -> Result<Vec<Vec<f64>>> {
        Ok(vec![
            rows.iter().map(|r| r.p2).collect(),
            rows.iter().map(|r| r.p3).collect(),
            fusion_predict(&fits[0], rows, false)?,
            fusion_predict(&fits[1], rows, true)?,
        ])
    };
    let cal_raw = predictions(&calibration)?;
    let diagnostic_raw = predictions(&diagnostic)?;
    let mut calibrators = Vec::new();
    let mut reports = BTreeMap::new();
    let mut calibrated = Vec::new();
    for (j, name) in ["raw_m2", "raw_m3", "additive", "interaction"]
        .iter()
        .enumerate()
    {
        ensure!(
            calibration.iter().any(|r| r.actual_up) && calibration.iter().any(|r| !r.actual_up),
            "calibration requires both classes"
        );
        let params = fit_compatible_platt(
            &calibration
                .iter()
                .zip(&cal_raw[j])
                .map(|(r, p)| (*p, r.actual_up))
                .collect::<Vec<_>>(),
        )?;
        let calibrator = Calibrator {
            intercept: params.intercept,
            slope: params.slope,
        };
        let p = diagnostic_raw[j]
            .iter()
            .map(|p| calibrator.apply(*p))
            .collect::<Result<Vec<_>>>()?;
        reports.insert(*name,json!({"raw":probability_metrics(&diagnostic,&diagnostic_raw[j])?,"calibrated":probability_metrics(&diagnostic,&p)?,"calibrator":calibrator}));
        calibrated.push(p);
        calibrators.push(calibrator);
    }
    let mut rows_file = File::create(output.join("evidence.jsonl"))?;
    for (partition, rows) in [
        ("meta", &meta),
        ("selection", &selection),
        ("calibration", &calibration),
        ("diagnostic", &diagnostic),
    ] {
        for r in rows {
            writeln!(
                rows_file,
                "{}",
                json!({"partition":partition,"evidence":r,"actionable":false})
            )?;
        }
    }
    rows_file.sync_all()?;
    let mut predictions_file = File::create(output.join("diagnostic_predictions.jsonl"))?;
    for (i, r) in diagnostic.iter().enumerate() {
        writeln!(
            predictions_file,
            "{}",
            json!({"event_id":r.event_id,"actual_up":r.actual_up,"raw":diagnostic_raw.iter().map(|p|p[i]).collect::<Vec<_>>(),"calibrated":calibrated.iter().map(|p|p[i]).collect::<Vec<_>>(),"order":["raw_m2","raw_m3","additive","interaction"],"actionable":false})
        )?;
    }
    predictions_file.sync_all()?;
    let blockers = [
        "research_only_no_trade",
        "retrospective_diagnostic_not_future_oos",
        "small_single_period_holdout",
        "legacy_collector_semantics_not_proven",
        "receive_time_not_verified",
        "raw_direction_bases_not_old_m2_m3",
        "not_live_integrated",
    ];
    atomic_json::write_pretty_durable(
        &output.join("model.json"),
        &json!({"schema_version":"raw_joint_interaction_model.v1","bases":base,"additive":fits[0],"interaction":fits[1],"calibrators":calibrators,"calibrator_order":["raw_m2","raw_m3","additive","interaction"],"calibrated_through_ms":windows[calibration_end-1].m2.target_settlement_ms,"fusion_trained_through_ms":windows[selection_end-1].m2.target_settlement_ms,"actionable":false,"blockers":blockers}),
    )?;
    atomic_json::write_pretty_durable(
        &output.join("report.json"),
        &json!({"schema_version":"raw_joint_training_report.v1","independent_windows":windows.len(),"seed":seed,"meta":meta.len(),"selection":selection.len(),"calibration":calibration.len(),"diagnostic":diagnostic.len(),"embargo":4,"selection_scores":selection_scores,"diagnostic_metrics":reports,"folds":fold_ids,"path_iterations":20,"release_ready":false,"blockers":blockers}),
    )?;
    let mut hashes = BTreeMap::new();
    for file in [
        "dataset.jsonl",
        "source_manifest.json",
        "sources/path_structure_raw_settlements_v2.csv",
        "fold_0_bases.json",
        "fold_1_bases.json",
        "fold_2_bases.json",
        "selection_bases.json",
        "model.json",
        "report.json",
        "evidence.jsonl",
        "diagnostic_predictions.jsonl",
    ] {
        hashes.insert(file, sha(&output.join(file))?);
    }
    let mut digest = Sha256::new();
    for code in [
        include_bytes!("raw_joint_model.rs").as_slice(),
        include_bytes!("../../trading-core/src/raw_joint_probability.rs").as_slice(),
        include_bytes!("raw_path_model.rs").as_slice(),
        include_bytes!("../../../Cargo.lock").as_slice(),
    ] {
        digest.update(code);
    }
    atomic_json::write_pretty_durable(
        &output.join("manifest.json"),
        &json!({"status":"COMPLETE","created_at":chrono::Utc::now(),"artifact_hashes":hashes,"trainer_sha256":format!("{:x}",digest.finalize()),"source_manifest_sha256":sha(&input.join("manifest.json"))?,"actionable":false}),
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn chronological_selection_and_calibration_are_isolated() {
        assert_eq!(split_bounds(857).unwrap(), [299, 514, 599, 685]);
        assert!(split_bounds(100).is_err());
    }
    #[test]
    fn training_normalization_does_not_depend_on_prediction_inputs() {
        let x = (0..100).map(|i| vec![i as f64]).collect::<Vec<_>>();
        let y = (0..100).map(|i| f64::from(i > 50)).collect::<Vec<_>>();
        let model = fit_logistic(&x, &y, vec!["x".into()], 0.1).unwrap();
        assert_eq!(model.means, [49.5]);
        let copy: LogisticModel =
            serde_json::from_slice(&serde_json::to_vec(&model).unwrap()).unwrap();
        assert_eq!(
            model.predict(&[20.]).unwrap(),
            copy.predict(&[20.]).unwrap()
        );
        assert!(fit_logistic(&x, &vec![1.; 100], vec!["x".into()], 0.1).is_err());
    }
    #[test]
    fn current_or_future_base_cutoff_rejected_before_prediction() {
        let model = LogisticModel {
            feature_names: vec!["x".into()],
            means: vec![0.],
            scales: vec![1.],
            coefficients: vec![0., 1.],
            l2: 0.1,
            actionable: false,
        };
        let p = PhaseRow {
            event_id: "x".into(),
            window_start_ms: 1000000,
            target_settlement_ms: 1600000,
            elapsed_seconds: 120,
            collector_protocol: "legacy-unversioned".into(),
            collector_build_sha: "legacy-unversioned".into(),
            features: vec![0.; 20],
            up_bps: 0.,
            down_bps: 0.,
            actionable: false,
        };
        let w = Window {
            event_id: "x".into(),
            m2: p.clone(),
            m3: p,
            actual_up: true,
        };
        let base = BaseModels {
            m2: model.clone(),
            m3: model,
            paths: Vec::new(),
            trained_through_ms: w.m2.window_start_ms,
            actionable: false,
        };
        assert!(evidence(&base, &w)
            .unwrap_err()
            .to_string()
            .contains("current/future"));
    }
}
