use std::path::PathBuf;

use trading_system::{
    alpha::{
        TenMinuteCrossMarketFeaturesV1, TenMinuteOrderBookFeaturesV1, TenMinutePricingContextV1,
    },
    research::{
        ten_minute_m0_dataset::{
            M0CoreRowV1, M0CoreSqliteSnapshotV1, M0DatasetArtifactsInputV1,
            M0DatasetQualityConfigV1, M0ReconciliationV1, M0SqliteHighWaterV1,
            audit_feature_eligibility, core_feature_observations, write_m0_dataset_artifacts,
        },
        ten_minute_m0_lead5m::{Lead5mDatasetBuildConfigV1, build_lead5m_dataset},
        ten_minute_m0_lead5m_oos::{Lead5mFutureRequirementsV1, initialize_lead5m_future_oos},
    },
    types::TenMinuteBaseFeaturesV1,
};

const BASE_MS: i64 = 1_800_000_000_000;
const PROTOCOL_VERSION: &str = "poly-two-leg-time-v1";
const FEATURE_VERSION: &str = "poly-two-leg-context-v3-anchor";

struct FixtureDir(PathBuf);

impl FixtureDir {
    fn new(name: &str) -> Self {
        Self(std::env::temp_dir().join(format!(
            "trading-system-lead5m-future-{}-{}-{name}",
            std::process::id(),
            chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default()
        )))
    }
}

impl Drop for FixtureDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn core_row(index: usize) -> M0CoreRowV1 {
    let window_start_ms = BASE_MS + index as i64 * 600_000;
    let sample_time_ms = window_start_ms + 1_000;
    let target_ms = window_start_ms + 600_000;
    let mut base = TenMinuteBaseFeaturesV1::default();
    base.generated_at_ms = sample_time_ms;
    base.ready = true;
    base.blockers.clear();
    base.window_start_ms = window_start_ms;
    base.target_settlement_ms = target_ms;
    base.current_price = Some(65_000.0 + index as f64);
    base.strike_price = Some(65_000.0);
    base.remaining_secs = 599;
    base.remaining_volatility_bps = Some(5.0 + index as f64 * 5.0);
    base.z_to_strike = Some(index as f64 / 10.0);
    let mut order_book = TenMinuteOrderBookFeaturesV1::default();
    order_book.generated_at_ms = sample_time_ms;
    order_book.ready = true;
    order_book.execution_grade = true;
    order_book.blockers.clear();
    let actual_up = f64::from(index % 2 == 0);
    M0CoreRowV1 {
        schema_version: "ten_minute_m0_core.v1".into(),
        settlement_id: format!("settlement-{index}"),
        event_cluster_id: format!("event-{index}"),
        sample_id: format!("core-sample-{index}"),
        window_start_ms,
        sample_time_ms,
        target_ms,
        evidence_ts_ms: target_ms + 100,
        settlement_lag_ms: 100,
        settlement_source: "AggTradeLast".into(),
        entry_price: 65_000.0,
        strike_price: 65_000.0,
        settlement_price: if actual_up == 1.0 { 65_001.0 } else { 64_999.0 },
        actual_up,
        flat: false,
        raw_structural_up_probability: 0.42 + index as f64 / 100.0,
        feature_version: "ten-minute-context-v4-anchor".into(),
        protocol_hash: "fixture-protocol".into(),
        feature_context: TenMinutePricingContextV1 {
            schema_version: "ten_minute_pricing_context.v1".into(),
            generated_at_ms: sample_time_ms,
            base,
            order_book,
            cross_market: TenMinuteCrossMarketFeaturesV1::default(),
        },
    }
}

fn build_reference(root: &FixtureDir) -> (PathBuf, PathBuf, i64) {
    let core = (0..9).map(core_row).collect::<Vec<_>>();
    let observations = core_feature_observations(&core).expect("feature observations");
    let feature_audit =
        audit_feature_eligibility(&observations[..5], &M0DatasetQualityConfigV1::default())
            .expect("feature audit");
    let core_result = write_m0_dataset_artifacts(
        &root.0.join("core"),
        &M0DatasetArtifactsInputV1 {
            dataset_id: "canonical-core".into(),
            core_snapshot: M0CoreSqliteSnapshotV1 {
                cutoff_ms: core.last().unwrap().target_ms + 10_000,
                high_water: M0SqliteHighWaterV1 {
                    task_rowid: core.len() as i64,
                    evidence_rowid: core.len() as i64,
                    result_rowid: core.len() as i64,
                },
                accepted: core.clone(),
                rejected: Vec::new(),
            },
            microstructure: Vec::new(),
            feature_audit,
            reconciliation: M0ReconciliationV1 {
                matched: core.len(),
                ..Default::default()
            },
        },
    )
    .expect("core dataset");

    let poly_path = root.0.join("poly/poly.csv");
    std::fs::create_dir_all(poly_path.parent().unwrap()).unwrap();
    let mut csv = String::from(
        "schema_version,settlement_price_source,settlement_price_protocol,sample_id,event_cluster_id,sample_phase,sample_time,target_markout_time,timely,up_win,outcome,up_result_r,active_leg_up_probability,active_leg_quote_age_ms,active_leg_spread,probability_change_10s,probability_change_30s,binance_raw_up_probability,remaining_volatility_bps,protocol_version,feature_version\n",
    );
    for (index, row) in core.iter().enumerate() {
        let up = row.actual_up == 1.0;
        csv.push_str(&format!(
            "poly_two_leg_markout.v3,AggTradeLast,first-post-boundary-agg-trade.v1,poly-{index},{},M0,{},{},true,{up},{},{},{},100,0.02,0.01,0.02,{},{},{PROTOCOL_VERSION},{FEATURE_VERSION}\n",
            row.event_cluster_id,
            row.sample_time_ms,
            row.target_ms,
            if up { "WIN" } else { "LOSS" },
            if up { 0.8 } else { -1.0 },
            if up { 0.78 } else { 0.22 },
            row.raw_structural_up_probability,
            row.feature_context.base.remaining_volatility_bps.unwrap(),
        ));
    }
    std::fs::write(&poly_path, csv).unwrap();

    let result = build_lead5m_dataset(
        &core_result.output_dir,
        &poly_path,
        &root.0.join("lead"),
        &Lead5mDatasetBuildConfigV1 {
            dataset_id: "lead5m-reference".into(),
            max_capture_delay_ms: 2_000,
            max_quote_age_ms: 2_000,
        },
    )
    .expect("Lead5m reference dataset");
    (
        result.output_dir,
        poly_path,
        result.manifest.poly_source_cutoff_ms,
    )
}

fn requirements() -> Lead5mFutureRequirementsV1 {
    Lead5mFutureRequirementsV1 {
        min_future_events: 240,
        min_future_span_hours: 48,
        min_events_per_session: 50,
        min_events_per_volatility_bucket: 50,
        min_high_confidence_events: 50,
        min_auc: 0.55,
        max_ece: 0.04,
        min_calibration_slope: 0.80,
        max_calibration_slope: 1.20,
        max_abs_calibration_intercept: 0.15,
        max_high_confidence_wrong_rate: 0.10,
        min_slice_events: 30,
        max_slice_brier_regression: 0.02,
        bootstrap_iterations: 2_000,
        bootstrap_seed: 7_731_005,
    }
}

#[test]
fn initialization_freezes_reference_identity_and_uses_no_historical_outcome() {
    let root = FixtureDir::new("identity");
    let (reference, poly, cutoff_ms) = build_reference(&root);
    let output = root.0.join("future-oos");
    let frozen_at_ms = cutoff_ms + 60_000;

    let state = initialize_lead5m_future_oos(
        &reference,
        &poly,
        &output,
        frozen_at_ms,
        0.05,
        &requirements(),
    )
    .expect("initialize future OOS");

    assert_eq!(state.identity.reference_dataset_id, "lead5m-reference");
    assert!(
        state
            .identity
            .reference_manifest_sha256
            .starts_with("sha256:")
    );
    assert!(!state.identity.core_csv_sha256.is_empty());
    assert_eq!(state.identity.reference_poly_source_cutoff_ms, cutoff_ms);
    assert_eq!(state.identity.frozen_at_ms, frozen_at_ms);
    assert_eq!(state.identity.horizon_ms, 600_000);
    assert_eq!(state.identity.max_capture_delay_ms, 2_000);
    assert_eq!(state.identity.max_quote_age_ms, 2_000);
    assert_eq!(state.identity.max_spread, 0.05);
    assert_eq!(state.identity.settlement_price_source, "AggTradeLast");
    assert_eq!(
        state.identity.settlement_price_protocol,
        "first-post-boundary-agg-trade.v1"
    );
    assert_eq!(state.identity.protocol_version, PROTOCOL_VERSION);
    assert_eq!(state.identity.feature_version, FEATURE_VERSION);
    assert_eq!(state.identity.fixed_half_probability, 0.5);
    assert!((state.identity.frozen_training_rate - 0.6).abs() < 1e-12);
    assert!(state.identity.volatility_low_upper_bps < state.identity.volatility_mid_upper_bps);
    assert_eq!(state.identity.requirements, requirements());
    assert!(state.consumed_event_ids.is_empty());
    assert!(state.rejection_counts.is_empty());

    let report: serde_json::Value = serde_json::from_slice(
        &std::fs::read(output.join("lead5m_future_oos_report_v1.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(report["readiness"], "waiting_future_samples");
    assert_eq!(report["admitted_events"], 0);
    assert!(!output.join("lead5m_future_oos_events_v1.csv").exists());
}

#[test]
fn initialization_rejects_a_freeze_clock_before_the_reference_cutoff() {
    let root = FixtureDir::new("early-freeze");
    let (reference, poly, cutoff_ms) = build_reference(&root);

    let error = initialize_lead5m_future_oos(
        &reference,
        &poly,
        &root.0.join("future-oos"),
        cutoff_ms - 1,
        0.05,
        &requirements(),
    )
    .unwrap_err();

    assert!(error.to_string().contains("reference cutoff"));
}

#[test]
fn changed_identity_cannot_reopen_an_existing_state() {
    let root = FixtureDir::new("immutable");
    let (reference, poly, cutoff_ms) = build_reference(&root);
    let output = root.0.join("future-oos");
    let frozen_at_ms = cutoff_ms + 60_000;
    initialize_lead5m_future_oos(
        &reference,
        &poly,
        &output,
        frozen_at_ms,
        0.05,
        &requirements(),
    )
    .unwrap();
    let state_path = output.join("lead5m_future_oos_state_v1.json");
    let before = std::fs::read(&state_path).unwrap();

    let error = initialize_lead5m_future_oos(
        &reference,
        &poly,
        &output,
        frozen_at_ms,
        0.06,
        &requirements(),
    )
    .unwrap_err();

    assert!(error.to_string().contains("different frozen identity"));
    assert_eq!(std::fs::read(state_path).unwrap(), before);
}
