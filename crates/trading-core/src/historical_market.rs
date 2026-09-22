//! Aggregate executions, with no invented receive-time availability.
use anyhow::Result;
use serde::{Deserialize, Serialize};
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HistoricalAggTrade {
    pub aggregate_id: u64,
    pub price: f64,
    pub quantity: f64,
    pub first_trade_id: u64,
    pub last_trade_id: u64,
    pub event_time_ms: i64,
    pub aggressive_buy: bool,
}
impl HistoricalAggTrade {
    pub fn validate(&self) -> Result<()> {
        anyhow::ensure!(
            self.aggregate_id > 0
                && self.price.is_finite()
                && self.price > 0.0
                && self.quantity.is_finite()
                && self.quantity > 0.0
                && self.notional().is_finite()
                && self.first_trade_id <= self.last_trade_id
                && (946684800000..4102444800000).contains(&self.event_time_ms),
            "invalid historical aggregate execution"
        );
        Ok(())
    }
    pub fn notional(&self) -> f64 {
        self.price * self.quantity
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn aggregate_fact_rejects_invalid_ranges_and_amounts() {
        let mut t = HistoricalAggTrade {
            aggregate_id: 1,
            price: 100.0,
            quantity: 2.0,
            first_trade_id: 3,
            last_trade_id: 4,
            event_time_ms: 1789516800000,
            aggressive_buy: true,
        };
        t.validate().unwrap();
        assert_eq!(t.notional(), 200.0);
        t.last_trade_id = 2;
        assert!(t.validate().is_err());
        t.last_trade_id = 4;
        t.quantity = f64::NAN;
        assert!(t.validate().is_err());
    }
}
