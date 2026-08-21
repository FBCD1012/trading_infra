use std::path::Path;

use chrono::{Local, TimeZone};

use trading_research::ten_minute_m0_lead5m_oos::{
    Lead5mFutureReadinessV1, Lead5mFutureReportV1, Lead5mFutureSessionV1, Lead5mFutureStateV1,
    Lead5mFutureVolatilityBucketV1, load_lead5m_future_report, load_lead5m_future_state,
};

pub fn format_lead5m_future_report(
    state: &Lead5mFutureStateV1,
    report: &Lead5mFutureReportV1,
) -> String {
    let identity = &state.identity;
    let status = match report.readiness {
        Lead5mFutureReadinessV1::WaitingFutureSamples => "等待未来样本",
        Lead5mFutureReadinessV1::Accumulating => "Lead5m信号验证中",
        Lead5mFutureReadinessV1::RankingSignalPassed => "Lead5m排序信号通过",
        Lead5mFutureReadinessV1::SignalFailed => "Lead5m信号失效",
    };
    let session_count = |session| report.session_counts.get(&session).copied().unwrap_or(0);
    let volatility_count = |bucket| report.volatility_counts.get(&bucket).copied().unwrap_or(0);
    let auc_interval = report
        .bootstrap
        .auc
        .as_ref()
        .map(|interval| format!("{:.4}–{:.4}", interval.lower, interval.upper))
        .unwrap_or_else(|| "不可用".into());
    let blockers = if report.blockers.is_empty() {
        "无".to_string()
    } else {
        report.blockers.join("；")
    };
    [
        format!("[Lead5m未来OOS] {status}"),
        format!(
            "冻结：{} · 参考数据={} · 协议={}",
            format_clock(identity.frozen_at_ms),
            identity.reference_dataset_id,
            identity.validation_protocol_version,
        ),
        format!(
            "进度：事件 {}/{} · 跨度 {:.1}/{:.0}小时",
            report.admitted_events,
            identity.requirements.min_future_events,
            report.elapsed_hours,
            identity.requirements.min_future_span_hours,
        ),
        format!(
            "时段：亚洲 {} · 欧洲 {} · 美洲 {}（每组至少{}）",
            session_count(Lead5mFutureSessionV1::Asia),
            session_count(Lead5mFutureSessionV1::Europe),
            session_count(Lead5mFutureSessionV1::Us),
            identity.requirements.min_events_per_session,
        ),
        format!(
            "波动：低 {} · 中 {} · 高 {}（每组至少{}）",
            volatility_count(Lead5mFutureVolatilityBucketV1::Low),
            volatility_count(Lead5mFutureVolatilityBucketV1::Mid),
            volatility_count(Lead5mFutureVolatilityBucketV1::High),
            identity.requirements.min_events_per_volatility_bucket,
        ),
        format!(
            "主动报价：Brier {:.6} · Log Loss {:.6} · AUC {} · AUC区间 {}",
            report.active_quote.brier,
            report.active_quote.log_loss,
            optional_metric(report.active_quote.auc),
            auc_interval,
        ),
        format!(
            "对照：固定0.5 Brier {:.6} · 冻结训练常数 Brier {:.6} · 原始结构 Brier {:.6}",
            report.fixed_half.brier, report.frozen_training_rate.brier, report.raw_structural.brier,
        ),
        format!(
            "校准：ECE {:.6} · 截距 {} · 斜率 {} · 高置信样本 {} · 高置信错判率 {}",
            report.calibration.ece,
            optional_metric(report.calibration.intercept),
            optional_metric(report.calibration.slope),
            report.calibration.high_confidence_events,
            optional_percent(report.calibration.high_confidence_wrong_rate),
        ),
        format!("阻断：{blockers}"),
        "概率状态：研究专用 · 未生成校准概率模型 · 未接入执行链路".into(),
    ]
    .join("\n")
}

pub fn format_lead5m_future_files(output_dir: &Path) -> anyhow::Result<String> {
    let state = load_lead5m_future_state(output_dir)?;
    let report = load_lead5m_future_report(output_dir)?;
    Ok(format_lead5m_future_report(&state, &report))
}

pub async fn run_lead5m_future_status(
    output_dir: &Path,
    watch: bool,
    interval_ms: u64,
) -> anyhow::Result<()> {
    anyhow::ensure!(interval_ms > 0, "Lead5m status interval must be positive");
    loop {
        println!("{}", format_lead5m_future_files(output_dir)?);
        if !watch {
            return Ok(());
        }
        tokio::time::sleep(std::time::Duration::from_millis(interval_ms)).await;
    }
}

fn optional_metric(value: Option<f64>) -> String {
    value
        .map(|value| format!("{value:.6}"))
        .unwrap_or_else(|| "不可用".into())
}

fn optional_percent(value: Option<f64>) -> String {
    value
        .map(|value| format!("{:.1}%", value * 100.0))
        .unwrap_or_else(|| "不可用".into())
}

fn format_clock(timestamp_ms: i64) -> String {
    Local
        .timestamp_millis_opt(timestamp_ms)
        .single()
        .map(|time| time.format("%Y-%m-%d %H:%M:%S").to_string())
        .unwrap_or_else(|| timestamp_ms.to_string())
}
