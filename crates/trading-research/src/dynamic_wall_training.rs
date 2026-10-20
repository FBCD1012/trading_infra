//! Four chronological UTC-date blocks: expert -> gate -> calibration -> test.
//! No test-driven hyperparameter choice, no online promotion.
use crate::{
    dynamic_wall_gate::{DynamicGate, GateRow},
    dynamic_wall_lifecycle::{project_episode, LifecyclePoint},
    joint_microstructure_rebuild::model::Model,
};
use anyhow::{ensure, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use trading_core::probability_metrics::{
    optional_binary_auc, probability_diagnostics, BinaryForecastObservation,
    ProbabilityMetricPolicy,
};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TrainingRow {
    pub window_start_ms: i64,
    pub target_ms: i64,
    pub base_trained_through_ms: i64,
    pub base: f64,
    /// Recorded original joint context, not labels or wall outcomes after cutoff.
    pub context: Vec<f64>,
    pub context_available_at_ms: i64,
    pub source_sha256: Vec<String>,
    pub lifecycle: Vec<LifecyclePoint>,
    pub actual_up: bool,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct IsotonicCalibration {
    blocks: Vec<(f64, f64, usize)>,
}
impl IsotonicCalibration {
    pub fn fit(rows: &[(f64, bool)]) -> Result<Self> {
        ensure!(
            !rows.is_empty()
                && rows
                    .iter()
                    .all(|(p, _)| p.is_finite() && (0.0..=1.).contains(p)),
            "CALIBRATION_INPUT"
        );
        let mut sorted = rows.to_vec();
        sorted.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut groups: Vec<(f64, f64, usize)> = vec![];
        for (p, y) in sorted {
            if groups.last().is_some_and(|b| b.0 == p) {
                let last = groups.last_mut().unwrap();
                last.1 += f64::from(y);
                last.2 += 1;
            } else {
                groups.push((p, f64::from(y), 1));
            }
        }
        let mut blocks: Vec<(f64, f64, usize)> = vec![];
        for group in groups {
            blocks.push(group);
            while blocks.len() >= 2 {
                let n = blocks.len();
                if blocks[n - 2].1 / blocks[n - 2].2 as f64
                    <= blocks[n - 1].1 / blocks[n - 1].2 as f64
                {
                    break;
                }
                let r = blocks.pop().unwrap();
                let l = blocks.last_mut().unwrap();
                l.0 = r.0;
                l.1 += r.1;
                l.2 += r.2;
            }
        }
        Ok(Self { blocks })
    }
    pub fn predict(&self, p: f64) -> Result<f64> {
        ensure!(
            p.is_finite() && (0.0..=1.).contains(&p) && !self.blocks.is_empty(),
            "CALIBRATION_INPUT"
        );
        let b = self
            .blocks
            .iter()
            .find(|b| p <= b.0)
            .unwrap_or(self.blocks.last().unwrap());
        Ok((b.1 / b.2 as f64).clamp(1e-6, 1. - 1e-6))
    }
}

fn expert_probability(model: &Model, x: &[f64]) -> Result<f64> {
    let p = model.predict(x)?;
    Ok(p[0] / (p[0] + p[1]))
}
fn gate_context(x: &[f64], base: f64, expert: f64) -> Vec<f64> {
    let mut a = x.to_vec();
    a.extend([base, expert, expert - base]);
    a
}
pub fn fit_evaluate(rows: &[TrainingRow]) -> Result<Value> {
    ensure!(!rows.is_empty(), "INSUFFICIENT_LIFECYCLE_DATA");
    let width = rows[0].context.len();
    let mut ids = BTreeSet::new();
    let mut xs = vec![];
    let mut rejections: Vec<Option<String>> = vec![];
    for r in rows {
        ensure!(
            ids.insert(r.window_start_ms)
                && r.window_start_ms > r.base_trained_through_ms
                && r.target_ms == r.window_start_ms + 600000
                && r.window_start_ms % 600000 == 0
                && r.context_available_at_ms >= r.window_start_ms
                && r.context_available_at_ms <= r.window_start_ms + 180000
                && r.base.is_finite()
                && (0.0..=1.).contains(&r.base)
                && width > 0
                && r.context.len() == width
                && r.context.iter().all(|x| x.is_finite())
                && !r.source_sha256.is_empty()
                && r.source_sha256
                    .iter()
                    .all(|s| s.len() == 64 && s.bytes().all(|c| c.is_ascii_hexdigit())),
            "TRAINING_ROW_CONTRACT"
        );
        if r.lifecycle.is_empty() {
            xs.push(None);
            rejections.push(Some("LIFECYCLE_HISTORY_MISSING".into()));
            continue;
        }
        let f = match project_episode(&r.lifecycle, r.window_start_ms + 180000, 2000) {
            Ok(f) => f,
            Err(error) => {
                // Invalid wall evidence removes only the enhancement. The original
                // joint forecast and its outcome remain in paired evaluation.
                xs.push(None);
                rejections.push(Some(error.to_string()));
                continue;
            }
        };
        let mut x = r.context.clone();
        x.extend(f.values);
        xs.push(Some(x));
        rejections.push(None);
    }
    ensure!(
        rows.windows(2)
            .all(|p| p[0].window_start_ms < p[1].window_start_ms),
        "TRAINING_ORDER"
    );
    let days = rows
        .iter()
        .map(|r| r.window_start_ms.div_euclid(86400000))
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect::<Vec<_>>();
    ensure!(days.len() >= 4, "INSUFFICIENT_CHRONOLOGICAL_DAYS");
    let n = days.len();
    let train_end = (n / 2).min(n - 3);
    let gate_end = (train_end + (n - train_end) / 2).min(n - 2);
    let cal_end = n - 1;
    let boundaries = [
        days[train_end] * 86400000,
        days[gate_end] * 86400000,
        days[cal_end] * 86400000,
    ];
    let mut blocks = [vec![], vec![], vec![], vec![]];
    for (i, r) in rows.iter().enumerate() {
        let block = boundaries.partition_point(|&t| r.window_start_ms >= t);
        // Embargo any label reaching the next segment's decision/input period.
        if block < 3 && r.target_ms >= boundaries[block] {
            continue;
        }
        blocks[block].push(i);
    }
    let eligible = |b: usize| {
        blocks[b]
            .iter()
            .copied()
            .filter(|&i| xs[i].is_some())
            .collect::<Vec<_>>()
    };
    let train = eligible(0);
    let gate_ids = eligible(1);
    let cal_ids = eligible(2);
    ensure!(
        train.len() >= 40 && gate_ids.len() >= 30 && cal_ids.len() >= 20 && eligible(3).len() >= 20,
        "INSUFFICIENT_ELIGIBLE_SEGMENTS"
    );
    let model = Model::fit(
        &train
            .iter()
            .map(|&i| xs[i].clone().unwrap())
            .collect::<Vec<_>>(),
        &train
            .iter()
            .map(|&i| if rows[i].actual_up { 0 } else { 1 })
            .collect::<Vec<_>>(),
        2,
        40,
        20,
    )?;
    let gate_rows = gate_ids
        .iter()
        .map(|&i| -> Result<GateRow> {
            let x = xs[i].as_ref().unwrap();
            let expert = expert_probability(&model, x)?;
            Ok(GateRow {
                x: gate_context(x, rows[i].base, expert),
                base: rows[i].base,
                expert,
                actual_up: rows[i].actual_up,
            })
        })
        .collect::<Result<Vec<_>>>()?;
    let gate = DynamicGate::fit(&gate_rows, 1, 15, 0.01)?;
    let predict = |i: usize| -> Result<(f64, f64, f64)> {
        let Some(x) = xs[i].as_ref() else {
            return Ok((rows[i].base, rows[i].base, 0.));
        };
        let expert = expert_probability(&model, x)?;
        let (p, w) = gate.blend(
            rows[i].base,
            Some((expert, &gate_context(x, rows[i].base, expert))),
        )?;
        Ok((p, expert, w))
    };
    let calibration = IsotonicCalibration::fit(
        &cal_ids
            .iter()
            .map(|&i| Ok((predict(i)?.0, rows[i].actual_up)))
            .collect::<Result<Vec<_>>>()?,
    )?;
    let mut predictions = vec![];
    let mut scores = BTreeMap::new();
    for &i in &blocks[3] {
        let (p, expert, w) = predict(i)?;
        let r = &rows[i];
        let eligible = xs[i].is_some();
        predictions.push(json!({"window_start_ms":r.window_start_ms,"target_ms":r.target_ms,"actual_up":r.actual_up,"eligible":eligible,
            "base":r.base,"expert":expert,"fixed_half":if eligible {(r.base+expert)*0.5}else{r.base},"dynamic":p,
            "calibrated":if eligible {calibration.predict(p)?}else{r.base},"weight":w,
            "lifecycle_rejection":rejections[i]}));
    }
    for name in ["base", "fixed_half", "dynamic", "calibrated"] {
        let observations = predictions
            .iter()
            .map(|r| BinaryForecastObservation {
                event_id: r["window_start_ms"].to_string(),
                observation_time_ms: r["window_start_ms"].as_i64().unwrap() + 180000,
                target_time_ms: r["target_ms"].as_i64().unwrap(),
                up_probability: r[name].as_f64().unwrap(),
                actual_up: r["actual_up"].as_bool().unwrap(),
                weight: 1.,
                strata: BTreeMap::new(),
            })
            .collect::<Vec<_>>();
        let mut score = serde_json::to_value(probability_diagnostics(
            &observations,
            &ProbabilityMetricPolicy::m2_compatible(0.6),
        )?)?;
        score["auc"] = json!(optional_binary_auc(
            &observations
                .iter()
                .map(|r| (r.up_probability, f64::from(r.actual_up)))
                .collect::<Vec<_>>()
        ));
        score["corrected"] = json!(predictions
            .iter()
            .filter(
                |r| (r["base"].as_f64().unwrap() >= 0.5) != r["actual_up"].as_bool().unwrap()
                    && (r[name].as_f64().unwrap() >= 0.5) == r["actual_up"].as_bool().unwrap()
            )
            .count());
        score["harmed"] = json!(predictions
            .iter()
            .filter(
                |r| (r["base"].as_f64().unwrap() >= 0.5) == r["actual_up"].as_bool().unwrap()
                    && (r[name].as_f64().unwrap() >= 0.5) != r["actual_up"].as_bool().unwrap()
            )
            .count());
        scores.insert(name, score);
    }
    Ok(
        json!({"protocol":"dynamic_wall_training.v1","research_only":true,"release_approved":false,
        "calibration_policy":"report both raw and calibrated; never choose using protected test labels",
        "fixed_half_note":"same NEW lifecycle expert with constant 0.5, not a reproduction of the frozen static V3 model",
        "split_boundaries_ms":boundaries,"split_window_ids":blocks.map(|b|b.into_iter().map(|i|rows[i].window_start_ms).collect::<Vec<_>>()),
        "lifecycle_rejections":rows.iter().zip(&rejections).filter_map(|(r,reason)|reason.as_ref().map(|reason|json!({"window_start_ms":r.window_start_ms,"reason":reason}))).collect::<Vec<_>>(),
        "expert":model,"gate":gate,"calibration":calibration,"metrics":scores,"predictions":predictions}),
    )
}
