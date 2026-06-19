use std::{
    fs::{self, OpenOptions},
    io::Write,
    path::Path,
};

use anyhow::Context;
use reqwest::Client;
use serde::Serialize;
use serde_json::json;

use crate::types::{LiquidityReadinessDiagnostics, MarketDecision};

pub fn format_alert(decision: &MarketDecision) -> String {
    let reasons = if decision.reasons.is_empty() {
        "none".to_string()
    } else {
        decision.reasons.join(" / ")
    };
    let structure = decision
        .market_structure_context
        .as_ref()
        .map(|context| {
            format!(
                "\n\n结构阶段: {:?}\n结构模板: {:?}\n安全垫: {:?}\n执行允许: {}\n触发位: {}\n确认位: {}\n开仓区: {}\n失效位: {}\n第一目标: {}\n流动性原因: {}",
                context.phase,
                context.setup_type,
                context.safety_buffer_grade,
                context.execution_allowed,
                optional_price(context.trigger_level),
                optional_price(context.confirmation_level),
                optional_zone(context.entry_zone),
                optional_price(context.invalidation_level),
                optional_price(context.first_target),
                context.liquidity_reason
            )
        })
        .unwrap_or_default();
    format!(
        "BTCUSDT 10m Market Filter\n\n等级: {}\n状态: {:?}\n方向: {:?}\n建议: {:?}\n严重度: {:?}\n分数: {}/100\n数据健康: {:?}\n原因: {}{}",
        decision.grade.label(),
        decision.state,
        decision.direction,
        decision.advice,
        decision.severity,
        decision.score,
        decision.data_health,
        reasons,
        structure
    )
}

fn optional_price(value: Option<f64>) -> String {
    value
        .map(|price| format!("{price:.2}"))
        .unwrap_or_else(|| "-".to_string())
}

fn optional_zone(value: Option<crate::market_structure::PriceZone>) -> String {
    value
        .map(|zone| format!("{:.2}-{:.2}", zone.low, zone.high))
        .unwrap_or_else(|| "-".to_string())
}

pub async fn send_telegram_message(token: &str, chat_id: &str, text: &str) -> anyhow::Result<()> {
    let client = Client::new();
    client
        .post(format!("https://api.telegram.org/bot{token}/sendMessage"))
        .json(&json!({
            "chat_id": chat_id,
            "text": text,
        }))
        .send()
        .await
        .context("failed to send telegram message")?
        .error_for_status()
        .context("telegram returned error status")?;
    Ok(())
}

pub fn append_decision_log(
    path: impl AsRef<Path>,
    decision: &MarketDecision,
) -> anyhow::Result<()> {
    append_jsonl(path, decision)
}

pub fn append_liquidity_readiness_log(
    path: impl AsRef<Path>,
    diagnostics: &LiquidityReadinessDiagnostics,
) -> anyhow::Result<()> {
    append_jsonl(path, diagnostics)
}

fn append_jsonl<T: Serialize>(path: impl AsRef<Path>, value: &T) -> anyhow::Result<()> {
    let path = path.as_ref();
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .with_context(|| format!("failed to create {}", parent.display()))?;
    }
    let mut file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .with_context(|| format!("failed to open {}", path.display()))?;
    let line = serde_json::to_string(value).context("failed to serialize jsonl entry")?;
    writeln!(file, "{line}").context("failed to append decision log")?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use chrono::Utc;

    use crate::types::{
        AlertSeverity, DataHealth, FeatureSnapshot, LiquidityReadinessDiagnostics, MarketAdvice,
        MarketDecision, MarketDirection, MarketGrade, MarketState, OiState,
    };

    use super::{append_liquidity_readiness_log, format_alert};

    #[test]
    fn alert_format_contains_expected_fields() {
        let text = format_alert(&MarketDecision {
            ts: 1,
            window_start: 0,
            scan_minute: 5,
            data_health: DataHealth::Ready,
            grade: MarketGrade::C,
            state: MarketState::LiquiditySweep,
            direction: MarketDirection::Long,
            advice: MarketAdvice::NoTrade,
            severity: AlertSeverity::Warning,
            score: 48,
            oi_state: OiState::ShortCovering,
            reasons: vec!["fakeout rate is high".into()],
            alpha_decision: None,
            alpha_candidates: Vec::new(),
            market_structure_context: None,
            liquidity_context: None,
            features: FeatureSnapshot::default(),
        });
        assert!(text.contains("等级: C"));
        assert!(text.contains("建议: NoTrade"));
        assert!(text.contains("原因: fakeout rate is high"));
    }

    #[test]
    fn alert_format_includes_market_structure_context() {
        let text = format_alert(&MarketDecision {
            ts: 1,
            window_start: 0,
            scan_minute: 5,
            data_health: DataHealth::Ready,
            grade: MarketGrade::B,
            state: MarketState::LiquiditySweep,
            direction: MarketDirection::Long,
            advice: MarketAdvice::SmallSize,
            severity: AlertSeverity::Warning,
            score: 70,
            oi_state: OiState::Healthy,
            reasons: vec![],
            alpha_decision: None,
            alpha_candidates: Vec::new(),
            market_structure_context: Some(crate::market_structure::MarketStructureContext {
                setup_type: crate::market_structure::SetupType::LowerSweepFailureLong,
                phase: crate::market_structure::MarketStructurePhase::EntryWindowOpen,
                trigger_level: Some(99_000.0),
                confirmation_level: Some(99_050.0),
                entry_zone: Some(crate::market_structure::PriceZone {
                    low: 99_000.0,
                    high: 99_150.0,
                }),
                invalidation_level: Some(98_920.0),
                first_target: Some(99_700.0),
                safety_buffer_grade: crate::market_structure::SafetyBufferGrade::A,
                liquidity_reason: "下沿承接确认".to_string(),
                execution_allowed: true,
            }),
            liquidity_context: None,
            features: FeatureSnapshot::default(),
        });

        assert!(text.contains("结构阶段: EntryWindowOpen"));
        assert!(text.contains("安全垫: A"));
        assert!(text.contains("执行允许: true"));
        assert!(text.contains("触发位: 99000.00"));
    }

    #[test]
    fn appends_liquidity_readiness_diagnostics_as_jsonl() {
        let path = std::env::temp_dir().join(format!(
            "liquidity-readiness-{}-{}.jsonl",
            std::process::id(),
            Utc::now().timestamp_nanos_opt().unwrap_or_default()
        ));
        let diagnostics = LiquidityReadinessDiagnostics {
            checked_at: Utc::now(),
            high_confidence_ready: false,
            waited_ms: 5_000,
            poll_count: 50,
            scan_minute: Some(0),
            grade: Some(MarketGrade::B),
            market_state: Some(MarketState::Chop),
            direction: Some(MarketDirection::Range),
            advice: Some(MarketAdvice::NoTrade),
            score: Some(60),
            decision_reasons: vec![
                "1m/5m trend alignment is weak".to_string(),
                "高可信盘口未就绪，跳过执行级分析".to_string(),
            ],
            snapshot_seen: true,
            blockers: vec!["missing_feed:book_ticker".to_string()],
            data_health: DataHealth::WarmingUp,
            data_confidence: Some(crate::liquidity::domain::types::DataConfidence::High),
            orderbook_status: Some(crate::liquidity::domain::types::OrderBookStatus::Ready),
            snapshot_execution_grade: Some(true),
            latency_execution_grade: Some(false),
            missing_feeds: vec!["book_ticker".to_string()],
            max_total_latency_ms: Some(80),
            max_orderbook_age_ms: Some(120),
            max_signal_latency_ms: 300,
            max_allowed_orderbook_age_ms: 300,
            depth_total_latency_ms: Some(80),
            agg_trade_total_latency_ms: Some(70),
            book_ticker_total_latency_ms: None,
            snapshot_generated_at: Some(Utc::now()),
        };

        append_liquidity_readiness_log(&path, &diagnostics).expect("append diagnostics");

        let raw = std::fs::read_to_string(&path).expect("read diagnostics log");
        let value: serde_json::Value = serde_json::from_str(raw.trim()).expect("diagnostics json");
        assert_eq!(value["high_confidence_ready"], false);
        assert_eq!(value["scan_minute"], 0);
        assert_eq!(value["grade"], "B");
        assert_eq!(
            value["decision_reasons"][0],
            "1m/5m trend alignment is weak"
        );
        assert_eq!(value["missing_feeds"][0], "book_ticker");
        assert_eq!(value["blockers"][0], "missing_feed:book_ticker");

        let _ = std::fs::remove_file(path);
    }
}
