use std::{collections::BTreeMap, path::PathBuf};

use trading_system::{
    alpha::{
        FrozenM0ProbabilityModelV1, M0CandidateFamily, M0ModelKind, M0TrainingSummary,
        TenMinuteCrossMarketFeaturesV1, TenMinuteOrderBookFeaturesV1, TenMinutePricingContextV1,
    },
    research::{
        ten_minute_fair_value::GamTrainingConfig,
        ten_minute_m0_dataset::{
            M0CoreRowV1, M0CoreSqliteSnapshotV1, M0DatasetArtifactsInputV1,
            M0DatasetQualityConfigV1, M0ReconciliationV1, M0SqliteHighWaterV1,
            audit_feature_eligibility, core_feature_observations, write_m0_dataset_artifacts,
        },
        ten_minute_m0_lead5m::{
            Lead5mCohortV1, Lead5mDatasetBuildConfigV1, Lead5mRejectionReasonV1,
            Lead5mTrainingConfigV1, build_lead5m_dataset, load_verified_lead5m_dataset,
            train_and_publish_lead5m, train_and_publish_lead5m_with_optional_internal,
        },
        ten_minute_m0_probability::M0TrainingConfig,
        ten_minute_m0_validation::M0ValidationRequirements,
    },
    types::TenMinuteBaseFeaturesV1,
};

const BASE_MS: i64 = 1_800_000_000_000;

struct FixtureDir(PathBuf);

impl FixtureDir {
    fn new(name: &str) -> Self {
        Self(std::env::temp_dir().join(format!(
            "trading-system-lead5m-{}-{}-{name}",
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
    base.remaining_volatility_bps = Some(8.0);
    base.z_to_strike = Some(index as f64 / 10.0);
    let mut order_book = TenMinuteOrderBookFeaturesV1::default();
    order_book.generated_at_ms = sample_time_ms;
    order_book.ready = true;
    order_book.execution_grade = true;
    order_book.blockers.clear();
    let context = TenMinutePricingContextV1 {
        schema_version: "ten_minute_pricing_context.v1".into(),
        generated_at_ms: sample_time_ms,
        base,
        order_book,
        cross_market: TenMinuteCrossMarketFeaturesV1::default(),
    };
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
        raw_structural_up_probability: 0.45 + (index % 10) as f64 / 100.0,
        feature_version: "ten-minute-context-v4-anchor".into(),
        protocol_hash: "fixture-protocol".into(),
        feature_context: context,
    }
}

fn build_core_dataset(root: &FixtureDir, count: usize) -> PathBuf {
    let core = (0..count).map(core_row).collect::<Vec<_>>();
    let training_len = (count * 60 / 100).max(1);
    let observations = core_feature_observations(&core).expect("core feature observations");
    let feature_audit = audit_feature_eligibility(
        &observations[..training_len],
        &M0DatasetQualityConfigV1::default(),
    )
    .expect("core feature audit");
    let result = write_m0_dataset_artifacts(
        &root.0.join("core"),
        &M0DatasetArtifactsInputV1 {
            dataset_id: "canonical-core".into(),
            core_snapshot: M0CoreSqliteSnapshotV1 {
                cutoff_ms: core.last().unwrap().target_ms + 10_000,
                high_water: M0SqliteHighWaterV1 {
                    task_rowid: count as i64,
                    evidence_rowid: count as i64,
                    result_rowid: count as i64,
                },
                accepted: core,
                rejected: Vec::new(),
            },
            microstructure: Vec::new(),
            feature_audit,
            reconciliation: M0ReconciliationV1 {
                matched: count,
                ..Default::default()
            },
        },
    )
    .expect("core dataset");
    result.output_dir
}

const POLY_HEADER: &str = "schema_version,settlement_price_source,settlement_price_protocol,sample_id,event_cluster_id,sample_phase,sample_time,target_markout_time,timely,up_win,outcome,up_result_r,active_leg_up_probability,active_leg_quote_age_ms,active_leg_spread,probability_change_10s,probability_change_30s";

#[derive(Clone)]
struct PolyFixtureRow {
    sample_id: String,
    event_id: String,
    phase: String,
    sample_time_ms: i64,
    target_ms: i64,
    timely: bool,
    up_win: bool,
    outcome: String,
    probability: String,
    quote_age_ms: String,
    spread: String,
}

impl PolyFixtureRow {
    fn valid(index: usize) -> Self {
        let core = core_row(index);
        let up_win = core.actual_up == 1.0;
        Self {
            sample_id: format!("poly-sample-{index}"),
            event_id: core.event_cluster_id,
            phase: "M0".into(),
            sample_time_ms: core.sample_time_ms,
            target_ms: core.target_ms,
            timely: true,
            up_win,
            outcome: if up_win { "WIN" } else { "LOSS" }.into(),
            probability: if up_win { "0.85" } else { "0.15" }.into(),
            quote_age_ms: "100".into(),
            spread: "0.02".into(),
        }
    }

    fn csv(&self) -> String {
        format!(
            "poly_two_leg_markout.v3,AggTradeLast,first-post-boundary-agg-trade.v1,{},{},{},{},{},{},{},{},{},{},{},{},0.01,0.02",
            self.sample_id,
            self.event_id,
            self.phase,
            self.sample_time_ms,
            self.target_ms,
            self.timely,
            self.up_win,
            self.outcome,
            if self.up_win { 0.8 } else { -1.0 },
            self.probability,
            self.quote_age_ms,
            self.spread,
        )
    }
}

fn write_poly(path: &std::path::Path, rows: &[PolyFixtureRow]) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let mut text = format!("{POLY_HEADER}\n");
    for row in rows {
        text.push_str(&row.csv());
        text.push('\n');
    }
    std::fs::write(path, text).unwrap();
}

fn build_config(dataset_id: &str) -> Lead5mDatasetBuildConfigV1 {
    Lead5mDatasetBuildConfigV1 {
        dataset_id: dataset_id.into(),
        max_capture_delay_ms: 2_000,
        max_quote_age_ms: 2_000,
    }
}

fn internal_benchmark(trained_through_ms: i64) -> FrozenM0ProbabilityModelV1 {
    FrozenM0ProbabilityModelV1 {
        schema_version: "ten-minute-m0-probability-model.v1".into(),
        model_version: "internal-benchmark-fixture".into(),
        model_kind: M0ModelKind::Internal,
        protocol_hash: "internal-fixture-protocol".into(),
        trained_through_ms,
        feature_specs: Vec::new(),
        coefficients: vec![0.0],
        platt_intercept: 0.0,
        platt_slope: 1.0,
        training_summary: M0TrainingSummary {
            selected_candidate: M0CandidateFamily::CoreLinear,
            ..Default::default()
        },
    }
}

fn training_config() -> Lead5mTrainingConfigV1 {
    Lead5mTrainingConfigV1 {
        m0: M0TrainingConfig {
            train_fraction: 0.60,
            calibration_fraction: 0.20,
            min_training_events: 30,
            min_calibration_events: 10,
            min_sealed_oos_events: 10,
            optimizer: GamTrainingConfig {
                min_training_events: 30,
                oof_folds: 3,
                min_fold_training_events: 10,
                max_iterations: 200,
                learning_rate: 1.0,
                l2_penalty: 0.05,
                convergence_tolerance: 1e-7,
            },
        },
        min_brier_improvement: 0.0,
        min_log_loss_improvement: 0.0,
        quality: M0ValidationRequirements {
            min_future_events: 1,
            min_future_span_hours: 0,
            min_events_per_session: 1,
            min_events_per_volatility_bucket: 1,
            min_high_confidence_events: 1,
            max_ece: 1.0,
            min_calibration_slope: 0.000_001,
            max_calibration_slope: 1_000.0,
            max_abs_calibration_intercept: 1_000.0,
            max_high_confidence_calibration_gap: 1.0,
            min_slice_events: 1,
            max_slice_brier_degradation: 1.0,
            bootstrap_iterations: 10,
            bootstrap_seed: 7,
        },
    }
}

#[test]
fn valid_rows_keep_canonical_order_and_canonical_60_20_20_cohorts() {
    let fixture = FixtureDir::new("valid");
    let core_dir = build_core_dataset(&fixture, 5);
    let poly_path = fixture.0.join("poly/markouts.csv");
    write_poly(
        &poly_path,
        &(0..5).map(PolyFixtureRow::valid).collect::<Vec<_>>(),
    );

    let result = build_lead5m_dataset(
        &core_dir,
        &poly_path,
        &fixture.0.join("lead"),
        &build_config("lead-valid"),
    )
    .expect("Lead5m dataset");
    let verified = load_verified_lead5m_dataset(&result.output_dir).expect("verified Lead5m");

    assert_eq!(verified.rows.len(), 5);
    assert_eq!(
        verified
            .rows
            .iter()
            .map(|row| row.event_cluster_id.as_str())
            .collect::<Vec<_>>(),
        vec!["event-0", "event-1", "event-2", "event-3", "event-4"]
    );
    assert_eq!(
        verified
            .rows
            .iter()
            .map(|row| row.cohort)
            .collect::<Vec<_>>(),
        vec![
            Lead5mCohortV1::Training,
            Lead5mCohortV1::Training,
            Lead5mCohortV1::Training,
            Lead5mCohortV1::Selection,
            Lead5mCohortV1::HistoricalHoldout,
        ]
    );
    assert_eq!(verified.manifest.core_dataset_id, "canonical-core");
    assert_eq!(verified.manifest.core_csv_sha256.len(), 64);
    assert_eq!(verified.audit.admitted_rows, 5);
    assert!(verified.audit.rejection_counts.is_empty());
}

#[test]
fn exact_window_identity_allows_source_specific_event_id_namespaces() {
    let fixture = FixtureDir::new("source-event-namespace");
    let core_dir = build_core_dataset(&fixture, 1);
    let poly_path = fixture.0.join("poly/markouts.csv");
    let mut row = PolyFixtureRow::valid(0);
    row.event_id = format!("poly-two-leg-event-v1-{}", core_row(0).window_start_ms);
    write_poly(&poly_path, &[row]);

    let result = build_lead5m_dataset(
        &core_dir,
        &poly_path,
        &fixture.0.join("lead"),
        &build_config("lead-source-namespace"),
    )
    .expect("exact window identity");
    let verified = load_verified_lead5m_dataset(&result.output_dir).unwrap();

    assert_eq!(verified.rows.len(), 1);
    assert_eq!(verified.rows[0].event_cluster_id, "event-0");
    assert_eq!(verified.audit.rejected_events, 0);
}

#[test]
fn invalid_rows_are_audited_and_never_imputed_or_first_row_wins() {
    let fixture = FixtureDir::new("rejections");
    let core_dir = build_core_dataset(&fixture, 10);
    let mut rows = vec![PolyFixtureRow::valid(0)];

    let duplicate = PolyFixtureRow::valid(1);
    rows.push(duplicate.clone());
    let mut duplicate_two = duplicate;
    duplicate_two.sample_id = "poly-sample-1-duplicate".into();
    duplicate_two.probability = "0.61".into();
    rows.push(duplicate_two);

    let mut stale = PolyFixtureRow::valid(2);
    stale.quote_age_ms = "3000".into();
    rows.push(stale);
    let mut invalid_probability = PolyFixtureRow::valid(3);
    invalid_probability.probability = "1.2".into();
    rows.push(invalid_probability);
    let mut invalid_age = PolyFixtureRow::valid(4);
    invalid_age.quote_age_ms = "-1".into();
    rows.push(invalid_age);
    let mut invalid_spread = PolyFixtureRow::valid(5);
    invalid_spread.spread = "-0.01".into();
    rows.push(invalid_spread);
    let mut target_mismatch = PolyFixtureRow::valid(6);
    target_mismatch.target_ms += 1;
    rows.push(target_mismatch);
    let mut outcome_mismatch = PolyFixtureRow::valid(7);
    outcome_mismatch.up_win = !outcome_mismatch.up_win;
    outcome_mismatch.outcome = if outcome_mismatch.up_win {
        "WIN"
    } else {
        "LOSS"
    }
    .into();
    rows.push(outcome_mismatch);
    let mut capture_delay = PolyFixtureRow::valid(8);
    capture_delay.sample_time_ms += 3_000;
    rows.push(capture_delay);
    let mut non_m0 = PolyFixtureRow::valid(0);
    non_m0.sample_id = "poly-m3".into();
    non_m0.event_id = "event-unknown".into();
    non_m0.phase = "M3".into();
    rows.push(non_m0);
    let poly_path = fixture.0.join("poly/markouts.csv");
    write_poly(&poly_path, &rows);

    let result = build_lead5m_dataset(
        &core_dir,
        &poly_path,
        &fixture.0.join("lead"),
        &build_config("lead-rejections"),
    )
    .expect("rejection audit is still a valid dataset");
    let verified = load_verified_lead5m_dataset(&result.output_dir).expect("verified Lead5m");
    assert_eq!(verified.rows.len(), 1);
    assert_eq!(verified.rows[0].event_cluster_id, "event-0");
    for reason in [
        Lead5mRejectionReasonV1::DuplicateEvent,
        Lead5mRejectionReasonV1::StaleQuote,
        Lead5mRejectionReasonV1::InvalidProbability,
        Lead5mRejectionReasonV1::InvalidQuoteAge,
        Lead5mRejectionReasonV1::InvalidSpread,
        Lead5mRejectionReasonV1::TargetMismatch,
        Lead5mRejectionReasonV1::OutcomeMismatch,
        Lead5mRejectionReasonV1::CaptureDelay,
        Lead5mRejectionReasonV1::MissingPolyRow,
        Lead5mRejectionReasonV1::NonM0,
    ] {
        assert!(
            verified
                .audit
                .rejection_counts
                .get(&reason)
                .copied()
                .unwrap_or(0)
                >= 1,
            "missing rejection {reason:?}"
        );
    }
    assert!(
        verified
            .rows
            .iter()
            .all(|row| row.active_leg_up_probability != 0.5)
    );
}

#[test]
fn lead5m_artifacts_are_immutable_and_hash_verified() {
    let fixture = FixtureDir::new("immutable");
    let core_dir = build_core_dataset(&fixture, 2);
    let poly_path = fixture.0.join("poly/markouts.csv");
    write_poly(
        &poly_path,
        &[PolyFixtureRow::valid(0), PolyFixtureRow::valid(1)],
    );
    let output = fixture.0.join("lead");
    let config = build_config("lead-immutable");
    let first = build_lead5m_dataset(&core_dir, &poly_path, &output, &config).unwrap();
    let second = build_lead5m_dataset(&core_dir, &poly_path, &output, &config).unwrap();
    assert_eq!(first.output_dir, second.output_dir);

    let lead_csv = first.output_dir.join("lead5m.csv");
    let before = std::fs::read(&lead_csv).unwrap();
    let mut changed = PolyFixtureRow::valid(0);
    changed.probability = "0.90".into();
    write_poly(&poly_path, &[changed, PolyFixtureRow::valid(1)]);
    let error = build_lead5m_dataset(&core_dir, &poly_path, &output, &config)
        .expect_err("different content must not overwrite");
    assert!(error.to_string().contains("different content"));
    assert_eq!(std::fs::read(&lead_csv).unwrap(), before);

    std::fs::write(&lead_csv, b"tampered\n").unwrap();
    assert!(
        load_verified_lead5m_dataset(&first.output_dir)
            .unwrap_err()
            .to_string()
            .contains("hash mismatch")
    );
}

#[test]
fn training_uses_canonical_cohorts_and_scores_every_benchmark_on_identical_events() {
    let fixture = FixtureDir::new("training-paired");
    let core_dir = build_core_dataset(&fixture, 150);
    let poly_path = fixture.0.join("poly/markouts.csv");
    write_poly(
        &poly_path,
        &(0..150).map(PolyFixtureRow::valid).collect::<Vec<_>>(),
    );
    let dataset = build_lead5m_dataset(
        &core_dir,
        &poly_path,
        &fixture.0.join("lead"),
        &build_config("lead-training"),
    )
    .unwrap();
    let model_path = fixture.0.join("artifacts/lead5m-model.json");
    let audit_path = fixture.0.join("artifacts/lead5m-audit.json");

    let result = train_and_publish_lead5m(
        &dataset.output_dir,
        &core_dir,
        &internal_benchmark(BASE_MS - 1),
        &model_path,
        &audit_path,
        &training_config(),
    )
    .expect("Lead5m training");

    assert!(result.audit.promoted, "{:?}", result.audit.blockers);
    assert!(
        result
            .audit
            .candidate_audits
            .iter()
            .any(|candidate| candidate.oof_events > 0 && candidate.platt_slope.is_some())
    );
    assert_eq!(
        result.audit.canonical_cohort_counts[&Lead5mCohortV1::Training],
        90
    );
    assert_eq!(
        result.audit.canonical_cohort_counts[&Lead5mCohortV1::Selection],
        30
    );
    assert_eq!(
        result.audit.canonical_cohort_counts[&Lead5mCohortV1::HistoricalHoldout],
        30
    );
    let paired = result.audit.paired_selection_events;
    assert!(paired >= 29);
    let expected = BTreeMap::from([
        ("active_quote".to_string(), paired),
        ("brier_0_25".to_string(), paired),
        ("lead5m".to_string(), paired),
        ("raw_structural".to_string(), paired),
        ("selected_internal".to_string(), paired),
        ("training_rate_constant".to_string(), paired),
    ]);
    assert_eq!(
        result
            .audit
            .selection_benchmarks
            .iter()
            .map(|(name, metrics)| (name.clone(), metrics.events))
            .collect::<BTreeMap<_, _>>(),
        expected
    );
    assert_eq!(
        result.model.unwrap().model_kind,
        M0ModelKind::Lead5mChallenger
    );
    assert!(model_path.exists());
    assert!(audit_path.exists());
}

#[test]
fn rejected_training_reports_missing_internal_pair_and_preserves_existing_model() {
    let fixture = FixtureDir::new("training-rejected");
    let core_dir = build_core_dataset(&fixture, 150);
    let poly_path = fixture.0.join("poly/markouts.csv");
    write_poly(
        &poly_path,
        &(0..150).map(PolyFixtureRow::valid).collect::<Vec<_>>(),
    );
    let dataset = build_lead5m_dataset(
        &core_dir,
        &poly_path,
        &fixture.0.join("lead"),
        &build_config("lead-rejected"),
    )
    .unwrap();
    let model_path = fixture.0.join("artifacts/lead5m-model.json");
    let audit_path = fixture.0.join("artifacts/lead5m-audit.json");
    std::fs::create_dir_all(model_path.parent().unwrap()).unwrap();
    std::fs::write(&model_path, b"existing-model-must-survive").unwrap();
    let before = std::fs::read(&model_path).unwrap();

    let result = train_and_publish_lead5m(
        &dataset.output_dir,
        &core_dir,
        &internal_benchmark(i64::MAX - 1),
        &model_path,
        &audit_path,
        &training_config(),
    )
    .expect("rejected Lead5m run is an audited result");

    assert!(!result.audit.promoted);
    assert!(
        result
            .audit
            .blockers
            .contains(&"paired_internal_model_unavailable".to_string())
    );
    assert!(result.model.is_none());
    assert_eq!(std::fs::read(&model_path).unwrap(), before);
    assert!(audit_path.exists());
}

#[test]
fn insufficient_realistic_cohorts_return_audited_no_winner_instead_of_error() {
    let fixture = FixtureDir::new("training-insufficient");
    let core_dir = build_core_dataset(&fixture, 150);
    let poly_path = fixture.0.join("poly/markouts.csv");
    write_poly(
        &poly_path,
        &(0..150).map(PolyFixtureRow::valid).collect::<Vec<_>>(),
    );
    let dataset = build_lead5m_dataset(
        &core_dir,
        &poly_path,
        &fixture.0.join("lead"),
        &build_config("lead-insufficient"),
    )
    .unwrap();
    let model_path = fixture.0.join("artifacts/lead5m-model.json");
    let audit_path = fixture.0.join("artifacts/lead5m-audit.json");
    std::fs::create_dir_all(model_path.parent().unwrap()).unwrap();
    std::fs::write(&model_path, b"existing-model-must-survive").unwrap();
    let before = std::fs::read(&model_path).unwrap();

    let result = train_and_publish_lead5m_with_optional_internal(
        &dataset.output_dir,
        &core_dir,
        None,
        &model_path,
        &audit_path,
        &Lead5mTrainingConfigV1::default(),
    )
    .expect("insufficient cohorts must produce an audit");

    assert!(!result.audit.promoted);
    for blocker in [
        "training_events<600",
        "selection_events<200",
        "historical_holdout_events<200",
        "paired_internal_model_unavailable",
    ] {
        assert!(result.audit.blockers.contains(&blocker.to_string()));
    }
    assert_eq!(result.audit.selection_benchmarks["active_quote"].events, 30);
    assert!(
        result.audit.selection_benchmarks["active_quote"]
            .auc
            .is_some()
    );
    assert_eq!(std::fs::read(&model_path).unwrap(), before);
    assert!(audit_path.exists());
}
