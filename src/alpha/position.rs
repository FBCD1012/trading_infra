use crate::types::MarketDirection;

use super::types::{AlphaPositionPlan, AlphaSignal};

pub fn build_alpha_position_plan(signal: &AlphaSignal, current_price: f64) -> AlphaPositionPlan {
    let entry_band = current_price * 0.0003;
    match signal.direction {
        MarketDirection::Long => AlphaPositionPlan {
            entry_price: current_price,
            entry_zone_low: current_price - entry_band,
            entry_zone_high: current_price + entry_band,
        },
        MarketDirection::Short => AlphaPositionPlan {
            entry_price: current_price,
            entry_zone_low: current_price - entry_band,
            entry_zone_high: current_price + entry_band,
        },
        MarketDirection::Range => AlphaPositionPlan {
            entry_price: current_price,
            entry_zone_low: current_price,
            entry_zone_high: current_price,
        },
    }
}
