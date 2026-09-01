use std::collections::BTreeMap;

use trading_core::{
    liquidity_domain::LiquiditySide,
    liquidity_wall_v2::{EmpiricalLiquiditySegmentV1, LiquiditySegmentBoundaryReasonV1},
};

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TopologyLevel {
    pub price: f64,
    pub quantity: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct EmpiricalTopologyLevelV1 {
    pub price: f64,
    pub quantity: f64,
    pub notional_usdt: f64,
    pub distance_bps: f64,
    pub cumulative_notional_usdt: f64,
    pub cumulative_notional_share: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct EmpiricalSideTopologyV1 {
    pub side: LiquiditySide,
    pub mid_price: f64,
    pub trustworthy_coverage_bps: f64,
    pub total_quantity: f64,
    pub total_notional_usdt: f64,
    pub levels: Vec<EmpiricalTopologyLevelV1>,
    pub segments: Vec<EmpiricalLiquiditySegmentV1>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct EmpiricalTopologyPolicy {
    pub cumulative_notional_shares: Vec<f64>,
    pub gap_median_multiplier: f64,
    pub gap_quantile: f64,
}

#[derive(Debug, Default)]
struct Boundary {
    target_shares: Vec<f64>,
    gap_bps: Option<f64>,
    coverage_end: bool,
}

pub fn build_empirical_side_topology(
    side: LiquiditySide,
    mid_price: f64,
    raw_levels: &[TopologyLevel],
    policy: &EmpiricalTopologyPolicy,
) -> Option<EmpiricalSideTopologyV1> {
    if !mid_price.is_finite() || mid_price <= 0.0 || raw_levels.is_empty() {
        return None;
    }

    let mut levels = raw_levels
        .iter()
        .filter(|level| {
            level.price.is_finite()
                && level.price > 0.0
                && level.quantity.is_finite()
                && level.quantity > 0.0
                && match side {
                    LiquiditySide::Above => level.price > mid_price,
                    LiquiditySide::Below => level.price < mid_price,
                }
        })
        .map(|level| {
            let distance_bps = 10_000.0 * (level.price - mid_price).abs() / mid_price;
            (level.price, level.quantity, distance_bps)
        })
        .collect::<Vec<_>>();
    levels.sort_by(|left, right| left.2.total_cmp(&right.2));
    if levels.is_empty() {
        return None;
    }

    let total_quantity = levels.iter().map(|(_, quantity, _)| quantity).sum::<f64>();
    let total_notional_usdt = levels
        .iter()
        .map(|(price, quantity, _)| price * quantity)
        .sum::<f64>();
    if !total_notional_usdt.is_finite() || total_notional_usdt <= 0.0 {
        return None;
    }

    let mut cumulative = 0.0;
    let levels = levels
        .into_iter()
        .map(|(price, quantity, distance_bps)| {
            let notional_usdt = price * quantity;
            cumulative += notional_usdt;
            EmpiricalTopologyLevelV1 {
                price,
                quantity,
                notional_usdt,
                distance_bps,
                cumulative_notional_usdt: cumulative,
                cumulative_notional_share: (cumulative / total_notional_usdt).min(1.0),
            }
        })
        .collect::<Vec<_>>();

    let mut boundaries = BTreeMap::<usize, Boundary>::new();
    for target in policy
        .cumulative_notional_shares
        .iter()
        .copied()
        .filter(|target| target.is_finite() && *target > 0.0 && *target <= 1.0)
    {
        let index = levels
            .iter()
            .position(|level| level.cumulative_notional_share + f64::EPSILON >= target)
            .unwrap_or(levels.len() - 1);
        boundaries
            .entry(index)
            .or_default()
            .target_shares
            .push(target);
    }

    let gaps = levels
        .windows(2)
        .map(|pair| pair[1].distance_bps - pair[0].distance_bps)
        .filter(|gap| gap.is_finite() && *gap >= 0.0)
        .collect::<Vec<_>>();
    if !gaps.is_empty() {
        let gap_quantiles = linear_quantiles(&gaps, &[0.50, policy.gap_quantile]);
        let median_gap = gap_quantiles[0];
        let quantile_gap = gap_quantiles[1];
        for (index, gap) in gaps.iter().copied().enumerate() {
            if gap > median_gap * policy.gap_median_multiplier && gap > quantile_gap {
                boundaries.entry(index).or_default().gap_bps = Some(gap);
            }
        }
    }

    boundaries.entry(levels.len() - 1).or_default().coverage_end = true;

    let mut segment_start = 0;
    let mut segments = Vec::with_capacity(boundaries.len());
    for (boundary_index, mut boundary) in boundaries {
        if boundary_index < segment_start {
            continue;
        }
        boundary.target_shares.sort_by(f64::total_cmp);
        boundary.target_shares.dedup_by(|left, right| left == right);
        let slice = &levels[segment_start..=boundary_index];
        let quantity = slice.iter().map(|level| level.quantity).sum::<f64>();
        let notional_usdt = slice.iter().map(|level| level.notional_usdt).sum::<f64>();
        let mut reasons = Vec::with_capacity(3);
        if !boundary.target_shares.is_empty() {
            reasons.push(LiquiditySegmentBoundaryReasonV1::CumulativeNotionalShare);
        }
        if boundary.gap_bps.is_some() {
            reasons.push(LiquiditySegmentBoundaryReasonV1::LiquidityGap);
        }
        if boundary.coverage_end {
            reasons.push(LiquiditySegmentBoundaryReasonV1::ActualCoverageEnd);
        }
        segments.push(EmpiricalLiquiditySegmentV1 {
            side,
            inner_bps: slice.first()?.distance_bps,
            outer_bps: slice.last()?.distance_bps,
            inner_price: slice.first()?.price,
            outer_price: slice.last()?.price,
            level_count: slice.len(),
            quantity,
            notional_usdt,
            side_notional_share: notional_usdt / total_notional_usdt,
            cumulative_notional_share: slice.last()?.cumulative_notional_share,
            boundary_reasons: reasons,
            boundary_target_shares: boundary.target_shares,
            boundary_gap_bps: boundary.gap_bps,
        });
        segment_start = boundary_index + 1;
    }

    Some(EmpiricalSideTopologyV1 {
        side,
        mid_price,
        trustworthy_coverage_bps: levels.last()?.distance_bps,
        total_quantity,
        total_notional_usdt,
        levels,
        segments,
    })
}

fn linear_quantiles(values: &[f64], quantiles: &[f64]) -> Vec<f64> {
    if values.is_empty() {
        return vec![0.0; quantiles.len()];
    }
    let mut sorted = values.to_vec();
    sorted.sort_by(f64::total_cmp);
    quantiles
        .iter()
        .map(|quantile| {
            if sorted.len() == 1 {
                return sorted[0];
            }
            let position = quantile.clamp(0.0, 1.0) * (sorted.len() - 1) as f64;
            let lower = position.floor() as usize;
            let upper = position.ceil() as usize;
            if lower == upper {
                return sorted[lower];
            }
            let weight = position - lower as f64;
            sorted[lower] * (1.0 - weight) + sorted[upper] * weight
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use trading_core::{
        liquidity_domain::LiquiditySide, liquidity_wall_v2::LiquiditySegmentBoundaryReasonV1,
    };

    use super::{
        EmpiricalTopologyPolicy, TopologyLevel, build_empirical_side_topology, linear_quantiles,
    };

    fn policy() -> EmpiricalTopologyPolicy {
        EmpiricalTopologyPolicy {
            cumulative_notional_shares: vec![0.05, 0.15, 0.30, 0.50, 0.70, 0.85, 0.95, 1.0],
            gap_median_multiplier: 3.0,
            gap_quantile: 0.95,
        }
    }

    fn level(price: f64, quantity: f64) -> TopologyLevel {
        TopologyLevel { price, quantity }
    }

    #[test]
    fn multiple_quantiles_share_one_sorted_view_without_changing_interpolation() {
        let values = [9.0, 1.0, 7.0, 3.0, 5.0, 2.0, 8.0, 4.0, 6.0, 0.0];
        let actual = linear_quantiles(&values, &[0.50, 0.95]);
        assert!((actual[0] - 4.5).abs() < 1e-12);
        assert!((actual[1] - 8.55).abs() < 1e-12);
    }

    #[test]
    fn continuous_bps_distance_is_preserved_at_real_prices() {
        let topology = build_empirical_side_topology(
            LiquiditySide::Above,
            100.0,
            &[level(100.01, 1.0), level(100.037, 1.0), level(100.091, 1.0)],
            &policy(),
        )
        .unwrap();

        assert!((topology.levels[0].distance_bps - 1.0).abs() < 1e-9);
        assert!((topology.levels[1].distance_bps - 3.7).abs() < 1e-9);
        assert!((topology.levels[2].distance_bps - 9.1).abs() < 1e-9);
        assert!((topology.trustworthy_coverage_bps - 9.1).abs() < 1e-9);
    }

    #[test]
    fn shallow_and_deep_books_produce_different_real_bps_boundaries() {
        let shallow = build_empirical_side_topology(
            LiquiditySide::Below,
            100.0,
            &(1..=20)
                .map(|index| level(100.0 - index as f64 * 0.10, 1.0))
                .collect::<Vec<_>>(),
            &policy(),
        )
        .unwrap();
        let deep = build_empirical_side_topology(
            LiquiditySide::Below,
            100.0,
            &(1..=20)
                .map(|index| level(100.0 - index as f64 * 0.01, 1.0))
                .collect::<Vec<_>>(),
            &policy(),
        )
        .unwrap();

        let shallow_50 = shallow
            .segments
            .iter()
            .find(|segment| segment.boundary_target_shares.contains(&0.50))
            .unwrap()
            .outer_bps;
        let deep_50 = deep
            .segments
            .iter()
            .find(|segment| segment.boundary_target_shares.contains(&0.50))
            .unwrap()
            .outer_bps;

        assert!(shallow_50 > deep_50 * 5.0);
        assert!(shallow.trustworthy_coverage_bps > deep.trustworthy_coverage_bps * 5.0);
    }

    #[test]
    fn cumulative_boundaries_land_on_first_real_level_reaching_each_target() {
        let topology = build_empirical_side_topology(
            LiquiditySide::Above,
            100.0,
            &[
                level(100.01, 5.0),
                level(100.02, 10.0),
                level(100.03, 15.0),
                level(100.04, 20.0),
                level(100.05, 50.0),
            ],
            &policy(),
        )
        .unwrap();

        let targets = topology
            .segments
            .iter()
            .flat_map(|segment| segment.boundary_target_shares.iter().copied())
            .collect::<Vec<_>>();
        assert_eq!(targets, policy().cumulative_notional_shares);
        for segment in &topology.segments {
            assert!(
                topology
                    .levels
                    .iter()
                    .any(|level| level.price == segment.outer_price)
            );
        }
    }

    #[test]
    fn natural_gap_adds_a_merged_boundary_only_when_both_tests_pass() {
        let mut levels = (1..=30)
            .map(|index| level(100.0 + index as f64 * 0.01, 1.0))
            .collect::<Vec<_>>();
        for (index, item) in levels.iter_mut().enumerate().skip(20) {
            item.price = 100.30 + (index as f64 - 20.0) * 0.01;
        }
        let topology =
            build_empirical_side_topology(LiquiditySide::Above, 100.0, &levels, &policy()).unwrap();

        let gap_segments = topology
            .segments
            .iter()
            .filter(|segment| {
                segment
                    .boundary_reasons
                    .contains(&LiquiditySegmentBoundaryReasonV1::LiquidityGap)
            })
            .collect::<Vec<_>>();
        assert_eq!(gap_segments.len(), 1);
        assert!((gap_segments[0].outer_price - 100.20).abs() < 1e-9);
        assert!(gap_segments[0].boundary_gap_bps.unwrap() > 5.0);
    }

    #[test]
    fn sparse_tail_forms_vacuum_regions_without_fragmenting_primary_segments() {
        let mut prices = (1..=60)
            .map(|index| 100.0 + index as f64 * 0.01)
            .collect::<Vec<_>>();
        let mut price = *prices.last().unwrap();
        for index in 0..40 {
            price += if matches!(index, 5 | 15 | 25 | 35) {
                0.40
            } else {
                0.10
            };
            prices.push(price);
        }
        let levels = prices
            .into_iter()
            .map(|price| level(price, 1.0))
            .collect::<Vec<_>>();

        let topology =
            build_empirical_side_topology(LiquiditySide::Above, 100.0, &levels, &policy())
                .unwrap();

        assert!(topology.segments.len() <= policy().cumulative_notional_shares.len());
        assert!(topology.segments.iter().all(|segment| !segment
            .boundary_reasons
            .contains(&LiquiditySegmentBoundaryReasonV1::LiquidityGap)));
        assert_eq!(topology.vacuum_regions.len(), 1);
        assert_eq!(topology.vacuum_regions[0].abnormal_gap_count, 4);
    }

    #[test]
    fn coverage_end_is_actual_and_never_extrapolated() {
        let topology = build_empirical_side_topology(
            LiquiditySide::Below,
            100.0,
            &[level(99.99, 1.0), level(99.95, 1.0)],
            &policy(),
        )
        .unwrap();

        assert!((topology.trustworthy_coverage_bps - 5.0).abs() < 1e-9);
        let last = topology.segments.last().unwrap();
        assert_eq!(last.outer_price, 99.95);
        assert!(
            last.boundary_reasons
                .contains(&LiquiditySegmentBoundaryReasonV1::ActualCoverageEnd)
        );
    }
}
