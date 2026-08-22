use chrono::{DateTime, Utc};

use crate::{
    alpha::{
        AlphaDecision, evaluate_all_alpha_candidates_with_config, evaluate_alpha_signal_with_config,
    },
    config::Config,
    types::{
        AlertSeverity, DataHealth, FeatureSnapshot, KlineStructureBias, KlineStructureSetup,
        LiveWindowState, MarketAdvice, MarketDecision, MarketDirection, MarketGrade, MarketState,
        OiState,
    },
};

#[derive(Debug, Clone)]
pub struct HealthStatus {
    pub futures_last_update: DateTime<Utc>,
    pub spot_last_update: DateTime<Utc>,
    pub oi_last_update: Option<DateTime<Utc>>,
    pub warming_up: bool,
    pub ws_reconnecting: bool,
}

#[derive(Debug, Clone)]
pub struct HysteresisState {
    last_decision: Option<MarketDecision>,
    pending_upgrade_grade: Option<MarketGrade>,
    pending_upgrade_count: usize,
}

impl HysteresisState {
    pub fn new() -> Self {
        Self {
            last_decision: None,
            pending_upgrade_grade: None,
            pending_upgrade_count: 0,
        }
    }

    pub fn apply(&mut self, mut next: MarketDecision) -> MarketDecision {
        if let Some(previous) = &self.last_decision {
            if next.grade > previous.grade {
                self.pending_upgrade_grade = None;
                self.pending_upgrade_count = 0;
            } else if next.grade < previous.grade {
                if self.pending_upgrade_grade == Some(next.grade) {
                    self.pending_upgrade_count += 1;
                } else {
                    self.pending_upgrade_grade = Some(next.grade);
                    self.pending_upgrade_count = 1;
                }
                if self.pending_upgrade_count < 2 {
                    next.advice = MarketAdvice::NoTrade;
                    next.severity = previous.severity;
                    let reason = "等级升级确认中，等待下一次扫描确认".to_string();
                    if !next.reasons.iter().any(|existing| existing == &reason) {
                        next.reasons.push(reason);
                    }
                    if let Some(context) = next.market_structure_context.as_mut() {
                        context.execution_allowed = false;
                        if !context.liquidity_reason.contains("等级升级确认中") {
                            context
                                .liquidity_reason
                                .push_str("；等级升级确认中，等待下一次扫描确认");
                        }
                    }
                } else {
                    self.pending_upgrade_grade = None;
                    self.pending_upgrade_count = 0;
                }
            } else {
                self.pending_upgrade_grade = None;
                self.pending_upgrade_count = 0;
            }
        }
        self.last_decision = Some(next.clone());
        next
    }
}

fn ema_direction_1m(snapshot: &FeatureSnapshot) -> MarketDirection {
    if snapshot.ema20 > snapshot.ema60 && snapshot.ema20_slope > 0.0 && snapshot.ema60_slope > 0.0 {
        MarketDirection::Long
    } else if snapshot.ema20 < snapshot.ema60
        && snapshot.ema20_slope < 0.0
        && snapshot.ema60_slope < 0.0
    {
        MarketDirection::Short
    } else {
        MarketDirection::Range
    }
}

fn indicator_impulse_direction(snapshot: &FeatureSnapshot) -> MarketDirection {
    let long_ema_reclaim = snapshot.ema7 > snapshot.ema25
        && snapshot.ema7 > snapshot.ema99
        && snapshot.ema7_slope > 0.0
        && snapshot.ema25_slope > 0.0;
    let short_ema_reject = snapshot.ema7 < snapshot.ema25
        && snapshot.ema7 < snapshot.ema99
        && snapshot.ema7_slope < 0.0
        && snapshot.ema25_slope < 0.0;
    let long_momentum = (60.0..=88.0).contains(&snapshot.rsi6) && snapshot.williams_r14 >= -20.0;
    let short_momentum = (12.0..=40.0).contains(&snapshot.rsi6) && snapshot.williams_r14 <= -80.0;
    let volume_confirmed = snapshot.futures_volume_ratio >= 1.2;

    let long_impulse = long_ema_reclaim && long_momentum && volume_confirmed;
    let short_impulse = short_ema_reject && short_momentum && volume_confirmed;

    if long_impulse {
        MarketDirection::Long
    } else if short_impulse {
        MarketDirection::Short
    } else {
        MarketDirection::Range
    }
}

fn one_minute_signal_direction(snapshot: &FeatureSnapshot) -> MarketDirection {
    let ema_direction = ema_direction_1m(snapshot);
    if ema_direction != MarketDirection::Range {
        ema_direction
    } else {
        indicator_impulse_direction(snapshot)
    }
}

fn five_minute_flow_direction(snapshot: &FeatureSnapshot) -> MarketDirection {
    let spread_ok = snapshot.futures_spot_spread.abs() <= 0.0015;
    let long_flow = snapshot.futures_ret_5m >= 0.001 && snapshot.spot_ret_5m >= 0.0005 && spread_ok;
    let short_flow =
        snapshot.futures_ret_5m <= -0.001 && snapshot.spot_ret_5m <= -0.0005 && spread_ok;

    if long_flow {
        MarketDirection::Long
    } else if short_flow {
        MarketDirection::Short
    } else {
        MarketDirection::Range
    }
}

fn direction_5m(snapshot: &FeatureSnapshot) -> MarketDirection {
    if snapshot.ema20_5m > snapshot.ema60_5m
        && snapshot.ema20_slope_5m > 0.0
        && snapshot.ema60_slope_5m > 0.0
    {
        MarketDirection::Long
    } else if snapshot.ema20_5m < snapshot.ema60_5m
        && snapshot.ema20_slope_5m < 0.0
        && snapshot.ema60_slope_5m < 0.0
    {
        MarketDirection::Short
    } else {
        MarketDirection::Range
    }
}

fn kline_bias_direction(snapshot: &FeatureSnapshot) -> MarketDirection {
    if !snapshot.kline_structure.ready {
        return MarketDirection::Range;
    }
    match snapshot.kline_structure.bias {
        KlineStructureBias::Long => MarketDirection::Long,
        KlineStructureBias::Short => MarketDirection::Short,
        KlineStructureBias::Range => MarketDirection::Range,
    }
}

fn opposite_direction(direction: MarketDirection) -> MarketDirection {
    match direction {
        MarketDirection::Long => MarketDirection::Short,
        MarketDirection::Short => MarketDirection::Long,
        MarketDirection::Range => MarketDirection::Range,
    }
}

fn kline_structure_conflicts_with_5m(
    snapshot: &FeatureSnapshot,
    five_minute: MarketDirection,
    five_minute_flow: MarketDirection,
) -> bool {
    let kline_direction = kline_bias_direction(snapshot);
    if kline_direction == MarketDirection::Range {
        return false;
    }
    let opposite = opposite_direction(kline_direction);
    five_minute == opposite || five_minute_flow == opposite
}

fn event_window_direction(snapshot: &FeatureSnapshot) -> MarketDirection {
    let one_minute = one_minute_signal_direction(snapshot);
    let five_minute = direction_5m(snapshot);
    let five_minute_flow = five_minute_flow_direction(snapshot);
    let kline_direction = kline_bias_direction(snapshot);
    let window_up = snapshot.window_ret >= 0.0005;
    let window_down = snapshot.window_ret <= -0.0005;
    let window_direction = if window_up {
        MarketDirection::Long
    } else if window_down {
        MarketDirection::Short
    } else {
        MarketDirection::Range
    };
    let window_confirmed = window_direction != MarketDirection::Range
        && one_minute == window_direction
        && (five_minute != opposite_direction(window_direction)
            || five_minute_flow == window_direction);

    if window_confirmed {
        window_direction
    } else if one_minute != MarketDirection::Range && one_minute == five_minute {
        one_minute
    } else if kline_direction != MarketDirection::Range
        && !kline_structure_conflicts_with_5m(snapshot, five_minute, five_minute_flow)
        && window_direction != opposite_direction(kline_direction)
    {
        kline_direction
    } else {
        MarketDirection::Range
    }
}

fn apply_kline_structure_score(
    snapshot: &FeatureSnapshot,
    config: &Config,
    five_minute: MarketDirection,
    five_minute_flow: MarketDirection,
    score: &mut f64,
    reasons: &mut Vec<String>,
) {
    let structure = &snapshot.kline_structure;
    if !structure.ready {
        return;
    }

    match structure.bias {
        KlineStructureBias::Long => reasons.push("35K structure bias long".into()),
        KlineStructureBias::Short => reasons.push("35K structure bias short".into()),
        KlineStructureBias::Range => reasons.push("35K structure is range".into()),
    }

    match structure.setup {
        KlineStructureSetup::LongSweepReclaim => reasons.push("35K lower sweep reclaimed".into()),
        KlineStructureSetup::ShortSweepRejection => reasons.push("35K upper sweep rejected".into()),
        KlineStructureSetup::None
        | KlineStructureSetup::LongContinuation
        | KlineStructureSetup::ShortContinuation => {}
    }

    if kline_structure_conflicts_with_5m(snapshot, five_minute, five_minute_flow) {
        reasons.push("35K structure conflicts with 5m flow".into());
        *score += 5.0;
        return;
    }

    if structure.bias == KlineStructureBias::Range {
        return;
    }

    if structure.quality_score >= config.kline_structure.min_quality_for_a {
        *score += 20.0;
    } else if structure.quality_score >= config.kline_structure.min_quality_for_b {
        *score += 15.0;
    } else {
        *score += 8.0;
    }
    if structure.sweep_reclaim {
        *score += 10.0;
    }
}

fn trend_alignment_reason(
    snapshot: &FeatureSnapshot,
    one_minute: MarketDirection,
    five_minute: MarketDirection,
    five_minute_flow: MarketDirection,
) -> &'static str {
    let window_up = snapshot.window_ret >= 0.0015;
    let window_down = snapshot.window_ret <= -0.0015;
    let one_minute_pullback =
        snapshot.rsi6 > 0.0 && snapshot.rsi6 <= 50.0 && snapshot.williams_r14 <= -75.0;
    let one_minute_rebound =
        snapshot.rsi6 >= 50.0 && snapshot.williams_r14 >= -25.0 && snapshot.williams_r14 < 0.0;

    if window_up && one_minute_pullback {
        "10m window up but 1m momentum is retracing"
    } else if window_down && one_minute_rebound {
        "10m window down but 1m momentum is rebounding"
    } else if window_up && one_minute == MarketDirection::Short {
        "10m window up but 1m signal has turned down"
    } else if window_down && one_minute == MarketDirection::Long {
        "10m window down but 1m signal has turned up"
    } else if window_up
        && five_minute == MarketDirection::Short
        && five_minute_flow != MarketDirection::Long
    {
        "10m window up but 5m trend is still down"
    } else if window_down
        && five_minute == MarketDirection::Long
        && five_minute_flow != MarketDirection::Short
    {
        "10m window down but 5m trend is still up"
    } else if window_up && five_minute_flow != MarketDirection::Long {
        "10m window up but 5m flow is not confirmed"
    } else if window_down && five_minute_flow != MarketDirection::Short {
        "10m window down but 5m flow is not confirmed"
    } else {
        "10m/5m trend alignment is weak"
    }
}

fn score(snapshot: &FeatureSnapshot, config: &Config) -> (u32, Vec<String>, OiState) {
    let mut score: f64 = 0.0;
    let mut reasons = Vec::new();

    let event_direction = event_window_direction(snapshot);
    let one_min_direction = one_minute_signal_direction(snapshot);
    let five_min_direction = direction_5m(snapshot);
    let five_min_flow_direction = five_minute_flow_direction(snapshot);
    let impulse_direction = indicator_impulse_direction(snapshot);

    apply_kline_structure_score(
        snapshot,
        config,
        five_min_direction,
        five_min_flow_direction,
        &mut score,
        &mut reasons,
    );

    if event_direction != MarketDirection::Range
        && one_min_direction == event_direction
        && (five_min_direction == event_direction || five_min_flow_direction == event_direction)
    {
        score += 15.0;
        reasons.push(match event_direction {
            MarketDirection::Long => "10m window up with 5m confirmation".into(),
            MarketDirection::Short => "10m window down with 5m confirmation".into(),
            MarketDirection::Range => unreachable!("range direction is filtered above"),
        });
    } else if impulse_direction != MarketDirection::Range && impulse_direction == event_direction {
        score += 10.0;
        reasons.push(match impulse_direction {
            MarketDirection::Long => "1m indicator impulse up; 5m confirmation pending".into(),
            MarketDirection::Short => "1m indicator impulse down; 5m confirmation pending".into(),
            MarketDirection::Range => unreachable!("range impulse is filtered above"),
        });
    } else {
        reasons.push(
            trend_alignment_reason(
                snapshot,
                one_min_direction,
                five_min_direction,
                five_min_flow_direction,
            )
            .into(),
        );
    }
    if snapshot.window_ret.abs() > 0.002 {
        score += 10.0;
    }
    if snapshot.body_ratio_avg >= config.candle_quality.body_good {
        score += 10.0;
    } else if snapshot.body_ratio_avg < config.candle_quality.body_bad {
        reasons.push("body ratio is weak".into());
    }
    if snapshot.wick_noise <= config.candle_quality.wick_good {
        score += 10.0;
    } else if snapshot.wick_noise >= config.candle_quality.wick_bad {
        reasons.push("wick noise is elevated".into());
    }
    if snapshot.fakeout_rate <= config.fakeout.rate_good {
        score += 15.0;
    } else if snapshot.fakeout_rate >= config.fakeout.rate_bad {
        reasons.push("fakeout rate is high".into());
    }
    if snapshot.futures_spot_spread.abs() < 0.0015 {
        score += 10.0;
    } else {
        reasons.push("spot confirmation is weak".into());
    }
    if snapshot.spot_volume_ratio >= 1.0 {
        score += 10.0;
    }

    let oi_state = if snapshot.oi_change_5m > 0.003 && snapshot.window_ret > 0.0 {
        if snapshot.oi_accel > 0.001 {
            reasons.push("price up with accelerating OI".into());
            OiState::CrowdedLong
        } else {
            OiState::Healthy
        }
    } else if snapshot.oi_change_5m > 0.003 && snapshot.window_ret < 0.0 {
        if snapshot.oi_accel > 0.001 {
            reasons.push("price down with accelerating OI".into());
            OiState::CrowdedShort
        } else {
            OiState::Healthy
        }
    } else if snapshot.oi_change_5m < -0.001 && snapshot.window_ret > 0.0 {
        reasons.push("price up while OI falls".into());
        OiState::ShortCovering
    } else if snapshot.oi_change_5m < -0.001 && snapshot.window_ret < 0.0 {
        reasons.push("price down while OI falls".into());
        OiState::LongUnwind
    } else {
        OiState::Healthy
    };
    score += if oi_state == OiState::Healthy {
        15.0
    } else {
        5.0
    };

    (score.round() as u32, reasons, oi_state)
}

pub fn data_health(config: &Config, health: &HealthStatus, now: DateTime<Utc>) -> DataHealth {
    if health.ws_reconnecting {
        return DataHealth::Degraded;
    }
    let futures_age = (now - health.futures_last_update).num_seconds();
    let spot_age = (now - health.spot_last_update).num_seconds();
    let oi_age = health
        .oi_last_update
        .map(|ts| (now - ts).num_seconds())
        .unwrap_or(i64::MAX);
    if futures_age > config.health.futures_stale_after_secs
        || spot_age > config.health.spot_stale_after_secs
        || oi_age > config.oi.stale_after_secs
    {
        DataHealth::Stale
    } else {
        DataHealth::Ready
    }
}

pub fn realtime_alpha_data_health(
    config: &Config,
    health: &HealthStatus,
    now: DateTime<Utc>,
) -> DataHealth {
    if health.ws_reconnecting {
        return DataHealth::Degraded;
    }
    let futures_age = (now - health.futures_last_update).num_seconds();
    let spot_age = (now - health.spot_last_update).num_seconds();
    if futures_age > config.health.futures_stale_after_secs
        || spot_age > config.health.spot_stale_after_secs
    {
        DataHealth::Stale
    } else {
        DataHealth::Ready
    }
}

pub fn data_health_blockers(
    config: &Config,
    health: &HealthStatus,
    now: DateTime<Utc>,
) -> Vec<String> {
    let mut blockers = Vec::new();
    if health.ws_reconnecting {
        blockers.push("策略行情连接重连中".to_string());
    }

    let futures_age = (now - health.futures_last_update).num_seconds().max(0);
    if futures_age > config.health.futures_stale_after_secs {
        blockers.push(format!(
            "合约K线age={}s>{}s",
            futures_age, config.health.futures_stale_after_secs
        ));
    }

    let spot_age = (now - health.spot_last_update).num_seconds().max(0);
    if spot_age > config.health.spot_stale_after_secs {
        blockers.push(format!(
            "现货K线age={}s>{}s",
            spot_age, config.health.spot_stale_after_secs
        ));
    }

    match health.oi_last_update {
        Some(ts) => {
            let oi_age = (now - ts).num_seconds().max(0);
            if oi_age > config.oi.stale_after_secs {
                blockers.push(format!(
                    "OI age={}s>{}s",
                    oi_age, config.oi.stale_after_secs
                ));
            }
        }
        None => blockers.push("OI未接入".to_string()),
    }

    blockers
}

pub fn realtime_alpha_data_health_blockers(
    config: &Config,
    health: &HealthStatus,
    now: DateTime<Utc>,
) -> Vec<String> {
    let mut blockers = Vec::new();
    if health.ws_reconnecting {
        blockers.push("策略行情连接重连中".to_string());
    }

    let futures_age = (now - health.futures_last_update).num_seconds().max(0);
    if futures_age > config.health.futures_stale_after_secs {
        blockers.push(format!(
            "合约K线age={}s>{}s",
            futures_age, config.health.futures_stale_after_secs
        ));
    }

    let spot_age = (now - health.spot_last_update).num_seconds().max(0);
    if spot_age > config.health.spot_stale_after_secs {
        blockers.push(format!(
            "现货K线age={}s>{}s",
            spot_age, config.health.spot_stale_after_secs
        ));
    }

    blockers
}

pub fn oi_health_notes(config: &Config, health: &HealthStatus, now: DateTime<Utc>) -> Vec<String> {
    match health.oi_last_update {
        Some(ts) => {
            let oi_age = (now - ts).num_seconds().max(0);
            if oi_age > config.oi.stale_after_secs {
                vec![format!(
                    "OI辅助数据过期：age={}s>{}s，不参与Alpha硬确认",
                    oi_age, config.oi.stale_after_secs
                )]
            } else {
                Vec::new()
            }
        }
        None => vec!["OI辅助数据未接入，不参与Alpha硬确认".to_string()],
    }
}

pub fn evaluate_market(
    config: &Config,
    snapshot: FeatureSnapshot,
    health: DataHealth,
    live_window: &LiveWindowState,
) -> MarketDecision {
    let ts = snapshot.ts;
    let mut reasons = Vec::new();
    let mut grade;
    let state;
    let mut advice;
    let mut severity = AlertSeverity::Info;
    let direction = event_window_direction(&snapshot);
    let alpha_candidates = evaluate_all_alpha_candidates_with_config(config, &snapshot);
    let alpha_decision =
        evaluate_alpha_signal_with_config(config, &snapshot).map(AlphaDecision::from_signal);
    let one_min_direction = one_minute_signal_direction(&snapshot);
    let direction_5m = direction_5m(&snapshot);
    let (score, score_reasons, oi_state) = score(&snapshot, config);
    reasons.extend(score_reasons);

    if health == DataHealth::Stale {
        reasons.push("data feed is stale".into());
        return MarketDecision {
            ts,
            window_start: ts - live_window.minute_in_window as i64 * 60_000,
            scan_minute: live_window.minute_in_window,
            data_health: health,
            grade: MarketGrade::D,
            state: MarketState::NoTrade,
            direction,
            advice: MarketAdvice::NoTrade,
            severity: AlertSeverity::Danger,
            score: 0,
            oi_state,
            reasons: trim_reasons(reasons),
            alpha_decision,
            alpha_candidates,
            alpha_window_event: None,
            alpha_triggered_now: Vec::new(),
            market_structure_context: None,
            liquidity_context: None,
            features: snapshot,
        };
    }

    if snapshot.atr_spike >= config.atr.danger {
        reasons.push("atr spike is extreme".into());
        grade = MarketGrade::D;
        state = MarketState::ExtremeVol;
        advice = MarketAdvice::NoTrade;
        severity = AlertSeverity::Danger;
    } else if live_window.minute_in_window >= config.event_window.no_trade_after_minute {
        reasons.push("window is too close to settlement".into());
        grade = MarketGrade::D;
        state = MarketState::NoTrade;
        advice = MarketAdvice::NoTrade;
        severity = AlertSeverity::Danger;
    } else {
        if score >= 90 {
            grade = MarketGrade::APlus;
            advice = MarketAdvice::AllowTrade;
        } else if score >= 80 {
            grade = MarketGrade::A;
            advice = MarketAdvice::AllowTrade;
        } else if score >= 70 {
            grade = MarketGrade::AMinus;
            advice = MarketAdvice::SmallSize;
        } else if score >= 60 {
            grade = MarketGrade::B;
            advice = MarketAdvice::SmallSize;
        } else if score >= 40 {
            grade = MarketGrade::C;
            advice = MarketAdvice::SmallSize;
            severity = AlertSeverity::Warning;
        } else {
            grade = MarketGrade::D;
            advice = MarketAdvice::NoTrade;
            severity = AlertSeverity::Danger;
        }

        state = match direction {
            MarketDirection::Long => MarketState::TrendUp,
            MarketDirection::Short => MarketState::TrendDown,
            MarketDirection::Range => {
                if snapshot.window_cross_count > 3
                    || snapshot.fakeout_rate >= config.fakeout.rate_bad
                {
                    MarketState::LiquiditySweep
                } else {
                    MarketState::Chop
                }
            }
        };

        if direction_5m != MarketDirection::Range
            && one_min_direction != MarketDirection::Range
            && one_min_direction != direction_5m
            && grade.is_a_tier()
        {
            reasons.push("trend conflict caps grade".into());
            grade = MarketGrade::B;
            advice = MarketAdvice::SmallSize;
        }

        if kline_structure_conflicts_with_5m(
            &snapshot,
            direction_5m,
            five_minute_flow_direction(&snapshot),
        ) && grade.is_a_tier()
        {
            reasons.push("35K structure conflicts with 5m flow".into());
            grade = MarketGrade::B;
            advice = MarketAdvice::SmallSize;
        }

        if snapshot.futures_spot_spread > 0.002
            && snapshot.oi_accel > 0.001
            && grade < MarketGrade::C
        {
            reasons.push("futures lead without spot follow-through".into());
            grade = MarketGrade::C;
            advice = MarketAdvice::SmallSize;
            severity = AlertSeverity::Warning;
        }

        if snapshot.fakeout_rate >= config.fakeout.rate_bad
            && snapshot.wick_noise >= config.candle_quality.wick_bad
        {
            reasons.push("breakout quality is poor".into());
            if grade < MarketGrade::C {
                grade = MarketGrade::C;
            }
            advice = MarketAdvice::NoTrade;
            severity = AlertSeverity::Warning;
        }

        if health == DataHealth::WarmingUp || health == DataHealth::Degraded {
            reasons.push("data health caps confidence".into());
            if grade.is_a_tier() {
                grade = MarketGrade::B;
                advice = MarketAdvice::SmallSize;
            }
        }
    }

    MarketDecision {
        ts,
        window_start: ts - live_window.minute_in_window as i64 * 60_000,
        scan_minute: live_window.minute_in_window,
        data_health: health,
        grade,
        state,
        direction,
        advice,
        severity,
        score,
        oi_state,
        reasons: trim_reasons(reasons),
        alpha_decision,
        alpha_candidates,
        alpha_window_event: None,
        alpha_triggered_now: Vec::new(),
        market_structure_context: None,
        liquidity_context: None,
        features: snapshot,
    }
}

fn trim_reasons(mut reasons: Vec<String>) -> Vec<String> {
    reasons.sort();
    reasons.dedup();
    reasons.truncate(5);
    reasons
}

#[cfg(test)]
mod tests;
