use std::io::IsTerminal;

use chrono::{DateTime, Local, TimeZone, Utc};

use crate::display_format::{
    compact_duration, compact_usdt, signed_compact_usdt, volume_profile_position,
};
use crate::{
    alpha::{AlphaDecision, assess_alpha_decision},
    config::{AlphaRuleStage, Config},
    event_contract::{SETTLEMENT_HORIZON_MINUTES, STANDARD_WIN_R},
    liquidity::domain::types::{CurrentPriceSource, DataConfidence},
    state::classifier::{HealthStatus, realtime_alpha_data_health},
    types::{
        DataHealth, LiveWindowState, MarketDecision, MarketDirection, MarketRegime,
        MarketRegimeSnapshot, MarketState,
    },
};

use super::WarmupStatus;

mod market_context;
mod scan_reasons;

pub(super) use market_context::*;
pub(super) use scan_reasons::*;

#[cfg(test)]
use crate::types::MarketAdvice;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct HeartbeatDecisionSnapshot {
    pub(super) state: MarketState,
    pub(super) direction: MarketDirection,
    pub(super) alpha_rule_label: Option<String>,
    pub(super) alpha_direction: Option<MarketDirection>,
}

impl HeartbeatDecisionSnapshot {
    pub(super) fn from_decision(decision: &MarketDecision) -> Self {
        let alpha = decision.alpha_decision.as_ref().map(|alpha| &alpha.signal);
        Self {
            state: decision.state,
            direction: decision.direction,
            alpha_rule_label: alpha.map(|signal| signal.rule_label.clone()),
            alpha_direction: alpha.map(|signal| signal.direction),
        }
    }
}

pub(super) fn terminal_effects_enabled() -> bool {
    if std::env::var("FORCE_COLOR").as_deref() == Ok("1") {
        return true;
    }
    if std::env::var_os("NO_COLOR").is_some() || std::env::var("TERM").as_deref() == Ok("dumb") {
        return false;
    }
    std::io::stdout().is_terminal()
}

pub(super) fn style_terminal_pulse(text: &str, enabled: bool) -> String {
    if !enabled {
        return text.to_string();
    }
    let metadata_code = "38;5;65";
    let mut styled = format!("\u{1b}[{metadata_code}m{text}\u{1b}[0m");
    for (needle, code) in [
        ("[保活]", "38;5;40"),
        ("[运行]", "38;5;40"),
        ("[清算地图]", "38;5;40"),
        ("[散户拥挤]", "38;5;40"),
        ("[拥挤]", "38;5;40"),
        ("[Poly]", "38;5;40"),
        ("[RUNTIME]", "38;5;40"),
        ("[SETTLEMENT]", "38;5;40"),
        ("[STRATEGY]", "38;5;40"),
        ("[MARKET]", "38;5;40"),
        ("[Alpha结果]", "38;5;40"),
        ("[候选信号]", "38;5;179"),
        ("[执行做多]", "1;38;5;48"),
        ("[执行做空]", "1;38;5;48"),
        ("[结算WIN]", "1;38;5;48"),
        ("[结算LOSS]", "1;38;5;203"),
        ("[观察结算]", "38;5;40"),
        ("结果=WIN", "1;38;5;48"),
        ("结果=LOSS", "1;38;5;203"),
        ("数据 OK", "38;5;40"),
        ("数据 预热", "38;5;179"),
        ("数据 降级", "38;5;179"),
        ("数据 过期", "1;38;5;203"),
        ("源 不可用", "38;5;179"),
        ("异常 OI过期", "1;38;5;203"),
        ("Poly 换期", "38;5;179"),
        ("数据=就绪", "38;5;40"),
        ("状态=实时", "38;5;40"),
        ("状态=陈旧", "1;38;5;203"),
        ("状态=等待报价", "38;5;179"),
        ("状态=等待换期", "38;5;179"),
        ("状态=采集器停更", "1;38;5;203"),
        ("自动换期=失败", "1;38;5;203"),
        ("约束=通过", "38;5;40"),
        ("约束=报价陈旧", "1;38;5;203"),
        ("约束=概率不闭合", "1;38;5;203"),
        ("约束=概率持平", "38;5;179"),
        ("约束=合约错期", "1;38;5;203"),
        ("约束=双边缺失", "38;5;179"),
        ("约束=单边缺失", "38;5;179"),
        ("状态=HIGH/执行级", "1;38;5;48"),
        ("方向=偏多", "38;5;40"),
        ("方向=偏空", "38;5;179"),
        ("主导=多头", "38;5;40"),
        ("主导=空头", "38;5;179"),
        ("执行=true", "1;38;5;48"),
        ("执行=false", "38;5;179"),
        ("置信度High", "38;5;40"),
        ("价格源=不可用", "38;5;179"),
        ("数据=过期", "1;38;5;203"),
        ("LIQUIDITY LINKED", "1;38;5;48"),
        ("WAL/DEFERRED", "1;38;5;48"),
        ("LIVE ", "1;38;5;48"),
        ("STREAMS ARMED", "1;38;5;48"),
        ("REALTIME ALPHA", "38;5;40"),
    ] {
        styled = styled.replace(
            needle,
            &format!("\u{1b}[{code}m{needle}\u{1b}[{metadata_code}m"),
        );
    }
    styled
}

pub(super) fn format_strategy_heartbeat_cn(
    config: &Config,
    live_window: &LiveWindowState,
    health: &HealthStatus,
    now: DateTime<Utc>,
    warmup: Option<&WarmupStatus>,
    _estimated_liquidation_map: Option<&crate::liquidation_map::EstimatedLiquidationMap>,
    market_regime: Option<&MarketRegimeSnapshot>,
    latest_decision: Option<&HeartbeatDecisionSnapshot>,
) -> String {
    let alpha_data_health = realtime_alpha_data_health(config, health, now);
    let oi_stale = health
        .oi_last_update
        .map(|updated_at| (now - updated_at).num_seconds().max(0) > config.oi.stale_after_secs)
        .unwrap_or(true);
    let oi_detail = if oi_stale { " | 异常 OI过期" } else { "" };
    let kline_age_ms = (now - live_window.last_update).num_milliseconds().max(0);
    let price_age_ms = (now - live_window.price_last_update)
        .num_milliseconds()
        .max(0);
    let liquidity_age = live_window
        .liquidity_last_update
        .map(|updated_at| format_age_ms((now - updated_at).num_milliseconds().max(0)))
        .unwrap_or_else(|| "无".to_string());
    let warmup_detail = if warmup.is_some_and(|warmup| !warmup.is_complete()) {
        warmup
            .map(|warmup| format!(" | 预热 {}", warmup.progress_label()))
            .unwrap_or_else(|| " | 预热 进度未知".to_string())
    } else {
        String::new()
    };
    let regime = market_regime.cloned().unwrap_or_default();
    let decision_detail = latest_decision
        .map(|decision| {
            format!(
                "{}m {}·{}",
                crate::event_contract::EVENT_WINDOW_MINUTES,
                compact_market_state(decision.state),
                compact_direction(decision.direction)
            )
        })
        .unwrap_or_else(|| {
            format!(
                "{}m 等待首次评估",
                crate::event_contract::EVENT_WINDOW_MINUTES
            )
        });
    let alpha_detail = latest_decision
        .and_then(|decision| {
            decision
                .alpha_rule_label
                .as_ref()
                .zip(decision.alpha_direction)
        })
        .map(|(label, direction)| format!(" | A {label}·{}", compact_direction(direction)))
        .unwrap_or_default();
    let source_detail = match live_window.price_source {
        CurrentPriceSource::AggTradeLast => "",
        CurrentPriceSource::ContinuousKlineLiveClose => " | 源 K线实时",
        CurrentPriceSource::ContinuousKlineClosedClose => " | 源 K线收盘",
        CurrentPriceSource::Unavailable => " | 源 不可用",
    };
    format!(
        "[保活] {} | W{} | BTC {:.1} | 背景 {}{}·{} | {}{} | 数据 {} | age K{}/P{}/L{}{}{}{}",
        now.with_timezone(&chrono::Local).format("%H:%M:%S"),
        live_window.minute_in_window,
        live_window.current_price,
        compact_regime(regime.regime),
        regime.confidence,
        compact_direction(regime.direction),
        decision_detail,
        alpha_detail,
        compact_data_health(alpha_data_health),
        format_age_ms(kline_age_ms),
        format_age_ms(price_age_ms),
        liquidity_age,
        source_detail,
        oi_detail,
        warmup_detail,
    )
}

fn compact_data_health(health: DataHealth) -> &'static str {
    match health {
        DataHealth::Ready => "OK",
        DataHealth::WarmingUp => "预热",
        DataHealth::Degraded => "降级",
        DataHealth::Stale => "过期",
    }
}

fn compact_direction(direction: MarketDirection) -> &'static str {
    match direction {
        MarketDirection::Long => "多",
        MarketDirection::Short => "空",
        MarketDirection::Range => "中性",
    }
}

fn compact_regime(regime: MarketRegime) -> &'static str {
    match regime {
        MarketRegime::Unknown => "未知",
        MarketRegime::TrendDown => "下跌",
        MarketRegime::TrendUp => "上涨",
        MarketRegime::Range => "震荡",
        MarketRegime::Breakdown => "下破",
        MarketRegime::Breakout => "上破",
        MarketRegime::Pullback => "回抽",
        MarketRegime::Exhaustion => "衰竭",
        MarketRegime::HighVolNoise => "高波动",
    }
}

fn compact_market_state(state: MarketState) -> &'static str {
    match state {
        MarketState::TrendUp => "上行",
        MarketState::TrendDown => "下行",
        MarketState::Chop => "震荡",
        MarketState::LiquiditySweep => "扫流动性",
        MarketState::ExtremeVol => "极端波动",
        MarketState::NoTrade => "不交易",
    }
}

pub(super) fn append_polymarket_status_cn(mut heartbeat: String, status: &str) -> String {
    if status == "[Poly] 状态=等待换期" {
        heartbeat.push_str(" | Poly 换期");
    } else {
        heartbeat.push('\n');
        heartbeat.push_str(status);
    }
    heartbeat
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
    config: &Config,
    decision: &MarketDecision,
    last_idle_display_minute: &mut Option<i64>,
) -> bool {
    let Some(alpha) = decision.alpha_decision.as_ref() else {
        return false;
    };
    if config.alpha.stage_for_rule_id(alpha.signal.rule_id) != Some(AlphaRuleStage::Live) {
        return false;
    }
    if !alpha.signal.matched {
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
                "事件合约\n  入场参考={:.2} | 观察区={:.2}-{:.2}\n  固定结算={}m | WIN=+{:.1}R | LOSS=-1.0R",
                plan.entry_price,
                plan.entry_zone_low,
                plan.entry_zone_high,
                SETTLEMENT_HORIZON_MINUTES,
                STANDARD_WIN_R,
            )
        })
        .unwrap_or_else(|| "事件合约\n  等待盘口价格生成固定结算计划".to_string());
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
    let regime = &decision.features.market_regime;
    let regime_reasons = if regime.reasons.is_empty() {
        "无".to_string()
    } else {
        regime
            .reasons
            .iter()
            .take(3)
            .cloned()
            .collect::<Vec<_>>()
            .join("；")
    };
    let signal_panel = format_alpha_signal_panel(alpha);
    format!(
        "{}\n[Alpha结果] 第{}分钟\n机会\n  周期=10m | 方向={} | Alpha={} | 最终={}({}/100) | 结论={}\n评分\n  Alpha={} | 时机={}({}) | 流动性={} | 软因子={:+} | 因子={}\n市场\n  市场状态={} | 置信度={} | 方向={} | 原因={}\n散户磁吸\n  {} | 下方={} 上方={} | {}\n时机\n  {}\n研究先验\n  参考等级={} | 研究排序={} | 参考先验EV={:+.3}R | 参考胜率={:.1}%\n{}\n执行\n  {} | 盘口确认={} | 卡点={}\n{}\n{}",
        signal_panel,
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
        regime.label_cn(),
        regime.confidence,
        cn_direction(regime.direction),
        regime_reasons,
        assessment.retail_trap.label,
        assessment.retail_trap.lower_long_trap_score,
        assessment.retail_trap.upper_short_trap_score,
        retail_trap_reasons,
        timing_reasons,
        alpha.signal.expectancy_grade.label(),
        alpha.signal.score,
        alpha.signal.expectancy_r,
        alpha.signal.win_rate * 100.0,
        time_sync,
        alpha.execution_allowed,
        confirmation,
        blocker,
        plan,
        liquidity_diagnostics
    )
}

fn format_alpha_signal_panel(alpha: &AlphaDecision) -> String {
    let header = if alpha.execution_allowed {
        match alpha.signal.direction {
            MarketDirection::Long => "[执行做多]",
            MarketDirection::Short => "[执行做空]",
            _ => "[候选信号]",
        }
    } else {
        "[候选信号]"
    };
    let execution = if alpha.execution_allowed { "YES" } else { "NO" };
    let liquidity = alpha
        .liquidity
        .as_ref()
        .map(|liquidity| {
            if liquidity.confirmed {
                "通过"
            } else {
                "未通过"
            }
        })
        .unwrap_or("等待");
    let blocker = if alpha.blockers.is_empty() {
        if alpha.execution_allowed {
            "无".to_string()
        } else {
            "观察模式".to_string()
        }
    } else {
        alpha.blockers.join("；")
    };
    format!(
        "+-- {header} --------------------------------------+\n\
         | 策略={} | 方向={} | 执行={execution}\n\
         | 参考先验EV={:+.3}R | 研究排序={} | 盘口确认={liquidity}\n\
         | 卡点={blocker}\n\
         +----------------------------------------------------+",
        alpha.signal.rule_label,
        cn_direction(alpha.signal.direction),
        alpha.signal.expectancy_r,
        alpha.signal.score,
    )
}

fn format_alpha_time_sync_cn(decision: &MarketDecision) -> String {
    let output_time = Utc::now();
    let capture_time = Utc.timestamp_millis_opt(decision.features.ts).single();
    let capture_label = capture_time
        .map(format_local_time)
        .unwrap_or_else(|| "未知".to_string());
    let Some(snapshot) = decision.liquidity_context.as_ref() else {
        return format!(
            "时间\n  捕获={} | 确认=无盘口 | 输出={}\n  延迟 捕获→确认=无 | 确认→输出=无",
            capture_label,
            format_local_time(output_time),
        );
    };
    let confirmation_time = snapshot.generated_at;
    let capture_to_confirmation = capture_time
        .map(|capture_time| {
            format_elapsed_compact((confirmation_time - capture_time).num_milliseconds().max(0))
        })
        .unwrap_or_else(|| "未知".to_string());
    let confirmation_to_output =
        format_elapsed_compact((output_time - confirmation_time).num_milliseconds().max(0));
    format!(
        "时间\n  捕获={} | 确认={} | 输出={}\n  延迟 捕获→确认={} | 确认→输出={} | 价格源={}",
        capture_label,
        format_local_time(confirmation_time),
        format_local_time(output_time),
        capture_to_confirmation,
        confirmation_to_output,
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

fn format_elapsed_compact(age_ms: i64) -> String {
    if age_ms < 1_000 {
        format!("{age_ms}ms")
    } else if age_ms < 60_000 {
        format!("{:.1}s", age_ms as f64 / 1_000.0)
    } else {
        format!("{:.1}m", age_ms as f64 / 60_000.0)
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
    let estimated_liquidation_map = monitor
        .and_then(|monitor| monitor.estimated_liquidation_map.as_ref())
        .map(format_estimated_liquidation_map_compact)
        .unwrap_or_else(|| "未来清算估算=未就绪".to_string());
    format!(
        "盘口\n  状态={}/{} | CVD={} | 深度压力={}\n  清算流={}\n  {}\n  VP={}\n  延迟 depth={} | orderbook={} | aggTrade={} | bookTicker={}",
        confidence,
        execution,
        cvd,
        depth_pressure,
        liquidation,
        estimated_liquidation_map,
        volume_profile,
        feed_latency_label(latency.depth.as_ref()),
        optional_ms_label(latency.max_orderbook_age_ms),
        feed_latency_label(latency.agg_trade.as_ref()),
        feed_latency_label(latency.book_ticker.as_ref()),
    )
}
