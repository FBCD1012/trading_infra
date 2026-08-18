use std::{
    fs::{self, OpenOptions},
    io::Write,
    path::Path,
};

use anyhow::Context;
use reqwest::Client;
use serde::Serialize;
use serde_json::json;

use crate::{
    event_contract::{SETTLEMENT_HORIZON_MINUTES, STANDARD_WIN_R},
    types::{LiquidityReadinessDiagnostics, MarketDecision},
};

pub fn format_alert(decision: &MarketDecision) -> String {
    if let Some(alpha) = decision.alpha_decision.as_ref() {
        let liquidity = alpha
            .liquidity
            .as_ref()
            .map(|liquidity| {
                if liquidity.confirmed {
                    format!("通过(score={})", liquidity.score)
                } else if liquidity.blockers.is_empty() {
                    format!("未通过(score={})", liquidity.score)
                } else {
                    format!(
                        "未通过(score={})：{}",
                        liquidity.score,
                        liquidity.blockers.join("；")
                    )
                }
            })
            .unwrap_or_else(|| "等待盘口确认".to_string());
        let plan = alpha
            .plan
            .as_ref()
            .map(|plan| {
                format!(
                    "\n入场参考: {:.2}\n观察区: {:.2}-{:.2}\n固定结算: {}m\n收益: WIN +{:.1}R / LOSS -1.0R",
                    plan.entry_price,
                    plan.entry_zone_low,
                    plan.entry_zone_high,
                    SETTLEMENT_HORIZON_MINUTES,
                    STANDARD_WIN_R,
                )
            })
            .unwrap_or_default();
        let blockers = if alpha.blockers.is_empty() {
            "观察模式".to_string()
        } else {
            alpha.blockers.join("；")
        };
        return format!(
            "BTCUSDT Alpha\n\n方向: {:?}\n规则: {}\n参考等级: {}\n研究排序: {}/100\n参考先验EV: {:+.3}R\n参考胜率: {:.1}%\n数据健康: {:?}\n盘口确认: {}\n执行: false\n卡点: {}{}",
            alpha.signal.direction,
            alpha.signal.rule_label,
            alpha.signal.expectancy_grade.label(),
            alpha.signal.score,
            alpha.signal.expectancy_r,
            alpha.signal.win_rate * 100.0,
            decision.data_health,
            liquidity,
            blockers,
            plan
        );
    }
    format!(
        "BTCUSDT Alpha\n\nAlpha未命中\n行情噪音存在，持续过滤中\n数据健康: {:?}\n执行: false",
        decision.data_health
    )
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
    trading_infra::storage::managed_csv::with_path_lock(path, || {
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
    })
}

#[cfg(test)]
mod managed_writer_tests {
    use super::*;

    #[test]
    fn managed_jsonl_append_waits_for_the_path_writer_lock() {
        let path = std::env::temp_dir().join(format!(
            "managed-jsonl-{}-{}.jsonl",
            std::process::id(),
            chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default()
        ));
        let holder_path = path.clone();
        let writer_path = path.clone();
        let (locked_tx, locked_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let (done_tx, done_rx) = std::sync::mpsc::channel();
        let holder = std::thread::spawn(move || {
            trading_infra::storage::managed_csv::with_path_lock(&holder_path, || {
                locked_tx.send(()).expect("signal held JSONL path lock");
                release_rx.recv().expect("release JSONL path lock");
                Ok(())
            })
            .expect("hold JSONL path lock");
        });
        locked_rx.recv().expect("JSONL path lock acquired");

        let writer = std::thread::spawn(move || {
            append_jsonl(&writer_path, &serde_json::json!({"value": 1}))
                .expect("append managed JSONL");
            done_tx.send(()).expect("signal JSONL append done");
        });
        assert!(
            done_rx
                .recv_timeout(std::time::Duration::from_millis(100))
                .is_err(),
            "JSONL append must wait while rotation owns the path lock"
        );

        release_tx.send(()).expect("release JSONL path lock");
        done_rx
            .recv_timeout(std::time::Duration::from_secs(2))
            .expect("JSONL append completes after release");
        holder.join().expect("join JSONL lock holder");
        writer.join().expect("join JSONL writer");
        assert!(
            std::fs::read_to_string(&path)
                .unwrap()
                .contains("\"value\":1")
        );
        let _ = std::fs::remove_file(path);
    }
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
            alpha_window_event: None,
            alpha_triggered_now: Vec::new(),
            market_structure_context: None,
            liquidity_context: None,
            features: FeatureSnapshot::default(),
        });
        assert!(text.contains("BTCUSDT Alpha"));
        assert!(text.contains("Alpha未命中"));
        assert!(text.contains("行情噪音存在，持续过滤中"));
        assert!(text.contains("执行: false"));
        assert!(!text.contains("等级: C"));
        assert!(!text.contains("建议: NoTrade"));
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
            alpha_window_event: None,
            alpha_triggered_now: Vec::new(),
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

        assert!(text.contains("BTCUSDT Alpha"));
        assert!(text.contains("Alpha未命中"));
        assert!(!text.contains("结构阶段: EntryWindowOpen"));
        assert!(!text.contains("安全垫: A"));
        assert!(!text.contains("执行允许: true"));
        assert!(!text.contains("触发位: 99000.00"));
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
