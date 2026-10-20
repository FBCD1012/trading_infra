//! Terminal projection of frozen joint OOS records; never used for inference.
use crate::fixed_joint_oos::{Prediction, Settlement};
use chrono::{Local, TimeZone};
use std::collections::BTreeSet;

/// Project the persisted report for this frozen, uncalibrated joint model.
/// Sample admission and metric calculation remain exclusively in JointOos.
pub fn evaluation_card(
    report: &serde_json::Value,
    expected_model_sha256: &str,
) -> anyhow::Result<String> {
    use anyhow::{ensure, Context};
    ensure!(
        report["schema_version"].as_str() == Some(crate::fixed_joint_oos::PROTOCOL)
            && report["model_sha256"].as_str() == Some(expected_model_sha256)
            && report["future_oos"].as_bool() == Some(true)
            && report["calibrated"].as_bool() == Some(false)
            && report["actionable"].as_bool() == Some(false),
        "joint evaluation report identity or protocol mismatch"
    );
    let count = |field: &str| {
        report[field]
            .as_u64()
            .with_context(|| format!("joint evaluation report missing count: {field}"))
    };
    let scored = count("scored_windows")?;
    let pending = count("pending")?;
    let flat = count("flat_windows")?;
    let unavailable = count("unavailable_settlements")?;
    let metrics = &report["metrics"]["interactive_path"];
    ensure!(
        if scored == 0 {
            metrics.is_null()
        } else {
            metrics["events"].as_u64() == Some(scored)
        },
        "joint evaluation report scored sample mismatch"
    );
    let metric = |field: &str, upper: f64| {
        if scored == 0 {
            return "不可用".to_owned();
        }
        metrics[field]
            .as_f64()
            .filter(|v| v.is_finite() && *v >= 0.0 && *v <= upper)
            .map_or_else(|| "不可用".into(), |v| format!("{v:.4}"))
    };
    let auc = if scored > 0 && metrics.get("auc").is_some_and(|v| v.is_null()) {
        "不可用（尚未包含涨跌两类样本）".into()
    } else {
        metric("auc", 1.0)
    };
    Ok(format!(
        "【路径交互联合｜实时 OOS 累计评估】\n有效结算窗口：{scored}｜待结算：{pending}｜平价：{flat}｜不可用结算：{unavailable}\nLog Loss ↓：{}｜AUC ↑：{auc}\nBrier ↓：{}｜ECE ↓：{}\n口径：真实十分钟结算后评分｜未校准｜ECE为10分箱｜仅供研究",
        metric("log_loss", f64::MAX),
        metric("brier", 1.0),
        metric("ece_10_bins", 1.0),
    ))
}

fn timestamp(ms: i64) -> String {
    Local.timestamp_millis_opt(ms).single().map_or_else(
        || "时间不可用".into(),
        |t| t.format("%Y-%m-%d %H:%M:%S").to_string(),
    )
}

/// Transient status stays on one physical terminal row, even on narrow terminals.
/// Restore autowrap immediately so later prediction/settlement panels wrap normally.
pub fn live_line(line: &str) -> String {
    format!(
        "\r\x1b[2K\x1b[?7l{}\x1b[?7h",
        line.replace(['\r', '\n'], " ")
    )
}

pub fn status_notice(
    interactive: bool,
    status: &str,
    last_ms: Option<i64>,
    now: i64,
) -> Option<String> {
    if interactive || last_ms.is_some_and(|last| now.saturating_sub(last) < 30_000) {
        None
    } else {
        Some(status_line(status))
    }
}
pub fn waiting_line(p: &serde_json::Value, now: i64) -> String {
    let active = p["prediction_due_ms"].as_i64();
    let due = active.or_else(|| p["next_attempt_ms"].as_i64());
    let remaining = due.map(|d| (d.saturating_sub(now).max(0) + 999) / 1000);
    let clock = remaining
        .map(|s| format!("{:02}:{:02}", s / 60, s % 60))
        .unwrap_or_else(|| "--".into());
    let reason = match p["last_rejection"].as_str() {
        None | Some("T0_LATE_OR_NOT_PROSPECTIVE") => String::new(),
        Some(reason) => format!("｜最近异常 {reason}"),
    };
    format!(
        "[运行] 输入{}｜{} {}｜剩余{}｜路径点 {}/181{}",
        match p["input_healthy"].as_bool() {
            Some(true) => "合格",
            Some(false) => "不合格",
            None => "未知",
        },
        if active.is_some() {
            "计划判定"
        } else {
            "下一窗口尝试"
        },
        due.map(timestamp).unwrap_or_else(|| "--".into()),
        clock,
        p["points"].as_u64().unwrap_or(0),
        format!(
            "{}{}",
            p["last_trade_age_ms"]
                .as_i64()
                .map(|ms| format!("｜上笔成交 {:.1}s", ms as f64 / 1000.))
                .unwrap_or_default(),
            reason
        )
    )
}

// A presentation label for the larger side of the existing frozen probability,
// not a second forecast, confidence threshold, admission rule or trading signal.
pub(crate) fn direction(probability: f64) -> &'static str {
    if !probability.is_finite() || !(0.0..=1.0).contains(&probability) {
        "不可用"
    } else if probability > 0.5 {
        "上涨 ↑"
    } else if probability < 0.5 {
        "下跌 ↓"
    } else {
        "无倾向"
    }
}

pub fn prediction_card(p: &Prediction) -> String {
    let label = direction(p.interactive_probability);
    let probabilities = if label == "不可用" {
        "概率：不可用".into()
    } else {
        format!(
            "上涨概率：{:.1}%｜下跌概率：{:.1}%",
            p.interactive_probability * 100.,
            (1. - p.interactive_probability) * 100.
        )
    };
    let seconds = remaining_seconds(p, p.prediction_time_ms);
    format!(
        "【BTCUSDT｜最终方向预测】\n窗口：{} → {}\n起始基准价：{:.2}\n预测方向：{}\n{}\n预测生成：{}\n目标结算：{}\n生成时距离结算：{:02}:{:02}\n模型：路径交互联合｜{}｜OOS研究中\n含义：窗口终点相对起始基准价的方向，不是一路上涨/下跌\n仅供研究｜NO TRADE",
        timestamp(p.window_start_ms),
        timestamp(p.target_settlement_ms),
        p.strike_price,
        label,
        probabilities,
        timestamp(p.prediction_time_ms),
        timestamp(p.target_settlement_ms),
        seconds / 60,
        seconds % 60,
        if p.calibrated {
            "已校准"
        } else {
            "未校准"
        }
    )
}

pub fn settlement_line(s: &Settlement, p: Option<&Prediction>) -> String {
    let predicted = p.map_or("不可用", |p| direction(p.interactive_probability));
    let (actual, result) = match s.settled_up {
        Some(up) => (
            if up { "上涨 ↑" } else { "下跌 ↓" },
            match predicted {
                "上涨 ↑" if up => "命中",
                "下跌 ↓" if !up => "命中",
                "上涨 ↑" | "下跌 ↓" => "未命中",
                "无倾向" => "无方向倾向",
                _ => "不可评估",
            },
        ),
        None if s.flat => ("平价", "不计二元评分"),
        None => ("不可用", "不可评估"),
    };
    let reason = s
        .unavailable_reason
        .as_ref()
        .map_or(String::new(), |r| format!("｜原因：{r}"));
    format!(
        "[结算] 终点={}｜预测：{}｜实际：{}｜结果：{}{}",
        timestamp(s.target_settlement_ms),
        predicted,
        actual,
        result,
        reason
    )
}

pub fn status_line(status: &str) -> String {
    match status {
        "DEGRADED:T0_LATE_OR_NOT_PROSPECTIVE" => {
            "[等待] 下一完整十分钟窗口｜启动前窗口已跳过".into()
        }
        "WARMING_UP" => "[等待] 分钟线/成交缓存就绪｜预测不可用".into(),
        "RESEARCH_INPUT_HEALTHY_WAITING_NEXT_WINDOW" => {
            "[等待] 成交流输入合格｜等待下一完整窗口".into()
        }
        "COLLECTING" => "[采集] 当前窗口｜等待第三分钟联合预测".into(),
        "PREDICTED" => "[预测] 联合概率已冻结｜等待窗口终点结算".into(),
        "STOPPED" => "[停止] 联合 OOS 已退出".into(),
        _ => format!("[受限] {status}｜未产生新预测，已有预测不改写"),
    }
}

fn remaining_seconds(p: &Prediction, now: i64) -> i64 {
    let remaining_ms = p.target_settlement_ms.saturating_sub(now).max(0);
    remaining_ms / 1000 + i64::from(remaining_ms % 1000 != 0)
}

pub fn countdown_line(p: &Prediction, now: i64, status: &str) -> String {
    let seconds = remaining_seconds(p, now);
    let remaining = if seconds == 0 {
        "等待结算".into()
    } else {
        format!("距离结算：{:02}:{:02}", seconds / 60, seconds % 60)
    };
    let health = if status.starts_with("DEGRADED:") {
        format!("｜数据受限：{}", status.trim_start_matches("DEGRADED:"))
    } else {
        String::new()
    };
    format!(
        "[倒计时] 预测已冻结｜终点={}｜{}{}",
        timestamp(p.target_settlement_ms),
        remaining,
        health
    )
}

pub fn pending_prediction<'a>(
    predictions: &'a [Prediction],
    settlements: &[Settlement],
) -> Option<&'a Prediction> {
    let settled: BTreeSet<&str> = settlements.iter().map(|s| s.event_id.as_str()).collect();
    predictions
        .iter()
        .rev()
        .find(|p| !settled.contains(p.event_id.as_str()))
}

#[cfg(test)]
mod tests {
    #[test]
    fn transient_output_never_scrolls_or_emits_status_transitions() {
        assert_eq!(
            status_notice(true, "DEGRADED:SECOND_TRADE_STALE", None, 0),
            None
        );
        assert_eq!(status_notice(false, "COLLECTING", Some(1000), 2000), None);
        assert!(status_notice(false, "COLLECTING", Some(1000), 31000).is_some());
        let line = live_line("运行｜输入合格");
        assert!(line.starts_with("\r\x1b[2K\x1b[?7l"));
        assert!(line.ends_with("\x1b[?7h"));
        assert!(!line.contains('\n'));
    }
    #[test]
    fn startup_skip_is_not_presented_as_rejection() {
        let p = serde_json::json!({"input_healthy":true,"next_attempt_ms":1801000,"points":0,"last_rejection":"T0_LATE_OR_NOT_PROSPECTIVE"});
        let line = super::waiting_line(&p, 1741000);
        assert!(!line.contains("拒绝"));
        assert!(!line.contains("T0_LATE"));
        assert!(line.contains("01:00"));
        assert!(!super::status_line("RESEARCH_INPUT_HEALTHY_WAITING_NEXT_WINDOW").contains("拒绝"));
    }
    #[test]
    fn waiting_progress_is_visible_without_a_prediction() {
        let p = serde_json::json!({"status":"RESEARCH_INPUT_HEALTHY_WAITING_NEXT_WINDOW","input_healthy":true,"next_attempt_ms":1801000,"prediction_due_ms":null,"points":0,"last_rejection":"SECOND_TRADE_STALE"});
        let line = super::waiting_line(&p, 1741000);
        assert!(line.contains("01:00"));
        assert!(line.contains("SECOND_TRADE_STALE"));
        assert!(line.contains("下一窗口"));
        assert!(!line.contains('\n'));
    }
    use super::*;
    fn prediction(probability: f64) -> Prediction {
        Prediction {
            schema_version: "fixed_joint_future_oos.v1".into(),
            event_id: "window-1".into(),
            window_start_ms: 1789615200000,
            target_settlement_ms: 1789615800000,
            prediction_time_ms: 1789615381500,
            model_sha256: "a".repeat(64),
            build_sha: "b".repeat(64),
            session_id: "session".into(),
            run_id: "run".into(),
            source_session_id: None,
            source_run_id: None,
            source_event_id: None,
            strike_price: 100000.,
            m0_volatility_bps: 10.,
            m0_available_at_ms: 1789615201000,
            m0_source_tier: "cached".into(),
            phases: vec![],
            p2: 0.581,
            p3: 0.603,
            path_features: vec![],
            no_path_probability: Some(0.6),
            dynamic_inputs: None,
            dynamic_input_rejection: None,
            interactive_probability: probability,
            calibrated: false,
            actionable: false,
        }
    }
    fn settlement() -> Settlement {
        Settlement {
            event_id: "window-1".into(),
            target_settlement_ms: 1789615800000,
            recorded_at_ms: 1789615801500,
            price: Some(100010.),
            source_as_of_ms: Some(1789615800000),
            received_at_ms: Some(1789615801000),
            settled_up: Some(true),
            flat: false,
            unavailable_reason: None,
            actionable: false,
        }
    }
    #[test]
    fn card_shows_only_joint_probability_and_original_target() {
        let p = prediction(0.624);
        let text = prediction_card(&p);
        assert!(text.contains("预测方向：上涨 ↑"));
        assert!(text.contains("上涨概率：62.4%｜下跌概率：37.6%"));
        assert!(text.contains("起始基准价：100000.00"));
        assert!(text.contains("未校准｜OOS研究中"));
        assert!(text.contains("不是一路上涨/下跌"));
        assert!(text.contains("生成时距离结算：06:59"));
        assert!(!text.contains("M2") && !text.contains("M3"));
        assert!(countdown_line(&p, p.prediction_time_ms, "PREDICTED").contains("06:59"));
    }
    #[test]
    fn down_tie_and_invalid_do_not_fabricate_direction() {
        assert!(prediction_card(&prediction(0.3)).contains("预测方向：下跌 ↓"));
        assert!(prediction_card(&prediction(0.5)).contains("预测方向：无倾向"));
        for value in [f64::NAN, f64::INFINITY, -0.1, 1.1] {
            let text = prediction_card(&prediction(value));
            assert!(text.contains("概率：不可用"));
            assert!(!text.contains("50.0%"));
        }
    }
    #[test]
    fn normal_startup_skip_is_not_reported_as_healthy_or_broken_feed() {
        assert_eq!(
            status_line("DEGRADED:T0_LATE_OR_NOT_PROSPECTIVE"),
            "[等待] 下一完整十分钟窗口｜启动前窗口已跳过"
        );
        assert_eq!(
            status_line("COLLECTING"),
            "[采集] 当前窗口｜等待第三分钟联合预测"
        );
        assert!(status_line("DEGRADED:AGGTRADE_SEQUENCE_GAP_OR_CAPACITY")
            .contains("AGGTRADE_SEQUENCE_GAP_OR_CAPACITY"));
    }
    #[test]
    fn countdown_waits_for_actual_settlement_and_preserves_health_blocker() {
        let p = prediction(0.624);
        assert!(countdown_line(&p, p.target_settlement_ms + 500, "PREDICTED").contains("等待结算"));
        let text = countdown_line(&p, p.prediction_time_ms, "DEGRADED:SOURCE_DISCONNECTED");
        assert!(text.contains("预测已冻结"));
        assert!(text.contains("SOURCE_DISCONNECTED"));
    }
    #[test]
    fn actual_outcomes_distinguish_hit_flat_and_unavailable() {
        let p = prediction(0.624);
        let mut s = settlement();
        assert!(settlement_line(&s, Some(&p)).contains("实际：上涨 ↑｜结果：命中"));
        s.settled_up = Some(false);
        assert!(settlement_line(&s, Some(&p)).contains("结果：未命中"));
        s.settled_up = None;
        s.flat = true;
        assert!(settlement_line(&s, Some(&p)).contains("实际：平价｜结果：不计二元评分"));
        s.flat = false;
        s.unavailable_reason = Some("SETTLEMENT_LATE".into());
        let text = settlement_line(&s, Some(&p));
        assert!(text.contains("实际：不可用") && text.contains("SETTLEMENT_LATE"));
        assert!(!text.contains("结果：未命中"));
        assert!(settlement_line(&settlement(), Some(&prediction(0.5))).contains("结果：无方向倾向"));
    }
    #[test]
    fn recovered_pending_prediction_is_hidden_only_after_matching_settlement() {
        let p = vec![prediction(0.624)];
        assert!(pending_prediction(&p, &[]).is_some());
        let mut other = settlement();
        other.event_id = "other".into();
        assert!(pending_prediction(&p, &[other]).is_some());
        assert!(pending_prediction(&p, &[settlement()]).is_none());
    }
}
