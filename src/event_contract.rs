pub const SETTLEMENT_HORIZON_MINUTES: usize = 10;
pub const SETTLEMENT_HORIZON_SECS: u64 = (SETTLEMENT_HORIZON_MINUTES as u64) * 60;
pub const EVENT_WINDOW_MINUTES: u32 = SETTLEMENT_HORIZON_MINUTES as u32;
pub const STANDARD_WIN_R: f64 = 0.8;
pub const STANDARD_LOSS_R: f64 = -1.0;
pub const SETTLEMENT_PRICE_PROTOCOL: &str = "first-post-boundary-agg-trade.v1";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EventOutcome {
    Win,
    Loss,
    Flat,
}

impl EventOutcome {
    pub fn from_label(label: &str) -> Option<Self> {
        match label.trim().to_ascii_uppercase().as_str() {
            "WIN" => Some(Self::Win),
            "LOSS" => Some(Self::Loss),
            "FLAT" => Some(Self::Flat),
            _ => None,
        }
    }
}

pub fn same_contract_price(left: f64, right: f64) -> bool {
    let tolerance = left.abs().max(right.abs()).max(1.0) * 1e-10;
    (left - right).abs() <= tolerance
}

pub fn up_contract_outcome(strike_price: f64, settlement_price: f64) -> EventOutcome {
    if same_contract_price(strike_price, settlement_price) {
        EventOutcome::Flat
    } else if settlement_price > strike_price {
        EventOutcome::Win
    } else {
        EventOutcome::Loss
    }
}

pub fn directional_outcome(
    direction: crate::types::MarketDirection,
    entry_price: f64,
    settlement_price: f64,
) -> EventOutcome {
    let up_outcome = up_contract_outcome(entry_price, settlement_price);
    match (direction, up_outcome) {
        (_, EventOutcome::Flat) | (crate::types::MarketDirection::Range, _) => EventOutcome::Flat,
        (crate::types::MarketDirection::Long, outcome) => outcome,
        (crate::types::MarketDirection::Short, EventOutcome::Win) => EventOutcome::Loss,
        (crate::types::MarketDirection::Short, EventOutcome::Loss) => EventOutcome::Win,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EventContractPayoff;

impl EventContractPayoff {
    pub const fn standard() -> Self {
        Self
    }

    pub fn realized_r(self, outcome: EventOutcome) -> f64 {
        match outcome {
            EventOutcome::Win => STANDARD_WIN_R,
            EventOutcome::Loss | EventOutcome::Flat => STANDARD_LOSS_R,
        }
    }

    pub fn expectancy_r(self, win_rate: f64) -> f64 {
        let win_rate = win_rate.clamp(0.0, 1.0);
        win_rate * STANDARD_WIN_R + (1.0 - win_rate) * STANDARD_LOSS_R
    }

    pub const fn break_even_probability(self) -> f64 {
        -STANDARD_LOSS_R / (STANDARD_WIN_R - STANDARD_LOSS_R)
    }
}

#[cfg(test)]
mod tests {
    use super::{EventOutcome, directional_outcome, up_contract_outcome};
    use crate::types::MarketDirection;

    #[test]
    fn contract_outcome_treats_same_tick_roundoff_as_flat() {
        assert_eq!(
            up_contract_outcome(63_500.0, 63_500.0 + 1e-8),
            EventOutcome::Flat
        );
    }

    #[test]
    fn directional_outcome_maps_flat_to_flat_for_both_sides() {
        assert_eq!(
            directional_outcome(MarketDirection::Long, 63_500.0, 63_500.0),
            EventOutcome::Flat
        );
        assert_eq!(
            directional_outcome(MarketDirection::Short, 63_500.0, 63_500.0),
            EventOutcome::Flat
        );
    }
}
