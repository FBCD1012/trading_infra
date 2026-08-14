use std::{
    fs,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

use chrono::{SecondsFormat, TimeZone, Utc};
use trading_system::research::ten_minute_path_risk::{
    PathRiskDatasetConfig, PathRiskPhase, build_path_risk_dataset,
};

static NEXT_FIXTURE: AtomicU64 = AtomicU64::new(0);

const MARKOUT_HEADER: &str = "schema_version,event_cluster_id,sample_time,target_markout_time,actual_markout_time,settlement_price_source,lag_ms,timely,settlement_price,context_json";
const MICROSTRUCTURE_HEADER: &str = "schema_version,observation_id,sample_time,sample_type,price,price_source,data_confidence,execution_grade,price_change_10s_bps,price_change_30s_bps,price_change_60s_bps,price_change_180s_bps,cvd_delta_10s,cvd_delta_60s,flow_decay_score,max_latency_ms,orderbook_age_ms";

struct Fixture {
    root: PathBuf,
    markouts: PathBuf,
    microstructure: PathBuf,
}

impl Fixture {
    fn new(markout_rows: &[String], microstructure_rows: &[String]) -> Self {
        let root = std::env::temp_dir().join(format!(
            "ten-minute-path-risk-dataset-{}-{}",
            std::process::id(),
            NEXT_FIXTURE.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&root).expect("create fixture root");
        let markouts = root.join("markouts.csv");
        let microstructure = root.join("microstructure.csv");
        write_csv(&markouts, MARKOUT_HEADER, markout_rows);
        write_csv(&microstructure, MICROSTRUCTURE_HEADER, microstructure_rows);
        Self {
            root,
            markouts,
            microstructure,
        }
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

#[test]
fn reconstructs_two_direction_neutral_paths_from_causal_snapshots() {
    let start = 1_800_100_000_000_i64;
    let mut snapshots = Vec::new();
    for elapsed_secs in (120..=600).step_by(10) {
        let price = match elapsed_secs {
            150 => 100.08,
            210 => 99.95,
            _ => 100.0,
        };
        snapshots.push(microstructure_row(
            &format!("snapshot-{elapsed_secs}"),
            start + elapsed_secs * 1_000,
            price,
            "High",
            true,
        ));
    }
    let fixture = Fixture::new(&[markout_row("window-1", start, 100.01, 125)], &snapshots);

    let dataset = build_path_risk_dataset(
        &fixture.markouts,
        &fixture.microstructure,
        &PathRiskDatasetConfig::default(),
    )
    .expect("build PathRisk dataset");

    assert_eq!(dataset.manifest.independent_windows, 1);
    assert_eq!(dataset.rows.len(), 2);
    assert!(!dataset.manifest.actionable);

    let phase_120 = dataset
        .rows
        .iter()
        .find(|row| row.phase == PathRiskPhase::Seconds120)
        .expect("120-second row");
    assert_eq!(phase_120.observation_id, "snapshot-120");
    assert!((phase_120.max_up_bps - 8.0).abs() < 1e-9);
    assert!((phase_120.max_down_bps - 5.0).abs() < 1e-9);
    assert_eq!(phase_120.max_up_offset_ms, 30_000);
    assert_eq!(phase_120.max_down_offset_ms, 90_000);
    assert_eq!(phase_120.path_points.last().unwrap().offset_ms, 480_000);

    let phase_180 = dataset
        .rows
        .iter()
        .find(|row| row.phase == PathRiskPhase::Seconds180)
        .expect("180-second row");
    assert_eq!(phase_180.observation_id, "snapshot-180");
    assert!((phase_180.max_up_bps - 1.0).abs() < 1e-9);
    assert!((phase_180.max_down_bps - 5.0).abs() < 1e-9);
    assert_eq!(phase_180.feature_names, dataset.manifest.feature_names);
    assert_eq!(
        phase_180.feature_values.len(),
        phase_180.feature_names.len()
    );

    let serialized = serde_json::to_string(&dataset).expect("serialize dataset");
    assert!(!serialized.contains("m2_z"));
    assert!(!serialized.contains("m3_distance"));
    assert!(!serialized.contains("joint_path"));
    assert!(!serialized.contains("up_probability"));
    assert!(!serialized.contains("down_probability"));
}

#[test]
fn rejects_stale_and_low_quality_entry_snapshots_by_phase() {
    let start = 1_800_100_600_000_i64;
    let fixture = Fixture::new(
        &[markout_row("window-quality", start, 100.0, 100)],
        &[
            microstructure_row("stale-120", start + 115_000, 100.0, "High", true),
            microstructure_row("low-180", start + 180_000, 100.0, "Medium", true),
            microstructure_row("path", start + 600_000, 100.0, "High", true),
        ],
    );

    let dataset = build_path_risk_dataset(
        &fixture.markouts,
        &fixture.microstructure,
        &PathRiskDatasetConfig::default(),
    )
    .expect("build PathRisk dataset");

    assert!(dataset.rows.is_empty());
    assert_eq!(dataset.manifest.rejection_counts["stale_snapshot"], 1);
    assert_eq!(
        dataset.manifest.rejection_counts["snapshot_not_high_quality"],
        1
    );
}

#[test]
fn rejects_incomplete_future_paths_instead_of_hiding_gaps() {
    let start = 1_800_101_200_000_i64;
    let fixture = Fixture::new(
        &[markout_row("window-gap", start, 100.0, 100)],
        &[
            microstructure_row("entry-120", start + 120_000, 100.0, "High", true),
            microstructure_row("entry-180", start + 180_000, 100.0, "High", true),
            microstructure_row("late-path", start + 590_000, 100.0, "High", true),
        ],
    );

    let dataset = build_path_risk_dataset(
        &fixture.markouts,
        &fixture.microstructure,
        &PathRiskDatasetConfig {
            max_path_gap_ms: 15_000,
            ..PathRiskDatasetConfig::default()
        },
    )
    .expect("build PathRisk dataset");

    assert!(dataset.rows.is_empty());
    assert_eq!(
        dataset.manifest.rejection_counts["path_gap_exceeds_limit"],
        2
    );
}

fn write_csv(path: &Path, header: &str, rows: &[String]) {
    let mut contents = String::from(header);
    contents.push('\n');
    for row in rows {
        contents.push_str(row);
        contents.push('\n');
    }
    fs::write(path, contents).expect("write fixture CSV");
}

fn markout_row(event: &str, window_start_ms: i64, settlement_price: f64, lag_ms: i64) -> String {
    let target_ms = window_start_ms + 600_000;
    let context = serde_json::json!({
        "schema_version": "ten_minute_pricing_context.v1",
        "base": {
            "window_start_ms": window_start_ms,
            "target_settlement_ms": target_ms,
            "strike_price": 100.0
        }
    });
    format!(
        "ten_minute_pricing_markout.v4,{event},{},{},{},AggTradeLast,{lag_ms},true,{settlement_price},{}",
        iso(window_start_ms + 100),
        iso(target_ms),
        iso(target_ms + lag_ms),
        csv_quote(&context.to_string())
    )
}

fn microstructure_row(
    observation_id: &str,
    sample_time_ms: i64,
    price: f64,
    confidence: &str,
    execution_grade: bool,
) -> String {
    format!(
        "microstructure.v3,{observation_id},{},periodic,{price},AggTradeLast,{confidence},{execution_grade},0.1,0.2,0.3,0.4,1.0,2.0,0.5,100,90",
        iso(sample_time_ms)
    )
}

fn iso(timestamp_ms: i64) -> String {
    Utc.timestamp_millis_opt(timestamp_ms)
        .single()
        .expect("valid timestamp")
        .to_rfc3339_opts(SecondsFormat::Millis, true)
}

fn csv_quote(value: &str) -> String {
    format!("\"{}\"", value.replace('"', "\"\""))
}
