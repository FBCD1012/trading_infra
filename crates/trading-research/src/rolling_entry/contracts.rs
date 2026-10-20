use anyhow::{ensure, Result};
use serde::{Deserialize, Serialize};

pub const PROTOCOL: &str = "rolling_entry_10m.v1";
pub const DECISION_OFFSET_MS: i64 = 181_000;
pub const ADMISSION_DEADLINE_OFFSET_MS: i64 = 182_000;
pub const HOLD_MS: i64 = 600_000;
pub const REFERENCE_TOLERANCE_MS: i64 = 2_000;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TradeReference {
    pub aggregate_trade_id: i64,
    pub event_time_ms: i64,
    pub received_at_ms: i64,
    pub price: f64,
    pub quantity: f64,
    pub buyer_is_maker: bool,
}

impl TradeReference {
    fn validate(&self) -> Result<()> {
        ensure!(self.aggregate_trade_id >= 0, "ROLLING_REFERENCE_ID");
        ensure!(self.event_time_ms > 0, "ROLLING_REFERENCE_EVENT_TIME");
        ensure!(self.received_at_ms > 0, "ROLLING_REFERENCE_RECEIVE_TIME");
        ensure!(
            self.price.is_finite() && self.price > 0.0,
            "ROLLING_REFERENCE_PRICE"
        );
        ensure!(
            self.quantity.is_finite() && self.quantity > 0.0,
            "ROLLING_REFERENCE_QUANTITY"
        );
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RollingEntryIdentity {
    pub protocol: String,
    pub window_start_ms: i64,
    pub planned_decision_ms: i64,
    pub admission_deadline_ms: i64,
    pub entry: TradeReference,
    pub target_ms: i64,
}

impl RollingEntryIdentity {
    pub fn new(window_start_ms: i64, entry: TradeReference) -> Result<Self> {
        ensure!(
            window_start_ms > 0 && window_start_ms % HOLD_MS == 0,
            "ROLLING_WINDOW_START"
        );
        entry.validate()?;
        let planned_decision_ms = window_start_ms + DECISION_OFFSET_MS;
        ensure!(
            entry.event_time_ms >= planned_decision_ms,
            "ROLLING_ENTRY_BEFORE_DECISION"
        );
        ensure!(
            entry.event_time_ms - planned_decision_ms <= REFERENCE_TOLERANCE_MS,
            "ROLLING_REFERENCE_LATE"
        );
        Ok(Self {
            protocol: PROTOCOL.into(),
            window_start_ms,
            planned_decision_ms,
            admission_deadline_ms: window_start_ms + ADMISSION_DEADLINE_OFFSET_MS,
            target_ms: entry.event_time_ms + HOLD_MS,
            entry,
        })
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum Outcome {
    Up,
    Down,
    Flat,
}

pub fn classify(entry_price: f64, target_price: f64) -> Result<Outcome> {
    ensure!(
        entry_price.is_finite() && entry_price > 0.0,
        "ROLLING_ENTRY_PRICE"
    );
    ensure!(
        target_price.is_finite() && target_price > 0.0,
        "ROLLING_TARGET_PRICE"
    );
    Ok(if target_price > entry_price {
        Outcome::Up
    } else if target_price < entry_price {
        Outcome::Down
    } else {
        Outcome::Flat
    })
}

pub fn select_reference(rows: &[TradeReference], requested_ms: i64) -> Result<TradeReference> {
    ensure!(requested_ms > 0, "ROLLING_REFERENCE_REQUEST_TIME");
    let mut previous = None;
    for row in rows {
        row.validate()?;
        if let Some((time, id)) = previous {
            ensure!(
                row.event_time_ms > time
                    || (row.event_time_ms == time && row.aggregate_trade_id > id),
                "ROLLING_REFERENCE_ORDER"
            );
        }
        previous = Some((row.event_time_ms, row.aggregate_trade_id));
        if row.event_time_ms >= requested_ms {
            ensure!(
                row.event_time_ms - requested_ms <= REFERENCE_TOLERANCE_MS,
                "ROLLING_REFERENCE_LATE"
            );
            return Ok(row.clone());
        }
    }
    anyhow::bail!("ROLLING_REFERENCE_MISSING")
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PathOutcome {
    pub outcome: Outcome,
    pub return_bps: f64,
    pub mfe_bps: f64,
    pub mae_bps: f64,
    pub time_to_mfe_ms: i64,
    pub time_to_mae_ms: i64,
    pub favorable_then_crossed_entry: bool,
}

pub fn path_outcome(
    entry: &TradeReference,
    target: &TradeReference,
    path: &[TradeReference],
) -> Result<PathOutcome> {
    entry.validate()?;
    target.validate()?;
    let requested_target_ms = entry.event_time_ms + HOLD_MS;
    ensure!(
        target.event_time_ms >= requested_target_ms
            && target.event_time_ms - requested_target_ms <= REFERENCE_TOLERANCE_MS,
        "ROLLING_TARGET_HORIZON"
    );
    ensure!(!path.is_empty(), "ROLLING_PATH_EMPTY");
    ensure!(path.first() == Some(entry), "ROLLING_PATH_ENTRY");
    ensure!(path.last() == Some(target), "ROLLING_PATH_TARGET");

    let mut previous = None;
    let mut max_up = (0.0_f64, 0_i64);
    let mut max_down = (0.0_f64, 0_i64);
    for row in path {
        row.validate()?;
        ensure!(
            row.event_time_ms >= entry.event_time_ms && row.event_time_ms <= target.event_time_ms,
            "ROLLING_PATH_RANGE"
        );
        if let Some((time, id)) = previous {
            ensure!(
                row.event_time_ms > time
                    || (row.event_time_ms == time && row.aggregate_trade_id > id),
                "ROLLING_PATH_ORDER"
            );
        }
        previous = Some((row.event_time_ms, row.aggregate_trade_id));
        let signed_bps = (row.price / entry.price - 1.0) * 10_000.0;
        if signed_bps > max_up.0 {
            max_up = (signed_bps, row.event_time_ms - entry.event_time_ms);
        }
        if -signed_bps > max_down.0 {
            max_down = (-signed_bps, row.event_time_ms - entry.event_time_ms);
        }
    }

    let outcome = classify(entry.price, target.price)?;
    let mut favorable_seen = false;
    let mut favorable_then_crossed_entry = false;
    for row in path.iter().skip(1) {
        match outcome {
            Outcome::Up => {
                favorable_seen |= row.price > entry.price;
                favorable_then_crossed_entry |= favorable_seen && row.price <= entry.price;
            }
            Outcome::Down => {
                favorable_seen |= row.price < entry.price;
                favorable_then_crossed_entry |= favorable_seen && row.price >= entry.price;
            }
            Outcome::Flat => {}
        }
    }
    let result = PathOutcome {
        outcome,
        return_bps: (target.price / entry.price - 1.0) * 10_000.0,
        mfe_bps: max_up.0,
        mae_bps: max_down.0,
        time_to_mfe_ms: max_up.1,
        time_to_mae_ms: max_down.1,
        favorable_then_crossed_entry,
    };
    ensure!(
        [result.return_bps, result.mfe_bps, result.mae_bps]
            .into_iter()
            .all(f64::is_finite),
        "ROLLING_PATH_NONFINITE"
    );
    Ok(result)
}
