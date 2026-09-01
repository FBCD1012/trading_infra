use trading_core::liquidity_domain::LiquiditySide;

use super::topology::{EmpiricalSideTopologyV1, EmpiricalTopologyLevelV1};

#[derive(Debug, Clone, PartialEq)]
pub struct WallCandidatePolicyV2 {
    pub local_peer_levels: usize,
    pub minimum_peer_levels: usize,
    pub minimum_local_median_multiple: f64,
    pub minimum_side_notional_share: f64,
    pub minimum_notional_usdt: f64,
    pub maximum_candidate_distance_bps: f64,
    pub cluster_gap_quantile: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct WallCandidateV2 {
    pub side: LiquiditySide,
    pub inner_price: f64,
    pub outer_price: f64,
    pub inner_distance_bps: f64,
    pub outer_distance_bps: f64,
    pub level_count: usize,
    pub quantity: f64,
    pub notional_usdt: f64,
    pub side_notional_share: f64,
    pub segment_notional_share: f64,
    pub local_median_multiple: f64,
    pub side_notional_rank: usize,
    pub side_notional_percentile: f64,
    pub notional_before_wall: f64,
    pub notional_after_wall: f64,
    pub opposite_cumulative_notional_ratio: Option<f64>,
}

#[derive(Debug, Clone)]
struct QualifiedLevel {
    index: usize,
    peer_median_notional: f64,
}

#[derive(Debug, Clone)]
pub struct CandidateFrameStatisticsV2 {
    peer_median_notionals: Vec<Option<f64>>,
    cluster_gap_bps: f64,
}

pub fn detect_wall_candidates(
    topology: &EmpiricalSideTopologyV1,
    opposite: Option<&EmpiricalSideTopologyV1>,
    policy: &WallCandidatePolicyV2,
) -> Vec<WallCandidateV2> {
    if topology.levels.len() <= policy.minimum_peer_levels {
        return Vec::new();
    }
    let statistics = prepare_candidate_statistics(topology, policy);
    detect_wall_candidates_with_statistics(topology, opposite, policy, &statistics)
}

pub fn prepare_candidate_statistics(
    topology: &EmpiricalSideTopologyV1,
    policy: &WallCandidatePolicyV2,
) -> CandidateFrameStatisticsV2 {
    let mut scratch = Vec::with_capacity(policy.local_peer_levels);
    let maximum_distance = policy
        .maximum_candidate_distance_bps
        .min(topology.trustworthy_coverage_bps);
    let peer_median_notionals = (0..topology.levels.len())
        .map(|index| {
            if topology.levels[index].distance_bps > maximum_distance {
                return None;
            }
            nearest_peer_notionals_into(
                &topology.levels,
                index,
                policy.local_peer_levels,
                &mut scratch,
            );
            (scratch.len() >= policy.minimum_peer_levels)
                .then(|| quantile_in_place(&mut scratch, 0.50))
        })
        .collect();
    let mut gaps = topology
        .levels
        .windows(2)
        .map(|pair| pair[1].distance_bps - pair[0].distance_bps)
        .filter(|gap| gap.is_finite() && *gap >= 0.0)
        .collect::<Vec<_>>();
    let cluster_gap_bps = quantile_in_place(&mut gaps, policy.cluster_gap_quantile);
    CandidateFrameStatisticsV2 {
        peer_median_notionals,
        cluster_gap_bps,
    }
}

pub fn detect_wall_candidates_with_statistics(
    topology: &EmpiricalSideTopologyV1,
    opposite: Option<&EmpiricalSideTopologyV1>,
    policy: &WallCandidatePolicyV2,
    statistics: &CandidateFrameStatisticsV2,
) -> Vec<WallCandidateV2> {
    if topology.levels.len() <= policy.minimum_peer_levels {
        return Vec::new();
    }
    let maximum_distance = policy
        .maximum_candidate_distance_bps
        .min(topology.trustworthy_coverage_bps);
    let qualified = topology
        .levels
        .iter()
        .enumerate()
        .filter_map(|(index, level)| {
            if level.distance_bps > maximum_distance {
                return None;
            }
            let peer_median_notional = statistics
                .peer_median_notionals
                .get(index)
                .copied()
                .flatten()?;
            let median_multiple = if peer_median_notional > 0.0 {
                level.notional_usdt / peer_median_notional
            } else {
                0.0
            };
            let side_share = level.notional_usdt / topology.total_notional_usdt;
            (level.notional_usdt >= policy.minimum_notional_usdt
                && median_multiple >= policy.minimum_local_median_multiple
                && side_share >= policy.minimum_side_notional_share)
                .then_some(QualifiedLevel {
                    index,
                    peer_median_notional,
                })
        })
        .collect::<Vec<_>>();
    if qualified.is_empty() {
        return Vec::new();
    }

    let cluster_gap = statistics.cluster_gap_bps;
    let mut groups: Vec<Vec<QualifiedLevel>> = Vec::new();
    for level in qualified {
        let joins_previous = groups
            .last()
            .and_then(|group| group.last())
            .is_some_and(|previous| {
                let gap = topology.levels[level.index].distance_bps
                    - topology.levels[previous.index].distance_bps;
                gap <= cluster_gap + 1e-12
            });
        if joins_previous {
            groups.last_mut().expect("group exists").push(level);
        } else {
            groups.push(vec![level]);
        }
    }

    let mut candidates = groups
        .into_iter()
        .map(|group| build_candidate(topology, opposite, &group))
        .collect::<Vec<_>>();
    candidates.sort_by(|left, right| right.notional_usdt.total_cmp(&left.notional_usdt));
    for (index, candidate) in candidates.iter_mut().enumerate() {
        candidate.side_notional_rank = index + 1;
    }
    candidates.sort_by(|left, right| left.inner_distance_bps.total_cmp(&right.inner_distance_bps));
    candidates
}

fn build_candidate(
    topology: &EmpiricalSideTopologyV1,
    opposite: Option<&EmpiricalSideTopologyV1>,
    group: &[QualifiedLevel],
) -> WallCandidateV2 {
    let first_index = group.first().expect("non-empty candidate group").index;
    let last_index = group.last().expect("non-empty candidate group").index;
    let levels = group
        .iter()
        .map(|qualified| &topology.levels[qualified.index])
        .collect::<Vec<_>>();
    let quantity = levels.iter().map(|level| level.quantity).sum::<f64>();
    let notional_usdt = levels.iter().map(|level| level.notional_usdt).sum::<f64>();
    let peer_median = quantile(
        &group
            .iter()
            .map(|qualified| qualified.peer_median_notional)
            .collect::<Vec<_>>(),
        0.50,
    );
    let first = &topology.levels[first_index];
    let last = &topology.levels[last_index];
    let overlapping_segment_notional = topology
        .segments
        .iter()
        .filter(|segment| {
            segment.outer_bps + 1e-12 >= first.distance_bps
                && segment.inner_bps <= last.distance_bps + 1e-12
        })
        .map(|segment| segment.notional_usdt)
        .sum::<f64>();
    let cumulative_share = last.cumulative_notional_share;
    let opposite_ratio = opposite.and_then(|book| {
        let matching = book
            .levels
            .iter()
            .find(|level| level.cumulative_notional_share + f64::EPSILON >= cumulative_share)
            .or_else(|| book.levels.last())?;
        (matching.notional_usdt > 0.0).then_some(notional_usdt / matching.notional_usdt)
    });
    let percentile = topology
        .levels
        .iter()
        .filter(|level| level.notional_usdt <= notional_usdt)
        .count() as f64
        / topology.levels.len() as f64;

    WallCandidateV2 {
        side: topology.side,
        inner_price: first.price,
        outer_price: last.price,
        inner_distance_bps: first.distance_bps,
        outer_distance_bps: last.distance_bps,
        level_count: group.len(),
        quantity,
        notional_usdt,
        side_notional_share: notional_usdt / topology.total_notional_usdt,
        segment_notional_share: if overlapping_segment_notional > 0.0 {
            notional_usdt / overlapping_segment_notional
        } else {
            0.0
        },
        local_median_multiple: if peer_median > 0.0 {
            notional_usdt / peer_median
        } else {
            0.0
        },
        side_notional_rank: 0,
        side_notional_percentile: percentile,
        notional_before_wall: if first_index == 0 {
            0.0
        } else {
            topology.levels[first_index - 1].cumulative_notional_usdt
        },
        notional_after_wall: (topology.total_notional_usdt - last.cumulative_notional_usdt)
            .max(0.0),
        opposite_cumulative_notional_ratio: opposite_ratio,
    }
}

#[cfg(test)]
fn nearest_peer_notionals(
    levels: &[EmpiricalTopologyLevelV1],
    candidate_index: usize,
    limit: usize,
) -> Vec<f64> {
    let mut peers = Vec::with_capacity(limit.min(levels.len().saturating_sub(1)));
    nearest_peer_notionals_into(levels, candidate_index, limit, &mut peers);
    peers
}

fn nearest_peer_notionals_into(
    levels: &[EmpiricalTopologyLevelV1],
    candidate_index: usize,
    limit: usize,
    peers: &mut Vec<f64>,
) {
    peers.clear();
    if levels.is_empty() || candidate_index >= levels.len() || limit == 0 {
        return;
    }
    let candidate_distance = levels[candidate_index].distance_bps;
    peers.reserve(limit.min(levels.len().saturating_sub(1)));
    let mut left = candidate_index.checked_sub(1);
    let mut right = candidate_index + 1;
    while peers.len() < limit && (left.is_some() || right < levels.len()) {
        let take_left = match (left, levels.get(right)) {
            (Some(left_index), Some(right_level)) => {
                let left_distance = candidate_distance - levels[left_index].distance_bps;
                let right_distance = right_level.distance_bps - candidate_distance;
                left_distance <= right_distance
            }
            (Some(_), None) => true,
            (None, Some(_)) => false,
            (None, None) => break,
        };
        if take_left {
            let index = left.expect("left peer exists");
            peers.push(levels[index].notional_usdt);
            left = index.checked_sub(1);
        } else {
            peers.push(levels[right].notional_usdt);
            right += 1;
        }
    }
}

fn quantile(values: &[f64], requested: f64) -> f64 {
    let mut sorted = values.to_vec();
    quantile_in_place(&mut sorted, requested)
}

fn quantile_in_place(values: &mut [f64], requested: f64) -> f64 {
    linear_quantile_select(values, requested)
}

fn linear_quantile_select(values: &mut [f64], requested: f64) -> f64 {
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
        .min_by(|left, right| left.total_cmp(right))
        .copied()
        .unwrap_or(lower_value);
    lower_value * (1.0 - weight) + upper_value * weight
}

#[cfg(test)]
mod tests {
    use trading_core::liquidity_domain::LiquiditySide;

    use crate::liquidity_wall_v2::topology::{
        EmpiricalTopologyPolicy, TopologyLevel, build_empirical_side_topology,
    };

    use super::{
        WallCandidatePolicyV2, detect_wall_candidates, detect_wall_candidates_with_statistics,
        linear_quantile_select, nearest_peer_notionals, prepare_candidate_statistics,
    };

    fn topology(
        level_count: usize,
        base_quantity: f64,
        walls: &[(usize, f64)],
    ) -> crate::liquidity_wall_v2::topology::EmpiricalSideTopologyV1 {
        let mut levels = (1..=level_count)
            .map(|index| TopologyLevel {
                price: 100.0 - index as f64 * 0.01,
                quantity: base_quantity,
            })
            .collect::<Vec<_>>();
        for (index, quantity) in walls {
            levels[*index].quantity = *quantity;
        }
        build_empirical_side_topology(
            LiquiditySide::Below,
            100.0,
            &levels,
            &EmpiricalTopologyPolicy {
                cumulative_notional_shares: vec![0.05, 0.15, 0.30, 0.50, 0.70, 0.85, 0.95, 1.0],
                gap_median_multiplier: 3.0,
                gap_quantile: 0.95,
                local_peer_levels: 50,
                minimum_peer_levels: 20,
                density_recovery_ratio: 0.60,
                vacuum_max_density_ratio: 0.50,
                vacuum_min_span_local_medians: 6.0,
            },
        )
        .unwrap()
    }

    fn policy() -> WallCandidatePolicyV2 {
        WallCandidatePolicyV2 {
            local_peer_levels: 50,
            minimum_peer_levels: 20,
            minimum_local_median_multiple: 4.0,
            minimum_side_notional_share: 0.01,
            minimum_notional_usdt: 100_000.0,
            maximum_candidate_distance_bps: 50.0,
            cluster_gap_quantile: 0.75,
        }
    }

    #[test]
    fn prepared_frame_statistics_preserve_candidate_results() {
        let bid = topology(
            1_000,
            1_000.0,
            &[(40, 8_000.0), (41, 7_000.0), (400, 9_000.0)],
        );
        let ask = topology(1_000, 1_200.0, &[(30, 9_000.0), (700, 12_000.0)]);
        let policy = policy();

        let expected = detect_wall_candidates(&bid, Some(&ask), &policy);
        let statistics = prepare_candidate_statistics(&bid, &policy);
        let actual = detect_wall_candidates_with_statistics(&bid, Some(&ask), &policy, &statistics);

        assert_eq!(actual, expected);
    }

    #[test]
    fn linear_selection_matches_sorted_quantile_interpolation() {
        let source = vec![9.0, 1.0, 7.0, 3.0, 5.0, 2.0, 8.0, 4.0, 6.0, 0.0];
        for requested in [0.0, 0.25, 0.50, 0.75, 0.95, 1.0] {
            let mut selected = source.clone();
            let mut sorted = source.clone();
            sorted.sort_by(f64::total_cmp);
            let position = requested * (sorted.len() - 1) as f64;
            let lower = position.floor() as usize;
            let upper = position.ceil() as usize;
            let weight = position - lower as f64;
            let expected = sorted[lower] * (1.0 - weight) + sorted[upper] * weight;

            assert_eq!(linear_quantile_select(&mut selected, requested), expected);
        }
    }

    #[test]
    fn frame_statistics_skip_levels_beyond_trustworthy_candidate_distance() {
        let book = topology(1_000, 1_000.0, &[]);
        let policy = policy();
        let statistics = prepare_candidate_statistics(&book, &policy);
        let maximum_distance = policy
            .maximum_candidate_distance_bps
            .min(book.trustworthy_coverage_bps);

        for (level, peer_median) in book
            .levels
            .iter()
            .zip(statistics.peer_median_notionals.iter())
        {
            assert_eq!(
                peer_median.is_some(),
                level.distance_bps <= maximum_distance
            );
        }
    }

    #[test]
    fn nearest_peer_window_matches_full_distance_sort_at_every_position() {
        let topology = topology(100, 10.0, &[(4, 50.0), (37, 70.0), (92, 90.0)]);
        for candidate_index in 0..topology.levels.len() {
            let candidate_distance = topology.levels[candidate_index].distance_bps;
            let mut expected = topology
                .levels
                .iter()
                .enumerate()
                .filter(|(index, _)| *index != candidate_index)
                .map(|(_, level)| {
                    (
                        (level.distance_bps - candidate_distance).abs(),
                        level.notional_usdt,
                    )
                })
                .collect::<Vec<_>>();
            expected.sort_by(|left, right| left.0.total_cmp(&right.0));
            let expected = expected
                .into_iter()
                .take(50)
                .map(|(_, notional)| notional)
                .collect::<Vec<_>>();
            assert_eq!(
                nearest_peer_notionals(&topology.levels, candidate_index, 50),
                expected
            );
        }
    }

    #[test]
    fn candidate_requires_twenty_valid_peers_and_all_relative_size_gates() {
        assert!(
            detect_wall_candidates(&topology(20, 1_000.0, &[(5, 8_000.0)]), None, &policy())
                .is_empty()
        );

        let candidates =
            detect_wall_candidates(&topology(30, 1_000.0, &[(5, 5_000.0)]), None, &policy());
        assert_eq!(candidates.len(), 1);
        assert!(candidates[0].local_median_multiple >= 4.0);
        assert!(candidates[0].side_notional_share >= 0.01);
        assert!(candidates[0].notional_usdt >= 100_000.0);
    }

    #[test]
    fn equal_absolute_wall_is_contextual_to_visible_market_depth() {
        let mut contextual = policy();
        contextual.minimum_side_notional_share = 0.10;
        let shallow =
            detect_wall_candidates(&topology(30, 10_000.0, &[(5, 50_000.0)]), None, &contextual);
        let deep = detect_wall_candidates(
            &topology(100, 10_000.0, &[(5, 50_000.0)]),
            None,
            &contextual,
        );

        assert_eq!(shallow.len(), 1);
        assert!(deep.is_empty());
    }

    #[test]
    fn proportional_quantity_scaling_preserves_relative_wall_identity() {
        let original =
            detect_wall_candidates(&topology(30, 1_000.0, &[(8, 5_000.0)]), None, &policy());
        let scaled =
            detect_wall_candidates(&topology(30, 3_000.0, &[(8, 15_000.0)]), None, &policy());

        assert_eq!(original.len(), 1);
        assert_eq!(scaled.len(), 1);
        assert_eq!(original[0].inner_price, scaled[0].inner_price);
        assert!((original[0].local_median_multiple - scaled[0].local_median_multiple).abs() < 1e-9);
        assert!((original[0].side_notional_share - scaled[0].side_notional_share).abs() < 1e-9);
    }

    #[test]
    fn q75_gap_clusters_adjacent_candidate_levels_but_not_distant_walls() {
        let adjacent = detect_wall_candidates(
            &topology(40, 1_000.0, &[(8, 5_000.0), (9, 5_000.0)]),
            None,
            &policy(),
        );
        assert_eq!(adjacent.len(), 1);
        assert_eq!(adjacent[0].level_count, 2);

        let separated = detect_wall_candidates(
            &topology(40, 1_000.0, &[(8, 5_000.0), (20, 5_000.0)]),
            None,
            &policy(),
        );
        assert_eq!(separated.len(), 2);
        assert!(separated.iter().all(|candidate| candidate.level_count == 1));
    }

    #[test]
    fn maximum_distance_is_clipped_by_actual_coverage_without_extrapolation() {
        let mut permissive = policy();
        permissive.maximum_candidate_distance_bps = 500.0;
        let book = topology(25, 1_000.0, &[(24, 5_000.0)]);
        let candidates = detect_wall_candidates(&book, None, &permissive);

        assert_eq!(candidates.len(), 1);
        assert!(candidates[0].outer_distance_bps <= book.trustworthy_coverage_bps);
    }
}
