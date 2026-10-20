//! Read-only closed-Tape reconstruction. Matching base identity is mandatory.
use crate::{
    fixed_joint_model::FrozenPath,
    joint_microstructure_rebuild::candidate_v3::base_features,
    observable_depth::{feature_names, project, ObservablePhase},
    observable_depth_training::{context_names, fit, DatasetRow},
    raw_joint_model::sha,
    ten_minute_m2::{validate_m2_model, FrozenM2ProbabilityModel, M2Candidate, M2Phase},
    v3_joint_dataset::{JointInference, TradeReplay},
    wall_candidate_replay::{archive_order_key, DepthCandidateReplay},
};
use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs,
    io::Write,
    path::{Path, PathBuf},
};
use trading_core::{
    market_ingress::MarketFeedKind,
    raw_joint_probability::{fusion_feature_names, LogisticModel},
};
use trading_infra::{market_tape::visit_archived_market_frames, storage::atomic_json};

pub const DATASET_PROTOCOL: &str = "joint_observable_depth_receipt_dataset.v1";
#[derive(Serialize, Deserialize)]
struct Bases {
    m2: FrozenM2ProbabilityModel,
    m3: FrozenM2ProbabilityModel,
    path: FrozenPath,
}
#[derive(Serialize, Deserialize)]
struct Joint {
    model: LogisticModel,
    selected_through_ms: i64,
    actionable: bool,
}
pub struct MatchingBase {
    bases: Bases,
    joint: Joint,
    pub identity: String,
    pub sources: Value,
}
impl MatchingBase {
    pub fn load(dir: &Path) -> Result<Self> {
        let report: Value = serde_json::from_slice(&fs::read(dir.join("report.json"))?)?;
        let bases_sha = sha(&dir.join("bases.json"))?;
        let joint_sha = sha(&dir.join("joint.json"))?;
        ensure!(
            report["hashes"]["bases"] == bases_sha && report["hashes"]["joint"] == joint_sha,
            "OBSERVABLE_BASE_DEPENDENCY_HASH"
        );
        let bases: Bases = serde_json::from_slice(&fs::read(dir.join("bases.json"))?)?;
        let joint: Joint = serde_json::from_slice(&fs::read(dir.join("joint.json"))?)?;
        validate_m2_model(&bases.m2)?;
        validate_m2_model(&bases.m3)?;
        bases.path.validate()?;
        joint.model.validate()?;
        ensure!(
            bases.m2.candidate.phase() == M2Phase::M2
                && bases.m3.candidate == M2Candidate::M3DistanceShadow
                && bases.m2.protocol_hash == bases.m3.protocol_hash
                && bases.m2.trained_through_ms > 0
                && bases.m3.trained_through_ms > 0,
            "OBSERVABLE_DIRECTION_PAIR"
        );
        ensure!(
            !joint.actionable
                && !joint.model.actionable
                && joint.selected_through_ms > 0
                && joint.selected_through_ms >= bases.m2.trained_through_ms
                && joint.selected_through_ms >= bases.m3.trained_through_ms
                && joint.selected_through_ms >= bases.path.selected_through_ms
                && joint.model.feature_names == fusion_feature_names(true),
            "OBSERVABLE_MATCHING_BASE_CONTRACT"
        );
        ensure!(
            sha(&dir.join("bases.json"))? == bases_sha
                && sha(&dir.join("joint.json"))? == joint_sha,
            "OBSERVABLE_BASE_CHANGED"
        );
        let identity = format!(
            "{:x}",
            Sha256::digest(format!(
                "observable-matching-base.v1:{bases_sha}:{joint_sha}"
            ))
        );
        Ok(Self {
            bases,
            joint,
            identity,
            sources: json!({"directory":dir,"bases_sha256":bases_sha,"joint_sha256":joint_sha,"report_sha256":sha(&dir.join("report.json"))?}),
        })
    }
    pub fn inference(&self) -> JointInference<'_> {
        JointInference {
            m2: &self.bases.m2,
            m3: &self.bases.m3,
            path: &self.bases.path,
            joint: &self.joint.model,
            cutoff_ms: self.joint.selected_through_ms,
        }
    }
    pub fn save_exact(&self, source: &Path, output: &Path) -> Result<()> {
        for name in ["bases", "joint"] {
            let bytes = fs::read(source.join(format!("{name}.json")))?;
            let expected = self.sources[format!("{name}_sha256")]
                .as_str()
                .context("BASE_SOURCE_HASH")?;
            ensure!(
                format!("{:x}", Sha256::digest(&bytes)) == expected,
                "OBSERVABLE_BASE_CHANGED"
            );
            let mut file = fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(output.join(format!("{name}.json")))?;
            file.write_all(&bytes)?;
            file.sync_all()?;
        }
        Ok(())
    }
}
struct Source {
    key: (u64, String, u64),
    path: PathBuf,
    manifest_path: PathBuf,
    hash: String,
    manifest: Value,
}
fn sources(dir: &Path, feed: &str) -> Result<Vec<Source>> {
    let mut sources = vec![];
    for e in fs::read_dir(dir)? {
        let p = e?.path();
        let Some(stem) = p
            .file_name()
            .and_then(|x| x.to_str())
            .and_then(|x| x.strip_suffix(".manifest.json"))
            .filter(|x| x.starts_with("segment-"))
        else {
            continue;
        };
        let path = p.with_file_name(format!("{stem}.market-tape-v1.gz"));
        let key = archive_order_key(&path)?;
        let m: Value = serde_json::from_slice(&fs::read(&p)?)?;
        ensure!(
            m["schema_version"] == "market_tape_segment_manifest.v1"
                && m["feed"] == feed
                && m["symbol"] == "BTCUSDT"
                && m["last_sequence"].as_u64() == Some(key.0),
            "OBSERVABLE_MANIFEST_IDENTITY"
        );
        sources.push(Source {
            key,
            path,
            hash: sha(&p)?,
            manifest_path: p,
            manifest: m,
        });
    }
    ensure!(
        !sources.is_empty() && sources.len() <= 256,
        "OBSERVABLE_ARCHIVE_COUNT_BOUND"
    );
    sources.sort_by(|a, b| a.key.cmp(&b.key));
    Ok(sources)
}
fn evidence(s: &Source, records: u64) -> Value {
    json!({"path":s.path,"manifest_path":s.manifest_path,
    "manifest_sha256":s.hash,"manifest":s.manifest,"verified_records":records})
}
pub fn run(
    tape: &Path,
    base_dir: &Path,
    output: &Path,
    start: i64,
    end: i64,
    gate_start: i64,
    test_start: i64,
) -> Result<()> {
    ensure!(
        start > 0
            && start % 86400000 == 0
            && end % 86400000 == 0
            && gate_start % 86400000 == 0
            && test_start % 86400000 == 0
            && start < gate_start
            && gate_start < test_start
            && test_start < end
            && end - start <= 14 * 86400000,
        "OBSERVABLE_DATE_RANGE"
    );
    ensure!(!output.exists(), "IMMUTABLE_OUTPUT_EXISTS");
    let base = MatchingBase::load(base_dir)?;
    ensure!(base.inference().cutoff_ms < start, "OBSERVABLE_FUTURE_BASE");
    let trades = sources(&tape.join("agg_trade/BTCUSDT/closed"), "agg_trade")?;
    let depth = sources(&tape.join("depth/BTCUSDT/closed"), "depth")?;
    let binary = sha(&std::env::current_exe()?)?;
    fs::create_dir_all(output.parent().context("OUTPUT_PARENT")?)?;
    fs::create_dir(output)?;
    atomic_json::write_pretty_durable_new(
        &output.join("protocol.json"),
        &json!({"schema_version":DATASET_PROTOCOL,"state":"RUNNING",
        "start_ms":start,"end_ms_exclusive":end,"gate_start_ms":gate_start,"test_start_ms":test_start,
        "base_identity":base.identity,"base_sources":base.sources,"binary_sha256":binary,
        "created_at":chrono::Utc::now(),"context_names":context_names(),"depth_names":feature_names(),
        "training":{"expert_depth":2,"expert_rounds":40,"expert_min_leaf":30,"gate_depth":1,"gate_min_leaf":20,"gate_lambda":0.01,"minimum_stages":[80,40,40]},
        "feature_cut_seconds":180,"decision_receipt_deadline_seconds":182,
        "depth_cut_seconds":[0,120,180],"trade_receipt_grace_ms":2000,
        "future_oos":false,"model_promotion":false,"source_tier":"CLOSED_RAW_TAPE_RECEIPT_METADATA_RECONSTRUCTION"}),
    )?;
    let mut provenance = vec![];
    let mut replay = TradeReplay::default();
    for (i, s) in trades.iter().enumerate() {
        ensure!(sha(&s.manifest_path)? == s.hash, "MANIFEST_CHANGED");
        let n = visit_archived_market_frames(&s.path, MarketFeedKind::AggTrade, "BTCUSDT", |f| {
            replay.accept(f)
        })?;
        replay.close_archive(s.key.0)?;
        ensure!(sha(&s.manifest_path)? == s.hash, "MANIFEST_CHANGED");
        provenance.push(evidence(s, n));
        tracing::info!(
            module = "observable-depth-research",
            event_code = "research.observable.trade_replayed",
            partitions = i + 1,
            total = trades.len(),
            "Closed aggTrade replay"
        );
    }
    let starts = (start..end).step_by(600000).collect::<Vec<_>>();
    let mut depth_replay = DepthCandidateReplay::for_range_cuts(
        starts
            .iter()
            .flat_map(|t| [t + 0, t + 120000, t + 180000])
            .collect(),
    )?;
    for (i, s) in depth.iter().enumerate() {
        ensure!(sha(&s.manifest_path)? == s.hash, "MANIFEST_CHANGED");
        let n = visit_archived_market_frames(&s.path, MarketFeedKind::Depth, "BTCUSDT", |f| {
            depth_replay.accept(f)
        })?;
        depth_replay.close_archive(s.key.0)?;
        ensure!(sha(&s.manifest_path)? == s.hash, "MANIFEST_CHANGED");
        provenance.push(evidence(s, n));
        tracing::info!(
            module = "observable-depth-research",
            event_code = "research.observable.depth_replayed",
            partitions = i + 1,
            total = depth.len(),
            "Closed depth replay"
        );
    }
    let phases = depth_replay
        .range_phases
        .iter()
        .map(|p| (p.cutoff_ms, p))
        .collect::<BTreeMap<_, _>>();
    let mut rows = vec![];
    let mut rejected = vec![];
    let mut ledger = vec![];
    let mut counts = BTreeMap::<String, usize>::new();
    let mut daily = BTreeMap::<String, [usize; 3]>::new();
    for start in starts {
        let date = chrono::DateTime::from_timestamp_millis(start)
            .unwrap()
            .format("%Y-%m-%d")
            .to_string();
        daily.entry(date.clone()).or_default()[0] += 1;
        let row = match replay.infer_components(start, &base.inference(), &binary) {
            Ok(r) => r,
            Err(e) => {
                *counts.entry(e.to_string()).or_default() += 1;
                rejected.push(json!({"window_start_ms":start,"base_rejection":e.to_string()}));
                continue;
            }
        };
        let projection = (|| -> Result<(Vec<f64>, Vec<ObservablePhase>)> {
            let p = [0, 120000, 180000]
                .into_iter()
                .map(|offset| -> Result<_> {
                    let r = phases
                        .get(&(start + offset))
                        .context("OBSERVABLE_PHASE_MISSING")?;
                    let e = r.evidence.as_ref().with_context(|| {
                        r.rejection
                            .clone()
                            .unwrap_or("OBSERVABLE_PHASE_REJECTED".into())
                    })?;
                    ObservablePhase::from_replay(e, "closed-tape:BTCUSDT:depth")
                })
                .collect::<Result<Vec<_>>>()?;
            Ok((project(start, [&p[0], &p[1], &p[2]])?, p))
        })();
        let mut context = base_features(&row.input)?.values;
        for x in [&row.trade_features[1], &row.trade_features[0]] {
            context.extend(x);
        }
        context.extend(
            row.trade_features[1]
                .iter()
                .zip(&row.trade_features[0])
                .map(|(a, b)| a - b),
        );
        ensure!(
            context.len() == context_names().len(),
            "OBSERVABLE_CONTEXT_WIDTH"
        );
        let (values, reason) = match projection {
            Ok((x, p)) => {
                ledger.push(json!({"window_start_ms":start,"phases":p,"joint":row}));
                (Some(x), None)
            }
            Err(e) => {
                ledger.push(
                    json!({"window_start_ms":start,"depth_rejection":e.to_string(),"joint":row}),
                );
                (None, Some(e.to_string()))
            }
        };
        daily.get_mut(&date).unwrap()[1] += 1;
        daily.get_mut(&date).unwrap()[2] += usize::from(values.is_some());
        rows.push(DatasetRow {
            window_start_ms: start,
            target_ms: row.input.target_ms,
            outcome: row.outcome,
            base: row.input.original_probability,
            context,
            depth: values,
            depth_rejection: reason,
        });
    }
    ensure!(
        MatchingBase::load(base_dir)?.identity == base.identity,
        "OBSERVABLE_BASE_CHANGED"
    );
    base.save_exact(base_dir, output)?;
    atomic_json::write_pretty_durable_new(&output.join("sources.json"), &provenance)?;
    atomic_json::write_pretty_durable_new(&output.join("dataset.json"), &rows)?;
    atomic_json::write_pretty_durable_new(&output.join("phase_ledger.json"), &ledger)?;
    atomic_json::write_pretty_durable_new(&output.join("rejections.json"), &rejected)?;
    let mut depth_rejections = BTreeMap::<String, usize>::new();
    for r in &rows {
        if let Some(s) = &r.depth_rejection {
            *depth_rejections.entry(s.clone()).or_default() += 1;
        }
    }
    let eval = fit(&rows, gate_start, test_start, base.identity.clone());
    let training = match eval {
        Ok(e) => {
            atomic_json::write_pretty_durable_new(&output.join("model.json"), &e.model)?;
            atomic_json::write_pretty_durable_new(
                &output.join("predictions.json"),
                &e.predictions,
            )?;
            atomic_json::write_pretty_durable_new(&output.join("evaluation.json"), &e.report)?;
            json!({"status":"EXPLORATORY_MODEL_FROZEN","model_sha256":sha(&output.join("model.json"))?,"evaluation_sha256":sha(&output.join("evaluation.json"))?,"predictions_sha256":sha(&output.join("predictions.json"))?})
        }
        Err(e) if e.to_string().starts_with("OBSERVABLE_INSUFFICIENT_STAGES") => {
            json!({"status":"INSUFFICIENT_DATA","reason":e.to_string()})
        }
        Err(e) => return Err(e),
    };
    atomic_json::write_pretty_durable_new(
        &output.join("report.json"),
        &json!({"schema_version":DATASET_PROTOCOL,"status":"COMPLETE_RECONSTRUCTION_ONLY",
        "actionable":false,"future_oos":false,"online_availability_verified":false,"base_identity":base.identity,"base_sources":base.sources,
        "daily_columns":["attempted_fixed_windows","matching_joint_available","observable_depth_eligible"],"daily_utc":daily,
        "attempted_windows":((end-start)/600000),"base_windows":rows.len(),"eligible_windows":rows.iter().filter(|r|r.depth.is_some()).count(),
        "base_rejections":counts,"depth_rejections":depth_rejections,"trade_records":replay.records,"trade_recovery_records":replay.recovery_records,
        "depth_replay_counters":depth_replay.counters,"training":training,
        "hashes":{"dataset":sha(&output.join("dataset.json"))?,"sources":sha(&output.join("sources.json"))?,"phase_ledger":sha(&output.join("phase_ledger.json"))?,"rejections":sha(&output.join("rejections.json"))?,"bases":sha(&output.join("bases.json"))?,"joint":sha(&output.join("joint.json"))?,"protocol":sha(&output.join("protocol.json"))?},
        "target":"fixed T0+600s; feature event cut T0+180s, decision receipt deadline T0+182s; strike/terminal last-at-or-before boundary within 2s, receipt by boundary+2s",
        "limitations":["retained closed archives only; no fabricated missing history","receipt/metadata bounds do not prove consumer publication timing","partial wide-range sums remain partial; no same-wall lifecycle attribution","exploratory historical model only; no live switch"]}),
    )?;
    Ok(())
}
