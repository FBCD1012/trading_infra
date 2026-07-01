use serde::{Deserialize, Serialize};

use crate::types::{Candle, MarketDirection, StaircasePhase};

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq, Hash)]
pub enum StaircaseLifecycleState {
    #[default]
    None,
    Formation,
    Acceleration,
    Exhaustion,
    FirstBreak,
    Retest,
    SecondConfirmation,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub struct ChronologicalRange {
    pub start_ms: i64,
    pub end_ms: i64,
}

impl ChronologicalRange {
    pub fn new(start_ms: i64, end_ms: i64) -> Option<Self> {
        (start_ms < end_ms).then_some(Self { start_ms, end_ms })
    }

    pub fn contains(self, ts: i64) -> bool {
        self.start_ms <= ts && ts < self.end_ms
    }
}

pub fn training_quartiles(values: &[f64]) -> Option<(f64, f64)> {
    let mut values = values
        .iter()
        .copied()
        .filter(|value| value.is_finite())
        .collect::<Vec<_>>();
    if values.len() < 20 {
        return None;
    }
    values.sort_by(f64::total_cmp);
    Some((values[values.len() / 4], values[values.len() * 3 / 4]))
}

pub fn factor_slope_per_minute(
    start: Option<f64>,
    end: Option<f64>,
    elapsed_minutes: u32,
) -> Option<f64> {
    let (start, end) = start.zip(end)?;
    (elapsed_minutes > 0 && start.is_finite() && end.is_finite())
        .then(|| (end - start) / elapsed_minutes as f64)
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct StaircaseTransitionInput {
    pub ts: i64,
    pub phase: StaircasePhase,
    pub phase_started: bool,
    pub push_count: usize,
    pub close: f64,
    pub impulse_bps: f64,
    pub base_low: Option<f64>,
    pub base_high: Option<f64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StaircaseTransition {
    pub ts: i64,
    pub state: StaircaseLifecycleState,
    pub entered: bool,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum TransitionTouchOutcome {
    Win,
    Loss,
    Timeout,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub struct TransitionEventLabel {
    pub fixed_10m_win: bool,
    pub touch: TransitionTouchOutcome,
}

pub fn label_transition_event(
    future: &[Candle],
    entry_price: f64,
    direction: MarketDirection,
) -> Option<TransitionEventLabel> {
    if future.len() < 10 || entry_price <= 0.0 || direction == MarketDirection::Range {
        return None;
    }
    let fixed_10m_win = match direction {
        MarketDirection::Long => future[9].close > entry_price,
        MarketDirection::Short => future[9].close < entry_price,
        MarketDirection::Range => false,
    };
    let (target, stop) = match direction {
        MarketDirection::Long => (entry_price * 1.0008, entry_price * 0.999),
        MarketDirection::Short => (entry_price * 0.9992, entry_price * 1.001),
        MarketDirection::Range => return None,
    };
    let mut touch = TransitionTouchOutcome::Timeout;
    for candle in future.iter().take(10) {
        let hit_target = match direction {
            MarketDirection::Long => candle.high >= target,
            MarketDirection::Short => candle.low <= target,
            MarketDirection::Range => false,
        };
        let hit_stop = match direction {
            MarketDirection::Long => candle.low <= stop,
            MarketDirection::Short => candle.high >= stop,
            MarketDirection::Range => false,
        };
        if hit_stop {
            touch = TransitionTouchOutcome::Loss;
            break;
        }
        if hit_target {
            touch = TransitionTouchOutcome::Win;
            break;
        }
    }
    Some(TransitionEventLabel {
        fixed_10m_win,
        touch,
    })
}

#[derive(Debug, Clone, Default)]
pub struct StaircaseTransitionDetector {
    state: StaircaseLifecycleState,
    broken_base: Option<(f64, f64)>,
}

impl StaircaseTransitionDetector {
    pub fn update(&mut self, input: StaircaseTransitionInput) -> StaircaseTransition {
        let previous = self.state;
        let state = self.next_state(input);
        self.state = state;
        StaircaseTransition {
            ts: input.ts,
            state,
            entered: state != StaircaseLifecycleState::None && state != previous,
        }
    }

    fn next_state(&mut self, input: StaircaseTransitionInput) -> StaircaseLifecycleState {
        if matches!(
            self.state,
            StaircaseLifecycleState::FirstBreak
                | StaircaseLifecycleState::Retest
                | StaircaseLifecycleState::SecondConfirmation
        ) && input.phase_started
            && matches!(
                input.phase,
                StaircasePhase::Building | StaircasePhase::Continuation
            )
        {
            self.broken_base = None;
        }
        if let Some((base_low, base_high)) = self.broken_base {
            if input.close > base_high {
                self.broken_base = None;
            } else {
                match self.state {
                    StaircaseLifecycleState::FirstBreak
                        if (base_low..=base_high).contains(&input.close) =>
                    {
                        return StaircaseLifecycleState::Retest;
                    }
                    StaircaseLifecycleState::Retest if input.close < base_low => {
                        return StaircaseLifecycleState::SecondConfirmation;
                    }
                    StaircaseLifecycleState::FirstBreak
                    | StaircaseLifecycleState::Retest
                    | StaircaseLifecycleState::SecondConfirmation => return self.state,
                    _ => {}
                }
            }
        }

        match input.phase {
            StaircasePhase::Building if input.push_count >= 2 => StaircaseLifecycleState::Formation,
            StaircasePhase::Continuation => StaircaseLifecycleState::Acceleration,
            StaircasePhase::Exhaustion => StaircaseLifecycleState::Exhaustion,
            StaircasePhase::Breakdown if input.phase_started => {
                self.broken_base = input.base_low.zip(input.base_high);
                StaircaseLifecycleState::FirstBreak
            }
            _ => StaircaseLifecycleState::None,
        }
    }
}
