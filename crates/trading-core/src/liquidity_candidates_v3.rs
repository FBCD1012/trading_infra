//! Versioned candidate facts, not confirmed walls or a directional model.
use crate::liquidity_domain::LiquiditySide;
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};

pub const CANDIDATE_POLICY_V3: &str = "absolute_or_local_with_adjacent_bands.v3";

/// Nearest-price neighbors of an already validated, distance-sorted side.
/// The accessor returns (distance_bps, notional). Equal distances choose left
/// first, exactly as the original Runtime preparation. Caller owns scratch.
pub fn nearest_price_peer_notionals_into(
    len: usize,
    candidate_index: usize,
    limit: usize,
    level: impl Fn(usize) -> (f64, f64),
    peers: &mut Vec<f64>,
) {
    peers.clear();
    if len == 0 || candidate_index >= len || limit == 0 {
        return;
    }
    let candidate_distance = level(candidate_index).0;
    peers.reserve(limit.min(len.saturating_sub(1)));
    let mut left = candidate_index.checked_sub(1);
    let mut right = candidate_index + 1;
    while peers.len() < limit && (left.is_some() || right < len) {
        let take_left = match (left, right < len) {
            (Some(i), true) => {
                candidate_distance - level(i).0 <= level(right).0 - candidate_distance
            }
            (Some(_), false) => true,
            (None, true) => false,
            (None, false) => break,
        };
        if take_left {
            let i = left.expect("left peer exists");
            peers.push(level(i).1);
            left = i.checked_sub(1);
        } else {
            peers.push(level(right).1);
            right += 1;
        }
    }
}

/// Linear interpolation with the legacy arithmetic order (no average shortcut).
pub fn linear_peer_quantile(values: &mut [f64], requested: f64) -> f64 {
    if values.is_empty() {
        return 0.0;
    }
    if values.len() == 1 {
        return values[0];
    }
    let position = requested.clamp(0.0, 1.0) * (values.len() - 1) as f64;
    let lower = position.floor() as usize;
    let upper = position.ceil() as usize;
    let weight = position - lower as f64;
    let (_, lower_value, higher_values) = values.select_nth_unstable_by(lower, f64::total_cmp);
    let lower_value = *lower_value;
    if lower == upper {
        return lower_value;
    }
    let upper_value = higher_values
        .iter()
        .min_by(|a, b| a.total_cmp(b))
        .copied()
        .unwrap_or(lower_value);
    lower_value * (1.0 - weight) + upper_value * weight
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CandidatePolicyV3 {
    pub minimum_absolute_notional_usdt: f64,
    pub minimum_local_median_multiple: f64,
    pub maximum_distance_bps: f64,
    pub maximum_band_span_bps: f64,
    pub max_single_levels: usize,
    pub max_adjacent_bands: usize,
}
impl Default for CandidatePolicyV3 {
    fn default() -> Self {
        Self {
            minimum_absolute_notional_usdt: 100_000.0,
            minimum_local_median_multiple: 4.0,
            maximum_distance_bps: 50.0,
            maximum_band_span_bps: 5.0,
            max_single_levels: 64,
            max_adjacent_bands: 64,
        }
    }
}

#[derive(Debug, Clone)]
pub struct CandidateLevelV3 {
    pub price: f64,
    pub quantity: f64,
    pub peer_median_notional: Option<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum CandidateAdmissionV3 {
    AbsoluteNotional,
    LocalProminence,
    AdjacentBandNotional,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct LiquidityCandidateV3 {
    pub side: LiquiditySide,
    pub inner_price: f64,
    pub outer_price: f64,
    pub inner_distance_bps: f64,
    pub outer_distance_bps: f64,
    pub level_count: usize,
    pub quantity: f64,
    pub notional_usdt: f64,
    pub side_notional_share: f64,
    pub local_median_multiple: Option<f64>,
    pub admission: Vec<CandidateAdmissionV3>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct LiquidityCandidatesSideV3 {
    pub single_levels: Vec<LiquidityCandidateV3>,
    pub adjacent_bands: Vec<LiquidityCandidateV3>,
    pub total_single_levels: usize,
    pub total_adjacent_bands: usize,
    pub single_levels_truncated: bool,
    pub adjacent_bands_truncated: bool,
}

/// Recognition evidence only. Not interchangeable with legacy lifecycle walls.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CandidatePeerStatisticsV3 {
    pub method: String,
    pub local_peer_levels: usize,
    pub minimum_peer_levels: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct LiquidityCandidateEvidenceV3 {
    pub schema_version: String,
    pub policy_version: String,
    pub policy: CandidatePolicyV3,
    pub peer_statistics: CandidatePeerStatisticsV3,
    pub bid: Option<LiquidityCandidatesSideV3>,
    pub ask: Option<LiquidityCandidatesSideV3>,
    pub rejections: Vec<String>,
}

pub fn detect_liquidity_candidates_v3(
    side: LiquiditySide,
    mid: f64,
    side_notional: f64,
    levels: &[CandidateLevelV3],
    policy: &CandidatePolicyV3,
) -> Result<LiquidityCandidatesSideV3> {
    ensure!(
        mid.is_finite()
            && mid > 0.0
            && side_notional.is_finite()
            && side_notional >= 0.0
            && (levels.is_empty() || side_notional > 0.0),
        "CANDIDATE_V3_INVALID_BOOK"
    );
    ensure!(
        policy.minimum_absolute_notional_usdt.is_finite()
            && policy.minimum_absolute_notional_usdt > 0.0
            && policy.minimum_local_median_multiple.is_finite()
            && policy.minimum_local_median_multiple > 1.0
            && policy.maximum_distance_bps.is_finite()
            && policy.maximum_distance_bps > 0.0
            && policy.maximum_band_span_bps.is_finite()
            && policy.maximum_band_span_bps > 0.0
            && policy.maximum_band_span_bps <= policy.maximum_distance_bps
            && (1..=1024).contains(&policy.max_single_levels)
            && (1..=1024).contains(&policy.max_adjacent_bands),
        "CANDIDATE_V3_INVALID_POLICY"
    );
    let distance = |level: &CandidateLevelV3| 10_000.0 * (level.price - mid).abs() / mid;
    let mut previous_distance = -1.0;
    let mut total_input_notional = 0.0;
    let mut total_quantity = 0.0;
    let mut total_peer_notional = 0.0;
    for level in levels {
        ensure!(
            level.price.is_finite()
                && level.price > 0.0
                && level.quantity.is_finite()
                && level.quantity > 0.0
                && (level.price * level.quantity).is_finite()
                && level.price * level.quantity > 0.0
                && level.peer_median_notional.is_none_or(|n| n.is_finite()
                    && n > 0.0
                    && (level.price * level.quantity / n).is_finite())
                && match side {
                    LiquiditySide::Below => level.price < mid,
                    LiquiditySide::Above => level.price > mid,
                },
            "CANDIDATE_V3_INVALID_LEVEL"
        );
        let d = distance(level);
        ensure!(
            d.is_finite() && d > previous_distance,
            "CANDIDATE_V3_UNSORTED_OR_DUPLICATE_LEVEL"
        );
        previous_distance = d;
        total_input_notional += level.price * level.quantity;
        total_quantity += level.quantity;
        total_peer_notional += level.peer_median_notional.unwrap_or(0.0);
    }
    ensure!(
        total_input_notional.is_finite()
            && total_quantity.is_finite()
            && total_peer_notional.is_finite()
            && (levels.is_empty()
                || (total_input_notional / side_notional).is_finite()
                    && total_input_notional / side_notional <= 1.0 + 1e-10),
        "CANDIDATE_V3_INCONSISTENT_SIDE_NOTIONAL"
    );
    let near_end = levels.partition_point(|l| distance(l) <= policy.maximum_distance_bps);
    let near = &levels[..near_end];
    let mut result = LiquidityCandidatesSideV3::default();
    for level in near {
        let notional = level.price * level.quantity;
        let mut admission = Vec::new();
        if notional >= policy.minimum_absolute_notional_usdt {
            admission.push(CandidateAdmissionV3::AbsoluteNotional);
        }
        if level
            .peer_median_notional
            .is_some_and(|peer| notional / peer >= policy.minimum_local_median_multiple)
        {
            admission.push(CandidateAdmissionV3::LocalProminence);
        }
        if !admission.is_empty() {
            result.total_single_levels += 1;
            if result.single_levels.len() < policy.max_single_levels {
                result.single_levels.push(candidate(
                    side,
                    mid,
                    side_notional,
                    std::slice::from_ref(level),
                    admission,
                ));
            }
        }
    }
    // Nonoverlapping bands are a separate view, not additional independent
    // walls. Their totals may contain levels already admitted above.
    let mut gaps = near
        .windows(2)
        .map(|p| distance(&p[1]) - distance(&p[0]))
        .collect::<Vec<_>>();
    let gap_limit = quantile_75(&mut gaps).min(policy.maximum_band_span_bps);
    let mut start = 0;
    while start < near.len() {
        let mut end = start + 1;
        while end < near.len()
            && distance(&near[end]) - distance(&near[end - 1]) <= gap_limit + 1e-9
            && distance(&near[end]) - distance(&near[start]) <= policy.maximum_band_span_bps + 1e-9
        {
            end += 1;
        }
        let band = &near[start..end];
        if band.len() >= 2 {
            let notional: f64 = band.iter().map(|l| l.price * l.quantity).sum();
            if notional >= policy.minimum_absolute_notional_usdt {
                result.total_adjacent_bands += 1;
                if result.adjacent_bands.len() < policy.max_adjacent_bands {
                    result.adjacent_bands.push(candidate(
                        side,
                        mid,
                        side_notional,
                        band,
                        vec![CandidateAdmissionV3::AdjacentBandNotional],
                    ));
                }
            }
        }
        start = end;
    }
    result.single_levels_truncated = result.total_single_levels > result.single_levels.len();
    result.adjacent_bands_truncated = result.total_adjacent_bands > result.adjacent_bands.len();
    Ok(result)
}

fn candidate(
    side: LiquiditySide,
    mid: f64,
    side_notional: f64,
    levels: &[CandidateLevelV3],
    admission: Vec<CandidateAdmissionV3>,
) -> LiquidityCandidateV3 {
    let first = &levels[0];
    let last = &levels[levels.len() - 1];
    let notional_usdt = levels.iter().map(|l| l.price * l.quantity).sum::<f64>();
    let expected_notional = levels
        .iter()
        .try_fold(0.0, |sum, l| l.peer_median_notional.map(|peer| sum + peer));
    LiquidityCandidateV3 {
        side,
        inner_price: first.price,
        outer_price: last.price,
        inner_distance_bps: 10_000.0 * (first.price - mid).abs() / mid,
        outer_distance_bps: 10_000.0 * (last.price - mid).abs() / mid,
        level_count: levels.len(),
        quantity: levels.iter().map(|l| l.quantity).sum(),
        notional_usdt,
        side_notional_share: notional_usdt / side_notional,
        local_median_multiple: expected_notional.map(|n| notional_usdt / n),
        admission,
    }
}

fn quantile_75(values: &mut [f64]) -> f64 {
    if values.is_empty() {
        return 0.0;
    }
    let position = 0.75 * (values.len() - 1) as f64;
    let lower = position.floor() as usize;
    let weight = position - lower as f64;
    let (_, value, higher) = values.select_nth_unstable_by(lower, f64::total_cmp);
    let lo = *value;
    let hi = higher.iter().copied().min_by(f64::total_cmp).unwrap_or(lo);
    lo * (1.0 - weight) + hi * weight
}
