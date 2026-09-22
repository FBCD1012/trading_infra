//! Research-only causal fold contracts for reconstructed historical windows.
use crate::{
    raw_joint_model::{Window, evidence, fit_bases, sha},
    raw_path_model::PhaseRow,
};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
use std::{
    fs::File,
    io::{BufRead, BufReader, Write},
    path::{Path, PathBuf},
};
use trading_infra::storage::atomic_json;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RawWindow {
    pub event_id: String,
    pub window_start_ms: i64,
    pub target_settlement_ms: i64,
    pub m0_volatility_bps: f64,
    pub m2_features: Vec<f64>,
    pub m3_features: Vec<f64>,
    pub m2_up_bps: f64,
    pub m2_down_bps: f64,
    pub m3_up_bps: f64,
    pub m3_down_bps: f64,
    pub actual_up: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CausalFold {
    pub train_start: usize,
    pub train_end: usize,
    pub predict_start: usize,
    pub predict_end: usize,
    pub trained_through_ms: i64,
    pub first_prediction_ms: i64,
}

pub fn plan_folds(
    rows: &[RawWindow],
    min_train: usize,
    predict_batch: usize,
    embargo_ms: i64,
) -> Result<Vec<CausalFold>> {
    ensure!(
        min_train >= 2 && predict_batch > 0 && embargo_ms >= 0,
        "invalid fold configuration"
    );
    let mut ids = BTreeSet::new();
    for (i, row) in rows.iter().enumerate() {
        ensure!(
            row.target_settlement_ms == row.window_start_ms + 600_000
                && row.m0_volatility_bps.is_finite()
                && row.m0_volatility_bps > 0.0
                && row.m2_features.len() == 20
                && row.m3_features.len() == 20
                && row
                    .m2_features
                    .iter()
                    .chain(&row.m3_features)
                    .all(|v| v.is_finite())
                && [
                    row.m2_up_bps,
                    row.m2_down_bps,
                    row.m3_up_bps,
                    row.m3_down_bps
                ]
                .iter()
                .all(|v| v.is_finite() && *v >= 0.0)
                && ids.insert(&row.event_id),
            "invalid or duplicate raw window"
        );
        if i > 0 {
            ensure!(
                rows[i - 1].window_start_ms < row.window_start_ms,
                "raw windows are not strictly ordered"
            );
        }
    }
    if rows.len() < min_train + 1 {
        return Ok(Vec::new());
    }
    let mut folds = Vec::new();
    let mut predict_start = min_train;
    loop {
        while predict_start < rows.len()
            && rows[min_train - 1].target_settlement_ms + embargo_ms
                > rows[predict_start].window_start_ms
        {
            predict_start += 1;
        }
        if predict_start >= rows.len() {
            break;
        }
        let first_prediction_ms = rows[predict_start].window_start_ms;
        let train_end =
            rows.partition_point(|r| r.target_settlement_ms + embargo_ms <= first_prediction_ms);
        ensure!(
            train_end >= min_train && train_end <= predict_start,
            "fold has insufficient past-only training"
        );
        let predict_end = (predict_start + predict_batch).min(rows.len());
        folds.push(CausalFold {
            train_start: 0,
            train_end,
            predict_start,
            predict_end,
            trained_through_ms: rows[train_end - 1].target_settlement_ms,
            first_prediction_ms,
        });
        predict_start = predict_end;
    }
    Ok(folds)
}

fn merge_raw_batches(batches: Vec<Vec<RawWindow>>) -> Result<Vec<RawWindow>> {
    ensure!(!batches.is_empty(), "no raw batches");
    let mut batches = batches;
    ensure!(batches.iter().all(|b| !b.is_empty()), "empty raw batch");
    batches.sort_by_key(|b| b[0].window_start_ms);
    let rows: Vec<_> = batches.into_iter().flatten().collect();
    for pair in rows.windows(2) {
        ensure!(
            pair[0].window_start_ms < pair[1].window_start_ms,
            "overlapping or unordered raw batch windows"
        );
    }
    let mut ids = BTreeSet::new();
    ensure!(
        rows.iter().all(|r| ids.insert(&r.event_id)),
        "duplicate raw event identity"
    );
    Ok(rows)
}

fn as_training_window(r: &RawWindow) -> Window {
    let phase = |elapsed_seconds, features: &Vec<f64>, up_bps, down_bps| PhaseRow {
        event_id: r.event_id.clone(),
        window_start_ms: r.window_start_ms,
        target_settlement_ms: r.target_settlement_ms,
        elapsed_seconds,
        collector_protocol: "public_archive_event_time.v1".into(),
        collector_build_sha: "reconstructed".into(),
        features: features.clone(),
        up_bps,
        down_bps,
        actionable: false,
    };
    Window {
        event_id: r.event_id.clone(),
        m2: phase(120, &r.m2_features, r.m2_up_bps, r.m2_down_bps),
        m3: phase(180, &r.m3_features, r.m3_up_bps, r.m3_down_bps),
        actual_up: r.actual_up,
    }
}

/// First causal OOF wiring test. Uses the existing full-20-feature research
/// base fitter, not the deployed frozen M2/M3 or latest selected Path model.
pub fn export_research_oof(inputs: &[PathBuf], output: &Path, predict_batch: usize) -> Result<()> {
    ensure!(!output.exists(), "immutable OOF output exists");
    ensure!(!inputs.is_empty(), "at least one source batch required");
    let mut source_ids = Vec::new();
    let mut source_files = Vec::new();
    let mut batches = Vec::new();
    for input in inputs {
        let report: Value = atomic_json::read(&input.join("report.json"))?;
        ensure!(
            report["schema_version"] == "historical_raw_windows.v1"
                && report["status"] == "COMPLETE_RESEARCH_ONLY"
                && report["actionable"] == false,
            "invalid raw dataset report"
        );
        let file = input.join("windows.jsonl");
        let source_sha = sha(&file)?;
        ensure!(
            report["dataset_sha256"].as_str() == Some(source_sha.as_str()),
            "raw dataset SHA mismatch"
        );
        let rows: Vec<RawWindow> = BufReader::new(File::open(&file)?)
            .lines()
            .map(|line| Ok(serde_json::from_str(&line?)?))
            .collect::<Result<_>>()?;
        ensure!(
            report["rows"].as_u64() == Some(rows.len() as u64),
            "raw row count mismatch"
        );
        source_ids.push(source_sha);
        source_files.push(file);
        batches.push(rows);
    }
    let rows = merge_raw_batches(batches)?;
    let source_sha = format!("{:x}", Sha256::digest(source_ids.join("\n").as_bytes()));
    let folds = plan_folds(&rows, 128, predict_batch, 600_000)?;
    ensure!(
        !folds.is_empty(),
        "not enough raw windows for 128-row prior base fit plus embargo"
    );
    if let Some(parent) = output.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::create_dir(output)?;
    let mut out = File::create(output.join("evidence.jsonl"))?;
    let mut count = 0usize;
    for (fold_id, fold) in folds.iter().enumerate() {
        let past: Vec<_> = rows[fold.train_start..fold.train_end]
            .iter()
            .map(as_training_window)
            .collect();
        let base = fit_bases(&past)?;
        ensure!(
            base.trained_through_ms == fold.trained_through_ms,
            "base cutoff mismatch"
        );
        for row in &rows[fold.predict_start..fold.predict_end] {
            ensure!(
                base.trained_through_ms + 600_000 <= row.window_start_ms,
                "OOF embargo violated"
            );
            let e = evidence(&base, &as_training_window(row))?;
            serde_json::to_writer(
                &mut out,
                &json!({
                    "schema_version":"historical_research_oof.v1",
                    "source_tier":"public_archive_event_time_reconstruction",
                    "base_family":"raw_joint_full20_research.v1",
                    "same_as_deployed_m2_m3":false,
                    "same_as_latest_selected_path":false,
                    "fold_id":fold_id,
                    "train_rows":fold.train_end-fold.train_start,
                    "trained_through_ms":fold.trained_through_ms,
                    "source_dataset_sha256":source_sha,
                    "evidence":e,
                    "online_availability_verified":false,
                    "actionable":false
                }),
            )?;
            out.write_all(b"\n")?;
            count += 1;
        }
    }
    out.sync_all()?;
    for (file, id) in source_files.iter().zip(&source_ids) {
        ensure!(
            sha(file)? == *id,
            "raw source changed during OOF generation"
        );
    }
    atomic_json::write_pretty_durable_new(
        &output.join("report.json"),
        &json!({
            "schema_version":"historical_research_oof.v1",
            "status":"COMPLETE_RESEARCH_ONLY",
            "source_dataset_sha256":source_sha,
            "source_batch_sha256":source_ids,
            "evidence_sha256":sha(&output.join("evidence.jsonl"))?,
            "source_rows":rows.len(),"folds":folds,"oof_rows":count,
            "base_family":"raw_joint_full20_research.v1",
            "same_as_deployed_m2_m3":false,
            "same_as_latest_selected_path":false,
            "online_availability_verified":false,
            "future_oos":false,"actionable":false,"release_ready":false,
            "caveats":["This verifies causal OOF wiring with the existing research base fitter, not the deployed frozen M2/M3 or latest selected Path model.",
                "OOF rows from two cached days are insufficient for a trustworthy new fusion model."]
        }),
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(i: i64) -> RawWindow {
        RawWindow {
            event_id: format!("window-{i}"),
            window_start_ms: i * 600_000,
            target_settlement_ms: (i + 1) * 600_000,
            m0_volatility_bps: 10.0,
            m2_features: vec![0.0; 20],
            m3_features: vec![0.0; 20],
            m2_up_bps: 1.0,
            m2_down_bps: 2.0,
            m3_up_bps: 1.0,
            m3_down_bps: 2.0,
            actual_up: i % 2 == 0,
        }
    }

    #[test]
    fn folds_have_past_only_training_and_nonoverlapping_predictions() {
        let rows: Vec<_> = (0..20).map(row).collect();
        let folds = plan_folds(&rows, 5, 4, 600_000).unwrap();
        assert_eq!(folds[0].train_end, 5);
        assert_eq!(folds[0].predict_start, 6);
        assert_eq!(folds[0].predict_end, 10);
        assert_eq!(folds[1].predict_start, 10);
        for f in &folds {
            assert!(f.trained_through_ms + 600_000 <= f.first_prediction_ms);
            assert!(f.train_end <= f.predict_start);
        }
    }

    #[test]
    fn folds_reject_unsorted_or_duplicate_windows() {
        let mut rows: Vec<_> = (0..10).map(row).collect();
        rows.swap(2, 3);
        assert!(plan_folds(&rows, 3, 2, 600_000).is_err());
        rows.sort_by_key(|r| r.window_start_ms);
        rows[4].event_id = rows[3].event_id.clone();
        assert!(plan_folds(&rows, 3, 2, 600_000).is_err());
    }

    #[test]
    fn merge_orders_batches_and_rejects_overlapping_windows() {
        let merged =
            merge_raw_batches(vec![(10..12).map(row).collect(), (0..2).map(row).collect()])
                .unwrap();
        assert_eq!(
            merged.iter().map(|r| r.window_start_ms).collect::<Vec<_>>(),
            vec![0, 600_000, 6_000_000, 6_600_000]
        );
        assert!(merge_raw_batches(vec![vec![row(0)], vec![row(0)]]).is_err());
    }
}
