use chrono::{DateTime, Local, TimeZone, Utc};

use crate::{
    alpha::{AlphaDecision, AlphaExpectancyGrade, assess_alpha_decision},
    config::Config,
    liquidity::domain::types::{CurrentPriceSource, DataConfidence},
    state::classifier::{HealthStatus, data_health},
    types::{DataHealth, LiveWindowState, MarketDecision, MarketDirection},
};

use super::WarmupStatus;

#[cfg(test)]
use crate::types::{MarketAdvice, MarketState};

pub(super) fn format_strategy_heartbeat_cn(
    config: &Config,
    live_window: &LiveWindowState,
    health: &HealthStatus,
    now: DateTime<Utc>,
    warmup: Option<&WarmupStatus>,
) -> String {
    let data_health = data_health(config, health, now);
    let kline_age_secs = (now - live_window.last_update).num_seconds().max(0);
    let price_age_ms = (now - live_window.price_last_update)
        .num_milliseconds()
        .max(0);
    let liquidity_age = live_window
        .liquidity_last_update
        .map(|updated_at| format_age_ms((now - updated_at).num_milliseconds().max(0)))
        .unwrap_or_else(|| "无".to_string());
    let warmup_detail = if warmup.is_some_and(|warmup| !warmup.is_complete()) {
        warmup
            .map(|warmup| format!(" | 样本={};不阻断", warmup.progress_label()))
            .unwrap_or_else(|| " | 样本=进度未知;不阻断".to_string())
    } else {
        String::new()
    };
    format!(
        "[保活] {} | 策略运行中 | 实时Alpha | 窗口第{}分钟 | 当前价={:.2} | 价格源={} | 数据={}{} | K线age={}s | 价格age={} | 盘口age={}",
        now.with_timezone(&chrono::Local).format("%H:%M:%S"),
        live_window.minute_in_window,
        live_window.current_price,
        format_price_source_compact(live_window.price_source),
        cn_data_health(data_health),
        warmup_detail,
        kline_age_secs,
        format_age_ms(price_age_ms),
        liquidity_age
    )
}

pub(super) fn format_scan_decision_cn(decision: &MarketDecision) -> String {
    let show_key_levels = decision.grade.shows_key_levels();
    let reasons = format_scan_reasons(decision, show_key_levels);
    if let Some(alpha) = decision.alpha_decision.as_ref() {
        return format_alpha_scan_decision_cn(decision, alpha, &reasons);
    }
    format_alpha_idle_decision_cn(decision)
}

fn format_alpha_idle_decision_cn(decision: &MarketDecision) -> String {
    format!(
        "[实时观察] 第{}分钟 | Alpha未命中 | 行情噪音存在，持续过滤中 | 数据={} | 执行=false",
        decision.scan_minute,
        cn_data_health(decision.data_health)
    )
}

pub(super) fn should_emit_realtime_display(
    decision: &MarketDecision,
    last_idle_display_minute: &mut Option<i64>,
) -> bool {
    let Some(alpha) = decision.alpha_decision.as_ref() else {
        return false;
    };
    if !matches!(
        alpha.signal.expectancy_grade,
        AlphaExpectancyGrade::S | AlphaExpectancyGrade::A
    ) {
        return false;
    }
    let minute_key = decision.ts.div_euclid(60_000);
    if *last_idle_display_minute == Some(minute_key) {
        return false;
    }
    *last_idle_display_minute = Some(minute_key);
    true
}

fn format_alpha_scan_decision_cn(
    decision: &MarketDecision,
    alpha: &AlphaDecision,
    _reasons: &str,
) -> String {
    let assessment = assess_alpha_decision(decision, alpha);
    let confirmation = alpha
        .liquidity
        .as_ref()
        .map(|liquidity| {
            let notes = if liquidity.notes.is_empty() {
                String::new()
            } else {
                format!("；备注={}", liquidity.notes.join("；"))
            };
            if liquidity.confirmed {
                format!("通过(score={}){}", liquidity.score, notes)
            } else if liquidity.blockers.is_empty() {
                format!("未通过(score={})：流动性评分不足{}", liquidity.score, notes)
            } else {
                format!(
                    "未通过(score={})：{}{}",
                    liquidity.score,
                    liquidity.blockers.join("；"),
                    notes
                )
            }
        })
        .unwrap_or_else(|| "等待盘口确认".to_string());
    let plan = alpha
        .plan
        .as_ref()
        .map(|plan| {
            format!(
                "位置\n  入场={:.2}\n  开仓区={:.2}-{:.2}\n  止损={:.2} | 目标={:.2} | 持有={}m",
                plan.entry_price,
                plan.entry_zone_low,
                plan.entry_zone_high,
                plan.stop_loss,
                plan.take_profit,
                plan.max_hold_minutes
            )
        })
        .unwrap_or_else(|| "位置\n  等待盘口价格生成".to_string());
    let blocker = if alpha.blockers.is_empty() {
        "观察模式".to_string()
    } else {
        alpha.blockers.join("；")
    };
    let soft_factors = if assessment.soft_factors.is_empty() {
        "无".to_string()
    } else {
        assessment.soft_factors.join("；")
    };
    let timing_reasons = if assessment.timing.reasons.is_empty() {
        "无".to_string()
    } else {
        assessment.timing.reasons.join("；")
    };
    let retail_trap_reasons = if assessment.retail_trap.reasons.is_empty() {
        "无".to_string()
    } else {
        assessment
            .retail_trap
            .reasons
            .iter()
            .take(3)
            .cloned()
            .collect::<Vec<_>>()
            .join("；")
    };
    let time_sync = format_alpha_time_sync_cn(decision);
    let liquidity_diagnostics = format_liquidity_diagnostics_cn(decision);
    format!(
        "[Alpha结果] 第{}分钟\n机会\n  周期=10m | 方向={} | Alpha={} | 最终={}({}/100) | 结论={}\n评分\n  Alpha={} | 时机={}({}) | 流动性={} | 软因子={:+} | 因子={}\n散户磁吸\n  {} | 下方={} 上方={} | {}\n时机\n  {}\n原始\n  质量={}({}/100) | 期望={:+.3}R\n{}\n执行\n  false | 盘口确认={} | 卡点={}\n{}\n{}",
        decision.scan_minute,
        cn_direction(alpha.signal.direction),
        alpha.signal.rule_label,
        assessment.final_grade.label(),
        assessment.final_score,
        assessment.conclusion,
        assessment.alpha_score,
        assessment.timing.label,
        assessment.position_score,
        assessment.liquidity_score,
        assessment.soft_adjustment,
        soft_factors,
        assessment.retail_trap.label,
        assessment.retail_trap.lower_long_trap_score,
        assessment.retail_trap.upper_short_trap_score,
        retail_trap_reasons,
        timing_reasons,
        alpha.signal.expectancy_grade.label(),
        alpha.signal.score,
        alpha.signal.expectancy_r,
        time_sync,
        confirmation,
        blocker,
        plan,
        liquidity_diagnostics
    )
}

fn format_alpha_time_sync_cn(decision: &MarketDecision) -> String {
    let conclusion_time = Utc::now();
    let kline_time = format_local_time_ms(decision.features.ts);
    let Some(snapshot) = decision.liquidity_context.as_ref() else {
        return format!(
            "时间\n  结论={} | K线={} | 盘口=无快照",
            format_local_time(conclusion_time),
            kline_time
        );
    };
    let snapshot_time = snapshot.generated_at;
    let age_ms = (conclusion_time - snapshot_time).num_milliseconds().max(0);
    format!(
        "时间\n  结论={} | K线={} | 盘口={}前({}) | 价格源={}",
        format_local_time(conclusion_time),
        kline_time,
        format_age_ms(age_ms),
        format_local_time(snapshot_time),
        format_price_source_compact(snapshot.snapshot.liquidity_map.current_price_source)
    )
}

pub(super) fn format_local_time_ms(ts_ms: i64) -> String {
    Utc.timestamp_millis_opt(ts_ms)
        .single()
        .map(format_local_time)
        .unwrap_or_else(|| "未知".to_string())
}

pub(super) fn format_local_time(time: DateTime<Utc>) -> String {
    time.with_timezone(&Local).format("%H:%M:%S").to_string()
}

pub(super) fn format_age_ms(age_ms: i64) -> String {
    if age_ms < 1_000 {
        format!("{age_ms}ms")
    } else {
        format!("{:.1}s", age_ms as f64 / 1_000.0)
    }
}

pub(super) fn format_price_source_compact(source: CurrentPriceSource) -> &'static str {
    match source {
        CurrentPriceSource::AggTradeLast => "aggTrade",
        CurrentPriceSource::ContinuousKlineLiveClose => "K线实时close",
        CurrentPriceSource::ContinuousKlineClosedClose => "K线已收close",
        CurrentPriceSource::Unavailable => "不可用",
    }
}

pub(super) fn format_liquidity_diagnostics_cn(decision: &MarketDecision) -> String {
    let Some(snapshot) = decision.liquidity_context.as_ref() else {
        return "盘口诊断=无快照".to_string();
    };
    let payload = &snapshot.snapshot;
    let latency = &payload.latency;
    let monitor = payload
        .liquidity_map
        .monitor
        .as_ref()
        .or(payload.monitor.as_ref());
    let confidence = match payload.data_confidence {
        DataConfidence::High => "HIGH",
        DataConfidence::Medium => "MEDIUM",
        DataConfidence::Low => "LOW",
    };
    let execution = if payload.is_execution_grade && latency.is_execution_grade {
        "执行级"
    } else {
        "非执行级"
    };
    let cvd = monitor
        .and_then(|monitor| monitor.trade_flow.as_ref())
        .map(|flow| format!("{:?}", flow.cvd_trend))
        .unwrap_or_else(|| "缺失".to_string());
    let depth_pressure = monitor
        .map(|monitor| format!("{:?}", monitor.depth_pressure))
        .unwrap_or_else(|| "缺失".to_string());
    let liquidation = monitor
        .and_then(|monitor| monitor.liquidation_flow.as_ref())
        .map(format_liquidation_flow_compact)
        .unwrap_or_else(|| "暂无".to_string());
    let volume_profile = monitor
        .map(format_volume_profiles_compact)
        .unwrap_or_else(|| "暂无".to_string());
    format!(
        "盘口\n  状态={}/{} | CVD={} | 深度压力={}\n  清算流={}\n  VP={}\n  延迟 depth={} | orderbook={} | aggTrade={} | bookTicker={}",
        confidence,
        execution,
        cvd,
        depth_pressure,
        liquidation,
        volume_profile,
        feed_latency_label(latency.depth.as_ref()),
        optional_ms_label(latency.max_orderbook_age_ms),
        feed_latency_label(latency.agg_trade.as_ref()),
        feed_latency_label(latency.book_ticker.as_ref()),
    )
}

pub(super) fn format_volume_profiles_compact(
    monitor: &crate::liquidity::domain::types::MonitorSnapshot,
) -> String {
    if !monitor.volume_profiles.is_empty() {
        return monitor
            .volume_profiles
            .iter()
            .map(format_tick_volume_profile_window_compact)
            .collect::<Vec<_>>()
            .join(" | ");
    }
    monitor
        .tick_volume_profile
        .as_ref()
        .map(format_tick_volume_profile_window_compact)
        .unwrap_or_else(|| "暂无".to_string())
}

fn format_tick_volume_profile_window_compact(
    profile: &crate::liquidity::domain::types::TickVolumeProfileSnapshot,
) -> String {
    format!(
        "{}:POC={} VA={}~{} delta={} 位置={}",
        volume_profile_window_label(profile),
        optional_price_compact(profile.poc_price),
        optional_price_compact(profile.value_area_low),
        optional_price_compact(profile.value_area_high),
        format_signed_btc_compact(profile.delta_volume),
        format_volume_profile_position(profile.current_position),
    )
}

fn volume_profile_window_label(
    profile: &crate::liquidity::domain::types::TickVolumeProfileSnapshot,
) -> String {
    let base = match profile.window_secs {
        600 => "10m",
        3_600 => "1h",
        14_400 => "4h",
        86_400 => "24h",
        _ => "VP",
    };
    if profile.coverage_secs + 60 < profile.window_secs {
        format!(
            "{base}/覆盖{}",
            format_profile_duration(profile.coverage_secs)
        )
    } else {
        base.to_string()
    }
}

fn format_profile_duration(seconds: u64) -> String {
    if seconds >= 3_600 {
        format!("{:.1}h", seconds as f64 / 3_600.0)
    } else {
        format!("{}m", seconds / 60)
    }
}

fn optional_price_compact(value: Option<f64>) -> String {
    value
        .map(|price| format!("{price:.2}"))
        .unwrap_or_else(|| "-".to_string())
}

fn format_signed_btc_compact(value: f64) -> String {
    format!("{value:+.3}BTC")
}

fn format_volume_profile_position(
    position: crate::liquidity::domain::types::VolumeProfilePosition,
) -> &'static str {
    match position {
        crate::liquidity::domain::types::VolumeProfilePosition::BelowValueArea => "价值区下方",
        crate::liquidity::domain::types::VolumeProfilePosition::InsideValueArea => "价值区内",
        crate::liquidity::domain::types::VolumeProfilePosition::AboveValueArea => "价值区上方",
        crate::liquidity::domain::types::VolumeProfilePosition::Unknown => "未知",
    }
}

fn feed_latency_label(
    feed: Option<&crate::liquidity::service::contracts::FeedLatencySnapshot>,
) -> String {
    optional_ms_label(feed.and_then(|feed| feed.total_latency_ms))
}

fn optional_ms_label(value: Option<i64>) -> String {
    value
        .map(|value| format!("{value}ms"))
        .unwrap_or_else(|| "缺失".to_string())
}

pub(super) fn format_scan_reasons(decision: &MarketDecision, show_key_levels: bool) -> String {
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

#[allow(dead_code)]
#[cfg(test)]
pub(super) fn format_legacy_scan_decision_cn(decision: &MarketDecision, reasons: &str) -> String {
    let show_key_levels = decision.grade.shows_key_levels();
    let liquidity_diagnostics = format_liquidity_diagnostics_cn(decision);
    let waiting_for_high_confidence = decision_waiting_for_high_confidence(decision);
    let waiting_for_strategy_data = decision_waiting_for_strategy_data(decision);
    let has_structure_context = decision.market_structure_context.is_some();
    let (structure_phase, trade_location) = if waiting_for_strategy_data && !has_structure_context {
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
fn cn_execution_blocker(context: &crate::market_structure::MarketStructureContext) -> &'static str {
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
pub(super) fn is_strategy_data_wait_reason(reason: &str) -> bool {
    reason.contains("策略数据未就绪")
        || reason.contains("策略仍在预热")
        || reason.contains("策略行情过期")
        || reason.contains("策略行情连接降级/重连中")
}

#[cfg(test)]
fn cn_market_structure_phase(phase: crate::market_structure::MarketStructurePhase) -> &'static str {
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

pub(super) fn is_liquidity_execution_wait_reason(reason: &str) -> bool {
    reason.contains("高可信盘口未就绪")
        || reason.contains("高可信执行确认未就绪")
        || reason.contains("盘口总延迟=")
        || reason.contains("盘口可信度=")
        || reason.contains("盘口缺")
        || reason.contains("策略缺盘口数据")
}

pub(super) fn cn_data_health(health: DataHealth) -> &'static str {
    match health {
        DataHealth::Ready => "就绪",
        DataHealth::WarmingUp => "预热中",
        DataHealth::Degraded => "降级",
        DataHealth::Stale => "过期",
    }
}

pub(super) fn cn_direction(direction: MarketDirection) -> &'static str {
    match direction {
        MarketDirection::Long => "偏多",
        MarketDirection::Short => "偏空",
        MarketDirection::Range => "区间",
    }
}

pub(super) fn format_liquidation_flow_compact(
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
        format_usdt_compact(flow.window_10m.long_liq_usdt),
        format_usdt_compact(flow.window_10m.short_liq_usdt),
        format_signed_usdt_compact(flow.window_10m.net_long_minus_short_usdt),
        flow.window_10m.event_count,
        format_usdt_compact(flow.largest_liq_usdt_10m),
        bias,
        flow.last_side.as_deref().unwrap_or("-"),
        flow.last_age_ms
            .map(|age| age.to_string())
            .unwrap_or_else(|| "-".to_string())
    )
}

fn format_usdt_compact(value: f64) -> String {
    let abs = value.abs();
    if abs >= 1_000_000.0 {
        format!("{:.2}M", value / 1_000_000.0)
    } else if abs >= 1_000.0 {
        format!("{:.1}K", value / 1_000.0)
    } else {
        format!("{value:.0}")
    }
}

fn format_signed_usdt_compact(value: f64) -> String {
    if value >= 0.0 {
        format!("+{}", format_usdt_compact(value))
    } else {
        format!("-{}", format_usdt_compact(value.abs()))
    }
}

pub(super) fn optional_i64_label(value: Option<i64>) -> String {
    value
        .map(|value| value.to_string())
        .unwrap_or_else(|| "-".to_string())
}
