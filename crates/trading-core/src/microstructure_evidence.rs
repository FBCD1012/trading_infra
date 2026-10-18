use crate::oos_kernel::{canonical_serialized_bytes, sha256_prefixed};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};

pub const PROTOCOL: &str = "microstructure_evidence.v1";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum ComponentAvailabilityV1 {
    Available,
    Unavailable { reason: String },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EvidenceClockV1 {
    pub exchange_event_at_ms: Option<i64>,
    pub received_at_ms: i64,
    pub durable_at_ms: i64,
    pub available_at_ms: i64,
}

impl EvidenceClockV1 {
    fn validate(&self, as_of_ms: i64) -> Result<()> {
        ensure!(
            self.received_at_ms > 0
                && self.durable_at_ms >= self.received_at_ms
                && self.available_at_ms >= self.durable_at_ms,
            "EVIDENCE_CLOCK_ORDER"
        );
        ensure!(
            self.available_at_ms <= as_of_ms,
            "EVIDENCE_CLOCK_AFTER_AS_OF"
        );
        ensure!(
            self.exchange_event_at_ms.is_none_or(|value| value > 0),
            "EVIDENCE_EXCHANGE_CLOCK"
        );
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct EvidenceComponentV1<T> {
    pub availability: ComponentAvailabilityV1,
    pub source_identity: String,
    pub quality_epoch: u64,
    pub clock: EvidenceClockV1,
    pub facts: Option<T>,
}

impl<T> EvidenceComponentV1<T> {
    fn validate_envelope(&self, as_of_ms: i64) -> Result<()> {
        ensure!(
            !self.source_identity.trim().is_empty(),
            "EVIDENCE_SOURCE_IDENTITY"
        );
        self.clock.validate(as_of_ms)?;
        match &self.availability {
            ComponentAvailabilityV1::Available => {
                ensure!(self.facts.is_some(), "EVIDENCE_AVAILABILITY_FACTS");
            }
            ComponentAvailabilityV1::Unavailable { reason } => {
                ensure!(!reason.trim().is_empty(), "EVIDENCE_UNAVAILABLE_REASON");
                ensure!(self.facts.is_none(), "EVIDENCE_AVAILABILITY_FACTS");
            }
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TradeHorizonFactsV1 {
    pub horizon_seconds: u16,
    pub trade_count: u64,
    pub quote_notional: f64,
    pub signed_notional_ratio: f64,
    pub displacement_bps: f64,
    pub path_length_bps: f64,
    pub path_efficiency: f64,
}

impl TradeHorizonFactsV1 {
    fn validate(&self) -> Result<()> {
        ensure!(self.horizon_seconds > 0, "EVIDENCE_TRADE_HORIZON");
        ensure!(
            self.quote_notional.is_finite()
                && self.quote_notional >= 0.0
                && self.signed_notional_ratio.is_finite()
                && (-1.0..=1.0).contains(&self.signed_notional_ratio)
                && self.displacement_bps.is_finite()
                && self.path_length_bps.is_finite()
                && self.path_length_bps >= 0.0
                && self.path_efficiency.is_finite()
                && (0.0..=1.0).contains(&self.path_efficiency),
            "EVIDENCE_TRADE_VALUES"
        );
        ensure!(
            self.path_length_bps + 1e-9 >= self.displacement_bps.abs(),
            "EVIDENCE_TRADE_PATH"
        );
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TradeImpulseFactsV1 {
    pub horizons: Vec<TradeHorizonFactsV1>,
}

impl TradeImpulseFactsV1 {
    fn validate(&self) -> Result<()> {
        ensure!(!self.horizons.is_empty(), "EVIDENCE_TRADE_EMPTY");
        let mut previous = 0;
        for horizon in &self.horizons {
            horizon.validate()?;
            ensure!(
                horizon.horizon_seconds > previous,
                "EVIDENCE_TRADE_HORIZON_ORDER"
            );
            previous = horizon.horizon_seconds;
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PriceResponseFactsV1 {
    pub short_horizon_seconds: u16,
    pub medium_horizon_seconds: u16,
    pub signed_response_short_bps: f64,
    pub signed_response_medium_bps: f64,
    pub efficiency_short: f64,
    pub efficiency_medium: f64,
}

impl PriceResponseFactsV1 {
    fn validate(&self) -> Result<()> {
        ensure!(
            self.short_horizon_seconds > 0
                && self.medium_horizon_seconds > self.short_horizon_seconds,
            "EVIDENCE_RESPONSE_HORIZON"
        );
        ensure!(
            self.signed_response_short_bps.is_finite()
                && self.signed_response_medium_bps.is_finite()
                && self.efficiency_short.is_finite()
                && (0.0..=1.0).contains(&self.efficiency_short)
                && self.efficiency_medium.is_finite()
                && (0.0..=1.0).contains(&self.efficiency_medium),
            "EVIDENCE_RESPONSE_VALUES"
        );
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ContinuousDepthFactsV1 {
    pub common_certified_radius_bps: f64,
    pub bid_notional: f64,
    pub ask_notional: f64,
    pub imbalance: f64,
    pub bid_level_count: u64,
    pub ask_level_count: u64,
    pub bid_notional_change: f64,
    pub ask_notional_change: f64,
    pub imbalance_change: f64,
}

impl ContinuousDepthFactsV1 {
    fn validate(&self) -> Result<()> {
        ensure!(
            self.common_certified_radius_bps.is_finite()
                && self.common_certified_radius_bps > 0.0
                && self.bid_notional.is_finite()
                && self.bid_notional >= 0.0
                && self.ask_notional.is_finite()
                && self.ask_notional >= 0.0
                && self.imbalance.is_finite()
                && (-1.0..=1.0).contains(&self.imbalance)
                && self.bid_notional_change.is_finite()
                && self.ask_notional_change.is_finite()
                && self.imbalance_change.is_finite()
                && (-2.0..=2.0).contains(&self.imbalance_change),
            "EVIDENCE_DEPTH_VALUES"
        );
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum WallEvidenceCompletenessV1 {
    SampledProjection,
    CompleteEventHistory,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WallSideLifecycleFactsV1 {
    pub sampled_episodes: u64,
    pub time_coverage_fraction: f64,
    pub executed_per_peak: f64,
    pub cancelled_per_peak: f64,
    pub refilled_per_peak: f64,
    pub remaining_per_peak: f64,
    pub mean_distance_bps: f64,
    pub pressure_aligned_response_bps: f64,
    pub attribution_complete: bool,
}

impl WallSideLifecycleFactsV1 {
    fn validate(&self) -> Result<()> {
        ensure!(
            self.time_coverage_fraction.is_finite()
                && (0.0..=1.0).contains(&self.time_coverage_fraction)
                && [
                    self.executed_per_peak,
                    self.cancelled_per_peak,
                    self.refilled_per_peak,
                    self.remaining_per_peak,
                    self.mean_distance_bps,
                ]
                .into_iter()
                .all(|value| value.is_finite() && value >= 0.0)
                && self.pressure_aligned_response_bps.is_finite(),
            "EVIDENCE_WALL_VALUES"
        );
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WallLifecycleFactsV1 {
    pub completeness: WallEvidenceCompletenessV1,
    pub event_history_complete: bool,
    pub bid: Option<WallSideLifecycleFactsV1>,
    pub ask: Option<WallSideLifecycleFactsV1>,
}

impl WallLifecycleFactsV1 {
    fn validate(&self) -> Result<()> {
        ensure!(
            self.event_history_complete
                == matches!(
                    self.completeness,
                    WallEvidenceCompletenessV1::CompleteEventHistory
                ),
            "EVIDENCE_WALL_COMPLETENESS"
        );
        ensure!(
            self.bid.is_some() || self.ask.is_some(),
            "EVIDENCE_WALL_EMPTY"
        );
        if let Some(side) = &self.bid {
            side.validate()?;
        }
        if let Some(side) = &self.ask {
            side.validate()?;
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RegimeContextFactsV1 {
    pub closed_candle_count: u16,
    pub return_5m_bps: f64,
    pub return_20m_bps: f64,
    pub realized_volatility_20m_bps: f64,
    pub path_efficiency_20m: f64,
    pub direction_change_ratio_20m: f64,
}

impl RegimeContextFactsV1 {
    fn validate(&self) -> Result<()> {
        ensure!(self.closed_candle_count > 0, "EVIDENCE_REGIME_CANDLES");
        ensure!(
            self.return_5m_bps.is_finite()
                && self.return_20m_bps.is_finite()
                && self.realized_volatility_20m_bps.is_finite()
                && self.realized_volatility_20m_bps >= 0.0
                && self.path_efficiency_20m.is_finite()
                && (0.0..=1.0).contains(&self.path_efficiency_20m)
                && self.direction_change_ratio_20m.is_finite()
                && (0.0..=1.0).contains(&self.direction_change_ratio_20m),
            "EVIDENCE_REGIME_VALUES"
        );
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MicrostructureEvidenceV1 {
    pub protocol: String,
    pub identity_sha256: String,
    pub symbol: String,
    pub as_of_ms: i64,
    pub trade: EvidenceComponentV1<TradeImpulseFactsV1>,
    pub response: EvidenceComponentV1<PriceResponseFactsV1>,
    pub depth: EvidenceComponentV1<ContinuousDepthFactsV1>,
    pub wall: EvidenceComponentV1<WallLifecycleFactsV1>,
    pub regime: EvidenceComponentV1<RegimeContextFactsV1>,
}

impl MicrostructureEvidenceV1 {
    pub fn recompute_identity(&self) -> Result<String> {
        let bytes = canonical_serialized_bytes(self, |snapshot| {
            snapshot.identity_sha256.clear();
        })?;
        Ok(sha256_prefixed(&bytes))
    }

    pub fn seal_identity(&mut self) -> Result<()> {
        self.identity_sha256 = self.recompute_identity()?;
        Ok(())
    }

    pub fn validate(&self) -> Result<()> {
        ensure!(self.protocol == PROTOCOL, "EVIDENCE_PROTOCOL");
        ensure!(
            !self.symbol.trim().is_empty() && self.as_of_ms > 0,
            "EVIDENCE_IDENTITY_FIELDS"
        );

        self.trade.validate_envelope(self.as_of_ms)?;
        self.response.validate_envelope(self.as_of_ms)?;
        self.depth.validate_envelope(self.as_of_ms)?;
        self.wall.validate_envelope(self.as_of_ms)?;
        self.regime.validate_envelope(self.as_of_ms)?;

        if let Some(facts) = &self.trade.facts {
            facts.validate()?;
        }
        if let Some(facts) = &self.response.facts {
            facts.validate()?;
        }
        if let Some(facts) = &self.depth.facts {
            facts.validate()?;
        }
        if let Some(facts) = &self.wall.facts {
            facts.validate()?;
        }
        if let Some(facts) = &self.regime.facts {
            facts.validate()?;
        }

        ensure!(
            self.identity_sha256 == self.recompute_identity()?,
            "EVIDENCE_IDENTITY_HASH"
        );
        Ok(())
    }
}
