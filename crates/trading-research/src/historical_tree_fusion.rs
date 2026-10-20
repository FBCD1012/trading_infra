//! Research-only non-logit conditional probability comparison on causal OOF evidence.
use crate::raw_joint_model::{probability_metrics, sha, Evidence};
use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    fs::File,
    io::{BufRead, BufReader, Write},
    path::Path,
};
use trading_infra::storage::atomic_json;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum TreeNode {
    Leaf {
        up: usize,
        down: usize,
        probability: f64,
    },
    Split {
        feature: usize,
        threshold: f64,
        left: Box<TreeNode>,
        right: Box<TreeNode>,
    },
}

impl TreeNode {
    pub fn fit(x: &[Vec<f64>], y: &[bool], max_depth: usize, min_leaf: usize) -> Result<Self> {
        ensure!(
            max_depth > 0
                && max_depth <= 6
                && min_leaf > 0
                && x.len() == y.len()
                && x.len() >= 2 * min_leaf
                && !x[0].is_empty(),
            "invalid tree training dimensions"
        );
        let width = x[0].len();
        ensure!(
            x.iter()
                .all(|row| row.len() == width && row.iter().all(|v| v.is_finite())),
            "invalid tree input"
        );
        Ok(fit_node(
            x,
            y,
            &(0..x.len()).collect::<Vec<_>>(),
            0,
            max_depth,
            min_leaf,
        ))
    }

    pub fn predict(&self, x: &[f64]) -> Result<f64> {
        ensure!(
            x.iter().all(|v| v.is_finite()),
            "invalid tree prediction input"
        );
        match self {
            Self::Leaf { probability, .. } => Ok(*probability),
            Self::Split {
                feature,
                threshold,
                left,
                right,
            } => {
                let value = x
                    .get(*feature)
                    .ok_or_else(|| anyhow::anyhow!("tree feature missing"))?;
                if value <= threshold {
                    left.predict(x)
                } else {
                    right.predict(x)
                }
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct TimeSplit {
    train_end: usize,
    selection_start: usize,
    selection_end: usize,
    test_start: usize,
}

fn time_split(starts: &[i64]) -> Result<TimeSplit> {
    ensure!(
        starts.len() >= 30 && starts.windows(2).all(|w| w[0] < w[1]),
        "invalid or too-short OOF clock"
    );
    let n = starts.len();
    let train_end = n * 60 / 100;
    let selection_end = n * 80 / 100;
    let mut selection_start = train_end;
    while selection_start < selection_end
        && starts[selection_start] < starts[train_end - 1] + 1_200_000
    {
        selection_start += 1;
    }
    let mut test_start = selection_end;
    while test_start < n && starts[test_start] < starts[selection_end - 1] + 1_200_000 {
        test_start += 1;
    }
    ensure!(
        selection_start < selection_end && test_start < n,
        "empty embargoed selection/test split"
    );
    Ok(TimeSplit {
        train_end,
        selection_start,
        selection_end,
        test_start,
    })
}

fn features(e: &Evidence, with_path: bool) -> Result<Vec<f64>> {
    ensure!(
        (0.0..=1.0).contains(&e.p2) && (0.0..=1.0).contains(&e.p3),
        "invalid base probability"
    );
    let mut x = vec![e.p2, e.p3];
    if with_path {
        ensure!(
            e.path.len() == 9 && e.path.iter().all(|v| v.is_finite()),
            "invalid path summary"
        );
        // Chosen before scoring: P80 upside/downside, asymmetry, its change, width change.
        x.extend([e.path[1], e.path[4], e.path[6], e.path[7], e.path[8]]);
    }
    Ok(x)
}

/// Fixed-parameter exploratory comparison. Test is held out from fitting and
/// feature selection; no calibration or promotion follows from this run.
pub fn compare_oof(input: &Path, output: &Path) -> Result<()> {
    ensure!(!output.exists(), "immutable comparison output exists");
    let report: Value = atomic_json::read(&input.join("report.json"))?;
    ensure!(
        report["schema_version"] == "historical_research_oof.v1"
            && report["status"] == "COMPLETE_RESEARCH_ONLY"
            && report["actionable"] == false,
        "invalid causal OOF report"
    );
    let file = input.join("evidence.jsonl");
    let evidence_sha = sha(&file)?;
    ensure!(
        report["evidence_sha256"].as_str() == Some(evidence_sha.as_str()),
        "OOF SHA mismatch"
    );
    let rows: Vec<Evidence> = BufReader::new(File::open(&file)?)
        .lines()
        .map(|line| -> Result<Evidence> {
            let v: Value = serde_json::from_str(&line?)?;
            ensure!(
                v["schema_version"] == "historical_research_oof.v1"
                    && v["online_availability_verified"] == false
                    && v["actionable"] == false,
                "invalid OOF evidence row"
            );
            let e: Evidence = serde_json::from_value(v["evidence"].clone())?;
            ensure!(
                e.base_trained_through_ms < e.window_start_ms
                    && v["trained_through_ms"].as_i64() == Some(e.base_trained_through_ms),
                "OOF model cutoff violation"
            );
            Ok(e)
        })
        .collect::<Result<_>>()?;
    ensure!(
        report["oof_rows"].as_u64() == Some(rows.len() as u64),
        "OOF row count mismatch"
    );
    let times: Vec<_> = rows.iter().map(|e| e.window_start_ms).collect();
    let split = time_split(&times)?;
    let training = &rows[..split.train_end];
    let x_direction = training
        .iter()
        .map(|e| features(e, false))
        .collect::<Result<Vec<_>>>()?;
    let x_path = training
        .iter()
        .map(|e| features(e, true))
        .collect::<Result<Vec<_>>>()?;
    let labels = training.iter().map(|e| e.actual_up).collect::<Vec<_>>();
    let direction_tree = TreeNode::fit(&x_direction, &labels, 3, 40)?;
    let path_tree = TreeNode::fit(&x_path, &labels, 3, 40)?;
    if let Some(parent) = output.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::create_dir(output)?;
    atomic_json::write_pretty_durable_new(
        &output.join("models.json"),
        &json!({
            "schema_version":"historical_tree_fusion.v1",
            "feature_names_direction":["p2","p3"],
            "feature_names_path":["p2","p3","log_up_p80","log_down_p80","p80_asymmetry","p80_asymmetry_change","log_p80_width_change"],
            "max_depth":3,"min_leaf":40,"leaf_prior_up":2,"leaf_prior_down":2,
            "direction_tree":direction_tree,"path_tree":path_tree,
            "actionable":false,"release_ready":false
        }),
    )?;
    let mut predictions = File::create(output.join("predictions.jsonl"))?;
    let mut metrics = serde_json::Map::new();
    for (partition, part) in [
        (
            "selection",
            &rows[split.selection_start..split.selection_end],
        ),
        ("test", &rows[split.test_start..]),
    ] {
        let mut m3 = Vec::new();
        let mut direction = Vec::new();
        let mut path = Vec::new();
        for e in part {
            let pd = direction_tree.predict(&features(e, false)?)?;
            let pp = path_tree.predict(&features(e, true)?)?;
            m3.push(e.p3);
            direction.push(pd);
            path.push(pp);
            serde_json::to_writer(
                &mut predictions,
                &json!({
                    "schema_version":"historical_tree_comparison_prediction.v1",
                    "partition":partition,"event_id":e.event_id,
                    "window_start_ms":e.window_start_ms,"actual_up":e.actual_up,
                    "m3":e.p3,"direction_tree":pd,"path_tree":pp,
                    "source_oof_sha256":evidence_sha,"actionable":false
                }),
            )?;
            predictions.write_all(b"\n")?;
        }
        metrics.insert(
            partition.to_owned(),
            json!({
                "n":part.len(),
                "m3":probability_metrics(part,&m3)?,
                "direction_tree":probability_metrics(part,&direction)?,
                "path_tree":probability_metrics(part,&path)?
            }),
        );
    }
    predictions.sync_all()?;
    ensure!(
        sha(&file)? == evidence_sha,
        "OOF source changed during comparison"
    );
    atomic_json::write_pretty_durable_new(
        &output.join("report.json"),
        &json!({
            "schema_version":"historical_tree_fusion_comparison.v1",
            "status":"COMPLETE_EXPLORATORY",
            "oof_rows":rows.len(),
            "train_rows":training.len(),
            "selection_rows":split.selection_end-split.selection_start,
            "test_rows":rows.len()-split.test_start,
            "train_through_ms":training.last().context("empty training")?.target_settlement_ms,
            "selection_first_ms":rows[split.selection_start].window_start_ms,
            "test_first_ms":rows[split.test_start].window_start_ms,
            "embargo_ms":600_000,
            "metrics":metrics,
            "oof_evidence_sha256":evidence_sha,
            "models_sha256":sha(&output.join("models.json"))?,
            "predictions_sha256":sha(&output.join("predictions.jsonl"))?,
            "base_family":"raw_joint_full20_research.v1",
            "same_as_deployed_m2_m3":false,
            "same_as_latest_selected_path":false,
            "future_oos":false,"online_availability_verified":false,
            "calibrated":false,"actionable":false,"release_ready":false,
            "caveats":["This compares shallow tree candidates on research OOF bases, not the deployed frozen M2/M3 and selected Path.",
                "The September 9-17 segment was inspected during development and overlaps this retrospective test partition, so this is not a pristine holdout.",
                "No test result authorizes promotion; archival event time cannot verify live receive time."]
        }),
    )?;
    Ok(())
}

fn impurity(up: usize, count: usize) -> f64 {
    let p = up as f64 / count as f64;
    2.0 * p * (1.0 - p)
}

fn fit_node(
    x: &[Vec<f64>],
    y: &[bool],
    ids: &[usize],
    depth: usize,
    max_depth: usize,
    min_leaf: usize,
) -> TreeNode {
    let up = ids.iter().filter(|&&i| y[i]).count();
    let count = ids.len();
    let leaf = || TreeNode::Leaf {
        up,
        down: count - up,
        probability: (up as f64 + 2.0) / (count as f64 + 4.0),
    };
    if depth >= max_depth || count < 2 * min_leaf || up == 0 || up == count {
        return leaf();
    }
    let parent = impurity(up, count);
    let mut best: Option<(f64, usize, f64)> = None;
    for feature in 0..x[0].len() {
        let mut sorted = ids
            .iter()
            .map(|&i| (x[i][feature], y[i]))
            .collect::<Vec<_>>();
        sorted.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut left_up = 0;
        for n_left in 1..count {
            if sorted[n_left - 1].1 {
                left_up += 1;
            }
            let n_right = count - n_left;
            if n_left < min_leaf || n_right < min_leaf || sorted[n_left - 1].0 == sorted[n_left].0 {
                continue;
            }
            let right_up = up - left_up;
            let weighted = (n_left as f64 * impurity(left_up, n_left)
                + n_right as f64 * impurity(right_up, n_right))
                / count as f64;
            let gain = parent - weighted;
            if gain > best.map_or(1e-12, |b| b.0 + 1e-12) {
                best = Some((
                    gain,
                    feature,
                    sorted[n_left - 1].0 + (sorted[n_left].0 - sorted[n_left - 1].0) / 2.0,
                ));
            }
        }
    }
    let Some((_, feature, threshold)) = best else {
        return leaf();
    };
    let (left_ids, right_ids): (Vec<_>, Vec<_>) = ids
        .iter()
        .copied()
        .partition(|&i| x[i][feature] <= threshold);
    if left_ids.len() < min_leaf || right_ids.len() < min_leaf {
        return leaf();
    }
    TreeNode::Split {
        feature,
        threshold,
        left: Box::new(fit_node(x, y, &left_ids, depth + 1, max_depth, min_leaf)),
        right: Box::new(fit_node(x, y, &right_ids, depth + 1, max_depth, min_leaf)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tree_learns_path_condition_without_logit_mixing() {
        let x = vec![
            vec![0.6, 0.6, -1.0],
            vec![0.6, 0.6, -0.9],
            vec![0.6, 0.6, -0.8],
            vec![0.6, 0.6, 0.8],
            vec![0.6, 0.6, 0.9],
            vec![0.6, 0.6, 1.0],
        ];
        let y = [false, false, false, true, true, true];
        let tree = TreeNode::fit(&x, &y, 2, 2).unwrap();
        assert!(tree.predict(&[0.6, 0.6, -0.7]).unwrap() < 0.5);
        assert!(tree.predict(&[0.6, 0.6, 0.7]).unwrap() > 0.5);
    }

    #[test]
    fn tree_rejects_invalid_or_tiny_training_data() {
        assert!(TreeNode::fit(&[vec![0.1], vec![f64::NAN]], &[false, true], 2, 1).is_err());
        assert!(TreeNode::fit(&[vec![0.1]], &[false], 2, 2).is_err());
    }

    #[test]
    fn time_split_embargoes_ten_minute_labels() {
        let starts: Vec<_> = (0..100).map(|i| i * 600_000).collect();
        let split = time_split(&starts).unwrap();
        assert_eq!(split.train_end, 60);
        assert_eq!(split.selection_start, 61);
        assert_eq!(split.selection_end, 80);
        assert_eq!(split.test_start, 81);
        assert!(time_split(&[0, 600_000, 600_000]).is_err());
    }
}
