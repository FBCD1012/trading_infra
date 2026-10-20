use anyhow::{ensure, Result};
pub fn trade_flow<'a>(
    trades: impl Iterator<Item = &'a trading_core::liquidity_service::AggTradeSnapshot>,
    cutoff: i64,
) -> Result<Vec<f64>> {
    use std::collections::BTreeMap;
    ensure!(cutoff >= 30000 && cutoff % 1000 == 0, "DYNAMIC_FLOW_CUTOFF");
    #[derive(Default)]
    struct Bin {
        first: Option<f64>,
        last: Option<f64>,
        buy: f64,
        sell: f64,
        count: usize,
        max: f64,
        path: f64,
    }
    let mut bins = BTreeMap::<i64, Bin>::new();
    let mut previous: Option<(u64, i64)> = None;
    for t in trades
        .filter(|t| t.ts.timestamp_millis() > cutoff - 30000 && t.ts.timestamp_millis() <= cutoff)
    {
        let id = t
            .aggregate_trade_id
            .ok_or_else(|| anyhow::anyhow!("DYNAMIC_FLOW_ID"))?;
        let time = t.ts.timestamp_millis();
        ensure!(
            t.price.is_finite()
                && t.price > 0.
                && t.quantity.is_finite()
                && t.quantity > 0.
                && previous.is_none_or(|(prev, ts)| prev.checked_add(1) == Some(id) && time >= ts),
            "DYNAMIC_FLOW_GAP_OR_VALUE"
        );
        previous = Some((id, time));
        let bin = bins.entry((time + 999) / 1000 * 1000).or_default();
        if let Some(last) = bin.last {
            bin.path += (t.price / last - 1.).abs() * 10000.;
        } else {
            bin.first = Some(t.price);
        }
        let value = t.price * t.quantity;
        if t.aggressive_buy {
            bin.buy += value;
        } else {
            bin.sell += value;
        }
        bin.count += 1;
        bin.max = bin.max.max(value);
        bin.last = Some(t.price);
    }
    let mut x = Vec::with_capacity(27);
    for horizon in [5000, 15000, 30000] {
        let (mut buy, mut sell, mut count, mut max, mut path) = (0., 0., 0usize, 0f64, 0.);
        let (mut first, mut last): (Option<f64>, Option<f64>) = (None, None);
        for (_, b) in bins.range((
            std::ops::Bound::Excluded(cutoff - horizon),
            std::ops::Bound::Included(cutoff),
        )) {
            let price = b.first.unwrap();
            if let Some(p) = last {
                path += (price / p - 1.).abs() * 10000.;
            }
            first.get_or_insert(price);
            last = b.last;
            path += b.path;
            buy += b.buy;
            sell += b.sell;
            count += b.count;
            max = max.max(b.max);
        }
        ensure!(count > 0 && buy + sell > 0., "DYNAMIC_FLOW_EMPTY_INTERVAL");
        let displacement = (last.unwrap() / first.unwrap() - 1.) * 10000.;
        x.extend([
            buy.ln_1p(),
            sell.ln_1p(),
            (count as f64).ln_1p(),
            max.ln_1p(),
            (buy - sell) / (buy + sell),
            displacement,
            path,
            f64::from(path > 0.),
            if path > 0. { displacement / path } else { 0. },
        ]);
    }
    ensure!(x.iter().all(|v| v.is_finite()), "DYNAMIC_FLOW_VALUES");
    Ok(x)
}

pub fn correction_inputs(
    base: f64,
    path: &[f64],
    q120: &[f64],
    t120: &[f64],
    t180: &[f64],
) -> Result<Vec<f64>> {
    ensure!(
        base.is_finite()
            && (0.0..=1.).contains(&base)
            && path.len() == 9
            && q120.len() == 6
            && t120.len() == 27
            && t180.len() == 27
            && q120.iter().all(|v| v.is_finite() && *v >= 0.),
        "DYNAMIC_INPUT_SHAPE"
    );
    // Exact order and arithmetic of causal_joint_retraining::correction_inputs.
    let mut x = vec![base];
    x.extend(path);
    x.extend(q120.iter().map(|v| v.ln_1p()));
    x.extend(path.iter().zip(q120).map(|(a, b)| a - b.ln_1p()));
    x.extend(t180);
    x.extend(t120);
    x.extend(t180.iter().zip(t120).map(|(a, b)| a - b));
    ensure!(
        x.len() == 103 && x.iter().all(|v| v.is_finite()),
        "DYNAMIC_INPUT_VALUES"
    );
    Ok(x)
}

pub fn path120(path: &crate::fixed_joint_model::FrozenPath, features: &[f64]) -> Result<Vec<f64>> {
    use anyhow::Context;
    let mut values = vec![];
    for side in ["up", "down"] {
        let h = path
            .heads
            .iter()
            .find(|h| h.phase == 120 && h.side == side)
            .context("PATH_HEAD")?;
        let q = if h.models.is_empty() {
            h.constants
        } else {
            [
                h.models[0].predict(features)?,
                h.models[1].predict(features)?,
                h.models[2].predict(features)?,
            ]
        };
        values.extend(
            crate::ten_minute_path_risk_v2::project_non_crossing_quantiles(q.map(|v| v.max(0.))),
        );
    }
    Ok(values)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn trained_flow_preserves_intrasecond_path_and_excludes_left_endpoint() {
        let trade = |id, t, price| trading_core::liquidity_service::AggTradeSnapshot {
            aggregate_trade_id: Some(id),
            first_trade_id: None,
            last_trade_id: None,
            ts: chrono::DateTime::from_timestamp_millis(t).unwrap(),
            local_received_at: chrono::DateTime::from_timestamp_millis(t + 1).unwrap(),
            price,
            quantity: 1.,
            aggressive_buy: true,
            exchange_event_time: None,
            transaction_time: None,
            committed_frame: None,
        };
        let mut trades = vec![
            trade(1, 25000, 200.),
            trade(2, 29500, 100.),
            trade(3, 29600, 101.),
            trade(4, 29700, 100.),
        ];
        let x = trade_flow(trades.iter(), 30000).unwrap();
        assert_eq!(x[0], 301f64.ln_1p());
        assert_eq!(x[5], 0.);
        assert_eq!(
            x[6],
            (101f64 / 100. - 1.).abs() * 10000. + (100f64 / 101. - 1.).abs() * 10000.
        );
        assert_eq!(x[7], 1.);
        trades.push(trade(5, 30001, 1e6));
        assert_eq!(trade_flow(trades.iter(), 30000).unwrap(), x);
        assert!(
            trade_flow(trades.iter(), 40000).is_err(),
            "empty 5-second interval is unavailable, not zero-filled"
        );
    }
    #[test]
    fn feature_order_matches_saved_training_contract_not_legacy_wall() {
        let path = (1..=9).map(f64::from).collect::<Vec<_>>();
        let a = (0..27).map(f64::from).collect::<Vec<_>>();
        let b = (27..54).map(f64::from).collect::<Vec<_>>();
        let x = correction_inputs(0.61, &path, &[2.; 6], &a, &b).unwrap();
        assert_eq!(x.len(), 103);
        assert_eq!(x[0], 0.61);
        assert_eq!(&x[1..10], path);
        assert_eq!(&x[10..16], &[2f64.ln_1p(); 6]);
        assert_eq!(x[16], 1. - 2f64.ln_1p());
        assert_eq!(&x[22..49], b);
        assert_eq!(&x[49..76], a);
        assert_eq!(&x[76..], &[27.; 27]);
        assert!(correction_inputs(0.61, &path, &[2.; 6], &a[..26], &b).is_err());
        assert!(correction_inputs(f64::NAN, &path, &[2.; 6], &a, &b).is_err());
    }
}
