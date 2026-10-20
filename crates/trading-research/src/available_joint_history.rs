//! Current trade contract on saved causal base folds; no live or depth input.
use crate::{
    available_joint_data::reconstruct_public,
    available_joint_research::{checked_file, lines, read, save},
    dynamic_joint_live::features::correction_inputs,
    historical_dynamic_enhancement::{
        bootstrap, validate_inventory, validate_rows, EvidenceRow, PreparedRow, Scored,
    },
    historical_walkforward::RawWindow,
    observable_depth_dataset::MatchingBase,
    observable_depth_training::{
        context_names, fit_trade, summarize, trade_context_indices, DatasetRow, Evaluation,
        Prediction,
    },
    raw_joint_model::sha,
};
use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::Path,
};

pub const PROTOCOL: &str = "available_trade_walkforward.v1";
type Blocks = Vec<(String, i64, i64)>;

/// Original test IDs remain unchanged. The old calibration block becomes
/// additional gate-fit data; the current trade protocol has no calibrator.
pub fn fit_fold(
    rows: &[DatasetRow],
    evidence: &[EvidenceRow],
    blocks: &[(String, i64, i64)],
    identity: String,
    cutoff: i64,
) -> Result<Evaluation> {
    ensure!(
        !rows.is_empty() && rows.len() == evidence.len(),
        "HISTORY_ROW_COUNT"
    );
    let prepared = evidence
        .iter()
        .cloned()
        .map(|e| PreparedRow {
            evidence: e,
            depth: None,
            depth_rejection: Some("PUBLIC_NO_EXACT_DEPTH".into()),
        })
        .collect::<Vec<_>>();
    validate_rows(&prepared, blocks)?;
    for (r, e) in rows.iter().zip(evidence) {
        ensure!(
            e.fold == evidence[0].fold
                && e.joint_selected_through_ms == cutoff
                && cutoff < r.window_start_ms
                && r.window_start_ms == e.window_start_ms
                && r.target_ms == e.target_settlement_ms
                && r.outcome == usize::from(!e.actual_up)
                && r.depth.is_none()
                && r.context.len() == context_names().len(),
            "HISTORY_ROW_IDENTITY_OR_CUTOFF"
        );
        let old = correction_inputs(
            r.base,
            &r.context[3..12],
            &r.context[12..18],
            &r.context[45..72],
            &r.context[18..45],
        )?;
        ensure!(
            old.len() == e.inputs.len()
                && old
                    .iter()
                    .zip(&e.inputs)
                    .all(|(a, b)| (a - b).abs() < 1e-12),
            "HISTORY_CONTEXT_REPRODUCTION"
        );
    }
    let result = fit_trade(rows, blocks[1].1, blocks[3].1, identity)?;
    ensure!(
        result
            .predictions
            .iter()
            .map(|r| r.window_start_ms)
            .eq(evidence
                .iter()
                .filter(|e| e.partition == "test")
                .map(|e| e.window_start_ms)),
        "HISTORY_TEST_COHORT_CHANGED"
    );
    Ok(result)
}

#[derive(Deserialize)]
struct Flow {
    event_id: String,
    window_start_ms: i64,
    phase120: Vec<f64>,
    phase180: Vec<f64>,
    source_tier: String,
    online_availability_verified: bool,
}
struct SourceRow {
    raw: RawWindow,
    flow: Flow,
}

fn bind(path: &Path, sources: &mut Vec<Value>) -> Result<Value> {
    let hash = sha(path)?;
    let result = read(path)?;
    checked_file(path, &hash, sources)?;
    Ok(result)
}

fn load_raw(
    root: &Path,
    manifest: &Value,
    sources: &mut Vec<Value>,
) -> Result<BTreeMap<i64, SourceRow>> {
    ensure!(
        manifest["schema_version"] == "three_month_retraining_source.v1",
        "HISTORY_RAW_PROTOCOL"
    );
    let mut all = BTreeMap::new();
    for b in manifest["batches"].as_array().context("HISTORY_BATCHES")? {
        let name = b["directory"].as_str().context("HISTORY_BATCH_NAME")?;
        ensure!(
            !name.is_empty()
                && name
                    .chars()
                    .all(|c| c.is_ascii_digit() || c == '-' || c == '_'),
            "HISTORY_BATCH_PATH"
        );
        let dir = root.join(name);
        for (file, key) in [
            ("windows.jsonl", "dataset_sha256"),
            ("trade_inputs.jsonl", "trade_inputs_sha256"),
        ] {
            checked_file(
                &dir.join(file),
                b[key].as_str().context("HISTORY_BATCH_HASH")?,
                sources,
            )?;
        }
        let raw = lines::<RawWindow>(&dir.join("windows.jsonl"))?;
        let flows = lines::<Flow>(&dir.join("trade_inputs.jsonl"))?;
        ensure!(
            raw.len() == b["rows"].as_u64().context("HISTORY_BATCH_COUNT")? as usize
                && flows.len() == raw.len(),
            "HISTORY_BATCH_COUNT"
        );
        let mut by_start = BTreeMap::new();
        for f in flows {
            ensure!(
                by_start.insert(f.window_start_ms, f).is_none(),
                "HISTORY_DUPLICATE_FLOW"
            );
        }
        for r in raw {
            let f = by_start
                .remove(&r.window_start_ms)
                .context("HISTORY_FLOW_MISSING")?;
            ensure!(
                f.event_id == r.event_id
                    && f.source_tier == "public_archive_event_time_reconstruction"
                    && !f.online_availability_verified
                    && f.phase120.len() == 27
                    && f.phase180.len() == 27
                    && f.phase120.iter().chain(&f.phase180).all(|v| v.is_finite()),
                "HISTORY_FLOW_IDENTITY"
            );
            ensure!(
                all.insert(r.window_start_ms, SourceRow { raw: r, flow: f })
                    .is_none(),
                "HISTORY_DUPLICATE_RAW"
            );
        }
        ensure!(by_start.is_empty(), "HISTORY_UNMATCHED_FLOW");
    }
    Ok(all)
}

#[derive(Clone, Serialize, Deserialize)]
pub struct FoldPrediction {
    pub fold: usize,
    #[serde(flatten)]
    pub prediction: Prediction,
}

fn file_hashes(dir: &Path, names: &[&str]) -> Result<BTreeMap<String, String>> {
    names
        .iter()
        .map(|&n| Ok((n.into(), sha(&dir.join(format!("{n}.json")))?)))
        .collect()
}

pub fn run(history: &Path, raw: &Path, output: &Path) -> Result<()> {
    ensure!(!output.exists(), "IMMUTABLE_OUTPUT_EXISTS");
    let mut sources = vec![];
    let protocol = bind(&history.join("protocol.json"), &mut sources)?;
    let parent = bind(&history.join("report.json"), &mut sources)?;
    ensure!(
        parent["protocol_sha256"] == sha(&history.join("protocol.json"))?,
        "HISTORY_PROTOCOL_HASH"
    );
    let manifest = bind(&raw.join("manifest.json"), &mut sources)?;
    ensure!(
        protocol["source_manifest_sha256"] == sha(&raw.join("manifest.json"))?,
        "HISTORY_MANIFEST_HASH"
    );
    let truth = load_raw(raw, &manifest, &mut sources)?;
    let start = protocol["first_test_ms"]
        .as_i64()
        .context("HISTORY_FIRST_TEST")?;
    let end = protocol["test_end_ms"]
        .as_i64()
        .context("HISTORY_TEST_END")?;
    let step = protocol["fold_days"]
        .as_i64()
        .context("HISTORY_FOLD_DAYS")?
        * 86_400_000;
    ensure!(end > start && step > 0, "HISTORY_FOLD_RANGE");
    validate_inventory(
        &parent,
        truth.len(),
        ((end - start + step - 1) / step) as usize,
    )?;
    fs::create_dir_all(output.parent().context("HISTORY_OUTPUT_PARENT")?)?;
    fs::create_dir(output)?;
    save(
        output,
        "protocol",
        &json!({"schema_version":PROTOCOL,"created_at":chrono::Utc::now(),"history":history,"raw":raw,
        "source_start":manifest["start"],"source_end":manifest["end"],"source_utc_days":manifest["utc_days"],
        "parent_protocol":protocol,"binary_sha256":sha(&std::env::current_exe()?)?,
        "compiled_source_sha256":{
            "runner":format!("{:x}",Sha256::digest(include_str!("available_joint_history.rs"))),
            "reconstruction":format!("{:x}",Sha256::digest(include_str!("available_joint_data.rs"))),
            "training":format!("{:x}",Sha256::digest(include_str!("observable_depth_training.rs"))),
            "gate":format!("{:x}",Sha256::digest(include_str!("dynamic_wall_gate.rs")))},
        "context_names":context_names(),"expert_context_indices":trade_context_indices(),
        "parameters":{"expert_depth":2,"rounds":40,"expert_min_leaf":30,"gate_depth":1,"gate_min_leaf":20,"lambda":0.01,"minimum_counts":[80,40,40]},
        "expert_stage":"correction_fit","gate_stages":["correction_select","correction_calibrate"],"calibration":"none",
        "source_tier":"public_archive_event_time_reconstruction","aggregate_depth":"not_read_or_admitted","local_continuous_depth":"separate_unchanged_artifact",
        "feature_cut_seconds":180,"target_seconds":600,"strict_boundary":"target plus 2000ms before next stage",
        "future_oos":false,"promotion":false,"selection":"single predeclared current trade contract; no test tuning"}),
    )?;
    let result = run_folds(history, output, &truth, &parent, &mut sources);
    if let Err(e) = &result {
        save(
            output,
            "failure",
            &json!({"reason":format!("{e:#}"),"promotion":false}),
        )?;
    }
    result
}

fn run_folds(
    history: &Path,
    output: &Path,
    truth: &BTreeMap<i64, SourceRow>,
    parent: &Value,
    sources: &mut Vec<Value>,
) -> Result<()> {
    let mut predictions = vec![];
    let mut reports = vec![];
    let mut test_ids = BTreeSet::new();
    let mut stage_ids: BTreeMap<String, BTreeSet<i64>> = BTreeMap::new();
    let mut files = BTreeMap::new();
    for f in parent["folds"].as_array().context("HISTORY_FOLDS")? {
        let fold = f["fold"].as_u64().context("HISTORY_FOLD_ID")? as usize;
        let dir = history.join(format!("fold_{fold:02}"));
        let own = bind(&dir.join("report.json"), sources)?;
        ensure!(own == *f, "HISTORY_FOLD_REPORT_CHANGED");
        for (name, key) in [
            ("bases.json", "bases"),
            ("joint.json", "joint"),
            ("correction_inputs.jsonl", "correction_inputs"),
        ] {
            checked_file(
                &dir.join(name),
                f["hashes"][key].as_str().context("HISTORY_FOLD_HASH")?,
                sources,
            )?;
        }
        let base = MatchingBase::load(&dir)?;
        let deps: Value = read(&dir.join("bases.json"))?;
        let base_cutoff = [
            deps["m2"]["trained_through_ms"].as_i64(),
            deps["m3"]["trained_through_ms"].as_i64(),
            deps["path"]["selected_through_ms"].as_i64(),
        ]
        .into_iter()
        .collect::<Option<Vec<_>>>()
        .context("HISTORY_BASE_CUTOFF")?
        .into_iter()
        .max()
        .unwrap();
        let evidence = lines::<EvidenceRow>(&dir.join("correction_inputs.jsonl"))?;
        let blocks: Blocks = f["blocks"]
            .as_array()
            .context("HISTORY_BLOCKS")?
            .iter()
            .skip(4)
            .map(|b| {
                Ok((
                    b["name"].as_str().context("HISTORY_BLOCK_NAME")?.into(),
                    b["start"].as_i64().context("HISTORY_BLOCK_START")?,
                    b["end"].as_i64().context("HISTORY_BLOCK_END")?,
                ))
            })
            .collect::<Result<_>>()?;
        let mut rows = vec![];
        for e in &evidence {
            ensure!(
                e.fold == fold && e.base_selected_through_ms == base_cutoff,
                "HISTORY_FOLD_BASE_IDENTITY"
            );
            let s = truth
                .get(&e.window_start_ms)
                .context("HISTORY_RAW_JOIN_MISSING")?;
            ensure!(
                e.event_id == s.raw.event_id
                    && e.target_settlement_ms == s.raw.target_settlement_ms
                    && e.actual_up == s.raw.actual_up,
                "HISTORY_RAW_JOIN_CONFLICT"
            );
            rows.push(reconstruct_public(&s.raw, &s.flow.phase120, &s.flow.phase180, &base)?.row);
            stage_ids
                .entry(e.partition.clone())
                .or_default()
                .insert(e.window_start_ms);
        }
        for (i, b) in blocks.iter().enumerate() {
            ensure!(
                evidence.iter().filter(|e| e.partition == b.0).count() as u64
                    == f["counts"][i + 4].as_u64().context("HISTORY_STAGE_COUNT")?,
                "HISTORY_STAGE_COUNT_CHANGED"
            );
        }
        tracing::info!(
            module = "available-joint-history",
            event_code = "research.available_history.fold_training",
            fold,
            rows = rows.len(),
            "Verified fold; fitting current trade expert and gate"
        );
        let mut result = fit_fold(
            &rows,
            &evidence,
            &blocks,
            base.identity.clone(),
            base.inference().cutoff_ms,
        )?;
        for p in &result.predictions {
            ensure!(test_ids.insert(p.window_start_ms), "HISTORY_DUPLICATE_TEST");
            predictions.push(FoldPrediction {
                fold,
                prediction: p.clone(),
            });
        }
        let dst = output.join(format!("fold_{fold:02}"));
        fs::create_dir(&dst)?;
        base.save_exact(&dir, &dst)?;
        save(&dst, "dataset", &rows)?;
        save(&dst, "model", &result.model)?;
        save(&dst, "predictions", &result.predictions)?;
        let model = serde_json::to_value(&result.model)?;
        result.report["fold"] = json!(fold);
        result.report["base_identity"] = json!(base.identity);
        result.report["base_selected_through_ms"] = json!(base.inference().cutoff_ms);
        result.report["original_blocks"] = json!(blocks);
        result.report["learned_gate"] = model["gate"].clone();
        result.report["source_tier"] = json!("public_archive_event_time_reconstruction");
        result.report["hashes"] = json!(file_hashes(
            &dst,
            &["bases", "joint", "dataset", "model", "predictions"]
        )?);
        save(&dst, "report", &result.report)?;
        for name in [
            "bases",
            "joint",
            "dataset",
            "model",
            "predictions",
            "report",
        ] {
            files.insert(
                format!("fold_{fold:02}/{name}.json"),
                sha(&dst.join(format!("{name}.json")))?,
            );
        }
        reports.push(result.report);
    }
    ensure!(
        predictions.len() as u64 == parent["test_rows"].as_u64().context("HISTORY_TEST_COUNT")?,
        "HISTORY_TOTAL_TEST_CHANGED"
    );
    predictions.sort_by_key(|r| r.prediction.window_start_ms);
    let refs = predictions
        .iter()
        .map(|p| &p.prediction)
        .collect::<Vec<_>>();
    let mut by_day: BTreeMap<String, Vec<&Prediction>> = BTreeMap::new();
    for p in &refs {
        by_day
            .entry(
                chrono::DateTime::from_timestamp_millis(p.window_start_ms)
                    .context("HISTORY_TIMESTAMP")?
                    .format("%Y-%m-%d")
                    .to_string(),
            )
            .or_default()
            .push(p);
    }
    let daily = by_day
        .iter()
        .map(|(d, p)| Ok((d.clone(), summarize(p)?)))
        .collect::<Result<BTreeMap<_, _>>>()?;
    // Adapt to the existing paired UTC-day bootstrap, not a second statistical implementation.
    let scored = predictions
        .iter()
        .map(|p| {
            let r = &p.prediction;
            Scored {
                event_id: r.window_start_ms.to_string(),
                fold: p.fold,
                window_start_ms: r.window_start_ms,
                target_ms: r.target_ms,
                actual_up: r.actual_up,
                base: r.base,
                variants: BTreeMap::new(),
                depth: None,
                depth_rejection: Some("NO_DEPTH_INPUT".into()),
            }
        })
        .collect::<Vec<_>>();
    let enhanced = refs
        .iter()
        .map(|r| (r.window_start_ms, r.enhanced))
        .collect::<BTreeMap<_, _>>();
    let interval = bootstrap(&scored, |r| enhanced[&r.window_start_ms]);
    let mut weights = refs.iter().map(|r| r.weight).collect::<Vec<_>>();
    weights.sort_by(f64::total_cmp);
    for s in sources.iter() {
        ensure!(
            sha(Path::new(
                s["path"].as_str().context("HISTORY_SOURCE_PATH")?
            ))? == s["sha256"].as_str().context("HISTORY_SOURCE_HASH")?,
            "HISTORY_SOURCE_CHANGED"
        );
    }
    save(output, "sources", sources)?;
    save(output, "predictions", &predictions)?;
    save(output, "daily", &daily)?;
    for name in ["protocol", "sources", "predictions", "daily"] {
        files.insert(
            format!("{name}.json"),
            sha(&output.join(format!("{name}.json")))?,
        );
    }
    save(
        output,
        "report",
        &json!({"schema_version":PROTOCOL,"status":"RETROSPECTIVE_TRAINING_COMPLETE","source_windows":truth.len(),
        "test_windows":refs.len(),"test_utc_days":daily.len(),"folds":reports,"aggregate":summarize(&refs)?,"paired_day_log_loss":interval,
        "unique_windows_by_original_stage":stage_ids.iter().map(|(k,v)|(k,v.len())).collect::<BTreeMap<_,_>>(),
        "weights":{"min":weights[0],"median":weights[weights.len()/2],"max":weights[weights.len()-1],"mean":weights.iter().sum::<f64>()/weights.len() as f64,"zero":weights.iter().filter(|&&w|w==0.).count(),"one":weights.iter().filter(|&&w|w==1.).count()},
        "files_sha256":files,"future_oos":false,"release_ready":false,"actionable":false,"promotion":false,
        "limitations":["Previously explored historical dates; not virgin or prospective OOS","Frozen base differs by fold; this evaluates a causal rolling procedure, not one current live artifact","Initial source days train base models, so 92 source days are not 92 test days","RAW inherited full-601-second freshness filtering and consequent post-decision population selection risk","Public event times do not prove local online receipt availability","No aggregate depth, local continuous depth, same-wall lifecycle, fees or payouts in this experiment","UTC-day bootstrap does not establish regime stability; no test-based tuning or automatic model promotion"]}),
    )?;
    Ok(())
}
