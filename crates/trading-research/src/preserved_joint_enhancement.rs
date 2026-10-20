//! Research-only enhancement anchored to the complete frozen interactive joint.
use super::*;
use crate::fixed_joint_oos::FrozenJoint;
use trading_core::raw_joint_probability::fusion_features;

#[path = "rolling_joint_backtest.rs"]
pub mod rolling;

#[path = "nonlinear_joint_comparison.rs"]
pub mod nonlinear;

fn joint_probability(frozen: &FrozenJoint, row: &JointSample) -> Result<f64> {
    full_joint(&frozen.models[2], frozen.cutoff(), row)
}
fn full_joint(
    model: &trading_core::raw_joint_probability::LogisticModel,
    cutoff: i64,
    row: &JointSample,
) -> Result<f64> {
    ensure!(
        row.window_start_ms > cutoff,
        "joint fusion trained after window"
    );
    let p = &row.phases[1];
    ensure!(
        p.phase == 180 && p.direction.len() == 2 && p.path.len() == 9,
        "complete joint requires phase180 inputs"
    );
    model.predict(&fusion_features(
        p.direction[0],
        p.direction[1],
        &p.path,
        true,
    )?)
}
fn corrected(base: Probability, residual: Probability, strength: f64) -> Result<Probability> {
    ensure!(
        base.iter().all(|v| v.is_finite() && (0.0..=1.).contains(v))
            && (base.iter().sum::<f64>() - 1.).abs() < 1e-8,
        "invalid anchor"
    );
    ensure!(
        residual.iter().all(|v| v.is_finite())
            && strength.is_finite()
            && (0.0..=1.).contains(&strength),
        "invalid correction"
    );
    if strength == 0. {
        return Ok(base);
    }
    let mean = residual.iter().sum::<f64>() / 3.;
    let d = residual.map(|v| (v - mean) * strength);
    let mut scale = 1.0_f64;
    for k in 0..3 {
        if d[k].abs() > 0.1 {
            scale = scale.min(0.1 / d[k].abs());
        }
        if d[k] < 0. {
            scale = scale.min(base[k] / -d[k]);
        }
        if d[k] > 0. {
            scale = scale.min((1. - base[k]) / d[k]);
        }
    }
    Ok(std::array::from_fn(|k| {
        (base[k] + scale * d[k]).clamp(0., 1.)
    }))
}

#[derive(Clone, Serialize, Deserialize)]
enum ResidualTree {
    Leaf(Probability),
    Split {
        feature: usize,
        threshold: f64,
        left: Box<ResidualTree>,
        right: Box<ResidualTree>,
    },
}
impl ResidualTree {
    fn fit(x: &[Vec<f64>], y: &[Probability], ids: &[usize], depth: usize) -> Self {
        let sum: Probability = std::array::from_fn(|k| ids.iter().map(|&i| y[i][k]).sum());
        let leaf = || Self::Leaf(sum.map(|s| s / (ids.len() as f64 + 32.)));
        if depth == 0 || ids.len() < 40 {
            return leaf();
        }
        let energy = |v: Probability, n: usize| v.iter().map(|s| s * s / n as f64).sum::<f64>();
        let mut best = None;
        let mut gain = 1e-9;
        for feature in 0..x[0].len() {
            let mut sorted = ids.to_vec();
            sorted.sort_by(|&a, &b| x[a][feature].total_cmp(&x[b][feature]));
            let mut left = [0.; 3];
            for j in 1..sorted.len() {
                for k in 0..3 {
                    left[k] += y[sorted[j - 1]][k];
                }
                if j < 20
                    || sorted.len() - j < 20
                    || x[sorted[j - 1]][feature] == x[sorted[j]][feature]
                {
                    continue;
                }
                if j % (sorted.len() / 32).max(1) != 0 {
                    continue;
                }
                let right = std::array::from_fn(|k| sum[k] - left[k]);
                let g =
                    energy(left, j) + energy(right, sorted.len() - j) - energy(sum, sorted.len());
                if g > gain {
                    gain = g;
                    best = Some((feature, x[sorted[j - 1]][feature]));
                }
            }
        }
        let Some((feature, threshold)) = best else {
            return leaf();
        };
        let (a, b): (Vec<_>, Vec<_>) = ids
            .iter()
            .copied()
            .partition(|&i| x[i][feature] <= threshold);
        Self::Split {
            feature,
            threshold,
            left: Box::new(Self::fit(x, y, &a, depth - 1)),
            right: Box::new(Self::fit(x, y, &b, depth - 1)),
        }
    }
    fn predict(&self, x: &[f64]) -> Probability {
        match self {
            Self::Leaf(p) => *p,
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

fn anchor(p: f64, flat: f64) -> Probability {
    [p * (1. - flat), (1. - p) * (1. - flat), flat]
}
fn features(p: f64, variant: usize, t: Probability, w: Probability) -> Vec<f64> {
    let mut x = vec![p];
    if variant == 0 || variant == 2 {
        x.extend(t);
    }
    if variant == 1 || variant == 2 {
        x.extend(w);
    }
    x
}
#[derive(Serialize, Deserialize)]
struct Enhancement {
    variant: usize,
    trade: Forest,
    wall: Forest,
    residual: ResidualTree,
    strength: f64,
    flat_prior: f64,
    selected_through_ms: i64,
    frozen_joint_sha256: String,
}
impl Enhancement {
    fn predict(&self, frozen: &FrozenJoint, row: &JointSample) -> Result<Probability> {
        ensure!(
            row.window_start_ms > self.selected_through_ms,
            "enhancement selected after window"
        );
        let p = joint_probability(frozen, row)?;
        let base = anchor(p, self.flat_prior);
        if self.strength == 0. {
            return Ok(base);
        }
        let t = self.trade.predict(&raw_expert(row, 1, false))?;
        let w = self.wall.predict(&raw_expert(row, 1, true))?;
        corrected(
            base,
            self.residual.predict(&features(p, self.variant, t, w)),
            self.strength,
        )
    }
}

/// Immutable offline candidates. The reused tail is diagnostic, never fresh OOS.
pub fn train(input: &Path, frozen_path: &Path, output: &Path) -> Result<()> {
    ensure!(!output.exists(), "immutable enhancement output exists");
    let source: Value = atomic_json::read(&input.join("report.json"))?;
    ensure!(
        source["schema_version"] == "microstructure_joint_dataset.v1"
            && source["status"] == "COMPLETE_RESEARCH_ONLY"
            && source["actionable"] == false,
        "invalid source manifest"
    );
    let joint_hash = sha(frozen_path)?;
    ensure!(
        source["frozen_base_sha256"].as_str() == Some(&joint_hash),
        "frozen joint identity mismatch"
    );
    ensure!(
        source["dataset_sha256"].as_str() == Some(&sha(&input.join("dataset.json"))?),
        "dataset checksum mismatch"
    );
    let frozen = FrozenJoint::load(frozen_path)?;
    let rows: Vec<JointSample> = atomic_json::read(&input.join("dataset.json"))?;
    ensure!(
        rows.len() >= 200
            && rows
                .windows(2)
                .all(|r| r[0].window_start_ms < r[1].window_start_ms),
        "insufficient unique chronological windows"
    );
    for r in &rows {
        ensure!(
            r.target_ms == r.window_start_ms + 600000 && r.outcome < 3,
            "invalid settlement contract"
        );
        for (i, p) in r.phases.iter().enumerate() {
            ensure!(
                p.phase == [120, 180][i]
                    && (r.window_start_ms + p.phase * 1000
                        ..=r.window_start_ms + p.phase * 1000 + 2000)
                        .contains(&p.available_at_ms),
                "phase availability mismatch"
            );
        }
        joint_probability(&frozen, r)?;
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
        "insufficient split support"
    );
    let labels = |rs: &[JointSample]| rs.iter().map(|r| r.outcome).collect::<Vec<_>>();
    let flat = prior(&labels(&training))[2];
    let base_for = |rs: &[JointSample]| {
        rs.iter()
            .map(|r| Ok(anchor(joint_probability(&frozen, r)?, flat)))
            .collect::<Result<Vec<_>>>()
    };
    let vb = base_for(&validation)?;
    let cb = base_for(&calibration)?;
    let tb = base_for(&test)?;
    let mut folds = Vec::new();
    let mut oof = Vec::new();
    let warm = training.len() / 2;
    let chunk = (training.len() - warm).div_ceil(3);
    for start in (warm..training.len()).step_by(chunk) {
        let end = (start + chunk).min(training.len());
        let ids = before(&training, training[start].window_start_ms);
        let t = fit_expert(&training, &ids, 1, false)?;
        let w = fit_expert(&training, &ids, 1, true)?;
        folds.push(json!({"trained_through_ms":ids.iter().map(|&i|training[i].target_ms).max(),"first_prediction_ms":training[start].window_start_ms,"training":ids.len(),"predictions":end-start}));
        for i in start..end {
            oof.push((
                i,
                t.predict(&raw_expert(&training[i], 1, false))?,
                w.predict(&raw_expert(&training[i], 1, true))?,
            ));
        }
    }
    let ids = (0..training.len()).collect::<Vec<_>>();
    let trade = fit_expert(&training, &ids, 1, false)?;
    let wall = fit_expert(&training, &ids, 1, true)?;
    fs::create_dir_all(output)?;
    fs::copy(frozen_path, output.join("frozen_joint.json"))?;
    atomic_json::write_pretty(&output.join("source_report.json"), &source)?;
    let mut reports = BTreeMap::new();
    let mut predictions = Vec::new();
    for (variant, name) in ["joint_trade", "joint_wall", "joint_trade_wall"]
        .into_iter()
        .enumerate()
    {
        let mut x = Vec::new();
        let mut residual = Vec::new();
        for &(i, t, w) in &oof {
            let r = &training[i];
            let p = joint_probability(&frozen, r)?;
            let b = anchor(p, flat);
            x.push(features(p, variant, t, w));
            residual.push(std::array::from_fn(|k| f64::from(r.outcome == k) - b[k]));
        }
        let expert_x = |rs: &[JointSample]| {
            rs.iter()
                .map(|r| {
                    Ok(features(
                        joint_probability(&frozen, r)?,
                        variant,
                        trade.predict(&raw_expert(r, 1, false))?,
                        wall.predict(&raw_expert(r, 1, true))?,
                    ))
                })
                .collect::<Result<Vec<_>>>()
        };
        let vx = expert_x(&validation)?;
        let cx = expert_x(&calibration)?;
        let evaluate =
            |tree: &ResidualTree, strength: f64, x: &[Vec<f64>], base: &[Probability]| {
                x.iter()
                    .zip(base)
                    .map(|(x, &b)| corrected(b, tree.predict(x), strength))
                    .collect::<Result<Vec<_>>>()
            };
        let mut best = (
            loss(&labels(&validation), &vb),
            0usize,
            0.,
            ResidualTree::Leaf([0.; 3]),
        );
        let mut searches = vec![json!({"depth":0,"strength":0.,"validation_log_loss":best.0})];
        for depth in [1, 2] {
            let tree = ResidualTree::fit(&x, &residual, &(0..x.len()).collect::<Vec<_>>(), depth);
            for strength in [0.25, 0.5, 1.] {
                let p = evaluate(&tree, strength, &vx, &vb)?;
                let l = loss(&labels(&validation), &p);
                searches.push(json!({"depth":depth,"strength":strength,"validation_log_loss":l}));
                if l < best.0 - 1e-10 {
                    best = (l, depth, strength, tree.clone());
                }
            }
        }
        let mut chosen = (loss(&labels(&calibration), &cb), 0.);
        for multiplier in [0.25, 0.5, 1.] {
            let strength = best.2 * multiplier;
            let p = evaluate(&best.3, strength, &cx, &cb)?;
            let v = evaluate(&best.3, strength, &vx, &vb)?;
            let l = loss(&labels(&calibration), &p);
            if l < chosen.0 - 1e-10
                && loss(&labels(&validation), &v) <= loss(&labels(&validation), &vb)
            {
                chosen = (l, strength);
            }
        }
        let model = Enhancement {
            variant,
            trade: trade.clone(),
            wall: wall.clone(),
            residual: best.3,
            strength: chosen.1,
            flat_prior: flat,
            selected_through_ms: calibration.last().unwrap().target_ms,
            frozen_joint_sha256: joint_hash.clone(),
        };
        let path = output.join(format!("{name}.json"));
        atomic_json::write_pretty(
            &path,
            &json!({"schema_version":"preserved_joint_enhancement.v1","actionable":false,"release_ready":false,"phase_seconds":180,"max_probability_correction":0.1,"model":model,"source_dataset_sha256":source["dataset_sha256"],"trainer_binary_sha256":sha(&std::env::current_exe()?)?}),
        )?;
        let restored: Value = atomic_json::read(&path)?;
        let loaded: Enhancement = serde_json::from_value(restored["model"].clone())?;
        let p = test
            .iter()
            .map(|r| loaded.predict(&frozen, r))
            .collect::<Result<Vec<_>>>()?;
        for (i, r) in test.iter().enumerate() {
            ensure!(
                p[i] == model.predict(&frozen, r)?,
                "disk model roundtrip mismatch"
            );
            predictions.push(json!({"model":name,"window_start_ms":r.window_start_ms,"target_ms":r.target_ms,"outcome":r.outcome,"frozen_joint_probability":joint_probability(&frozen,r)?,"baseline_probability":tb[i],"probability":p[i],"correction":std::array::from_fn::<_,3,_>(|k|p[i][k]-tb[i][k]),"entry":entry_decision(p[i],0.,0.025)?,"actionable":false}));
        }
        reports.insert(name,json!({"validation_search":searches,"selected_depth":best.1,"validation_strength":best.2,"final_strength":chosen.1,"calibration_log_loss":chosen.0,"test":metrics(&labels(&test),&p)?,"paired_vs_complete_joint":paired_loss_interval(&test,&p,&tb),"diagnostic_coverage":matched_coverage(&test,&p)}));
    }
    let membership = [
        ("train", &training),
        ("validation", &validation),
        ("calibration", &calibration),
        ("diagnostic_test", &test),
    ]
    .into_iter()
    .map(|(k, rs)| (k, rs.iter().map(|r| r.window_start_ms).collect::<Vec<_>>()))
    .collect::<BTreeMap<_, _>>();
    atomic_json::write_pretty(&output.join("splits.json"), &membership)?;
    atomic_json::write_pretty(&output.join("folds.json"), &folds)?;
    atomic_json::write_pretty(&output.join("predictions.json"), &predictions)?;
    atomic_json::write_pretty(
        &output.join("report.json"),
        &json!({"schema_version":"preserved_joint_enhancement_report.v1","status":"COMPLETE_RESEARCH_ONLY","actionable":false,"release_ready":false,"future_oos":false,"evaluation_status":"REUSED_DEVELOPMENT_TAIL_NOT_FRESH_OOS","phase_seconds":180,"anchor_variant":"interactive_path","frozen_joint_sha256":joint_hash,"source_dataset_sha256":source["dataset_sha256"],"input_directory":input,"matched_windows":n,"training":training.len(),"validation":validation.len(),"calibration":calibration.len(),"test":test.len(),"oof_residual_rows":oof.len(),"flat_prior":flat,"baseline_test":metrics(&labels(&test),&tb)?,"models":reports,"limitations":["frozen joint fusion coefficients preserved; no phase120 joint prediction","trade/wall feature contracts reused but experts are retrained with this same settlement target, not reused event-reversal probabilities","baseline and candidates share a training-only flat-prior adapter","previously inspected tail; new prospective OOS required","zero correction can win selection and does not demonstrate added alpha","historical reconstruction has not been fully compared to online feature snapshots"]}),
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn residual_tree_learns_opposite_errors_and_zero_stays_zero() {
        let x = (0..80).map(|i| vec![i as f64]).collect::<Vec<_>>();
        let y = (0..80)
            .map(|i| {
                if i < 40 {
                    [-0.2, 0.2, 0.]
                } else {
                    [0.2, -0.2, 0.]
                }
            })
            .collect::<Vec<_>>();
        let ids = (0..80).collect::<Vec<_>>();
        let t = ResidualTree::fit(&x, &y, &ids, 1);
        assert!(t.predict(&[10.])[0] < -0.1);
        assert!(t.predict(&[70.])[0] > 0.1);
        let z = ResidualTree::fit(&x, &vec![[0.; 3]; 80], &ids, 2);
        assert_eq!(z.predict(&[70.]), [0.; 3]);
    }
    #[test]
    fn complete_joint_uses_learned_fusion_not_component_probability() {
        let mut r = super::super::tests::sample(1_900_000_200_000);
        r.phases[1].path = vec![0.; 9];
        let names = trading_core::raw_joint_probability::fusion_feature_names(true);
        let n = names.len();
        let mut model = trading_core::raw_joint_probability::LogisticModel {
            feature_names: names,
            means: vec![0.; n],
            scales: vec![1.; n],
            coefficients: vec![0.1; n + 1],
            l2: 1.,
            actionable: false,
        };
        let expected = model
            .predict(&fusion_features(0.6, 0.7, &r.phases[1].path, true).unwrap())
            .unwrap();
        assert_eq!(full_joint(&model, 1, &r).unwrap(), expected);
        model.coefficients[0] += 1.;
        assert_ne!(full_joint(&model, 1, &r).unwrap(), expected);
        assert!(full_joint(&model, r.window_start_ms, &r).is_err());
        r.phases[1].phase = 120;
        assert!(full_joint(&model, 1, &r).is_err());
    }
    #[test]
    fn signed_correction_is_bounded_and_zero_is_exact_identity() {
        let b = [0.6, 0.35, 0.05];
        assert_eq!(corrected(b, [0.2, -0.2, 0.], 0.).unwrap(), b);
        let p = corrected(b, [0.2, -0.2, 0.], 1.).unwrap();
        assert!((p[0] - 0.7).abs() < 1e-12);
        assert!((p.iter().sum::<f64>() - 1.).abs() < 1e-12);
        assert!(corrected(b, [f64::NAN, 0., 0.], 1.).is_err());
    }
}
