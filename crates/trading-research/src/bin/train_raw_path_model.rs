//! Display/CLI entrypoint for offline RAW training; does not launch market services.
use anyhow::{Context, Result, ensure};
use clap::Parser;
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs::{self, File},
    io::{BufRead, BufReader, Read, Write},
    path::{Path, PathBuf},
};
use trading_core::path_structure_raw_v2::{
    PathStructureRawObservationV2 as Observation, PathStructureRawSettlementV2 as Settlement,
    PathStructureRawTrajectoryPointV2 as Point, derive_raw_path_structure_labels,
};
use trading_infra::{
    observability::{
        HealthState, ModuleDescriptor, ModuleKind, ObservabilityLayer,
        compute::{ComputeObserver, ComputeOperation, ComputeOutput},
        current_process_identity, init_process_observability,
    },
    storage::{atomic_json, csv::parse_line},
};
use trading_research::{
    raw_path_model::{FEATURE_NAMES, PhaseRow, phase_row, split_cutoffs},
    ten_minute_path_risk_v2::{
        QuantileBoostConfig, QuantileBoostModel, fit_quantile_boosted_stumps, pinball_loss_v2,
        project_non_crossing_quantiles,
    },
};

#[derive(Parser)]
struct Args {
    #[arg(long)]
    input_dir: PathBuf,
    #[arg(long)]
    output_dir: PathBuf,
}
#[derive(Clone, Serialize, Deserialize)]
struct Head {
    phase: i64,
    side: String,
    kind: String,
    constants: [f64; 3],
    models: Vec<QuantileBoostModel>,
    validation_loss: f64,
}
const QS: [f64; 3] = [0.5, 0.8, 0.95];
fn quantile(y: &[f64], q: f64) -> f64 {
    let mut v = y.to_vec();
    v.sort_by(f64::total_cmp);
    v[((v.len() - 1) as f64 * q).round() as usize]
}
fn predictions(head: &Head, rows: &[&PhaseRow]) -> Result<Vec<[f64; 3]>> {
    rows.iter()
        .map(|r| {
            let values = if head.models.is_empty() {
                head.constants
            } else {
                [
                    head.models[0].predict(&r.features)?,
                    head.models[1].predict(&r.features)?,
                    head.models[2].predict(&r.features)?,
                ]
            };
            Ok(project_non_crossing_quantiles(values.map(|v| v.max(0.))))
        })
        .collect()
}
fn targets(rows: &[&PhaseRow], side: &str) -> Vec<f64> {
    rows.iter()
        .map(|r| if side == "up" { r.up_bps } else { r.down_bps })
        .collect()
}
fn metrics(head: &Head, rows: &[&PhaseRow]) -> Result<serde_json::Value> {
    if rows.is_empty() {
        return Ok(json!({"count":0}));
    }
    let pred = predictions(head, rows)?;
    let y = targets(rows, &head.side);
    let mut m = Vec::new();
    for (j, q) in QS.iter().enumerate() {
        let p = pred.iter().map(|p| p[j]).collect::<Vec<_>>();
        let coverage = y.iter().zip(&p).filter(|(y, p)| y <= p).count() as f64 / y.len() as f64;
        m.push(json!({"quantile":q,"pinball_bps":pinball_loss_v2(&y,&p,*q)?,"coverage":coverage,"coverage_error":coverage-q}));
    }
    Ok(json!({"count":rows.len(),"quantiles":m}))
}
fn mean_loss(head: &Head, rows: &[&PhaseRow]) -> Result<f64> {
    let p = predictions(head, rows)?;
    let y = targets(rows, &head.side);
    let mut loss = 0.;
    for (j, q) in QS.iter().enumerate() {
        loss += pinball_loss_v2(&y, &p.iter().map(|p| p[j]).collect::<Vec<_>>(), *q)?;
    }
    Ok(loss / 3.)
}
fn load<T: serde::de::DeserializeOwned>(
    path: &Path,
    column: usize,
    width: usize,
    mut visit: impl FnMut(T) -> Result<()>,
) -> Result<()> {
    for (i, line) in BufReader::new(File::open(path)?).lines().enumerate() {
        let line = line?;
        if i == 0 {
            continue;
        }
        let fields = parse_line(&line);
        ensure!(fields.len() == width, "invalid CSV width at {}", i + 1);
        visit(
            serde_json::from_str(&fields[column])
                .with_context(|| format!("bad row {} in {}", i + 1, path.display()))?,
        )?;
    }
    Ok(())
}
fn run(args: &Args, observer: &ComputeObserver) -> Result<()> {
    ensure!(
        !args.output_dir.exists(),
        "output already exists; choose a new run directory"
    );
    fs::create_dir_all(args.output_dir.join("sources"))?;
    let mut sources = BTreeMap::new();
    for file in [
        "path_structure_raw_observations_v2.csv",
        "path_structure_raw_settlements_v2.csv",
        "path_structure_raw_trajectories_v2.csv",
    ] {
        let input = File::open(args.input_dir.join(file))?;
        let size = input.metadata()?.len();
        let path = args.output_dir.join("sources").join(file);
        let mut output = File::create(&path)?;
        ensure!(
            std::io::copy(&mut input.take(size), &mut output)? == size,
            "source changed during snapshot"
        );
        output.sync_all()?;
        let mut reader = File::open(&path)?;
        let mut digest = Sha256::new();
        let mut buffer = [0u8; 65536];
        loop {
            let n = reader.read(&mut buffer)?;
            if n == 0 {
                break;
            }
            digest.update(&buffer[..n]);
        }
        sources.insert(
            file,
            json!({"bytes":size,"sha256":format!("{:x}",digest.finalize())}),
        );
    }
    let source = args.output_dir.join("sources");
    let mut obs = BTreeMap::new();
    let mut settlements = BTreeMap::new();
    load::<Observation>(
        &source.join("path_structure_raw_observations_v2.csv"),
        1,
        2,
        |o| {
            o.validate()?;
            ensure!(
                obs.insert(o.event_id.clone(), o).is_none(),
                "duplicate observation"
            );
            Ok(())
        },
    )?;
    load::<Settlement>(
        &source.join("path_structure_raw_settlements_v2.csv"),
        1,
        2,
        |s| {
            ensure!(
                settlements.insert(s.event_id.clone(), s).is_none(),
                "duplicate settlement"
            );
            Ok(())
        },
    )?;
    let mut paths: BTreeMap<String, Vec<Point>> = BTreeMap::new();
    load::<Point>(
        &source.join("path_structure_raw_trajectories_v2.csv"),
        3,
        4,
        |p| {
            if settlements.get(&p.event_id).is_some_and(|s| s.trainable) {
                paths.entry(p.event_id.clone()).or_default().push(p);
            }
            Ok(())
        },
    )?;
    let mut windows = Vec::new();
    let mut rejected = BTreeMap::<String, usize>::new();
    for (id, s) in &settlements {
        if !s.trainable {
            *rejected
                .entry(
                    s.unavailable_reason
                        .clone()
                        .unwrap_or("not_trainable".into()),
                )
                .or_default() += 1;
            continue;
        }
        let o = obs.get(id).context("missing observation")?;
        let ps = paths.get(id).context("missing trajectory")?;
        let rebuilt = derive_raw_path_structure_labels(o, ps, &s.label_policy)?;
        ensure!(
            serde_json::to_value(&rebuilt)? == serde_json::to_value(s)?,
            "settlement mismatch {id}"
        );
        match (phase_row(o, ps, 120), phase_row(o, ps, 180)) {
            (Ok(a), Ok(b)) => windows.push((a, b)),
            _ => {
                *rejected
                    .entry("strict_grid_or_validity".into())
                    .or_default() += 1;
            }
        }
    }
    windows.sort_by_key(|(a, _)| a.window_start_ms);
    ensure!(windows.len() >= 300, "too few valid windows");
    ensure!(
        windows
            .windows(2)
            .all(|w| w[0].0.target_settlement_ms <= w[1].0.window_start_ms),
        "overlapping windows"
    );
    let n = windows.len();
    let (a, b) = split_cutoffs(n)?;
    let mut dataset = File::create(args.output_dir.join("dataset.jsonl"))?;
    for (i, (m2, m3)) in windows.iter().enumerate() {
        let split = if i < a {
            "train"
        } else if i == a || i == b {
            "embargo"
        } else if i < b {
            "validation"
        } else {
            "test"
        };
        writeln!(
            dataset,
            "{}",
            json!({"schema_version":"raw_path_window_dataset.v1","event_id":m2.event_id,"split":split,"m2":m2,"m3":m3,"actionable":false})
        )?;
    }
    dataset.sync_all()?;
    let mut heads = Vec::new();
    let mut reports = Vec::new();
    let mut test_predictions = File::create(args.output_dir.join("test_predictions.jsonl"))?;
    for phase in [120, 180] {
        let all = windows
            .iter()
            .map(|(m2, m3)| if phase == 120 { m2 } else { m3 })
            .collect::<Vec<_>>();
        let train = &all[..a];
        let validation = &all[a + 1..b];
        let test = &all[b + 1..];
        let x = train.iter().map(|r| r.features.clone()).collect::<Vec<_>>();
        for side in ["up", "down"] {
            let computation = observer.begin(
                ComputeOperation::new(format!("fit-{phase}-{side}"))
                    .with_dataset_id("raw_path_window_dataset.v1")
                    .with_model_id("raw_path_quantile_model.v1"),
            );
            tracing::info!(phase, side, "fitting raw path head");
            let y = targets(train, side);
            let mut baseline = Head {
                phase,
                side: side.into(),
                kind: "constant_training_quantiles".into(),
                constants: QS.map(|q| quantile(&y, q)),
                models: Vec::new(),
                validation_loss: 0.,
            };
            baseline.validation_loss = mean_loss(&baseline, validation)?;
            let mut best = baseline.clone();
            let mut candidates = vec![
                json!({"kind":baseline.kind,"validation_pinball_bps":baseline.validation_loss}),
            ];
            for iterations in [20, 60] {
                let mut candidate = baseline.clone();
                candidate.kind = format!("quantile_boost_{iterations}");
                for q in QS {
                    candidate.models.push(fit_quantile_boosted_stumps(
                        &x,
                        &y,
                        &QuantileBoostConfig {
                            quantile: q,
                            iterations,
                            learning_rate: 0.05,
                            minimum_leaf_rows: 32,
                            l2_leaf_penalty: 1.,
                        },
                    )?);
                }
                candidate.validation_loss = mean_loss(&candidate, validation)?;
                candidates.push(json!({"kind":candidate.kind,"validation_pinball_bps":candidate.validation_loss}));
                if candidate.validation_loss < best.validation_loss {
                    best = candidate;
                }
            }
            let mut segments = BTreeMap::new();
            for tier in [
                "legacy-unversioned",
                "ten_minute_path_structure_raw_collector.v3",
            ] {
                let rows = test
                    .iter()
                    .copied()
                    .filter(|r| r.collector_protocol == tier)
                    .collect::<Vec<_>>();
                segments.insert(tier, metrics(&best, &rows)?);
            }
            let pred = predictions(&best, test)?;
            for (r, p) in test.iter().zip(pred) {
                writeln!(
                    test_predictions,
                    "{}",
                    json!({"event_id":r.event_id,"elapsed_seconds":phase,"side":side,"actual_bps":if side=="up"{r.up_bps}else{r.down_bps},"quantiles_bps":p,"actionable":false})
                )?;
            }
            reports.push(json!({"phase":phase,"side":side,"selected":best.kind,"candidates":candidates,"test":metrics(&best,test)?,"baseline_test":metrics(&baseline,test)?,"selected_test_mean_pinball_bps":mean_loss(&best,test)?,"baseline_test_mean_pinball_bps":mean_loss(&baseline,test)?,"test_by_protocol":segments}));
            heads.push(best);
            computation.complete(
                ComputeOutput::new("raw_path_quantile_head.v1")
                    .with_quality("test_windows", test.len() as u64),
            );
        }
    }
    test_predictions.sync_all()?;
    let blockers = [
        "research_only_no_trade",
        "receive_time_not_verified",
        "legacy_collector_semantics_not_proven",
        "small_single_period_holdout",
        "rejected_window_selection_bias",
        "new_feature_protocol_not_live_integrated",
        "not_a_terminal_probability_or_full_path_distribution",
    ];
    let mut trainer_digest = Sha256::new();
    for code in [
        include_bytes!("train_raw_path_model.rs").as_slice(),
        include_bytes!("../raw_path_model.rs").as_slice(),
        include_bytes!("../ten_minute_path_risk_v2/boosting.rs").as_slice(),
        include_bytes!("../ten_minute_path_risk_v2/quantile.rs").as_slice(),
        include_bytes!("../../../../Cargo.lock").as_slice(),
    ] {
        trainer_digest.update(code);
    }
    let trainer_sha256 = format!("{:x}", trainer_digest.finalize());
    atomic_json::write_pretty_durable(
        &args.output_dir.join("model.json"),
        &json!({"schema_version":"raw_path_quantile_model.v1","feature_names":FEATURE_NAMES,"quantiles":QS,"label_reference":"phase_price","trained_through_ms":windows[a-1].0.target_settlement_ms,"selected_through_ms":windows[b-1].0.target_settlement_ms,"heads":heads,"source_hashes":sources,"trainer_sha256":trainer_sha256,"projection":"clip_nonnegative_then_sort","actionable":false,"blockers":blockers}),
    )?;
    atomic_json::write_pretty_durable(
        &args.output_dir.join("report.json"),
        &json!({"schema_version":"raw_path_training_report.v1","independent_windows":n,"train":a,"validation":b-a-1,"test":n-b-1,"embargo":2,"rejected":rejected,"heads":reports,"release_ready":false,"blockers":blockers}),
    )?;
    let mut artifact_hashes = BTreeMap::new();
    for file in [
        "model.json",
        "dataset.jsonl",
        "report.json",
        "test_predictions.jsonl",
    ] {
        let mut reader = File::open(args.output_dir.join(file))?;
        let mut sha = Sha256::new();
        let mut buffer = [0u8; 65536];
        loop {
            let n = reader.read(&mut buffer)?;
            if n == 0 {
                break;
            }
            sha.update(&buffer[..n]);
        }
        artifact_hashes.insert(file, format!("{:x}", sha.finalize()));
    }
    atomic_json::write_pretty_durable(
        &args.output_dir.join("manifest.json"),
        &json!({"status":"COMPLETE","created_at":chrono::Utc::now(),"source_hashes":sources,"artifact_hashes":artifact_hashes,"trainer_sha256":trainer_sha256,"dataset_schema":"raw_path_window_dataset.v1","source_tier":"event_time_reconstructed","actionable":false}),
    )?;
    Ok(())
}
fn main() -> Result<()> {
    let args = Args::parse();
    let guard = init_process_observability("train-raw-path-model")?;
    let module = guard.module(ModuleDescriptor::new(
        "raw-path-training",
        ObservabilityLayer::Research,
        env!("CARGO_PKG_VERSION"),
        ModuleKind::ResearchTask,
    ));
    module.health(HealthState::Healthy, "offline RAW training started");
    let observer = ComputeObserver::new(
        current_process_identity().context("observability identity unavailable")?,
        "raw-path-compute",
        env!("CARGO_PKG_VERSION"),
    );
    let computation = observer.begin(
        ComputeOperation::new("build-train-evaluate").with_dataset_id("raw_path_window_dataset.v1"),
    );
    match run(&args, &observer) {
        Ok(()) => {
            computation.complete(ComputeOutput::new("raw_path_quantile_model.v1"));
            Ok(())
        }
        Err(e) => {
            computation.fail(&e);
            module.health(
                HealthState::Unavailable,
                format!("RAW training failed: {e:#}"),
            );
            Err(e)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn frozen_head_roundtrip_preserves_projected_predictions() {
        let x = (0..80).map(|i| vec![i as f64]).collect::<Vec<_>>();
        let y = (0..80).map(|i| (i % 13) as f64).collect::<Vec<_>>();
        let mut models = Vec::new();
        for q in QS {
            models.push(
                fit_quantile_boosted_stumps(
                    &x,
                    &y,
                    &QuantileBoostConfig {
                        quantile: q,
                        iterations: 2,
                        learning_rate: 0.05,
                        minimum_leaf_rows: 16,
                        l2_leaf_penalty: 1.,
                    },
                )
                .unwrap(),
            );
        }
        let head = Head {
            phase: 120,
            side: "up".into(),
            kind: "test".into(),
            constants: [0.; 3],
            models,
            validation_loss: 0.,
        };
        let row = PhaseRow {
            event_id: "test".into(),
            window_start_ms: 0,
            target_settlement_ms: 600000,
            elapsed_seconds: 120,
            collector_protocol: "legacy-unversioned".into(),
            collector_build_sha: "legacy-unversioned".into(),
            features: vec![5.],
            up_bps: 1.,
            down_bps: 0.,
            actionable: false,
        };
        let decoded: Head = serde_json::from_slice(&serde_json::to_vec(&head).unwrap()).unwrap();
        let a = predictions(&head, &[&row]).unwrap();
        let b = predictions(&decoded, &[&row]).unwrap();
        assert_eq!(a, b);
        assert!(b[0][0] >= 0. && b[0][0] <= b[0][1] && b[0][1] <= b[0][2]);
    }
    #[test]
    fn baseline_quantiles_use_training_targets_only() {
        assert_eq!(quantile(&[1., 2., 3., 4., 5.], 0.5), 3.);
        assert_eq!(quantile(&[1., 2., 3., 4., 5.], 0.95), 5.);
    }
}
