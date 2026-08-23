use std::{
    fs,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

use serde_json::{Value, json};
use trading_research::ten_minute_m2::{
    M2Candidate, M2DatasetRow, M2Phase, RECONSTRUCTED_PRETRAIN_PROTOCOL_VERSION,
    ReconstructedPretrainingInput, ReconstructedPretrainingPolicy,
    load_reconstructed_pretraining_rows, pretrain_reconstructed_candidates,
};

#[test]
fn reconstructed_loader_converts_one_paired_event_without_upgrading_quality() {
    let temp = TestDir::new();
    let path = temp.path().join("reconstructed_dataset.json");
    write_dataset(&path, valid_dataset());

    let loaded = load_reconstructed_pretraining_rows(&path).expect("load replay");

    assert_eq!(
        loaded.protocol_version,
        RECONSTRUCTED_PRETRAIN_PROTOCOL_VERSION
    );
    assert_eq!(loaded.source_quality, "reconstructed");
    assert_eq!(loaded.independent_events, 1);
    assert_eq!(loaded.rows.len(), 2);
    assert_eq!(loaded.rows[0].phase, M2Phase::M2);
    assert_eq!(loaded.rows[1].phase, M2Phase::M3);
    assert_eq!(loaded.rows[0].event_cluster_id, "binance-vision-v1-1200000");
    assert_eq!(loaded.rows[0].observation_id, "reconstructed:1200000:m2");
    assert_eq!(loaded.rows[0].price_change_60s_bps, Some(49.75));
    assert!(loaded.rows.iter().all(|row| row.actual_up));
    assert_eq!(loaded.source_sha256.len(), 64);
}

#[test]
fn reconstructed_loader_fails_closed_on_contract_or_event_corruption() {
    let cases = [
        (
            "wrong_schema",
            mutate(|root| root["schema_version"] = json!("wrong.v1")),
        ),
        (
            "wrong_quality",
            mutate(|root| root["source_quality"] = json!("exact")),
        ),
        (
            "missing_m3",
            mutate(|root| {
                root["events"][0]["phases"]
                    .as_object_mut()
                    .expect("phases")
                    .remove("m3");
            }),
        ),
        (
            "duplicate_window",
            mutate(|root| {
                let event = root["events"][0].clone();
                root["events"].as_array_mut().expect("events").push(event);
            }),
        ),
        (
            "invalid_number",
            mutate(|root| root["events"][0]["phases"]["m2"]["z_remaining"] = json!(null)),
        ),
    ];
    for (name, value) in cases {
        let temp = TestDir::new();
        let path = temp.path().join(format!("{name}.json"));
        write_dataset(&path, value);
        assert!(
            load_reconstructed_pretraining_rows(&path).is_err(),
            "{name} must fail closed"
        );
    }
}

#[test]
fn reconstructed_pretraining_trains_three_deterministic_non_actionable_candidates() {
    let policy = ReconstructedPretrainingPolicy {
        min_events: 120,
        initial_walk_forward_events: 120,
        walk_forward_fold_events: 40,
        embargo_events: 2,
        bootstrap_samples: 100,
        bootstrap_block_events: 10,
        seed: 91,
    };
    let input = synthetic_input(180);

    let first = pretrain_reconstructed_candidates(&input, &policy).expect("pretrain");
    let second = pretrain_reconstructed_candidates(&input, &policy).expect("repeat pretrain");

    assert_eq!(first, second);
    assert_eq!(first.source_sha256, input.source_sha256);
    assert_eq!(first.source_quality, "reconstructed");
    assert_eq!(first.independent_events, 180);
    assert_eq!(first.candidates.len(), 3);
    assert_eq!(
        first
            .candidates
            .iter()
            .map(|candidate| candidate.model.candidate)
            .collect::<Vec<_>>(),
        M2Candidate::ALL
    );
    for candidate in &first.candidates {
        assert!(!candidate.model.actionable);
        assert!(
            candidate
                .model
                .blockers
                .iter()
                .any(|blocker| blocker == "historical_discovery_not_sealed_oos")
        );
        assert_eq!(candidate.report.discovery_events, 180);
        for regime in ["low", "medium", "high"] {
            assert!(
                candidate
                    .walk_forward_slices
                    .volatility_regimes
                    .contains_key(regime),
                "missing {regime} slice for {:?}",
                candidate.model.candidate
            );
        }
        assert!(!candidate.walk_forward_slices.sessions.is_empty());
    }

    let defaults = ReconstructedPretrainingPolicy::default();
    assert_eq!(defaults.min_events, 2_000);
    assert_eq!(defaults.initial_walk_forward_events, 2_000);
    assert_eq!(defaults.walk_forward_fold_events, 500);
    assert_eq!(defaults.embargo_events, 6);
}

static NEXT_TEST_DIR: AtomicU64 = AtomicU64::new(0);

struct TestDir(PathBuf);

impl TestDir {
    fn new() -> Self {
        let sequence = NEXT_TEST_DIR.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "ten-minute-reconstructed-pretrain-{}-{sequence}",
            std::process::id()
        ));
        fs::create_dir(&path).expect("create test dir");
        Self(path)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TestDir {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).expect("remove test dir");
    }
}

fn mutate(change: impl FnOnce(&mut Value)) -> Value {
    let mut value = valid_dataset();
    change(&mut value);
    value
}

fn write_dataset(path: &Path, value: Value) {
    fs::write(path, serde_json::to_vec_pretty(&value).expect("json")).expect("write fixture");
}

fn valid_dataset() -> Value {
    json!({
        "schema_version": "ten_minute_binance_vision_replay.v1",
        "source_quality": "reconstructed",
        "events": [{
            "event_cluster_id": "binance-vision-v1-1200000",
            "window_start_ms": 1_200_000,
            "target_settlement_ms": 1_800_000,
            "anchor_time_ms": 1_200_100,
            "anchor_lag_ms": 100,
            "strike_price": 100.0,
            "settlement_time_ms": 1_800_100,
            "settlement_lag_ms": 100,
            "settlement_price": 103.0,
            "actual_up": true,
            "m0_remaining_volatility_bps": 12.0,
            "source_quality": "reconstructed",
            "phases": {
                "m2": {
                    "phase": "m2",
                    "scheduled_observation_ms": 1_320_000,
                    "observation_time_ms": 1_319_900,
                    "snapshot_age_ms": 100,
                    "current_price": 101.0,
                    "distance_to_strike_bps": 100.0,
                    "remaining_secs": 480,
                    "z_remaining": 9.31,
                    "price_change_60s_bps": 49.75
                },
                "m3": {
                    "phase": "m3",
                    "scheduled_observation_ms": 1_380_000,
                    "observation_time_ms": 1_379_900,
                    "snapshot_age_ms": 100,
                    "current_price": 102.0,
                    "distance_to_strike_bps": 200.0,
                    "remaining_secs": 420,
                    "z_remaining": 19.92,
                    "price_change_60s_bps": 99.0
                }
            }
        }]
    })
}

fn synthetic_input(events: usize) -> ReconstructedPretrainingInput {
    let mut rows = Vec::with_capacity(events * 2);
    for index in 0..events {
        let window_start_ms = 1_000_000_000 + index as i64 * 600_000;
        let actual_up = index % 2 == 0 || index % 7 == 0;
        let direction = if actual_up { 1.0 } else { -1.0 };
        for phase in [M2Phase::M2, M2Phase::M3] {
            let phase_strength = if phase == M2Phase::M2 { 0.8 } else { 1.2 };
            let distance = direction * phase_strength * (1.0 + (index % 5) as f64);
            rows.push(M2DatasetRow {
                event_cluster_id: format!("reconstructed-{index}"),
                phase,
                window_start_ms,
                observation_time_ms: window_start_ms + phase.elapsed_ms() - 100,
                observation_id: format!("reconstructed:{window_start_ms}:{phase:?}"),
                target_settlement_ms: window_start_ms + 600_000,
                strike_price: 60_000.0,
                current_price: 60_000.0 * (1.0 + distance / 10_000.0),
                distance_to_strike_bps: distance,
                m0_remaining_volatility_bps: 12.0 + (index % 30) as f64,
                remaining_secs: phase.remaining_secs(),
                z_remaining: distance / 12.0,
                price_change_60s_bps: Some(direction * (index % 4) as f64),
                actual_up,
            });
        }
    }
    ReconstructedPretrainingInput {
        source_path: PathBuf::from("fixture.json"),
        source_sha256: "a".repeat(64),
        protocol_version: RECONSTRUCTED_PRETRAIN_PROTOCOL_VERSION.to_string(),
        source_quality: "reconstructed".to_string(),
        independent_events: events,
        rows,
    }
}
