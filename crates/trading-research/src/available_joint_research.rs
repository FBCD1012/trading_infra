//! Read-only source admission + immutable actual training. No live dependencies.
use crate::{
    adaptive_near_research::prepare_continuous_rows,
    available_joint::{fit_available, PROTOCOL},
    available_joint_data::{merge_sources, reconstruct_public, AvailableRow, EvidenceTier},
    dynamic_joint_live::features::correction_inputs,
    historical_dynamic_enhancement::EvidenceRow,
    historical_walkforward::RawWindow,
    observable_depth_dataset::MatchingBase,
    observable_depth_training::{context_names, summarize, DatasetRow, Prediction},
    raw_joint_model::sha,
    wall_candidate_replay::ReplayedRangeResult,
};
use anyhow::{ensure, Context, Result};
use serde::de::DeserializeOwned;
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::{BufRead, BufReader},
    path::{Path, PathBuf},
};
use trading_infra::storage::atomic_json;

pub struct RunInputs<'a> {
    pub raw: &'a Path,
    pub base: &'a Path,
    pub local: &'a Path,
    pub aggregate_roots: Vec<PathBuf>,
    pub output: &'a Path,
}
pub(crate) fn read<T: DeserializeOwned>(path: &Path) -> Result<T> {
    Ok(serde_json::from_slice(
        &fs::read(path).with_context(|| path.display().to_string())?,
    )?)
}
pub(crate) fn lines<T: DeserializeOwned>(path: &Path) -> Result<Vec<T>> {
    BufReader::new(fs::File::open(path)?)
        .lines()
        .map(|line| Ok(serde_json::from_str(&line?)?))
        .collect()
}
pub(crate) fn save<T: serde::Serialize>(dir: &Path, name: &str, value: &T) -> Result<()> {
    atomic_json::write_pretty_durable_new(&dir.join(format!("{name}.json")), value)
}
pub(crate) fn checked_file(path: &Path, expected: &str, sources: &mut Vec<Value>) -> Result<()> {
    let hash = sha(path)?;
    ensure!(hash == expected, "AVAILABLE_SOURCE_HASH:{}", path.display());
    sources.push(json!({"path":path,"sha256":hash}));
    Ok(())
}
fn checked_report(dir: &Path, sources: &mut Vec<Value>) -> Result<Value> {
    let r: Value = read(&dir.join("report.json"))?;
    for (n, h) in r["hashes"].as_object().context("AVAILABLE_REPORT_HASHES")? {
        ensure!(
            !n.is_empty() && n.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'),
            "AVAILABLE_SOURCE_NAME"
        );
        checked_file(
            &dir.join(format!("{n}.json")),
            h.as_str().context("AVAILABLE_HASH")?,
            sources,
        )?;
    }
    let p = dir.join("report.json");
    let h = sha(&p)?;
    checked_file(&p, &h, sources)?;
    Ok(r)
}

pub fn run(a: &RunInputs<'_>) -> Result<()> {
    ensure!(!a.output.exists(), "IMMUTABLE_OUTPUT_EXISTS");
    let mut sources = vec![];
    let base = MatchingBase::load(a.base)?;
    let local_base = MatchingBase::load(a.local)?;
    ensure!(
        base.identity == local_base.identity,
        "AVAILABLE_LOCAL_BASE_MISMATCH"
    );
    let local_report = checked_report(a.local, &mut sources)?;
    ensure!(
        local_report["schema_version"] == "joint_continuous_depth_research.v1",
        "AVAILABLE_LOCAL_PROTOCOL"
    );
    let local_protocol: Value = read(&a.local.join("protocol.json"))?;
    let gate = local_protocol["gate_start_ms"]
        .as_i64()
        .context("AVAILABLE_GATE_TIME")?;
    let test = local_protocol["test_start_ms"]
        .as_i64()
        .context("AVAILABLE_TEST_TIME")?;
    let local: Vec<DatasetRow> = read(&a.local.join("dataset.json"))?;
    let phases: Vec<ReplayedRangeResult> = read(&a.local.join("phase_ledger.json"))?;
    let reproduced = prepare_continuous_rows(&local, &phases)?;
    for (r, repro) in local.iter().zip(&reproduced) {
        ensure!(
            r.depth_rejection == repro.depth_rejection
                && r.depth.is_some() == repro.depth.is_some(),
            "AVAILABLE_LOCAL_DEPTH_STATUS"
        );
        if let (Some(x), Some(y)) = (&r.depth, &repro.depth) {
            ensure!(
                x.len() == y.len() && x.iter().zip(y).all(|(a, b)| (a - b).abs() < 1e-12),
                "AVAILABLE_LOCAL_DEPTH_REPRODUCTION"
            );
        }
        ensure!(
            r.window_start_ms > base.inference().cutoff_ms
                && r.context.len() == context_names().len(),
            "AVAILABLE_LOCAL_CUTOFF_OR_CONTEXT"
        );
        let x = trading_core::raw_joint_probability::fusion_features(
            r.context[1],
            r.context[2],
            &r.context[3..12],
            true,
        )?;
        ensure!(
            (base.inference().joint.predict(&x)? - r.base).abs() < 1e-12,
            "AVAILABLE_LOCAL_BASE_REPRODUCTION"
        );
    }

    let manifest_path = a.raw.join("manifest.json");
    let manifest: Value = read(&manifest_path)?;
    let manifest_hash = sha(&manifest_path)?;
    checked_file(&manifest_path, &manifest_hash, &mut sources)?;
    ensure!(
        manifest["schema_version"] == "three_month_retraining_source.v1",
        "AVAILABLE_RAW_PROTOCOL"
    );
    let base_report: Value = read(&a.base.join("report.json"))?;
    let expected_path = a.base.join("correction_inputs.jsonl");
    checked_file(
        &expected_path,
        base_report["hashes"]["correction_inputs"]
            .as_str()
            .context("AVAILABLE_SAVED_BASE_HASH")?,
        &mut sources,
    )?;
    let mut expected = BTreeMap::new();
    for r in lines::<EvidenceRow>(&expected_path)? {
        ensure!(
            expected.insert(r.window_start_ms, r).is_none(),
            "AVAILABLE_DUPLICATE_REFERENCE"
        );
    }
    let (mut public, mut public_total, mut excluded_cutoff, mut reproduced_saved) =
        (vec![], 0usize, 0usize, 0usize);
    let mut raw_ids = BTreeSet::new();
    for batch in manifest["batches"]
        .as_array()
        .context("AVAILABLE_RAW_BATCHES")?
    {
        let name = batch["directory"]
            .as_str()
            .context("AVAILABLE_BATCH_NAME")?;
        ensure!(
            !name.is_empty()
                && name
                    .chars()
                    .all(|c| c.is_ascii_digit() || c == '-' || c == '_'),
            "AVAILABLE_BATCH_PATH"
        );
        let dir = a.raw.join(name);
        for (file, key) in [
            ("windows.jsonl", "dataset_sha256"),
            ("trade_inputs.jsonl", "trade_inputs_sha256"),
        ] {
            checked_file(
                &dir.join(file),
                batch[key].as_str().context("AVAILABLE_RAW_HASH")?,
                &mut sources,
            )?;
        }
        let raw = lines::<RawWindow>(&dir.join("windows.jsonl"))?;
        let flow_rows = lines::<Value>(&dir.join("trade_inputs.jsonl"))?;
        ensure!(
            raw.len() == batch["rows"].as_u64().context("AVAILABLE_BATCH_COUNT")? as usize
                && flow_rows.len() == raw.len(),
            "AVAILABLE_BATCH_COUNT"
        );
        let mut flows = BTreeMap::new();
        for f in flow_rows {
            let t = f["window_start_ms"]
                .as_i64()
                .context("AVAILABLE_FLOW_CLOCK")?;
            ensure!(flows.insert(t, f).is_none(), "AVAILABLE_FLOW_DUPLICATE");
        }
        for r in raw {
            public_total += 1;
            ensure!(raw_ids.insert(r.window_start_ms), "AVAILABLE_RAW_DUPLICATE");
            if r.window_start_ms <= base.inference().cutoff_ms {
                excluded_cutoff += 1;
                continue;
            }
            let flow = flows
                .get(&r.window_start_ms)
                .context("AVAILABLE_FLOW_MISSING")?;
            ensure!(
                flow["event_id"] == r.event_id
                    && flow["source_tier"] == "public_archive_event_time_reconstruction"
                    && flow["online_availability_verified"] == false,
                "AVAILABLE_FLOW_IDENTITY"
            );
            let t120: Vec<f64> = serde_json::from_value(flow["phase120"].clone())?;
            let t180: Vec<f64> = serde_json::from_value(flow["phase180"].clone())?;
            let row = reconstruct_public(&r, &t120, &t180, &base)?;
            if let Some(old) = expected.get(&r.window_start_ms) {
                let x = &row.row.context;
                let reconstructed =
                    correction_inputs(row.row.base, &x[3..12], &x[12..18], &t120, &t180)?;
                ensure!(
                    old.event_id == r.event_id
                        && old.target_settlement_ms == r.target_settlement_ms
                        && old.actual_up == r.actual_up
                        && old.joint_selected_through_ms == base.inference().cutoff_ms
                        && old.inputs.len() == reconstructed.len()
                        && old
                            .inputs
                            .iter()
                            .zip(&reconstructed)
                            .all(|(a, b)| (a - b).abs() < 1e-12),
                    "AVAILABLE_SAVED_BASE_REPRODUCTION"
                );
                reproduced_saved += 1;
            }
            public.push(row);
        }
    }
    ensure!(
        reproduced_saved == expected.len(),
        "AVAILABLE_REFERENCE_ROWS_MISSING"
    );
    let public_admitted = public.len();
    let local_count = local.len();
    let (merged, overlap) = merge_sources(
        public,
        local
            .into_iter()
            .map(|row| AvailableRow {
                source: EvidenceTier::LocalReceiptReplay,
                row,
            })
            .collect(),
    )?;
    // Archive references have no path into DatasetRow, context or gate inputs.
    let mut archive_only = vec![];
    for root in &a.aggregate_roots {
        let mut paths = fs::read_dir(root)?
            .map(|e| Ok(e?.path()))
            .collect::<Result<Vec<_>>>()?;
        paths.sort();
        for path in paths
            .into_iter()
            .filter(|p| p.extension().is_some_and(|x| x == "zip"))
        {
            let checksum = PathBuf::from(format!("{}.CHECKSUM", path.display()));
            let expected = fs::read_to_string(&checksum)?
                .split_whitespace()
                .next()
                .context("AVAILABLE_ARCHIVE_CHECKSUM")?
                .to_owned();
            checked_file(&path, &expected, &mut sources)?;
            let checksum_hash = sha(&checksum)?;
            checked_file(&checksum, &checksum_hash, &mut sources)?;
            archive_only.push(json!({"path":path,"sha256":expected,"role":"ARCHIVE_ONLY","feature_admission":false}));
        }
    }
    fs::create_dir_all(a.output.parent().context("AVAILABLE_OUTPUT_PARENT")?)?;
    fs::create_dir(a.output)?;
    base.save_exact(a.base, a.output)?;
    save(
        a.output,
        "protocol",
        &json!({"schema_version":PROTOCOL,"base_identity":base.identity,"base_sources":base.sources,
        "binary_sha256":sha(&std::env::current_exe()?)?,"compiled_source_sha256":{
            "data":format!("{:x}",<sha2::Sha256 as sha2::Digest>::digest(include_str!("available_joint_data.rs"))),
            "training":format!("{:x}",<sha2::Sha256 as sha2::Digest>::digest(include_str!("observable_depth_training.rs"))),
            "routing":format!("{:x}",<sha2::Sha256 as sha2::Digest>::digest(include_str!("available_joint.rs"))),
            "runner":format!("{:x}",<sha2::Sha256 as sha2::Digest>::digest(include_str!("available_joint_research.rs")))},
        "gate_start_ms":gate,"test_start_ms":test,"context_names":context_names(),"continuous_names":crate::adaptive_near_depth::continuous_feature_names(),
        "aggregate_depth":"archive_only_not_model_input","source_precedence":"local_receipt_replay_over_public_event_time_without_label_selection",
        "parameters":{"expert_depth":2,"rounds":40,"expert_min_leaf":30,"gate_depth":1,"gate_min_leaf":20,"lambda":0.01,"minimum_counts":[80,40,40]},
        "target":"T0+600s relative to T0; feature cut T0+180s","future_oos":false,"promotion":false}),
    )?;
    save(a.output, "dataset", &merged)?;
    save(a.output, "overlaps", &overlap)?;
    save(a.output, "aggregate_archive_only", &archive_only)?;
    save(a.output, "sources", &sources)?;
    let rows = merged.iter().map(|r| r.row.clone()).collect::<Vec<_>>();
    let trained = fit_available(&rows, gate, test, base.identity.clone());
    let mut trained = match trained {
        Ok(v) => v,
        Err(e) => {
            save(
                a.output,
                "failure",
                &json!({"reason":format!("{e:#}"),"promoted":false}),
            )?;
            return Err(e);
        }
    };
    let by_start = merged
        .iter()
        .map(|r| (r.row.window_start_ms, r.source))
        .collect::<BTreeMap<_, _>>();
    let mut strata = BTreeMap::<String, Vec<Prediction>>::new();
    let mut routes = BTreeMap::<String, usize>::new();
    for p in &mut trained.predictions {
        let start = p["window_start_ms"]
            .as_i64()
            .context("AVAILABLE_PREDICTION_CLOCK")?;
        let source = by_start[&start];
        p["source"] = json!(source);
        *routes
            .entry(p["route"].as_str().unwrap().into())
            .or_default() += 1;
        let prediction = Prediction {
            window_start_ms: start,
            target_ms: p["target_ms"].as_i64().unwrap(),
            actual_up: p["actual_up"].as_bool().unwrap(),
            eligible: p["route"] != "original",
            base: p["base"].as_f64().unwrap(),
            enhanced: p["enhanced"].as_f64().unwrap(),
            weight: p["weight"].as_f64().unwrap(),
        };
        let day = chrono::DateTime::from_timestamp_millis(start)
            .unwrap()
            .format("%Y-%m-%d")
            .to_string();
        strata
            .entry(format!("date:{day}"))
            .or_default()
            .push(prediction.clone());
        strata
            .entry(format!("source:{source:?}"))
            .or_default()
            .push(prediction);
    }
    trained.report["holdout_strata"] = serde_json::to_value(
        strata
            .iter()
            .map(|(k, v)| Ok((k.clone(), summarize(&v.iter().collect::<Vec<_>>())?)))
            .collect::<Result<BTreeMap<_, _>>>()?,
    )?;
    trained.report["holdout_routes"] = json!(routes);
    trained.report["inventory"] = json!({"public_rows_scanned":public_total,"excluded_before_frozen_base_cutoff":excluded_cutoff,"public_rows_admitted":public_admitted,
        "saved_base_reproduced":reproduced_saved,"local_rows":local_count,"deduplicated_overlaps":overlap.len(),"overlap_label_disagreements":overlap.iter().filter(|v|v["labels_agree"]==false).count(),
        "unified_rows":rows.len(),"continuous_eligible":rows.iter().filter(|r|r.depth.is_some()).count(),"aggregate_files_archive_only":archive_only.len()});
    trained.report["base_identity"] = json!(base.identity);
    trained.report["limitations"] = json!([
        "Public event-time data does not prove live receipt availability; tiers are recorded separately",
        "Public RAW cohort inherited full-trajectory freshness filtering; this can induce post-decision selection bias",
        "Historical dates previously explored; chronological heldout scores are not pristine Future OOS",
        "No aggregate depth features; no fabricated prices or same-wall lifecycle attribution",
        "Two heldout dates do not establish stable out-of-market generalization or profitability"
    ]);
    for s in &sources {
        ensure!(
            sha(Path::new(
                s["path"].as_str().context("AVAILABLE_SOURCE_PATH")?
            ))? == s["sha256"].as_str().context("AVAILABLE_SOURCE_SHA")?,
            "AVAILABLE_SOURCE_CHANGED"
        );
    }
    ensure!(
        MatchingBase::load(a.base)?.identity == base.identity,
        "AVAILABLE_BASE_CHANGED"
    );
    save(a.output, "model", &trained.model)?;
    save(a.output, "predictions", &trained.predictions)?;
    let mut hashes = BTreeMap::new();
    for name in [
        "protocol",
        "bases",
        "joint",
        "dataset",
        "sources",
        "overlaps",
        "aggregate_archive_only",
        "model",
        "predictions",
    ] {
        hashes.insert(name, sha(&a.output.join(format!("{name}.json")))?);
    }
    trained.report["hashes"] = json!(hashes);
    trained.report["status"] = json!("RETROSPECTIVE_TRAINING_COMPLETE");
    save(a.output, "report", &trained.report)?;
    Ok(())
}
