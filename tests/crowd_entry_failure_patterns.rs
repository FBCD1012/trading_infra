use trading_system::crowd_entry::display::format_failure_review;
use trading_system::crowd_entry::failure_analysis::{
    FailureFeatureSnapshotV1, FailurePatternIdV1, FailurePatternStatusV1,
    ProbabilityAnalysisSampleV1, ProbabilityAnalysisStoreV1, analyze_failure_patterns,
};

fn analysis_sample(index: usize, matching: bool, failed: bool) -> ProbabilityAnalysisSampleV1 {
    let predicted_up = index % 2 == 0;
    ProbabilityAnalysisSampleV1 {
        settlement_id: format!("settlement-{index}"),
        signal_ts_ms: index as i64 * 600_000,
        target_ts_ms: index as i64 * 600_000 + 600_000,
        timely: true,
        simulation_version: "crowd_entry_order_flow_mc.v5".to_owned(),
        raw_p_up: if predicted_up { 0.70 } else { 0.30 },
        final_p_up: if predicted_up { 0.65 } else { 0.35 },
        event_up: Some(if failed { !predicted_up } else { predicted_up }),
        features: FailureFeatureSnapshotV1 {
            absorption: if matching { 0.95 } else { 0.20 },
            oi_change_pct: matching.then_some(-0.05),
            price_change_60s_bps: Some(if predicted_up { 2.0 } else { -2.0 }),
            short_flow_net_qty: if predicted_up { 20.0 } else { -20.0 },
            long_flow_net_qty: if predicted_up { 15.0 } else { -15.0 },
            bid_change_pct_30s: Some(0.0),
            ask_change_pct_30s: Some(0.0),
            remaining_volatility_bps: 20.0,
            previous_settlement_target_ts_ms: None,
        },
    }
}

#[test]
fn small_failure_groups_are_reported_as_insufficient() {
    let samples = (0..10)
        .map(|index| analysis_sample(index, true, index < 7))
        .collect::<Vec<_>>();

    let report = analyze_failure_patterns(&samples);
    let high_absorption = report
        .patterns
        .iter()
        .find(|pattern| pattern.pattern_id == FailurePatternIdV1::HighAbsorption)
        .unwrap();

    assert_eq!(high_absorption.sample_count, 10);
    assert_eq!(high_absorption.failure_count, 7);
    assert_eq!(high_absorption.status, FailurePatternStatusV1::Insufficient);
}

#[test]
fn repeated_cross_window_failures_confirm_a_predeclared_pattern() {
    let mut samples = (0..60)
        .map(|index| analysis_sample(index, true, index < 45))
        .collect::<Vec<_>>();
    samples.extend((60..120).map(|index| analysis_sample(index, false, index < 80)));

    let report = analyze_failure_patterns(&samples);
    let combined = report
        .patterns
        .iter()
        .find(|pattern| pattern.pattern_id == FailurePatternIdV1::HighAbsorptionAndOiDecline)
        .unwrap();

    assert_eq!(combined.sample_count, 60);
    assert_eq!(combined.failure_count, 45);
    assert!(combined.failure_rate > report.baseline_failure_rate);
    assert!(combined.independent_window_count >= 3);
    assert_eq!(combined.status, FailurePatternStatusV1::InitiallyConfirmed);
}

#[test]
fn late_and_directionless_settlements_are_excluded() {
    let mut samples = vec![
        analysis_sample(1, true, true),
        analysis_sample(2, true, true),
    ];
    samples[0].timely = false;
    samples[1].event_up = None;

    let report = analyze_failure_patterns(&samples);

    assert_eq!(report.eligible_sample_count, 0);
    assert_eq!(report.baseline_failure_rate, 0.0);
}

#[test]
fn analysis_store_is_restart_idempotent_and_persists_report() {
    let base = std::env::temp_dir().join(format!(
        "crowd-entry-failure-store-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let samples_path = base.join("samples.csv");
    let report_path = base.join("patterns.json");
    let row = analysis_sample(7, true, true);
    let mut store = ProbabilityAnalysisStoreV1::open(&samples_path, &report_path).unwrap();

    assert!(store.append(row.clone()).unwrap());
    assert!(!store.append(row).unwrap());
    drop(store);
    let restored = ProbabilityAnalysisStoreV1::open(&samples_path, &report_path).unwrap();

    assert_eq!(restored.samples().len(), 1);
    assert_eq!(restored.report().eligible_sample_count, 1);
    assert!(report_path.exists());
    std::fs::remove_dir_all(base).unwrap();
}

#[test]
fn failure_review_is_concise_and_names_matching_history() {
    let sample = analysis_sample(3, true, true);
    let history = (0..10)
        .map(|index| analysis_sample(index, true, index < 7))
        .collect::<Vec<_>>();
    let report = analyze_failure_patterns(&history);

    let text = format_failure_review(&sample, &report).expect("failed sample should be reviewed");

    assert!(text.contains("[失败复盘]"));
    assert!(text.contains("预测"));
    assert!(text.contains("实际"));
    assert!(text.contains("高吸收"));
    assert!(text.contains("样本不足"));
    assert!(!text.contains("开仓"));
}
