use super::super::*;

pub fn dispatch_m4(command: TenMinuteM4Command) -> anyhow::Result<()> {
    match command {
        TenMinuteM4Command::Oos { command } => match command {
            TenMinuteM4OosCommand::Init {
                source_dir,
                model,
                output_dir,
            } => {
                let identity =
                    ten_minute_m4::initialize_m4_future_oos(&source_dir, &model, &output_dir)?;
                let state = ten_minute_m4::load_m4_future_state(&output_dir)?;
                let report = ten_minute_m4::load_m4_future_report(&output_dir)?;
                print_m4_future_oos_status(&identity, &state, &report, 0, 0, &output_dir);
            }
            TenMinuteM4OosCommand::Update { output_dir } => {
                let result = ten_minute_m4::update_m4_future_oos(&output_dir)?;
                let identity = ten_minute_m4::load_m4_future_identity(&output_dir)?;
                print_m4_future_oos_status(
                    &identity,
                    &result.state,
                    &result.report,
                    result.added_predictions,
                    result.newly_settled,
                    &output_dir,
                );
            }
            TenMinuteM4OosCommand::Status { output_dir } => {
                let identity = ten_minute_m4::load_m4_future_identity(&output_dir)?;
                let state = ten_minute_m4::load_m4_future_state(&output_dir)?;
                let report = ten_minute_m4::load_m4_future_report(&output_dir)?;
                anyhow::ensure!(
                    state.identity_sha256 == identity.identity_sha256
                        && report.identity_sha256 == identity.identity_sha256,
                    "M4 future OOS identity/state/report mismatch"
                );
                print_m4_future_oos_status(&identity, &state, &report, 0, 0, &output_dir);
            }
        },
    }
    Ok(())
}

fn print_m4_future_oos_status(
    identity: &ten_minute_m4::M4FutureOosIdentity,
    state: &ten_minute_m4::M4FutureOosState,
    report: &ten_minute_m4::M4FutureOosReport,
    added_predictions: usize,
    newly_settled: usize,
    output_dir: &Path,
) {
    println!("M4 固定十分钟 Future OOS · RESEARCH ONLY · NO TRADE · actionable=false");
    println!(
        "协议={} · OOS起点={} · 模型={} · 源身份={}",
        identity.target_protocol,
        identity.oos_start_ms,
        identity.model_artifact_sha256,
        identity.source_identity_sha256,
    );
    println!(
        "预测行={} · 已结算={} · 待结算={} · 完整双阶段事件={} · 本次新增={} · 本次结算={}",
        state.prediction_rows,
        state.settled_rows,
        state.pending_rows,
        report.paired_settled_events,
        added_predictions,
        newly_settled,
    );
    if let Some(diagnostics) = &report.diagnostics {
        print_m4_future_oos_metrics("整体", &diagnostics.overall);
        if let Some(metrics) = &diagnostics.m2 {
            print_m4_future_oos_metrics("M2头", metrics);
        }
        if let Some(metrics) = &diagnostics.m3 {
            print_m4_future_oos_metrics("M3头", metrics);
        }
    } else {
        println!("概率指标=等待启动后的真实结算样本");
    }
    println!(
        "阻断={} · 输出={}",
        if report.blockers.is_empty() {
            "无".to_string()
        } else {
            report.blockers.join(",")
        },
        output_dir.display(),
    );
}

fn print_m4_future_oos_metrics(label: &str, metrics: &ten_minute_m4::M4ProbabilityMetrics) {
    println!(
        "{label} · n={} · Brier={:.6} · LogLoss={:.6} · AUC={:.6} · ECE={:.6} · 高置信权重={:.1} · 高置信错判={}",
        metrics.row_count,
        metrics.brier,
        metrics.log_loss,
        metrics.auc,
        metrics.ece,
        metrics.high_confidence_event_weight,
        metrics.high_confidence_error_rate.map_or_else(
            || "N/A".to_string(),
            |value| format!("{:.1}%", value * 100.0)
        ),
    );
}
