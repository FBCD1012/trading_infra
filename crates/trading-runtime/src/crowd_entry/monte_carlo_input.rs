use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};

const RETURN_BUCKET_MS: i64 = 5_000;
const MIN_FIVE_SECOND_RETURNS: usize = 6;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MonteCarloTradeV1 {
    pub aggregate_trade_id: u64,
    pub ts_ms: i64,
    pub price: f64,
    pub quantity: f64,
    pub aggressive_buy: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct MonteCarloFlowWindowV1 {
    pub window_secs: u64,
    pub buy_qty: f64,
    pub sell_qty: f64,
}

impl MonteCarloFlowWindowV1 {
    pub fn new(window_secs: u64, buy_qty: f64, sell_qty: f64) -> Self {
        Self {
            window_secs,
            buy_qty,
            sell_qty,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct MonteCarloInputObservationV1 {
    pub contract_id: String,
    pub observed_at_ms: i64,
    pub target_ts_ms: i64,
    pub window_open_price: f64,
    pub signal_price: f64,
    pub recent_trades: Vec<MonteCarloTradeV1>,
    pub aggressive_buy_qty_10s: f64,
    pub aggressive_sell_qty_10s: f64,
    pub aggressive_buy_qty_60s: f64,
    pub aggressive_sell_qty_60s: f64,
    pub flow_windows: Vec<MonteCarloFlowWindowV1>,
    pub price_change_60s_bps: Option<f64>,
    pub realized_volatility_60s_bps: Option<f64>,
    pub realized_volatility_180s_bps: Option<f64>,
    pub realized_volatility_600s_bps: Option<f64>,
    pub visible_bid_depth_qty: f64,
    pub visible_ask_depth_qty: f64,
    pub bid_change_pct_30s: Option<f64>,
    pub ask_change_pct_30s: Option<f64>,
    pub oi_change_pct: Option<f64>,
    pub oi_is_stale: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MonteCarloInputV1 {
    pub contract_id: String,
    pub observed_at_ms: i64,
    pub target_ts_ms: i64,
    pub window_open_price: f64,
    pub signal_price: f64,
    pub recent_trades: Vec<MonteCarloTradeV1>,
    pub residual_returns_bps: Vec<f64>,
    pub aggressive_buy_qty_10s: f64,
    pub aggressive_sell_qty_10s: f64,
    pub aggressive_buy_qty_60s: f64,
    pub aggressive_sell_qty_60s: f64,
    #[serde(default)]
    pub flow_windows: Vec<MonteCarloFlowWindowV1>,
    pub price_change_60s_bps: Option<f64>,
    #[serde(default)]
    pub realized_volatility_60s_bps: Option<f64>,
    #[serde(default)]
    pub realized_volatility_180s_bps: Option<f64>,
    #[serde(default)]
    pub realized_volatility_600s_bps: Option<f64>,
    pub visible_bid_depth_qty: f64,
    pub visible_ask_depth_qty: f64,
    pub bid_change_pct_30s: Option<f64>,
    pub ask_change_pct_30s: Option<f64>,
    pub oi_change_pct: Option<f64>,
    pub blockers: Vec<String>,
}

pub fn build_monte_carlo_input(
    observed: MonteCarloInputObservationV1,
    min_recent_trades: usize,
) -> Result<MonteCarloInputV1> {
    ensure!(
        !observed.contract_id.trim().is_empty(),
        "contract ID is empty"
    );
    ensure!(
        observed.observed_at_ms >= 0,
        "observation timestamp is negative"
    );
    ensure!(
        observed.target_ts_ms > observed.observed_at_ms,
        "Monte Carlo target must be in the future"
    );
    ensure!(
        min_recent_trades >= 2,
        "minimum recent trades must be at least two"
    );

    let mut recent_trades = observed
        .recent_trades
        .into_iter()
        .filter(|trade| {
            trade.ts_ms <= observed.observed_at_ms
                && trade.ts_ms >= 0
                && trade.price.is_finite()
                && trade.price > 0.0
                && trade.quantity.is_finite()
                && trade.quantity > 0.0
        })
        .collect::<Vec<_>>();
    recent_trades.sort_by_key(|trade| (trade.ts_ms, trade.aggregate_trade_id));
    recent_trades.dedup_by_key(|trade| (trade.ts_ms, trade.aggregate_trade_id));

    let residual_returns_bps = five_second_returns_bps(&recent_trades);

    let mut blockers = Vec::new();
    if !valid_price(observed.window_open_price) {
        blockers.push("invalid_window_open_price".to_owned());
    }
    if !valid_price(observed.signal_price) {
        blockers.push("invalid_signal_price".to_owned());
    }
    if recent_trades.len() < min_recent_trades {
        blockers.push("insufficient_recent_trades".to_owned());
    }
    if residual_returns_bps.len() < MIN_FIVE_SECOND_RETURNS {
        blockers.push("insufficient_five_second_return_history".to_owned());
    }
    if !recent_trades.iter().any(|trade| trade.aggressive_buy) {
        blockers.push("missing_aggressive_buy_marks".to_owned());
    }
    if !recent_trades.iter().any(|trade| !trade.aggressive_buy) {
        blockers.push("missing_aggressive_sell_marks".to_owned());
    }
    if !valid_positive(observed.visible_bid_depth_qty) {
        blockers.push("invalid_bid_depth".to_owned());
    }
    if !valid_positive(observed.visible_ask_depth_qty) {
        blockers.push("invalid_ask_depth".to_owned());
    }
    let realized_volatility_60s_bps = valid_nonnegative(observed.realized_volatility_60s_bps);
    let realized_volatility_180s_bps = valid_nonnegative(observed.realized_volatility_180s_bps);
    let realized_volatility_600s_bps = valid_nonnegative(observed.realized_volatility_600s_bps);
    if realized_volatility_60s_bps.is_none()
        && realized_volatility_180s_bps.is_none()
        && realized_volatility_600s_bps.is_none()
    {
        blockers.push("missing_realized_volatility".to_owned());
    }

    let mut flow_windows = observed
        .flow_windows
        .into_iter()
        .filter(|window| {
            window.window_secs > 0
                && window.buy_qty.is_finite()
                && window.buy_qty >= 0.0
                && window.sell_qty.is_finite()
                && window.sell_qty >= 0.0
        })
        .collect::<Vec<_>>();
    flow_windows.sort_by_key(|window| window.window_secs);
    flow_windows.dedup_by_key(|window| window.window_secs);

    Ok(MonteCarloInputV1 {
        contract_id: observed.contract_id,
        observed_at_ms: observed.observed_at_ms,
        target_ts_ms: observed.target_ts_ms,
        window_open_price: observed.window_open_price,
        signal_price: observed.signal_price,
        recent_trades,
        residual_returns_bps,
        aggressive_buy_qty_10s: nonnegative(observed.aggressive_buy_qty_10s),
        aggressive_sell_qty_10s: nonnegative(observed.aggressive_sell_qty_10s),
        aggressive_buy_qty_60s: nonnegative(observed.aggressive_buy_qty_60s),
        aggressive_sell_qty_60s: nonnegative(observed.aggressive_sell_qty_60s),
        flow_windows,
        price_change_60s_bps: observed
            .price_change_60s_bps
            .filter(|value| value.is_finite()),
        realized_volatility_60s_bps,
        realized_volatility_180s_bps,
        realized_volatility_600s_bps,
        visible_bid_depth_qty: observed.visible_bid_depth_qty,
        visible_ask_depth_qty: observed.visible_ask_depth_qty,
        bid_change_pct_30s: observed
            .bid_change_pct_30s
            .filter(|value| value.is_finite()),
        ask_change_pct_30s: observed
            .ask_change_pct_30s
            .filter(|value| value.is_finite()),
        oi_change_pct: (!observed.oi_is_stale)
            .then_some(observed.oi_change_pct)
            .flatten()
            .filter(|value| value.is_finite()),
        blockers,
    })
}

fn valid_nonnegative(value: Option<f64>) -> Option<f64> {
    value.filter(|value| value.is_finite() && *value >= 0.0)
}

pub(crate) fn five_second_returns_bps(trades: &[MonteCarloTradeV1]) -> Vec<f64> {
    let mut closes = Vec::<(i64, f64)>::new();
    for trade in trades {
        let bucket = trade.ts_ms.div_euclid(RETURN_BUCKET_MS);
        match closes.last_mut() {
            Some((last_bucket, close)) if *last_bucket == bucket => *close = trade.price,
            _ => closes.push((bucket, trade.price)),
        }
    }
    closes
        .windows(2)
        .filter_map(|pair| {
            if pair[1].0 != pair[0].0 + 1 {
                return None;
            }
            let value = (pair[1].1 / pair[0].1).ln() * 10_000.0;
            value.is_finite().then_some(value)
        })
        .collect()
}

fn valid_price(value: f64) -> bool {
    valid_positive(value)
}

fn valid_positive(value: f64) -> bool {
    value.is_finite() && value > 0.0
}

fn nonnegative(value: f64) -> f64 {
    if value.is_finite() && value >= 0.0 {
        value
    } else {
        0.0
    }
}

#[cfg(test)]
mod tests {
    use super::{MonteCarloInputObservationV1, MonteCarloTradeV1, build_monte_carlo_input};

    fn trade(
        id: u64,
        ts_ms: i64,
        price: f64,
        quantity: f64,
        aggressive_buy: bool,
    ) -> MonteCarloTradeV1 {
        MonteCarloTradeV1 {
            aggregate_trade_id: id,
            ts_ms,
            price,
            quantity,
            aggressive_buy,
        }
    }

    fn observation() -> MonteCarloInputObservationV1 {
        MonteCarloInputObservationV1 {
            contract_id: "btc-10m:0:600000".to_owned(),
            observed_at_ms: 60_000,
            target_ts_ms: 600_000,
            window_open_price: 100.0,
            signal_price: 101.0,
            recent_trades: vec![
                trade(3, 59_000, 101.0, 2.0, true),
                trade(1, 57_000, 100.0, 1.0, false),
                trade(2, 58_000, 100.5, 1.5, true),
                trade(2, 58_000, 100.5, 1.5, true),
                trade(4, 61_000, 102.0, 5.0, true),
            ],
            aggressive_buy_qty_10s: 3.5,
            aggressive_sell_qty_10s: 1.0,
            aggressive_buy_qty_60s: 12.0,
            aggressive_sell_qty_60s: 8.0,
            flow_windows: Vec::new(),
            price_change_60s_bps: Some(4.0),
            realized_volatility_60s_bps: None,
            realized_volatility_180s_bps: None,
            realized_volatility_600s_bps: None,
            visible_bid_depth_qty: 20.0,
            visible_ask_depth_qty: 10.0,
            bid_change_pct_30s: Some(2.0),
            ask_change_pct_30s: Some(-5.0),
            oi_change_pct: Some(0.02),
            oi_is_stale: false,
        }
    }

    #[test]
    fn input_sorts_deduplicates_and_rejects_future_trades() {
        let input = build_monte_carlo_input(observation(), 3).unwrap();

        assert_eq!(input.recent_trades.len(), 3);
        assert_eq!(input.recent_trades[0].aggregate_trade_id, 1);
        assert_eq!(input.recent_trades[2].aggregate_trade_id, 3);
        assert!(
            input
                .blockers
                .contains(&"insufficient_five_second_return_history".to_owned())
        );
    }

    #[test]
    fn residual_returns_match_five_second_simulation_steps() {
        let mut observed = observation();
        observed.observed_at_ms = 15_000;
        observed.target_ts_ms = 615_000;
        observed.recent_trades = vec![
            trade(1, 1_000, 100.0, 1.0, true),
            trade(2, 2_000, 101.0, 1.0, false),
            trade(3, 5_100, 103.0, 1.0, true),
            trade(4, 9_000, 102.0, 1.0, false),
            trade(5, 10_100, 103.0, 1.0, true),
            trade(6, 14_000, 104.0, 1.0, false),
        ];

        let input = build_monte_carlo_input(observed, 3).unwrap();

        assert_eq!(input.residual_returns_bps.len(), 2);
        assert!((input.residual_returns_bps[0] - (102.0_f64 / 101.0).ln() * 10_000.0).abs() < 1e-9);
        assert!((input.residual_returns_bps[1] - (104.0_f64 / 102.0).ln() * 10_000.0).abs() < 1e-9);
    }

    #[test]
    fn stale_oi_is_missing_and_not_directional() {
        let mut observed = observation();
        observed.oi_is_stale = true;
        let input = build_monte_carlo_input(observed, 3).unwrap();

        assert_eq!(input.oi_change_pct, None);
    }

    #[test]
    fn invalid_strike_and_depth_are_explicit_blockers() {
        let mut observed = observation();
        observed.window_open_price = 0.0;
        observed.visible_bid_depth_qty = 0.0;
        let input = build_monte_carlo_input(observed, 3).unwrap();

        assert!(
            input
                .blockers
                .contains(&"invalid_window_open_price".to_owned())
        );
        assert!(input.blockers.contains(&"invalid_bid_depth".to_owned()));
    }

    #[test]
    fn one_sided_buy_history_reports_missing_aggressive_sell_marks() {
        let mut observed = observation();
        observed.recent_trades = vec![
            trade(1, 57_000, 100.0, 1.0, true),
            trade(2, 58_000, 100.5, 1.5, true),
            trade(3, 59_000, 101.0, 2.0, true),
        ];

        let input = build_monte_carlo_input(observed, 3).unwrap();

        assert!(
            input
                .blockers
                .contains(&"missing_aggressive_sell_marks".to_owned())
        );
    }

    #[test]
    fn one_sided_sell_history_reports_missing_aggressive_buy_marks() {
        let mut observed = observation();
        observed.recent_trades = vec![
            trade(1, 57_000, 100.0, 1.0, false),
            trade(2, 58_000, 100.5, 1.5, false),
            trade(3, 59_000, 101.0, 2.0, false),
        ];

        let input = build_monte_carlo_input(observed, 3).unwrap();

        assert!(
            input
                .blockers
                .contains(&"missing_aggressive_buy_marks".to_owned())
        );
    }
}
