use std::{
    fs,
    path::PathBuf,
    time::{SystemTime, UNIX_EPOCH},
};

use sha2::{Digest, Sha256};
use trading_system::research::ten_minute_m4::{
    M4_POST_PAIR_RESEARCH_MODEL_FILE, M4_POST_PAIR_TRAINING_REPORT_FILE, M4PostPairDataset,
    M4PostPairDatasetConfig, M4PostPairDatasetManifest, M4PostPairDatasetRow, M4PostPairModelSpec,
    M4PostPairSource, M4PostPairTrainingConfig, persist_m4_post_pair_training_outputs,
    train_m4_post_pair,
};

#[test]
fn post_pair_training_keeps_folds_and_holdout_strictly_causal() {
    let dataset = synthetic_dataset(200);
    let output = train_m4_post_pair(
        &dataset,
        &M4PostPairTrainingConfig {
            holdout_events: 40,
            minimum_training_events: 40,
            fold_validation_events: 20,
            l2_grid: vec![0.01],
            ..M4PostPairTrainingConfig::default()
        },
    )
    .expect("train post-pair model");

    assert_eq!(output.report.holdout_event_ids.len(), 40);
    assert!(
        output
            .report
            .development_folds
            .iter()
            .all(|fold| fold.training_cutoff_ms < fold.validation_start_ms)
    );
    assert!(
        output
            .report
            .holdout_event_ids
            .iter()
            .all(|id| !output.report.development_event_ids.contains(id))
    );
    assert!(output.evaluation_model.training_cutoff_ms < output.report.holdout_start_ms);
    assert!(!output.report.actionable);
    assert!(!output.research_model.actionable);
}

#[test]
fn non_joint_selection_cannot_create_a_fusion_candidate() {
    let mut dataset = synthetic_dataset(180);
    for row in &mut dataset.rows {
        row.m2_z_up_probability = if row.actual_up { 0.95 } else { 0.05 };
        row.m3_up_probability = 0.5;
        row.m2_momentum_up_probability = 0.5;
    }
    rehash(&mut dataset);
    let output = train_m4_post_pair(
        &dataset,
        &M4PostPairTrainingConfig {
            holdout_events: 40,
            minimum_training_events: 40,
            fold_validation_events: 20,
            l2_grid: vec![0.01],
            ..M4PostPairTrainingConfig::default()
        },
    )
    .expect("train post-pair baseline winner");

    assert_eq!(output.report.selected_spec, M4PostPairModelSpec::M2ZOnly);
    assert!(!output.report.candidate_created);
    assert!(
        output
            .report
            .blockers
            .iter()
            .any(|blocker| blocker == "selected_spec_is_not_joint")
    );
}

#[test]
fn post_pair_training_artifacts_refuse_overwrite_and_stay_non_actionable() {
    let dataset = synthetic_dataset(180);
    let output = train_m4_post_pair(
        &dataset,
        &M4PostPairTrainingConfig {
            holdout_events: 40,
            minimum_training_events: 40,
            fold_validation_events: 20,
            l2_grid: vec![0.01],
            ..M4PostPairTrainingConfig::default()
        },
    )
    .expect("train post-pair model");
    let output_dir = temp_dir("persist");

    persist_m4_post_pair_training_outputs(&output_dir, &dataset, &output)
        .expect("persist post-pair training outputs");
    assert!(output_dir.join(M4_POST_PAIR_RESEARCH_MODEL_FILE).is_file());
    assert!(output_dir.join(M4_POST_PAIR_TRAINING_REPORT_FILE).is_file());
    let error = persist_m4_post_pair_training_outputs(&output_dir, &dataset, &output)
        .expect_err("refuse post-pair overwrite");
    assert!(error.to_string().contains("refusing to overwrite"));

    fs::remove_dir_all(output_dir).expect("remove output fixture");
}

fn synthetic_dataset(events: usize) -> M4PostPairDataset {
    let rows = (0..events)
        .map(|index| {
            let actual_up = index % 2 == 0;
            let activated_at_ms = 1_000_000 + index as i64 * 1_200_000;
            M4PostPairDatasetRow {
                event_cluster_id: format!("event-{index:04}"),
                activated_at_ms,
                target_settlement_ms: activated_at_ms + 600_000,
                strike_price: 64_000.0,
                settlement_price: if actual_up { 64_100.0 } else { 63_900.0 },
                activation_price_source_id: format!("activation-{index}"),
                settlement_price_source_id: format!("settlement-{index}"),
                m2_observation_time_ms: activated_at_ms - 60_000,
                m3_observation_time_ms: activated_at_ms,
                m2_z_model_version: "m2-z".to_string(),
                m2_momentum_model_version: "m2-momentum".to_string(),
                m3_model_version: "m3".to_string(),
                m2_z_up_probability: if actual_up { 0.68 } else { 0.32 },
                m2_momentum_up_probability: if actual_up { 0.62 } else { 0.38 },
                m3_up_probability: if actual_up { 0.72 } else { 0.28 },
                actual_up,
                session: "asia".to_string(),
                volatility_regime: "low".to_string(),
                actionable: false,
            }
        })
        .collect::<Vec<_>>();
    let mut dataset = M4PostPairDataset {
        manifest: M4PostPairDatasetManifest {
            schema_version: "ten-minute-m4-post-pair-dataset.v1".to_string(),
            dataset_sha256: "sha256:synthetic".to_string(),
            max_price_lag_ms: M4PostPairDatasetConfig::default().max_price_lag_ms,
            input_oos_rows: events * 3,
            grouped_events: events,
            independent_events: events,
            first_activation_ms: rows.first().map(|row| row.activated_at_ms),
            last_activation_ms: rows.last().map(|row| row.activated_at_ms),
            rejection_counts: Default::default(),
            future_oos_source: synthetic_source("oos", events * 3),
            pricing_source: synthetic_source("pricing", events * 2),
            actionable: false,
        },
        rows,
    };
    rehash(&mut dataset);
    dataset
}

fn rehash(dataset: &mut M4PostPairDataset) {
    dataset.manifest.dataset_sha256.clear();
    dataset.manifest.dataset_sha256 = format!(
        "sha256:{:x}",
        Sha256::digest(serde_json::to_vec(&dataset).expect("serialize synthetic dataset"))
    );
}

fn synthetic_source(name: &str, rows: usize) -> M4PostPairSource {
    M4PostPairSource {
        path: PathBuf::from(name),
        sha256: format!("sha256:{name}"),
        rows,
    }
}

fn temp_dir(name: &str) -> PathBuf {
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("time")
        .as_nanos();
    let path = std::env::temp_dir().join(format!(
        "m4-post-pair-training-{name}-{}-{nonce}",
        std::process::id()
    ));
    fs::create_dir_all(&path).expect("create temp dir");
    path
}
