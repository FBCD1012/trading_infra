use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};

pub const MONTE_CARLO_VERSION: &str = "crowd_entry_order_flow_mc.v1";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum MonteCarloReadiness {
    Ready,
    NotReady,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MonteCarloParameterSnapshotV1 {
    pub buy_rate_per_sec: f64,
    pub sell_rate_per_sec: f64,
    pub buy_burst: f64,
    pub sell_burst: f64,
    pub usable_bid_depth_qty: f64,
    pub usable_ask_depth_qty: f64,
    pub impact_elasticity_bps: f64,
    pub absorption: f64,
    pub resilience: f64,
    pub oi_persistence: f64,
    pub residual_volatility_bps: f64,
}

impl Default for MonteCarloParameterSnapshotV1 {
    fn default() -> Self {
        Self {
            buy_rate_per_sec: 0.0,
            sell_rate_per_sec: 0.0,
            buy_burst: 1.0,
            sell_burst: 1.0,
            usable_bid_depth_qty: 0.0,
            usable_ask_depth_qty: 0.0,
            impact_elasticity_bps: 0.0,
            absorption: 0.0,
            resilience: 0.0,
            oi_persistence: 1.0,
            residual_volatility_bps: 0.0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MonteCarloEstimateV1 {
    pub version: String,
    pub seed: u64,
    pub path_count: usize,
    pub valid_path_count: usize,
    pub readiness: MonteCarloReadiness,
    pub blockers: Vec<String>,
    pub window_open_price: f64,
    pub signal_price: f64,
    pub p_crowd_long: Option<f64>,
    pub p_crowd_short: Option<f64>,
    pub p_inactive: Option<f64>,
    pub p_up: Option<f64>,
    pub p_down: Option<f64>,
    pub p_up_ci_low: Option<f64>,
    pub p_up_ci_high: Option<f64>,
    pub p_follow_given_long: Option<f64>,
    pub p_fade_given_long: Option<f64>,
    pub p_follow_given_short: Option<f64>,
    pub p_fade_given_short: Option<f64>,
    pub parameter_snapshot: MonteCarloParameterSnapshotV1,
}

impl MonteCarloEstimateV1 {
    #[allow(clippy::too_many_arguments)]
    pub fn ready(
        seed: u64,
        path_count: usize,
        window_open_price: f64,
        signal_price: f64,
        p_crowd_long: f64,
        p_crowd_short: f64,
        p_inactive: f64,
        p_up: f64,
        p_down: f64,
        p_up_ci_low: f64,
        p_up_ci_high: f64,
        parameter_snapshot: MonteCarloParameterSnapshotV1,
    ) -> Result<Self> {
        ensure!(path_count > 0, "Monte Carlo path count must be positive");
        ensure!(valid_price(window_open_price), "invalid window open price");
        ensure!(valid_price(signal_price), "invalid signal price");
        for value in [
            p_crowd_long,
            p_crowd_short,
            p_inactive,
            p_up,
            p_down,
            p_up_ci_low,
            p_up_ci_high,
        ] {
            ensure!(valid_probability(value), "invalid Monte Carlo probability");
        }
        ensure!(
            approx_one(p_crowd_long + p_crowd_short + p_inactive),
            "crowd probabilities must sum to one"
        );
        ensure!(approx_one(p_up + p_down), "UP/DOWN probabilities must sum to one");
        ensure!(p_up_ci_low <= p_up_ci_high, "invalid probability interval");
        Ok(Self {
            version: MONTE_CARLO_VERSION.to_owned(),
            seed,
            path_count,
            valid_path_count: path_count,
            readiness: MonteCarloReadiness::Ready,
            blockers: Vec::new(),
            window_open_price,
            signal_price,
            p_crowd_long: Some(p_crowd_long),
            p_crowd_short: Some(p_crowd_short),
            p_inactive: Some(p_inactive),
            p_up: Some(p_up),
            p_down: Some(p_down),
            p_up_ci_low: Some(p_up_ci_low),
            p_up_ci_high: Some(p_up_ci_high),
            p_follow_given_long: None,
            p_fade_given_long: None,
            p_follow_given_short: None,
            p_fade_given_short: None,
            parameter_snapshot,
        })
    }

    pub fn not_ready(
        seed: u64,
        path_count: usize,
        window_open_price: f64,
        signal_price: f64,
        blockers: Vec<String>,
        parameter_snapshot: MonteCarloParameterSnapshotV1,
    ) -> Result<Self> {
        ensure!(path_count > 0, "Monte Carlo path count must be positive");
        ensure!(valid_price(window_open_price), "invalid window open price");
        ensure!(valid_price(signal_price), "invalid signal price");
        ensure!(!blockers.is_empty(), "NOT_READY requires blockers");
        Ok(Self {
            version: MONTE_CARLO_VERSION.to_owned(),
            seed,
            path_count,
            valid_path_count: 0,
            readiness: MonteCarloReadiness::NotReady,
            blockers,
            window_open_price,
            signal_price,
            p_crowd_long: None,
            p_crowd_short: None,
            p_inactive: None,
            p_up: None,
            p_down: None,
            p_up_ci_low: None,
            p_up_ci_high: None,
            p_follow_given_long: None,
            p_fade_given_long: None,
            p_follow_given_short: None,
            p_fade_given_short: None,
            parameter_snapshot,
        })
    }
}

fn valid_probability(value: f64) -> bool {
    value.is_finite() && (0.0..=1.0).contains(&value)
}

fn valid_price(value: f64) -> bool {
    value.is_finite() && value > 0.0
}

fn approx_one(value: f64) -> bool {
    (value - 1.0).abs() <= 1e-9
}

#[cfg(test)]
mod tests {
    use super::{
        MonteCarloEstimateV1, MonteCarloParameterSnapshotV1, MonteCarloReadiness,
    };

    fn snapshot() -> MonteCarloParameterSnapshotV1 {
        MonteCarloParameterSnapshotV1 {
            buy_rate_per_sec: 1.0,
            sell_rate_per_sec: 1.0,
            buy_burst: 1.0,
            sell_burst: 1.0,
            usable_bid_depth_qty: 10.0,
            usable_ask_depth_qty: 10.0,
            impact_elasticity_bps: 1.0,
            absorption: 0.0,
            resilience: 0.5,
            oi_persistence: 1.0,
            residual_volatility_bps: 1.0,
        }
    }

    #[test]
    fn ready_estimate_enforces_complementary_probabilities() {
        let estimate = MonteCarloEstimateV1::ready(
            7,
            100,
            100.0,
            101.0,
            0.60,
            0.30,
            0.10,
            0.57,
            0.43,
            0.52,
            0.62,
            snapshot(),
        )
        .unwrap();

        assert_eq!(estimate.readiness, MonteCarloReadiness::Ready);
        assert_eq!(estimate.p_up, Some(0.57));
        assert_eq!(estimate.p_down, Some(0.43));
    }

    #[test]
    fn not_ready_estimate_never_invents_fifty_fifty() {
        let estimate = MonteCarloEstimateV1::not_ready(
            9,
            20_000,
            100.0,
            101.0,
            vec!["insufficient_recent_trades".to_owned()],
            snapshot(),
        )
        .unwrap();

        assert_eq!(estimate.readiness, MonteCarloReadiness::NotReady);
        assert_eq!(estimate.p_up, None);
        assert_eq!(estimate.p_down, None);
        assert!(!estimate.blockers.is_empty());
    }
}
