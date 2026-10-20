use super::{
    features::{project_v2 as project, Variant, FEATURE_PROTOCOL_V2},
    model::{Model, Probability},
    splits::chronological,
};
use crate::{fixed_joint_oos::FrozenJoint, raw_joint_model::sha};
use anyhow::{ensure, Context, Result};
use serde_json::{json, Value};
use std::{fs, path::Path};
use trading_infra::storage::atomic_json;

pub fn metrics(y: &[usize], p: &[Probability]) -> Result<Value> {
    ensure!(
        !y.is_empty() && y.len() == p.len() && y.iter().all(|&y| y < 3),
        "METRIC_DIMENSIONS"
    );
    ensure!(
        p.iter().all(
            |p| p.iter().all(|v| v.is_finite() && (0.0..=1.).contains(v))
                && (p.iter().sum::<f64>() - 1.).abs() < 1e-8
        ),
        "METRIC_PROBABILITY"
    );
    let n = y.len() as f64;
    let loss = y
        .iter()
        .zip(p)
        .map(|(&y, p)| -p[y].max(1e-15).ln())
        .sum::<f64>()
        / n;
    let brier = y
        .iter()
        .zip(p)
        .map(|(&y, p)| {
            (0..3)
                .map(|k| (p[k] - f64::from(y == k)).powi(2))
                .sum::<f64>()
        })
        .sum::<f64>()
        / n;
    let positives = y.iter().filter(|&&y| y == 0).count();
    let negatives = y.len() - positives;
    let auc = if positives == 0 || negatives == 0 {
        None
    } else {
        let mut concordance = 0.;
        for (i, &a) in y.iter().enumerate().filter(|(_, a)| **a == 0) {
            let _ = a;
            for (j, _) in y.iter().enumerate().filter(|(_, b)| **b != 0) {
                concordance += if p[i][0] > p[j][0] {
                    1.
                } else if p[i][0] == p[j][0] {
                    0.5
                } else {
                    0.
                };
            }
        }
        Some(concordance / (positives * negatives) as f64)
    };
    let mut bins = [[0.; 3]; 10];
    for (&y, p) in y.iter().zip(p) {
        let i = ((p[0] * 10.) as usize).min(9);
        bins[i][0] += 1.;
        bins[i][1] += p[0];
        bins[i][2] += f64::from(y == 0);
    }
    let ece = bins
        .iter()
        .filter(|b| b[0] > 0.)
        .map(|b| (b[1] - b[2]).abs() / n)
        .sum::<f64>();
    Ok(
        json!({"samples":y.len(),"log_loss":loss,"up_auc":auc,"brier_three_class":brier,"up_brier":y.iter().zip(p).map(|(&y,p)|(p[0]-f64::from(y==0)).powi(2)).sum::<f64>()/n,"up_ece_10_bins":ece,"outcomes":(0..3).map(|k|y.iter().filter(|&&y|y==k).count()).collect::<Vec<_>>()}),
    )
}
fn mix(p: Probability, prior: Probability, w: f64) -> Probability {
    std::array::from_fn(|k| w * p[k] + (1. - w) * prior[k])
}
fn frozen_probability(p: f64) -> Probability {
    [p, 1. - p, 0.]
}
fn loss(y: &[usize], p: &[Probability]) -> f64 {
    y.iter()
        .zip(p)
        .map(|(&y, p)| -p[y].max(1e-15).ln())
        .sum::<f64>()
        / y.len() as f64
}

pub fn train(input: &Path, frozen_path: &Path, output: &Path) -> Result<()> {
    train_split(input, frozen_path, output, None)
}
pub(super) fn train_split(
    input: &Path,
    frozen_path: &Path,
    output: &Path,
    split: Option<super::splits::Split>,
) -> Result<()> {
    ensure!(!output.exists(), "IMMUTABLE_OUTPUT_EXISTS");
    let report: Value = serde_json::from_slice(&fs::read(input.join("report.json"))?)?;
    let frozen = FrozenJoint::load(frozen_path)?;
    ensure!(
        report["schema_version"] == "joint_microstructure_hybrid.v1"
            && report["dataset_sha256"] == sha(&input.join("dataset.json"))?
            && report["frozen_joint_sha256"] == sha(frozen_path)?,
        "DATASET_IDENTITY"
    );
    let rows: Vec<Value> = serde_json::from_slice(&fs::read(input.join("dataset.json"))?)?;
    let starts = rows
        .iter()
        .map(|r| r["window_start_ms"].as_i64().context("START"))
        .collect::<Result<Vec<_>>>()?;
    let targets = rows
        .iter()
        .map(|r| r["target_ms"].as_i64().context("TARGET"))
        .collect::<Result<Vec<_>>>()?;
    let default_split = chronological(&starts, &targets)?;
    let splits = split.unwrap_or(default_split);
    let labels = rows
        .iter()
        .map(|r| r["outcome"].as_u64().map(|v| v as usize).context("OUTCOME"))
        .collect::<Result<Vec<_>>>()?;
    let y = |ids: &[usize]| ids.iter().map(|&i| labels[i]).collect::<Vec<_>>();
    ensure!(
        labels.iter().all(|&y| y < 2),
        "NONFLAT_COMPARATOR_COHORT_REQUIRED"
    );
    let train_y = y(&splits.train);
    let tune_y = y(&splits.tuning);
    let cal_y = y(&splits.calibration);
    let test_y = y(&splits.test);
    let prior = std::array::from_fn(|k| {
        (train_y.iter().filter(|&&v| v == k).count() as f64 + 1.) / (train_y.len() as f64 + 3.)
    });
    fs::create_dir_all(output)?;
    atomic_json::write_pretty(
        &output.join("protocol.json"),
        &json!({"feature_protocol":FEATURE_PROTOCOL_V2,"wall_distance_encoding":"absent=0; present=1/(1+distance_bps); presence retained","algorithm":"probability_space_brier_gradient_boosting","grid_depth":[1,2],"grid_rounds":[0,20,40],"grid_min_leaf":[20,40],"learning_rate":0.1,"leaf_l2":10.,"selection":"tuning log loss only","calibration":"independent prior shrinkage, weights 0,.25,.5,.75,1","high_confidence_threshold":0.8,"target":"original T0+600","future_oos":false,"actionable":false}),
    )?;
    atomic_json::write_pretty(&output.join("splits.json"), &splits)?;
    let old = rows
        .iter()
        .map(|r| {
            let p = r["frozen_joint_probability"].as_f64().context("ANCHOR")?;
            Ok(frozen_probability(p))
        })
        .collect::<Result<Vec<_>>>()?;
    let old_test = splits.test.iter().map(|&i| old[i]).collect::<Vec<_>>();
    let mut scores = vec![
        json!({"model":"frozen_joint","test":metrics(&test_y,&old_test)?,"flat_handling":"exact original binary probability; nonflat replay cohort only"}),
    ];
    let mut predictions=splits.test.iter().map(|&i|json!({"window_start_ms":starts[i],"target_ms":targets[i],"outcome":labels[i],"frozen_joint":old[i]})).collect::<Vec<_>>();
    for (name, variant) in [
        ("rebuilt_joint", Variant::Base),
        ("rebuilt_trade", Variant::Trade),
        ("rebuilt_wall", Variant::Wall),
        ("rebuilt_trade_wall", Variant::TradeWall),
    ] {
        let mut names = vec![];
        let mut x = vec![];
        for row in &rows {
            let (n, v) = project(row, variant, frozen.cutoff())?;
            if names.is_empty() {
                names = n
            } else {
                ensure!(names == n, "FEATURE_NAME_DRIFT");
            }
            x.push(v);
        }
        let training = splits
            .train
            .iter()
            .map(|&i| x[i].clone())
            .collect::<Vec<_>>();
        let predict = |m: &Model, ids: &[usize]| {
            ids.iter()
                .map(|&i| m.predict(&x[i]))
                .collect::<Result<Vec<_>>>()
        };
        let mut best = None;
        let mut best_loss = f64::INFINITY;
        let mut search = vec![];
        for depth in [1, 2] {
            for rounds in [0, 20, 40] {
                for leaf in [20, 40] {
                    if rounds == 0 && (depth != 1 || leaf != 20) {
                        continue;
                    }
                    let m = Model::fit(&training, &train_y, depth, rounds, leaf)?;
                    let l = loss(&tune_y, &predict(&m, &splits.tuning)?);
                    search.push(
                        json!({"depth":depth,"rounds":rounds,"min_leaf":leaf,"tuning_log_loss":l}),
                    );
                    if l < best_loss {
                        best_loss = l;
                        best = Some((m, depth, rounds, leaf));
                    }
                }
            }
        }
        let (m, depth, rounds, leaf) = best.context("NO_MODEL")?;
        let cal = predict(&m, &splits.calibration)?;
        let mut weight = 1.;
        let mut best_cal = loss(&cal_y, &cal);
        for w in [0., 0.25, 0.5, 0.75] {
            let l = loss(
                &cal_y,
                &cal.iter().map(|&p| mix(p, prior, w)).collect::<Vec<_>>(),
            );
            if l < best_cal {
                best_cal = l;
                weight = w;
            }
        }
        let raw = predict(&m, &splits.test)?;
        let calibrated = raw
            .iter()
            .map(|&p| mix(p, prior, weight))
            .collect::<Vec<_>>();
        let mut repaired = 0;
        let mut harmed = 0;
        let mut old_high_wrong = 0;
        let mut high_repaired = 0;
        for (j, &label) in test_y.iter().enumerate() {
            let old_correct = usize::from(old_test[j][1] > old_test[j][0]) == label;
            let new_correct = usize::from(calibrated[j][1] > calibrated[j][0]) == label;
            if !old_correct && new_correct {
                repaired += 1;
            }
            if old_correct && !new_correct {
                harmed += 1;
            }
            if !old_correct && old_test[j][0].max(old_test[j][1]) >= 0.8 {
                old_high_wrong += 1;
                if new_correct {
                    high_repaired += 1;
                }
            }
            predictions[j][name] = json!(calibrated[j]);
            predictions[j][format!("{name}_raw")] = json!(raw[j]);
        }
        scores.push(json!({"model":name,"selected_depth":depth,"selected_rounds":rounds,"selected_min_leaf":leaf,"feature_count":names.len(),"calibration_weight":weight,"raw_test":metrics(&test_y,&raw)?,"test":metrics(&test_y,&calibrated)?,"old_wrong_new_right":repaired,"old_right_new_wrong":harmed,"old_high_confidence_wrong":old_high_wrong,"high_confidence_repaired":high_repaired,"search":search}));
        atomic_json::write_pretty(
            &output.join(format!("{name}.json")),
            &json!({"schema_version":"joint_microstructure_boost.v2","feature_protocol":FEATURE_PROTOCOL_V2,"model":m,"feature_names":names,"variant":variant,"calibration_weight":weight,"prior":prior,"trained_through_ms":targets[*splits.train.last().unwrap()],"selected_through_ms":targets[*splits.tuning.last().unwrap()],"calibrated_through_ms":targets[*splits.calibration.last().unwrap()],"frozen_joint_sha256":sha(frozen_path)?,"actionable":false}),
        )?;
    }
    atomic_json::write_pretty(&output.join("predictions.json"), &predictions)?;
    atomic_json::write_pretty(
        &output.join("report.json"),
        &json!({"schema_version":"joint_microstructure_rebuild_report.v1","dataset_sha256":report["dataset_sha256"],"rows":rows.len(),"train_rows":train_y.len(),"tuning_rows":tune_y.len(),"calibration_rows":cal_y.len(),"test_rows":test_y.len(),"purged_rows":splits.purged.len(),"source_tier":report["source_tier"],"results":scores,"predictions_sha256":sha(&output.join("predictions.json"))?,"future_oos":false,"actionable":false,"evaluation_status":"INSPECTED_HISTORICAL_DEVELOPMENT_TAIL","limitations":report["limitations"],"prior_control":metrics(&test_y,&vec![prior;test_y.len()])?}),
    )?;
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn frozen_comparator_preserves_original_probability() {
        assert_eq!(frozen_probability(0.8)[0], 0.8);
        assert_eq!(frozen_probability(0.8)[2], 0.);
    }
    #[test]
    fn metrics_use_explicit_binary_and_multiclass_contracts() {
        let s = metrics(&[0, 1], &[[0.8, 0.2, 0.], [0.2, 0.8, 0.]]).unwrap();
        assert!((s["log_loss"].as_f64().unwrap() + 0.8_f64.ln()).abs() < 1e-12);
        assert_eq!(s["up_auc"], 1.);
        assert!((s["brier_three_class"].as_f64().unwrap() - 0.08).abs() < 1e-12);
        assert_eq!(
            metrics(&[0], &[[0.5, 0.5, 0.]]).unwrap()["up_auc"],
            Value::Null
        );
    }
    #[test]
    fn mismatched_probability_rows_are_rejected() {
        assert!(metrics(&[0], &[]).is_err());
        assert!(metrics(&[0], &[[0.8, 0.8, 0.]]).is_err());
    }
}
