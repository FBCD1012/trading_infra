use std::{
    fs,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
    time::{SystemTime, UNIX_EPOCH},
};

use trading_system::research::crowd_entry_joint_path::dataset::{
    JointFrameOutcomeV1, build_joint_frame_dataset,
};

const STATE_HEADER: &str = "run_id,observation_id,event_cluster_id,sample_time,sample_type,price,data_confidence,execution_grade,cvd_trend,cvd_delta_10s,cvd_delta_60s,flow_state,flow_decay_score,price_change_10s_bps,price_change_30s_bps,price_change_60s_bps,depth_pressure,orderbook_age_ms,missing_feeds,depth_behavior_observed_at_ms,depth_behavior_window_secs,depth_behavior_row_count,bid_pulling_count,ask_pulling_count,bid_refill_count,ask_refill_count,execute_count,cancel_qty_est,add_qty,execute_qty_est,max_churn_score,max_vacuum_score,bid_add_then_cancel_qty,ask_add_then_cancel_qty,bid_cancel_then_refill_qty,ask_cancel_then_refill_qty,bid_add_then_cancel_share,ask_add_then_cancel_share,bid_cancel_then_refill_share,ask_cancel_then_refill_share,rapid_execution,suspected_spoof_liquidity";
const MARKOUT_HEADER: &str = "observation_id,target_markout_time,horizon_sec,future_price,raw_markout_bps,volatility_60s_bps,markout_lag_ms,sample_type";
static FIXTURE_COUNTER: AtomicU64 = AtomicU64::new(0);

struct FixtureDir {
    path: PathBuf,
}

impl FixtureDir {
    fn new() -> Self {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "crowd-entry-joint-path-dataset-{}-{unique}-{}",
            std::process::id(),
            FIXTURE_COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&path).unwrap();
        Self { path }
    }

    fn write(&self, name: &str, contents: &str) -> PathBuf {
        let path = self.path.join(name);
        fs::write(&path, contents).unwrap();
        path
    }
}

impl Drop for FixtureDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn state_row(observation_id: &str, sample_time: &str, sample_type: &str, price: f64) -> String {
    format!(
        "run-1,{observation_id},cluster-{observation_id},{sample_time},{sample_type},{price:.2},High,true,Up,1.0,4.0,AbsorbedFlow,0.40,0.5,1.0,1.5,BuyStrengthening,75,,1786320005000,1,20,6,2,3,1,4,12.0,8.0,4.0,0.6,0.4,6.0,2.0,1.0,4.0,0.30,0.10,0.05,0.20,true,true"
    )
}

fn markout_row(observation_id: &str, future_price: f64) -> String {
    format!("{observation_id},2026-08-10T00:10:05Z,600,{future_price:.2},1.5,2.5,50,periodic")
}

fn markout_row_at(observation_id: &str, target_time: &str, future_price: f64) -> String {
    format!("{observation_id},{target_time},600,{future_price:.2},1.5,2.5,50,periodic")
}

fn write_fixture(
    directory: &FixtureDir,
    state_rows: &[String],
    markout_rows: &[String],
) -> (PathBuf, PathBuf) {
    let states = format!("{STATE_HEADER}\n{}\n", state_rows.join("\n"));
    let markouts = format!("{MARKOUT_HEADER}\n{}\n", markout_rows.join("\n"));
    (
        directory.write("states.csv", &states),
        directory.write("markouts.csv", &markouts),
    )
}

#[test]
fn keeps_only_one_periodic_frame_per_five_second_slot() {
    let directory = FixtureDir::new();
    let (states, markouts) = write_fixture(
        &directory,
        &[
            state_row("obs-0", "2026-08-10T00:00:00Z", "periodic", 100.0),
            state_row("obs-5", "2026-08-10T00:00:05Z", "periodic", 101.0),
            state_row(
                "obs-5-duplicate",
                "2026-08-10T00:00:05.500Z",
                "periodic",
                150.0,
            ),
            state_row("obs-event", "2026-08-10T00:00:07Z", "event", 160.0),
            state_row("obs-10", "2026-08-10T00:00:10Z", "periodic", 102.0),
        ],
        &[
            markout_row("obs-5", 103.0),
            markout_row_at("obs-10", "2026-08-10T00:10:10Z", 104.0),
        ],
    );

    let dataset = build_joint_frame_dataset(&states, &markouts).unwrap();

    assert_eq!(
        dataset
            .samples
            .iter()
            .map(|sample| sample.observation_id.as_str())
            .collect::<Vec<_>>(),
        vec!["obs-5", "obs-10"]
    );
    assert_eq!(dataset.summary.duplicate_state_rows, 1);
    assert_eq!(dataset.summary.non_periodic_state_rows, 1);
}

#[test]
fn breaks_sequences_at_restart_or_time_gap() {
    let directory = FixtureDir::new();
    let (states, markouts) = write_fixture(
        &directory,
        &[
            state_row("obs-0", "2026-08-10T00:00:00Z", "periodic", 100.0),
            state_row("obs-5", "2026-08-10T00:00:05Z", "periodic", 101.0),
            state_row("obs-25", "2026-08-10T00:00:25Z", "periodic", 102.0),
            state_row("obs-30", "2026-08-10T00:00:30Z", "periodic", 103.0),
        ],
        &[
            markout_row("obs-5", 104.0),
            markout_row_at("obs-30", "2026-08-10T00:10:30Z", 105.0),
        ],
    );

    let dataset = build_joint_frame_dataset(&states, &markouts).unwrap();

    assert_eq!(dataset.samples.len(), 2);
    assert_ne!(
        dataset.samples[0].frame.sequence_id,
        dataset.samples[1].frame.sequence_id
    );
    assert_eq!(dataset.samples[0].frame.frame_index, 1);
    assert_eq!(dataset.samples[1].frame.frame_index, 1);
    assert_eq!(dataset.summary.broken_sequences, 1);
}

#[test]
fn joins_ten_minute_target_by_exact_observation_id() {
    let directory = FixtureDir::new();
    let (states, markouts) = write_fixture(
        &directory,
        &[
            state_row("obs-0", "2026-08-10T00:00:00Z", "periodic", 100.0),
            state_row("obs-5", "2026-08-10T00:00:05Z", "periodic", 101.0),
        ],
        &[
            markout_row("different-observation", 50.0),
            markout_row("obs-5", 103.0),
        ],
    );

    let dataset = build_joint_frame_dataset(&states, &markouts).unwrap();

    assert_eq!(dataset.samples.len(), 1);
    assert_eq!(dataset.samples[0].target.future_price, 103.0);
    assert_eq!(dataset.samples[0].target.outcome, JointFrameOutcomeV1::Up);
}

#[test]
fn canonical_target_normalizes_legacy_whole_second_timestamp_for_same_observation() {
    let directory = FixtureDir::new();
    let signal_time = "2026-08-10T00:00:05.341Z";
    let (states, markouts) = write_fixture(
        &directory,
        &[
            state_row("obs-0", "2026-08-10T00:00:00.341Z", "periodic", 100.0),
            state_row("obs-5-341", signal_time, "periodic", 101.0),
        ],
        &[markout_row_at("obs-5-341", "2026-08-10T00:10:05Z", 103.0)],
    );

    let dataset = build_joint_frame_dataset(&states, &markouts).unwrap();

    assert_eq!(dataset.samples.len(), 1);
    assert_eq!(
        dataset.samples[0].target.target_ts_ms,
        dataset.samples[0].frame.end_ts_ms + 600_000
    );
    assert_eq!(dataset.summary.misaligned_target_rows, 0);
}

#[test]
fn compact_fractional_markout_timestamp_is_accepted() {
    let directory = FixtureDir::new();
    let (states, markouts) = write_fixture(
        &directory,
        &[
            state_row("obs-0", "2026-08-10T20:23:02.258Z", "periodic", 100.0),
            state_row("obs-5", "2026-08-10T20:23:07.258Z", "periodic", 101.0),
        ],
        &[markout_row_at("obs-5", "20260810T203307.258Z", 103.0)],
    );

    let dataset = build_joint_frame_dataset(&states, &markouts).unwrap();

    assert_eq!(dataset.samples.len(), 1);
    assert_eq!(dataset.summary.invalid_markout_rows, 0);
}

#[test]
fn canonical_target_rejects_same_observation_when_target_is_over_one_second_away() {
    let directory = FixtureDir::new();
    let (states, markouts) = write_fixture(
        &directory,
        &[
            state_row("obs-0", "2026-08-10T00:00:00Z", "periodic", 100.0),
            state_row("obs-5", "2026-08-10T00:00:05Z", "periodic", 101.0),
        ],
        &[markout_row_at("obs-5", "2026-08-10T00:10:06.001Z", 103.0)],
    );

    let dataset = build_joint_frame_dataset(&states, &markouts).unwrap();

    assert!(dataset.samples.is_empty());
    assert_eq!(dataset.summary.misaligned_target_rows, 1);
}

#[test]
fn unavailable_historical_quantities_remain_missing_instead_of_zero() {
    let directory = FixtureDir::new();
    let (states, markouts) = write_fixture(
        &directory,
        &[
            state_row("obs-0", "2026-08-10T00:00:00Z", "periodic", 100.0),
            state_row("obs-5", "2026-08-10T00:00:05Z", "periodic", 101.0),
        ],
        &[markout_row("obs-5", 103.0)],
    );

    let dataset = build_joint_frame_dataset(&states, &markouts).unwrap();
    let sample = &dataset.samples[0];

    assert_eq!(sample.frame.aggressive_buy_qty, None);
    assert_eq!(sample.frame.aggressive_sell_qty, None);
    assert_eq!(sample.frame.trade_qty, None);
    assert_eq!(sample.frame.flow_imbalance, None);
    assert_eq!(sample.frame.bid_depth_near, None);
    assert_eq!(sample.frame.ask_depth_near, None);
    assert_eq!(sample.frame.spread_bps, None);
    assert_eq!(sample.frame.open_interest, None);
    assert_eq!(sample.frame.liquidation_buy_qty, None);
    let depth = sample.frame.depth_behavior.as_ref().unwrap();
    assert!((depth.bid_pulling_share - 0.3).abs() < 1e-12);
    assert!((depth.bid_add_then_cancel_share - 0.30).abs() < 1e-12);
    assert!((depth.ask_add_then_cancel_share - 0.10).abs() < 1e-12);
    assert!((depth.bid_cancel_then_refill_share - 0.05).abs() < 1e-12);
    assert!((depth.ask_cancel_then_refill_share - 0.20).abs() < 1e-12);
    assert!(depth.rapid_execution);
    assert!(depth.suspected_spoof_liquidity);
    assert_eq!(sample.frame.flow_state, "AbsorbedFlow");
    assert_eq!(sample.feature_cutoff_ms(), sample.frame.end_ts_ms);
}

#[test]
fn missing_sample_time_volatility_is_excluded_without_aborting_dataset() {
    let directory = FixtureDir::new();
    let (states, markouts) = write_fixture(
        &directory,
        &[
            state_row("obs-0", "2026-08-10T00:00:00Z", "periodic", 100.0),
            state_row("obs-5", "2026-08-10T00:00:05Z", "periodic", 101.0),
        ],
        &["obs-5,2026-08-10T00:10:05Z,600,103.00,1.5,,50,periodic".to_owned()],
    );

    let dataset = build_joint_frame_dataset(&states, &markouts).unwrap();

    assert!(dataset.samples.is_empty());
    assert_eq!(dataset.summary.invalid_markout_rows, 1);
}

#[test]
fn legacy_files_are_rejected_without_depth_behavior() {
    let directory = FixtureDir::new();
    let legacy_header = STATE_HEADER
        .split(",depth_behavior_observed_at_ms")
        .next()
        .unwrap();
    let legacy_rows = [
        state_row("obs-0", "2026-08-10T00:00:00Z", "periodic", 100.0),
        state_row("obs-5", "2026-08-10T00:00:05Z", "periodic", 101.0),
    ]
    .into_iter()
    .map(|row| row.split(',').take(19).collect::<Vec<_>>().join(","))
    .collect::<Vec<_>>()
    .join("\n");
    let states = directory.write(
        "legacy-states.csv",
        &format!("{legacy_header}\n{legacy_rows}\n"),
    );
    let markouts = directory.write(
        "legacy-markouts.csv",
        &format!("{MARKOUT_HEADER}\n{}\n", markout_row("obs-5", 103.0)),
    );

    let dataset = build_joint_frame_dataset(states, markouts).unwrap();

    assert!(dataset.summary.input_state_rows > 0);
    assert!(dataset.summary.input_markout_rows > 0);
    assert_eq!(dataset.summary.kept_frames, 0);
    assert!(dataset.summary.missing_depth_behavior_rows > 0);
}

#[test]
fn fixture_paths_are_local_and_do_not_require_repository_logs() {
    let directory = FixtureDir::new();
    let path = directory.write("fixture.txt", "ok");

    assert!(Path::new(&path).starts_with(std::env::temp_dir()));
}
