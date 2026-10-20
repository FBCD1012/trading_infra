//! Chronological cross-fitted trade/wall experts and phase-specific direction stack.
use crate::{microstructure_joint_data::JointSample, raw_joint_model::sha};
use anyhow::{ensure, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{collections::BTreeMap, fs, path::Path};
use trading_core::probability_metrics::optional_binary_auc;
use trading_infra::storage::atomic_json;

#[path = "preserved_joint_enhancement.rs"]
pub mod preserved_joint;

type Probability = [f64; 3];
#[derive(Clone, Serialize, Deserialize)]
enum Node {
    Leaf {
        probability: Probability,
    },
    Split {
        feature: usize,
        threshold: f64,
        left: Box<Node>,
        right: Box<Node>,
    },
}
fn prior(y: &[usize]) -> Probability {
    let mut c = [0.5; 3];
    for &v in y {
        c[v] += 1.;
    }
    let n = c.iter().sum::<f64>();
    c.map(|v| v / n)
}
fn impurity(c: Probability) -> f64 {
    let n = c.iter().sum::<f64>();
    if n == 0. {
        0.
    } else {
        n - c.iter().map(|v| v * v / n).sum::<f64>()
    }
}
impl Node {
    fn fit(
        x: &[Vec<f64>],
        y: &[usize],
        ids: &[usize],
        depth: usize,
        leaf: usize,
        base: Probability,
    ) -> Self {
        let mut counts = [0.; 3];
        for &i in ids {
            counts[y[i]] += 1.;
        }
        let finish = || Self::Leaf {
            probability: std::array::from_fn(|k| {
                (counts[k] + 8. * base[k]) / (ids.len() as f64 + 8.)
            }),
        };
        if depth == 0 || ids.len() < 2 * leaf {
            return finish();
        }
        let mut best = None;
        let mut best_gain = 1e-10;
        for f in 0..x[0].len() {
            let mut order = ids.to_vec();
            order.sort_by(|&a, &b| x[a][f].total_cmp(&x[b][f]).then(a.cmp(&b)));
            let mut left = [0.; 3];
            for k in 1..order.len() {
                left[y[order[k - 1]]] += 1.;
                if k < leaf || order.len() - k < leaf || x[order[k - 1]][f] == x[order[k]][f] {
                    continue;
                }
                // Bounded candidate set, chosen from training order statistics only.
                if k % (order.len() / 32).max(1) != 0 {
                    continue;
                }
                let right = std::array::from_fn(|c| counts[c] - left[c]);
                let gain = impurity(counts) - impurity(left) - impurity(right);
                if gain > best_gain {
                    best_gain = gain;
                    best = Some((f, x[order[k - 1]][f]));
                }
            }
        }
        let Some((feature, threshold)) = best else {
            return finish();
        };
        let (left, right): (Vec<_>, Vec<_>) = ids
            .iter()
            .copied()
            .partition(|&i| x[i][feature] <= threshold);
        Self::Split {
            feature,
            threshold,
            left: Box::new(Self::fit(x, y, &left, depth - 1, leaf, base)),
            right: Box::new(Self::fit(x, y, &right, depth - 1, leaf, base)),
        }
    }
    fn predict(&self, x: &[f64]) -> Probability {
        match self {
            Self::Leaf { probability } => *probability,
            Self::Split {
                feature,
                threshold,
                left,
                right,
            } => {
                if x[*feature] <= *threshold {
                    left.predict(x)
                } else {
                    right.predict(x)
                }
            }
        }
    }
}
#[derive(Clone, Serialize, Deserialize)]
struct Forest {
    width: usize,
    trees: Vec<Node>,
}
fn random(seed: &mut u64) -> u64 {
    *seed ^= *seed << 13;
    *seed ^= *seed >> 7;
    *seed ^= *seed << 17;
    *seed
}
impl Forest {
    fn fit(x: &[Vec<f64>], y: &[usize], depth: usize, leaf: usize) -> Result<Self> {
        ensure!(
            x.len() == y.len()
                && x.len() >= 2 * leaf
                && !x[0].is_empty()
                && y.iter().all(|&v| v < 3),
            "insufficient or invalid multiclass training data"
        );
        ensure!(
            x.iter()
                .all(|v| v.len() == x[0].len() && v.iter().all(|n| n.is_finite())),
            "invalid training feature contract"
        );
        let base = prior(y);
        let mut seed = 0xf634_190e_d8b7_ab53;
        let mut trees = Vec::new();
        for _ in 0..16 {
            let ids = (0..x.len())
                .map(|_| random(&mut seed) as usize % x.len())
                .collect::<Vec<_>>();
            trees.push(Node::fit(x, y, &ids, depth, leaf, base));
        }
        Ok(Self {
            width: x[0].len(),
            trees,
        })
    }
    fn predict(&self, x: &[f64]) -> Result<Probability> {
        ensure!(
            x.len() == self.width && x.iter().all(|n| n.is_finite()) && !self.trees.is_empty(),
            "invalid multiclass inference input"
        );
        let mut p = [0.; 3];
        for tree in &self.trees {
            let q = tree.predict(x);
            for k in 0..3 {
                p[k] += q[k] / self.trees.len() as f64;
            }
        }
        Ok(p)
    }
}
fn raw_expert(row: &JointSample, phase: usize, wall: bool) -> Vec<f64> {
    let get = |i: usize| {
        if wall {
            &row.phases[i].wall
        } else {
            &row.phases[i].trade
        }
    };
    let mut x = get(phase).clone();
    if phase == 1 {
        x.extend(get(0));
        x.extend(get(1).iter().zip(get(0)).map(|(a, b)| a - b));
    }
    x
}
fn base_features(row: &JointSample, phase: usize) -> Vec<f64> {
    let p = &row.phases[phase];
    let mut x = p.direction.clone();
    x.extend(&p.path);
    if phase == 1 {
        x.push(p.direction[1] - p.direction[0]);
    }
    x
}
fn stack_features(
    row: &JointSample,
    phase: usize,
    variant: usize,
    trade: Probability,
    wall: Probability,
) -> Vec<f64> {
    let mut x = base_features(row, phase);
    if variant == 1 || variant == 3 {
        x.extend(trade);
    }
    if variant == 2 || variant == 3 {
        x.extend(wall);
    }
    x
}
fn before(rows: &[JointSample], cutoff: i64) -> Vec<usize> {
    rows.iter()
        .enumerate()
        .filter_map(|(i, r)| (r.target_ms < cutoff).then_some(i))
        .collect()
}
fn fit_expert(rows: &[JointSample], ids: &[usize], phase: usize, wall: bool) -> Result<Forest> {
    Forest::fit(
        &ids.iter()
            .map(|&i| raw_expert(&rows[i], phase, wall))
            .collect::<Vec<_>>(),
        &ids.iter().map(|&i| rows[i].outcome).collect::<Vec<_>>(),
        2,
        12,
    )
}
#[derive(Clone, Serialize, Deserialize)]
struct Calibration {
    retained_weight: f64,
    prior: Probability,
}
impl Calibration {
    fn apply(&self, p: Probability) -> Probability {
        std::array::from_fn(|k| {
            self.retained_weight * p[k] + (1. - self.retained_weight) * self.prior[k]
        })
    }
}
fn loss(y: &[usize], p: &[Probability]) -> f64 {
    y.iter()
        .zip(p)
        .map(|(&y, p)| -p[y].clamp(1e-12, 1. - 1e-12).ln())
        .sum::<f64>()
        / y.len() as f64
}
fn calibrate(y: &[usize], p: &[Probability], base: Probability) -> Calibration {
    let mut best = (f64::INFINITY, 1.);
    for a in [1., 0.75, 0.5, 0.25, 0.] {
        let c = Calibration {
            retained_weight: a,
            prior: base,
        };
        let q = p.iter().map(|&p| c.apply(p)).collect::<Vec<_>>();
        let l = loss(y, &q);
        if l < best.0 {
            best = (l, a);
        }
    }
    Calibration {
        retained_weight: best.1,
        prior: base,
    }
}
/// cost is additional net R per unit stake; flats lose for either direction.
pub fn entry_decision(p: Probability, cost: f64, margin: f64) -> Result<Option<usize>> {
    ensure!(
        p.iter().all(|v| v.is_finite() && (0.0..=1.0).contains(v))
            && (p.iter().sum::<f64>() - 1.).abs() < 1e-8,
        "invalid decision probabilities"
    );
    ensure!(
        cost.is_finite() && cost >= 0. && margin.is_finite() && margin >= 0.,
        "invalid decision costs"
    );
    let side = usize::from(p[1] > p[0]);
    Ok((1.8 * p[side] - 1. - cost > margin).then_some(side))
}
fn metrics(y: &[usize], p: &[Probability]) -> Result<Value> {
    ensure!(
        !y.is_empty() && y.len() == p.len(),
        "empty/mismatched metric input"
    );
    let mut brier = 0.;
    let mut bins = [(0., 0., 0.); 10];
    let mut pairs = Vec::new();
    let mut conditional = Vec::new();
    let mut nflat = 0;
    for (&y, p) in y.iter().zip(p) {
        brier += (0..3)
            .map(|k| (p[k] - f64::from(k == y)).powi(2))
            .sum::<f64>();
        pairs.push((p[0], f64::from(y == 0)));
        if y == 2 {
            nflat += 1;
        } else {
            conditional.push((p[0] / (p[0] + p[1]), f64::from(y == 0)));
        }
        let b = &mut bins[((p[0] * 10.) as usize).min(9)];
        b.0 += 1.;
        b.1 += p[0];
        b.2 += f64::from(y == 0);
    }
    let count = y.len() as f64;
    let ece = bins
        .iter()
        .filter(|b| b.0 > 0.)
        .map(|b| (b.1 - b.2).abs() / count)
        .sum::<f64>();
    Ok(
        json!({"rows":y.len(),"flat":nflat,"log_loss":loss(y,p),"multiclass_brier_sum":brier/count,
        "up_auc":optional_binary_auc(&pairs),"up_auc_conditional_nonflat":optional_binary_auc(&conditional),"up_ece":ece,
        "reliability_bins":bins.iter().filter(|b|b.0>0.).map(|b|json!({"n":b.0,"mean_up_probability":b.1/b.0,"up_frequency":b.2/b.0})).collect::<Vec<_>>()}),
    )
}
fn policy_metrics(
    rows: &[JointSample],
    predictions: &[Vec<Probability>],
    margin: f64,
) -> Result<Value> {
    let mut entered = 0;
    let mut wins = 0;
    let mut flat_losses = 0;
    let mut phases = [0; 2];
    for (i, r) in rows.iter().enumerate() {
        for phase in 0..2 {
            if let Some(side) = entry_decision(predictions[phase][i], 0., margin)? {
                entered += 1;
                phases[phase] += 1;
                wins += usize::from(side == r.outcome);
                flat_losses += usize::from(r.outcome == 2);
                break;
            }
        }
    }
    let total = wins as f64 * 0.8 - (entered - wins) as f64;
    Ok(
        json!({"windows":rows.len(),"entries":entered,"phase_entries":phases,"wins":wins,"flat_losses":flat_losses,
        "coverage":entered as f64/rows.len() as f64,"total_r":total,"mean_r":if entered>0{Some(total/entered as f64)}else{None},
        "additional_cost_r":0,"minimum_expected_edge_r":margin,"single_entry_hold_to_settlement":true}),
    )
}

fn paired_loss_interval(
    rows: &[JointSample],
    candidate: &[Probability],
    reference: &[Probability],
) -> Value {
    let mut blocks = BTreeMap::<i64, Vec<f64>>::new();
    for ((r, p), q) in rows.iter().zip(candidate).zip(reference) {
        blocks
            .entry(r.window_start_ms.div_euclid(3600000))
            .or_default()
            .push(-p[r.outcome].max(1e-12).ln() + q[r.outcome].max(1e-12).ln());
    }
    let blocks = blocks.values().collect::<Vec<_>>();
    if blocks.len() < 5 {
        return json!({"status":"INSUFFICIENT_HOUR_BLOCKS","hour_blocks":blocks.len()});
    }
    let mut seed = 0xa674_183a_5371_da09;
    let mut samples = Vec::new();
    for _ in 0..500 {
        let mut total = 0.;
        let mut count = 0;
        for _ in &blocks {
            let b = blocks[random(&mut seed) as usize % blocks.len()];
            total += b.iter().sum::<f64>();
            count += b.len();
        }
        samples.push(total / count as f64);
    }
    samples.sort_by(f64::total_cmp);
    json!({"status":"EXPLORATORY_HOURLY_BLOCK_BOOTSTRAP","hour_blocks":blocks.len(),"candidate_minus_reference_loss_95pct":[samples[12],samples[487]],"negative_is_better":true})
}
fn matched_coverage(rows: &[JointSample], p: &[Probability]) -> Value {
    let mut ids = (0..rows.len()).collect::<Vec<_>>();
    ids.sort_by(|&a, &b| {
        p[b][0]
            .max(p[b][1])
            .total_cmp(&p[a][0].max(p[a][1]))
            .then(a.cmp(&b))
    });
    let summaries=[0.1,0.2,0.5,1.].map(|coverage| {
        let n=((rows.len() as f64*coverage).floor() as usize).max(1);
        let wins=ids[..n].iter().filter(|&&i|usize::from(p[i][1]>p[i][0])==rows[i].outcome).count();
        json!({"coverage":n as f64/rows.len() as f64,"entries":n,"wins":wins,"mean_r":(1.8*wins as f64-n as f64)/n as f64})
    });
    json!({"diagnostic_ranking_only_not_live_threshold":true,"tiers":summaries})
}
#[derive(Serialize, Deserialize)]
struct PhaseModel {
    phase_seconds: i64,
    variant: usize,
    trained_through_ms: i64,
    calibrated_through_ms: i64,
    trade_expert: Forest,
    wall_expert: Forest,
    stack: Forest,
    calibration: Calibration,
}
impl PhaseModel {
    fn predict(&self, row: &JointSample) -> Result<Probability> {
        ensure!(
            row.window_start_ms > self.calibrated_through_ms,
            "prediction precedes model/calibration cutoff"
        );
        let phase = if self.phase_seconds == 120 { 0 } else { 1 };
        let t = self.trade_expert.predict(&raw_expert(row, phase, false))?;
        let w = self.wall_expert.predict(&raw_expert(row, phase, true))?;
        Ok(self.calibration.apply(self.stack.predict(&stack_features(
            row,
            phase,
            self.variant,
            t,
            w,
        ))?))
    }
}

pub fn train(input: &Path, output: &Path) -> Result<()> {
    ensure!(!output.exists(), "immutable model output exists");
    let source: Value = atomic_json::read(&input.join("report.json"))?;
    ensure!(
        source["schema_version"] == "microstructure_joint_dataset.v1"
            && source["status"] == "COMPLETE_RESEARCH_ONLY"
            && source["actionable"] == false,
        "invalid joint dataset manifest"
    );
    ensure!(
        source["dataset_sha256"].as_str() == Some(sha(&input.join("dataset.json"))?.as_str()),
        "joint dataset checksum mismatch"
    );
    let rows: Vec<JointSample> = atomic_json::read(&input.join("dataset.json"))?;
    ensure!(
        rows.len() >= 200
            && rows
                .windows(2)
                .all(|r| r[0].window_start_ms < r[1].window_start_ms),
        "at least 200 unique chronological matched windows required"
    );
    for r in &rows {
        ensure!(
            r.target_ms == r.window_start_ms + 600000 && r.outcome < 3,
            "label contract mismatch"
        );
        for (i, p) in r.phases.iter().enumerate() {
            ensure!(
                p.phase == [120, 180][i]
                    && (r.window_start_ms + p.phase * 1000
                        ..=r.window_start_ms + p.phase * 1000 + 2000)
                        .contains(&p.available_at_ms)
                    && p.direction.len() == i + 1
                    && p.direction.iter().all(|v| (0.0..=1.0).contains(v)),
                "phase contract mismatch"
            );
        }
    }
    let n = rows.len();
    let cuts = [
        rows[n * 60 / 100].window_start_ms,
        rows[n * 75 / 100].window_start_ms,
        rows[n * 85 / 100].window_start_ms,
    ];
    let training = rows
        .iter()
        .filter(|r| r.target_ms < cuts[0])
        .cloned()
        .collect::<Vec<_>>();
    let validation = rows
        .iter()
        .filter(|r| r.window_start_ms >= cuts[0] && r.target_ms < cuts[1])
        .cloned()
        .collect::<Vec<_>>();
    let calibration = rows
        .iter()
        .filter(|r| r.window_start_ms >= cuts[1] && r.target_ms < cuts[2])
        .cloned()
        .collect::<Vec<_>>();
    let test = rows
        .iter()
        .filter(|r| r.window_start_ms >= cuts[2])
        .cloned()
        .collect::<Vec<_>>();
    ensure!(
        training.len() >= 100
            && validation.len() >= 20
            && calibration.len() >= 15
            && test.len() >= 25,
        "insufficient chronological partitions"
    );
    fs::create_dir_all(output)?;
    fs::copy(input.join("dataset.json"), output.join("dataset.json"))?;
    atomic_json::write_pretty(&output.join("source_report.json"), &source)?;
    let labels = |r: &[JointSample]| r.iter().map(|r| r.outcome).collect::<Vec<_>>();
    let base = prior(&labels(&training));
    let mut summaries = BTreeMap::new();
    let mut predictions = Vec::new();
    let mut folds = Vec::new();
    let names = [
        "base_path",
        "base_path_trade",
        "base_path_wall",
        "base_path_trade_wall",
    ];
    let mut all_p: Vec<Vec<Vec<Probability>>> = vec![vec![Vec::new(); 2]; 4];
    for phase in 0..2 {
        let warm = training.len() / 2;
        let chunk = (training.len() - warm).div_ceil(3);
        let mut oof = Vec::new();
        for start in (warm..training.len()).step_by(chunk) {
            let end = (start + chunk).min(training.len());
            let ids = before(&training, training[start].window_start_ms);
            let t = fit_expert(&training, &ids, phase, false)?;
            let w = fit_expert(&training, &ids, phase, true)?;
            let through = ids.iter().map(|&i| training[i].target_ms).max().unwrap();
            folds.push(json!({"phase":([120,180][phase]),"trained_through_ms":through,"first_prediction_ms":training[start].window_start_ms,"training_windows":ids.len(),"predicted_windows":end-start}));
            for i in start..end {
                oof.push((
                    i,
                    t.predict(&raw_expert(&training[i], phase, false))?,
                    w.predict(&raw_expert(&training[i], phase, true))?,
                ));
            }
        }
        let all_ids = (0..training.len()).collect::<Vec<_>>();
        let trade = fit_expert(&training, &all_ids, phase, false)?;
        let wall = fit_expert(&training, &all_ids, phase, true)?;
        for variant in 0..4 {
            let x = oof
                .iter()
                .map(|&(i, t, w)| stack_features(&training[i], phase, variant, t, w))
                .collect::<Vec<_>>();
            let y = oof
                .iter()
                .map(|&(i, _, _)| training[i].outcome)
                .collect::<Vec<_>>();
            let infer_x = |r: &JointSample| -> Result<Vec<f64>> {
                Ok(stack_features(
                    r,
                    phase,
                    variant,
                    trade.predict(&raw_expert(r, phase, false))?,
                    wall.predict(&raw_expert(r, phase, true))?,
                ))
            };
            let vx = validation
                .iter()
                .map(&infer_x)
                .collect::<Result<Vec<_>>>()?;
            let mut best: Option<(f64, usize, Forest, Vec<Probability>)> = None;
            let mut search = Vec::new();
            for depth in [1, 2, 3] {
                let f = Forest::fit(&x, &y, depth, 12)?;
                let p = vx
                    .iter()
                    .map(|x| f.predict(x))
                    .collect::<Result<Vec<_>>>()?;
                let l = loss(&labels(&validation), &p);
                search.push(json!({"depth":depth,"validation_log_loss":l}));
                if best.as_ref().is_none_or(|b| l < b.0) {
                    best = Some((l, depth, f, p));
                }
            }
            let (_, depth, stack, vp) = best.unwrap();
            let cp = calibration
                .iter()
                .map(|r| stack.predict(&infer_x(r)?))
                .collect::<Result<Vec<_>>>()?;
            let calibrator = calibrate(&labels(&calibration), &cp, base);
            let model = PhaseModel {
                phase_seconds: [120, 180][phase],
                variant,
                trained_through_ms: training.last().unwrap().target_ms,
                calibrated_through_ms: calibration.last().unwrap().target_ms,
                trade_expert: trade.clone(),
                wall_expert: wall.clone(),
                stack,
                calibration: calibrator,
            };
            let raw_p = test
                .iter()
                .map(|r| model.stack.predict(&infer_x(r)?))
                .collect::<Result<Vec<_>>>()?;
            let p = test
                .iter()
                .map(|r| model.predict(r))
                .collect::<Result<Vec<_>>>()?;
            let file = format!("{}_m{}.json", names[variant], phase + 2);
            let value = json!({"schema_version":"microstructure_joint_stack.v1","actionable":false,"release_ready":false,"source_dataset_sha256":source["dataset_sha256"],
                "target":"fixed T0+600 relative to P(T0)","classes":["UP","DOWN","FLAT"],"model":model,
                "feature_contract":"direction + causal Path + selected cross-fitted expert vectors; phase3 experts include current, prior, difference",
                "base_source_sha256":source["frozen_base_sha256"],"trainer_binary_sha256":sha(&std::env::current_exe()?)?});
            atomic_json::write_pretty(&output.join(&file), &value)?;
            let restored: PhaseModel = serde_json::from_value(value["model"].clone())?;
            for (i, r) in test.iter().enumerate() {
                ensure!(
                    restored.predict(r)? == p[i],
                    "serialized model prediction mismatch"
                );
                predictions.push(json!({"window_start_ms":r.window_start_ms,"target_ms":r.target_ms,"phase":([120,180][phase]),"model":names[variant],"outcome":r.outcome,"probability":p[i],"raw_probability":raw_p[i],"entry":entry_decision(p[i],0.,0.025)?,"actionable":false}));
            }
            summaries.insert(format!("{}_m{}",names[variant],phase+2),json!({"selected_depth":depth,"oof_stack_rows":oof.len(),"validation_candidates":search,
                "validation_raw":metrics(&labels(&validation),&vp)?,"calibration_raw":metrics(&labels(&calibration),&cp)?,"calibration_retained_weight":model.calibration.retained_weight,
                "test_raw":metrics(&labels(&test),&raw_p)?,"test_calibrated":metrics(&labels(&test),&p)?}));
            all_p[variant][phase] = p;
        }
    }
    let frozen_p = (0..2)
        .map(|phase| {
            test.iter()
                .map(|r| {
                    let p = *r.phases[phase].direction.last().unwrap();
                    [p * (1. - base[2]), (1. - p) * (1. - base[2]), base[2]]
                })
                .collect::<Vec<_>>()
        })
        .collect::<Vec<_>>();
    for phase in 0..2 {
        for variant in 0..4 {
            let key = format!("{}_m{}", names[variant], phase + 2);
            let summary = summaries.get_mut(&key).unwrap();
            summary["paired_vs_frozen_direction"] =
                paired_loss_interval(&test, &all_p[variant][phase], &frozen_p[phase]);
            summary["paired_vs_base_path"] =
                paired_loss_interval(&test, &all_p[variant][phase], &all_p[0][phase]);
            summary["matched_coverage"] = matched_coverage(&test, &all_p[variant][phase]);
        }
    }
    let mut policies = BTreeMap::new();
    policies.insert("frozen_direction", policy_metrics(&test, &frozen_p, 0.025)?);
    for v in 0..4 {
        policies.insert(names[v], policy_metrics(&test, &all_p[v], 0.025)?);
    }
    atomic_json::write_pretty(&output.join("predictions.json"), &predictions)?;
    atomic_json::write_pretty(&output.join("folds.json"), &folds)?;
    let membership = [
        ("train", &training),
        ("validation", &validation),
        ("calibration", &calibration),
        ("test", &test),
    ]
    .into_iter()
    .map(|(name, rs)| {
        (
            name,
            rs.iter().map(|r| r.window_start_ms).collect::<Vec<_>>(),
        )
    })
    .collect::<BTreeMap<_, _>>();
    atomic_json::write_pretty(&output.join("splits.json"), &membership)?;
    atomic_json::write_pretty(
        &output.join("report.json"),
        &json!({"schema_version":"microstructure_joint_training.v1","status":"COMPLETE_RESEARCH_ONLY","actionable":false,
        "matched_windows":n,"training":training.len(),"validation":validation.len(),"calibration":calibration.len(),"test":test.len(),
        "purged":n-training.len()-validation.len()-calibration.len()-test.len(),"base_prior":base,"models":summaries,"single_entry_policy":policies,
        "frozen_m2_test":metrics(&labels(&test),&frozen_p[0])?,"frozen_m3_test":metrics(&labels(&test),&frozen_p[1])?,
        "evaluation_status":"DEVELOPMENT_TEMPORAL_HOLDOUT_NOT_FUTURE_OOS","source_dataset_sha256":source["dataset_sha256"],"future_oos":false,
        "limitations":["eligible recorded phase windows only; quality- and availability-conditioned population","past development examined overlapping calendar periods","calibration shrinkage selected on a separate later block","uncertainty and new Future OOS required before promotion","additional payout costs assumed zero; expected-edge margin fixed in advance at 0.025R"]}),
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    pub(super) fn sample(start: i64) -> JointSample {
        let p = crate::microstructure_joint_data::PhaseInput {
            phase: 120,
            available_at_ms: start + 121000,
            direction: vec![0.6],
            path: vec![1.],
            trade: vec![2.],
            wall: vec![3.],
        };
        let mut p3 = p.clone();
        p3.phase = 180;
        p3.direction = vec![0.6, 0.7];
        p3.available_at_ms = start + 181000;
        JointSample {
            window_start_ms: start,
            target_ms: start + 600000,
            strike: 100.,
            terminal_price: 101.,
            outcome: 0,
            phases: [p, p3],
        }
    }
    #[test]
    fn m2_features_never_read_m3_and_fold_purges_future_labels() {
        let a = sample(0);
        let mut b = a.clone();
        b.phases[1].trade = vec![f64::NAN];
        b.phases[1].wall = vec![f64::NAN];
        b.phases[1].direction = vec![f64::NAN];
        assert_eq!(base_features(&a, 0), base_features(&b, 0));
        assert_eq!(raw_expert(&a, 0, false), raw_expert(&b, 0, false));
        assert_eq!(raw_expert(&a, 0, true), raw_expert(&b, 0, true));
        assert_eq!(
            before(&[sample(0), sample(600000), sample(1200000)], 1200000),
            vec![0]
        );
    }
    #[test]
    fn entry_policy_does_not_reenter_after_m2_or_count_flat_as_win() {
        let mut row = sample(0);
        row.outcome = 2;
        let m = policy_metrics(
            &[row],
            &[vec![[0.8, 0.1, 0.1]], vec![[0.1, 0.8, 0.1]]],
            0.025,
        )
        .unwrap();
        assert_eq!(m["entries"], 1);
        assert_eq!(m["phase_entries"], json!([1, 0]));
        assert_eq!(m["total_r"], -1.);
    }
    #[test]
    fn flat_probability_cannot_be_used_as_a_down_win() {
        assert_eq!(entry_decision([0.1, 0.3, 0.6], 0., 0.).unwrap(), None);
        assert_eq!(entry_decision([0.1, 0.7, 0.2], 0., 0.).unwrap(), Some(1));
        assert!(entry_decision([0.7, 0.7, 0.], 0., 0.).is_err());
    }
    #[test]
    fn multiclass_trees_roundtrip_and_learn_direction() {
        let x = (0..240).map(|i| vec![i as f64]).collect::<Vec<_>>();
        let y = (0..240).map(|i| i / 80).collect::<Vec<_>>();
        let f = Forest::fit(&x, &y, 3, 12).unwrap();
        let restored: Forest = serde_json::from_value(serde_json::to_value(&f).unwrap()).unwrap();
        for (i, row) in x.iter().enumerate() {
            let p = f.predict(row).unwrap();
            assert!((p.iter().sum::<f64>() - 1.).abs() < 1e-12);
            assert_eq!(p, restored.predict(row).unwrap());
            if i % 80 == 40 {
                assert!(p[y[i]] > 0.7);
            }
        }
        assert!(f.predict(&[]).is_err());
    }
    #[test]
    fn calibration_is_a_probability_simplex_mixture() {
        let c = calibrate(&[0, 1, 2], &[[0.99, 0.005, 0.005]; 3], [1. / 3.; 3]);
        assert_eq!(c.retained_weight, 0.);
        assert_eq!(c.apply([1., 0., 0.]), [1. / 3.; 3]);
    }
}
