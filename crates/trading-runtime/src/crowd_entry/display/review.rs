use super::*;

pub fn format_restored_freeze_card(
    symbol: &str,
    payload: &CrowdEntryMonteCarloSettlementPayload,
    now_ms: i64,
) -> Option<String> {
    if now_ms >= payload.target_ts_ms {
        return None;
    }
    let (probabilities, probability_status, eligible_settlements) =
        match payload.final_probability.as_ref() {
            Some(probability) => {
                let status = match probability.status {
                    ProbabilityCalibrationStatusV1::Structural => "结构概率 · 尚未经验校准",
                    ProbabilityCalibrationStatusV1::EmpiricallyCalibrated => "经验校准概率",
                };
                let samples = match probability.status {
                    ProbabilityCalibrationStatusV1::Structural => {
                        format!("{} · 当前不足以校准", probability.eligible_settlement_count)
                    }
                    ProbabilityCalibrationStatusV1::EmpiricallyCalibrated => {
                        format!("{} · 已用于经验校准", probability.eligible_settlement_count)
                    }
                };
                (
                    Some((probability.final_up, probability.final_down)),
                    status,
                    samples,
                )
            }
            None => (
                payload.monte_carlo.p_up.zip(payload.monte_carlo.p_down),
                "研究概率 · 未校准",
                "不可用 · 历史任务未保存校准计数".to_owned(),
            ),
        };
    let (frozen_probability, primary_direction) = probabilities.map_or_else(
        || ("不可用".to_owned(), "不可用".to_owned()),
        |(up, down)| {
            let frozen = format!("UP {:.1}% / DOWN {:.1}%", up * 100.0, down * 100.0);
            let primary = if up > down {
                format!("UP {:.1}%", up * 100.0)
            } else if down > up {
                format!("DOWN {:.1}%", down * 100.0)
            } else {
                "无明确方向 · UP/DOWN 各50.0%".to_owned()
            };
            (frozen, primary)
        },
    );
    let remaining_ms = payload.target_ts_ms.saturating_sub(now_ms);
    let remaining_secs = remaining_ms.saturating_add(999).div_euclid(1_000);
    Some(
        [
            format!(
                "┌─ [恢复冻结] {symbol} · {} ─────────",
                contract_window_label(payload.window_start_ms, payload.target_ts_ms)
            ),
            format!("│ 冻结预测       {frozen_probability}"),
            format!("│ 当前主方向     {primary_direction}"),
            format!("│ 概率状态       {probability_status}"),
            format!("│ 有效结算       {eligible_settlements}"),
            format!("│ 触发价格       {}", finite_price(payload.signal_price)),
            format!(
                "│ 固定结算       {} · 剩余{remaining_secs}秒",
                local_time(payload.target_ts_ms)
            ),
            "│ 恢复原因       程序重启 · 延续原冻结信号 · 不重新计算".to_owned(),
            "└──────────────────────────────────────────".to_owned(),
        ]
        .join("\n"),
    )
}

pub fn format_failure_review(
    sample: &ProbabilityAnalysisSampleV1,
    report: &FailurePatternReportV1,
) -> Option<String> {
    if sample.failed() != Some(true) {
        return None;
    }
    let predicted = if sample.final_p_up > 0.5 {
        "UP"
    } else {
        "DOWN"
    };
    let actual = if sample.event_up? { "UP" } else { "DOWN" };
    let mut lines = vec![format!(
        "[失败复盘] 预测 {predicted} {:.1}% · 实际 {actual}",
        sample.final_p_up.max(1.0 - sample.final_p_up) * 100.0
    )];
    let matched = matched_patterns(sample);
    if matched.is_empty() {
        lines.push("匹配规律：暂无预定义规律".to_owned());
        return Some(lines.join("\n"));
    }
    for pattern_id in matched.into_iter().take(3) {
        let Some(stats) = report
            .patterns
            .iter()
            .find(|stats| stats.pattern_id == pattern_id)
        else {
            continue;
        };
        lines.push(format!(
            "匹配规律：{} · 样本{} · 失败率{:.1}% · 状态={}",
            failure_pattern_label(pattern_id),
            stats.sample_count,
            stats.failure_rate * 100.0,
            failure_pattern_status_label(stats.status),
        ));
    }
    Some(lines.join("\n"))
}

fn failure_pattern_label(pattern: FailurePatternIdV1) -> &'static str {
    match pattern {
        FailurePatternIdV1::HighAbsorption => "高吸收",
        FailurePatternIdV1::FlowPriceConflict => "订单流与价格冲突",
        FailurePatternIdV1::OiDecline => "OI下降",
        FailurePatternIdV1::DepthAgainstPrediction => "盘口深度反向",
        FailurePatternIdV1::FlowReversal => "短长周期流量反转",
        FailurePatternIdV1::HighConfidenceLowVolatility => "高概率但低波动",
        FailurePatternIdV1::RapidRearm => "结算后快速重启",
        FailurePatternIdV1::HighAbsorptionAndOiDecline => "高吸收＋OI下降",
        FailurePatternIdV1::FlowPriceConflictAndDepthAgainst => "流价冲突＋盘口反向",
    }
}

fn failure_pattern_status_label(status: FailurePatternStatusV1) -> &'static str {
    match status {
        FailurePatternStatusV1::Insufficient => "样本不足",
        FailurePatternStatusV1::Candidate => "候选规律",
        FailurePatternStatusV1::InitiallyConfirmed => "初步确认",
    }
}
