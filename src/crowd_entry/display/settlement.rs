use super::*;

pub fn format_contract_settlement_line(result: &CrowdEntryContractSettlementResult) -> String {
    let base = &result.base;
    if !base.timely {
        return format!(
            "[结算] {} · 延迟 {}ms · 样本无效，不计胜负",
            contract_window_label(base.window_start_ms, base.target_ts_ms),
            base.lag_ms
        );
    }
    let advice = base
        .advice
        .as_ref()
        .expect("contract settlement always carries frozen advice");
    let recommendation = recommended_direction_label(advice.recommended_direction);
    let actual = base
        .event_direction
        .as_deref()
        .map(str::to_ascii_uppercase)
        .unwrap_or_else(|| "UNKNOWN".to_owned());
    let verdict = match base.advice_correct {
        Some(true) => "正确 +0.8R".to_owned(),
        Some(false) => "错误 -1R".to_owned(),
        None if advice.action == AdviceAction::Observe => "观望 · 不计方向胜负".to_owned(),
        None => "平局 · 不计胜负".to_owned(),
    };
    let probability_error = base
        .up_probability_squared_error
        .map_or_else(|| "不可计算".to_owned(), |value| format!("{value:.4}"));
    format!(
        "[结算] {} · 建议 {recommendation} · 实际 {actual} · {verdict} · 概率误差 {probability_error}",
        contract_window_label(base.window_start_ms, base.target_ts_ms)
    )
}

pub fn format_monte_carlo_settlement_line(result: &CrowdEntryMonteCarloSettlementResult) -> String {
    let window = contract_window_label(result.window_start_ms, result.target_ts_ms);
    if !result.timely {
        return format!(
            "[结算] {window} · 延迟 {}ms · 样本无效，不计概率",
            result.lag_ms
        );
    }
    let actual = result
        .event_direction
        .as_deref()
        .map(str::to_ascii_uppercase)
        .unwrap_or_else(|| "UNKNOWN".to_owned());
    let probabilities = result
        .final_probability
        .as_ref()
        .map(|probability| (probability.final_up, probability.final_down))
        .or_else(|| result.monte_carlo.p_up.zip(result.monte_carlo.p_down));
    let prediction = match probabilities {
        Some((up, down)) if up > down => Some(("UP", up)),
        Some((up, down)) if down > up => Some(("DOWN", down)),
        _ => None,
    };
    let verdict = match (prediction.map(|(direction, _)| direction), actual.as_str()) {
        (Some("UP"), "UP") | (Some("DOWN"), "DOWN") => "命中",
        (Some("UP"), "DOWN") | (Some("DOWN"), "UP") => "失败",
        (_, "FLAT") => "持平 · 不计输赢",
        _ => "不可评价",
    };
    let prediction = prediction.map_or_else(
        || "不可用".to_owned(),
        |(direction, probability)| format!("{direction} {:.1}%", probability * 100.0),
    );
    let price_change = result.settlement_price - result.signal_price;
    let price_change_bps = price_change / result.signal_price * 10_000.0;
    let brier = result
        .up_probability_squared_error
        .map_or_else(|| "不可计算".to_owned(), |value| format!("{value:.4}"));
    format!(
        "[结算：{verdict}] {window}\n\
         预测 {prediction} · 实际 {actual}\n\
         价格 {:.2} → 结算价 {:.2}（{price_change:+.2} / {price_change_bps:+.2} bps）\n\
         概率评分 Brier {brier}（越低越好）",
        result.signal_price, result.settlement_price,
    )
}

pub fn format_joint_path_settlement_line(result: &CrowdEntryJointPathSettlementResultV1) -> String {
    let signal = &result.signal;
    let window = format!(
        "{}–{}",
        local_time(signal.signal_ts_ms),
        local_time(signal.target_ts_ms)
    );
    if !result.timely {
        return format!(
            "[结算] {window} · 延迟 {}ms · 样本无效，不计概率",
            result.lag_ms
        );
    }
    let (prediction, probability) = match signal.recommended_direction {
        crate::crowd_entry::advice::EventContractDirection::Up => ("UP", signal.calibrated_p_up),
        crate::crowd_entry::advice::EventContractDirection::Down => {
            ("DOWN", signal.calibrated_p_down)
        }
    };
    let actual = result
        .actual_direction
        .map(|direction| direction.as_str().to_ascii_uppercase())
        .unwrap_or_else(|| "FLAT".to_owned());
    let verdict = match result.prediction_correct {
        Some(true) => "预测正确",
        Some(false) => "预测错误",
        None => "价格持平 · 不计方向胜负",
    };
    let brier = result
        .brier_score
        .map_or_else(|| "不可计算".to_owned(), |value| format!("{value:.4}"));
    format!(
        "[结算] {window} · 预测 {prediction} {:.1}% · 实际 {actual} · {verdict}\n\
         概率评分 Brier {brier}（越低越好；单次结果不是“误差百分比”）",
        probability * 100.0
    )
}

pub fn format_joint_path_freeze_card(symbol: &str, signal: &JointPathFrozenSignalV1) -> String {
    let direction = match signal.recommended_direction {
        EventContractDirection::Up => "UP",
        EventContractDirection::Down => "DOWN",
    };
    let mut lines = vec![
        format!(
            "┌─ [首次冻结 v6] {symbol} · {}–{} ─────────",
            local_time(signal.signal_ts_ms),
            local_time(signal.target_ts_ms),
        ),
        format!("│ 模型方向       {direction}"),
        format!(
            "│ 校准结算概率   UP {:.1}% / DOWN {:.1}%",
            signal.calibrated_p_up * 100.0,
            signal.calibrated_p_down * 100.0,
        ),
        format!(
            "│ 原始结算概率   UP {:.1}% / DOWN {:.1}%",
            signal.raw_p_up * 100.0,
            signal.raw_p_down * 100.0,
        ),
    ];
    if let Some(path) = signal.crowd_path.as_ref()
        && let Some(joint) = path.joint_v2.as_ref()
    {
        lines.push(format!(
            "│ 疑似散户方向   {} · 仅作路径参照",
            forecast_direction_label(path.primary_direction),
        ));
        lines.push(format!(
            "│ 完整路径终局   顺势{:.1}% · 反向{:.1}% · 未决{:.1}%",
            joint.p_follow * 100.0,
            joint.p_opposite * 100.0,
            (joint.p_flat + joint.p_unresolved) * 100.0,
        ));
        lines.push(joint_mechanism_line(
            "反向扫后收回",
            joint.p_opposite_sweep_reclaim,
            joint.p_opposite_sweep_reclaim_given_opposite,
        ));
    }
    lines.extend([
        format!(
            "│ 固定结算       T0={} · T0+600秒={}",
            local_time(signal.signal_ts_ms),
            local_time(signal.target_ts_ms),
        ),
        format!(
            "│ OOS验收        accepted · artifact={} · cutoff={}",
            signal.artifact_id, signal.artifact_cutoff_ms,
        ),
        format!(
            "│ 模拟质量       有效路径 {}/{} · 有效邻居 {:.2} · 延迟 {}ms",
            signal.valid_paths,
            signal.requested_paths,
            signal.effective_neighbor_count,
            signal.evaluation_latency_ms,
        ),
        format!("│ 不可变seed     {}", signal.seed),
        "│ 概率状态       研究概率 · 已校准 · 非实盘指令".to_owned(),
        "└──────────────────────────────────────────".to_owned(),
    ]);
    lines.join("\n")
}

pub fn format_crowd_path_settlement_card(
    result: &CrowdEntryMonteCarloSettlementResult,
    _advice_threshold: f64,
) -> Option<String> {
    result.monte_carlo.crowd_path.as_ref()?;
    let actual = result
        .event_direction
        .as_deref()
        .unwrap_or("不可用")
        .to_ascii_uppercase();
    let (recommended, recommended_probability) =
        match (result.monte_carlo.p_up, result.monte_carlo.p_down) {
            (Some(up), Some(down)) if up > down => ("UP", Some(up)),
            (Some(up), Some(down)) if down > up => ("DOWN", Some(down)),
            _ => ("不可用", None),
        };
    let verdict = match (recommended, actual.as_str()) {
        ("UP", "UP") | ("DOWN", "DOWN") => "命中",
        ("UP", "DOWN") | ("DOWN", "UP") => "失败",
        (_, "FLAT") => "持平 · 不计输赢",
        _ => "不可评价",
    };
    let price_change = result.settlement_price - result.window_open_price;
    let price_change_bps = price_change / result.window_open_price * 10_000.0;
    let mut lines = vec![format!(
        "┌─ [固定结算] {} · {} ─────────",
        contract_window_label(result.window_start_ms, result.target_ts_ms),
        result.contract_id
    )];
    lines.push(match recommended_probability {
        Some(probability) => format!(
            "│ 建议方向       {recommended} · 冻结概率{:.1}%",
            probability * 100.0
        ),
        None => format!("│ 建议方向       {recommended}"),
    });
    lines.push(format!("│ 实际方向       {actual}"));
    lines.push(format!("│ 预测结果       {verdict}"));
    lines.push(format!(
        "│ 结算价格       触发{:.2} · 结算{:.2}",
        result.window_open_price, result.settlement_price
    ));
    lines.push(format!(
        "│ 价格变化       {price_change:+.2} USDT · {price_change_bps:+.2} bps"
    ));
    lines.push(format!(
        "│ 结算取价       延迟{}ms · {}",
        result.lag_ms, result.price_protocol
    ));
    lines.push("└──────────────────────────────────────────".to_owned());
    Some(lines.join("\n"))
}

pub(super) fn contract_window_label(window_start_ms: i64, target_ts_ms: i64) -> String {
    format!(
        "{}–{}",
        local_time(window_start_ms).trim_end_matches(":00"),
        local_time(target_ts_ms).trim_end_matches(":00")
    )
}

pub(super) const fn crowd_side_label(direction: ForecastDirection) -> &'static str {
    match direction {
        ForecastDirection::Long => "多方",
        ForecastDirection::Short => "空方",
    }
}

const fn recommended_direction_label(
    direction: Option<crate::crowd_entry::advice::EventContractDirection>,
) -> &'static str {
    match direction {
        Some(crate::crowd_entry::advice::EventContractDirection::Up) => "UP",
        Some(crate::crowd_entry::advice::EventContractDirection::Down) => "DOWN",
        None => "OBSERVE",
    }
}
