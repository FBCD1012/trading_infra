//! Immutable pairing contract for v2 same-wall evidence and a real
//! entry-execution-plus-ten-minute target. This module does not train or serve
//! a model.
use crate::{
    rolling_entry::contracts::{
        classify, Outcome, RollingEntryIdentity, TradeReference, REFERENCE_TOLERANCE_MS,
    },
    wall_process_collection::{ProcessFeatures, PROJECTION_PROTOCOL_V2},
};
use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};

pub const PROTOCOL: &str = "entry_wall_pair.v1";

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CommittedTradeEvidence {
    pub reference: TradeReference,
    pub connection_generation: u64,
    pub ingress_sequence: u64,
    pub durable_sequence: u64,
    pub durable_at_ms: i64,
    pub payload_sha256: String,
    pub source: String,
}

impl CommittedTradeEvidence {
    fn validate(&self) -> Result<()> {
        ensure!(
            self.reference.aggregate_trade_id >= 0
                && self.reference.event_time_ms > 0
                && self.reference.received_at_ms > 0
                && self.reference.price.is_finite()
                && self.reference.price > 0.
                && self.reference.quantity.is_finite()
                && self.reference.quantity > 0.,
            "ENTRY_WALL_TRADE_VALUES"
        );
        ensure!(
            self.connection_generation > 0
                && self.ingress_sequence > 0
                && self.durable_sequence > 0
                && self.durable_at_ms >= self.reference.received_at_ms,
            "ENTRY_WALL_TAPE_IDENTITY"
        );
        ensure!(
            self.payload_sha256.len() == 64
                && self
                    .payload_sha256
                    .bytes()
                    .all(|byte| byte.is_ascii_hexdigit())
                && !self.source.is_empty(),
            "ENTRY_WALL_TAPE_PROVENANCE"
        );
        Ok(())
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct EntryWallPairV1 {
    pub protocol: String,
    pub window_start_ms: i64,
    pub feature_cutoff_ms: i64,
    pub process_evidence_sha256: String,
    pub process: ProcessFeatures,
    pub entry: CommittedTradeEvidence,
    pub target_ms: i64,
    pub target: CommittedTradeEvidence,
    pub outcome: Outcome,
    pub actual_up: Option<bool>,
    pub flat: bool,
    pub return_bps: f64,
    pub fixed_window_probability_comparator: Option<f64>,
    pub fixed_window_probability_role: Option<String>,
    pub actionable: bool,
}

fn ordered_complete_trades(rows: &[CommittedTradeEvidence]) -> Result<()> {
    ensure!(!rows.is_empty(), "ENTRY_WALL_TRADES_EMPTY");
    for row in rows {
        row.validate()?;
    }
    for pair in rows.windows(2) {
        let (old, next) = (&pair[0], &pair[1]);
        ensure!(
            next.reference.event_time_ms > old.reference.event_time_ms
                || (next.reference.event_time_ms == old.reference.event_time_ms
                    && next.reference.aggregate_trade_id > old.reference.aggregate_trade_id),
            "ENTRY_WALL_TRADE_ORDER"
        );
        ensure!(
            old.reference.aggregate_trade_id.checked_add(1)
                == Some(next.reference.aggregate_trade_id),
            "ENTRY_WALL_TRADE_GAP"
        );
        ensure!(
            next.durable_sequence > old.durable_sequence
                && next.connection_generation >= old.connection_generation
                && (next.connection_generation != old.connection_generation
                    || next.ingress_sequence > old.ingress_sequence),
            "ENTRY_WALL_TAPE_ORDER"
        );
    }
    Ok(())
}

fn first_at_or_after(
    rows: &[CommittedTradeEvidence],
    requested_ms: i64,
) -> Result<&CommittedTradeEvidence> {
    let row = rows
        .iter()
        .find(|row| row.reference.event_time_ms >= requested_ms)
        .context("ROLLING_REFERENCE_MISSING")?;
    ensure!(
        row.reference.event_time_ms - requested_ms <= REFERENCE_TOLERANCE_MS,
        "ROLLING_REFERENCE_LATE"
    );
    Ok(row)
}

pub fn build_entry_wall_pair(
    window_start_ms: i64,
    process_evidence_sha256: &str,
    process: ProcessFeatures,
    fixed_window_probability_comparator: Option<f64>,
    rows: &[CommittedTradeEvidence],
) -> Result<EntryWallPairV1> {
    ensure!(
        process.projection_protocol.as_deref() == Some(PROJECTION_PROTOCOL_V2),
        "ENTRY_WALL_PROCESS_PROTOCOL"
    );
    ensure!(
        process_evidence_sha256.len() == 64
            && process_evidence_sha256
                .bytes()
                .all(|byte| byte.is_ascii_hexdigit()),
        "ENTRY_WALL_PROCESS_HASH"
    );
    if let Some(probability) = fixed_window_probability_comparator {
        ensure!(
            probability.is_finite() && (0.0..=1.0).contains(&probability),
            "ENTRY_WALL_FIXED_COMPARATOR"
        );
    }
    ordered_complete_trades(rows)?;
    let decision_ms = window_start_ms + crate::rolling_entry::contracts::DECISION_OFFSET_MS;
    let entry = first_at_or_after(rows, decision_ms)?.clone();
    let identity = RollingEntryIdentity::new(window_start_ms, entry.reference.clone())?;
    let target = first_at_or_after(rows, identity.target_ms)?.clone();
    ensure!(
        target.reference.aggregate_trade_id > entry.reference.aggregate_trade_id,
        "ENTRY_WALL_TARGET_ORDER"
    );
    let outcome = classify(entry.reference.price, target.reference.price)?;
    let return_bps = (target.reference.price / entry.reference.price - 1.) * 10_000.;
    ensure!(return_bps.is_finite(), "ENTRY_WALL_RETURN");
    Ok(EntryWallPairV1 {
        protocol: PROTOCOL.into(),
        window_start_ms,
        feature_cutoff_ms: identity.planned_decision_ms,
        process_evidence_sha256: process_evidence_sha256.into(),
        process,
        entry,
        target_ms: identity.target_ms,
        target,
        actual_up: match outcome {
            Outcome::Up => Some(true),
            Outcome::Down => Some(false),
            Outcome::Flat => None,
        },
        flat: outcome == Outcome::Flat,
        outcome,
        return_bps,
        fixed_window_probability_comparator,
        fixed_window_probability_role: fixed_window_probability_comparator
            .map(|_| "DESCRIPTIVE_DIFFERENT_TARGET".into()),
        actionable: false,
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn hold_constant_is_ten_minutes() {
        assert_eq!(crate::rolling_entry::contracts::HOLD_MS, 600_000);
    }
}
