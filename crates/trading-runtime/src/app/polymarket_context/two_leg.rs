use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use super::{LatestQuoteSnapshotV1, valid_probability};
use crate::{
    config::{PolymarketAssetConfig, PolymarketContractKind, PolymarketSignalDirection},
    features::poly_two_leg_time::{FIVE_MINUTES_MS, SamplePhase, TimeRangeMs, TwoLegTimeProtocol},
};

const SCHEMA_VERSION: &str = "poly-two-leg-pair.v1";
const MAX_BINARY_PROBABILITY_CLOSURE_GAP: f64 = 0.05;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PairAssemblyLimits {
    pub quote_max_age_ms: i64,
    pub contract_clock_tolerance_ms: i64,
    pub max_spread: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum LegStatus {
    Live,
    Settled,
    NotStarted,
    Missing,
    Stale,
    WideSpread,
    ClockMismatch,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DirectionalContractIdentity {
    pub market_key: String,
    pub up_asset_id: String,
    pub down_asset_id: String,
    pub contract_start_ms: i64,
    pub contract_end_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AsOfDirectionalQuote {
    pub market_key: String,
    pub up_asset_id: String,
    pub down_asset_id: String,
    pub contract_start_ms: i64,
    pub contract_end_ms: i64,
    pub quote_event_ms: i64,
    pub received_ms: i64,
    pub quote_age_ms: i64,
    pub up_probability: f64,
    pub down_probability: f64,
    pub spread: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PolyTwoLegPairV1 {
    pub schema_version: String,
    pub protocol: TwoLegTimeProtocol,
    pub first_leg_contract: Option<DirectionalContractIdentity>,
    pub second_leg_contract: Option<DirectionalContractIdentity>,
    pub first_leg_quote: Option<AsOfDirectionalQuote>,
    pub second_leg_quote: Option<AsOfDirectionalQuote>,
    pub first_leg_status: LegStatus,
    pub second_leg_status: LegStatus,
    pub blockers: Vec<String>,
}

pub fn assemble_pair(
    protocol: TwoLegTimeProtocol,
    phase: SamplePhase,
    as_of_ms: i64,
    assets: &[PolymarketAssetConfig],
    snapshot: Option<&LatestQuoteSnapshotV1>,
    limits: PairAssemblyLimits,
) -> PolyTwoLegPairV1 {
    let mut result = PolyTwoLegPairV1 {
        schema_version: SCHEMA_VERSION.into(),
        protocol,
        first_leg_contract: None,
        second_leg_contract: None,
        first_leg_quote: None,
        second_leg_quote: None,
        first_leg_status: LegStatus::Missing,
        second_leg_status: LegStatus::Missing,
        blockers: Vec::new(),
    };

    let first_selection = select_contract_pair(
        assets,
        protocol.first_leg,
        limits.contract_clock_tolerance_ms,
    );
    let second_selection = select_contract_pair(
        assets,
        protocol.second_leg,
        limits.contract_clock_tolerance_ms,
    );

    result.first_leg_contract = first_selection.identity.clone();
    result.second_leg_contract = second_selection.identity.clone();
    append_selection_blocker(&mut result.blockers, "first_leg", &first_selection);
    append_selection_blocker(&mut result.blockers, "second_leg", &second_selection);

    match phase {
        SamplePhase::M0 | SamplePhase::M3 => {
            result.second_leg_status = LegStatus::NotStarted;
            if let Some(contract) = first_selection.identity.as_ref() {
                let observed = observe_contract("first_leg", contract, snapshot, as_of_ms, limits);
                result.first_leg_status = observed.status;
                result.first_leg_quote = observed.quote;
                result.blockers.extend(observed.blockers);
            } else {
                result.first_leg_status = first_selection.status;
            }
        }
        SamplePhase::M5 | SamplePhase::M8 => {
            result.first_leg_status = LegStatus::Settled;
            if let Some(contract) = second_selection.identity.as_ref() {
                let observed = observe_contract("second_leg", contract, snapshot, as_of_ms, limits);
                result.second_leg_status = observed.status;
                result.second_leg_quote = observed.quote;
                result.blockers.extend(observed.blockers);
            } else {
                result.second_leg_status = second_selection.status;
            }
        }
    }

    result.blockers.sort();
    result.blockers.dedup();
    result
}

#[derive(Debug)]
struct ContractSelection {
    identity: Option<DirectionalContractIdentity>,
    status: LegStatus,
    blocker: Option<&'static str>,
}

fn select_contract_pair(
    assets: &[PolymarketAssetConfig],
    expected: TimeRangeMs,
    tolerance_ms: i64,
) -> ContractSelection {
    let tolerance_ms = tolerance_ms.max(0);
    let mut groups = BTreeMap::<(String, i64, i64), Vec<&PolymarketAssetConfig>>::new();
    let mut saw_wrong_horizon = false;
    let mut saw_five_minute_pair = false;

    for asset in assets.iter().filter(|asset| {
        asset.contract_kind == PolymarketContractKind::Directional
            && asset.supports_direction.is_some()
    }) {
        if asset.contract_horizon_secs != Some(300) {
            saw_wrong_horizon = true;
            continue;
        }
        let (Some(start_ms), Some(end_ms)) =
            (asset.contract_start_time_ms, asset.contract_end_time_ms)
        else {
            continue;
        };
        groups
            .entry((asset.market_key.clone(), start_ms, end_ms))
            .or_default()
            .push(asset);
    }

    for ((market_key, start_ms, end_ms), grouped_assets) in groups {
        let up = grouped_assets
            .iter()
            .find(|asset| asset.supports_direction == Some(PolymarketSignalDirection::Long));
        let down = grouped_assets
            .iter()
            .find(|asset| asset.supports_direction == Some(PolymarketSignalDirection::Short));
        let (Some(up), Some(down)) = (up, down) else {
            continue;
        };
        saw_five_minute_pair = true;
        let duration_ms = end_ms.saturating_sub(start_ms);
        let clock_matches = start_ms.saturating_sub(expected.start_ms).abs() <= tolerance_ms
            && end_ms.saturating_sub(expected.end_ms).abs() <= tolerance_ms
            && duration_ms.saturating_sub(FIVE_MINUTES_MS).abs() <= tolerance_ms;
        if clock_matches {
            return ContractSelection {
                identity: Some(DirectionalContractIdentity {
                    market_key,
                    up_asset_id: up.asset_id.clone(),
                    down_asset_id: down.asset_id.clone(),
                    contract_start_ms: start_ms,
                    contract_end_ms: end_ms,
                }),
                status: LegStatus::Live,
                blocker: None,
            };
        }
    }

    if saw_five_minute_pair {
        ContractSelection {
            identity: None,
            status: LegStatus::ClockMismatch,
            blocker: Some("clock_mismatch"),
        }
    } else if saw_wrong_horizon {
        ContractSelection {
            identity: None,
            status: LegStatus::Missing,
            blocker: Some("wrong_horizon"),
        }
    } else {
        ContractSelection {
            identity: None,
            status: LegStatus::Missing,
            blocker: Some("contract_missing"),
        }
    }
}

fn append_selection_blocker(
    blockers: &mut Vec<String>,
    prefix: &str,
    selection: &ContractSelection,
) {
    if let Some(blocker) = selection.blocker {
        blockers.push(format!("{prefix}_{blocker}"));
    }
}

struct ObservedContract {
    quote: Option<AsOfDirectionalQuote>,
    status: LegStatus,
    blockers: Vec<String>,
}

fn observe_contract(
    prefix: &str,
    contract: &DirectionalContractIdentity,
    snapshot: Option<&LatestQuoteSnapshotV1>,
    as_of_ms: i64,
    limits: PairAssemblyLimits,
) -> ObservedContract {
    let Some(snapshot) = snapshot else {
        return observation_failure(prefix, LegStatus::Missing, "snapshot_missing");
    };
    let up_quote = latest_quote(snapshot, &contract.up_asset_id, as_of_ms);
    let down_quote = latest_quote(snapshot, &contract.down_asset_id, as_of_ms);
    if up_quote.is_none() || down_quote.is_none() {
        let has_future = snapshot.quotes.iter().any(|quote| {
            (quote.asset_id == contract.up_asset_id || quote.asset_id == contract.down_asset_id)
                && quote.event_at_ms > as_of_ms
        });
        let blocker = if has_future {
            "future_quote"
        } else {
            "quote_missing"
        };
        return observation_failure(prefix, LegStatus::Missing, blocker);
    }
    let up_quote = up_quote.expect("checked above");
    let down_quote = down_quote.expect("checked above");
    let quote_event_ms = up_quote.event_at_ms.min(down_quote.event_at_ms);
    let quote_age_ms = as_of_ms.saturating_sub(quote_event_ms);
    let received_ms = up_quote.received_at_ms.max(down_quote.received_at_ms);
    let spread = up_quote
        .spread
        .into_iter()
        .chain(down_quote.spread)
        .filter(|spread| spread.is_finite() && *spread >= 0.0)
        .max_by(f64::total_cmp);
    let up_probability = valid_probability(up_quote.mid_probability);
    let down_probability = valid_probability(down_quote.mid_probability);
    let (Some(up_probability), Some(down_probability), Some(spread)) =
        (up_probability, down_probability, spread)
    else {
        return observation_failure(prefix, LegStatus::Missing, "probability_missing");
    };
    let closure = up_probability + down_probability;
    if !closure.is_finite()
        || closure <= f64::EPSILON
        || (closure - 1.0).abs() > MAX_BINARY_PROBABILITY_CLOSURE_GAP
    {
        return observation_failure(prefix, LegStatus::Missing, "probability_not_closed");
    }
    let normalized_quote = AsOfDirectionalQuote {
        market_key: contract.market_key.clone(),
        up_asset_id: contract.up_asset_id.clone(),
        down_asset_id: contract.down_asset_id.clone(),
        contract_start_ms: contract.contract_start_ms,
        contract_end_ms: contract.contract_end_ms,
        quote_event_ms,
        received_ms,
        quote_age_ms,
        up_probability: up_probability / closure,
        down_probability: down_probability / closure,
        spread,
    };
    if quote_age_ms < 0 || quote_age_ms > limits.quote_max_age_ms.max(0) {
        return ObservedContract {
            quote: Some(normalized_quote),
            status: LegStatus::Stale,
            blockers: vec![format!("{prefix}_quote_stale")],
        };
    }
    if spread > limits.max_spread {
        return ObservedContract {
            quote: Some(normalized_quote),
            status: LegStatus::WideSpread,
            blockers: vec![format!("{prefix}_spread_too_wide")],
        };
    }
    ObservedContract {
        quote: Some(normalized_quote),
        status: LegStatus::Live,
        blockers: Vec::new(),
    }
}

fn latest_quote<'a>(
    snapshot: &'a LatestQuoteSnapshotV1,
    asset_id: &str,
    as_of_ms: i64,
) -> Option<&'a super::super::polymarket_probability::LatestQuoteV1> {
    snapshot
        .quotes
        .iter()
        .filter(|quote| quote.asset_id == asset_id && quote.event_at_ms <= as_of_ms)
        .max_by_key(|quote| quote.event_at_ms)
}

fn observation_failure(prefix: &str, status: LegStatus, blocker: &str) -> ObservedContract {
    ObservedContract {
        quote: None,
        status,
        blockers: vec![format!("{prefix}_{blocker}")],
    }
}
