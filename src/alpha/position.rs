use crate::types::MarketDirection;

use super::types::{AlphaPositionPlan, AlphaSignal};

pub fn build_alpha_position_plan(signal: &AlphaSignal, current_price: f64) -> AlphaPositionPlan {
    let risk = signal.risk_bps / 10_000.0;
    let reward = risk * signal.payout_r;
    let entry_band = current_price * 0.0003;
    match signal.direction {
        MarketDirection::Long => AlphaPositionPlan {
            entry_price: current_price,
            entry_zone_low: current_price - entry_band,
            entry_zone_high: current_price + entry_band,
            stop_loss: current_price * (1.0 - risk),
            take_profit: current_price * (1.0 + reward),
            max_hold_minutes: signal.max_hold_minutes,
        },
        MarketDirection::Short => AlphaPositionPlan {
            entry_price: current_price,
            entry_zone_low: current_price - entry_band,
            entry_zone_high: current_price + entry_band,
            stop_loss: current_price * (1.0 + risk),
            take_profit: current_price * (1.0 - reward),
            max_hold_minutes: signal.max_hold_minutes,
        },
        MarketDirection::Range => AlphaPositionPlan {
            entry_price: current_price,
            entry_zone_low: current_price,
            entry_zone_high: current_price,
            stop_loss: current_price,
            take_profit: current_price,
            max_hold_minutes: signal.max_hold_minutes,
        },
    }
}
