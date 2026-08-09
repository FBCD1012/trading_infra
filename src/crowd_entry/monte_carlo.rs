use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};

use crate::crowd_entry::monte_carlo_input::MonteCarloInputV1;
use crate::crowd_entry::path_monte_carlo::{
    CrowdPathContextV1, CrowdPathCounts, CrowdPathEstimateV1, CrowdPathTracker,
};

pub const MONTE_CARLO_VERSION: &str = "crowd_entry_order_flow_mc.v5";

const RECENT_PRICE_DRIFT_DECAY_SECS: f64 = 60.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum MonteCarloReadiness {
    Ready,
    NotReady,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MonteCarloSimulationConfig {
    pub path_count: usize,
    pub batch_count: usize,
    pub step_secs: u64,
    pub advice_threshold: f64,
}

impl MonteCarloSimulationConfig {
    fn validate(self) -> Result<Self> {
        ensure!(
            self.path_count >= 100,
            "Monte Carlo needs at least 100 paths"
        );
        ensure!(
            self.batch_count >= 2,
            "Monte Carlo needs at least two batches"
        );
        ensure!(
            self.path_count >= self.batch_count,
            "Monte Carlo batches exceed paths"
        );
        ensure!(self.step_secs > 0, "Monte Carlo step must be positive");
        ensure!(
            self.advice_threshold.is_finite() && (0.5..1.0).contains(&self.advice_threshold),
            "invalid Monte Carlo advice threshold"
        );
        Ok(self)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MonteCarloParameterSnapshotV1 {
    pub buy_rate_per_sec: f64,
    pub sell_rate_per_sec: f64,
    #[serde(default)]
    pub long_buy_rate_per_sec: f64,
    #[serde(default)]
    pub long_sell_rate_per_sec: f64,
    #[serde(default = "default_flow_half_life_secs")]
    pub flow_half_life_secs: f64,
    pub buy_burst: f64,
    pub sell_burst: f64,
    pub usable_bid_depth_qty: f64,
    pub usable_ask_depth_qty: f64,
    pub impact_elasticity_bps: f64,
    pub absorption: f64,
    pub resilience: f64,
    pub oi_persistence: f64,
    pub residual_volatility_bps: f64,
    #[serde(default)]
    pub remaining_volatility_bps: f64,
    #[serde(default)]
    pub oi_change_pct: Option<f64>,
    #[serde(default)]
    pub price_change_60s_bps: Option<f64>,
    #[serde(default)]
    pub bid_change_pct_30s: Option<f64>,
    #[serde(default)]
    pub ask_change_pct_30s: Option<f64>,
    #[serde(default)]
    pub short_flow_net_qty: f64,
    #[serde(default)]
    pub long_flow_net_qty: f64,
    #[serde(default)]
    pub recent_price_drift_bps_per_sec: f64,
}

impl Default for MonteCarloParameterSnapshotV1 {
    fn default() -> Self {
        Self {
            buy_rate_per_sec: 0.0,
            sell_rate_per_sec: 0.0,
            long_buy_rate_per_sec: 0.0,
            long_sell_rate_per_sec: 0.0,
            flow_half_life_secs: default_flow_half_life_secs(),
            buy_burst: 1.0,
            sell_burst: 1.0,
            usable_bid_depth_qty: 0.0,
            usable_ask_depth_qty: 0.0,
            impact_elasticity_bps: 0.0,
            absorption: 0.0,
            resilience: 0.0,
            oi_persistence: 1.0,
            residual_volatility_bps: 0.0,
            remaining_volatility_bps: 0.0,
            oi_change_pct: None,
            price_change_60s_bps: None,
            bid_change_pct_30s: None,
            ask_change_pct_30s: None,
            short_flow_net_qty: 0.0,
            long_flow_net_qty: 0.0,
            recent_price_drift_bps_per_sec: 0.0,
        }
    }
}

const fn default_flow_half_life_secs() -> f64 {
    60.0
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
    #[serde(default)]
    pub p_up_batch_agreement: Option<f64>,
    #[serde(default)]
    pub p_down_batch_agreement: Option<f64>,
    #[serde(default)]
    pub p_up_conservative: Option<f64>,
    #[serde(default)]
    pub p_down_conservative: Option<f64>,
    pub p_follow_given_long: Option<f64>,
    pub p_fade_given_long: Option<f64>,
    pub p_follow_given_short: Option<f64>,
    pub p_fade_given_short: Option<f64>,
    pub parameter_snapshot: MonteCarloParameterSnapshotV1,
    #[serde(default)]
    pub crowd_path: Option<CrowdPathEstimateV1>,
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
        ensure!(
            approx_one(p_up + p_down),
            "UP/DOWN probabilities must sum to one"
        );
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
            p_up_batch_agreement: None,
            p_down_batch_agreement: None,
            p_up_conservative: Some(p_up_ci_low),
            p_down_conservative: Some(1.0 - p_up_ci_high),
            p_follow_given_long: None,
            p_fade_given_long: None,
            p_follow_given_short: None,
            p_fade_given_short: None,
            parameter_snapshot,
            crowd_path: None,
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
            p_up_batch_agreement: None,
            p_down_batch_agreement: None,
            p_up_conservative: None,
            p_down_conservative: None,
            p_follow_given_long: None,
            p_fade_given_long: None,
            p_follow_given_short: None,
            p_fade_given_short: None,
            parameter_snapshot,
            crowd_path: None,
        })
    }
}

pub fn simulate_order_flow(
    input: &MonteCarloInputV1,
    config: MonteCarloSimulationConfig,
) -> Result<MonteCarloEstimateV1> {
    simulate_order_flow_internal(input, config, None, None)
}

pub fn simulate_order_flow_with_seed(
    input: &MonteCarloInputV1,
    config: MonteCarloSimulationConfig,
    seed: u64,
) -> Result<MonteCarloEstimateV1> {
    simulate_order_flow_internal(input, config, None, Some(seed))
}

pub fn simulate_order_flow_with_path(
    input: &MonteCarloInputV1,
    config: MonteCarloSimulationConfig,
    path_context: &CrowdPathContextV1,
) -> Result<MonteCarloEstimateV1> {
    simulate_order_flow_internal(input, config, Some(*path_context), None)
}

pub fn simulate_order_flow_with_path_seed(
    input: &MonteCarloInputV1,
    config: MonteCarloSimulationConfig,
    path_context: &CrowdPathContextV1,
    seed: u64,
) -> Result<MonteCarloEstimateV1> {
    simulate_order_flow_internal(input, config, Some(*path_context), Some(seed))
}

fn simulate_order_flow_internal(
    input: &MonteCarloInputV1,
    config: MonteCarloSimulationConfig,
    path_context: Option<CrowdPathContextV1>,
    seed_override: Option<u64>,
) -> Result<MonteCarloEstimateV1> {
    let config = config.validate()?;
    ensure!(
        input.window_open_price == input.signal_price,
        "signal-relative Crowd Entry baseline changed"
    );
    let seed = seed_override.unwrap_or_else(|| stable_seed(&input.contract_id));
    let parameters = estimate_parameters(input);
    let mut blockers = input.blockers.clone();
    if input.realized_volatility_60s_bps.is_none()
        && input.realized_volatility_180s_bps.is_none()
        && input.realized_volatility_600s_bps.is_none()
        && !blockers
            .iter()
            .any(|blocker| blocker == "missing_realized_volatility")
    {
        blockers.push("missing_realized_volatility".to_owned());
    }
    if !blockers.is_empty() {
        return MonteCarloEstimateV1::not_ready(
            seed,
            config.path_count,
            input.window_open_price,
            input.signal_price,
            blockers,
            parameters,
        );
    }

    ensure!(
        input.target_ts_ms > input.observed_at_ms,
        "Monte Carlo target must be in the future"
    );
    let remaining_secs = (input.target_ts_ms - input.observed_at_ms) as f64 / 1_000.0;
    let step_secs = config.step_secs as f64;
    let steps = (remaining_secs / step_secs).ceil().max(1.0) as usize;
    let buy_marks = empirical_marks(input, true);
    let sell_marks = empirical_marks(input, false);
    let residuals = centered_residuals(&input.residual_returns_bps);
    ensure!(!buy_marks.is_empty(), "missing aggressive buy marks");
    ensure!(!sell_marks.is_empty(), "missing aggressive sell marks");
    ensure!(!residuals.is_empty(), "missing return residuals");

    let mut rng = DeterministicRng::new(seed);
    let mut counts = SimulationCounts::default();
    let mut path_counts = path_context.map(|_| CrowdPathCounts::default());
    let mut batch_up = vec![0usize; config.batch_count];
    let mut batch_total = vec![0usize; config.batch_count];
    for path_index in 0..config.path_count {
        let mut log_price = input.signal_price.ln();
        let mut impact_state_bps = 0.0;
        let mut cumulative_buy = 0.0;
        let mut cumulative_sell = 0.0;
        let mut path_tracker =
            path_context.map(|context| CrowdPathTracker::new(context, input.signal_price));
        let mut previous_path_price = input.signal_price;
        let impact_uncertainty = 0.85 + 0.30 * rng.uniform();
        let resilience_uncertainty = 0.90 + 0.20 * rng.uniform();
        let volatility_uncertainty = 0.90 + 0.20 * rng.uniform();
        for step in 0..steps {
            let elapsed_ratio = step as f64 / steps as f64;
            let elapsed_secs = step as f64 * step_secs;
            let burst_decay = (-3.0 * elapsed_ratio).exp();
            let buy_burst = 1.0 + (parameters.buy_burst - 1.0) * burst_decay;
            let sell_burst = 1.0 + (parameters.sell_burst - 1.0) * burst_decay;
            let flow_decay = (-elapsed_secs / parameters.flow_half_life_secs.max(1.0)).exp();
            let buy_rate = parameters.long_buy_rate_per_sec
                + (parameters.buy_rate_per_sec - parameters.long_buy_rate_per_sec) * flow_decay;
            let sell_rate = parameters.long_sell_rate_per_sec
                + (parameters.sell_rate_per_sec - parameters.long_sell_rate_per_sec) * flow_decay;
            let buy_qty = sampled_step_quantity(
                &mut rng,
                buy_rate.max(0.0) * step_secs * buy_burst,
                &buy_marks,
            );
            let sell_qty = sampled_step_quantity(
                &mut rng,
                sell_rate.max(0.0) * step_secs * sell_burst,
                &sell_marks,
            );
            cumulative_buy += buy_qty;
            cumulative_sell += sell_qty;

            let signed_pressure = buy_qty / parameters.usable_ask_depth_qty
                - sell_qty / parameters.usable_bid_depth_qty;
            let persistence = parameters.oi_persistence
                * (1.0 - parameters.absorption * 0.85)
                * (0.75 + 0.25 * parameters.resilience * resilience_uncertainty);
            let impact_bps = parameters.impact_elasticity_bps
                * impact_uncertainty
                * persistence
                * signed_pressure;
            let permanent_share = ((0.05 + 0.15 * (1.0 - parameters.resilience))
                * (1.0 - parameters.absorption))
                .clamp(0.0, 0.25);
            let permanent_impact_bps = impact_bps * permanent_share;
            let transient_impact_bps = impact_bps - permanent_impact_bps;
            let residual_bps = scaled_residual_bps(
                &mut rng,
                &residuals,
                parameters.remaining_volatility_bps,
                steps,
                volatility_uncertainty,
            );
            let recent_price_drift_bps = parameters.recent_price_drift_bps_per_sec
                * step_secs
                * (-elapsed_secs / RECENT_PRICE_DRIFT_DECAY_SECS).exp();
            let retention =
                (0.55 + 0.35 * parameters.resilience * resilience_uncertainty).clamp(0.35, 0.95);
            impact_state_bps = impact_state_bps * retention + transient_impact_bps;
            log_price += (residual_bps + permanent_impact_bps + recent_price_drift_bps) / 10_000.0;
            let current_path_price = (log_price + impact_state_bps / 10_000.0).exp();
            if let Some(tracker) = &mut path_tracker {
                tracker.observe_step(previous_path_price, current_path_price, buy_qty, sell_qty);
            }
            previous_path_price = current_path_price;
        }
        let terminal_price = (log_price + impact_state_bps / 10_000.0).exp();
        let gross_flow = cumulative_buy + cumulative_sell;
        let signed_flow = cumulative_buy - cumulative_sell;
        let active = gross_flow > 0.0 && signed_flow.abs() / gross_flow >= 0.05;
        let crowd_long = active && signed_flow > 0.0;
        let crowd_short = active && signed_flow < 0.0;
        let up = terminal_is_up(terminal_price, input.signal_price);
        counts.total += 1;
        counts.up += usize::from(up);
        if crowd_long {
            counts.long += 1;
            counts.long_follow += usize::from(terminal_price > input.signal_price);
        } else if crowd_short {
            counts.short += 1;
            counts.short_follow += usize::from(terminal_price < input.signal_price);
        } else {
            counts.inactive += 1;
        }
        if let (Some(tracker), Some(path_counts)) = (path_tracker, path_counts.as_mut()) {
            let opposing_depth_refill_pct = match path_context
                .expect("path tracker requires context")
                .primary_direction
            {
                crate::crowd_entry::forecast::ForecastDirection::Long => {
                    input.ask_change_pct_30s.unwrap_or(0.0)
                }
                crate::crowd_entry::forecast::ForecastDirection::Short => {
                    input.bid_change_pct_30s.unwrap_or(0.0)
                }
            };
            let (outcome, trace) = tracker.finish(
                terminal_price,
                input.signal_price,
                parameters.absorption,
                opposing_depth_refill_pct,
            );
            path_counts.record_joint(
                outcome,
                trace.entry_zone_touched,
                trace.primary_flow_activated,
            );
        }
        let batch = path_index * config.batch_count / config.path_count;
        batch_total[batch] += 1;
        batch_up[batch] += usize::from(up);
    }

    let total = counts.total as f64;
    let p_up = counts.up as f64 / total;
    let p_down = 1.0 - p_up;
    let mut batch_rates = batch_up
        .iter()
        .zip(&batch_total)
        .filter_map(|(up, total)| (*total > 0).then_some(*up as f64 / *total as f64))
        .collect::<Vec<_>>();
    batch_rates.sort_by(f64::total_cmp);
    let ci_low = percentile(&batch_rates, 0.025);
    let ci_high = percentile(&batch_rates, 0.975);
    let non_empty_batch_count = batch_rates.len() as f64;
    let p_up_batch_agreement =
        batch_rates.iter().filter(|rate| **rate > 0.5).count() as f64 / non_empty_batch_count;
    let p_down_batch_agreement =
        batch_rates.iter().filter(|rate| **rate < 0.5).count() as f64 / non_empty_batch_count;
    let mut estimate = MonteCarloEstimateV1::ready(
        seed,
        config.path_count,
        input.window_open_price,
        input.signal_price,
        counts.long as f64 / total,
        counts.short as f64 / total,
        counts.inactive as f64 / total,
        p_up,
        p_down,
        ci_low,
        ci_high,
        parameters,
    )?;
    estimate.p_up_batch_agreement = Some(p_up_batch_agreement);
    estimate.p_down_batch_agreement = Some(p_down_batch_agreement);
    estimate.p_follow_given_long = ratio(counts.long_follow, counts.long);
    estimate.p_fade_given_long = estimate.p_follow_given_long.map(|value| 1.0 - value);
    estimate.p_follow_given_short = ratio(counts.short_follow, counts.short);
    estimate.p_fade_given_short = estimate.p_follow_given_short.map(|value| 1.0 - value);
    if let (Some(path_counts), Some(path_context)) = (path_counts, path_context) {
        estimate.crowd_path = Some(path_counts.into_estimate(
            path_context.primary_direction,
            path_context.entry_zone,
            path_context.adverse_liquidity_zone,
        )?);
    }
    Ok(estimate)
}

fn terminal_is_up(terminal_price: f64, signal_price: f64) -> bool {
    terminal_price > signal_price
}

#[derive(Debug, Default)]
struct SimulationCounts {
    total: usize,
    up: usize,
    long: usize,
    short: usize,
    inactive: usize,
    long_follow: usize,
    short_follow: usize,
}

fn estimate_parameters(input: &MonteCarloInputV1) -> MonteCarloParameterSnapshotV1 {
    let buy_rate_per_sec = (input.aggressive_buy_qty_60s / 60.0).max(0.0);
    let sell_rate_per_sec = (input.aggressive_sell_qty_60s / 60.0).max(0.0);
    let buy_burst = burst(input.aggressive_buy_qty_10s, input.aggressive_buy_qty_60s);
    let sell_burst = burst(input.aggressive_sell_qty_10s, input.aggressive_sell_qty_60s);
    let gross = input.aggressive_buy_qty_60s + input.aggressive_sell_qty_60s;
    let signed_imbalance = if gross > 0.0 {
        (input.aggressive_buy_qty_60s - input.aggressive_sell_qty_60s) / gross
    } else {
        0.0
    };
    let dominance = signed_imbalance.abs();
    let signed_response = input.price_change_60s_bps.unwrap_or(0.0);
    let aligned_response = signed_response * signed_imbalance.signum();
    let expected_response = (dominance * 10.0).max(0.5);
    let absorption = if aligned_response <= 0.0 {
        1.0
    } else {
        (1.0 - aligned_response / expected_response).clamp(0.0, 1.0)
    };
    let impact_elasticity_bps = if dominance > 0.01 && aligned_response > 0.0 {
        (aligned_response / dominance).clamp(0.5, 12.0)
    } else {
        0.5
    };
    let withdrawal = [input.bid_change_pct_30s, input.ask_change_pct_30s]
        .into_iter()
        .flatten()
        .map(|value| (-value / 10.0).clamp(-1.0, 1.0))
        .sum::<f64>()
        / 2.0;
    let resilience = (0.65 - withdrawal * 0.20).clamp(0.25, 0.95);
    let oi_persistence = input
        .oi_change_pct
        .map_or(1.0, |value| 1.0 + (value / 0.10).clamp(-1.0, 1.0) * 0.15);
    let residual_volatility_bps = standard_deviation(&input.residual_returns_bps);
    let (long_buy_rate_per_sec, long_sell_rate_per_sec) =
        long_run_flow_rates(input).unwrap_or((buy_rate_per_sec, sell_rate_per_sec));
    let flow_half_life_secs = estimate_flow_half_life_secs(
        buy_rate_per_sec - sell_rate_per_sec,
        long_buy_rate_per_sec - long_sell_rate_per_sec,
    );
    let short_flow_net_qty = input.aggressive_buy_qty_60s - input.aggressive_sell_qty_60s;
    let long_flow_net_qty = input
        .flow_windows
        .iter()
        .filter(|window| window.window_secs >= 180)
        .max_by_key(|window| window.window_secs)
        .map_or(short_flow_net_qty, |window| {
            window.buy_qty - window.sell_qty
        });
    let remaining_secs = (input.target_ts_ms - input.observed_at_ms).max(1) as f64 / 1_000.0;
    let remaining_volatility_bps = target_remaining_volatility_bps(input, remaining_secs);
    let recent_price_drift_bps_per_sec = 0.0;
    MonteCarloParameterSnapshotV1 {
        buy_rate_per_sec,
        sell_rate_per_sec,
        long_buy_rate_per_sec,
        long_sell_rate_per_sec,
        flow_half_life_secs,
        buy_burst,
        sell_burst,
        usable_bid_depth_qty: input.visible_bid_depth_qty.max(f64::MIN_POSITIVE),
        usable_ask_depth_qty: input.visible_ask_depth_qty.max(f64::MIN_POSITIVE),
        impact_elasticity_bps,
        absorption,
        resilience,
        oi_persistence,
        residual_volatility_bps,
        remaining_volatility_bps,
        oi_change_pct: input.oi_change_pct,
        price_change_60s_bps: input.price_change_60s_bps,
        bid_change_pct_30s: input.bid_change_pct_30s,
        ask_change_pct_30s: input.ask_change_pct_30s,
        short_flow_net_qty,
        long_flow_net_qty,
        recent_price_drift_bps_per_sec,
    }
}

fn long_run_flow_rates(input: &MonteCarloInputV1) -> Option<(f64, f64)> {
    input
        .flow_windows
        .iter()
        .filter(|window| window.window_secs >= 180)
        .max_by_key(|window| window.window_secs)
        .map(|window| {
            let seconds = window.window_secs as f64;
            (window.buy_qty / seconds, window.sell_qty / seconds)
        })
}

fn estimate_flow_half_life_secs(short_net_rate: f64, long_net_rate: f64) -> f64 {
    if short_net_rate.abs() <= 1e-9 {
        return 60.0;
    }
    if short_net_rate.signum() != long_net_rate.signum() && long_net_rate.abs() > 1e-9 {
        return 15.0;
    }
    let ratio = short_net_rate.abs() / long_net_rate.abs().max(1e-6);
    if ratio <= 1.05 {
        300.0
    } else {
        (60.0 / ratio.ln()).clamp(15.0, 300.0)
    }
}

fn target_remaining_volatility_bps(input: &MonteCarloInputV1, remaining_secs: f64) -> f64 {
    let selected = [
        (input.realized_volatility_600s_bps, 600.0),
        (input.realized_volatility_180s_bps, 180.0),
        (input.realized_volatility_60s_bps, 60.0),
    ]
    .into_iter()
    .find_map(|(value, coverage_secs)| value.map(|value| (value, coverage_secs)));
    selected.map_or(0.0, |(volatility, coverage_secs)| {
        (volatility * (remaining_secs / coverage_secs).sqrt()).max(0.01)
    })
}

fn scaled_residual_bps(
    rng: &mut DeterministicRng,
    residuals: &[f64],
    remaining_volatility_bps: f64,
    steps: usize,
    volatility_uncertainty: f64,
) -> f64 {
    let empirical_scale = standard_deviation(residuals).max(1e-9);
    let standardized = residuals[rng.index(residuals.len())] / empirical_scale;
    let target_step_scale = remaining_volatility_bps / (steps as f64).sqrt();
    standardized * target_step_scale * volatility_uncertainty
}

fn burst(short_qty: f64, long_qty: f64) -> f64 {
    if long_qty <= 0.0 {
        return 1.0;
    }
    (short_qty / (long_qty / 6.0)).clamp(0.25, 4.0)
}

fn empirical_marks(input: &MonteCarloInputV1, aggressive_buy: bool) -> Vec<f64> {
    input
        .recent_trades
        .iter()
        .filter(|trade| trade.aggressive_buy == aggressive_buy)
        .map(|trade| trade.quantity)
        .filter(|quantity| quantity.is_finite() && *quantity > 0.0)
        .collect()
}

fn centered_residuals(values: &[f64]) -> Vec<f64> {
    if values.is_empty() {
        return Vec::new();
    }
    let mean = values.iter().sum::<f64>() / values.len() as f64;
    values
        .iter()
        .map(|value| value - mean)
        .filter(|value| value.is_finite())
        .collect()
}

fn sampled_step_quantity(rng: &mut DeterministicRng, expected: f64, marks: &[f64]) -> f64 {
    let empirical_mean = marks.iter().sum::<f64>() / marks.len() as f64;
    let mark = marks[rng.index(marks.len())];
    let mark_ratio = (mark / empirical_mean).clamp(0.25, 4.0);
    let cluster = if rng.uniform() < 0.12 {
        1.5 + rng.uniform()
    } else {
        0.65 + 0.70 * rng.uniform()
    };
    expected.max(0.0) * mark_ratio * cluster
}

fn stable_seed(contract_id: &str) -> u64 {
    let mut hash = 0xcbf29ce484222325_u64;
    for byte in contract_id.bytes().chain(MONTE_CARLO_VERSION.bytes()) {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}

struct DeterministicRng {
    state: u64,
}

impl DeterministicRng {
    fn new(seed: u64) -> Self {
        Self { state: seed }
    }

    fn next_u64(&mut self) -> u64 {
        self.state = self.state.wrapping_add(0x9e3779b97f4a7c15);
        let mut value = self.state;
        value = (value ^ (value >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
        value = (value ^ (value >> 27)).wrapping_mul(0x94d049bb133111eb);
        value ^ (value >> 31)
    }

    fn uniform(&mut self) -> f64 {
        (self.next_u64() >> 11) as f64 / ((1_u64 << 53) as f64)
    }

    fn index(&mut self, len: usize) -> usize {
        debug_assert!(len > 0);
        (self.next_u64() as usize) % len
    }
}

fn standard_deviation(values: &[f64]) -> f64 {
    if values.len() < 2 {
        return 0.0;
    }
    let mean = values.iter().sum::<f64>() / values.len() as f64;
    let variance = values
        .iter()
        .map(|value| (value - mean).powi(2))
        .sum::<f64>()
        / (values.len() - 1) as f64;
    variance.sqrt()
}

fn percentile(sorted: &[f64], quantile: f64) -> f64 {
    if sorted.is_empty() {
        return f64::NAN;
    }
    let index = ((sorted.len() - 1) as f64 * quantile)
        .round()
        .clamp(0.0, (sorted.len() - 1) as f64) as usize;
    sorted[index]
}

fn ratio(numerator: usize, denominator: usize) -> Option<f64> {
    (denominator > 0).then_some(numerator as f64 / denominator as f64)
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
        MonteCarloSimulationConfig, simulate_order_flow, simulate_order_flow_with_path,
        simulate_order_flow_with_path_seed, simulate_order_flow_with_seed, terminal_is_up,
    };
    use crate::crowd_entry::{
        forecast::{ForecastDirection, ZoneBand},
        monte_carlo_input::{
            MonteCarloFlowWindowV1, MonteCarloInputObservationV1, MonteCarloTradeV1,
            build_monte_carlo_input,
        },
        path_monte_carlo::CrowdPathContextV1,
    };

    fn snapshot() -> MonteCarloParameterSnapshotV1 {
        MonteCarloParameterSnapshotV1 {
            buy_rate_per_sec: 1.0,
            sell_rate_per_sec: 1.0,
            long_buy_rate_per_sec: 1.0,
            long_sell_rate_per_sec: 1.0,
            flow_half_life_secs: 60.0,
            buy_burst: 1.0,
            sell_burst: 1.0,
            usable_bid_depth_qty: 10.0,
            usable_ask_depth_qty: 10.0,
            impact_elasticity_bps: 1.0,
            absorption: 0.0,
            resilience: 0.5,
            oi_persistence: 1.0,
            residual_volatility_bps: 1.0,
            remaining_volatility_bps: 10.0,
            oi_change_pct: None,
            price_change_60s_bps: None,
            bid_change_pct_30s: None,
            ask_change_pct_30s: None,
            short_flow_net_qty: 0.0,
            long_flow_net_qty: 0.0,
            recent_price_drift_bps_per_sec: 0.0,
        }
    }

    fn simulation_config() -> MonteCarloSimulationConfig {
        MonteCarloSimulationConfig {
            path_count: 2_000,
            batch_count: 10,
            step_secs: 5,
            advice_threshold: 0.57,
        }
    }

    fn input(
        buy_qty_10s: f64,
        sell_qty_10s: f64,
        buy_qty_60s: f64,
        sell_qty_60s: f64,
        bid_depth: f64,
        ask_depth: f64,
        price_change_bps: f64,
        oi_change_pct: Option<f64>,
    ) -> crate::crowd_entry::monte_carlo_input::MonteCarloInputV1 {
        let trades = (0..40)
            .map(|index| MonteCarloTradeV1 {
                aggregate_trade_id: index,
                ts_ms: 20_000 + index as i64 * 1_000,
                price: 100.0 + ((index % 7) as f64 - 3.0) * 0.02,
                quantity: 1.0 + (index % 3) as f64,
                aggressive_buy: index % 2 == 0,
            })
            .collect();
        build_monte_carlo_input(
            MonteCarloInputObservationV1 {
                contract_id: "btc-10m:0:600000".to_owned(),
                observed_at_ms: 60_000,
                target_ts_ms: 600_000,
                window_open_price: 100.0,
                signal_price: 100.0,
                recent_trades: trades,
                aggressive_buy_qty_10s: buy_qty_10s,
                aggressive_sell_qty_10s: sell_qty_10s,
                aggressive_buy_qty_60s: buy_qty_60s,
                aggressive_sell_qty_60s: sell_qty_60s,
                flow_windows: Vec::new(),
                price_change_60s_bps: Some(price_change_bps),
                realized_volatility_60s_bps: Some(2.0),
                realized_volatility_180s_bps: None,
                realized_volatility_600s_bps: Some(6.0),
                visible_bid_depth_qty: bid_depth,
                visible_ask_depth_qty: ask_depth,
                bid_change_pct_30s: Some(0.0),
                ask_change_pct_30s: Some(0.0),
                oi_change_pct,
                oi_is_stale: oi_change_pct.is_none(),
            },
            20,
        )
        .unwrap()
    }

    fn live_scale_input(
        price_change_bps: f64,
    ) -> crate::crowd_entry::monte_carlo_input::MonteCarloInputV1 {
        let trades = (0..40)
            .map(|index| MonteCarloTradeV1 {
                aggregate_trade_id: index,
                ts_ms: 20_000 + index as i64 * 1_000,
                price: 65_000.0 + ((index % 7) as f64 - 3.0) * 0.5,
                quantity: 0.05 + (index % 3) as f64 * 0.02,
                aggressive_buy: index % 2 == 0,
            })
            .collect();
        build_monte_carlo_input(
            MonteCarloInputObservationV1 {
                contract_id: "btc-10m:0:600000".to_owned(),
                observed_at_ms: 60_000,
                target_ts_ms: 600_000,
                window_open_price: 65_000.0,
                signal_price: 65_000.0,
                recent_trades: trades,
                aggressive_buy_qty_10s: 20.0,
                aggressive_sell_qty_10s: 5.0,
                aggressive_buy_qty_60s: 80.0,
                aggressive_sell_qty_60s: 30.0,
                flow_windows: Vec::new(),
                price_change_60s_bps: Some(price_change_bps),
                realized_volatility_60s_bps: Some(2.0),
                realized_volatility_180s_bps: None,
                realized_volatility_600s_bps: Some(6.0),
                visible_bid_depth_qty: 2_500.0,
                visible_ask_depth_qty: 3_000.0,
                bid_change_pct_30s: Some(0.0),
                ask_change_pct_30s: Some(0.0),
                oi_change_pct: None,
                oi_is_stale: true,
            },
            20,
        )
        .unwrap()
    }

    fn path_context(adverse_center: f64) -> CrowdPathContextV1 {
        CrowdPathContextV1 {
            primary_direction: ForecastDirection::Long,
            entry_zone: ZoneBand::normalized(100.0, 10.0).unwrap(),
            adverse_liquidity_zone: ZoneBand::normalized(adverse_center, 10.0).unwrap(),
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
    fn new_estimates_use_v5_protocol() {
        let estimate = MonteCarloEstimateV1::ready(
            7,
            100,
            100.0,
            100.0,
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

        assert_eq!(estimate.version, "crowd_entry_order_flow_mc.v5");
    }

    #[test]
    fn legacy_estimate_without_recent_price_drift_remains_deserializable() {
        let mut estimate = MonteCarloEstimateV1::ready(
            7,
            100,
            100.0,
            100.0,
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
        estimate.version = "crowd_entry_order_flow_mc.v1".to_owned();

        let mut encoded = serde_json::to_value(&estimate).unwrap();
        encoded["parameter_snapshot"]
            .as_object_mut()
            .unwrap()
            .remove("recent_price_drift_bps_per_sec");
        let restored: MonteCarloEstimateV1 = serde_json::from_value(encoded).unwrap();

        assert_eq!(restored.version, "crowd_entry_order_flow_mc.v1");
        assert_eq!(restored.p_up, Some(0.57));
        assert_eq!(
            restored.parameter_snapshot.recent_price_drift_bps_per_sec,
            0.0
        );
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

    #[test]
    fn missing_realized_volatility_blocks_probability_output() {
        let mut input = input(30.0, 8.0, 90.0, 50.0, 100.0, 40.0, 4.0, Some(0.02));
        input.realized_volatility_60s_bps = None;
        input.realized_volatility_180s_bps = None;
        input.realized_volatility_600s_bps = None;

        let estimate = simulate_order_flow(&input, simulation_config()).unwrap();

        assert_eq!(estimate.readiness, MonteCarloReadiness::NotReady);
        assert_eq!(estimate.p_up, None);
        assert!(
            estimate
                .blockers
                .iter()
                .any(|blocker| blocker == "missing_realized_volatility")
        );
    }

    #[test]
    fn cold_start_model_does_not_carry_one_minute_price_drift() {
        let input = input(30.0, 8.0, 90.0, 50.0, 100.0, 40.0, 8.0, Some(0.02));

        let estimate = simulate_order_flow(&input, simulation_config()).unwrap();

        assert_eq!(estimate.readiness, MonteCarloReadiness::Ready);
        assert_eq!(
            estimate.parameter_snapshot.recent_price_drift_bps_per_sec,
            0.0
        );
    }

    #[test]
    fn simulation_is_deterministic_for_the_same_contract_and_input() {
        let input = input(30.0, 8.0, 90.0, 50.0, 100.0, 40.0, 4.0, Some(0.02));
        let first = simulate_order_flow(&input, simulation_config()).unwrap();
        let second = simulate_order_flow(&input, simulation_config()).unwrap();

        assert_eq!(first, second);
        assert_eq!(first.readiness, MonteCarloReadiness::Ready);
    }

    #[test]
    fn ten_minute_volatility_prevents_tiny_residuals_from_creating_extreme_probability() {
        let mut low_vol = input(40.0, 2.0, 120.0, 20.0, 100.0, 40.0, 8.0, None);
        low_vol.realized_volatility_600s_bps = Some(2.0);
        let mut realistic_vol = low_vol.clone();
        realistic_vol.realized_volatility_600s_bps = Some(35.0);

        let low = simulate_order_flow_with_seed(&low_vol, simulation_config(), 91).unwrap();
        let realistic =
            simulate_order_flow_with_seed(&realistic_vol, simulation_config(), 91).unwrap();

        assert!(
            (realistic.p_up.unwrap() - 0.5).abs() < (low.p_up.unwrap() - 0.5).abs(),
            "low={low:?} realistic={realistic:?}"
        );
        assert!(
            realistic.parameter_snapshot.remaining_volatility_bps >= 30.0,
            "realistic={realistic:?}"
        );
    }

    #[test]
    fn multi_window_flow_decays_a_short_impulse_toward_long_context() {
        let mut impulse_only = input(40.0, 2.0, 120.0, 20.0, 100.0, 40.0, 8.0, None);
        impulse_only.flow_windows = vec![
            MonteCarloFlowWindowV1::new(10, 40.0, 2.0),
            MonteCarloFlowWindowV1::new(60, 120.0, 20.0),
            MonteCarloFlowWindowV1::new(600, 220.0, 210.0),
        ];
        let mut persistent = impulse_only.clone();
        persistent.flow_windows = vec![
            MonteCarloFlowWindowV1::new(10, 40.0, 2.0),
            MonteCarloFlowWindowV1::new(60, 120.0, 20.0),
            MonteCarloFlowWindowV1::new(600, 900.0, 300.0),
        ];

        let decayed =
            simulate_order_flow_with_seed(&impulse_only, simulation_config(), 92).unwrap();
        let sustained =
            simulate_order_flow_with_seed(&persistent, simulation_config(), 92).unwrap();

        assert!(
            decayed.p_up.unwrap() < sustained.p_up.unwrap(),
            "decayed={decayed:?} sustained={sustained:?}"
        );
        assert!(
            decayed.parameter_snapshot.flow_half_life_secs
                < sustained.parameter_snapshot.flow_half_life_secs
        );
    }

    #[test]
    fn frozen_parameters_preserve_pre_settlement_failure_features() {
        let mut observed = input(30.0, 10.0, 90.0, 60.0, 100.0, 80.0, -2.0, Some(-0.04));
        observed.bid_change_pct_30s = Some(-5.0);
        observed.ask_change_pct_30s = Some(8.0);
        observed.flow_windows = vec![
            MonteCarloFlowWindowV1::new(60, 90.0, 60.0),
            MonteCarloFlowWindowV1::new(600, 400.0, 500.0),
        ];

        let estimate = simulate_order_flow_with_seed(&observed, simulation_config(), 93).unwrap();
        let frozen = estimate.parameter_snapshot;

        assert_eq!(frozen.oi_change_pct, Some(-0.04));
        assert_eq!(frozen.price_change_60s_bps, Some(-2.0));
        assert_eq!(frozen.bid_change_pct_30s, Some(-5.0));
        assert_eq!(frozen.ask_change_pct_30s, Some(8.0));
        assert!(frozen.short_flow_net_qty > 0.0);
        assert!(frozen.long_flow_net_qty < 0.0);
    }

    #[test]
    fn explicit_seed_ignores_contract_identity() {
        let left = input(30.0, 8.0, 90.0, 50.0, 100.0, 40.0, 4.0, Some(0.02));
        let mut right = left.clone();
        right.contract_id = "different-candidate".to_owned();

        let left = simulate_order_flow_with_seed(&left, simulation_config(), 42).unwrap();
        let right = simulate_order_flow_with_seed(&right, simulation_config(), 42).unwrap();

        assert_eq!(left.p_up, right.p_up);
        assert_eq!(left.p_crowd_long, right.p_crowd_long);
    }

    #[test]
    fn ready_estimate_reports_batch_direction_agreement() {
        let estimate = simulate_order_flow_with_seed(
            &input(36.0, 4.0, 90.0, 50.0, 100.0, 40.0, 4.0, None),
            simulation_config(),
            7,
        )
        .unwrap();

        assert!((0.0..=1.0).contains(&estimate.p_up_batch_agreement.unwrap()));
        assert!((0.0..=1.0).contains(&estimate.p_down_batch_agreement.unwrap()));
        assert_eq!(estimate.p_up_conservative, estimate.p_up_ci_low);
        assert_eq!(
            estimate.p_down_conservative,
            estimate.p_up_ci_high.map(|value| 1.0 - value)
        );
    }

    #[test]
    fn terminal_above_legacy_open_but_below_trigger_is_down() {
        assert!(!terminal_is_up(99_500.0, 100_000.0));
    }

    #[test]
    fn simulation_rejects_a_non_signal_relative_baseline() {
        let mut mismatched = input(30.0, 8.0, 90.0, 50.0, 100.0, 40.0, 4.0, Some(0.02));
        mismatched.window_open_price = 99.0;
        mismatched.signal_price = 100.0;

        let error = simulate_order_flow(&mismatched, simulation_config())
            .expect_err("signal-relative simulation must reject the legacy window baseline");

        assert!(error.to_string().contains("signal-relative"));
    }

    #[test]
    fn aggressive_buy_burst_increases_long_flow_probability() {
        let bullish = simulate_order_flow(
            &input(36.0, 4.0, 90.0, 50.0, 100.0, 40.0, 4.0, None),
            simulation_config(),
        )
        .unwrap();
        let bearish = simulate_order_flow(
            &input(4.0, 36.0, 50.0, 90.0, 40.0, 100.0, -4.0, None),
            simulation_config(),
        )
        .unwrap();

        assert!(bullish.p_crowd_long.unwrap() > bearish.p_crowd_long.unwrap());
        assert!(bullish.p_up.unwrap() > bearish.p_up.unwrap());
    }

    #[test]
    fn persistent_buy_pressure_materially_raises_terminal_up_probability() {
        let estimate = simulate_order_flow_with_seed(
            &input(40.0, 2.0, 120.0, 20.0, 100.0, 40.0, 8.0, None),
            simulation_config(),
            41,
        )
        .unwrap();

        assert!(estimate.p_up.unwrap() >= 0.60, "estimate={estimate:?}");
    }

    #[test]
    fn persistent_sell_pressure_materially_lowers_terminal_up_probability() {
        let estimate = simulate_order_flow_with_seed(
            &input(2.0, 40.0, 20.0, 120.0, 40.0, 100.0, -8.0, None),
            simulation_config(),
            41,
        )
        .unwrap();

        assert!(estimate.p_up.unwrap() <= 0.40, "estimate={estimate:?}");
    }

    #[test]
    fn one_minute_price_response_does_not_create_directional_carry() {
        let aligned =
            simulate_order_flow_with_seed(&live_scale_input(6.0), simulation_config(), 41).unwrap();
        let no_response =
            simulate_order_flow_with_seed(&live_scale_input(0.0), simulation_config(), 41).unwrap();

        assert!(
            (aligned.p_up.unwrap() - no_response.p_up.unwrap()).abs() <= 0.03,
            "aligned={aligned:?} no_response={no_response:?}"
        );
    }

    #[test]
    fn balanced_flow_remains_near_neutral() {
        let estimate = simulate_order_flow_with_seed(
            &input(10.0, 10.0, 60.0, 60.0, 100.0, 100.0, 0.0, None),
            simulation_config(),
            41,
        )
        .unwrap();

        assert!(
            (estimate.p_up.unwrap() - 0.50).abs() <= 0.05,
            "estimate={estimate:?}"
        );
    }

    #[test]
    fn thinner_ask_depth_increases_bullish_terminal_probability() {
        let thin = simulate_order_flow(
            &input(36.0, 4.0, 90.0, 50.0, 100.0, 20.0, 4.0, None),
            simulation_config(),
        )
        .unwrap();
        let thick = simulate_order_flow(
            &input(36.0, 4.0, 90.0, 50.0, 100.0, 200.0, 4.0, None),
            simulation_config(),
        )
        .unwrap();

        assert!(
            thin.p_up.unwrap() > thick.p_up.unwrap(),
            "thin={:?} thick={:?}",
            thin.p_up,
            thick.p_up
        );
    }

    #[test]
    fn large_flow_without_price_response_is_classified_as_absorption() {
        let absorbed = simulate_order_flow(
            &input(40.0, 2.0, 120.0, 20.0, 100.0, 40.0, 0.1, None),
            simulation_config(),
        )
        .unwrap();
        let responsive = simulate_order_flow(
            &input(40.0, 2.0, 120.0, 20.0, 100.0, 40.0, 8.0, None),
            simulation_config(),
        )
        .unwrap();

        assert!(absorbed.parameter_snapshot.absorption > responsive.parameter_snapshot.absorption);
        assert!(
            absorbed.p_follow_given_long.unwrap() < responsive.p_follow_given_long.unwrap(),
            "absorbed={:?} responsive={:?}",
            absorbed.p_follow_given_long,
            responsive.p_follow_given_long
        );
    }

    #[test]
    fn opposed_price_response_is_absorbed_not_transmitted() {
        let aligned = simulate_order_flow(
            &input(40.0, 2.0, 120.0, 20.0, 100.0, 40.0, 8.0, None),
            simulation_config(),
        )
        .unwrap();
        let opposed = simulate_order_flow(
            &input(40.0, 2.0, 120.0, 20.0, 100.0, 40.0, -8.0, None),
            simulation_config(),
        )
        .unwrap();

        assert!(
            opposed.parameter_snapshot.absorption > aligned.parameter_snapshot.absorption,
            "aligned={:?} opposed={:?}",
            aligned.parameter_snapshot,
            opposed.parameter_snapshot
        );
    }

    #[test]
    fn input_blockers_return_not_ready_without_fake_probability() {
        let mut blocked = input(30.0, 8.0, 90.0, 50.0, 100.0, 40.0, 4.0, None);
        blocked
            .blockers
            .push("insufficient_recent_trades".to_owned());
        let estimate = simulate_order_flow(&blocked, simulation_config()).unwrap();

        assert_eq!(estimate.readiness, MonteCarloReadiness::NotReady);
        assert_eq!(estimate.p_up, None);
    }

    #[test]
    fn one_sided_trade_history_returns_not_ready_without_error() {
        let trades = (0..30)
            .map(|index| MonteCarloTradeV1 {
                aggregate_trade_id: index,
                ts_ms: 30_000 + index as i64 * 1_000,
                price: 100.0 + ((index % 5) as f64 - 2.0) * 0.02,
                quantity: 1.0 + (index % 3) as f64,
                aggressive_buy: true,
            })
            .collect();
        let one_sided = build_monte_carlo_input(
            MonteCarloInputObservationV1 {
                contract_id: "btc-10m:0:600000".to_owned(),
                observed_at_ms: 60_000,
                target_ts_ms: 600_000,
                window_open_price: 100.0,
                signal_price: 100.0,
                recent_trades: trades,
                aggressive_buy_qty_10s: 30.0,
                aggressive_sell_qty_10s: 0.0,
                aggressive_buy_qty_60s: 90.0,
                aggressive_sell_qty_60s: 0.0,
                flow_windows: Vec::new(),
                price_change_60s_bps: Some(4.0),
                realized_volatility_60s_bps: None,
                realized_volatility_180s_bps: None,
                realized_volatility_600s_bps: None,
                visible_bid_depth_qty: 100.0,
                visible_ask_depth_qty: 40.0,
                bid_change_pct_30s: Some(0.0),
                ask_change_pct_30s: Some(0.0),
                oi_change_pct: None,
                oi_is_stale: true,
            },
            20,
        )
        .unwrap();

        let estimate = simulate_order_flow(&one_sided, simulation_config()).unwrap();

        assert_eq!(estimate.readiness, MonteCarloReadiness::NotReady);
        assert_eq!(estimate.p_up, None);
        assert!(
            estimate
                .blockers
                .contains(&"missing_aggressive_sell_marks".to_owned())
        );
    }

    #[test]
    fn path_simulation_is_deterministic_and_conserves_outcomes() {
        let input = input(36.0, 4.0, 90.0, 50.0, 100.0, 40.0, 4.0, Some(0.02));
        let context = path_context(99.5);
        let first = simulate_order_flow_with_path(&input, simulation_config(), &context).unwrap();
        let second = simulate_order_flow_with_path(&input, simulation_config(), &context).unwrap();
        let path = first.crowd_path.as_ref().unwrap();

        assert_eq!(first, second);
        assert!(
            (path.p_follow
                + path.p_absorb_reverse
                + path.p_sweep_reverse
                + path.p_direct_opposite
                + path.p_unresolved
                - 1.0)
                .abs()
                < 1e-12
        );
    }

    #[test]
    fn same_side_buy_pressure_raises_long_follow_probability() {
        let context = path_context(99.5);
        let bullish = simulate_order_flow_with_path(
            &input(40.0, 2.0, 120.0, 20.0, 100.0, 30.0, 6.0, None),
            simulation_config(),
            &context,
        )
        .unwrap();
        let bearish = simulate_order_flow_with_path(
            &input(2.0, 40.0, 20.0, 120.0, 30.0, 100.0, -6.0, None),
            simulation_config(),
            &context,
        )
        .unwrap();

        assert!(
            bullish.crowd_path.as_ref().unwrap().p_follow
                > bearish.crowd_path.as_ref().unwrap().p_follow
        );
    }

    #[test]
    fn weak_response_with_absorption_raises_absorb_reverse_probability() {
        let context = path_context(99.5);
        let absorbed = simulate_order_flow_with_path(
            &input(40.0, 2.0, 120.0, 20.0, 100.0, 40.0, 0.1, None),
            simulation_config(),
            &context,
        )
        .unwrap();
        let responsive = simulate_order_flow_with_path(
            &input(40.0, 2.0, 120.0, 20.0, 100.0, 40.0, 8.0, None),
            simulation_config(),
            &context,
        )
        .unwrap();

        assert!(
            absorbed.crowd_path.as_ref().unwrap().p_absorb_reverse
                > responsive.crowd_path.as_ref().unwrap().p_absorb_reverse
        );
    }

    #[test]
    fn closer_adverse_zone_raises_sweep_reverse_probability() {
        let mut input = input(34.0, 8.0, 90.0, 55.0, 70.0, 50.0, 2.0, None);
        input.realized_volatility_600s_bps = Some(30.0);
        let near = simulate_order_flow_with_path_seed(
            &input,
            simulation_config(),
            &path_context(99.8),
            41,
        )
        .unwrap();
        let far = simulate_order_flow_with_path_seed(
            &input,
            simulation_config(),
            &path_context(95.0),
            41,
        )
        .unwrap();

        assert!(
            near.crowd_path.as_ref().unwrap().p_sweep_reverse
                > far.crowd_path.as_ref().unwrap().p_sweep_reverse,
            "near={:?} far={:?}",
            near.crowd_path,
            far.crowd_path
        );
    }
}
