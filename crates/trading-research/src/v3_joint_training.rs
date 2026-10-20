//! Prior-only model/weight selection. Test labels are scoring-only.
use crate::{
    joint_microstructure_rebuild::{
        candidate_v3::{base_features, Enhancement, FEATURE_PROTOCOL},
        model::Model,
        splits::{self, Split},
    },
    raw_joint_model::sha,
    v3_joint_dataset::{JointRow, DATASET_PROTOCOL},
};
use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::Path,
};
use trading_core::probability_metrics::{
    binary_log_loss, optional_binary_auc, probability_diagnostics, BinaryForecastObservation,
    ProbabilityMetricPolicy,
};
use trading_infra::storage::atomic_json;

pub const TRAINING_PROTOCOL: &str = "joint_v3_probability_enhancement.v1";
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Prediction {
    pub window_start_ms: i64,
    pub target_ms: i64,
    pub outcome: usize,
    pub eligible: bool,
    pub original: f64,
    pub control: f64,
    pub wall: f64,
    pub control_raw: f64,
    pub wall_raw: f64,
}
pub struct Evaluation {
    pub report: Value,
    pub predictions: Vec<Prediction>,
    pub models: BTreeMap<String, Enhancement>,
}
fn selected(p: &Prediction, name: &str) -> f64 {
    match name {
        "original" => p.original,
        "control" => p.control,
        "wall" => p.wall,
        "control_raw" => p.control_raw,
        "wall_raw" => p.wall_raw,
        _ => unreachable!(),
    }
}
fn metrics(rows: &[&Prediction], name: &str) -> Result<Value> {
    if rows.is_empty() {
        return Ok(json!({"samples":0}));
    }
    let observations = rows
        .iter()
        .map(|r| BinaryForecastObservation {
            event_id: r.window_start_ms.to_string(),
            observation_time_ms: r.window_start_ms + 180000,
            target_time_ms: r.target_ms,
            up_probability: selected(r, name),
            actual_up: r.outcome == 0,
            weight: 1.,
            strata: BTreeMap::new(),
        })
        .collect::<Vec<_>>();
    let mut value = serde_json::to_value(probability_diagnostics(
        &observations,
        &ProbabilityMetricPolicy::m2_compatible(0.8),
    )?)?;
    value["auc"] = json!(optional_binary_auc(
        &observations
            .iter()
            .map(|r| (r.up_probability, f64::from(r.actual_up)))
            .collect::<Vec<_>>()
    ));
    value["samples"] = json!(rows.len());
    value["corrected"] = json!(rows
        .iter()
        .filter(|r| (r.original >= 0.5) != (r.outcome == 0)
            && (selected(r, name) >= 0.5) == (r.outcome == 0))
        .count());
    value["harmed"] = json!(rows
        .iter()
        .filter(|r| (r.original >= 0.5) == (r.outcome == 0)
            && (selected(r, name) >= 0.5) != (r.outcome == 0))
        .count());
    value["changed_probability"] = json!(rows
        .iter()
        .filter(|r| selected(r, name).to_bits() != r.original.to_bits())
        .count());
    // Unique fixed windows are not a claim of statistical independence.
    value["independence_note"] = json!(
        "unique nonoverlapping fixed windows; serial dependence remains; uncertainty clustered by UTC date"
    );
    Ok(value)
}
fn summarize(predictions: &[Prediction]) -> Result<Value> {
    let all = predictions.iter().collect::<Vec<_>>();
    let matched = all
        .iter()
        .copied()
        .filter(|r| r.eligible)
        .collect::<Vec<_>>();
    let mut scores = serde_json::Map::new();
    for name in ["original", "control", "wall", "control_raw", "wall_raw"] {
        scores.insert(
            name.into(),
            json!({"all":metrics(&all,name)?,"matched_v3":metrics(&matched,name)?}),
        );
    }
    let mut days = BTreeMap::<i64, Vec<&Prediction>>::new();
    for r in predictions {
        days.entry(r.window_start_ms.div_euclid(86400000))
            .or_default()
            .push(r);
    }
    let mut dates = BTreeMap::new();
    for (day, rows) in &days {
        let mut m = serde_json::Map::new();
        for name in ["original", "control", "wall"] {
            m.insert(name.into(), metrics(rows, name)?);
        }
        dates.insert(*day, m);
    }
    let mut uncertainty = BTreeMap::new();
    for name in ["control", "wall"] {
        let blocks = days
            .values()
            .map(|rows| {
                (
                    rows.iter()
                        .map(|r| {
                            binary_log_loss(selected(r, name), f64::from(r.outcome == 0), 1e-9)
                                - binary_log_loss(r.original, f64::from(r.outcome == 0), 1e-9)
                        })
                        .sum::<f64>(),
                    rows.len(),
                )
            })
            .collect::<Vec<_>>();
        let interval = if blocks.len() >= 3 {
            let mut rng = 0x12345678u64;
            let mut values = vec![];
            for _ in 0..999 {
                let mut total = 0.;
                let mut n = 0;
                for _ in 0..blocks.len() {
                    rng = rng
                        .wrapping_mul(6364136223846793005)
                        .wrapping_add(1442695040888963407);
                    let b = blocks[(rng >> 32) as usize % blocks.len()];
                    total += b.0;
                    n += b.1;
                }
                values.push(total / n as f64);
            }
            values.sort_by(f64::total_cmp);
            Some([values[24], values[974]])
        } else {
            None
        };
        uncertainty.insert(name,json!({"delta":"candidate minus original log loss; negative is better","resampling":"999 deterministic UTC-date blocks","utc_dates":blocks.len(),"ci95":interval,"warning":"few dates and repeated historical development; not fresh OOS"}));
    }
    Ok(
        json!({"scores":scores,"daily_utc":dates,"uncertainty":uncertainty,"samples":predictions.len(),"matched_v3":matched.len()}),
    )
}
fn validate_split(rows: &[JointRow], s: &Split) -> Result<()> {
    ensure!(
        rows.windows(2)
            .all(|w| w[0].input.window_start_ms < w[1].input.window_start_ms),
        "ROW_ORDER"
    );
    let mut seen = BTreeSet::new();
    let blocks = [&s.train, &s.tuning, &s.calibration, &s.test];
    for block in blocks {
        ensure!(
            !block.is_empty()
                && block.windows(2).all(|w| w[0] < w[1])
                && block.iter().all(|&i| i < rows.len() && seen.insert(i)),
            "SPLIT_IDENTITY"
        );
    }
    for pair in blocks.windows(2) {
        ensure!(
            rows[*pair[0].last().unwrap()].input.target_ms < rows[pair[1][0]].input.window_start_ms,
            "SPLIT_LABEL_OVERLAP"
        );
    }
    for row in rows {
        base_features(&row.input)?;
        ensure!(row.outcome < 2, "NONFLAT_COHORT");
    }
    Ok(())
}
pub fn evaluate(rows: &[JointRow], split: &Split) -> Result<Evaluation> {
    validate_split(rows, split)?;
    let ids = [&split.train, &split.tuning, &split.calibration, &split.test].map(|ids| {
        ids.iter()
            .copied()
            .filter(|&i| rows[i].wall.is_some())
            .collect::<Vec<_>>()
    });
    ensure!(
        ids.iter().zip([120, 30, 20, 20]).all(|(v, n)| v.len() >= n),
        "INSUFFICIENT_MATCHED_BLOCKS"
    );
    let mut predictions = split
        .test
        .iter()
        .map(|&i| {
            let r = &rows[i];
            Prediction {
                window_start_ms: r.input.window_start_ms,
                target_ms: r.input.target_ms,
                outcome: r.outcome,
                eligible: r.wall.is_some(),
                original: r.input.original_probability,
                control: r.input.original_probability,
                wall: r.input.original_probability,
                control_raw: r.input.original_probability,
                wall_raw: r.input.original_probability,
            }
        })
        .collect::<Vec<_>>();
    let mut models = BTreeMap::new();
    let mut details = BTreeMap::new();
    for name in ["control", "wall"] {
        let mut vectors = vec![];
        let mut names: Option<Vec<String>> = None;
        for row in rows {
            let base = base_features(&row.input)?;
            let v = if name == "control" {
                row.wall.as_ref().map(|_| base)
            } else {
                row.wall.clone()
            };
            if let Some(v) = &v {
                ensure!(
                    v.protocol == FEATURE_PROTOCOL
                        && v.names.len() == v.values.len()
                        && v.values.iter().all(|v| v.is_finite()),
                    "FEATURE_CONTRACT"
                );
                if let Some(n) = &names {
                    ensure!(*n == v.names, "FEATURE_NAME_DRIFT");
                } else {
                    names = Some(v.names.clone());
                }
            }
            vectors.push(v);
        }
        let names = names.context("NO_FEATURES")?;
        let x = ids[0]
            .iter()
            .map(|&i| vectors[i].as_ref().unwrap().values.clone())
            .collect::<Vec<_>>();
        let y = ids[0].iter().map(|&i| rows[i].outcome).collect::<Vec<_>>();
        let loss = |model: &Enhancement, ids: &[usize]| -> Result<f64> {
            Ok(ids
                .iter()
                .map(|&i| {
                    Ok(binary_log_loss(
                        model.predict(rows[i].input.original_probability, vectors[i].as_ref())?,
                        f64::from(rows[i].outcome == 0),
                        1e-9,
                    ))
                })
                .collect::<Result<Vec<f64>>>()?
                .iter()
                .sum::<f64>()
                / ids.len() as f64)
        };
        let mut best: Option<(Model, usize, usize, usize)> = None;
        let mut best_loss = f64::INFINITY;
        let mut search = vec![];
        for depth in [1, 2] {
            for rounds in [0, 20, 40] {
                for leaf in [20, 40] {
                    if rounds == 0 && (depth != 1 || leaf != 20) {
                        continue;
                    }
                    let model = Model::fit(&x, &y, depth, rounds, leaf)?;
                    let expert = Enhancement::new(names.clone(), model.clone(), 1.)?;
                    let l = loss(&expert, &ids[1])?;
                    search.push(
                        json!({"depth":depth,"rounds":rounds,"leaf":leaf,"tuning_log_loss":l}),
                    );
                    if l < best_loss {
                        best_loss = l;
                        best = Some((model, depth, rounds, leaf));
                    }
                }
            }
        }
        let (model, depth, rounds, leaf) = best.context("NO_MODEL")?;
        let raw = Enhancement::new(names.clone(), model.clone(), 1.)?;
        let mut weight = 0.;
        let mut calibrated = Enhancement::new(names.clone(), model.clone(), 0.)?;
        let mut cal_loss = loss(&calibrated, &ids[2])?;
        let mut weights = vec![json!({"weight":0.,"log_loss":cal_loss})];
        for w in [0.25, 0.5, 0.75, 1.] {
            let candidate = Enhancement::new(names.clone(), model.clone(), w)?;
            let l = loss(&candidate, &ids[2])?;
            weights.push(json!({"weight":w,"log_loss":l}));
            if l < cal_loss - 1e-12 {
                cal_loss = l;
                weight = w;
                calibrated = candidate;
            }
        }
        for (p, &i) in predictions.iter_mut().zip(&split.test) {
            let final_p =
                calibrated.predict(rows[i].input.original_probability, vectors[i].as_ref())?;
            let raw_p = raw.predict(rows[i].input.original_probability, vectors[i].as_ref())?;
            if name == "control" {
                p.control = final_p;
                p.control_raw = raw_p;
            } else {
                p.wall = final_p;
                p.wall_raw = raw_p;
            }
        }
        details.insert(name,json!({"selected_depth":depth,"selected_rounds":rounds,"selected_min_leaf":leaf,"weight":weight,"feature_count":names.len(),"tuning_search":search,"calibration_search":weights,
            "trained_through_ms":rows[*ids[0].last().unwrap()].input.target_ms,"selected_through_ms":rows[*ids[1].last().unwrap()].input.target_ms,"calibrated_through_ms":rows[*ids[2].last().unwrap()].input.target_ms}));
        models.insert(name.into(), calibrated);
    }
    let mut report = summarize(&predictions)?;
    report["selection"] = json!(details);
    report["matched_block_counts"] = json!(ids.each_ref().map(|v| v.len()));
    report["matched_utc_date_counts"] = json!(ids.each_ref().map(|v| {
        v.iter()
            .map(|&i| rows[i].input.window_start_ms.div_euclid(86400000))
            .collect::<BTreeSet<_>>()
            .len()
    }));
    report["split"] = serde_json::to_value(split)?;
    Ok(Evaluation {
        report,
        predictions,
        models,
    })
}

pub fn evaluate_daily(rows: &[JointRow], split: &Split) -> Result<Evaluation> {
    validate_split(rows, split)?;
    let dates = split
        .train
        .iter()
        .filter(|&&i| rows[i].wall.is_some())
        .map(|&i| rows[i].input.window_start_ms.div_euclid(86400000))
        .collect::<BTreeSet<_>>();
    ensure!(dates.len() >= 3, "INSUFFICIENT_MATCHED_TRAIN_DATES");
    evaluate(rows, split)
}

pub fn train(dataset: &Path, output: &Path) -> Result<()> {
    ensure!(!output.exists(), "IMMUTABLE_OUTPUT_EXISTS");
    let source: Value = serde_json::from_slice(&fs::read(dataset.join("report.json"))?)?;
    ensure!(
        source["schema_version"] == DATASET_PROTOCOL
            && source["status"] == "COMPLETE_RECONSTRUCTION_ONLY"
            && source["dataset_sha256"] == sha(&dataset.join("dataset.json"))?
            && source["frozen_base_sha256"] == sha(&dataset.join("frozen_base.json"))?,
        "DATASET_IDENTITY"
    );
    let original = crate::fixed_joint_oos::FrozenJoint::load(&dataset.join("frozen_base.json"))?;
    let all_rows: Vec<JointRow> = serde_json::from_slice(&fs::read(dataset.join("dataset.json"))?)?;
    for row in &all_rows {
        let b = &row.input;
        base_features(b)?;
        ensure!(b.window_start_ms > original.cutoff(), "FUTURE_ORIGINAL");
        let outcome =
            match trading_core::event_contract::up_contract_outcome(row.strike, row.terminal_price)
            {
                trading_core::event_contract::EventOutcome::Win => 0,
                trading_core::event_contract::EventOutcome::Loss => 1,
                trading_core::event_contract::EventOutcome::Flat => 2,
            };
        ensure!(
            row.outcome == outcome
                && row.strike.is_finite()
                && row.strike > 0.
                && row.terminal_price.is_finite()
                && row.terminal_price > 0.,
            "LABEL_IDENTITY"
        );
        let expected = original.models[2].predict(
            &trading_core::raw_joint_probability::fusion_features(b.p2, b.p3, &b.path, true)?,
        )?;
        ensure!(
            expected.to_bits() == b.original_probability.to_bits(),
            "ORIGINAL_PROBABILITY_CHANGED"
        );
        if let Some(v) = &row.wall {
            let base = base_features(b)?;
            ensure!(
                v.names.starts_with(&base.names)
                    && v.values.starts_with(&base.values)
                    && row.wall_reason.is_none(),
                "WALL_ANCHOR_IDENTITY"
            );
        }
    }
    let rows = all_rows
        .iter()
        .filter(|r| r.outcome < 2)
        .cloned()
        .collect::<Vec<_>>();
    let starts = rows
        .iter()
        .map(|r| r.input.window_start_ms)
        .collect::<Vec<_>>();
    let targets = rows.iter().map(|r| r.input.target_ms).collect::<Vec<_>>();
    let chronological = splits::chronological(&starts, &targets)?;
    fs::create_dir_all(output.parent().context("OUTPUT_PARENT")?)?;
    fs::create_dir(output)?;
    atomic_json::write_pretty_durable_new(
        &output.join("protocol.json"),
        &json!({"schema_version":TRAINING_PROTOCOL,"features":FEATURE_PROTOCOL,"target":"last-at/before T0+600 vs last-at/before T0; nonflat","algorithm":"existing probability-space Brier trees, conditioned on binary UP/DOWN; no new logit transform","grid":{"depth":[1,2],"rounds":[0,20,40],"min_leaf":[20,40],"learning_rate":0.1,"leaf_l2":10},"calibration":"prior independent block selects original/expert probability mixture in [0,.25,.5,.75,1]","cohort":"same qualified V3 subset for control and wall fitting; full base cohort retains exact fallback","minimum_matched_blocks":[120,30,20,20],"source_report":source,"actionable":false,"future_oos":false}),
    )?;
    let result = evaluate(&rows, &chronological)?;
    atomic_json::write_pretty_durable_new(&output.join("chronological.json"), &result.report)?;
    atomic_json::write_pretty_durable_new(
        &output.join("chronological_predictions.json"),
        &result.predictions,
    )?;
    for (name, m) in &result.models {
        atomic_json::write_pretty_durable_new(
            &output.join(format!("{name}_candidate.json")),
            &json!({"schema_version":TRAINING_PROTOCOL,"feature_protocol":FEATURE_PROTOCOL,"frozen_base_sha256":source["frozen_base_sha256"],"dataset_sha256":source["dataset_sha256"],"variant":name,"selection":result.report["selection"][name],"enhancement":m,"frozen_at_ms":chrono::Utc::now().timestamp_millis(),"actionable":false,"release_ready":false,"requires_prospective_validation":true}),
        )?;
    }
    let (folds, mut skipped) = splits::daily(&starts, &targets)?;
    let mut daily = vec![];
    let mut predictions = vec![];
    for (day, split) in folds {
        match evaluate_daily(&rows, &split) {
            Ok(e) => {
                predictions.extend(e.predictions);
                daily.push(json!({"utc_day":day,"report":e.report}));
            }
            Err(e)
                if [
                    "INSUFFICIENT_MATCHED_BLOCKS",
                    "INSUFFICIENT_MATCHED_TRAIN_DATES",
                ]
                .contains(&e.to_string().as_str()) =>
            {
                skipped.push(json!({"utc_day":day,"reason":e.to_string()}))
            }
            Err(e) => return Err(e),
        }
        tracing::info!(
            module = "v3-joint-research",
            event_code = "research.v3_joint.fold_completed",
            utc_day = day,
            "prior-date validation"
        );
    }
    ensure!(
        predictions
            .windows(2)
            .all(|w| w[0].window_start_ms < w[1].window_start_ms),
        "DUPLICATE_DAILY_PREDICTION"
    );
    atomic_json::write_pretty_durable_new(&output.join("daily_folds.json"), &daily)?;
    atomic_json::write_pretty_durable_new(&output.join("daily_predictions.json"), &predictions)?;
    let artifact_sha256 = [
        "protocol.json",
        "chronological.json",
        "chronological_predictions.json",
        "control_candidate.json",
        "wall_candidate.json",
        "daily_folds.json",
        "daily_predictions.json",
    ]
    .into_iter()
    .map(|name| Ok((name, sha(&output.join(name))?)))
    .collect::<Result<BTreeMap<_, _>>>()?;
    let report = json!({"schema_version":TRAINING_PROTOCOL,"status":"COMPLETE_DEVELOPMENT_VALIDATION_ONLY","actionable":false,"release_ready":false,"future_oos":false,"source_tier":"historical receipt-time reconstruction; actual online availability unverified",
        "dataset_sha256":source["dataset_sha256"],"frozen_base_sha256":source["frozen_base_sha256"],"training_binary_sha256":sha(&std::env::current_exe()?)?,"retained_nonflat_windows":rows.len(),"flat_windows_excluded":all_rows.len()-rows.len(),"chronological":result.report,"daily":summarize(&predictions)?,"daily_folds":daily.len(),"skipped_days":skipped,
        "chronological_predictions_sha256":sha(&output.join("chronological_predictions.json"))?,"daily_predictions_sha256":sha(&output.join("daily_predictions.json"))?,"artifact_sha256":artifact_sha256,"decision":"no automatic live replacement; daily folds are development diagnostics, not an additional model-selection set"});
    atomic_json::write_pretty_durable_new(&output.join("report.json"), &report)?;
    Ok(())
}
