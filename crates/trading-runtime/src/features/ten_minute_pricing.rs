use crate::types::{Candle, LiveWindowState, OiPoint, TenMinuteBaseFeaturesV1};

const EVENT_WINDOW_MS: i64 = 600_000;

pub fn build_ten_minute_base_features(
    futures: &[Candle],
    spot: &[Candle],
    oi: &[OiPoint],
    live_window: &LiveWindowState,
    generated_at_ms: i64,
) -> TenMinuteBaseFeaturesV1 {
    let window_start_ms = generated_at_ms.div_euclid(EVENT_WINDOW_MS) * EVENT_WINDOW_MS;
    let target_settlement_ms = window_start_ms + EVENT_WINDOW_MS;
    let elapsed_ms = (generated_at_ms - window_start_ms).clamp(0, EVENT_WINDOW_MS);
    let remaining_ms = (target_settlement_ms - generated_at_ms).clamp(0, EVENT_WINDOW_MS);
    let anchor_update_ms = live_window.last_update.timestamp_millis();
    let window_anchor_verified =
        anchor_update_ms >= window_start_ms && anchor_update_ms < target_settlement_ms;
    let strike_price = window_anchor_verified
        .then(|| valid_price(live_window.window_open))
        .flatten();
    let current_price = valid_price(live_window.current_price);
    let distance_to_strike_bps = strike_price
        .zip(current_price)
        .map(|(strike, current)| log_change_bps(strike, current));

    let return_60s_bps = horizon_return_bps(futures, current_price, generated_at_ms, 60_000);
    let return_180s_bps = horizon_return_bps(futures, current_price, generated_at_ms, 180_000);
    let return_300s_bps = horizon_return_bps(futures, current_price, generated_at_ms, 300_000);
    let return_600s_bps = horizon_return_bps(futures, current_price, generated_at_ms, 600_000);
    let stats_60 = realized_stats(futures, generated_at_ms - 60_000, generated_at_ms);
    let stats_180 = realized_stats(futures, generated_at_ms - 180_000, generated_at_ms);
    let stats_600 = realized_stats(futures, generated_at_ms - 600_000, generated_at_ms);
    let volatility_source = stats_600.or(stats_180).or(stats_60);
    let remaining_volatility_bps = volatility_source.map(|stats| {
        let scale = (remaining_ms as f64 / stats.coverage_ms.max(1) as f64).sqrt();
        (stats.realized_volatility_bps * scale).max(0.01)
    });
    let z_to_strike = distance_to_strike_bps
        .zip(remaining_volatility_bps)
        .map(|(distance, volatility)| distance / volatility.max(0.01));

    let window_path = futures
        .iter()
        .filter(|candle| {
            candle.open_time >= window_start_ms && candle.close_time <= generated_at_ms
        })
        .collect::<Vec<_>>();
    let mfe_bps = strike_price.map(|strike| {
        let path_high = window_path
            .iter()
            .map(|candle| candle.high)
            .chain(current_price)
            .filter(|price| price.is_finite() && *price > 0.0)
            .fold(strike, f64::max);
        log_change_bps(strike, path_high)
    });
    let mae_bps = strike_price.map(|strike| {
        let path_low = window_path
            .iter()
            .map(|candle| candle.low)
            .chain(current_price)
            .filter(|price| price.is_finite() && *price > 0.0)
            .fold(strike, f64::min);
        log_change_bps(strike, path_low)
    });

    let futures_return_300 = return_300s_bps;
    let spot_current = price_at_or_before(spot, generated_at_ms);
    let spot_return_300 = horizon_return_bps(spot, spot_current, generated_at_ms, 300_000);
    let spot_perp_lead_bps = futures_return_300
        .zip(spot_return_300)
        .map(|(futures_return, spot_return)| futures_return - spot_return);
    let basis_change_bps = basis_change_bps(futures, spot, current_price, generated_at_ms, 300_000);
    let (oi_change_bps, oi_acceleration_bps) = oi_features(oi, generated_at_ms);

    let mut blockers = Vec::new();
    if !window_anchor_verified {
        blockers.push("window_anchor_unverified".to_string());
    } else if strike_price.is_none() {
        blockers.push("invalid_strike_price".to_string());
    }
    if current_price.is_none() {
        blockers.push("invalid_current_price".to_string());
    }
    if remaining_volatility_bps.is_none() {
        blockers.push("remaining_volatility_unavailable".to_string());
    }
    if remaining_ms == 0 {
        blockers.push("event_window_expired".to_string());
    }

    TenMinuteBaseFeaturesV1 {
        schema_version: "ten_minute_base.v1".to_string(),
        generated_at_ms,
        ready: blockers.is_empty(),
        blockers,
        window_start_ms,
        target_settlement_ms,
        strike_price,
        current_price,
        distance_to_strike_bps,
        remaining_secs: remaining_ms / 1_000,
        window_progress: elapsed_ms as f64 / EVENT_WINDOW_MS as f64,
        strike_cross_count: live_window.window_cross_count,
        mfe_bps,
        mae_bps,
        return_60s_bps,
        return_180s_bps,
        return_300s_bps,
        return_600s_bps,
        realized_volatility_60s_bps: stats_60.map(|stats| stats.realized_volatility_bps),
        realized_volatility_180s_bps: stats_180.map(|stats| stats.realized_volatility_bps),
        realized_volatility_600s_bps: stats_600.map(|stats| stats.realized_volatility_bps),
        upside_semivariance_bps2: volatility_source.map(|stats| stats.upside_semivariance_bps2),
        downside_semivariance_bps2: volatility_source.map(|stats| stats.downside_semivariance_bps2),
        jump_score: volatility_source.map(|stats| stats.jump_score),
        remaining_volatility_bps,
        z_to_strike,
        spot_perp_lead_bps,
        basis_change_bps,
        oi_change_bps,
        oi_acceleration_bps,
    }
}

#[derive(Clone, Copy)]
struct RealizedStats {
    realized_volatility_bps: f64,
    upside_semivariance_bps2: f64,
    downside_semivariance_bps2: f64,
    jump_score: f64,
    coverage_ms: i64,
}

fn realized_stats(candles: &[Candle], start_ms: i64, end_ms: i64) -> Option<RealizedStats> {
    let selected = candles
        .iter()
        .filter(|candle| candle.close_time >= start_ms && candle.close_time <= end_ms)
        .filter(|candle| valid_price(candle.close).is_some())
        .collect::<Vec<_>>();
    if selected.len() < 2 {
        return None;
    }
    let returns = selected
        .windows(2)
        .map(|pair| log_change_bps(pair[0].close, pair[1].close))
        .collect::<Vec<_>>();
    let variance_sum = returns.iter().map(|value| value * value).sum::<f64>();
    let upside = returns
        .iter()
        .filter(|value| **value > 0.0)
        .map(|value| value * value)
        .sum::<f64>();
    let downside = returns
        .iter()
        .filter(|value| **value < 0.0)
        .map(|value| value * value)
        .sum::<f64>();
    let rms = (variance_sum / returns.len() as f64).sqrt();
    let max_abs = returns.iter().map(|value| value.abs()).fold(0.0, f64::max);
    Some(RealizedStats {
        realized_volatility_bps: variance_sum.sqrt(),
        upside_semivariance_bps2: upside,
        downside_semivariance_bps2: downside,
        jump_score: if rms > f64::EPSILON {
            max_abs / rms
        } else {
            0.0
        },
        coverage_ms: (selected.last()?.close_time - selected.first()?.close_time).max(60_000),
    })
}

fn horizon_return_bps(
    candles: &[Candle],
    current_price: Option<f64>,
    generated_at_ms: i64,
    horizon_ms: i64,
) -> Option<f64> {
    let current = current_price?;
    let reference = price_at_or_before(candles, generated_at_ms - horizon_ms)?;
    Some(log_change_bps(reference, current))
}

fn price_at_or_before(candles: &[Candle], target_ms: i64) -> Option<f64> {
    candles
        .iter()
        .filter(|candle| candle.close_time <= target_ms)
        .rev()
        .find_map(|candle| valid_price(candle.close))
}

fn basis_change_bps(
    futures: &[Candle],
    spot: &[Candle],
    futures_current: Option<f64>,
    generated_at_ms: i64,
    horizon_ms: i64,
) -> Option<f64> {
    let futures_current = futures_current?;
    let spot_current = price_at_or_before(spot, generated_at_ms)?;
    let futures_previous = price_at_or_before(futures, generated_at_ms - horizon_ms)?;
    let spot_previous = price_at_or_before(spot, generated_at_ms - horizon_ms)?;
    let current_basis = log_change_bps(spot_current, futures_current);
    let previous_basis = log_change_bps(spot_previous, futures_previous);
    Some(current_basis - previous_basis)
}

fn oi_features(oi: &[OiPoint], generated_at_ms: i64) -> (Option<f64>, Option<f64>) {
    let Some(current) = oi
        .iter()
        .rev()
        .find(|point| point.ts <= generated_at_ms && point.open_interest > 0.0)
    else {
        return (None, None);
    };
    let previous = oi
        .iter()
        .rev()
        .find(|point| point.ts <= generated_at_ms - 300_000 && point.open_interest > 0.0);
    let older = oi
        .iter()
        .rev()
        .find(|point| point.ts <= generated_at_ms - 600_000 && point.open_interest > 0.0);
    let change = previous.map(|point| log_change_bps(point.open_interest, current.open_interest));
    let acceleration = previous.zip(older).map(|(previous, older)| {
        let recent = log_change_bps(previous.open_interest, current.open_interest);
        let prior = log_change_bps(older.open_interest, previous.open_interest);
        recent - prior
    });
    (change, acceleration)
}

fn valid_price(price: f64) -> Option<f64> {
    (price.is_finite() && price > 0.0).then_some(price)
}

fn log_change_bps(from: f64, to: f64) -> f64 {
    (to / from).ln() * 10_000.0
}

#[cfg(test)]
mod tests {
    use chrono::{TimeZone, Utc};

    use super::build_ten_minute_base_features;
    use crate::types::{Candle, LiveWindowState, OiPoint};

    fn candle(minute: i64, open: f64, high: f64, low: f64, close: f64) -> Candle {
        Candle {
            open_time: minute * 60_000,
            close_time: (minute + 1) * 60_000,
            open,
            high,
            low,
            close,
            volume: 100.0,
            is_closed: true,
        }
    }

    fn live_window(current_price: f64, minute: u32) -> LiveWindowState {
        let timestamp = Utc.timestamp_millis_opt(minute as i64 * 60_000).unwrap();
        LiveWindowState {
            window_open: 100.0,
            current_price,
            window_ret: current_price / 100.0 - 1.0,
            window_cross_count: 2,
            minute_in_window: minute,
            last_update: timestamp,
            price_last_update: timestamp,
            price_source: Default::default(),
            liquidity_last_update: None,
        }
    }

    #[test]
    fn builds_contract_geometry_from_window_open() {
        let futures = vec![
            candle(0, 100.0, 101.0, 99.0, 100.5),
            candle(1, 100.5, 102.0, 100.0, 101.5),
            candle(2, 101.5, 103.0, 101.0, 102.0),
            candle(3, 102.0, 102.5, 98.0, 101.0),
            candle(4, 101.0, 102.5, 100.5, 102.0),
        ];
        let spot = futures.clone();
        let oi = vec![
            OiPoint {
                ts: 0,
                open_interest: 1_000.0,
            },
            OiPoint {
                ts: 300_000,
                open_interest: 1_010.0,
            },
        ];

        let features =
            build_ten_minute_base_features(&futures, &spot, &oi, &live_window(102.0, 5), 300_000);

        assert_eq!(features.schema_version, "ten_minute_base.v1");
        assert_eq!(features.strike_price, Some(100.0));
        assert_eq!(features.current_price, Some(102.0));
        assert_eq!(features.remaining_secs, 300);
        assert_eq!(features.window_progress, 0.5);
        assert!(features.distance_to_strike_bps.unwrap() > 190.0);
        assert!(features.mfe_bps.unwrap() > 290.0);
        assert!(features.mae_bps.unwrap() < -190.0);
        assert!(features.remaining_volatility_bps.unwrap() > 0.0);
        assert!(features.z_to_strike.unwrap().is_finite());
        assert!(features.ready);
    }

    #[test]
    fn separates_upside_and_downside_realized_variance() {
        let futures = vec![
            candle(0, 100.0, 100.5, 99.5, 100.0),
            candle(1, 100.0, 102.5, 99.8, 102.0),
            candle(2, 102.0, 102.2, 100.8, 101.0),
            candle(3, 101.0, 103.5, 100.9, 103.0),
        ];
        let features = build_ten_minute_base_features(
            &futures,
            &futures,
            &[],
            &live_window(103.0, 4),
            240_000,
        );

        assert!(features.upside_semivariance_bps2.unwrap() > 0.0);
        assert!(features.downside_semivariance_bps2.unwrap() > 0.0);
        assert!(
            features.upside_semivariance_bps2.unwrap()
                > features.downside_semivariance_bps2.unwrap()
        );
        assert!(features.jump_score.unwrap() >= 1.0);
    }

    #[test]
    fn invalid_contract_prices_are_explicitly_blocked() {
        let features = build_ten_minute_base_features(&[], &[], &[], &live_window(0.0, 1), 60_000);

        assert!(!features.ready);
        assert_eq!(features.current_price, None);
        assert_eq!(features.distance_to_strike_bps, None);
        assert!(
            features
                .blockers
                .iter()
                .any(|blocker| blocker == "invalid_current_price")
        );
    }

    #[test]
    fn ignores_future_spot_candles_in_as_of_features() {
        let futures = vec![
            candle(0, 100.0, 101.0, 99.0, 100.0),
            candle(4, 104.0, 106.0, 103.0, 105.0),
        ];
        let spot_as_of = vec![
            candle(0, 100.0, 100.5, 99.5, 100.0),
            candle(4, 101.0, 102.5, 100.5, 102.0),
        ];
        let mut spot_with_future = spot_as_of.clone();
        spot_with_future.push(candle(9, 102.0, 201.0, 101.0, 200.0));
        let live = live_window(105.0, 6);

        let expected = build_ten_minute_base_features(&futures, &spot_as_of, &[], &live, 360_000);
        let actual =
            build_ten_minute_base_features(&futures, &spot_with_future, &[], &live, 360_000);

        assert_eq!(actual.spot_perp_lead_bps, expected.spot_perp_lead_bps);
        assert_eq!(actual.basis_change_bps, expected.basis_change_bps);
    }

    #[test]
    fn rejects_previous_window_anchor_at_new_event_boundary() {
        let mut stale_window = live_window(101.0, 9);
        stale_window.last_update = Utc.timestamp_millis_opt(599_900).unwrap();

        let features = build_ten_minute_base_features(&[], &[], &[], &stale_window, 600_100);

        assert_eq!(features.window_start_ms, 600_000);
        assert_eq!(features.strike_price, None);
        assert!(
            features
                .blockers
                .iter()
                .any(|blocker| blocker == "window_anchor_unverified")
        );
    }
}
