use std::collections::{BTreeMap, BTreeSet};

use anyhow::{Result, ensure};

use crate::crowd_entry::{
    forecast::{ForecastDirection, ZoneBand},
    monte_carlo_input::MonteCarloTradeV1,
};

#[derive(Debug, Clone, PartialEq)]
pub struct PathDisplayRegistrationV1 {
    pub contract_id: String,
    pub primary_direction: ForecastDirection,
    pub entry_zone: ZoneBand,
    pub adverse_liquidity_zone: ZoneBand,
    pub registered_at_ms: i64,
    pub signal_price: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PathDisplayObservationV1 {
    pub observed_at_ms: i64,
    pub price: f64,
    pub recent_trades: Vec<MonteCarloTradeV1>,
    pub aggressive_buy_qty_10s: Option<f64>,
    pub aggressive_sell_qty_10s: Option<f64>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum CrowdPathDisplayEvent {
    EntryZoneTouched {
        observed_at_ms: i64,
        price: f64,
        zone: ZoneBand,
        buy_qty_10s: Option<f64>,
        sell_qty_10s: Option<f64>,
    },
    PrimaryDirectionActivated {
        observed_at_ms: i64,
        price: f64,
        direction: ForecastDirection,
        net_qty: f64,
        flow_share: f64,
    },
    AdverseZoneTouched {
        observed_at_ms: i64,
        price: f64,
        zone: ZoneBand,
    },
    EntryZoneReclaimed {
        observed_at_ms: i64,
        price: f64,
        zone: ZoneBand,
    },
}

#[derive(Debug, Default)]
pub struct CrowdPathDisplayBook {
    contracts: BTreeMap<String, ContractDisplayState>,
}

#[derive(Debug)]
struct ContractDisplayState {
    registration: PathDisplayRegistrationV1,
    seen_trade_ids: BTreeSet<u64>,
    last_price: f64,
    buy_qty: f64,
    sell_qty: f64,
    entry_touched: bool,
    direction_activated: bool,
    adverse_touched: bool,
    entry_reclaimed: bool,
}

impl CrowdPathDisplayBook {
    pub fn register(&mut self, registration: PathDisplayRegistrationV1) -> Result<bool> {
        ensure!(
            !registration.contract_id.trim().is_empty(),
            "path display contract ID is empty"
        );
        ensure!(
            registration.registered_at_ms >= 0,
            "path display registration timestamp is negative"
        );
        ensure!(
            valid_price(registration.signal_price),
            "invalid path display signal price"
        );
        if self.contracts.contains_key(&registration.contract_id) {
            return Ok(false);
        }
        self.contracts.insert(
            registration.contract_id.clone(),
            ContractDisplayState {
                last_price: registration.signal_price,
                registration,
                seen_trade_ids: BTreeSet::new(),
                buy_qty: 0.0,
                sell_qty: 0.0,
                entry_touched: false,
                direction_activated: false,
                adverse_touched: false,
                entry_reclaimed: false,
            },
        );
        Ok(true)
    }

    pub fn observe(
        &mut self,
        contract_id: &str,
        observation: PathDisplayObservationV1,
    ) -> Result<Vec<CrowdPathDisplayEvent>> {
        ensure!(valid_price(observation.price), "invalid path display price");
        ensure!(
            observation.observed_at_ms >= 0,
            "path display observation timestamp is negative"
        );
        let state = self
            .contracts
            .get_mut(contract_id)
            .ok_or_else(|| anyhow::anyhow!("path display contract is not registered"))?;
        let entry_crossed = segment_crosses_zone(
            state.last_price,
            observation.price,
            state.registration.entry_zone,
        );
        let was_touched = state.entry_touched;
        let mut new_buy_qty = 0.0;
        let mut new_sell_qty = 0.0;
        for trade in observation.recent_trades {
            if trade.ts_ms < state.registration.registered_at_ms
                || trade.ts_ms > observation.observed_at_ms
                || !trade.quantity.is_finite()
                || trade.quantity <= 0.0
                || !state.seen_trade_ids.insert(trade.aggregate_trade_id)
            {
                continue;
            }
            if trade.aggressive_buy {
                new_buy_qty += trade.quantity;
            } else {
                new_sell_qty += trade.quantity;
            }
        }

        let mut events = Vec::new();
        if !state.entry_touched && entry_crossed {
            state.entry_touched = true;
            events.push(CrowdPathDisplayEvent::EntryZoneTouched {
                observed_at_ms: observation.observed_at_ms,
                price: observation.price,
                zone: state.registration.entry_zone,
                buy_qty_10s: observation.aggressive_buy_qty_10s,
                sell_qty_10s: observation.aggressive_sell_qty_10s,
            });
        }
        if was_touched || state.entry_touched {
            state.buy_qty += new_buy_qty;
            state.sell_qty += new_sell_qty;
        }
        if state.entry_touched && !state.direction_activated {
            let gross = state.buy_qty + state.sell_qty;
            let signed = state.buy_qty - state.sell_qty;
            let directional_share = if gross > 0.0 {
                match state.registration.primary_direction {
                    ForecastDirection::Long => signed / gross,
                    ForecastDirection::Short => -signed / gross,
                }
            } else {
                0.0
            };
            if directional_share >= 0.05 {
                state.direction_activated = true;
                let net_qty = match state.registration.primary_direction {
                    ForecastDirection::Long => signed,
                    ForecastDirection::Short => -signed,
                };
                events.push(CrowdPathDisplayEvent::PrimaryDirectionActivated {
                    observed_at_ms: observation.observed_at_ms,
                    price: observation.price,
                    direction: state.registration.primary_direction,
                    net_qty,
                    flow_share: directional_share,
                });
            }
        }
        let adverse_was_touched = state.adverse_touched;
        if state.direction_activated
            && !state.adverse_touched
            && segment_crosses_zone(
                state.last_price,
                observation.price,
                state.registration.adverse_liquidity_zone,
            )
        {
            state.adverse_touched = true;
            events.push(CrowdPathDisplayEvent::AdverseZoneTouched {
                observed_at_ms: observation.observed_at_ms,
                price: observation.price,
                zone: state.registration.adverse_liquidity_zone,
            });
        }
        if state.adverse_touched
            && !state.entry_reclaimed
            && (adverse_was_touched || reclaim_endpoint(state, observation.price))
            && reclaim_endpoint(state, observation.price)
        {
            state.entry_reclaimed = true;
            events.push(CrowdPathDisplayEvent::EntryZoneReclaimed {
                observed_at_ms: observation.observed_at_ms,
                price: observation.price,
                zone: state.registration.entry_zone,
            });
        }
        state.last_price = observation.price;
        Ok(events)
    }
}

fn reclaim_endpoint(state: &ContractDisplayState, price: f64) -> bool {
    match state.registration.primary_direction {
        ForecastDirection::Long => price >= state.registration.entry_zone.lower,
        ForecastDirection::Short => price <= state.registration.entry_zone.upper,
    }
}

fn segment_crosses_zone(previous_price: f64, current_price: f64, zone: ZoneBand) -> bool {
    previous_price.min(current_price) <= zone.upper
        && previous_price.max(current_price) >= zone.lower
}

fn valid_price(price: f64) -> bool {
    price.is_finite() && price > 0.0
}

#[cfg(test)]
mod tests {
    use crate::crowd_entry::{
        forecast::{ForecastDirection, ZoneBand},
        monte_carlo_input::MonteCarloTradeV1,
    };

    use super::{
        CrowdPathDisplayBook, CrowdPathDisplayEvent, PathDisplayObservationV1,
        PathDisplayRegistrationV1,
    };

    fn registration() -> PathDisplayRegistrationV1 {
        PathDisplayRegistrationV1 {
            contract_id: "btc-10m:0:600000".to_owned(),
            primary_direction: ForecastDirection::Long,
            entry_zone: ZoneBand::normalized(100.0, 10.0).unwrap(),
            adverse_liquidity_zone: ZoneBand::normalized(99.0, 10.0).unwrap(),
            registered_at_ms: 10_000,
            signal_price: 100.30,
        }
    }

    fn trade(id: u64, ts_ms: i64, aggressive_buy: bool, quantity: f64) -> MonteCarloTradeV1 {
        MonteCarloTradeV1 {
            aggregate_trade_id: id,
            ts_ms,
            price: 100.0,
            quantity,
            aggressive_buy,
        }
    }

    fn observation(
        observed_at_ms: i64,
        price: f64,
        trades: Vec<MonteCarloTradeV1>,
    ) -> PathDisplayObservationV1 {
        PathDisplayObservationV1 {
            observed_at_ms,
            price,
            recent_trades: trades,
            aggressive_buy_qty_10s: Some(6.0),
            aggressive_sell_qty_10s: Some(4.0),
        }
    }

    #[test]
    fn entry_touch_and_activation_are_emitted_once_with_concrete_flow() {
        let mut book = CrowdPathDisplayBook::default();
        book.register(registration()).unwrap();
        let mut first_observation = observation(
            20_000,
            100.05,
            vec![trade(1, 15_000, true, 6.0), trade(2, 16_000, false, 4.0)],
        );
        first_observation.aggressive_buy_qty_10s = Some(42.0);
        first_observation.aggressive_sell_qty_10s = Some(18.0);
        let events = book.observe("btc-10m:0:600000", first_observation).unwrap();

        assert!(matches!(
            events.as_slice(),
            [
                CrowdPathDisplayEvent::EntryZoneTouched { buy_qty_10s, sell_qty_10s, .. },
                CrowdPathDisplayEvent::PrimaryDirectionActivated { net_qty, flow_share, .. }
            ] if (*buy_qty_10s, *sell_qty_10s, *net_qty, *flow_share)
                == (Some(42.0), Some(18.0), 2.0, 0.20)
        ));

        let repeated = book
            .observe(
                "btc-10m:0:600000",
                observation(
                    21_000,
                    100.04,
                    vec![trade(1, 15_000, true, 6.0), trade(2, 16_000, false, 4.0)],
                ),
            )
            .unwrap();
        assert!(repeated.is_empty());
    }

    #[test]
    fn adverse_touch_and_reclaim_are_separate_one_time_events() {
        let mut book = CrowdPathDisplayBook::default();
        book.register(registration()).unwrap();
        book.observe(
            "btc-10m:0:600000",
            observation(
                20_000,
                100.05,
                vec![trade(1, 15_000, true, 6.0), trade(2, 16_000, false, 4.0)],
            ),
        )
        .unwrap();

        let adverse = book
            .observe("btc-10m:0:600000", observation(30_000, 99.0, Vec::new()))
            .unwrap();
        assert!(matches!(
            adverse.as_slice(),
            [CrowdPathDisplayEvent::AdverseZoneTouched { .. }]
        ));

        let reclaim = book
            .observe("btc-10m:0:600000", observation(40_000, 100.0, Vec::new()))
            .unwrap();
        assert!(matches!(
            reclaim.as_slice(),
            [CrowdPathDisplayEvent::EntryZoneReclaimed { .. }]
        ));

        assert!(
            book.observe("btc-10m:0:600000", observation(50_000, 100.02, Vec::new()),)
                .unwrap()
                .is_empty()
        );
    }
}
