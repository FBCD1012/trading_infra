use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use trading_core::{
    MarketDirection,
    microstructure_evidence::{
        ContinuousDepthFactsV1, MicrostructureEvidenceV1, TradeHorizonFactsV1,
        WallSideLifecycleFactsV1,
    },
};

pub const PROTOCOL: &str = "descriptive_market_state.v1";
const DIRECTION_HORIZONS: [u16; 4] = [5, 15, 30, 60];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum DescriptiveLabelV1 {
    DirectionalPressureWithResponse,
    PressureWithResponseDecay,
    OpposingAbsorptionEvidence,
    LiquidityWithdrawal,
    ConflictedOrDisordered,
    InsufficientEvidence,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DescriptiveMarketStateV1 {
    pub protocol: String,
    pub evidence_identity_sha256: String,
    pub label: DescriptiveLabelV1,
    pub direction: Option<MarketDirection>,
    pub supporting_fact_ids: Vec<String>,
    pub contradicting_fact_ids: Vec<String>,
    pub available_components: u8,
    pub required_components: u8,
}

fn fact_ids(values: BTreeSet<String>) -> Vec<String> {
    values.into_iter().collect()
}

fn direction_sign(direction: MarketDirection) -> f64 {
    match direction {
        MarketDirection::Long => 1.0,
        MarketDirection::Short => -1.0,
        MarketDirection::Range => 0.0,
    }
}

fn pressure_direction(
    horizons: &[TradeHorizonFactsV1],
    supporting: &mut BTreeSet<String>,
    contradicting: &mut BTreeSet<String>,
) -> Result<Option<MarketDirection>> {
    let selected = DIRECTION_HORIZONS
        .into_iter()
        .map(|seconds| {
            horizons
                .iter()
                .find(|horizon| horizon.horizon_seconds == seconds)
                .map(|horizon| (seconds, horizon.signed_notional_ratio))
        })
        .collect::<Option<Vec<_>>>();
    let Some(selected) = selected else {
        return Ok(None);
    };
    let positive = selected.iter().filter(|(_, value)| *value > 0.0).count();
    let negative = selected.iter().filter(|(_, value)| *value < 0.0).count();
    let direction = if positive >= 3 {
        Some(MarketDirection::Long)
    } else if negative >= 3 {
        Some(MarketDirection::Short)
    } else {
        None
    };
    if let Some(direction) = direction {
        let sign = direction_sign(direction);
        for (seconds, value) in selected {
            let id = format!("trade.pressure.{seconds}s");
            if value * sign > 0.0 {
                supporting.insert(id);
            } else if value * sign < 0.0 {
                contradicting.insert(id);
            }
        }
    } else {
        for (seconds, value) in selected {
            if value != 0.0 {
                contradicting.insert(format!("trade.pressure.{seconds}s"));
            }
        }
    }
    Ok(direction)
}

fn opposing_wall<'a>(
    evidence: &'a MicrostructureEvidenceV1,
    direction: MarketDirection,
) -> Option<(&'static str, &'a WallSideLifecycleFactsV1)> {
    let wall = evidence.wall.facts.as_ref()?;
    match direction {
        MarketDirection::Long => wall.ask.as_ref().map(|side| ("ask", side)),
        MarketDirection::Short => wall.bid.as_ref().map(|side| ("bid", side)),
        MarketDirection::Range => None,
    }
}

fn opposing_liquidity_withdrawal(
    depth: Option<&ContinuousDepthFactsV1>,
    direction: MarketDirection,
) -> Option<&'static str> {
    let depth = depth?;
    match direction {
        MarketDirection::Long if depth.ask_notional_change < 0.0 => Some("ask"),
        MarketDirection::Short if depth.bid_notional_change < 0.0 => Some("bid"),
        _ => None,
    }
}

pub fn derive(evidence: &MicrostructureEvidenceV1) -> Result<DescriptiveMarketStateV1> {
    evidence.validate()?;
    let available_components = [
        evidence.trade.facts.is_some(),
        evidence.response.facts.is_some(),
        evidence.depth.facts.is_some(),
        evidence.wall.facts.is_some(),
        evidence.regime.facts.is_some(),
    ]
    .into_iter()
    .filter(|available| *available)
    .count() as u8;
    let mut supporting = BTreeSet::new();
    let mut contradicting = BTreeSet::new();

    let Some(trade) = evidence.trade.facts.as_ref() else {
        return Ok(DescriptiveMarketStateV1 {
            protocol: PROTOCOL.into(),
            evidence_identity_sha256: evidence.identity_sha256.clone(),
            label: DescriptiveLabelV1::InsufficientEvidence,
            direction: None,
            supporting_fact_ids: vec![],
            contradicting_fact_ids: vec!["trade.unavailable".into()],
            available_components,
            required_components: 5,
        });
    };
    let Some(response) = evidence.response.facts.as_ref() else {
        return Ok(DescriptiveMarketStateV1 {
            protocol: PROTOCOL.into(),
            evidence_identity_sha256: evidence.identity_sha256.clone(),
            label: DescriptiveLabelV1::InsufficientEvidence,
            direction: None,
            supporting_fact_ids: vec![],
            contradicting_fact_ids: vec!["response.unavailable".into()],
            available_components,
            required_components: 5,
        });
    };
    // The directional facts are intentionally still published during live
    // warm-up, but a state label must not imply a complete market regime until
    // the 20 closed one-minute candles are causally available.
    if evidence.regime.facts.is_none() {
        return Ok(DescriptiveMarketStateV1 {
            protocol: PROTOCOL.into(),
            evidence_identity_sha256: evidence.identity_sha256.clone(),
            label: DescriptiveLabelV1::InsufficientEvidence,
            direction: None,
            supporting_fact_ids: vec![],
            contradicting_fact_ids: vec!["regime.unavailable".into()],
            available_components,
            required_components: 5,
        });
    }
    let Some(direction) = pressure_direction(&trade.horizons, &mut supporting, &mut contradicting)?
    else {
        return Ok(DescriptiveMarketStateV1 {
            protocol: PROTOCOL.into(),
            evidence_identity_sha256: evidence.identity_sha256.clone(),
            label: if trade.horizons.len() < DIRECTION_HORIZONS.len() {
                DescriptiveLabelV1::InsufficientEvidence
            } else {
                DescriptiveLabelV1::ConflictedOrDisordered
            },
            direction: None,
            supporting_fact_ids: fact_ids(supporting),
            contradicting_fact_ids: fact_ids(contradicting),
            available_components,
            required_components: 5,
        });
    };
    ensure!(direction != MarketDirection::Range, "DESCRIPTIVE_DIRECTION");
    let sign = direction_sign(direction);
    let short_aligned = response.signed_response_short_bps * sign > 0.0;
    let medium_aligned = response.signed_response_medium_bps * sign > 0.0;
    let short_improving = response.efficiency_short >= response.efficiency_medium;
    if short_aligned {
        supporting.insert("response.short_aligned".into());
    } else {
        contradicting.insert("response.short_opposed".into());
    }
    if medium_aligned {
        supporting.insert("response.medium_aligned".into());
    } else {
        contradicting.insert("response.medium_opposed".into());
    }
    if short_improving {
        supporting.insert("response.short_improving".into());
    } else {
        contradicting.insert("response.short_decaying".into());
    }

    let decay = !short_aligned || !short_improving;
    let absorption = opposing_wall(evidence, direction).and_then(|(name, wall)| {
        let attributed_execution_and_refill = wall.attribution_complete
            && wall.executed_per_peak > 0.0
            && wall.refilled_per_peak > 0.0;
        if attributed_execution_and_refill && (wall.pressure_aligned_response_bps <= 0.0 || decay) {
            Some(name)
        } else {
            None
        }
    });
    let withdrawal = opposing_liquidity_withdrawal(evidence.depth.facts.as_ref(), direction);
    if let Some(side) = withdrawal {
        supporting.insert(format!("depth.{side}.withdrawal"));
    }
    if let Some(side) = absorption {
        supporting.insert(format!("wall.{side}.attributed_execution_and_refill"));
    }

    let label = if absorption.is_some() {
        DescriptiveLabelV1::OpposingAbsorptionEvidence
    } else if short_aligned && medium_aligned && short_improving {
        DescriptiveLabelV1::DirectionalPressureWithResponse
    } else if withdrawal.is_some() {
        DescriptiveLabelV1::LiquidityWithdrawal
    } else if decay || (medium_aligned && !short_aligned) {
        DescriptiveLabelV1::PressureWithResponseDecay
    } else {
        DescriptiveLabelV1::ConflictedOrDisordered
    };

    Ok(DescriptiveMarketStateV1 {
        protocol: PROTOCOL.into(),
        evidence_identity_sha256: evidence.identity_sha256.clone(),
        label,
        direction: Some(direction),
        supporting_fact_ids: fact_ids(supporting),
        contradicting_fact_ids: fact_ids(contradicting),
        available_components,
        required_components: 5,
    })
}
