use std::collections::BTreeSet;

use trading_core::{liquidity_domain::LiquiditySide, liquidity_wall_v2::WallEvidenceReasonV2};

#[derive(Debug, Clone, PartialEq)]
pub struct ProvisionalDepthRemovalV2 {
    pub removal_id: String,
    pub side: LiquiditySide,
    pub price: f64,
    pub removed_quantity: f64,
    pub observed_at_ms: i64,
    pub depth_first_update_id: u64,
    pub depth_final_update_id: u64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ExecutionEvidenceV1 {
    pub aggregate_trade_id: u64,
    pub first_trade_id: Option<u64>,
    pub last_trade_id: Option<u64>,
    pub price: f64,
    pub quantity: f64,
    pub trade_time_ms: i64,
    pub is_buyer_maker: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AttributionDataQualityV2 {
    pub depth_sequence_continuous: bool,
    pub depth_fresh: bool,
    pub book_ticker_fresh: bool,
    pub agg_trade_fresh: bool,
    pub reconnected_during_window: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct FinalDepthRemovalAttributionV2 {
    pub removal_id: String,
    pub removed_quantity: f64,
    pub matched_trade_quantity: f64,
    pub estimated_cancelled_quantity: f64,
    pub first_aggregate_trade_id: Option<u64>,
    pub last_aggregate_trade_id: Option<u64>,
    pub first_underlying_trade_id: Option<u64>,
    pub last_underlying_trade_id: Option<u64>,
    pub completed_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq)]
pub enum AttributionResultV2 {
    Pending { deadline_ms: i64 },
    Final(FinalDepthRemovalAttributionV2),
    Unresolved { reasons: Vec<WallEvidenceReasonV2> },
}

pub fn attribute_depth_removal(
    removal: &ProvisionalDepthRemovalV2,
    trades: &[ExecutionEvidenceV1],
    now_ms: i64,
    attribution_wait_ms: u64,
    quality: AttributionDataQualityV2,
) -> AttributionResultV2 {
    let mut unresolved_reasons = Vec::new();
    if !quality.depth_sequence_continuous {
        unresolved_reasons.push(WallEvidenceReasonV2::DepthSequenceGap);
    }
    if !quality.depth_fresh || !quality.book_ticker_fresh || !quality.agg_trade_fresh {
        unresolved_reasons.push(WallEvidenceReasonV2::SourceStale);
    }
    if quality.reconnected_during_window {
        unresolved_reasons.push(WallEvidenceReasonV2::ReconnectedDuringLifecycle);
    }
    if !unresolved_reasons.is_empty() {
        return AttributionResultV2::Unresolved {
            reasons: unresolved_reasons,
        };
    }

    let wait_ms = i64::try_from(attribution_wait_ms).unwrap_or(i64::MAX);
    let deadline_ms = removal.observed_at_ms.saturating_add(wait_ms);
    if now_ms < deadline_ms {
        return AttributionResultV2::Pending { deadline_ms };
    }

    let matching_buyer_maker = matches!(removal.side, LiquiditySide::Below);
    let earliest_trade_time = removal.observed_at_ms.saturating_sub(1_000);
    let price_tolerance = (removal.price.abs() * 1e-10).max(1e-9);
    let mut matching = trades
        .iter()
        .filter(|trade| {
            trade.quantity.is_finite()
                && trade.quantity > 0.0
                && trade.price.is_finite()
                && (trade.price - removal.price).abs() <= price_tolerance
                && trade.is_buyer_maker == matching_buyer_maker
                && trade.trade_time_ms >= earliest_trade_time
                && trade.trade_time_ms <= deadline_ms
        })
        .collect::<Vec<_>>();
    matching.sort_by_key(|trade| (trade.trade_time_ms, trade.aggregate_trade_id));
    let mut seen = BTreeSet::new();
    matching.retain(|trade| seen.insert(trade.aggregate_trade_id));

    let matched_trade_quantity = matching
        .iter()
        .map(|trade| trade.quantity)
        .sum::<f64>()
        .min(removal.removed_quantity)
        .max(0.0);
    let estimated_cancelled_quantity = (removal.removed_quantity - matched_trade_quantity).max(0.0);
    AttributionResultV2::Final(FinalDepthRemovalAttributionV2 {
        removal_id: removal.removal_id.clone(),
        removed_quantity: removal.removed_quantity,
        matched_trade_quantity,
        estimated_cancelled_quantity,
        first_aggregate_trade_id: matching.first().map(|trade| trade.aggregate_trade_id),
        last_aggregate_trade_id: matching.last().map(|trade| trade.aggregate_trade_id),
        first_underlying_trade_id: matching
            .iter()
            .filter_map(|trade| trade.first_trade_id)
            .min(),
        last_underlying_trade_id: matching
            .iter()
            .filter_map(|trade| trade.last_trade_id)
            .max(),
        completed_at_ms: now_ms,
    })
}

#[cfg(test)]
mod tests {
    use trading_core::liquidity_domain::LiquiditySide;

    use super::{
        AttributionDataQualityV2, AttributionResultV2, ExecutionEvidenceV1,
        ProvisionalDepthRemovalV2, attribute_depth_removal,
    };

    fn removal(side: LiquiditySide) -> ProvisionalDepthRemovalV2 {
        ProvisionalDepthRemovalV2 {
            removal_id: "removal-1".into(),
            side,
            price: 100.0,
            removed_quantity: 10.0,
            observed_at_ms: 10_000,
            depth_first_update_id: 50,
            depth_final_update_id: 51,
        }
    }

    fn trade(is_buyer_maker: bool, quantity: f64, trade_time_ms: i64) -> ExecutionEvidenceV1 {
        ExecutionEvidenceV1 {
            aggregate_trade_id: 42,
            first_trade_id: Some(1001),
            last_trade_id: Some(1004),
            price: 100.0,
            quantity,
            trade_time_ms,
            is_buyer_maker,
        }
    }

    fn healthy() -> AttributionDataQualityV2 {
        AttributionDataQualityV2 {
            depth_sequence_continuous: true,
            depth_fresh: true,
            book_ticker_fresh: true,
            agg_trade_fresh: true,
            reconnected_during_window: false,
        }
    }

    #[test]
    fn removal_stays_provisional_until_full_250ms_late_trade_window_closes() {
        let result = attribute_depth_removal(
            &removal(LiquiditySide::Below),
            &[trade(true, 6.0, 9_990)],
            10_249,
            250,
            healthy(),
        );
        assert_eq!(
            result,
            AttributionResultV2::Pending {
                deadline_ms: 10_250
            }
        );
    }

    #[test]
    fn late_matching_execution_is_split_from_estimated_cancellation() {
        let result = attribute_depth_removal(
            &removal(LiquiditySide::Below),
            &[trade(true, 6.0, 9_990)],
            10_250,
            250,
            healthy(),
        );
        let AttributionResultV2::Final(attribution) = result else {
            panic!("attribution should be final");
        };
        assert_eq!(attribution.matched_trade_quantity, 6.0);
        assert_eq!(attribution.estimated_cancelled_quantity, 4.0);
        assert_eq!(attribution.first_aggregate_trade_id, Some(42));
        assert_eq!(attribution.last_aggregate_trade_id, Some(42));
        assert_eq!(attribution.first_underlying_trade_id, Some(1001));
        assert_eq!(attribution.last_underlying_trade_id, Some(1004));
    }

    #[test]
    fn pure_execution_consumption_is_never_fabricated_as_cancellation() {
        let result = attribute_depth_removal(
            &removal(LiquiditySide::Above),
            &[trade(false, 12.0, 10_010)],
            10_300,
            250,
            healthy(),
        );
        let AttributionResultV2::Final(attribution) = result else {
            panic!("attribution should be final");
        };
        assert_eq!(attribution.matched_trade_quantity, 10.0);
        assert_eq!(attribution.estimated_cancelled_quantity, 0.0);
    }

    #[test]
    fn wrong_side_or_price_does_not_match_visible_wall_removal() {
        let wrong_side = trade(false, 5.0, 10_000);
        let mut wrong_price = trade(true, 5.0, 10_000);
        wrong_price.price = 100.1;
        let result = attribute_depth_removal(
            &removal(LiquiditySide::Below),
            &[wrong_side, wrong_price],
            10_300,
            250,
            healthy(),
        );
        let AttributionResultV2::Final(attribution) = result else {
            panic!("attribution should be final");
        };
        assert_eq!(attribution.matched_trade_quantity, 0.0);
        assert_eq!(attribution.estimated_cancelled_quantity, 10.0);
    }

    #[test]
    fn gaps_reconnects_or_stale_sources_make_removal_unresolved_not_cancelled() {
        for quality in [
            AttributionDataQualityV2 {
                depth_sequence_continuous: false,
                ..healthy()
            },
            AttributionDataQualityV2 {
                agg_trade_fresh: false,
                ..healthy()
            },
            AttributionDataQualityV2 {
                reconnected_during_window: true,
                ..healthy()
            },
        ] {
            let result =
                attribute_depth_removal(&removal(LiquiditySide::Below), &[], 10_300, 250, quality);
            assert!(matches!(result, AttributionResultV2::Unresolved { .. }));
        }
    }
}
