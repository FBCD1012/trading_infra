use std::path::PathBuf;

use trading_system::{
    alpha::{
        TenMinuteCrossMarketFeaturesV1, TenMinuteOrderBookFeaturesV1, TenMinutePricingContextV1,
    },
    research::{
        poly_two_leg_report::PolyTwoLegReportRow,
        ten_minute_m0_dataset::{
            M0CoreRowV1, M0CoreSqliteSnapshotV1, M0DatasetArtifactsInputV1,
            M0DatasetQualityConfigV1, M0ReconciliationV1, M0SqliteHighWaterV1,
            audit_feature_eligibility, core_feature_observations, write_m0_dataset_artifacts,
        },
        ten_minute_m0_lead5m::{Lead5mDatasetBuildConfigV1, build_lead5m_dataset},
        ten_minute_m0_lead5m_oos::{
            Lead5mFutureEventV1, Lead5mFutureIdentityV1, Lead5mFutureReadinessV1,
            Lead5mFutureRejectionReasonV1, Lead5mFutureRequirementsV1, Lead5mFutureSessionV1,
            Lead5mFutureVolatilityBucketV1, admit_future_row, build_lead5m_future_report,
            initialize_lead5m_future_oos, load_lead5m_future_report, load_lead5m_future_state,
            update_lead5m_future_oos,
        },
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

fn future_identity(root: &FixtureDir) -> Lead5mFutureIdentityV1 {
    let (reference, poly, cutoff_ms) = build_reference(root);
    initialize_lead5m_future_oos(
        &reference,
        &poly,
        &root.0.join("future-oos"),
        cutoff_ms + 60_000,
        0.05,
        &requirements(),
    )
    .expect("initialize future identity")
    .identity
}

fn valid_future_row(identity: &Lead5mFutureIdentityV1) -> PolyTwoLegReportRow {
    let window_start_ms =
        (identity.frozen_at_ms.div_euclid(identity.horizon_ms) + 1) * identity.horizon_ms;
    let mut row = PolyTwoLegReportRow::from_complete_event(
        "source-event-a",
        "M0",
        window_start_ms + 1_000,
        true,
        0.61,
        0.54,
        0.58,
    );
    row.window_start_ms = window_start_ms;
    row.target_markout_ms = window_start_ms + identity.horizon_ms;
    row.active_leg_quote_age_ms = Some(100);
    row.active_leg_spread = Some(0.02);
    row.remaining_volatility_bps = Some(identity.volatility_low_upper_bps);
    row.protocol_version = identity.protocol_version.clone();
    row.feature_version = identity.feature_version.clone();
    row
}

fn append_source_row(path: &std::path::Path, row: &PolyTwoLegReportRow) {
    use std::io::Write;

    let mut file = std::fs::OpenOptions::new()
        .append(true)
        .open(path)
        .expect("open Poly source for append");
    writeln!(
        file,
        "{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{}",
        row.schema_version,
        row.settlement_price_source,
        row.settlement_price_protocol,
        row.sample_id,
        row.event_cluster_id,
        row.sample_phase,
        row.sample_time_ms,
        row.target_markout_ms,
        row.timely,
        row.up_win,
        row.outcome,
        row.up_result_r,
        row.active_leg_up_probability.unwrap_or_default(),
        row.active_leg_quote_age_ms.unwrap_or_default(),
        row.active_leg_spread.unwrap_or_default(),
        row.probability_change_10s.unwrap_or_default(),
        row.probability_change_30s.unwrap_or_default(),
        row.binance_raw_up_probability.unwrap_or_default(),
        row.remaining_volatility_bps.unwrap_or_default(),
        row.protocol_version,
        row.feature_version,
    )
    .unwrap();
    file.sync_all().unwrap();
}

fn initialize_runtime(
    root: &FixtureDir,
) -> (
    PathBuf,
    PathBuf,
    trading_system::research::ten_minute_m0_lead5m_oos::Lead5mFutureStateV1,
) {
    let (reference, poly, cutoff_ms) = build_reference(root);
    let output = root.0.join("future-oos");
    let state = initialize_lead5m_future_oos(
        &reference,
        &poly,
        &output,
        cutoff_ms + 60_000,
        0.05,
        &requirements(),
    )
    .expect("initialize future runtime");
    (poly, output, state)
}

fn synthetic_quality_events(
    identity: &Lead5mFutureIdentityV1,
    count: usize,
) -> Vec<Lead5mFutureEventV1> {
    let first_window =
        (identity.frozen_at_ms.div_euclid(identity.horizon_ms) + 1) * identity.horizon_ms;
    (0..count)
        .map(|index| {
            let window_start_ms = first_window + index as i64 * identity.horizon_ms;
            let target_ms = window_start_ms + identity.horizon_ms;
            let high = index % 2 == 0;
            let calibration_group = (index / 2) % 10;
            let actual_up = if high {
                f64::from(calibration_group != 0)
            } else {
                f64::from(calibration_group == 0)
            };
            let (remaining_volatility_bps, volatility_bucket) = match index % 3 {
                0 => (
                    identity.volatility_low_upper_bps,
                    Lead5mFutureVolatilityBucketV1::Low,
                ),
                1 => (
                    (identity.volatility_low_upper_bps + identity.volatility_mid_upper_bps) / 2.0,
                    Lead5mFutureVolatilityBucketV1::Mid,
                ),
                _ => (
                    identity.volatility_mid_upper_bps + 1.0,
                    Lead5mFutureVolatilityBucketV1::High,
                ),
            };
            let session = match target_ms.div_euclid(3_600_000).rem_euclid(24) {
                0..=7 => Lead5mFutureSessionV1::Asia,
                8..=15 => Lead5mFutureSessionV1::Europe,
                _ => Lead5mFutureSessionV1::Us,
            };
            Lead5mFutureEventV1 {
                schema_version: "ten_minute_m0_lead5m_future_event.v1".into(),
                canonical_event_id: format!("{window_start_ms}:{target_ms}"),
                source_sample_id: format!("future-sample-{index}"),
                source_event_cluster_id: format!("future-event-{index}"),
                window_start_ms,
                sample_time_ms: window_start_ms + 1_000,
                quote_event_time_ms: window_start_ms + 900,
                target_ms,
                actual_up,
                active_leg_up_probability: if high { 0.9 } else { 0.1 },
                raw_structural_up_probability: 0.52,
                frozen_training_rate: identity.frozen_training_rate,
                active_leg_quote_age_ms: 100,
                active_leg_spread: 0.02,
                remaining_volatility_bps,
                session,
                volatility_bucket,
                settlement_price_protocol: identity.settlement_price_protocol.clone(),
                protocol_version: identity.protocol_version.clone(),
                feature_version: identity.feature_version.clone(),
            }
        })
        .collect()
}

#[test]
fn one_hour_block_bootstrap_is_deterministic_and_resamples_hours() {
    let root = FixtureDir::new("bootstrap");
    let identity = future_identity(&root);
    let events = synthetic_quality_events(&identity, 300);

    let first = build_lead5m_future_report(&identity, &events);
    let second = build_lead5m_future_report(&identity, &events);

    assert_eq!(first.bootstrap, second.bootstrap);
    assert!(first.bootstrap.hour_blocks >= 49);
    assert!(first.bootstrap.hour_blocks < events.len());
    assert!(first.bootstrap.auc.as_ref().unwrap().lower > 0.5);
    assert!(first.bootstrap.brier_improvement["fixed_half"].lower > 0.0);
}

#[test]
fn auc_without_probability_improvement_remains_accumulating() {
    let root = FixtureDir::new("auc-only");
    let identity = future_identity(&root);
    let mut events = synthetic_quality_events(&identity, 120);
    for (index, event) in events.iter_mut().enumerate() {
        let ranks_up = index % 5 < 3;
        event.active_leg_up_probability = if ranks_up { 0.99 } else { 0.01 };
        event.actual_up = f64::from(index % 5 < 3);
        if index % 10 < 3 {
            event.actual_up = 1.0 - event.actual_up;
        }
    }

    let report = build_lead5m_future_report(&identity, &events);

    assert!(report.active_quote.auc.unwrap() >= identity.requirements.min_auc);
    assert!(report.active_quote.brier >= report.fixed_half.brier);
    assert_eq!(report.readiness, Lead5mFutureReadinessV1::Accumulating);
    assert!(
        report
            .blockers
            .contains(&"active_quote_brier_not_better_than_fixed_half".to_string())
    );
}

#[test]
fn every_quality_and_coverage_gate_is_required_for_signal_pass() {
    let root = FixtureDir::new("all-gates");
    let identity = future_identity(&root);
    let events = synthetic_quality_events(&identity, 300);

    let passed = build_lead5m_future_report(&identity, &events);
    assert_eq!(
        passed.readiness,
        Lead5mFutureReadinessV1::RankingSignalPassed
    );
    assert!(passed.blockers.is_empty());

    let without_us = events
        .iter()
        .filter(|event| event.session != Lead5mFutureSessionV1::Us)
        .cloned()
        .collect::<Vec<_>>();
    let missing_session = build_lead5m_future_report(&identity, &without_us);
    assert_ne!(
        missing_session.readiness,
        Lead5mFutureReadinessV1::RankingSignalPassed
    );
    assert!(
        missing_session
            .blockers
            .iter()
            .any(|blocker| blocker.starts_with("session:us_events<"))
    );

    let without_high_volatility = events
        .iter()
        .filter(|event| event.volatility_bucket != Lead5mFutureVolatilityBucketV1::High)
        .cloned()
        .collect::<Vec<_>>();
    let missing_volatility = build_lead5m_future_report(&identity, &without_high_volatility);
    assert!(
        missing_volatility
            .blockers
            .iter()
            .any(|blocker| blocker.starts_with("volatility:high_events<"))
    );
}

#[test]
fn completed_bad_cohort_becomes_signal_failed() {
    let root = FixtureDir::new("failed-cohort");
    let identity = future_identity(&root);
    let mut events = synthetic_quality_events(&identity, 300);
    for event in &mut events {
        event.active_leg_up_probability = 1.0 - event.active_leg_up_probability;
    }

    let report = build_lead5m_future_report(&identity, &events);

    assert_eq!(report.readiness, Lead5mFutureReadinessV1::SignalFailed);
    assert!(
        report
            .blockers
            .contains(&"active_quote_brier_not_better_than_fixed_half".to_string())
    );
}

#[test]
fn repeated_update_scores_each_event_exactly_once() {
    let root = FixtureDir::new("repeat-update");
    let (poly, output, state) = initialize_runtime(&root);
    append_source_row(&poly, &valid_future_row(&state.identity));

    let first = update_lead5m_future_oos(&poly, &output).expect("first update");
    let second = update_lead5m_future_oos(&poly, &output).expect("second update");

    assert_eq!(first.new_events, 1);
    assert_eq!(first.total_events, 1);
    assert_eq!(second.new_events, 0);
    assert_eq!(second.total_events, 1);
    let events = std::fs::read_to_string(output.join("lead5m_future_oos_events_v1.csv"))
        .expect("events CSV");
    let event = first.state.consumed_event_ids.iter().next().unwrap();
    let fields = trading_infra::storage::csv::parse_line(events.lines().nth(1).unwrap());
    assert_eq!(fields.len(), 21);
    assert_eq!(fields[1], *event);
    assert_eq!(
        events.lines().next().unwrap(),
        "schema_version,canonical_event_id,event_sha256,source_sample_id,source_event_cluster_id,window_start_ms,sample_time_ms,quote_event_time_ms,target_ms,actual_up,active_leg_up_probability,raw_structural_up_probability,frozen_training_rate,active_leg_quote_age_ms,active_leg_spread,remaining_volatility_bps,session,volatility_bucket,settlement_price_protocol,protocol_version,feature_version"
    );
    assert!(events.ends_with('\n'));

    let lock_path = output.join("lead5m_future_oos_state_v1.lock");
    let _lock =
        trading_infra::process_lock::AdvisoryFileLock::acquire(&lock_path, "fixture lock conflict")
            .unwrap();
    let error = update_lead5m_future_oos(&poly, &output).unwrap_err();
    assert!(
        error
            .to_string()
            .contains("Lead5m future OOS updater is already locked")
    );
}

#[test]
fn crash_after_event_append_recovers_without_duplicate() {
    let root = FixtureDir::new("crash-recovery");
    let (poly, output, initial_state) = initialize_runtime(&root);
    append_source_row(&poly, &valid_future_row(&initial_state.identity));
    update_lead5m_future_oos(&poly, &output).expect("append event");
    std::fs::write(
        output.join("lead5m_future_oos_state_v1.json"),
        format!(
            "{}\n",
            serde_json::to_string_pretty(&initial_state).unwrap()
        ),
    )
    .expect("simulate stale state after crash");

    let recovered = update_lead5m_future_oos(&poly, &output).expect("recover update");

    assert_eq!(recovered.recovered_events, 1);
    assert_eq!(recovered.new_events, 0);
    assert_eq!(recovered.total_events, 1);
    let events = std::fs::read_to_string(output.join("lead5m_future_oos_events_v1.csv")).unwrap();
    assert_eq!(events.lines().count(), 2);
}

#[test]
fn conflicting_duplicate_fails_without_replacing_state() {
    let root = FixtureDir::new("duplicate-conflict");
    let (poly, output, state) = initialize_runtime(&root);
    let row = valid_future_row(&state.identity);
    append_source_row(&poly, &row);
    update_lead5m_future_oos(&poly, &output).expect("first update");
    let state_path = output.join("lead5m_future_oos_state_v1.json");
    let events_path = output.join("lead5m_future_oos_events_v1.csv");
    let state_before = std::fs::read(&state_path).unwrap();
    let events_before = std::fs::read(&events_path).unwrap();
    let mut conflicting = row;
    conflicting.active_leg_up_probability = Some(0.91);
    append_source_row(&poly, &conflicting);

    let error = update_lead5m_future_oos(&poly, &output).unwrap_err();

    assert!(error.to_string().contains("conflicting duplicate"));
    assert_eq!(std::fs::read(state_path).unwrap(), state_before);
    assert_eq!(std::fs::read(events_path).unwrap(), events_before);
}

#[test]
fn active_and_rotated_sources_do_not_double_count() {
    let root = FixtureDir::new("rotated-source");
    let (poly, output, state) = initialize_runtime(&root);
    let active_row = valid_future_row(&state.identity);
    append_source_row(&poly, &active_row);
    let archive = poly.with_file_name(format!("{}.1", poly.file_name().unwrap().to_string_lossy()));
    std::fs::write(
        &archive,
        std::fs::read_to_string(&poly)
            .unwrap()
            .lines()
            .next()
            .unwrap()
            .to_string()
            + "\n",
    )
    .unwrap();
    let mut rotated_row = active_row;
    rotated_row.sample_id = "rotated-source-sample".into();
    rotated_row.event_cluster_id = "rotated-source-event".into();
    append_source_row(&archive, &rotated_row);

    let result = update_lead5m_future_oos(&poly, &output).expect("archive-aware update");

    assert_eq!(result.new_events, 1);
    assert_eq!(result.total_events, 1);
    let events = std::fs::read_to_string(output.join("lead5m_future_oos_events_v1.csv")).unwrap();
    assert_eq!(events.lines().count(), 2);
}

#[test]
fn future_admission_is_exact_causal_and_audited() {
    use Lead5mFutureRejectionReasonV1 as Rejection;

    type Mutation = fn(&mut PolyTwoLegReportRow, &Lead5mFutureIdentityV1);
    struct Case {
        name: &'static str,
        mutate: Mutation,
        expected: Result<(), Rejection>,
    }

    let root = FixtureDir::new("admission-table");
    let identity = future_identity(&root);
    let cases = [
        Case {
            name: "valid",
            mutate: |_, _| {},
            expected: Ok(()),
        },
        Case {
            name: "non-M0",
            mutate: |row, _| row.sample_phase = "M5".into(),
            expected: Err(Rejection::NonM0),
        },
        Case {
            name: "signal-at-freeze",
            mutate: |row, identity| {
                row.sample_time_ms = identity.frozen_at_ms;
                row.active_leg_quote_age_ms = Some(0);
            },
            expected: Err(Rejection::SignalNotStrictlyFuture),
        },
        Case {
            name: "target-at-freeze",
            mutate: |row, identity| row.target_markout_ms = identity.frozen_at_ms,
            expected: Err(Rejection::TargetNotStrictlyFuture),
        },
        Case {
            name: "wrong-wall-clock-window",
            mutate: |row, _| row.window_start_ms += 1,
            expected: Err(Rejection::InvalidWindow),
        },
        Case {
            name: "capture-after-frozen-M0-limit",
            mutate: |row, identity| {
                row.sample_time_ms = row.window_start_ms + identity.max_capture_delay_ms + 1;
            },
            expected: Err(Rejection::CaptureDelay),
        },
        Case {
            name: "late",
            mutate: |row, _| row.timely = false,
            expected: Err(Rejection::Untimely),
        },
        Case {
            name: "flat",
            mutate: |row, _| row.outcome = "FLAT".into(),
            expected: Err(Rejection::Flat),
        },
        Case {
            name: "unresolved",
            mutate: |row, _| row.outcome = "PENDING".into(),
            expected: Err(Rejection::Unresolved),
        },
        Case {
            name: "missing-active-quote",
            mutate: |row, _| row.active_leg_up_probability = None,
            expected: Err(Rejection::MissingActiveQuote),
        },
        Case {
            name: "negative-age-means-future-quote",
            mutate: |row, _| row.active_leg_quote_age_ms = Some(-1),
            expected: Err(Rejection::InvalidQuoteAge),
        },
        Case {
            name: "quote-at-freeze",
            mutate: |row, identity| {
                row.active_leg_quote_age_ms = Some(row.sample_time_ms - identity.frozen_at_ms);
            },
            expected: Err(Rejection::QuoteNotStrictlyFuture),
        },
        Case {
            name: "stale-quote",
            mutate: |row, identity| {
                row.active_leg_quote_age_ms = Some(identity.max_quote_age_ms + 1)
            },
            expected: Err(Rejection::StaleQuote),
        },
        Case {
            name: "wide-spread",
            mutate: |row, identity| row.active_leg_spread = Some(identity.max_spread + 0.001),
            expected: Err(Rejection::WideSpread),
        },
        Case {
            name: "missing-raw-structural-probability",
            mutate: |row, _| row.binance_raw_up_probability = None,
            expected: Err(Rejection::MissingRawStructuralProbability),
        },
        Case {
            name: "missing-volatility",
            mutate: |row, _| row.remaining_volatility_bps = None,
            expected: Err(Rejection::MissingVolatility),
        },
        Case {
            name: "wrong-settlement-protocol",
            mutate: |row, _| row.settlement_price_protocol = "other".into(),
            expected: Err(Rejection::SettlementProtocolMismatch),
        },
        Case {
            name: "wrong-source-protocol",
            mutate: |row, _| row.protocol_version = "other".into(),
            expected: Err(Rejection::ProtocolVersionMismatch),
        },
        Case {
            name: "wrong-feature-version",
            mutate: |row, _| row.feature_version = "other".into(),
            expected: Err(Rejection::FeatureVersionMismatch),
        },
        Case {
            name: "wrong-600-second-target",
            mutate: |row, _| row.target_markout_ms += 1,
            expected: Err(Rejection::TargetMismatch),
        },
    ];

    for case in cases {
        let mut row = valid_future_row(&identity);
        (case.mutate)(&mut row, &identity);
        assert_eq!(
            admit_future_row(&row, &identity).map(|_| ()),
            case.expected,
            "{}",
            case.name
        );
    }
}

#[test]
fn same_window_source_specific_event_ids_share_one_canonical_identity() {
    let root = FixtureDir::new("canonical-identity");
    let identity = future_identity(&root);
    let first = valid_future_row(&identity);
    let mut second = first.clone();
    second.sample_id = "different-source-sample".into();
    second.event_cluster_id = "different-source-event".into();

    let first = admit_future_row(&first, &identity).unwrap();
    let second = admit_future_row(&second, &identity).unwrap();

    assert_eq!(first.canonical_event_id, second.canonical_event_id);
    assert_ne!(first.source_sample_id, second.source_sample_id);
    assert_ne!(
        first.source_event_cluster_id,
        second.source_event_cluster_id
    );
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
    let loaded_state = load_lead5m_future_state(&output).unwrap();
    let loaded_report = load_lead5m_future_report(&output).unwrap();
    for (path, value) in [
        (
            output.join("lead5m_future_oos_state_v1.json"),
            serde_json::to_vec_pretty(&loaded_state).unwrap(),
        ),
        (
            output.join("lead5m_future_oos_report_v1.json"),
            serde_json::to_vec_pretty(&loaded_report).unwrap(),
        ),
    ] {
        let mut expected = value;
        expected.push(b'\n');
        assert_eq!(std::fs::read(path).unwrap(), expected);
    }
}

#[test]
fn initialization_accepts_append_only_growth_without_backfilling_the_gap() {
    let root = FixtureDir::new("append-only-init");
    let (reference, poly, cutoff_ms) = build_reference(&root);
    let frozen_at_ms = cutoff_ms + 60_000;
    let window_start_ms = cutoff_ms.div_euclid(600_000) * 600_000;
    let mut gap_row = PolyTwoLegReportRow::from_complete_event(
        "between-reference-and-freeze",
        "M0",
        window_start_ms + 1_000,
        true,
        0.61,
        0.54,
        0.58,
    );
    gap_row.window_start_ms = window_start_ms;
    gap_row.target_markout_ms = window_start_ms + 600_000;
    gap_row.active_leg_quote_age_ms = Some(100);
    gap_row.active_leg_spread = Some(0.02);
    gap_row.remaining_volatility_bps = Some(20.0);
    gap_row.protocol_version = PROTOCOL_VERSION.into();
    gap_row.feature_version = FEATURE_VERSION.into();
    append_source_row(&poly, &gap_row);

    let output = root.0.join("future-oos");
    let state = initialize_lead5m_future_oos(
        &reference,
        &poly,
        &output,
        frozen_at_ms,
        0.05,
        &requirements(),
    )
    .expect("append-only source growth must preserve the frozen reference lineage");

    let result = update_lead5m_future_oos(&poly, &output).expect("audit appended source");
    assert_eq!(result.total_events, 0);
    assert_eq!(
        result
            .state
            .rejection_counts
            .get(&Lead5mFutureRejectionReasonV1::SignalNotStrictlyFuture),
        Some(&1)
    );
    assert_eq!(
        state.identity.reference_poly_source_sha256,
        result.state.identity.reference_poly_source_sha256
    );
}

#[test]
fn initialization_rejects_mutated_reference_history() {
    let root = FixtureDir::new("mutated-reference-history");
    let (reference, poly, cutoff_ms) = build_reference(&root);
    let source = std::fs::read_to_string(&poly).unwrap();
    let mutated = source.replacen(",0.78,100,", ",0.77,100,", 1);
    assert_ne!(mutated, source);
    std::fs::write(&poly, mutated).unwrap();

    let error = initialize_lead5m_future_oos(
        &reference,
        &poly,
        &root.0.join("future-oos"),
        cutoff_ms + 60_000,
        0.05,
        &requirements(),
    )
    .unwrap_err();

    assert!(error.to_string().contains("exact append-only prefix"));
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
