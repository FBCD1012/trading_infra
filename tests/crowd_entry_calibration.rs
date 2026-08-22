use trading_runtime::crowd_entry::calibration::{
    CALIBRATION_VERSION, CalibrationSampleV1, ProbabilityCalibrationStatusV1,
    apply_probability_calibration, fit_probability_calibration, load_probability_calibration_model,
    persist_probability_calibration_model,
};
use trading_runtime::crowd_entry::display::{
    MonteCarloHeartbeatStatusV1, format_final_probability_heartbeat_line,
};

fn sample(index: usize, raw_p_up: f64, event_up: bool) -> CalibrationSampleV1 {
    CalibrationSampleV1 {
        settlement_id: format!("settlement-{index}"),
        target_ts_ms: index as i64 * 3_600_000,
        simulation_version: "crowd_entry_order_flow_mc.v5".to_owned(),
        timely: true,
        event_up: Some(event_up),
        raw_p_up,
    }
}

#[test]
fn cold_start_reports_structural_probability_without_fake_calibration() {
    let samples = (0..9)
        .map(|index| sample(index, 0.72, index % 2 == 0))
        .collect::<Vec<_>>();

    let model = fit_probability_calibration(&samples).unwrap();
    let estimate = apply_probability_calibration(0.72, model.as_ref(), samples.len()).unwrap();

    assert!(model.is_none());
    assert_eq!(estimate.final_up, 0.72);
    assert_eq!(estimate.final_down, 0.28);
    assert_eq!(estimate.status, ProbabilityCalibrationStatusV1::Structural);
    assert_eq!(estimate.eligible_settlement_count, 9);
}

#[test]
fn platt_calibration_activates_only_after_time_ordered_holdout_improves() {
    let samples = (0..60)
        .map(|index| {
            let high = index % 10 < 5;
            let raw = if high { 0.80 } else { 0.20 };
            let within = index % 5;
            let event_up = if high { within < 3 } else { within < 2 };
            sample(index, raw, event_up)
        })
        .collect::<Vec<_>>();

    let model = fit_probability_calibration(&samples)
        .unwrap()
        .expect("calibration should improve the chronological holdout");
    let estimate = apply_probability_calibration(0.80, Some(&model), samples.len()).unwrap();

    assert_eq!(model.version, CALIBRATION_VERSION);
    assert!(model.validation_calibrated_brier < model.validation_raw_brier);
    assert!(model.validation_calibrated_log_loss < model.validation_raw_log_loss);
    assert_eq!(
        estimate.status,
        ProbabilityCalibrationStatusV1::EmpiricallyCalibrated
    );
    assert!(estimate.final_up > 0.5);
    assert!(estimate.final_up < 0.80);
    assert!((estimate.final_up + estimate.final_down - 1.0).abs() < 1e-12);
}

#[test]
fn late_old_and_directionless_rows_do_not_unlock_calibration() {
    let mut samples = (0..60)
        .map(|index| sample(index, 0.70, index % 2 == 0))
        .collect::<Vec<_>>();
    for (index, row) in samples.iter_mut().enumerate() {
        match index % 3 {
            0 => row.timely = false,
            1 => row.simulation_version = "crowd_entry_order_flow_mc.v3".to_owned(),
            _ => row.event_up = None,
        }
    }

    assert!(fit_probability_calibration(&samples).unwrap().is_none());
}

#[test]
fn calibration_model_persists_atomically_and_round_trips() {
    let samples = (0..60)
        .map(|index| {
            let high = index % 10 < 5;
            let raw = if high { 0.80 } else { 0.20 };
            let event_up = if high { index % 5 < 3 } else { index % 5 < 2 };
            sample(index, raw, event_up)
        })
        .collect::<Vec<_>>();
    let model = fit_probability_calibration(&samples).unwrap().unwrap();
    let path = std::env::temp_dir().join(format!(
        "crowd-entry-calibration-{}-{}.json",
        std::process::id(),
        model.trained_through_ms
    ));

    persist_probability_calibration_model(&path, &model).unwrap();
    let restored = load_probability_calibration_model(&path).unwrap().unwrap();

    assert_eq!(restored.version, model.version);
    assert_eq!(restored.simulation_version, model.simulation_version);
    assert_eq!(restored.trained_through_ms, model.trained_through_ms);
    assert_eq!(
        restored.eligible_settlement_count,
        model.eligible_settlement_count
    );
    assert!((restored.intercept - model.intercept).abs() < 1e-12);
    assert!((restored.slope - model.slope).abs() < 1e-12);
    assert!((restored.validation_raw_brier - model.validation_raw_brier).abs() < 1e-12);
    std::fs::remove_file(path).unwrap();
}

#[test]
fn heartbeat_shows_only_final_probability_and_honest_calibration_state() {
    let estimate = apply_probability_calibration(0.72, None, 9).unwrap();

    let line = format_final_probability_heartbeat_line(
        Some(&estimate),
        MonteCarloHeartbeatStatusV1::Observing,
    );

    assert!(line.contains("十分钟结算概率 UP 72.0% / DOWN 28.0%"));
    assert!(line.contains("结构概率·尚未经验校准"));
    assert!(line.contains("有效结算9"));
    assert!(!line.contains("期望"));
    assert!(!line.contains("开仓"));
    assert!(!line.contains("分数"));
}
