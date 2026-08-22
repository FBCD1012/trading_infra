use std::io::IsTerminal;

use chrono::{DateTime, Local, TimeZone, Utc};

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

pub(super) fn format_estimated_liquidation_map_compact(
    map: &crate::liquidation_map::EstimatedLiquidationMap,
) -> String {
    if !map.ready {
        return format!("未来清算估算=未就绪({:?})", map.confidence);
    }
    let lower_long = selected_liquidation_band(map, true)
        .map(|band| {
            format!(
                "下方多头 {:.2}-{:.2} {} 强度{}",
                band.price_low,
                band.price_high,
                format_liquidation_amount_range(map, band, true),
                band.strength
            )
        })
        .unwrap_or_else(|| "下方多头 暂无".to_string());
    let upper_short = selected_liquidation_band(map, false)
        .map(|band| {
            format!(
                "上方空头 {:.2}-{:.2} {} 强度{}",
                band.price_low,
                band.price_high,
                format_liquidation_amount_range(map, band, false),
                band.strength
            )
        })
        .unwrap_or_else(|| "上方空头 暂无".to_string());
    let mode = if map.stabilized { "稳定/" } else { "" };
    format!(
        "未来清算估算={}置信度{:?} | {} | {}",
        mode, map.confidence, lower_long, upper_short
    )
}

#[allow(dead_code)]
pub(super) fn format_retail_crowding_event_compact(
    event: &super::retail_crowding::RetailCrowdingDisplayEvent,
    now: DateTime<Utc>,
) -> String {
    match event {
        super::retail_crowding::RetailCrowdingDisplayEvent::Stable {
            snapshot,
            stable_since,
        } => format_stable_crowding_line(snapshot, *stable_since, now),
        super::retail_crowding::RetailCrowdingDisplayEvent::Shock { at } => format!(
            "[拥挤] {} | 瞬时冲击，原状态暂停参考",
            at.with_timezone(&Local).format("%H:%M")
        ),
        super::retail_crowding::RetailCrowdingDisplayEvent::Invalid { at } => format!(
            "[拥挤] {} | 多空优势消失，暂停参考",
            at.with_timezone(&Local).format("%H:%M")
        ),
    }
}

pub(super) fn format_stable_retail_crowding_compact(
    stable: &super::retail_crowding::StableRetailCrowding,
    now: DateTime<Utc>,
) -> String {
    format_stable_crowding_line(&stable.snapshot, stable.since, now)
}

fn format_stable_crowding_line(
    snapshot: &crate::observation::retail_crowding::RetailCrowdingSnapshot,
    stable_since: DateTime<Utc>,
    now: DateTime<Utc>,
) -> String {
    use crate::observation::retail_crowding::RetailCrowdingSide;
    let stable_seconds = now.signed_duration_since(stable_since).num_seconds().max(0);
    let time = now.with_timezone(&Local).format("%H:%M");
    match snapshot.dominant_side {
        RetailCrowdingSide::Long => format!(
            "[拥挤] {time} | 多{} > 空{} | 多入≈{} | 下清≈{} | 稳定{}s",
            snapshot.long.score,
            snapshot.short.score,
            format_zone_center(snapshot.long.entry_zone.as_ref()),
            format_zone_center(snapshot.long.liquidation_zone.as_ref()),
            stable_seconds
        ),
        RetailCrowdingSide::Short => format!(
            "[拥挤] {time} | 空{} > 多{} | 空入≈{} | 上清≈{} | 稳定{}s",
            snapshot.short.score,
            snapshot.long.score,
            format_zone_center(snapshot.short.entry_zone.as_ref()),
            format_zone_center(snapshot.short.liquidation_zone.as_ref()),
            stable_seconds
        ),
        RetailCrowdingSide::Balanced => {
            format!("[拥挤] {time} | 多空均衡 | 稳定{}s", stable_seconds)
        }
        RetailCrowdingSide::Unknown => format!("[拥挤] {time} | 状态未形成"),
    }
}

fn format_zone_center(
    zone: Option<&crate::observation::retail_crowding::RetailPriceZone>,
) -> String {
    zone.map_or_else(
        || "-".to_string(),
        |zone| format!("{:.0}", (zone.price_low + zone.price_high) * 0.5),
    )
}

fn selected_liquidation_band(
    map: &crate::liquidation_map::EstimatedLiquidationMap,
    long_side: bool,
) -> Option<&crate::liquidation_map::EstimatedLiquidationBand> {
    let selected_price = if long_side {
        map.selected_long_price_low
    } else {
        map.selected_short_price_low
    };
    selected_price
        .and_then(|price| {
            map.bands
                .iter()
                .find(|band| (band.price_low - price).abs() < 0.001)
        })
        .or_else(|| {
            map.bands
                .iter()
                .filter(|band| {
                    if long_side {
                        band.price_high <= map.current_price && band.long_liquidation_usdt > 0.0
                    } else {
                        band.price_low >= map.current_price && band.short_liquidation_usdt > 0.0
                    }
                })
                .max_by(|left, right| {
                    liquidation_side_amount(left, long_side)
                        .total_cmp(&liquidation_side_amount(right, long_side))
                })
        })
}

fn format_liquidation_amount_range(
    map: &crate::liquidation_map::EstimatedLiquidationMap,
    stable_band: &crate::liquidation_map::EstimatedLiquidationBand,
    long_side: bool,
) -> String {
    let stable_amount = liquidation_side_amount(stable_band, long_side);
    let raw_amount = map
        .raw_bands
        .iter()
        .find(|band| (band.price_low - stable_band.price_low).abs() < 0.001)
        .map(|band| liquidation_side_amount(band, long_side))
        .unwrap_or(stable_amount);
    if map.stabilized && (raw_amount - stable_amount).abs() > stable_amount.abs() * 0.01 {
        format!(
            "{}~{}",
            format_usdt_compact(stable_amount.min(raw_amount)),
            format_usdt_compact(stable_amount.max(raw_amount))
        )
    } else {
        format!("≈{}", format_usdt_compact(stable_amount))
    }
}

fn liquidation_side_amount(
    band: &crate::liquidation_map::EstimatedLiquidationBand,
    long_side: bool,
) -> f64 {
    if long_side {
        band.long_liquidation_usdt
    } else {
        band.short_liquidation_usdt
    }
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

#[cfg(test)]
pub(super) mod tests {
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
    pub(super) fn is_strategy_data_wait_reason(reason: &str) -> bool {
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
