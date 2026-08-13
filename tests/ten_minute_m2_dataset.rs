use std::{
    fs,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

use chrono::{SecondsFormat, TimeZone, Utc};
use trading_system::research::ten_minute_m2::{M2DatasetConfig, M2Phase, build_m2_dataset};

static NEXT_FIXTURE: AtomicU64 = AtomicU64::new(0);

struct Fixture {
    root: PathBuf,
    markouts: PathBuf,
    microstructure: PathBuf,
}

impl Fixture {
    fn new(markout_rows: &[String], microstructure_rows: &[String]) -> Self {
        let root = std::env::temp_dir().join(format!(
            "ten-minute-m2-dataset-{}-{}",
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

const MARKOUT_HEADER: &str = "schema_version,feature_version,protocol_hash,settlement_id,sample_id,event_cluster_id,sample_time,target_markout_time,actual_markout_time,settlement_price_source,lag_ms,timely,horizon_secs,entry_price,strike_price,settlement_price,up_win,outcome,up_result_r,pricing_ready,context_json";
const MICROSTRUCTURE_HEADER: &str = "schema_version,feature_version,run_id,observation_id,event_cluster_id,sample_id,sample_time,sample_type,price,price_source,data_confidence,execution_grade,price_change_60s_bps";

#[test]
fn builds_one_m2_and_m3_row_from_strictly_causal_snapshots() {
    let start = 1_800_000_000_000_i64;
    let fixture = Fixture::new(
        &[markout_row("event-1", start, 20.0, "WIN", true, 100)],
        &[
            microstructure_row("past-m2", start + 119_500, 100.20, 1.25, "High", true),
            microstructure_row("future-m2", start + 120_200, 99.00, -9.0, "High", true),
            microstructure_row("past-m3", start + 179_750, 100.40, 2.50, "High", true),
        ],
    );

    let dataset = build_m2_dataset(
        &fixture.markouts,
        &fixture.microstructure,
        &M2DatasetConfig::default(),
    )
    .expect("build dataset");

    assert_eq!(dataset.manifest.independent_events, 1);
    assert_eq!(dataset.rows.len(), 2);
    let m2 = dataset
        .rows
        .iter()
        .find(|row| row.phase == M2Phase::M2)
        .expect("M2 row");
    assert_eq!(m2.observation_id, "past-m2");
    assert_eq!(m2.observation_time_ms, start + 119_500);
    assert!((m2.distance_to_strike_bps - 20.0).abs() < 1e-9);
    assert!((m2.z_remaining - (20.0 / (20.0 * 0.8_f64.sqrt()))).abs() < 1e-9);
    assert_eq!(m2.price_change_60s_bps, Some(1.25));
    assert!(m2.actual_up);

    let serialized = serde_json::to_string(&dataset).expect("serialize dataset");
    assert!(!serialized.contains("polymarket"));
    assert!(!serialized.contains("active_leg_up_probability"));
}

#[test]
fn rejects_future_only_and_stale_phase_snapshots() {
    let start = 1_800_000_600_000_i64;
    let future = Fixture::new(
        &[markout_row("future", start, 20.0, "LOSS", true, 100)],
        &[microstructure_row(
            "after-m2",
            start + 180_001,
            99.9,
            -1.0,
            "High",
            true,
        )],
    );
    let future_dataset = build_m2_dataset(
        &future.markouts,
        &future.microstructure,
        &M2DatasetConfig::default(),
    )
    .expect("build future-only dataset");
    assert!(future_dataset.rows.is_empty());
    assert_eq!(
        future_dataset.manifest.rejection_counts["missing_causal_snapshot"],
        2
    );

    let stale = Fixture::new(
        &[markout_row("stale", start, 20.0, "LOSS", true, 100)],
        &[microstructure_row(
            "old",
            start + 115_000,
            99.9,
            -1.0,
            "High",
            true,
        )],
    );
    let stale_dataset = build_m2_dataset(
        &stale.markouts,
        &stale.microstructure,
        &M2DatasetConfig {
            max_snapshot_age_ms: 2_000,
            ..M2DatasetConfig::default()
        },
    )
    .expect("build stale dataset");
    assert!(stale_dataset.rows.is_empty());
    assert_eq!(stale_dataset.manifest.rejection_counts["stale_snapshot"], 2);
}

#[test]
fn rejects_invalid_volatility_instead_of_imputing_zero() {
    let start = 1_800_001_200_000_i64;
    for volatility in [0.0, -1.0, f64::NAN] {
        let fixture = Fixture::new(
            &[markout_row(
                "invalid-volatility",
                start,
                volatility,
                "WIN",
                true,
                100,
            )],
            &[microstructure_row(
                "m2",
                start + 120_000,
                100.1,
                0.5,
                "High",
                true,
            )],
        );
        let dataset = build_m2_dataset(
            &fixture.markouts,
            &fixture.microstructure,
            &M2DatasetConfig::default(),
        )
        .expect("build invalid-volatility dataset");
        assert!(dataset.rows.is_empty());
        assert_eq!(
            dataset.manifest.rejection_counts["invalid_m0_remaining_volatility"],
            1
        );
    }
}

#[test]
fn rejects_non_execution_grade_and_non_high_confidence_snapshots() {
    let start = 1_800_001_800_000_i64;
    let fixture = Fixture::new(
        &[markout_row("quality", start, 20.0, "WIN", true, 100)],
        &[
            microstructure_row("medium-m2", start + 120_000, 100.1, 0.5, "Medium", true),
            microstructure_row(
                "not-execution-m3",
                start + 180_000,
                100.2,
                0.6,
                "High",
                false,
            ),
        ],
    );

    let dataset = build_m2_dataset(
        &fixture.markouts,
        &fixture.microstructure,
        &M2DatasetConfig::default(),
    )
    .expect("build quality dataset");
    assert!(dataset.rows.is_empty());
    assert_eq!(
        dataset.manifest.rejection_counts["snapshot_not_high_quality"],
        2
    );
}

#[test]
fn deduplicates_events_and_counts_unscored_settlements() {
    let start = 1_800_002_400_000_i64;
    let fixture = Fixture::new(
        &[
            markout_row("duplicate", start, 20.0, "WIN", true, 100),
            markout_row("duplicate", start, 20.0, "WIN", true, 100),
            markout_row("flat", start + 600_000, 20.0, "FLAT", true, 100),
            markout_row("late", start + 1_200_000, 20.0, "LOSS", false, 5_000),
            markout_row("ambiguous", start + 1_800_000, 20.0, "UNKNOWN", true, 100),
        ],
        &[
            microstructure_row("m2", start + 120_000, 100.1, 0.5, "High", true),
            microstructure_row("m3", start + 180_000, 100.2, 0.6, "High", true),
        ],
    );

    let dataset = build_m2_dataset(
        &fixture.markouts,
        &fixture.microstructure,
        &M2DatasetConfig::default(),
    )
    .expect("build mixed dataset");

    assert_eq!(dataset.manifest.input_markout_rows, 5);
    assert_eq!(dataset.manifest.independent_events, 1);
    assert_eq!(dataset.manifest.duplicate_markout_rows, 1);
    assert_eq!(dataset.manifest.rejection_counts["flat_settlement"], 1);
    assert_eq!(dataset.manifest.rejection_counts["late_settlement"], 1);
    assert_eq!(dataset.manifest.rejection_counts["ambiguous_settlement"], 1);
    assert_eq!(dataset.rows.len(), 2);
}

#[test]
fn default_settlement_gate_matches_the_five_second_producer_contract() {
    let start = 1_800_003_000_000_i64;
    let fixture = Fixture::new(
        &[markout_row(
            "producer-timely",
            start,
            20.0,
            "WIN",
            true,
            1_289,
        )],
        &[
            microstructure_row("m2", start + 120_000, 100.1, 0.5, "High", true),
            microstructure_row("m3", start + 180_000, 100.2, 0.6, "High", true),
        ],
    );

    let default_dataset = build_m2_dataset(
        &fixture.markouts,
        &fixture.microstructure,
        &M2DatasetConfig::default(),
    )
    .expect("build default dataset");
    assert_eq!(default_dataset.manifest.independent_events, 1);
    assert_eq!(default_dataset.rows.len(), 2);
    assert_eq!(default_dataset.manifest.max_markout_lag_ms, 5_000);
    assert_eq!(default_dataset.manifest.max_snapshot_age_ms, 2_000);
    assert_eq!(default_dataset.manifest.max_m0_anchor_delay_ms, 10_000);

    let strict_dataset = build_m2_dataset(
        &fixture.markouts,
        &fixture.microstructure,
        &M2DatasetConfig {
            max_markout_lag_ms: 1_000,
            ..M2DatasetConfig::default()
        },
    )
    .expect("build strict dataset");
    assert!(strict_dataset.rows.is_empty());
    assert_eq!(
        strict_dataset.manifest.rejection_counts["late_settlement"],
        1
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

fn markout_row(
    event: &str,
    window_start_ms: i64,
    remaining_volatility_bps: f64,
    outcome: &str,
    timely: bool,
    lag_ms: i64,
) -> String {
    let target_ms = window_start_ms + 600_000;
    let settlement_price = if outcome == "WIN" { 101.0 } else { 99.0 };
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
            "remaining_volatility_bps": remaining_volatility_bps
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
    let context = csv_quote(&context.to_string());
    format!(
        "ten_minute_pricing_markout.v4,ten-minute-context-v4-anchor,protocol,settlement-{event},sample-{event},{event},{},{},{}{},AggTradeLast,{lag_ms},{timely},600,100.0,100.0,{settlement_price},{},{outcome},0.8,true,{context}",
        iso(window_start_ms + 100),
        iso(target_ms),
        iso(target_ms),
        "",
        outcome == "WIN"
    )
}

fn microstructure_row(
    observation_id: &str,
    sample_time_ms: i64,
    price: f64,
    price_change_60s_bps: f64,
    confidence: &str,
    execution_grade: bool,
) -> String {
    format!(
        "microstructure.v3,flow6w-depth-behavior-v2,run,{observation_id},micro-cluster,{observation_id},{},periodic,{price},AggTradeLast,{confidence},{execution_grade},{price_change_60s_bps}",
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
