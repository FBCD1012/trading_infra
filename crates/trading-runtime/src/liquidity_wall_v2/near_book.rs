//! Bounded factual evidence, deliberately independent of candidate thresholds.
use trading_core::liquidity_wall_v2::{NearBookBandV1, NearBookLevelV1, NearBookSideV1};

use super::candidates::{CandidateFrameStatisticsV2, WallCandidatePolicyV2};
use super::topology::EmpiricalSideTopologyV1;
use trading_core::liquidity_candidates_v3::{
    CANDIDATE_POLICY_V3, CandidateLevelV3, CandidatePeerStatisticsV3, CandidatePolicyV3,
    LiquidityCandidateEvidenceV3, LiquidityCandidatesSideV3, detect_liquidity_candidates_v3,
};

pub(super) fn candidate_evidence(
    bids: Option<(&EmpiricalSideTopologyV1, &CandidateFrameStatisticsV2)>,
    asks: Option<(&EmpiricalSideTopologyV1, &CandidateFrameStatisticsV2)>,
    existing: &WallCandidatePolicyV2,
) -> LiquidityCandidateEvidenceV3 {
    let policy = CandidatePolicyV3 {
        minimum_absolute_notional_usdt: existing.minimum_notional_usdt,
        minimum_local_median_multiple: existing.minimum_local_median_multiple,
        maximum_distance_bps: existing.maximum_candidate_distance_bps,
        maximum_band_span_bps: existing.maximum_candidate_distance_bps.min(5.0),
        ..Default::default()
    };
    let mut rejections = Vec::new();
    let mut project = |name: &str,
                       input: Option<(&EmpiricalSideTopologyV1, &CandidateFrameStatisticsV2)>|
     -> Option<LiquidityCandidatesSideV3> {
        let Some((book, statistics)) = input else {
            rejections.push(format!("{name}:TOPOLOGY_UNAVAILABLE"));
            return None;
        };
        let levels = book
            .levels
            .iter()
            .enumerate()
            .take_while(|(_, l)| l.distance_bps <= policy.maximum_distance_bps)
            .map(|(index, l)| CandidateLevelV3 {
                price: l.price,
                quantity: l.quantity,
                peer_median_notional: statistics.peer_median_notional(index),
            })
            .collect::<Vec<_>>();
        match detect_liquidity_candidates_v3(
            book.side,
            book.mid_price,
            book.total_notional_usdt,
            &levels,
            &policy,
        ) {
            Ok(value) => Some(value),
            Err(error) => {
                rejections.push(format!("{name}:{error}"));
                None
            }
        }
    };
    let bid = project("bid", bids);
    let ask = project("ask", asks);
    LiquidityCandidateEvidenceV3 {
        schema_version: "liquidity_candidate_evidence.v3".into(),
        policy_version: CANDIDATE_POLICY_V3.into(),
        policy,
        peer_statistics: CandidatePeerStatisticsV3 {
            method: "nearest_price_excluding_self_linear_median.v1".into(),
            local_peer_levels: existing.local_peer_levels,
            minimum_peer_levels: existing.minimum_peer_levels,
        },
        bid,
        ask,
        rejections,
    }
}

pub(super) fn summarize(book: Option<&EmpiricalSideTopologyV1>) -> NearBookSideV1 {
    let observed_extent_bps = book.map_or(0.0, |b| b.trustworthy_coverage_bps);
    let mut bands = [1.0, 5.0, 10.0, 25.0, 50.0].map(|radius_bps| NearBookBandV1 {
        radius_bps,
        coverage_complete: None,
        level_count: 0,
        quantity: 0.0,
        notional_usdt: 0.0,
    });
    let mut largest_levels: Vec<NearBookLevelV1> = Vec::with_capacity(9);
    if let Some(book) = book {
        for level in &book.levels {
            if level.distance_bps > 50.0 {
                break; // topology is sorted by distance
            }
            for band in &mut bands {
                if level.distance_bps <= band.radius_bps + 1e-9 {
                    band.level_count += 1;
                    band.quantity += level.quantity;
                    band.notional_usdt += level.notional_usdt;
                }
            }
            let index =
                largest_levels.partition_point(|old| old.notional_usdt >= level.notional_usdt);
            if index < 8 {
                largest_levels.insert(
                    index,
                    NearBookLevelV1 {
                        price: level.price,
                        distance_bps: level.distance_bps,
                        quantity: level.quantity,
                        notional_usdt: level.notional_usdt,
                    },
                );
                largest_levels.truncate(8);
            }
        }
    }
    NearBookSideV1 {
        observed_extent_bps,
        bands: bands.into(),
        largest_levels,
    }
}
