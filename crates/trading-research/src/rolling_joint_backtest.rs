//! Paired chronological replay of four preserved-joint structures.
use super::*;

fn prefix_ends(n: usize) -> Vec<usize> {
    if n < 240 {
        return vec![];
    }
    let mut ends = vec![240];
    while *ends.last().unwrap() < n {
        ends.push((ends.last().unwrap() * 100).div_ceil(85).min(n));
    }
    ends
}
fn align(row: &JointSample, h: &Value) -> Result<JointSample> {
    let e = &h["evidence"];
    ensure!(
        e["window_start_ms"].as_i64() == Some(row.window_start_ms)
            && e["target_settlement_ms"].as_i64() == Some(row.target_ms)
            && row.target_ms == row.window_start_ms + 600_000,
        "WINDOW_IDENTITY"
    );
    ensure!(h["strike"].as_f64() == Some(row.strike), "STRIKE_MISMATCH");
    for (key, target) in [
        ("strike_event_time_ms", row.window_start_ms),
        ("settlement_event_time_ms", row.target_ms),
    ] {
        ensure!(
            h[key]
                .as_i64()
                .is_some_and(|t| (target - 2000..=target).contains(&t)),
            "BOUNDARY_TIME"
        );
    }
    let path: Vec<f64> = serde_json::from_value(e["path"].clone())?;
    ensure!(
        path == row.phases[1].path
            && e["p2"].as_f64() == row.phases[1].direction.first().copied()
            && e["p3"].as_f64() == row.phases[1].direction.get(1).copied(),
        "BASE_FEATURE_MISMATCH"
    );
    let price = h["settlement"]
        .as_f64()
        .ok_or_else(|| anyhow::anyhow!("SETTLEMENT_MISSING"))?;
    ensure!(
        price.is_finite() && price > 0. && price != row.strike,
        "INVALID_OR_FLAT_SETTLEMENT"
    );
    let outcome = usize::from(price < row.strike);
    ensure!(
        e["actual_up"].as_bool() == Some(outcome == 0),
        "LABEL_MISMATCH"
    );
    let mut aligned = row.clone();
    aligned.terminal_price = price;
    aligned.outcome = outcome;
    Ok(aligned)
}

/// Expanding chronological backtest, with previously inspected data explicitly labeled.
pub fn run(
    input: &Path,
    frozen: &Path,
    official_dirs: &[std::path::PathBuf],
    output: &Path,
) -> Result<()> {
    use std::io::{BufRead, BufReader};
    ensure!(!output.exists(), "immutable rolling output exists");
    let source: Value = atomic_json::read(&input.join("report.json"))?;
    ensure!(
        source["schema_version"] == "microstructure_joint_dataset.v1"
            && source["status"] == "COMPLETE_RESEARCH_ONLY"
            && source["actionable"] == false,
        "invalid source manifest"
    );
    let dataset_sha = sha(&input.join("dataset.json"))?;
    ensure!(
        source["dataset_sha256"].as_str() == Some(&dataset_sha),
        "dataset checksum"
    );
    let frozen_sha = sha(frozen)?;
    ensure!(
        source["frozen_base_sha256"].as_str() == Some(&frozen_sha),
        "frozen identity"
    );
    let original: Vec<JointSample> = atomic_json::read(&input.join("dataset.json"))?;
    ensure!(
        original
            .windows(2)
            .all(|w| w[0].window_start_ms < w[1].window_start_ms),
        "duplicate or unordered local windows"
    );
    let mut official = BTreeMap::new();
    let mut receipts = Vec::new();
    for dir in official_dirs {
        let report: Value = atomic_json::read(&dir.join("report.json"))?;
        let file = dir.join("predictions.jsonl");
        let digest = sha(&file)?;
        ensure!(
            report["prediction_sha256"].as_str() == Some(&digest)
                && report["artifact_sha256"].as_str() == Some(&frozen_sha),
            "official checksum or artifact mismatch"
        );
        for line in BufReader::new(fs::File::open(&file)?).lines() {
            let r: Value = serde_json::from_str(&line?)?;
            ensure!(
                r["schema_version"] == "historical_joint_prediction.v1" && r["actionable"] == false,
                "official prediction schema"
            );
            let id = r["evidence"]["window_start_ms"]
                .as_i64()
                .ok_or_else(|| anyhow::anyhow!("official identity missing"))?;
            ensure!(
                official.insert(id, r).is_none(),
                "duplicate official window"
            );
        }
        receipts.push(json!({"directory":dir,"predictions_sha256":digest,"report_sha256":sha(&dir.join("report.json"))?}));
    }
    let mut rows = Vec::new();
    let mut exclusions = Vec::new();
    let mut changed_labels = 0;
    let mut changed_prices = 0;
    for row in &original {
        match official.get(&row.window_start_ms) {
            None => exclusions.push(json!({"window_start_ms":row.window_start_ms,"reason":"NO_ELIGIBLE_OFFICIAL_WINDOW"})),
            Some(h) => match align(row,h) {
                Ok(r) => { changed_labels += usize::from(r.outcome != row.outcome); changed_prices += usize::from(r.terminal_price != row.terminal_price); rows.push(r); },
                Err(e) => exclusions.push(json!({"window_start_ms":row.window_start_ms,"reason":e.to_string()})),
            }
        }
    }
    ensure!(
        rows.len() >= 240,
        "insufficient aligned windows: {}",
        rows.len()
    );
    let anchor = FrozenJoint::load(frozen)?;
    for row in &rows {
        joint_probability(&anchor, row)?;
    }
    fs::create_dir_all(output)?;
    atomic_json::write_pretty(&output.join("aligned_dataset.json"), &rows)?;
    atomic_json::write_pretty(&output.join("exclusions.json"), &exclusions)?;
    let mut predictions: Vec<Value> = Vec::new();
    let mut folds = Vec::new();
    let mut previous_last = i64::MIN;
    for (fold, end) in prefix_ends(rows.len()).into_iter().enumerate() {
        let fold_dir = output.join(format!("fold_{fold:02}"));
        let fold_input = fold_dir.join("input");
        let fitted = fold_dir.join("fitted");
        fs::create_dir_all(&fold_input)?;
        atomic_json::write_pretty(&fold_input.join("dataset.json"), &rows[..end])?;
        let mut manifest = source.clone();
        manifest["dataset_sha256"] = json!(sha(&fold_input.join("dataset.json"))?);
        manifest["matched_windows"] = json!(end);
        manifest["target"] =
            json!("fixed T0+600; last-at-or-before official settlement; nonflat common windows");
        manifest["parent_dataset_sha256"] = json!(dataset_sha);
        manifest["official_sources"] = json!(receipts);
        atomic_json::write_pretty(&fold_input.join("report.json"), &manifest)?;
        super::train(&fold_input, frozen, &fitted)?;
        let generated: Vec<Value> = atomic_json::read(&fitted.join("predictions.json"))?;
        let mut count = 0;
        for mut p in generated {
            let t = p["window_start_ms"]
                .as_i64()
                .ok_or_else(|| anyhow::anyhow!("prediction identity"))?;
            if t <= previous_last {
                continue;
            }
            p["fold"] = json!(fold);
            predictions.push(p);
            count += 1;
        }
        folds.push(json!({"fold":fold,"prefix_windows":end,"new_test_windows":count/3,"previous_scored_through_ms":if previous_last==i64::MIN {None}else{Some(previous_last)},"report":fitted.join("report.json")}));
        previous_last = rows[end - 1].window_start_ms;
    }
    let mut results = BTreeMap::new();
    let names = ["joint_trade", "joint_wall", "joint_trade_wall"];
    let reference = predictions
        .iter()
        .filter(|p| p["model"] == names[0])
        .collect::<Vec<_>>();
    let ids = reference
        .iter()
        .map(|p| p["window_start_ms"].as_i64().unwrap())
        .collect::<Vec<_>>();
    ensure!(
        ids.windows(2).all(|w| w[0] < w[1]),
        "duplicate test windows"
    );
    let test = rows
        .iter()
        .filter(|r| ids.binary_search(&r.window_start_ms).is_ok())
        .cloned()
        .collect::<Vec<_>>();
    let labels = test.iter().map(|r| r.outcome).collect::<Vec<_>>();
    let base = reference
        .iter()
        .map(|p| serde_json::from_value::<Probability>(p["baseline_probability"].clone()))
        .collect::<std::result::Result<Vec<_>, _>>()?;
    ensure!(base.len() == test.len(), "baseline coverage");
    results.insert("original_joint", json!({"metrics":metrics(&labels,&base)?}));
    for name in names {
        let ps = predictions
            .iter()
            .filter(|p| p["model"] == name)
            .collect::<Vec<_>>();
        ensure!(
            ps.iter()
                .map(|p| p["window_start_ms"].as_i64().unwrap())
                .collect::<Vec<_>>()
                == ids,
            "paired coverage"
        );
        let values = ps
            .iter()
            .map(|p| serde_json::from_value::<Probability>(p["probability"].clone()))
            .collect::<std::result::Result<Vec<_>, _>>()?;
        results.insert(name,json!({"metrics":metrics(&labels,&values)?,"paired_vs_complete_joint":paired_loss_interval(&test,&values,&base)}));
    }
    atomic_json::write_pretty(&output.join("predictions.json"), &predictions)?;
    atomic_json::write_pretty(&output.join("folds.json"), &folds)?;
    atomic_json::write_pretty(
        &output.join("report.json"),
        &json!({"schema_version":"four_model_rolling_backtest.v1","status":"COMPLETE_RESEARCH_ONLY","actionable":false,"future_oos":false,"release_ready":false,"original_windows":original.len(),"aligned_windows":rows.len(),"excluded_windows":exclusions.len(),"changed_settlement_prices":changed_prices,"changed_labels":changed_labels,"test_windows":test.len(),"folds":folds.len(),"models":results,"source_dataset_sha256":dataset_sha,"frozen_joint_sha256":frozen_sha,"predictions_sha256":sha(&output.join("predictions.json"))?,"trainer_binary_sha256":sha(&std::env::current_exe()?)?,"official_sources":receipts,"limitations":["pretrained full joint anchor retained; enhancements refit per historical prefix","previously inspected data; chronological diagnostic not new Future OOS","official evaluator excludes flat and stale windows","local trade/wall snapshots retained; not reconstructed from public trade-only archive","pooled AUC spans different historical fitted models; inspect fold metrics too","probability metrics, not executable strategy returns"]}),
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn prefixes_expand_without_duplicate_test_windows() {
        assert_eq!(prefix_ends(346), vec![240, 283, 333, 346]);
        let mut ids = std::collections::BTreeSet::new();
        let mut boundary = 0;
        for end in prefix_ends(346) {
            for i in (end * 85 / 100).max(boundary)..end {
                assert!(ids.insert(i));
            }
            boundary = end;
        }
        assert_eq!(ids.len(), 142);
    }
    #[test]
    fn official_alignment_changes_only_settlement_and_rejects_mismatches() {
        let mut row = super::super::super::tests::sample(1_900_000_200_000);
        row.strike = 100.;
        row.terminal_price = 101.;
        row.outcome = 0;
        let h = json!({"strike":100.,"settlement":99.,"strike_event_time_ms":row.window_start_ms,
            "settlement_event_time_ms":row.target_ms,"evidence":{"window_start_ms":row.window_start_ms,
            "target_settlement_ms":row.target_ms,"actual_up":false,"p2":row.phases[1].direction[0],
            "p3":row.phases[1].direction[1],"path":row.phases[1].path}});
        let aligned = align(&row, &h).unwrap();
        assert_eq!(aligned.outcome, 1);
        assert_eq!(aligned.terminal_price, 99.);
        assert_eq!(aligned.phases[1].wall, row.phases[1].wall);
        let mut bad = h.clone();
        bad["settlement_event_time_ms"] = json!(row.target_ms + 1);
        assert!(align(&row, &bad).is_err());
        bad = h.clone();
        bad["strike"] = json!(101.);
        assert!(align(&row, &bad).is_err());
        bad = h.clone();
        bad["evidence"]["p3"] = json!(0.991);
        assert!(align(&row, &bad).is_err());
    }
}
