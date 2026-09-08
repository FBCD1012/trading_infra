use std::collections::{BTreeMap, HashMap};

use anyhow::ensure;
use serde::{Deserialize, Serialize};

use super::{BtcOptionContractV1, BtcOptionQuoteV1, OptionTypeV1};

pub const BTC_OPTIONS_PORTRAIT_SCHEMA_V1: &str = "btc_options_portrait.v1";

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct OptionsPortraitPolicyV1 {
    pub max_quote_age_ms: i64,
    pub max_time_to_expiry_ms: i64,
    pub target_delta: f64,
    pub max_delta_error: f64,
}

impl Default for OptionsPortraitPolicyV1 {
    fn default() -> Self {
        Self {
            max_quote_age_ms: 5_000,
            max_time_to_expiry_ms: 24 * 60 * 60 * 1_000,
            target_delta: 0.25,
            max_delta_error: 0.15,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TermIvPointV1 {
    pub expiry_ms: i64,
    pub atm_strike: f64,
    pub atm_iv: f64,
    pub contributing_contracts: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StrikeLiquidityNodeV1 {
    pub strike: f64,
    pub call_open_interest: f64,
    pub put_open_interest: f64,
    pub call_volume: f64,
    pub put_volume: f64,
    pub gamma_open_interest: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NearSpotOptionQuoteV1 {
    pub symbol: String,
    pub bid_price: Option<f64>,
    pub ask_price: Option<f64>,
    pub bid_iv: Option<f64>,
    pub ask_iv: Option<f64>,
    pub mark_price: Option<f64>,
    pub mark_iv: Option<f64>,
    pub open_interest: Option<f64>,
    pub volume: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NearSpotStrikeRowV1 {
    pub strike: f64,
    pub is_atm: bool,
    pub call: Option<NearSpotOptionQuoteV1>,
    pub put: Option<NearSpotOptionQuoteV1>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NearSpotExpiryChainV1 {
    pub observed_at_ms: i64,
    pub expiry_ms: i64,
    pub spot: f64,
    pub atm_strike: f64,
    pub rows: Vec<NearSpotStrikeRowV1>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OptionsStructureConclusionV1 {
    Bullish,
    Neutral,
    Bearish,
    Conflicting,
    InsufficientData,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OptionsStructureEvidenceV1 {
    PutCallOpenInterestBullish,
    PutCallOpenInterestBearish,
    PutCallVolumeBullish,
    PutCallVolumeBearish,
    PutCallSkewBullish,
    PutCallSkewBearish,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OpenInterestConcentrationV1 {
    pub strike: f64,
    pub distance_bps: f64,
    pub total_open_interest: f64,
    pub call_open_interest: f64,
    pub put_open_interest: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GammaConcentrationV1 {
    pub strike: f64,
    pub distance_bps: f64,
    pub gamma_open_interest: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BtcOptionsCurrentStructureV1 {
    pub observed_at_ms: i64,
    pub spot: Option<f64>,
    pub oi_concentration: Option<OpenInterestConcentrationV1>,
    pub gamma_concentration: Option<GammaConcentrationV1>,
    pub put_call_open_interest_ratio: Option<f64>,
    pub put_call_volume_ratio: Option<f64>,
    pub skew_25d_vol_points: Option<f64>,
    pub conclusion: OptionsStructureConclusionV1,
    pub evidence: Vec<OptionsStructureEvidenceV1>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BtcOptionsPortraitV1 {
    pub schema_version: String,
    pub observed_at_ms: i64,
    pub underlying_price: Option<f64>,
    pub nearest_expiry_ms: Option<i64>,
    pub atm_strike: Option<f64>,
    pub atm_iv: Option<f64>,
    pub term_structure: Vec<TermIvPointV1>,
    pub call_25d_iv: Option<f64>,
    pub put_25d_iv: Option<f64>,
    pub call_25d_error: Option<f64>,
    pub put_25d_error: Option<f64>,
    pub skew_25d_vol_points: Option<f64>,
    pub put_call_open_interest_ratio: Option<f64>,
    pub put_open_interest: f64,
    pub call_open_interest: f64,
    pub put_call_volume_ratio: Option<f64>,
    pub put_volume: f64,
    pub call_volume: f64,
    pub gamma_concentration_strike: Option<f64>,
    pub gamma_concentration_exposure: Option<f64>,
    pub strike_liquidity: Vec<StrikeLiquidityNodeV1>,
    pub usable_contracts: usize,
    pub rejected_stale: usize,
    pub rejected_invalid: usize,
    pub rejected_missing_iv: usize,
}

impl BtcOptionsPortraitV1 {
    pub fn empty(observed_at_ms: i64) -> Self {
        Self {
            schema_version: BTC_OPTIONS_PORTRAIT_SCHEMA_V1.into(),
            observed_at_ms,
            underlying_price: None,
            nearest_expiry_ms: None,
            atm_strike: None,
            atm_iv: None,
            term_structure: Vec::new(),
            call_25d_iv: None,
            put_25d_iv: None,
            call_25d_error: None,
            put_25d_error: None,
            skew_25d_vol_points: None,
            put_call_open_interest_ratio: None,
            put_open_interest: 0.0,
            call_open_interest: 0.0,
            put_call_volume_ratio: None,
            put_volume: 0.0,
            call_volume: 0.0,
            gamma_concentration_strike: None,
            gamma_concentration_exposure: None,
            strike_liquidity: Vec::new(),
            usable_contracts: 0,
            rejected_stale: 0,
            rejected_invalid: 0,
            rejected_missing_iv: 0,
        }
    }
}

pub fn derive_current_options_structure(
    portrait: &BtcOptionsPortraitV1,
) -> BtcOptionsCurrentStructureV1 {
    const RATIO_THRESHOLD: f64 = 1.20;
    const SKEW_THRESHOLD_VOL_POINTS: f64 = 2.0;

    let spot = portrait.underlying_price.filter(|value| *value > 0.0);
    let oi_node = portrait
        .strike_liquidity
        .iter()
        .filter(|node| node.call_open_interest + node.put_open_interest > 0.0)
        .max_by(|left, right| {
            (left.call_open_interest + left.put_open_interest)
                .total_cmp(&(right.call_open_interest + right.put_open_interest))
                .then_with(|| left.strike.total_cmp(&right.strike).reverse())
        });
    let gamma_node = portrait
        .strike_liquidity
        .iter()
        .filter(|node| node.gamma_open_interest > 0.0)
        .max_by(|left, right| {
            left.gamma_open_interest
                .total_cmp(&right.gamma_open_interest)
                .then_with(|| left.strike.total_cmp(&right.strike).reverse())
        });
    let oi_concentration = spot
        .zip(oi_node)
        .map(|(spot, node)| OpenInterestConcentrationV1 {
            strike: node.strike,
            distance_bps: (node.strike - spot) / spot * 10_000.0,
            total_open_interest: node.call_open_interest + node.put_open_interest,
            call_open_interest: node.call_open_interest,
            put_open_interest: node.put_open_interest,
        });
    let gamma_concentration = spot
        .zip(gamma_node)
        .map(|(spot, node)| GammaConcentrationV1 {
            strike: node.strike,
            distance_bps: (node.strike - spot) / spot * 10_000.0,
            gamma_open_interest: node.gamma_open_interest,
        });

    let mut available = 0usize;
    let mut evidence = Vec::new();
    if let Some(ratio) = portrait
        .put_call_open_interest_ratio
        .filter(|v| v.is_finite())
    {
        available += 1;
        if ratio > RATIO_THRESHOLD {
            evidence.push(OptionsStructureEvidenceV1::PutCallOpenInterestBearish);
        } else if ratio < RATIO_THRESHOLD.recip() {
            evidence.push(OptionsStructureEvidenceV1::PutCallOpenInterestBullish);
        }
    }
    if let Some(ratio) = portrait.put_call_volume_ratio.filter(|v| v.is_finite()) {
        available += 1;
        if ratio > RATIO_THRESHOLD {
            evidence.push(OptionsStructureEvidenceV1::PutCallVolumeBearish);
        } else if ratio < RATIO_THRESHOLD.recip() {
            evidence.push(OptionsStructureEvidenceV1::PutCallVolumeBullish);
        }
    }
    if let Some(skew) = portrait.skew_25d_vol_points.filter(|v| v.is_finite()) {
        available += 1;
        if skew > SKEW_THRESHOLD_VOL_POINTS {
            evidence.push(OptionsStructureEvidenceV1::PutCallSkewBearish);
        } else if skew < -SKEW_THRESHOLD_VOL_POINTS {
            evidence.push(OptionsStructureEvidenceV1::PutCallSkewBullish);
        }
    }
    let bullish = evidence
        .iter()
        .filter(|reason| {
            matches!(
                reason,
                OptionsStructureEvidenceV1::PutCallOpenInterestBullish
                    | OptionsStructureEvidenceV1::PutCallVolumeBullish
                    | OptionsStructureEvidenceV1::PutCallSkewBullish
            )
        })
        .count();
    let bearish = evidence.len() - bullish;
    let conclusion = if available < 2 {
        OptionsStructureConclusionV1::InsufficientData
    } else if bullish > 0 && bearish > 0 {
        OptionsStructureConclusionV1::Conflicting
    } else if bullish >= 2 {
        OptionsStructureConclusionV1::Bullish
    } else if bearish >= 2 {
        OptionsStructureConclusionV1::Bearish
    } else {
        OptionsStructureConclusionV1::Neutral
    };

    BtcOptionsCurrentStructureV1 {
        observed_at_ms: portrait.observed_at_ms,
        spot,
        oi_concentration,
        gamma_concentration,
        put_call_open_interest_ratio: portrait.put_call_open_interest_ratio,
        put_call_volume_ratio: portrait.put_call_volume_ratio,
        skew_25d_vol_points: portrait.skew_25d_vol_points,
        conclusion,
        evidence,
    }
}

struct Usable<'a> {
    contract: &'a BtcOptionContractV1,
    quote: &'a BtcOptionQuoteV1,
}

pub fn derive_near_spot_chains(
    contracts: &[BtcOptionContractV1],
    quotes: &[BtcOptionQuoteV1],
    observed_at_ms: i64,
    policy: OptionsPortraitPolicyV1,
    expiries: usize,
    strikes_per_side: usize,
) -> anyhow::Result<Vec<NearSpotExpiryChainV1>> {
    ensure!(observed_at_ms >= 0, "invalid near-spot chain clock");
    ensure!(
        policy.max_quote_age_ms > 0,
        "invalid near-spot quote age policy"
    );
    ensure!(
        policy.max_time_to_expiry_ms > 0,
        "invalid near-spot expiry horizon"
    );
    ensure!(expiries > 0, "near-spot expiry count must be positive");
    let by_symbol: HashMap<&str, &BtcOptionContractV1> = contracts
        .iter()
        .map(|contract| (contract.symbol.as_str(), contract))
        .collect();
    let usable = quotes
        .iter()
        .filter_map(|quote| {
            let contract = by_symbol.get(quote.symbol.as_str()).copied()?;
            (observed_at_ms.saturating_sub(quote.event_time_ms) <= policy.max_quote_age_ms
                && contract.validate().is_ok()
                && quote.validate().is_ok()
                && quote.mark_iv.is_some()
                && contract.expiry_ms > observed_at_ms
                && contract.expiry_ms - observed_at_ms <= policy.max_time_to_expiry_ms)
                .then_some(Usable { contract, quote })
        })
        .collect::<Vec<_>>();
    let Some(spot) = median(
        usable
            .iter()
            .filter_map(|row| row.quote.underlying_price)
            .collect(),
    )
    .filter(|spot| *spot > 0.0) else {
        return Ok(Vec::new());
    };

    let mut by_expiry = BTreeMap::<i64, Vec<Usable<'_>>>::new();
    for row in usable {
        by_expiry
            .entry(row.contract.expiry_ms)
            .or_default()
            .push(row);
    }
    Ok(by_expiry
        .into_iter()
        .take(expiries)
        .filter_map(|(expiry_ms, rows)| {
            let mut by_strike = BTreeMap::<u64, NearSpotStrikeRowV1>::new();
            for row in rows {
                let entry = by_strike
                    .entry(row.contract.strike.to_bits())
                    .or_insert_with(|| NearSpotStrikeRowV1 {
                        strike: row.contract.strike,
                        is_atm: false,
                        call: None,
                        put: None,
                    });
                let quote = NearSpotOptionQuoteV1 {
                    symbol: row.contract.symbol.clone(),
                    bid_price: row.quote.bid_price,
                    ask_price: row.quote.ask_price,
                    bid_iv: row.quote.bid_iv,
                    ask_iv: row.quote.ask_iv,
                    mark_price: row.quote.mark_price,
                    mark_iv: row.quote.mark_iv,
                    open_interest: row.quote.open_interest,
                    volume: row.quote.volume,
                };
                match row.contract.option_type {
                    OptionTypeV1::Call => entry.call = Some(quote),
                    OptionTypeV1::Put => entry.put = Some(quote),
                }
            }
            let mut all_rows = by_strike.into_values().collect::<Vec<_>>();
            all_rows.sort_by(|left, right| left.strike.total_cmp(&right.strike));
            let atm_index = all_rows
                .iter()
                .enumerate()
                .min_by(|(_, left), (_, right)| {
                    (left.strike - spot)
                        .abs()
                        .total_cmp(&(right.strike - spot).abs())
                        .then_with(|| left.strike.total_cmp(&right.strike))
                })?
                .0;
            let atm_strike = all_rows[atm_index].strike;
            let start = atm_index.saturating_sub(strikes_per_side);
            let end = (atm_index + strikes_per_side + 1).min(all_rows.len());
            let rows = all_rows[start..end]
                .iter_mut()
                .map(|row| {
                    row.is_atm = row.strike == atm_strike;
                    row.clone()
                })
                .collect();
            Some(NearSpotExpiryChainV1 {
                observed_at_ms,
                expiry_ms,
                spot,
                atm_strike,
                rows,
            })
        })
        .collect())
}

pub fn build_options_portrait(
    contracts: &[BtcOptionContractV1],
    quotes: &[BtcOptionQuoteV1],
    observed_at_ms: i64,
    policy: OptionsPortraitPolicyV1,
) -> anyhow::Result<BtcOptionsPortraitV1> {
    ensure!(observed_at_ms >= 0, "invalid portrait clock");
    ensure!(policy.max_quote_age_ms > 0, "invalid quote age policy");
    ensure!(
        policy.max_time_to_expiry_ms > 0,
        "invalid expiry horizon policy"
    );
    let by_symbol: HashMap<&str, &BtcOptionContractV1> = contracts
        .iter()
        .map(|row| (row.symbol.as_str(), row))
        .collect();
    let mut usable = Vec::new();
    let (mut rejected_stale, mut rejected_invalid, mut rejected_missing_iv) = (0, 0, 0);
    for quote in quotes {
        let Some(contract) = by_symbol.get(quote.symbol.as_str()).copied() else {
            continue;
        };
        if observed_at_ms.saturating_sub(quote.event_time_ms) > policy.max_quote_age_ms {
            rejected_stale += 1;
        } else if contract.validate().is_err() || quote.validate().is_err() {
            rejected_invalid += 1;
        } else if quote.mark_iv.is_none() {
            rejected_missing_iv += 1;
        } else if contract.expiry_ms > observed_at_ms
            && contract.expiry_ms - observed_at_ms <= policy.max_time_to_expiry_ms
        {
            usable.push(Usable { contract, quote });
        }
    }
    usable.sort_by(|a, b| a.contract.symbol.cmp(&b.contract.symbol));

    let underlying_price = median(
        usable
            .iter()
            .filter_map(|row| row.quote.underlying_price)
            .collect(),
    );
    let nearest_expiry_ms = usable.iter().map(|row| row.contract.expiry_ms).min();
    let term_structure = underlying_price
        .map(|spot| build_term_structure(&usable, spot))
        .unwrap_or_default();
    let nearest_term =
        nearest_expiry_ms.and_then(|expiry| term_structure.iter().find(|p| p.expiry_ms == expiry));
    let (call_25d_iv, call_25d_error) =
        delta_point(&usable, nearest_expiry_ms, OptionTypeV1::Call, policy);
    let (put_25d_iv, put_25d_error) =
        delta_point(&usable, nearest_expiry_ms, OptionTypeV1::Put, policy);
    let skew_25d_vol_points = put_25d_iv
        .zip(call_25d_iv)
        .map(|(put, call)| round((put - call) * 100.0));

    let call_open_interest = sum_for_side(&usable, OptionTypeV1::Call, |q| q.open_interest);
    let put_open_interest = sum_for_side(&usable, OptionTypeV1::Put, |q| q.open_interest);
    let call_volume = sum_for_side(&usable, OptionTypeV1::Call, |q| q.volume);
    let put_volume = sum_for_side(&usable, OptionTypeV1::Put, |q| q.volume);
    let (gamma_concentration_strike, gamma_concentration_exposure) = gamma_concentration(&usable);
    let strike_liquidity = build_strike_liquidity(&usable);

    Ok(BtcOptionsPortraitV1 {
        schema_version: BTC_OPTIONS_PORTRAIT_SCHEMA_V1.into(),
        observed_at_ms,
        underlying_price,
        nearest_expiry_ms,
        atm_strike: nearest_term.map(|p| p.atm_strike),
        atm_iv: nearest_term.map(|p| p.atm_iv),
        term_structure,
        call_25d_iv,
        put_25d_iv,
        call_25d_error,
        put_25d_error,
        skew_25d_vol_points,
        put_call_open_interest_ratio: ratio(put_open_interest, call_open_interest),
        put_open_interest,
        call_open_interest,
        put_call_volume_ratio: ratio(put_volume, call_volume),
        put_volume,
        call_volume,
        gamma_concentration_strike,
        gamma_concentration_exposure,
        strike_liquidity,
        usable_contracts: usable.len(),
        rejected_stale,
        rejected_invalid,
        rejected_missing_iv,
    })
}

fn build_strike_liquidity(rows: &[Usable<'_>]) -> Vec<StrikeLiquidityNodeV1> {
    let mut nodes = BTreeMap::<u64, StrikeLiquidityNodeV1>::new();
    for row in rows {
        let node = nodes
            .entry(row.contract.strike.to_bits())
            .or_insert(StrikeLiquidityNodeV1 {
                strike: row.contract.strike,
                call_open_interest: 0.0,
                put_open_interest: 0.0,
                call_volume: 0.0,
                put_volume: 0.0,
                gamma_open_interest: 0.0,
            });
        let open_interest = row.quote.open_interest.unwrap_or(0.0);
        let volume = row.quote.volume.unwrap_or(0.0);
        match row.contract.option_type {
            OptionTypeV1::Call => {
                node.call_open_interest += open_interest;
                node.call_volume += volume;
            }
            OptionTypeV1::Put => {
                node.put_open_interest += open_interest;
                node.put_volume += volume;
            }
        }
        node.gamma_open_interest += row.quote.gamma.unwrap_or(0.0).abs() * open_interest;
    }
    let mut nodes = nodes.into_values().collect::<Vec<_>>();
    nodes.sort_by(|a, b| a.strike.total_cmp(&b.strike));
    nodes
}

fn build_term_structure(rows: &[Usable<'_>], spot: f64) -> Vec<TermIvPointV1> {
    let mut expiries: BTreeMap<i64, Vec<&Usable<'_>>> = BTreeMap::new();
    for row in rows {
        expiries
            .entry(row.contract.expiry_ms)
            .or_default()
            .push(row);
    }
    expiries
        .into_iter()
        .filter_map(|(expiry_ms, rows)| {
            let atm_strike = rows
                .iter()
                .map(|r| r.contract.strike)
                .min_by(|a, b| (a - spot).abs().total_cmp(&(b - spot).abs()))?;
            let ivs: Vec<f64> = rows
                .iter()
                .filter(|r| r.contract.strike == atm_strike)
                .filter_map(|r| r.quote.mark_iv)
                .collect();
            Some(TermIvPointV1 {
                expiry_ms,
                atm_strike,
                atm_iv: mean(&ivs)?,
                contributing_contracts: ivs.len(),
            })
        })
        .collect()
}

fn delta_point(
    rows: &[Usable<'_>],
    expiry: Option<i64>,
    side: OptionTypeV1,
    policy: OptionsPortraitPolicyV1,
) -> (Option<f64>, Option<f64>) {
    let Some(expiry) = expiry else {
        return (None, None);
    };
    let best = rows
        .iter()
        .filter(|r| r.contract.expiry_ms == expiry && r.contract.option_type == side)
        .filter_map(|r| r.quote.delta.zip(r.quote.mark_iv))
        .map(|(delta, iv)| ((delta.abs() - policy.target_delta).abs(), iv))
        .min_by(|a, b| a.0.total_cmp(&b.0));
    match best {
        Some((error, iv)) if error <= policy.max_delta_error => (Some(iv), Some(error)),
        _ => (None, None),
    }
}

fn sum_for_side(
    rows: &[Usable<'_>],
    side: OptionTypeV1,
    value: impl Fn(&BtcOptionQuoteV1) -> Option<f64>,
) -> f64 {
    rows.iter()
        .filter(|r| r.contract.option_type == side)
        .filter_map(|r| value(r.quote))
        .sum()
}

fn gamma_concentration(rows: &[Usable<'_>]) -> (Option<f64>, Option<f64>) {
    let mut by_strike: BTreeMap<u64, (f64, f64)> = BTreeMap::new();
    for row in rows {
        if let Some((gamma, oi)) = row.quote.gamma.zip(row.quote.open_interest) {
            let entry = by_strike
                .entry(row.contract.strike.to_bits())
                .or_insert((row.contract.strike, 0.0));
            entry.1 += gamma.abs() * oi;
        }
    }
    by_strike
        .into_values()
        .max_by(|a, b| a.1.total_cmp(&b.1))
        .map_or((None, None), |(strike, exposure)| {
            (Some(strike), Some(exposure))
        })
}

fn ratio(numerator: f64, denominator: f64) -> Option<f64> {
    (denominator > 0.0).then_some(numerator / denominator)
}
fn mean(values: &[f64]) -> Option<f64> {
    (!values.is_empty()).then(|| values.iter().sum::<f64>() / values.len() as f64)
}
fn median(mut values: Vec<f64>) -> Option<f64> {
    if values.is_empty() {
        return None;
    }
    values.sort_by(f64::total_cmp);
    let middle = values.len() / 2;
    Some(if values.len() % 2 == 0 {
        (values[middle - 1] + values[middle]) / 2.0
    } else {
        values[middle]
    })
}
fn round(value: f64) -> f64 {
    (value * 1e9).round() / 1e9
}
