//! Direct probability-space nonlinear comparison; historical research only.
use super::*;

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
enum InputSet {
    Anchor,
    AnchorPath,
    AnchorTrade,
    All,
}
impl InputSet {
    fn indices(self) -> Vec<usize> {
        match self {
            Self::Anchor => vec![0],
            Self::AnchorPath => (0..22).collect(),
            Self::AnchorTrade => std::iter::once(0).chain(22..103).collect(),
            Self::All => (0..103).collect(),
        }
    }
    fn project(self, x: Vec<f64>) -> Vec<f64> {
        self.indices().iter().map(|&i| x[i]).collect()
    }
}

/// Controlled retraining on previously inspected historical folds, not new OOS.
pub fn run_ablation(input: &Path, frozen_path: &Path, output: &Path) -> Result<()> {
    ensure!(!output.exists(), "immutable ablation exists");
    fs::create_dir_all(output)?;
    for (name, mode) in [
        ("anchor", InputSet::Anchor),
        ("anchor_path", InputSet::AnchorPath),
        ("anchor_trade", InputSet::AnchorTrade),
        ("all", InputSet::All),
    ] {
        run_with_inputs(input, frozen_path, &output.join(name), mode)?;
    }
    atomic_json::write_pretty(
        &output.join("manifest.json"),
        &json!({
            "schema_version":"trade_input_ablation.v1", "status":"COMPLETE_RESEARCH_ONLY",
            "future_oos":false, "actionable":false,
            "variants":["anchor","anchor_path","anchor_trade","all"],
            "limitation":"Previously inspected historical folds; anchor already contains Path and M2/M3. Compare raw predictions to separate calibration effects."
        }),
    )?;
    Ok(())
}

fn inputs(row: &JointSample, p: f64) -> Vec<f64> {
    let mut x = vec![p];
    x.extend(&row.phases[1].path);
    x.extend(row.phases[0].path.iter().map(|v| v.ln_1p()));
    x.extend(
        row.phases[1]
            .path
            .iter()
            .zip(&row.phases[0].path)
            .map(|(a, b)| a - b.ln_1p()),
    );
    x.extend(raw_expert(row, 1, false));
    x
}
fn affine(p: Probability, slope: f64, offset: f64) -> Probability {
    if slope == 1. && offset == 0. {
        return p;
    }
    let mass = p[0] + p[1];
    if mass <= 0. {
        return p;
    }
    let up = (slope * p[0] / mass + offset).clamp(1e-6, 1. - 1e-6);
    [mass * up, mass * (1. - up), p[2]]
}
#[derive(Clone, Serialize, Deserialize)]
struct Boost {
    trees: Vec<ResidualTree>,
}
impl Boost {
    fn fit(x: &[Vec<f64>], y: &[usize], base: &[Probability], depth: usize, rounds: usize) -> Self {
        let mut m = Self { trees: vec![] };
        let mut p = base.to_vec();
        for _ in 0..rounds {
            let residual = y
                .iter()
                .zip(&p)
                .map(|(&y, p)| std::array::from_fn(|k| f64::from(y == k) - p[k]))
                .collect::<Vec<_>>();
            let tree = ResidualTree::fit(x, &residual, &(0..x.len()).collect::<Vec<_>>(), depth);
            for (i, x) in x.iter().enumerate() {
                p[i] = corrected(p[i], tree.predict(x), 0.1).expect("validated simplex");
            }
            m.trees.push(tree);
        }
        m
    }
    fn predict(&self, x: &[f64], mut base: Probability) -> Result<Probability> {
        for tree in &self.trees {
            base = corrected(base, tree.predict(x), 0.1)?;
        }
        Ok(base)
    }
}

fn select_calibration(
    cy: &[usize],
    cp: &[Probability],
    vy: &[usize],
    vp: &[Probability],
) -> (f64, f64) {
    let mut best = (loss(cy, cp), 1., 0.);
    for a in [0.5, 1., 1.5, 2.] {
        for b in [-0.15, -0.075, 0., 0.075, 0.15] {
            let c = cp.iter().map(|&p| affine(p, a, b)).collect::<Vec<_>>();
            let v = vp.iter().map(|&p| affine(p, a, b)).collect::<Vec<_>>();
            let l = loss(cy, &c);
            if l < best.0 - 1e-10 && loss(vy, &v) <= loss(vy, vp) {
                best = (l, a, b);
            }
        }
    }
    (best.1, best.2)
}

/// Same frozen inputs/splits as prior rolling experiment; new models never see test labels.
pub fn run(input: &Path, frozen_path: &Path, output: &Path) -> Result<()> {
    run_with_inputs(input, frozen_path, output, InputSet::All)
}

fn run_with_inputs(input: &Path, frozen_path: &Path, output: &Path, mode: InputSet) -> Result<()> {
    ensure!(!output.exists(), "immutable comparison exists");
    let source: Value = atomic_json::read(&input.join("report.json"))?;
    ensure!(
        source["schema_version"] == "four_model_rolling_backtest.v1"
            && source["status"] == "COMPLETE_RESEARCH_ONLY",
        "rolling source contract"
    );
    let digest = sha(&input.join("predictions.json"))?;
    ensure!(
        source["predictions_sha256"].as_str() == Some(&digest),
        "source predictions checksum"
    );
    let joint_sha = sha(frozen_path)?;
    ensure!(
        source["frozen_joint_sha256"].as_str() == Some(&joint_sha),
        "frozen identity"
    );
    let frozen = FrozenJoint::load(frozen_path)?;
    let old: Vec<Value> = atomic_json::read(&input.join("predictions.json"))?;
    let folds: Vec<Value> = atomic_json::read(&input.join("folds.json"))?;
    fs::create_dir_all(output)?;
    let mut predictions = Vec::new();
    let mut reports = Vec::new();
    let mut test_rows = Vec::new();
    for f in folds {
        let fold = f["fold"]
            .as_u64()
            .ok_or_else(|| anyhow::anyhow!("fold id"))?;
        let prefix = input.join(format!("fold_{fold:02}"));
        let manifest: Value = atomic_json::read(&prefix.join("input/report.json"))?;
        ensure!(
            manifest["dataset_sha256"].as_str() == Some(&sha(&prefix.join("input/dataset.json"))?),
            "fold dataset checksum"
        );
        let rows: Vec<JointSample> = atomic_json::read(&prefix.join("input/dataset.json"))?;
        let splits: Value = atomic_json::read(&prefix.join("fitted/splits.json"))?;
        let map = rows
            .iter()
            .map(|r| (r.window_start_ms, r))
            .collect::<BTreeMap<_, _>>();
        ensure!(map.len() == rows.len(), "duplicate input");
        let get = |key: &str| -> Result<Vec<JointSample>> {
            let ids: Vec<i64> = serde_json::from_value(splits[key].clone())?;
            ids.iter()
                .map(|id| {
                    map.get(id)
                        .map(|r| (*r).clone())
                        .ok_or_else(|| anyhow::anyhow!("missing split row"))
                })
                .collect()
        };
        let train = get("train")?;
        let val = get("validation")?;
        let cal = get("calibration")?;
        ensure!(
            train.len() >= 100 && val.len() >= 20 && cal.len() >= 15,
            "split support"
        );
        ensure!(
            train.iter().map(|r| r.target_ms).max().unwrap()
                < val.iter().map(|r| r.window_start_ms).min().unwrap()
                && val.iter().map(|r| r.target_ms).max().unwrap()
                    < cal.iter().map(|r| r.window_start_ms).min().unwrap(),
            "split leakage"
        );
        let selected = cal.iter().map(|r| r.target_ms).max().unwrap();
        let flat = prior(&train.iter().map(|r| r.outcome).collect::<Vec<_>>())[2];
        let prepare =
            |rs: &[JointSample]| -> Result<(Vec<Vec<f64>>, Vec<Probability>, Vec<usize>)> {
                let mut x = Vec::new();
                let mut b = Vec::new();
                let mut y = Vec::new();
                for r in rs {
                    ensure!(
                        r.phases[0].path.len() == 6
                            && r.phases[1].path.len() == 9
                            && r.phases.iter().all(|p| p.trade.len() == 27),
                        "feature schema"
                    );
                    let p = joint_probability(&frozen, r)?;
                    let v = mode.project(inputs(r, p));
                    ensure!(v.iter().all(|v| v.is_finite()), "nonfinite input");
                    x.push(v);
                    b.push(anchor(p, flat));
                    y.push(r.outcome);
                }
                Ok((x, b, y))
            };
        let (tx, tb, ty) = prepare(&train)?;
        let (vx, vb, vy) = prepare(&val)?;
        let (cx, cb, cy) = prepare(&cal)?;
        let only_cal = select_calibration(&cy, &cb, &vy, &vb);
        let mut best = (loss(&vy, &vb), 0usize, 0usize, Boost { trees: vec![] });
        let mut search = vec![json!({"depth":0,"rounds":0,"validation_loss":best.0})];
        for depth in [1, 2] {
            for rounds in [5, 15, 30] {
                let model = Boost::fit(&tx, &ty, &tb, depth, rounds);
                let p = vx
                    .iter()
                    .zip(&vb)
                    .map(|(x, &b)| model.predict(x, b))
                    .collect::<Result<Vec<_>>>()?;
                let l = loss(&vy, &p);
                search.push(json!({"depth":depth,"rounds":rounds,"validation_loss":l}));
                if l < best.0 - 1e-10 {
                    best = (l, depth, rounds, model);
                }
            }
        }
        let cp = cx
            .iter()
            .zip(&cb)
            .map(|(x, &b)| best.3.predict(x, b))
            .collect::<Result<Vec<_>>>()?;
        let vp = vx
            .iter()
            .zip(&vb)
            .map(|(x, &b)| best.3.predict(x, b))
            .collect::<Result<Vec<_>>>()?;
        let boost_cal = select_calibration(&cy, &cp, &vy, &vp);
        let model_file = output.join(format!("fold_{fold:02}.json"));
        atomic_json::write_pretty(
            &model_file,
            &json!({"schema_version":"direct_joint_brier_boost.v2","input_set":mode,"input_indices":mode.indices(),"actionable":false,"selected_through_ms":selected,"joint_sha256":joint_sha,"flat_prior":flat,"learning_rate":0.1,"depth":best.1,"rounds":best.2,"model":best.3,"probability_only_calibration":only_cal,"boost_calibration":boost_cal,"source_features":["joint_probability","path180[9]","log1p_path120[6]","log_quantile_delta[6]","trade180[27]","trade120[27]","trade_delta[27]"],"fold_input_sha256":manifest["dataset_sha256"],"splits_sha256":sha(&prefix.join("fitted/splits.json"))?}),
        )?;
        let restored: Value = atomic_json::read(&model_file)?;
        let model: Boost = serde_json::from_value(restored["model"].clone())?;
        let test = old
            .iter()
            .filter(|p| p["fold"] == fold && p["model"] == "joint_trade")
            .collect::<Vec<_>>();
        let mut fold_pred = Vec::new();
        for p in test {
            let id = p["window_start_ms"]
                .as_i64()
                .ok_or_else(|| anyhow::anyhow!("prediction id"))?;
            ensure!(id > selected, "test leakage");
            let r = map
                .get(&id)
                .ok_or_else(|| anyhow::anyhow!("test missing"))?;
            let base: Probability = serde_json::from_value(p["baseline_probability"].clone())?;
            let expected = anchor(joint_probability(&frozen, r)?, flat);
            ensure!(
                base == expected && p["outcome"].as_u64() == Some(r.outcome as u64),
                "paired baseline mismatch"
            );
            let x = mode.project(inputs(r, joint_probability(&frozen, r)?));
            let raw = model.predict(&x, base)?;
            ensure!(raw == best.3.predict(&x, base)?, "model serialization");
            for (name, q) in [
                ("original_joint", base),
                ("probability_only", affine(base, only_cal.0, only_cal.1)),
                (
                    "current_trade",
                    serde_json::from_value(p["probability"].clone())?,
                ),
                ("direct_boost", affine(raw, boost_cal.0, boost_cal.1)),
                ("direct_boost_raw", raw),
            ] {
                fold_pred.push(json!({"model":name,"fold":fold,"window_start_ms":id,"outcome":r.outcome,"probability":q,"actionable":false}));
            }
            test_rows.push((*r).clone());
        }
        let mut fm = BTreeMap::new();
        for name in [
            "original_joint",
            "probability_only",
            "current_trade",
            "direct_boost",
            "direct_boost_raw",
        ] {
            let rs = fold_pred
                .iter()
                .filter(|p| p["model"] == name)
                .collect::<Vec<_>>();
            let y = rs
                .iter()
                .map(|p| p["outcome"].as_u64().unwrap() as usize)
                .collect::<Vec<_>>();
            let ps = rs
                .iter()
                .map(|p| serde_json::from_value(p["probability"].clone()))
                .collect::<std::result::Result<Vec<Probability>, _>>()?;
            fm.insert(name, metrics(&y, &ps)?);
        }
        reports.push(json!({"fold":fold,"selected_depth":best.1,"selected_rounds":best.2,"search":search,"only_cal":only_cal,"boost_cal":boost_cal,"metrics":fm}));
        predictions.extend(fold_pred);
    }
    ensure!(
        test_rows
            .windows(2)
            .all(|r| r[0].window_start_ms < r[1].window_start_ms),
        "duplicate pooled test"
    );
    let y = test_rows.iter().map(|r| r.outcome).collect::<Vec<_>>();
    let probs = |name: &str| -> Result<Vec<Probability>> {
        predictions
            .iter()
            .filter(|p| p["model"] == name)
            .map(|p| Ok(serde_json::from_value(p["probability"].clone())?))
            .collect()
    };
    let base = probs("original_joint")?;
    let calibration = probs("probability_only")?;
    let mut results = BTreeMap::new();
    for name in [
        "original_joint",
        "probability_only",
        "current_trade",
        "direct_boost",
        "direct_boost_raw",
    ] {
        let p = probs(name)?;
        results.insert(name,json!({"metrics":metrics(&y,&p)?,"vs_original":paired_loss_interval(&test_rows,&p,&base),"vs_probability_only":paired_loss_interval(&test_rows,&p,&calibration)}));
    }
    atomic_json::write_pretty(&output.join("predictions.json"), &predictions)?;
    atomic_json::write_pretty(
        &output.join("report.json"),
        &json!({"schema_version":"nonlinear_joint_comparison.v2","input_set":mode,"input_indices":mode.indices(),"status":"COMPLETE_RESEARCH_ONLY","actionable":false,"future_oos":false,"test_windows":test_rows.len(),"models":results,"folds":reports,"source_predictions_sha256":digest,"predictions_sha256":sha(&output.join("predictions.json"))?,"trainer_binary_sha256":sha(&std::env::current_exe()?)?,"limitations":["same previously inspected historical test windows; not fresh OOS","projected Brier-gradient boosting, not logit boosting","training objective Brier; validation selection Log Loss","probability-only and boost calibration use independent calibration block with validation guard","three-class metrics on quality-conditioned nonflat windows","current trade predictions reused unchanged","frozen joint anchor includes Path even when direct Path inputs are excluded"]}),
    )?;
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ablation_projections_exclude_removed_information() {
        let mut a = super::super::super::tests::sample(0);
        a.phases[0].path = vec![1.; 6];
        a.phases[1].path = vec![1.; 9];
        a.phases[0].trade = vec![1.; 27];
        a.phases[1].trade = vec![1.; 27];
        let mut b = a.clone();
        b.phases[1].trade[0] += 10.;
        for mode in [InputSet::Anchor, InputSet::AnchorPath] {
            assert_eq!(mode.project(inputs(&a, 0.5)), mode.project(inputs(&b, 0.5)));
        }
        assert_ne!(
            InputSet::AnchorTrade.project(inputs(&a, 0.5)),
            InputSet::AnchorTrade.project(inputs(&b, 0.5))
        );
        b = a.clone();
        b.phases[1].path[0] += 10.;
        assert_eq!(
            InputSet::AnchorTrade.project(inputs(&a, 0.5)),
            InputSet::AnchorTrade.project(inputs(&b, 0.5))
        );
        let x = (0..103).map(|i| i as f64).collect::<Vec<_>>();
        assert_eq!(InputSet::All.project(x.clone()), x);
        assert_eq!(InputSet::Anchor.project(x.clone()), vec![0.]);
        assert_eq!(InputSet::AnchorPath.project(x.clone()), x[..22]);
        assert_eq!(
            InputSet::AnchorTrade.project(x.clone()),
            [&x[..1], &x[22..]].concat()
        );
    }
    #[test]
    fn phase120_quantiles_are_logged_before_comparison_with_phase180() {
        let mut r = super::super::super::tests::sample(0);
        r.phases[0].path = vec![3.; 6];
        r.phases[1].path = vec![4f64.ln(); 9];
        r.phases[0].trade = vec![0.; 27];
        r.phases[1].trade = vec![0.; 27];
        let x = inputs(&r, 0.5);
        assert_eq!(x.len(), 103);
        assert!(x[10..16].iter().all(|v| (*v - 4f64.ln()).abs() < 1e-12));
        assert!(x[16..22].iter().all(|v| v.abs() < 1e-12));
    }
    #[test]
    fn learns_nonlinear_response_and_roundtrips() {
        let x = (0..120).map(|i| vec![i as f64]).collect::<Vec<_>>();
        let y = (0..120)
            .map(|i| usize::from((40..80).contains(&i)))
            .collect::<Vec<_>>();
        let b = vec![[0.49, 0.49, 0.02]; 120];
        let m = Boost::fit(&x, &y, &b, 2, 30);
        let r: Boost = serde_json::from_str(&serde_json::to_string(&m).unwrap()).unwrap();
        let p = x
            .iter()
            .map(|x| m.predict(x, b[0]).unwrap())
            .collect::<Vec<_>>();
        assert!(loss(&y, &p) < loss(&y, &b) - 0.1);
        for (x, p) in x.iter().zip(&p) {
            assert_eq!(*p, r.predict(x, b[0]).unwrap());
            assert!((p.iter().sum::<f64>() - 1.).abs() < 1e-10);
        }
    }
    #[test]
    fn affine_identity_monotonicity_and_adjustment() {
        let p = [0.4, 0.59, 0.01];
        assert_eq!(affine(p, 1., 0.), p);
        assert!(affine(p, 1., 0.1)[0] > p[0]);
        assert!(affine(p, 0.5, 0.1)[0] < affine([0.6, 0.39, 0.01], 0.5, 0.1)[0]);
    }
    #[test]
    fn direct_features_include_trade_and_path_but_not_labels() {
        let a = super::super::super::tests::sample(0);
        let mut b = a.clone();
        b.outcome = 1;
        b.terminal_price = 99.;
        assert_eq!(inputs(&a, 0.5), inputs(&b, 0.5));
        b.phases[1].trade[0] += 1.;
        assert_ne!(inputs(&a, 0.5), inputs(&b, 0.5));
    }
}
