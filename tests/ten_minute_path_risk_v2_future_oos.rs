use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

use trading_core::path_risk_v2_features::{PathRiskV2ObservationFeaturesV1, PathRiskV2VariationV1};
use trading_research::ten_minute_path_risk_v2::{
    PATH_RISK_V2_FUTURE_EVENTS_FILE, PathRiskV2Dataset, PathRiskV2FutureOosEventV1,
    PathRiskV2HistoricalVariation, PathRiskV2Phase, PathRiskV2Row, V2VolatilityTrainingConfig,
    initialize_path_risk_v2_future_oos_at, load_path_risk_v2_future_state,
    train_v2_volatility_head, update_path_risk_v2_future_oos_at,
};
use trading_runtime::path_risk_v2_feature_tape::{
    PATH_RISK_V2_FEATURE_TAPE_HEADER, PATH_RISK_V2_SETTLEMENT_TAPE_HEADER,
};

static NEXT_ROOT: AtomicU64 = AtomicU64::new(0);

#[path = "ten_minute_path_risk_v2_future_oos/raw_only.rs"]
mod raw_only;

#[test]
fn future_oos_refuses_a_candidate_without_historical_eligibility() {
    let fixture = Fixture::new(false);
    let error = initialize_path_risk_v2_future_oos_at(
        &fixture.candidate,
        &fixture.feature_tape,
        &fixture.settlement_tape,
        &fixture.output,
        fixture.start_ms,
    )
    .unwrap_err();

    assert!(
        error
            .to_string()
            .contains("historically eligible for Future OOS")
    );
    assert!(!fixture.output.exists());
}

#[test]
fn future_oos_persists_prediction_before_settlement_and_joins_idempotently() {
    let fixture = Fixture::new(true);
    let identity = initialize_path_risk_v2_future_oos_at(
        &fixture.candidate,
        &fixture.feature_tape,
        &fixture.settlement_tape,
        &fixture.output,
        fixture.start_ms,
    )
    .unwrap();
    assert!(!identity.actionable);
    assert!(identity.frozen_model_sha256.starts_with("sha256:"));

    fixture.append_feature();
    let predicted =
        update_path_risk_v2_future_oos_at(&fixture.output, fixture.start_ms + 121_000).unwrap();
    assert_eq!(predicted.added_predictions, 1);
    assert_eq!(predicted.added_settlements, 0);
    assert_eq!(predicted.state.events.len(), 1);
    let frozen_prediction = predicted.state.events[0].prediction.clone();
    assert_eq!(predicted.state.events[0].settlement, None);
    assert!(!predicted.report.release_ready);
    assert!(
        predicted
            .report
            .blockers
            .contains(&"complete_windows_below_1000".to_string())
    );
    assert!(
        predicted
            .report
            .blockers
            .contains(&"low_regime_windows_below_100".to_string())
    );

    let restarted = load_path_risk_v2_future_state(&fixture.output).unwrap();
    assert_eq!(restarted.events[0].prediction, frozen_prediction);
    fixture.append_settlement();
    let settled =
        update_path_risk_v2_future_oos_at(&fixture.output, fixture.start_ms + 700_000).unwrap();
    assert_eq!(settled.added_predictions, 0);
    assert_eq!(settled.added_settlements, 1);
    assert_eq!(settled.report.complete_windows, 0);
    assert_eq!(settled.state.events.len(), 1);
    assert_eq!(settled.state.events[0].prediction, frozen_prediction);
    assert_eq!(
        settled.state.events[0]
            .settlement
            .as_ref()
            .unwrap()
            .max_up_bps,
        18.0
    );
    assert!(!settled.report.metrics.is_empty());
    let historical: trading_research::ten_minute_path_risk_v2::V2CoverageTrainingReportV1 =
        serde_json::from_slice(
            &fs::read(fixture.candidate.join("coverage_report_v1.json")).unwrap(),
        )
        .unwrap();
    let baseline_loss = historical
        .comparisons
        .iter()
        .filter(|comparison| comparison.regime.is_none() && comparison.phase == PathRiskV2Phase::M2)
        .map(|comparison| {
            let prediction = comparison.phase_baseline.as_ref().unwrap().mean_prediction;
            let actual = if comparison.side
                == trading_research::ten_minute_path_risk_v2::PathSideV1::Upper
            {
                18.0
            } else {
                11.0
            };
            pinball(actual, prediction, comparison.quantile)
        })
        .sum::<f64>()
        / 6.0;
    let model_loss = settled
        .report
        .metrics
        .iter()
        .filter(|metric| metric.calibrated && metric.regime.is_none())
        .map(|metric| metric.pinball_loss)
        .sum::<f64>()
        / 6.0;
    assert_eq!(
        settled
            .report
            .calibrated_pinball_improvement_vs_historical_baseline,
        Some((baseline_loss - model_loss) / baseline_loss)
    );

    let repeated =
        update_path_risk_v2_future_oos_at(&fixture.output, fixture.start_ms + 701_000).unwrap();
    assert_eq!(repeated.added_predictions, 0);
    assert_eq!(repeated.added_settlements, 0);
    assert_eq!(repeated.state.events, settled.state.events);
    assert_eq!(
        fs::read_to_string(fixture.output.join(PATH_RISK_V2_FUTURE_EVENTS_FILE))
            .unwrap()
            .lines()
            .count(),
        2
    );
}

#[test]
fn future_oos_refuses_duplicate_source_record_ids() {
    let fixture = Fixture::new(true);
    initialize_path_risk_v2_future_oos_at(
        &fixture.candidate,
        &fixture.feature_tape,
        &fixture.settlement_tape,
        &fixture.output,
        fixture.start_ms,
    )
    .unwrap();
    fixture.append_feature();
    fixture.append_feature();

    let error =
        update_path_risk_v2_future_oos_at(&fixture.output, fixture.start_ms + 121_000).unwrap_err();
    assert!(error.to_string().contains("duplicate record_id"));
    assert!(
        load_path_risk_v2_future_state(&fixture.output)
            .unwrap()
            .events
            .is_empty()
    );
}

#[test]
fn future_oos_refuses_a_settlement_from_the_wrong_target_window() {
    let fixture = Fixture::new(true);
    initialize_path_risk_v2_future_oos_at(
        &fixture.candidate,
        &fixture.feature_tape,
        &fixture.settlement_tape,
        &fixture.output,
        fixture.start_ms,
    )
    .unwrap();
    fixture.append_feature();
    update_path_risk_v2_future_oos_at(&fixture.output, fixture.start_ms + 121_000).unwrap();
    fixture.append_settlement_with_target(fixture.start_ms + 1_200_000);

    let error =
        update_path_risk_v2_future_oos_at(&fixture.output, fixture.start_ms + 700_000).unwrap_err();
    assert!(error.to_string().contains("settlement identity mismatch"));
}

#[test]
fn future_oos_refuses_a_feature_with_a_wrong_record_identity() {
    let fixture = Fixture::new(true);
    initialize_path_risk_v2_future_oos_at(
        &fixture.candidate,
        &fixture.feature_tape,
        &fixture.settlement_tape,
        &fixture.output,
        fixture.start_ms,
    )
    .unwrap();
    fixture.append_feature_with_id("wrong:m2");

    let error =
        update_path_risk_v2_future_oos_at(&fixture.output, fixture.start_ms + 121_000).unwrap_err();
    assert!(error.to_string().contains("feature identity mismatch"));
}

#[test]
fn future_oos_never_backfills_a_prediction_after_the_live_deadline() {
    let fixture = Fixture::new(true);
    initialize_path_risk_v2_future_oos_at(
        &fixture.candidate,
        &fixture.feature_tape,
        &fixture.settlement_tape,
        &fixture.output,
        fixture.start_ms,
    )
    .unwrap();
    fixture.append_feature();

    let error =
        update_path_risk_v2_future_oos_at(&fixture.output, fixture.start_ms + 700_000).unwrap_err();
    assert!(error.to_string().contains("not a live prediction"));
    assert!(
        load_path_risk_v2_future_state(&fixture.output)
            .unwrap()
            .events
            .is_empty()
    );
}

struct Fixture {
    root: PathBuf,
    candidate: PathBuf,
    feature_tape: PathBuf,
    settlement_tape: PathBuf,
    output: PathBuf,
    start_ms: i64,
    feature: PathRiskV2ObservationFeaturesV1,
}

impl Fixture {
    fn new(eligible: bool) -> Self {
        let root = temp_dir(if eligible { "eligible" } else { "ineligible" });
        let candidate = root.join("candidate");
        fs::create_dir_all(&candidate).unwrap();
        let dataset = path_dataset(48);
        let mut artifact = train_v2_volatility_head(
            &dataset,
            None,
            &V2VolatilityTrainingConfig {
                training_fraction: 0.60,
                selection_fraction: 0.20,
                embargo_windows: 2,
                scale_iterations: 80,
                quantile_iterations: 4,
                minimum_leaf_rows: 4,
                coverage_bootstrap_iterations: 10,
                coverage_bootstrap_seed: 7,
                calibration_shrinkage_prior_rows: 20,
            },
        )
        .unwrap();
        artifact
            .coverage_report
            .historically_eligible_for_future_oos = eligible;
        artifact.coverage_report.blockers = if eligible {
            Vec::new()
        } else {
            vec!["historical_gate_failed".to_string()]
        };
        fs::write(
            candidate.join("path_risk_v2_volatility_head_v1.json"),
            serde_json::to_vec_pretty(&artifact).unwrap(),
        )
        .unwrap();
        fs::write(
            candidate.join("coverage_report_v1.json"),
            serde_json::to_vec_pretty(&artifact.coverage_report).unwrap(),
        )
        .unwrap();
        fs::write(
            candidate.join("source_manifest_v2.json"),
            b"{\"fixture\":true}\n",
        )
        .unwrap();
        let start_ms = 1_900_000_000_000_i64;
        let row = &dataset.rows[0];
        let mut feature = feature_from_row(row);
        feature.observation_time_ms = start_ms + 120_000;
        feature.source_coverage_start_ms = feature.observation_time_ms - 180_000;
        feature.source_coverage_end_ms = feature.observation_time_ms;
        let feature_tape = root.join("features.csv");
        let settlement_tape = root.join("settlements.csv");
        fs::write(
            &feature_tape,
            format!("{PATH_RISK_V2_FEATURE_TAPE_HEADER}\n"),
        )
        .unwrap();
        fs::write(
            &settlement_tape,
            format!("{PATH_RISK_V2_SETTLEMENT_TAPE_HEADER}\n"),
        )
        .unwrap();
        Self {
            candidate,
            feature_tape,
            settlement_tape,
            output: root.join("future_oos"),
            root,
            start_ms,
            feature,
        }
    }

    fn append_feature(&self) {
        self.append_feature_with_id(&format!("path-v2:{}:m2", self.start_ms));
    }

    fn append_feature_with_id(&self, record_id: &str) {
        let fields = vec![
            record_id.to_string(),
            "path_risk_v2_feature_tape.v1".to_string(),
            self.start_ms.to_string(),
            "m2".to_string(),
            (self.start_ms + 120_000).to_string(),
            (self.start_ms + 600_000).to_string(),
            "12.5".to_string(),
            "accepted".to_string(),
            "[]".to_string(),
            serde_json::to_string(&self.feature).unwrap(),
            "false".to_string(),
        ];
        append_csv(&self.feature_tape, &fields);
    }

    fn append_settlement(&self) {
        self.append_settlement_with_target(self.start_ms + 600_000);
    }

    fn append_settlement_with_target(&self, target_settlement_ms: i64) {
        let variation = variation_core(0.0002, 0.1);
        let fields = vec![
            format!("path-v2:{}:m2", self.start_ms),
            "path_risk_v2_settlement_tape.v1".to_string(),
            self.start_ms.to_string(),
            "m2".to_string(),
            self.feature.observation_time_ms.to_string(),
            target_settlement_ms.to_string(),
            (self.start_ms + 600_050).to_string(),
            "50".to_string(),
            "100.1".to_string(),
            "true".to_string(),
            "accepted".to_string(),
            "[]".to_string(),
            "18".to_string(),
            "11".to_string(),
            "100000".to_string(),
            "200000".to_string(),
            serde_json::to_string(&variation).unwrap(),
            "false".to_string(),
        ];
        append_csv(&self.settlement_tape, &fields);
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn append_csv(path: &Path, fields: &[String]) {
    use std::io::Write;
    let mut file = fs::OpenOptions::new().append(true).open(path).unwrap();
    writeln!(
        file,
        "{}",
        fields
            .iter()
            .map(|field| format!("\"{}\"", field.replace('"', "\"\"")))
            .collect::<Vec<_>>()
            .join(",")
    )
    .unwrap();
}

fn pinball(actual: f64, prediction: f64, quantile: f64) -> f64 {
    let residual = actual - prediction;
    if residual >= 0.0 {
        quantile * residual
    } else {
        (quantile - 1.0) * residual
    }
}

fn feature_from_row(row: &PathRiskV2Row) -> PathRiskV2ObservationFeaturesV1 {
    PathRiskV2ObservationFeaturesV1 {
        schema_version: "path_risk_v2_observation_features.v1".to_string(),
        observation_time_ms: row.observation_time_ms,
        current_price: row.current_price,
        price_change_bps: row.price_change_bps.clone(),
        variation_by_horizon_secs: row
            .variation_by_horizon_secs
            .iter()
            .map(|(horizon, value)| {
                (
                    *horizon,
                    value.as_ref().map(|value| PathRiskV2VariationV1 {
                        realized_variance: value.realized_variance,
                        positive_semivariance: value.positive_semivariance,
                        negative_semivariance: value.negative_semivariance,
                        bipower_variation: value.bipower_variation,
                        jump_variation: value.jump_variation,
                        jump_ratio: value.jump_ratio,
                        realized_quarticity: value.realized_quarticity,
                        trade_count: value.trade_count,
                        aggressive_trade_imbalance: value.aggressive_trade_imbalance,
                        high_low_range_bps: value.high_low_range_bps,
                    }),
                )
            })
            .collect(),
        volatility_of_volatility: row.volatility_of_volatility,
        trade_arrival_intensity_180s: row.trade_arrival_intensity_180s,
        aggressive_trade_imbalance_180s: row.aggressive_trade_imbalance_180s,
        high_low_range_180s_bps: row.high_low_range_180s_bps,
        source_first_trade_id: 1,
        source_last_trade_id: 180,
        source_trade_count: 180,
        source_coverage_start_ms: row.observation_time_ms - 180_000,
        source_coverage_end_ms: row.observation_time_ms,
        actionable: false,
    }
}

fn path_dataset(windows: usize) -> PathRiskV2Dataset {
    let mut rows = Vec::new();
    let start = 1_800_000_000_000_i64;
    for index in 0..windows {
        for phase in [PathRiskV2Phase::M2, PathRiskV2Phase::M3] {
            let x = 0.00004 + index as f64 * 0.000003;
            let signed = index as f64 / windows as f64 * 2.0 - 1.0;
            let historical_variation = variation(x, signed);
            let window_start_ms = start + index as i64 * 600_000;
            let scale = x.sqrt() * 10_000.0;
            rows.push(PathRiskV2Row {
                event_cluster_id: format!("event-{index:03}"),
                phase,
                window_start_ms,
                observation_time_ms: window_start_ms
                    + if phase == PathRiskV2Phase::M2 {
                        120_000
                    } else {
                        180_000
                    },
                target_settlement_ms: window_start_ms + 600_000,
                actual_up: index % 2 == 0,
                strike_price: 100.0,
                current_price: 100.0,
                remaining_volatility_bps: scale,
                price_change_bps: BTreeMap::from([
                    (10, signed),
                    (30, signed * 2.0),
                    (60, signed * 3.0),
                    (180, signed * 4.0),
                ]),
                variation_by_horizon_secs: BTreeMap::from([
                    (10, Some(historical_variation.clone())),
                    (30, Some(historical_variation.clone())),
                    (60, Some(historical_variation.clone())),
                    (180, Some(historical_variation.clone())),
                ]),
                volatility_of_volatility: x.sqrt() * 0.1,
                trade_arrival_intensity_180s: 1.0 + signed.abs(),
                aggressive_trade_imbalance_180s: signed * 0.5,
                high_low_range_180s_bps: scale,
                microstructure_features: None,
                future_path_variation: variation(x * (1.0 + signed.abs() * 0.3), signed),
                max_up_bps: scale * (0.5 + signed * signed),
                max_down_bps: scale * (0.6 + (signed + 0.2).powi(2)),
                max_up_offset_ms: 100_000,
                max_down_offset_ms: 200_000,
            });
        }
    }
    PathRiskV2Dataset {
        schema_version: "ten_minute_path_risk_v2_dataset.v1".into(),
        source_sha256: "synthetic".into(),
        independent_windows: windows,
        rows,
        actionable: false,
    }
}

fn variation(rv: f64, signed: f64) -> PathRiskV2HistoricalVariation {
    PathRiskV2HistoricalVariation {
        realized_variance: rv,
        positive_semivariance: rv * (0.5 + signed * 0.2),
        negative_semivariance: rv * (0.5 - signed * 0.2),
        bipower_variation: rv * 0.8,
        jump_variation: rv * 0.2,
        jump_ratio: 0.2,
        realized_quarticity: rv * rv,
        trade_count: 100,
        aggressive_trade_imbalance: signed * 0.5,
        high_low_range_bps: rv.sqrt() * 10_000.0,
    }
}

fn variation_core(rv: f64, signed: f64) -> PathRiskV2VariationV1 {
    let value = variation(rv, signed);
    PathRiskV2VariationV1 {
        realized_variance: value.realized_variance,
        positive_semivariance: value.positive_semivariance,
        negative_semivariance: value.negative_semivariance,
        bipower_variation: value.bipower_variation,
        jump_variation: value.jump_variation,
        jump_ratio: value.jump_ratio,
        realized_quarticity: value.realized_quarticity,
        trade_count: value.trade_count,
        aggressive_trade_imbalance: value.aggressive_trade_imbalance,
        high_low_range_bps: value.high_low_range_bps,
    }
}

fn temp_dir(label: &str) -> PathBuf {
    let path = std::env::temp_dir().join(format!(
        "path-risk-v2-future-oos-{label}-{}-{}-{}",
        std::process::id(),
        chrono::Utc::now().timestamp_nanos_opt().unwrap(),
        NEXT_ROOT.fetch_add(1, Ordering::Relaxed),
    ));
    fs::create_dir_all(&path).unwrap();
    path
}

#[allow(dead_code)]
fn assert_event_is_research_only(event: &PathRiskV2FutureOosEventV1) {
    assert!(!event.actionable);
}
