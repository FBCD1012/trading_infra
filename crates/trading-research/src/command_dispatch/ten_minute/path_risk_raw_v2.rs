use crate::{command_cli::TenMinutePathRiskRawV2OosCommand, ten_minute_path_risk_v2::*};

pub(super) fn dispatch(command: TenMinutePathRiskRawV2OosCommand) -> anyhow::Result<()> {
    let now = chrono::Utc::now().timestamp_millis();
    let (label, state, report, added, settled) = match command {
        TenMinutePathRiskRawV2OosCommand::Init {
            candidate_dir,
            feature_tape,
            settlement_tape,
            output_dir,
        } => {
            let identity = initialize_path_risk_v2_raw_oos_at(
                &candidate_dir,
                &feature_tape,
                &settlement_tape,
                &output_dir,
                now,
            )?;
            println!(
                "[冻结] 原始路径 · 首个完整窗口={} · 独立输出={}",
                identity.oos_start_ms,
                output_dir.display()
            );
            (
                "已初始化",
                load_path_risk_v2_raw_state(&output_dir)?,
                load_path_risk_v2_raw_report(&output_dir)?,
                0,
                0,
            )
        }
        TenMinutePathRiskRawV2OosCommand::Update { output_dir } => {
            let update = update_path_risk_v2_raw_oos_at(&output_dir, now)?;
            (
                "已更新",
                update.state,
                update.report,
                update.added_predictions,
                update.added_settlements,
            )
        }
        TenMinutePathRiskRawV2OosCommand::Status { output_dir } => (
            "状态",
            load_path_risk_v2_raw_state(&output_dir)?,
            load_path_risk_v2_raw_report(&output_dir)?,
            0,
            0,
        ),
    };
    anyhow::ensure!(
        state.identity_sha256 == report.identity_sha256
            && state.events.len() == report.prediction_rows,
        "Path Risk raw-only state/report changed during read; retry status"
    );
    println!("[PathRisk V2 RAW OOS] {label} · 原始路径 · RESEARCH ONLY · NO TRADE");
    println!(
        "预测={} · 已结算={} · 完整窗口={} · 新增预测={added} · 新增结算={settled}",
        report.prediction_rows, report.complete_rows, report.complete_windows
    );
    let pending = state
        .events
        .iter()
        .filter(|event| event.settlement.is_none())
        .count();
    let overdue = state
        .events
        .iter()
        .filter(|event| {
            event.settlement.is_none() && now > event.prediction.target_settlement_ms + 30_000
        })
        .count();
    println!(
        "待结算={pending} · 逾期待核查={overdue} · 发布门禁={}",
        if report.release_ready {
            "通过"
        } else {
            "未通过"
        }
    );
    println!(
        "阻断={}",
        if report.blockers.is_empty() {
            "无".into()
        } else {
            report.blockers.join(" | ")
        }
    );
    Ok(())
}
