use crate::{
    liquidity::domain::types::{CvdTrend, DepthPressure},
    types::{Candle, MarketDirection, MarketRegime, MarketRegimeSnapshot, SupertrendSnapshot},
};

const SHORT_WINDOW: usize = 5;
const LONG_WINDOW: usize = 30;
const CUSUM_THRESHOLD_BPS: f64 = 18.0;

pub fn build_market_regime_snapshot(
    candles: &[Candle],
    supertrend: &SupertrendSnapshot,
    atr_spike: f64,
    fakeout_rate: f64,
    wick_noise: f64,
    cvd_trend: Option<CvdTrend>,
    depth_pressure: Option<DepthPressure>,
) -> MarketRegimeSnapshot {
    if candles.len() < 8 {
        return MarketRegimeSnapshot {
            regime: MarketRegime::Unknown,
            direction: MarketDirection::Range,
            confidence: 0,
            change_event: None,
            reasons: vec!["样本不足".to_string()],
        };
    }

    let returns = log_returns(candles);
    let (cusum_event, cusum_score) = cusum_event(&returns);
    let short_mean = mean_tail(&returns, SHORT_WINDOW);
    let long_mean = mean_tail(&returns, LONG_WINDOW.min(returns.len()));
    let shift_bps = (short_mean - long_mean) * 10_000.0;
    let last = candles.last().expect("candles are non-empty");
    let prev = candles.get(candles.len().saturating_sub(4)).unwrap_or(last);
    let recent_ret_bps = if prev.close.abs() <= f64::EPSILON {
        0.0
    } else {
        (last.close / prev.close - 1.0) * 10_000.0
    };
    let flow_short = cvd_trend == Some(CvdTrend::Down)
        || depth_pressure == Some(DepthPressure::SellStrengthening);
    let flow_long =
        cvd_trend == Some(CvdTrend::Up) || depth_pressure == Some(DepthPressure::BuyStrengthening);
    let direction = regime_direction(supertrend.direction, recent_ret_bps, flow_long, flow_short);
    let mut reasons = Vec::new();
    if let Some(event) = cusum_event.as_ref() {
        reasons.push(event.clone());
    } else {
        reasons.push("CUSUM无事件".to_string());
    }
    if shift_bps.abs() >= 8.0 {
        reasons.push(format!("短长窗口偏离={shift_bps:+.1}bps"));
    }
    if flow_short || flow_long {
        reasons.push("盘口顺向".to_string());
    }

    let noisy = atr_spike >= 2.2 || (fakeout_rate >= 0.65 && wick_noise >= 0.65);
    if noisy && !flow_short && !flow_long {
        return MarketRegimeSnapshot {
            regime: MarketRegime::HighVolNoise,
            direction: MarketDirection::Range,
            confidence: 70,
            change_event: cusum_event,
            reasons: append_reason(reasons, "波动噪音偏高"),
        };
    }

    let regime = match (cusum_event.as_deref(), direction) {
        (Some("CUSUM向下"), MarketDirection::Short) => MarketRegime::Breakdown,
        (Some("CUSUM向上"), MarketDirection::Long) => MarketRegime::Breakout,
        _ if is_pullback_after_break(direction, supertrend, recent_ret_bps) => {
            MarketRegime::Pullback
        }
        _ if atr_spike >= 1.8
            && recent_ret_bps.signum() != shift_bps.signum()
            && shift_bps != 0.0 =>
        {
            MarketRegime::Exhaustion
        }
        _ if direction == MarketDirection::Short && (recent_ret_bps < -5.0 || shift_bps < -5.0) => {
            MarketRegime::TrendDown
        }
        _ if direction == MarketDirection::Long && (recent_ret_bps > 5.0 || shift_bps > 5.0) => {
            MarketRegime::TrendUp
        }
        _ => MarketRegime::Range,
    };

    let confidence = confidence_score(
        regime,
        cusum_score,
        shift_bps,
        atr_spike,
        flow_long,
        flow_short,
    );
    MarketRegimeSnapshot {
        regime,
        direction: match regime {
            MarketRegime::Breakdown | MarketRegime::TrendDown => MarketDirection::Short,
            MarketRegime::Breakout | MarketRegime::TrendUp => MarketDirection::Long,
            MarketRegime::Pullback => direction,
            _ => MarketDirection::Range,
        },
        confidence,
        change_event: cusum_event,
        reasons,
    }
}

pub fn enrich_market_regime_with_microstructure(
    snapshot: &mut MarketRegimeSnapshot,
    cvd_trend: Option<CvdTrend>,
    depth_pressure: Option<DepthPressure>,
) {
    let supports_short = snapshot.direction == MarketDirection::Short
        && (cvd_trend == Some(CvdTrend::Down)
            || depth_pressure == Some(DepthPressure::SellStrengthening));
    let supports_long = snapshot.direction == MarketDirection::Long
        && (cvd_trend == Some(CvdTrend::Up)
            || depth_pressure == Some(DepthPressure::BuyStrengthening));
    if supports_short || supports_long {
        if !snapshot.reasons.iter().any(|reason| reason == "盘口顺向") {
            snapshot.reasons.push("盘口顺向".to_string());
        }
        snapshot.confidence = (snapshot.confidence + 6).min(95);
    }
}

fn log_returns(candles: &[Candle]) -> Vec<f64> {
    candles
        .windows(2)
        .filter_map(|pair| {
            let prev = pair[0].close;
            let current = pair[1].close;
            (prev > 0.0 && current > 0.0).then(|| (current / prev).ln())
        })
        .collect()
}

fn cusum_event(returns: &[f64]) -> (Option<String>, f64) {
    let threshold = CUSUM_THRESHOLD_BPS / 10_000.0;
    let mut pos = 0.0_f64;
    let mut neg = 0.0_f64;
    let mut event = None;
    let mut score: f64 = 0.0;
    for ret in returns.iter().rev().take(12).rev() {
        pos = 0.0_f64.max(pos + ret);
        neg = 0.0_f64.min(neg + ret);
        if pos > threshold {
            event = Some("CUSUM向上".to_string());
            score = score.max(pos.abs() / threshold);
            pos = 0.0;
        }
        if neg < -threshold {
            event = Some("CUSUM向下".to_string());
            score = score.max(neg.abs() / threshold);
            neg = 0.0;
        }
    }
    (event, score)
}

fn mean_tail(values: &[f64], window: usize) -> f64 {
    if values.is_empty() || window == 0 {
        return 0.0;
    }
    let start = values.len().saturating_sub(window);
    values[start..].iter().sum::<f64>() / (values.len() - start) as f64
}

fn regime_direction(
    supertrend_direction: MarketDirection,
    recent_ret_bps: f64,
    flow_long: bool,
    flow_short: bool,
) -> MarketDirection {
    if supertrend_direction == MarketDirection::Short || recent_ret_bps <= -8.0 || flow_short {
        MarketDirection::Short
    } else if supertrend_direction == MarketDirection::Long || recent_ret_bps >= 8.0 || flow_long {
        MarketDirection::Long
    } else {
        MarketDirection::Range
    }
}

fn is_pullback_after_break(
    direction: MarketDirection,
    supertrend: &SupertrendSnapshot,
    recent_ret_bps: f64,
) -> bool {
    let near_line = supertrend
        .distance_bps
        .is_some_and(|distance| distance.abs() <= 25.0);
    near_line
        && ((direction == MarketDirection::Short && recent_ret_bps > 3.0)
            || (direction == MarketDirection::Long && recent_ret_bps < -3.0))
}

fn confidence_score(
    regime: MarketRegime,
    cusum_score: f64,
    shift_bps: f64,
    atr_spike: f64,
    flow_long: bool,
    flow_short: bool,
) -> u32 {
    let mut score: f64 = match regime {
        MarketRegime::Unknown => 0.0,
        MarketRegime::Range => 50.0,
        MarketRegime::HighVolNoise => 70.0,
        MarketRegime::Pullback => 62.0,
        MarketRegime::Exhaustion => 64.0,
        MarketRegime::TrendDown | MarketRegime::TrendUp => 60.0,
        MarketRegime::Breakdown | MarketRegime::Breakout => 68.0,
    };
    score += (cusum_score.min(2.0) * 8.0).round();
    score += (shift_bps.abs() / 3.0).min(10.0);
    if (flow_long || flow_short) && regime != MarketRegime::Range {
        score += 6.0;
    }
    if atr_spike >= 1.5 && regime != MarketRegime::HighVolNoise {
        score -= 4.0;
    }
    score.clamp(0.0, 95.0).round() as u32
}

fn append_reason(mut reasons: Vec<String>, reason: &str) -> Vec<String> {
    reasons.push(reason.to_string());
    reasons
}
