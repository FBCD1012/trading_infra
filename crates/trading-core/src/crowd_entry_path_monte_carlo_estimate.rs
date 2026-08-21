use anyhow::{Result, ensure};

use crate::crowd_entry_path_contracts::{ForecastDirection, ZoneBand};

use super::{CrowdPathAdvice, CrowdPathContextV1, CrowdPathEstimateV1};

pub fn select_path_advice(estimate: &CrowdPathEstimateV1) -> CrowdPathAdvice {
    if let Some(joint) = &estimate.joint_v2 {
        let follow = joint.p_follow;
        let opposite = joint.p_opposite;
        if follow > opposite {
            return CrowdPathAdvice::Follow;
        }
        if opposite <= follow {
            return CrowdPathAdvice::Observe;
        }
        let sweep = joint.p_opposite_sweep_reclaim + joint.p_opposite_sweep_no_reclaim;
        let absorption = joint.p_opposite_absorption;
        let direct = joint.p_opposite_direct;
        if sweep > absorption && sweep > direct && sweep > opposite * 0.5 {
            return CrowdPathAdvice::SweepReverse;
        }
        if absorption > sweep && absorption > direct && absorption > opposite * 0.5 {
            return CrowdPathAdvice::AbsorbReverse;
        }
        return CrowdPathAdvice::Opposite;
    }
    let follow = estimate.p_follow;
    let absorb = estimate.p_absorb_reverse;
    let sweep = estimate.p_sweep_reverse;
    let direct = estimate.p_direct_opposite;
    let opposite = absorb + sweep + direct;
    if follow > opposite {
        CrowdPathAdvice::Follow
    } else if opposite <= follow {
        CrowdPathAdvice::Observe
    } else if absorb > sweep && absorb > direct && absorb > opposite * 0.5 {
        CrowdPathAdvice::AbsorbReverse
    } else if sweep > absorb && sweep > direct && sweep > opposite * 0.5 {
        CrowdPathAdvice::SweepReverse
    } else {
        CrowdPathAdvice::Opposite
    }
}

pub(super) fn ratio(numerator: usize, denominator: usize) -> Option<f64> {
    (denominator > 0).then_some(numerator as f64 / denominator as f64)
}

pub(super) fn fallback_adverse_zone(
    primary_direction: ForecastDirection,
    entry_zone: ZoneBand,
) -> Result<ZoneBand> {
    let width = entry_zone.upper - entry_zone.lower;
    let center = match primary_direction {
        ForecastDirection::Long => entry_zone.center - width,
        ForecastDirection::Short => entry_zone.center + width,
    };
    ensure!(center > 0.0, "fallback adverse liquidity zone is invalid");
    let half_width_bps = width / (2.0 * entry_zone.center) * 10_000.0;
    ZoneBand::normalized(center, half_width_bps)
}

pub(super) fn point_in_zone(price: f64, zone: ZoneBand) -> bool {
    price.is_finite() && price >= zone.lower && price <= zone.upper
}

pub(super) fn reclaim_endpoint(context: &CrowdPathContextV1, price: f64) -> bool {
    match context.primary_direction {
        ForecastDirection::Long => price >= context.entry_zone.lower,
        ForecastDirection::Short => price <= context.entry_zone.upper,
    }
}

pub(super) fn segment_crosses_zone(
    previous_price: f64,
    current_price: f64,
    zone: ZoneBand,
) -> bool {
    if !previous_price.is_finite() || !current_price.is_finite() {
        return false;
    }
    previous_price.min(current_price) <= zone.upper
        && previous_price.max(current_price) >= zone.lower
}

pub(super) fn valid_probability(value: f64) -> bool {
    value.is_finite() && (0.0..=1.0).contains(&value)
}

pub(super) fn valid_zone(zone: ZoneBand) -> bool {
    zone.lower.is_finite()
        && zone.center.is_finite()
        && zone.upper.is_finite()
        && zone.lower > 0.0
        && zone.lower < zone.center
        && zone.center < zone.upper
}

pub(super) fn approx_one(value: f64) -> bool {
    (value - 1.0).abs() <= 1e-9
}

pub(super) fn approx_equal(left: f64, right: f64) -> bool {
    (left - right).abs() <= 1e-9
}

pub(super) fn validate_optional_partition(probabilities: &[Option<f64>]) -> Result<()> {
    if probabilities.iter().all(Option::is_none) {
        return Ok(());
    }
    ensure!(
        probabilities.iter().all(Option::is_some),
        "v2 conditional crowd path partition must be complete"
    );
    ensure!(
        approx_one(probabilities.iter().flatten().sum()),
        "v2 conditional crowd path partition must sum to one"
    );
    Ok(())
}
