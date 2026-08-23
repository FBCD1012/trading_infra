use super::*;
pub(in crate::app) fn format_scan_reasons(
    decision: &MarketDecision,
    show_key_levels: bool,
) -> String {
    let reasons: Vec<&str> = decision
        .reasons
        .iter()
        .map(String::as_str)
        .filter(|reason| show_key_levels || !is_liquidity_execution_wait_reason(reason))
        .collect();
    if reasons.is_empty() {
        "无".to_string()
    } else {
        reasons.join(" / ")
    }
}

#[cfg(test)]
pub(in crate::app) mod tests {
    use super::*;

    pub(in crate::app) fn format_legacy_scan_decision_cn(
        decision: &MarketDecision,
        reasons: &str,
    ) -> String {
        let show_key_levels = decision.grade.shows_key_levels();
        let liquidity_diagnostics = format_liquidity_diagnostics_cn(decision);
        let waiting_for_high_confidence = decision_waiting_for_high_confidence(decision);
        let waiting_for_strategy_data = decision_waiting_for_strategy_data(decision);
        let has_structure_context = decision.market_structure_context.is_some();
        let (structure_phase, trade_location) = if waiting_for_strategy_data
            && !has_structure_context
        {
            (
            "等待策略数据就绪",
            "执行=false\n卡点=策略数据未就绪\n关键位点=盘口已高可信；策略基础数据仍在预热/过期，本轮不输出触发位/开仓区/失效位".to_string(),
        )
        } else if !show_key_levels {
            (
            "等级不足，未进入结构判断",
            "执行=false\n卡点=等级不足\n关键位点=仅A/B展示；当前质量不足，不输出触发位/开仓区/失效位".to_string(),
        )
        } else if waiting_for_high_confidence && !has_structure_context {
            (
            "等待高可信盘口",
            "执行=false\n卡点=盘口未执行级\n关键位点=等待高可信盘口；未拿到 HIGH + execution-grade + depth/aggTrade/bookTicker，本轮不输出触发位/开仓区/失效位".to_string(),
        )
        } else if let Some(context) = decision.market_structure_context.as_ref() {
            let execution_conclusion = if context.execution_allowed {
                "执行结论=可执行；只在开仓区内执行，跌破/突破失效位立刻失效"
            } else {
                "执行结论=不开单；只观察触发位，等待确认位、盘口可信度和安全垫同时通过"
            };
            let blocker = cn_execution_blocker(context);
            let candidate_plan_formed = context.confirmation_level.is_some()
                && context.entry_zone.is_some()
                && context.invalidation_level.is_some()
                && context.first_target.is_some();
            let location_line = if context.execution_allowed {
                format!(
                    "交易位置：触发位={} | 确认位={} | 开仓区={} | 失效位={} | 第一目标={}",
                    optional_price_label(context.trigger_level, "未形成"),
                    optional_price_label(context.confirmation_level, "等待确认"),
                    optional_zone_label(context.entry_zone, "未开放"),
                    optional_price_label(context.invalidation_level, "未形成"),
                    optional_price_label(context.first_target, "未形成"),
                )
            } else if candidate_plan_formed {
                format!(
                    "候选位置：触发位={} | 确认位={} | 开仓区={} | 失效位={} | 第一目标={}",
                    optional_price_label(context.trigger_level, "未形成"),
                    optional_price_label(context.confirmation_level, "等待确认"),
                    optional_zone_label(context.entry_zone, "未开放"),
                    optional_price_label(context.invalidation_level, "未形成"),
                    optional_price_label(context.first_target, "未形成"),
                )
            } else {
                format!(
                    "观察位置：触发位={} | 执行位置=未生成 | 确认位={} | 开仓区={} | 失效位={} | 第一目标={}",
                    optional_price_label(context.trigger_level, "未形成"),
                    optional_price_label(context.confirmation_level, "等待确认"),
                    optional_zone_label(context.entry_zone, "未开放"),
                    optional_price_label(context.invalidation_level, "未形成"),
                    optional_price_label(context.first_target, "未形成"),
                )
            };
            (
                cn_market_structure_phase(context.phase),
                format!(
                    "{}\n卡点={}\n交易模板={} | 安全垫={:?} | 执行={}\n{}\n流动性={}",
                    execution_conclusion,
                    blocker,
                    cn_setup_type(context.setup_type),
                    context.safety_buffer_grade,
                    context.execution_allowed,
                    location_line,
                    context.liquidity_reason,
                ),
            )
        } else {
            (
            "未接入",
            "执行=false\n卡点=结构模块未接入\n关键位点=仅A/B展示；盘口未达到策略可用门槛或结构模块未接入".to_string(),
        )
        };
        format!(
            "[扫描结果] 第{}分钟 | 等级={} | 状态={} | 方向={} | 建议={} | 数据={} | 分数={}/100\n结构阶段={}\n{}\n{}\n原因：{}",
            decision.scan_minute,
            decision.grade.label(),
            cn_market_state(decision.state),
            cn_direction(decision.direction),
            cn_advice(decision.advice),
            cn_data_health(decision.data_health),
            decision.score,
            structure_phase,
            trade_location,
            liquidity_diagnostics,
            reasons
        )
    }

    #[cfg(test)]
    fn cn_execution_blocker(
        context: &crate::market_structure::MarketStructureContext,
    ) -> &'static str {
        if context.execution_allowed {
            return "无";
        }
        if context.liquidity_reason.contains("策略数据未就绪") {
            return "策略数据未就绪；候选位置已生成";
        }
        if context.liquidity_reason.contains("35K结构冲突") {
            return "35K结构冲突";
        }
        if context.liquidity_reason.contains("B级仅候选") {
            return "B级仅候选，A-以上才允许执行";
        }
        if context.liquidity_reason.contains("盘口未达执行级") {
            return "盘口未执行级；候选位置已生成";
        }
        if context.liquidity_reason.contains("盘口低可信或延迟超标") {
            return "盘口未执行级";
        }
        if context.entry_zone.is_some()
            && matches!(
                context.safety_buffer_grade,
                crate::market_structure::SafetyBufferGrade::C
            )
        {
            return "安全垫不足";
        }
        if context.liquidity_reason.contains("候选位置") {
            return "候选计划，等待成交/盘口确认";
        }
        match context.phase {
            crate::market_structure::MarketStructurePhase::NoTradeMiddle => "区间中部无交易结构",
            crate::market_structure::MarketStructurePhase::ObserveTrigger => {
                "只到触发位，确认位/开仓区未形成"
            }
            crate::market_structure::MarketStructurePhase::SweepInProgress => {
                "扫流动性进行中，等待回到确认位"
            }
            crate::market_structure::MarketStructurePhase::ConfirmationPending => "等待确认位",
            crate::market_structure::MarketStructurePhase::EntryWindowOpen => "执行条件未完全通过",
            crate::market_structure::MarketStructurePhase::EntryExpired => "入场已过期",
        }
    }

    #[cfg(test)]
    fn decision_waiting_for_high_confidence(decision: &MarketDecision) -> bool {
        decision
            .reasons
            .iter()
            .any(|reason| reason.contains("高可信盘口未就绪"))
    }

    #[cfg(test)]
    fn decision_waiting_for_strategy_data(decision: &MarketDecision) -> bool {
        decision
            .reasons
            .iter()
            .any(|reason| is_strategy_data_wait_reason(reason))
    }

    #[cfg(test)]
    pub(in crate::app) fn is_strategy_data_wait_reason(reason: &str) -> bool {
        reason.contains("策略数据未就绪")
            || reason.contains("策略仍在预热")
            || reason.contains("策略行情过期")
            || reason.contains("策略行情连接降级/重连中")
    }

    #[cfg(test)]
    fn cn_market_structure_phase(
        phase: crate::market_structure::MarketStructurePhase,
    ) -> &'static str {
        match phase {
            crate::market_structure::MarketStructurePhase::NoTradeMiddle => "区间中部不交易",
            crate::market_structure::MarketStructurePhase::ObserveTrigger => "观察触发位",
            crate::market_structure::MarketStructurePhase::SweepInProgress => "扫流动性进行中",
            crate::market_structure::MarketStructurePhase::ConfirmationPending => "等待确认",
            crate::market_structure::MarketStructurePhase::EntryWindowOpen => "可执行窗口",
            crate::market_structure::MarketStructurePhase::EntryExpired => "入场已过期",
        }
    }

    #[cfg(test)]
    fn cn_setup_type(setup_type: crate::market_structure::SetupType) -> &'static str {
        match setup_type {
            crate::market_structure::SetupType::None => "无",
            crate::market_structure::SetupType::BreakdownRetestShort => "跌破反抽做空",
            crate::market_structure::SetupType::BreakoutRetestLong => "突破回踩做多",
            crate::market_structure::SetupType::UpperSweepFailureShort => "上扫失败做空",
            crate::market_structure::SetupType::LowerSweepFailureLong => "下扫失败做多",
        }
    }

    #[cfg(test)]
    fn optional_price_label(value: Option<f64>, missing_label: &str) -> String {
        value
            .map(|price| format!("{price:.2}"))
            .unwrap_or_else(|| missing_label.to_string())
    }

    #[cfg(test)]
    fn optional_zone_label(
        value: Option<crate::market_structure::PriceZone>,
        missing_label: &str,
    ) -> String {
        value
            .map(|zone| format!("{:.2}-{:.2}", zone.low, zone.high))
            .unwrap_or_else(|| missing_label.to_string())
    }

    #[cfg(test)]
    fn cn_market_state(state: MarketState) -> &'static str {
        match state {
            MarketState::TrendUp => "上行趋势",
            MarketState::TrendDown => "下行趋势",
            MarketState::Chop => "震荡",
            MarketState::LiquiditySweep => "扫流动性",
            MarketState::ExtremeVol => "极端波动",
            MarketState::NoTrade => "不交易",
        }
    }

    #[cfg(test)]
    fn cn_advice(advice: MarketAdvice) -> &'static str {
        match advice {
            MarketAdvice::AllowTrade => "允许观察执行",
            MarketAdvice::SmallSize => "小仓观察",
            MarketAdvice::NoTrade => "不交易",
        }
    }
}

pub(in crate::app) fn is_liquidity_execution_wait_reason(reason: &str) -> bool {
    reason.contains("高可信盘口未就绪")
        || reason.contains("高可信执行确认未就绪")
        || reason.contains("盘口总延迟=")
        || reason.contains("盘口可信度=")
        || reason.contains("盘口缺")
        || reason.contains("策略缺盘口数据")
}

pub(in crate::app) fn cn_data_health(health: DataHealth) -> &'static str {
    match health {
        DataHealth::Ready => "就绪",
        DataHealth::WarmingUp => "预热中",
        DataHealth::Degraded => "降级",
        DataHealth::Stale => "过期",
    }
}

pub(in crate::app) fn cn_direction(direction: MarketDirection) -> &'static str {
    match direction {
        MarketDirection::Long => "偏多",
        MarketDirection::Short => "偏空",
        MarketDirection::Range => "区间",
    }
}

pub(in crate::app) fn format_liquidation_flow_compact(
    flow: &crate::liquidity::domain::types::LiquidationFlowSummary,
) -> String {
    let bias = if flow.window_10m.net_long_minus_short_usdt >= 75_000.0 {
        "支持偏空"
    } else if flow.window_10m.net_long_minus_short_usdt <= -75_000.0 {
        "支持偏多/警惕挤空"
    } else {
        "中性"
    };
    format!(
        "10m多爆={} 10m空爆={} net={} 事件={} 最大单={} 结论={} last={} {}ms",
        compact_usdt(flow.window_10m.long_liq_usdt),
        compact_usdt(flow.window_10m.short_liq_usdt),
        signed_compact_usdt(flow.window_10m.net_long_minus_short_usdt),
        flow.window_10m.event_count,
        compact_usdt(flow.largest_liq_usdt_10m),
        bias,
        flow.last_side.as_deref().unwrap_or("-"),
        flow.last_age_ms
            .map(|age| age.to_string())
            .unwrap_or_else(|| "-".to_string())
    )
}

pub(in crate::app) fn optional_i64_label(value: Option<i64>) -> String {
    value
        .map(|value| value.to_string())
        .unwrap_or_else(|| "-".to_string())
}
