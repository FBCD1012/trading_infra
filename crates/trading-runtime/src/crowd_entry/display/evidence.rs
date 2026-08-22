use super::*;

pub fn format_registered_block(data: CrowdEntryDisplayData<'_>) -> String {
    let mut lines = vec![format!(
        "┌─ {} ─────────────────────",
        crowd_zone_title(data.draft.direction)
    )];
    lines.extend(common_evidence_lines(&data));
    lines.push("│ 依据       蒙特卡洛概率分布".to_owned());
    if let Some(advice) = data.advice {
        lines.extend(advice_lines(advice));
    }
    lines.push(format!(
        "│ 结算       {} · 剩余{}秒 · 固定十分钟",
        local_time(data.draft.target_ts_ms),
        remaining_secs(data.draft.target_ts_ms, data.observed_at_ms),
    ));
    lines.push(if data.advice.is_some() {
        "│ 状态       已登记 · 建议与结构概率冻结 · 后续只记录路径".to_owned()
    } else {
        "│ 状态       已登记 · 首次方向冻结 · 后续只记录路径".to_owned()
    });
    lines.push("└────────────────────────────────────────".to_owned());
    lines.join("\n")
}

pub fn format_reversal_block(data: CrowdEntryDisplayData<'_>, frozen: ForecastDirection) -> String {
    let mut lines = vec!["┌─ 首次反向证据 ───────────────────────────".to_owned()];
    lines.push(format!(
        "│ 区域       {:.2}–{:.2}",
        data.draft.zone.lower, data.draft.zone.upper
    ));
    lines.push(format!("│ 冻结方向   {}", crowd_entry_label(frozen)));
    lines.push(format!(
        "│ 当前概率   {} · 多{:.1}% / 空{:.1}% / 未激活{:.1}%",
        intent_strength_label(data.draft.direction),
        data.draft.crowd_probabilities.p_long * 100.0,
        data.draft.crowd_probabilities.p_short * 100.0,
        data.draft.crowd_probabilities.p_inactive * 100.0,
    ));
    lines.extend(market_evidence_lines(&data));
    lines.push("│ 当前依据   蒙特卡洛概率迁移".to_owned());
    lines.push(format!(
        "│ 结算       {} · 剩余{}秒 · 固定十分钟",
        local_time(data.draft.target_ts_ms),
        remaining_secs(data.draft.target_ts_ms, data.observed_at_ms),
    ));
    lines.push(
        "│ 处理       只更新路径 · 不重复登记 · 建议与结构概率保持首次冻结 · 结算时间不变"
            .to_owned(),
    );
    lines.push("└────────────────────────────────────────".to_owned());
    lines.join("\n")
}

pub fn format_conflict_block(data: CrowdEntryDisplayData<'_>) -> String {
    let mut lines = vec!["┌─ 多空证据冲突 ───────────────────────────".to_owned()];
    lines.push(format!(
        "│ 区域       {:.2}–{:.2}",
        data.draft.zone.lower, data.draft.zone.upper
    ));
    lines.push(format!(
        "│ 判断       多{:.1}% / 空{:.1}% / 未激活{:.1}% · 方向不明 · 不登记",
        data.draft.crowd_probabilities.p_long * 100.0,
        data.draft.crowd_probabilities.p_short * 100.0,
        data.draft.crowd_probabilities.p_inactive * 100.0,
    ));
    lines.extend(market_evidence_lines(&data));
    lines.push("│ 依据       概率间隔不足".to_owned());
    lines.push(format!(
        "│ 结算窗口   {} · 剩余{}秒",
        local_time(data.draft.target_ts_ms),
        remaining_secs(data.draft.target_ts_ms, data.observed_at_ms),
    ));
    lines.push("└────────────────────────────────────────".to_owned());
    lines.join("\n")
}

fn common_evidence_lines(data: &CrowdEntryDisplayData<'_>) -> Vec<String> {
    let mut lines = vec![format!(
        "│ 区域       {:.2}–{:.2}",
        data.draft.zone.lower, data.draft.zone.upper
    )];
    lines.push(format!(
        "│ 当前价格   {:.2} · {} · 距中心 {:+.1}bps",
        data.features.current_price,
        if data.features.inside_zone {
            "位于区域内"
        } else {
            "位于区域外"
        },
        data.features.zone_distance_bps,
    ));
    lines.push(format!(
        "│ 判断       {} · 多{:.1}% / 空{:.1}% / 未激活{:.1}%",
        intent_strength_label(data.draft.direction),
        data.draft.crowd_probabilities.p_long * 100.0,
        data.draft.crowd_probabilities.p_short * 100.0,
        data.draft.crowd_probabilities.p_inactive * 100.0,
    ));
    lines.extend(market_evidence_lines(data));
    lines
}

fn market_evidence_lines(data: &CrowdEntryDisplayData<'_>) -> Vec<String> {
    vec![
        format!(
            "│ 订单流     买方加速 {} · 卖方加速 {}",
            multiple(data.features.aggressive_buy_acceleration),
            multiple(data.features.aggressive_sell_acceleration),
        ),
        format!(
            "│ CVD/价格   60秒CVD {} · 60秒位移 {}",
            signed_value(data.features.cvd_delta_60s, 2, " BTC"),
            signed_value(data.features.price_change_60s_bps, 2, "bps"),
        ),
        format!("│ OI         {}", oi_label(data.features)),
        format!(
            "│ 盘口       买盘变化 {} · 卖盘变化 {} · {}",
            signed_value(data.features.bid_change_pct_30s, 1, "%"),
            signed_value(data.features.ask_change_pct_30s, 1, "%"),
            depth_pressure_label(data.features.depth_pressure),
        ),
        format!(
            "│ 区域来源   {}",
            data.draft
                .sources
                .iter()
                .map(|source| zone_source_label(*source))
                .collect::<Vec<_>>()
                .join(" + ")
        ),
    ]
}

fn advice_lines(advice: &StructuralAdviceV1) -> Vec<String> {
    vec![
        format!("│ 研究建议   {}", advice_action_label(advice.action)),
        format!(
            "│ 结构概率   UP {:.1}% / DOWN {:.1}%",
            advice.structural_up_probability * 100.0,
            advice.structural_down_probability * 100.0,
        ),
        "│ 概率性质   当前区域结构测算 · 未经过历史校准".to_owned(),
        format!(
            "│ 触发依据   {}",
            advice
                .reason_codes
                .iter()
                .map(|reason| advice_reason_label(reason))
                .collect::<Vec<_>>()
                .join(" + ")
        ),
        format!("│ 数据折扣   {}", advice_missing_label(advice)),
    ]
}

const fn advice_action_label(action: AdviceAction) -> &'static str {
    match action {
        AdviceAction::FollowUp => "UP · 跟随散户买方订单流",
        AdviceAction::FollowDown => "DOWN · 跟随散户卖方订单流",
        AdviceAction::FadeUp => "UP · 散户空单遭到吸收，反向处理",
        AdviceAction::FadeDown => "DOWN · 散户多单遭到吸收，反向处理",
        AdviceAction::Observe => "观望 · 当前结构不足以给出方向",
    }
}

fn advice_reason_label(reason: &str) -> &str {
    match reason {
        "price_up" => "价格上移",
        "price_down" => "价格下移",
        "buy_depth_strengthening" => "买方深度增强",
        "sell_depth_strengthening" => "卖方深度增强",
        "ask_liquidity_withdrawal" => "卖盘撤出",
        "bid_liquidity_withdrawal" => "买盘撤出",
        "response_neutral" => "市场响应中性",
        _ => reason,
    }
}

fn advice_missing_label(advice: &StructuralAdviceV1) -> String {
    if advice.missing_data_codes.is_empty() {
        return "无 · 数据完整".to_owned();
    }
    let missing = advice
        .missing_data_codes
        .iter()
        .map(|code| match code.as_str() {
            "oi" => "OI不可用",
            "depth" => "盘口深度不可用",
            _ => code,
        })
        .collect::<Vec<_>>()
        .join(" + ");
    format!("{missing} · 概率已向50%收缩")
}

pub(super) fn multiple(value: Option<f64>) -> String {
    value.map_or_else(|| "不可用".to_owned(), |value| format!("{value:.2}x"))
}

pub(super) fn signed_value(value: Option<f64>, precision: usize, suffix: &str) -> String {
    value.map_or_else(
        || "不可用".to_owned(),
        |value| format!("{value:+.*}{suffix}", precision),
    )
}

pub(super) fn oi_label(features: &ZoneFeaturesV1) -> String {
    if features.oi_is_stale {
        return features.oi_age_ms.map_or_else(
            || "已过期".to_owned(),
            |age| format!("已过期 · 数据年龄 {:.1}s", age as f64 / 1_000.0),
        );
    }
    let Some(change) = features.oi_change_pct else {
        return "不可用".to_owned();
    };
    features.oi_age_ms.map_or_else(
        || format!("{change:+.3}%"),
        |age| format!("{change:+.3}% · 数据年龄 {:.1}s", age as f64 / 1_000.0),
    )
}

pub(super) fn remaining_secs(target_ts_ms: i64, observed_at_ms: i64) -> i64 {
    target_ts_ms
        .saturating_sub(observed_at_ms)
        .max(0)
        .div_euclid(1_000)
}

pub(super) fn local_time(timestamp_ms: i64) -> String {
    Local
        .timestamp_millis_opt(timestamp_ms)
        .single()
        .map(|timestamp| timestamp.format("%H:%M:%S").to_string())
        .unwrap_or_else(|| timestamp_ms.to_string())
}

const fn crowd_zone_title(direction: ForecastDirection) -> &'static str {
    match direction {
        ForecastDirection::Long => "疑似散户多单开仓区",
        ForecastDirection::Short => "疑似散户空单开仓区",
    }
}

const fn crowd_entry_label(direction: ForecastDirection) -> &'static str {
    match direction {
        ForecastDirection::Long => "疑似散户多单开仓",
        ForecastDirection::Short => "疑似散户空单开仓",
    }
}

const fn intent_strength_label(direction: ForecastDirection) -> &'static str {
    match direction {
        ForecastDirection::Long => "激进买方开仓意图更强",
        ForecastDirection::Short => "激进卖方开仓意图更强",
    }
}

pub(super) const fn zone_source_label(source: ZoneSource) -> &'static str {
    match source {
        ZoneSource::Round => "整数关口",
        ZoneSource::HalfRound => "半整数关口",
        ZoneSource::RangeHigh => "区间高点",
        ZoneSource::RangeLow => "区间低点",
        ZoneSource::WindowHigh => "窗口高点",
        ZoneSource::WindowLow => "窗口低点",
        ZoneSource::VolumePoc => "成交量控制点",
        ZoneSource::VolumeValueHigh => "成交量价值区上沿",
        ZoneSource::VolumeValueLow => "成交量价值区下沿",
        ZoneSource::HighVolumeNode => "高成交量节点",
    }
}

pub(super) const fn depth_pressure_label(pressure: DepthPressure) -> &'static str {
    match pressure {
        DepthPressure::BuyStrengthening => "买方增强",
        DepthPressure::SellStrengthening => "卖方增强",
        DepthPressure::Mixed => "多空混合",
        DepthPressure::Unavailable => "不可用",
    }
}

pub const fn format_exit_line() -> &'static str {
    "[退出] Crowd Entry 已停止"
}
