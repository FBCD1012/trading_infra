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
    pub vacuum_regions: Vec<EmpiricalVacuumRegionV1>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct EmpiricalVacuumRegionV1 {
    pub side: LiquiditySide,
    pub inner_level_index: usize,
    pub outer_level_index: usize,
    pub inner_price: f64,
    pub outer_price: f64,
    pub inner_bps: f64,
    pub outer_bps: f64,
    pub abnormal_gap_count: usize,
    pub maximum_gap_bps: f64,
    pub cumulative_gap_bps: f64,
    pub density_before_levels_per_bps: f64,
    pub density_after_levels_per_bps: f64,
    pub local_median_gap_bps: f64,
    pub local_gap_threshold_bps: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct EmpiricalTopologyPolicy {
    pub cumulative_notional_shares: Vec<f64>,
    pub gap_median_multiplier: f64,
    pub gap_quantile: f64,
    pub local_peer_levels: usize,
    pub minimum_peer_levels: usize,
    pub density_recovery_ratio: f64,
    pub vacuum_max_density_ratio: f64,
    pub vacuum_min_span_local_medians: f64,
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
    build_empirical_side_topology_with_vacuum(side, mid_price, raw_levels, policy, true)
}

pub(super) fn build_empirical_side_topology_with_vacuum(
    side: LiquiditySide,
    mid_price: f64,
    raw_levels: &[TopologyLevel],
    policy: &EmpiricalTopologyPolicy,
    include_vacuum: bool,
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

    let vacuum_regions = if include_vacuum {
        let gaps = levels
            .windows(2)
            .map(|pair| pair[1].distance_bps - pair[0].distance_bps)
            .filter(|gap| gap.is_finite() && *gap >= 0.0)
            .collect::<Vec<_>>();
        detect_vacuum_regions(side, &levels, &gaps, policy)
    } else {
        Vec::new()
    };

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
        vacuum_regions,
    })
}

#[derive(Debug, Clone, Copy)]
struct AbnormalGap {
    index: usize,
    gap_bps: f64,
    local_median_bps: f64,
    local_threshold_bps: f64,
    local_q75_bps: f64,
}

/// Maintains the exact sorted neighboring gaps, excluding the current gap.
/// Advancing one level replaces only window edges and the excluded center;
/// it does not repeatedly sort the overlapping local neighborhood.
struct SlidingGapPeers<'a> {
    gaps: &'a [f64],
    radius: usize,
    start: usize,
    end: usize,
    previous: Option<usize>,
    sorted: Vec<f64>,
}

impl<'a> SlidingGapPeers<'a> {
    fn new(gaps: &'a [f64], radius: usize) -> Self {
        Self {
            gaps,
            radius,
            start: 0,
            end: 0,
            previous: None,
            sorted: Vec::with_capacity(radius.saturating_mul(2).saturating_add(1).min(gaps.len())),
        }
    }

    fn insert(&mut self, value: f64) {
        if value.is_finite() && value >= 0.0 {
            let position = self
                .sorted
                .binary_search_by(|peer| peer.total_cmp(&value))
                .unwrap_or_else(|position| position);
            self.sorted.insert(position, value);
        }
    }

    fn remove(&mut self, value: f64) {
        if value.is_finite() && value >= 0.0 {
            let position = self
                .sorted
                .binary_search_by(|peer| peer.total_cmp(&value))
                .expect("sliding peer belongs to the current window");
            self.sorted.remove(position);
        }
    }

    fn at(&mut self, index: usize) -> &[f64] {
        debug_assert_eq!(index, self.previous.map_or(0, |previous| previous + 1));
        let start = index.saturating_sub(self.radius);
        let end = index
            .saturating_add(self.radius)
            .saturating_add(1)
            .min(self.gaps.len());
        if let Some(previous) = self.previous {
            self.insert(self.gaps[previous]);
            for outgoing in self.start..start {
                self.remove(self.gaps[outgoing]);
            }
            for incoming in self.end..end {
                self.insert(self.gaps[incoming]);
            }
        } else {
            self.sorted.extend(
                self.gaps[start..end]
                    .iter()
                    .copied()
                    .filter(|value| value.is_finite() && *value >= 0.0),
            );
            self.sorted.sort_unstable_by(f64::total_cmp);
        }
        self.remove(self.gaps[index]);
        self.start = start;
        self.end = end;
        self.previous = Some(index);
        &self.sorted
    }
}

fn detect_vacuum_regions(
    side: LiquiditySide,
    levels: &[EmpiricalTopologyLevelV1],
    gaps: &[f64],
    policy: &EmpiricalTopologyPolicy,
) -> Vec<EmpiricalVacuumRegionV1> {
    if gaps.len() < policy.minimum_peer_levels.saturating_add(1) {
        return Vec::new();
    }
    let radius = policy.local_peer_levels.max(policy.minimum_peer_levels) / 2;
    let mut abnormal = Vec::new();
    let mut peer_window = SlidingGapPeers::new(gaps, radius);
    for (index, gap_bps) in gaps.iter().copied().enumerate() {
        let peers = peer_window.at(index);
        if peers.len() < policy.minimum_peer_levels {
            continue;
        }
        let local_median_bps = sorted_linear_quantile(peers, 0.50);
        let median_threshold_bps = local_median_bps * policy.gap_median_multiplier;
        // Nearby candidate vacuums must not inflate one another's local Q95.
        // Build the tail threshold from ordinary peers only; the independent
        // median-multiple test still has to pass below.
        let ordinary_peers = &peers[..peers.partition_point(|peer| *peer <= median_threshold_bps)];
        if ordinary_peers.len() < policy.minimum_peer_levels {
            continue;
        }
        let local_q75_bps = sorted_linear_quantile(ordinary_peers, 0.75);
        let local_threshold_bps =
            median_threshold_bps.max(sorted_linear_quantile(ordinary_peers, policy.gap_quantile));
        if gap_bps > local_threshold_bps {
            abnormal.push(AbnormalGap {
                index,
                gap_bps,
                local_median_bps,
                local_threshold_bps,
                local_q75_bps,
            });
        }
    }
    if abnormal.is_empty() {
        return Vec::new();
    }

    let mut groups = Vec::<Vec<AbnormalGap>>::new();
    for gap in abnormal {
        let merge = groups.last().is_some_and(|group| {
            group.last().is_some_and(|previous| {
                let bridge = &gaps[previous.index + 1..gap.index];
                let bridge_limit = previous.local_q75_bps.max(gap.local_q75_bps);
                let tolerance = bridge_limit.abs().max(1.0) * 1e-12;
                let ordinary_bridge = bridge
                    .iter()
                    .all(|value| *value <= bridge_limit + tolerance);
                if !ordinary_bridge {
                    return false;
                }
                if bridge.is_empty() {
                    return true;
                }

                let first = group.first().expect("vacuum group is non-empty");
                let before_start = first.index.saturating_sub(policy.local_peer_levels);
                let reference_density = level_density(&levels[before_start..=first.index]);
                let bridge_density = gap_density(bridge);
                reference_density > 0.0
                    && bridge_density < reference_density * policy.density_recovery_ratio
            })
        });
        if merge {
            groups.last_mut().expect("vacuum group exists").push(gap);
        } else {
            groups.push(vec![gap]);
        }
    }

    groups
        .into_iter()
        .filter_map(|group| build_vacuum_region(side, levels, policy.local_peer_levels, &group))
        .filter(|region| material_vacuum_region(region, levels, policy))
        .collect()
}

fn material_vacuum_region(
    region: &EmpiricalVacuumRegionV1,
    levels: &[EmpiricalTopologyLevelV1],
    policy: &EmpiricalTopologyPolicy,
) -> bool {
    let span_bps = region.outer_bps - region.inner_bps;
    if !span_bps.is_finite()
        || span_bps <= 0.0
        || region.local_median_gap_bps <= 0.0
        || span_bps < region.local_median_gap_bps * policy.vacuum_min_span_local_medians
    {
        return false;
    }

    let region_density = (region.outer_level_index - region.inner_level_index) as f64 / span_bps;
    let density_ratios = [
        (policy.local_peer_levels / 4).max(policy.minimum_peer_levels),
        (policy.local_peer_levels / 2).max(policy.minimum_peer_levels),
        policy.local_peer_levels.max(policy.minimum_peer_levels),
    ]
    .into_iter()
    .map(|radius| {
        let before_start = region.inner_level_index.saturating_sub(radius);
        let after_end = (region.outer_level_index + radius + 1).min(levels.len());
        let before = level_density(&levels[before_start..=region.inner_level_index]);
        let after = level_density(&levels[region.outer_level_index..after_end]);
        // A vacuum may open into a sparse coverage tail, where only the inner
        // side has recovered density. Use the stronger adjacent reference;
        // an interior hole naturally has dense references on both sides.
        let reference = before.max(after);
        (reference > 0.0).then_some(region_density / reference)
    })
    .collect::<Vec<_>>();
    density_ratios
        .iter()
        .filter(|ratio| ratio.is_some_and(|ratio| ratio <= policy.vacuum_max_density_ratio))
        .count()
        >= 2
}

fn build_vacuum_region(
    side: LiquiditySide,
    levels: &[EmpiricalTopologyLevelV1],
    local_peer_levels: usize,
    group: &[AbnormalGap],
) -> Option<EmpiricalVacuumRegionV1> {
    let first = group.first()?;
    let last = group.last()?;
    let inner_level_index = first.index;
    let outer_level_index = last.index + 1;
    let before_start = inner_level_index.saturating_sub(local_peer_levels);
    let after_end = (outer_level_index + local_peer_levels + 1).min(levels.len());
    Some(EmpiricalVacuumRegionV1 {
        side,
        inner_level_index,
        outer_level_index,
        inner_price: levels.get(inner_level_index)?.price,
        outer_price: levels.get(outer_level_index)?.price,
        inner_bps: levels.get(inner_level_index)?.distance_bps,
        outer_bps: levels.get(outer_level_index)?.distance_bps,
        abnormal_gap_count: group.len(),
        maximum_gap_bps: group.iter().map(|gap| gap.gap_bps).fold(0.0, f64::max),
        cumulative_gap_bps: group.iter().map(|gap| gap.gap_bps).sum(),
        density_before_levels_per_bps: level_density(&levels[before_start..=inner_level_index]),
        density_after_levels_per_bps: level_density(&levels[outer_level_index..after_end]),
        local_median_gap_bps: group.iter().map(|gap| gap.local_median_bps).sum::<f64>()
            / group.len() as f64,
        local_gap_threshold_bps: group
            .iter()
            .map(|gap| gap.local_threshold_bps)
            .fold(0.0, f64::max),
    })
}

fn level_density(levels: &[EmpiricalTopologyLevelV1]) -> f64 {
    let Some(first) = levels.first() else {
        return 0.0;
    };
    let Some(last) = levels.last() else {
        return 0.0;
    };
    let span = last.distance_bps - first.distance_bps;
    if span > 0.0 {
        (levels.len().saturating_sub(1)) as f64 / span
    } else {
        0.0
    }
}

fn gap_density(gaps: &[f64]) -> f64 {
    let span = gaps.iter().copied().sum::<f64>();
    if gaps.is_empty() || !span.is_finite() || span <= 0.0 {
        return 0.0;
    }
    gaps.len() as f64 / span
}

fn sorted_linear_quantile(sorted: &[f64], quantile: f64) -> f64 {
    if sorted.is_empty() {
        return 0.0;
    }
    let position = quantile.clamp(0.0, 1.0) * (sorted.len() - 1) as f64;
    let lower = position.floor() as usize;
    let upper = position.ceil() as usize;
    if lower == upper {
        return sorted[lower];
    }
    let weight = position - lower as f64;
    sorted[lower] * (1.0 - weight) + sorted[upper] * weight
}

#[cfg(test)]
fn linear_quantiles(values: &[f64], quantiles: &[f64]) -> Vec<f64> {
    if values.is_empty() {
        return vec![0.0; quantiles.len()];
    }
    let mut sorted = values.to_vec();
    sorted.sort_by(f64::total_cmp);
    quantiles
        .iter()
        .map(|quantile| sorted_linear_quantile(&sorted, *quantile))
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
            local_peer_levels: 50,
            minimum_peer_levels: 20,
            density_recovery_ratio: 0.60,
            vacuum_max_density_ratio: 0.50,
            vacuum_min_span_local_medians: 6.0,
        }
    }

    fn level(price: f64, quantity: f64) -> TopologyLevel {
        TopologyLevel { price, quantity }
    }

    #[test]
    fn sliding_gap_peers_match_independent_sort_at_every_boundary() {
        let mut gaps = (0..256)
            .map(|i| ((i * 73) % 29) as f64 / 10.0)
            .collect::<Vec<_>>();
        gaps.extend([0.0, -0.0, f64::NAN, f64::INFINITY, -1.0, 99.0]);
        for radius in [0, 1, 2, 25, 128, 500] {
            let mut window = super::SlidingGapPeers::new(&gaps, radius);
            for index in 0..gaps.len() {
                let start = index.saturating_sub(radius);
                let end = index
                    .saturating_add(radius)
                    .saturating_add(1)
                    .min(gaps.len());
                let mut expected = (start..end)
                    .filter(|i| *i != index)
                    .map(|i| gaps[i])
                    .filter(|v| v.is_finite() && *v >= 0.0)
                    .collect::<Vec<_>>();
                expected.sort_unstable_by(f64::total_cmp);
                let actual = window.at(index);
                assert_eq!(
                    actual.iter().map(|v| v.to_bits()).collect::<Vec<_>>(),
                    expected.iter().map(|v| v.to_bits()).collect::<Vec<_>>(),
                    "radius={radius}, index={index}"
                );
                for q in [0.0, 0.5, 0.75, 0.95, 1.0] {
                    assert_eq!(
                        super::sorted_linear_quantile(actual, q),
                        super::sorted_linear_quantile(&expected, q)
                    );
                }
            }
        }
    }

    #[test]
    #[ignore = "opt-in release benchmark; compares original sorting with sliding peers"]
    fn offline_stress_sliding_gap_peers_equivalent_and_timed() {
        use std::{hint::black_box, time::Instant};
        let mut seed = 42_u64;
        let gaps = (0..10_000)
            .map(|_| {
                seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
                ((seed >> 32) % 257) as f64 / 100.0
            })
            .collect::<Vec<_>>();
        let radius = 25;
        let summarize = |peers: &[f64]| {
            let median = super::sorted_linear_quantile(peers, 0.5);
            let ordinary = &peers[..peers.partition_point(|v| *v <= median * 3.0)];
            median
                + super::sorted_linear_quantile(ordinary, 0.75)
                + super::sorted_linear_quantile(ordinary, 0.95)
        };
        let mut original_times = Vec::new();
        let mut sliding_times = Vec::new();
        for run in 0..40 {
            let mut original_sum = 0.0;
            let mut sliding_sum = 0.0;
            for sliding in if run % 2 == 0 {
                [false, true]
            } else {
                [true, false]
            } {
                let started = Instant::now();
                if sliding {
                    let mut window = super::SlidingGapPeers::new(&gaps, radius);
                    for index in 0..gaps.len() {
                        sliding_sum += black_box(summarize(window.at(index)));
                    }
                    sliding_times.push(started.elapsed().as_nanos() as u64);
                } else {
                    let mut peers = Vec::with_capacity(radius * 2);
                    for index in 0..gaps.len() {
                        peers.clear();
                        let start = index.saturating_sub(radius);
                        let end = (index + radius + 1).min(gaps.len());
                        peers.extend((start..end).filter(|i| *i != index).map(|i| gaps[i]));
                        peers.sort_unstable_by(f64::total_cmp);
                        original_sum += black_box(summarize(&peers));
                    }
                    original_times.push(started.elapsed().as_nanos() as u64);
                }
            }
            assert_eq!(original_sum, sliding_sum);
        }
        crate::liquidity_offline_stress::report(
            "sliding_gap_peers",
            serde_json::json!({
                "levels": gaps.len(), "radius": radius,
                "original_sort": crate::liquidity_offline_stress::distribution(original_times),
                "sliding": crate::liquidity_offline_stress::distribution(sliding_times),
            }),
        );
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
    fn natural_gap_becomes_a_vacuum_without_splitting_primary_topology() {
        let mut levels = (1..=30)
            .map(|index| level(100.0 + index as f64 * 0.01, 1.0))
            .collect::<Vec<_>>();
        for (index, item) in levels.iter_mut().enumerate().skip(20) {
            item.price = 100.30 + (index as f64 - 20.0) * 0.01;
        }
        let topology =
            build_empirical_side_topology(LiquiditySide::Above, 100.0, &levels, &policy()).unwrap();

        assert!(topology.segments.iter().all(|segment| {
            !segment
                .boundary_reasons
                .contains(&LiquiditySegmentBoundaryReasonV1::LiquidityGap)
        }));
        assert_eq!(topology.vacuum_regions.len(), 1);
        assert!((topology.vacuum_regions[0].inner_price - 100.20).abs() < 1e-9);
        assert!(topology.vacuum_regions[0].maximum_gap_bps > 5.0);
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
            build_empirical_side_topology(LiquiditySide::Above, 100.0, &levels, &policy()).unwrap();

        assert!(topology.segments.len() <= policy().cumulative_notional_shares.len());
        assert!(topology.segments.iter().all(|segment| {
            !segment
                .boundary_reasons
                .contains(&LiquiditySegmentBoundaryReasonV1::LiquidityGap)
        }));
        assert_eq!(topology.vacuum_regions.len(), 1);
        assert_eq!(topology.vacuum_regions[0].abnormal_gap_count, 4);
    }

    #[test]
    fn isolated_extreme_gap_remains_one_vacuum_region() {
        let mut levels = (1..=80)
            .map(|index| level(100.0 + index as f64 * 0.01, 1.0))
            .collect::<Vec<_>>();
        for item in levels.iter_mut().skip(40) {
            item.price += 0.40;
        }

        let topology =
            build_empirical_side_topology(LiquiditySide::Above, 100.0, &levels, &policy()).unwrap();

        assert_eq!(topology.vacuum_regions.len(), 1);
        assert_eq!(topology.vacuum_regions[0].abnormal_gap_count, 1);
    }

    #[test]
    fn isolated_four_tick_gap_is_not_a_material_vacuum() {
        let mut levels = (1..=1_000)
            .map(|index| level(100.0 + index as f64 * 0.01, 1.0))
            .collect::<Vec<_>>();
        for item in levels.iter_mut().skip(500) {
            item.price += 0.03;
        }

        let topology =
            build_empirical_side_topology(LiquiditySide::Above, 100.0, &levels, &policy()).unwrap();

        assert!(
            topology.vacuum_regions.is_empty(),
            "one locally unusual four-tick gap is not a continuous low-density region"
        );
    }

    #[test]
    fn dense_recovery_keeps_two_vacuum_regions_separate() {
        let mut prices = (1..=80)
            .map(|index| 100.0 + index as f64 * 0.01)
            .collect::<Vec<_>>();
        for item in prices.iter_mut().skip(25) {
            *item += 0.40;
        }
        for item in prices.iter_mut().skip(55) {
            *item += 0.40;
        }
        // The 30 ordinary one-basis-point gaps between the two shocks are a
        // restored dense section, not a bridge inside one vacuum.
        let levels = prices
            .into_iter()
            .map(|price| level(price, 1.0))
            .collect::<Vec<_>>();

        let topology =
            build_empirical_side_topology(LiquiditySide::Above, 100.0, &levels, &policy()).unwrap();

        assert_eq!(topology.vacuum_regions.len(), 2);
    }

    #[test]
    fn region_merging_depends_on_density_recovery_not_fixed_gap_count() {
        let mut prices = (1..=60)
            .map(|index| 100.0 + index as f64 * 0.01)
            .collect::<Vec<_>>();
        let mut price = *prices.last().unwrap();
        for index in 0..36 {
            price += if matches!(index, 2 | 32) { 0.40 } else { 0.10 };
            prices.push(price);
        }
        let levels = prices
            .into_iter()
            .map(|price| level(price, 1.0))
            .collect::<Vec<_>>();

        let topology =
            build_empirical_side_topology(LiquiditySide::Above, 100.0, &levels, &policy()).unwrap();

        assert_eq!(topology.vacuum_regions.len(), 1);
        assert_eq!(topology.vacuum_regions[0].abnormal_gap_count, 2);
    }

    #[test]
    fn insufficient_local_peers_do_not_claim_a_vacuum() {
        let levels = [level(100.01, 1.0), level(100.50, 1.0)];
        let topology =
            build_empirical_side_topology(LiquiditySide::Above, 100.0, &levels, &policy()).unwrap();

        assert!(topology.vacuum_regions.is_empty());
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
