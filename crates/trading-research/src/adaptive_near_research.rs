//! Immutable retrospective comparison; original base rows stay in the cohort.
use crate::{
    adaptive_near_depth::{self, AdaptivePhase},
    observable_depth_dataset::MatchingBase,
    observable_depth_training::{
        fit_adaptive, fit_continuous, summarize, DatasetRow, ObservableModel, Prediction,
    },
    raw_joint_model::sha,
    wall_candidate_replay::{archive_order_key, DepthCandidateReplay, ReplayedRangeResult},
};
use anyhow::{ensure, Context, Result};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::Path,
};
use trading_core::market_ingress::MarketFeedKind;
use trading_infra::{market_tape::visit_archived_market_frames, storage::atomic_json};

pub const PROTOCOL: &str = "joint_adaptive_near_research.v1";
pub const CONTINUOUS_PROTOCOL: &str = "joint_continuous_depth_research.v1";

pub fn prepare_rows(
    rows: &[DatasetRow],
    phases: &[ReplayedRangeResult],
) -> Result<Vec<DatasetRow>> {
    prepare_mode(rows, phases, false)
}

pub fn prepare_continuous_rows(
    rows: &[DatasetRow],
    phases: &[ReplayedRangeResult],
) -> Result<Vec<DatasetRow>> {
    prepare_mode(rows, phases, true)
}

fn prepare_mode(
    rows: &[DatasetRow],
    phases: &[ReplayedRangeResult],
    continuous: bool,
) -> Result<Vec<DatasetRow>> {
    let mut by_cut = BTreeMap::new();
    for p in phases {
        ensure!(
            by_cut.insert(p.cutoff_ms, p).is_none(),
            "ADAPTIVE_DUPLICATE_PHASE"
        );
    }
    let mut seen = BTreeSet::new();
    let mut out = vec![];
    for r in rows {
        ensure!(seen.insert(r.window_start_ms), "ADAPTIVE_DUPLICATE_WINDOW");
        let result = (|| -> Result<Vec<f64>> {
            let p = [0, 120000, 180000]
                .into_iter()
                .map(|offset| -> Result<_> {
                    let p = by_cut
                        .get(&(r.window_start_ms + offset))
                        .context("ADAPTIVE_PHASE_NOT_RECONSTRUCTED")?;
                    let e = p.evidence.as_ref().with_context(|| {
                        p.rejection
                            .clone()
                            .unwrap_or("ADAPTIVE_PHASE_REJECTED".into())
                    })?;
                    AdaptivePhase::from_replay(e, "closed-tape:BTCUSDT:depth")
                })
                .collect::<Result<Vec<_>>>()?;
            let projector = if continuous {
                adaptive_near_depth::project_continuous
            } else {
                adaptive_near_depth::project
            };
            projector(r.window_start_ms, [&p[0], &p[1], &p[2]])
        })();
        let mut row = r.clone();
        match result {
            Ok(x) => {
                row.depth = Some(x);
                row.depth_rejection = None;
            }
            Err(e) => {
                row.depth = None;
                row.depth_rejection = Some(e.to_string());
            }
        }
        out.push(row);
    }
    Ok(out)
}

fn read(dir: &Path, name: &str) -> Result<Value> {
    Ok(serde_json::from_slice(&fs::read(dir.join(name))?)?)
}

pub fn run(source: &Path, output: &Path) -> Result<()> {
    run_mode(source, output, false)
}

pub fn run_continuous(source: &Path, output: &Path) -> Result<()> {
    run_mode(source, output, true)
}

fn run_mode(source: &Path, output: &Path, continuous: bool) -> Result<()> {
    let protocol_name = if continuous {
        CONTINUOUS_PROTOCOL
    } else {
        PROTOCOL
    };
    ensure!(!output.exists(), "IMMUTABLE_OUTPUT_EXISTS");
    let report = read(source, "report.json")?;
    for (name, hash) in report["hashes"].as_object().context("SOURCE_HASHES")? {
        ensure!(
            name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'),
            "SOURCE_HASH_NAME"
        );
        ensure!(
            sha(&source.join(format!("{name}.json")))? == hash.as_str().context("SOURCE_HASH")?,
            "SOURCE_HASH_MISMATCH:{name}"
        );
    }
    for name in ["model", "evaluation", "predictions"] {
        ensure!(
            sha(&source.join(format!("{name}.json")))?
                == report["training"][format!("{name}_sha256")]
                    .as_str()
                    .context("SOURCE_MODEL_HASH")?,
            "SOURCE_MODEL_CHANGED"
        );
    }
    let source_report_hash = sha(&source.join("report.json"))?;
    let base = MatchingBase::load(source)?;
    let old_protocol = read(source, "protocol.json")?;
    let gate = old_protocol["gate_start_ms"]
        .as_i64()
        .context("GATE_CLOCK")?;
    let test = old_protocol["test_start_ms"]
        .as_i64()
        .context("TEST_CLOCK")?;
    ensure!(
        report["base_identity"] == base.identity && old_protocol["base_identity"] == base.identity,
        "SOURCE_BASE_IDENTITY"
    );
    let old_rows: Vec<DatasetRow> = serde_json::from_value(read(source, "dataset.json")?)?;
    ensure!(
        !old_rows.is_empty()
            && old_rows
                .iter()
                .all(|r| r.window_start_ms > base.inference().cutoff_ms),
        "FUTURE_BASE"
    );
    let old_model: ObservableModel = serde_json::from_value(read(source, "model.json")?)?;
    let old_predictions: Vec<Prediction> =
        serde_json::from_value(read(source, "predictions.json")?)?;
    let ledger = read(source, "phase_ledger.json")?;
    let mut ledger_by_window = BTreeMap::new();
    for p in ledger.as_array().context("SOURCE_LEDGER")? {
        ensure!(
            ledger_by_window
                .insert(p["window_start_ms"].as_i64().context("LEDGER_CLOCK")?, p)
                .is_none(),
            "SOURCE_LEDGER_DUPLICATE"
        );
    }
    ensure!(
        ledger_by_window.len() == old_rows.len(),
        "SOURCE_LEDGER_ROW_COUNT"
    );
    for r in &old_rows {
        let p = ledger_by_window
            .get(&r.window_start_ms)
            .context("SOURCE_LEDGER_WINDOW_MISSING")?;
        let joint: crate::v3_joint_dataset::JointRow = serde_json::from_value(p["joint"].clone())?;
        let x = trading_core::raw_joint_probability::fusion_features(
            joint.input.p2,
            joint.input.p3,
            &joint.input.path,
            true,
        )?;
        ensure!(
            (base.inference().joint.predict(&x)? - r.base).abs() < 1e-12
                && joint.outcome == r.outcome
                && joint.input.target_ms == r.target_ms,
            "SOURCE_BASE_ROW_MISMATCH"
        );
    }
    let row_map = old_rows
        .iter()
        .map(|r| (r.window_start_ms, r))
        .collect::<BTreeMap<_, _>>();
    ensure!(row_map.len() == old_rows.len(), "SOURCE_DUPLICATE_WINDOW");
    let mut old_prediction_map = BTreeMap::new();
    for p in &old_predictions {
        let r = row_map
            .get(&p.window_start_ms)
            .context("OLD_PREDICTION_WINDOW")?;
        let (prob, weight) = old_model.predict(
            &base.identity,
            r.window_start_ms,
            r.base,
            &r.context,
            r.depth.as_deref(),
        )?;
        ensure!(
            (prob - p.enhanced).abs() < 1e-12
                && (weight - p.weight).abs() < 1e-12
                && p.base.to_bits() == r.base.to_bits()
                && p.actual_up == (r.outcome == 0)
                && p.target_ms == r.target_ms
                && old_prediction_map.insert(p.window_start_ms, p).is_none(),
            "OLD_PREDICTION_MISMATCH"
        );
    }
    let sources = read(source, "sources.json")?;
    let mut depth_sources = sources
        .as_array()
        .context("SOURCE_LIST")?
        .iter()
        .filter(|s| s["manifest"]["feed"] == "depth")
        .map(|s| -> Result<_> {
            let path = Path::new(s["path"].as_str().context("SOURCE_PATH")?);
            Ok((archive_order_key(path)?, s, path))
        })
        .collect::<Result<Vec<_>>>()?;
    depth_sources.sort_by(|a, b| a.0.cmp(&b.0));
    ensure!(!depth_sources.is_empty(), "SOURCE_DEPTH_EMPTY");
    fs::create_dir_all(output.parent().context("OUTPUT_PARENT")?)?;
    fs::create_dir(output)?;
    let mut protocol = json!({"schema_version":protocol_name,"created_at":chrono::Utc::now(),"state":"RUNNING",
        "source":source,"source_report_sha256":source_report_hash,"binary_sha256":sha(&std::env::current_exe()?)?,
        "base_identity":base.identity,"gate_start_ms":gate,"test_start_ms":test,
        "feature_protocol":if continuous {adaptive_near_depth::CONTINUOUS_FEATURE_PROTOCOL} else {adaptive_near_depth::FEATURE_PROTOCOL},
        "depth_names":if continuous {adaptive_near_depth::continuous_feature_names()} else {adaptive_near_depth::feature_names()},
        "gate_depth_indices":adaptive_near_depth::gate_depth_indices(),
        "training":{"expert_depth":2,"rounds":40,"expert_min_leaf":30,"gate_depth":1,"gate_min_leaf":20,"lambda":0.01,"minimum_stages":[80,40,40]},
        "future_oos":false,"promotion":false,"selection":"one predeclared candidate; historically explored cohort"});
    if continuous {
        protocol["radius_rule"] = json!(
            "minimum of all six certified bid/ask extents across T0/M2/M3; require positive common radius; re-accumulate exact prices; no ladder, floor or bps ceiling"
        );
        protocol["exact_price_schema"] = json!(trading_core::continuous_depth::SCHEMA);
        protocol["max_levels_per_side_resource_guard"] =
            json!(trading_core::continuous_depth::MAX_LEVELS_PER_SIDE);
    } else {
        protocol["radii_bps"] = json!(trading_core::adaptive_depth::RADII_BPS);
    }
    atomic_json::write_pretty_durable_new(&output.join("protocol.json"), &protocol)?;
    let mut cuts = old_rows
        .iter()
        .flat_map(|r| {
            [
                r.window_start_ms,
                r.window_start_ms + 120000,
                r.window_start_ms + 180000,
            ]
        })
        .collect::<Vec<_>>();
    cuts.sort_unstable();
    let mut replay = DepthCandidateReplay::for_range_cuts(cuts)?;
    let mut provenance = vec![];
    for (i, (key, s, path)) in depth_sources.iter().enumerate() {
        let manifest_path = Path::new(s["manifest_path"].as_str().context("MANIFEST_PATH")?);
        if !path.is_file() || !manifest_path.is_file() {
            provenance.push(json!({"source":s,"status":"MISSING_RETAINED_PARTITION"}));
            replay.note_missing_partition();
            continue;
        }
        let hash = s["manifest_sha256"].as_str().context("MANIFEST_HASH")?;
        ensure!(sha(manifest_path)? == hash, "MANIFEST_CHANGED");
        let count = visit_archived_market_frames(path, MarketFeedKind::Depth, "BTCUSDT", |f| {
            replay.accept(f)
        })?;
        replay.close_archive(key.0)?;
        ensure!(
            sha(manifest_path)? == hash && Some(count) == s["verified_records"].as_u64(),
            "ARCHIVE_SOURCE_CHANGED"
        );
        provenance.push(json!({"source":s,"status":"CHECKSUM_VERIFIED","records":count}));
        tracing::info!(
            module = "adaptive-near-research",
            event_code = "research.adaptive.depth_replayed",
            partitions = i + 1,
            total = depth_sources.len(),
            "Adaptive depth replay"
        );
    }
    let rows = prepare_mode(&old_rows, &replay.range_phases, continuous)?;
    base.save_exact(source, output)?;
    atomic_json::write_pretty_durable_new(&output.join("dataset.json"), &rows)?;
    atomic_json::write_pretty_durable_new(&output.join("phase_ledger.json"), &replay.range_phases)?;
    atomic_json::write_pretty_durable_new(&output.join("sources.json"), &provenance)?;
    let mut rejections = BTreeMap::<String, usize>::new();
    let mut radii = BTreeMap::<String, usize>::new();
    for r in &rows {
        if let Some(x) = &r.depth {
            *radii.entry(x[0].to_string()).or_default() += 1;
        }
        if let Some(reason) = &r.depth_rejection {
            *rejections.entry(reason.clone()).or_default() += 1;
        }
    }
    let fit = if continuous {
        fit_continuous
    } else {
        fit_adaptive
    };
    let training = match fit(&rows, gate, test, base.identity.clone()) {
        Ok(mut e) => {
            ensure!(
                e.predictions.len() == old_predictions.len(),
                "COMPARISON_POPULATION_CHANGED"
            );
            let pairs=e.predictions.iter().map(|p|->Result<_> {
                let old=old_prediction_map.get(&p.window_start_ms).context("COMPARISON_WINDOW_MISSING")?;
                ensure!(p.base.to_bits()==old.base.to_bits() && p.actual_up==old.actual_up && p.target_ms==old.target_ms,"COMPARISON_ROW_MISMATCH");
                Ok(json!({"window_start_ms":p.window_start_ms,"target_ms":p.target_ms,"actual_up":p.actual_up,
                    "base":p.base,"old_observable":old.enhanced,"adaptive":p.enhanced,"weight":p.weight,"eligible":p.eligible}))
            }).collect::<Result<Vec<_>>>()?;
            e.report["old_observable_same_windows"] =
                summarize(&old_predictions.iter().collect::<Vec<_>>())?;
            e.report["radii_windows_all_stages"] = json!(radii);
            e.report["limitations"] = json!([
                "Historical cohort previously explored; NOT fresh OOS",
                "Receipt/metadata replay cannot prove historical consumer publication timing",
                "No same-wall lifecycle attribution",
                if continuous {
                    "Continuous common radius; only actually certified exact-price depth is used"
                } else {
                    "Discrete adaptive radius; only certified common bands are used"
                },
                "No live promotion or profitability claim"
            ]);
            atomic_json::write_pretty_durable_new(&output.join("model.json"), &e.model)?;
            atomic_json::write_pretty_durable_new(
                &output.join("predictions.json"),
                &e.predictions,
            )?;
            atomic_json::write_pretty_durable_new(&output.join("comparison.json"), &pairs)?;
            atomic_json::write_pretty_durable_new(&output.join("evaluation.json"), &e.report)?;
            json!({"status":"EXPLORATORY_MODEL_FROZEN","model_sha256":sha(&output.join("model.json"))?,
                "predictions_sha256":sha(&output.join("predictions.json"))?,"comparison_sha256":sha(&output.join("comparison.json"))?,"evaluation_sha256":sha(&output.join("evaluation.json"))?})
        }
        Err(e) if e.to_string().starts_with("OBSERVABLE_INSUFFICIENT_STAGES") => {
            json!({"status":"INSUFFICIENT_DATA","reason":e.to_string()})
        }
        Err(e) => return Err(e),
    };
    ensure!(
        sha(&source.join("report.json"))? == source_report_hash
            && MatchingBase::load(source)?.identity == base.identity,
        "SOURCE_CHANGED_DURING_RUN"
    );
    atomic_json::write_pretty_durable_new(
        &output.join("report.json"),
        &json!({
            "schema_version":protocol_name,"status":"COMPLETE_RECONSTRUCTION_ONLY","actionable":false,"release_ready":false,"future_oos":false,
            "base_identity":base.identity,"base_windows":rows.len(),"eligible_windows":rows.iter().filter(|r|r.depth.is_some()).count(),
            "depth_rejections":rejections,"radius_counts":radii,"source_partitions":provenance.len(),
            "missing_partitions":provenance.iter().filter(|s|s["status"]=="MISSING_RETAINED_PARTITION").count(),
            "training":training,"depth_replay_counters":replay.counters,
            "hashes":{"dataset":sha(&output.join("dataset.json"))?,"sources":sha(&output.join("sources.json"))?,"phase_ledger":sha(&output.join("phase_ledger.json"))?,"protocol":sha(&output.join("protocol.json"))?,"bases":sha(&output.join("bases.json"))?,"joint":sha(&output.join("joint.json"))?}
        }),
    )?;
    Ok(())
}
