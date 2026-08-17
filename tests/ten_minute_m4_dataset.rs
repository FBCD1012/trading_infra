use std::{
    fs,
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
};

use chrono::{SecondsFormat, TimeZone, Utc};
use trading_system::research::{
    ten_minute_m2::{M2DatasetRow, M2Phase},
    ten_minute_m4::{
        M4_DATASET_SCHEMA_VERSION, M4_FEATURE_NAMES, M4Dataset, M4DatasetConfig, M4SourceFile,
        M4SourceProvenance, build_m4_dataset_from_m2_rows, build_m4_dataset_from_sources,
        validate_m4_dataset, verify_m4_source_snapshot,
    },
};

#[test]
fn feature_contract_and_event_weights_are_frozen() {
    let rows = vec![
        row("paired", M2Phase::M2, 1_000, 2.0, Some(3.0), true),
        row("single", M2Phase::M2, 2_000, -1.0, None, false),
        row("paired", M2Phase::M3, 1_000, 4.0, Some(-2.0), true),
    ];

    let dataset = build_m4_dataset_from_m2_rows(&rows, provenance()).expect("build M4 dataset");

    assert_eq!(dataset.schema_version, M4_DATASET_SCHEMA_VERSION);
    assert_eq!(dataset.feature_names, M4_FEATURE_NAMES);
    assert!(!dataset.actionable);
    assert_eq!(dataset.rows.len(), 3);

    let paired: Vec<_> = dataset
        .rows
        .iter()
        .filter(|row| row.event_cluster_id == "paired")
        .collect();
    assert_eq!(paired.len(), 2);
    assert!((paired.iter().map(|row| row.event_weight).sum::<f64>() - 1.0).abs() < 1e-12);
    assert!(
        paired
            .iter()
            .all(|row| (row.event_weight - 0.5).abs() < 1e-12)
    );

    let m2 = paired.iter().find(|row| row.phase == M2Phase::M2).unwrap();
    assert_eq!(m2.features, [2.0, 3.0, 0.0, 0.0, 0.0, 0.0]);
    let m3 = paired.iter().find(|row| row.phase == M2Phase::M3).unwrap();
    assert_eq!(m3.features, [4.0, -2.0, 1.0, 4.0, -2.0, 0.0]);

    let missing = dataset
        .rows
        .iter()
        .find(|row| row.event_cluster_id == "single")
        .unwrap();
    assert_eq!(missing.features, [-1.0, 0.0, 0.0, 0.0, 0.0, 1.0]);
    assert_eq!(missing.event_weight, 1.0);
    assert!(dataset.rows.iter().all(|row| !row.actionable));
    validate_m4_dataset(&dataset).expect("valid dataset");
}

#[test]
fn identical_duplicates_are_idempotent_and_hash_is_deterministic() {
    let m2 = row("event", M2Phase::M2, 1_000, 1.0, Some(2.0), true);
    let m3 = row("event", M2Phase::M3, 1_000, 2.0, Some(4.0), true);
    let one = build_m4_dataset_from_m2_rows(&[m2.clone(), m3.clone()], provenance()).unwrap();
    let duplicated =
        build_m4_dataset_from_m2_rows(&[m3.clone(), m2.clone(), m2, m3], provenance()).unwrap();

    assert_eq!(one, duplicated);
    assert!(one.dataset_sha256.starts_with("sha256:"));
}

#[test]
fn conflicting_duplicate_or_event_label_is_rejected() {
    let original = row("event", M2Phase::M2, 1_000, 1.0, Some(2.0), true);
    let mut conflicting_duplicate = original.clone();
    conflicting_duplicate.z_remaining = 99.0;
    assert!(
        build_m4_dataset_from_m2_rows(&[original.clone(), conflicting_duplicate], provenance())
            .is_err()
    );

    let conflicting_label = row("event", M2Phase::M3, 1_000, 2.0, Some(3.0), false);
    assert!(build_m4_dataset_from_m2_rows(&[original, conflicting_label], provenance()).is_err());
}

#[test]
fn non_causal_or_non_finite_rows_are_rejected() {
    let mut non_causal = row("event", M2Phase::M2, 1_000, 1.0, None, true);
    non_causal.observation_time_ms = non_causal.target_settlement_ms;
    assert!(build_m4_dataset_from_m2_rows(&[non_causal], provenance()).is_err());

    let mut non_finite = row("event", M2Phase::M2, 1_000, 1.0, None, true);
    non_finite.z_remaining = f64::NAN;
    assert!(build_m4_dataset_from_m2_rows(&[non_finite], provenance()).is_err());
}

#[test]
fn snapshot_is_immutable_deterministic_and_persisted_atomically() {
    let fixture = SourceFixture::new();
    let output_one = fixture.root.join("run-one");
    let output_two = fixture.root.join("run-two");

    let mut markout_permissions = fs::metadata(&fixture.markouts).unwrap().permissions();
    markout_permissions.set_readonly(true);
    fs::set_permissions(&fixture.markouts, markout_permissions).unwrap();
    let mut micro_permissions = fs::metadata(&fixture.microstructure).unwrap().permissions();
    micro_permissions.set_readonly(true);
    fs::set_permissions(&fixture.microstructure, micro_permissions).unwrap();

    let first = build_m4_dataset_from_sources(
        &fixture.markouts,
        &fixture.microstructure,
        &output_one,
        &M4DatasetConfig::default(),
    )
    .expect("build first frozen dataset");
    let second = build_m4_dataset_from_sources(
        &fixture.markouts,
        &fixture.microstructure,
        &output_two,
        &M4DatasetConfig::default(),
    )
    .expect("build second frozen dataset");

    assert_eq!(first.dataset_sha256, second.dataset_sha256);
    assert_eq!(first.source, second.source);
    assert_eq!(
        fs::read(output_one.join("m4_source_snapshot/markouts.csv")).unwrap(),
        fs::read(&fixture.markouts).unwrap()
    );
    assert_eq!(
        fs::read(output_one.join("m4_source_snapshot/microstructure.csv")).unwrap(),
        fs::read(&fixture.microstructure).unwrap()
    );
    verify_m4_source_snapshot(&output_one, &first.source).expect("verify frozen snapshot");

    let persisted: M4Dataset = serde_json::from_slice(
        &fs::read(output_one.join("m4_dataset.json")).expect("persisted dataset"),
    )
    .unwrap();
    assert_eq!(persisted, first);
    assert!(fs::read_dir(&output_one).unwrap().all(|entry| {
        !entry
            .unwrap()
            .file_name()
            .to_string_lossy()
            .contains(".tmp.")
    }));
}

#[test]
fn snapshot_rejects_nonempty_output_empty_sources_and_source_mutation() {
    let fixture = SourceFixture::new();
    let nonempty = fixture.root.join("nonempty");
    fs::create_dir_all(&nonempty).unwrap();
    fs::write(nonempty.join("keep.txt"), "user data").unwrap();
    assert!(
        build_m4_dataset_from_sources(
            &fixture.markouts,
            &fixture.microstructure,
            &nonempty,
            &M4DatasetConfig::default(),
        )
        .is_err()
    );
    assert_eq!(
        fs::read_to_string(nonempty.join("keep.txt")).unwrap(),
        "user data"
    );

    let empty = fixture.root.join("empty.csv");
    fs::write(&empty, []).unwrap();
    assert!(
        build_m4_dataset_from_sources(
            &empty,
            &fixture.microstructure,
            &fixture.root.join("empty-run"),
            &M4DatasetConfig::default(),
        )
        .is_err()
    );

    let output = fixture.root.join("mutation-run");
    let dataset = build_m4_dataset_from_sources(
        &fixture.markouts,
        &fixture.microstructure,
        &output,
        &M4DatasetConfig::default(),
    )
    .unwrap();
    fs::OpenOptions::new()
        .append(true)
        .open(&fixture.microstructure)
        .unwrap()
        .write_all(b"\n")
        .unwrap();
    assert!(verify_m4_source_snapshot(&output, &dataset.source).is_err());
}

fn provenance() -> M4SourceProvenance {
    M4SourceProvenance {
        source_m2_schema_version: "ten-minute-m2-dataset.v2".to_string(),
        max_markout_lag_ms: 5_000,
        max_snapshot_age_ms: 2_000,
        max_m0_anchor_delay_ms: 10_000,
        markouts: M4SourceFile {
            original_path: PathBuf::from("markouts.csv"),
            snapshot_path: PathBuf::from("m4_source_snapshot/markouts.csv"),
            sha256: "sha256:markouts".to_string(),
            bytes: 1,
        },
        microstructure: M4SourceFile {
            original_path: PathBuf::from("microstructure.jsonl"),
            snapshot_path: PathBuf::from("m4_source_snapshot/microstructure.jsonl"),
            sha256: "sha256:microstructure".to_string(),
            bytes: 1,
        },
    }
}

fn row(
    event: &str,
    phase: M2Phase,
    target_settlement_ms: i64,
    z: f64,
    momentum: Option<f64>,
    actual_up: bool,
) -> M2DatasetRow {
    let remaining = i64::from(phase.remaining_secs()) * 1_000;
    M2DatasetRow {
        event_cluster_id: event.to_string(),
        phase,
        window_start_ms: target_settlement_ms - 600_000,
        observation_time_ms: target_settlement_ms - remaining,
        observation_id: format!("{event}-{phase:?}"),
        target_settlement_ms,
        strike_price: 100.0,
        current_price: 101.0,
        distance_to_strike_bps: z * 10.0,
        m0_remaining_volatility_bps: 20.0,
        remaining_secs: phase.remaining_secs(),
        z_remaining: z,
        price_change_60s_bps: momentum,
        actual_up,
    }
}

use std::io::Write;

struct SourceFixture {
    root: PathBuf,
    markouts: PathBuf,
    microstructure: PathBuf,
}

static NEXT_FIXTURE_ID: AtomicU64 = AtomicU64::new(0);

impl SourceFixture {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!(
            "ten-minute-m4-dataset-{}-{}-{}",
            std::process::id(),
            Utc::now().timestamp_nanos_opt().unwrap_or_default(),
            NEXT_FIXTURE_ID.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&root).unwrap();
        let markouts = root.join("markouts.csv");
        let microstructure = root.join("microstructure.csv");
        let start = 1_800_000_000_000_i64;
        fs::write(
            &markouts,
            format!("{MARKOUT_HEADER}\n{}\n", markout_row("event-1", start)),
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
        Self {
            root,
            markouts,
            microstructure,
        }
    }
}

impl Drop for SourceFixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

const MARKOUT_HEADER: &str = "schema_version,feature_version,protocol_hash,settlement_id,sample_id,event_cluster_id,sample_time,target_markout_time,actual_markout_time,settlement_price_source,lag_ms,timely,horizon_secs,entry_price,strike_price,settlement_price,up_win,outcome,up_result_r,pricing_ready,context_json";
const MICROSTRUCTURE_HEADER: &str = "schema_version,feature_version,run_id,observation_id,event_cluster_id,sample_id,sample_time,sample_type,price,price_source,data_confidence,execution_grade,price_change_60s_bps";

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

fn iso(timestamp_ms: i64) -> String {
    Utc.timestamp_millis_opt(timestamp_ms)
        .single()
        .unwrap()
        .to_rfc3339_opts(SecondsFormat::Millis, true)
}

fn csv_quote(value: &str) -> String {
    format!("\"{}\"", value.replace('"', "\"\""))
}
