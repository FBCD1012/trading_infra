use super::super::*;

pub(super) fn dispatch_path_risk_v2_oos(
    command: TenMinutePathRiskV2OosCommand,
) -> anyhow::Result<()> {
    match command {
        TenMinutePathRiskV2OosCommand::Init {
            candidate_dir,
            feature_tape,
            settlement_tape,
            output_dir,
        } => {
            ten_minute_path_risk_v2::initialize_path_risk_v2_future_oos(
                &candidate_dir,
                &feature_tape,
                &settlement_tape,
                &output_dir,
            )?;
            let state = ten_minute_path_risk_v2::load_path_risk_v2_future_state(&output_dir)?;
            let report = ten_minute_path_risk_v2::load_path_risk_v2_future_report(&output_dir)?;
            print_path_risk_v2_future_oos("已初始化", &state, &report, 0, 0);
            println!("运行目录 {}", output_dir.display());
        }
        TenMinutePathRiskV2OosCommand::Update { output_dir } => {
            let update = ten_minute_path_risk_v2::update_path_risk_v2_future_oos(&output_dir)?;
            print_path_risk_v2_future_oos(
                "已更新",
                &update.state,
                &update.report,
                update.added_predictions,
                update.added_settlements,
            );
        }
        TenMinutePathRiskV2OosCommand::Status { output_dir } => {
            let state = ten_minute_path_risk_v2::load_path_risk_v2_future_state(&output_dir)?;
            let report = ten_minute_path_risk_v2::load_path_risk_v2_future_report(&output_dir)?;
            anyhow::ensure!(
                state.identity_sha256 == report.identity_sha256,
                "Path Risk V2 Future OOS state/report identity mismatch"
            );
            print_path_risk_v2_future_oos("状态", &state, &report, 0, 0);
        }
    }
    Ok(())
}

fn print_path_risk_v2_future_oos(
    label: &str,
    state: &ten_minute_path_risk_v2::PathRiskV2FutureOosStateV1,
    report: &ten_minute_path_risk_v2::PathRiskV2FutureOosReportV1,
    added_predictions: usize,
    added_settlements: usize,
) {
    println!("[PathRisk V2 OOS] {label} · RESEARCH ONLY · NO TRADE");
    println!(
        "预测={} · 已结算={} · 完整窗口={} · 新增预测={} · 新增结算={}",
        report.prediction_rows,
        report.complete_rows,
        report.complete_windows,
        added_predictions,
        added_settlements
    );
    let latest = state.events.last().map_or("等待首个实时特征", |event| {
        if event.settlement.is_some() {
            "最新事件已结算"
        } else {
            "最新预测等待结算"
        }
    });
    println!(
        "状态={latest} · 发布门禁={}",
        if report.release_ready {
            "通过"
        } else {
            "未通过"
        }
    );
    println!(
        "阻断={}",
        if report.blockers.is_empty() {
            "无".to_string()
        } else {
            report.blockers.join(" | ")
        }
    );
}

pub(super) fn print_path_risk_v2_volatility_training(
    output: &ten_minute_path_risk_v2::V2VolatilityHeadOutput,
) {
    println!("[PathRisk V2] 剩余波动与路径分位数 · 历史预训练 · RESEARCH ONLY · NO TRADE");
    for report in &output.report.phase_reports {
        let phase = match report.phase {
            ten_minute_path_risk_v2::PathRiskV2Phase::M2 => "M2",
            ten_minute_path_risk_v2::PathRiskV2Phase::M3 => "M3",
        };
        let v1 = report
            .v1_holdout_pinball
            .map_or_else(|| "N/A".to_string(), |value| format!("{value:.6}"));
        println!(
            "{phase} · 尺度={:?} · 分位模型={} · holdout={:.6} · 常数基线={:.6} · V1={v1}",
            report.selected_scale,
            output
                .phase_models
                .iter()
                .find(|model| model.phase == report.phase)
                .map_or("N/A", |model| model.selected_algorithm.as_str()),
            report.selected_holdout_pinball,
            report.phase_baseline_holdout_pinball,
        );
    }
    for comparison in output
        .coverage_report
        .comparisons
        .iter()
        .filter(|comparison| {
            comparison.regime.is_none()
                && (comparison.quantile == 0.8 || comparison.quantile == 0.95)
        })
    {
        let phase = match comparison.phase {
            ten_minute_path_risk_v2::PathRiskV2Phase::M2 => "M2",
            ten_minute_path_risk_v2::PathRiskV2Phase::M3 => "M3",
        };
        let side = match comparison.side {
            ten_minute_path_risk_v2::PathSideV1::Upper => "上冲",
            ten_minute_path_risk_v2::PathSideV1::Lower => "下探",
        };
        if let (Some(raw), Some(calibrated)) = (&comparison.raw, &comparison.calibrated) {
            println!(
                "{phase} {side} P{:.0} · 覆盖率 {:.1}%→{:.1}% · 目标 {:.1}% · Pinball {:.6}→{:.6}",
                comparison.quantile * 100.0,
                raw.empirical_coverage * 100.0,
                calibrated.empirical_coverage * 100.0,
                comparison.quantile * 100.0,
                raw.pinball_loss,
                calibrated.pinball_loss,
            );
        }
    }
    println!(
        "历史覆盖门禁={} · actionable=false · blockers={}",
        if output.coverage_report.historically_eligible_for_future_oos {
            "通过"
        } else {
            "未通过"
        },
        output.coverage_report.blockers.join(",")
    );
}
