use std::{fs, path::PathBuf};

use chrono::{SecondsFormat, TimeZone, Utc};
use trading_system::research::{
    ten_minute_m2::{FrozenM2ProbabilityModel, M2Candidate, M2ModelState, M2ModelTrainingSummary},
    ten_minute_m4::{
        M4RecoveryArtifactConfig, M4RecoveryQuality, M4RecoverySources,
        build_m4_recovery_artifacts, load_m4_recovery_artifacts,
        verify_m4_recovery_source_snapshot,
    },
};

#[test]
fn recovery_artifact_snapshots_every_source_and_reconciles_known_events() {
    let fixture = RecoveryFixture::new();
    let output = fixture.root.join("run");

    let artifacts = build_m4_recovery_artifacts(
        &fixture.sources(),
        &output,
        &M4RecoveryArtifactConfig::default(),
    )
    .expect("build recovery artifacts");

    assert_eq!(artifacts.manifest.sources.len(), 6);
    assert_eq!(artifacts.manifest.missing_optional_sources.len(), 1);
    assert!(
        artifacts
            .manifest
            .sources
            .iter()
            .all(|source| source.bytes > 0 && source.sha256.starts_with("sha256:"))
    );
    assert_eq!(artifacts.ledger.audit.known_events, 2);
    assert_eq!(artifacts.ledger.audit.known_event_phases, 4);
    assert_eq!(artifacts.ledger.audit.exact_event_phases, 2);
    assert_eq!(artifacts.ledger.audit.reconstructed_event_phases, 1);
    assert_eq!(artifacts.ledger.audit.partial_event_phases, 1);
    assert_eq!(artifacts.ledger.audit.rejected_event_phases, 0);
    assert!(artifacts.ledger.rows.iter().any(|row| {
        row.event_cluster_id == "future-event" && row.quality == M4RecoveryQuality::Reconstructed
    }));
    assert!(output.join("m4_recovery_manifest_v2.json").is_file());
    assert!(output.join("m4_recovery_ledger_v2.csv").is_file());
    assert!(output.join("m4_recovery_ledger_v2.json").is_file());
    assert!(output.join("m4_recovery_audit_v2.json").is_file());
    assert_eq!(artifacts.manifest.legacy_training_summaries.len(), 3);
    assert!(
        artifacts
            .manifest
            .legacy_training_summaries
            .values()
            .all(|summary| summary.independent_events == 100 && !summary.event_ids_available)
    );
    verify_m4_recovery_source_snapshot(&output, &artifacts.manifest)
        .expect("verify immutable source snapshots");
    assert_eq!(load_m4_recovery_artifacts(&output).unwrap(), artifacts);
}

#[test]
fn recovery_artifact_rejects_nonempty_output_and_detects_source_mutation() {
    let fixture = RecoveryFixture::new();
    let nonempty = fixture.root.join("nonempty");
    fs::create_dir_all(&nonempty).unwrap();
    fs::write(nonempty.join("keep.txt"), "keep").unwrap();
    assert!(
        build_m4_recovery_artifacts(
            &fixture.sources(),
            &nonempty,
            &M4RecoveryArtifactConfig::default(),
        )
        .is_err()
    );
    assert_eq!(
        fs::read_to_string(nonempty.join("keep.txt")).unwrap(),
        "keep"
    );

    let output = fixture.root.join("mutation-run");
    let artifacts = build_m4_recovery_artifacts(
        &fixture.sources(),
        &output,
        &M4RecoveryArtifactConfig::default(),
    )
    .unwrap();
    let snapshot = output.join(&artifacts.manifest.sources[1].snapshot_path);
    fs::OpenOptions::new()
        .append(true)
        .open(snapshot)
        .unwrap()
        .write_all(b"\n")
        .unwrap();
    assert!(verify_m4_recovery_source_snapshot(&output, &artifacts.manifest).is_err());
}

use std::io::Write;

struct RecoveryFixture {
    root: PathBuf,
    markouts: PathBuf,
    microstructure: PathBuf,
    missing_microstructure: PathBuf,
    future_events: PathBuf,
    models: Vec<PathBuf>,
}

impl RecoveryFixture {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!(
            "ten-minute-m4-recovery-artifact-{}-{}",
            std::process::id(),
            Utc::now().timestamp_nanos_opt().unwrap_or_default()
        ));
        fs::create_dir_all(&root).unwrap();
        let markouts = root.join("markouts.csv");
        let microstructure = root.join("microstructure.csv");
        let missing_microstructure = root.join("missing-archive.csv");
        let future_events = root.join("m2_future_oos_events_v2.csv");
        let models_dir = root.join("models");
        fs::create_dir_all(&models_dir).unwrap();
        let start = 1_800_000_000_000_i64;
        fs::write(
            &markouts,
            format!("{MARKOUT_HEADER}\n{}\n", markout_row("exact-event", start)),
        )
        .unwrap();
        fs::write(
            &microstructure,
            format!(
                "{MICROSTRUCTURE_HEADER}\n{}\n{}\n",
                microstructure_row("m2", start + 119_500, 100.2, 1.25),
                microstructure_row("m3", start + 179_500, 100.4, 2.5)
            ),
        )
        .unwrap();
        let models = vec![
            model(M2Candidate::M2ZOnly, vec![0.1, 1.0], vec![0.0], vec![1.0]),
            model(
                M2Candidate::M2ZMomentum,
                vec![0.2, 0.5, 1.0],
                vec![0.0, 0.0],
                vec![1.0, 1.0],
            ),
            model(
                M2Candidate::M3DistanceShadow,
                vec![-0.1, 0.2],
                vec![0.0],
                vec![1.0],
            ),
        ];
        let model_paths = models
            .iter()
            .map(|model| {
                let path = models_dir.join(format!("{}.json", model.candidate.name()));
                fs::write(&path, serde_json::to_vec_pretty(model).unwrap()).unwrap();
                path
            })
            .collect::<Vec<_>>();
        let target = start - 600_000;
        let z = 1.5;
        let momentum = -0.5;
        let p_z = logistic(0.1 + z);
        let p_momentum = logistic(0.2 + 0.5 * z + momentum);
        let distance = 4.0;
        let p_m3 = logistic(-0.1 + 0.2 * distance);
        fs::write(
            &future_events,
            format!(
                "{FUTURE_HEADER}\n{}\n{}\n{}\n",
                future_row(&models[0], "future-event", target, p_z),
                future_row(&models[1], "future-event", target, p_momentum),
                future_row(&models[2], "future-event", target, p_m3),
            ),
        )
        .unwrap();
        Self {
            root,
            markouts,
            microstructure,
            missing_microstructure,
            future_events,
            models: model_paths,
        }
    }

    fn sources(&self) -> M4RecoverySources {
        M4RecoverySources {
            markouts: self.markouts.clone(),
            microstructure_archives: vec![
                self.microstructure.clone(),
                self.missing_microstructure.clone(),
            ],
            future_oos_events: self.future_events.clone(),
            frozen_models: self.models.clone(),
        }
    }
}

impl Drop for RecoveryFixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

const MARKOUT_HEADER: &str = "schema_version,feature_version,protocol_hash,settlement_id,sample_id,event_cluster_id,sample_time,target_markout_time,actual_markout_time,settlement_price_source,lag_ms,timely,horizon_secs,entry_price,strike_price,settlement_price,up_win,outcome,up_result_r,pricing_ready,context_json";
const MICROSTRUCTURE_HEADER: &str = "schema_version,feature_version,run_id,observation_id,event_cluster_id,sample_id,sample_time,sample_type,price,price_source,data_confidence,execution_grade,price_change_60s_bps";
const FUTURE_HEADER: &str = "candidate,model_version,event_cluster_id,observation_time_ms,target_settlement_ms,up_probability,actual_up,session,volatility_regime,actionable";

fn markout_row(event: &str, window_start_ms: i64) -> String {
    let target_ms = window_start_ms + 600_000;
    let context = serde_json::json!({
        "schema_version": "ten_minute_pricing_context.v1",
        "generated_at_ms": window_start_ms + 100,
        "base": {
            "schema_version": "ten_minute_base.v1",
            "generated_at_ms": window_start_ms + 100,
            "ready": true,
            "blockers": [],
            "window_start_ms": window_start_ms,
            "target_settlement_ms": target_ms,
            "strike_price": 100.0,
            "current_price": 100.0,
            "distance_to_strike_bps": 0.0,
            "remaining_secs": 600,
            "remaining_volatility_bps": 20.0
        },
        "order_book": {
            "schema_version": "ten_minute_orderbook.v1",
            "generated_at_ms": window_start_ms + 100,
            "ready": true,
            "blockers": [],
            "execution_grade": true
        },
        "cross_market": {
            "schema_version": "ten_minute_cross_market.v1",
            "generated_at_ms": window_start_ms + 100,
            "ready": false,
            "blockers": []
        }
    });
    format!(
        "ten_minute_pricing_markout.v4,ten-minute-context-v4-anchor,protocol,settlement-{event},sample-{event},{event},{},{},{},AggTradeLast,100,true,600,100.0,100.0,101.0,true,WIN,0.8,true,{}",
        iso(window_start_ms + 100),
        iso(target_ms),
        iso(target_ms),
        csv_quote(&context.to_string())
    )
}

fn microstructure_row(
    observation_id: &str,
    sample_time_ms: i64,
    price: f64,
    momentum: f64,
) -> String {
    format!(
        "microstructure.v3,flow6w-depth-behavior-v2,run,{observation_id},cluster,{observation_id},{},periodic,{price},AggTradeLast,High,true,{momentum}",
        iso(sample_time_ms)
    )
}

fn future_row(
    model: &FrozenM2ProbabilityModel,
    event: &str,
    target_ms: i64,
    probability: f64,
) -> String {
    let observation = target_ms - i64::from(model.candidate.phase().remaining_secs()) * 1_000;
    format!(
        "{},{},{event},{observation},{target_ms},{probability:.12},true,asia,low,false",
        model.candidate.name(),
        model.model_version,
    )
}

fn model(
    candidate: M2Candidate,
    coefficients: Vec<f64>,
    feature_means: Vec<f64>,
    feature_scales: Vec<f64>,
) -> FrozenM2ProbabilityModel {
    FrozenM2ProbabilityModel {
        schema_version: "ten-minute-m2-probability-model.v2".to_string(),
        model_version: format!("{}-fixture", candidate.name()),
        protocol_hash: "fixture-protocol".to_string(),
        candidate,
        trained_through_ms: 1,
        feature_names: match candidate {
            M2Candidate::M2ZOnly => vec!["z_remaining".to_string()],
            M2Candidate::M2ZMomentum => {
                vec![
                    "z_remaining".to_string(),
                    "price_change_60s_bps".to_string(),
                ]
            }
            M2Candidate::M3DistanceShadow => vec!["distance_to_strike_bps".to_string()],
        },
        feature_means,
        feature_scales,
        coefficients,
        l2_penalty: 0.01,
        training_summary: M2ModelTrainingSummary {
            independent_events: 100,
            rows: 100,
            up_events: 50,
            up_rate: 0.5,
        },
        state: M2ModelState::CollectingOos,
        blockers: vec!["fixture".to_string()],
        actionable: false,
    }
}

fn logistic(logit: f64) -> f64 {
    1.0 / (1.0 + (-logit).exp())
}

fn iso(timestamp_ms: i64) -> String {
    Utc.timestamp_millis_opt(timestamp_ms)
        .single()
        .unwrap()
        .to_rfc3339_opts(SecondsFormat::Millis, true)
}

fn csv_quote(value: &str) -> String {
    format!("\"{}\"", value.replace('"', "\"\""))
}
