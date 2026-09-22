//! Pure prefix-only RAW Path features shared by online inference and offline fitting.
use crate::path_structure_raw_v2::{
    PathStructureRawObservationV2 as Observation, PathStructureRawTrajectoryPointV2 as Point,
};
use anyhow::{Result, ensure};

pub const FEATURE_NAMES: [&str; 20] = [
    "distance_to_strike_bps",
    "prefix_range_bps",
    "prefix_efficiency",
    "prefix_volatility_bps",
    "return_30s",
    "volatility_30s",
    "flow_imbalance_30s",
    "log_notional_30s",
    "log_trades_30s",
    "log_max_trade_30s",
    "return_60s",
    "volatility_60s",
    "flow_imbalance_60s",
    "log_notional_60s",
    "log_trades_60s",
    "log_max_trade_60s",
    "prefix_buy_fraction",
    "log_prefix_notional",
    "log_prefix_trades",
    "source_age_ms",
];

pub fn prefix_features(o: &Observation, points: &[Point], elapsed: i64) -> Result<Vec<f64>> {
    o.validate()?;
    ensure!(
        [120, 180].contains(&elapsed) && points.len() == elapsed as usize + 1,
        "complete phase prefix required"
    );
    for (i, p) in points.iter().enumerate() {
        p.validate()?;
        ensure!(
            p.event_id == o.event_id
                && p.window_start_ms == o.window_start_ms
                && p.target_settlement_ms == o.target_settlement_ms
                && p.second_ms == o.window_start_ms + i as i64 * 1000
                && p.valid
                && p.sequence_continuous
                && p.source_age_ms == p.second_ms - p.as_of_ms,
            "invalid phase prefix"
        );
    }
    let prefix = points;
    let price = prefix.last().unwrap().reference_price;
    let returns = |ps: &[Point]| {
        ps.windows(2)
            .map(|p| (p[1].reference_price / p[0].reference_price).ln() * 10000.)
            .collect::<Vec<_>>()
    };
    let rr = returns(prefix);
    let variation = rr.iter().map(|r| r.abs()).sum::<f64>();
    let range = prefix
        .iter()
        .map(|p| p.reference_price)
        .fold((f64::INFINITY, 0.0_f64), |(lo, hi), p| {
            (lo.min(p), hi.max(p))
        });
    let mut features = vec![
        (price / o.strike_price - 1.) * 10000.,
        (range.1 - range.0) / price * 10000.,
        if variation > 0. {
            (price / prefix[0].reference_price).ln().abs() * 10000. / variation
        } else {
            0.
        },
        rr.iter().map(|v| v * v).sum::<f64>().sqrt(),
    ];
    for h in [30, 60] {
        let ps = &prefix[prefix.len() - h - 1..];
        let rs = returns(ps);
        let buys = ps[1..]
            .iter()
            .map(|p| p.aggressive_buy_notional)
            .sum::<f64>();
        let sells = ps[1..]
            .iter()
            .map(|p| p.aggressive_sell_notional)
            .sum::<f64>();
        let total = buys + sells;
        features.extend([
            (price / ps[0].reference_price - 1.) * 10000.,
            rs.iter().map(|r| r * r).sum::<f64>().sqrt(),
            if total > 0. {
                (buys - sells) / total
            } else {
                0.
            },
            total.ln_1p(),
            ps[1..]
                .iter()
                .map(|p| p.trade_count as f64)
                .sum::<f64>()
                .ln_1p(),
            ps[1..]
                .iter()
                .map(|p| p.max_trade_notional)
                .fold(0.0_f64, f64::max)
                .ln_1p(),
        ]);
    }
    // T0 point covers the previous second: exclude it from within-window flow totals.
    let buy = prefix[1..]
        .iter()
        .map(|p| p.aggressive_buy_notional)
        .sum::<f64>();
    let sell = prefix[1..]
        .iter()
        .map(|p| p.aggressive_sell_notional)
        .sum::<f64>();
    features.extend([
        if buy + sell > 0. {
            buy / (buy + sell)
        } else {
            0.5
        },
        (buy + sell).ln_1p(),
        prefix[1..]
            .iter()
            .map(|p| p.trade_count as f64)
            .sum::<f64>()
            .ln_1p(),
        prefix.last().unwrap().source_age_ms as f64,
    ]);
    ensure!(
        features.len() == FEATURE_NAMES.len() && features.iter().all(|f| f.is_finite()),
        "invalid features"
    );
    Ok(features)
}
