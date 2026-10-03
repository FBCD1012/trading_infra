use super::{
    model::Probability,
    runner::{metrics, train_split},
    splits::daily,
};
use crate::raw_joint_model::sha;
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::Path,
};
use trading_infra::storage::atomic_json;

const MODELS: [&str; 5] = [
    "frozen_joint",
    "rebuilt_joint",
    "rebuilt_trade",
    "rebuilt_wall",
    "rebuilt_trade_wall",
];
pub(super) fn summarize(rows: &[Value], model: &str) -> Result<Value> {
    let mut ids = BTreeSet::new();
    let mut days = BTreeMap::<i64, Vec<&Value>>::new();
    for r in rows {
        ensure!(
            ids.insert(r["window_start_ms"].as_i64().context("WINDOW")?),
            "DUPLICATE_TEST_WINDOW"
        );
        days.entry(r["utc_day"].as_i64().context("DAY")?)
            .or_default()
            .push(r);
    }
    let score = |rows: &[&Value], name: &str| -> Result<Value> {
        let y = rows
            .iter()
            .map(|r| r["outcome"].as_u64().map(|v| v as usize).context("OUTCOME"))
            .collect::<Result<Vec<_>>>()?;
        let p = rows
            .iter()
            .map(|r| serde_json::from_value::<Probability>(r[name].clone()).map_err(Into::into))
            .collect::<Result<Vec<_>>>()?;
        metrics(&y, &p)
    };
    let mut results = vec![];
    let mut improved = 0;
    let mut worsened = 0;
    for (day, group) in days {
        let m = score(&group, model)?;
        let b = score(&group, "frozen_joint")?;
        let delta = m["log_loss"].as_f64().unwrap() - b["log_loss"].as_f64().unwrap();
        if delta < -1e-12 {
            improved += 1;
        } else if delta > 1e-12 {
            worsened += 1;
        }
        results.push(json!({"utc_day":day,"date":chrono::DateTime::from_timestamp(day*86400,0).context("DATE")?.format("%Y-%m-%d").to_string(),"metrics":m,"frozen_metrics":b,"log_loss_delta":delta}));
    }
    let worst = results
        .iter()
        .max_by(|a, b| {
            a["log_loss_delta"]
                .as_f64()
                .unwrap()
                .total_cmp(&b["log_loss_delta"].as_f64().unwrap())
        })
        .cloned();
    Ok(
        json!({"model":model,"pooled":score(&rows.iter().collect::<Vec<_>>(),model)?,"improved_days":improved,"worsened_days":worsened,"equal_days":results.len()-improved-worsened,"worst_day":worst,"days":results}),
    )
}

pub fn run(input: &Path, frozen: &Path, output: &Path) -> Result<()> {
    ensure!(!output.exists(), "IMMUTABLE_OUTPUT_EXISTS");
    let rows: Vec<Value> = serde_json::from_slice(&fs::read(input.join("dataset.json"))?)?;
    let source: Value = serde_json::from_slice(&fs::read(input.join("report.json"))?)?;
    ensure!(
        source["dataset_sha256"] == sha(&input.join("dataset.json"))?
            && source["frozen_joint_sha256"] == sha(frozen)?,
        "DATASET_IDENTITY"
    );
    let starts = rows
        .iter()
        .map(|r| r["window_start_ms"].as_i64().context("START"))
        .collect::<Result<Vec<_>>>()?;
    let targets = rows
        .iter()
        .map(|r| r["target_ms"].as_i64().context("TARGET"))
        .collect::<Result<Vec<_>>>()?;
    let (folds, skipped) = daily(&starts, &targets)?;
    ensure!(!folds.is_empty(), "NO_ELIGIBLE_DAILY_FOLD");
    fs::create_dir_all(output)?;
    atomic_json::write_pretty(
        &output.join("protocol.json"),
        &json!({"schema_version":"joint_cross_date.v1","timezone":"UTC","split":"train before D-2; tune D-2; calibrate D-1; test D","minimum_rows":[120,40,30,20],"minimum_training_dates":3,"fold_days":folds.iter().map(|(d,_)|d).collect::<Vec<_>>(),"skipped_dates":skipped,"search":"unchanged original runner grid; no test-dependent tuning","dataset_sha256":source["dataset_sha256"],"frozen_sha256":sha(frozen)?,"future_oos":false,"actionable":false}),
    )?;
    let mut predictions = vec![];
    let mut manifests = vec![];
    for (day, split) in folds {
        let dir = output.join(format!("day_{day}"));
        train_split(input, frozen, &dir, Some(split.clone()))?;
        let path = dir.join("predictions.json");
        let mut p: Vec<Value> = serde_json::from_slice(&fs::read(&path)?)?;
        ensure!(p.len() == split.test.len(), "FOLD_PREDICTION_COUNT");
        for (r, &i) in p.iter_mut().zip(&split.test) {
            ensure!(
                r["window_start_ms"] == starts[i] && r["outcome"] == rows[i]["outcome"],
                "FOLD_JOIN"
            );
            r["utc_day"] = json!(day);
        }
        manifests.push(json!({"utc_day":day,"predictions_sha256":sha(&path)?,"report_sha256":sha(&dir.join("report.json"))?,"train":split.train.len(),"tuning":split.tuning.len(),"calibration":split.calibration.len(),"test":split.test.len()}));
        predictions.extend(p);
    }
    let results = MODELS
        .iter()
        .map(|m| summarize(&predictions, m))
        .collect::<Result<Vec<_>>>()?;
    atomic_json::write_pretty(&output.join("predictions.json"), &predictions)?;
    atomic_json::write_pretty(
        &output.join("report.json"),
        &json!({"schema_version":"joint_cross_date_report.v1","dataset_sha256":source["dataset_sha256"],"predictions_sha256":sha(&output.join("predictions.json"))?,"folds":manifests,"skipped_dates":skipped,"test_rows":predictions.len(),"results":results,"source_limitations":source["limitations"],"limitations":["Inspected historical development dates, not fresh OOS","Pooled AUC includes cross-day pairs; use daily AUC to assess daily ranking","Expanding folds retrain the method; they do not retrospectively test the final frozen candidate","No statistical significance claim with few days"],"future_oos":false,"actionable":false}),
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn summary_preserves_paired_days_and_null_auc() {
        let rows = vec![
            json!({"utc_day":1,"window_start_ms":1,"outcome":0,"frozen_joint":[0.6,0.4,0.],"candidate":[0.8,0.2,0.]}),
            json!({"utc_day":2,"window_start_ms":2,"outcome":1,"frozen_joint":[0.4,0.6,0.],"candidate":[0.8,0.2,0.]}),
        ];
        let s = summarize(&rows, "candidate").unwrap();
        assert_eq!(s["improved_days"], 1);
        assert_eq!(s["worsened_days"], 1);
        assert_eq!(s["days"][0]["metrics"]["up_auc"], serde_json::Value::Null);
        assert_eq!(s["pooled"]["samples"], 2);
        let mut duplicate = rows.clone();
        duplicate.push(rows[0].clone());
        assert!(summarize(&duplicate, "candidate").is_err());
    }
}
