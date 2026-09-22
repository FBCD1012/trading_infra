use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};

const HORIZONS_MS: [i64; 3] = [5_000, 15_000, 30_000];

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct TradeEvent {
    pub aggregate_id: u64,
    pub time_ms: i64,
    pub price: f64,
    pub quantity: f64,
    /// Binance `is_buyer_maker`: true means the aggressive side sold.
    pub buyer_maker: bool,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct FlowWindow {
    pub horizon_ms: i64,
    pub aggressive_buy_quote: f64,
    pub aggressive_sell_quote: f64,
    pub net_quote: f64,
    pub net_pressure_share: f64,
    pub arrivals: usize,
    pub mean_quote: f64,
    pub max_quote: f64,
    pub displacement_bps: f64,
    pub path_length_bps: f64,
    pub response_efficiency: Option<f64>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct TradeShockFeatures {
    pub cutoff_ms: i64,
    pub windows: [FlowWindow; 3],
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct DepthSnapshot {
    pub time_ms: i64,
    pub bid_notional: [f64; 3],
    pub ask_notional: [f64; 3],
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct RangeDepthContext {
    pub anchor_time_ms: i64,
    pub current_time_ms: i64,
    pub age_ms: i64,
    pub imbalance: [f64; 3],
    pub log_total_capacity: [f64; 3],
    pub log_capacity_change: [f64; 3],
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct StateSample {
    pub time_ms: i64,
    pub pressure: f64,
    pub pressure_acceleration: f64,
    pub aligned_response_change: f64,
    pub short_displacement_bps: f64,
    pub medium_pressure: f64,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct StateThresholds {
    pub pressure_abs: f64,
    pub response_change_abs: f64,
    pub trained_through_ms: i64,
    pub training_rows: usize,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum ShockState {
    Continuation,
    ExhaustionAbsorption,
    CounterSweepConfirmed,
    NoisyLowEfficiency,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct FrozenShockCandidate {
    pub schema_version: String,
    pub candidate_id: String,
    pub symbol: String,
    pub feature_protocol: String,
    pub state_protocol: String,
    pub training_start_ms: i64,
    pub training_end_ms: i64,
    pub inspected_through_ms: i64,
    pub thresholds: StateThresholds,
    pub selected_state: ShockState,
    pub selected_horizon_ms: i64,
    pub dataset_sha256: String,
    pub sources_sha256: String,
    pub model_code_sha256: String,
    pub calibrated: bool,
    pub actionable: bool,
    pub release_ready: bool,
}

impl FrozenShockCandidate {
    pub fn validate(&self) -> Result<()> {
        ensure!(
            self.schema_version == "shock_exhaustion_candidate.v1"
                && self.symbol == "BTCUSDT"
                && self.feature_protocol == "shock_response_features.v1"
                && self.state_protocol == "shock_state_classifier.v1"
                && self.selected_state == ShockState::ExhaustionAbsorption
                && self.selected_horizon_ms == 300_000,
            "wrong frozen shock candidate protocol"
        );
        ensure!(
            !self.candidate_id.is_empty()
                && self.training_start_ms < self.training_end_ms
                && self.training_end_ms == self.thresholds.trained_through_ms
                && self.inspected_through_ms >= self.training_end_ms
                && self.thresholds.training_rows >= 128
                && self.thresholds.pressure_abs.is_finite()
                && self.thresholds.pressure_abs > 0.0
                && self.thresholds.response_change_abs.is_finite()
                && self.thresholds.response_change_abs > 0.0,
            "invalid frozen shock training contract"
        );
        ensure!(
            [
                &self.dataset_sha256,
                &self.sources_sha256,
                &self.model_code_sha256
            ]
            .iter()
            .all(|hash| {
                hash.len() == 64
                    && hash
                        .bytes()
                        .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
            }),
            "invalid frozen shock provenance"
        );
        ensure!(
            !self.calibrated && !self.actionable && !self.release_ready,
            "historical candidate cannot be actionable, calibrated or release-ready"
        );
        Ok(())
    }

    pub fn classify(&self, sample: &StateSample) -> Result<ShockState> {
        self.validate()?;
        ensure!(
            sample.time_ms > self.inspected_through_ms,
            "shock candidate requires input after all inspected research labels"
        );
        Ok(classify_state(sample, &self.thresholds))
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct HorizonOutcome {
    pub horizon_ms: i64,
    pub terminal_return_bps: f64,
    pub reversal: bool,
    pub continuation: bool,
    pub mae_bps: f64,
    pub mfe_bps: f64,
}

impl TradeShockFeatures {
    pub fn pressure_acceleration_5_vs_15(&self) -> f64 {
        self.windows[0].net_pressure_share - self.windows[1].net_pressure_share
    }

    pub fn response_change_5_vs_15(&self) -> Option<f64> {
        Some(self.windows[0].response_efficiency? - self.windows[1].response_efficiency?)
    }
}

fn flow_window(events: &[TradeEvent], cutoff_ms: i64, horizon_ms: i64) -> Result<FlowWindow> {
    let selected = events
        .iter()
        .filter(|event| event.time_ms > cutoff_ms - horizon_ms && event.time_ms <= cutoff_ms)
        .collect::<Vec<_>>();
    ensure!(!selected.is_empty(), "no trades in shock interval");
    let mut buy = 0.0;
    let mut sell = 0.0;
    let mut total = 0.0;
    let mut max_quote: f64 = 0.0;
    let mut path = 0.0;
    for (index, event) in selected.iter().enumerate() {
        let quote = event.price * event.quantity;
        ensure!(quote.is_finite() && quote > 0.0, "invalid trade quote");
        if event.buyer_maker {
            sell += quote;
        } else {
            buy += quote;
        }
        total += quote;
        max_quote = max_quote.max(quote);
        if index > 0 {
            path += (event.price / selected[index - 1].price - 1.0).abs() * 10_000.0;
        }
    }
    let displacement = (selected.last().unwrap().price / selected[0].price - 1.0) * 10_000.0;
    let net = buy - sell;
    let share = net / total;
    Ok(FlowWindow {
        horizon_ms,
        aggressive_buy_quote: buy,
        aggressive_sell_quote: sell,
        net_quote: net,
        net_pressure_share: share,
        arrivals: selected.len(),
        mean_quote: total / selected.len() as f64,
        max_quote,
        displacement_bps: displacement,
        path_length_bps: path,
        response_efficiency: (share.abs() > 1e-12).then_some(displacement / share),
    })
}

pub fn multi_scale_flow_windows(
    events: &[TradeEvent],
    cutoff_ms: i64,
    horizons_ms: &[i64],
) -> Result<Vec<FlowWindow>> {
    ensure!(
        !horizons_ms.is_empty()
            && horizons_ms.iter().all(|horizon| *horizon > 0)
            && horizons_ms.windows(2).all(|pair| pair[0] < pair[1]),
        "multi-scale horizons must be positive and strictly increasing"
    );
    ensure!(
        events.windows(2).all(|pair| {
            pair[0].time_ms < pair[1].time_ms
                || (pair[0].time_ms == pair[1].time_ms
                    && pair[0].aggregate_id < pair[1].aggregate_id)
        }),
        "trades must be strictly ordered by event time and aggregate id"
    );
    horizons_ms
        .iter()
        .map(|horizon| flow_window(events, cutoff_ms, *horizon))
        .collect()
}

pub fn trade_shock_features(events: &[TradeEvent], cutoff_ms: i64) -> Result<TradeShockFeatures> {
    ensure!(
        events.windows(2).all(|pair| {
            pair[0].time_ms < pair[1].time_ms
                || (pair[0].time_ms == pair[1].time_ms
                    && pair[0].aggregate_id < pair[1].aggregate_id)
        }),
        "trades must be strictly ordered by event time and aggregate id"
    );
    ensure!(
        events.iter().all(|event| {
            event.price.is_finite()
                && event.price > 0.0
                && event.quantity.is_finite()
                && event.quantity > 0.0
        }),
        "invalid trade"
    );
    Ok(TradeShockFeatures {
        cutoff_ms,
        windows: HORIZONS_MS
            .map(|horizon| flow_window(events, cutoff_ms, horizon))
            .into_iter()
            .collect::<Result<Vec<_>>>()?
            .try_into()
            .expect("three fixed horizons"),
    })
}

fn validate_depth(snapshot: &DepthSnapshot) -> bool {
    snapshot
        .bid_notional
        .iter()
        .chain(&snapshot.ask_notional)
        .all(|value| value.is_finite() && *value >= 0.0)
        && snapshot
            .bid_notional
            .windows(2)
            .all(|pair| pair[0] <= pair[1])
        && snapshot
            .ask_notional
            .windows(2)
            .all(|pair| pair[0] <= pair[1])
        && snapshot
            .bid_notional
            .iter()
            .zip(snapshot.ask_notional)
            .all(|(bid, ask)| bid + ask > 0.0)
}

fn prior_depth(snapshots: &[DepthSnapshot], cutoff_ms: i64, max_age_ms: i64) -> Result<usize> {
    let index = snapshots
        .partition_point(|snapshot| snapshot.time_ms <= cutoff_ms)
        .checked_sub(1)
        .ok_or_else(|| anyhow::anyhow!("no prior range-depth snapshot"))?;
    ensure!(
        cutoff_ms - snapshots[index].time_ms <= max_age_ms,
        "range-depth snapshot is stale"
    );
    Ok(index)
}

pub fn range_depth_context(
    snapshots: &[DepthSnapshot],
    anchor_ms: i64,
    cutoff_ms: i64,
    max_age_ms: i64,
) -> Result<RangeDepthContext> {
    ensure!(
        anchor_ms <= cutoff_ms && max_age_ms >= 0,
        "invalid depth join clocks"
    );
    ensure!(
        snapshots
            .windows(2)
            .all(|pair| pair[0].time_ms < pair[1].time_ms),
        "range-depth snapshots must be strictly ordered"
    );
    ensure!(
        snapshots.iter().all(validate_depth),
        "invalid range-depth snapshot"
    );
    let anchor_index = prior_depth(snapshots, anchor_ms, max_age_ms)?;
    let current_index = prior_depth(snapshots, cutoff_ms, max_age_ms)?;
    let anchor = &snapshots[anchor_index];
    let current = &snapshots[current_index];
    let imbalance = std::array::from_fn(|index| {
        let total = current.bid_notional[index] + current.ask_notional[index];
        (current.bid_notional[index] - current.ask_notional[index]) / total
    });
    let log_total_capacity = std::array::from_fn(|index| {
        (current.bid_notional[index] + current.ask_notional[index]).ln()
    });
    let log_capacity_change = std::array::from_fn(|index| {
        let now = current.bid_notional[index] + current.ask_notional[index];
        let then = anchor.bid_notional[index] + anchor.ask_notional[index];
        (now / then).ln()
    });
    Ok(RangeDepthContext {
        anchor_time_ms: anchor.time_ms,
        current_time_ms: current.time_ms,
        age_ms: cutoff_ms - current.time_ms,
        imbalance,
        log_total_capacity,
        log_capacity_change,
    })
}

fn upper_quartile(mut values: Vec<f64>) -> Result<f64> {
    ensure!(!values.is_empty(), "empty threshold sample");
    ensure!(
        values.iter().all(|value| value.is_finite()),
        "non-finite threshold sample"
    );
    values.sort_by(f64::total_cmp);
    Ok(values[(values.len() * 3 / 4).min(values.len() - 1)])
}

pub fn fit_state_thresholds(
    samples: &[StateSample],
    trained_through_ms: i64,
    minimum_rows: usize,
) -> Result<StateThresholds> {
    let training = samples
        .iter()
        .filter(|sample| sample.time_ms <= trained_through_ms)
        .collect::<Vec<_>>();
    ensure!(
        training.len() >= minimum_rows,
        "insufficient state-threshold training rows"
    );
    ensure!(
        training.iter().all(|sample| {
            sample.pressure.is_finite()
                && sample.pressure_acceleration.is_finite()
                && sample.aligned_response_change.is_finite()
                && sample.short_displacement_bps.is_finite()
                && sample.medium_pressure.is_finite()
        }),
        "invalid state-threshold row"
    );
    Ok(StateThresholds {
        pressure_abs: upper_quartile(training.iter().map(|row| row.pressure.abs()).collect())?,
        response_change_abs: upper_quartile(
            training
                .iter()
                .map(|row| row.aligned_response_change.abs())
                .collect(),
        )?,
        trained_through_ms,
        training_rows: training.len(),
    })
}

pub fn classify_state(sample: &StateSample, thresholds: &StateThresholds) -> ShockState {
    let significant = sample.pressure.abs() >= thresholds.pressure_abs;
    let aligned_short = sample.short_displacement_bps * sample.pressure > 0.0;
    if significant && aligned_short && sample.pressure * sample.medium_pressure < 0.0 {
        ShockState::CounterSweepConfirmed
    } else if significant
        && sample.pressure_acceleration * sample.pressure > 0.0
        && sample.aligned_response_change <= -thresholds.response_change_abs
    {
        ShockState::ExhaustionAbsorption
    } else if significant && sample.aligned_response_change >= thresholds.response_change_abs {
        ShockState::Continuation
    } else {
        ShockState::NoisyLowEfficiency
    }
}

pub fn horizon_outcome(
    events: &[TradeEvent],
    cutoff_ms: i64,
    entry_price: f64,
    prefix_direction: f64,
    horizon_ms: i64,
) -> Result<HorizonOutcome> {
    ensure!(
        entry_price.is_finite()
            && entry_price > 0.0
            && matches!(prefix_direction, -1.0 | 1.0)
            && horizon_ms > 0,
        "invalid horizon contract"
    );
    let future = events
        .iter()
        .filter(|event| event.time_ms > cutoff_ms && event.time_ms <= cutoff_ms + horizon_ms)
        .collect::<Vec<_>>();
    ensure!(!future.is_empty(), "missing future trades");
    let terminal = future.last().unwrap();
    ensure!(
        cutoff_ms + horizon_ms - terminal.time_ms <= 3_000,
        "horizon terminal trade is stale"
    );
    let signed = future
        .iter()
        .map(|event| prefix_direction * (event.price / entry_price - 1.0) * 10_000.0)
        .collect::<Vec<_>>();
    let terminal_return_bps = (terminal.price / entry_price - 1.0) * 10_000.0;
    let signed_terminal = prefix_direction * terminal_return_bps;
    Ok(HorizonOutcome {
        horizon_ms,
        terminal_return_bps,
        reversal: signed_terminal < 0.0,
        continuation: signed_terminal > 0.0,
        mae_bps: (-signed.iter().copied().fold(f64::INFINITY, f64::min)).max(0.0),
        mfe_bps: signed.iter().copied().fold(0.0, f64::max),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn trade(id: u64, time_ms: i64, price: f64, quote: f64, buyer_maker: bool) -> TradeEvent {
        TradeEvent {
            aggregate_id: id,
            time_ms,
            price,
            quantity: quote / price,
            buyer_maker,
        }
    }

    #[test]
    fn future_trade_cannot_change_observation_features() {
        let cutoff = 100_000;
        let past = vec![
            trade(1, cutoff - 29_000, 100.0, 100.0, true),
            trade(2, cutoff - 14_000, 100.1, 200.0, false),
            trade(3, cutoff - 4_000, 100.2, 300.0, false),
        ];
        let before = trade_shock_features(&past, cutoff).unwrap();
        let mut with_future = past;
        with_future.push(trade(4, cutoff + 1, 120.0, 1_000_000.0, false));
        let after = trade_shock_features(&with_future, cutoff).unwrap();
        assert_eq!(before, after);
    }

    #[test]
    fn nested_windows_expose_pressure_and_response_change() {
        let cutoff = 100_000;
        let events = vec![
            trade(1, cutoff - 29_000, 100.0, 400.0, true),
            trade(2, cutoff - 14_000, 100.0, 100.0, true),
            trade(3, cutoff - 4_000, 100.1, 300.0, false),
            trade(4, cutoff, 100.2, 300.0, false),
        ];
        let features = trade_shock_features(&events, cutoff).unwrap();
        assert!(features.pressure_acceleration_5_vs_15() > 0.0);
        assert!(features.response_change_5_vs_15().unwrap().is_finite());
        assert_eq!(features.windows[0].arrivals, 2);
        assert_eq!(features.windows[1].arrivals, 3);
        assert_eq!(features.windows[2].arrivals, 4);
    }

    #[test]
    fn multi_scale_windows_preserve_requested_logarithmic_horizons() {
        let cutoff = 61_000;
        let events = (1..=61)
            .map(|second| TradeEvent {
                aggregate_id: second as u64,
                time_ms: second * 1_000,
                price: 100.0 + second as f64 * 0.01,
                quantity: 1.0,
                buyer_maker: second % 2 == 0,
            })
            .collect::<Vec<_>>();
        let horizons = [3_000, 5_000, 8_000, 13_000, 21_000, 30_000, 45_000, 60_000];
        let windows = multi_scale_flow_windows(&events, cutoff, &horizons).unwrap();
        assert_eq!(
            windows
                .iter()
                .map(|window| window.horizon_ms)
                .collect::<Vec<_>>(),
            horizons
        );
        assert!(windows.iter().all(|window| window.arrivals > 0));
    }

    #[test]
    fn duplicate_or_disordered_trade_identity_is_rejected() {
        let cutoff = 100_000;
        let events = vec![
            trade(2, cutoff - 1_000, 100.0, 100.0, false),
            trade(1, cutoff - 1_000, 100.0, 100.0, false),
        ];
        assert!(trade_shock_features(&events, cutoff).is_err());
    }

    #[test]
    fn range_depth_join_is_prior_only_and_rejects_stale_snapshots() {
        let snapshots = vec![
            DepthSnapshot {
                time_ms: 10_000,
                bid_notional: [10.0, 20.0, 30.0],
                ask_notional: [12.0, 24.0, 36.0],
            },
            DepthSnapshot {
                time_ms: 39_000,
                bid_notional: [20.0, 30.0, 40.0],
                ask_notional: [10.0, 20.0, 30.0],
            },
            DepthSnapshot {
                time_ms: 40_001,
                bid_notional: [1_000.0, 2_000.0, 3_000.0],
                ask_notional: [1.0, 2.0, 3.0],
            },
        ];
        let joined = range_depth_context(&snapshots, 10_000, 40_000, 60_000).unwrap();
        assert_eq!(joined.current_time_ms, 39_000);
        assert_eq!(joined.anchor_time_ms, 10_000);
        assert!(joined.imbalance[0] > 0.0);
        assert!(range_depth_context(&snapshots, 10_000, 100_002, 60_000).is_err());
    }

    #[test]
    fn nonmonotonic_range_depth_is_rejected() {
        let snapshots = vec![DepthSnapshot {
            time_ms: 10_000,
            bid_notional: [20.0, 10.0, 30.0],
            ask_notional: [10.0, 20.0, 30.0],
        }];
        assert!(range_depth_context(&snapshots, 10_000, 10_000, 60_000).is_err());
    }

    fn state_sample(time_ms: i64, pressure: f64, response_change: f64) -> StateSample {
        StateSample {
            time_ms,
            pressure,
            pressure_acceleration: pressure / 2.0,
            aligned_response_change: response_change,
            short_displacement_bps: pressure.signum(),
            medium_pressure: pressure,
        }
    }

    #[test]
    fn state_thresholds_ignore_samples_after_training_cutoff() {
        let historical = vec![
            state_sample(1, 0.1, -2.0),
            state_sample(2, 0.2, -1.0),
            state_sample(3, 0.3, 1.0),
            state_sample(4, 0.4, 2.0),
        ];
        let expected = fit_state_thresholds(&historical, 4, 4).unwrap();
        let mut with_future = historical;
        with_future.push(state_sample(5, 100.0, 100.0));
        assert_eq!(expected, fit_state_thresholds(&with_future, 4, 4).unwrap());
    }

    #[test]
    fn state_classifier_distinguishes_continuation_exhaustion_and_counter_sweep() {
        let thresholds = StateThresholds {
            pressure_abs: 0.4,
            response_change_abs: 1.0,
            trained_through_ms: 10,
            training_rows: 100,
        };
        let continuation = StateSample {
            time_ms: 11,
            pressure: 0.8,
            pressure_acceleration: 0.2,
            aligned_response_change: 2.0,
            short_displacement_bps: 1.0,
            medium_pressure: 0.5,
        };
        let mut exhaustion = continuation.clone();
        exhaustion.aligned_response_change = -2.0;
        let mut counter = continuation.clone();
        counter.medium_pressure = -0.5;
        assert_eq!(
            classify_state(&continuation, &thresholds),
            ShockState::Continuation
        );
        assert_eq!(
            classify_state(&exhaustion, &thresholds),
            ShockState::ExhaustionAbsorption
        );
        assert_eq!(
            classify_state(&counter, &thresholds),
            ShockState::CounterSweepConfirmed
        );
    }

    #[test]
    fn horizon_label_starts_after_cutoff_and_uses_requested_endpoint() {
        let cutoff = 100_000;
        let events = vec![
            trade(1, cutoff, 100.0, 10.0, false),
            trade(2, cutoff + 1, 99.0, 10.0, true),
            trade(3, cutoff + 60_000, 101.0, 10.0, false),
            trade(4, cutoff + 120_000, 98.0, 10.0, true),
        ];
        let outcome = horizon_outcome(&events, cutoff, 100.0, 1.0, 120_000).unwrap();
        assert!(outcome.reversal);
        assert!(!outcome.continuation);
        assert!((outcome.mfe_bps - 100.0).abs() < 1e-9);
        assert!((outcome.mae_bps - 200.0).abs() < 1e-9);
    }

    #[test]
    fn frozen_candidate_is_research_only_and_requires_post_cutoff_inputs() {
        let candidate = FrozenShockCandidate {
            schema_version: "shock_exhaustion_candidate.v1".into(),
            candidate_id: "btc-exhaustion-v1".into(),
            symbol: "BTCUSDT".into(),
            feature_protocol: "shock_response_features.v1".into(),
            state_protocol: "shock_state_classifier.v1".into(),
            training_start_ms: 1,
            training_end_ms: 10,
            inspected_through_ms: 20,
            thresholds: StateThresholds {
                pressure_abs: 0.4,
                response_change_abs: 1.0,
                trained_through_ms: 10,
                training_rows: 128,
            },
            selected_state: ShockState::ExhaustionAbsorption,
            selected_horizon_ms: 300_000,
            dataset_sha256: "a".repeat(64),
            sources_sha256: "b".repeat(64),
            model_code_sha256: "c".repeat(64),
            calibrated: false,
            actionable: false,
            release_ready: false,
        };
        candidate.validate().unwrap();
        let mut sample = state_sample(21, 0.8, -2.0);
        assert_eq!(
            candidate.classify(&sample).unwrap(),
            ShockState::ExhaustionAbsorption
        );
        sample.time_ms = 11;
        assert!(candidate.classify(&sample).is_err());
        let mut unsafe_candidate = candidate;
        unsafe_candidate.actionable = true;
        assert!(unsafe_candidate.validate().is_err());
    }
}
